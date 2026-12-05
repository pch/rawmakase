//! The Basic panel's Treatment and the B&W panel's Auto. Each runs during an edit
//! frame, which records it as one History step under the name it gives.
use crate::app::{Editor, history::Step};
use crate::model::recipe::{Recipe, Treatment};

pub(in crate::app) use crate::app::preferences::session::FirstConversion;
pub(in crate::app) use rawmakase_app::app::develop::controllers::PhotoColors;

impl Editor {
    /// The open photo's colors, once it is decoded.
    pub(in crate::app) fn photo_colors(&self) -> Option<PhotoColors> {
        self.core.photo_colors_core()
    }

    /// Lightroom's Treatment switcher, and V: converting to black & white applies
    /// the Auto mix the first time, if the preference asks for it. Called during an
    /// edit frame, which records the change as one History step under this name.
    /// While the photo is still decoding, a conversion that needs the Auto mix waits
    /// for it ([`Editor::finish_pending_treatment`]).
    pub(in crate::app) fn set_treatment(&mut self, treatment: Treatment) {
        let Some(prepared) = self.core.prepare_treatment_core(treatment, false) else {
            return;
        };
        self.change_edit(Some(Step::new(prepared.step_name, "")), |recipe| {
            rawmakase_app::app::develop::controllers::apply_treatment_choice(
                recipe, treatment, &prepared,
            );
        });
    }

    /// Converts as asked while the photo was decoding, once it is decoded.
    /// Runs outside an edit frame (driven from [`Editor::tick`]), recording one
    /// named History step via [`Editor::change_edit`].
    pub(in crate::app) fn finish_pending_treatment(&mut self) {
        if self.core.document.full().is_none() {
            return;
        }
        let Some(pending) = self.core.document.pending_treatment.as_ref() else {
            return;
        };
        if pending.recipe != *self.core.document.edit.recipe() {
            self.core.document.pending_treatment = None;
            return;
        }
        let treatment = pending.treatment;
        let Some(prepared) = self.core.prepare_treatment_core(treatment, true) else {
            return;
        };
        self.change_edit(Some(Step::new(prepared.step_name, "")), |recipe| {
            rawmakase_app::app::develop::controllers::apply_treatment_choice(
                recipe, treatment, &prepared,
            );
        });
    }

    /// Keeps the Treatment of `recipe` with a newly chosen profile (see
    /// [`TreatmentChoice::follow_profile_treatment`]) so profile selection and
    /// its treatment transition commit in one History step.
    pub(in crate::app) fn apply_profile_treatment(
        &self,
        recipe: &mut Recipe,
        old: Option<&crate::camera_profiles::CameraProfile>,
    ) {
        self.core.apply_profile_treatment_core(recipe, old);
    }

    /// Keeps the Treatment with a newly chosen profile as a standalone edit.
    #[cfg(test)]
    #[allow(dead_code)]
    pub(in crate::app) fn follow_profile_treatment(
        &mut self,
        old: Option<&crate::camera_profiles::CameraProfile>,
    ) {
        let mut draft = self.core.document.edit.recipe().clone();
        self.apply_profile_treatment(&mut draft, old);
        self.change_edit(None, |r| *r = draft);
    }

    /// V: switches between Color and Black & White.
    pub(in crate::app) fn toggle_treatment(&mut self) {
        // A conversion still waiting for the photo counts as done: V again cancels it.
        let shown = self.core.document.pending_treatment.take().map_or_else(
            || self.core.document.edit.recipe().treatment(),
            |p| p.treatment,
        );
        self.set_treatment(match shown {
            Treatment::Color => Treatment::BlackWhite,
            Treatment::BlackWhite => Treatment::Color,
        });
    }

    /// The B&W panel's Auto: sets the black & white mix from the photo's colors
    /// as one History step.
    pub(in crate::app) fn auto_black_white_mix(&mut self) {
        let Some(colors) = self.photo_colors() else {
            return;
        };
        let mix = colors
            .auto_mix()
            .for_recipe(self.core.document.edit.recipe());
        if self.core.document.edit.recipe().effects.gray_mix != mix {
            self.change_edit(Some(Step::new("Black & White Mix", "Auto")), |r| {
                r.effects.gray_mix = mix;
            });
        }
    }
}

#[cfg(test)]
#[path = "treatment_editor_tests.rs"]
mod editor_tests;
