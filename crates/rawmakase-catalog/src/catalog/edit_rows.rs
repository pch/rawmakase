//! Every write to a photo's edit: its recipe, export options, identity and
//! edit time in `photos`, its spots and masks in `local_edits` and its
//! History in `develop_history` (issue #341). The rules for changing an
//! edit live here, and nowhere else writes those rows; a backend that
//! detected conflicting edits would do it here.
//!
//! Operations: a checked save or clear ([`write_edit`]), of a photo
//! being added too ([`CheckedNew`]), an opaque copy for virtual copies
//! ([`copy_edit`]), an opaque copy of another catalog's edits for Import
//! from Catalog ([`copy_attached`]), a checked identity refresh for a file found moved
//! ([`refresh_identity`]), writing or restoring sidecar Lightroom develop
//! settings ([`write_sidecar_develop`], [`snapshot_edit_rows`], [`restore_edit_rows`]),
//! removal with a virtual copy ([`delete_edits`]),
//! and the catalog upgrade's migration of every stored edit and History
//! ([`migrate_edits`], [`migrate_histories`]).
use super::db::{LightroomWrite, Reads, Write, sql, sqlite_sql};
use super::format_upgrade::{BATCH, Rewrite, Upgrade};
use super::value::row;
use super::{Catalog, EditChange, HistoryUpdate, PhotoId};
use crate::edits::Original;
use crate::storage::Identity;
use crate::{export_settings::ExportOptions, model::recipe::Recipe};
use anyhow::{Result, ensure};

/// A change to one photo's edit, checked and ready to write. Only
/// [`PreparedChange::check_stored`] and [`CheckedNew`] make one, so nothing
/// unchecked is written.
pub(super) struct CheckedChange {
    id: PhotoId,
    save: Option<Checked>,
}
impl CheckedChange {
    /// Notes that the change committed: its mask rasters, profiles and
    /// calibrations are stored.
    pub(super) fn committed(&self) {
        if let Some(save) = &self.save {
            save.assets.saved();
            super::recipe_assets::committed(&save.recipe_assets);
        }
    }
}

/// A change to one photo's edit whose file identity and values have been
/// checked outside the database transaction. Call
/// [`PreparedChange::check_stored`] inside a write transaction to verify the
/// stored edit before writing, without doing any file I/O under the write lock.
pub(super) struct PreparedChange {
    id: PhotoId,
    /// The original's identity as read from disk before the transaction.
    now: Identity,
    save: Option<Checked>,
}
impl PreparedChange {
    pub(super) fn id(&self) -> PhotoId {
        self.id
    }
    /// The ids of the profiles and calibrations the edit stores.
    pub(super) fn asset_ids(&self) -> Vec<String> {
        self.save
            .iter()
            .flat_map(|s| s.recipe_assets.iter().map(|a| a.id.clone()))
            .collect()
    }
    /// Verifies inside `w`'s transaction that any existing saved edit for this
    /// photo was saved for the same photo and can be read by this release,
    /// resolving stored profile and calibration references through `w`.
    pub(super) fn check_stored(self, w: &Write<'_>) -> Result<CheckedChange> {
        let record = super::edit_records::edit_record(
            w,
            self.id,
            &crate::storage::recipe_assets::SharedSource::default(),
        )?;
        let _ = record.saved_for_with(&self.now, &super::recipe_assets::ReadsSource(w))?;
        Ok(CheckedChange {
            id: self.id,
            save: self.save,
        })
    }
}

/// A validated edit, as its rows store it.
struct Checked {
    recipe: String,
    export: String,
    identity: String,
    /// Spots and masks, `None` without any.
    local: Option<String>,
    /// Whether the History is replaced (by `history_data`, none when empty).
    replaces_history: bool,
    /// A replaced History with steps, as stored.
    history_data: Option<Vec<u8>>,
    /// The mask rasters the recipe and a replaced History refer to.
    assets: super::mask_assets::Assets,
    /// The profiles and calibrations the recipe and a replaced History name.
    recipe_assets: Vec<crate::storage::recipe_assets::Asset>,
}

/// The edit of a photo that the same transaction adds, checked as a save is,
/// with no saved edit to replace. Only [`Catalog::check_new_edit`] makes one.
pub(super) struct CheckedNew(Checked);
impl CheckedNew {
    /// The change that writes it for photo `id`, once the photo is inserted.
    pub(super) fn change(self, id: PhotoId) -> CheckedChange {
        CheckedChange {
            id,
            save: Some(self.0),
        }
    }
}

impl Catalog {
    /// Checks `change`'s file on disk and validates its recipe and export
    /// options before acquiring a database write lock: the photo's original is
    /// still the one the edit was made for, and a clear is checked as a save
    /// is, so it is refused while the original can't be read unless a recorded
    /// identity stands in for it ([`Original`]). The stored-edit protection
    /// check itself runs inside the write transaction via
    /// [`PreparedChange::check_stored`].
    pub(super) fn prepare_edit(&self, change: &EditChange<'_, '_>) -> Result<PreparedChange> {
        prepare(change)
    }
    /// Checks the edit of a photo not yet in the catalog, as [`Self::prepare_edit`]
    /// checks a save, for the file `identity` names: the one the edit was
    /// read for, not the file as it is by the time this runs.
    pub(super) fn check_new_edit(
        &self,
        identity: &Identity,
        recipe: &Recipe,
        export: &ExportOptions,
    ) -> Result<CheckedNew> {
        Ok(CheckedNew(checked(
            identity,
            recipe,
            export,
            HistoryUpdate::Keep,
        )?))
    }
}

/// A save checked and its History encoded ahead of the write, on any thread
/// ([`PreparedEdit::new`]), for [`Catalog::apply_file_metadata_with_edits`].
pub struct PreparedEdit(PreparedChange);
impl PreparedEdit {
    /// `edit` checked as [`Catalog::save_edits`] checks it before its write.
    pub fn new(edit: &super::EditToSave<'_>) -> Result<Self> {
        prepare(&EditChange::Save(edit)).map(Self)
    }
    pub fn id(&self) -> PhotoId {
        self.0.id
    }
    pub(super) fn into_change(self) -> PreparedChange {
        self.0
    }
}

/// [`Catalog::prepare_edit`], which reads nothing of the catalog: edits can be
/// prepared on any thread.
pub(super) fn prepare(change: &EditChange<'_, '_>) -> Result<PreparedChange> {
    let e = match change {
        EditChange::Clear(e) => {
            let now = check_original_file(e.original, e.source, "cleared")?;
            return Ok(PreparedChange {
                id: e.id,
                now,
                save: None,
            });
        }
        EditChange::Save(e) => e,
    };
    let now = check_original_file(e.original, e.source, "saved")?;
    // Stored for the file as it is, so a new modification time alone
    // (issue #870) is taken up by the next save. For a photo whose original
    // is absent, that is the identity recorded for its editable preview: an
    // ordinary one, which older releases read as they always have.
    let save = checked(&now, e.recipe, e.export, e.history)?;
    Ok(PreparedChange {
        id: e.id,
        now,
        save: Some(save),
    })
}

/// A valid edit for the file `identity` names, as its rows store it.
fn checked<'a>(
    identity: &Identity,
    recipe: &Recipe,
    export: &ExportOptions,
    history: HistoryUpdate<'a>,
) -> Result<Checked> {
    recipe.validate()?;
    export.validate()?;
    let (saved, local) = recipe.split_local();
    let history_ids = match history {
        HistoryUpdate::Replace(h) => h.mask_asset_ids(),
        HistoryUpdate::Keep => Default::default(),
    };
    let assets = super::mask_assets::assets_of(recipe.mask_asset_ids().chain(history_ids))?;
    // The recipe and every History state in the catalog's stored form, each
    // profile and calibration stored once.
    let mut storer = crate::model::stored_recipe::Storer::new();
    let stored = storer.to_stored(&saved).to_text();
    let history_data = match history {
        HistoryUpdate::Replace(h) if !h.steps.is_empty() => {
            Some(super::develop_history::encode(h, &mut storer)?)
        }
        _ => None,
    };
    Ok(Checked {
        recipe: stored,
        export: serde_json::to_string(export)?,
        identity: serde_json::to_string(identity)?,
        local: (!local.is_empty())
            .then(|| serde_json::to_string(&local))
            .transpose()?,
        replaces_history: matches!(history, HistoryUpdate::Replace(_)),
        history_data,
        assets,
        recipe_assets: storer.into_assets(),
    })
}

/// The identity of `original` on disk now, when it is still the photo `source`
/// names ([`Identity::same_photo`]); otherwise why its edit can't be `done`.
fn check_original_file(original: Original<'_>, source: &Identity, done: &str) -> Result<Identity> {
    let now = original.identity()?;
    if !now.same_photo(source) {
        return Err(rawmakase_model::error::Changed::new(format!(
            "{} changed since its edit was made; edit not {done}",
            original.path.display()
        ))
        .into());
    }
    Ok(now)
}

/// Saves or clears one photo's edit, stamping a save with `edited_at`, as
/// catalogs store times ([`rawmakase_model::time::now_text`]); every photo
/// of one change gets the same. Clearing returns the photo to having no
/// RAWmakase edit: no recipe, spots, masks or History.
pub(super) fn write_edit(w: &mut Write<'_>, change: &CheckedChange, edited_at: &str) -> Result<()> {
    write_edits(w, std::slice::from_ref(change), edited_at)
}

/// [`write_edit`] for each of `changes`, in one transaction that either commits
/// them all or none: a profile or calibration they share is stored once.
pub(super) fn write_edits(
    w: &mut Write<'_>,
    changes: &[CheckedChange],
    edited_at: &str,
) -> Result<()> {
    let mut written = std::collections::HashSet::new();
    for change in changes {
        write_edit_sharing(w, change, edited_at, &mut written)?;
    }
    Ok(())
}

/// [`write_edit`], leaving out the profiles and calibrations in `written`,
/// which this transaction has stored already, and adding the ones it stores.
pub(super) fn write_edit_sharing(
    w: &mut Write<'_>,
    change: &CheckedChange,
    edited_at: &str,
    written: &mut std::collections::HashSet<String>,
) -> Result<()> {
    let id = &change.id;
    let Some(e) = &change.save else {
        ensure!(
            w.execute(
                sql!(
                    "UPDATE photos SET recipe=NULL,export_options=NULL,identity=NULL,edited_at=NULL
                     WHERE id=?"
                ),
                &[id]
            )? == 1,
            "Unknown photo"
        );
        w.execute(sql!("DELETE FROM local_edits WHERE photo=?"), &[id])?;
        w.execute(sql!("DELETE FROM develop_history WHERE photo=?"), &[id])?;
        return Ok(());
    };
    e.assets.write(w)?;
    super::recipe_assets::write_new(w, &e.recipe_assets, written)?;
    ensure!(
        w.execute(
            sql!("UPDATE photos SET recipe=?,export_options=?,identity=?,edited_at=? WHERE id=?"),
            &[&e.recipe, &e.export, &e.identity, &edited_at, id]
        )? == 1,
        "Unknown photo"
    );
    match &e.local {
        None => {
            w.execute(sql!("DELETE FROM local_edits WHERE photo=?"), &[id])?;
        }
        Some(local) => {
            w.execute(
                sql!(
                    "INSERT INTO local_edits(photo, data) VALUES (?, ?)
                     ON CONFLICT(photo) DO UPDATE SET data=excluded.data"
                ),
                &[id, local],
            )?;
        }
    }
    match (e.replaces_history, &e.history_data) {
        (false, _) => {}
        (true, Some(data)) => {
            w.execute(
                sql!(
                    "INSERT INTO develop_history(photo, data) VALUES (?, ?)
                     ON CONFLICT(photo) DO UPDATE SET data=excluded.data"
                ),
                &[id, data],
            )?;
        }
        // An empty History stores as none (Sync's Undo on a photo that had
        // none, a cleared History).
        (true, None) => {
            w.execute(sql!("DELETE FROM develop_history WHERE photo=?"), &[id])?;
        }
    }
    Ok(())
}

/// Gives the new photo `to` the edit of `from` exactly as stored: not
/// checked, not read from the file and not restamped, so an offline photo
/// can be copied, the copy keeps its master's edit time, and a History
/// this release can't read survives unchanged. `to` has none yet.
pub(super) fn copy_edit(w: &mut Write<'_>, from: PhotoId, to: PhotoId) -> Result<()> {
    ensure!(
        w.execute(
            sql!(
                "UPDATE photos SET (recipe, export_options, identity, edited_at) =
                 (SELECT recipe, export_options, identity, edited_at FROM photos WHERE id=?)
                 WHERE id=?"
            ),
            &[&from, &to]
        )? == 1,
        "Unknown photo"
    );
    w.execute(
        sql!("INSERT INTO local_edits(photo, data) SELECT ?, data FROM local_edits WHERE photo=?"),
        &[&to, &from],
    )?;
    // The copy starts with the History of the edit it copies, then goes its own way.
    w.execute(
        sql!(
            "INSERT INTO develop_history(photo, data)
             SELECT ?, data FROM develop_history WHERE photo=?"
        ),
        &[&to, &from],
    )?;
    Ok(())
}

/// One photo's edit rows as stored in the catalog, for Undo and Redo of
/// Read Metadata from Files when a file's develop settings replace them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditRowSnapshot {
    pub photo: PhotoId,
    pub recipe: Option<String>,
    pub export_options: Option<String>,
    pub identity: Option<String>,
    pub edited_at: Option<String>,
    pub lightroom_develop: Option<String>,
    pub orientation: Option<String>,
    pub local_edits: Option<String>,
    pub develop_history: Option<Vec<u8>>,
}

impl EditRowSnapshot {
    /// Whether `other` holds the same edit: everything but when it was saved
    /// and its History.
    pub(super) fn same_settings(&self, other: &Self) -> bool {
        self.photo == other.photo
            && self.recipe == other.recipe
            && self.export_options == other.export_options
            && self.identity == other.identity
            && self.lightroom_develop == other.lightroom_develop
            && self.orientation == other.orientation
            && self.local_edits == other.local_edits
    }
}

/// Reads photo `id`'s raw edit columns (`photos`, `local_edits`,
/// `develop_history`) without parsing them, so Undo and Redo can restore
/// them verbatim.
pub(super) fn snapshot_edit_rows(db: &impl Reads, id: PhotoId) -> Result<EditRowSnapshot> {
    row! {
        struct Columns {
            recipe: Option<String>,
            export_options: Option<String>,
            identity: Option<String>,
            edited_at: Option<String>,
            lightroom_develop: Option<String>,
            orientation: Option<String>,
        }
    }
    let columns: Columns = db.read_one(
        sql!(
            "SELECT recipe, export_options, identity, edited_at, lightroom_develop, orientation
             FROM photos WHERE id=?"
        ),
        &[&id],
    )?;
    let local_edits: Option<String> =
        db.read_optional(sql!("SELECT data FROM local_edits WHERE photo=?"), &[&id])?;
    let develop_history: Option<Vec<u8>> = db.read_optional(
        sql!("SELECT data FROM develop_history WHERE photo=?"),
        &[&id],
    )?;
    Ok(EditRowSnapshot {
        photo: id,
        recipe: columns.recipe,
        export_options: columns.export_options,
        identity: columns.identity,
        edited_at: columns.edited_at,
        lightroom_develop: columns.lightroom_develop,
        orientation: columns.orientation,
        local_edits,
        develop_history,
    })
}

/// Applies Lightroom/Camera Raw develop settings read from a photo's XMP
/// sidecar or embedded XMP packet.
///
/// With `overwrite == false` (Add Photo Folder), fills `lightroom_develop`
/// only when empty and leaves any saved RAWmakase recipe untouched.
/// With `overwrite == true` (Read Metadata from Files), replaces
/// `lightroom_develop` and clears any saved RAWmakase recipe, local edits and
/// History so the file's develop settings take effect. Returns whether any
/// stored edit row changed.
pub(super) fn write_sidecar_develop(
    w: &mut Write<'_>,
    id: PhotoId,
    develop: &str,
    overwrite: bool,
) -> Result<bool> {
    row! {
        struct Current {
            recipe: Option<String>,
            lightroom_develop: Option<String>,
        }
    }
    let current: Current = w.read_one(
        sql!("SELECT recipe, lightroom_develop FROM photos WHERE id=?"),
        &[&id],
    )?;
    if !overwrite {
        if current.recipe.is_some()
            || current
                .lightroom_develop
                .as_deref()
                .is_some_and(|t| !t.is_empty())
        {
            return Ok(false);
        }
        ensure!(
            w.execute(
                sql!("UPDATE photos SET lightroom_develop=? WHERE id=?"),
                &[&develop, &id],
            )? == 1,
            "Unknown photo"
        );
        return Ok(true);
    }
    if current.recipe.is_none() && current.lightroom_develop.as_deref() == Some(develop) {
        return Ok(false);
    }
    ensure!(
        w.execute(
            sql!(
                "UPDATE photos
                 SET recipe=NULL, export_options=NULL, identity=NULL, edited_at=NULL,
                     lightroom_develop=?
                 WHERE id=?"
            ),
            &[&develop, &id],
        )? == 1,
        "Unknown photo"
    );
    w.execute(sql!("DELETE FROM local_edits WHERE photo=?"), &[&id])?;
    w.execute(sql!("DELETE FROM develop_history WHERE photo=?"), &[&id])?;
    Ok(true)
}

/// Restores one photo's raw edit columns (`photos`, `local_edits`,
/// `develop_history`) as captured by [`snapshot_edit_rows`].
pub(super) fn restore_edit_rows(w: &mut Write<'_>, snapshot: &EditRowSnapshot) -> Result<()> {
    let id = &snapshot.photo;
    ensure!(
        w.execute(
            sql!(
                "UPDATE photos
                 SET recipe=?, export_options=?, identity=?, edited_at=?, lightroom_develop=?, orientation=?
                 WHERE id=?"
            ),
            &[
                &snapshot.recipe,
                &snapshot.export_options,
                &snapshot.identity,
                &snapshot.edited_at,
                &snapshot.lightroom_develop,
                &snapshot.orientation,
                id,
            ],
        )? == 1,
        "Unknown photo"
    );
    match &snapshot.local_edits {
        None => {
            w.execute(sql!("DELETE FROM local_edits WHERE photo=?"), &[id])?;
        }
        Some(local) => {
            w.execute(
                sql!(
                    "INSERT INTO local_edits(photo, data) VALUES (?, ?)
                     ON CONFLICT(photo) DO UPDATE SET data=excluded.data"
                ),
                &[id, local],
            )?;
        }
    }
    match &snapshot.develop_history {
        None => {
            w.execute(sql!("DELETE FROM develop_history WHERE photo=?"), &[id])?;
        }
        Some(data) => {
            w.execute(
                sql!(
                    "INSERT INTO develop_history(photo, data) VALUES (?, ?)
                     ON CONFLICT(photo) DO UPDATE SET data=excluded.data"
                ),
                &[id, data],
            )?;
        }
    }
    Ok(())
}

/// What [`refresh_identity`] did to a photo's edit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Refresh {
    /// The photo has no saved edit.
    NoEdit,
    /// Its edit now names the file found.
    Done,
    /// Its edit was saved for another version of the file: it stays
    /// protected, as before the move.
    Protected,
}

/// Copies the edit of every photo of the catalog attached as `src` (see
/// [`super::db::Db::with_catalog`]) to its photo here, whose id is `offset`
/// more, as stored: the edit was checked where it was saved, for the same
/// file, and its rows keep their bytes as [`copy_edit`]'s do. The photos
/// are already inserted, without an edit.
pub(super) fn copy_attached(w: &mut LightroomWrite<'_>, offset: i64) -> Result<()> {
    for statement in [
        sqlite_sql!(
            "UPDATE photos SET (recipe, export_options, identity, edited_at) =
                 (SELECT s.recipe, s.export_options, s.identity, s.edited_at
                  FROM src.photos s WHERE s.id + ?1 = photos.id)
             WHERE id IN (SELECT id + ?1 FROM src.photos)"
        ),
        sqlite_sql!(
            "INSERT INTO local_edits(photo, data) SELECT photo + ?1, data FROM src.local_edits
             WHERE photo IN (SELECT id FROM src.photos)"
        ),
        sqlite_sql!(
            "INSERT INTO develop_history(photo, data)
             SELECT photo + ?1, data FROM src.develop_history
             WHERE photo IN (SELECT id FROM src.photos)"
        ),
    ] {
        w.execute_sqlite(statement, &[&offset])?;
    }
    Ok(())
}

/// Gives the saved edit of `photo`, whose file was found moved, the identity
/// of the file found (`now`), only when that edit was saved for the photo
/// `was` names ([`Identity::same_photo`]) and the file found was verified to
/// have that version's content. An edit saved for another photo stays bound
/// to it.
pub(super) fn refresh_identity(
    w: &mut Write<'_>,
    photo: PhotoId,
    was: &Identity,
    now: &Identity,
) -> Result<Refresh> {
    let saved: Option<Option<String>> =
        w.read_optional(sql!("SELECT identity FROM photos WHERE id=?"), &[&photo])?;
    let Some(Some(saved)) = saved else {
        return Ok(Refresh::NoEdit);
    };
    if !serde_json::from_str::<Identity>(&saved).is_ok_and(|saved| saved.same_photo(was)) {
        return Ok(Refresh::Protected);
    }
    w.execute(
        sql!("UPDATE photos SET identity=? WHERE id=?"),
        &[&serde_json::to_string(now)?, &photo],
    )?;
    Ok(Refresh::Done)
}

/// Removes a photo's spots, masks and History, before the photo itself goes.
pub(super) fn delete_edits(w: &mut Write<'_>, photo: PhotoId) -> Result<()> {
    w.execute(sql!("DELETE FROM local_edits WHERE photo=?"), &[&photo])?;
    w.execute(sql!("DELETE FROM develop_history WHERE photo=?"), &[&photo])?;
    Ok(())
}

/// How many stored edits and Histories an upgrade reads.
pub(super) fn stored_recipes(db: &impl Reads) -> Result<i64> {
    db.read_one(
        sql!(
            "SELECT (SELECT COUNT(*) FROM photos WHERE recipe IS NOT NULL)
                  + (SELECT COUNT(*) FROM develop_history)"
        ),
        &[],
    )
}

/// Rewrites every stored edit as the current format stores it, in the catalog's
/// upgrade ([`Upgrade::recipe`]), a batch at a time. Everything else stays as
/// stored, edit times included; edits this release cannot read are left as they are.
pub(super) fn migrate_edits(w: &mut Write<'_>, u: &mut Upgrade<'_>) -> Result<()> {
    row! {
        struct Edit {
            id: PhotoId,
            recipe: String,
        }
    }
    let mut after = PhotoId(i64::MIN);
    loop {
        let edits: Vec<Edit> = w.read(
            sql!(
                "SELECT id, recipe FROM photos WHERE recipe IS NOT NULL AND id > ?
                 ORDER BY id LIMIT ?"
            ),
            &[&after, &BATCH],
        )?;
        let Some(last) = edits.last() else {
            return Ok(());
        };
        after = last.id;
        let rows = edits.len();
        for edit in edits {
            if let Rewrite::To(recipe, original) = u.recipe(w, &edit.recipe)? {
                w.execute(
                    sql!("UPDATE photos SET recipe=? WHERE id=?"),
                    &[&recipe, &edit.id],
                )?;
                let stored: String =
                    w.read_one(sql!("SELECT recipe FROM photos WHERE id=?"), &[&edit.id])?;
                u.check_recipe(w, &stored, &original)?;
            }
        }
        u.batch_done(rows);
    }
}

/// Rewrites every stored History as the current format stores it, in the
/// catalog's upgrade ([`Upgrade::history`]), a batch at a time; ones this release
/// cannot read are left as they are.
pub(super) fn migrate_histories(w: &mut Write<'_>, u: &mut Upgrade<'_>) -> Result<()> {
    row! {
        struct History {
            photo: PhotoId,
            data: Vec<u8>,
        }
    }
    let mut after = PhotoId(i64::MIN);
    loop {
        let histories: Vec<History> = w.read(
            sql!("SELECT photo, data FROM develop_history WHERE photo > ? ORDER BY photo LIMIT ?"),
            &[&after, &BATCH],
        )?;
        let Some(last) = histories.last() else {
            return Ok(());
        };
        after = last.photo;
        let rows = histories.len();
        for history in histories {
            if let Rewrite::To(data, original) = u.history(w, &history.data)? {
                w.execute(
                    sql!("UPDATE develop_history SET data=? WHERE photo=?"),
                    &[&data, &history.photo],
                )?;
                let stored: Vec<u8> = w.read_one(
                    sql!("SELECT data FROM develop_history WHERE photo=?"),
                    &[&history.photo],
                )?;
                u.check_history(w, &stored, &original)?;
            }
        }
        u.batch_done(rows);
    }
}
