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
    // A link to a folder of its name: no folder to merge with. Making a
    // directory link on Windows needs a privilege tests don't have.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(fx.root.join("2022"), top.join("2024"))?;
        let why = refused(beside(&fx, &["2024"], &top));
        assert!(why.contains("already there"), "{why}");
        std::fs::remove_file(top.join("2024"))?;
    }
    Ok(())
}

/// A link of its name there that leads to another root folder is no root
/// folder to merge with either: the folder is refused, not merged into the
/// root the link leads to.
#[cfg(unix)]
#[test]
fn a_link_to_another_root_is_not_merged_with() -> Result<()> {
    let (mut fx, top) = lightroom();
    let other = top.join("other/2024");
    std::fs::create_dir_all(&other)?;
    std::fs::write(other.join("d.NEF"), bytes("other/2024/d.NEF"))?;
    fx.cat.add_folder(&other)?;
    std::os::unix::fs::symlink(&other, top.join("2024"))?;
    let refused = fx.plan_on(beside(&fx, &["2024"], &top), &Faulty::default());
    let Err(FileOpError::Destination(why)) = refused else {
        panic!("{refused:?}")
    };
    assert!(why.contains("already there"), "{why}");
    Ok(())
}

/// What the merge of `plan`'s one folder counts.
fn counts(plan: &Plan) -> &MergeCounts {
    let [m] = &plan.summary().merges[..] else {
        panic!("{:?}", plan.summary())
    };
    m
}

#[test]
fn a_folder_of_its_name_the_catalog_has_no_root_for_is_merged_with_and_becomes_one() -> Result<()> {
    let (mut fx, top) = lightroom();
    let mine = fx.root_id();
    let (a, b) = (fx.photo("2022/a.NEF"), fx.photo("2022/sub/b.NEF"));
    // An empty folder `2022` there that the catalog doesn't know.
    std::fs::create_dir(top.join("2022"))?;
    let was = before(&fx);
    let mut plan = fx.plan(beside(&fx, &["2022"], &top));
    assert!(plan.is_empty(), "asked first");
    let m = counts(&plan);
    assert_eq!(m.with, MergeWith::NewRoot(top.join("2022")));
    assert_eq!((m.photos, m.duplicates, m.collisions), (2, 0, 0));
    // Asked, not yet merged: nothing has changed.
    assert!(root_at(&fx, &top.join("2022")).is_none());
    plan.choose(Some(MergeChoice::default()));
    let batch = plan.batch().clone();
    let trash = FakeTrash::new(&fx);
    let outcome = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &trash,
        Cancel::NEVER,
        &Faulty::default(),
    )?;
    assert!(outcome.stopped.is_none(), "{outcome:?}");
    assert_eq!(std::fs::read(top.join("2022/a.NEF"))?, bytes("2022/a.NEF"));
    assert!(top.join("2022/a.xmp").is_file() && top.join("2022/sub/b.NEF").is_file());
    assert!(
        !fx.root.join("2022").exists(),
        "emptied, it went to the Trash"
    );
    let new = root_at(&fx, &top.join("2022")).expect("a root folder now");
    assert_ne!(new, mine);
    let photos = fx.cat.photos()?;
    let path = |id| photos.iter().find(|p| p.id == id).unwrap().path.clone();
    assert_eq!(path(a), top.join("2022/a.NEF"));
    assert_eq!(path(b), top.join("2022/sub/b.NEF"));
    assert_eq!(place(&fx, fx.folder_at(&top.join("2022/sub"))).0, new);
    // Only kinds every release reads: the root is added by no step of its own.
    assert!(
        kinds(&fx, &batch).iter().all(|k| k != "new_root"),
        "{:?}",
        kinds(&fx, &batch)
    );
    check(&fx, &was, &Recovery::default(), &batch);
    Ok(())
}

#[test]
fn what_is_in_a_folder_the_catalog_doesn_t_know_is_compared_and_stays() -> Result<()> {
    let mut fx = fixture(&["2022/a.NEF", "2022/c.NEF", "2022/sub/b.NEF"]);
    let top = fx.dir.path().canonicalize()?;
    let (a, c) = (fx.photo("2022/a.NEF"), fx.photo("2022/c.NEF"));
    // There already: a.NEF with the same bytes, c.NEF with others, and a
    // file of its own.
    let there = top.join("2022");
    std::fs::create_dir(&there)?;
    std::fs::write(there.join("a.NEF"), bytes("2022/a.NEF"))?;
    std::fs::write(there.join("c.NEF"), b"another photo")?;
    std::fs::write(there.join("notes.txt"), b"notes")?;
    let mut plan = fx.plan(beside(&fx, &["2022"], &top));
    let m = counts(&plan);
    assert_eq!(
        (m.photos, m.duplicates, m.duplicates_kept, m.collisions),
        (1, 1, 1, 1),
        "{m:?}"
    );
    plan.choose(Some(MergeChoice {
        duplicates: Duplicates::Trash,
        collisions: Collisions::KeepBoth,
    }));
    let trash = FakeTrash::new(&fx);
    let _ = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &trash,
        Cancel::NEVER,
        &Faulty::default(),
    )?;
    let photos = fx.cat.photos()?;
    let path = |id| photos.iter().find(|p| p.id == id).unwrap().path.clone();
    // The duplicate stays: the copy there isn't a photo of the catalog.
    assert_eq!(path(a), fx.root.join("2022/a.NEF"));
    assert!(fx.root.join("2022/a.NEF").is_file());
    // The collision moved under a free name; nothing there was replaced or
    // added to the catalog.
    assert_eq!(path(c), there.join("c-2.NEF"));
    assert_eq!(std::fs::read(there.join("c.NEF"))?, b"another photo");
    assert_eq!(std::fs::read(there.join("notes.txt"))?, b"notes");
    assert!(there.join("sub/b.NEF").is_file());
    let new = root_at(&fx, &there).expect("a root folder now");
    assert_eq!(fx.root_of(fx.folder_at(&there)), new);
    let in_there: Vec<&PathBuf> = photos
        .iter()
        .map(|p| &p.path)
        .filter(|p| p.parent() == Some(there.as_path()))
        .collect();
    assert_eq!(in_there, [&there.join("c-2.NEF")], "c-2 alone");
    Ok(())
}

#[test]
fn of_several_folders_one_merges_with_a_folder_the_catalog_doesn_t_know() -> Result<()> {
    let (mut fx, top) = lightroom();
    let c = fx.photo("2024/c.NEF");
    std::fs::create_dir(top.join("2024"))?;
    let mut plan = fx.plan(beside(&fx, &["2022", "2024"], &top));
    assert_eq!(plan.summary().folders, ["2022"]);
    assert_eq!(counts(&plan).folder, "2024");
    plan.choose(Some(MergeChoice::default()));
    let trash = FakeTrash::new(&fx);
    let _ = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &trash,
        Cancel::NEVER,
        &Faulty::default(),
    )?;
    assert!(root_at(&fx, &top.join("2022")).is_some());
    let new = root_at(&fx, &top.join("2024")).expect("a root folder now");
    let photos = fx.cat.photos()?;
    assert_eq!(
        photos.iter().find(|p| p.id == c).unwrap().path,
        top.join("2024/c.NEF")
    );
    assert_eq!(fx.cat.roots()?.len(), 3, "{new:?}");
    Ok(())
}

#[test]
fn a_folder_the_catalog_doesn_t_know_on_another_drive_is_merged_with_by_copies() -> Result<()> {
    let (mut fx, top) = lightroom();
    let drive = top.join("drive2");
    std::fs::create_dir_all(drive.join("2022"))?;
    let disk = far_at(&drive, Far::Ids);
    let trash = FakeTrash::new(&fx);
    let a = fx.photo("2022/a.NEF");
    let mut plan = fx.plan_on(beside(&fx, &["2022"], &drive), &disk)?;
    assert_eq!(counts(&plan).with, MergeWith::NewRoot(drive.join("2022")));
    plan.choose(Some(MergeChoice::default()));
    let outcome = execute::execute_with(&mut fx.cat, plan.confirm(), &trash, Cancel::NEVER, &disk)?;
    assert!(outcome.stopped.is_none(), "{outcome:?}");
    assert_eq!(
        std::fs::read(drive.join("2022/a.NEF"))?,
        bytes("2022/a.NEF")
    );
    assert!(drive.join("2022/sub/b.NEF").is_file());
    let new = root_at(&fx, &drive.join("2022")).expect("a root folder now");
    let photos = fx.cat.photos()?;
    assert_eq!(
        photos.iter().find(|p| p.id == a).unwrap().path,
        drive.join("2022/a.NEF")
    );
    assert_eq!(fx.root_of(fx.folder_at(&drive.join("2022/sub"))), new);
    Ok(())
}

/// A folder of its name made a link after the question is no folder to
/// make a root of: nothing changes, and no root is left.
#[cfg(unix)]
#[test]
fn a_folder_there_made_a_link_after_the_question_becomes_no_root() -> Result<()> {
    let (mut fx, top) = lightroom();
    std::fs::create_dir(top.join("2022"))?;
    let mut plan = fx.plan(beside(&fx, &["2022"], &top));
    plan.choose(Some(MergeChoice::default()));
    std::fs::remove_dir(top.join("2022"))?;
    std::fs::create_dir(top.join("elsewhere"))?;
    std::os::unix::fs::symlink(top.join("elsewhere"), top.join("2022"))?;
    let trash = FakeTrash::new(&fx);
    let refused = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &trash,
        Cancel::NEVER,
        &Faulty::default(),
    );
    assert!(
        matches!(&refused, Err(FileOpError::Destination(why)) if why.contains("changed")),
        "{refused:?}"
    );
    assert_eq!(fx.cat.roots()?.len(), 1, "no root left");
    assert!(fx.root.join("2022/a.NEF").is_file());
    Ok(())
}

#[test]
fn left_where_it_is_or_changed_after_the_question_nothing_changes() -> Result<()> {
    let (mut fx, top) = lightroom();
    let a = fx.photo("2022/a.NEF");
    std::fs::create_dir(top.join("2022"))?;
    // Left where it is: refused, as one folder that can't go is.
    let mut plan = fx.plan(beside(&fx, &["2022"], &top));
    plan.choose(None);
    assert!(plan.is_empty());
    // Changed after the question: a file arrives there with a photo's name.
    let mut plan = fx.plan(beside(&fx, &["2022"], &top));
    plan.choose(Some(MergeChoice::default()));
    std::fs::write(top.join("2022/a.NEF"), b"arrived")?;
    let trash = FakeTrash::new(&fx);
    let refused = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &trash,
        Cancel::NEVER,
        &Faulty::default(),
    );
    assert!(
        matches!(&refused, Err(FileOpError::Destination(why)) if why.contains("changed")),
        "{refused:?}"
    );
    assert!(root_at(&fx, &top.join("2022")).is_none(), "no root left");
    assert_eq!(fx.cat.roots()?.len(), 1);
    assert_eq!(
        std::fs::read(fx.root.join("2022/a.NEF"))?,
        bytes("2022/a.NEF")
    );
    assert_eq!(std::fs::read(top.join("2022/a.NEF"))?, b"arrived");
    let photos = fx.cat.photos()?;
    let at = &photos.iter().find(|p| p.id == a).unwrap().path;
    assert_eq!(at, &fx.root.join("2022/a.NEF"));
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
fn stop_before_a_merge_into_a_folder_the_catalog_doesn_t_know_leaves_no_root() -> Result<()> {
    let (mut fx, top) = lightroom();
    std::fs::create_dir(top.join("2022"))?;
    let mut plan = fx.plan(beside(&fx, &["2022"], &top));
    plan.choose(Some(MergeChoice::default()));
    let trash = FakeTrash::new(&fx);
    // Stop is pressed as the run begins: nothing is merged.
    let stop = std::sync::atomic::AtomicBool::new(true);
    let outcome = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &trash,
        Cancel::new(&stop),
        &Faulty::default(),
    )?;
    assert!(outcome.items.is_empty(), "{outcome:?}");
    assert!(root_at(&fx, &top.join("2022")).is_none(), "no root left");
    assert_eq!(fx.cat.roots()?.len(), 1);
    assert!(fx.root.join("2022/a.NEF").is_file());
    Ok(())
}

#[test]
fn a_root_added_around_one_of_two_folders_after_the_question_adds_neither() -> Result<()> {
    let (mut fx, top) = lightroom();
    std::fs::create_dir(top.join("2022"))?;
    std::fs::create_dir(top.join("2024"))?;
    let mut plan = fx.plan(beside(&fx, &["2022", "2024"], &top));
    assert_eq!(plan.summary().merges.len(), 2);
    plan.choose(Some(MergeChoice::default()));
    // The second becomes a root by Add Folder meanwhile.
    std::fs::write(top.join("2024/z.NEF"), bytes("2024/z.NEF"))?;
    fx.cat.add_folder(&top.join("2024"))?;
    assert_eq!(fx.cat.roots()?.len(), 2);
    let trash = FakeTrash::new(&fx);
    let refused = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &trash,
        Cancel::NEVER,
        &Faulty::default(),
    );
    assert!(
        matches!(&refused, Err(FileOpError::Destination(why)) if why.contains("changed")),
        "{refused:?}"
    );
    assert!(root_at(&fx, &top.join("2022")).is_none(), "no root left");
    assert_eq!(fx.cat.roots()?.len(), 2, "{:?}", fx.cat.roots()?);
    Ok(())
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

/// Other computers find a folder that becomes a root beside theirs where
/// they keep that root, when their location is written as this computer
/// writes paths and isn't the top of a drive. A location written as
/// another system writes paths, or at a drive's top, is left for that
/// computer to locate itself.
#[test]
fn other_computers_find_the_new_root_beside_theirs_only_where_that_is_known() -> Result<()> {
    let (mut fx, top) = lightroom();
    let (native, foreign, at_top) = match cfg!(windows) {
        true => (r"E:\Photos\trip", "/Volumes/Photos/trip", r"E:\"),
        false => ("/Volumes/Photos/trip", r"D:\Photos\trip", "/"),
    };
    {
        let db = fx.cat.db_for_tests();
        for (computer, path) in [("native", native), ("foreign", foreign), ("top", at_top)] {
            db.execute(
                "INSERT OR IGNORE INTO computers(id, name) VALUES (?1, ?1)",
                [computer],
            )?;
            db.execute(
                "INSERT INTO folder_locations(root, relative_path, computer, path)
                 VALUES (?1, '', ?2, ?3)",
                rusqlite::params![fx.root_id().0, computer, path],
            )?;
        }
    }
    let plan = fx.plan(beside(&fx, &["2022"], &top));
    let outcome = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &NoTrash,
        Cancel::NEVER,
        &Faulty::default(),
    )?;
    assert_eq!(results(&outcome), [ItemResult::FolderMoved]);
    let new = root_at(&fx, &top.join("2022")).expect("a root there");
    let mut q = fx.cat.db_for_tests().prepare(
        "SELECT computer, path FROM folder_locations
         WHERE root=?1 AND relative_path='' AND computer<>'test' ORDER BY computer",
    )?;
    let rows: Vec<(String, String)> = q
        .query_map([new.0], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let beside = Path::new(native).parent().unwrap().join("2022");
    assert_eq!(
        rows,
        [("native".to_string(), beside.to_string_lossy().into_owned())]
    );
    Ok(())
}
