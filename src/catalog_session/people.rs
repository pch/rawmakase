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
        let listed = self.relist_people(&change.before, &change.after);
        Ok(Committed {
            value: change,
            listed,
        })
    }
    /// Puts faces and people back as `rows` has them, for Undo and Redo, then lists
    /// again every photo either side reaches.
    pub(crate) fn restore_people(&mut self, rows: &PeopleRows, other: &PeopleRows) -> Result<()> {
        self.catalog.restore_people(rows)?;
        self.relist_people(rows, other)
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
    fn relist_people(&mut self, a: &PeopleRows, b: &PeopleRows) -> Result<()> {
        let mut ids: Vec<PhotoId> = a.photos().iter().chain(b.photos()).copied().collect();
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
