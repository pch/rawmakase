//! Headless Develop edit operations, gesture lease advancement, stale-draft
//! protection, and command-revision synchronization on [`AppCore`].
use crate::app::core::AppCore;
use crate::app::develop::gestures::HoldKind;
use crate::app::shell::host::HostState;
use crate::edit_session::GestureId;
use crate::edit_session::history::{Mark, Step};
use crate::model::recipe::Recipe;
use std::ops::{Deref, DerefMut};

/// A local working copy of the open photo's [`Recipe`] bound to the document
/// load, History session, and command revision it was forked from.
///
/// [`AppCore::commit_pointer_draft_core`] rejects any draft whose binding no
/// longer matches the live document, preventing a stale draft from overwriting
/// a newer edit or another photo.
pub struct EditDraft {
    pub load_id: u64,
    pub history_id: u64,
    pub revision: u64,
    recipe: Recipe,
}

impl EditDraft {
    pub fn into_recipe(self) -> Recipe {
        self.recipe
    }
}

impl Deref for EditDraft {
    type Target = Recipe;
    fn deref(&self) -> &Recipe {
        &self.recipe
    }
}

impl DerefMut for EditDraft {
    fn deref_mut(&mut self) -> &mut Recipe {
        &mut self.recipe
    }
}

impl AppCore {
    /// Reconciles `automation.revision` against the live document load and
    /// recipe. Worker results and undo can edit the recipe outside an
    /// interactive gesture, so command and frame boundaries synchronize here.
    pub fn sync_command_revision(&mut self) {
        self.automation
            .sync_revision(self.document.load_id(), self.document.edit.recipe());
    }

    /// Drops any preset or look hover preview without scheduling a render on
    /// its own (the caller renders the new edit).
    pub fn clear_hover_preview(&mut self) {
        self.presets.preview = None;
        self.presets.hover = None;
        self.looks.hover = None;
        self.looks.menu_hover = None;
    }

    /// Advances command revision and clears transient state invalidated by any
    /// recipe change (including undo and preset application).
    pub fn edited(&mut self) {
        self.sync_command_revision();
        // A conversion waiting for the photo lapses with any other edit.
        self.document.pending_treatment = None;
        // A hover preview computed against the previous edit is now stale.
        self.clear_hover_preview();
        // Turning AI film dust removal off by any edit (including Undo or
        // History) cancels a detection that has seen removal on, and cancels
        // any pending post-install detection, so jumping back to an On step
        // cannot let an earlier run land unasked.
        if self.document.edit.recipe().film_dust.enabled {
            if self.document.film_dust_detect.is_running() {
                self.document.film_dust_detect_on = true;
            }
        } else {
            if self.document.film_dust_detect.is_running() && self.document.film_dust_detect_on {
                self.document.film_dust_detect.invalidate();
                self.document.film_dust_progress = None;
            }
            self.document.film_dust_detect_after_install = None;
        }
    }

    /// Clears `automation.turn` if the session's active gesture no longer
    /// matches it (for example because another edit or Undo ended the turn).
    pub fn sync_turn_state(&mut self) {
        if let Some(id) = self.automation.turn_gesture()
            && self.document.edit.current_gesture() != Some(id)
        {
            self.gestures.release(id);
            self.automation.end_turn();
        }
    }

    /// Explicitly ends any active control-surface dial turn and finishes its
    /// History span if it is still open. Returns whether a History step was
    /// finalized.
    pub fn end_command_turn_core(&mut self) -> bool {
        if let Some(id) = self.automation.turn_gesture() {
            self.automation.end_turn();
            self.release_gesture_core(id)
        } else {
            false
        }
    }

    /// Headless discrete edit step on the open Develop document. Returns
    /// `(changed, out)`.
    pub fn change_edit_core<T>(
        &mut self,
        step: Option<Step>,
        edit: impl FnOnce(&mut Recipe) -> T,
    ) -> (bool, T) {
        let before = self.document.edit.recipe().clone();
        let out = self.document.edit.change(step, edit);
        let changed = *self.document.edit.recipe() != before;
        if changed {
            self.edited();
        }
        self.sync_turn_state();
        (changed, out)
    }

    /// Headless whole-recipe replacement as one History step. Returns whether
    /// the recipe changed.
    pub fn replace_edit_core(&mut self, recipe: Recipe, step: Option<Step>) -> bool {
        let changed = self.document.edit.replace_as_step(recipe, step);
        if changed {
            self.edited();
        }
        self.sync_turn_state();
        changed
    }

    /// Headless History jump to `at`. Finishes any active dial turn first.
    pub fn jump_history_core(&mut self, at: Mark) -> bool {
        self.end_command_turn_core();
        if self.document.edit.jump(at) {
            self.edited();
            self.sync_turn_state();
            true
        } else {
            false
        }
    }

    /// Applies an incremental edit belonging to gesture `id`, refreshing its
    /// lease (`hold`). Returns `(changed, out)`.
    pub fn edit_gesture_core<T>(
        &mut self,
        id: GestureId,
        hold: HoldKind,
        step: Option<Step>,
        edit: impl FnOnce(&mut Recipe) -> T,
    ) -> (bool, T) {
        let (changed, out) = self.document.edit.edit_gesture(id, step, edit);
        match hold {
            HoldKind::Pointer => self.gestures.hold_pointer(id),
            HoldKind::Key => self.gestures.hold_key(id),
            HoldKind::Timed { deadline } => {
                self.hold_timed_gesture(id, deadline);
            }
        }
        self.sync_turn_state();
        if changed {
            self.edited();
        }
        (changed, out)
    }

    /// Sets the whole recipe to `recipe` within ongoing gesture `id`,
    /// refreshing its lease (`hold`). Returns whether the recipe changed.
    pub fn replace_gesture_core(
        &mut self,
        id: GestureId,
        hold: HoldKind,
        recipe: Recipe,
        step: Option<Step>,
    ) -> bool {
        let changed = self.document.edit.replace_gesture(id, recipe, step);
        match hold {
            HoldKind::Pointer => self.gestures.hold_pointer(id),
            HoldKind::Key => self.gestures.hold_key(id),
            HoldKind::Timed { deadline } => {
                self.hold_timed_gesture(id, deadline);
            }
        }
        self.sync_turn_state();
        if changed {
            self.edited();
        }
        changed
    }

    /// Forks a local [`EditDraft`] bound to the current document load, History
    /// session, and command revision.
    pub fn begin_draft_core(&mut self) -> EditDraft {
        self.sync_command_revision();
        EditDraft {
            load_id: self.document.load_id(),
            history_id: self.document.edit.history().id(),
            revision: self.automation.revision,
            recipe: self.document.edit.recipe().clone(),
        }
    }

    /// Headless stale-checked pointer draft commit. Returns `(applied, changed)`.
    pub fn commit_pointer_draft_core(
        &mut self,
        gesture: GestureId,
        primary_down: bool,
        drag_cancelled: bool,
        step: Option<Step>,
        draft: EditDraft,
    ) -> (bool, bool) {
        self.sync_command_revision();
        if draft.load_id != self.document.load_id()
            || draft.history_id != self.document.edit.history().id()
            || draft.revision != self.automation.revision
        {
            return (false, false);
        }
        if drag_cancelled {
            let reverted = self.cancel_gesture_id_core(gesture);
            return (reverted, reverted);
        }
        let draft = draft.into_recipe();
        let changed = draft != *self.document.edit.recipe();
        if changed {
            if primary_down {
                self.edit_gesture_core(gesture, HoldKind::Pointer, step, |r| *r = draft);
            } else if self.document.edit.current_gesture() == Some(gesture) {
                self.edit_gesture_core(gesture, HoldKind::Pointer, step, |r| *r = draft);
                self.release_gesture_core(gesture);
            } else {
                self.change_edit_core(step, |r| *r = draft);
            }
            (true, true)
        } else {
            if !primary_down && self.gestures.contains(gesture) {
                self.release_gesture_core(gesture);
            }
            (false, false)
        }
    }

    /// Ends hold `id` and finishes its History span if active. Returns whether
    /// a History span was finalized.
    pub fn release_gesture_core(&mut self, id: GestureId) -> bool {
        self.gestures.release(id);
        self.document.edit.finish_gesture_if(id)
    }

    /// Cancels gesture `id`, reverting the active gesture span if it matches.
    pub fn cancel_gesture_id_core(&mut self, id: GestureId) -> bool {
        self.gestures.release(id);
        let needed_save = self.document.edit.save_state().needs_save();
        let reverted = self.document.edit.cancel_gesture_id(id);
        if reverted {
            self.edited();
        }
        if reverted || (needed_save && !self.document.edit.save_state().needs_save()) {
            self.sync_unsaved_edits();
        }
        reverted
    }

    /// Advances active gesture leases against `host`, finishing expired spans
    /// and scheduling the earliest remaining timed deadline on `self`. Returns
    /// whether any gesture finished.
    pub fn tick_gestures_core(&mut self, host: HostState) -> bool {
        let expired = self
            .gestures
            .tick(host.now, host.focused, host.pointer_down);
        let mut finished = false;
        for id in expired {
            if self.automation.turn_gesture() == Some(id) {
                self.automation.end_turn();
            }
            if self.document.edit.finish_gesture_if(id) {
                finished = true;
            }
        }
        if let Some(deadline) = self.gestures.next_deadline() {
            self.schedule_at(deadline);
        }
        finished
    }

    /// Finishes any open gesture span and reconciles dial-turn state.
    pub fn finish_gesture_core(&mut self) {
        self.document.edit.finish_gesture();
        self.sync_turn_state();
    }
}
