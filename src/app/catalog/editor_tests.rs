//! Editor tests of `catalog`: the whole editor driven through its frames.
use crate::app::testing::*;
use crate::app::*;

#[test]
fn a_photo_from_outside_the_library_opens_import_add_and_does_not_scan_subfolders()
-> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("photos.rawmakase");
    crate::catalog::Catalog::create(&path)?;
    let archive = dir.path().join("archive");
    let nested = archive.join("2025/trip");
    std::fs::create_dir_all(&nested)?;
    let raw = archive.join("photo.ARW");
    let sibling = archive.join("sibling.ARW");
    let deep = nested.join("deep.ARW");
    std::fs::write(&raw, b"identity fixture")?;
    std::fs::write(&sibling, b"sibling fixture")?;
    std::fs::write(&deep, b"deep fixture")?;
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(library::Library::load(&path, ctx.clone())?);
    // Opening an uncataloged photo routes into Import Photos (Add mode) instead
    // of silently scanning its parent folder and subfolders.
    editor.open(raw.clone());
    assert!(editor.file_ops.import_open());
    assert_eq!(
        editor.file_ops.import_mode(),
        crate::app::file_ops::ImportMode::Add
    );
    assert!(!editor.file_ops.import_settings_mut().subfolders);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while (editor.file_ops.import_scanning() || editor.file_ops.import_running())
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(10));
        editor.events(&ctx);
    }
    // Only top-level photos appear; nested subfolders are never scanned. Only
    // the opened file is checked, and the unchecked sibling was not read on disk.
    assert_eq!(
        editor.file_ops.import_add_rows(),
        vec![
            ("photo.ARW".into(), true, false, true),
            ("sibling.ARW".into(), false, false, false),
        ]
    );
    // Confirming Import adds ONLY the selected photo and opens it in Develop.
    editor.press_import();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.file_ops.import_running() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
        editor.events(&ctx);
    }
    let raw = raw.canonicalize()?;
    let photos = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .photos()
        .to_vec();
    assert_eq!(photos.len(), 1, "only the selected file enters the catalog");
    assert_eq!(photos[0].path, raw);
    assert_eq!(editor.core.document.catalog_photo, Some(photos[0].id));
    assert!(editor.core.module == Module::Develop);
    Ok(())
}

#[test]
fn a_dropped_folder_is_added_itself_not_its_parent() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("photos.rawmakase");
    crate::catalog::Catalog::create(&path)?;
    let parent = dir.path().join("card");
    let trip = parent.join("trip");
    std::fs::create_dir_all(&trip)?;
    std::fs::write(trip.join("in.ARW"), b"identity fixture")?;
    std::fs::write(parent.join("beside.ARW"), b"identity fixture")?;
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(library::Library::load(&path, ctx.clone())?);
    // As if dropped on the window.
    editor.open(trip);
    settle_catalog(&mut editor, &ctx);
    let names: Vec<_> = editor
        .core
        .library
        .as_ref()
        .map(|l| {
            l.session
                .photos()
                .iter()
                .map(|p| p.filename.clone())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(names, ["in.ARW"]);
    assert!(!editor.waiting.photo_waits());
    assert!(editor.core.module == Module::Library);
    Ok(())
}

#[test]
fn dropping_a_folder_shows_it_instead_of_unrelated_catalog_photos() -> anyhow::Result<()> {
    let (dir, mut editor, _) = editor_with_catalog(&["unrelated.ARW"])?;
    let folder = dir.path().join("trip");
    std::fs::create_dir_all(folder.join("day1"))?;
    std::fs::write(folder.join("one.ARW"), b"one")?;
    std::fs::write(folder.join("day1/two.ARW"), b"two")?;
    let ctx = editor.context.clone();
    editor.dropped(vec![folder.clone()]);
    settle_catalog(&mut editor, &ctx);
    let library = editor.core.library.as_ref().unwrap();
    assert_eq!(library.session.photos().len(), 3);
    let mut shown: Vec<_> = library
        .shown()
        .iter()
        .map(|id| library.photo(*id).unwrap().filename.clone())
        .collect();
    shown.sort();
    assert_eq!(shown, ["one.ARW", "two.ARW"]);
    assert!(!library.source_key().is_empty());
    // Dropping an already catalogued subfolder narrows the source too.
    editor.dropped(vec![folder.join("day1")]);
    settle_catalog(&mut editor, &ctx);
    let library = editor.core.library.as_ref().unwrap();
    assert_eq!(library.shown().len(), 1);
    assert_eq!(
        library.photo(library.shown()[0]).unwrap().filename,
        "two.ARW"
    );
    Ok(())
}

#[test]
fn dropping_a_relocated_folders_parent_does_not_select_its_logical_siblings() -> anyhow::Result<()>
{
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("photos");
    for (folder, name) in [("a/b", "inside.ARW"), ("a/c", "outside.ARW")] {
        std::fs::create_dir_all(root.join(folder))?;
        std::fs::write(root.join(folder).join(name), name.as_bytes())?;
    }
    let path = dir.path().join("test.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&path)?;
    catalog.add_folder(&root)?;
    let moved = catalog
        .folders()?
        .into_iter()
        .find(|f| f.relative == "a/b")
        .unwrap()
        .id;
    let incoming = dir.path().join("incoming");
    std::fs::create_dir(&incoming)?;
    std::fs::rename(root.join("a/b"), incoming.join("x"))?;
    catalog.relink_folder(moved, &incoming.join("x"))?;
    drop(catalog);
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
    editor.set_library(library::Library::load(&path, ctx.clone())?);
    editor.dropped(vec![incoming]);
    settle_catalog(&mut editor, &ctx);
    let library = editor.core.library.as_ref().unwrap();
    let shown: Vec<_> = library
        .shown()
        .iter()
        .map(|id| library.photo(*id).unwrap().filename.clone())
        .collect();
    assert_eq!(
        shown,
        ["inside.ARW"],
        "source={} roots={:?} folders={:?} status={}",
        library.source_key(),
        library.session.roots(),
        library.session.folders(),
        editor.core.messages.line()
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn dropping_a_folder_mapped_through_a_symlink_selects_it_and_clears_old_filters()
-> anyhow::Result<()> {
    let (dir, mut editor, _) = editor_with_catalog(&["outside.ARW"])?;
    let real = dir.path().join("real");
    let alias = dir.path().join("alias");
    std::fs::create_dir(&real)?;
    std::fs::write(real.join("inside.ARW"), b"inside")?;
    std::os::unix::fs::symlink(&real, &alias)?;
    let library = editor.core.library.as_mut().unwrap();
    let old_root = library.session.roots()[0].0;
    library.session.catalog_mut_for_tests().add_folder(&real)?;
    let root = library
        .session
        .catalog()
        .folders()?
        .into_iter()
        .find(|f| f.path == real.canonicalize().unwrap())
        .unwrap()
        .root;
    library
        .session
        .catalog_mut_for_tests()
        .relink_root(root, &alias)?;
    library.refresh()?;
    library.click_folder_for_tests(&format!("root:{old_root}"));
    editor.core.session.layout_mut().query = "outside".into();
    let ctx = editor.context.clone();
    editor.dropped(vec![alias]);
    settle_catalog(&mut editor, &ctx);
    let library = editor.core.library.as_ref().unwrap();
    let shown: Vec<_> = library
        .shown()
        .iter()
        .map(|id| library.photo(*id).unwrap().filename.clone())
        .collect();
    assert_eq!(shown, ["inside.ARW"]);
    assert_eq!(library.source_key(), format!("root:{root}"));
    Ok(())
}

#[test]
fn dropping_several_folders_adds_each_of_them() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("photos.rawmakase");
    crate::catalog::Catalog::create(&path)?;
    let (trip, home, card) = (
        dir.path().join("trip"),
        dir.path().join("home"),
        dir.path().join("card"),
    );
    for folder in [&trip, &home, &card] {
        std::fs::create_dir(folder)?;
    }
    std::fs::write(trip.join("t.ARW"), b"trip")?;
    std::fs::write(home.join("h.ARW"), b"home")?;
    std::fs::write(card.join("c1.ARW"), b"card 1")?;
    std::fs::write(card.join("c2.ARW"), b"card 2")?;
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(library::Library::load(&path, ctx.clone())?);
    let names = |editor: &Editor| -> Vec<String> {
        let mut names: Vec<String> = editor
            .core
            .library
            .as_ref()
            .map(|l| {
                l.session
                    .photos()
                    .iter()
                    .map(|p| p.filename.clone())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    };

    editor.dropped(vec![trip, home]);
    // Writing the catalog: closing the window waits for it.
    assert!(editor.core.activity.is_changing_folder());
    settle_catalog(&mut editor, &ctx);
    assert_eq!(names(&editor), ["h.ARW", "t.ARW"]);

    // Dropping two uncataloged photos routes into Import Photos (Add mode)
    // with only those two checked, leaving subfolders and siblings untouched.
    std::fs::write(card.join("c3.ARW"), b"card 3")?;
    std::fs::create_dir_all(card.join("nested"))?;
    std::fs::write(card.join("nested/deep.ARW"), b"deep")?;
    editor.dropped(vec![card.join("c1.ARW"), card.join("c2.ARW")]);
    assert!(editor.file_ops.import_open());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.file_ops.import_scanning() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
        editor.events(&ctx);
    }
    assert_eq!(
        editor.file_ops.import_add_rows(),
        vec![
            ("c1.ARW".into(), true, false, true),
            ("c2.ARW".into(), true, false, true),
            ("c3.ARW".into(), false, false, false),
        ]
    );
    editor.press_import();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.file_ops.import_running() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
        editor.events(&ctx);
    }
    assert_eq!(names(&editor), ["c1.ARW", "c2.ARW", "h.ARW", "t.ARW"]);
    let library = editor.core.library.as_ref().unwrap();
    let mut shown: Vec<_> = library
        .shown()
        .iter()
        .map(|id| library.photo(*id).unwrap().filename.clone())
        .collect();
    shown.sort();
    assert_eq!(shown, ["c1.ARW", "c2.ARW"]);

    assert!(editor.core.module == Module::Library);
    assert_eq!(editor.core.document.catalog_photo, None);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_dropped_folder_that_fails_leaves_the_others_added() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("photos.rawmakase");
    crate::catalog::Catalog::create(&path)?;
    let (good, locked) = (dir.path().join("good"), dir.path().join("locked"));
    std::fs::create_dir(&good)?;
    std::fs::create_dir(&locked)?;
    std::fs::write(good.join("g.ARW"), b"good")?;
    std::fs::write(locked.join("l.ARW"), b"locked")?;
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000))?;
    // Root reads it anyway; nothing to test then.
    if std::fs::read_dir(&locked).is_ok() {
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))?;
        return Ok(());
    }
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(library::Library::load(&path, ctx.clone())?);
    editor.dropped(vec![good, locked.clone()]);
    settle_catalog(&mut editor, &ctx);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755))?;
    let library = editor.core.library.as_ref().unwrap();
    let names: Vec<_> = library
        .session
        .photos()
        .iter()
        .map(|p| &p.filename)
        .collect();
    assert_eq!(names, ["g.ARW"]);
    assert!(
        editor.core.messages.line().contains("Not added: locked"),
        "{}",
        editor.core.messages.line()
    );
    Ok(())
}

#[test]
fn removing_a_folder_closes_its_photo_and_leaves_the_files() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("photos.rawmakase");
    let photos = dir.path().join("photos");
    std::fs::create_dir_all(photos.join("trip"))?;
    std::fs::write(photos.join("home.ARW"), b"identity fixture")?;
    std::fs::write(photos.join("trip/away.ARW"), b"identity fixture 2")?;
    crate::catalog::Catalog::create(&path)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(library::Library::load(&path, ctx)?);
    let library = editor.core.library.as_ref().unwrap();
    let away = library
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "away.ARW")
        .unwrap()
        .id;
    let trip: std::collections::HashSet<_> = library
        .session
        .folders()
        .iter()
        .filter(|f| f.relative.trim_end_matches('/') == "trip")
        .map(|f| f.id)
        .collect();
    assert_eq!(trip.len(), 1);
    editor.core.document.catalog_photo = Some(away);
    editor.core.module = Module::Develop;
    // Still loading, and the reference too.
    let (loading, _) = editor.core.document.start_load();
    editor.reference.photo = Some(away);

    // Chosen in another catalog, confirmed after this one opened: refused.
    let removal = |catalog| library::FolderRemoval {
        catalog,
        name: "trip".into(),
        folders: trip.clone(),
        photos: 1,
        empty_root: None,
        exported: None,
    };
    let other = crate::catalog::CatalogLocation::File(dir.path().join("other.rawmakase"));
    editor.remove_folders(&removal(other));
    assert_eq!(
        editor.core.library.as_ref().unwrap().session.photos().len(),
        2
    );
    assert!(
        editor.core.messages.line().contains("another catalog"),
        "{}",
        editor.core.messages.line()
    );

    editor.remove_folders(&removal(crate::catalog::CatalogLocation::File(path)));
    let names: Vec<_> = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .photos()
        .iter()
        .map(|p| p.filename.clone())
        .collect();
    assert_eq!(names, ["home.ARW"]);
    assert_eq!(editor.core.document.catalog_photo, None);
    assert!(editor.core.module == Module::Library);
    assert!(
        editor.core.messages.line().contains("still on disk"),
        "{}",
        editor.core.messages.line()
    );
    // The load's late results are no longer its.
    assert!(!editor.core.document.loading());
    assert_ne!(editor.core.document.load_id(), loading);
    assert_eq!(editor.reference.photo, None);
    assert!(photos.join("trip/away.ARW").is_file());
    Ok(())
}

#[test]
fn a_first_launch_opens_a_new_catalog_beside_the_session() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let session = || crate::app::preferences::session::Session {
        no_update_checks: true,
        ..Default::default()
    };
    let ctx = egui::Context::default();
    let mut editor =
        Editor::with_context(&ctx, None, session(), Some(dir.path().join("session.json")));
    settle_catalog(&mut editor, &ctx);
    let catalog = dir.path().join("Photos.rawmakase");
    assert!(catalog.is_file());
    assert_eq!(
        editor
            .core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location()),
        Some(&crate::catalog::CatalogLocation::File(catalog.clone()))
    );
    // The next launch opens it as the last catalog, not as a new one.
    editor.save_session()?;
    drop(editor);
    let saved: crate::app::preferences::session::Session =
        serde_json::from_slice(&std::fs::read(dir.path().join("session.json"))?)?;
    assert_eq!(saved.last_path.as_ref(), Some(&catalog));

    // A catalog used before that is missing now (on an unplugged drive) is
    // not replaced by a new one.
    let elsewhere = tempfile::tempdir()?;
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            last_path: Some(elsewhere.path().join("Offline.rawmakase")),
            ..session()
        },
        Some(elsewhere.path().join("session.json")),
    );
    settle_catalog(&mut editor, &ctx);
    assert!(editor.core.library.is_none());
    assert!(!elsewhere.path().join("Photos.rawmakase").exists());
    // Saving the session meanwhile keeps naming it, so the next launch is
    // not taken for a first one.
    editor.save_session()?;
    let saved: crate::app::preferences::session::Session =
        serde_json::from_slice(&std::fs::read(elsewhere.path().join("session.json"))?)?;
    assert_eq!(
        saved.last_path,
        Some(elsewhere.path().join("Offline.rawmakase"))
    );
    Ok(())
}

#[test]
fn a_virtual_copy_made_in_develop_keeps_the_unsaved_edit_and_opens() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let photo = photos.join("image.ARW");
    std::fs::write(&photo, b"identity fixture")?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let l = library::Library::load(&catalog, ctx.clone())?;
    let id = l.session.photos()[0].id;
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(l);
    editor.core.module = Module::Develop;
    editor.core.document.catalog_photo = Some(id);
    editor.core.document.opened_at(photo.clone());
    editor.core.document.edit.setup_mut().exposure = 0.7;
    editor.core.document.edit.save_state_mut().mark_changed();
    editor.virtual_copy(library::CopyAction::Create(id));
    let library = editor.core.library.as_ref().unwrap();
    let copy = library
        .session
        .photos()
        .iter()
        .find(|p| p.id != id)
        .unwrap();
    assert_eq!((copy.master, copy.copy_name.as_str()), (Some(id), "Copy 1"));
    assert_eq!(library.selected(), Some(copy.id));
    assert_eq!(editor.core.document.catalog_photo, Some(copy.id));
    for photo_id in [id, copy.id] {
        let saved = library
            .session
            .catalog()
            .load_edit(photo_id, &photo)?
            .unwrap();
        assert_eq!(saved.recipe.exposure, 0.7);
    }
    Ok(())
}

#[test]
fn removing_a_copy_from_the_library_stays_in_the_library() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("image.ARW"), b"identity fixture")?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let mut l = library::Library::load(&catalog, ctx.clone())?;
    let master = l.session.photos()[0].id;
    let copy = l.create_virtual_copy(master)?.value;
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(l);
    // The copy was last open in Develop; the user is back in the Library.
    editor.core.document.catalog_photo = Some(copy);
    editor.core.module = Module::Library;
    editor.modal = Some(Modal::RemoveCopy(copy));
    // Return alone never confirms the dialog.
    let input = egui::RawInput {
        events: vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }],
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| editor.remove_copy_window(ui.ctx()));
    output.textures_delta.clear();
    assert!(matches!(editor.modal, Some(Modal::RemoveCopy(id)) if id == copy));
    assert!(editor.core.library.as_ref().unwrap().photo(copy).is_some());
    editor.modal = None;
    editor.remove_virtual_copy(copy);
    assert!(editor.core.module == Module::Library);
    assert_eq!(editor.core.document.catalog_photo, None);
    let library = editor.core.library.as_ref().unwrap();
    assert!(library.photo(copy).is_none());
    assert_eq!(library.selected(), Some(master));
    Ok(())
}

/// A virtual copy still loading in the Library's Loupe, removed: no master opens in
/// its place, so the copy's load must not refill the document once it reports, and
/// what was shown of it goes, as when any other open photo is closed.
#[test]
fn removing_a_copy_still_loading_outside_develop_ends_its_load() -> anyhow::Result<()> {
    let (_dir, _ctx, mut editor, [a, _]) = two_photo_editor()?;
    let copy = editor
        .core
        .library
        .as_mut()
        .unwrap()
        .create_virtual_copy(a)?
        .value;
    let path = editor
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(a)
        .unwrap()
        .path
        .clone();
    assert!(editor.load_raw(path, Some(copy)));
    assert_eq!(editor.core.module, Module::Library);
    let ticket = editor.core.document.load_id();
    assert!(editor.core.document.loading());
    editor.view.zoom.on = true;
    let presets = editor.core.presets.revision();
    editor.remove_virtual_copy(copy);
    assert_eq!(editor.core.document.catalog_photo, None);
    assert_ne!(
        editor.core.document.load_id(),
        ticket,
        "the copy's load still counts"
    );
    assert!(!editor.core.document.loading());
    assert!(!editor.view.zoom.on);
    assert!(editor.core.presets.revision() > presets);
    Ok(())
}

#[test]
fn a_copy_name_that_cannot_be_saved_keeps_the_app_from_moving_on() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("image.ARW"), b"identity fixture")?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let mut l = library::Library::load(&catalog, ctx.clone())?;
    let first = l.session.photos()[0].id;
    let copy = l.create_virtual_copy(first)?.value;
    // A copy that is gone from the catalog cannot be renamed.
    l.session
        .catalog_mut_for_tests()
        .remove_virtual_copy(copy)?;
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(l);
    editor
        .library_host()
        .unwrap()
        .set_copy_name_draft(copy, "B&W");
    assert!(!editor.flush());
    editor.library_host().unwrap().discard_drafts();
    assert!(editor.flush());
    Ok(())
}

#[test]
fn opening_a_file_picks_its_master_after_a_copy_is_promoted() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let photo = photos.join("image.ARW");
    std::fs::write(&photo, b"identity fixture")?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let mut l = library::Library::load(&catalog, ctx.clone())?;
    let first = l.session.photos()[0].id;
    let copy = l.create_virtual_copy(first)?.value;
    l.set_copy_as_master(copy)?;
    let path = l.photo(copy).unwrap().path.clone();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(l);
    assert_eq!(editor.catalog_photo_at(&path), Some(copy));
    Ok(())
}

/// The catalog the editor works on, read again from where `editor_with_catalog` made it.
fn reread(d: &tempfile::TempDir) -> Box<library::LibraryCore> {
    library::Library::load(&d.path().join("test.rawmakase"), egui::Context::default())
        .unwrap()
        .core
}

/// A failed catalog operation gives up the outside photo waiting for it and the open photo
/// it was to follow, but keeps the launch place: the next catalog still restores it.
#[test]
fn a_failed_catalog_keeps_the_launch_place_and_drops_what_waited_for_it() -> anyhow::Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF"])?;
    e.waiting = crate::app::catalog::Waiting::restoring(CatalogPlace {
        source: String::new(),
        photo: Some(ids[1]),
        module: Module::Library,
    });
    e.waiting.open_once_ready(d.path().join("outside.ARW"));
    e.catalog_arrived(
        Err("the catalog could not be read".into()),
        Some((ids[0], None)),
    );
    assert!(!e.waiting.photo_waits());
    assert!(e.waiting.restores());
    e.catalog_ready(Ok(reread(&d)));
    assert!(!e.waiting.restores());
    assert_eq!(e.core.library.as_ref().unwrap().selected(), Some(ids[1]));
    Ok(())
}

/// The launch place is restored once: a catalog arriving later does not go back to it.
#[test]
fn the_launch_place_is_restored_once() -> anyhow::Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF"])?;
    e.waiting = crate::app::catalog::Waiting::restoring(CatalogPlace {
        source: String::new(),
        photo: Some(ids[1]),
        module: Module::Library,
    });
    e.catalog_ready(Ok(reread(&d)));
    assert_eq!(e.core.library.as_ref().unwrap().selected(), Some(ids[1]));
    e.catalog_ready(Ok(reread(&d)));
    assert_ne!(e.core.library.as_ref().unwrap().selected(), Some(ids[1]));
    Ok(())
}

/// What a catalog operation says while it runs goes once its result arrives, whether the
/// catalog opened, folders were added or it failed.
#[test]
fn the_catalog_status_goes_when_its_result_arrives() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let ctx = e.context.clone();
    for result in [
        Event::CatalogReady(Err("broken".into())),
        Event::CatalogReady(Ok(Box::new(super::types::ReadyCatalog::new(
            crate::catalog_session::CatalogSession::open(&d.path().join("test.rawmakase").into())?,
        )))),
        Event::FoldersAdded {
            result: Err("broken".into()),
            source: Vec::new(),
        },
        Event::FolderSyncApplied(Err("broken".into())),
    ] {
        e.core
            .tx
            .send(Event::CatalogWorking("Opening the catalog…".into()))
            .unwrap();
        e.events(&ctx);
        assert_eq!(e.core.catalog_work(), Some("Opening the catalog…"));
        e.core.tx.send(result).unwrap();
        e.events(&ctx);
        assert!(e.core.catalog_work().is_none());
    }
    Ok(())
}

/// A photo opened while the catalog is still opening waits for it, then opens
/// Import Photos (Add mode) once the catalog is ready and opens in Develop
/// after Import is confirmed.
#[test]
fn a_photo_opened_while_the_catalog_opens_waits_then_is_added_and_opened() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("photos.rawmakase");
    crate::catalog::Catalog::create(&path)?;
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside)?;
    let raw = outside.join("photo.ARW");
    std::fs::write(&raw, b"identity fixture")?;
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    // The catalog is opening (its dialog), and the photo comes meanwhile.
    assert!(editor.core.activity.begin_dialog());
    editor.open(raw.clone());
    assert!(editor.waiting.photo_waits());
    editor.catalog_ready(Ok(library::Library::load(&path, ctx.clone())?.core));
    assert!(!editor.waiting.photo_waits());
    assert!(editor.file_ops.import_open());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.file_ops.import_scanning() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
        editor.events(&ctx);
    }
    editor.press_import();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.file_ops.import_running() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
        editor.events(&ctx);
    }
    let raw = raw.canonicalize()?;
    let id = editor
        .core
        .library
        .as_ref()
        .and_then(|l| l.session.photos().iter().find(|p| p.path == raw))
        .map(|p| p.id);
    assert!(id.is_some());
    assert_eq!(editor.core.document.catalog_photo, id);
    assert!(editor.core.module == Module::Develop);
    Ok(())
}

/// After a synchronization the open photo stays open when the catalog read again still
/// lists it where its file was found; listed somewhere else, it closes.
#[test]
fn the_open_photo_stays_after_a_sync_only_where_its_file_was_found() -> anyhow::Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    e.core.module = Module::Develop;
    e.core.document.catalog_photo = Some(ids[0]);
    e.catalog_arrived(Ok(reread(&d)), Some((ids[0], None)));
    assert_eq!(e.core.document.catalog_photo, Some(ids[0]));
    e.catalog_arrived(
        Ok(reread(&d)),
        Some((ids[0], Some(d.path().join("elsewhere/a.RAF")))),
    );
    assert_eq!(e.core.document.catalog_photo, None);
    Ok(())
}

/// A catalog of an earlier format opened again (File → Open Catalog, a folder
/// change, a Lightroom import) says how far its upgrade has got, and opens.
#[test]
fn reopening_an_earlier_catalog_reports_its_upgrade() -> anyhow::Result<()> {
    let mut earlier = crate::catalog::upgrade_fixtures::Earlier::new(6, 2)?;
    earlier.set_edit(0, &crate::model::recipe::Recipe::default())?;
    earlier.close();
    let (tx, rx) = std::sync::mpsc::channel();
    let wake = crate::app::shell::host::noop_wake();
    let event = super::folder_locations::reopened(
        &crate::catalog::CatalogLocation::File(earlier.path.clone()),
        true,
        Default::default(),
        &tx,
        &wake,
    );
    let Event::CatalogReady(Ok(ready)) = event else {
        panic!("the catalog opens");
    };
    let said: Vec<String> = rx
        .try_iter()
        .filter_map(|e| match e {
            Event::CatalogWorking(text) => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(
        said.first().map(String::as_str),
        Some("Upgrading catalog: 0 / 1 edits")
    );
    assert_eq!(
        said.last().map(String::as_str),
        Some("Upgrading catalog: 1 / 1 edits")
    );
    assert_eq!(ready.opened.session.photos().len(), 2);
    Ok(())
}

/// A catalog the user chose (Open Catalog, New, the one opened last) deletes the
/// backups earlier upgrades left beside it once it has opened again after an
/// upgrade; the catalog read again after a folder change deletes none, as the
/// session that upgraded it may be the one going on.
#[test]
fn opening_a_catalog_again_keeps_only_the_newest_backup() -> anyhow::Result<()> {
    let (f, earlier) = crate::catalog_session::upgrade_tests::with_earlier_backup()?;
    let location = crate::catalog::CatalogLocation::from(f.path.as_path());
    let (tx, _rx) = std::sync::mpsc::channel();
    let wake = crate::app::shell::host::noop_wake();
    let open = |chosen: bool| {
        let event =
            super::folder_locations::reopened(&location, chosen, Default::default(), &tx, &wake);
        let Event::CatalogReady(Ok(_)) = event else {
            panic!("the catalog opens");
        };
    };
    open(true);
    assert!(earlier.exists(), "not in the session that upgraded it");
    open(false);
    assert!(earlier.exists(), "not after a folder change");
    open(true);
    assert!(!earlier.exists());
    assert_eq!(
        std::fs::read_dir(f.dir.path())?
            .filter_map(|e| e.ok())
            .filter(|e| e
                .file_name()
                .to_string_lossy()
                .contains("before-upgrade-backup"))
            .count(),
        1
    );
    Ok(())
}

/// Reopening a catalog after relinking a folder does not block catalog open on
/// a synchronous directory scan; once the asynchronous availability check
/// settles, building the Library from that result reports how many photos are
/// available and starts background reads (capture times and photo info).
#[test]
fn relinked_ready_catalog_starts_background_reads() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let catalog_path = dir.path().join("photos.rawmakase");
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("one.ARW"), b"relinked photo fixture")?;
    {
        let mut catalog = crate::catalog::Catalog::create(&catalog_path)?;
        catalog.add_folder(&photos)?;
    }
    let location = crate::catalog::CatalogLocation::File(catalog_path);
    let (tx, _rx) = std::sync::mpsc::channel();
    let wake = crate::app::shell::host::noop_wake();
    let event = super::folder_locations::reopened(
        &location,
        false,
        super::folder_locations::FolderChange {
            relinked: true,
            ..Default::default()
        },
        &tx,
        &wake,
    );
    let Event::CatalogReady(Ok(ready)) = event else {
        panic!("the relinked catalog opens");
    };
    assert!(
        ready.relinked,
        "relink delegates availability checking to the asynchronous Library scan"
    );
    let ctx = egui::Context::default();
    let wake: crate::app::shell::host::Wake = std::sync::Arc::new(move || ctx.request_repaint());
    let mut library = library::LibraryCore::from_ready(*ready, wake, &Default::default());
    library.wait_for_availability();
    assert!(
        library.session.reading_capture_times(),
        "relinked online photos must start capture-time reads"
    );
    assert!(
        library.session.reading_photo_info(),
        "relinked online photos must start photo-info reads"
    );
    assert!(
        library
            .messages
            .line()
            .contains("1 of 1 photos are available"),
        "the relink summary message is preserved: {:?}",
        library.messages.line()
    );
    Ok(())
}

/// Running Read Metadata from Files while a photo is open in Develop reloads
/// Develop with the sidecar's develop settings, and Undo/Redo restores the
/// previous edit in Develop as one step (#1563).
#[test]
fn read_metadata_from_files_reopens_develop_with_sidecar_edits_and_undoes() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let chart =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
    let dng = photos.join("DSC_0001.dng");
    std::fs::copy(&chart, &dng)?;
    let catalog_path = dir.path().join("Photos.rawmakase");
    let mut c = crate::catalog::Catalog::create(&catalog_path)?;
    c.add_folder(&photos)?;
    c.db_for_tests()
        .execute("UPDATE photos SET orientation='CB'", [])?;
    let photo = c.photos()?.into_iter().next().unwrap();
    drop(c);

    let ctx = egui::Context::default();
    let library = crate::app::library::Library::load(&catalog_path, ctx.clone())?;
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.core.set_raw_defaults(std::sync::Arc::new(
        crate::raw_defaults::DevelopDefaults::with_presets(Default::default(), |_| None),
    ));
    editor.set_library(library);

    let wait_open = |editor: &mut Editor, ctx: &egui::Context| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while editor.core.document.full().is_none()
            || editor.core.document.pending_lightroom.is_some()
        {
            assert!(
                std::time::Instant::now() < deadline,
                "photo did not finish opening"
            );
            editor.events(ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };

    // Open in Develop and verify starting defaults (exposure 0).
    editor.open_raw(photo.path.clone(), Some(photo.id));
    wait_open(&mut editor, &ctx);
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.0);

    // Write an LRTimelapse-style sidecar (no photoshop:SidecarForExtension)
    // and run Read Metadata from Files.
    std::fs::write(
        photos.join("DSC_0001.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description
                    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
                    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                    xmp:Rating="4"
                    crs:WhiteBalance="Custom"
                    crs:Temperature="4034"
                    crs:Tint="+20"
                    crs:Exposure2012="+0.75"
                    crs:HasSettings="True"
                    crs:ChromaticAberrationB="0"
                    crs:ChromaticAberrationR="0"
                    crs:Defringe="0"
                    crs:LensProfileChromaticAberrationScale="0"
                    crs:ToneMapStrength="0"/>
            </rdf:RDF>
        </x:xmpmeta>"#,
    )?;
    editor
        .core
        .library
        .as_mut()
        .unwrap()
        .read_metadata_from_files(&[photo.id], Default::default(), Default::default())?;

    // Drive frames until Read Metadata from Files completes and reopens Develop.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while editor.core.library.as_ref().unwrap().rereading() {
        assert!(
            std::time::Instant::now() < deadline,
            "reread did not finish"
        );
        ctx.run_ui(egui::RawInput::default(), |ui| {
            editor.draw(ui);
        })
        .textures_delta
        .clear();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    wait_open(&mut editor, &ctx);
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.75);
    assert_eq!(editor.core.document.edit.recipe().temperature, 4034.0);
    assert_eq!(editor.core.document.edit.recipe().tint, 20.0);
    let r = editor.core.document.edit.recipe();
    assert_eq!((r.rotation, r.flip_x, r.flip_y), (1, true, false));

    // Undo restores the pre-reread state in Develop; Redo puts the sidecar edit back.
    // Headless `step_undo_core` must defer descriptive commands that also touch
    // develop edits to the frontend (`NeedsFrontend`), leaving the command on the log.
    editor.sync_undo();
    assert_eq!(
        editor.core.step_undo_core(false),
        rawmakase_app::app::shell::undo_core::UndoStepOutcome::NeedsFrontend
    );
    assert!(editor.command_history(false));
    wait_open(&mut editor, &ctx);
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.0);

    assert!(editor.command_history(true));
    wait_open(&mut editor, &ctx);
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.75);

    // An unsaved Develop edit made before Read Metadata from Files starts is
    // saved first, so the read steps over it and Undo restores it.
    let r = editor.core.document.edit.setup_mut();
    r.exposure = -0.5;
    r.rotation = 3;
    r.flip_y = true;
    editor.core.document.edit.save_state_mut().mark_changed();
    std::fs::write(
        photos.join("DSC_0001.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description
                    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                    crs:Exposure2012="+1.25"
                    crs:HasSettings="True"/>
            </rdf:RDF>
        </x:xmpmeta>"#,
    )?;
    editor.read_metadata(&[photo.id]);
    // A modal file dialog (`ChoosingFile`) defers committing the ready reread
    // until the dialog closes so `reopen_synced` -> `load_raw` succeeds.
    assert!(editor.core.activity.begin_dialog());
    let wait_ready = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !editor
        .core
        .library
        .as_ref()
        .unwrap()
        .reread_is_ready_for_tests()
    {
        assert!(
            std::time::Instant::now() < wait_ready,
            "reread worker did not finish"
        );
        ctx.run_ui(egui::RawInput::default(), |ui| {
            editor.draw(ui);
        })
        .textures_delta
        .clear();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // Draw another frame while the ready reread is blocked by `ChoosingFile`.
    ctx.run_ui(egui::RawInput::default(), |ui| {
        editor.draw(ui);
    })
    .textures_delta
    .clear();
    assert!(
        editor.core.library.as_ref().unwrap().rereading(),
        "reread must wait while ChoosingFile dialog is open"
    );
    editor.core.activity.finish_dialog();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while editor.core.library.as_ref().unwrap().rereading() {
        assert!(
            std::time::Instant::now() < deadline,
            "second reread did not finish"
        );
        ctx.run_ui(egui::RawInput::default(), |ui| {
            editor.draw(ui);
        })
        .textures_delta
        .clear();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    wait_open(&mut editor, &ctx);
    let r = editor.core.document.edit.recipe();
    assert_eq!(r.exposure, 1.25);
    assert_eq!((r.rotation, r.flip_x, r.flip_y), (3, true, true));

    editor.sync_undo();
    assert!(editor.command_history(false));
    wait_open(&mut editor, &ctx);
    assert_eq!(editor.core.document.edit.recipe().exposure, -0.5);
    Ok(())
}

/// The list of photos a Read Metadata from Files left, for
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]): a few of each kind, and
/// a long list with long paths.
#[test]
fn shots_of_the_read_metadata_left_out_list() {
    let line = |name: &str, why: &str| format!("/Volumes/Photos/2026/Faire/{name}: {why}");
    let edited = "edited while its file was read; read it again";
    let few = (
        vec![
            line("DSC_0001.NEF", edited),
            line(
                "DSC_0002.NEF",
                "its develop settings can't be used (no camera profile for this camera)",
            ),
        ],
        vec![line(
            "DSC_0003.NEF",
            "DSC_0003.xmp: ToneCurvePV2012 could not be read",
        )],
    );
    let many = (
        (0..300)
            .map(|n| {
                format!(
                    "/Volumes/SanDisk Extreme Pro 55AF Media/Timelapse/2026-12-05 Holiday \
                     Faire, Main Street at dusk/DSC_{n:04}.NEF: {edited}"
                )
            })
            .collect(),
        Vec::new(),
    );
    for (name, (left, partial)) in [
        ("read-metadata-left-out", few),
        ("read-metadata-left-out-many", many),
    ] {
        crate::app::ui::shots::shot(
            name,
            egui::Vec2::new(900., 600.),
            |e, _| {
                e.onboarding.visible = false;
                e.modal = Some(Modal::ReadMetadataLeftOut(left, partial));
            },
            |e, ctx| e.read_metadata_left_out_window(ctx),
        );
    }
}

/// Opening an already-cataloged photo by an unprefixed or `./`-containing
/// spelling (such as Windows without `\\?\`, or macOS `/var` vs `/private/var`)
/// opens straight into Develop without flashing Import Photos, while `.`, `""`,
/// and case-only filename mismatches do not falsely match.
#[test]
fn opening_cataloged_photo_via_uncanonicalized_path_opens_develop_immediately() -> anyhow::Result<()>
{
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos/trip");
    std::fs::create_dir_all(&photos)?;
    let photo = photos.join("a.RAF");
    std::fs::write(&photo, b"fixture")?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;

    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(&ctx, Some(catalog), Default::default(), None);
    settle_catalog(&mut editor, &ctx);

    let stored = editor.core.library.as_ref().unwrap().session.photos()[0]
        .path
        .clone();
    // Strip Windows `\\?\` prefix via `volume::plain` and insert a `.` segment
    // (on macOS, also strip `/private` when present) so the spelling differs
    // from the canonical path stored in the catalog without relying on 8.3 names.
    let plain = crate::platform::volume::plain(&stored);
    #[cfg(target_os = "macos")]
    let plain = plain
        .strip_prefix("/private")
        .map(|rest| PathBuf::from("/").join(rest))
        .unwrap_or(plain);
    let spelled = plain
        .parent()
        .unwrap()
        .join(".")
        .join(plain.file_name().unwrap());

    // Case-only filename difference must not be treated as a lexical match
    // (preserving distinct case-only siblings on case-sensitive directories).
    let other_case = plain.with_file_name("A.RAF");
    assert_eq!(editor.exact_catalog_photo_at(&other_case), None);

    editor.open(spelled);
    assert_eq!(
        editor.core.module,
        Module::Develop,
        "already-cataloged photo must open immediately in Develop"
    );
    assert!(
        !editor.file_ops.import_open(),
        "already-cataloged photo must not open the Import Photos dialog"
    );
    // `.` and empty paths must never match an unlocated catalog photo (`p.path == ""`).
    assert_eq!(
        editor.exact_catalog_photo_at(std::path::Path::new(".")),
        None
    );
    assert_eq!(
        editor.exact_catalog_photo_at(std::path::Path::new("")),
        None
    );
    editor.exit_within(std::time::Duration::from_secs(5));
    Ok(())
}

#[test]
fn exact_catalog_photo_at_resolves_paired_sidecar_while_catalog_photo_at_matches_photos_only()
-> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos/trip");
    std::fs::create_dir_all(&photos)?;
    let raw = photos.join("IMG_0001.CR3");
    let jpg = photos.join("IMG_0001.JPG");
    std::fs::write(&raw, b"fixture raw")?;
    std::fs::write(&jpg, b"fixture jpg")?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;

    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(&ctx, Some(catalog), Default::default(), None);
    settle_catalog(&mut editor, &ctx);

    let master = editor.core.library.as_ref().unwrap().session.photos()[0].id;
    let canon_jpg = jpg.canonicalize()?;
    assert_eq!(
        editor.catalog_photo_at(&canon_jpg),
        None,
        "catalog_photo_at must match photos rows only"
    );
    assert_eq!(
        editor.exact_catalog_photo_at(&canon_jpg),
        Some(master),
        "exact_catalog_photo_at must resolve paired JPEG sidecar to master PhotoId"
    );
    editor.exit_within(std::time::Duration::from_secs(5));
    Ok(())
}
