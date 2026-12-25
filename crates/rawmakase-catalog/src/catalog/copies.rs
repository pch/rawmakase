//! Lightroom's virtual copies: photos of the same file with their own edit,
//! metadata and name.
use super::db::{Reads, Write, sql};
use super::{Catalog, PhotoId};
use anyhow::{Context, Result, ensure};

impl Catalog {
    /// Lightroom's Create Virtual Copy: a new photo of the same file with the
    /// edit, rating, flag, label, keywords and descriptive metadata of `id`, named "Copy N" after
    /// its master's other copies, stacked right after `id` (see `stacks`).
    /// As in Lightroom Classic made from a folder, the copy joins the Quick
    /// Collection when `id` is in it, and none of `id`'s other collections
    /// (see [`super::collections::copy_memberships`]). Returns the copy's id.
    pub fn create_virtual_copy(&mut self, id: PhotoId) -> Result<PhotoId> {
        self.make_virtual_copy(id, None)
    }
    /// [`Catalog::create_virtual_copy`] while collection `viewing` is shown:
    /// the copy also joins it when `id` is in it, as Lightroom's does.
    pub fn create_virtual_copy_viewing(
        &mut self,
        id: PhotoId,
        viewing: super::CollectionId,
    ) -> Result<PhotoId> {
        self.make_virtual_copy(id, Some(viewing))
    }
    fn make_virtual_copy(
        &mut self,
        id: PhotoId,
        viewing: Option<super::CollectionId>,
    ) -> Result<PhotoId> {
        self.db.write_immediate(|w| {
            let master: PhotoId = w
                .read_optional(
                    sql!("SELECT COALESCE(master_id, id) FROM photos WHERE id=?"),
                    &[&id],
                )?
                .context("Unknown photo")?;
            let name = unused_copy_name(w, master)?;
            let copy = super::photo_ids::allocate(w)?;
            w.execute(
                sql!(
                    "INSERT INTO photos(id,folder,filename,original_path,captured,rating,flag,label,format,
                        copy_name,master_id,orientation,lightroom_develop)
                     SELECT ?,folder,filename,original_path,captured,rating,flag,label,format,
                        ?,?,orientation,lightroom_develop
                     FROM photos WHERE id=?"
                ),
                &[&copy, &name, &master, &id],
            )?;
            // Its own, never its master's.
            super::photo_uuids::give(w, copy)?;
            super::edit_rows::copy_edit(w, id, copy)?;
            w.execute(
                sql!(
                    "INSERT INTO photo_keywords(photo,keyword)
                     SELECT ?,keyword FROM photo_keywords WHERE photo=?"
                ),
                &[&copy, &id],
            )?;
            // As naming gave them: once Set Copy as Master moves the faces here,
            // unnaming takes them back.
            w.execute(
                sql!(
                    "INSERT INTO face_keywords(photo,keyword)
                     SELECT ?,keyword FROM face_keywords WHERE photo=?"
                ),
                &[&copy, &id],
            )?;
            super::descriptive::copy_rows(w, id, copy)?;
            super::stacks::stack_copy(w, id, copy)?;
            super::collections::copy_memberships(w, id, copy, viewing)?;
            Ok(copy)
        })
    }
    /// Lightroom's Set Copy as Master: the copy becomes the master, and the
    /// former master and the other copies become its copies. What belongs to
    /// the file moves to the new master; each photo's UUID stays with its
    /// row, as its edit does.
    pub fn set_copy_as_master(&mut self, id: PhotoId) -> Result<()> {
        self.db.write_immediate(|w| {
            let master = master_of(w, id)?.context("This photo is already the master")?;
            let name: String =
                w.read_one(sql!("SELECT copy_name FROM photos WHERE id=?"), &[&id])?;
            let name = if name.is_empty() {
                unused_copy_name(w, master)?
            } else {
                name
            };
            w.execute(
                sql!("UPDATE photos SET master_id=?1 WHERE master_id=?2 AND id<>?1"),
                &[&id, &master],
            )?;
            w.execute(
                sql!("UPDATE photos SET master_id=?, copy_name=? WHERE id=?"),
                &[&id, &name, &master],
            )?;
            // Photo info is kept by master; the new one takes it over.
            w.execute(
                sql!(
                    "INSERT INTO photo_info
                     SELECT ?1, camera, lens, focal, aperture, exposure, iso, width, height
                     FROM photo_info WHERE photo=?2
                     ON CONFLICT(photo) DO UPDATE SET camera=excluded.camera, lens=excluded.lens,
                         focal=excluded.focal, aperture=excluded.aperture, exposure=excluded.exposure,
                         iso=excluded.iso, width=excluded.width, height=excluded.height"
                ),
                &[&id, &master],
            )?;
            // So is its file's checksum.
            w.execute(
                sql!("DELETE FROM photo_checksums WHERE photo=?"),
                &[&id],
            )?;
            w.execute(
                sql!("UPDATE photo_checksums SET photo=? WHERE photo=?"),
                &[&id, &master],
            )?;
            // And its editable preview, which its virtual copies share.
            w.execute(
                sql!("DELETE FROM editable_previews WHERE photo=?"),
                &[&id],
            )?;
            w.execute(
                sql!("UPDATE editable_previews SET photo=? WHERE photo=?"),
                &[&id, &master],
            )?;
            // And what it was when it entered the catalog.
            w.execute(
                sql!("DELETE FROM photo_import_facts WHERE photo=?"),
                &[&id],
            )?;
            w.execute(
                sql!("UPDATE photo_import_facts SET photo=? WHERE photo=?"),
                &[&id, &master],
            )?;
            // And what its camera numbered it.
            w.execute(
                sql!("DELETE FROM photo_sequences WHERE photo=?"),
                &[&id],
            )?;
            w.execute(
                sql!("UPDATE photo_sequences SET photo=? WHERE photo=?"),
                &[&id, &master],
            )?;
            // And the faces found in its file, with the scans that found them.
            w.execute(sql!("DELETE FROM face_scans WHERE photo=?"), &[&id])?;
            w.execute(
                sql!("UPDATE face_scans SET photo=? WHERE photo=?"),
                &[&id, &master],
            )?;
            w.execute(sql!("DELETE FROM faces WHERE photo=?"), &[&id])?;
            w.execute(
                sql!("UPDATE faces SET photo=? WHERE photo=?"),
                &[&id, &master],
            )?;
            // And its paired sidecar extensions (e.g. RAW+JPEG).
            w.execute(sql!("DELETE FROM photo_sidecars WHERE photo=?"), &[&id])?;
            w.execute(
                sql!("UPDATE photo_sidecars SET photo=? WHERE photo=?"),
                &[&id, &master],
            )?;
            // The people named in them go with them as keywords.
            super::people::follow_master(w, id, master)?;
            w.execute(
                sql!("UPDATE photos SET master_id=NULL, copy_name='' WHERE id=?"),
                &[&id],
            )?;
            // The former master is now a virtual copy and must not retain a
            // pending sidecar write; the promoted copy becomes the new master.
            w.execute(
                sql!("DELETE FROM sidecar_pending WHERE photo=?"),
                &[&master],
            )?;
            super::sidecar::enqueue_if_auto(w, &[id], crate::xmp::sidecar::SidecarFields::ALL)?;
            // If the promoted copy has no saved RAWmakase recipe, pass `cleared = true`
            // (`REVERT_DEVELOP`) so the old master's stale `crs:*` is replaced by the
            // copy's Lightroom edit or cleared to `HasSettings="False"`.
            let copy_has_recipe: Option<String> = w
                .read_optional(sql!("SELECT recipe FROM photos WHERE id=?"), &[&id])?
                .flatten();
            super::sidecar::enqueue_develop_if_auto(w, &[id], copy_has_recipe.is_none())?;
            Ok(())
        })
    }
    pub fn set_copy_name(&mut self, id: PhotoId, name: &str) -> Result<()> {
        self.db.write_immediate(|w| {
            ensure!(
                master_of(w, id)?.is_some(),
                "Only virtual copies have a copy name"
            );
            w.execute(
                sql!("UPDATE photos SET copy_name=? WHERE id=?"),
                &[&name.trim(), &id],
            )?;
            Ok(())
        })
    }
    /// Removes a virtual copy, with its edit and metadata, from the catalog.
    /// The file and the other photos of it are untouched.
    pub fn remove_virtual_copy(&mut self, id: PhotoId) -> Result<()> {
        self.db.write_immediate(|w| {
            ensure!(
                master_of(w, id)?.is_some(),
                "Only virtual copies can be removed"
            );
            delete_photo(w, id)
        })
    }
}

/// The first "Copy N" none of `master`'s copies is named.
fn unused_copy_name(db: &impl Reads, master: PhotoId) -> Result<String> {
    let names: std::collections::HashSet<String> = db
        .read::<String>(
            sql!("SELECT copy_name FROM photos WHERE master_id=?"),
            &[&master],
        )?
        .into_iter()
        .collect();
    Ok((1..)
        .map(|n| format!("Copy {n}"))
        .find(|name| !names.contains(name))
        .unwrap())
}

/// The master of virtual copy `id`, or `None` when `id` is itself a master.
fn master_of(db: &impl Reads, id: PhotoId) -> Result<Option<PhotoId>> {
    db.read_optional(sql!("SELECT master_id FROM photos WHERE id=?"), &[&id])?
        .context("Unknown photo")
}
/// Deletes photo `id` from the catalog with its edit, history, snapshots and
/// metadata, and its place in collections. Its file is untouched. Its id is
/// never given to another photo.
pub(super) fn delete_photo(w: &mut Write<'_>, id: PhotoId) -> Result<()> {
    super::photo_ids::reserve(w)?;
    super::edit_rows::delete_edits(w, id)?;
    for delete in [
        sql!("DELETE FROM lightroom_history WHERE photo=?"),
        sql!("DELETE FROM photo_keywords WHERE photo=?"),
        sql!("DELETE FROM collection_photos WHERE photo=?"),
        sql!("DELETE FROM photo_info WHERE photo=?"),
        sql!("DELETE FROM photo_checksums WHERE photo=?"),
        sql!("DELETE FROM photo_sequences WHERE photo=?"),
        sql!("DELETE FROM faces WHERE photo=?"),
        sql!("DELETE FROM face_scans WHERE photo=?"),
        sql!("DELETE FROM photo_import_facts WHERE photo=?"),
        sql!("DELETE FROM photo_imports WHERE photo=?"),
        sql!("DELETE FROM stack_photos WHERE photo=?"),
        sql!("DELETE FROM photo_notes WHERE photo=?"),
        sql!("DELETE FROM sidecar_pending WHERE photo=?"),
        sql!("DELETE FROM photo_sidecars WHERE photo=?"),
    ]
    .into_iter()
    .chain(super::descriptive::DELETE_ROWS)
    {
        w.execute(delete, &[&id])?;
    }
    w.execute(sql!("DELETE FROM photos WHERE id=?"), &[&id])?;
    Ok(())
}
