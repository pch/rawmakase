//! Editing a photo apart from any window: the edit session, which keeps the
//! settings, the History of how they came to be and whether they still need
//! saving consistent through its operations. RAWmakase's Develop and the
//! library's `EditSession` are its front ends.
//!
//! It also owns what the tools do with a pointer, a key or a command, whatever
//! draws them, one module per tool ([`before_after`], [`color_grading`],
//! [`crop`], [`crop_guides`], [`red_eye`], [`retouch`], [`straighten`]), with
//! [`steps`] for how `[`, `]` and the mouse wheel step a tool's size and
//! feather. Rules about a setting's values stay beside the setting in
//! `rawmakase-model`. The tools' positions and sizes are plain `[f32; 2]`
//! points, `[x, y]` with y down, and `[f32; 4]` rectangles where one is needed;
//! each function says which frame and units its own are in. A front end
//! converts to its toolkit's types at its own edge.
#![forbid(unsafe_code)]
pub mod before_after;
pub mod color_grading;
pub mod crop;
pub mod crop_guides;
pub mod history;
mod mask_moves;
pub mod red_eye;
pub mod retouch;
pub mod save_state;
pub mod steps;
pub mod straighten;

use history::{History, Step};
use mask_moves::Source;
use model::masks::{MaskGroup, MaskId};
use model::recipe::Recipe;
use rawmakase_model::model;
use save_state::{SaveState, SaveTicket};

/// Identifies a single continuous editing gesture (a pointer drag, key hold,
/// brush-scroll wheel, or control-surface dial turn) so concurrent or
/// interleaved sources never merge into one History step and Escape cancels
/// only the matching active span.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GestureId(pub u64);

impl GestureId {
    /// Transitional identity for unmigrated in-frame pointer gestures while
    /// Develop controls migrate off the outer edit frame wrapper.
    pub const IN_FRAME_POINTER: Self = Self(1);
    /// Key-held slider stepping (`slider_keys`: `+`/`-`/`Up`/`Down`).
    pub const SLIDER_KEYS: Self = Self(2);
    /// Brush/spot mouse-wheel sizing (`brush_scroll`).
    pub const WHEEL: Self = Self(3);
    /// Allocates a fresh unique gesture identity for a drag or dial scope.
    pub fn next() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        // Reserve low constants (0..1024) for fixed gesture kinds.
        static NEXT: AtomicU64 = AtomicU64::new(1024);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Whether a drag, a wheel scroll or a dial turn is still changing the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// Still under way: its change becomes one step once it ends.
    Held,
    /// None, or it ended this frame.
    Released,
}

/// The settings as a frame of the editor found them, from [`EditSession::begin`]:
/// a frame of one session, which no other records.
pub struct Frame {
    session: u64,
    before: Recipe,
}
impl Frame {
    pub fn before(&self) -> &Recipe {
        &self.before
    }
}

/// What a frame did to the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameOutcome {
    Unchanged,
    /// Changed, by an edit, Undo or a History click, and marked for saving.
    Edited,
}

/// The edit a photo opens with, as [`EditSession::open`] takes it: its
/// settings, and what is stored of them.
pub struct Opening {
    pub recipe: Recipe,
    pub stored: Stored,
}

/// What is stored of a photo's edit, where its front end keeps edits.
pub enum Stored {
    /// Nothing: the settings are where the photo starts, which needs no saving.
    Nothing,
    /// The settings are the edit stored, with this History beside them.
    Edit(StoredHistory),
    /// An edit that can't be read, for this reason: the settings are shown in
    /// its place, and saving them would replace it for good.
    Unreadable(String),
}

pub use model::saved_history::{HistoryNotRead, HistoryUpdate, StoredHistory};

/// The edit as a save found it, to be written in one transaction (the
/// settings, and what to do with the History stored beside them, from
/// [`Saving::history_update`]): from [`EditSession::begin_save`], and
/// finished with its [`Saving::ticket`].
pub struct Saving {
    pub recipe: Recipe,
    history: model::saved_history::SavedHistory,
    pub ticket: SaveTicket,
    /// The History was cleared since the edit opened: an empty one replaces
    /// what is stored rather than keeping it.
    history_cleared: bool,
}
impl Saving {
    /// What this save does to the History stored with the edit: replaces it
    /// with the History as the save found it, or keeps it when that History
    /// has no steps and wasn't cleared (the edit opened with none and nothing
    /// was recorded since), as an empty History says nothing of the one
    /// stored.
    pub fn history_update(&self) -> HistoryUpdate<'_> {
        if self.history.steps.is_empty() && !self.history_cleared {
            HistoryUpdate::Keep
        } else {
            HistoryUpdate::Replace(&self.history)
        }
    }
}

/// A photo's edit while it is edited: its settings, the History of how they
/// came to be, and whether they still need saving.
///
/// Every operation that records a step or moves through History ends a
/// gesture still held as its own step first.
pub struct EditSession {
    /// Tells this edit, as one photo opened it, apart from every other in the
    /// process: a frame begun on it records nothing in another.
    id: u64,
    recipe: Recipe,
    history: History,
    save: SaveState,
    /// An editor frame is open (see [`EditSession::begin`]): the settings may be
    /// changed in place, and the frame records the change when it finishes.
    frame_open: bool,
    /// The clock of the program's undo log its History keeps changes for,
    /// if it keeps one ([`Self::with_undo_log`]).
    undo_log: Option<fn() -> u64>,
    /// See [`Saving::history_update`].
    history_cleared: bool,
    /// Identity of the gesture currently open in [`Self::history`], cleared
    /// atomically by every method that finishes, cancels, or replaces the gesture.
    current_gesture: Option<GestureId>,
    /// A save began while a gesture was held, so what it wrote holds the
    /// gesture as a step: cancelling the gesture must replace that History
    /// even when none is left ([`Self::cancel_gesture`]).
    gesture_saved: bool,
    /// The edit had nothing to save when the current gesture began, and
    /// nothing else has dirtied or saved it since, so cancelling the gesture
    /// leaves it clean ([`Self::cancel_gesture`]).
    gesture_from_clean: bool,
}
impl Default for EditSession {
    fn default() -> Self {
        Self {
            id: next_session(),
            recipe: Recipe::default(),
            history: History::default(),
            save: SaveState::default(),
            frame_open: false,
            undo_log: None,
            history_cleared: false,
            current_gesture: None,
            gesture_saved: false,
            gesture_from_clean: false,
        }
    }
}
/// A new mask identity given by session `session`.
fn next_mask_id(session: u64) -> MaskId {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let n = std::num::NonZeroU64::new(n).expect("a mask identity past u64::MAX");
    MaskId::new(session, n)
}
/// Takes from `masks` every identity session `session` didn't give: one an
/// earlier opening of the photo gave (the program's undo log keeps those),
/// or another photo's edit (a paste).
fn forget_foreign(masks: &mut [MaskGroup], session: u64) {
    for m in masks {
        if m.id.is_some_and(|id| id.session() != session) {
            m.id = None;
        }
    }
}
/// Gives each of `masks` without an identity of session `session`'s, and
/// each but the first of masks that share one (a copy put beside its mask),
/// one of its own.
fn identify(masks: &mut [MaskGroup], session: u64) {
    let mut seen = std::collections::HashSet::new();
    for m in masks {
        let own = m.id.filter(|id| id.session() == session);
        if !own.is_some_and(|id| seen.insert(id)) {
            let id = next_mask_id(session);
            seen.insert(id);
            m.id = Some(id);
        }
    }
}
/// Gives the masks of `states`, each the step after the one before it,
/// starting next to masks `from`, the identities of the masks they align
/// with in the state before (`mask_moves`), and new ones to the rest.
fn identify_steps<'a>(
    from: &[MaskGroup],
    states: impl Iterator<Item = &'a mut Recipe>,
    session: u64,
) {
    let mut before = from.to_vec();
    for state in states {
        forget_foreign(&mut state.masks, session);
        mask_moves::inherit(&before, &mut state.masks, Source::History);
        identify(&mut state.masks, session);
        before.clone_from(&state.masks);
    }
}
/// A new session identity, unique in the process.
fn next_session() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
impl EditSession {
    /// A session whose History keeps each change it records for the
    /// program's own undo log, to be taken with [`Self::take_recorded`] and
    /// numbered by `clock`, which the program numbers its other commands by
    /// too. A session made by [`Default`] is its own Undo and keeps no log.
    /// Opening an edit and clearing History start a new History
    /// ([`History::id`]): a change recorded before names no state of it.
    pub fn with_undo_log(clock: fn() -> u64) -> Self {
        Self {
            history: History::logged(clock),
            undo_log: Some(clock),
            ..Self::default()
        }
    }
    /// A new session with nothing in it, keeping its changes for the same
    /// undo log as this one, if this one keeps one.
    pub fn fresh(&self) -> Self {
        match self.undo_log {
            Some(clock) => Self::with_undo_log(clock),
            None => Self::default(),
        }
    }
    /// A History with nothing in it, keeping this session's undo log if it has one.
    fn new_history(&self) -> History {
        self.undo_log.map_or_else(History::default, History::logged)
    }
    /// The settings.
    pub fn recipe(&self) -> &Recipe {
        &self.recipe
    }
    /// The settings to change in place, while an editor frame is open: the frame
    /// records the change as a History step, marks it for saving and turns on a
    /// switched-off panel it changed. Outside a frame, [`Self::change`] does that.
    pub fn recipe_mut(&mut self) -> &mut Recipe {
        debug_assert!(
            self.frame_open,
            "the settings change in place only inside an editor frame; use change()"
        );
        &mut self.recipe
    }
    /// The settings, for a test to set up the photo it then edits; records
    /// nothing.
    #[cfg(any(test, feature = "test-support"))]
    pub fn setup_mut(&mut self) -> &mut Recipe {
        &mut self.recipe
    }
    /// Changes the settings outside an editor frame (a command, a preset, a result
    /// computed off the UI thread) as one History step, `step` or one named for what
    /// changed, to be saved. Returns what `edit` returns.
    pub fn change<T>(&mut self, step: Option<Step>, edit: impl FnOnce(&mut Recipe) -> T) -> T {
        debug_assert!(
            !self.frame_open,
            "inside an editor frame, change the settings in place; the frame records them"
        );
        self.identify_masks();
        let before = self.recipe.clone();
        let out = edit(&mut self.recipe);
        self.identify_masks();
        // A change that changed nothing is no step, and names none.
        if self.recipe != before {
            self.record_change(before, step);
        }
        out
    }
    /// Clears gesture span metadata atomically whenever a gesture finishes,
    /// cancels, or is discarded.
    fn clear_gesture_meta(&mut self) {
        self.current_gesture = None;
        self.gesture_saved = false;
        self.gesture_from_clean = false;
    }
    /// Identity of the gesture currently open in this session, if any.
    pub fn current_gesture(&self) -> Option<GestureId> {
        self.current_gesture
    }
    /// Applies an incremental change belonging to gesture `id` outside an
    /// editor frame.
    ///
    /// If a different gesture is currently open (`current_gesture != Some(id)`),
    /// that earlier gesture finishes as its own History step before `edit`
    /// begins its span. Returns `(changed, out)`.
    pub fn edit_gesture<T>(
        &mut self,
        id: GestureId,
        step: Option<Step>,
        edit: impl FnOnce(&mut Recipe) -> T,
    ) -> (bool, T) {
        debug_assert!(
            !self.frame_open,
            "edit_gesture runs outside an editor frame"
        );
        self.identify_masks();
        let before = self.recipe.clone();
        let out = edit(&mut self.recipe);
        self.identify_masks();
        if self.recipe == before {
            return (false, out);
        }
        if self.current_gesture != Some(id) && self.history.in_gesture() {
            self.history.finish_gesture(&before);
            self.clear_gesture_meta();
        }
        model::edit::turn_on_edited_panel(&before, &mut self.recipe);
        if let Some(step) = step {
            self.history.label(step);
        }
        let was_in_gesture = self.history.in_gesture();
        let was_clean = !self.save.needs_save() && !self.save.is_protected();
        self.history.edit_gesture(before);
        self.current_gesture = Some(id);
        if !was_in_gesture {
            self.gesture_from_clean = was_clean;
        }
        self.save.mark_changed();
        (true, out)
    }
    /// Sets the settings as a whole to `recipe` as part of an ongoing gesture
    /// `id` (for example dragging the Preset Amount slider) outside an editor
    /// frame. Returns whether the settings changed.
    pub fn replace_gesture(&mut self, id: GestureId, recipe: Recipe, step: Option<Step>) -> bool {
        debug_assert!(
            !self.frame_open,
            "replace_gesture runs outside an editor frame"
        );
        if recipe == self.recipe {
            return false;
        }
        if self.current_gesture != Some(id) && self.history.in_gesture() {
            self.finish_gesture();
        }
        let before = self.set_whole(Source::Elsewhere, |s| {
            std::mem::replace(&mut s.recipe, recipe)
        });
        model::edit::turn_on_edited_panel(&before, &mut self.recipe);
        if let Some(step) = step {
            self.history.label(step);
        }
        let was_in_gesture = self.history.in_gesture();
        let was_clean = !self.save.needs_save() && !self.save.is_protected();
        self.history.edit_gesture(before);
        self.current_gesture = Some(id);
        if !was_in_gesture {
            self.gesture_from_clean = was_clean;
        }
        self.save.mark_changed();
        true
    }
    /// Settles `recipe` as where the edit starts, when it arrives after the
    /// photo opened (its Lightroom settings, once its profiles are known): no
    /// change of the user's, so nothing to save. A protected edit stays so.
    pub fn settle_start(&mut self, recipe: Recipe) {
        self.history.cancel_gesture();
        self.clear_gesture_meta();
        self.set_whole(Source::Elsewhere, |s| s.recipe = recipe);
        self.save.settled();
    }
    /// Forgets that the edit has changes not yet saved, as it is closed or
    /// opened again without them: the settings and History stay as they are.
    /// A protected edit stays so.
    pub fn forget_unsaved_changes(&mut self) {
        self.save.settled();
    }
    /// Tries a failed save again at once, as after its file was found again.
    pub fn retry_save_now(&mut self) {
        self.save.retry_now();
    }
    /// Stores what was analysed from the photo (Upright's corrections, Auto
    /// Straighten's angle) in the settings and in every state History keeps,
    /// with `store`, which is told whether the recipe it is given is the one
    /// shown and returns whether it stored anything there. It is part of the
    /// photo, not an edit: no History step, but saved.
    pub fn store_analysis(&mut self, mut store: impl FnMut(&mut Recipe, bool) -> bool) {
        let mut stored = store(&mut self.recipe, true);
        for state in self.history.states_mut() {
            stored |= store(state, false);
        }
        if stored {
            self.gesture_from_clean = false;
            self.save.mark_changed();
        }
    }
    /// Sets the settings to `recipe`, recording nothing, for a test to set up
    /// the photo it then edits. Returns the settings it replaced.
    #[cfg(any(test, feature = "test-support"))]
    pub fn replace(&mut self, recipe: Recipe) -> Recipe {
        self.history.cancel_gesture();
        self.clear_gesture_meta();
        self.set_whole(Source::Elsewhere, |s| {
            std::mem::replace(&mut s.recipe, recipe)
        })
    }
    /// Sets the settings as a whole to `recipe` (a preset, a paste, Reset, a
    /// snapshot, Before's settings) as one History step, `step` or one named for
    /// what changed, to be saved, with a change of masks counted; inside an
    /// editor frame, the frame records it as it ends, with whatever else it
    /// changed. Settings already `recipe` are no step, and leave no name for the
    /// next one. Returns whether they changed.
    ///
    /// What the photo must be measured for afterwards (Upright's corrections,
    /// Auto Straighten's angle) is stored with [`Self::store_analysis`] once
    /// this returns: it is part of the photo, not of the step.
    pub fn replace_as_step(&mut self, recipe: Recipe, step: Option<Step>) -> bool {
        if recipe == self.recipe {
            return false;
        }
        let before = self.set_whole(Source::Elsewhere, |s| {
            std::mem::replace(&mut s.recipe, recipe)
        });
        if self.frame_open {
            if let Some(step) = step {
                self.history.label(step);
            }
        } else {
            self.record_change(before, step);
        }
        true
    }
    /// The identity of mask `index` ([`MaskId`]), or `None` when there is no
    /// such mask. It names the mask while this photo is edited, wherever
    /// Undo, Redo, History or edits put it, whatever its name and components
    /// become: History keeps it with the mask's every state. A mask made or
    /// read since the session last gave identities is given one now.
    pub fn mask_id(&mut self, index: usize) -> Option<MaskId> {
        self.identify_masks();
        self.recipe.masks.get(index)?.id
    }
    /// Where the mask with identity `id` is among the masks now, or `None`
    /// once it is gone: deleted, undone away, replaced by settings set as a
    /// whole that don't hold it, or never one of this photo's edit.
    pub fn mask_index(&self, id: MaskId) -> Option<usize> {
        self.recipe.masks.iter().position(|m| m.id == Some(id))
    }
    /// Gives the masks without an identity of this session's one, as
    /// [`identify`] does.
    fn identify_masks(&mut self) {
        identify(&mut self.recipe.masks, self.id);
    }
    /// Sets the settings as a whole with `set`, from `source`. Masks it
    /// brings that have no identity of this session's (read from a saved
    /// History, a preset or a stored snapshot, copied from another photo, or
    /// kept by the program's undo log from an earlier opening) take the
    /// identity of the mask they replace, where `mask_moves` finds one, or
    /// else a new one; masks that have one keep it.
    fn set_whole<T>(&mut self, source: Source, set: impl FnOnce(&mut Self) -> T) -> T {
        let masks = self.recipe.masks.clone();
        let out = set(self);
        forget_foreign(&mut self.recipe.masks, self.id);
        mask_moves::inherit(&masks, &mut self.recipe.masks, source);
        self.identify_masks();
        out
    }
    /// Ends a gesture still held (a drag, a wheel scroll), as one History step.
    pub fn finish_gesture(&mut self) {
        // What the gesture changed was marked for saving as it changed: once
        // saved meanwhile, its step is in what was written.
        self.history.finish_gesture(&self.recipe);
        self.clear_gesture_meta();
    }
    /// Ends the active gesture if and only if its identity is `id`. Returns
    /// whether a matching gesture was finished.
    pub fn finish_gesture_if(&mut self, id: GestureId) -> bool {
        if self.current_gesture != Some(id) {
            return false;
        }
        self.finish_gesture();
        true
    }
    /// Starts saving the edit, returning what to write: the settings and the
    /// History, a gesture still held saved as the step it will become, and the
    /// ticket that finishes it. `None` when nothing needs saving. A save begun
    /// over one in flight replaces it: only the newer one's result counts.
    #[must_use = "a save begun is finished with its ticket, or the edit stays to be saved"]
    pub fn begin_save(&mut self) -> Option<Saving> {
        if !self.save.needs_save() {
            return None;
        }
        if self.history.in_gesture() {
            self.gesture_saved = true;
            self.gesture_from_clean = false;
        }
        Some(Saving {
            recipe: self.recipe.clone(),
            history: self.history.saved(&self.recipe),
            ticket: self.save.saving(),
            history_cleared: self.history_cleared,
        })
    }
    /// Records how save `ticket` ended: written with nothing changed since it
    /// began, the edit needs no saving; failed, it still does, and the error is
    /// kept. Returns false when the result no longer applies: the edit was
    /// opened again, its changes forgotten or another save begun meanwhile.
    pub fn finish_save(&mut self, ticket: SaveTicket, result: Result<(), String>) -> bool {
        self.save.finished(ticket, result)
    }
    /// Fails a save that can't start, as when the photo's file couldn't be
    /// identified when it opened, with `error`, without taking a snapshot.
    /// Returns false when there was nothing to save.
    pub fn fail_save(&mut self, error: String) -> bool {
        if !self.save.needs_save() {
            return false;
        }
        self.gesture_from_clean = false;
        self.save.failed(error);
        true
    }
    /// Whether autosave may write the edit now: it changed, has settled (or a
    /// failed save's wait is over), and no gesture is still changing it.
    pub fn autosave_due(&self) -> bool {
        self.save.ready() && !self.history.in_gesture()
    }
    /// [`Self::autosave_due`] evaluated at `now`.
    pub fn autosave_due_at(&self, now: std::time::Instant) -> bool {
        self.save.ready_at(now) && !self.history.in_gesture()
    }
    /// Cancels the active gesture if and only if its identity is `id`. Returns
    /// whether the settings changed.
    pub fn cancel_gesture_id(&mut self, id: GestureId) -> bool {
        if self.current_gesture != Some(id) {
            return false;
        }
        self.cancel_gesture()
    }
    /// Abandons the gesture under way, as Escape during a slider drag does: the
    /// settings go back to where it began, including whatever else the change
    /// set (a panel turned on, white balance made Custom), and History records
    /// nothing. Call it after the frame's [`Self::finish`]. Returns whether the
    /// settings changed.
    ///
    /// A gesture [`Self::finish_gesture`] ended part-way (Undo, an Auto result
    /// or a command during the drag) is a recorded step up to there: only the
    /// rest is cancelled, since taking that step back would pull it from under
    /// the one recorded after it.
    pub fn cancel_gesture(&mut self) -> bool {
        let Some(before) = self.history.cancel_gesture() else {
            self.clear_gesture_meta();
            return false;
        };
        self.current_gesture = None;
        let from_clean = std::mem::take(&mut self.gesture_from_clean);
        // A save made while it was held wrote it as a step, which the next
        // save must take away even if it leaves no History.
        let saved = std::mem::take(&mut self.gesture_saved);
        if saved {
            self.history_cleared = true;
            self.save.mark_changed();
        }
        let changed = before != self.recipe;
        if changed {
            self.recipe = before;
        }
        if from_clean && !saved {
            self.save.settled();
        } else if changed {
            self.save.mark_changed();
        }
        changed
    }
    /// Ends a gesture still held as the settings were when `frame` began, as one
    /// History step: what changes later in the frame is a step of its own.
    pub fn finish_gesture_before(&mut self, frame: &Frame) {
        self.history.finish_gesture(frame.before());
        self.clear_gesture_meta();
    }
    /// Names the next History step `step`, for an edit whose own name would say
    /// less (a preset, a menu choice).
    pub fn name_next_step(&mut self, step: Step) {
        self.history.label(step);
    }
    /// The changes History recorded since the last call, for the program's
    /// undo log; none when the session keeps none ([`Self::with_undo_log`]).
    pub fn take_recorded(&mut self) -> Vec<history::Recorded> {
        self.history.take_recorded()
    }
    /// Starts over with the edit a photo opens with, its History and nothing to
    /// save. When saving it would lose what is stored, it is protected instead,
    /// and the reason returned: the edit or its History can't be read, or a
    /// mask's raster or an AI Remove spot's patch is missing or the wrong size.
    pub fn open(&mut self, opening: Opening) -> Option<String> {
        let Opening { recipe, stored } = opening;
        self.id = next_session();
        self.frame_open = false;
        // Identities of this opening's own: none a mask had elsewhere, nor
        // one taken from the masks of the photo edited before.
        self.recipe = recipe;
        self.identify_masks();
        self.history = self.new_history();
        self.history_cleared = false;
        self.clear_gesture_meta();
        self.save = SaveState::Clean;
        let protect = match stored {
            Stored::Nothing => None,
            Stored::Unreadable(why) => Some(why),
            Stored::Edit(history) => {
                let unreadable = match history.readable() {
                    Ok(None) => None,
                    Ok(Some(saved)) => {
                        self.history = self.new_history().with_saved(saved, &self.recipe);
                        self.identify_history();
                        None
                    }
                    Err(why) => Some(format!("{why}; edit protected")),
                };
                // Read from where they are stored now, not decoded: that waits for the
                // first render, off this thread. A missing or damaged one leaves
                // the edit and its History as they are, but protected.
                self.rasters_missing().or(unreadable)
            }
        };
        if let Some(why) = &protect {
            self.save.protect(why.clone());
        }
        protect
    }
    /// Gives the masks of every state of a History read back with the edit,
    /// which saves no identities, theirs: step by step outward from the
    /// settings shown, each mask taking the identity of the one it aligns
    /// with in the state next to it (`mask_moves`). So Undo, Redo and History
    /// clicks through it, however far, need no alignment of their own.
    fn identify_history(&mut self) {
        let (before, after) = self.history.neighbours_mut();
        identify_steps(&self.recipe.masks, before, self.id);
        identify_steps(&self.recipe.masks, after, self.id);
    }
    /// Why a mask's raster or an AI Remove spot's patch the settings name can't
    /// be had as they describe it, if one can't.
    fn rasters_missing(&self) -> Option<String> {
        use rawmakase_model::storage::mask_assets;
        let r = &self.recipe;
        mask_assets::ensure_shaped(model::masks::bitmap_refs(&r.masks))
            .and_then(|()| {
                mask_assets::ensure_patches(
                    r.retouch
                        .iter()
                        .filter_map(|op| op.patch.as_ref())
                        .map(|p| (p.id.as_str(), p.width, p.height)),
                )
            })
            .err()
            .map(|e| e.to_string())
    }
    /// Returns the settings to `target`, the state History has at `at`, as the step
    /// `step` (Undo of a catalog command, say), to be saved when that moved the
    /// settings or History: a state whose settings equal the ones shown is
    /// another History, and History's own state may hold what was analysed
    /// since the log's copy was taken.
    pub fn restore(&mut self, at: history::Mark, target: &Recipe, step: Step) {
        self.finish_gesture();
        let (before, mark) = (self.recipe.clone(), self.history.mark());
        self.set_whole(Source::History, |s| {
            s.history.restore(at, target, &mut s.recipe, step)
        });
        if self.recipe != before || self.history.mark() != mark {
            self.save.mark_changed();
        }
    }
    /// Sets the settings to `target` as History step `step`, to be saved.
    pub fn set(&mut self, target: &Recipe, step: Step) {
        self.finish_gesture();
        let changed = self.recipe != *target;
        // The program's Undo of a step of the photo's own, which History no
        // longer has (cleared, or the photo opened again).
        self.set_whole(Source::History, |s| {
            s.history.set(target, &mut s.recipe, step)
        });
        if changed {
            self.save.mark_changed();
        }
    }
    /// The History of how the settings came to be.
    pub fn history(&self) -> &History {
        &self.history
    }
    /// The History, for a test to step through it directly.
    #[cfg(any(test, feature = "test-support"))]
    pub fn history_mut(&mut self) -> &mut History {
        &mut self.history
    }
    /// Undoes the latest History step, to be saved; a gesture still held ends
    /// as its step first. Returns whether there was one to undo.
    pub fn undo(&mut self) -> bool {
        self.finish_gesture();
        let moved = self.set_whole(Source::History, |s| s.history.undo(&mut s.recipe));
        if moved {
            self.save.mark_changed();
        }
        moved
    }
    /// Redoes the step undone last, to be saved; a gesture still held ends as
    /// its step first, which leaves nothing to redo. Returns whether there was
    /// one.
    pub fn redo(&mut self) -> bool {
        self.finish_gesture();
        let moved = self.set_whole(Source::History, |s| s.history.redo(&mut s.recipe));
        if moved {
            self.save.mark_changed();
        }
        moved
    }
    /// Shows History state `to`, as a History click does, to be saved: a
    /// listed step's ([`history::Row::at`]) or the one before them
    /// ([`History::start`]). A gesture still held ends as its step first, and
    /// `to` still names the same state when that step drops the oldest. A state
    /// History no longer has is not shown: steps undone that a later edit
    /// replaced, or the start once the step after it was dropped. Returns
    /// whether the settings or History moved.
    pub fn jump(&mut self, to: history::Mark) -> bool {
        self.finish_gesture();
        let moved = self.set_whole(Source::History, |s| s.history.jump(to, &mut s.recipe));
        if moved {
            self.save.mark_changed();
        }
        moved
    }
    /// Empties History, keeping the settings as they are, to be saved: the
    /// History stored with the edit is replaced by none
    /// ([`Saving::history_update`]). A gesture still held ends first and goes
    /// with the rest; inside an editor frame, the frame's change is where the
    /// emptied History starts, as with Undo, unless History was empty already.
    /// A protected edit stays so. Returns whether there was anything to clear.
    ///
    /// With a program's undo log ([`Self::with_undo_log`]), History becomes a
    /// new one ([`History::id`]), and the changes it recorded and the program
    /// hasn't taken are dropped: marks from before name no state of it.
    pub fn clear_history(&mut self) -> bool {
        self.finish_gesture();
        let (steps, _) = self.history.steps();
        if steps.is_empty() {
            return false;
        }
        self.history = self.new_history();
        if self.frame_open {
            self.history.replay();
        }
        self.history_cleared = true;
        self.save.mark_changed();
        true
    }
    /// Whether the settings still need saving, and why not if they can't be.
    pub fn save_state(&self) -> &SaveState {
        &self.save
    }
    /// The save state, for a test to set up the state it starts from.
    #[cfg(any(test, feature = "test-support"))]
    pub fn save_state_mut(&mut self) -> &mut SaveState {
        &mut self.save
    }
    /// Records the change from `before` to the current settings, which a test
    /// set up, as one History step, as [`Self::change`] does.
    #[cfg(any(test, feature = "test-support"))]
    pub fn commit(&mut self, before: Recipe, step: Option<Step>) -> bool {
        self.record_change(before, step)
    }
    /// Records the change from `before` to the current settings as one History
    /// step, named `step` or for what changed, to be saved. Returns whether the
    /// settings changed.
    fn record_change(&mut self, before: Recipe, step: Option<Step>) -> bool {
        debug_assert!(!self.frame_open, "an editor frame records its own changes");
        // A gesture still held is a step of its own, up to where this began.
        self.history.finish_gesture(&before);
        self.clear_gesture_meta();
        model::edit::turn_on_edited_panel(&before, &mut self.recipe);
        if let Some(step) = step {
            self.history.label(step);
        }
        let changed = self.history.record(before, &self.recipe);
        if changed {
            self.save.mark_changed();
        }
        changed
    }
    /// Puts the settings back to `before` after a control changed them in place only
    /// to show how the photo would look, within the open frame. Returns the settings
    /// as it left them, for the preview, or `None` if it changed nothing: the frame
    /// then records no edit.
    pub fn take_peek(&mut self, before: Recipe) -> Option<Recipe> {
        debug_assert!(self.frame_open, "a peek is part of an editor frame");
        let peeked = std::mem::replace(&mut self.recipe, before);
        (peeked != self.recipe).then_some(peeked)
    }
    /// Starts a frame of the editor, which may edit the settings.
    pub fn begin(&mut self) -> Frame {
        debug_assert!(!self.frame_open, "edit frames cannot overlap");
        self.identify_masks();
        self.frame_open = true;
        self.history.begin_frame();
        Frame {
            session: self.id,
            before: self.recipe.clone(),
        }
    }
    /// Whether `frame` was begun on this session, as the photo opened now: one
    /// begun before another photo opened (or this one opened again) is not.
    pub fn owns(&self, frame: &Frame) -> bool {
        frame.session == self.id
    }
    /// Ends `frame`: an edit made while a `gesture` is held is recorded once it is
    /// released, as one step; Undo and History clicks are not recorded again. An
    /// edit that changed only a switched-off panel turns it on. A frame of
    /// another session records nothing.
    pub fn finish(&mut self, frame: Frame, gesture: Gesture) -> FrameOutcome {
        if !self.owns(&frame) {
            return FrameOutcome::Unchanged;
        }
        self.frame_open = false;
        // Masks the frame made take their identities before History keeps
        // them.
        self.identify_masks();
        if !self.history.is_replaying() {
            model::edit::turn_on_edited_panel(&frame.before, &mut self.recipe);
        }
        let was_in_gesture = self.history.in_gesture();
        let was_clean = !self.save.needs_save() && !self.save.is_protected();
        let held = gesture == Gesture::Held;
        let observed = self.history.observe(frame.before, &self.recipe, held);
        if !was_in_gesture && self.history.in_gesture() {
            self.current_gesture = Some(GestureId::IN_FRAME_POINTER);
            self.gesture_from_clean = was_clean;
        } else if !self.history.in_gesture() {
            self.clear_gesture_meta();
        }
        if observed {
            self.save.mark_changed();
            FrameOutcome::Edited
        } else {
            FrameOutcome::Unchanged
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edited() -> Recipe {
        Recipe {
            exposure: 1.,
            ..Recipe::default()
        }
    }

    #[test]
    fn only_a_session_with_an_undo_log_keeps_its_changes_numbered() {
        let mut own = EditSession::default();
        own.change(None, |r| r.contrast = 10.);
        assert!(own.undo());
        assert!(own.take_recorded().is_empty());

        fn clock() -> u64 {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(100);
            NEXT.fetch_add(1, Ordering::Relaxed)
        }
        let mut logged = EditSession::with_undo_log(clock);
        logged.change(None, |r| r.contrast = 10.);
        assert!(logged.jump(logged.history().start()));
        let recorded = logged.take_recorded();
        assert_eq!(recorded.len(), 2);
        assert!(recorded[0].sequence < recorded[1].sequence);
        assert!(!recorded[0].click && recorded[1].click);
        // Opened again, the session still keeps its log.
        logged.open(Opening {
            recipe: edited(),
            stored: Stored::Nothing,
        });
        logged.change(None, |r| r.contrast = 5.);
        assert_eq!(logged.take_recorded().len(), 1);
    }

    #[test]
    fn a_stored_edit_opens_with_its_history_and_nothing_to_save() {
        let mut session = EditSession::default();
        session.change(None, |r| r.contrast = 10.);
        let saved = model::saved_history::SavedHistory {
            origin: Recipe::default(),
            steps: vec![model::saved_history::SavedStep {
                name: "Exposure".into(),
                value: "+1.00".into(),
                recipe: edited(),
            }],
            applied: 1,
        };
        let protected = session.open(Opening {
            recipe: edited(),
            stored: Stored::Edit(StoredHistory::Saved(Box::new(saved))),
        });
        assert_eq!(protected, None);
        assert_eq!(*session.recipe(), edited());
        let (steps, applied) = session.history().steps();
        assert_eq!(
            (steps.len(), steps[0].name.as_str(), applied),
            (1, "Exposure", 1)
        );
        assert!(!session.save_state().needs_save());
        assert!(!session.save_state().is_protected());
    }

    #[test]
    fn opening_protects_what_saving_would_lose() {
        let bitmap = |r: &mut Recipe| {
            r.masks.push(model::masks::MaskGroup {
                components: vec![model::masks::MaskComponent::new(
                    model::masks::MaskShape::Bitmap(model::masks::BitmapMask {
                        id: "never-stored".into(),
                        width: 4,
                        height: 4,
                        sampling: model::masks::BITMAP_SAMPLING,
                        source: None,
                    }),
                )],
                ..Default::default()
            })
        };
        let patch = |r: &mut Recipe| {
            r.retouch.push(model::retouch::RetouchOp {
                mode: model::retouch::RetouchMode::Heal,
                shape: model::retouch::RetouchShape::Spot {
                    center: [0.5, 0.5],
                    radius: 0.01,
                },
                feather: 0.5,
                opacity: 1.,
                offset: [0.02, 0.],
                patch: Some(model::retouch::RetouchPatch {
                    id: "never-stored".into(),
                    width: 4,
                    height: 4,
                    rect: [0., 0., 0.1, 0.1],
                    generator: "test/remove".into(),
                    model: "test".into(),
                    ai_denoise: false,
                    summary: None,
                }),
            });
        };
        let with = |f: &dyn Fn(&mut Recipe)| {
            let mut r = edited();
            f(&mut r);
            r
        };
        let cases = [
            (edited(), Stored::Unreadable("damaged".into()), "damaged"),
            (
                edited(),
                Stored::Edit(StoredHistory::Newer),
                "Its History is from a newer release; edit protected",
            ),
            (
                edited(),
                Stored::Edit(StoredHistory::Unreadable("damaged".into())),
                "Its History can't be read (damaged); edit protected",
            ),
            (with(&bitmap), Stored::Edit(StoredHistory::None), ""),
            (with(&patch), Stored::Edit(StoredHistory::None), ""),
        ];
        for (recipe, stored, reason) in cases {
            let mut session = EditSession::default();
            let protected = session.open(Opening { recipe, stored }).expect("protected");
            if !reason.is_empty() {
                assert_eq!(protected, reason);
            }
            // What was stored is shown, and never saved over.
            assert_eq!(session.recipe().exposure, 1.);
            assert!(session.save_state().is_protected());
            session.change(None, |r| r.exposure = 2.);
            assert!(!session.save_state().needs_save());
        }
    }

    #[test]
    fn opening_a_photo_with_no_edit_starts_its_history_over() {
        let mut session = EditSession::default();
        session.change(None, |r| r.exposure = 2.);
        assert_eq!(
            session.open(Opening {
                recipe: Recipe::default(),
                stored: Stored::Nothing,
            }),
            None
        );
        assert_eq!(session.history().steps().0.len(), 0);
        assert!(!session.save_state().needs_save());
    }

    fn brush(name: &str) -> MaskGroup {
        MaskGroup {
            name: name.into(),
            components: vec![model::masks::MaskComponent::new(
                model::masks::MaskShape::Brush { strokes: vec![] },
            )],
            ..Default::default()
        }
    }

    #[test]
    fn a_mask_keeps_its_identity_through_history_and_its_edits() {
        let mut session = EditSession::default();
        session.change(None, |r| r.masks = vec![brush("A"), brush("B"), brush("C")]);
        let b = session.mask_id(1).expect("B");
        assert_ne!(session.mask_id(0), Some(b));
        session.change(None, |r| {
            r.masks.remove(0);
        });
        assert_eq!(session.mask_index(b), Some(0));
        assert!(session.undo());
        assert_eq!(session.mask_index(b), Some(1), "after A, put back");
        // Renamed and given another component in one step.
        session.change(None, |r| {
            r.masks[1].name = "Sky".into();
            let c = r.masks[2].components[0].clone();
            r.masks[1].components.push(c);
        });
        assert_eq!(session.mask_index(b), Some(1));
        assert!(session.undo());
        assert_eq!(session.mask_index(b), Some(1), "undone");
        assert!(session.redo());
        assert_eq!(session.mask_index(b), Some(1), "redone");
        // A History click back over every step, and forward again.
        let steps = session.history().steps().0.len();
        assert!(session.jump(session.history().start()));
        assert_eq!(session.mask_index(b), None, "before it was made");
        assert!(session.jump(session.history().steps().0[steps - 1].at()));
        assert_eq!(session.recipe().masks[1].name, "Sky");
        assert_eq!(session.mask_index(b), Some(1));
        // A copy put beside it is another mask.
        session.change(None, |r| {
            let copy = r.masks[1].clone();
            r.masks.insert(2, copy);
        });
        let copy = session.mask_id(2).expect("the copy");
        assert_ne!(copy, b);
        assert_eq!(session.mask_index(b), Some(1));
        // Another photo opened, even with the same masks, holds none of them.
        let same = session.recipe().clone();
        session.open(Opening {
            recipe: same,
            stored: Stored::Nothing,
        });
        assert_eq!(session.mask_index(b), None);
        assert_eq!(session.mask_index(copy), None);
    }

    /// The program's Undo of a step made before the photo was opened again
    /// sets the undo log's copy, which holds the earlier opening's
    /// identities: only this session's count, so the masks keep theirs.
    #[test]
    fn identities_of_an_earlier_opening_are_not_this_sessions() {
        let mut session = EditSession::default();
        session.open(Opening {
            recipe: Recipe {
                masks: vec![brush("A"), brush("B")],
                ..Recipe::default()
            },
            stored: Stored::Nothing,
        });
        let before = session.recipe().clone();
        session.change(None, |r| r.masks[1].adjust.exposure = 1.);
        let after = session.recipe().clone();
        session.open(Opening {
            recipe: after,
            stored: Stored::Nothing,
        });
        let (a, b) = (session.mask_id(0).unwrap(), session.mask_id(1).unwrap());
        session.set(&before, Step::new("Undo", ""));
        assert_eq!(session.recipe().masks[1].adjust.exposure, 0.);
        assert_eq!(session.mask_index(a), Some(0), "A, untouched by the step");
        assert_eq!(session.mask_index(b), Some(1), "B, one slider apart");
        // Nor do settings from elsewhere bring another session's identities
        // over this one's masks.
        let mut other = EditSession::default();
        other.change(None, |r| r.masks = vec![brush("D"), brush("E")]);
        let mut pasted = other.recipe().clone();
        pasted.masks[1] = session.recipe().masks[1].clone();
        pasted.masks[1].id = other.recipe().masks[1].id;
        assert!(session.replace_as_step(pasted, None));
        assert_eq!(session.mask_index(a), None, "A replaced by D");
        assert_eq!(session.mask_index(b), Some(1), "B, equal");
        let d = session.recipe().masks[0].id;
        assert_ne!(d, other.recipe().masks[0].id, "D has one of its own");
    }

    /// A History read back with the edit has its identities given once, step
    /// by step, when the photo opens: a History click to the start and back
    /// leaves every Undo and Redo between keeping the masks.
    #[test]
    fn a_history_read_back_keeps_identities_through_a_history_click() {
        let s0 = Recipe {
            masks: vec![brush("A"), brush("B")],
            ..Recipe::default()
        };
        let mut s1 = s0.clone();
        s1.masks[0].adjust.exposure = 1.;
        let mut s2 = s1.clone();
        s2.masks[1].adjust.exposure = 1.;
        let mut s3 = s2.clone();
        s3.masks.push(brush("C"));
        let step = |r: &Recipe| model::saved_history::SavedStep {
            name: "Mask".into(),
            value: String::new(),
            recipe: r.clone(),
        };
        let saved = model::saved_history::SavedHistory {
            origin: s0,
            steps: vec![step(&s1), step(&s2), step(&s3)],
            applied: 3,
        };
        let mut session = EditSession::default();
        session.open(Opening {
            recipe: s3,
            stored: Stored::Edit(StoredHistory::Saved(Box::new(saved))),
        });
        let ids = |s: &EditSession| [0, 1, 2].map(|i| s.recipe().masks.get(i).and_then(|m| m.id));
        let [a, b, c] = ids(&session).map(Option::unwrap);
        assert!(session.jump(session.history().start()));
        assert_eq!(
            (session.mask_index(a), session.mask_index(b)),
            (Some(0), Some(1))
        );
        assert!(session.redo() && session.redo() && session.redo());
        assert_eq!(
            ids(&session),
            [Some(a), Some(b), Some(c)],
            "back where it opened"
        );
        assert!(session.undo());
        assert_eq!(
            (session.mask_index(a), session.mask_index(b)),
            (Some(0), Some(1))
        );
        assert!(session.undo() && session.undo());
        assert_eq!(
            (session.mask_index(a), session.mask_index(b)),
            (Some(0), Some(1))
        );
        assert!(session.jump(session.history().steps().0[2].at()));
        assert_eq!(
            ids(&session),
            [Some(a), Some(b), Some(c)],
            "a click there and back"
        );
    }

    #[test]
    fn masks_read_without_identities_take_those_of_the_masks_they_replace() {
        // A History read back with the edit: its states' masks have none.
        let origin = Recipe {
            masks: vec![brush("A"), brush("B")],
            ..Recipe::default()
        };
        let mut lighter = origin.clone();
        lighter.masks[1].adjust.exposure = 1.;
        let saved = model::saved_history::SavedHistory {
            origin,
            steps: vec![model::saved_history::SavedStep {
                name: "Mask".into(),
                value: String::new(),
                recipe: lighter.clone(),
            }],
            applied: 1,
        };
        let mut session = EditSession::default();
        session.open(Opening {
            recipe: lighter,
            stored: Stored::Edit(StoredHistory::Saved(Box::new(saved))),
        });
        let (a, b) = (session.mask_id(0).unwrap(), session.mask_id(1).unwrap());
        assert!(session.undo());
        assert_eq!(session.recipe().masks[1].adjust.exposure, 0.);
        assert_eq!(session.mask_index(b), Some(1), "B, one change apart");
        // Settings from elsewhere: an equal mask keeps its identity, another
        // is a mask of their own.
        let mut preset = session.recipe().clone();
        for mask in &mut preset.masks {
            mask.id = None;
        }
        preset.masks[1].amount = 0.5;
        assert!(session.replace_as_step(preset, None));
        assert_eq!(session.mask_index(a), Some(0));
        assert_eq!(session.mask_index(b), None);
        assert!(session.mask_id(1).is_some());
    }

    #[test]
    fn undo_and_redo_are_saved_and_end_a_held_gesture_first() {
        let mut session = EditSession::default();
        session.change(None, |r| r.exposure = 1.);
        let frame = session.begin();
        session.recipe_mut().exposure = 2.;
        session.finish(frame, Gesture::Held);
        session.save_state_mut().saved();
        // The drag is a step of its own, and Undo takes it back.
        assert!(session.undo());
        assert_eq!(session.recipe().exposure, 1.);
        assert!(session.save_state().needs_save());
        assert!(session.history().can_redo());
        session.save_state_mut().saved();
        assert!(session.redo());
        assert_eq!(session.recipe().exposure, 2.);
        assert!(session.save_state().needs_save());
        assert!(!session.redo());
        // Redo during a drag ends the drag as its step, which leaves nothing to
        // redo, rather than writing over it.
        assert!(session.undo());
        let frame = session.begin();
        session.recipe_mut().exposure = 0.3;
        session.finish(frame, Gesture::Held);
        assert!(!session.redo());
        assert_eq!(session.recipe().exposure, 0.3);
        assert!(session.undo());
        assert_eq!(session.recipe().exposure, 1.);
    }

    #[test]
    fn a_change_outside_a_frame_is_one_named_step_to_save() {
        let mut session = EditSession::default();
        let returned = session.change(Some(Step::new("Auto Settings", "")), |r| {
            r.exposure = 1.;
            r.exposure
        });
        assert_eq!(returned, 1.);
        assert_eq!(session.recipe().exposure, 1.);
        let (steps, applied) = session.history().steps();
        assert_eq!((steps[0].name.as_str(), applied), ("Auto Settings", 1));
        assert!(session.save_state().needs_save());
        assert!(session.undo());
        assert_eq!(session.recipe().exposure, 0.);
    }

    /// Switching the file's own lens correction off is one "Lens Corrections" step
    /// to save, and Undo and Redo move it with the rest of the settings (#1289).
    #[test]
    fn switching_the_files_lens_correction_is_a_lens_corrections_step() {
        let mut session = EditSession::default();
        assert!(session.recipe().lens_file_correction);
        session.change(None, |r| r.lens_file_correction = false);
        let (steps, applied) = session.history().steps();
        assert_eq!((steps[0].name.as_str(), applied), ("Lens Corrections", 1));
        assert!(session.save_state().needs_save());
        assert!(session.undo());
        assert!(session.recipe().lens_file_correction);
        assert!(session.jump(session.history().steps().0[0].at()));
        assert!(!session.recipe().lens_file_correction);
    }

    #[test]
    fn the_settings_set_as_a_whole_are_one_step_inside_a_frame_and_outside() {
        let mut more = edited();
        more.masks.push(Default::default());
        // Outside a frame.
        let mut session = EditSession::default();
        assert!(session.replace_as_step(more.clone(), Some(Step::new("Paste Settings", ""))));
        assert!(session.recipe().masks[0].id.is_some(), "identified");
        let (steps, applied) = session.history().steps();
        assert_eq!((steps[0].name.as_str(), applied), ("Paste Settings", 1));
        assert!(session.save_state().needs_save());
        assert!(session.undo());
        assert_eq!(*session.recipe(), Recipe::default());
        // Inside one: the frame records it.
        let mut session = EditSession::default();
        let frame = session.begin();
        assert!(session.replace_as_step(more.clone(), Some(Step::new("Reset Settings", ""))));
        assert_eq!(session.history().steps().1, 0);
        session.finish(frame, Gesture::Released);
        let (steps, applied) = session.history().steps();
        assert_eq!((steps[0].name.as_str(), applied), ("Reset Settings", 1));
        assert!(session.recipe().masks[0].id.is_some(), "identified");
        assert!(session.undo());
        assert_eq!(*session.recipe(), Recipe::default());
        // The settings already as asked: no step, and no name for the next.
        assert!(!session.replace_as_step(Recipe::default(), Some(Step::new("Reset Settings", ""))));
        session.change(None, |r| r.exposure = 2.);
        assert_ne!(session.history().steps().0[0].name, "Reset Settings");
    }

    #[test]
    fn a_change_that_changes_nothing_records_and_saves_nothing() {
        let mut session = EditSession::default();
        session.change(Some(Step::new("Straighten", "Auto")), |r| r.exposure = 0.);
        assert_eq!(session.history().steps().1, 0);
        assert!(!session.save_state().needs_save());
    }

    #[test]
    fn a_frame_records_what_changed_in_it() {
        let mut session = EditSession::default();
        let frame = session.begin();
        session.recipe_mut().exposure = 1.;
        assert_eq!(
            session.finish(frame, Gesture::Released),
            FrameOutcome::Edited
        );
        assert_eq!(session.history().steps().1, 1);
        assert!(session.save_state().needs_save());
    }

    #[test]
    fn stepping_and_restoring_history_marks_the_edit_for_saving() {
        let mut session = EditSession::default();
        session.change(None, |r| r.exposure = 1.);
        session.save_state_mut().saved();
        assert!(session.jump(session.history().start()));
        assert!(session.save_state().needs_save());
        session.save_state_mut().saved();
        let target = Recipe {
            exposure: 2.,
            ..session.recipe().clone()
        };
        session.set(&target, Step::new("Undo", ""));
        assert!(session.save_state().needs_save());
        // Setting what is already there needs no save.
        session.save_state_mut().saved();
        session.set(&target, Step::new("Undo", ""));
        assert!(!session.save_state().needs_save());
    }

    #[test]
    fn an_undo_to_a_state_with_the_settings_shown_is_saved() {
        let mut session = EditSession::default();
        let start = session.history().mark();
        session.change(None, |r| r.exposure = 1.);
        session.change(None, |r| r.exposure = 0.);
        session.save_state_mut().saved();
        // Back to the first state, whose settings equal the ones shown: History
        // moved, and what is saved with it.
        session.restore(start, &Recipe::default(), Step::new("Undo", ""));
        assert_eq!(session.history().steps().1, 0);
        assert!(session.save_state().needs_save());
        // Where History already is: nothing moved, nothing to save.
        session.save_state_mut().saved();
        session.restore(start, &Recipe::default(), Step::new("Undo", ""));
        assert!(!session.save_state().needs_save());
    }

    #[test]
    fn what_was_analysed_is_saved_in_every_state_with_no_step() {
        let mut session = EditSession::default();
        session.change(None, |r| r.exposure = 1.);
        session.save_state_mut().saved();
        let mut shown = Vec::new();
        session.store_analysis(|r, is_shown| {
            shown.push(is_shown);
            r.upright.corrections = vec![[0.; 9]];
            true
        });
        assert_eq!(shown, [true, false]);
        assert_eq!(session.history().steps().1, 1);
        assert!(session.save_state().needs_save());
        assert!(session.jump(session.history().start()));
        assert_eq!(session.recipe().upright.corrections.len(), 1);
        // Nothing stored, nothing to save.
        session.save_state_mut().saved();
        session.store_analysis(|_, _| false);
        assert!(!session.save_state().needs_save());
    }

    #[test]
    fn a_start_settled_after_opening_and_forgotten_changes_leave_nothing_to_save() {
        let mut session = EditSession::default();
        session.settle_start(edited());
        assert_eq!(*session.recipe(), edited());
        assert!(!session.save_state().needs_save());
        session.change(None, |r| r.exposure = 2.);
        session.forget_unsaved_changes();
        assert!(!session.save_state().needs_save());
    }

    /// Escape during a slider drag: the settings go back to where the drag
    /// began, side effects and all, and History records nothing, not even the
    /// drag's name on the next step.
    #[test]
    fn a_cancelled_gesture_goes_back_to_where_it_began_and_records_nothing() {
        let mut session = EditSession::default();
        session.change(None, |r| r.whites = 0.1);
        let start = session.recipe().clone();
        let frame = session.begin();
        session.recipe_mut().exposure = 0.5;
        // As a slider's setting changes another (Temp sets white balance to Custom).
        session.recipe_mut().contrast = 0.2;
        session.name_next_step(Step::new("Exposure", "+0.50"));
        session.finish(frame, Gesture::Held);
        let saving = session.begin_save().unwrap();
        assert!(session.finish_save(saving.ticket, Ok(())));
        // The slider puts its own value back in the frame Escape comes in.
        let frame = session.begin();
        session.recipe_mut().exposure = 0.;
        session.finish(frame, Gesture::Held);
        assert!(session.cancel_gesture());
        assert_eq!(*session.recipe(), start);
        assert!(session.save_state().needs_save(), "saved mid-drag");
        let frame = session.begin();
        session.finish(frame, Gesture::Released);
        assert_eq!(session.history().steps().1, 1);
        session.change(None, |r| r.blacks = -0.1);
        let (steps, applied) = session.history().steps();
        assert_eq!(applied, 2);
        assert_ne!(steps[1].name, "Exposure");
        assert!(!session.cancel_gesture(), "nothing under way");
    }

    /// A save made mid-drag writes the drag as a step: cancelling it replaces
    /// that History, though none is left, so reopening doesn't bring it back.
    #[test]
    fn a_cancelled_gesture_saved_while_held_is_taken_from_the_stored_history() {
        let mut session = EditSession::default();
        let frame = session.begin();
        session.recipe_mut().exposure = 0.5;
        session.finish(frame, Gesture::Held);
        let saving = session.begin_save().unwrap();
        assert!(matches!(saving.history_update(), HistoryUpdate::Replace(h) if h.steps.len() == 1));
        assert!(session.finish_save(saving.ticket, Ok(())));
        assert!(session.cancel_gesture());
        let saving = session.begin_save().expect("the cancel is saved");
        assert!(matches!(saving.history_update(), HistoryUpdate::Replace(h) if h.steps.is_empty()));
        // A gesture that ended as a step, saved while held, leaves later
        // cancels as they were: with no save of their own, nothing to replace.
        let mut session = EditSession::default();
        let frame = session.begin();
        session.recipe_mut().exposure = 0.5;
        session.finish(frame, Gesture::Held);
        let saving = session.begin_save().unwrap();
        assert!(session.finish_save(saving.ticket, Ok(())));
        let frame = session.begin();
        session.finish(frame, Gesture::Released);
        assert!(session.undo());
        let saving = session.begin_save().unwrap();
        assert!(session.finish_save(saving.ticket, Ok(())));
        let frame = session.begin();
        session.recipe_mut().contrast = 0.2;
        session.finish(frame, Gesture::Held);
        assert!(session.cancel_gesture());
        assert!(!session.history_cleared);
        // `change()` ending a mid-drag-saved gesture clears `gesture_saved` too.
        let mut session = EditSession::default();
        let frame = session.begin();
        session.recipe_mut().exposure = 0.5;
        session.finish(frame, Gesture::Held);
        let saving = session.begin_save().unwrap();
        assert!(session.finish_save(saving.ticket, Ok(())));
        session.change(None, |r| r.blacks = -0.1);
        assert!(!session.gesture_saved);
    }

    /// Cancelling a drag on a clean edit with no mid-drag save leaves nothing
    /// to save; an earlier unsaved edit or an analysis stored mid-drag stays
    /// pending.
    #[test]
    fn a_cancelled_gesture_from_clean_leaves_nothing_to_save() {
        let mut session = EditSession::default();
        assert!(!session.save_state().needs_save());
        let frame = session.begin();
        session.recipe_mut().exposure = 0.5;
        session.finish(frame, Gesture::Held);
        let frame = session.begin();
        session.recipe_mut().exposure = 0.;
        session.finish(frame, Gesture::Held);
        assert!(!session.cancel_gesture());
        assert!(!session.save_state().needs_save());

        // Side effects restored by `cancel_gesture` also return to clean.
        let frame = session.begin();
        session.recipe_mut().exposure = 0.5;
        session.recipe_mut().contrast = 0.2;
        session.finish(frame, Gesture::Held);
        let frame = session.begin();
        session.recipe_mut().exposure = 0.;
        session.finish(frame, Gesture::Held);
        assert!(session.cancel_gesture());
        assert!(!session.save_state().needs_save());

        // An earlier unsaved edit stays pending when a later drag is cancelled.
        session.change(None, |r| r.whites = 0.1);
        assert!(session.save_state().needs_save());
        let frame = session.begin();
        session.recipe_mut().exposure = 0.5;
        session.finish(frame, Gesture::Held);
        assert!(session.cancel_gesture());
        assert!(session.save_state().needs_save());

        // Analysis stored mid-drag stays pending even when the drag is cancelled.
        session.save_state_mut().saved();
        let frame = session.begin();
        session.recipe_mut().exposure = 0.5;
        session.finish(frame, Gesture::Held);
        session.store_analysis(|r, _| {
            r.upright.corrections = vec![[0.; 9]];
            true
        });
        assert!(session.cancel_gesture());
        assert!(session.save_state().needs_save());
    }

    #[test]
    fn a_gesture_finished_outside_a_frame_is_a_step_to_save() {
        let mut session = EditSession::default();
        let frame = session.begin();
        session.recipe_mut().exposure = 1.;
        session.finish(frame, Gesture::Held);
        session.finish_gesture();
        assert_eq!(session.history().steps().1, 1);
        assert!(session.save_state().needs_save());
        // Saved while held, as the step it became: letting go leaves nothing
        // new to save.
        let frame = session.begin();
        session.recipe_mut().exposure = 2.;
        session.finish(frame, Gesture::Held);
        let saving = session.begin_save().unwrap();
        assert!(session.finish_save(saving.ticket, Ok(())));
        session.finish_gesture();
        assert_eq!(session.history().steps().1, 2);
        assert!(!session.save_state().needs_save());
    }

    /// Every operation that records a step, or moves through History, ends a
    /// gesture still held as its own step first.
    #[test]
    fn a_held_gesture_is_its_own_step_before_any_other() {
        let held = |session: &mut EditSession, exposure| {
            let frame = session.begin();
            session.recipe_mut().exposure = exposure;
            session.finish(frame, Gesture::Held);
        };
        let mut session = EditSession::default();
        session.change(None, |r| r.exposure = 1.);
        held(&mut session, 3.);
        // A result landing mid-drag: the drag, then the change.
        session.change(None, |r| r.contrast = 10.);
        assert_eq!(session.history().steps().1, 3);
        assert!(session.undo());
        assert_eq!(
            (session.recipe().exposure, session.recipe().contrast),
            (3., 0.)
        );
        // A History click mid-drag keeps the drag as a step to come back to.
        held(&mut session, 4.);
        let row = |session: &EditSession, n: usize| session.history().steps().0[n].at();
        assert!(session.jump(row(&session, 0)));
        assert!(session.jump(row(&session, 2)));
        assert_eq!(session.recipe().exposure, 4.);
        // An Undo from the shared log, and its fallback, likewise.
        let start = session.history().mark();
        held(&mut session, 5.);
        session.restore(start, &Recipe::default(), Step::new("Undo", ""));
        assert_eq!(session.recipe().exposure, 4.);
        assert!(session.jump(row(&session, 3)));
        assert_eq!(session.recipe().exposure, 5.);
        held(&mut session, 6.);
        session.set(&Recipe::default(), Step::new("Undo", ""));
        assert!(session.undo());
        assert_eq!(session.recipe().exposure, 6.);
    }

    /// At History's limit, the held gesture's step drops the oldest: a click
    /// still lands on the state of the row it was made on.
    #[test]
    fn a_click_at_the_limit_mid_drag_lands_on_its_row() {
        let full_and_held = || {
            let mut session = EditSession::default();
            for i in 1..=100 {
                session.change(None, |r| r.exposure = i as f32 / 100.);
            }
            let frame = session.begin();
            session.recipe_mut().contrast = 10.;
            session.finish(frame, Gesture::Held);
            session
        };
        // Row 50 shows the state after 50 of the 100 steps listed, whether the
        // click ends the gesture or something before it does (a resize ending).
        for ended_first in [false, true] {
            let mut session = full_and_held();
            let row = session.history().steps().0[49].at();
            if ended_first {
                session.finish_gesture();
            }
            assert!(session.jump(row));
            assert_eq!(session.recipe().exposure, 0.50, "{ended_first}");
        }
    }

    /// A row kept by a front end names its own state, not a count: once the
    /// step it lists is undone and replaced, a click on it goes nowhere,
    /// where its count now names a step of the new branch.
    #[test]
    fn a_kept_row_whose_step_was_replaced_goes_nowhere() {
        let mut session = EditSession::default();
        for exposure in [1., 2., 3.] {
            session.change(None, |r| r.exposure = exposure);
        }
        let third = session.history().steps().0[2].at();
        assert!(session.undo() && session.undo());
        for exposure in [4., 5.] {
            session.change(None, |r| r.exposure = exposure);
        }
        assert!(session.undo() && session.undo());
        assert_eq!(session.recipe().exposure, 1.);
        // The state three steps in is now the one at 5.
        assert!(!session.jump(third));
        assert_eq!(session.recipe().exposure, 1.);
        let fifth = session.history().steps().0[2].at();
        assert!(session.jump(fifth));
        assert_eq!(session.recipe().exposure, 5.);
    }

    /// A click on a step undone while a drag is held goes nowhere: the drag's
    /// step, recorded first, replaces it.
    #[test]
    fn a_click_on_a_step_undone_mid_drag_goes_nowhere() {
        let mut session = EditSession::default();
        session.change(None, |r| r.exposure = 1.);
        session.change(None, |r| r.exposure = 2.);
        assert!(session.undo());
        let undone = session.history().steps().0[1].at();
        let frame = session.begin();
        session.recipe_mut().contrast = 10.;
        session.finish(frame, Gesture::Held);
        assert!(!session.jump(undone));
        assert_eq!(
            (session.recipe().exposure, session.recipe().contrast),
            (1., 10.)
        );
        assert_eq!(session.history().steps().0.len(), 2);
    }

    /// A drag held while the edit is saved is saved as the step it will
    /// become, and goes on: it is one step once released.
    #[test]
    fn a_held_gesture_is_saved_as_its_step_and_goes_on() {
        let mut session = EditSession::default();
        let frame = session.begin();
        session.recipe_mut().exposure = 0.5;
        session.finish(frame, Gesture::Held);
        let saving = session.begin_save().expect("a held gesture needs saving");
        let model::saved_history::HistoryUpdate::Replace(history) = saving.history_update() else {
            panic!("a held gesture's step is saved");
        };
        assert_eq!(history.applied, 1);
        assert_eq!(saving.recipe.exposure, 0.5);
        assert!(session.finish_save(saving.ticket, Ok(())));
        assert!(session.history().in_gesture());
        let frame = session.begin();
        session.recipe_mut().exposure = 1.;
        session.finish(frame, Gesture::Released);
        assert_eq!(session.history().steps().1, 1);
        assert!(session.undo());
        assert_eq!(session.recipe().exposure, 0.);
    }

    #[test]
    fn an_edit_between_a_saves_two_phases_is_saved_next() {
        let mut session = EditSession::default();
        session.change(None, |r| r.exposure = 1.);
        let saving = session.begin_save().unwrap();
        session.change(None, |r| r.exposure = 2.);
        assert!(session.finish_save(saving.ticket, Ok(())));
        assert_eq!(saving.recipe.exposure, 1.);
        assert!(session.save_state().needs_save());
        let again = session.begin_save().unwrap();
        assert_eq!(again.recipe.exposure, 2.);
        assert!(session.finish_save(again.ticket, Ok(())));
        assert!(!session.save_state().needs_save());
    }

    /// A save's result counts only while it is the save in flight: not after
    /// the edit opened again, nor once another save began.
    #[test]
    fn a_save_finished_after_it_stopped_counting_records_nothing() {
        let mut session = EditSession::default();
        session.change(None, |r| r.exposure = 1.);
        let old = session.begin_save().unwrap();
        session.open(Opening {
            recipe: Recipe::default(),
            stored: Stored::Nothing,
        });
        session.change(None, |r| r.exposure = 2.);
        let new = session.begin_save().unwrap();
        assert!(!session.finish_save(old.ticket, Ok(())));
        assert!(session.save_state().needs_save());
        // Overlapping saves: the first's success says nothing of the second.
        session.change(None, |r| r.exposure = 3.);
        let newer = session.begin_save().unwrap();
        assert!(!session.finish_save(new.ticket, Ok(())));
        assert!(session.finish_save(newer.ticket, Err("Disk full".into())));
        assert_eq!(session.save_state().message(), Some("Disk full"));
    }

    #[test]
    fn a_save_that_cannot_start_fails_without_a_snapshot() {
        let mut session = EditSession::default();
        assert!(!session.fail_save("unidentified".into()));
        assert!(session.begin_save().is_none());
        session.change(None, |r| r.exposure = 1.);
        assert!(session.fail_save("unidentified".into()));
        assert_eq!(session.save_state().message(), Some("unidentified"));
        assert!(session.save_state().needs_save());
    }

    #[test]
    fn forgetting_or_settling_leaves_a_protected_edit_protected() {
        let mut session = EditSession::default();
        session.open(Opening {
            recipe: Recipe::default(),
            stored: Stored::Unreadable("damaged".into()),
        });
        session.forget_unsaved_changes();
        session.settle_start(edited());
        assert!(session.save_state().is_protected());
        session.change(None, |r| r.exposure = 2.);
        assert!(session.begin_save().is_none());
    }

    #[test]
    fn autosave_waits_for_a_held_gesture() {
        let mut session = EditSession::default();
        let frame = session.begin();
        session.recipe_mut().exposure = 1.;
        session.finish(frame, Gesture::Held);
        session.save = save_state::SaveState::Pending(
            std::time::Instant::now() - std::time::Duration::from_secs(1),
        );
        assert!(!session.autosave_due());
        session.finish_gesture();
        session.save = save_state::SaveState::Pending(
            std::time::Instant::now() - std::time::Duration::from_secs(1),
        );
        assert!(session.autosave_due());
    }

    #[test]
    fn a_commit_that_changes_nothing_records_and_saves_nothing() {
        let mut session = EditSession::default();
        let before = session.recipe.clone();
        assert!(!session.commit(before, Some(Step::new("Straighten", "Auto"))));
        assert_eq!(session.history.steps().1, 0);
        assert!(!session.save.needs_save());
        // Its name is not left for the next edit.
        let before = session.recipe.clone();
        session.recipe.exposure = 1.;
        assert!(session.commit(before, None));
        assert_ne!(session.history.steps().0[0].name, "Straighten");
    }

    #[test]
    fn a_gesture_is_saved_as_it_goes_and_recorded_once_it_ends() {
        let mut session = EditSession::default();
        let frame = session.begin();
        session.recipe.exposure = 0.5;
        assert_eq!(session.finish(frame, Gesture::Held), FrameOutcome::Edited);
        assert!(session.save.needs_save());
        assert_eq!(session.history.steps().1, 0);
        let frame = session.begin();
        session.recipe.exposure = 1.;
        session.finish(frame, Gesture::Released);
        assert_eq!(session.history.steps().1, 1);
        assert!(session.history.undo(&mut session.recipe));
        assert_eq!(session.recipe.exposure, 0.);
    }

    fn saved(steps: usize) -> model::saved_history::SavedHistory {
        model::saved_history::SavedHistory {
            origin: Recipe::default(),
            steps: (1..=steps)
                .map(|n| model::saved_history::SavedStep {
                    name: "Exposure".into(),
                    value: format!("+{n}.00"),
                    recipe: Recipe {
                        exposure: n as f32,
                        ..Recipe::default()
                    },
                })
                .collect(),
            applied: steps,
        }
    }

    fn opened(stored: Stored) -> EditSession {
        let mut session = EditSession::default();
        session.open(Opening {
            recipe: Recipe {
                exposure: 2.,
                ..Recipe::default()
            },
            stored,
        });
        session
    }

    #[test]
    fn clearing_history_keeps_the_settings_and_saves_over_the_stored_history() {
        let mut session = opened(Stored::Edit(StoredHistory::Saved(Box::new(saved(2)))));
        assert!(session.undo());
        assert!(session.clear_history());
        // The settings shown stay, and nothing is left to undo or redo.
        assert_eq!(session.recipe().exposure, 1.);
        assert!(session.history().steps().0.is_empty());
        assert!(!session.history().can_undo() && !session.history().can_redo());
        let save = session.begin_save().expect("a cleared History is saved");
        assert_eq!(save.recipe.exposure, 1.);
        let HistoryUpdate::Replace(history) = save.history_update() else {
            panic!("a cleared History must replace the stored one, not keep it");
        };
        assert!(history.steps.is_empty());
        assert_eq!(history.origin.exposure, 1.);
        assert!(session.finish_save(save.ticket, Ok(())));
        // Nothing more to clear.
        assert!(!session.clear_history());
        assert!(!session.save_state().needs_save());
        // The same session opening the next edit, with no History, keeps
        // what is stored for it.
        session.open(Opening {
            recipe: Recipe::default(),
            stored: Stored::Edit(StoredHistory::None),
        });
        session.store_analysis(|r, _| {
            r.straighten = 1.;
            true
        });
        let save = session.begin_save().expect("an analysis is saved");
        assert!(matches!(save.history_update(), HistoryUpdate::Keep));
    }

    #[test]
    fn clearing_the_history_of_a_protected_edit_leaves_it_protected() {
        for stored in [
            Stored::Unreadable("damaged".into()),
            Stored::Edit(StoredHistory::Newer),
        ] {
            let mut session = opened(stored);
            session.change(None, |r| r.exposure = 3.);
            assert!(session.clear_history());
            assert!(session.save_state().is_protected());
            assert!(session.begin_save().is_none());
        }
    }

    #[test]
    fn clearing_history_ends_a_held_gesture_and_the_rest_of_it_is_a_step() {
        let mut session = opened(Stored::Edit(StoredHistory::Saved(Box::new(saved(1)))));
        let frame = session.begin();
        session.recipe_mut().contrast = 10.;
        session.finish(frame, Gesture::Held);
        assert!(session.clear_history());
        assert!(session.history().steps().0.is_empty());
        assert!(!session.history().in_gesture());
        let frame = session.begin();
        session.recipe_mut().contrast = 20.;
        session.finish(frame, Gesture::Released);
        let (steps, applied) = session.history().steps();
        assert_eq!((steps.len(), applied), (1, 1));
        assert!(session.undo());
        assert_eq!(session.recipe().contrast, 10.);
        // Inside a frame, what the frame changed before the History was
        // cleared is part of where it starts, not a step after it.
        let frame = session.begin();
        session.recipe_mut().contrast = 30.;
        assert!(session.clear_history());
        session.finish(frame, Gesture::Released);
        assert!(session.history().steps().0.is_empty());
        assert_eq!(session.recipe().contrast, 30.);
    }

    #[test]
    fn clearing_a_logged_history_drops_what_the_log_has_not_taken() {
        fn clock() -> u64 {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(1);
            NEXT.fetch_add(1, Ordering::Relaxed)
        }
        let mut session = EditSession::with_undo_log(clock);
        session.change(None, |r| r.exposure = 1.);
        let first = session.take_recorded().remove(0);
        session.change(None, |r| r.exposure = 2.);
        let id = session.history().id();
        assert!(session.clear_history());
        assert_ne!(session.history().id(), id);
        assert!(session.take_recorded().is_empty());
        // A change from before names no state of the new History: its Undo
        // sets the settings it went back to as a step.
        session.restore(first.at_before, &first.before, Step::new("Undo", ""));
        assert_eq!(session.recipe().exposure, 0.);
        assert_eq!(session.history().steps().0.len(), 1);
        // A later change is logged as before.
        session.change(None, |r| r.exposure = 3.);
        assert_eq!(session.take_recorded().len(), 1);
    }

    #[test]
    fn a_history_cleared_during_a_save_is_saved_again() {
        let mut session = opened(Stored::Edit(StoredHistory::Saved(Box::new(saved(1)))));
        session.change(None, |r| r.contrast = 10.);
        let save = session.begin_save().unwrap();
        assert!(matches!(save.history_update(), HistoryUpdate::Replace(h) if !h.steps.is_empty()));
        assert!(session.clear_history());
        assert!(session.finish_save(save.ticket, Ok(())));
        assert!(session.save_state().needs_save());
        let save = session.begin_save().unwrap();
        assert!(matches!(save.history_update(), HistoryUpdate::Replace(h) if h.steps.is_empty()));
        // A failed save leaves it to be saved as cleared, and so does a save
        // begun over one in flight.
        assert!(session.finish_save(save.ticket, Err("Disk full".into())));
        let first = session.begin_save().unwrap();
        assert!(matches!(first.history_update(), HistoryUpdate::Replace(h) if h.steps.is_empty()));
        let second = session.begin_save().unwrap();
        assert!(!session.finish_save(first.ticket, Ok(())));
        assert!(matches!(second.history_update(), HistoryUpdate::Replace(h) if h.steps.is_empty()));
        assert!(session.finish_save(second.ticket, Ok(())));
        assert!(!session.save_state().needs_save());
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "edit frames cannot overlap")]
    fn overlapping_begin_panics_in_debug() {
        let mut session = EditSession::default();
        let _first = session.begin();
        let _second = session.begin();
    }

    #[test]
    fn out_of_frame_gestures_track_id_coalesce_switch_and_cancel() {
        let mut session = EditSession::default();
        let g1 = GestureId::next();
        let g2 = GestureId::next();

        // Incremental edits under g1 coalesce into one open span.
        let (changed, _) = session.edit_gesture(g1, None, |r| r.exposure = 0.5);
        assert!(changed);
        assert_eq!(session.current_gesture(), Some(g1));
        assert!(session.history().in_gesture());
        assert_eq!(session.history().steps().1, 0);

        let (changed, _) = session.edit_gesture(g1, None, |r| r.exposure = 1.0);
        assert!(changed);
        assert_eq!(session.current_gesture(), Some(g1));
        assert_eq!(session.history().steps().1, 0);

        // A no-op edit under a different gesture id does not flush g1.
        let (changed, _) = session.edit_gesture(g2, None, |_| {});
        assert!(!changed);
        assert_eq!(session.current_gesture(), Some(g1));
        assert_eq!(session.history().steps().1, 0);

        // Finishing or cancelling with a non-matching id is a no-op.
        assert!(!session.finish_gesture_if(g2));
        assert!(!session.cancel_gesture_id(g2));
        assert_eq!(session.current_gesture(), Some(g1));

        // A real edit under g2 finishes g1 as step 1 and opens g2.
        let (changed, _) = session.edit_gesture(g2, None, |r| r.contrast = 20.0);
        assert!(changed);
        assert_eq!(session.history().steps().1, 1);
        assert_eq!(session.current_gesture(), Some(g2));

        // Cancelling g2 reverts contrast while keeping g1's committed step.
        assert!(session.cancel_gesture_id(g2));
        assert_eq!(session.current_gesture(), None);
        assert!(!session.history().in_gesture());
        assert_eq!(session.recipe().exposure, 1.0);
        assert_eq!(session.recipe().contrast, 0.0);
        assert_eq!(session.history().steps().1, 1);
    }

    #[test]
    fn mid_drag_undo_and_continued_gesture_record_distinct_steps() {
        let mut session = EditSession::default();
        let drag = GestureId::next();

        session.edit_gesture(drag, None, |r| r.exposure = 1.0);
        assert!(session.undo());
        assert_eq!(session.recipe().exposure, 0.0);
        assert_eq!(session.current_gesture(), None);

        // Continuing the same drag after Undo must clear History::replaying and
        // record a fresh gesture step.
        let (changed, _) = session.edit_gesture(drag, None, |r| r.exposure = 1.5);
        assert!(changed);
        assert_eq!(session.current_gesture(), Some(drag));
        assert!(session.finish_gesture_if(drag));
        assert_eq!(session.current_gesture(), None);
        assert_eq!(session.recipe().exposure, 1.5);
        assert_eq!(session.history().steps().1, 1);
    }

    #[test]
    fn replace_gesture_coalesces_and_save_while_held_cancel_clears_stored_history() {
        let mut session = EditSession::default();
        let amount = GestureId::next();
        let mut r1 = session.recipe().clone();
        r1.exposure = 0.7;
        assert!(session.replace_gesture(amount, r1.clone(), Some(Step::new("Preset Amount", ""))));
        assert_eq!(session.current_gesture(), Some(amount));

        // Save while held writes the gesture as a step.
        let saving = session.begin_save().unwrap();
        assert!(matches!(
            saving.history_update(),
            HistoryUpdate::Replace(h) if h.steps.len() == 1
        ));
        assert!(session.finish_save(saving.ticket, Ok(())));

        // Cancelling after save-while-held restores the recipe and marks history_cleared.
        assert!(session.cancel_gesture_id(amount));
        assert_eq!(session.recipe().exposure, 0.0);
        assert_eq!(session.current_gesture(), None);
        let saving2 = session.begin_save().unwrap();
        assert!(matches!(
            saving2.history_update(),
            HistoryUpdate::Replace(h) if h.steps.is_empty()
        ));
    }
}
