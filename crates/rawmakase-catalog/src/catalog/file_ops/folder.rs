//! Making a folder (New Folder Inside): an exclusive `mkdir` below a folder
//! of a root, then the catalog's folder. The path is journalled before the
//! folder is made, and the file object and the name the disk gave it after;
//! the catalog has the folder only once it is proven there. A folder that
//! was already there is never taken for the new one, and one that was made
//! is never deleted: what a crash leaves is added to the catalog when the
//! user asks and it is proven the one made, or kept as it is.
use super::super::db::{Reads, Write, sql};
use super::super::folder_sync::locate_folders;
use super::super::locations::{join, logical_location};
use super::super::sidecar::caseless;
use super::super::{FolderId, RootId};
use super::conflicts::Names;
use super::disk::{Disk, Presence, parent, presence, spelled};
use super::journal::{self, Item, ItemState, Subject};
use super::names::{self, NameProblem};
use super::preconditions::RELOCATED;
use crate::fsops::{EntryKind, FileId, FsError};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// A folder item's journalled state: where the folder goes, and what must
/// still hold of the catalog for it to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::catalog) struct FolderState {
    pub root: RootId,
    /// The parent's logical path, and where it resolved on this computer.
    pub parent: String,
    pub parent_path: PathBuf,
    /// The name asked for.
    pub name: String,
    /// The catalog folder it became, once the catalog has it.
    pub folder: Option<FolderId>,
}

impl FolderState {
    /// Why the folder can't be made or added: its parent resolves elsewhere
    /// now. `None` when it still resolves where it was planned.
    pub(super) fn check(&self, db: &impl Reads, computer: &str) -> Result<Option<&'static str>> {
        let now = logical_location(db, computer, self.root, &self.parent)?;
        Ok((now.as_ref() != Some(&self.parent_path)).then_some(RELOCATED))
    }
}

/// A folder a plan makes.
#[derive(Clone, Debug)]
pub(super) struct NewFolder {
    pub state: FolderState,
    /// Where it is made: below its parent's canonical path.
    pub path: PathBuf,
    /// How the parent compares names.
    pub rules: Names,
}

/// A folder made and in the catalog.
pub(super) struct Made {
    pub folder: FolderId,
    /// Its canonical path, as the disk spells it.
    pub dir: PathBuf,
    /// Where the catalog places it on this computer.
    pub resolved: PathBuf,
}

/// Why `name` can't be a folder's name, on any system the catalog may be
/// used on; `None` when it can.
pub fn folder_name_problem(name: &str) -> Option<&'static str> {
    Some(match names::problem(name)? {
        NameProblem::Empty => "Give the folder a name.",
        NameProblem::Dots => "That name is taken by the system.",
        NameProblem::Separator => "A folder's name can't have / or \\ in it.",
        NameProblem::Control => "A folder's name can't have control characters in it.",
        NameProblem::Windows => {
            "A folder's name can't have : * ? \" < > or | in it, which Windows refuses."
        }
        NameProblem::Trailing => {
            "A folder's name can't end in a dot or a space, which Windows refuses."
        }
        NameProblem::Device => "Windows keeps that name for a device.",
        NameProblem::Long => "That name is too long.",
    })
}

/// The catalog folders that hold logical path `logical` of `root`, or a
/// path below it, as `sidecar::caseless` compares names, offline or
/// missing ones included; and those of any root that resolve to any of
/// `paths` (or below one) on `computer`.
pub(super) fn in_catalog(
    db: &impl Reads,
    computer: &str,
    root: RootId,
    logical: &str,
    paths: &[&Path],
) -> Result<Vec<(FolderId, RootId, String)>> {
    Ok(located_in(db, computer, root, logical, paths)?
        .into_iter()
        .map(|(id, f)| (id, f.root, f.logical))
        .collect())
}

/// [`in_catalog`]'s folders, with where each is.
fn located_in(
    db: &impl Reads,
    computer: &str,
    root: RootId,
    logical: &str,
    paths: &[&Path],
) -> Result<Vec<(FolderId, super::super::folder_sync::Located)>> {
    let key = caseless(OsStr::new(logical));
    let below = |k: &str| k == key || k.starts_with(&format!("{key}/"));
    let targets: Vec<String> = paths.iter().map(|p| caseless(p.as_os_str())).collect();
    let resolves = |p: &Path| {
        let k = caseless(p.as_os_str());
        targets
            .iter()
            .any(|at| k == *at || Path::new(&k).starts_with(at))
    };
    Ok(locate_folders(db, computer)?
        .into_iter()
        .filter(|(_, f)| {
            (f.root == root && below(&caseless(OsStr::new(&f.logical))))
                || f.path.as_deref().is_some_and(resolves)
        })
        .collect())
}

/// What is left of `logical` below `base`, spelled so: empty for `base`
/// itself, `None` for another folder.
fn within<'a>(logical: &'a str, base: &str) -> Option<&'a str> {
    let rest = logical.strip_prefix(base)?;
    match rest.is_empty() {
        true => Some(rest),
        false => rest.strip_prefix('/'),
    }
}

/// Why the catalog keeps a folder missing on disk from being made there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kept {
    /// It has photos in it or below it, which may be elsewhere or on a drive
    /// not attached.
    Photos,
    /// It is another folder: of another root, spelled otherwise, located
    /// elsewhere, or there twice.
    Another,
}

/// Whether the catalog keeps a folder from being made, and why ([`Kept`]).
/// Empty ones, left by photos taken out of the catalog and a folder deleted on
/// disk, don't: made again, the folder is the catalog's own ([`add`]).
pub(super) fn kept(
    db: &impl Reads,
    computer: &str,
    root: RootId,
    logical: &str,
    paths: &[&Path],
) -> Result<Option<Kept>> {
    let there = located_in(db, computer, root, logical, paths)?;
    if there.is_empty() {
        return Ok(None);
    }
    // Where the catalog would have it, built as `locate_folders` builds its
    // paths: `paths` hold the canonical one too, which a root's own needn't be.
    let (parent, leaf) = logical.rsplit_once('/').unwrap_or(("", logical));
    let Some(expected) = logical_location(db, computer, root, parent)?.map(|p| p.join(leaf)) else {
        return Ok(Some(Kept::Another));
    };
    let mut seen = std::collections::HashSet::new();
    let mut photos = false;
    for (id, f) in &there {
        let own = f.root == root
            && seen.insert(f.logical.as_str())
            && within(&f.logical, logical).is_some_and(|rest| {
                let at = (rest.split('/').filter(|n| !n.is_empty()))
                    .fold(expected.clone(), |p, n| p.join(n));
                f.path.as_deref() == Some(at.as_path())
            });
        if !own {
            return Ok(Some(Kept::Another));
        }
        let held: i64 = db.read_one(sql!("SELECT count(*) FROM photos WHERE folder=?"), &[id])?;
        photos |= held > 0;
    }
    Ok(photos.then_some(Kept::Photos))
}

/// The catalog's folder at exactly `logical` of `root`, among `there`, when it
/// is there once and the others are below it.
fn own_among(
    there: &[(FolderId, super::super::folder_sync::Located)],
    root: RootId,
    logical: &str,
) -> std::result::Result<Option<FolderId>, ()> {
    let mut own = None;
    for (id, f) in there {
        match within(&f.logical, logical).filter(|_| f.root == root) {
            Some("") if own.is_none() => own = Some(*id),
            Some(rest) if !rest.is_empty() => {}
            _ => return Err(()),
        }
    }
    Ok(own)
}

/// Why folder `new` can't be made now: a folder or file has its name there
/// on disk (or one the folder takes for it), or the catalog has a folder
/// there with photos ([`kept`]), or a photo of that name there, offline ones included. `None`
/// when it can. Planning asks, and execution again in the transaction that
/// journals the folder before it is made.
pub(super) fn taken(
    db: &impl Reads,
    computer: &str,
    disk: &dyn Disk,
    new: &NewFolder,
) -> Result<Option<String>> {
    let (dir, name) = (parent(&new.path), OsStr::new(&new.state.name));
    let names = disk.list(dir)?;
    let key = new.rules.key(name);
    let on_disk = names.iter().any(|n| n == name || new.rules.key(n) == key)
        || !matches!(disk.entry(&new.path), Err(FsError::NotFound));
    if on_disk {
        return Ok(Some(format!(
            "A folder or file named {} is already there. Add a folder with Add Folder.",
            new.state.name
        )));
    }
    let logical = join(&new.state.parent, &new.state.name);
    let resolved = new.state.parent_path.join(&new.state.name);
    let paths = [new.path.as_path(), &resolved];
    if kept(db, computer, new.state.root, &logical, &paths)?.is_some() {
        return Ok(Some(format!(
            "The catalog has a folder named {} there, though it may be missing.",
            new.state.name
        )));
    }
    // The catalog's folders over the parent, through any root or folder
    // that resolves there: by the directory itself (through a link too), or
    // by its path.
    let located = locate_folders(db, computer)?;
    let at = caseless(dir.as_os_str());
    let mut over = super::plan::Folders::index(&located).over(dir);
    over.extend(
        located
            .iter()
            .filter(|(_, f)| {
                f.path
                    .as_deref()
                    .is_some_and(|p| caseless(p.as_os_str()) == at)
            })
            .map(|(id, _)| *id),
    );
    over.sort();
    over.dedup();
    let wanted = caseless(name);
    for folder in over {
        let filenames: Vec<String> = db.read(
            sql!("SELECT filename FROM photos WHERE folder=?"),
            &[&folder],
        )?;
        if filenames.iter().any(|f| caseless(OsStr::new(f)) == wanted) {
            return Ok(Some(format!(
                "A photo of the catalog is named {} there.",
                new.state.name
            )));
        }
    }
    Ok(None)
}

/// The folder just made at `path`: its file object, and its path as the
/// disk spells its name (which may differ from the name asked for, on a
/// volume that normalises names), from its parent's listing.
pub(super) fn made(disk: &dyn Disk, path: &Path) -> Result<(FileId, PathBuf), FsError> {
    let found = disk.entry(path)?;
    if found.kind != EntryKind::Directory {
        return Err(FsError::Io(std::io::Error::other(
            "what was made is not a folder",
        )));
    }
    Ok((found.id, spelled(disk, path, found.id)?))
}

/// Adds the folder journalled `item` made to the catalog, in `w`'s
/// transaction, if it is proven there (the file object made, by the name
/// the disk gave it) and its parent still resolves where it did. Marks it
/// `done`, or `needs_recovery` with the reason it can't be.
pub(super) fn complete(
    w: &mut Write<'_>,
    computer: &str,
    disk: &dyn Disk,
    item: &Item,
) -> Result<()> {
    let Subject::Folder(state) = &item.subject else {
        anyhow::bail!("not a folder operation");
    };
    let member = item
        .members
        .first()
        .context("the folder operation has no folder")?;
    let added = match state.check(w, computer)? {
        Some(reason) => Err(reason.to_string()),
        None => match (member.id, member.destination.as_deref()) {
            (Some(id), Some(at)) if presence(disk, at, id) == Presence::Here => {
                add(w, computer, disk, state, at)?
            }
            _ => Err("the folder that was made isn't there".into()),
        },
    };
    match added {
        Ok(folder) => {
            let state = FolderState {
                folder: Some(folder),
                ..state.clone()
            };
            journal::set_folder(w, item.id, &state)?;
            journal::set_state(w, item.id, ItemState::Done, None)
        }
        Err(reason) => journal::set_state(w, item.id, ItemState::NeedsRecovery, Some(&reason)),
    }
}

/// The catalog's folder for `at`, made below `state`'s parent: the one it
/// has at exactly that logical path, else a new one. Why not, when the
/// catalog has another folder of that name, or places it elsewhere.
fn add(
    w: &mut Write<'_>,
    computer: &str,
    disk: &dyn Disk,
    state: &FolderState,
    at: &Path,
) -> Result<std::result::Result<FolderId, String>> {
    let name = at
        .file_name()
        .and_then(OsStr::to_str)
        .context("not a name the catalog keeps")?;
    let logical = join(&state.parent, name);
    let resolved = state.parent_path.join(name);
    if logical_location(w, computer, state.root, &logical)?.as_deref() != Some(resolved.as_path()) {
        return Ok(Err(
            "the catalog places a folder of that name elsewhere".into()
        ));
    }
    let same = disk.canonical(at).is_ok_and(|c| {
        c == at && (resolved == at || disk.canonical(&resolved).is_ok_and(|r| r == c))
    });
    if !same {
        return Ok(Err(RELOCATED.to_string()));
    }
    let there = located_in(w, computer, state.root, &logical, &[at, &resolved])?;
    match own_among(&there, state.root, &logical) {
        Ok(None) => Ok(Ok(super::super::ingest::folder_id(
            w, state.root, &logical,
        )?)),
        Ok(Some(folder)) => Ok(Ok(folder)),
        Err(()) => Ok(Err(format!(
            "the catalog has another folder named {name} there"
        ))),
    }
}

/// The catalog's folder for move destination `into`, directory `at`, in
/// `w`'s transaction: the one it has at exactly that logical path (`false`)
/// or, when it has none and no other folder resolves to `at`, a new one
/// (`true`). Why not, when the catalog places the path elsewhere now, or
/// has another folder over that directory.
pub(super) fn arrive(
    w: &mut Write<'_>,
    computer: &str,
    into: &super::preconditions::Arrival,
    at: &Path,
) -> Result<std::result::Result<(FolderId, bool), String>> {
    if logical_location(w, computer, into.root, &into.logical)?.as_ref() != Some(&into.resolved) {
        return Ok(Err("the catalog places that folder elsewhere now".into()));
    }
    let key = caseless(OsStr::new(&into.logical));
    let (resolved, dir) = (
        caseless(into.resolved.as_os_str()),
        caseless(at.as_os_str()),
    );
    let over: Vec<(FolderId, super::super::folder_sync::Located)> = locate_folders(w, computer)?
        .into_iter()
        .filter(|(_, f)| {
            (f.root == into.root && caseless(OsStr::new(&f.logical)) == key)
                || f.path.as_deref().is_some_and(|p| {
                    let p = caseless(p.as_os_str());
                    p == resolved || p == dir
                })
        })
        .collect();
    match over.as_slice() {
        [] => Ok(Ok((
            super::super::ingest::folder_id(w, into.root, &into.logical)?,
            true,
        ))),
        [(folder, f)] if f.root == into.root && f.logical == into.logical => {
            Ok(Ok((*folder, false)))
        }
        _ => Ok(Err("the catalog has another folder there now".into())),
    }
}

/// Makes folder `new` for the run `batch` of `computer`, journalled first,
/// then adds it to the catalog once it is proven there. Returns it when the
/// catalog has it; when it doesn't, the item says why, and nothing is to
/// go into it.
pub(super) fn create(
    catalog: &mut super::super::Catalog,
    (batch, computer): (&str, &str),
    disk: &dyn Disk,
    new: &NewFolder,
    cancel: rawmakase_cancel::Cancel<'_>,
) -> Result<Option<Made>> {
    if cancel.is_cancelled() {
        return Ok(None);
    }
    let dir = parent(&new.path);
    // a. Checked again and journalled, in one transaction: its parent
    // where it was, plainly, and its name free.
    let started = catalog.db.write_immediate(|w| {
        let plain = disk.canonical(dir).is_ok_and(|c| c == dir);
        let linked = new.state.parent_path == dir
            || disk
                .canonical(&new.state.parent_path)
                .is_ok_and(|c| c == dir);
        let reason = match new.state.check(w, computer)? {
            Some(reason) => Some(reason.to_string()),
            None if !plain => Some(format!("{} changed since it was planned", dir.display())),
            None if !linked => Some(RELOCATED.to_string()),
            None => taken(w, computer, disk, new)?,
        };
        let state = match reason {
            None => ItemState::Planned,
            Some(_) => ItemState::NoChange,
        };
        let id = journal::insert_folder(
            w,
            batch,
            computer,
            state,
            &new.state,
            &new.path,
            reason.as_deref(),
        )?;
        Ok(reason.is_none().then_some(id))
    })?;
    let Some(id) = started else {
        return Ok(None);
    };
    let set = |catalog: &mut super::super::Catalog, state: ItemState, error: &str| {
        catalog
            .db
            .write(|w| journal::set_state(w, id, state, Some(error)))
    };
    // b. Made, durable, and which folder it is journalled. A failed
    // `mkdir` made nothing.
    if let Err(e) = disk.create_dir(&new.path) {
        set(catalog, ItemState::NoChange, &e.to_string())?;
        return Ok(None);
    }
    let found = disk.sync_dir(dir).and_then(|()| made(disk, &new.path));
    let journalled = found.map_err(|e| e.to_string()).and_then(|(file, at)| {
        catalog
            .db
            .write(|w| journal::set_created(w, id, file, &at))
            .map_err(|e| format!("{e:#}"))
    });
    if let Err(e) = journalled {
        set(catalog, ItemState::NeedsRecovery, &e)?;
        return Ok(None);
    }
    // c. The catalog's folder, on the evidence.
    let finished = catalog.db.write_immediate(|w| {
        let item = journal::item(w, id)?.context("the journalled item is gone")?;
        complete(w, computer, disk, &item)
    });
    if let Err(e) = finished {
        set(catalog, ItemState::NeedsRecovery, &format!("{e:#}"))?;
        return Ok(None);
    }
    let item = journal::item(&catalog.db, id)?.context("the journalled item is gone")?;
    let (Subject::Folder(state), ItemState::Done) = (&item.subject, item.state) else {
        return Ok(None);
    };
    let made = (
        state.folder,
        item.members.first().and_then(|m| m.destination.clone()),
    );
    let (Some(folder), Some(dir)) = made else {
        return Ok(None);
    };
    let name = dir.file_name().and_then(OsStr::to_str).unwrap_or_default();
    Ok(Some(Made {
        folder,
        resolved: state.parent_path.join(name),
        dir,
    }))
}

/// Why a folder item is still unfinished when no file object was
/// journalled: what is there may not be the folder made.
pub(super) const NOT_PROVEN: &str = "A folder is there that RAWmakase can't tell it made; it stays out of the catalog. Add it with Add Folder if it is yours.";

/// Decides journalled folder `item` (recovery's rule 5): made and proven
/// there, it waits for the user to add it (or is finished, if the catalog
/// has it already); never made, or gone, nothing changed; anything else,
/// such as a folder there whose making wasn't journalled, is never adopted.
pub(super) fn decide(
    w: &mut Write<'_>,
    computer: &str,
    disk: &dyn Disk,
    item: &Item,
) -> Result<()> {
    let Subject::Folder(state) = &item.subject else {
        anyhow::bail!("not a folder operation");
    };
    let member = item
        .members
        .first()
        .context("the folder operation has no folder")?;
    let unfinished = |w: &mut Write<'_>, reason: &str| {
        journal::set_state(w, item.id, ItemState::NeedsRecovery, Some(reason))
    };
    if let Some(reason) = state.check(w, computer)? {
        return unfinished(w, reason);
    }
    match (member.id, member.destination.as_deref()) {
        (Some(id), Some(at)) => match presence(disk, at, id) {
            Presence::Here => {
                let name = at.file_name().and_then(OsStr::to_str).unwrap_or_default();
                let logical = join(&state.parent, name);
                let resolved = state.parent_path.join(name);
                let there = located_in(w, computer, state.root, &logical, &[at, &resolved])?;
                if matches!(own_among(&there, state.root, &logical), Ok(Some(_))) {
                    complete(w, computer, disk, item)
                } else {
                    unfinished(w, "The new folder isn't in the catalog yet.")
                }
            }
            Presence::Absent => journal::set_state(w, item.id, ItemState::NoChange, None),
            Presence::Unknown => unfinished(w, "The folder that was made can't be found."),
        },
        // Made or not, nothing says which folder is the one made.
        _ => {
            let (dir, name) = (parent(&member.source), member.source.file_name());
            let wanted = caseless(name.unwrap_or_default());
            let never_made = disk
                .list(dir)
                .is_ok_and(|names| names.iter().all(|n| caseless(n) != wanted))
                && matches!(disk.entry(&member.source), Err(FsError::NotFound));
            if never_made {
                journal::set_state(w, item.id, ItemState::NoChange, None)
            } else {
                unfinished(w, NOT_PROVEN)
            }
        }
    }
}
