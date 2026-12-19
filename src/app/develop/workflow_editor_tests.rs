//! Editor tests of `workflow`: the whole editor driven through its frames.
use crate::app::testing::*;
use crate::app::*;
use eframe::egui::{Pos2, Rect};

#[test]
fn catalog_edits_save_to_database_and_library_renders() -> anyhow::Result<()> {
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
    editor.core.document.edit.setup_mut().exposure = 1.2;
    editor.core.document.edit.save_state_mut().mark_changed();
    editor.core.library.as_mut().unwrap().filters.edit =
        crate::collection_rules::EditStatus::Edited;
    assert!(editor.flush());
    // The Library reads that it is edited, for its Edit filter, when next drawn.
    let library = editor.core.library.as_mut().unwrap();
    assert!(library.read_edits());
    assert!(library.photo(id).unwrap().edited);
    assert!(!crate::catalog::legacy_sidecar::sidecar_path(&photo).exists());
    assert_eq!(
        editor
            .core
            .library
            .as_ref()
            .unwrap()
            .session
            .catalog()
            .load_edit(id, &photo)?
            .unwrap()
            .recipe
            .exposure,
        1.2
    );
    editor.core.module = Module::Library;
    for _ in 0..2 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
                ..Default::default()
            },
            |ui| editor.draw(ui),
        );
        output.textures_delta.clear();
    }
    assert!(editor.core.module == Module::Library);
    Ok(())
}

#[test]
fn the_prefetched_neighbour_follows_the_direction_of_travel() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    for name in ["a.ARW", "b.ARW", "c.ARW"] {
        std::fs::write(dir.path().join(name), name)?;
    }
    let path = dir.path().join("photos.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(dir.path())?;
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let library = library::Library::load(&path, ctx)?;
    // The filmstrip order, first to last.
    let mut order = vec![library.session.photos()[0].id];
    while let Some(previous) = library.navigate(order[0], -1).filter(|p| *p != order[0]) {
        order.insert(0, previous);
    }
    while let Some(next) = library
        .navigate(order[order.len() - 1], 1)
        .filter(|n| !order.contains(n))
    {
        order.push(next);
    }
    let paths: Vec<_> = order
        .iter()
        .map(|id| library.photo(*id).unwrap().path.clone())
        .collect();
    let [first, middle, last] = [order[0], order[1], order[2]];
    editor.set_library(library);
    // Opening a photo, or stepping forward: the next one.
    assert_eq!(editor.prefetch_neighbour(middle), Some(paths[2].clone()));
    editor.core.document.catalog_photo = Some(first);
    assert_eq!(editor.prefetch_neighbour(middle), Some(paths[2].clone()));
    // Stepping back: the previous one.
    editor.core.document.catalog_photo = Some(last);
    assert_eq!(editor.prefetch_neighbour(middle), Some(paths[0].clone()));
    // Nothing past the end of the filmstrip.
    editor.core.document.catalog_photo = Some(middle);
    assert_eq!(editor.prefetch_neighbour(last), None);
    Ok(())
}

#[test]
fn a_rendered_neighbour_is_prefetched_too() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::new(4, 4).save(dir.path().join(name))?;
    }
    let path = dir.path().join("photos.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(dir.path())?;
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let library = library::Library::load(&path, ctx)?;
    let photos: Vec<_> = library.session.photos().iter().map(|p| p.id).collect();
    let first = *photos
        .iter()
        .find(|p| library.navigate(**p, -1).is_none_or(|q| q == **p))
        .unwrap();
    let second = library.navigate(first, 1).unwrap();
    let expected = library.photo(second).unwrap().path.clone();
    editor.set_library(library);
    assert_eq!(editor.prefetch_neighbour(first), Some(expected));
    Ok(())
}

#[test]
fn opening_a_jpeg_says_it_is_reading_the_photo() -> anyhow::Result<()> {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("photo.jpg");
    image::RgbImage::new(8, 8).save(&file)?;
    assert!(editor.load_raw(file, None));
    assert_eq!(editor.core.messages.line(), "Reading photo…");
    Ok(())
}

/// Closing with an edit that can't be checked against its file, as its identity
/// could not be read when it opened, is a failed save, not a saved one.
#[test]
fn closing_with_an_unidentified_file_is_a_failed_save() -> anyhow::Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    e.core.module = Module::Develop;
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.document.path = Some(d.path().join("photos/a.RAF"));
    assert!(e.core.document.file.is_none());
    let original = e.core.document.edit.recipe().clone();
    e.core.document.edit.setup_mut().exposure = 1.;
    e.commit_edit(original, None);
    assert_eq!(
        e.flush_by(std::time::Instant::now() + std::time::Duration::from_secs(1)),
        crate::app::develop::workflow::Flushed::Failed
    );
    assert!(e.core.document.edit.save_state().needs_save());
    assert!(!e.flush());
    let library = e.core.library.as_ref().unwrap();
    assert!(
        library
            .session
            .catalog()
            .edit_record(ids[0])?
            .saved(&d.path().join("photos/a.RAF"))?
            .is_none()
    );
    Ok(())
}

/// The catalog photo `id`'s file, as the editor's catalog lists it.
fn photo_path(e: &Editor, id: crate::catalog::PhotoId) -> std::path::PathBuf {
    e.core
        .library
        .as_ref()
        .unwrap()
        .photo(id)
        .unwrap()
        .path
        .clone()
}

/// Opening a photo starts its load; opening another moves the load on once, so the first
/// one's results no longer count, and the document is the new photo's.
#[test]
fn opening_another_photo_moves_the_load_on_once() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF"])?;
    assert!(e.load_raw(photo_path(&e, ids[0]), Some(ids[0])));
    let first = e.core.document.load_id();
    assert!(e.core.document.loading());
    assert_eq!(e.core.document.catalog_photo, Some(ids[0]));
    assert!(e.load_raw(photo_path(&e, ids[1]), Some(ids[1])));
    assert_eq!(e.core.document.load_id(), first + 1);
    assert!(!e.core.document.load_counts(first));
    assert!(e.core.document.loading());
    assert_eq!(e.core.document.catalog_photo, Some(ids[1]));
    Ok(())
}

/// Closing the photo leaves no document and no load: the one under way no longer counts
/// and nothing starts.
#[test]
fn closing_the_photo_ends_its_load_and_starts_none() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    assert!(e.load_raw(photo_path(&e, ids[0]), Some(ids[0])));
    let loading = e.core.document.load_id();
    e.close_document();
    assert_eq!(e.core.document.catalog_photo, None);
    assert!(!e.core.document.loading());
    assert!(!e.core.document.load_counts(loading));
    assert_eq!(e.core.document.load_id(), loading + 1);
    Ok(())
}

/// A load finishing that is not the latest leaves the latest running; the latest
/// finishing keeps its id, so its full-size result still counts after the half-size one.
#[test]
fn only_the_latest_load_finishing_ends_it_and_its_results_still_count() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF"])?;
    assert!(e.load_raw(photo_path(&e, ids[0]), Some(ids[0])));
    let stale = e.core.document.load_id();
    assert!(e.load_raw(photo_path(&e, ids[1]), Some(ids[1])));
    let latest = e.core.document.load_id();
    e.core.document.finish_load(stale);
    assert!(e.core.document.loading());
    e.core.document.finish_load(latest);
    assert!(!e.core.document.loading());
    assert_eq!(e.core.document.load_id(), latest);
    assert!(e.core.document.load_counts(latest));
    Ok(())
}

/// An open refused (work in progress) leaves the photo open and its load as they were.
#[test]
fn a_refused_open_leaves_the_photo_and_its_load_as_they_were() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF"])?;
    assert!(e.load_raw(photo_path(&e, ids[0]), Some(ids[0])));
    let loading = e.core.document.load_id();
    assert!(e.core.activity.begin_dialog());
    assert!(!e.load_raw(photo_path(&e, ids[1]), Some(ids[1])));
    assert_eq!(e.core.document.catalog_photo, Some(ids[0]));
    assert_eq!(e.core.document.load_id(), loading);
    assert!(e.core.document.loading());
    Ok(())
}

/// `prefetch_neighbour` must rely on cached availability instead of calling
/// `stat` (`path.is_file()`) synchronously on the UI thread.
#[test]
fn prefetch_neighbour_uses_availability_without_stat_on_ui_thread() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let next_path = photo_path(&e, ids[1]);
    // Wait for initial availability so both files are cached as online.
    e.core.library.as_mut().unwrap().wait_for_availability();
    // Remove the neighbour on disk without re-running availability: a UI-thread
    // `is_file()` would notice immediately, whereas using cached availability
    // performs zero filesystem syscalls on the UI thread.
    std::fs::remove_file(&next_path)?;
    assert_eq!(
        e.prefetch_neighbour(ids[0]),
        Some(next_path),
        "prefetch_neighbour must not call synchronous path.is_file() on the UI thread"
    );
    // Once background availability notices it is offline, prefetch skips it.
    let library = e.core.library.as_mut().unwrap();
    library.check_files();
    library.wait_for_availability();
    assert_eq!(e.prefetch_neighbour(ids[0]), None);
    Ok(())
}

/// `header_ready` reuses the `Identity` already read on the loader thread via
/// `Start::capture_for` instead of re-reading 64 KB from the photo on the UI thread.
#[test]
fn header_ready_reuses_loaded_identity_without_reading_file_on_ui_thread() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    let path = photo_path(&e, ids[0]);
    let identity = crate::storage::Identity::read(&path)?;
    let recipe = crate::model::recipe::Recipe {
        exposure: 1.5,
        ..Default::default()
    };
    e.core.library.as_mut().unwrap().session.save_edit(
        ids[0],
        &path,
        &identity,
        &recipe,
        &Default::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    // Remove the file on disk before delivering `Event::Header`: if
    // `header_ready` tried to call `Identity::read(&path)` on the UI thread,
    // loading the saved edit would fail and mark it protected/unreadable.
    std::fs::remove_file(&path)?;
    let (load_id, _cancel) = e.core.document.open(Some(ids[0]));
    let ctx = e.context.clone();
    e.core
        .tx
        .send(crate::app::worker::Event::Header(Box::new(
            crate::app::worker::LoadedHeader {
                id: load_id,
                path,
                from: crate::app::worker::OpenedFrom::Original,
                file: Some(identity),
                metadata: Default::default(),
                recipe: Default::default(),
                export: Default::default(),
                status: "Original".into(),
            },
        )))
        .unwrap();
    e.events(&ctx);
    assert_eq!(e.core.document.edit.recipe().exposure, 1.5);
    assert!(!e.core.document.edit.save_state().is_protected());
    Ok(())
}

/// A stale `Event::LoadRefused` from an earlier superseded load must not
/// bounce Develop back to the Library or clobber the active photo.
#[test]
fn stale_load_refused_event_is_ignored() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF"])?;
    e.core.module = Module::Library;
    e.develop_catalog_photo(ids[0]);
    let stale_id = e.core.document.load_id();
    e.develop_catalog_photo(ids[1]);
    assert_eq!(e.core.module, Module::Develop);
    assert_eq!(e.core.document.catalog_photo, Some(ids[1]));

    let ctx = e.context.clone();
    e.core
        .tx
        .send(crate::app::worker::Event::LoadRefused {
            id: stale_id,
            refusal: crate::app::library::Refusal::Offline,
        })
        .unwrap();
    e.events(&ctx);
    assert_eq!(e.core.module, Module::Develop);
    assert_eq!(e.core.document.catalog_photo, Some(ids[1]));
    Ok(())
}

/// An offline photo restored in place on disk can still be opened via
/// `develop_catalog_photo` (the loader checks the original off-thread and
/// `header_ready` triggers `LibraryCore::found`).
#[test]
fn restored_offline_photo_reopens_and_triggers_availability_found() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let file = photos.join("a.jpg");
    image::RgbImage::new(8, 8).save(&file)?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let mut library = crate::app::library::Library::load(&catalog, ctx.clone())?;
    let id = library.session.photos()[0].id;
    let stored = library.session.photos()[0].path.clone();

    // Hide the file and complete an availability scan so the photo is marked offline.
    let away = photos.join("away.tmp");
    std::fs::rename(&file, &away)?;
    library.check_files();
    library.wait_for_availability();
    assert!(!library.is_available(&stored));

    // Restore the file in place (no volume detach/reattach).
    std::fs::rename(&away, &file)?;
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.set_library(library);
    e.core.module = Module::Library;
    e.develop_catalog_photo(id);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while e.core.document.loading() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.events(&ctx);
    }
    assert_eq!(e.core.module, Module::Develop);
    assert_eq!(e.core.document.catalog_photo, Some(id));
    assert!(e.core.document.full().is_some());
    let lib = e.core.library.as_mut().unwrap();
    lib.wait_for_availability();
    assert!(lib.is_available(&stored));
    Ok(())
}

/// Switching to the Library while a Develop arrow-key `pending_step` is still
/// loading must not yank the user back into Develop when `LoadRefused` arrives.
#[test]
fn switching_to_library_during_pending_step_does_not_yank_back_on_refusal() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    image::RgbImage::new(8, 8).save(photos.join("a.jpg"))?;
    image::RgbImage::new(8, 8).save(photos.join("b.jpg"))?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let library = crate::app::library::Library::load(&catalog, ctx.clone())?;
    let a = library
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "a.jpg")
        .unwrap()
        .id;
    let b = library.navigate(a, 1).unwrap();
    assert_ne!(a, b);
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.set_library(library);
    e.develop_catalog_photo(a);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while e.core.document.loading() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.events(&ctx);
    }
    // Remove `b.jpg` before stepping so the loader refuses it with `Offline`.
    std::fs::remove_file(photos.join("b.jpg"))?;
    e.navigate(1);
    assert_eq!(e.core.document.catalog_photo, Some(b));

    // User presses G to return to Library while `b` is still loading.
    e.core.module = Module::Library;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while e.core.document.loading() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.events(&ctx);
    }
    assert_eq!(e.core.module, Module::Library);
    assert_eq!(e.core.document.catalog_photo, None);
    Ok(())
}

/// Pressing Right Arrow twice while an intermediate uneditable photo is still
/// loading preserves the original photo as `origin` if nothing editable follows.
#[test]
fn rapid_double_navigate_preserves_original_photo_on_refusal() -> anyhow::Result<()> {
    use image::ImageEncoder;
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    image::RgbImage::new(8, 8).save(photos.join("a.jpg"))?;
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(photos.join("b.jpg"))?);
    encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
    encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
    image::RgbImage::new(8, 8).save(photos.join("c.jpg"))?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let library = crate::app::library::Library::load(&catalog, ctx.clone())?;
    let id = |name: &str| {
        library
            .session
            .photos()
            .iter()
            .find(|p| p.filename == name)
            .unwrap()
            .id
    };
    let (a, b, c) = (id("a.jpg"), id("b.jpg"), id("c.jpg"));
    assert_eq!(library.navigate(a, 1), Some(b));
    assert_eq!(library.navigate(b, 1), Some(c));
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.set_library(library);
    e.develop_catalog_photo(a);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while e.core.document.loading() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.events(&ctx);
    }
    // Remove `c.jpg` so both `b.jpg` (CMYK) and `c.jpg` (offline) are refused.
    std::fs::remove_file(photos.join("c.jpg"))?;

    // Press Right Arrow twice before `b.jpg` settles.
    e.navigate(1);
    assert_eq!(e.core.document.catalog_photo, Some(b));
    e.navigate(1);
    assert_eq!(e.core.document.catalog_photo, Some(c));

    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while e.core.document.loading() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.events(&ctx);
    }
    assert_eq!(e.core.module, Module::Develop);
    assert_eq!(
        e.core.document.catalog_photo,
        Some(a),
        "rapid double-step must restore the original loaded photo, not the intermediate candidate"
    );
    assert!(e.core.document.full().is_some());
    Ok(())
}

/// If reopening `step.origin` after a `pending_step` refusal cannot start a new
/// load (for example because a modal dialog became active meanwhile),
/// `load_refused` must still settle `document.loading()` so Develop and the
/// remote availability scan do not stay stuck.
#[test]
fn pending_step_refusal_clears_loading_when_origin_cannot_reopen() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    image::RgbImage::new(8, 8).save(photos.join("a.jpg"))?;
    image::RgbImage::new(8, 8).save(photos.join("b.jpg"))?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let library = crate::app::library::Library::load(&catalog, ctx.clone())?;
    let a = library
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "a.jpg")
        .unwrap()
        .id;
    let b = library.navigate(a, 1).unwrap();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.set_library(library);
    e.develop_catalog_photo(a);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while e.core.document.loading() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.events(&ctx);
    }
    std::fs::remove_file(photos.join("b.jpg"))?;
    e.navigate(1);
    assert_eq!(e.core.document.catalog_photo, Some(b));
    assert!(e.core.document.loading());

    // Block `ready_for_catalog()` before the refusal event is drained.
    assert!(e.core.activity.begin_dialog());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while e.core.document.loading() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.events(&ctx);
    }
    e.core.activity.finish_dialog();
    assert!(
        !e.core.document.loading(),
        "document.loading() must clear when reopening step.origin is blocked"
    );
    assert!(e.core.document.failed.is_some());
    assert!(
        e.core.messages.line().contains("b.jpg"),
        "expected refusal warning naming b.jpg, got: {}",
        e.core.messages.line()
    );
    Ok(())
}

/// Clicking an unsupported or offline photo in Develop's filmstrip keeps the
/// previously open photo in Develop and reports the refusal warning instead of
/// replacing the viewport with a blank failure screen.
#[test]
fn filmstrip_click_on_refused_photo_in_develop_restores_open_photo() -> anyhow::Result<()> {
    use image::ImageEncoder;
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    image::RgbImage::new(8, 8).save(photos.join("a.jpg"))?;
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(photos.join("b.jpg"))?);
    encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
    encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
    image::RgbImage::new(8, 8).save(photos.join("c.jpg"))?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let library = crate::app::library::Library::load(&catalog, ctx.clone())?;
    let id = |name: &str| {
        library
            .session
            .photos()
            .iter()
            .find(|p| p.filename == name)
            .unwrap()
            .id
    };
    let (a, b, c) = (id("a.jpg"), id("b.jpg"), id("c.jpg"));
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.set_library(library);
    e.develop_catalog_photo(a);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while e.core.document.loading() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.events(&ctx);
    }
    assert_eq!(e.core.document.catalog_photo, Some(a));
    assert!(e.core.document.full().is_some());

    // Filmstrip click on unsupported CMYK JPEG restores `a`.
    e.develop_catalog_photo(b);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while (e.core.document.loading() || e.core.document.catalog_photo != Some(a))
        && std::time::Instant::now() < until
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.events(&ctx);
    }
    assert_eq!(e.core.module, Module::Develop);
    assert_eq!(e.core.document.catalog_photo, Some(a));
    assert!(e.core.document.full().is_some());
    assert!(e.core.document.failed.is_none());
    assert!(e.core.messages.has_entry_with("b.jpg"));

    // Filmstrip click on offline photo also restores `a`.
    std::fs::remove_file(photos.join("c.jpg"))?;
    e.develop_catalog_photo(c);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while (e.core.document.loading() || e.core.document.catalog_photo != Some(a))
        && std::time::Instant::now() < until
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.events(&ctx);
    }
    assert_eq!(e.core.module, Module::Develop);
    assert_eq!(e.core.document.catalog_photo, Some(a));
    assert!(e.core.document.full().is_some());
    assert!(e.core.document.failed.is_none());
    assert!(e.core.messages.has_entry_with("c.jpg"));
    Ok(())
}

/// Switching from Library Loupe into Develop while the Loupe load is still in
/// flight must arm the Library rollback so an async refusal returns to Library.
#[test]
fn switching_loupe_to_develop_mid_load_returns_to_library_on_refusal() -> anyhow::Result<()> {
    use image::ImageEncoder;
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let path = photos.join("cmyk.jpg");
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(&path)?);
    encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
    encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let library = crate::app::library::Library::load(&catalog, ctx.clone())?;
    let photo = library.session.photos()[0].clone();
    let id = photo.id;
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.set_library(library);
    e.core.module = Module::Library;

    // Loupe starts loading the photo while still in Library.
    assert!(e.load_raw(photo.path, Some(id)));
    assert_eq!(e.core.module, Module::Library);
    assert!(e.core.document.loading());
    assert!(e.core.document.full().is_none());

    // User presses D to open Develop before the Loupe load finishes.
    e.develop_catalog_photo(id);
    assert_eq!(e.core.module, Module::Develop);

    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while e.core.document.loading() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.events(&ctx);
    }
    assert_eq!(e.core.module, Module::Library);
    assert_eq!(e.core.document.catalog_photo, None);
    assert!(
        e.core.messages.line().contains("cmyk.jpg"),
        "expected refusal warning naming cmyk.jpg, got: {}",
        e.core.messages.line()
    );
    Ok(())
}

/// Pressing Right Arrow while an uneditable photo opened from the Library is
/// still loading must preserve `RollbackTarget::Library` so that if no
/// editable photos follow, Develop closes the refused document and returns to
/// the Library instead of stranding a failed viewport in Develop.
#[test]
fn arrow_step_mid_load_from_library_preserves_library_rollback() -> anyhow::Result<()> {
    use image::ImageEncoder;
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(photos.join("a.jpg"))?);
    encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
    encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
    image::RgbImage::new(8, 8).save(photos.join("b.jpg"))?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let library = crate::app::library::Library::load(&catalog, ctx.clone())?;
    let a = library
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "a.jpg")
        .unwrap()
        .id;
    let b = library.navigate(a, 1).unwrap();
    std::fs::remove_file(photos.join("b.jpg"))?;

    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.set_library(library);
    e.core.module = Module::Library;

    // Open `a.jpg` from Library (arms Library rollback), then press Right Arrow
    // before `a.jpg`'s loader event drains.
    e.develop_catalog_photo(a);
    assert_eq!(e.core.module, Module::Develop);
    e.navigate(1);
    assert_eq!(e.core.document.catalog_photo, Some(b));

    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while e.core.document.loading() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.events(&ctx);
    }
    assert_eq!(e.core.module, Module::Library);
    assert_eq!(e.core.document.catalog_photo, None);
    assert!(e.core.messages.has_entry_with("b.jpg"));
    Ok(())
}

/// Rewriting a photo on disk (for example replacing a CMYK file with RGB)
/// clears its cached Develop refusal so stepping and menus do not stay stuck
/// on the stale negative result.
#[test]
fn file_rewritten_invalidates_cached_refusal() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let path = photos.join("a.jpg");
    image::RgbImage::new(8, 8).save(&path)?;
    let catalog = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let mut library = crate::app::library::Library::load(&catalog, ctx)?;
    let photo = library.session.photos()[0].clone();
    library.record_refusal(
        &photo,
        true,
        Some(crate::app::library::Refusal::Unsupported {
            format: "JPG".into(),
            reason: "CMYK".into(),
        }),
    );
    assert!(library.cached_develop_refusal(&photo).is_some());

    library.file_rewritten(&photo.path);
    assert_eq!(library.cached_develop_refusal(&photo), None);
    Ok(())
}

/// Photos `names` in a new catalog, `cmyk` saved as a CMYK JPEG Develop refuses
/// once it reads it; the editor has the first open and settled.
fn develop_on_first(
    dir: &std::path::Path,
    names: &[&str],
    cmyk: &str,
) -> anyhow::Result<(egui::Context, Editor, Vec<crate::catalog::PhotoId>)> {
    let (ctx, mut e, ids) = editor_on(dir, names, cmyk)?;
    e.develop_catalog_photo(ids[0]);
    settle(&ctx, &mut e);
    Ok((ctx, e, ids))
}

/// As [`develop_on_first`], with nothing open yet.
fn editor_on(
    dir: &std::path::Path,
    names: &[&str],
    cmyk: &str,
) -> anyhow::Result<(egui::Context, Editor, Vec<crate::catalog::PhotoId>)> {
    use image::ImageEncoder;
    let photos = dir.join("photos");
    std::fs::create_dir(&photos)?;
    for name in names {
        if *name == cmyk {
            let mut encoder =
                image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(photos.join(name))?);
            encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
            encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
        } else {
            image::RgbImage::new(8, 8).save(photos.join(name))?;
        }
    }
    let catalog = dir.join("test.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let library = crate::app::library::Library::load(&catalog, ctx.clone())?;
    let ids = names
        .iter()
        .map(|name| {
            library
                .session
                .photos()
                .iter()
                .find(|p| p.filename == *name)
                .unwrap()
                .id
        })
        .collect::<Vec<_>>();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.set_library(library);
    Ok((ctx, e, ids))
}

fn settle(ctx: &egui::Context, e: &mut Editor) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while e.core.document.loading() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        e.events(ctx);
    }
}

fn selected(e: &Editor) -> Vec<crate::catalog::PhotoId> {
    e.core.library.as_ref().unwrap().selected_ids()
}

/// Shift+Right onto a photo Develop refuses goes on to the next one, and the
/// range runs from the anchor to it, as when the refusal was known before.
#[test]
fn a_shift_step_past_a_refused_photo_selects_up_to_the_one_opened() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (ctx, mut e, ids) = develop_on_first(dir.path(), &["a.jpg", "b.jpg", "c.jpg"], "b.jpg")?;
    e.navigate_selecting(1, true);
    settle(&ctx, &mut e);
    assert_eq!(e.core.document.catalog_photo, Some(ids[2]));
    assert_eq!(selected(&e), ids);
    Ok(())
}

/// Shift+Right onto a refused last photo goes back, and the refused photo
/// leaves the selection.
#[test]
fn a_shift_step_back_from_a_refused_last_photo_leaves_it_unselected() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (ctx, mut e, ids) = develop_on_first(dir.path(), &["a.jpg", "b.jpg"], "b.jpg")?;
    e.navigate_selecting(1, true);
    settle(&ctx, &mut e);
    assert_eq!(e.core.document.catalog_photo, Some(ids[0]));
    assert_eq!(selected(&e), [ids[0]]);
    Ok(())
}

/// Shift+Right on the last photo opens nothing and keeps the selection Sync
/// reaches.
#[test]
fn a_shift_step_that_opens_nothing_keeps_the_selection() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (ctx, mut e, ids) = develop_on_first(dir.path(), &["a.jpg", "b.jpg"], "")?;
    e.navigate_selecting(1, false);
    settle(&ctx, &mut e);
    e.core.library.as_mut().unwrap().select_all();
    e.navigate_selecting(1, true);
    assert_eq!(e.core.document.catalog_photo, Some(ids[1]));
    assert_eq!(selected(&e), ids);
    Ok(())
}

/// Shift+Right on the last photo keeps the range's anchor: Shift+Left then
/// shrinks the range rather than starting a new one at the last photo.
#[test]
fn a_shift_step_past_the_end_keeps_the_anchor() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (ctx, mut e, ids) = develop_on_first(dir.path(), &["a.jpg", "b.jpg"], "")?;
    e.navigate_selecting(1, true);
    settle(&ctx, &mut e);
    e.navigate_selecting(1, true);
    e.navigate_selecting(-1, true);
    settle(&ctx, &mut e);
    assert_eq!(e.core.document.catalog_photo, Some(ids[0]));
    assert_eq!(selected(&e), [ids[0]]);
    Ok(())
}

/// A selection made while a Shift step's photo loads stays when that photo is
/// refused and the step goes on.
#[test]
fn a_selection_made_while_a_shift_step_loads_stays() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let names = ["a.jpg", "b.jpg", "c.jpg", "d.jpg"];
    let (ctx, mut e, ids) = develop_on_first(dir.path(), &names, "b.jpg")?;
    e.navigate_selecting(1, true);
    e.core.library.as_mut().unwrap().select_all();
    settle(&ctx, &mut e);
    assert_eq!(e.core.document.catalog_photo, Some(ids[2]));
    assert_eq!(selected(&e), ids);
    Ok(())
}

/// A Shift step onto a refused last photo goes back to the photo it came from
/// with the selection it had, as when the refusal was known before.
#[test]
fn a_shift_step_back_from_a_refused_photo_keeps_the_selection() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (ctx, mut e, ids) = develop_on_first(dir.path(), &["a.jpg", "b.jpg", "c.jpg"], "c.jpg")?;
    e.navigate_selecting(1, false);
    settle(&ctx, &mut e);
    e.core.library.as_mut().unwrap().select_all();
    e.navigate_selecting(1, true);
    settle(&ctx, &mut e);
    assert_eq!(e.core.document.catalog_photo, Some(ids[1]));
    assert_eq!(selected(&e), ids);
    Ok(())
}

/// A Shift step pressed while the photo opened from the Library loads, onto a
/// refused last photo, goes back to the Library with the selection it had.
#[test]
fn a_shift_step_back_to_the_library_keeps_the_selection() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (ctx, mut e, ids) = editor_on(dir.path(), &["a.jpg", "b.jpg"], "b.jpg")?;
    e.core.module = Module::Library;
    e.develop_catalog_photo(ids[0]);
    e.navigate_selecting(1, true);
    settle(&ctx, &mut e);
    assert_eq!(e.core.module, Module::Library);
    assert_eq!(selected(&e), [ids[0]]);
    Ok(())
}

/// A Shift step pressed after a Select All made while the last step's photo
/// loaded goes back, when refused, to that Select All, not to the selection
/// from before the first step.
#[test]
fn a_shift_step_after_a_new_selection_goes_back_to_it() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (ctx, mut e, ids) = develop_on_first(dir.path(), &["a.jpg", "b.jpg", "c.jpg"], "c.jpg")?;
    e.navigate_selecting(1, true);
    e.core.library.as_mut().unwrap().select_all();
    e.navigate_selecting(1, true);
    settle(&ctx, &mut e);
    assert_eq!(e.core.document.catalog_photo, Some(ids[0]));
    assert_eq!(selected(&e), ids);
    Ok(())
}

/// G pressed while a Shift step's photo loads: when that photo is refused in
/// the Library, the selection from before the step comes back.
#[test]
fn a_shift_step_refused_after_going_to_the_library_leaves_no_range() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (ctx, mut e, ids) = develop_on_first(dir.path(), &["a.jpg", "b.jpg"], "b.jpg")?;
    e.navigate_selecting(1, true);
    e.core.module = Module::Library;
    settle(&ctx, &mut e);
    assert_eq!(selected(&e), [ids[0]]);
    Ok(())
}

/// G pressed while a Shift step's photo loads, then Shift+End in the grid,
/// which keeps the anchor: when the photo is refused, the grid's selection
/// stays.
#[test]
fn a_grid_selection_with_the_same_anchor_stays_after_a_refused_shift_step() -> anyhow::Result<()> {
    use rawmakase_app::app::library::selection_state::Step;
    let dir = tempfile::tempdir()?;
    let (ctx, mut e, ids) = develop_on_first(dir.path(), &["a.jpg", "b.jpg", "c.jpg"], "b.jpg")?;
    e.navigate_selecting(1, true);
    e.core.module = Module::Library;
    e.core.library.as_mut().unwrap().step(Step::End, true);
    settle(&ctx, &mut e);
    assert_eq!(selected(&e), ids);
    Ok(())
}

/// A second Shift step after a selection made with the same anchor while the
/// first one's photo loads goes back, when refused, to that selection.
#[test]
fn a_chained_shift_step_goes_back_to_a_selection_with_the_same_anchor() -> anyhow::Result<()> {
    use rawmakase_app::app::library::selection_state::Step;
    let dir = tempfile::tempdir()?;
    let (ctx, mut e, ids) = develop_on_first(dir.path(), &["a.jpg", "b.jpg", "c.jpg"], "c.jpg")?;
    e.navigate_selecting(1, true);
    e.core.library.as_mut().unwrap().step(Step::End, true);
    e.navigate_selecting(1, true);
    settle(&ctx, &mut e);
    assert_eq!(e.core.document.catalog_photo, Some(ids[0]));
    assert_eq!(selected(&e), ids);
    Ok(())
}
