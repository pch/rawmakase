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
