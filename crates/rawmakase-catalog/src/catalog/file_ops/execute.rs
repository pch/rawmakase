//! Executing a confirmed plan, item by item, under the operation lock:
//!
//! a. In one transaction: the item's preconditions, its files and its
//!    destination checked again, and the item journalled with every member
//!    `planned` (or, if something changed, `no_change` with the reason).
//! b. The disk steps, member by member (the photo first, then its
//!    companions), each made durable and journalled before the next. A step
//!    that fails is put back: the item is marked `restoring` first, then its
//!    members already changed are renamed back; it ends `no_change`, or
//!    `needs_recovery` when that fails too.
//! c. In one transaction: the preconditions again, the evidence that the
//!    files are where the rows will say (or gone, with Trash receipts), the
//!    catalog change and `done`. Should that fail, the item is
//!    `needs_recovery` and recovery retries it.
//!
//! Items moved or renamed within their drives go in batches of up to
//! [`BATCH`] (#692): a. for all of them in one transaction; b. round by
//! round, every item's first member, then every second, each round's
//! folders synced once and its steps journalled in one transaction; c. in
//! one transaction, once each item's sidecars are read again from the disk
//! (an item another program's sidecar now goes with is put back). Each
//! item's own steps still come one after another,
//! each durable and journalled before its next, so recovery finds each item
//! as it would after a crash at that point of a run of it alone.
//!
//! Deleting photos permanently (#1273) removes each member in b, each found
//! still the file planned right before; what it removed can't be put back,
//! so a step failing after one leaves the item for the user.
//!
//! A move to another volume copies instead of renaming in b, and puts the
//! originals in the Trash after c (see [`super::copy`]); anything failing
//! before c undoes it.
//!
//! A plan that makes a folder makes it first, as its own item (see
//! [`super::folder`]); its moves go on only once the catalog has it.
//!
//! Folders moved together are each an item of their own, run one after
//! another; one that doesn't move (left unchanged, or for recovery) stops
//! the run, and those after it are not journalled and untouched.
//!
//! Cancelling stops between items (between batches, for those batched),
//! and between the chunks of a copy, whose item is then undone.
use super::super::db::{Reads, Write, sql};
use super::super::folder_sync::locate_folders;
use super::super::{Catalog, PhotoId};
use super::companions::{Listing, is_paired_sidecar};
use super::disk::{Disk, Listed, Presence, Real, gone, parent, presence, spelled, sync_parents};
use super::folder::{self, Made, NewFolder};
use super::journal::{
    self, Item as Journalled, ItemState, Kind, Member, MemberState, OperationId, Subject,
};
use super::merge::{MergeChoice, MergeMove};
use super::plan::{Folders, Item, catalog_photos_in_dir, occupied, paired_context, shared};
use super::proof::Proof;
use super::tree::TreeMove;
use super::{BatchId, Confirmed, FileOpError, Outcome, Trash};
use crate::fsops::{EntryKind, FileId, FsError};
use anyhow::{Context, Result};
use rawmakase_cancel::Cancel;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Executes a confirmed plan in `catalog`, sending its files to `trash`
/// when it trashes them, and stopping between items once `cancel` is set.
/// The outcome is read from the journal at the end, as [`super::outcome`]
/// reads it after anything else happened to the thread.
pub fn execute(
    catalog: &mut Catalog,
    confirmed: Confirmed,
    trash: &dyn Trash,
    cancel: Cancel<'_>,
) -> Result<Outcome, FileOpError> {
    execute_with(catalog, confirmed, trash, cancel, &Real)
}

/// [`execute`] on `disk`.
pub(super) fn execute_with(
    catalog: &mut Catalog,
    Confirmed(mut plan): Confirmed,
    trash: &dyn Trash,
    cancel: Cancel<'_>,
    disk: &dyn Disk,
) -> Result<Outcome, FileOpError> {
    if plan.location != catalog.location || plan.computer != catalog.opener.computer.id {
        return Err(FileOpError::WrongCatalog);
    }
    // Photos an unfinished operation involves are left alone. Remove from
    // Catalog touches no file, so it needs neither the lock nor recovery
    // (and works on a catalog that can't take the lock); it leaves alone the
    // photos of every computer's unfinished items. Anything else takes the
    // lock, and decides what a crash left unfinished first.
    let (_lock, busy): (_, HashSet<PhotoId>) = match plan.kind {
        // Checked in each removal's own transaction, which journalling a
        // disk step waits for (see `Run::remove`).
        Kind::RemoveFromCatalog => (None, HashSet::new()),
        Kind::MovePhotos
        | Kind::TrashPhotos
        | Kind::DeletePhotos
        | Kind::CreateFolder
        | Kind::RenamePhotos
        | Kind::RenameFolder
        | Kind::MoveFolder
        | Kind::MoveRoot
        | Kind::NewRoot
        | Kind::TrashFolder
        | Kind::ImportCopy => {
            let lock = super::lock::acquire(catalog)?;
            super::recover::prune(catalog)?;
            let recovery = super::recover::run(catalog, disk, trash)?;
            let busy = recovery
                .unfinished
                .iter()
                .flat_map(|u| u.photos.iter().copied())
                .collect();
            (Some(lock), busy)
        }
    };
    // Merges are planned again under the lock, every file compared again,
    // and nothing runs unless that plan is the one confirmed. A folder
    // merged with that the catalog has no root for becomes one first: the
    // plan made again merges into that root, and its steps are the ones
    // that run. When it doesn't run, the roots added are taken out again.
    let mut adopted = Vec::new();
    if let (Some(choice), Some(request)) = (plan.merges.choice, plan.merges.request.clone()) {
        let watch = super::merge::Watch {
            cancel,
            hashing: None,
        };
        let Some(added) = super::merge::adopt(catalog, &plan.merges.moves)? else {
            return Err(FileOpError::Destination(MERGE_CHANGED.into()));
        };
        let again = super::plan::plan_as(
            catalog,
            request,
            disk,
            Some(trash),
            plan.batch.clone(),
            watch,
        )
        .map(|mut again| {
            again.choose(Some(choice));
            super::merge::adopted(&mut again.merges.moves, &added);
            again
        });
        match again {
            Ok(again) if again.merge_key() == plan.merge_key() => {
                if !added.is_empty() {
                    plan.merges.moves = again.merges.moves;
                }
                adopted = added;
            }
            again => {
                super::merge::unadopt(catalog, &added, &plan.batch)?;
                again.map(drop)?;
                return Err(FileOpError::Destination(MERGE_CHANGED.into()));
            }
        }
    }
    let batch = plan.batch.clone();
    let run = run_confirmed(catalog, plan, &busy, trash, cancel, disk);
    // A folder made a root that nothing was merged into (Stop, an error, a
    // folder before it left unfinished) is taken out again.
    let unadopted = super::merge::unadopt(catalog, &adopted, &batch);
    let mut outcome = run?;
    if let Err(e) = unadopted {
        outcome.stopped.get_or_insert_with(|| format!("{e:#}"));
    }
    Ok(outcome)
}

/// Runs confirmed `plan`, its merges planned again already, with `busy`
/// the photos an unfinished operation involves.
fn run_confirmed(
    catalog: &mut Catalog,
    plan: super::Plan,
    busy: &HashSet<PhotoId>,
    trash: &dyn Trash,
    cancel: Cancel<'_>,
    disk: &dyn Disk,
) -> Result<Outcome, FileOpError> {
    let computer = catalog.opener.computer.id.clone();
    let folders = Folders::index(&catalog.db.snapshot(|s| locate_folders(s, &computer))?);
    let run = Run {
        batch: &plan.batch.0,
        computer: &computer,
        // A new folder's photos move into it.
        kind: match plan.kind {
            Kind::CreateFolder => Kind::MovePhotos,
            kind => kind,
        },
        folders: &folders,
        trash,
        disk,
    };
    let mut stopped = None;
    let mut items = plan.items;
    if let Some(new) = &plan.create {
        match run.create(catalog, new, cancel) {
            Ok(Some(made)) => rebase(&mut items, &made),
            Ok(None) => items.clear(),
            Err(e) => {
                stopped = Some(format!("{e:#}"));
                items.clear();
            }
        }
    }
    // Folders moved together go one after another; one that doesn't move
    // stays, its own work undone as its item says, and the next one goes.
    let mut go_on = match run.trees(catalog, &plan.trees, busy, cancel) {
        Ok(go_on) => go_on,
        Err(e) => {
            stopped = Some(format!("{e:#}"));
            false
        }
    };
    // Then the folders merged with folders of their names, each whole
    // before the next: its folders, its photos, its duplicates, and itself
    // once emptied.
    if let Some(choice) = plan.merges.choice {
        for merge in &plan.merges.moves {
            if !go_on || cancel.is_cancelled() {
                break;
            }
            go_on = match run.merge(catalog, merge, choice, busy, cancel) {
                Ok(go_on) => go_on,
                Err(e) => {
                    stopped = Some(format!("{e:#}"));
                    false
                }
            };
        }
    }
    if let Some(tree) = &plan.trash_tree {
        let cx = super::tree_trash::Cx {
            batch: run.batch,
            computer: run.computer,
            disk,
            trash,
        };
        let involved = tree.state.photos.iter().any(|p| busy.contains(p));
        if let Err(e) = super::tree_trash::run(&cx, catalog, tree, involved, cancel) {
            stopped = Some(format!("{e:#}"));
        }
    }
    if let Err(e) = run.items(catalog, items, busy, cancel) {
        stopped = Some(format!("{e:#}"));
    }
    let mut outcome = super::outcome(catalog, &plan.batch)?;
    outcome.stopped = stopped;
    Ok(outcome)
}

/// Why a merge confirmed isn't run.
const MERGE_CHANGED: &str =
    "Something in the folders changed since you were asked, so nothing was moved. Try again.";

/// Why a photo an unfinished file operation involves is left alone.
pub(super) const UNFINISHED: &str = "an unfinished file operation involves it";

/// How many items within their drives are moved or renamed together
/// (#692): few enough that Stop and the count in the top bar follow
/// promptly.
pub(super) const BATCH: usize = 100;

/// Points `items`, planned into a folder not yet made, at folder `made`:
/// its id, and the name the disk gave it.
fn rebase(items: &mut [Item], made: &Made) {
    for item in items {
        item.preconditions.to = Some((made.folder, made.resolved.clone()));
        for m in &mut item.members {
            if let Some(name) = m.source.file_name() {
                m.destination = Some(made.dir.join(name));
            }
        }
        if let Some(copy) = &mut item.copy {
            for temp in &mut copy.temps {
                if let Some(name) = temp.file_name() {
                    *temp = made.dir.join(name);
                }
            }
        }
    }
}

/// What every item of a run shares.
#[derive(Clone, Copy)]
struct Run<'a> {
    batch: &'a str,
    computer: &'a str,
    kind: Kind,
    folders: &'a Folders,
    trash: &'a dyn Trash,
    disk: &'a dyn Disk,
}

impl Run<'_> {
    /// Runs photo `items` one after another, those within their drives in
    /// batches, until `cancel` is set. An `Err` is a catalog that can't be
    /// written: what was journalled stands, and the rest is untouched.
    fn items(
        &self,
        catalog: &mut Catalog,
        items: Vec<Item>,
        busy: &HashSet<PhotoId>,
        cancel: Cancel<'_>,
    ) -> Result<()> {
        let mut items = items.into_iter().peekable();
        while let Some(item) = items.next() {
            if cancel.is_cancelled() {
                break;
            }
            if self.batches(&item) {
                let mut batch = vec![item];
                while batch.len() < BATCH
                    && let Some(next) = items.next_if(|i| self.batches(i))
                {
                    batch.push(next);
                }
                self.renames(catalog, &batch, busy)?;
            } else if item.preconditions.rows.iter().any(|r| busy.contains(r)) {
                self.unchanged(catalog, &item, UNFINISHED)?;
            } else {
                match self.kind {
                    Kind::RemoveFromCatalog => self.remove(catalog, &item)?,
                    Kind::MovePhotos
                    | Kind::TrashPhotos
                    | Kind::DeletePhotos
                    | Kind::CreateFolder
                    | Kind::RenamePhotos => self.files(catalog, &item, cancel)?,
                    // A folder rename, move or Trash has no photo items.
                    // Nor does a plan import: imports run as `import` runs them.
                    Kind::RenameFolder
                    | Kind::MoveFolder
                    | Kind::MoveRoot
                    | Kind::NewRoot
                    | Kind::TrashFolder
                    | Kind::ImportCopy => {}
                }
            }
        }
        Ok(())
    }

    /// Moves folders `trees` one after another, until `cancel` is set: one
    /// that doesn't move stays, and the next one goes; one left unfinished,
    /// for recovery to decide, stops them, so nothing else moves beside it
    /// (`false`).
    fn trees(
        &self,
        catalog: &mut Catalog,
        trees: &[TreeMove],
        busy: &HashSet<PhotoId>,
        cancel: Cancel<'_>,
    ) -> Result<bool> {
        for tree in trees {
            if cancel.is_cancelled() {
                break;
            }
            self.tree(catalog, tree, busy, cancel)?;
            // This folder's item, journalled last: read alone, so a run of
            // many folders reads the journal once for each.
            let last = journal::last_of_batch(&catalog.db, self.batch)?;
            let unfinished = last.is_some_and(|item| {
                let outcome = super::recover::outcome_of(&item);
                outcome.folder == Some((tree.state.root, tree.state.from.clone()))
                    && matches!(
                        outcome.result,
                        super::ItemResult::NeedsRecovery(_) | super::ItemResult::Interrupted
                    )
            });
            if unfinished {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Merges folder `merge` into the folder of its name as `choice` says:
    /// the folders in it that move whole, its photos (those whose names
    /// are free there, and with [`super::Collisions::KeepBoth`] the others
    /// under free names), its duplicates to the Trash with
    /// [`super::Duplicates::Trash`] (each while the files there are still the
    /// ones compared), and then the folder itself to the Trash when nothing
    /// but the files the system writes is left in it.
    /// `false` when a folder in it was left unfinished, which stops the run.
    fn merge(
        &self,
        catalog: &mut Catalog,
        merge: &MergeMove,
        choice: MergeChoice,
        busy: &HashSet<PhotoId>,
        cancel: Cancel<'_>,
    ) -> Result<bool> {
        if !self.trees(catalog, &merge.trees, busy, cancel)? {
            return Ok(false);
        }
        let (moves, trash) = merge.chosen(choice);
        let moving = Run {
            kind: Kind::MovePhotos,
            ..*self
        };
        moving.items(catalog, moves.into_iter().cloned().collect(), busy, cancel)?;
        let trashing = Run {
            kind: Kind::TrashPhotos,
            ..*self
        };
        // Each duplicate goes only while the files there are still the ones
        // compared, read again whole: one changed or replaced since keeps it
        // where it is.
        for (item, there) in trash {
            if cancel.is_cancelled() {
                break;
            }
            match there.iter().all(|t| t.still_the_same(self.disk)) {
                true => trashing.items(catalog, vec![item.clone()], busy, cancel)?,
                false => trashing.unchanged(catalog, item, super::merge::THERE_CHANGED)?,
            }
        }
        if cancel.is_cancelled() {
            return Ok(true);
        }
        // Emptied, each folder merged goes to the Trash, those inside it
        // first, as a folder copied to another drive does once copied.
        let cx = super::tree_trash::Cx {
            batch: self.batch,
            computer: self.computer,
            disk: self.disk,
            trash: self.trash,
        };
        for folder in &merge.merged {
            if cancel.is_cancelled() {
                break;
            }
            let emptied = super::tree_trash::plan_emptied(
                catalog,
                self.disk,
                self.trash,
                merge.root,
                folder,
                BatchId(self.batch.to_string()),
            );
            if let Some(tree) = emptied {
                super::tree_trash::run(&cx, catalog, &tree, false, cancel)?;
            }
        }
        Ok(true)
    }

    /// Journals `item` as left unchanged, for `reason`.
    fn unchanged(&self, catalog: &mut Catalog, item: &Item, reason: &str) -> Result<()> {
        catalog.db.write(|w| {
            journal::insert(
                w,
                self.batch,
                self.computer,
                self.kind,
                ItemState::NoChange,
                &item.preconditions,
                &item.members,
                Some(reason),
            )
            .map(drop)
        })
    }

    /// Remove from Catalog: the check, the removal and the journal in one
    /// transaction.
    fn remove(&self, catalog: &mut Catalog, item: &Item) -> Result<()> {
        catalog.db.write_immediate(|w| {
            let mut reason = item.preconditions.check(w, self.computer)?;
            // An unfinished file operation of any computer that involves
            // these photos keeps them: it may still need their rows.
            let involved = journal::unresolved_anywhere(w)?.iter().any(|i| {
                i.photos()
                    .iter()
                    .any(|p| item.preconditions.rows.contains(p))
            });
            if reason.is_none() && involved {
                reason = Some(UNFINISHED);
            }
            if reason.is_none() {
                remove_rows(w, &item.preconditions.rows, Removal::Requested)?;
            }
            let state = match reason {
                None => ItemState::Done,
                Some(_) => ItemState::NoChange,
            };
            journal::insert(
                w,
                self.batch,
                self.computer,
                self.kind,
                state,
                &item.preconditions,
                &[],
                reason,
            )
            .map(drop)
        })
    }

    /// Makes folder `new` as [`folder::create`] does, in this run's batch.
    fn create(
        &self,
        catalog: &mut Catalog,
        new: &NewFolder,
        cancel: Cancel<'_>,
    ) -> Result<Option<Made>> {
        folder::create(catalog, (self.batch, self.computer), self.disk, new, cancel)
    }

    /// Renames folder `tree`'s directory, journalled first, then re-keys
    /// the catalog's folders of its subtree once it is proven there. Left
    /// alone when a photo in it is in `busy`, an unfinished operation.
    fn tree(
        &self,
        catalog: &mut Catalog,
        tree: &TreeMove,
        busy: &HashSet<PhotoId>,
        cancel: Cancel<'_>,
    ) -> Result<()> {
        if cancel.is_cancelled() {
            return Ok(());
        }
        let involved = tree.state.photos.iter().any(|p| busy.contains(p));
        // A folder that becomes a root is journalled as its own kind; one
        // a merge moves whole into a root's folder as a folder move.
        let kind = match (&tree.state.new_root, self.kind) {
            (Some(_), _) => Kind::NewRoot,
            (None, Kind::NewRoot) => Kind::MoveFolder,
            (None, kind) => kind,
        };
        // To another volume, its tree is copied.
        if let Some(copy) = &tree.copy {
            return super::tree_copy::run(
                &self.cx(),
                catalog,
                self.batch,
                kind,
                tree,
                copy,
                involved,
                cancel,
            );
        }
        // a. Checked again and journalled, in one transaction.
        let started = catalog.db.write_immediate(|w| {
            let reason = match tree.state.check(w, self.computer)? {
                Some(reason) => Some(reason),
                None if involved || super::tree::unfinished(w, tree)? => Some(UNFINISHED.into()),
                None => self.tree_changed(tree)?,
            };
            let state = match reason {
                None => ItemState::Planned,
                Some(_) => ItemState::NoChange,
            };
            let id = journal::insert_tree(
                w,
                self.batch,
                self.computer,
                kind,
                state,
                &tree.state,
                (&tree.source, &tree.destination, tree.id),
                reason.as_deref(),
            )?;
            Ok(reason.is_none().then_some(id))
        })?;
        let Some(id) = started else {
            return Ok(());
        };
        // b. The rename, durable, and the name the disk gave it journalled.
        let mut member = Member {
            ordinal: 0,
            source: tree.source.clone(),
            destination: Some(tree.destination.clone()),
            id: Some(tree.id),
            identity: None,
            state: MemberState::Moved,
            receipt: None,
            copy: None,
        };
        // By its name as planned, or the other spelling of the same folder
        // where the drive renames only by the one stored (FAT, #573).
        let renamed = self
            .disk
            .rename(&tree.source, &tree.destination)
            .or_else(
                |e| match super::proof::other_spelling(self.disk, &tree.source) {
                    Some(other) if matches!(e, FsError::NotFound) => {
                        self.disk.rename(&other, &tree.destination)
                    }
                    _ => Err(e),
                },
            );
        if let Err(e) = renamed {
            return self.put_back(catalog, id, &[], &e.to_string());
        }
        let at = sync_parents(self.disk, &tree.source, &tree.destination)
            .and_then(|()| spelled(self.disk, &tree.destination, tree.id));
        let at = match at {
            Ok(at) => at,
            Err(e) => return self.put_back(catalog, id, &[member], &e.to_string()),
        };
        member.destination = Some(at.clone());
        if let Err(e) = catalog.db.write(|w| journal::set_moved(w, id, 0, &at)) {
            return self.put_back(catalog, id, &[member], &format!("{e:#}"));
        }
        // c. The catalog follows, on the evidence.
        let finished = catalog.db.write_immediate(|w| {
            let journalled = journal::item(w, id)?.context("the journalled item is gone")?;
            super::tree::complete(w, self.computer, self.disk, &journalled)
        });
        if let Err(e) = finished {
            let error = format!("{e:#}");
            catalog
                .db
                .write(|w| journal::set_state(w, id, ItemState::NeedsRecovery, Some(&error)))
                .map_err(|again| again.context(error))?;
        }
        Ok(())
    }

    /// Why folder `tree`'s directory is no longer as planned: another file
    /// object, a link or mount point put in on the way, or its destination
    /// taken since.
    fn tree_changed(&self, tree: &TreeMove) -> Result<Option<String>> {
        let same = self
            .disk
            .entry(&tree.source)
            .is_ok_and(|e| e.id == tree.id && e.kind == EntryKind::Directory);
        if !same {
            return Ok(Some(format!(
                "{} changed since it was planned",
                tree.source.display()
            )));
        }
        for dir in [parent(&tree.source), parent(&tree.destination)] {
            let plain = self.disk.canonical(dir).is_ok_and(|c| c == dir)
                && self
                    .disk
                    .entry(dir)
                    .is_ok_and(|e| e.id.volume() == tree.id.volume());
            if !plain {
                return Ok(Some(format!(
                    "{} changed since it was planned",
                    dir.display()
                )));
            }
        }
        super::tree::taken(self.disk, tree)
    }

    /// What copying to another volume needs of the run.
    fn cx(&self) -> super::copy::Cx<'_> {
        super::copy::Cx {
            computer: self.computer,
            folders: self.folders,
            disk: self.disk,
            trash: self.trash,
            reading: &|_| {},
        }
    }

    /// An item that moves or trashes files.
    fn files(&self, catalog: &mut Catalog, item: &Item, cancel: Cancel<'_>) -> Result<()> {
        // a. Checked again and journalled, in one transaction.
        let started = catalog.db.write_immediate(|w| {
            let reason = match item.preconditions.check(w, self.computer)? {
                Some(reason) => Some(reason.to_string()),
                None => self.changed(&mut Listings::new(self.disk), w, item)?,
            };
            let state = match reason {
                None => ItemState::Planned,
                Some(_) => ItemState::NoChange,
            };
            let id = journal::insert(
                w,
                self.batch,
                self.computer,
                self.kind,
                state,
                &item.preconditions,
                &item.members,
                reason.as_deref(),
            )?;
            if let Some(copy) = &item.copy {
                journal::insert_copies(w, id, &copy.temps)?;
            }
            Ok(reason.is_none().then_some(id))
        })?;
        let Some(id) = started else {
            return Ok(());
        };
        if item.copy.is_some() {
            return super::copy::run(&self.cx(), catalog, item, id, cancel);
        }
        if self.kind == Kind::DeletePhotos {
            return self.delete(catalog, item, id);
        }
        // b. Each member's step, durable and journalled before the next. A
        // step that happened counts as changed from then on, whether or not
        // what follows it succeeds.
        let mut changed: Vec<Member> = Vec::new();
        for (ordinal, m) in item.members.iter().enumerate() {
            let (receipt, after) = match (self.kind, &m.destination) {
                (Kind::TrashPhotos, _) => match self.trash.trash(&m.source) {
                    Ok(receipt) => (Some(receipt.location.clone()), receipt.location),
                    Err(e) => return self.put_back(catalog, id, &changed, &e.to_string()),
                },
                (_, Some(to)) => match self.disk.rename_file(&m.source, to) {
                    Ok(()) => (None, to.clone()),
                    Err(e) => {
                        return self.failed(catalog, id, &changed, (&m.source, to), &e.to_string());
                    }
                },
                (_, None) => return self.put_back(catalog, id, &changed, "no destination"),
            };
            let state = match receipt {
                Some(_) => MemberState::Trashed,
                None => MemberState::Moved,
            };
            changed.push(Member {
                ordinal: ordinal as i64,
                source: m.source.clone(),
                destination: m.destination.clone(),
                id: Some(m.id),
                identity: Some(m.identity.clone()),
                state,
                receipt: receipt.clone(),
                copy: None,
            });
            let mut after = after;
            // The Trash keeps its own folders durable, and may not let them be
            // opened (macOS's needs Full Disk Access).
            let synced = match receipt {
                Some(_) => self.disk.sync_dir(parent(&m.source)),
                None => sync_parents(self.disk, &m.source, &after),
            };
            if let Err(e) = synced {
                return self.put_back(catalog, id, &changed, &e.to_string());
            }
            // A name given by the user is journalled as the disk spells it,
            // which a volume that normalises names may not as given.
            if self.kind == Kind::RenamePhotos {
                match spelled(self.disk, &after, m.id) {
                    Ok(at) => after = at,
                    Err(e) => return self.put_back(catalog, id, &changed, &e.to_string()),
                }
                if let Some(last) = changed.last_mut() {
                    last.destination = Some(after.clone());
                }
            }
            let journalled = match self.kind {
                Kind::RenamePhotos => catalog
                    .db
                    .write(|w| journal::set_moved(w, id, ordinal as i64, &after)),
                _ => catalog.db.write(|w| {
                    journal::set_member(w, id, ordinal as i64, state, receipt.as_deref())
                }),
            };
            if let Err(e) = journalled {
                return self.put_back(catalog, id, &changed, &format!("{e:#}"));
            }
        }
        // c. The catalog follows, on the evidence.
        self.finish(catalog, id)
    }

    /// b. for a permanent deletion: each member removed while it is still
    /// the file planned, its folder synced and the step journalled before
    /// the next. Nothing removed can be put back: a step failing before any
    /// removal leaves the item unchanged, and one failing after leaves it
    /// for the user, its rows as they were.
    fn delete(&self, catalog: &mut Catalog, item: &Item, id: OperationId) -> Result<()> {
        let mut deleted: Option<&Path> = None;
        for (ordinal, m) in item.members.iter().enumerate() {
            let names = if ordinal == 0 { item.links } else { 1 };
            let same = self
                .disk
                .entry(&m.source)
                .is_ok_and(|e| e.id == m.id && e.kind == EntryKind::File && e.links == names)
                && self.disk.identity(&m.source).ok().as_ref() == Some(&m.identity);
            let (happened, step) = if !same {
                let error = format!("{} changed since it was planned", m.source.display());
                (false, Err(error))
            } else {
                match self.disk.remove_file(&m.source) {
                    // Once removed, it is gone whatever follows: its folder
                    // synced and the step journalled, as far as they go.
                    Ok(()) => {
                        let synced = self.disk.sync_dir(parent(&m.source));
                        let journalled = catalog.db.write(|w| {
                            journal::set_member(w, id, ordinal as i64, MemberState::Deleted, None)
                        });
                        let step = match (synced, journalled) {
                            (Ok(()), Ok(())) => Ok(()),
                            (Err(e), _) => Err(e.to_string()),
                            (_, Err(e)) => Err(format!("{e:#}")),
                        };
                        (true, step)
                    }
                    // A removal that failed may have happened all the same
                    // (a share dropped after the server removed it): only
                    // one still proven at its source, as it was, didn't.
                    Err(e) => (
                        presence(self.disk, &m.source, m.id) != Presence::Here
                            || self.disk.identity(&m.source).ok().as_ref() != Some(&m.identity),
                        Err(e.to_string()),
                    ),
                }
            };
            if let Err(error) = step {
                let reason = match (deleted, happened) {
                    (None, false) => {
                        return catalog.db.write(|w| {
                            journal::set_state(w, id, ItemState::NoChange, Some(&error))
                        });
                    }
                    (_, true) => format!(
                        "{} may have been deleted, but that couldn't be recorded: {error}",
                        m.source.display()
                    ),
                    (Some(first), false) => format!(
                        "{} was deleted, but {} wasn't: {error}",
                        first.display(),
                        m.source.display()
                    ),
                };
                return catalog
                    .db
                    .write(|w| journal::set_state(w, id, ItemState::NeedsRecovery, Some(&reason)));
            }
            deleted.get_or_insert(&m.source);
        }
        // c. The catalog follows, on the evidence.
        self.finish(catalog, id)
    }

    /// Finishes journalled item `id` in the catalog, on the evidence, in a
    /// transaction of its own; `needs_recovery` when that fails.
    fn finish(&self, catalog: &mut Catalog, id: OperationId) -> Result<()> {
        let finished = catalog.db.write_immediate(|w| {
            let journalled = journal::item(w, id)?.context("the journalled item is gone")?;
            complete(w, self.computer, self.folders, self.disk, &journalled)
        });
        if let Err(e) = finished {
            let error = format!("{e:#}");
            catalog
                .db
                .write(|w| journal::set_state(w, id, ItemState::NeedsRecovery, Some(&error)))
                .map_err(|again| again.context(error))?;
        }
        Ok(())
    }

    /// Whether `item` is moved or renamed within its drive, which a run
    /// does in batches ([`Self::renames`]).
    fn batches(&self, item: &Item) -> bool {
        matches!(self.kind, Kind::MovePhotos | Kind::RenamePhotos) && item.copy.is_none()
    }

    /// Items moved or renamed within their drives, as [`Self::files`] does
    /// each but together (#692), so a batch costs a commit for each of its
    /// steps and a sync of each folder for each round, not each item's:
    ///
    /// a. In one transaction, each item checked again and journalled, the
    ///    `busy` ones left unchanged. Each is checked as if the items before
    ///    it had moved: their new names are in their folders' listings, and
    ///    taken. Its own transaction fails: nothing is journalled.
    /// b. Round by round: every item's first member renamed, every folder
    ///    of those renames synced once, then all of them journalled in one
    ///    transaction; then every second member, and so on. Each item's
    ///    members are so renamed, made durable and journalled one after
    ///    another, in its order, as [`Self::files`] does, whatever a crash
    ///    interrupts; only other items' steps come in between, whose files
    ///    are others. An item whose step, sync or journal fails is put back
    ///    on its own.
    ///
    /// Then each item's sidecars are read again from the disk
    /// ([`Self::settled`]), as another program may have written one since
    /// a.: an item that would now read another file's, or that left one of
    /// its own behind, is put back.
    /// c. In one transaction, every item finished on the evidence; when
    ///    that fails, each in a transaction of its own, as [`Self::files`].
    fn renames(
        &self,
        catalog: &mut Catalog,
        items: &[Item],
        busy: &HashSet<PhotoId>,
    ) -> Result<()> {
        // a. Checked again and journalled, in one transaction.
        let mut listings = Listings::new(self.disk);
        let started = catalog.db.write_immediate(|w| {
            self.folders
                .caching(|| self.start(w, &mut listings, items, busy))
        })?;
        let mut going = started;
        // b. Round by round, each round's folders synced once and its steps
        // journalled together.
        let rounds = going.iter().map(|g| g.item.members.len()).max();
        for ordinal in 0..rounds.unwrap_or(0) {
            let mut stepped = Vec::new();
            let mut left = Vec::new();
            for mut g in going {
                let Some(m) = g.item.members.get(ordinal) else {
                    left.push(g);
                    continue;
                };
                let renamed = match &m.destination {
                    Some(to) => self
                        .disk
                        .rename_file(&m.source, to)
                        .map_err(|e| e.to_string()),
                    None => Err("no destination".to_string()),
                };
                if let Err(e) = renamed {
                    match &m.destination {
                        Some(to) => self.failed(catalog, g.id, &g.changed, (&m.source, to), &e)?,
                        None => self.put_back(catalog, g.id, &g.changed, &e)?,
                    }
                    continue;
                }
                g.changed.push(Member {
                    ordinal: ordinal as i64,
                    source: m.source.clone(),
                    destination: m.destination.clone(),
                    id: Some(m.id),
                    identity: Some(m.identity.clone()),
                    state: MemberState::Moved,
                    receipt: None,
                    copy: None,
                });
                stepped.push(g);
            }
            // Each folder of the round's renames synced once, so the
            // journal moves past a step only once it is durable.
            let dirs = |m: &Member| -> [PathBuf; 2] {
                [
                    parent(&m.source).to_path_buf(),
                    m.after().map_or(Path::new(""), parent).to_path_buf(),
                ]
            };
            let mut synced: Vec<(PathBuf, Option<String>)> = Vec::new();
            for m in stepped.iter().filter_map(|g: &Going| g.changed.last()) {
                for dir in dirs(m) {
                    if !synced.iter().any(|(d, _)| *d == dir) {
                        let result = self.disk.sync_dir(&dir).err().map(|e| e.to_string());
                        synced.push((dir, result));
                    }
                }
            }
            let failed = |m: &Member| {
                dirs(m).iter().find_map(|dir| {
                    synced
                        .iter()
                        .find(|(d, _)| d == dir)
                        .and_then(|(_, e)| e.clone())
                })
            };
            // A name given by the user is journalled as the disk spells it,
            // read once the round is durable.
            let mut spelling: HashMap<PathBuf, Result<Listing, String>> = HashMap::new();
            let mut journalling = Vec::new();
            for mut g in stepped {
                let Some(m) = g.changed.last_mut() else {
                    continue;
                };
                if let Some(e) = failed(m) {
                    self.put_back(catalog, g.id, &g.changed, &e)?;
                    continue;
                }
                if self.kind == Kind::RenamePhotos {
                    let at = m.after().map(Path::to_path_buf).unwrap_or_default();
                    match spelled_among(self.disk, &mut spelling, &at, g.item.members[ordinal].id) {
                        Ok(at) => m.destination = Some(at),
                        Err(e) => {
                            self.put_back(catalog, g.id, &g.changed, &e)?;
                            continue;
                        }
                    }
                }
                journalling.push(g);
            }
            let journalled = catalog.db.write(|w| {
                for g in &journalling {
                    let Some(m) = g.changed.last() else { continue };
                    match (self.kind, &m.destination) {
                        (Kind::RenamePhotos, Some(at)) => {
                            journal::set_moved(w, g.id, m.ordinal, at)?
                        }
                        _ => journal::set_member(w, g.id, m.ordinal, MemberState::Moved, None)?,
                    }
                }
                Ok(())
            });
            if let Err(e) = journalled {
                // Each is put back, whichever fails to be.
                let error = format!("{e:#}");
                let mut failed = Ok(());
                for g in &journalling {
                    let back = self.put_back(catalog, g.id, &g.changed, &error);
                    failed = failed.and(back);
                }
                failed?;
                journalling.clear();
            }
            // In the order they were journalled, as they are finished.
            going = left;
            going.extend(journalling);
            going.sort_by_key(|g| g.id);
        }
        // Each item's sidecars as they are now that every round is done,
        // read again from the disk: the items were checked before any of the
        // batch's renames, so another program's sidecar written meanwhile
        // would go unseen. One that another file's sidecar now goes with, or
        // that left one of its own behind, is put back before the catalog
        // follows.
        let mut listings = Listings::new(self.disk);
        let mut settled: Vec<Going<'_>> = Vec::new();
        let mut remaining: std::collections::VecDeque<Going<'_>> = going.into();
        while let Some(g) = remaining.pop_front() {
            let mut going_masters: HashSet<PhotoId> = HashSet::new();
            let mut going_paired_by_dir: HashMap<PathBuf, Vec<OsString>> = HashMap::new();
            for other in settled.iter().chain(remaining.iter()) {
                going_masters.insert(other.item.preconditions.master);
                if let Some(photo_m) = other.changed.first()
                    && let Some(dest) = photo_m.destination.as_deref()
                    && let Some(photo_name) = dest.file_name()
                {
                    let dir = parent(dest).to_path_buf();
                    let here = parent(dest) == parent(&photo_m.source);
                    let entry = going_paired_by_dir.entry(dir).or_default();
                    for m in &other.changed[1..] {
                        if let Some(n) = m.destination.as_deref().and_then(Path::file_name)
                            && is_paired_sidecar(photo_name, n)
                        {
                            entry.push(n.to_os_string());
                        }
                    }
                    if here {
                        for k in &other.item.kept {
                            if let Some(n) = k.file_name()
                                && is_paired_sidecar(photo_name, n)
                            {
                                entry.push(n.to_os_string());
                            }
                        }
                    }
                }
            }
            match self.settled(
                &catalog.db,
                &mut listings,
                g.item,
                &g.changed,
                &going_masters,
                &going_paired_by_dir,
            )? {
                None => settled.push(g),
                Some(why) => {
                    self.put_back(catalog, g.id, &g.changed, &why)?;
                    listings = Listings::new(self.disk);
                }
            }
        }
        let going = settled;
        // c. The catalog follows, on the evidence: all together, or each on
        // its own when that fails.
        let ids: Vec<OperationId> = going.iter().map(|g| g.id).collect();
        let listed = Listed::new(self.disk);
        let together = catalog.db.write_immediate(|w| {
            self.folders.caching(|| {
                for id in &ids {
                    let journalled =
                        journal::item(w, *id)?.context("the journalled item is gone")?;
                    complete(w, self.computer, self.folders, &listed, &journalled)?;
                }
                Ok(())
            })
        });
        if together.is_err() {
            for id in ids {
                self.finish(catalog, id)?;
            }
        }
        Ok(())
    }

    /// Why `item`, its members renamed as `changed`, can't stay so, read
    /// from `listings`, listed after its batch's renames: at its
    /// destination, another file there reads a sidecar it brought, or its
    /// photo reads one it didn't bring; at its source, a sidecar its photo
    /// alone read is left behind.
    fn settled(
        &self,
        db: &impl Reads,
        listings: &mut Listings<'_>,
        item: &Item,
        changed: &[Member],
        going_masters: &HashSet<PhotoId>,
        going_paired_by_dir: &HashMap<PathBuf, Vec<OsString>>,
    ) -> Result<Option<String>> {
        let (Some(photo), Some(planned)) = (changed.first(), item.members.first()) else {
            return Ok(None);
        };
        let Some(to) = photo.destination.as_deref() else {
            return Ok(None);
        };
        let disk = listings.disk;
        let pre = &item.preconditions;
        // Names as the listings hold them: as the plan took them where the
        // drive lists them decomposed (#573).
        let usable = |dir: &Path, name: &OsStr, by: Proof| match by {
            Proof::Names => super::proof::usable(disk, dir, name),
            Proof::Ids => name.to_os_string(),
        };
        let (dir, here) = (parent(to), parent(to) == parent(&photo.source));
        let new = usable(dir, to.file_name().unwrap_or_default(), pre.proofs.copies);
        let kept: Vec<&OsStr> = item.kept.iter().filter_map(|k| k.file_name()).collect();
        let carried: Vec<OsString> = changed[1..]
            .iter()
            .filter_map(|m| m.destination.as_deref()?.file_name())
            .chain(kept.iter().copied().filter(|_| here))
            .map(|n| usable(dir, n, pre.proofs.copies))
            .collect();
        let dest_folder = pre.to.as_ref().map(|(f, _)| *f);
        let mut exclude: Vec<PhotoId> = going_masters.iter().copied().collect();
        exclude.push(pre.master);
        let mut paired_ctx = paired_context(db, self.folders, dest_folder, dir, &exclude)?;
        if let Some(other_paired) = going_paired_by_dir.get(dir) {
            for s in other_paired {
                paired_ctx.insert_filename(&usable(dir, s, pre.proofs.copies));
            }
        }
        let there = listings.get(dir, pre.proofs.copies)?;
        let paired_carried: Vec<OsString> = carried
            .iter()
            .filter(|c| is_paired_sidecar(&new, c))
            .cloned()
            .collect();
        if let Some(other) =
            there.arrival_conflict(&new, &carried, &paired_carried, &|_| false, &paired_ctx)
        {
            return Ok(Some(format!(
                "{} there would share a sidecar with it now",
                other.to_string_lossy()
            )));
        }
        let from = parent(&planned.source);
        let old = planned.source.file_name().unwrap_or_default();
        let same_file =
            |a: &OsStr, b: &OsStr| match (disk.entry(&from.join(a)), disk.entry(&from.join(b))) {
                (Ok(a), Ok(b)) => a.id == b.id,
                _ => false,
            };
        // What stays at the source by the plan: the companions a rename keeps
        // as they are, and, renamed in place, those it brought.
        let stays: Vec<OsString> = kept
            .iter()
            .map(|&k| OsString::from(k))
            .chain(carried.iter().filter(|_| here).cloned())
            .collect();
        let catalog_photos = if item.sidecars.is_empty() {
            HashSet::new()
        } else {
            catalog_photos_in_dir(db, self.folders, from)?
        };
        let left = listings
            .get(from, pre.proofs.originals)?
            .companions(old, &item.sidecars, &catalog_photos, &same_file)
            .carried
            .into_iter()
            .filter(|n| {
                disk.entry(&from.join(n))
                    .is_ok_and(|e| e.kind == EntryKind::File && e.links == 1)
            })
            .find(|n| !stays.contains(n));
        Ok(left.map(|_| "its sidecars changed since it was planned".into()))
    }

    /// Step a. of [`Self::renames`], in `w`'s transaction: `items` checked
    /// again, each as if those before it had moved, and journalled. Returns
    /// those to go on.
    fn start<'i>(
        &self,
        w: &mut Write<'_>,
        listings: &mut Listings<'_>,
        items: &'i [Item],
        busy: &HashSet<PhotoId>,
    ) -> Result<Vec<Going<'i>>> {
        let mut started = Vec::new();
        // The names the items before take, by folder.
        let mut taken: HashSet<(&Path, String)> = HashSet::new();
        for item in items {
            let reason = if item.preconditions.rows.iter().any(|r| busy.contains(r)) {
                Some(UNFINISHED.to_string())
            } else {
                match item.preconditions.check(w, self.computer)? {
                    Some(reason) => Some(reason.to_string()),
                    None => match self.changed(listings, w, item)? {
                        Some(reason) => Some(reason),
                        None => item
                            .members
                            .iter()
                            .filter_map(|m| m.destination.as_deref())
                            .find(|to| taken.contains(&key(to)))
                            .map(|to| {
                                format!(
                                    "a photo of the catalog is named {} there now",
                                    to.file_name().unwrap_or_default().to_string_lossy()
                                )
                            }),
                    },
                }
            };
            let state = match reason {
                None => ItemState::Planned,
                Some(_) => ItemState::NoChange,
            };
            let id = journal::insert(
                w,
                self.batch,
                self.computer,
                self.kind,
                state,
                &item.preconditions,
                &item.members,
                reason.as_deref(),
            )?;
            if reason.is_some() {
                continue;
            }
            let photo_dest_name = item
                .members
                .first()
                .and_then(|m| m.destination.as_deref()?.file_name())
                .map(OsStr::to_os_string);
            for (idx, m) in item.members.iter().enumerate() {
                if let Some(to) = &m.destination {
                    listings.renaming(&m.source, to);
                    taken.insert(key(to));
                    if idx > 0
                        && let Some(photo_name) = &photo_dest_name
                        && let Some(name) = to.file_name()
                        && is_paired_sidecar(photo_name, name)
                    {
                        listings.add_arriving_paired(parent(to), name);
                    }
                }
            }
            if let Some(photo_name) = &photo_dest_name
                && let Some(dest_dir) = item
                    .members
                    .first()
                    .and_then(|m| m.destination.as_deref().map(parent))
            {
                for k in &item.kept {
                    if let Some(name) = k.file_name()
                        && is_paired_sidecar(photo_name, name)
                    {
                        listings.add_arriving_paired(dest_dir, name);
                    }
                }
            }
            started.push(Going {
                id,
                item,
                changed: Vec::new(),
            });
        }
        Ok(started)
    }

    /// Why `item`'s files are no longer as planned, read just before it is
    /// journalled: a file changed or gone, another photo over the same
    /// file, or the destination taken since.
    fn changed(
        &self,
        listings: &mut Listings<'_>,
        w: &Write<'_>,
        item: &Item,
    ) -> Result<Option<String>> {
        let disk = listings.disk;
        let pre = &item.preconditions;
        for (i, m) in item.members.iter().enumerate() {
            // As many names as planned: the photo's file may have others
            // when it goes to the Trash (#1027), and one more since may be
            // another catalog photo's; its companions have one.
            let names = if i == 0 { item.links } else { 1 };
            let same = match disk.entry(&m.source) {
                Ok(e) => e.id == m.id && e.kind == EntryKind::File && e.links == names,
                Err(_) => false,
            };
            if !same || disk.identity(&m.source).ok().as_ref() != Some(&m.identity) {
                return Ok(Some(format!(
                    "{} changed since it was planned",
                    m.source.display()
                )));
            }
        }
        let Some((photo, companions)) = item.members.split_first() else {
            return Ok(None);
        };
        // Its folders are still plainly what was planned: each canonical
        // (no link put in on the way since) and on the file's volume (no
        // mount point), or, copied, on the destination's.
        for m in &item.members {
            let there = item.copy.as_ref().map_or(m.id.volume(), |c| c.volume);
            let dirs = [
                Some((parent(&m.source), m.id.volume())),
                m.destination.as_deref().map(|d| (parent(d), there)),
            ];
            for (dir, volume) in dirs.into_iter().flatten() {
                let plain = disk.canonical(dir).is_ok_and(|c| c == dir)
                    && disk.entry(dir).is_ok_and(|e| e.id.volume() == volume);
                if !plain {
                    return Ok(Some(format!(
                        "{} changed since it was planned",
                        dir.display()
                    )));
                }
            }
        }
        let filename = photo.source.file_name().unwrap_or_default();
        if shared(
            w,
            self.folders,
            parent(&photo.source),
            filename,
            Some(photo.id),
            &pre.rows,
        )? {
            return Ok(Some(
                "another photo in the catalog is the same file now".into(),
            ));
        }
        // Its companions are still its alone: those it carries, and those
        // a rename keeps as they are.
        let mut planned: Vec<OsString> = companions
            .iter()
            .map(|m| m.source.as_path())
            .chain(item.kept.iter().map(PathBuf::as_path))
            .filter_map(|p| p.file_name().map(OsString::from))
            .collect();
        planned.sort();
        // Those it carries, as the plan chose them: a companion with another
        // name elsewhere stays.
        let dir = parent(&photo.source);
        let same_file =
            |a: &OsStr, b: &OsStr| match (disk.entry(&dir.join(a)), disk.entry(&dir.join(b))) {
                (Ok(a), Ok(b)) => a.id == b.id,
                _ => false,
            };
        let catalog_photos = if item.sidecars.is_empty() {
            HashSet::new()
        } else {
            catalog_photos_in_dir(w, self.folders, dir)?
        };
        let mut carried: Vec<OsString> = listings
            .get(dir, pre.proofs.originals)?
            .companions(filename, &item.sidecars, &catalog_photos, &same_file)
            .carried
            .into_iter()
            .filter(|n| {
                disk.entry(&dir.join(n))
                    .is_ok_and(|e| e.kind == EntryKind::File && e.links == 1)
            })
            .collect();
        carried.sort();
        if carried != planned {
            return Ok(Some("its sidecars changed since it was planned".into()));
        }
        let goes = pre.to.is_some() || pre.into.is_some();
        if let (true, Some(dir)) = (goes, photo.destination.as_deref().map(parent)) {
            let to = pre.to.as_ref().map(|(to, _)| *to);
            let mut paired_ctx = paired_context(w, self.folders, to, dir, &[pre.master])?;
            for s in listings.arriving_paired(dir) {
                paired_ctx.insert_filename(s);
            }
            let names = listings.get(dir, pre.proofs.copies)?;
            // A rename stays in its folder, where its own names are its own.
            let here = dir == parent(&photo.source);
            let own: Vec<&OsStr> = match here {
                true => item
                    .members
                    .iter()
                    .map(|m| m.source.as_path())
                    .chain(item.kept.iter().map(PathBuf::as_path))
                    .filter_map(std::path::Path::file_name)
                    .collect(),
                false => Vec::new(),
            };
            let arriving: Vec<OsString> = item
                .members
                .iter()
                .filter_map(|m| m.destination.as_deref()?.file_name().map(OsString::from))
                .collect();
            let Some((new, carried)) = arriving.split_first() else {
                return Ok(None);
            };
            // Companions a rename keeps as they are go with it too.
            let carried: Vec<OsString> = carried
                .iter()
                .cloned()
                .chain(
                    item.kept
                        .iter()
                        .filter_map(|k| k.file_name().map(OsString::from)),
                )
                .collect();
            // Its names there as they will be: but for its own, and with
            // what arrives.
            let listed = names.names().len();
            for name in &arriving {
                names.push(name.clone());
            }
            let projected: &Listing = names;
            let paired_carried: Vec<OsString> = carried
                .iter()
                .filter(|c| is_paired_sidecar(new, c))
                .cloned()
                .collect();
            let conflict = projected.arrival_conflict(
                new,
                &carried,
                &paired_carried,
                &|i| i < listed && own.contains(&projected.names()[i].as_os_str()),
                &paired_ctx,
            );
            names.truncate(listed);
            if let Some(other) = conflict {
                return Ok(Some(format!(
                    "{} there would share a sidecar with it now",
                    other.to_string_lossy()
                )));
            }
            for m in &item.members {
                let Some(name) = m.destination.as_deref().and_then(|d| d.file_name()) else {
                    continue;
                };
                let mine = |n: &OsStr| here && m.source.file_name() == Some(n);
                // Any name it takes for this one is alike by `caseless`.
                let listed = names
                    .alike(name)
                    .any(|n| !mine(n) && (n == name || item.rules.key(n) == item.rules.key(name)));
                let found = match disk.entry(&dir.join(name)) {
                    Err(FsError::NotFound) => false,
                    Ok(e) => !(here && e.id == m.id),
                    Err(_) => true,
                };
                if listed || found {
                    return Ok(Some(format!("{} is there now", name.to_string_lossy())));
                }
            }
            for m in &item.members {
                let Some(name) = m.destination.as_deref().and_then(|d| d.file_name()) else {
                    continue;
                };
                if occupied(w, self.folders, to, dir, name, &pre.rows)? {
                    return Ok(Some(format!(
                        "a photo of the catalog is named {} there now",
                        name.to_string_lossy()
                    )));
                }
            }
            // Its partial copies' names are free.
            for temp in item.copy.iter().flat_map(|c| &c.temps) {
                let listed = temp
                    .file_name()
                    .is_some_and(|t| names.alike(t).any(|n| n == t));
                if listed || !matches!(disk.entry(temp), Err(FsError::NotFound)) {
                    return Ok(Some(format!("{} is there now", temp.display())));
                }
            }
        }
        Ok(None)
    }

    /// Puts back the item whose rename of a file (`failed`, from and to)
    /// failed. A placeholder that rename may have left (ntfs-3g,
    /// [`Disk::settle_rename`]) is removed first; while it can't be, or the
    /// file isn't found where it was (its drive gone, say), the item stays
    /// being put back, for recovery to settle it.
    fn failed(
        &self,
        catalog: &mut Catalog,
        id: OperationId,
        changed: &[Member],
        failed: (&Path, &Path),
        error: &str,
    ) -> Result<()> {
        if self.disk.settle_rename(failed.0, failed.1).is_ok() && self.disk.entry(failed.0).is_ok()
        {
            return self.put_back(catalog, id, changed, error);
        }
        catalog
            .db
            .write(|w| journal::set_state(w, id, ItemState::Restoring, Some(error)))?;
        let _ = restore(catalog, self.disk, id, changed)?;
        catalog.db.write(|w| {
            journal::set_state(w, id, ItemState::Restoring, Some(super::recover::NOT_BACK))
        })
    }

    /// After step `error` failed: puts the members already `changed` back
    /// where they were, the decision journalled first.
    fn put_back(
        &self,
        catalog: &mut Catalog,
        id: OperationId,
        changed: &[Member],
        error: &str,
    ) -> Result<()> {
        // Decided before any disk step: from here on it is never completed.
        catalog
            .db
            .write(|w| journal::set_state(w, id, ItemState::Restoring, Some(error)))?;
        // One that can't be put back stays being put back, for recovery.
        if restore(catalog, self.disk, id, changed)? {
            catalog
                .db
                .write(|w| journal::set_state(w, id, ItemState::NoChange, None))
        } else {
            catalog.db.write(|w| {
                journal::set_state(w, id, ItemState::Restoring, Some(super::recover::NOT_BACK))
            })
        }
    }
}

/// The folders an item's checks read ([`Run::changed`]), each listed and
/// indexed once: for one item, or for a batch, whose later items' checks
/// see its earlier ones' renames ([`Self::renaming`]), as they would one by
/// one.
struct Listings<'d> {
    disk: &'d dyn Disk,
    /// By folder, and whether its names are proven by name (#573).
    read: HashMap<(PathBuf, bool), Listing>,
    /// The renames so far, in order, which a folder listed after them
    /// reads too.
    renames: Vec<(PathBuf, PathBuf)>,
    /// Paired sidecars arriving from earlier items in the batch, by folder.
    arriving_paired: HashMap<PathBuf, Vec<OsString>>,
}

impl<'d> Listings<'d> {
    fn new(disk: &'d dyn Disk) -> Self {
        Self {
            disk,
            read: HashMap::new(),
            renames: Vec::new(),
            arriving_paired: HashMap::new(),
        }
    }

    fn add_arriving_paired(&mut self, dir: &Path, name: &OsStr) {
        self.arriving_paired
            .entry(dir.to_path_buf())
            .or_default()
            .push(name.to_os_string());
    }

    fn arriving_paired(&self, dir: &Path) -> &[OsString] {
        self.arriving_paired.get(dir).map_or(&[], Vec::as_slice)
    }

    /// Folder `dir`'s names, as a step proven `by` uses them: as listed,
    /// or as the plan took them where the drive lists them decomposed
    /// (#573).
    fn get(&mut self, dir: &Path, by: Proof) -> Result<&mut Listing> {
        let Self {
            disk,
            read,
            renames,
            arriving_paired: _,
        } = self;
        let listing = match read.entry((dir.to_path_buf(), by == Proof::Names)) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let names = disk.list(dir).map_err(anyhow::Error::from)?;
                let names = match by {
                    Proof::Names => names
                        .iter()
                        .map(|n| super::proof::usable(*disk, dir, n))
                        .collect(),
                    Proof::Ids => names,
                };
                let mut listing = Listing::new(names);
                for (from, to) in renames.iter() {
                    rename_in(&mut listing, dir, from, to);
                }
                e.insert(listing)
            }
        };
        Ok(listing)
    }

    /// Lists `from`'s and `to`'s folders as they will be once `from` is
    /// renamed to `to`, which it isn't yet.
    fn renaming(&mut self, from: &Path, to: &Path) {
        for ((dir, _), listing) in &mut self.read {
            rename_in(listing, dir, from, to);
        }
        self.renames.push((from.to_path_buf(), to.to_path_buf()));
    }
}

/// `listing`, of folder `dir`, once `from` is renamed to `to`.
fn rename_in(listing: &mut Listing, dir: &Path, from: &Path, to: &Path) {
    if let (true, Some(name)) = (parent(from) == dir, from.file_name()) {
        listing.remove(name);
    }
    if let (true, Some(name)) = (parent(to) == dir, to.file_name()) {
        listing.push(name.to_os_string());
    }
}

/// [`spelled`], its folder's listing read and indexed once in `listings`,
/// so a round's renames into one folder don't fold every name there for
/// each.
fn spelled_among(
    disk: &dyn Disk,
    listings: &mut HashMap<PathBuf, Result<Listing, String>>,
    path: &Path,
    id: FileId,
) -> std::result::Result<PathBuf, String> {
    let dir = parent(path);
    let listing = listings
        .entry(dir.to_path_buf())
        .or_insert_with(|| disk.list(dir).map(Listing::new).map_err(|e| e.to_string()))
        .as_ref()
        .map_err(String::clone)?;
    let mut spelled = listing
        .alike(path.file_name().unwrap_or_default())
        .filter(|n| disk.entry(&dir.join(n)).is_ok_and(|e| e.id == id));
    match (spelled.next(), spelled.next()) {
        (Some(name), None) => Ok(dir.join(name)),
        _ => Err("its name in its folder can't be told".into()),
    }
}

/// An item of [`Run::renames`] journalled, and its members renamed so far.
struct Going<'i> {
    id: OperationId,
    item: &'i Item,
    changed: Vec<Member>,
}

/// A destination's folder and caseless name, as the catalog tells names
/// apart.
fn key(path: &Path) -> (&Path, String) {
    let name = super::super::sidecar::caseless(path.file_name().unwrap_or_default());
    (parent(path), name)
}

/// Renames each of `members` back from where its step put it to its
/// source, newest first, each journalled `restored`. Only a member proven
/// there (the same file object, by its exact name) is renamed. Returns
/// whether every one is back.
pub(super) fn restore(
    catalog: &mut Catalog,
    disk: &dyn Disk,
    id: OperationId,
    members: &[Member],
) -> Result<bool> {
    for m in members.iter().rev() {
        let (Some(at), Some(file)) = (m.after(), m.id) else {
            return Ok(false);
        };
        if presence(disk, at, file) != Presence::Here {
            return Ok(false);
        }
        // A Trash's receipt is put back as it was taken; a rename by a
        // placeholder where it was made by one.
        let back = match m.receipt {
            Some(_) => disk.rename(at, &m.source),
            None => disk.rename_file(at, &m.source),
        };
        if back.is_err() {
            return Ok(false);
        }
        let synced = match m.receipt {
            Some(_) => disk.sync_dir(parent(&m.source)),
            None => sync_parents(disk, at, &m.source),
        };
        if synced.is_err() {
            return Ok(false);
        }
        catalog
            .db
            .write(|w| journal::set_member(w, id, m.ordinal, MemberState::Restored, None))?;
    }
    Ok(true)
}

/// Proof that a trashed or deleted item's files are gone: each member has
/// a Trash receipt, or was journalled deleted, and its source no longer has
/// it. Made only by [`Self::of`], and the only thing that lets
/// [`remove_rows`] remove rows for a Trash or a deletion.
pub(super) struct DeletionEvidence(());

impl DeletionEvidence {
    pub(super) fn of(disk: &dyn Disk, members: &[Member]) -> Option<Self> {
        let gone = members.iter().all(|m| match m.state {
            MemberState::Trashed => {
                m.receipt.is_some() && m.id.is_some_and(|id| gone(disk, &m.source, id))
            }
            MemberState::Deleted => deleted_gone(disk, m),
            _ => false,
        });
        (gone && !members.is_empty()).then_some(Self(()))
    }
}

/// Whether deleted member `m` is gone from its source: by its file object,
/// or, on a drive names prove files on (an SMB share, FAT, exFAT), whose
/// file objects are numbered anew when it is mounted again, by its name.
pub(super) fn deleted_gone(disk: &dyn Disk, m: &Member) -> bool {
    m.id.is_some_and(|id| gone(disk, &m.source, id)) || super::proof::gone(disk, &m.source)
}

/// Why rows may leave the catalog.
pub(super) enum Removal {
    /// The user asked for Remove from Catalog.
    Requested,
    /// Their file went to the Trash, or was deleted permanently.
    Trashed(DeletionEvidence),
}

/// Removes photos `rows` with everything of theirs. Takes the reason they
/// may go, so rows of a trashed photo can't go without [`DeletionEvidence`].
pub(super) fn remove_rows(w: &mut Write<'_>, rows: &[PhotoId], _why: Removal) -> Result<()> {
    for id in rows {
        super::super::copies::delete_photo(w, *id)?;
    }
    Ok(())
}

/// Finishes journalled `item` in the catalog, in `w`'s transaction, if the
/// evidence allows: its preconditions still hold, and its files are proven
/// where the rows will say (moved: each at its destination and gone from
/// its source; trashed: [`DeletionEvidence`]). Marks it `done`, or
/// `needs_recovery` with the reason it can't be.
pub(super) fn complete(
    w: &mut Write<'_>,
    computer: &str,
    folders: &Folders,
    disk: &dyn Disk,
    item: &Journalled,
) -> Result<()> {
    let pre = match &item.subject {
        Subject::Photos(pre) => pre,
        Subject::Folder(_) => return folder::complete(w, computer, disk, item),
        Subject::Tree(_) => return super::tree::complete(w, computer, disk, item),
        // Completed only by their own modules: a folder's Trash by
        // `tree_trash`, from its receipt read before the transaction, and an
        // import by `import`.
        Subject::TrashTree(_) | Subject::Import(_) => {
            return journal::set_state(
                w,
                item.id,
                ItemState::NeedsRecovery,
                Some("not a photo operation"),
            );
        }
    };
    let shared_now = match item.members.first() {
        Some(photo) => shared(
            w,
            folders,
            parent(&photo.source),
            photo.source.file_name().unwrap_or_default(),
            photo.id,
            &pre.rows,
        )?,
        None => false,
    };
    let reason: Option<String> = match pre.check(w, computer)? {
        Some(reason) => Some(reason.into()),
        None if shared_now => Some("another photo in the catalog is the same file now".into()),
        None => match item.kind {
            Kind::RemoveFromCatalog => {
                remove_rows(w, &pre.rows, Removal::Requested)?;
                None
            }
            Kind::TrashPhotos => match DeletionEvidence::of(disk, &item.members) {
                Some(evidence) => {
                    remove_rows(w, &pre.rows, Removal::Trashed(evidence))?;
                    None
                }
                None => Some("it may be in the Trash".into()),
            },
            Kind::DeletePhotos => match DeletionEvidence::of(disk, &item.members) {
                Some(evidence) => {
                    remove_rows(w, &pre.rows, Removal::Trashed(evidence))?;
                    None
                }
                None => Some("not all of its files were deleted".into()),
            },
            Kind::MovePhotos | Kind::RenamePhotos => moved(w, computer, folders, disk, pre, item)?,
            Kind::CreateFolder
            | Kind::RenameFolder
            | Kind::MoveFolder
            | Kind::MoveRoot
            | Kind::NewRoot
            | Kind::TrashFolder
            | Kind::ImportCopy => Some("not a photo operation".into()),
        },
    };
    let state = match reason {
        None => ItemState::Done,
        Some(_) => ItemState::NeedsRecovery,
    };
    journal::set_state(w, item.id, state, reason.as_deref())
}

/// Moves a moved item's rows to its folder, when every member is proven at
/// its destination and gone from its source, and no other photo of the
/// catalog has taken the name there. Why not, otherwise.
fn moved(
    w: &mut Write<'_>,
    computer: &str,
    folders: &Folders,
    disk: &dyn Disk,
    pre: &super::preconditions::Preconditions,
    item: &Journalled,
) -> Result<Option<String>> {
    if pre.to.is_none() && pre.into.is_none() {
        return Ok(Some("it has no destination".into()));
    }
    let to = pre.to.as_ref().map(|(to, _)| *to);
    let proven = item
        .members
        .iter()
        .all(|m| match (m.id, m.destination.as_deref()) {
            (Some(id), Some(at)) => {
                presence(disk, at, id) == Presence::Here
                    && presence(disk, &m.source, id) == Presence::Absent
            }
            _ => false,
        });
    if !proven {
        return Ok(Some("its files aren't all where they were moved".into()));
    }
    let Some(photo) = item.members.first().and_then(|m| m.destination.as_deref()) else {
        return Ok(Some("it has no files".into()));
    };
    let filename = photo.file_name().unwrap_or_default();
    let dest_dir = parent(photo);
    for m in &item.members {
        let Some(name) = m.destination.as_deref().and_then(Path::file_name) else {
            continue;
        };
        if occupied(w, folders, to, dest_dir, name, &pre.rows)? {
            return Ok(Some(format!(
                "a photo of the catalog is named {} there now",
                name.to_string_lossy()
            )));
        }
    }
    let name = filename.to_str().context("not a name the catalog keeps")?;
    let to = match arrive(w, computer, item.id, pre, dest_dir)? {
        Ok(to) => to,
        Err(why) => return Ok(Some(why)),
    };
    crate::catalog::stacks::leave_folder(w, pre.master, to)?;
    w.execute(
        sql!("UPDATE photos SET folder=?, filename=? WHERE id=? OR master_id=?"),
        &[&to, &name, &pre.master, &pre.master],
    )?;
    sync_moved_sidecars(w, disk, item.kind, pre, item, dest_dir, name)?;
    folders.refresh(w, pre.master)?;
    Ok(None)
}

/// Replaces `pre.master`'s `photo_sidecars` rows after a move or rename with
/// only the paired sidecar extensions actually carried in `item.members[1..]`
/// (using destination extension casing), plus for `RenamePhotos` any
/// `pre.kept_sidecars` verified present on disk with unchanged name.
pub(super) fn sync_moved_sidecars(
    w: &mut Write<'_>,
    disk: &dyn Disk,
    kind: Kind,
    pre: &super::preconditions::Preconditions,
    item: &Journalled,
    dest_dir: &Path,
    master_filename: &str,
) -> Result<()> {
    let master_os = OsStr::new(master_filename);
    let mut kept_exts: Vec<String> = Vec::new();
    for m in item.members.iter().skip(1) {
        let Some(dest_name) = m.destination.as_deref().and_then(Path::file_name) else {
            continue;
        };
        if is_paired_sidecar(master_os, dest_name)
            && let Some(text) = dest_name.to_str()
            && let Some((_, ext)) = super::super::paired_sidecars::stem_and_ext(text)
        {
            kept_exts.push(ext.to_string());
        }
    }
    if kind == Kind::RenamePhotos {
        for ext in &pre.kept_sidecars {
            if let Some(expected) =
                super::super::paired_sidecars::sidecar_filename(master_filename, ext)
            {
                match disk.entry(&dest_dir.join(&expected)) {
                    Ok(e) if e.kind == EntryKind::File => kept_exts.push(ext.clone()),
                    Ok(_) | Err(FsError::NotFound) => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
    }
    super::super::paired_sidecars::replace_exts(w, pre.master, master_filename, &kept_exts)
}

/// The catalog folder move item `id`'s rows go to, in `w`'s transaction:
/// the one planned, or, for a directory the catalog had no folder for, the
/// one it has there now or adds (recorded in the item's journalled
/// preconditions, with whether it added it). Called only once every other
/// check of the change passed, so a folder is never added for rows that
/// don't follow. Why not, otherwise.
pub(super) fn arrive(
    w: &mut Write<'_>,
    computer: &str,
    id: OperationId,
    pre: &super::preconditions::Preconditions,
    dir: &std::path::Path,
) -> Result<std::result::Result<crate::catalog::FolderId, String>> {
    if let Some((to, _)) = &pre.to {
        return Ok(Ok(*to));
    }
    let Some(into) = &pre.into else {
        return Ok(Err("it has no destination".into()));
    };
    let (to, added) = match folder::arrive(w, computer, into, dir)? {
        Ok(found) => found,
        Err(why) => return Ok(Err(why)),
    };
    let mut now = pre.clone();
    now.to = Some((to, into.resolved.clone()));
    if let Some(into) = &mut now.into {
        into.added = added;
    }
    journal::set_preconditions(w, id, &now)?;
    Ok(Ok(to))
}
