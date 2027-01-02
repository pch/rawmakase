//! One photo's export from start to finish: the full-size image (decoded here when
//! only a quick preview is loaded), the render, its metadata and the file.
use super::{
    Embed,
    assemble::{Policy, Values, assemble, copyright},
};
use crate::export_settings::ExportSettings;
use crate::{
    camera_data::{CameraImage, Demosaic},
    decode::FullSize,
    decode_cache::DecodeCache,
    exif,
    model::recipe::Recipe,
    raw::Raw,
};
use anyhow::Result;
use rawmakase_cancel::Cancel;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

/// The photo as it was when Export was chosen.
#[derive(Clone)]
pub struct Photo {
    pub image: Arc<CameraImage>,
    pub source: PathBuf,
    pub recipe: Recipe,
    /// Its catalog metadata: rating, label, keywords and descriptive fields.
    pub values: Values,
    /// The watermark chosen in the Export dialog, a preset or the Simple
    /// Copyright Watermark.
    pub watermark: Option<crate::watermark::Watermark>,
    /// The saved watermarks a graphic one's image is read from.
    pub watermarks: crate::watermark::Watermarks,
    /// The demosaic for a full-size decode, if `image` is a draft.
    pub demosaic: Demosaic,
    /// Where a full-size decode is looked up first, and kept; none to decode
    /// it each time.
    pub cache: Option<DecodeCache>,
    /// The imported lens profiles a full-size decode opens the photo with.
    pub lenses: crate::photo::LensProfiles,
    /// Where the AI Denoise source comes from when the edit has AI Denoise on.
    pub ai: crate::ai_denoise::AiService,
    /// Where the 2× AI Upscale base comes from when the edit has AI Upscale on.
    pub ai_upscale: rawmakase_decode::ai::upscale::UpscaleService,
    /// The file as it was before `image` was decoded from it, for AI Denoise: a file
    /// changed since fails the export rather than mixing two files, and so does one
    /// whose identity could not be read (`None`).
    pub file: Option<crate::storage::Identity>,
    /// Captured resolved extension filters for this export job.
    pub filters: Arc<crate::develop::filters::ResolvedFilters>,
}

/// Pixel format to request from the export renderer for an SDR export written in
/// `format`: 8-bit packed RGB for JPEG/PNG/JPEG XL and 16-bit packed RGB for TIFF,
/// keeping `F32` whenever a watermark needs floating-point compositing on the CPU.
pub fn pixel_format_for(
    format: crate::export_settings::Format,
    has_watermark: bool,
) -> crate::develop::ExportFormat {
    use crate::develop::ExportFormat;
    use crate::export_settings::Format;
    if has_watermark {
        return ExportFormat::F32;
    }
    match format {
        Format::Jpeg | Format::Png | Format::Jxl => ExportFormat::Rgb8,
        Format::Tiff => ExportFormat::Rgb16,
    }
}

/// What an export has to say besides "Exported": a watermark it left out or
/// drew without its text, and a JPEG larger than its size limit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Noted {
    /// About the watermark, such as a Simple Copyright Watermark left out for
    /// want of a copyright.
    pub watermark: Option<String>,
    /// A JPEG no quality made fit its size limit.
    pub over_limit: Option<super::OverLimit>,
    /// The size of the image written, in pixels.
    pub size: (u32, u32),
    /// How bright an HDR export gets ([`Prepared::hdr_peak`]).
    pub hdr_peak: Option<f32>,
    /// Extension filter notices (missing, incompatible, HDR-skipped, or runtime faults).
    pub filters: Vec<crate::develop::filters::FilterNotice>,
    /// Refusal reason when Camera Raw SDR rendition was requested on an HDR edit whose
    /// HDR master could not render and the export fell back to HDR-off.
    pub sdr_fallback: Option<String>,
}

impl Noted {
    /// All notes as the export reports them: watermark, size limit, SDR rendition
    /// fallback, then filter notices.
    pub fn text(&self) -> Option<String> {
        let notes: Vec<String> = (self.watermark.iter().cloned())
            .chain(self.over_limit.map(|n| n.to_string()))
            .chain(self.sdr_fallback.as_deref().map(sdr_fallback_note))
            .chain(self.filters.iter().map(|n| n.message.clone()))
            .collect();
        (!notes.is_empty()).then(|| notes.join("; "))
    }
}

/// Formats a [`Noted::sdr_fallback`] refusal reason in the export report's wording.
pub fn sdr_fallback_note(reason: &str) -> String {
    format!("Camera Raw SDR rendition unavailable ({reason}); fell back to HDR-off")
}

/// Exports `photo` to `target` on the CPU reference backend, reporting progress from
/// 0 to 1. Stops between stages once `cancel` is set. Returns what the export has to
/// say besides "Exported". Its file, while it is written, is known to
/// `in_flight`, the exports of the program that runs it, for its cleanup
/// should it end first; none for a caller that has no cleanup.
pub fn run(
    photo: Photo,
    settings: &ExportSettings,
    target: &Path,
    replace: super::Replace,
    in_flight: Option<&super::InFlight>,
    cancel: Cancel<'_>,
    progress: impl Fn(f32),
) -> Result<Noted> {
    run_with_backend(
        photo,
        settings,
        target,
        replace,
        in_flight,
        &crate::develop::ExportBackend::cpu_only(),
        cancel,
        progress,
    )
}

/// [`run`], rendering SDR, HDR, and gain-map outputs through `backend` (GPU with
/// deterministic CPU fallback when configured) and requesting zero-copy packed pixel
/// formats matching `target`'s container for unwatermarked SDR exports.
#[allow(clippy::too_many_arguments)]
pub fn run_with_backend(
    photo: Photo,
    settings: &ExportSettings,
    target: &Path,
    replace: super::Replace,
    in_flight: Option<&super::InFlight>,
    backend: &crate::develop::ExportBackend,
    cancel: Cancel<'_>,
    progress: impl Fn(f32),
) -> Result<Noted> {
    run_inner(
        photo, settings, target, replace, in_flight, backend, true, cancel, progress,
    )
}

/// Like [`run_with_backend`], but exports directly from `photo.image` without
/// upgrading a reduced (`fast`) image to a full-resolution decode.
///
/// Scale-aware develop stages still scale by [`CameraImage::photo_scale`]. Edits
/// that require full-resolution data (AI Denoise, AI Film Dust Removal with a
/// dust map, or Infrared Dust Removal on a scan with an infrared plane) are
/// refused when `photo.image.fast` is true.
#[allow(clippy::too_many_arguments)]
pub fn run_image_with_backend(
    photo: Photo,
    settings: &ExportSettings,
    target: &Path,
    replace: super::Replace,
    in_flight: Option<&super::InFlight>,
    backend: &crate::develop::ExportBackend,
    cancel: Cancel<'_>,
    progress: impl Fn(f32),
) -> Result<Noted> {
    run_inner(
        photo, settings, target, replace, in_flight, backend, false, cancel, progress,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_inner(
    photo: Photo,
    settings: &ExportSettings,
    target: &Path,
    replace: super::Replace,
    in_flight: Option<&super::InFlight>,
    backend: &crate::develop::ExportBackend,
    upgrade_draft: bool,
    cancel: Cancel<'_>,
    progress: impl Fn(f32),
) -> Result<Noted> {
    check(&photo.recipe, settings, target)?;
    let target_format =
        crate::export_settings::Format::from_path(target).unwrap_or(settings.format);
    let prepared = prepare_inner(
        &photo,
        None,
        settings,
        backend,
        Some(target_format),
        upgrade_draft,
        cancel,
        &progress,
    )?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let over_limit = super::export_pixels(
        target,
        &photo.source,
        &prepared.rendered,
        &prepared.metadata,
        &prepared.options,
        &prepared.embed,
        replace,
        in_flight,
    )?;
    progress(1.);
    Ok(Noted {
        watermark: prepared.notice,
        over_limit,
        size: prepared.rendered.size(),
        hdr_peak: prepared.hdr_peak,
        filters: prepared.filter_notices,
        sdr_fallback: prepared.sdr_fallback,
    })
}

/// Refuses an export of `recipe` with `settings` to `target` that could not
/// succeed, before anything is decoded or rendered: a recipe or settings that
/// don't validate, a color space or HDR encoding the target's format can't
/// hold, and an HDR export of an edit with HDR off. [`run`] checks it first.
pub fn check(recipe: &Recipe, settings: &ExportSettings, target: &Path) -> Result<()> {
    // The target's format, not only the settings', must hold the color space or the
    // HDR encoding.
    use crate::export_settings::Format;
    let format = Format::from_path(target);
    if let Some(output) = settings.hdr_output()? {
        let format = format.ok_or_else(|| {
            rawmakase_model::error::Invalid::new(if output.gain_map {
                "A gain-map export is a JPEG or JPEG XL: name it .jpg, .jpeg, .jpe or .jxl"
            } else {
                "An HDR export is a TIFF or JPEG XL: name it .tif, .tiff or .jxl"
            })
        })?;
        Format::check_hdr(format, output)?;
    } else {
        // As the file is staged: a name no format has is refused.
        let format = format.ok_or_else(|| {
            rawmakase_model::error::Invalid::new(format!(
                "Export extension must be {}",
                Format::extensions_listed()
            ))
        })?;
        format.supports(settings.output_space()?)?;
    }
    let invalid = |e: anyhow::Error| rawmakase_model::error::Invalid::from_error(e).into();
    settings
        .check_output()
        .and_then(|()| settings.options().validate())
        .map_err(invalid)?;
    // The edit's own intent, never the editor's or display's.
    if settings.hdr_output()?.is_some() && !recipe.hdr.is_active() {
        return Err(rawmakase_model::error::Invalid::new(
            "This photo's edit has HDR off: turn on High Dynamic Range in Develop, or export it in SDR",
        )
        .into());
    }
    recipe.validate().map_err(invalid)
}

/// A photo rendered for export, with what goes in the file beside its pixels.
pub struct Prepared {
    /// The pixels, in the color space or HDR encoding the settings chose.
    pub rendered: super::Pixels,
    pub metadata: crate::camera_data::Metadata,
    pub options: crate::export_settings::ExportOptions,
    pub embed: Embed,
    /// What the export has to say besides "Exported".
    pub notice: Option<String>,
    /// How bright an HDR export gets, 1 being graphics white: the brightest channel of its
    /// pixels' light in their gamut, or the headroom a gain map states.
    pub hdr_peak: Option<f32>,
    /// Extension filter notices captured at resolution time or raised during rendering.
    pub filter_notices: Vec<crate::develop::filters::FilterNotice>,
    /// Refusal reason when Camera Raw SDR rendition fell back to HDR-off.
    pub sdr_fallback: Option<String>,
}

/// Floating-point pixels rendered in memory for tone and color measurement,
/// without file I/O, EXIF/XMP assembly, or watermarking.
pub struct MeasuredRender {
    pub image: crate::develop::ExportImage,
    pub full_size: (u32, u32),
    pub is_full: bool,
    pub filter_notices: Vec<crate::develop::filters::FilterNotice>,
    pub sdr_fallback: Option<String>,
}

/// Renders `photo` in memory for tone and color measurement in `space`, at
/// `max_edge` (ignored when `full` is true, which renders at full cropped
/// resolution). Stops between stages once `cancel` is set.
///
/// Uncovered canvas pixels (e.g., Transform with `constrain_crop: false`,
/// manual lens distortion, or uncropped panoramas) are marked `NaN` so
/// downstream measurement excludes them rather than counting them as clipped
/// white.
///
/// When `upgrade_draft` is false (an offline editable preview), keeps
/// `photo.image` without reading `photo.source` from disk — refusing edits that
/// require full resolution — reports the original's cropped `full_size` from
/// metadata, and sets `is_full: false`.
#[allow(clippy::too_many_arguments)]
pub fn render_for_measure(
    photo: &Photo,
    max_edge: u32,
    full: bool,
    upgrade_draft: bool,
    space: crate::color::OutputSpace,
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
    cancel: Cancel<'_>,
    progress: impl Fn(f32),
) -> Result<MeasuredRender> {
    photo
        .recipe
        .validate()
        .map_err(rawmakase_model::error::Invalid::from_error)?;
    let cancelled = || -> Result<()> {
        cancel.check("Cancelled")?;
        Ok(())
    };
    progress(0.05);
    let (image, verified_file) = if upgrade_draft {
        full_size(
            photo.image.clone(),
            &photo.source,
            photo.file.as_ref(),
            &photo.lenses,
            photo.demosaic,
            photo.cache.as_ref(),
            cancel,
        )?
    } else {
        check_reduced_image(&photo.recipe, &photo.image)?;
        (photo.image.clone(), None)
    };
    cancelled()?;
    progress(0.35);
    let ai = ai_source(
        photo,
        &image,
        verified_file.as_ref().or(photo.file.as_ref()),
        cancel,
    )?;
    cancelled()?;
    let recipe = photo.recipe.checked()?;
    let full_size = if image.fast && image.metadata.width > 0 && image.metadata.height > 0 {
        let g = crate::develop::Geometry::for_metadata(
            &image.metadata,
            &recipe.resolved(&image.metadata),
        );
        (g.width, g.height)
    } else {
        crate::develop::quality::rendered_size_with_ai(&image, &photo.recipe, ai.as_ref(), 0)?
    };
    let target_edge = if full { 0 } else { max_edge };
    let mut filter_notices: Vec<_> = photo
        .filters
        .notices
        .iter()
        .filter(|n| n.kind != crate::develop::filters::FilterNoticeKind::DisabledExtension)
        .cloned()
        .collect();
    let (rendered, rt_notices, sdr_fallback) =
        crate::develop::quality::render_measure_with_filters(
            &image,
            &recipe,
            ai.as_ref(),
            target_edge,
            space,
            sdr_rendition,
            &photo.filters,
            cancel,
        )?;
    filter_notices.extend(rt_notices);
    cancelled()?;
    progress(0.9);
    let is_full = !image.fast && (rendered.width(), rendered.height()) == full_size;
    Ok(MeasuredRender {
        image: rendered,
        full_size,
        is_full,
        filter_notices,
        sdr_fallback,
    })
}

/// Renders `photo` for an export with `settings` on the CPU reference backend in
/// floating-point pixels, reporting progress up to 0.85. Stops between stages once
/// `cancel` is set. Settings whose color space can't be exported (in their format, or
/// from a later release) are refused first. `preset` is a watermark a batch loaded
/// once for all its photos, laid on in place of `photo.watermark`.
pub fn prepare(
    photo: &Photo,
    preset: Option<&crate::watermark::Ready>,
    settings: &ExportSettings,
    cancel: Cancel<'_>,
    progress: &impl Fn(f32),
) -> Result<Prepared> {
    prepare_with_backend(
        photo,
        preset,
        settings,
        &crate::develop::ExportBackend::cpu_only(),
        None,
        cancel,
        progress,
    )
}

/// [`prepare`], rendering SDR, HDR, and gain-map outputs through `backend`. When
/// `target_format` is `Some` and no watermark will be drawn, requests packed `Rgb8` or
/// `Rgb16` pixels directly from `backend` for SDR exports so encoding avoids an extra
/// full-frame conversion pass. When `target_format` is `None` or a watermark is active,
/// renders `F32` pixels.
pub fn prepare_with_backend(
    photo: &Photo,
    preset: Option<&crate::watermark::Ready>,
    settings: &ExportSettings,
    backend: &crate::develop::ExportBackend,
    target_format: Option<crate::export_settings::Format>,
    cancel: Cancel<'_>,
    progress: &impl Fn(f32),
) -> Result<Prepared> {
    prepare_inner(
        photo,
        preset,
        settings,
        backend,
        target_format,
        true,
        cancel,
        progress,
    )
}

#[allow(clippy::too_many_arguments)]
fn prepare_inner(
    photo: &Photo,
    preset: Option<&crate::watermark::Ready>,
    settings: &ExportSettings,
    backend: &crate::develop::ExportBackend,
    target_format: Option<crate::export_settings::Format>,
    upgrade_draft: bool,
    cancel: Cancel<'_>,
    progress: &impl Fn(f32),
) -> Result<Prepared> {
    settings.check_output()?;
    let hdr = settings.hdr_output()?;
    if hdr.is_some() {
        // Captured with the job: the edit's own intent, never the editor's or display's.
        if !photo.recipe.hdr.is_active() {
            return Err(rawmakase_model::error::Invalid::new(
                "This photo's edit has HDR off: turn on High Dynamic Range in Develop, or export it in SDR",
            )
            .into());
        }
    }
    let cancelled = || -> Result<()> {
        cancel.check("Cancelled")?;
        Ok(())
    };
    progress(0.05);
    let policy = Policy::of(settings);
    let simple_copyright = matches!(
        &photo.watermark,
        Some(w) if w.name == crate::watermark::SIMPLE_COPYRIGHT
    );
    // Read once: for the export's metadata and the Simple Copyright
    // Watermark.
    let file = (policy.reads_file() || simple_copyright)
        .then(|| crate::photo::camera_exif(&photo.source))
        .flatten();
    // Loaded first: a missing image or font fails the export before it
    // renders.
    let mut notice = None;
    let watermark = match &photo.watermark {
        _ if preset.is_some() => preset.cloned(),
        Some(_) if simple_copyright => match copyright(&photo.values, file.as_ref()) {
            Some(text) => Some(
                crate::watermark::Watermark::simple_copyright(&text).ready(&photo.watermarks)?,
            ),
            None => {
                notice = Some("no copyright in the file for the Simple Copyright Watermark".into());
                None
            }
        },
        Some(w) => Some(w.ready(&photo.watermarks)?),
        None => None,
    };
    let (image, verified_file) = if upgrade_draft {
        full_size(
            photo.image.clone(),
            &photo.source,
            photo.file.as_ref(),
            &photo.lenses,
            photo.demosaic,
            photo.cache.as_ref(),
            cancel,
        )?
    } else {
        check_reduced_image(&photo.recipe, &photo.image)?;
        (photo.image.clone(), None)
    };
    cancelled()?;
    progress(0.4);
    let options = settings.options();
    let ai = ai_source(
        photo,
        &image,
        verified_file.as_ref().or(photo.file.as_ref()),
        cancel,
    )?;
    cancelled()?;
    let recipe = photo.recipe.checked()?;
    // Resize to Fit as a long edge, from the photo's cropped size (accounting for 2×
    // AI Upscale when active): the one size every render below takes.
    let (width, height) =
        crate::develop::quality::rendered_size_with_ai(&image, &photo.recipe, ai.as_ref(), 0)?;
    let max_edge = settings.checked_max_edge_for(width, height)?;
    let mut hdr_peak = None;
    let mut sdr_fallback = None;
    let sdr_rendition = if hdr.is_none_or(|h| h.gain_map) {
        settings.sdr_rendition_mode()?
    } else {
        crate::model::hdr::SdrRenditionMode::HdrOff
    };
    let mut filter_notices: Vec<_> = photo
        .filters
        .notices
        .iter()
        .filter(|n| n.kind != crate::develop::filters::FilterNoticeKind::DisabledExtension)
        .cloned()
        .collect();
    let rendered = match hdr {
        Some(output) => {
            if output.gain_map {
                // Render the HDR master and sRGB base together so both renditions share
                // one pass (and on Camera Raw SDR, one pre-limit HDR master pass), then
                // watermark both before computing the ISO 21496-1 gain map.
                let (mut master, mut base, rt_notices) =
                    if sdr_rendition == crate::model::hdr::SdrRenditionMode::CameraRaw {
                        crate::develop::render_hdr_and_camera_raw_sdr_with_filters(
                            &image,
                            &recipe,
                            ai.as_ref(),
                            max_edge,
                            &photo.filters,
                            cancel,
                        )?
                    } else {
                        backend.render_hdr_and_sdr_with_filters(
                            &image,
                            &recipe,
                            ai.as_ref(),
                            max_edge,
                            &photo.filters,
                            cancel,
                        )?
                    };
                filter_notices.extend(rt_notices);
                if let Some(w) = &watermark {
                    if !w.apply_hdr(&mut master) {
                        notice =
                            Some("the watermark's text has no characters its font can draw".into());
                    }
                    w.apply(&mut base);
                }
                let pair = super::GainMapPixels::new(base, &master)?;
                hdr_peak = Some(pair.metadata.peak());
                super::Pixels::GainMap(pair)
            } else {
                let (mut master, rt_notices) = backend.render_hdr_with_filters(
                    &image,
                    &recipe,
                    ai.as_ref(),
                    max_edge,
                    &photo.filters,
                    cancel,
                )?;
                filter_notices.extend(rt_notices);
                if let Some(w) = &watermark
                    && !w.apply_hdr(&mut master)
                {
                    notice =
                        Some("the watermark's text has no characters its font can draw".into());
                }
                let pixels = super::HdrPixels::encode(&master, output);
                hdr_peak = Some(pixels.brightest());
                super::Pixels::Hdr(pixels)
            }
        }
        None => {
            let pixel_format = match target_format {
                Some(fmt) => pixel_format_for(fmt, watermark.is_some()),
                None => crate::develop::ExportFormat::F32,
            };
            let space = settings.output_space()?;
            let use_camera_raw = sdr_rendition == crate::model::hdr::SdrRenditionMode::CameraRaw
                && recipe.hdr.is_active();
            let (mut rendered, rt_notices) = if use_camera_raw {
                match crate::develop::check_hdr_master(&image, &recipe) {
                    Ok(()) => {
                        let out = crate::develop::render_camera_raw_sdr_with_sharpening(
                            &image,
                            &recipe,
                            ai.as_ref(),
                            max_edge,
                            space,
                            &photo.filters,
                            options.output_sharpening,
                            cancel,
                        )?;
                        (out.image.into_format(pixel_format), out.notices)
                    }
                    Err(why) => {
                        sdr_fallback = Some(why.to_string());
                        backend.render_export_with_sharpening(
                            &image,
                            &recipe,
                            ai.as_ref(),
                            max_edge,
                            space,
                            pixel_format,
                            &photo.filters,
                            options.output_sharpening,
                            cancel,
                        )?
                    }
                }
            } else {
                backend.render_export_with_sharpening(
                    &image,
                    &recipe,
                    ai.as_ref(),
                    max_edge,
                    space,
                    pixel_format,
                    &photo.filters,
                    options.output_sharpening,
                    cancel,
                )?
            };
            filter_notices.extend(rt_notices);
            if let Some(w) = &watermark
                && !w.apply(&mut rendered)
            {
                notice = Some("the watermark's text has no characters its font can draw".into());
            }
            super::Pixels::Sdr(rendered)
        }
    };
    cancelled()?;
    progress(0.85);
    let file = file.filter(|_| policy.reads_file());
    let libraw = file
        .is_none()
        .then(|| stand_in(&photo.source, &image.metadata));
    let assembled = assemble(policy, file.as_ref(), libraw, &photo.values);
    let xmp = assembled.xmp.as_ref().map(|fields| {
        xmp(
            photo,
            &image,
            settings,
            fields,
            (rendered.width(), rendered.height()),
        )
    });
    Ok(Prepared {
        rendered,
        metadata: image.metadata.clone(),
        options,
        embed: Embed {
            camera: Some(assembled.exif),
            camera_fallback: policy.camera,
            xmp,
            ppi: settings.ppi,
        },
        notice,
        hdr_peak,
        filter_notices,
        sdr_fallback,
    })
}

/// What stands in for the camera's EXIF of `source`, which has none that
/// can be read: the decoder's capture settings in `metadata`, with the
/// dates a RAW container's own records give (a CRW's TimeStamp).
pub fn stand_in(source: &Path, metadata: &crate::camera_data::Metadata) -> exif::CameraExif {
    let mut stand_in = exif::CameraExif::from_libraw(metadata);
    stand_in.exif.extend(crate::raw::capture_date_tags(source));
    stand_in
}

/// `raw` at full resolution, as Develop decodes the photo it opens: the decode
/// cache's copy when it has one, else a decode with its highlights recovered in
/// its own buffer, for the render that follows (`develop::quality::with_recovered`).
pub fn decode_full(
    raw: Raw,
    source: &Path,
    demosaic: Demosaic,
    cache: &DecodeCache,
    cancel: Cancel<'_>,
) -> Result<CameraImage> {
    FullSize::with_cache(source, demosaic, cache.clone()).recovered(raw, false, cancel)
}

/// Refuses edits that cannot render faithfully from a reduced (`fast`) image:
/// AI Denoise needs the full-resolution plain decode, AI Film Dust Removal's
/// dust map only fits full sensor dimensions (skipping healing and asset
/// validation on `fast` images), and Infrared Dust Removal needs the full-size
/// infrared plane that reduced copies drop.
fn check_reduced_image(recipe: &Recipe, image: &CameraImage) -> Result<()> {
    if !image.fast {
        return Ok(());
    }
    let rendered = recipe.as_rendered();
    if rendered.ai_denoise.renders() {
        return Err(
            rawmakase_model::error::Invalid::new("AI Denoise needs a full-size image").into(),
        );
    }
    if rendered.ai_upscale.renders() {
        return Err(
            rawmakase_model::error::Invalid::new("AI Upscale needs a full-size image").into(),
        );
    }
    if rendered.film_dust.enabled && rendered.film_dust.asset.is_some() {
        return Err(rawmakase_model::error::Invalid::new(
            "AI Film Dust Removal needs a full-size image",
        )
        .into());
    }
    if rendered.infrared_dust.enabled
        && image.metadata.has_infrared
        && image.infrared.plane().is_none()
    {
        return Err(rawmakase_model::error::Invalid::new(
            "Infrared Dust Removal needs a full-size image",
        )
        .into());
    }
    Ok(())
}

/// The complete AI Denoise source of `photo` (full-size `image`) when its edit renders
/// AI Denoise: from the service's cache, a running job, or computed now. An export never
/// renders the plain image, or a partial result, in its place: without one it fails
/// with the reason.
fn ai_source(
    photo: &Photo,
    image: &Arc<CameraImage>,
    file: Option<&crate::storage::Identity>,
    cancel: Cancel<'_>,
) -> Result<Option<crate::develop::AiSource>> {
    let rendered = photo.recipe.as_rendered();
    if rendered.ai_upscale.renders() {
        if image.fast {
            return Err(
                rawmakase_model::error::Invalid::new("AI Upscale needs a full-size image").into(),
            );
        }
        let file = file.ok_or_else(|| {
            anyhow::anyhow!(
                "AI Upscale: the photo's file could not be identified when it was opened; open it again"
            )
        })?;
        let upscaled = photo
            .ai_upscale
            .0
            .get(&photo.source, file, image, cancel)
            .map_err(rawmakase_decode::ai::upscale::failed)?;
        return Ok(Some(crate::develop::AiSource::upscale(upscaled)));
    }
    if !rendered.ai_denoise.renders() {
        return Ok(None);
    }
    if image.fast {
        return Err(
            rawmakase_model::error::Invalid::new("AI Denoise needs a full-size image").into(),
        );
    }
    let file = file.ok_or_else(|| {
        anyhow::anyhow!(
            "AI Denoise: the photo's file could not be identified when it was opened; open it again"
        )
    })?;
    let ai = photo
        .ai
        .0
        .get(&photo.source, file, image, cancel)
        .map_err(rawmakase_decode::ai::failed)?;
    let ai = Arc::try_unwrap(ai).unwrap_or_else(|shared| (*shared).clone());
    crate::develop::AiSource::recover(ai, cancel).map(Some)
}

/// The full-resolution image: the open one, the decode cache's, or a new decode.
/// When `expected_file` is `Some`, verifies `source` still names the same photo
/// ([`crate::storage::Identity::same_photo`]) before loading, keys the decode
/// cache by the verified on-disk identity, and re-checks that identity did not
/// change during the read so a file replaced after capture is never mixed with
/// the captured recipe and identifiers. Missing or unreadable files propagate
/// their I/O error rather than reporting a file change.
fn full_size(
    image: Arc<CameraImage>,
    source: &Path,
    expected_file: Option<&crate::storage::Identity>,
    lenses: &crate::photo::LensProfiles,
    demosaic: Demosaic,
    cache: Option<&DecodeCache>,
    cancel: Cancel<'_>,
) -> Result<(Arc<CameraImage>, Option<crate::storage::Identity>)> {
    if !image.fast {
        return Ok((image, None));
    }
    let before = match expected_file {
        Some(expected) => {
            let current = crate::storage::Identity::read(source)?;
            if !current.same_photo(expected) {
                return Err(rawmakase_model::error::Changed::new(
                    "The photo's file changed after it was opened; open it again",
                )
                .into());
            }
            Some(current)
        }
        None => None,
    };
    let verify_unchanged = || -> Result<()> {
        if let Some(before) = &before
            && crate::storage::Identity::read(source)? != *before
        {
            return Err(rawmakase_model::error::Changed::new(
                "The photo's file changed after it was opened; open it again",
            )
            .into());
        }
        Ok(())
    };
    let decoded = if let Some(cache) = cache {
        let full = match &before {
            Some(file) => FullSize::of_version(Some(file), demosaic, cache.clone()),
            None => FullSize::with_cache(source, demosaic, cache.clone()),
        };
        // Looked for before the file is opened, which a copy in the cache spares.
        if let Some(cached) = full.cached(&image.metadata) {
            verify_unchanged()?;
            return Ok((Arc::new(cached), before));
        }
        full.recovered(crate::photo::open(source, lenses)?, false, cancel)?
    } else {
        crate::develop::quality::with_recovered(
            crate::photo::open(source, lenses)?
                .develop(crate::camera_data::Decode::Full(demosaic), cancel)?,
            cancel,
        )?
    };
    verify_unchanged()?;
    Ok((Arc::new(decoded), before))
}

/// How many stretches each edge of a face's box is sampled in, corners included: at
/// the strongest manual distortion the region then reaches to within a thousandth of
/// the frame of the bowed edge.
const EDGE_POINTS: usize = 16;

/// The face regions `faces` (upright, as fractions of the photo) of the image an export
/// renders, `to_view` placing a point of the photo in it, or `None` behind the camera:
/// faces cut off by the crop (or all but a sliver of them), and faces with a point of
/// their outline behind the camera, are left out, the others cut to it. None when the photo's
/// frame isn't the shape (`aspect`, width over height) of the preview the faces were
/// found in.
fn regions(
    faces: &[super::assemble::NamedFace],
    aspect: f32,
    to_view: impl Fn([f32; 2]) -> Option<[f32; 2]>,
) -> Vec<crate::xmp::regions::Region> {
    faces
        .iter()
        .filter(|f| {
            f.found
                .is_none_or(|(w, h)| h > 0 && ((w as f32 / h as f32) / aspect - 1.).abs() < 0.02)
        })
        .filter_map(|f| {
            let [x, y, w, h] = f.bbox;
            // The outline, not only the corners: distortion bows the edges, so an
            // edge can reach further out between its corners than at them.
            let mut outline = Vec::with_capacity(4 * (EDGE_POINTS + 1));
            for i in 0..=EDGE_POINTS {
                let t = i as f32 / EDGE_POINTS as f32;
                outline.extend([
                    [x + t * w, y],
                    [x + t * w, y + h],
                    [x, y + t * h],
                    [x + w, y + t * h],
                ]);
            }
            // Placed mirrored, a point behind the camera would stretch the region over
            // the frame.
            let points = outline
                .into_iter()
                .map(&to_view)
                .collect::<Option<Vec<[f32; 2]>>>()?;
            let left = points.iter().map(|c| c[0]).fold(f32::MAX, f32::min).max(0.);
            let right = points.iter().map(|c| c[0]).fold(f32::MIN, f32::max).min(1.);
            let top = points.iter().map(|c| c[1]).fold(f32::MAX, f32::min).max(0.);
            let bottom = points.iter().map(|c| c[1]).fold(f32::MIN, f32::max).min(1.);
            // At least the packet's last decimal across and down: narrower reads as 0.
            const LEAST: f32 = 1e-6;
            (right - left >= LEAST && bottom - top >= LEAST).then(|| crate::xmp::regions::Region {
                name: f.name.clone(),
                area: [
                    (left + right) / 2.,
                    (top + bottom) / 2.,
                    right - left,
                    bottom - top,
                ],
            })
        })
        .collect()
}

fn xmp(
    photo: &Photo,
    image: &CameraImage,
    settings: &ExportSettings,
    fields: &super::assemble::XmpFields,
    size: (u32, u32),
) -> String {
    // Through the geometry the export renders: a switched-off panel moves nothing.
    let rendered = photo.recipe.as_rendered();
    let map = crate::develop::ViewMapping::new(image, &rendered);
    let regions = regions(&fields.faces, map.frame().aspect(), |p| {
        map.to_view_in_front(p)
    });
    crate::xmp::write::packet(
        &photo.recipe,
        &image.metadata,
        &crate::xmp::write::Photo {
            creator_tool: crate::build_info::SOFTWARE.into(),
            raw_name: photo
                .source
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string(),
            captured: fields.captured.clone(),
            created: fields.created.clone(),
            now: crate::time::now_xmp(),
            rating: fields.rating,
            label: fields.label.clone(),
            keywords: fields.keywords.clone(),
            regions,
            size,
            title: fields.title.clone(),
            caption: fields.caption.clone(),
            rights: fields.rights.clone(),
            creators: fields.creators.clone(),
            lens: fields.lens,
            settings: fields.develop,
            format: settings.mime_type().into(),
            crop: Some(crate::develop::rendered_crop(
                &photo.recipe,
                &image.metadata,
            )),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Named faces become regions of the image exported: moved by its crop, cut to
    /// it, left out where the crop cuts them off or the frame isn't theirs.
    #[test]
    fn named_faces_are_regions_of_the_image_exported() {
        use super::super::assemble::NamedFace;
        let face = |name: &str, bbox| NamedFace {
            name: name.into(),
            bbox,
            found: Some((1500, 1000)),
        };
        let faces = [
            face("Ann", [0.3, 0.3, 0.1, 0.1]),
            face("Bo", [0.65, 0.3, 0.2, 0.2]),
            face("Cy", [0.0, 0.0, 0.1, 0.1]),
        ];
        // Cropped to the middle half across and down.
        let crop = |[x, y]: [f32; 2]| Some([(x - 0.25) * 2., (y - 0.25) * 2.]);
        let regions = regions(&faces, 1.5, crop);
        let named: Vec<(&str, [f32; 4])> =
            regions.iter().map(|r| (r.name.as_str(), r.area)).collect();
        assert_eq!(named.len(), 2, "{named:?}");
        assert_eq!(named[0].0, "Ann");
        for (a, b) in named[0].1.iter().zip([0.2, 0.2, 0.2, 0.2]) {
            assert!((a - b).abs() < 1e-5, "{named:?}");
        }
        // Bo cut at the crop's right edge.
        assert_eq!(named[1].0, "Bo");
        for (a, b) in named[1].1.iter().zip([0.9, 0.3, 0.2, 0.4]) {
            assert!((a - b).abs() < 1e-5, "{named:?}");
        }
        // Another frame's shape: none.
        assert!(regions_in(&faces, 1.0).is_empty());
    }

    /// A 300 × 200 image, its frame the whole of it, as Develop has it decoded.
    fn plain_image() -> CameraImage {
        CameraImage {
            width: 300,
            height: 200,
            pixels: vec![[0.2; 3]; 300 * 200].into(),
            metadata: crate::camera_data::Metadata {
                width: 300,
                height: 200,
                crop_width: 300,
                crop_height: 200,
                wb: [1.; 3],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            recovered: Default::default(),
            infrared: Default::default(),
        }
    }

    /// The face regions of an export follow the geometry it renders: with the Transform
    /// panel switched off, its sliders' values don't move them, as they don't move the
    /// pixels.
    #[test]
    fn face_regions_follow_a_switched_off_transform_as_rendered() {
        use crate::model::panels::{Panel, PanelState};
        let image = plain_image();
        let fields = super::super::assemble::XmpFields {
            faces: vec![super::super::assemble::NamedFace {
                name: "Ann".into(),
                bbox: [0.4, 0.4, 0.1, 0.1],
                found: Some((1500, 1000)),
            }],
            ..Default::default()
        };
        let dir = tempfile::tempdir().unwrap();
        let area = |recipe: Recipe| -> String {
            let mut photo = photo(&dir.path().join("a.dng"), &dir.path().join("cache"));
            photo.recipe = recipe;
            let packet = xmp(
                &photo,
                &image,
                &ExportSettings::default(),
                &fields,
                (300, 200),
            );
            let start = packet.find("<mwg-rs:Area ").expect("a face region");
            packet[start..][..packet[start..].find("/>").unwrap()].to_string()
        };
        let moved = Recipe {
            transform: crate::model::transform::Transform {
                offset_x: 0.2,
                scale: 0.8,
                ..Default::default()
            },
            ..Recipe::default()
        };
        let mut off = moved.clone();
        off.panels.set(Panel::Transform, PanelState::Off);
        let plain = area(Recipe::default());
        assert_ne!(area(moved), plain, "the transform moves the region");
        assert_eq!(area(off), plain);
    }

    /// Under manual distortion a box's edges bow, so an edge can reach further out
    /// between its corners than at them: the region covers the whole face as the
    /// export renders it. Measured on a 300 × 200 frame, Distortion −100, a face at
    /// [0.7, 0.3, 0.1, 0.4]: the corners reach 0.895 across, the right edge's middle
    /// 0.910.
    #[test]
    fn a_region_covers_the_face_where_distortion_bows_its_edges() {
        let image = plain_image();
        let recipe = Recipe {
            lens_manual_distortion: -1.,
            ..Recipe::default()
        };
        let rendered = recipe.as_rendered();
        let map = crate::develop::ViewMapping::new(&image, &rendered);
        let to_view = |p| map.to_view_in_front(p);
        let bbox = [0.7f32, 0.3, 0.1, 0.4];
        let face = super::super::assemble::NamedFace {
            name: "Ann".into(),
            bbox,
            found: None,
        };
        let written = regions(std::slice::from_ref(&face), map.frame().aspect(), to_view);
        let [x, y, w, h] = written[0].area;
        let (left, right, top, bottom) = (x - w / 2., x + w / 2., y - h / 2., y + h / 2.);
        // The box's outline, finely sampled, as the export renders it.
        let mut reach = [f32::MAX, f32::MIN, f32::MAX, f32::MIN];
        for i in 0..=200 {
            let t = i as f32 / 200.;
            for p in [
                [bbox[0] + t * bbox[2], bbox[1]],
                [bbox[0] + t * bbox[2], bbox[1] + bbox[3]],
                [bbox[0], bbox[1] + t * bbox[3]],
                [bbox[0] + bbox[2], bbox[1] + t * bbox[3]],
            ] {
                let [vx, vy] = to_view(p).expect("in front");
                reach = [
                    reach[0].min(vx),
                    reach[1].max(vx),
                    reach[2].min(vy),
                    reach[3].max(vy),
                ];
            }
        }
        let tolerance = 1e-3;
        assert!(left <= reach[0] + tolerance, "{left} > {}", reach[0]);
        assert!(right >= reach[1] - tolerance, "{right} < {}", reach[1]);
        assert!(top <= reach[2] + tolerance, "{top} > {}", reach[2]);
        assert!(bottom >= reach[3] - tolerance, "{bottom} < {}", reach[3]);
    }

    /// Every region an export writes reads back: a face the crop leaves a sliver of,
    /// narrower than the packet's six decimals, is left out rather than written as an
    /// area of width 0, which readers refuse.
    #[test]
    fn a_face_the_crop_leaves_a_sliver_of_is_left_out() -> Result<()> {
        let face = |name: &str, bbox| super::super::assemble::NamedFace {
            name: name.into(),
            bbox,
            found: Some((1500, 1000)),
        };
        let fields = super::super::assemble::XmpFields {
            faces: vec![
                face("Ann", [0.4, 0.4, 0.1, 0.1]),
                face("Bo", [0.9999998, 0.4, 0.1, 0.1]),
            ],
            ..Default::default()
        };
        let dir = tempfile::tempdir()?;
        let photo = photo(&dir.path().join("a.dng"), &dir.path().join("cache"));
        let packet = xmp(
            &photo,
            &plain_image(),
            &ExportSettings::default(),
            &fields,
            (300, 200),
        );
        let written = packet.matches("<mwg-rs:Area ").count();
        let read = crate::xmp::descriptive::read(&packet)?
            .faces
            .unwrap_or_default();
        assert_eq!(read.len(), written, "{packet}");
        assert_eq!(
            read.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["Ann"]
        );
        Ok(())
    }

    fn regions_in(
        faces: &[super::super::assemble::NamedFace],
        aspect: f32,
    ) -> Vec<crate::xmp::regions::Region> {
        regions(faces, aspect, Some)
    }

    /// A face with a corner Upright's perspective puts behind the camera is left out:
    /// placed mirrored, its corners would span the whole frame and name the region
    /// someone who isn't there.
    #[test]
    fn a_face_behind_the_camera_is_left_out() {
        let face = |name: &str, x: f32| super::super::assemble::NamedFace {
            name: name.into(),
            bbox: [x, 0.4, 0.1, 0.1],
            found: None,
        };
        // Behind the camera right of the middle.
        let written = regions(&[face("Ann", 0.2), face("Bo", 0.45)], 1.5, |p| {
            (p[0] < 0.5).then_some(p)
        });
        assert_eq!(
            written.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["Ann"]
        );
    }
    use crate::exif::{CameraExif, Field, tag};
    use std::sync::atomic::{AtomicBool, Ordering};

    /// The photo at `source`, its image decoded already, as Develop has it.
    fn photo(source: &Path, cache: &Path) -> Photo {
        let metadata = crate::camera_data::Metadata {
            make: "Canon".into(),
            model: "EOS 300D".into(),
            shutter: 0.01,
            aperture: 4.,
            iso: 200.,
            focal: 35.,
            ..Default::default()
        };
        Photo {
            image: Arc::new(CameraImage {
                width: 4,
                height: 2,
                recovered: Default::default(),
                pixels: vec![[0.2; 3]; 8].into(),
                metadata,
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            }),
            source: source.to_path_buf(),
            recipe: Recipe::default(),
            values: Default::default(),
            watermark: None,
            watermarks: Default::default(),
            demosaic: Demosaic::default(),
            cache: Some(DecodeCache::new(cache.to_path_buf(), u64::MAX, "test")),
            lenses: crate::photo::LensProfiles::none(),
            ai: crate::ai_denoise::AiService::refusing("no AI Denoise here"),
            ai_upscale: rawmakase_decode::ai::upscale::UpscaleService::refusing(
                "no AI Upscale here",
            ),
            file: None,
            filters: Arc::new(crate::develop::filters::ResolvedFilters::none()),
        }
    }

    /// An AI Denoise service that answers with a fixed pattern, and counts its calls.
    struct Flat(std::sync::atomic::AtomicUsize, f32);
    impl crate::ai_denoise::AiBase for Flat {
        fn get(
            &self,
            _: &Path,
            _: &crate::storage::Identity,
            plain: &Arc<CameraImage>,
            _: Cancel<'_>,
        ) -> Result<Arc<CameraImage>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            let mut image = (**plain).clone();
            image.recovered = Default::default();
            // Not the plain image's pattern: rows instead of columns.
            for (i, p) in image.pixels.iter_mut().enumerate() {
                *p = [0.02 + self.1 * ((i / plain.width as usize) % 7) as f32 / 30.; 3];
            }
            Ok(Arc::new(image))
        }
    }

    fn with_ai(mut photo: Photo, amount: f32) -> Photo {
        photo.recipe.ai_denoise = crate::model::ai_denoise::AiDenoise {
            enabled: true,
            amount,
        };
        photo
    }

    /// Without the AI result, an export with AI Denoise on fails with the reason and
    /// writes nothing; it never renders the plain image in its place.
    #[test]
    fn an_export_with_ai_denoise_and_no_service_fails_closed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("a.dng");
        std::fs::write(&source, b"synthetic")?;
        let mut photo = with_ai(photo(&source, &dir.path().join("cache")), 1.);
        photo.file = crate::storage::Identity::read(&source).ok();
        let target = dir.path().join("out.jpg");
        let error = run(
            photo,
            &ExportSettings::default(),
            &target,
            super::super::Replace::NoClobber,
            None,
            Cancel::NEVER,
            |_| {},
        )
        .unwrap_err();
        assert!(error.to_string().contains("no AI Denoise here"), "{error}");
        assert!(!target.exists());
        Ok(())
    }

    /// Without the AI Upscale result, an export with AI Upscale on fails closed
    /// and writes nothing; it never silently exports the 1× image.
    #[test]
    fn an_export_with_ai_upscale_and_no_service_fails_closed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("a.dng");
        std::fs::write(&source, b"synthetic")?;
        let mut photo = photo(&source, &dir.path().join("cache"));
        photo.recipe.switch_ai_upscale(true);
        photo.file = crate::storage::Identity::read(&source).ok();
        let target = dir.path().join("out.jpg");
        let error = run(
            photo,
            &ExportSettings::default(),
            &target,
            super::super::Replace::NoClobber,
            None,
            Cancel::NEVER,
            |_| {},
        )
        .unwrap_err();
        assert!(error.to_string().contains("AI Upscale"), "{error}");
        assert!(!target.exists());
        Ok(())
    }

    /// Settings no export can write are refused as invalid before anything
    /// renders, whether the settings' format or the target's can't hold them.
    #[test]
    fn settings_an_export_cannot_write_are_invalid() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("a.dng");
        std::fs::write(&source, b"synthetic")?;
        let prophoto = ExportSettings {
            color_space: crate::color::output::OutputSpace::ProPhoto,
            ..ExportSettings::default()
        };
        assert!(
            prophoto
                .check_output()
                .unwrap_err()
                .is::<rawmakase_model::error::Invalid>()
        );
        // ProPhoto RGB in JPEG settings, and TIFF settings sent to a JPEG target.
        let tiff = ExportSettings {
            format: crate::export_settings::Format::Tiff,
            ..prophoto.clone()
        };
        for settings in [prophoto, tiff] {
            let target = dir.path().join("out.jpg");
            let error = run(
                photo(&source, &dir.path().join("cache")),
                &settings,
                &target,
                super::super::Replace::NoClobber,
                None,
                Cancel::NEVER,
                |_| {},
            )
            .unwrap_err();
            assert!(error.is::<rawmakase_model::error::Invalid>(), "{error:#}");
            assert!(!target.exists());
        }
        // A target that names no export format.
        let target = dir.path().join("out.webp");
        let error = run(
            photo(&source, &dir.path().join("cache")),
            &ExportSettings::default(),
            &target,
            super::super::Replace::NoClobber,
            None,
            Cancel::NEVER,
            |_| {},
        )
        .unwrap_err();
        assert!(error.is::<rawmakase_model::error::Invalid>(), "{error:#}");
        Ok(())
    }

    /// A photo whose file could not be identified when it was decoded gets no AI result:
    /// nothing proves the service's would be of the same file.
    #[test]
    fn an_export_without_the_decoded_files_identity_fails_closed() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("a.dng");
        std::fs::write(&source, b"synthetic")?;
        let flat = Arc::new(Flat(Default::default(), 0.6));
        let mut photo = with_ai(photo(&source, &dir.path().join("cache")), 1.);
        photo.ai = crate::ai_denoise::AiService(flat.clone());
        let error = prepare(
            &photo,
            None,
            &ExportSettings::default(),
            Cancel::NEVER,
            &|_| {},
        )
        .err()
        .unwrap();
        assert!(
            error.to_string().contains("could not be identified"),
            "{error}"
        );
        assert_eq!(flat.0.load(Ordering::SeqCst), 0);
        Ok(())
    }

    /// The service's source is what the export renders, blended by Amount; with AI
    /// Denoise off the service is never asked and the render is the plain one.
    #[test]
    fn an_export_renders_the_services_source_and_off_never_asks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("a.dng");
        std::fs::write(&source, b"synthetic")?;
        let flat = Arc::new(Flat(Default::default(), 0.6));
        let render = |photo: &Photo| -> Result<Vec<[f32; 3]>> {
            match prepare(
                photo,
                None,
                &ExportSettings::default(),
                Cancel::NEVER,
                &|_| {},
            )?
            .rendered
            {
                crate::export::Pixels::Sdr(image) => Ok(image.pixels().to_vec()),
                crate::export::Pixels::Hdr(_) | crate::export::Pixels::GainMap(_) => {
                    anyhow::bail!("an SDR export rendered HDR")
                }
            }
        };
        let mut plain = photo(&source, &dir.path().join("cache"));
        plain.ai = crate::ai_denoise::AiService(flat.clone());
        plain.file = crate::storage::Identity::read(&source).ok();
        // Big enough for the tone stage to keep a pattern.
        let mut image = (*plain.image).clone();
        (image.width, image.height) = (64, 48);
        // A frame of that size and a camera that renders (the engine's fixtures').
        (image.metadata.width, image.metadata.height) = (64, 48);
        image.metadata.matrix = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        image.metadata.wb = [1.; 3];
        image.metadata.daylight_wb = [1.; 3];
        image.pixels = (0..64 * 48)
            .map(|i| [0.02 + (i % 64) as f32 / 300.; 3])
            .collect();
        plain.image = Arc::new(image);
        let off = render(&plain)?;
        // Off at a moved Amount, and on at Amount 0, are the plain render.
        let mut moved = plain.clone();
        moved.recipe.ai_denoise.amount = 0.9;
        assert_eq!(render(&moved)?, off);
        assert_eq!(render(&with_ai(plain.clone(), 0.))?, off);
        assert_eq!(flat.0.load(Ordering::SeqCst), 0);
        let full = render(&with_ai(plain.clone(), 1.))?;
        let half = render(&with_ai(plain, 0.5))?;
        assert_eq!(flat.0.load(Ordering::SeqCst), 2);
        assert_ne!(full, off);
        // Half way is neither (the tone stage is not linear, so not checked as a mean).
        assert!(half != full && half != off);
        Ok(())
    }

    /// The EXIF of `photo`'s JPEG export.
    fn exported(photo: Photo, dir: &Path) -> Result<CameraExif> {
        let settings = ExportSettings {
            include: crate::export_settings::Include::AllExceptCameraRaw,
            ..Default::default()
        };
        let target = dir.join("out.jpg");
        let _ = std::fs::remove_file(&target);
        let cancel = AtomicBool::new(false);
        run(
            photo,
            &settings,
            &target,
            super::super::Replace::NoClobber,
            None,
            Cancel::new(&cancel),
            |_| {},
        )?;
        crate::exif::read(&target).ok_or_else(|| anyhow::anyhow!("no EXIF in the export"))
    }

    fn text(exif: &CameraExif, tag: u16) -> Option<String> {
        exif.main
            .iter()
            .chain(&exif.exif)
            .chain(&exif.gps)
            .find(|f| f.tag == tag)
            .and_then(Field::text)
    }

    /// A CR3's and an MRW's camera EXIF go with their exports as a CR2's
    /// does: the creator, copyright and description, the dates, the
    /// serial numbers, the exposure program and GPS (#671).
    #[test]
    fn a_cr3s_and_an_mrws_camera_exif_go_with_their_exports() -> Result<()> {
        use super::super::exif::{Container, camera_raw};
        let camera = CameraExif {
            main: vec![
                Field::ascii(tag::IMAGE_DESCRIPTION, "Harbour at dusk"),
                Field::ascii(tag::MAKE, "Canon"),
                Field::ascii(tag::MODEL, "Canon EOS R5m2"),
                Field::ascii(tag::ARTIST, "Ann Example"),
                Field::ascii(tag::COPYRIGHT, "Ann Example 2024"),
            ],
            exif: vec![
                Field::short(0x8822, 1),
                Field::ascii(tag::DATE_TIME_ORIGINAL, "2024:08:20 15:24:34"),
                Field::ascii(tag::DATE_TIME_DIGITIZED, "2024:08:20 15:24:35"),
                Field::ascii(tag::OFFSET_TIME_ORIGINAL, "+02:00"),
                Field::ascii(0xa431, "143302103530"),
                Field::ascii(tag::LENS_MODEL, "RF135mm F1.8 L IS USM"),
                Field::ascii(tag::MAKER_NOTE, "maker note"),
            ],
            gps: vec![
                Field::ascii(tag::GPS_LATITUDE_REF, "N"),
                Field::rational(tag::GPS_LATITUDE, 52, 1),
            ],
        };
        let dir = tempfile::tempdir()?;
        for (container, name) in [(Container::Cr3, "a.CR3"), (Container::Mrw, "a.MRW")] {
            let source = dir.path().join(name);
            std::fs::write(&source, camera_raw(container, camera.clone()))?;
            let out = exported(photo(&source, dir.path()), dir.path())?;
            for (tag, value) in [
                (tag::IMAGE_DESCRIPTION, "Harbour at dusk"),
                (tag::MODEL, "Canon EOS R5m2"),
                (tag::ARTIST, "Ann Example"),
                (tag::COPYRIGHT, "Ann Example 2024"),
                (tag::DATE_TIME_ORIGINAL, "2024:08:20 15:24:34"),
                (tag::DATE_TIME_DIGITIZED, "2024:08:20 15:24:35"),
                (tag::OFFSET_TIME_ORIGINAL, "+02:00"),
                (0xa431, "143302103530"),
                (tag::LENS_MODEL, "RF135mm F1.8 L IS USM"),
                (tag::GPS_LATITUDE_REF, "N"),
            ] {
                assert_eq!(text(&out, tag).as_deref(), Some(value), "{name} {tag:#x}");
            }
            let program = out.exif.iter().find(|f| f.tag == 0x8822);
            assert_eq!(program.and_then(Field::number), Some(1.), "{name}");
            assert_eq!(out.gps.len(), 2, "{name}");
            // The maker note's offsets point into the RAW.
            assert!(out.get(tag::MAKER_NOTE).is_none(), "{name}");
        }
        Ok(())
    }

    /// A CRW has no EXIF: its export carries the decoder's capture settings
    /// and the date of its TimeStamp record (#671).
    #[test]
    fn a_crws_export_is_dated_by_its_time_stamp() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("a.CRW");
        // 2016-12-23 17:05:30 on the camera's clock.
        std::fs::write(&source, super::super::exif::dated_crw(1_482_512_730))?;
        let out = exported(photo(&source, dir.path()), dir.path())?;
        assert_eq!(
            text(&out, tag::DATE_TIME_ORIGINAL).as_deref(),
            Some("2016:12:23 17:05:30")
        );
        assert_eq!(text(&out, tag::MODEL).as_deref(), Some("EOS 300D"));
        let f_number = out.exif.iter().find(|f| f.tag == tag::F_NUMBER);
        assert_eq!(f_number.and_then(Field::number), Some(4.));
        Ok(())
    }

    /// Export reads the full-size image from the cache it is given, which
    /// follows the folder chosen in Preferences, not the default directory.
    #[test]
    fn a_full_size_decode_reads_the_given_cache() -> Result<()> {
        let chart = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("../../tests/corpus/charts/synthetic-d65.dng");
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "test");
        let raw = crate::photo::open(&chart, &crate::photo::LensProfiles::none())?;
        let cached = CameraImage {
            width: 4,
            height: 3,
            recovered: Default::default(),
            pixels: vec![[0.5; 3]; 12].into(),
            metadata: raw.metadata.clone(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let _ = cached.recovered.set(Arc::new(cached.clone()));
        cache.store(&cache.key(&chart, Demosaic::default())?, &cached)?;
        let image = decode_full(raw, &chart, Demosaic::default(), &cache, Cancel::NEVER)?;
        assert_eq!((image.width, image.height), (4, 3));
        Ok(())
    }

    /// A photo decoded for export has its highlights recovered in the decode's own
    /// buffer, which the render then samples, and renders what a decode recovered
    /// into a second buffer renders.
    #[test]
    fn a_decode_for_export_holds_one_buffer_and_renders_the_same() -> Result<()> {
        let chart = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("../../tests/corpus/charts/synthetic-d65.dng");
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "test");
        let raw = crate::photo::open(&chart, &crate::photo::LensProfiles::none())?;
        let apart = crate::photo::open(&chart, &crate::photo::LensProfiles::none())?.develop(
            crate::camera_data::Decode::Full(Demosaic::default()),
            Cancel::NEVER,
        )?;
        let image = decode_full(raw, &chart, Demosaic::default(), &cache, Cancel::NEVER)?;
        let recovered = image.recovered.get().expect("recovered when decoded");
        assert!(image.pixels.shares_buffer(&recovered.pixels));
        assert_ne!(image.pixels, recovered.pixels, "the chart has highlights");
        // An export never fills the cache.
        assert!(!cache.contains(&cache.key(&chart, Demosaic::default())?));
        let recipe = Recipe {
            highlights: -0.7,
            ..Default::default()
        };
        let recipe = recipe.checked()?;
        let space = crate::color::OutputSpace::Srgb;
        let render = |image: &CameraImage| {
            crate::develop::render_export(image, &recipe, None, 0, space, Cancel::NEVER)
        };
        assert!(render(&image)?.pixels() == render(&apart)?.pixels());
        assert!(image.pixels.shares_buffer(&recovered.pixels));
        Ok(())
    }

    /// A full-size export read from the decode cache measures its own lateral
    /// chromatic aberration (Auto CA), never the one the half-size image on screen
    /// was measured with, as a decode of the file would (#868).
    #[test]
    fn a_cached_full_size_image_keeps_no_half_size_measurement() -> Result<()> {
        let chart = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("../../tests/corpus/charts/synthetic-d65.dng");
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "test");
        let metadata = crate::photo::open(&chart, &crate::photo::LensProfiles::none())?.metadata;
        let image = |width: u32, height: u32, fast: bool| {
            let image = CameraImage {
                width,
                height,
                recovered: Default::default(),
                pixels: vec![[0.5; 3]; (width * height) as usize].into(),
                metadata: metadata.clone(),
                fast,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            };
            let _ = image.recovered.set(Arc::new(image.clone()));
            image
        };
        cache.store(
            &cache.key(&chart, Demosaic::default())?,
            &image(4, 3, false),
        )?;
        // The half-size image, measured by a preview render.
        let half = Arc::new(image(2, 2, true));
        let measured = rawmakase_model::optics::Radial::new(vec![0., 1.], vec![1., 1.001]).unwrap();
        let _ = half
            .metadata
            .lateral_ca
            .set(Some([measured.clone(), measured]));
        let (full, _) = full_size(
            half,
            &chart,
            None,
            &crate::photo::LensProfiles::none(),
            Demosaic::default(),
            Some(&cache),
            Cancel::NEVER,
        )?;
        assert_eq!((full.width, full.height), (4, 3));
        assert!(full.metadata.lateral_ca.get().is_none());
        // Its recovered image is the same decode, with the same measurement.
        assert!(std::sync::Arc::ptr_eq(
            &full.metadata.lateral_ca,
            &full.recovered.get().unwrap().metadata.lateral_ca
        ));
        Ok(())
    }

    /// `prepare_with_backend` routes both HDR master exports (`Pixels::Hdr`) and gain-map
    /// exports (`Pixels::GainMap`) through `ExportBackend`, applying watermarks to both
    /// renditions before gain-map computation and matching `prepare` bit-for-bit on CPU.
    #[test]
    fn prepare_with_backend_renders_hdr_and_gain_map_with_watermarks() -> Result<()> {
        use crate::color::hdr_output::{HdrGamut, HdrOutput, HdrTransfer};
        use crate::export_settings::Format;
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("hdr.dng");
        std::fs::write(&source, b"synthetic")?;
        let mut p = photo(&source, &dir.path().join("cache"));
        let mut image = (*p.image).clone();
        (image.width, image.height) = (48, 32);
        (image.metadata.width, image.metadata.height) = (48, 32);
        image.metadata.matrix = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        image.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        image.metadata.wb = [1.; 3];
        image.metadata.daylight_wb = [1.; 3];
        image.pixels = (0..48 * 32)
            .map(|i| {
                let x = (i % 48) as f32 / 47.;
                [0.05 + 2.5 * x, 0.05 + 2.0 * x, 0.05 + 1.5 * x]
            })
            .collect();
        p.image = Arc::new(image);
        p.recipe.hdr.enabled = true;
        p.recipe.hdr.limit = 2.3;
        p.watermark = Some(crate::watermark::Watermark {
            name: "test".into(),
            text: "Test".into(),
            ..crate::watermark::fonts::test_watermark()
        });

        let cpu = crate::develop::ExportBackend::cpu_only();

        // 1. HDR master (PQ Rec.2020 TIFF)
        let hdr_settings = ExportSettings {
            format: Format::Tiff,
            hdr: Some(HdrOutput {
                gamut: HdrGamut::Rec2020,
                transfer: HdrTransfer::Pq,
                gain_map: false,
            }),
            ..Default::default()
        };
        let ref_hdr = prepare(&p, None, &hdr_settings, Cancel::NEVER, &|_| {})?;
        let got_hdr = prepare_with_backend(
            &p,
            None,
            &hdr_settings,
            &cpu,
            Some(Format::Tiff),
            Cancel::NEVER,
            &|_| {},
        )?;
        match (&ref_hdr.rendered, &got_hdr.rendered) {
            (crate::export::Pixels::Hdr(a), crate::export::Pixels::Hdr(b)) => {
                assert_eq!((a.width, a.height), (b.width, b.height));
                assert_eq!(a.pixels, b.pixels);
            }
            _ => anyhow::bail!("expected Pixels::Hdr"),
        }

        // 2. Gain-map JPEG (ISO 21496-1 over sRGB base)
        let gm_settings = ExportSettings {
            format: Format::Jpeg,
            hdr: Some(HdrOutput {
                gamut: HdrGamut::Rec709,
                transfer: HdrTransfer::default(),
                gain_map: true,
            }),
            ..Default::default()
        };
        let ref_gm = prepare(&p, None, &gm_settings, Cancel::NEVER, &|_| {})?;
        let got_gm = prepare_with_backend(
            &p,
            None,
            &gm_settings,
            &cpu,
            Some(Format::Jpeg),
            Cancel::NEVER,
            &|_| {},
        )?;
        match (&ref_gm.rendered, &got_gm.rendered) {
            (crate::export::Pixels::GainMap(a), crate::export::Pixels::GainMap(b)) => {
                assert_eq!(a.base.pixels(), b.base.pixels());
                assert_eq!(a.map, b.map);
                assert_eq!(a.metadata, b.metadata);
            }
            _ => anyhow::bail!("expected Pixels::GainMap"),
        }
        Ok(())
    }

    #[test]
    fn run_image_with_backend_keeps_reduced_image_without_redecoding() -> Result<()> {
        use crate::export_settings::Format;
        let dir = tempfile::tempdir()?;
        // Non-existent source path: any attempt by `full_size` to re-decode
        // the RAW at full sensor resolution would fail immediately.
        let missing_source = dir.path().join("never-opened.dng");
        let mut p = photo(&missing_source, &dir.path().join("cache"));
        let mut reduced = plain_image();
        (reduced.width, reduced.height) = (150, 100);
        reduced.pixels = vec![[0.2, 0.25, 0.3]; 150 * 100].into();
        reduced.fast = true;
        reduced.pixels.share();
        let _ = reduced.recovered.set(Arc::new(reduced.clone()));
        assert!((reduced.photo_scale() - 0.5).abs() < 1e-6);
        p.image = Arc::new(reduced);

        let target = dir.path().join("reduced.png");
        let mut settings = ExportSettings::default();
        settings.choose_format(Format::Png);
        let noted = run_image_with_backend(
            p,
            &settings,
            &target,
            crate::export::Replace::Overwrite,
            None,
            &crate::develop::ExportBackend::cpu_only(),
            Cancel::NEVER,
            |_| {},
        )?;
        assert_eq!(noted.size, (150, 100));
        assert!(target.is_file());
        Ok(())
    }

    #[test]
    fn run_image_with_backend_refuses_ai_denoise_on_reduced_image() -> Result<()> {
        use crate::export_settings::Format;
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("photo.dng");
        std::fs::write(&source, b"synthetic")?;
        let mut p = photo(&source, &dir.path().join("cache"));
        let mut reduced = (*p.image).clone();
        (reduced.width, reduced.height) = (150, 100);
        reduced.pixels = vec![[0.2, 0.25, 0.3]; 150 * 100].into();
        reduced.fast = true;
        reduced.pixels.share();
        let _ = reduced.recovered.set(Arc::new(reduced.clone()));
        p.image = Arc::new(reduced);
        p.recipe.ai_denoise.enabled = true;
        p.recipe.ai_denoise.amount = 1.;

        let target = dir.path().join("ai.png");
        let mut settings = ExportSettings::default();
        settings.choose_format(Format::Png);
        let err = run_image_with_backend(
            p,
            &settings,
            &target,
            crate::export::Replace::Overwrite,
            None,
            &crate::develop::ExportBackend::cpu_only(),
            Cancel::NEVER,
            |_| {},
        )
        .unwrap_err();
        assert!(
            err.downcast_ref::<rawmakase_model::error::Invalid>()
                .is_some(),
            "expected Invalid error, got {err:#}"
        );
        assert!(!target.exists());
        Ok(())
    }

    #[test]
    fn run_image_with_backend_refuses_ai_upscale_on_reduced_image() -> Result<()> {
        use crate::export_settings::Format;
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("photo.dng");
        std::fs::write(&source, b"synthetic")?;
        let mut p = photo(&source, &dir.path().join("cache"));
        let mut reduced = (*p.image).clone();
        (reduced.width, reduced.height) = (150, 100);
        reduced.pixels = vec![[0.2, 0.25, 0.3]; 150 * 100].into();
        reduced.fast = true;
        reduced.pixels.share();
        let _ = reduced.recovered.set(Arc::new(reduced.clone()));
        p.image = Arc::new(reduced);
        p.recipe.switch_ai_upscale(true);

        let target = dir.path().join("ai-upscale.png");
        let mut settings = ExportSettings::default();
        settings.choose_format(Format::Png);
        let err = run_image_with_backend(
            p,
            &settings,
            &target,
            crate::export::Replace::Overwrite,
            None,
            &crate::develop::ExportBackend::cpu_only(),
            Cancel::NEVER,
            |_| {},
        )
        .unwrap_err();
        assert!(
            err.downcast_ref::<rawmakase_model::error::Invalid>()
                .is_some(),
            "expected Invalid error, got {err:#}"
        );
        assert!(!target.exists());
        Ok(())
    }

    #[test]
    fn run_image_with_backend_refuses_dust_removal_on_reduced_image() -> Result<()> {
        use crate::export_settings::Format;
        use rawmakase_model::model::film_dust::{FilmDust, FilmDustAsset};
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("photo.dng");
        std::fs::write(&source, b"synthetic")?;
        let mut settings = ExportSettings::default();
        settings.choose_format(Format::Png);

        let make_reduced = |has_infrared: bool| {
            let mut reduced = plain_image();
            (reduced.width, reduced.height) = (150, 100);
            reduced.pixels = vec![[0.2, 0.25, 0.3]; 150 * 100].into();
            reduced.metadata.has_infrared = has_infrared;
            reduced.fast = true;
            reduced.pixels.share();
            let _ = reduced.recovered.set(Arc::new(reduced.clone()));
            Arc::new(reduced)
        };

        // AI Film Dust Removal with a dust map asset is refused on a reduced image.
        let mut p = photo(&source, &dir.path().join("cache"));
        p.image = make_reduced(false);
        p.recipe.film_dust = FilmDust {
            enabled: true,
            asset: Some(FilmDustAsset {
                id: format!("sha256:{}", "0".repeat(64)),
                width: 300,
                height: 200,
                manifest_sha256: "0".repeat(64),
                within_contract: false,
                unknown: Default::default(),
            }),
            ..Default::default()
        };
        let film_target = dir.path().join("film_dust.png");
        let err = run_image_with_backend(
            p,
            &settings,
            &film_target,
            crate::export::Replace::Overwrite,
            None,
            &crate::develop::ExportBackend::cpu_only(),
            Cancel::NEVER,
            |_| {},
        )
        .unwrap_err();
        assert!(
            err.downcast_ref::<rawmakase_model::error::Invalid>()
                .is_some()
                && err.to_string().contains("AI Film Dust Removal"),
            "expected Invalid for film dust on reduced image, got {err:#}"
        );
        assert!(!film_target.exists());

        // Infrared Dust Removal is refused when the source has an infrared plane
        // that the reduced image dropped.
        let mut p = photo(&source, &dir.path().join("cache"));
        p.image = make_reduced(true);
        p.recipe.infrared_dust.enabled = true;
        let ir_target = dir.path().join("ir_dust.png");
        let err = run_image_with_backend(
            p,
            &settings,
            &ir_target,
            crate::export::Replace::Overwrite,
            None,
            &crate::develop::ExportBackend::cpu_only(),
            Cancel::NEVER,
            |_| {},
        )
        .unwrap_err();
        assert!(
            err.downcast_ref::<rawmakase_model::error::Invalid>()
                .is_some()
                && err.to_string().contains("Infrared Dust Removal"),
            "expected Invalid for infrared dust on reduced image, got {err:#}"
        );
        assert!(!ir_target.exists());
        Ok(())
    }

    #[test]
    fn render_for_measure_tracks_preview_vs_full_and_respects_cancel() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("missing.dng");
        let p = photo(&source, &dir.path().join("cache"));

        // Downscaled preview render reports is_full = false (photo is 4×2).
        let preview = render_for_measure(
            &p,
            2,
            false,
            true,
            crate::color::OutputSpace::Srgb,
            crate::model::hdr::SdrRenditionMode::HdrOff,
            Cancel::NEVER,
            |_| {},
        )?;
        assert!(!preview.is_full);
        assert_eq!(preview.image.width().max(preview.image.height()), 2);
        assert!(preview.full_size.0.max(preview.full_size.1) > 2);

        // Full render reports is_full = true.
        let full = render_for_measure(
            &p,
            2,
            true,
            true,
            crate::color::OutputSpace::ProPhoto,
            crate::model::hdr::SdrRenditionMode::HdrOff,
            Cancel::NEVER,
            |_| {},
        )?;
        assert!(full.is_full);
        assert_eq!((full.image.width(), full.image.height()), full.full_size);

        // Offline reduced image (upgrade_draft = false) never reads photo.source
        // even if a file exists there, reports metadata's full dimensions, and
        // never claims is_full = true.
        let bogus_on_disk = dir.path().join("reappeared.dng");
        std::fs::write(&bogus_on_disk, b"not a valid raw file")?;
        let mut offline = photo(&bogus_on_disk, &dir.path().join("cache"));
        let mut reduced = (*offline.image).clone();
        reduced.fast = true;
        reduced.metadata.width = 40;
        reduced.metadata.height = 20;
        offline.image = Arc::new(reduced);
        let offline_preview = render_for_measure(
            &offline,
            1600,
            false,
            false,
            crate::color::OutputSpace::Srgb,
            crate::model::hdr::SdrRenditionMode::HdrOff,
            Cancel::NEVER,
            |_| {},
        )?;
        assert!(!offline_preview.is_full);
        assert_eq!(offline_preview.full_size, (40, 20));

        // Pre-set cancel flag stops immediately.
        let cancelled = std::sync::atomic::AtomicBool::new(true);
        let err = render_for_measure(
            &p,
            4,
            false,
            true,
            crate::color::OutputSpace::Srgb,
            crate::model::hdr::SdrRenditionMode::HdrOff,
            Cancel::new(&cancelled),
            |_| {},
        )
        .err()
        .expect("cancelled render_for_measure must error");
        assert!(err.to_string().contains("Cancelled"), "{err:#}");
        Ok(())
    }

    #[test]
    fn render_for_measure_marks_uncovered_transform_corners_nan_without_white_clipping()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("transform.dng");
        let mut p = photo(&source, &dir.path().join("cache"));
        let metadata = crate::camera_data::Metadata {
            width: 32,
            height: 32,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        };
        p.image = Arc::new(CameraImage {
            width: 32,
            height: 32,
            recovered: Default::default(),
            pixels: vec![[0.18; 3]; 32 * 32].into(),
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        p.recipe.transform.scale = 0.5;
        p.recipe.transform.rotate = 10.;
        p.recipe.constrain_crop = false;

        let corner = rawmakase_model::rendered::MeasureRect {
            label: Some("corner".into()),
            x: 0.0,
            y: 0.0,
            width: 0.1,
            height: 0.1,
        };
        for mode in [
            crate::model::hdr::SdrRenditionMode::HdrOff,
            crate::model::hdr::SdrRenditionMode::CameraRaw,
        ] {
            p.recipe.hdr.enabled = mode == crate::model::hdr::SdrRenditionMode::CameraRaw;
            for (edge, full, want_source) in [
                (16, false, rawmakase_model::rendered::MeasureSource::Preview),
                (16, true, rawmakase_model::rendered::MeasureSource::Full),
            ] {
                let rendered = render_for_measure(
                    &p,
                    edge,
                    full,
                    true,
                    crate::color::OutputSpace::Srgb,
                    mode,
                    Cancel::NEVER,
                    |_| {},
                )?;
                let m = rawmakase_model::rendered::measure_rendered(
                    rendered.image.width(),
                    rendered.image.height(),
                    rendered.image.pixels(),
                    rendered.full_size,
                    if rendered.is_full {
                        rawmakase_model::rendered::MeasureSource::Full
                    } else {
                        rawmakase_model::rendered::MeasureSource::Preview
                    },
                    rawmakase_model::rendered::MeasureSpace::Srgb,
                    true,
                    std::slice::from_ref(&corner),
                );
                assert_eq!(m.source, want_source);
                let total = u64::from(m.width) * u64::from(m.height);
                assert!(
                    m.valid_pixels < total && m.valid_pixels > 0,
                    "uncovered corners must be excluded ({mode:?}): valid={} total={total}",
                    m.valid_pixels
                );
                assert_eq!(
                    m.clipping.highlights_percent, 0.,
                    "uncovered corners must not count as clipped white ({mode:?}): {m:?}"
                );
                assert_eq!(
                    m.histogram.as_ref().unwrap().luminance[255],
                    0,
                    "bin 255 must have no white spike from uncovered corners ({mode:?})"
                );
                assert_eq!(m.regions[0].pixels, 0);
                assert_eq!(m.regions[0].mean, None);
            }
        }
        Ok(())
    }

    #[test]
    fn render_for_measure_refuses_replaced_file_when_upgrading_draft() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("photo.dng");
        std::fs::write(&source, b"photo-a-contents")?;
        let identity_a = crate::storage::Identity::read(&source)?;

        let cache = DecodeCache::new(dir.path().join("cache"), u64::MAX, "test");
        let mut p = photo(&source, &dir.path().join("cache"));
        let mut full_img = (*p.image).clone();
        full_img.fast = false;
        let _ = full_img.recovered.set(Arc::new(full_img.clone()));
        // Populate the cache for photo A and then replace source on disk with photo B
        // (also cached under B's identity).
        cache.store(&cache.key_of(&identity_a, Demosaic::default()), &full_img)?;
        std::fs::write(&source, b"photo-b-replacement-contents")?;
        cache.store(&cache.key(&source, Demosaic::default())?, &full_img)?;

        let mut draft = (*p.image).clone();
        draft.fast = true;
        p.image = Arc::new(draft);
        p.file = Some(identity_a);
        p.cache = Some(cache);

        let err = match render_for_measure(
            &p,
            16,
            false,
            true,
            crate::color::OutputSpace::Srgb,
            crate::model::hdr::SdrRenditionMode::HdrOff,
            Cancel::NEVER,
            |_| {},
        ) {
            Ok(_) => panic!("upgrading a draft after source replacement must fail"),
            Err(err) => err,
        };
        assert!(
            err.is::<rawmakase_model::error::Changed>(),
            "replacement must fail as Changed: {err:#}"
        );

        // A same-content file with a different mtime (e.g. remount or touch) still
        // matches `same_photo` and succeeds via the verified on-disk cache key.
        let mut stale_mtime = p.file.clone().unwrap();
        stale_mtime.modified_ns = stale_mtime.modified_ns.saturating_sub(1_000_000_000);
        std::fs::write(&source, b"photo-a-contents")?;
        let touched_id = crate::storage::Identity::read(&source)?;
        p.cache.as_ref().unwrap().store(
            &p.cache
                .as_ref()
                .unwrap()
                .key_of(&touched_id, Demosaic::default()),
            &full_img,
        )?;
        p.file = Some(stale_mtime);
        let touched = render_for_measure(
            &p,
            16,
            false,
            true,
            crate::color::OutputSpace::Srgb,
            crate::model::hdr::SdrRenditionMode::HdrOff,
            Cancel::NEVER,
            |_| {},
        )?;
        assert!(touched.is_full);

        // Missing source propagates the I/O NotFound error rather than Changed.
        std::fs::remove_file(&source)?;
        let missing = match render_for_measure(
            &p,
            16,
            false,
            true,
            crate::color::OutputSpace::Srgb,
            crate::model::hdr::SdrRenditionMode::HdrOff,
            Cancel::NEVER,
            |_| {},
        ) {
            Ok(_) => panic!("upgrading a draft with a missing source must fail"),
            Err(err) => err,
        };
        assert!(
            !missing.is::<rawmakase_model::error::Changed>(),
            "missing file must not be reported as Changed: {missing:#}"
        );
        assert_eq!(
            missing
                .downcast_ref::<std::io::Error>()
                .map(std::io::Error::kind),
            Some(std::io::ErrorKind::NotFound),
            "expected NotFound I/O error: {missing:#}"
        );

        // Offline editable preview path (`upgrade_draft: false`) stays disk-free and
        // succeeds even when the original path is absent.
        let offline = render_for_measure(
            &p,
            16,
            false,
            false,
            crate::color::OutputSpace::Srgb,
            crate::model::hdr::SdrRenditionMode::HdrOff,
            Cancel::NEVER,
            |_| {},
        )?;
        assert!(!offline.is_full);
        Ok(())
    }
}
