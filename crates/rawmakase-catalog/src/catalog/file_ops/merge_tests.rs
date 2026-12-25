//! Merging a folder into the folder of its name: a merge runs as the steps
//! it is made of (folders moved whole, photos moved, the emptied folder put
//! in the Trash), each journalled as it is on its own, under one hold of
//! the lock; what a fault at any step leaves is proven; and a merge onto
//! another drive copies what it moves.
use super::copy_tests::{Far, far_as};
use super::recover_tests::{before, check};
use super::tests::{FakeTrash, Fault, Faulty, Fx, Op, bytes, crashes, fixture, results};
use super::*;
use anyhow::Result;
use rawmakase_cancel::Cancel;

/// Folder `a/d1` of the fixture's root, to be merged into `b/d1`: `x` and
/// its sidecar and the folder `sub` free there, `y` there as another file,
/// and the folder `deep` there with another photo in it.
fn days() -> Fx {
    fixture(&[
        "a/d1/x.NEF",
        "a/d1/x.xmp",
        "a/d1/y.NEF",
        "a/d1/sub/z.NEF",
        "a/d1/deep/v.NEF",
        "b/d1/y.NEF",
        "b/d1/deep/u.NEF",
    ])
}

/// Moves folder `from` of the fixture's root into its folder `parent`.
fn moving(fx: &Fx, from: &str, parent: &str) -> FileOp {
    FileOp::MoveFolder {
        root: fx.root_id(),
        folder: from.into(),
        to_root: fx.root_id(),
        parent: parent.into(),
    }
}

/// Merging, both kept where a name is taken.
const KEEP_BOTH: MergeChoice = MergeChoice {
    duplicates: Duplicates::Leave,
    collisions: Collisions::KeepBoth,
};

/// `op` planned on `disk` with `choice`.
fn planned(fx: &Fx, op: FileOp, disk: &dyn disk::Disk, choice: MergeChoice) -> Plan {
    let mut plan = fx.plan_on(op, disk).unwrap();
    plan.choose(Some(choice));
    plan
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
fn a_merge_runs_as_the_steps_it_is_made_of() -> Result<()> {
    let mut fx = days();
    let (x, y, z) = (
        fx.photo("a/d1/x.NEF"),
        fx.photo("a/d1/y.NEF"),
        fx.photo("a/d1/sub/z.NEF"),
    );
    let trash = FakeTrash::new(&fx);
    // Left as they are, none merges: one folder is then refused.
    let plan = fx.plan(moving(&fx, "a/d1", "b"));
    assert!(plan.is_empty());
    let [m] = &plan.summary().merges[..] else {
        panic!("{:?}", plan.summary())
    };
    assert_eq!((m.photos, m.collisions, m.duplicates), (3, 1, 0));
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), KEEP_BOTH);
    let batch = plan.batch().clone();
    let outcome = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &trash,
        Cancel::NEVER,
        &Faulty::default(),
    )?;
    assert_eq!(
        kinds(&fx, &batch),
        [
            "move_folder",
            "move_photos",
            "move_photos",
            "move_photos",
            "trash_folder",
            "trash_folder"
        ]
    );
    assert!(
        results(&outcome)
            .iter()
            .all(|r| !matches!(r, ItemResult::Unchanged(_) | ItemResult::NeedsRecovery(_))),
        "{outcome:?}"
    );
    let there = fx.root.join("b/d1");
    assert_eq!(std::fs::read(there.join("x.NEF"))?, bytes("a/d1/x.NEF"));
    assert_eq!(std::fs::read(there.join("x.xmp"))?, bytes("a/d1/x.xmp"));
    assert_eq!(std::fs::read(there.join("y-2.NEF"))?, bytes("a/d1/y.NEF"));
    assert_eq!(std::fs::read(there.join("y.NEF"))?, bytes("b/d1/y.NEF"));
    assert_eq!(
        std::fs::read(there.join("sub/z.NEF"))?,
        bytes("a/d1/sub/z.NEF")
    );
    assert_eq!(
        std::fs::read(there.join("deep/v.NEF"))?,
        bytes("a/d1/deep/v.NEF")
    );
    assert!(there.join("deep/u.NEF").is_file());
    assert!(
        !fx.root.join("a/d1").exists(),
        "emptied, it went to the Trash"
    );
    let at = |id| {
        fx.cat
            .db_for_tests()
            .query_row(
                "SELECT p.path || '/' || ph.filename FROM photos ph
                 JOIN folder_paths p ON p.folder=ph.folder WHERE ph.id=?1",
                [id],
                |r| r.get::<_, String>(0),
            )
            .unwrap()
    };
    assert_eq!(at(x.0), "b/d1/x.NEF");
    assert_eq!(at(y.0), "b/d1/y-2.NEF");
    assert_eq!(at(z.0), "b/d1/sub/z.NEF");
    Ok(())
}

/// Merges `a/d1` into `b/d1` with both kept where a name is taken; nothing
/// is left to recover.
fn merged(fx: &mut Fx) -> Result<()> {
    let trash = FakeTrash::new(fx);
    let plan = planned(fx, moving(fx, "a/d1", "b"), &Faulty::default(), KEEP_BOTH);
    let outcome = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &trash,
        Cancel::NEVER,
        &Faulty::default(),
    )?;
    assert!(
        results(&outcome)
            .iter()
            .all(|r| !matches!(r, ItemResult::NeedsRecovery(_))),
        "{outcome:?}"
    );
    Ok(())
}

/// A folder the catalog doesn't know stays where it is, empty or not, and
/// so does the folder holding it.
#[test]
fn an_empty_folder_the_catalog_doesnt_know_stays_with_its_folder() -> Result<()> {
    let mut fx = fixture(&["a/d1/x.NEF", "b/d1/w.NEF"]);
    std::fs::create_dir(fx.root.join("a/d1/empty"))?;
    merged(&mut fx)?;
    assert!(fx.root.join("b/d1/x.NEF").is_file());
    assert!(fx.root.join("a/d1/empty").is_dir(), "it stayed");
    Ok(())
}

/// A folder of the catalog that stays, because a file there has its name,
/// stays in the catalog and on disk, though it is empty.
#[test]
fn an_empty_folder_of_the_catalog_that_stays_is_kept() -> Result<()> {
    let mut fx = fixture(&["a/d1/x.NEF", "b/d1/w.NEF"]);
    let made = fx.plan(FileOp::CreateFolder {
        root: fx.root_id(),
        parent: "a/d1".into(),
        name: "sub".into(),
        then_move: Vec::new(),
    });
    let trash = FakeTrash::new(&fx);
    let outcome = execute::execute_with(
        &mut fx.cat,
        made.confirm(),
        &trash,
        Cancel::NEVER,
        &Faulty::default(),
    )?;
    assert!(fx.root.join("a/d1/sub").is_dir(), "{outcome:?}");
    std::fs::write(fx.root.join("b/d1/sub"), b"a file")?;
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), KEEP_BOTH);
    let [m] = &plan.summary().merges[..] else {
        panic!("{:?}", plan.summary())
    };
    assert_eq!(m.left.len(), 1, "{m:?}");
    merged(&mut fx)?;
    assert!(fx.root.join("b/d1/x.NEF").is_file());
    assert!(fx.root.join("a/d1/sub").is_dir(), "it stayed");
    let sub = fx.root.join("a/d1/sub");
    assert!(
        fx.cat.folders()?.iter().any(|f| f.path == sub),
        "it is still a folder of the catalog"
    );
    Ok(())
}

/// A folder no longer in the catalog (removed since it was shown) is
/// refused, not merged, though a folder of its name is there; alone and
/// among several.
#[test]
fn a_folder_no_longer_in_the_catalog_is_not_merged() -> Result<()> {
    let mut fx = fixture(&["a/d1/x.NEF", "a/d2/y.NEF", "b/d1/w.NEF"]);
    let d1 = fx.folder("a/d1");
    fx.cat.remove_folders(&[d1])?;
    let refused = fx.plan_on(moving(&fx, "a/d1", "b"), &Faulty::default());
    let Err(FileOpError::Destination(why)) = refused else {
        panic!("{refused:?}")
    };
    assert!(why.contains("no longer in the catalog"), "{why}");
    let plan = fx.plan(FileOp::MoveFolders {
        folders: vec![(fx.root_id(), "a/d1".into()), (fx.root_id(), "a/d2".into())],
        to_root: fx.root_id(),
        parent: "b".into(),
    });
    let summary = plan.summary();
    assert!(summary.merges.is_empty(), "{summary:?}");
    assert_eq!(summary.folders, ["d2"], "{summary:?}");
    assert!(
        summary.stays[0].1.contains("no longer in the catalog"),
        "{summary:?}"
    );
    Ok(())
}

#[test]
fn a_merge_planned_again_under_the_lock_runs_only_as_confirmed() -> Result<()> {
    let mut fx = days();
    let was = fx.files();
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), KEEP_BOTH);
    let batch = plan.batch().clone();
    // A name it would take there is taken meanwhile.
    std::fs::write(fx.root.join("b/d1/y-2.NEF"), b"theirs")?;
    let trash = FakeTrash::new(&fx);
    let refused = execute::execute_with(
        &mut fx.cat,
        plan.confirm(),
        &trash,
        Cancel::NEVER,
        &Faulty::default(),
    );
    let Err(FileOpError::Destination(why)) = refused else {
        panic!("{refused:?}")
    };
    assert!(why.contains("changed since you were asked"), "{why}");
    assert!(kinds(&fx, &batch).is_empty(), "nothing journalled");
    let mut now = fx.files();
    now.retain(|k, _| !k.ends_with("y-2.NEF"));
    assert_eq!(now, was, "nothing moved");
    Ok(())
}

#[test]
fn every_fault_at_every_step_of_a_merge_ends_proven() {
    let mut clean = days();
    let counting = Faulty::default();
    let plan = planned(&clean, moving(&clean, "a/d1", "b"), &counting, KEEP_BOTH);
    let trash = FakeTrash::new(&clean);
    drop(
        execute::execute_with(
            &mut clean.cat,
            plan.confirm(),
            &trash,
            Cancel::NEVER,
            &counting,
        )
        .unwrap(),
    );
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
                let mut fx = days();
                let was = before(&fx);
                let disk = Faulty::at(at, nth, fault);
                let trash = FakeTrash::new(&fx);
                let plan = planned(&fx, moving(&fx, "a/d1", "b"), &disk, KEEP_BOTH);
                let batch = plan.batch().clone();
                crashes(|| {
                    drop(
                        execute::execute_with(
                            &mut fx.cat,
                            plan.confirm(),
                            &trash,
                            Cancel::NEVER,
                            &disk,
                        )
                        .unwrap(),
                    );
                });
                fx.reopen();
                let recovery = fx.recover_with(&disk::Real, &trash);
                check(&fx, &was, &recovery, &batch);
                // Each step put back as it is on its own; a folder that may
                // be in the Trash is the user's to put back in Finder.
                for u in &recovery.unfinished {
                    match resolve(&mut fx.cat, u.operation, Resolution::PutBack, &trash) {
                        Ok(back) => assert!(
                            !matches!(back.result, ItemResult::NeedsRecovery(_)),
                            "{case}: {back:?}"
                        ),
                        Err(e) => assert!(e.to_string().contains("Trash"), "{case}: {e}"),
                    }
                }
                let after = fx.recover_with(&disk::Real, &trash);
                check(&fx, &was, &after, &batch);
                runs += 1;
            }
        }
    }
    assert!(runs >= 15, "{runs}");
}

#[test]
fn a_merge_onto_another_drive_copies_what_it_moves() -> Result<()> {
    let mut fx = fixture(&[
        "d1/x.NEF",
        "d1/x.xmp",
        "d1/y.NEF",
        "d1/sub/z.NEF",
        "far/d1/y.NEF",
    ]);
    let disk = far_as(&fx, Far::Ids);
    let trash = FakeTrash::new(&fx);
    let was = before(&fx);
    let plan = planned(&fx, moving(&fx, "d1", "far"), &disk, KEEP_BOTH);
    let across = plan.summary().across.clone().expect("copied");
    assert_eq!(across.files, 3, "{across:?}");
    let batch = plan.batch().clone();
    let outcome = execute::execute_with(&mut fx.cat, plan.confirm(), &trash, Cancel::NEVER, &disk)?;
    assert!(
        results(&outcome)
            .iter()
            .all(|r| !matches!(r, ItemResult::Unchanged(_) | ItemResult::NeedsRecovery(_))),
        "{outcome:?}"
    );
    let there = fx.root.join("far/d1");
    assert_eq!(std::fs::read(there.join("x.NEF"))?, bytes("d1/x.NEF"));
    assert_eq!(std::fs::read(there.join("x.xmp"))?, bytes("d1/x.xmp"));
    assert_eq!(std::fs::read(there.join("y-2.NEF"))?, bytes("d1/y.NEF"));
    assert_eq!(std::fs::read(there.join("y.NEF"))?, bytes("far/d1/y.NEF"));
    assert_eq!(
        std::fs::read(there.join("sub/z.NEF"))?,
        bytes("d1/sub/z.NEF")
    );
    assert!(!fx.root.join("d1").exists());
    check(&fx, &was, &Recovery::default(), &batch);
    Ok(())
}

/// Folder `a/d1` to be merged into `b/d1`, where `y` is a duplicate of
/// `b/d1/y.NEF`, a photo of the catalog, and `x` is free.
fn duplicate() -> Fx {
    let fx = fixture(&["a/d1/x.NEF", "a/d1/y.NEF", "b/d1/y.NEF"]);
    std::fs::write(fx.root.join("b/d1/y.NEF"), bytes("a/d1/y.NEF")).unwrap();
    fx
}

/// Merging, duplicates put in the Trash.
const TRASH: MergeChoice = MergeChoice {
    duplicates: Duplicates::Trash,
    collisions: Collisions::Leave,
};

/// Fixture [`duplicate`] with what the app reads from the files themselves
/// written for `y` and for its copy there alike: its camera's location by
/// the background read, and a capture time by Read Metadata from Files.
/// The photo there has a virtual copy, whose name is its own. Returns `y`
/// and the photo there.
fn duplicate_read() -> (Fx, PhotoId, PhotoId) {
    let mut fx = duplicate();
    let (y, there) = (fx.photo("a/d1/y.NEF"), fx.photo("b/d1/y.NEF"));
    let copy = fx.cat.create_virtual_copy(there).unwrap();
    let location = crate::metadata::Location::At {
        lat: 48.1,
        lon: 11.6,
        alt: Some(519.0),
    };
    let located = fx
        .cat
        .record_capture_reads(
            &[(y, None), (there, None)],
            &[(y, location.clone()), (there, location)],
        )
        .unwrap();
    assert_eq!(located, [y, there, copy]);
    let read = crate::xmp::descriptive::Read {
        capture: Some(crate::metadata::Capture {
            captured: "2020-05-06T07:08:09".into(),
            subsec: Some("12".into()),
            offset: Some("+02:00".into()),
        }),
        ..Default::default()
    };
    let reads = [
        (y, fx.root.join("a/d1/y.NEF"), read.clone().into()),
        (there, fx.root.join("b/d1/y.NEF"), read.into()),
    ];
    let report = fx
        .cat
        .apply_file_metadata(&reads, &[], crate::catalog::Merge::Overwrite, None)
        .unwrap();
    assert!(report.unreadable.is_empty(), "{report:?}");
    for photo in [y, there] {
        let d = fx.cat.descriptive(photo).unwrap();
        assert!(d.capture.is_some() && d.location.is_some(), "{d:?}");
    }
    (fx, y, there)
}

/// A capture time and a location read from the file are the same for the
/// photo there, whose file has the same bytes: no work the Trash would lose.
#[test]
fn a_duplicate_with_the_capture_time_and_location_of_its_file_goes_to_the_trash() {
    let (fx, ..) = duplicate_read();
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), TRASH);
    let [m] = &plan.summary().merges[..] else {
        panic!("{:?}", plan.summary())
    };
    assert_eq!((m.duplicates, m.duplicates_kept), (1, 0), "{m:?}");
}

/// A capture time, a location or a rotation of its own, which the photo
/// there doesn't have, is work the Trash would lose.
#[test]
fn a_duplicate_with_only_a_capture_time_a_location_or_a_rotation_stays() {
    // Each run on the moved photo (`true`) or the photo there.
    let work = [
        None,
        Some((
            true,
            "UPDATE photo_capture SET captured='2001-02-03T04:05:06' WHERE photo=?1",
        )),
        Some((
            true,
            "UPDATE photo_capture SET \"offset\"=NULL WHERE photo=?1",
        )),
        Some((false, "DELETE FROM photo_capture WHERE photo=?1")),
        Some((
            true,
            "UPDATE photo_location SET lat=35.6, lon=139.7 WHERE photo=?1",
        )),
        Some((
            true,
            "UPDATE photo_location SET lat=NULL, lon=NULL, alt=NULL, cleared=1 WHERE photo=?1",
        )),
        Some((false, "DELETE FROM photo_location WHERE photo=?1")),
        Some((true, "UPDATE photos SET orientation='BC' WHERE id=?1")),
    ];
    for change in work {
        let (fx, y, there) = duplicate_read();
        if let Some((moved, sql)) = change {
            let photo = if moved { y } else { there };
            let changed = fx.cat.db_for_tests().execute(sql, [photo.0]).unwrap();
            assert_eq!(changed, 1, "{sql}");
        }
        let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), TRASH);
        let [m] = &plan.summary().merges[..] else {
            panic!("{:?}", plan.summary())
        };
        assert_eq!(m.duplicates, 1, "{change:?}");
        assert_eq!(
            m.duplicates_kept,
            usize::from(change.is_some()),
            "{change:?}"
        );
    }
}

/// What the user said of a duplicate's faces is work the Trash would lose, also where no
/// keyword says it: a face confirmed whose keyword was taken off, a name rejected, a
/// region's name dismissed. Faces only found, grouped or suggested are not.
#[test]
fn a_duplicate_with_only_a_decision_about_its_faces_stays() {
    let face = "INSERT INTO faces(id, photo, model, x, y, w, h, score, pixels, landmarks,
                embedding, person, state, name)
                VALUES (900, ?1, 'm', 0.1, 0.1, 0.2, 0.2, 1, 100, x'', x'', ";
    for (values, rejected, kept) in [
        ("NULL, 'unnamed', NULL)", false, false),
        ("900, 'suggested', NULL)", false, false),
        ("900, 'confirmed', NULL)", false, true),
        ("NULL, 'unnamed', '')", false, true),
        ("NULL, 'unnamed', NULL)", true, true),
    ] {
        let (fx, y, _) = duplicate_read();
        let db = fx.cat.db_for_tests();
        db.execute("INSERT INTO keywords(id, name) VALUES (900, 'Ann')", [])
            .unwrap();
        db.execute("INSERT INTO people(id, keyword) VALUES (900, 900)", [])
            .unwrap();
        db.execute(&format!("{face}{values}"), [y.0]).unwrap();
        if rejected {
            db.execute("INSERT INTO face_rejections VALUES (900, 900)", [])
                .unwrap();
        }
        let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), TRASH);
        let [m] = &plan.summary().merges[..] else {
            panic!("{:?}", plan.summary())
        };
        assert_eq!(
            (m.duplicates, m.duplicates_kept),
            (1, usize::from(kept)),
            "{values} rejected: {rejected}"
        );
    }
}

/// A duplicate whose copy there is a file the catalog doesn't know stays,
/// though a virtual copy, whose master is in another folder, has its name
/// in that folder.
#[test]
fn a_duplicate_whose_copy_there_is_named_as_a_stray_virtual_copy_stays() -> Result<()> {
    let mut fx = fixture(&["a/d1/x.NEF", "a/d1/y.NEF", "b/d1/w.NEF", "c/y.NEF"]);
    std::fs::write(fx.root.join("b/d1/y.NEF"), bytes("a/d1/y.NEF"))?;
    let copy = fx.cat.create_virtual_copy(fx.photo("c/y.NEF"))?;
    let folder: i64 = fx.cat.db_for_tests().query_row(
        "SELECT folder FROM photos WHERE id=?1",
        [fx.photo("b/d1/w.NEF").0],
        |r| r.get(0),
    )?;
    fx.cat
        .db_for_tests()
        .execute("UPDATE photos SET folder=?1 WHERE id=?2", (folder, copy.0))?;
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), TRASH);
    let [m] = &plan.summary().merges[..] else {
        panic!("{:?}", plan.summary())
    };
    assert_eq!((m.duplicates, m.duplicates_kept), (1, 1), "{m:?}");
    Ok(())
}

/// Where the drive tells names apart by case, a duplicate compared with a
/// file the catalog doesn't know stays, though a photo of the catalog there
/// has its name in another case.
#[test]
fn a_duplicate_whose_copy_there_differs_in_case_from_a_photo_there_stays() -> Result<()> {
    let fx = fixture(&["a/d1/x.NEF", "a/d1/y.NEF", "b/d1/Y.NEF"]);
    let probe = fx.root.join("b/d1/y.NEF");
    std::fs::write(&probe, bytes("a/d1/y.NEF"))?;
    if std::fs::read(fx.root.join("b/d1/Y.NEF"))? == bytes("a/d1/y.NEF") {
        // One file under both names: this drive folds case.
        return Ok(());
    }
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), TRASH);
    let [m] = &plan.summary().merges[..] else {
        panic!("{:?}", plan.summary())
    };
    assert_eq!((m.duplicates, m.duplicates_kept), (1, 1), "{m:?}");
    Ok(())
}

#[test]
fn a_photo_there_that_is_the_same_file_is_no_duplicate() {
    let fx = duplicate();
    // The copy there is the file itself, reached by another path (a hard
    // link is refused before: its file has two names).
    let disk = Faulty {
        alias: Some((fx.root.join("b/d1/y.NEF"), fx.root.join("a/d1/y.NEF"))),
        ..Faulty::default()
    };
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &disk, TRASH);
    let [m] = &plan.summary().merges[..] else {
        panic!("{:?}", plan.summary())
    };
    assert_eq!((m.duplicates, m.collisions), (0, 0), "{m:?}");
    assert_eq!(
        m.left,
        [(
            "y.NEF".to_string(),
            "The file of its name there is this file itself, reached by another path.".to_string()
        )]
    );
}

#[test]
fn a_folder_there_that_is_the_folder_itself_by_another_path_is_not_merged() {
    let fx = days();
    // `b/d1` reached as `a/d1` is: a firmlink, a bind mount.
    let disk = Faulty {
        alias: Some((fx.root.join("b/d1"), fx.root.join("a/d1"))),
        ..Faulty::default()
    };
    let refused = fx.plan_on(moving(&fx, "a/d1", "b"), &disk);
    let Err(FileOpError::Destination(why)) = refused else {
        panic!("{refused:?}")
    };
    assert_eq!(
        why,
        "“d1”: The folder there is this folder itself, reached by another path."
    );
}

#[test]
fn a_duplicate_whose_copy_there_changes_before_its_trash_stays() -> Result<()> {
    let mut fx = duplicate();
    let y = fx.photo("a/d1/y.NEF");
    let there = fx.root.join("b/d1/y.NEF");
    let moved = fx.root.join("a/d1/x.NEF");
    // The copy there is written again while `x` moves, after the merge was
    // planned again under the lock.
    let written = std::cell::Cell::new(false);
    let disk = Faulty {
        watch: Some(Box::new(move |call: &super::tests::Call| {
            if matches!(call, super::tests::Call::Rename(from, _) if *from == moved)
                && !written.replace(true)
            {
                std::fs::write(&there, b"another program's").unwrap();
            }
        })),
        ..Faulty::default()
    };
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &disk, TRASH);
    let trash = FakeTrash::new(&fx);
    let outcome = execute::execute_with(&mut fx.cat, plan.confirm(), &trash, Cancel::NEVER, &disk)?;
    assert_eq!(
        std::fs::read(fx.root.join("a/d1/y.NEF"))?,
        bytes("a/d1/y.NEF"),
        "not put in the Trash"
    );
    let left = outcome
        .items
        .iter()
        .find(|i| i.photos.contains(&y))
        .expect("journalled");
    assert_eq!(
        left.result,
        ItemResult::Unchanged(Some(
            "The file of its name there changed after it was compared.".into()
        ))
    );
    assert!(fx.root.join("a/d1").is_dir(), "not emptied");
    Ok(())
}

#[test]
fn what_a_merge_copies_to_another_drive_is_counted_as_chosen() {
    let fx = fixture(&[
        "d1/x.NEF",
        "d1/x.xmp",
        "d1/y.NEF",
        "d1/sub/z.NEF",
        "far/d1/y.NEF",
    ]);
    let disk = far_as(&fx, Far::Ids);
    let mut plan = fx.plan_on(moving(&fx, "d1", "far"), &disk).unwrap();
    let copied = |plan: &Plan| {
        let s = plan.summary();
        let files = s.across.as_ref().map(|a| (a.files, a.companions));
        (files, s.folders_across)
    };
    // Left where it is, nothing is copied.
    assert_eq!(copied(&plan), (None, 0));
    // Merged: `x` with its sidecar and the folder `sub`; `y` stays.
    plan.choose(Some(MergeChoice::default()));
    assert_eq!(copied(&plan), (Some((2, 1)), 1));
    // Both kept: `y` too, under another name.
    plan.choose(Some(KEEP_BOTH));
    assert_eq!(copied(&plan), (Some((3, 1)), 1));
}

#[test]
fn a_duplicate_on_a_drive_proven_by_names_goes_to_the_trash_when_chosen() -> Result<()> {
    for kind in Far::by_names() {
        let mut fx = fixture(&["d1/x.NEF", "d1/y.NEF", "far/d1/y.NEF"]);
        std::fs::write(fx.root.join("far/d1/y.NEF"), bytes("d1/y.NEF"))?;
        let y = fx.photo("d1/y.NEF");
        let disk = far_as(&fx, kind);
        let trash = super::copy_tests::trash_as(&fx, kind);
        let plan = planned(&fx, moving(&fx, "d1", "far"), &disk, TRASH);
        let [m] = &plan.summary().merges[..] else {
            panic!("{kind:?}: {:?}", plan.summary())
        };
        assert_eq!((m.duplicates, m.duplicates_kept), (1, 0), "{kind:?}");
        let outcome =
            execute::execute_with(&mut fx.cat, plan.confirm(), &trash, Cancel::NEVER, &disk)?;
        let item = outcome
            .items
            .iter()
            .find(|i| i.photos.contains(&y))
            .expect("journalled");
        assert_eq!(item.result, ItemResult::Trashed, "{kind:?}: {outcome:?}");
    }
    Ok(())
}

/// Within one drive proven by names, a photo kept as well under the next
/// free name keeps its name's spelling (decomposed here), as a photo moved
/// within a drive does; only what is copied to such a drive is named
/// composed.
#[test]
fn keeping_both_within_a_drive_proven_by_names_keeps_the_names_spelling() {
    let fx = fixture(&["far/a/d1/Cafe\u{301}.NEF", "far/b/d1/Cafe\u{301}.NEF"]);
    let disk = Faulty {
        names_only: vec![fx.root.join("far")],
        renumber_on_close: true,
        renumber_on_rename: true,
        lists_decomposed: true,
        ..Faulty::default()
    };
    let plan = planned(&fx, moving(&fx, "far/a/d1", "far/b"), &disk, KEEP_BOTH);
    let [m] = &plan.merges.moves[..] else {
        panic!("{:?}", plan.summary())
    };
    let [c] = &m.collisions[..] else {
        panic!("{m:?}")
    };
    let item = c.item.as_ref().expect("a free name");
    let name = item.members[0]
        .destination
        .as_deref()
        .and_then(std::path::Path::file_name);
    assert_eq!(name, Some(std::ffi::OsStr::new("Cafe\u{301}-2.NEF")));
}

/// The destination's name of the first file of the photo kept as well
/// under a free name in the one folder `plan` merges.
fn kept_as(plan: &Plan) -> String {
    let [m] = &plan.merges.moves[..] else {
        panic!("{:?}", plan.summary())
    };
    let [c] = &m.collisions[..] else {
        panic!("{m:?}")
    };
    let item = c.item.as_ref().expect("a free name");
    let at = item.members[0]
        .destination
        .as_deref()
        .expect("a destination");
    at.file_name().unwrap().to_string_lossy().into_owned()
}

/// A photo whose name is free there moves whatever becomes of the ones
/// whose names are taken: one kept as well takes the next name whose
/// sidecars nothing arriving would read.
#[test]
fn a_photo_kept_as_well_takes_a_name_that_leaves_the_free_ones_free() {
    let fx = fixture(&[
        "a/d1/IMG_001-2.NEF",
        "a/d1/IMG_001.RAF",
        "a/d1/IMG_001.xmp",
        "b/d1/IMG_001.RAF",
    ]);
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), KEEP_BOTH);
    let [m] = &plan.summary().merges[..] else {
        panic!("{:?}", plan.summary())
    };
    assert!(m.left.is_empty(), "{m:?}");
    assert_eq!(plan.merges.moves[0].moves.len(), 1, "the NEF moves");
    assert_eq!(kept_as(&plan), "IMG_001-3.RAF");
}

/// A free name whose sidecar a file there would read is passed over for
/// the next.
#[test]
fn a_photo_kept_as_well_passes_over_a_name_whose_sidecar_a_file_there_reads() {
    let fx = fixture(&[
        "a/d1/IMG_001.RAF",
        "a/d1/IMG_001.xmp",
        "b/d1/IMG_001.RAF",
        "b/d1/IMG_001-2.NEF",
    ]);
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), KEEP_BOTH);
    assert_eq!(kept_as(&plan), "IMG_001-3.RAF");
}

/// A name arriving with another photo is taken in any case, as the run
/// checks it, though the drive tells case apart.
#[test]
fn a_photo_kept_as_well_passes_over_a_name_arriving_in_another_case() {
    let fx = fixture(&["a/d1/img_001-2.raf", "a/d1/IMG_001.RAF", "b/d1/IMG_001.RAF"]);
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), KEEP_BOTH);
    assert_eq!(kept_as(&plan), "IMG_001-3.RAF");
}

/// On a drive with no Trash (an SMB share, a USB stick on Windows), a
/// duplicate stays where it is, and the question counts it so.
#[test]
fn a_duplicate_on_a_drive_with_no_trash_stays() -> Result<()> {
    let fx = duplicate();
    let mut trash = FakeTrash::new(&fx);
    trash.support = TrashSupport::No;
    let mut plan = plan::plan_as(
        &fx.cat,
        moving(&fx, "a/d1", "b"),
        &Faulty::default(),
        Some(&trash),
        plan::new_batch()?,
        merge::Watch::NONE,
    )?;
    plan.choose(Some(TRASH));
    let [m] = &plan.summary().merges[..] else {
        panic!("{:?}", plan.summary())
    };
    assert_eq!((m.duplicates, m.duplicates_kept), (1, 1), "{m:?}");
    Ok(())
}

/// On a drive proven by names, file numbers aren't kept (a remount gives
/// new ones): a remount between the question and the run neither changes
/// the merge nor keeps a duplicate from the Trash.
#[test]
fn a_remount_of_a_drive_proven_by_names_keeps_the_merge_as_confirmed() -> Result<()> {
    let mut fx = fixture(&["d1/x.NEF", "d1/y.NEF", "far/d1/y.NEF"]);
    std::fs::write(fx.root.join("far/d1/y.NEF"), bytes("d1/y.NEF"))?;
    let y = fx.photo("d1/y.NEF");
    let disk = far_as(&fx, Far::Names);
    let trash = super::copy_tests::trash_as(&fx, Far::Names);
    let plan = planned(&fx, moving(&fx, "d1", "far"), &disk, TRASH);
    disk.remount(&[&fx.root.join("far/d1/y.NEF")], None);
    let outcome = execute::execute_with(&mut fx.cat, plan.confirm(), &trash, Cancel::NEVER, &disk)?;
    let item = outcome
        .items
        .iter()
        .find(|i| i.photos.contains(&y))
        .expect("journalled");
    assert_eq!(item.result, ItemResult::Trashed, "{outcome:?}");
    Ok(())
}

/// A copy there rewritten with other bytes past its first ones, its size
/// and time kept, is no longer the copy compared: the duplicate stays.
#[test]
fn a_duplicate_whose_copy_there_changes_past_its_first_bytes_stays() -> Result<()> {
    let big = |tail: u8| {
        let mut b = vec![7u8; 200_000];
        b[150_000] = tail;
        b
    };
    let mut fx = fixture(&["a/d1/x.NEF", "a/d1/y.NEF", "b/d1/y.NEF"]);
    std::fs::write(fx.root.join("a/d1/y.NEF"), big(1))?;
    let rewrite = fx.root.join("b/d1/y.NEF");
    std::fs::write(&rewrite, big(1))?;
    let y = fx.photo("a/d1/y.NEF");
    let moved = fx.root.join("a/d1/x.NEF");
    let written = std::cell::Cell::new(false);
    let disk = Faulty {
        watch: Some(Box::new(move |call: &super::tests::Call| {
            if matches!(call, super::tests::Call::Rename(from, _) if *from == moved)
                && !written.replace(true)
            {
                let when = std::fs::metadata(&rewrite).unwrap().modified().unwrap();
                std::fs::write(&rewrite, big(2)).unwrap();
                let file = std::fs::File::options().write(true).open(&rewrite).unwrap();
                file.set_modified(when).unwrap();
            }
        })),
        ..Faulty::default()
    };
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &disk, TRASH);
    let trash = FakeTrash::new(&fx);
    let outcome = execute::execute_with(&mut fx.cat, plan.confirm(), &trash, Cancel::NEVER, &disk)?;
    assert!(fx.root.join("a/d1/y.NEF").is_file(), "not put in the Trash");
    let item = outcome
        .items
        .iter()
        .find(|i| i.photos.contains(&y))
        .expect("journalled");
    assert!(
        matches!(item.result, ItemResult::Unchanged(_)),
        "{outcome:?}"
    );
    Ok(())
}

/// Where the drive tells `Straße` and `Strasse` apart, which fold to one
/// name, a duplicate compared with the untracked `Strasse` there stays,
/// though the photo of the catalog there is named `Straße`.
#[test]
fn a_duplicate_whose_copy_there_folds_like_a_photo_there_stays() -> Result<()> {
    let fx = fixture(&["a/d1/x.NEF", "a/d1/Strasse.NEF", "b/d1/Stra\u{df}e.NEF"]);
    let copy = fx.root.join("b/d1/Strasse.NEF");
    std::fs::write(&copy, bytes("a/d1/Strasse.NEF"))?;
    if std::fs::read(fx.root.join("b/d1/Stra\u{df}e.NEF"))? == bytes("a/d1/Strasse.NEF") {
        // One file under both names: this drive folds them together.
        return Ok(());
    }
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), TRASH);
    let [m] = &plan.summary().merges[..] else {
        panic!("{:?}", plan.summary())
    };
    assert_eq!((m.duplicates, m.duplicates_kept), (1, 1), "{m:?}");
    Ok(())
}

/// A merge planned without the Trash (as [`plan`] plans) from a share,
/// which has no Trash, runs as planned: the drive is asked either way.
#[test]
fn a_merge_from_a_share_planned_without_the_trash_runs_as_planned() -> Result<()> {
    let mut fx = fixture(&["far/d1/x.NEF", "far/d1/y.NEF", "b/d1/y.NEF"]);
    std::fs::write(fx.root.join("b/d1/y.NEF"), bytes("far/d1/y.NEF"))?;
    let y = fx.photo("far/d1/y.NEF");
    let disk = far_as(&fx, Far::Share);
    let trash = super::copy_tests::trash_as(&fx, Far::Share);
    let plan = planned(&fx, moving(&fx, "far/d1", "b"), &disk, TRASH);
    let [m] = &plan.summary().merges[..] else {
        panic!("{:?}", plan.summary())
    };
    assert_eq!((m.duplicates, m.duplicates_kept), (1, 1), "{m:?}");
    let outcome = execute::execute_with(&mut fx.cat, plan.confirm(), &trash, Cancel::NEVER, &disk)?;
    assert!(
        fx.root.join("far/d1/y.NEF").is_file(),
        "it stays: {outcome:?}"
    );
    let photos = fx.cat.photos()?;
    assert_eq!(
        photos.iter().find(|p| p.id == y).map(|p| p.path.clone()),
        Some(fx.root.join("far/d1/y.NEF"))
    );
    Ok(())
}

/// Where the drive tells case apart, a photo whose sidecars differ only in
/// case would have them renamed to one name: it isn't kept as well.
#[test]
fn a_photo_whose_sidecars_would_take_one_name_is_not_kept_as_well() {
    let fx = fixture(&["a/d1/img.NEF", "a/d1/img.xmp", "b/d1/img.NEF"]);
    std::fs::write(fx.root.join("a/d1/IMG.xmp"), b"another sidecar").unwrap();
    if std::fs::read(fx.root.join("a/d1/img.xmp")).unwrap() == b"another sidecar" {
        // One file under both names: this drive folds case.
        return;
    }
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), KEEP_BOTH);
    let [m] = &plan.summary().merges[..] else {
        panic!("{:?}", plan.summary())
    };
    assert_eq!((m.collisions, m.collisions_unnamed), (1, 1), "{m:?}");
}

#[test]
fn merge_does_not_drop_a_duplicate_that_has_a_paired_sidecar_missing_at_destination() -> Result<()>
{
    let fx = fixture(&["a/d1/x.NEF", "a/d1/x.JPG", "b/d1/x.NEF"]);
    std::fs::write(fx.root.join("b/d1/x.NEF"), bytes("a/d1/x.NEF"))?;
    let a_x = fx.photo("a/d1/x.NEF");
    assert_eq!(fx.cat.photos_of(&[a_x])?[0].sidecars, ["JPG"]);
    let plan = planned(&fx, moving(&fx, "a/d1", "b"), &Faulty::default(), TRASH);
    let [m] = &plan.summary().merges[..] else {
        panic!("{:?}", plan.summary())
    };
    assert_eq!(
        (m.duplicates, m.collisions),
        (0, 1),
        "source master carries JPG sidecar missing at destination, so it is treated as a collision rather than a droppable duplicate: {m:?}"
    );
    Ok(())
}
