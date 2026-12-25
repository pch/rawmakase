//! The stage before the per-pixel one: the measured Texture's image, and the photo's
//! copies for the Shadows/Highlights map and for measuring it.
use super::*;
use rawmakase_cancel::Cancel;

/// Computes [`develop::texture::TextureDetail`] using `backend`'s shared GPU pyramid
/// runner when available and within device limits, falling back to CPU otherwise.
fn compute_texture_detail(
    im: &Arc<CameraImage>,
    scale: f32,
    cancel: Cancel<'_>,
    backend: Option<&mut develop::preview_renderer::Backend>,
) -> Result<develop::texture::TextureDetail> {
    if let Some(b) = backend
        && b.gpu.as_ref().is_some_and(|gpu| gpu.fits_pyramid(im))
        && let Some(detail) = b.run_pyramid(cancel, |gpu| gpu.texture_detail(im, scale, cancel))
    {
        return Ok(detail);
    }
    check_cancel(cancel)?;
    develop::texture::TextureDetail::of(im, scale, cancel)
}

/// The measured Texture's detail of `im` at `scale`, through the stage cache when there
/// is one.
pub(crate) fn texture_detail(
    im: &Arc<CameraImage>,
    scale: f32,
    cancel: Cancel<'_>,
    cache: Option<&mut StageCache>,
    backend: Option<&mut develop::preview_renderer::Backend>,
) -> Result<Arc<develop::texture::TextureDetail>> {
    match cache {
        Some(cache) => cache.texture_detail.get_or_try(
            TextureKey::new(im, scale, 0.),
            develop::texture::TextureDetail::bytes,
            || compute_texture_detail(im, scale, cancel, backend),
        ),
        None => Ok(Arc::new(compute_texture_detail(
            im, scale, cancel, backend,
        )?)),
    }
}
/// `im` with the measured Texture `amount`: its detail made once per image and kept,
/// with the result for the amount, in the stage cache when there is one.
pub(crate) fn textured(
    im: &Arc<CameraImage>,
    amount: f32,
    scale: f32,
    cancel: Cancel<'_>,
    cache: Option<&mut StageCache>,
    backend: Option<&mut develop::preview_renderer::Backend>,
) -> Result<Arc<CameraImage>> {
    let Some(cache) = cache else {
        return Ok(Arc::new(
            compute_texture_detail(im, scale, cancel, backend)?.apply(im, amount),
        ));
    };
    let detail = cache.texture_detail.get_or_try(
        TextureKey::new(im, scale, 0.),
        develop::texture::TextureDetail::bytes,
        || compute_texture_detail(im, scale, cancel, backend),
    )?;
    cache.textured.get_or_try(
        TextureKey::new(im, scale, amount),
        |im: &CameraImage| im.pixels.len() * 12,
        || Ok(detail.apply(im, amount)),
    )
}
/// `full` (the photo at full resolution) reduced for measuring it, with the file's
/// own lens shading when `file_correction` says so, through the stage cache when
/// there is one (`pipeline::measurement_source`).
fn measurement_copy(
    full: &Arc<CameraImage>,
    file_correction: bool,
    cache: Option<&mut StageCache>,
    cancel: Cancel<'_>,
) -> Result<Arc<CameraImage>> {
    let make = || {
        check_cancel(cancel)?;
        Ok(develop::pipeline::measurement_source(
            full.as_ref().into(),
            develop::local_tone::MAP_EDGE,
            file_correction,
        ))
    };
    match cache {
        Some(cache) => cache.measured.get_or_try(
            crate::develop::stage_cache::MeasuredKey {
                image: crate::develop::stage_cache::ImageKey::cpu(full),
                file_correction,
            },
            |im: &CameraImage| im.pixels.len() * 12,
            make,
        ),
        None => make().map(Arc::new),
    }
}
/// `full` (the highlight-recovered photo before noise reduction and retouching) reduced
/// without `clip_at_black` to `scene_tone::MAX_EDGE` (128 px) for measuring a raw photo's
/// Contrast pivot (`pipeline::signed_measurement_source`).
fn signed_measurement_copy(
    full: &Arc<CameraImage>,
    file_correction: bool,
    cache: Option<&mut StageCache>,
    cancel: Cancel<'_>,
) -> Result<Arc<CameraImage>> {
    let make = || {
        check_cancel(cancel)?;
        Ok(develop::pipeline::signed_measurement_source(
            full.as_ref().into(),
            develop::scene_tone::MAX_EDGE,
            file_correction,
        ))
    };
    match cache {
        Some(cache) => cache.signed_measured.get_or_try(
            crate::develop::stage_cache::MeasuredKey {
                image: crate::develop::stage_cache::ImageKey::cpu(full),
                file_correction,
            },
            |im: &CameraImage| im.pixels.len() * 12,
            make,
        ),
        None => make().map(Arc::new),
    }
}
/// Full-resolution source identity for measurement copies and pyramid scaling: either a
/// CPU [`Retouched`] set or a GPU-only denoised photo (whose unretouched pixels live in
/// the device buffer keyed by `tag`, while `recovered` provides metadata and the signed
/// Contrast-pivot copy).
#[derive(Clone, Copy)]
pub(crate) enum FullPhoto<'a> {
    Cpu(&'a Retouched),
    GpuDenoised {
        recovered: &'a Arc<CameraImage>,
        tag: &'a Arc<develop::stage_cache::GpuImageTag>,
        ca_applied: bool,
    },
}
impl FullPhoto<'_> {
    pub(crate) fn ca_applied(&self) -> bool {
        match self {
            Self::Cpu(full) => full.ca_applied,
            Self::GpuDenoised { ca_applied, .. } => *ca_applied,
        }
    }
    pub(crate) fn dims(&self) -> (u32, u32) {
        match self {
            Self::Cpu(full) => (full.image.width, full.image.height),
            Self::GpuDenoised { recovered, .. } => (recovered.width, recovered.height),
        }
    }
    pub(crate) fn photo_scale(&self) -> f32 {
        match self {
            Self::Cpu(full) => full.image.photo_scale(),
            Self::GpuDenoised { recovered, .. } => recovered.photo_scale(),
        }
    }
    pub(crate) fn photo_dimensions(&self) -> [u32; 2] {
        match self {
            Self::Cpu(full) => develop::filters::photo_dimensions(&full.image),
            Self::GpuDenoised { recovered, .. } => develop::filters::photo_dimensions(recovered),
        }
    }
}
/// Measurement copies derived from [`Retouched`] for a photo's tone and local-tone stages.
pub(crate) struct MeasurementCopies {
    pub(crate) measured: Arc<CameraImage>,
    pub(crate) unretouched: Arc<CameraImage>,
    pub(crate) signed_measured: Option<Arc<CameraImage>>,
}

/// The photo's measurement copies: the retouched photo's (`Toned::measured`), the
/// unretouched one's (`Toned::unretouched`), and for raw photos the signed `MAX_EDGE`
/// copy (`Toned::signed_measured`) from `full.recovered`.
/// `r` is the recipe as rendered, which says whether the file's own lens correction
/// is left out ([`Recipe::file_lens_correction_left_out`]).
pub(crate) fn measurement_copies(
    full: &Retouched,
    r: &Recipe,
    mut cache: Option<&mut StageCache>,
    cancel: Cancel<'_>,
) -> Result<MeasurementCopies> {
    let file = !r.file_lens_correction_left_out(&full.image.metadata);
    let same_image =
        Arc::ptr_eq(&full.image, &full.recovered) && Arc::ptr_eq(&full.image, &full.unretouched);
    if same_image && !full.recovered.metadata.is_rendered() {
        let key = crate::develop::stage_cache::MeasuredKey {
            image: crate::develop::stage_cache::ImageKey::cpu(&full.recovered),
            file_correction: file,
        };
        let cached_measured = cache.as_deref_mut().and_then(|c| c.measured.get(&key));
        let cached_signed = cache
            .as_deref_mut()
            .and_then(|c| c.signed_measured.get(&key));
        if cached_measured.is_none() && cached_signed.is_none() {
            check_cancel(cancel)?;
            let (measured, signed) = develop::pipeline::measurement_source_pair(
                full.recovered.as_ref().into(),
                develop::local_tone::MAP_EDGE,
                develop::scene_tone::MAX_EDGE,
                file,
            );
            let measured = Arc::new(measured);
            let signed = Arc::new(signed);
            if let Some(cache) = cache {
                cache
                    .measured
                    .insert(key.clone(), measured.clone(), measured.pixels.len() * 12);
                cache
                    .signed_measured
                    .insert(key, signed.clone(), signed.pixels.len() * 12);
            }
            return Ok(MeasurementCopies {
                unretouched: measured.clone(),
                measured,
                signed_measured: Some(signed),
            });
        }
    }
    let measured = measurement_copy(&full.image, file, cache.as_deref_mut(), cancel)?;
    let unretouched = if Arc::ptr_eq(&full.image, &full.unretouched) {
        measured.clone()
    } else {
        measurement_copy(&full.unretouched, file, cache.as_deref_mut(), cancel)?
    };
    let signed_measured = if full.recovered.metadata.is_rendered() {
        None
    } else {
        Some(signed_measurement_copy(
            &full.recovered,
            file,
            cache,
            cancel,
        )?)
    };
    Ok(MeasurementCopies {
        measured,
        unretouched,
        signed_measured,
    })
}
/// As [`measurement_copies`], building the denoised measurement copy on the GPU when
/// `full` is [`FullPhoto::GpuDenoised`]. Returns `Ok(None)` when the GPU measurement
/// call fails so the caller can fall back to the CPU copy.
pub(crate) fn measurement_copies_for(
    full: FullPhoto<'_>,
    r: &Recipe,
    mut cache: Option<&mut StageCache>,
    backend: Option<&mut develop::preview_renderer::Backend>,
    cancel: Cancel<'_>,
) -> Result<Option<MeasurementCopies>> {
    match full {
        FullPhoto::Cpu(retouched) => Ok(Some(measurement_copies(retouched, r, cache, cancel)?)),
        FullPhoto::GpuDenoised { recovered, tag, .. } => {
            let file = !r.file_lens_correction_left_out(&recovered.metadata);
            let key = crate::develop::stage_cache::MeasuredKey {
                image: crate::develop::stage_cache::ImageKey::gpu(tag),
                file_correction: file,
            };
            let measured =
                if let Some(hit) = cache.as_deref_mut().and_then(|c| c.measured.get(&key)) {
                    hit
                } else {
                    let Some(b) = backend else {
                        return Ok(None);
                    };
                    let Some(copy) = b
                        .run_pyramid(cancel, |gpu| {
                            gpu.denoised_measurement(recovered, tag, file, cancel)
                        })
                        .flatten()
                    else {
                        check_cancel(cancel)?;
                        return Ok(None);
                    };
                    let copy = Arc::new(copy);
                    if let Some(c) = cache.as_deref_mut() {
                        c.measured.insert(key, copy.clone(), copy.pixels.len() * 12);
                    }
                    copy
                };
            let signed_measured = if recovered.metadata.is_rendered() {
                None
            } else {
                Some(signed_measurement_copy(recovered, file, cache, cancel)?)
            };
            Ok(Some(MeasurementCopies {
                unretouched: measured.clone(),
                measured,
                signed_measured,
            }))
        }
    }
}
/// `im` (the full-resolution photo `full`, or a pyramid level of it at `scale`) with
/// the measured Texture, its copy for measuring the photo, and the recipe the pixel
/// stage renders it with.
pub(crate) fn local_stage(
    im: &Arc<CameraImage>,
    full: &Retouched,
    r: &Recipe,
    scale: f32,
    cancel: Cancel<'_>,
    cache: Option<&mut StageCache>,
    backend: Option<&mut develop::preview_renderer::Backend>,
) -> Result<(Toned, Recipe)> {
    local_stage_for(im, FullPhoto::Cpu(full), r, scale, cancel, cache, backend)?
        .ok_or_else(|| anyhow::anyhow!("CPU measurement copy unavailable"))
}
/// As [`local_stage`], accepting [`FullPhoto`] so a Fit level rendered on the CPU (for
/// example `display: None` histogram or Fit Texture) can still share a GPU-only denoised
/// measurement copy without materializing the full-resolution CPU denoised image.
#[allow(clippy::too_many_arguments)]
pub(super) fn local_stage_for(
    im: &Arc<CameraImage>,
    full: FullPhoto<'_>,
    r: &Recipe,
    scale: f32,
    cancel: Cancel<'_>,
    mut cache: Option<&mut StageCache>,
    mut backend: Option<&mut develop::preview_renderer::Backend>,
) -> Result<Option<(Toned, Recipe)>> {
    // Shadows, Highlights and Clarity render in the pixel pipeline, from the photo's
    // map (local_tone.rs, clarity.rs).
    let tonal = r.clone();
    let measures = cache.as_ref().map(|c| c.measures.clone());
    // The measured Texture makes a new camera image, channel by channel (texture.rs).
    let texture = develop::texture::measured(r);
    let untextured = (texture != 0.).then(|| im.clone());
    let im = &if texture != 0. {
        textured(
            im,
            texture,
            scale,
            cancel,
            cache.as_deref_mut(),
            backend.as_deref_mut(),
        )?
    } else {
        im.clone()
    };
    let Some(copies) = measurement_copies_for(full, r, cache, backend, cancel)? else {
        return Ok(None);
    };
    let toned = Toned {
        image: im.clone(),
        scale,
        untextured,
        measured: Some(copies.measured),
        unretouched: Some(copies.unretouched),
        signed_measured: copies.signed_measured,
        measures,
        measure_crop: None,
        ca_applied: full.ca_applied(),
    };
    Ok(Some((toned, tonal)))
}
