//! Finding people: the faces a scan found and the people they are named as, changed
//! through the catalog so the session's photos and keyword lists follow. Which photos
//! are scanned, and when, is the Library's (`app::library::people`).
use super::{CatalogSession, Committed};
use crate::catalog::{FaceId, FaceScan, PeopleChange, PeopleRows, PersonId, PhotoId, SavedScans};
use anyhow::Result;

impl CatalogSession {
    /// Turns finding people on or off for this catalog.
    pub(crate) fn set_finds_people(&mut self, on: bool) -> Result<()> {
        self.catalog_for_write().set_finds_people(on)
    }
    /// Turns offering the faces of each Import Photos for naming on or off.
    pub(crate) fn set_names_people_after_import(&mut self, on: bool) -> Result<()> {
        self.catalog_for_write().set_names_people_after_import(on)
    }
    /// Records scans read in the background, started when all face data had been
    /// deleted `deletions` times, where that was read. Names carried to a face found
    /// again change no keyword; a person keyword taken off because its face was not
    /// found again is listed again, and the sidecar writer told. The scans are saved
    /// even when listing again fails.
    pub(crate) fn save_face_scans(
        &mut self,
        scans: &[FaceScan],
        deletions: Option<i64>,
    ) -> Result<Committed<SavedScans>> {
        let saved = match deletions {
            Some(deletions) => self
                .catalog_for_write()
                .save_face_scans_since(scans, deletions)?,
            None => self.catalog_for_write().save_face_scans(scans)?,
        };
        let listed = if saved.untagged.is_empty() {
            Ok(())
        } else {
            self.note_sidecar_dirty();
            let mut ids = saved.untagged.clone();
            ids.sort();
            ids.dedup();
            self.refresh_keywords(&ids)
        };
        Ok(Committed {
            value: saved,
            listed,
        })
    }
    /// Writes grouping's answer for the faces it `known`s; `false` when finding people
    /// is off, as the catalog says then, and nothing was written.
    pub(crate) fn save_face_grouping(
        &mut self,
        model: &str,
        known: &std::collections::BTreeSet<FaceId>,
        groups: &std::collections::BTreeMap<FaceId, i64>,
        suggestions: &std::collections::BTreeMap<FaceId, PersonId>,
    ) -> Result<bool> {
        self.catalog_for_write()
            .save_face_grouping(model, known, groups, suggestions)
    }
    /// Makes `change` to faces and people, then lists again the photos whose person
    /// keywords it may have changed. An error means nothing changed; the change is
    /// saved even when listing again fails, so it can still be undone.
    pub(crate) fn change_people(&mut self, change: PeopleEdit) -> Result<Committed<PeopleChange>> {
        let change = match change {
            PeopleEdit::Name(faces, name) => self.catalog_for_write().name_faces(&faces, &name)?.1,
            PeopleEdit::Confirm(faces, person) => {
                self.catalog_for_write().confirm_faces(&faces, person)?
            }
            PeopleEdit::Unname(faces) => self.catalog_for_write().unname_faces(&faces)?,
            PeopleEdit::Reject(faces, person) => {
                self.catalog_for_write().reject_faces(&faces, person)?
            }
            PeopleEdit::Merge { from, into } => {
                self.catalog_for_write().merge_people(from, into)?
            }
            PeopleEdit::Delete(person) => self.catalog_for_write().delete_person(person)?,
        };
        self.note_sidecar_dirty();
        let listed = self.relist_people(&change.before, &change.after, &[]);
        Ok(Committed {
            value: change,
            listed,
        })
    }
    /// Puts faces and people back as `rows` has them, for Undo and Redo, then lists
    /// again every photo either side reaches, and the master Set Copy as Master moved
    /// their faces to since. Says whether a person put back took over someone named
    /// by their keyword since ([`crate::catalog::Restored::took_over`]): faces
    /// outside the rows changed then. That holds when listing the photos again fails:
    /// the change is made by then.
    pub(crate) fn restore_people(
        &mut self,
        rows: &PeopleRows,
        other: &PeopleRows,
    ) -> Result<Committed<bool>> {
        let restored = self.catalog_for_write().restore_people(rows)?;
        self.note_sidecar_dirty();
        let listed = self.relist_people(rows, other, &restored.photos);
        Ok(Committed {
            value: restored.took_over,
            listed,
        })
    }
    /// Hides a person from the People view, or shows them again; not undone, as
    /// Lightroom's isn't.
    pub(crate) fn set_person_hidden(&mut self, person: PersonId, hidden: bool) -> Result<()> {
        self.catalog_for_write().set_person_hidden(person, hidden)
    }
    /// Deletes every face, scan, rejection and person; keywords stay.
    pub(crate) fn delete_face_data(&mut self) -> Result<()> {
        self.catalog_for_write().delete_face_data()
    }
    fn relist_people(&mut self, a: &PeopleRows, b: &PeopleRows, more: &[PhotoId]) -> Result<()> {
        let mut ids: Vec<PhotoId> = a
            .photos()
            .iter()
            .chain(b.photos())
            .chain(more)
            .copied()
            .collect();
        ids.sort();
        ids.dedup();
        // A virtual copy lists its own keywords; the faces are its master's.
        self.refresh_keywords(&ids)
    }
}

/// A change to faces and people, as the People view and the Loupe make them; each is
/// one step for Undo.
#[derive(Clone, Debug, PartialEq)]
pub enum PeopleEdit {
    /// Faces named by a name: the person of that name, made where there is none.
    Name(Vec<FaceId>, String),
    Confirm(Vec<FaceId>, PersonId),
    Unname(Vec<FaceId>),
    /// Not this person.
    Reject(Vec<FaceId>, PersonId),
    Merge {
        from: PersonId,
        into: PersonId,
    },
    Delete(PersonId),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Catalog, CatalogLocation, FoundFace};

    /// Undo of a naming after Set Copy as Master moved its faces to the copy: the new
    /// master's keywords are listed as the catalog has them.
    #[test]
    fn undoing_a_name_lists_the_new_masters_keywords() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        image::RgbImage::new(8, 8).save(folder.join("a.jpg"))?;
        let path = directory.path().join("library.rawmakase");
        let mut catalog = Catalog::create(&path)?;
        catalog.add_folder(&folder)?;
        let master = catalog.photos()?[0].id;
        let copy = catalog.create_virtual_copy(master)?;
        catalog.set_finds_people(true)?;
        let saved = catalog.save_face_scans(&[FaceScan {
            photo: master,
            model: "faces".into(),
            identity: crate::storage::Identity::read(&folder.join("a.jpg"))?,
            size: (8, 8),
            orientation: Some(1),
            faces: vec![FoundFace {
                bbox: [0.1, 0.1, 0.5, 0.5],
                score: 0.9,
                pixels: 100.,
                landmarks: [[0.2, 0.2]; 5],
                embedding: vec![1., 0.],
            }],
        }])?;
        drop(catalog);
        let mut session = CatalogSession::open(&CatalogLocation::from(&path))?.session;
        let keywords = |session: &CatalogSession, id: PhotoId| {
            session
                .photos()
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.keywords.clone())
                .unwrap_or_default()
        };
        let named = session
            .change_people(PeopleEdit::Name(saved.added, "Ann".into()))?
            .value;
        session.set_copy_as_master(copy)?;
        assert_eq!(keywords(&session, copy), ["Ann < People"]);
        session.restore_people(&named.before, &named.after)?;
        assert!(keywords(&session, copy).is_empty());
        session.restore_people(&named.after, &named.before)?;
        assert_eq!(keywords(&session, copy), ["Ann < People"]);
        Ok(())
    }

    /// A name given or undone changes keywords, so the sidecar writer is told there is
    /// something to write, rather than find it at the next unrelated change.
    #[test]
    fn naming_and_its_undo_wake_the_sidecar_writer() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        image::RgbImage::new(8, 8).save(folder.join("a.jpg"))?;
        let path = directory.path().join("library.rawmakase");
        let mut catalog = Catalog::create(&path)?;
        catalog.add_folder(&folder)?;
        let photo = catalog.photos()?[0].id;
        catalog.set_finds_people(true)?;
        catalog.set_sidecar_settings(crate::catalog::SidecarSettings {
            auto_write: true,
            write_develop: false,
            naming: crate::catalog::SidecarNaming::FullExtension,
        })?;
        let saved = catalog.save_face_scans(&[FaceScan {
            photo,
            model: "faces".into(),
            identity: crate::storage::Identity::read(&folder.join("a.jpg"))?,
            size: (8, 8),
            orientation: Some(1),
            faces: vec![FoundFace {
                bbox: [0.1, 0.1, 0.5, 0.5],
                score: 0.9,
                pixels: 100.,
                landmarks: [[0.2, 0.2]; 5],
                embedding: vec![1., 0.],
            }],
        }])?;
        drop(catalog);
        let mut session = CatalogSession::open(&CatalogLocation::from(&path))?.session;
        session.take_sidecar_dirty();
        let change = session
            .change_people(PeopleEdit::Name(saved.added, "Ann".into()))?
            .value;
        assert!(session.take_sidecar_dirty(), "named");
        session.restore_people(&change.before, &change.after)?;
        assert!(session.take_sidecar_dirty(), "undone");
        Ok(())
    }

    /// A rescan that loses the only face named Ann takes Ann's keyword off the photo
    /// in the catalog, so the photo's keywords are listed again and the sidecar writer
    /// is told, as a name taken away by hand would.
    #[test]
    fn a_rescan_that_takes_a_keyword_away_lists_it_and_wakes_the_sidecar_writer() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        image::RgbImage::new(8, 8).save(folder.join("a.jpg"))?;
        let path = directory.path().join("library.rawmakase");
        let mut catalog = Catalog::create(&path)?;
        catalog.add_folder(&folder)?;
        let photo = catalog.photos()?[0].id;
        catalog.set_finds_people(true)?;
        catalog.set_sidecar_settings(crate::catalog::SidecarSettings {
            auto_write: true,
            write_develop: false,
            naming: crate::catalog::SidecarNaming::FullExtension,
        })?;
        let scan = |bbox| FaceScan {
            photo,
            model: "faces".into(),
            identity: crate::storage::Identity::read(&folder.join("a.jpg")).unwrap(),
            size: (8, 8),
            orientation: Some(1),
            faces: vec![FoundFace {
                bbox,
                score: 0.9,
                pixels: 100.,
                landmarks: [[0.2, 0.2]; 5],
                embedding: vec![1., 0.],
            }],
        };
        let saved = catalog.save_face_scans(&[scan([0.1, 0.1, 0.3, 0.3])])?;
        drop(catalog);
        let mut session = CatalogSession::open(&CatalogLocation::from(&path))?.session;
        session.change_people(PeopleEdit::Name(saved.added, "Ann".into()))?;
        let keywords = |session: &CatalogSession| {
            session
                .photos()
                .iter()
                .find(|p| p.id == photo)
                .map(|p| p.keywords.clone())
                .unwrap_or_default()
        };
        assert_eq!(keywords(&session), ["Ann < People"]);
        session.take_sidecar_dirty();
        // The file changed, so the scan that follows replaces the faces found before.
        image::RgbImage::new(16, 16).save(folder.join("a.jpg"))?;
        let rescanned = session.save_face_scans(&[scan([0.6, 0.6, 0.9, 0.9])], None)?;
        assert!(rescanned.listed.is_ok());
        assert_eq!(
            rescanned.value.removed.len(),
            1,
            "the named face was not found again"
        );
        assert!(keywords(&session).is_empty());
        assert!(session.take_sidecar_dirty());
        Ok(())
    }
}
