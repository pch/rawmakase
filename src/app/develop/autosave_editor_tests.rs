//! Editor tests of `autosave`: the whole editor driven through its frames.
use crate::app::*;

#[test]
fn autosave_writes_the_catalog_in_the_background() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let photo = photos.join("image.ARW");
    std::fs::write(&photo, b"identity fixture")?;
    let catalog = dir.path().join("test.rawmakase");
    let mut c = crate::catalog::Catalog::create(&catalog)?;
    c.add_folder(&photos)?;
    drop(c);
    let ctx = egui::Context::default();
    let l = crate::app::library::Library::load(&catalog, ctx.clone())?;
    let id = l.session.photos()[0].id;
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(l);
    editor.core.document.catalog_photo = Some(id);
    editor.core.document.opened_at(photo.clone());
    let settled = || {
        save_state::SaveState::Pending(
            std::time::Instant::now() - std::time::Duration::from_secs(1),
        )
    };
    editor.core.document.edit.setup_mut().exposure = 0.8;
    *editor.core.document.edit.save_state_mut() = settled();
    editor.autosave(&ctx);
    assert!(editor.core.autosave.busy());
    // Edited again while that save runs: still unsaved once it finishes.
    editor.core.document.edit.setup_mut().exposure = 1.1;
    editor.core.document.edit.save_state_mut().mark_changed();
    // On a slow machine the save can outlast the settle delay; keep the loop
    // below from starting the next save before this one is checked.
    if let save_state::SaveState::Saving {
        changed: Some(at), ..
    } = editor.core.document.edit.save_state_mut()
    {
        *at += std::time::Duration::from_secs(3600);
    }
    while editor.core.autosave.busy() {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(matches!(
        editor.core.document.edit.save_state(),
        save_state::SaveState::Pending(_)
    ));
    let saved = |editor: &Editor| -> anyhow::Result<f32> {
        let library = editor.core.library.as_ref().unwrap();
        Ok(library
            .session
            .catalog()
            .load_edit(id, &photo)?
            .unwrap()
            .recipe
            .exposure)
    };
    assert_eq!(saved(&editor)?, 0.8);
    // A save before navigation waits for the one in flight, then saves.
    *editor.core.document.edit.save_state_mut() = settled();
    editor.autosave(&ctx);
    editor.core.document.edit.setup_mut().exposure = 1.4;
    editor.core.document.edit.save_state_mut().mark_changed();
    assert!(editor.flush());
    assert!(!editor.core.autosave.busy());
    assert!(!editor.core.document.edit.save_state().needs_save());
    assert_eq!(saved(&editor)?, 1.4);
    Ok(())
}

/// Issue 998: an autosave writes on a connection of its own; its completion
/// tells the session, so smart collections see the edit, even when the
/// document no longer takes the completion (it was saved some other way
/// while the save ran).
#[test]
fn an_autosave_tells_the_session_whether_or_not_the_document_takes_it() -> anyhow::Result<()> {
    let (_d, mut editor, ids) = crate::app::testing::editor_with_catalog(&["a.RAF"])?;
    let ctx = editor.context.clone();
    let path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    editor.core.document.catalog_photo = Some(ids[0]);
    editor.core.document.opened_at(path);
    let revision = |editor: &Editor| {
        editor
            .core
            .library
            .as_ref()
            .unwrap()
            .session
            .query_revision()
    };
    for taken in [true, false] {
        editor.core.document.edit.setup_mut().exposure += 0.2;
        *editor.core.document.edit.save_state_mut() = save_state::SaveState::Pending(
            std::time::Instant::now() - std::time::Duration::from_secs(1),
        );
        editor.autosave(&ctx);
        assert!(editor.core.autosave.busy());
        if !taken {
            editor.core.document.edit.save_state_mut().saved();
        }
        let before = revision(&editor);
        while editor.core.autosave.busy() {
            std::thread::sleep(std::time::Duration::from_millis(5));
            editor.autosave(&ctx);
        }
        assert!(revision(&editor) > before, "taken: {taken}");
    }
    Ok(())
}

/// A save autosave could not hand to its saver never started: it is finished
/// as failed, so autosave tries again even when saving here instead stops
/// early (a Copy Name that can't be saved), and saves once it can.
#[test]
fn autosave_without_a_saver_fails_and_tries_again() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let photo = photos.join("image.ARW");
    std::fs::write(&photo, b"identity fixture")?;
    let catalog = dir.path().join("test.rawmakase");
    let mut c = crate::catalog::Catalog::create(&catalog)?;
    c.add_folder(&photos)?;
    drop(c);
    let ctx = egui::Context::default();
    let mut l = crate::app::library::Library::load(&catalog, ctx.clone())?;
    let id = l.session.photos()[0].id;
    // A Copy Name typed for a copy since removed: it can't be saved.
    let copy = l.create_virtual_copy(id)?.value;
    l.session
        .catalog_mut_for_tests()
        .remove_virtual_copy(copy)?;
    l.type_copy_name_for_tests(copy, "B&W");
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(l);
    editor.core.document.catalog_photo = Some(id);
    editor.core.document.opened_at(photo.clone());
    editor.core.autosave = crate::app::develop::autosave::Autosave::gone();
    editor.core.document.edit.setup_mut().exposure = 0.8;
    *editor.core.document.edit.save_state_mut() = save_state::SaveState::Pending(
        std::time::Instant::now() - std::time::Duration::from_secs(1),
    );
    editor.autosave(&ctx);
    assert!(!editor.core.autosave.busy());
    assert!(matches!(
        editor.core.document.edit.save_state(),
        save_state::SaveState::Failed { .. }
    ));
    // Once the Copy Name is let go, the retry saves.
    editor.library_host().unwrap().discard_drafts();
    if let save_state::SaveState::Failed { retry_after, .. } =
        editor.core.document.edit.save_state_mut()
    {
        *retry_after = std::time::Instant::now();
    }
    editor.autosave(&ctx);
    while editor.core.autosave.busy() {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(!editor.core.document.edit.save_state().needs_save());
    let library = editor.core.library.as_ref().unwrap();
    let saved = library.session.catalog().load_edit(id, &photo)?.unwrap();
    assert_eq!(saved.recipe.exposure, 0.8);
    Ok(())
}

/// Issue 1668: changing photo in Develop must not block the UI thread waiting
/// for the previous photo's in-flight autosave to finish.
#[test]
fn navigating_to_another_photo_does_not_block_on_stalled_autosave() -> anyhow::Result<()> {
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (_d, mut editor, ids) =
            crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF"]).unwrap();
        let ctx = editor.context.clone();
        let a_path = editor
            .core
            .library
            .as_ref()
            .unwrap()
            .photo(ids[0])
            .unwrap()
            .path
            .clone();
        editor.core.module = Module::Develop;
        editor.core.document.catalog_photo = Some(ids[0]);
        editor.core.document.opened_at(a_path);
        editor.core.autosave = crate::app::develop::autosave::Autosave::stalled();
        editor.core.document.edit.setup_mut().exposure = 0.8;
        *editor.core.document.edit.save_state_mut() = save_state::SaveState::Pending(
            std::time::Instant::now() - std::time::Duration::from_secs(1),
        );
        editor.autosave(&ctx);
        assert!(editor.core.autosave.busy());

        editor.develop_catalog_photo(ids[1]);
        let _ = done_tx.send((
            editor.core.document.catalog_photo,
            editor.core.autosave.busy(),
        ));
    });
    let (open_photo, still_busy) = done_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("develop_catalog_photo blocked on the stalled autosave");
    assert!(open_photo.is_some());
    assert!(
        still_busy,
        "the stalled autosave should keep running in the background"
    );
    Ok(())
}

/// Navigating away with an unsaved edit queues it in FIFO order on the autosave
/// worker without blocking, and reopening a photo before its queued save lands
/// restores its unsaved edit and History instead of reading stale catalog rows.
#[test]
fn navigating_queues_saves_and_reopening_restores_in_flight_edit() -> anyhow::Result<()> {
    let (_d, mut editor, ids) =
        crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF"])?;
    let ctx = editor.context.clone();
    let path_of = |editor: &Editor, id: crate::catalog::PhotoId| {
        editor
            .core
            .library
            .as_ref()
            .unwrap()
            .photo(id)
            .unwrap()
            .path
            .clone()
    };
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    let (a_path, b_path) = (path_of(&editor, a), path_of(&editor, b));
    let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    editor.core.autosave = crate::app::develop::autosave::Autosave::gated(gate.clone());
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(a);
    editor.core.document.opened_at(a_path.clone());

    // Edit photo A (with a recorded History step) and immediately move to B
    // without waiting for the 600 ms settle delay or the gated autosave worker.
    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 1.25;
    editor.commit_edit(before, None);
    editor.develop_catalog_photo(b);
    assert_eq!(editor.core.document.catalog_photo, Some(b));
    assert!(editor.core.autosave.busy());
    assert!(
        editor
            .core
            .library
            .as_ref()
            .unwrap()
            .session
            .catalog()
            .load_edit(a, &a_path)?
            .is_none(),
        "autosave gate is still closed so catalog has not written A yet"
    );

    // Edit photo B and immediately move to C: both A and B are now queued.
    editor.core.document.opened_at(b_path.clone());
    let before_b = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = -0.5;
    editor.commit_edit(before_b, None);
    editor.develop_catalog_photo(c);
    assert_eq!(editor.core.document.catalog_photo, Some(c));

    // Reopen photo A while A's save is still held at the gate.
    let catalog = editor.core.library.as_ref().unwrap().session.catalog();
    catalog
        .db_for_tests()
        .execute("UPDATE photos SET orientation='BC' WHERE id=?", [a.0])?;
    editor.develop_catalog_photo(a);
    assert_eq!(editor.core.document.catalog_photo, Some(a));
    let load_id = editor.core.document.load_id();
    editor
        .core
        .tx
        .send(Event::Header(Box::new(worker::LoadedHeader {
            id: load_id,
            path: a_path.clone(),
            from: worker::OpenedFrom::Original,
            file: crate::storage::Identity::read(&a_path).ok(),
            metadata: Default::default(),
            recipe: Default::default(),
            export: Default::default(),
            status: "Original".into(),
        })))
        .unwrap();
    editor.events(&ctx);
    assert_eq!(editor.core.document.edit.recipe().exposure, 1.25);
    assert_eq!(editor.core.document.edit.history().steps().0.len(), 1);
    assert!(
        editor.core.document.edit.save_state().needs_save(),
        "reopened photo stays attached to its in-flight save ticket"
    );

    // Release the gate: both queued saves commit in order and A settles clean.
    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    assert_eq!(
        editor.core.document.lightroom_orientation,
        crate::lr_develop::orientation("BC")
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.autosave.busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(!editor.core.autosave.busy());
    assert!(!editor.core.document.edit.save_state().needs_save());
    let catalog = editor.core.library.as_ref().unwrap().session.catalog();
    assert_eq!(
        catalog.load_edit(a, &a_path)?.unwrap().recipe.exposure,
        1.25
    );
    assert_eq!(
        catalog.load_edit(b, &b_path)?.unwrap().recipe.exposure,
        -0.5
    );
    Ok(())
}

/// If a departed photo's queued save fails, the failure is reported and kept
/// across further navigation, blocks flush/close, and restores the unsaved edit
/// when the photo is reopened.
#[test]
fn failed_departed_autosave_is_retained_reported_and_restored_on_reopen() -> anyhow::Result<()> {
    let (_d, mut editor, ids) =
        crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF"])?;
    let ctx = editor.context.clone();
    let path_of = |editor: &Editor, id: crate::catalog::PhotoId| {
        editor
            .core
            .library
            .as_ref()
            .unwrap()
            .photo(id)
            .unwrap()
            .path
            .clone()
    };
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    let (a_path, c_path) = (path_of(&editor, a), path_of(&editor, c));
    let original_bytes = std::fs::read(&a_path)?;
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(a);
    editor.core.document.opened_at(a_path.clone());

    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 1.1;
    editor.commit_edit(before, None);

    // Replace photo A on disk before moving on so its background save fails.
    std::fs::write(&a_path, b"different file at the same path")?;
    editor.develop_catalog_photo(b);
    assert_eq!(editor.core.document.catalog_photo, Some(b));

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.autosave.busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(editor.core.autosave.has_failed());
    assert!(
        editor.core.messages.line().contains("a.RAF"),
        "expected failure message naming a.RAF, got: {}",
        editor.core.messages.line()
    );

    // Navigating to photo C must not clear the retained save failure banner.
    editor.develop_catalog_photo(c);
    let c_load = editor.core.document.load_id();
    editor
        .core
        .tx
        .send(Event::Header(Box::new(worker::LoadedHeader {
            id: c_load,
            path: c_path.clone(),
            from: worker::OpenedFrom::Original,
            file: crate::storage::Identity::read(&c_path).ok(),
            metadata: Default::default(),
            recipe: Default::default(),
            export: Default::default(),
            status: "Original".into(),
        })))
        .unwrap();
    editor.events(&ctx);
    assert!(editor.core.autosave.has_failed());
    assert!(editor.core.messages.has_entry_with("a.RAF"));

    // Synchronous flush and bounded close flush both refuse while A is unsaved.
    assert!(!editor.flush());
    assert_eq!(
        editor.flush_by(std::time::Instant::now() + std::time::Duration::from_secs(2)),
        crate::app::develop::workflow::Flushed::Failed
    );

    // Restore the original file and reopen photo A: its unsaved edit is
    // restored from the failed-save store and can now be flushed cleanly.
    std::fs::write(&a_path, &original_bytes)?;
    editor.develop_catalog_photo(a);
    let a_load = editor.core.document.load_id();
    editor
        .core
        .tx
        .send(Event::Header(Box::new(worker::LoadedHeader {
            id: a_load,
            path: a_path.clone(),
            from: worker::OpenedFrom::Original,
            file: crate::storage::Identity::read(&a_path).ok(),
            metadata: Default::default(),
            recipe: Default::default(),
            export: Default::default(),
            status: "Original".into(),
        })))
        .unwrap();
    editor.events(&ctx);
    assert_eq!(editor.core.document.edit.recipe().exposure, 1.1);
    assert!(editor.core.document.edit.save_state().needs_save());
    assert!(
        !editor.core.autosave.has_failed(),
        "ownership of A's failed save transferred back to the open document"
    );
    assert!(editor.flush());
    let catalog = editor.core.library.as_ref().unwrap().session.catalog();
    assert_eq!(catalog.load_edit(a, &a_path)?.unwrap().recipe.exposure, 1.1);
    Ok(())
}

/// Closing while a previous photo's autosave is still stalled reports Late
/// even when the currently open photo is clean, and Close without saving
/// clears any failed departed saves.
#[test]
fn closing_waits_for_departed_stalled_autosave_even_when_open_photo_is_clean() -> anyhow::Result<()>
{
    let (_d, mut editor, ids) = crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let a_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(ids[0]);
    editor.core.document.opened_at(a_path);
    editor.core.autosave = crate::app::develop::autosave::Autosave::stalled();

    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.9;
    editor.commit_edit(before, None);
    editor.develop_catalog_photo(ids[1]);
    assert!(!editor.core.document.edit.save_state().needs_save());
    assert!(editor.core.autosave.busy());

    let until = std::time::Instant::now() + std::time::Duration::from_millis(50);
    assert_eq!(
        editor.flush_by(until),
        crate::app::develop::workflow::Flushed::Late
    );
    Ok(())
}

/// Leaving an edited photo while its autosave is in flight defers its Standard
/// preview refresh until the background save lands in the catalog.
#[test]
fn deferred_left_photo_refresh_runs_once_background_autosave_settles() -> anyhow::Result<()> {
    let (_d, mut editor, ids) = crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let ctx = editor.context.clone();
    let a_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    editor.core.autosave = crate::app::develop::autosave::Autosave::gated(gate.clone());
    editor.core.module = Module::Develop;
    editor.core.stand_ins.in_develop();
    editor.core.document.catalog_photo = Some(ids[0]);
    editor.core.document.opened_at(a_path.clone());

    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 1.5;
    editor.commit_edit(before, None);
    editor.develop_catalog_photo(ids[1]);
    let catalog = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    assert!(
        editor
            .deferred_left_photos
            .contains_key(&(catalog.clone(), ids[0])),
        "left_photo should be deferred while A's autosave is still in flight"
    );

    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.autosave.busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(
        !editor.deferred_left_photos.contains_key(&(catalog, ids[0])),
        "deferred left_photo should run and clear once A's autosave settles"
    );
    assert_eq!(
        editor
            .core
            .library
            .as_ref()
            .unwrap()
            .session
            .catalog()
            .load_edit(ids[0], &a_path)?
            .unwrap()
            .recipe
            .exposure,
        1.5
    );
    Ok(())
}

/// If a photo's queued save fails while that same photo is reloading (after
/// `Document::open(Some(a))` set `catalog_photo = Some(a)` with `path = None`),
/// the failure must still be retained so `header_ready` restores the edit.
#[test]
fn failed_save_landing_while_photo_reloads_is_kept_and_restored() -> anyhow::Result<()> {
    let (_d, mut editor, ids) = crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let ctx = editor.context.clone();
    let a = ids[0];
    let b = ids[1];
    let a_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(a)
        .unwrap()
        .path
        .clone();
    let original_bytes = std::fs::read(&a_path)?;
    let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    editor.core.autosave = crate::app::develop::autosave::Autosave::gated(gate.clone());
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(a);
    editor.core.document.opened_at(a_path.clone());

    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 1.3;
    editor.commit_edit(before, None);

    // Move to B (A's save is held at the gate), then start reopening A so
    // `document.catalog_photo == Some(a)` while `document.path` is still None.
    editor.develop_catalog_photo(b);
    editor.develop_catalog_photo(a);
    assert_eq!(editor.core.document.catalog_photo, Some(a));
    assert!(editor.core.document.path.is_none());

    // Cause A's queued save to fail while A is mid-load, then release the gate.
    std::fs::remove_file(&a_path)?;
    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.autosave.busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(
        editor.core.autosave.has_failed(),
        "failure landing while photo A reloads must be retained"
    );

    // Restore file and deliver `Event::Header` for A: its unsaved edit survives.
    std::fs::write(&a_path, &original_bytes)?;
    let load_id = editor.core.document.load_id();
    editor
        .core
        .tx
        .send(Event::Header(Box::new(worker::LoadedHeader {
            id: load_id,
            path: a_path.clone(),
            from: worker::OpenedFrom::Original,
            file: crate::storage::Identity::read(&a_path).ok(),
            metadata: Default::default(),
            recipe: Default::default(),
            export: Default::default(),
            status: "Original".into(),
        })))
        .unwrap();
    editor.events(&ctx);
    assert_eq!(editor.core.document.edit.recipe().exposure, 1.3);
    assert!(editor.core.document.edit.save_state().needs_save());
    assert!(!editor.core.autosave.has_failed());
    assert!(editor.flush());
    let catalog = editor.core.library.as_ref().unwrap().session.catalog();
    assert_eq!(catalog.load_edit(a, &a_path)?.unwrap().recipe.exposure, 1.3);
    Ok(())
}

/// An unrelated departed photo's failed save must not prevent `flush()` from
/// saving the open photo; and reopening a replaced file drops its obsolete
/// failed save with a warning so it no longer blocks `flush()`.
#[test]
fn flush_saves_open_photo_despite_departed_failure_and_replaced_reopen_clears_it()
-> anyhow::Result<()> {
    let (_d, mut editor, ids) = crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let ctx = editor.context.clone();
    let (a, b) = (ids[0], ids[1]);
    let a_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(a)
        .unwrap()
        .path
        .clone();
    let b_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(b)
        .unwrap()
        .path
        .clone();
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(a);
    editor.core.document.opened_at(a_path.clone());

    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.6;
    editor.commit_edit(before, None);
    std::fs::write(&a_path, b"completely different file")?;
    editor.develop_catalog_photo(b);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.autosave.busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(editor.core.autosave.has_failed());

    // Edit photo B and call `flush()`: overall flush returns false because A
    // still failed, but B's edit IS written to the catalog.
    editor.core.document.opened_at(b_path.clone());
    let before_b = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.9;
    editor.commit_edit(before_b, None);
    assert!(!editor.flush());
    assert!(!editor.core.document.edit.save_state().needs_save());
    let catalog = editor.core.library.as_ref().unwrap().session.catalog();
    assert_eq!(catalog.load_edit(b, &b_path)?.unwrap().recipe.exposure, 0.9);

    // Reopening A with the replaced file warns and drops the obsolete failure.
    editor.develop_catalog_photo(a);
    let load_id = editor.core.document.load_id();
    editor
        .core
        .tx
        .send(Event::Header(Box::new(worker::LoadedHeader {
            id: load_id,
            path: a_path.clone(),
            from: worker::OpenedFrom::Original,
            file: crate::storage::Identity::read(&a_path).ok(),
            metadata: Default::default(),
            recipe: Default::default(),
            export: Default::default(),
            status: "Original".into(),
        })))
        .unwrap();
    editor.events(&ctx);
    assert!(!editor.core.autosave.has_failed());
    assert!(editor.flush());
    Ok(())
}

/// Switching to another catalog reconciles autosave so failures or deferred
/// preview entries from the previous catalog cannot wedge the new catalog.
#[test]
fn switching_catalogs_clears_old_catalog_autosave_failures_and_deferred_previews()
-> anyhow::Result<()> {
    let (_d1, mut editor, ids) = crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let ctx = editor.context.clone();
    let (a, b) = (ids[0], ids[1]);
    let a_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(a)
        .unwrap()
        .path
        .clone();
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(a);
    editor.core.document.opened_at(a_path.clone());
    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.7;
    editor.commit_edit(before, None);
    std::fs::remove_file(&a_path)?;
    editor.develop_catalog_photo(b);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.autosave.busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(editor.core.autosave.has_failed());

    // Install a different catalog via `catalog_arrived`.
    let d2 = tempfile::tempdir()?;
    let photos2 = d2.path().join("photos");
    std::fs::create_dir(&photos2)?;
    std::fs::write(photos2.join("c.RAF"), b"other catalog raw")?;
    let cat2 = d2.path().join("other.rawmakase");
    crate::catalog::Catalog::create(&cat2)?.add_folder(&photos2)?;
    let lib2 = crate::app::library::Library::load(&cat2, ctx.clone())?;
    editor.catalog_arrived(Ok(lib2.core), None);
    assert!(!editor.core.autosave.has_failed());
    assert!(editor.deferred_left_photos.is_empty());
    assert!(
        !editor
            .core
            .messages
            .has_entry_with("Edits not saved for a.RAF:"),
        "old catalog's Save failure banner must be retired on catalog switch"
    );
    assert!(
        editor
            .core
            .messages
            .shown_entry()
            .is_some_and(|e| e.text.contains("from the previous catalog")),
        "catalog-switch warning must not be hidden behind a stale failure banner"
    );
    assert!(editor.flush());
    Ok(())
}

/// If a photo's file is replaced on disk while its prior autosave is still
/// queued/in-flight, reopening the photo warns the user immediately and
/// abandons the obsolete in-flight job so the edit is never silently dropped
/// and the abandoned job cannot later be re-retained as a failure.
#[test]
fn reopening_replaced_photo_with_in_flight_autosave_warns_and_abandons_it() -> anyhow::Result<()> {
    let (_d, mut editor, ids) = crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let ctx = editor.context.clone();
    let (a, b) = (ids[0], ids[1]);
    let a_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(a)
        .unwrap()
        .path
        .clone();
    let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    editor.core.autosave = crate::app::develop::autosave::Autosave::gated(gate.clone());
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(a);
    editor.core.document.opened_at(a_path.clone());

    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.6;
    editor.commit_edit(before, None);

    // Leave A while its autosave is stalled on the worker, then replace A on disk.
    editor.develop_catalog_photo(b);
    assert!(editor.core.has_unsaved_autosave_for(a));
    std::fs::write(&a_path, b"different file contents replacing a.RAF")?;

    // Reopen A before the gated save finishes.
    editor.develop_catalog_photo(a);
    let load_id = editor.core.document.load_id();
    editor
        .core
        .tx
        .send(Event::Header(Box::new(worker::LoadedHeader {
            id: load_id,
            path: a_path.clone(),
            from: worker::OpenedFrom::Original,
            file: crate::storage::Identity::read(&a_path).ok(),
            metadata: Default::default(),
            recipe: Default::default(),
            export: Default::default(),
            status: "Original".into(),
        })))
        .unwrap();
    editor.events(&ctx);

    assert!(
        editor
            .core
            .messages
            .has_entry_with("changed on disk; its unsaved edit was not saved"),
        "reopening a replaced photo with an in-flight autosave must warn the user"
    );
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.0);
    assert!(!editor.core.has_unsaved_autosave_for(a));
    assert!(!editor.core.autosave.has_failed());

    // Even if the user leaves A again before the obsolete worker job completes,
    // a strict flush must NOT block on the abandoned-only queue (gate still
    // closed), and letting the worker finish later must neither retain a
    // failure nor overwrite A.
    let b_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(b)
        .unwrap()
        .path
        .clone();
    editor.develop_catalog_photo(b);
    assert!(
        editor.flush(),
        "strict flush must not block on an abandoned-only stalled autosave"
    );
    // Queue a live edit on B behind the abandoned job, release the gate, and
    // verify the live job saves while the abandoned job is ignored cleanly.
    editor.core.document.opened_at(b_path.clone());
    let before_b = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.25;
    editor.commit_edit(before_b, None);
    assert!(editor.core.enqueue_open_save());
    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    assert!(editor.flush());
    assert!(!editor.core.autosave.has_failed());
    let catalog = editor.core.library.as_ref().unwrap().session.catalog();
    assert!(catalog.load_edit(a, &a_path)?.is_none());
    assert_eq!(
        catalog.load_edit(b, &b_path)?.unwrap().recipe.exposure,
        0.25
    );
    Ok(())
}

/// While a folder change (Folder Sync or Relink) is running, due retries for
/// departed failed saves must not be submitted under their old paths, so
/// catalog reconciliation can update their paths once the change finishes.
#[test]
fn folder_change_blocks_departed_autosave_retries_until_reconciled() -> anyhow::Result<()> {
    let (_d, mut editor, ids) = crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let ctx = editor.context.clone();
    let (a, b) = (ids[0], ids[1]);
    let a_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(a)
        .unwrap()
        .path
        .clone();
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(a);
    editor.core.document.opened_at(a_path.clone());
    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.5;
    editor.commit_edit(before, None);

    // Fail A's departed save by moving its file away.
    let moved_path = a_path.with_file_name("a_moved.RAF");
    std::fs::rename(&a_path, &moved_path)?;
    editor.develop_catalog_photo(b);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.autosave.busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(editor.core.autosave.has_failed());

    // Simulate a running folder change and advance past the backoff delay:
    // `autosave_at` must leave A in `failed` rather than submitting it in flight.
    assert!(editor.core.activity.begin_folder_change());
    let future = std::time::Instant::now() + std::time::Duration::from_secs(60);
    editor.autosave_at(future);
    assert!(
        !editor.core.autosave.busy(),
        "departed retry must not start while ChangingFolder is active"
    );
    assert!(editor.core.autosave.has_failed());
    editor.core.activity.finish_dialog();
    Ok(())
}

/// Discarding one photo's retained failed save clears its own Save banner
/// without hiding another photo's unresolved failure banner.
#[test]
fn discarding_one_failed_photo_retires_only_its_save_banner() -> anyhow::Result<()> {
    let (_d, mut editor, ids) =
        crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF"])?;
    let ctx = editor.context.clone();
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    let a_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(a)
        .unwrap()
        .path
        .clone();
    let b_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(b)
        .unwrap()
        .path
        .clone();

    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(a);
    editor.core.document.opened_at(a_path.clone());
    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.3;
    editor.commit_edit(before, None);
    std::fs::remove_file(&a_path)?;
    editor.develop_catalog_photo(b);

    editor.core.document.opened_at(b_path.clone());
    let before_b = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.4;
    editor.commit_edit(before_b, None);
    std::fs::remove_file(&b_path)?;
    editor.develop_catalog_photo(c);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.autosave.busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(
        editor
            .core
            .messages
            .has_entry_with("Edits not saved for a.RAF:")
    );
    assert!(
        editor
            .core
            .messages
            .has_entry_with("Edits not saved for b.RAF:")
    );

    editor.core.discard_autosave_for(a);
    assert!(
        !editor
            .core
            .messages
            .has_entry_with("Edits not saved for a.RAF:")
    );
    assert!(
        editor
            .core
            .messages
            .has_entry_with("Edits not saved for b.RAF:")
    );

    editor.core.discard_autosave_for(b);
    assert!(
        !editor
            .core
            .messages
            .has_entry_with("Edits not saved for b.RAF:")
    );
    Ok(())
}

/// Two photos in different folders sharing the same file name (`IMG_0001.RAF`):
/// discarding one photo's failed save must keep the other photo's failure
/// banner visible until that second photo is resolved too.
#[test]
fn discarding_one_same_named_photo_keeps_the_other_photos_save_banner() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let card1 = dir.path().join("card1");
    let card2 = dir.path().join("card2");
    std::fs::create_dir_all(&card1)?;
    std::fs::create_dir_all(&card2)?;
    let card1 = std::fs::canonicalize(&card1)?;
    let card2 = std::fs::canonicalize(&card2)?;
    let p1 = card1.join("IMG_0001.RAF");
    let p2 = card2.join("IMG_0001.RAF");
    let p3 = card2.join("other.RAF");
    std::fs::write(&p1, b"card1 raw bytes")?;
    std::fs::write(&p2, b"card2 raw bytes")?;
    std::fs::write(&p3, b"other raw bytes")?;
    let cat_path = dir.path().join("test.rawmakase");
    let mut cat = crate::catalog::Catalog::create(&cat_path)?;
    cat.add_folder(&card1)?;
    cat.add_folder(&card2)?;
    drop(cat);

    let ctx = egui::Context::default();
    let lib = crate::app::library::Library::load(&cat_path, ctx.clone())?;
    let a = lib
        .session
        .photos()
        .iter()
        .find(|p| p.path == p1)
        .unwrap()
        .id;
    let b = lib
        .session
        .photos()
        .iter()
        .find(|p| p.path == p2)
        .unwrap()
        .id;
    let c = lib
        .session
        .photos()
        .iter()
        .find(|p| p.path == p3)
        .unwrap()
        .id;
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(lib);
    editor.core.module = Module::Develop;

    editor.core.document.catalog_photo = Some(a);
    editor.core.document.opened_at(p1.clone());
    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.3;
    editor.commit_edit(before, None);
    std::fs::remove_file(&p1)?;
    editor.develop_catalog_photo(b);

    editor.core.document.opened_at(p2.clone());
    let before_b = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.4;
    editor.commit_edit(before_b, None);
    std::fs::remove_file(&p2)?;
    editor.develop_catalog_photo(c);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.autosave.busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(editor.core.has_unsaved_autosave_for(a));
    assert!(editor.core.has_unsaved_autosave_for(b));
    assert!(
        editor
            .core
            .messages
            .has_entry_with("Edits not saved for IMG_0001.RAF:")
    );

    // Discarding card1/IMG_0001.RAF must NOT hide card2/IMG_0001.RAF's banner.
    editor.core.discard_autosave_for(a);
    assert!(!editor.core.has_unsaved_autosave_for(a));
    assert!(editor.core.has_unsaved_autosave_for(b));
    assert!(
        editor
            .core
            .messages
            .has_entry_with("Edits not saved for IMG_0001.RAF:"),
        "discarding one photo must not hide another same-named photo's failure banner"
    );

    // Once card2/IMG_0001.RAF is also discarded, the banner clears.
    editor.core.discard_autosave_for(b);
    assert!(
        !editor
            .core
            .messages
            .has_entry_with("Edits not saved for IMG_0001.RAF:")
    );
    Ok(())
}

/// Opening another photo while a third photo still has a departed failure must
/// clear the previous open photo's unnamed `"Edits not saved: …"` banner, and
/// a synchronous flush saving the open photo must likewise retire its own
/// banner while keeping the departed photo's failure banner visible.
#[test]
fn opening_or_flushing_clears_open_photo_save_banner_while_departed_photo_fails()
-> anyhow::Result<()> {
    let (_d, mut editor, ids) =
        crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF"])?;
    let ctx = editor.context.clone();
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    let a_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(a)
        .unwrap()
        .path
        .clone();
    let b_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(b)
        .unwrap()
        .path
        .clone();
    let c_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(c)
        .unwrap()
        .path
        .clone();

    // 1. Fail C as a departed photo so its named banner stays retained.
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(c);
    editor.core.document.opened_at(c_path.clone());
    let before_c = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.2;
    editor.commit_edit(before_c, None);
    std::fs::remove_file(&c_path)?;
    editor.develop_catalog_photo(a);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.autosave.busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(
        editor
            .core
            .messages
            .has_entry_with("Edits not saved for c.RAF:")
    );

    // 2. Fail open photo A's save transiently (unnamed `"Edits not saved: …"`).
    //    While the unnamed banner is active, status_save_error() suppresses duplication;
    //    then synchronous flush saving A clears that active banner while keeping C's.
    editor.core.document.opened_at(a_path.clone());
    let before_a = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.7;
    editor.commit_edit(before_a, None);
    let a_backup = a_path.with_extension("bak");
    std::fs::rename(&a_path, &a_backup)?;
    assert!(!editor.flush_open_only());
    assert!(editor.core.messages.has_entry_with("Edits not saved: "));
    assert!(
        editor.status_save_error().is_none(),
        "status line must not duplicate an active open-photo banner"
    );
    std::fs::rename(&a_backup, &a_path)?;
    assert!(editor.flush_open_only());
    assert!(
        !editor.core.messages.has_entry_with("Edits not saved: "),
        "synchronous flush saving A must clear its active unnamed banner"
    );
    assert!(
        editor
            .core
            .messages
            .has_entry_with("Edits not saved for c.RAF:")
    );

    // 3. Fail A again, dismiss A's banner while C's banner remains: status line
    //    must still show A's error (and likewise for Protected save state).
    let before_a2 = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.8;
    editor.commit_edit(before_a2, None);
    std::fs::rename(&a_path, &a_backup)?;
    assert!(!editor.flush_open_only());
    assert!(editor.core.messages.has_entry_with("Edits not saved: "));
    let open_id = editor
        .core
        .messages
        .entries()
        .iter()
        .find(|e| e.text.starts_with("Edits not saved: "))
        .unwrap()
        .id;
    editor.core.messages.dismiss(|e| e.id == open_id);
    assert!(
        editor.status_save_error().is_some(),
        "dismissed open-photo failure must stay visible in the status line even while a departed banner is up"
    );
    std::fs::rename(&a_backup, &a_path)?;
    assert!(editor.flush_open_only());

    // Protected save state must also remain visible in the status line while C's banner is up.
    editor
        .core
        .document
        .edit
        .save_state_mut()
        .protect("protected reason".into());
    assert_eq!(editor.status_save_error(), Some("protected reason"));
    *editor.core.document.edit.save_state_mut() = save_state::SaveState::Clean;

    // 4. Fail A again while open, restore A, and navigate to B: `load_raw_inner`
    //    must clear A's unnamed banner immediately (even before `header_ready`),
    //    and keep C's named banner.
    let before_a3 = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.9;
    editor.commit_edit(before_a3, None);
    std::fs::rename(&a_path, &a_backup)?;
    assert!(!editor.flush_open_only());
    assert!(editor.core.messages.has_entry_with("Edits not saved: "));
    std::fs::rename(&a_backup, &a_path)?;

    editor.develop_catalog_photo(b);
    assert!(
        !editor.core.messages.has_entry_with("Edits not saved: "),
        "leaving A must clear A's unnamed banner immediately, even before B's header arrives"
    );
    assert!(
        editor
            .core
            .messages
            .has_entry_with("Edits not saved for c.RAF:"),
        "departed photo C's banner must remain visible"
    );
    let load_id = editor.core.document.load_id();
    editor
        .core
        .tx
        .send(Event::Header(Box::new(worker::LoadedHeader {
            id: load_id,
            path: b_path.clone(),
            from: worker::OpenedFrom::Original,
            file: crate::storage::Identity::read(&b_path).ok(),
            metadata: Default::default(),
            recipe: Default::default(),
            export: Default::default(),
            status: "Original".into(),
        })))
        .unwrap();
    editor.events(&ctx);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.autosave.busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }

    assert!(
        !editor.core.messages.has_entry_with("Edits not saved: "),
        "previous open photo's unnamed banner must stay cleared after B opens"
    );
    assert!(
        editor
            .core
            .messages
            .has_entry_with("Edits not saved for c.RAF:"),
        "departed photo C's banner must remain visible"
    );
    let catalog = editor.core.library.as_ref().unwrap().session.catalog();
    assert_eq!(catalog.load_edit(a, &a_path)?.unwrap().recipe.exposure, 0.9);
    Ok(())
}

/// `quitting_would_cut_off_work()` must report true when the open photo is
/// clean but a departed photo still has an in-flight or retained-failed
/// background autosave, so macOS Dock quit / logout always routes through the
/// close guard instead of terminating immediately.
#[test]
fn quitting_would_cut_off_work_tracks_in_flight_and_failed_departed_autosaves() -> anyhow::Result<()>
{
    let (_d, mut editor, ids) = crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let ctx = editor.context.clone();
    let (a, b) = (ids[0], ids[1]);
    let a_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(a)
        .unwrap()
        .path
        .clone();
    let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    editor.core.autosave = crate::app::develop::autosave::Autosave::gated(gate.clone());
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(a);
    editor.core.document.opened_at(a_path.clone());
    assert!(!editor.quitting_would_cut_off_work());

    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.5;
    editor.commit_edit(before, None);

    // Move to B while A's save is gated in flight: open document is clean, but
    // quitting must still be guarded while A's autosave is in flight.
    editor.develop_catalog_photo(b);
    assert!(!editor.core.document.edit.save_state().needs_save());
    assert!(editor.core.autosave.busy());
    assert!(
        editor.quitting_would_cut_off_work(),
        "in-flight departed autosave must hold the quit guard"
    );

    // Remove A and release the gate so A's save fails and is retained:
    // quitting must still be guarded while A's failed save is retained.
    std::fs::remove_file(&a_path)?;
    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.autosave.busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(!editor.core.autosave.busy());
    assert!(editor.core.autosave.has_failed());
    assert!(
        editor.quitting_would_cut_off_work(),
        "retained-failed departed autosave must hold the quit guard"
    );

    // Once discarded, quitting is no longer blocked.
    editor.core.discard_autosave_for(a);
    assert!(!editor.quitting_would_cut_off_work());
    Ok(())
}

/// After the first Develop edit to an online JPEG, switching to Library Loupe
/// while its autosave is still in flight must immediately select Develop's
/// viewport (`loupe_develops() == Some(id)`) without waiting for autosave.
#[test]
fn jpeg_first_edit_stays_developed_in_library_loupe_while_autosave_is_in_flight()
-> anyhow::Result<()> {
    let (_d, mut editor, ids) = crate::app::testing::editor_with_catalog(&["photo.jpg"])?;
    let id = ids[0];
    let path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(id)
        .unwrap()
        .path
        .clone();
    let gate = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    editor.core.autosave = crate::app::develop::autosave::Autosave::gated(gate.clone());
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(id);
    editor.core.document.opened_at(path);

    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 0.6;
    editor.commit_edit(before, None);

    assert!(editor.flush_for_navigation());
    assert!(editor.core.autosave.busy());
    if let Some(mut library) = editor.library_host() {
        library.reveal(id);
        library.open_loupe();
    }
    editor.core.module = Module::Library;
    assert_eq!(
        editor.core.library.as_ref().unwrap().loupe_develops(),
        Some(id),
        "online JPEG with in-flight first edit must stay developed in Loupe"
    );

    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    editor.core.drain_autosave_blocking();
    assert_eq!(
        editor.core.library.as_ref().unwrap().loupe_develops(),
        Some(id)
    );
    Ok(())
}

/// Retrying a departed photo's failed background autosave synchronously in
/// `flush` must still note the photo for the Library's Edit filter even if the
/// Library drew and cleared `edits_unread` while the save was failed.
#[test]
fn retrying_failed_departed_autosave_notes_photo_as_edited() -> anyhow::Result<()> {
    let (_d, mut editor, ids) = crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let ctx = editor.context.clone();
    let (a, b) = (ids[0], ids[1]);
    let a_path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(a)
        .unwrap()
        .path
        .clone();
    let original_bytes = std::fs::read(&a_path)?;
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(a);
    editor.core.document.opened_at(a_path.clone());

    let before = editor.core.document.edit.recipe().clone();
    editor.core.document.edit.setup_mut().exposure = 1.1;
    editor.commit_edit(before, None);

    // Replace photo A on disk before leaving so its background autosave fails.
    std::fs::write(&a_path, b"different file at the same path")?;
    editor.develop_catalog_photo(b);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.autosave.busy() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.autosave(&ctx);
    }
    assert!(editor.core.autosave.has_failed());

    // Library draws while A's save is still failed, draining `edits_unread`.
    {
        let library = editor.core.library.as_mut().unwrap();
        library.filters.edit = crate::collection_rules::EditStatus::Edited;
        assert!(!library.read_edits());
        assert!(!library.photo(a).unwrap().edited);
    }

    // Restoring A and flushing retries the departed save synchronously; the
    // Library must now see A as edited on its next draw.
    std::fs::write(&a_path, &original_bytes)?;
    assert!(editor.flush());
    let library = editor.core.library.as_mut().unwrap();
    assert!(library.read_edits());
    assert!(library.photo(a).unwrap().edited);
    Ok(())
}
