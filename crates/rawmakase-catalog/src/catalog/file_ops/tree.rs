//! Renaming a folder (Rename Folder…) or moving it into another folder of
//! its root or of another root on its drive (Move Folder…, #572): the same
//! change with another destination. The folder is a logical path of its
//! root: a catalog folder, or one the catalog has folders below but none
//! of its own for. One exclusive rename of its directory on its volume,
//! and the catalog's folders of the whole subtree re-keyed to the new
//! logical path (and root), `folder_paths` and the legacy
//! `folders.relative_path` alike. Photos keep their rows: their folders
//! keep their ids, so their paths follow.
//!
//! A root folder moves the same way into a folder of another root (#586):
//! its whole subtree joins that root, and the root leaves the catalog's
//! roots, with its own locations on every computer, in the transaction
//! that re-keys it. It is journalled as a kind of its own, which earlier
//! releases fail closed on.
//!
//! Kept to the simple case: the subtree is resolved through a location
//! above it (a root's own), so no other `folder_locations` row (on any
//! computer) nor legacy `folder_mappings` row needs to change; a subtree
//! with a location of its own is refused, and a root is only ever moved
//! whole into another. A folder is never merged here: a
//! destination the disk or the catalog has (a missing catalog folder too)
//! is refused, and a folder of that name on disk is merged with, if the user
//! chooses, by [`super::merge`] of the steps this and the photo moves are. Nothing else of the catalog may resolve into the subtree,
//! such as another root over a folder in it, nor may the catalog itself or
//! RAWmakase's own folders be in it.
use super::super::db::{Reads, Write, sql};
use super::super::locations::{join, logical_anchored, logical_location, names};
use super::super::sidecar::caseless;
use super::super::value::row;
use super::super::{Catalog, CatalogLocation, FolderId, PhotoId, RootId};
use super::FileOpError;
use super::conflicts::Names;
use super::disk::{Disk, Presence, parent, presence};
use super::folder::{folder_name_problem, in_catalog};
use super::journal::{self, Item, ItemState, Subject};
use super::plan::protected;
use super::preconditions::{CHANGED, RELOCATED};
use crate::fsops::{self, Containment, EntryKind, FileId, FsError};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// A folder item's journalled state: the subtree as planned, where it goes,
/// and what must still hold of the catalog for it to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::catalog) struct TreeState {
    pub root: RootId,
    /// Its logical path, and the one it is given (in [`Self::to_root`]).
    pub from: String,
    pub to: String,
    /// The root it goes into, when another (#572): absent from items of a
    /// move within a root, as 0.4.2 journalled them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub into: Option<RootId>,
    /// The catalog's folders of the subtree, the folder and every one
    /// below it, by logical path.
    pub folders: Vec<(FolderId, String)>,
    /// The photos in them, whose paths change with them.
    pub photos: Vec<PhotoId>,
    /// Where `from` and `to` resolve on this computer.
    pub from_path: PathBuf,
    pub to_path: PathBuf,
    /// Its layout, when it is copied to another volume (#572): absent from
    /// items that rename it, as 0.4.2 journalled them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub across: Option<super::tree_copy::TreeAcross>,
    /// The root folder it becomes, when it leaves its root for a folder
    /// beside the catalog's roots (journalled as `new_root`, which earlier
    /// releases fail closed on): `to` is then `""`, and `into` absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_root: Option<NewRoot>,
}

/// A root folder a folder moved out of its root becomes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::catalog) struct NewRoot {
    /// Where it is added from on this computer: its directory there.
    pub path: PathBuf,
    /// Where the other computers that located the root it leaves find it:
    /// beside that root, as it is here.
    #[serde(default)]
    pub elsewhere: Vec<(String, PathBuf)>,
}

/// A folder change planned: its state, and its directory as captured.
#[derive(Clone, Debug)]
pub(super) struct TreeMove {
    pub state: TreeState,
    /// Its directory, canonical and as the disk spells it, and where it goes.
    pub source: PathBuf,
    pub destination: PathBuf,
    pub id: FileId,
    /// How the destination's folder compares names.
    pub rules: Names,
    /// Whether its volume renames a name to another spelling of itself.
    pub spelling: bool,
    /// How it is copied, when its destination is on another volume.
    pub copy: Option<super::tree_copy::TreeCopy>,
}

/// Why a root can't be renamed, or moved but whole into another root
/// ([`nest`]), here.
const ROOT: &str = "A root folder can't be renamed in RAWmakase, nor moved but into a folder of another root folder. Do it in Finder, then locate the root folder again.";
/// Why a folder can't go into itself.
const INTO_ITSELF: &str = "A folder can't be moved into itself or a folder inside it.";
/// Why a subtree with a location of its own is refused.
const LOCATED: &str = "A folder in it is located on its own (on this or another computer), which RAWmakase can't move with it yet.";
/// Why a folder with something of the catalog in it through another root
/// is refused.
const OVERLAP: &str = "Another folder or root of the catalog is inside it on disk.";
/// Why a folder an unfinished file operation involves is refused.
pub(super) const UNFINISHED: &str = "An unfinished file operation involves it.";

/// The catalog's folders of `root` at logical path `logical` or below it,
/// exactly.
pub(super) fn subtree(
    db: &impl Reads,
    root: RootId,
    logical: &str,
) -> Result<Vec<(FolderId, String)>> {
    let mut found: Vec<(FolderId, String)> = locate_folders_of(db, root)?
        .into_iter()
        .filter(|(_, l)| below(l, logical))
        .collect();
    found.sort();
    Ok(found)
}

/// Every catalog folder of `root`, by logical path.
fn locate_folders_of(db: &impl Reads, root: RootId) -> Result<Vec<(FolderId, String)>> {
    row! {
        struct Folder {
            id: FolderId,
            relative: String,
            logical: Option<String>,
            original: String,
        }
    }
    let rows: Vec<Folder> = db.read(
        sql!(
            "SELECT f.id, f.relative_path, p.path, r.original_path
             FROM folders f JOIN roots r ON r.id=f.root
             LEFT JOIN folder_paths p ON p.folder=f.id WHERE f.root=?"
        ),
        &[&root],
    )?;
    Ok(rows
        .into_iter()
        .map(|f| {
            let logical = f.logical.unwrap_or_else(|| {
                super::super::locations::logical_from_legacy(&f.original, &f.relative)
            });
            (f.id, logical)
        })
        .collect())
}

/// Whether logical path `path` is `top` or below it, exactly: any path is
/// below a root's (`""`).
fn below(path: &str, top: &str) -> bool {
    top.is_empty() || path == top || path.starts_with(&format!("{top}/"))
}

/// Whether logical path `path` is `top` or below it, by `sidecar::caseless`.
fn below_caseless(path: &str, top: &str) -> bool {
    below(&caseless(OsStr::new(path)), &caseless(OsStr::new(top)))
}

/// Whether `path` is `dir` or inside it, by `sidecar::caseless`.
pub(super) fn inside(path: &Path, dir: &Path) -> bool {
    let (p, d) = (caseless(path.as_os_str()), caseless(dir.as_os_str()));
    Path::new(&p).starts_with(Path::new(&d))
}

impl TreeState {
    /// The root it goes into: its own, or the other it is moved into.
    pub(super) fn to_root(&self) -> RootId {
        self.into.unwrap_or(self.root)
    }

    /// Whether it moves a whole root into another (#586): the root's own
    /// logical path, which only a root move journals.
    pub(super) fn moves_root(&self) -> bool {
        self.from.is_empty()
    }

    /// The root that leaves the catalog's roots with it: the one it moves
    /// whole.
    fn leaving(&self) -> Option<RootId> {
        self.moves_root().then_some(self.root)
    }

    /// Its logical path once moved, its directory named `name` there: the
    /// new root's own (`""`) for one that becomes a root.
    pub(super) fn to_after(&self, name: &str) -> String {
        if self.new_root.is_some() {
            return String::new();
        }
        let mut up: Vec<&str> = names(&self.to).collect();
        up.pop();
        join(&up.join("/"), name)
    }

    /// Why the folder can't be renamed now, read in `db` on `computer`: its
    /// subtree changed in the catalog, it or its destination resolves
    /// elsewhere, a folder in it has a location of its own, or the catalog
    /// has a folder where it goes. `None` when everything holds.
    pub(super) fn check(&self, db: &impl Reads, computer: &str) -> Result<Option<String>> {
        if subtree(db, self.root, &self.from)? != self.folders {
            return Ok(Some(CHANGED.into()));
        }
        let from = logical_location(db, computer, self.root, &self.from)?;
        let to = match &self.new_root {
            Some(_) => Some(self.to_path.clone()),
            None => logical_location(db, computer, self.to_root(), &self.to)?,
        };
        if from.as_ref() != Some(&self.from_path) || to.as_ref() != Some(&self.to_path) {
            return Ok(Some(RELOCATED.into()));
        }
        let ids: Vec<FolderId> = self.folders.iter().map(|(id, _)| *id).collect();
        if located(db, self.root, &self.from, &ids)? {
            return Ok(Some(LOCATED.into()));
        }
        // Checked again before the rename and in recovery: another root may
        // have been added inside since.
        if let Some(why) = overlapped(db, computer, &ids, self.leaving(), &[&self.from_path])? {
            return Ok(Some(why.into()));
        }
        // Becoming a root, no root of the catalog may be there, around it
        // or in it.
        if self.new_root.is_some() {
            return Ok(root_around(db, computer, &self.to_path, true)?.map(|name| {
                format!("The catalog has a root folder there or around it ({name}).")
            }));
        }
        if located(db, self.to_root(), &self.to, &[])? {
            return Ok(Some(
                "The catalog locates a folder of that name elsewhere.".into(),
            ));
        }
        let there: Vec<_> = in_catalog(db, computer, self.to_root(), &self.to, &[&self.to_path])?
            .into_iter()
            .filter(|(id, _, _)| !ids.contains(id))
            .collect();
        if !there.is_empty() {
            let name = names(&self.to).last().unwrap_or_default();
            return Ok(Some(format!(
                "The catalog has a folder named {name} there, though it may be missing."
            )));
        }
        Ok(None)
    }
}

/// The name of a root of the catalog that resolves on `computer` at `path`
/// or around it, or (with `inner`) inside it, if one does.
pub(super) fn root_around(
    db: &impl Reads,
    computer: &str,
    path: &Path,
    inner: bool,
) -> Result<Option<String>> {
    let roots: Vec<RootId> = db.read(sql!("SELECT id FROM roots ORDER BY id"), &[])?;
    for root in roots {
        let Some(at) = logical_location(db, computer, root, "")? else {
            continue;
        };
        if inside(path, &at) || (inner && inside(&at, path)) {
            let name = at.file_name().map_or_else(
                || at.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// Whether a folder of `root` at logical path `logical` or below it has a
/// location of its own on any computer, or (one of `folders`) a legacy
/// mapping.
pub(super) fn located(
    db: &impl Reads,
    root: RootId,
    logical: &str,
    folders: &[FolderId],
) -> Result<bool> {
    row! {
        struct Location {
            relative: String,
        }
    }
    let rows: Vec<Location> = db.read(
        sql!("SELECT relative_path FROM folder_locations WHERE root=?"),
        &[&root],
    )?;
    // A root's own location, on any computer, is the one it is resolved
    // through, and goes with it.
    let own = |l: &Location| logical.is_empty() && l.relative.is_empty();
    if rows
        .iter()
        .any(|l| !own(l) && below_caseless(&l.relative, logical))
    {
        return Ok(true);
    }
    for folder in folders {
        let mapped: Option<i64> = db.read_optional(
            sql!("SELECT 1 FROM folder_mappings WHERE folder=?"),
            &[folder],
        )?;
        if mapped.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Plans renaming the folder at logical path `folder` of `root` to
/// `name`, on this computer.
pub(super) fn rename(
    catalog: &Catalog,
    disk: &dyn Disk,
    root: RootId,
    folder: &str,
    name: &str,
) -> Result<TreeMove, FileOpError> {
    let refuse = |why: &str| FileOpError::Destination(why.to_string());
    if let Some(problem) = folder_name_problem(name) {
        return Err(refuse(problem));
    }
    known(catalog, root, folder)?;
    let up: Vec<&str> = names(folder).collect();
    let parent = up
        .split_last()
        .map(|(_, up)| up.join("/"))
        .unwrap_or_default();
    let to = join(&parent, name);
    if to == folder {
        return Err(refuse("It has that name already."));
    }
    plan_to(catalog, disk, root, folder, Dest::Folder(root, &to))
}

/// Refuses the folder at logical path `folder` of `root` unless the
/// catalog has a folder there or below it (`2024` above `2024/day1` is
/// one, though it has no folder of its own), and it isn't a root.
pub(super) fn known(catalog: &Catalog, root: RootId, folder: &str) -> Result<(), FileOpError> {
    let refuse = |why: &str| FileOpError::Destination(why.to_string());
    if folder.is_empty() {
        return Err(refuse(ROOT));
    }
    let located = catalog.db.snapshot(|s| catalog.locate_folders(s))?;
    if !located
        .values()
        .any(|f| f.root == root && below(&f.logical, folder))
    {
        return Err(refuse("The folder is no longer in the catalog."));
    }
    Ok(())
}

/// Plans moving the folder at logical path `folder` of `root` into
/// logical folder `parent` of `to_root` (the same root or another), on
/// this computer. The destination may be a folder the catalog has no
/// folder of its own for, as for New Folder Inside.
pub(super) fn relocate(
    catalog: &Catalog,
    disk: &dyn Disk,
    root: RootId,
    folder: &str,
    to_root: RootId,
    parent: &str,
) -> Result<TreeMove, FileOpError> {
    let refuse = |why: &str| FileOpError::Destination(why.to_string());
    known(catalog, root, folder)?;
    // Within a root by its logical paths; into another, on disk below.
    let same = to_root == root;
    if same && below_caseless(parent, folder) {
        return Err(refuse(INTO_ITSELF));
    }
    let name = names(folder).last().unwrap_or_default();
    let to = join(parent, name);
    if same && caseless(OsStr::new(&to)) == caseless(OsStr::new(folder)) {
        return Err(refuse("It is in that folder already."));
    }
    plan_to(catalog, disk, root, folder, Dest::Folder(to_root, &to))
}

/// Plans moving the folder at logical path `folder` of `root` out of its
/// root into directory `dir`, beside the catalog's roots, where it becomes
/// a root of its own (`new_root`), on this computer.
pub(super) fn relocate_beside(
    catalog: &Catalog,
    disk: &dyn Disk,
    root: RootId,
    folder: &str,
    dir: &Path,
) -> Result<TreeMove, FileOpError> {
    known(catalog, root, folder)?;
    plan_to(catalog, disk, root, folder, Dest::NewRoot(dir))
}

/// Why a root folder isn't moved with other folders.
const ROOT_WITH_OTHERS: &str = "A root folder is moved on its own, with Move Folder… in its menu. Choose only folders inside root folders to move several at once.";

/// A folder of several moved together that stays where it is, and why.
#[derive(Clone, Debug)]
pub(super) struct Stay {
    pub folder: String,
    pub why: String,
}

/// Where several folders go: into logical folder `.1` of root `.0`, or into
/// directory `.0` beside the catalog's roots, each a root of its own.
#[derive(Clone, Copy)]
pub(super) enum Where<'a> {
    Into(RootId, &'a str),
    Beside(&'a Path),
}

/// Several folders planned to move together: those that move whole, those
/// that stay, and those to merge with folders of their names.
pub(super) type Several = (Vec<TreeMove>, Vec<Stay>, Vec<super::merge::Clash>);

/// Plans moving several folders, each of its root at its logical path,
/// into logical folder `parent` of `to_root`, on this computer: each as
/// [`relocate`] plans one, in the order given (a folder given twice once).
/// A folder whose own move is refused (its name taken there, a folder in
/// it located on its own…) stays where it is, with why, and the others
/// still go; of two that would have one name there, the first goes. What
/// concerns the whole set refuses them all: a folder inside another of
/// them, a root folder, a destination that is gone, too little room on its
/// drive for them together, or no folder that can go (said with the first
/// one's name and why). A folder whose name a folder there has is returned
/// apart, to be merged with it if the user chooses ([`super::merge`]).
pub(super) fn relocate_several(
    catalog: &Catalog,
    disk: &dyn Disk,
    folders: &[(RootId, String)],
    to: Where<'_>,
) -> Result<Several, FileOpError> {
    let refuse = |why: String| FileOpError::Destination(why);
    let name_of = |logical: &str| names(logical).last().unwrap_or_default().to_string();
    let mut chosen: Vec<&(RootId, String)> = Vec::new();
    for folder in folders {
        if !chosen.contains(&folder) {
            chosen.push(folder);
        }
    }
    if chosen.is_empty() {
        return Err(refuse("No folder was chosen to move.".into()));
    }
    if matches!(to, Where::Into(..)) && chosen.iter().any(|(_, logical)| logical.is_empty()) {
        return Err(refuse(ROOT_WITH_OTHERS.into()));
    }
    // A folder moves with the one it is in, which would move it again;
    // which of them was meant isn't guessed.
    for (root, inner) in &chosen {
        if let Some((_, outer)) = chosen
            .iter()
            .find(|(r, outer)| r == root && outer != inner && below_caseless(inner, outer))
        {
            return Err(refuse(format!(
                "“{}” is inside “{}”, which is moved too. Choose one of them.",
                name_of(inner),
                name_of(outer)
            )));
        }
    }
    match to {
        Where::Into(to_root, parent) => destination_folder(catalog, disk, to_root, parent)?,
        Where::Beside(dir) => {
            if !disk
                .entry(dir)
                .is_ok_and(|e| e.kind == EntryKind::Directory)
            {
                return Err(refuse("The destination is offline or missing.".into()));
            }
        }
    }
    let mut trees: Vec<TreeMove> = Vec::new();
    let mut stays: Vec<Stay> = Vec::new();
    let mut clashes: Vec<super::merge::Clash> = Vec::new();
    // The names they take there, by `sidecar::caseless`.
    let mut taken: Vec<String> = Vec::new();
    for (root, folder) in chosen {
        let stay = |why: String| Stay {
            folder: folder.clone(),
            why,
        };
        let name = name_of(folder);
        if taken.contains(&caseless(OsStr::new(&name))) {
            stays.push(stay(format!(
                "Another of the folders is named {name} too, and only one of them can go there."
            )));
            continue;
        }
        let planned = match to {
            Where::Into(to_root, parent) => relocate(catalog, disk, *root, folder, to_root, parent),
            Where::Beside(_) if folder.is_empty() => {
                Err(refuse("It is a root folder already.".into()))
            }
            Where::Beside(dir) => relocate_beside(catalog, disk, *root, folder, dir),
        };
        match planned {
            Ok(tree) => trees.push(tree),
            Err(FileOpError::Destination(why)) => {
                // Only a folder of the catalog is merged.
                match known(catalog, *root, folder) {
                    Err(FileOpError::Destination(why)) if !folder.is_empty() => {
                        stays.push(stay(why));
                        continue;
                    }
                    Err(e) if !folder.is_empty() => return Err(e),
                    _ => {}
                }
                let clash = match to {
                    Where::Into(to_root, parent) => {
                        super::merge::clash_at(catalog, disk, *root, folder, to_root, parent)?
                    }
                    Where::Beside(dir) => {
                        super::merge::root_clash_at(catalog, disk, *root, folder, dir)?
                    }
                };
                match clash {
                    Some(clash) => clashes.push(clash),
                    None => {
                        stays.push(stay(why));
                        continue;
                    }
                }
            }
            Err(e) => return Err(e),
        }
        taken.push(caseless(OsStr::new(&name)));
    }
    if trees.is_empty()
        && clashes.is_empty()
        && let Some(first) = stays.first()
    {
        return Err(refuse(format!(
            "“{}”: {}",
            name_of(&first.folder),
            first.why
        )));
    }
    // Each fits there on its own; together they must too.
    let copies: Vec<&super::tree_copy::TreeCopy> =
        trees.iter().filter_map(|t| t.copy.as_ref()).collect();
    if let Some(available) = copies.iter().map(|c| c.available).min() {
        let needed = copies
            .iter()
            .fold(0u64, |sum, c| sum.saturating_add(c.bytes));
        if needed.saturating_add(super::plan::SPARE) > available {
            return Err(FileOpError::NoSpace { needed, available });
        }
    }
    Ok((trees, stays, clashes))
}

/// Refuses logical folder `logical` of `root` as where folders go unless
/// it resolves here to a folder on disk: a destination gone refuses every
/// folder moved there, not each on its own.
fn destination_folder(
    catalog: &Catalog,
    disk: &dyn Disk,
    root: RootId,
    logical: &str,
) -> Result<(), FileOpError> {
    let refuse = |why: &str| FileOpError::Destination(why.to_string());
    let computer = &catalog.opener.computer.id;
    let (anchor, path) = logical_anchored(&catalog.db, computer, root, logical)?
        .ok_or_else(|| refuse("The destination is offline or missing."))?;
    if let Err(FsError::NotFound) = disk.entry(&path) {
        return Err(refuse("The destination is offline or missing."));
    }
    let dir = plain(&anchor, &path)?;
    match disk.entry(&dir) {
        Ok(e) if e.kind == EntryKind::Directory => Ok(()),
        Ok(_) => Err(refuse("The destination is not a folder on disk.")),
        Err(e) => Err(refuse(&e.to_string())),
    }
}

/// Plans moving root `root` into logical folder `parent` of another root,
/// `to_root`, on this computer (#586), named there as its folder is here.
pub(super) fn nest(
    catalog: &Catalog,
    disk: &dyn Disk,
    root: RootId,
    to_root: RootId,
    parent: &str,
) -> Result<TreeMove, FileOpError> {
    let refuse = |why: &str| FileOpError::Destination(why.to_string());
    if to_root == root {
        return Err(refuse(INTO_ITSELF));
    }
    let computer = &catalog.opener.computer.id;
    let original: Option<String> = catalog
        .db
        .read_optional(sql!("SELECT original_path FROM roots WHERE id=?"), &[&root])?;
    if original.is_none() {
        return Err(refuse("The root folder is no longer in the catalog."));
    }
    let at = logical_location(&catalog.db, computer, root, "")?
        .ok_or_else(|| refuse("The folder is offline or missing."))?;
    let name = at
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| refuse("The root folder's name can't be a folder's in the catalog."))?;
    if let Some(problem) = folder_name_problem(name) {
        return Err(refuse(problem));
    }
    plan_to(
        catalog,
        disk,
        root,
        "",
        Dest::Folder(to_root, &join(parent, name)),
    )
}

/// Plans moving the folder at logical path `from` of `root` to logical
/// path `to` of `to_root`: the folder's own root, or another, which must
/// resolve and be online here. A root's own path (`""`) moves the root
/// whole into another.
fn plan_to(
    catalog: &Catalog,
    disk: &dyn Disk,
    root: RootId,
    from: &str,
    dest: Dest<'_>,
) -> Result<TreeMove, FileOpError> {
    let refuse = |why: &str| FileOpError::Destination(why.to_string());
    let computer = &catalog.opener.computer.id;
    let db = &catalog.db;
    let from = from.to_string();
    let (anchor, from_path) = logical_anchored(db, computer, root, &from)?
        .ok_or_else(|| refuse("The folder is offline or missing."))?;
    // Its directory, as the disk spells it.
    let source = plain(&anchor, &from_path)?;
    let found = disk.entry(&source).map_err(|e| refuse(&e.to_string()))?;
    if found.kind != EntryKind::Directory {
        return Err(refuse("The folder is not a folder on disk."));
    }
    let source =
        super::disk::spelled(disk, &source, found.id).map_err(|e| refuse(&e.to_string()))?;
    // A root at the top of a drive is the drive itself, which no rename
    // or Trash moves.
    if from.is_empty() {
        let up = parent(&source);
        let whole = up == source
            || disk
                .entry(up)
                .map_or(true, |e| e.id.volume() != found.id.volume());
        if whole {
            return Err(refuse(
                "The root folder is a whole drive, which can't be moved into a folder.",
            ));
        }
    }
    // On FAT and exFAT, whose drivers list names decomposed but rename (FAT)
    // and trash a folder only as its name is stored, and on the SMB shares
    // names prove files on, which list them decomposed too: composed where
    // that finds it, as RAWmakase names what it makes there (#573).
    let fat = disk
        .volume_facts(&source)
        .is_ok_and(|f| super::proof::by_names(f.kind));
    let listed = source.clone();
    let source = match (fat, source.file_name()) {
        (true, Some(name)) => {
            let dir = super::disk::parent(&source);
            dir.join(super::proof::usable(disk, dir, name))
        }
        _ => source,
    };
    // The guards below compare paths by their bytes: they hold for either
    // spelling.
    let spellings = [&listed, &source];
    // Where it goes: below its new parent, as the catalog places it, or
    // into a folder beside the roots, named as it is.
    let (to_root, to, name, parent_path, dir) = match dest {
        Dest::Folder(to_root, to) => {
            let mut up: Vec<&str> = names(to).collect();
            let name = up.pop().context("no folder name")?.to_string();
            let to_parent = up.join("/");
            let (parent_anchor, parent_path) = logical_anchored(db, computer, to_root, &to_parent)?
                .ok_or_else(|| refuse("The destination is offline or missing."))?;
            let dir = plain(&parent_anchor, &parent_path)?;
            (Some(to_root), to.to_string(), name, parent_path, dir)
        }
        Dest::NewRoot(dir) => {
            let name = names(&from).last().context("no folder name")?.to_string();
            let dir = std::fs::canonicalize(dir)
                .map_err(|_| refuse("The destination is offline or missing."))?;
            (None, String::new(), name, dir.clone(), dir)
        }
    };
    let at = disk.entry(&dir).map_err(|e| refuse(&e.to_string()))?;
    if at.kind != EntryKind::Directory {
        return Err(refuse("The destination is not a folder on disk."));
    }
    if spellings.iter().any(|s| dir.starts_with(s)) {
        return Err(refuse(INTO_ITSELF));
    }
    if protected(&catalog.opener, &dir)
        || spellings
            .iter()
            .any(|s| protected(&catalog.opener, s) || holds_own(catalog, s))
    {
        return Err(refuse(
            "Folders in the Trash, or holding the catalog or RAWmakase's own folders, can't be renamed or moved.",
        ));
    }
    let facts = disk
        .volume_facts(&dir)
        .map_err(|e| refuse(&e.to_string()))?;
    if facts.read_only {
        return Err(refuse("The folder's volume is read-only."));
    }
    let to_path = parent_path.join(&name);
    let new_root = match to_root {
        Some(to_root) => {
            if logical_location(db, computer, to_root, &to)?.as_ref() != Some(&to_path) {
                return Err(refuse(
                    "The catalog places a folder of that name elsewhere.",
                ));
            }
            None
        }
        None => {
            if from.is_empty() {
                return Err(refuse("It is a root folder already."));
            }
            if let Some(name) = root_around(db, computer, &dir, false)? {
                return Err(FileOpError::Destination(format!(
                    "That folder is inside the root folder {name}: move it into {name} instead."
                )));
            }
            Some(NewRoot {
                path: to_path.clone(),
                elsewhere: elsewhere(db, computer, root, &from_path, &dir, &name)?,
            })
        }
    };
    let listing = disk.list(&dir).map_err(|e| refuse(&e.to_string()))?;
    let planned = TreeMove {
        state: TreeState {
            root,
            from: from.clone(),
            to,
            into: to_root.filter(|t| *t != root),
            folders: subtree(db, root, &from)?,
            photos: Vec::new(),
            from_path,
            to_path,
            across: None,
            new_root,
        },
        destination: dir.join(&name),
        source,
        id: found.id,
        rules: Names(fsops::probe(&dir, &listing)),
        spelling: facts.renames_spelling,
        copy: None,
    };
    // Another root over its own directory, or one nested in its root, can
    // name where it is already by another logical path.
    if to_root != Some(root)
        && caseless(planned.destination.as_os_str()) == caseless(planned.source.as_os_str())
    {
        return Err(refuse("It is in that folder already."));
    }
    if let Some(why) = taken(disk, &planned)? {
        return Err(FileOpError::Destination(why));
    }
    if let Some(why) = planned.state.check(db, computer)? {
        return Err(FileOpError::Destination(why));
    }
    let mut planned = planned;
    planned.state.photos = photos_in(db, &planned.state.folders)?;
    if unfinished(db, &planned)? {
        return Err(refuse(UNFINISHED));
    }
    // Another volume's folder takes a copy of the whole tree (#572), its
    // names read last, once nothing else refuses it.
    if at.id.volume() != found.id.volume() {
        let mut copy =
            super::tree_copy::plan(disk, &planned.source, &dir, at.id.volume(), planned.rules)?;
        super::tree_copy::map(db, disk, &planned, &mut copy)?;
        // Made there composed where names prove it (#573).
        if copy.proofs.copies == super::proof::Proof::Names {
            planned.destination = super::proof::composed_path(&planned.destination);
        }
        planned.state.across = Some(super::tree_copy::TreeAcross {
            directories: copy.directories(),
            proofs: copy.proofs,
        });
        planned.copy = Some(copy);
    }
    Ok(planned)
}

/// Where a folder goes: into logical folder `.1` of root `.0`, or into
/// directory `.0` beside the catalog's roots, as a root of its own.
#[derive(Clone, Copy)]
pub(super) enum Dest<'a> {
    Folder(RootId, &'a str),
    NewRoot(&'a Path),
}

/// Where the other computers that located root `root` find the folder at
/// `from_path` once it is a root at `dir`/`name`: beside their location of
/// `root`, when `dir` holds that root here. Where `dir` is elsewhere, none
/// is known, and they locate it themselves; so does a computer whose
/// location is written as another system writes paths (this one would
/// read it by its own rules) or is the top of a drive.
fn elsewhere(
    db: &impl Reads,
    computer: &str,
    root: RootId,
    from_path: &Path,
    dir: &Path,
    name: &str,
) -> Result<Vec<(String, PathBuf)>> {
    let Some(here) = logical_location(db, computer, root, "")? else {
        return Ok(Vec::new());
    };
    let beside = std::fs::canonicalize(parent(&here)).is_ok_and(|p| p == dir);
    if !beside || !from_path.starts_with(&here) {
        return Ok(Vec::new());
    }
    row! {
        struct Location {
            computer: String,
            path: String,
        }
    }
    let rows: Vec<Location> = db.read(
        sql!(
            "SELECT computer, path FROM folder_locations
             WHERE root=? AND relative_path='' AND computer<>?"
        ),
        &[&root, &computer],
    )?;
    Ok(rows
        .into_iter()
        .filter(|l| super::super::locations::is_windows_path(&l.path) == cfg!(windows))
        .filter_map(|l| {
            let up = Path::new(&l.path).parent()?;
            (!up.as_os_str().is_empty()).then(|| (l.computer, up.join(name)))
        })
        .collect())
}

/// `path`, below `anchor` with no link or mount point between, canonical.
pub(super) fn plain(anchor: &Path, path: &Path) -> Result<PathBuf, FileOpError> {
    let refuse = |why: String| FileOpError::Destination(why);
    let dir = match fsops::canonical_below(anchor, path) {
        Ok(dir) => dir,
        Err(Containment::Fs(FsError::NotFound)) => {
            return Err(refuse("The folder is offline or missing.".into()));
        }
        Err(Containment::Symlink(p) | Containment::MountPoint(p)) => {
            return Err(refuse(format!(
                "{} is a link or another volume inside its root folder.",
                p.display()
            )));
        }
        Err(Containment::Outside) => {
            return Err(refuse("The folder is not inside its root folder.".into()));
        }
        Err(Containment::Fs(e)) => return Err(refuse(e.to_string())),
    };
    std::fs::canonicalize(&dir).map_err(|e| refuse(e.to_string()))
}

/// Whether the catalog's own files are in `dir`.
pub(super) fn holds_own(catalog: &Catalog, dir: &Path) -> bool {
    let CatalogLocation::File(file) = catalog.location();
    std::fs::canonicalize(file).is_ok_and(|f| f.starts_with(dir))
        || (catalog.opener.own.iter())
            .filter_map(|d| std::fs::canonicalize(d).ok())
            .any(|d| d.starts_with(dir))
}

/// Why `planned`'s destination is taken on `disk`: a file or folder there
/// has its name, as the folder compares names or as a lookup finds it,
/// other than the folder itself (a new spelling of its own name, which
/// only some volumes give). `None` when it is free.
pub(super) fn taken(disk: &dyn Disk, planned: &TreeMove) -> Result<Option<String>> {
    let (dir, name) = (
        parent(&planned.destination),
        planned.destination.file_name().unwrap_or_default(),
    );
    let own = |n: &OsStr| parent(&planned.source) == dir && planned.source.file_name() == Some(n);
    let key = planned.rules.key(name);
    let listed = disk
        .list(dir)?
        .into_iter()
        .any(|n| !own(&n) && (n == name || planned.rules.key(&n) == key));
    let found = match disk.entry(&planned.destination) {
        Err(FsError::NotFound) => false,
        Ok(e) => !(e.id == planned.id && own(planned.source.file_name().unwrap_or_default())),
        Err(_) => true,
    };
    let text = name.to_string_lossy();
    if listed || found {
        return Ok(Some(format!(
            "A file or folder named {text} is already there."
        )));
    }
    let alike = own(planned.source.file_name().unwrap_or_default())
        && (planned
            .rules
            .key(planned.source.file_name().unwrap_or_default())
            == key
            || matches!(disk.entry(&planned.destination), Ok(e) if e.id == planned.id));
    if alike && !planned.spelling {
        return Ok(Some(
            "Its volume can't change only the case or accents of a name. Give it another name first."
                .into(),
        ));
    }
    Ok(None)
}

/// Why another root or folder of the catalog, outside the subtree
/// (`ours`) and other than the root moved whole (`leaving`), being inside
/// the folder on disk refuses it: inside any of `dirs`, as resolved or as
/// the disk has them. (Where it goes is taken by any folder there, which
/// refuses it anyway.)
pub(super) fn overlapped(
    db: &impl Reads,
    computer: &str,
    ours: &[FolderId],
    leaving: Option<RootId>,
    dirs: &[&Path],
) -> Result<Option<&'static str>> {
    row! {
        struct RootRow {
            id: RootId,
        }
    }
    let canonical: Vec<PathBuf> = dirs
        .iter()
        .filter_map(|d| std::fs::canonicalize(d).ok())
        .collect();
    let into = |p: &Path| {
        dirs.iter().any(|d| inside(p, d))
            || canonical.iter().any(|c| inside(p, c))
            || std::fs::canonicalize(p).is_ok_and(|cp| canonical.iter().any(|c| cp.starts_with(c)))
    };
    for (id, f) in super::super::folder_sync::locate_folders(db, computer)? {
        if !ours.contains(&id) && f.path.as_deref().is_some_and(into) {
            return Ok(Some(OVERLAP));
        }
    }
    let roots: Vec<RootRow> = db.read(sql!("SELECT id FROM roots"), &[])?;
    // The root moved whole is in it as it is itself.
    for root in roots.into_iter().filter(|r| Some(r.id) != leaving) {
        if let Some(at) = logical_location(db, computer, root.id, "")?
            && into(&at)
        {
            return Ok(Some(OVERLAP));
        }
    }
    Ok(None)
}

/// The photos in `folders`.
pub(super) fn photos_in(db: &impl Reads, folders: &[(FolderId, String)]) -> Result<Vec<PhotoId>> {
    let mut photos = Vec::new();
    for (folder, _) in folders {
        let ids: Vec<PhotoId> = db.read(sql!("SELECT id FROM photos WHERE folder=?"), &[folder])?;
        photos.extend(ids);
    }
    photos.sort();
    Ok(photos)
}

/// Whether an unfinished file operation of any computer involves the
/// subtree: one of its photos, or a file or folder in it.
pub(super) fn unfinished(db: &impl Reads, planned: &TreeMove) -> Result<bool> {
    let items = journal::unresolved_anywhere(db)?;
    Ok(items.iter().any(|i| {
        i.photos().iter().any(|p| planned.state.photos.contains(p))
            || i.members.iter().any(|m| {
                [
                    Some(m.source.as_path()),
                    m.destination.as_deref(),
                    m.receipt.as_deref(),
                ]
                .into_iter()
                .flatten()
                .any(|p| inside(p, &planned.source) || inside(p, &planned.destination))
            })
    }))
}

/// Re-keys the subtree of `state` to logical path `to` of its destination
/// root in `w`'s transaction: each folder's root and logical path, and the
/// form releases before logical paths read. Each folder keeps its id.
pub(super) fn rekey(w: &mut Write<'_>, state: &TreeState, to: &str, at: &Path) -> Result<()> {
    let mut paths = Vec::new();
    for (folder, logical) in &state.folders {
        paths.push((*folder, state.moved(logical, to)?));
    }
    follow(w, state, &paths, at)
}

impl TreeState {
    /// Where logical path `logical` of the subtree goes, the folder given
    /// logical path `to`.
    pub(super) fn moved(&self, logical: &str, to: &str) -> Result<String> {
        let rest = logical
            .strip_prefix(self.from.as_str())
            .context("a folder outside the subtree")?;
        Ok(join(to, rest))
    }
}

/// Moves the subtree of `state` to `paths` of its destination root in `w`'s
/// transaction ([`set_paths`]), and a root moved whole leaves the catalog's
/// roots with it, with its own locations on every computer: nothing is
/// left of it. A folder that becomes a root, its directory at `at` as the
/// disk names it, is added to the catalog's roots there first, with where
/// the other computers find it. Fails, writing nothing that stays, when a
/// folder of it is left behind.
pub(super) fn follow(
    w: &mut Write<'_>,
    state: &TreeState,
    paths: &[(FolderId, String)],
    at: &Path,
) -> Result<()> {
    let root = match &state.new_root {
        Some(new) => {
            let path = super::journal::text(at)?;
            let root: RootId = w.insert_returning_id(
                sql!("INSERT INTO roots(original_path) VALUES(?) RETURNING id"),
                &[&path],
            )?;
            for (computer, location) in &new.elsewhere {
                w.execute(
                    sql!(
                        "INSERT INTO folder_locations(root, relative_path, computer, path)
                         VALUES (?, '', ?, ?)"
                    ),
                    &[&root, computer, &super::journal::text(location)?],
                )?;
            }
            root
        }
        None => state.to_root(),
    };
    set_paths(w, root, paths)?;
    if let Some(root) = state.leaving() {
        let left: Option<FolderId> =
            w.read_optional(sql!("SELECT id FROM folders WHERE root=?"), &[&root])?;
        anyhow::ensure!(left.is_none(), "a folder of the root was left behind");
        w.execute(sql!("DELETE FROM folder_locations WHERE root=?"), &[&root])?;
        w.execute(sql!("DELETE FROM roots WHERE id=?"), &[&root])?;
    }
    Ok(())
}

/// Gives each of `paths`' folders root `root` and its logical path there,
/// in `w`'s transaction, `folder_paths` and the form releases before
/// logical paths read alike.
pub(super) fn set_paths(
    w: &mut Write<'_>,
    root: RootId,
    paths: &[(FolderId, String)],
) -> Result<()> {
    for (folder, new) in paths {
        let native: PathBuf = names(new).collect();
        w.execute(
            sql!(
                "INSERT INTO folder_paths(folder, path) VALUES (?, ?)
                 ON CONFLICT(folder) DO UPDATE SET path=excluded.path"
            ),
            &[folder, new],
        )?;
        w.execute(
            sql!("UPDATE folders SET root=?, relative_path=? WHERE id=?"),
            &[&root, &native.to_string_lossy(), folder],
        )?;
    }
    Ok(())
}

/// Re-keys the subtree of journalled folder `item` in `w`'s transaction, if
/// the evidence allows: its catalog state still holds, and its directory
/// is proven at its destination (the same file object, by the name the
/// disk gave it) and gone from its source. Marks it `done`, or
/// `needs_recovery` with the reason it can't be.
pub(super) fn complete(
    w: &mut Write<'_>,
    computer: &str,
    disk: &dyn Disk,
    item: &Item,
) -> Result<()> {
    let Subject::Tree(state) = &item.subject else {
        anyhow::bail!("not a folder rename");
    };
    let member = item
        .members
        .first()
        .context("the folder operation has no folder")?;
    let reason = match state.check(w, computer)? {
        Some(reason) => Some(reason),
        None => match (member.id, member.destination.as_deref()) {
            (Some(id), Some(at))
                if presence(disk, at, id) == Presence::Here
                    && presence(disk, &member.source, id) == Presence::Absent =>
            {
                // The new name as the disk spells it.
                let name = at
                    .file_name()
                    .and_then(OsStr::to_str)
                    .context("not a name the catalog keeps")?;
                rekey(w, state, &state.to_after(name), at)?;
                None
            }
            _ => Some("the folder isn't where it was moved".into()),
        },
    };
    let state = match reason {
        None => ItemState::Done,
        Some(_) => ItemState::NeedsRecovery,
    };
    journal::set_state(w, item.id, state, reason.as_deref())
}
