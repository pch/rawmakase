//! One undo sequence across Library and Develop, as Lightroom has: Cmd+Z
//! reverses the latest command wherever it was made, after returning to the
//! place it was made in. The History panel keeps its own steps and imported
//! Lightroom history; this log only decides what Cmd+Z and Cmd+Shift+Z do.
//! It lives in memory and is cleared when another catalog opens.
use crate::app::Editor;
use crate::app::Module;
use crate::app::history::{Recorded, Step};
use crate::app::library::{
    CollectionCommand, CollectionTreeCommand, DescriptiveCommand, KeywordCommand, Library,
    MetadataCommand, Place, StackCommand,
};
use crate::catalog::PhotoId;
use anyhow::Result;
use std::collections::VecDeque;

/// Commands kept, as many as History keeps steps.
const LIMIT: usize = 100;

/// A number that orders the commands made in the same frame, Develop's
/// edits and the catalog's commands alike: the clock of Develop's undo log
/// ([`EditSession::with_undo_log`](crate::edit_session::EditSession::with_undo_log)).
pub(in crate::app) fn sequence() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum Command {
    /// Rating, flag or label of one or more photos. `develop` is the photo
    /// open in Develop when it was made there; it is undone there.
    Metadata {
        change: Box<MetadataCommand>,
        develop: Option<PhotoId>,
    },
    /// Photos added to or taken out of a collection, e.g. the Quick
    /// Collection; undone in the Library.
    Collection(Box<CollectionCommand>),
    /// Collections or sets made, renamed, moved or deleted; undone in the
    /// Library.
    CollectionTree(Box<CollectionTreeCommand>),
    /// Title, caption, creator, copyright, location or keywords of one or
    /// more photos; undone in the Library.
    Descriptive(Box<DescriptiveCommand>),
    /// A Develop step or History click on `photo` (`None`: a file outside
    /// the catalog), in the History identified by `history`, made on the file
    /// `source` (`None`: it could not be read when the photo opened). With
    /// Auto Sync, `synced` is what the step did to the other selected photos,
    /// undone and redone with it.
    Develop {
        photo: Option<PhotoId>,
        history: u64,
        source: Option<crate::storage::Identity>,
        change: Box<Recorded>,
        synced: Option<Box<crate::app::library::sync::SyncCommand>>,
    },
    /// Settings synchronized to several photos at once; undone and redone together.
    Sync(Box<crate::app::library::sync::SyncCommand>),
    /// Photos grouped into, taken out of or moved in stacks; undone in the
    /// Library.
    Stack(Box<StackCommand>),
    /// Keywords created, renamed or deleted in the Keyword List; undone in
    /// the Library.
    Keywords(Box<KeywordCommand>),
    /// A smart collection's rules changed; undone in the Library.
    SmartRules(Box<crate::app::library::smart_editor::SmartRulesCommand>),
    /// Faces named, confirmed, rejected or unnamed, or people merged or removed;
    /// undone in the Library.
    People(Box<crate::app::library::PeopleCommand>),
}

impl Command {
    /// Takes photo `id` out of the command; false when nothing of it is left.
    fn forget_photo(&mut self, id: PhotoId) -> bool {
        match self {
            Command::Metadata { change, develop } => {
                // Made in Develop on that photo, which is gone: undone in the Library.
                if *develop == Some(id) {
                    *develop = None;
                }
                change.before.retain(|m| m.0 != id);
                change.after.retain(|m| m.0 != id);
                change.place_before.forget_photo(id);
                change.place_after.forget_photo(id);
                !change.before.is_empty()
            }
            Command::Collection(change) => {
                change.added.retain(|p| p.0 != id);
                change.removed.retain(|p| p.0 != id);
                change.renumbered_before.retain(|p| p.0 != id);
                change.renumbered_after.retain(|p| p.0 != id);
                change.place_before.forget_photo(id);
                change.place_after.forget_photo(id);
                // Kept while it still numbers other photos: an earlier
                // command's Undo needs their numbers back.
                !(change.added.is_empty()
                    && change.removed.is_empty()
                    && change.renumbered_before.is_empty())
            }
            Command::CollectionTree(change) => {
                change.forget_photo(id);
                true
            }
            Command::Descriptive(change) => {
                change.before.retain(|s| s.photo != id);
                change.after.retain(|s| s.photo != id);
                change.ratings_before.retain(|m| m.0 != id);
                change.ratings_after.retain(|m| m.0 != id);
                change.place_before.forget_photo(id);
                change.place_after.forget_photo(id);
                !change.before.is_empty()
            }
            Command::Develop { photo, synced, .. } => {
                if let Some(sync) = synced {
                    sync.edits.retain(|e| e.id != id);
                    if sync.edits.is_empty() {
                        *synced = None;
                    }
                }
                if *photo != Some(id) {
                    return true;
                }
                // What Auto Sync wrote to the other photos still undoes on its own.
                let Some(sync) = synced.take() else {
                    return false;
                };
                *self = Command::Sync(sync);
                true
            }
            Command::Stack(change) => change.forget_photo(id),
            // The keywords change whichever photos are left.
            Command::Keywords(change) => {
                change.forget_photo(id);
                true
            }
            // Rules name no photo; only where it was made does.
            Command::SmartRules(change) => {
                change.place.forget_photo(id);
                true
            }
            Command::Sync(sync) => {
                sync.edits.retain(|e| e.id != id);
                !sync.edits.is_empty()
            }
            // The faces and people change whichever photos are left.
            Command::People(change) => {
                change.forget_photo(id);
                true
            }
        }
    }
}

#[derive(Default)]
pub(in crate::app) struct UndoLog {
    undo: VecDeque<Command>,
    redo: Vec<Command>,
}
impl UndoLog {
    pub(in crate::app) fn push(&mut self, command: Command) {
        if self.undo.len() == LIMIT {
            self.undo.pop_front();
        }
        self.undo.push_back(command);
        self.redo.clear();
    }
    /// Takes a photo now removed out of every command, Undo's and Redo's alike: the
    /// catalog can give its id to the next photo added, which no command made
    /// before may then write. A command with nothing else left is dropped; one that
    /// also changed other photos keeps undoing and redoing those.
    pub(in crate::app) fn forget_photo(&mut self, id: PhotoId) {
        self.undo.retain_mut(|c| c.forget_photo(id));
        self.redo.retain_mut(|c| c.forget_photo(id));
    }
    /// Makes the Develop steps with these `steps` (their sequences) and `sync`, what
    /// Auto Sync did with them to the other photos, one command: the steps from the
    /// first of them to the last, in that History, are joined into the last, so one
    /// Undo takes back the open photo's edit and the other photos' together. Gives
    /// `sync` back when none of the steps is in the log any more.
    pub(in crate::app) fn attach_synced(
        &mut self,
        steps: &[u64],
        sync: crate::app::library::sync::SyncCommand,
    ) -> Result<(), crate::app::library::sync::SyncCommand> {
        let covered = |c: &Command| {
            matches!(c, Command::Develop { change, synced: None, .. }
                if steps.contains(&change.sequence))
        };
        let (Some(first), Some(last)) = (
            self.undo.iter().position(covered),
            self.undo.iter().rposition(covered),
        ) else {
            return Err(sync);
        };
        let Command::Develop { history, .. } = &self.undo[last] else {
            return Err(sync);
        };
        let history = *history;
        let in_history =
            |c: &Command| matches!(c, Command::Develop { history: h, .. } if *h == history);
        let Some(first) = (first..=last).find(|i| in_history(&self.undo[*i])) else {
            return Err(sync);
        };
        // Only steps that follow one another are joined: one between them that
        // Auto Sync did not take keeps an Undo of its own.
        if (first..=last).any(|i| in_history(&self.undo[i]) && !covered(&self.undo[i])) {
            return Err(sync);
        }
        let (before, at_before) = match &self.undo[first] {
            Command::Develop { change, .. } => (change.before.clone(), change.at_before),
            _ => return Err(sync),
        };
        if let Command::Develop { change, synced, .. } = &mut self.undo[last] {
            change.before = before;
            change.at_before = at_before;
            *synced = Some(Box::new(sync));
        }
        // The joined steps go; anything else made between them stays.
        let mut index = 0;
        self.undo.retain(|c| {
            let joined = index >= first && index < last && in_history(c);
            index += 1;
            !joined
        });
        Ok(())
    }
    pub(in crate::app) fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
    /// Lets go of every change to faces and people, once all face data is deleted:
    /// none of them can be undone or done again.
    pub(in crate::app) fn forget_people(&mut self) {
        self.undo.retain(|c| !matches!(c, Command::People(_)));
        self.redo.retain(|c| !matches!(c, Command::People(_)));
    }
    pub(in crate::app) fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub(in crate::app) fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    #[cfg(test)]
    pub(in crate::app) fn len(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }
}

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
    pub(in crate::app) fn delete_face_data(&mut self) -> Result<()> {
        self.sync_undo();
        if let Some(library) = &mut self.library {
            library.delete_face_data()?;
        }
        self.undo_log.forget_people();
        Ok(())
    }
    /// Moves the changes Library and Develop made into the log, in the order
    /// they were made.
    pub(in crate::app) fn sync_undo(&mut self) {
        let photo = self.document.catalog_photo;
        let history = self.document.edit.history().id();
        let recorded = self.document.edit.take_recorded();
        for change in &recorded {
            self.note_for_auto_sync(change);
        }
        let mut commands: Vec<(u64, Command)> = recorded
            .into_iter()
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
    }
    /// Records a drag still in progress as a step, in the log, so it is undone in
    /// its place; the rest of the drag becomes a step of its own.
    pub(in crate::app) fn finish_gesture(&mut self) {
        self.document.edit.finish_gesture();
        self.sync_undo();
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
        self.can_undo_ai_stroke() || self.undo_log.can_undo()
    }
    /// Whether Redo would do something now, as [`Editor::can_undo`].
    pub(in crate::app) fn can_redo(&self) -> bool {
        self.can_redo_ai_stroke() || self.undo_log.can_redo()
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
        // Auto Sync still to finish is part of the step Undo takes back.
        self.finish_gesture();
        if !self.settle_auto_sync() {
            return false;
        }
        if self.activity.holds_catalog_writes() {
            return false;
        }
        let applied = self.step(if redo {
            Direction::Redo
        } else {
            Direction::Undo
        });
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
        self.finish_gesture();
        self.view.masking.end_drag();
        let log = &mut self.undo_log;
        let command = match direction {
            Direction::Undo => log.undo.pop_back(),
            Direction::Redo => log.redo.pop(),
        };
        let Some(mut command) = command else {
            return false;
        };
        let applied = match &mut command {
            // It keeps what the other direction puts back.
            Command::CollectionTree(change) => self.apply_tree(change, direction),
            command => self.apply(command, direction),
        };
        let log = &mut self.undo_log;
        match (direction, applied) {
            (Direction::Undo, true) | (Direction::Redo, false) => log.redo.push(command),
            (Direction::Undo, false) | (Direction::Redo, true) => log.undo.push_back(command),
        }
        applied
    }
    /// Returns to where `command` was made and sets its state from before
    /// (undo) or after (redo). False when nothing could be written, so the
    /// command stays where it was.
    fn apply(&mut self, command: &Command, direction: Direction) -> bool {
        let verb = match direction {
            Direction::Undo => "Undo",
            Direction::Redo => "Redo",
        };
        match command {
            Command::Metadata { change, develop } => {
                let (values, place) = match direction {
                    Direction::Undo => (&change.before, &change.place_before),
                    Direction::Redo => (&change.after, &change.place_after),
                };
                self.apply_library(verb, &change.summary, place, *develop, |library| {
                    library.set_metadata(values)
                })
            }
            Command::Collection(change) => {
                let (add, remove, positions, place) = match direction {
                    Direction::Undo => (
                        &change.removed,
                        &change.added,
                        &change.renumbered_before,
                        &change.place_before,
                    ),
                    Direction::Redo => (
                        &change.added,
                        &change.removed,
                        &change.renumbered_after,
                        &change.place_after,
                    ),
                };
                let remove: Vec<PhotoId> = remove.iter().map(|m| m.0).collect();
                self.apply_library(verb, &change.summary, place, None, |library| {
                    library
                        .put_back_members(change.collection, add, &remove, positions)
                        .map(|_| ())
                })
            }
            Command::SmartRules(change) => {
                let rules = match direction {
                    Direction::Undo => change.before.as_ref(),
                    Direction::Redo => Some(&change.after),
                };
                self.apply_library(verb, &change.summary, &change.place, None, |library| {
                    library.put_back_smart_rules(change.collection, rules)
                })
            }
            Command::Descriptive(change) => {
                let (values, other, ratings, place) = match direction {
                    Direction::Undo => (
                        &change.before,
                        &change.after,
                        &change.ratings_before,
                        &change.place_before,
                    ),
                    Direction::Redo => (
                        &change.after,
                        &change.before,
                        &change.ratings_after,
                        &change.place_after,
                    ),
                };
                self.apply_library(verb, &change.summary, place, None, |library| {
                    library.restore_descriptive(values, other, ratings)
                })
            }
            Command::Keywords(change) => {
                let (rows, other) = match direction {
                    Direction::Undo => (&change.change.before, &change.change.after),
                    Direction::Redo => (&change.change.after, &change.change.before),
                };
                self.apply_library(verb, &change.summary, &change.place, None, |library| {
                    library.restore_keywords(rows, other)
                })
            }
            Command::People(change) => {
                let (rows, other) = match direction {
                    Direction::Undo => (&change.change.before, &change.change.after),
                    Direction::Redo => (&change.change.after, &change.change.before),
                };
                self.apply_library(verb, &change.summary, &change.place, None, |library| {
                    library.restore_people(rows, other)
                })
            }
            // Applied by `apply_tree`, which can keep what it takes away.
            Command::CollectionTree(_) => false,
            Command::Stack(change) => {
                let (state, place) = match direction {
                    Direction::Undo => (&change.before, &change.place_before),
                    Direction::Redo => (&change.after, &change.place_after),
                };
                self.apply_library(verb, &change.summary, place, None, |library| {
                    library.restore_stacks(state)
                })
            }
            Command::Sync(sync) => match self.restore_synced(sync, direction, &[]) {
                SyncRestored::Failed => false,
                SyncRestored::UsedUp => true,
                SyncRestored::Done => {
                    self.messages.note(format!(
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
                let same_history = self.document.edit.history().id() == *history;
                // A file replaced since the change was made gets none of it.
                let reopened = photo.is_some()
                    && self.document.catalog_photo == *photo
                    && self.document.path.is_some()
                    && self.document.file == *source;
                if same_history || reopened {
                    // The other photos first: a failure there leaves all as it was.
                    let restored = match synced {
                        Some(sync) => self.restore_synced(sync, direction, &[]),
                        None => SyncRestored::UsedUp,
                    };
                    if restored == SyncRestored::Failed {
                        return false;
                    }
                    self.module = Module::Develop;
                    let step = Step::new(verb, "");
                    if same_history {
                        self.document.edit.restore(at, target, step);
                    } else {
                        self.document.edit.set(target, step);
                    }
                    // Not a change of its own for the log.
                    self.document.edit.take_recorded();
                    self.clear_hover_preview();
                    self.ensure_analysis();
                    self.schedule();
                    self.messages.note(match synced {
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
                    self.messages
                        .warn(format!("{verb}: that photo is no longer open"));
                    return true;
                };
                // The open photo is saved first, so a failure leaves both
                // photos and the command as they were.
                if !self.flush() {
                    return false;
                }
                let Some(library) = &mut self.library else {
                    return false;
                };
                let Some(path) = library.photo(id).map(|p| p.path.clone()) else {
                    self.messages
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
                        self.messages.fail(format!("{verb} failed: {e}"));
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
                        let Some(library) = &mut self.library else {
                            return false;
                        };
                        if let Err(e) = library
                            .session
                            .change_edits(&[crate::catalog::EditChange::Save(&save)])
                        {
                            self.messages.fail(format!("{verb} failed: {e}"));
                            return false;
                        }
                    }
                }
                self.develop_catalog_photo(id);
                true
            }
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
        if !self.flush() {
            return SyncRestored::Failed;
        }
        let Some(library) = &mut self.library else {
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
                self.messages
                    .fail(format!("{verb} {}: {e}", sync.change.name()));
                return SyncRestored::UsedUp;
            }
            Err(e) => {
                self.messages.fail(format!("{verb} failed: {e}"));
                return SyncRestored::Failed;
            }
        }
        if let Some(library) = &mut self.library {
            library.edits_changed(sync.edits.iter().map(|e| e.id));
        }
        let changed: Vec<_> = sync.edits.iter().map(|e| e.id).collect();
        self.refresh_previews(&changed);
        // Written back, or with no edit at all.
        self.reopen_synced(&changed);
        SyncRestored::Done
    }
    /// [`Self::apply`] for a [`Command::CollectionTree`], which keeps what
    /// Undo deletes for Redo, and the other way round.
    fn apply_tree(&mut self, change: &mut CollectionTreeCommand, direction: Direction) -> bool {
        let (verb, place) = match direction {
            Direction::Undo => ("Undo", change.place_before.clone()),
            Direction::Redo => ("Redo", change.place_after.clone()),
        };
        let summary = change.summary.clone();
        let tree = &mut change.change;
        self.apply_library(verb, &summary, &place, None, |library| {
            library.apply_tree(tree, direction == Direction::Undo)
        })
    }
    /// Writes a Library command with `write` and returns to where it was
    /// made: `place` in the Library, or `develop`, the photo open in Develop.
    /// False when nothing could be written.
    fn apply_library(
        &mut self,
        verb: &str,
        summary: &str,
        place: &Place,
        develop: Option<PhotoId>,
        write: impl FnOnce(&mut Library) -> Result<()>,
    ) -> bool {
        // Leaving the open photo saves it first; if that fails, the command
        // stays and the save error stays on the top bar.
        if !self.flush() {
            return false;
        }
        let Some(library) = &mut self.library else {
            return false;
        };
        if let Err(e) = write(library) {
            self.messages.fail(format!("{verb} failed: {e}"));
            return false;
        }
        match develop {
            Some(photo) => self.show_in_develop(photo),
            None => {
                self.module = Module::Library;
                if let Some(library) = &mut self.library {
                    library.go_to_place(place);
                }
            }
        }
        self.messages.note(format!("{verb} {summary}"));
        true
    }
    /// Shows `photo` in Develop, keeping its edit when it is already open.
    fn show_in_develop(&mut self, photo: PhotoId) {
        if self.document.catalog_photo == Some(photo) && self.document.path.is_some() {
            self.module = Module::Develop;
            if let Some(library) = &mut self.library {
                library.make_active(photo);
            }
        } else {
            self.develop_catalog_photo(photo);
        }
    }
}

#[cfg(test)]
#[path = "undo_editor_tests.rs"]
mod editor_tests;
