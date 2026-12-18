//! Window-free unified undo/redo log across Library and Develop, owned by
//! [`crate::app::core::AppCore`].
use crate::app::library::undo_commands::{
    CollectionCommand, CollectionTreeCommand, DescriptiveCommand, KeywordCommand, MetadataCommand,
    SmartRulesCommand, StackCommand, SyncCommand,
};
use crate::catalog::PhotoId;
use crate::edit_session::history::Recorded;
use std::collections::VecDeque;

/// Commands kept, as many as History keeps steps.
const LIMIT: usize = 100;

/// A number that orders the commands made in the same frame, Develop's
/// edits and the catalog's commands alike: the clock of Develop's undo log
/// ([`EditSession::with_undo_log`](crate::edit_session::EditSession::with_undo_log)).
pub fn sequence() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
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
        synced: Option<Box<SyncCommand>>,
    },
    /// Settings synchronized to several photos at once; undone and redone together.
    Sync(Box<SyncCommand>),
    /// Photos grouped into, taken out of or moved in stacks; undone in the
    /// Library.
    Stack(Box<StackCommand>),
    /// Keywords created, renamed or deleted in the Keyword List; undone in
    /// the Library.
    Keywords(Box<KeywordCommand>),
    /// A smart collection's rules changed; undone in the Library.
    SmartRules(Box<SmartRulesCommand>),
    /// Faces named, confirmed, rejected or unnamed, or people merged or removed;
    /// undone in the Library.
    People(Box<crate::app::library::people::PeopleCommand>),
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
                change.edits_before.retain(|e| e.photo != id);
                change.edits_after.retain(|e| e.photo != id);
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
pub struct UndoLog {
    undo: VecDeque<Command>,
    redo: Vec<Command>,
}

impl UndoLog {
    pub fn push(&mut self, command: Command) {
        if self.undo.len() == LIMIT {
            self.undo.pop_front();
        }
        self.undo.push_back(command);
        self.redo.clear();
    }
    pub fn pop_undo(&mut self) -> Option<Command> {
        self.undo.pop_back()
    }
    pub fn pop_redo(&mut self) -> Option<Command> {
        self.redo.pop()
    }
    pub fn push_undo(&mut self, command: Command) {
        self.undo.push_back(command);
    }
    pub fn push_redo(&mut self, command: Command) {
        self.redo.push(command);
    }
    /// Takes a photo now removed out of every command, Undo's and Redo's alike: the
    /// catalog can give its id to the next photo added, which no command made
    /// before may then write. A command with nothing else left is dropped; one that
    /// also changed other photos keeps undoing and redoing those.
    pub fn forget_photo(&mut self, id: PhotoId) {
        self.undo.retain_mut(|c| c.forget_photo(id));
        self.redo.retain_mut(|c| c.forget_photo(id));
    }
    /// Makes the Develop steps with these `steps` (their sequences) and `sync`, what
    /// Auto Sync did with them to the other photos, one command: the steps from the
    /// first of them to the last, in that History, are joined into the last, so one
    /// Undo takes back the open photo's edit and the other photos' together. Gives
    /// `sync` back when none of the steps is in the log any more.
    pub fn attach_synced(
        &mut self,
        steps: &[u64],
        sync: Box<SyncCommand>,
    ) -> Result<(), Box<SyncCommand>> {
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
            *synced = Some(sync);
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
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
    /// Lets go of every change to faces and people, once all face data is deleted:
    /// none of them can be undone or done again.
    pub(crate) fn forget_people(&mut self) {
        self.undo.retain(|c| !matches!(c, Command::People(_)));
        self.redo.retain(|c| !matches!(c, Command::People(_)));
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn len(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }
}
