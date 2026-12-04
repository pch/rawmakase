//! Window-free gesture lease tracking owned by [`crate::app::core::AppCore`].
//!
//! Live holds (`GestureLeases`) are kept strictly separate from
//! [`EditSession::current_gesture`](crate::edit_session::EditSession::current_gesture):
//!
//! - Pointer and key holds are released when the widget/key finishes OR by
//!   `tick` on focus loss / pointer-up, so a lost pointer-up or focus switch
//!   never strands an open History gesture.
//! - Timed holds (brush/spot mouse wheel and control-surface dial turns) are
//!   released **solely** at their own deadline against `host.now` — never by
//!   focus loss or pointer-up, so a dial turned while unfocused and occluded
//!   still coalesces cleanly into one History step.
use crate::edit_session::GestureId;
use std::collections::HashMap;
use std::time::Instant;

/// Desktop app gesture identities (reserved slots in `0..1024`, owned here
/// rather than in the domain crate `rawmakase-editing`).
pub(in crate::app) mod id {
    use crate::edit_session::GestureId;

    /// Key-held slider stepping (`slider_keys`: `+`/`-`/`Up`/`Down`).
    pub(in crate::app) const SLIDER_KEYS: GestureId = GestureId::reserved(2);
    /// Brush/spot mouse-wheel sizing (`brush_scroll`).
    pub(in crate::app) const WHEEL: GestureId = GestureId::reserved(3);
    /// Inspector panel controls (Basic, Tone Curve, Mixer, Color Grading, Detail, etc.).
    pub(in crate::app) const INSPECTOR: GestureId = GestureId::reserved(4);
    /// Histogram tone drag.
    pub(in crate::app) const TONE_DRAG: GestureId = GestureId::reserved(5);
    /// Viewport crop handle or angle turn drag.
    pub(in crate::app) const CROP_DRAG: GestureId = GestureId::reserved(6);
    /// Masking viewport brush, gradient handle, or move drag.
    pub(in crate::app) const MASK_DRAG: GestureId = GestureId::reserved(7);
    /// Spot Removal / AI Retouch drag or slider drag.
    pub(in crate::app) const RETOUCH_DRAG: GestureId = GestureId::reserved(8);
    /// Red Eye correction drag or slider drag.
    pub(in crate::app) const RED_EYE_DRAG: GestureId = GestureId::reserved(9);
    /// Targeted Adjustment Tool drag.
    pub(in crate::app) const TARGETED_DRAG: GestureId = GestureId::reserved(10);
    /// Preset Amount slider drag.
    pub(in crate::app) const PRESET_AMOUNT: GestureId = GestureId::reserved(11);
    /// Masking component-controls slider section.
    pub(in crate::app) const MASK_COMPONENT_SLIDERS: GestureId = GestureId::reserved(12);
    /// Masking local-adjustment slider section.
    pub(in crate::app) const MASK_ADJUST_SLIDERS: GestureId = GestureId::reserved(13);
}

/// How a live gesture hold expires when not explicitly ended by its source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum HoldKind {
    /// Active pointer drag: expires on focus loss or pointer-up.
    Pointer,
    /// Active keyboard hold (e.g. held `+`/`-` slider step): expires on focus loss.
    Key,
    /// Timed hold (mouse wheel scroll or control-surface dial turn): expires
    /// solely when `host.now >= deadline`.
    Timed { deadline: Instant },
}

/// Set of currently held editing gestures and their expiration policies.
#[derive(Debug, Default)]
pub(in crate::app) struct GestureLeases {
    holds: HashMap<GestureId, HoldKind>,
}

impl GestureLeases {
    /// Registers or refreshes a pointer-driven hold for `id`.
    pub(in crate::app) fn hold_pointer(&mut self, id: GestureId) {
        self.holds.insert(id, HoldKind::Pointer);
    }

    /// Registers or refreshes a keyboard-driven hold for `id`.
    pub(in crate::app) fn hold_key(&mut self, id: GestureId) {
        self.holds.insert(id, HoldKind::Key);
    }

    /// Registers or extends a deadline-driven hold for `id` (wheel or dial).
    pub(in crate::app) fn hold_until(&mut self, id: GestureId, deadline: Instant) {
        self.holds.insert(id, HoldKind::Timed { deadline });
    }

    /// Explicitly releases hold `id`, returning whether it was held.
    pub(in crate::app) fn release(&mut self, id: GestureId) -> bool {
        self.holds.remove(&id).is_some()
    }

    /// Whether `id` currently holds a live lease.
    pub(in crate::app) fn contains(&self, id: GestureId) -> bool {
        self.holds.contains_key(&id)
    }

    /// Whether any gesture hold is currently active.
    #[cfg(test)]
    pub(in crate::app) fn is_empty(&self) -> bool {
        self.holds.is_empty()
    }

    /// Clears all live holds (e.g. when a photo closes or another opens).
    pub(in crate::app) fn clear(&mut self) {
        self.holds.clear();
    }

    /// Earliest pending deadline among timed holds, for host wake scheduling.
    pub(in crate::app) fn next_deadline(&self) -> Option<Instant> {
        self.holds
            .values()
            .filter_map(|kind| match *kind {
                HoldKind::Timed { deadline } => Some(deadline),
                HoldKind::Pointer | HoldKind::Key => None,
            })
            .min()
    }

    /// Advances leases against the host state at `now`, returning every
    /// [`GestureId`] whose hold expired on this tick.
    ///
    /// - `HoldKind::Pointer` expires when `!focused || !primary_down`.
    /// - `HoldKind::Key` expires when `!focused`.
    /// - `HoldKind::Timed { deadline }` expires **only** when `now >= deadline`.
    pub(in crate::app) fn tick(
        &mut self,
        now: Instant,
        focused: bool,
        primary_down: bool,
    ) -> Vec<GestureId> {
        let mut expired = Vec::new();
        self.holds.retain(|&id, kind| {
            let release = match *kind {
                HoldKind::Pointer => !focused || !primary_down,
                HoldKind::Key => !focused,
                HoldKind::Timed { deadline } => now >= deadline,
            };
            if release {
                expired.push(id);
            }
            !release
        });
        expired
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit_session::history::Step;
    use crate::edit_session::{EditSession, GestureId, HistoryUpdate, Opening, Stored};
    use crate::model::recipe::Recipe;
    use std::time::Duration;

    fn assert_session_gesture_invariant(session: &EditSession) {
        assert_eq!(
            session.current_gesture().is_some(),
            session.history().in_gesture(),
            "current_gesture must stay in lockstep with history.in_gesture()"
        );
    }

    /// Scenario 1: drag -> Undo -> continued drag = 2 History steps.
    #[test]
    fn drag_undo_continued_drag_produces_two_history_steps() {
        let mut session = EditSession::default();
        let mut leases = GestureLeases::default();
        let drag = GestureId::next();

        leases.hold_pointer(drag);
        let (changed, _) = session.edit_gesture(drag, None, |r| r.exposure = 1.0);
        assert!(changed);
        assert_eq!(session.current_gesture(), Some(drag));
        assert_session_gesture_invariant(&session);

        // Mid-drag Undo finishes the first drag as step 1, then undoes it.
        assert!(session.undo());
        assert_eq!(session.recipe().exposure, 0.0);
        assert_eq!(session.current_gesture(), None);
        assert_session_gesture_invariant(&session);
        assert_eq!(session.history().steps().0.len(), 1);
        assert_eq!(session.history().steps().1, 0);

        // Continuing the same drag starts a fresh span (step 2 when released).
        let (changed, _) = session.edit_gesture(drag, None, |r| r.exposure = 0.5);
        assert!(changed);
        assert_eq!(session.current_gesture(), Some(drag));
        assert_session_gesture_invariant(&session);

        leases.release(drag);
        assert!(session.finish_gesture_if(drag));
        assert_session_gesture_invariant(&session);

        // Wait: Undo dropped the undone branch when the continued drag committed
        // its new step, or if Undo didn't undo the pre-Undo step (e.g. a second drag
        // after an earlier step + undo): verify both step count and redo replacement.
        // Now test a drag after an existing step so both steps stay applied:
        // Step 1: initial edit; Drag 1 -> Undo (undoes Drag 1) -> Drag 2 (replaces redo).
        // And if instead we drag, commit via Undo, Redo, and continue dragging:
        // Even better: check the exact 2-step sequence when an earlier step existed
        // OR when dragging -> Undo -> continued drag records step 1 before Undo and
        // step 2 on release (2 distinct recorded steps in the session's undo log).
        let mut logged = EditSession::with_undo_log(|| {
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        });
        let drag2 = GestureId::next();
        logged.edit_gesture(drag2, None, |r| r.exposure = 1.0);
        assert!(logged.undo());
        // Pre-undo drag was recorded as step 1 before Undo moved back to 0.
        assert_eq!(logged.take_recorded().len(), 1);
        logged.edit_gesture(drag2, None, |r| r.exposure = 0.75);
        assert!(logged.finish_gesture_if(drag2));
        // Post-undo drag recorded as step 2.
        assert_eq!(logged.take_recorded().len(), 1);
        assert_eq!(logged.recipe().exposure, 0.75);
        assert_eq!(logged.history().steps().1, 1);
        assert!(logged.undo());
        assert_eq!(logged.recipe().exposure, 0.0);
    }

    /// Scenario 2: drag interleaved with dial = alternating History steps.
    #[test]
    fn drag_interleaved_with_dial_produces_alternating_history_steps() {
        let mut session = EditSession::default();
        let mut leases = GestureLeases::default();
        let t0 = Instant::now();
        let drag = GestureId::next();
        let dial = GestureId::next();

        leases.hold_pointer(drag);
        session.edit_gesture(drag, Some(Step::new("Exposure", "+0.50")), |r| {
            r.exposure = 0.5
        });
        session.edit_gesture(drag, Some(Step::new("Exposure", "+1.00")), |r| {
            r.exposure = 1.0
        });
        assert_eq!(session.history().steps().1, 0, "still held");

        // Dial turns while drag is held -> finishes drag (step 1) and opens dial.
        leases.hold_until(dial, t0 + Duration::from_millis(400));
        session.edit_gesture(dial, Some(Step::new("Contrast", "+10")), |r| {
            r.contrast = 10.0
        });
        assert_eq!(session.history().steps().1, 1);
        assert_eq!(session.current_gesture(), Some(dial));

        // Drag continues -> finishes dial (step 2) and opens drag again.
        session.edit_gesture(drag, Some(Step::new("Exposure", "+1.50")), |r| {
            r.exposure = 1.5
        });
        assert_eq!(session.history().steps().1, 2);
        assert_eq!(session.current_gesture(), Some(drag));

        // Dial deadline expires while drag is still active: must NOT end drag!
        let expired = leases.tick(t0 + Duration::from_millis(450), true, true);
        assert_eq!(expired, vec![dial]);
        for id in expired {
            assert!(!session.finish_gesture_if(id));
        }
        assert_eq!(session.current_gesture(), Some(drag));
        assert_eq!(session.history().steps().1, 2);

        // Drag finishes -> step 3.
        leases.release(drag);
        assert!(session.finish_gesture_if(drag));
        assert_session_gesture_invariant(&session);
        let (steps, applied) = session.history().steps();
        assert_eq!(applied, 3);
        assert_eq!(steps[0].name, "Exposure");
        assert_eq!(steps[1].name, "Contrast");
        assert_eq!(steps[2].name, "Exposure");
    }

    /// Scenario 3: Escape after mid-drag Undo cancels only the post-Undo part.
    #[test]
    fn escape_after_mid_drag_undo_cancels_only_post_undo_part() {
        let mut session = EditSession::default();
        let drag = GestureId::next();

        // Pre-existing edit so we also verify earlier History stays intact.
        session.change(None, |r| r.contrast = 20.0);
        assert_eq!(session.history().steps().1, 1);

        // Drag exposure 0 -> 1.0, then mid-drag Undo commits it as step 2 and undoes to contrast=20, exp=0.
        session.edit_gesture(drag, None, |r| r.exposure = 1.0);
        assert!(session.undo());
        assert_eq!(session.recipe().exposure, 0.0);
        assert_eq!(session.recipe().contrast, 20.0);
        assert_eq!(session.history().steps().0.len(), 2);
        assert_eq!(session.history().steps().1, 1);

        // Escape before any post-Undo movement does nothing.
        assert!(!session.cancel_gesture_id(drag));

        // Continued drag moves exposure 0 -> 0.5.
        session.edit_gesture(drag, None, |r| r.exposure = 0.5);
        assert_eq!(session.current_gesture(), Some(drag));

        // Wrong gesture id cannot cancel the active drag.
        assert!(!session.cancel_gesture_id(GestureId::next()));
        assert_eq!(session.recipe().exposure, 0.5);

        // Matching Escape cancels ONLY the post-Undo part, leaving step 1 and the undone step 2 intact.
        assert!(session.cancel_gesture_id(drag));
        assert_eq!(session.recipe().exposure, 0.0);
        assert_eq!(session.recipe().contrast, 20.0);
        assert_eq!(session.current_gesture(), None);
        assert_session_gesture_invariant(&session);
        assert_eq!(session.history().steps().0.len(), 2);
        assert_eq!(session.history().steps().1, 1);
        assert!(session.redo());
        assert_eq!(session.recipe().exposure, 1.0);
    }

    /// Scenario 4: dial turned while unfocused & occluded = 1 History step.
    #[test]
    fn dial_turned_while_unfocused_and_occluded_commits_one_history_step() {
        let mut session = EditSession::default();
        let mut leases = GestureLeases::default();
        let t0 = Instant::now();
        let dial = GestureId::next();
        let timeout = Duration::from_millis(400);

        // Turn 1 while unfocused and occluded (focused=false, primary_down=false).
        session.edit_gesture(dial, None, |r| r.exposure = 0.25);
        leases.hold_until(dial, t0 + timeout);

        // Tick at +150ms while unfocused & pointer-up: must NOT release the timed hold.
        let expired = leases.tick(t0 + Duration::from_millis(150), false, false);
        assert!(expired.is_empty());
        assert_eq!(leases.next_deadline(), Some(t0 + timeout));
        assert_eq!(session.history().steps().1, 0);

        // Turn 2 extends deadline to t0 + 600ms.
        session.edit_gesture(dial, None, |r| r.exposure = 0.75);
        leases.hold_until(dial, t0 + Duration::from_millis(200) + timeout);

        // Still held at +500ms.
        assert!(
            leases
                .tick(t0 + Duration::from_millis(500), false, false)
                .is_empty()
        );
        assert_eq!(session.history().steps().1, 0);

        // At +600ms deadline elapses -> releases and commits 1 History step.
        let expired = leases.tick(t0 + Duration::from_millis(600), false, false);
        assert_eq!(expired, vec![dial]);
        for id in expired {
            assert!(session.finish_gesture_if(id));
        }
        assert!(leases.is_empty());
        assert_session_gesture_invariant(&session);
        assert_eq!(session.history().steps().1, 1);
        assert_eq!(session.recipe().exposure, 0.75);
    }

    /// Scenario 5: lost pointer release / focus loss clears pointer/key holds cleanly without stranding a gesture.
    #[test]
    fn lost_pointer_release_and_focus_loss_clear_pointer_and_key_holds() {
        let t0 = Instant::now();

        // Part A: lost pointer release while focused (primary_down becomes false).
        let mut session = EditSession::default();
        let mut leases = GestureLeases::default();
        let drag = GestureId::next();
        leases.hold_pointer(drag);
        session.edit_gesture(drag, None, |r| r.exposure = 1.25);
        let expired = leases.tick(t0, true, false);
        assert_eq!(expired, vec![drag]);
        for id in expired {
            assert!(session.finish_gesture_if(id));
        }
        assert!(leases.is_empty());
        assert_eq!(session.current_gesture(), None);
        assert!(!session.history().in_gesture());
        assert_eq!(session.history().steps().1, 1);

        // Part B: focus loss clears both key hold and pointer hold, leaving timed hold intact.
        let mut session2 = EditSession::default();
        let mut leases2 = GestureLeases::default();
        let key_hold = id::SLIDER_KEYS;
        let wheel = id::WHEEL;
        leases2.hold_key(key_hold);
        leases2.hold_until(wheel, t0 + Duration::from_millis(500));
        session2.edit_gesture(key_hold, None, |r| r.contrast = 15.0);

        let expired = leases2.tick(t0 + Duration::from_millis(100), false, true);
        assert_eq!(expired, vec![key_hold]);
        for id in expired {
            assert!(session2.finish_gesture_if(id));
        }
        assert!(leases2.contains(wheel), "timed hold survives focus loss");
        assert!(!leases2.contains(key_hold));
        assert_eq!(session2.current_gesture(), None);
        assert!(!session2.history().in_gesture());
        assert_eq!(session2.history().steps().1, 1);
    }

    /// Scenario 6: save-while-held then cancel preserves save/dirty/history invariants.
    #[test]
    fn save_while_held_then_cancel_preserves_save_dirty_and_history_invariants() {
        let mut session = EditSession::default();
        session.open(Opening {
            recipe: Recipe::default(),
            stored: Stored::Nothing,
        });
        assert!(!session.save_state().needs_save());

        // Start a gesture from a clean state.
        let drag = GestureId::next();
        session.edit_gesture(drag, None, |r| r.exposure = 2.0);
        assert!(session.save_state().needs_save());
        assert_eq!(session.current_gesture(), Some(drag));

        // Save begins & completes while the gesture is still held.
        let saving = session.begin_save().expect("dirty edit saves");
        assert_eq!(saving.recipe.exposure, 2.0);
        assert!(matches!(saving.history_update(), HistoryUpdate::Replace(h) if h.steps.len() == 1));
        assert!(session.finish_save(saving.ticket, Ok(())));
        assert!(!session.save_state().needs_save());

        // Cancel the held gesture: recipe reverts, edit becomes dirty again,
        // and the next save replaces the stored History with an empty one.
        assert!(session.cancel_gesture_id(drag));
        assert_eq!(session.recipe().exposure, 0.0);
        assert_eq!(session.current_gesture(), None);
        assert_session_gesture_invariant(&session);
        assert!(session.save_state().needs_save());

        let saving_after = session
            .begin_save()
            .expect("cancelled after save must re-save");
        assert_eq!(saving_after.recipe.exposure, 0.0);
        assert!(
            matches!(saving_after.history_update(), HistoryUpdate::Replace(h) if h.steps.is_empty()),
            "must replace the stored History that recorded the cancelled gesture"
        );
        assert!(session.finish_save(saving_after.ticket, Ok(())));
        assert!(!session.save_state().needs_save());
    }
}
