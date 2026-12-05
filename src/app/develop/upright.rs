//! The Transform panel's Upright analysis, run off the UI thread.
use crate::app::Editor;
use crate::model::recipe::Recipe;
pub(in crate::app) use rawmakase_app::app::develop::controllers::upright_inputs as inputs;

impl Editor {
    /// Analyses the open photo for Upright; the corrections arrive as
    /// [`Event::Upright`]. Does nothing while the photo is still decoding.
    pub(in crate::app) fn start_upright(&mut self) {
        self.core.start_upright_core();
    }

    /// Measures what the edit needs from the photo and lacks: a Straighten Auto copied
    /// from another photo, and Upright's corrections.
    pub(in crate::app) fn ensure_analysis(&mut self) {
        self.ensure_straighten();
        self.ensure_upright();
    }

    /// Analyses the photo when an Upright mode is chosen but has no correction yet, as
    /// after undoing to a state from before an analysis, or opening such a photo.
    /// Guided's guides are solved once the other modes' corrections are there to sit
    /// beside its own.
    pub(in crate::app) fn ensure_upright(&mut self) {
        self.core.ensure_upright_core();
    }

    /// Stores Upright's corrections for every mode. The mode was chosen when the analysis
    /// started, so the photo only changes if a mode is selected.
    pub(in crate::app) fn upright_ready(
        &mut self,
        generation: u64,
        analysed: &Recipe,
        result: Result<Vec<[f32; 9]>, String>,
    ) {
        if self
            .core
            .apply_upright_ready_core(generation, analysed, result)
        {
            self.schedule();
        }
    }
}

#[cfg(test)]
#[path = "upright_editor_tests.rs"]
mod editor_tests;
