//! Finding people: the faces a scan found and the people they are named as, changed
//! through the catalog so the session's photos and keyword lists follow. Which photos
//! are scanned, and when, is the Library's (`app::library::people`).
use super::{CatalogSession, Committed};
use crate::catalog::{FaceId, FaceScan, PeopleChange, PeopleRows, PersonId, PhotoId, SavedScans};
use anyhow::Result;

impl CatalogSession {
    /// Turns finding people on or off for this catalog.
    pub(crate) fn set_finds_people(&mut self, on: bool) -> Result<()> {
        self.catalog.set_finds_people(on)
    }
    /// Records scans read in the background. Names carried to a face found again
    /// change no keyword, so nothing listed changes.
    pub(crate) fn save_face_scans(&mut self, scans: &[FaceScan]) -> Result<SavedScans> {
        self.catalog.save_face_scans(scans)
    }
    /// Writes grouping's answer for the faces it `known`s.
    pub(crate) fn save_face_grouping(
        &mut self,
        model: &str,
        known: &std::collections::BTreeSet<FaceId>,
        groups: &std::collections::BTreeMap<FaceId, i64>,
        suggestions: &std::collections::BTreeMap<FaceId, PersonId>,
    ) -> Result<()> {
        self.catalog
            .save_face_grouping(model, known, groups, suggestions)
    }
    /// Makes `change` to faces and people, then lists again the photos whose person
    /// keywords it may have changed. An error means nothing changed; the change is
    /// saved even when listing again fails, so it can still be undone.
    pub(crate) fn change_people(&mut self, change: PeopleEdit) -> Result<Committed<PeopleChange>> {
        let change = match change {
            PeopleEdit::Name(faces, name) => self.catalog.name_faces(&faces, &name)?.1,
            PeopleEdit::Confirm(faces, person) => self.catalog.confirm_faces(&faces, person)?,
            PeopleEdit::Unname(faces) => self.catalog.unname_faces(&faces)?,
            PeopleEdit::Reject(faces, person) => self.catalog.reject_faces(&faces, person)?,
            PeopleEdit::Merge { from, into } => self.catalog.merge_people(from, into)?,
            PeopleEdit::Delete(person) => self.catalog.delete_person(person)?,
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
        let restored = self.catalog.restore_people(rows)?;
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
        self.catalog.set_person_hidden(person, hidden)
    }
    /// Deletes every face, scan, rejection and person; keywords stay.
    pub(crate) fn delete_face_data(&mut self) -> Result<()> {
        self.catalog.delete_face_data()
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
pub(crate) enum PeopleEdit {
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
}
