//! Develop's vectorscope: the whole photo's colors by hue and saturation alone,
//! as a Rec. 709 video vectorscope plots them ([`crate::rendered::Vectorscope`]),
//! in the histogram's card, under it. It is off until the user shows it, and the
//! choice, with its skin wedge, zoom, size and whether it compares with a
//! reference, is kept in the session.
//!
//! It is measured on the frames the preview renders, so it moves with a slider
//! as the photo does: while the card shows, each render of the whole photo, its
//! reduced drafts during a drag included, also reads back a copy [`EDGE`] pixels
//! long ([`crate::app::worker::ScopeFrame`]), and at 100% the whole photo's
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
//! while the card shows: a frame without it cancels the work under way and has
//! the worker let go of the photo ([`Vectorscopes::sweep`]). An earlier edit's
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
//! clicked again ([`Editor::scope_pin`](crate::app::Editor::scope_pin)). The pin is not saved in the session.
use crate::app::worker::{Latest, ScopeFrame};
use crate::camera_data::CameraImage;
use crate::model::masks::MaskShape;
use crate::model::recipe::Recipe;
use crate::rendered::Vectorscope;
#[cfg(test)]
use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

/// The long edge of the photo the scope is measured on, as the HDR histogram's
/// ([`super::hdr_histogram::EDGE`]): enough pixels for a smooth trace over
/// [`crate::rendered::VECTORSCOPE_CELLS`] cells, few enough to measure in a few
/// milliseconds.
pub(in crate::app) const EDGE: u32 = crate::app::worker::renderer::SCOPE_EDGE;

/// The scope's side, in points, until the user drags it to another size.
pub(in crate::app) const DEFAULT_SIDE: u16 = 180;
/// The smallest side the scope can be dragged to: room for the zoom button in
/// its corner clear of the rim, and the trace still legible.
pub(in crate::app) const MIN_SIDE: u16 = 120;
/// The largest side a saved session's size is read back as; the panel's width
/// limits it further as it is drawn.
const MAX_SAVED_SIDE: u16 = 1000;

/// What the user chose to see: whether the scope shows, with the skin wedge,
/// at twice the scale, how large and whether it compares with a reference.
/// Saved in the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct VectorscopeView {
    pub(in crate::app) shown: bool,
    /// The wedge of skin tones around the skin tone line, off by default; the
    /// line itself always shows.
    pub(in crate::app) skin_wedge: bool,
    /// Twice the scale: Cb and Cr from -0.25 to 0.25 fill the scope, for the
    /// low saturations most photos have.
    pub(in crate::app) zoomed: bool,
    /// Show Both Photos: in Reference View, the reference's trace in orange
    /// beside the edit's, which turns azure to tell them apart. Elsewhere, or
    /// off, the trace is in the hues it plots.
    pub(in crate::app) reference_trace: bool,
    /// The side the user dragged the scope to, in points; drawn no wider than
    /// the panel.
    pub(in crate::app) side: u16,
    /// While the Mask tool has a mask selected, show only what it selects.
    pub(in crate::app) mask_only: bool,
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
impl VectorscopeView {
    pub(in crate::app) fn from_session(
        s: &crate::app::preferences::session::VectorscopeLayout,
    ) -> Self {
        Self {
            shown: s.shown,
            skin_wedge: s.skin_wedge,
            zoomed: s.zoomed,
            side: s
                .side
                .map_or(DEFAULT_SIDE, |side| side.clamp(MIN_SIDE, MAX_SAVED_SIDE)),
            // The outline, since removed, showed the reference's trace too.
            reference_trace: s.reference_color || s.reference_outline,
            mask_only: !s.whole_photo_with_mask,
        }
    }
    pub(in crate::app) fn to_session(self) -> crate::app::preferences::session::VectorscopeLayout {
        crate::app::preferences::session::VectorscopeLayout {
            shown: self.shown,
            skin_wedge: self.skin_wedge,
            zoomed: self.zoomed,
            reference_outline: false,
            reference_color: self.reference_trace,
            side: (self.side != DEFAULT_SIDE).then_some(self.side),
            whole_photo_with_mask: !self.mask_only,
        }
    }
}

/// The preview's latest frame of the whole photo for the scope, with the photo
/// and the edit it was rendered from: what the edit's scope is measured on.
#[derive(Clone)]
pub(in crate::app) struct Frame {
    image: Weak<CameraImage>,
    recipe: Recipe,
    pixels: ScopeFrame,
}
impl Frame {
    /// The frame `pixels` of `image`, rendered with `recipe`.
    pub(in crate::app) fn new(
        image: &Arc<CameraImage>,
        recipe: Recipe,
        pixels: ScopeFrame,
    ) -> Self {
        Self {
            image: Arc::downgrade(image),
            recipe,
            pixels,
        }
    }
}

/// What a scope was measured for: the decoded photo, by its allocation (held
/// weakly, as [`super::curve_histogram::Key`] holds it), the edit as rendered,
/// the preview's frame of it, or without one the AI Denoise source a render
/// blends in, and the mask whose selection it shows, if any, by its index in the
/// edit's masks.
#[derive(Clone)]
pub(in crate::app) struct Key {
    image: Weak<CameraImage>,
    recipe: Recipe,
    /// The frame measured, by its allocation; `None` renders `recipe`.
    frame: Option<ScopeFrame>,
    ai: Option<crate::develop::AiSource>,
    mask: Option<usize>,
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
    pub(in crate::app) fn new(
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
        }
    }
    /// The scope of the preview's `frame`.
    pub(in crate::app) fn of_frame(frame: &Frame) -> Self {
        Self {
            image: frame.image.clone(),
            recipe: frame.recipe.clone(),
            frame: Some(frame.pixels.clone()),
            ai: None,
            mask: None,
        }
    }
    /// The scope of what mask `index` of the edit selects, or with `None` of the
    /// whole photo.
    pub(in crate::app) fn of_mask(self, index: Option<usize>) -> Self {
        Self {
            mask: index,
            ..self
        }
    }
    fn same_photo(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.image, &other.image)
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
    }
}

/// A measured scope, with the attempt it was asked for, which tells a new scope
/// from the one already drawn.
pub(in crate::app) struct Measured {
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
    pub(in crate::app) fn scope(&self) -> &Vectorscope {
        &self.scope
    }
    /// The frame it was measured on: encoded sRGB, 0–1.
    pub(in crate::app) fn pixels(&self) -> &crate::rendered::Rendered {
        &self.pixels
    }
    /// What it was measured for.
    #[cfg(test)]
    pub(in crate::app) fn key(&self) -> &Key {
        &self.key
    }
    /// The mask whose selection [`Self::scope`] is, by its index in the edit's
    /// masks.
    pub(in crate::app) fn mask(&self) -> Option<usize> {
        self.key.mask
    }
    /// Which request it answers; a new measurement has a new attempt.
    pub(in crate::app) fn attempt(&self) -> u64 {
        self.attempt
    }
    /// The share of [`Self::scope`]'s weight that clips in each hue sector
    /// ([`Vectorscope::clipped`]): of the photo's pixels, or of what the mask
    /// selects.
    pub(in crate::app) fn clipped(&self) -> [f32; crate::rendered::CLIP_SECTORS] {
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
    reduced: CameraImage,
    renderer: crate::develop::PreviewRenderer,
}

/// Renders a job's scope with what the worker keeps, and the frame it measured;
/// [`render`], or a stand-in in tests.
type Render = fn(&Job, &mut Option<Kept>) -> anyhow::Result<(Vectorscope, ScopeFrame)>;

/// One photo's scopes, measured on a worker, and the trace light last drawn
/// from one.
pub(in crate::app) struct Vectorscopes {
    worker: Latest<Message>,
    done: Arc<Mutex<Option<Outcome>>>,
    requested: Option<Key>,
    attempt: u64,
    /// The latest attempt taken from the worker, measured or failed: an earlier
    /// one arriving after it is dropped.
    taken: u64,
    /// Cancels the work for the requested photo: every request of one photo
    /// shares it, so an earlier edit's finishes, and another photo cancels it.
    cancel: Option<Arc<AtomicBool>>,
    measured: Option<Measured>,
    /// The worker may keep a photo: a measurement was asked for since it last let go.
    holding: bool,
    /// Whether the frame being drawn asked for a scope ([`Self::sweep`]).
    asked: bool,
    /// What was made of the scope drawn last, with its attempt.
    trace: Option<(u64, Arc<[f32]>)>,
}

impl Vectorscopes {
    pub(in crate::app) fn new(wake: crate::app::shell::host::Wake) -> Self {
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
            asked: false,
            trace: None,
        }
    }
    /// Stops the worker; a render under way is cancelled and dropped, and what the
    /// worker kept goes with its thread.
    pub(in crate::app) fn stop(&mut self) -> crate::app::task::Stopping {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        self.worker.stop()
    }
    /// Asks for the scope of `key`, unless it was asked for already. Work for
    /// another photo is cancelled; an earlier edit's of the same photo finishes
    /// and shows on the way, as the preview's renders do, or a slider dragged
    /// faster than the worker measures would show nothing until it stops.
    fn request(&mut self, key: Key, image: Arc<CameraImage>) {
        if self.requested.as_ref() == Some(&key) {
            return;
        }
        let same_photo = self.requested.as_ref().is_some_and(|r| r.same_photo(&key));
        if !same_photo && let Some(old) = self.cancel.take() {
            old.store(true, Ordering::Relaxed);
        }
        let cancel = self
            .cancel
            .get_or_insert_with(|| Arc::new(AtomicBool::new(false)))
            .clone();
        self.requested = Some(key.clone());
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
            Ok(measured) => self.measured = Some(measured),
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
    /// left, or the photo still opening), nothing is asked and nothing shows, and
    /// the frame counts as asking for no scope ([`Self::sweep`]): what was asked
    /// for is let go, so the same photo asked for again is measured again.
    pub(in crate::app) fn shown(
        &mut self,
        due: Option<(Key, Arc<CameraImage>)>,
    ) -> Option<&Measured> {
        self.collect();
        let Some((key, image)) = due else {
            self.measured = None;
            return None;
        };
        self.asked = true;
        // Another photo's is never shown, so it isn't kept either.
        if self
            .measured
            .as_ref()
            .is_some_and(|m| !m.key.same_photo(&key))
        {
            self.measured = None;
        }
        self.request(key, image);
        self.measured.as_ref()
    }
    /// [`Self::shown`]'s scope with what `make` makes of it, made again only for
    /// another measurement. Both come from the one result taken, so a frame draws
    /// the trace with the measurement it is of. A frame asks once for each scope:
    /// a second ask could take a later result than the trace's.
    pub(in crate::app) fn trace(
        &mut self,
        due: Option<(Key, Arc<CameraImage>)>,
        make: impl FnOnce(&Vectorscope) -> Arc<[f32]>,
    ) -> Option<(&Measured, &Arc<[f32]>)> {
        if self.shown(due).is_none() {
            self.trace = None;
            return None;
        }
        let measured = self.measured.as_ref()?;
        let attempt = measured.attempt;
        if !(self.trace.as_ref()).is_some_and(|(a, _)| *a == attempt) {
            self.trace = Some((attempt, make(measured.scope())));
        }
        Some((measured, &self.trace.as_ref()?.1))
    }
    /// The scope the last [`Self::shown`] returned, without taking a later
    /// result or asking again.
    #[cfg(test)]
    pub(in crate::app) fn current(&self) -> Option<&Measured> {
        self.measured.as_ref()
    }
    /// After each frame: when it asked for no scope (the card hidden, Develop
    /// left), cancels the render under way, has the worker let go of the photo it
    /// keeps, and lets go of what was asked for and measured, and of a result that
    /// arrives late, so no photo or AI Denoise source outlives its use here.
    /// Attempts keep counting, so a late result is never taken for a later
    /// request's.
    pub(in crate::app) fn sweep(&mut self) {
        if std::mem::take(&mut self.asked) {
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

/// Hands `job`'s result over, unless it was cancelled. [`Vectorscopes::sweep`]
/// cancels before it empties `done` under the same lock, so a result finished
/// after a sweep never stays there holding the photo.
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
    // With HDR off the SDR rendition's sliders render nothing (`Recipe::resolved`),
    // so the frame already is what the mask selects from.
    let unfinished_weighs =
        ranges && recipe.hdr.is_active() && recipe.hdr.sdr != Default::default();
    let pixels: ScopeFrame = match job.key.frame.clone().filter(|_| !unfinished_weighs) {
        Some(frame) => frame,
        None => {
            let kept = keep(job, kept);
            Arc::new(
                kept.renderer
                    .render(&kept.reduced, recipe, EDGE, None, cancel)?,
            )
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
            let kept = keep(job, kept);
            kept.renderer
                .render(&kept.reduced, &plain, EDGE, None, cancel)
        })
        .transpose()?;
    anyhow::ensure!(!cancel.is_cancelled(), "Render superseded");
    let weights = crate::develop::masks::overlay_weights(
        &job.image,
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

/// What the worker keeps to render `job`'s photo: made again for another photo
/// or AI Denoise source, the old one let go of first.
fn keep<'k>(job: &Job, kept: &'k mut Option<Kept>) -> &'k mut Kept {
    let ai = job.key.ai.as_ref().filter(|a| a.fits(&job.image));
    let current = kept.as_ref().is_some_and(|k| {
        std::ptr::eq(k.photo.as_ptr(), Arc::as_ptr(&job.image)) && k.ai.as_ref() == ai
    });
    if !current {
        // The old photo goes before the next is reduced.
        *kept = None;
        let reduce = EDGE * 2;
        let mut renderer = crate::develop::PreviewRenderer::default();
        renderer.set_ai(ai.map(|a| a.reduced(reduce)));
        *kept = Some(Kept {
            photo: Arc::downgrade(&job.image),
            ai: ai.cloned(),
            reduced: crate::develop::preview(&job.image, reduce),
            renderer,
        });
    }
    kept.as_mut().expect("kept above")
}

impl crate::app::Editor {
    /// The vectorscope due for the edit shown: of the preview's latest frame of the
    /// whole photo, with the decoded photo, or `None` before the photo opens is
    /// rendered with the scope shown. While the Mask tool has a mask selected, and
    /// Selected Mask Only is on, it is of what that mask selects
    /// ([`Self::scope_mask`]), if the frame's edit has it.
    ///
    /// The mask's index is into the edit's masks. A frame rendered before a mask
    /// was added or deleted lists them differently, and the same index there
    /// may be a neighboring mask, or none. Until a frame with as many masks as
    /// the settings on screen render arrives, the scope already asked for stays
    /// due, or without one, the whole photo's.
    pub(in crate::app) fn vectorscope_due(&self) -> Option<(Key, Arc<CameraImage>)> {
        use crate::model::panels::{Panel, PanelState};
        let image = self.document.full()?;
        let frame = self.preview.scope.as_ref()?;
        if !std::ptr::eq(frame.image.as_ptr(), Arc::as_ptr(image)) {
            return None;
        }
        let whole = Key::of_frame(frame);
        let wanted = self.scope_mask();
        // With the Masks panel off, the frames render none.
        let shown = self.settings_on_screen();
        let rendered = match shown.panels.state(Panel::Masks) {
            PanelState::On => shown.masks.len(),
            PanelState::Off => 0,
        };
        if wanted.is_some() && frame.recipe.masks.len() != rendered {
            let kept = (self.vectorscope.requested.as_ref()).filter(|k| k.same_photo(&whole));
            return Some((kept.cloned().unwrap_or(whole), image.clone()));
        }
        let mask = wanted.filter(|i| *i < frame.recipe.masks.len());
        Some((whole.of_mask(mask), image.clone()))
    }
    /// Keeps `scope`, a frame of the open photo's whole render with `recipe`, for
    /// the vectorscope. A whole render without one, asked for while the scope was
    /// hidden, leaves none, so a scope shown again never measures an earlier edit.
    pub(in crate::app) fn keep_scope_frame(
        &mut self,
        recipe: Option<&Recipe>,
        scope: Option<ScopeFrame>,
    ) {
        self.preview.scope = match (self.document.full(), recipe, scope) {
            (Some(image), Some(recipe), Some(pixels)) => {
                Some(Frame::new(image, recipe.clone(), pixels))
            }
            _ => None,
        };
    }
    /// Shows `out`, a whole-photo render of the open photo with `recipe`, in the
    /// histogram and the vectorscope, as a render's frame would: for tests and
    /// shots, which have no renderer.
    #[cfg(test)]
    pub(in crate::app) fn show_rendered(
        &mut self,
        out: &crate::rendered::Rendered,
        recipe: Recipe,
    ) {
        let image = self.document.full().expect("a decoded photo").clone();
        self.preview.histogram = out.histogram();
        let pixels = Arc::new(crate::develop::quality::reduced(out, EDGE));
        self.preview.scope = Some(Frame::new(&image, recipe, pixels));
    }
    /// The mask whose selection the scope shows: the one it is pinned to, with
    /// any tool ([`Editor::scope_pin`](crate::app::Editor::scope_pin)), or else the Mask tool's selected one,
    /// unless Selected Mask Only is off. Not the one under the pointer, which
    /// would render again for every row and pin it passes. None while Before
    /// shows alone: its settings have masks of their own, which the index
    /// doesn't name.
    pub(in crate::app) fn scope_mask(&self) -> Option<usize> {
        use crate::app::develop::state::Tool;
        if self.view.compare.renders_before_alone() {
            return None;
        }
        if let Some(pinned) = self.scope_pin() {
            return Some(pinned);
        }
        let selected = self.selected_mask()?;
        (self.view.vectorscope.mask_only
            && self.view.is(Tool::Mask)
            && selected < self.document.edit.recipe().masks.len())
        .then_some(selected)
    }
    /// The reference photo's scope due while Reference View shows, drawn
    /// beside the edit's with Show Both Photos so a look can be matched by
    /// making them overlap, and read by its sample points: its key and decoded
    /// photo. `None` without Reference View, before the reference is developed,
    /// or while neither Show Both Photos nor a sample point on the reference
    /// needs it, so the reference isn't rendered for nothing. It renders without
    /// AI Denoise, as the Reference side shows it.
    pub(in crate::app) fn reference_scope_due(&self) -> Option<(Key, Arc<CameraImage>)> {
        if !self.reference_view() {
            return None;
        }
        let points = self.view.sample_points.reference(self.reference.photo);
        if !self.view.vectorscope.reference_trace && points.is_empty() {
            return None;
        }
        let side = self.reference_side()?;
        Some((Key::new(&side.image, &side.recipe, None), side.image))
    }
    /// Shows or hides the vectorscope under the histogram. Shown, the photo renders
    /// again, as its frames carry the scope's copy only while it shows.
    pub(in crate::app) fn toggle_vectorscope(&mut self) {
        self.view.vectorscope.shown = !self.view.vectorscope.shown;
        if self.view.vectorscope.shown {
            self.schedule();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(ctx: &egui::Context) -> Arc<CameraImage> {
        crate::app::testing::editor_with_blue_photo(ctx, Default::default(), false).1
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

    /// Show Both Photos (the reference's trace) is kept in the session. A
    /// session saved without it, or from before the reference could be left out, when color was the
    /// unwritten default, doesn't show it; one that chose the reference in
    /// color or as the outline since removed does.
    #[test]
    fn the_scopes_choices_are_kept_in_the_session() {
        use crate::app::preferences::session::VectorscopeLayout;
        let chosen = VectorscopeView {
            reference_trace: true,
            ..Default::default()
        };
        let saved = serde_json::to_string(&chosen.to_session()).unwrap();
        assert!(!saved.contains("reference_outline"), "{saved}");
        let read: VectorscopeLayout = serde_json::from_str(&saved).unwrap();
        assert_eq!(VectorscopeView::from_session(&read), chosen);
        for old in [
            r#"{"shown":true,"reference_outline":true}"#,
            r#"{"shown":true,"reference_color":true}"#,
        ] {
            let old: VectorscopeLayout = serde_json::from_str(old).unwrap();
            assert!(VectorscopeView::from_session(&old).reference_trace);
        }
        let old: VectorscopeLayout = serde_json::from_str(r#"{"shown":true}"#).unwrap();
        let view = VectorscopeView::from_session(&old);
        assert!(!view.reference_trace);
        assert!(!VectorscopeView::default().reference_trace);
        let saved = view.to_session();
        assert!(!saved.reference_outline && !saved.reference_color);
        // So is Selected Mask Only, on unless turned off.
        assert!(view.mask_only, "on in a session saved before it existed");
        let whole = VectorscopeView {
            mask_only: false,
            ..Default::default()
        };
        let saved = serde_json::to_string(&whole.to_session()).unwrap();
        let read: VectorscopeLayout = serde_json::from_str(&saved).unwrap();
        assert_eq!(VectorscopeView::from_session(&read), whole);
        // The skin wedge is off unless turned on, and kept once it is.
        assert!(!view.skin_wedge, "off in a session that never chose it");
        assert!(!VectorscopeView::default().skin_wedge);
        let wedge = VectorscopeView {
            skin_wedge: true,
            ..Default::default()
        };
        let saved = serde_json::to_string(&wedge.to_session()).unwrap();
        let read: VectorscopeLayout = serde_json::from_str(&saved).unwrap();
        assert_eq!(VectorscopeView::from_session(&read), wedge);
    }

    /// The worker renders the edit shown: a photo turned to black and white has
    /// all its pixels at the centre, a colored one does not.
    #[test]
    fn the_scope_measures_the_edit_shown() {
        let ctx = egui::Context::default();
        let image = photo(&ctx);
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
        let image = crate::app::testing::blue_image();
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
        let frame = Frame::new(&image, recipe.clone(), Arc::new(out.clone()));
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
        let again = Frame::new(&image, recipe, Arc::new(out));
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
        let frame = Frame::new(&image, recipe, Arc::new(out));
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

    /// The edit's scope is due once a render of the open photo brings a frame,
    /// and is of that frame; another photo's frame is not due for it.
    #[test]
    fn the_scope_is_due_for_the_frame_shown() {
        let ctx = egui::Context::default();
        let (mut e, image) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        assert!(e.vectorscope_due().is_none(), "no frame yet");
        let pixels: ScopeFrame = Arc::new(crate::rendered::Rendered {
            width: 1,
            height: 1,
            pixels: vec![[0.5; 3]],
        });
        let recipe = Recipe {
            exposure: 0.3,
            ..Default::default()
        };
        e.keep_scope_frame(Some(&recipe), Some(pixels.clone()));
        let (key, shown) = e.vectorscope_due().expect("the frame's scope");
        assert!(Arc::ptr_eq(&shown, &image));
        assert!(Arc::ptr_eq(key.frame.as_ref().unwrap(), &pixels));
        assert_eq!(key.recipe, recipe);
        // A whole render without one, as while the scope was hidden: none.
        e.keep_scope_frame(Some(&recipe), None);
        assert!(e.vectorscope_due().is_none());
        // A frame kept for a photo since replaced is not due for the next.
        e.keep_scope_frame(Some(&recipe), Some(pixels));
        e.document.set_image(photo(&ctx));
        assert!(e.vectorscope_due().is_none());
    }

    /// The scope follows the Mask tool's selected mask: not another tool's, not
    /// with Selected Mask Only off or Before shown alone, and not one that no
    /// longer exists; the key
    /// tells a mask's scope from the whole photo's.
    #[test]
    fn the_scope_follows_the_selected_mask() {
        use crate::app::develop::state::Tool;
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.document.edit.setup_mut().masks = left_half_masked().masks;
        let rendered = crate::rendered::Rendered {
            width: 1,
            height: 1,
            pixels: vec![[0.5; 3]],
        };
        e.show_rendered(&rendered, left_half_masked());
        let due_mask = |e: &crate::app::Editor| e.vectorscope_due().unwrap().0.mask;
        assert_eq!(due_mask(&e), None, "no mask selected");
        e.view.set_tool(Tool::Mask);
        assert_eq!(due_mask(&e), None, "the Mask tool, no mask selected");
        e.select_mask(Some(0), None);
        assert_eq!(due_mask(&e), Some(0));
        e.view.vectorscope.mask_only = false;
        assert_eq!(due_mask(&e), None, "Selected Mask Only off");
        e.view.vectorscope.mask_only = true;
        e.select_mask(Some(3), None);
        assert_eq!(due_mask(&e), None, "no such mask");
        // One the edit has but the frame, rendered before it, doesn't yet.
        e.document.edit.setup_mut().masks.push(Default::default());
        e.select_mask(Some(1), None);
        assert_eq!(due_mask(&e), None, "not in the frame's edit");
        e.select_mask(Some(0), None);
        assert_eq!(due_mask(&e), None, "the frame's masks aren't the edit's");
        e.document.edit.setup_mut().masks.pop();
        e.view.compare = crate::app::develop::before_after::Compare::BeforeOnly;
        assert_eq!(due_mask(&e), None, "Before, alone, has masks of its own");
        e.view.compare = Default::default();
        assert_eq!(due_mask(&e), Some(0));
        e.view.set_tool(Tool::None);
        assert_eq!(due_mask(&e), None, "another tool");
        let image = e.document.full().unwrap().clone();
        let r = Recipe::default();
        assert!(Key::new(&image, &r, None) != Key::new(&image, &r, None).of_mask(Some(0)));
    }

    /// After a mask is deleted, the pin's index names its new place. A frame
    /// rendered before the deletion still lists the masks as they were, so
    /// until a frame of the new list arrives the scope measured stays,
    /// rather than tracing the mask that used to be at that index.
    #[test]
    fn a_frame_of_another_mask_list_keeps_the_scope_measured() {
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        let mut before = left_half_masked();
        let mut right = before.masks[0].clone();
        right.invert = true;
        before.masks.push(right);
        e.document.edit.setup_mut().masks = before.masks.clone();
        let rendered = crate::rendered::Rendered {
            width: 1,
            height: 1,
            pixels: vec![[0.5; 3]],
        };
        e.show_rendered(&rendered, before.clone());
        e.set_scope_pin(Some(1));
        let (pinned, image) = e.vectorscope_due().unwrap();
        assert_eq!(pinned.mask, Some(1));
        e.vectorscope.shown(Some((pinned.clone(), image)));
        // The first mask goes, and the pin moves up with its own mask.
        e.document.edit.setup_mut().masks.remove(0);
        e.set_scope_pin(Some(0));
        let (due, _) = e.vectorscope_due().unwrap();
        assert!(due == pinned, "not the deleted mask: {due:?}");
        // A frame of the new list: its own index.
        let after = Recipe {
            masks: e.document.edit.recipe().masks.clone(),
            ..Default::default()
        };
        e.show_rendered(&rendered, after.clone());
        assert_eq!(e.vectorscope_due().unwrap().0.mask, Some(0));
        let (pinned, image) = e.vectorscope_due().unwrap();
        e.vectorscope.shown(Some((pinned.clone(), image)));
        // Duplicated, the pin moves past the end of the frame's masks: the
        // scope measured still stays, rather than the whole photo's.
        e.document
            .edit
            .setup_mut()
            .masks
            .insert(0, after.masks[0].clone());
        e.set_scope_pin(Some(1));
        let (due, _) = e.vectorscope_due().unwrap();
        assert!(due == pinned, "not the whole photo: {due:?}");
        // With the Masks panel off, the frames have none, and the whole
        // photo's scope is due rather than one kept for good.
        e.show_rendered(&rendered, e.effective_recipe());
        e.document.edit.setup_mut().panels.set(
            crate::model::panels::Panel::Masks,
            crate::model::panels::PanelState::Off,
        );
        e.show_rendered(&rendered, e.effective_recipe());
        assert_eq!(e.vectorscope_due().unwrap().0.mask, None);
        let _ = e.vectorscope.stop();
    }

    /// A pinned mask's scope stays due with any tool, and with Selected Mask
    /// Only off, until it is unpinned; Before alone still has masks of its own.
    #[test]
    fn a_pinned_masks_scope_stays_with_any_tool() {
        use crate::app::develop::state::Tool;
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        let mut masked = left_half_masked();
        masked.masks.push(masked.masks[0].clone());
        e.document.edit.setup_mut().masks = masked.masks.clone();
        let rendered = crate::rendered::Rendered {
            width: 1,
            height: 1,
            pixels: vec![[0.5; 3]],
        };
        e.show_rendered(&rendered, masked);
        let due_mask = |e: &crate::app::Editor| e.vectorscope_due().unwrap().0.mask;
        e.view.set_tool(Tool::Mask);
        e.select_mask(Some(1), None);
        e.set_scope_pin(Some(1));
        e.view.set_tool(Tool::None);
        assert_eq!(due_mask(&e), Some(1), "the whole photo's controls");
        e.view.set_tool(Tool::Crop);
        assert_eq!(due_mask(&e), Some(1), "another tool");
        e.view.set_tool(Tool::Mask);
        e.select_mask(Some(0), None);
        assert_eq!(due_mask(&e), Some(1), "another mask selected");
        e.view.vectorscope.mask_only = false;
        assert_eq!(due_mask(&e), Some(1), "Selected Mask Only off");
        e.view.compare = crate::app::develop::before_after::Compare::BeforeOnly;
        assert_eq!(due_mask(&e), None, "Before, alone, has masks of its own");
        e.view.compare = Default::default();
        e.view.vectorscope.mask_only = true;
        e.set_scope_pin(None);
        assert_eq!(due_mask(&e), Some(0), "the selected mask again");
        e.view.set_tool(Tool::None);
        assert_eq!(due_mask(&e), None, "unpinned, another tool");
    }

    /// The reference's scope is due only while Reference View shows a developed reference,
    /// and is the reference's own photo and edit, not the edit being made.
    #[test]
    fn the_reference_scope_is_due_only_in_reference_view() {
        let ctx = egui::Context::default();
        let (mut e, image) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        e.view.vectorscope.reference_trace = true;
        assert!(e.reference_scope_due().is_none(), "no Reference View");
        let reference = photo(&ctx);
        let warm = Recipe {
            temperature: 4000.,
            ..Default::default()
        };
        e.show_reference(crate::catalog::PhotoId(3), reference.clone(), warm.clone());
        let (key, shown) = e.reference_scope_due().expect("in Reference View");
        assert!(Arc::ptr_eq(&shown, &reference) && !Arc::ptr_eq(&shown, &image));
        assert!(key == Key::new(&reference, &warm, None));
        // Back to the edit alone: none.
        e.toggle_reference_view();
        assert!(e.reference_scope_due().is_none());
    }

    /// In Reference View the reference is measured only for what reads it:
    /// Show Both Photos' trace, or a sample point placed on the reference.
    #[test]
    fn the_reference_is_measured_only_when_something_reads_it() {
        use crate::app::develop::sample_points::SamplePoints;
        let ctx = egui::Context::default();
        let (mut e, _) =
            crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true);
        let id = crate::catalog::PhotoId(3);
        e.show_reference(id, photo(&ctx), Recipe::default());
        e.view.vectorscope.reference_trace = false;
        assert!(e.reference_scope_due().is_none(), "nothing reads it");
        e.view.sample_points = SamplePoints::placed(true, &[[0.5; 2]], None);
        assert!(
            e.reference_scope_due().is_none(),
            "a point on the edit only"
        );
        e.view.sample_points = SamplePoints::placed(false, &[], Some((id, &[[0.5; 2]])));
        assert!(e.reference_scope_due().is_none(), "points hidden");
        e.view.sample_points = SamplePoints::placed(true, &[], Some((id, &[[0.5; 2]])));
        assert!(
            e.reference_scope_due().is_some(),
            "a point on the reference"
        );
        e.view.sample_points = SamplePoints::default();
        e.view.vectorscope.reference_trace = true;
        assert!(e.reference_scope_due().is_some(), "Show Both Photos");
    }

    /// A request is measured once per key. While a slider drags, an earlier edit's
    /// scope of the same photo is not cancelled: it finishes and shows on the way,
    /// so the trace moves before the slider stops. One older than the scope shown
    /// is dropped, another photo cancels the work for this one, and another
    /// photo's scope never shows.
    #[test]
    fn an_earlier_edits_scope_shows_on_the_way_and_no_other_photos() {
        let ctx = egui::Context::default();
        let image = photo(&ctx);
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
        let replaced = photo(&ctx);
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
        let ctx = egui::Context::default();
        let image = photo(&ctx);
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
        let ctx = egui::Context::default();
        let image = photo(&ctx);
        let mut v: Vectorscopes = Vectorscopes::new(crate::app::shell::host::noop_wake());
        let _ = v.worker.stop();
        let key = Key::new(&image, &Recipe::default(), None);
        v.shown(Some((key.clone(), image.clone())));
        *v.done.lock().unwrap() = Some((1, Ok(measured(&key, 1))));
        assert!(v.shown(Some((key.clone(), image.clone()))).is_some());
        v.sweep();
        assert!(v.measured.is_some(), "kept while the frame asked for it");
        let cancel = v.cancel.clone().unwrap();
        v.sweep();
        assert!(cancel.load(Ordering::Relaxed), "the render is cancelled");
        assert!(v.requested.is_none() && v.measured.is_none());
        assert!(!v.holding, "the worker was asked to let go");
        // The release replaced the measurement still waiting for the stopped worker.
        assert!(matches!(
            v.worker.submit_to(0, Message::Release),
            Some(Message::Release)
        ));
        // A late completion is dropped by the next sweep, not kept.
        *v.done.lock().unwrap() = Some((1, Ok(measured(&key, 1))));
        v.sweep();
        assert!(v.done.lock().unwrap().is_none());
        // A render that finishes after the sweep cancelled it publishes nothing.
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

    /// A frame that asks without a photo (Reference View left, or the photo still
    /// opening) lets go as a frame without the card does, so the same photo asked
    /// for again, as on going back into Reference View, is measured again rather
    /// than left blank.
    #[test]
    fn a_frame_without_a_photo_lets_go_and_the_same_photo_measures_again() {
        let ctx = egui::Context::default();
        let image = photo(&ctx);
        let mut v: Vectorscopes = Vectorscopes::new(crate::app::shell::host::noop_wake());
        let _ = v.worker.stop();
        let key = Key::new(&image, &Recipe::default(), None);
        v.shown(Some((key.clone(), image.clone())));
        *v.done.lock().unwrap() = Some((1, Ok(measured(&key, 1))));
        assert!(v.shown(Some((key.clone(), image.clone()))).is_some());
        v.sweep();
        let cancel = v.cancel.clone().unwrap();
        assert!(v.shown(None).is_none());
        v.sweep();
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
        let ctx = egui::Context::default();
        let image = photo(&ctx);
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
        let ctx = egui::Context::default();
        let a = photo(&ctx);
        let b = photo(&ctx);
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

    /// A render that fails or panics shows nothing of it, drops what the worker
    /// kept, and the worker takes the next edit.
    #[test]
    fn a_failed_or_panicking_render_shows_nothing() {
        fn panics(_: &Job, _: &mut Option<Kept>) -> anyhow::Result<(Vectorscope, ScopeFrame)> {
            panic!("boom")
        }
        let ctx = egui::Context::default();
        let image = photo(&ctx);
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
