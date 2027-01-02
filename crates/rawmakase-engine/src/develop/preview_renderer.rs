//! Stateful desktop preview backend. Export remains on the reference CPU path.
use super::{
    gpu,
    pyramid::Pyramid,
    quality::{self, Output, Rendering},
    stage_cache::StageCache,
};
use crate::rendered::Rendered;
use crate::{camera_data::CameraImage, model::recipe::Recipe};
use anyhow::Result;
use rawmakase_cancel::Cancel;
use std::sync::Arc;

#[derive(Default)]
pub struct PreviewRenderer {
    backend: Backend,
    /// Resolution pyramid of the current photo's recovered (or denoised/retouched) image,
    /// for Fit and zoomed-out renders. Keyed weakly (`ImageKey`) so the pyramid never
    /// keeps the full-resolution decode alive once the caller drops it.
    pyramid: Option<Pyramid>,
    /// Stage results reused while only color and tone change.
    cache: StageCache,
    /// The recovered image with spot removal applied, updated tile by tile.
    retouch: super::retouch::RetouchCache,
    /// The AI Denoise source the next renders use ([`Self::set_ai`]).
    ai: Option<super::AiSource>,
    /// Optional crop override for negative measurements ([`Self::set_measure_crop`]).
    measure_crop: Option<super::MeasureCrop>,
    /// The threshold view the next renders show in place of the photo
    /// ([`Self::set_threshold`]).
    threshold: Option<crate::rendered::ClipSide>,
    /// How a threshold view judges an edit with HDR on: its HDR master, as Lightroom's
    /// does while its SDR preview is off, or its SDR rendition when `None`
    /// ([`Self::set_threshold_hdr`]).
    threshold_hdr: Option<super::HdrThreshold>,
    /// The marks an HDR master presented for the window draws ([`Self::set_hdr_marks`]).
    hdr_marks: Option<super::HdrMarks>,
    /// Whether a threshold view's render made the CPU noise-reduced copy `retouch`
    /// holds: a view rendered without a display, or one the GPU can't present, reads
    /// the photo back where a presented render keeps it on the GPU alone, and the copy
    /// goes when the view ends.
    threshold_denoised: bool,
    /// Whether the render under way is the photo's ProPhoto render, which judges it in
    /// Melissa RGB for its histogram and clipping warnings ([`Self::output`]).
    judging: bool,
    /// Whether the render under way only needs the Melissa RGB histogram on the GPU
    /// ([`Self::judge_histogram`]).
    judge_only: bool,
    /// Whether pixels leave unjudged ([`Self::set_judged`]).
    unjudged: bool,
    /// An HDR file's master on the GPU ([`HdrFileScenes`]), apart from the stages and
    /// caches its SDR rendition renders with, so the two don't replace each other's.
    hdr_files: HdrFileScenes,
    /// Captured resolved extension filters for the next render ([`Self::set_filters`]).
    filters: Arc<super::filters::ResolvedFilters>,
    /// Runtime notices produced by extension filters during the most recent render.
    last_filter_notices: Vec<super::filters::FilterNotice>,
    /// How HDR edits render SDR previews ([`Self::set_sdr_rendition`]).
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
    /// Cached 512 px whole-photo tone-map plan for 100% region and drag previews under
    /// [`crate::model::hdr::SdrRenditionMode::CameraRaw`], keyed weakly so it never keeps
    /// a dropped photo alive.
    sdr_plan: Option<CachedSdrPlan>,
}

struct CachedSdrPlan {
    image: std::sync::Weak<CameraImage>,
    ai: Option<std::sync::Weak<CameraImage>>,
    recipe: Recipe,
    filters_key: [u8; 32],
    plan: super::sdr_tonemap::SdrToneMapPlan,
}
/// The pseudo-scenes of an HDR file's light the GPU renders its master from
/// (`quality::hdr_file_scene`), with their own stage and retouch caches. A scene
/// bakes Exposure in as a gain of the light, as the CPU master does, so a new
/// Exposure makes a new one; every other change renders from the one kept. Kept per
/// size: the whole photo reduced for Fit, a smaller copy for a 100% drag's preview,
/// and the full photo for 100%.
#[derive(Default)]
struct HdrFileScenes {
    scenes: Vec<HdrFileScene>,
    cache: StageCache,
    retouch: super::retouch::RetouchCache,
}
struct HdrFileScene {
    /// The file's light, by its allocation, held weakly: another photo's is another.
    light: std::sync::Weak<crate::camera_data::HdrLight>,
    /// Exposure's gain of the light, by its bits.
    gain: u32,
    /// The long edge the light was reduced to (as `develop::preview` reduces it), 0
    /// for the full photo.
    edge: u32,
    scene: Arc<CameraImage>,
}
/// Scenes kept: one per size a view shows.
const HDR_FILE_SCENES: usize = 3;
impl HdrFileScenes {
    /// Lets go of the scenes unless they are of `image`'s light: a full photo's scene
    /// is as large as the photo, and no other photo renders from it.
    fn keep_only(&mut self, image: &CameraImage) {
        let light = image.hdr().map(Arc::as_ptr);
        if (self.scenes.iter()).any(|s| Some(s.light.as_ptr()) != light) {
            *self = Self::default();
        }
    }
    /// The scene of `file`'s light at `gain`, reduced to `edge` (0 for full size),
    /// made when it isn't kept. Scenes of other light are let go first.
    fn scene(&mut self, file: &CameraImage, gain: f32, edge: u32) -> Result<Arc<CameraImage>> {
        let light = file
            .hdr()
            .ok_or_else(|| anyhow::anyhow!("This HDR file's light was not decoded"))?;
        self.keep_only(file);
        if let Some(k) =
            (self.scenes.iter()).position(|s| s.gain == gain.to_bits() && s.edge == edge)
        {
            let kept = self.scenes.remove(k);
            let scene = kept.scene.clone();
            self.scenes.push(kept);
            return Ok(scene);
        }
        // The one at this size at another gain is replaced, so an Exposure drag keeps
        // a scene a size, not one an Exposure.
        self.scenes.retain(|s| s.edge != edge);
        if self.scenes.len() >= HDR_FILE_SCENES {
            self.scenes.remove(0);
        }
        let scene = Arc::new(match edge {
            0 => quality::hdr_file_scene(file, gain)?,
            edge => quality::hdr_file_scene(&super::preview(file, edge), gain)?,
        });
        self.scenes.push(HdrFileScene {
            light: Arc::downgrade(light),
            gain: gain.to_bits(),
            edge,
            scene: scene.clone(),
        });
        Ok(scene)
    }
}
/// The optional GPU and why it is not used.
#[derive(Default)]
pub(crate) struct Backend {
    pub(crate) gpu: Option<gpu::Processor>,
    fallback: Option<String>,
    used_gpu: bool,
    /// Why the photo is not kept on the device, after that path failed (for example
    /// for lack of memory); the rest of the GPU path keeps working.
    pub(crate) resident_fallback: Option<String>,
    /// Why the shared GPU Laplacian pyramid stages (NR and Texture) were turned off
    /// after a non-memory, non-cancelled device error; resident GPU sampling and
    /// develop keep working.
    pub(crate) pyramid_fallback: Option<String>,
    /// Keep a GPU-only noise-reduced photo on the device when a render reads it back:
    /// set while a threshold view shows, whose renders without a display read it back
    /// only for as long as it shows, so the photo's renders after it don't run noise
    /// reduction again.
    pub(crate) keep_denoised: bool,
    /// How a threshold view judges an HDR master, while one does, in place of
    /// presenting it for the window.
    pub(crate) master: Option<MasterView>,
}
/// How the GPU renders an HDR master a threshold view judges.
#[derive(Clone, Copy)]
pub(crate) enum MasterView {
    /// Read back after its limit ([`quality::Rendering::Master`]), for
    /// [`super::threshold::view_hdr`] to judge on the CPU: for a caller with no
    /// display.
    ReadBack,
    /// Judged on the GPU as `view_hdr` judges it and presented as the side's view
    /// ([`gpu::Processor::present_hdr_view`]).
    Presented(crate::rendered::ClipSide, super::HdrThreshold),
}
/// What preview stages keep between renders: the stage cache and the GPU backend, and
/// the display a render may be presented to.
pub(crate) struct Stages<'a> {
    pub(crate) cache: &'a mut StageCache,
    pub(crate) retouch: &'a mut super::retouch::RetouchCache,
    pub(crate) backend: &'a mut Backend,
    pub(crate) display: Option<&'a gpu::Display>,
    /// Present the HDR master, held to this display headroom, in place of the SDR
    /// rendition: only on the GPU (`quality::HdrNotOnGpu` otherwise).
    pub(crate) hdr: Option<f32>,
    /// The marks that HDR master draws ([`PreviewRenderer::set_hdr_marks`]).
    pub(crate) hdr_marks: Option<super::HdrMarks>,
    /// Crop override for negative measurements while displaying the uncropped frame.
    pub(crate) measure_crop: Option<super::MeasureCrop>,
    /// The threshold view the render shows in place of the photo
    /// ([`PreviewRenderer::set_threshold`]), if any.
    pub(crate) threshold: Option<crate::rendered::ClipSide>,
    /// The render judges the photo in Melissa RGB for its histogram and clipping
    /// warnings ([`PreviewRenderer::output`]): in ProPhoto, as a threshold view, but
    /// never presented.
    pub(crate) judging: bool,
    /// Count only the Melissa RGB histogram on the GPU without reading back pixels
    /// ([`PreviewRenderer::judge_histogram`]).
    pub(crate) judge_only: bool,
    /// Whether a presented frame of the whole photo counts its histogram, which a
    /// caller with none to show turns off ([`PreviewRenderer::set_judged`]).
    pub(crate) histogram: bool,
    /// Immutable resolved extension filters captured for this render.
    pub(crate) filters: &'a super::filters::ResolvedFilters,
    /// Runtime notices accumulated by extension filters during this render.
    pub(crate) filter_notices: &'a mut Vec<super::filters::FilterNotice>,
}
impl Stages<'_> {
    /// Whether the render is judged in Melissa RGB: a threshold view's, or the
    /// photo's ProPhoto render for its histogram. It renders in ProPhoto and marks
    /// the pixels outside the photo ([`super::threshold::mark_outside`]).
    pub(crate) fn judged(&self) -> bool {
        self.threshold.is_some() || self.judging
    }
    /// The space the pixels are encoded in: sRGB, or ProPhoto for a render judged
    /// in Melissa RGB ([`Self::judged`]).
    pub(crate) fn space(&self) -> crate::color::OutputSpace {
        if self.judged() {
            crate::color::OutputSpace::ProPhoto
        } else {
            crate::color::OutputSpace::Srgb
        }
    }
}
/// Pixel budget of a reduced 100% drag preview.
const PREVIEW_PIXELS: u64 = 600_000;
/// The whole photo within `max_edge`, as Develop's Fit draws it (from the smallest
/// pyramid level with a pixel per output pixel), on the CPU and keeping nothing
/// between calls: previews of many photos, such as the Library's edited ones. Stops
/// once `cancel` is set. Exports render at full resolution with [`super::render`].
pub fn render_fitted(
    image: &CameraImage,
    recipe: &Recipe,
    max_edge: u32,
    cancel: Cancel<'_>,
) -> Result<Rendered> {
    PreviewRenderer::default().render(image, recipe, max_edge, None, cancel)
}
/// [`render_fitted`] with resolved extension filters, returning both the rendered
/// image and any runtime filter notices.
pub fn render_fitted_with_filters(
    image: &CameraImage,
    recipe: &Recipe,
    max_edge: u32,
    filters: Arc<super::filters::ResolvedFilters>,
    cancel: Cancel<'_>,
) -> Result<(Rendered, Vec<super::filters::FilterNotice>)> {
    let mut renderer = PreviewRenderer::default();
    renderer.set_filters(filters);
    let rendered = renderer.render(image, recipe, max_edge, None, cancel)?;
    let notices = renderer.take_filter_notices();
    Ok((rendered, notices))
}
struct GpuDenoisedHandle {
    recovered: Arc<CameraImage>,
    tag: Arc<super::stage_cache::GpuImageTag>,
    ca_applied: bool,
}

impl PreviewRenderer {
    /// With a device of its own, opened as `options` say. A hardware device is
    /// optional; failure leaves a fully working CPU renderer.
    pub fn with_gpu(options: &gpu::Options) -> Self {
        Self::with_processor(gpu::Processor::new(options))
    }
    /// With `gpu`, or on the CPU alone when it failed.
    pub fn with_processor(gpu: Result<gpu::Processor>) -> Self {
        let backend = match gpu {
            Ok(gpu) => Backend {
                gpu: Some(gpu),
                ..Backend::default()
            },
            Err(error) => Backend {
                fallback: Some(error.to_string()),
                ..Backend::default()
            },
        };
        Self {
            backend,
            ..Self::default()
        }
    }
    /// Lets go of the noise-reduced image the next render replaces (the pyramid built on
    /// it, its upload, and any superseded GPU-only denoised buffer) before the next is
    /// made, so two full-size images of the photo are not alive at once while AI Denoise's
    /// Amount or noise reduction moves.
    fn release_replaced(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        ai: Option<&super::AiSource>,
        cancel: Cancel<'_>,
    ) -> Result<()> {
        use super::recipe::RenderedRecipe;
        if recipe.lens_ca {
            crate::lens::auto_ca::prime(image);
        }
        let recovered = quality::source_recovered(image, recipe, cancel)?;
        let d = recipe.denoise_for(
            &recovered,
            quality::ai_source(image, recipe, ai, cancel)?.as_ref(),
        );
        if let Some(old) = self.retouch.replaced_by(&recovered, d.as_ref()) {
            let old_key = super::stage_cache::ImageKey::cpu(&old);
            if self
                .pyramid
                .as_ref()
                .is_some_and(|p| *p.source() == old_key || self.retouch.holds(p.source()))
            {
                self.pyramid = None;
            }
            self.retouch.forget_denoised();
            if let Some(gpu) = &mut self.backend.gpu {
                gpu.forget_resident(&old_key);
            }
        }
        let replaced_gpu = self.backend.gpu.as_ref().and_then(|gpu| {
            if self.backend.pyramid_fallback.is_some() {
                gpu.denoised_tag()
            } else {
                gpu.replaced_denoised(&recovered, d.as_ref())
            }
        });
        if let Some(old_tag) = replaced_gpu {
            let old_key = super::stage_cache::ImageKey::gpu(&old_tag);
            if self
                .pyramid
                .as_ref()
                .is_some_and(|p| *p.source() == old_key)
            {
                self.pyramid = None;
            }
            drop(old_tag);
            if let Some(gpu) = &mut self.backend.gpu {
                gpu.forget_denoised();
            }
        }
        Ok(())
    }
    /// Ensures Color and/or Luminance noise reduction's result lives in a GPU-only buffer
    /// without materializing a full-resolution CPU copy. Returns `Ok(None)` when noise
    /// reduction is inactive, retouching is present, a CPU copy is already cached, or the
    /// GPU pyramid runner is unavailable or exceeded.
    fn try_gpu_denoised(
        &mut self,
        image: &CameraImage,
        resolved: &quality::Resolved,
        cancel: Cancel<'_>,
    ) -> Result<Option<GpuDenoisedHandle>> {
        use super::recipe::RenderedRecipe;
        if self.backend.pyramid_fallback.is_some()
            || !super::retouch::Retouching::of(&resolved.recipe).is_empty()
        {
            return Ok(None);
        }
        // Prime Auto CA before building `Denoise` so `PreDenoiseCa` sees the measured tables.
        resolved.prepare_image(image)?;
        let recovered = quality::source_recovered(image, &resolved.recipe, cancel)?;
        let ai = quality::ai_source(image, &resolved.recipe, self.ai.as_ref(), cancel)?;
        let Some(d) = resolved.recipe.denoise_for(&recovered, ai.as_ref()) else {
            return Ok(None);
        };
        if d.chroma.is_none() && d.luminance.is_none() {
            return Ok(None);
        }
        let ca_applied = d.applies_ca();
        // These pixels are sampled with `recovered`'s lateral CA, the plain image's, and
        // AI Denoise's source has a measurement of its own (`AiSource::recover`): the CPU
        // copy carries that one.
        if d.ai.is_some() && resolved.recipe.lens_ca && !ca_applied {
            return Ok(None);
        }
        if self.retouch.has_denoised(&recovered, &d)
            || !self
                .backend
                .gpu
                .as_ref()
                .is_some_and(|gpu| gpu.fits_pyramid(&recovered))
        {
            return Ok(None);
        }
        // The source as it was handed over, as the other renders pass it:
        // `release_replaced` heals it itself, to the one `d` holds.
        let handed = self.ai.clone().filter(|a| a.is_denoise());
        self.release_replaced(image, &resolved.recipe, handed.as_ref(), cancel)?;
        let Some(tag) = self.backend.run_pyramid(cancel, |gpu| {
            gpu.ensure_denoised_resident(&recovered, &d, cancel)
        }) else {
            cancel.check("Render superseded")?;
            return Ok(None);
        };
        Ok(Some(GpuDenoisedHandle {
            recovered,
            tag,
            ca_applied,
        }))
    }
    /// Renders a Fit or 100% drag preview level straight from a GPU-only denoised photo
    /// buffer when available, avoiding a full-resolution CPU denoised copy. Returns
    /// `Ok(None)` when the caller should fall back to `self.level(...)` (including when
    /// `k == 0` with `display: None`, such as a whole-photo histogram on a high-DPI display
    /// whose Fit edge exceeds half the photo's long edge, which needs CPU pixels).
    #[allow(clippy::too_many_arguments)]
    fn render_gpu_denoised_level(
        &mut self,
        image: &CameraImage,
        resolved: &quality::Resolved,
        needed: f32,
        frame: quality::LevelFrame,
        cancel: Cancel<'_>,
        display: Option<&gpu::Display>,
        hdr: Option<f32>,
    ) -> Result<Option<Rendering>> {
        let Some(GpuDenoisedHandle {
            recovered,
            tag,
            ca_applied,
        }) = self.try_gpu_denoised(image, resolved, cancel)?
        else {
            return Ok(None);
        };
        let k = Pyramid::level_index(recovered.width, recovered.height, needed);
        let gpu_target = display.is_some() || self.judge_only;
        let out = if k == 0 {
            if gpu_target
                && self.backend.resident_fallback.is_none()
                && quality::resident_gpu_eligible(
                    &resolved.recipe,
                    &recovered,
                    hdr.is_some(),
                    &self.filters,
                )
                && let Some(buf) = self
                    .backend
                    .gpu
                    .as_ref()
                    .and_then(|gpu| gpu.denoised_buffer(&tag))
            {
                let mut stages = self.stages(display);
                stages.hdr = hdr;
                quality::render_resident_gpu_level(
                    &recovered,
                    &tag,
                    ca_applied,
                    buf,
                    &resolved.recipe,
                    frame,
                    cancel,
                    &mut stages,
                )?
            } else {
                None
            }
        } else {
            let key = super::stage_cache::ImageKey::gpu(&tag);
            let same_source = self.pyramid.as_ref().is_some_and(|p| *p.source() == key);
            if !same_source {
                self.pyramid = Some(Pyramid::for_key(key, recovered.width, recovered.height));
            }
            let seed_resident = (display.is_some()
                || (self.judge_only
                    && quality::resident_untextured_supported(
                        &resolved.recipe,
                        &recovered,
                        hdr.is_some(),
                        &self.filters,
                    )))
                && self.backend.resident_fallback.is_none();
            let pyramid = self.pyramid.as_mut().unwrap();
            let backend = &mut self.backend;
            let level = pyramid.level_for_gpu(needed, |steps| {
                let res = backend
                    .run_pyramid(cancel, |gpu| {
                        gpu.denoised_level(&recovered, &tag, steps, seed_resident, cancel)
                    })
                    .flatten();
                if res.is_none() {
                    cancel.check("Render superseded")?;
                }
                Ok::<_, anyhow::Error>(res)
            })?;
            match level {
                Some(level) => {
                    let mut stages = self.stages(display);
                    stages.hdr = hdr;
                    quality::render_level_for(
                        &level,
                        quality::FullPhoto::GpuDenoised {
                            recovered: &recovered,
                            tag: &tag,
                            ca_applied,
                        },
                        &resolved.recipe,
                        frame,
                        cancel,
                        &mut stages,
                    )?
                }
                None => None,
            }
        };
        if out.is_none() {
            cancel.check("Render superseded")?;
        }
        Ok(out)
    }
    /// The AI Denoise source of the photo the next renders show, as the render job
    /// captured it; `None` renders without AI Denoise (no result yet). A source of
    /// another size than the photo is ignored.
    pub fn set_ai(&mut self, ai: Option<super::AiSource>) {
        self.ai = ai;
    }
    /// Sets the resolved extension filters used by subsequent preview renders.
    pub fn set_filters(&mut self, filters: Arc<super::filters::ResolvedFilters>) {
        self.filters = filters;
        self.last_filter_notices.clear();
    }
    /// Sets how HDR edits render SDR previews ([`crate::model::hdr::SdrRenditionMode`]).
    /// Does not affect HDR master renders ([`Self::render_hdr_to`]) or HDR threshold views.
    pub fn set_sdr_rendition(&mut self, mode: crate::model::hdr::SdrRenditionMode) {
        self.sdr_rendition = mode;
    }
    /// Whether this renderer can present both the SDR base frame and the HDR master
    /// for `image` and `recipe` on the GPU (respecting the currently configured
    /// extension filters, SDR rendition sliders, profile support, and HDR master
    /// checks). Callers that would otherwise run an HDR-off GPU pass alongside a
    /// GPU HDR master should check this first so CPU fallbacks render in the
    /// configured [`crate::model::hdr::SdrRenditionMode`].
    pub fn gpu_supports_hdr(&self, image: &CameraImage, recipe: &Recipe) -> bool {
        self.backend.has_gpu() && recipe_supports_gpu_hdr(image, recipe, &self.filters)
    }
    /// Takes any runtime notices emitted by extension filters during the last render.
    pub fn take_filter_notices(&mut self) -> Vec<super::filters::FilterNotice> {
        std::mem::take(&mut self.last_filter_notices)
    }
    /// Lightroom's threshold view of `side` in place of the photo, while a Basic tone
    /// slider is held with Alt; `None` renders the photo. The view renders in ProPhoto
    /// and is judged in Melissa RGB ([`super::threshold`]), presented on the GPU as
    /// the photo is, or judged on the CPU from its pixels. It is always SDR, and its
    /// ProPhoto pixels never leave the renderer.
    pub fn set_threshold(&mut self, side: Option<crate::rendered::ClipSide>) {
        if side.is_none() && std::mem::take(&mut self.threshold_denoised) {
            self.retouch.forget_denoised();
        }
        self.threshold = side;
        self.backend.keep_denoised = side.is_some();
    }
    /// Judges the threshold views of the next renders on the edit's HDR master, as
    /// `hdr` says ([`super::threshold::view_hdr`]), or on its SDR rendition when
    /// `None`. The caller asks for it only where the master renders
    /// ([`super::check_hdr_master`]). Where the port covers the master, the GPU
    /// judges it and presents the view for a caller with a display, and reads it back
    /// for the CPU to judge otherwise ([`MasterView`]); elsewhere the CPU renders it
    /// (`render_hdr_preview`, `render_hdr_region`).
    pub fn set_threshold_hdr(&mut self, hdr: Option<super::HdrThreshold>) {
        self.threshold_hdr = hdr;
    }
    /// Draws `marks`, the clipping warning's and Visualize HDR's, into the HDR master
    /// the next renders present for the window ([`Self::render_hdr_to`]) on the GPU,
    /// as [`crate::rendered::hdr_clipping_mark`] marks each pixel; none when `None`.
    /// Pixels outside the photo are left unmarked.
    pub fn set_hdr_marks(&mut self, marks: Option<super::HdrMarks>) {
        self.hdr_marks = marks;
    }
    /// The HDR master of the view [`Self::render_hdr_to`] presents, read back on the GPU
    /// after its limit, pixels outside the photo NaN.
    #[cfg(test)]
    pub(crate) fn read_master(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        max_edge: u32,
        region: Option<[u32; 4]>,
        cancel: Cancel<'_>,
    ) -> Result<Rendered> {
        let judge = super::HdrThreshold {
            headroom: 1.,
            visualize: false,
        };
        let threshold = self
            .threshold
            .replace(crate::rendered::ClipSide::Highlights);
        let threshold_hdr = self.threshold_hdr.replace(judge);
        let out = self.render_in(image, recipe, max_edge, region, cancel, None, None);
        (self.threshold, self.threshold_hdr) = (threshold, threshold_hdr);
        match out? {
            Rendering::Master(master) => Ok(master),
            _ => anyhow::bail!("No master read back"),
        }
    }
    /// The HDR master's judgment of the threshold view the next renders show.
    fn hdr_threshold(&self) -> Option<super::HdrThreshold> {
        self.threshold.and(self.threshold_hdr)
    }
    /// Whether the pixels [`Self::render_to`] gives come judged in Melissa RGB, and a
    /// frame of the whole photo counts its histogram, as they do unless this turns it
    /// off: judging the photo renders it once more, in ProPhoto, which a caller with
    /// no histogram or clipping warnings doesn't need. Unjudged pixels come with an
    /// empty [`crate::rendered::Judged`]; a frame with clipping warnings still judges
    /// them.
    pub fn set_judged(&mut self, judged: bool) {
        self.unjudged = !judged;
    }
    /// The space the stages render in: ProPhoto for a threshold view of the SDR
    /// rendition and for judging the photo. An HDR master renders in its own.
    fn space(&self) -> crate::color::OutputSpace {
        if (self.threshold.is_some() && self.threshold_hdr.is_none()) || self.judging {
            crate::color::OutputSpace::ProPhoto
        } else {
            crate::color::OutputSpace::Srgb
        }
    }
    /// The recipe a render shows: a ProPhoto render, which judges clipping, takes
    /// the swatches as they adjust the photo, as an export does, since Visualize
    /// Range draws on sRGB values.
    fn shown<'a>(&self, recipe: &'a Recipe) -> std::borrow::Cow<'a, Recipe> {
        use crate::model::point_color::{SwatchView, without_visualization};
        let visualized = recipe
            .point_colors
            .iter()
            .any(|p| p.view != SwatchView::Adjust);
        if self.space() == crate::color::OutputSpace::Srgb || !visualized {
            return std::borrow::Cow::Borrowed(recipe);
        }
        let mut recipe = recipe.clone();
        without_visualization(&mut recipe.point_colors);
        std::borrow::Cow::Owned(recipe)
    }
    /// Notes a threshold view's render that made a CPU noise-reduced copy: `denoised`
    /// is the copy kept before the render ([`super::retouch::RetouchCache::denoised_count`]).
    fn note_denoised(&mut self, denoised: Option<u64>) {
        let now = self.retouch.denoised_count();
        if self.threshold.is_some() && now.is_some() && now != denoised {
            self.threshold_denoised = true;
        }
    }
    /// What pixels show: the photo, or its threshold view of the ProPhoto render.
    fn view(&self, pixels: Rendered) -> Rendered {
        match self.threshold {
            Some(side) => super::threshold::view(pixels, side),
            None => pixels,
        }
    }
    /// What a render shows: the threshold view of an HDR master read back
    /// ([`super::threshold::view_hdr`], with the limit's `peak`), or [`Self::view`] of
    /// its pixels.
    fn view_of(&self, out: Rendering, peak: f32) -> Result<Rendered> {
        match (out, self.threshold, self.hdr_threshold()) {
            (Rendering::Master(master), Some(side), Some(judge)) => {
                Ok(super::threshold::view_hdr(master, side, judge, peak))
            }
            (out, ..) => Ok(self.view(out.into_pixels()?)),
        }
    }
    /// `out` as it leaves the renderer. Pixels come judged in Melissa RGB, as the
    /// threshold view judges them: a view's from the ProPhoto render it shows, so the
    /// histogram counts on while it shows; the photo's from its ProPhoto render, which
    /// `judge` makes. A frame was judged on the GPU.
    ///
    /// The threshold view of an HDR master comes unjudged: the master's histogram is
    /// measured apart (the app's HDR histogram), and the SDR rendition's isn't
    /// rendered under the view.
    fn output(
        &mut self,
        out: Rendering,
        peak: f32,
        judge: impl FnOnce(&mut Self) -> Result<Rendering>,
    ) -> Result<Output> {
        let pixels = match out {
            Rendering::Pixels(pixels) => pixels,
            Rendering::Frame(frame) => return Ok(Output::Frame(frame)),
            Rendering::Hdr(_) => anyhow::bail!("An SDR render gave an HDR master"),
            Rendering::Histogram(_) => anyhow::bail!("An SDR render gave a histogram"),
            master @ Rendering::Master(_) => {
                return Ok(Output::Pixels(
                    self.view_of(master, peak)?,
                    Default::default(),
                ));
            }
        };
        if self.unjudged {
            return Ok(Output::Pixels(self.view(pixels), Default::default()));
        }
        if self.threshold.is_some() {
            let judged = crate::rendered::Judged::of(&pixels.pixels);
            return Ok(Output::Pixels(self.view(pixels), judged));
        }
        // Whether the render used the GPU is the photo's: the judging render, which
        // may finish on the CPU, doesn't take that away.
        let used_gpu = self.backend.used_gpu;
        let prophoto = self.judging(judge);
        self.backend.used_gpu = used_gpu;
        let prophoto = prophoto?.into_pixels()?;
        anyhow::ensure!(
            (prophoto.width, prophoto.height) == (pixels.width, pixels.height),
            "The photo's ProPhoto render has another size"
        );
        let judged = crate::rendered::Judged::of(&prophoto.pixels);
        Ok(Output::Pixels(pixels, judged))
    }
    /// `render`, a render of the photo in ProPhoto that judges it in Melissa RGB,
    /// back in the photo's space afterwards, even after a panic.
    fn judging<T>(&mut self, render: impl FnOnce(&mut Self) -> T) -> T {
        struct Judging<'a> {
            renderer: &'a mut PreviewRenderer,
            saved_notices: Vec<super::filters::FilterNotice>,
        }
        impl Drop for Judging<'_> {
            fn drop(&mut self) {
                self.renderer.judging = false;
                self.renderer.last_filter_notices = std::mem::take(&mut self.saved_notices);
            }
        }
        let saved_notices = std::mem::take(&mut self.last_filter_notices);
        let judging = Judging {
            renderer: self,
            saved_notices,
        };
        judging.renderer.judging = true;
        render(judging.renderer)
    }
    /// The whole photo within `max_edge` judged in Melissa RGB, as [`Self::render_to`]
    /// judges it, without rendering the sRGB photo: for a histogram alone.
    pub fn judge(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        max_edge: u32,
        cancel: Cancel<'_>,
    ) -> Result<crate::rendered::Judged> {
        // A threshold view of an HDR master is judged as its frames are: not at all.
        if self.hdr_threshold().is_some() {
            return Ok(Default::default());
        }
        let saved_used_gpu = self.backend.used_gpu;
        let camera_raw = self.judging(|p| {
            p.try_camera_raw_sdr(
                image,
                recipe,
                CameraRawSdrPart::Whole(max_edge),
                false,
                true,
                cancel,
            )
        });
        if let Some((_, Some(pro))) = camera_raw? {
            self.backend.used_gpu = saved_used_gpu;
            return Ok(crate::rendered::Judged::of(&pro.pixels));
        }
        let render = |p: &mut Self| p.render_in(image, recipe, max_edge, None, cancel, None, None);
        // A threshold view's stages render in ProPhoto already.
        let prophoto = match self.threshold {
            Some(_) => render(self),
            None => self.judging(render),
        };
        Ok(crate::rendered::Judged::of(
            &prophoto?.into_pixels()?.pixels,
        ))
    }
    /// As [`Self::judge`], returning only the Melissa RGB histogram so the GPU can
    /// reduce it on the device and read back 3 KB instead of the whole float frame.
    pub fn judge_histogram(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        max_edge: u32,
        cancel: Cancel<'_>,
    ) -> Result<Box<crate::rendered::Histogram>> {
        if self.hdr_threshold().is_some() {
            return Ok(Box::new(crate::rendered::Histogram::EMPTY));
        }
        let saved_used_gpu = self.backend.used_gpu;
        let camera_raw = self.judging(|p| {
            p.try_camera_raw_sdr(
                image,
                recipe,
                CameraRawSdrPart::Whole(max_edge),
                false,
                true,
                cancel,
            )
        });
        if let Some((_, Some(pro))) = camera_raw? {
            self.backend.used_gpu = saved_used_gpu;
            return Ok(crate::rendered::Judged::of(&pro.pixels).histogram);
        }
        struct JudgeOnly<'a> {
            renderer: &'a mut PreviewRenderer,
            saved_notices: Vec<super::filters::FilterNotice>,
        }
        impl Drop for JudgeOnly<'_> {
            fn drop(&mut self) {
                self.renderer.judge_only = false;
                self.renderer.judging = false;
                self.renderer.last_filter_notices = std::mem::take(&mut self.saved_notices);
            }
        }
        let saved_notices = std::mem::take(&mut self.last_filter_notices);
        let guard = JudgeOnly {
            renderer: self,
            saved_notices,
        };
        guard.renderer.judge_only = true;
        if guard.renderer.threshold.is_none() {
            guard.renderer.judging = true;
        }
        let out = guard
            .renderer
            .render_in(image, recipe, max_edge, None, cancel, None, None)?;
        drop(guard);
        match out {
            Rendering::Histogram(histogram) => Ok(histogram),
            other => Ok(crate::rendered::Judged::of(&other.into_pixels()?.pixels).histogram),
        }
    }
    /// Sets a crop override for negative measurements on the next renders, so an
    /// uncropped view (such as the Crop tool) still measures inside the active crop.
    pub fn set_measure_crop(&mut self, crop: Option<super::MeasureCrop>) {
        self.measure_crop = crop;
    }
    pub fn adapter_name(&self) -> Option<&str> {
        self.backend.gpu.as_ref().map(gpu::Processor::name)
    }
    /// The GPU, while it works.
    pub fn gpu(&self) -> Option<&gpu::Processor> {
        self.backend.gpu.as_ref()
    }
    pub fn fallback_reason(&self) -> Option<&str> {
        self.backend.fallback.as_deref()
    }
    /// Whether the last render used the GPU for any stage.
    pub fn used_gpu(&self) -> bool {
        self.backend.used_gpu
    }
    /// The backend, for the GPU tests in [`super::gpu`], which drive it directly.
    #[cfg(test)]
    pub(super) fn backend(&mut self) -> &mut Backend {
        &mut self.backend
    }
    /// The ProPhoto pixels a threshold view's render judges, before the view: the
    /// whole photo within `max_edge`, a 100% `region`, or that region's drag preview.
    /// For the GPU tests, which tell a channel at the cutoff from one past it.
    #[cfg(test)]
    pub(super) fn threshold_render(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        max_edge: u32,
        region: Option<[u32; 4]>,
        preview: bool,
        cancel: Cancel<'_>,
    ) -> Result<Rendered> {
        anyhow::ensure!(self.threshold.is_some(), "Not a threshold view");
        match (preview, region) {
            (true, Some(region)) => {
                self.region_preview_in(image, recipe, region, cancel, None, None)
            }
            _ => self.render_in(image, recipe, max_edge, region, cancel, None, None),
        }?
        .into_pixels()
    }
    /// Whether a full-resolution CPU noise-reduced image is cached in `retouch`.
    #[cfg(test)]
    pub(super) fn has_cpu_denoised(&self) -> bool {
        self.retouch.has_any_denoised()
    }
    /// The GPU-only noise-reduced photo kept on the device, if any.
    #[cfg(test)]
    pub(super) fn gpu_denoised(&self) -> Option<std::sync::Arc<super::stage_cache::GpuImageTag>> {
        self.backend.gpu.as_ref()?.denoised_tag()
    }
    pub fn render(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        max_edge: u32,
        region: Option<[u32; 4]>,
        cancel: Cancel<'_>,
    ) -> Result<Rendered> {
        if self.hdr_threshold().is_none() {
            let need_pro = self.threshold.is_some();
            let part = match region {
                None => CameraRawSdrPart::Whole(max_edge),
                Some(r) => CameraRawSdrPart::Region(r),
            };
            if let Some((srgb, pro)) =
                self.try_camera_raw_sdr(image, recipe, part, !need_pro, need_pro, cancel)?
            {
                let pixels = if need_pro {
                    pro.expect("prophoto requested")
                } else {
                    srgb.expect("srgb requested")
                };
                return Ok(self.view(pixels));
            }
        }
        let out = self.render_in(image, recipe, max_edge, region, cancel, None, None)?;
        self.view_of(out, recipe.hdr.peak())
    }
    /// Drops cached per-region geometry samples while keeping photo-wide
    /// preparations (retouched source, measurements, texture). Used by strip
    /// loops where each strip has unique coordinates and is never reused.
    pub(crate) fn clear_region_samples(&mut self) {
        self.cache.samples.clear();
        self.cache.masks.clear();
    }
    /// As [`Self::render`], presented into a texture for `display` when the GPU renders
    /// the recipe, and otherwise as pixels.
    pub fn render_to(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        max_edge: u32,
        region: Option<[u32; 4]>,
        cancel: Cancel<'_>,
        display: Option<&gpu::Display>,
    ) -> Result<Output> {
        if self.hdr_threshold().is_none() {
            let need_pro = self.threshold.is_some() || !self.unjudged;
            let need_srgb = self.threshold.is_none();
            let part = match region {
                None => CameraRawSdrPart::Whole(max_edge),
                Some(r) => CameraRawSdrPart::Region(r),
            };
            if let Some((srgb, pro)) =
                self.try_camera_raw_sdr(image, recipe, part, need_srgb, need_pro, cancel)?
            {
                return Ok(self.camera_raw_sdr_output(srgb, pro));
            }
            if need_srgb
                && need_pro
                && has_visualize_range(recipe)
                && let Some((_, Some(pro))) = self
                    .judging(|p| p.try_camera_raw_sdr(image, recipe, part, false, true, cancel))?
            {
                let srgb = self
                    .render_in(image, recipe, max_edge, region, cancel, None, None)?
                    .into_pixels()?;
                let pro = match_dimensions(pro, srgb.width, srgb.height);
                return Ok(Output::Pixels(
                    srgb,
                    crate::rendered::Judged::of(&pro.pixels),
                ));
            }
        }
        let out = self.render_in(image, recipe, max_edge, region, cancel, display, None)?;
        self.output(out, recipe.hdr.peak(), |p| {
            p.render_in(image, recipe, max_edge, region, cancel, None, None)
        })
    }

    /// Packages sRGB and optional ProPhoto renders from [`Self::try_camera_raw_sdr`] into
    /// an [`Output`] matching [`Self::output`]'s judging and threshold-view rules.
    fn camera_raw_sdr_output(&self, srgb: Option<Rendered>, prophoto: Option<Rendered>) -> Output {
        if self.threshold.is_some() {
            let pro = prophoto.expect("threshold requires ProPhoto");
            let judged = if self.unjudged {
                Default::default()
            } else {
                crate::rendered::Judged::of(&pro.pixels)
            };
            return Output::Pixels(self.view(pro), judged);
        }
        let srgb = srgb.expect("sRGB requested");
        let judged = prophoto
            .map(|p| crate::rendered::Judged::of(&p.pixels))
            .unwrap_or_default();
        Output::Pixels(srgb, judged)
    }

    /// Renders `image` with `recipe` via Camera Raw–style HDR-to-SDR tone mapping when
    /// [`Self::sdr_rendition`] is [`crate::model::hdr::SdrRenditionMode::CameraRaw`],
    /// `recipe` has HDR active, and [`quality::check_hdr_master`] accepts it. Returns
    /// `Ok(None)` when HDR-off should render instead (HDR off, `HdrOff` mode, or refused
    /// HDR master, falling back cleanly).
    #[allow(clippy::too_many_arguments)]
    fn try_camera_raw_sdr(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        part: CameraRawSdrPart,
        need_srgb: bool,
        need_prophoto: bool,
        cancel: Cancel<'_>,
    ) -> Result<Option<(Option<Rendered>, Option<Rendered>)>> {
        if self.sdr_rendition != crate::model::hdr::SdrRenditionMode::CameraRaw {
            return Ok(None);
        }
        let rendered = recipe.as_rendered();
        if !rendered.hdr.is_active() {
            return Ok(None);
        }
        // Visualize Range draws its own sRGB range visualization; keep sRGB renders on
        // the normal SDR path, while ProPhoto-only requests (`judge`, `judge_histogram`,
        // SDR threshold views) strip visualization as `Self::shown` does so histograms
        // and clipping warnings stay in Camera Raw SDR mode.
        let visualized = rendered
            .point_colors
            .iter()
            .any(|p| p.view != crate::model::point_color::SwatchView::Adjust);
        if need_srgb && visualized {
            return Ok(None);
        }
        let stripped = (!need_srgb && visualized).then(|| {
            let mut r = rendered.as_ref().clone();
            crate::model::point_color::without_visualization(&mut r.point_colors);
            r
        });
        let recipe = stripped.as_ref().unwrap_or(rendered.as_ref());
        let checked = recipe.checked()?;
        if quality::check_hdr_master(image, &checked).is_err() {
            return Ok(None);
        }
        if !self.judging {
            self.backend.used_gpu = false;
            self.last_filter_notices.clear();
        }
        let (srgb, pro, notices) = match part {
            CameraRawSdrPart::Whole(max_edge) => quality::render_camera_raw_sdr_whole_pair(
                image,
                &checked,
                self.ai.as_ref(),
                max_edge,
                need_srgb,
                need_prophoto,
                &self.filters,
                cancel,
            )?,
            CameraRawSdrPart::Region(region) => {
                let plan = self.camera_raw_sdr_plan(image, &checked, cancel)?;
                quality::render_camera_raw_sdr_region_pair(
                    image,
                    &checked,
                    self.ai.as_ref(),
                    region,
                    &plan,
                    need_srgb,
                    need_prophoto,
                    &self.filters,
                    cancel,
                )?
            }
            CameraRawSdrPart::RegionPreview(region) => {
                let plan = self.camera_raw_sdr_plan(image, &checked, cancel)?;
                quality::render_camera_raw_sdr_region_preview_pair(
                    image,
                    &checked,
                    self.ai.as_ref(),
                    region,
                    PREVIEW_PIXELS,
                    &plan,
                    need_srgb,
                    need_prophoto,
                    &self.filters,
                    cancel,
                )?
            }
        };
        if !self.judging {
            self.last_filter_notices.extend(notices);
        }
        self.forget_gone();
        Ok(Some((srgb, pro)))
    }

    /// Returns a cached (or newly built) 512 px whole-photo
    /// [`super::sdr_tonemap::SdrToneMapPlan`] for `image`
    /// and `recipe`, so panning at 100% reuses the whole-photo quantiles and Laplacian base.
    fn camera_raw_sdr_plan(
        &mut self,
        image: &CameraImage,
        recipe: &crate::model::valid::ValidRecipe,
        cancel: Cancel<'_>,
    ) -> Result<super::sdr_tonemap::SdrToneMapPlan> {
        let key_image = quality::recovered(image, cancel)?;
        let img_ptr = Arc::as_ptr(&key_image);
        let ai_ptr = self.ai.as_ref().map(|a| Arc::as_ptr(a.image()));
        let filters_key = self.filters.cache_key();
        if let Some(cached) = &self.sdr_plan {
            let same_image =
                cached.image.strong_count() > 0 && std::ptr::eq(cached.image.as_ptr(), img_ptr);
            let same_ai = match (&cached.ai, ai_ptr) {
                (Some(w), Some(p)) => w.strong_count() > 0 && std::ptr::eq(w.as_ptr(), p),
                (None, None) => true,
                _ => false,
            };
            if same_image
                && same_ai
                && cached.recipe == **recipe
                && cached.filters_key == filters_key
            {
                return Ok(cached.plan.clone());
            }
        }
        let plan = quality::build_camera_raw_sdr_plan(
            image,
            recipe,
            self.ai.as_ref(),
            &self.filters,
            cancel,
        )?;
        self.sdr_plan = Some(CachedSdrPlan {
            image: Arc::downgrade(&key_image),
            ai: self.ai.as_ref().map(|a| Arc::downgrade(a.image())),
            recipe: (**recipe).clone(),
            filters_key,
            plan: plan.clone(),
        });
        Ok(plan)
    }
    /// The HDR master of an edit with HDR on, as [`Self::render_to`] views it (the
    /// whole photo within `max_edge`, or a 100% `region`), presented for `display`
    /// as extended sRGB held to the display's `headroom`
    /// (`color::hdr_output::extended_srgb`). It shares the SDR rendition's samples,
    /// pyramid and caches, AI Denoise's source included. `None` when the GPU port
    /// doesn't render this master (`pixel_params::supported_hdr`), or the GPU fails
    /// or is off: [`super::render_hdr`] on the CPU is the reference and the fallback.
    #[allow(clippy::too_many_arguments)]
    pub fn render_hdr_to(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        max_edge: u32,
        region: Option<[u32; 4]>,
        headroom: f32,
        cancel: Cancel<'_>,
        display: &gpu::Display,
    ) -> Result<Option<gpu::HdrFrame>> {
        hdr_frame(self.render_in(
            image,
            recipe,
            max_edge,
            region,
            cancel,
            Some(display),
            Some(headroom),
        ))
    }
    /// Lets go of what the caches and the device keep of images that are gone, after
    /// each render: by then the photo rendered has replaced the one before it in the
    /// pyramid and the noise reduction, so what was made from the earlier photo can
    /// be told and goes ([`StageCache::forget_gone`]), with what the device still
    /// holds of it, whether or not this render uploaded anything.
    fn forget_gone(&mut self) {
        self.retouch.forget_gone();
        self.forget_gone_pyramid();
        self.cache.forget_gone();
        if self
            .sdr_plan
            .as_ref()
            .is_some_and(|p| p.image.strong_count() == 0)
        {
            self.sdr_plan = None;
        }
        if let Some(gpu) = &mut self.backend.gpu {
            // An image the device held may be one a cache entry just let go of, and
            // the image an entry is keyed by one only the device still held (including a
            // GPU-only denoised photo whose pyramid and stage entries carry its tag).
            gpu.forget_gone();
            self.forget_gone_pyramid();
            self.cache.forget_gone();
        }
    }
    /// Drops `self.pyramid` once its source is gone, except when `RetouchCache::changed_from`
    /// can still patch it incrementally on the next Fit or histogram render.
    fn forget_gone_pyramid(&mut self) {
        if self
            .pyramid
            .as_ref()
            .is_some_and(|p| p.source_gone() && self.retouch.changed_from(p.source()).is_none())
        {
            self.pyramid = None;
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn render_in(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        max_edge: u32,
        region: Option<[u32; 4]>,
        cancel: Cancel<'_>,
        display: Option<&gpu::Display>,
        hdr: Option<f32>,
    ) -> Result<Rendering> {
        if !self.judging {
            self.last_filter_notices.clear();
        }
        let master = self.master_view(display);
        let (display, hdr) = self.unpresented(display, hdr)?;
        let recipe = self.shown(recipe);
        let ai_clone = self.ai.clone();
        let (image, _) = super::effective_base(image, &recipe, ai_clone.as_ref());
        let denoised = self.retouch.denoised_count();
        self.backend.master = master;
        let out = self.render_view(image, &recipe, max_edge, region, cancel, display, hdr);
        let out = self.or_cpu_master(out, image, &recipe, region.ok_or(max_edge), cancel);
        self.backend.master = None;
        self.forget_gone();
        self.note_denoised(denoised);
        out
    }
    /// `out`, or for a threshold view of an HDR master the GPU port doesn't render,
    /// the CPU's master of the 100% region, or of the whole photo within the edge
    /// (at full size for 0), its corners marked ([`quality::threshold_master`]). A
    /// render superseded by then starts none.
    fn or_cpu_master(
        &mut self,
        out: Result<Rendering>,
        image: &CameraImage,
        recipe: &Recipe,
        part: std::result::Result<[u32; 4], u32>,
        cancel: Cancel<'_>,
    ) -> Result<Rendering> {
        match out {
            Err(e) if e.is::<quality::HdrNotOnGpu>() && self.hdr_threshold().is_some() => {
                cancel.check("Render superseded")?;
                let recipe = recipe.checked()?;
                let ai = self.ai.as_ref().filter(|a| a.is_denoise());
                let (master, notices) = quality::threshold_master_with_filters(
                    image,
                    &recipe,
                    ai,
                    part,
                    &self.filters,
                    cancel,
                )?;
                self.last_filter_notices.extend(notices);
                Ok(Rendering::Master(Rendered {
                    width: master.width,
                    height: master.height,
                    pixels: master.pixels,
                }))
            }
            out => out,
        }
    }
    /// How the GPU renders the HDR master a threshold view judges, if one does:
    /// presented as the view for a caller with a `display`, read back otherwise.
    fn master_view(&self, display: Option<&gpu::Display>) -> Option<MasterView> {
        let (side, judge) = (self.threshold?, self.hdr_threshold()?);
        Some(match display {
            Some(_) => MasterView::Presented(side, judge),
            None => MasterView::ReadBack,
        })
    }
    /// The display and HDR headroom a render may use: for a threshold view of an HDR
    /// master read back rather than presented, one that is never drawn to
    /// ([`gpu::READ_BACK`]), so the GPU renders it without a caller's display. An HDR
    /// master presented for the window has no threshold view.
    fn unpresented<'a>(
        &self,
        display: Option<&'a gpu::Display>,
        hdr: Option<f32>,
    ) -> Result<(Option<&'a gpu::Display>, Option<f32>)> {
        match (self.threshold, self.hdr_threshold()) {
            (Some(_), _) if hdr.is_some() => Err(quality::HdrNotOnGpu.into()),
            // `master_hdr` and `present_hdr_view` ignore `hdr` (the view uses
            // `judge.headroom`), so `Some(1.)` merely selects the HDR master stage path.
            (Some(_), Some(_)) => Ok((Some(display.unwrap_or(&gpu::READ_BACK)), Some(1.))),
            _ => Ok((display, hdr)),
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn render_view(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        max_edge: u32,
        region: Option<[u32; 4]>,
        cancel: Cancel<'_>,
        display: Option<&gpu::Display>,
        hdr: Option<f32>,
    ) -> Result<Rendering> {
        let shown = recipe.as_rendered();
        let recipe = shown.as_ref();
        self.backend.used_gpu = false;
        cancel.check("Render superseded")?;
        let recipe = &recipe.checked()?;
        if hdr.is_some() && !self.backend.has_gpu() {
            return Err(quality::HdrNotOnGpu.into());
        }
        self.hdr_files.keep_only(image);
        if let Some(headroom) = hdr
            && image.metadata.hdr_source.is_some()
        {
            let part = match region {
                Some(region) => HdrFilePart::Region(region),
                None => HdrFilePart::Whole(max_edge),
            };
            return self.render_hdr_file(image, recipe, part, headroom, cancel, display);
        }
        let resolved = match hdr {
            Some(_) => quality::resolve_hdr(image, recipe),
            None => quality::resolve(image, recipe),
        };
        if hdr.is_some() && !gpu_renders_hdr(image, recipe, &resolved.recipe, &self.filters) {
            return Err(quality::HdrNotOnGpu.into());
        }
        if region.is_none()
            && max_edge > 0
            && let Some(out) = self.render_fit(image, &resolved, max_edge, cancel, display, hdr)?
        {
            return Ok(out);
        }
        let unresized = region.is_some()
            || quality::output_size(resolved.geometry.width, resolved.geometry.height, max_edge)
                == (resolved.geometry.width, resolved.geometry.height);
        if unresized
            && (display.is_some() || self.judge_only)
            && self.backend.resident_fallback.is_none()
            && quality::resident_gpu_eligible(&resolved.recipe, image, hdr.is_some(), &self.filters)
            && let Some(GpuDenoisedHandle {
                recovered,
                tag,
                ca_applied,
            }) = self.try_gpu_denoised(image, &resolved, cancel)?
            && let Some(buf) = self
                .backend
                .gpu
                .as_ref()
                .and_then(|gpu| gpu.denoised_buffer(&tag))
        {
            let mut stages = self.stages(display);
            stages.hdr = hdr;
            if let Some(out) = quality::render_resident_gpu_preview(
                &recovered,
                &tag,
                ca_applied,
                buf,
                &resolved,
                max_edge,
                region,
                cancel,
                &mut stages,
            )? {
                return Ok(out);
            }
            cancel.check("Render superseded")?;
        }
        let ai = self.ai.clone().filter(|a| a.is_denoise());
        self.release_replaced(image, &resolved.recipe, ai.as_ref(), cancel)?;
        let filters = self.filters.clone();
        let mut notices = Vec::new();
        let out = {
            let mut stages = self.stages(display);
            stages.hdr = hdr;
            quality::render_preview(
                image,
                &resolved,
                ai.as_ref(),
                max_edge,
                region,
                stages.space(),
                &filters,
                &mut notices,
                cancel,
                Some(&mut stages),
            )
        };
        self.last_filter_notices.extend(notices);
        out
    }
    fn stages<'a>(&'a mut self, display: Option<&'a gpu::Display>) -> Stages<'a> {
        Stages {
            cache: &mut self.cache,
            retouch: &mut self.retouch,
            backend: &mut self.backend,
            display,
            hdr: None,
            hdr_marks: self.hdr_marks,
            measure_crop: self.measure_crop,
            // An HDR master's threshold view renders the master, judged after.
            threshold: self.threshold.filter(|_| self.threshold_hdr.is_none()),
            judging: self.judging,
            judge_only: self.judge_only,
            histogram: !self.unjudged,
            filters: &self.filters,
            filter_notices: &mut self.last_filter_notices,
        }
    }
    /// Fit and zoomed-out views from the smallest pyramid level with at least one
    /// pixel per output pixel. `None` when the output is the full resolution.
    fn render_fit(
        &mut self,
        image: &CameraImage,
        resolved: &quality::Resolved,
        max_edge: u32,
        cancel: Cancel<'_>,
        display: Option<&gpu::Display>,
        hdr: Option<f32>,
    ) -> Result<Option<Rendering>> {
        let full = resolved.geometry;
        let long = full.width.max(full.height);
        if long <= max_edge {
            return Ok(None);
        }
        let size = quality::output_size(full.width, full.height, max_edge);
        let needed = size.0.max(size.1) as f32 * image.width.max(image.height) as f32 / long as f32;
        let frame = quality::LevelFrame::Whole {
            size,
            region: [0, 0, size.0, size.1],
        };
        if let Some(out) =
            self.render_gpu_denoised_level(image, resolved, needed, frame, cancel, display, hdr)?
        {
            return Ok(Some(out));
        }
        let k = Pyramid::level_index(image.width, image.height, needed);
        let keep_resident = quality::keep_resident_on_readback(
            &resolved.recipe,
            image,
            hdr.is_some(),
            display.is_some() || self.judge_only,
            k == 0,
            &self.filters,
        );
        let (level, source) = self.level(image, resolved, needed, keep_resident, cancel)?;
        let mut stages = self.stages(display);
        stages.hdr = hdr;
        let recipe = &resolved.recipe;
        quality::render_level(&level, &source, recipe, frame, cancel, &mut stages).map(Some)
    }
    /// A 100% `region` at half resolution or less, from the pyramid: immediate
    /// feedback while dragging, before the full-resolution region. The viewport
    /// stretches it over the region.
    pub fn render_region_preview(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        region: [u32; 4],
        cancel: Cancel<'_>,
    ) -> Result<Rendered> {
        if self.hdr_threshold().is_none() {
            let need_pro = self.threshold.is_some();
            if let Some((srgb, pro)) = self.try_camera_raw_sdr(
                image,
                recipe,
                CameraRawSdrPart::RegionPreview(region),
                !need_pro,
                need_pro,
                cancel,
            )? {
                let pixels = if need_pro {
                    pro.expect("prophoto requested")
                } else {
                    srgb.expect("srgb requested")
                };
                return Ok(self.view(pixels));
            }
        }
        let out = self.region_preview_in(image, recipe, region, cancel, None, None)?;
        self.view_of(out, recipe.hdr.peak())
    }
    /// As [`Self::render_region_preview`], presented for `display` when possible.
    pub fn render_region_preview_to(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        region: [u32; 4],
        cancel: Cancel<'_>,
        display: Option<&gpu::Display>,
    ) -> Result<Output> {
        if self.hdr_threshold().is_none() {
            let need_pro = self.threshold.is_some() || !self.unjudged;
            let need_srgb = self.threshold.is_none();
            if let Some((srgb, pro)) = self.try_camera_raw_sdr(
                image,
                recipe,
                CameraRawSdrPart::RegionPreview(region),
                need_srgb,
                need_pro,
                cancel,
            )? {
                return Ok(self.camera_raw_sdr_output(srgb, pro));
            }
            if need_srgb
                && need_pro
                && has_visualize_range(recipe)
                && let Some((_, Some(pro))) = self.judging(|p| {
                    p.try_camera_raw_sdr(
                        image,
                        recipe,
                        CameraRawSdrPart::RegionPreview(region),
                        false,
                        true,
                        cancel,
                    )
                })?
            {
                let srgb = self
                    .region_preview_in(image, recipe, region, cancel, None, None)?
                    .into_pixels()?;
                let pro = match_dimensions(pro, srgb.width, srgb.height);
                return Ok(Output::Pixels(
                    srgb,
                    crate::rendered::Judged::of(&pro.pixels),
                ));
            }
        }
        let out = self.region_preview_in(image, recipe, region, cancel, display, None)?;
        self.output(out, recipe.hdr.peak(), |p| {
            p.region_preview_in(image, recipe, region, cancel, None, None)
        })
    }
    /// As [`Self::render_region_preview_to`] for an HDR master, as
    /// [`Self::render_hdr_to`] presents it.
    pub fn render_hdr_region_preview_to(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        region: [u32; 4],
        headroom: f32,
        cancel: Cancel<'_>,
        display: &gpu::Display,
    ) -> Result<Option<gpu::HdrFrame>> {
        hdr_frame(self.region_preview_in(
            image,
            recipe,
            region,
            cancel,
            Some(display),
            Some(headroom),
        ))
    }
    fn region_preview_in(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        region: [u32; 4],
        cancel: Cancel<'_>,
        display: Option<&gpu::Display>,
        hdr: Option<f32>,
    ) -> Result<Rendering> {
        if !self.judging {
            self.last_filter_notices.clear();
        }
        let master = self.master_view(display);
        let (display, hdr) = self.unpresented(display, hdr)?;
        let recipe = self.shown(recipe);
        let ai_clone = self.ai.clone();
        let (image, _) = super::effective_base(image, &recipe, ai_clone.as_ref());
        let denoised = self.retouch.denoised_count();
        self.backend.master = master;
        let out = self.region_preview_view(image, &recipe, region, cancel, display, hdr);
        // The CPU master has no reduced preview; the region's, at full size, stands in.
        let out = self.or_cpu_master(out, image, &recipe, Ok(region), cancel);
        self.backend.master = None;
        self.forget_gone();
        self.note_denoised(denoised);
        out
    }
    fn region_preview_view(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        region: [u32; 4],
        cancel: Cancel<'_>,
        display: Option<&gpu::Display>,
        hdr: Option<f32>,
    ) -> Result<Rendering> {
        let shown = recipe.as_rendered();
        let recipe = shown.as_ref();
        self.backend.used_gpu = false;
        let recipe = &recipe.checked()?;
        if hdr.is_some() && !self.backend.has_gpu() {
            return Err(quality::HdrNotOnGpu.into());
        }
        self.hdr_files.keep_only(image);
        if let Some(headroom) = hdr
            && image.metadata.hdr_source.is_some()
        {
            let part = HdrFilePart::Preview(region);
            return self.render_hdr_file(image, recipe, part, headroom, cancel, display);
        }
        let resolved = match hdr {
            Some(_) => quality::resolve_hdr(image, recipe),
            None => quality::resolve(image, recipe),
        };
        if hdr.is_some() && !gpu_renders_hdr(image, recipe, &resolved.recipe, &self.filters) {
            return Err(quality::HdrNotOnGpu.into());
        }
        let full = resolved.geometry;
        let [x, y, w, h] = region;
        anyhow::ensure!(
            w > 0
                && h > 0
                && x.checked_add(w).is_some_and(|r| r <= full.width)
                && y.checked_add(h).is_some_and(|b| b <= full.height),
            "Invalid viewport region"
        );
        // Halve until the preview has at most PREVIEW_PIXELS.
        let mut k = 1;
        while (w as u64 * h as u64) >> (2 * k) > PREVIEW_PIXELS && k < 4 {
            k += 1;
        }
        let div = |v: u32| v.div_ceil(1 << k).max(1);
        let output = (div(w), div(h));
        let needed = image.width.max(image.height).div_ceil(1 << k) as f32;
        let frame = quality::LevelFrame::Subrect {
            full: (full.width, full.height),
            region,
            output,
        };
        if let Some(out) =
            self.render_gpu_denoised_level(image, &resolved, needed, frame, cancel, display, hdr)?
        {
            return Ok(out);
        }
        let level_k = Pyramid::level_index(image.width, image.height, needed);
        let keep_resident = quality::keep_resident_on_readback(
            &resolved.recipe,
            image,
            hdr.is_some(),
            display.is_some(),
            level_k == 0,
            &self.filters,
        );
        let (level, source) = self.level(image, &resolved, needed, keep_resident, cancel)?;
        let mut stages = self.stages(display);
        stages.hdr = hdr;
        let recipe = &resolved.recipe;
        quality::render_level(&level, &source, recipe, frame, cancel, &mut stages)
    }
    /// An HDR file's master on the GPU, as `render_hdr` renders it on the CPU: from
    /// the pseudo-scene of its light, through the same stages as a raw's
    /// (`quality::hdr_file_recipe`). A whole photo within an edge renders from the
    /// light reduced to twice that edge, as `render_hdr_preview` does; a 100% region,
    /// or the whole photo at full size, from the full light; a 100% drag's preview
    /// from the light at that preview's scale. `HdrNotOnGpu` where the port doesn't
    /// render the master.
    fn render_hdr_file(
        &mut self,
        image: &CameraImage,
        recipe: &crate::model::valid::ValidRecipe<'_>,
        part: HdrFilePart,
        headroom: f32,
        cancel: Cancel<'_>,
        display: Option<&gpu::Display>,
    ) -> Result<Rendering> {
        let mut resolved = recipe.resolved_hdr(&image.metadata);
        let gain = quality::hdr_file_recipe(resolved.to_mut(), &image.metadata);
        if crate::model::hdr::check_for(recipe, &image.metadata).is_err()
            || !super::pipeline::pixel_params::supported_hdr(
                &resolved,
                &image.metadata,
                &self.filters,
            )
            || self.filters.any_gpu_disabled()
        {
            return Err(quality::HdrNotOnGpu.into());
        }
        let full = super::Geometry::new(image, &resolved, 0);
        let long = full.width.max(full.height);
        let image_long = image.width.max(image.height);
        // The light's long edge to reduce to (0 for full size) and the output framing.
        let (edge, frame) = match part {
            HdrFilePart::Whole(max_edge) if max_edge > 0 && long > max_edge => {
                let size = quality::output_size(full.width, full.height, max_edge);
                (
                    max_edge.saturating_mul(2),
                    quality::LevelFrame::Whole {
                        size,
                        region: [0, 0, size.0, size.1],
                    },
                )
            }
            HdrFilePart::Whole(_) => {
                let size = (full.width, full.height);
                (
                    0,
                    quality::LevelFrame::Whole {
                        size,
                        region: [0, 0, size.0, size.1],
                    },
                )
            }
            HdrFilePart::Region(region) => (
                0,
                quality::LevelFrame::Whole {
                    size: (full.width, full.height),
                    region,
                },
            ),
            HdrFilePart::Preview(region @ [_, _, w, h]) => {
                // As `region_preview_in`: halved until at most PREVIEW_PIXELS.
                let mut k = 1;
                while (w as u64 * h as u64) >> (2 * k) > PREVIEW_PIXELS && k < 4 {
                    k += 1;
                }
                let div = |v: u32| v.div_ceil(1 << k).max(1);
                (
                    image_long.div_ceil(1 << k),
                    quality::LevelFrame::Subrect {
                        full: (full.width, full.height),
                        region,
                        output: (div(w), div(h)),
                    },
                )
            }
        };
        let edge = if edge >= image_long { 0 } else { edge };
        let scene = self.hdr_files.scene(image, gain, edge)?;
        // An HDR file has no noise reduction, AI Denoise, retouching or lens
        // corrections in HDR (`model::hdr::check_hdr_file`), and a rendered file's
        // recovery is the file itself: the scene is what the stages sample.
        let source = quality::Retouched {
            image: scene.clone(),
            unretouched: scene.clone(),
            recovered: scene.clone(),
            ca_applied: false,
        };
        let mut stages = Stages {
            cache: &mut self.hdr_files.cache,
            retouch: &mut self.hdr_files.retouch,
            backend: &mut self.backend,
            display,
            hdr: Some(headroom),
            hdr_marks: self.hdr_marks,
            measure_crop: None,
            threshold: None,
            judging: false,
            judge_only: false,
            histogram: true,
            filters: &self.filters,
            filter_notices: &mut self.last_filter_notices,
        };
        quality::render_level(&scene, &source, &resolved, frame, cancel, &mut stages)
    }
    /// The pyramid level for `needed` source pixels on the long edge, and the level-0
    /// image (recovered and retouched), building the pyramid when the photo changed and
    /// patching it where spot removal changed.
    fn level(
        &mut self,
        image: &CameraImage,
        resolved: &quality::Resolved,
        needed: f32,
        keep_resident: bool,
        cancel: Cancel<'_>,
    ) -> Result<(Arc<CameraImage>, quality::Retouched)> {
        let ai = self.ai.clone().filter(|a| a.is_denoise());
        self.release_replaced(image, &resolved.recipe, ai.as_ref(), cancel)?;
        let source = resolved.source_with_backend(
            image,
            ai.as_ref(),
            cancel,
            Some(&mut self.retouch),
            Some(&mut self.backend),
            keep_resident,
        )?;
        match &mut self.pyramid {
            Some(p) if p.source().is_cpu(&source.image) => {}
            Some(p) if self.retouch.changed_from(p.source()).is_some() => {
                let rects = self.retouch.changed_from(p.source()).unwrap().to_vec();
                p.update(&source.image, &rects);
            }
            _ => self.pyramid = Some(Pyramid::new(&source.image)),
        }
        let pyramid = self.pyramid.as_mut().unwrap();
        let level = pyramid.level_for(&source.image, needed);
        Ok((level, source))
    }
    #[cfg(test)]
    pub(crate) fn finish(
        &mut self,
        image: &Rendered,
        recipe: &Recipe,
        sigma: f32,
        max_edge: u32,
        cancel: Cancel<'_>,
    ) -> Option<Rendered> {
        self.backend.finish(image, recipe, sigma, max_edge, cancel)
    }
}
/// What [`PreviewRenderer::try_camera_raw_sdr`] renders.
#[derive(Clone, Copy)]
enum CameraRawSdrPart {
    Whole(u32),
    Region([u32; 4]),
    RegionPreview([u32; 4]),
}

/// What [`PreviewRenderer::render_hdr_file`] renders of an HDR file's master.
#[derive(Clone, Copy)]
enum HdrFilePart {
    /// The whole photo within this long edge (0 for full size).
    Whole(u32),
    /// This region at 100%.
    Region([u32; 4]),
    /// A 100% drag's reduced preview of this region.
    Preview([u32; 4]),
}
/// An HDR render's frame, or `None` where the GPU port doesn't render it.
fn hdr_frame(out: Result<Rendering>) -> Result<Option<gpu::HdrFrame>> {
    match out {
        Ok(Rendering::Hdr(frame)) => Ok(Some(*frame)),
        Ok(_) => Err(anyhow::anyhow!("An HDR render gave an SDR frame")),
        Err(e) if e.is::<quality::HdrNotOnGpu>() => Ok(None),
        Err(e) => Err(e),
    }
}
impl Backend {
    pub(crate) fn has_gpu(&self) -> bool {
        self.gpu.is_some()
    }
    /// Runs a stage of the resident path (see `quality::render_resident`); a failure
    /// other than cancellation turns that path off, not the GPU.
    pub(crate) fn run_resident<T>(
        &mut self,
        cancel: Cancel<'_>,
        stage: impl FnOnce(&mut gpu::Processor) -> Result<T>,
    ) -> Option<T> {
        if self.resident_fallback.is_some() {
            return None;
        }
        let gpu = self.gpu.as_mut()?;
        match stage(gpu) {
            Ok(out) => Some(out),
            Err(error) => {
                if !cancel.is_cancelled() && !error.is::<gpu::GpuFilterFault>() {
                    self.resident_fallback = Some(error.to_string());
                }
                None
            }
        }
    }
    /// Runs a shared GPU Laplacian pyramid stage (NR or Texture). Cancellation and
    /// per-photo out-of-memory errors fall back to CPU for this attempt without
    /// disabling future pyramid stages or resident GPU sampling; any other device error
    /// sets only `pyramid_fallback` (turning GPU pyramid stages off), leaving
    /// `resident_fallback` untouched.
    pub(crate) fn run_pyramid<T>(
        &mut self,
        cancel: Cancel<'_>,
        stage: impl FnOnce(&mut gpu::Processor) -> Result<T>,
    ) -> Option<T> {
        if self.pyramid_fallback.is_some() {
            return None;
        }
        let gpu = self.gpu.as_mut()?;
        let result = stage(gpu);
        self.finish_pyramid_attempt(cancel, result)
    }
    fn finish_pyramid_attempt<T>(&mut self, cancel: Cancel<'_>, result: Result<T>) -> Option<T> {
        match result {
            Ok(out) => Some(out),
            Err(error) => {
                if !cancel.is_cancelled() && !error.is::<gpu::PyramidOutOfMemory>() {
                    self.pyramid_fallback = Some(error.to_string());
                    if let Some(gpu) = &mut self.gpu {
                        gpu.forget_denoised();
                    }
                }
                None
            }
        }
    }
    /// Runs `stage` on the GPU; a failure other than cancellation disables the GPU,
    /// so a failing device is not retried on every slider movement.
    pub(crate) fn run<T>(
        &mut self,
        cancel: Cancel<'_>,
        stage: impl FnOnce(&mut gpu::Processor) -> Result<T>,
    ) -> Option<T> {
        let gpu = self.gpu.as_mut()?;
        match stage(gpu) {
            Ok(out) => {
                self.used_gpu = true;
                Some(out)
            }
            Err(error) => {
                if !cancel.is_cancelled() && !error.is::<gpu::GpuFilterFault>() {
                    self.fallback = Some(error.to_string());
                    self.gpu = None;
                }
                None
            }
        }
    }
    /// Runs `local_tone`'s local Laplacian filter on the GPU when available and within
    /// device limits; falls back to the CPU reference on limits overflow or error.
    pub(crate) fn local_laplacian(
        &mut self,
        logs: &[f32],
        w: usize,
        h: usize,
        levels: usize,
        sym: bool,
    ) -> Option<Vec<f32>> {
        let gpu = self.gpu.as_mut()?;
        match gpu.local_laplacian(logs, w, h, levels, sym) {
            Ok(Some(out)) => {
                self.used_gpu = true;
                Some(out)
            }
            Ok(None) => None,
            Err(error) if error.downcast_ref::<gpu::PyramidOutOfMemory>().is_some() => None,
            Err(error) => {
                self.fallback = Some(error.to_string());
                self.gpu = None;
                None
            }
        }
    }
    pub(crate) fn finish(
        &mut self,
        image: &Rendered,
        recipe: &Recipe,
        sigma: f32,
        max_edge: u32,
        cancel: Cancel<'_>,
    ) -> Option<Rendered> {
        // An image too large for the device is finished on the CPU, without turning
        // the GPU off for the next one.
        if !(self.gpu.as_ref())
            .is_some_and(|gpu| gpu.fits_finish(image.width, image.height, max_edge))
        {
            return None;
        }
        self.run(cancel, |gpu| {
            gpu.finish(image, recipe, sigma, max_edge, cancel)
        })
    }
    /// Dimension-only preflight for [`super::pipeline::render_display`]: rejects extents
    /// that exceed GPU develop, present/judge, or extension-filter limits before sampling
    /// or packing mask weights.
    pub(crate) fn fits_display_extent(
        &self,
        w: u32,
        h: u32,
        finish: &gpu::Finish,
        judge_only: bool,
        filters: &super::filters::ResolvedFilters,
        mask_groups: usize,
    ) -> bool {
        self.gpu.as_ref().is_some_and(|gpu| {
            gpu.fits_develop_extent(w, h)
                && gpu.fits_filters(w, h, filters, finish.scale, mask_groups)
                && if judge_only {
                    gpu.fits_judge(w, h, finish.crop)
                } else {
                    gpu.fits_present(w, h, finish.crop)
                }
        })
    }
    /// Whether the GPU can develop `samples` with `params`; checked before [`Self::run`],
    /// so a region too large for the device renders on the CPU without turning the GPU
    /// off for the next one.
    fn fits(
        &self,
        samples: &super::pipeline::Samples,
        params: &super::pipeline::pixel_params::PixelParams,
    ) -> bool {
        self.gpu
            .as_ref()
            .is_some_and(|gpu| gpu.fits_develop(samples.width, samples.height, params))
    }
    /// [`Self::fits`], and the frame `finish` crops fits the device's textures and filters.
    fn fits_frame(
        &self,
        samples: &super::pipeline::Samples,
        params: &super::pipeline::pixel_params::PixelParams,
        finish: &gpu::Finish,
        filter_in: gpu::FilterInput<'_>,
    ) -> bool {
        self.fits(samples, params)
            && (self.gpu.as_ref()).is_some_and(|gpu| {
                gpu.fits_present(samples.width, samples.height, finish.crop)
                    && gpu.fits_filters(
                        samples.width,
                        samples.height,
                        filter_in.filters,
                        finish.scale,
                        filter_in
                            .weights
                            .map_or(0, super::masks::MaskWeights::groups),
                    )
            })
    }
    pub(crate) fn develop(
        &mut self,
        samples: &Arc<super::pipeline::Samples>,
        params: &super::pipeline::pixel_params::PixelParams,
        cancel: Cancel<'_>,
    ) -> Option<Rendered> {
        if !self.fits(samples, params) {
            return None;
        }
        self.run(cancel, |gpu| gpu.develop(samples, params, cancel))
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn present(
        &mut self,
        samples: &Arc<super::pipeline::Samples>,
        params: &super::pipeline::pixel_params::PixelParams,
        recipe: &Recipe,
        finish: &gpu::Finish,
        display: &gpu::Display,
        threshold: Option<crate::rendered::ClipSide>,
        histogram: bool,
        filter_in: gpu::FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Option<gpu::Frame> {
        if !self.fits_frame(samples, params, finish, filter_in) {
            return None;
        }
        self.run(cancel, |gpu| {
            gpu.present(
                gpu::Input::Cpu(samples),
                params,
                recipe,
                finish,
                display,
                threshold,
                histogram,
                filter_in,
                cancel,
            )
        })
    }
    pub(crate) fn judge_histogram(
        &mut self,
        samples: &Arc<super::pipeline::Samples>,
        params: &super::pipeline::pixel_params::PixelParams,
        recipe: &Recipe,
        finish: &gpu::Finish,
        filter_in: gpu::FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Option<Box<crate::rendered::Histogram>> {
        if !self.fits(samples, params)
            || !self.gpu.as_ref().is_some_and(|gpu| {
                gpu.fits_judge(samples.width, samples.height, finish.crop)
                    && gpu.fits_filters(
                        samples.width,
                        samples.height,
                        filter_in.filters,
                        finish.scale,
                        filter_in
                            .weights
                            .map_or(0, super::masks::MaskWeights::groups),
                    )
            })
        {
            return None;
        }
        self.run(cancel, |gpu| {
            gpu.judge_histogram(
                gpu::Input::Cpu(samples),
                params,
                recipe,
                finish,
                filter_in,
                cancel,
            )
        })
    }
    /// An HDR master's pixels read back, as [`gpu::Processor::master_hdr`] reads them.
    pub(crate) fn master_hdr(
        &mut self,
        samples: &Arc<super::pipeline::Samples>,
        params: &super::pipeline::pixel_params::PixelParams,
        recipe: &Recipe,
        finish: &gpu::Finish,
        filter_in: gpu::FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Option<Rendered> {
        if !self.fits_frame(samples, params, finish, filter_in) {
            return None;
        }
        self.run(cancel, |gpu| {
            gpu.master_hdr(
                gpu::Input::Cpu(samples),
                params,
                recipe,
                finish,
                filter_in,
                cancel,
            )
        })
    }
    /// `side`'s threshold view of an HDR master, judged as `judge` says and presented,
    /// as [`gpu::Processor::present_hdr_view`] presents it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn present_hdr_view(
        &mut self,
        samples: &Arc<super::pipeline::Samples>,
        params: &super::pipeline::pixel_params::PixelParams,
        recipe: &Recipe,
        finish: &gpu::Finish,
        display: &gpu::Display,
        side: crate::rendered::ClipSide,
        judge: super::HdrThreshold,
        filter_in: gpu::FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Option<gpu::Frame> {
        if !self.fits_frame(samples, params, finish, filter_in) {
            return None;
        }
        self.run(cancel, |gpu| {
            gpu.present_hdr_view(
                gpu::Input::Cpu(samples),
                params,
                recipe,
                finish,
                display,
                side,
                judge,
                filter_in,
                cancel,
            )
        })
    }
    /// As [`Self::present`] for an HDR master's parameters, held to `headroom`, with
    /// `marks` drawn into it.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn present_hdr(
        &mut self,
        samples: &Arc<super::pipeline::Samples>,
        params: &super::pipeline::pixel_params::PixelParams,
        recipe: &Recipe,
        finish: &gpu::Finish,
        display: &gpu::Display,
        headroom: f32,
        marks: Option<super::HdrMarks>,
        filter_in: gpu::FilterInput<'_>,
        cancel: Cancel<'_>,
    ) -> Option<gpu::HdrFrame> {
        if !self.fits_frame(samples, params, finish, filter_in) {
            return None;
        }
        self.run(cancel, |gpu| {
            gpu.present_hdr(
                gpu::Input::Cpu(samples),
                params,
                recipe,
                finish,
                display,
                headroom,
                marks,
                filter_in,
                cancel,
            )
        })
    }
}

/// Whether `recipe` actively visualizes a Point Color swatch range once panel
/// bypasses (`Recipe::as_rendered`) are applied.
fn has_visualize_range(recipe: &Recipe) -> bool {
    recipe
        .as_rendered()
        .point_colors
        .iter()
        .any(|p| p.view != crate::model::point_color::SwatchView::Adjust)
}

/// Resamples `src` to `(width, height)` when a reduced Camera Raw judging pass
/// differs by a rounding pixel from an sRGB `Visualize Range` render, keeping
/// `Judged`'s per-pixel clipping mask aligned 1:1 with the sRGB buffer.
fn match_dimensions(src: Rendered, width: u32, height: u32) -> Rendered {
    if (src.width, src.height) == (width, height)
        || src.width == 0
        || src.height == 0
        || src.pixels.is_empty()
        || width == 0
        || height == 0
    {
        return src;
    }
    let mut pixels = Vec::with_capacity(width as usize * height as usize);
    let sw = src.width;
    let sh = src.height;
    for y in 0..height {
        let sy = ((y as u64 * sh as u64) / height as u64).min((sh - 1) as u64) as usize;
        for x in 0..width {
            let sx = ((x as u64 * sw as u64) / width as u64).min((sw - 1) as u64) as usize;
            pixels.push(src.pixels[sy * sw as usize + sx]);
        }
    }
    Rendered {
        width,
        height,
        pixels,
    }
}

/// Whether the GPU port covers both the SDR base pass and the HDR master pass
/// for `image` and `recipe` with `filters`.
fn recipe_supports_gpu_hdr(
    image: &CameraImage,
    recipe: &Recipe,
    filters: &super::filters::ResolvedFilters,
) -> bool {
    if filters.any_gpu_disabled() {
        return false;
    }
    let shown = recipe.as_rendered();
    let recipe = shown.as_ref();
    let Ok(checked) = recipe.checked() else {
        return false;
    };
    let sdr_resolved = quality::resolve(image, &checked);
    if !super::pipeline::pixel_params::supported(&sdr_resolved.recipe) {
        return false;
    }
    if image.metadata.hdr_source.is_some() {
        let mut resolved = checked.resolved_hdr(&image.metadata);
        let _ = quality::hdr_file_recipe(resolved.to_mut(), &image.metadata);
        crate::model::hdr::check_for(&checked, &image.metadata).is_ok()
            && super::pipeline::pixel_params::supported_hdr(&resolved, &image.metadata, filters)
    } else {
        let resolved = quality::resolve_hdr(image, &checked);
        gpu_renders_hdr(image, &checked, &resolved.recipe, filters)
    }
}

/// Whether the GPU renders the HDR master of `recipe` (resolved for it as `resolved`): the
/// master renders (`model::hdr::check_for`, on the recipe as edited, as the CPU's master
/// checks it), and the GPU port covers it (`supported_hdr`, on the resolved recipe,
/// whose look settings are its own).
fn gpu_renders_hdr(
    image: &CameraImage,
    recipe: &Recipe,
    resolved: &Recipe,
    filters: &super::filters::ResolvedFilters,
) -> bool {
    !filters.any_gpu_disabled()
        && crate::model::hdr::check_for(recipe, &image.metadata).is_ok()
        && super::pipeline::pixel_params::supported_hdr(resolved, &image.metadata, filters)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    fn image(width: u32, height: u32, value: f32) -> CameraImage {
        CameraImage {
            recovered: Default::default(),
            width,
            height,
            pixels: (0..width * height)
                .map(|i| [value + (i % 7) as f32 * 0.01, value, value * 0.5])
                .collect(),
            metadata: crate::camera_data::Metadata {
                width,
                height,
                wb: [1.; 3],
                daylight_wb: [1.; 3],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }
    }
    /// The GPU renders the HDR master of what the CPU's master renders, no more: a look's
    /// Clarity +10 with the user's +35 renders on both, and the user's −60 (refused, though
    /// the look's +10 brings it to −50) on neither.
    #[test]
    fn the_gpu_renders_the_hdr_masters_the_cpu_renders() {
        use crate::camera_profiles::CameraProfile;
        let mut im = image(8, 8, 0.4);
        im.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let mut look = CameraProfile::creative_for_test(&im.metadata);
        look.enhanced.as_mut().unwrap().clarity = 0.1;
        let mut r = Recipe {
            profile: Some(Arc::new(look)),
            sharpening: 0.,
            ..Default::default()
        };
        r.hdr.enabled = true;
        r.hdr.limit = 4.;
        let gpu = |r: &Recipe| {
            let checked = r.checked().unwrap();
            let resolved = quality::resolve_hdr(&im, &checked);
            gpu_renders_hdr(
                &im,
                r,
                &resolved.recipe,
                &crate::develop::filters::ResolvedFilters::none(),
            )
        };
        r.effects.clarity = 0.35;
        assert!(crate::model::hdr::check_for(&r, &im.metadata).is_ok());
        assert!(gpu(&r));
        r.effects.clarity = -1.0;
        assert!(crate::model::hdr::check_for(&r, &im.metadata).is_ok());
        assert!(gpu(&r));
        r.effects.clarity = 0.6;
        assert!(crate::model::hdr::check_for(&r, &im.metadata).is_err());
        assert!(!gpu(&r));
    }

    #[test]
    fn recipe_supports_gpu_hdr_rejects_sdr_rendition_sliders() {
        use crate::camera_profiles::CameraProfile;
        let mut im = image(8, 8, 0.4);
        im.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let profile = Arc::new(CameraProfile::creative_for_test(&im.metadata));
        let mut r = Recipe {
            profile: Some(profile),
            sharpening: 0.,
            ..Default::default()
        };
        r.hdr.enabled = true;
        r.hdr.limit = 4.;
        let empty = crate::develop::filters::ResolvedFilters::none();
        assert!(
            recipe_supports_gpu_hdr(&im, &r, &empty),
            "plain HDR edit should qualify for GPU HDR presentation"
        );
        // SDR rendition tone sliders force the SDR base pass onto CPU, so GPU HDR
        // presentation must not be assumed (otherwise Camera Raw would fall back
        // to CPU HDR-off).
        let mut with_sdr = r.clone();
        with_sdr.hdr.sdr.brightness = 0.25;
        assert!(
            !recipe_supports_gpu_hdr(&im, &with_sdr, &empty),
            "SDR rendition tone sliders must disable GPU HDR fast path"
        );
        // `SDRBlend` alone does not affect the HDR-off GPU base or HDR master; the
        // GPU HDR fast path stays eligible while Camera Raw thumbnails/scopes apply
        // `SDRBlend` in the Camera Raw SDR pass.
        let mut with_blend = r.clone();
        with_blend.hdr.sdr.blend = 0.5;
        assert!(
            recipe_supports_gpu_hdr(&im, &with_blend, &empty),
            "SDRBlend alone should keep GPU HDR fast path eligible"
        );
        // Refused HDR masters must also disable the GPU HDR fast path.
        let mut refused = r;
        refused.effects.clarity = 0.6;
        assert!(
            !recipe_supports_gpu_hdr(&im, &refused, &empty),
            "refused HDR master must disable GPU HDR fast path"
        );
    }
    /// [`super::super::check_hdr_master`] refuses what the master refuses, before
    /// anything renders, with the master's reason: a photo whose profile renders no
    /// HDR (none, without a camera matrix to default to), so a threshold view of it
    /// judges its SDR rendition rather than waiting for a master that never comes.
    #[test]
    fn a_master_is_refused_before_it_renders_where_it_would_fail() {
        use crate::camera_profiles::CameraProfile;
        let mut r = Recipe::default();
        r.hdr.enabled = true;
        let valid = r.checked().unwrap();
        let bare = image(8, 8, 0.4);
        let why = super::super::check_hdr_master(&bare, &valid).unwrap_err();
        let failed = super::super::render_hdr(&bare, &valid, None, 0, Cancel::NEVER).unwrap_err();
        assert_eq!(why.to_string(), failed.to_string());
        let mut im = image(8, 8, 0.4);
        im.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        r.profile = CameraProfile::camera_matrix_default(&im.metadata).map(Arc::new);
        let valid = r.checked().unwrap();
        assert!(super::super::check_hdr_master(&im, &valid).is_ok());
        assert!(super::super::render_hdr(&im, &valid, None, 0, Cancel::NEVER).is_ok());
        // A profile made for another camera, and an HDR file whose light isn't
        // there (a working image), are refused for the master's reason too.
        let refused = |im: &CameraImage, valid: &crate::model::valid::ValidRecipe<'_>| {
            let why = super::super::check_hdr_master(im, valid).unwrap_err();
            let failed = super::super::render_hdr(im, valid, None, 0, Cancel::NEVER).unwrap_err();
            assert_eq!(why.to_string(), failed.to_string());
        };
        let mut other = im.clone();
        (other.metadata.make, other.metadata.model) = ("Other".into(), "Camera".into());
        let mut made = r.clone();
        let mut camera = im.metadata.clone();
        (camera.make, camera.model) = ("Made".into(), "For".into());
        made.profile = CameraProfile::camera_matrix_default(&camera).map(Arc::new);
        refused(&other, &made.checked().unwrap());
        // An HDR file's own starting recipe, on a working copy that holds no light.
        let mut file = im;
        file.metadata.source = crate::camera_data::Source::Rendered;
        file.metadata.hdr_source = Some(crate::camera_data::HdrSource {
            peak: 4.,
            transfer: crate::color::hdr_output::HdrTransfer::Pq,
            gain_map: false,
        });
        let mut own = Recipe::for_rendered(&file.metadata);
        own.hdr.enabled = true;
        let own = own.checked().unwrap();
        let why = super::super::check_hdr_master(&file, &own).unwrap_err();
        assert_eq!(why.to_string(), "This HDR file's light was not decoded");
        refused(&file, &own);
    }
    /// A threshold view of an HDR master the GPU left, because its render was
    /// superseded, starts no CPU master: the render ends there. (The CPU master of
    /// this HDR file, whose light isn't there, would fail for that reason instead.)
    #[test]
    fn a_superseded_hdr_threshold_view_starts_no_cpu_master() {
        let mut file = image(8, 8, 0.4);
        file.metadata.source = crate::camera_data::Source::Rendered;
        file.metadata.hdr_source = Some(crate::camera_data::HdrSource {
            peak: 4.,
            transfer: crate::color::hdr_output::HdrTransfer::Pq,
            gain_map: false,
        });
        let mut r = Recipe::for_rendered(&file.metadata);
        r.hdr.enabled = true;
        let mut p = PreviewRenderer::default();
        p.set_threshold(Some(crate::rendered::ClipSide::Highlights));
        p.set_threshold_hdr(Some(super::super::HdrThreshold {
            headroom: 2.,
            visualize: false,
        }));
        let master = |p: &mut PreviewRenderer, cancelled: bool| {
            let flag = AtomicBool::new(cancelled);
            let left = Err(quality::HdrNotOnGpu.into());
            let out = p.or_cpu_master(left, &file, &r, Err(4), Cancel::new(&flag));
            out.err().expect("no master").to_string()
        };
        assert_eq!(
            master(&mut p, false),
            "This HDR file's light was not decoded"
        );
        assert_ne!(
            master(&mut p, true),
            "This HDR file's light was not decoded"
        );
    }
    /// Without a GPU, an HDR threshold view goes straight to the CPU master without
    /// first building a Fit pyramid or sampling the photo on the GPU path.
    #[test]
    fn a_cpu_only_hdr_threshold_view_skips_gpu_stage_prep() {
        use crate::camera_profiles::CameraProfile;
        let mut im = image(64, 48, 0.3);
        im.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let mut recipe = Recipe {
            profile: CameraProfile::camera_matrix_default(&im.metadata).map(Arc::new),
            ..Default::default()
        };
        recipe.hdr.enabled = true;
        let mut p = PreviewRenderer::default();
        p.set_threshold(Some(crate::rendered::ClipSide::Highlights));
        p.set_threshold_hdr(Some(super::super::HdrThreshold {
            headroom: 2.,
            visualize: false,
        }));
        let _ = p.render(&im, &recipe, 32, None, Cancel::NEVER).unwrap();
        assert!(
            p.pyramid.is_none(),
            "no Fit pyramid built before CPU master"
        );
        let _ = p
            .render_region_preview(&im, &recipe, [0, 0, 32, 24], Cancel::NEVER)
            .unwrap();
        assert!(
            p.pyramid.is_none(),
            "no drag-preview pyramid built before CPU master"
        );
    }
    /// Point Color's Visualize Range draws on sRGB values: a threshold view, which
    /// renders in ProPhoto, judges the swatches as they adjust the photo, as an export
    /// does, at Fit, at 100% and in a region's drag preview.
    #[test]
    fn a_threshold_view_judges_the_photo_without_visualize_range() {
        use crate::model::point_color::{PointColor, visualize_range};
        use crate::rendered::ClipSide;
        let mut im = image(48, 32, 0.4);
        // Every level from black to beyond white, in three tints; the red one's blue
        // is crushed in ProPhoto too.
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let v = (i % 48) as f32 / 47. * 1.5;
            *p = [
                [v, v * 0.05, v * 0.03],
                [v * 0.3, v, v * 0.5],
                [v * 0.4, v * 0.5, v],
            ][i / 48 % 3];
        }
        let mut recipe = Recipe {
            saturation: 0.5,
            ..Recipe::default()
        };
        recipe.point_colors = vec![PointColor::sampled([0.3, 0.5, 0.4])];
        let mut shown = recipe.clone();
        shown.point_colors = visualize_range(&recipe.point_colors, 0).unwrap();
        let mut p = PreviewRenderer::default();
        let photo = |r: &Recipe| {
            PreviewRenderer::default()
                .render(&im, r, 0, None, Cancel::NEVER)
                .unwrap()
                .pixels
        };
        assert_ne!(photo(&shown), photo(&recipe), "Visualize Range shows");
        for side in ClipSide::BOTH {
            p.set_threshold(Some(side));
            let mut views = |r: &Recipe| {
                [
                    p.render(&im, r, 0, None, Cancel::NEVER).unwrap(),
                    p.render(&im, r, 24, None, Cancel::NEVER).unwrap(),
                    p.render(&im, r, 0, Some([4, 4, 20, 16]), Cancel::NEVER)
                        .unwrap(),
                    p.render_region_preview(&im, r, [0, 0, 48, 32], Cancel::NEVER)
                        .unwrap(),
                ]
                .map(|out| out.pixels)
            };
            assert_eq!(views(&shown), views(&recipe), "{side:?}");
        }
    }
    /// A threshold view is the edit rendered in ProPhoto, as an export in ProPhoto
    /// renders it, judged in Melissa RGB; a 100% region is the same part of it. A
    /// green Saturation pushes beyond sRGB, which sRGB crushes in red and blue, shows
    /// unclipped, and the Fit view
    /// and a region's reduced drag preview show it so too.
    #[test]
    fn a_threshold_view_is_the_prophoto_render_judged_in_melissa_rgb() {
        use crate::rendered::ClipSide;
        let mut im = image(64, 48, 0.3);
        for (i, p) in im.pixels.iter_mut().enumerate() {
            if i % 64 < 16 {
                *p = [0.08, 0.3, 0.12];
            }
        }
        let recipe = Recipe {
            saturation: 1.,
            ..Recipe::default()
        };
        let r = recipe.checked().unwrap();
        let export = |space| Rendered {
            width: 64,
            height: 48,
            pixels: super::super::render_export(&im, &r, None, 0, space, Cancel::NEVER)
                .unwrap()
                .pixels()
                .to_vec(),
        };
        // The band clips in sRGB's red but in none of ProPhoto's channels.
        let srgb = export(crate::color::OutputSpace::Srgb);
        assert!(
            srgb.pixels[0][0] <= crate::rendered::SHADOW_CLIP,
            "{:?}",
            srgb.pixels[0]
        );
        let reference = super::super::threshold::view(
            export(crate::color::OutputSpace::ProPhoto),
            ClipSide::Shadows,
        );
        assert_eq!(reference.pixels[0], [1.; 3]);

        let mut p = PreviewRenderer::default();
        p.set_threshold(Some(ClipSide::Shadows));
        let whole = p.render(&im, &recipe, 0, None, Cancel::NEVER).unwrap();
        assert_eq!(whole.pixels, reference.pixels);
        let region = p
            .render(&im, &recipe, 0, Some([8, 4, 24, 20]), Cancel::NEVER)
            .unwrap();
        let cropped: Vec<_> = (4..24)
            .flat_map(|y| reference.pixels[y * 64 + 8..y * 64 + 32].to_vec())
            .collect();
        assert_eq!(region.pixels, cropped);
        let fit = p.render(&im, &recipe, 32, None, Cancel::NEVER).unwrap();
        let draft = p
            .render_region_preview(&im, &recipe, [0, 0, 64, 48], Cancel::NEVER)
            .unwrap();
        for out in [&fit, &draft] {
            assert!(out.pixels.iter().flatten().all(|v| *v == 0. || *v == 1.));
            assert_eq!(out.pixels[0], [1.; 3], "the band, unclipped");
        }
        // Without it, the photo renders in sRGB again.
        p.set_threshold(None);
        let photo = p.render(&im, &recipe, 0, None, Cancel::NEVER).unwrap();
        assert_eq!(photo.pixels, srgb.pixels);
    }
    /// A renderer with no histogram or warnings to judge judges nothing, a threshold
    /// view's pixels included: it shows the view and gives an empty judgement.
    #[test]
    fn an_unjudged_threshold_view_judges_nothing() {
        use crate::rendered::{ClipSide, Judged};
        let im = image(16, 12, 0.4);
        let mut p = PreviewRenderer::default();
        p.set_judged(false);
        p.set_threshold(Some(ClipSide::Highlights));
        let Ok(Output::Pixels(view, judged)) =
            p.render_to(&im, &Recipe::default(), 0, None, Cancel::NEVER, None)
        else {
            panic!("pixels");
        };
        assert_eq!(judged, Judged::default());
        assert!(
            view.pixels.iter().flatten().all(|v| *v == 0. || *v == 1.),
            "the view"
        );
    }
    /// Judging the photo alone judges it as rendering and judging it does, with or
    /// without a threshold view, and leaves the renderer in sRGB.
    #[test]
    fn judging_alone_judges_as_rendering_does() {
        use crate::rendered::ClipSide;
        let im = image(48, 32, 0.6);
        let recipe = Recipe {
            exposure: 1.,
            saturation: 0.6,
            ..Recipe::default()
        };
        let mut p = PreviewRenderer::default();
        for edge in [0, 24] {
            let Ok(Output::Pixels(_, judged)) =
                p.render_to(&im, &recipe, edge, None, Cancel::NEVER, None)
            else {
                panic!("pixels");
            };
            assert_eq!(p.judge(&im, &recipe, edge, Cancel::NEVER).unwrap(), judged);
            assert_eq!(p.space(), crate::color::OutputSpace::Srgb);
            p.set_threshold(Some(ClipSide::Shadows));
            assert_eq!(p.judge(&im, &recipe, edge, Cancel::NEVER).unwrap(), judged);
            p.set_threshold(None);
        }
    }
    /// A judging render that panics leaves the renderer in the photo's space: its next
    /// render is sRGB again.
    #[test]
    fn a_judging_render_that_panics_leaves_the_photos_space() {
        let mut p = PreviewRenderer::default();
        let out = Rendering::pixels(Rendered {
            width: 1,
            height: 1,
            pixels: vec![[0.5; 3]],
        });
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = p.output(out, 1., |_| panic!("a render panics"));
        }));
        assert!(panicked.is_err());
        assert_eq!(p.space(), crate::color::OutputSpace::Srgb);
    }
    /// The photo's histogram and clipping warnings judge it as its threshold view
    /// does: its ProPhoto render in Melissa RGB. The band green Saturation pushes
    /// beyond sRGB, which sRGB crushes in red, counts as unclipped at full size, at
    /// 100%, at Fit and in a region's drag preview, and the histogram counts on while
    /// the view shows in place of the photo.
    #[test]
    fn a_photo_is_judged_as_its_threshold_view_judges_it() {
        use crate::color::OutputSpace;
        use crate::rendered::{ClipSide, Judged};
        let mut im = image(64, 48, 0.3);
        for (i, p) in im.pixels.iter_mut().enumerate() {
            if i % 64 < 16 {
                *p = [0.08, 0.3, 0.12];
            }
        }
        let recipe = Recipe {
            saturation: 1.,
            ..Recipe::default()
        };
        let r = recipe.checked().unwrap();
        let export = |space| {
            super::super::render_export(&im, &r, None, 0, space, Cancel::NEVER)
                .unwrap()
                .pixels()
                .to_vec()
        };
        let srgb = export(OutputSpace::Srgb);
        let prophoto = export(OutputSpace::ProPhoto);
        let crushed = |h: &crate::rendered::Histogram| h.clipped.shadows[0];
        let srgb_histogram = Rendered {
            width: 64,
            height: 48,
            pixels: srgb.clone(),
        }
        .histogram();
        assert!(crushed(&srgb_histogram) >= 16 * 48, "sRGB crushes the band");
        let region = [8, 4, 24, 20];
        let cropped: Vec<_> = (4..24)
            .flat_map(|y| prophoto[y * 64 + 8..y * 64 + 32].to_vec())
            .collect();

        let mut p = PreviewRenderer::default();
        let judged = |p: &mut PreviewRenderer, edge, region| match p.render_to(
            &im,
            &recipe,
            edge,
            region,
            Cancel::NEVER,
            None,
        ) {
            Ok(Output::Pixels(photo, judged)) => (photo, judged),
            _ => panic!("pixels"),
        };
        let (photo, whole) = judged(&mut p, 0, None);
        assert_eq!(photo.pixels, srgb, "the photo is shown in sRGB");
        assert_eq!(whole, Judged::of(&prophoto));
        assert_eq!(crushed(&whole.histogram), 0);
        assert_eq!(judged(&mut p, 0, Some(region)).1, Judged::of(&cropped));
        let fit = judged(&mut p, 32, None).1;
        assert_eq!(fit.histogram.total(), 32 * 24);
        assert_eq!(crushed(&fit.histogram), 0);
        let draft =
            match p.render_region_preview_to(&im, &recipe, [0, 0, 64, 48], Cancel::NEVER, None) {
                Ok(Output::Pixels(_, judged)) => judged,
                _ => panic!("pixels"),
            };
        assert!(draft.histogram.total() > 0);
        assert_eq!(crushed(&draft.histogram), 0);

        p.set_threshold(Some(ClipSide::Shadows));
        let (view, held) = judged(&mut p, 0, None);
        assert_ne!(view.pixels, srgb, "the view shows");
        assert_eq!(held, whole, "the histogram counts on under the view");
    }
    /// Where a transform leaves no photo, the render is white, but a threshold view
    /// shows nothing clipped there, as Lightroom Classic 15.6 leaves those corners out
    /// of its view: black in the highlights' view and white in the shadows', at full
    /// size, at Fit, at 100% and in a region's drag preview.
    #[test]
    fn a_threshold_view_shows_the_corners_outside_the_photo_unclipped() {
        use crate::rendered::ClipSide;
        let im = image(64, 48, 0.3);
        let mut recipe = Recipe::default();
        recipe.transform.rotate = 10.;
        recipe.transform.scale = 0.8;
        let photo = PreviewRenderer::default()
            .render(&im, &recipe, 0, None, Cancel::NEVER)
            .unwrap();
        assert_eq!(photo.pixels[0], [1.; 3], "the corner is outside the photo");
        let mut p = PreviewRenderer::default();
        for (side, unclipped) in [(ClipSide::Highlights, 0.), (ClipSide::Shadows, 1.)] {
            p.set_threshold(Some(side));
            let views = [
                p.render(&im, &recipe, 0, None, Cancel::NEVER).unwrap(),
                p.render(&im, &recipe, 32, None, Cancel::NEVER).unwrap(),
                p.render(&im, &recipe, 0, Some([0, 0, 24, 20]), Cancel::NEVER)
                    .unwrap(),
                p.render_region_preview(&im, &recipe, [0, 0, 64, 48], Cancel::NEVER)
                    .unwrap(),
            ];
            for (i, view) in views.iter().enumerate() {
                assert!(
                    view.pixels.iter().flatten().all(|v| *v == unclipped),
                    "{side:?}, view {i}: {:?}",
                    view.pixels[0]
                );
            }
        }
    }
    /// An HDR master's threshold view leaves the corners outside the photo unclipped
    /// too, though grain takes their white above graphics white: black in the
    /// highlights' view and white in the shadows', at full size, at Fit, at 100% and
    /// in a region's drag preview.
    #[test]
    fn an_hdr_threshold_view_shows_the_corners_outside_the_photo_unclipped() {
        use crate::camera_profiles::CameraProfile;
        use crate::rendered::ClipSide;
        // A dark photo, which grain keeps below white.
        let mut im = image(64, 48, 0.02);
        im.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let mut recipe = Recipe {
            profile: CameraProfile::camera_matrix_default(&im.metadata).map(Arc::new),
            sharpening: 1.,
            ..Default::default()
        };
        recipe.hdr.enabled = true;
        recipe.transform.rotate = 10.;
        recipe.transform.scale = 0.8;
        recipe.effects.grain = 0.8;
        let valid = recipe.checked().unwrap();
        super::super::check_hdr_master(&im, &valid).expect("the master renders");
        let master = super::super::render_hdr(&im, &valid, None, 0, Cancel::NEVER).unwrap();
        assert!(
            master.pixels.iter().flatten().any(|v| *v > 1.),
            "grain takes the corners' white above white"
        );
        let mut p = PreviewRenderer::default();
        p.set_threshold_hdr(Some(super::super::HdrThreshold {
            headroom: 2.,
            visualize: false,
        }));
        for (side, unclipped) in [(ClipSide::Highlights, 0.), (ClipSide::Shadows, 1.)] {
            p.set_threshold(Some(side));
            let views = [
                p.render(&im, &recipe, 0, None, Cancel::NEVER).unwrap(),
                p.render(&im, &recipe, 32, None, Cancel::NEVER).unwrap(),
                p.render(&im, &recipe, 0, Some([0, 0, 24, 20]), Cancel::NEVER)
                    .unwrap(),
                p.render_region_preview(&im, &recipe, [0, 0, 24, 20], Cancel::NEVER)
                    .unwrap(),
            ];
            for (i, view) in views.iter().enumerate() {
                // The dark photo's own channels crush; its corner, outside it, doesn't.
                let judged = match side {
                    ClipSide::Highlights => &view.pixels[..],
                    ClipSide::Shadows => &view.pixels[..1],
                };
                let lit = judged.iter().flatten().filter(|v| **v != unclipped).count();
                assert_eq!(lit, 0, "{side:?}, view {i}: {lit} lit");
            }
        }
    }
    /// An HDR master's threshold view marks the corners on the grid its master was
    /// rendered on: a Fit of a photo whose reduced copy rounds to another size than
    /// the full photo's layout shows. (The GPU's Fit, from a pyramid level, is
    /// `an_hdr_threshold_view_on_the_gpu_marks_the_corners_on_its_grid`.)
    #[test]
    fn an_hdr_threshold_view_marks_the_corners_on_the_grid_it_rendered() {
        use crate::camera_profiles::CameraProfile;
        use crate::rendered::ClipSide;
        let hdr = |w, h, value| {
            let mut im = image(w, h, value);
            im.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
            let mut recipe = Recipe {
                profile: CameraProfile::camera_matrix_default(&im.metadata).map(Arc::new),
                sharpening: 0.,
                exposure: 3.,
                ..Default::default()
            };
            recipe.hdr.enabled = true;
            recipe.transform.rotate = 10.;
            (im, recipe)
        };
        let mut p = PreviewRenderer::default();
        p.set_threshold_hdr(Some(super::super::HdrThreshold {
            headroom: 2.,
            visualize: false,
        }));
        p.set_threshold(Some(ClipSide::Highlights));
        for (w, h, edge) in [(66, 34, 32), (128, 65, 48)] {
            let (im, recipe) = hdr(w, h, 0.3);
            let view = p.render(&im, &recipe, edge, None, Cancel::NEVER).unwrap();
            let valid = recipe.checked().unwrap();
            let master =
                super::super::render_hdr_preview(&im, &valid, None, edge, Cancel::NEVER).unwrap();
            assert_eq!((view.width, view.height), (master.width, master.height));
            // What is lit is light above white, and some is; the resize's overshoot
            // takes the corners' white above it along the photo's edge, which the
            // view leaves out.
            let above: Vec<bool> = master
                .pixels
                .iter()
                .map(|p| p.iter().any(|v| *v > 1.))
                .collect();
            let lit: Vec<bool> = view.pixels.iter().map(|p| *p != [0.; 3]).collect();
            assert!(lit.iter().any(|l| *l), "{w}x{h}: light above white");
            let stray = (0..lit.len()).filter(|&i| lit[i] && !above[i]).count();
            assert_eq!(stray, 0, "{w}x{h} at {edge}");
        }
    }
    /// The corners are those of the grid the render sampled: a Fit from a pyramid
    /// level whose size isn't the photo's halved exactly, and a drag preview of a
    /// region starting at an odd pixel, show no pixel outside the photo lit along the
    /// photo's edge.
    #[test]
    fn a_threshold_view_finds_the_corners_on_the_grid_it_rendered() {
        use crate::rendered::ClipSide;
        let mut p = PreviewRenderer::default();
        p.set_threshold(Some(ClipSide::Highlights));
        let black = |out: Rendered, what: &str| {
            let lit = out.pixels.iter().position(|p| *p != [0.; 3]);
            assert_eq!(lit, None, "{what}: {}x{}", out.width, out.height);
        };
        let im = image(641, 480, 0.3);
        let mut recipe = Recipe::default();
        recipe.transform.rotate = 10.;
        black(
            p.render(&im, &recipe, 320, None, Cancel::NEVER).unwrap(),
            "Fit",
        );
        let im = image(64, 48, 0.3);
        let mut recipe = Recipe::default();
        recipe.transform.offset_x = 0.025;
        black(
            p.render_region_preview(&im, &recipe, [1, 0, 24, 20], Cancel::NEVER)
                .unwrap(),
            "drag preview",
        );
        // A panorama whose right half has no image.
        let mut im = image(64, 48, 0.3);
        let values = (0..64 * 48)
            .map(|i| if i % 64 < 32 { 255 } else { 0 })
            .collect();
        let coverage = crate::camera_data::Coverage::new(64, 48, values).unwrap();
        im.metadata.coverage = Some(std::sync::Arc::new(coverage));
        let photo = PreviewRenderer::default()
            .render(&im, &Recipe::default(), 41, None, Cancel::NEVER)
            .unwrap();
        assert_eq!(photo.pixels[photo.width as usize - 1], [1.; 3], "no image");
        black(
            p.render(&im, &Recipe::default(), 41, None, Cancel::NEVER)
                .unwrap(),
            "panorama",
        );
    }
    /// A render in a space other than its stages' never reaches the preview's GPU or
    /// caches: given them, it is refused before anything renders. The stages are sRGB's
    /// but for a threshold view, which renders in ProPhoto.
    #[test]
    fn only_srgb_renders_take_the_previews_stages() {
        let mut p = PreviewRenderer::default();
        let im = image(40, 30, 0.2);
        let recipe = Recipe::default();
        let r = recipe.checked().unwrap();
        let resolved = quality::resolve(&im, &r);
        let empty = crate::develop::filters::ResolvedFilters::none();
        let mut notices = Vec::new();
        for space in [
            crate::color::OutputSpace::AdobeRgb,
            crate::color::OutputSpace::ProPhoto,
        ] {
            let refused = quality::render_preview(
                &im,
                &resolved,
                None,
                0,
                None,
                space,
                &empty,
                &mut notices,
                Cancel::NEVER,
                Some(&mut p.stages(None)),
            );
            assert!(refused.is_err(), "{space:?}");
        }
        let srgb = quality::render_preview(
            &im,
            &resolved,
            None,
            0,
            None,
            crate::color::OutputSpace::Srgb,
            &empty,
            &mut notices,
            Cancel::NEVER,
            Some(&mut p.stages(None)),
        );
        assert!(srgb.is_ok());
        p.set_threshold(Some(crate::rendered::ClipSide::Highlights));
        for (space, takes) in [
            (crate::color::OutputSpace::Srgb, false),
            (crate::color::OutputSpace::ProPhoto, true),
        ] {
            let out = quality::render_preview(
                &im,
                &resolved,
                None,
                0,
                None,
                space,
                &empty,
                &mut notices,
                Cancel::NEVER,
                Some(&mut p.stages(None)),
            );
            assert_eq!(out.is_ok(), takes, "a threshold view's stages, {space:?}");
        }
    }
    /// What the caches keep of a photo goes when the next photo is rendered, whichever
    /// stages that one uses. Entries left only when newer ones of their own stage
    /// pushed them out, so a photo with Texture left its detail behind (526 MB of a
    /// 61-megapixel photo's) for as long as the photos after it had none.
    #[test]
    fn a_photo_left_takes_its_cached_stages_with_it() {
        let cancel = AtomicBool::new(false);
        let mut p = PreviewRenderer::default();
        let mut textured = Recipe::default();
        textured.effects.texture = 0.4;
        textured.shadows = 0.3;
        let a = image(400, 300, 0.2);
        p.render(&a, &textured, 60, None, Cancel::new(&cancel))
            .unwrap();
        p.render(
            &a,
            &textured,
            0,
            Some([0, 0, 100, 80]),
            Cancel::new(&cancel),
        )
        .unwrap();
        assert!(p.cache.texture_detail.len() > 0 && p.cache.textured.len() > 0);
        let left = Arc::downgrade(a.recovered.get().unwrap());
        drop(a);
        // The next photo, with no Texture: rendered once, as a photo only looked at is.
        let plain = Recipe::default();
        let b = image(400, 300, 0.6);
        p.render(&b, &plain, 60, None, Cancel::new(&cancel))
            .unwrap();
        assert_eq!(left.strong_count(), 0, "the photo left is still held");
        // What is kept is what a renderer that never saw the first photo keeps.
        let mut fresh = PreviewRenderer::default();
        fresh
            .render(&b, &plain, 60, None, Cancel::new(&cancel))
            .unwrap();
        let kept = |p: &PreviewRenderer| {
            [
                p.cache.measured.len(),
                p.cache.texture_detail.len(),
                p.cache.textured.len(),
                p.cache.samples.len(),
                p.cache.masks.len(),
                p.cache.measures.lock().unwrap().len(),
            ]
        };
        assert_eq!(kept(&p), kept(&fresh));
        assert_eq!(p.cache.texture_detail.len(), 0);
        // The photo shown keeps its own: the same view again is what it was.
        let again = p
            .render(&b, &plain, 60, None, Cancel::new(&cancel))
            .unwrap();
        let first = fresh
            .render(&b, &plain, 60, None, Cancel::new(&cancel))
            .unwrap();
        assert_eq!(again.pixels, first.pixels);
        assert_eq!(kept(&p), kept(&fresh));
    }
    /// Dropping a photo frees its highlight-recovered image immediately without waiting
    /// for another render: neither the pyramid nor the stage or retouch caches keep a
    /// strong reference to the level-0 decode.
    #[test]
    fn dropping_a_photo_releases_its_recovered_image_immediately() {
        let mut p = PreviewRenderer::default();
        let mut r = Recipe {
            shadows: 0.25,
            ..Default::default()
        };
        r.noise_chroma = 0.;
        r.noise_luma = 0.;
        let a = image(400, 300, 0.25);
        p.render(&a, &r, 60, None, Cancel::NEVER).unwrap();
        p.render(&a, &r, 0, Some([0, 0, 100, 80]), Cancel::NEVER)
            .unwrap();
        let weak = Arc::downgrade(a.recovered.get().unwrap());
        assert_eq!(
            weak.strong_count(),
            1,
            "only the photo itself should hold recovered strongly"
        );
        drop(a);
        assert_eq!(
            weak.strong_count(),
            0,
            "caches must not hold recovered alive after drop(photo)"
        );
        assert!(p.pyramid.as_ref().unwrap().source_gone());
    }
    /// Editing a retouch spot at 100% keeps the existing pyramid alive across `forget_gone`
    /// so the subsequent Fit / whole-photo histogram render updates only the changed tiles
    /// (`Pyramid::update`) instead of rebuilding the whole pyramid from scratch.
    #[test]
    fn retouch_edit_at_100_keeps_pyramid_for_incremental_update() {
        use crate::model::retouch::{RetouchMode, RetouchOp, RetouchShape};
        let mut p = PreviewRenderer::default();
        let a = image(400, 300, 0.25);
        let mut r = Recipe::default();
        r.retouch.push(RetouchOp {
            mode: RetouchMode::Clone,
            shape: RetouchShape::Spot {
                center: [0.25, 0.25],
                radius: 0.04,
            },
            feather: 0.5,
            opacity: 1.,
            offset: [0.1, 0.05],
            patch: None,
        });
        // Initial Fit builds `self.pyramid` on retouched image R1.
        p.render(&a, &r, 100, None, Cancel::NEVER).unwrap();
        let r1_source = p.pyramid.as_ref().unwrap().source().clone();
        // Adding a second spot at 100% replaces R1 with R2; `forget_gone` must keep the
        // pyramid because `retouch.changed_from(R1)` can update it incrementally.
        r.retouch.push(RetouchOp {
            mode: RetouchMode::Clone,
            shape: RetouchShape::Spot {
                center: [0.7, 0.6],
                radius: 0.04,
            },
            feather: 0.5,
            opacity: 1.,
            offset: [-0.1, -0.05],
            patch: None,
        });
        p.render(&a, &r, 0, Some([0, 0, 100, 80]), Cancel::NEVER)
            .unwrap();
        let kept = p
            .pyramid
            .as_ref()
            .expect("100% retouch edit must not evict pyramid needed for incremental update");
        assert!(*kept.source() == r1_source);
        assert!(p.retouch.changed_from(kept.source()).is_some());
        // The next Fit render patches the existing pyramid and matches a fresh renderer.
        let fit = p.render(&a, &r, 100, None, Cancel::NEVER).unwrap();
        let fresh = PreviewRenderer::default()
            .render(&a, &r, 100, None, Cancel::NEVER)
            .unwrap();
        assert_eq!(fit.pixels, fresh.pixels);
        assert!(*p.pyramid.as_ref().unwrap().source() != r1_source);
        // Dropping `a` still releases everything cleanly on the next render.
        let weak = Arc::downgrade(a.recovered.get().unwrap());
        drop(a);
        assert_eq!(weak.strong_count(), 0);
        let b = image(200, 150, 0.4);
        p.render(&b, &Recipe::default(), 100, None, Cancel::NEVER)
            .unwrap();
        assert!(!p.pyramid.as_ref().unwrap().source_gone());
    }
    /// A decode that holds one buffer with its recovered image, as the app opens
    /// one, previews as a decode with a buffer of its own does: Fit from the
    /// pyramid of its recovered image, by identity, and regions from that image.
    /// Rendering never copies the decode out.
    #[test]
    fn a_decode_holding_one_buffer_with_its_recovered_image_previews_the_same() {
        let cancel = AtomicBool::new(false);
        let bright = || {
            let mut im = image(400, 300, 0.7);
            // The upper half stays dark: recovery leaves it alone.
            for p in &mut im.pixels[..400 * 150] {
                *p = [0.1, 0.12, 0.05];
            }
            im
        };
        let apart = bright();
        let one = quality::with_recovered(bright(), Cancel::new(&cancel)).unwrap();
        let recovered = one.recovered.get().unwrap().clone();
        assert!(one.pixels.shares_buffer(&recovered.pixels));
        assert_ne!(one.pixels, recovered.pixels);
        let (mut p, mut q) = (PreviewRenderer::default(), PreviewRenderer::default());
        let r = Recipe {
            highlights: -0.6,
            ..Default::default()
        };
        for (edge, region) in [(60, None), (0, Some([120, 100, 100, 80])), (0, None)] {
            let own = p
                .render(&apart, &r, edge, region, Cancel::new(&cancel))
                .unwrap();
            let shared = q
                .render(&one, &r, edge, region, Cancel::new(&cancel))
                .unwrap();
            assert_eq!(own.pixels, shared.pixels, "{edge} {region:?}");
        }
        assert!(q.pyramid.as_ref().unwrap().source().is_cpu(&recovered));
        assert!(
            one.pixels.shares_buffer(&recovered.pixels),
            "rendering copied the decode out"
        );
    }
    #[test]
    fn fit_uses_a_pyramid_level_and_never_reuses_another_photo() {
        let mut p = PreviewRenderer::default();
        let r = Recipe::default();
        let cancel = AtomicBool::new(false);
        let a = image(400, 300, 0.2);
        let fit = p.render(&a, &r, 60, None, Cancel::new(&cancel)).unwrap();
        assert_eq!((fit.width, fit.height), (60, 45));
        let source = p.pyramid.as_ref().unwrap().source().clone();
        assert!(source.is_cpu(a.recovered.get().unwrap()));
        assert_eq!(
            p.pyramid
                .as_mut()
                .unwrap()
                .level_for(a.recovered.get().unwrap(), 60.)
                .width,
            100
        );
        let b = image(400, 300, 0.6);
        let other = p.render(&b, &r, 60, None, Cancel::new(&cancel)).unwrap();
        assert_ne!(fit.pixels, other.pixels);
        assert!(*p.pyramid.as_ref().unwrap().source() != source);
        // Regions and full-size views always use the full image.
        let region = p
            .render(&a, &r, 0, Some([0, 0, 10, 10]), Cancel::new(&cancel))
            .unwrap();
        assert_eq!(region.width, 10);
        let full = p.render(&a, &r, 400, None, Cancel::new(&cancel)).unwrap();
        assert_eq!(
            full.pixels,
            quality::render(&a, &r.checked().unwrap(), 400, None, Cancel::NEVER)
                .unwrap()
                .pixels
        );
    }
    /// A textured photo with detail, local and spatial effects: the pyramid Fit stays
    /// close to the export render resized to the same size.
    #[test]
    fn fit_approximates_the_resized_export() {
        let (w, h) = (640, 424);
        let mut im = image(w, h, 0.);
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let (x, y) = ((i as u32 % w) as f32, (i as u32 / w) as f32);
            let v = 0.25 + 0.2 * (x * 0.05).sin() * (y * 0.031).cos() + 0.05 * (x * 0.9).sin();
            *p = [v * 1.1, v, v * 0.7 + x / w as f32 * 0.2];
        }
        let mut r = Recipe {
            sharpening: 0.8,
            exposure: 0.4,
            straighten: 2.,
            crop: [0.05, 0.1, 0.95, 0.9],
            ..Default::default()
        };
        r.effects.clarity = 0.4;
        r.effects.texture = 0.3;
        r.effects.vignette = -0.4;
        // No grain: the measured grain is noise of the full-resolution photo, whose
        // pixels the Fit and the resized export average differently (its strength at
        // each size is `effects::grain`'s).
        let cancel = AtomicBool::new(false);
        for edge in [100, 180, 300] {
            let expected =
                quality::render(&im, &r.checked().unwrap(), edge, None, Cancel::NEVER).unwrap();
            let fit = PreviewRenderer::default()
                .render(&im, &r, edge, None, Cancel::new(&cancel))
                .unwrap();
            assert_eq!((fit.width, fit.height), (expected.width, expected.height));
            let error = fit
                .pixels
                .iter()
                .flatten()
                .zip(expected.pixels.iter().flatten())
                .map(|(a, b)| (a - b).abs())
                .sum::<f32>()
                / (fit.pixels.len() * 3) as f32;
            // ~0.0132 at edge 100 (0.0083 without Clarity and 0.0038 with Clarity alone;
            // both Fit and export share one MapBase, and the 7 px sine ripple averages out
            // on the reduced pyramid before nonlinear Highlight Priority + Clarity, texture
            // and sharpening).
            assert!(error < 0.015, "edge {edge}: mean error {error}");
        }
    }
    /// A photo with fine detail, and its half-size decode: each pixel the mean of a
    /// 2 × 2 block, marked `fast` and keeping the photo's metadata, as
    /// `demosaic::half` makes it.
    fn photo_and_half(w: u32, h: u32) -> (CameraImage, CameraImage) {
        let mut full = image(w, h, 0.);
        for (i, p) in full.pixels.iter_mut().enumerate() {
            let (x, y) = ((i as u32 % w) as f32, (i as u32 / w) as f32);
            let v = 0.3 + 0.12 * (x * 0.21).sin() * (y * 0.17).cos() + 0.06 * (x * 0.09).sin();
            *p = [v * 1.1, v, v * 0.7];
        }
        let (hw, hh) = (w / 2, h / 2);
        let mut half = full.clone();
        (half.width, half.height, half.fast) = (hw, hh, true);
        half.pixels = (0..hw * hh)
            .map(|i| {
                let (x, y) = (2 * (i % hw), 2 * (i / hw));
                let at = |dx: u32, dy: u32| full.pixels[((y + dy) * w + x + dx) as usize];
                let [a, b, c, d] = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
                std::array::from_fn(|k| (a[k] + b[k] + c[k] + d[k]) / 4.)
            })
            .collect();
        (full, half)
    }
    fn mean_error(a: &Rendered, b: &Rendered) -> f32 {
        assert_eq!((a.width, a.height), (b.width, b.height));
        a.pixels
            .iter()
            .flatten()
            .zip(b.pixels.iter().flatten())
            .map(|(x, y)| (x - y).abs())
            .sum::<f32>()
            / (a.pixels.len() * 3) as f32
    }
    /// A half-size decode renders as its photo rendered whole and resized to the same
    /// size: sharpening is sized in the photo's pixels, not the reduced image's, so a
    /// Standard preview built from it sharpens as an export does.
    #[test]
    fn a_reduced_decode_sharpens_as_the_photo_resized() {
        let (w, h) = (640, 424);
        let (full, half) = photo_and_half(w, h);
        let recipe = Recipe {
            sharpening: 1.,
            sharpening_radius: 3.,
            ..Default::default()
        };
        let r = recipe.checked().unwrap();
        let expected = quality::render(&full, &r, w / 2, None, Cancel::NEVER).unwrap();
        let reduced = quality::render(&half, &r, w / 2, None, Cancel::NEVER).unwrap();
        let unsharpened = Recipe {
            sharpening: 0.,
            ..Default::default()
        };
        let unsharpened = unsharpened.checked().unwrap();
        let plain = quality::render(&half, &unsharpened, w / 2, None, Cancel::NEVER).unwrap();
        let error = mean_error(&reduced, &expected);
        // What sharpening adds to the photo resized: the error must be a small share of
        // it. Measured: 0.25 of it; sharpened at the full-size radius, 7.1 times it.
        let effect = mean_error(&plain, &expected);
        assert!(
            error < 0.35 * effect,
            "error {error} against sharpening's {effect}"
        );
    }
    /// The Fit of a half-size decode, from its pyramid as the Library's edited previews
    /// render it, sharpens as the photo's Fit does.
    #[test]
    fn a_reduced_decode_s_fit_sharpens_as_the_photo_s() {
        let (w, h) = (640, 424);
        let (full, half) = photo_and_half(w, h);
        let r = Recipe {
            sharpening: 1.,
            sharpening_radius: 3.,
            ..Default::default()
        };
        let unsharpened = Recipe {
            sharpening: 0.,
            ..r.clone()
        };
        let cancel = AtomicBool::new(false);
        let fit = |im: &CameraImage, r: &Recipe| {
            PreviewRenderer::default()
                .render(im, r, 200, None, Cancel::new(&cancel))
                .unwrap()
        };
        let expected = fit(&full, &r);
        let error = mean_error(&fit(&half, &r), &expected);
        let effect = mean_error(&fit(&half, &unsharpened), &expected);
        // Measured: 0.04 of it; sharpened at the full-size radius, 11 times it.
        assert!(
            error < 0.35 * effect,
            "error {error} against sharpening's {effect}"
        );
    }
    /// A half-size decode's grain is as strong as its photo's grain resized to the same
    /// size: drawn for the photo's pixels, not the reduced image's.
    #[test]
    fn a_reduced_decode_grains_as_the_photo_resized() {
        let (w, h) = (640, 424);
        let mut full = image(w, h, 0.);
        full.pixels.fill([0.18; 3]);
        let mut half = image(w / 2, h / 2, 0.);
        half.pixels.fill([0.18; 3]);
        (half.metadata.width, half.metadata.height, half.fast) = (w, h, true);
        let mut r = Recipe {
            sharpening: 0.,
            ..Default::default()
        };
        r.effects.grain = 0.6;
        r.effects.grain_size = 0.25;
        let checked = r.checked().unwrap();
        let spread = |im: &Rendered| {
            let n = im.pixels.len() as f32;
            let mean = im.pixels.iter().map(|p| p[1]).sum::<f32>() / n;
            (im.pixels.iter().map(|p| (p[1] - mean).powi(2)).sum::<f32>() / n).sqrt()
        };
        let expected = quality::render(&full, &checked, w / 2, None, Cancel::NEVER).unwrap();
        let reduced = quality::render(&half, &checked, w / 2, None, Cancel::NEVER).unwrap();
        // Measured: 1.12; drawn for the reduced image's own pixels, 2.4.
        let ratio = spread(&reduced) / spread(&expected);
        assert!((0.8..1.25).contains(&ratio), "grain strength ratio {ratio}");
    }
    /// A full-size decode whose metadata gives another size (a decoder's margins or
    /// turned sensor) renders exactly as before: only a reduced decode is scaled.
    #[test]
    fn a_full_decode_renders_at_its_own_scale_whatever_its_metadata_says() {
        let (full, _) = photo_and_half(320, 212);
        let mut other = full.clone();
        (other.metadata.width, other.metadata.height) = (640, 424);
        let mut r = Recipe {
            sharpening: 1.,
            sharpening_radius: 3.,
            ..Default::default()
        };
        r.effects.grain = 0.5;
        let checked = r.checked().unwrap();
        let r = &checked;
        let a = quality::render(&full, r, 0, None, Cancel::NEVER).unwrap();
        let b = quality::render(&other, r, 0, None, Cancel::NEVER).unwrap();
        assert_eq!(a.pixels, b.pixels);
    }
    fn hash(x: u32, y: u32, c: u32) -> f32 {
        let mut v =
            x.wrapping_mul(0x9e3779b9) ^ y.wrapping_mul(0x85ebca6b) ^ c.wrapping_mul(0xc2b2ae35);
        v ^= v >> 15;
        v = v.wrapping_mul(0x2c1b3c6d);
        v ^= v >> 12;
        (v as f32 / u32::MAX as f32) * 2. - 1.
    }
    /// A noisy photo, as a camera makes one: an RGGB mosaic of a grey flat, a colored
    /// flat and fine texture side by side, with shot noise whose spread grows with the
    /// square root of the signal, demosaiced bilinearly; and its half-size decode, each
    /// pixel a 2 × 2 block's red, mean green and blue, as `demosaic::half` makes it.
    fn noisy_photo(w: u32, h: u32, amplitude: f32) -> (CameraImage, CameraImage) {
        let colour = |x: u32, y: u32| match (x % 2, y % 2) {
            (0, 0) => 0,
            (1, 1) => 2,
            _ => 1,
        };
        let mosaic: Vec<f32> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let (fx, fy) = (x as f32, y as f32);
                let clean = match 3 * x / w {
                    0 => [0.18; 3],
                    1 => [0.25, 0.15, 0.08],
                    _ => {
                        let v = 0.25
                            + 0.08 * (fx * 0.6).sin() * (fy * 0.45).cos()
                            + 0.05 * (fx * 0.23 + fy * 0.11).sin();
                        [v * 1.1, v, v * 0.8]
                    }
                };
                let v = clean[colour(x, y)];
                v + amplitude * v.sqrt() * hash(x, y, 0)
            })
            .collect();
        let mut full = image(w, h, 0.);
        full.pixels = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let mut sum = [0.; 3];
                let mut n = [0.; 3];
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let (xx, yy) = (x as i32 + dx, y as i32 + dy);
                        if xx < 0 || yy < 0 || xx >= w as i32 || yy >= h as i32 {
                            continue;
                        }
                        let (xx, yy) = (xx as u32, yy as u32);
                        let c = colour(xx, yy);
                        if c == colour(x, y) && (dx, dy) != (0, 0) {
                            continue;
                        }
                        sum[c] += mosaic[(yy * w + xx) as usize];
                        n[c] += 1.;
                    }
                }
                std::array::from_fn(|c| sum[c] / n[c])
            })
            .collect();
        let (hw, hh) = (w / 2, h / 2);
        let mut half = full.clone();
        (half.width, half.height, half.fast) = (hw, hh, true);
        half.pixels = (0..hw * hh)
            .map(|i| {
                let (x, y) = (2 * (i % hw), 2 * (i / hw));
                let at = |dx: u32, dy: u32| mosaic[((y + dy) * w + x + dx) as usize];
                [at(0, 0), (at(1, 0) + at(0, 1)) / 2., at(1, 1)]
            })
            .collect();
        (full, half)
    }
    /// `full` reduced by area averaging to `w` × `h`, marked `fast` and keeping the
    /// photo's metadata, as a reduced decode is.
    fn reduce(full: &CameraImage, w: u32, h: u32) -> CameraImage {
        let (fw, fh) = (full.width as f32 / w as f32, full.height as f32 / h as f32);
        let mut out = full.clone();
        (out.width, out.height, out.fast) = (w, h, true);
        // Not the photo's highlight recovery, which a render of it may have cached.
        out.recovered = Default::default();
        let weights = |o: u32, f: f32, n: u32| -> Vec<(u32, f32)> {
            let (a, b) = (o as f32 * f, (o + 1) as f32 * f);
            (a.floor() as u32..(b.ceil() as u32).min(n))
                .map(|i| (i, (b.min(i as f32 + 1.) - a.max(i as f32)) / f))
                .filter(|(_, w)| *w > 0.)
                .collect()
        };
        out.pixels = (0..w * h)
            .map(|i| {
                let (ox, oy) = (i % w, i / w);
                let mut s = [0.; 3];
                for (y, wy) in weights(oy, fh, full.height) {
                    for (x, wx) in weights(ox, fw, full.width) {
                        let p = full.pixels[(y * full.width + x) as usize];
                        for c in 0..3 {
                            s[c] += p[c] * wx * wy;
                        }
                    }
                }
                s
            })
            .collect();
        out
    }
    /// The spread of `f` over the flat in columns `x0..x1` (shares of the width, rows
    /// 5–95%) of `im`, after averaging it in `block` × `block` blocks: the noise at
    /// scales of `block` output pixels and coarser.
    fn noise_at(im: &Rendered, x0: f32, x1: f32, block: u32, f: impl Fn([f32; 3]) -> f32) -> f32 {
        let (w, h) = (im.width as f32, im.height as f32);
        let (x0, x1) = ((x0 * w) as u32, (x1 * w) as u32);
        let (y0, y1) = ((0.05 * h) as u32, (0.95 * h) as u32);
        let values: Vec<f32> = (0..(y1 - y0) / block)
            .flat_map(|by| (0..(x1 - x0) / block).map(move |bx| (bx, by)))
            .map(|(bx, by)| {
                let mut sum = 0.;
                for y in 0..block {
                    for x in 0..block {
                        let (x, y) = (x0 + bx * block + x, y0 + by * block + y);
                        sum += f(im.pixels[(y * im.width + x) as usize]);
                    }
                }
                sum / (block * block) as f32
            })
            .collect();
        let n = values.len() as f32;
        let mean = values.iter().sum::<f32>() / n;
        (values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / n).sqrt()
    }
    /// The share of noise a reduced decode keeps in `small`'s render with `r`, over the
    /// share the photo `full` keeps rendered with `r` and resized to the same size, in
    /// the grey flat's luminance and red − green, the colored flat's blue − green and
    /// the texture's luminance, at scales of 1, 2, 4 and 8 output pixels; with the mean
    /// error of the two renders. Each share is of the same image's noise without noise
    /// reduction, which the reduction and the resize already change.
    fn noise_kept(full: &CameraImage, small: &CameraImage, r: &Recipe) -> ([[f32; 4]; 4], f32) {
        let r = r.checked().unwrap();
        let mut plain = (*r).clone();
        (plain.noise_luma, plain.noise_chroma) = (0., 0.);
        let plain = plain.checked().unwrap();
        let edge = small.width.max(small.height);
        let render =
            |im: &CameraImage, r| quality::render(im, r, edge, None, Cancel::NEVER).unwrap();
        let (got, expected) = (render(small, &r), render(full, &r));
        let (got_plain, expected_plain) = (render(small, &plain), render(full, &plain));
        type Measure = fn([f32; 3]) -> f32;
        let luma: Measure = |p| p[0] + 2. * p[1] + p[2];
        let regions: [(Measure, f32, f32); 4] = [
            (luma, 0.03, 0.30),
            (|p| p[0] - p[1], 0.03, 0.30),
            (|p| p[2] - p[1], 0.36, 0.63),
            (luma, 0.70, 0.97),
        ];
        let kept = regions.map(|(f, x0, x1)| {
            [1, 2, 4, 8].map(|b| {
                let share = |im, plain| noise_at(im, x0, x1, b, f) / noise_at(plain, x0, x1, b, f);
                share(&got, &got_plain) / share(&expected, &expected_plain)
            })
        });
        (kept, mean_error(&got, &expected))
    }
    /// A reduced decode's luminance and color noise reduction act on the photo's
    /// scales: each keeps about the share of the noise at each scale that the photo,
    /// denoised and resized, keeps. A half-size decode (from the mosaic, as
    /// `demosaic::half` makes it) and the photo reduced to 0.43 by area, a scale
    /// that isn't a whole level, are checked.
    #[test]
    fn a_reduced_decode_reduces_noise_as_the_photo_resized() {
        let (w, h) = (1024, 640);
        let (full, half) = noisy_photo(w, h, 0.06);
        let reduced = reduce(&full, 440, 275);
        // Name, luminance Amount, Detail and Contrast, color Amount, Detail and
        // Smoothness, and for the half-size decode and the reduced one the worst
        // |ln| of the shares kept, measured, and the mean error, measured. Before
        // their bands were the photo's (in their own pixels, five luminance and five
        // color levels whatever the scale) the worst |ln| were: 0.02 0.01, 0.56 0.46,
        // 0.22 0.21, 1.02 0.58, 0.47 0.32 and 0.35 0.29, and the mean errors 0.0087
        // 0.0025, 0.0082 0.0022, 0.0081 0.0019, 0.0037 0.0023, 0.0034 0.0021 and
        // 0.0037 0.0025. At scales of 2 output pixels and more, every case is closer
        // than it was but two reduced to 0.43, a little further: color 10 (0.43
        // against 0.40) and color 25 with Detail and Smoothness 80 (0.25 against
        // 0.20). The reduced decode's coarsest level straddles the photo's last, and
        // is filtered for the 0.78 of it before the photo's residual (whole, those two
        // were 0.42 and 0.17, and luminance 75 0.10). At 1 pixel the decode also holds
        // noise from the photo's finer scales (neither is filtered before it is
        // reduced), which no threshold of the photo's at its scale takes out as the
        // photo's finest level does. Mean error is mostly the noise left: it falls
        // with any extra reduction, so it is only held, not compared.
        type Case = (&'static str, [f32; 6], [f32; 2], [f32; 2]);
        let cases: [Case; 6] = [
            (
                "luminance 25",
                [0.25, 0.5, 0., 0., 0.5, 0.5],
                [0.08, 0.08],
                [0.0087, 0.0025],
            ),
            (
                "luminance 50, Detail 20, Contrast 50",
                [0.5, 0.2, 0.5, 0., 0.5, 0.5],
                [0.39, 0.34],
                [0.0085, 0.0022],
            ),
            (
                "luminance 75",
                [0.75, 0.5, 0., 0., 0.5, 0.5],
                [0.11, 0.12],
                [0.0081, 0.0019],
            ),
            (
                "color 10",
                [0., 0.5, 0., 0.1, 0.5, 0.5],
                [0.61, 0.71],
                [0.0049, 0.0025],
            ),
            (
                "color 25",
                [0., 0.5, 0., 0.25, 0.5, 0.5],
                [0.28, 0.20],
                [0.0034, 0.0020],
            ),
            (
                "color 25, Detail 80, Smoothness 80",
                [0., 0.5, 0., 0.25, 0.8, 0.8],
                [0.37, 0.45],
                [0.0038, 0.0022],
            ),
        ];
        for (name, [l, ld, lc, c, cd, cs], worst, error) in cases {
            let mut r = Recipe {
                sharpening: 0.,
                noise_luma: l,
                noise_chroma: c,
                ..Default::default()
            };
            r.effects.luma_detail = ld;
            r.effects.luma_contrast = lc;
            r.effects.chroma_detail = cd;
            r.effects.chroma_smoothness = cs;
            for (k, small) in [&half, &reduced].into_iter().enumerate() {
                let (kept, e) = noise_kept(&full, small, &r);
                let off = kept
                    .as_flattened()
                    .iter()
                    .map(|k| k.ln().abs())
                    .fold(0., f32::max);
                // About 1.4 times the measured values, and at least 0.05 for the shares.
                let bound = (worst[k] * 1.4).max(0.05);
                assert!(
                    off < bound,
                    "{name}, {k}: shares kept {kept:.2?}, worst |ln| {off}"
                );
                assert!(e < error[k] * 1.4, "{name}, {k}: mean error {e}");
                // The texture keeps its detail: within 10% at every scale for color
                // NR and at 4–8 px scales for luminance NR (up to 20% at 1–2 px where
                // luminance NR softens fine noisy texture on full-res photos more than
                // on a reduced decode).
                let texture_limit = if l == 0. { 0.1 } else { 0.2 };
                assert!(
                    kept[3].iter().all(|k| (k - 1.).abs() < texture_limit)
                        && kept[3][2..].iter().all(|k| (k - 1.).abs() < 0.1),
                    "{name}, {k}: texture {kept:.2?}"
                );
            }
        }
    }
    fn mean_difference(a: &[[f32; 3]], b: &[[f32; 3]]) -> f32 {
        let sum: f32 = a
            .iter()
            .flatten()
            .zip(b.iter().flatten())
            .map(|(x, y)| (x - y).abs())
            .sum();
        sum / (a.len() * 3) as f32
    }
    /// A reduced decode's noise reduction changes continuously with its scale: the
    /// half-size decode of a photo 1003 to 1043 pixels wide, in steps of 5 (offsets
    /// 0.97 to 1.03), changes by about as much at every step, including the one
    /// across offset 1, where its coarsest level stops straddling the photo's last.
    /// A level only partly within the photo's filtered levels is filtered in
    /// proportion. Measured: the largest step 1.14 times the median, and 0.055% of
    /// what noise reduction changes. Filtered whole or not at all, the step across
    /// offset 1 was 1.3 to 2.1% of it: 44 and 88 times the median step for color,
    /// where luminance otherwise does not change at all; snapping the offset to 1
    /// within 0.02 only moved it to the step across 0.98.
    #[test]
    fn a_reduced_decode_s_noise_reduction_changes_continuously_with_its_scale() {
        let (_, half) = noisy_photo(1024, 640, 0.06);
        for (luma, chroma) in [(0.5, 0.), (0., 0.25), (0.6, 0.4)] {
            let r = Recipe {
                noise_luma: luma,
                noise_chroma: chroma,
                ..Default::default()
            };
            let r = r.checked().unwrap();
            let denoised: Vec<_> = [1003, 1008, 1013, 1018, 1023, 1028, 1033, 1038, 1043]
                .map(|width| {
                    let mut im = half.clone();
                    im.metadata.width = width;
                    quality::denoised_camera(&im, &r, None, Cancel::NEVER)
                        .unwrap()
                        .pixels
                        .clone()
                })
                .into();
            let steps: Vec<f32> = denoised
                .windows(2)
                .map(|w| mean_difference(&w[0], &w[1]))
                .collect();
            let effect = mean_difference(&denoised[2], &half.pixels);
            let mut sorted = steps.clone();
            sorted.sort_by(f32::total_cmp);
            let (median, most) = (sorted[sorted.len() / 2], sorted[sorted.len() - 1]);
            // About 2.6 times the measured spread, and as much again where the steps
            // are next to nothing. Because per-band suppression strengths interpolate
            // smoothly across levels, each 0.007-octave width step moves luminance NR
            // by ~0.22% of its total effect, still far below the 1.3–2.1% jump of
            // unfiltered straddling levels.
            assert!(
                most < 3. * median.max(1e-5 * effect),
                "{luma} {chroma}: steps {steps:?}"
            );
            assert!(
                most < 3e-3 * effect,
                "{luma} {chroma}: steps {steps:?} of {effect}"
            );
        }
    }
    /// A half-size decode of a photo with an odd side, a pixel more than half of it
    /// (`demosaic::half` rounds up), denoises almost as one of the even photo.
    /// Measured: 0.03% of what noise reduction changes; filtering the straddling
    /// level whole, as the photo's last, it was 2%.
    #[test]
    fn an_odd_photo_s_half_decode_denoises_as_an_even_one_s() {
        let (_, even) = noisy_photo(512, 320, 0.06);
        let mut odd = even.clone();
        (odd.metadata.width, odd.metadata.height) = (511, 319);
        let r = Recipe {
            noise_luma: 0.5,
            noise_chroma: 0.25,
            ..Default::default()
        };
        let r = r.checked().unwrap();
        let denoised = |im: &CameraImage| {
            quality::denoised_camera(im, &r, None, Cancel::NEVER)
                .unwrap()
                .pixels
                .clone()
        };
        let (a, b) = (denoised(&even), denoised(&odd));
        let (difference, effect) = (mean_difference(&a, &b), mean_difference(&a, &even.pixels));
        assert!(difference < 4e-4 * effect, "{difference} of {effect}");
    }
    /// A full decode whose metadata gives another size denoises as one whose metadata
    /// gives its own: only a reduced decode's bands are the photo's. (That a full
    /// decode denoises bit for bit as before this was checked against the earlier
    /// build when it was made.)
    #[test]
    fn a_full_decode_denoises_at_its_own_scale_whatever_its_metadata_says() {
        let (full, _) = noisy_photo(320, 200, 0.06);
        let mut other = full.clone();
        (other.metadata.width, other.metadata.height) = (640, 400);
        let mut r = Recipe {
            noise_luma: 0.6,
            noise_chroma: 0.4,
            ..Default::default()
        };
        r.effects.luma_detail = 0.3;
        r.effects.luma_contrast = 0.4;
        let checked = r.checked().unwrap();
        let a = quality::render(&full, &checked, 0, None, Cancel::NEVER).unwrap();
        let b = quality::render(&other, &checked, 0, None, Cancel::NEVER).unwrap();
        assert_eq!(a.pixels, b.pixels);
    }
    /// Every edit, including ones that change only cached stages, must render exactly
    /// as a renderer without cached state would.
    #[test]
    fn cached_stages_never_serve_a_stale_result() {
        let (w, h) = (300, 200);
        let mut im = image(w, h, 0.);
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let (x, y) = ((i as u32 % w) as f32, (i as u32 / w) as f32);
            let v = 0.3 + 0.2 * (x * 0.07).sin() * (y * 0.05).cos();
            *p = [v * 1.2, v, v * 0.6];
        }
        let cancel = AtomicBool::new(false);
        let mut warm = PreviewRenderer::default();
        let mut r = Recipe {
            shadows: 0.3,
            ..Default::default()
        };
        r.effects.clarity = 0.3;
        let edits: [&dyn Fn(&mut Recipe); 20] = [
            &|_| {},
            &|r| r.exposure = 0.5,
            &|r| r.effects.clarity = -0.2,
            &|r| r.effects.texture = 0.4,
            &|r| r.wb[0] = 1.3,
            &|r| r.crop = [0.1, 0., 0.9, 1.],
            &|r| r.noise_luma = 0.4,
            &|r| r.effects.luma_detail = 0.9,
            &|r| r.effects.luma_contrast = 0.7,
            &|r| r.noise_luma = 0.,
            &|r| r.noise_luma = 0.6,
            &|r| r.contrast = 0.3,
            &|r| r.whites = 0.6,
            &|r| r.blacks = -0.4,
            &|r| r.highlights = -0.5,
            &|r| r.effects.dehaze = 0.4,
            &|r| r.effects.calibration[2] = [0.2, -0.1],
            &|r| r.profile_amount = 0.5,
            &|r| {
                use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
                r.masks.push(MaskGroup {
                    components: vec![MaskComponent::new(MaskShape::Linear {
                        from: [0.4, 0.5],
                        to: [0.6, 0.5],
                    })],
                    adjust: LocalAdjust {
                        exposure: 0.5,
                        shadows: 0.3,
                        ..Default::default()
                    },
                    ..Default::default()
                });
            },
            &|r| r.masks[0].adjust.whites = 0.4,
        ];
        for edit in edits {
            edit(&mut r);
            for (edge, region) in [(80, None), (0, Some([20, 30, 50, 40])), (150, None)] {
                let cached = warm
                    .render(&im, &r, edge, region, Cancel::new(&cancel))
                    .unwrap();
                let fresh = PreviewRenderer::default()
                    .render(&im, &r, edge, region, Cancel::new(&cancel))
                    .unwrap();
                assert_eq!(cached.pixels, fresh.pixels, "{r:?} {edge} {region:?}");
            }
        }
        // The stage cache filled up to its entry limit across the edits.
        assert_eq!(warm.cache.samples.len(), 4);
    }
    /// The scene tone stage's measures are kept per measurement copy and the settings
    /// they read: white balance, temperature, the profile and calibration measure the
    /// photo again; Exposure and the tone sliders reuse the measures, and Dehaze reuses
    /// the haze measured with them. Cached renders match fresh ones either way.
    #[test]
    fn photo_measures_are_kept_until_their_settings_change() {
        let (w, h) = (300, 200);
        let mut im = image(w, h, 0.);
        im.metadata.cam_xyz = [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.52],
        ];
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let (x, y) = ((i as u32 % w) as f32, (i as u32 / w) as f32);
            let v = 0.02 + 0.6 * (x / w as f32) * (0.6 + 0.4 * (y * 0.05).cos());
            *p = [v * 1.3, v, v * 0.5 + 0.05 * (x * 0.1).sin().abs()];
        }
        // Whites, Blacks and Dehaze follow the measures, so stale ones would show.
        let mut base = Recipe {
            profile: Some(Arc::new(
                crate::camera_profiles::CameraProfile::creative_for_test(&im.metadata),
            )),
            whites: 0.5,
            blacks: -0.4,
            ..Default::default()
        };
        base.effects.dehaze = 0.3;
        let metadata = im.metadata.clone();
        // (edit, measures again, the measures change)
        type Case<'a> = (&'a str, &'a dyn Fn(&mut Recipe), bool, bool);
        let cases: [Case; 11] = [
            ("exposure", &|r| r.exposure = 0.7, false, false),
            ("more dehaze", &|r| r.effects.dehaze = 0.8, false, false),
            ("whites", &|r| r.whites = 0.8, false, false),
            ("shadows", &|r| r.shadows = 0.4, false, false),
            ("blacks", &|r| r.blacks = -0.7, false, false),
            ("dehaze", &|r| r.effects.dehaze = -0.3, false, false),
            // A mask's positive Dehaze adds to the recipe's and reads the same haze.
            (
                "mask dehaze",
                &|r| {
                    let mut mask = crate::model::masks::MaskGroup {
                        components: vec![crate::model::masks::MaskComponent::new(
                            crate::model::masks::MaskShape::Linear {
                                from: [0.2, 0.5],
                                to: [0.8, 0.5],
                            },
                        )],
                        ..Default::default()
                    };
                    mask.adjust.dehaze = 0.5;
                    r.masks.push(mask);
                },
                false,
                false,
            ),
            ("white balance", &|r| r.wb = [1.4, 1., 0.7], true, true),
            // As the Temperature slider sets it: with the white balance it maps to.
            (
                "temperature",
                &|r| {
                    r.temperature = 3500.;
                    r.update_wb(&metadata);
                },
                true,
                true,
            ),
            (
                "calibration",
                &|r| r.effects.calibration[0] = [0.5, 0.4],
                true,
                true,
            ),
            // The look's strength leaves the measures, but the key keeps the profile
            // whole: measured again.
            ("profile amount", &|r| r.profile_amount = 0.5, true, false),
        ];
        let cancel = AtomicBool::new(false);
        for (name, edit, again, changed) in cases {
            let mut warm = PreviewRenderer::default();
            let mut r = base.clone();
            let check = |warm: &mut PreviewRenderer, r: &Recipe| {
                for (edge, region) in [(80, None), (0, Some([20, 30, 50, 40])), (150, None)] {
                    let cached = warm
                        .render(&im, r, edge, region, Cancel::new(&cancel))
                        .unwrap();
                    let fresh = PreviewRenderer::default()
                        .render(&im, r, edge, region, Cancel::new(&cancel))
                        .unwrap();
                    assert_eq!(cached.pixels, fresh.pixels, "{name} {edge} {region:?}");
                }
            };
            check(&mut warm, &r);
            // Fit and 100% regions share one measure.
            assert_eq!(warm.cache.measures.lock().unwrap().len(), 1, "{name}");
            let rendered_haze = warm
                .cache
                .measures
                .lock()
                .unwrap()
                .values()
                .next()
                .unwrap()
                .haze
                .get()
                .cloned();
            edit(&mut r);
            check(&mut warm, &r);
            let measures = warm.cache.measures.lock().unwrap();
            assert_eq!(measures.len(), 1 + again as usize, "{name}");
            // The haze is measured with the measures it was kept with, once.
            let first = measures.values().last().unwrap();
            let haze = first.haze.get().expect("positive Dehaze measures the haze");
            if !again {
                assert!(
                    Arc::ptr_eq(haze, rendered_haze.as_ref().unwrap()),
                    "{name}: measured the haze again"
                );
            }
            let values: Vec<_> = measures.values().map(|m| m.measures).collect();
            assert_eq!(
                values.first() != values.last(),
                changed,
                "{name}: {values:?}"
            );
        }
    }
    /// The Contrast pivot is kept with the measures by Dehaze, and the
    /// Shadows/Highlights map's base by Exposure: the Basic sliders, Clarity and masks
    /// reuse them, and every cached render matches a fresh one.
    #[test]
    fn the_pivot_and_map_are_kept_until_their_settings_change() {
        let (w, h) = (300, 200);
        let mut im = image(w, h, 0.);
        im.metadata.cam_xyz = [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.52],
        ];
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let (x, y) = ((i as u32 % w) as f32, (i as u32 / w) as f32);
            let v = 0.02 + 0.6 * (x / w as f32) * (0.6 + 0.4 * (y * 0.05).cos());
            *p = [v * 1.3, v, v * 0.5 + 0.05 * (x * 0.1).sin().abs()];
        }
        let mut base = Recipe {
            profile: Some(Arc::new(
                crate::camera_profiles::CameraProfile::creative_for_test(&im.metadata),
            )),
            contrast: 0.4,
            shadows: 0.3,
            highlights: -0.4,
            ..Default::default()
        };
        base.effects.dehaze = 0.3;
        // A raw photo's Contrast pivot is measured once inside `PhotoMeasures` (from the
        // signed scene input, invariant to Dehaze), so `measured.kept()[0]` stays 0 while
        // `measured.kept()[1]` tracks map bases per Exposure.
        type Case<'a> = (&'a str, &'a dyn Fn(&mut Recipe), [usize; 2]);
        let cases: [Case; 9] = [
            ("contrast", &|r| r.contrast = -0.6, [0, 1]),
            ("shadows", &|r| r.shadows = 0.7, [0, 1]),
            ("negative shadows", &|r| r.shadows = -0.5, [0, 1]),
            ("highlights", &|r| r.highlights = 0.2, [0, 1]),
            ("whites", &|r| r.whites = 0.5, [0, 1]),
            ("clarity", &|r| r.effects.clarity = 0.4, [0, 1]),
            (
                "mask shadows",
                &|r| {
                    let mut mask = crate::model::masks::MaskGroup {
                        components: vec![crate::model::masks::MaskComponent::new(
                            crate::model::masks::MaskShape::Linear {
                                from: [0.2, 0.5],
                                to: [0.8, 0.5],
                            },
                        )],
                        ..Default::default()
                    };
                    mask.adjust.shadows = 0.5;
                    mask.adjust.clarity = -0.3;
                    r.masks.push(mask);
                },
                [0, 1],
            ),
            ("exposure", &|r| r.exposure = 0.6, [0, 2]),
            ("dehaze", &|r| r.effects.dehaze = 0.7, [0, 1]),
        ];
        let cancel = AtomicBool::new(false);
        for (name, edit, kept) in cases {
            let mut warm = PreviewRenderer::default();
            let mut r = base.clone();
            let check = |warm: &mut PreviewRenderer, r: &Recipe| {
                for (edge, region) in [(80, None), (0, Some([20, 30, 50, 40])), (150, None)] {
                    let cached = warm
                        .render(&im, r, edge, region, Cancel::new(&cancel))
                        .unwrap();
                    let fresh = PreviewRenderer::default()
                        .render(&im, r, edge, region, Cancel::new(&cancel))
                        .unwrap();
                    assert_eq!(cached.pixels, fresh.pixels, "{name} {edge} {region:?}");
                }
            };
            check(&mut warm, &r);
            edit(&mut r);
            check(&mut warm, &r);
            let measures = warm.cache.measures.lock().unwrap();
            assert_eq!(measures.len(), 1, "{name}");
            let measured = measures.values().next().unwrap();
            assert_eq!(measured.kept(), kept, "{name}");
        }
    }
    #[test]
    fn mask_shadows_reduce_the_photo_once() {
        use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
        let (w, h) = (300, 200);
        let mut im = image(w, h, 0.);
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let v = 0.1 + 0.3 * (i as u32 % w) as f32 / w as f32;
            *p = [v * 1.2, v, v * 0.6];
        }
        let cancel = AtomicBool::new(false);
        let mut warm = PreviewRenderer::default();
        let mut r = Recipe {
            ..Default::default()
        };
        let mut mask = MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.2, 0.5],
                to: [0.8, 0.5],
            })],
            ..Default::default()
        };
        mask.adjust.shadows = 0.5;
        r.masks.push(mask);
        for exposure in [0., 0.3] {
            r.exposure = exposure;
            let cached = warm
                .render(&im, &r, 150, None, Cancel::new(&cancel))
                .unwrap();
            let fresh = PreviewRenderer::default()
                .render(&im, &r, 150, None, Cancel::new(&cancel))
                .unwrap();
            assert_eq!(cached.pixels, fresh.pixels);
        }
        // Exposure comes after the map's input: one reduction serves both renders.
        assert_eq!(warm.cache.measured.len(), 1);
    }
    /// Spot removal renders the same in Fit, 100% regions and exports, and edits to
    /// it patch the cached pyramid correctly.
    #[test]
    fn retouch_agrees_between_fit_regions_and_export() {
        use crate::model::retouch::{RetouchMode, RetouchOp, RetouchShape};
        let (w, h) = (640, 424);
        let mut im = image(w, h, 0.);
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let (x, y) = ((i as u32 % w) as f32, (i as u32 / w) as f32);
            let v = 0.25 + 0.15 * (x * 0.05).sin() * (y * 0.031).cos() + x / w as f32 * 0.2;
            let dust = (x - 300.).hypot(y - 200.) < 8.;
            *p = if dust {
                [0.02; 3]
            } else {
                [v * 1.1, v, v * 0.7]
            };
        }
        let spot = |mode, center: [f32; 2], offset: [f32; 2]| RetouchOp {
            mode,
            shape: RetouchShape::Spot {
                center,
                radius: 15. / 640.,
            },
            feather: 0.4,
            opacity: 1.,
            offset,
            patch: None,
        };
        let mut r = Recipe {
            sharpening: 0.5,
            straighten: 1.5,
            ..Default::default()
        };
        r.retouch = vec![
            spot(
                RetouchMode::Heal,
                [300.5 / 640., 200.5 / 424.],
                [0.08, 0.02],
            ),
            spot(RetouchMode::Clone, [0.2, 0.7], [0.1, -0.1]),
        ];
        let cancel = AtomicBool::new(false);
        let mut warm = PreviewRenderer::default();
        for edit in 0..3 {
            match edit {
                1 => r.retouch[1].offset[0] += 0.05,
                2 => {
                    r.retouch.remove(0);
                }
                _ => {}
            }
            let expected =
                quality::render(&im, &r.checked().unwrap(), 200, None, Cancel::NEVER).unwrap();
            let fit = warm
                .render(&im, &r, 200, None, Cancel::new(&cancel))
                .unwrap();
            let fresh = PreviewRenderer::default()
                .render(&im, &r, 200, None, Cancel::new(&cancel))
                .unwrap();
            assert_eq!(fit.pixels, fresh.pixels, "edit {edit}: stale pyramid");
            let error = fit
                .pixels
                .iter()
                .flatten()
                .zip(expected.pixels.iter().flatten())
                .map(|(a, b)| (a - b).abs())
                .sum::<f32>()
                / (fit.pixels.len() * 3) as f32;
            assert!(error < 0.01, "edit {edit}: mean error {error}");
            let region = [260, 160, 90, 80];
            let tile = warm
                .render(&im, &r, 0, Some(region), Cancel::new(&cancel))
                .unwrap();
            let full = quality::render(&im, &r.checked().unwrap(), 0, Some(region), Cancel::NEVER)
                .unwrap();
            assert_eq!(tile.pixels, full.pixels);
        }
        // The healed dust is gone from the export.
        r.retouch = vec![spot(
            RetouchMode::Heal,
            [300.5 / 640., 200.5 / 424.],
            [0.08, 0.02],
        )];
        r.straighten = 0.;
        let healed = quality::render(
            &im,
            &r.checked().unwrap(),
            0,
            Some([300, 200, 1, 1]),
            Cancel::NEVER,
        )
        .unwrap();
        let dusty = quality::render(
            &im,
            &Recipe::default().checked().unwrap(),
            0,
            Some([300, 200, 1, 1]),
            Cancel::NEVER,
        )
        .unwrap();
        assert!(healed.pixels[0][1] > dusty.pixels[0][1] + 0.2);
    }
    /// A local repair does not move the whole photo's darkest level
    /// (`PhotoMeasures::dark`, which the default black follows): a red eye correction
    /// darkening a pupil and spot removal healing a dark speck leave it as without
    /// them, in Fit and 100% regions alike, while the minimum (Blacks') sees them.
    #[test]
    fn retouching_leaves_the_photos_darkest_level() {
        use crate::model::{
            red_eye::RedEyeOp,
            retouch::{RetouchMode, RetouchOp, RetouchShape},
        };
        let (w, h) = (480, 320);
        let spot = [300., 120.];
        // A spot of `color` 12 pixels across at `spot` (0.3% of the photo, more than
        // the percentile) on a lighter background.
        let photo = |color: [f32; 3]| {
            let mut im = image(w, h, 0.);
            for (i, p) in im.pixels.iter_mut().enumerate() {
                let (x, y) = ((i as u32 % w) as f32, (i as u32 / w) as f32);
                *p = if (x - spot[0]).hypot(y - spot[1]) < 12. {
                    color
                } else {
                    [0.5, 0.33, 0.25]
                };
            }
            im
        };
        let cancel = AtomicBool::new(false);
        let measures = |im: &CameraImage, r: &Recipe| {
            let mut warm = PreviewRenderer::default();
            warm.render(im, r, 150, None, Cancel::new(&cancel)).unwrap();
            warm.render(im, r, 0, Some([40, 30, 60, 50]), Cancel::new(&cancel))
                .unwrap();
            let cached = warm.cache.measures.lock().unwrap();
            assert_eq!(cached.len(), 1, "Fit and regions share the measures");
            cached.values().next().unwrap().measures
        };
        let frame = crate::model::image_frame::ImageFrame::new(&image(w, h, 0.));
        let eye = photo([0.6, 0.03, 0.03]);
        let fixed = Recipe {
            red_eye: vec![RedEyeOp {
                kind: Default::default(),
                center: frame.to_image(spot[0], spot[1]),
                radius: [12. / 480.; 2],
                correlation: 0.,
                pupil_size: 0.5,
                darken: 1.,
            }]
            .into(),
            ..Default::default()
        };
        let speck = photo([0.02; 3]);
        let healed = Recipe {
            retouch: vec![RetouchOp {
                mode: RetouchMode::Heal,
                shape: RetouchShape::Spot {
                    center: frame.to_image(spot[0], spot[1]),
                    radius: 20. / 480.,
                },
                feather: 0.4,
                opacity: 1.,
                offset: [-0.2, 0.2],
                patch: None,
            }],
            ..Default::default()
        };
        for (name, im, r) in [("red eye", &eye, &fixed), ("spot", &speck, &healed)] {
            let (plain, retouched) = (measures(im, &Recipe::default()), measures(im, r));
            assert!(
                (retouched.min - plain.min).abs() > 0.5,
                "{name}: the repair changes the photo ({} {})",
                retouched.min,
                plain.min
            );
            assert_eq!(retouched.dark, plain.dark, "{name}");
        }
    }
    /// A red eye correction stays on its eye through crop, straightening, rotation and
    /// flips, and renders the same in Fit, regions and exports.
    #[test]
    fn red_eye_follows_geometry_and_agrees_between_previews_and_export() {
        use crate::{develop::ViewMapping, model::red_eye::RedEyeOp};
        let (w, h) = (480, 320);
        let mut im = image(w, h, 0.);
        let eye = [300., 120.];
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let (x, y) = ((i as u32 % w) as f32, (i as u32 / w) as f32);
            *p = if (x - eye[0]).hypot(y - eye[1]) < 12. {
                [0.6, 0.03, 0.03]
            } else {
                [0.5, 0.33, 0.25]
            };
        }
        let frame = crate::model::image_frame::ImageFrame::new(&im);
        let op = RedEyeOp {
            kind: Default::default(),
            center: frame.to_image(eye[0], eye[1]),
            radius: [12. / 480.; 2],
            correlation: 0.,
            pupil_size: 0.5,
            darken: 0.5,
        };
        let cancel = AtomicBool::new(false);
        let mut warm = PreviewRenderer::default();
        for (rotation, flip_x, straighten, crop) in [
            (0, false, 0., [0., 0., 1., 1.]),
            (1, false, 4., [0.3, 0.1, 0.95, 0.8]),
            (3, true, -6., [0.4, 0., 1., 0.7]),
        ] {
            let mut r = Recipe {
                rotation,
                flip_x,
                straighten,
                crop,
                ..Default::default()
            };
            let at = |r: &Recipe| {
                let full =
                    quality::render(&im, &r.checked().unwrap(), 0, None, Cancel::NEVER).unwrap();
                let [u, v] = ViewMapping::new(&im, r).to_view(op.center);
                let (x, y) = (
                    (u * full.width as f32) as usize,
                    (v * full.height as f32) as usize,
                );
                full.pixels[y * full.width as usize + x]
            };
            let red = at(&r);
            r.red_eye = vec![op.clone()].into();
            let fixed = at(&r);
            assert!(red[0] > 3. * red[1], "{rotation}: red before {red:?}");
            assert!(
                fixed[0] < 1.3 * fixed[1] && fixed[0] < 0.5 * red[0],
                "{rotation}: {fixed:?} from {red:?}"
            );
            let fit = warm
                .render(&im, &r, 150, None, Cancel::new(&cancel))
                .unwrap();
            let fresh = PreviewRenderer::default()
                .render(&im, &r, 150, None, Cancel::new(&cancel))
                .unwrap();
            assert_eq!(fit.pixels, fresh.pixels, "{rotation}: stale pyramid");
            let region = [40, 30, 60, 50];
            let tile = warm
                .render(&im, &r, 0, Some(region), Cancel::new(&cancel))
                .unwrap();
            let full = quality::render(&im, &r.checked().unwrap(), 0, Some(region), Cancel::NEVER)
                .unwrap();
            assert_eq!(tile.pixels, full.pixels);
        }
    }
    /// Mask edits (sliders, shapes, ranges, visibility) never reuse stale weights.
    #[test]
    fn cached_mask_weights_follow_every_edit() {
        use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
        let (w, h) = (300, 200);
        let mut im = image(w, h, 0.);
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let (x, y) = ((i as u32 % w) as f32, (i as u32 / w) as f32);
            let v = 0.3 + 0.2 * (x * 0.07).sin() * (y * 0.05).cos();
            *p = [v * 1.2, v, v * 0.6];
        }
        let cancel = AtomicBool::new(false);
        let mut warm = PreviewRenderer::default();
        let mut r = Recipe::default();
        r.masks.push(MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.2, 0.5],
                to: [0.6, 0.5],
            })],
            adjust: LocalAdjust {
                exposure: 0.7,
                ..Default::default()
            },
            ..Default::default()
        });
        let edits: [&dyn Fn(&mut Recipe); 7] = [
            &|_| {},
            &|r| r.masks[0].adjust.exposure = -0.5,
            &|r| r.masks[0].adjust.contrast = 0.4,
            &|r| {
                r.masks[0].components[0].shape = MaskShape::Radial {
                    center: [0.5, 0.5],
                    radii: [0.2, 0.1],
                    angle: 20.,
                    feather: 0.3,
                }
            },
            &|r| {
                r.masks[0].components.push(MaskComponent {
                    op: crate::model::masks::MaskOp::Intersect,
                    ..MaskComponent::new(MaskShape::LuminanceRange {
                        low: 0.3,
                        high: 1.,
                        falloff: [0.1, 0.],
                    })
                })
            },
            &|r| r.exposure = 0.4,
            &|r| r.masks[0].hidden = true,
        ];
        for edit in edits {
            edit(&mut r);
            for (edge, region) in [(80, None), (0, Some([20, 30, 50, 40]))] {
                let cached = warm
                    .render(&im, &r, edge, region, Cancel::new(&cancel))
                    .unwrap();
                let fresh = PreviewRenderer::default()
                    .render(&im, &r, edge, region, Cancel::new(&cancel))
                    .unwrap();
                assert_eq!(cached.pixels, fresh.pixels, "{:?} {edge}", r.masks);
            }
        }
    }
    #[test]
    fn region_preview_is_a_half_resolution_region() {
        let (w, h) = (400, 300);
        let mut im = image(w, h, 0.);
        for (i, p) in im.pixels.iter_mut().enumerate() {
            let (x, y) = ((i as u32 % w) as f32, (i as u32 / w) as f32);
            let v = 0.3 + 0.2 * (x * 0.04).sin() * (y * 0.03).cos();
            *p = [v * 1.2, v, v * 0.6];
        }
        let cancel = AtomicBool::new(false);
        let mut r = Recipe::default();
        r.effects.clarity = 0.3;
        let mut p = PreviewRenderer::default();
        let region = [101, 80, 120, 90];
        let preview = p
            .render_region_preview(&im, &r, region, Cancel::new(&cancel))
            .unwrap();
        assert_eq!((preview.width, preview.height), (60, 45));
        let full = p
            .render(&im, &r, 0, Some(region), Cancel::new(&cancel))
            .unwrap();
        let mut error = 0.;
        for y in 0..45 {
            for x in 0..60 {
                let a = preview.pixels[y * 60 + x];
                let b = full.pixels[2 * y * 120 + 2 * x];
                error += (0..3).map(|c| (a[c] - b[c]).abs()).sum::<f32>();
            }
        }
        let error = error / (60. * 45. * 3.);
        assert!(error < 0.02, "mean error {error}");
    }

    /// A 100% region draft must sample the exact normalized rectangle the viewport
    /// stretches it over, without shifting by `(x % (1 << k))` or stretching when
    /// `region` or `full` dimensions are not multiples of `1 << k`.
    #[test]
    fn region_preview_aligns_sharp_edges_without_shift() {
        // Measure the 50%-crossing position of a step edge in full-resolution region pixels,
        // linearized so sRGB gamma does not bias a linear 2×2 box average's midpoint.
        let linear = |v: f32| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let crossing = |vals: &[f32], full_len: u32| -> f32 {
            let lin: Vec<f32> = vals.iter().copied().map(linear).collect();
            let lo = lin[0];
            let hi = *lin.last().unwrap();
            let mid = 0.5 * (lo + hi);
            let i = lin
                .windows(2)
                .position(|w| w[0] < mid && w[1] >= mid)
                .unwrap();
            let t = (mid - lin[i]) / (lin[i + 1] - lin[i]);
            ((i as f32 + t + 0.5) / lin.len() as f32) * full_len as f32
        };

        // Smooth 8-pixel-wide band-limited ramp so sub-pixel edge position is free of
        // binary-step Nyquist phase quantization and catches even a 0.1 px shift.
        let ramp = |pos: u32, center: u32| -> f32 {
            let t = ((pos as f32 - (center as f32 - 4.0)) / 8.0).clamp(0.0, 1.0);
            0.05 + 0.70 * t
        };

        // 1. Portrait-rotated (`flip = 6`) photo with k = 1 and odd origin/size,
        //    plus cache isolation between adjacent origins (`101` vs `102`) whose
        //    `x >> 1` would previously have collided.
        let (sw, sh) = (1200, 900);
        let mut im = image(sw, sh, 0.05);
        im.metadata.flip = 6; // 90° CW -> oriented 900 x 1200
        let edge_x = 350u32;
        let edge_y = 450u32;
        for sy in 0..sh {
            for sx in 0..sw {
                let ox = sh - 1 - sy;
                let oy = sx;
                let vx = ramp(ox, edge_x);
                let vy = ramp(oy, edge_y);
                let v = vx.min(vy);
                im.pixels[(sy * sw + sx) as usize] = [v; 3];
            }
        }
        let cancel = AtomicBool::new(false);
        let r = Recipe {
            sharpening: 0.5,
            ..Default::default()
        };
        let mut p = PreviewRenderer::default();

        for region in [
            [101, 151, 501, 601],
            [102, 151, 501, 601],
            [103, 153, 503, 603],
        ] {
            let full = p
                .render(&im, &r, 0, Some(region), Cancel::new(&cancel))
                .unwrap();
            let draft = p
                .render_region_preview(&im, &r, region, Cancel::new(&cancel))
                .unwrap();

            let fy = (full.height * 3 / 4) as usize;
            let dy = (draft.height * 3 / 4) as usize;
            let f_row: Vec<f32> = (0..full.width as usize)
                .map(|x| full.pixels[fy * full.width as usize + x][1])
                .collect();
            let d_row: Vec<f32> = (0..draft.width as usize)
                .map(|x| draft.pixels[dy * draft.width as usize + x][1])
                .collect();
            let fx_pos = crossing(&f_row, region[2]);
            let dx_pos = crossing(&d_row, region[2]);
            assert!(
                (fx_pos - dx_pos).abs() < 0.2,
                "k=1 horizontal shift for region {region:?}: full={fx_pos:.3} draft={dx_pos:.3} (diff={:.3} px)",
                dx_pos - fx_pos
            );

            let fx = (full.width * 3 / 4) as usize;
            let dx = (draft.width * 3 / 4) as usize;
            let f_col: Vec<f32> = (0..full.height as usize)
                .map(|y| full.pixels[y * full.width as usize + fx][1])
                .collect();
            let d_col: Vec<f32> = (0..draft.height as usize)
                .map(|y| draft.pixels[y * draft.width as usize + dx][1])
                .collect();
            let fy_pos = crossing(&f_col, region[3]);
            let dy_pos = crossing(&d_col, region[3]);
            assert!(
                (fy_pos - dy_pos).abs() < 0.2,
                "k=1 vertical shift for region {region:?}: full={fy_pos:.3} draft={dy_pos:.3} (diff={:.3} px)",
                dy_pos - fy_pos
            );
        }

        // 2. Large region (> 4 * PREVIEW_PIXELS = 2.4M px -> k = 2, 4× reduction)
        //    with origin `x % 4 == 3, y % 4 == 3` and odd width/height: previously
        //    shifted by 3 full-res pixels (6-12 screen pixels when zoomed in).
        let (sw2, sh2) = (2600, 2200);
        let mut im2 = image(sw2, sh2, 0.05);
        im2.metadata.flip = 6; // oriented 2200 x 2600
        let edge_x2 = 1000u32;
        let edge_y2 = 1200u32;
        for sy in 0..sh2 {
            for sx in 0..sw2 {
                let ox = sh2 - 1 - sy;
                let oy = sx;
                let vx = ramp(ox, edge_x2);
                let vy = ramp(oy, edge_y2);
                im2.pixels[(sy * sw2 + sx) as usize] = [vx.min(vy); 3];
            }
        }
        let region2 = [203, 303, 1803, 1501]; // 2.71M px -> k = 2
        let full2 = p
            .render(&im2, &r, 0, Some(region2), Cancel::new(&cancel))
            .unwrap();
        let draft2 = p
            .render_region_preview(&im2, &r, region2, Cancel::new(&cancel))
            .unwrap();
        assert_eq!((draft2.width, draft2.height), (451, 376));
        let fy2 = (full2.height * 3 / 4) as usize;
        let dy2 = (draft2.height * 3 / 4) as usize;
        let f_row2: Vec<f32> = (0..full2.width as usize)
            .map(|x| full2.pixels[fy2 * full2.width as usize + x][1])
            .collect();
        let d_row2: Vec<f32> = (0..draft2.width as usize)
            .map(|x| draft2.pixels[dy2 * draft2.width as usize + x][1])
            .collect();
        let fx_pos2 = crossing(&f_row2, region2[2]);
        let dx_pos2 = crossing(&d_row2, region2[2]);
        assert!(
            (fx_pos2 - dx_pos2).abs() < 0.2,
            "k=2 horizontal shift for region {region2:?}: full={fx_pos2:.3} draft={dx_pos2:.3} (diff={:.3} px)",
            dx_pos2 - fx_pos2
        );
        let fx2 = (full2.width * 3 / 4) as usize;
        let dx2 = (draft2.width * 3 / 4) as usize;
        let f_col2: Vec<f32> = (0..full2.height as usize)
            .map(|y| full2.pixels[y * full2.width as usize + fx2][1])
            .collect();
        let d_col2: Vec<f32> = (0..draft2.height as usize)
            .map(|y| draft2.pixels[y * draft2.width as usize + dx2][1])
            .collect();
        let fy_pos2 = crossing(&f_col2, region2[3]);
        let dy_pos2 = crossing(&d_col2, region2[3]);
        assert!(
            (fy_pos2 - dy_pos2).abs() < 0.2,
            "k=2 vertical shift for region {region2:?}: full={fy_pos2:.3} draft={dy_pos2:.3} (diff={:.3} px)",
            dy_pos2 - fy_pos2
        );
    }

    /// An HDR file's scenes are kept a size each: Exposure replaces the scene of its
    /// size, another size adds one, and another photo lets them all go.
    #[test]
    fn hdr_file_scenes_are_kept_a_size_each() {
        let file = |w: u32| {
            let im = image(w, 4, 0.5);
            let light = crate::camera_data::HdrLight::new(
                w,
                4,
                im.pixels.iter().map(|p| p.map(|v| v * 3.)).collect(),
                crate::color::hdr_output::HdrTransfer::Pq,
            )
            .unwrap();
            im.with_hdr(Arc::new(light)).unwrap()
        };
        let (a, b) = (file(32), file(32));
        let mut scenes = HdrFileScenes::default();
        let full = scenes.scene(&a, 1., 0).unwrap();
        assert!(
            Arc::ptr_eq(&full, &scenes.scene(&a, 1., 0).unwrap()),
            "kept"
        );
        let small = scenes.scene(&a, 1., 16).unwrap();
        assert_eq!((small.width, small.height), (16, 2));
        assert!(
            Arc::ptr_eq(&full, &scenes.scene(&a, 1., 0).unwrap()),
            "both kept"
        );
        let brighter = scenes.scene(&a, 2., 16).unwrap();
        assert!(
            !Arc::ptr_eq(&small, &brighter),
            "Exposure makes a new scene"
        );
        assert_eq!(scenes.scenes.len(), 2, "replacing its size's");
        scenes.keep_only(&b);
        assert!(
            scenes.scenes.is_empty(),
            "another photo's light lets them go"
        );
    }

    #[test]
    fn pyramid_fallback_is_isolated_from_resident_path_and_oom_is_per_photo() {
        let mut backend = Backend::default();
        let cancel_flag = AtomicBool::new(true);

        // Cancelled pyramid error records neither flag.
        let out: Option<()> = backend.finish_pyramid_attempt(
            Cancel::new(&cancel_flag),
            Err(anyhow::anyhow!("Render superseded")),
        );
        assert!(out.is_none());
        assert!(backend.pyramid_fallback.is_none());
        assert!(backend.resident_fallback.is_none());

        // Out-of-memory is per-photo: neither flag is set, so smaller photos keep GPU pyramids.
        cancel_flag.store(false, std::sync::atomic::Ordering::Relaxed);
        let out: Option<()> = backend.finish_pyramid_attempt(
            Cancel::new(&cancel_flag),
            Err(anyhow::Error::new(gpu::PyramidOutOfMemory(
                "out of VRAM".into(),
            ))),
        );
        assert!(out.is_none());
        assert!(backend.pyramid_fallback.is_none());
        assert!(backend.resident_fallback.is_none());

        // Non-OOM, non-cancelled error disables only GPU pyramids, leaving resident GPU sampling intact.
        let out: Option<()> = backend.finish_pyramid_attempt(
            Cancel::new(&cancel_flag),
            Err(anyhow::anyhow!("pyramid readback timed out")),
        );
        assert!(out.is_none());
        assert_eq!(
            backend.pyramid_fallback.as_deref(),
            Some("pyramid readback timed out")
        );
        assert!(backend.resident_fallback.is_none());
        assert!(backend.fallback.is_none());
    }
}
