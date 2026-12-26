//! The render entry points: the resident GPU render, a level of the preview, and full-resolution output.
use super::*;
use rawmakase_cancel::Cancel;

/// Whether any active mask needs CPU sampling (range masks or per-mask detail/finish).
fn mask_needs_cpu_samples(r: &Recipe, filters: &crate::develop::filters::ResolvedFilters) -> bool {
    crate::develop::masks::active_masks(&r.masks, filters).any(|(_, m)| {
        let a = &m.adjust;
        m.components.iter().any(|c| c.shape.is_range())
            || [a.texture, a.clarity, a.sharpness, a.noise]
                .iter()
                .any(|v| *v != 0.)
    })
}

/// Whether any active brush mask uses Auto Mask, which samples CPU camera pixels along
/// its strokes (`masks::brush::Guide`).
fn mask_has_auto_mask(r: &Recipe, filters: &crate::develop::filters::ResolvedFilters) -> bool {
    crate::develop::masks::active_masks(&r.masks, filters).any(|(_, m)| {
        m.components.iter().any(|c| {
            matches!(
                &c.shape,
                crate::model::masks::MaskShape::Brush { strokes }
                    if strokes.iter().any(|s| s.auto_mask)
            )
        })
    })
}

/// Whether `r` on `meta` is eligible for untextured resident GPU sampling on the
/// unretouched full-resolution photo (before distinguishing GPU-only vs Auto Mask).
pub(crate) fn resident_untextured_supported(
    r: &Recipe,
    meta: &CameraImage,
    hdr: bool,
    filters: &crate::develop::filters::ResolvedFilters,
) -> bool {
    if filters.any_gpu_disabled() || !develop::retouch::Retouching::of(r).is_empty() {
        return false;
    }
    let mut base = r.clone();
    base.sharpening = 0.;
    if base.validate().is_err() {
        return false;
    }
    let supported = match hdr {
        true => develop::pipeline::pixel_params::supported_hdr(&base, &meta.metadata, filters),
        false => develop::pipeline::pixel_params::supported(&base),
    };
    supported && develop::texture::measured(&base) == 0. && !mask_needs_cpu_samples(&base, filters)
}

/// Whether `readback_denoised` should re-key the GPU-only denoised buffer into `Resident`
/// for this render instead of dropping it immediately. True only when Auto Mask is the
/// reason the GPU-only path was skipped (so `render_resident` will still bind the
/// unretouched full-resolution CPU denoised photo directly). For any other fallback
/// (retouching, Texture, range masks, per-mask detail/finish, unsupported recipes, reduced
/// levels, headless renders, or a GPU-eligible recipe that already declined `fits_develop`
/// / `fits_present`), the buffer is dropped promptly so it never sits pinned unused.
pub(crate) fn keep_resident_on_readback(
    r: &Recipe,
    meta: &CameraImage,
    hdr: bool,
    display: bool,
    unresized: bool,
    filters: &crate::develop::filters::ResolvedFilters,
) -> bool {
    display
        && unresized
        && mask_has_auto_mask(r, filters)
        && resident_untextured_supported(r, meta, hdr, filters)
}

/// Whether `r` on `meta` can render straight from a GPU-only denoised photo buffer
/// without materializing a full-resolution CPU denoised copy.
pub(crate) fn resident_gpu_eligible(
    r: &Recipe,
    meta: &CameraImage,
    hdr: bool,
    filters: &crate::develop::filters::ResolvedFilters,
) -> bool {
    !mask_has_auto_mask(r, filters) && resident_untextured_supported(r, meta, hdr, filters)
}

/// Input to [`render_resident`]: either a CPU image (uploaded on demand, and eligible
/// for CPU measured Texture / Auto Mask) or a GPU-only denoised buffer paired with
/// `meta` (`recovered`, sharing identical dimensions and metadata).
enum ResidentInput<'a> {
    Cpu(&'a Arc<CameraImage>),
    Gpu {
        meta: &'a Arc<CameraImage>,
        key: develop::stage_cache::ImageKey,
        buffer: wgpu::Buffer,
    },
}

/// The GPU path for everything before the per-pixel stage, with the photo (or pyramid
/// level) `source` kept on the device: the region's samples are made there, then
/// developed and presented. `scale` is
/// `source`'s size relative to the full-resolution photo. `None` without a display or
/// GPU, or when the port does not cover the recipe; the CPU stages then run as before.
#[allow(clippy::too_many_arguments)]
fn render_resident(
    source: ResidentInput<'_>,
    full: FullPhoto<'_>,
    r: &Recipe,
    scale: f32,
    g: &Geometry,
    region: [u32; 4],
    spread: f32,
    finish: &develop::gpu::Finish,
    cancel: Cancel<'_>,
    stages: &mut Stages,
) -> Result<Option<Rendering>> {
    let display = stages.display;
    if display.is_none() && !stages.judge_only {
        return Ok(None);
    }
    let filters = stages.filters;
    let meta = match &source {
        ResidentInput::Cpu(im) => *im,
        ResidentInput::Gpu { meta, .. } => *meta,
    };
    let mask_groups = develop::masks::active_masks(&r.masks, filters).count();
    if !stages
        .backend
        .gpu
        .as_ref()
        .is_some_and(|gpu| gpu.fits_resident(meta))
        || !stages.backend.fits_display_extent(
            region[2],
            region[3],
            finish,
            stages.judge_only,
            filters,
            mask_groups,
        )
        || stages.backend.resident_fallback.is_some()
    {
        return Ok(None);
    }
    let mut base = r.clone();
    base.sharpening = 0.;
    base.validate()?;
    let supported = match stages.hdr {
        Some(_) => develop::pipeline::pixel_params::supported_hdr(&base, &meta.metadata, filters),
        None => develop::pipeline::pixel_params::supported(&base),
    };
    if !supported {
        return Ok(None);
    }
    // Masks whose ranges need developed colors, whose detail changes the samples or
    // whose finish runs on the CPU take the CPU sampling path.
    if mask_needs_cpu_samples(&base, filters) {
        return Ok(None);
    }
    // Measured Texture computes its detail via the shared GPU pyramid runner (when available)
    // and keeps it in the stage cache across slider moves. GPU-only buffers cannot run CPU
    // Texture application or CPU Auto Mask guides, so those fall back to materializing CPU.
    let texture = develop::texture::measured(&base);
    let (toned_image, untextured, resident_photo, image_key) = match source {
        ResidentInput::Cpu(cpu) => {
            let untextured = (texture != 0.).then(|| cpu.clone());
            let sampled = if texture != 0. {
                base.effects.texture = 0.;
                textured(
                    cpu,
                    texture,
                    scale,
                    cancel,
                    Some(&mut *stages.cache),
                    Some(&mut *stages.backend),
                )?
            } else {
                cpu.clone()
            };
            let key = develop::stage_cache::ImageKey::cpu(&sampled);
            (sampled, untextured, None, key)
        }
        ResidentInput::Gpu { meta, key, buffer } => {
            if texture != 0. || mask_has_auto_mask(&base, filters) {
                return Ok(None);
            }
            (meta.clone(), None, Some(buffer), key)
        }
    };
    let Some(copies) = measurement_copies_for(
        full,
        &base,
        Some(&mut *stages.cache),
        Some(&mut *stages.backend),
        cancel,
    )?
    else {
        return Ok(None);
    };
    let toned = Toned {
        image: toned_image.clone(),
        scale,
        untextured,
        measured: Some(copies.measured),
        unretouched: Some(copies.unretouched),
        signed_measured: copies.signed_measured,
        measures: Some(stages.cache.measures.clone()),
        measure_crop: stages.measure_crop,
        ca_applied: full.ca_applied(),
    };
    let params = {
        let mut gpu_laplacian = |logs: &[f32], w: usize, h: usize, levels: usize, sym: bool| {
            stages.backend.local_laplacian(logs, w, h, levels, sym)
        };
        match stages.hdr {
            Some(_) => develop::pipeline::pixel_params::pixel_params_hdr_with(
                toned.source(),
                &base,
                filters,
                Some(&mut gpu_laplacian),
            ),
            None => develop::pipeline::pixel_params::pixel_params_with(
                toned.source(),
                &base,
                Some(&mut gpu_laplacian),
            ),
        }
    };
    let Some(mut params) = params else {
        return Ok(None);
    };
    // The samples stay on the device, so their camera color may too.
    params.color = Some(develop::stage_cache::color_recipe(&base));
    params.space = stages.space();
    params.set_vignette(
        &base,
        develop::effects::VignetteFrame {
            buf_width: region[2],
            origin: finish.origin,
            full: finish.full,
        },
    );
    let weights = develop::pipeline::mask_weights_for_key(
        image_key.clone(),
        &toned,
        &base,
        filters,
        g,
        region,
        spread,
        None,
        Some(&mut *stages),
        cancel,
    )?;
    if !params.set_masks(toned.source(), &base, weights.as_deref()) {
        return Ok(None);
    }
    let key =
        develop::stage_cache::SampleKey::for_image(image_key.clone(), &base, g, region, spread);
    use develop::gpu::sampling as slot;
    let mut sampling = vec![0f32; slot::HEADER];
    let [x0, y0, w, h] = region;
    sampling[slot::WIDTH.start] = toned_image.width as f32;
    sampling[slot::HEIGHT.start] = toned_image.height as f32;
    sampling[slot::OUT].copy_from_slice(&[g.width as f32, g.height as f32]);
    sampling[slot::REGION].copy_from_slice(&[x0 as f32, y0 as f32, w as f32, h as f32]);
    sampling[slot::SPREAD.start] = spread;
    sampling[slot::CROP.start..slot::HOMOGRAPHY.end].copy_from_slice(&g.gpu_params());
    sampling[slot::MANUAL].copy_from_slice(&g.gpu_manual());
    sampling[slot::XTRANS.start] = f32::from(toned_image.metadata.xtrans);
    let mut tables = Vec::new();
    let lens = develop::pipeline::lens_gpu_params(
        &toned_image,
        &base,
        full.ca_applied(),
        slot::HEADER,
        &mut tables,
    );
    sampling[slot::LENS.start..slot::GAIN_MAP.end].copy_from_slice(&lens);
    sampling.extend(tables);
    let backend = &mut *stages.backend;
    let filter_in =
        develop::gpu::FilterInput::new(filters, weights.as_deref(), full.photo_dimensions());
    // A region too large for the device renders on the CPU, without turning the GPU off.
    if !backend.gpu.as_ref().is_some_and(|gpu| {
        gpu.fits_develop(w, h, &params)
            && gpu.fits_filters(
                w,
                h,
                filters,
                finish.scale,
                weights
                    .as_deref()
                    .map_or(0, develop::masks::MaskWeights::groups),
            )
            && if stages.judge_only {
                gpu.fits_judge(w, h, finish.crop)
            } else {
                gpu.fits_present(w, h, finish.crop)
            }
    }) {
        return Ok(None);
    }
    let photo = match resident_photo {
        Some(buffer) => develop::gpu::ResidentPhoto::Gpu {
            meta: &toned_image,
            key: image_key,
            buffer,
        },
        None => develop::gpu::ResidentPhoto::Cpu(&toned_image),
    };
    let Some(samples) = backend.run_resident(cancel, |gpu| {
        gpu.scoped(|gpu| gpu.sample(&photo, sampling, (w, h), key, cancel))
    }) else {
        return Ok(None);
    };
    let input = develop::gpu::Input::Device(&samples);
    let (threshold, histogram, marks) = (stages.threshold, stages.histogram, stages.hdr_marks);
    use crate::develop::preview_renderer::MasterView;
    if stages.judge_only {
        return Ok(backend
            .run(cancel, |gpu| {
                gpu.judge_histogram(input, &params, r, finish, filter_in, cancel)
            })
            .map(Rendering::Histogram));
    }
    let display = display.expect("present requires a display");
    Ok(match stages.hdr {
        Some(_) if let Some(view) = backend.master => match view {
            MasterView::ReadBack => backend
                .run(cancel, |gpu| {
                    gpu.master_hdr(input, &params, r, finish, filter_in, cancel)
                })
                .map(Rendering::Master),
            MasterView::Presented(side, judge) => backend
                .run(cancel, |gpu| {
                    gpu.present_hdr_view(
                        input, &params, r, finish, display, side, judge, filter_in, cancel,
                    )
                })
                .map(|f| Rendering::Frame(Box::new(f))),
        },
        Some(headroom) => backend
            .run(cancel, |gpu| {
                gpu.present_hdr(
                    input, &params, r, finish, display, headroom, marks, filter_in, cancel,
                )
            })
            .map(|f| Rendering::Hdr(Box::new(f))),
        None => backend
            .run(cancel, |gpu| {
                gpu.present(
                    input, &params, r, finish, display, threshold, histogram, filter_in, cancel,
                )
            })
            .map(|f| Rendering::Frame(Box::new(f))),
    })
}
/// Output framing for a pyramid-level render: either an integer sub-region of a
/// whole-frame output (Fit / Fit draft), or a reduced preview of a full-resolution
/// `region` inside `full` stretched to `output` pixels (100% region draft).
#[derive(Clone, Copy)]
pub(crate) enum LevelFrame {
    Whole {
        size: (u32, u32),
        region: [u32; 4],
    },
    Subrect {
        full: (u32, u32),
        region: [u32; 4],
        output: (u32, u32),
    },
}

struct LevelPlan {
    geometry: Geometry,
    base: [u32; 4],
    mark_region: [u32; 4],
    spread: f32,
    finish: develop::gpu::Finish,
}

fn level_plan(
    level: &CameraImage,
    r: &Recipe,
    filters: &develop::filters::ResolvedFilters,
    level_scale: f32,
    frame: LevelFrame,
) -> Result<LevelPlan> {
    let mut g = Geometry::new(level, r, 0);
    match frame {
        LevelFrame::Whole { size, region } => {
            let footprint = g.width.max(g.height) as f32 / size.0.max(size.1) as f32;
            (g.width, g.height) = size;
            let scale = level_scale / footprint;
            let sigma = Sharpener::new(r).sigma * scale;
            let [x, y, w, h] = region;
            ensure!(
                w > 0
                    && h > 0
                    && x.checked_add(w).is_some_and(|v| v <= size.0)
                    && y.checked_add(h).is_some_and(|v| v <= size.1),
                "Invalid viewport region"
            );
            let (halo_x, halo_y, align) = pipeline_halo(r, filters, sigma, scale, 0);
            let base = expand_region(region, [size.0, size.1], halo_x, halo_y, align);
            let [left, top, _, _] = base;
            let spread = develop::pipeline::footprint_spread(footprint);
            let finish = develop::gpu::Finish {
                sigma,
                origin: [left, top],
                full: [size.0, size.1],
                scale,
                crop: [x - left, y - top, w, h],
            };
            Ok(LevelPlan {
                geometry: g,
                base,
                mark_region: region,
                spread,
                finish,
            })
        }
        LevelFrame::Subrect {
            full: (fw, fh),
            region: [x, y, w, h],
            output: (pw, ph),
        } => {
            ensure!(
                w > 0
                    && h > 0
                    && pw > 0
                    && ph > 0
                    && x.checked_add(w).is_some_and(|v| v <= fw)
                    && y.checked_add(h).is_some_and(|v| v <= fh),
                "Invalid viewport region"
            );
            let scale_x = pw as f32 / w as f32;
            let scale_y = ph as f32 / h as f32;
            let eff_w = (fw as f32 * scale_x).max(pw as f32);
            let eff_h = (fh as f32 * scale_y).max(ph as f32);
            let footprint = g.width.max(g.height) as f32 / eff_w.max(eff_h);
            let scale = level_scale / footprint;
            let sigma = Sharpener::new(r).sigma * scale;
            let (halo_x, halo_y, align) = pipeline_halo(r, filters, sigma, scale, 0);
            let avail_l = ((x as u64 * pw as u64) / w as u64) as u32;
            let avail_t = ((y as u64 * ph as u64) / h as u64) as u32;
            let avail_r = (((fw - x - w) as u64 * pw as u64) / w as u64) as u32;
            let avail_b = (((fh - y - h) as u64 * ph as u64) / h as u64) as u32;
            let mut halo_l = halo_x.min(avail_l);
            let mut halo_t = halo_y.min(avail_t);
            if align > 1 {
                // Use the exact same `avail_l`/`avail_t` integer origin for phase
                // alignment so `halo_l + rem_x <= avail_l` always holds and
                // `origin_x`/`origin_y` remain aligned even at the image edge.
                let rem_x = (avail_l - halo_l) % align;
                if rem_x != 0 {
                    halo_l += rem_x;
                }
                let rem_y = (avail_t - halo_t) % align;
                if rem_y != 0 {
                    halo_t += rem_y;
                }
            }
            let halo_r = halo_x.min(avail_r);
            let halo_b = halo_y.min(avail_b);
            let bw = halo_l + pw + halo_r;
            let bh = halo_t + ph + halo_b;
            let step_u = (w as f64 / pw as f64) / fw as f64;
            let step_v = (h as f64 / ph as f64) / fh as f64;
            let u0 = ((x as f64 / fw as f64) - halo_l as f64 * step_u) as f32;
            let v0 = ((y as f64 / fh as f64) - halo_t as f64 * step_v) as f32;
            let u1 = (((x + w) as f64 / fw as f64) + halo_r as f64 * step_u) as f32;
            let v1 = (((y + h) as f64 / fh as f64) + halo_b as f64 * step_v) as f32;
            g.subrect([u0, v0, u1, v1], bw, bh);
            let base = [0, 0, bw, bh];
            let crop = [halo_l, halo_t, pw, ph];
            let origin_x = avail_l - halo_l;
            let origin_y = avail_t - halo_t;
            let full_w = (eff_w.round() as u32).max(origin_x + bw);
            let full_h = (eff_h.round() as u32).max(origin_y + bh);
            let spread = develop::pipeline::footprint_spread(footprint);
            let finish = develop::gpu::Finish {
                sigma,
                origin: [origin_x, origin_y],
                full: [full_w, full_h],
                scale,
                crop,
            };
            Ok(LevelPlan {
                geometry: g,
                base,
                mark_region: crop,
                spread,
                finish,
            })
        }
    }
}

/// Fit and zoomed-out previews from a pyramid level (see `pyramid.rs`). Each output
/// pixel is developed once, from the level sampled over the pixel's footprint, and
/// radius-based effects are scaled to the output, so the result approximates the
/// full-resolution render resized to `frame` at a fraction of the cost. `full` is the
/// full-resolution image the level was reduced from.
///
/// `r` is the recipe resolved for the photo ([`Resolved::recipe`]); the level's own
/// geometry, footprint and keys are its.
pub(crate) fn render_level(
    level: &Arc<CameraImage>,
    full: &Retouched,
    r: &Recipe,
    frame: LevelFrame,
    cancel: Cancel<'_>,
    stages: &mut Stages,
) -> Result<Rendering> {
    render_level_for(level, FullPhoto::Cpu(full), r, frame, cancel, stages)?
        .ok_or_else(|| anyhow::anyhow!("CPU measurement copy unavailable"))
}
/// As [`render_level`], accepting [`FullPhoto`] so a Fit level built from a GPU-only
/// denoised buffer can share its GPU measurement copy without materializing the
/// full-resolution CPU denoised photo. Returns `Ok(None)` only if a GPU measurement copy
/// failed, letting the caller fall back to the CPU copy.
pub(crate) fn render_level_for(
    level: &Arc<CameraImage>,
    full: FullPhoto<'_>,
    r: &Recipe,
    frame: LevelFrame,
    cancel: Cancel<'_>,
    stages: &mut Stages,
) -> Result<Option<Rendering>> {
    check_cancel(cancel)?;
    // The level's pixels per pixel of the photo, which a reduced decode is smaller than.
    let (full_w, full_h) = full.dims();
    let level_scale =
        level.width.max(level.height) as f32 / full_w.max(full_h) as f32 * full.photo_scale();
    let plan = level_plan(level, r, stages.filters, level_scale, frame)?;
    check_cancel(cancel)?;
    let g = &plan.geometry;
    let base = plan.base;
    let spread = plan.spread;
    let finish = &plan.finish;
    let frame = render_resident(
        ResidentInput::Cpu(level),
        full,
        r,
        level_scale,
        g,
        base,
        spread,
        finish,
        cancel,
        stages,
    )?;
    if let Some(frame) = frame {
        return Ok(Some(frame));
    }
    let Some((mut toned, tonal_recipe)) = local_stage_for(
        level,
        full,
        r,
        level_scale,
        cancel,
        Some(stages.cache),
        Some(stages.backend),
    )?
    else {
        return Ok(None);
    };
    toned.measure_crop = stages.measure_crop;
    let photo_size = full.photo_dimensions();
    let frame = develop::pipeline::render_display(
        &toned,
        &tonal_recipe,
        r,
        g,
        base,
        photo_size,
        spread,
        finish,
        cancel,
        stages,
    )?;
    if let Some(frame) = frame {
        return Ok(Some(frame));
    }
    if stages.hdr.is_some() {
        return Err(HdrNotOnGpu.into());
    }
    let space = stages.space();
    let threshold = stages.judged();
    let filters = stages.filters;
    let mut notices = Vec::new();
    let (mut out, weights) = develop::render_base(
        &toned,
        &tonal_recipe,
        g,
        base,
        (finish.origin, finish.full),
        photo_size,
        spread,
        finish.scale,
        filters,
        &mut notices,
        cancel,
        Some(stages),
        space,
    )?;
    sharpen_with_radius(&mut out, r, finish.sigma, weights.as_deref(), space, cancel)?;
    local_noise(&mut out, weights.as_deref(), space);
    crate::develop::effects::spatial_finish_scaled(
        &mut out,
        r,
        finish.origin,
        finish.full,
        finish.scale,
        space,
    );
    let visualize_range = r
        .point_colors
        .iter()
        .any(|p| p.view != crate::model::point_color::SwatchView::Adjust);
    if !visualize_range && filters.has_finish() {
        filters.apply_cpu_finish_sdr(
            &mut out.pixels,
            out.width as usize,
            out.height as usize,
            finish.origin,
            finish.full,
            photo_size,
            finish.scale,
            space,
            weights.as_deref(),
            cancel,
            &mut notices,
        )?;
    }
    stages.filter_notices.extend(notices);
    check_cancel(cancel)?;
    let mut out = crop(out, finish.crop);
    if threshold {
        develop::threshold::mark_outside(&mut out, level, r, g, plan.mark_region);
    }
    Ok(Some(Rendering::pixels(out)))
}
/// Renders a level-0 Fit view (`k == 0`) directly from a GPU-only denoised buffer when
/// the resident GPU path covers the recipe, avoiding a full-resolution CPU readback.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_resident_gpu_level(
    recovered: &Arc<CameraImage>,
    tag: &Arc<develop::stage_cache::GpuImageTag>,
    ca_applied: bool,
    buffer: wgpu::Buffer,
    r: &Recipe,
    frame: LevelFrame,
    cancel: Cancel<'_>,
    stages: &mut Stages,
) -> Result<Option<Rendering>> {
    check_cancel(cancel)?;
    let level_scale = recovered.photo_scale();
    let plan = level_plan(recovered, r, stages.filters, level_scale, frame)?;
    check_cancel(cancel)?;
    render_resident(
        ResidentInput::Gpu {
            meta: recovered,
            key: develop::stage_cache::ImageKey::gpu(tag),
            buffer,
        },
        FullPhoto::GpuDenoised {
            recovered,
            tag,
            ca_applied,
        },
        r,
        level_scale,
        &plan.geometry,
        plan.base,
        plan.spread,
        &plan.finish,
        cancel,
        stages,
    )
}
/// Renders a 100% region or unresized full-resolution preview directly from a GPU-only
/// denoised buffer when the resident GPU path covers the recipe. Returns `Ok(None)` when
/// any prerequisite fails or the render must fall back to a CPU copy.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_resident_gpu_preview(
    recovered: &Arc<CameraImage>,
    tag: &Arc<develop::stage_cache::GpuImageTag>,
    ca_applied: bool,
    buffer: wgpu::Buffer,
    resolved: &Resolved,
    max_edge: u32,
    region: Option<[u32; 4]>,
    cancel: Cancel<'_>,
    stages: &mut Stages,
) -> Result<Option<Rendering>> {
    cancel.check("Render superseded")?;
    let r = resolved.recipe.as_ref();
    let g = resolved.geometry;
    let scale = recovered.photo_scale();
    let sigma = Sharpener::new(r).sigma * scale;
    let [x, y, w, h] = region.unwrap_or([0, 0, g.width, g.height]);
    ensure!(
        w > 0
            && h > 0
            && x.checked_add(w).is_some_and(|v| v <= g.width)
            && y.checked_add(h).is_some_and(|v| v <= g.height),
        "Invalid viewport region"
    );
    let unresized =
        region.is_some() || output_size(g.width, g.height, max_edge) == (g.width, g.height);
    if !unresized {
        return Ok(None);
    }
    let filters = stages.filters;
    let (halo_x, halo_y, align) = pipeline_halo(r, filters, sigma, scale, 0);
    let base = expand_region([x, y, w, h], [g.width, g.height], halo_x, halo_y, align);
    let [left, top, _, _] = base;
    let finish = develop::gpu::Finish {
        sigma,
        origin: [left, top],
        full: [g.width, g.height],
        scale,
        crop: [x - left, y - top, w, h],
    };
    render_resident(
        ResidentInput::Gpu {
            meta: recovered,
            key: develop::stage_cache::ImageKey::gpu(tag),
            buffer,
        },
        FullPhoto::GpuDenoised {
            recovered,
            tag,
            ca_applied,
        },
        r,
        scale,
        &g,
        base,
        0.,
        &finish,
        cancel,
        stages,
    )
}
pub(super) fn crop(im: Rendered, [x, y, w, h]: [u32; 4]) -> Rendered {
    if (x, y, w, h) == (0, 0, im.width, im.height) {
        return im;
    }
    let pixels = (0..h)
        .flat_map(|row| {
            let a = ((y + row) * im.width + x) as usize;
            im.pixels[a..a + w as usize].iter().copied()
        })
        .collect();
    Rendered {
        width: w,
        height: h,
        pixels,
    }
}
pub fn render(
    im: &CameraImage,
    r: &ValidRecipe,
    max_edge: u32,
    region: Option<[u32; 4]>,
    cancel: Cancel<'_>,
) -> Result<Rendered> {
    let srgb = crate::color::OutputSpace::Srgb;
    let empty = crate::develop::filters::ResolvedFilters::none();
    let mut notices = Vec::new();
    render_preview(
        im,
        &resolve(im, r),
        None,
        max_edge,
        region,
        srgb,
        &empty,
        &mut notices,
        cancel,
        None,
    )
    .and_then(Rendering::into_pixels)
}
/// [`render`](fn@render) of `region` of a photo whose AI Denoise source is `ai`.
pub fn render_region_with_ai(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    region: [u32; 4],
    cancel: Cancel<'_>,
) -> Result<Rendered> {
    let (im, ai) = crate::develop::effective_base(im, r, ai);
    let srgb = crate::color::OutputSpace::Srgb;
    let empty = crate::develop::filters::ResolvedFilters::none();
    let mut notices = Vec::new();
    render_preview(
        im,
        &resolve(im, r),
        ai,
        0,
        Some(region),
        srgb,
        &empty,
        &mut notices,
        cancel,
        None,
    )
    .and_then(Rendering::into_pixels)
}
/// [`render`](fn@render) of a photo whose AI Denoise source is `ai`.
pub fn render_with_ai(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    cancel: Cancel<'_>,
) -> Result<Rendered> {
    let (im, ai) = crate::develop::effective_base(im, r, ai);
    let srgb = crate::color::OutputSpace::Srgb;
    let empty = crate::develop::filters::ResolvedFilters::none();
    let mut notices = Vec::new();
    render_preview(
        im,
        &resolve(im, r),
        ai,
        max_edge,
        None,
        srgb,
        &empty,
        &mut notices,
        cancel,
        None,
    )
    .and_then(Rendering::into_pixels)
}
/// [`render_with_ai`] with resolved extension filters, returning both the rendered
/// image and any runtime filter notices.
pub fn render_with_filters(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    region: Option<[u32; 4]>,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<(Rendered, Vec<crate::develop::filters::FilterNotice>)> {
    let (im, ai) = crate::develop::effective_base(im, r, ai);
    let srgb = crate::color::OutputSpace::Srgb;
    let mut notices = Vec::new();
    let out = render_preview(
        im,
        &resolve(im, r),
        ai,
        max_edge,
        region,
        srgb,
        filters,
        &mut notices,
        cancel,
        None,
    )
    .and_then(Rendering::into_pixels)?;
    Ok((out, notices))
}
/// [`render_with_ai`] for an export in `space`: on the CPU, with no stage cache or GPU.
/// Point Color's Visualize Range, a preview's view that grays encoded sRGB, is never
/// exported.
pub fn render_export(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    space: crate::color::OutputSpace,
    cancel: Cancel<'_>,
) -> Result<crate::develop::ExportImage> {
    let empty = crate::develop::filters::ResolvedFilters::none();
    let (img, _) = render_export_with_filters(im, r, ai, max_edge, space, &empty, cancel)?;
    Ok(img)
}
/// [`render_export`] with resolved extension filters, returning both the exported
/// image and any runtime filter notices.
pub fn render_export_with_filters(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    space: crate::color::OutputSpace,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<(
    crate::develop::ExportImage,
    Vec<crate::develop::filters::FilterNotice>,
)> {
    render_export_with_sharpening(im, r, ai, max_edge, space, filters, None, cancel)
}
/// [`render_export_with_filters`] with optional post-resize output sharpening
/// applied to the final pixels in `space`.
#[allow(clippy::too_many_arguments)]
pub fn render_export_with_sharpening(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    space: crate::color::OutputSpace,
    filters: &crate::develop::filters::ResolvedFilters,
    output_sharpening: Option<crate::model::output_sharpening::OutputSharpenParams>,
    cancel: Cancel<'_>,
) -> Result<(
    crate::develop::ExportImage,
    Vec<crate::develop::filters::FilterNotice>,
)> {
    if let Some(params) = &output_sharpening {
        params.validate()?;
    }
    let (im, ai) = crate::develop::effective_base(im, r, ai);
    use crate::model::point_color::{SwatchView, without_visualization};
    let (stripped, checked);
    let r = if r.point_colors.iter().any(|p| p.view != SwatchView::Adjust) {
        let mut recipe = (**r).clone();
        without_visualization(&mut recipe.point_colors);
        stripped = recipe;
        checked = stripped.checked()?;
        &checked
    } else {
        r
    };
    let mut notices = Vec::new();
    let out = render_preview(
        im,
        &resolve(im, r),
        ai,
        max_edge,
        None,
        space,
        filters,
        &mut notices,
        cancel,
        None,
    )?;
    let mut pixels = out.into_pixels()?;
    if let Some(params) = &output_sharpening {
        output_sharpen(&mut pixels, params, space, cancel)?;
    }
    Ok((
        crate::develop::ExportImage::rendered_in(pixels, space),
        notices,
    ))
}
/// Renders `im` in `space` for tone and color measurement, marking pixels
/// outside the photo (uncovered Transform, manual distortion, or panorama
/// corners) as `NaN` so they are excluded from clipping, histograms, and
/// regions instead of reading as clipped white. When downscaling a render with
/// uncovered pixels, averages only finite pixels so outside white never bleeds
/// into interior edge pixels.
#[allow(clippy::too_many_arguments)]
pub fn render_measure_with_filters(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    space: crate::color::OutputSpace,
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
    filters: &crate::develop::filters::ResolvedFilters,
    cancel: Cancel<'_>,
) -> Result<(
    crate::develop::ExportImage,
    Vec<crate::develop::filters::FilterNotice>,
    Option<String>,
)> {
    use crate::model::point_color::{SwatchView, without_visualization};
    let (stripped, checked);
    let r = if r.point_colors.iter().any(|p| p.view != SwatchView::Adjust) {
        let mut recipe = (**r).clone();
        without_visualization(&mut recipe.point_colors);
        stripped = recipe;
        checked = stripped.checked()?;
        &checked
    } else {
        r
    };
    let mut sdr_fallback = None;
    if sdr_rendition == crate::model::hdr::SdrRenditionMode::CameraRaw && r.hdr.is_active() {
        let (maybe_image, notices, fallback) = super::hdr::render_camera_raw_sdr_for_measure(
            im, r, ai, max_edge, space, filters, cancel,
        )?;
        if let Some(image) = maybe_image {
            return Ok((image, notices, None));
        }
        sdr_fallback = fallback;
    }
    let (im, ai) = develop::effective_base(im, r, ai);
    let resolved = resolve(im, r);
    let g = resolved.geometry;
    let may_uncover = g.uncovers() || im.metadata.coverage.is_some();
    let mut notices = Vec::new();
    let out = render_preview(
        im,
        &resolved,
        ai,
        if may_uncover { 0 } else { max_edge },
        None,
        space,
        filters,
        &mut notices,
        cancel,
        None,
    )?;
    let mut pixels = out.into_pixels()?;
    if may_uncover {
        develop::threshold::mark_outside(
            &mut pixels,
            im,
            resolved.recipe.as_ref(),
            &g,
            [0, 0, g.width, g.height],
        );
        pixels = resize_masked(pixels, max_edge);
    }
    Ok((
        crate::develop::ExportImage::rendered_in(pixels, space),
        notices,
        sdr_fallback,
    ))
}
/// `im` rendered with `resolved` (from [`resolve`] of `im`): the whole photo within
/// `max_edge`, or `region` at 100%, encoded in `space`. A render with `stages`, the
/// preview's GPU and caches, is in their space: sRGB, or ProPhoto for a threshold view.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_preview(
    im: &CameraImage,
    resolved: &Resolved,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    region: Option<[u32; 4]>,
    space: crate::color::OutputSpace,
    filters: &crate::develop::filters::ResolvedFilters,
    runtime_notices: &mut Vec<crate::develop::filters::FilterNotice>,
    cancel: Cancel<'_>,
    mut stages: Option<&mut Stages>,
) -> Result<Rendering> {
    ensure!(
        stages.as_ref().is_none_or(|s| s.space() == space),
        "A preview renders in its stages' space"
    );
    cancel.check("Render superseded")?;
    let r = resolved.recipe.as_ref();
    let g = resolved.geometry;
    // A display shows the render unresized; a Fit smaller than the photo comes from
    // the pyramid instead (`PreviewRenderer::render_fit`).
    let unresized =
        region.is_some() || output_size(g.width, g.height, max_edge) == (g.width, g.height);
    let source = match stages.as_deref_mut() {
        Some(s) => {
            let keep_resident = keep_resident_on_readback(
                r,
                im,
                s.hdr.is_some(),
                s.display.is_some() || s.judge_only,
                unresized,
                filters,
            );
            resolved.source_with_backend(
                im,
                ai,
                cancel,
                Some(&mut *s.retouch),
                Some(&mut *s.backend),
                keep_resident,
            )?
        }
        None => resolved.source(im, ai, cancel, None)?,
    };
    // Output pixels per pixel of the photo: below 1 for a reduced decode.
    let scale = im.photo_scale();
    let sigma = Sharpener::new(r).sigma * scale;
    let [x, y, w, h] = region.unwrap_or([0, 0, g.width, g.height]);
    ensure!(
        w > 0
            && h > 0
            && x.checked_add(w).is_some_and(|v| v <= g.width)
            && y.checked_add(h).is_some_and(|v| v <= g.height),
        "Invalid viewport region"
    );
    let (halo_x, halo_y, align) = pipeline_halo(r, filters, sigma, scale, 0);
    let base = expand_region([x, y, w, h], [g.width, g.height], halo_x, halo_y, align);
    let [left, top, _, _] = base;
    // Highlight recovery is prepared once per decoded image by the caller; see CameraImage.
    cancel.check("Render superseded")?;
    if unresized && let Some(stages) = stages.as_mut() {
        let finish = develop::gpu::Finish {
            sigma,
            origin: [left, top],
            full: [g.width, g.height],
            scale,
            crop: [x - left, y - top, w, h],
        };
        let frame = render_resident(
            ResidentInput::Cpu(&source.image),
            FullPhoto::Cpu(&source),
            r,
            scale,
            &g,
            base,
            0.,
            &finish,
            cancel,
            stages,
        )?;
        if let Some(frame) = frame {
            return Ok(frame);
        }
    }
    let (mut toned, tonal_recipe) = match stages.as_deref_mut() {
        Some(s) => local_stage(
            &source.image,
            &source,
            r,
            scale,
            cancel,
            Some(&mut *s.cache),
            Some(&mut *s.backend),
        )?,
        None => local_stage(&source.image, &source, r, scale, cancel, None, None)?,
    };
    toned.measure_crop = stages.as_ref().and_then(|s| s.measure_crop);
    let photo_size = develop::filters::photo_dimensions(im);
    if unresized && let Some(stages) = stages.as_mut() {
        let finish = develop::gpu::Finish {
            sigma,
            origin: [left, top],
            full: [g.width, g.height],
            scale,
            crop: [x - left, y - top, w, h],
        };
        let frame = develop::pipeline::render_display(
            &toned,
            &tonal_recipe,
            r,
            &g,
            base,
            photo_size,
            0.,
            &finish,
            cancel,
            stages,
        )?;
        if let Some(frame) = frame {
            return Ok(frame);
        }
    }
    if stages.as_ref().is_some_and(|s| s.hdr.is_some()) {
        return Err(HdrNotOnGpu.into());
    }
    let (mut out, weights) = develop::render_base(
        &toned,
        &tonal_recipe,
        &g,
        base,
        ([base[0], base[1]], [g.width, g.height]),
        photo_size,
        0.,
        scale,
        filters,
        runtime_notices,
        cancel,
        stages.as_deref_mut(),
        space,
    )?;
    let local_finish = weights
        .as_ref()
        .is_some_and(|w| w.uses(&[slot::SHARPNESS, slot::NOISE]));
    let spatial = r.effects.grain != 0.
        || crate::develop::effects::PostCropVignette::is_paint_overlay_active(&r.effects)
        || local_finish
        || filters.has_finish();
    let mut gpu_sharpened = false;
    let edge = if region.is_some() { 0 } else { max_edge };
    // The GPU's finish sharpens sRGB luminance; another space finishes on the CPU.
    let srgb = space == crate::color::OutputSpace::Srgb;
    if !spatial
        && srgb
        && let Some(finished) = stages
            .as_mut()
            .and_then(|s| s.backend.finish(&out, r, sigma, edge, cancel))
    {
        if region.is_none() {
            return Ok(Rendering::pixels(finished));
        }
        out = finished;
        gpu_sharpened = true;
    }
    cancel.check("Render superseded")?;
    if !gpu_sharpened {
        sharpen_with_radius(&mut out, r, sigma, weights.as_deref(), space, cancel)?;
        local_noise(&mut out, weights.as_deref(), space);
    }
    crate::develop::effects::spatial_finish_scaled(
        &mut out,
        r,
        [left, top],
        [g.width, g.height],
        scale,
        space,
    );
    let visualize_range = r
        .point_colors
        .iter()
        .any(|p| p.view != crate::model::point_color::SwatchView::Adjust);
    if !visualize_range && filters.has_finish() {
        filters.apply_cpu_finish_sdr(
            &mut out.pixels,
            out.width as usize,
            out.height as usize,
            [left, top],
            [g.width, g.height],
            photo_size,
            scale,
            space,
            weights.as_deref(),
            cancel,
            runtime_notices,
        )?;
    }
    cancel.check("Render superseded")?;
    // A judged render (a threshold view's) is marked on the grid it sampled, which needs it
    // unresized: a Fit smaller than the photo comes from the pyramid
    // (`render_level_for`), and a resize would blend the marks into their neighbors.
    if stages.as_ref().is_some_and(|s| s.judged()) {
        let mut out = crop(out, [x - left, y - top, w, h]);
        develop::threshold::mark_outside(&mut out, &source.image, r, &g, [x, y, w, h]);
        return Ok(Rendering::pixels(out));
    }
    if region.is_some() {
        Ok(Rendering::pixels(crop(out, [x - left, y - top, w, h])))
    } else {
        // Spatial effects retain their CPU reference implementation. Resize can
        // still use compute after those effects, without sharpening twice.
        if spatial && srgb {
            let mut finished_recipe = r.clone();
            finished_recipe.sharpening = 0.;
            let finished = stages.as_mut().and_then(|s| {
                s.backend
                    .finish(&out, &finished_recipe, sigma, max_edge, cancel)
            });
            if let Some(finished) = finished {
                return Ok(Rendering::pixels(finished));
            }
            cancel.check("Render superseded")?;
        }
        Ok(Rendering::pixels(resize(out, max_edge)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_data::{CameraImage, Metadata};
    use crate::camera_profiles::CameraProfile;
    use crate::model::masks::{BrushStroke, LocalAdjust, MaskComponent, MaskGroup, MaskShape};

    #[test]
    fn keep_resident_on_readback_is_true_only_for_auto_mask_resident_path() {
        let metadata = Metadata {
            width: 32,
            height: 32,
            wb: [1.; 3],
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        };
        let im = CameraImage {
            width: 32,
            height: 32,
            pixels: vec![[0.2; 3]; 32 * 32].into(),
            metadata: metadata.clone(),
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let profile = Arc::new(
            CameraProfile::camera_matrix_default(&metadata)
                .unwrap()
                .with_test_tables(),
        );
        let plain = Recipe {
            profile: Some(profile),
            ..Default::default()
        };
        // A plain GPU-eligible recipe only reaches `readback_denoised` after `render_resident`
        // already declined (e.g. region > 24.4 MP `fits_develop`), so keeping its buffer would
        // pin an unused full-size GPU allocation.
        let empty = crate::develop::filters::ResolvedFilters::none();
        assert!(resident_gpu_eligible(&plain, &im, false, &empty));
        assert!(!keep_resident_on_readback(
            &plain, &im, false, true, true, &empty
        ));

        let mut auto_mask = plain;
        auto_mask.masks.push(MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Brush {
                strokes: vec![BrushStroke {
                    points: Arc::from([[0.5, 0.5]]),
                    radius: 0.1,
                    feather: 0.5,
                    flow: 1.,
                    density: 1.,
                    erase: false,
                    auto_mask: true,
                }],
            })],
            adjust: LocalAdjust {
                exposure: 0.3,
                ..Default::default()
            },
            ..Default::default()
        });
        assert!(!resident_gpu_eligible(&auto_mask, &im, false, &empty));
        assert!(keep_resident_on_readback(
            &auto_mask, &im, false, true, true, &empty
        ));
        assert!(!keep_resident_on_readback(
            &auto_mask, &im, false, false, true, &empty
        ));
        assert!(!keep_resident_on_readback(
            &auto_mask, &im, false, true, false, &empty
        ));

        // Adding Texture or mask Clarity disqualifies keeping the unretouched buffer.
        let mut with_texture = auto_mask.clone();
        with_texture.effects.texture = 0.2;
        assert!(!keep_resident_on_readback(
            &with_texture,
            &im,
            false,
            true,
            true,
            &empty
        ));
        let mut with_clarity = auto_mask;
        with_clarity.masks[0].adjust.clarity = 0.2;
        assert!(!keep_resident_on_readback(
            &with_clarity,
            &im,
            false,
            true,
            true,
            &empty
        ));
    }
}
