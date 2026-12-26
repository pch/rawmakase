//! Synchronize Folder (issue #432): finds photos added, deleted, moved or
//! renamed outside RAWmakase, and brings the catalog in line while moved
//! photos keep their rows, and with them their ratings, edits and copies.
//!
//! [`Catalog::sync_inputs`] (and [`SyncReader::sync_inputs`] on a read-only
//! connection) reads the folders, masters, checksums and matcher a scan needs
//! in one snapshot; [`scan`](fn@scan) lists the folders on disk, matches
//! unknown files with the checksums on record, and seals only the acted-on
//! families' digests in a read-only snapshot; and [`Catalog::apply_folder_sync`]
//! applies what the user accepted, checking each action again first. Nothing on
//! disk is ever changed.
//!
//! Find on Disk (issue #693) builds the same kind of plan for one offline
//! photo whose file the user picked ([`find_on_disk`]), and the other
//! offline photos of its folder found beside that file.
mod apply;
pub(super) mod digest;
mod find;
mod scan;

use super::db::{Db, Reads, sql};
use super::ingest::{Conflict, Matcher};
use super::locations::{folder_path, logical_from_legacy, resolve_anchored};
use super::value::row;
use super::{Catalog, CatalogLocation, FolderId, PhotoId, RootId};
use crate::storage::{FileChecksum, Identity};
use anyhow::Result;
use rawmakase_cancel::Cancel;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

pub use apply::{Accepted, Applied};
pub use digest::FamilyDigest;
pub use find::{FindInputs, find_on_disk};
pub use scan::scan;

/// What a synchronization covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncScope {
    /// A catalog folder and every catalog folder below it, wherever each is
    /// on this computer.
    Folder(FolderId),
    /// A root folder and every catalog folder in it, as a root may have
    /// no catalog folder of its own.
    Root(RootId),
    /// Every catalog folder.
    All,
}

/// Where a catalog folder is on this computer.
#[derive(Clone, Debug)]
pub(in crate::catalog) struct Located {
    pub root: RootId,
    pub logical: String,
    /// `None` when it can't be on this computer.
    pub path: Option<PathBuf>,
    /// The location it resolves below: its own or an ancestor's, else where
    /// its root was added.
    pub anchor: Option<PathBuf>,
}

/// A master photo as the scan saw it in the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Master {
    pub id: PhotoId,
    pub folder: FolderId,
    pub filename: String,
}

/// Reads what Synchronize Folder or Find on Disk starts from on a read-only
/// connection of its own, so a background thread can prepare scan inputs
/// without blocking the thread holding the catalog or taking a write lock.
#[derive(Clone, Debug)]
pub struct SyncReader {
    location: CatalogLocation,
    computer: String,
}

impl SyncReader {
    /// What synchronizing `scope` needs, read in one read-only snapshot,
    /// using the default RAW+JPEG pairing mode (`treat_jpeg_separate = false`).
    pub fn sync_inputs(&self, scope: SyncScope, cancel: Cancel<'_>) -> Result<SyncInputs> {
        self.sync_inputs_with(scope, false, cancel)
    }
    /// What synchronizing `scope` needs, read in one read-only snapshot.
    /// `cancel` is checked between queries so a stopped scan releases its
    /// read lock promptly.
    pub fn sync_inputs_with(
        &self,
        scope: SyncScope,
        treat_jpeg_separate: bool,
        cancel: Cancel<'_>,
    ) -> Result<SyncInputs> {
        let stopped = || rawmakase_cancel::Cancelled::new("Synchronization stopped").into();
        if cancel.is_cancelled() {
            return Err(stopped());
        }
        let db = Db::open_read_only(&self.location)?;
        sync_inputs_in(
            &db,
            &self.location,
            &self.computer,
            scope,
            treat_jpeg_separate,
            cancel,
            stopped,
        )
    }
    /// What finding `photo` at `file` needs, read on a read-only connection,
    /// using the default RAW+JPEG pairing mode (`treat_jpeg_separate = false`).
    pub fn find_inputs(
        &self,
        photo: PhotoId,
        file: &Path,
        cancel: Cancel<'_>,
    ) -> Result<FindInputs> {
        self.find_inputs_with(photo, file, false, cancel)
    }
    /// What finding `photo` at `file` needs, read on a read-only connection.
    /// `cancel` is checked between queries and before canonicalizing `file`.
    pub fn find_inputs_with(
        &self,
        photo: PhotoId,
        file: &Path,
        treat_jpeg_separate: bool,
        cancel: Cancel<'_>,
    ) -> Result<FindInputs> {
        let stopped = || rawmakase_cancel::Cancelled::new("Find on Disk stopped").into();
        if cancel.is_cancelled() {
            return Err(stopped());
        }
        let db = Db::open_read_only(&self.location)?;
        find::find_inputs_in(
            &db,
            &self.location,
            &self.computer,
            photo,
            file,
            treat_jpeg_separate,
            cancel,
            stopped,
        )
    }
}

/// What a scan works from, read in one snapshot (`T0`). Its photos, UUIDs and
/// checksums are the catalog's as they were then; [`scan`](fn@scan) and
/// [`find_on_disk`] verify those scan-relevant facts still match before
/// sealing each acted-on family's digest and review summary at scan end (`T1`),
/// and [`Catalog::apply_folder_sync`] verifies the sealed digest again before
/// acting (`T3`).
pub struct SyncInputs {
    pub(super) scope: Vec<FolderId>,
    /// Locations walked for new directories besides the scope's folders:
    /// for every folder, each root's and each folder located apart, as a
    /// root may have no catalog folder of its own.
    pub(super) walk: Vec<PathBuf>,
    /// Every catalog folder, by id.
    pub(super) folders: HashMap<FolderId, Located>,
    /// Every master, by id.
    pub(super) masters: HashMap<PhotoId, Master>,
    /// Each master's `photo_uuids.uuid` when present, so sealing notices if an
    /// older release deleted the photo and reused its row id during the scan.
    pub(super) uuids: HashMap<PhotoId, String>,
    /// `T0` family digests for masters without a `photo_uuids` row (for
    /// example, added by an older release after the catalog opened): empty in
    /// catalogs opened by this release, and checked during sealing so two
    /// missing UUIDs never mask an ID-reused replacement.
    pub(super) unidentified_digests: HashMap<PhotoId, FamilyDigest>,
    /// The checksums on record, by master.
    pub(super) checksums: HashMap<PhotoId, FileChecksum>,
    /// Masters without a full checksum that had a parseable saved-edit
    /// identity when the snapshot was read, for checking during sealing.
    pub(super) edit_identities: HashMap<PhotoId, (u64, String)>,
    /// Masters by (size, quick hash).
    pub(super) by_quick: HashMap<(u64, String), Vec<PhotoId>>,
    /// Masters without a full checksum but with a saved edit, by the size
    /// and first bytes their edit was saved for.
    pub(super) by_edit: HashMap<(u64, String), Vec<PhotoId>>,
    pub(super) matcher: Matcher,
    /// Recorded `photo_sidecars` extensions, by master, in deterministic order.
    pub(super) sidecars: HashMap<PhotoId, Vec<String>>,
    /// Whether "Treat JPEG files next to raw files as separate photos" is active.
    pub(super) treat_jpeg_separate: bool,
    pub(super) location: CatalogLocation,
    pub(super) computer: String,
}

impl SyncInputs {
    /// Where master `id`'s file is on this computer.
    pub(super) fn path_of(&self, id: PhotoId) -> Option<PathBuf> {
        let master = self.masters.get(&id)?;
        let folder = self.folders.get(&master.folder)?;
        Some(folder.path.as_ref()?.join(&master.filename))
    }
}

/// How a photo's file was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileState {
    Present,
    /// Its directory was listed and lacks it, or its directory is gone from
    /// a location that was listed and is online.
    Missing,
    /// It can't be checked here: its location or volume is offline.
    Unavailable,
    /// Listing or reading failed.
    Error(String),
}

/// A photo whose file is now elsewhere.
#[derive(Clone, Debug, PartialEq)]
pub struct Move {
    pub photo: PhotoId,
    pub from: PathBuf,
    pub to: PathBuf,
    /// The file found, as read.
    pub identity: Identity,
    /// Its full checksum equals the one on record; otherwise only its quick
    /// hash, or the identity its edit was saved for, matched.
    pub verified: bool,
    /// Matched by its name alone: the photo has no checksum on record.
    pub by_name: bool,
    /// The photo's old location was offline, not observed missing: only a
    /// verified match is offered, and the catalog uses this file from now on
    /// even if the old one is still there.
    pub offline: bool,
    /// Where `to` goes in the catalog, as placed when scanned.
    pub(super) target: Target,
}

impl Move {
    /// The directory that becomes a new root folder for this move, if `to`
    /// is in no catalog folder.
    pub fn new_root(&self) -> Option<&Path> {
        match &self.target {
            Target::NewRoot(dir) => Some(dir),
            Target::Folder(..) => None,
        }
    }
}

/// Where a moved photo's file goes in the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    /// An existing catalog folder, by root and logical path.
    Folder(RootId, String),
    /// A new root folder at this directory, which no location covers: made
    /// with the first move into it that applies.
    NewRoot(PathBuf),
}

/// What a plan was made for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PlanKind {
    /// Synchronize Folder.
    #[default]
    Sync,
    /// Find on Disk for `photo`, a master, whose file the user picked: only
    /// moves and choices, and no import batch, so Previous Import stays.
    FindOnDisk { photo: PhotoId, file: PathBuf },
}

/// Files that match more than one photo, or photos matched by more than one
/// file: the user picks.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    /// Each pairing that can be accepted.
    pub options: Vec<Move>,
}

/// A file new to the catalog, and where it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Addition {
    pub file: PathBuf,
    /// The file as scanned; one changed since is not added.
    pub identity: Identity,
    /// The photos it is a byte-for-byte copy of, if any.
    pub copy_of: Vec<PhotoId>,
    /// Set when this file is a paired JPEG sidecar being retroactively split
    /// from a RAW master: `(raw_master, recorded_extension)`.
    pub split_from: Option<(PhotoId, String)>,
}

/// Non-XMP sidecars of a present catalog master that appeared on disk or
/// disappeared from disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidecarUpdate {
    pub photo: PhotoId,
    pub master_path: PathBuf,
    /// Sidecar extensions to attach (preserving on-disk casing).
    pub added: Vec<String>,
    /// Sidecar extensions to detach (matching recorded casing).
    pub removed: Vec<String>,
}

/// Something the scan could not check, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotChecked {
    pub path: PathBuf,
    pub reason: String,
}

/// A photo whose file is missing, with nothing found for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    pub photo: PhotoId,
    pub path: PathBuf,
}

/// What an acted-on photo family held in the sealed snapshot, for the review
/// dialog and removal confirmation to show without reading stale session state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FamilySummary {
    pub rating: i32,
    pub edited: bool,
    pub keywords: bool,
    pub note: bool,
    pub collections: usize,
    pub copies: usize,
}

/// What a scan found, for the user to review.
#[derive(Debug, Default)]
pub struct SyncPlan {
    /// Whether "Treat JPEG files next to raw files as separate photos" was
    /// active when the scan ran; [`Catalog::apply_folder_sync`] uses this same
    /// setting.
    pub treat_jpeg_separate: bool,
    /// Photos found moved or renamed: verified first, then probable ones.
    pub moves: Vec<Move>,
    pub choices: Vec<Choice>,
    /// Files new to the catalog, copies of photos in it included.
    pub additions: Vec<Addition>,
    /// Sidecars to attach to or remove from present catalog masters.
    pub sidecar_updates: Vec<SidecarUpdate>,
    pub missing: Vec<Missing>,
    /// Catalog folders whose directory was observed gone; removed once
    /// left without photos.
    pub gone_folders: Vec<FolderId>,
    pub not_checked: Vec<NotChecked>,
    /// Directories found whose catalog folder is elsewhere on this computer.
    pub conflicts: Vec<Conflict>,
    /// Directories more than one location claims equally.
    pub ambiguous: Vec<PathBuf>,
    /// Each master the plan acts on, as sealed at scan end, and its family's
    /// digest then.
    pub(super) scanned: HashMap<PhotoId, (Master, FamilyDigest)>,
    /// Review badges' facts for each sealed master, read in the same snapshot
    /// as its digest.
    pub(super) families: HashMap<PhotoId, FamilySummary>,
    pub(super) kind: PlanKind,
}

impl SyncPlan {
    pub fn kind(&self) -> &PlanKind {
        &self.kind
    }
    /// What master `id`'s family held when the scan sealed it, if it was sealed.
    pub fn family_summary(&self, id: PhotoId) -> Option<&FamilySummary> {
        self.families.get(&id)
    }
    /// For Find on Disk, the move to the file the user picked.
    pub fn picked(&self) -> Option<&Move> {
        let PlanKind::FindOnDisk { photo, file } = &self.kind else {
            return None;
        };
        self.moves
            .iter()
            .find(|m| m.photo == *photo && m.to == *file)
    }
}

impl Catalog {
    /// A read-only handle that prepares Synchronize Folder or Find on Disk
    /// inputs on a thread of its own.
    pub fn sync_reader(&self) -> SyncReader {
        SyncReader {
            location: self.location.clone(),
            computer: self.opener.computer.id.clone(),
        }
    }
    /// What synchronizing `scope` needs, read in one snapshot, with default
    /// RAW+JPEG pairing (`treat_jpeg_separate = false`).
    pub fn sync_inputs(&self, scope: SyncScope) -> Result<SyncInputs> {
        self.sync_inputs_with(scope, false)
    }
    /// What synchronizing `scope` needs, read in one snapshot.
    pub fn sync_inputs_with(
        &self,
        scope: SyncScope,
        treat_jpeg_separate: bool,
    ) -> Result<SyncInputs> {
        sync_inputs_in(
            &self.db,
            &self.location,
            &self.opener.computer.id,
            scope,
            treat_jpeg_separate,
            Cancel::NEVER,
            || rawmakase_cancel::Cancelled::new("Synchronization stopped").into(),
        )
    }
    /// Every catalog folder and where it is on this computer, read in `db`.
    pub(super) fn locate_folders(&self, db: &impl Reads) -> Result<HashMap<FolderId, Located>> {
        locate_folders(db, &self.opener.computer.id)
    }
}

/// What synchronizing `scope` needs, read in one snapshot from `db`.
pub(super) fn sync_inputs_in(
    db: &Db,
    location: &CatalogLocation,
    computer: &str,
    scope: SyncScope,
    treat_jpeg_separate: bool,
    cancel: Cancel<'_>,
    stopped: impl Fn() -> anyhow::Error,
) -> Result<SyncInputs> {
    if cancel.is_cancelled() {
        return Err(stopped());
    }
    row! {
        struct PhotoRow {
            id: PhotoId,
            folder: FolderId,
            filename: String,
            identity: Option<String>,
            uuid: Option<String>,
        }
    }
    row! {
        struct RootRow {
            id: RootId,
            original: String,
            location: Option<String>,
        }
    }
    row! {
        struct SidecarRow {
            photo: PhotoId,
            extension: String,
        }
    }
    let (folders, photos, checksums, roots, matcher_rows, sidecar_rows, unidentified_digests) = db
        .snapshot(|s| {
            if cancel.is_cancelled() {
                return Err(stopped());
            }
            let folders = locate_folders(s, computer)?;
            if cancel.is_cancelled() {
                return Err(stopped());
            }
            let photos: Vec<PhotoRow> = s.read(
                sql!(
                    "SELECT p.id, p.folder, p.filename, p.identity, u.uuid
                     FROM photos p
                     LEFT JOIN photo_uuids u ON u.photo = p.id
                     WHERE p.master_id IS NULL"
                ),
                &[],
            )?;
            if cancel.is_cancelled() {
                return Err(stopped());
            }
            let checksums = super::checksums::stored(s)?;
            if cancel.is_cancelled() {
                return Err(stopped());
            }
            let roots: Vec<RootRow> = s.read(
                sql!(
                    "SELECT r.id, r.original_path, l.path FROM roots r LEFT JOIN folder_locations l
                     ON l.root = r.id AND l.relative_path = '' AND l.computer = ?"
                ),
                &[&computer],
            )?;
            if cancel.is_cancelled() {
                return Err(stopped());
            }
            // Read only the raw SQLite rows inside the snapshot; canonicalize
            // locations after the snapshot closes so a stalled mount cannot
            // hold the SQLite read lock.
            let matcher_rows = Matcher::read_rows(s, computer)?;
            if cancel.is_cancelled() {
                return Err(stopped());
            }
            let sidecar_rows: Vec<SidecarRow> = s.read(
                sql!(
                    "SELECT photo, extension FROM photo_sidecars
                     ORDER BY photo, LOWER(extension), extension"
                ),
                &[],
            )?;
            // Fallback T0 digest only for photos that lack a UUID (for example,
            // added by an older release after this catalog opened).
            let mut unidentified_digests = HashMap::new();
            for p in &photos {
                if p.uuid.is_none() {
                    if cancel.is_cancelled() {
                        return Err(stopped());
                    }
                    if let Some(digest) = digest::family(s, p.id)? {
                        unidentified_digests.insert(p.id, digest);
                    }
                }
            }
            Ok((
                folders,
                photos,
                checksums,
                roots,
                matcher_rows,
                sidecar_rows,
                unidentified_digests,
            ))
        })?;
    if cancel.is_cancelled() {
        return Err(stopped());
    }
    let matcher = Matcher::resolve(matcher_rows, cancel, &stopped)?;
    if cancel.is_cancelled() {
        return Err(stopped());
    }
    // Where each root is here: its location, else where it was added.
    let roots: Vec<(RootId, PathBuf)> = roots
        .into_iter()
        .map(|r| (r.id, PathBuf::from(r.location.unwrap_or(r.original))))
        .filter(|(_, path)| !path.as_os_str().is_empty())
        .collect();
    let walk = match scope {
        SyncScope::All | SyncScope::Root(_) => {
            let in_scope = |root: RootId| match scope {
                SyncScope::Root(r) => r == root,
                _ => true,
            };
            // Each root where it is here, and each folder located apart.
            let mut anchors: Vec<PathBuf> = folders
                .values()
                .filter(|f| in_scope(f.root))
                .filter_map(|f| f.anchor.clone())
                .collect();
            anchors.extend(
                roots
                    .iter()
                    .filter(|(root, _)| in_scope(*root))
                    .map(|(_, path)| path.clone()),
            );
            anchors.sort();
            anchors.dedup();
            anchors
        }
        SyncScope::Folder(_) => Vec::new(),
    };
    let scope = match scope {
        SyncScope::All => folders.keys().copied().collect(),
        SyncScope::Root(root) => folders
            .iter()
            .filter(|(_, f)| f.root == root)
            .map(|(id, _)| *id)
            .collect(),
        SyncScope::Folder(id) => {
            let top = folders
                .get(&id)
                .ok_or_else(|| anyhow::anyhow!("Unknown folder"))?;
            folders
                .iter()
                .filter(|(_, f)| f.root == top.root && below(&f.logical, &top.logical))
                .map(|(id, _)| *id)
                .collect()
        }
    };
    let mut by_quick: HashMap<(u64, String), Vec<PhotoId>> = HashMap::new();
    for (id, checksum) in &checksums {
        by_quick
            .entry((checksum.size, checksum.quick.clone()))
            .or_default()
            .push(*id);
    }
    let mut by_edit: HashMap<(u64, String), Vec<PhotoId>> = HashMap::new();
    let mut edit_identities: HashMap<PhotoId, (u64, String)> = HashMap::new();
    let mut uuids: HashMap<PhotoId, String> = HashMap::new();
    let mut masters = HashMap::new();
    for p in photos {
        let full = checksums.get(&p.id).is_some_and(|c| c.full.is_some());
        if !full
            && let Some(identity) = p
                .identity
                .and_then(|text| serde_json::from_str::<Identity>(&text).ok())
        {
            let key = (identity.size, identity.prefix_hash);
            by_edit.entry(key.clone()).or_default().push(p.id);
            edit_identities.insert(p.id, key);
        }
        if let Some(uuid) = p.uuid {
            uuids.insert(p.id, uuid);
        }
        masters.insert(
            p.id,
            Master {
                id: p.id,
                folder: p.folder,
                filename: p.filename,
            },
        );
    }
    let mut sidecars: HashMap<PhotoId, Vec<String>> = HashMap::new();
    for row in sidecar_rows {
        sidecars.entry(row.photo).or_default().push(row.extension);
    }
    Ok(SyncInputs {
        scope,
        walk,
        folders,
        masters,
        uuids,
        unidentified_digests,
        checksums,
        edit_identities,
        by_quick,
        by_edit,
        matcher,
        sidecars,
        treat_jpeg_separate,
        location: location.clone(),
        computer: computer.to_string(),
    })
}

/// Acted-on families sealed in one snapshot at scan end (`T1`).
#[derive(Default)]
pub(super) struct Sealed {
    pub scanned: HashMap<PhotoId, (Master, FamilyDigest)>,
    pub families: HashMap<PhotoId, FamilySummary>,
}

/// Seals each acted-on family's digest and review summary in one read-only
/// snapshot (`T1`), after checking that each photo's master row, `photo_uuids`
/// identity, resolved folder path, checksum and saved-edit identity still match
/// the snapshot `inputs` was read from (`T0`). Full family-digest protection
/// spans `T1` through [`Catalog::apply_folder_sync`], and [`FamilySummary`]
/// captures the exact `T1` family state for the review dialog. Photos whose
/// scan-relevant catalog state changed during `T0..T1` are left unsealed so
/// [`Catalog::apply_folder_sync`] skips them.
pub(super) fn seal_acted(
    inputs: &SyncInputs,
    acted: impl IntoIterator<Item = PhotoId>,
    cancel: Cancel<'_>,
    stopped: impl Fn() -> anyhow::Error,
) -> Result<Sealed> {
    if cancel.is_cancelled() {
        return Err(stopped());
    }
    let ids: BTreeSet<PhotoId> = acted.into_iter().collect();
    if ids.is_empty() {
        return Ok(Sealed::default());
    }
    row! {
        struct MasterRow {
            folder: FolderId,
            filename: String,
            master: Option<PhotoId>,
            identity: Option<String>,
            rating: i32,
            edited_at: Option<String>,
            uuid: Option<String>,
        }
    }
    let db = Db::open_read_only(&inputs.location)?;
    let mut folder_paths: HashMap<FolderId, Option<PathBuf>> = HashMap::new();
    let sealed = db.snapshot(|s| {
        let mut scanned = HashMap::with_capacity(ids.len());
        let mut families = HashMap::with_capacity(ids.len());
        for id in ids {
            if cancel.is_cancelled() {
                return Err(stopped());
            }
            let Some(master) = inputs.masters.get(&id) else {
                continue;
            };
            let Some(row): Option<MasterRow> = s.read_optional(
                sql!(
                    "SELECT p.folder, p.filename, p.master_id, p.identity, p.rating,
                            p.edited_at, u.uuid
                     FROM photos p
                     LEFT JOIN photo_uuids u ON u.photo = p.id
                     WHERE p.id=?"
                ),
                &[&id],
            )?
            else {
                continue;
            };
            if row.master.is_some()
                || row.folder != master.folder
                || row.filename != master.filename
                || row.uuid.as_deref() != inputs.uuids.get(&id).map(String::as_str)
            {
                continue;
            }
            let current_folder_path = match folder_paths.get(&master.folder) {
                Some(path) => path.as_ref(),
                None => {
                    let path = folder_path(s, &inputs.computer, master.folder)?;
                    folder_paths.entry(master.folder).or_insert(path).as_ref()
                }
            };
            let expected_folder_path = inputs
                .folders
                .get(&master.folder)
                .and_then(|f| f.path.as_ref());
            if current_folder_path != expected_folder_path {
                continue;
            }
            if super::checksums::stored_of(s, id)?.as_ref() != inputs.checksums.get(&id) {
                continue;
            }
            let had_full = inputs.checksums.get(&id).is_some_and(|c| c.full.is_some());
            if !had_full {
                let current_edit = row
                    .identity
                    .and_then(|text| serde_json::from_str::<Identity>(&text).ok())
                    .map(|i| (i.size, i.prefix_hash));
                if current_edit.as_ref() != inputs.edit_identities.get(&id) {
                    continue;
                }
            }
            let current_sidecars = super::paired_sidecars::read_exts(s, id)?;
            let expected_sidecars = inputs.sidecars.get(&id).map(Vec::as_slice).unwrap_or(&[]);
            if current_sidecars.as_slice() != expected_sidecars {
                continue;
            }
            if let Some(digest) = digest::family(s, id)? {
                // Without a UUID at T0, do not treat two missing UUIDs as
                // identity proof: require the full T0 fallback digest to match.
                if !inputs.uuids.contains_key(&id)
                    && inputs.unidentified_digests.get(&id) != Some(&digest)
                {
                    continue;
                }
                let edited = row.edited_at.is_some()
                    || s.read_optional::<i64>(
                        sql!(
                            "SELECT 1 FROM lightroom_history
                             WHERE photo=? AND created IS NOT NULL"
                        ),
                        &[&id],
                    )?
                    .is_some();
                let keywords = s
                    .read_optional::<i64>(
                        sql!(
                            "SELECT 1 FROM photo_keywords pk
                             JOIN keywords k ON k.id=pk.keyword
                             WHERE pk.photo=? AND k.name<>''"
                        ),
                        &[&id],
                    )?
                    .is_some();
                let note = s
                    .read_optional::<i64>(
                        sql!("SELECT 1 FROM photo_notes WHERE photo=? AND text<>''"),
                        &[&id],
                    )?
                    .is_some();
                let collections: i64 = s.read_one(
                    sql!("SELECT count(*) FROM collection_photos WHERE photo=?"),
                    &[&id],
                )?;
                let copies: i64 = s.read_one(
                    sql!("SELECT count(*) FROM photos WHERE master_id=?"),
                    &[&id],
                )?;
                scanned.insert(id, (master.clone(), digest));
                families.insert(
                    id,
                    FamilySummary {
                        rating: row.rating,
                        edited,
                        keywords,
                        note,
                        collections: usize::try_from(collections).unwrap_or(0),
                        copies: usize::try_from(copies).unwrap_or(0),
                    },
                );
            }
        }
        Ok(Sealed { scanned, families })
    })?;
    if cancel.is_cancelled() {
        return Err(stopped());
    }
    Ok(sealed)
}

/// This computer's location rows, by root: each a logical path (`''` for the
/// root) and where it is.
pub(in crate::catalog) type LocationRows = HashMap<RootId, Vec<(String, PathBuf)>>;

/// Every catalog folder and where it is on `computer`, read in `db`.
pub(in crate::catalog) fn locate_folders(
    db: &impl Reads,
    computer: &str,
) -> Result<HashMap<FolderId, Located>> {
    locate_folders_as(db, computer, |_| {})
}

/// Every catalog folder and where it would be on `computer` were its location
/// rows, read in `db`, changed by `edit`: where a change not yet written takes
/// them. A folder resolves from these rows alone.
pub(in crate::catalog) fn locate_folders_as(
    db: &impl Reads,
    computer: &str,
    edit: impl FnOnce(&mut LocationRows),
) -> Result<HashMap<FolderId, Located>> {
    row! {
        struct FolderRow {
            id: FolderId,
            root: RootId,
            original: String,
            relative: String,
            logical: Option<String>,
        }
    }
    row! {
        struct LocationRow {
            root: RootId,
            relative: String,
            path: String,
        }
    }
    let folders: Vec<FolderRow> = db.read(
        sql!(
            "SELECT f.id, f.root, r.original_path, f.relative_path, p.path
                 FROM folders f JOIN roots r ON r.id = f.root
                 LEFT JOIN folder_paths p ON p.folder = f.id"
        ),
        &[],
    )?;
    let located: Vec<LocationRow> = db.read(
        sql!("SELECT root, relative_path, path FROM folder_locations WHERE computer=?"),
        &[&computer],
    )?;
    let mut rows: LocationRows = HashMap::new();
    for l in located {
        rows.entry(l.root)
            .or_default()
            .push((l.relative, PathBuf::from(l.path)));
    }
    edit(&mut rows);
    Ok(folders
        .into_iter()
        .map(|f| {
            let logical = f
                .logical
                .unwrap_or_else(|| logical_from_legacy(&f.original, &f.relative));
            let own = rows.get(&f.root).map_or(&[][..], |r| &r[..]);
            let (anchor, path) = resolve_anchored(&f.original, own, &logical, cfg!(windows))
                .filter(|(_, path)| !path.as_os_str().is_empty())
                .unzip();
            (
                f.id,
                Located {
                    root: f.root,
                    logical,
                    path,
                    anchor,
                },
            )
        })
        .collect())
}

/// Master `id` as the catalog has it now, if it still is a master.
pub(super) fn current_master(db: &impl Reads, id: PhotoId) -> Result<Option<Master>> {
    row! {
        struct Row {
            folder: FolderId,
            filename: String,
            master: Option<PhotoId>,
        }
    }
    let row: Option<Row> = db.read_optional(
        sql!("SELECT folder, filename, master_id FROM photos WHERE id=?"),
        &[&id],
    )?;
    Ok(row.filter(|r| r.master.is_none()).map(|r| Master {
        id,
        folder: r.folder,
        filename: r.filename,
    }))
}

/// Lists `directory` to the end, so a listing that fails part way is no
/// evidence of anything.
pub(super) fn list_all(directory: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(directory)? {
        entry?;
    }
    Ok(())
}

/// A file name as a case-insensitive volume compares it: NFC, lower case.
pub(in crate::catalog) fn folded(name: &std::ffi::OsStr) -> String {
    use unicode_normalization::UnicodeNormalization;
    name.to_string_lossy()
        .nfc()
        .collect::<String>()
        .to_lowercase()
}

/// How many names deep logical path `path` is.
pub(super) fn depth(path: &str) -> usize {
    super::locations::names(path).count()
}

/// Whether logical path `path` is `top` or below it.
fn below(path: &str, top: &str) -> bool {
    top.is_empty()
        || path == top
        || path
            .strip_prefix(top)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Whether `path`'s file is there, by the evidence rules every photo is
/// judged by: present when it is a file; missing only when its directory,
/// or the location it resolves below (`anchor`), was listed and `online`
/// says that location's volume is there; unavailable when that location
/// can't be reached; an error otherwise.
pub(super) fn state_of(
    path: Option<&Path>,
    anchor: Option<&Path>,
    online: &dyn Fn(&Path) -> bool,
) -> FileState {
    let (Some(path), Some(anchor)) = (path, anchor) else {
        return FileState::Unavailable;
    };
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() || m.file_type().is_symlink() => return FileState::Present,
        Ok(_) => return FileState::Error(format!("{} is not a file", path.display())),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return FileState::Error(format!("{}: {e}", path.display()));
        }
        Err(_) => {}
    }
    let listed = |dir: &Path| list_all(dir);
    let parent = path.parent().unwrap_or(anchor);
    let evidence = match listed(parent) {
        Ok(()) => listed(anchor),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && parent != anchor => listed(anchor),
        Err(e) => Err(e),
    };
    match evidence {
        Ok(()) if online(anchor) => FileState::Missing,
        Ok(()) => FileState::Unavailable,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileState::Unavailable,
        Err(e) => FileState::Error(format!("{}: {e}", parent.display())),
    }
}

#[cfg(test)]
#[path = "folder_sync_tests.rs"]
mod tests;
