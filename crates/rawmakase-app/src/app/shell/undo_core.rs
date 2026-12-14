//! Headless cross-module undo synchronization and application on [`AppCore`].
use crate::app::core::AppCore;
use crate::app::library::core::LibraryCore;
use crate::app::library::place::Place;
use crate::app::library::undo_commands::CollectionTreeCommand;
use crate::app::shell::undo_log::Command;
use crate::app::work_core::{DEADLINE, Flushed};
use crate::catalog::PhotoId;
use crate::edit_session::history::{Recorded, Step};
use crate::session::Module;
use anyhow::Result;
use std::time::Instant;

/// Low-level outcome of [`AppCore::apply_core_command`], shared by both
/// headless callers ([`AppCore::step_undo_core`]) and GUI frontends (`Editor`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreUndoOutcome {
    /// Applied completely in place.
    Applied,
    /// Applied an in-place Develop History/recipe restore; a GUI frontend
    /// should clear hover preview, ensure analysis, and schedule a render.
    AppliedDevelopInPlace,
    /// Applied a Library metadata command made while `PhotoId` was open in
    /// Develop, and that photo is not currently open so the frontend should
    /// open it.
    AppliedOpenDevelop(PhotoId),
    /// Applied a Library metadata command that also restored photos' develop
    /// edits; a GUI frontend should refresh their previews and reopen the
    /// photo open in Develop if it is among them.
    AppliedRefreshEdits(Vec<PhotoId>),
    /// Writing to the catalog failed (error reported in `AppCore::messages`).
    Failed,
    /// The command can never be applied (a People step taken before all face data
    /// was deleted, in another window say): said in `AppCore::messages`, and let go
    /// of rather than put back on its stack, where it would stand in front of the
    /// older steps.
    Dropped,
    /// Requires frontend orchestration (`Command::Sync`, `Command::Develop`
    /// carrying Auto Sync `synced` edits, or a closed Develop photo).
    NeedsFrontend,
}

/// Outcome of a headless [`AppCore::step_undo_core`] call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoStepOutcome {
    /// Nothing was available to undo/redo, catalog writes are held, or writing failed.
    Nothing,
    /// A Library or in-place Develop command was applied.
    Applied,
    /// The command requires a frontend to open another photo or restore Auto Sync
    /// edits; the command was left on its stack (unless already written for
    /// [`CoreUndoOutcome::AppliedOpenDevelop`]).
    NeedsFrontend,
    /// A Library metadata command applied, and a frontend should show `PhotoId`
    /// in Develop.
    NeedsDevelopPhoto(PhotoId),
}

impl AppCore {
    /// Drains newly recorded Develop changes and all pending Library undo
    /// queues into `self.undo_log`, ordered by sequence number.
    ///
    /// Returns the drained Develop [`Recorded`] list so a frontend with
    /// Auto Sync can forward them before the next batch.
    pub fn sync_undo_core(&mut self) -> Vec<Recorded> {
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
                    .take_people_done()
                    .into_iter()
                    .map(|change| (change.sequence, Command::People(Box::new(change)))),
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

    pub fn can_undo_core(&self) -> bool {
        self.undo_log.can_undo()
    }

    pub fn can_redo_core(&self) -> bool {
        self.undo_log.can_redo()
    }

    /// Whether applying `command` writes to the catalog and therefore requires
    /// flushing any pending Develop edit before writing.
    pub fn command_needs_flush_before_apply(command: &Command) -> bool {
        matches!(
            command,
            Command::CollectionTree(_)
                | Command::Metadata { .. }
                | Command::Collection(_)
                | Command::SmartRules(_)
                | Command::Descriptive(_)
                | Command::Keywords(_)
                | Command::People(_)
                | Command::Stack(_)
        )
    }

    /// Single authoritative implementation for applying core Library commands
    /// and in-place non-synced Develop commands.
    ///
    /// Callers must flush any dirty Develop edit before calling this when
    /// [`Self::command_needs_flush_before_apply`] returns `true`.
    pub fn apply_core_command(&mut self, command: &mut Command, redo: bool) -> CoreUndoOutcome {
        let verb = if redo { "Redo" } else { "Undo" };
        match command {
            Command::CollectionTree(change) => self.apply_tree_core(change, redo),
            Command::Metadata { change, develop } => {
                let (values, place) = if redo {
                    (&change.after, &change.place_after)
                } else {
                    (&change.before, &change.place_before)
                };
                self.apply_library_core(verb, &change.summary, place, *develop, |library| {
                    library.set_metadata(values)
                })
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
                self.apply_library_core(verb, &change.summary, place, None, |library| {
                    library
                        .put_back_members(collection, add, &remove, positions)
                        .map(|_| ())
                })
            }
            Command::SmartRules(change) => {
                let rules = if redo {
                    Some(&change.after)
                } else {
                    change.before.as_ref()
                };
                let collection = change.collection;
                self.apply_library_core(verb, &change.summary, &change.place, None, |library| {
                    library.put_back_smart_rules(collection, rules)
                })
            }
            Command::Descriptive(change) => {
                let (values, other, ratings, ratings_other, edits, expected, place) = if redo {
                    (
                        &change.after,
                        &change.before,
                        &change.ratings_after,
                        &change.ratings_before,
                        &change.edits_after,
                        &change.edits_before,
                        &change.place_after,
                    )
                } else {
                    (
                        &change.before,
                        &change.after,
                        &change.ratings_before,
                        &change.ratings_after,
                        &change.edits_before,
                        &change.edits_after,
                        &change.place_before,
                    )
                };
                let edited_ids: Vec<PhotoId> = edits.iter().map(|e| e.photo).collect();
                let mut left = Vec::new();
                let mut listed = Ok(());
                let outcome =
                    self.apply_library_core(verb, &change.summary, place, None, |library| {
                        let restored = library.restore_descriptive_with_edits(
                            values,
                            other,
                            ratings,
                            ratings_other,
                            edits,
                            expected,
                        )?;
                        left = restored.value;
                        listed = restored.listed;
                        Ok(())
                    });
                // A photo whose edit was left is no part of the command from
                // then on: Redo, or Undo again, leaves it too.
                change.edits_before.retain(|e| !left.contains(&e.photo));
                change.edits_after.retain(|e| !left.contains(&e.photo));
                // Undo applied only in part, or not shown, says so until
                // dismissed, with the photos it left.
                let mut problems = Vec::new();
                if !left.is_empty() {
                    problems.push(format!(
                        "Develop edits of {} left as they are",
                        crate::app::formatting::plural(left.len(), "photo", "photos")
                    ));
                }
                if let Err(e) = &listed {
                    problems.push(format!("the catalog could not be read again: {e:#}"));
                }
                if !problems.is_empty()
                    && let Some(library) = &self.library
                {
                    let paths: Vec<String> = left
                        .iter()
                        .filter_map(|id| library.photo(*id))
                        .map(|p| format!("{}: edited since; its edit is kept", p.path.display()))
                        .collect();
                    self.messages.fail_with_detail(
                        format!("{verb} {} · {}", change.summary, problems.join(" · ")),
                        paths.join("\n"),
                    );
                }
                // Only the photos whose edits went back are shown again.
                let edited_ids: Vec<PhotoId> = edited_ids
                    .into_iter()
                    .filter(|id| !left.contains(id))
                    .collect();
                if outcome == CoreUndoOutcome::Applied && !edited_ids.is_empty() {
                    CoreUndoOutcome::AppliedRefreshEdits(edited_ids)
                } else {
                    outcome
                }
            }
            Command::Keywords(change) => {
                let (rows, other) = if redo {
                    (&change.change.after, &change.change.before)
                } else {
                    (&change.change.before, &change.change.after)
                };
                self.apply_library_core(verb, &change.summary, &change.place, None, |library| {
                    library.restore_keywords(rows, other)
                })
            }
            Command::People(change) => {
                let (rows, other) = if redo {
                    (&change.change.after, &change.change.before)
                } else {
                    (&change.change.before, &change.change.after)
                };
                let mut gone = false;
                let outcome = self.apply_library_core(
                    verb,
                    &change.summary,
                    &change.place,
                    None,
                    |library| {
                        let restored = library.restore_people(rows, other);
                        gone = restored
                            .as_ref()
                            .is_err_and(|e| e.is::<crate::catalog::FaceDataDeleted>());
                        restored
                    },
                );
                // Refused for good: all face data was deleted since, in another window.
                if gone {
                    CoreUndoOutcome::Dropped
                } else {
                    outcome
                }
            }
            Command::Stack(change) => {
                let (state, place) = if redo {
                    (&change.after, &change.place_after)
                } else {
                    (&change.before, &change.place_before)
                };
                self.apply_library_core(verb, &change.summary, place, None, |library| {
                    library.restore_stacks(state)
                })
            }
            Command::Develop {
                photo,
                history,
                source,
                change,
                synced,
            } => {
                // Commands carrying Auto Sync edits on other photos must restore
                // those photos first in the frontend; never drop `synced`.
                if synced.is_some() {
                    return CoreUndoOutcome::NeedsFrontend;
                }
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
                    // Not a change of its own for the log.
                    self.document.edit.take_recorded();
                    self.edited();
                    self.messages.note(format!("{verb} in Develop"));
                    CoreUndoOutcome::AppliedDevelopInPlace
                } else {
                    CoreUndoOutcome::NeedsFrontend
                }
            }
            Command::Sync(_) => CoreUndoOutcome::NeedsFrontend,
        }
    }

    /// Headless Undo (`redo == false`) or Redo (`redo == true`) for Library
    /// commands and in-place non-synced Develop edits.
    pub fn step_undo_core(&mut self, redo: bool) -> UndoStepOutcome {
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
        if Self::command_needs_flush_before_apply(&command)
            && self.flush_dirty_edit_by(Instant::now() + DEADLINE) != Flushed::Saved
        {
            if redo {
                self.undo_log.push_redo(command);
            } else {
                self.undo_log.push_undo(command);
            }
            return UndoStepOutcome::Nothing;
        }
        if matches!(
            &command,
            Command::Descriptive(c) if !c.edits_before.is_empty() || !c.edits_after.is_empty()
        ) {
            if redo {
                self.undo_log.push_redo(command);
            } else {
                self.undo_log.push_undo(command);
            }
            return UndoStepOutcome::NeedsFrontend;
        }
        let core_outcome = self.apply_core_command(&mut command, redo);
        let (applied, outcome) = match core_outcome {
            CoreUndoOutcome::Applied
            | CoreUndoOutcome::AppliedDevelopInPlace
            | CoreUndoOutcome::AppliedRefreshEdits(_) => (true, UndoStepOutcome::Applied),
            CoreUndoOutcome::AppliedOpenDevelop(id) => {
                (true, UndoStepOutcome::NeedsDevelopPhoto(id))
            }
            CoreUndoOutcome::Failed => (false, UndoStepOutcome::Nothing),
            CoreUndoOutcome::NeedsFrontend => (false, UndoStepOutcome::NeedsFrontend),
            CoreUndoOutcome::Dropped => {
                self.sync_command_revision();
                return UndoStepOutcome::Nothing;
            }
        };
        match (redo, applied) {
            (false, true) | (true, false) => self.undo_log.push_redo(command),
            (false, false) | (true, true) => self.undo_log.push_undo(command),
        }
        self.sync_command_revision();
        outcome
    }

    fn apply_tree_core(
        &mut self,
        change: &mut CollectionTreeCommand,
        redo: bool,
    ) -> CoreUndoOutcome {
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

    fn apply_library_core(
        &mut self,
        verb: &str,
        summary: &str,
        place: &Place,
        develop: Option<PhotoId>,
        write: impl FnOnce(&mut LibraryCore) -> Result<()>,
    ) -> CoreUndoOutcome {
        let Some(library) = self.library.as_mut() else {
            return CoreUndoOutcome::Failed;
        };
        if let Err(e) = write(library) {
            self.messages.fail(format!("{verb} failed: {e}"));
            return CoreUndoOutcome::Failed;
        }
        let outcome = match develop {
            Some(photo) => {
                if self.document.catalog_photo == Some(photo) && self.document.path.is_some() {
                    self.module = Module::Develop;
                    if let Some(library) = &mut self.library {
                        library.make_active(photo);
                    }
                    CoreUndoOutcome::Applied
                } else {
                    CoreUndoOutcome::AppliedOpenDevelop(photo)
                }
            }
            None => {
                self.module = Module::Library;
                if let Some(library) = &mut self.library {
                    library.go_to_place(place);
                }
                CoreUndoOutcome::Applied
            }
        };
        self.messages.note(format!("{verb} {summary}"));
        outcome
    }
}
