//! Merging a folder moved where a folder of its name already is (Move
//! Folder… or a drag in the Folders panel): instead of the move being
//! refused, what the folder holds goes into the folder already there, when
//! the user chooses to merge them.
//!
//! A merge is made of the steps file operations already have, each planned,
//! journalled and recovered as it is on its own: a folder inside the merged
//! one whose name is free there moves whole ([`super::tree`]); one whose
//! name a folder there has is merged in turn, by the same rules; a photo
//! whose names (its file's and its companions') are free there moves with
//! its companions and virtual copies, as Move to Folder moves it. Nothing is
//! ever replaced. A photo whose name is taken there is one of two clashes:
//!
//! - A duplicate: every one of its files has a file of the same name there
//!   with the same bytes, proven by the SHA-256 of both files' contents,
//!   read whole while the plan is made and again under the operation lock
//!   before anything runs. Left where it is, or, when chosen, put in the
//!   Trash, its copy there staying. One that has work in the catalog the
//!   Trash would lose (virtual copies, an edit, a rotation, a rating, a
//!   flag, a label, keywords, metadata typed in, collections or a stack),
//!   or whose copy there isn't a photo of the catalog, is never put in the
//!   Trash: it stays, and the question says so. Nor is one whose copy there
//!   is no longer the file compared (another file object, or another size,
//!   time or first bytes) when its turn comes.
//! - A collision: the name is taken by different bytes, by a folder, or by
//!   a photo of the catalog that is missing. Left where it is, or, when
//!   chosen, moved under the first free name `name-2`, `name-3`…, its
//!   companions renamed alike.
//!
//! A folder moved beside the catalog's roots may be merged with a folder of
//! its name there that the catalog has no root for. That folder becomes a
//! root of the catalog when the merge runs, before anything moves, and the
//! merge is then planned again as one into that root and runs only when it
//! is the one confirmed; when it isn't, the root is taken out again. What
//! was in that folder stays as it is, outside the catalog, as files the
//! catalog doesn't know in any of its folders do.
//!
//! A folder there that is the merged folder itself by another path (a
//! firmlink, a bind mount), and a file there that is the photo's own file
//! so, are never merged or compared: they would be duplicates of
//! themselves.
//!
//! What can't be moved (files the catalog doesn't know, a virtual copy of a
//! photo elsewhere, a subfolder the catalog doesn't know, anything a
//! photo's or a folder's own move refuses) stays where it is. A merged
//! folder left holding nothing but the files the system writes on its own
//! goes to the Trash once its contents moved, as a folder moved to another
//! drive does; one with anything left in it, a folder that stayed
//! included, stays, with what is left.
//!
//! The plan is made once with the user's choices left open: what the
//! question counts doesn't depend on them, and [`Plan::choose`] picks the
//! steps they stand for. Execution plans it again under the operation lock,
//! comparing every file again, and runs nothing when that plan differs from
//! the one confirmed.
use super::super::db::{Reads, sql};
use super::super::folder_sync::Located;
use super::super::folder_sync::digest;
use super::super::locations::{join, logical_anchored, names};
use super::super::sidecar::caseless;
use super::super::value::row;
use super::super::{Catalog, FolderId, PhotoId, RootId};
use super::companions::Listing;
use super::conflicts::Destination;
use super::disk::Disk;
use super::journal::Kind;
use super::plan::{Family, Files, Item, PhotoRow, Target};
use super::tree::{Stay, TreeMove};
use super::{BatchId, FileOp, FileOpError, Plan};
use crate::fsops::{EntryKind, FileId};
use crate::storage::Identity;
use rawmakase_cancel::Cancel;
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// What the user chose for what clashes inside merged folders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MergeChoice {
    pub duplicates: Duplicates,
    pub collisions: Collisions,
}

/// What becomes of a photo whose files are already there, byte for byte.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Duplicates {
    /// It stays where it is.
    #[default]
    Leave,
    /// It goes to the Trash; the copy there stays.
    Trash,
}

/// What becomes of a photo whose name is taken there by other bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Collisions {
    /// It stays where it is.
    #[default]
    Leave,
    /// It moves under the first free name, `name-2`, `name-3`…
    KeepBoth,
}

/// What a folder is merged with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeWith {
    /// The folder at a logical path of a root of the catalog (`""` for the
    /// root folder itself).
    Folder(RootId, String),
    /// A folder on disk beside the catalog's roots, by its canonical path,
    /// that the catalog has no root for: it becomes a root folder of the
    /// catalog as the folder is merged with it, and what is in it already
    /// stays as it is, outside the catalog.
    NewRoot(PathBuf),
}

/// What merging one folder would do, whatever is chosen, for its question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeCounts {
    /// The folder merged, by name.
    pub folder: String,
    /// Its root and logical path, and what it is merged with.
    pub root: RootId,
    pub from: String,
    pub with: MergeWith,
    /// Catalog photos that move into it (virtual copies included), not
    /// counting the clashes.
    pub photos: usize,
    /// Photos whose files are already there with the same bytes.
    pub duplicates: usize,
    /// Of those, the ones that stay even when duplicates go to the Trash:
    /// they have work in the catalog, or their copy there isn't a photo of
    /// the catalog.
    pub duplicates_kept: usize,
    /// Photos whose name is taken there by something else.
    pub collisions: usize,
    /// Of those, the ones no free name can be found for.
    pub collisions_unnamed: usize,
    /// What stays where it is whatever is chosen, each by its path in the
    /// folder, with why.
    pub left: Vec<(String, String)>,
}

/// How far a plan is in comparing files, read by the app while it waits.
#[derive(Debug, Default)]
pub struct Hashing {
    done: AtomicU64,
    total: AtomicU64,
}

impl Hashing {
    /// The bytes compared so far, of how many: `None` while nothing is to be
    /// compared.
    pub fn progress(&self) -> Option<(u64, u64)> {
        let total = self.total.load(Ordering::Relaxed);
        (total > 0).then(|| (self.done.load(Ordering::Relaxed).min(total), total))
    }
}

/// What a plan that may compare files is told: when to stop, and where to
/// say how far it is.
#[derive(Clone, Copy)]
pub(super) struct Watch<'a> {
    pub cancel: Cancel<'a>,
    pub hashing: Option<&'a Hashing>,
}

impl Watch<'_> {
    pub(super) const NONE: Watch<'static> = Watch {
        cancel: Cancel::NEVER,
        hashing: None,
    };
}

/// A folder to merge: of `root` at logical path `from`, with the folder of
/// its name `with`.
#[derive(Clone, Debug)]
pub(super) struct Clash {
    pub root: RootId,
    pub from: String,
    pub with: MergeWith,
}

/// A photo whose name is taken where it would go.
#[derive(Clone, Debug)]
pub(super) struct Clashing {
    /// Its file's path in the merged folder.
    pub name: String,
    /// What is done with it when the user chooses to (the Trash for a
    /// duplicate, a move under a free name for a collision), or why it
    /// stays even then.
    pub item: Result<Item, String>,
    /// Of a duplicate, each file there it was compared with, as it was
    /// then: it goes to the Trash only while they all still are.
    pub there: Vec<There>,
}

/// A file there that a duplicate's file was compared with, as it was when
/// compared: its file object, its size, time and first bytes, and the
/// SHA-256 of its contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct There {
    pub path: PathBuf,
    pub id: FileId,
    pub identity: Identity,
    /// Its drive is proven by names: file numbers there aren't kept (FAT,
    /// exFAT and SMB give new ones when a file is written or the drive
    /// mounted again), so they tell nothing of which file it is.
    pub by_names: bool,
    pub sha: Option<[u8; 32]>,
}

impl There {
    /// Whether the file is still at its path as it was when compared, by
    /// its file object (where its drive keeps numbers), size, time and
    /// first bytes.
    pub(super) fn unchanged(&self, disk: &dyn Disk) -> bool {
        disk.entry(&self.path)
            .is_ok_and(|e| e.kind == EntryKind::File && (self.by_names || e.id == self.id))
            && disk.identity(&self.path).is_ok_and(|i| i == self.identity)
    }

    /// [`There::unchanged`], and its contents read again whole still the
    /// bytes compared: asked right before its duplicate goes to the Trash,
    /// which may be long after they were compared (copies made meanwhile),
    /// and a file rewritten with its size, time and first bytes kept looks
    /// unchanged otherwise.
    pub(super) fn still_the_same(&self, disk: &dyn Disk) -> bool {
        self.unchanged(disk)
            && self.sha.is_some()
            && sha(&self.path, Watch::NONE).ok().flatten() == self.sha
    }

    /// What tells it apart in [`Plan::merge_key`]: not its file number
    /// where its drive doesn't keep them.
    fn key(&self) -> String {
        let id = (!self.by_names).then_some(self.id);
        format!("{:?} {id:?} {:?} {:?}", self.path, self.identity, self.sha)
    }
}

/// One folder's merge, planned.
#[derive(Clone, Debug)]
pub(super) struct MergeMove {
    pub root: RootId,
    pub from: String,
    pub with: MergeWith,
    /// The folders in it that move whole, each into the folder it is merged
    /// with.
    pub trees: Vec<TreeMove>,
    /// The folders it merges by logical path, itself last and each after
    /// the folders merged inside it: each goes to the Trash once emptied.
    pub merged: Vec<String>,
    /// The photos whose names are free there: they move.
    pub moves: Vec<Item>,
    pub duplicates: Vec<Clashing>,
    pub collisions: Vec<Clashing>,
    pub counts: MergeCounts,
    /// What it may copy to another volume, whatever is chosen.
    pub across: Option<super::Across>,
}

impl MergeMove {
    /// The items `choice` moves, and those it puts in the Trash, each with
    /// the files there it was compared with.
    pub(super) fn chosen(&self, choice: MergeChoice) -> (Vec<&Item>, Vec<(&Item, &[There])>) {
        let mut moves: Vec<&Item> = self.moves.iter().collect();
        if choice.collisions == Collisions::KeepBoth {
            moves.extend(self.collisions.iter().filter_map(|c| c.item.as_ref().ok()));
        }
        let trash = match choice.duplicates {
            Duplicates::Trash => self
                .duplicates
                .iter()
                .filter_map(|c| Some((c.item.as_ref().ok()?, c.there.as_slice())))
                .collect(),
            Duplicates::Leave => Vec::new(),
        };
        (moves, trash)
    }
}

/// A plan's merges: the folders it may merge, what the user chose, and what
/// was asked for, to plan it again under the lock.
#[derive(Debug, Default)]
pub(super) struct Merges {
    pub moves: Vec<MergeMove>,
    /// `None` until the user chooses to merge: the folders then stay.
    pub choice: Option<MergeChoice>,
    pub request: Option<FileOp>,
    /// The folders that stay whatever is chosen, by name with why.
    pub stays: Vec<(String, String)>,
}

/// Why a merged folder can't take a folder in it, or the other way round.
const INTO_ITSELF: &str = "A folder can't be merged with a folder inside it.";
/// Why a file the catalog doesn't know stays.
const UNKNOWN: &str = "The catalog doesn't know it.";
/// Why a duplicate with work in the catalog stays.
const WORK: &str = "It has work in the catalog (virtual copies, an edit, a rotation, a rating, a flag, a label, keywords, metadata, collections or a stack) that the Trash would lose.";
/// Why a duplicate whose copy there isn't in the catalog stays.
const NOT_IN_CATALOG: &str = "The copy there isn't a photo of the catalog.";
/// Why a duplicate stays on a drive with no Trash (an SMB share, a USB
/// stick on Windows): nothing is ever deleted outright.
const NO_TRASH: &str = "Its drive has no Trash.";
/// Why a folder isn't merged with the folder of its name there that is the
/// same directory by another path (a firmlink, a bind mount): comparing it
/// with itself, every photo would be a duplicate of itself.
const SAME_FOLDER: &str = "The folder there is this folder itself, reached by another path.";
/// Why a photo whose name there is its own file by another path stays.
const SAME_FILE: &str = "The file of its name there is this file itself, reached by another path.";
/// Why a duplicate stays when the file there changed after it was
/// compared, and before it would go to the Trash.
pub(super) const THERE_CHANGED: &str = "The file of its name there changed after it was compared.";

/// The folder of the name of `root`'s folder at logical path `folder` in
/// logical folder `parent` of `to_root`, when there is one on disk there
/// (and it isn't the folder itself): what a move of the folder would merge
/// into.
pub(super) fn clash_at(
    catalog: &Catalog,
    disk: &dyn Disk,
    root: RootId,
    folder: &str,
    to_root: RootId,
    parent: &str,
) -> Result<Option<Clash>, FileOpError> {
    let Some(name) = names(folder).last().filter(|_| !folder.is_empty()) else {
        return Ok(None);
    };
    let computer = &catalog.opener.computer.id;
    let resolve = |root: RootId, logical: &str| -> Result<Option<PathBuf>, FileOpError> {
        match logical_anchored(&catalog.db, computer, root, logical)? {
            Some((anchor, path)) => Ok(super::tree::plain(&anchor, &path).ok()),
            None => Ok(None),
        }
    };
    let (Some(dir), Some(source)) = (resolve(to_root, parent)?, resolve(root, folder)?) else {
        return Ok(None);
    };
    // Only a folder the drive itself takes for this name: on one that
    // compares names exactly, another spelling is another folder.
    let is_dir = disk
        .entry(&dir.join(name))
        .is_ok_and(|e| e.kind == EntryKind::Directory);
    let Ok(listed) = disk.list(&dir) else {
        return Ok(None);
    };
    let key = caseless(OsStr::new(name));
    let there = listed
        .iter()
        .find(|n| n.as_os_str() == OsStr::new(name))
        .or_else(|| listed.iter().find(|n| caseless(n) == key));
    let Some(there) = there.and_then(|n| n.to_str()) else {
        return Ok(None);
    };
    let path = dir.join(there);
    let itself = std::fs::canonicalize(&path).is_ok_and(|p| p == source);
    Ok((is_dir && !itself).then(|| Clash {
        root,
        from: folder.to_string(),
        with: MergeWith::Folder(to_root, join(parent, there)),
    }))
}

/// The folder named as `root`'s folder at logical path `folder` in
/// directory `dir`, when one is there: what moving the folder beside the
/// roots into `dir` would merge into. That is a root folder of the catalog,
/// or a folder on disk the catalog has no root for, which becomes one
/// ([`MergeWith::NewRoot`]). A file, a link, a folder holding the
/// catalog's or RAWmakase's own files, or one with a root of the catalog
/// at, around or in it is nothing to merge into.
pub(super) fn root_clash_at(
    catalog: &Catalog,
    disk: &dyn Disk,
    root: RootId,
    folder: &str,
    dir: &Path,
) -> Result<Option<Clash>, FileOpError> {
    let Some(name) = names(folder).last().filter(|_| !folder.is_empty()) else {
        return Ok(None);
    };
    // A link of its name there is nothing to merge into, even one leading
    // to a root folder.
    if !disk
        .entry(&dir.join(name))
        .is_ok_and(|e| e.kind == EntryKind::Directory)
    {
        return Ok(None);
    }
    let Ok(there) = std::fs::canonicalize(dir.join(name)) else {
        return Ok(None);
    };
    let computer = &catalog.opener.computer.id;
    let roots: Vec<RootId> = catalog
        .db
        .read(sql!("SELECT id FROM roots ORDER BY id"), &[])?;
    for to_root in roots {
        let at = super::super::locations::logical_location(&catalog.db, computer, to_root, "")?;
        if at.and_then(|p| std::fs::canonicalize(p).ok()).as_ref() == Some(&there)
            && to_root != root
        {
            return Ok(Some(Clash {
                root,
                from: folder.to_string(),
                with: MergeWith::Folder(to_root, String::new()),
            }));
        }
    }
    // The name as the drive spells it there, as `clash_at` finds it.
    let Ok(listed) = disk.list(dir) else {
        return Ok(None);
    };
    let key = caseless(OsStr::new(name));
    let spelled = listed
        .iter()
        .find(|n| n.as_os_str() == OsStr::new(name))
        .or_else(|| listed.iter().find(|n| caseless(n) == key));
    let Some(spelled) = spelled else {
        return Ok(None);
    };
    let Ok(path) = std::fs::canonicalize(dir).map(|d| d.join(spelled)) else {
        return Ok(None);
    };
    // A directory itself, not a link to one.
    let plain = disk
        .entry(&path)
        .is_ok_and(|e| e.kind == EntryKind::Directory)
        && std::fs::canonicalize(&path).is_ok_and(|p| p == path);
    if !plain
        || super::plan::protected(&catalog.opener, &path)
        || super::tree::holds_own(catalog, &path)
        || super::tree::root_around(&catalog.db, computer, &path, true)?.is_some()
    {
        return Ok(None);
    }
    Ok(Some(Clash {
        root,
        from: folder.to_string(),
        with: MergeWith::NewRoot(path),
    }))
}

/// Adds each folder `merges` merge with that the catalog has no root for
/// ([`MergeWith::NewRoot`]) as a root of the catalog, with its root
/// folder, in one transaction: nothing in it is read or added, so what is
/// there stays outside the catalog. A root added so is no step of a file
/// operation: older releases read it as any root Add Folder added. `None`,
/// adding none, when the catalog has a root at, around or in one of them
/// now, or one of them is no longer a directory itself or now holds the
/// catalog or RAWmakase's own files.
///
/// Nor is it journalled: a process that ends after it is added and before
/// anything is merged into it leaves it in the catalog, an empty root
/// folder, which nothing tells from one the user added. Recovery leaves
/// it, and the user can remove it.
pub(super) fn adopt(
    catalog: &mut Catalog,
    merges: &[MergeMove],
) -> Result<Option<Vec<(RootId, PathBuf)>>, FileOpError> {
    let mut dirs: Vec<&PathBuf> = merges
        .iter()
        .filter_map(|m| match &m.with {
            MergeWith::NewRoot(dir) => Some(dir),
            MergeWith::Folder(..) => None,
        })
        .collect();
    dirs.sort();
    dirs.dedup();
    if dirs.is_empty() {
        return Ok(Some(Vec::new()));
    }
    // Each is still a directory itself, not a link, and holds nothing of
    // RAWmakase's own, as when it was planned.
    for dir in &dirs {
        let plain = std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir())
            && std::fs::canonicalize(dir).is_ok_and(|p| &p == *dir);
        if !plain
            || super::plan::protected(&catalog.opener, dir)
            || super::tree::holds_own(catalog, dir)
        {
            return Ok(None);
        }
    }
    let computer = catalog.opener.computer.id.clone();
    // A root there now ends the transaction with an error, so the roots
    // added before it are rolled back with it.
    let added = catalog.db.write_immediate(|w| {
        let mut added = Vec::new();
        for dir in dirs {
            if super::tree::root_around(w, &computer, dir, true)?.is_some() {
                return Err(RootThere.into());
            }
            let root: RootId = w.insert_returning_id(
                sql!("INSERT INTO roots(original_path) VALUES(?) RETURNING id"),
                &[&super::journal::text(dir)?],
            )?;
            super::super::ingest::folder_id(w, root, "")?;
            added.push((root, dir.clone()));
        }
        Ok(added)
    });
    match added {
        Ok(added) => Ok(Some(added)),
        Err(e) if e.is::<RootThere>() => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Why [`adopt`] adds no root: the catalog has one at, around or in a
/// folder it would add.
#[derive(Debug)]
struct RootThere;

impl std::fmt::Display for RootThere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The catalog has a root folder there now.")
    }
}

impl std::error::Error for RootThere {}

/// Takes the roots [`adopt`] added out of the catalog again when nothing
/// was merged into them: each while nothing but its root folder, with no
/// photo, is in it. While a step of run `batch` is unfinished, every one
/// stays: recovery may yet move what it holds into one.
pub(super) fn unadopt(
    catalog: &mut Catalog,
    added: &[(RootId, PathBuf)],
    batch: &BatchId,
) -> anyhow::Result<()> {
    if added.is_empty() {
        return Ok(());
    }
    catalog.db.write(|w| {
        if super::journal::unresolved_anywhere(w)?
            .iter()
            .any(|item| item.batch == batch.0)
        {
            return Ok(());
        }
        for (root, _) in added {
            let folders: Vec<FolderId> =
                w.read(sql!("SELECT id FROM folders WHERE root=?"), &[root])?;
            let photos: i64 = w.read_one(
                sql!(
                    "SELECT count(*) FROM photos p JOIN folders f ON p.folder=f.id
                     WHERE f.root=?"
                ),
                &[root],
            )?;
            // The root goes with its last folder.
            if folders.len() == 1 && photos == 0 {
                super::super::ingest::remove_folders(w, &folders)?;
            }
        }
        Ok(())
    })
}

/// Says of each of `merges` into a root [`adopt`] added that it is merged
/// with the folder that became that root, as the plan confirmed said.
pub(super) fn adopted(merges: &mut [MergeMove], added: &[(RootId, PathBuf)]) {
    for m in merges {
        let new = added.iter().find(
            |(root, _)| matches!(&m.with, MergeWith::Folder(r, to) if r == root && to.is_empty()),
        );
        if let Some((_, dir)) = new {
            m.with = MergeWith::NewRoot(dir.clone());
            m.counts.with = m.with.clone();
        }
    }
}

/// What planning merges reads once.
struct Cx<'a> {
    catalog: &'a Catalog,
    disk: &'a dyn Disk,
    /// The Trash duplicates go to, asked which drives have none, when
    /// given.
    trash: Option<&'a dyn super::Trash>,
    files: Files<'a>,
    located: &'a HashMap<FolderId, Located>,
    photos: &'a [PhotoRow],
    by_id: HashMap<PhotoId, &'a PhotoRow>,
}

/// A photo whose name is taken there, before its files are compared.
struct Candidate {
    name: String,
    /// Its family as read, for the Trash.
    family: Family,
    /// Its move, under its own names.
    item: Item,
    /// Each of its files and the file of that name there, when every one
    /// has one of the same size: what is compared.
    pairs: Pairs,
    bytes: u64,
    /// Whether its files are the same bytes as those there.
    same: bool,
}

/// One folder of a merge: the folder merged into, and what goes into it.
struct Level {
    target: Target,
    free: Vec<Item>,
    clashes: Vec<Candidate>,
}

/// One merge, while it is planned.
struct Pending {
    merge: MergeMove,
    levels: Vec<Level>,
}

/// Plans merging each of `clashes` into the folder of its name, on this
/// computer, for run `batch`, partial copies named from
/// `index` on. A merge that can't be planned at all (the folder offline,
/// its destination unable to take files) stays, with why; anything else
/// that stops the plan (a catalog that can't be read, Stop) is an error.
pub(super) fn plan(
    catalog: &Catalog,
    (disk, trash): (&dyn Disk, Option<&dyn super::Trash>),
    clashes: Vec<Clash>,
    batch: &BatchId,
    index: &mut usize,
    watch: Watch<'_>,
) -> Result<(Vec<MergeMove>, Vec<Stay>), FileOpError> {
    if clashes.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let (photos, located) = catalog.db.snapshot(|s| {
        let photos: Vec<PhotoRow> = s.read(
            sql!(
                "SELECT id, folder, filename, master_id, recipe IS NOT NULL FROM photos ORDER BY id"
            ),
            &[],
        )?;
        Ok((photos, catalog.locate_folders(s)?))
    })?;
    let mut cx = Cx {
        catalog,
        disk,
        trash,
        files: Files::new(catalog, &located, disk),
        located: &located,
        photos: &photos,
        by_id: photos.iter().map(|p| (p.id(), p)).collect(),
    };
    let mut pending = Vec::new();
    let mut stays = Vec::new();
    for clash in clashes {
        let mut merge = MergeMove {
            root: clash.root,
            from: clash.from.clone(),
            with: clash.with.clone(),
            trees: Vec::new(),
            merged: Vec::new(),
            moves: Vec::new(),
            duplicates: Vec::new(),
            collisions: Vec::new(),
            counts: MergeCounts {
                folder: names(&clash.from).last().unwrap_or_default().to_string(),
                root: clash.root,
                from: clash.from.clone(),
                with: clash.with.clone(),
                photos: 0,
                duplicates: 0,
                duplicates_kept: 0,
                collisions: 0,
                collisions_unnamed: 0,
                left: Vec::new(),
            },
            across: None,
        };
        let mut levels = Vec::new();
        let to = match &clash.with {
            MergeWith::Folder(_, to) => to.as_str(),
            MergeWith::NewRoot(_) => "",
        };
        match level(&mut cx, &mut merge, &mut levels, &clash.from, to, "") {
            Ok(()) => pending.push(Pending { merge, levels }),
            Err(FileOpError::Destination(why)) => stays.push(Stay {
                folder: clash.from,
                why,
            }),
            Err(e) => return Err(e),
        }
    }
    compare(&mut pending, disk, watch)?;
    let mut merges = Vec::new();
    for p in pending {
        merges.push(finish(&mut cx, p, batch, index)?);
    }
    Ok((merges, stays))
}

/// Plans one folder of a merge: `root`'s folder at logical path `from`
/// into the folder at logical path `to` of what it is merged with, `rel`
/// being its path in the merged folder. Its photos are sorted into those
/// that move and those whose name is taken; its folders move whole, or are
/// merged in turn.
fn level(
    cx: &mut Cx<'_>,
    merge: &mut MergeMove,
    levels: &mut Vec<Level>,
    from: &str,
    to: &str,
    rel: &str,
) -> Result<(), FileOpError> {
    let refuse = |why: &str| FileOpError::Destination(why.to_string());
    let root = merge.root;
    let computer = &cx.catalog.opener.computer.id;
    let (anchor, path) = logical_anchored(&cx.catalog.db, computer, root, from)?
        .ok_or_else(|| refuse("The folder is offline or missing."))?;
    let source = super::tree::plain(&anchor, &path)?;
    if super::plan::protected(&cx.catalog.opener, &source)
        || super::tree::holds_own(cx.catalog, &source)
    {
        return Err(refuse(
            "Folders in the Trash, or holding the catalog or RAWmakase's own folders, can't be merged.",
        ));
    }
    let target = match &merge.with {
        MergeWith::Folder(to_root, _) => cx.files.destination(*to_root, to)?,
        MergeWith::NewRoot(dir) => cx.files.destination_in(dir, to)?,
    };
    if target.dir.starts_with(&source) || source.starts_with(&target.dir) {
        return Err(refuse(INTO_ITSELF));
    }
    let entry = |path: &Path| cx.disk.entry(path).ok().map(|e| e.id);
    if entry(&source).is_some_and(|id| entry(&target.dir) == Some(id)) {
        return Err(refuse(SAME_FOLDER));
    }
    let listed = cx.disk.list(&source).map_err(|e| refuse(&e.to_string()))?;
    let at = |name: &str| join(rel, name);
    // Its files' names a photo of it takes, by `sidecar::caseless`.
    let mut accounted: HashSet<String> = HashSet::new();
    let mut left: Vec<(String, String)> = Vec::new();
    // Its catalog folder's photos, by family; a virtual copy of a photo
    // elsewhere has no file to move.
    let own = cx
        .located
        .iter()
        .find(|(_, f)| f.root == root && f.logical == from)
        .map(|(id, _)| *id);
    let mut free = Vec::new();
    let mut clashes = Vec::new();
    if let Some(folder) = own {
        let here: Vec<&PhotoRow> = cx.photos.iter().filter(|p| p.folder() == folder).collect();
        let chosen: BTreeSet<PhotoId> = here
            .iter()
            .filter(|p| p.master().is_none())
            .map(|p| p.id())
            .collect();
        for copy in here.iter().filter(|p| {
            p.master()
                .is_some_and(|m| cx.by_id.get(&m).is_none_or(|m| m.folder() != folder))
        }) {
            left.push((
                at(copy.filename()),
                "It is a virtual copy of a photo in another folder.".into(),
            ));
        }
        let mut skipped = Vec::new();
        let families = cx.catalog.db.snapshot(|s| {
            super::plan::expand(s, Kind::MovePhotos, &chosen, cx.photos, &mut skipped)
        })?;
        for s in skipped {
            if let Some(p) = cx.by_id.get(&s.photo) {
                accounted.insert(caseless(OsStr::new(p.filename())));
                left.push((at(p.filename()), s.reason.to_string()));
            }
        }
        for f in families {
            let read = Family {
                master: f.master,
                preconditions: f.preconditions.clone(),
                sidecars: f.sidecars.clone(),
            };
            let name = cx
                .by_id
                .get(&f.master)
                .map(|p| p.filename().to_string())
                .unwrap_or_default();
            accounted.insert(caseless(OsStr::new(&name)));
            let item = match cx.files.family(f, &cx.by_id, Some(&target)) {
                Ok(item) => item,
                Err((_, reason)) => {
                    left.push((at(&name), reason.to_string()));
                    continue;
                }
            };
            for m in &item.members {
                let n = m.source.file_name().unwrap_or_default();
                accounted.insert(caseless(n));
            }
            for s in &item.shared {
                let n = s.file_name().unwrap_or_default();
                accounted.insert(caseless(n));
                left.push((
                    at(&n.to_string_lossy()),
                    "Another photo reads it too.".into(),
                ));
            }
            match taken_by(cx.disk, &target, &item) {
                Taken::Free => free.push(item),
                Taken::Itself => left.push((at(&name), SAME_FILE.into())),
                Taken::By(pairs) => {
                    let bytes = item.members.iter().map(|m| m.identity.size).sum();
                    clashes.push(Candidate {
                        name: at(&name),
                        family: read,
                        item,
                        pairs: pairs.unwrap_or_default(),
                        bytes,
                        same: false,
                    });
                }
            }
        }
    }
    // Its folders: moved whole where their names are free there, merged
    // where a folder there has it.
    let mut subfolders: Vec<(OsString, bool)> = Vec::new();
    for name in &listed {
        match cx.disk.entry(&source.join(name)) {
            Ok(e) if e.kind == EntryKind::Directory => subfolders.push((name.clone(), true)),
            Ok(_) => subfolders.push((name.clone(), false)),
            Err(e) => left.push((at(&name.to_string_lossy()), e.to_string())),
        }
    }
    for (name, is_dir) in subfolders {
        let shown = at(&name.to_string_lossy());
        if !is_dir {
            let system = super::tree_trash::exempt(Path::new(&name));
            if !system && !accounted.contains(&caseless(&name)) {
                left.push((shown, UNKNOWN.into()));
            }
            continue;
        }
        let Some(text) = name.to_str() else {
            left.push((shown, "Its name isn't one the catalog can keep.".into()));
            continue;
        };
        let inner = join(from, text);
        let known = cx.located.values().any(|f| {
            f.root == root && (f.logical == inner || f.logical.starts_with(&format!("{inner}/")))
        });
        if !known {
            left.push((shown, UNKNOWN.into()));
            continue;
        }
        let key = target.rules.key(&name);
        let there = target
            .names
            .iter()
            .find(|n| **n == name)
            .or_else(|| target.names.iter().find(|n| target.rules.key(n) == key))
            .cloned();
        let result = match there {
            // Into a folder that isn't a root yet, it is planned as a folder
            // moved beside the roots into it would be. Once that folder is a
            // root, the merge is planned again and it moves into that root.
            None => match &merge.with {
                MergeWith::Folder(to_root, _) => {
                    super::tree::relocate(cx.catalog, cx.disk, root, &inner, *to_root, to)
                }
                MergeWith::NewRoot(_) => {
                    super::tree::relocate_beside(cx.catalog, cx.disk, root, &inner, &target.dir)
                }
            }
            .map(|tree| merge.trees.push(tree)),
            Some(there) => {
                let is_dir = cx
                    .disk
                    .entry(&target.dir.join(&there))
                    .is_ok_and(|e| e.kind == EntryKind::Directory);
                match (is_dir, there.to_str()) {
                    (true, Some(there)) => {
                        level(cx, merge, levels, &inner, &join(to, there), &shown)
                    }
                    _ => Err(refuse(&format!(
                        "A file named {} is already there.",
                        there.to_string_lossy()
                    ))),
                }
            }
        };
        match result {
            Ok(()) => {}
            Err(FileOpError::Destination(why)) => left.push((shown, why)),
            Err(e) => return Err(e),
        }
    }
    merge.counts.left.extend(left);
    merge.merged.push(from.to_string());
    levels.push(Level {
        target,
        free,
        clashes,
    });
    Ok(())
}

/// Each file of a photo with the file of its name there, to compare.
type Pairs = Vec<(PathBuf, There)>;

/// Whether a photo's names are taken where it goes.
enum Taken {
    /// Every one is free.
    Free,
    /// Some are; when every one is taken by a file of the same size, each
    /// of its files with that file, to compare.
    By(Option<Pairs>),
    /// One of its files is the file of its name there itself, by another
    /// path: nothing to compare, and never one to put in the Trash.
    Itself,
}

/// Whether `item`'s names are taken in `target`, and by what.
fn taken_by(disk: &dyn Disk, target: &Target, item: &Item) -> Taken {
    let dest = Destination {
        dir: &target.dir,
        names: &target.names,
        rules: target.rules,
        catalog: &target.catalog,
    };
    let mut pairs = Some(Vec::new());
    let mut any = false;
    for m in &item.members {
        let name = m
            .destination
            .as_deref()
            .and_then(Path::file_name)
            .unwrap_or_default();
        if dest.taken(disk, name).is_none() {
            pairs = None;
            continue;
        }
        any = true;
        // The file of its very name there first, then one the drive takes
        // for the same.
        let key = target.rules.key(name);
        let there = target
            .names
            .iter()
            .find(|n| n.as_os_str() == name)
            .or_else(|| target.names.iter().find(|n| target.rules.key(n) == key))
            .map(|n| target.dir.join(n));
        let Some(path) = there else {
            pairs = None;
            continue;
        };
        let entry = disk.entry(&path).ok();
        if entry.as_ref().is_some_and(|e| e.id == m.id) {
            return Taken::Itself;
        }
        let file = entry.filter(|e| e.kind == EntryKind::File);
        let identity = disk.identity(&path).ok();
        match (&mut pairs, file, identity) {
            (Some(pairs), Some(e), Some(identity)) if identity.size == m.identity.size => {
                pairs.push((
                    m.source.clone(),
                    There {
                        path,
                        id: e.id,
                        identity,
                        by_names: target.proof == Some(super::proof::Proof::Names),
                        sha: None,
                    },
                ));
            }
            _ => pairs = None,
        }
    }
    match any {
        true => Taken::By(pairs),
        false => Taken::Free,
    }
}

/// Compares the files of every photo whose names are taken by files of the
/// same sizes, by the SHA-256 of their contents, counting the bytes read in
/// `watch`; a file that can't be read, or one there that changed while it
/// was read, is taken for different.
fn compare(pending: &mut [Pending], disk: &dyn Disk, watch: Watch<'_>) -> Result<(), FileOpError> {
    let candidates = || {
        pending
            .iter()
            .flat_map(|p| &p.levels)
            .flat_map(|l| &l.clashes)
            .filter(|c| !c.pairs.is_empty())
    };
    let total: u64 = candidates().map(|c| c.bytes.saturating_mul(2)).sum();
    if let Some(h) = watch.hashing {
        h.done.store(0, Ordering::Relaxed);
        h.total.store(total, Ordering::Relaxed);
    }
    for c in pending
        .iter_mut()
        .flat_map(|p| &mut p.levels)
        .flat_map(|l| &mut l.clashes)
        .filter(|c| !c.pairs.is_empty())
    {
        let mut same = true;
        for (ours, theirs) in &mut c.pairs {
            let (a, b) = (sha(ours, watch)?, sha(&theirs.path, watch)?);
            same &= a.is_some() && a == b && theirs.unchanged(disk);
            theirs.sha = b;
        }
        c.same = same;
    }
    Ok(())
}

/// The SHA-256 of `path`'s contents, read whole a chunk at a time, Stop
/// asked after each; `None` when it can't be read.
fn sha(path: &Path, watch: Watch<'_>) -> Result<Option<[u8; 32]>, FileOpError> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Ok(None);
    };
    let mut sha = Sha256::new();
    let mut buffer = vec![0u8; crate::fsops::COPY_CHUNK];
    loop {
        if watch.cancel.is_cancelled() {
            return Err(FileOpError::Cancelled);
        }
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Ok(None),
        };
        sha.update(&buffer[..read]);
        if let Some(h) = watch.hashing {
            h.done.fetch_add(read as u64, Ordering::Relaxed);
        }
    }
    Ok(Some(sha.finalize().into()))
}

/// Finishes merge `p`: its clashes made into what each choice does, the
/// names arriving in each folder checked together, and its copies to
/// another drive named from `index` on.
fn finish(
    cx: &mut Cx<'_>,
    p: Pending,
    batch: &BatchId,
    index: &mut usize,
) -> Result<MergeMove, FileOpError> {
    let Pending {
        mut merge,
        mut levels,
    } = p;
    // The folders moved whole, hidden by names of their own.
    *index += super::plan::hide_copies(&mut merge.trees, batch, *index);
    for level in &mut levels {
        let target = &level.target;
        let mut duplicates = Vec::new();
        let mut keep_both: Vec<(String, Result<Item, String>)> = Vec::new();
        // The photos whose names are free there are checked first, on
        // their own (a name taken meanwhile, two of them with one name, a
        // companion another file there would read), so no name a photo kept
        // as well takes can keep one of them from moving.
        let mut arrivals: Vec<Item> = level.free.clone();
        let mut skipped = Vec::new();
        super::plan::arrivals(cx.disk, target, &mut arrivals, &mut skipped);
        let mut arriving = Arriving::new(target, &arrivals);
        for c in std::mem::take(&mut level.clashes) {
            if c.same {
                let item = trash_item(cx, c.family, &c.pairs, target);
                let there = c.pairs.into_iter().map(|(_, there)| there).collect();
                duplicates.push(Clashing {
                    name: c.name,
                    item,
                    there,
                });
                continue;
            }
            let renamed = renamed(cx.disk, target, c.item, &mut arriving);
            if let Ok(item) = &renamed {
                arrivals.push(item.clone());
            }
            keep_both.push((c.name, renamed));
        }
        if let Some(more) = super::plan::copies(batch, target, &mut arrivals, *index)? {
            super::plan::combine(&mut merge.across, more);
        }
        *index += arrivals.len();
        let why = |master: PhotoId| {
            skipped
                .iter()
                .find(|s| s.photo == master)
                .map(|s| s.reason.to_string())
        };
        let arrived = |master: PhotoId| arrivals.iter().find(|i| i.preconditions.master == master);
        for item in &level.free {
            let master = item.preconditions.master;
            match arrived(master) {
                Some(item) => merge.moves.push(item.clone()),
                None => {
                    let name = cx
                        .by_id
                        .get(&master)
                        .map(|p| p.filename().to_string())
                        .unwrap_or_default();
                    merge
                        .counts
                        .left
                        .push((name, why(master).unwrap_or_default()));
                }
            }
        }
        for (name, item) in keep_both {
            let item = item.and_then(|item| {
                let master = item.preconditions.master;
                arrived(master)
                    .cloned()
                    .ok_or_else(|| why(master).unwrap_or_default())
            });
            merge.collisions.push(Clashing {
                name,
                item,
                there: Vec::new(),
            });
        }
        merge.duplicates.extend(duplicates);
    }
    let rows = |items: &[Item]| -> usize { items.iter().map(|i| i.preconditions.rows.len()).sum() };
    let counts = &mut merge.counts;
    counts.photos = rows(&merge.moves)
        + merge
            .trees
            .iter()
            .map(|t| t.state.photos.len())
            .sum::<usize>();
    counts.duplicates = merge.duplicates.len();
    counts.duplicates_kept = merge.duplicates.iter().filter(|c| c.item.is_err()).count();
    counts.collisions = merge.collisions.len();
    counts.collisions_unnamed = merge.collisions.iter().filter(|c| c.item.is_err()).count();
    counts.left.sort();
    Ok(merge)
}

/// The Trash of duplicate `family`, whose files are in `target` already
/// with the same bytes (`pairs`, each of its files with the file there it
/// was compared with); or why it stays: work of its own in the catalog, or
/// a copy there that isn't a photo of the catalog.
fn trash_item(
    cx: &mut Cx<'_>,
    family: Family,
    pairs: &Pairs,
    target: &Target,
) -> Result<Item, String> {
    let master = family.master;
    let name = cx
        .by_id
        .get(&master)
        .map(|p| p.filename().to_string())
        .unwrap_or_default();
    // The photo there is the master whose file is the very file its own
    // was compared with, by its file object: not a photo whose name differs
    // only in case on a drive that tells case apart, or one whose name
    // folds the same (`Straße`, `Strasse`) on a drive that tells them
    // apart, nor a virtual copy whose master is in another folder. File
    // numbers read in one pass name one file, on any drive.
    let compared = pairs
        .iter()
        .find(|(ours, _)| ours.file_name().map(caseless) == Some(caseless(OsStr::new(&name))))
        .map(|(_, there)| there);
    // Only masters whose names fold as its name does are looked at: the
    // drive can't take any other for it.
    let there = compared.and_then(|compared| {
        let folded = caseless(compared.path.file_name()?);
        target
            .masters
            .iter()
            .filter(|(n, _)| caseless(n) == folded)
            .find(|(n, _)| {
                cx.disk
                    .entry(&target.dir.join(n))
                    .is_ok_and(|e| e.kind == EntryKind::File && e.id == compared.id)
            })
            .map(|(_, id)| *id)
    });
    if family.preconditions.rows.len() > 1
        || has_work(&cx.catalog.db, master, there).unwrap_or(true)
    {
        return Err(WORK.into());
    }
    if there.is_none() {
        return Err(NOT_IN_CATALOG.into());
    }
    let item = cx
        .files
        .family(family, &cx.by_id, None)
        .map_err(|(_, reason)| reason.to_string())?;
    // The drive is asked whether it has a Trash whether or not the Trash
    // is given, as the run asks it, so the plan made again under the lock
    // is the plan confirmed.
    let no_trash = item.members.first().is_some_and(|m| {
        let dir = super::disk::parent(&m.source);
        match cx.trash {
            Some(trash) => super::plan::without_trash(cx.disk, trash, dir, &m.source),
            None => cx
                .disk
                .volume_facts(dir)
                .is_ok_and(|f| super::proof::no_trash(&f)),
        }
    });
    if no_trash {
        return Err(NO_TRASH.into());
    }
    Ok(item)
}

/// Whether master `master` has work of its own in the catalog the Trash
/// would lose: virtual copies, an edit (RAWmakase's or Lightroom's), a
/// rating, a flag, a label, a rotation, export settings, or a row of its
/// own in any table of what the user made of a photo
/// ([`digest::has_user_rows`]: keywords, metadata typed in, collections, a
/// stack, a decision about its faces such as one confirmed, a person rejected
/// or a region's name dismissed…). What is read from the file in the
/// background isn't such work (faces found, grouped or suggested among it),
/// nor which import added it, which every photo has.
///
/// A capture time or location is work only when photo `there`, whose file
/// has the same bytes, doesn't have the same one: what was read from the
/// file (a camera's GPS, an XMP date) is read alike from both, while one
/// set by hand differs or is missing there. Without a photo there (or one
/// whose file hasn't been read yet), any is work.
fn has_work(db: &impl Reads, master: PhotoId, there: Option<PhotoId>) -> anyhow::Result<bool> {
    let own: i64 = db.read_one(
        sql!(
            "SELECT count(*) FROM photos WHERE (id=? OR master_id=?)
             AND (master_id IS NOT NULL OR recipe IS NOT NULL OR lightroom_develop IS NOT NULL
                  OR edited_at IS NOT NULL OR rating<>0 OR flag<>0 OR label<>'' OR copy_name<>''
                  OR orientation IS NOT NULL OR export_options IS NOT NULL)"
        ),
        &[&master, &master],
    )?;
    if own > 0
        || digest::has_user_rows(
            db,
            master,
            &[
                "photo_imports",
                "photo_capture",
                "photo_location",
                "photo_sidecars",
            ],
        )?
    {
        return Ok(true);
    }
    // A row of `master` that `there` has no equal of, column for column.
    row! {
        #[derive(PartialEq)]
        struct Capture {
            captured: String,
            subsec: Option<String>,
            offset: Option<String>,
        }
    }
    row! {
        #[derive(PartialEq)]
        struct Location {
            lat: Option<f64>,
            lon: Option<f64>,
            alt: Option<f64>,
            cleared: i64,
        }
    }
    let capture = |id: PhotoId| -> anyhow::Result<Option<Capture>> {
        db.read_optional(
            sql!("SELECT captured, subsec, \"offset\" FROM photo_capture WHERE photo=?"),
            &[&id],
        )
    };
    let location = |id: PhotoId| -> anyhow::Result<Option<Location>> {
        db.read_optional(
            sql!("SELECT lat, lon, alt, cleared FROM photo_location WHERE photo=?"),
            &[&id],
        )
    };
    let own = capture(master)?;
    if own.is_some() && own != there.map(capture).transpose()?.flatten() {
        return Ok(true);
    }
    let own = location(master)?;
    if own.is_some() && own != there.map(location).transpose()?.flatten() {
        return Ok(true);
    }
    let sidecars = |id: PhotoId| -> anyhow::Result<HashSet<String>> {
        let exts: Vec<String> = db.read(
            sql!("SELECT extension FROM photo_sidecars WHERE photo=?"),
            &[&id],
        )?;
        Ok(exts.into_iter().map(|e| e.to_ascii_lowercase()).collect())
    };
    let own_sidecars = sidecars(master)?;
    if !own_sidecars.is_empty() {
        let there_sidecars = there.map(sidecars).transpose()?.unwrap_or_default();
        if own_sidecars.iter().any(|ext| !there_sidecars.contains(ext)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What arrives in one folder merged into, as photos kept as well are
/// named: the names arriving, compared as the drive compares names and
/// folded as the run compares them, and the folder's names with them, for
/// companions one would read of another.
struct Arriving {
    keys: HashSet<String>,
    folded: HashSet<String>,
    projected: Listing,
    paired: super::companions::PairedContext,
}

impl Arriving {
    /// What arrives in `target` with `items`, already checked together.
    fn new(target: &Target, items: &[Item]) -> Self {
        let mut arriving = Arriving {
            keys: HashSet::new(),
            folded: HashSet::new(),
            projected: Listing::new(target.names.clone()),
            paired: target.paired.clone(),
        };
        for item in items {
            arriving.add(target, item);
        }
        arriving
    }

    fn add(&mut self, target: &Target, item: &Item) {
        let photo_name = item
            .members
            .first()
            .and_then(|m| m.destination.as_deref()?.file_name())
            .map(OsStr::to_os_string);
        for (idx, m) in item.members.iter().enumerate() {
            let Some(name) = m.destination.as_deref().and_then(Path::file_name) else {
                continue;
            };
            self.keys.insert(target.rules.key(name));
            self.folded.insert(caseless(name));
            self.projected.push(name.to_os_string());
            if idx > 0
                && let Some(photo) = &photo_name
                && super::companions::is_paired_sidecar(photo, name)
            {
                self.paired.insert_filename(name);
            }
        }
    }

    /// Whether `name` arrives with another photo.
    fn has(&self, target: &Target, name: &OsStr) -> bool {
        self.keys.contains(&target.rules.key(name)) || self.folded.contains(&caseless(name))
    }

    /// Whether the photo named `all[0]`, with companions named `all[1..]`,
    /// arrives with the rest without a companion clash: nothing there or
    /// arriving it would read, and none of its companions another file
    /// would read.
    fn fits(&mut self, all: &[OsString]) -> bool {
        let Some((photo, carried)) = all.split_first() else {
            return false;
        };
        let len = self.projected.names().len();
        for name in all {
            self.projected.push(name.clone());
        }
        let paired_carried: Vec<OsString> = carried
            .iter()
            .filter(|c| super::companions::is_paired_sidecar(photo, c))
            .cloned()
            .collect();
        let clash = self.projected.arrival_conflict(
            photo,
            carried,
            &paired_carried,
            &|_| false,
            &self.paired,
        );
        self.projected.truncate(len);
        clash.is_none()
    }
}

/// `item`, whose names are taken in `target`, given the first free stem
/// `stem-2`, `stem-3`… for its file and companions alike: free there and
/// among the names `arriving`, and arriving with them without a companion
/// clash. Why not, when none is.
fn renamed(
    disk: &dyn Disk,
    target: &Target,
    item: Item,
    arriving: &mut Arriving,
) -> Result<Item, String> {
    let dest = Destination {
        dir: &target.dir,
        names: &target.names,
        rules: target.rules,
        catalog: &target.catalog,
    };
    let Some(photo) = item
        .members
        .first()
        .and_then(|m| m.destination.as_deref())
        .and_then(Path::file_name)
        .map(OsStr::to_os_string)
    else {
        return Err("It has no file.".into());
    };
    let text = photo.to_string_lossy().into_owned();
    let (stem, extension) = match text.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem.to_string(), format!(".{ext}")),
        _ => (text.clone(), String::new()),
    };
    // Named composed only when copied to such a drive, as `plan` names
    // what it makes there; a rename within a drive keeps the spelling the
    // drive lists.
    let composed = item.copy.is_some() && target.proof == Some(super::proof::Proof::Names);
    for n in 2..10_000u32 {
        let new = OsString::from(format!("{stem}-{n}{extension}"));
        let mut all = vec![new.clone()];
        for m in item.members.iter().skip(1) {
            let from = m
                .destination
                .as_deref()
                .and_then(Path::file_name)
                .unwrap_or_default();
            match super::companions::renamed(&photo, &new, from) {
                Some(to) => all.push(to),
                None => return Err("Its sidecars can't be renamed to match.".into()),
            }
        }
        let bad = all.iter().any(|n| {
            n.to_str()
                .is_none_or(|n| super::names::problem(n).is_some())
        });
        if bad {
            return Err("It can't be given a free name there.".into());
        }
        if composed {
            all = all.iter().map(|n| super::proof::composed(n)).collect();
        }
        // Two of its files renamed to one name (`img.xmp` and `IMG.xmp`
        // where the drive tells case apart, both `img-2.xmp` there): no
        // number tells them apart.
        let keys: HashSet<String> = all.iter().map(|n| target.rules.key(n)).collect();
        if keys.len() < all.len() {
            return Err("Its sidecars can't be renamed to match.".into());
        }
        let free = all
            .iter()
            .all(|n| dest.taken(disk, n).is_none() && !arriving.has(target, n));
        if !free || !arriving.fits(&all) {
            continue;
        }
        let mut named = item;
        for (m, name) in named.members.iter_mut().zip(all) {
            m.destination = Some(target.dir.join(name));
        }
        arriving.add(target, &named);
        return Ok(named);
    }
    Err("It can't be given a free name there.".into())
}

impl Plan {
    /// Chooses what merging does: `None` leaves every folder that would be
    /// merged where it is (they are counted among the folders that stay),
    /// `Some` merges them so. Nothing else of the plan changes; its
    /// summary's photos are those of the folders that move whole, each
    /// merge counting its own ([`MergeCounts`]).
    pub fn choose(&mut self, choice: Option<MergeChoice>) {
        self.merges.choice = choice;
        if !self.merges.moves.is_empty() {
            self.choose_across(choice);
        }
        let s = &mut self.summary;
        s.stays.clone_from(&self.merges.stays);
        s.merges = self.merges.moves.iter().map(|m| m.counts.clone()).collect();
        s.photos = self.trees.iter().map(|t| t.state.photos.len()).sum();
        if choice.is_none() {
            for m in &self.merges.moves {
                s.stays.push((
                    m.counts.folder.clone(),
                    format!("A folder named {} is already there.", m.counts.folder),
                ));
            }
        }
    }

    /// Counts in the summary what `choice` copies to another volume: the
    /// folders that move whole, and with a choice to merge, what the merges
    /// move as it says (the plan checked that all of it fits). A merge that
    /// copies anything is one of [`super::Summary::folders_across`].
    fn choose_across(&mut self, choice: Option<MergeChoice>) {
        let mut across = None;
        for tree in &self.trees {
            super::plan::add_across(&mut across, tree);
        }
        let mut folders = self.trees.iter().filter(|t| t.copy.is_some()).count();
        for m in self.merges.moves.iter().filter(|_| choice.is_some()) {
            let (moves, _) = m.chosen(choice.unwrap_or_default());
            let copied =
                m.trees.iter().any(|t| t.copy.is_some()) || moves.iter().any(|i| i.copy.is_some());
            for tree in &m.trees {
                super::plan::add_across(&mut across, tree);
            }
            if let Some(to) = &m.across {
                for item in moves {
                    super::plan::add_item_across(&mut across, item, to);
                }
            }
            folders += usize::from(copied);
        }
        self.summary.across = across;
        self.summary.folders_across = folders;
    }

    /// The merges the user chose, if any.
    pub fn merging(&self) -> Option<MergeChoice> {
        self.merges.choice
    }

    /// What the merges would do, compared between the plan confirmed and
    /// the one made again under the lock: every file each step takes, with
    /// its file object, size and time, and where it goes.
    pub(super) fn merge_key(&self) -> String {
        let tree = |t: &TreeMove| {
            format!(
                "{:?} {:?} {:?} {:?} {:?}",
                t.source, t.destination, t.id, t.state.folders, t.state.photos
            )
        };
        let item = |i: &Item| {
            let temps = i.copy.as_ref().map(|c| c.temps.clone());
            format!("{:?} {:?} {temps:?}", i.preconditions.rows, i.members)
        };
        let clash = |c: &Clashing| match &c.item {
            Ok(i) => {
                let there: Vec<String> = c.there.iter().map(There::key).collect();
                format!("{} {} {there:?}", c.name, item(i))
            }
            Err(why) => format!("{} {why}", c.name),
        };
        let mut key: Vec<String> = self.trees.iter().map(tree).collect();
        for m in &self.merges.moves {
            key.push(format!("merge {:?} {} {:?}", m.root, m.from, m.with));
            key.extend(m.trees.iter().map(tree));
            key.extend(m.moves.iter().map(item));
            key.extend(m.duplicates.iter().map(clash));
            key.extend(m.collisions.iter().map(clash));
            key.extend(m.counts.left.iter().map(|(n, why)| format!("{n} {why}")));
        }
        key.join("\n")
    }
}
