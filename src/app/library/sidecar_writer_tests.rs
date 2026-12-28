use super::sidecar_writer::*;
use crate::app::testing::*;
use crate::catalog::{
    PhotoId, SidecarNaming, SidecarSettings, SidecarWriteOutcome, write_sidecar_file,
};
use crate::catalog_session::{DescriptiveEdit, KeywordListEdit};
use crate::metadata::{LangAlt, TextField, Value};
use crate::xmp::descriptive;
use crate::xmp::sidecar::{SidecarFields, SidecarMetadata};
use anyhow::Result;
use eframe::egui;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn wait_until(mut cond: impl FnMut() -> bool, msg: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !cond() {
        assert!(Instant::now() < deadline, "{msg}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn enable_auto(e: &mut crate::app::Editor) -> Result<()> {
    let lib = e.core.library.as_mut().unwrap();
    lib.sidecar_writer_mut_for_tests()
        .set_debounce_for_tests(Duration::from_millis(40));
    lib.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::FullExtension,
    })
}

fn photo_path(e: &crate::app::Editor, id: PhotoId) -> PathBuf {
    e.core
        .library
        .as_ref()
        .unwrap()
        .photo(id)
        .unwrap()
        .path
        .clone()
}

#[test]
fn coalesces_rapid_edits_and_writes_combined_fields_without_overwriting_foreign_fields()
-> Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.ARW"])?;
    let a = ids[0];
    let path = photo_path(&e, a);
    let xmp = PathBuf::from(format!("{}.xmp", path.display()));
    // Seed an existing digiKam sidecar with a caption we won't touch in RAWmakase.
    std::fs::write(
        &xmp,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmp:Rating="1">
   <dc:description><rdf:Alt><rdf:li xml:lang="x-default">From digiKam</rdf:li></rdf:Alt></dc:description>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#,
    )?;

    enable_auto(&mut e)?;
    let lib = e.core.library.as_mut().unwrap();
    lib.set_metadata(&[(a, 4, 0, String::new())])?;
    lib.poll_sidecar_writer();
    lib.set_metadata(&[(a, 4, 1, String::new())])?;
    lib.poll_sidecar_writer();
    lib.edit_descriptive(&[a], DescriptiveEdit::Text(TextField::Title, "Dusk".into()))?;
    lib.poll_sidecar_writer();

    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "coalesced auto write did not finish",
    );

    let read = descriptive::read(&std::fs::read_to_string(&xmp)?)?;
    assert_eq!(read.rating, Some(4));
    assert_eq!(read.flag, Some(1));
    assert_eq!(read.title, Some(Value::Set(LangAlt::new("Dusk"))));
    // Untouched digiKam caption survived!
    assert_eq!(read.caption, Some(Value::Set(LangAlt::new("From digiKam"))));
    Ok(())
}

#[test]
fn bulk_keyword_rename_delete_and_undo_redo_round_trip() -> Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.ARW", "b.ARW"])?;
    enable_auto(&mut e)?;
    let (a, b) = (ids[0], ids[1]);
    let (pa, pb) = (photo_path(&e, a), photo_path(&e, b));
    let xa = PathBuf::from(format!("{}.xmp", pa.display()));
    let xb = PathBuf::from(format!("{}.xmp", pb.display()));

    let lib = e.core.library.as_mut().unwrap();
    lib.edit_descriptive(
        &[a, b],
        DescriptiveEdit::AddKeywords(vec![vec!["Trips".into(), "Japan".into()]]),
    )?;
    lib.poll_sidecar_writer();
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "initial keyword write",
    );

    // Rename ancestor "Trips" -> "Journeys".
    let trips_id = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .keywords()
        .iter()
        .find(|k| k.name == "Trips")
        .unwrap()
        .id;
    let change = e
        .core
        .library
        .as_mut()
        .unwrap()
        .session
        .edit_keyword_list(KeywordListEdit::Rename {
            id: trips_id,
            name: "Journeys".into(),
        })?
        .value;
    e.core.library.as_mut().unwrap().poll_sidecar_writer();
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "rename keyword write",
    );
    for p in [&xa, &xb] {
        let r = descriptive::read(&std::fs::read_to_string(p)?)?;
        assert_eq!(
            r.keywords,
            Some(vec![vec!["Journeys".into(), "Japan".into()]])
        );
    }

    // Undo rename via restore_keywords.
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .restore_keywords(&change.before, &change.after)?;
    e.core.library.as_mut().unwrap().poll_sidecar_writer();
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "undo rename write",
    );
    let r = descriptive::read(&std::fs::read_to_string(&xa)?)?;
    assert_eq!(r.keywords, Some(vec![vec!["Trips".into(), "Japan".into()]]));

    // Delete keyword.
    let del = e
        .core
        .library
        .as_mut()
        .unwrap()
        .session
        .edit_keyword_list(KeywordListEdit::Delete(vec![trips_id]))?
        .value;
    e.core.library.as_mut().unwrap().poll_sidecar_writer();
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "delete keyword write",
    );
    let r = descriptive::read(&std::fs::read_to_string(&xa)?)?;
    assert_eq!(r.keywords, Some(vec![]));

    // Redo / undo delete restores keywords.
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .restore_keywords(&del.before, &del.after)?;
    e.core.library.as_mut().unwrap().poll_sidecar_writer();
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "restore deleted keyword write",
    );
    let r = descriptive::read(&std::fs::read_to_string(&xa)?)?;
    assert_eq!(r.keywords, Some(vec![vec!["Trips".into(), "Japan".into()]]));
    Ok(())
}

#[test]
fn cmd_s_flushes_active_typed_field_before_writing_sidecar() -> Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.ARW"])?;
    let a = ids[0];
    let path = photo_path(&e, a);
    let xmp = PathBuf::from(format!("{}.xmp", path.display()));

    // Keep auto_write OFF and type an uncommitted Title draft into the Metadata panel.
    {
        let mut lib = e.library_host().unwrap();
        lib.select(Some(a));
        lib.type_title_draft_for_tests("Uncommitted Title");
        assert!(lib.has_drafts());
        // Not in catalog yet!
        assert_eq!(lib.session.catalog().descriptive(a)?.title, None);
    }

    let mods = if cfg!(target_os = "macos") {
        egui::Modifiers::COMMAND | egui::Modifiers::MAC_CMD
    } else {
        egui::Modifiers::COMMAND | egui::Modifiers::CTRL
    };
    press(&mut e, egui::Key::S, mods);

    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            !lib.sidecar_writer_busy() && xmp.is_file()
        },
        "Cmd+S manual save metadata did not finish",
    );
    let lib = e.library_host_ref().unwrap();
    assert!(!lib.has_drafts());
    assert_eq!(
        lib.session.catalog().descriptive(a)?.title,
        Some(Value::Set(LangAlt::new("Uncommitted Title")))
    );
    let read = descriptive::read(&std::fs::read_to_string(&xmp)?)?;
    assert_eq!(
        read.title,
        Some(Value::Set(LangAlt::new("Uncommitted Title")))
    );
    Ok(())
}

#[test]
fn file_ops_suspend_and_resume_pauses_sidecar_writer_without_blocking_ui() -> Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.ARW"])?;
    let a = ids[0];
    let path = photo_path(&e, a);
    let xmp = PathBuf::from(format!("{}.xmp", path.display()));

    enable_auto(&mut e)?;
    let lib = e.core.library.as_mut().unwrap();
    let gate = lib.sidecar_pause_gate();
    assert!(!gate.is_paused());

    lib.suspend_background_reads();
    assert!(gate.is_paused());
    // Off-thread wait succeeds immediately when no write is in flight.
    assert!(gate.wait_idle(Duration::from_secs(2)).is_ok());

    // An edit made while suspended stays queued until resume.
    lib.set_metadata(&[(a, 5, 0, String::new())])?;
    lib.poll_sidecar_writer();
    std::thread::sleep(Duration::from_millis(80));
    lib.poll_sidecar_writer();
    assert!(!xmp.exists());

    // Resuming unpauses and nudges the writer so the pending edit flushes!
    lib.resume_background_reads();
    assert!(!gate.is_paused());
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "pending sidecar did not flush after resume_background_reads",
    );
    assert!(xmp.is_file());
    assert_eq!(
        descriptive::read(&std::fs::read_to_string(&xmp)?)?.rating,
        Some(5)
    );
    Ok(())
}

#[test]
fn read_metadata_from_files_waits_for_in_flight_write_and_produces_no_echo_write() -> Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.ARW"])?;
    let a = ids[0];
    let path = photo_path(&e, a);
    let xmp = PathBuf::from(format!("{}.xmp", path.display()));
    std::fs::write(
        &xmp,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmp:Rating="5"/>
 </rdf:RDF>
</x:xmpmeta>"#,
    )?;

    enable_auto(&mut e)?;
    let lib = e.core.library.as_mut().unwrap();
    lib.read_metadata_from_files(&[a], Default::default(), Default::default())?;
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_reread_for_tests();
            lib.poll_sidecar_writer();
            lib.take_reread_finished().is_some()
        },
        "read metadata did not finish",
    );
    let lib = e.core.library.as_mut().unwrap();
    assert_eq!(lib.photo(a).unwrap().rating, 5);
    // Zero echo-writes: sidecar_pending stays empty!
    assert_eq!(lib.session.pending_sidecar_count()?, 0);
    assert!(!lib.sidecar_pause_gate().is_paused());
    Ok(())
}

#[test]
fn pause_gate_blocks_new_writes_and_waits_for_in_flight_write_off_thread() {
    let gate = Arc::new(PauseGate::default());
    let guard = gate.try_begin_file().expect("unpaused");
    gate.set_paused(true);
    // New writes are immediately blocked while paused.
    assert!(gate.try_begin_file().is_none());

    // Background thread waits for the single in-flight write to drop its guard.
    let gate_bg = Arc::clone(&gate);
    let waiter = std::thread::spawn(move || gate_bg.wait_idle(Duration::from_secs(2)));
    std::thread::sleep(Duration::from_millis(30));
    drop(guard);
    assert!(waiter.join().unwrap().is_ok());

    // Timeout case when an in-flight write stalls.
    gate.set_paused(false);
    let stalled = gate.try_begin_file().expect("unpaused");
    gate.set_paused(true);
    let err = gate.wait_idle(Duration::from_millis(30)).unwrap_err();
    assert!(err.contains("timed out"), "{err}");
    drop(stalled);
}

#[test]
fn worker_panic_and_lost_worker_clear_busy_and_recover_on_next_save() -> Result<()> {
    static PANIC_ONCE: AtomicUsize = AtomicUsize::new(0);
    fn panic_then_write(
        path: &Path,
        online: bool,
        naming: SidecarNaming,
        data: &SidecarMetadata,
        fields: SidecarFields,
    ) -> anyhow::Result<SidecarWriteOutcome> {
        if PANIC_ONCE.fetch_add(1, Ordering::SeqCst) == 0 {
            panic!("simulated sidecar writer panic");
        }
        write_sidecar_file(path, online, naming, data, fields)
    }

    PANIC_ONCE.store(0, Ordering::SeqCst);
    let (_d, mut e, ids) = editor_with_catalog(&["a.ARW"])?;
    let a = ids[0];
    let path = photo_path(&e, a);
    let xmp = PathBuf::from(format!("{}.xmp", path.display()));

    let lib = e.core.library.as_mut().unwrap();
    lib.sidecar_writer_mut_for_tests()
        .set_write_fn_for_tests(panic_then_write);
    lib.save_metadata_to_files(&[a]);
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            !lib.sidecar_writer_busy()
        },
        "panicking write did not clear busy",
    );
    assert!(!xmp.exists());

    // Next save recovers and succeeds!
    e.core
        .library
        .as_mut()
        .unwrap()
        .save_metadata_to_files(&[a]);
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            !lib.sidecar_writer_busy()
        },
        "recovery write did not finish",
    );
    assert!(xmp.is_file());

    // Lost-worker recovery: disconnected worker clears busy and respawns on next save.
    let lib = e.core.library.as_mut().unwrap();
    lib.sidecar_writer_mut_for_tests()
        .simulate_lost_worker_for_tests();
    assert!(lib.sidecar_writer_busy());
    lib.poll_sidecar_writer();
    assert!(!lib.sidecar_writer_busy());
    lib.save_metadata_to_files(&[a]);
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            !lib.sidecar_writer_busy()
        },
        "respawned writer did not finish",
    );
    Ok(())
}

#[test]
fn offline_deferral_retries_and_turning_auto_write_off_clears_pending() -> Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.ARW"])?;
    let a = ids[0];
    let photos_dir = d.path().join("photos");
    let hidden_dir = d.path().join("photos-unplugged");
    let xmp = photos_dir.join("a.ARW.xmp");

    enable_auto(&mut e)?;
    // Simulate unplugged volume by moving the root folder away.
    std::fs::rename(&photos_dir, &hidden_dir)?;
    let lib = e.core.library.as_mut().unwrap();
    lib.set_metadata(&[(a, 3, 0, String::new())])?;
    lib.poll_sidecar_writer();
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            !lib.sidecar_writer_busy() && lib.sidecar_deferred_count() == 1
        },
        "offline edit was not deferred",
    );
    assert_eq!(
        e.core
            .library
            .as_ref()
            .unwrap()
            .session
            .pending_sidecar_count()?,
        1
    );
    assert!(!hidden_dir.join("a.ARW.xmp").exists());

    // Reconnect volume and trigger retry_offline: flushes automatically!
    std::fs::rename(&hidden_dir, &photos_dir)?;
    e.core
        .library
        .as_mut()
        .unwrap()
        .sidecar_writer_mut_for_tests()
        .retry_offline();
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "reconnected offline write did not flush",
    );
    assert!(xmp.is_file());
    assert_eq!(
        descriptive::read(&std::fs::read_to_string(&xmp)?)?.rating,
        Some(3)
    );

    // Turning auto_write off clears pending rows.
    let lib = e.core.library.as_mut().unwrap();
    lib.sidecar_writer_mut_for_tests().set_paused(true);
    lib.set_metadata(&[(a, 5, 0, String::new())])?;
    assert_eq!(lib.session.pending_sidecar_count()?, 1);
    lib.set_sidecar_settings(SidecarSettings {
        auto_write: false,
        write_develop: false,
        naming: SidecarNaming::FullExtension,
    })?;
    assert_eq!(lib.session.pending_sidecar_count()?, 0);
    assert_eq!(lib.sidecar_deferred_count(), 0);
    Ok(())
}

#[test]
fn bounded_shutdown_leaves_unwritten_auto_rows_persisted_in_sidecar_pending() -> Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.ARW"])?;
    let a = ids[0];
    let catalog_path = d.path().join("test.rawmakase");

    enable_auto(&mut e)?;
    let lib = e.core.library.as_mut().unwrap();
    // Pause so the queued edit stays in sidecar_pending when exit_within runs.
    lib.sidecar_writer_mut_for_tests().set_paused(true);
    lib.set_metadata(&[(a, 4, 0, String::new())])?;
    lib.poll_sidecar_writer();
    assert_eq!(lib.session.pending_sidecar_count()?, 1);

    let waited = e.exit_within(Duration::from_secs(2));
    assert_eq!(waited.detached, 0);

    // Reopen catalog: unwritten row is still persisted for the next session.
    let reopened = crate::catalog::Catalog::open(&catalog_path)?;
    assert_eq!(reopened.pending_sidecar_count()?, 1);
    Ok(())
}

#[test]
fn manual_save_waits_across_pause_and_resumes_without_cancelling() -> Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.ARW"])?;
    let a = ids[0];
    let path = photo_path(&e, a);
    let xmp = PathBuf::from(format!("{}.xmp", path.display()));

    let lib = e.core.library.as_mut().unwrap();
    lib.set_metadata(&[(a, 5, 0, String::new())])?;
    lib.sidecar_writer_mut_for_tests().set_paused(true);
    lib.save_metadata_to_files(&[a]);

    // While paused, manual save waits rather than aborting as cancelled.
    std::thread::sleep(Duration::from_millis(80));
    lib.poll_sidecar_writer();
    assert!(lib.sidecar_manual_running());
    assert!(!xmp.exists());

    // Unpausing lets the manual save complete cleanly.
    lib.sidecar_writer_mut_for_tests().set_paused(false);
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            !lib.sidecar_manual_running()
        },
        "paused manual save did not resume and finish",
    );
    assert!(xmp.is_file());
    assert_eq!(
        descriptive::read(&std::fs::read_to_string(&xmp)?)?.rating,
        Some(5)
    );
    Ok(())
}

#[test]
fn paused_manual_save_cancels_immediately_on_stop() -> Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.ARW"])?;
    let a = ids[0];
    let path = photo_path(&e, a);
    let xmp = PathBuf::from(format!("{}.xmp", path.display()));

    let lib = e.core.library.as_mut().unwrap();
    lib.sidecar_writer_mut_for_tests().set_paused(true);
    lib.save_metadata_to_files(&[a]);
    std::thread::sleep(Duration::from_millis(40));
    lib.cancel_sidecar_save();
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            !lib.sidecar_manual_running()
        },
        "paused manual save did not cancel on Stop",
    );
    assert!(!xmp.exists());
    Ok(())
}

#[test]
fn mid_scan_volume_survey_retries_deferred_offline_sidecar_even_when_all_online() -> Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.ARW"])?;
    let a = ids[0];
    let photos_dir = d.path().join("photos");
    let hidden_dir = d.path().join("photos-unplugged");
    let xmp = photos_dir.join("a.ARW.xmp");

    enable_auto(&mut e)?;
    std::fs::rename(&photos_dir, &hidden_dir)?;
    let lib = e.core.library.as_mut().unwrap();
    lib.set_metadata(&[(a, 4, 0, String::new())])?;
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            !lib.sidecar_writer_busy() && lib.sidecar_deferred_count() == 1
        },
        "offline edit was not deferred",
    );

    // Reconnect the folder while an availability scan is in flight and the
    // first volume survey answers; even if the scan finds every photo online
    // (skipping a duplicate scan), the deferred sidecar write must flush.
    std::fs::rename(&hidden_dir, &photos_dir)?;
    let path = photo_path(&e, a);
    let mut online = std::collections::HashMap::new();
    online.insert(
        crate::platform::volume::Volume {
            name: "NAS".into(),
            mount: Some(PathBuf::from("/Volumes/NAS")),
            id: None,
        },
        (true, None),
    );
    let lib = e.core.library.as_mut().unwrap();
    lib.attached = None;
    lib.availability
        .queue_result_for_tests(std::collections::HashSet::from([path]));
    lib.volumes_checked(&online);
    lib.wait_for_availability();
    assert!(!lib.availability.checking());
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "reconnected offline write did not flush after mid-scan volume survey",
    );
    assert!(xmp.is_file());
    assert_eq!(
        descriptive::read(&std::fs::read_to_string(&xmp)?)?.rating,
        Some(4)
    );
    Ok(())
}

#[test]
fn develop_auto_write_clear_protected_edit_and_lightroom_preservation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let photos_dir = dir.path().join("photos");
    std::fs::create_dir(&photos_dir)?;
    let chart =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
    let dng = photos_dir.join("shot.dng");
    std::fs::copy(&chart, &dng)?;
    let xmp = photos_dir.join("shot.xmp");

    let catalog_path = dir.path().join("test.rawmakase");
    let mut cat = crate::catalog::Catalog::create(&catalog_path)?;
    cat.add_folder(&photos_dir)?;
    let id = cat.photos()?[0].id;
    drop(cat);

    let ctx = egui::Context::default();
    let mut e = crate::app::Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let mut lib = crate::app::library::Library::load(&catalog_path, ctx)?;
    lib.sidecar_writer_mut_for_tests()
        .set_debounce_for_tests(Duration::from_millis(30));
    lib.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: true,
        naming: SidecarNaming::StemForRaw,
    })?;
    e.set_library(lib);

    // 1. Save a recipe with Exposure, Crop, Straighten, Rotate, Spot, Red Eye, and Mask.
    let source = crate::storage::Identity::read(&dng)?;
    let mut recipe = crate::model::recipe::Recipe {
        exposure: 1.25,
        contrast: 0.2,
        rotation: 1,
        crop: [0.1, 0.15, 0.85, 0.9],
        straighten: 2.5,
        ..Default::default()
    };
    recipe.retouch.push(crate::model::retouch::RetouchOp {
        mode: crate::model::retouch::RetouchMode::Heal,
        shape: crate::model::retouch::RetouchShape::Spot {
            center: [0.3, 0.4],
            radius: 0.02,
        },
        feather: 0.4,
        opacity: 1.0,
        offset: [0.04, -0.03],
        patch: None,
    });
    recipe.red_eye.push(crate::model::red_eye::RedEyeOp {
        kind: crate::model::red_eye::EyeKind::Red,
        center: [0.5, 0.4],
        radius: [0.02, 0.02],
        correlation: 0.0,
        pupil_size: 0.5,
        darken: 0.5,
    });
    recipe.masks.push(crate::model::masks::MaskGroup {
        name: "Sky".into(),
        components: vec![crate::model::masks::MaskComponent::new(
            crate::model::masks::MaskShape::Linear {
                from: [0.5, 0.1],
                to: [0.5, 0.5],
            },
        )],
        adjust: crate::model::masks::LocalAdjust {
            exposure: -0.8,
            ..Default::default()
        },
        ..Default::default()
    });
    let export = crate::export_settings::ExportOptions::default();

    e.core.library.as_mut().unwrap().session.save_edit(
        id,
        &dng,
        &source,
        &recipe,
        &export,
        crate::catalog::HistoryUpdate::Keep,
    )?;

    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "automatic develop sidecar write did not complete",
    );

    assert!(xmp.is_file(), "expected Lightroom-named sidecar shot.xmp");
    let xml = std::fs::read_to_string(&xmp)?;
    assert!(xml.contains("crs:Exposure2012=\"+1.25\""), "{xml}");
    assert!(xml.contains("crs:AlreadyApplied=\"False\""), "{xml}");
    assert!(xml.contains("crs:HasSettings=\"True\""), "{xml}");
    assert!(xml.contains("tiff:Orientation=\"6\""), "{xml}");
    assert!(xml.contains("crs:RetouchAreas"), "{xml}");
    assert!(xml.contains("crs:RedEyeInfo"), "{xml}");
    assert!(xml.contains("crs:MaskGroupBasedCorrections"), "{xml}");

    // 2. Clear edit -> updates sidecar to crs:HasSettings="False".
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .change_edits(&[crate::catalog::EditChange::Clear(
            crate::catalog::EditToClear {
                id,
                original: (&dng).into(),
                source: &source,
            },
        )])?;
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "clear develop sidecar write did not complete",
    );
    let cleared_xml = std::fs::read_to_string(&xmp)?;
    assert!(!cleared_xml.contains("Exposure2012"), "{cleared_xml}");
    assert_eq!(
        crate::xmp::extract_develop_xmp(&cleared_xml)?,
        crate::xmp::DevelopXmp::Suppressed
    );

    // 3. Protected edit: save recipe, replace file on disk, change rating, and run
    // manual Cmd+S -> rating MUST still save while existing crs:* stays untouched!
    e.core.library.as_mut().unwrap().session.save_edit(
        id,
        &dng,
        &source,
        &recipe,
        &export,
        crate::catalog::HistoryUpdate::Keep,
    )?;
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "re-save develop sidecar did not complete",
    );
    let mut altered = std::fs::read(&dng)?;
    altered.push(0x42);
    std::fs::write(&dng, altered)?;
    e.core
        .library
        .as_mut()
        .unwrap()
        .set_metadata(&[(id, 3, 0, String::new())])?;
    e.save_metadata_to_files(vec![id]);
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            !lib.sidecar_writer_busy()
        },
        "manual save on protected edit did not finish",
    );
    let after_protected = std::fs::read_to_string(&xmp)?;
    assert!(
        after_protected.contains("xmp:Rating=\"3\""),
        "descriptive metadata must still save when Develop resolution fails: {after_protected}"
    );
    assert!(
        after_protected.contains("crs:Exposure2012=\"+1.25\""),
        "protected edit must keep existing crs:* intact: {after_protected}"
    );

    // 4. Restore file, import Lightroom-only edit, verify Cmd+S preserves rich
    // Lightroom crs:*, then verify Sync + Undo (Clear) restores Lightroom edit
    // in the sidecar instead of leaving undone Sync settings behind.
    std::fs::copy(&chart, &dng)?;
    let rich_lr = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmp:Rating="2"
    crs:AlreadyApplied="False"
    crs:HasSettings="True"
    crs:Exposure2012="+0.50"
    crs:CustomLightroomOnlyTag="keep-me"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    std::fs::write(&xmp, rich_lr)?;
    let mut cat = crate::catalog::Catalog::open(&catalog_path)?;
    cat.apply_file_metadata(
        &[(
            id,
            dng.clone(),
            crate::catalog::read_file_metadata(&dng, |_| None)
                .0
                .unwrap(),
        )],
        &[],
        crate::catalog::Merge::Overwrite,
        None,
    )?;
    drop(cat);
    e.core
        .library
        .as_mut()
        .unwrap()
        .set_metadata(&[(id, 5, 0, String::new())])?;
    e.save_metadata_to_files(vec![id]);
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            !lib.sidecar_writer_busy()
        },
        "manual save for Lightroom-only edit did not complete",
    );
    let preserved = std::fs::read_to_string(&xmp)?;
    assert!(preserved.contains("xmp:Rating=\"5\""), "{preserved}");
    assert!(
        preserved.contains("crs:CustomLightroomOnlyTag=\"keep-me\""),
        "{preserved}"
    );

    // Now simulate Sync saving a RAWmakase recipe (+2.00 EV) and then Undoing
    // it (`EditChange::Clear`): sidecar must revert from +2.00 back to +0.50!
    let fresh_source = crate::storage::Identity::read(&dng)?;
    let sync_recipe = crate::model::recipe::Recipe {
        exposure: 2.0,
        ..Default::default()
    };
    e.core.library.as_mut().unwrap().session.save_edit(
        id,
        &dng,
        &fresh_source,
        &sync_recipe,
        &export,
        crate::catalog::HistoryUpdate::Keep,
    )?;
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "sync recipe auto-write did not complete",
    );
    assert!(std::fs::read_to_string(&xmp)?.contains("crs:Exposure2012=\"+2.00\""));

    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .change_edits(&[crate::catalog::EditChange::Clear(
            crate::catalog::EditToClear {
                id,
                original: (&dng).into(),
                source: &fresh_source,
            },
        )])?;
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "sync undo clear auto-write did not complete",
    );
    let reverted = std::fs::read_to_string(&xmp)?;
    assert!(
        reverted.contains("crs:Exposure2012=\"+0.50\""),
        "Sync Undo on Lightroom-edited photo must restore +0.50 in sidecar: {reverted}"
    );
    Ok(())
}

#[test]
fn cmd_s_flushes_dirty_develop_edit_when_write_develop_is_enabled() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let photos_dir = dir.path().join("photos");
    std::fs::create_dir(&photos_dir)?;
    let chart =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
    let dng = photos_dir.join("dev.dng");
    std::fs::copy(&chart, &dng)?;
    let xmp = photos_dir.join("dev.dng.xmp");

    let catalog_path = dir.path().join("test.rawmakase");
    let mut cat = crate::catalog::Catalog::create(&catalog_path)?;
    cat.add_folder(&photos_dir)?;
    let id = cat.photos()?[0].id;
    drop(cat);

    let ctx = egui::Context::default();
    let mut e = crate::app::Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let mut lib = crate::app::library::Library::load(&catalog_path, ctx.clone())?;
    lib.set_sidecar_settings(SidecarSettings {
        auto_write: false,
        write_develop: true,
        naming: SidecarNaming::FullExtension,
    })?;
    e.set_library(lib);

    // Open in Develop, make an unsaved edit, and trigger manual Save Metadata to Files.
    e.develop_catalog_photo(id);
    wait_until(
        || {
            e.events(&ctx);
            !e.core.document.loading() && e.core.document.full().is_some()
        },
        "photo did not finish loading in Develop",
    );
    e.core.document.edit.change(None, |r| r.exposure = 1.75);
    assert!(e.core.document.edit.save_state().needs_save());

    e.save_metadata_to_files(vec![id]);
    wait_until(
        || {
            let lib = e.core.library.as_mut().unwrap();
            lib.poll_sidecar_writer();
            !lib.sidecar_writer_busy()
        },
        "manual Cmd+S with dirty Develop edit did not complete",
    );

    assert!(xmp.is_file());
    let xml = std::fs::read_to_string(&xmp)?;
    assert!(xml.contains("crs:Exposure2012=\"+1.75\""), "{xml}");
    assert!(xml.contains("crs:AlreadyApplied=\"False\""), "{xml}");
    Ok(())
}

#[test]
fn read_metadata_from_files_preserves_full_recipe_on_rawmakase_echo_and_applies_external_changes()
-> Result<()> {
    use crate::model::masks::{ColorSample, LocalAdjust, MaskComponent, MaskGroup, MaskShape};

    let dir = tempfile::tempdir()?;
    let photos_dir = dir.path().join("photos");
    std::fs::create_dir(&photos_dir)?;
    let chart =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
    let dng = photos_dir.join("echo.dng");
    std::fs::copy(&chart, &dng)?;
    let xmp = photos_dir.join("echo.xmp");

    let catalog_path = dir.path().join("test.rawmakase");
    let mut cat = crate::catalog::Catalog::create(&catalog_path)?;
    cat.add_folder(&photos_dir)?;
    let id = cat.photos()?[0].id;
    drop(cat);

    let ctx = egui::Context::default();
    let mut lib = crate::app::library::Library::load(&catalog_path, ctx)?;
    lib.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: true,
        naming: SidecarNaming::StemForRaw,
    })?;

    // Save a RAWmakase recipe with a ColorRange mask (not written to XMP)
    // and higher-precision exposure than XMP's two decimal places.
    let source = crate::storage::Identity::read(&dng)?;
    let recipe = crate::model::recipe::Recipe {
        exposure: 1.2345,
        rotation: 1,
        masks: vec![MaskGroup {
            name: "Color Range".into(),
            adjust: LocalAdjust {
                exposure: 0.75,
                ..Default::default()
            },
            components: vec![MaskComponent::new(MaskShape::ColorRange {
                samples: vec![ColorSample::Point([0.5, 0.1, -0.1])],
                amount: 0.5,
            })],
            ..Default::default()
        }],
        ..Default::default()
    };
    let export = crate::export_settings::ExportOptions::default();
    lib.session.save_edit(
        id,
        &dng,
        &source,
        &recipe,
        &export,
        crate::catalog::HistoryUpdate::Keep,
    )?;
    wait_until(
        || {
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "initial develop sidecar auto-write did not complete",
    );
    let written = std::fs::read_to_string(&xmp)?;
    assert!(written.contains("crs:Exposure2012=\"+1.23\""), "{written}");

    // Simulate digiKam adding a 4-star rating while leaving RAWmakase's crs:*
    // and tiff:Orientation untouched, then run Read Metadata from Files.
    let rating_updated = written.replace("xmp:Rating=\"0\"", "xmp:Rating=\"4\"");
    assert_ne!(rating_updated, written);
    std::fs::write(&xmp, rating_updated)?;

    lib.read_metadata_from_files(&[id], Default::default(), Default::default())?;
    wait_until(
        || {
            lib.poll_reread_for_tests();
            !lib.rereading()
        },
        "reread after rating change did not finish",
    );

    assert_eq!(lib.photo(id).unwrap().rating, 4);
    let saved = crate::catalog::Catalog::open(&catalog_path)?
        .edit_record(id)?
        .saved(&dng)?
        .unwrap();
    assert_eq!(
        saved.recipe.masks.len(),
        1,
        "Read Metadata from Files must not drop non-XMP masks on RAWmakase's own echo"
    );
    assert_eq!(saved.recipe.masks[0].name, "Color Range");
    assert!(
        (saved.recipe.exposure - 1.2345).abs() < 1e-6,
        "full slider precision must stay intact: {}",
        saved.recipe.exposure
    );
    assert_eq!(saved.recipe.rotation, 1);

    // Now simulate an external app changing crs:Exposure2012 in the sidecar:
    // Read Metadata from Files MUST pick up the external Develop change.
    let ext_develop = std::fs::read_to_string(&xmp)?
        .replace("crs:Exposure2012=\"+1.23\"", "crs:Exposure2012=\"+2.50\"");
    std::fs::write(&xmp, ext_develop)?;

    lib.read_metadata_from_files(&[id], Default::default(), Default::default())?;
    wait_until(
        || {
            lib.poll_reread_for_tests();
            !lib.rereading()
        },
        "reread after external develop change did not finish",
    );
    let after_ext = crate::catalog::Catalog::open(&catalog_path)?
        .edit_record(id)?
        .saved(&dng)?
        .unwrap();
    assert!(
        (after_ext.recipe.exposure - 2.5).abs() < 1e-3,
        "external crs:* change must still be read: {}",
        after_ext.recipe.exposure
    );
    Ok(())
}

#[test]
fn sync_undo_preserves_untouched_lightroom_sidecar_when_sync_never_flushed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let photos_dir = dir.path().join("photos");
    std::fs::create_dir(&photos_dir)?;
    let chart =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
    let dng = photos_dir.join("lr_keep.dng");
    std::fs::copy(&chart, &dng)?;
    let xmp = photos_dir.join("lr_keep.xmp");

    let rich_lr = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmp:Rating="2"
    crs:Version="17.2"
    crs:AlreadyApplied="False"
    crs:HasSettings="True"
    crs:Exposure2012="+0.50"
    crs:CustomLightroomOnlyTag="keep-me"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    std::fs::write(&xmp, rich_lr)?;

    let catalog_path = dir.path().join("test.rawmakase");
    let mut cat = crate::catalog::Catalog::create(&catalog_path)?;
    cat.add_folder(&photos_dir)?;
    let id = cat.photos()?[0].id;
    drop(cat);

    let ctx = egui::Context::default();
    let mut lib = crate::app::library::Library::load(&catalog_path, ctx)?;
    // Sync runs while write_develop is OFF, so the Lightroom sidecar stays untouched.
    lib.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::StemForRaw,
    })?;
    let source = crate::storage::Identity::read(&dng)?;
    let sync_recipe = crate::model::recipe::Recipe {
        exposure: 2.0,
        ..Default::default()
    };
    let export = crate::export_settings::ExportOptions::default();
    lib.session.save_edit(
        id,
        &dng,
        &source,
        &sync_recipe,
        &export,
        crate::catalog::HistoryUpdate::Keep,
    )?;

    // User turns write_develop ON and immediately undoes the Sync (`EditChange::Clear`),
    // queuing DEVELOP | REVERT_DEVELOP while the sidecar still holds Lightroom's original crs:*.
    lib.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: true,
        naming: SidecarNaming::StemForRaw,
    })?;
    lib.session
        .change_edits(&[crate::catalog::EditChange::Clear(
            crate::catalog::EditToClear {
                id,
                original: (&dng).into(),
                source: &source,
            },
        )])?;
    wait_until(
        || {
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "undo clear flush did not complete",
    );

    let final_xml = std::fs::read_to_string(&xmp)?;
    assert!(
        final_xml.contains("crs:Version=\"17.2\""),
        "untouched Lightroom sidecar must not be degraded: {final_xml}"
    );
    assert!(
        final_xml.contains("crs:CustomLightroomOnlyTag=\"keep-me\""),
        "untouched Lightroom sidecar must keep Lightroom-only keys: {final_xml}"
    );

    // Also verify the `edit.lightroom().is_none()` branch: a second photo added
    // before Lightroom wrote its external sidecar (so catalog has no
    // `lightroom_develop`) must NOT have its external sidecar wiped by
    // REVERT_DEVELOP after an unflushed Sync + Undo.
    let dng2 = photos_dir.join("lr_later.dng");
    std::fs::copy(&chart, &dng2)?;
    let xmp2 = photos_dir.join("lr_later.xmp");
    let mut cat = crate::catalog::Catalog::open(&catalog_path)?;
    cat.add_folder(&photos_dir)?;
    let id2 = cat
        .photos()?
        .into_iter()
        .find(|p| p.filename == "lr_later.dng")
        .unwrap()
        .id;
    drop(cat);
    // Lightroom writes a sidecar AFTER Add Folder (catalog has no lightroom_develop).
    std::fs::write(&xmp2, rich_lr)?;
    lib.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: false,
        naming: SidecarNaming::StemForRaw,
    })?;
    let source2 = crate::storage::Identity::read(&dng2)?;
    lib.session.save_edit(
        id2,
        &dng2,
        &source2,
        &sync_recipe,
        &export,
        crate::catalog::HistoryUpdate::Keep,
    )?;
    lib.set_sidecar_settings(SidecarSettings {
        auto_write: true,
        write_develop: true,
        naming: SidecarNaming::StemForRaw,
    })?;
    lib.session
        .change_edits(&[crate::catalog::EditChange::Clear(
            crate::catalog::EditToClear {
                id: id2,
                original: (&dng2).into(),
                source: &source2,
            },
        )])?;
    wait_until(
        || {
            lib.poll_sidecar_writer();
            lib.session.pending_sidecar_count().unwrap() == 0 && !lib.sidecar_writer_busy()
        },
        "undo clear flush on photo with post-import LR sidecar did not complete",
    );
    let final_xml2 = std::fs::read_to_string(&xmp2)?;
    assert!(
        final_xml2.contains("crs:Version=\"17.2\"")
            && final_xml2.contains("crs:CustomLightroomOnlyTag=\"keep-me\""),
        "REVERT_DEVELOP with no lightroom_develop must not wipe an untouched external LR sidecar: {final_xml2}"
    );
    Ok(())
}

#[test]
fn manual_cmd_s_propagates_clear_and_lightroom_restore_with_auto_write_off() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let photos_dir = dir.path().join("photos");
    std::fs::create_dir(&photos_dir)?;
    let chart =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
    let dng = photos_dir.join("manual_clear.dng");
    std::fs::copy(&chart, &dng)?;
    let xmp = photos_dir.join("manual_clear.xmp");

    let catalog_path = dir.path().join("test.rawmakase");
    let mut cat = crate::catalog::Catalog::create(&catalog_path)?;
    cat.add_folder(&photos_dir)?;
    let id = cat.photos()?[0].id;
    drop(cat);

    let ctx = egui::Context::default();
    let mut lib = crate::app::library::Library::load(&catalog_path, ctx)?;
    // auto_write is OFF, write_develop is ON: no sidecar_pending rows are queued.
    lib.set_sidecar_settings(SidecarSettings {
        auto_write: false,
        write_develop: true,
        naming: SidecarNaming::StemForRaw,
    })?;

    let source = crate::storage::Identity::read(&dng)?;
    let export = crate::export_settings::ExportOptions::default();
    let recipe = crate::model::recipe::Recipe {
        exposure: 1.5,
        ..Default::default()
    };
    lib.session.save_edit(
        id,
        &dng,
        &source,
        &recipe,
        &export,
        crate::catalog::HistoryUpdate::Keep,
    )?;
    lib.save_metadata_to_files(&[id]);
    wait_until(
        || {
            lib.poll_sidecar_writer();
            !lib.sidecar_writer_busy()
        },
        "initial manual Cmd+S did not finish",
    );
    assert!(std::fs::read_to_string(&xmp)?.contains("crs:Exposure2012=\"+1.50\""));

    // Clear the catalog edit (auto_write is OFF -> no pending row) and press Cmd+S again.
    lib.session
        .change_edits(&[crate::catalog::EditChange::Clear(
            crate::catalog::EditToClear {
                id,
                original: (&dng).into(),
                source: &source,
            },
        )])?;
    assert_eq!(lib.session.pending_sidecar_count()?, 0);
    lib.save_metadata_to_files(&[id]);
    wait_until(
        || {
            lib.poll_sidecar_writer();
            !lib.sidecar_writer_busy()
        },
        "manual Cmd+S after clear did not finish",
    );
    let cleared = std::fs::read_to_string(&xmp)?;
    assert!(!cleared.contains("Exposure2012"), "{cleared}");
    assert_eq!(
        crate::xmp::extract_develop_xmp(&cleared)?,
        crate::xmp::DevelopXmp::Suppressed
    );

    // Now give the photo an imported Lightroom edit (+0.50), overwrite the
    // sidecar via RAWmakase edit (+2.00) + Cmd+S, clear the RAWmakase edit, and
    // run Cmd+S again -> sidecar must restore +0.50 even with auto_write=false.
    let lr_xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Version="17.2"
    crs:AlreadyApplied="False"
    crs:HasSettings="True"
    crs:Exposure2012="+0.50"/>
 </rdf:RDF>
</x:xmpmeta>"#;
    std::fs::write(&xmp, lr_xmp)?;
    let mut cat = crate::catalog::Catalog::open(&catalog_path)?;
    cat.apply_file_metadata(
        &[(
            id,
            dng.clone(),
            crate::catalog::read_file_metadata(&dng, |_| None)
                .0
                .unwrap(),
        )],
        &[],
        crate::catalog::Merge::Overwrite,
        None,
    )?;
    drop(cat);
    let sync_recipe = crate::model::recipe::Recipe {
        exposure: 2.0,
        ..Default::default()
    };
    lib.session.save_edit(
        id,
        &dng,
        &source,
        &sync_recipe,
        &export,
        crate::catalog::HistoryUpdate::Keep,
    )?;
    lib.save_metadata_to_files(&[id]);
    wait_until(
        || {
            lib.poll_sidecar_writer();
            !lib.sidecar_writer_busy()
        },
        "manual Cmd+S after sync recipe did not finish",
    );
    assert!(std::fs::read_to_string(&xmp)?.contains("crs:Exposure2012=\"+2.00\""));

    lib.session
        .change_edits(&[crate::catalog::EditChange::Clear(
            crate::catalog::EditToClear {
                id,
                original: (&dng).into(),
                source: &source,
            },
        )])?;
    lib.save_metadata_to_files(&[id]);
    wait_until(
        || {
            lib.poll_sidecar_writer();
            !lib.sidecar_writer_busy()
        },
        "manual Cmd+S after clearing sync recipe did not finish",
    );
    let restored = std::fs::read_to_string(&xmp)?;
    assert!(
        restored.contains("crs:Exposure2012=\"+0.50\""),
        "manual Cmd+S must restore imported Lightroom edit after clear: {restored}"
    );
    Ok(())
}
