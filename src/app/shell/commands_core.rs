//! Headless command state inspection and core command execution on [`AppCore`].
use crate::app::core::AppCore;
use crate::app::shell::commands::reply::{BuildProgress, Curves, MaskState, Outcome, State};
use crate::app::shell::commands::types::{
    Action, Command, Error, Operation, PROTOCOL, Param, PhotoTarget, Result, Target,
};
use crate::catalog::PhotoId;
use crate::edit_session::save_state::SaveState;
use crate::session::Module;
use std::collections::BTreeMap;

/// Result of attempting to execute a [`Command`] headlessly on [`AppCore`].
#[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
pub(in crate::app) enum CoreCommandOutcome {
    /// Handled completely by [`AppCore`] without needing a GUI frontend.
    Handled(Result<Outcome>),
    /// Requires a GUI frontend (`Editor` or native app) to execute.
    Frontend(Command),
}

/// Optional view-only fields supplied by a GUI frontend when building
/// [`State`] via [`AppCore::command_state_core`].
#[derive(Default)]
pub(in crate::app) struct ViewCommandState {
    pub(in crate::app) mixer_adjust: usize,
    pub(in crate::app) modal: bool,
    pub(in crate::app) selected_mask: Option<usize>,
    pub(in crate::app) exporting: bool,
    pub(in crate::app) output_waits: Option<&'static str>,
}

impl AppCore {
    /// The open module's panels as drawn: all hidden while whole-window mode
    /// hides the chrome, whatever layout is kept for them.
    pub(in crate::app) fn shown_panels_core(&self) -> crate::session::PanelLayout {
        if self.chrome.hidden(self.module) {
            let hidden = crate::session::Visibility::Hidden;
            return crate::session::PanelLayout {
                left: hidden,
                right: hidden,
                filmstrip: hidden,
                presets: hidden,
                adjustments: hidden,
            };
        }
        self.panels.of(self.module)
    }

    /// The photo Develop shows as one it could not open.
    pub(in crate::app) fn open_failed_core(&self) -> Option<PhotoId> {
        (self.module == Module::Develop
            && self.document.failed.is_some()
            && !self.document.loading())
        .then_some(self.document.catalog_photo)
        .flatten()
    }

    /// Captures the full command-protocol [`State`] snapshot directly from
    /// [`AppCore`], combining headless domain state with optional frontend
    /// view fields (`view`).
    pub(in crate::app) fn command_state_core(&mut self, view: ViewCommandState) -> State {
        self.sync_command_revision();
        let develop = self.module == Module::Develop && self.document.metadata.is_some();
        let mut recipe = self.document.edit.recipe().clone();
        let mut values = BTreeMap::new();
        if develop {
            for (name, param) in Param::all() {
                values.insert(name, param.shown(&mut recipe, view.mixer_adjust.min(2)));
            }
        }
        let masks: Vec<MaskState> = recipe
            .masks
            .iter()
            .enumerate()
            .map(|(index, mask)| {
                let values: BTreeMap<String, f32> = Param::NAMED
                    .iter()
                    .filter_map(|(name, param)| {
                        param.local_shown(&mask.adjust).map(|v| ((*name).into(), v))
                    })
                    .collect();
                MaskState {
                    index,
                    name: mask.name.clone(),
                    hidden: mask.hidden,
                    values,
                }
            })
            .collect();
        State {
            protocol: PROTOCOL,
            message: self.messages.line().to_string(),
            mode: if self.module == Module::Library {
                "library"
            } else {
                "develop"
            },
            photo: develop
                .then(|| self.document.path.as_ref().map(|p| p.display().to_string()))
                .flatten(),
            photo_id: develop.then_some(self.document.catalog_photo).flatten(),
            generation: self.document.load_id(),
            revision: self.automation.revision,
            loaded: develop && self.document.full().is_some() && !self.document.loading(),
            open_failed: self.open_failed_core(),
            open_error: self
                .open_failed_core()
                .and_then(|_| self.document.failed.clone()),
            busy: self.activity.is_busy(),
            modal: view.modal,
            black_and_white: develop && recipe.effects.monochrome,
            mixer_channel: ["hue", "sat", "lum"][view.mixer_adjust.min(2)],
            preset: develop
                .then(|| {
                    self.presets
                        .library
                        .presets
                        .iter()
                        .find(|p| !p.name.is_empty() && p.name == recipe.preset_name)
                })
                .flatten()
                .map(|p| crate::presets::display_name(&p.name)),
            values,
            masks,
            tone_curve: Curves {
                rgb: recipe.curve,
                red: recipe.effects.channels[0].clone(),
                green: recipe.effects.channels[1].clone(),
                blue: recipe.effects.channels[2].clone(),
            },
            selected_mask: view.selected_mask,
            exporting: view.exporting,
            building_previews: self
                .preview_builds
                .progress()
                .filter(|p| p.running())
                .map(|p| BuildProgress {
                    done: p.done,
                    total: p.total,
                }),
            auto_running: self.document.auto.is_running(),
            output_waits: view.output_waits,
            treatment_pending: self.document.pending_treatment.is_some(),
            panels: self.shown_panels_core(),
            chrome: if self.chrome.hidden(self.module) {
                "hidden"
            } else {
                "shown"
            },
            save_state: match self.document.edit.save_state() {
                SaveState::Clean => "saved",
                SaveState::Pending(_) => "pending",
                SaveState::Saving { .. } => "saving",
                SaveState::Failed { .. } => "failed",
                SaveState::Protected(_) => "protected",
            },
        }
    }

    pub(in crate::app) fn check_target_core(&self, target: &Target) -> Result<()> {
        if target
            .photo_id
            .is_some_and(|id| self.document.catalog_photo != Some(id))
            || target
                .generation
                .is_some_and(|n| n != self.document.load_id())
            || target
                .revision
                .is_some_and(|n| n != self.automation.revision)
        {
            return Err(Error::new(
                "stale_target",
                "The photo or edit changed; read state again",
            ));
        }
        if target.mask.is_some() && (target.generation.is_none() || target.revision.is_none()) {
            return Err(Error::new(
                "target_required",
                "Mask edits require generation and revision from state",
            ));
        }
        Ok(())
    }

    pub(in crate::app) fn require_presets_core(&self) -> Result<()> {
        if !self.presets.scanned {
            return Err(Error::new("not_ready", "Presets are still loading"));
        }
        Ok(())
    }

    pub(in crate::app) fn require_develop_core(&self) -> Result<()> {
        if self.module == Module::Library || self.document.metadata.is_none() {
            return Err(Error::new("no_document", "Open a photo in Develop first"));
        }
        if self.document.loading() || self.document.full().is_none() {
            return Err(Error::new("not_ready", "The photo is still loading"));
        }
        Ok(())
    }

    /// Executes headless core operations directly on [`AppCore`], returning
    /// [`CoreCommandOutcome::Frontend`] for UI-dependent operations.
    #[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
    pub(in crate::app) fn execute_core_operation(
        &mut self,
        command: Command,
    ) -> CoreCommandOutcome {
        self.sync_command_revision();
        if let Err(error) = self.check_target_core(&command.target) {
            return CoreCommandOutcome::Handled(Err(error));
        }
        match command.operation {
            Operation::State | Operation::Wait(..) => {
                CoreCommandOutcome::Handled(Ok(Outcome::Empty))
            }
            Operation::Action(Action::Undo) => {
                let outcome = self.step_undo_core(false);
                CoreCommandOutcome::Handled(match outcome {
                    crate::app::shell::undo_core::UndoStepOutcome::Applied
                    | crate::app::shell::undo_core::UndoStepOutcome::Nothing => Ok(Outcome::Empty),
                    crate::app::shell::undo_core::UndoStepOutcome::NeedsDevelopPhoto(_) => {
                        Err(Error::new(
                            "frontend_required",
                            "Opening another photo for Undo requires a frontend",
                        ))
                    }
                })
            }
            Operation::Action(Action::Redo) => {
                let outcome = self.step_undo_core(true);
                CoreCommandOutcome::Handled(match outcome {
                    crate::app::shell::undo_core::UndoStepOutcome::Applied
                    | crate::app::shell::undo_core::UndoStepOutcome::Nothing => Ok(Outcome::Empty),
                    crate::app::shell::undo_core::UndoStepOutcome::NeedsDevelopPhoto(_) => {
                        Err(Error::new(
                            "frontend_required",
                            "Opening another photo for Redo requires a frontend",
                        ))
                    }
                })
            }
            Operation::Metadata { edit, advance } => {
                let is_library = self.module == Module::Library;
                let id = if is_library {
                    None
                } else {
                    self.document.catalog_photo
                };
                let Some(library) = self.library.as_mut() else {
                    return CoreCommandOutcome::Handled(Err(Error::new(
                        "no_catalog",
                        "No catalog is open",
                    )));
                };
                let res = if let Some(id) = id {
                    library.edit_metadata(id, edit, advance).map(|_| ())
                } else if is_library {
                    library.edit_selection(edit, advance).map(|_| ())
                } else {
                    return CoreCommandOutcome::Handled(Err(Error::new(
                        "no_document",
                        "No catalog photo is open",
                    )));
                };
                if let Err(e) = res {
                    return CoreCommandOutcome::Handled(Err(Error::new(
                        "save_failed",
                        e.to_string(),
                    )));
                }
                let mut messages = std::mem::take(&mut library.messages);
                self.messages.absorb(&mut messages);
                self.sync_undo_core();
                CoreCommandOutcome::Handled(Ok(Outcome::Empty))
            }
            Operation::Search(text) => {
                let Some(library) = self.library.as_mut() else {
                    return CoreCommandOutcome::Handled(Err(Error::new(
                        "no_catalog",
                        "No catalog is open",
                    )));
                };
                library.set_search_query(text.clone());
                CoreCommandOutcome::Handled(Ok(Outcome::Search { query: text }))
            }
            Operation::Navigate(step) => {
                let Some(library) = self.library.as_mut() else {
                    return CoreCommandOutcome::Handled(Err(Error::new(
                        "no_catalog",
                        "No catalog is open",
                    )));
                };
                let next = library
                    .selected()
                    .and_then(|id| library.navigate(id, step))
                    .or_else(|| library.selected_or_first());
                if let Some(id) = next {
                    library.select(Some(id));
                }
                CoreCommandOutcome::Handled(Ok(Outcome::Empty))
            }
            other => CoreCommandOutcome::Frontend(Command {
                operation: other,
                target: command.target,
            }),
        }
    }

    /// Resolves a [`PhotoTarget`] against the open catalog headlessly.
    #[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
    pub(in crate::app) fn resolve_photo_target(&self, target: PhotoTarget) -> Result<PhotoId> {
        let library = self
            .library
            .as_ref()
            .ok_or_else(|| Error::new("no_catalog", "No catalog is open"))?;
        match target {
            PhotoTarget::Id(id) => {
                if library.photo(id).is_some() {
                    Ok(id)
                } else {
                    Err(Error::new(
                        "not_found",
                        format!("Photo {} is not in the catalog", id.0),
                    ))
                }
            }
            PhotoTarget::Name(name) => {
                let lower = name.to_lowercase();
                let matches: Vec<PhotoId> = library
                    .session
                    .photos()
                    .iter()
                    .filter(|p| p.filename.to_lowercase() == lower)
                    .map(|p| p.id)
                    .collect();
                match matches.as_slice() {
                    [id] => Ok(*id),
                    [] => Err(Error::new("not_found", format!("No photo named “{name}”"))),
                    _ => Err(Error::new(
                        "ambiguous",
                        format!("More than one photo is named “{name}”"),
                    )),
                }
            }
        }
    }
}
