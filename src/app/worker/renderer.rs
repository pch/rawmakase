use super::{
    Event, Latest, Pane, Preview, RenderJob, RenderStage, RetiredTextures, ScopeFrame, TaskKind,
    send,
};
use crate::model::recipe::Recipe;
use crate::{
    color_management,
    develop::{self, gpu, quality::Output},
};
use eframe::{egui, egui_wgpu};
use rawmakase_cancel::Cancel;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, atomic::Ordering, mpsc::Sender},
    time::Instant,
};
#[derive(Clone)]
pub(in crate::app) enum RenderBackend {
    /// The CPU, for headless tests.
    #[cfg(test)]
    Cpu,
    /// The GPU; with the UI's render state, previews are presented into textures
    /// the viewport draws, and otherwise read back from a device of their own.
    Gpu(Option<egui_wgpu::RenderState>),
}
/// Long edges of the minimap's and the library thumbnail's copies.
const NAVIGATOR: u32 = 360;
const THUMBNAIL: u32 = 640;
use crate::develop::draft::{Drafts, draft_edge};
/// The long edge of the vectorscope's copy ([`ScopeFrame`]).
const SCOPE: u32 = crate::app::develop::vectorscope::EDGE;

/// CPU pixels of the whole photo as the vectorscope measures them ([`ScopeFrame`]).
fn scope_frame(out: &crate::rendered::Rendered) -> ScopeFrame {
    Arc::new(develop::quality::reduced(out, SCOPE))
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
struct Origin(std::sync::Weak<crate::camera_data::CameraImage>);
impl Origin {
    fn of(image: &Arc<crate::camera_data::CameraImage>) -> Self {
        Self(Arc::downgrade(image))
    }
    fn is(&self, image: &Arc<crate::camera_data::CameraImage>) -> bool {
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
    overlay: super::Overlay,
    /// Whether its pixels were judged ([`judged`]).
    judged: bool,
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
    /// Pixels, and the photo judged in Melissa RGB.
    Pixels(crate::rendered::Rendered, crate::rendered::Judged),
    /// A presented frame, valid while its texture still holds `generation`, and its
    /// HDR master's, valid likewise.
    Frame {
        texture: wgpu::Texture,
        generation: u64,
        /// The minimap's copy, valid likewise.
        navigator: Option<Box<(wgpu::Texture, u64)>>,
        preview: Presented,
        histogram: Box<crate::rendered::Histogram>,
        /// The vectorscope's copy, when the job that rendered it asked.
        scope: Option<ScopeFrame>,
        hdr: Option<Box<(wgpu::Texture, u64)>>,
    },
}
/// Renders an HDR master's preview for a display headroom, onto a display.
type HdrRender<'a> = &'a dyn Fn(
    &mut develop::PreviewRenderer,
    f32,
    &gpu::Display,
) -> anyhow::Result<Option<gpu::HdrFrame>>;
impl Shown {
    fn new(job: &RenderJob, out: Shot) -> Self {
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
            overlay: job.overlay,
            judged: judged(job),
            out,
        }
    }
    /// The same photo, view and edit, with pixels that are still there.
    fn matches(&self, job: &RenderJob, gpu: Option<&gpu::Processor>) -> bool {
        let same = self.image.is(&job.image)
            && Origin::is_ai(&self.ai, &job.ai)
            && self.max_edge == job.max_edge
            && self.region == job.region
            && self.recipe == job.recipe
            && self.measure_crop == job.measure_crop
            && self.overlay == job.overlay;
        match &self.out {
            // Pixels rendered unjudged serve only a job that judges nothing either.
            Shot::Pixels(..) => same && (self.judged || !judged(job)),
            Shot::Frame {
                texture,
                generation,
                navigator,
                preview,
                scope,
                hdr,
                ..
            } => {
                let held = |texture, generation| {
                    gpu.and_then(|g| g.generation(texture)) == Some(generation)
                };
                // A cached frame kept no loupe samples.
                same && !job.samples
                    // Its vectorscope copy, when one is asked for: none is read
                    // back from a kept frame. A region has none: the whole
                    // photo's comes with its histogram.
                    && (scope.is_some() || !job.scope || self.region.is_some())
                    && self.clipping == job.clipping
                    && self.monitor == job.monitor
                    && self.navigator == job.navigator
                    && held(texture, *generation)
                    && navigator.as_deref().is_none_or(|(t, g)| held(t, *g))
                    // The HDR master's preview at the headroom asked for, or none.
                    && preview.hdr.map(|h| (h.headroom, h.marks))
                        == job.hdr.map(|h| (h.headroom, h.marks))
                    && hdr.as_deref().is_none_or(|(t, g)| held(t, *g))
            }
        }
    }
}
/// A presented frame's textures as the UI names them.
#[derive(Clone, Copy)]
struct Presented {
    id: egui::TextureId,
    size: [usize; 2],
    navigator: Option<(egui::TextureId, [usize; 2])>,
    hdr: Option<super::HdrTexture>,
}
impl Presented {
    /// As sent in the frame numbered `published` ([`Published::send`]).
    fn preview(self, published: u64) -> Preview {
        Preview::Texture {
            id: self.id,
            size: self.size,
            navigator: self.navigator,
            hdr: self.hdr,
            published,
        }
    }
}
/// The status line's name for where a presented frame rendered: with its HDR
/// master's preview when one came with it.
fn gpu_label(presented: &Presented) -> &'static str {
    if presented.hdr.is_some() {
        "GPU HDR"
    } else {
        "GPU"
    }
}
/// egui's names for the textures frames are presented into.
struct Textures {
    state: egui_wgpu::RenderState,
    ids: HashMap<wgpu::Texture, egui::TextureId>,
}
impl Textures {
    fn id(&mut self, texture: &wgpu::Texture) -> (egui::TextureId, [usize; 2]) {
        let size = [texture.width() as usize, texture.height() as usize];
        let id = *self.ids.entry(texture.clone()).or_insert_with(|| {
            self.state.renderer.write().register_native_texture(
                &self.state.device,
                &texture.create_view(&Default::default()),
                wgpu::FilterMode::Linear,
            )
        });
        (id, size)
    }
    /// Unregisters textures the GPU dropped; the UI shows newer frames by then.
    fn release(&mut self, textures: Vec<wgpu::Texture>) {
        for texture in textures {
            if let Some(id) = self.ids.remove(&texture) {
                self.state.renderer.write().free_texture(&id);
            }
        }
    }
}

/// The preview renderer: one thread, with a lane for the edit, one for Before, one
/// for the reference photo and one for the magnifier, so each keeps its latest job
/// and the edit's goes first.
pub(crate) struct Renderer {
    lanes: Latest<RenderJob>,
    /// The number of the last presented frame the UI handled.
    seen: u64,
}
/// The renderer's lanes: one per [`Pane`].
const LANES: usize = 4;
impl Renderer {
    /// Stops rendering once the current job is done.
    pub(in crate::app) fn stop(&mut self) -> crate::app::task::Stopping {
        self.lanes.stop()
    }
    /// Notes that the UI handled the presented frame numbered `published`, taken or
    /// ignored: jobs queued after it may write that frame's textures unless drawn.
    pub(in crate::app) fn seen(&mut self, published: u64) {
        self.seen = self.seen.max(published);
    }
    /// Queues `job` as its pane's latest. Returns the id of the pane's job it replaced,
    /// which never runs and so never reports.
    pub(crate) fn submit(&self, mut job: RenderJob) -> Option<u64> {
        job.seen = self.seen;
        let lane = match job.pane {
            Pane::After => 0,
            Pane::Before => 1,
            Pane::Reference => 2,
            Pane::Magnifier => 3,
        };
        self.lanes.submit_to(lane, job).map(|replaced| replaced.id)
    }
}

/// A renderer that takes each job, reports its id to `taken` and holds it until
/// `release` sends or closes, rendering nothing: for tests of what the UI asks for.
#[cfg(test)]
pub(in crate::app) fn holding(
    taken: Sender<u64>,
    release: std::sync::mpsc::Receiver<()>,
) -> Renderer {
    Renderer {
        lanes: Latest::with_lanes(LANES, move |job: RenderJob| {
            let _ = taken.send(job.id);
            let _ = release.recv();
        }),
        seen: 0,
    }
}

/// A CPU-only renderer, for headless tests.
#[cfg(test)]
pub(crate) fn renderer(tx: Sender<Event>, ctx: egui::Context) -> Renderer {
    renderer_with_backend(tx, ctx, RenderBackend::Cpu)
}
pub(in crate::app) fn renderer_with_backend(
    tx: Sender<Event>,
    ctx: egui::Context,
    backend: RenderBackend,
) -> Renderer {
    let mut state = RendererState::default();
    let lanes = Latest::with_lanes(LANES, move |job: RenderJob| {
        let pane = job.pane;
        let id = job.id;
        let rendered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            render(&mut state, &backend, &tx, &ctx, job)
        }));
        if let Err(panic) = rendered {
            // Whatever the panic interrupted is suspect: start over from nothing.
            // The UI frees the presented textures once it stops drawing them.
            if let Some(Textures { state: gpu, ids }) = state.textures.take()
                && !ids.is_empty()
            {
                let ids = ids.into_values().collect();
                send(
                    &tx,
                    &ctx,
                    Event::RendererReset(RetiredTextures { state: gpu, ids }),
                );
            }
            // The frames' numbering goes on: the UI compares jobs against it.
            state = RendererState {
                published: Published {
                    frames: Vec::new(),
                    last: state.published.last,
                },
                ..RendererState::default()
            };
            send(
                &tx,
                &ctx,
                Event::Failed {
                    id,
                    task: TaskKind::Render(pane),
                    error: format!("Rendering failed: {}", super::panic_message(&*panic)),
                },
            );
        }
    });
    Renderer { lanes, seen: 0 }
}

/// Everything the renderer keeps between jobs, replaced as a whole after a panic.
#[derive(Default)]
struct RendererState {
    processor: Option<develop::PreviewRenderer>,
    textures: Option<Textures>,
    /// The monitor profile as the GPU applies it, per profile path.
    lut: Option<(PathBuf, Result<Arc<gpu::MonitorLut>, String>)>,
    /// What each pane last showed: the edit's, Before's, the reference's and
    /// the magnifier's.
    after: PaneState,
    before: PaneState,
    reference: PaneState,
    magnifier: PaneState,
    /// The frames sent that the UI may not have handled yet.
    published: Published<wgpu::Texture>,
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
/// The textures of the frames the renderer sent, numbered in the order it sends
/// them, that the UI may not have handled yet. A job's snapshot of the textures the
/// viewport draws is taken when it is queued, so it misses frames sent while it
/// waited; writing one of them would show the new pixels in the place of the frame
/// the viewport is taking. The UI notes the number of each frame it handles, taken
/// or ignored, and a taken frame's textures are in the snapshots after that, so a
/// job protects only those of frames sent after the last one the UI had handled.
struct Published<T> {
    frames: Vec<(u64, T)>,
    /// The number of the last frame sent; kept when the renderer starts over, so the
    /// UI's notes stay comparable.
    last: u64,
}
impl<T> Default for Published<T> {
    fn default() -> Self {
        Self {
            frames: Vec::new(),
            last: 0,
        }
    }
}
impl<T: Clone> Published<T> {
    /// Numbers the next frame, sent with `textures`.
    fn send(&mut self, textures: impl IntoIterator<Item = T>) -> u64 {
        self.last += 1;
        let n = self.last;
        self.frames.extend(textures.into_iter().map(|t| (n, t)));
        n
    }
    /// What a job queued once the UI had handled the frames up to `seen` must not
    /// write, besides its snapshot: the textures of the frames sent after them.
    fn unseen(&mut self, seen: u64) -> Vec<T> {
        self.frames.retain(|(n, _)| *n > seen);
        self.frames.iter().map(|(_, t)| t.clone()).collect()
    }
}

fn render(
    state: &mut RendererState,
    backend: &RenderBackend,
    tx: &Sender<Event>,
    ctx: &egui::Context,
    mut job: RenderJob,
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
    let sharpened = matches!(job.overlay, super::Overlay::Sharpening(_)).then(|| {
        if let Some([x, y, w, h]) = job.region {
            let g = develop::Geometry::new(&job.image, &job.recipe, 0);
            if w > 0
                && h > 0
                && x.checked_add(w).is_some_and(|v| v <= g.width)
                && y.checked_add(h).is_some_and(|v| v <= g.height)
            {
                let m = develop::sharpening::margin(job.image.photo_scale());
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
        }
        edit
    });
    // An Alt view comes at full resolution alone (see the test
    // `an_alt_view_shows_no_reduced_preview_while_its_slider_moves`), and its
    // render, read back from the GPU, says nothing of how quick the photo's is.
    let drafts = !replaced;
    let RendererState {
        processor,
        textures,
        lut,
        after,
        before,
        reference,
        magnifier,
        published,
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
    };
    let (whole_slot, region_slot) = match job.pane {
        Pane::After => (gpu::Slot::Whole, gpu::Slot::Region),
        Pane::Before => (gpu::Slot::BeforeWhole, gpu::Slot::BeforeRegion),
        Pane::Reference => (gpu::Slot::ReferenceWhole, gpu::Slot::ReferenceRegion),
        Pane::Magnifier => (gpu::Slot::Magnifier, gpu::Slot::Magnifier),
    };
    {
        let processor = processor.get_or_insert_with(|| match backend {
            #[cfg(test)]
            RenderBackend::Cpu => develop::PreviewRenderer::default(),
            RenderBackend::Gpu(None) => {
                develop::PreviewRenderer::with_gpu(crate::environment::gpu_options())
            }
            RenderBackend::Gpu(Some(state)) => {
                *textures = Some(Textures {
                    state: state.clone(),
                    ids: HashMap::new(),
                });
                develop::PreviewRenderer::with_processor(gpu::Processor::with_device(
                    state.device.clone(),
                    state.queue.clone(),
                    &state.adapter.get_info(),
                ))
            }
        });
        let t = Instant::now();
        let mut warning = String::new();
        // Only a presented frame applies the monitor profile on the GPU, and a job
        // with an overlay never does: it is drawn into CPU pixels, or for a threshold
        // view presented without it. Its LUT isn't built for it.
        let monitor = match (&job.monitor, textures.is_some()) {
            (Some(path), true) if job.overlay == super::Overlay::None => {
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
        let overlay = !matches!(
            job.overlay,
            super::Overlay::None | super::Overlay::Threshold(..)
        );
        let mut drawn: Vec<wgpu::Texture> = textures.as_ref().map_or_else(Vec::new, |t| {
            t.ids
                .iter()
                .filter(|(_, id)| job.drawn.contains(id))
                .map(|(texture, _)| texture.clone())
                .collect()
        });
        drawn.extend(published.unseen(job.seen));
        let display = |slot, navigator: bool, thumbnail: bool, scope: bool| {
            (textures.is_some() && !overlay).then(|| gpu::Display {
                slot,
                clipping: job.clipping,
                monitor: monitor.clone(),
                navigator: navigator.then_some(NAVIGATOR),
                thumbnail: thumbnail.then_some(THUMBNAIL),
                scope: scope.then_some(SCOPE),
                samples: job.samples,
                pixels: false,
                drawn: drawn.clone(),
            })
        };
        let whole = display(whole_slot, job.navigator, job.thumbnail, job.scope);
        let whole_draft = display(whole_slot, false, false, job.scope);
        let zoomed_display = display(region_slot, false, false, false);
        let status = |stage: RenderStage, backend: &str, warning: &str| {
            format!(
                "{} • {backend} • {:.0} ms{warning}",
                stage.label(),
                t.elapsed().as_secs_f64() * 1000.
            )
        };
        // CPU pixels: display bytes, overlays and reduced copies here, off the UI thread.
        let publish_pixels = |out: crate::rendered::Rendered,
                              judged: crate::rendered::Judged,
                              stage: RenderStage,
                              gpu: bool| {
            if job.cancel.load(Ordering::Relaxed) {
                return;
            }
            // A sharpening view is drawn before anything else reads the pixels,
            // from the render with its margin, then both are cropped to the region.
            let (out, view) = match (job.overlay, sharpened.as_ref()) {
                (super::Overlay::Sharpening(view), Some(edit)) => {
                    // Output pixels per pixel of the photo: a region is at 100%
                    // of the decoded image, a Fit reduced from it.
                    let decoded = develop::Geometry::new(&job.image, &job.recipe, 0).width;
                    let reduced = match job.region {
                        Some(_) => 1.,
                        None => out.width as f32 / decoded.max(1) as f32,
                    };
                    let scale = job.image.photo_scale() * reduced;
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
                super::Overlay::None => {}
                super::Overlay::Spots(threshold) => {
                    rgb = develop::retouch::visualize_spots(&out, threshold);
                }
                super::Overlay::Mask {
                    index,
                    color,
                    opacity,
                } => {
                    let weights = develop::masks::overlay_weights(
                        &job.image,
                        &job.recipe,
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
                super::Overlay::Sharpening(_) => {
                    if let Some(view) = view {
                        rgb = view;
                    }
                }
                // The view is the render itself.
                super::Overlay::Threshold(..) => {}
            }
            // The clipping warnings are of the photo, not of a view in its place.
            if !replaced {
                job.clipping.paint(&mut rgb, &judged);
            }
            let navigator = (job.navigator && job.region.is_none())
                .then(|| reduce(&rgb, NAVIGATOR))
                .flatten();
            send(
                tx,
                ctx,
                Event::Rendered {
                    id: job.id,
                    pane: job.pane,
                    // A threshold view's is the photo's, judged from the render it shows.
                    histogram: judged.histogram,
                    preview: Preview::Pixels {
                        image: out,
                        display_rgb: rgb,
                        navigator,
                    },
                    thumbnail,
                    samples,
                    scope,
                    stage,
                    status: status(stage, if gpu { "GPU finish" } else { "CPU" }, &warning),
                },
            );
        };
        // The AI Denoise source and negative measurement crop this job captured.
        processor.set_ai(job.ai.clone());
        processor.set_measure_crop(job.measure_crop);
        let (side, hdr) = match job.overlay {
            super::Overlay::Threshold(side, hdr) => (Some(side), hdr),
            _ => (None, None),
        };
        processor.set_threshold(side);
        processor.set_threshold_hdr(hdr);
        processor.set_hdr_marks(job.hdr.and_then(|h| h.marks));
        processor.set_judged(judged(&job));
        // The frames this job sends, protected from the next jobs' renders.
        let sent = std::cell::RefCell::new(&mut *published);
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
            let mut publish = |out: Output,
                               hdr: Option<gpu::HdrFrame>,
                               stage: RenderStage,
                               cache: bool,
                               gpu: bool| match out {
                Output::Pixels(out, judged) => {
                    if let (Some(textures), Some(hdr)) = (textures.as_mut(), hdr) {
                        textures.release(hdr.released);
                    }
                    publish_pixels(out.clone(), judged.clone(), stage, gpu);
                    Some(Shot::Pixels(out, judged))
                }
                Output::Frame(frame) => {
                    let textures = textures.as_mut()?;
                    textures.release(frame.released);
                    let (id, size) = textures.id(&frame.texture);
                    let hdr = hdr.and_then(|h| {
                        textures.release(h.released);
                        let super::HdrJob { headroom, marks } = job.hdr?;
                        let (id, size) = textures.id(&h.texture);
                        Some((
                            super::HdrTexture {
                                id,
                                size,
                                headroom,
                                marks,
                            },
                            (h.texture, h.generation),
                        ))
                    });
                    let presented = Presented {
                        id,
                        size,
                        navigator: frame.navigator.as_ref().map(|(t, _)| textures.id(t)),
                        hdr: hdr.as_ref().map(|h| h.0),
                    };
                    let scope = frame.scope.map(scope_bytes);
                    if !job.cancel.load(Ordering::Relaxed) {
                        let published = sent.borrow_mut().send(
                            [frame.texture.clone()]
                                .into_iter()
                                .chain(frame.navigator.as_ref().map(|n| n.0.clone()))
                                .chain(hdr.as_ref().map(|h| h.1.0.clone())),
                        );
                        send(
                            tx,
                            ctx,
                            Event::Rendered {
                                id: job.id,
                                pane: job.pane,
                                preview: presented.preview(published),
                                histogram: frame.histogram.clone(),
                                thumbnail: frame
                                    .thumbnail
                                    .and_then(|(w, h, rgb)| image::RgbImage::from_raw(w, h, rgb)),
                                samples: frame
                                    .samples
                                    .and_then(|(w, h, rgb)| image::RgbImage::from_raw(w, h, rgb)),
                                scope: scope.clone(),
                                stage,
                                status: status(stage, gpu_label(&presented), &warning),
                            },
                        );
                    }
                    cache.then_some(Shot::Frame {
                        texture: frame.texture,
                        generation: frame.generation,
                        navigator: frame.navigator.map(Box::new),
                        preview: presented,
                        histogram: frame.histogram,
                        scope,
                        hdr: hdr.map(|h| Box::new(h.1)),
                    })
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
            if let Some(shown) = cached.as_ref().filter(|s| s.matches(&job, processor.gpu())) {
                match &shown.out {
                    Shot::Pixels(out, judged) => {
                        publish_pixels(out.clone(), judged.clone(), stage, false)
                    }
                    Shot::Frame {
                        texture,
                        navigator,
                        preview,
                        histogram,
                        scope,
                        hdr,
                        ..
                    } => {
                        let published = sent.borrow_mut().send(
                            [texture.clone()]
                                .into_iter()
                                .chain(navigator.as_ref().map(|n| n.0.clone()))
                                .chain(hdr.as_ref().map(|h| h.0.clone())),
                        );
                        send(
                            tx,
                            ctx,
                            Event::Rendered {
                                id: job.id,
                                pane: job.pane,
                                preview: preview.preview(published),
                                histogram: histogram.clone(),
                                thumbnail: None,
                                samples: None,
                                scope: scope.clone().filter(|_| job.scope),
                                stage,
                                status: status(stage, gpu_label(preview), &warning),
                            },
                        )
                    }
                }
                *showing_region = job.region.is_some();
                if measures && job.region.is_some() && job.pane == Pane::After {
                    whole_histogram(&job, processor, fit, whole_shown, tx, ctx)?;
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
                    let ai_changed = zoomed.as_ref().is_some_and(|s| {
                        !Origin::is_ai(&s.ai, &job.ai)
                            || s.recipe.ai_denoise != job.recipe.ai_denoise
                    });
                    if drafts && region_drafts.wanted(*showing_region) && !ai_changed {
                        let out = processor.render_region_preview_to(
                            &job.image,
                            &job.recipe,
                            region,
                            Cancel::new(&job.cancel),
                            zoomed_display.as_ref(),
                        )?;
                        let gpu = processor.used_gpu();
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
                        publish(out, hdr, RenderStage::Draft, false, gpu);
                    }
                    let started = Instant::now();
                    let out = processor.render_to(
                        &job.image,
                        &job.recipe,
                        0,
                        Some(region),
                        Cancel::new(&job.cancel),
                        zoomed_display.as_ref(),
                    )?;
                    // Only a frame presented on the GPU is finished when it returns.
                    if drafts {
                        region_drafts.rendered(started.elapsed(), matches!(out, Output::Frame(_)));
                    }
                    out
                };
                let gpu = processor.used_gpu();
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
                *zoomed = publish(out, hdr, RenderStage::Region, true, gpu)
                    .map(|out| Shown::new(&job, out));
                *showing_region = true;
                // Only the edit's histogram is shown.
                if measures && job.pane == Pane::After {
                    whole_histogram(&job, processor, fit, whole_shown, tx, ctx)?;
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
                let g = develop::Geometry::new(&job.image, &job.recipe, job.max_edge);
                draft_edge(g.width, g.height)
            };
            if drafts
                && fit_drafts.wanted(editing)
                && let Some(edge) = draft()
            {
                let out = processor.render_to(
                    &job.image,
                    &job.recipe,
                    edge,
                    None,
                    Cancel::new(&job.cancel),
                    whole_draft.as_ref(),
                )?;
                let gpu = processor.used_gpu();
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
                publish(out, hdr, RenderStage::Draft, false, gpu);
            }
            let started = Instant::now();
            let out = processor.render_to(
                &job.image,
                &job.recipe,
                job.max_edge,
                None,
                Cancel::new(&job.cancel),
                whole.as_ref(),
            )?;
            if drafts {
                fit_drafts.rendered(started.elapsed(), matches!(out, Output::Frame(_)));
            }
            let gpu = processor.used_gpu();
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
            *fit = publish(out, hdr, RenderStage::Fit, true, gpu).map(|out| Shown::new(&job, out));
            *showing_region = false;
            Ok(())
        })();
        if let Err(e) = result
            && !job.cancel.load(Ordering::Relaxed)
        {
            send(
                tx,
                ctx,
                Event::Failed {
                    id: job.id,
                    task: TaskKind::Render(job.pane),
                    error: e.to_string(),
                },
            );
        }
    }
}

type Histogram = Box<crate::rendered::Histogram>;
/// A whole photo's histogram, its frame for the vectorscope if one was made, and
/// what they were rendered from: the image, its AI Denoise source, the edit, and
/// any negative measurement crop override.
type WholeHistogram = (
    Origin,
    Option<Origin>,
    Recipe,
    Option<develop::MeasureCrop>,
    // The Fit size it was measured at.
    u32,
    Histogram,
    Option<ScopeFrame>,
);

/// At 100% the view shows a region, but the histogram and the vectorscope
/// describe the whole photo, as Lightroom's do: from the Fit render of the same
/// edit when there is one, and otherwise from a render at the Fit's size, which
/// reuses the Fit view's cached stages.
fn whole_histogram(
    job: &RenderJob,
    processor: &mut develop::PreviewRenderer,
    fit: &Option<Shown>,
    whole: &mut Option<WholeHistogram>,
    tx: &Sender<Event>,
    ctx: &egui::Context,
) -> anyhow::Result<()> {
    // The same edit, measured at the same Fit size.
    let same = |image: &Origin,
                ai: &Option<Origin>,
                recipe: &Recipe,
                measure_crop: Option<develop::MeasureCrop>,
                max_edge: u32| {
        image.is(&job.image)
            && Origin::is_ai(ai, &job.ai)
            && *recipe == job.recipe
            && measure_crop == job.measure_crop
            && max_edge == job.max_edge
    };
    let wanted = |scope: &Option<ScopeFrame>| scope.is_some() || !job.scope;
    let kept = whole
        .as_ref()
        .filter(|(i, a, r, mc, edge, _, scope)| same(i, a, r, *mc, *edge) && wanted(scope));
    // Only a Fit render that measures the edit ([`super::Overlay::measures`]).
    let fitted = fit.as_ref().filter(|s| {
        same(&s.image, &s.ai, &s.recipe, s.measure_crop, s.max_edge)
            && s.overlay.measures()
            && match &s.out {
                // A threshold view's pixels are the view's: no vectorscope of the photo.
                Shot::Pixels(..) => !s.overlay.replaces_photo() || !job.scope,
                Shot::Frame { scope, .. } => wanted(scope),
            }
    });
    let (histogram, scope) = if let Some((.., histogram, scope)) = kept {
        (histogram.clone(), scope.clone())
    } else if let Some(shown) = fitted {
        match &shown.out {
            Shot::Pixels(out, judged) => (
                judged.histogram.clone(),
                job.scope.then(|| scope_frame(out)),
            ),
            Shot::Frame {
                histogram, scope, ..
            } => (histogram.clone(), scope.clone()),
        }
    } else if !job.scope {
        // The histogram alone: the photo judged, with no sRGB render for a vectorscope.
        let judged = processor.judge(
            &job.image,
            &job.recipe,
            job.max_edge,
            Cancel::new(&job.cancel),
        )?;
        (judged.histogram, None)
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
        (judged.histogram, job.scope.then(|| scope_frame(&out)))
    };
    *whole = Some((
        Origin::of(&job.image),
        Origin::of_ai(&job.ai),
        job.recipe.clone(),
        job.measure_crop,
        job.max_edge,
        histogram.clone(),
        scope.clone(),
    ));
    if !job.cancel.load(Ordering::Relaxed) {
        send(
            tx,
            ctx,
            Event::Histogram {
                id: job.id,
                histogram,
                scope: scope.filter(|_| job.scope),
            },
        );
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
    use std::sync::{Arc, atomic::AtomicBool};
    /// Two jobs queued while the viewport draws a frame: the first sends frame 1, in
    /// texture `a`, and the second, queued before the UI handled frame 1, must not
    /// write `a`, which the viewport may be about to draw. Once the UI has handled a
    /// frame, taken or ignored, its textures are no longer this protection's: a
    /// taken one is in the next snapshot of drawn textures. A texture sent again, in
    /// a cached frame, stays protected for its last sending, and so do a frame's
    /// minimap and HDR textures however many frames come before them.
    #[test]
    fn a_queued_render_never_writes_a_frame_the_viewport_has_not_taken_yet() {
        let mut published = Published::default();
        assert!(published.unseen(0).is_empty());
        assert_eq!(published.send(["a"]), 1);
        assert_eq!(
            published.unseen(0),
            ["a"],
            "the second job was queued first"
        );
        assert_eq!(published.send(["b", "b-minimap"]), 2);
        assert_eq!(published.unseen(1), ["b", "b-minimap"], "the UI handled 1");
        // Frame 1's texture sent again from the cache.
        assert_eq!(published.send(["a"]), 3);
        assert_eq!(published.unseen(2), ["a"]);
        assert!(published.unseen(3).is_empty());
        for n in 4..20 {
            published.send(["c", "c-minimap", "c-hdr"]);
            assert_eq!(published.unseen(n - 1), ["c", "c-minimap", "c-hdr"]);
        }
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
        })
    }
    /// Renders one job and returns its published stages and final pixels.
    fn run(
        worker: &Renderer,
        rx: &std::sync::mpsc::Receiver<Event>,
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
        rx: &std::sync::mpsc::Receiver<Event>,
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
        rx: &std::sync::mpsc::Receiver<Event>,
        pane: Pane,
        id: u64,
        image: &Arc<CameraImage>,
        recipe: &Recipe,
        region: Option<[u32; 4]>,
        max_edge: u32,
        ai: Option<develop::AiSource>,
    ) -> Vec<(RenderStage, Vec<[f32; 3]>)> {
        worker.submit(RenderJob {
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
            drawn: Vec::new(),
            seen: 0,
            hdr: None,
            measure_crop: None,
        });
        let mut stages = Vec::new();
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                Event::Rendered {
                    preview: Preview::Pixels { image, .. },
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
                Event::Failed { error, .. } => panic!("{error}"),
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
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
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
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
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
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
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
                    Event::Histogram {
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
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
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
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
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
    #[test]
    fn before_renders_beside_the_edit_keep_the_edits_views() {
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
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
        let (taken, taking) = std::sync::mpsc::channel();
        let (release, held) = std::sync::mpsc::channel();
        let worker = holding(taken, held);
        let image = image();
        let job = |pane, id| RenderJob {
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
            drawn: Vec::new(),
            seen: 0,
            hdr: None,
            measure_crop: None,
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
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
        let recipe = Recipe::default();
        // Fewer pixels than its size says: indexing it panics.
        let mut broken = (*image()).clone();
        broken.pixels = broken.pixels[..10].to_vec().into();
        worker.submit(RenderJob {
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
            drawn: Vec::new(),
            seen: 0,
            hdr: None,
            measure_crop: None,
        });
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                Event::Failed { id: 1, task, .. } => {
                    assert_eq!(task, TaskKind::Render(Pane::After));
                    break;
                }
                Event::Rendered { id: 1, .. } => panic!("the broken image rendered"),
                _ => {}
            }
        }
        assert_eq!(run(&worker, &rx, 2, &image(), &recipe, None).len(), 1);
    }
    #[test]
    fn the_histogram_describes_the_whole_photo_at_100_percent() {
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
        let image = image();
        let mut recipe = Recipe::default();
        let region = Some([10, 10, 80, 60]);
        // The histogram each job ends with, as the app keeps it.
        let histogram = |id: u64, recipe: &Recipe, region: Option<[u32; 4]>| {
            worker.submit(RenderJob {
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
                drawn: Vec::new(),
                seen: 0,
                hdr: None,
                measure_crop: None,
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    Event::Rendered {
                        id: i,
                        stage,
                        histogram,
                        ..
                    } if i == id && region.is_none() && stage != RenderStage::Draft => {
                        return histogram;
                    }
                    Event::Histogram {
                        id: i, histogram, ..
                    } if i == id => return histogram,
                    Event::Failed { error, .. } => panic!("{error}"),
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
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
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
            drawn: Vec::new(),
            hdr: None,
            measure_crop: None,
            seen: 0,
        });
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                Event::Rendered {
                    id: 1,
                    preview: Preview::Pixels { display_rgb, .. },
                    histogram,
                    stage,
                    ..
                } if stage != RenderStage::Draft => {
                    assert_eq!(histogram, judged.histogram);
                    assert_eq!(display_rgb, expected);
                    break;
                }
                Event::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
    }
    /// The whole photo's histogram a 100% region gets is measured at the region's
    /// Fit size: a Fit render or a histogram kept at another size isn't taken for it.
    #[test]
    fn the_whole_histogram_follows_the_fit_size() {
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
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
                drawn: Vec::new(),
                hdr: None,
                measure_crop: None,
                seen: 0,
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    Event::Rendered {
                        id: i,
                        histogram,
                        stage,
                        ..
                    } if i == id && region.is_none() && stage != RenderStage::Draft => {
                        return histogram;
                    }
                    Event::Histogram {
                        id: i, histogram, ..
                    } if i == id => return histogram,
                    Event::Failed { error, .. } => panic!("{error}"),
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
    /// Pixels rendered on the CPU are judged only where a histogram or warnings show:
    /// a 100% region's own histogram is never shown (the whole photo's is), nor is
    /// Before's, so with the warnings off they render once, unjudged. Kept and asked
    /// for again with the warnings on, they are judged.
    #[test]
    fn pixels_are_judged_only_where_they_are_measured() {
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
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
                drawn: Vec::new(),
                hdr: None,
                measure_crop: None,
                seen: 0,
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    Event::Rendered {
                        id: i,
                        preview: Preview::Pixels { display_rgb, .. },
                        histogram,
                        stage,
                        ..
                    } if i == id && stage != RenderStage::Draft => {
                        return (display_rgb, histogram);
                    }
                    Event::Failed { error, .. } => panic!("{error}"),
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
    /// A kept render serves the same job again, warnings on or off, unless it wasn't
    /// judged and the job shows warnings: a view in place of the photo shows none, so
    /// its kept render serves it with J on.
    #[test]
    fn a_kept_render_serves_its_job_unless_it_lacks_warnings_shown() {
        use crate::app::worker::Overlay;
        use crate::develop::sharpening::SharpeningPreview;
        use crate::rendered::{ClipOverlay, ClipSide};
        let job = |region: Option<[u32; 4]>, overlay: Overlay, clipping: ClipOverlay| RenderJob {
            id: 1,
            pane: Pane::After,
            image: image(),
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
            drawn: Vec::new(),
            hdr: None,
            measure_crop: None,
            seen: 0,
        };
        let warned = ClipOverlay {
            highlights: true,
            ..ClipOverlay::NONE
        };
        let pixels = || {
            Shot::Pixels(
                crate::rendered::Rendered {
                    width: 1,
                    height: 1,
                    pixels: vec![[0.5; 3]],
                },
                Default::default(),
            )
        };
        let region = Some([10, 10, 80, 60]);
        for (region, overlay) in [
            (None, Overlay::Sharpening(SharpeningPreview::Radius)),
            (region, Overlay::Sharpening(SharpeningPreview::Radius)),
            (region, Overlay::Threshold(ClipSide::Highlights, None)),
        ] {
            let asked = job(region, overlay, warned);
            let kept = Shown::new(&asked, pixels());
            assert!(kept.matches(&asked, None), "{region:?} {overlay:?}");
        }
        let unjudged = Shown::new(&job(region, Overlay::None, ClipOverlay::NONE), pixels());
        assert!(!unjudged.matches(&job(region, Overlay::None, warned), None));
    }
    /// A threshold view at 100% shows no warnings, and its region's histogram is never
    /// shown: with J on, its pixels on the CPU aren't judged.
    #[test]
    fn a_threshold_views_region_is_not_judged() {
        use crate::rendered::ClipSide;
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
        worker.submit(RenderJob {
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
            overlay: crate::app::worker::Overlay::Threshold(ClipSide::Highlights, None),
            ai: None,
            drawn: Vec::new(),
            hdr: None,
            measure_crop: None,
            seen: 0,
        });
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                Event::Rendered {
                    id: 1,
                    histogram,
                    stage: RenderStage::Region,
                    ..
                } => {
                    assert_eq!(*histogram, crate::rendered::Histogram::EMPTY);
                    break;
                }
                Event::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
    }
    /// A sharpening view is drawn, gray, from the photo as it renders without
    /// sharpening, in place of the photo and its clipping warnings.
    #[test]
    fn a_sharpening_view_replaces_the_photo_with_its_gray_view() {
        use crate::develop::sharpening::SharpeningPreview;
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
        let image = image();
        let recipe = Recipe {
            sharpening: 0.8,
            sharpening_masking: 0.,
            ..Default::default()
        };
        let region = Some([10, 10, 80, 60]);
        let mut id = 0;
        let mut shown = |overlay: crate::app::worker::Overlay| {
            id += 1;
            worker.submit(RenderJob {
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
                drawn: Vec::new(),
                seen: 0,
                hdr: None,
                measure_crop: None,
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    Event::Rendered {
                        preview:
                            Preview::Pixels {
                                image, display_rgb, ..
                            },
                        stage,
                        id: i,
                        ..
                    } if i == id && stage != RenderStage::Draft => {
                        return (image.pixels, display_rgb);
                    }
                    Event::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        let (sharpened, _) = shown(crate::app::worker::Overlay::None);
        let (unsharpened, amount) = shown(crate::app::worker::Overlay::Sharpening(
            SharpeningPreview::Amount,
        ));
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
        let (_, masking) = shown(crate::app::worker::Overlay::Sharpening(
            SharpeningPreview::Masking,
        ));
        assert!(masking.iter().all(|v| *v == 255));
    }
    /// A sharpening view is rendered without the edit's sharpening, grain and
    /// vignette, so it makes no Library thumbnail of the edit.
    #[test]
    fn a_sharpening_view_makes_no_thumbnail() {
        use crate::develop::sharpening::SharpeningPreview;
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
        let image = image();
        let mut id = 0;
        let mut thumbnail = |overlay: crate::app::worker::Overlay| {
            id += 1;
            worker.submit(RenderJob {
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
                drawn: Vec::new(),
                seen: 0,
                hdr: None,
                measure_crop: None,
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    Event::Rendered {
                        thumbnail,
                        stage,
                        id: i,
                        ..
                    } if i == id && stage != RenderStage::Draft => return thumbnail.is_some(),
                    Event::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        assert!(thumbnail(crate::app::worker::Overlay::None));
        assert!(!thumbnail(crate::app::worker::Overlay::Sharpening(
            SharpeningPreview::Amount
        )));
    }
    /// At 100% a sharpening view's blur reaches past the region as the
    /// sharpening's does: its edges are as in the view of the whole photo.
    #[test]
    fn a_sharpening_view_of_a_region_matches_the_whole_photos() {
        use crate::develop::sharpening::SharpeningPreview;
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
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
                overlay: crate::app::worker::Overlay::Sharpening(SharpeningPreview::Radius),
                ai: None,
                drawn: Vec::new(),
                seen: 0,
                hdr: None,
                measure_crop: None,
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    Event::Rendered {
                        preview: Preview::Pixels { display_rgb, .. },
                        stage,
                        id: i,
                        ..
                    } if i == id && stage != RenderStage::Draft => return display_rgb,
                    Event::Failed { error, .. } => panic!("{error}"),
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
        use crate::app::worker::Overlay;
        use crate::develop::sharpening::SharpeningPreview;
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
        let image = image();
        let region = Some([10, 10, 80, 60]);
        let mut id = 0;
        let mut shown = |recipe: &Recipe, overlay: Overlay| {
            id += 1;
            worker.submit(RenderJob {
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
                drawn: Vec::new(),
                seen: 0,
                hdr: None,
                measure_crop: None,
            });
            let mut stages = Vec::new();
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    Event::Rendered {
                        preview: Preview::Pixels { display_rgb, .. },
                        stage,
                        id: i,
                        ..
                    } if i == id => {
                        stages.push((stage, display_rgb));
                        if stage != RenderStage::Draft {
                            return stages;
                        }
                    }
                    Event::Failed { error, .. } => panic!("{error}"),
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
        use crate::app::worker::Overlay;
        use crate::develop::sharpening::SharpeningPreview;
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
        let image = image();
        let mut recipe = Recipe {
            sharpening: 0.8,
            ..Default::default()
        };
        recipe.effects.vignette = -0.8;
        let submit = |id: u64, region: Option<[u32; 4]>, overlay: Overlay| {
            worker.submit(RenderJob {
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
                drawn: Vec::new(),
                seen: 0,
                hdr: None,
                measure_crop: None,
            });
        };
        // Fit: none of navigator, thumbnail, samples or scope is produced.
        submit(1, None, Overlay::Sharpening(SharpeningPreview::Masking));
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                Event::Rendered {
                    id: 1,
                    preview: Preview::Pixels { navigator, .. },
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
                Event::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
        // 100%: a sharpening view emits no whole-photo histogram. Wait for
        // job 2's region render first (the renderer keeps only the latest job
        // per pane), then submit job 3 as a barrier so any Event::Histogram
        // for job 2 would arrive before job 3's Rendered event.
        submit(
            2,
            Some([10, 10, 80, 60]),
            Overlay::Sharpening(SharpeningPreview::Radius),
        );
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                Event::Rendered {
                    id: 2,
                    stage: RenderStage::Region,
                    ..
                } => break,
                Event::Histogram { id: 2, .. } => {
                    panic!("a sharpening view must not emit a whole-photo histogram");
                }
                Event::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
        submit(3, None, Overlay::None);
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                Event::Histogram { id: 2, .. } => {
                    panic!("a sharpening view must not emit a whole-photo histogram");
                }
                Event::Rendered {
                    id: 3,
                    stage: RenderStage::Fit,
                    ..
                } => break,
                Event::Failed { error, .. } => panic!("{error}"),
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
        use crate::app::worker::Overlay;
        use crate::rendered::ClipSide;
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
        let image = image();
        let recipe = Recipe {
            exposure: -2.5,
            blacks: -1.,
            ..Default::default()
        };
        let submit = |id: u64, region: Option<[u32; 4]>, overlay: Overlay| {
            worker.submit(RenderJob {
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
                drawn: Vec::new(),
                seen: 0,
                hdr: None,
                measure_crop: None,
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
                Event::Rendered {
                    id: 1,
                    preview:
                        Preview::Pixels {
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
                Event::Failed { error, .. } => panic!("{error}"),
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
                    Event::Histogram {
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
                    Event::Failed { error, .. } => panic!("{error}"),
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
        use crate::app::worker::Overlay;
        use crate::rendered::ClipSide;
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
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
                drawn: Vec::new(),
                seen: 0,
                hdr: None,
                measure_crop: None,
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
                    Event::Histogram {
                        id: i, histogram, ..
                    } => {
                        histograms.push((i, histogram));
                        if i == 3 {
                            break;
                        }
                    }
                    Event::Rendered { id: i, stage, .. }
                        if i == id && stage != RenderStage::Draft && id < 3 =>
                    {
                        break;
                    }
                    Event::Failed { error, .. } => panic!("{error}"),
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
        use crate::app::worker::Overlay;
        use crate::develop::sharpening::SharpeningPreview;
        use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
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
                drawn: Vec::new(),
                seen: 0,
                hdr: None,
                measure_crop: None,
            });
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    Event::Rendered {
                        preview: Preview::Pixels { display_rgb, .. },
                        stage,
                        id: i,
                        ..
                    } if i == id && stage != RenderStage::Draft => return display_rgb,
                    Event::Failed { error, .. } => panic!("{error}"),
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
        use crate::app::worker::Overlay;
        use crate::develop::sharpening::SharpeningPreview;
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
        worker.submit(RenderJob {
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
            drawn: Vec::new(),
            seen: 0,
            hdr: None,
            measure_crop: None,
        });
        match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
            Event::Failed { id: 1, error, .. } => {
                assert!(
                    error.contains("Invalid viewport region"),
                    "expected invalid viewport region error, got: {error}"
                );
            }
            _ => panic!("expected Event::Failed for out-of-bounds region"),
        }
    }
    /// A job asking for the vectorscope's frame gets it with each render of the
    /// whole photo, as finished and without overlays, and at 100% with the whole
    /// photo's histogram rather than the region; a job not asking gets none, and
    /// a whole histogram kept without one is not reused for a job asking.
    #[test]
    fn the_scope_frame_comes_with_the_whole_photo() {
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = renderer(tx, egui::Context::default());
        let image = image();
        let recipe = Recipe::default();
        let region = Some([10, 10, 80, 60]);
        // What each event of a job carried: the stage (none for the whole
        // histogram), the frame's pixels, and the scope's frame.
        let frames = |id: u64, region: Option<[u32; 4]>, scope: bool| {
            worker.submit(RenderJob {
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
                drawn: Vec::new(),
                seen: 0,
                hdr: None,
                measure_crop: None,
            });
            let mut seen = Vec::new();
            loop {
                match rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap() {
                    Event::Rendered {
                        id: i,
                        stage,
                        preview: Preview::Pixels { image, .. },
                        scope,
                        ..
                    } if i == id => {
                        seen.push((Some(stage), Some(image), scope));
                        if region.is_none() && stage != RenderStage::Draft {
                            return seen;
                        }
                    }
                    Event::Histogram { id: i, scope, .. } if i == id => {
                        seen.push((None, None, scope));
                        return seen;
                    }
                    Event::Failed { error, .. } => panic!("{error}"),
                    _ => {}
                }
            }
        };
        let fit = frames(1, None, true);
        for (_, out, scope) in &fit {
            let (out, scope) = (out.as_ref().unwrap(), scope.as_ref().expect("a frame"));
            // Within the scope's edge already: the render as it is, unpainted.
            assert_eq!((scope.width, scope.height), (out.width, out.height));
            assert_eq!(scope.pixels, develop::quality::reduced(out, SCOPE).pixels);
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
}
