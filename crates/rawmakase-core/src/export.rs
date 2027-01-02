//! Writing a developed photo to a file, as the desktop's Export does: JPEG,
//! TIFF, PNG, JPEG XL, an HDR master or a gain map, in the color space and
//! size the settings choose. With the `export` feature.
use crate::{Error, Photo, Recipe, Result, UprightIssue};
use rawmakase_cancel::Cancel;
use rawmakase_decode::ai::denoise::AiService;
use rawmakase_export::export::{Replace, job};
use rawmakase_interop::export_settings::{Format, Include};
use rawmakase_model::color::OutputSpace;
use rawmakase_model::color::hdr_output::HdrOutput;
use rawmakase_model::model::hdr::SdrRenditionMode;
use std::path::PathBuf;

/// How a file is encoded: its color space or HDR encoding, quality, size and
/// metadata, as the desktop's Export dialog chooses them. The format is the
/// file's: [`Photo::export`] writes the one its target's extension names.
/// What else the dialog chooses (the folder, the file's name, a watermark,
/// what happens after) is the app's own.
///
/// [`Default`] is the dialog's first settings: sRGB, quality 92, full size,
/// all of the metadata in the photo's file and the edit.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportSettings {
    /// The color space of the pixels and the embedded profile, for an SDR
    /// export. A format that can't hold it is refused.
    pub color_space: OutputSpace,
    /// An HDR export's encoding, in place of the SDR rendition in
    /// `color_space`: a TIFF, a JPEG XL, or a JPEG with a gain map. The edit
    /// must have HDR on.
    pub hdr: Option<HdrOutput>,
    /// How an HDR edit renders SDR outputs (plain SDR exports and gain-map bases):
    /// [`SdrRenditionMode::HdrOff`] (default) or [`SdrRenditionMode::CameraRaw`].
    pub sdr_rendition: SdrRenditionMode,
    /// A JPEG's quality, and a lossy JPEG XL's, from 1 to 100.
    pub quality: u8,
    /// A JPEG XL is lossy, at `quality`, rather than lossless.
    pub jxl_lossy: bool,
    /// A JPEG's largest size, in K of 1000 bytes with its metadata, at least 1: the
    /// highest quality whose file fits is chosen in place of `quality`, as
    /// Lightroom's Limit File Size To does, and the smallest file is written,
    /// with a notice, when none fits.
    pub size_limit: Option<u32>,
    /// The long edge, in pixels, the photo is reduced to; never enlarged.
    pub long_edge: Option<u32>,
    /// The resolution written in the file, in pixels per inch: 1 to 10000.
    pub ppi: u32,
    /// Which metadata goes in, as Lightroom's Include chooses it. With
    /// [`Include::Custom`], `capture`, `location` and `develop` choose.
    pub include: Include,
    /// The camera, capture settings, lens and dates (EXIF), with
    /// [`Include::Custom`].
    pub capture: bool,
    /// Where the photo was taken, with [`Include::Custom`] and `capture`.
    pub location: bool,
    /// The edit as Camera Raw settings (XMP), with [`Include::Custom`].
    pub develop: bool,
    /// Lightroom's Remove Location Info, for each choice but
    /// [`Include::Custom`].
    pub remove_location: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        let d = rawmakase_interop::export_settings::ExportSettings::default();
        Self {
            color_space: d.color_space,
            hdr: d.hdr,
            sdr_rendition: d.sdr_rendition.unwrap_or_default(),
            quality: d.quality,
            jxl_lossy: d.jxl_lossy,
            size_limit: d.limit_size.then_some(d.size_limit),
            long_edge: d.resize.then(|| d.fit.long_edge_pixels(d.ppi)),
            ppi: d.ppi,
            include: d.include,
            capture: d.capture,
            location: d.location,
            develop: d.develop,
            remove_location: d.remove_location,
        }
    }
}

impl ExportSettings {
    /// Refuses a value the desktop's settings would clamp, as invalid.
    fn check(&self) -> Result<()> {
        let limit = rawmakase_interop::export_settings::SIZE_LIMIT_MAX;
        let refused = if !(1..=100).contains(&self.quality) {
            Some("Quality must be 1–100".to_string())
        } else if self.size_limit.is_some_and(|k| !(1..=limit).contains(&k)) {
            Some(format!("A file size limit must be 1–{limit} K"))
        } else if self.long_edge == Some(0) {
            Some("A long edge must be above 0 pixels; None exports the full size".into())
        } else if !(1..=10_000).contains(&self.ppi) {
            Some("The resolution must be 1–10000 pixels per inch".into())
        } else {
            None
        };
        refused.map_or(Ok(()), |message| {
            Err(Error::of(
                rawmakase_model::error::Invalid::new(message).into(),
            ))
        })
    }

    /// The desktop's settings that export a file in `format` as these do.
    fn desktop(&self, format: Format) -> rawmakase_interop::export_settings::ExportSettings {
        let mut s = rawmakase_interop::export_settings::ExportSettings {
            quality: self.quality,
            jxl_lossy: self.jxl_lossy,
            limit_size: self.size_limit.is_some(),
            resize: self.long_edge.is_some(),
            ppi: self.ppi,
            include: self.include,
            capture: self.capture,
            location: self.location,
            develop: self.develop,
            // The ratings, keywords, title and copyright a catalog holds:
            // the library has none, and with Custom the switch would only
            // write an XMP packet the other switches left out.
            descriptive: false,
            remove_location: self.remove_location,
            ..Default::default()
        };
        if let Some(limit) = self.size_limit {
            s.size_limit = limit;
        }
        if let Some(edge) = self.long_edge {
            s.fit = rawmakase_interop::export_settings::Fit::long_edge(edge);
        }
        s.choose_format(format);
        s.choose_color_space(self.color_space);
        s.choose_hdr(self.hdr);
        s.choose_sdr_rendition(
            (self.sdr_rendition != SdrRenditionMode::HdrOff).then_some(self.sdr_rendition),
        );
        s
    }
}

/// An export to make: the file to write, how it is encoded, and what to do
/// when it is already there. [`ExportRequest::new`] is the default settings,
/// refusing a file that exists; its fields are then changed in place.
///
/// What a request holds grows with the library's features (the `ai-denoise`
/// feature's service), so it is made only by [`ExportRequest::new`], never
/// written out as a literal: an app's request then still compiles when
/// another crate in its build turns a feature on.
///
/// ```
/// # use rawmakase_core::{Existing, ExportRequest};
/// let mut request = ExportRequest::new("photo.jpg");
/// request.existing = Existing::Replace;
/// ```
///
/// ```compile_fail,E0639
/// # use rawmakase_core::{Existing, ExportRequest};
/// let request = ExportRequest {
///     existing: Existing::Replace,
///     ..ExportRequest::new("photo.jpg")
/// };
/// ```
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ExportRequest {
    /// The file to write. Its extension names the format: `jpg` or `jpeg`,
    /// `tif` or `tiff`, `png` or `jxl`.
    pub target: PathBuf,
    /// How the file is encoded.
    pub settings: ExportSettings,
    /// What happens when `target` is already there.
    pub existing: Existing,
    /// The AI Denoise service an edit with AI Denoise on is exported with,
    /// given by [`ExportRequest::set_ai_denoise`]; without one, such an edit
    /// is refused. Not a public field, which would exist only with the
    /// feature.
    #[cfg(feature = "ai-denoise")]
    ai_denoise: Option<crate::AiDenoise>,
    /// The AI Upscale service an edit with AI Upscale on is exported with,
    /// given by [`ExportRequest::set_ai_upscale`]; without one, such an edit
    /// is refused.
    #[cfg(feature = "ai-upscale")]
    ai_upscale: Option<crate::AiUpscale>,
}

impl ExportRequest {
    /// An export to `target` with the default settings, refusing a file that
    /// is there.
    pub fn new(target: impl Into<PathBuf>) -> Self {
        Self {
            target: target.into(),
            settings: ExportSettings::default(),
            existing: Existing::Refuse,
            #[cfg(feature = "ai-denoise")]
            ai_denoise: None,
            #[cfg(feature = "ai-upscale")]
            ai_upscale: None,
        }
    }

    /// The AI Denoise service an edit with AI Denoise on is exported with,
    /// made by [`Context::ai_denoise`](crate::Context::ai_denoise) for the
    /// context the photo was opened in. With the `ai-denoise` feature;
    /// without a service, such an edit is refused.
    #[cfg(feature = "ai-denoise")]
    pub fn set_ai_denoise(&mut self, ai: Option<crate::AiDenoise>) {
        self.ai_denoise = ai;
    }

    /// The AI Upscale service an edit with AI Upscale on is exported with,
    /// made by [`Context::ai_upscale`](crate::Context::ai_upscale) for the
    /// context the photo was opened in. With the `ai-upscale` feature;
    /// without a service, such an edit is refused.
    #[cfg(feature = "ai-upscale")]
    pub fn set_ai_upscale(&mut self, ai: Option<crate::AiUpscale>) {
        self.ai_upscale = ai;
    }
}

/// What an export wrote, from [`Photo::export`].
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Exported {
    /// The image's width in pixels, as written: oriented, cropped and sized.
    pub width: u32,
    /// Its height in pixels.
    pub height: u32,
    /// How bright an HDR export gets, 1 being graphics white: the brightest channel of its
    /// light in the file's gamut, before it is rounded to the file's samples or compressed,
    /// or the headroom a gain map states. `None` for an SDR export.
    pub hdr_peak: Option<f32>,
    /// What the export has to say about the file, in the order it found it:
    /// most exports have nothing to say.
    pub notices: Vec<Notice>,
}

/// What an export does with a file already at its target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Existing {
    /// Refuses the export, as [`ErrorKind::Exists`](crate::ErrorKind::Exists),
    /// before anything is decoded.
    #[default]
    Refuse,
    /// Replaces the file once the new one is written. The photo's own file
    /// and a RAW file are never replaced.
    Replace,
}

/// What an export has to say about a file it wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Notice {
    /// No JPEG quality made the file fit [`ExportSettings::size_limit`]: the
    /// smallest, at the lowest quality, was written. Both sizes in bytes.
    OverSizeLimit {
        /// The limit asked for.
        limit: u64,
        /// The size of the file written.
        written: u64,
    },
    /// The edit's Guided Upright was solved for this photo as it was
    /// exported, and its guides could not be solved as drawn: why, which
    /// prints in Develop's words. What it could correct was corrected.
    GuidedUpright(UprightIssue),
    /// Camera Raw SDR rendition was requested on an HDR edit whose HDR master
    /// could not render, so the export fell back to HDR-off.
    SdrRenditionFallback {
        /// Why the HDR master could not render.
        reason: String,
    },
}

impl std::fmt::Display for Notice {
    /// The desktop's wording, as its Export reports it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Notice::OverSizeLimit { limit, written } => {
                let note = rawmakase_export::export::OverLimit {
                    limit: *limit,
                    written: *written,
                };
                write!(f, "{note}")
            }
            Notice::GuidedUpright(why) => why.fmt(f),
            Notice::SdrRenditionFallback { reason } => f.write_str(&job::sdr_fallback_note(reason)),
        }
    }
}

impl Photo {
    /// Develops the photo with `recipe` at full quality and writes it as
    /// `request` asks, encoded beside its target first and then put in
    /// place, so a failed export leaves the destination as it was. Returns
    /// what was written, with anything the export has to say about the file,
    /// and reports progress from 0 to 1. It renders on the CPU, the
    /// reference, unless the context was asked to export on its GPU
    /// (`ContextBuilder::gpu_exports`, with a `gpu-*` feature).
    ///
    /// The photo's full decode is the one an [`Image`](crate::Image) the app
    /// holds of it, else the context's cache's copy, else decoded here and
    /// not kept. A long operation: `cancel` stops it between stages, and a file
    /// is only written by an export that was not cancelled before its render
    /// finished.
    ///
    /// Errors: [`ErrorKind::Exists`](crate::ErrorKind::Exists) when the
    /// target is there and the request refuses it, before anything is
    /// decoded; the photo's own file and a RAW file are never replaced, and
    /// an extension that names no export format is
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid).
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for a recipe or
    /// settings that do not validate, or a format that can't hold them.
    /// For a recipe with AI Denoise on, before anything is decoded: without
    /// the `ai-denoise` feature,
    /// [`ErrorKind::Unsupported`](crate::ErrorKind::Unsupported); with it,
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) for a request without
    /// a service, with another context's, or from a context given no local
    /// data folder or ONNX Runtime library, `Other` for a service that was
    /// stopped, [`Missing::Model`](crate::Missing::Model) when its model isn't
    /// installed; then AI Denoise's own failures, of their kinds, among them
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) when none of the
    /// runtimes the context was given loads.
    /// [`ErrorKind::Changed`](crate::ErrorKind::Changed) when the photo's file
    /// is no longer the one opened; [`ErrorKind::Cancelled`](crate::ErrorKind::Cancelled).
    pub fn export(
        &self,
        recipe: &Recipe,
        request: &ExportRequest,
        cancel: Cancel<'_>,
        progress: impl Fn(f32),
    ) -> Result<Exported> {
        self.export_with_image(None, recipe, request, cancel, progress)
    }

    /// Like [`Photo::export`], but renders directly from a pre-decoded (e.g.
    /// [`Image::preview`](crate::Image::preview)-reduced) [`Image`](crate::Image)
    /// instead of re-decoding at full sensor resolution.
    ///
    /// Scale-aware develop stages scale to the reduced image's size via its
    /// photo scale rather than upgrading back to a full decode. Still checks
    /// that `image` was decoded from this photo and that the photo's file on
    /// disk has not changed since it was opened.
    ///
    /// Errors: in addition to [`Photo::export`]'s errors,
    /// [`ErrorKind::Invalid`](crate::ErrorKind::Invalid) when `image` is not a
    /// decode of this photo or when [`Image::can_export`](crate::Image::can_export)
    /// is `false` for `recipe` (a reduced image paired with AI Denoise, AI Film
    /// Dust Removal, or Infrared Dust Removal on a scan with an infrared plane).
    pub fn export_image(
        &self,
        image: &crate::Image,
        recipe: &Recipe,
        request: &ExportRequest,
        cancel: Cancel<'_>,
        progress: impl Fn(f32),
    ) -> Result<Exported> {
        self.export_with_image(Some(image), recipe, request, cancel, progress)
    }

    fn export_with_image(
        &self,
        override_image: Option<&crate::Image>,
        recipe: &Recipe,
        request: &ExportRequest,
        cancel: Cancel<'_>,
        progress: impl Fn(f32),
    ) -> Result<Exported> {
        let target = request.target.as_path();
        let invalid =
            |message: String| Error::of(rawmakase_model::error::Invalid::new(message).into());
        // What the file is named decides its format, and what can be refused
        // without a render is refused first.
        let format = Format::from_path(target).ok_or_else(|| {
            invalid(format!(
                "Export extension must be {}",
                Format::extensions_listed()
            ))
        })?;
        request.settings.check()?;
        let settings = request.settings.desktop(format);
        let replace = match request.existing {
            Existing::Replace => Replace::Overwrite,
            Existing::Refuse => Replace::NoClobber,
        };
        rawmakase_export::export::check_destination(target, self.path(), replace)
            .map_err(Error::of)?;
        if let Some(image) = override_image {
            self.decoded_here(image)?;
            if let Some(feature) = image.full_size_only_feature(&recipe.0) {
                return Err(invalid(format!(
                    "{feature} needs a full-size image: export with Photo::export or a full-resolution decode"
                )));
            }
        }
        let ai = ai_service(self.context(), recipe, request)?;
        let ai_upscale = ai_upscale_service(self.context(), recipe, request)?;
        if recipe.0.has_active_filters() {
            return Err(Error::new(
                crate::ErrorKind::Unsupported,
                "Extension filters are not supported by rawmakase-core",
            ));
        }
        job::check(&recipe.0, &settings, target).map_err(Error::of)?;
        let (image, predecoded) = match override_image {
            Some(image) => {
                crate::photo::cancelled(cancel, "Export cancelled")?;
                self.still_the_file_opened()?;
                (image.clone(), true)
            }
            None => (self.decode_in(crate::Decode::Full, true, cancel)?, false),
        };
        let ctx = self.context();
        let mut notices = Vec::new();
        let mut recipe = recipe.0.clone();
        // What the edit has yet to measure, as the desktop's batch export
        // measures it: a recipe measured when its preset was applied has
        // nothing left.
        if let Some(issue) = crate::edit::measure(&mut recipe, image.camera()) {
            notices.push(Notice::GuidedUpright(issue));
        }
        let job = job::Photo {
            image: image.camera().clone(),
            source: self.path().to_path_buf(),
            recipe,
            values: Default::default(),
            watermark: None,
            watermarks: Default::default(),
            demosaic: Default::default(),
            cache: ctx.decoded().cloned(),
            lenses: ctx.lenses().clone(),
            ai,
            ai_upscale,
            file: self.identity().cloned(),
            filters: std::sync::Arc::new(
                rawmakase_engine::develop::filters::ResolvedFilters::none(),
            ),
        };
        let noted = if predecoded {
            job::run_image_with_backend(
                job,
                &settings,
                target,
                replace,
                // An export of the library's leaves nothing behind for a
                // program's cleanup: the app's are its own.
                None,
                ctx.export_backend(),
                cancel,
                progress,
            )
        } else {
            job::run_with_backend(
                job,
                &settings,
                target,
                replace,
                // An export of the library's leaves nothing behind for a
                // program's cleanup: the app's are its own.
                None,
                ctx.export_backend(),
                cancel,
                progress,
            )
        }
        .map_err(Error::of)?;
        // The library draws no watermark, so a JPEG over its size limit is
        // the one thing the writing can note.
        notices.extend(noted.over_limit.map(|n| Notice::OverSizeLimit {
            limit: n.limit,
            written: n.written,
        }));
        notices.extend(
            noted
                .sdr_fallback
                .map(|reason| Notice::SdrRenditionFallback { reason }),
        );
        Ok(Exported {
            width: noted.size.0,
            height: noted.size.1,
            hdr_peak: noted.hdr_peak,
            notices,
        })
    }
}

/// What an export of `recipe` asks for AI Denoise: the request's service
/// when the edit has it on, and a refusal otherwise, which nothing asks.
fn ai_service(ctx: &crate::Context, recipe: &Recipe, request: &ExportRequest) -> Result<AiService> {
    let refusing = AiService::refusing("The edit has AI Denoise off");
    if !recipe.uses_ai_denoise() {
        return Ok(refusing);
    }
    #[cfg(feature = "ai-denoise")]
    {
        let ai = request.ai_denoise.as_ref().ok_or_else(|| {
            Error::of(
                rawmakase_model::error::Invalid::new(
                    "The edit has AI Denoise on: give the export an AI Denoise service",
                )
                .into(),
            )
        })?;
        Ok(AiService(std::sync::Arc::new(ai.ready(ctx)?)))
    }
    #[cfg(not(feature = "ai-denoise"))]
    {
        let _ = (ctx, request, refusing);
        Err(Error::of(
            rawmakase_decode::ai::denoise::Unsupported(
                "This build of the library doesn't run AI Denoise (its `ai-denoise` feature); switch it off in the recipe",
            )
            .into(),
        ))
    }
}

/// What an export of `recipe` asks for AI Upscale: the request's service when
/// the edit has it on, and a refusal otherwise.
fn ai_upscale_service(
    ctx: &crate::Context,
    recipe: &Recipe,
    request: &ExportRequest,
) -> Result<rawmakase_decode::ai::upscale::UpscaleService> {
    use rawmakase_decode::ai::upscale::UpscaleService;
    let refusing = UpscaleService::refusing("The edit has AI Upscale off");
    if !recipe.uses_ai_upscale() {
        return Ok(refusing);
    }
    #[cfg(feature = "ai-upscale")]
    {
        let ai = request.ai_upscale.as_ref().ok_or_else(|| {
            Error::of(
                rawmakase_model::error::Invalid::new(
                    "The edit has AI Upscale on: give the export an AI Upscale service",
                )
                .into(),
            )
        })?;
        Ok(UpscaleService(std::sync::Arc::new(ai.ready(ctx)?)))
    }
    #[cfg(not(feature = "ai-upscale"))]
    {
        let _ = (ctx, request, refusing);
        Err(Error::of(
            rawmakase_decode::ai::upscale::UpscaleUnsupported(
                "This build of the library doesn't run AI Upscale (its `ai-upscale` feature); switch it off in the recipe",
            )
            .into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The library's defaults are the desktop dialog's, and each setting
    /// reaches the desktop's own.
    #[test]
    fn the_settings_are_the_desktops() {
        let mut desktop = rawmakase_interop::export_settings::ExportSettings {
            descriptive: false,
            ..Default::default()
        };
        desktop.choose_format(Format::Png);
        assert_eq!(ExportSettings::default().desktop(Format::Png), desktop);
        for refused in [
            ExportSettings {
                quality: 0,
                ..Default::default()
            },
            ExportSettings {
                quality: 101,
                ..Default::default()
            },
            ExportSettings {
                size_limit: Some(0),
                ..Default::default()
            },
            ExportSettings {
                long_edge: Some(0),
                ..Default::default()
            },
            ExportSettings {
                ppi: 0,
                ..Default::default()
            },
            ExportSettings {
                ppi: 10_001,
                ..Default::default()
            },
        ] {
            let e = refused.check().unwrap_err();
            assert_eq!(e.kind(), crate::ErrorKind::Invalid, "{refused:?}");
        }
        ExportSettings::default().check().unwrap();
        let s = ExportSettings {
            color_space: OutputSpace::AdobeRgb,
            quality: 70,
            size_limit: Some(300),
            long_edge: Some(1600),
            ..Default::default()
        }
        .desktop(Format::Jpeg);
        let options = s.options();
        assert_eq!(s.output_space().unwrap(), OutputSpace::AdobeRgb);
        assert_eq!(options.quality, 70);
        assert_eq!(options.max_edge, 1600);
        assert_eq!(options.max_bytes, Some(300_000));
    }
}
