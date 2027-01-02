//! Explicit Develop edit operations, gesture lease advancement, stale-draft
//! protection, and view reconciliation for [`Editor`].
use crate::app::Editor;
pub(in crate::app) use crate::app::develop::editing_core::EditDraft;
use crate::app::develop::gestures::HoldKind;
use crate::app::develop::state::RenderModes;
use crate::app::shell::host::HostState;
use crate::edit_session::GestureId;
use crate::model::recipe::Recipe;

impl Editor {
    pub(in crate::app) fn render_modes(&self) -> RenderModes {
        RenderModes {
            crop: self.view.is(crate::app::develop::state::Tool::Crop),
            clipping: self.view.clipping.overlay(),
            // The warning the SDR rendition draws: a view change moving it to or from
            // the master renders that rendition again.
            sdr_clipping: self.sdr_clipping(),
            compare: self.view.compare,
            before_match_lens_profile: self.view.compare.shows_before()
                && self.view.before_match_lens_profile,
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
        self.settle_composing();
        // The Guided tool goes with the mode, however it was left: a reset, an undo, a
        // preset, with the Transform panel open or not.
        if self.view.is(crate::app::develop::state::Tool::Guided)
            && self.core.document.edit.recipe().upright.mode
                != crate::model::transform::UprightMode::Guided
        {
            self.view.set_tool(crate::app::develop::state::Tool::None);
        }
        // Auto's note of the holder in the crop goes with the photo, crop and
        // conversion it measured.
        if self.view.negative_holder.as_ref().is_some_and(|h| {
            !h.holds(
                self.core.document.load_id(),
                self.core.document.edit.recipe(),
            )
        }) {
            self.view.negative_holder = None;
        }
        // The film base picker goes with the conversion: turned off, reset or undone.
        if self.view.is(crate::app::develop::state::Tool::FilmBase)
            && self.core.document.edit.recipe().negative.is_none()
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
        // Defringe's fringe color selector goes with Lens Corrections › Manual:
        // switching to Profile, another Edit category, or Presets/Looks/History
        // puts it away so a click never edits hidden Defringe sliders.
        if self.view.is(crate::app::develop::state::Tool::Defringe)
            && (self.core.module != crate::app::Module::Develop
                || self.view.compare.before_only()
                || self
                    .core
                    .panels
                    .of(crate::app::Module::Develop)
                    .shown(crate::app::shell::panels::WorkspacePanel::Presets)
                || self.core.panels.edit_category != crate::model::panels::EditCategory::Optics
                || !self.view.lens_manual)
        {
            self.view.set_tool(crate::app::develop::state::Tool::None);
        }
        // The Targeted Adjustment Tool goes with its panel's treatment.
        self.keep_targeted_tool();
        // A sample still being taken is dropped with the dropper.
        if !self.view.is(crate::app::develop::state::Tool::PointColor)
            && self.core.document.point_color_pick.is_running()
        {
            self.core.document.point_color_pick.invalidate();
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
        if self.core.document.edit.commit(before, step) {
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
        self.core.sync_turn_state();
    }
    /// Explicitly ends any active control-surface dial turn and finishes its
    /// History span if it is still open.
    pub(in crate::app) fn end_command_turn(&mut self) {
        if self.core.end_command_turn_core() {
            self.sync_undo();
            self.flush_deferred_library_thumbnail();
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
        let depth_parts = self.depth_target_parts();
        let changed = self.core.replace_edit_core(recipe, step);
        self.settle_depth_target(depth_parts);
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
        // The step already shown counts too.
        self.end_composing();
        let depth_parts = self.depth_target_parts();
        if self.core.jump_history_core(at) {
            self.settle_depth_target(depth_parts);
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
        let (changed, out) = self.core.change_edit_core(step, edit);
        self.schedule_after_edit(changed);
        out
    }
    /// Advances active gesture leases against `host`, finishing any expired
    /// gesture spans in [`EditSession`](crate::edit_session::EditSession) and
    /// scheduling the earliest remaining timed deadline.
    pub(in crate::app) fn tick_gestures(&mut self, host: HostState) {
        if self.core.tick_gestures_core(host) {
            self.sync_undo();
            self.flush_deferred_library_thumbnail();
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
        let (changed, out) = self.core.edit_gesture_core(id, hold, step, edit);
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
        let depth_parts = self.depth_target_parts();
        let changed = self.core.replace_gesture_core(id, hold, recipe, step);
        self.settle_depth_target(depth_parts);
        self.schedule_after_edit(changed);
        changed
    }
    /// Forks a local [`EditDraft`] from the active document after ensuring any
    /// remembered crop aspect has been read and `automation.revision` is synced.
    pub(in crate::app) fn begin_draft(&mut self) -> EditDraft {
        self.ensure_aspect_read();
        self.core.begin_draft_core()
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
        if draft.load_id != self.core.document.load_id()
            || draft.history_id != self.core.document.edit.history().id()
            || draft.revision != self.core.automation.revision
        {
            return false;
        }
        if drag_cancelled {
            return self.cancel_gesture_id(gesture);
        }
        let draft = draft.into_recipe();
        let changed = draft != *self.core.document.edit.recipe();
        if changed {
            if primary_down {
                self.edit_gesture(gesture, HoldKind::Pointer, step, |r| *r = draft);
            } else if self.core.document.edit.current_gesture() == Some(gesture) {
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
        if self.core.release_gesture_core(id) {
            self.sync_undo();
        }
        self.flush_deferred_library_thumbnail();
    }
    /// Cancels gesture `id` (as Escape during a drag does), reverting only if
    /// `id` is the session's active gesture span.
    pub(in crate::app) fn cancel_gesture_id(&mut self, id: GestureId) -> bool {
        if self.core.cancel_gesture_id_core(id) {
            self.reconcile_view_invariants();
            self.schedule_edit();
            true
        } else {
            self.flush_deferred_library_thumbnail();
            false
        }
    }
    /// What any change to the photo's settings ends or advances, Undo included;
    /// the edit session has marked it for saving.
    fn edited(&mut self) {
        self.core.edited();
    }
    /// Drops any preset or look hover preview without scheduling a render on
    /// its own (the caller renders the new edit).
    pub(in crate::app) fn clear_hover_preview(&mut self) {
        self.core.clear_hover_preview();
    }
}

#[cfg(test)]
#[path = "editing_editor_tests.rs"]
mod editor_tests;
