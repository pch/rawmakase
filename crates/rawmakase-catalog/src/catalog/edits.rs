//! A photo's saved edit: its recipe and export options, the spots and masks
//! kept beside them, and the bitmaps recipes refer to by hash.
use super::db::{Reads, Write, sql};
use super::value::row;
use super::{Catalog, PhotoId};
use crate::edits::{Original, SavedEdit, local_edits};
use crate::model::orientation::Orientation;
use crate::storage::Identity;
use crate::{export_settings::ExportOptions, model::recipe::Recipe};
use anyhow::{Context, Result};

/// One photo's change for [`Catalog::change_edits`].
pub enum EditChange<'a, 'b> {
    Save(&'b EditToSave<'a>),
    Clear(EditToClear<'a>),
}

/// One photo's edit to clear, checked as a save is: refused when `original`
/// can't be read or is no longer the photo `source` names, or when its stored
/// edit was saved for another photo, so a clear never removes a protected edit.
#[derive(Clone, Copy)]
pub struct EditToClear<'a> {
    pub id: PhotoId,
    /// The photo's original, as for [`EditToSave::original`].
    pub original: Original<'a>,
    /// The file the clear is meant for: for a Sync's Undo, the file the Sync
    /// read before writing its settings.
    pub source: &'a Identity,
}

/// One photo's edit for [`Catalog::save_edits`].
pub struct EditToSave<'a> {
    pub id: PhotoId,
    /// The photo's original: its file, read when the edit is checked, and for a
    /// photo opened from its editable preview, the identity recorded for that
    /// preview, which stands in for the file only while nothing is at its path.
    pub original: Original<'a>,
    /// The file the edit was made for, as read when its photo was opened or its
    /// settings read: a save to an original that is no longer the same photo
    /// ([`Identity::same_photo`]) is refused, even with no saved edit there to
    /// protect.
    pub source: &'a Identity,
    pub recipe: &'a Recipe,
    pub export: &'a ExportOptions,
    pub history: super::HistoryUpdate<'a>,
}

impl Catalog {
    #[cfg(any(test, feature = "test-support"))]
    /// Stores `bitmap` once and returns the hash that refers to it.
    pub fn put_bitmap(&mut self, bitmap: &crate::storage::bitmaps::Bitmap) -> Result<String> {
        let hash = bitmap.hash();
        let data = bitmap.compress()?;
        self.db.write(|w| insert_bitmap(w, &hash, &data))?;
        Ok(hash)
    }
    #[cfg(test)]
    pub(crate) fn bitmap(&self, hash: &str) -> Result<Option<crate::storage::bitmaps::Bitmap>> {
        let data: Option<Vec<u8>> = self
            .db
            .read_optional(sql!("SELECT data FROM bitmaps WHERE hash=?"), &[&hash])?;
        data.map(|d| crate::storage::bitmaps::Bitmap::decompress(&d))
            .transpose()
    }
    pub fn save_edit<'a>(
        &mut self,
        id: PhotoId,
        original: impl Into<Original<'a>>,
        source: &Identity,
        recipe: &Recipe,
        export: &ExportOptions,
        history: super::HistoryUpdate<'_>,
    ) -> Result<()> {
        self.save_edits(&[EditToSave {
            id,
            original: original.into(),
            source,
            recipe,
            export,
            history,
        }])
    }
    /// Saves several photos' edits in one transaction: all of them, or none when one
    /// fails (as a Sync to many photos is one change).
    pub fn save_edits(&mut self, edits: &[EditToSave<'_>]) -> Result<()> {
        self.change_edits(&edits.iter().map(EditChange::Save).collect::<Vec<_>>())
    }
    /// Saves or clears several photos' edits in one transaction. Clearing returns a
    /// photo to having no RAWmakase edit: no recipe, spots, masks or History.
    pub fn change_edits(&mut self, changes: &[EditChange<'_, '_>]) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        // Read file identities and validate values outside the write lock so
        // no file I/O runs while holding SQLite's write lock.
        let prepared = changes
            .iter()
            .map(|change| self.prepare_edit(change))
            .collect::<Result<Vec<_>>>()?;
        // One time for the whole change, as a Sync to many photos is one edit.
        let edited_at = rawmakase_model::time::now_text();
        let checked = self.db.write_immediate(|w| {
            let checked = prepared
                .into_iter()
                .map(|change| change.check_stored(w))
                .collect::<Result<Vec<_>>>()?;
            super::edit_rows::write_edits(w, &checked, &edited_at)?;
            let saved_ids: Vec<PhotoId> = changes
                .iter()
                .filter_map(|c| match c {
                    EditChange::Save(e) => Some(e.id),
                    EditChange::Clear(_) => None,
                })
                .collect();
            let cleared_ids: Vec<PhotoId> = changes
                .iter()
                .filter_map(|c| match c {
                    EditChange::Clear(e) => Some(e.id),
                    EditChange::Save(_) => None,
                })
                .collect();
            super::sidecar::enqueue_develop_if_auto(w, &saved_ids, false)?;
            super::sidecar::enqueue_develop_if_auto(w, &cleared_ids, true)?;
            Ok(checked)
        })?;
        checked.iter().for_each(|change| change.committed());
        Ok(())
    }
    /// Photo `id`'s file was saved again by another program (Edit In's
    /// external editor): its saved edit, bound to the version `was` names, is
    /// bound to the version `now` names, so it is neither protected nor
    /// refused as an edit of another photo. An edit saved for another photo
    /// stays bound to it. Whether an edit was bound again.
    pub fn follow_rewritten_file(
        &mut self,
        id: PhotoId,
        was: &Identity,
        now: &Identity,
    ) -> Result<bool> {
        self.follow_rewritten_files(&[id], was, now)
    }
    /// Rebinds every saved edit among `ids` (a master and its virtual copies
    /// sharing one rewritten file) from `was` to `now` in a single write
    /// transaction, so either every photo in the family follows or none does.
    /// Returns whether at least one edit was bound again.
    pub fn follow_rewritten_files(
        &mut self,
        ids: &[PhotoId],
        was: &Identity,
        now: &Identity,
    ) -> Result<bool> {
        if ids.is_empty() {
            return Ok(false);
        }
        self.db.write_immediate(|w| {
            let mut any = false;
            for &id in ids {
                if super::edit_rows::refresh_identity(w, id, was, now)?
                    == super::edit_rows::Refresh::Done
                {
                    any = true;
                }
            }
            Ok(any)
        })
    }
    /// The photo's spots and masks, saved apart from its recipe.
    fn local_edits(&self, id: PhotoId) -> Result<crate::model::recipe::LocalEdits> {
        local_edits(local_text(&self.db, id)?.as_deref())
    }
    /// The photo's saved RAWmakase edit, if it has one; an error when it can't be
    /// read or its original ([`Original`]) changed since it was saved.
    pub fn load_edit<'a>(
        &self,
        id: PhotoId,
        original: impl Into<Original<'a>>,
    ) -> Result<Option<SavedEdit>> {
        self.edit_record(id)?.saved(original)
    }
    /// Whether each of `ids` has a saved edit, RAWmakase's or Lightroom's, as
    /// [`super::Photo::edited`] reads it; false for a photo no longer there.
    pub fn edited(&self, ids: &[PhotoId]) -> Result<Vec<bool>> {
        Ok(self
            .preview_states(ids)?
            .into_iter()
            .map(|(edited, _)| edited)
            .collect())
    }
    /// Refresh the adjustment flag and the file preview's orientation together:
    /// saving a recipe supersedes Lightroom's orientation and clearing it restores it.
    pub fn preview_states(&self, ids: &[PhotoId]) -> Result<Vec<(bool, Option<Orientation>)>> {
        row! {
            #[derive(Default)]
            struct State {
                edited: bool,
                orientation: Option<String>,
            }
        }
        self.db.snapshot(|s| {
            ids.iter()
                .map(|id| {
                    let state = s.read_optional::<State>(
                        sql!(
                            "SELECT recipe IS NOT NULL OR length(COALESCE(lightroom_develop,''))>0,
                                    CASE WHEN recipe IS NULL THEN orientation END
                             FROM photos WHERE id=?"
                        ),
                        &[id],
                    )?;
                    let row = state.unwrap_or_default();
                    let target = row
                        .orientation
                        .as_deref()
                        .and_then(crate::lr_develop::orientation);
                    Ok((row.edited, target))
                })
                .collect()
        })
    }
    /// When each edited photo was last edited, as "YYYY-MM-DD HH:MM:SS"
    /// UTC: in RAWmakase, or else in Lightroom, whose history counts seconds
    /// from 2001.
    pub fn edit_times(&self) -> Result<std::collections::HashMap<PhotoId, String>> {
        row! {
            struct Edited {
                id: PhotoId,
                edited: Option<String>,
                created: Option<f64>,
            }
        }
        let rows: Vec<Edited> = self.db.read(
            sql!(
                "SELECT p.id, p.edited_at,
                     (SELECT MAX(h.created) FROM lightroom_history h WHERE h.photo = p.id)
                 FROM photos p
                 WHERE p.edited_at IS NOT NULL
                    OR EXISTS (SELECT 1 FROM lightroom_history h
                               WHERE h.photo = p.id AND h.created IS NOT NULL)"
            ),
            &[],
        )?;
        let mut out = std::collections::HashMap::with_capacity(rows.len());
        for (i, row) in rows.into_iter().enumerate() {
            if i & 255 == 0 {
                self.db.check_cancelled()?;
            }
            let time = row
                .edited
                .or_else(|| row.created.and_then(lightroom_time))
                .context("Lightroom edit time out of range")?;
            out.insert(row.id, time);
        }
        Ok(out)
    }
    /// When photo `id` was last edited, as "YYYY-MM-DD HH:MM:SS" UTC, or
    /// `None` if it has neither a RAWmakase edit time nor a Lightroom history
    /// timestamp.
    pub fn edit_time_of(&self, id: PhotoId) -> Result<Option<String>> {
        row! {
            struct Edited {
                edited: Option<String>,
                created: Option<f64>,
            }
        }
        let row: Option<Edited> = self.db.read_optional(
            sql!(
                "SELECT p.edited_at,
                     (SELECT MAX(h.created) FROM lightroom_history h WHERE h.photo = p.id)
                 FROM photos p
                 WHERE p.id = ?
                   AND (p.edited_at IS NOT NULL
                        OR EXISTS (SELECT 1 FROM lightroom_history h
                                   WHERE h.photo = p.id AND h.created IS NOT NULL))"
            ),
            &[&id],
        )?;
        row.map(|row| {
            row.edited
                .or_else(|| row.created.and_then(lightroom_time))
                .context("Lightroom edit time out of range")
        })
        .transpose()
    }
    /// Changes whenever the photo's edit does: a hash of its recipe, its
    /// spots and masks, and its Lightroom settings. Cheaper than reading
    /// the edit itself, for previews to notice an edit saved elsewhere.
    pub fn edit_stamp(&self, id: PhotoId) -> Result<u64> {
        use std::hash::{Hash, Hasher};
        row! {
            struct Texts {
                recipe: Option<String>,
                lightroom: Option<String>,
                orientation: Option<String>,
                local: Option<String>,
            }
        }
        let texts: Texts = self.db.read_one(
            sql!(
                "SELECT recipe, lightroom_develop, CASE WHEN recipe IS NULL THEN orientation END,
                 (SELECT data FROM local_edits WHERE photo=photos.id) FROM photos WHERE id=?"
            ),
            &[&id],
        )?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        [
            texts.recipe,
            texts.lightroom,
            texts.local,
            texts.orientation,
        ]
        .hash(&mut hasher);
        Ok(hasher.finish())
    }
    /// Changes whenever anything a save of the photo's edit writes does: its
    /// recipe, export options, identity, spots and masks, Lightroom settings
    /// and History. Read before what is built from them, a change made since
    /// shows as a different value.
    pub fn edit_state(&self, id: PhotoId) -> Result<u64> {
        edit_state(&self.db, id)
    }
    /// The photo's [`Self::edit_state`], its [`Self::edit_record`] and its
    /// History as stored, to read with [`super::decode_history`], all from
    /// one state of the catalog: what is built from them is checked against
    /// that state.
    pub fn edit_start(
        &self,
        id: PhotoId,
    ) -> Result<(u64, crate::edits::EditRecord, Option<Vec<u8>>)> {
        self.db.snapshot(|s| {
            Ok((
                edit_state(s, id)?,
                super::edit_records::edit_record(s, id, &self.assets)?,
                s.read_optional(
                    sql!("SELECT data FROM develop_history WHERE photo=?"),
                    &[&id],
                )?,
            ))
        })
    }
    /// Whether the photo has an edit of its own: a saved recipe or Lightroom
    /// settings. Cheaper than reading either.
    pub fn has_edit(&self, id: PhotoId) -> Result<bool> {
        self.db.read_one(
            sql!(
                "SELECT recipe IS NOT NULL OR COALESCE(lightroom_develop, '') <> '' FROM photos WHERE id=?"
            ),
            &[&id],
        )
    }
    /// The edit the photo's previews are rendered from: its saved RAWmakase
    /// recipe with its spots and masks (read, or why it can't be), else its
    /// Lightroom develop text. Unlike [`Catalog::load_edit`] the recipe is not
    /// checked against its file.
    pub fn preview_edit(&self, id: PhotoId) -> Result<PreviewEdit> {
        row! {
            struct Texts {
                recipe: Option<String>,
                lightroom: Option<String>,
                orientation: Option<String>,
            }
        }
        let texts: Texts = self.db.read_one(
            sql!("SELECT recipe, lightroom_develop, orientation FROM photos WHERE id=?"),
            &[&id],
        )?;
        Ok(match (texts.recipe, texts.lightroom) {
            (Some(text), _) => PreviewEdit::Saved(
                (|| -> Result<Box<Recipe>> {
                    let recipe = crate::model::stored_recipe::from_text(
                        &super::recipe_assets::ReadsSource(&self.db),
                        &text,
                    )?;
                    Ok(Box::new(recipe.with_local(self.local_edits(id)?)))
                })()
                .map_err(|e| format!("{e:#}")),
            ),
            (None, Some(lightroom)) if !lightroom.is_empty() => PreviewEdit::Lightroom(
                lightroom,
                texts
                    .orientation
                    .as_deref()
                    .and_then(crate::lr_develop::orientation),
            ),
            (None, _) => PreviewEdit::None,
        })
    }

    /// Returns photo ids whose saved `recipe` or `local_edits` JSON mentions
    /// `"filters"` — a fast SQL prefilter so callers avoid parsing every photo
    /// in a large catalog when checking extension filter usage or invalidation.
    pub fn filter_candidate_photos(&self) -> Result<Vec<PhotoId>> {
        self.db.read(
            sql!(
                "SELECT id FROM photos WHERE recipe LIKE '%\"filters\"%' \
                 UNION \
                 SELECT photo FROM local_edits WHERE data LIKE '%\"filters\"%'"
            ),
            &[],
        )
    }
}

/// What [`Catalog::preview_edit`] finds.
#[derive(Clone, Debug, PartialEq)]
pub enum PreviewEdit {
    /// A saved RAWmakase recipe, with its spots and masks, or why it can't be read.
    Saved(Result<Box<Recipe>, String>),
    /// Lightroom develop settings from an imported catalog.
    Lightroom(String, Option<Orientation>),
    None,
}

/// Stores a compressed bitmap under `hash`, in `w`'s transaction, unless
/// one is there already.
pub(super) fn insert_bitmap(w: &mut Write<'_>, hash: &str, data: &[u8]) -> Result<()> {
    w.execute(
        sql!("INSERT INTO bitmaps(hash, data) VALUES (?, ?) ON CONFLICT DO NOTHING"),
        &[&hash, &data],
    )?;
    Ok(())
}

/// The photo's spots and masks as stored, unread.
pub(super) fn local_text(db: &impl Reads, id: PhotoId) -> Result<Option<String>> {
    db.read_optional(sql!("SELECT data FROM local_edits WHERE photo=?"), &[&id])
}

/// A Lightroom history time, seconds since 2001 (fractions allowed), as
/// catalogs store times. Rounds and limits as SQLite's
/// `datetime(created + 978307200, 'unixepoch')` did: to the millisecond,
/// then down to the second, and `None` before 4714 BC or after 9999.
pub(super) fn lightroom_time(created: f64) -> Option<String> {
    /// Unix time of 2001-01-01, Lightroom's epoch.
    const EPOCH: f64 = 978_307_200.;
    /// Milliseconds from the Julian day epoch (4714 BC) to 1970, and to the
    /// end of 9999.
    const UNIX_JD_MS: f64 = 210_866_760_000_000.;
    const MAX_JD_MS: f64 = 464_269_060_800_000.;
    let julian_ms = (created + EPOCH) * 1000. + UNIX_JD_MS;
    if !(0. ..MAX_JD_MS).contains(&julian_ms) {
        return None;
    }
    let unix_ms = (julian_ms + 0.5) as i64 - UNIX_JD_MS as i64;
    Some(rawmakase_model::time::utc_text(unix_ms.div_euclid(1000)))
}

/// [`Catalog::edit_state`], read through `db`.
pub(super) fn edit_state(db: &impl Reads, id: PhotoId) -> Result<u64> {
    use std::hash::{Hash, Hasher};
    row! {
        struct State {
            recipe: Option<String>,
            export: Option<String>,
            identity: Option<String>,
            lightroom: Option<String>,
            orientation: Option<String>,
            local: Option<String>,
            history: Option<Vec<u8>>,
        }
    }
    let state: State = db.read_one(
        sql!(
            "SELECT recipe, export_options, identity, lightroom_develop, orientation,
             (SELECT data FROM local_edits WHERE photo=photos.id),
             (SELECT data FROM develop_history WHERE photo=photos.id)
             FROM photos WHERE id=?"
        ),
        &[&id],
    )?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    [
        state.recipe,
        state.export,
        state.identity,
        state.lightroom,
        state.orientation,
        state.local,
    ]
    .hash(&mut hasher);
    state.history.hash(&mut hasher);
    Ok(hasher.finish())
}
