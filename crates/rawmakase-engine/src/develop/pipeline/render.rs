//! The render entry points, from a whole photo to a region, and the samples the panels read.
use super::*;
use rawmakase_cancel::Cancel;

/// Shared full/preview renderer. Geometry is sampled in rows; no full-sized intermediate color image.
/// Stops with an error once `cancel` is set.
pub fn render(
    im: &CameraImage,
    r: &ValidRecipe,
    max_edge: u32,
    cancel: Cancel<'_>,
) -> Result<Rendered> {
    crate::develop::quality::render(im, r, max_edge, None, cancel)
}
/// [`render`](fn@render) of a photo with AI Denoise: `ai` is its source, resolved by
/// the caller (`None` renders without AI Denoise whatever the recipe says, as a preview
/// does before a result is ready; exports must not pass `None` for a recipe that has it).
pub fn render_with_ai(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    cancel: Cancel<'_>,
) -> Result<Rendered> {
    crate::develop::quality::render_with_ai(im, r, ai, max_edge, cancel)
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
    crate::develop::quality::render_with_filters(im, r, ai, max_edge, region, filters, cancel)
}
/// [`render_with_ai`] for an export in `space`, on the CPU: the color stage ends in
/// `space` and every finishing stage works on its values.
pub fn render_export(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
    space: crate::color::OutputSpace,
    cancel: Cancel<'_>,
) -> Result<crate::develop::ExportImage> {
    crate::develop::quality::render_export(im, r, ai, max_edge, space, cancel)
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
    crate::develop::quality::render_export_with_filters(im, r, ai, max_edge, space, filters, cancel)
}
/// [`render_export_with_filters`] with optional post-resize output sharpening.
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
    crate::develop::quality::render_export_with_sharpening(
        im,
        r,
        ai,
        max_edge,
        space,
        filters,
        output_sharpening,
        cancel,
    )
}
pub fn render_region(im: &CameraImage, r: &ValidRecipe, region: [u32; 4]) -> Result<Rendered> {
    crate::develop::quality::render(im, r, 0, Some(region), Cancel::NEVER)
}
/// [`render_region`] of a photo whose AI Denoise source is `ai`.
pub fn render_region_with_ai(
    im: &CameraImage,
    r: &ValidRecipe,
    ai: Option<&crate::develop::AiSource>,
    region: [u32; 4],
) -> Result<Rendered> {
    crate::develop::quality::render_region_with_ai(im, r, ai, region, Cancel::NEVER)
}
/// Unsharpened render of `region` of the output described by `g`, and the mask weights
/// the finishing stages need. A `spread` above zero averages each sample over a
/// footprint (see [`footprint_spread`]).
///
/// With a `cache`, the geometry, lens-warp and noise-reduction samples are kept, so a
/// following render that only changes color and tone reruns the per-pixel stage alone.
/// A `backend` with a GPU runs that stage there when the port covers the recipe.
///
/// The pixels are encoded in `space`. With `stages`, the preview's GPU and caches, it
/// is theirs: sRGB, or ProPhoto for a threshold view. An export in another space never
/// reaches them.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_base(
    toned: &Toned,
    r: &Recipe,
    g: &Geometry,
    region: [u32; 4],
    filter_frame: ([u32; 2], [u32; 2]),
    photo_size: [u32; 2],
    spread: f32,
    render_scale: f32,
    filters: &crate::develop::filters::ResolvedFilters,
    runtime_notices: &mut Vec<crate::develop::filters::FilterNotice>,
    cancel: Cancel<'_>,
    stages: Option<&mut crate::develop::preview_renderer::Stages>,
    space: crate::color::OutputSpace,
) -> Result<(Rendered, Option<Arc<MaskWeights>>)> {
    ensure!(
        stages.as_ref().is_none_or(|s| s.space() == space),
        "A preview renders in its stages' space"
    );
    let mut base = r.clone();
    base.sharpening = 0.;
    let im = toned.source();
    let visualize_range = base.visualizes_range();
    let run_sdr_display_filters =
        !base.hdr.is_active() && filters.has_display() && !visualize_range;
    let output_kind = if run_sdr_display_filters {
        PixelOutput::DisplayLinearRec2020
    } else {
        PixelOutput::Display
    };
    let masked = crate::develop::masks::active_masks(&base.masks, filters)
        .next()
        .is_some();
    let vignette_frame = crate::develop::effects::VignetteFrame {
        buf_width: region[2],
        origin: filter_frame.0,
        full: filter_frame.1,
    };
    let Some(stages) = stages else {
        if !masked && !run_sdr_display_filters {
            return Ok((
                render_region_inner_framed(
                    im,
                    &base,
                    g,
                    region,
                    vignette_frame,
                    spread,
                    cancel,
                    space,
                )?,
                None,
            ));
        }
        base.validate()?;
        let samples = Arc::new(sample_region(im, &base, g, region, spread, cancel)?);
        let weights = mask_weights(
            toned,
            &base,
            filters,
            g,
            region,
            spread,
            Some(&samples),
            None,
            cancel,
        )?;
        let samples = detail(
            toned,
            &base,
            samples,
            weights.as_deref(),
            None,
            None,
            cancel,
        )?;
        let mut out = develop_samples_to(
            im,
            &base,
            &samples,
            cancel,
            weights.as_deref(),
            output_kind,
            space,
            Some(vignette_frame),
        )?;
        if run_sdr_display_filters {
            filters.apply_cpu_display_sdr(
                &mut out.pixels,
                out.width as usize,
                out.height as usize,
                filter_frame.0,
                filter_frame.1,
                photo_size,
                render_scale,
                space,
                weights.as_deref(),
                cancel,
                runtime_notices,
            )?;
        }
        return Ok((out, weights));
    };
    base.validate()?;
    let key = crate::develop::stage_cache::SampleKey::new(toned, &base, g, region, spread);
    let samples = stages.cache.samples.get_or_try(key, Samples::bytes, || {
        sample_region(im, &base, g, region, spread, cancel)
    })?;
    let weights = mask_weights(
        toned,
        &base,
        filters,
        g,
        region,
        spread,
        Some(&samples),
        Some(&mut *stages),
        cancel,
    )?;
    let samples = detail(
        toned,
        &base,
        samples,
        weights.as_deref(),
        Some(&mut *stages.cache),
        Some(&mut *stages.backend),
        cancel,
    )?;
    let backend = &mut *stages.backend;
    if !run_sdr_display_filters
        && backend.has_gpu()
        && let Some(mut params) = {
            let mut gpu_laplacian = |logs: &[f32], w: usize, h: usize, levels: usize, sym: bool| {
                backend.local_laplacian(logs, w, h, levels, sym)
            };
            pixel_params::pixel_params_with(im, &base, Some(&mut gpu_laplacian)).map(|mut p| {
                p.space = space;
                p.set_vignette(&base, vignette_frame);
                p
            })
        }
        && params.set_masks(im, &base, weights.as_deref())
        && let Some(out) = backend.develop(&samples, &params, cancel)
    {
        return Ok((out, weights));
    }
    let mut out = develop_samples_to(
        im,
        &base,
        &samples,
        cancel,
        weights.as_deref(),
        output_kind,
        space,
        Some(vignette_frame),
    )?;
    if run_sdr_display_filters {
        filters.apply_cpu_display_sdr(
            &mut out.pixels,
            out.width as usize,
            out.height as usize,
            filter_frame.0,
            filter_frame.1,
            photo_size,
            render_scale,
            space,
            weights.as_deref(),
            cancel,
            runtime_notices,
        )?;
    }
    Ok((out, weights))
}
/// As [`render_base`] followed by sharpening, spatial effects and display, all on the
/// GPU into a texture for the stages' display. `None` without a GPU or display, or when
/// the port does not cover `r` (the tonal recipe); `finished` is the full recipe.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_display(
    toned: &Toned,
    r: &Recipe,
    finished: &Recipe,
    g: &Geometry,
    region: [u32; 4],
    photo_size: [u32; 2],
    spread: f32,
    finish: &crate::develop::gpu::Finish,
    cancel: Cancel<'_>,
    stages: &mut crate::develop::preview_renderer::Stages,
) -> Result<Option<crate::develop::quality::Rendering>> {
    use crate::develop::quality::Rendering;
    let display = stages.display;
    if display.is_none() && !stages.judge_only {
        return Ok(None);
    }
    let mask_groups = crate::develop::masks::active_masks(&r.masks, stages.filters).count();
    if !stages.backend.fits_display_extent(
        region[2],
        region[3],
        finish,
        stages.judge_only,
        stages.filters,
        mask_groups,
    ) {
        return Ok(None);
    }
    let mut base = r.clone();
    base.sharpening = 0.;
    base.validate()?;
    let im = toned.source();
    let params = {
        let mut gpu_laplacian = |logs: &[f32], w: usize, h: usize, levels: usize, sym: bool| {
            stages.backend.local_laplacian(logs, w, h, levels, sym)
        };
        match stages.hdr {
            Some(_) => pixel_params::pixel_params_hdr_with(
                im,
                &base,
                stages.filters,
                Some(&mut gpu_laplacian),
            ),
            None => pixel_params::pixel_params_with(im, &base, Some(&mut gpu_laplacian)),
        }
    };
    let Some(mut params) = params else {
        return Ok(None);
    };
    params.space = stages.space();
    params.set_vignette(
        &base,
        crate::develop::effects::VignetteFrame {
            buf_width: region[2],
            origin: finish.origin,
            full: finish.full,
        },
    );
    let key = crate::develop::stage_cache::SampleKey::new(toned, &base, g, region, spread);
    let samples = stages.cache.samples.get_or_try(key, Samples::bytes, || {
        sample_region(im, &base, g, region, spread, cancel)
    })?;
    let weights = mask_weights(
        toned,
        &base,
        stages.filters,
        g,
        region,
        spread,
        Some(&samples),
        Some(&mut *stages),
        cancel,
    )?;
    // Local Sharpness, Noise and Grain finish on the CPU.
    if weights
        .as_ref()
        .is_some_and(|w| w.uses(&local::FINISH_SLOTS))
        || !params.set_masks(im, &base, weights.as_deref())
    {
        return Ok(None);
    }
    let samples = detail(
        toned,
        &base,
        samples,
        weights.as_deref(),
        Some(&mut *stages.cache),
        Some(&mut *stages.backend),
        cancel,
    )?;
    let filter_in =
        crate::develop::gpu::FilterInput::new(stages.filters, weights.as_deref(), photo_size);
    use crate::develop::preview_renderer::MasterView;
    if stages.judge_only {
        return Ok(stages
            .backend
            .judge_histogram(&samples, &params, finished, finish, filter_in, cancel)
            .map(Rendering::Histogram));
    }
    let display = display.expect("present requires a display");
    Ok(match stages.hdr {
        Some(_) if let Some(view) = stages.backend.master => match view {
            MasterView::ReadBack => stages
                .backend
                .master_hdr(&samples, &params, finished, finish, filter_in, cancel)
                .map(Rendering::Master),
            MasterView::Presented(side, judge) => stages
                .backend
                .present_hdr_view(
                    &samples, &params, finished, finish, display, side, judge, filter_in, cancel,
                )
                .map(|f| Rendering::Frame(Box::new(f))),
        },
        Some(headroom) => stages
            .backend
            .present_hdr(
                &samples,
                &params,
                finished,
                finish,
                display,
                headroom,
                stages.hdr_marks,
                filter_in,
                cancel,
            )
            .map(|f| Rendering::Hdr(Box::new(f))),
        None => stages
            .backend
            .present(
                &samples,
                &params,
                finished,
                finish,
                display,
                stages.threshold,
                stages.histogram,
                filter_in,
                cancel,
            )
            .map(|f| Rendering::Frame(Box::new(f))),
    })
}
/// Weights of the recipe's active masks over `region` of `g`, rendered from `toned`'s
/// image, through the stage cache when there is one. Range components first develop
/// `samples` without local adjustments; without samples they cannot be evaluated and
/// the result is `None`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn mask_weights(
    toned: &Toned,
    r: &Recipe,
    filters: &crate::develop::filters::ResolvedFilters,
    g: &Geometry,
    region: [u32; 4],
    spread: f32,
    samples: Option<&Arc<Samples>>,
    stages: Option<&mut crate::develop::preview_renderer::Stages>,
    cancel: Cancel<'_>,
) -> Result<Option<Arc<MaskWeights>>> {
    mask_weights_for_key(
        crate::develop::stage_cache::ImageKey::cpu(&toned.image),
        toned,
        r,
        filters,
        g,
        region,
        spread,
        samples,
        stages,
        cancel,
    )
}
/// As [`mask_weights`], keying the mask cache on `image_key` so GPU-only denoised
/// images do not share mask cache entries with `recovered`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn mask_weights_for_key(
    image_key: crate::develop::stage_cache::ImageKey,
    toned: &Toned,
    r: &Recipe,
    filters: &crate::develop::filters::ResolvedFilters,
    g: &Geometry,
    region: [u32; 4],
    spread: f32,
    samples: Option<&Arc<Samples>>,
    stages: Option<&mut crate::develop::preview_renderer::Stages>,
    cancel: Cancel<'_>,
) -> Result<Option<Arc<MaskWeights>>> {
    use crate::develop::masks::{Selection, Weigher, active_masks};
    if active_masks(&r.masks, filters).next().is_none() {
        return Ok(None);
    }
    // A mask whose raster cannot be provided is an error, never a mask that selects
    // nothing: the edit would otherwise be shown or exported without it.
    for (_, m) in active_masks(&r.masks, filters) {
        rawmakase_model::storage::mask_assets::ensure_shaped(crate::model::masks::bitmap_refs(
            std::slice::from_ref(m),
        ))?;
        rawmakase_model::storage::mask_assets::ensure_depths(crate::model::masks::depth_refs(
            std::slice::from_ref(m),
        ))?;
    }
    let ranges = active_masks(&r.masks, filters)
        .any(|(_, m)| m.components.iter().any(|c| c.shape.is_range()));
    let key = crate::develop::stage_cache::MaskKey::for_image(
        image_key, toned, r, filters, g, region, spread, ranges,
    );
    let mut stages = stages;
    if let Some(s) = stages.as_deref_mut()
        && let Some(hit) = s.cache.masks.get(&key)
        && let Some(updated) = hit.with_deltas(&r.masks, filters)
    {
        return Ok(Some(Arc::new(updated)));
    }
    let weigher = Weigher::cached(
        &toned.image,
        &r.masks,
        Selection::Active(filters),
        stages.as_deref_mut().map(|s| &mut s.cache.rasters),
    )?;
    let global = if weigher.needs_range() {
        let Some(samples) = samples else {
            return Ok(None);
        };
        let mut plain = r.clone();
        plain.masks.clear();
        plain.filters.clear();
        // Range masks select from the pre-vignette, pre-grain photo as it renders,
        // never as Visualize Range grays it, and always in sRGB, whatever space an
        // export is in: a mask selects the same pixels in every space.
        plain.effects.vignette = 0.;
        plain.effects.grain = 0.;
        plain.without_visualization();
        // An HDR master's range masks select from its SDR rendition, as the mask
        // overlay shows them: the selection is the edit's, whichever rendering shows it.
        plain.hdr.enabled = false;
        // Nor by the SDR rendition's sliders, which never change the master: the
        // master and its SDR rendition select the same pixels.
        plain.hdr.sdr = Default::default();
        let im = toned.source();
        let gpu = stages.as_deref_mut().and_then(|s| {
            let params = pixel_params::pixel_params(im, &plain)?;
            s.backend.develop(samples, &params, cancel)
        });
        Some(match gpu {
            Some(out) => out,
            None => develop_samples(im, &plain, samples, cancel, None)?,
        })
    } else {
        None
    };
    cancel.check("Render superseded")?;
    let weights = Arc::new(weigher.weights(&toned.image, r, g, region, global.as_ref()));
    if let Some(s) = stages {
        s.cache.masks.insert(key, weights.clone(), weights.bytes());
    }
    Ok(Some(weights))
}
/// A mask's Texture: the samples scaled by the measured Texture's detail of the camera
/// image at their positions (`texture.rs`), by the mask's strength on top of the
/// global slider's, which the image already has. A mask's Clarity renders in the scene
/// tone stage.
pub(crate) fn detail(
    toned: &Toned,
    r: &Recipe,
    samples: Arc<Samples>,
    weights: Option<&MaskWeights>,
    cache: Option<&mut crate::develop::stage_cache::StageCache>,
    backend: Option<&mut crate::develop::preview_renderer::Backend>,
    cancel: Cancel<'_>,
) -> Result<Arc<Samples>> {
    let Some(weights) = weights.filter(|w| w.uses(&[slot::TEXTURE])) else {
        return Ok(samples);
    };
    let source = toned.untextured.as_ref().unwrap_or(&toned.image);
    let texture =
        crate::develop::quality::texture_detail(source, toned.scale, cancel, cache, backend)?;
    let global = crate::develop::texture::strength(r.effects.texture);
    let (w, h) = (source.width as usize, source.height as usize);
    let mut out = Samples {
        width: samples.width,
        height: samples.height,
        pixels: samples.pixels.clone(),
        positions: samples.positions.clone(),
    };
    out.pixels.par_iter_mut().enumerate().for_each(|(i, p)| {
        let Some(d) = weights.delta(i) else {
            return;
        };
        let [x, y] = samples.positions[i];
        if d[slot::TEXTURE] == 0. || x.is_nan() {
            return;
        }
        let s = crate::develop::texture::strength(r.effects.texture + d[slot::TEXTURE]) - global;
        let detail = texture.at(x, y, w, h);
        for (v, d) in p.iter_mut().zip(detail) {
            if *v > 0. {
                *v *= (s * d).exp2();
            }
        }
    });
    Ok(Arc::new(out))
}
/// Camera samples of an output region after geometry, lens correction and noise
/// reduction, with their source positions; `NAN` positions lie outside the photo.
pub(crate) struct Samples {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<[f32; 3]>,
    pub(crate) positions: Vec<[f32; 2]>,
}
impl Samples {
    pub(crate) fn bytes(&self) -> usize {
        self.pixels.len() * 20
    }
}
pub(crate) fn sample_region(
    im: Source,
    r: &Recipe,
    g: &Geometry,
    region: [u32; 4],
    spread: f32,
    cancel: Cancel<'_>,
) -> Result<Samples> {
    let [x0, y0, w, h] = region;
    ensure!(
        w > 0
            && h > 0
            && x0.checked_add(w).is_some_and(|r| r <= g.width)
            && y0.checked_add(h).is_some_and(|b| b <= g.height),
        "Invalid viewport region"
    );
    let warp = LensWarp::new_for(&im, r, im.ca_applied);
    let (pixels, positions) = (0..w as usize * h as usize)
        .into_par_iter()
        .map(|i| {
            if cancel.is_cancelled() {
                return ([0.; 3], [f32::NAN; 2]);
            }
            let x = x0 + i as u32 % w;
            let y = y0 + i as u32 / w;
            let Some(([sx, sy], pos)) = photo_position(
                &im,
                warp.as_ref(),
                g,
                (x as f32 + 0.5) / g.width as f32,
                (y as f32 + 0.5) / g.height as f32,
            ) else {
                return ([1.; 3], [f32::NAN; 2]);
            };
            let p = match &warp {
                Some(w) => w.sample(im, sx, sy, spread),
                None => footprint_sample(im, sx, sy, spread),
            };
            (p, pos)
        })
        .unzip();
    cancel.check("Render superseded")?;
    Ok(Samples {
        width: w,
        height: h,
        pixels,
        positions,
    })
}
/// The per-pixel color and tone stage over prepared samples, with the masks'
/// adjustments where `weights` has them.
pub(crate) fn develop_samples(
    im: Source,
    r: &Recipe,
    samples: &Samples,
    cancel: Cancel<'_>,
    weights: Option<&MaskWeights>,
) -> Result<Rendered> {
    develop_samples_in(
        im,
        r,
        samples,
        cancel,
        weights,
        crate::color::OutputSpace::Srgb,
    )
}
/// [`develop_samples`] encoded in `space`.
pub(crate) fn develop_samples_in(
    im: Source,
    r: &Recipe,
    samples: &Samples,
    cancel: Cancel<'_>,
    weights: Option<&MaskWeights>,
    space: crate::color::OutputSpace,
) -> Result<Rendered> {
    develop_samples_to(
        im,
        r,
        samples,
        cancel,
        weights,
        PixelOutput::Display,
        space,
        None,
    )
}
/// `region` of the output at [`PixelOutput::AutoBasis`] without masks, texture or
/// photo measurements: samples and processes each pixel in one pass, matching
/// [`stage_samples`] without allocating intermediate sample buffers or measuring the
/// scene tone stage that `AutoBasis` replaces.
pub(crate) fn auto_basis_samples(
    im: Source,
    r: &Recipe,
    g: &Geometry,
    region: [u32; 4],
    cancel: Cancel<'_>,
) -> Result<Rendered> {
    let [x0, y0, w, h] = region;
    ensure!(
        w > 0
            && h > 0
            && x0.checked_add(w).is_some_and(|r| r <= g.width)
            && y0.checked_add(h).is_some_and(|b| b <= g.height),
        "Invalid viewport region"
    );
    let camera = camera_stage(&im.metadata, r);
    let mut lut = CurveSet::new_for(r, im.metadata.is_rendered());
    lut.output = PixelOutput::AutoBasis;
    lut.space = crate::color::OutputSpace::Srgb;
    let warp = LensWarp::new_for(&im, r, im.ca_applied);
    let mut pixels = vec![[0.; 3]; w as usize * h as usize];
    pixels.par_iter_mut().enumerate().for_each(|(i, out)| {
        if cancel.is_cancelled() {
            return;
        }
        let x = x0 + i as u32 % w;
        let y = y0 + i as u32 / w;
        let [sx, sy] = g.source(
            (x as f32 + 0.5) / g.width as f32,
            (y as f32 + 0.5) / g.height as f32,
        );
        if g.outside(sx, sy) {
            *out = [1.; 3];
            return;
        }
        let (p, pos) = match &warp {
            Some(w) => (w.sample(im, sx, sy, 0.), w.map.forward(sx, sy)),
            None => (footprint_sample(im, sx, sy, 0.), [sx, sy]),
        };
        *out = if im.empty_at(pos[0], pos[1]) {
            [1.; 3]
        } else {
            process_pixel(p, r, &lut, camera, pos, None)
        };
    });
    cancel.check("Render superseded")?;
    Ok(Rendered {
        width: w,
        height: h,
        pixels,
    })
}
/// `region` of the output as a dropper samples it at the stage `output` names,
/// through the same sampling, lens correction, retouching and masks as the render.
pub(crate) fn stage_samples(
    toned: &Toned,
    r: &Recipe,
    g: &Geometry,
    region: [u32; 4],
    output: PixelOutput,
    cancel: Cancel<'_>,
) -> Result<Rendered> {
    let im = toned.source();
    let samples = Arc::new(sample_region(im, r, g, region, 0., cancel)?);
    let weights = mask_weights(
        toned,
        r,
        &crate::develop::filters::ResolvedFilters::none(),
        g,
        region,
        0.,
        Some(&samples),
        None,
        cancel,
    )?;
    let samples = detail(toned, r, samples, weights.as_deref(), None, None, cancel)?;
    let frame = (!matches!(output, PixelOutput::AutoBasis | PixelOutput::SceneInput)).then_some(
        crate::develop::effects::VignetteFrame {
            buf_width: region[2],
            origin: [region[0], region[1]],
            full: [g.width, g.height],
        },
    );
    develop_samples_to(
        im,
        r,
        &samples,
        cancel,
        weights.as_deref(),
        output,
        crate::color::OutputSpace::Srgb,
        frame,
    )
}
/// The camera's own samples of `region`, before highlight reconstruction, noise
/// reduction and retouching, through the same geometry, lens correction and
/// default crop as the render, times the recipe's white balance (`Recipe::wb`):
/// white-balanced camera RGB before any profile, matrix or exposure. A pixel
/// outside the photo is NaN.
pub(crate) fn camera_samples(
    im: &CameraImage,
    r: &Recipe,
    g: &Geometry,
    region: [u32; 4],
    cancel: Cancel<'_>,
) -> Result<Rendered> {
    let samples = sample_region(Source::new(im), r, g, region, 0., cancel)?;
    let pixels = samples
        .pixels
        .iter()
        .zip(&samples.positions)
        .map(|(p, pos)| match pos[0].is_nan() {
            true => [f32::NAN; 3],
            false => std::array::from_fn(|c| p[c] * r.wb[c]),
        })
        .collect();
    Ok(Rendered {
        width: samples.width,
        height: samples.height,
        pixels,
    })
}
/// Where output position (`x`, `y`), 0–1 of `g`'s frame, reads the photo: its
/// position in the photo as recorded, which a sample is taken around, and the file's
/// position after lens correction. `None` outside the photo, which renders white: where
/// a transform or manual distortion leaves no source pixel, or where the file has no
/// image (a panorama's empty corners).
fn photo_position(
    im: &CameraImage,
    warp: Option<&LensWarp>,
    g: &Geometry,
    x: f32,
    y: f32,
) -> Option<([f32; 2], [f32; 2])> {
    let [sx, sy] = g.source(x, y);
    if g.outside(sx, sy) {
        return None;
    }
    let pos = warp.map_or([sx, sy], |w| w.map.forward(sx, sy));
    (!im.empty_at(pos[0], pos[1])).then_some(([sx, sy], pos))
}
/// Which pixels of `region` of `g`'s output, sampled from `im`, lie outside the photo
/// ([`photo_position`]), row by row: the pixels [`sample_region`] makes white.
pub(crate) fn outside_photo(
    im: &CameraImage,
    r: &Recipe,
    g: &Geometry,
    region: [u32; 4],
) -> Vec<bool> {
    let [x0, y0, w, h] = region;
    let n = w as usize * h as usize;
    if !g.uncovers() && im.metadata.coverage.is_none() {
        return vec![false; n];
    }
    let warp = LensWarp::new(im, r);
    (0..n)
        .into_par_iter()
        .map(|i| {
            let x = x0 + i as u32 % w;
            let y = y0 + i as u32 / w;
            let (x, y) = (
                (x as f32 + 0.5) / g.width as f32,
                (y as f32 + 0.5) / g.height as f32,
            );
            photo_position(im, warp.as_ref(), g, x, y).is_none()
        })
        .collect()
}
#[allow(clippy::too_many_arguments)]
fn develop_samples_to(
    im: Source,
    r: &Recipe,
    samples: &Samples,
    cancel: Cancel<'_>,
    weights: Option<&MaskWeights>,
    output: PixelOutput,
    space: crate::color::OutputSpace,
    vignette_frame: Option<crate::develop::effects::VignetteFrame>,
) -> Result<Rendered> {
    let camera = camera_stage(&im.metadata, r);
    let local_tone = weights.is_some_and(|w| w.uses(&[slot::SHADOWS, slot::HIGHLIGHTS]));
    let mut lut = CurveSet::for_image(im, r, camera, local_tone);
    lut.output = output;
    lut.space = space;
    if let Some(frame) = vignette_frame {
        lut.set_vignette(r, frame);
    }
    let vignette_frame = lut.vignette.and(vignette_frame);
    let math = weights.map(|_| LocalMath::new(&im.metadata, r));
    let lights = weights.and_then(|w| MaskLights::new(&im.metadata, r, w));
    let has_hdr_hue = lut.hdr.is_some() && weights.is_some_and(MaskWeights::has_hdr_hue);
    // Black & white leaves the masks' Point Color out, as it does the photo's.
    let has_points = !r.effects.monochrome && weights.is_some_and(MaskWeights::has_point_colors);
    let visualizes = has_points && weights.is_some_and(MaskWeights::visualizes_range);
    let has_finish = weights.is_some_and(MaskWeights::has_curves_or_grades);
    let mut pixels = vec![[0.; 3]; samples.pixels.len()];
    pixels.par_iter_mut().enumerate().for_each(|(i, out)| {
        if cancel.is_cancelled() {
            return;
        }
        let pos = samples.positions[i];
        // While a mask's swatch shows its selection, the pixels outside every mask are
        // grayed too, so they need the masks' stages without an adjustment.
        let delta = weights.and_then(|w| {
            w.delta(i)
                .or_else(|| visualizes.then_some([0.; local::LEN]))
        });
        let hdr_hue = has_hdr_hue.then(|| weights.unwrap().hdr_hue_at(i));
        let finish = has_finish.then(|| (weights.unwrap(), i));
        let points = has_points.then(|| (weights.unwrap(), i));
        let light = lights.as_ref().and_then(|l| l.at(weights.unwrap(), i));
        let local = delta
            .as_ref()
            .zip(math.as_ref())
            .map(|(delta, math)| Local {
                delta,
                math,
                light,
                hdr_hue,
                finish,
                points,
            });
        *out = if pos[0].is_nan() {
            [1.; 3]
        } else {
            let vpos = vignette_frame.map(|f| f.normalized(i));
            process_pixel_at(samples.pixels[i], r, &lut, camera, pos, local, vpos)
        };
    });
    cancel.check("Render superseded")?;
    Ok(Rendered {
        width: samples.width,
        height: samples.height,
        pixels,
    })
}
/// One sample per output pixel of `region`, without the stage cache: the per-pixel
/// stage over the lens-warped or noise-reduced samples, encoded in `space`.
pub(crate) fn render_region_inner(
    im: Source,
    r: &Recipe,
    g: &Geometry,
    region: [u32; 4],
    spread: f32,
    cancel: Cancel<'_>,
    space: crate::color::OutputSpace,
) -> Result<Rendered> {
    let frame = crate::develop::effects::VignetteFrame {
        buf_width: region[2],
        origin: [region[0], region[1]],
        full: [g.width, g.height],
    };
    render_region_inner_framed(im, r, g, region, frame, spread, cancel, space)
}
#[allow(clippy::too_many_arguments)]
fn render_region_inner_framed(
    im: Source,
    r: &Recipe,
    g: &Geometry,
    region: [u32; 4],
    vignette_frame: crate::develop::effects::VignetteFrame,
    spread: f32,
    cancel: Cancel<'_>,
    space: crate::color::OutputSpace,
) -> Result<Rendered> {
    r.validate()?;
    let camera = camera_stage(&im.metadata, r);
    let mut lut = CurveSet::for_image(im, r, camera, false);
    lut.space = space;
    lut.set_vignette(r, vignette_frame);
    let [x0, y0, w, h] = region;
    ensure!(
        w > 0
            && h > 0
            && x0.checked_add(w).is_some_and(|r| r <= g.width)
            && y0.checked_add(h).is_some_and(|b| b <= g.height),
        "Invalid viewport region"
    );
    let mut pixels = vec![[0.; 3]; w as usize * h as usize];
    let warp = LensWarp::new_for(&im, r, im.ca_applied);
    let has_vignette = lut.vignette.is_some();
    let at = |x: u32, y: u32| {
        let Some(([sx, sy], pos)) = photo_position(
            &im,
            warp.as_ref(),
            g,
            (x as f32 + 0.5) / g.width as f32,
            (y as f32 + 0.5) / g.height as f32,
        ) else {
            return [1.; 3];
        };
        let p = match &warp {
            Some(w) => w.sample(im, sx, sy, spread),
            None => footprint_sample(im, sx, sy, spread),
        };
        let vpos = has_vignette.then(|| {
            let vx = vignette_frame.origin[0] + x.saturating_sub(x0);
            let vy = vignette_frame.origin[1] + y.saturating_sub(y0);
            vignette_frame.normalized_xy(vx, vy)
        });
        process_pixel_at(p, r, &lut, camera, pos, None, vpos)
    };
    pixels.par_iter_mut().enumerate().for_each(|(i, p)| {
        if cancel.is_cancelled() {
            return;
        }
        let x = x0 + i as u32 % w;
        let y = y0 + i as u32 / w;
        *p = at(x, y);
        if r.sharpening > 0. {
            let mut avg = [0.; 3];
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let q = at(
                        (x as i64 + dx).clamp(0, g.width as i64 - 1) as u32,
                        (y as i64 + dy).clamp(0, g.height as i64 - 1) as u32,
                    );
                    for c in 0..3 {
                        avg[c] += q[c] / 9.;
                    }
                }
            }
            for c in 0..3 {
                p[c] = (p[c] + (p[c] - avg[c]) * r.sharpening).clamp(0., 1.);
            }
        }
    });
    cancel.check("Render superseded")?;
    Ok(Rendered {
        width: w,
        height: h,
        pixels,
    })
}

#[cfg(test)]
mod sampling_tests {
    use super::*;

    fn lens_image() -> CameraImage {
        use crate::optics::{LensCorrection, Radial};
        let mut im = CameraImage {
            width: 256,
            height: 128,
            pixels: vec![].into(),
            metadata: Metadata {
                wb: [1.; 3],
                daylight_wb: [1.; 3],
                cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        im.metadata.width = im.width;
        im.metadata.height = im.height;
        im.pixels = (0..im.width * im.height)
            .map(|i| [i as f32 % im.width as f32 / im.width as f32; 3])
            .collect();
        im.metadata.lens = Some(LensCorrection {
            source: "test".into(),
            default_on: true,
            distortion: Some(Radial {
                knots: vec![0., 1.],
                values: vec![1., 1.15],
            }),
            vignetting: None,
            chromatic: None,
            gain_map: None,
            ..Default::default()
        });
        im
    }

    /// Local tone maps are measured in decoded-image coordinates. A corrected sample
    /// must carry the coordinate it actually read, not its position before lens warp.
    #[test]
    fn lens_samples_keep_their_decoded_positions() {
        let im = lens_image();
        let r = Recipe::for_metadata(&im.metadata);
        let g = Geometry::new(&im, &r, 128);
        let samples = sample_region(
            (&im).into(),
            &r,
            &g,
            [0, 0, g.width, g.height],
            0.,
            Cancel::NEVER,
        )
        .unwrap();
        for (p, pos) in samples.pixels.iter().zip(&samples.positions) {
            let expected = pos[0].clamp(0., (im.width - 1) as f32) / im.width as f32;
            assert!(
                (p[1] - expected).abs() < 1e-5,
                "sample {} disagrees with decoded position {:?}: {}",
                p[1],
                pos,
                expected
            );
        }
    }
    #[test]
    fn lens_uncached_render_matches_preview() {
        let im = lens_image();
        let mut r = Recipe::for_metadata(&im.metadata);
        r.profile = Some(Arc::new(
            crate::camera_profiles::CameraProfile::camera_matrix_default(&im.metadata).unwrap(),
        ));
        r.effects.clarity = 1.;
        r.shadows = 0.5;
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let expected = crate::develop::PreviewRenderer::default()
            .render(&im, &r, 0, None, Cancel::new(&cancel))
            .unwrap();
        let actual = render(&im, &r.checked().unwrap(), 0, Cancel::NEVER).unwrap();
        let max = actual
            .pixels
            .iter()
            .zip(&expected.pixels)
            .flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| (a - b).abs()))
            .fold(0f32, f32::max);
        assert!(max < 1e-5, "uncached/preview difference {max}");
    }
}
