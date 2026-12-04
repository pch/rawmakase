//! Explicit Develop edit operations, gesture lease advancement, stale-draft
//! protection, and view reconciliation for [`Editor`].
use crate::app::Editor;
use crate::app::develop::gestures::HoldKind;
use crate::app::develop::state::RenderModes;
use crate::app::shell::host::HostState;
use crate::edit_session::GestureId;
use crate::model::recipe::Recipe;
use std::ops::{Deref, DerefMut};

/// A local working copy of the open photo's [`Recipe`] bound to the document
/// load, History session, and command revision it was forked from.
///
/// [`Editor::commit_pointer_draft`] rejects any draft whose binding no longer
/// matches the live document, preventing a stale draft from overwriting a newer
/// edit or another photo.
pub(in crate::app) struct EditDraft {
    load_id: u64,
    history_id: u64,
    revision: u64,
    recipe: Recipe,
}

impl EditDraft {
    pub(in crate::app) fn into_recipe(self) -> Recipe {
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

impl Editor {
    pub(in crate::app) fn render_modes(&self) -> RenderModes {
        RenderModes {
            crop: self.view.is(crate::app::develop::state::Tool::Crop),
            clipping: self.view.clipping.overlay(),
            compare: self.view.compare,
            zoom: self.view.zoom.on,
            visualized: self.visualized_swatch(),
        }
    }
    /// Applies a remembered crop aspect to an uncropped photo before the next
    /// editing operation, advancing the command revision and scheduling a
    /// render if the crop changed the recipe.
    pub(in crate::app) fn ensure_aspect_read(&mut self) {
        if self.read_aspect() {
            self.edited();
            self.schedule_after_edit(true);
        } else {
            self.sync_command_revision();
        }
    }
    /// Reconciles pure view invariants against the current recipe and active
    /// tools without mutating the recipe, History or save state.
    fn reconcile_view_invariants(&mut self) {
        self.leave_compare_for_tools();
        // The Guided tool goes with the mode, however it was left: a reset, an undo, a
        // preset, with the Transform panel open or not.
        if self.view.is(crate::app::develop::state::Tool::Guided)
            && self.document.edit.recipe().upright.mode
                != crate::model::transform::UprightMode::Guided
        {
            self.view.set_tool(crate::app::develop::state::Tool::None);
        }
        // Auto's note of the holder in the crop goes with the photo, crop and
        // conversion it measured.
        if self
            .view
            .negative_holder
            .as_ref()
            .is_some_and(|h| !h.holds(self.document.load_id(), self.document.edit.recipe()))
        {
            self.view.negative_holder = None;
        }
        // The film base picker goes with the conversion: turned off, reset or undone.
        if self.view.is(crate::app::develop::state::Tool::FilmBase)
            && self.document.edit.recipe().negative.is_none()
        {
            self.view.set_tool(crate::app::develop::state::Tool::None);
        }
        // Point Color's dropper goes with its tab: another tab, black & white, an older
        // process or the Library put it away, so a click never adds a hidden swatch.
        if self.view.is(crate::app::develop::state::Tool::PointColor)
            && !self.point_color_tab_shown()
        {
            self.view.set_tool(crate::app::develop::state::Tool::None);
        }
        // The Targeted Adjustment Tool goes with its panel's treatment.
        self.keep_targeted_tool();
        // A sample still being taken is dropped with the dropper.
        if !self.view.is(crate::app::develop::state::Tool::PointColor)
            && self.document.point_color_pick.is_running()
        {
            self.document.point_color_pick.invalidate();
        }
        // Any change but the Amount's own ends the preset Amount, whether or not the
        // Presets panel is open.
        self.end_stale_preset_amount();
    }
    /// Frame-free, idempotent view reconciliation: enforces tool/overlay
    /// invariants without mutating the recipe, History or save state, and
    /// schedules a re-render if and only if the rendered view modes or overlay
    /// differ from what was last scheduled.
    pub(in crate::app) fn reconcile_view(&mut self) {
        self.reconcile_view_invariants();
        let current = (self.render_modes(), self.overlay());
        if current != self.view.last_scheduled_view {
            self.schedule();
        }
    }
}

impl Editor {
    /// Records a test edit as one History step, `step` or one named for what
    /// changed, reconciling view invariants and scheduling a render.
    #[cfg(test)]
    pub(in crate::app) fn commit_edit(
        &mut self,
        before: Recipe,
        step: Option<crate::app::history::Step>,
    ) {
        if self.document.edit.commit(before, step) {
            self.edited();
        }
        self.reconcile_view_invariants();
        self.schedule();
    }
    /// Clears all gesture leases and any active control-surface dial turn
    /// together (for document open/close or catalog switches).
    pub(in crate::app) fn clear_gesture_holds(&mut self) {
        self.core.clear_gesture_holds();
    }
    /// Clears `automation.turn` if the session's active gesture no longer
    /// matches it (for example because another edit or Undo ended the turn).
    pub(in crate::app) fn sync_turn_state(&mut self) {
        if let Some(id) = self.core.automation.turn_gesture()
            && self.document.edit.current_gesture() != Some(id)
        {
            self.core.gestures.release(id);
            self.core.automation.end_turn();
        }
    }
    /// Explicitly ends any active control-surface dial turn and finishes its
    /// History span if it is still open.
    pub(in crate::app) fn end_command_turn(&mut self) {
        if let Some(id) = self.core.automation.turn_gesture() {
            self.core.automation.end_turn();
            self.release_gesture(id);
        }
    }
    /// Ends any timed wheel scroll or control-surface turn on a pointer button
    /// event so the scroll/turn closes as its own History step before the click
    /// acts on a control or selects another spot.
    pub(in crate::app) fn on_pointer_button(&mut self) {
        self.finish_wheel_gesture();
        self.end_command_turn();
    }
    /// Reconciles view invariants after an edit and schedules either a full
    /// view render (if rendered view modes or overlay changed) or an edit
    /// render (if only the recipe changed, so an in-flight render of the same
    /// view can finish on the way).
    fn schedule_after_edit(&mut self, recipe_changed: bool) {
        self.reconcile_view_invariants();
        let current = (self.render_modes(), self.overlay());
        if current != self.view.last_scheduled_view {
            self.schedule();
        } else if recipe_changed {
            self.schedule_edit();
        }
    }
    /// Sets the settings as a whole (a preset, Reset, Paste, Snapshot,
    /// Lightroom History step, or Before/After transfer) as one History step,
    /// `step` or one named for what changed, reconciles view invariants,
    /// schedules any analysis the new settings need, and schedules a render.
    /// Settings already equal to `recipe` are no step.
    pub(in crate::app) fn replace_edit(
        &mut self,
        recipe: Recipe,
        step: Option<crate::app::history::Step>,
    ) {
        self.ensure_aspect_read();
        let changed = self.document.edit.replace_as_step(recipe, step);
        if changed {
            self.edited();
        }
        self.sync_turn_state();
        self.ensure_analysis();
        self.schedule_after_edit(changed);
    }
    /// Jumps History to `at` (clicking a row in the History panel), finishing
    /// any pending wheel scroll or dial turn first, then updating command
    /// revision, analysis and preview scheduling when the edit moved.
    pub(in crate::app) fn jump_history(&mut self, at: crate::app::history::Mark) -> bool {
        // A resize or dial turn still being grouped is a step before the jump,
        // so it isn't lost.
        self.finish_wheel_gesture();
        self.end_command_turn();
        if self.document.edit.jump(at) {
            self.edited();
            self.sync_turn_state();
            self.ensure_analysis();
            self.schedule_after_edit(true);
            true
        } else {
            false
        }
    }
    /// Changes the settings as one discrete History step, `step` or one named
    /// for what changed, reconciling view invariants and scheduling a render
    /// when the recipe changed. A change of nothing is no step.
    pub(in crate::app) fn change_edit<T>(
        &mut self,
        step: Option<crate::app::history::Step>,
        edit: impl FnOnce(&mut Recipe) -> T,
    ) -> T {
        self.ensure_aspect_read();
        let before = self.document.edit.recipe().clone();
        let out = self.document.edit.change(step, edit);
        let changed = *self.document.edit.recipe() != before;
        if changed {
            self.edited();
        }
        self.sync_turn_state();
        self.schedule_after_edit(changed);
        out
    }
    /// Advances active gesture leases against `host`, finishing any expired
    /// gesture spans in [`EditSession`](crate::edit_session::EditSession) and
    /// scheduling the earliest remaining timed deadline.
    pub(in crate::app) fn tick_gestures(&mut self, host: HostState) {
        let expired = self
            .core
            .gestures
            .tick(host.now, host.focused, host.pointer_down);
        let mut finished = false;
        for id in expired {
            if self.core.automation.turn_gesture() == Some(id) {
                self.core.automation.end_turn();
            }
            if self.document.edit.finish_gesture_if(id) {
                finished = true;
            }
        }
        if finished {
            self.sync_undo();
        }
        if let Some(deadline) = self.core.gestures.next_deadline() {
            self.core.schedule_at(deadline);
        }
    }
    /// Applies an incremental out-of-frame edit belonging to gesture `id`,
    /// refreshing its lease (`hold`) and scheduling a preview render if it
    /// changed the settings.
    pub(in crate::app) fn edit_gesture<T>(
        &mut self,
        id: GestureId,
        hold: HoldKind,
        step: Option<crate::app::history::Step>,
        edit: impl FnOnce(&mut Recipe) -> T,
    ) -> T {
        self.ensure_aspect_read();
        let (changed, out) = self.document.edit.edit_gesture(id, step, edit);
        match hold {
            HoldKind::Pointer => self.core.gestures.hold_pointer(id),
            HoldKind::Key => self.core.gestures.hold_key(id),
            HoldKind::Timed { deadline } => {
                self.core.hold_timed_gesture(id, deadline);
            }
        }
        self.sync_turn_state();
        if changed {
            self.edited();
        }
        self.schedule_after_edit(changed);
        out
    }
    /// Sets the settings as a whole to `recipe` as part of an ongoing gesture
    /// `id` (e.g. Preset Amount drag), refreshing its lease and scheduling a
    /// preview render if changed.
    pub(in crate::app) fn replace_gesture(
        &mut self,
        id: GestureId,
        hold: HoldKind,
        recipe: Recipe,
        step: Option<crate::app::history::Step>,
    ) -> bool {
        self.ensure_aspect_read();
        let changed = self.document.edit.replace_gesture(id, recipe, step);
        match hold {
            HoldKind::Pointer => self.core.gestures.hold_pointer(id),
            HoldKind::Key => self.core.gestures.hold_key(id),
            HoldKind::Timed { deadline } => {
                self.core.hold_timed_gesture(id, deadline);
            }
        }
        self.sync_turn_state();
        if changed {
            self.edited();
        }
        self.schedule_after_edit(changed);
        changed
    }
    /// Forks a local [`EditDraft`] from the active document after ensuring any
    /// remembered crop aspect has been read and `automation.revision` is synced.
    pub(in crate::app) fn begin_draft(&mut self) -> EditDraft {
        self.ensure_aspect_read();
        EditDraft {
            load_id: self.document.load_id(),
            history_id: self.document.edit.history().id(),
            revision: self.core.automation.revision,
            recipe: self.document.edit.recipe().clone(),
        }
    }
    /// Commits a local `draft` edited by a pointer-driven UI control
    /// (sliders, curves, color grading, tool drawers):
    ///
    /// - Stale draft (document load, History session, or edit revision changed
    ///   since [`Self::begin_draft`]): dropped without overwriting live state.
    /// - Escape cancel (`drag_cancelled`): reverts the active `gesture` span.
    /// - Changed while `primary_down`: coalesces into `gesture` (`HoldKind::Pointer`).
    /// - Changed on mouse-up while `gesture` is active: coalesces the final
    ///   delta into `gesture` and immediately finishes it as one History step.
    /// - Changed with `!primary_down` and no active `gesture`: commits a discrete
    ///   History step via [`Self::change_edit`].
    /// - Unchanged with `!primary_down` while `gesture` holds a lease: releases
    ///   `gesture` so its accumulated drag becomes one History step.
    pub(in crate::app) fn commit_pointer_draft(
        &mut self,
        gesture: GestureId,
        primary_down: bool,
        drag_cancelled: bool,
        step: Option<crate::app::history::Step>,
        draft: EditDraft,
    ) -> bool {
        self.sync_command_revision();
        if draft.load_id != self.document.load_id()
            || draft.history_id != self.document.edit.history().id()
            || draft.revision != self.core.automation.revision
        {
            return false;
        }
        if drag_cancelled {
            return self.cancel_gesture_id(gesture);
        }
        let draft = draft.into_recipe();
        let changed = draft != *self.document.edit.recipe();
        if changed {
            if primary_down {
                self.edit_gesture(gesture, HoldKind::Pointer, step, |r| *r = draft);
            } else if self.document.edit.current_gesture() == Some(gesture) {
                self.edit_gesture(gesture, HoldKind::Pointer, step, |r| *r = draft);
                self.release_gesture(gesture);
            } else {
                self.change_edit(step, |r| *r = draft);
            }
            true
        } else {
            if !primary_down && self.core.gestures.contains(gesture) {
                self.release_gesture(gesture);
            }
            false
        }
    }
    /// Explicitly ends hold `id` and finishes its History span if it is active.
    pub(in crate::app) fn release_gesture(&mut self, id: GestureId) {
        self.core.gestures.release(id);
        if self.document.edit.finish_gesture_if(id) {
            self.sync_undo();
        }
    }
    /// Cancels gesture `id` (as Escape during a drag does), reverting only if
    /// `id` is the session's active gesture span.
    pub(in crate::app) fn cancel_gesture_id(&mut self, id: GestureId) -> bool {
        self.core.gestures.release(id);
        if self.document.edit.cancel_gesture_id(id) {
            self.edited();
            self.reconcile_view_invariants();
            self.schedule_edit();
            true
        } else {
            false
        }
    }
    /// What any change to the photo's settings ends or advances, Undo included;
    /// the edit session has marked it for saving.
    fn edited(&mut self) {
        self.sync_command_revision();
        // A conversion waiting for the photo lapses with any other edit.
        self.document.pending_treatment = None;
        // A hover preview computed against the previous edit is now stale.
        self.clear_hover_preview();
    }
    /// Drops any preset or look hover preview without scheduling a render on
    /// its own (the caller renders the new edit).
    pub(in crate::app) fn clear_hover_preview(&mut self) {
        self.core.presets.preview = None;
        self.core.presets.hover = None;
        self.core.looks.hover = None;
        self.core.looks.menu_hover = None;
    }
}

#[cfg(test)]
#[path = "editing_editor_tests.rs"]
mod editor_tests;
