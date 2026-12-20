//! Making and changing collections and collection sets in the Library.
use super::core::LibraryCore;
use super::place::Place;
pub use super::undo_commands::{CollectionTreeCommand, TreeChange};
use crate::app::formatting::plural;
use crate::catalog::{CollectionId, CollectionKind, PhotoId};
use anyhow::{Context as _, Result};

/// A Create Collection of new virtual copies of `photos`, waiting for the
/// open edit to be saved.
#[derive(Clone, Debug, PartialEq)]
pub struct NewCollection {
    pub name: String,
    pub parent: Option<CollectionId>,
    pub photos: Vec<PhotoId>,
    /// Set as target collection.
    pub target: bool,
}

impl LibraryCore {
    /// Saves the Quick Collection as top-level collection `name`, emptying
    /// it when `clear`: one transaction, one command.
    pub fn save_quick(&mut self, name: &str, clear: bool) -> Result<CollectionId> {
        let place_before = self.place();
        let (id, quick, cleared) = self.session.save_quick_collection(name, clear)?;
        self.tree_changed();
        let count = self
            .session
            .collection_photos()
            .get(&id)
            .map_or(0, |m| m.len());
        let summary = format!(
            "Saved the Quick Collection as “{}” · {}",
            self.collection_name(id),
            plural(count, "photo", "photos")
        );
        self.record_tree(
            TreeChange::SavedQuick {
                id,
                quick,
                gone: None,
                cleared: cleared.removed,
            },
            place_before,
            summary,
        );
        Ok(id)
    }
    /// Makes collection or set `name` in `parent`. A collection gets
    /// `photos`, or, with `copies`, a new virtual copy of each (the copies
    /// stay when the collection is undone: making copies isn't undoable).
    /// One command; returns the new collection.
    pub fn create_collection(
        &mut self,
        set: bool,
        name: &str,
        parent: Option<CollectionId>,
        photos: &[PhotoId],
        copies: bool,
    ) -> Result<CollectionId> {
        let place_before = self.place();
        let kind = if set {
            CollectionKind::Set
        } else {
            CollectionKind::Collection
        };
        // The copies first: the command is the collection's alone.
        let members = if copies && !set {
            self.make_copies(photos)?
        } else {
            photos.to_vec()
        };
        let members = if set { Vec::new() } else { members };
        let id = self
            .session
            .create_collection(kind, name, parent, &members)?;
        let name = self.collection_name(id);
        let summary = match (set, members.len()) {
            (true, _) => format!("Created collection set “{name}”"),
            (false, 0) => format!("Created collection “{name}”"),
            (false, n) => format!(
                "Created collection “{name}” · {}",
                plural(n, "photo", "photos")
            ),
        };
        self.tree_changed();
        self.record_tree(
            TreeChange::Created {
                ids: vec![id],
                gone: None,
            },
            place_before,
            summary,
        );
        Ok(id)
    }
    /// A new virtual copy of each of `photos`, the Library shown as the
    /// catalog now is after each one made. When one fails, says how many were
    /// made before it: those stay.
    fn make_copies(&mut self, photos: &[PhotoId]) -> Result<Vec<PhotoId>> {
        let before = self.listed_paths();
        let mut copies = Vec::new();
        let mut failed = None;
        for photo in photos {
            match self.session.create_virtual_copy(*photo, None) {
                Ok(made) => {
                    copies.push(made.value);
                    if let Err(e) = made.listed {
                        failed = Some(e);
                        break;
                    }
                }
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        if !copies.is_empty() {
            self.mark_gained_available(&before);
            self.reloaded();
        }
        match failed {
            None => Ok(copies),
            Some(e) => Err(e.context(format!(
                "Making virtual copies stopped after {}, which stay in no collection",
                plural(copies.len(), "copy", "copies")
            ))),
        }
    }
    pub fn rename_collection(&mut self, id: CollectionId, name: &str) -> Result<()> {
        let place_before = self.place();
        let before = self.collection_name(id);
        self.session.rename_collection(id, name)?;
        let after = self.collection_name(id);
        if after == before {
            return Ok(());
        }
        self.tree_changed();
        let summary = format!("Renamed “{before}” to “{after}”");
        self.record_tree(
            TreeChange::Renamed { id, before, after },
            place_before,
            summary,
        );
        Ok(())
    }
    /// Moves a collection or set into set `parent`, or to the top (`None`).
    pub fn move_collection(
        &mut self,
        id: CollectionId,
        parent: Option<CollectionId>,
    ) -> Result<()> {
        let before = self
            .collection(id)
            .context("That collection is gone")?
            .parent;
        if before == parent {
            return Ok(());
        }
        let place_before = self.place();
        self.session.move_collection(id, parent)?;
        self.tree_changed();
        let summary = match parent {
            Some(set) => format!(
                "Moved “{}” into “{}”",
                self.collection_name(id),
                self.collection_name(set)
            ),
            None => format!("Moved “{}” to the top", self.collection_name(id)),
        };
        self.record_tree(
            TreeChange::Moved {
                id,
                before,
                after: parent,
            },
            place_before,
            summary,
        );
        Ok(())
    }
    /// Deletes a collection or a set with everything in it. Photos stay.
    pub fn delete_collection(&mut self, id: CollectionId) -> Result<()> {
        let place_before = self.place();
        let name = self.collection_name(id);
        let set = self.collection(id).map(|c| c.kind) == Some(CollectionKind::Set);
        let gone = self.session.remove_collections(&[id])?;
        self.tree_changed();
        let summary = if set {
            format!("Deleted collection set “{name}”")
        } else {
            format!("Deleted collection “{name}”")
        };
        self.record_tree(
            TreeChange::Deleted {
                ids: vec![id],
                gone: Some(gone),
            },
            place_before,
            summary,
        );
        Ok(())
    }
    /// Whether collection `id` is a plain collection that photos can be added
    /// to directly (a regular collection that takes photos, or the Quick
    /// Collection).
    fn is_writable_collection(&self, id: CollectionId) -> bool {
        self.quick() == Some(id)
            || self
                .collection(id)
                .is_some_and(|c| c.kind == CollectionKind::Collection && c.takes_photos)
    }

    /// Adds an Edit In copy `edit` to `collection` when `collection` is still
    /// a writable plain collection containing `original` and does not already
    /// hold `edit`. Does not record a separate undo command, matching virtual
    /// copies.
    pub fn add_edit_to_collection(
        &mut self,
        collection: CollectionId,
        original: PhotoId,
        edit: PhotoId,
    ) -> Result<bool> {
        if !self.is_writable_collection(collection) {
            return Ok(false);
        }
        let Some(members) = self.session.collection_photos().get(&collection) else {
            return Ok(false);
        };
        if !members.contains(&original) || members.contains(&edit) {
            return Ok(false);
        }
        self.change_collection(collection, &[edit], &[])?;
        Ok(true)
    }

    /// Drag and drop or Add to Collection: adds `photos` to collection `id`.
    pub fn add_to_collection(&mut self, id: CollectionId, photos: Vec<PhotoId>) -> Result<()> {
        let members = self.session.collection_photos().get(&id);
        let add: Vec<PhotoId> = photos
            .into_iter()
            .filter(|p| members.is_none_or(|m| !m.contains(p)))
            .collect();
        let name = self.collection_name(id);
        if add.is_empty() {
            self.messages.note(format!("Already in “{name}”"));
            return Ok(());
        }
        let summary = format!(
            "Added to “{name}” · {}",
            plural(add.len(), "photo", "photos")
        );
        self.record_collection(id, add, Vec::new(), summary)
    }

    /// Takes `photos` out of collection `id`, whichever collection is
    /// shown, as one undoable step: Remove from Collection for a collection
    /// not shown, as a control command asks. Photos not in it are left alone.
    pub fn take_out_of_collection(&mut self, id: CollectionId, photos: Vec<PhotoId>) -> Result<()> {
        let members = self.session.collection_photos().get(&id);
        let remove: Vec<PhotoId> = photos
            .into_iter()
            .filter(|p| members.is_some_and(|m| m.contains(p)))
            .collect();
        let name = self.collection_name(id);
        if remove.is_empty() {
            self.messages.note(format!("Not in “{name}”"));
            return Ok(());
        }
        let summary = format!(
            "Removed from “{name}” · {}",
            plural(remove.len(), "photo", "photos")
        );
        self.record_collection(id, Vec::new(), remove, summary)
    }

    /// Undoes (`undo`) or redoes a [`TreeChange`], keeping in it what the
    /// other direction needs.
    pub fn apply_tree(&mut self, change: &mut TreeChange, undo: bool) -> Result<()> {
        match (change, undo) {
            (TreeChange::Created { ids, gone }, true)
            | (TreeChange::Deleted { ids, gone }, false) => {
                *gone = Some(self.session.remove_collections(ids)?);
            }
            (TreeChange::Created { gone, .. }, false)
            | (TreeChange::Deleted { gone, .. }, true) => {
                let removed = gone.as_ref().context("Nothing to put back")?;
                self.session.restore_collections(removed)?;
                *gone = None;
            }
            (TreeChange::Renamed { id, before, after }, undo) => {
                self.session
                    .rename_collection(*id, if undo { before } else { after })?;
            }
            (
                TreeChange::Reordered {
                    collection,
                    before,
                    after,
                },
                undo,
            ) => {
                self.session
                    .restore_positions(*collection, if undo { before } else { after })?;
                // The order shown follows.
                self.filter();
            }
            (TreeChange::Moved { id, before, after }, undo) => {
                self.session
                    .move_collection(*id, if undo { *before } else { *after })?;
            }
            (
                TreeChange::SavedQuick {
                    id,
                    quick,
                    gone,
                    cleared,
                },
                true,
            ) => {
                *gone = Some(self.session.unsave_quick_collection(*id, *quick, cleared)?);
            }
            (
                TreeChange::SavedQuick {
                    quick,
                    gone,
                    cleared,
                    ..
                },
                false,
            ) => {
                let removed = gone.as_ref().context("Nothing to put back")?;
                let photos: Vec<PhotoId> = cleared.iter().map(|m| m.0).collect();
                self.session
                    .resave_quick_collection(removed, *quick, &photos)?;
                // Only once it is all saved.
                *gone = None;
            }
        }
        self.tree_changed();
        Ok(())
    }
    /// The collection changes made since the last call, for the undo log.
    pub fn take_tree_done(&mut self) -> Vec<CollectionTreeCommand> {
        self.changes.take_collection_tree()
    }

    /// Records Create Smart Collection's new collection `id` as one undoable
    /// command, as [`Self::create_collection`] records its own.
    pub fn record_smart_created(&mut self, id: CollectionId, place_before: Place) {
        self.tree_changed();
        let summary = format!("Created smart collection “{}”", self.collection_name(id));
        self.record_tree(
            TreeChange::Created {
                ids: vec![id],
                gone: None,
            },
            place_before,
            summary,
        );
    }
    fn record_tree(&mut self, change: TreeChange, place_before: Place, summary: String) {
        self.messages.note(summary.clone());
        self.changes.collection_tree.push(CollectionTreeCommand {
            sequence: crate::app::shell::undo_log::sequence(),
            change,
            place_before,
            place_after: self.place(),
            summary,
        });
    }
    /// After collections changed: the panel is built again, and a source
    /// that is gone gives way to All Photographs.
    fn tree_changed(&mut self) {
        self.ui_signals.sidebar_trees_dirty = true;
        if let Some(id) = self.filters.collection {
            if self.collection(id).is_some() {
                self.filters.members = self.source_members(id);
            } else {
                self.filters.collection = None;
                self.filters.members.clear();
            }
            self.filter();
        }
    }
    pub fn collection(&self, id: CollectionId) -> Option<&crate::catalog::Collection> {
        self.session.collections().iter().find(|c| c.id == id)
    }
    pub fn collection_name(&self, id: CollectionId) -> String {
        self.collection(id)
            .map_or_else(String::new, |c| c.name.clone())
    }
    /// The photos a source shows: a collection's (a smart one's as last
    /// worked out), or for a set the photos of every collection inside it,
    /// smart ones too, each once, as Lightroom Classic shows a selected set.
    pub fn source_members(&self, id: CollectionId) -> std::collections::HashSet<PhotoId> {
        let mut photos = self.members_of_collection(id);
        let mut sets = vec![id];
        let mut seen = std::collections::HashSet::from([id]);
        while let Some(set) = sets.pop() {
            for child in self
                .session
                .collections()
                .iter()
                .filter(|c| c.parent == Some(set) && seen.insert(c.id))
            {
                if child.kind == CollectionKind::Set {
                    sets.push(child.id);
                } else {
                    // Smart collections' photos too, as Lightroom shows them.
                    photos.extend(self.members_of_collection(child.id));
                }
            }
        }
        photos
    }
    /// Whether `id` is a collection set.
    pub fn is_set(&self, id: CollectionId) -> bool {
        self.collection(id).map(|c| c.kind) == Some(CollectionKind::Set)
    }
}

impl LibraryCore {
    /// The order collection `id` shows in, as Lightroom keeps one per
    /// collection: its stored sort, else Capture Time, ascending (what
    /// Lightroom Classic 15.6 gives a new collection). Custom Order is a
    /// plain collection's alone, as Lightroom offers it. A set shows in the
    /// folders' order. The folders' is kept to come back to.
    pub fn collection_sort(&mut self, id: CollectionId) {
        use super::sort::Sort;
        let kind = self.collection(id).map(|c| c.kind);
        let quick = self.quick() == Some(id);
        let plain = quick || kind == Some(CollectionKind::Collection);
        let own = plain || kind == Some(CollectionKind::Smart);
        if !own {
            if let Some((sort, reverse)) = self.folder_sort.take() {
                self.filters.sort = sort;
                self.filters.reverse = reverse;
            }
            return;
        }
        let stored = self
            .session
            .catalog()
            .collection_options()
            .ok()
            .and_then(|mut all| all.remove(&id));
        let (sort, reverse) = stored
            .and_then(|o| {
                let sort = super::sort::Sort::from_lightroom(&o.sort)?;
                Some((sort, o.direction == "descending"))
            })
            // Custom Order is a plain collection's alone.
            .filter(|(sort, _)| *sort != Sort::Custom || plain)
            .unwrap_or((Sort::CaptureTime, false));
        if self.folder_sort.is_none() {
            self.folder_sort = Some((self.filters.sort, self.filters.reverse));
        }
        self.filters.sort = sort;
        self.filters.reverse = reverse;
    }
    /// Whether collection `id` shows in an order of its own: a collection,
    /// plain or smart (not a set, which shows in the folders' order).
    pub fn has_own_sort(&self, id: CollectionId) -> bool {
        self.quick() == Some(id)
            || matches!(
                self.collection(id).map(|c| c.kind),
                Some(CollectionKind::Collection | CollectionKind::Smart)
            )
    }
    /// Whether the source shown has a custom order: a plain collection.
    pub fn has_custom_order(&self) -> bool {
        self.filters.collection.is_some_and(|id| {
            self.quick() == Some(id)
                || self.collection(id).map(|c| c.kind) == Some(CollectionKind::Collection)
        })
    }
    /// The sort menu chose `sort`: in a collection, kept as its own, as
    /// Lightroom keeps it (`collection_options`), whatever it is.
    pub fn sort_chosen(&mut self) {
        let Some(id) = self.filters.collection else {
            return;
        };
        if self.folder_sort.is_none() {
            return;
        }
        let options = crate::catalog::CollectionOptions {
            sort: self.filters.sort.lightroom().into(),
            direction: super::sort::lightroom_direction(self.filters.reverse).into(),
        };
        if let Err(e) = self.session.set_collection_options(id, &options) {
            self.messages
                .fail(format!("The collection's sort was not kept: {e:#}"));
        }
    }
}

impl LibraryCore {
    /// Whether photos dragged in the grid reorder it: Custom Order of a
    /// plain collection.
    pub fn reorders_by_drag(&self) -> bool {
        self.filters.sort == super::sort::Sort::Custom && self.has_custom_order()
    }
    /// Custom Order's drag: puts `moved` where they were dropped, before the
    /// photo shown at `at` in the grid (at the end when `at` is past the
    /// last), as one undoable command. Only the photos shown move among
    /// themselves: photos the filter bar hides keep their places in the
    /// order.
    pub fn reorder_shown(&mut self, moved: Vec<PhotoId>, at: usize) -> Result<()> {
        if !self.reorders_by_drag() {
            return Ok(());
        }
        let Some(collection) = self.filters.collection else {
            return Ok(());
        };
        let shown: Vec<PhotoId> = self
            .visible
            .iter()
            .map(|i| self.session.photos()[*i].id)
            .collect();
        let at = at.min(shown.len());
        let moved: Vec<PhotoId> = shown
            .iter()
            .copied()
            .filter(|p| moved.contains(p))
            .collect();
        // The shown photos as they will be on screen.
        let mut arranged: Vec<PhotoId> = shown
            .iter()
            .copied()
            .filter(|p| !moved.contains(p))
            .collect();
        let slot = shown[..at].iter().filter(|p| !moved.contains(p)).count();
        arranged.splice(slot..slot, moved.iter().copied());
        // In the order's own direction.
        if self.filters.reverse {
            arranged.reverse();
        }
        // Into the shown photos' places in the whole order.
        let shown: std::collections::HashSet<PhotoId> = shown.into_iter().collect();
        let mut arranged = arranged.into_iter();
        let order: Vec<PhotoId> = self
            .session
            .catalog()
            .collection_order(collection)?
            .into_iter()
            .map(|p| {
                if shown.contains(&p) {
                    arranged.next().unwrap_or(p)
                } else {
                    p
                }
            })
            .collect();
        let place_before = self.place();
        let Some(before_positions) = self.session.arrange_collection(collection, &order)? else {
            return Ok(());
        };
        let after = self.session.catalog().collection_members(collection)?;
        self.filter();
        let summary = format!(
            "Reordered “{}” · {}",
            self.collection_name(collection),
            plural(moved.len(), "photo", "photos")
        );
        self.record_tree(
            TreeChange::Reordered {
                collection,
                before: before_positions,
                after,
            },
            place_before,
            summary,
        );
        Ok(())
    }
}
