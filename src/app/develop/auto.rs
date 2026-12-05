//! The Basic panel's Auto, the White Balance menu's and the Negative panel's,
//! estimated off the UI thread.
pub(crate) use crate::app::develop::auto_kind::AutoSlider;
use crate::app::develop::state::NegativeHolder;
use crate::app::{Editor, worker::AutoKind};
use crate::model::recipe::Recipe;

impl Editor {
    /// Whether the tone sliders, Vibrance and Saturation are as Auto last set them and
    /// nothing Auto measures has changed since, so running it again would change nothing. Adjustments Auto does not
    /// measure (curves, presence, color and the like) leave it in effect.
    pub(in crate::app) fn auto_in_effect(&self) -> bool {
        self.core.auto_in_effect_core()
    }

    /// Starts Auto for the open photo; the estimate arrives as [`Event::Auto`]. Does
    /// nothing while the photo is still decoding or an estimate is already running,
    /// nor the Negative panel's for a photo without a conversion.
    pub(in crate::app) fn start_auto(&mut self, kind: AutoKind) {
        self.core.start_auto_core(kind);
    }

    /// Applies an Auto estimate as one History step. Only the fields Auto sets are
    /// taken, so edits made while it ran are kept. The Negative panel's says, beside
    /// its levels, when the crop seemed to hold part of the film holder
    /// (`holder_in_crop`), while the photo, crop and conversion stay as Auto measured
    /// them ([`NegativeHolder::holds`]).
    pub(in crate::app) fn auto_ready(
        &mut self,
        kind: AutoKind,
        result: Result<Box<Recipe>, String>,
        holder_in_crop: bool,
    ) {
        let was_err = result.is_err();
        let Some(auto) = self.core.validate_auto_ready_core(kind, result) else {
            if was_err && kind == AutoKind::Negative {
                self.view.negative_holder = None;
            }
            return;
        };
        // A drag still under way is recorded first, so undoing it keeps Auto.
        if self.core.document.edit.history().in_gesture() {
            self.finish_gesture();
        }
        // Apply any remembered crop aspect before snapshotting the recipe so
        // Auto's whole-recipe write preserves the crop as its own prior step.
        self.ensure_aspect_read();
        let (step, applied) = self.core.build_auto_application_core(kind, &auto);
        if kind == AutoKind::Negative {
            self.view.negative_holder = holder_in_crop
                .then(|| applied.negative.clone())
                .flatten()
                .map(|conversion| {
                    NegativeHolder::new(self.core.document.load_id(), &applied, conversion)
                });
        }
        // With Auto Sync on, the other selected photos get an Auto of their own:
        // the steps before are taken first, so only Auto's is measured.
        self.sync_undo();
        self.auto_sync_measure(kind);
        self.change_edit(Some(step), |r| *r = applied);
        self.sync_undo();
        self.auto_sync_measure_done();
    }
}

#[cfg(test)]
#[path = "auto_editor_tests.rs"]
mod editor_tests;

#[cfg(test)]
#[path = "auto_slider_editor_tests.rs"]
mod slider_editor_tests;
