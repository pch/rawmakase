//! Descriptive metadata: title, caption, creator, copyright, capture time,
//! location and keywords, as set in RAWmakase or imported. Each is kept per
//! photo, a virtual copy's apart from its master's. A field with no row is the
//! file's own (its EXIF, at export); a cleared one is empty whatever the file
//! says.
use super::db::{Reads, Sql, Write, sql};
use super::value::row;
use super::{Catalog, PhotoId};
use crate::metadata::{
    Capture, DEFAULT_LANG, Descriptive, Keyword, LangAlt, Location, TextField, Value, keyword_name,
};
use crate::xmp::sidecar::SidecarFields;
use anyhow::{Context, Result, ensure};
use std::collections::{HashMap, HashSet};

/// The column value a text field is stored under.
fn key(field: TextField) -> &'static str {
    match field {
        TextField::Title => "title",
        TextField::Caption => "caption",
        TextField::Copyright => "copyright",
    }
}
const CREATOR: &str = "creator";

/// A photo's descriptive metadata and keywords as they were, absent rows
/// included, to put back on undo.
#[derive(Clone, Debug, PartialEq)]
pub struct MetadataSnapshot {
    pub photo: PhotoId,
    pub descriptive: Descriptive,
    pub keywords: Vec<i64>,
    /// Which of `keywords` naming a face gave (`face_keywords`): one an Undo gives back
    /// is naming's again while a face there is still the person's it names.
    pub given: Vec<i64>,
    /// The capture time it sorts by (`photos.captured`), which a capture
    /// override changes.
    pub captured: String,
    /// Its note; empty for none.
    pub note: String,
}

impl Catalog {
    /// A photo's descriptive overrides.
    pub fn descriptive(&self, id: PhotoId) -> Result<Descriptive> {
        read(&self.db, id)
    }
    /// The overrides of several photos, by photo.
    pub fn descriptive_of(&self, ids: &[PhotoId]) -> Result<HashMap<PhotoId, Descriptive>> {
        // One snapshot, so every photo is read from the same catalog state.
        self.db
            .snapshot(|s| ids.iter().map(|id| Ok((*id, read(s, *id)?))).collect())
    }
    /// Replaces the default language of a field on every photo given, keeping
    /// its other languages; empty text clears the field, every language.
    /// One transaction.
    pub fn set_text(&mut self, ids: &[PhotoId], field: TextField, text: &str) -> Result<()> {
        let sidecar_field = match field {
            TextField::Title => SidecarFields::TITLE,
            TextField::Caption => SidecarFields::CAPTION,
            TextField::Copyright => SidecarFields::COPYRIGHT,
        };
        self.update_descriptive(ids, sidecar_field, |d| set_default_text(d, field, text))
    }
    /// `set_text` for each of `texts`, and `set_note` with `note` when given,
    /// on every photo given, in one transaction.
    pub fn set_fields(
        &mut self,
        ids: &[PhotoId],
        texts: &[(TextField, String)],
        note: Option<&str>,
    ) -> Result<()> {
        self.db.write(|w| {
            for &id in ids {
                if !texts.is_empty() {
                    let before = read(w, id)?;
                    let mut d = before.clone();
                    for (field, text) in texts {
                        set_default_text(&mut d, *field, text);
                    }
                    write(w, id, &d)?;
                    let mut mask = SidecarFields::EMPTY;
                    if d.title != before.title {
                        mask |= SidecarFields::TITLE;
                    }
                    if d.caption != before.caption {
                        mask |= SidecarFields::CAPTION;
                    }
                    if d.copyright != before.copyright {
                        mask |= SidecarFields::COPYRIGHT;
                    }
                    if !mask.is_empty() {
                        super::sidecar::enqueue_if_auto(w, &[id], mask)?;
                    }
                }
                if let Some(note) = note {
                    write_note(w, id, note)?;
                }
            }
            Ok(())
        })
    }
    /// Sets the creators of every photo given, in order; none clears the field.
    pub fn set_creators(&mut self, ids: &[PhotoId], names: &[String]) -> Result<()> {
        let names: Vec<String> = names
            .iter()
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .collect();
        self.update_descriptive(ids, SidecarFields::CREATOR, |d| {
            d.creator = Some(if names.is_empty() {
                Value::Cleared
            } else {
                Value::Set(names.clone())
            });
        })
    }
    /// Leaves the location of every photo given out, its file's included.
    pub fn clear_location(&mut self, ids: &[PhotoId]) -> Result<()> {
        self.update_descriptive(ids, SidecarFields::LOCATION, |d| {
            d.location = Some(Location::Cleared)
        })
    }
    /// A photo's note, kept in the catalog only; empty when it has none.
    pub fn note(&self, id: PhotoId) -> Result<String> {
        note(&self.db, id)
    }
    /// The notes of several photos, by photo, read from one catalog state.
    pub fn notes_of(&self, ids: &[PhotoId]) -> Result<HashMap<PhotoId, String>> {
        self.db
            .snapshot(|s| ids.iter().map(|id| Ok((*id, note(s, *id)?))).collect())
    }
    /// Gives every photo given `text` as its note; empty text takes it away.
    /// One transaction.
    pub fn set_note(&mut self, ids: &[PhotoId], text: &str) -> Result<()> {
        self.db.write(|w| {
            for id in ids {
                write_note(w, *id, text)?;
            }
            Ok(())
        })
    }
    /// Records a capture time from elsewhere than the file, and sorts the
    /// photo by it.
    #[cfg(test)]
    pub fn set_capture(&mut self, id: PhotoId, capture: &Capture) -> Result<()> {
        self.update_descriptive(&[id], SidecarFields::CAPTURE, |d| {
            d.capture = Some(capture.clone())
        })
    }
    /// Lightroom's Edit Capture Time: moves the capture time of every photo
    /// given by `seconds`, as an override that keeps its subseconds and
    /// offset, and sorts it by the new time. A photo with no capture time
    /// (not read yet, or none in its file) is left as it is. One
    /// transaction; how many photos moved.
    pub fn shift_capture(&mut self, ids: &[PhotoId], seconds: i64) -> Result<usize> {
        let mut moved = 0;
        self.db.write(|w| {
            let mut changed = Vec::new();
            for &id in ids {
                let mut d = read(w, id)?;
                let base = match d.capture.take() {
                    Some(capture) => capture,
                    // The time it sorts by, read from the file: its
                    // offset isn't kept in the catalog.
                    None => {
                        let sorted: String = w
                            .read_optional(sql!("SELECT captured FROM photos WHERE id=?"), &[&id])?
                            .context("Unknown photo")?;
                        Capture {
                            captured: sorted.get(..19).unwrap_or_default().into(),
                            subsec: sorted
                                .get(20..)
                                .filter(|f| f.bytes().any(|b| b != b'0'))
                                .map(Into::into),
                            offset: None,
                        }
                    }
                };
                let Some(at) = crate::time::local_seconds(&base.captured) else {
                    continue;
                };
                d.capture = Some(Capture {
                    captured: crate::time::local_text(at + seconds),
                    ..base
                });
                write(w, id, &d)?;
                moved += 1;
                changed.push(id);
            }
            super::sidecar::enqueue_if_auto(w, &changed, SidecarFields::CAPTURE)?;
            Ok(())
        })?;
        Ok(moved)
    }
    /// Reads, changes and writes back the overrides of every photo given, in
    /// one transaction.
    fn update_descriptive(
        &mut self,
        ids: &[PhotoId],
        sidecar_field: SidecarFields,
        mut f: impl FnMut(&mut Descriptive),
    ) -> Result<()> {
        self.db.write(|w| {
            let mut changed = Vec::new();
            for &id in ids {
                let before = read(w, id)?;
                let mut d = before.clone();
                f(&mut d);
                write(w, id, &d)?;
                if d != before {
                    changed.push(id);
                }
            }
            super::sidecar::enqueue_if_auto(w, &changed, sidecar_field)?;
            Ok(())
        })
    }
    /// What `restore_metadata` needs to put these photos back as they are.
    pub fn metadata_snapshot(&self, ids: &[PhotoId]) -> Result<Vec<MetadataSnapshot>> {
        ids.iter()
            .map(|id| metadata_snapshot(&self.db, *id))
            .collect()
    }
    /// Snapshots `ids`' raw edit rows (`recipe`, `local_edits`,
    /// `develop_history`, `lightroom_develop`) in one consistent read, for
    /// Undo and Redo of Read Metadata from Files.
    pub fn edit_row_snapshots(
        &self,
        ids: &[PhotoId],
    ) -> Result<Vec<super::edit_rows::EditRowSnapshot>> {
        self.db.snapshot(|s| {
            ids.iter()
                .map(|id| super::edit_rows::snapshot_edit_rows(s, *id))
                .collect()
        })
    }
    /// Puts photos' descriptive metadata, notes and keywords back as snapshotted,
    /// rows that were absent included, in one transaction: Undo and Redo of
    /// a change, `other` being the change's other side (none: everything goes
    /// back). A location the change left alone stays as it is now, so one the
    /// camera's EXIF gave in the background since isn't taken away.
    pub fn restore_metadata(
        &mut self,
        snapshots: &[MetadataSnapshot],
        other: &[MetadataSnapshot],
    ) -> Result<()> {
        self.restore_metadata_with_edits(snapshots, other, &[], &[], &[], &[])
            .map(|_| ())
    }
    /// [`Self::restore_metadata`], also restoring `edits` in the same
    /// transaction when Read Metadata from Files replaced photos' develop
    /// settings: each only while the photo's settings are still its side in
    /// `expected` (the change's other side), so an edit saved since stays.
    /// When and how they were saved, and History, are not compared: a local
    /// edit undone and saved again leaves the read's settings. Also sets
    /// `ratings`: of each photo with a side in `ratings_other`, only the
    /// fields the two sides differ in, so a field changed only since stays.
    /// Returns the photos whose edits were left.
    pub fn restore_metadata_with_edits(
        &mut self,
        snapshots: &[MetadataSnapshot],
        other: &[MetadataSnapshot],
        ratings: &[super::Ratings],
        ratings_other: &[super::Ratings],
        edits: &[super::edit_rows::EditRowSnapshot],
        expected: &[super::edit_rows::EditRowSnapshot],
    ) -> Result<Vec<PhotoId>> {
        // The lock is taken first: each photo's edit is checked before it is
        // put back, and another writer must wait rather than fail the Undo.
        let sides: HashMap<PhotoId, &MetadataSnapshot> =
            other.iter().map(|o| (o.photo, o)).collect();
        self.db.write_immediate(|w| {
            for s in snapshots {
                let now = read(w, s.photo)?;
                let mut now_keywords: Vec<i64> = w.read(
                    sql!("SELECT keyword FROM photo_keywords WHERE photo=?"),
                    &[&s.photo],
                )?;
                now_keywords.sort_unstable();
                let mut target_keywords = s.keywords.clone();
                target_keywords.sort_unstable();
                target_keywords.dedup();

                // A field the change left alone stays as it is now, so one
                // changed elsewhere since isn't undone: a location the camera's
                // EXIF gave in the background, a keyword added.
                let side = sides.get(&s.photo);
                let kept = |same: fn(&MetadataSnapshot, &MetadataSnapshot) -> bool| {
                    side.is_some_and(|o| same(o, s))
                };
                let mut restored = s.descriptive.clone();
                if kept(|o, s| o.descriptive.title == s.descriptive.title) {
                    restored.title = now.title.clone();
                }
                if kept(|o, s| o.descriptive.caption == s.descriptive.caption) {
                    restored.caption = now.caption.clone();
                }
                if kept(|o, s| o.descriptive.copyright == s.descriptive.copyright) {
                    restored.copyright = now.copyright.clone();
                }
                if kept(|o, s| o.descriptive.creator == s.descriptive.creator) {
                    restored.creator = now.creator.clone();
                }
                if kept(|o, s| o.descriptive.capture == s.descriptive.capture) {
                    restored.capture = now.capture.clone();
                }
                if kept(|o, s| o.descriptive.location == s.descriptive.location) {
                    restored.location = now.location.clone();
                }
                let keywords_kept = kept(|o, s| {
                    let mut a = o.keywords.clone();
                    let mut b = s.keywords.clone();
                    a.sort_unstable();
                    a.dedup();
                    b.sort_unstable();
                    b.dedup();
                    a == b
                });
                if keywords_kept {
                    target_keywords = now_keywords.clone();
                }
                // The time it sorts by goes back only with its capture override:
                // one filled in from the file since stays.
                let capture_changed = now.capture != restored.capture;

                let mut mask = SidecarFields::EMPTY;
                if now.title != restored.title {
                    mask |= SidecarFields::TITLE;
                    if restored.title.is_none() {
                        mask |= SidecarFields::REVERT_TITLE;
                    }
                }
                if now.caption != restored.caption {
                    mask |= SidecarFields::CAPTION;
                    if restored.caption.is_none() {
                        mask |= SidecarFields::REVERT_CAPTION;
                    }
                }
                if now.copyright != restored.copyright {
                    mask |= SidecarFields::COPYRIGHT;
                    if restored.copyright.is_none() {
                        mask |= SidecarFields::REVERT_COPYRIGHT;
                    }
                }
                if now.creator != restored.creator {
                    mask |= SidecarFields::CREATOR;
                    if restored.creator.is_none() {
                        mask |= SidecarFields::REVERT_CREATOR;
                    }
                }
                if capture_changed {
                    mask |= SidecarFields::CAPTURE;
                    if restored.capture.is_none() {
                        mask |= SidecarFields::REVERT_CAPTURE;
                    }
                }
                if now.location != restored.location {
                    mask |= SidecarFields::LOCATION;
                    if restored.location.is_none() {
                        mask |= SidecarFields::REVERT_LOCATION;
                    }
                }
                if now_keywords != target_keywords {
                    mask |= SidecarFields::KEYWORDS;
                }

                write(w, s.photo, &restored)?;
                // As the location: a note the change left alone stays as it
                // is now, so one written elsewhere since isn't undone.
                let note_kept = kept(|o, s| o.note == s.note);
                if !note_kept {
                    write_note(w, s.photo, &s.note)?;
                }
                if capture_changed {
                    w.execute(
                        sql!("UPDATE photos SET captured=? WHERE id=?"),
                        &[&s.captured, &s.photo],
                    )?;
                }
                // Only the difference: a keyword the photo keeps is never taken off
                // and given again, which would forget that naming gave it.
                if !keywords_kept {
                    let has: Vec<i64> = w.read(
                        sql!("SELECT keyword FROM photo_keywords WHERE photo=?"),
                        &[&s.photo],
                    )?;
                    for keyword in has.iter().filter(|k| !s.keywords.contains(k)) {
                        w.execute(
                            sql!("DELETE FROM photo_keywords WHERE photo=? AND keyword=?"),
                            &[&s.photo, keyword],
                        )?;
                    }
                    for keyword in &s.keywords {
                        // Taken off since, its trigger forgot that naming gave it: so it
                        // is again while a face in the photo (its master's, for a virtual
                        // copy) is still confirmed as the person it names, as a Keyword
                        // List change undone puts it back.
                        if tag_photo(w, s.photo, *keyword)? && s.given.contains(keyword) {
                            w.execute(
                                sql!(
                                    "INSERT INTO face_keywords(photo, keyword)
                                     SELECT ?1, ?2 WHERE EXISTS (SELECT 1 FROM photos ph
                                         JOIN faces f ON f.photo = COALESCE(ph.master_id, ph.id)
                                         JOIN people p ON p.id = f.person
                                         WHERE ph.id=?1 AND p.keyword=?2 AND f.state='confirmed')
                                     ON CONFLICT DO NOTHING"
                                ),
                                &[&s.photo, keyword],
                            )?;
                        }
                    }
                }
                super::sidecar::enqueue_if_auto(w, &[s.photo], mask)?;
            }
            let others: HashMap<PhotoId, &super::Ratings> =
                ratings_other.iter().map(|o| (o.0, o)).collect();
            let ratings = ratings
                .iter()
                .map(|r| {
                    let Some(o) = others.get(&r.0) else {
                        return Ok(r.clone());
                    };
                    let now = super::ratings_in(w, r.0)?;
                    Ok((
                        r.0,
                        if r.1 != o.1 { r.1 } else { now.1 },
                        if r.2 != o.2 { r.2 } else { now.2 },
                        if r.3 != o.3 { r.3.clone() } else { now.3 },
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            super::set_metadata_in(w, &ratings)?;
            let mut left = Vec::new();
            for edit in edits {
                if let Some(expected) = expected.iter().find(|e| e.photo == edit.photo)
                    && !super::edit_rows::snapshot_edit_rows(&*w, edit.photo)?
                        .same_settings(expected)
                {
                    left.push(edit.photo);
                    continue;
                }
                // Do not enqueue DEVELOP here: Read Metadata from Files itself
                // does not write back to external sidecars, and undoing or
                // redoing that read must not wipe or degrade another app's crs:*.
                super::edit_rows::restore_edit_rows(w, edit)?;
            }
            Ok(left)
        })
    }
    /// A photo's keywords, each with its path from the top, by path.
    pub fn keywords(&self, id: PhotoId) -> Result<Vec<Keyword>> {
        keywords(&self.db, id)
    }
    /// The keyword at `path` (top first), made where it or its parents are
    /// missing. Names are compared in NFC, case kept.
    #[cfg(any(test, feature = "test-support"))]
    pub fn keyword_at(&mut self, path: &[String]) -> Result<i64> {
        ensure!(!path.is_empty(), "A keyword needs a name");
        self.db.write(|w| keyword_at(w, path))
    }
    /// Adds keywords typed by path (top first) to every photo given, found
    /// as Lightroom finds a typed name (see `keywords::find_typed`) and made
    /// where missing; one transaction.
    pub fn add_keywords(&mut self, ids: &[PhotoId], paths: &[Vec<String>]) -> Result<()> {
        self.db.write(|w| {
            let mut changed = HashSet::new();
            for path in paths {
                let keyword = super::keywords::typed_keyword(w, path)?;
                changed.extend(apply(w, ids, keyword)?);
            }
            let changed: Vec<PhotoId> = changed.into_iter().collect();
            super::sidecar::enqueue_if_auto(w, &changed, SidecarFields::KEYWORDS)?;
            Ok(())
        })
    }
    /// Adds keyword `keyword` itself to every photo given, without looking
    /// its name up again; one transaction.
    pub fn add_keyword(&mut self, ids: &[PhotoId], keyword: i64) -> Result<()> {
        self.db.write(|w| {
            let known: Option<i64> =
                w.read_optional(sql!("SELECT id FROM keywords WHERE id=?"), &[&keyword])?;
            ensure!(known.is_some(), "That keyword is no longer in the catalog");
            let changed = apply(w, ids, keyword)?;
            super::sidecar::enqueue_if_auto(w, &changed, SidecarFields::KEYWORDS)
        })
    }
    /// Removes a keyword from every photo given that has it.
    pub fn remove_keyword(&mut self, ids: &[PhotoId], keyword: i64) -> Result<()> {
        self.db.write(|w| {
            let mut changed = Vec::new();
            for id in ids {
                if w.execute(
                    sql!("DELETE FROM photo_keywords WHERE photo=? AND keyword=?"),
                    &[id, &keyword],
                )? > 0
                {
                    changed.push(*id);
                }
            }
            super::sidecar::enqueue_if_auto(w, &changed, SidecarFields::KEYWORDS)?;
            Ok(())
        })
    }
}

/// A photo's keywords, each with its path from the top, by path.
pub(super) fn keywords(db: &impl Reads, id: PhotoId) -> Result<Vec<Keyword>> {
    let ids: Vec<i64> = db.read(
        sql!("SELECT keyword FROM photo_keywords WHERE photo=?"),
        &[&id],
    )?;
    let mut keywords = ids
        .into_iter()
        .map(|k| keyword(db, k))
        .collect::<Result<Vec<_>>>()?;
    // Lightroom's root, were a photo given it.
    keywords.retain(|k| !k.path.is_empty());
    keywords.sort_by(|a, b| a.path.cmp(&b.path).then(a.id.cmp(&b.id)));
    Ok(keywords)
}

/// What Import Photos' Apply During Import gives a photo it adds, in the
/// transaction that adds it: `creator` and `copyright` replace what its
/// files say (the camera's, a sidecar's), and `keywords` (paths, top first)
/// are added to its own, as Lightroom applies them (measured in Lightroom
/// Classic 2026). An empty field gives nothing.
pub(super) fn apply_import(
    w: &mut Write<'_>,
    photo: PhotoId,
    creator: &str,
    copyright: &str,
    keywords: &[Vec<String>],
) -> Result<()> {
    let (creator, copyright) = (creator.trim(), copyright.trim());
    let mut mask = SidecarFields::EMPTY;
    if !creator.is_empty() || !copyright.is_empty() {
        let mut d = read(w, photo)?;
        if !creator.is_empty() {
            d.creator = Some(Value::Set(vec![creator.to_string()]));
            mask |= SidecarFields::CREATOR;
        }
        if !copyright.is_empty() {
            let slot = d.text_mut(TextField::Copyright);
            let mut langs = match slot.take() {
                Some(Value::Set(langs)) => langs,
                _ => LangAlt::default(),
            };
            langs.0.retain(|(lang, _)| lang != DEFAULT_LANG);
            langs.0.insert(0, (DEFAULT_LANG.into(), copyright.into()));
            *slot = Some(Value::Set(langs));
            mask |= SidecarFields::COPYRIGHT;
        }
        write(w, photo, &d)?;
    }
    for path in keywords {
        let keyword = super::keywords::typed_keyword(w, path)?;
        if !apply(w, &[photo], keyword)?.is_empty() {
            mask |= SidecarFields::KEYWORDS;
        }
    }
    super::sidecar::enqueue_if_auto(w, &[photo], mask)?;
    Ok(())
}

/// Gives `photo` `keyword`, unless it has it already; whether it did.
pub(super) fn tag_photo(w: &mut Write<'_>, photo: PhotoId, keyword: i64) -> Result<bool> {
    Ok(w.execute(
        sql!("INSERT INTO photo_keywords(photo, keyword) VALUES (?, ?) ON CONFLICT DO NOTHING"),
        &[&photo, &keyword],
    )? > 0)
}

/// Gives every photo of `ids` `keyword` as the user applied it, and when one
/// did not have it, makes it the most recently applied keyword, as Lightroom
/// stamps its keywords' `lastApplied`. Returns the photos that gained it.
pub(super) fn apply(w: &mut Write<'_>, ids: &[PhotoId], keyword: i64) -> Result<Vec<PhotoId>> {
    let mut changed = Vec::new();
    for id in ids {
        if tag_photo(w, *id, keyword)? {
            changed.push(*id);
        }
    }
    if !changed.is_empty() {
        super::keywords::stamp_applied(w, keyword)?;
    }
    Ok(changed)
}

/// The keyword at `path`, made where missing. A top-level name is looked
/// up both beside and under Lightroom's root (see `keyword`), and a new
/// top-level keyword goes under the root where there is one, as Lightroom's
/// do.
pub(super) fn keyword_at(w: &mut Write<'_>, path: &[String]) -> Result<i64> {
    row! {
        struct Named {
            id: i64,
            name: String,
        }
    }
    let root: Option<i64> = w.read_optional(
        sql!("SELECT id FROM keywords WHERE name='' AND parent IS NULL ORDER BY id LIMIT 1"),
        &[],
    )?;
    let mut parent: Option<i64> = None;
    for name in path {
        let name = keyword_name(name);
        ensure!(!name.is_empty(), "A keyword needs a name");
        // Not unique: the first of any duplicates Lightroom left.
        let candidates: Vec<Named> = match parent {
            Some(parent) => w.read(
                sql!("SELECT id, name FROM keywords WHERE parent=? ORDER BY id"),
                &[&parent],
            )?,
            None => w.read(
                sql!(
                    "SELECT id, name FROM keywords WHERE parent IS NULL
                     OR parent IN (SELECT id FROM keywords WHERE name='' AND parent IS NULL)
                     ORDER BY id"
                ),
                &[],
            )?,
        };
        let found = candidates
            .into_iter()
            .find(|k| keyword_name(&k.name) == name)
            .map(|k| k.id);
        parent = Some(match found {
            Some(id) => id,
            None => super::keywords::new_keyword(w, &name, parent.or(root))?,
        });
    }
    Ok(parent.unwrap())
}

/// A keyword with its path from the top. Lightroom's hidden root, a
/// nameless keyword with no parent that its top-level keywords are under,
/// is no part of a path; the root itself has an empty one.
fn keyword(db: &impl Reads, id: i64) -> Result<Keyword> {
    row! {
        struct Step {
            name: String,
            parent: Option<i64>,
            included: bool,
            with_parents: bool,
        }
    }
    let mut path = Vec::new();
    // Include on Export of each, from the keyword up.
    let mut include = Vec::new();
    let mut parents = true;
    let mut next = Some(id);
    while let Some(k) = next {
        // A cycle in a damaged catalog would never end.
        ensure!(path.len() < 256, "Keyword hierarchy too deep");
        let step: Step = db
            .read_optional(
                sql!(
                    "SELECT k.name, k.parent, COALESCE(e.include, 1), COALESCE(e.parents, 1)
                     FROM keywords k LEFT JOIN keyword_export e ON e.keyword = k.id WHERE k.id=?"
                ),
                &[&k],
            )?
            .context("Unknown keyword")?;
        if step.name.is_empty() && step.parent.is_none() {
            break;
        }
        if path.is_empty() {
            parents = step.with_parents;
        }
        path.push(step.name);
        include.push(step.included);
        next = step.parent;
    }
    let own = include.first().copied().unwrap_or(true);
    let mut exported: Vec<bool> = include
        .iter()
        .enumerate()
        .map(|(i, included)| own && *included && (i == 0 || parents))
        .collect();
    path.reverse();
    exported.reverse();
    Ok(Keyword {
        id,
        name: path.last().cloned().unwrap_or_default(),
        path,
        exported,
    })
}

/// Replaces the default language of `field`, keeping its other languages;
/// empty text clears the field, every language.
fn set_default_text(d: &mut Descriptive, field: TextField, text: &str) {
    let slot = d.text_mut(field);
    *slot = Some(if text.is_empty() {
        Value::Cleared
    } else {
        let mut langs = match slot.take() {
            Some(Value::Set(langs)) => langs,
            _ => LangAlt::default(),
        };
        langs.0.retain(|(lang, _)| lang != DEFAULT_LANG);
        langs.0.insert(0, (DEFAULT_LANG.into(), text.into()));
        Value::Set(langs)
    });
}

/// A photo's note; empty when it has none.
fn note(db: &impl Reads, id: PhotoId) -> Result<String> {
    Ok(db
        .read_optional(sql!("SELECT text FROM photo_notes WHERE photo=?"), &[&id])?
        .unwrap_or_default())
}

/// Gives photo `id` `text` as its note, or takes it away when empty.
fn write_note(w: &mut Write<'_>, id: PhotoId, text: &str) -> Result<()> {
    if text.is_empty() {
        w.execute(sql!("DELETE FROM photo_notes WHERE photo=?"), &[&id])?;
    } else {
        w.execute(
            sql!(
                "INSERT INTO photo_notes(photo, text) VALUES (?, ?)
                 ON CONFLICT(photo) DO UPDATE SET text=excluded.text"
            ),
            &[&id, &text],
        )?;
    }
    Ok(())
}

/// [`Catalog::metadata_snapshot`] of photo `id`, as `db` has it.
pub(super) fn metadata_snapshot(db: &impl Reads, id: PhotoId) -> Result<MetadataSnapshot> {
    Ok(MetadataSnapshot {
        photo: id,
        descriptive: read(db, id)?,
        keywords: db.read(
            sql!("SELECT keyword FROM photo_keywords WHERE photo=?"),
            &[&id],
        )?,
        given: db.read(
            sql!("SELECT keyword FROM face_keywords WHERE photo=?"),
            &[&id],
        )?,
        captured: db
            .read_optional(sql!("SELECT captured FROM photos WHERE id=?"), &[&id])?
            .context("Unknown photo")?,
        note: note(db, id)?,
    })
}

pub(super) fn read(db: &impl Reads, id: PhotoId) -> Result<Descriptive> {
    row! {
        struct State {
            field: String,
            state: String,
        }
    }
    row! {
        struct Lang {
            lang: String,
            value: String,
        }
    }
    let states: HashMap<String, String> = db
        .read::<State>(
            sql!("SELECT field, state FROM photo_fields WHERE photo=?"),
            &[&id],
        )?
        .into_iter()
        .map(|s| (s.field, s.state))
        .collect();
    let mut d = Descriptive::default();
    for field in TextField::ALL {
        *d.text_mut(field) = match states.get(key(field)).map(String::as_str) {
            Some("set") => {
                let langs: Vec<Lang> = db.read(
                    sql!(
                        "SELECT lang, value FROM photo_text WHERE photo=? AND field=? ORDER BY position"
                    ),
                    &[&id, &key(field)],
                )?;
                Some(Value::Set(LangAlt(
                    langs.into_iter().map(|l| (l.lang, l.value)).collect(),
                )))
            }
            Some(_) => Some(Value::Cleared),
            None => None,
        };
    }
    d.creator = match states.get(CREATOR).map(String::as_str) {
        Some("set") => Some(Value::Set(db.read(
            sql!("SELECT name FROM photo_creators WHERE photo=? ORDER BY position"),
            &[&id],
        )?)),
        Some(_) => Some(Value::Cleared),
        None => None,
    };
    row! {
        struct CaptureRow {
            captured: String,
            subsec: Option<String>,
            offset: Option<String>,
        }
    }
    d.capture = db
        .read_optional::<CaptureRow>(
            sql!(r#"SELECT captured, subsec, "offset" FROM photo_capture WHERE photo=?"#),
            &[&id],
        )?
        .map(|c| Capture {
            captured: c.captured,
            subsec: c.subsec,
            offset: c.offset,
        });
    row! {
        struct LocationRow {
            lat: Option<f64>,
            lon: Option<f64>,
            alt: Option<f64>,
            cleared: bool,
        }
    }
    d.location = db
        .read_optional::<LocationRow>(
            sql!("SELECT lat, lon, alt, cleared FROM photo_location WHERE photo=?"),
            &[&id],
        )?
        .map(|l| match (l.lat, l.lon) {
            (Some(lat), Some(lon)) if !l.cleared => Location::At {
                lat,
                lon,
                alt: l.alt,
            },
            _ => Location::Cleared,
        });
    Ok(d)
}

/// Replaces every descriptive row of a photo with `d`.
pub(super) fn write(w: &mut Write<'_>, id: PhotoId, d: &Descriptive) -> Result<()> {
    for delete in DELETE_ROWS {
        w.execute(delete, &[&id])?;
    }
    let state = |w: &mut Write<'_>, field: &str, set: bool| -> Result<()> {
        w.execute(
            sql!("INSERT INTO photo_fields(photo, field, state) VALUES (?, ?, ?)"),
            &[&id, &field, &if set { "set" } else { "cleared" }],
        )?;
        Ok(())
    };
    for field in TextField::ALL {
        match d.text(field) {
            None => {}
            Some(Value::Cleared) => state(w, key(field), false)?,
            Some(Value::Set(langs)) => {
                state(w, key(field), true)?;
                for (position, (lang, value)) in langs.0.iter().enumerate() {
                    w.execute(
                        sql!(
                            "INSERT INTO photo_text(photo, field, lang, position, value)
                             VALUES (?, ?, ?, ?, ?)
                             ON CONFLICT(photo, field, lang)
                             DO UPDATE SET position=excluded.position, value=excluded.value"
                        ),
                        &[&id, &key(field), lang, &(position as i64), value],
                    )?;
                }
            }
        }
    }
    match &d.creator {
        None => {}
        Some(Value::Cleared) => state(w, CREATOR, false)?,
        Some(Value::Set(names)) => {
            state(w, CREATOR, true)?;
            for (position, name) in names.iter().enumerate() {
                w.execute(
                    sql!("INSERT INTO photo_creators(photo, position, name) VALUES (?, ?, ?)"),
                    &[&id, &(position as i64), name],
                )?;
            }
        }
    }
    if let Some(c) = &d.capture {
        w.execute(
            sql!(r#"INSERT INTO photo_capture(photo, captured, subsec, "offset") VALUES (?, ?, ?, ?)"#),
            &[&id, &c.captured, &c.subsec, &c.offset],
        )?;
        let sort = crate::exif::lightroom_time(&c.captured, c.subsec.as_deref())
            .context("Invalid capture time")?;
        w.execute(
            sql!("UPDATE photos SET captured=? WHERE id=?"),
            &[&sort, &id],
        )?;
    }
    match &d.location {
        None => {}
        Some(Location::Cleared) => {
            w.execute(
                sql!("INSERT INTO photo_location(photo, cleared) VALUES (?, 1)"),
                &[&id],
            )?;
        }
        Some(Location::At { lat, lon, alt }) => {
            w.execute(
                sql!(
                    "INSERT INTO photo_location(photo, lat, lon, alt, cleared) VALUES (?, ?, ?, ?, 0)"
                ),
                &[&id, lat, lon, alt],
            )?;
        }
    }
    Ok(())
}

/// Gives `copy` its own copies of `photo`'s descriptive rows and note.
pub(super) fn copy_rows(w: &mut Write<'_>, photo: PhotoId, copy: PhotoId) -> Result<()> {
    for statement in [
        sql!(
            "INSERT INTO photo_fields(photo, field, state)
             SELECT ?, field, state FROM photo_fields WHERE photo=?"
        ),
        sql!(
            "INSERT INTO photo_text(photo, field, lang, position, value)
             SELECT ?, field, lang, position, value FROM photo_text WHERE photo=?"
        ),
        sql!(
            "INSERT INTO photo_creators(photo, position, name)
             SELECT ?, position, name FROM photo_creators WHERE photo=?"
        ),
        sql!(
            r#"INSERT INTO photo_capture(photo, captured, subsec, "offset")
               SELECT ?, captured, subsec, "offset" FROM photo_capture WHERE photo=?"#
        ),
        sql!(
            "INSERT INTO photo_location(photo, lat, lon, alt, cleared)
             SELECT ?, lat, lon, alt, cleared FROM photo_location WHERE photo=?"
        ),
        sql!("INSERT INTO photo_notes(photo, text) SELECT ?, text FROM photo_notes WHERE photo=?"),
    ] {
        w.execute(statement, &[&copy, &photo])?;
    }
    Ok(())
}

/// Removes every descriptive row of a photo, one statement per table.
pub(super) const DELETE_ROWS: [Sql; 5] = [
    sql!("DELETE FROM photo_fields WHERE photo=?"),
    sql!("DELETE FROM photo_text WHERE photo=?"),
    sql!("DELETE FROM photo_creators WHERE photo=?"),
    sql!("DELETE FROM photo_capture WHERE photo=?"),
    sql!("DELETE FROM photo_location WHERE photo=?"),
];

/// The descriptive tables.
#[cfg(test)]
pub(super) const TABLES: [&str; 5] = [
    "photo_fields",
    "photo_text",
    "photo_creators",
    "photo_capture",
    "photo_location",
];

/// Gives photo `id` `location`, a camera's EXIF GPS, where the catalog has
/// none for it: neither one given (by XMP, Lightroom or the user) nor one
/// removed. In `w`'s transaction; whether it was given.
pub(super) fn fill_location(w: &mut Write<'_>, id: PhotoId, location: &Location) -> Result<bool> {
    let mut d = read(w, id)?;
    if d.location.is_some() {
        return Ok(false);
    }
    d.location = Some(location.clone());
    write(w, id, &d)?;
    Ok(true)
}

#[cfg(test)]
#[path = "exif_location_tests.rs"]
mod exif_location_tests;
