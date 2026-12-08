//! The Transform panel's Upright analysis, run off the UI thread.
use crate::app::{Editor, worker::Event};
use crate::model::recipe::Recipe;
use crate::model::transform::UprightMode;

/// What the analysis measures: the photo's orientation and lens correction.
pub(in crate::app) fn inputs(r: &Recipe) -> (u8, bool, bool, crate::model::transform::LensInputs) {
    (
        r.rotation,
        r.flip_x,
        r.flip_y,
        crate::model::transform::LensInputs::of(r),
    )
}

impl Editor {
    /// Analyses the open photo for Upright; the corrections arrive as
    /// [`Event::Upright`]. Does nothing while the photo is still decoding.
    pub(in crate::app) fn start_upright(&mut self) {
        // The full-size image only. The half-size draft a photo opens with does not
        // always give the corrections its full-size image gives, which are the
        // ones an export of a photo never opened works out; and an analysis
        // started on the draft was kept when the full-size image arrived. The
        // full-size image's arrival asks again ([`Self::ensure_analysis`]). A
        // photo opened from its editable preview has only the copy, which is
        // final.
        let Some(im) = self.core.document.largest().cloned() else {
            return;
        };
        let (generation, _) = self.core.document.upright.start();
        let id = self.core.document.load_id();
        let base = self.core.document.edit.recipe().clone();
        let analysed = base.clone();
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let result = Ok(crate::develop::upright::analyse(&im, &base));
                let _ = tx.send(Event::Upright {
                    id,
                    generation,
                    analysed: Box::new(base),
                    result,
                });
            },
            // A panic still sends a result, so Upright does not wait forever.
            move |tx, _| {
                let _ = tx.send(Event::Upright {
                    id,
                    generation,
                    analysed: Box::new(analysed),
                    result: Err("Upright: the analysis failed unexpectedly".to_owned()),
                });
            },
        );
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
        let u = &self.core.document.edit.recipe().upright;
        if !u.needs_analysis() || self.core.document.upright.is_running() {
            return;
        }
        if u.mode == UprightMode::Guided && u.corrections.len() == UprightMode::Guided.code() {
            // Solved for the photo as shown, which saves it with no step.
            if let Some(im) = self.core.document.full().cloned() {
                let mut issue = None;
                self.core.document.edit.store_analysis(|r, shown| {
                    if shown {
                        issue = crate::develop::guided::store(r, &im.metadata);
                    }
                    shown
                });
                if let Some(issue) = issue {
                    self.core.messages.warn(issue.message());
                }
            }
            return;
        }
        self.start_upright();
    }

    /// Stores Upright's corrections for every mode. The mode was chosen when the analysis
    /// started, so the photo only changes if a mode is selected.
    pub(in crate::app) fn upright_ready(
        &mut self,
        generation: u64,
        analysed: &Recipe,
        result: Result<Vec<[f32; 9]>, String>,
    ) {
        if generation != self.core.document.upright.id() {
            return;
        }
        self.core.document.upright.finish(generation);
        // Settings applied meanwhile (a preset, a History step) may bring their own
        // corrections; those win.
        if self.core.document.edit.recipe().upright.corrections != analysed.upright.corrections {
            self.ensure_upright();
            return;
        }
        if inputs(analysed) != inputs(self.core.document.edit.recipe()) {
            self.start_upright();
            return;
        }
        let corrections = match result {
            Ok(c) => c,
            Err(e) => {
                self.core.messages.fail(e);
                return;
            }
        };
        // The analysis is part of the photo, not an edit: every state in History that
        // it fits gets it too, so undoing the mode choice leaves nothing half-applied.
        // States with corrections of their own (imported from Lightroom, or another
        // analysis) keep them.
        let fits = |r: &Recipe| {
            inputs(r) == inputs(analysed) && r.upright.corrections == analysed.upright.corrections
        };
        let metadata = self.core.document.full().map(|im| im.metadata.clone());
        let mut issue = None;
        let mut store = |r: &mut Recipe, shown: bool| {
            if !fits(r) {
                return false;
            }
            let solved = crate::develop::upright::store(r, &corrections, metadata.as_ref());
            // Only the photo as shown speaks in the top bar.
            if shown {
                issue = solved;
            }
            true
        };
        self.core.document.edit.store_analysis(&mut store);
        // A Before copied from the edit before the analysis arrived.
        if let Some(before) = &mut self.core.document.before {
            store(before, false);
        }
        if let Some(issue) = issue {
            self.core.messages.warn(issue.message());
        }
        self.schedule();
    }
}

#[cfg(test)]
#[path = "upright_editor_tests.rs"]
mod editor_tests;
