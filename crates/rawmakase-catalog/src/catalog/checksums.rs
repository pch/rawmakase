//! Each master photo's file checksum (`photo_checksums`), read in the
//! background, for finding the photo again once its file is moved or renamed
//! outside RAWmakase. Virtual copies have none of their own.
use super::db::{Reads, sql};
use super::value::row;
use super::{Catalog, FolderId, PhotoId};
use crate::storage::{CHECKSUM_VERSION, FileChecksum};
use anyhow::Result;
use std::collections::HashMap;
use std::path::PathBuf;

/// A checksum read from the file of a photo, as it was when the read began.
#[derive(Clone, Debug)]
pub struct ReadChecksum {
    pub photo: PhotoId,
    pub folder: FolderId,
    pub filename: String,
    /// The file it was read from.
    pub path: PathBuf,
    pub checksum: FileChecksum,
}

/// What [`Catalog::save_checksums`] wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedChecksums {
    /// Photos whose checksum was saved.
    pub saved: Vec<PhotoId>,
    /// Net change in masters with a current-version full checksum.
    pub full_delta: isize,
}

impl Catalog {
    /// The checksums on record, by master, of the current version.
    pub fn checksums(&self) -> Result<HashMap<PhotoId, FileChecksum>> {
        stored(&self.db)
    }
    /// How many masters have a full checksum on record, of how many.
    pub fn checksum_count(&self) -> Result<(usize, usize)> {
        row! {
            struct Count {
                masters: i64,
                full: i64,
            }
        }
        let count: Count = self.db.read_one(
            sql!(
                "SELECT
                     (SELECT count(*) FROM photos WHERE master_id IS NULL),
                     (SELECT count(*) FROM photo_checksums c
                      JOIN photos p ON p.id = c.photo
                      WHERE p.master_id IS NULL AND c.version = ? AND c.full_hash IS NOT NULL)"
            ),
            &[&CHECKSUM_VERSION],
        )?;
        Ok((count.full as usize, count.masters as usize))
    }
    /// Records checksums read from files, in one transaction. Each is kept
    /// only while its photo is still a master in the folder, under the name
    /// and at the path it was read from; one replaced, moved, renamed, made
    /// a copy or located elsewhere meanwhile is dropped. Returns the photos
    /// whose checksums were saved and the net change in masters with a full
    /// checksum.
    pub fn save_checksums(&mut self, read: &[ReadChecksum]) -> Result<SavedChecksums> {
        if read.is_empty() {
            return Ok(SavedChecksums::default());
        }
        let computer = self.opener.computer.id.clone();
        self.db.write(|w| {
            let mut saved = Vec::new();
            let mut full_delta: isize = 0;
            let mut folders: HashMap<FolderId, Option<PathBuf>> = HashMap::new();
            for r in read {
                let here = match folders.entry(r.folder) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(super::locations::folder_path(w, &computer, r.folder)?)
                    }
                };
                if here
                    .as_ref()
                    .map(|folder| folder.join(&r.filename))
                    .as_ref()
                    != Some(&r.path)
                {
                    continue;
                }
                let had_full = w
                    .read_optional::<i64>(
                        sql!(
                            "SELECT 1 FROM photo_checksums
                             WHERE photo = ? AND version = ? AND full_hash IS NOT NULL"
                        ),
                        &[&r.photo, &CHECKSUM_VERSION],
                    )?
                    .is_some();
                let identity = serde_json::to_string(&r.checksum.identity)?;
                let size = i64::try_from(r.checksum.size)?;
                let written = w.execute(
                    sql!(
                        "INSERT INTO photo_checksums
                         (photo, size, quick_hash, full_hash, identity, version)
                         SELECT id, ?, ?, ?, ?, ? FROM photos
                         WHERE id = ? AND folder = ? AND filename = ? AND master_id IS NULL
                         ON CONFLICT(photo) DO UPDATE SET size=excluded.size,
                             quick_hash=excluded.quick_hash, full_hash=excluded.full_hash,
                             identity=excluded.identity, version=excluded.version"
                    ),
                    &[
                        &size,
                        &r.checksum.quick,
                        &r.checksum.full,
                        &identity,
                        &CHECKSUM_VERSION,
                        &r.photo,
                        &r.folder,
                        &r.filename,
                    ],
                )?;
                if written > 0 {
                    saved.push(r.photo);
                    match (had_full, r.checksum.full.is_some()) {
                        (false, true) => full_delta += 1,
                        (true, false) => full_delta -= 1,
                        (false, false) | (true, true) => {}
                    }
                }
            }
            Ok(SavedChecksums { saved, full_delta })
        })
    }
}

/// Gives the checksum of `photo`, whose file was replaced by a copy with
/// the same bytes (a move to another volume), the copy's identity `now`,
/// only when it was read from exactly the version `was` names. Returns
/// whether it did.
pub(super) fn refresh_identity(
    w: &mut super::db::Write<'_>,
    photo: PhotoId,
    was: &crate::storage::Identity,
    now: &crate::storage::Identity,
) -> Result<bool> {
    let saved: Option<String> = w.read_optional(
        sql!("SELECT identity FROM photo_checksums WHERE photo=?"),
        &[&photo],
    )?;
    let Some(saved) = saved else {
        return Ok(false);
    };
    if serde_json::from_str::<crate::storage::Identity>(&saved)
        .ok()
        .as_ref()
        != Some(was)
    {
        return Ok(false);
    }
    w.execute(
        sql!("UPDATE photo_checksums SET identity=? WHERE photo=?"),
        &[&serde_json::to_string(now)?, &photo],
    )?;
    Ok(true)
}

/// The checksums on record, by master, of the current version, read in `db`.
pub(super) fn stored(db: &impl Reads) -> Result<HashMap<PhotoId, FileChecksum>> {
    row! {
        struct Stored {
            photo: PhotoId,
            size: i64,
            quick: String,
            full: Option<String>,
            identity: String,
        }
    }
    let rows: Vec<Stored> = db.read(
        sql!(
            "SELECT c.photo, c.size, c.quick_hash, c.full_hash, c.identity
             FROM photo_checksums c JOIN photos p ON p.id = c.photo
             WHERE p.master_id IS NULL AND c.version = ?"
        ),
        &[&CHECKSUM_VERSION],
    )?;
    Ok(rows
        .into_iter()
        // One this release can't read is read again.
        .filter_map(|r| {
            Some((
                r.photo,
                FileChecksum {
                    size: u64::try_from(r.size).ok()?,
                    quick: r.quick,
                    full: r.full,
                    identity: serde_json::from_str(&r.identity).ok()?,
                },
            ))
        })
        .collect())
}

/// The current-version checksum on record for `photo`, read in `db`.
pub(super) fn stored_of(db: &impl Reads, photo: PhotoId) -> Result<Option<FileChecksum>> {
    row! {
        struct Stored {
            size: i64,
            quick: String,
            full: Option<String>,
            identity: String,
        }
    }
    let row: Option<Stored> = db.read_optional(
        sql!(
            "SELECT size, quick_hash, full_hash, identity
             FROM photo_checksums
             WHERE photo = ? AND version = ?"
        ),
        &[&photo, &CHECKSUM_VERSION],
    )?;
    Ok(row.and_then(|r| {
        Some(FileChecksum {
            size: u64::try_from(r.size).ok()?,
            quick: r.quick,
            full: r.full,
            identity: serde_json::from_str(&r.identity).ok()?,
        })
    }))
}
