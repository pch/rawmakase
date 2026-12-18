//! Title, caption, note, creator, copyright, location and keywords, and virtual
//! copies with their Copy Names: changes to the catalog
//! that the session's lists must follow.
use super::CatalogSession;
use crate::catalog::{
    EditRowSnapshot, FileMetadata, Merge, MetadataSnapshot, PhotoId, SidecarReport,
};
use crate::metadata::TextField;
use anyhow::Result;
use std::path::PathBuf;

/// A descriptive metadata change to some photos.
#[derive(Clone, Debug, PartialEq)]
pub enum DescriptiveEdit {
    /// The default language's text; empty clears the field.
    Text(TextField, String),
    /// In order; none clears the field.
    Creators(Vec<String>),
    ClearLocation,
    /// Keywords by path, top first.
    AddKeywords(Vec<Vec<String>>),
    /// This keyword itself, chosen rather than typed.
    AddKeyword(i64),
    RemoveKeyword(i64),
    /// Moves the capture time by seconds (Edit Capture Time).
    ShiftCapture(i64),
    /// The note, kept in the catalog only; empty takes it away.
    Note(String),
    /// Default-language texts and the note together, as one change.
    Fields {
        texts: Vec<(TextField, String)>,
        note: Option<String>,
    },
}

/// A change to the Keyword List itself, as its panel makes them.
#[derive(Clone, Debug, PartialEq)]
pub enum KeywordListEdit {
    /// A new keyword, under the keyword given, else at the top level.
    Create {
        name: String,
        parent: Option<i64>,
    },
    Rename {
        id: i64,
        name: String,
    },
    /// These keywords, with every keyword inside them.
    Delete(Vec<i64>),
    /// Every keyword no photo has, nor any keyword inside it.
    PurgeUnused,
}

/// A change saved in the catalog, and whether the lists could be read again
/// after it. When they could not, they still show the catalog as it was before
/// the change, which stands: what depends on it (Undo, the open photo) must
/// follow the change anyway.
#[derive(Debug)]
pub struct Committed<T> {
    pub value: T,
    pub listed: Result<()>,
}

/// What a [`DescriptiveEdit`] changed.
#[derive(Debug)]
pub struct DescriptiveChange {
    pub before: Vec<MetadataSnapshot>,
    pub after: Vec<MetadataSnapshot>,
    /// Reading the photos' keywords back into the lists: the change is saved
    /// either way, so it can be undone even when this failed.
    pub listed: Result<()>,
}

impl CatalogSession {
    /// Makes `edit` to `ids` in the catalog and lists their keywords again.
    pub fn edit_descriptive(
        &mut self,
        ids: &[PhotoId],
        edit: DescriptiveEdit,
    ) -> Result<DescriptiveChange> {
        self.changed();
        let before = self.catalog.metadata_snapshot(ids)?;
        // A capture time is listed with the photo, not only its keywords.
        let times = matches!(edit, DescriptiveEdit::ShiftCapture(_));
        let touches_sidecar = !matches!(&edit, DescriptiveEdit::Note(_))
            && !matches!(&edit, DescriptiveEdit::Fields { texts, .. } if texts.is_empty());
        match edit {
            DescriptiveEdit::Text(field, text) => self.catalog.set_text(ids, field, &text),
            DescriptiveEdit::Creators(names) => self.catalog.set_creators(ids, &names),
            DescriptiveEdit::ClearLocation => self.catalog.clear_location(ids),
            DescriptiveEdit::AddKeywords(paths) => self.catalog.add_keywords(ids, &paths),
            DescriptiveEdit::AddKeyword(keyword) => self.catalog.add_keyword(ids, keyword),
            DescriptiveEdit::RemoveKeyword(keyword) => self.catalog.remove_keyword(ids, keyword),
            DescriptiveEdit::ShiftCapture(seconds) => {
                self.catalog.shift_capture(ids, seconds).map(drop)
            }
            DescriptiveEdit::Note(text) => self.catalog.set_note(ids, &text),
            DescriptiveEdit::Fields { texts, note } => {
                self.catalog.set_fields(ids, &texts, note.as_deref())
            }
        }?;
        if touches_sidecar {
            self.note_sidecar_dirty();
        }
        let after = self.catalog.metadata_snapshot(ids)?;
        let listed = if times {
            self.refresh_photos(ids)
        } else {
            self.refresh_keywords(ids)
        };
        Ok(DescriptiveChange {
            before,
            after,
            listed,
        })
    }
    /// Puts photos' descriptive metadata back as `values` has it, with the
    /// rating, flag and label in `ratings` (none for a change that left them),
    /// then lists them again; `other` is the change's other side
    /// ([`crate::catalog::Catalog::restore_metadata`]). Both are written
    /// before anything is read back, so a failed read never leaves an undo
    /// half done.
    pub fn restore_descriptive(
        &mut self,
        values: &[MetadataSnapshot],
        other: &[MetadataSnapshot],
        ratings: &[(PhotoId, i32, i32, String)],
    ) -> Result<()> {
        self.restore_descriptive_with_edits(values, other, ratings, &[], &[], &[])?
            .listed
    }
    /// [`Self::restore_descriptive`], also restoring raw edit rows in the same
    /// transaction when Read Metadata from Files replaced develop settings,
    /// while they are still `expected`, and of each photo's ratings with a
    /// side in `ratings_other` only the fields the sides differ in
    /// ([`crate::catalog::Catalog::restore_metadata_with_edits`]). Gives the
    /// photos whose edits were left; what was put back stays when the photos
    /// can't be listed again.
    pub(crate) fn restore_descriptive_with_edits(
        &mut self,
        values: &[MetadataSnapshot],
        other: &[MetadataSnapshot],
        ratings: &[(PhotoId, i32, i32, String)],
        ratings_other: &[(PhotoId, i32, i32, String)],
        edits: &[EditRowSnapshot],
        expected: &[EditRowSnapshot],
    ) -> Result<Committed<Vec<PhotoId>>> {
        self.changed();
        let left = self.catalog.restore_metadata_with_edits(
            values,
            other,
            ratings,
            ratings_other,
            edits,
            expected,
        )?;
        self.note_sidecar_dirty();
        let mut ids: Vec<PhotoId> = values.iter().map(|s| s.photo).collect();
        for id in edits
            .iter()
            .map(|e| e.photo)
            .chain(ratings.iter().map(|r| r.0))
        {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        Ok(Committed {
            value: left,
            listed: self.refresh_photos(&ids),
        })
    }
    /// Makes `edit` to the Keyword List; an error means nothing changed.
    /// Every photo that had a keyword the change touched is listed again.
    pub fn edit_keyword_list(
        &mut self,
        edit: KeywordListEdit,
    ) -> Result<Committed<crate::catalog::KeywordChange>> {
        let change = match edit {
            KeywordListEdit::Create { name, parent } => {
                self.catalog_for_write().create_keyword(&name, parent)?.1
            }
            KeywordListEdit::Rename { id, name } => {
                self.catalog_for_write().rename_keyword(id, &name)?
            }
            KeywordListEdit::Delete(ids) => self.catalog_for_write().delete_keywords(&ids)?,
            KeywordListEdit::PurgeUnused => {
                let unused = self.catalog.unused_keywords()?;
                self.catalog_for_write().delete_keywords(&unused)?
            }
        };
        self.note_sidecar_dirty();
        let listed = self.relist_keywords(&change.before, &change.after);
        Ok(Committed {
            value: change,
            listed,
        })
    }
    /// Puts keywords back as `rows` has them, for undo and redo, then lists
    /// again every photo that had one either side.
    pub fn restore_keywords(
        &mut self,
        rows: &crate::catalog::KeywordRows,
        other: &crate::catalog::KeywordRows,
    ) -> Result<()> {
        self.catalog_for_write().restore_keywords(rows)?;
        self.note_sidecar_dirty();
        self.relist_keywords(rows, other)
    }
    fn relist_keywords(
        &mut self,
        a: &crate::catalog::KeywordRows,
        b: &crate::catalog::KeywordRows,
    ) -> Result<()> {
        let mut ids: Vec<PhotoId> = a.photos().chain(b.photos()).collect();
        ids.sort();
        ids.dedup();
        self.refresh_keywords(&ids)
    }
    /// Writes what was read from the files of `ids` (Read Metadata from
    /// Files), replacing the catalog's values, and the `locations` their
    /// cameras' EXIF gives where the catalog has none, in one transaction,
    /// and lists them again. The files' face regions are left out if all
    /// face data was deleted since it had been `deletions` times.
    pub fn apply_file_metadata(
        &mut self,
        ids: &[PhotoId],
        read: &[(PhotoId, PathBuf, FileMetadata)],
        locations: &[(PhotoId, crate::metadata::Location)],
        deletions: i64,
    ) -> Result<SidecarReport> {
        self.apply_file_metadata_with_edits(
            ids,
            read,
            locations,
            deletions,
            Vec::new(),
            &Default::default(),
        )
        .and_then(|written| {
            written.listed?;
            Ok(written.value.report)
        })
    }
    /// [`Self::apply_file_metadata`], saving `ready`, the photos' develop
    /// settings as converted with their History, in the same transaction
    /// ([`crate::catalog::Catalog::apply_file_metadata_with_edits`]). What
    /// was written stays written when the photos can't be listed again.
    pub(crate) fn apply_file_metadata_with_edits(
        &mut self,
        ids: &[PhotoId],
        read: &[(PhotoId, PathBuf, FileMetadata)],
        locations: &[(PhotoId, crate::metadata::Location)],
        deletions: i64,
        ready: Vec<crate::catalog::PreparedEdit>,
        states: &std::collections::HashMap<PhotoId, u64>,
    ) -> Result<Committed<crate::catalog::FilesWritten>> {
        self.changed();
        let value = self.catalog.apply_file_metadata_with_edits(
            read,
            locations,
            Merge::Overwrite,
            Some(deletions),
            ready,
            states,
        )?;
        Ok(Committed {
            value,
            listed: self.refresh_photos(ids),
        })
    }
    /// Names virtual copy `id` `name`, trimmed, in the catalog and the lists.
    pub fn rename_copy(&mut self, id: PhotoId, name: &str) -> Result<()> {
        self.changed();
        self.catalog.set_copy_name(id, name)?;
        if let Some(p) = self.photos.iter_mut().find(|p| p.id == id) {
            p.copy_name = name.trim().to_string();
        }
        Ok(())
    }
    /// Makes a virtual copy of `id` while collection `viewing` (or a folder,
    /// `None`) is shown, and reads the lists again. The copy joins the
    /// collections Lightroom's would ([`crate::catalog::Catalog::create_virtual_copy`]).
    /// An error means no copy was made.
    pub fn create_virtual_copy(
        &mut self,
        id: PhotoId,
        viewing: Option<crate::catalog::CollectionId>,
    ) -> Result<Committed<PhotoId>> {
        self.changed();
        let copy = match viewing {
            Some(viewing) => self.catalog.create_virtual_copy_viewing(id, viewing)?,
            None => self.catalog.create_virtual_copy(id)?,
        };
        Ok(Committed {
            value: copy,
            listed: self.reload(),
        })
    }
    /// Makes copy `id` its photo's master and reads the lists again. An error
    /// means nothing changed. Reading capture times and photo info stops, as what
    /// they read was of the masters before; start it again after.
    pub fn set_copy_as_master(&mut self, id: PhotoId) -> Result<Committed<()>> {
        self.changed();
        self.stop_backfill();
        self.catalog.set_copy_as_master(id)?;
        self.note_sidecar_dirty();
        Ok(Committed {
            value: (),
            listed: self.reload(),
        })
    }
    /// Removes root `root`, which has no folder left in the catalog, and
    /// reads the lists again; whether it was removed (not when a folder
    /// was added to it meanwhile).
    pub fn remove_empty_root(&mut self, root: crate::catalog::RootId) -> Result<Committed<bool>> {
        self.changed();
        let removed = self.catalog.remove_empty_root(root)?;
        let listed = self.reload();
        if removed && listed.is_err() {
            self.roots.retain(|(id, ..)| *id != root);
        }
        Ok(Committed {
            value: removed,
            listed,
        })
    }
    /// Removes virtual copy `id` and reads the lists again. An error means the
    /// copy is still there; once this returns, it is gone and its id may be
    /// given to a new photo, even when reading the lists failed. Reading capture
    /// times and photo info stops, as it may hold the id; start it again after.
    pub fn remove_virtual_copy(&mut self, id: PhotoId) -> Result<Committed<()>> {
        self.changed();
        self.stop_backfill();
        self.catalog.remove_virtual_copy(id)?;
        let listed = self.reload();
        if listed.is_err() {
            // The lists as they were, less the copy: its id may be given to a new
            // photo.
            if let Some(i) = self.photos.iter().position(|p| p.id == id) {
                let copy = self.photos.remove(i);
                self.invalidate_photo_index();
                if let Some(folder) = self.folders.iter_mut().find(|f| f.id == copy.folder) {
                    folder.count = folder.count.saturating_sub(1);
                }
            }
            for members in self.collection_photos.values_mut() {
                members.remove(&id);
            }
            self.previous_import.remove(&id);
        }
        Ok(Committed { value: (), listed })
    }
    /// Removes `folders` and their photos from the catalog, leaving the files,
    /// and reads the lists again; returns the photos removed. An error means
    /// nothing was removed; once this returns, their ids may be given to new
    /// photos, even when reading the lists failed. Reading capture times and
    /// photo info stops; start it again for the photos left. Folders
    /// `exported` are removed only while they are still what was exported.
    pub fn remove_folders(
        &mut self,
        folders: &[crate::catalog::FolderId],
        exported: Option<&crate::catalog::ExportedFolders>,
    ) -> Result<Committed<Vec<PhotoId>>> {
        self.changed();
        self.stop_backfill();
        let removed = match exported {
            Some(exported) => self.catalog.remove_exported_folders(exported)?,
            None => self.catalog.remove_folders(folders)?,
        };
        let listed = self.reload();
        if listed.is_err() {
            // The lists as they were, less what is gone from the catalog: the
            // removed ids may be given to new photos.
            self.photos.retain(|p| !removed.contains(&p.id));
            self.invalidate_photo_index();
            self.folders.retain(|f| !folders.contains(&f.id));
            let roots: std::collections::HashSet<_> = self.folders.iter().map(|f| f.root).collect();
            self.roots.retain(|(root, ..)| roots.contains(root));
            for members in self.collection_photos.values_mut() {
                members.retain(|id| !removed.contains(id));
            }
            self.count_checksums();
        }
        Ok(Committed {
            value: removed,
            listed,
        })
    }
}
