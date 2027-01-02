//! One undo sequence across Library and Develop, as Lightroom has: Cmd+Z
//! reverses the latest command wherever it was made, after returning to the
//! place it was made in. The History panel keeps its own steps and imported
//! Lightroom history; this log only decides what Cmd+Z and Cmd+Shift+Z do.
//! It lives in memory and is cleared when another catalog opens.
pub(in crate::app) use super::undo_log::{Command, sequence};
use crate::app::Editor;
use crate::app::Module;
use crate::app::history::Step;
use crate::catalog::PhotoId;
use rawmakase_app::app::core::AppCore;
use rawmakase_app::app::shell::undo_core::CoreUndoOutcome;

/// What writing back a Sync's edits came to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SyncRestored {
    Done,
    /// A photo was removed since: nothing to return to.
    UsedUp,
    Failed,
}

#[derive(Clone, Copy, PartialEq)]
enum Direction {
    Undo,
    Redo,
}

impl Editor {
    /// Deletes all face data of the catalog (not undone), and every step of
    /// people's from the undo log with it.
    pub(in crate::app) fn delete_face_data(&mut self) -> anyhow::Result<()> {
        // Auto Sync is told of the Develop steps the log takes first.
        self.sync_undo();
        self.core.delete_face_data()?;
        if let Some(ui) = self.library_ui.as_deref_mut() {
            ui.forget_face_data();
        }
        Ok(())
    }
    /// Moves the changes Library and Develop made into the log, in the order
    /// they were made.
    pub(in crate::app) fn sync_undo(&mut self) {
        let recorded = self.core.sync_undo_core();
        for change in &recorded {
            self.note_for_auto_sync(change);
        }
    }
    /// Records a drag still in progress as a step without flushing any deferred
    /// Library thumbnail (used before Undo/Redo so History applies first and any
    /// thumbnail refresh targets the restored recipe).
    pub(in crate::app) fn finish_gesture_core(&mut self) {
        self.core.document.edit.finish_gesture();
        self.sync_turn_state();
        self.sync_undo();
    }
    /// Records a drag still in progress as a step, in the log, so it is undone in
    /// its place; the rest of the drag becomes a step of its own.
    pub(in crate::app) fn finish_gesture(&mut self) {
        self.finish_gesture_core();
        self.flush_deferred_library_thumbnail();
    }
    /// Waits while Sync writes edits, which Undo could otherwise race.
    /// In AI Retouch, the area painted and not sent comes first: its newest
    /// stroke, until it is empty.
    pub(in crate::app) fn undo(&mut self) {
        if self.undo_ai_stroke() {
            return;
        }
        // Past the area into History: Redo is History's from here, as Undo
        // went, so the strokes taken back stay so. Only once History moved:
        // an Undo it refuses (nothing to undo, a draft it couldn't save)
        // changed nothing.
        if self.command_history(false) {
            self.forget_undone_ai_strokes();
        }
    }
    /// Whether Undo would do something now: take back a stroke of the area
    /// painted and not sent, or step History back. The toolbar and the menu
    /// offer it by this.
    pub(in crate::app) fn can_undo(&self) -> bool {
        self.can_undo_ai_stroke() || self.core.can_undo_core()
    }
    /// Whether Redo would do something now, as [`Editor::can_undo`].
    pub(in crate::app) fn can_redo(&self) -> bool {
        self.can_redo_ai_stroke() || self.core.can_redo_core()
    }
    pub(in crate::app) fn redo(&mut self) {
        if self.redo_ai_stroke() {
            return;
        }
        self.command_history(true);
    }
    /// Shared by UI shortcuts and external commands; false preserves a failed step.
    pub(in crate::app) fn command_history(&mut self, redo: bool) -> bool {
        // A drag still held is a step of its own, which Auto Sync takes too; and an
        // Auto Sync still to finish is part of the step Undo takes back. Defer any
        // thumbnail refresh until History settles so Undo never publishes the edit
        // it is about to revert.
        self.finish_gesture_core();
        if !self.settle_auto_sync() {
            self.flush_deferred_library_thumbnail();
            return false;
        }
        if self.core.activity.holds_catalog_writes() {
            self.flush_deferred_library_thumbnail();
            return false;
        }
        let applied = self.step(if redo {
            Direction::Redo
        } else {
            Direction::Undo
        });
        self.flush_deferred_library_thumbnail();
        self.sync_command_revision();
        self.load_reference();
        applied
    }
    /// Reverses the latest command, or makes the latest reversed one again.
    /// What the Library panels hold is saved first, so it is a command
    /// before the one to reverse is picked.
    fn step(&mut self, direction: Direction) -> bool {
        if !self.commit_library_drafts() {
            return false;
        }
        // A drag still held is the latest change, so it is what Undo takes back. A
        // mask drag ends there, so a Redo in the same frame cannot revive it.
        self.finish_gesture_core();
        self.view.masking.end_drag();
        let log = &mut self.core.undo_log;
        let command = match direction {
            Direction::Undo => log.pop_undo(),
            Direction::Redo => log.pop_redo(),
        };
        let Some(mut command) = command else {
            return false;
        };
        let redo = direction == Direction::Redo;
        let mut dropped = false;
        let depth_parts = self.depth_target_parts();
        let applied = if AppCore::command_needs_flush_before_apply(&command)
            && !self.flush_without_thumbnail()
        {
            false
        } else {
            match self.core.apply_core_command(&mut command, redo) {
                CoreUndoOutcome::Applied => true,
                CoreUndoOutcome::AppliedDevelopInPlace => {
                    self.clear_hover_preview();
                    self.ensure_analysis();
                    self.schedule();
                    true
                }
                CoreUndoOutcome::AppliedOpenDevelop(photo) => {
                    self.develop_catalog_photo(photo);
                    true
                }
                CoreUndoOutcome::AppliedRefreshEdits(ids) => {
                    self.refresh_previews(&ids);
                    self.reopen_synced(&ids);
                    true
                }
                CoreUndoOutcome::Failed => false,
                CoreUndoOutcome::Dropped => {
                    dropped = true;
                    false
                }
                CoreUndoOutcome::NeedsFrontend => self.apply_frontend(&command, direction),
            }
        };
        self.settle_depth_target(depth_parts);
        // Never to be applied: let go of, so the older steps can be undone.
        if dropped {
            return false;
        }
        if applied {
            self.end_composing();
        }
        let log = &mut self.core.undo_log;
        match (direction, applied) {
            (Direction::Undo, true) | (Direction::Redo, false) => log.push_redo(command),
            (Direction::Undo, false) | (Direction::Redo, true) => log.push_undo(command),
        }
        applied
    }
    /// Handles undo/redo commands that require frontend orchestration:
    /// `Command::Sync`, `Command::Develop` carrying Auto Sync `synced` edits,
    /// and `Command::Develop` for a closed photo that must be reopened.
    fn apply_frontend(&mut self, command: &Command, direction: Direction) -> bool {
        let verb = match direction {
            Direction::Undo => "Undo",
            Direction::Redo => "Redo",
        };
        match command {
            Command::Sync(sync) => match self.restore_synced(sync, direction, &[]) {
                SyncRestored::Failed => false,
                SyncRestored::UsedUp => true,
                SyncRestored::Done => {
                    self.core.messages.note(format!(
                        "{verb} {} ({})",
                        sync.change.name(),
                        crate::app::ui::widgets::plural(sync.edits.len(), "photo", "photos")
                    ));
                    true
                }
            },
            Command::Develop {
                photo,
                history,
                source,
                change,
                synced,
            } => {
                let (target, at) = match direction {
                    Direction::Undo => (&change.before, change.at_before),
                    Direction::Redo => (&change.after, change.at_after),
                };
                // The History that recorded it goes back to the exact state;
                // the same photo opened again since gets the recipe as a step.
                let same_history = self.core.document.edit.history().id() == *history;
                // A file replaced since the change was made gets none of it.
                let reopened = photo.is_some()
                    && self.core.document.catalog_photo == *photo
                    && self.core.document.path.is_some()
                    && self.core.document.file == *source;
                if same_history || reopened {
                    // The other photos first: a failure there leaves all as it was.
                    let restored = match synced {
                        Some(sync) => self.restore_synced(sync, direction, &[]),
                        None => SyncRestored::UsedUp,
                    };
                    if restored == SyncRestored::Failed {
                        return false;
                    }
                    self.core.module = Module::Develop;
                    let step = Step::new(verb, "");
                    if same_history {
                        self.core.document.edit.restore(at, target, step);
                    } else {
                        self.core.document.edit.set(target, step);
                    }
                    // Not a change of its own for the log.
                    self.core.document.edit.take_recorded();
                    self.core.edited();
                    self.ensure_analysis();
                    self.schedule();
                    self.core.messages.note(match synced {
                        Some(sync) if restored == SyncRestored::Done => format!(
                            "{verb} in Develop and on {} synced",
                            crate::app::ui::widgets::plural(sync.edits.len(), "photo", "photos")
                        ),
                        _ => format!("{verb} in Develop"),
                    });
                    return true;
                }
                // The photo was closed since: save the state and open it.
                let Some(id) = *photo else {
                    self.core
                        .messages
                        .warn(format!("{verb}: that photo is no longer open"));
                    return true;
                };
                // The open photo is saved first, so a failure leaves both
                // photos and the command as they were.
                if !self.flush_without_thumbnail() {
                    return false;
                }
                let Some(library) = &mut self.core.library else {
                    return false;
                };
                let Some(path) = library.photo(id).map(|p| p.path.clone()) else {
                    self.core
                        .messages
                        .warn(format!("{verb}: that photo is no longer in the catalog"));
                    return true;
                };
                let read = library
                    .session
                    .catalog()
                    .load_edit(id, &path)
                    .and_then(|edit| {
                        // A saved edit's identity, which a verified move of its
                        // file refreshes, protects the file; without one, the
                        // file the change was made on does.
                        let source = match &edit {
                            Some(_) => crate::storage::Identity::read(&path)?,
                            None => source.clone().ok_or_else(|| {
                                anyhow::anyhow!("its file could not be read when it was edited")
                            })?,
                        };
                        Ok((source, edit.map(|e| e.export).unwrap_or_default()))
                    });
                let (source, export) = match read {
                    Ok(read) => read,
                    Err(e) => {
                        self.core.messages.fail(format!("{verb} failed: {e}"));
                        return false;
                    }
                };
                let save = crate::catalog::EditToSave {
                    id,
                    original: (&path).into(),
                    source: &source,
                    recipe: target,
                    export: &export,
                    history: crate::catalog::HistoryUpdate::Keep,
                };
                // With the other photos Auto Sync wrote, in one transaction: a
                // failure leaves every photo as it was.
                let restored = match synced {
                    Some(sync) => self.restore_synced(sync, direction, std::slice::from_ref(&save)),
                    None => SyncRestored::UsedUp,
                };
                match restored {
                    SyncRestored::Done => {}
                    SyncRestored::Failed => return false,
                    SyncRestored::UsedUp => {
                        let Some(library) = &mut self.core.library else {
                            return false;
                        };
                        if let Err(e) = library
                            .session
                            .change_edits(&[crate::catalog::EditChange::Save(&save)])
                        {
                            self.core.messages.fail(format!("{verb} failed: {e}"));
                            return false;
                        }
                    }
                }
                self.develop_catalog_photo(id);
                true
            }
            _ => unreachable!("core commands are handled by AppCore::apply_core_command"),
        }
    }
    /// Writes back the edits a Sync left on its photos, from before it (undo) or
    /// after it (redo), with `also` in the same transaction, once the open photo is
    /// saved. [`SyncRestored::UsedUp`] wrote nothing, `also` included.
    fn restore_synced(
        &mut self,
        sync: &crate::app::library::sync::SyncCommand,
        direction: Direction,
        also: &[crate::catalog::EditToSave<'_>],
    ) -> SyncRestored {
        let verb = match direction {
            Direction::Undo => "Undo",
            Direction::Redo => "Redo",
        };
        // The open photo is saved first, so a failure changes nothing.
        if !self.flush_without_thumbnail() {
            return SyncRestored::Failed;
        }
        let Some(library) = &mut self.core.library else {
            return SyncRestored::Failed;
        };
        let side = match direction {
            Direction::Undo => crate::app::library::sync::SyncSide::Before,
            Direction::Redo => crate::app::library::sync::SyncSide::After,
        };
        // Each photo where it is now, after any relink since the Sync.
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
            also,
        ) {
            Ok(()) => {}
            // Nothing to return to: the command is used up, not retried.
            Err(e @ crate::app::library::sync::SyncRestoreError::PhotoRemoved) => {
                self.core
                    .messages
                    .fail(format!("{verb} {}: {e}", sync.change.name()));
                return SyncRestored::UsedUp;
            }
            Err(e) => {
                self.core.messages.fail(format!("{verb} failed: {e}"));
                return SyncRestored::Failed;
            }
        }
        if let Some(library) = &mut self.core.library {
            library.edits_changed(sync.edits.iter().map(|e| e.id));
        }
        let changed: Vec<_> = sync.edits.iter().map(|e| e.id).collect();
        self.refresh_previews(&changed);
        // Written back, or with no edit at all.
        self.reopen_synced(&changed);
        SyncRestored::Done
    }
}

#[cfg(test)]
#[path = "undo_editor_tests.rs"]
mod editor_tests;
