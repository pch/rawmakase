//! The boundary's guarantees: reads can't write, a snapshot sees one state,
//! failed writes leave nothing, and a Lightroom catalog is always detached.
use super::*;
use crate::catalog::value::row;

/// A new catalog file in a temporary folder, open, with one photo row.
fn catalog() -> Result<(tempfile::TempDir, std::path::PathBuf, Db)> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Boundary.rawmakase");
    Db::create(&path)?;
    let mut db = Db::open(&CatalogLocation::File(path.clone()))?;
    db.write(|w| {
        w.execute(
            sql!("INSERT INTO roots(id, original_path) VALUES (1, '/photos')"),
            &[],
        )?;
        w.execute(
            sql!("INSERT INTO folders(id, root, relative_path) VALUES (1, 1, '')"),
            &[],
        )?;
        w.execute(
            sql!(
                "INSERT INTO photos(id, folder, filename, original_path, rating)
                 VALUES (1, 1, 'a.dng', '/photos/a.dng', 1)"
            ),
            &[],
        )
    })?;
    Ok((dir, path, db))
}

fn rating(db: &impl Reads) -> Result<i64> {
    db.read_one(sql!("SELECT rating FROM photos WHERE id=1"), &[])
}

#[test]
fn reads_refuse_statements_that_write() -> Result<()> {
    let (_dir, _, db) = catalog()?;
    let update = sql!("UPDATE photos SET rating=5 WHERE id=1 RETURNING rating");
    let error = db.read::<i64>(update, &[]).unwrap_err();
    assert!(error.to_string().contains("A read can't write"), "{error}");
    assert!(db.read_optional::<i64>(update, &[]).is_err());
    let error = db.snapshot(|s| s.read::<i64>(update, &[])).unwrap_err();
    assert!(error.to_string().contains("A read can't write"), "{error}");
    assert_eq!(rating(&db)?, 1);
    Ok(())
}

#[test]
fn a_snapshot_sees_one_state_while_another_connection_writes() -> Result<()> {
    let (_dir, path, db) = catalog()?;
    // No busy timeout: a write that has to wait fails at once.
    let other = Connection::open(&path)?;
    other.busy_timeout(Duration::ZERO)?;
    let (first, attempt, second) = db.snapshot(|s| {
        let first = rating(s)?;
        let attempt = other.execute("UPDATE photos SET rating=4 WHERE id=1", []);
        Ok((first, attempt, rating(s)?))
    })?;
    let busy = attempt.unwrap_err();
    assert_eq!(
        busy.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy),
        "{busy}"
    );
    assert_eq!((first, second), (1, 1));
    // Once it ends, the other connection writes as usual.
    other.execute("UPDATE photos SET rating=4 WHERE id=1", [])?;
    assert_eq!(rating(&db)?, 4);
    Ok(())
}

/// A write that reads first waits for another connection's write to end, as
/// one that writes first does: an import adds photos on its own connection
/// while the Library changes others.
#[test]
fn a_write_that_begins_by_reading_waits_for_another_connection() -> Result<()> {
    let (_dir, path, mut db) = catalog()?;
    let mut other = Connection::open(&path)?;
    let held = other.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    held.execute("UPDATE photos SET rating=4 WHERE id=1", [])?;
    let (started, wait) = std::sync::mpsc::channel();
    let seen = std::thread::scope(|s| {
        let write = s.spawn(move || {
            started.send(()).unwrap();
            db.write(|w| {
                let before = rating(w)?;
                w.execute(sql!("UPDATE photos SET rating=5 WHERE id=1"), &[])?;
                Ok(before)
            })
        });
        wait.recv().unwrap();
        // Long enough for the write to begin, and short of its timeout.
        std::thread::sleep(Duration::from_millis(200));
        held.commit().unwrap();
        write.join().unwrap()
    })?;
    assert_eq!(seen, 4, "it read what the other connection wrote");
    Ok(())
}

/// Opening the catalog waits for a commit under way on another connection.
#[test]
fn a_catalog_opens_while_another_connection_commits() -> Result<()> {
    let (_dir, path, db) = catalog()?;
    drop(db);
    let mut other = Connection::open(&path)?;
    // As a commit holds it: nobody reads meanwhile.
    let held = other.transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)?;
    let (started, wait) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        let open = s.spawn(move || {
            started.send(()).unwrap();
            let location = CatalogLocation::File(path);
            Db::open_read_only(&location)?;
            Db::open(&location).map(drop)
        });
        wait.recv().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        held.commit().unwrap();
        open.join().unwrap()
    })
}

#[test]
fn a_failed_write_leaves_nothing_and_a_failed_savepoint_only_its_own() -> Result<()> {
    let (_dir, _, mut db) = catalog()?;
    let failed: Result<()> = db.write(|w| {
        w.execute(sql!("UPDATE photos SET rating=2 WHERE id=1"), &[])?;
        anyhow::bail!("refused")
    });
    assert!(failed.is_err());
    assert_eq!(rating(&db)?, 1);

    db.write(|w| {
        w.execute(sql!("UPDATE photos SET rating=2 WHERE id=1"), &[])?;
        let inner: Result<()> = w.savepoint(|w| {
            w.execute(sql!("UPDATE photos SET rating=3 WHERE id=1"), &[])?;
            anyhow::bail!("refused")
        });
        assert!(inner.is_err());
        assert_eq!(rating(w)?, 2);
        w.savepoint(|w| w.execute(sql!("UPDATE photos SET label='kept' WHERE id=1"), &[]))?;
        Ok(())
    })?;
    assert_eq!(rating(&db)?, 2);
    let label: String = db.read_one(sql!("SELECT label FROM photos WHERE id=1"), &[])?;
    assert_eq!(label, "kept");
    Ok(())
}

#[test]
fn new_rows_return_their_ids() -> Result<()> {
    let (_dir, _, mut db) = catalog()?;
    let id: crate::ids::RootId = db.write(|w| {
        w.insert_returning_id(
            sql!("INSERT INTO roots(original_path) VALUES (?) RETURNING id"),
            &[&"/more"],
        )
    })?;
    row! {
        struct Root {
            id: crate::ids::RootId,
            path: String,
        }
    }
    let root: Root = db.read_one(
        sql!("SELECT id, original_path FROM roots WHERE id=?"),
        &[&id],
    )?;
    assert_eq!((root.id, root.path.as_str()), (id, "/more"));
    Ok(())
}

/// Whether a database is attached as `lr`.
fn attached(db: &Db) -> Result<bool> {
    Ok(db.connection().query_row(
        "SELECT count(*) FROM pragma_database_list WHERE name='lr'",
        [],
        |r| r.get::<_, i64>(0),
    )? > 0)
}

#[test]
fn a_lightroom_catalog_is_detached_whatever_its_import_does() -> Result<()> {
    let (dir, _, mut db) = catalog()?;
    let lightroom = dir.path().join("Lightroom.lrcat");
    Connection::open(&lightroom)?.execute_batch("CREATE TABLE Adobe_images(id_local INTEGER)")?;

    let tables = db.with_lightroom(&lightroom, |lr| {
        lr.write()
            .execute(sql!("UPDATE photos SET rating=2 WHERE id=1"), &[])?;
        Ok((lr.has_table("Adobe_images")?, lr.has_table("Missing")?))
    })?;
    assert_eq!(tables, (true, false));
    assert!(!attached(&db)?);
    assert_eq!(rating(&db)?, 2);

    let failed: Result<()> = db.with_lightroom(&lightroom, |lr| {
        lr.write()
            .execute(sql!("UPDATE photos SET rating=3 WHERE id=1"), &[])?;
        anyhow::bail!("refused")
    });
    assert!(failed.is_err());
    assert!(!attached(&db)?);
    assert_eq!(rating(&db)?, 2);

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        db.with_lightroom(&lightroom, |lr| -> Result<()> {
            lr.write()
                .execute(sql!("UPDATE photos SET rating=4 WHERE id=1"), &[])?;
            panic!("import failed")
        })
    }));
    assert!(panicked.is_err());
    assert!(!attached(&db)?);
    assert_eq!(rating(&db)?, 2);
    Ok(())
}

#[test]
fn a_unit_test_catalog_does_not_flush_every_commit() -> Result<()> {
    // Fault matrices rebuild a catalog per injected fault. The fault is a
    // panic in this process, so synchronous=OFF (0) is enough on the
    // connection that recovery reopens. FULL is what made those matrices
    // take tens of minutes on NTFS. Shipping opens are compiled without
    // `cfg(test)` and stay FULL; this test only runs as a unit test.
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Flush.rawmakase");
    Db::create(&path)?;
    let db = Db::open(&CatalogLocation::File(path))?;
    let mode: i64 = db
        .connection()
        .query_row("PRAGMA synchronous", [], |r| r.get(0))?;
    assert_eq!(mode, 0);
    Ok(())
}

#[test]
fn cancellable_read_only_aborts_on_cancel_and_interrupt() -> Result<()> {
    let (_dir, path, mut writer) = catalog()?;
    let location = CatalogLocation::File(path.clone());
    // Insert enough rows for a scan to cross the row cancel check.
    writer.write(|w| {
        for i in 2..=2000i64 {
            let name = format!("p{i}.dng");
            let orig = format!("/photos/{name}");
            w.execute(
                sql!(
                    "INSERT INTO photos(id, folder, filename, original_path, rating)
                     VALUES (?, 1, ?, ?, 0)"
                ),
                &[&i, &name, &orig],
            )?;
        }
        Ok(())
    })?;

    // Already cancelled before opening.
    let pre_cancelled = Arc::new(AtomicBool::new(true));
    let err = Db::open_read_only_cancellable(&location, pre_cancelled)
        .err()
        .expect("pre-cancelled open must fail");
    assert!(err.is::<rawmakase_cancel::Cancelled>(), "{err:#}");

    // Cancelled after opening: next read returns Cancelled without touching SQLite.
    let flag = Arc::new(AtomicBool::new(false));
    let (ro, interrupt) = Db::open_read_only_cancellable(&location, flag)?;
    let count: i64 = ro.read_one(sql!("SELECT count(*) FROM photos"), &[])?;
    assert_eq!(count, 2000);
    interrupt.cancel();
    let err = ro
        .read::<i64>(sql!("SELECT id FROM photos"), &[])
        .unwrap_err();
    assert!(err.is::<rawmakase_cancel::Cancelled>(), "{err:#}");

    // Unsupported future version is refused on read-only open.
    Connection::open(&path)?.execute_batch(&format!("PRAGMA user_version={}", NEWEST + 1))?;
    let err = Db::open_read_only_cancellable(&location, Arc::new(AtomicBool::new(false)))
        .err()
        .expect("future version must be refused");
    assert!(
        err.to_string()
            .contains("Unsupported RAWmakase catalog version"),
        "{err:#}"
    );
    Ok(())
}

#[test]
fn interrupting_active_read_only_scan_unblocks_concurrent_writer() -> Result<()> {
    let (_dir, path, mut writer) = catalog()?;
    let location = CatalogLocation::File(path);
    writer.write(|w| {
        for i in 2..=1000i64 {
            let name = format!("p{i}.dng");
            let orig = format!("/photos/{name}");
            w.execute(
                sql!(
                    "INSERT INTO photos(id, folder, filename, original_path, rating)
                     VALUES (?, 1, ?, ?, 0)"
                ),
                &[&i, &name, &orig],
            )?;
        }
        Ok(())
    })?;

    let (ro, interrupt) =
        Db::open_read_only_cancellable(&location, Arc::new(AtomicBool::new(false)))?;
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let _ = started_tx.send(());
        // 3-way cross-join scan (~10^9 tuples) that holds a shared read lock
        // for many seconds unless interrupted.
        ro.read::<i64>(
            sql!("SELECT a.id FROM photos a, photos b, photos c WHERE a.id + b.id + c.id = -1"),
            &[],
        )
    });
    started_rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(20));

    let t0 = std::time::Instant::now();
    interrupt.cancel();
    writer.write(|w| w.execute(sql!("UPDATE photos SET rating=5 WHERE id=1"), &[]))?;
    let write_elapsed = t0.elapsed();
    let read_err = reader.join().unwrap().unwrap_err();
    assert!(read_err.is::<rawmakase_cancel::Cancelled>(), "{read_err:#}");
    assert!(
        write_elapsed < Duration::from_secs(1),
        "writer waited too long after interrupting reader: {write_elapsed:?}"
    );
    assert_eq!(rating(&writer)?, 5);
    Ok(())
}

#[test]
fn progress_handler_aborts_active_scan_even_without_sqlite3_interrupt() -> Result<()> {
    let (_dir, path, mut writer) = catalog()?;
    let location = CatalogLocation::File(path);
    writer.write(|w| {
        for i in 2..=1000i64 {
            let name = format!("p{i}.dng");
            let orig = format!("/photos/{name}");
            w.execute(
                sql!(
                    "INSERT INTO photos(id, folder, filename, original_path, rating)
                     VALUES (?, 1, ?, ?, 0)"
                ),
                &[&i, &name, &orig],
            )?;
        }
        Ok(())
    })?;

    let flag = Arc::new(AtomicBool::new(false));
    let (ro, _interrupt) = Db::open_read_only_cancellable(&location, Arc::clone(&flag))?;
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let _ = started_tx.send(());
        // 3-way cross-join (~10^9 tuples) produces zero rows so only the
        // progress handler can abort it once it has entered sqlite3_step.
        ro.read::<i64>(
            sql!("SELECT a.id FROM photos a, photos b, photos c WHERE a.id + b.id + c.id = -1"),
            &[],
        )
    });
    started_rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(20));

    let t0 = std::time::Instant::now();
    // Flip only the atomic flag (simulating a lost one-shot sqlite3_interrupt).
    flag.store(true, Ordering::Release);
    writer.write(|w| w.execute(sql!("UPDATE photos SET rating=4 WHERE id=1"), &[]))?;
    let write_elapsed = t0.elapsed();
    let read_err = reader.join().unwrap().unwrap_err();
    assert!(read_err.is::<rawmakase_cancel::Cancelled>(), "{read_err:#}");
    assert!(
        write_elapsed < Duration::from_secs(1),
        "writer waited too long for progress handler to abort scan: {write_elapsed:?}"
    );
    assert_eq!(rating(&writer)?, 4);
    Ok(())
}

#[test]
fn read_only_open_waits_for_brief_exclusive_writer_via_busy_timeout() -> Result<()> {
    let (_dir, path, _) = catalog()?;
    let location = CatalogLocation::File(path.clone());
    let holder = Connection::open(&path)?;
    holder.execute_batch("BEGIN EXCLUSIVE")?;
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let opener = std::thread::spawn(move || {
        let _ = ready_tx.send(());
        Db::open_read_only_cancellable(&location, Arc::new(AtomicBool::new(false)))
    });
    ready_rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(50));
    holder.execute_batch("ROLLBACK")?;
    let (ro, _interrupt) = opener.join().unwrap()?;
    assert_eq!(rating(&ro)?, 1);
    Ok(())
}

#[test]
fn cancelling_during_header_busy_wait_aborts_promptly() -> Result<()> {
    let (_dir, path, _) = catalog()?;
    let location = CatalogLocation::File(path.clone());
    let holder = Connection::open(&path)?;
    holder.execute_batch("BEGIN EXCLUSIVE")?;
    let flag = Arc::new(AtomicBool::new(false));
    let worker_flag = Arc::clone(&flag);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let opener = std::thread::spawn(move || {
        let _ = ready_tx.send(());
        Db::open_read_only_cancellable(&location, worker_flag)
    });
    ready_rx.recv().unwrap();
    std::thread::sleep(Duration::from_millis(30));

    let t0 = std::time::Instant::now();
    flag.store(true, Ordering::Release);
    let err = opener
        .join()
        .unwrap()
        .err()
        .expect("cancelled open must return Err");
    let elapsed = t0.elapsed();
    holder.execute_batch("ROLLBACK")?;
    assert!(err.is::<rawmakase_cancel::Cancelled>(), "{err:#}");
    assert!(
        elapsed < Duration::from_secs(2),
        "cancelled open waited too long on busy handler: {elapsed:?}"
    );
    Ok(())
}
