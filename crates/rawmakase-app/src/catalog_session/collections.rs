//! Collections, collection sets and their photos: changes to the catalog
//! that the session's `collections` and `collection_photos` follow.
use super::CatalogSession;
use crate::catalog::{
    Collection, CollectionId, CollectionKind, Member, MembershipChange, PhotoId, RemovedCollections,
};
use anyhow::Result;

impl CatalogSession {
    /// Adds `add` to `collection` after its last photo and takes `remove`
    /// out of it, in the catalog and the lists. Returns what changed, with
    /// positions.
    pub fn change_collection(
        &mut self,
        collection: CollectionId,
        add: &[PhotoId],
        remove: &[PhotoId],
    ) -> Result<MembershipChange> {
        let change = self
            .catalog_for_write()
            .change_collection(collection, add, remove)?;
        self.follow_members(collection, &change);
        Ok(change)
    }
    /// Puts `add` back at their positions, takes `remove` out and gives
    /// `positions` theirs, for Undo and Redo, in the catalog and the lists.
    pub fn put_back_members(
        &mut self,
        collection: CollectionId,
        add: &[Member],
        remove: &[PhotoId],
        positions: &[Member],
    ) -> Result<MembershipChange> {
        let change = self
            .catalog_for_write()
            .put_back_members(collection, add, remove, positions)?;
        self.follow_members(collection, &change);
        Ok(change)
    }
    /// Create Smart Collection: `name` in set `parent` (or at the top) with
    /// `rules`, in the catalog and the lists. Returns its id.
    pub fn create_smart_collection(
        &mut self,
        name: &str,
        parent: Option<CollectionId>,
        rules: &crate::catalog::SmartRules,
    ) -> Result<CollectionId> {
        self.changed();
        let id = self.catalog.create_smart_collection(name, parent, rules)?;
        self.collections = self.catalog.collections()?;
        self.smart_rules.insert(id, rules.clone());
        Ok(id)
    }
    /// Gives smart collection `id` `rules`, in the catalog and the lists.
    pub fn set_smart_rules(
        &mut self,
        id: CollectionId,
        rules: &crate::catalog::SmartRules,
    ) -> Result<()> {
        self.changed();
        self.catalog.set_smart_rules(id, rules)?;
        self.smart_rules.insert(id, rules.clone());
        Ok(())
    }
    /// Takes smart collection `id`'s rules away, as an older release's import
    /// left it: Undo of the first rules saved for it.
    pub fn clear_smart_rules(&mut self, id: CollectionId) -> Result<()> {
        self.changed();
        self.catalog.clear_smart_rules(id)?;
        self.smart_rules.remove(&id);
        Ok(())
    }
    /// Smart collection `id`'s rules as stored.
    pub fn smart_rules_of(&self, id: CollectionId) -> Option<&crate::catalog::SmartRules> {
        self.smart_rules.get(&id)
    }
    /// Makes a collection of `photos`, or a collection set (`photos` must be
    /// empty), in the catalog and the lists: all of it, or nothing.
    pub fn create_collection(
        &mut self,
        kind: CollectionKind,
        name: &str,
        parent: Option<CollectionId>,
        photos: &[PhotoId],
    ) -> Result<CollectionId> {
        anyhow::ensure!(
            kind == CollectionKind::Collection || photos.is_empty(),
            "A collection set can't take photos"
        );
        let id = if kind == CollectionKind::Collection {
            let (id, change) = self
                .catalog_for_write()
                .create_collection_of(name, parent, photos)?;
            self.follow_members(id, &change);
            id
        } else {
            let id = self
                .catalog_for_write()
                .create_collection(kind, name, parent)?;
            self.changed();
            id
        };
        self.list_collection(Collection {
            id,
            name: name.trim().to_string(),
            parent,
            kind,
            takes_photos: kind == CollectionKind::Collection,
        });
        Ok(id)
    }
    /// Renames a collection or set, in the catalog and the lists.
    pub fn rename_collection(&mut self, id: CollectionId, name: &str) -> Result<()> {
        self.catalog_for_write().rename_collection(id, name)?;
        // What smart collections see (the Collection rule's names) changed.
        self.changed();
        if let Some(i) = self.collections.iter().position(|c| c.id == id) {
            let mut collection = self.collections.remove(i);
            collection.name = name.trim().to_string();
            self.list_collection(collection);
        }
        Ok(())
    }
    /// Moves a collection or set to the top or into a set, in the catalog
    /// and the lists.
    pub fn move_collection(
        &mut self,
        id: CollectionId,
        parent: Option<CollectionId>,
    ) -> Result<()> {
        self.catalog_for_write().move_collection(id, parent)?;
        // What smart collections see (the Collection rule's names) changed.
        self.changed();
        if let Some(c) = self.collections.iter_mut().find(|c| c.id == id) {
            c.parent = parent;
        }
        Ok(())
    }
    /// Deletes collections and sets with everything inside them, in the
    /// catalog and the lists.
    pub fn remove_collections(&mut self, ids: &[CollectionId]) -> Result<RemovedCollections> {
        let removed = self.catalog_for_write().remove_collections(ids)?;
        // What smart collections see (the Collection rule's names) changed.
        self.changed();
        let gone: std::collections::HashSet<CollectionId> = removed.ids().collect();
        self.collections.retain(|c| !gone.contains(&c.id));
        self.smart_rules.retain(|id, _| !gone.contains(id));
        self.collection_photos.retain(|id, _| !gone.contains(id));
        if self.target_collection.is_some_and(|id| gone.contains(&id)) {
            self.deleted_target = self.target_collection.take();
        }
        if !self
            .collections
            .iter()
            .any(|c| c.kind == CollectionKind::Smart)
        {
            self.smart.clear();
        }
        Ok(removed)
    }
    /// Puts back what [`Self::remove_collections`] deleted, in the catalog
    /// and the lists; photos no longer in the catalog stay out.
    pub fn restore_collections(&mut self, removed: &RemovedCollections) -> Result<()> {
        self.catalog_for_write().restore_collections(removed)?;
        self.list_restored(removed);
        self.refresh_restored_target();
        Ok(())
    }
    /// The lists after `removed` was put back in the catalog.
    fn list_restored(&mut self, removed: &RemovedCollections) {
        // What smart collections see (the Collection rule's names) changed.
        self.changed();
        for collection in removed.collections() {
            self.list_collection(collection);
        }
        // The rules come back with their smart collections, whatever the
        // lists were read again meanwhile.
        for (id, rules) in removed.smart_rules() {
            self.smart_rules.insert(id, rules.clone());
        }
        let listed: std::collections::HashSet<PhotoId> = self.photos.iter().map(|p| p.id).collect();
        for (collection, photo) in removed.members() {
            let members = self.collection_photos.entry(collection).or_default();
            if listed.contains(&photo) {
                members.insert(photo);
            }
        }
    }
    /// Save Quick Collection, in the catalog and the lists, in one
    /// transaction: returns the new collection, the Quick Collection and
    /// the photos taken out of it, with their positions.
    pub fn save_quick_collection(
        &mut self,
        name: &str,
        clear: bool,
    ) -> Result<(CollectionId, CollectionId, MembershipChange)> {
        let quick = self
            .quick_collection()
            .ok_or_else(|| anyhow::anyhow!("There is no Quick Collection"))?;
        let (id, cleared) = self
            .catalog_for_write()
            .save_quick_collection(name, clear)?;
        let members = self
            .collection_photos
            .get(&quick)
            .cloned()
            .unwrap_or_default();
        self.list_collection(Collection {
            id,
            name: name.trim().to_string(),
            parent: None,
            kind: CollectionKind::Collection,
            takes_photos: true,
        });
        self.collection_photos.insert(id, members);
        self.follow_members(quick, &cleared);
        Ok((id, quick, cleared))
    }
    /// Undoes [`Self::save_quick_collection`], in the catalog and the lists,
    /// in one transaction; returns what Redo puts back.
    pub fn unsave_quick_collection(
        &mut self,
        id: CollectionId,
        quick: CollectionId,
        cleared: &[Member],
    ) -> Result<RemovedCollections> {
        let removed = self
            .catalog_for_write()
            .unsave_quick_collection(id, quick, cleared)?;
        let listed: std::collections::HashSet<PhotoId> = self.photos.iter().map(|p| p.id).collect();
        let back = MembershipChange {
            added: cleared
                .iter()
                .filter(|m| listed.contains(&m.0))
                .cloned()
                .collect(),
            ..Default::default()
        };
        self.follow_members(quick, &back);
        self.collections.retain(|c| c.id != id);
        self.collection_photos.remove(&id);
        if self.target_collection == Some(id) {
            self.deleted_target = self.target_collection.take();
        }
        Ok(removed)
    }
    /// Redoes [`Self::save_quick_collection`], in the catalog and the lists,
    /// in one transaction.
    pub fn resave_quick_collection(
        &mut self,
        removed: &RemovedCollections,
        quick: CollectionId,
        cleared: &[PhotoId],
    ) -> Result<()> {
        let change = self
            .catalog_for_write()
            .resave_quick_collection(removed, quick, cleared)?;
        self.list_restored(removed);
        self.follow_members(quick, &change);
        self.refresh_restored_target();
        Ok(())
    }
    /// Adds `collection` to the list where the catalog lists it, by name and id.
    fn list_collection(&mut self, collection: Collection) {
        let at = self
            .collections
            .partition_point(|c| (&c.name, c.id) <= (&collection.name, collection.id));
        self.collections.insert(at, collection);
    }
    /// Makes `id` Lightroom's target collection; `None` the Quick Collection.
    pub fn set_target_collection(&mut self, id: Option<CollectionId>) -> Result<()> {
        self.catalog_for_write().set_target_collection(id)?;
        self.target_collection = self
            .catalog
            .target_collection()
            .unwrap_or_else(|_| id.filter(|id| Some(*id) != self.quick_collection()));
        self.deleted_target = None;
        Ok(())
    }
    /// Refreshes the cached target collection after restoring removed
    /// collections. Falls back to the remembered deleted target id if the
    /// post-commit catalog read fails so the cache never stays stuck at `None`.
    fn refresh_restored_target(&mut self) {
        match self.catalog.target_collection() {
            Ok(target) => {
                self.target_collection = target;
                if target.is_some() {
                    self.deleted_target = None;
                }
            }
            Err(_) => {
                if let Some(id) = self.deleted_target
                    && self
                        .collections
                        .iter()
                        .any(|c| c.id == id && c.kind == CollectionKind::Collection)
                {
                    self.target_collection = Some(id);
                    self.deleted_target = None;
                }
            }
        }
    }
    /// Custom Order's drag, in the catalog: see
    /// [`crate::catalog::Catalog::arrange_collection`]. Returns every
    /// photo's position before, for Undo, or `None` when nothing moved.
    pub fn arrange_collection(
        &mut self,
        collection: CollectionId,
        order: &[PhotoId],
    ) -> Result<Option<Vec<Member>>> {
        self.changed();
        self.catalog.arrange_collection(collection, order)
    }
    /// Undo and Redo of Custom Order's drag: every position as it was.
    pub fn restore_positions(
        &mut self,
        collection: CollectionId,
        members: &[Member],
    ) -> Result<()> {
        self.changed();
        self.catalog.restore_positions(collection, members)
    }
    /// Keeps a collection's sort, as Lightroom's sortType and sortDirection.
    pub fn set_collection_options(
        &mut self,
        id: CollectionId,
        options: &crate::catalog::CollectionOptions,
    ) -> Result<()> {
        self.catalog_for_write().set_collection_options(id, options)
    }
    /// Makes the lists follow a change the catalog made: removals first, as
    /// the catalog makes them.
    fn follow_members(&mut self, collection: CollectionId, change: &MembershipChange) {
        self.changed();
        let members = self.collection_photos.entry(collection).or_default();
        for (id, _) in &change.removed {
            members.remove(id);
        }
        members.extend(change.added.iter().map(|m| m.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Catalog, CatalogLocation, Position};
    use crate::catalog_session::Opened;

    /// A photo both taken out and put back in one change stays in, in the
    /// lists as in the catalog.
    #[test]
    fn the_lists_follow_a_change_that_removes_and_adds_one_photo() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        image::RgbImage::new(8, 8).save(folder.join("a.jpg"))?;
        let path = directory.path().join("library.rawmakase");
        let mut catalog = Catalog::create(&path)?;
        catalog.add_folder(&folder)?;
        drop(catalog);
        let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        let a = session.photos()[0].id;
        let quick = session.ensure_quick_collection()?;
        session.change_collection(quick, &[a], &[])?;
        session.put_back_members(quick, &[(a, Some(Position::new("4")))], &[a], &[])?;
        session.change_collection(quick, &[a], &[a])?;
        assert!(session.collection_photos()[&quick].contains(&a));
        assert_eq!(
            session.catalog().collection_members(quick)?,
            [(a, Some(Position::new("1")))]
        );
        Ok(())
    }

    fn session() -> Result<(tempfile::TempDir, CatalogSession, Vec<PhotoId>)> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        for name in ["a.jpg", "b.jpg", "c.jpg"] {
            image::RgbImage::new(8, 8).save(folder.join(name))?;
        }
        let path = directory.path().join("library.rawmakase");
        let mut catalog = Catalog::create(&path)?;
        catalog.add_folder(&folder)?;
        drop(catalog);
        let Opened { session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        // By id, the order members are listed in.
        let mut ids: Vec<PhotoId> = session.photos().iter().map(|p| p.id).collect();
        ids.sort();
        Ok((directory, session, ids))
    }

    /// What the session lists, as the catalog read again would list it.
    fn assert_in_step(session: &CatalogSession) -> Result<()> {
        let read: Vec<(CollectionId, String, Option<CollectionId>, CollectionKind)> = session
            .catalog
            .collections()?
            .into_iter()
            .map(|c| (c.id, c.name, c.parent, c.kind))
            .collect();
        let listed: Vec<_> = session
            .collections()
            .iter()
            .map(|c| (c.id, c.name.clone(), c.parent, c.kind))
            .collect();
        assert_eq!(listed, read);
        let mut members = session.catalog.collection_photos()?;
        members.retain(|_, m| !m.is_empty());
        let mut listed = session.collection_photos().clone();
        listed.retain(|_, m| !m.is_empty());
        assert_eq!(listed, members);
        assert_eq!(
            session.target_collection(),
            session.catalog.target_collection()?
        );
        Ok(())
    }

    #[test]
    fn collection_changes_keep_the_lists_in_step_with_the_catalog() -> Result<()> {
        let (_directory, mut session, ids) = session()?;
        let trips = session.create_collection(CollectionKind::Set, "Trips", None, &[])?;
        let japan =
            session.create_collection(CollectionKind::Collection, " Japan ", Some(trips), &[])?;
        let best = session.create_collection(CollectionKind::Collection, "Best", None, &[])?;
        assert_in_step(&session)?;
        let change = session.change_collection(japan, &ids[..2], &[])?;
        assert_eq!(change.added.len(), 2);
        session.change_collection(best, &ids[2..], &[])?;
        session.rename_collection(best, "Zebras")?;
        session.move_collection(japan, None)?;
        assert_in_step(&session)?;

        let removed = session.change_collection(japan, &[], &[ids[0]])?;
        assert_eq!(removed.removed, [(ids[0], Some(Position::new("1")))]);
        session.put_back_members(japan, &removed.removed, &[], &[])?;
        assert_eq!(
            session.catalog.collection_members(japan)?,
            [
                (ids[0], Some(Position::new("1"))),
                (ids[1], Some(Position::new("2")))
            ]
        );

        session.move_collection(japan, Some(trips))?;
        session.set_target_collection(Some(japan))?;
        assert_eq!(session.target_collection(), Some(japan));
        assert_in_step(&session)?;
        let deleted = session.remove_collections(&[trips])?;
        assert_in_step(&session)?;
        assert_eq!(session.target_collection(), None);
        assert!(!session.collections().iter().any(|c| c.id == japan));
        session.restore_collections(&deleted)?;
        assert_in_step(&session)?;
        assert_eq!(session.target_collection(), Some(japan));
        assert_eq!(session.collection_photos()[&japan].len(), 2);

        // Saving the Quick Collection, targeting it, then undoing and redoing
        // keeps the cached target collection in step too.
        let quick = session.ensure_quick_collection()?;
        session.change_collection(quick, &ids[..1], &[])?;
        let (saved, quick, cleared) = session.save_quick_collection("Saved Quick", true)?;
        session.set_target_collection(Some(saved))?;
        assert_eq!(session.target_collection(), Some(saved));
        assert_in_step(&session)?;
        let unsaved = session.unsave_quick_collection(saved, quick, &cleared.removed)?;
        assert_eq!(session.target_collection(), None);
        assert_in_step(&session)?;
        session.resave_quick_collection(&unsaved, quick, &ids[..1])?;
        assert_eq!(session.target_collection(), Some(saved));
        assert_in_step(&session)?;

        session.set_target_collection(Some(quick))?;
        assert_eq!(session.target_collection(), None);
        assert_in_step(&session)?;
        Ok(())
    }

    #[test]
    fn restoring_a_removed_target_recovers_cached_target_when_meta_read_fails() -> Result<()> {
        let (_directory, mut session, _) = session()?;
        let japan = session.create_collection(CollectionKind::Collection, "Japan", None, &[])?;
        session.set_target_collection(Some(japan))?;
        assert_eq!(session.target_collection(), Some(japan));
        let removed = session.remove_collections(&[japan])?;
        assert_eq!(session.target_collection(), None);

        // `restore_collections` writes collections/members without touching
        // `meta`, so hiding `meta` makes only the post-commit target read fail.
        session
            .catalog
            .db_for_tests()
            .execute_batch("ALTER TABLE meta RENAME TO meta_gone")?;
        session.restore_collections(&removed)?;
        assert_eq!(session.target_collection(), Some(japan));
        Ok(())
    }
}
