//! Applying what the user accepted from a [`SyncPlan`], in two phases each
//! consistent on its own: one transaction moves, renames and removes
//! photos and removes folders left empty; then the new files are added
//! through Add Folder's own steps. Every action is checked again first, on
//! disk and in the catalog, and one that no longer holds is skipped and
//! reported, never forced.
use super::digest;
use super::scan::{Listing, list, resolve_disk_sidecar};
use super::{
    FamilyDigest, FileState, Move, NotChecked, PlanKind, SidecarUpdate, SyncPlan, Target,
    current_master, state_of,
};
use crate::catalog::copies::delete_photo;
use crate::catalog::db::{Reads, Write, sql};
use crate::catalog::edit_rows::{Refresh, refresh_identity};
use crate::catalog::ingest::{Matched, Matcher, Place, folder_id, known_in_photos_or_sidecars};
use crate::catalog::locations::folder_path;
use crate::catalog::paired_sidecars;
use crate::catalog::sidecar::caseless;
use crate::catalog::{Catalog, FolderId, NewPhotoDefaults, PhotoId, RootId, SidecarReport};
use crate::storage::Identity;
use anyhow::{Result, ensure};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// What the user accepted from a plan.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Accepted {
    /// Photos to update, each with the file it is now: a move of the plan,
    /// or an option of one of its choices.
    pub moves: Vec<(PhotoId, PathBuf)>,
    /// Files to add.
    pub additions: Vec<PathBuf>,
    /// Missing photos to remove from the catalog, with their copies.
    pub removals: Vec<PhotoId>,
    /// Present masters whose sidecar list should be updated as planned.
    pub sidecar_updates: Vec<PhotoId>,
}

impl SyncPlan {
    /// What the review starts with ticked, as Lightroom's: verified moves,
    /// new files and sidecar updates; neither probable moves, copies of photos
    /// already in the catalog nor removals. Find on Disk's file picked is
    /// ticked too, verified or not: the user chose it.
    pub fn default_accepted(&self) -> Accepted {
        let picked = self.picked();
        Accepted {
            moves: self
                .moves
                .iter()
                .filter(|m| m.verified || picked == Some(*m))
                .map(|m| (m.photo, m.to.clone()))
                .collect(),
            additions: self
                .additions
                .iter()
                .filter(|a| a.copy_of.is_empty())
                .map(|a| a.file.clone())
                .collect(),
            removals: Vec::new(),
            sidecar_updates: self.sidecar_updates.iter().map(|u| u.photo).collect(),
        }
    }
}

/// What applying did.
#[derive(Debug, Default)]
pub struct Applied {
    /// Photos updated to their new file, each with its copies.
    pub moved: Vec<PhotoId>,
    /// Of those, photos whose edit was saved for another version of the
    /// file than the one found, and stays protected.
    pub protected: Vec<PhotoId>,
    /// Photos removed, copies included; their ids may be given to new photos.
    pub removed: Vec<PhotoId>,
    /// Catalog folders removed, left empty.
    pub folders_removed: Vec<FolderId>,
    /// Present masters whose paired sidecars were updated.
    pub sidecars_updated: usize,
    pub added: usize,
    /// What reading the added photos' sidecars found.
    pub report: SidecarReport,
    /// Actions skipped because something changed since the scan.
    pub skipped: Vec<NotChecked>,
    /// Adding the new files failed; the moves and removals stand.
    pub add_error: Option<anyhow::Error>,
}

impl Catalog {
    /// Applies `accepted` from `plan`. `online` observes volumes as the scan
    /// did; `open` is the photo open in Develop, which can be moved, only by
    /// a verified match, but not removed. Nothing on disk is changed.
    pub fn apply_folder_sync(
        &mut self,
        plan: &SyncPlan,
        accepted: &Accepted,
        online: &dyn Fn(&Path) -> bool,
        open: Option<PhotoId>,
        defaults: &NewPhotoDefaults,
    ) -> Result<Applied> {
        let moves = chosen_moves(plan, accepted)?;
        let finding = matches!(plan.kind, PlanKind::FindOnDisk { .. });
        ensure!(
            !finding
                || (accepted.additions.is_empty()
                    && accepted.removals.is_empty()
                    && accepted.sidecar_updates.is_empty()),
            "Find on Disk only relinks photos"
        );
        let mut applied = Applied::default();
        let skip = |applied: &mut Applied, path: &Path, reason: &str| {
            applied.skipped.push(NotChecked {
                path: path.to_path_buf(),
                reason: reason.into(),
            })
        };
        // On disk, just before the transaction: the file found is as it
        // was scanned, and the old file still missing by the scan's rules.
        let folders = self.db.snapshot(|s| self.locate_folders(s))?;
        let anchor_of = |id: PhotoId| {
            plan.scanned
                .get(&id)
                .and_then(|(m, _)| folders.get(&m.folder))
                .and_then(|f| f.anchor.clone())
        };
        let still_missing = |id: PhotoId, path: &Path| {
            state_of(Some(path), anchor_of(id).as_deref(), online) == FileState::Missing
        };
        // A move from an offline location, verified: its old file must still
        // not be there, offline or missing.
        let still_absent = |m: &Move| {
            if !m.offline {
                return still_missing(m.photo, &m.from);
            }
            matches!(
                state_of(Some(&m.from), anchor_of(m.photo).as_deref(), online),
                FileState::Missing | FileState::Unavailable
            )
        };
        let matcher = crate::catalog::ingest::Matcher::new(self)?;
        let mut ready: Vec<&Move> = Vec::new();
        for m in moves {
            if !plan.scanned.contains_key(&m.photo) {
                skip(
                    &mut applied,
                    &m.from,
                    "changed in the catalog during the scan",
                );
            } else if Identity::read(&m.to).ok().as_ref() != Some(&m.identity) {
                skip(&mut applied, &m.to, "changed since the scan");
            } else if !still_absent(m) {
                skip(&mut applied, &m.from, "no longer missing");
            } else if !placed_as(&matcher, m) {
                skip(
                    &mut applied,
                    &m.to,
                    "its folder is elsewhere in the catalog now",
                );
            } else {
                ready.push(m);
            }
        }
        let mut removals: Vec<(PhotoId, PathBuf)> = Vec::new();
        for id in &accepted.removals {
            let Some(missing) = plan.missing.iter().find(|m| m.photo == *id) else {
                anyhow::bail!("Not a missing photo of this synchronization");
            };
            if !plan.scanned.contains_key(id) {
                skip(
                    &mut applied,
                    &missing.path,
                    "changed in the catalog during the scan",
                );
            } else if open == Some(*id) {
                skip(&mut applied, &missing.path, "open in Develop");
            } else if !still_missing(*id, &missing.path) {
                skip(&mut applied, &missing.path, "no longer missing");
            } else {
                removals.push((*id, missing.path.clone()));
            }
        }
        // Still gone, by the same evidence as a missing photo: absent from
        // a location that lists and is online.
        let gone_folders: Vec<FolderId> = plan
            .gone_folders
            .iter()
            .filter(|id| {
                folders.get(id).is_some_and(|f| {
                    let absent = f.path.as_ref().is_some_and(|p| {
                        matches!(std::fs::symlink_metadata(p),
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound)
                    });
                    let anchor = f.anchor.as_deref();
                    absent
                        && anchor.is_some_and(|a| {
                            Some(a) != f.path.as_deref() && super::list_all(a).is_ok() && online(a)
                        })
                })
            })
            .copied()
            .collect();
        // Accepted sidecar updates, each checked once.
        let offered_sidecars: HashMap<PhotoId, &SidecarUpdate> =
            plan.sidecar_updates.iter().map(|u| (u.photo, u)).collect();
        let mut seen_sidecars = HashSet::new();
        let mut sidecar_updates: Vec<&SidecarUpdate> = Vec::new();
        for id in &accepted.sidecar_updates {
            let u = offered_sidecars
                .get(id)
                .copied()
                .ok_or_else(|| anyhow::anyhow!("Not a sidecar update of this synchronization"))?;
            ensure!(
                seen_sidecars.insert(*id),
                "A sidecar update was chosen twice"
            );
            if !plan.scanned.contains_key(id) {
                skip(
                    &mut applied,
                    &u.master_path,
                    "changed in the catalog during the scan",
                );
            } else {
                sidecar_updates.push(u);
            }
        }
        // The new files as scanned, rechecked before anything is written.
        let offered: HashMap<&PathBuf, &super::Addition> =
            plan.additions.iter().map(|a| (&a.file, a)).collect();
        let mut files: Vec<PathBuf> = Vec::new();
        let mut splits: HashMap<PathBuf, (PhotoId, String)> = HashMap::new();
        for file in &accepted.additions {
            let addition = offered
                .get(file)
                .ok_or_else(|| anyhow::anyhow!("Not a new file of this synchronization"))?;
            if let Some((raw_master, _)) = &addition.split_from
                && !plan.scanned.contains_key(raw_master)
            {
                skip(&mut applied, file, "changed in the catalog during the scan");
                continue;
            }
            match Identity::read(file) {
                Ok(now) if now == addition.identity => {
                    files.push(file.clone());
                    if let Some(split) = &addition.split_from {
                        splits.insert(file.clone(), split.clone());
                    }
                }
                Ok(_) => skip(&mut applied, file, "changed since the scan"),
                Err(_) => skip(&mut applied, file, "no longer there"),
            }
        }
        // Files claimed by planned moves (accepted or not), move choices, or
        // duplicate-copy additions must never be hijacked into a RAW's
        // `photo_sidecars` during Phase 1 move refreshes or Phase 2 additions.
        let mut non_pairable: HashSet<(PathBuf, String)> = HashSet::new();
        let mut record_non_pairable = |path: &Path| {
            if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
                let folded = caseless(name);
                non_pairable.insert((dir.to_path_buf(), folded.clone()));
                if let Ok(canon) = dir.canonicalize() {
                    non_pairable.insert((canon, folded));
                }
            }
        };
        for m in &plan.moves {
            record_non_pairable(&m.to);
        }
        for c in &plan.choices {
            for m in &c.options {
                record_non_pairable(&m.to);
            }
        }
        for a in &plan.additions {
            // Every JPEG offered as a standalone addition in `plan.additions`
            // (duplicate copies, orphaned splits, or siblings of move choices)
            // must stay protected from automatic pairing in both phases.
            record_non_pairable(&a.file);
        }
        // Mutable expected digests seeded from T1's sealed snapshot, refreshed
        // immediately after Phase 1 SidecarUpdates so Phase 2 split_from checks
        // still see a coherent digest for the same master.
        let mut expected_digests: HashMap<PhotoId, FamilyDigest> = plan
            .scanned
            .iter()
            .map(|(id, (_, digest))| (*id, *digest))
            .collect();
        let computer = self.opener.computer.id.clone();
        let (moved, protected, removed, folders_removed, sidecars_updated, skipped) =
            self.db.write_immediate(|w| {
                // Where each destination goes, by this transaction's locations.
                let placing = crate::catalog::ingest::Matcher::read(w, &computer)?;
                // Photos an unfinished file operation of any computer involves stay
                // untouched so recovery still finds their rows as journalled.
                let busy_photos = crate::catalog::file_ops::unresolved_photos(w)?;
                let reserved = crate::catalog::file_ops::reserved_for_import(w, &computer)?;
                let mut moved = Vec::new();
                let mut moved_to_refresh: Vec<(PhotoId, RootId, String, PathBuf)> = Vec::new();
                let mut protected = Vec::new();
                let mut removed = Vec::new();
                let mut sidecars_updated = 0usize;
                let mut skipped: Vec<NotChecked> = Vec::new();
                let mut skip = |path: &Path, reason: &str| {
                    skipped.push(NotChecked {
                        path: path.to_path_buf(),
                        reason: reason.into(),
                    })
                };
                // The photo open in Develop, as its master: it follows only a
                // verified match.
                let open_master: Option<PhotoId> = match open {
                    Some(id) => w.read_optional(
                        sql!("SELECT COALESCE(master_id, id) FROM photos WHERE id=?"),
                        &[&id],
                    )?,
                    None => None,
                };
                // New roots made by this transaction, by directory.
                let mut new_roots: HashMap<PathBuf, RootId> = HashMap::new();
                for m in ready {
                    if let Some(reason) =
                        unchanged(w, plan, &expected_digests, &computer, m.photo, &m.from)?
                    {
                        skip(&m.from, reason);
                        continue;
                    }
                    if open_master == Some(m.photo) && !m.verified {
                        skip(&m.to, "open in Develop, and not verified");
                        continue;
                    }
                    let family: Vec<PhotoId> = w.read(
                        sql!("SELECT id FROM photos WHERE id=? OR master_id=?"),
                        &[&m.photo, &m.photo],
                    )?;
                    if family.iter().any(|p| busy_photos.contains(p)) {
                        skip(&m.from, "an unfinished file operation involves it");
                        continue;
                    }
                    let (folder, dest_root, dest_logical) = match &m.target {
                        Target::Folder(root, logical) => {
                            if !placed_as(&placing, m) {
                                skip(&m.to, "its folder was located elsewhere since the scan");
                                continue;
                            }
                            if known_in_photos_or_sidecars(w, *root, logical, &m.to, &family)? {
                                skip(&m.to, "a photo of the catalog is there now");
                                continue;
                            }
                            (folder_id(w, *root, logical)?, *root, logical.clone())
                        }
                        Target::NewRoot(directory) => {
                            let root = match new_roots.get(directory) {
                                Some(root) => *root,
                                None => {
                                    if !placed_as(&placing, m) {
                                        skip(
                                            &m.to,
                                            "its folder was added to the catalog since the scan",
                                        );
                                        continue;
                                    }
                                    // As Add Folder adds a root: where it was added.
                                    let root: RootId = w.insert_returning_id(
                                    sql!("INSERT INTO roots(original_path) VALUES(?) RETURNING id"),
                                    &[&directory.to_string_lossy()],
                                )?;
                                    *new_roots.entry(directory.clone()).or_insert(root)
                                }
                            };
                            (folder_id(w, root, "")?, root, String::new())
                        }
                    };
                    let filename = m.to.file_name().unwrap_or_default().to_string_lossy();
                    crate::catalog::stacks::leave_folder(w, m.photo, folder)?;
                    w.execute(
                        sql!("UPDATE photos SET folder=?, filename=? WHERE id=? OR master_id=?"),
                        &[&folder, &filename, &m.photo, &m.photo],
                    )?;
                    // Defer sidecar refresh until every accepted move in this
                    // transaction has updated `photos`, so a moved RAW cannot
                    // claim a sibling JPEG whose own verified move is later in
                    // the batch.
                    moved_to_refresh.push((m.photo, dest_root, dest_logical, m.to.clone()));
                    if m.verified {
                        // The version the checksum was read from is the one found.
                        let was: Option<String> = w.read_optional(
                            sql!("SELECT identity FROM photo_checksums WHERE photo=?"),
                            &[&m.photo],
                        )?;
                        let was: Option<Identity> =
                            was.and_then(|text| serde_json::from_str(&text).ok());
                        for member in &family {
                            let refreshed = match &was {
                                Some(was) => refresh_identity(w, *member, was, &m.identity)?,
                                None => Refresh::Protected,
                            };
                            if refreshed == Refresh::Protected {
                                protected.push(*member);
                            }
                        }
                        w.execute(
                            sql!("UPDATE photo_checksums SET identity=? WHERE photo=?"),
                            &[&serde_json::to_string(&m.identity)?, &m.photo],
                        )?;
                        // Faces found in the version checked are this file's too.
                        if let Some(was) = &was {
                            crate::catalog::people::follow_file(w, m.photo, was, &m.identity)?;
                        }
                    } else {
                        // Its edit opens only if the file passes the check every
                        // photo's does; its checksum and sequence are read again.
                        w.execute(
                            sql!("DELETE FROM photo_checksums WHERE photo=?"),
                            &[&m.photo],
                        )?;
                        w.execute(
                            sql!("DELETE FROM photo_sequences WHERE photo=?"),
                            &[&m.photo],
                        )?;
                    }
                    // Its editable preview, if the file found isn't what it was
                    // built from.
                    crate::catalog::editable_previews::note_found(w, m.photo, &m.identity)?;
                    moved.push(m.photo);
                }
                for (photo, dest_root, dest_logical, dest_path) in moved_to_refresh {
                    refresh_moved_sidecars(
                        w,
                        photo,
                        dest_root,
                        &dest_logical,
                        &dest_path,
                        plan.treat_jpeg_separate,
                        &reserved,
                        &non_pairable,
                    )?;
                }
                for u in sidecar_updates {
                    if let Some(reason) = unchanged(
                        w,
                        plan,
                        &expected_digests,
                        &computer,
                        u.photo,
                        &u.master_path,
                    )? {
                        skip(&u.master_path, reason);
                        continue;
                    }
                    let family: Vec<PhotoId> = w.read(
                        sql!("SELECT id FROM photos WHERE id=? OR master_id=?"),
                        &[&u.photo, &u.photo],
                    )?;
                    if family.iter().any(|p| busy_photos.contains(p)) {
                        skip(&u.master_path, "an unfinished file operation involves it");
                        continue;
                    }
                    let Some(dir) = u.master_path.parent() else {
                        skip(&u.master_path, "its folder is no longer available");
                        continue;
                    };
                    let Some(master_name) = u.master_path.file_name().and_then(|n| n.to_str())
                    else {
                        skip(&u.master_path, "changed since the scan");
                        continue;
                    };
                    if !std::fs::symlink_metadata(&u.master_path)
                        .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
                    {
                        skip(&u.master_path, "changed since the scan");
                        continue;
                    }
                    let Listing::Listed {
                        files: disk_photo_set,
                        all_files,
                        ..
                    } = list(dir)
                    else {
                        skip(&u.master_path, "its folder could not be read");
                        continue;
                    };
                    let Some((master_root, master_logical)) = folder_root_and_logical(w, u.photo)?
                    else {
                        skip(&u.master_path, "changed in the catalog since the scan");
                        continue;
                    };
                    let mut changed_any = false;
                    for ext in &u.removed {
                        if resolve_disk_sidecar(dir, &all_files, master_name, ext).is_some() {
                            skip(&u.master_path, "its sidecars changed since the scan");
                            continue;
                        }
                        if paired_sidecars::detach_ext_caseless(w, u.photo, ext)? > 0 {
                            changed_any = true;
                        }
                    }
                    if !u.added.is_empty()
                        && !plan.treat_jpeg_separate
                        && crate::storage::is_raw(&u.master_path)
                    {
                        let existing_masters: Vec<String> = w.read(
                            sql!(
                                "SELECT filename FROM photos WHERE master_id IS NULL AND folder IN
                                 (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
                                  WHERE f.root=? AND p.path=?)"
                            ),
                            &[&master_root, &master_logical],
                        )?;
                        let disk_photos: Vec<String> = disk_photo_set
                            .iter()
                            .filter_map(|n| n.to_str().map(str::to_string))
                            .collect();
                        let (normalized_existing, _) = paired_sidecars::normalize_existing_for_dir(
                            dir,
                            &disk_photos,
                            &existing_masters,
                        );
                        for ext in &u.added {
                            if !paired_sidecars::is_jpeg_ext(ext) {
                                continue;
                            }
                            let Some((disk_name, disk_ext)) =
                                resolve_disk_sidecar(dir, &all_files, master_name, ext)
                            else {
                                skip(&u.master_path, "its sidecars changed since the scan");
                                continue;
                            };
                            let Some(disk_name_str) = disk_name.to_str() else {
                                continue;
                            };
                            let sidecar_path = dir.join(&disk_name);
                            let folded_name = caseless(&disk_name);
                            let is_non_pairable = non_pairable
                                .contains(&(dir.to_path_buf(), folded_name.clone()))
                                || dir
                                    .canonicalize()
                                    .ok()
                                    .is_some_and(|c| non_pairable.contains(&(c, folded_name)));
                            if is_non_pairable {
                                skip(&sidecar_path, "its sidecars changed since the scan");
                                continue;
                            }
                            let is_reserved =
                                reserved.contains(&caseless(sidecar_path.as_os_str()))
                                    || sidecar_path.canonicalize().ok().is_some_and(|c| {
                                        reserved.contains(&caseless(c.as_os_str()))
                                    });
                            if is_reserved {
                                skip(&sidecar_path, "being imported");
                                continue;
                            }
                            if known_in_photos_or_sidecars(
                                w,
                                master_root,
                                &master_logical,
                                &sidecar_path,
                                &[u.photo],
                            )? {
                                skip(&sidecar_path, "a photo of the catalog is there now");
                                continue;
                            }
                            let pairing = paired_sidecars::pair_directory(
                                &normalized_existing,
                                &disk_photos,
                                &[disk_name_str.to_string()],
                                false,
                            );
                            let unambiguous =
                                pairing.existing_raw_jpegs.iter().any(|(raw, jpeg)| {
                                    paired_sidecars::same_name_caseless(raw, master_name)
                                        && paired_sidecars::same_name_caseless(jpeg, disk_name_str)
                                });
                            if !unambiguous {
                                skip(&sidecar_path, "its sidecars changed since the scan");
                                continue;
                            }
                            if paired_sidecars::attach_ext(w, u.photo, master_name, &disk_ext)? {
                                changed_any = true;
                            }
                        }
                    }
                    if changed_any {
                        sidecars_updated += 1;
                        if let Some(fresh) = digest::family(w, u.photo)? {
                            expected_digests.insert(u.photo, fresh);
                        }
                    }
                }
                for (id, path) in &removals {
                    if let Some(reason) =
                        unchanged(w, plan, &expected_digests, &computer, *id, path)?
                    {
                        skip(path, reason);
                        continue;
                    }
                    let copies: Vec<PhotoId> =
                        w.read(sql!("SELECT id FROM photos WHERE master_id=?"), &[id])?;
                    // The photo open in Develop, a copy made since included, stays.
                    if open.is_some_and(|open| open == *id || copies.contains(&open)) {
                        skip(path, "open in Develop");
                        continue;
                    }
                    if busy_photos.contains(id) || copies.iter().any(|c| busy_photos.contains(c)) {
                        skip(path, "an unfinished file operation involves it");
                        continue;
                    }
                    for photo in copies.iter().chain([id]) {
                        delete_photo(w, *photo)?;
                        removed.push(*photo);
                    }
                }
                // A synchronization adding nothing leaves Previous Import empty;
                // Find on Disk adds nothing by design, and leaves it as it is.
                if files.is_empty() && !finding {
                    crate::catalog::ingest::new_batch(w, crate::catalog::ingest::ImportKind::Sync)?;
                }
                let mut folders_removed = Vec::new();
                for id in &gone_folders {
                    if remove_if_empty(w, *id)? {
                        folders_removed.push(*id);
                    }
                }
                Ok((
                    moved,
                    protected,
                    removed,
                    folders_removed,
                    sidecars_updated,
                    skipped,
                ))
            })?;
        applied.moved = moved;
        applied.protected = protected;
        applied.removed = removed;
        applied.folders_removed = folders_removed;
        applied.sidecars_updated = sidecars_updated;
        applied.skipped.extend(skipped);
        // Then the new files, as Add Folder adds them, pinned to the scan's
        // `treat_jpeg_separate` preference.
        if !files.is_empty() {
            let phase1_settled: HashSet<PhotoId> = applied
                .moved
                .iter()
                .chain(&applied.removed)
                .copied()
                .collect();
            let sync_defaults = defaults
                .clone()
                .with_treat_jpeg_separate(plan.treat_jpeg_separate);
            match self.add_files(
                &files,
                &sync_defaults,
                &splits,
                &expected_digests,
                &non_pairable,
                &phase1_settled,
            ) {
                Ok((added, report, not_placed)) => {
                    applied.added = added;
                    applied.report = report;
                    applied.skipped.extend(not_placed);
                }
                Err(e) => applied.add_error = Some(e),
            }
        }
        Ok(applied)
    }
    /// Adds `files`, whose directories must be in catalog folders, with
    /// what Add Folder gives each. Returns how many were added, what reading
    /// their sidecars found, and the directories that could not be placed.
    #[allow(clippy::too_many_arguments)]
    fn add_files(
        &mut self,
        files: &[PathBuf],
        defaults: &NewPhotoDefaults,
        splits: &HashMap<PathBuf, (PhotoId, String)>,
        expected_digests: &HashMap<PhotoId, FamilyDigest>,
        non_pairable: &HashSet<(PathBuf, String)>,
        phase1_settled: &HashSet<PhotoId>,
    ) -> Result<(usize, SidecarReport, Vec<NotChecked>)> {
        let mut placed = self.place(files, Path::new(""), &[])?;
        let mut not_placed: Vec<NotChecked> = placed
            .conflicts
            .iter()
            .map(|c| NotChecked {
                path: c.directory.clone(),
                reason: c.message(),
            })
            .collect();
        not_placed.extend(placed.ambiguous.iter().flat_map(|a| {
            a.directories.iter().map(|d| NotChecked {
                path: d.clone(),
                reason: "more than one catalog folder could be it".into(),
            })
        }));
        // A directory no catalog folder contains is not synchronization's
        // to add as a new root.
        placed.places.retain(|directory, place| {
            let keep = matches!(place, Place::Folder(..));
            if !keep {
                not_placed.push(NotChecked {
                    path: directory.clone(),
                    reason: "not in a catalog folder".into(),
                });
            }
            keep
        });
        let crate::catalog::ingest::Inserted {
            added,
            report,
            importing,
            skipped,
            ..
        } = self.insert_for_sync(
            files.to_vec(),
            &placed.places,
            defaults,
            splits,
            expected_digests,
            non_pairable,
            phase1_settled,
        )?;
        not_placed.extend(importing.into_iter().map(|path| NotChecked {
            path,
            reason: "being imported".into(),
        }));
        not_placed.extend(
            skipped
                .into_iter()
                .map(|(path, reason)| NotChecked { path, reason }),
        );
        Ok((added.len(), report, not_placed))
    }
}

/// Whether `m`'s destination is still placed as scanned by `matcher`: in
/// the same catalog folder, or for a new root still in none, with no root
/// or folder location at or below it.
fn placed_as(matcher: &Matcher, m: &Move) -> bool {
    let Some(directory) = m.to.parent() else {
        return false;
    };
    match (&m.target, matcher.place(directory, directory, &[])) {
        (Target::Folder(root, logical), Matched::Place(Place::Folder(r, l))) => {
            r == *root && l == *logical
        }
        (Target::NewRoot(at), Matched::Place(Place::New(_))) => {
            at == directory && !matcher.holds_below(directory)
        }
        _ => false,
    }
}

/// The plan's moves the user accepted, each photo and each file once.
fn chosen_moves<'a>(plan: &'a SyncPlan, accepted: &Accepted) -> Result<Vec<&'a Move>> {
    let offered: HashMap<(PhotoId, &PathBuf), &Move> = plan
        .moves
        .iter()
        .chain(plan.choices.iter().flat_map(|c| c.options.iter()))
        .map(|m| ((m.photo, &m.to), m))
        .collect();
    let mut photos = HashSet::new();
    let mut files = HashSet::new();
    accepted
        .moves
        .iter()
        .map(|(photo, to)| {
            let m = offered
                .get(&(*photo, to))
                .copied()
                .ok_or_else(|| anyhow::anyhow!("Not a move of this synchronization"))?;
            ensure!(
                photos.insert(*photo) && files.insert(to),
                "A photo or file was chosen twice"
            );
            Ok(m)
        })
        .collect()
}

/// Why photo `id` can't be acted on as scanned, if it can't: it must still
/// be the master scanned, its family exactly as sealed (or refreshed after a
/// Phase 1 sidecar update), and its file where it was scanned (`path`), through
/// this computer's locations now.
fn unchanged(
    w: &impl Reads,
    plan: &SyncPlan,
    expected_digests: &HashMap<PhotoId, FamilyDigest>,
    computer: &str,
    id: PhotoId,
    path: &Path,
) -> Result<Option<&'static str>> {
    let Some((master, _)) = plan.scanned.get(&id) else {
        return Ok(Some("changed in the catalog during the scan"));
    };
    let Some(expected) = expected_digests.get(&id) else {
        return Ok(Some("changed in the catalog during the scan"));
    };
    if current_master(w, id)?.as_ref() != Some(master) {
        return Ok(Some("changed in the catalog since the scan"));
    }
    if digest::family(w, id)?.as_ref() != Some(expected) {
        return Ok(Some("changed in the catalog since the scan"));
    }
    let here = folder_path(w, computer, master.folder)?.map(|f| f.join(&master.filename));
    if here.as_deref() != Some(path) {
        return Ok(Some("its folder was located elsewhere since the scan"));
    }
    Ok(None)
}

/// Returns `(root, logical_path)` of master photo `id`'s current folder.
fn folder_root_and_logical(w: &impl Reads, id: PhotoId) -> Result<Option<(RootId, String)>> {
    crate::catalog::value::row! {
        struct FolderPlace {
            root: RootId,
            logical: String,
        }
    }
    let row: Option<FolderPlace> = w.read_optional(
        sql!(
            "SELECT f.root, p.path FROM photos ph
             JOIN folders f ON f.id = ph.folder
             JOIN folder_paths p ON p.folder = f.id
             WHERE ph.id = ?"
        ),
        &[&id],
    )?;
    Ok(row.map(|r| (r.root, r.logical)))
}

/// Refreshes `photo_sidecars` for a master moved/relinked to `new_path` in
/// `(root, logical)`:
/// - preserves existing `photo_sidecars` untouched if the destination directory
///   cannot be listed (`Listing::Failed`)
/// - retains present non-JPEG recorded companions (`THM`, `WAV`, `MP3`) for
///   both RAW and non-RAW masters (subject to folder non-aliasing and not being
///   reserved)
/// - retains/attaches an unambiguous sibling JPEG only for RAW masters when
///   `!treat_jpeg_separate`
#[allow(clippy::too_many_arguments)]
fn refresh_moved_sidecars(
    w: &mut Write<'_>,
    master: PhotoId,
    root: RootId,
    logical: &str,
    new_path: &Path,
    treat_jpeg_separate: bool,
    reserved: &HashSet<String>,
    non_pairable: &HashSet<(PathBuf, String)>,
) -> Result<()> {
    let is_raw = crate::storage::is_raw(new_path);
    let Some(dir) = new_path.parent() else {
        w.execute(sql!("DELETE FROM photo_sidecars WHERE photo=?"), &[&master])?;
        return Ok(());
    };
    let Some(new_name) = new_path.file_name().and_then(|n| n.to_str()) else {
        w.execute(sql!("DELETE FROM photo_sidecars WHERE photo=?"), &[&master])?;
        return Ok(());
    };
    let (disk_photo_set, all_files) = match list(dir) {
        Listing::Listed {
            files, all_files, ..
        } => (files, all_files),
        // A transient listing failure (e.g. directory lost read permission
        // while keeping execute/search) does not prove companions vanished:
        // preserve recorded sidecars rather than deleting them.
        Listing::Failed(_) => return Ok(()),
        Listing::Absent => {
            w.execute(sql!("DELETE FROM photo_sidecars WHERE photo=?"), &[&master])?;
            return Ok(());
        }
    };
    let existing_masters: Vec<String> = w.read(
        sql!(
            "SELECT filename FROM photos WHERE master_id IS NULL AND folder IN
             (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
              WHERE f.root=? AND p.path=?)"
        ),
        &[&root, &logical],
    )?;
    let disk_photos: Vec<String> = disk_photo_set
        .iter()
        .filter_map(|n| n.to_str().map(str::to_string))
        .collect();
    let (normalized_existing, _) =
        paired_sidecars::normalize_existing_for_dir(dir, &disk_photos, &existing_masters);
    let old_exts = paired_sidecars::read_exts(w, master)?;
    let mut new_exts: Vec<String> = Vec::new();
    let mut has_jpeg = false;

    let is_non_pairable = |disk_name: &OsStr| -> bool {
        let folded = caseless(disk_name);
        non_pairable.contains(&(dir.to_path_buf(), folded.clone()))
            || dir
                .canonicalize()
                .ok()
                .is_some_and(|c| non_pairable.contains(&(c, folded)))
    };

    let is_unambiguous_jpeg = |jpeg_name: &str| -> bool {
        let Some((stem, _)) = paired_sidecars::stem_and_ext(new_name) else {
            return false;
        };
        let stem_key = caseless(OsStr::new(stem));
        let mut raws: HashSet<&str> = HashSet::new();
        let mut jpegs: HashSet<&str> = HashSet::new();
        for name in normalized_existing.iter().chain(disk_photos.iter()) {
            let Some((s, e)) = paired_sidecars::stem_and_ext(name) else {
                continue;
            };
            if caseless(OsStr::new(s)) != stem_key {
                continue;
            }
            if crate::storage::is_raw(Path::new(name)) {
                raws.insert(name.as_str());
            } else if paired_sidecars::is_jpeg_ext(e) {
                jpegs.insert(name.as_str());
            }
        }
        let expected_raws = usize::from(is_raw);
        raws.len() == expected_raws && jpegs.len() == 1 && jpegs.contains(jpeg_name)
    };

    for ext in &old_exts {
        if paired_sidecars::is_jpeg_ext(ext) && treat_jpeg_separate {
            continue;
        }
        let Some((disk_name, disk_ext)) = resolve_disk_sidecar(dir, &all_files, new_name, ext)
        else {
            continue;
        };
        if !paired_sidecars::is_valid_ext(new_name, &disk_ext) {
            continue;
        }
        if paired_sidecars::is_jpeg_ext(&disk_ext) && is_non_pairable(&disk_name) {
            continue;
        }
        let sidecar_path = dir.join(&disk_name);
        let is_reserved = reserved.contains(&caseless(sidecar_path.as_os_str()))
            || sidecar_path
                .canonicalize()
                .ok()
                .is_some_and(|c| reserved.contains(&caseless(c.as_os_str())));
        if is_reserved {
            continue;
        }
        if known_in_photos_or_sidecars(w, root, logical, &sidecar_path, &[master])? {
            continue;
        }
        if paired_sidecars::is_jpeg_ext(&disk_ext) {
            if disk_name.to_str().is_some_and(is_unambiguous_jpeg) {
                has_jpeg = true;
                new_exts.push(disk_ext);
            }
        } else {
            new_exts.push(disk_ext);
        }
    }
    // When `!treat_jpeg_separate`, also attach an unambiguous sibling JPEG
    // sitting beside a moved RAW even if the master had none before.
    if is_raw && !treat_jpeg_separate && !has_jpeg {
        let pairing = paired_sidecars::pair_directory(
            &normalized_existing
                .iter()
                .filter(|n| !paired_sidecars::same_name_caseless(n, new_name))
                .cloned()
                .collect::<Vec<_>>(),
            &disk_photos,
            &[new_name.to_string()],
            false,
        );
        if let Some(jpeg_name) = pairing.incoming_raw_jpegs.get(new_name)
            && !is_non_pairable(OsStr::new(jpeg_name))
            && let Some((_, jpeg_ext)) = paired_sidecars::stem_and_ext(jpeg_name)
        {
            let sidecar_path = dir.join(jpeg_name);
            let is_reserved = reserved.contains(&caseless(sidecar_path.as_os_str()))
                || sidecar_path
                    .canonicalize()
                    .ok()
                    .is_some_and(|c| reserved.contains(&caseless(c.as_os_str())));
            if !is_reserved
                && !known_in_photos_or_sidecars(w, root, logical, &sidecar_path, &[master])?
            {
                new_exts.push(jpeg_ext.to_string());
            }
        }
    }
    paired_sidecars::replace_exts(w, master, new_name, &new_exts)
}

/// Removes catalog folder `id` when it has no photos, no folders below it
/// and no location on any computer. Returns whether it did.
fn remove_if_empty(w: &mut crate::catalog::db::Write<'_>, id: FolderId) -> Result<bool> {
    let photo: Option<PhotoId> =
        w.read_optional(sql!("SELECT id FROM photos WHERE folder=?"), &[&id])?;
    if photo.is_some() {
        return Ok(false);
    }
    let Some(logical): Option<String> =
        w.read_optional(sql!("SELECT path FROM folder_paths WHERE folder=?"), &[&id])?
    else {
        return Ok(false);
    };
    let root: crate::catalog::RootId =
        w.read_one(sql!("SELECT root FROM folders WHERE id=?"), &[&id])?;
    let siblings: Vec<String> = w.read(
        sql!(
            "SELECT p.path FROM folders f JOIN folder_paths p ON p.folder=f.id
             WHERE f.root=? AND f.id<>?"
        ),
        &[&root, &id],
    )?;
    // The root folder, or one with folders below it, stays.
    if logical.is_empty() || siblings.iter().any(|s| super::below(s, &logical)) {
        return Ok(false);
    }
    let located: Option<i64> = w.read_optional(
        sql!("SELECT 1 FROM folder_locations WHERE root=? AND relative_path=?"),
        &[&root, &logical],
    )?;
    if located.is_some() {
        return Ok(false);
    }
    w.execute(sql!("DELETE FROM folder_mappings WHERE folder=?"), &[&id])?;
    w.execute(sql!("DELETE FROM folder_paths WHERE folder=?"), &[&id])?;
    w.execute(sql!("DELETE FROM folders WHERE id=?"), &[&id])?;
    Ok(true)
}
