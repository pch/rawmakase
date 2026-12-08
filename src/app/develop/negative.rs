//! A scanned negative's conversion in Develop: the film base picker's click and
//! what is said of it. The Negative panel draws the controls
//! (`panels::inspector::panels::negative`); its Auto runs as the other Autos do
//! (`develop::auto`, `AutoKind::Negative`).
use crate::app::Editor;
use crate::app::develop::state::Tool;
use crate::develop::FilmBaseRefusal;
use crate::model::negative::grey_before;

/// The Negative panel's History steps are named this, with what changed as their
/// value.
pub(in crate::app) const STEP: &str = "Negative";

/// Why a click of the film base picker read no base, as the panel and the status
/// line say it.
pub(in crate::app) fn refusal_text(refusal: FilmBaseRefusal) -> &'static str {
    match refusal {
        FilmBaseRefusal::Clipped => {
            "That spot is clipped: click the clear film edge, not the light around it"
        }
        FilmBaseRefusal::Dark => "That spot let no light through: click the clear film edge",
        FilmBaseRefusal::Dense => {
            "That spot is denser than the film in the frame: click the clear film edge"
        }
    }
}

impl Editor {
    /// The film base picker's click at (`u`, `v`) of the photo as shown, during the
    /// edit frame: the conversion's base read from the decoded scan there
    /// (`develop::film_base_pick`), as one History step, and the picker put away. The
    /// base becomes the black point and nothing else changes: the levels move onto it
    /// ([`crate::model::negative::NegativeConversion::with_base`]), so the midtones stay
    /// where they were, before Auto or after it. A conversion an earlier release saved
    /// in another decode of the scan is carried into this one's first
    /// ([`crate::model::negative::NegativeConversion::for_photo`]), as the base is read
    /// in it. A patch that holds no base changes nothing and leaves the picker out, and
    /// the panel and the status line say why.
    pub(in crate::app) fn pick_film_base(&mut self, u: f32, v: f32) {
        let Some(im) = self.core.document.full().cloned() else {
            return;
        };
        if self.core.document.edit.recipe().negative.is_none() {
            self.view.set_tool(Tool::None);
            return;
        }
        match crate::develop::film_base_pick(&im, self.core.document.edit.recipe(), u, v) {
            Ok(base) => {
                let mut draft = self.core.document.edit.recipe().clone();
                let mut changed = false;
                let grey = grey_before(draft.camera_exposure);
                if let Some(n) = draft.negative.as_mut() {
                    let current = n.for_photo(&im.metadata);
                    if current.base != base {
                        *n = current.with_base(base, grey);
                        changed = true;
                    }
                }
                if changed {
                    self.change_edit(
                        Some(crate::app::history::Step::new(STEP, "Film Base")),
                        |r| *r = draft,
                    );
                }
                self.view.set_tool(Tool::None);
            }
            Err(refusal) => {
                self.core
                    .messages
                    .warn(format!("Film base not picked. {}", refusal_text(refusal)));
                self.view.film_base_refusal = Some(refusal);
            }
        }
    }
}

#[cfg(test)]
#[path = "negative_editor_tests.rs"]
mod editor_tests;
