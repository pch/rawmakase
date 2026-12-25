//! Develop's vectorscope: the whole photo's colors by hue and saturation alone,
//! as a Rec. 709 video vectorscope plots them ([`crate::rendered::Vectorscope`]),
//! in the histogram's card, under it. It is off until the user shows it, and the
//! choice, with its skin wedge, zoom, size and whether it compares with a
//! reference, is kept in the session.
//!
//! It is measured on the frames the preview renders, so it moves with a slider
//! as the photo does: while the card shows, each render of the whole photo, its
//! reduced drafts during a drag included, also reads back a copy [`EDGE`] pixels
//! long ([`ScopeFrame`]), and at 100% the whole photo's
//! comes with its histogram. So it describes the whole photo whatever the zoom,
//! as the histogram does. It renders the edit itself only for a range mask in an
//! HDR edit with SDR rendition sliders set ([`render`]). An HDR edit's scope is
//! of its SDR rendition, which every render presents.
//!
//! The Reference View photo has no such frames: its scope renders on the
//! worker, keyed by the photo, the edit and its AI Denoise source ([`Key`]). The
//! worker keeps a CPU renderer and the photo reduced to twice [`EDGE`] between
//! edits of one photo, so another edit reruns only the stages it changes.
//!
//! Each scope is measured on a latest-only worker of its own. It works only
//! while the card shows: hiding the card cancels the work under way and has
//! the worker let go of the photo ([`Vectorscopes::set_shown`]). An earlier edit's
//! scope of the same photo finishes and shows on the way, as the preview's
//! renders do, so a slider dragged faster than the worker measures still moves
//! the trace; a result older than the one shown is dropped. While the next edit
//! is measured, the last scope of the same photo stays; another photo's never
//! shows.
//!
//! While the Mask tool has a mask selected, the scope is of what that mask
//! selects: each pixel counts by the mask's weight on it, as the mask's
//! adjustments reach it, and its colors are the finished edit's, so the mask's
//! own sliders move its cloud. The weights are of the frame's own edit, so they
//! always match its pixels. The rest of the photo is left out of the scope
//! altogether. The menu's Selected Mask Only turns this off ([`VectorscopeView::mask_only`]).
//! Clicking the mask's name on the scope pins the scope to it: it stays on that
//! mask with any tool, the whole photo's controls included, until the name is
//! clicked again (`Editor::scope_pin`). The pin is not saved in the session.
use crate::app::worker::latest::Latest;
use crate::app::worker::renderer::ScopeFrame;
use crate::camera_data::CameraImage;
use crate::model::masks::MaskShape;
use crate::model::recipe::Recipe;
use crate::rendered::Vectorscope;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

/// The long edge of the photo the scope is measured on, as the HDR histogram's
/// (`hdr_histogram::EDGE`): enough pixels for a smooth trace over
/// [`crate::rendered::VECTORSCOPE_CELLS`] cells, few enough to measure in a few
/// milliseconds.
pub const EDGE: u32 = crate::app::worker::renderer::SCOPE_EDGE;

/// The scope's side, in points, until the user drags it to another size.
pub const DEFAULT_SIDE: u16 = 180;
/// The smallest side the scope can be dragged to: room for the zoom button in
/// its corner clear of the rim, and the trace still legible.
pub const MIN_SIDE: u16 = 120;
/// The largest side a saved session's size is read back as; the panel's width
/// limits it further as it is drawn.
pub const MAX_SAVED_SIDE: u16 = 1000;

/// What the user chose to see: whether the scope shows, with the skin wedge,
/// at twice the scale, how large and whether it compares with a reference.
/// Saved in the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VectorscopeView {
    pub shown: bool,
    /// The wedge of skin tones around the skin tone line, off by default; the
    /// line itself always shows.
    pub skin_wedge: bool,
    /// Twice the scale: Cb and Cr from -0.25 to 0.25 fill the scope, for the
    /// low saturations most photos have.
    pub zoomed: bool,
    /// Show Both Photos: in Reference View, the reference's trace in orange
    /// beside the edit's, which turns azure to tell them apart. Elsewhere, or
    /// off, the trace is in the hues it plots.
    pub reference_trace: bool,
    /// The side the user dragged the scope to, in points; drawn no wider than
    /// the panel.
    pub side: u16,
    /// While the Mask tool has a mask selected, show only what it selects.
    pub mask_only: bool,
}
impl Default for VectorscopeView {
    fn default() -> Self {
        Self {
            shown: false,
            skin_wedge: false,
            zoomed: false,
            side: DEFAULT_SIDE,
            reference_trace: false,
            mask_only: true,
        }
    }
}
/// The preview's latest frame of the whole photo for the scope, with the photo,
/// the edit, the SDR rendition mode, and the AI source it was rendered from:
/// what the edit's scope is measured on.
#[derive(Clone)]
pub struct Frame {
    image: Weak<CameraImage>,
    recipe: Recipe,
    pixels: ScopeFrame,
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
    ai: Option<crate::develop::AiSource>,
}
impl Frame {
    /// The frame `pixels` of `image`, rendered with `recipe` under `sdr_rendition`
    /// and `ai`.
    pub fn new(
        image: &Arc<CameraImage>,
        recipe: Recipe,
        pixels: ScopeFrame,
        sdr_rendition: crate::model::hdr::SdrRenditionMode,
        ai: Option<crate::develop::AiSource>,
    ) -> Self {
        Self {
            image: Arc::downgrade(image),
            recipe,
            pixels,
            sdr_rendition,
            ai,
        }
    }
    pub fn image(&self) -> &Weak<CameraImage> {
        &self.image
    }
    pub fn recipe(&self) -> &Recipe {
        &self.recipe
    }
}

/// What a scope was measured for: the decoded photo, by its allocation (held
/// weakly, as `curve_histogram::Key` holds it), the edit as rendered,
/// the preview's frame of it, or without one the AI Denoise source a render
/// blends in, and the mask whose selection it shows, if any, by its index in the
/// edit's masks.
#[derive(Clone)]
pub struct Key {
    image: Weak<CameraImage>,
    recipe: Recipe,
    /// The frame measured, by its allocation; `None` renders `recipe`.
    frame: Option<ScopeFrame>,
    ai: Option<crate::develop::AiSource>,
    mask: Option<usize>,
    filters: Arc<crate::develop::filters::ResolvedFilters>,
    sdr_rendition: crate::model::hdr::SdrRenditionMode,
}
impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Key")
            .field("frame", &self.frame.as_ref().map(Arc::as_ptr))
            .field("mask", &self.mask)
            .finish_non_exhaustive()
    }
}
impl Key {
    /// The scope of `image` with `recipe`, rendered on the worker.
    pub fn new(
        image: &Arc<CameraImage>,
        recipe: &Recipe,
        ai: Option<&crate::develop::AiSource>,
    ) -> Self {
        Self {
            image: Arc::downgrade(image),
            recipe: recipe.as_rendered().into_owned(),
            frame: None,
            ai: ai.cloned(),
            mask: None,
            filters: Arc::new(crate::develop::filters::ResolvedFilters::none()),
            sdr_rendition: crate::model::hdr::SdrRenditionMode::HdrOff,
        }
    }
    /// The scope of the preview's `frame`.
    pub fn of_frame(frame: &Frame) -> Self {
        Self {
            image: frame.image.clone(),
            recipe: frame.recipe.clone(),
            frame: Some(frame.pixels.clone()),
            ai: frame.ai.clone(),
            mask: None,
            filters: Arc::new(crate::develop::filters::ResolvedFilters::none()),
            sdr_rendition: frame.sdr_rendition,
        }
    }
    /// Attaches resolved extension filters used if the worker renders the photo.
    pub fn with_filters(self, filters: Arc<crate::develop::filters::ResolvedFilters>) -> Self {
        Self { filters, ..self }
    }
    /// Sets the HDR-to-SDR rendition mode used if the worker renders the photo.
    pub fn with_sdr_rendition(self, sdr_rendition: crate::model::hdr::SdrRenditionMode) -> Self {
        Self {
            sdr_rendition,
            ..self
        }
    }
    /// The scope of what mask `index` of the edit selects, or with `None` of the
    /// whole photo.
    pub fn of_mask(self, index: Option<usize>) -> Self {
        Self {
            mask: index,
            ..self
        }
    }
    pub fn same_photo(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.image, &other.image)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn mask(&self) -> Option<usize> {
        self.mask
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn frame(&self) -> Option<&ScopeFrame> {
        self.frame.as_ref()
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn recipe(&self) -> &Recipe {
        &self.recipe
    }
}
impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        let same_frame = match (&self.frame, &other.frame) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        self.same_photo(other)
            && same_frame
            && self.recipe == other.recipe
            && self.ai == other.ai
            && self.mask == other.mask
            && self.filters.cache_key() == other.filters.cache_key()
            && self.sdr_rendition == other.sdr_rendition
    }
}

/// A measured scope, with the attempt it was asked for, which tells a new scope
/// from the one already drawn.
pub struct Measured {
    key: Key,
    scope: Vectorscope,
    /// The frame measured: the preview's, or the one rendered for it. The
    /// sample points read their colors from it, so a point and the trace
    /// always describe the same pixels.
    pixels: ScopeFrame,
    attempt: u64,
}

impl Measured {
    /// The scope shown: the whole photo's, or what [`Self::mask`] selects.
    pub fn scope(&self) -> &Vectorscope {
        &self.scope
    }
    /// The frame it was measured on: encoded sRGB, 0–1.
    pub fn pixels(&self) -> &crate::rendered::Rendered {
        &self.pixels
    }
    /// What it was measured for.
    #[cfg(any(test, feature = "test-support"))]
    pub fn key(&self) -> &Key {
        &self.key
    }
    /// The mask whose selection [`Self::scope`] is, by its index in the edit's
    /// masks.
    pub fn mask(&self) -> Option<usize> {
        self.key.mask
    }
    /// Which request it answers; a new measurement has a new attempt.
    pub fn attempt(&self) -> u64 {
        self.attempt
    }
    /// The share of [`Self::scope`]'s weight that clips in each hue sector
    /// ([`Vectorscope::clipped`]): of the photo's pixels, or of what the mask
    /// selects.
    pub fn clipped(&self) -> [f32; crate::rendered::CLIP_SECTORS] {
        let weight = self.scope.weight().max(1.);
        self.scope.clipped().map(|n| n / weight)
    }
}

struct Job {
    key: Key,
    attempt: u64,
    image: Arc<CameraImage>,
    cancel: Arc<AtomicBool>,
}

/// What the worker is asked to do: measure, or let go of the photo it keeps.
enum Message {
    Measure(Box<Job>),
    Release,
}

/// What the worker hands back for an attempt: the measurement, or why it failed.
type Outcome = (u64, Result<Measured, String>);

/// What the worker keeps between edits of one photo: the photo and its AI Denoise
/// source reduced to twice [`EDGE`], and the renderer whose stage cache holds
/// their stages.
struct Kept {
    photo: Weak<CameraImage>,
    ai: Option<crate::develop::AiSource>,
    /// The Infrared Dust Removal `reduced` was healed by
    /// ([`crate::develop::retouch::infrared::applies`]).
    dust: Option<u32>,
    /// The AI Film Dust Removal `reduced` was healed by
    /// ([`crate::develop::retouch::film_dust::applies`]).
    film_dust: Option<crate::develop::retouch::film_dust::ApplyKey>,
    reduced: CameraImage,
    renderer: crate::develop::PreviewRenderer,
}

/// Renders a job's scope with what the worker keeps, and the frame it measured;
/// [`render`], or a stand-in in tests.
type Render = fn(&Job, &mut Option<Kept>) -> anyhow::Result<(Vectorscope, ScopeFrame)>;

/// One photo's scopes, measured on a worker, and the trace light last drawn
/// from one.
pub struct Vectorscopes {
    worker: Latest<Message>,
    done: Arc<Mutex<Option<Outcome>>>,
    requested: Option<Box<Key>>,
    attempt: u64,
    /// The latest attempt taken from the worker, measured or failed: an earlier
    /// one arriving after it is dropped.
    taken: u64,
    /// Cancels the work for the requested photo: every request of one photo
    /// shares it, so an earlier edit's finishes, and another photo cancels it.
    cancel: Option<Arc<AtomicBool>>,
    measured: Option<Box<Measured>>,
    /// The worker may keep a photo: a measurement was asked for since it last let go.
    holding: bool,
    /// What was made of the scope drawn last, with its attempt.
    trace: Option<(u64, Arc<[f32]>)>,
}

impl Vectorscopes {
    pub fn new(wake: crate::app::shell::host::Wake) -> Self {
        Self::with_render(wake, render)
    }
    fn with_render(wake: crate::app::shell::host::Wake, render: Render) -> Self {
        let done: Arc<Mutex<Option<Outcome>>> = Arc::default();
        let out = done.clone();
        let mut kept: Option<Kept> = None;
        let worker = Latest::new(move |message: Message| {
            let job = match message {
                Message::Measure(job) => *job,
                Message::Release => {
                    kept = None;
                    return;
                }
            };
            // A panic is this edit's failure, and what the worker kept may be
            // half-made: it is dropped, and the next edit starts afresh.
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| render(&job, &mut kept)))
                    .unwrap_or_else(|_| {
                        kept = None;
                        Err(anyhow::anyhow!("the renderer stopped unexpectedly"))
                    })
                    .map(|(scope, pixels)| Measured {
                        key: job.key.clone(),
                        scope,
                        pixels,
                        attempt: job.attempt,
                    })
                    .map_err(|e| format!("{e:#}"));
            publish(&out, &job, result);
            wake();
        });
        Self {
            worker,
            done,
            requested: None,
            attempt: 0,
            taken: 0,
            cancel: None,
            measured: None,
            holding: false,
            trace: None,
        }
    }
    /// Stops the worker; a render under way is cancelled and dropped, and what the
    /// worker kept goes with its thread.
    pub fn stop(&mut self) -> crate::app::task::lifecycle::Stopping {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        self.worker.stop()
    }
    pub fn requested(&self) -> Option<&Key> {
        self.requested.as_deref()
    }
    /// Asks for the scope of `key`, unless it was asked for already. Work for
    /// another photo is cancelled; an earlier edit's of the same photo finishes
    /// and shows on the way, as the preview's renders do, or a slider dragged
    /// faster than the worker measures would show nothing until it stops.
    fn request(&mut self, key: Key, image: Arc<CameraImage>) {
        if self.requested.as_deref() == Some(&key) {
            return;
        }
        let same_photo = self
            .requested
            .as_deref()
            .is_some_and(|r| r.same_photo(&key));
        if !same_photo && let Some(old) = self.cancel.take() {
            old.store(true, Ordering::Relaxed);
        }
        let cancel = self
            .cancel
            .get_or_insert_with(|| Arc::new(AtomicBool::new(false)))
            .clone();
        self.requested = Some(Box::new(key.clone()));
        self.attempt += 1;
        self.holding = true;
        self.worker.submit(Message::Measure(Box::new(Job {
            key,
            attempt: self.attempt,
            image,
            cancel,
        })));
    }
    /// Takes the worker's result, unless one taken already is later: the latest
    /// request's, or an earlier edit's on the way to it ([`Self::request`]).
    /// [`Self::shown`] drops one of another photo. The latest request's failure
    /// keeps nothing: the card shows an empty scope until the next edit. An
    /// earlier one's leaves the scope shown, as the latest is still to come.
    fn collect(&mut self) {
        let Some((attempt, result)) = self
            .done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        else {
            return;
        };
        if attempt <= self.taken || self.requested.is_none() {
            return;
        }
        self.taken = attempt;
        match result {
            Ok(measured) => self.measured = Some(Box::new(measured)),
            Err(e) if attempt == self.attempt => {
                log::warn!("The vectorscope failed: {e}");
                self.measured = None;
            }
            Err(_) => {}
        }
    }
    /// Asks for `key`'s scope and returns what shows meanwhile: `key`'s own, or
    /// an earlier edit's of the same photo while it renders; `None` before any of
    /// this photo, and after a failure. Without a photo (`None`: Reference View
    /// left, or the photo still opening), immediately releases what was asked
    /// for via [`Self::set_shown`], so the same photo asked for again is
    /// measured again.
    pub fn shown(&mut self, due: Option<(Key, Arc<CameraImage>)>) -> Option<&Measured> {
        self.collect();
        let Some((key, image)) = due else {
            self.set_shown(false);
            return None;
        };
        // Another photo's is never shown, so it isn't kept either.
        if self
            .measured
            .as_deref()
            .is_some_and(|m| !m.key.same_photo(&key))
        {
            self.measured = None;
        }
        self.request(key, image);
        self.measured.as_deref()
    }
    /// [`Self::shown`]'s scope with what `make` makes of it, made again only for
    /// another measurement. Both come from the one result taken, so a frame draws
    /// the trace with the measurement it is of. A frame asks once for each scope:
    /// a second ask could take a later result than the trace's.
    pub fn trace(
        &mut self,
        due: Option<(Key, Arc<CameraImage>)>,
        make: impl FnOnce(&Vectorscope) -> Arc<[f32]>,
    ) -> Option<(&Measured, &Arc<[f32]>)> {
        if self.shown(due).is_none() {
            self.trace = None;
            return None;
        }
        let measured = self.measured.as_deref()?;
        let attempt = measured.attempt;
        if !(self.trace.as_ref()).is_some_and(|(a, _)| *a == attempt) {
            self.trace = Some((attempt, make(measured.scope())));
        }
        Some((measured, &self.trace.as_ref()?.1))
    }
    /// The scope the last [`Self::shown`] returned, without taking a later
    /// result or asking again.
    #[cfg(any(test, feature = "test-support"))]
    pub fn current(&self) -> Option<&Measured> {
        self.measured.as_deref()
    }
    /// Sets whether this scope view is currently shown. When hidden (`false`),
    /// cancels any render under way, asks the worker to let go of the photo it
    /// keeps, and drops what was asked for, measured, or waiting in `done`, so
    /// no photo or AI Denoise source outlives its use here. Attempts keep
    /// counting, so a late result is never taken for a later request's.
    pub fn set_shown(&mut self, shown: bool) {
        if shown {
            return;
        }
        if let Some(cancel) = self.cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if std::mem::take(&mut self.holding) {
            self.worker.submit(Message::Release);
        }
        self.requested = None;
        self.measured = None;
        self.trace = None;
        self.done
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }
}

/// Hands `job`'s result over, unless it was cancelled. [`Vectorscopes::set_shown`]
/// cancels before it empties `done` under the same lock, so a result finished
/// after hiding never stays there holding the photo.
fn publish(done: &Mutex<Option<Outcome>>, job: &Job, result: Result<Measured, String>) {
    let mut done = done
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !job.cancel.load(Ordering::Relaxed) {
        *done = Some((job.attempt, result));
    }
}

/// The scope `job` asks for, with the frame it is of: the preview's frame it
/// names, or its photo and edit rendered from the reduced photo `kept` holds. The worker renders
/// only for a key without a frame (the reference photo), or when a range mask
/// must select from an HDR edit's rendition without its SDR sliders, which no
/// frame shows unless the mask's overlay does.
fn render(job: &Job, kept: &mut Option<Kept>) -> anyhow::Result<(Vectorscope, ScopeFrame)> {
    let cancel = rawmakase_cancel::Cancel::new(&job.cancel);
    anyhow::ensure!(!cancel.is_cancelled(), "Render superseded");
    let recipe = &job.key.recipe;
    // Range components select from the rendition without the SDR rendition's
    // sliders, as the mask overlay reads them (`Editor::schedule_render`): an HDR
    // edit with those sliders set is rendered again without them to weigh.
    let ranges = job
        .key
        .mask
        .and_then(|i| recipe.masks.get(i))
        .is_some_and(|m| {
            m.components.iter().any(|c| {
                matches!(
                    c.shape,
                    MaskShape::ColorRange { .. } | MaskShape::LuminanceRange { .. }
                )
            })
        });
    // With HDR off and no extension filters, the frame already is what the range mask selects from.
    let unfinished_weighs = ranges
        && ((recipe.hdr.is_active()
            && (recipe.hdr.sdr != Default::default()
                || job.key.sdr_rendition == crate::model::hdr::SdrRenditionMode::CameraRaw))
            || recipe.has_filters());
    let pixels: ScopeFrame = match job.key.frame.clone().filter(|_| !unfinished_weighs) {
        Some(frame) => frame,
        None => {
            let kept = keep(job, kept, cancel)?;
            let mut reduced_recipe = recipe.clone();
            reduced_recipe.film_dust.enabled = false;
            kept.renderer.set_filters(job.key.filters.clone());
            kept.renderer.set_sdr_rendition(job.key.sdr_rendition);
            let out = kept
                .renderer
                .render(&kept.reduced, &reduced_recipe, EDGE, None, cancel)?;
            let _ = kept.renderer.take_filter_notices();
            Arc::new(out)
        }
    };
    let out = &*pixels;
    let Some(index) = job.key.mask else {
        return Ok((out.vectorscope(), pixels));
    };
    let unfinished = unfinished_weighs
        .then(|| {
            let mut plain = recipe.clone();
            plain.hdr.sdr = Default::default();
            plain.filters.clear();
            for m in &mut plain.masks {
                m.filters.clear();
            }
            plain.film_dust.enabled = false;
            let kept = keep(job, kept, cancel)?;
            kept.renderer
                .set_filters(Arc::new(crate::develop::filters::ResolvedFilters::none()));
            kept.renderer
                .set_sdr_rendition(crate::model::hdr::SdrRenditionMode::HdrOff);
            let out = kept
                .renderer
                .render(&kept.reduced, &plain, EDGE, None, cancel);
            let _ = kept.renderer.take_filter_notices();
            out
        })
        .transpose()?;
    anyhow::ensure!(!cancel.is_cancelled(), "Render superseded");
    let (base, _) = crate::develop::effective_base(
        &job.image,
        recipe,
        job.key.ai.as_ref().filter(|a| a.fits(&job.image)),
    );
    let weights = crate::develop::masks::overlay_weights(
        base,
        recipe,
        index,
        unfinished.as_ref().unwrap_or(out),
        None,
    );
    // A mask with nothing in it yet selects nothing.
    let scope = match weights {
        Some(w) => Vectorscope::weighted(&out.pixels, w.iter().copied()),
        None => Vectorscope::of(&[]),
    };
    Ok((scope, pixels))
}

/// What the worker keeps to render `job`'s photo: made again for another photo,
/// AI Denoise source or Infrared Dust Removal, the old one let go of first. A
/// scan's copy is reduced from the image its Infrared Dust Removal healed, which
/// the copy has no plane to heal from.
fn keep<'k>(
    job: &Job,
    kept: &'k mut Option<Kept>,
    cancel: rawmakase_cancel::Cancel<'_>,
) -> anyhow::Result<&'k mut Kept> {
    let ai = job.key.ai.as_ref().filter(|a| a.fits(&job.image));
    let (base, denoise_ai) = crate::develop::effective_base(&job.image, &job.key.recipe, ai);
    let base_arc: &Arc<CameraImage> = match ai {
        Some(source) if std::ptr::eq(base, source.image().as_ref()) => source.image(),
        _ => &job.image,
    };
    let dust = crate::develop::retouch::infrared::applies(base, &job.key.recipe.infrared_dust);
    let film_dust = crate::develop::retouch::film_dust::applies(base, &job.key.recipe.film_dust);
    let current = kept.as_ref().is_some_and(|k| {
        k.photo.strong_count() > 0
            && std::ptr::eq(k.photo.as_ptr(), Arc::as_ptr(base_arc))
            && k.ai.as_ref() == denoise_ai
            && k.dust == dust
            && k.film_dust == film_dust
    });
    if !current {
        // The old photo goes before the next is reduced.
        *kept = None;
        let reduce = EDGE * 2;
        let mut renderer = crate::develop::PreviewRenderer::default();
        // Healed of film dust at full size, as the photo is, before it is reduced.
        let healed_ai = match denoise_ai {
            Some(a) => Some(a.healed(base, &job.key.recipe, cancel)?),
            None => None,
        };
        renderer.set_ai(healed_ai.map(|a| a.reduced(reduce)));
        *kept = Some(Kept {
            photo: Arc::downgrade(base_arc),
            ai: denoise_ai.cloned(),
            dust,
            film_dust,
            reduced: crate::develop::quality::healed_preview(
                base,
                &job.key.recipe,
                reduce,
                cancel,
            )?,
            renderer,
        });
    }
    Ok(kept.as_mut().expect("kept above"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blue_image() -> Arc<CameraImage> {
        let (width, height) = (32u32, 24u32);
        let metadata = crate::camera_data::Metadata {
            width,
            height,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        };
        Arc::new(CameraImage {
            recovered: Default::default(),
            width,
            height,
            pixels: (0..width * height)
                .map(|i| {
                    let v = 0.05 + 0.3 * (i % width) as f32 / width as f32;
                    [v, v, 2. * v]
                })
                .collect(),
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        })
    }

    /// Waits at most ten seconds for the worker's result.
    fn finished(v: &Vectorscopes) {
        let start = std::time::Instant::now();
        while v.done.lock().unwrap().is_none() {
            assert!(start.elapsed().as_secs() < 10, "no vectorscope");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn measured(key: &Key, attempt: u64) -> Measured {
        Measured {
            key: key.clone(),
            scope: Vectorscope::of(&[[1., 0., 0.]; 1]),
            pixels: one_pixel(),
            attempt,
        }
    }

    fn one_pixel() -> ScopeFrame {
        Arc::new(crate::rendered::Rendered {
            width: 1,
            height: 1,
            pixels: vec![[1., 0., 0.]],
        })
    }

    /// The worker renders the edit shown: a photo turned to black and white has
    /// all its pixels at the centre, a colored one does not.
    #[test]
    fn the_scope_measures_the_edit_shown() {
        let image = blue_image();
        let mut v: Vectorscopes = Vectorscopes::new(crate::app::shell::host::noop_wake());
        let key = |r: &Recipe| Some((Key::new(&image, r, None), image.clone()));
        let spread = |scope: &Vectorscope| {
            let n = crate::rendered::VECTORSCOPE_CELLS;
            let c = n as f32 / 2.;
            let sum: f32 = scope.cells().iter().sum();
            scope
                .cells()
                .iter()
                .enumerate()
                .map(|(i, d)| {
                    let (x, y) = ((i % n) as f32 + 0.5 - c, (i / n) as f32 + 0.5 - c);
                    d * (x * x + y * y).sqrt()
                })
                .sum::<f32>()
                / sum
        };
        let color = Recipe::default();
        assert!(v.shown(key(&color)).is_none());
        finished(&v);
        let colored = v.shown(key(&color)).map(|m| spread(m.scope())).unwrap();
        assert!(
            colored > 4.,
            "the blue photo is away from the centre: {colored}"
        );
        let mut bw = Recipe::default();
        bw.effects.monochrome = true;
        v.shown(key(&bw));
        finished(&v);
        let gray = v.shown(key(&bw)).map(|m| spread(m.scope())).unwrap();
        assert!(gray < 1.5, "black and white sits at the centre: {gray}");
        let _ = v.stop();
    }

    /// A photo red on its left half and blue on its right.
    fn red_and_blue() -> Arc<CameraImage> {
        let image = blue_image();
        let width = image.width;
        Arc::new(CameraImage {
            pixels: (0..image.width * image.height)
                .map(|i| {
                    if i % width < width / 2 {
                        [0.5, 0.05, 0.05]
                    } else {
                        [0.05, 0.05, 0.5]
                    }
                })
                .collect(),
            ..(*image).clone()
        })
    }

    /// A recipe with one mask: a linear gradient fully on over the photo's left
    /// half, off over its right.
    fn left_half_masked() -> Recipe {
        use crate::model::masks::{MaskComponent, MaskGroup};
        Recipe {
            masks: vec![MaskGroup {
                components: vec![MaskComponent::new(MaskShape::Linear {
                    from: [0.45, 0.5],
                    to: [0.55, 0.5],
                })],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    /// A scope's mean chroma, `[Cb, Cr]`, from its cells.
    fn mean_chroma(scope: &Vectorscope) -> [f32; 2] {
        let n = crate::rendered::VECTORSCOPE_CELLS;
        let sum: f32 = scope.cells().iter().sum();
        let mut mean = [0.; 2];
        for (i, d) in scope.cells().iter().enumerate() {
            let (col, row) = ((i % n) as f32 + 0.5, (i / n) as f32 + 0.5);
            mean[0] += d * (col / n as f32 - 0.5);
            mean[1] += d * (0.5 - row / n as f32);
        }
        mean.map(|m| m / sum.max(1e-6))
    }

    /// With a mask, the scope is of what it selects, each pixel by its weight:
    /// the red half the mask covers, without the blue half it leaves out. A mask
    /// with nothing in it selects nothing.
    #[test]
    fn a_masks_scope_is_of_what_it_selects() {
        let image = red_and_blue();
        let recipe = left_half_masked();
        let job = |recipe: &Recipe, mask| Job {
            key: Key::new(&image, recipe, None).of_mask(mask),
            attempt: 1,
            image: image.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let mut kept = None;
        let whole = render(&job(&recipe, None), &mut kept).unwrap().0;
        let masked = render(&job(&recipe, Some(0)), &mut kept).unwrap().0;
        let share = masked.weight() / whole.weight();
        assert!((share - 0.5).abs() < 0.08, "about half selected: {share}");
        let (all, red) = (mean_chroma(&whole), mean_chroma(&masked));
        assert!(
            red[1] > 0.3 && red[0] + 0.05 < all[0],
            "the selection is the red half alone: {red:?}, the photo {all:?}"
        );
        // The clipped colors are the selection's alone.
        assert!(masked.clipped().iter().sum::<f32>() <= masked.weight());

        let mut empty = recipe;
        empty.masks[0].components.clear();
        let nothing = render(&job(&empty, Some(0)), &mut kept).unwrap().0;
        assert_eq!(nothing.weight(), 0.);
    }

    /// The edit's scope is of the preview's frame as it is, weighed by a mask of
    /// the frame's own edit, and measuring it renders nothing: the worker keeps
    /// no renderer or reduced photo for it.
    #[test]
    fn a_frames_scope_is_measured_without_rendering() {
        let image = red_and_blue();
        let recipe = left_half_masked();
        let out = crate::develop::render(
            &image,
            &recipe.checked().unwrap(),
            EDGE,
            rawmakase_cancel::Cancel::NEVER,
        )
        .unwrap();
        let frame = Frame::new(
            &image,
            recipe.clone(),
            Arc::new(out.clone()),
            crate::model::hdr::SdrRenditionMode::HdrOff,
            None,
        );
        let job = |mask| Job {
            key: Key::of_frame(&frame).of_mask(mask),
            attempt: 1,
            image: image.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let mut kept = None;
        let (whole, measured) = render(&job(None), &mut kept).unwrap();
        assert!(whole == out.vectorscope());
        assert!(Arc::ptr_eq(&measured, &frame.pixels), "the frame itself");
        let masked = render(&job(Some(0)), &mut kept).unwrap().0;
        let weights =
            crate::develop::masks::overlay_weights(&image, &recipe, 0, &out, None).unwrap();
        assert!(masked == Vectorscope::weighted(&out.pixels, weights.iter().copied()));
        assert!(kept.is_none(), "nothing rendered");
        // Another frame is another key, though of the same edit.
        let again = Frame::new(
            &image,
            recipe,
            Arc::new(out),
            crate::model::hdr::SdrRenditionMode::HdrOff,
            None,
        );
        assert!(Key::of_frame(&frame) != Key::of_frame(&again));
        assert!(Key::of_frame(&frame) == Key::of_frame(&frame.clone()));
    }

    /// A range mask of an edit with HDR off is weighed from the frame too,
    /// though SDR rendition sliders are left set from when it was on: with HDR
    /// off they render nothing, so nothing renders again without them.
    #[test]
    fn a_range_mask_without_hdr_is_weighed_from_the_frame() {
        use crate::model::masks::{MaskComponent, MaskGroup};
        let image = red_and_blue();
        let mut recipe = Recipe {
            masks: vec![MaskGroup {
                components: vec![MaskComponent::new(MaskShape::LuminanceRange {
                    low: 0.,
                    high: 0.5,
                    falloff: [0.1, 0.1],
                })],
                ..Default::default()
            }],
            ..Default::default()
        };
        recipe.hdr.sdr.brightness = 0.5;
        assert!(!recipe.hdr.is_active());
        let out = crate::develop::render(
            &image,
            &recipe.checked().unwrap(),
            EDGE,
            rawmakase_cancel::Cancel::NEVER,
        )
        .unwrap();
        let frame = Frame::new(
            &image,
            recipe,
            Arc::new(out),
            crate::model::hdr::SdrRenditionMode::HdrOff,
            None,
        );
        let job = Job {
            key: Key::of_frame(&frame).of_mask(Some(0)),
            attempt: 1,
            image,
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let mut kept = None;
        let (_, measured) = render(&job, &mut kept).unwrap();
        assert!(Arc::ptr_eq(&measured, &frame.pixels), "the frame itself");
        assert!(kept.is_none(), "nothing rendered");
    }

    /// A frame-backed HDR edit under `SdrRenditionMode::CameraRaw` with a range
    /// mask discards the preview frame to re-render via `keep`; it must preserve
    /// `AiSource::Upscale` (re-rendering from the 2× base rather than falling
    /// back to 1×) and invalidate `Kept` if AI Upscale is later turned off.
    #[test]
    fn camera_raw_sdr_range_mask_on_frame_preserves_ai_upscale() {
        use crate::model::masks::{MaskComponent, MaskGroup};
        let plain = blue_image();
        let (w2, h2) = (plain.width * 2, plain.height * 2);
        let mut up = CameraImage {
            width: w2,
            height: h2,
            pixels: (0..w2 * h2)
                .map(|i| {
                    let v = 0.05 + 0.3 * (i % w2) as f32 / w2 as f32;
                    [2. * v, v, v]
                })
                .collect(),
            metadata: plain.metadata.scaled_2x(),
            recovered: Default::default(),
            ..(*plain).clone()
        };
        up.pixels.share();
        let _ = up.recovered.set(Arc::new(up.clone()));
        let up = Arc::new(up);
        let ai = crate::develop::AiSource::upscale(up.clone());
        let mut recipe = Recipe {
            masks: vec![MaskGroup {
                components: vec![MaskComponent::new(MaskShape::LuminanceRange {
                    low: 0.,
                    high: 1.,
                    falloff: [0.1, 0.1],
                })],
                ..Default::default()
            }],
            ..Default::default()
        };
        recipe.hdr.enabled = true;
        recipe.switch_ai_upscale(true);
        let dummy_frame: ScopeFrame = Arc::new(crate::rendered::Rendered {
            width: 1,
            height: 1,
            pixels: vec![[0.5; 3]],
        });
        let frame = Frame::new(
            &plain,
            recipe.clone(),
            dummy_frame.clone(),
            crate::model::hdr::SdrRenditionMode::CameraRaw,
            Some(ai.clone()),
        );
        let job = Job {
            key: Key::of_frame(&frame).of_mask(Some(0)),
            attempt: 1,
            image: plain.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let mut kept = None;
        let (_, measured) = render(&job, &mut kept).unwrap();
        assert!(
            !Arc::ptr_eq(&measured, &dummy_frame),
            "CameraRaw HDR range mask must re-render from the base"
        );
        let center = measured.pixels[measured.pixels.len() / 2];
        assert!(
            center[0] > center[2] + 0.05,
            "re-render must use reddish 2× upscaled base, not bluish 1× plain: {center:?}"
        );
        assert!(
            std::ptr::eq(kept.as_ref().unwrap().photo.as_ptr(), Arc::as_ptr(&up)),
            "Kept must key on the resolved 2× base"
        );
        // Turning AI Upscale off while the same `AiSource::Upscale` is still attached
        // must miss `Kept` and re-render from the bluish 1× plain image.
        let mut off_recipe = recipe;
        off_recipe.switch_ai_upscale(false);
        let off_frame = Frame::new(
            &plain,
            off_recipe,
            dummy_frame,
            crate::model::hdr::SdrRenditionMode::CameraRaw,
            Some(ai),
        );
        let off_job = Job {
            key: Key::of_frame(&off_frame).of_mask(Some(0)),
            attempt: 2,
            image: plain.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let (_, off_measured) = render(&off_job, &mut kept).unwrap();
        let off_center = off_measured.pixels[off_measured.pixels.len() / 2];
        assert!(
            off_center[2] > off_center[0] + 0.05,
            "disabling AI Upscale must miss Kept and render bluish 1× plain: {off_center:?}"
        );
        assert!(
            std::ptr::eq(kept.as_ref().unwrap().photo.as_ptr(), Arc::as_ptr(&plain)),
            "Kept must switch back to the 1× base"
        );
    }

    /// The edit's scope is due once a render of the open photo brings a frame,
    /// and is of that frame; another photo's frame is not due for it.
    /// A request is measured once per key. While a slider drags, an earlier edit's
    /// scope of the same photo is not cancelled: it finishes and shows on the way,
    /// so the trace moves before the slider stops. One older than the scope shown
    /// is dropped, another photo cancels the work for this one, and another
    /// photo's scope never shows.
    #[test]
    fn an_earlier_edits_scope_shows_on_the_way_and_no_other_photos() {
        let image = blue_image();
        let mut v: Vectorscopes = Vectorscopes::new(crate::app::shell::host::noop_wake());
        let _ = v.worker.stop();
        let edit = |exposure| {
            let r = Recipe {
                exposure,
                ..Default::default()
            };
            Key::new(&image, &r, None)
        };
        let (a, b, c) = (edit(0.), edit(0.5), edit(1.));
        v.shown(Some((a.clone(), image.clone())));
        let first = v.cancel.clone().unwrap();
        // Asked again for the same key: no new attempt.
        v.shown(Some((a.clone(), image.clone())));
        assert_eq!(v.attempt, 1);
        v.shown(Some((b.clone(), image.clone())));
        v.shown(Some((c.clone(), image.clone())));
        assert!(!first.load(Ordering::Relaxed), "A still finishes");
        // A's result shows while C, the latest, is measured.
        *v.done.lock().unwrap() = Some((1, Ok(measured(&a, 1))));
        assert_eq!(
            v.shown(Some((c.clone(), image.clone()))).unwrap().attempt,
            1
        );
        *v.done.lock().unwrap() = Some((3, Ok(measured(&c, 3))));
        assert_eq!(
            v.shown(Some((c.clone(), image.clone()))).unwrap().attempt,
            3
        );
        // B's, older than C's shown, arriving late: dropped.
        *v.done.lock().unwrap() = Some((2, Ok(measured(&b, 2))));
        assert_eq!(v.shown(Some((c, image.clone()))).unwrap().attempt, 3);
        // An earlier edit's failure leaves the scope shown; the latest's doesn't.
        v.shown(Some((a.clone(), image.clone())));
        v.shown(Some((b.clone(), image.clone())));
        *v.done.lock().unwrap() = Some((4, Err("failed".into())));
        assert_eq!(
            v.shown(Some((b.clone(), image.clone()))).unwrap().attempt,
            3
        );
        *v.done.lock().unwrap() = Some((5, Err("failed".into())));
        assert!(v.shown(Some((b, image.clone()))).is_none());
        // A replaced photo is another photo: its request cancels this one's work,
        // and this one's scope, finished before the cancel, never shows for it.
        let replaced = blue_image();
        let other = Key::new(&replaced, &Recipe::default(), None);
        v.shown(Some((other.clone(), replaced.clone())));
        assert!(
            first.load(Ordering::Relaxed),
            "the other photo's work cancelled"
        );
        *v.done.lock().unwrap() = Some((5, Ok(measured(&a, 5))));
        assert!(v.shown(Some((other.clone(), replaced.clone()))).is_none());
        *v.done.lock().unwrap() = Some((6, Ok(measured(&a, 6))));
        assert!(v.shown(Some((other, replaced))).is_none());
        // No photo: nothing shows.
        assert!(v.shown(None).is_none());
    }

    /// The worker finishes an earlier edit's scope though later edits are asked
    /// for while it runs, as during a slider drag, and shows it: with a render
    /// that takes longer than the edits come, a scope still arrives before they
    /// stop.
    #[test]
    fn a_drag_faster_than_the_worker_still_moves_the_scope() {
        fn slow(job: &Job, _: &mut Option<Kept>) -> anyhow::Result<(Vectorscope, ScopeFrame)> {
            std::thread::sleep(std::time::Duration::from_millis(40));
            anyhow::ensure!(!job.cancel.load(Ordering::Relaxed), "Render superseded");
            Ok((Vectorscope::of(&[[1., 0., 0.]]), one_pixel()))
        }
        let image = blue_image();
        let mut v: Vectorscopes =
            Vectorscopes::with_render(crate::app::shell::host::noop_wake(), slow);
        let start = std::time::Instant::now();
        let mut edit = 0;
        // A new edit every 5 ms, eight times faster than the worker measures.
        while v.measured.is_none() {
            assert!(start.elapsed().as_secs() < 5, "no scope during the drag");
            edit += 1;
            let r = Recipe {
                exposure: edit as f32 * 1e-3,
                ..Default::default()
            };
            v.shown(Some((Key::new(&image, &r, None), image.clone())));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(v.measured.as_ref().unwrap().attempt < v.attempt, "mid-drag");
        let _ = v.stop();
    }

    /// A frame without the card cancels the render, has the worker let go of the
    /// photo once, and drops the key, result and a late completion; the next ask
    /// renders again.
    #[test]
    fn a_frame_without_the_card_lets_go_of_the_photo() {
        let image = blue_image();
        let mut v: Vectorscopes = Vectorscopes::new(crate::app::shell::host::noop_wake());
        let _ = v.worker.stop();
        let key = Key::new(&image, &Recipe::default(), None);
        v.shown(Some((key.clone(), image.clone())));
        *v.done.lock().unwrap() = Some((1, Ok(measured(&key, 1))));
        assert!(v.shown(Some((key.clone(), image.clone()))).is_some());
        v.set_shown(true);
        assert!(v.measured.is_some(), "kept while shown");
        let cancel = v.cancel.clone().unwrap();
        v.set_shown(false);
        assert!(cancel.load(Ordering::Relaxed), "the render is cancelled");
        assert!(v.requested.is_none() && v.measured.is_none());
        assert!(!v.holding, "the worker was asked to let go");
        // The release replaced the measurement still waiting for the stopped worker.
        assert!(matches!(
            v.worker.submit_to(0, Message::Release),
            Some(Message::Release)
        ));
        // A late completion is dropped when hidden, not kept.
        *v.done.lock().unwrap() = Some((1, Ok(measured(&key, 1))));
        v.set_shown(false);
        assert!(v.done.lock().unwrap().is_none());
        // A render that finishes after hiding cancelled it publishes nothing.
        let job = Job {
            key: key.clone(),
            attempt: 1,
            image: image.clone(),
            cancel,
        };
        publish(&v.done, &job, Ok(measured(&key, 1)));
        assert!(v.done.lock().unwrap().is_none());
        // Shown again: asked for anew.
        assert!(v.shown(Some((key, image))).is_none());
        assert!(v.requested.is_some() && v.holding);
    }

    /// Asking without a photo (Reference View left, or the photo still
    /// opening) lets go immediately, so the same photo asked for again, as on
    /// going back into Reference View, is measured again rather than left blank.
    #[test]
    fn a_frame_without_a_photo_lets_go_and_the_same_photo_measures_again() {
        let image = blue_image();
        let mut v: Vectorscopes = Vectorscopes::new(crate::app::shell::host::noop_wake());
        let _ = v.worker.stop();
        let key = Key::new(&image, &Recipe::default(), None);
        v.shown(Some((key.clone(), image.clone())));
        *v.done.lock().unwrap() = Some((1, Ok(measured(&key, 1))));
        assert!(v.shown(Some((key.clone(), image.clone()))).is_some());
        v.set_shown(true);
        let cancel = v.cancel.clone().unwrap();
        assert!(v.shown(None).is_none());
        assert!(cancel.load(Ordering::Relaxed), "the render is cancelled");
        assert!(v.requested.is_none() && !v.holding, "the photo let go");
        v.shown(Some((key.clone(), image.clone())));
        assert_eq!(v.attempt, 2, "asked for again");
        *v.done.lock().unwrap() = Some((2, Ok(measured(&key, 2))));
        assert!(v.shown(Some((key, image))).is_some(), "shown again");
    }

    /// The trace [`Vectorscopes::trace`] returns is of the measurement it
    /// returns beside it, though a later one arrives straight after.
    #[test]
    fn the_trace_comes_with_its_own_measurement() {
        let image = blue_image();
        let mut v: Vectorscopes = Vectorscopes::new(crate::app::shell::host::noop_wake());
        let _ = v.worker.stop();
        let key = Key::new(&image, &Recipe::default(), None);
        let due = || Some((key.clone(), image.clone()));
        v.shown(due());
        *v.done.lock().unwrap() = Some((1, Ok(measured(&key, 1))));
        let light = |m: &Vectorscope| Arc::<[f32]>::from(vec![m.weight()]);
        let (m, first) = v.trace(due(), light).unwrap();
        assert_eq!(m.attempt(), 1);
        let first = first.clone();
        // The worker finishes the next edit before the card draws.
        *v.done.lock().unwrap() = Some((2, Ok(measured(&key, 2))));
        assert_eq!(v.current().unwrap().attempt(), 1, "nothing taken meanwhile");
        let (m, next) = v.trace(due(), light).unwrap();
        assert_eq!(m.attempt(), 2);
        assert!(!Arc::ptr_eq(&first, next), "made again for the new one");
    }

    /// The worker keeps the reduced photo between edits of it, makes it again for
    /// another photo, and lets go of it when asked.
    #[test]
    fn the_worker_keeps_one_photo_between_edits() {
        let a = blue_image();
        let b = blue_image();
        let job = |image: &Arc<CameraImage>, r: &Recipe| Job {
            key: Key::new(image, r, None),
            attempt: 1,
            image: image.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let mut kept = None;
        render(&job(&a, &Recipe::default()), &mut kept).unwrap();
        let first: *const CameraImage = &kept.as_ref().unwrap().reduced;
        let brighter = Recipe {
            exposure: 1.,
            ..Default::default()
        };
        render(&job(&a, &brighter), &mut kept).unwrap();
        assert!(std::ptr::eq(first, &kept.as_ref().unwrap().reduced), "kept");
        render(&job(&b, &brighter), &mut kept).unwrap();
        assert!(Weak::ptr_eq(
            &kept.as_ref().unwrap().photo,
            &Arc::downgrade(&b)
        ));
        // A cancelled render stops with an error.
        let mut cancelled = job(&b, &Recipe::default());
        cancelled.cancel = Arc::new(AtomicBool::new(true));
        assert!(render(&cancelled, &mut kept).is_err());
    }

    /// A scan larger than the reduced copy: its copy is reduced from the image its
    /// Infrared Dust Removal healed, and made again when the removal changes.
    #[test]
    fn a_scans_copy_is_healed_as_its_edit_asks() {
        use crate::camera_data::{InfraredPlane, InfraredSlot};
        let (w, h) = (1200u32, 900u32);
        let speck = |x: u32, y: u32| (x as f32 - 600.).hypot(y as f32 - 450.) <= 5.;
        let samples = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if x < 12 || y < 12 || x >= w - 12 || y >= h - 12 {
                    2000
                } else if speck(x, y) {
                    40000
                } else {
                    60000
                }
            })
            .collect();
        let metadata = crate::camera_data::Metadata {
            width: w,
            height: h,
            source: crate::camera_data::Source::Rendered,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            has_infrared: true,
            ..Default::default()
        };
        let image = Arc::new(CameraImage {
            recovered: Default::default(),
            width: w,
            height: h,
            pixels: (0..w * h)
                .map(|i| [if speck(i % w, i / w) { 0.1 } else { 0.3 }; 3])
                .collect(),
            metadata: metadata.clone(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: InfraredSlot::new(Arc::new(InfraredPlane::new(w, h, samples).unwrap())),
        });
        let job = |r: &Recipe| Job {
            key: Key::new(&image, r, None),
            attempt: 1,
            image: image.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let with = |enabled, sensitivity| Recipe {
            infrared_dust: crate::model::infrared_dust::InfraredDust::new(enabled, sensitivity),
            ..Recipe::for_rendered(&metadata)
        };
        let centre = |kept: &Option<Kept>| {
            let k = kept.as_ref().unwrap();
            let (rw, rh) = (k.reduced.width as usize, k.reduced.height as usize);
            k.reduced.pixels[rh / 2 * rw + rw / 2][0]
        };
        let mut kept = None;
        render(&job(&with(false, 50.)), &mut kept).unwrap();
        let dusty = centre(&kept);
        render(&job(&with(true, 50.)), &mut kept).unwrap();
        let healed = centre(&kept);
        assert!(
            dusty < 0.25 && (healed - 0.3).abs() < 0.02,
            "{dusty} {healed}"
        );
        let higher = with(true, 80.);
        render(&job(&higher), &mut kept).unwrap();
        assert_eq!(
            kept.as_ref().unwrap().dust,
            Some(higher.infrared_dust.threshold().to_bits()),
            "made again for the new sensitivity"
        );
    }

    /// A render that fails or panics shows nothing of it, drops what the worker
    /// kept, and the worker takes the next edit.
    #[test]
    fn a_failed_or_panicking_render_shows_nothing() {
        fn panics(_: &Job, _: &mut Option<Kept>) -> anyhow::Result<(Vectorscope, ScopeFrame)> {
            panic!("boom")
        }
        let image = blue_image();
        let mut v: Vectorscopes =
            Vectorscopes::with_render(crate::app::shell::host::noop_wake(), panics);
        let key = Key::new(&image, &Recipe::default(), None);
        assert!(v.shown(Some((key.clone(), image.clone()))).is_none());
        finished(&v);
        assert!(v.shown(Some((key, image.clone()))).is_none());
        let next = Recipe {
            exposure: 0.5,
            ..Default::default()
        };
        v.shown(Some((Key::new(&image, &next, None), image)));
        finished(&v);
        assert!(v.done.lock().unwrap().is_some(), "the worker survived");
        let _ = v.stop();
    }
}
