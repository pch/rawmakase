//! Moving several folders in one run: each folder journalled as its own
//! item, as one folder's move is, under one hold of the lock; the set
//! checked whole before anything moves; a folder that can't go stays, at
//! the plan or when its turn comes, and the others go; and what a fault at
//! any step of any folder leaves.
use super::copy_tests::{Far, far_as, put_back};
use super::recover_tests::{before, check};
use super::tests::{
    Call, FakeTrash, Fault, Faulty, Fx, NoTrash, Op, bytes, crashes, fixture, results,
};
use super::tree_copy_tests::{partials, tree_of};
use super::*;
use crate::catalog::{Catalog, RootId};
use crate::fsops;
use anyhow::Result;
use rawmakase_cancel::Cancel;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Day folders below `2023/` of the fixture's root (as a Lightroom
/// catalog's folders are), one with a sidecar, and a second root
/// `elsewhere/` beside it holding a photo of its own.
fn days() -> (Fx, RootId, PathBuf) {
    let mut fx = fixture(&[
        "2023/d1/a.NEF",
        "2023/d1/a.xmp",
        "2023/d2/b.NEF",
        "2023/d2/sub/c.NEF",
        "2023/d3/d.NEF",
        "2022/d1/x.NEF",
    ]);
    let other = fx.dir.path().canonicalize().unwrap().join("elsewhere");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("e.NEF"), bytes("e.NEF")).unwrap();
    fx.cat.add_folder(&other).unwrap();
    let mine = fx.root_id();
    let id = fx
        .cat
        .roots()
        .unwrap()
        .into_iter()
        .map(|(id, _, _)| id)
        .find(|id| *id != mine)
        .unwrap();
    (fx, id, other)
}

/// Moves the fixture root's `folders` into logical folder `parent` of
/// `to_root`.
fn several(fx: &Fx, folders: &[&str], to_root: RootId, parent: &str) -> FileOp {
    FileOp::MoveFolders {
        folders: folders
            .iter()
            .map(|f| (fx.root_id(), (*f).to_string()))
            .collect(),
        to_root,
        parent: parent.into(),
    }
}

/// The plan's refusal, as the user reads it.
fn refusal(fx: &Fx, op: FileOp) -> String {
    match plan(&fx.cat, op) {
        Err(FileOpError::Destination(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

/// Catalog folder `folder`'s root and logical path.
fn place(fx: &Fx, folder: FolderId) -> (RootId, String) {
    fx.cat
        .db_for_tests()
        .query_row(
            "SELECT f.root, p.path FROM folders f
             JOIN folder_paths p ON p.folder=f.id WHERE f.id=?1",
            [folder.0],
            |r| Ok((RootId(r.get(0)?), r.get(1)?)),
        )
        .unwrap()
}

/// The kinds of the items journalled for `batch`, in order.
fn kinds(fx: &Fx, batch: &BatchId) -> Vec<String> {
    let db = fx.cat.db_for_tests();
    let mut q = db
        .prepare("SELECT kind FROM file_operations WHERE batch=?1 ORDER BY id")
        .unwrap();
    q.query_map([batch.to_string()], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn several_folders_move_into_another_root_on_their_drive_in_one_run() -> Result<()> {
    let (mut fx, other, there) = days();
    let mine = fx.root_id();
    let (a, c) = (fx.photo("2023/d1/a.NEF"), fx.photo("2023/d2/sub/c.NEF"));
    let (d1, d2, sub, d3) = (
        fx.folder("2023/d1"),
        fx.folder("2023/d2"),
        fx.folder("2023/d2/sub"),
        fx.folder("2023/d3"),
    );
    let (dir1, file_a) = (
        fsops::entry(&fx.root.join("2023/d1"))?.id,
        fsops::entry(&fx.root.join("2023/d1/a.NEF"))?.id,
    );
    let op = several(&fx, &["2023/d1", "2023/d2"], other, "");
    let plan = fx.plan(op);
    assert_eq!(plan.steps(), 2);
    assert_eq!(plan.summary().photos, 3);
    assert_eq!(plan.summary().folder, None);
    assert_eq!(plan.summary().folders, ["d1", "d2"]);
    let batch = plan.batch().clone();
    let outcome = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &NoTrash,
        Cancel::NEVER,
        &Faulty::default(),
    )?;
    assert_eq!(
        results(&outcome),
        [ItemResult::FolderMoved, ItemResult::FolderMoved]
    );
    let moved: Vec<_> = outcome.items.iter().map(|i| i.folder.clone()).collect();
    assert_eq!(
        moved,
        [
            Some((mine, "2023/d1".to_string())),
            Some((mine, "2023/d2".to_string()))
        ]
    );
    // Each folder its own item, as one folder's move journals it.
    assert_eq!(kinds(&fx, &batch), ["move_folder", "move_folder"]);
    // One rename each: the same folders and files there.
    assert_eq!(fsops::entry(&there.join("d1"))?.id, dir1);
    assert_eq!(fsops::entry(&there.join("d1/a.NEF"))?.id, file_a);
    assert!(there.join("d1/a.xmp").is_file());
    assert!(there.join("d2/sub/c.NEF").is_file());
    assert!(!fx.root.join("2023/d1").exists());
    assert!(!fx.root.join("2023/d2").exists());
    assert_eq!(place(&fx, d1), (other, "d1".into()));
    assert_eq!(place(&fx, d2), (other, "d2".into()));
    assert_eq!(place(&fx, sub), (other, "d2/sub".into()));
    let rows = fx.rows();
    assert_eq!(
        rows[&a],
        there.join("d1/a.NEF").to_string_lossy().replace('\\', "/")
    );
    assert_eq!(
        rows[&c],
        there
            .join("d2/sub/c.NEF")
            .to_string_lossy()
            .replace('\\', "/")
    );
    // The one not chosen, and the folder of the same name elsewhere, stay.
    assert_eq!(place(&fx, d3), (mine, "2023/d3".into()));
    assert!(fx.root.join("2023/d3/d.NEF").is_file());
    assert!(fx.root.join("2022/d1/x.NEF").is_file());
    Ok(())
}

#[test]
fn several_folders_move_within_their_root() -> Result<()> {
    let (mut fx, ..) = days();
    let mine = fx.root_id();
    let d3 = fx.folder("2023/d3");
    let outcome = fx.run(
        several(&fx, &["2023/d3", "2022/d1"], mine, ""),
        &NoTrash,
        &Faulty::default(),
    );
    assert_eq!(
        results(&outcome),
        [ItemResult::FolderMoved, ItemResult::FolderMoved]
    );
    assert!(fx.root.join("d3/d.NEF").is_file());
    assert!(fx.root.join("d1/x.NEF").is_file());
    assert_eq!(place(&fx, d3), (mine, "d3".into()));
    Ok(())
}

#[test]
fn the_whole_set_is_checked_before_anything_moves() -> Result<()> {
    let (fx, other, _) = days();
    let mine = fx.root_id();
    let was = fx.files();
    // A folder and one inside it: Lightroom-like, neither is guessed at.
    let why = refusal(&fx, several(&fx, &["2023/d2", "2023/d2/sub"], other, ""));
    assert!(why.contains("“sub” is inside “d2”"), "{why}");
    let why = refusal(&fx, several(&fx, &["2023/d1", "2023"], other, ""));
    assert!(why.contains("“d1” is inside “2023”"), "{why}");
    // Into one of them, or a folder in one: that one stays, and says why.
    let plan = fx.plan(several(&fx, &["2023/d1", "2023/d2"], mine, "2023/d2/sub"));
    assert_eq!(plan.summary().folders, ["d1"]);
    let [(name, why)] = &plan.summary().stays[..] else {
        panic!("{:?}", plan.summary())
    };
    assert!(name == "d2" && why.contains("into itself"), "{why}");
    // Already where they would go.
    let why = refusal(&fx, several(&fx, &["2023/d1", "2023/d2"], mine, "2023"));
    assert!(why.contains("in that folder already"), "{why}");
    // A destination that is gone refuses them all.
    let why = refusal(&fx, several(&fx, &["2023/d1", "2023/d2"], mine, "d9"));
    assert!(why.contains("destination"), "{why}");
    // A root folder moves on its own.
    let set = FileOp::MoveFolders {
        folders: vec![(mine, "2023/d1".into()), (other, String::new())],
        to_root: mine,
        parent: "2022".into(),
    };
    assert!(refusal(&fx, set).contains("root folder"));
    // None at all.
    assert!(!refusal(&fx, several(&fx, &[], other, "")).is_empty());
    assert_eq!(fx.files(), was, "nothing moved");
    Ok(())
}

#[test]
fn a_folder_that_can_t_go_stays_and_the_others_are_planned() -> Result<()> {
    let (mut fx, other, there) = days();
    let mine = fx.root_id();
    let stays = |fx: &Fx, op| {
        let plan = fx.plan(op);
        let moving = plan.summary().folders.clone();
        (moving, plan.summary().stays.clone())
    };
    // Two of the same name: the first goes.
    let (moving, stayed) = stays(&fx, several(&fx, &["2023/d1", "2022/d1"], other, ""));
    assert_eq!(moving, ["d1"]);
    let [(name, why)] = &stayed[..] else {
        panic!("{stayed:?}")
    };
    assert_eq!(name, "d1");
    assert!(why.contains("named d1 too"), "{why}");
    // One whose name a file takes there stays, by its name and why.
    std::fs::write(there.join("d2"), b"a file")?;
    let (moving, stayed) = stays(&fx, several(&fx, &["2023/d1", "2023/d2"], other, ""));
    assert_eq!(moving, ["d1"]);
    assert_eq!(stayed.len(), 1);
    assert_eq!(stayed[0].0, "d2");
    assert!(stayed[0].1.contains("already there"), "{stayed:?}");
    std::fs::remove_file(there.join("d2"))?;
    // One no longer in the catalog.
    let (moving, stayed) = stays(&fx, several(&fx, &["2023/d1", "d9"], mine, ""));
    assert_eq!(moving, ["d1"]);
    assert_eq!(stayed[0].0, "d9");
    // One with a folder located on its own, which one folder's move
    // refuses too.
    let sub = fx.folder("2023/d2/sub");
    fx.cat.relink_folder(sub, &fx.root.join("2023/d2/sub"))?;
    let (moving, stayed) = stays(&fx, several(&fx, &["2023/d1", "2023/d2"], other, ""));
    assert_eq!(moving, ["d1"]);
    assert!(stayed[0].1.contains("located on its own"), "{stayed:?}");
    // The one that can go moves; the other stays as it was.
    let outcome = fx.run(
        several(&fx, &["2023/d1", "2023/d2"], other, ""),
        &NoTrash,
        &Faulty::default(),
    );
    assert_eq!(results(&outcome), [ItemResult::FolderMoved]);
    assert!(there.join("d1/a.NEF").is_file());
    assert!(fx.root.join("2023/d2/b.NEF").is_file());
    Ok(())
}

#[test]
fn the_same_folder_chosen_twice_moves_once() -> Result<()> {
    let (mut fx, other, there) = days();
    let outcome = fx.run(
        several(&fx, &["2023/d1", "2023/d1", "2023/d3"], other, ""),
        &NoTrash,
        &Faulty::default(),
    );
    assert_eq!(
        results(&outcome),
        [ItemResult::FolderMoved, ItemResult::FolderMoved]
    );
    assert!(there.join("d1/a.NEF").is_file() && there.join("d3/d.NEF").is_file());
    Ok(())
}

#[test]
fn a_folder_that_doesn_t_move_when_its_turn_comes_stays_and_the_rest_go() -> Result<()> {
    let (mut fx, other, there) = days();
    let mine = fx.root_id();
    let (d1, d2, d3) = (
        fx.folder("2023/d1"),
        fx.folder("2023/d2"),
        fx.folder("2023/d3"),
    );
    let plan = fx.plan(several(&fx, &["2023/d1", "2023/d2", "2023/d3"], other, ""));
    // The second's name is taken there once it is planned.
    std::fs::create_dir(there.join("d2"))?;
    std::fs::write(there.join("d2/theirs.txt"), b"theirs")?;
    let outcome = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &NoTrash,
        Cancel::NEVER,
        &Faulty::default(),
    )?;
    let [
        ItemResult::FolderMoved,
        ItemResult::Unchanged(Some(why)),
        ItemResult::FolderMoved,
    ] = &results(&outcome)[..]
    else {
        panic!("{outcome:?}")
    };
    assert!(why.contains("already there"), "{why}");
    assert_eq!(outcome.items[1].folder, Some((mine, "2023/d2".into())));
    assert!(outcome.stopped.is_none());
    assert_eq!(place(&fx, d1), (other, "d1".into()));
    assert_eq!(place(&fx, d2), (mine, "2023/d2".into()));
    assert_eq!(place(&fx, d3), (other, "d3".into()));
    assert!(fx.root.join("2023/d2/b.NEF").is_file());
    assert!(there.join("d3/d.NEF").is_file());
    assert_eq!(std::fs::read(there.join("d2/theirs.txt"))?, b"theirs");
    Ok(())
}

#[test]
fn stop_stops_between_folders() -> Result<()> {
    let (mut fx, other, there) = days();
    let stop = Rc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = stop.clone();
    let disk = Faulty {
        watch: Some(Box::new(move |call: &Call| {
            if matches!(call, Call::Rename(..)) {
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        })),
        ..Faulty::default()
    };
    let plan = fx.plan(several(&fx, &["2023/d1", "2023/d2", "2023/d3"], other, ""));
    let outcome = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &NoTrash,
        Cancel::new(&stop),
        &disk,
    )?;
    // The folder under way finishes; the others aren't begun.
    assert_eq!(results(&outcome), [ItemResult::FolderMoved]);
    assert!(there.join("d1").is_dir());
    assert!(fx.root.join("2023/d2").is_dir() && fx.root.join("2023/d3").is_dir());
    Ok(())
}

#[test]
fn the_lock_is_held_from_the_first_folder_to_the_last() -> Result<()> {
    let (mut fx, other, _) = days();
    // Another window, as far as the lock goes.
    let w = Catalog::open(&fx.catalog)?;
    let busy = Rc::new(RefCell::new(Vec::new()));
    let seen = busy.clone();
    let disk = Faulty {
        watch: Some(Box::new(move |call: &Call| {
            if matches!(call, Call::Rename(..)) {
                let taken = matches!(lock::acquire(&w), Err(FileOpError::Busy));
                seen.borrow_mut().push(taken);
            }
        })),
        ..Faulty::default()
    };
    let outcome = fx.run(
        several(&fx, &["2023/d1", "2023/d2", "2023/d3"], other, ""),
        &NoTrash,
        &disk,
    );
    assert_eq!(outcome.items.len(), 3);
    assert_eq!(*busy.borrow(), [true, true, true]);
    Ok(())
}

/// Plans `op`, runs it on `disk` (which may crash), restarts and recovers.
fn scenario(fx: &mut Fx, op: FileOp, disk: &Faulty) -> (BatchId, Recovery) {
    let plan = fx.plan(op);
    let batch = plan.batch().clone();
    crashes(|| {
        drop(
            execute::execute_with(&mut fx.cat, plan.confirm(), &NoTrash, Cancel::NEVER, disk)
                .unwrap(),
        );
    });
    fx.reopen();
    let recovery = fx.recover(&disk::Real);
    (batch, recovery)
}

/// Where each of the three day folders is: moved (`Some(true)`), not
/// (`Some(false)`), each on disk at exactly one place and the catalog
/// saying it is there or listing it unfinished.
fn where_they_are(
    fx: &Fx,
    folders: &[FolderId],
    there: &Path,
    recovery: &Recovery,
    case: &str,
) -> Vec<bool> {
    ["d1", "d2", "d3"]
        .iter()
        .zip(folders)
        .map(|(name, folder)| {
            let (old, new) = (fx.root.join("2023").join(name), there.join(name));
            assert!(old.is_dir() != new.is_dir(), "{case}: {name} in two places");
            let (_, logical) = place(fx, *folder);
            let moved = logical == *name;
            if moved != new.is_dir() {
                assert!(!recovery.unfinished.is_empty(), "{case}: {name} unreported");
            }
            new.is_dir()
        })
        .collect()
}

#[test]
fn every_fault_at_every_step_of_any_folder_of_several_ends_proven() {
    let (mut clean, other, _) = days();
    let counting = Faulty::default();
    let op = several(&clean, &["2023/d1", "2023/d2", "2023/d3"], other, "");
    let _ = clean.run(op, &NoTrash, &counting);
    // One rename for each folder, and both its parents synced.
    let steps = [(Op::Rename, 3, 1), (Op::Sync, 6, 2)];
    assert_eq!(counting.count(Op::Rename), 3);
    assert_eq!(counting.count(Op::Sync), 6);
    let mut runs = 0;
    for (at, count, per) in steps {
        for nth in 0..count {
            for fault in [Fault::Fail, Fault::CrashBefore, Fault::CrashAfter] {
                let case = format!("{at:?} {nth} {fault:?}");
                let (mut fx, other, there) = days();
                let folders = [
                    fx.folder("2023/d1"),
                    fx.folder("2023/d2"),
                    fx.folder("2023/d3"),
                ];
                let was = before(&fx);
                let disk = Faulty::at(at, nth, fault);
                let op = several(&fx, &["2023/d1", "2023/d2", "2023/d3"], other, "");
                let (batch, recovery) = scenario(&mut fx, op, &disk);
                check(&fx, &was, &recovery, &batch);
                let at_fault = nth / per;
                let moved = where_they_are(&fx, &folders, &there, &recovery, &case);
                for (i, moved) in moved.iter().enumerate() {
                    // Those before the fault moved. After a failure the
                    // run goes on with the next; after a crash those after
                    // it are untouched.
                    if i < at_fault || (i > at_fault && fault == Fault::Fail) {
                        assert!(moved, "{case}: folder {i} not moved");
                    }
                    if i > at_fault && fault != Fault::Fail {
                        assert!(!moved, "{case}: folder {i} moved after the crash");
                    }
                }
                for u in &recovery.unfinished {
                    let back =
                        resolve(&mut fx.cat, u.operation, Resolution::PutBack, &NoTrash).unwrap();
                    assert!(
                        matches!(back.result, ItemResult::Unchanged(_)),
                        "{case}: {back:?}"
                    );
                }
                check(&fx, &was, &Recovery::default(), &batch);
                where_they_are(&fx, &folders, &there, &Recovery::default(), &case);
                runs += 1;
            }
        }
    }
    assert_eq!(runs, 27);
}

/// The fixture's `d1/`, `d2/` and `far/`, a catalog folder on "another
/// drive".
fn to_another_drive() -> Fx {
    fixture(&["d1/a.NEF", "d1/a.xmp", "d2/b.NEF", "d2/.hidden", "far/"])
}

#[test]
fn several_folders_move_to_another_drive_each_by_a_verified_copy() -> Result<()> {
    let mut fx = to_another_drive();
    let (a, b) = (fx.photo("d1/a.NEF"), fx.photo("d2/b.NEF"));
    let disk = far_as(&fx, Far::Ids);
    let trash = FakeTrash::new(&fx);
    let plan = fx.plan_on(several(&fx, &["d1", "d2"], fx.root_id(), "far"), &disk)?;
    let across = plan.summary().across.clone().expect("it copies");
    assert_eq!(across.files, 4);
    assert_eq!(plan.summary().folders_across, 2);
    let outcome = execute::execute_with(&mut fx.cat, plan.confirm(), &trash, Cancel::NEVER, &disk)?;
    assert_eq!(
        results(&outcome),
        [ItemResult::FolderMoved, ItemResult::FolderMoved]
    );
    let rows = fx.rows();
    assert_eq!(rows[&a], "far/d1/a.NEF");
    assert_eq!(rows[&b], "far/d2/b.NEF");
    assert!(fx.root.join("far/d2/.hidden").is_file());
    assert!(!fx.root.join("d1").exists() && !fx.root.join("d2").exists());
    Ok(())
}

#[test]
fn several_folders_that_fit_there_one_by_one_but_not_together_are_refused() -> Result<()> {
    let fx = to_another_drive();
    let one = (bytes("d1/a.NEF").len() + bytes("d1/a.xmp").len()) as u64;
    let two = (bytes("d2/b.NEF").len() + bytes("d2/.hidden").len()) as u64;
    let disk = Faulty {
        space: Some(plan::SPARE + one.max(two) + 1),
        ..far_as(&fx, Far::Ids)
    };
    for alone in ["d1", "d2"] {
        assert!(
            fx.plan_on(several(&fx, &[alone], fx.root_id(), "far"), &disk)
                .is_ok()
        );
    }
    match fx.plan_on(several(&fx, &["d1", "d2"], fx.root_id(), "far"), &disk) {
        Err(FileOpError::NoSpace { needed, .. }) => assert_eq!(needed, one + two),
        other => panic!("{other:?}"),
    }
    Ok(())
}

/// Two folders, a hidden file in one, and `far/` on "another drive".
fn small_copies() -> Fx {
    fixture(&["d1/a.NEF", "d1/.hidden", "d2/b.NEF", "far/"])
}

/// Plans moving `d1/` and `d2/` to `far/` on `disk` and runs it there
/// (which may crash), then restarts and recovers.
fn copy_scenario(fx: &mut Fx, trash: &FakeTrash, disk: &Faulty) -> (BatchId, Recovery) {
    let plan = fx
        .plan_on(several(fx, &["d1", "d2"], fx.root_id(), "far"), disk)
        .unwrap();
    let batch = plan.batch().clone();
    crashes(|| {
        drop(
            execute::execute_with(&mut fx.cat, plan.confirm(), trash, Cancel::NEVER, disk).unwrap(),
        );
    });
    fx.reopen();
    let recovery = fx.recover_with(&far_as(fx, Far::Ids), trash);
    (batch, recovery)
}

/// Each folder as the outcome of `batch` says: copied whole there, or
/// whole where it was with nothing of it there, or still to be decided;
/// and never the second moved unless the first was.
fn each_where_it_says(
    fx: &Fx,
    trees: &[BTreeMap<String, Option<Vec<u8>>>],
    batch: &BatchId,
    what: &str,
) {
    let outcome = super::outcome(&fx.cat, batch).unwrap();
    let mut undecided = false;
    let mut results = Vec::new();
    for (name, tree) in ["d1", "d2"].iter().zip(trees) {
        let item = outcome
            .items
            .iter()
            .find(|i| i.folder == Some((fx.root_id(), (*name).to_string())));
        let (here, there) = (fx.root.join(name), fx.root.join("far").join(name));
        match item.map(|i| (&i.result, i.originals_kept.is_empty())) {
            Some((ItemResult::FolderMoved, all_gone)) => {
                assert_eq!(&tree_of(&there), tree, "{what}: {name}");
                if all_gone {
                    assert!(!here.exists(), "{what}: {name}");
                }
            }
            None | Some((ItemResult::Unchanged(_), _)) => {
                assert_eq!(&tree_of(&here), tree, "{what}: {name}");
                assert!(!there.exists(), "{what}: {name}");
            }
            Some((ItemResult::NeedsRecovery(_), _)) => undecided = true,
            Some((other, _)) => panic!("{what}: {name}: {other:?}"),
        }
        results.push(item.map(|i| i.result.clone()));
    }
    // After a failure the next folder goes; beside an unfinished one, it
    // isn't begun.
    if let [Some(first), Some(_)] = &results[..] {
        assert!(
            matches!(first, ItemResult::FolderMoved | ItemResult::Unchanged(_)),
            "{what}: begun beside an unfinished one: {first:?}"
        );
    }
    if !undecided {
        assert!(partials(fx).is_empty(), "{what}: {:?}", partials(fx));
    }
}

#[test]
fn every_fault_at_every_step_of_several_folders_copied_to_another_drive_ends_proven() {
    let mut clean = small_copies();
    let counting = far_as(&clean, Far::Ids);
    let trash = FakeTrash::new(&clean);
    let (batch, recovery) = copy_scenario(&mut clean, &trash, &counting);
    assert!(recovery.unfinished.is_empty());
    assert_eq!(
        results(&super::outcome(&clean.cat, &batch).unwrap()),
        [ItemResult::FolderMoved, ItemResult::FolderMoved]
    );
    assert_eq!(counting.count(Op::Copy), 3);
    let mut runs = 0;
    for op in [
        Op::CreateDir,
        Op::CreateFile,
        Op::Copy,
        Op::SyncFile,
        Op::CopyExtras,
        Op::CopyTimes,
        Op::Hash,
        Op::Sync,
        Op::Rename,
    ] {
        for nth in 0..counting.count(op) {
            for fault in [Fault::Fail, Fault::CrashBefore, Fault::CrashAfter] {
                let mut fx = small_copies();
                let was = before(&fx);
                let trees = [tree_of(&fx.root.join("d1")), tree_of(&fx.root.join("d2"))];
                let disk = Faulty {
                    faults: vec![(op, nth, fault)],
                    ..far_as(&fx, Far::Ids)
                };
                let trash = FakeTrash::new(&fx);
                let (batch, recovery) = copy_scenario(&mut fx, &trash, &disk);
                let what = format!("{op:?} {nth} {fault:?}");
                check(&fx, &was, &recovery, &batch);
                each_where_it_says(&fx, &trees, &batch, &what);
                let clean = far_as(&fx, Far::Ids);
                for u in &recovery.unfinished {
                    put_back(&mut fx, u.operation, &clean, &trash, &what, Far::Ids);
                }
                each_where_it_says(&fx, &trees, &batch, &what);
                runs += 1;
            }
        }
    }
    // The Trash failing at, or crashing after, each folder's originals.
    for n in 1..=2 {
        for crash in [false, true] {
            let mut fx = small_copies();
            let was = before(&fx);
            let trees = [tree_of(&fx.root.join("d1")), tree_of(&fx.root.join("d2"))];
            let mut trash = FakeTrash::new(&fx);
            match crash {
                true => trash.crash_after = Some(n),
                false => trash.fail_from = Some(n),
            }
            let disk = far_as(&fx, Far::Ids);
            let (batch, recovery) = copy_scenario(&mut fx, &trash, &disk);
            let what = format!("trash {n} {crash}");
            check(&fx, &was, &recovery, &batch);
            each_where_it_says(&fx, &trees, &batch, &what);
            runs += 1;
        }
    }
    assert!(runs >= 60, "{runs}");
}

#[test]
fn stop_during_a_copy_to_another_drive_undoes_it_and_begins_no_other() -> Result<()> {
    let mut fx = to_another_drive();
    let rows = fx.rows();
    let (d1, d2) = (tree_of(&fx.root.join("d1")), tree_of(&fx.root.join("d2")));
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let disk = Faulty {
        stop: Some(stop.clone()),
        ..far_as(&fx, Far::Ids)
    };
    let plan = fx.plan_on(several(&fx, &["d1", "d2"], fx.root_id(), "far"), &disk)?;
    let outcome = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &NoTrash,
        Cancel::new(&stop),
        &disk,
    )?;
    // The folder being copied is undone; the other isn't begun.
    let [ItemResult::Unchanged(Some(why))] = &results(&outcome)[..] else {
        panic!("{outcome:?}")
    };
    assert_eq!(why, "Stopped.");
    assert_eq!(fx.rows(), rows);
    assert_eq!(tree_of(&fx.root.join("d1")), d1);
    assert_eq!(tree_of(&fx.root.join("d2")), d2);
    assert!(!fx.root.join("far/d1").exists() && !fx.root.join("far/d2").exists());
    assert!(partials(&fx).is_empty(), "{:?}", partials(&fx));
    Ok(())
}
