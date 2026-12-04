//! Select Subject, Sky and Background (docs/subject-and-background-masks.md),
//! and every other mask generator an extension offers: a model finds what to
//! mask, and the result becomes a mask that edits like any other. Everything
//! here is the app's side of that: what a request captures, when its result may
//! still be applied, and what the drawer says meanwhile.
//!
//! The generators are extensions' ([`mask_generator`]); Subject, Sky and
//! Background are the bundled `rawmakase.ai-masks` extension's, whose program
//! runs the models. A request has its input rendered and its answer kept on
//! the selection thread (`worker`), so neither does pixel work on the UI
//! thread. Aiming collects clicks and a box with
//! [`viewer_input`](crate::app::extensions::viewer_input). Saved masks, their
//! rasters and their labels are the core's, and render whether or not the
//! extension that made them is there.
mod ui;
mod worker;

pub(in crate::app) use ui::{Said, paint_feature_icon};
pub(in crate::app) use worker::{Worker, keep, render_input};

use crate::app::Editor;
use crate::app::extensions::mask_generator::{self, Offer};
use crate::app::extensions::viewer_input::Collector;
use crate::app::task::{Stopping, Task};
use crate::edit_session::EditSession;
use crate::model::masks::{
    BITMAP_SAMPLING, BitmapMask, BitmapSource, FEATURE_SKY, FEATURE_SUBJECT, MaskComponent,
    MaskGroup, MaskId, MaskOp, MaskShape,
};
use crate::model::recipe::Recipe;
use rawmakase_extensions::protocol::RemoteError;
use rawmakase_extensions::protocol::message::NeedsSetup;
use rawmakase_extensions::protocol::method::{MaskGenerate, MaskGenerated};
use rawmakase_extensions::protocol::viewer::ViewerInput;
use rawmakase_extensions::shm::Returned;
use serde_json::Value;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// The selections that came before extensions, as their saved masks name them:
/// Subject, Sky, and Background, the same coverage as Subject with the
/// component inverted, so adding a brush to it still adds coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Feature {
    Subject,
    Sky,
    Background,
}
/// Which selection a generated component is, from where it came from and whether it
/// is inverted (Background is an inverted subject).
pub(in crate::app) fn feature_of(b: &BitmapMask, invert: bool) -> Feature {
    match b.source.as_ref().map(|s| s.feature.as_str()) {
        Some(FEATURE_SKY) => Feature::Sky,
        _ if invert => Feature::Background,
        _ => Feature::Subject,
    }
}

/// What a finished selection does to the edit. A mask is named by its
/// identity in the edit session, so a request kept for later (on a card,
/// while aiming, during a setup) joins the mask it was made for wherever
/// that mask is then, or none once it is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Target {
    /// A new mask holding the selection.
    NewMask,
    /// A component of the selected mask, combined with `op`.
    Component { mask: MaskId, op: MaskOp },
    /// Replace the raster of one generated component, keeping everything
    /// else. The component is named by its place in its mask.
    Regenerate { mask: MaskId, component: usize },
}
impl Target {
    /// The mask it names, if it names one.
    fn mask(self) -> Option<MaskId> {
        match self {
            Self::NewMask => None,
            Self::Component { mask, .. } | Self::Regenerate { mask, .. } => Some(mask),
        }
    }
}

/// A request, as it was made: the generator it asks, through one of its
/// tiles or as the one a saved raster names, and what its result does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Request {
    pub(in crate::app) generator: Offer,
    pub(in crate::app) target: Target,
}

/// Why a selection did not make a mask; the drawer says so with a way to try again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    Cancelled,
    /// The model found nothing; no mask is made.
    NoSubject,
    NoSky,
    /// Nothing at the clicked place.
    NothingThere,
    /// An extension's generator found nothing by itself.
    NothingFound,
    /// The generator has to be set up (its model downloaded) first.
    NeedsSetup(NeedsSetup),
    /// The inference runtime could not be loaded or has no support here.
    RuntimeUnavailable(String),
    Failed(String),
}
impl Failure {
    fn message(&self) -> String {
        match self {
            Self::Cancelled => "Cancelled".into(),
            Self::NoSubject => "No person or animal found".into(),
            Self::NoSky => "No sky found".into(),
            Self::NothingThere => "Nothing selected there; click on the subject itself".into(),
            Self::NothingFound => "Nothing found".into(),
            Self::NeedsSetup(setup) => format!("{} has to be downloaded first", setup.what),
            Self::RuntimeUnavailable(why) => format!("Selection is unavailable here: {why}"),
            Self::Failed(why) => format!("Selection failed: {why}"),
        }
    }
}

/// A raster a selection produced, registered in the mask asset store.
#[derive(Debug)]
pub(crate) struct Generated {
    pub(crate) id: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) source: BitmapSource,
}

/// A selection's outcome, tagged with what it was started for.
pub(crate) struct Done {
    /// The photo's load, and the task generation, it was started under.
    pub(crate) load: u64,
    pub(crate) generation: u64,
    pub(crate) result: Result<Generated, Failure>,
}

/// A selection that failed, for the drawer's card to show and try again.
#[derive(Clone, Debug)]
pub(in crate::app) struct Failed {
    pub(in crate::app) request: Request,
    pub(in crate::app) failure: Failure,
    /// What it found when it started, which must still hold for it to name
    /// the same mask.
    guard: Guard,
    /// The clicks and box it carried, which Try again sends again
    /// ([`Pending::input`]).
    input: Option<ViewerInput>,
    /// It was the open aiming's ([`Pending::aimed`]).
    aimed: bool,
}

/// What a selection, aiming, a failed selection's card or a setup found:
/// what must still hold for a result to be applied ([`Guard::holds`]), or
/// for a request kept for later to name the same component
/// ([`Guard::still_names`]). The mask a request names is its own identity
/// ([`Target`]), whatever was done to the other masks meanwhile.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct Guard {
    /// The spots and red eye the model saw. Different ones select different content.
    content: u64,
    /// For a regeneration, the component as it was when asked for.
    expected: Option<Asked>,
}
/// What tells a regenerated component from the others of its mask: how it
/// combines, whether it is inverted, and its shape. Subject and Background
/// made from one selection share their raster and differ only in the rest.
#[derive(Clone, Debug, PartialEq)]
struct Asked {
    op: MaskOp,
    invert: bool,
    shape: MaskShape,
}
impl Asked {
    fn of(c: &MaskComponent) -> Self {
        Self {
            op: c.op,
            invert: c.invert,
            shape: c.shape.clone(),
        }
    }
}
impl Guard {
    fn of(edit: &EditSession, target: Target) -> Self {
        let expected = match target {
            Target::Regenerate { mask, component } => {
                component_of(edit, mask, component).map(Asked::of)
            }
            _ => None,
        };
        Self {
            content: content(edit.recipe()),
            expected,
        }
    }
    fn holds(&self, edit: &EditSession, target: Target) -> bool {
        self.same_target(edit, target) && self.content == content(edit.recipe())
    }
    /// Whether a request kept for later (on a card, while aiming, during a
    /// setup) still names what it named: a new mask always does; a mask or
    /// component only while [`Guard::same_target`] holds. It runs afresh, so
    /// the spots may have changed.
    fn still_names(&self, edit: &EditSession, target: Target) -> bool {
        target == Target::NewMask || self.same_target(edit, target)
    }
    /// Whether `target` still names what it named: its mask is still there,
    /// and a regenerated component, by its place in that mask, combines,
    /// inverts and has the shape as it did ([`Asked`]). The spots may have
    /// changed.
    fn same_target(&self, edit: &EditSession, target: Target) -> bool {
        match target {
            Target::NewMask => true,
            Target::Component { mask, .. } => edit.mask_index(mask).is_some(),
            Target::Regenerate { mask, component } => {
                self.expected.is_some()
                    && component_of(edit, mask, component).map(Asked::of) == self.expected
            }
        }
    }
}
/// Component `component` of the mask with identity `mask`, if both are there.
fn component_of(edit: &EditSession, mask: MaskId, component: usize) -> Option<&MaskComponent> {
    let m = edit.mask_index(mask)?;
    edit.recipe().masks[m].components.get(component)
}
/// Why a request for a mask or component is refused once that mask is gone,
/// or the component is no longer the one asked for.
fn masks_changed(generator: &Offer) -> String {
    format!(
        "The masks changed. Start {} again from the mask you want.",
        generator.name()
    )
}
/// The bounding box (fractions of the photo) of a raster's selected pixels.
fn raster_extent(id: &str) -> Option<[f32; 4]> {
    let raster = crate::storage::mask_assets::resolve_coverage(id).ok()?;
    let (w, h) = (raster.width as usize, raster.height as usize);
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (i, v) in raster.data.iter().enumerate() {
        if *v >= 128 {
            let (x, y) = (i % w, i / w);
            x0 = x0.min(x);
            x1 = x1.max(x + 1);
            y0 = y0.min(y);
            y1 = y1.max(y + 1);
        }
    }
    (x1 > x0 && y1 > y0).then(|| {
        [
            x0 as f32 / w as f32,
            y0 as f32 / h as f32,
            x1 as f32 / w as f32,
            y1 as f32 / h as f32,
        ]
    })
}
/// What the model is given besides pixels the settings do not change: spots and red
/// eye, which alter the content to select (and the content AI Remove regenerates
/// from).
pub(in crate::app) fn content(recipe: &Recipe) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(&(
        &recipe.retouch,
        &recipe.red_eye,
        recipe.camera_exposure.to_bits(),
        [
            crate::model::panels::Panel::SpotRemoval,
            crate::model::panels::Panel::RedEye,
        ]
        .map(|panel| recipe.panels.state(panel) == crate::model::panels::PanelState::On),
    ))
    .unwrap_or_default()
    .hash(&mut h);
    h.finish()
}

struct Pending {
    request: Request,
    guard: Guard,
    /// Started by the open aiming's click or box: its result is the one
    /// aiming refines next. A selection from a mask's menu meanwhile is
    /// not, nor one of an aiming that has since been replaced
    /// ([`Selection::begin_prompting`]).
    aimed: bool,
    /// The clicks and box it carried, if aiming made it, whether or not
    /// that aiming is still open: a request made by hand is never run
    /// without them ([`Resume::Aim`]).
    input: Option<ViewerInput>,
    /// From its input rendered until its answer is kept.
    call: Call,
}

/// What a request was started under, and what it asked once sent.
struct Call {
    load: u64,
    generation: u64,
    cancel: Arc<AtomicBool>,
    /// The extension's lifecycle when it started ([`Host::mask_lifecycle`]):
    /// once it has moved (disabled, uninstalled, loaded again, crashed), the
    /// request is void in whatever phase it is.
    ///
    /// [`Host::mask_lifecycle`]: crate::app::extensions::Host::mask_lifecycle
    lifecycle: u64,
    phase: Phase,
}

/// Where a running request is.
enum Phase {
    /// Its input is being rendered on the selection worker.
    Preparing,
    /// Sent to the extension as `ticket`, asking `asked`, until its outcome
    /// arrives.
    Sent {
        ticket: u64,
        asked: Box<MaskGenerate>,
    },
    /// Answered: the coverage is being kept as a raster on the selection
    /// worker, then applied.
    Finishing,
}

/// What the drawer asks the user before a selection can run.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum Prompt {
    /// An extension's generator answered `needs_setup`: what it needs, the
    /// guard the request was first made with, which must still hold for it to
    /// go on once set up, and what happens once it is.
    Setup {
        request: Request,
        setup: NeedsSetup,
        guard: Guard,
        then: Resume,
    },
}

/// What a request that waited for its generator's setup does once set up,
/// as the request was made: whether it carried clicks, not whether aiming
/// was open when it needed the setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Resume {
    /// Runs again, automatic as it was.
    Select,
    /// Goes back to aiming at what it was aimed at: it carried clicks, so a
    /// raster refined by hand is never found again by itself.
    Aim,
    /// Nothing: it was being aimed, and the user has left the Mask tool
    /// since. The generator is ready the next time they aim.
    Nothing,
}
impl Prompt {
    fn request(&self) -> &Request {
        match self {
            Self::Setup { request, .. } => request,
        }
    }
}

/// A selection being aimed: the clicks and box so far. The first one makes the mask;
/// each further one refines that same mask until the user is done.
pub(in crate::app) struct Prompting {
    pub(in crate::app) request: Request,
    pub(in crate::app) input: Collector,
    /// The mask and component the first result made (or the one being regenerated).
    applied: Option<(MaskId, usize)>,
    /// What aiming found when it began, or the latest result was applied:
    /// the mask list and Undo stay live while aiming.
    guard: Guard,
}
impl Prompting {
    fn new(request: Request, applied: Option<(MaskId, usize)>, edit: &EditSession) -> Self {
        Self {
            guard: Guard::of(edit, aimed_target(request.target, applied)),
            request,
            input: Collector::default(),
            applied,
        }
    }
    /// What the next click or box does.
    fn target(&self) -> Target {
        aimed_target(self.request.target, self.applied)
    }
}
/// What a click or box does while aiming at `asked`: makes it, or, once a
/// result was `applied`, refines that.
fn aimed_target(asked: Target, applied: Option<(MaskId, usize)>) -> Target {
    match applied {
        Some((mask, component)) => Target::Regenerate { mask, component },
        None => asked,
    }
}

#[derive(Default)]
pub(in crate::app) struct Selection {
    /// Waiting for clicks on the photo.
    pub(in crate::app) prompting: Option<Prompting>,
    /// The running selection's generation; a newer request or a new photo supersedes.
    task: Task,
    pending: Option<Pending>,
    /// What the last attempt ended in, for the drawer, until the next.
    failure: Option<Failed>,
    prompt: Option<Prompt>,
    worker: worker::Worker,
    /// Rasters of results not taken while another selection was running, to let go of
    /// once it has finished unless it took the same one.
    deferred: Vec<String>,
    /// Extensions' requests given up on, by extension and ticket, for the host
    /// to cancel at its next poll.
    withdrawn: Vec<(String, u64)>,
    /// [`MaskTool::exits`] as aiming last saw it: once it has moved,
    /// Masking was left since, and aiming begun before ended with it.
    ///
    /// [`MaskTool::exits`]: crate::app::develop::tools::mask_tool::MaskTool::exits
    masking_exits: u64,
}

impl Selection {
    /// Whether a selection is running.
    pub(in crate::app) fn running(&self) -> Option<&Request> {
        self.pending.as_ref().map(|p| &p.request)
    }
    /// Stops the running selection, whatever it is for (a new photo, Cancel).
    /// A request in flight is withdrawn: its answer can't apply any more, and
    /// the host cancels it at the program.
    pub(in crate::app) fn cancel(&mut self) {
        self.task.invalidate();
        if let Some(Pending {
            request,
            call:
                Call {
                    phase: Phase::Sent { ticket, .. },
                    ..
                },
            ..
        }) = self.pending.take()
        {
            self.withdrawn.push((request.generator.extension, ticket));
        }
    }
    /// The extensions' requests to cancel at the program.
    pub(in crate::app) fn take_withdrawn(&mut self) -> Vec<(String, u64)> {
        std::mem::take(&mut self.withdrawn)
    }
    /// Starts aiming as `prompting` says. A click of an earlier aiming
    /// still running is not this one's: its result is applied, but not
    /// refined by this aiming's clicks.
    fn begin_prompting(&mut self, prompting: Prompting) {
        if let Some(pending) = &mut self.pending {
            pending.aimed = false;
        }
        self.prompting = Some(prompting);
    }
    /// Stops aiming (Done, Escape, a new photo).
    pub(in crate::app) fn end_prompting(&mut self) {
        self.prompting = None;
    }
    /// The photo changed: nothing asked for the previous one applies.
    pub(in crate::app) fn clear_document(&mut self) {
        self.cancel();
        self.end_prompting();
        self.failure = None;
        self.prompt = None;
    }
    /// The catalog changed.
    pub(in crate::app) fn clear_catalog(&mut self) {
        self.clear_document();
    }
    /// Threads to wait for when quitting: the selection thread is handed to the
    /// shared deadline, never joined without one. The programs that run the
    /// models are the extension host's to stop.
    pub(in crate::app) fn stop(&mut self) -> Vec<Stopping> {
        self.cancel();
        self.end_prompting();
        vec![self.worker.stop()]
    }
}

impl Editor {
    /// Why Subject and Background cannot be made now, for the drawer to say.
    pub(in crate::app) fn selection_unavailable(&self) -> Option<&'static str> {
        if self.library.is_none() || self.document.catalog_photo.is_none() {
            return Some("Add this photo to a catalog to use AI masks");
        }
        // Masks already made keep rendering, but none is made from an editable
        // preview.
        if self.document.opened_from_copy() {
            return Some("Connect the original to use AI masks");
        }
        if self.document.full().is_none() {
            return Some("Available once the photo has finished developing");
        }
        if self.document.edit.save_state().is_protected() {
            return Some("This edit is protected and cannot be changed here");
        }
        None
    }
    /// Starts a selection, or asks what it needs first: an extension that can
    /// run. What its generator needs set up it says when asked.
    pub(in crate::app) fn request_selection(&mut self, request: Request) {
        // The frame that shows what a click did comes after it: ask for one.
        self.context.request_repaint();
        if self.refused(&request) {
            return;
        }
        // A generator that only aims is aimed with.
        if !request.generator.takes_none() {
            self.begin_aiming(request);
            return;
        }
        self.selection.prompt = None;
        self.selection.failure = None;
        // The models find the subject and the sky by themselves; clicks only refine.
        self.start_selection(request, None, false);
    }
    /// Whether `request` can't run now, saying why: one is running, the
    /// photo can't take a selection, the masks have no room for it (asked
    /// before aiming too, so a full photo is not aimed at) or its extension
    /// can't run.
    fn refused(&mut self, request: &Request) -> bool {
        // A second click on a tile while its selection runs is not another request.
        if self.selection.pending.is_some() {
            return true;
        }
        let why = match self.selection_unavailable() {
            Some(why) => Some(why.to_owned()),
            None => self
                .room_for(request)
                .and_then(|()| self.extensions.mask_ready(&request.generator))
                .err(),
        };
        match why {
            Some(why) => {
                self.core.messages.warn(why);
                true
            }
            None => false,
        }
    }
    /// Whether the masks have room for what `request` adds (another mask, or
    /// another component of the mask it names) and still have the mask or
    /// component it names. `Err` is the sentence to show.
    fn room_for(&self, request: &Request) -> Result<(), String> {
        let edit = &self.document.edit;
        let masks = &edit.recipe().masks;
        // A mask or component that is gone was deleted since the request
        // was made, as a failed selection's card keeps it: the photo may
        // well have room.
        let changed = || masks_changed(&request.generator);
        match request.target {
            Target::NewMask => {
                crate::model::masks::room_for_another(masks).map_err(|f| f.message())
            }
            Target::Component { mask, .. } => match edit.mask_index(mask) {
                Some(m) => masks[m].room_for_another().map_err(|f| f.message()),
                None => Err(changed()),
            },
            // Only a raster is refined; another shape there is another
            // component than the one asked for.
            Target::Regenerate { mask, component } => component_of(edit, mask, component)
                .filter(|c| matches!(c.shape, MaskShape::Bitmap(_)))
                .map(|_| ())
                .ok_or_else(changed),
        }
    }
    /// The failed request on the drawer's card, to try again. When the mask
    /// it names is gone since (deleted, undone away), or the component it
    /// refines changed, the card goes and the user is asked to choose again.
    pub(in crate::app) fn take_failed_request(&mut self) -> Option<Request> {
        let failed = self.selection.failure.as_ref()?;
        let request = &failed.request;
        if !failed
            .guard
            .still_names(&self.document.edit, request.target)
        {
            let why = masks_changed(&request.generator);
            // The open aiming's own request names what aiming does: every
            // click would be refused the same way.
            if failed.aimed {
                self.selection.end_prompting();
            }
            self.selection.failure = None;
            self.core.messages.warn(why);
            return None;
        }
        Some(request.clone())
    }
    /// Try again, on the drawer's card and on the aiming card alike: runs
    /// the request that failed again, as it was made. An automatic one runs
    /// by itself; one that carried clicks runs with them, as the open
    /// aiming's own when it was that aiming's (its result is what aiming
    /// refines next), so a raster refined by hand is never found again by
    /// itself.
    pub(in crate::app) fn retry_failed_selection(&mut self) {
        let Some(request) = self.take_failed_request() else {
            return;
        };
        let Some(Failed { input, aimed, .. }) = self.selection.failure.take() else {
            return;
        };
        match input {
            None => self.request_selection(request),
            Some(input) => {
                self.context.request_repaint();
                if !self.refused(&request) {
                    let aimed = aimed && self.selection.prompting.is_some();
                    self.start_selection(request, Some(input), aimed);
                }
            }
        }
    }
    /// Whether `generator` can be aimed with now: it takes clicks, and its
    /// extension can run. What its models need it says at the first click.
    fn can_aim(&self, generator: &Offer) -> bool {
        generator.takes_prompt() && self.extensions.mask_ready(generator).is_ok()
    }
    /// Aims at the subject by hand, for what the models do not know (a sign, a car, a
    /// rocket): the clicks make the mask, a new one or the one `request` names.
    /// A photo or a mask with no room for what `request` adds starts no
    /// aiming, whether a tile, a failed selection's card or a finished setup
    /// begins it: each click would be refused.
    ///
    /// One that can't be aimed with now runs by itself if its generator
    /// can, as [`Self::request_selection`] runs it; any other is refused
    /// here, with [`Self::refused`]'s reason when it has one (a generator
    /// taking neither input, which no manifest declares, has none).
    /// [`Self::request_selection`] sends here only a generator that can't
    /// run by itself, so neither sends a request back to the other.
    pub(in crate::app) fn begin_aiming(&mut self, request: Request) {
        self.context.request_repaint();
        if self.selection_unavailable().is_some() || !self.can_aim(&request.generator) {
            if request.generator.takes_none() {
                self.request_selection(request);
            } else {
                self.refused(&request);
            }
            return;
        }
        if let Err(why) = self.room_for(&request) {
            self.core.messages.warn(why);
            return;
        }
        self.selection.failure = None;
        // What an earlier stay in Masking left goes first: this aiming is
        // this stay's.
        self.end_aiming_off_mask();
        let hint = request.generator.aim_hint();
        let applied = match request.target {
            Target::Regenerate { mask, component } => Some((mask, component)),
            _ => None,
        };
        let prompting = Prompting::new(request, applied, &self.document.edit);
        self.selection.begin_prompting(prompting);
        self.view.set_tool(crate::app::develop::state::Tool::Mask);
        self.core.messages.note(hint);
    }
    /// Aims at a generated component: clicks on the photo add to it and leave things
    /// out of it, each one refining the same mask. Only a generator that takes
    /// clicks refines; one that can't run now says why.
    pub(in crate::app) fn begin_refining(&mut self, mask: usize, component: usize) {
        self.context.request_repaint();
        let Some(c) = self
            .document
            .edit
            .recipe()
            .masks
            .get(mask)
            .and_then(|m| m.components.get(component))
        else {
            return;
        };
        let MaskShape::Bitmap(b) = &c.shape else {
            return;
        };
        let generator = match self.raster_generator(b, c.invert) {
            Ok(generator) => generator,
            Err(why) => {
                self.core.messages.warn(why);
                return;
            }
        };
        if !generator.takes_prompt() {
            return;
        }
        let Some(id) = self.document.edit.mask_id(mask) else {
            return;
        };
        let request = Request {
            generator,
            target: Target::Regenerate {
                mask: id,
                component,
            },
        };
        if self.selection_unavailable().is_some() || !self.can_aim(&request.generator) {
            self.request_selection(request);
            return;
        }
        self.selection.failure = None;
        self.end_aiming_off_mask();
        let prompting = Prompting::new(request, Some((id, component)), &self.document.edit);
        self.selection.begin_prompting(prompting);
        self.view.set_tool(crate::app::develop::state::Tool::Mask);
        self.core
            .messages
            .note("Click the part of the photo to add, Alt-click to leave out");
    }
    /// Aiming belongs to one stay in Masking: once Develop switches to
    /// another tool (Crop, a key, a panel's tool, Done), aiming has ended,
    /// and going back to Mask doesn't take up the old clicks again, even
    /// when Masking is open again before this runs. Runs every pass, and
    /// again before aiming begins and before Masking's keys, panel and
    /// photo read it, as Masking may have been left and opened again
    /// earlier in the same pass (two keys, or a key and the rail). Aiming
    /// that waits for its generator's setup ends the same way: the download
    /// goes on, but once it is done aiming doesn't start again over the
    /// tool the user switched to.
    pub(in crate::app) fn end_aiming_off_mask(&mut self) {
        if !self.masking_left_since_aiming() {
            return;
        }
        self.selection.masking_exits = self.view.masking.exits();
        if self.selection.prompting.is_some() {
            self.selection.end_prompting();
        }
        if let Some(Prompt::Setup { then, .. }) = &mut self.selection.prompt
            && *then == Resume::Aim
        {
            *then = Resume::Nothing;
        }
    }
    /// Whether aiming begun now would not be the aiming already open (or
    /// waiting for a setup): Mask isn't the tool, or Masking was left
    /// since that aiming began.
    fn masking_left_since_aiming(&self) -> bool {
        self.view.tool() != crate::app::develop::state::Tool::Mask
            || self.view.masking.exits() != self.selection.masking_exits
    }
    /// The generator a generated component's raster came from, by the
    /// provenance it saved: Subject, Sky and Background (an inverted Subject)
    /// are the bundled AI masks extension's, as are rasters that saved none,
    /// which only Select Subject made. `Err` says why that one can't run now
    /// (its extension disabled, Failed or missing); the mask renders all the
    /// same.
    pub(in crate::app) fn raster_generator(
        &self,
        b: &BitmapMask,
        invert: bool,
    ) -> Result<Offer, String> {
        let provenance = b
            .source
            .as_ref()
            .map_or(FEATURE_SUBJECT, |s| s.feature.as_str());
        self.extensions.mask_generator(provenance, invert)
    }
    /// Where a mask's raster came from, for the component settings: Subject's
    /// and Sky's as [`source_text`] says, from their saved provenance alone,
    /// another extension's generator by name, whether it is installed or not.
    pub(in crate::app) fn raster_source_text(&self, b: &BitmapMask) -> String {
        match b.source.as_ref().map(|s| s.feature.as_str()) {
            None | Some(FEATURE_SUBJECT | FEATURE_SKY) => source_text(b),
            Some(provenance) => self.extensions.mask_source_text(provenance),
        }
    }
    /// A click on the photo while aiming: a point on the object (or, with `positive`
    /// false, on something to leave out). Starts or refines the selection.
    pub(in crate::app) fn prompt_click(&mut self, at: [f32; 2], positive: bool) {
        self.context.request_repaint();
        if self.selection.pending.is_some() {
            return;
        }
        let edit = &self.document.edit;
        let Some(p) = &mut self.selection.prompting else {
            return;
        };
        // A negative point means nothing without something to be negative about: when
        // refining a mask already made, that is the mask's own extent.
        let applied = p.applied;
        let extent = || {
            let (m, c) = applied?;
            match &component_of(edit, m, c)?.shape {
                MaskShape::Bitmap(b) => raster_extent(&b.id),
                _ => None,
            }
        };
        if p.input.click(at, positive, extent) {
            self.run_prompt();
        }
    }
    /// A box dragged on the photo while aiming (image space corners).
    pub(in crate::app) fn prompt_box(&mut self, a: [f32; 2], b: [f32; 2]) {
        if self.selection.pending.is_some() {
            return;
        }
        let Some(p) = &mut self.selection.prompting else {
            return;
        };
        if p.input.drag(a, b) {
            self.run_prompt();
        }
    }
    /// Forgets the clicks and box, so the next click starts the selection over (the
    /// mask made so far is replaced by it), and the failure they ended in.
    pub(in crate::app) fn clear_prompt(&mut self) {
        if let Some(p) = &mut self.selection.prompting {
            p.input.clear();
            // What the clicks ended in goes with them: Try again would send
            // them again.
            self.selection.failure = None;
        }
    }
    /// Runs the model on the clicks and box so far.
    pub(in crate::app) fn run_prompt(&mut self) {
        let Some(p) = &self.selection.prompting else {
            return;
        };
        let request = Request {
            generator: p.request.generator.clone(),
            target: p.target(),
        };
        // Clicks, boxes and Try again alike: the mask aimed at must still be
        // there, and a component refined still the one aimed at.
        if !p.guard.still_names(&self.document.edit, request.target) {
            self.selection.end_prompting();
            self.selection.failure = None;
            self.core.messages.warn(masks_changed(&request.generator));
            return;
        }
        let input = p.input.input();
        self.selection.failure = None;
        self.start_selection(request, Some(input), true);
    }
    /// Starts `request`, automatic or with the clicks and box of `input`, as
    /// the open aiming's own when `aimed` ([`Pending::aimed`]): the worker
    /// thread renders its input, which is then handed back to be sent.
    /// Every start is checked against the limits, as the masks can change
    /// while aiming; the result then applies only to the masks as they were
    /// here ([`Guard`]).
    fn start_selection(&mut self, request: Request, input: Option<ViewerInput>, aimed: bool) {
        if let Err(why) = self.room_for(&request) {
            self.core.messages.warn(why);
            return;
        }
        let Some(image) = self.document.full().cloned() else {
            return;
        };
        let load = self.document.load_id();
        let offer = request.generator.clone();
        let (Some(ledger), Some(lifecycle)) = (
            self.extensions.mask_ledger(&offer.extension),
            self.extensions.mask_lifecycle(&offer.extension),
        ) else {
            self.core
                .messages
                .warn(format!("{} isn't installed", offer.extension));
            return;
        };
        self.context.request_repaint();
        let text: String = match &input {
            None => format!("Finding the {}…", request.generator.name().to_lowercase()),
            Some(_) => "Selecting…".into(),
        };
        self.core.messages.note(text);
        let (generation, cancel) = self.selection.task.start();
        let recipe = self.document.edit.recipe().clone();
        self.selection.pending = Some(Pending {
            guard: Guard::of(&self.document.edit, request.target),
            aimed,
            input: input.clone(),
            request,
            call: Call {
                load,
                generation,
                cancel: cancel.clone(),
                lifecycle,
                phase: Phase::Preparing,
            },
        });
        let (tx, ctx) = (self.tx.clone(), self.context.clone());
        let job = mask_generator::Prepare {
            load,
            generation,
            cancel,
            image,
            recipe,
            ledger,
            generator: offer.generator,
            input,
        };
        self.selection.worker.call(
            move || mask_generator::prepare(job),
            move || mask_generator::done(load, generation, Err(stopped())),
            tx,
            ctx,
        );
    }
    /// A request has its input rendered: it is sent, unless it was given up
    /// on meanwhile, when its buffers are let go of.
    pub(in crate::app) fn mask_prepared(&mut self, prepared: mask_generator::Prepared) {
        let (load, generation) = (prepared.load, prepared.generation);
        if load != self.document.load_id() || generation != self.selection.task.id() {
            return self.settle_deferred();
        }
        let Some(Pending {
            request,
            call: Call {
                phase: Phase::Preparing,
                ..
            },
            ..
        }) = &self.selection.pending
        else {
            return self.settle_deferred();
        };
        let offer = request.generator.clone();
        if self.void_if_moved() {
            return;
        }
        let ready = match prepared.result {
            Ok(ready) => ready,
            Err(failure) => {
                return self.selection_done(Done {
                    load,
                    generation,
                    result: Err(failure),
                });
            }
        };
        let asked = ready.params.clone();
        match self
            .extensions
            .generate_mask(&offer, ready.params, ready.buffers)
        {
            Ok(ticket) => {
                if let Some(pending) = self.selection.pending.as_mut() {
                    pending.call.phase = Phase::Sent {
                        ticket,
                        asked: Box::new(asked),
                    };
                }
            }
            Err(why) => self.selection_done(Done {
                load,
                generation,
                result: Err(Failure::Failed(why)),
            }),
        }
    }
    /// The one outcome of request `ticket`: its answer is kept
    /// as a raster on the worker thread, its failure ends the selection. An
    /// outcome nothing waits for any more (cancelled, superseded, another
    /// photo) is dropped, and its buffers with it.
    pub(in crate::app) fn mask_answered(
        &mut self,
        extension: &str,
        ticket: u64,
        result: Result<Value, RemoteError>,
        buffers: Option<Returned>,
    ) {
        let Some(Pending { request, call, .. }) = &mut self.selection.pending else {
            return;
        };
        let offer = &request.generator;
        if offer.extension != extension
            || !matches!(call.phase, Phase::Sent { ticket: t, .. } if t == ticket)
        {
            return self.settle_deferred();
        }
        let Phase::Sent { asked, .. } = std::mem::replace(&mut call.phase, Phase::Finishing) else {
            return;
        };
        let (load, generation, cancel) = (call.load, call.generation, call.cancel.clone());
        let provenance = offer.provenance.clone();
        let answer = result.map_err(mask_generator::failure).and_then(|value| {
            let answer: MaskGenerated = serde_json::from_value(value)
                .map_err(|e| Failure::Failed(format!("the extension's answer: {e}")))?;
            answer
                .validate()
                .map_err(|e| Failure::Failed(format!("the extension's answer: {}", e.message)))?;
            Ok(answer)
        });
        let (answer, buffers) = match (answer, buffers) {
            (Ok(answer), Some(buffers)) => (answer, buffers),
            (result, _) => {
                let failure = result.err().unwrap_or_else(|| {
                    Failure::Failed("the extension answered without its coverage".into())
                });
                return self.selection_done(Done {
                    load,
                    generation,
                    result: Err(failure),
                });
            }
        };
        let job = mask_generator::Finish {
            load,
            generation,
            cancel,
            asked: *asked,
            answer,
            buffers,
            provenance,
        };
        let (tx, ctx) = (self.tx.clone(), self.context.clone());
        self.selection.worker.call(
            move || mask_generator::finish(job),
            move || mask_generator::done(load, generation, Err(stopped())),
            tx,
            ctx,
        );
    }
    /// After the host's outcomes: a request whose extension moved on in its
    /// lifecycle is void in any phase, and one whose outcome
    /// can't come any more (its request is gone from the host) ends now.
    /// Aiming at a generator that can't run any more (disabled, Failed, gone)
    /// ends, and rasters set aside for a selection that ended without a
    /// result are let go of.
    pub(in crate::app) fn check_mask_requests(&mut self) {
        if self.void_if_moved() {
            return;
        }
        if let Some(Pending {
            request,
            call:
                Call {
                    phase: Phase::Sent { ticket, .. },
                    load,
                    generation,
                    ..
                },
            ..
        }) = &self.selection.pending
            && !self
                .extensions
                .mask_in_flight(&request.generator.extension, *ticket)
        {
            let offer = &request.generator;
            let done = Done {
                load: *load,
                generation: *generation,
                result: Err(Failure::Failed(format!(
                    "{} stopped before it answered",
                    offer.extension
                ))),
            };
            self.selection_done(done);
        }
        if let Some(Prompting { request, .. }) = &self.selection.prompting
            && let Err(why) = self.extensions.mask_ready(&request.generator)
        {
            self.selection.end_prompting();
            self.core.messages.note(why);
        }
        self.settle_deferred();
    }
    /// Ends the running request at once if its extension has
    /// moved on in its lifecycle since it started: busy clears, the worker's
    /// job is cancelled, a request sent is withdrawn (its buffers stay leased
    /// until the program answers) and nothing is recorded. Returns whether it
    /// did.
    fn void_if_moved(&mut self) -> bool {
        let Some(Pending { request, call, .. }) = &self.selection.pending else {
            return false;
        };
        let offer = &request.generator;
        let now = self.extensions.mask_lifecycle(&offer.extension);
        if now == Some(call.lifecycle) {
            return false;
        }
        let name = offer.extension.clone();
        self.selection.cancel();
        self.core
            .messages
            .note(format!("Selection stopped: {name} was stopped"));
        self.settle_deferred();
        true
    }
    /// Lets go of the rasters set aside while a selection ran, once none runs:
    /// each is discarded unless the edit, its History or Before names it.
    fn settle_deferred(&mut self) {
        if self.selection.pending.is_none() {
            for id in std::mem::take(&mut self.selection.deferred) {
                self.discard_raster(&id);
            }
        }
    }
    /// The setup card's Download: asks the generator's extension to set it up.
    pub(in crate::app) fn setup_generator(&mut self, offer: &Offer) {
        self.context.request_repaint();
        if let Err(why) = self
            .extensions
            .setup_mask(&offer.extension, &offer.generator)
        {
            self.core.messages.fail(why);
        }
    }
    /// A generator's setup finished: the request that asked for it goes on,
    /// automatic or aimed as it was.
    pub(in crate::app) fn mask_setup_done(
        &mut self,
        extension: &str,
        generator: &str,
        result: Result<Value, RemoteError>,
    ) {
        let waiting = match &self.selection.prompt {
            Some(Prompt::Setup {
                request,
                setup,
                guard,
                then,
            }) if request.generator.extension == extension
                && request.generator.generator == generator =>
            {
                Some((request.clone(), setup.what.clone(), guard.clone(), *then))
            }
            _ => None,
        };
        match result {
            Ok(_) => {
                let what = waiting
                    .as_ref()
                    .map_or_else(|| "The model".to_owned(), |(_, what, ..)| what.clone());
                self.core.messages.done(format!("{what} installed"));
                if let Some((request, _, guard, then)) = waiting {
                    self.selection.prompt = None;
                    if !guard.still_names(&self.document.edit, request.target) {
                        self.core.messages.warn(format!(
                            "The masks changed while setting up. Start {} again from the mask you want.",
                            request.generator.name()
                        ));
                    } else {
                        // Checked here too, not only by each pass's
                        // cleanup: a setup finishing in the pass the user
                        // left Masking in is handled before the cleanup.
                        let on_mask = !self.masking_left_since_aiming();
                        // A selection started meanwhile (a component's Refine
                        // or Regenerate, which the setup card leaves shown)
                        // holds the worker, and a request made now would be
                        // dropped as a second click: say to ask again instead.
                        // Aiming waits for no worker, so it begins as asked.
                        if then == Resume::Select
                            && request.generator.takes_none()
                            && self.selection.pending.is_some()
                        {
                            self.core.messages.warn(format!(
                                "{what} installed; choose Select {} again once the running \
                                 selection finishes",
                                request.generator.name()
                            ));
                            return;
                        }
                        match then {
                            Resume::Nothing => {}
                            Resume::Aim if !on_mask => {}
                            Resume::Aim => self.begin_aiming(request),
                            Resume::Select if !request.generator.takes_none() => {
                                self.begin_aiming(request);
                            }
                            Resume::Select => self.request_selection(request),
                        }
                    }
                }
            }
            Err(e) if e.code == rawmakase_extensions::protocol::ErrorCode::Cancelled => {
                self.core.messages.note("Download cancelled");
            }
            Err(e) => self
                .core
                .messages
                .fail(format!("Not set up: {}", e.message)),
        }
    }
    pub(in crate::app) fn cancel_selection(&mut self) {
        self.context.request_repaint();
        self.selection.cancel();
        self.settle_deferred();
        self.core.messages.note("Selection cancelled");
    }
    /// A selection finished: apply it if it is still the one wanted and the edit it
    /// was made for still stands, else drop it.
    pub(in crate::app) fn selection_done(&mut self, done: Done) {
        self.apply_done(done);
        // Results set aside while this one ran: let go of the ones nothing took.
        self.settle_deferred();
    }
    fn apply_done(&mut self, done: Done) {
        let result = done.result;
        if done.load != self.document.load_id() || done.generation != self.selection.task.id() {
            self.discard_generated(result.ok());
            return;
        }
        self.selection.task.finish(done.generation);
        let Some(pending) = self.selection.pending.take() else {
            self.discard_generated(result.ok());
            return;
        };
        let request = pending.request;
        let aimed = pending.aimed;
        let generated = match result {
            Ok(generated) => generated,
            Err(Failure::Cancelled) => return,
            Err(Failure::NeedsSetup(setup)) => {
                let then = if pending.input.is_some() {
                    Resume::Aim
                } else {
                    Resume::Select
                };
                self.selection.end_prompting();
                self.selection.prompt = Some(Prompt::Setup {
                    request,
                    setup,
                    guard: pending.guard,
                    then,
                });
                return;
            }
            Err(failure) => {
                self.core.messages.fail(failure.message());
                self.selection.failure = Some(Failed {
                    request,
                    failure,
                    guard: pending.guard,
                    input: pending.input,
                    aimed,
                });
                return;
            }
        };
        // An extension disabled, uninstalled or loaded again since: its
        // answer is void, even one that came before.
        if self.extensions.mask_lifecycle(&request.generator.extension)
            != Some(pending.call.lifecycle)
        {
            self.discard_generated(Some(generated));
            return;
        }
        if !pending.guard.holds(&self.document.edit, request.target) {
            self.core
                .messages
                .warn("The masks changed while selecting; nothing was added");
            self.discard_generated(Some(generated));
            return;
        }
        // The rasters this would add, with every other the edit and its History refer to.
        let edit = &self.document.edit;
        let history = edit.history().saved(edit.recipe());
        let held = history.mask_asset_ids();
        let ids: Vec<&str> = edit
            .recipe()
            .mask_asset_ids()
            .chain(held.iter().copied())
            .chain([generated.id.as_str()])
            .collect();
        let bytes = crate::storage::mask_assets::decoded_bytes(ids);
        if bytes > crate::storage::mask_assets::EDIT_BYTES {
            self.core
                .messages
                .warn("This photo's masks use too much memory for another selection");
            self.discard_generated(Some(generated));
            return;
        }
        let id = generated.id.clone();
        let shape = MaskShape::Bitmap(BitmapMask {
            id: generated.id,
            width: generated.width,
            height: generated.height,
            sampling: BITMAP_SAMPLING,
            source: Some(generated.source),
        });
        // The mask and its History step are named as a mask holds the name.
        let name = crate::model::masks::fit_name(request.generator.name()).to_owned();
        let invert = request.generator.invert;
        let step = match request.target {
            Target::Regenerate { .. } => format!("Refine {name}"),
            _ => format!("Select {name}"),
        };
        // `start_selection` asked for room, and the guard held its mask, so
        // the masks take it; the model refuses past the limits all the same.
        // `Err(None)`: the mask it was for is gone.
        let at = request
            .target
            .mask()
            .map(|id| self.document.edit.mask_index(id));
        let added =
            self.change_edit(
                Some(crate::app::history::Step::new(step, "")),
                |r| match request.target {
                    Target::NewMask => {
                        let mut component = MaskComponent::new(shape);
                        component.invert = invert;
                        let group = MaskGroup {
                            name: name.clone(),
                            components: vec![component],
                            ..Default::default()
                        };
                        crate::model::masks::add_mask(&mut r.masks, group)
                            .map(|m| (m, 0))
                            .map_err(|full| Some(full.message()))
                    }
                    Target::Component { op, .. } => {
                        let mask = at.flatten().ok_or(None)?;
                        let group = &mut r.masks[mask];
                        let mut component = MaskComponent::new(shape);
                        component.op = op;
                        component.invert = invert;
                        group
                            .add_component(component)
                            .map(|c| (mask, c))
                            .map_err(|full| Some(full.message()))
                    }
                    Target::Regenerate { component, .. } => {
                        let mask = at.flatten().ok_or(None)?;
                        let c = r.masks[mask].components.get_mut(component).ok_or(None)?;
                        c.shape = shape;
                        Ok((mask, component))
                    }
                },
            );
        let selected = match added {
            Ok(at) => Some(at),
            Err(why) => {
                if let Some(why) = why {
                    self.core.messages.warn(why);
                }
                None
            }
        };
        if selected.is_none() {
            // Not added: nothing refers to the raster.
            self.discard_raster(&id);
        }
        if let Some((mask, component)) = selected
            && let Some(id) = self.document.edit.mask_id(mask)
        {
            if aimed && let Some(p) = &mut self.selection.prompting {
                p.applied = Some((id, component));
                p.guard = Guard::of(&self.document.edit, p.target());
            }
            self.view
                .masking
                .select_after_selection(id, component, &self.context);
            // The render the edit started was scheduled before the new mask was
            // selected, so it draws no overlay; with neutral sliders nothing else would
            // show the mask until some later change. Render again, now with it.
            self.schedule();
            self.core.messages.note(format!("{name} selected"));
        }
    }
    /// Forgets the raster of a result the edit did not take, so results the user never
    /// sees (superseded, stale, over budget) do not stay in memory.
    fn discard_generated(&mut self, generated: Option<Generated>) {
        if let Some(generated) = generated {
            self.discard_raster(&generated.id);
        }
    }
    /// Forgets an unsaved raster unless the edit, its History or Before still names it
    /// (the same coverage selected twice has one ID).
    fn discard_raster(&mut self, id: &str) {
        // A selection still running may produce the same coverage, and so the same ID:
        // decided once it has finished.
        if self.selection.pending.is_some() {
            self.selection.deferred.push(id.to_string());
            return;
        }
        let edit = &self.document.edit;
        let named = edit.recipe().mask_asset_ids().any(|i| i == id)
            || edit
                .history()
                .saved(edit.recipe())
                .mask_asset_ids()
                .contains(id)
            || self
                .document
                .before
                .as_ref()
                .is_some_and(|r| r.mask_asset_ids().any(|i| i == id));
        if !named {
            crate::storage::mask_assets::discard_unsaved(id);
        }
    }
    /// AI Denoise's installer finished: the photo shown asks for its result.
    pub(in crate::app) fn model_installed(
        &mut self,
        result: Result<(), crate::model_install::InstallError>,
    ) {
        match result {
            Ok(()) => {
                self.core.messages.done("AI Denoise model installed");
                self.document.ai = Default::default();
                self.schedule();
            }
            Err(why) => self
                .core
                .messages
                .fail(format!("Model not installed: {why}")),
        }
    }
    /// Asks the installer to download AI Denoise's model.
    pub(in crate::app) fn install_model(&mut self) {
        self.context.request_repaint();
        let (tx, ctx) = (self.tx.clone(), self.context.clone());
        self.ai_denoise_model.install(None, tx, ctx);
    }
}

/// What a request whose worker job panicked, or whose worker is gone, ends in.
fn stopped() -> Failure {
    Failure::Failed("the selection stopped unexpectedly".into())
}

/// Where a mask's raster came from, for the component settings, from its saved
/// provenance alone: Subject's and Sky's, made by the AI masks extension or by
/// the app before it, are labelled whether or not the extension is there.
pub(in crate::app) fn source_text(b: &BitmapMask) -> String {
    match b.source.as_ref().map(|s| s.feature.as_str()) {
        Some(FEATURE_SUBJECT) => "Found by the subject models".into(),
        Some(FEATURE_SKY) => "Found by the sky detector".into(),
        _ => "A raster mask".into(),
    }
}

#[cfg(test)]
mod extension_tests;
#[cfg(test)]
mod tests;
