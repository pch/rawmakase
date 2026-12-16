//! Deterministic regression tests for transactional catalog prechecks:
//! concurrent SQLite writers serialize cleanly via `BEGIN IMMEDIATE` without
//! deferred-upgrade `SQLITE_BUSY` or TOCTOU races, and file I/O never runs
//! under a SQLite write lock.
use super::*;
use crate::{export_settings::ExportOptions, model::recipe::Recipe, storage::Identity};
use rusqlite::{Connection, TransactionBehavior};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

/// Signal sent from the worker thread to the blocking writer on the main thread.
enum Signal {
    /// The worker hit SQLite's `busy_handler` while trying to acquire a write
    /// lock and is now paused until the blocker commits and releases it.
    Busy,
    /// The worker's catalog call returned before (or without) hitting
    /// `busy_handler` (for example, on a deferred read-to-write `SQLITE_BUSY`
    /// upgrade error or a pre-transaction error).
    Done,
}

/// Runs `op` on a worker thread with `cat` while a second connection holds an
/// open `BEGIN IMMEDIATE` (RESERVED) transaction. When `cat` invokes SQLite's
/// `busy_handler`, `while_blocked` runs on the blocking transaction and commits
/// it before releasing `cat` to retry. Returns `(hit_busy_handler, op_result)`.
fn run_against_immediate_blocker<T: Send + 'static>(
    catalog_path: &Path,
    mut cat: Catalog,
    while_blocked: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<()>,
    op: impl FnOnce(&mut Catalog) -> Result<T> + Send + 'static,
) -> Result<(bool, Result<T>)> {
    let mut blocker = Connection::open(catalog_path)?;
    blocker.execute_batch("PRAGMA foreign_keys=ON;")?;
    let tx = blocker.transaction_with_behavior(TransactionBehavior::Immediate)?;

    let (signal_tx, signal_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();

    let busy_tx = signal_tx.clone();
    let mut notified = false;
    cat.db_mut_for_tests().busy_handler(Some(move |retries| {
        if !notified {
            notified = true;
            let _ = busy_tx.send(Signal::Busy);
            let _ = release_rx.recv();
        }
        retries < 200
    }))?;

    let worker = std::thread::spawn(move || {
        let result = op(&mut cat);
        let _ = signal_tx.send(Signal::Done);
        result
    });

    let hit_busy = match signal_rx.recv()? {
        Signal::Busy => {
            while_blocked(&tx)?;
            tx.commit()?;
            let _ = release_tx.send(());
            true
        }
        Signal::Done => {
            // Worker finished without entering the busy handler; drop the
            // blocking transaction so cleanup never stalls.
            drop(tx);
            false
        }
    };

    let result = worker
        .join()
        .unwrap_or_else(|e| std::panic::resume_unwind(e));
    Ok((hit_busy, result))
}

/// A catalog's photos: their ids and files.
type Photos = Vec<(PhotoId, PathBuf)>;

/// A catalog with one folder containing `names` and its path on disk.
fn catalog(names: &[&str]) -> Result<(tempfile::TempDir, PathBuf, PathBuf, Photos)> {
    let dir = tempfile::tempdir()?;
    let photos_dir = dir.path().join("photos");
    std::fs::create_dir(&photos_dir)?;
    for name in names {
        std::fs::write(photos_dir.join(name), format!("fixture {name}"))?;
    }
    let catalog_path = dir.path().join("Photos.rawmakase");
    let mut cat = Catalog::create(&catalog_path)?;
    cat.add_folder(&photos_dir)?;
    let photos = cat.photos()?.into_iter().map(|p| (p.id, p.path)).collect();
    Ok((dir, catalog_path, photos_dir, photos))
}

fn recipe(exposure: f32) -> Recipe {
    Recipe {
        exposure,
        ..Default::default()
    }
}

/// Simulates another connection promoting virtual copy `copy` to master inside
/// an open SQLite transaction, mirroring `Catalog::set_copy_as_master`.
fn promote_in_tx(
    tx: &rusqlite::Transaction<'_>,
    copy: PhotoId,
    old_master: PhotoId,
    former_master_name: &str,
) -> Result<()> {
    tx.execute(
        "UPDATE photos SET master_id=?1 WHERE master_id=?2 AND id<>?1",
        rusqlite::params![copy.0, old_master.0],
    )?;
    tx.execute(
        "UPDATE photos SET master_id=?1, copy_name=?2 WHERE id=?3",
        rusqlite::params![copy.0, former_master_name, old_master.0],
    )?;
    tx.execute(
        "DELETE FROM photo_checksums WHERE photo=?1",
        rusqlite::params![copy.0],
    )?;
    tx.execute(
        "UPDATE photo_checksums SET photo=?1 WHERE photo=?2",
        rusqlite::params![copy.0, old_master.0],
    )?;
    tx.execute(
        "DELETE FROM photo_import_facts WHERE photo=?1",
        rusqlite::params![copy.0],
    )?;
    tx.execute(
        "UPDATE photo_import_facts SET photo=?1 WHERE photo=?2",
        rusqlite::params![copy.0, old_master.0],
    )?;
    tx.execute(
        "UPDATE photos SET master_id=NULL, copy_name='' WHERE id=?1",
        rusqlite::params![copy.0],
    )?;
    Ok(())
}

/// Simulates another connection saving an edit for `photo` bound to `identity`.
fn write_edit_in_tx(
    tx: &rusqlite::Transaction<'_>,
    photo: PhotoId,
    identity: &Identity,
    exposure: f32,
) -> Result<()> {
    let recipe_json = serde_json::to_string(&recipe(exposure))?;
    let export_json = serde_json::to_string(&ExportOptions::default())?;
    let identity_json = serde_json::to_string(identity)?;
    tx.execute(
        "UPDATE photos SET recipe=?1, export_options=?2, identity=?3, edited_at='2026-01-01 00:00:00'
         WHERE id=?4",
        rusqlite::params![recipe_json, export_json, identity_json, photo.0],
    )?;
    Ok(())
}

#[test]
fn save_edit_rechecks_protected_edit_inside_write_transaction() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW"])?;
    let (id, file) = photos[0].clone();
    let source = Identity::read(&file)?;
    let other_identity = Identity {
        size: source.size + 99,
        modified_ns: source.modified_ns,
        prefix_hash: "other-photo-hash".into(),
    };
    let cat = Catalog::open(&catalog_path)?;

    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| write_edit_in_tx(tx, id, &other_identity, 2.5),
        move |cat| {
            cat.save_edit(
                id,
                &file,
                &source,
                &recipe(0.5),
                &ExportOptions::default(),
                HistoryUpdate::Keep,
            )
        },
    )?;

    assert!(hit_busy, "save_edit must serialize via busy_handler");
    let err = result.expect_err("must refuse overwriting a concurrently committed protected edit");
    assert!(
        err.is::<rawmakase_model::error::Changed>(),
        "expected Changed protection error, got: {err:#}"
    );
    let check = Catalog::open(&catalog_path)?;
    assert_eq!(
        check
            .edit_record(id)?
            .saved_for(&other_identity)?
            .expect("protected edit must remain intact")
            .recipe
            .exposure,
        2.5
    );
    Ok(())
}

#[test]
fn clear_edit_rechecks_protected_edit_inside_write_transaction() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW"])?;
    let (id, file) = photos[0].clone();
    let source = Identity::read(&file)?;
    let other_identity = Identity {
        size: source.size + 77,
        modified_ns: source.modified_ns,
        prefix_hash: "other-photo-hash".into(),
    };
    let cat = Catalog::open(&catalog_path)?;

    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| write_edit_in_tx(tx, id, &other_identity, 1.75),
        move |cat| {
            cat.change_edits(&[EditChange::Clear(EditToClear {
                id,
                original: file.as_path().into(),
                source: &source,
            })])
        },
    )?;

    assert!(
        hit_busy,
        "change_edits(Clear) must serialize via busy_handler"
    );
    let err = result.expect_err("must refuse clearing a concurrently committed protected edit");
    assert!(
        err.is::<rawmakase_model::error::Changed>(),
        "expected Changed protection error, got: {err:#}"
    );
    let check = Catalog::open(&catalog_path)?;
    assert_eq!(
        check
            .edit_record(id)?
            .saved_for(&other_identity)?
            .expect("protected edit must not be cleared")
            .recipe
            .exposure,
        1.75
    );
    Ok(())
}

#[test]
fn save_edit_reads_file_identity_outside_write_transaction() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW"])?;
    let (id, file) = photos[0].clone();
    let source = Identity::read(&file)?;

    // When the worker reaches `BEGIN IMMEDIATE` (busy_handler), disk identity
    // was already read; removing the file while paused proves no file I/O runs
    // inside the write transaction.
    let cat = Catalog::open(&catalog_path)?;
    let file_for_worker = file.clone();
    let source_for_worker = source.clone();
    let file_to_delete = file.clone();

    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |_| {
            std::fs::remove_file(&file_to_delete)?;
            Ok(())
        },
        move |cat| {
            cat.save_edit(
                id,
                &file_for_worker,
                &source_for_worker,
                &recipe(0.75),
                &ExportOptions::default(),
                HistoryUpdate::Keep,
            )
        },
    )?;

    assert!(hit_busy, "save_edit must reach write_immediate");
    result?;
    let check = Catalog::open(&catalog_path)?;
    assert_eq!(
        check
            .edit_record(id)?
            .saved_for(&source)?
            .expect("saved edit present")
            .recipe
            .exposure,
        0.75
    );

    // Conversely, when the file is already absent before save_edit begins, it
    // fails before touching SQLite's write lock.
    let cat = Catalog::open(&catalog_path)?;
    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |_| Ok(()),
        move |cat| {
            cat.save_edit(
                id,
                &file,
                &source,
                &recipe(1.0),
                &ExportOptions::default(),
                HistoryUpdate::Keep,
            )
        },
    )?;
    assert!(
        !hit_busy,
        "missing file must fail before acquiring SQLite write lock"
    );
    assert!(result.is_err());
    Ok(())
}

#[test]
fn follow_rewritten_file_serializes_with_concurrent_writer() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW"])?;
    let (id, file) = photos[0].clone();
    let was = Identity::read(&file)?;
    {
        let mut setup = Catalog::open(&catalog_path)?;
        setup.save_edit(
            id,
            &file,
            &was,
            &recipe(0.5),
            &ExportOptions::default(),
            HistoryUpdate::Keep,
        )?;
    }
    let now = Identity {
        size: was.size + 10,
        modified_ns: was.modified_ns + 1,
        prefix_hash: "rewritten-hash".into(),
    };
    let cat = Catalog::open(&catalog_path)?;
    let now_worker = now.clone();

    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| {
            tx.execute("UPDATE photos SET rating=3 WHERE id=?1", [id.0])?;
            Ok(())
        },
        move |cat| cat.follow_rewritten_file(id, &was, &now_worker),
    )?;

    assert!(
        hit_busy,
        "follow_rewritten_file must use write_immediate rather than deferred upgrade"
    );
    assert!(result?, "follow_rewritten_file should refresh the identity");
    let check = Catalog::open(&catalog_path)?;
    assert_eq!(
        check
            .edit_record(id)?
            .saved_for(&now)?
            .unwrap()
            .recipe
            .exposure,
        0.5
    );
    Ok(())
}

#[test]
fn change_edits_if_serializes_with_concurrent_writer_and_handles_deleted_photo() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW", "b.ARW"])?;
    let (a, a_path) = photos[0].clone();
    let (b, _b_path) = photos[1].clone();
    let a_id = Identity::read(&a_path)?;
    let fp = Catalog::open(&catalog_path)?.photo_fingerprint(a)?.unwrap();

    // Unrelated write on `b`: `change_edits_if` for `a` must serialize cleanly
    // instead of failing a deferred read-to-write lock upgrade with SQLITE_BUSY.
    let cat = Catalog::open(&catalog_path)?;
    let a_path_w = a_path.clone();
    let a_id_w = a_id.clone();
    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| {
            tx.execute("UPDATE photos SET rating=4 WHERE id=?1", [b.0])?;
            Ok(())
        },
        move |cat| {
            let r = recipe(0.8);
            let export = ExportOptions::default();
            let edit = EditToSave {
                id: a,
                original: a_path_w.as_path().into(),
                source: &a_id_w,
                recipe: &r,
                export: &export,
                history: HistoryUpdate::Keep,
            };
            cat.change_edits_if(&[(&fp, EditChange::Save(&edit))], &|| true)
        },
    )?;

    assert!(
        hit_busy,
        "change_edits_if must use write_immediate rather than deferred upgrade"
    );
    assert_eq!(result?, Some(vec![Conditional::Written]));

    // Concurrent deletion of a virtual copy: `change_edits_if` must report
    // `Conditional::Moved` rather than failing with a missing-row DB error.
    let copy = {
        let mut setup = Catalog::open(&catalog_path)?;
        setup.create_virtual_copy(a)?
    };
    let copy_fp = Catalog::open(&catalog_path)?
        .photo_fingerprint(copy)?
        .unwrap();
    let cat = Catalog::open(&catalog_path)?;
    let a_path_w = a_path.clone();
    let a_id_w = a_id.clone();
    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| {
            tx.execute("DELETE FROM local_edits WHERE photo=?1", [copy.0])?;
            tx.execute("DELETE FROM develop_history WHERE photo=?1", [copy.0])?;
            tx.execute("DELETE FROM stack_photos WHERE photo=?1", [copy.0])?;
            tx.execute("DELETE FROM photos WHERE id=?1", [copy.0])?;
            Ok(())
        },
        move |cat| {
            let r = recipe(1.2);
            let export = ExportOptions::default();
            let edit = EditToSave {
                id: copy,
                original: a_path_w.as_path().into(),
                source: &a_id_w,
                recipe: &r,
                export: &export,
                history: HistoryUpdate::Keep,
            };
            cat.change_edits_if(&[(&copy_fp, EditChange::Save(&edit))], &|| true)
        },
    )?;
    assert!(hit_busy);
    assert_eq!(result?, Some(vec![Conditional::Moved]));

    // A photo whose fingerprint matches `expected` but whose stored edit is
    // bound to another file must still be refused inside `write_immediate`,
    // rolling back earlier photos in the same batch.
    let mut check = Catalog::open(&catalog_path)?;
    let b_path = photos[1].1.clone();
    let b_id = Identity::read(&b_path)?;
    let other_identity = Identity {
        size: b_id.size + 42,
        modified_ns: b_id.modified_ns,
        prefix_hash: "different-photo".into(),
    };
    {
        let tx = check.db_mut_for_tests().transaction()?;
        write_edit_in_tx(&tx, b, &other_identity, 3.0)?;
        tx.commit()?;
    }
    let a_fp_now = check.photo_fingerprint(a)?.unwrap();
    let b_fp_now = check.photo_fingerprint(b)?.unwrap();
    let r = recipe(1.5);
    let export = ExportOptions::default();
    let edit_a = EditToSave {
        id: a,
        original: a_path.as_path().into(),
        source: &a_id,
        recipe: &r,
        export: &export,
        history: HistoryUpdate::Keep,
    };
    let edit_b = EditToSave {
        id: b,
        original: b_path.as_path().into(),
        source: &b_id,
        recipe: &r,
        export: &export,
        history: HistoryUpdate::Keep,
    };
    let err = check
        .change_edits_if(
            &[
                (&a_fp_now, EditChange::Save(&edit_a)),
                (&b_fp_now, EditChange::Save(&edit_b)),
            ],
            &|| true,
        )
        .expect_err("protected edit with matching fingerprint must fail");
    assert!(err.is::<rawmakase_model::error::Changed>(), "{err:#}");
    // Photo `a` must have been rolled back to 0.8 and `b` kept at 3.0.
    assert_eq!(check.load_edit(a, &a_path)?.unwrap().recipe.exposure, 0.8);
    assert_eq!(
        check
            .edit_record(b)?
            .saved_for(&other_identity)?
            .unwrap()
            .recipe
            .exposure,
        3.0
    );
    Ok(())
}

#[test]
fn create_virtual_copy_serializes_copy_names_and_photo_ids() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW"])?;
    let master = photos[0].0;
    let cat = Catalog::open(&catalog_path)?;

    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| {
            let next: i64 = tx.query_row("SELECT max(id) + 1 FROM photos", [], |r| r.get(0))?;
            tx.execute(
                "INSERT INTO meta(key, value) VALUES ('photo_id_high', ?1)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [next.to_string()],
            )?;
            tx.execute(
                "INSERT INTO photos(id,folder,filename,original_path,copy_name,master_id)
                 SELECT ?1,folder,filename,original_path,'Copy 1',?2 FROM photos WHERE id=?2",
                rusqlite::params![next, master.0],
            )?;
            Ok(())
        },
        move |cat| cat.create_virtual_copy(master),
    )?;

    assert!(
        hit_busy,
        "create_virtual_copy must serialize via write_immediate"
    );
    let copy_id = result?;
    let check = Catalog::open(&catalog_path)?;
    let copies: Vec<(PhotoId, String, Option<PhotoId>)> = check
        .photos()?
        .into_iter()
        .filter(|p| p.master == Some(master))
        .map(|p| (p.id, p.copy_name, p.master))
        .collect();
    assert_eq!(copies.len(), 2);
    let created = copies.iter().find(|(id, _, _)| *id == copy_id).unwrap();
    assert_eq!(
        created.1, "Copy 2",
        "concurrent virtual copy must not reuse Copy 1: {copies:?}"
    );
    Ok(())
}

#[test]
fn create_virtual_copy_rechecks_master_inside_write_transaction() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW"])?;
    let master = photos[0].0;
    let c1 = {
        let mut setup = Catalog::open(&catalog_path)?;
        setup.create_virtual_copy(master)?
    };
    let cat = Catalog::open(&catalog_path)?;

    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| promote_in_tx(tx, c1, master, "Copy 1"),
        move |cat| cat.create_virtual_copy(c1),
    )?;

    assert!(hit_busy);
    let c2 = result?;
    let check = Catalog::open(&catalog_path)?;
    let c2_photo = check.photos()?.into_iter().find(|p| p.id == c2).unwrap();
    assert_eq!(
        c2_photo.master,
        Some(c1),
        "copy created from concurrently promoted master must point to the new master, not the former master"
    );
    Ok(())
}

#[test]
fn set_copy_as_master_rechecks_master_inside_write_transaction() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW"])?;
    let master = photos[0].0;
    let (c1, c2) = {
        let mut setup = Catalog::open(&catalog_path)?;
        let c1 = setup.create_virtual_copy(master)?;
        let c2 = setup.create_virtual_copy(master)?;
        (c1, c2)
    };
    // Case A: the same copy `c1` is promoted concurrently. The second call must
    // fail with "already the master" and preserve `c1`'s import facts.
    let cat = Catalog::open(&catalog_path)?;
    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| promote_in_tx(tx, c1, master, "Copy 1"),
        move |cat| cat.set_copy_as_master(c1),
    )?;
    assert!(hit_busy);
    let err = result.expect_err("must refuse promoting a photo that is already master");
    assert!(
        err.to_string().contains("already the master"),
        "unexpected error: {err:#}"
    );
    let check = Catalog::open(&catalog_path)?;
    assert!(
        check.import_facts(c1)?.is_some(),
        "concurrent duplicate set_copy_as_master must not wipe the new master's import facts"
    );

    // Case B: sibling `c2` is promoted while `master` (now a copy of `c1`) is
    // being promoted concurrently. Only ONE photo in the family may end up with
    // `master_id IS NULL`, and it must own `photo_import_facts`.
    let cat = Catalog::open(&catalog_path)?;
    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| promote_in_tx(tx, c2, c1, "Copy 2"),
        move |cat| cat.set_copy_as_master(master),
    )?;
    assert!(hit_busy);
    result?;
    let check = Catalog::open(&catalog_path)?;
    let all = check.photos()?;
    let masters: Vec<PhotoId> = all
        .iter()
        .filter(|p| p.master.is_none())
        .map(|p| p.id)
        .collect();
    assert_eq!(masters, vec![master], "family must have exactly one master");
    for copy in [c1, c2] {
        let photo = all.iter().find(|p| p.id == copy).unwrap();
        assert_eq!(photo.master, Some(master));
    }
    assert!(
        check.import_facts(master)?.is_some(),
        "promoted master must inherit import facts from the true current master"
    );
    Ok(())
}

#[test]
fn set_copy_name_refuses_copy_promoted_to_master() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW"])?;
    let master = photos[0].0;
    let copy = {
        let mut setup = Catalog::open(&catalog_path)?;
        setup.create_virtual_copy(master)?
    };
    let cat = Catalog::open(&catalog_path)?;

    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| promote_in_tx(tx, copy, master, "Copy 1"),
        move |cat| cat.set_copy_name(copy, "B&W"),
    )?;

    assert!(hit_busy);
    let err = result.expect_err("must refuse naming a photo promoted to master");
    assert!(
        err.to_string().contains("Only virtual copies"),
        "unexpected error: {err:#}"
    );
    let check = Catalog::open(&catalog_path)?;
    let promoted = check.photos()?.into_iter().find(|p| p.id == copy).unwrap();
    assert_eq!(promoted.master, None);
    assert_eq!(promoted.copy_name, "");
    Ok(())
}

#[test]
fn remove_virtual_copy_refuses_copy_promoted_to_master_and_serializes() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW"])?;
    let master = photos[0].0;
    let (c1, c2) = {
        let mut setup = Catalog::open(&catalog_path)?;
        let c1 = setup.create_virtual_copy(master)?;
        let c2 = setup.create_virtual_copy(master)?;
        (c1, c2)
    };

    // Part A: concurrent promotion of `c1` to master must cause
    // `remove_virtual_copy(c1)` to refuse instead of deleting the master.
    let cat = Catalog::open(&catalog_path)?;
    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| promote_in_tx(tx, c1, master, "Copy 1"),
        move |cat| cat.remove_virtual_copy(c1),
    )?;
    assert!(hit_busy);
    let err = result.expect_err("must refuse removing a copy concurrently promoted to master");
    assert!(
        err.to_string().contains("Only virtual copies"),
        "unexpected error: {err:#}"
    );
    let check = Catalog::open(&catalog_path)?;
    assert!(
        check
            .photos()?
            .iter()
            .any(|p| p.id == c1 && p.master.is_none()),
        "promoted master must stay intact"
    );

    // Part B: removing a still-virtual copy (`c2`) while another writer holds
    // `BEGIN IMMEDIATE` must serialize via `busy_handler` instead of failing a
    // deferred read-to-write lock upgrade in `photo_ids::reserve`.
    let cat = Catalog::open(&catalog_path)?;
    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| {
            tx.execute("UPDATE photos SET rating=5 WHERE id=?1", [c1.0])?;
            Ok(())
        },
        move |cat| cat.remove_virtual_copy(c2),
    )?;
    assert!(hit_busy);
    result?;
    let check = Catalog::open(&catalog_path)?;
    assert!(!check.photos()?.iter().any(|p| p.id == c2));
    Ok(())
}

#[test]
fn add_folder_and_remove_folders_serialize_with_concurrent_writer() -> Result<()> {
    let (dir, catalog_path, _folder, photos) = catalog(&["a.ARW"])?;
    let second_dir = dir.path().join("second");
    std::fs::create_dir(&second_dir)?;
    std::fs::write(second_dir.join("b.ARW"), b"fixture b")?;
    let first_photo = photos[0].0;

    // `add_folder` allocates photo ids inside `write_new_photos`; it must
    // serialize cleanly instead of hitting deferred-upgrade SQLITE_BUSY.
    let cat = Catalog::open(&catalog_path)?;
    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| {
            tx.execute("UPDATE photos SET rating=2 WHERE id=?1", [first_photo.0])?;
            Ok(())
        },
        move |cat| cat.add_folder(&second_dir),
    )?;
    assert!(hit_busy, "add_folder must serialize via write_immediate");
    assert_eq!(result?, 1);

    let check = Catalog::open(&catalog_path)?;
    let second_folder_id = check
        .folders()?
        .into_iter()
        .find(|f| f.path.ends_with("second"))
        .unwrap()
        .id;

    // `remove_folders` reserves photo ids before deleting rows; it must also
    // serialize cleanly via write_immediate.
    let cat = Catalog::open(&catalog_path)?;
    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        |tx| {
            tx.execute("UPDATE photos SET rating=3 WHERE id=?1", [first_photo.0])?;
            Ok(())
        },
        move |cat| cat.remove_folders(&[second_folder_id]),
    )?;
    assert!(
        hit_busy,
        "remove_folders must serialize via write_immediate"
    );
    assert_eq!(result?.len(), 1);
    Ok(())
}

/// A read's write takes the write lock before it checks each photo's edit:
/// another window saving a photo in between makes that photo skipped and
/// listed, not the whole read fail on a stale snapshot.
#[test]
fn read_metadata_edits_serialize_with_concurrent_writer() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW", "b.ARW"])?;
    let (a, file_a) = photos[0].clone();
    let (b, file_b) = photos[1].clone();
    let source_a = Identity::read(&file_a)?;
    let cat = Catalog::open(&catalog_path)?;
    let states: std::collections::HashMap<_, _> =
        [(a, cat.edit_state(a)?), (b, cat.edit_state(b)?)].into();
    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        move |tx| write_edit_in_tx(tx, a, &source_a, 2.5),
        move |cat| {
            let sources = [Identity::read(&file_a)?, Identity::read(&file_b)?];
            let read = recipe(0.5);
            let export = ExportOptions::default();
            let edits: Vec<_> = [(a, &file_a), (b, &file_b)]
                .into_iter()
                .zip(&sources)
                .map(|((id, file), source)| EditToSave {
                    id,
                    original: file.into(),
                    source,
                    recipe: &read,
                    export: &export,
                    history: HistoryUpdate::Keep,
                })
                .collect();
            let reads = vec![
                (a, file_a.clone(), FileMetadata::default()),
                (b, file_b.clone(), FileMetadata::default()),
            ];
            cat.apply_file_metadata_with_edits(
                &reads,
                &[],
                Merge::Overwrite,
                None,
                edits
                    .iter()
                    .map(crate::catalog::PreparedEdit::new)
                    .collect::<Result<_>>()?,
                &states,
                &|_| None,
            )
        },
    )?;
    assert!(
        hit_busy,
        "the read's write must wait for the lock: {:?}",
        result.as_ref().err()
    );
    let written = result?;
    assert_eq!(written.report.changed, [photos[0].1.clone()]);
    assert_eq!(written.changed, [a]);
    let check = Catalog::open(&catalog_path)?;
    let exposure = |id, file: &Path| -> Result<f32> {
        Ok(check.load_edit(id, file)?.unwrap().recipe.exposure)
    };
    assert_eq!(exposure(a, &photos[0].1)?, 2.5);
    assert_eq!(exposure(b, &photos[1].1)?, 0.5);
    Ok(())
}

/// Undo of a read takes the write lock before it checks each photo's edit:
/// another window saving the photo in between keeps that edit, and the Undo
/// doesn't fail on a lock it can't upgrade.
#[test]
fn undoing_a_read_serializes_with_concurrent_writer() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW"])?;
    let (a, file_a) = photos[0].clone();
    let source_a = Identity::read(&file_a)?;
    let cat = Catalog::open(&catalog_path)?;
    let values = cat.metadata_snapshot(&[a])?;
    let before = cat.edit_row_snapshots(&[a])?;
    // The read's edit, as its write left it.
    let mut other = Connection::open(&catalog_path)?;
    let tx = other.transaction()?;
    write_edit_in_tx(&tx, a, &source_a, 0.5)?;
    tx.commit()?;
    let after = cat.edit_row_snapshots(&[a])?;
    let (hit_busy, result) = run_against_immediate_blocker(
        &catalog_path,
        cat,
        move |tx| write_edit_in_tx(tx, a, &source_a, 2.5),
        move |cat| cat.restore_metadata_with_edits(&values, &values, &[], &[], &before, &after),
    )?;
    assert!(
        hit_busy,
        "the Undo must wait for the lock: {:?}",
        result.as_ref().err()
    );
    assert_eq!(result?, [a]);
    let check = Catalog::open(&catalog_path)?;
    assert_eq!(check.load_edit(a, &file_a)?.unwrap().recipe.exposure, 2.5);
    Ok(())
}

/// A photo whose write ends the whole transaction (a full disk, say) stops
/// the read: the photos after it are not written outside the transaction.
#[test]
fn a_read_whose_transaction_is_lost_writes_nothing_more() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW", "b.ARW"])?;
    let (a, file_a) = photos[0].clone();
    let (b, file_b) = photos[1].clone();
    let mut cat = Catalog::open(&catalog_path)?;
    cat.db_for_tests().execute_batch(&format!(
        "CREATE TEMP TRIGGER lost BEFORE UPDATE ON photos WHEN NEW.id = {}
         BEGIN SELECT RAISE(ROLLBACK, 'disk full'); END;",
        a.0
    ))?;
    let rated = |rating: i32| FileMetadata {
        descriptive: crate::xmp::descriptive::Read {
            rating: Some(rating),
            ..Default::default()
        },
        develop: None,
        sidecar_only: false,
    };
    let reads = vec![(a, file_a, rated(3)), (b, file_b, rated(4))];
    let written = cat.apply_file_metadata_with_edits(
        &reads,
        &[],
        Merge::Overwrite,
        None,
        Vec::new(),
        &Default::default(),
        &|_| None,
    );
    assert!(written.is_err());
    let check = Catalog::open(&catalog_path)?;
    let rating = |id: PhotoId| {
        check
            .photos()
            .unwrap()
            .iter()
            .find(|p| p.id == id)
            .unwrap()
            .rating
    };
    assert_eq!((rating(a), rating(b)), (0, 0));
    Ok(())
}

/// A read gives what it changed of each photo's descriptive metadata as its
/// write found and left it, the location the camera gave included, and
/// nothing of a photo it changed only the rating of.
#[test]
fn a_read_gives_the_metadata_its_write_changed() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW", "b.ARW"])?;
    let (a, file_a) = photos[0].clone();
    let (b, file_b) = photos[1].clone();
    let mut cat = Catalog::open(&catalog_path)?;
    let read = |read: crate::xmp::descriptive::Read| FileMetadata {
        descriptive: read,
        develop: None,
        sidecar_only: false,
    };
    let location = crate::metadata::Location::At {
        lat: 1.,
        lon: 2.,
        alt: None,
    };
    let written = cat.apply_file_metadata_with_edits(
        &[
            (
                a,
                file_a,
                read(crate::xmp::descriptive::Read {
                    rating: Some(3),
                    ..Default::default()
                }),
            ),
            (
                b,
                file_b,
                read(crate::xmp::descriptive::Read {
                    title: Some(crate::metadata::Value::Set(crate::metadata::LangAlt::new(
                        "Harbour",
                    ))),
                    ..Default::default()
                }),
            ),
        ],
        &[(b, location.clone())],
        Merge::Overwrite,
        None,
        Vec::new(),
        &Default::default(),
        &|_| None,
    )?;
    assert_eq!(written.metadata.len(), 1);
    let (before, after) = &written.metadata[0];
    assert_eq!(before.photo, b);
    assert_eq!(before.descriptive.title, None);
    assert!(after.descriptive.title.is_some());
    assert_eq!(after.descriptive.location, Some(location));
    assert_eq!(&cat.metadata_snapshot(&[b])?[0], after);
    Ok(())
}

/// A photo's file is checked just before that photo is written: one changed
/// while another's is checked is left as it was, its location too.
#[test]
fn a_read_checks_each_file_just_before_writing_its_photo() -> Result<()> {
    let (_dir, catalog_path, _folder, mut photos) = catalog(&["a.ARW", "b.ARW"])?;
    // a comes first by id, b first in the read.
    photos.sort_by_key(|(id, _)| *id);
    let (a, file_a) = photos[0].clone();
    let (b, file_b) = photos[1].clone();
    let mut cat = Catalog::open(&catalog_path)?;
    let rated = |rating| FileMetadata {
        descriptive: crate::xmp::descriptive::Read {
            rating: Some(rating),
            ..Default::default()
        },
        develop: None,
        sidecar_only: false,
    };
    let read_len = std::fs::metadata(&file_a)?.len();
    let files = |id: PhotoId| {
        if id == b {
            // Another program rewrites a while b is checked.
            std::fs::write(&file_a, vec![0; read_len as usize + 1]).unwrap();
            return None;
        }
        (std::fs::metadata(&file_a).unwrap().len() != read_len)
            .then(|| (file_a.clone(), "changed".to_owned()))
    };
    let location = crate::metadata::Location::At {
        lat: 1.,
        lon: 2.,
        alt: None,
    };
    let written = cat.apply_file_metadata_with_edits(
        // a twice: a photo refused stays refused.
        &[
            (b, file_b, rated(2)),
            (a, file_a.clone(), rated(3)),
            (a, file_a.clone(), rated(4)),
        ],
        &[(a, location.clone()), (a, location)],
        Merge::Overwrite,
        None,
        Vec::new(),
        &Default::default(),
        &files,
    )?;
    assert_eq!(written.failed, vec![a]);
    assert_eq!(written.ratings.len(), 1);
    assert_eq!(written.ratings[0].1.0, b);
    assert!(written.metadata.iter().all(|(before, _)| before.photo != a));
    let rating = cat
        .photos()?
        .into_iter()
        .find(|p| p.id == a)
        .unwrap()
        .rating;
    assert_eq!(rating, 0);
    assert_eq!(cat.metadata_snapshot(&[a])?[0].descriptive.location, None);
    Ok(())
}

/// A photo's location is written with the rest of it, right after its file is
/// checked, not once other photos' files have been.
#[test]
fn a_reads_location_is_written_with_its_photo() -> Result<()> {
    let (_dir, catalog_path, _folder, photos) = catalog(&["a.ARW", "b.ARW"])?;
    let (a, file_a) = photos[0].clone();
    let (b, file_b) = photos[1].clone();
    let mut cat = Catalog::open(&catalog_path)?;
    let checked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let (now, log) = (checked.clone(), written.clone());
    cat.db_mut_for_tests().update_hook(Some(
        move |_: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
            if table == "photo_location" {
                log.lock()
                    .unwrap()
                    .push(now.load(std::sync::atomic::Ordering::SeqCst));
            }
        },
    ))?;
    let rated = |rating| FileMetadata {
        descriptive: crate::xmp::descriptive::Read {
            rating: Some(rating),
            ..Default::default()
        },
        develop: None,
        ..Default::default()
    };
    cat.apply_file_metadata_with_edits(
        &[(a, file_a, rated(2)), (b, file_b, rated(3))],
        &[(
            a,
            crate::metadata::Location::At {
                lat: 1.,
                lon: 2.,
                alt: None,
            },
        )],
        Merge::Overwrite,
        None,
        Vec::new(),
        &Default::default(),
        &|_| {
            checked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            None
        },
    )?;
    cat.db_mut_for_tests()
        .update_hook(None::<fn(rusqlite::hooks::Action, &str, &str, i64)>)?;
    let written = written.lock().unwrap().clone();
    assert!(!written.is_empty());
    assert!(written.iter().all(|&n| n == 1), "{written:?}");
    Ok(())
}
