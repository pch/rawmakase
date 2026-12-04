//! Headless cross-module undo synchronization and application on [`AppCore`].
use crate::app::core::AppCore;
use crate::app::formatting::plural;
use crate::app::library::core::LibraryCore;
use crate::app::library::place::Place;
use crate::app::library::undo_commands::CollectionTreeCommand;
use crate::app::shell::undo_log::Command;
use crate::catalog::PhotoId;
use crate::edit_session::history::{Recorded, Step};
use crate::session::Module;
use anyhow::Result;

/// Outcome of a headless [`AppCore::step_undo_core`] call.
#[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum UndoStepOutcome {
    /// Nothing was available to undo/redo, or catalog writes are currently held.
    Nothing,
    /// A Library or Develop command was applied in place.
    Applied,
    /// A Develop command belonged to another catalog photo that a frontend must
    /// open before applying; the command was left on the stack.
    NeedsDevelopPhoto(PhotoId),
}

impl AppCore {
    /// Drains newly recorded Develop changes and all pending Library undo
    /// queues into `self.undo_log`, ordered by sequence number.
    ///
    /// Returns the drained Develop [`Recorded`] list so a frontend with
    /// Auto Sync can forward them before the next batch.
    pub(in crate::app) fn sync_undo_core(&mut self) -> Vec<Recorded> {
        let photo = self.document.catalog_photo;
        let history = self.document.edit.history().id();
        let recorded = self.document.edit.take_recorded();
        let mut commands: Vec<(u64, Command)> = recorded
            .iter()
            .cloned()
            .map(|change| {
                (
                    change.sequence,
                    Command::Develop {
                        photo,
                        history,
                        source: self.document.file.clone(),
                        change: Box::new(change),
                        synced: None,
                    },
                )
            })
            .collect();
        if let Some(library) = &mut self.library {
            let develop = if self.module == Module::Library {
                None
            } else {
                photo
            };
            commands.extend(library.take_done().into_iter().map(|change| {
                (
                    change.sequence,
                    Command::Metadata {
                        change: Box::new(change),
                        develop,
                    },
                )
            }));
            commands.extend(
                library
                    .take_collection_done()
                    .into_iter()
                    .map(|change| (change.sequence, Command::Collection(Box::new(change)))),
            );
            commands.extend(
                library
                    .take_tree_done()
                    .into_iter()
                    .map(|change| (change.sequence, Command::CollectionTree(Box::new(change)))),
            );
            commands.extend(
                library
                    .take_stack_done()
                    .into_iter()
                    .map(|change| (change.sequence, Command::Stack(Box::new(change)))),
            );
            commands.extend(
                library
                    .take_keyword_done()
                    .into_iter()
                    .map(|change| (change.sequence, Command::Keywords(Box::new(change)))),
            );
            commands.extend(
                library
                    .take_smart_done()
                    .into_iter()
                    .map(|change| (change.sequence, Command::SmartRules(Box::new(change)))),
            );
            commands.extend(
                library
                    .take_descriptive_done()
                    .into_iter()
                    .map(|change| (change.sequence, Command::Descriptive(Box::new(change)))),
            );
        }
        commands.sort_by_key(|(sequence, _)| *sequence);
        for (_, command) in commands {
            self.undo_log.push(command);
        }
        recorded
    }

    pub(in crate::app) fn can_undo_core(&self) -> bool {
        self.undo_log.can_undo()
    }

    pub(in crate::app) fn can_redo_core(&self) -> bool {
        self.undo_log.can_redo()
    }

    /// Headless Undo (`redo == false`) or Redo (`redo == true`) for Library
    /// commands and in-place Develop edits.
    #[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
    pub(in crate::app) fn step_undo_core(&mut self, redo: bool) -> UndoStepOutcome {
        self.finish_gesture_core();
        self.sync_undo_core();
        if self.activity.holds_catalog_writes() {
            return UndoStepOutcome::Nothing;
        }
        let command = if redo {
            self.undo_log.pop_redo()
        } else {
            self.undo_log.pop_undo()
        };
        let Some(mut command) = command else {
            return UndoStepOutcome::Nothing;
        };
        let verb = if redo { "Redo" } else { "Undo" };
        let outcome = match &mut command {
            Command::CollectionTree(change) => {
                if self.apply_tree_core(change, redo) {
                    UndoStepOutcome::Applied
                } else {
                    UndoStepOutcome::Nothing
                }
            }
            Command::Metadata { change, develop } => {
                let (values, place) = if redo {
                    (&change.after, &change.place_after)
                } else {
                    (&change.before, &change.place_before)
                };
                if self.apply_library_core(verb, &change.summary, place, *develop, |library| {
                    library.set_metadata(values)
                }) {
                    UndoStepOutcome::Applied
                } else {
                    UndoStepOutcome::Nothing
                }
            }
            Command::Collection(change) => {
                let (add, remove, positions, place) = if redo {
                    (
                        &change.added,
                        &change.removed,
                        &change.renumbered_after,
                        &change.place_after,
                    )
                } else {
                    (
                        &change.removed,
                        &change.added,
                        &change.renumbered_before,
                        &change.place_before,
                    )
                };
                let remove: Vec<PhotoId> = remove.iter().map(|m| m.0).collect();
                let collection = change.collection;
                if self.apply_library_core(verb, &change.summary, place, None, |library| {
                    library
                        .put_back_members(collection, add, &remove, positions)
                        .map(|_| ())
                }) {
                    UndoStepOutcome::Applied
                } else {
                    UndoStepOutcome::Nothing
                }
            }
            Command::SmartRules(change) => {
                let rules = if redo {
                    Some(&change.after)
                } else {
                    change.before.as_ref()
                };
                let collection = change.collection;
                if self.apply_library_core(verb, &change.summary, &change.place, None, |library| {
                    library.put_back_smart_rules(collection, rules)
                }) {
                    UndoStepOutcome::Applied
                } else {
                    UndoStepOutcome::Nothing
                }
            }
            Command::Descriptive(change) => {
                let (values, other, ratings, place) = if redo {
                    (
                        &change.after,
                        &change.before,
                        &change.ratings_after,
                        &change.place_after,
                    )
                } else {
                    (
                        &change.before,
                        &change.after,
                        &change.ratings_before,
                        &change.place_before,
                    )
                };
                if self.apply_library_core(verb, &change.summary, place, None, |library| {
                    library.restore_descriptive(values, other, ratings)
                }) {
                    UndoStepOutcome::Applied
                } else {
                    UndoStepOutcome::Nothing
                }
            }
            Command::Keywords(change) => {
                let (rows, other) = if redo {
                    (&change.change.after, &change.change.before)
                } else {
                    (&change.change.before, &change.change.after)
                };
                if self.apply_library_core(verb, &change.summary, &change.place, None, |library| {
                    library.restore_keywords(rows, other)
                }) {
                    UndoStepOutcome::Applied
                } else {
                    UndoStepOutcome::Nothing
                }
            }
            Command::Stack(change) => {
                let (state, place) = if redo {
                    (&change.after, &change.place_after)
                } else {
                    (&change.before, &change.place_before)
                };
                if self.apply_library_core(verb, &change.summary, place, None, |library| {
                    library.restore_stacks(state)
                }) {
                    UndoStepOutcome::Applied
                } else {
                    UndoStepOutcome::Nothing
                }
            }
            Command::Develop {
                photo,
                history,
                source,
                change,
                ..
            } => {
                let (target, at) = if redo {
                    (&change.after, change.at_after)
                } else {
                    (&change.before, change.at_before)
                };
                let same_history = self.document.edit.history().id() == *history;
                let reopened = photo.is_some()
                    && self.document.catalog_photo == *photo
                    && self.document.path.is_some()
                    && self.document.file == *source;
                if same_history || reopened {
                    self.module = Module::Develop;
                    let step = Step::new(verb, "");
                    if same_history {
                        self.document.edit.restore(at, target, step);
                    } else {
                        self.document.edit.set(target, step);
                    }
                    self.document.edit.take_recorded();
                    self.edited();
                    self.messages.note(format!("{verb} in Develop"));
                    UndoStepOutcome::Applied
                } else if let Some(id) = *photo {
                    UndoStepOutcome::NeedsDevelopPhoto(id)
                } else {
                    UndoStepOutcome::Nothing
                }
            }
            Command::Sync(sync) => {
                let Some(library) = self.library.as_mut() else {
                    return UndoStepOutcome::Nothing;
                };
                let side = if redo {
                    crate::app::library::sync::SyncSide::After
                } else {
                    crate::app::library::sync::SyncSide::Before
                };
                let paths: std::collections::HashMap<PhotoId, std::path::PathBuf> = sync
                    .edits
                    .iter()
                    .filter_map(|e| Some((e.id, library.photo(e.id)?.path.clone())))
                    .collect();
                let path = |id: PhotoId| paths.get(&id).cloned();
                match crate::app::library::sync::restore(
                    &mut library.session,
                    &sync.edits,
                    side,
                    path,
                    &[],
                ) {
                    Ok(()) => {
                        library.edits_changed(sync.edits.iter().map(|e| e.id));
                        self.messages.note(format!(
                            "{verb} {} ({})",
                            sync.change.name(),
                            plural(sync.edits.len(), "photo", "photos")
                        ));
                        UndoStepOutcome::Applied
                    }
                    Err(e @ crate::app::library::sync::SyncRestoreError::PhotoRemoved) => {
                        self.messages
                            .fail(format!("{verb} {}: {e}", sync.change.name()));
                        UndoStepOutcome::Applied
                    }
                    Err(e) => {
                        self.messages.fail(format!("{verb} failed: {e}"));
                        UndoStepOutcome::Nothing
                    }
                }
            }
        };
        let applied = outcome == UndoStepOutcome::Applied;
        match (redo, applied) {
            (false, true) | (true, false) => self.undo_log.push_redo(command),
            (false, false) | (true, true) => self.undo_log.push_undo(command),
        }
        self.sync_command_revision();
        outcome
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
    fn apply_tree_core(&mut self, change: &mut CollectionTreeCommand, redo: bool) -> bool {
        let verb = if redo { "Redo" } else { "Undo" };
        let place = if redo {
            change.place_after.clone()
        } else {
            change.place_before.clone()
        };
        let summary = change.summary.clone();
        let tree = &mut change.change;
        self.apply_library_core(verb, &summary, &place, None, |library| {
            library.apply_tree(tree, !redo)
        })
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "headless AppCore API"))]
    fn apply_library_core(
        &mut self,
        verb: &str,
        summary: &str,
        place: &Place,
        develop: Option<PhotoId>,
        write: impl FnOnce(&mut LibraryCore) -> Result<()>,
    ) -> bool {
        let Some(library) = self.library.as_mut() else {
            return false;
        };
        if let Err(e) = write(library) {
            self.messages.fail(format!("{verb} failed: {e:#}"));
            return false;
        }
        if let Some(photo) = develop {
            library.make_active(photo);
        } else {
            self.module = Module::Library;
            library.go_to_place(place);
        }
        self.messages.note(format!("{verb}: {summary}"));
        true
    }
}
