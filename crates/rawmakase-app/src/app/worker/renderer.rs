//! Window-free 4-lane preview render worker and UI-agnostic [`PreviewSurface`] seam.
use crate::app::task::lifecycle::Stopping;
use crate::app::worker::latest::{Latest, Pending, panic_message};
use crate::camera_data::CameraImage;
use crate::develop::draft::{Drafts, draft_edge};
use crate::model::recipe::Recipe;
use crate::{
    color_management,
    develop::{self, gpu, quality::Output},
};
use rawmakase_cancel::Cancel;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderStage {
    Draft,
    Fit,
    Region,
}
impl RenderStage {
    fn label(self) -> &'static str {
        match self {
            Self::Draft => "Draft • refining",
            Self::Fit => "Fit • full quality",
            Self::Region => "100% • full quality",
        }
    }
}

/// Which view of the edit a render is for: the edit itself, the Before beside it
/// in Lightroom's Before/After views, the reference photo, or the magnifier's
/// 100% region over a fitted photo. Each has its own render lane and caches, so
/// an edit renders only the After.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pane {
    #[default]
    After,
    Before,
    /// The reference photo, in its panel beside the edit.
    Reference,
    Magnifier,
    /// Before's magnifier region beside After's in Before/After views.
    BeforeMagnifier,
}

/// What is drawn over (or instead of) the rendered photo.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Overlay {
    #[default]
    None,
    /// Visualize Spots with its threshold (0–1).
    Spots(f32),
    /// The mask at this index of the recipe's masks, tinted with this color and
    /// opacity; or what its `component` alone covers
    /// ([`MaskGroup::only_component`](crate::model::masks::MaskGroup::only_component)).
    Mask {
        index: usize,
        component: Option<usize>,
        color: [u8; 3],
        opacity: f32,
    },
    /// A Sharpening slider's grayscale view while it is held with Alt, in place
    /// of the photo.
    Sharpening(crate::develop::sharpening::SharpeningPreview),
    /// A Basic tone slider's threshold view of this end while it is held with
    /// Alt, in place of the photo (`PreviewRenderer::set_threshold`), judging an
    /// edit's HDR master as this says, or its SDR rendition when `None`
    /// (`PreviewRenderer::set_threshold_hdr`).
    Threshold(
        crate::rendered::ClipSide,
        Option<crate::develop::HdrThreshold>,
    ),
}
impl Overlay {
    /// Whether a render with it measures the edit: its histogram is the photo's. Not
    /// a Sharpening view's, which renders the photo before sharpening, nor an HDR
    /// master's threshold view's, which comes unjudged as the HDR histogram measures
    /// the master apart. A threshold view of the SDR rendition is judged from the
    /// render it shows, so the histogram stays live while it is held.
    pub fn measures(self) -> bool {
        !matches!(self, Self::Sharpening(_) | Self::Threshold(_, Some(_)))
    }
    /// The end and judgment of a slider's threshold view of the HDR master, if any.
    pub fn hdr_threshold(
        self,
    ) -> Option<(crate::rendered::ClipSide, crate::develop::HdrThreshold)> {
        match self {
            Self::Threshold(side, Some(hdr)) => Some((side, hdr)),
            _ => None,
        }
    }
    /// Whether it is shown in place of the photo, so the render is no measure of the
    /// edit: no thumbnail, minimap, samples or vectorscope come from it, and no
    /// clipping warnings show. Its histogram may still be the photo's
    /// ([`Self::measures`]).
    pub fn replaces_photo(self) -> bool {
        matches!(self, Self::Sharpening(_) | Self::Threshold(..))
    }
}

/// A rendered frame of the whole photo as the vectorscope measures it: the finished
/// SDR rendition, encoded sRGB without overlays or monitor profile, box-reduced to
/// [`SCOPE_EDGE`] (`quality::reduced`, or the GPU's reduction of the presented frame).
/// Shared, as one frame is kept by the renderer, the preview and the vectorscope's job.
pub type ScopeFrame = Arc<crate::rendered::Rendered>;

/// Long edge of the vectorscope's reduced copy ([`ScopeFrame`]).
pub const SCOPE_EDGE: u32 = 512;

/// An HDR master's preview presented on the GPU (`PreviewRenderer::render_hdr_to`):
/// extended sRGB half floats for `job` (its display headroom and drawn marks),
/// pinned by an owned [`gpu::TextureLease`].
#[derive(Clone, Debug)]
pub struct GpuHdrLease {
    pub texture: gpu::TextureLease,
    pub job: HdrJob,
}
/// The HDR master's preview a render presents beside its SDR frame
/// ([`RenderJob::hdr`]): held to the display's `headroom`, with `marks` drawn into it
/// (`PreviewRenderer::set_hdr_marks`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HdrJob {
    pub headroom: f32,
    pub marks: Option<develop::HdrMarks>,
}

/// A rendered preview handed from the render worker to the frontend.
///
/// UI-agnostic: carries either CPU 8-bit display bytes, ref-counted GPU texture
/// leases, or a GPU-finished 8-bit RGBA readback.
pub enum PreviewSurface {
    /// Rendered on the CPU: display bytes for a frontend texture upload.
    CpuRgb8 {
        image: crate::rendered::Rendered,
        display_rgb: Vec<u8>,
        /// The minimap's copy, for whole-photo views.
        navigator: Option<image::RgbImage>,
    },
    /// Presented on the GPU into ref-counted pooled textures.
    ///
    /// Holding each [`gpu::TextureLease`] keeps its pooled slot pinned so the
    /// engine's presenter never overwrites it while in flight or displayed.
    GpuLease {
        sdr: gpu::TextureLease,
        navigator: Option<gpu::TextureLease>,
        /// The HDR master's preview of the same view, when the job asked for it
        /// (`RenderJob::hdr`) and the GPU rendered it.
        hdr: Option<GpuHdrLease>,
    },
    /// Finished on the GPU and read back as 8-bit RGBA (`gpu::Display::pixels`),
    /// for callers that upload pixels instead of sharing a GPU device.
    #[allow(dead_code)]
    ReadbackRgba8 {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    },
}

pub struct RenderJob {
    pub id: u64,
    pub pane: Pane,
    pub image: Arc<CameraImage>,
    pub max_edge: u32,
    pub cancel: Arc<AtomicBool>,
    pub recipe: Recipe,
    pub region: Option<[u32; 4]>,
    pub monitor: Option<PathBuf>,
    /// The clipping warnings painted over the shown pixels.
    pub clipping: crate::rendered::ClipOverlay,
    /// Update the minimap's copy (Fit views).
    pub navigator: bool,
    /// Also produce a library thumbnail of the result.
    pub thumbnail: bool,
    /// Also return the shown pixels, for the white balance selector's loupe.
    pub samples: bool,
    /// Also return the whole photo reduced for the vectorscope
    /// ([`ScopeFrame`]), with every frame of it and with a 100% region's
    /// whole-photo histogram.
    pub scope: bool,
    pub overlay: Overlay,
    /// The photo's AI Denoise source when the recipe renders it, as the job started.
    pub ai: Option<crate::develop::AiSource>,
    /// Also present the HDR master's preview: where the viewport is due to show the
    /// master (`Editor::hdr_preview_due`).
    pub hdr: Option<HdrJob>,
    /// Crop override for negative measurements while the Crop tool renders uncropped.
    pub measure_crop: Option<crate::develop::MeasureCrop>,
    /// Whether a reduced preview may come before a full render slower than the edits
    /// ([`Drafts`]). Off, only full renders show, however long they take.
    pub drafts: bool,
    /// Captured resolved extension filters for this job.
    pub filters: Arc<develop::filters::ResolvedFilters>,
    /// How HDR edits render SDR previews.
    pub sdr_rendition: crate::model::hdr::SdrRenditionMode,
}

/// Output emitted by the preview render worker, independent of the app's outer
/// event enum.
#[allow(clippy::large_enum_variant)]
pub enum RenderEvent {
    Rendered {
        id: u64,
        pane: Pane,
        preview: PreviewSurface,
        histogram: Box<crate::rendered::Histogram>,
        /// A reduced copy for the library, without overlays, when the job asked for one.
        thumbnail: Option<image::RgbImage>,
        /// The shown pixels without overlays or monitor profile, when the job asked.
        samples: Option<image::RgbImage>,
        /// The whole photo for the vectorscope, when the job asked and this is a
        /// render of the whole photo.
        scope: Option<ScopeFrame>,
        stage: RenderStage,
        status: String,
        /// Non-fatal runtime notices emitted by extension filters during this render.
        filter_notices: Vec<develop::filters::FilterNotice>,
    },
    /// The whole photo's histogram, for a render that showed a 100% region, and
    /// its frame for the vectorscope when the job asked.
    Histogram {
        id: u64,
        histogram: Box<crate::rendered::Histogram>,
        scope: Option<ScopeFrame>,
    },
    Failed {
        id: u64,
        pane: Pane,
        error: String,
    },
}

/// `wgpu` device handed in by a frontend (such as `egui-wgpu`) so previews
/// present directly into textures the frontend can bind without copying.
#[derive(Clone)]
pub struct SharedGpuDevice {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter: wgpu::AdapterInfo,
    /// Whether this device also drives the window surface (requiring the global
    /// `SURFACE` lock and 2 ms poll slicing). Set to `false` when the frontend
    /// opened a separate compute `wgpu::Device` on the same GPU adapter.
    pub shared_with_surface: bool,
}

#[derive(Clone)]
pub enum RenderBackend {
    /// The CPU, for headless tests.
    #[cfg(any(test, feature = "test-support"))]
    Cpu,
    /// Dedicated GPU compute device opened via [`gpu::Processor::new`] (no
    /// `SURFACE` lock or 2 ms poll slicing). When `present_leases` is `false`,
    /// renders compute-only and returns [`PreviewSurface::CpuRgb8`]; when `true`,
    /// presents into [`PreviewSurface::GpuLease`].
    GpuDedicated { present_leases: bool },
    /// Shared GPU device provided by the frontend (`gpu::Processor::with_device`),
    /// presenting directly into [`PreviewSurface::GpuLease`].
    GpuShared(Box<SharedGpuDevice>),
}

impl RenderBackend {
    fn presents_leases(&self) -> bool {
        match self {
            #[cfg(any(test, feature = "test-support"))]
            Self::Cpu => false,
            Self::GpuDedicated { present_leases } => *present_leases,
            Self::GpuShared(_) => true,
        }
    }
}

/// Long edges of the minimap's and the library thumbnail's copies.
const NAVIGATOR: u32 = 360;
const THUMBNAIL: u32 = 640;

/// CPU pixels of the whole photo as the vectorscope measures them ([`ScopeFrame`]).
fn scope_frame(out: &crate::rendered::Rendered) -> ScopeFrame {
    Arc::new(develop::quality::reduced(out, SCOPE_EDGE))
}
/// A presented frame's copy for the vectorscope, read back as 8-bit RGB.
fn scope_bytes((width, height, rgb): (u32, u32, Vec<u8>)) -> ScopeFrame {
    Arc::new(crate::rendered::Rendered {
        width,
        height,
        pixels: rgb
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| p.map(|v| f32::from(v) / 255.))
            .collect(),
    })
}

/// Which image a kept frame or histogram was rendered from, without keeping it
/// alive: its address, which stays its own while this exists (the allocation
/// outlives the last strong reference), though its pixels are freed with the
/// document. Held strongly, each pane's last Fit and 100% frame kept the photo
/// it showed (its decode and recovered copy, 1.4 GB of a 61-megapixel photo)
/// until that pane rendered that view again, whatever was opened since.
#[derive(Clone)]
struct Origin(std::sync::Weak<CameraImage>);
impl Origin {
    fn of(image: &Arc<CameraImage>) -> Self {
        Self(Arc::downgrade(image))
    }
    fn is(&self, image: &Arc<CameraImage>) -> bool {
        std::ptr::eq(self.0.as_ptr(), Arc::as_ptr(image))
    }
    /// A photo's AI Denoise source, if it renders with one.
    fn of_ai(ai: &Option<develop::AiSource>) -> Option<Self> {
        ai.as_ref().map(|ai| Self::of(ai.image()))
    }
    /// Whether `kept` names `ai`: the same source, or none either way.
    fn is_ai(kept: &Option<Self>, ai: &Option<develop::AiSource>) -> bool {
        match (kept, ai) {
            (Some(kept), Some(ai)) => kept.is(ai.image()),
            (None, None) => true,
            _ => false,
        }
    }
}

/// Weak reference to a cached pooled GPU texture and the generation written into it.
///
/// Stored weakly inside [`PaneState`] so caching a previous view never pins a
/// pooled texture against reuse once the frontend drops its own lease.
struct CachedLease {
    weak: gpu::WeakTextureId,
    generation: u64,
}
impl CachedLease {
    fn of(lease: &gpu::TextureLease) -> Self {
        Self {
            weak: lease.weak_id(),
            generation: lease.generation(),
        }
    }
    fn upgrade(&self, gpu: &gpu::Processor) -> Option<gpu::TextureLease> {
        gpu.lease_if_intact(&self.weak, self.generation)
    }
}

struct CachedHdrLease {
    lease: CachedLease,
    job: HdrJob,
}

/// A finished render and the view it shows.
struct Shown {
    image: Origin,
    ai: Option<Origin>,
    recipe: Recipe,
    measure_crop: Option<develop::MeasureCrop>,
    max_edge: u32,
    region: Option<[u32; 4]>,
    clipping: crate::rendered::ClipOverlay,
    monitor: Option<PathBuf>,
    navigator: bool,
    /// The SDR rendition mode of the library thumbnail produced by this render,
    /// or `None` when no thumbnail was emitted.
    thumbnail_mode: Option<crate::model::hdr::SdrRenditionMode>,
    overlay: Overlay,
    /// Whether its pixels were judged ([`judged`]).
    judged: bool,
    /// Cache key of the resolved extension filters captured for this render.
    filters_key: [u8; 32],
    /// Non-fatal extension filter notices emitted during this render.
    filter_notices: Vec<develop::filters::FilterNotice>,
    /// How HDR edits rendered SDR previews for this cached shot.
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
    out: Shot,
}
/// Whether a job's pixels are judged in Melissa RGB: for the edit's whole photo,
/// whose histogram shows, and wherever clipping warnings show, which a view in place
/// of the photo never does. A sharpening view shows no photo to judge; a region's
/// histogram and Before's or the reference's are never shown.
fn judged(job: &RenderJob) -> bool {
    job.overlay.measures()
        && ((job.region.is_none() && job.pane == Pane::After)
            || (job.clipping.any() && !job.overlay.replaces_photo()))
}
enum Shot {
    /// Pixels, the photo judged in Melissa RGB, and the `job.hdr` request under
    /// which this CPU render was produced (so a CPU fallback under `gpu_hdr_active`
    /// is distinguished from an SDR-display CPU render).
    Pixels(
        crate::rendered::Rendered,
        crate::rendered::Judged,
        Option<HdrJob>,
    ),
    /// A presented frame, valid while its pooled texture leases still hold their
    /// generations.
    Frame {
        sdr: CachedLease,
        navigator: Option<CachedLease>,
        hdr: Option<CachedHdrLease>,
        histogram: Box<crate::rendered::Histogram>,
        /// The vectorscope's copy and the SDR rendition mode that rendered it,
        /// when the job that rendered it asked.
        scope: Option<(crate::model::hdr::SdrRenditionMode, ScopeFrame)>,
    },
}
enum CachedHit {
    Pixels(
        crate::rendered::Rendered,
        crate::rendered::Judged,
        Vec<develop::filters::FilterNotice>,
    ),
    Lease {
        preview: PreviewSurface,
        has_hdr: bool,
        histogram: Box<crate::rendered::Histogram>,
        scope: Option<ScopeFrame>,
        filter_notices: Vec<develop::filters::FilterNotice>,
    },
}
/// Renders an HDR master's preview for a display headroom, onto a display.
type HdrRender<'a> = &'a dyn Fn(
    &mut develop::PreviewRenderer,
    f32,
    &gpu::Display,
) -> anyhow::Result<Option<gpu::HdrFrame>>;
impl Shown {
    #[cfg(test)]
    fn new(
        job: &RenderJob,
        out: Shot,
        filter_notices: Vec<develop::filters::FilterNotice>,
    ) -> Self {
        Self::new_with_mode(
            job,
            job.sdr_rendition,
            job.thumbnail.then_some(job.sdr_rendition),
            out,
            filter_notices,
        )
    }
    fn new_with_mode(
        job: &RenderJob,
        sdr_rendition: crate::model::hdr::SdrRenditionMode,
        thumbnail_mode: Option<crate::model::hdr::SdrRenditionMode>,
        out: Shot,
        filter_notices: Vec<develop::filters::FilterNotice>,
    ) -> Self {
        Self {
            image: Origin::of(&job.image),
            ai: Origin::of_ai(&job.ai),
            recipe: job.recipe.clone(),
            measure_crop: job.measure_crop,
            max_edge: job.max_edge,
            region: job.region,
            clipping: job.clipping,
            monitor: job.monitor.clone(),
            navigator: job.navigator,
            thumbnail_mode,
            overlay: job.overlay,
            judged: judged(job),
            filters_key: job.filters.cache_key(),
            filter_notices,
            sdr_rendition,
            out,
        }
    }
    /// Whether a cached GPU [`Shot::Frame`] satisfies `job`'s display, thumbnail,
    /// vectorscope, and HDR-master requirements.
    fn frame_matches(
        &self,
        job: &RenderJob,
        hdr_job: Option<HdrJob>,
        scope_mode: Option<crate::model::hdr::SdrRenditionMode>,
    ) -> bool {
        // A cached frame kept no loupe samples, and cannot satisfy a thumbnail
        // refresh when it was rendered without one or under another SDR
        // rendition mode (e.g. toggling HDR-off <-> Camera Raw on an HDR display).
        let scope_matches =
            !job.scope || self.region.is_some() || scope_mode == Some(job.sdr_rendition);
        !job.samples
            && (!job.thumbnail || self.thumbnail_mode == Some(job.sdr_rendition))
            // Its vectorscope copy, when one is asked for: none is read
            // back from a kept frame. A region has none: the whole
            // photo's comes with its histogram.
            && scope_matches
            && self.clipping == job.clipping
            && self.monitor == job.monitor
            && self.navigator == job.navigator
            // The HDR master's preview at the headroom and marks asked for,
            // or none.
            && hdr_job == job.hdr
    }
    /// Returns the cached output if it still matches `job` and (for GPU frames)
    /// all pooled textures still hold their exact generations, minting fresh
    /// strong [`gpu::TextureLease`]s before sending them to the frontend.
    fn cached_hit(
        &self,
        job: &RenderJob,
        effective_sdr_rendition: crate::model::hdr::SdrRenditionMode,
        gpu_hdr_active: bool,
        gpu: Option<&gpu::Processor>,
    ) -> Option<CachedHit> {
        let same = self.image.is(&job.image)
            && Origin::is_ai(&self.ai, &job.ai)
            && self.max_edge == job.max_edge
            && self.region == job.region
            && self.recipe == job.recipe
            && self.measure_crop == job.measure_crop
            && self.overlay == job.overlay
            && self.filters_key == job.filters.cache_key();
        if !same {
            return None;
        }
        match &self.out {
            // Pixels must always match the requested SDR rendition (never serving an
            // HDR-off CPU fallback to a Camera Raw job), and under `gpu_hdr_active`
            // must also match `job.hdr` so an SDR-display CPU render misses when
            // moving back to an HDR display while a repeated dynamic fallback hits.
            // Pixels rendered unjudged serve only a job that judges nothing either.
            Shot::Pixels(out, judged_, pixels_hdr) => (self.sdr_rendition == job.sdr_rendition
                && (!gpu_hdr_active || *pixels_hdr == job.hdr)
                && (self.judged || !judged(job)))
            .then(|| CachedHit::Pixels(out.clone(), judged_.clone(), self.filter_notices.clone())),
            Shot::Frame {
                sdr,
                navigator,
                hdr,
                histogram,
                scope,
            } => {
                if self.sdr_rendition != effective_sdr_rendition
                    || !self.frame_matches(
                        job,
                        hdr.as_ref().map(|h| h.job),
                        scope.as_ref().map(|(mode, _)| *mode),
                    )
                {
                    return None;
                }
                let gpu = gpu?;
                let sdr = sdr.upgrade(gpu)?;
                let navigator = match navigator {
                    Some(nav) => Some(nav.upgrade(gpu)?),
                    None => None,
                };
                let hdr = match hdr {
                    Some(h) => Some(GpuHdrLease {
                        texture: h.lease.upgrade(gpu)?,
                        job: h.job,
                    }),
                    None => None,
                };
                let has_hdr = hdr.is_some();
                Some(CachedHit::Lease {
                    preview: PreviewSurface::GpuLease {
                        sdr,
                        navigator,
                        hdr,
                    },
                    has_hdr,
                    histogram: histogram.clone(),
                    scope: scope.as_ref().map(|(_, frame)| frame.clone()),
                    filter_notices: self.filter_notices.clone(),
                })
            }
        }
    }
}

/// The status line's name for where a presented frame rendered: with its HDR
/// master's preview when one came with it.
fn gpu_label(has_hdr: bool) -> &'static str {
    if has_hdr { "GPU HDR" } else { "GPU" }
}

/// The preview renderer: one thread, with a lane for the edit, one for Before, one
/// for the reference photo and one for the magnifier, so each keeps its latest job
/// and the edit's goes first.
pub struct Renderer(Latest<RenderJob>);
/// The renderer's lanes: one per [`Pane`].
const LANES: usize = 5;
impl Renderer {
    /// Stops rendering once the current job is done.
    pub fn stop(&mut self) -> Stopping {
        self.0.stop()
    }
    fn lane(pane: Pane) -> usize {
        match pane {
            Pane::After => 0,
            Pane::Before => 1,
            Pane::Reference => 2,
            Pane::Magnifier => 3,
            Pane::BeforeMagnifier => 4,
        }
    }
    /// Queues `job` as its pane's latest. Returns the id of the pane's job it replaced,
    /// which never runs and so never reports.
    pub fn submit(&self, job: RenderJob) -> Option<u64> {
        self.0
            .submit_to(Self::lane(job.pane), job)
            .map(|replaced| replaced.id)
    }
    /// Discards any pending job queued for `pane`, releasing its image `Arc`
    /// without waiting for another submission to replace it.
    pub fn clear_pane(&self, pane: Pane) {
        let _ = self.0.clear_lane(Self::lane(pane));
    }
}

/// A renderer that takes each job, reports its id to `taken` and holds it until
/// `release` sends or closes, rendering nothing: for tests of what the UI asks for.
#[cfg(any(test, feature = "test-support"))]
pub fn holding(
    taken: std::sync::mpsc::Sender<u64>,
    release: std::sync::mpsc::Receiver<()>,
) -> Renderer {
    Renderer(Latest::with_lanes(LANES, move |job: RenderJob| {
        let _ = taken.send(job.id);
        let _ = release.recv();
    }))
}

/// Starts the 5-lane render worker emitting UI-agnostic [`RenderEvent`]s.
pub fn start(emit: impl Fn(RenderEvent) + Send + 'static, backend: RenderBackend) -> Renderer {
    let mut state = RendererState::default();
    Renderer(Latest::with_lanes_and_pending(
        LANES,
        move |job: RenderJob, pending: &Pending<RenderJob>| {
            let pane = job.pane;
            let id = job.id;
            let rendered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                render(&mut state, &backend, &emit, job, pending)
            }));
            if let Err(panic) = rendered {
                // Whatever the panic interrupted is suspect: drop the processor and start
                // over cleanly. Any TextureLeases already held by the frontend keep their
                // wgpu::Texture alive safely until dropped.
                state = RendererState::default();
                emit(RenderEvent::Failed {
                    id,
                    pane,
                    error: format!("Rendering failed: {}", panic_message(&*panic)),
                });
            }
        },
    ))
}

/// Everything the renderer keeps between jobs, replaced as a whole after a panic.
#[derive(Default)]
struct RendererState {
    processor: Option<develop::PreviewRenderer>,
    /// The monitor profile as the GPU applies it, per profile path.
    lut: Option<(PathBuf, Result<Arc<gpu::MonitorLut>, String>)>,
    /// What each pane last showed: the edit's, Before's, the reference's, the
    /// magnifier's and Before's magnifier's.
    after: PaneState,
    before: PaneState,
    reference: PaneState,
    magnifier: PaneState,
    before_magnifier: PaneState,
}
/// What the renderer keeps between one pane's jobs.
#[derive(Default)]
struct PaneState {
    /// The last finished Fit and 100% region, so switching back to a view with the same
    /// edit shows its sharp image at once instead of rendering it again.
    fit: Option<Shown>,
    zoomed: Option<Shown>,
    /// Whether the last finished image was a 100% region: then the region is being
    /// edited or panned, and a reduced preview comes first.
    showing_region: bool,
    /// Whether a reduced preview comes before the next 100% region: not when
    /// the last one was presented on the GPU quickly enough that it would only
    /// add work and a blurry frame.
    region_drafts: Drafts,
    /// The same for the whole photo.
    fit_drafts: Drafts,
    /// The whole photo's histogram for the last edit shown at 100%, so panning
    /// there does not render the whole photo again.
    whole_shown: Option<WholeHistogram>,
}

fn render(
    state: &mut RendererState,
    backend: &RenderBackend,
    emit: &impl Fn(RenderEvent),
    mut job: RenderJob,
    pending: &Pending<RenderJob>,
) {
    // A sharpening view is drawn from the photo before sharpening, grain and
    // the post-crop vignette, with the edit's own Sharpening settings. The
    // render leaves every Sharpening setting (and masks' Sharpness) at its
    // default, so moving one finds the render made already and only draws the
    // view again, at full resolution: a reduced preview would be sharpened at
    // another scale and flash a different view while the slider moves. Because
    // it is not the edit, it makes no thumbnail, minimap, samples, vectorscope
    // frame or whole-photo histogram. A 100% region is rendered with a margin
    // for the view's blur and cropped back once the view is drawn (`inner`), so
    // its edges are as in the whole photo's view.
    //
    // A threshold view renders the edit itself, in place of the photo, so it too
    // is no measure of it.
    let replaced = job.overlay.replaces_photo();
    let measures = job.overlay.measures();
    if replaced {
        job.thumbnail = false;
        job.navigator = false;
        job.samples = false;
        job.scope = false;
    }
    let mut inner = None;
    let sharpened = matches!(job.overlay, Overlay::Sharpening(_)).then(|| {
        if let Some([x, y, w, h]) = job.region {
            let (base, _) = develop::effective_base(&job.image, &job.recipe, job.ai.as_ref());
            let g = develop::Geometry::new(base, &job.recipe, 0);
            if w > 0
                && h > 0
                && x.checked_add(w).is_some_and(|v| v <= g.width)
                && y.checked_add(h).is_some_and(|v| v <= g.height)
            {
                let m = develop::sharpening::margin(base.photo_scale());
                let (left, top) = (x.saturating_sub(m), y.saturating_sub(m));
                let right = (x + w).saturating_add(m).min(g.width);
                let bottom = (y + h).saturating_add(m).min(g.height);
                job.region = Some([left, top, right - left, bottom - top]);
                inner = Some([x - left, y - top, w, h]);
            }
        }
        let edit = job.recipe.clone();
        let plain = Recipe::default();
        let r = &mut job.recipe;
        r.sharpening = 0.;
        r.sharpening_radius = plain.sharpening_radius;
        r.sharpening_detail = plain.sharpening_detail;
        r.sharpening_masking = plain.sharpening_masking;
        r.effects.grain = 0.;
        r.effects.vignette = 0.;
        for mask in &mut r.masks {
            mask.adjust.sharpness = 0.;
            mask.adjust.grain = 0.;
        }
        edit
    });
    // An Alt view comes at full resolution alone (see the test
    // `an_alt_view_shows_no_reduced_preview_while_its_slider_moves`), and its
    // render, read back from the GPU, says nothing of how quick the photo's is.
    // A zoomed-in mask overlay skips reduced drafts too: the user is inspecting
    // fine mask edges, so flashing a blurry low-resolution frame only hides the
    // edge and adds extra render work.
    let mask_region = job.region.is_some() && matches!(job.overlay, Overlay::Mask { .. });
    // How quick the full renders are is noted either way, so that turning reduced
    // previews on shows none where they were quick.
    let measured = !replaced && !mask_region;
    let drafts = job.drafts && measured;
    let RendererState {
        processor,
        lut,
        after,
        before,
        reference,
        magnifier,
        before_magnifier,
    } = state;
    let PaneState {
        fit,
        zoomed,
        showing_region,
        region_drafts,
        fit_drafts,
        whole_shown,
    } = match job.pane {
        Pane::After => after,
        Pane::Before => before,
        Pane::Reference => reference,
        Pane::Magnifier => magnifier,
        Pane::BeforeMagnifier => before_magnifier,
    };
    let (whole_slot, region_slot) = match job.pane {
        Pane::After => (gpu::Slot::Whole, gpu::Slot::Region),
        Pane::Before => (gpu::Slot::BeforeWhole, gpu::Slot::BeforeRegion),
        Pane::Reference => (gpu::Slot::ReferenceWhole, gpu::Slot::ReferenceRegion),
        Pane::Magnifier => (gpu::Slot::Magnifier, gpu::Slot::Magnifier),
        Pane::BeforeMagnifier => (gpu::Slot::BeforeMagnifier, gpu::Slot::BeforeMagnifier),
    };
    let presents_leases = backend.presents_leases();
    {
        let processor = processor.get_or_insert_with(|| match backend {
            #[cfg(any(test, feature = "test-support"))]
            RenderBackend::Cpu => develop::PreviewRenderer::default(),
            RenderBackend::GpuDedicated { .. } => {
                develop::PreviewRenderer::with_gpu(crate::environment::gpu_options())
            }
            RenderBackend::GpuShared(shared) => {
                develop::PreviewRenderer::with_processor(if shared.shared_with_surface {
                    gpu::Processor::with_device(
                        shared.device.clone(),
                        shared.queue.clone(),
                        &shared.adapter,
                    )
                } else {
                    gpu::Processor::with_dedicated_device(
                        shared.device.clone(),
                        shared.queue.clone(),
                        &shared.adapter,
                    )
                })
            }
        });
        let t = Instant::now();
        let mut warning = String::new();
        // Only a presented frame applies the monitor profile on the GPU, and a job
        // with an overlay never does: it is drawn into CPU pixels, or for a threshold
        // view presented without it. Its LUT isn't built for it.
        let monitor = match (&job.monitor, presents_leases) {
            (Some(path), true) if job.overlay == Overlay::None => {
                if lut.as_ref().is_none_or(|(p, _)| p != path) {
                    let built = gpu::MonitorLut::sample(|rgb| {
                        color_management::display_transform(path, rgb)
                    })
                    .map(Arc::new)
                    .map_err(|e| e.to_string());
                    *lut = Some((path.clone(), built));
                }
                match &lut.as_ref().unwrap().1 {
                    Ok(lut) => Some(lut.clone()),
                    Err(e) => {
                        warning = format!(" • ICC failed: {e}");
                        None
                    }
                }
            }
            _ => None,
        };
        // Overlays are drawn into CPU pixels, but for a threshold view, which the GPU
        // presents in place of the photo, without the monitor profile.
        let overlay = !matches!(job.overlay, Overlay::None | Overlay::Threshold(..));
        let display = |slot, navigator: bool, thumbnail: bool, scope: bool| {
            (presents_leases && !overlay).then(|| gpu::Display {
                slot,
                clipping: job.clipping,
                monitor: monitor.clone(),
                navigator: navigator.then_some(NAVIGATOR),
                thumbnail: thumbnail.then_some(THUMBNAIL),
                scope: scope.then_some(SCOPE_EDGE),
                samples: job.samples,
                pixels: false,
            })
        };
        // The AI Denoise source, negative measurement crop, and resolved extension
        // filters this job captured. Configure filters before querying
        // `gpu_supports_hdr` so GPU-disabled filters route straight to CPU.
        processor.set_ai(job.ai.clone());
        processor.set_measure_crop(job.measure_crop);
        processor.set_filters(job.filters.clone());
        let gpu_hdr_active = job.hdr.is_some()
            && presents_leases
            && !overlay
            && processor.gpu_supports_hdr(&job.image, &job.recipe);
        let active_camera_raw = job.sdr_rendition == crate::model::hdr::SdrRenditionMode::CameraRaw
            && job.recipe.as_rendered().hdr.is_active();
        let mut gpu_camera_raw_sdr = gpu_hdr_active && active_camera_raw;
        let mut effective_sdr_rendition = if gpu_hdr_active {
            crate::model::hdr::SdrRenditionMode::HdrOff
        } else {
            job.sdr_rendition
        };
        let whole = display(
            whole_slot,
            job.navigator,
            job.thumbnail && !gpu_camera_raw_sdr,
            job.scope && !gpu_camera_raw_sdr,
        );
        let whole_draft = display(whole_slot, false, false, job.scope && !gpu_camera_raw_sdr);
        let zoomed_display = display(region_slot, false, false, false);
        let status = |stage: RenderStage, backend: &str, warning: &str| {
            format!(
                "{} • {backend} • {:.0} ms{warning}",
                stage.label(),
                t.elapsed().as_secs_f64() * 1000.
            )
        };
        // CPU pixels: display bytes, overlays and reduced copies here, off the UI thread.
        let publish_pixels =
            |out: crate::rendered::Rendered,
             judged: crate::rendered::Judged,
             stage: RenderStage,
             gpu: bool,
             filter_notices: Vec<develop::filters::FilterNotice>| {
                if job.cancel.load(Ordering::Relaxed) {
                    return;
                }
                // A sharpening view is drawn before anything else reads the pixels,
                // from the render with its margin, then both are cropped to the region.
                let (out, view) = match (job.overlay, sharpened.as_ref()) {
                    (Overlay::Sharpening(view), Some(edit)) => {
                        // Output pixels per pixel of the photo: a region is at 100%
                        // of the decoded image, a Fit reduced from it.
                        let (base, _) =
                            develop::effective_base(&job.image, &job.recipe, job.ai.as_ref());
                        let decoded = develop::Geometry::new(base, &job.recipe, 0).width;
                        let reduced = match job.region {
                            Some(_) => 1.,
                            None => out.width as f32 / decoded.max(1) as f32,
                        };
                        let scale = base.photo_scale() * reduced;
                        let rgb = develop::sharpening::preview(&out, edit, view, scale);
                        match inner {
                            Some(area) => (crop(&out, area), Some(crop_rgb(&rgb, out.width, area))),
                            None => (out, Some(rgb)),
                        }
                    }
                    _ => (out, None),
                };
                let mut rgb = out.rgb8();
                let samples = job
                    .samples
                    .then(|| image::RgbImage::from_raw(out.width, out.height, rgb.clone()))
                    .flatten();
                let reduce = |rgb: &[u8], edge: u32| {
                    let full = image::RgbImage::from_raw(out.width, out.height, rgb.to_vec())?;
                    let k = (edge as f32 / out.width.max(out.height) as f32).min(1.);
                    Some(image::imageops::thumbnail(
                        &full,
                        ((out.width as f32 * k) as u32).max(1),
                        ((out.height as f32 * k) as u32).max(1),
                    ))
                };
                let thumbnail = (job.thumbnail && stage == RenderStage::Fit)
                    .then(|| reduce(&rgb, THUMBNAIL))
                    .flatten();
                // A region's is the whole photo's, from `whole_histogram`.
                let scope = (job.scope && job.region.is_none()).then(|| scope_frame(&out));
                let mut warning = String::new();
                // A view in place of the photo shows its own colors, not the monitor's
                // version of them.
                if let Some(p) = job.monitor.as_ref().filter(|_| !replaced)
                    && let Err(e) = color_management::display_transform(p, &mut rgb)
                {
                    warning = format!(" • ICC failed: {e}");
                }
                match job.overlay {
                    Overlay::None => {}
                    Overlay::Spots(threshold) => {
                        rgb = develop::retouch::visualize_spots(&out, threshold);
                    }
                    Overlay::Mask {
                        index,
                        component,
                        color,
                        opacity,
                    } => {
                        let (base, _) =
                            develop::effective_base(&job.image, &job.recipe, job.ai.as_ref());
                        let part = component.and_then(|c| {
                            let only = job.recipe.masks.get(index)?.only_component(c)?;
                            let mut recipe = job.recipe.clone();
                            recipe.masks[index] = only;
                            Some(recipe)
                        });
                        let weights = develop::masks::overlay_weights(
                            base,
                            part.as_ref().unwrap_or(&job.recipe),
                            index,
                            &out,
                            job.region,
                        );
                        for (p, w) in rgb
                            .as_chunks_mut::<3>()
                            .0
                            .iter_mut()
                            .zip(weights.iter().flatten())
                        {
                            let a = w * opacity;
                            for c in 0..3 {
                                p[c] = (p[c] as f32 * (1. - a) + color[c] as f32 * a) as u8;
                            }
                        }
                    }
                    Overlay::Sharpening(_) => {
                        if let Some(view) = view {
                            rgb = view;
                        }
                    }
                    // The view is the render itself.
                    Overlay::Threshold(..) => {}
                }
                // The clipping warnings are of the photo, not of a view in its place.
                if !replaced {
                    job.clipping.paint(&mut rgb, &judged);
                }
                let navigator = (job.navigator && job.region.is_none())
                    .then(|| reduce(&rgb, NAVIGATOR))
                    .flatten();
                emit(RenderEvent::Rendered {
                    id: job.id,
                    pane: job.pane,
                    // A threshold view's is the photo's, judged from the render it shows.
                    histogram: judged.histogram,
                    preview: PreviewSurface::CpuRgb8 {
                        image: out,
                        display_rgb: rgb,
                        navigator,
                    },
                    thumbnail,
                    samples,
                    scope,
                    stage,
                    status: status(stage, if gpu { "GPU finish" } else { "CPU" }, &warning),
                    filter_notices,
                });
            };
        // The SDR rendition mode this job captured. When an HDR display is actively
        // requesting a GPU HDR master (`job.hdr.is_some()`) and the GPU supports
        // both passes, keep the GPU HDR-off SDR pass so GPU HDR master presentation
        // stays fast and unaffected; any Library thumbnail or Vectorscope frame
        // requested alongside a GPU HDR frame is rendered with Camera Raw SDR below
        // so stale HDR-off pixels are never stored under a Camera Raw key or shown
        // in the Vectorscope.
        processor.set_sdr_rendition(effective_sdr_rendition);
        let (side, hdr) = match job.overlay {
            Overlay::Threshold(side, hdr) => (Some(side), hdr),
            _ => (None, None),
        };
        processor.set_threshold(side);
        processor.set_threshold_hdr(hdr);
        processor.set_hdr_marks(job.hdr.and_then(|h| h.marks));
        processor.set_judged(judged(&job));
        let result = (|| -> anyhow::Result<()> {
            if job.cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            let stage = if job.region.is_some() {
                RenderStage::Region
            } else {
                RenderStage::Fit
            };
            // An SDR frame is published with its HDR master's frame, when one was asked
            // for and the GPU rendered it, so the viewport swaps both at once.
            let publish =
                |out: Output,
                 hdr: Option<gpu::HdrFrame>,
                 stage: RenderStage,
                 cache: bool,
                 gpu: bool,
                 gpu_camera_raw_sdr: bool,
                 filter_notices: Vec<develop::filters::FilterNotice>| match out {
                    Output::Pixels(out, judged) => {
                        publish_pixels(out.clone(), judged.clone(), stage, gpu, filter_notices);
                        let emitted = !job.cancel.load(Ordering::Relaxed);
                        let thumbnail_mode =
                            (emitted && job.thumbnail && stage == RenderStage::Fit)
                                .then_some(job.sdr_rendition);
                        (cache && emitted)
                            .then_some((Shot::Pixels(out, judged, job.hdr), thumbnail_mode))
                    }
                    Output::Frame(frame) => {
                        let hdr_lease = hdr.and_then(|h| {
                            Some(GpuHdrLease {
                                texture: h.texture,
                                job: job.hdr?,
                            })
                        });
                        let has_hdr = hdr_lease.is_some();
                        let frame_thumbnail = frame.thumbnail;
                        let frame_scope = frame.scope;
                        let (thumbnail, scope) = if job.cancel.load(Ordering::Relaxed) {
                            (None, None)
                        } else if gpu_camera_raw_sdr
                            && stage == RenderStage::Fit
                            && (job.thumbnail || job.scope)
                        {
                            let edge = if job.thumbnail { THUMBNAIL } else { SCOPE_EDGE };
                            let rendered = job.recipe.checked().ok().and_then(|checked| {
                                develop::render_camera_raw_sdr_preview_with_filters(
                                    &job.image,
                                    &checked,
                                    job.ai.as_ref(),
                                    edge,
                                    &job.filters,
                                    Cancel::new(&job.cancel),
                                )
                                .ok()
                            });
                            match rendered {
                                Some((out, _)) => {
                                    let scope =
                                        job.scope.then(|| (job.sdr_rendition, scope_frame(&out)));
                                    let thumb = job.thumbnail.then(|| {
                                        image::RgbImage::from_raw(out.width, out.height, out.rgb8())
                                    });
                                    (thumb.flatten(), scope)
                                }
                                None => (None, None),
                            }
                        } else {
                            (
                                frame_thumbnail
                                    .and_then(|(w, h, rgb)| image::RgbImage::from_raw(w, h, rgb)),
                                frame_scope.map(|s| (job.sdr_rendition, scope_bytes(s))),
                            )
                        };
                        let cached =
                            (cache && !job.cancel.load(Ordering::Relaxed)).then(|| Shot::Frame {
                                sdr: CachedLease::of(&frame.texture),
                                navigator: frame.navigator.as_ref().map(CachedLease::of),
                                hdr: hdr_lease.as_ref().map(|h| CachedHdrLease {
                                    lease: CachedLease::of(&h.texture),
                                    job: h.job,
                                }),
                                histogram: frame.histogram.clone(),
                                scope: scope.clone(),
                            });
                        let emitted = !job.cancel.load(Ordering::Relaxed);
                        let thumbnail_mode =
                            (emitted && thumbnail.is_some()).then_some(job.sdr_rendition);
                        if emitted {
                            let preview = if let Some((width, height, rgba)) = frame.pixels {
                                PreviewSurface::ReadbackRgba8 {
                                    width,
                                    height,
                                    rgba,
                                }
                            } else {
                                PreviewSurface::GpuLease {
                                    sdr: frame.texture,
                                    navigator: frame.navigator,
                                    hdr: hdr_lease,
                                }
                            };
                            emit(RenderEvent::Rendered {
                                id: job.id,
                                pane: job.pane,
                                preview,
                                histogram: frame.histogram,
                                thumbnail,
                                samples: frame
                                    .samples
                                    .and_then(|(w, h, rgb)| image::RgbImage::from_raw(w, h, rgb)),
                                scope: scope.map(|(_, frame)| frame),
                                stage,
                                status: status(stage, gpu_label(has_hdr), &warning),
                                filter_notices,
                            });
                        }
                        cached.map(|shot| (shot, thumbnail_mode))
                    }
                };
            // The HDR master's preview of a view an SDR frame was just presented for;
            // `None` where the GPU leaves it to the CPU master, or fails, which then
            // shows instead. Never the job's error: the SDR frame stands.
            let hdr_frame = |processor: &mut develop::PreviewRenderer,
                             sdr: &Output,
                             display: Option<&gpu::Display>,
                             render: HdrRender<'_>| {
                let headroom = job.hdr?.headroom;
                let display = display?;
                if !matches!(sdr, Output::Frame(_)) || job.cancel.load(Ordering::Relaxed) {
                    return None;
                }
                render(processor, headroom, display).ok().flatten()
            };
            let cached = if job.region.is_some() {
                &*zoomed
            } else {
                &*fit
            };
            if let Some(hit) = cached.as_ref().and_then(|s| {
                s.cached_hit(
                    &job,
                    effective_sdr_rendition,
                    gpu_hdr_active,
                    processor.gpu(),
                )
            }) {
                match hit {
                    CachedHit::Pixels(out, judged, filter_notices) => {
                        if gpu_camera_raw_sdr {
                            gpu_camera_raw_sdr = false;
                            effective_sdr_rendition = job.sdr_rendition;
                            processor.set_sdr_rendition(job.sdr_rendition);
                        }
                        publish_pixels(out, judged, stage, false, filter_notices);
                    }
                    CachedHit::Lease {
                        preview,
                        has_hdr,
                        histogram,
                        scope,
                        filter_notices,
                    } => emit(RenderEvent::Rendered {
                        id: job.id,
                        pane: job.pane,
                        preview,
                        histogram,
                        thumbnail: None,
                        samples: None,
                        scope: scope.filter(|_| job.scope),
                        stage,
                        status: status(stage, gpu_label(has_hdr), &warning),
                        filter_notices,
                    }),
                }
                *showing_region = job.region.is_some();
                if measures && job.region.is_some() && job.pane == Pane::After {
                    whole_histogram(
                        &job,
                        effective_sdr_rendition,
                        gpu_camera_raw_sdr,
                        processor,
                        fit,
                        whole_shown,
                        emit,
                    )?;
                }
                return Ok(());
            }
            if let Some(region) = job.region {
                let out = {
                    // While editing at 100%, a reduced preview keeps sliders responsive;
                    // a newer job cancels the full-resolution render that follows.
                    // Zooming in goes straight to the full region, over the enlarged Fit.
                    // So does a change of AI Denoise: its reduced preview would need the
                    // same full-size blend as the region, adding only a blurry frame.
                    let editing = *showing_region
                        && zoomed
                            .as_ref()
                            .is_some_and(|s| s.image.is(&job.image) && s.region == Some(region));
                    let ai_changed = zoomed.as_ref().is_some_and(|s| {
                        !Origin::is_ai(&s.ai, &job.ai)
                            || s.recipe.ai_denoise != job.recipe.ai_denoise
                            || s.recipe.ai_upscale != job.recipe.ai_upscale
                    });
                    if drafts && region_drafts.wanted(editing) && !ai_changed {
                        let mut out = processor.render_region_preview_to(
                            &job.image,
                            &job.recipe,
                            region,
                            Cancel::new(&job.cancel),
                            zoomed_display.as_ref(),
                        )?;
                        let hdr = hdr_frame(
                            processor,
                            &out,
                            zoomed_display.as_ref(),
                            &|p, headroom, display| {
                                p.render_hdr_region_preview_to(
                                    &job.image,
                                    &job.recipe,
                                    region,
                                    headroom,
                                    Cancel::new(&job.cancel),
                                    display,
                                )
                            },
                        );
                        if gpu_camera_raw_sdr
                            && hdr.is_none()
                            && !job.cancel.load(Ordering::Relaxed)
                        {
                            gpu_camera_raw_sdr = false;
                            effective_sdr_rendition = job.sdr_rendition;
                            processor.set_sdr_rendition(job.sdr_rendition);
                            out = processor.render_region_preview_to(
                                &job.image,
                                &job.recipe,
                                region,
                                Cancel::new(&job.cancel),
                                None,
                            )?;
                        }
                        let gpu = processor.used_gpu();
                        let notices = merge_filter_notices(
                            &job.filters.notices,
                            processor.take_filter_notices(),
                        );
                        publish(
                            out,
                            hdr,
                            RenderStage::Draft,
                            false,
                            gpu,
                            gpu_camera_raw_sdr,
                            notices,
                        );
                    }
                    let started = Instant::now();
                    let mut out = processor.render_to(
                        &job.image,
                        &job.recipe,
                        0,
                        Some(region),
                        Cancel::new(&job.cancel),
                        zoomed_display.as_ref(),
                    )?;
                    let hdr = hdr_frame(
                        processor,
                        &out,
                        zoomed_display.as_ref(),
                        &|p, headroom, display| {
                            p.render_hdr_to(
                                &job.image,
                                &job.recipe,
                                0,
                                Some(region),
                                headroom,
                                Cancel::new(&job.cancel),
                                display,
                            )
                        },
                    );
                    if gpu_camera_raw_sdr && hdr.is_none() && !job.cancel.load(Ordering::Relaxed) {
                        gpu_camera_raw_sdr = false;
                        effective_sdr_rendition = job.sdr_rendition;
                        processor.set_sdr_rendition(job.sdr_rendition);
                        out = processor.render_to(
                            &job.image,
                            &job.recipe,
                            0,
                            Some(region),
                            Cancel::new(&job.cancel),
                            None,
                        )?;
                    }
                    // Only a frame presented on the GPU is finished when it returns.
                    if measured {
                        let finished = matches!(out, Output::Frame(_));
                        if editing && !ai_changed {
                            region_drafts.rendered(started.elapsed(), finished);
                        } else {
                            region_drafts.rendered_cold(started.elapsed(), finished);
                        }
                    }
                    (out, hdr)
                };
                let (out, hdr) = out;
                let gpu = processor.used_gpu();
                let notices =
                    merge_filter_notices(&job.filters.notices, processor.take_filter_notices());
                *zoomed = publish(
                    out,
                    hdr,
                    RenderStage::Region,
                    true,
                    gpu,
                    gpu_camera_raw_sdr,
                    notices.clone(),
                )
                .map(|(out, thumbnail_mode)| {
                    Shown::new_with_mode(
                        &job,
                        effective_sdr_rendition,
                        thumbnail_mode,
                        out,
                        notices,
                    )
                });
                *showing_region = true;
                // Only the edit's histogram is shown. Skip if a newer edit is already
                // queued on lane 0 so rapid 100% slider drags are not stalled by a
                // superseded whole-photo histogram pass.
                if measures && job.pane == Pane::After && !pending.has_pending(0) {
                    whole_histogram(
                        &job,
                        effective_sdr_rendition,
                        gpu_camera_raw_sdr,
                        processor,
                        fit,
                        whole_shown,
                        emit,
                    )?;
                }
                return Ok(());
            }
            // While the whole photo is edited, a reduced preview keeps sliders
            // responsive on a GPU slower than they change; the full render follows.
            // Opening a photo or changing the view goes straight to the full render.
            let editing = !*showing_region
                && fit
                    .as_ref()
                    .is_some_and(|s| s.image.is(&job.image) && s.max_edge == job.max_edge);
            let draft = || {
                let (base, _) = develop::effective_base(&job.image, &job.recipe, job.ai.as_ref());
                let g = develop::Geometry::new(base, &job.recipe, job.max_edge);
                draft_edge(g.width, g.height)
            };
            if drafts
                && fit_drafts.wanted(editing)
                && let Some(edge) = draft()
            {
                let mut out = processor.render_to(
                    &job.image,
                    &job.recipe,
                    edge,
                    None,
                    Cancel::new(&job.cancel),
                    whole_draft.as_ref(),
                )?;
                let hdr = hdr_frame(
                    processor,
                    &out,
                    whole_draft.as_ref(),
                    &|p, headroom, display| {
                        p.render_hdr_to(
                            &job.image,
                            &job.recipe,
                            edge,
                            None,
                            headroom,
                            Cancel::new(&job.cancel),
                            display,
                        )
                    },
                );
                if gpu_camera_raw_sdr && hdr.is_none() && !job.cancel.load(Ordering::Relaxed) {
                    gpu_camera_raw_sdr = false;
                    effective_sdr_rendition = job.sdr_rendition;
                    processor.set_sdr_rendition(job.sdr_rendition);
                    out = processor.render_to(
                        &job.image,
                        &job.recipe,
                        edge,
                        None,
                        Cancel::new(&job.cancel),
                        None,
                    )?;
                }
                let gpu = processor.used_gpu();
                let notices =
                    merge_filter_notices(&job.filters.notices, processor.take_filter_notices());
                publish(
                    out,
                    hdr,
                    RenderStage::Draft,
                    false,
                    gpu,
                    gpu_camera_raw_sdr,
                    notices,
                );
            }
            let started = Instant::now();
            let mut out = processor.render_to(
                &job.image,
                &job.recipe,
                job.max_edge,
                None,
                Cancel::new(&job.cancel),
                whole.as_ref(),
            )?;
            let hdr = hdr_frame(processor, &out, whole.as_ref(), &|p, headroom, display| {
                p.render_hdr_to(
                    &job.image,
                    &job.recipe,
                    job.max_edge,
                    None,
                    headroom,
                    Cancel::new(&job.cancel),
                    display,
                )
            });
            if gpu_camera_raw_sdr && hdr.is_none() && !job.cancel.load(Ordering::Relaxed) {
                gpu_camera_raw_sdr = false;
                effective_sdr_rendition = job.sdr_rendition;
                processor.set_sdr_rendition(job.sdr_rendition);
                out = processor.render_to(
                    &job.image,
                    &job.recipe,
                    job.max_edge,
                    None,
                    Cancel::new(&job.cancel),
                    None,
                )?;
            }
            if measured {
                let finished = matches!(out, Output::Frame(_));
                if editing {
                    fit_drafts.rendered(started.elapsed(), finished);
                } else {
                    fit_drafts.rendered_cold(started.elapsed(), finished);
                }
            }
            let gpu = processor.used_gpu();
            let notices =
                merge_filter_notices(&job.filters.notices, processor.take_filter_notices());
            *fit = publish(
                out,
                hdr,
                RenderStage::Fit,
                true,
                gpu,
                gpu_camera_raw_sdr,
                notices.clone(),
            )
            .map(|(out, thumbnail_mode)| {
                Shown::new_with_mode(&job, effective_sdr_rendition, thumbnail_mode, out, notices)
            });
            *showing_region = false;
            Ok(())
        })();
        if let Err(e) = result
            && !job.cancel.load(Ordering::Relaxed)
        {
            emit(RenderEvent::Failed {
                id: job.id,
                pane: job.pane,
                error: e.to_string(),
            });
        }
    }
}

/// Merges static resolve-time filter notices with runtime execution faults so
/// a runtime fault overrides any lower-severity static notice (such as
/// `DisabledExtension`) for the same `(mask_group, instance_id)`.
fn merge_filter_notices(
    static_notices: &[develop::filters::FilterNotice],
    runtime_notices: Vec<develop::filters::FilterNotice>,
) -> Vec<develop::filters::FilterNotice> {
    if runtime_notices.is_empty() {
        return static_notices.to_vec();
    }
    let mut merged = Vec::with_capacity(static_notices.len() + runtime_notices.len());
    for s in static_notices {
        if !runtime_notices
            .iter()
            .any(|r| r.mask_group == s.mask_group && r.instance_id == s.instance_id)
        {
            merged.push(s.clone());
        }
    }
    for r in runtime_notices {
        if !merged
            .iter()
            .any(|m| m.mask_group == r.mask_group && m.instance_id == r.instance_id)
        {
            merged.push(r);
        }
    }
    merged
}

type Histogram = Box<crate::rendered::Histogram>;
/// A whole photo's histogram (keyed by the effective SDR rendition mode that
/// judged it), its frame for the vectorscope tagged with the requested SDR
/// rendition mode that rendered it, and what they were rendered from.
type WholeHistogram = (
    Origin,
    Option<Origin>,
    Recipe,
    Option<develop::MeasureCrop>,
    // The resolved extension filters cache key.
    [u8; 32],
    // The effective SDR rendition mode that judged `Histogram`.
    crate::model::hdr::SdrRenditionMode,
    // The Fit size it was measured at.
    u32,
    Histogram,
    Option<(crate::model::hdr::SdrRenditionMode, ScopeFrame)>,
);

/// Whether a cached [`WholeHistogram`] entry satisfies `job` at
/// `effective_sdr_rendition`: the histogram must have been judged under
/// `effective_sdr_rendition`, and if `job.scope` is requested, the cached scope
/// must have been rendered under `job.sdr_rendition`.
fn whole_histogram_matches(
    entry: &WholeHistogram,
    job: &RenderJob,
    effective_sdr_rendition: crate::model::hdr::SdrRenditionMode,
) -> bool {
    let (image, ai, recipe, measure_crop, filters_key, hist_mode, max_edge, _, scope) = entry;
    image.is(&job.image)
        && Origin::is_ai(ai, &job.ai)
        && *recipe == job.recipe
        && *measure_crop == job.measure_crop
        && *filters_key == job.filters.cache_key()
        && *hist_mode == effective_sdr_rendition
        && *max_edge == job.max_edge
        && (!job.scope
            || scope
                .as_ref()
                .is_some_and(|(scope_mode, _)| *scope_mode == job.sdr_rendition))
}

/// At 100% the view shows a region, but the histogram and the vectorscope
/// describe the whole photo, as Lightroom's do: from the Fit render of the same
/// edit when there is one, and otherwise from a render at the Fit's size, which
/// reuses the Fit view's cached stages.
fn whole_histogram(
    job: &RenderJob,
    effective_sdr_rendition: crate::model::hdr::SdrRenditionMode,
    gpu_camera_raw_sdr: bool,
    processor: &mut develop::PreviewRenderer,
    fit: &Option<Shown>,
    whole: &mut Option<WholeHistogram>,
    emit: &impl Fn(RenderEvent),
) -> anyhow::Result<()> {
    let job_filters_key = job.filters.cache_key();
    let kept = whole
        .as_ref()
        .filter(|entry| whole_histogram_matches(entry, job, effective_sdr_rendition));
    // Only a Fit render that measures the edit ([`Overlay::measures`]).
    let fitted = fit.as_ref().filter(|s| {
        s.image.is(&job.image)
            && Origin::is_ai(&s.ai, &job.ai)
            && s.recipe == job.recipe
            && s.measure_crop == job.measure_crop
            && s.filters_key == job_filters_key
            && s.sdr_rendition == effective_sdr_rendition
            && s.max_edge == job.max_edge
            && s.overlay.measures()
            && match &s.out {
                // A threshold view's pixels are the view's: no vectorscope of the photo.
                Shot::Pixels(..) => !s.overlay.replaces_photo() || !job.scope,
                Shot::Frame { scope, .. } => {
                    !job.scope
                        || gpu_camera_raw_sdr
                        || scope
                            .as_ref()
                            .is_some_and(|(mode, _)| *mode == job.sdr_rendition)
                }
            }
    });
    let (histogram, scope) = if let Some((.., histogram, scope)) = kept {
        (histogram.clone(), scope.clone())
    } else if let Some(shown) = fitted {
        match &shown.out {
            Shot::Pixels(out, judged, _) => (
                judged.histogram.clone(),
                (job.scope && !gpu_camera_raw_sdr).then(|| (job.sdr_rendition, scope_frame(out))),
            ),
            Shot::Frame {
                histogram, scope, ..
            } => (
                histogram.clone(),
                scope
                    .as_ref()
                    .filter(|(mode, _)| *mode == job.sdr_rendition)
                    .cloned(),
            ),
        }
    } else if !job.scope || gpu_camera_raw_sdr {
        // The histogram alone: the photo judged on the GPU (reading back 3 KB) or CPU,
        // with no sRGB render for a vectorscope.
        let histogram = processor.judge_histogram(
            &job.image,
            &job.recipe,
            job.max_edge,
            Cancel::new(&job.cancel),
        )?;
        let _ = processor.take_filter_notices();
        (histogram, None)
    } else {
        processor.set_judged(true);
        let Output::Pixels(out, judged) = processor.render_to(
            &job.image,
            &job.recipe,
            job.max_edge,
            None,
            Cancel::new(&job.cancel),
            None,
        )?
        else {
            anyhow::bail!("A render without a display gave a frame");
        };
        let _ = processor.take_filter_notices();
        (
            judged.histogram,
            job.scope.then(|| (job.sdr_rendition, scope_frame(&out))),
        )
    };
    let scope = if job.scope && gpu_camera_raw_sdr && scope.is_none() {
        job.recipe
            .checked()
            .ok()
            .and_then(|checked| {
                develop::render_camera_raw_sdr_preview_with_filters(
                    &job.image,
                    &checked,
                    job.ai.as_ref(),
                    SCOPE_EDGE,
                    &job.filters,
                    Cancel::new(&job.cancel),
                )
                .ok()
            })
            .map(|(out, _)| (job.sdr_rendition, scope_frame(&out)))
    } else {
        scope
    };
    *whole = Some((
        Origin::of(&job.image),
        Origin::of_ai(&job.ai),
        job.recipe.clone(),
        job.measure_crop,
        job_filters_key,
        effective_sdr_rendition,
        job.max_edge,
        histogram.clone(),
        scope.clone(),
    ));
    let emit_scope = scope.filter(|_| job.scope).map(|(_, frame)| frame);
    if !job.cancel.load(Ordering::Relaxed) {
        emit(RenderEvent::Histogram {
            id: job.id,
            histogram,
            scope: emit_scope,
        });
    }
    Ok(())
}

/// The `[x, y, w, h]` area of `image`.
fn crop(image: &crate::rendered::Rendered, [x, y, w, h]: [u32; 4]) -> crate::rendered::Rendered {
    let width = image.width as usize;
    let pixels = (y as usize..(y + h) as usize)
        .flat_map(|row| {
            let start = row * width + x as usize;
            image.pixels[start..start + w as usize].iter().copied()
        })
        .collect();
    crate::rendered::Rendered {
        width: w,
        height: h,
        pixels,
    }
}
/// The `[x, y, w, h]` area of 8-bit RGB `rgb`, `width` pixels wide.
fn crop_rgb(rgb: &[u8], width: u32, [x, y, w, h]: [u32; 4]) -> Vec<u8> {
    let width = width as usize;
    (y as usize..(y + h) as usize)
        .flat_map(|row| {
            let start = 3 * (row * width + x as usize);
            rgb[start..start + 3 * w as usize].iter().copied()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_data::{CameraImage, Metadata};
    use rawmakase_cancel::Cancel;
    use std::sync::{Arc, atomic::AtomicBool, mpsc};

    fn cpu_renderer() -> (Renderer, mpsc::Receiver<RenderEvent>) {
        let (tx, rx) = mpsc::channel();
        let worker = start(
            move |event| {
                let _ = tx.send(event);
            },
            RenderBackend::Cpu,
        );
        (worker, rx)
    }

    fn image() -> Arc<CameraImage> {
        image_of(240, 160)
    }
    fn image_of(w: u32, h: u32) -> Arc<CameraImage> {
        Arc::new(CameraImage {
            recovered: Default::default(),
            width: w,
            height: h,
            pixels: (0..w * h)
                .map(|i| {
                    let v = 0.2 + 0.1 * ((i % w) as f32 * 0.2).sin();
                    [v * 1.1, v, v * 0.8]
                })
                .collect(),
            metadata: Metadata {
                width: w,
                height: h,
                wb: [1.; 3],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        })
    }
    /// Renders one job and returns its published stages and final pixels.
    fn run(
        worker: &Renderer,
        rx: &mpsc::Receiver<RenderEvent>,
        id: u64,
        image: &Arc<CameraImage>,
        recipe: &Recipe,
        region: Option<[u32; 4]>,
    ) -> Vec<(RenderStage, Vec<[f32; 3]>)> {
        run_in(worker, rx, Pane::After, id, image, recipe, region)
    }
    /// `run`, for `pane`.
    fn run_in(
        worker: &Renderer,
        rx: &mpsc::Receiver<RenderEvent>,
        pane: Pane,
        id: u64,
        image: &Arc<CameraImage>,
        recipe: &Recipe,
        region: Option<[u32; 4]>,
    ) -> Vec<(RenderStage, Vec<[f32; 3]>)> {
        run_at(worker, rx, pane, id, image, recipe, region, 60, None)
    }
    /// `run_in`, for a view whose Fit has the long edge `max_edge`.
    #[expect(clippy::too_many_arguments)]
    fn run_at(
        worker: &Renderer,
        rx: &mpsc::Receiver<RenderEvent>,
        pane: Pane,
        id: u64,
        image: &Arc<CameraImage>,
        recipe: &Recipe,
        region: Option<[u32; 4]>,
        max_edge: u32,
        ai: Option<develop::AiSource>,
    ) -> Vec<(RenderStage, Vec<[f32; 3]>)> {
        worker.submit(RenderJob {
            drafts: true,
            id,
            pane,
            image: image.clone(),
            max_edge,
            cancel: Arc::new(AtomicBool::new(false)),
            recipe: recipe.clone(),
            region,
            monitor: None,
            clipping: crate::rendered::ClipOverlay::NONE,
            navigator: region.is_none(),
            thumbnail: false,
            samples: false,
            scope: false,
            overlay: Default::default(),
            ai,
            hdr: None,
            measure_crop: None,
            filters: Arc::new(develop::filters::ResolvedFilters::none()),
            sdr_rendition: Default::default(),
        });
        let mut stages = Vec::new();
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                RenderEvent::Rendered {
                    preview: PreviewSurface::CpuRgb8 { image, .. },
                    stage,
                    id: i,
                    pane: p,
                    ..
                } if i == id && p == pane => {
                    stages.push((stage, image.pixels));
                    if stage != RenderStage::Draft {
                        return stages;
                    }
                }
                RenderEvent::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
    }
    /// A pane's kept frames name the photo they show without keeping it. Once the
    /// document has let go of a photo its pixels are freed, though the edit's pane
    /// last showed it at 100%, the Before pane showed it too, and the photo opened
    /// next has only been shown at Fit. Held by those frames, a 61-megapixel photo's
    /// 1.4 GB stayed until each pane rendered that view of another photo.
    #[test]
    fn a_photo_left_is_freed_though_panes_last_showed_it() {
        let (worker, rx) = cpu_renderer();
        let recipe = Recipe::default();
        let region = Some([10, 10, 80, 60]);
        let first = image();
        run(&worker, &rx, 1, &first, &recipe, None);
        run(&worker, &rx, 2, &first, &recipe, region);
        run_in(&worker, &rx, Pane::Before, 3, &first, &recipe, None);
        // The frames kept still answer for the photo while it is open: the 100%
        // view again is the one kept, shown at once with no reduced preview.
        assert_eq!(run(&worker, &rx, 4, &first, &recipe, region).len(), 1);
        let left = Arc::downgrade(&first);
        drop(first);
        let second = image_of(200, 120);
        run(&worker, &rx, 5, &second, &recipe, None);
        // The worker lets go of a job once it has reported it.
        let deadline = Instant::now() + std::time::Duration::from_secs(20);
        while left.strong_count() > 0 && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(left.strong_count(), 0, "the photo left is still held");
    }
    /// At 100%, a change of AI Denoise (its Amount, or a new result) renders the full
    /// region at once: a reduced preview would need the same full-size blend first, so
    /// it only adds a blurry frame before the sharp one (the view "bounced" while the
    /// Amount slider moved). Other edits still show one first.
    #[test]
    fn ai_denoise_changes_at_100_percent_show_no_reduced_preview() {
        let (worker, rx) = cpu_renderer();
        let image = image();
        let ai = develop::AiSource::recover((*image_of(240, 160)).clone(), Cancel::NEVER).unwrap();
        let mut recipe = Recipe::default();
        recipe.ai_denoise.enabled = true;
        recipe.ai_denoise.amount = 0.5;
        let region = Some([10, 10, 80, 60]);
        let run = |id, recipe: &Recipe, ai: &develop::AiSource| {
            run_at(
                &worker,
                &rx,
                Pane::After,
                id,
                &image,
                recipe,
                region,
                60,
                Some(ai.clone()),
            )
        };
        assert_eq!(run(1, &recipe, &ai).len(), 1);
        recipe.ai_denoise.amount = 0.6;
        let moved = run(2, &recipe, &ai);
        assert_eq!(moved.len(), 1, "no reduced preview while Amount moves");
        assert_eq!(moved[0].0, RenderStage::Region);
        // A new result (the final one after a partial) is rendered at once too.
        let next = develop::AiSource::recover((*image).clone(), Cancel::NEVER).unwrap();
        assert_eq!(run(3, &recipe, &next).len(), 1);
        // Any other edit still shows a reduced preview first.
        recipe.exposure = 0.5;
        let edited = run(4, &recipe, &next);
        assert_eq!(edited.len(), 2);
        assert_eq!(edited[0].0, RenderStage::Draft);
    }
    /// At 100% the whole photo's histogram follows the AI Denoise result: one that
    /// arrives (or replaces a partial one) with the edit unchanged is not answered with
    /// the histogram kept from before it.
    #[test]
    fn the_whole_histogram_at_100_percent_follows_the_ai_result() {
        let (worker, rx) = cpu_renderer();
        let image = image();
        let brighter = Arc::new(CameraImage {
            pixels: image.pixels.iter().map(|p| p.map(|v| v * 2.)).collect(),
            ..(*image).clone()
        });
        let ai = develop::AiSource::recover((*brighter).clone(), Cancel::NEVER).unwrap();
        let mut recipe = Recipe::default();
        recipe.ai_denoise.enabled = true;
        recipe.ai_denoise.amount = 1.;
        let region = Some([10, 10, 80, 60]);
        let histogram = |id, ai: Option<develop::AiSource>| {
            run_at(
                &worker,
                &rx,
                Pane::After,
                id,
                &image,
                &recipe,
                region,
                60,
                ai,
            );
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Histogram {
                        id: i, histogram, ..
                    } if i == id => return histogram,
                    _ => {}
                }
            }
        };
        let waiting = histogram(1, None);
        let ready = histogram(2, Some(ai));
        assert!(
            *ready != *waiting,
            "the result's histogram, not the one from before it"
        );
    }
    #[test]
    fn switching_views_shows_the_previous_images_without_drafts() {
        let (worker, rx) = cpu_renderer();
        let image = image();
        let mut recipe = Recipe::default();
        let region = Some([10, 10, 80, 60]);
        let fit = run(&worker, &rx, 1, &image, &recipe, None);
        assert_eq!(fit.len(), 1);
        // Zooming in renders the full region directly.
        let zoomed = run(&worker, &rx, 2, &image, &recipe, region);
        assert_eq!(zoomed.len(), 1);
        // Back to Fit and 100% again: the same images, no drafts.
        assert_eq!(run(&worker, &rx, 3, &image, &recipe, None), fit);
        assert_eq!(run(&worker, &rx, 4, &image, &recipe, region), zoomed);
        // Editing at 100% shows a reduced preview first.
        recipe.exposure = 0.5;
        let edited = run(&worker, &rx, 5, &image, &recipe, region);
        assert_eq!(edited.len(), 2);
        assert_eq!(edited[0].0, RenderStage::Draft);
        // Back to Fit after the edit: the new Fit, without drafts; the viewport keeps
        // showing its previous Fit under the region until then.
        let back = run(&worker, &rx, 6, &image, &recipe, None);
        assert_eq!(back.len(), 1);
        assert_ne!(back[0].1, fit[0].1);
    }
    #[test]
    fn editing_the_whole_photo_shows_a_reduced_preview_first() {
        let (worker, rx) = cpu_renderer();
        let image = image_of(1800, 1200);
        let mut recipe = Recipe::default();
        let fit = |id, recipe: &Recipe, edge| {
            run_at(
                &worker,
                &rx,
                Pane::After,
                id,
                &image,
                recipe,
                None,
                edge,
                None,
            )
        };
        // Opening the photo renders the full Fit directly.
        assert_eq!(fit(1, &recipe, 1500).len(), 1);
        // Editing it: a reduced preview, then the full Fit (the CPU is never quick).
        recipe.exposure = 0.5;
        let edited = fit(2, &recipe, 1500);
        assert_eq!(edited.len(), 2);
        assert_eq!(edited[0].0, RenderStage::Draft);
        assert_eq!(edited[1].0, RenderStage::Fit);
        // A view of another size, the window resized say, goes straight to the full render.
        recipe.exposure = 0.7;
        assert_eq!(fit(3, &recipe, 1100).len(), 1);
        // At that size the whole photo is under a megapixel: no reduced preview.
        recipe.exposure = 0.6;
        assert_eq!(fit(4, &recipe, 1100).len(), 1);
        // Cropped square, the same long edge renders more than a megapixel.
        recipe.crop = [1. / 6., 0., 5. / 6., 1.];
        let cropped = fit(5, &recipe, 1100);
        assert_eq!(cropped.len(), 2);
        assert_eq!(cropped[0].0, RenderStage::Draft);
    }
    /// A part's overlay tints what that part alone covers: here one that is
    /// subtracted from the whole photo, leaving the mask itself nothing to tint.
    #[test]
    fn a_parts_overlay_tints_what_the_part_alone_covers() {
        use crate::model::masks::{MaskComponent, MaskGroup, MaskOp, MaskShape};
        let (worker, rx) = cpu_renderer();
        let image = image_of(60, 40);
        let whole = MaskComponent::new(MaskShape::EntireImage);
        let recipe = Recipe {
            masks: vec![MaskGroup {
                components: vec![
                    whole.clone(),
                    MaskComponent {
                        op: MaskOp::Subtract,
                        ..whole
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };
        let shown = |id, overlay| {
            worker.submit(RenderJob {
                drafts: false,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge: 60,
                cancel: Default::default(),
                recipe: recipe.clone(),
                region: None,
                monitor: None,
                clipping: crate::rendered::ClipOverlay::NONE,
                navigator: false,
                thumbnail: false,
                samples: false,
                scope: false,
                overlay,
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(60)).unwrap() {
                    RenderEvent::Rendered {
                        id: of,
                        preview: PreviewSurface::CpuRgb8 { display_rgb, .. },
                        ..
                    } if of == id => return display_rgb,
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        let of = |component| Overlay::Mask {
            index: 0,
            component,
            color: [230, 40, 40],
            opacity: 0.5,
        };
        let plain = shown(1, Overlay::None);
        assert_eq!(shown(2, of(None)), plain);
        let part = shown(3, of(Some(1)));
        assert_ne!(part, plain);
        assert_eq!(shown(4, of(Some(0))), part, "both cover the whole photo");
        assert_eq!(shown(5, of(Some(2))), plain, "no such part");
    }
    /// With reduced previews off (Preferences > General > Develop), an edit shows its
    /// full render alone, at Fit and at 100%, on a renderer slow enough to want them.
    #[test]
    fn a_job_without_drafts_shows_full_renders_alone() {
        let (worker, rx) = cpu_renderer();
        let image = image_of(1800, 1200);
        let stages = |id, exposure, region, drafts| {
            worker.submit(RenderJob {
                drafts,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge: 1500,
                cancel: Default::default(),
                recipe: Recipe {
                    exposure,
                    ..Default::default()
                },
                region,
                monitor: None,
                clipping: crate::rendered::ClipOverlay::NONE,
                navigator: false,
                thumbnail: false,
                samples: false,
                scope: false,
                overlay: Overlay::None,
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
            let mut stages = Vec::new();
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(60)).unwrap() {
                    RenderEvent::Rendered { id: of, stage, .. } if of == id => {
                        stages.push(stage);
                        if stage != RenderStage::Draft {
                            return stages;
                        }
                    }
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        assert_eq!(stages(1, 0., None, true), [RenderStage::Fit]);
        assert_eq!(
            stages(2, 0.1, None, true),
            [RenderStage::Draft, RenderStage::Fit],
            "slow enough for a reduced preview"
        );
        assert_eq!(stages(3, 0.2, None, false), [RenderStage::Fit]);
        let region = Some([100, 100, 800, 600]);
        assert_eq!(stages(4, 0.2, region, true), [RenderStage::Region]);
        assert_eq!(
            stages(5, 0.3, region, true),
            [RenderStage::Draft, RenderStage::Region]
        );
        assert_eq!(stages(6, 0.4, region, false), [RenderStage::Region]);
    }
    #[test]
    fn before_renders_beside_the_edit_keep_the_edits_views() {
        let (worker, rx) = cpu_renderer();
        let image = image();
        let mut recipe = Recipe::default();
        let before = Recipe {
            exposure: -1.,
            ..Default::default()
        };
        let region = Some([10, 10, 80, 60]);
        run(&worker, &rx, 1, &image, &recipe, region);
        // Before at 100%, then at Fit, between the edit's renders.
        run_in(&worker, &rx, Pane::Before, 1, &image, &before, region);
        let shown = run_in(&worker, &rx, Pane::Before, 2, &image, &before, None);
        // The edit is still being edited at 100%: a reduced preview first, as alone.
        recipe.exposure = 0.5;
        let edited = run(&worker, &rx, 2, &image, &recipe, region);
        assert_eq!(edited[0].0, RenderStage::Draft);
        // And Before's Fit is still its own, without drafts.
        assert_eq!(
            run_in(&worker, &rx, Pane::Before, 3, &image, &before, None),
            shown
        );
    }
    /// Before and the reference queue in lanes of their own: neither's job
    /// replaces the other's, only a newer one of its own.
    #[test]
    fn before_and_the_reference_keep_their_own_jobs() {
        let (taken, taking) = mpsc::channel();
        let (release, held) = mpsc::channel();
        let worker = holding(taken, held);
        let image = image();
        let job = |pane, id| RenderJob {
            drafts: true,
            id,
            pane,
            image: image.clone(),
            max_edge: 60,
            cancel: Arc::new(AtomicBool::new(false)),
            recipe: Recipe::default(),
            region: None,
            monitor: None,
            clipping: crate::rendered::ClipOverlay::NONE,
            navigator: false,
            thumbnail: false,
            samples: false,
            scope: false,
            overlay: Default::default(),
            ai: None,
            hdr: None,
            measure_crop: None,
            filters: Arc::new(develop::filters::ResolvedFilters::none()),
            sdr_rendition: Default::default(),
        };
        // The edit's job holds the thread, so the others wait in their lanes.
        assert_eq!(worker.submit(job(Pane::After, 1)), None);
        assert_eq!(taking.recv().unwrap(), 1);
        assert_eq!(worker.submit(job(Pane::Before, 2)), None);
        assert_eq!(worker.submit(job(Pane::Reference, 3)), None);
        assert_eq!(worker.submit(job(Pane::Reference, 4)), Some(3));
        drop(release);
        let mut ran = [taking.recv().unwrap(), taking.recv().unwrap()];
        ran.sort();
        assert_eq!(ran, [2, 4]);
    }
    #[test]
    fn a_panicking_render_fails_and_the_next_one_succeeds() {
        let (worker, rx) = cpu_renderer();
        let recipe = Recipe::default();
        // Fewer pixels than its size says: indexing it panics.
        let mut broken = (*image()).clone();
        broken.pixels = broken.pixels[..10].to_vec().into();
        worker.submit(RenderJob {
            drafts: true,
            id: 1,
            pane: Pane::After,
            image: Arc::new(broken),
            max_edge: 60,
            cancel: Arc::new(AtomicBool::new(false)),
            recipe: recipe.clone(),
            region: None,
            monitor: None,
            clipping: crate::rendered::ClipOverlay::NONE,
            navigator: true,
            thumbnail: false,
            samples: false,
            scope: false,
            overlay: Default::default(),
            ai: None,
            hdr: None,
            measure_crop: None,
            filters: Arc::new(develop::filters::ResolvedFilters::none()),
            sdr_rendition: Default::default(),
        });
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                RenderEvent::Failed { id: 1, pane, .. } => {
                    assert_eq!(pane, Pane::After);
                    break;
                }
                RenderEvent::Rendered { id: 1, .. } => panic!("the broken image rendered"),
                _ => {}
            }
        }
        assert_eq!(run(&worker, &rx, 2, &image(), &recipe, None).len(), 1);
    }
    #[test]
    fn the_histogram_describes_the_whole_photo_at_100_percent() {
        let (worker, rx) = cpu_renderer();
        let image = image();
        let mut recipe = Recipe::default();
        let region = Some([10, 10, 80, 60]);
        // The histogram each job ends with, as the app keeps it.
        let histogram = |id: u64, recipe: &Recipe, region: Option<[u32; 4]>| {
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge: 60,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: recipe.clone(),
                region,
                monitor: None,
                clipping: crate::rendered::ClipOverlay::NONE,
                navigator: region.is_none(),
                thumbnail: false,
                samples: false,
                scope: false,
                overlay: Default::default(),
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Rendered {
                        id: i,
                        stage,
                        histogram,
                        ..
                    } if i == id && region.is_none() && stage != RenderStage::Draft => {
                        return histogram;
                    }
                    RenderEvent::Histogram {
                        id: i, histogram, ..
                    } if i == id => return histogram,
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        let fit = histogram(1, &recipe, None);
        assert_eq!(histogram(2, &recipe, region), fit);
        // Edited at 100%: the whole photo's new histogram, as Fit then shows it.
        recipe.exposure = 0.5;
        let edited = histogram(3, &recipe, region);
        assert_ne!(edited, fit);
        assert_eq!(histogram(4, &recipe, None), edited);
    }
    /// The histogram and the clipping warnings of pixels rendered on the CPU judge
    /// the photo in Melissa RGB, as the engine judges it, not the sRGB it is shown
    /// in: a green Saturation pushes beyond sRGB, which crushes it in sRGB's red.
    #[test]
    fn pixels_are_judged_in_melissa_rgb() {
        let (worker, rx) = cpu_renderer();
        let mut image = (*image()).clone();
        for p in &mut image.pixels {
            *p = [0.08, 0.3, 0.12];
        }
        let image = Arc::new(image);
        let recipe = Recipe {
            saturation: 1.,
            exposure: 1.5,
            ..Default::default()
        };
        let clipping = crate::rendered::ClipOverlay {
            shadows: true,
            highlights: true,
        };
        let Ok(Output::Pixels(photo, judged)) = develop::PreviewRenderer::default().render_to(
            &image,
            &recipe,
            60,
            None,
            Cancel::NEVER,
            None,
        ) else {
            panic!("pixels");
        };
        assert_ne!(
            photo.histogram(),
            *judged.histogram,
            "sRGB judges otherwise"
        );
        let mut expected = photo.rgb8();
        clipping.paint(&mut expected, &judged);
        worker.submit(RenderJob {
            drafts: true,
            id: 1,
            pane: Pane::After,
            image,
            max_edge: 60,
            cancel: Arc::new(AtomicBool::new(false)),
            recipe,
            region: None,
            monitor: None,
            clipping,
            navigator: false,
            thumbnail: false,
            samples: false,
            scope: false,
            overlay: Default::default(),
            ai: None,
            hdr: None,
            measure_crop: None,
            filters: Arc::new(develop::filters::ResolvedFilters::none()),
            sdr_rendition: Default::default(),
        });
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                RenderEvent::Rendered {
                    id: 1,
                    preview: PreviewSurface::CpuRgb8 { display_rgb, .. },
                    histogram,
                    stage,
                    ..
                } if stage != RenderStage::Draft => {
                    assert_eq!(histogram, judged.histogram);
                    assert_eq!(display_rgb, expected);
                    break;
                }
                RenderEvent::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
    }
    /// Pixels rendered on the CPU are judged only where a histogram or warnings show:
    /// a 100% region's own histogram is never shown (the whole photo's is), nor is
    /// Before's, so with the warnings off they render once, unjudged. Kept and asked
    /// for again with the warnings on, they are judged.
    #[test]
    fn pixels_are_judged_only_where_they_are_measured() {
        let (worker, rx) = cpu_renderer();
        let image = image();
        let recipe = Recipe {
            exposure: -2.5,
            blacks: -1.,
            ..Default::default()
        };
        let warned = crate::rendered::ClipOverlay {
            shadows: true,
            ..crate::rendered::ClipOverlay::NONE
        };
        let rendered = |id: u64,
                        pane: Pane,
                        region: Option<[u32; 4]>,
                        clipping: crate::rendered::ClipOverlay| {
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane,
                image: image.clone(),
                max_edge: 60,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: recipe.clone(),
                region,
                monitor: None,
                clipping,
                navigator: false,
                thumbnail: false,
                samples: false,
                scope: false,
                overlay: Default::default(),
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Rendered {
                        id: i,
                        preview: PreviewSurface::CpuRgb8 { display_rgb, .. },
                        histogram,
                        stage,
                        ..
                    } if i == id && stage != RenderStage::Draft => {
                        return (display_rgb, histogram);
                    }
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        let mut id = 0;
        for (pane, region) in [(Pane::After, Some([10, 10, 80, 60])), (Pane::Before, None)] {
            id += 1;
            let (_, unjudged) = rendered(id, pane, region, crate::rendered::ClipOverlay::NONE);
            assert_eq!(
                *unjudged,
                crate::rendered::Histogram::EMPTY,
                "{pane:?}: not judged"
            );
            id += 1;
            let (rgb, _) = rendered(id, pane, region, warned);
            assert!(
                rgb.as_chunks::<3>()
                    .0
                    .contains(&crate::rendered::ClipOverlay::SHADOW_COLOR),
                "{pane:?}: the warnings show"
            );
        }
    }
    /// A threshold view at 100% shows no warnings, and its region's histogram is never
    /// shown: with J on, its pixels on the CPU aren't judged.
    #[test]
    fn a_threshold_views_region_is_not_judged() {
        use crate::rendered::ClipSide;
        let (worker, rx) = cpu_renderer();
        worker.submit(RenderJob {
            drafts: true,
            id: 1,
            pane: Pane::After,
            image: image(),
            max_edge: 60,
            cancel: Arc::new(AtomicBool::new(false)),
            recipe: Recipe::default(),
            region: Some([10, 10, 80, 60]),
            monitor: None,
            clipping: crate::rendered::ClipOverlay {
                shadows: true,
                highlights: true,
            },
            navigator: false,
            thumbnail: false,
            samples: false,
            scope: false,
            overlay: Overlay::Threshold(ClipSide::Highlights, None),
            ai: None,
            hdr: None,
            measure_crop: None,
            filters: Arc::new(develop::filters::ResolvedFilters::none()),
            sdr_rendition: Default::default(),
        });
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                RenderEvent::Rendered {
                    id: 1,
                    histogram,
                    stage: RenderStage::Region,
                    ..
                } => {
                    assert_eq!(*histogram, crate::rendered::Histogram::EMPTY);
                    break;
                }
                RenderEvent::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
    }
    /// A kept render serves the same job again, warnings on or off, unless it wasn't
    /// judged and the job shows warnings: a view in place of the photo shows none, so
    /// its kept render serves it with J on.
    #[test]
    fn a_kept_render_serves_its_job_unless_it_lacks_warnings_shown() {
        use crate::develop::sharpening::SharpeningPreview;
        use crate::rendered::{ClipOverlay, ClipSide};
        let shared_image = image();
        let job = |region: Option<[u32; 4]>, overlay: Overlay, clipping: ClipOverlay| RenderJob {
            drafts: true,
            id: 1,
            pane: Pane::After,
            image: Arc::clone(&shared_image),
            max_edge: 60,
            cancel: Arc::new(AtomicBool::new(false)),
            recipe: Recipe::default(),
            region,
            monitor: None,
            clipping,
            navigator: false,
            thumbnail: false,
            samples: false,
            scope: false,
            overlay,
            ai: None,
            hdr: None,
            measure_crop: None,
            filters: Arc::new(develop::filters::ResolvedFilters::none()),
            sdr_rendition: Default::default(),
        };
        let warned = ClipOverlay {
            highlights: true,
            ..ClipOverlay::NONE
        };
        let pixels_for = |hdr: Option<HdrJob>| {
            Shot::Pixels(
                crate::rendered::Rendered {
                    width: 1,
                    height: 1,
                    pixels: vec![[0.5; 3]],
                },
                Default::default(),
                hdr,
            )
        };
        let pixels = || pixels_for(None);
        let region = Some([10, 10, 80, 60]);
        for (region, overlay) in [
            (None, Overlay::Sharpening(SharpeningPreview::Radius)),
            (region, Overlay::Sharpening(SharpeningPreview::Radius)),
            (region, Overlay::Threshold(ClipSide::Highlights, None)),
        ] {
            let asked = job(region, overlay, warned);
            let kept = Shown::new(&asked, pixels(), Vec::new());
            assert!(
                kept.cached_hit(&asked, asked.sdr_rendition, false, None)
                    .is_some(),
                "{region:?} {overlay:?}"
            );
        }
        let unjudged = Shown::new(
            &job(region, Overlay::None, ClipOverlay::NONE),
            pixels(),
            Vec::new(),
        );
        let warned_job = job(region, Overlay::None, warned);
        assert!(
            unjudged
                .cached_hit(&warned_job, warned_job.sdr_rendition, false, None)
                .is_none()
        );
        // A cached CPU `Shot::Pixels` entry rendered in `HdrOff` must never serve a
        // `CameraRaw` job, even when `effective_sdr_rendition == HdrOff` under
        // `gpu_hdr_active`.
        let mut cr_job = job(None, Overlay::None, ClipOverlay::NONE);
        cr_job.sdr_rendition = crate::model::hdr::SdrRenditionMode::CameraRaw;
        let gpu_hdr_fallback = Shown::new_with_mode(
            &cr_job,
            crate::model::hdr::SdrRenditionMode::HdrOff,
            None,
            pixels(),
            Vec::new(),
        );
        assert!(
            gpu_hdr_fallback
                .cached_hit(
                    &cr_job,
                    crate::model::hdr::SdrRenditionMode::CameraRaw,
                    false,
                    None
                )
                .is_none(),
            "HdrOff-rendered cache entry must miss when effective_sdr_rendition is CameraRaw"
        );
        assert!(
            gpu_hdr_fallback
                .cached_hit(
                    &cr_job,
                    crate::model::hdr::SdrRenditionMode::HdrOff,
                    true,
                    None
                )
                .is_none(),
            "HdrOff Shot::Pixels must never satisfy a CameraRaw job under gpu_hdr_active"
        );

        // Switching from an SDR display (`hdr: None`, CPU CameraRaw) back to an HDR
        // display (`gpu_hdr_active == true`, `hdr: Some(..)`) must miss `Shot::Pixels`
        // so the GPU HDR master renders; conversely, a dynamic CPU fallback recorded
        // with `hdr: Some(..)` hits on an identical retry without double-rendering.
        let hdr_req = Some(HdrJob {
            headroom: 4.,
            marks: None,
        });
        let sdr_display_cr = Shown::new_with_mode(
            &cr_job,
            crate::model::hdr::SdrRenditionMode::CameraRaw,
            None,
            pixels_for(None),
            Vec::new(),
        );
        let mut hdr_display_cr_job = job(None, Overlay::None, ClipOverlay::NONE);
        hdr_display_cr_job.sdr_rendition = crate::model::hdr::SdrRenditionMode::CameraRaw;
        hdr_display_cr_job.hdr = hdr_req;
        assert!(
            sdr_display_cr
                .cached_hit(
                    &hdr_display_cr_job,
                    crate::model::hdr::SdrRenditionMode::HdrOff,
                    true,
                    None,
                )
                .is_none(),
            "SDR-display CameraRaw Pixels must miss when moving to GPU HDR display"
        );
        let dynamic_fallback_cr = Shown::new_with_mode(
            &hdr_display_cr_job,
            crate::model::hdr::SdrRenditionMode::CameraRaw,
            None,
            pixels_for(hdr_req),
            Vec::new(),
        );
        assert!(
            dynamic_fallback_cr
                .cached_hit(
                    &hdr_display_cr_job,
                    crate::model::hdr::SdrRenditionMode::HdrOff,
                    true,
                    None,
                )
                .is_some(),
            "dynamic CPU fallback Pixels under CameraRaw should hit identical retry"
        );

        // `whole_histogram_matches` keys the histogram on `effective_sdr_rendition`
        // and the scope on `job.sdr_rendition` separately: enabling Preview for SDR
        // display (effective HdrOff -> CameraRaw while job.sdr_rendition stays CameraRaw)
        // must miss so the Camera Raw histogram is computed.
        let dummy_scope: ScopeFrame = Arc::new(crate::rendered::Rendered {
            width: 1,
            height: 1,
            pixels: vec![[0.5; 3]],
        });
        let hdr_display_entry: WholeHistogram = (
            Origin::of(&hdr_display_cr_job.image),
            Origin::of_ai(&hdr_display_cr_job.ai),
            hdr_display_cr_job.recipe.clone(),
            hdr_display_cr_job.measure_crop,
            hdr_display_cr_job.filters.cache_key(),
            crate::model::hdr::SdrRenditionMode::HdrOff,
            hdr_display_cr_job.max_edge,
            Box::new(crate::rendered::Histogram::EMPTY),
            Some((crate::model::hdr::SdrRenditionMode::CameraRaw, dummy_scope)),
        );
        let mut scope_job = job(None, Overlay::None, ClipOverlay::NONE);
        scope_job.sdr_rendition = crate::model::hdr::SdrRenditionMode::CameraRaw;
        scope_job.scope = true;
        // Same HDR display (effective = HdrOff, scope = CameraRaw): hits.
        assert!(whole_histogram_matches(
            &hdr_display_entry,
            &scope_job,
            crate::model::hdr::SdrRenditionMode::HdrOff,
        ));
        // Preview for SDR display / SDR monitor (effective = CameraRaw): MUST miss!
        assert!(
            !whole_histogram_matches(
                &hdr_display_entry,
                &scope_job,
                crate::model::hdr::SdrRenditionMode::CameraRaw,
            ),
            "WholeHistogram judged in HdrOff must miss when effective mode becomes CameraRaw"
        );
        // Switching preference to HdrOff with Vectorscope open: scope mode mismatches!
        scope_job.sdr_rendition = crate::model::hdr::SdrRenditionMode::HdrOff;
        assert!(
            !whole_histogram_matches(
                &hdr_display_entry,
                &scope_job,
                crate::model::hdr::SdrRenditionMode::HdrOff,
            ),
            "WholeHistogram with CameraRaw scope must miss when job requests HdrOff scope"
        );

        // On an HDR display (`gpu_hdr_active == true`), toggling `job.sdr_rendition`
        // between `HdrOff` and `CameraRaw` leaves `effective_sdr_rendition == HdrOff`,
        // yet a cached GPU `Shot::Frame` must miss when `thumbnail` or `scope` was
        // requested under the other SDR rendition mode.
        let hdr_job = |mode, thumbnail, scope| {
            let mut j = job(None, Overlay::None, ClipOverlay::NONE);
            j.sdr_rendition = mode;
            j.thumbnail = thumbnail;
            j.scope = scope;
            j.hdr = Some(HdrJob {
                headroom: 4.,
                marks: None,
            });
            j
        };
        let hdr_off_job = hdr_job(crate::model::hdr::SdrRenditionMode::HdrOff, true, true);
        let kept_hdr_off = Shown::new_with_mode(
            &hdr_off_job,
            crate::model::hdr::SdrRenditionMode::HdrOff,
            Some(crate::model::hdr::SdrRenditionMode::HdrOff),
            pixels(),
            Vec::new(),
        );
        let camera_raw_job = hdr_job(crate::model::hdr::SdrRenditionMode::CameraRaw, true, true);
        // Same mode hits.
        assert!(kept_hdr_off.frame_matches(
            &hdr_off_job,
            hdr_off_job.hdr,
            Some(crate::model::hdr::SdrRenditionMode::HdrOff),
        ));
        // Switching to CameraRaw misses for thumbnail AND for scope.
        assert!(
            !kept_hdr_off.frame_matches(
                &camera_raw_job,
                hdr_off_job.hdr,
                Some(crate::model::hdr::SdrRenditionMode::HdrOff),
            ),
            "cached HDR-off GPU frame must miss when switching to CameraRaw"
        );
        let scope_only_cr = hdr_job(crate::model::hdr::SdrRenditionMode::CameraRaw, false, true);
        assert!(
            !kept_hdr_off.frame_matches(
                &scope_only_cr,
                hdr_off_job.hdr,
                Some(crate::model::hdr::SdrRenditionMode::HdrOff),
            ),
            "cached HDR-off scope must not satisfy CameraRaw Vectorscope request"
        );
        // Cached CameraRaw GPU frame hits CameraRaw and misses when toggling back to HdrOff.
        let kept_cr = Shown::new_with_mode(
            &camera_raw_job,
            crate::model::hdr::SdrRenditionMode::HdrOff,
            Some(crate::model::hdr::SdrRenditionMode::CameraRaw),
            pixels(),
            Vec::new(),
        );
        assert!(kept_cr.frame_matches(
            &camera_raw_job,
            camera_raw_job.hdr,
            Some(crate::model::hdr::SdrRenditionMode::CameraRaw),
        ));
        assert!(
            !kept_cr.frame_matches(
                &hdr_off_job,
                camera_raw_job.hdr,
                Some(crate::model::hdr::SdrRenditionMode::CameraRaw),
            ),
            "cached CameraRaw GPU frame must miss when toggling back to HdrOff"
        );
    }
    /// The whole photo's histogram a 100% region gets is measured at the region's
    /// Fit size: a Fit render or a histogram kept at another size isn't taken for it.
    #[test]
    fn the_whole_histogram_follows_the_fit_size() {
        let (worker, rx) = cpu_renderer();
        let image = image();
        let recipe = Recipe::default();
        let total = |edge: u32| {
            let Ok(Output::Pixels(_, judged)) = develop::PreviewRenderer::default().render_to(
                &image,
                &recipe,
                edge,
                None,
                Cancel::NEVER,
                None,
            ) else {
                panic!("pixels");
            };
            judged.histogram.total()
        };
        assert_ne!(total(60), total(80));
        let histogram = |id: u64, max_edge: u32, region: Option<[u32; 4]>| {
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: recipe.clone(),
                region,
                monitor: None,
                clipping: crate::rendered::ClipOverlay::NONE,
                navigator: false,
                thumbnail: false,
                samples: false,
                scope: false,
                overlay: Default::default(),
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Rendered {
                        id: i,
                        histogram,
                        stage,
                        ..
                    } if i == id && region.is_none() && stage != RenderStage::Draft => {
                        return histogram;
                    }
                    RenderEvent::Histogram {
                        id: i, histogram, ..
                    } if i == id => return histogram,
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        let region = Some([10, 10, 80, 60]);
        assert_eq!(histogram(1, 60, None).total(), total(60));
        assert_eq!(
            histogram(2, 80, region).total(),
            total(80),
            "not the Fit kept"
        );
        assert_eq!(
            histogram(3, 60, region).total(),
            total(60),
            "not the histogram kept"
        );
    }
    /// A sharpening view is drawn, gray, from the photo as it renders without
    /// sharpening, in place of the photo and its clipping warnings.
    #[test]
    fn a_sharpening_view_replaces_the_photo_with_its_gray_view() {
        use crate::develop::sharpening::SharpeningPreview;
        let (worker, rx) = cpu_renderer();
        let image = image();
        let recipe = Recipe {
            sharpening: 0.8,
            sharpening_masking: 0.,
            ..Default::default()
        };
        let region = Some([10, 10, 80, 60]);
        let mut id = 0;
        let mut shown = |overlay: Overlay| {
            id += 1;
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge: 60,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: recipe.clone(),
                region,
                monitor: None,
                clipping: crate::rendered::ClipOverlay {
                    shadows: true,
                    highlights: true,
                },
                navigator: false,
                thumbnail: false,
                samples: false,
                scope: false,
                overlay,
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Rendered {
                        preview:
                            PreviewSurface::CpuRgb8 {
                                image, display_rgb, ..
                            },
                        stage,
                        id: i,
                        ..
                    } if i == id && stage != RenderStage::Draft => {
                        return (image.pixels, display_rgb);
                    }
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        let (sharpened, _) = shown(Overlay::None);
        let (unsharpened, amount) = shown(Overlay::Sharpening(SharpeningPreview::Amount));
        assert_ne!(unsharpened, sharpened);
        let plain = run(&worker, &rx, 100, &image, &Recipe::default(), region);
        // As rendered without sharpening, within what the region's margin for
        // the sharpening blur changes at its edges.
        let plain = &plain.last().unwrap().1;
        assert!(
            unsharpened
                .iter()
                .flatten()
                .zip(plain.iter().flatten())
                .all(|(a, b)| (a - b).abs() < 1e-3)
        );
        assert!(
            amount
                .as_chunks::<3>()
                .0
                .iter()
                .all(|[r, g, b]| r == g && g == b),
            "gray"
        );
        // Masking at 0 holds nothing back: white throughout, unpainted by the
        // clipping warnings.
        let (_, masking) = shown(Overlay::Sharpening(SharpeningPreview::Masking));
        assert!(masking.iter().all(|v| *v == 255));
    }
    /// A sharpening view is rendered without the edit's sharpening, grain and
    /// vignette, so it makes no Library thumbnail of the edit.
    #[test]
    fn a_sharpening_view_makes_no_thumbnail() {
        use crate::develop::sharpening::SharpeningPreview;
        let (worker, rx) = cpu_renderer();
        let image = image();
        let mut id = 0;
        let mut thumbnail = |overlay: Overlay| {
            id += 1;
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge: 60,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: Recipe::default(),
                region: None,
                monitor: None,
                clipping: crate::rendered::ClipOverlay::NONE,
                navigator: true,
                thumbnail: true,
                samples: false,
                scope: false,
                overlay,
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Rendered {
                        thumbnail,
                        stage,
                        id: i,
                        ..
                    } if i == id && stage != RenderStage::Draft => return thumbnail.is_some(),
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        assert!(thumbnail(Overlay::None));
        assert!(!thumbnail(Overlay::Sharpening(SharpeningPreview::Amount)));
    }
    /// At 100% a sharpening view's blur reaches past the region as the
    /// sharpening's does: its edges are as in the view of the whole photo.
    #[test]
    fn a_sharpening_view_of_a_region_matches_the_whole_photos() {
        use crate::develop::sharpening::SharpeningPreview;
        let (worker, rx) = cpu_renderer();
        let image = image();
        let recipe = Recipe {
            sharpening: 0.8,
            sharpening_radius: 3.,
            sharpening_masking: 0.5,
            ..Default::default()
        };
        let mut id = 0;
        let mut view = |region: Option<[u32; 4]>| {
            id += 1;
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge: 240,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: recipe.clone(),
                region,
                monitor: None,
                clipping: crate::rendered::ClipOverlay::NONE,
                navigator: false,
                thumbnail: false,
                samples: false,
                scope: false,
                overlay: Overlay::Sharpening(SharpeningPreview::Radius),
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Rendered {
                        preview: PreviewSurface::CpuRgb8 { display_rgb, .. },
                        stage,
                        id: i,
                        ..
                    } if i == id && stage != RenderStage::Draft => return display_rgb,
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        let whole = view(None);
        assert_eq!(whole.len(), 240 * 160 * 3, "the whole photo, unreduced");
        let [x, y, w, h] = [40, 30, 100, 80];
        let region = view(Some([x, y, w, h]));
        let cropped: Vec<u8> = (y..y + h)
            .flat_map(|row| {
                let start = 3 * (row * 240 + x) as usize;
                whole[start..start + 3 * w as usize].to_vec()
            })
            .collect();
        assert_eq!(region, cropped);
    }
    /// While a slider is held with Alt, its view comes at full resolution only: a
    /// reduced preview, sharpened at another scale or judged on averaged pixels,
    /// would flash a different view while the slider moves. Moving the Sharpening
    /// sliders redraws the view from the render already made.
    #[test]
    fn an_alt_view_shows_no_reduced_preview_while_its_slider_moves() {
        use crate::develop::sharpening::SharpeningPreview;
        let (worker, rx) = cpu_renderer();
        let image = image();
        let region = Some([10, 10, 80, 60]);
        let mut id = 0;
        let mut shown = |recipe: &Recipe, overlay: Overlay| {
            id += 1;
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge: 60,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: recipe.clone(),
                region,
                monitor: None,
                clipping: crate::rendered::ClipOverlay::NONE,
                navigator: false,
                thumbnail: false,
                samples: false,
                scope: false,
                overlay,
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
            let mut stages = Vec::new();
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Rendered {
                        preview: PreviewSurface::CpuRgb8 { display_rgb, .. },
                        stage,
                        id: i,
                        ..
                    } if i == id => {
                        stages.push((stage, display_rgb));
                        if stage != RenderStage::Draft {
                            return stages;
                        }
                    }
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        let mut recipe = Recipe {
            sharpening: 0.8,
            ..Default::default()
        };
        // Edited at 100%: a reduced preview comes first, as usual.
        shown(&recipe, Overlay::None);
        recipe.exposure = 0.5;
        assert_eq!(shown(&recipe, Overlay::None)[0].0, RenderStage::Draft);
        // Alt pressed on Radius, then each Sharpening slider moved.
        let radius = Overlay::Sharpening(SharpeningPreview::Radius);
        let mut last = shown(&recipe, radius);
        assert_eq!(last.len(), 1, "the full region alone");
        // Radius's view is drawn at Amount 150, whatever Amount is.
        for (edit, changes) in [
            (
                (|r: &mut Recipe| r.sharpening_radius = 2.) as fn(&mut Recipe),
                true,
            ),
            (|r| r.sharpening = 0.3, false),
            (|r| r.sharpening_detail = 0.9, true),
            (|r| r.sharpening_masking = 0., true),
        ] {
            edit(&mut recipe);
            let next = shown(&recipe, radius);
            assert_eq!(next.len(), 1, "the full region alone");
            assert_eq!(next[0].0, RenderStage::Region);
            assert_eq!(
                next[0].1 != last[0].1,
                changes,
                "the view follows the slider"
            );
            last = next;
        }
        // Alt pressed on Whites: the threshold view too comes at full resolution
        // alone. A reduced one would average small clipped spots away, which then
        // pop back in with the full frame.
        let whites = Overlay::Threshold(crate::rendered::ClipSide::Highlights, None);
        shown(&recipe, whites);
        recipe.exposure = 0.8;
        let held = shown(&recipe, whites);
        assert_eq!(held.len(), 1, "the full region alone");
        assert_eq!(held[0].0, RenderStage::Region);
    }
    /// A sharpening view is rendered from a stripped recipe (no sharpening,
    /// grain or post-crop vignette), so it must not overwrite the minimap,
    /// samples or vectorscope frame, nor emit a whole-photo histogram at 100%.
    #[test]
    fn a_sharpening_view_leaves_navigator_histogram_scope_and_samples_alone() {
        use crate::develop::sharpening::SharpeningPreview;
        let (worker, rx) = cpu_renderer();
        let image = image();
        let mut recipe = Recipe {
            sharpening: 0.8,
            ..Default::default()
        };
        recipe.effects.vignette = -0.8;
        let submit = |id: u64, region: Option<[u32; 4]>, overlay: Overlay| {
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge: 60,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: recipe.clone(),
                region,
                monitor: None,
                clipping: crate::rendered::ClipOverlay::NONE,
                navigator: region.is_none(),
                thumbnail: region.is_none(),
                samples: true,
                scope: true,
                overlay,
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
        };
        // Fit: none of navigator, thumbnail, samples or scope is produced.
        submit(1, None, Overlay::Sharpening(SharpeningPreview::Masking));
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                RenderEvent::Rendered {
                    id: 1,
                    preview: PreviewSurface::CpuRgb8 { navigator, .. },
                    thumbnail,
                    samples,
                    scope,
                    stage,
                    ..
                } if stage != RenderStage::Draft => {
                    assert!(navigator.is_none(), "no minimap of the sharpening view");
                    assert!(thumbnail.is_none(), "no thumbnail of the sharpening view");
                    assert!(samples.is_none(), "no samples of the stripped render");
                    assert!(
                        scope.is_none(),
                        "no vectorscope frame of the stripped render"
                    );
                    break;
                }
                RenderEvent::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
        // 100%: a sharpening view emits no whole-photo histogram. Wait for
        // job 2's region render first (the renderer keeps only the latest job
        // per pane), then submit job 3 as a barrier so any RenderEvent::Histogram
        // for job 2 would arrive before job 3's Rendered event.
        submit(
            2,
            Some([10, 10, 80, 60]),
            Overlay::Sharpening(SharpeningPreview::Radius),
        );
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                RenderEvent::Rendered {
                    id: 2,
                    stage: RenderStage::Region,
                    ..
                } => break,
                RenderEvent::Histogram { id: 2, .. } => {
                    panic!("a sharpening view must not emit a whole-photo histogram");
                }
                RenderEvent::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
        submit(3, None, Overlay::None);
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                RenderEvent::Histogram { id: 2, .. } => {
                    panic!("a sharpening view must not emit a whole-photo histogram");
                }
                RenderEvent::Rendered {
                    id: 3,
                    stage: RenderStage::Fit,
                    ..
                } => break,
                RenderEvent::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
    }
    /// A threshold view renders the edit itself, as the engine's threshold view, and
    /// gives no minimap, thumbnail, samples or vectorscope. Its histogram is the
    /// photo's, judged in Melissa RGB from the render it shows, as Lightroom keeps
    /// the histogram live while a slider is held: at Fit, and at 100% for the whole
    /// photo, as a region of the photo itself gets it.
    #[test]
    fn a_threshold_view_measures_the_photo_and_is_never_the_photos_view() {
        use crate::rendered::ClipSide;
        let (worker, rx) = cpu_renderer();
        let image = image();
        let recipe = Recipe {
            exposure: -2.5,
            blacks: -1.,
            ..Default::default()
        };
        let submit = |id: u64, region: Option<[u32; 4]>, overlay: Overlay| {
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge: 60,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: recipe.clone(),
                region,
                monitor: None,
                clipping: crate::rendered::ClipOverlay {
                    shadows: true,
                    highlights: true,
                },
                navigator: region.is_none(),
                thumbnail: region.is_none(),
                samples: true,
                scope: true,
                overlay,
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
        };
        let mut engine = develop::PreviewRenderer::default();
        let Ok(Output::Pixels(photo, judged)) =
            engine.render_to(&image, &recipe, 60, None, Cancel::NEVER, None)
        else {
            panic!("pixels");
        };
        engine.set_threshold(Some(ClipSide::Shadows));
        let view = engine
            .render(&image, &recipe, 60, None, Cancel::NEVER)
            .unwrap();
        assert!(
            view.pixels.iter().any(|p| *p != [1.; 3]),
            "the shadows crush"
        );
        assert!(view.pixels.contains(&[1.; 3]), "but not all of them");
        submit(1, None, Overlay::Threshold(ClipSide::Shadows, None));
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                RenderEvent::Rendered {
                    id: 1,
                    preview:
                        PreviewSurface::CpuRgb8 {
                            display_rgb,
                            navigator,
                            ..
                        },
                    histogram,
                    thumbnail,
                    samples,
                    scope,
                    stage,
                    ..
                } if stage != RenderStage::Draft => {
                    assert_eq!(display_rgb, view.rgb8(), "the view, no warnings over it");
                    assert_eq!(histogram, judged.histogram, "the photo's, judged");
                    assert!(navigator.is_none() && thumbnail.is_none());
                    assert!(samples.is_none() && scope.is_none());
                    break;
                }
                RenderEvent::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
        for (id, overlay) in [
            (2, Overlay::None),
            (3, Overlay::Threshold(ClipSide::Highlights, None)),
        ] {
            submit(id, Some([10, 10, 80, 60]), overlay);
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Histogram {
                        id: i,
                        histogram,
                        scope,
                    } if i == id => {
                        assert_eq!(histogram, judged.histogram, "{overlay:?}");
                        // The photo's vectorscope, never one of the view kept at Fit.
                        if overlay == Overlay::None {
                            let scope = scope.expect("the photo's vectorscope");
                            assert_eq!(scope.pixels, scope_frame(&photo).pixels);
                        }
                        break;
                    }
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        }
    }
    /// A threshold view of an HDR master comes unjudged, so it is no measure of the
    /// photo: at 100% it measures no whole-photo histogram, and the photo's region
    /// after it gets the photo's, not an empty one kept from the view's Fit or region.
    #[test]
    fn an_hdr_threshold_view_leaves_the_photos_histogram_to_the_photo() {
        use crate::rendered::ClipSide;
        let (worker, rx) = cpu_renderer();
        let mut image = (*image()).clone();
        image.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let image = Arc::new(image);
        let mut recipe = Recipe {
            profile: crate::camera_profiles::CameraProfile::camera_matrix_default(&image.metadata)
                .map(Arc::new),
            exposure: 2.,
            ..Default::default()
        };
        recipe.hdr.enabled = true;
        let valid = recipe.checked().unwrap();
        develop::check_hdr_master(&image, &valid).expect("the master renders");
        let hdr = Some(develop::HdrThreshold {
            headroom: 2.,
            visualize: false,
        });
        let submit = |id: u64, region: Option<[u32; 4]>, overlay: Overlay| {
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge: 60,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: recipe.clone(),
                region,
                monitor: None,
                clipping: Default::default(),
                navigator: false,
                thumbnail: false,
                samples: false,
                scope: false,
                overlay,
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
        };
        let photo = develop::PreviewRenderer::default()
            .judge(&image, &recipe, 60, Cancel::NEVER)
            .unwrap();
        assert!(photo.histogram.total() > 0);
        let region = Some([10, 10, 80, 60]);
        let view = Overlay::Threshold(ClipSide::Highlights, hdr);
        // The view at Fit, kept; at 100%; then the photo at 100%, whose whole-photo
        // histogram neither the kept Fit view nor the region's may stand for.
        let mut histograms = Vec::new();
        for (id, region, overlay) in [
            (1, None, view),
            (2, region, view),
            (3, region, Overlay::None),
        ] {
            submit(id, region, overlay);
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Histogram {
                        id: i, histogram, ..
                    } => {
                        histograms.push((i, histogram));
                        if i == 3 {
                            break;
                        }
                    }
                    RenderEvent::Rendered { id: i, stage, .. }
                        if i == id && stage != RenderStage::Draft && id < 3 =>
                    {
                        break;
                    }
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        }
        assert!(
            histograms.iter().all(|(i, _)| *i == 3),
            "the view measured the photo"
        );
        let (_, measured) = histograms.iter().find(|(i, _)| *i == 3).unwrap();
        assert_eq!(**measured, *photo.histogram, "the photo's own");
    }
    /// Masks' Sharpness is not shown in the Detail panel's Alt views: an active
    /// mask with local Sharpness does not alter the base image the view is
    /// drawn from.
    #[test]
    fn a_sharpening_view_ignores_mask_sharpness() {
        use crate::develop::sharpening::SharpeningPreview;
        use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
        let (worker, rx) = cpu_renderer();
        let image = image();
        let plain = Recipe {
            sharpening: 0.8,
            sharpening_radius: 1.5,
            sharpening_masking: 0.3,
            ..Default::default()
        };
        let mut with_mask = plain.clone();
        with_mask.masks.push(MaskGroup {
            adjust: LocalAdjust {
                sharpness: 1.,
                ..Default::default()
            },
            components: vec![MaskComponent::new(MaskShape::Radial {
                center: [0.5, 0.5],
                radii: [0.5, 0.5],
                angle: 0.,
                feather: 0.5,
            })],
            ..Default::default()
        });
        let mut id = 0;
        let mut view = |recipe: &Recipe, preview: SharpeningPreview| {
            id += 1;
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge: 240,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: recipe.clone(),
                region: None,
                monitor: None,
                clipping: crate::rendered::ClipOverlay::NONE,
                navigator: false,
                thumbnail: false,
                samples: false,
                scope: false,
                overlay: Overlay::Sharpening(preview),
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Rendered {
                        preview: PreviewSurface::CpuRgb8 { display_rgb, .. },
                        stage,
                        id: i,
                        ..
                    } if i == id && stage != RenderStage::Draft => return display_rgb,
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        for preview in [SharpeningPreview::Radius, SharpeningPreview::Masking] {
            assert_eq!(view(&with_mask, preview), view(&plain, preview));
        }
    }
    /// An out-of-bounds region fails cleanly as an invalid viewport region
    /// rather than panicking in the sharpening margin crop.
    #[test]
    fn a_sharpening_view_rejects_an_out_of_bounds_region() {
        use crate::develop::sharpening::SharpeningPreview;
        let (worker, rx) = cpu_renderer();
        worker.submit(RenderJob {
            drafts: true,
            id: 1,
            pane: Pane::After,
            image: image(),
            max_edge: 240,
            cancel: Arc::new(AtomicBool::new(false)),
            recipe: Recipe::default(),
            region: Some([200, 120, 80, 80]),
            monitor: None,
            clipping: crate::rendered::ClipOverlay::NONE,
            navigator: false,
            thumbnail: false,
            samples: false,
            scope: false,
            overlay: Overlay::Sharpening(SharpeningPreview::Amount),
            ai: None,
            hdr: None,
            measure_crop: None,
            filters: Arc::new(develop::filters::ResolvedFilters::none()),
            sdr_rendition: Default::default(),
        });
        match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
            RenderEvent::Failed { id: 1, error, .. } => {
                assert!(
                    error.contains("Invalid viewport region"),
                    "expected invalid viewport region error, got: {error}"
                );
            }
            _ => panic!("expected RenderEvent::Failed for out-of-bounds region"),
        }
    }
    /// A job asking for the vectorscope's frame gets it with each render of the
    /// whole photo, as finished and without overlays, and at 100% with the whole
    /// photo's histogram rather than the region; a job not asking gets none, and
    /// a whole histogram kept without one is not reused for a job asking.
    #[test]
    fn the_scope_frame_comes_with_the_whole_photo() {
        let (worker, rx) = cpu_renderer();
        let image = image();
        let recipe = Recipe::default();
        let region = Some([10, 10, 80, 60]);
        // What each event of a job carried: the stage (none for the whole
        // histogram), the frame's pixels, and the scope's frame.
        let frames = |id: u64, region: Option<[u32; 4]>, scope: bool| {
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge: 60,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: recipe.clone(),
                region,
                monitor: None,
                clipping: crate::rendered::ClipOverlay {
                    shadows: true,
                    highlights: true,
                },
                navigator: region.is_none(),
                thumbnail: false,
                samples: false,
                scope,
                overlay: Default::default(),
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Arc::new(develop::filters::ResolvedFilters::none()),
                sdr_rendition: Default::default(),
            });
            let mut seen = Vec::new();
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Rendered {
                        id: i,
                        stage,
                        preview: PreviewSurface::CpuRgb8 { image, .. },
                        scope,
                        ..
                    } if i == id => {
                        seen.push((Some(stage), Some(image), scope));
                        if region.is_none() && stage != RenderStage::Draft {
                            return seen;
                        }
                    }
                    RenderEvent::Histogram { id: i, scope, .. } if i == id => {
                        seen.push((None, None, scope));
                        return seen;
                    }
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        let fit = frames(1, None, true);
        for (_, out, scope) in &fit {
            let (out, scope) = (out.as_ref().unwrap(), scope.as_ref().expect("a frame"));
            // Within the scope's edge already: the render as it is, unpainted.
            assert_eq!((scope.width, scope.height), (out.width, out.height));
            assert_eq!(
                scope.pixels,
                develop::quality::reduced(out, SCOPE_EDGE).pixels
            );
        }
        let zoomed = frames(2, region, true);
        let (last, regions) = zoomed.split_last().unwrap();
        assert!(
            regions
                .iter()
                .all(|(stage, _, scope)| stage.is_some() && scope.is_none())
        );
        let whole = last.2.as_ref().expect("the whole photo's frame at 100%");
        assert_eq!(whole.width.max(whole.height), 60);
        assert!(
            frames(3, region, false)
                .iter()
                .all(|(.., scope)| scope.is_none())
        );
        assert!(
            frames(4, None, false)
                .iter()
                .all(|(.., scope)| scope.is_none())
        );
        // The whole histogram kept from job 3 had no frame: one is made.
        let again = frames(5, region, true);
        assert!(again.last().unwrap().2.is_some());
    }

    /// Changing `job.filters.cache_key()` with an identical `Recipe` (e.g. installing,
    /// updating, dev-reloading, or GPU-disabling a filter extension) must invalidate
    /// both `Shown::cached_hit` and `whole_histogram`.
    #[test]
    fn filters_cache_key_change_invalidates_shown_and_whole_histogram() {
        use develop::filters::{
            CpuApplyArgs, CpuFilterKernel, FilterPassKind, GpuFilterProgram, MaskBlend,
            ResolvedFilter, ResolvedFilters, ResolvedPass,
        };
        use rawmakase_model::model::filters::{FilterInstance, FilterStage};

        struct ShiftKernel(f32);
        impl CpuFilterKernel for ShiftKernel {
            fn apply_tiled(
                &self,
                args: CpuApplyArgs<'_>,
                _cancel: rawmakase_cancel::Cancel<'_>,
            ) -> Result<Vec<f32>, develop::filters::FilterFault> {
                let mut out = args.src.to_vec();
                for px in out.as_chunks_mut::<4>().0 {
                    px[0] += self.0;
                    px[1] += self.0;
                    px[2] += self.0;
                }
                Ok(out)
            }
        }

        let make_filters = |shift: f32, tag_byte: u8| -> Arc<ResolvedFilters> {
            let mut rf = ResolvedFilters::none();
            rf.display.push(ResolvedFilter {
                instance_id: "i1".into(),
                extension_id: "dev.test.shift".into(),
                filter_id: "shift".into(),
                filter_name: "Shift".into(),
                stage: FilterStage::Display,
                mask_group: None,
                mask_amount: 1.0,
                mask_blend: MaskBlend::Auto,
                seed: 1,
                hdr: true,
                content_digest: [tag_byte; 32],
                num_buffers: 0,
                passes: vec![ResolvedPass {
                    kind: FilterPassKind::Point,
                    reach: 0,
                    scale_div: 1,
                    inputs: vec![0],
                    output: usize::MAX,
                }],
                params_bytes: Arc::from(shift.to_le_bytes().as_slice()),
                cpu: Arc::new(ShiftKernel(shift)),
                gpu: Arc::new(GpuFilterProgram {
                    passes_f32_mask: Vec::new(),
                    passes_u8_mask: Vec::new(),
                }),
                gpu_disabled: false,
            });
            rf.cache_key = [tag_byte; 32];
            Arc::new(rf)
        };

        let image = image();
        let mut recipe = Recipe::default();
        recipe.filters.push(FilterInstance {
            instance_id: "i1".into(),
            extension_id: "dev.test.shift".into(),
            filter_id: "shift".into(),
            enabled: true,
            stage: FilterStage::Display,
            params_version: 1,
            seed: 1,
            params: Default::default(),
        });

        let (worker, rx) = cpu_renderer();

        let submit_and_wait = |id: u64, region: Option<[u32; 4]>, filters: Arc<ResolvedFilters>| {
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane: Pane::After,
                image: image.clone(),
                max_edge: 64,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: recipe.clone(),
                region,
                monitor: None,
                clipping: crate::rendered::ClipOverlay::NONE,
                navigator: false,
                thumbnail: false,
                samples: false,
                scope: false,
                overlay: Overlay::None,
                ai: None,
                hdr: None,
                measure_crop: None,
                filters,
                sdr_rendition: Default::default(),
            });
            let mut pixels = None;
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Rendered {
                        id: i,
                        preview: PreviewSurface::CpuRgb8 { image, .. },
                        histogram,
                        stage,
                        ..
                    } if i == id && stage != RenderStage::Draft => {
                        pixels = Some(image.pixels);
                        if region.is_none() {
                            return (pixels.unwrap(), *histogram);
                        }
                    }
                    RenderEvent::Histogram {
                        id: i, histogram, ..
                    } if i == id => {
                        return (pixels.unwrap(), *histogram);
                    }
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };

        // 1. Fit render with shift = 0.0
        let (px_a, hist_a) = submit_and_wait(1, None, make_filters(0.0, 1));
        // 2. Same Recipe, different ResolvedFilters cache_key (shift = +0.25)
        let (px_b, hist_b) = submit_and_wait(2, None, make_filters(0.25, 2));
        assert_ne!(
            px_a[0], px_b[0],
            "Shown::cached_hit must miss when filters_key changes"
        );
        assert_ne!(
            hist_a, hist_b,
            "Fit histogram must reflect updated filter kernel"
        );

        // 3. 100% region render with shift = +0.25, then same Recipe + region with shift = +0.5
        let (rpx_b, rhist_b) = submit_and_wait(3, Some([0, 0, 32, 32]), make_filters(0.25, 2));
        let (rpx_c, rhist_c) = submit_and_wait(4, Some([0, 0, 32, 32]), make_filters(0.50, 3));
        assert_ne!(
            rpx_b[0], rpx_c[0],
            "Region Shown::cached_hit must miss on filters_key change"
        );
        assert_ne!(
            rhist_b, rhist_c,
            "whole_histogram must miss on filters_key change"
        );
    }

    #[test]
    fn sdr_rendition_cache_key_invalidates_fit_region_histogram_and_reference() {
        use rawmakase_model::model::hdr::SdrRenditionMode;

        // Build a synthetic raw image (0..=1 sensor values) pushed +3 EV so HDR master
        // has strong highlight headroom and HDR-off vs Camera Raw SDR diverge clearly.
        let (w, h) = (64u32, 48u32);
        let mut pixels = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let v = if x < w / 2 { 0.05 } else { 0.85 };
                let v = v * (0.85 + 0.15 * (y as f32 / h as f32));
                pixels.push([v, v * 0.95, v * 0.9]);
            }
        }
        let image = Arc::new(CameraImage {
            width: w,
            height: h,
            recovered: Default::default(),
            pixels: pixels.into(),
            metadata: Metadata {
                width: w,
                height: h,
                raw_width: w,
                raw_height: h,
                wb: [1., 1., 1.],
                daylight_wb: [1., 1., 1.],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        });
        let mut recipe = Recipe::default();
        recipe.hdr.enabled = true;
        recipe.exposure = 3.0;

        let (worker, rx) = cpu_renderer();
        let submit = |id: u64, pane: Pane, region: Option<[u32; 4]>, mode: SdrRenditionMode| {
            worker.submit(RenderJob {
                drafts: true,
                id,
                pane,
                image: image.clone(),
                max_edge: 64,
                cancel: Arc::new(AtomicBool::new(false)),
                recipe: recipe.clone(),
                region,
                monitor: None,
                clipping: crate::rendered::ClipOverlay::NONE,
                navigator: false,
                thumbnail: false,
                samples: false,
                scope: false,
                overlay: Overlay::None,
                ai: None,
                hdr: None,
                measure_crop: None,
                filters: Default::default(),
                sdr_rendition: mode,
            });
            let mut pixels = None;
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    RenderEvent::Rendered {
                        id: i,
                        preview: PreviewSurface::CpuRgb8 { image, .. },
                        histogram,
                        stage,
                        ..
                    } if i == id && stage != RenderStage::Draft => {
                        pixels = Some(image.pixels);
                        if region.is_none() || pane == Pane::Reference {
                            return (pixels.unwrap(), *histogram);
                        }
                    }
                    RenderEvent::Histogram {
                        id: i, histogram, ..
                    } if i == id => {
                        return (pixels.unwrap(), *histogram);
                    }
                    RenderEvent::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };

        let (fit_off, hist_off) = submit(1, Pane::After, None, SdrRenditionMode::HdrOff);
        let (fit_cr, hist_cr) = submit(2, Pane::After, None, SdrRenditionMode::CameraRaw);
        assert_ne!(
            fit_off, fit_cr,
            "Fit must miss cache when sdr_rendition changes"
        );
        assert_ne!(
            hist_off, hist_cr,
            "Fit histogram must update with sdr_rendition"
        );

        let (reg_off, rhist_off) = submit(
            3,
            Pane::After,
            Some([0, 0, 32, 32]),
            SdrRenditionMode::HdrOff,
        );
        let (reg_cr, rhist_cr) = submit(
            4,
            Pane::After,
            Some([0, 0, 32, 32]),
            SdrRenditionMode::CameraRaw,
        );
        assert_ne!(
            reg_off, reg_cr,
            "100% region must miss cache on sdr_rendition change"
        );
        assert_ne!(
            rhist_off, rhist_cr,
            "WholeHistogram must miss cache on sdr_rendition change"
        );

        let (ref_off, _) = submit(5, Pane::Reference, None, SdrRenditionMode::HdrOff);
        let (ref_cr, _) = submit(6, Pane::Reference, None, SdrRenditionMode::CameraRaw);
        assert_ne!(ref_off, ref_cr, "Reference View must honor sdr_rendition");
    }
}
