//! The Basic panel's Auto, the White Balance menu's and the Negative panel's,
//! estimated off the UI thread.
pub(crate) use crate::app::develop::auto_kind::AutoSlider;
use crate::app::develop::state::NegativeHolder;
use crate::app::{Editor, history::Step, worker::AutoKind};
use crate::develop::AutoTone;
use crate::model::recipe::Recipe;
use rawmakase_app::app::develop::controllers::auto_inputs as inputs;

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
        self.core.document.auto.invalidate();
        let started_image = self.core.document.auto_started_image.take();
        // The estimate was fitted to the photo as it was when Auto started. If any other
        // setting changed since, it no longer fits, and neither does an error it hit:
        // run again with the edit kept.
        let fitted = self
            .core
            .document
            .auto_input
            .take()
            .or_else(|| result.as_deref().ok().map(|r| inputs(kind, r)));
        let current_inputs = inputs(kind, self.core.document.edit.recipe());
        if fitted.is_some_and(|f| f != current_inputs) {
            self.start_auto(kind);
            return;
        }
        let auto = match result {
            Ok(auto) => auto,
            Err(e) => {
                if kind == AutoKind::Negative {
                    self.view.negative_holder = None;
                }
                self.core.messages.fail(e);
                return;
            }
        };
        if matches!(kind, AutoKind::Settings | AutoKind::Slider(_))
            && started_image == Some(self.core.document.image_generation)
        {
            self.core.document.auto_tone_cache = Some((current_inputs, AutoTone::of(&auto)));
        }
        // A drag still under way is recorded first, so undoing it keeps Auto.
        if self.core.document.edit.history().in_gesture() {
            self.finish_gesture();
        }
        // Apply any remembered crop aspect before snapshotting the recipe so
        // Auto's whole-recipe write preserves the crop as its own prior step.
        self.ensure_aspect_read();
        let step = match kind {
            AutoKind::Settings => Step::new("Auto Settings", ""),
            AutoKind::WhiteBalance => Step::new("White Balance", "Auto"),
            AutoKind::Negative => Step::new("Negative", "Auto"),
            AutoKind::Slider(slider) => slider.step(&auto),
        };
        let mut applied = self.core.document.edit.recipe().clone();
        match kind {
            AutoKind::Settings => {
                AutoTone::of(&auto).apply(&mut applied);
                self.core.document.auto_applied = Some(applied.clone());
                self.core.document.auto_effect.take();
            }
            AutoKind::Slider(slider) => slider.apply(&auto, &mut applied),
            AutoKind::WhiteBalance => apply_white_balance(&auto, &mut applied),
            AutoKind::Negative => {
                apply_negative_levels(&auto, &mut applied);
                self.view.negative_holder = holder_in_crop
                    .then(|| applied.negative.clone())
                    .flatten()
                    .map(|conversion| {
                        NegativeHolder::new(self.core.document.load_id(), &applied, conversion)
                    });
            }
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

/// Auto White Balance's estimate `auto` set on `to`: only the white balance.
pub(in crate::app) use super::auto_kind::{apply_negative_levels, apply_white_balance};

#[cfg(test)]
#[path = "auto_editor_tests.rs"]
mod editor_tests;

#[cfg(test)]
#[path = "auto_slider_editor_tests.rs"]
mod slider_editor_tests;
