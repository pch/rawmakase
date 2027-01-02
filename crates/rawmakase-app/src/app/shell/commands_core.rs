//! Headless command state inspection and core command execution on [`AppCore`].
use crate::app::core::AppCore;
use crate::app::library::undo_commands::Edit;
use crate::app::shell::commands::reply::{
    BuildProgress, Curves, MaskComponentState, MaskState, Outcome, State,
};
use crate::app::shell::commands::types::{
    Action, Command, Error, Operation, PROTOCOL, Param, PhotoTarget, Result, Target,
};
use crate::app::shell::undo_core::UndoStepOutcome;
use crate::catalog::{Photo, PhotoId};
use crate::edit_session::save_state::SaveState;
use crate::session::Module;
use std::collections::BTreeMap;

/// Result of attempting to execute a [`Command`] headlessly on [`AppCore`].
pub enum CoreCommandOutcome {
    /// Handled completely by [`AppCore`] without needing a GUI frontend.
    Handled(Result<Outcome>),
    /// Applied on [`AppCore`] (never re-execute the command), and the frontend
    /// should open `PhotoId` in Develop to show where the undone/redone command
    /// took place.
    HandledOpenDevelop(PhotoId),
    /// Requires a GUI frontend (`Editor` or native app) to execute.
    Frontend(Command),
}

/// Optional view-only fields supplied by a GUI frontend when building
/// [`State`] via [`AppCore::command_state_core`].
#[derive(Default)]
pub struct ViewCommandState {
    pub mixer_adjust: usize,
    pub modal: bool,
    pub selected_mask: Option<usize>,
    pub exporting: bool,
    pub selection_running: bool,
    pub output_waits: Option<&'static str>,
}

/// The photos a name stands for: the filename or the path, in any case, with or
/// without the extension; else the ones whose name contains it. A master wins
/// over its virtual copies, which share its filename.
pub fn find_photos<'a>(photos: &'a [Photo], name: &str) -> Vec<&'a Photo> {
    let wanted = name.trim().to_lowercase();
    let by_path = wanted.contains(['/', '\\']);
    let text = |p: &Photo| {
        if by_path {
            p.path.to_string_lossy().to_lowercase()
        } else {
            p.filename.to_lowercase()
        }
    };
    let stem = |p: &Photo| {
        std::path::Path::new(&text(p))
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
    };
    let pick = |matching: &dyn Fn(&Photo) -> bool| -> Vec<&'a Photo> {
        let all: Vec<&Photo> = photos.iter().filter(|p| matching(p)).collect();
        let masters: Vec<&Photo> = all.iter().copied().filter(|p| p.master.is_none()).collect();
        if masters.is_empty() { all } else { masters }
    };
    if wanted.is_empty() {
        return Vec::new();
    }
    let exact = pick(&|p| text(p) == wanted || (!by_path && stem(p).as_deref() == Some(&wanted)));
    if exact.is_empty() {
        pick(&|p| text(p).contains(&wanted))
    } else {
        exact
    }
}

/// Result of [`AppCore::command_metadata_core`].
pub enum CoreMetadataOutcome {
    /// Applied on `AppCore`; carries `(resolved_target_id, next_photo_to_open)`.
    Applied {
        target: Option<PhotoId>,
        next: Option<PhotoId>,
    },
    /// Library is currently in Compare or Survey view, where the active pane
    /// photo is owned by the frontend (`edit_shown`).
    NeedsFrontend,
}

impl AppCore {
    /// The open module's panels as drawn: all hidden while whole-window mode
    /// hides the chrome, whatever layout is kept for them.
    pub fn shown_panels_core(&self) -> crate::session::PanelLayout {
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
    pub fn open_failed_core(&self) -> Option<PhotoId> {
        (self.module == Module::Develop
            && self.document.failed.is_some()
            && !self.document.loading())
        .then_some(self.document.catalog_photo)
        .flatten()
    }

    /// Captures the full command-protocol [`State`] snapshot directly from
    /// [`AppCore`], combining headless domain state with optional frontend
    /// view fields (`view`).
    pub fn command_state_core(&mut self, view: ViewCommandState) -> State {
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
                let components = mask
                    .components
                    .iter()
                    .enumerate()
                    .map(|(c_index, comp)| {
                        use crate::model::masks::{MaskOp, MaskShape};
                        let op = match comp.op {
                            MaskOp::Add => "add",
                            MaskOp::Subtract => "subtract",
                            MaskOp::Intersect => "intersect",
                        };
                        let (kind, invert) = match &comp.shape {
                            MaskShape::EntireImage => ("entire_image", comp.invert),
                            MaskShape::Brush { .. } => ("brush", comp.invert),
                            MaskShape::Linear { .. } => ("linear", comp.invert),
                            MaskShape::Radial { .. } => ("radial", comp.invert),
                            MaskShape::ColorRange { .. } => ("color_range", comp.invert),
                            MaskShape::LuminanceRange { .. } => ("luminance_range", comp.invert),
                            MaskShape::DepthRange { .. } => ("depth_range", comp.invert),
                            MaskShape::Bitmap(b) => {
                                use crate::app::develop::tools::subject_mask::types::{
                                    Feature, feature_of,
                                };
                                match feature_of(b, comp.invert) {
                                    Feature::Background => ("background", false),
                                    Feature::Subject => ("subject", false),
                                    Feature::Sky => ("sky", comp.invert),
                                    Feature::Object => ("object", comp.invert),
                                }
                            }
                        };
                        MaskComponentState {
                            index: c_index,
                            op,
                            kind,
                            invert,
                            invert_after: comp.invert_after,
                        }
                    })
                    .collect();
                MaskState {
                    index,
                    name: mask.name.clone(),
                    hidden: mask.hidden,
                    invert: mask.invert,
                    components,
                    white_balance: if mask.adjust.white_balance.is_some() {
                        "kelvin"
                    } else {
                        "relative"
                    },
                    values,
                }
            })
            .collect();
        let (profile, profile_amount) = if develop {
            crate::app::shell::commands::profile::current_state(
                &recipe,
                self.document.metadata.as_ref(),
                &self.document.profile_groups,
            )
        } else {
            (None, None)
        };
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
            profile,
            profile_amount,
            values,
            crop: develop.then_some(recipe.crop),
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
            selection_running: view.selection_running,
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

    pub fn check_target_core(&self, target: &Target) -> Result<()> {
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

    pub fn require_presets_core(&self) -> Result<()> {
        if !self.presets.scanned {
            return Err(Error::new("not_ready", "Presets are still loading"));
        }
        Ok(())
    }

    pub fn require_develop_core(&self) -> Result<()> {
        if self.module == Module::Library || self.document.metadata.is_none() {
            return Err(Error::new("no_document", "Open a photo in Develop first"));
        }
        if self.document.loading() || self.document.full().is_none() {
            return Err(Error::new("not_ready", "The photo is still loading"));
        }
        Ok(())
    }

    /// Single authoritative implementation of metadata command edits on
    /// [`AppCore`]: honours explicit `photo` first, otherwise targets the open
    /// Develop photo, the active Loupe photo, or the Library Grid selection.
    /// Returns [`CoreMetadataOutcome::NeedsFrontend`] when Library is in
    /// Compare or Survey view so the frontend applies its view-specific target.
    pub fn command_metadata_core(
        &mut self,
        edit: Edit,
        photo: Option<PhotoId>,
        advance: bool,
    ) -> Result<CoreMetadataOutcome> {
        let is_library = self.module == Module::Library;
        // A MIDI device's or a control adapter's edit names no photo; the
        // selection it would go to is hidden behind the People view.
        if photo.is_none() && is_library && self.library.as_ref().is_some_and(|l| l.people_open()) {
            return Err(Error::new(
                "people_view",
                "The People view hides the photos: choose one in the grid",
            ));
        }
        let id = photo.or(if is_library {
            None
        } else {
            self.document.catalog_photo
        });
        let (next, mut messages) = {
            let library = self
                .library
                .as_mut()
                .ok_or_else(|| Error::new("no_catalog", "No catalog is open"))?;
            let next = if let Some(id) = id {
                library.edit_metadata(id, edit, advance)
            } else if is_library {
                match (library.view(), library.selection.active) {
                    (
                        crate::app::library::core::View::Compare
                        | crate::app::library::core::View::Survey,
                        _,
                    ) => {
                        return Ok(CoreMetadataOutcome::NeedsFrontend);
                    }
                    (crate::app::library::core::View::Loupe, Some(active)) => {
                        library.edit_metadata(active, edit, advance).map(|_| None)
                    }
                    _ => library.edit_selection(edit, advance).map(|_| None),
                }
            } else {
                return Err(Error::new("no_document", "No catalog photo is open"));
            };
            let next = next.map_err(|e| Error::new("save_failed", e.to_string()))?;
            (next, std::mem::take(&mut library.messages))
        };
        self.messages.absorb(&mut messages);
        Ok(CoreMetadataOutcome::Applied { target: id, next })
    }

    /// Single authoritative implementation of `Operation::Search` on
    /// [`AppCore`]: updates the search query, enables filters, and re-filters
    /// [`LibraryCore`](crate::app::library::core::LibraryCore).
    pub fn command_search_core(&mut self, text: String) -> Result<Outcome> {
        let library = self
            .library
            .as_mut()
            .ok_or_else(|| Error::new("no_catalog", "No catalog is open"))?;
        library.set_search_query(text.clone());
        Ok(Outcome::Search { query: text })
    }

    /// Single authoritative implementation of Library-mode navigation
    /// (`Operation::Navigate` while in Library).
    pub fn command_navigate_library_core(&mut self, step: i32) -> Result<Outcome> {
        let library = self
            .library
            .as_mut()
            .ok_or_else(|| Error::new("no_catalog", "No catalog is open"))?;
        let next = library
            .selected()
            .and_then(|id| library.navigate(id, step))
            .ok_or_else(|| Error::new("end_of_list", "No next photo in this direction"))?;
        library.make_active(next);
        Ok(Outcome::Empty)
    }

    /// Checks `target` for `operation`, validating an explicit `photo_id`
    /// against the catalog for Library metadata commands rather than against
    /// `document.catalog_photo`.
    pub fn check_command_target_core(&self, operation: &Operation, target: &Target) -> Result<()> {
        let library_metadata = self.module == Module::Library
            && match operation {
                Operation::Metadata { .. } => true,
                Operation::Action(a) => a.metadata().is_some(),
                _ => false,
            };
        let mut checked = target.clone();
        if library_metadata && let Some(id) = target.photo_id {
            if !self.library.as_ref().is_some_and(|l| l.photo(id).is_some()) {
                return Err(Error::new("not_found", "No catalog photo has this ID"));
            }
            checked.photo_id = None;
        }
        self.check_target_core(&checked)
    }

    /// Executes headless core operations directly on [`AppCore`], returning
    /// [`CoreCommandOutcome::Frontend`] for UI-dependent operations.
    pub fn execute_core_operation(&mut self, command: Command) -> CoreCommandOutcome {
        self.sync_command_revision();
        if let Err(error) = self.check_command_target_core(&command.operation, &command.target) {
            return CoreCommandOutcome::Handled(Err(error));
        }
        match command.operation {
            Operation::State | Operation::Wait(..) => {
                CoreCommandOutcome::Handled(Ok(Outcome::Empty))
            }
            Operation::Action(action @ (Action::Undo | Action::Redo)) => {
                let outcome = self.step_undo_core(action == Action::Redo);
                match outcome {
                    UndoStepOutcome::Applied => CoreCommandOutcome::Handled(Ok(Outcome::Empty)),
                    UndoStepOutcome::Nothing => CoreCommandOutcome::Handled(Err(Error::new(
                        "history_unavailable",
                        "No history step could be applied",
                    ))),
                    UndoStepOutcome::NeedsDevelopPhoto(id) => {
                        CoreCommandOutcome::HandledOpenDevelop(id)
                    }
                    UndoStepOutcome::NeedsFrontend => CoreCommandOutcome::Frontend(Command {
                        operation: Operation::Action(action),
                        target: command.target,
                    }),
                }
            }
            Operation::Metadata { edit, advance } => {
                match self.command_metadata_core(edit.clone(), command.target.photo_id, advance) {
                    Ok(CoreMetadataOutcome::Applied { .. }) => {
                        self.sync_undo_core();
                        CoreCommandOutcome::Handled(Ok(Outcome::Empty))
                    }
                    Ok(CoreMetadataOutcome::NeedsFrontend) => {
                        CoreCommandOutcome::Frontend(Command {
                            operation: Operation::Metadata { edit, advance },
                            target: command.target,
                        })
                    }
                    Err(e) => CoreCommandOutcome::Handled(Err(e)),
                }
            }
            Operation::Search(text) => CoreCommandOutcome::Handled(self.command_search_core(text)),
            Operation::Navigate(step) => {
                if self.module == Module::Library {
                    CoreCommandOutcome::Handled(self.command_navigate_library_core(step))
                } else {
                    // Develop navigation must save and open the next photo.
                    CoreCommandOutcome::Frontend(Command {
                        operation: Operation::Navigate(step),
                        target: command.target,
                    })
                }
            }
            other => CoreCommandOutcome::Frontend(Command {
                operation: other,
                target: command.target,
            }),
        }
    }

    /// Resolves a [`PhotoTarget`] against the open catalog headlessly using
    /// [`find_photos`], matching desktop command semantics.
    pub fn resolve_photo_target(&self, target: PhotoTarget) -> Result<PhotoId> {
        let library = self
            .library
            .as_ref()
            .ok_or_else(|| Error::new("no_catalog", "No catalog is open"))?;
        let id = match target {
            PhotoTarget::Id(id) => id,
            PhotoTarget::Name(name) => match find_photos(library.session.photos(), &name)[..] {
                [] => return Err(Error::new("not_found", "No photo matches this name")),
                [photo] => photo.id,
                ref many => {
                    return Err(Error::new(
                        "ambiguous",
                        format!("{} photos match; use a catalog ID", many.len()),
                    ));
                }
            },
        };
        if library.photo(id).is_some() {
            Ok(id)
        } else {
            Err(Error::new("not_found", "No photo has this ID"))
        }
    }
}
