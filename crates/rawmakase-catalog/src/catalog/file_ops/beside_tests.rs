//! Moving folders out of their roots beside the catalog's roots, each
//! becoming a root of its own: on its drive by one exclusive rename, onto
//! another by a verified copy; its catalog folders keep their ids and join
//! the new root in the transaction that adds it, journalled as `new_root`.
//! What is refused, a root of that name there merged with, and what a fault
//! at any step leaves.
use super::copy_tests::{Far, far_at};
use super::recover_tests::{before, check};
use super::tests::{FakeTrash, Fault, Faulty, Fx, NoTrash, Op, bytes, crashes, fixture, results};
use super::*;
use crate::catalog::RootId;
use anyhow::Result;
use rawmakase_cancel::Cancel;
use std::path::{Path, PathBuf};

/// The fixture's root `trip/`, holding `2022/` (a photo with a sidecar and
/// a folder in it) and `2024/`; the folder it is in holds the roots.
fn lightroom() -> (Fx, PathBuf) {
    let fx = fixture(&["2022/a.NEF", "2022/a.xmp", "2022/sub/b.NEF", "2024/c.NEF"]);
    let top = fx.dir.path().canonicalize().unwrap();
    (fx, top)
}

/// Moves the fixture root's `folders` beside the roots, into `dir`.
fn beside(fx: &Fx, folders: &[&str], dir: &Path) -> FileOp {
    FileOp::MoveFoldersBeside {
        folders: folders
            .iter()
            .map(|f| (fx.root_id(), (*f).to_string()))
            .collect(),
        dir: dir.to_path_buf(),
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

/// The catalog's root at `path`, if it has one.
fn root_at(fx: &Fx, path: &Path) -> Option<RootId> {
    fx.cat
        .roots()
        .unwrap()
        .into_iter()
        .find(|(_, original, _)| Path::new(original) == path)
        .map(|(id, ..)| id)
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
fn a_folder_moved_beside_the_roots_becomes_a_root_and_keeps_its_ids() -> Result<()> {
    let (mut fx, top) = lightroom();
    let mine = fx.root_id();
    let (y2022, sub) = (fx.folder("2022"), fx.folder("2022/sub"));
    let (a, b) = (fx.photo("2022/a.NEF"), fx.photo("2022/sub/b.NEF"));
    let plan = fx.plan(beside(&fx, &["2022"], &top));
    assert_eq!(plan.summary().folders, ["2022"]);
    let batch = plan.batch().clone();
    let outcome = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &NoTrash,
        Cancel::NEVER,
        &Faulty::default(),
    )?;
    assert_eq!(results(&outcome), [ItemResult::FolderMoved]);
    assert_eq!(kinds(&fx, &batch), ["new_root"]);
    assert_eq!(std::fs::read(top.join("2022/a.NEF"))?, bytes("2022/a.NEF"));
    assert!(top.join("2022/a.xmp").is_file() && top.join("2022/sub/b.NEF").is_file());
    assert!(!fx.root.join("2022").exists());
    let new = root_at(&fx, &top.join("2022")).expect("a root there");
    assert_ne!(new, mine);
    assert_eq!(place(&fx, y2022), (new, String::new()), "the same folder");
    assert_eq!(place(&fx, sub), (new, "sub".into()));
    let photos = fx.cat.photos()?;
    let path = |id| photos.iter().find(|p| p.id == id).unwrap().path.clone();
    assert_eq!(path(a), top.join("2022/a.NEF"));
    assert_eq!(path(b), top.join("2022/sub/b.NEF"));
    // The root it left keeps its other folders.
    assert_eq!(place(&fx, fx.folder("2024")).0, mine);
    Ok(())
}

#[test]
fn what_can_t_become_a_root_there_stays_or_is_refused() -> Result<()> {
    let (fx, top) = lightroom();
    let refused = |op| match plan(&fx.cat, op) {
        Err(FileOpError::Destination(why)) => why,
        other => panic!("not refused: {other:?}"),
    };
    // Into the root it is in, or another directory inside a root.
    let why = refused(beside(&fx, &["2022/sub"], &fx.root));
    assert!(why.contains("inside the root folder trip"), "{why}");
    // A root folder is one already.
    let why = refused(FileOp::MoveFoldersBeside {
        folders: vec![(fx.root_id(), String::new())],
        dir: top.clone(),
    });
    assert!(why.contains("root folder already"), "{why}");
    // A file of its name there: that one stays, the other goes.
    std::fs::write(top.join("2024"), b"notes")?;
    let plan = fx.plan(beside(&fx, &["2022", "2024"], &top));
    assert_eq!(plan.summary().folders, ["2022"]);
    assert_eq!(plan.summary().stays[0].0, "2024");
    std::fs::remove_file(top.join("2024"))?;
    // A folder of its name there that isn't a root of the catalog: no root
    // to merge with, so it stays.
    std::fs::create_dir(top.join("2024"))?;
    let why = refused(beside(&fx, &["2024"], &top));
    assert!(why.contains("already there"), "{why}");
    Ok(())
}

#[test]
fn a_root_of_its_name_there_is_merged_with_when_chosen() -> Result<()> {
    let (mut fx, top) = lightroom();
    // A root `2024` beside `trip`, with a photo of its own.
    std::fs::create_dir(top.join("2024"))?;
    std::fs::write(top.join("2024/d.NEF"), bytes("2024/d.NEF"))?;
    fx.cat.add_folder(&top.join("2024"))?;
    let other = root_at(&fx, &top.join("2024")).unwrap();
    let c = fx.photo("2024/c.NEF");
    let mut plan = fx.plan(beside(&fx, &["2024"], &top));
    assert!(plan.is_empty(), "asked first");
    assert_eq!(plan.summary().merges.len(), 1);
    plan.choose(Some(MergeChoice::default()));
    let trash = FakeTrash::new(&fx);
    let _ = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &trash,
        Cancel::NEVER,
        &Faulty::default(),
    )?;
    assert!(top.join("2024/c.NEF").is_file() && top.join("2024/d.NEF").is_file());
    let photos = fx.cat.photos()?;
    let at = photos.iter().find(|p| p.id == c).unwrap();
    assert_eq!(at.path, top.join("2024/c.NEF"));
    let roots: Vec<RootId> = fx.cat.roots()?.into_iter().map(|r| r.0).collect();
    assert!(roots.contains(&other) && roots.len() == 2, "{roots:?}");
    Ok(())
}

#[test]
fn every_fault_at_every_step_of_a_folder_becoming_a_root_ends_proven() {
    let (mut clean, top) = lightroom();
    let counting = Faulty::default();
    let _ = clean.run(beside(&clean, &["2022"], &top), &NoTrash, &counting);
    let steps = [
        (Op::Rename, counting.count(Op::Rename)),
        (Op::Sync, counting.count(Op::Sync)),
    ];
    assert!(steps.iter().all(|(_, n)| *n > 0), "{steps:?}");
    let mut runs = 0;
    for (at, count) in steps {
        for nth in 0..count {
            for fault in [Fault::Fail, Fault::CrashBefore, Fault::CrashAfter] {
                let case = format!("{at:?} {nth} {fault:?}");
                let (mut fx, top) = lightroom();
                let was = before(&fx);
                let y2022 = fx.folder("2022");
                let disk = Faulty::at(at, nth, fault);
                let plan = fx.plan(beside(&fx, &["2022"], &top));
                let batch = plan.batch().clone();
                crashes(|| {
                    drop(
                        execute::execute_with(
                            &mut fx.cat,
                            plan.confirm(),
                            &NoTrash,
                            Cancel::NEVER,
                            &disk,
                        )
                        .unwrap(),
                    );
                });
                fx.reopen();
                let recovery = fx.recover(&disk::Real);
                check(&fx, &was, &recovery, &batch);
                // On disk in exactly one place, and the catalog says which,
                // or lists it unfinished.
                let (old, new) = (fx.root.join("2022"), top.join("2022"));
                assert!(old.is_dir() != new.is_dir(), "{case}: in two places");
                let rooted = root_at(&fx, &new).is_some();
                if rooted != new.is_dir() {
                    assert!(!recovery.unfinished.is_empty(), "{case}: unreported");
                }
                for u in &recovery.unfinished {
                    let back = resolve(&mut fx.cat, u.operation, Resolution::PutBack, &NoTrash)
                        .unwrap_or_else(|e| panic!("{case}: {e}"));
                    assert!(
                        matches!(back.result, ItemResult::Unchanged(_)),
                        "{case}: {back:?}"
                    );
                    assert!(old.is_dir() && !new.exists(), "{case}: put back");
                    assert_eq!(place(&fx, y2022), (fx.root_id(), "2022".into()), "{case}");
                    assert!(root_at(&fx, &new).is_none(), "{case}: a root left behind");
                }
                check(&fx, &was, &Recovery::default(), &batch);
                runs += 1;
            }
        }
    }
    assert!(runs >= 9, "{runs}");
}

#[test]
fn a_folder_moved_beside_roots_on_another_drive_is_copied() -> Result<()> {
    let (mut fx, top) = lightroom();
    let drive = top.join("drive2");
    std::fs::create_dir(&drive)?;
    let disk = far_at(&drive, Far::Ids);
    let trash = FakeTrash::new(&fx);
    let was = before(&fx);
    let y2022 = fx.folder("2022");
    let plan = fx.plan_on(beside(&fx, &["2022"], &drive), &disk)?;
    assert!(plan.summary().across.is_some(), "copied");
    let batch = plan.batch().clone();
    let outcome = execute::execute_with(&mut fx.cat, plan.confirm(), &trash, Cancel::NEVER, &disk)?;
    assert_eq!(results(&outcome), [ItemResult::FolderMoved]);
    assert_eq!(
        std::fs::read(drive.join("2022/a.NEF"))?,
        bytes("2022/a.NEF")
    );
    assert!(drive.join("2022/sub/b.NEF").is_file());
    assert!(
        !fx.root.join("2022").exists(),
        "the original went to the Trash"
    );
    let new = root_at(&fx, &drive.join("2022")).expect("a root there");
    assert_eq!(place(&fx, y2022), (new, String::new()));
    check(&fx, &was, &Recovery::default(), &batch);
    Ok(())
}

#[test]
fn an_older_release_reads_the_kind_as_unknown() {
    assert!("new_root".parse::<journal::Kind>().is_ok());
    // A release before this one knew every kind but this one, and fails
    // closed on what it can't read (`journal::Kind::from_str`).
    assert_eq!(journal::Kind::NewRoot.as_str(), "new_root");
}

#[test]
fn comparing_files_for_a_merge_beside_the_roots_says_how_far_it_is_and_stops() -> Result<()> {
    let (mut fx, top) = lightroom();
    // A root `2024` beside `trip`, where `c` is already, byte for byte: it
    // is compared.
    std::fs::create_dir(top.join("2024"))?;
    std::fs::write(top.join("2024/c.NEF"), bytes("2024/c.NEF"))?;
    fx.cat.add_folder(&top.join("2024"))?;
    let trash = FakeTrash::new(&fx);
    let hashing = Hashing::default();
    let go = std::sync::atomic::AtomicBool::new(false);
    let plan = plan_watched(
        &fx.cat,
        beside(&fx, &["2024"], &top),
        &trash,
        Cancel::new(&go),
        &hashing,
    )?;
    assert_eq!(plan.summary().merges[0].duplicates, 1);
    let (done, total) = hashing.progress().expect("compared");
    assert_eq!(done, total);
    let stop = std::sync::atomic::AtomicBool::new(true);
    let stopped = plan_watched(
        &fx.cat,
        beside(&fx, &["2024"], &top),
        &trash,
        Cancel::new(&stop),
        &Hashing::default(),
    );
    assert!(
        matches!(stopped, Err(FileOpError::Cancelled)),
        "{stopped:?}"
    );
    Ok(())
}
