use super::cell::photo_cell;
use super::filter::{Kind, Label, RatingOp};
use super::stacks::StackAction;
use super::tree::{FolderNode, TreeAction, folder_tree_row};
use super::*;
use crate::catalog::{Folder, PhotoId};
use eframe::egui::{Color32, Vec2};
use rawmakase_cancel::Cancel;
use std::{collections::HashMap, path::PathBuf};
#[test]
fn develop_workspace_drains_library_preview_results() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("previews.rawmakase");
    drop(Catalog::create(&path)?);
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    let (tx, rx) = std::sync::mpsc::sync_channel(24);
    library.cache.thumb_rx = rx;
    for index in 0..24 {
        let path = directory.path().join(format!("{index}.ARW"));
        library.cache.pending.insert(path.clone());
        library.cache.progress.queued();
        tx.try_send(previews::PreviewResult::new(
            path,
            Some(image::RgbImage::new(16, 16)),
        ))?;
    }
    let mut editor = crate::app::Editor::with_context(&ctx, None, Default::default(), None);
    editor.set_library(library);
    editor.core.module = Module::Develop;
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| editor.draw(ui));
    output.textures_delta.clear();
    let library = editor.core.library.as_ref().unwrap();
    assert!(library.cache.pending.is_empty());
    assert_eq!(library.cache.thumbs().len(), 24);
    assert!(editor.core.module == Module::Develop);
    Ok(())
}

/// Where profiles were imported from while a photo is open in Develop.
#[derive(Clone, Copy, PartialEq)]
enum ProfileImport {
    /// The file chooser or Preferences, applied when the import finishes.
    Manual,
    /// The Inspector's Adobe shortcuts, applied after the frame.
    Shortcut,
    /// A shortcut whose listing arrives after another photo began loading.
    StaleShortcut,
    /// A preset import that took its pack's look profiles too (#790).
    PresetPack,
}

#[test]
fn manual_profile_import_keeps_only_the_unchanged_current_thumbnail() -> Result<()> {
    profile_import_keeps_only_the_unchanged_current_thumbnail(ProfileImport::Manual)
}

#[test]
fn a_preset_pack_with_looks_refreshes_profiles_as_a_profile_import_does() -> Result<()> {
    profile_import_keeps_only_the_unchanged_current_thumbnail(ProfileImport::PresetPack)
}

#[test]
fn adobe_profile_shortcut_keeps_only_the_unchanged_current_thumbnail() -> Result<()> {
    profile_import_keeps_only_the_unchanged_current_thumbnail(ProfileImport::Shortcut)
}

#[test]
fn a_stale_adobe_profile_shortcut_keeps_no_thumbnail() -> Result<()> {
    profile_import_keeps_only_the_unchanged_current_thumbnail(ProfileImport::StaleShortcut)
}

fn profile_import_keeps_only_the_unchanged_current_thumbnail(import: ProfileImport) -> Result<()> {
    use crate::import::{ImportKind, Summary};
    for (new_defaults, missing_metadata, wrong_path, dirty) in [
        (false, false, false, false),
        (true, false, false, false),
        (false, true, false, false),
        (false, false, true, false),
        (false, false, false, true),
        (true, false, false, true),
    ] {
        let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "saved.RAF"])?;
        let ctx = egui::Context::default();
        let photos = library.session.photos().to_vec();
        let mut editor = crate::app::Editor::with_context(&ctx, None, Default::default(), None);
        editor.core.presets.next_scan();
        editor.core.document.start_load();
        let metadata = crate::camera_data::Metadata {
            make: "Test".into(),
            model: "Import refresh".into(),
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        };
        editor.core.document.profiles = crate::camera_profiles::ProfileLibrary::none()
            .listed(&metadata)
            .profiles;
        editor.core.document.metadata = Some(metadata.clone());
        editor.refresh_photo_defaults();
        if dirty {
            editor.core.document.edit.setup_mut().exposure = 1.25;
            editor.core.document.edit.save_state_mut().mark_changed();
        }
        let recipe = editor.core.document.edit.recipe().clone();
        library.session.save_edit(
            photos[2].id,
            &photos[2].path,
            &crate::storage::Identity::read(&photos[2].path)?,
            &recipe,
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )?;
        for photo in &photos {
            library.update_edited(
                photo.id,
                crate::storage::Identity::read(&photo.path)
                    .ok()
                    .as_ref()
                    .map(super::RenderedFrom::Original),
                super::PreviewAi::Off,
                image::RgbImage::from_pixel(4, 4, image::Rgb([30, 140, 250])),
                &recipe,
            );
        }
        library.sync_textures(&ctx);
        let current = photos[0].id;
        let original = library.thumbnail(current).unwrap().id();
        let saved = library.thumbnail(photos[2].id).unwrap().id();
        assert!(!library.cache.thumbs().contains_key(&photos[0].path));
        editor.core.document.catalog_photo = Some(current);
        editor.core.document.opened_at(if wrong_path {
            PathBuf::from("a-replaced-photo.RAF")
        } else {
            photos[0].path.clone()
        });
        editor.set_library(library);
        if matches!(
            import,
            ProfileImport::Shortcut | ProfileImport::StaleShortcut
        ) {
            // The shortcut lists the profiles in its frame; they apply later.
            editor.list_imported_profiles(&metadata);
            let library = editor.library_host_ref().unwrap();
            assert_eq!(
                library.thumbnail(current).map(egui::TextureHandle::id),
                Some(original),
                "nothing is discarded before the listing applies"
            );
        }
        if new_defaults {
            editor
                .core
                .set_raw_defaults(std::sync::Arc::new(crate::raw_defaults::brighter_defaults()));
        }
        if missing_metadata {
            editor.core.document.metadata = None;
            editor.core.document.defaults = None;
        }
        match import {
            ProfileImport::Manual => editor.imported(
                Summary {
                    kind: ImportKind::CameraProfiles,
                    imported: 1,
                    profiles: 0,
                    already: 0,
                    without_base: 0,
                    failed: Vec::new(),
                    cubes: Vec::new(),
                },
                &ctx,
            ),
            ProfileImport::PresetPack => editor.imported(
                Summary {
                    profiles: 1,
                    ..Summary::new(ImportKind::Presets)
                },
                &ctx,
            ),
            ProfileImport::Shortcut => editor.events(&ctx),
            ProfileImport::StaleShortcut => {
                editor.core.document.start_load();
                editor.events(&ctx);
            }
        }
        let stale = import == ProfileImport::StaleShortcut;
        let library = editor.library_host_ref().unwrap();
        assert_eq!(
            library.thumbnail(current).map(egui::TextureHandle::id),
            ((!new_defaults || dirty) && !missing_metadata && !wrong_path && !stale)
                .then_some(original),
            "only the unchanged, identified open photo keeps its render"
        );
        assert!(library.thumbnail(photos[1].id).is_none());
        assert_eq!(
            library.thumbnail(photos[2].id).map(egui::TextureHandle::id),
            Some(saved)
        );
        assert_eq!(
            editor.core.document.edit.recipe().exposure,
            if new_defaults && !dirty && !stale {
                0.7
            } else {
                recipe.exposure
            }
        );
        assert!(editor.core.document.edit.history().steps().0.is_empty());
        assert_eq!(editor.core.document.edit.save_state().needs_save(), dirty);
    }
    Ok(())
}

#[test]
fn find_on_disk_is_offered_for_one_offline_photo() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("a.dng"), b"synthetic a")?;
    std::fs::write(folder.join("b.dng"), b"synthetic b")?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    let (a, b) = (
        library.session.photos()[0].id,
        library.session.photos()[1].id,
    );
    // Offline and alone: offered; online: not.
    assert!(library.menu_target(a, true).single());
    assert!(cell::find_on_disk_enabled(
        false,
        library.menu_target(a, true).single()
    ));
    assert!(!cell::find_on_disk_enabled(
        true,
        library.menu_target(a, true).single()
    ));
    // One of several selected: the menu acts on them all, so not offered.
    library.selection.selected.extend([a, b]);
    assert!(!library.menu_target(a, true).single());
    assert!(!cell::find_on_disk_enabled(
        false,
        library.menu_target(a, true).single()
    ));
    // A strip cell whose menu acts on its photo alone.
    assert!(library.menu_target(a, false).single());
    // The offline reason says what to do.
    assert!(Refusal::Offline.detail().contains("Find on Disk"));
    Ok(())
}

/// What adding a folder had to skip is not said as a success, and its list stays
/// reachable for longer than a result's.
#[test]
fn a_folder_added_with_something_skipped_is_a_warning() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    let report = crate::catalog::SidecarReport {
        unreadable: vec![("a.xmp".into(), "not XML".into())],
        ignored: Vec::new(),
        changed: Vec::new(),
    };
    crate::app::catalog::folder_locations::folder_added(&mut library.messages, &report, &[]);
    assert_eq!(
        library.messages.level(),
        crate::app::shell::messages::Level::Warning
    );
    assert!(
        library
            .messages
            .detail()
            .is_some_and(|d| d.contains("a.xmp"))
    );
    Ok(())
}

fn settle_develop_load(editor: &mut crate::app::Editor) {
    let ctx = editor.context.clone();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while editor.core.document.loading() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.events(&ctx);
    }
    assert!(!editor.core.document.loading(), "the photo never settled");
}

#[test]
fn develop_says_why_it_cannot_open_a_photo() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::new(8, 8).save(folder.join("a.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let library = Library::load(&path, ctx.clone())?;
    let photo = library.session.photos()[0].clone();
    // A JPEG opens in Develop; only an offline file is refused.
    assert_eq!(develop_refusal(&photo, true), None);
    assert_eq!(develop_refusal(&photo, false), Some(Refusal::Offline));
    assert_eq!(Refusal::Offline.label(), "Offline");
    let mut editor = crate::app::Editor::with_context(&ctx, None, Default::default(), None);
    editor.set_library(library);
    editor.core.module = Module::Library;
    editor.develop_catalog_photo(photo.id);
    assert!(editor.core.module == Module::Develop);
    assert!(!editor.core.messages.has_entry_with("can't be opened"));
    assert_eq!(editor.core.document.catalog_photo, Some(photo.id));
    settle_develop_load(&mut editor);
    // Back in the Library, the file goes offline (even before availability
    // rescans, opening an un-opened photo verifies off the UI thread and
    // returns to the Library with the refusal).
    editor.close_document();
    editor.core.module = Module::Library;
    std::fs::remove_file(folder.join("a.jpg"))?;
    editor.develop_catalog_photo(photo.id);
    settle_develop_load(&mut editor);
    assert!(editor.core.module == Module::Library);
    assert!(
        editor
            .core
            .messages
            .has_entry_with("a.jpg can't be opened: The photo is offline")
    );
    assert!(!editor.workspace_modal(), "it doesn't stop anything");
    Ok(())
}

#[test]
fn an_unsupported_jpeg_says_why_in_develop() -> Result<()> {
    use image::ImageEncoder;
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    let file = folder.join("print.jpg");
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(&file)?);
    encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
    encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let library = Library::load(&path, ctx.clone())?;
    let photo = library.session.photos()[0].clone();
    // Found before anything opens it.
    let refusal = develop_refusal(&photo, true).expect("refused");
    assert_eq!(refusal.label(), "JPG file");
    assert_eq!(refusal.detail(), "RAWmakase can't edit CMYK images");
    // What opening it fails with says the same.
    let error =
        crate::photo::open_source(&file, &crate::photo::LensProfiles::none(), Cancel::NEVER)
            .err()
            .expect("a CMYK file can't be opened");
    assert_eq!(Refusal::opening(&file, &error), Some(refusal));
    // Develop checks off the UI thread, reports the refusal, and stays in the Library.
    let mut editor = crate::app::Editor::with_context(&ctx, None, Default::default(), None);
    editor.set_library(library);
    editor.core.module = Module::Library;
    editor.develop_catalog_photo(photo.id);
    settle_develop_load(&mut editor);
    assert!(editor.core.module == Module::Library);
    assert!(!editor.core.document.loading());
    assert!(
        editor
            .core
            .messages
            .has_entry("print.jpg can't be opened: RAWmakase can't edit CMYK images")
    );
    Ok(())
}

/// Selecting a non-RAW photo in Quick Develop must not run `raster::probe`
/// synchronously on the UI thread: the first call returns `None` immediately
/// and the background probe delivers the refusal and wakes the UI.
#[test]
fn shown_refusal_probes_non_raw_off_ui_thread() -> Result<()> {
    use image::ImageEncoder;
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    let file = folder.join("print.jpg");
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(&file)?);
    encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
    encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx)?;
    library.wait_for_availability();
    let photo = library.session.photos()[0].clone();
    assert_eq!(
        library.shown_refusal(&photo),
        None,
        "shown_refusal must not synchronously probe a non-RAW on the UI thread"
    );
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut refusal = None;
    while std::time::Instant::now() < until {
        if let Some(found) = library.shown_refusal(&photo) {
            refusal = Some(found);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        refusal,
        Some(Refusal::Unsupported {
            format: "JPG".into(),
            reason: "CMYK".into(),
        })
    );
    Ok(())
}

#[cfg(not(windows))]
/// An HDR AVIF opens in Develop, as an HDR edit.
#[test]
fn an_hdr_avif_is_not_refused_for_develop() -> Result<()> {
    let formats =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/data/formats");
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::copy(formats.join("pq.avif"), folder.join("pq.avif"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let library = Library::load(&path, egui::Context::default())?;
    let photo = library.session.photos()[0].clone();
    assert_eq!(develop_refusal(&photo, true), None);
    Ok(())
}

/// A phone's HEIC is added with a folder and opens in Develop as a JPEG does, and
/// an HDR one as an HDR edit, where this system decodes HEIC (macOS, and Linux with
/// libheif). On Windows, whose decoder isn't checked for HDR, Develop says why it
/// can't edit an HDR one.
#[test]
fn a_heic_opens_in_develop_and_so_does_an_hdr_one() -> Result<()> {
    if let Err(why) = crate::raster::heif_decoder() {
        // CI's Arch job requires one (see raster's tests).
        assert!(
            std::env::var_os("RAWMAKASE_REQUIRE_HEIF").is_none(),
            "{why}"
        );
        eprintln!("HEIC pixels not tested: {why}");
        return Ok(());
    }
    let formats =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/data/formats");
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::copy(formats.join("grid.heic"), folder.join("IMG_0001.HEIC"))?;
    std::fs::copy(formats.join("pq.heic"), folder.join("IMG_0002.HEIC"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let library = Library::load(&path, ctx.clone())?;
    let photo = |name: &str| {
        library
            .session
            .photos()
            .iter()
            .find(|p| p.filename == name)
            .cloned()
            .unwrap()
    };
    let (heic, hdr) = (photo("IMG_0001.HEIC"), photo("IMG_0002.HEIC"));
    assert_eq!(develop_refusal(&heic, true), None);
    if cfg!(windows) {
        let refusal = develop_refusal(&hdr, true).expect("refused");
        assert_eq!(refusal.label(), "HEIC file");
        assert_eq!(refusal.detail(), "RAWmakase can't edit HDR images");
    } else {
        assert_eq!(develop_refusal(&hdr, true), None);
    }
    let mut editor = crate::app::Editor::with_context(&ctx, None, Default::default(), None);
    editor.set_library(library);
    editor.core.module = Module::Library;
    editor.develop_catalog_photo(heic.id);
    assert!(editor.core.module == Module::Develop);
    assert!(!editor.core.messages.has_entry_with("can't be opened"));
    assert_eq!(editor.core.document.catalog_photo, Some(heic.id));
    Ok(())
}

/// A folder of a.jpg, b.jpg (CMYK, which Develop can't edit) and c.jpg, in a
/// catalog loaded into an editor showing the Library; and the three photos.
fn editor_with_a_cmyk_jpeg_between(
    directory: &std::path::Path,
) -> Result<(crate::app::Editor, [PhotoId; 3])> {
    use image::ImageEncoder;
    let folder = directory.join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::new(8, 8).save(folder.join("a.jpg"))?;
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(folder.join("b.jpg"))?);
    encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
    encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
    image::RgbImage::new(8, 8).save(folder.join("c.jpg"))?;
    let path = directory.join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let library = Library::load(&path, ctx.clone())?;
    let id = |name: &str| {
        library
            .session
            .photos()
            .iter()
            .find(|p| p.filename == name)
            .map(|p| p.id)
            .unwrap()
    };
    let ids = [id("a.jpg"), id("b.jpg"), id("c.jpg")];
    assert_eq!(library.navigate(ids[0], 1), Some(ids[1]));
    assert_eq!(library.navigate(ids[1], 1), Some(ids[2]));
    let mut editor = crate::app::Editor::with_context(&ctx, None, Default::default(), None);
    editor.set_library(library);
    editor.core.module = Module::Library;
    Ok((editor, ids))
}

/// Stepping through Develop passes over a photo it can't edit, which would
/// otherwise leave every photo beyond out of reach of the arrow keys.
#[test]
fn develop_steps_past_a_photo_it_cannot_edit() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (mut editor, [a, _, c]) = editor_with_a_cmyk_jpeg_between(directory.path())?;
    editor.develop_catalog_photo(a);
    settle_develop_load(&mut editor);
    assert_eq!(editor.core.document.catalog_photo, Some(a));
    editor.navigate(1);
    settle_develop_load(&mut editor);
    assert!(editor.core.module == Module::Develop);
    assert_eq!(editor.core.document.catalog_photo, Some(c));
    assert!(!editor.core.messages.has_entry_with("can't be opened"));
    // Now that the CMYK photo's refusal is cached, stepping back skips it immediately.
    editor.navigate(-1);
    assert_eq!(editor.core.document.catalog_photo, Some(a));
    assert!(!editor.core.messages.has_entry_with("can't be opened"));
    Ok(())
}

/// With nothing Develop can edit in that direction, the next photo's refusal
/// is said, as for a click on it, and the open photo stays.
#[test]
fn develop_says_why_when_only_photos_it_cannot_edit_follow() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let (mut editor, [a, b, c]) = editor_with_a_cmyk_jpeg_between(directory.path())?;
    std::fs::remove_file(directory.path().join("photos/c.jpg"))?;
    editor.develop_catalog_photo(a);
    settle_develop_load(&mut editor);
    editor.navigate(1);
    settle_develop_load(&mut editor);
    assert_eq!(editor.core.document.catalog_photo, Some(a));
    assert!(
        editor
            .core
            .messages
            .has_entry("b.jpg can't be opened: RAWmakase can't edit CMYK images")
    );
    let _ = (b, c);
    Ok(())
}

/// The Loupe shows an edited JPEG through Develop's pipeline, with its edit; an
/// unedited one keeps its own, quicker preview, which looks the same.
#[test]
fn loupe_develops_a_jpeg_once_it_has_an_edit() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    let file = folder.join("a.jpg");
    image::RgbImage::from_pixel(64, 48, image::Rgb([90, 120, 150])).save(&file)?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx)?;
    library.wait_for_availability();
    let id = library.session.photos()[0].id;
    library.select(Some(id));
    library.open_loupe();
    assert_eq!(library.loupe_develops(), None);
    let recipe = crate::model::recipe::Recipe {
        exposure: 1.,
        ..Default::default()
    };
    library.session.save_edit(
        id,
        &file,
        &crate::storage::Identity::read(&file)?,
        &recipe,
        &Default::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    assert_eq!(library.loupe_develops(), Some(id));
    Ok(())
}
#[test]
fn a_file_found_again_is_checked_back_online() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    let file = folder.join("a.jpg");
    image::RgbImage::new(8, 8).save(&file)?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    // As the catalog stores it, which on Windows differs from `file`.
    let stored = library.session.photos()[0].path.clone();
    std::fs::rename(&file, folder.join("moved"))?;
    library.refresh()?;
    library.wait_for_availability();
    assert!(!library.is_available(&stored));
    // Restored in place: counted offline until it is found again.
    std::fs::rename(folder.join("moved"), &file)?;
    assert!(!library.is_available(&stored));
    assert_eq!(library.available_count(), 0);
    library.found(&stored);
    // Counted online again while it is checked, as every photo is.
    assert_eq!(library.available_count(), 1);
    library.wait_for_availability();
    assert!(library.is_available(&stored));
    assert_eq!(library.available_count(), 1);
    Ok(())
}

#[test]
fn photo_cells_preserve_texture_proportions_at_different_grid_widths() {
    let ctx = egui::Context::default();
    let photo = Photo {
        id: PhotoId(1),
        folder: FolderId(1),
        path: "photo.RAF".into(),
        filename: "photo.RAF".into(),
        captured: String::new(),
        rating: 0,
        flag: 0,
        label: String::new(),
        format: "RAF".into(),
        copy_name: String::new(),
        master: None,
        stack: None,
        keywords: Vec::new(),
        keyword_ids: Vec::new(),
        orientation: None,
        has_lightroom_edits: false,
        edited: false,
        sidecars: Vec::new(),
    };
    for size in [[360, 240], [160, 240], [240, 240], [360, 90]] {
        let texture = ctx.load_texture(
            "aspect-test",
            egui::ColorImage::filled(size, Color32::WHITE),
            Default::default(),
        );
        for width in [80., 190., 260.] {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let shown = cell::Shown {
                    mark: selection::Mark::None,
                    number: 1,
                    available: true,
                    copy: None,
                    quick: false,
                    style: cell::Style::Compact,
                    details: String::new(),
                    target: cell::MenuTarget::Photo,
                    stacks: true,
                    collections: Default::default(),
                    in_collections: Vec::new(),
                    remove_from: None,
                    editors: std::sync::Arc::from(Vec::new()),
                    filter_badge: None,
                    pending: false,
                };
                let _ = photo_cell(ui, &photo, Some(&texture), shown, width, |_| None);
            });
            let mesh = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::epaint::Shape::Mesh(mesh) if mesh.texture_id == texture.id() => {
                        Some(mesh)
                    }
                    _ => None,
                })
                .expect("photo must be painted");
            let bounds = mesh.calc_bounds();
            let expected = size[0] as f32 / size[1] as f32;
            assert!((bounds.width() / bounds.height() - expected).abs() < 0.0001);
            assert!(bounds.width() <= width * 0.84 + 0.001);
            assert!(bounds.height() <= width - 20.);
            assert_eq!(mesh.vertices[0].uv, egui::Pos2::ZERO);
            assert_eq!(mesh.vertices[3].uv, egui::pos2(1., 1.));
            output.textures_delta.clear();
        }
    }
}
#[test]
fn metadata_edits_persist_toggle_and_advance_through_filtered_photos() -> Result<()> {
    use crate::app::library::photo_metadata::Edit;
    let d = tempfile::tempdir()?;
    let folder = d.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.RAF", "b.RAF", "c.RAF"] {
        std::fs::write(folder.join(name), b"fixture")?;
    }
    let path = d.path().join("metadata.rawmakase");
    let mut catalog = Catalog::create(&path)?;
    catalog.add_folder(&folder)?;
    drop(catalog);
    let mut library = Library::load(&path, egui::Context::default())?;
    let ids: Vec<_> = library.session.photos().iter().map(|p| p.id).collect();
    library.select(Some(ids[0]));
    library.edit_metadata(ids[0], Edit::Rating(5), false)?;
    library.edit_metadata(ids[0], Edit::Flag(1), false)?;
    library.edit_metadata(ids[0], Edit::Label("Client approved".into()), false)?;
    library.edit_metadata(ids[0], Edit::RatingDelta(1), false)?;
    assert_eq!(library.photo(ids[0]).unwrap().rating, 5);
    assert_eq!(library.photo(ids[0]).unwrap().label, "Client approved");
    assert!(library.labels().contains(&"Client approved".into()));
    library.edit_metadata(ids[0], Edit::ToggleLabel("Red".into()), false)?;
    // Cached labels drop the custom label once no photo carries it.
    assert!(!library.labels().contains(&"Client approved".into()));
    library.edit_metadata(ids[0], Edit::ToggleLabel("Red".into()), false)?;
    assert_eq!(library.photo(ids[0]).unwrap().label, "");
    library.filters.flags = [0].into();
    library.filter();
    library.select(Some(ids[1]));
    assert_eq!(
        library.edit_metadata(ids[1], Edit::Flag(-1), true)?,
        Some(ids[2])
    );
    assert_eq!(library.selected(), Some(ids[2]));
    assert_eq!(library.visible.len(), 1);
    assert_eq!(library.edit_metadata(ids[2], Edit::Flag(1), true)?, None);
    assert_eq!(library.selected(), None);
    assert!(library.visible.is_empty());
    library.filters.flags.clear();
    library.filters.labels = [Label::Color("Purple".into())].into();
    library.filter();
    library.edit_metadata(ids[2], Edit::Label("Purple".into()), false)?;
    assert_eq!(library.visible.len(), 1);
    assert!(
        library
            .edit_metadata(ids[2], Edit::Rating(10), false)
            .is_err()
    );
    assert_eq!(library.photo(ids[2]).unwrap().rating, 0);
    library.refresh()?;
    assert_eq!(library.photo(ids[0]).unwrap().rating, 5);
    assert_eq!(library.photo(ids[1]).unwrap().flag, -1);
    assert_eq!(library.photo(ids[2]).unwrap().label, "Purple");
    assert!(std::fs::read_dir(&folder)?.all(|e| e.unwrap().path().extension().unwrap() == "RAF"));
    Ok(())
}
#[test]
fn tree_locate_action_uses_the_clicked_root() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let root = FolderNode::root(RootId(42), "Photos".into(), "/missing".into());
    let mut expanded = HashSet::new();
    let mut frame = |events: Vec<egui::Event>| {
        let mut action = None;
        let mut row = egui::Rect::NOTHING;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(360., 240.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let top = ui.cursor().top();
                action = folder_tree_row(ui, &root, 0, &mut expanded, &Default::default(), true);
                row = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.cursor().top());
            },
        );
        output.textures_delta.clear();
        (action, row, output.platform_output.accesskit_update)
    };
    let click = |at: egui::Pos2, button: egui::PointerButton, pressed: bool| {
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    let (_, row, _) = frame(vec![]);
    // A click at the row's right end, where "…" once was, selects the root.
    let end = egui::pos2(row.right() - 12., row.center().y);
    frame(click(end, egui::PointerButton::Primary, true));
    let (action, _, _) = frame(click(end, egui::PointerButton::Primary, false));
    assert!(matches!(action, Some(TreeAction::Select(..))));
    // Locating it is in the right-click menu.
    frame(click(end, egui::PointerButton::Secondary, true));
    frame(click(end, egui::PointerButton::Secondary, false));
    let (_, _, update) = frame(vec![]);
    let update = update.expect("accessibility is on");
    let item = update
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Locate root folder…"))
        .and_then(|(_, node)| node.bounds())
        .expect("the menu offers Locate");
    assert_eq!(item.y1 - item.y0, 24., "use the filmstrip menu row height");
    assert!(item.x1 - item.x0 >= 210., "use full-width menu rows");
    let at = egui::pos2(
        ((item.x0 + item.x1) / 2.) as f32,
        ((item.y0 + item.y1) / 2.) as f32,
    );
    frame(click(at, egui::PointerButton::Primary, true));
    let (action, _, _) = frame(click(at, egui::PointerButton::Primary, false));
    assert!(matches!(action, Some(TreeAction::RelinkRoot(RootId(42)))));
}
#[test]
fn tree_click_modifiers_choose_how_the_folder_is_selected() {
    use super::folder_selection::Click;
    let ctx = egui::Context::default();
    let root = FolderNode::root(RootId(42), "Photos".into(), "/missing".into());
    let mut expanded = HashSet::new();
    let at = egui::pos2(120., 10.);
    let mut frame = |modifiers: egui::Modifiers, pressed: Option<bool>| {
        let mut action = None;
        let events = pressed.map_or_else(Vec::new, |pressed| {
            vec![
                egui::Event::ModifiersChanged(modifiers),
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers,
                },
            ]
        });
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(360., 240.),
                )),
                events,
                ..Default::default()
            },
            |ui| action = folder_tree_row(ui, &root, 0, &mut expanded, &Default::default(), true),
        );
        output.textures_delta.clear();
        action
    };
    for (modifiers, expected) in [
        (egui::Modifiers::NONE, Click::Replace),
        (egui::Modifiers::COMMAND, Click::Toggle),
        (egui::Modifiers::SHIFT, Click::Range),
        (
            egui::Modifiers::SHIFT | egui::Modifiers::COMMAND,
            Click::Range,
        ),
    ] {
        frame(modifiers, None);
        frame(modifiers, Some(true));
        let action = frame(modifiers, Some(false));
        assert!(
            matches!(&action, Some(TreeAction::Select(key, click)) if key == "root:42" && *click == expected),
            "{modifiers:?}"
        );
    }
}
/// Library > Show Photos in Subfolders off, as in Lightroom: a folder shows
/// only the photos directly in it, its count says so, and the setting is
/// kept with the layout.
#[test]
fn a_folder_can_show_only_its_own_photos() -> Result<()> {
    use super::folder_selection::Click;
    let directory = tempfile::tempdir()?;
    let root = directory.path().join("photos");
    for (sub, name) in [
        ("", "top.RAF"),
        ("day1", "one.RAF"),
        ("day1/raw", "deep.RAF"),
    ] {
        std::fs::create_dir_all(root.join(sub))?;
        std::fs::write(root.join(sub).join(name), b"synthetic raw")?;
    }
    // A folder holding only a folder.
    std::fs::create_dir_all(root.join("trip/day"))?;
    std::fs::write(root.join("trip/day/trip.RAF"), b"synthetic raw")?;
    let path = directory.path().join("days.rawmakase");
    Catalog::create(&path)?.add_folder(&root)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    let root_key = format!("root:{}", library.session.roots()[0].0);
    let key = |sub: &str| format!("{root_key}/{sub}");
    let shown = |library: &Library| {
        let mut names: Vec<&str> = visible_names(library);
        names.sort();
        names.join(" ")
    };
    library.click_folder(&root_key, Click::Replace, &[]);
    assert_eq!(shown(&library), "deep.RAF one.RAF top.RAF trip.RAF");
    assert!(library.subfolders_shown());

    library.show_subfolders(false);
    assert_eq!(
        shown(&library),
        "top.RAF",
        "the folder shown follows at once"
    );
    library.click_folder(&key("day1"), Click::Replace, &[]);
    assert_eq!(shown(&library), "one.RAF");
    library.click_folder(&key("trip"), Click::Replace, &[]);
    assert_eq!(shown(&library), "", "a folder of folders shows none");
    // Several folders: each one's own photos.
    library.click_folder(&key("day1"), Click::Replace, &[]);
    library.click_folder(&key("day1/raw"), Click::Toggle, &[]);
    assert_eq!(shown(&library), "deep.RAF one.RAF");
    // Reading the catalog again and going back to a place keep it.
    library.click_folder(&key("day1"), Click::Replace, &[]);
    let place = library.place();
    library.refresh()?;
    assert_eq!(shown(&library), "one.RAF");
    library.click_folder(&root_key, Click::Replace, &[]);
    library.go_to_place(&place);
    assert_eq!(shown(&library), "one.RAF");
    // A place kept while subfolders showed shows a folder of folders empty.
    library.show_subfolders(true);
    library.click_folder(&key("trip"), Click::Replace, &[]);
    let trip = library.place();
    assert_eq!(shown(&library), "trip.RAF");
    library.show_subfolders(false);
    library.click_folder(&key("day1"), Click::Replace, &[]);
    library.go_to_place(&trip);
    assert_eq!(shown(&library), "");
    library.refresh()?;
    assert_eq!(shown(&library), "");
    // All Photographs is every photo still.
    library.filters.folder_scope = None;
    library.selected_folders.clear();
    library.filter();
    assert_eq!(shown(&library), "deep.RAF one.RAF top.RAF trip.RAF");

    // Removing a folder of folders shown alone shows All Photographs.
    library.click_folder(&key("trip"), Click::Replace, &[]);
    let trip_folders = library.folder_ids(&key("trip"), true).unwrap();
    library.remove_folders(&trip_folders, "trip", None)?;
    assert_eq!(library.source_key(), "");
    assert_eq!(shown(&library), "deep.RAF one.RAF top.RAF");

    // Kept across launches: the session's source comes back as it was shown.
    let layout = library.layout();
    let saved: crate::app::preferences::session::LibraryLayout =
        serde_json::from_str(&serde_json::to_string(&layout)?)?;
    let mut restored = Library::load(&path, egui::Context::default())?;
    restored.restore_source(&key("day1"), None);
    restored.apply_layout(&saved);
    assert!(!restored.subfolders_shown());
    assert_eq!(shown(&restored), "one.RAF");
    // A layout saved before the setting shows subfolders.
    let old: crate::app::preferences::session::LibraryLayout =
        serde_json::from_str(r#"{"sort": "rating"}"#)?;
    restored.apply_layout(&old);
    assert!(restored.subfolders_shown());
    assert_eq!(shown(&restored), "deep.RAF one.RAF");
    Ok(())
}
#[test]
fn a_folder_s_menu_turns_subfolders_off_and_its_count_follows() {
    use crate::catalog::FolderId;
    let mut root = FolderNode::root(RootId(42), "Photos".into(), "/missing".into());
    let folder = |id: i64, relative: &str, count: usize| Folder {
        id: FolderId(id),
        root: RootId(42),
        relative: relative.into(),
        path: PathBuf::from("/missing").join(relative),
        count,
    };
    root.insert(&folder(1, "", 2), &HashMap::new());
    root.insert(&folder(2, "day1", 3), &HashMap::new());
    root.finish();
    let (labels, action) = tree_menu(&root, "Show Photos in Subfolders", true);
    assert!(
        labels.iter().any(|l| l == "Show Photos in Subfolders"),
        "{labels:?}"
    );
    assert!(matches!(action, Some(TreeAction::ShowSubfolders(false))));
    let (_, action) = tree_menu(&root, "Show Photos in Subfolders", false);
    assert!(matches!(action, Some(TreeAction::ShowSubfolders(true))));
    assert_eq!(super::tree::shown_count(&root, true), 5);
    assert_eq!(super::tree::shown_count(&root, false), 2);
}
#[test]
fn several_folders_show_their_photos_together() -> Result<()> {
    use super::folder_selection::Click;
    let directory = tempfile::tempdir()?;
    let root = directory.path().join("photos");
    for sub in ["day1", "day2", "day2/raw", "day3", "day4"] {
        let folder = root.join(sub);
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join("image.RAF"), b"synthetic raw")?;
    }
    let path = directory.path().join("days.rawmakase");
    Catalog::create(&path)?.add_folder(&root)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    let root_id = library.session.roots()[0].0;
    let key = |sub: &str| format!("root:{root_id}/{sub}");
    // The rows as the Folders panel shows them, day2 folded.
    let rows = [
        format!("root:{root_id}"),
        key("day1"),
        key("day2"),
        key("day3"),
        key("day4"),
    ];
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    let in_folders = |library: &Library| {
        let mut folders: Vec<String> = ids_of(library)
            .iter()
            .map(|id| {
                // The folders below "photos": the catalog keeps canonical
                // paths, e.g. /private/var for macOS's /var.
                let path = &library.photo(*id).unwrap().path;
                let names: Vec<_> = path
                    .parent()
                    .unwrap()
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                let below = names.iter().rposition(|n| n == "photos").unwrap() + 1;
                names[below..].join("/")
            })
            .collect();
        folders.sort();
        folders
    };
    library.click_folder(&key("day1"), Click::Replace, &rows);
    assert_eq!(in_folders(&library), ["day1"]);
    // Shift-click: day1 to day3, with day2's subfolder.
    library.click_folder(&key("day3"), Click::Range, &rows);
    assert_eq!(in_folders(&library), ["day1", "day2", "day2/raw", "day3"]);
    assert_eq!(library.source_name(), "3 folders");
    // The session keeps the folder the range started from.
    assert_eq!(library.source_key(), key("day1"));
    // Synchronize Folder needs one folder.
    assert!(library.selected_sync_scope().is_none());
    // Cmd-click takes a folder out and adds another.
    library.click_folder(&key("day2"), Click::Toggle, &rows);
    library.click_folder(&key("day4"), Click::Toggle, &rows);
    assert_eq!(in_folders(&library), ["day1", "day3", "day4"]);
    // Going back to a place shows its folders again.
    let place = library.place();
    library.click_folder(&key("day2"), Click::Replace, &rows);
    assert_eq!(in_folders(&library), ["day2", "day2/raw"]);
    assert!(library.selected_sync_scope().is_some());
    library.go_to_place(&place);
    assert_eq!(in_folders(&library), ["day1", "day3", "day4"]);
    // A folder and its own subfolder show each photo once.
    library.click_folder(&key("day2"), Click::Replace, &rows);
    library.click_folder(&format!("{}/raw", key("day2")), Click::Toggle, &rows);
    assert_eq!(in_folders(&library), ["day2", "day2/raw"]);
    // Restoring the session's source shows that folder alone.
    library.restore_source(&key("day4"), None);
    assert_eq!(in_folders(&library), ["day4"]);
    assert_eq!(library.source_name(), "day4");
    Ok(())
}
#[test]
fn batched_availability_distinguishes_files_directories_and_missing_paths() -> Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("present.ARW"), b"raw")?;
    let mut c = Catalog::create(&d.path().join("catalog.rawmakase"))?;
    c.add_folder(&photos)?;
    let mut rows = c.photos()?;
    let mut missing = rows[0].clone();
    missing.path = photos.join("missing.RAF");
    rows.push(missing);
    let mut directory = rows[0].clone();
    directory.path = photos.join("directory.ARW");
    std::fs::create_dir(&directory.path)?;
    rows.push(directory);
    assert_eq!(
        thumbnails::available_paths(&rows),
        HashSet::from([photos.join("present.ARW").canonicalize()?])
    );
    Ok(())
}
#[test]
fn volumes_checked_mid_initial_scan_defers_recheck_unless_photos_land_offline() -> Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    let present = photos.join("a.ARW");
    std::fs::write(&present, b"raw")?;
    let path = d.path().join("catalog.rawmakase");
    let mut catalog = Catalog::create(&path)?;
    catalog.add_folder(&photos)?;
    drop(catalog);

    let mut library = Library::load(&path, egui::Context::default())?;
    let photo_path = library.session.photos()[0].path.clone();

    // Case 1: initial scan is still running when the first volume survey answers,
    // and all photos finish online -> no redundant second scan starts.
    library
        .availability
        .queue_result_for_tests(HashSet::from([photo_path.clone()]));
    let mut online = HashMap::new();
    online.insert(
        crate::platform::volume::Volume {
            name: "NAS".into(),
            mount: Some(PathBuf::from("/Volumes/NAS")),
            id: None,
        },
        (true, None),
    );
    library.volumes_checked(&online);
    assert!(library.availability.checking());
    library.wait_for_availability();
    assert!(
        !library.availability.checking(),
        "when all photos finished online, volumes_checked must not start a duplicate scan"
    );
    assert!(library.is_available(&photo_path));

    // Case 2: initial scan misses a photo (as when a drive mounted mid-scan) ->
    // `availability_known` triggers one follow-up scan that finds it online.
    library.attached = None;
    library.availability.queue_result_for_tests(HashSet::new());
    library.volumes_checked(&online);
    library.wait_for_availability();
    assert!(
        library.availability.checking(),
        "an offline photo after a mid-scan volume answer must trigger one recheck"
    );
    library.wait_for_availability();
    assert!(!library.availability.checking());
    assert!(library.is_available(&photo_path));

    // Case 3: initial scan disconnects without a result -> `availability_known`
    // triggers one follow-up scan rather than treating the optimistic fallback
    // as a verified all-online result.
    library.attached = None;
    library.availability.queue_disconnected_for_tests();
    library.volumes_checked(&online);
    library.wait_for_availability();
    assert!(
        library.availability.checking(),
        "a disconnected scan after a mid-scan volume answer must trigger one recheck"
    );
    library.wait_for_availability();
    assert!(!library.availability.checking());
    assert!(library.is_available(&photo_path));

    // Case 4: initial scan disconnects *before* the first volume survey answers ->
    // `volumes_checked` still triggers one follow-up scan instead of trusting
    // the optimistic fallback.
    library.attached = None;
    library.availability.queue_disconnected_for_tests();
    library.wait_for_availability();
    assert!(!library.availability.checking());
    library.volumes_checked(&online);
    assert!(
        library.availability.checking(),
        "first volume survey after a disconnected scan must trigger one recheck"
    );
    library.wait_for_availability();
    assert!(!library.availability.checking());
    assert!(library.is_available(&photo_path));
    Ok(())
}
#[test]
fn relink_reports_failure_when_availability_scan_disconnects() -> Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    let present = photos.join("a.ARW");
    std::fs::write(&present, b"raw")?;
    let path = d.path().join("catalog.rawmakase");
    let mut catalog = Catalog::create(&path)?;
    catalog.add_folder(&photos)?;
    drop(catalog);

    let opened =
        crate::catalog_session::CatalogSession::open(&crate::catalog::CatalogLocation::File(path))?;
    let mut ready = crate::app::catalog::types::ReadyCatalog::new(opened);
    ready.relinked = true;
    let mut library = crate::app::library::LibraryCore::from_ready(
        ready,
        crate::app::shell::host::noop_wake(),
        &Default::default(),
    );
    library.availability.queue_disconnected_for_tests();
    library.wait_for_availability();
    let line = library.messages.line();
    assert!(
        line.contains("failed"),
        "relink must report scan failure rather than optimistic fallback count: {line}"
    );
    assert!(
        !line.contains("1 of 1"),
        "optimistic fallback must not be presented as a verified relink count: {line}"
    );
    Ok(())
}
#[test]
fn find_missing_photos_switches_to_offline_and_reports_results() -> Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    let sub_a = photos.join("a");
    let sub_b = photos.join("b");
    std::fs::create_dir_all(&sub_a)?;
    std::fs::create_dir_all(&sub_b)?;
    let a = sub_a.join("a.ARW");
    let b = sub_b.join("b.ARW");
    std::fs::write(&a, b"raw")?;
    std::fs::write(&b, b"raw")?;
    let path = d.path().join("catalog.rawmakase");
    Catalog::create(&path)?.add_folder(&photos)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    library.wait_for_availability();

    // Remove `b` while scoped to folder `a` and on People view: Find Missing
    // Photos checks all folders, leaves People view for Grid, switches to
    // Offline Photographs, and reports the missing count.
    let root_id = library.session.roots()[0].0;
    library.click_folder_for_tests(&format!("root:{root_id}/a"));
    library.view = super::core::View::People;
    std::fs::remove_file(&b)?;
    library.find_missing_photos();
    assert!(library.availability.is_full_check_running());
    library.wait_for_availability();
    assert!(!library.availability.is_full_check_running());
    assert_eq!(library.view, super::core::View::Grid);
    assert!(library.filters.only_missing);
    assert!(library.filters.folder_scope.is_none());
    assert_eq!(library.visible.len(), 1);
    assert!(
        library.messages.line().contains("1 missing photo found"),
        "{}",
        library.messages.line()
    );

    // Restoring `b` and running Find Missing Photos while still on Offline
    // Photographs clears `only_missing` so the user is not stuck on an empty
    // hidden view, and reports no missing photos.
    std::fs::write(&b, b"raw")?;
    library.find_missing_photos();
    library.wait_for_availability();
    assert!(!library.filters.only_missing);
    assert_eq!(library.visible.len(), 2);
    assert_eq!(library.messages.line(), "No missing photos found.");

    // A disconnected Find Missing Photos scan warns instead of claiming 0 missing.
    library.find_missing_photos();
    library.availability.queue_disconnected_for_tests();
    library.wait_for_availability();
    assert!(
        library.messages.line().contains("failed"),
        "{}",
        library.messages.line()
    );
    Ok(())
}
#[test]
fn found_preserves_active_find_missing_full_scan_and_other_offline_folders() -> Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    let sub_a = photos.join("a");
    let sub_b = photos.join("b");
    std::fs::create_dir_all(&sub_a)?;
    std::fs::create_dir_all(&sub_b)?;
    let a = sub_a.join("a.ARW");
    let b = sub_b.join("b.ARW");
    std::fs::write(&a, b"raw")?;
    std::fs::write(&b, b"raw")?;
    let path = d.path().join("catalog.rawmakase");
    Catalog::create(&path)?.add_folder(&photos)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    library.wait_for_availability();
    let stored_a = library
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "a.ARW")
        .unwrap()
        .path
        .clone();
    let stored_b = library
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "b.ARW")
        .unwrap()
        .path
        .clone();

    // Mark both offline, then restore `a` while leaving `b` missing.
    std::fs::remove_file(&a)?;
    std::fs::remove_file(&b)?;
    library.check_files();
    library.wait_for_availability();
    assert!(!library.is_available(&stored_a));
    assert!(!library.is_available(&stored_b));

    // Case 1: `found(&stored_a)` while idle must mark `a` online immediately
    // and re-verify `a`'s folder incrementally without flickering `b` online.
    std::fs::write(&a, b"raw")?;
    library.found(&stored_a);
    assert!(library.is_available(&stored_a));
    assert!(
        !library.is_available(&stored_b),
        "found() on folder a must not flicker confirmed-offline folder b online"
    );
    library.wait_for_availability();
    assert!(library.is_available(&stored_a));
    assert!(!library.is_available(&stored_b));

    // Case 2: `found(&stored_b)` during an active Find Missing Photos full scan
    // must keep the scan Full (never downgrade to Lazy) and report 0 missing.
    std::fs::write(&b, b"raw")?;
    library.find_missing_photos();
    assert!(library.availability.is_full_check_running());
    library.found(&stored_b);
    assert!(
        library.availability.is_full_check_running(),
        "found() during Find Missing Photos must preserve a Full scan"
    );
    library.wait_for_availability();
    assert!(library.is_available(&stored_b));
    assert_eq!(library.messages.line(), "No missing photos found.");
    Ok(())
}
#[test]
fn check_files_preserves_full_scan_while_relink_report_is_pending() -> Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("a.ARW"), b"raw")?;
    let path = d.path().join("catalog.rawmakase");
    Catalog::create(&path)?.add_folder(&photos)?;

    let opened =
        crate::catalog_session::CatalogSession::open(&crate::catalog::CatalogLocation::File(path))?;
    let mut ready = crate::app::catalog::types::ReadyCatalog::new(opened);
    ready.relinked = true;
    let mut library = crate::app::library::LibraryCore::from_ready(
        ready,
        crate::app::shell::host::noop_wake(),
        &Default::default(),
    );
    assert!(library.availability.is_full_check_running());
    // A concurrent reload (`check_files`) while the relink report is still
    // pending must keep running a Full scan rather than downgrading to Lazy.
    library.check_files();
    assert!(
        library.availability.is_full_check_running(),
        "check_files must keep a Full scan while report_relink_availability is pending"
    );
    library.wait_for_availability();
    assert!(
        library
            .messages
            .line()
            .contains("1 of 1 photos are available")
    );
    Ok(())
}
#[test]
fn check_files_and_same_catalog_reload_preserve_active_find_missing_photos() -> Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    let file = photos.join("a.ARW");
    std::fs::write(&file, b"raw")?;
    let path = d.path().join("catalog.rawmakase");
    Catalog::create(&path)?.add_folder(&photos)?;

    let ctx = egui::Context::default();
    let mut editor = crate::app::Editor::with_context(&ctx, None, Default::default(), None);
    let open = |editor: &crate::app::Editor| -> Result<Box<crate::app::library::LibraryCore>> {
        let opened = crate::catalog_session::CatalogSession::open(
            &crate::catalog::CatalogLocation::File(path.clone()),
        )?;
        Ok(editor
            .install_ready_catalog_deferred(crate::app::catalog::types::ReadyCatalog::new(opened)))
    };

    let initial = open(&editor)?;
    editor.catalog_ready(Ok(initial));
    editor
        .core
        .library
        .as_mut()
        .unwrap()
        .wait_for_availability();

    // Start Find Missing Photos, then trigger `check_files()` mid-scan: must
    // preserve Full scan and still emit the missing-photo report.
    std::fs::remove_file(&file)?;
    editor.find_missing_photos();
    {
        let lib = editor.core.library.as_mut().unwrap();
        assert!(lib.availability.is_full_check_running());
        lib.check_files();
        assert!(lib.availability.is_full_check_running());
    }

    // Same-catalog replacement while Find Missing Photos is still running must
    // carry the pending manual check onto the replacement LibraryCore.
    let replacement = open(&editor)?;
    editor.catalog_ready(Ok(replacement));
    let lib = editor.core.library.as_mut().unwrap();
    assert!(lib.availability.is_full_check_running());
    lib.wait_for_availability();
    assert!(lib.filters.only_missing);
    assert!(
        lib.messages.line().contains("1 missing photo found"),
        "{}",
        lib.messages.line()
    );
    Ok(())
}
#[test]
fn volumes_checked_rechecks_when_attached_volume_detaches() -> Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("a.ARW"), b"raw")?;
    let path = d.path().join("catalog.rawmakase");
    Catalog::create(&path)?.add_folder(&photos)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    library.wait_for_availability();

    let nas = crate::platform::volume::Volume {
        name: "NAS".into(),
        mount: Some(PathBuf::from("/Volumes/NAS")),
        id: None,
    };
    let mut online = HashMap::from([(nas.clone(), (true, None))]);
    library.volumes_checked(&online);
    assert!(!library.availability.checking());

    // Volume detaches: must trigger one availability recheck.
    online.insert(nas, (false, None));
    library.volumes_checked(&online);
    assert!(
        library.availability.checking(),
        "detaching a previously mounted volume must recheck availability"
    );
    library.wait_for_availability();
    // Repeated poll while still detached must not loop.
    library.volumes_checked(&online);
    assert!(!library.availability.checking());
    Ok(())
}
#[test]
fn deferred_catalog_startup_waits_for_restore_source_and_caps_initial_priority() -> Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    for i in 0..24 {
        let folder = photos.join(format!("f{i:02}"));
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join("img.ARW"), b"raw")?;
    }
    let path = d.path().join("catalog.rawmakase");
    Catalog::create(&path)?.add_folder(&photos)?;

    let ctx = egui::Context::default();
    let editor = crate::app::Editor::with_context(&ctx, None, Default::default(), None);
    let opened =
        crate::catalog_session::CatalogSession::open(&crate::catalog::CatalogLocation::File(path))?;
    let ready = crate::app::catalog::types::ReadyCatalog::new(opened);
    let mut library = editor.install_ready_catalog_deferred(ready);
    assert!(
        !library.availability.checking(),
        "deferred startup must not launch availability-scan before restore_source"
    );
    let root_id = library.session.roots()[0].0;
    library.restore_source(&format!("root:{root_id}/f23"), None);
    assert_eq!(library.visible.len(), 1);
    assert!(!library.availability.checking());
    library.start_initial_availability();
    assert!(library.availability.checking());
    library.wait_for_availability();
    assert!(!library.availability.checking());
    assert_eq!(library.available_count(), 24);
    Ok(())
}
#[test]
fn hierarchy_includes_unregistered_parents_and_descendant_counts() {
    let mut root = FolderNode::root(RootId(1), "Photos".into(), "/old".into());
    for (id, relative, count) in [(10, "2026/09/Trip/", 2), (11, "2026/10/", 3)] {
        root.insert(
            &Folder {
                id: FolderId(id),
                root: RootId(1),
                relative: relative.into(),
                path: PathBuf::from("/old").join(relative),
                count,
            },
            &HashMap::new(),
        );
    }
    root.finish();
    assert_eq!(root.count, 5);
    assert_eq!(root.children.len(), 1);
    let year = &root.children["2026"];
    assert_eq!(year.count, 5);
    assert_eq!(year.ids, HashSet::from([FolderId(10), FolderId(11)]));
    assert_eq!(
        year.children["09"].children["Trip"].folder,
        Some(FolderId(10))
    );
}
#[test]
fn root_mapping_survives_reopen() -> Result<()> {
    let d = tempfile::tempdir()?;
    let old = d.path().join("old");
    let new = d.path().join("new");
    std::fs::create_dir(&old)?;
    std::fs::write(old.join("image.ARW"), b"source")?;
    let db = d.path().join("photos.rawmakase");
    let mut c = Catalog::create(&db)?;
    c.add_folder(&old)?;
    let root = c.roots()?[0].0;
    drop(c);
    std::fs::rename(&old, &new)?;
    let ctx = egui::Context::default();
    let mut l = Library::load(&db, ctx.clone())?;
    l.session.catalog_mut_for_tests().relink_root(root, &new)?;
    drop(l);
    let mut l = Library::load(&db, ctx)?;
    assert_eq!(l.session.photos()[0].path, new.join("image.ARW"));
    l.wait_for_availability();
    assert!(l.is_available(&l.session.photos()[0].path));
    Ok(())
}

/// Listing every folder can take seconds on a network share, so the Library
/// opens first and marks missing originals once the check is done.
#[test]
fn library_opens_before_the_online_check_and_then_marks_missing_photos() -> Result<()> {
    let d = tempfile::tempdir()?;
    std::fs::write(d.path().join("kept.ARW"), b"source")?;
    std::fs::write(d.path().join("gone.ARW"), b"source")?;
    let db = d.path().join("photos.rawmakase");
    Catalog::create(&db)?.add_folder(d.path())?;
    std::fs::remove_file(d.path().join("gone.ARW"))?;
    let mut l = Library::load(&db, egui::Context::default())?;
    let gone = d.path().canonicalize()?.join("gone.ARW");
    assert!(l.session.photos().iter().any(|p| p.path == gone));
    assert_eq!(l.available_count(), 2);
    l.filters.only_missing = true;
    l.filter();
    assert!(l.visible.is_empty());
    l.wait_for_availability();
    assert_eq!(l.available_count(), 1);
    assert!(!l.is_available(&gone));
    assert_eq!(l.visible.len(), 1);
    Ok(())
}

/// The sidebar asks for the online count every frame; it is kept, and
/// follows photos leaving the catalog.
#[test]
fn the_online_count_follows_photos_removed_from_the_catalog() -> Result<()> {
    let d = tempfile::tempdir()?;
    for folder in ["a", "b"] {
        std::fs::create_dir(d.path().join(folder))?;
        std::fs::write(d.path().join(folder).join("1.ARW"), b"source")?;
        std::fs::write(d.path().join(folder).join("2.ARW"), b"source")?;
    }
    let db = d.path().join("photos.rawmakase");
    Catalog::create(&db)?.add_folder(d.path())?;
    let mut l = Library::load(&db, egui::Context::default())?;
    l.wait_for_availability();
    assert_eq!(l.available_count(), 4);
    let b: HashSet<FolderId> = l
        .session
        .folders()
        .iter()
        .filter(|f| f.path.ends_with("b"))
        .map(|f| f.id)
        .collect();
    assert_eq!(b.len(), 1);
    l.remove_folders(&b, "b", None)?;
    assert_eq!(l.available_count(), 2);
    Ok(())
}

/// Once the online check is in, the Library says how many folders have no
/// photo on this computer; a folder with one of them online is not counted,
/// nor is a folder without photos, as Lightroom catalogs have.
#[test]
fn folders_with_no_photo_online_are_counted_once_the_check_is_in() -> Result<()> {
    let d = tempfile::tempdir()?;
    for folder in ["kept", "gone", "partly"] {
        std::fs::create_dir(d.path().join(folder))?;
        std::fs::write(d.path().join(folder).join("1.ARW"), b"source")?;
        std::fs::write(d.path().join(folder).join("2.ARW"), b"source")?;
    }
    let db = d.path().join("photos.rawmakase");
    Catalog::create(&db)?.add_folder(d.path())?;
    rusqlite::Connection::open(&db)?.execute_batch(
        "INSERT INTO folders (root,relative_path) SELECT root,'empty/' FROM folders LIMIT 1",
    )?;
    std::fs::remove_dir_all(d.path().join("gone"))?;
    std::fs::remove_file(d.path().join("partly").join("1.ARW"))?;
    let mut l = Library::load(&db, egui::Context::default())?;
    l.wait_for_availability();
    assert!(
        l.messages
            .line()
            .starts_with("1 folder isn't found on this computer"),
        "{}",
        l.messages.line()
    );
    Ok(())
}

#[test]
fn thumbnails_keep_portrait_and_landscape_proportions() {
    use crate::thumbnail::fit;
    assert_eq!(fit(4000, 6000, 640), (427, 640));
    assert_eq!(fit(6000, 4000, 640), (640, 427));
    assert_eq!(fit(300, 200, 640), (300, 200));
}

#[test]
fn a_stuck_volume_check_is_not_started_again() {
    use std::sync::{Arc, Mutex, mpsc};
    let online = Arc::new(Mutex::new(HashMap::new()));
    let busy = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (release, stalled) = mpsc::channel::<()>();
    let (changed_tx, changed) = mpsc::channel();
    let stalled_mount = || HashMap::from([(PathBuf::from("/Volumes/Stalled"), (true, None))]);
    // A probe that hangs, as `is_dir` can on a stalled mount.
    assert!(volumes::spawn_volume_check(
        &online,
        &busy,
        move || changed_tx.send(()).unwrap(),
        move || {
            stalled.recv().unwrap();
            stalled_mount()
        },
    ));
    for _ in 0..3 {
        assert!(!volumes::spawn_volume_check(
            &online,
            &busy,
            || {},
            || -> HashMap<PathBuf, volumes::VolumeState> { unreachable!("a second check started") },
        ));
    }
    release.send(()).unwrap();
    changed
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert_eq!(
        online
            .lock()
            .unwrap()
            .get(&PathBuf::from("/Volumes/Stalled")),
        Some(&(true, None))
    );
    // Once it finishes, the next check runs.
    let started = std::time::Instant::now();
    while busy.load(std::sync::atomic::Ordering::Acquire) {
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        std::thread::yield_now();
    }
    assert!(volumes::spawn_volume_check(
        &online,
        &busy,
        || {},
        HashMap::new
    ));
}
#[test]
fn copy_previews_ignore_stale_results_and_reuse_of_a_removed_id() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("image.ARW"), b"synthetic raw")?;
    let path = directory.path().join("copies.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx)?;
    let master = library.session.photos()[0].id;
    let (tx, rx) = std::sync::mpsc::channel();
    library.cache.edit_rx = rx;
    let copy = library.create_virtual_copy(master)?.value;
    library.cache.edited_requested.insert(copy, 7);
    library.cache.set_slot_demand(
        PreviewSlot::Grid,
        SlotDemand {
            photos: HashSet::from([copy]),
            ..Default::default()
        },
    );
    // A result for an older request is dropped.
    tx.send(previews::EditResult::Ready(
        copy,
        6,
        image::RgbImage::new(4, 4),
    ))?;
    library.poll_previews();
    assert!(!library.has_edited_thumbnail(copy));
    tx.send(previews::EditResult::Ready(
        copy,
        7,
        image::RgbImage::new(4, 4),
    ))?;
    library.poll_previews();
    assert!(library.has_edited_thumbnail(copy));
    // Removing the copy forgets it, so a new copy given its id renders again,
    // and the removed copy's late result is dropped.
    assert_eq!(library.remove_virtual_copy(copy)?.value, Some(master));
    assert!(!library.cache.edited_requested.contains_key(&copy));
    assert!(!library.cache.edited_order.contains(&copy));
    assert!(!library.cache.slot_contains_photo(copy));
    tx.send(previews::EditResult::Ready(
        copy,
        7,
        image::RgbImage::new(4, 4),
    ))?;
    library.poll_previews();
    assert!(!library.has_edited_thumbnail(copy));
    Ok(())
}
#[test]
fn a_copy_name_being_typed_is_saved_when_committed() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("image.ARW"), b"synthetic raw")?;
    let path = directory.path().join("names.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    let first = library.session.photos()[0].id;
    let copy = library.create_virtual_copy(first)?.value;
    library.ui.copy_names.draft = Some((copy, " B&W ".into()));
    library.commit_drafts()?;
    let saved = library.session.catalog().photos()?;
    assert_eq!(
        saved.iter().find(|p| p.id == copy).unwrap().copy_name,
        "B&W"
    );
    assert_eq!(library.photo(copy).unwrap().copy_name, "B&W");
    // A removed copy's draft never renames a new copy that reuses its id.
    library.remove_virtual_copy(copy)?;
    let first = library.session.photos()[0].id;
    let next = library.create_virtual_copy(first)?.value;
    library.commit_drafts()?;
    assert_eq!(library.photo(next).unwrap().copy_name, "Copy 1");
    Ok(())
}
#[test]
fn selecting_another_copy_keeps_the_name_being_typed() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("image.ARW"), b"synthetic raw")?;
    let path = directory.path().join("names.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    let master = library.session.photos()[0].id;
    let first = library.create_virtual_copy(master)?.value;
    let second = library.create_virtual_copy(master)?.value;
    library.ui.copy_names.draft = Some((first, "B&W".into()));
    // The panel is drawn for the newly selected copy before the field
    // reports losing focus.
    let photo = library.photo(second).unwrap().clone();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let _ = library
            .ui
            .copy_names
            .row(ui, &photo, &mut library.core.session);
    });
    output.textures_delta.clear();
    assert_eq!(library.photo(first).unwrap().copy_name, "B&W");
    assert_eq!(library.ui.copy_names.draft, Some((second, "Copy 2".into())));
    Ok(())
}
#[test]
fn a_copy_name_that_fails_to_save_survives_selecting_another_copy() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("image.ARW"), b"synthetic raw")?;
    let path = directory.path().join("names.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    let master = library.session.photos()[0].id;
    let first = library.create_virtual_copy(master)?.value;
    let second = library.create_virtual_copy(master)?.value;
    // Renaming fails once the copy is gone from the catalog.
    library
        .session
        .catalog_mut_for_tests()
        .remove_virtual_copy(first)?;
    library.ui.copy_names.draft = Some((first, "B&W".into()));
    let photo = library.photo(second).unwrap().clone();
    for _ in 0..2 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = library
                .ui
                .copy_names
                .row(ui, &photo, &mut library.core.session);
        });
        output.textures_delta.clear();
    }
    assert_eq!(library.ui.copy_names.draft, Some((first, "B&W".into())));
    assert!(library.commit_drafts().is_err());
    library.discard_drafts();
    assert!(library.commit_drafts().is_ok());
    Ok(())
}

/// A catalog of `names` in one folder, with the Library open on it.
fn library_of(names: &[&str]) -> Result<(tempfile::TempDir, Library)> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in names {
        std::fs::write(folder.join(name), b"synthetic raw")?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let library = Library::load(&path, egui::Context::default())?;
    Ok((directory, library))
}
/// As in Lightroom Classic, a copy made while a collection is shown joins
/// it, and shows there right after its source.
#[test]
fn a_copy_made_in_a_collection_shows_in_it() -> Result<()> {
    let (_d, mut library) = library_of(&["a.ARW", "b.ARW"])?;
    let [a, b] = [
        library.session.photos()[0].id,
        library.session.photos()[1].id,
    ];
    let picks = library.session.catalog_mut_for_tests().create_collection(
        crate::catalog::CollectionKind::Collection,
        "Picks",
        None,
    )?;
    library.session.reload()?;
    library.change_collection(picks, &[a, b], &[])?;
    library.select_collection(picks);
    let copy = library.create_virtual_copy(a)?.value;
    let mut shown = library.shown();
    shown.sort();
    let mut expected = vec![a, b, copy];
    expected.sort();
    assert_eq!(shown, expected);
    assert_eq!(library.selected(), Some(copy));
    Ok(())
}
fn visible_names(library: &Library) -> Vec<&str> {
    library
        .visible
        .iter()
        .map(|i| library.session.photos()[*i].filename.as_str())
        .collect()
}
#[test]
fn filters_combine_and_a_hidden_selection_is_cleared() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF"])?;
    let id = |library: &Library, name: &str| {
        library
            .session
            .photos()
            .iter()
            .find(|p| p.filename == name)
            .unwrap()
            .id
    };
    let (a, b, c) = (
        id(&library, "a.RAF"),
        id(&library, "b.RAF"),
        id(&library, "c.RAF"),
    );
    library
        .session
        .catalog_mut_for_tests()
        .set_metadata(a, 3, 1, "Red")?;
    library
        .session
        .catalog_mut_for_tests()
        .set_metadata(b, 5, 0, "")?;
    library
        .session
        .catalog_mut_for_tests()
        .set_metadata(c, 0, -1, "Client")?;
    library.refresh()?;
    library.wait_for_availability();
    assert_eq!(visible_names(&library), ["a.RAF", "b.RAF", "c.RAF"]);
    library.filters.reverse = true;
    library.filter();
    assert_eq!(visible_names(&library), ["c.RAF", "b.RAF", "a.RAF"]);
    library.filters.reverse = false;
    library.filters.rating = Some(3);
    library.filter();
    assert_eq!(visible_names(&library), ["a.RAF", "b.RAF"]);
    library.filters.flags = [1].into();
    library.filter();
    assert_eq!(visible_names(&library), ["a.RAF"]);
    library.filters.flags.clear();
    library.filters.rating = None;
    library.filters.labels = [Label::Color("Client".into())].into();
    library.filter();
    assert_eq!(visible_names(&library), ["c.RAF"]);
    library.filters.labels.clear();
    library.filters.query = "B.r".into();
    library.filter();
    assert_eq!(visible_names(&library), ["b.RAF"]);
    library.filters.query = "client".into();
    library.filter();
    assert_eq!(visible_names(&library), ["c.RAF"]);
    library.filters.query.clear();
    library.filters.folder_scope = Some(HashSet::new());
    library.filter();
    assert!(library.visible.is_empty());
    library.filters.folder_scope = None;
    library.filters.only_missing = true;
    library.filter();
    assert!(library.visible.is_empty());
    library.filters.only_missing = false;
    // The selection follows the filter out, and comes back through `show`.
    library.select(Some(c));
    library.filters.flags = [1].into();
    library.filter();
    assert_eq!(library.selected(), None);
    library.show(c);
    assert!(library.filters.flags.is_empty());
    assert_eq!(library.selected(), Some(c));
    assert_eq!(visible_names(&library).len(), 3);
    // Navigation clamps at both ends of the visible order.
    assert_eq!(library.navigate(a, -1), Some(a));
    assert_eq!(library.navigate(a, 2), Some(c));
    assert_eq!(library.navigate(c, 5), Some(c));
    assert_eq!(library.navigate(PhotoId(999), 1), None);
    Ok(())
}
#[test]
fn the_metadata_filter_picks_attributes_with_counts() -> Result<()> {
    use super::facets::Attribute;
    use crate::metadata::PhotoInfo;
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.jpg"])?;
    library.wait_for_availability();
    // The synthetic files have no info; their read ends before ours is stored.
    let started = std::time::Instant::now();
    while library.session.reading_photo_info() {
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        library.poll_photo_info();
        std::thread::yield_now();
    }
    let ids = ids_of(&library);
    let info = |camera: &str, lens: Option<&str>, focal: f64, aperture: f64, iso: f64| {
        Some(PhotoInfo {
            camera: Some(camera.into()),
            lens: lens.map(Into::into),
            focal: Some(focal),
            aperture: Some(aperture),
            iso: Some(iso),
            exposure: Some(1. / iso),
            ..PhotoInfo::default()
        })
    };
    let catalog = library.session.catalog_mut_for_tests();
    catalog.fill_photo_info(&[
        (ids[0], info("X-T5", Some("XF23mmF2"), 23., 2., 160.)),
        (ids[1], info("X-T5", Some("XF56mmF1.2"), 56., 1.2, 800.)),
        (ids[2], info("X100V", None, 23., 2., 3200.)),
    ])?;
    catalog.add_keywords(&[ids[0], ids[1]], &[vec!["City".into()]])?;
    catalog.add_keywords(&[ids[1]], &[vec!["Night".into()]])?;
    library.refresh()?;
    library.wait_for_availability();
    let copy = library.create_virtual_copy(ids[1])?.value;
    library.filter();
    let value = |v: &str| Some(v.to_string());
    let choose = |library: &mut Library, attribute: Attribute, values: &[Option<String>]| {
        library
            .filters
            .metadata
            .insert(attribute, values.iter().cloned().collect());
        library.filter();
    };
    // Each column counts the photos the rest of the bar shows, its own
    // choice aside; a copy has its master's info.
    assert_eq!(
        library.metadata_counts(Attribute::Camera),
        [(value("X-T5"), 3), (value("X100V"), 1)]
    );
    choose(&mut library, Attribute::Camera, &[value("X-T5")]);
    assert_eq!(ids_of(&library), [ids[0], ids[1], copy]);
    assert!(library.filters.bar_set());
    assert_eq!(
        library.metadata_counts(Attribute::Camera),
        [(value("X-T5"), 3), (value("X100V"), 1)]
    );
    assert_eq!(
        library.metadata_counts(Attribute::Lens),
        [(value("XF23mmF2"), 1), (value("XF56mmF1.2"), 2)]
    );
    // Columns combine; values in one column are either.
    choose(&mut library, Attribute::Lens, &[value("XF23mmF2")]);
    assert_eq!(ids_of(&library), [ids[0]]);
    library.filters.metadata.clear();
    // Settings as the Metadata panel shows them, in numeric order; a photo
    // without a lens is Unknown, listed last.
    assert_eq!(
        library.metadata_counts(Attribute::FocalLength),
        [(value("23 mm"), 2), (value("56 mm"), 2)]
    );
    assert_eq!(
        library.metadata_counts(Attribute::Iso),
        [
            (value("ISO 160"), 1),
            (value("ISO 800"), 2),
            (value("ISO 3200"), 1)
        ]
    );
    assert_eq!(
        library.metadata_counts(Attribute::ShutterSpeed),
        [
            (value("1/3200 sec"), 1),
            (value("1/800 sec"), 2),
            (value("1/160 sec"), 1)
        ]
    );
    assert_eq!(
        library.metadata_counts(Attribute::Aperture),
        [(value("f/1.2"), 2), (value("f/2"), 2)]
    );
    assert_eq!(
        library.metadata_counts(Attribute::Lens).last(),
        Some(&(None, 1))
    );
    choose(&mut library, Attribute::Lens, &[None]);
    assert_eq!(ids_of(&library), [ids[2]]);
    library.filters.metadata.clear();
    // File type from the file; a photo counts under each of its keywords.
    assert_eq!(
        library.metadata_counts(Attribute::FileType),
        [(value("JPEG"), 1), (value("Raw"), 3)]
    );
    assert_eq!(
        library.metadata_counts(Attribute::Keyword),
        [(value("City"), 3), (value("Night"), 2), (None, 1)]
    );
    // All counts each photo once, however many keywords it has.
    assert_eq!(library.metadata_total(Attribute::Keyword), 4);
    choose(&mut library, Attribute::Keyword, &[value("Night"), None]);
    assert_eq!(ids_of(&library), [ids[1], copy, ids[2]]);
    library.filters.metadata.clear();
    choose(&mut library, Attribute::Aperture, &[value("f/2")]);
    choose(
        &mut library,
        Attribute::Iso,
        &[value("ISO 160"), value("ISO 3200")],
    );
    assert_eq!(ids_of(&library), [ids[0], ids[2]]);
    // With the other filters too.
    library.filters.query = "x100".into();
    library.filter();
    assert_eq!(ids_of(&library), [ids[2]]);
    // Cmd+L keeps it but doesn't apply it; Clear clears it.
    library.filters.enabled = false;
    library.filter();
    assert_eq!(ids_of(&library).len(), 4);
    library.filters.clear_bar();
    library.filter();
    assert!(library.filters.metadata.is_empty());
    assert_eq!(ids_of(&library).len(), 4);
    Ok(())
}
#[test]
fn the_metadata_filter_follows_info_saved_later_and_keeps_its_choices() -> Result<()> {
    use super::facets::Attribute;
    use crate::metadata::PhotoInfo;
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF"])?;
    library.wait_for_availability();
    let started = std::time::Instant::now();
    while library.session.reading_photo_info() {
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        library.poll_photo_info();
        std::thread::yield_now();
    }
    let ids = ids_of(&library);
    let value = |v: &str| Some(v.to_string());
    library
        .filters
        .metadata
        .insert(Attribute::Camera, [value("X-T5")].into());
    library.filter();
    assert!(ids_of(&library).is_empty());
    // A chosen value no photo has stays listed, to be unchosen.
    assert_eq!(
        library.metadata_counts(Attribute::Camera),
        [(value("X-T5"), 0), (None, 2)]
    );
    // Info saved once the facets were read: they are read again when the
    // background read is over, and the photos shown follow.
    let x_t5 = PhotoInfo {
        camera: Some("X-T5".into()),
        ..PhotoInfo::default()
    };
    library
        .session
        .catalog_mut_for_tests()
        .fill_photo_info(&[(ids[1], Some(x_t5))])?;
    assert!(library.facets_after_info_saved(true));
    library.filter();
    assert_eq!(ids_of(&library), [ids[1]]);
    // Two keywords of one name, under different parents, are listed apart,
    // as Lightroom's Keyword column lists them.
    library.filters.metadata.clear();
    library.session.catalog_mut_for_tests().add_keywords(
        &[ids[0]],
        &[
            vec!["Places".into(), "Granada".into()],
            vec!["Events".into(), "Granada".into()],
        ],
    )?;
    library.refresh()?;
    library.filter();
    assert_eq!(
        library.metadata_counts(Attribute::Keyword),
        [
            (value("Granada < Events"), 1),
            (value("Granada < Places"), 1),
            (None, 1)
        ]
    );
    // A keyword read from XMP may have a comma in its name: it is one value.
    library.session.catalog_mut_for_tests().add_keywords(
        &[ids[1]],
        &[vec!["Washington, D.C.".into()], vec!["Washington".into()]],
    )?;
    library.refresh()?;
    library.filter();
    assert_eq!(
        library.metadata_counts(Attribute::Keyword),
        [
            (value("Granada < Events"), 1),
            (value("Granada < Places"), 1),
            (value("Washington"), 1),
            (value("Washington, D.C."), 1),
        ]
    );
    library
        .filters
        .metadata
        .insert(Attribute::Keyword, [value("Washington, D.C.")].into());
    library.filter();
    assert_eq!(ids_of(&library), [ids[1]]);
    Ok(())
}
#[test]
fn the_metadata_filter_and_strip_come_back_with_the_layout() -> Result<()> {
    use super::facets::Attribute;
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF"])?;
    let value = |v: &str| Some(v.to_string());
    library
        .filters
        .metadata
        .insert(Attribute::Camera, [value("X-T5"), None].into());
    library
        .filters
        .metadata
        .insert(Attribute::Keyword, [value("Washington, D.C.")].into());
    library.ui.metadata_bar.open = true;
    library.ui.metadata_bar.set_column(1, Attribute::Iso);
    // A Library read again, as after a folder sync, or at the next launch.
    let saved: crate::app::preferences::session::LibraryLayout =
        serde_json::from_str(&serde_json::to_string(&library.layout())?)?;
    let (_other, mut restored) = library_of(&["a.RAF", "b.RAF"])?;
    restored.apply_layout(&saved);
    assert_eq!(restored.filters.metadata, library.filters.metadata);
    assert!(restored.ui.metadata_bar.open);
    assert_eq!(
        restored.ui.metadata_bar.columns(),
        [
            Attribute::Camera,
            Attribute::Iso,
            Attribute::FocalLength,
            Attribute::Keyword
        ]
    );
    // A layout from before the filter, or naming an attribute this version
    // doesn't know, keeps the default columns and chooses nothing.
    let old: crate::app::preferences::session::LibraryLayout = serde_json::from_str(
        r#"{"metadata": {"location": ["Kraków"]}, "metadata_columns": ["camera", "location"]}"#,
    )?;
    restored.apply_layout(&old);
    assert!(restored.filters.metadata.is_empty());
    assert!(!restored.ui.metadata_bar.open);
    assert_eq!(
        restored.ui.metadata_bar.columns(),
        super::metadata_bar::MetadataBar::default().columns()
    );
    Ok(())
}
#[test]
fn the_search_finds_camera_and_lens() -> Result<()> {
    use crate::metadata::PhotoInfo;
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF"])?;
    library.wait_for_availability();
    let started = std::time::Instant::now();
    while library.session.reading_photo_info() {
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        library.poll_photo_info();
        std::thread::yield_now();
    }
    let ids = ids_of(&library);
    library.session.catalog_mut_for_tests().fill_photo_info(&[(
        ids[1],
        Some(PhotoInfo {
            camera: Some("ILCE-7M4".into()),
            lens: Some("FE 35mm F1.4 GM".into()),
            ..PhotoInfo::default()
        }),
    )])?;
    library.refresh()?;
    library.filters.query = "ilce".into();
    library.filter();
    assert_eq!(ids_of(&library), [ids[1]]);
    library.filters.query = "35mm f1.4".into();
    library.filter();
    assert_eq!(ids_of(&library), [ids[1]]);
    Ok(())
}
/// Lightroom's Edit attribute: Edited shows the photos with a saved edit and
/// Unedited the others. An edit written as Develop's autosave writes it
/// counts once the view filters again, and Clear resets it.
#[test]
fn the_edit_attribute_shows_edited_or_unedited_photos() -> Result<()> {
    use super::filter::EditStatus;
    fn save(library: &mut Library, id: PhotoId) -> Result<()> {
        let path = library.photo(id).unwrap().path.clone();
        library.session.save_edit(
            id,
            &path,
            &crate::storage::Identity::read(&path)?,
            &Default::default(),
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )
    }
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF"])?;
    let ids = ids_of(&library);
    save(&mut library, ids[0])?;
    library.reload()?;
    library.filters.edit = EditStatus::Edited;
    library.filter();
    assert_eq!(ids_of(&library), [ids[0]]);
    library.filters.edit = EditStatus::Unedited;
    library.filter();
    assert_eq!(ids_of(&library), [ids[1], ids[2]]);
    // An edit written as autosave writes it: no filtering until the Library
    // reads it, so none takes the photo out from under Develop.
    save(&mut library, ids[1])?;
    library.edits_written(&[ids[1]]);
    library.filter();
    assert_eq!(ids_of(&library), [ids[1], ids[2]]);
    assert!(library.read_edits());
    library.filter();
    assert_eq!(ids_of(&library), [ids[2]]);
    assert!(!library.read_edits());
    assert!(library.filters.bar_set());
    library.filters.clear_bar();
    assert_eq!(library.filters.edit, EditStatus::All);
    Ok(())
}
/// What the Library reads of edits saved: only a change filters again, a
/// failed read is kept for the next draw, a reload reads it all.
#[test]
fn saved_edits_filter_again_only_once_read_and_changed() -> Result<()> {
    use super::filter::EditStatus;
    fn save(library: &mut Library, id: PhotoId) -> Result<()> {
        let path = library.photo(id).unwrap().path.clone();
        library.session.save_edit(
            id,
            &path,
            &crate::storage::Identity::read(&path)?,
            &Default::default(),
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )
    }
    fn sql(library: &mut Library, statement: &str) -> Result<()> {
        library
            .session
            .catalog_mut_for_tests()
            .db_for_tests()
            .execute_batch(statement)?;
        Ok(())
    }
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF"])?;
    let ids = ids_of(&library);
    library.filters.edit = EditStatus::Unedited;
    library.filter();
    // Read Metadata reads the photos again, whether they are edited only
    // when the Library is drawn.
    save(&mut library, ids[0])?;
    library.session.refresh_photos(&[ids[0]])?;
    library.filter();
    assert_eq!(ids_of(&library), ids);
    // That read fails: shown once, not again each draw once dismissed, and
    // read again at the next draw.
    sql(&mut library, "ALTER TABLE photos RENAME TO photos_away")?;
    let before = library.messages.entry_count();
    assert!(!library.read_edits());
    assert_eq!(library.messages.entry_count(), before + 1);
    library.messages.dismiss(|_| true);
    assert!(!library.read_edits());
    assert_eq!(library.messages.entry_count(), 0);
    sql(&mut library, "ALTER TABLE photos_away RENAME TO photos")?;
    assert!(library.read_edits());
    library.filter();
    assert_eq!(ids_of(&library), [ids[1], ids[2]]);
    // Saved again, still edited: nothing to filter.
    save(&mut library, ids[0])?;
    library.edits_written(&[ids[0]]);
    assert!(!library.read_edits());
    // Filters off: nothing to filter either.
    save(&mut library, ids[1])?;
    library.edits_written(&[ids[1]]);
    library.filters.enabled = false;
    assert!(!library.read_edits());
    library.filters.enabled = true;
    library.filter();
    assert_eq!(ids_of(&library), [ids[2]]);
    // A reload reads whether each is edited with the rest.
    save(&mut library, ids[2])?;
    library.edits_written(&[ids[2]]);
    library.reload()?;
    assert!(!library.read_edits());
    library.filter();
    assert!(ids_of(&library).is_empty());
    Ok(())
}
/// The filter bar with Edit set to Unedited, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]): wide, with the captions, and narrow, without.
#[test]
fn shots_of_the_filter_bar_s_edit_attribute() -> Result<()> {
    for (name, width) in [("filter-bar-edit", 1100.), ("filter-bar-edit-narrow", 600.)] {
        let (_directory, mut library) = library_of(&["a.RAF", "b.RAF"])?;
        library.filters.edit = super::filter::EditStatus::Unedited;
        library.filter();
        crate::app::ui::shots::shot(
            name,
            egui::vec2(width, 80.),
            move |e, _| e.set_library(library),
            |e, ctx| {
                let mut ui = egui::Ui::new(
                    ctx.clone(),
                    egui::Id::new("filter-bar-shot"),
                    egui::UiBuilder::new()
                        .layer_id(egui::LayerId::background())
                        .max_rect(ctx.content_rect()),
                );
                egui::CentralPanel::default().show(&mut ui, |ui| {
                    e.library_host().unwrap().filter_bar(ui);
                });
            },
        );
    }
    Ok(())
}
#[test]
fn attribute_filters_match_lightroom() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let ids = ids_of(&library);
    library
        .session
        .catalog_mut_for_tests()
        .set_metadata(ids[0], 3, 1, "Red")?;
    library
        .session
        .catalog_mut_for_tests()
        .set_metadata(ids[1], 5, 0, "")?;
    library
        .session
        .catalog_mut_for_tests()
        .set_metadata(ids[2], 0, -1, "Client")?;
    library
        .session
        .catalog_mut_for_tests()
        .set_metadata(ids[3], 1, 0, "Blue")?;
    library.refresh()?;
    library.wait_for_availability();
    let copy = library.create_virtual_copy(ids[1])?.value;
    library.filter();
    // Flags combine: everything but rejects.
    library.filters.flags = [1, 0].into();
    library.filter();
    assert_eq!(ids_of(&library), [ids[0], ids[1], copy, ids[3]]);
    library.filters.flags.clear();
    // The rating compares with ≥, ≤ or =; Unrated is = 0.
    library.filters.rating = Some(3);
    library.filters.rating_op = RatingOp::AtMost;
    library.filter();
    assert_eq!(ids_of(&library), [ids[0], ids[2], ids[3]]);
    library.filters.rating_op = RatingOp::Exactly;
    library.filter();
    assert_eq!(ids_of(&library), [ids[0]]);
    library.filters.rating = Some(0);
    library.filter();
    assert_eq!(ids_of(&library), [ids[2]]);
    library.filters.rating = None;
    // Labels combine, with No label and Other for custom labels.
    library.filters.labels = [Label::Color("Red".into()), Label::Other].into();
    library.filter();
    assert_eq!(ids_of(&library), [ids[0], ids[2]]);
    library.filters.labels = [Label::None].into();
    library.filter();
    assert_eq!(ids_of(&library), [ids[1], copy]);
    library.filters.labels.clear();
    // Masters or virtual copies.
    library.filters.kind = Kind::Copies;
    library.filter();
    assert_eq!(ids_of(&library), [copy]);
    library.filters.kind = Kind::Masters;
    library.filter();
    assert_eq!(ids_of(&library).len(), 4);
    // Cmd+L turns the bar off and on without losing it; Clear resets it.
    library.toggle_filters();
    assert!(!library.filters.enabled && library.filters.bar_set());
    assert_eq!(ids_of(&library).len(), 5);
    // Revealing a photo keeps filters that are off: they hide nothing.
    library.filters.collection = Some(crate::catalog::CollectionId(999));
    library.filter();
    library.show(ids[0]);
    assert_eq!(library.filters.collection, None);
    assert_eq!(library.filters.kind, Kind::Masters);
    library.toggle_filters();
    assert_eq!(ids_of(&library).len(), 4);
    library.filters.clear_bar();
    assert!(library.filters.enabled && !library.filters.bar_set());
    Ok(())
}
#[test]
fn restore_source_scopes_to_the_folder_and_its_subfolders() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path().join("photos");
    for sub in ["", "trip", "trip/day2", "other"] {
        let folder = root.join(sub);
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join("image.RAF"), b"synthetic raw")?;
    }
    let path = directory.path().join("sources.rawmakase");
    Catalog::create(&path)?.add_folder(&root)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    assert_eq!(library.visible.len(), 4);
    let root_id = library.session.roots()[0].0;
    let in_day2 = library
        .session
        .photos()
        .iter()
        .find(|p| p.path.ends_with("day2/image.RAF"))
        .unwrap()
        .id;
    let key = format!("root:{root_id}/trip");
    library.restore_source(&key, Some(in_day2));
    assert_eq!(library.source_key(), key);
    assert_eq!(library.visible.len(), 2);
    assert_eq!(library.selected(), Some(in_day2));
    assert!(library.expanded.contains(&format!("root:{root_id}")));
    assert!(library.expanded.contains(&key));
    assert_eq!(library.source_name(), "trip");
    // A folder that is not in the catalog leaves the scope as it was.
    library.restore_source("root:999/elsewhere", None);
    assert_eq!(library.source_key(), key);
    assert_eq!(library.visible.len(), 2);
    library.restore_source("", None);
    assert_eq!(library.visible.len(), 2);
    Ok(())
}
#[test]
fn thumbnail_requests_are_not_repeated_while_pending_or_failed() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    let ctx = egui::Context::default();
    let (tx, rx) = std::sync::mpsc::sync_channel(8);
    library.cache.thumb_tx = tx;
    let path = library.session.photos()[0].path.clone();
    library.cache.request_thumbnail_in(PreviewSlot::Grid, &path);
    library.cache.request_thumbnail_in(PreviewSlot::Grid, &path);
    assert_eq!(rx.try_iter().count(), 1);
    assert!(library.cache.pending.contains(&path));
    library.cache.pending.remove(&path);
    library.cache.failed.insert(path.clone());
    library.cache.request_thumbnail_in(PreviewSlot::Grid, &path);
    assert_eq!(rx.try_iter().count(), 0);
    library.cache.failed.clear();
    library
        .cache
        .insert_thumb(path.clone(), &image::RgbImage::new(2, 2));
    library.cache.request_thumbnail_in(PreviewSlot::Grid, &path);
    library.sync_textures(&ctx);
    assert_eq!(rx.try_iter().count(), 0);
    assert!(library.texture(&library.session.photos()[0]).is_some());
    Ok(())
}
/// A file saved again by another program (Edit In) keeps its thumbnail shown
/// while the new one is made: the cell never goes blank waiting for a slow
/// decode. It is asked for once, and not again once it has come.
#[test]
fn a_rewritten_files_thumbnail_stays_until_the_new_one_comes() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    let ctx = egui::Context::default();
    let (tx, rx) = std::sync::mpsc::sync_channel(8);
    library.cache.thumb_tx = tx;
    let photo = library.session.photos()[0].clone();
    library
        .cache
        .insert_thumb(photo.path.clone(), &image::RgbImage::new(2, 2));
    library.sync_textures(&ctx);
    library.file_rewritten(&photo.path);
    assert!(library.texture(&photo).is_some(), "the old one stays shown");
    library
        .cache
        .request_thumbnail_in(PreviewSlot::Grid, &photo.path);
    library
        .cache
        .request_thumbnail_in(PreviewSlot::Grid, &photo.path);
    assert_eq!(rx.try_iter().count(), 1, "asked for again, once");
    // The new one comes from the worker: shown, and not asked for again.
    let (results, rx_results) = std::sync::mpsc::sync_channel(1);
    library.cache.thumb_rx = rx_results;
    results.send(super::previews::PreviewResult::new(
        photo.path.clone(),
        Some(image::RgbImage::new(3, 3)),
    ))?;
    library.cache.poll();
    library.sync_textures(&ctx);
    library
        .cache
        .request_thumbnail_in(PreviewSlot::Grid, &photo.path);
    assert_eq!(rx.try_iter().count(), 0);
    assert!(library.texture(&photo).is_some());
    Ok(())
}
/// A thumbnail asked for before the file was saved again, still out when it
/// was, is of the version before: what it brings is dropped, and the new one
/// asked for.
#[test]
fn a_thumbnail_asked_for_before_a_save_is_dropped() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    let ctx = egui::Context::default();
    let (tx, rx) = std::sync::mpsc::sync_channel(8);
    library.cache.thumb_tx = tx;
    let photo = library.session.photos()[0].clone();
    library
        .cache
        .insert_thumb(photo.path.clone(), &image::RgbImage::new(2, 2));
    library.sync_textures(&ctx);
    let old = library.texture(&photo).unwrap().id();
    // A request out (the cache's, for another monitor profile, say) when the save comes.
    library.cache.pending.insert(photo.path.clone());
    library.file_rewritten(&photo.path);
    let (results, rx_results) = std::sync::mpsc::sync_channel(2);
    library.cache.thumb_rx = rx_results;
    let result = |size| {
        super::previews::PreviewResult::new(
            photo.path.clone(),
            Some(image::RgbImage::new(size, size)),
        )
    };
    results.send(result(3))?;
    library.cache.poll();
    library.sync_textures(&ctx);
    assert_eq!(
        library.texture(&photo).unwrap().id(),
        old,
        "the old one kept"
    );
    library
        .cache
        .request_thumbnail_in(PreviewSlot::Grid, &photo.path);
    assert_eq!(rx.try_iter().count(), 1, "asked for again");
    results.send(result(4))?;
    library.cache.poll();
    library.sync_textures(&ctx);
    assert_ne!(
        library.texture(&photo).unwrap().id(),
        old,
        "the new one shown"
    );
    Ok(())
}
/// The views publish what they showed last frame before asking for this
/// frame's thumbnails: one shown for the first time is made, not skipped by
/// a worker that takes it before the next frame publishes it.
#[test]
fn a_thumbnail_asked_for_in_its_first_frame_is_not_skipped() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    let path = library.session.photos()[0].path.clone();
    library.cache.clear_slot(PreviewSlot::Grid);
    library.cache.begin_slot(PreviewSlot::Grid);
    library.cache.request_thumbnail_in(PreviewSlot::Grid, &path);
    let result = library
        .cache
        .thumb_rx
        .recv_timeout(std::time::Duration::from_secs(5))?;
    assert_eq!(result.path, path);
    assert!(!result.skipped);
    Ok(())
}
/// A thumbnail queued, not shown for a frame and shown again while still
/// queued is made, not skipped as not shown in the frame between.
#[test]
fn a_queued_thumbnail_shown_again_is_not_skipped() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    let path = library.session.photos()[0].path.clone();
    let (tx, rx) = std::sync::mpsc::sync_channel(8);
    library.cache.thumb_tx = tx;
    library.cache.begin_slot(PreviewSlot::Grid);
    library.cache.request_thumbnail_in(PreviewSlot::Grid, &path);
    library.cache.commit_slot(PreviewSlot::Grid, 0);
    assert_eq!(rx.try_iter().count(), 1);
    // A frame without it, then one with it again.
    library.cache.clear_slot(PreviewSlot::Grid);
    library.cache.begin_slot(PreviewSlot::Grid);
    library.cache.request_thumbnail_in(PreviewSlot::Grid, &path);
    let shown = library.cache.thumb_shown.lock().unwrap();
    assert!(shown.as_ref().is_some_and(|shown| shown.contains(&path)));
    Ok(())
}
/// A thumbnail skipped because it was no longer shown isn't failed: shown
/// again, it is asked for again.
#[test]
fn a_skipped_thumbnail_is_asked_for_again() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    let (tx, rx) = std::sync::mpsc::sync_channel(8);
    library.cache.thumb_tx = tx;
    let (result_tx, result_rx) = std::sync::mpsc::sync_channel(8);
    library.cache.thumb_rx = result_rx;
    let path = library.session.photos()[0].path.clone();
    library.cache.request_thumbnail_in(PreviewSlot::Grid, &path);
    assert_eq!(rx.try_iter().count(), 1);
    let mut skipped = previews::PreviewResult::new(path.clone(), None);
    skipped.skipped = true;
    result_tx.try_send(skipped)?;
    library.cache.poll();
    assert!(!library.cache.pending.contains(&path));
    assert!(!library.cache.failed.contains(&path));
    library.cache.request_thumbnail_in(PreviewSlot::Grid, &path);
    assert_eq!(rx.try_iter().count(), 1);
    Ok(())
}
#[test]
fn preview_textures_keep_the_newest_192() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    let image = image::RgbImage::new(2, 2);
    for n in 0..193 {
        library
            .cache
            .insert_thumb(PathBuf::from(format!("{n}.RAF")), &image);
        library.cache.edited_requested.insert(PhotoId(n), 1);
        library.cache.insert_edited(PhotoId(n), &image);
    }
    assert_eq!(library.cache.thumbs().len(), 192);
    assert!(!library.cache.thumbs().contains_key(&PathBuf::from("0.RAF")));
    assert!(
        library
            .cache
            .thumbs()
            .contains_key(&PathBuf::from("192.RAF"))
    );
    assert_eq!(library.cache.edited().len(), 192);
    assert!(!library.has_edited_thumbnail(PhotoId(0)));
    assert!(!library.cache.edited_requested.contains_key(&PhotoId(0)));
    assert!(library.has_edited_thumbnail(PhotoId(192)));
    // Replacing a texture does not count as a new one.
    library.cache.insert_thumb(PathBuf::from("192.RAF"), &image);
    assert_eq!(library.cache.thumb_order.len(), 192);
    Ok(())
}
/// Every thumbnail shown in one frame stays: a grid of more than 192 cells (a
/// wide screen with small thumbnails, the filmstrip below) dropped thumbnails
/// still shown for the ones it had just asked for, and asked for them again,
/// flickering. Once fewer are shown, the usual number is kept.
#[test]
fn preview_textures_keep_every_one_shown_in_a_frame() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    let image = image::RgbImage::new(2, 2);
    library.cache.set_slot_demand(
        PreviewSlot::Grid,
        SlotDemand {
            photos: (0..300).map(PhotoId).collect(),
            ..Default::default()
        },
    );
    for n in 0..300 {
        library
            .cache
            .insert_thumb(PathBuf::from(format!("{n}.RAF")), &image);
        library.cache.edited_requested.insert(PhotoId(n), 1);
        library.cache.insert_edited(PhotoId(n), &image);
    }
    assert_eq!(library.cache.thumbs().len(), 300);
    assert_eq!(library.cache.edited().len(), 300);
    // A frame showing a few: the oldest go again, down to 192.
    library.cache.set_slot_demand(
        PreviewSlot::Grid,
        SlotDemand {
            photos: HashSet::from([PhotoId(0)]),
            ..Default::default()
        },
    );
    library.cache.insert_thumb(PathBuf::from("300.RAF"), &image);
    assert_eq!(library.cache.thumbs().len(), 192);
    assert!(
        library
            .cache
            .thumbs()
            .contains_key(&PathBuf::from("300.RAF"))
    );
    Ok(())
}
/// A grid of more cells than [`KEPT`] scrolled down a row and back up: the
/// thumbnails coming back push out ones not shown, never ones still shown,
/// which would be asked for again and push out the next row, and so on.
#[test]
fn preview_textures_keep_the_ones_shown_when_scrolling_back() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    let image = image::RgbImage::new(2, 2);
    let path = |n: usize| PathBuf::from(format!("{n}.RAF"));
    // 27 columns and 8 rows shown: rows `first` to `first + 7`.
    let show = |library: &mut Library, first: usize| {
        let mut demand = SlotDemand::default();
        for n in first * 27..(first + 8) * 27 {
            demand.photos.insert(PhotoId(n as _));
            demand.files.insert(path(n));
        }
        library.cache.set_slot_demand(PreviewSlot::Grid, demand);
        // Only those not already kept were asked for, and come back.
        let missing: Vec<usize> = (first * 27..(first + 8) * 27)
            .filter(|&n| !library.cache.thumbs().contains_key(&path(n)))
            .collect();
        for n in missing {
            library.cache.insert_thumb(path(n), &image);
        }
        let missing: Vec<usize> = (first * 27..(first + 8) * 27)
            .filter(|&n| !library.cache.edited().contains_key(&PhotoId(n as _)))
            .collect();
        for n in missing {
            library.cache.edited_requested.insert(PhotoId(n as _), 1);
            library.cache.insert_edited(PhotoId(n as _), &image);
        }
    };
    show(&mut library, 0);
    show(&mut library, 1);
    show(&mut library, 0);
    for n in 0..8 * 27 {
        assert!(library.cache.thumbs().contains_key(&path(n)), "{n} dropped");
        assert!(
            library.cache.edited().contains_key(&PhotoId(n as _)),
            "edited {n} dropped"
        );
    }
    Ok(())
}
/// A thumbnail that comes back after its cell has scrolled out, when every
/// texture kept is shown, is the one dropped, not one shown.
#[test]
fn a_thumbnail_back_after_its_cell_left_drops_none_shown() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    let image = image::RgbImage::new(2, 2);
    let path = |n: usize| PathBuf::from(format!("{n}.RAF"));
    let show = |library: &mut Library| {
        let mut demand = SlotDemand::default();
        for n in 0..216 {
            demand.photos.insert(PhotoId(n as _));
            demand.files.insert(path(n));
        }
        library.cache.set_slot_demand(PreviewSlot::Grid, demand);
    };
    show(&mut library);
    for n in 0..216 {
        library.cache.insert_thumb(path(n), &image);
    }
    show(&mut library);
    // Asked for while scrolled down a row, back once scrolled up again.
    library.cache.insert_thumb(path(216), &image);
    for n in 0..216 {
        assert!(library.cache.thumbs().contains_key(&path(n)), "{n} dropped");
    }
    assert!(!library.cache.thumbs().contains_key(&path(216)));
    library.cache.edited_requested.insert(PhotoId(216), 1);
    for n in 0..216 {
        library.cache.edited_requested.insert(PhotoId(n as _), 1);
        library.cache.insert_edited(PhotoId(n as _), &image);
    }
    library.cache.insert_edited(PhotoId(216), &image);
    assert_eq!(library.cache.edited().len(), 216);
    assert!(!library.cache.edited().contains_key(&PhotoId(216)));
    // Not kept, so asked for again once shown.
    assert!(library.cache.edited_ticket(PhotoId(216)).is_none());
    Ok(())
}
/// Develop's render is kept for the file it was rendered from: the store
/// carries that file's stamp, and a render of a file not known is shown, not
/// cached.
#[test]
fn an_edited_preview_from_develop_is_kept_for_the_file_it_was_rendered_from() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    let photo = library.session.photos()[0].clone();
    let (job_tx, jobs) = previews::EditQueue::detached();
    library.cache.edit_tx = job_tx;
    library.update_edited(
        photo.id,
        None,
        super::PreviewAi::Off,
        image::RgbImage::new(4, 4),
        &Default::default(),
    );
    assert!(library.has_edited_thumbnail(photo.id));
    assert!(jobs.try_recv().is_none(), "nothing to check it against");
    let rendered = crate::storage::Identity::read(&photo.path)?;
    std::fs::write(&photo.path, b"replaced since")?;
    library.update_edited(
        photo.id,
        Some(super::RenderedFrom::Original(&rendered)),
        super::PreviewAi::Off,
        image::RgbImage::new(4, 4),
        &Default::default(),
    );
    match jobs.try_recv() {
        Some(previews::EditJob::Store { stamp, .. }) => assert_eq!(stamp, rendered.stamp()),
        _ => panic!("not a store"),
    }
    Ok(())
}
/// Develop's render of a photo opened from its editable preview is kept under
/// the copy's file and stamp; the Library asks for an offline photo's edited
/// preview under its up-to-date copy too, and for an online one under its
/// original alone (docs/editable-previews.md, Caches).
#[test]
fn renders_from_an_editable_preview_are_kept_and_looked_up_under_the_copy() -> Result<()> {
    let (directory, mut library) = library_of(&["a.RAF", "b.RAF"])?;
    let ctx = egui::Context::default();
    let [a, b] = [0, 1].map(|i| library.session.photos()[i].clone());
    let folder = library.session.catalog().editable_previews_folder();
    std::fs::create_dir_all(&folder)?;
    let mut copies = Vec::new();
    for photo in [&a, &b] {
        let identity = crate::storage::Identity::read(&photo.path)?;
        let file = crate::catalog::editable_preview_file_name(photo.id, &identity);
        std::fs::write(folder.join(&file), b"a copy")?;
        library
            .session
            .catalog_mut_for_tests()
            .record_editable_preview(photo.id, &identity)?;
        copies.push(folder.join(&file));
    }
    // a offline, b online, as the Library finds them when it opens.
    std::fs::remove_file(&a.path)?;
    drop(library);
    let mut library = Library::load(&directory.path().join("library.rawmakase"), ctx)?;
    library.wait_for_availability();
    let (job_tx, jobs) = previews::EditQueue::detached();
    library.cache.edit_tx = job_tx;
    let copy = crate::storage::Identity::read(&copies[0])?;
    library.update_edited(
        a.id,
        Some(super::RenderedFrom::Copy(&copies[0], &copy)),
        super::PreviewAi::Off,
        image::RgbImage::new(4, 4),
        &Default::default(),
    );
    match jobs.try_recv() {
        Some(previews::EditJob::Store { path, stamp, .. }) => {
            assert_eq!(path, copies[0]);
            assert_eq!(stamp, copy.stamp());
        }
        _ => panic!("not a store"),
    }
    let edit = || Some(EditSource::saved(Default::default()));
    library.cache.edited_requested.clear();
    for photo in [&a, &b] {
        library
            .cache
            .request_edited_in(PreviewSlot::Grid, photo, edit);
    }
    let looked: Vec<_> = std::iter::from_fn(|| jobs.try_recv())
        .filter_map(|job| match job {
            previews::EditJob::Render { id, path, copy, .. } => Some((id, path, copy)),
            _ => None,
        })
        .collect();
    assert_eq!(
        looked,
        vec![
            (a.id, a.path, Some(copies[0].clone())),
            (b.id, b.path, None),
        ]
    );
    Ok(())
}
/// A photo whose original comes back after its thumbnail was asked for from
/// its editable preview is asked for again from the original, with nothing
/// else clearing the request, and the earlier request's result is no longer
/// the latest, so it is dropped.
#[test]
fn a_photo_back_online_is_asked_for_again_from_its_original() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    let a = library.session.photos()[0].clone();
    let (job_tx, jobs) = previews::EditQueue::detached();
    library.cache.edit_tx = job_tx;
    let edit = || Some(EditSource::saved(Default::default()));
    let copy = std::path::PathBuf::from("copy.dng");
    library
        .cache
        .set_copies(std::collections::HashMap::from([(a.id, copy.clone())]));
    library.cache.request_edited_in(PreviewSlot::Grid, &a, edit);
    let offline = library.cache.edited_ticket(a.id).expect("asked for");
    match jobs.try_recv() {
        Some(previews::EditJob::Render { copy: found, .. }) => assert_eq!(found, Some(copy)),
        _ => panic!("not a render"),
    }
    // The original is back: the Library finds no copy to look under.
    library.cache.set_copies(std::collections::HashMap::new());
    library.cache.request_edited_in(PreviewSlot::Grid, &a, edit);
    match jobs.try_recv() {
        Some(previews::EditJob::Render { ticket, copy, .. }) => {
            assert_eq!(copy, None);
            assert_ne!(ticket, offline);
        }
        _ => panic!("not asked for again"),
    }
    Ok(())
}
/// A photo shown without AI Denoise's result is asked for again once one is
/// stored for its file, whichever job made it, so the Library can show it.
#[test]
fn a_stored_ai_denoise_result_asks_for_the_photos_preview_again() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF"])?;
    let sent = library.detach_edited_previews();
    let [a, b] = [0, 1].map(|i| library.session.photos()[i].clone());
    let requests = |library: &mut super::Library| {
        for photo in [&a, &b] {
            library
                .cache
                .request_edited_in(PreviewSlot::Grid, photo, || {
                    Some(EditSource::saved(Default::default()))
                });
        }
        std::iter::from_fn(|| sent.try_recv()).count()
    };
    assert_eq!(requests(&mut library), 2);
    assert_eq!(requests(&mut library), 0, "asked once");
    library.ai_result_stored(&a.path);
    assert_eq!(requests(&mut library), 1, "a's asked again, b's not");
    Ok(())
}
#[test]
fn an_edited_preview_from_develop_outranks_renders_in_flight() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    let id = library.session.photos()[0].id;
    let (job_tx, jobs) = previews::EditQueue::detached();
    let (result_tx, results) = std::sync::mpsc::channel();
    let (thumb_tx, _thumbs) = std::sync::mpsc::sync_channel(8);
    library.cache.edit_tx = job_tx;
    library.cache.edit_rx = results;
    library.cache.thumb_tx = thumb_tx;
    // A photo without an edit asks the catalog once and sends nothing.
    let photo = library.session.photos()[0].clone();
    library.request_previews_in(PreviewSlot::Grid, &photo);
    library.request_previews_in(PreviewSlot::Grid, &photo);
    assert!(jobs.try_recv().is_none());
    assert_eq!(library.cache.edits_pending, 0);
    let first = library.cache.edited_requested[&id];
    // Develop's render arrives: it is shown, kept, and outranks `first`.
    let rendered = crate::storage::Identity::read(&photo.path)?;
    library.update_edited(
        id,
        Some(super::RenderedFrom::Original(&rendered)),
        super::PreviewAi::Off,
        image::RgbImage::new(4, 4),
        &Default::default(),
    );
    assert!(library.has_edited_thumbnail(id));
    assert!(matches!(
        jobs.try_recv(),
        Some(previews::EditJob::Store { .. })
    ));
    let newest = library.cache.edited_requested[&id];
    assert!(newest > first);
    // Keeping the current render through an import must also keep its ticket:
    // an older skipped completion still cannot remove it.
    library.set_defaults_preserving(Default::default(), Some(id));
    library.cache.edits_pending = 1;
    result_tx.send(previews::EditResult::Skipped(id, first))?;
    library.poll_previews();
    assert_eq!(library.cache.edited_requested.get(&id), Some(&newest));
    assert_eq!(library.cache.edits_pending, 0);
    // A cache error is reported without touching the previews.
    result_tx.send(previews::EditResult::CacheError("disk full".into()))?;
    library.poll_previews();
    assert!(library.preview_progress_active());
    assert!(library.has_edited_thumbnail(id));
    Ok(())
}
#[test]
fn collections_panel_shows_imported_collections_and_filters_through_them() -> Result<()> {
    let (directory, library) = library_of(&["a.RAF", "b.RAF", "c.RAF"])?;
    let crate::catalog::CatalogLocation::File(path) = library.session.catalog().location().clone();
    let ids: Vec<PhotoId> = library.session.photos().iter().map(|p| p.id).collect();
    drop(library);
    {
        let db = rusqlite::Connection::open(&path)?;
        db.execute_batch(
            "INSERT INTO collections VALUES
                (2,'quick collection',NULL,'com.adobe.ag.library.collection'),
                (3,'Smart Collections',NULL,'com.adobe.ag.library.group'),
                (4,'Five Stars',3,'com.adobe.ag.library.smart_collection'),
                (5,'Unsaved Print',NULL,'com.adobe.ag.print.unsaved'),
                (10,'Trips',NULL,'com.adobe.ag.library.group'),
                (11,'Japan',10,'com.adobe.ag.library.collection'),
                (12,'Alps',10,'com.adobe.ag.library.collection'),
                (13,'Empty set',NULL,'com.adobe.ag.library.group'),
                (14,'Archive',NULL,'com.adobe.ag.library.collection');",
        )?;
        for photo in &ids[..2] {
            db.execute("INSERT INTO collection_photos VALUES(11,?,NULL)", [photo.0])?;
            db.execute("INSERT INTO collection_photos VALUES(2,?,NULL)", [photo.0])?;
        }
    }
    let mut library = Library::load(&path, egui::Context::default())?;
    let tree = collections::tree(
        library.session.collections(),
        library.session.collection_photos(),
        &Default::default(),
        None,
    );
    // Sets first, then collections, by name; system ones hidden. A smart
    // collection shows (issue 998), being worked out until its members are
    // known.
    let names: Vec<_> = tree.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(
        names,
        ["Empty set", "Smart Collections", "Trips", "Archive"]
    );
    assert_eq!(
        tree[1].children[0].smart,
        Some(collections::SmartCount::Pending)
    );
    let trips: Vec<_> = tree[2]
        .children
        .iter()
        .map(|n| (n.name.as_str(), n.count))
        .collect();
    assert_eq!(trips, [("Alps", 0), ("Japan", 2)]);

    library.select_collection(crate::catalog::CollectionId(11));
    assert_eq!(library.visible.len(), 2);
    assert_eq!(library.source_name(), "Japan");
    assert_eq!(library.source_key(), "collection:11");
    // The filter bar still applies inside a collection.
    library
        .session
        .catalog_mut_for_tests()
        .set_metadata(ids[0], 0, 1, "")?;
    library.reload()?;
    library.filters.flags = [1].into();
    library.filter();
    assert_eq!(library.visible.len(), 1);
    library.filters.flags.clear();
    library.filter();

    // A saved collection comes back with the session; an unknown one doesn't.
    let mut restored = Library::load(&path, egui::Context::default())?;
    restored.restore_source("collection:11", Some(ids[1]));
    assert_eq!(restored.visible.len(), 2);
    assert_eq!(restored.selected(), Some(ids[1]));
    let mut other = Library::load(&path, egui::Context::default())?;
    other.restore_source("collection:5", None);
    assert_eq!(other.filters.collection, None);
    assert_eq!(other.visible.len(), 3);

    // Choosing a folder clears the collection.
    let root = library.session.roots()[0].0;
    library.restore_source(&format!("root:{root}"), None);
    assert_eq!(library.filters.collection, None);
    assert_eq!(library.visible.len(), 3);
    drop(directory);
    Ok(())
}
#[test]
fn capture_times_are_read_in_the_background_and_resort_in_place() -> Result<()> {
    use crate::export::exif::dated_file;
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    // File names sort the other way round from capture times.
    std::fs::write(
        folder.join("a.tif"),
        dated_file(false, "2024:03:02 10:00:02", ""),
    )?;
    std::fs::write(
        folder.join("b.jpg"),
        dated_file(true, "2024:03:02 10:00:01", "9"),
    )?;
    std::fs::write(
        folder.join("c.jpg"),
        dated_file(true, "2024:03:02 10:00:01", "1"),
    )?;
    std::fs::write(folder.join("z.ARW"), b"synthetic raw")?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    assert_eq!(
        visible_names(&library),
        ["a.tif", "b.jpg", "c.jpg", "z.ARW"]
    );
    let a = library.session.photos()[0].id;
    library.select(Some(a));
    library.wait_for_availability();
    let started = std::time::Instant::now();
    while library.session.reading_capture_times() {
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        library.poll_capture_times();
        std::thread::yield_now();
    }
    // The undated file sorts first, and subseconds order the same second.
    assert_eq!(
        visible_names(&library),
        ["z.ARW", "c.jpg", "b.jpg", "a.tif"]
    );
    assert_eq!(
        library.session.photos()[1].captured,
        "2024-03-02T10:00:01.100"
    );
    // The selection stays, and the grid follows it from where it was.
    assert_eq!(library.selected(), Some(a));
    assert_eq!(library.keep_in_place, Some((a, 0)));
    // Saved in the catalog; the undated file isn't read again this session.
    let reopened = Library::load(&path, egui::Context::default())?;
    assert_eq!(
        visible_names(&reopened),
        ["z.ARW", "c.jpg", "b.jpg", "a.tif"]
    );
    library.start_capture_times();
    assert!(!library.session.reading_capture_times());
    Ok(())
}
fn ids_of(library: &Library) -> Vec<PhotoId> {
    library
        .visible
        .iter()
        .map(|i| library.session.photos()[*i].id)
        .collect()
}
fn selected_names(library: &Library) -> Vec<&str> {
    library
        .selected_ids()
        .into_iter()
        .map(|id| library.photo(id).unwrap().filename.as_str())
        .collect()
}
#[test]
fn clicks_select_like_lightroom_grid() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF", "e.RAF"])?;
    let [a, b, c, d, e] = ids_of(&library)[..] else {
        unreachable!()
    };
    let none = egui::Modifiers::NONE;
    let command = egui::Modifiers::COMMAND;
    let shift = egui::Modifiers::SHIFT;
    library.click(b, none);
    library.click(d, shift);
    assert_eq!(selected_names(&library), ["b.RAF", "c.RAF", "d.RAF"]);
    assert_eq!(library.selected(), Some(d));
    // Cmd toggles one photo; Cmd+Shift adds a range from the anchor.
    library.click(a, command);
    assert_eq!(
        selected_names(&library),
        ["a.RAF", "b.RAF", "c.RAF", "d.RAF"]
    );
    assert_eq!(library.selected(), Some(a));
    library.click(c, command);
    assert_eq!(selected_names(&library), ["a.RAF", "b.RAF", "d.RAF"]);
    assert_eq!(library.selected(), Some(a));
    library.click(e, command | shift);
    assert_eq!(selected_names(&library).len(), 5);
    // A plain click inside the selection only makes that photo active;
    // outside it, it selects the photo alone.
    library.click(b, none);
    assert_eq!(library.selected_ids().len(), 5);
    assert_eq!(library.selected(), Some(b));
    library.click(c, command);
    assert_eq!(library.mark(b), selection::Mark::Active);
    assert_eq!(library.mark(a), selection::Mark::Selected);
    assert_eq!(library.mark(c), selection::Mark::None);
    library.click(c, none);
    assert_eq!(selected_names(&library), ["c.RAF"]);
    Ok(())
}
#[test]
fn grid_keys_move_extend_and_clear_the_selection() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF", "e.RAF"])?;
    let ids = ids_of(&library);
    library.grid_columns = 2;
    library.select(Some(ids[0]));
    library.step(selection::Step::By(2), false);
    assert_eq!(library.selected(), Some(ids[2]));
    assert!(library.scroll_to_active);
    library.step(selection::Step::By(1), true);
    library.step(selection::Step::End, true);
    assert_eq!(selected_names(&library), ["c.RAF", "d.RAF", "e.RAF"]);
    assert_eq!(library.selected(), Some(ids[4]));
    // `/` drops the active photo; the next selected one takes over.
    library.deselect_active();
    assert_eq!(selected_names(&library), ["c.RAF", "d.RAF"]);
    assert_eq!(library.selected(), Some(ids[3]));
    library.select_all();
    assert_eq!(library.selected_ids(), ids);
    library.step(selection::Step::Home, false);
    assert_eq!(selected_names(&library), ["a.RAF"]);
    library.select(None);
    assert!(library.selected_ids().is_empty());
    // From nothing, a step starts at the first photo.
    library.step(selection::Step::By(1), false);
    assert_eq!(library.selected(), Some(ids[0]));
    Ok(())
}
/// Lightroom's Select Flagged Photos (Cmd+Alt+A): only the shown picks, and
/// the active photo moves to a pick when it is not one.
#[test]
fn select_flagged_selects_the_shown_picks() -> Result<()> {
    use crate::app::library::photo_metadata::Edit;
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF", "e.RAF"])?;
    let ids = ids_of(&library);
    library.edit_metadata(ids[1], Edit::Flag(1), false)?;
    library.edit_metadata(ids[3], Edit::Flag(1), false)?;
    library.edit_metadata(ids[4], Edit::Flag(-1), false)?;
    library.select(Some(ids[0]));
    library.select_flagged();
    assert_eq!(selected_names(&library), ["b.RAF", "d.RAF"]);
    assert_eq!(library.selected(), Some(ids[1]));
    // An active pick stays active.
    library.click(ids[3], egui::Modifiers::NONE);
    library.select_flagged();
    assert_eq!(selected_names(&library), ["b.RAF", "d.RAF"]);
    assert_eq!(library.selected(), Some(ids[3]));
    // A pick the filters hide is not selected, and with none shown nothing is.
    library.filters.flags = [0, -1].into();
    library.filter();
    library.select_flagged();
    assert!(library.selected_ids().is_empty());
    assert_eq!(library.selected(), None);
    Ok(())
}
#[test]
fn a_rejected_range_leaves_the_unflagged_view_in_one_write() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF", "e.RAF"])?;
    let ids = ids_of(&library);
    library.filters.flags = [0].into();
    library.filter();
    library.click(ids[1], egui::Modifiers::NONE);
    library.click(ids[3], egui::Modifiers::SHIFT);
    library.edit_selection(crate::app::library::photo_metadata::Edit::Flag(-1), false)?;
    assert_eq!(visible_names(&library), ["a.RAF", "e.RAF"]);
    assert_eq!(library.selected(), Some(ids[4]));
    assert_eq!(library.messages.line(), "3 photos · Reject");
    let saved = library.session.catalog().photos()?;
    assert_eq!(saved.iter().filter(|p| p.flag == -1).count(), 3);
    // One failing photo saves none of the batch.
    assert!(
        library
            .session
            .catalog_mut_for_tests()
            .set_metadata_of(&[
                (ids[0], 5, 0, String::new()),
                (PhotoId(9999), 5, 0, String::new())
            ])
            .is_err()
    );
    assert!(
        library
            .session
            .catalog()
            .photos()?
            .iter()
            .all(|p| p.rating == 0)
    );
    Ok(())
}
#[test]
fn a_toggle_on_a_selection_follows_the_active_photo() -> Result<()> {
    use crate::app::library::photo_metadata::Edit;
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF"])?;
    let ids = ids_of(&library);
    library.edit_metadata(ids[0], Edit::Flag(1), false)?;
    library.select(Some(ids[0]));
    library.select_all();
    // The active photo is picked, so the toggle unflags all three.
    library.edit_selection(Edit::TogglePick, false)?;
    assert!(library.session.photos().iter().all(|p| p.flag == 0));
    library.edit_selection(Edit::ToggleLabel("Red".into()), false)?;
    assert!(library.session.photos().iter().all(|p| p.label == "Red"));
    // Shift does not advance a multi-photo selection.
    assert_eq!(library.edit_selection(Edit::Rating(3), true)?, None);
    assert_eq!(library.selected_ids().len(), 3);
    Ok(())
}
#[test]
fn up_and_down_stay_in_their_column_at_the_edges() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF", "e.RAF"])?;
    let ids = ids_of(&library);
    library.grid_columns = 4;
    library.select(Some(ids[3]));
    library.step(selection::Step::By(-4), false);
    assert_eq!(library.selected(), Some(ids[3]));
    library.step(selection::Step::By(4), false);
    assert_eq!(library.selected(), Some(ids[3]));
    library.select(Some(ids[0]));
    library.step(selection::Step::By(4), false);
    assert_eq!(library.selected(), Some(ids[4]));
    Ok(())
}
#[test]
fn a_hidden_active_photo_hands_over_to_the_rest_of_the_selection() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF"])?;
    let ids = ids_of(&library);
    library.edit_metadata(
        ids[1],
        crate::app::library::photo_metadata::Edit::Rating(3),
        false,
    )?;
    library.edit_metadata(
        ids[2],
        crate::app::library::photo_metadata::Edit::Rating(3),
        false,
    )?;
    library.select_all();
    library.select(Some(ids[0]));
    library.select_all();
    library.filters.rating = Some(3);
    library.filter();
    assert_eq!(library.selected(), Some(ids[1]));
    assert_eq!(library.selected_ids(), ids[1..]);
    Ok(())
}
#[test]
fn the_filmstrip_keeps_its_place_across_views() -> Result<()> {
    let (_directory, mut library) = library_of(
        &(0..40)
            .map(|n| format!("{n:02}.RAF"))
            .collect::<Vec<_>>()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
    )?;
    let ctx = egui::Context::default();
    let ids = ids_of(&library);
    let last = ids[39];
    // The strip's horizontal offset after a few frames showing `current`
    // in the Library or in Develop, a second apart so the scroll animation
    // finishes.
    let mut time = 0.;
    let strip = std::cell::Cell::new(None);
    let mut frames = |library: &mut Library, current: Option<PhotoId>, module: Module| {
        for _ in 0..3 {
            time += 1.;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(1200., 800.),
                    )),
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    // As `filmstrip_panel` draws it, noting the scroll id.
                    egui::Panel::bottom(super::filmstrip::ID)
                        .exact_size(super::filmstrip::HEIGHT)
                        .show(ui, |ui| {
                            strip.set(Some(ui.make_persistent_id(egui::IdSalt::new("filmstrip"))));
                            library.filmstrip(ui, current, module, None);
                        });
                },
            );
            output.textures_delta.clear();
        }
        egui::scroll_area::State::load(&ctx, strip.get().unwrap()).map_or(0., |s| s.offset.x)
    };
    // Nothing selected: the strip still draws, at the start.
    assert_eq!(frames(&mut library, None, Module::Library), 0.);
    // A photo shown off the end is brought into view.
    let revealed = frames(&mut library, Some(last), Module::Library);
    assert!(revealed > 0.);
    // Develop, on the same photo, shows the same strip where it was.
    assert_eq!(frames(&mut library, Some(last), Module::Develop), revealed);
    // Scrolled back to the start by hand, it stays there across views
    // while the photo shown is the same.
    let id = strip.get().unwrap();
    let mut state = egui::scroll_area::State::load(&ctx, id).unwrap();
    state.offset.x = 0.;
    state.store(&ctx, id);
    assert_eq!(frames(&mut library, Some(last), Module::Library), 0.);
    assert_eq!(frames(&mut library, Some(last), Module::Develop), 0.);
    // Another photo is brought into view.
    assert!(frames(&mut library, Some(ids[38]), Module::Library) > 0.);
    // A sort that moves the photo shown brings it back into view.
    library.filters.reverse = true;
    library.filter();
    assert!(frames(&mut library, Some(ids[38]), Module::Library) < revealed);
    Ok(())
}
#[test]
fn a_mouse_wheel_over_the_filmstrip_scrolls_it_sideways() -> Result<()> {
    let (_directory, mut library) = library_of(
        &(0..40)
            .map(|n| format!("{n:02}.RAF"))
            .collect::<Vec<_>>()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
    )?;
    let ctx = egui::Context::default();
    let _editor = crate::app::Editor::with_context(&ctx, None, Default::default(), None);
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1200., 800.));
    let over_strip = egui::Event::PointerMoved(egui::Pos2::new(600., 780.));
    let wheel = |unit, delta| egui::Event::MouseWheel {
        unit,
        delta,
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    };
    // The strip's horizontal offset after a frame with `events`, then a
    // second of frames for the smoothed scrolling to settle.
    let mut time = 0.;
    let strip = std::cell::Cell::new(None);
    let mut frames = |library: &mut Library, events: Vec<egui::Event>| {
        let mut events = Some(events);
        for _ in 0..30 {
            time += 1. / 30.;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events: events.take().unwrap_or_default(),
                    ..Default::default()
                },
                |ui| {
                    egui::Panel::bottom(super::filmstrip::ID)
                        .exact_size(super::filmstrip::HEIGHT)
                        .show(ui, |ui| {
                            strip.set(Some(ui.make_persistent_id(egui::IdSalt::new("filmstrip"))));
                            library.filmstrip(ui, None, Module::Develop, None);
                        });
                },
            );
            output.textures_delta.clear();
        }
        egui::scroll_area::State::load(&ctx, strip.get().unwrap()).map_or(0., |s| s.offset.x)
    };
    assert_eq!(frames(&mut library, vec![over_strip]), 0.);
    // A vertical wheel notch moves sideways in the filmstrip.
    let on = frames(
        &mut library,
        vec![wheel(egui::MouseWheelUnit::Line, Vec2::new(0., -1.))],
    );
    assert!((on - 80.).abs() < 1., "one notch scrolled {on} points");
    let back = frames(
        &mut library,
        vec![wheel(egui::MouseWheelUnit::Point, Vec2::new(18., 0.))],
    );
    assert!(
        (on - back - 18.).abs() < 1.,
        "pan moved {} points",
        on - back
    );
    Ok(())
}

#[test]
fn the_library_grid_scrolls_eighty_points_per_line_and_preserves_point_input() -> Result<()> {
    let names: Vec<_> = (0..60).map(|n| format!("{n:02}.RAF")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let (_directory, mut editor, _) = crate::app::testing::editor_with_catalog(&names)?;
    let ctx = editor.context.clone();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1000., 700.));
    let mut time = 0.;
    let mut frames = |events: Vec<egui::Event>| {
        let mut events = Some(events);
        for _ in 0..30 {
            time += 1. / 30.;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events: events.take().unwrap_or_default(),
                    ..Default::default()
                },
                |ui| editor.draw(ui),
            );
            out.textures_delta.clear();
        }
        editor.library_ui.as_ref().unwrap().grid_offset
    };
    let mut offset = frames(vec![egui::Event::PointerMoved(egui::Pos2::new(500., 300.))]);
    for (unit, delta, expected) in [
        (egui::MouseWheelUnit::Line, -1., 80.),
        (egui::MouseWheelUnit::Point, -18., 18.),
    ] {
        let next = frames(vec![egui::Event::MouseWheel {
            unit,
            delta: Vec2::new(0., delta),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        }]);
        let travel = next - offset;
        assert!(
            (travel - expected).abs() < 1.,
            "{unit:?} scrolled {travel} points"
        );
        offset = next;
    }
    Ok(())
}
#[test]
fn the_filmstrip_follows_a_change_made_after_it_was_drawn() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF"])?;
    let ctx = egui::Context::default();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    let draw = |library: &mut Library| {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let active = library.selected();
            library.filmstrip_panel(ui, active, Module::Library, None);
        });
        output.textures_delta.clear();
    };
    draw(&mut library);
    assert!(!library.filmstrip_behind());
    // The grid, drawn after the strip, takes a click: the strip is behind
    // until it draws again.
    library.click(ids[1], egui::Modifiers::NONE);
    assert!(library.filmstrip_behind());
    draw(&mut library);
    assert!(!library.filmstrip_behind());
    // So is a re-sort that keeps the selection.
    library.filters.reverse = true;
    library.filter();
    assert!(library.filmstrip_behind());
    Ok(())
}
#[test]
fn a_strip_scrolled_past_a_shorter_list_draws_again() {
    let view = |x: f32| egui::Rect::from_min_size(egui::pos2(x, 0.), Vec2::new(800., 100.));
    assert_eq!(super::filmstrip::in_view(view(0.), 100., 40), (0..8, false));
    assert_eq!(
        super::filmstrip::in_view(view(3150.), 100., 40),
        (31..40, false)
    );
    // An offset from a longer list, past the 3 photos now shown.
    assert_eq!(
        super::filmstrip::in_view(view(3000.), 100., 3),
        (3..3, true)
    );
    assert_eq!(super::filmstrip::in_view(view(0.), 100., 0), (0..0, false));
}
#[test]
fn a_panel_with_nothing_to_do_keeps_an_earlier_panels_action() {
    let then = |mut earlier: Action, later| {
        earlier.then(later);
        earlier
    };
    // The strip's Open in Develop survives the sidebar drawn after it.
    assert_eq!(
        then(Action::Develop(PhotoId(1)), Action::None),
        Action::Develop(PhotoId(1))
    );
    assert_eq!(
        then(Action::Develop(PhotoId(1)), Action::AddFolder),
        Action::AddFolder
    );
    assert_eq!(
        then(Action::None, Action::Develop(PhotoId(2))),
        Action::Develop(PhotoId(2))
    );
}
#[test]
fn a_filmstrip_click_does_what_the_view_shown_does() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let ids = ids_of(&library);
    let show = egui::Modifiers::NONE;
    // Grid: Cmd adds, Shift extends, a click on the active photo keeps it.
    library.select(Some(ids[0]));
    library.filmstrip_pick(Pick::Show(ids[2]), egui::Modifiers::COMMAND);
    assert_eq!(library.selected_ids(), [ids[0], ids[2]]);
    library.filmstrip_pick(Pick::Show(ids[3]), egui::Modifiers::SHIFT);
    assert_eq!(library.selected_ids(), [ids[2], ids[3]]);
    // Cmd on the active photo takes it out of the selection.
    library.filmstrip_pick(Pick::Show(ids[3]), egui::Modifiers::COMMAND);
    assert_eq!(library.selected_ids(), [ids[2]]);
    assert_eq!(library.selected(), Some(ids[2]));
    // Loupe: a plain click shows the photo alone.
    library.open_loupe();
    library.filmstrip_pick(Pick::Show(ids[1]), show);
    assert_eq!(library.selected_ids(), [ids[1]]);
    // Compare: another photo becomes the candidate, the select activates
    // its own side.
    library.close_loupe();
    library.click(ids[1], show);
    library.click(ids[2], egui::Modifiers::COMMAND);
    library.click(ids[1], show);
    library.open_compare();
    library.filmstrip_pick(Pick::Show(ids[3]), show);
    assert_eq!(
        (library.ui.compare.select, library.ui.compare.candidate),
        (Some(ids[1]), Some(ids[3]))
    );
    assert_eq!(library.selected(), Some(ids[3]));
    library.filmstrip_pick(Pick::Show(ids[1]), show);
    assert_eq!(library.ui.compare.candidate, Some(ids[3]));
    assert_eq!(library.selected(), Some(ids[1]));
    // Open in Develop is the same everywhere.
    assert!(matches!(
        library.filmstrip_pick(Pick::Develop(ids[0]), show),
        Action::Develop(id) if id == ids[0]
    ));
    Ok(())
}
/// A right click in the Loupe opens the backdrop's menu, and the shade chosen
/// goes to the editor to keep; the click doesn't zoom.
#[test]
fn the_loupe_reports_the_backdrop_chosen_from_its_menu() -> Result<()> {
    use crate::app::view::backdrop::Backdrop;
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("c.jpg"), b"not a jpeg")?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let first = library.session.photos()[0].id;
    library.select(Some(first));
    library.open_loupe();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut frame = |events: Vec<egui::Event>| {
        let mut action = Action::None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800., 600.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                action = library.grid(
                    ui,
                    &mut zoom,
                    false,
                    None,
                    Default::default(),
                    Backdrop::Default,
                )
            },
        );
        output.textures_delta.clear();
        (
            action,
            output
                .platform_output
                .accesskit_update
                .expect("accessibility is on"),
        )
    };
    let click = |at: egui::Pos2, button: egui::PointerButton, pressed: bool| {
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    let at = egui::pos2(400., 300.);
    frame(vec![]);
    frame(click(at, egui::PointerButton::Secondary, true));
    frame(click(at, egui::PointerButton::Secondary, false));
    let (_, tree) = frame(vec![]);
    let black = crate::app::testing::labelled(&tree, "Black").expect("the backdrop's menu");
    let black = crate::app::testing::centre(black);
    frame(click(black, egui::PointerButton::Primary, true));
    let (action, _) = frame(click(black, egui::PointerButton::Primary, false));
    assert_eq!(action, Action::Backdrop(Backdrop::Black));
    assert!(!zoom.on);
    Ok(())
}
/// A result on its way when the Loupe is reset is the forgotten photo's:
/// its failure is neither shown nor said about whatever is shown next.
#[test]
fn loupe_reset_drops_a_failure_on_its_way() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("c.jpg"), b"not a jpeg")?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let first = library.session.photos()[0].id;
    library.select(Some(first));
    library.open_loupe();
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200., 800.),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        library.grid(
            ui,
            &mut Default::default(),
            true,
            None,
            Default::default(),
            Default::default(),
        );
    });
    output.textures_delta.clear();
    // Its failure comes in, not yet taken, as the Loupe is reset.
    std::thread::sleep(std::time::Duration::from_millis(500));
    library.ui.loupe.reset();
    library.ui.loupe.poll_now(&ctx);
    assert_eq!(library.ui.loupe.state, loupe::State::Loading);
    assert_eq!(library.ui.loupe.take_failure(), None);
    Ok(())
}

/// A failure received for a photo stepped away from to one prepared ahead,
/// which is shown at once, is not said over it.
#[test]
fn loupe_says_no_failure_over_a_photo_prepared_ahead() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::from_pixel(300, 200, image::Rgb([200, 120, 40]))
            .save(folder.join(name))?;
    }
    std::fs::write(folder.join("c.jpg"), b"not a jpeg")?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let id = |library: &Library, name: &str| {
        library
            .session
            .photos()
            .iter()
            .find(|p| p.filename == name)
            .unwrap()
            .id
    };
    let (a, b, c) = (
        id(&library, "a.jpg"),
        id(&library, "b.jpg"),
        id(&library, "c.jpg"),
    );
    library.select(Some(a));
    library.open_loupe();
    let frame = |library: &mut Library| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200., 800.),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            library.grid(
                ui,
                &mut Default::default(),
                true,
                None,
                Default::default(),
                Default::default(),
            );
        });
        output.textures_delta.clear();
    };
    // a is shown, and b, the next one along, prepared.
    frame(&mut library);
    library.ui.loupe.wait(&ctx);
    frame(&mut library);
    library.ui.loupe.wait_ahead(&ctx);
    // c fails, and before the Library's next frame says so, b is chosen.
    library.select(Some(c));
    frame(&mut library);
    library.ui.loupe.wait(&ctx);
    assert!(matches!(library.ui.loupe.state, loupe::State::Failed(_)));
    library.select(Some(b));
    frame(&mut library);
    assert_eq!(library.ui.loupe.state, loupe::State::Ready);
    assert!(!library.messages.has_entry_with("Preview unavailable"));
    Ok(())
}

/// The Loupe draws its preview one texel to one screen pixel, on whole pixels,
/// at any display scale. Drawn larger and shrunk by linear filtering, or
/// centred half a pixel off, it would look soft beside the same photo at 100%.
#[test]
fn loupe_draws_a_jpeg_texel_for_pixel_on_whole_screen_pixels() -> Result<()> {
    let mut cases = vec![];
    for ppp in [1., 1.5] {
        for screen in [[700., 500.], [701., 499.], [777., 523.]] {
            cases.push(([1500, 1000], ppp, screen));
        }
    }
    // A panorama at 1.5x, fitted by its short side, which is a fraction of a
    // pixel shorter than the view: that fraction is no reason to scale it.
    cases.push(([3000, 1000], 1.5, [1432., 433.]));
    for (photo, ppp, screen) in cases {
        {
            let directory = tempfile::tempdir()?;
            let folder = directory.path().join("photos");
            std::fs::create_dir(&folder)?;
            image::RgbImage::from_pixel(photo[0], photo[1], image::Rgb([200, 120, 40]))
                .save(folder.join("a.jpg"))?;
            let path = directory.path().join("library.rawmakase");
            Catalog::create(&path)?.add_folder(&folder)?;
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(ppp);
            let mut library = Library::load(&path, ctx.clone())?;
            library.wait_for_availability();
            let first = library.session.photos()[0].id;
            library.select(Some(first));
            library.open_loupe();
            let frame = |library: &mut Library| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            screen.into(),
                        )),
                        // A GPU's, rather than the 2048 px egui assumes by default.
                        max_texture_side: Some(8192),
                        ..Default::default()
                    },
                    |ui| {
                        library.grid(
                            ui,
                            &mut Default::default(),
                            true,
                            None,
                            Default::default(),
                            Default::default(),
                        );
                    },
                );
                output.textures_delta.clear();
                output.shapes
            };
            // A new scale takes effect a frame late: the preview for the view
            // as measured then is asked for again, the first staying until it
            // comes.
            frame(&mut library);
            library.ui.loupe.wait(&ctx);
            let started = std::time::Instant::now();
            let shapes = loop {
                let shapes = frame(&mut library);
                let view = library.loupe_view();
                let (w, h) = crate::develop::quality::fit_size(
                    photo[0],
                    photo[1],
                    [view.x as u32, view.y as u32],
                );
                if library.ui.loupe.texture_size() == Some([w as usize, h as usize]) {
                    break shapes;
                }
                assert!(
                    started.elapsed() < std::time::Duration::from_secs(20),
                    "{ppp}x in {screen:?}: no {w} × {h} preview"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
                library.ui.loupe.poll_now(&ctx);
            };
            let texture = library.ui.loupe.texture().expect("shown");
            let size = texture.size();
            let corners: Vec<egui::Pos2> = shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    egui::Shape::Mesh(m) if m.texture_id == texture.id() => {
                        Some(m.vertices.clone())
                    }
                    _ => None,
                })
                .flatten()
                .map(|v| v.pos)
                .collect();
            assert!(
                !corners.is_empty(),
                "{ppp}x in {screen:?}: the photo is drawn"
            );
            let min = corners
                .iter()
                .fold(egui::pos2(f32::INFINITY, f32::INFINITY), |a, p| a.min(*p));
            let max = corners
                .iter()
                .fold(egui::pos2(f32::NEG_INFINITY, f32::NEG_INFINITY), |a, p| {
                    a.max(*p)
                });
            let at = min * ppp;
            let drawn = (max - min) * ppp;
            assert!(
                (at.x - at.x.round()).abs() < 1e-3 && (at.y - at.y.round()).abs() < 1e-3,
                "{ppp}x in {screen:?}: drawn at {at:?} pixels"
            );
            assert!(
                (drawn.x - size[0] as f32).abs() < 1e-3 && (drawn.y - size[1] as f32).abs() < 1e-3,
                "{ppp}x in {screen:?}: a {size:?} preview drawn {drawn:?} pixels"
            );
        }
    }
    Ok(())
}

/// Compare and Survey draw each photo's preview one texel to one screen pixel,
/// on whole pixels, at any display scale, as the Loupe does. Made at the next
/// step of 512 pixels up and shrunk by linear filtering, it would look soft.
#[test]
fn compare_and_survey_draw_jpegs_texel_for_pixel_on_whole_screen_pixels() -> Result<()> {
    for survey in [false, true] {
        for ppp in [1., 1.5] {
            for screen in [[1800., 1000.], [1801., 999.]] {
                let directory = tempfile::tempdir()?;
                let folder = directory.path().join("photos");
                std::fs::create_dir(&folder)?;
                for (name, size) in [("a.jpg", [3000, 2000]), ("b.jpg", [2000, 3000])] {
                    image::RgbImage::from_pixel(size[0], size[1], image::Rgb([200, 120, 40]))
                        .save(folder.join(name))?;
                }
                let path = directory.path().join("library.rawmakase");
                Catalog::create(&path)?.add_folder(&folder)?;
                let ctx = egui::Context::default();
                ctx.set_pixels_per_point(ppp);
                let mut library = Library::load(&path, ctx.clone())?;
                library.wait_for_availability();
                let ids = ids_of(&library);
                library.click(ids[0], egui::Modifiers::NONE);
                library.click(ids[1], egui::Modifiers::COMMAND);
                library.click(ids[0], egui::Modifiers::NONE);
                if survey {
                    library.open_survey();
                } else {
                    library.open_compare();
                }
                let case = format!("survey {survey}, {ppp}x in {screen:?}");
                let frame = |library: &mut Library| {
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                screen.into(),
                            )),
                            max_texture_side: Some(8192),
                            ..Default::default()
                        },
                        |ui| {
                            library.grid(
                                ui,
                                &mut Default::default(),
                                true,
                                None,
                                Default::default(),
                                Default::default(),
                            );
                        },
                    );
                    output.textures_delta.clear();
                    output.shapes
                };
                // Each screen preview drawn: its size in texels, and where it
                // is drawn and how large, in screen pixels.
                let drawn = |shapes: Vec<egui::epaint::ClippedShape>| {
                    let textures = ctx.tex_manager();
                    let textures = textures.read();
                    shapes
                        .into_iter()
                        .filter_map(|s| match s.shape {
                            egui::Shape::Mesh(m) => Some(m),
                            _ => None,
                        })
                        .filter_map(|m| {
                            let meta = textures.meta(m.texture_id)?;
                            (meta.name == "library-screen-preview").then_some((meta.size, m))
                        })
                        .map(|(size, m)| {
                            let min = m
                                .vertices
                                .iter()
                                .fold(egui::pos2(f32::INFINITY, f32::INFINITY), |a, v| {
                                    a.min(v.pos)
                                });
                            let max =
                                m.vertices.iter().fold(
                                    egui::pos2(f32::NEG_INFINITY, f32::NEG_INFINITY),
                                    |a, v| a.max(v.pos),
                                );
                            (size, min * ppp, (max - min) * ppp)
                        })
                        .collect::<Vec<_>>()
                };
                frame(&mut library);
                let started = std::time::Instant::now();
                let shown = loop {
                    library.poll_previews();
                    let shown = drawn(frame(&mut library));
                    let pending = library.screen.has_pending();
                    if shown.len() == 2 && !pending {
                        break shown;
                    }
                    assert!(
                        started.elapsed() < std::time::Duration::from_secs(20),
                        "{case}: {} previews drawn",
                        shown.len()
                    );
                    std::thread::sleep(std::time::Duration::from_millis(5));
                };
                for (size, at, drawn) in shown {
                    assert!(
                        (at.x - at.x.round()).abs() < 1e-3 && (at.y - at.y.round()).abs() < 1e-3,
                        "{case}: drawn at {at:?} pixels"
                    );
                    assert!(
                        (drawn.x - size[0] as f32).abs() < 1e-3
                            && (drawn.y - size[1] as f32).abs() < 1e-3,
                        "{case}: a {size:?} preview drawn {drawn:?} pixels"
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn loupe_shows_a_jpeg_at_the_size_of_the_view() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::from_pixel(3000, 2000, image::Rgb([200, 120, 40]))
        .save(folder.join("a.jpg"))?;
    std::fs::write(folder.join("b.jpg"), b"not a jpeg")?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    rusqlite::Connection::open(&path)?.execute(
        "UPDATE photos SET orientation='BC' WHERE filename='a.jpg'",
        [],
    )?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let first = library.session.photos()[0].id;
    library.select(Some(first));
    library.open_loupe();
    assert!(library.loupe_open());
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200., 800.),
        )),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input(), |ui| {
        library.grid(
            ui,
            &mut Default::default(),
            true,
            None,
            Default::default(),
            Default::default(),
        );
    });
    output.textures_delta.clear();
    library.ui.loupe.wait(&ctx);
    // The photo fitted in the view, in pixels, as a Fit render would be.
    assert_eq!(library.ui.loupe.state, loupe::State::Ready);
    let view = library.loupe_view();
    // Lightroom turned the file to portrait without adding Develop settings.
    let (w, h) = crate::develop::quality::fit_size(2000, 3000, [view.x as u32, view.y as u32]);
    assert_eq!(
        library.ui.loupe.texture_size(),
        Some([w as usize, h as usize])
    );
    // The next photo replaces it; a damaged file says why.
    library.step(selection::Step::By(1), false);
    let mut output = ctx.run_ui(input(), |ui| {
        library.grid(
            ui,
            &mut Default::default(),
            true,
            None,
            Default::default(),
            Default::default(),
        );
    });
    output.textures_delta.clear();
    library.ui.loupe.wait(&ctx);
    assert!(matches!(library.ui.loupe.state, loupe::State::Failed(_)));
    // Stepped away from before the Library's next frame: its failure is not
    // said over the photo stepped to.
    library.step(selection::Step::By(-1), false);
    let mut output = ctx.run_ui(input(), |ui| {
        library.grid(
            ui,
            &mut Default::default(),
            true,
            None,
            Default::default(),
            Default::default(),
        );
    });
    output.textures_delta.clear();
    library.ui.loupe.wait(&ctx);
    assert_eq!(library.ui.loupe.state, loupe::State::Ready);
    let mut output = ctx.run_ui(input(), |ui| {
        library.grid(
            ui,
            &mut Default::default(),
            true,
            None,
            Default::default(),
            Default::default(),
        );
    });
    output.textures_delta.clear();
    assert!(!library.messages.has_entry_with("Preview unavailable"));
    // Back on it: said once in the top bar with the app's other messages,
    // not over the photo, however many frames show it.
    library.step(selection::Step::By(1), false);
    let mut output = ctx.run_ui(input(), |ui| {
        library.grid(
            ui,
            &mut Default::default(),
            true,
            None,
            Default::default(),
            Default::default(),
        );
    });
    output.textures_delta.clear();
    library.ui.loupe.wait(&ctx);
    for _ in 0..3 {
        let mut output = ctx.run_ui(input(), |ui| {
            library.grid(
                ui,
                &mut Default::default(),
                true,
                None,
                Default::default(),
                Default::default(),
            );
        });
        output.textures_delta.clear();
    }
    assert!(library.messages.has_entry_with("Preview unavailable"));
    assert_eq!(library.messages.entry_count(), 1);
    library.close_loupe();
    assert!(!library.loupe_open());
    Ok(())
}
#[test]
fn flag_steps_up_and_down_and_stops_at_the_ends() {
    use crate::app::library::photo_metadata::Edit;
    let photo = |flag| Photo {
        id: PhotoId(1),
        folder: FolderId(1),
        path: "a.RAF".into(),
        filename: "a.RAF".into(),
        captured: String::new(),
        rating: 0,
        flag,
        label: String::new(),
        format: "RAF".into(),
        copy_name: String::new(),
        master: None,
        stack: None,
        keywords: Vec::new(),
        keyword_ids: Vec::new(),
        orientation: None,
        has_lightroom_edits: false,
        edited: false,
        sidecars: Vec::new(),
    };
    assert_eq!(Edit::FlagDelta(1).values(&photo(-1)).1, 0);
    assert_eq!(Edit::FlagDelta(1).values(&photo(0)).1, 1);
    assert_eq!(Edit::FlagDelta(1).values(&photo(1)).1, 1);
    assert_eq!(Edit::FlagDelta(-1).values(&photo(-1)).1, -1);
}
/// With the magnifier on at Fit, the Loupe's own view reads the region under the
/// lens from the file at full resolution, keeps it while the lens is on, and lets
/// the decode go once it is off.
#[test]
fn the_loupes_own_view_magnifies_from_the_full_resolution_file() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::from_fn(3000, 2000, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
    })
    .save(folder.join("a.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let first = library.session.photos()[0].id;
    library.select(Some(first));
    library.open_loupe();
    assert!(library.loupe_develops().is_none());
    assert!(library.loupe_zoomable());
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    let mut frame = |library: &mut Library, lens: bool| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events: vec![egui::Event::PointerMoved(egui::pos2(600., 380.))],
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    lens.then_some(&mut magnifier),
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
    };
    frame(&mut library, true);
    library.ui.loupe.wait(&ctx);
    frame(&mut library, true);
    frame(&mut library, true);
    library.ui.loupe.regions.wait();
    assert_eq!(library.ui.loupe.regions.full, Some([3000, 2000]));
    let (region, rect) = library
        .ui
        .loupe
        .regions
        .lens
        .clone()
        .expect("the lens's region");
    // A little wider than the 200-point lens at 100%, around the middle.
    assert_eq!(region.size(), [320, 320]);
    assert!((rect[0] + rect[2] / 2. - 0.5).abs() < 0.05);
    // The lens off, at Fit, the decode goes.
    frame(&mut library, false);
    assert!(!library.ui.loupe.regions.holds());
    Ok(())
}
/// Zoomed in, the Loupe's own view reads the lens's pixels at 1:1 apart from
/// the view's: at 1600% in a view fewer image pixels tall than the lens needs,
/// the lens is still sharp, and below 100% the view's region stays the size
/// of the view, not the photo's 1:1. The lens hides the pointer, which the
/// view's grab cursor does not bring back.
#[test]
fn zoomed_in_the_loupes_lens_reads_its_own_region() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::from_fn(3000, 2000, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
    })
    .save(folder.join("a.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let first = library.session.photos()[0].id;
    library.select(Some(first));
    library.open_loupe();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    zoom.on = true;
    zoom.level = 16.;
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    let mut frame = |library: &mut Library, zoom: &mut crate::app::view::navigator::Zoom| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600., 400.),
                )),
                events: vec![egui::Event::PointerMoved(egui::pos2(300., 180.))],
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    zoom,
                    true,
                    Some(&mut magnifier),
                    Default::default(),
                    Default::default(),
                );
            },
        );
        output.textures_delta.clear();
        output.platform_output.cursor_icon
    };
    let mut settle = |library: &mut Library, zoom: &mut crate::app::view::navigator::Zoom| {
        frame(library, zoom);
        library.ui.loupe.wait(&ctx);
        for _ in 0..3 {
            frame(library, zoom);
            library.ui.loupe.regions.wait();
        }
        frame(library, zoom)
    };
    let size = |r: &Option<(crate::app::image_buffer::RgbBuffer, [f32; 4])>| {
        r.as_ref().map(|(b, _)| b.size())
    };
    let cursor = settle(&mut library, &mut zoom);
    let regions = &library.ui.loupe.regions;
    assert_eq!(regions.full, Some([3000, 2000]));
    // The view: 600 by 400 points at 1600%, so at most 25 image pixels tall.
    let [_, view_height] = size(&regions.region).expect("the view's region");
    assert!(view_height <= 25, "{view_height}");
    // The lens's, wider than the 200-point lens at its top level, 8×, around
    // the pointer: zoomed in this far, 1× would show less than the view.
    assert_eq!(size(&regions.lens), Some([40, 40]));
    // Beside the glass, the pointer marks the point it shows, over the hand
    // that pans.
    assert_eq!(cursor, egui::CursorIcon::Crosshair);

    zoom.level = 0.25;
    settle(&mut library, &mut zoom);
    let regions = &library.ui.loupe.regions;
    let [w, h] = size(&regions.region).expect("the view's region");
    assert!(w <= 600 && h <= 400, "{w}x{h}, not the view's size");
    // At 25%, 1× magnifies the view four times: the lens shows it.
    assert_eq!(size(&regions.lens), Some([320, 320]));
    Ok(())
}
/// Moving on to another photo with the magnifier on lets the last one's full
/// decode go, though the pointer is not over the new one to read it.
#[test]
fn moving_on_with_the_magnifier_lets_the_last_photos_decode_go() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::from_fn(3000, 2000, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        })
        .save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let first = library.session.photos()[0].id;
    library.select(Some(first));
    library.open_loupe();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    let mut frame = |library: &mut Library, pointer: egui::Event| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events: vec![pointer],
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    Some(&mut magnifier),
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
    };
    let over = || egui::Event::PointerMoved(egui::pos2(600., 380.));
    frame(&mut library, over());
    library.ui.loupe.wait(&ctx);
    frame(&mut library, over());
    frame(&mut library, over());
    library.ui.loupe.regions.wait();
    assert!(library.ui.loupe.regions.holds());
    // The pointer leaves the photo (onto the filmstrip, say), and the next
    // photo is selected.
    frame(&mut library, egui::Event::PointerGone);
    library.step(selection::Step::By(1), false);
    frame(&mut library, egui::Event::PointerGone);
    assert!(!library.ui.loupe.regions.holds());
    Ok(())
}
/// A window being resized asks for the photo shown at each size it passes;
/// the next photo along is prepared again only once the photo shown is ready
/// at the new size, not at every size passed on the way.
#[test]
fn loupe_prepares_the_next_photo_once_a_resize_is_shown() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::from_pixel(3000, 2000, image::Rgb([200, 120, 40]))
            .save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let first = library.session.photos()[0].id;
    library.select(Some(first));
    library.open_loupe();
    let frame = |library: &mut Library, width: f32| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 800.),
                )),
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut Default::default(),
                    true,
                    None,
                    Default::default(),
                    Default::default(),
                );
            },
        );
        output.textures_delta.clear();
        let view = library.loupe_view();
        [view.x as u32, view.y as u32]
    };
    frame(&mut library, 1200.);
    library.ui.loupe.wait(&ctx);
    let before = frame(&mut library, 1200.);
    assert_eq!(library.ui.loupe.ahead_view(), Some(before));
    // Resized: the photo shown is asked for at the new size, the next one
    // not yet.
    for width in [1250., 1300.] {
        let during = frame(&mut library, width);
        assert_ne!(during, before);
        assert_eq!(library.ui.loupe.ahead_view(), Some(before));
    }
    let started = std::time::Instant::now();
    let after = loop {
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.ui.loupe.poll_now(&ctx);
        let after = frame(&mut library, 1300.);
        if library.ui.loupe.ahead_view() != Some(before) {
            break after;
        }
    };
    assert_eq!(library.ui.loupe.ahead_view(), Some(after));
    Ok(())
}
/// An offline photo resized keeps its own preview on screen when reading
/// its stored preview again for the new size fails: it does not drop back to
/// the grid's smaller preview, or to nothing.
#[test]
fn loupe_keeps_an_offline_photo_shown_when_a_resize_fails() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::from_pixel(3000, 2000, image::Rgb([200, 120, 40]))
        .save(folder.join("a.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let id = library.session.photos()[0].id;
    library.select(Some(id));
    library.open_loupe();
    // The textures drawn in a frame of the given width.
    let frame = |library: &mut Library, width: f32| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 800.),
                )),
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut Default::default(),
                    true,
                    None,
                    Default::default(),
                    Default::default(),
                );
            },
        );
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .map(|clipped| clipped.shape.texture_id())
            .collect::<Vec<_>>()
    };
    frame(&mut library, 1200.);
    library.ui.loupe.wait(&ctx);
    assert_eq!(library.ui.loupe.state, loupe::State::Ready);
    let own = library.ui.loupe.texture().expect("shown").id();
    assert!(frame(&mut library, 1200.).contains(&own));
    // Offline, with a stored preview that can no longer be read.
    library.availability.set_available(Default::default());
    let path = library.photo(id).unwrap().path.clone();
    library.set_loupe_stored(Some(crate::app::library::core::LoupeStored {
        photo: id,
        path,
        available: false,
        edit_stamp: 0,
        identity: "gone".into(),
        has_standard: false,
        one_to_one_size: None,
        hdr_enabled: false,
        requires_live: false,
        standard_failed: false,
        one_to_one_failed: false,
        use_stored: false,
        next_checked: None,
        next_hdr_display: false,
        next: None,
    }));
    frame(&mut library, 1250.);
    let started = std::time::Instant::now();
    while !matches!(library.ui.loupe.state, loupe::State::Failed(_)) {
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.ui.loupe.poll_now(&ctx);
    }
    assert!(frame(&mut library, 1250.).contains(&own));
    Ok(())
}
/// A photo that can't be read, in a window being resized, is not read again
/// at each size it passes; moving to another photo and back reads it again.
#[test]
fn loupe_reads_a_damaged_photo_once_while_resizing() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("a.jpg"), b"not a jpeg")?;
    image::RgbImage::from_pixel(300, 200, image::Rgb([200, 120, 40])).save(folder.join("b.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let first = library.session.photos()[0].id;
    library.select(Some(first));
    library.open_loupe();
    let frame = |library: &mut Library, width: f32| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 800.),
                )),
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut Default::default(),
                    true,
                    None,
                    Default::default(),
                    Default::default(),
                );
            },
        );
        output.textures_delta.clear();
    };
    frame(&mut library, 1200.);
    library.ui.loupe.wait(&ctx);
    assert!(matches!(library.ui.loupe.state, loupe::State::Failed(_)));
    frame(&mut library, 1200.);
    let asked = library.ui.loupe.tickets();
    for width in [1250., 1300., 1350.] {
        frame(&mut library, width);
        assert!(matches!(library.ui.loupe.state, loupe::State::Failed(_)));
    }
    assert_eq!(library.ui.loupe.tickets(), asked);
    // Away and back, it is read again.
    library.step(selection::Step::By(1), false);
    frame(&mut library, 1350.);
    library.ui.loupe.wait(&ctx);
    library.step(selection::Step::By(-1), false);
    frame(&mut library, 1350.);
    assert_eq!(library.ui.loupe.state, loupe::State::Loading);
    Ok(())
}
/// When a file fails to decode and is saved again before that failure is
/// polled, the stale failure is dropped and the renewed file is read instead
/// of leaving the Loupe stuck in Failed.
#[test]
fn loupe_renew_drops_unpolled_failure_and_reads_saved_file() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("a.jpg"), b"not a jpeg")?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let photo = library.session.photos()[0].clone();
    let photo_path = photo.path;
    library.select(Some(photo.id));
    library.open_loupe();
    let frame = |library: &mut Library, width: f32| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 800.),
                )),
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut Default::default(),
                    true,
                    None,
                    Default::default(),
                    Default::default(),
                );
            },
        );
        output.textures_delta.clear();
    };
    frame(&mut library, 1200.);
    // Wait until the pre-save decode has failed and queued its result, without
    // polling it into the Loupe yet.
    library.ui.loupe.wait_for_queued_result();
    // The file is saved again as a valid image before the next frame polls.
    image::RgbImage::from_pixel(300, 200, image::Rgb([40, 180, 90])).save(&photo_path)?;
    library.file_rewritten(&photo_path);
    // Sync runs renew(), then Loupe runs poll() before request().
    frame(&mut library, 1200.);
    library.ui.loupe.wait(&ctx);
    assert_eq!(library.ui.loupe.state, loupe::State::Ready);
    let [w, h] = library.ui.loupe.texture_size().expect("renewed texture");
    assert!(w > h, "renewed landscape image expected, got {w}x{h}");
    assert!(!library.messages.has_entry_with("Preview unavailable"));
    // With a texture already shown, an unpolled resize failure is also dropped
    // on renewal while keeping the existing texture visible until the saved
    // file finishes decoding.
    std::fs::write(&photo_path, b"not a jpeg")?;
    frame(&mut library, 1300.);
    library.ui.loupe.wait_for_queued_result();
    image::RgbImage::from_pixel(200, 300, image::Rgb([40, 120, 200])).save(&photo_path)?;
    library.file_rewritten(&photo_path);
    frame(&mut library, 1300.);
    assert!(
        library.ui.loupe.texture().is_some(),
        "previous texture should stay shown while the renewed file decodes"
    );
    assert!(!library.messages.has_entry_with("Preview unavailable"));
    library.ui.loupe.wait_for_queued_result();
    frame(&mut library, 1300.);
    assert_eq!(library.ui.loupe.state, loupe::State::Ready);
    let [w, h] = library.ui.loupe.texture_size().expect("upright texture");
    assert!(h > w, "renewed upright image expected, got {w}x{h}");
    assert!(!library.messages.has_entry_with("Preview unavailable"));
    Ok(())
}
#[test]
fn loupe_zooms_at_the_navigator_levels_and_prepares_the_next_photo() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::from_fn(3000, 2000, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        })
        .save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let first = library.session.photos()[0].id;
    library.select(Some(first));
    library.open_loupe();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let frame = |library: &mut Library, zoom: &mut crate::app::view::navigator::Zoom| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                ..Default::default()
            },
            |ui| {
                // The filmstrip below, as the workspace draws it.
                let active = library.selected();
                library.filmstrip_panel(ui, active, Module::Library, None);
                library.grid(ui, zoom, true, None, Default::default(), Default::default());
            },
        );
        output.textures_delta.clear();
    };
    frame(&mut library, &mut zoom);
    library.ui.loupe.wait(&ctx);
    // The next photo is prepared once this one is shown, and shown at once.
    frame(&mut library, &mut zoom);
    library.ui.loupe.wait_ahead(&ctx);
    library.step(selection::Step::By(1), false);
    frame(&mut library, &mut zoom);
    assert_eq!(library.ui.loupe.state, loupe::State::Ready);
    // 100% reads only the view: 1200 by 672 pixels of the 3000 by 2000 (the
    // toolbar is the editor's, below the Loupe's area).
    zoom.set(1.);
    frame(&mut library, &mut zoom);
    library.ui.loupe.regions.wait();
    assert_eq!(library.ui.loupe.regions.full, Some([3000, 2000]));
    let (region, rect) = library.ui.loupe.regions.region.clone().unwrap();
    assert_eq!(region.usize_size(), [1200, 672]);
    assert!((rect[0] - 0.3).abs() < 1e-3 && (rect[2] - 0.4).abs() < 1e-3);
    // At 200% half as many image pixels fill the view.
    zoom.set(2.);
    frame(&mut library, &mut zoom);
    library.ui.loupe.regions.wait();
    let (region, _) = library.ui.loupe.regions.region.clone().unwrap();
    assert_eq!(region.usize_size(), [600, 336]);
    // Panning past the corner stops at the edge of the photo.
    zoom.pan = [0., 0.];
    frame(&mut library, &mut zoom);
    // The minimap outlines what shows, not the last pixels read.
    let (_, shown) = library.loupe_minimap().expect("a minimap");
    let [x, y, w, h] = shown.expect("a part in view");
    assert_eq!([x, y], [0., 0.]);
    assert!((w - 0.2).abs() < 1e-3 && (h - 0.168).abs() < 1e-3);
    library.ui.loupe.regions.wait();
    frame(&mut library, &mut zoom);
    let (_, rect) = library.ui.loupe.regions.region.clone().unwrap();
    assert_eq!([rect[0], rect[1]], [0., 0.]);
    assert!(
        library
            .loupe_minimap()
            .and_then(|(_, shown)| shown)
            .is_some()
    );
    // Zoomed out below Fit the whole photo shows: the minimap outlines no part.
    zoom.set(0.125);
    frame(&mut library, &mut zoom);
    library.ui.loupe.regions.wait();
    frame(&mut library, &mut zoom);
    let (_, rect) = library.ui.loupe.regions.region.clone().unwrap();
    assert_eq!(rect, [0., 0., 1., 1.]);
    assert_eq!(library.loupe_minimap().and_then(|(_, shown)| shown), None);
    zoom.set(0.);
    frame(&mut library, &mut zoom);
    assert!(library.ui.loupe.regions.region.is_none());
    Ok(())
}
/// Zoomed in, the next photo, prepared ahead, shows at the zoom level at once,
/// placed by the size read with its preview, not at Fit until its region is read.
#[test]
fn loupe_shows_the_next_photo_zoomed_at_once() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::from_fn(3000, 2000, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        })
        .save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let first = library.session.photos()[0].id;
    library.select(Some(first));
    library.open_loupe();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    // Where the frame drew the Loupe's own preview.
    let frame = |library: &mut Library, zoom: &mut crate::app::view::navigator::Zoom| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                ..Default::default()
            },
            |ui| {
                library.grid(ui, zoom, true, None, Default::default(), Default::default());
            },
        );
        output.textures_delta.clear();
        let texture = library.ui.loupe.texture().map(|t| t.id());
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Mesh(mesh) if Some(mesh.texture_id) == texture => {
                    Some(mesh.calc_bounds())
                }
                _ => None,
            })
    };
    frame(&mut library, &mut zoom);
    library.ui.loupe.wait(&ctx);
    frame(&mut library, &mut zoom);
    library.ui.loupe.wait_ahead(&ctx);
    zoom.set(1.);
    frame(&mut library, &mut zoom);
    library.ui.loupe.regions.wait();
    library.step(selection::Step::By(1), false);
    let drawn = frame(&mut library, &mut zoom);
    assert_eq!(library.ui.loupe.state, loupe::State::Ready);
    assert_eq!(drawn.map(|r| r.size()), Some(egui::vec2(3000., 2000.)));
    Ok(())
}
/// Zoomed in, an offline RAW, whose Loupe preview is its stored Standard one,
/// is laid out at the size of the 1:1 preview its regions come from, and not
/// at all until that is read; a JPEG read whole is laid out at its own size
/// at once.
#[test]
fn an_offline_raw_zooms_at_the_size_of_its_one_to_one_preview() {
    use loupe::zoomed_size;
    let standard = Some((2048, 1365));
    assert_eq!(
        zoomed_size(Some([6000, 4000]), standard, false),
        Some([6000, 4000])
    );
    assert_eq!(zoomed_size(None, standard, false), None);
    assert_eq!(
        zoomed_size(None, Some((3000, 2000)), true),
        Some([3000, 2000])
    );
    // Until then, nothing rather than its Standard preview at Fit, unless it has
    // no 1:1 preview to read; a JPEG shows at Fit only once its preview is in
    // and its size still isn't known.
    assert!(loupe::awaits_size(false, false, false));
    assert!(!loupe::awaits_size(false, false, true));
    assert!(loupe::awaits_size(true, true, false));
    assert!(!loupe::awaits_size(false, true, false));
}
#[test]
fn photo_info_of_folder_photos_is_read_once_and_kept() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::new(300, 200).save(folder.join("a.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    let id = library.session.photos()[0].id;
    library.wait_for_availability();
    let started = std::time::Instant::now();
    while library.session.reading_photo_info() {
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        library.poll_photo_info();
        std::thread::yield_now();
    }
    library.select(Some(id));
    let info = library.active_info().unwrap();
    assert_eq!(info.dimensions_text().as_deref(), Some("300 × 200"));
    // Kept: nothing is left to read on the next open.
    assert!(library.session.catalog().photos_to_read_info()?.is_empty());
    Ok(())
}
#[test]
fn compare_shows_the_select_beside_a_candidate() -> Result<()> {
    use crate::app::library::photo_metadata::Edit;
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let ids = ids_of(&library);
    // The active photo beside the next one selected with it.
    library.click(ids[1], egui::Modifiers::NONE);
    library.click(ids[3], egui::Modifiers::COMMAND);
    library.click(ids[1], egui::Modifiers::NONE);
    library.open_compare();
    assert!(library.compare_open() && library.edits_active_only());
    assert_eq!(
        (library.ui.compare.select, library.ui.compare.candidate),
        (Some(ids[1]), Some(ids[3]))
    );
    // Arrows move the candidate past the select, and stop at the ends.
    library.step_candidate(-1);
    assert_eq!(library.ui.compare.candidate, Some(ids[2]));
    library.step_candidate(-1);
    assert_eq!(library.ui.compare.candidate, Some(ids[0]));
    library.step_candidate(-1);
    assert_eq!(library.ui.compare.candidate, Some(ids[0]));
    assert_eq!(library.selected(), Some(ids[0]));
    assert_eq!(library.selected_ids(), [ids[0], ids[1]]);
    // Rating keys go to the active photo; Shift moves the candidate on.
    library.edit_compared(Edit::Rating(4), true)?;
    assert_eq!(library.photo(ids[0]).unwrap().rating, 4);
    assert_eq!(library.photo(ids[1]).unwrap().rating, 0);
    assert_eq!(library.ui.compare.candidate, Some(ids[2]));
    // Down swaps, keeping the active photo; Up makes the candidate the select.
    library.swap_compare();
    assert_eq!(
        (library.ui.compare.select, library.ui.compare.candidate),
        (Some(ids[2]), Some(ids[1]))
    );
    assert_eq!(library.selected(), Some(ids[2]));
    library.make_select();
    assert_eq!(
        (library.ui.compare.select, library.ui.compare.candidate),
        (Some(ids[1]), Some(ids[2]))
    );
    // E opens the active photo in the Loupe; C from there compares again.
    library.open_loupe();
    assert!(library.loupe_open() && !library.compare_open());
    library.open_compare();
    assert!(!library.loupe_open() && library.compare_open());
    library.show_grid();
    assert!(!library.compare_open());
    assert_eq!(library.selected_ids().len(), 2);
    // Photos another source or filter hides give way to ones shown: the
    // candidate to the next photo, the select to the candidate.
    library.open_compare();
    library.ui.compare.candidate = Some(ids[3]);
    library.filters.query = "c.RAF".into();
    library.filter();
    assert_eq!(library.keep_compared_shown(), Some(ids[2]));
    assert_eq!(library.ui.compare.candidate, None);
    library.filters.query.clear();
    library.filter();
    library.ui.compare.select = Some(ids[0]);
    library.ui.compare.candidate = Some(ids[2]);
    library.filters.query = "c.RAF".into();
    library.filter();
    assert_eq!(library.keep_compared_shown(), Some(ids[2]));
    library.filters.query.clear();
    library.filter();
    library.show_grid();
    // With one photo shown there is nothing to compare it with.
    library.filters.query = "a.RAF".into();
    library.filter();
    library.open_compare();
    assert_eq!(library.ui.compare.candidate, None);
    Ok(())
}
#[test]
fn compare_follows_edits_sources_and_other_commands() -> Result<()> {
    use crate::app::library::photo_metadata::Edit;
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    // Rejecting the select with Shift under an Unflagged filter: it gives
    // way to the candidate, beside the next photo, without skipping one.
    library.filters.flags = [0].into();
    library.filter();
    library.edit_compared(Edit::Flag(-1), true)?;
    assert_eq!(
        (library.ui.compare.select, library.ui.compare.candidate),
        (Some(ids[1]), Some(ids[2]))
    );
    // An active candidate promoted to the select stays active.
    library.step_candidate(1);
    library.step_candidate(-1);
    assert_eq!(library.selected(), Some(ids[2]));
    library.filters.collection = Some(crate::catalog::CollectionId(1));
    library.filters.members = [ids[2], ids[3]].into();
    library.filter();
    assert_eq!(library.keep_compared_shown(), Some(ids[2]));
    assert_eq!(library.ui.compare.candidate, Some(ids[3]));
    assert_eq!(library.ui.compare.active, super::compare::Side::Select);
    assert_eq!(library.selected(), Some(ids[2]));
    // A source with neither photo seeds Compare from what it shows.
    library.filters.members = [ids[0], ids[1]].into();
    library.filter();
    assert_eq!(library.keep_compared_shown(), Some(ids[1]));
    library.filters.collection = None;
    library.filters.flags.clear();
    library.filter();
    // A selection another command makes, such as a new virtual copy, is
    // followed beside the select.
    let select = library.keep_compared_shown();
    let copy = library.create_virtual_copy(ids[1])?.value;
    assert_eq!(library.keep_compared_shown(), select);
    assert_eq!(library.ui.compare.candidate, Some(copy));
    assert_eq!(library.selected(), Some(copy));
    Ok(())
}
#[test]
fn a_compare_edit_keeps_the_select_and_records_where_it_left() -> Result<()> {
    use crate::app::library::photo_metadata::Edit;
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    library.filters.flags = [0].into();
    library.filter();
    // B, the active candidate, is rejected and hidden: A stays the select.
    library.step_candidate(1);
    library.step_candidate(-1);
    library.edit_compared(Edit::Flag(-1), false)?;
    assert_eq!(
        (library.ui.compare.select, library.ui.compare.candidate),
        (Some(ids[0]), Some(ids[2]))
    );
    // Shift on a shown candidate: the undo log has the pair it moved to.
    library.edit_compared(Edit::Rating(3), true)?;
    assert_eq!(library.ui.compare.candidate, Some(ids[3]));
    let command = library.take_done().pop().unwrap();
    assert_eq!(command.place_after, library.place());
    // Undo and redo return to the pairs, select and candidate as they were.
    library.go_to_place(&command.place_before);
    library.keep_compared_shown();
    assert_eq!(
        (library.ui.compare.select, library.ui.compare.candidate),
        (Some(ids[0]), Some(ids[2]))
    );
    assert_eq!(library.selected(), Some(ids[2]));
    library.go_to_place(&command.place_after);
    library.keep_compared_shown();
    assert_eq!(
        (library.ui.compare.select, library.ui.compare.candidate),
        (Some(ids[0]), Some(ids[3]))
    );
    // An edit made elsewhere, as from a filmstrip menu, keeps the select.
    library.edit_photos(&[ids[3]], Edit::Flag(-1), false)?;
    library.keep_compared_shown();
    assert_eq!(library.ui.compare.select, Some(ids[0]));
    assert_eq!(library.ui.compare.candidate, Some(ids[2]));
    Ok(())
}
#[test]
fn survey_shows_the_selection_and_rates_the_active_photo() -> Result<()> {
    use crate::app::library::photo_metadata::Edit;
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let ids = ids_of(&library);
    library.click(ids[0], egui::Modifiers::NONE);
    library.click(ids[2], egui::Modifiers::SHIFT);
    library.open_survey();
    assert!(library.survey_open() && library.edits_active_only());
    assert_eq!(library.surveyed(), ids[..3]);
    // Arrows move the active photo among the photos surveyed, and stop.
    library.step_surveyed(-1);
    assert_eq!(library.selected(), Some(ids[1]));
    library.step_surveyed(-5);
    assert_eq!(library.selected(), Some(ids[0]));
    // Keys rate the active photo alone; Shift moves on.
    library.edit_shown(Edit::Rating(2), true)?;
    assert_eq!(library.photo(ids[0]).unwrap().rating, 2);
    assert_eq!(library.photo(ids[1]).unwrap().rating, 0);
    assert_eq!(library.selected(), Some(ids[1]));
    // A reject the filter hides leaves the survey; the next photo is active.
    library.filters.flags = [0].into();
    library.filter();
    library.edit_shown(Edit::Flag(-1), false)?;
    assert_eq!(library.surveyed(), [ids[0], ids[2]]);
    assert_eq!(library.selected(), Some(ids[2]));
    library.filters.flags.clear();
    library.filter();
    // Taking a photo out keeps at least one.
    library.drop_surveyed(ids[2]);
    assert_eq!(library.surveyed(), [ids[0]]);
    library.drop_surveyed(ids[0]);
    assert_eq!(library.surveyed(), [ids[0]]);
    // The other views close Survey, and G returns to the grid.
    library.open_compare();
    assert!(!library.survey_open() && library.compare_open());
    library.open_survey();
    library.open_loupe();
    assert!(!library.survey_open() && library.loupe_open());
    library.open_survey();
    library.show_grid();
    assert!(!library.survey_open() && !library.edits_active_only());
    Ok(())
}
#[test]
fn a_filter_hiding_the_active_candidate_passes_its_role_on() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF"])?;
    let ids = ids_of(&library);
    library
        .session
        .catalog_mut_for_tests()
        .set_metadata(ids[1], 0, -1, "")?;
    library.refresh()?;
    library.wait_for_availability();
    library.select(Some(ids[0]));
    library.open_compare();
    library.step_candidate(1);
    library.step_candidate(-1);
    assert_eq!(library.selected(), Some(ids[1]));
    // The sidebar's filter hides rejects: the next photo takes B's place,
    // and its role, so the next rating goes to it.
    library.filters.flags = [0, 1].into();
    library.filter();
    library.keep_compared_shown();
    assert_eq!(
        (library.ui.compare.select, library.ui.compare.candidate),
        (Some(ids[0]), Some(ids[2]))
    );
    assert_eq!(library.ui.compare.active, super::compare::Side::Candidate);
    Ok(())
}
#[test]
fn compare_follows_a_restored_place_that_hides_its_active_photo() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let ids = ids_of(&library);
    for id in [ids[0], ids[1], ids[3]] {
        library
            .session
            .catalog_mut_for_tests()
            .set_metadata(id, 1, 0, "")?;
    }
    library.refresh()?;
    library.wait_for_availability();
    library.select(Some(ids[0]));
    library.open_compare();
    library.step_candidate(1);
    library.keep_compared_shown();
    assert_eq!(library.selected(), Some(ids[2]));
    // Undo returns to a filter that hides C, with D selected.
    let mut place = library.place();
    place.filters.rating = Some(1);
    place.selection = Default::default();
    place.selection.selected = [ids[3]].into();
    place.selection.active = Some(ids[3]);
    library.go_to_place(&place);
    library.keep_compared_shown();
    assert_eq!(
        (library.ui.compare.select, library.ui.compare.candidate),
        (Some(ids[0]), Some(ids[3]))
    );
    assert_eq!(library.ui.compare.active, super::compare::Side::Candidate);
    Ok(())
}
#[test]
fn compare_follows_a_restored_place_within_its_pair() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF"])?;
    let ids = ids_of(&library);
    for id in [ids[0], ids[1]] {
        library
            .session
            .catalog_mut_for_tests()
            .set_metadata(id, 1, 0, "")?;
    }
    library.refresh()?;
    library.wait_for_availability();
    library.select(Some(ids[0]));
    library.open_compare();
    library.step_candidate(1);
    library.keep_compared_shown();
    assert_eq!(library.selected(), Some(ids[2]));
    // Undo restores A alone, under a filter that hides C: A is active.
    let mut place = library.place();
    place.filters.rating = Some(1);
    place.selection = Default::default();
    place.selection.selected = [ids[0]].into();
    place.selection.active = Some(ids[0]);
    library.go_to_place(&place);
    library.keep_compared_shown();
    assert_eq!(library.ui.compare.select, Some(ids[0]));
    assert_eq!(library.ui.compare.active, super::compare::Side::Select);
    Ok(())
}
#[test]
fn compare_follows_the_master_after_removing_its_copy() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF"])?;
    let ids = ids_of(&library);
    let copy = library.create_virtual_copy(ids[0])?.value;
    library.select(Some(ids[0]));
    library.open_compare();
    library.ui.compare.candidate = Some(copy);
    library.step_candidate(1);
    library.step_candidate(-1);
    library.keep_compared_shown();
    assert_eq!(library.selected(), Some(copy));
    library.remove_virtual_copy(copy)?;
    library.keep_compared_shown();
    assert_eq!(library.ui.compare.select, Some(ids[0]));
    assert_eq!(library.ui.compare.active, super::compare::Side::Select);
    Ok(())
}
#[test]
fn a_large_survey_shows_the_photos_up_to_the_active_one() -> Result<()> {
    let names: Vec<String> = (0..52).map(|i| format!("{i:02}.RAF")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (_directory, mut library) = library_of(&names)?;
    let ids = ids_of(&library);
    library.select_all();
    library.make_active(ids[50]);
    library.open_survey();
    assert_eq!(library.shown_surveyed(), ids[3..51]);
    library.step_surveyed(1);
    assert_eq!(library.shown_surveyed(), ids[4..52]);
    library.make_active(ids[0]);
    assert_eq!(library.shown_surveyed(), ids[..48]);
    Ok(())
}
#[test]
fn grid_cells_cycle_through_lightrooms_styles() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::new(300, 200).save(folder.join("a.png"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    library.wait_for_availability();
    let started = std::time::Instant::now();
    while library.session.reading_photo_info() {
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_photo_info();
    }
    // Expanded cells add a line of details: dimensions and format.
    let photo = library.session.photos()[0].clone();
    assert_eq!(library.cell_details(&photo), "300 × 200 · PNG");
    assert_eq!(cell::Style::Expanded.height(200.), 216.);
    assert_eq!(cell::Style::Plain.height(200.), 200.);
    // J cycles Compact, Expanded and Photos Only.
    let mut style = cell::Style::default();
    for expected in [
        cell::Style::Expanded,
        cell::Style::Plain,
        cell::Style::Compact,
    ] {
        style = style.next();
        assert_eq!(style, expected);
    }
    Ok(())
}
#[test]
fn photos_sort_in_lightrooms_orders() -> Result<()> {
    use super::sort::Sort;
    let (_directory, mut library) = library_of(&["b10.RAF", "a.NEF", "b9.RAF"])?;
    let id = |library: &Library, name: &str| {
        library
            .session
            .photos()
            .iter()
            .find(|p| p.filename == name)
            .unwrap()
            .id
    };
    let (b10, a, b9) = (
        id(&library, "b10.RAF"),
        id(&library, "a.NEF"),
        id(&library, "b9.RAF"),
    );
    library
        .session
        .catalog_mut_for_tests()
        .set_metadata(b10, 2, 1, "Green")?;
    library
        .session
        .catalog_mut_for_tests()
        .set_metadata(a, 5, -1, "")?;
    library
        .session
        .catalog_mut_for_tests()
        .set_metadata(b9, 0, 0, "Red")?;
    library.refresh()?;
    library.wait_for_availability();
    let order = |library: &mut Library, sort| {
        library.filters.sort = sort;
        library.filter();
        ids_of(library)
    };
    assert_eq!(order(&mut library, Sort::Rating), [b9, b10, a]);
    assert_eq!(order(&mut library, Sort::Pick), [a, b9, b10]);
    assert_eq!(order(&mut library, Sort::LabelColor), [b9, b10, a]);
    assert_eq!(order(&mut library, Sort::FileName), [a, b9, b10]);
    assert_eq!(order(&mut library, Sort::Extension), [a, b10, b9]);
    assert_eq!(order(&mut library, Sort::AddedOrder), {
        let mut added = [b10, a, b9];
        added.sort();
        added
    });
    // Reversed, the other way round, with photos alike still in capture
    // order.
    library.filters.reverse = true;
    assert_eq!(order(&mut library, Sort::Rating), [a, b10, b9]);
    assert_eq!(order(&mut library, Sort::Extension), [b10, b9, a]);
    library.filters.reverse = false;
    // Edit time: photos never edited first, then by when.
    let path = library.photo(b9).unwrap().path.clone();
    library.session.save_edit(
        b9,
        &path,
        &crate::storage::Identity::read(&path)?,
        &crate::model::recipe::Recipe::default(),
        &Default::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    library.sort_keys = None;
    assert_eq!(order(&mut library, Sort::EditTime).last(), Some(&b9));
    Ok(())
}
#[test]
fn the_library_layout_is_kept_and_returned_to() -> Result<()> {
    use super::filter::{EditStatus, Kind, Label, RatingOp};
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF"])?;
    let ids = ids_of(&library);
    library.filters.sort = super::sort::Sort::FileName;
    library.filters.edit = EditStatus::Unedited;
    library.filters.reverse = true;
    library.filters.flags = [0, 1].into();
    library.filters.rating = Some(2);
    library.filters.rating_op = RatingOp::AtMost;
    library.filters.labels = [Label::Color("Red".into()), Label::None].into();
    library.filters.kind = Kind::Masters;
    library.filters.enabled = false;
    library.ui.cell_style = cell::Style::Expanded;
    library.ui.thumb_size = 240.;
    library.filter();
    library.select(Some(ids[1]));
    library.open_survey();
    let layout = library.layout();
    // Through the session file and back.
    let saved: crate::app::preferences::session::LibraryLayout =
        serde_json::from_str(&serde_json::to_string(&layout)?)?;
    let (_other, mut restored) = library_of(&["a.RAF", "b.RAF", "c.RAF"])?;
    let second = ids_of(&restored)[1];
    restored.select(Some(second));
    restored.apply_layout(&saved);
    assert_eq!(restored.layout(), layout);
    assert!(restored.survey_open());
    // A layout from another version keeps what it can.
    let partial: crate::app::preferences::session::LibraryLayout =
        serde_json::from_str(r#"{"sort": "rating", "view": "lightbox", "cell_style": "?"}"#)?;
    restored.apply_layout(&partial);
    assert_eq!(restored.filters.sort, super::sort::Sort::Rating);
    assert_eq!(restored.ui.cell_style, cell::Style::Compact);
    Ok(())
}
/// The People view comes back when the Library opens again though no photo is shown
/// (the filter matches none): it shows people, not photos.
#[test]
fn the_people_view_is_returned_to_without_a_photo_shown() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    library.filters.rating = Some(5);
    library.filter();
    assert!(library.visible.is_empty());
    library.open_people();
    let layout = library.layout();
    let (_other, mut restored) = library_of(&["a.RAF"])?;
    restored.apply_layout(&layout);
    assert!(restored.people_open());
    Ok(())
}
#[test]
fn typed_keywords_follow_lightroom_s_separators() -> Result<()> {
    use super::descriptive::parse_keywords;
    assert_eq!(
        parse_keywords("Kraków < Poland < Places, Smith ,")?,
        vec![
            vec!["Places".to_string(), "Poland".into(), "Kraków".into()],
            vec!["Smith".to_string()],
        ]
    );
    // As Lightroom also takes them: parents first after ">", or joined by "|".
    assert_eq!(
        parse_keywords("Places > Poland > Kraków, Places|Poland < World")?,
        [
            vec!["Places", "Poland", "Kraków"],
            vec!["World", "Places", "Poland"]
        ]
    );
    assert!(parse_keywords("a||b").is_err());
    assert!(parse_keywords("Child < ").is_err());
    Ok(())
}
#[test]
fn a_mixed_field_left_alone_changes_nothing_and_typing_replaces_it_on_all() -> Result<()> {
    use crate::metadata::{LangAlt, TextField, Value};
    let (_dir, mut library) = library_of(&["a.ARW", "b.ARW"])?;
    let ids: Vec<PhotoId> = library.session.photos().iter().map(|p| p.id).collect();
    library
        .session
        .catalog_mut_for_tests()
        .set_text(&ids[..1], TextField::Title, "Only a")?;
    library.selection.selected = ids.iter().copied().collect();
    library.selection.active = Some(ids[0]);
    library.sync_fields();
    assert_eq!(library.ui.fields.drafts.title, "");
    // Leaving the field without typing.
    library.commit_fields()?;
    assert!(library.take_descriptive_done().is_empty());
    assert_eq!(library.session.catalog().descriptive(ids[1])?.title, None);
    // Typing then moving the selection saves it for the photos it was typed for.
    library.ui.fields.drafts.title = "Both".into();
    library.selection.selected = [ids[1]].into();
    library.selection.active = Some(ids[1]);
    library.sync_fields();
    for id in &ids {
        assert_eq!(
            library.session.catalog().descriptive(*id)?.title,
            Some(Value::Set(LangAlt::new("Both")))
        );
    }
    assert_eq!(library.take_descriptive_done().len(), 1);
    assert_eq!(library.ui.fields.targets, vec![ids[1]]);
    Ok(())
}
#[test]
fn a_note_typed_in_the_panel_is_saved_for_the_selection_as_one_step() -> Result<()> {
    let (_dir, mut library) = library_of(&["a.ARW", "b.ARW"])?;
    let ids: Vec<PhotoId> = library.session.photos().iter().map(|p| p.id).collect();
    library
        .session
        .catalog_mut_for_tests()
        .set_note(&ids[..1], "Only a")?;
    library.selection.selected = ids.iter().copied().collect();
    library.selection.active = Some(ids[0]);
    library.sync_fields();
    // Mixed: nothing to show, and leaving it alone changes nothing.
    assert_eq!(library.ui.fields.drafts.note, "");
    library.commit_fields()?;
    assert!(library.take_descriptive_done().is_empty());
    assert_eq!(library.session.catalog().note(ids[1])?, "");
    library.ui.fields.drafts.note = "Both, for the album  ".into();
    library.commit_fields()?;
    for id in &ids {
        assert_eq!(library.session.catalog().note(*id)?, "Both, for the album");
    }
    let done = library.take_descriptive_done();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].summary, "2 photos · Note");
    library.restore_descriptive(&done[0].before, &done[0].after, &[])?;
    assert_eq!(library.session.catalog().note(ids[0])?, "Only a");
    assert_eq!(library.session.catalog().note(ids[1])?, "");
    Ok(())
}

/// A screen reader hears what the ⓘ beside the note says with the field.
#[test]
fn the_note_field_tells_a_screen_reader_where_the_note_stays() -> Result<()> {
    let (_dir, mut library) = library_of(&["a.ARW"])?;
    let id = library.session.photos()[0].id;
    library.select(Some(id));
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| library.metadata_fields(ui));
    output.textures_delta.clear();
    let tree = output.platform_output.accesskit_update.expect("on");
    let note = tree
        .nodes
        .iter()
        .find(|(_, n)| {
            n.label() == Some("Note") && n.role() == egui::accesskit::Role::MultilineTextInput
        })
        .map(|(_, n)| n.description())
        .expect("the Note field");
    assert_eq!(
        note,
        Some("Kept in the catalog only, never in exported photos")
    );
    Ok(())
}

/// The Metadata panel with a note under the caption.
#[test]
fn shots_of_the_note_field() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("a.RAF"), b"synthetic raw")?;
    let catalog = directory.path().join("shots.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&folder)?;
    crate::app::ui::shots::shot(
        "metadata-note",
        egui::vec2(320., 230.),
        move |e, ctx| {
            let mut library = crate::app::library::Library::load(&catalog, ctx.clone()).unwrap();
            let ids: Vec<_> = library.session.photos().iter().map(|p| p.id).collect();
            let cat = library.session.catalog_mut_for_tests();
            cat.set_text(
                &ids,
                crate::metadata::TextField::Caption,
                "Dawn over the harbour",
            )
            .unwrap();
            cat.set_note(&ids, "Ask Anna which crop goes in the album")
                .unwrap();
            library.select(Some(ids[0]));
            e.set_library(library);
        },
        |e, ctx| {
            crate::app::ui::shots::panel(ctx, 300., |ui| {
                e.library_host().unwrap().metadata_fields(ui);
            });
        },
    );
    Ok(())
}

/// Library Grid (`+JPEG`) and Metadata panel (`Sidecar Files`) with paired
/// RAW+JPEG and audio sidecars.
#[test]
fn shots_of_paired_sidecars_in_library() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("IMG_0001.CR3"), b"synthetic raw 1")?;
    std::fs::write(folder.join("IMG_0001.JPG"), b"synthetic jpg 1")?;
    std::fs::write(folder.join("IMG_0001.WAV"), b"synthetic wav 1")?;
    std::fs::write(folder.join("IMG_0002.CR3"), b"synthetic raw 2")?;
    let catalog = directory.path().join("shots.rawmakase");
    let mut cat = crate::catalog::Catalog::create(&catalog)?;
    cat.add_folder(&folder)?;
    let raw1 = cat
        .photos()?
        .into_iter()
        .find(|p| p.filename == "IMG_0001.CR3")
        .unwrap()
        .id;
    cat.db_mut_for_tests().execute(
        "INSERT INTO photo_sidecars(photo, extension) VALUES (?1, 'WAV')",
        [raw1.0],
    )?;
    let _vc = cat.create_virtual_copy(raw1)?;
    drop(cat);

    crate::app::ui::shots::shot(
        "library-paired-sidecars-metadata",
        egui::vec2(320., 720.),
        move |e, ctx| {
            let mut library = crate::app::library::Library::load(&catalog, ctx.clone()).unwrap();
            library.select(Some(raw1));
            e.set_library(library);
        },
        |e, ctx| {
            let palette = crate::app::ui::theme::palette(ctx);
            let mut ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::new("paired-sidecars-metadata-shot"),
                egui::UiBuilder::new()
                    .layer_id(egui::LayerId::background())
                    .max_rect(ctx.content_rect()),
            );
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(palette.tone(crate::app::ui::design::Tone::PANEL))
                        .inner_margin(crate::app::ui::design::inset::PANEL),
                )
                .show(&mut ui, |ui| {
                    e.library_host().unwrap().info_panel(ui, |_| {});
                });
        },
    );

    let catalog2 = directory.path().join("shots.rawmakase");
    crate::app::ui::shots::shot(
        "library-paired-sidecars-grid",
        egui::vec2(760., 320.),
        move |e, ctx| {
            let mut library = crate::app::library::Library::load(&catalog2, ctx.clone()).unwrap();
            library.select(Some(raw1));
            e.set_library(library);
        },
        |e, ctx| {
            let mut ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::new("paired-sidecars-grid-shot"),
                egui::UiBuilder::new()
                    .layer_id(egui::LayerId::background())
                    .max_rect(ctx.content_rect()),
            );
            egui::CentralPanel::default().show(&mut ui, |ui| {
                let mut host = e.library_host().unwrap();
                let mut zoom = crate::app::view::navigator::Zoom::default();
                host.grid(
                    ui,
                    &mut zoom,
                    false,
                    None,
                    Default::default(),
                    Default::default(),
                );
            });
        },
    );
    Ok(())
}

#[test]
fn a_descriptive_edit_is_one_command_that_restores_each_photo() -> Result<()> {
    use super::descriptive::DescriptiveEdit;
    use crate::metadata::{TextField, Value};
    let (_dir, mut library) = library_of(&["a.ARW", "b.ARW"])?;
    let ids: Vec<PhotoId> = library.session.photos().iter().map(|p| p.id).collect();
    library
        .session
        .catalog_mut_for_tests()
        .set_text(&ids[1..], TextField::Copyright, "")?;
    library.edit_descriptive(
        &ids,
        DescriptiveEdit::AddKeywords(vec![vec!["Places".into(), "City".into()]]),
    )?;
    library.edit_descriptive(
        &ids,
        DescriptiveEdit::Text(TextField::Copyright, "© Example".into()),
    )?;
    library.edit_descriptive(&ids, DescriptiveEdit::Creators(vec![]))?;
    let done = library.take_descriptive_done();
    assert_eq!(done.len(), 3);
    assert!(
        library
            .session
            .photos()
            .iter()
            .all(|p| p.keywords == ["City < Places"])
    );
    for command in done.iter().rev() {
        library.restore_descriptive(&command.before, &command.after, &command.ratings_before)?;
    }
    assert_eq!(
        library.session.catalog().descriptive(ids[0])?,
        Default::default()
    );
    assert_eq!(
        library.session.catalog().descriptive(ids[1])?.copyright,
        Some(Value::Cleared)
    );
    assert!(
        library
            .session
            .photos()
            .iter()
            .all(|p| p.keywords.is_empty())
    );
    // Removing a keyword only some photos have, from all of them.
    let city = library
        .session
        .catalog_mut_for_tests()
        .keyword_at(&["City".into()])?;
    library
        .session
        .catalog_mut_for_tests()
        .add_keyword(&ids[..1], city)?;
    library.edit_descriptive(&ids, DescriptiveEdit::RemoveKeyword(city))?;
    assert!(library.session.catalog().keywords(ids[0])?.is_empty());
    Ok(())
}
#[test]
fn a_draft_that_fails_to_save_stays_with_its_photos() -> Result<()> {
    let (_dir, mut library) = library_of(&["a.ARW", "b.ARW"])?;
    let ids: Vec<PhotoId> = library.session.photos().iter().map(|p| p.id).collect();
    library.selection.selected = [ids[0]].into();
    library.selection.active = Some(ids[0]);
    library.sync_fields();
    library.ui.fields.drafts.title = "For a".into();
    // A write that fails, as on a full disk.
    library.session.catalog().fail_metadata_writes()?;
    library.selection.selected = [ids[1]].into();
    library.selection.active = Some(ids[1]);
    library.sync_fields();
    assert_eq!(library.ui.fields.targets, vec![ids[0]]);
    assert_eq!(library.ui.fields.drafts.title, "For a");
    Ok(())
}
#[test]
fn a_keyword_being_typed_is_dropped_when_the_selection_moves() -> Result<()> {
    let (_dir, mut library) = library_of(&["a.ARW", "b.ARW"])?;
    let ids: Vec<PhotoId> = library.session.photos().iter().map(|p| p.id).collect();
    library.selection.selected = [ids[0]].into();
    library.selection.active = Some(ids[0]);
    library.sync_fields();
    library.ui.fields.keyword_entry = "Typed for a".into();
    library.selection.selected = [ids[1]].into();
    library.selection.active = Some(ids[1]);
    library.sync_fields();
    assert!(library.ui.fields.keyword_entry.is_empty());
    Ok(())
}
#[test]
fn read_metadata_from_files_is_one_command_that_undo_reverses() -> Result<()> {
    use crate::metadata::{LangAlt, TextField, Value};
    let (dir, mut library) = library_of(&["a.ARW"])?;
    let id = library.session.photos()[0].id;
    library
        .session
        .catalog_mut_for_tests()
        .set_text(&[id], TextField::Title, "My edit")?;
    library
        .session
        .catalog_mut_for_tests()
        .set_metadata(id, 1, 0, "Blue")?;
    library.session.photos_mut_for_tests()[0].rating = 1;
    library.session.photos_mut_for_tests()[0].label = "Blue".into();
    std::fs::write(
        dir.path().join("photos/a.ARW.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
        <rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"
          xmlns:xmp="http://ns.adobe.com/xap/1.0/" dc:title="From the file" xmp:Rating="5" xmp:Label="Red"/>
        </rdf:RDF></x:xmpmeta>"#,
    )?;
    library.read_metadata_from_files(&[id], Default::default(), Default::default())?;
    // Read in the background, then written.
    while library.reread.is_some() {
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_reread();
    }
    assert_eq!(
        library.session.catalog().descriptive(id)?.title,
        Some(Value::Set(LangAlt::new("From the file")))
    );
    assert_eq!(
        (
            library.session.photos()[0].rating,
            library.session.photos()[0].label.as_str()
        ),
        (5, "Red")
    );
    let done = library.take_descriptive_done();
    assert_eq!(done.len(), 1);
    library.restore_descriptive(&done[0].before, &done[0].after, &done[0].ratings_before)?;
    assert_eq!(
        library.session.catalog().descriptive(id)?.title,
        Some(Value::Set(LangAlt::new("My edit")))
    );
    assert_eq!(
        (
            library.session.photos()[0].rating,
            library.session.photos()[0].label.as_str()
        ),
        (1, "Blue")
    );
    Ok(())
}
#[test]
fn emptying_a_mixed_field_after_typing_clears_it_on_every_photo() -> Result<()> {
    use crate::metadata::{TextField, Value};
    let (_dir, mut library) = library_of(&["a.ARW", "b.ARW"])?;
    let ids: Vec<PhotoId> = library.session.photos().iter().map(|p| p.id).collect();
    library
        .session
        .catalog_mut_for_tests()
        .set_text(&ids[..1], TextField::Title, "Only a")?;
    library.selection.selected = ids.iter().copied().collect();
    library.selection.active = Some(ids[0]);
    library.sync_fields();
    // Typed, then deleted again.
    library.ui.fields.drafts.title = String::new();
    library.ui.fields.mark_title_edited_for_tests();
    library.commit_fields()?;
    for id in &ids {
        assert_eq!(
            library.session.catalog().descriptive(*id)?.title,
            Some(Value::Cleared)
        );
    }
    Ok(())
}
#[test]
fn the_same_photos_in_another_order_keep_what_is_typed() -> Result<()> {
    let (_dir, mut library) = library_of(&["a.ARW", "b.ARW"])?;
    let ids: Vec<PhotoId> = library.session.photos().iter().map(|p| p.id).collect();
    library.selection.selected = ids.iter().copied().collect();
    library.selection.active = Some(ids[0]);
    library.sync_fields();
    library.ui.fields.keyword_entry = "Typed".into();
    library.visible.reverse();
    library.sync_fields();
    assert_eq!(library.ui.fields.keyword_entry, "Typed");
    Ok(())
}
#[test]
fn a_draft_in_a_hidden_section_is_saved_when_the_values_are_read_again() -> Result<()> {
    use crate::metadata::{LangAlt, Value};
    let (_dir, mut library) = library_of(&["a.ARW"])?;
    let id = library.session.photos()[0].id;
    library.selection.selected = [id].into();
    library.selection.active = Some(id);
    library.sync_fields();
    library.ui.fields.drafts.title = "Typed".into();
    // A keyword added meanwhile reads the values again.
    library.edit_descriptive(
        &[id],
        super::descriptive::DescriptiveEdit::AddKeywords(vec![vec!["K".into()]]),
    )?;
    library.sync_fields();
    assert_eq!(
        library.session.catalog().descriptive(id)?.title,
        Some(Value::Set(LangAlt::new("Typed")))
    );
    assert_eq!(library.ui.fields.drafts.title, "Typed");
    // Read again without typing, nothing more is saved.
    let done = library.take_descriptive_done().len();
    library.ui.fields.reload();
    library.sync_fields();
    assert!(library.take_descriptive_done().is_empty());
    assert_eq!(done, 2);
    Ok(())
}
#[test]
fn a_saved_draft_is_not_saved_again_after_undo() -> Result<()> {
    let (_dir, mut library) = library_of(&["a.ARW"])?;
    let id = library.session.photos()[0].id;
    library.selection.selected = [id].into();
    library.selection.active = Some(id);
    library.sync_fields();
    library.ui.fields.drafts.title = "Typed".into();
    library.commit_fields()?;
    let done = library.take_descriptive_done();
    assert_eq!(done.len(), 1);
    // Undone with the panel hidden: the old draft isn't saved again.
    library.restore_descriptive(&done[0].before, &done[0].after, &done[0].ratings_before)?;
    library.commit_fields()?;
    assert!(library.take_descriptive_done().is_empty());
    assert_eq!(library.session.catalog().descriptive(id)?.title, None);
    Ok(())
}
#[test]
fn develop_filmstrip_cmd_and_shift_select_while_the_open_photo_stays_active() -> anyhow::Result<()>
{
    let (_d, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let ids = library.shown();
    library.select(Some(ids[1]));
    // A plain click is left to Develop, which opens the photo.
    assert!(!library.develop_select(ids[2], Some(ids[1]), egui::Modifiers::NONE));
    assert!(library.develop_select(ids[3], Some(ids[1]), egui::Modifiers::COMMAND));
    assert_eq!(library.selected(), Some(ids[1]));
    assert_eq!(library.selected_photos(), [ids[1], ids[3]]);
    // Cmd on a selected photo takes it out again; the open one stays.
    library.develop_select(ids[3], Some(ids[1]), egui::Modifiers::COMMAND);
    assert_eq!(library.selected_photos(), [ids[1]]);
    library.develop_select(ids[3], Some(ids[1]), egui::Modifiers::SHIFT);
    assert_eq!(library.selected(), Some(ids[1]));
    assert_eq!(library.selected_photos(), ids[1..]);
    Ok(())
}

#[test]
fn a_copy_made_while_previous_import_is_shown_is_shown() -> Result<()> {
    let (_d, mut e, ids) = crate::app::testing::editor_with_catalog(&["a.RAF", "b.RAF"])?;
    let library = e.core.library.as_mut().unwrap();
    // Adding the folder was the last import.
    library.show_previous_import();
    assert_eq!(library.shown().len(), 2);
    let copy = library.create_virtual_copy(ids[0])?.value;
    assert_eq!(library.selected(), Some(copy));
    assert!(library.shown().contains(&copy));
    Ok(())
}

#[test]
fn develop_select_all_takes_every_shown_photo_with_the_open_one_active() -> anyhow::Result<()> {
    let (_d, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let ids = library.shown();
    library.select(Some(ids[2]));
    library.develop_select_all(Some(ids[2]));
    // Every shown photo is selected, and the open one is still the active photo.
    assert_eq!(library.selected_photos(), ids);
    assert_eq!(library.selected(), Some(ids[2]));
    Ok(())
}

#[test]
fn the_sidebar_builds_its_trees_once_until_the_lists_change() -> Result<()> {
    // The sidebar draws in Develop too, every frame while a slider moves: its
    // folder and collection trees are not rebuilt from the lists each time.
    let (_dir, mut library) = library_of(&["a.RAF", "b.RAF"])?;
    let ctx = egui::Context::default();
    let frame = |library: &mut Library| {
        let mut output = ctx.run_ui(Default::default(), |ui| {
            egui::Panel::left("sidebar").show(ui, |ui| library.sidebar(ui));
        });
        output.textures_delta.clear();
        library
            .ui
            .sidebar_trees
            .clone()
            .expect("the sidebar's trees")
    };
    // Once the drives the roots are on are found, which may move them.
    frame(&mut library);
    library.volumes.wait();
    let first = frame(&mut library);
    assert!(std::sync::Arc::ptr_eq(&first, &frame(&mut library)));
    // A photo added to a collection, which reads no lists again, shows.
    let quick = library.session.ensure_quick_collection()?;
    let built = frame(&mut library);
    assert!(!std::sync::Arc::ptr_eq(&first, &built));
    let id = library.session.photos()[0].id;
    library.session.change_collection(quick, &[id], &[])?;
    let changed = frame(&mut library);
    assert!(!std::sync::Arc::ptr_eq(&built, &changed));
    // So does a read of the lists, whatever it changed.
    library.session.reload()?;
    assert!(!std::sync::Arc::ptr_eq(&changed, &frame(&mut library)));
    Ok(())
}

#[test]
fn two_disks_given_one_drive_letter_show_as_two_drives() -> Result<()> {
    // #891: a disk detached from F: and another given F: showed as one F:,
    // holding both disks' folders. Unlabelled, both are named F:.
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("library.rawmakase");
    let mut catalog = Catalog::create(&path)?;
    for folder in ["Holiday", "Wedding"] {
        let folder = directory.path().join(folder);
        std::fs::create_dir(&folder)?;
        std::fs::write(folder.join("a.RAF"), b"synthetic raw")?;
        catalog.add_folder(&folder)?;
    }
    drop(catalog);
    let mut library = Library::load(&path, egui::Context::default())?;
    let ctx = egui::Context::default();
    let frame = |library: &mut Library| {
        let mut output = ctx.run_ui(Default::default(), |ui| {
            egui::Panel::left("sidebar").show(ui, |ui| library.sidebar(ui));
        });
        output.textures_delta.clear();
        library
            .ui
            .sidebar_trees
            .clone()
            .expect("the sidebar's trees")
    };
    frame(&mut library);
    library.volumes.wait();
    let disk = |id: &str| crate::platform::volume::Volume {
        name: "F:".into(),
        mount: Some(directory.path().into()),
        id: Some(id.into()),
    };
    let roots: Vec<PathBuf> = library.anchors().into_iter().map(|a| a.2).collect();
    library.volumes.set_seen(volumes::Seen::from([
        (roots[0].clone(), disk("1111-1111")),
        (roots[1].clone(), disk("2222-2222")),
    ]));
    let trees = frame(&mut library);
    assert_eq!(trees.drives(), vec![disk("1111-1111"), disk("2222-2222")]);
    assert_eq!(trees.drive_photos(), vec![1, 1]);
    Ok(())
}

#[test]
fn a_shift_click_range_skips_a_folded_drive_known_by_its_id() -> Result<()> {
    // Folding a drive the system gives an id (#891) kept its folders in the
    // rows a Shift-click spans: the range from a folder chosen on it before
    // it was folded took in the drive's hidden rows.
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("library.rawmakase");
    let mut catalog = Catalog::create(&path)?;
    for folder in ["Holiday", "Wedding"] {
        let folder = directory.path().join(folder);
        std::fs::create_dir(&folder)?;
        std::fs::write(folder.join("a.RAF"), b"synthetic raw")?;
        catalog.add_folder(&folder)?;
    }
    drop(catalog);
    let mut library = Library::load(&path, egui::Context::default())?;
    let ctx = egui::Context::default();
    let frame = |library: &mut Library| {
        let mut output = ctx.run_ui(Default::default(), |ui| {
            egui::Panel::left("sidebar").show(ui, |ui| library.sidebar(ui));
        });
        output.textures_delta.clear();
        library
            .ui
            .sidebar_trees
            .clone()
            .expect("the sidebar's trees")
    };
    frame(&mut library);
    library.volumes.wait();
    let disk = |id: &str| crate::platform::volume::Volume {
        name: "F:".into(),
        mount: Some(directory.path().into()),
        id: Some(id.into()),
    };
    let roots: Vec<PathBuf> = library.anchors().into_iter().map(|a| a.2).collect();
    library.volumes.set_seen(volumes::Seen::from([
        (roots[0].clone(), disk("1111-1111")),
        (roots[1].clone(), disk("2222-2222")),
    ]));
    let trees = frame(&mut library);
    let (holiday, wedding) = (
        trees.drive_trees()[0].1[0].key.clone(),
        trees.drive_trees()[1].1[0].key.clone(),
    );
    use super::folder_selection::Click;
    library.click_folder(&holiday, Click::Replace, &[&holiday]);
    library
        .expanded
        .insert(super::sidebar::collapsed_key(&disk("1111-1111")));
    let rows = library.folder_rows(&trees, None);
    assert_eq!(rows, [wedding.as_str()]);
    library.click_folder(&wedding, Click::Range, &rows);
    assert_eq!(library.selected_folders.keys(), [wedding]);
    Ok(())
}

#[test]
fn a_folder_located_on_another_drive_shows_under_that_drive() -> Result<()> {
    // #678: a folder holding only folders, located on another drive, showed
    // under its root's drive, at the path below its root.
    let directory = tempfile::tempdir()?;
    let root = directory.path().join("disk/2026");
    let card = |folder: &std::path::Path| -> Result<()> {
        let card = folder.join("RAW/Card 1");
        std::fs::create_dir_all(&card)?;
        std::fs::write(card.join("a.RAF"), b"synthetic raw")?;
        Ok(())
    };
    card(&root.join("Wedding"))?;
    card(&root.join("Party"))?;
    let moved = directory.path().join("other/Wedding");
    card(&moved)?;
    let party = directory.path().join("disk/Elsewhere/Party");
    card(&party)?;
    let path = directory.path().join("library.rawmakase");
    let mut catalog = Catalog::create(&path)?;
    catalog.add_folder(&root)?;
    let id = catalog.roots()?[0].0;
    catalog.relink_folder_at(id, "Wedding", &moved, crate::catalog::Overrides::Keep)?;
    catalog.relink_folder_at(id, "Party", &party, crate::catalog::Overrides::Keep)?;
    drop(catalog);
    let mut library = Library::load(&path, egui::Context::default())?;
    let ctx = egui::Context::default();
    let frame = |library: &mut Library| {
        let mut output = ctx.run_ui(Default::default(), |ui| {
            egui::Panel::left("sidebar").show(ui, |ui| library.sidebar(ui));
        });
        output.textures_delta.clear();
        library
            .ui
            .sidebar_trees
            .clone()
            .expect("the sidebar's trees")
    };
    frame(&mut library);
    library.volumes.wait();
    let drive = |name: &str, mount: &std::path::Path| crate::platform::volume::Volume {
        name: name.into(),
        mount: Some(mount.into()),
        id: None,
    };
    let disk = drive("Disk", &directory.path().join("disk"));
    let other = drive("Other", &directory.path().join("other"));
    // By the paths the catalog keeps (canonical: /private/var on macOS,
    // \\?\ on Windows), as the drives are found for them.
    let at: HashMap<String, PathBuf> = library
        .anchors()
        .into_iter()
        .map(|(_, logical, path)| (logical, path))
        .collect();
    let (moved, party) = (at["Wedding"].clone(), at["Party"].clone());
    library.volumes.set_seen(volumes::Seen::from([
        (at[""].clone(), disk.clone()),
        (moved.clone(), other.clone()),
        (party.clone(), disk.clone()),
    ]));
    let trees = frame(&mut library);
    let shown: Vec<(crate::platform::volume::Volume, Vec<String>)> = trees
        .drive_trees()
        .into_iter()
        .map(|(volume, trees)| (volume, trees.iter().map(|t| t.key.clone()).collect()))
        .collect();
    assert_eq!(
        shown,
        vec![
            (disk, vec![format!("root:{id}")]),
            (other, vec![format!("root:{id}/Wedding")]),
        ]
    );
    let drives = trees.drive_trees();
    let (root_tree, wedding) = (drives[0].1[0], drives[1].1[0]);
    assert_eq!(root_tree.children.keys().collect::<Vec<_>>(), vec!["Party"]);
    // Where it is, down to the folder of folders below it.
    assert_eq!(wedding.path, moved);
    assert_eq!(wedding.children["RAW"].path, moved.join("RAW"));
    assert_eq!(wedding.count, 1);
    // One elsewhere on its root's drive stays in its root.
    assert_eq!(root_tree.children["Party"].path, party);
    // Each drive counts the photos on it.
    assert_eq!(trees.drive_photos(), vec![1, 1]);
    // Filter Folders finds a folder under the drive it shows under, with the
    // rows above it there, the drive folded away or not (#1004).
    let other = drive("Other", &directory.path().join("other"));
    library
        .expanded
        .insert(super::sidebar::collapsed_key(&other));
    library.folder_filter = "card".into();
    let filter = library.folder_filter(&trees).expect("a filter");
    let wedding_card = format!("root:{id}/Wedding/RAW/Card 1");
    assert_eq!(
        filter.matches,
        [format!("root:{id}/Party/RAW/Card 1"), wedding_card.clone()]
    );
    let rows = library.folder_rows(&trees, Some(&filter));
    let want = [
        format!("root:{id}"),
        format!("root:{id}/Party"),
        format!("root:{id}/Party/RAW"),
        format!("root:{id}/Party/RAW/Card 1"),
        format!("root:{id}/Wedding"),
        format!("root:{id}/Wedding/RAW"),
        wedding_card.clone(),
    ];
    assert_eq!(rows, want);
    drop(filter);
    // Chosen with Enter: its own drive and the rows above it there unfold,
    // not its root's on the other drive.
    library.reveal_folder(&trees, &wedding_card);
    assert!(
        !library
            .expanded
            .contains(&super::sidebar::collapsed_key(&other))
    );
    assert!(library.expanded.contains(&format!("root:{id}/Wedding")));
    assert!(library.expanded.contains(&format!("root:{id}/Wedding/RAW")));
    assert!(!library.expanded.contains(&format!("root:{id}")));
    library.folder_filter.clear();
    assert!(
        library
            .folder_rows(&trees, None)
            .contains(&wedding_card.as_str())
    );
    Ok(())
}

/// Filter Folders keeps the folders chosen in view though their names don't
/// hold the text, as Lightroom does, but Enter never takes one of them.
#[test]
fn filter_folders_keeps_the_folders_chosen_but_finds_only_matches() -> Result<()> {
    use super::folder_selection::Click;
    let directory = tempfile::tempdir()?;
    let root = directory.path().join("photos");
    for folder in ["Aegean/Phase", "Beta", "Pharos"] {
        let folder = root.join(folder);
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join("a.RAF"), b"synthetic raw")?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&root)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(Default::default(), |ui| {
        egui::Panel::left("sidebar").show(ui, |ui| library.sidebar(ui));
    });
    output.textures_delta.clear();
    let trees = library.ui.sidebar_trees.clone().unwrap();
    let id = library.session.roots()[0].0;
    let key = |logical: &str| format!("root:{id}/{logical}");
    let beta = key("Beta");
    library.click_folder(&beta, Click::Replace, &[&beta]);
    library.folder_filter = "pha".into();
    let filter = library.folder_filter(&trees).unwrap();
    assert_eq!(filter.matches, [key("Aegean/Phase"), key("Pharos")]);
    let rows = library.folder_rows(&trees, Some(&filter));
    assert_eq!(
        rows,
        [
            format!("root:{id}"),
            key("Aegean"),
            key("Aegean/Phase"),
            beta.clone(),
            key("Pharos")
        ]
    );
    // A Shift-click from Beta spans the rows shown.
    library.click_folder(&key("Pharos"), Click::Range, &rows);
    assert_eq!(
        library.selected_folders.keys(),
        [beta.clone(), key("Pharos")]
    );
    // Nothing found: Beta is still shown, and no match is offered.
    library.click_folder(&beta, Click::Replace, &[&beta]);
    library.folder_filter = "zzzz".into();
    let filter = library.folder_filter(&trees).unwrap();
    assert!(filter.matches.is_empty());
    assert_eq!(
        library.folder_rows(&trees, Some(&filter)),
        [format!("root:{id}"), beta]
    );
    Ok(())
}

/// While filtering, a click on a chevron chooses the folder and leaves what
/// the user unfolded as it was.
#[test]
fn a_chevron_clicked_while_filtering_leaves_the_folders_unfolded_alone() {
    use super::tree::{FolderFilter, TreeView, folder_tree_row_in};
    let ctx = egui::Context::default();
    let mut root = FolderNode::root(RootId(42), "Photos".into(), "/photos".into());
    for (relative, id) in [("Aegean/Phase", 1), ("Beta", 2)] {
        root.insert(
            &Folder {
                id: FolderId(id as _),
                root: RootId(42),
                relative: relative.into(),
                path: format!("/photos/{relative}").into(),
                count: 1,
            },
            &HashMap::new(),
        );
    }
    root.finish();
    let mut filter = FolderFilter::default();
    root.filter_into("pha", &HashSet::new(), &mut filter);
    let view = TreeView {
        filter: Some(&filter),
        scroll_to: None,
    };
    let mut expanded = HashSet::new();
    let mut frame = |events: Vec<egui::Event>| {
        let mut action = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(360., 240.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                action = folder_tree_row_in(
                    ui,
                    &root,
                    0,
                    &mut expanded,
                    &Default::default(),
                    true,
                    &view,
                );
            },
        );
        output.textures_delta.clear();
        action
    };
    frame(vec![]);
    // The root's chevron, in the gutter of its row.
    let at = egui::pos2(12., 11.);
    frame(vec![egui::Event::PointerMoved(at)]);
    for pressed in [true, false] {
        frame(vec![egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        }]);
    }
    assert!(expanded.is_empty());
}

/// A thousand folders, all chosen, are filtered in one pass over the tree.
#[test]
fn filtering_a_thousand_chosen_folders_finds_each_once() {
    let mut root = FolderNode::root(RootId(1), "Photos".into(), "/photos".into());
    for i in 0..1000 {
        let relative = format!("{:03}/Day {i}", i % 100);
        root.insert(
            &Folder {
                id: FolderId(i as _),
                root: RootId(1),
                relative: relative.clone(),
                path: format!("/photos/{relative}").into(),
                count: 1,
            },
            &HashMap::new(),
        );
    }
    root.finish();
    let mut keys = Vec::new();
    root.shown_rows(
        &std::iter::once(root.key.clone())
            .chain(root.children.values().map(|c| c.key.clone()))
            .collect(),
        None,
        &mut keys,
    );
    let selected: HashSet<&str> = keys.iter().copied().collect();
    let mut filter = super::tree::FolderFilter::default();
    let started = std::time::Instant::now();
    root.filter_into("day 99", &selected, &mut filter);
    // Generous: the pass is linear, a few milliseconds even in a debug build.
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    // Day 99 and Day 990 to Day 999.
    assert_eq!(filter.matches.len(), 11);
    assert!(keys.iter().all(|k| filter.shows(k)));
}

#[test]
fn the_filmstrip_cells_keep_their_size_when_the_selection_opens_a_photo() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.RAF", "b.RAF"] {
        std::fs::write(folder.join(name), b"synthetic raw")?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    // Through an Editor, as the window does, so the strip's header is laid out
    // at the app's spacing.
    let _editor = crate::app::Editor::with_context(&ctx, None, Default::default(), None);
    crate::app::ui::icons::install(&ctx);
    let mut library = Library::load(&path, ctx.clone())?;
    let photo = library.session.photos()[0].clone();
    library.cache.insert_thumb(
        photo.path.clone(),
        &image::RgbImage::from_pixel(40, 30, image::Rgb([255, 255, 255])),
    );
    library.sync_textures(&ctx);
    let texture_id = library.texture(&photo).unwrap().id();
    // The size of the photo as the strip below the header paints it.
    let painted = |library: &mut Library| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(900., 400.),
                )),
                ..Default::default()
            },
            |ui| {
                let active = library.selected();
                library.filmstrip_panel(ui, active, Module::Library, None);
            },
        );
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::epaint::Shape::Mesh(mesh) if mesh.texture_id == texture_id => Some(mesh),
                _ => None,
            })
            .expect("the strip paints the photo")
            .calc_bounds()
    };
    // Nothing open: the header shows no metadata controls, so the cells take
    // the height they leave. Selecting all opens one, and the controls appear.
    library.select(None);
    let none = painted(&mut library);
    library.select_all();
    let all = painted(&mut library);
    assert_eq!(none, all);
    Ok(())
}
#[test]
fn photos_dragged_past_8_points_onto_a_folder_are_dropped_there() {
    use crate::catalog::PhotoId;
    let ctx = egui::Context::default();
    // A root with no photos of its own: no catalog folder, a folder still.
    let node = FolderNode::root(RootId(42), "Photos".into(), "/missing".into());
    let mut expanded = HashSet::new();
    let source = egui::Rect::from_min_size(egui::pos2(20., 150.), Vec2::splat(60.));
    let mut frame = |events: Vec<egui::Event>| {
        let mut action = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(360., 240.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                action = folder_tree_row(ui, &node, 0, &mut expanded, &Default::default(), true);
                let cell = ui.allocate_rect(source, egui::Sense::click_and_drag());
                super::grid::drag_payload(&cell, || vec![PhotoId(1), PhotoId(2)]);
            },
        );
        output.textures_delta.clear();
        action
    };
    let press = |at: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let dragging =
        |ctx: &egui::Context| egui::DragAndDrop::has_payload_of_type::<super::DraggedPhotos>(ctx);
    frame(vec![]);
    let start = source.center();
    frame(vec![egui::Event::PointerMoved(start), press(start, true)]);
    // A few points is a click gone astray, not a drag.
    frame(vec![egui::Event::PointerMoved(start + Vec2::new(0., -4.))]);
    assert!(!dragging(&ctx));
    let folder = egui::pos2(120., 10.);
    frame(vec![egui::Event::PointerMoved(start + Vec2::new(0., -20.))]);
    assert!(dragging(&ctx));
    frame(vec![egui::Event::PointerMoved(folder)]);
    let action = frame(vec![press(folder, false)]);
    assert!(
        matches!(
            &action,
            Some(TreeAction::Drop { root: RootId(42), to, photos, .. })
                if to.is_empty() && *photos == [PhotoId(1), PhotoId(2)]
        ),
        "no drop"
    );
    // A point at a time, as a mouse moves: egui's own drag starts before
    // the drag distance is reached.
    frame(vec![egui::Event::PointerMoved(start), press(start, true)]);
    for dy in 1..=12 {
        frame(vec![egui::Event::PointerMoved(
            start + Vec2::new(0., -(dy as f32)),
        )]);
    }
    assert!(dragging(&ctx), "dragged a point at a time");
    frame(vec![egui::Event::PointerMoved(folder)]);
    let action = frame(vec![press(folder, false)]);
    assert!(matches!(action, Some(TreeAction::Drop { .. })), "no drop");
    // Escape mid-drag drops nothing.
    frame(vec![egui::Event::PointerMoved(start), press(start, true)]);
    frame(vec![egui::Event::PointerMoved(start + Vec2::new(0., -20.))]);
    frame(vec![egui::Event::PointerMoved(folder)]);
    frame(vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    let action = frame(vec![press(folder, false)]);
    assert!(action.is_none());
}
/// Delete Rejected Photos in Offline Photographs: only the rejected photos
/// shown there, never an online one.
#[test]
fn rejected_photos_of_the_offline_source_are_only_offline_ones() -> Result<()> {
    let d = tempfile::tempdir()?;
    std::fs::write(d.path().join("kept.ARW"), b"source")?;
    std::fs::write(d.path().join("gone.ARW"), b"source")?;
    let db = d.path().join("photos.rawmakase");
    Catalog::create(&db)?.add_folder(d.path())?;
    std::fs::remove_file(d.path().join("gone.ARW"))?;
    let mut l = Library::load(&db, egui::Context::default())?;
    for p in l.session.photos_mut_for_tests() {
        p.flag = -1;
    }
    l.wait_for_availability();
    assert_eq!(l.rejected_in_source().len(), 2);
    l.filters.only_missing = true;
    l.filter();
    let gone = l
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "gone.ARW")
        .unwrap()
        .id;
    assert_eq!(l.rejected_in_source(), [gone]);
    Ok(())
}
/// A folder renamed in the tree or moved into another root, or a root moved into
/// another, keeps what was selected and unfolded in it under its new name, and
/// nothing beside it changes.
#[test]
fn a_moved_or_renamed_folder_keeps_its_selection_and_unfolded_folders() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF"])?;
    type Move<'a> = (i64, &'a str, i64, &'a str);
    type Case<'a> = (&'a str, &'a [&'a str], Move<'a>, &'a str, &'a [&'a str]);
    let cases: [Case; 4] = [
        // Renamed in its root.
        (
            "root:3/trip/day1",
            &["root:3/trip", "root:3/trip/day1", "root:3/tripod"],
            (3, "trip", 3, "Iceland"),
            "root:3/Iceland/day1",
            &["root:3/Iceland", "root:3/Iceland/day1", "root:3/tripod"],
        ),
        // Moved into another root.
        (
            "root:3/trip/day1",
            &["root:3/trip", "root:3/trip/day1", "root:4/2025"],
            (3, "trip", 4, "2025/trip"),
            "root:4/2025/trip/day1",
            &["root:4/2025", "root:4/2025/trip", "root:4/2025/trip/day1"],
        ),
        // A root moved into another, as that root's folder now.
        (
            "root:3/day1",
            &["root:3", "root:3/day1", "root:4/2025", "root:30"],
            (3, "", 4, "2025/trip"),
            "root:4/2025/trip/day1",
            &[
                "root:30",
                "root:4/2025",
                "root:4/2025/trip",
                "root:4/2025/trip/day1",
            ],
        ),
        // The root itself selected: the folder it became.
        ("root:5", &[], (5, "", 4, "trip"), "root:4/trip", &[]),
    ];
    for (selected, expanded, (from_root, from, to_root, to), want, want_expanded) in cases {
        library.selected_folders = folder_selection::FolderSelection::one(selected);
        library.expanded = expanded.iter().map(|k| k.to_string()).collect();
        library.folder_renamed(RootId(from_root), from, RootId(to_root), to);
        assert!(library.selected_folders.contains(want), "{selected}");
        assert_eq!(library.selected_folders.anchor(), want, "{selected}");
        let mut got: Vec<_> = library.expanded.iter().cloned().collect();
        got.sort();
        assert_eq!(got, want_expanded, "{selected}");
    }
    Ok(())
}
/// A folder dragged past 8 points onto another folder of its root is
/// dropped there; onto a folder inside it, nothing is.
#[test]
fn a_folder_dragged_onto_another_of_its_root_is_dropped_there() {
    use crate::catalog::FolderId;
    let ctx = egui::Context::default();
    let node = |logical: &str, id: u32| FolderNode {
        key: format!("root:42/{logical}"),
        name: logical.rsplit('/').next().unwrap().into(),
        in_root: RootId(42),
        logical: logical.into(),
        folder: Some(FolderId(id as _)),
        ..Default::default()
    };
    let (day1, y2025, inside) = (
        node("2024/day1", 1),
        node("2025", 2),
        node("2024/day1/sub", 3),
    );
    let mut expanded = HashSet::new();
    let mut frame = |events: Vec<egui::Event>| {
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(360., 240.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                for n in [&day1, &y2025, &inside] {
                    actions.push(folder_tree_row(
                        ui,
                        n,
                        0,
                        &mut expanded,
                        &Default::default(),
                        true,
                    ));
                }
            },
        );
        output.textures_delta.clear();
        actions
    };
    let press = |at: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    // Rows are 22 points tall, one under another.
    let (row1, row2, row3) = (
        egui::pos2(120., 11.),
        egui::pos2(120., 33.),
        egui::pos2(120., 55.),
    );
    frame(vec![]);
    frame(vec![egui::Event::PointerMoved(row1), press(row1, true)]);
    frame(vec![egui::Event::PointerMoved(row1 + Vec2::new(0., 12.))]);
    frame(vec![egui::Event::PointerMoved(row2)]);
    let actions = frame(vec![press(row2, false)]);
    let dropped = actions.into_iter().flatten().find_map(|a| match a {
        TreeAction::DropFolder { from, to, .. } => Some((from, to)),
        _ => None,
    });
    assert_eq!(dropped, Some(("2024/day1".into(), "2025".into())));
    // Into a folder inside it: no drop.
    frame(vec![egui::Event::PointerMoved(row1), press(row1, true)]);
    frame(vec![egui::Event::PointerMoved(row1 + Vec2::new(0., 12.))]);
    frame(vec![egui::Event::PointerMoved(row3)]);
    let actions = frame(vec![press(row3, false)]);
    assert!(
        !actions
            .into_iter()
            .flatten()
            .any(|a| matches!(a, TreeAction::DropFolder { .. }))
    );
}

#[test]
fn a_dragged_folder_follows_the_pointer_by_name() {
    use crate::catalog::FolderId;
    let ctx = egui::Context::default();
    let node = |logical: &str, id: u32| FolderNode {
        key: format!("root:42/{logical}"),
        name: logical.rsplit('/').next().unwrap().into(),
        in_root: RootId(42),
        logical: logical.into(),
        folder: Some(FolderId(id as _)),
        ..Default::default()
    };
    let (day1, y2025) = (node("2024/day1", 1), node("2025", 2));
    let mut expanded = HashSet::new();
    // Where "day1" is painted this frame.
    let mut frame = |events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(360., 240.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                for n in [&day1, &y2025] {
                    folder_tree_row(ui, n, 0, &mut expanded, &Default::default(), true);
                }
            },
        );
        output.textures_delta.clear();
        output
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) if t.galley.text() == "day1" => Some(t.visual_bounding_rect()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let press = |at: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let row1 = egui::pos2(120., 11.);
    let pointer = egui::pos2(200., 120.);
    frame(vec![]);
    // A point at a time, as a mouse moves.
    frame(vec![egui::Event::PointerMoved(row1), press(row1, true)]);
    for dy in 1..=12 {
        frame(vec![egui::Event::PointerMoved(
            row1 + Vec2::new(0., dy as f32),
        )]);
    }
    let drawn = frame(vec![egui::Event::PointerMoved(pointer)]);
    assert!(
        drawn
            .iter()
            .any(|r| r.left() > pointer.x && r.top() > pointer.y - 4. && r.top() < pointer.y + 30.),
        "its name beside the pointer: {drawn:?}"
    );
    // Dropped (here on nothing), it is gone.
    let drawn = frame(vec![press(pointer, false)]);
    let drawn = [drawn, frame(vec![])].concat();
    assert!(drawn.iter().all(|r| r.left() < pointer.x), "{drawn:?}");
}

#[test]
fn a_folder_with_no_catalog_folder_of_its_own_is_dragged_too() {
    use crate::catalog::FolderId;
    let ctx = egui::Context::default();
    // 2024 holds no photos itself: the catalog has folders below it only.
    let node = |logical: &str, folder: Option<FolderId>| FolderNode {
        key: format!("root:42/{logical}"),
        name: logical.rsplit('/').next().unwrap().into(),
        in_root: RootId(42),
        logical: logical.into(),
        folder,
        ..Default::default()
    };
    let (y2024, y2025) = (node("2024", None), node("2025", Some(FolderId(2))));
    let mut expanded = HashSet::new();
    let mut frame = |events: Vec<egui::Event>| {
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(360., 240.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                for n in [&y2024, &y2025] {
                    actions.push(folder_tree_row(
                        ui,
                        n,
                        0,
                        &mut expanded,
                        &Default::default(),
                        true,
                    ));
                }
            },
        );
        output.textures_delta.clear();
        actions
    };
    let press = |at: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let (row1, row2) = (egui::pos2(120., 11.), egui::pos2(120., 33.));
    frame(vec![]);
    frame(vec![egui::Event::PointerMoved(row1), press(row1, true)]);
    for dy in 1..=12 {
        frame(vec![egui::Event::PointerMoved(
            row1 + Vec2::new(0., dy as f32),
        )]);
    }
    frame(vec![egui::Event::PointerMoved(row2)]);
    let actions = frame(vec![press(row2, false)]);
    let dropped = actions.into_iter().flatten().find_map(|a| match a {
        TreeAction::DropFolder { from, to, .. } => Some((from, to)),
        _ => None,
    });
    assert_eq!(dropped, Some(("2024".into(), "2025".into())));
}

#[test]
fn a_folder_dropped_on_another_roots_folder_is_dropped_there() {
    use crate::catalog::FolderId;
    let ctx = egui::Context::default();
    let node = |root: i64, logical: &str, id: u32| FolderNode {
        key: format!("root:{root}/{logical}"),
        name: logical.rsplit('/').next().unwrap().into(),
        in_root: RootId(root),
        logical: logical.into(),
        folder: Some(FolderId(id as _)),
        ..Default::default()
    };
    let (day1, elsewhere) = (node(42, "2024/day1", 1), node(43, "trips", 2));
    let mut expanded = HashSet::new();
    let mut frame = |events: Vec<egui::Event>| {
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(360., 240.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                for n in [&day1, &elsewhere] {
                    actions.push(folder_tree_row(
                        ui,
                        n,
                        0,
                        &mut expanded,
                        &Default::default(),
                        true,
                    ));
                }
            },
        );
        output.textures_delta.clear();
        actions
    };
    let press = |at: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let (row1, row2) = (egui::pos2(120., 11.), egui::pos2(120., 33.));
    frame(vec![]);
    frame(vec![egui::Event::PointerMoved(row1), press(row1, true)]);
    for dy in 1..=12 {
        frame(vec![egui::Event::PointerMoved(
            row1 + Vec2::new(0., dy as f32),
        )]);
    }
    frame(vec![egui::Event::PointerMoved(row2)]);
    let dropped = frame(vec![press(row2, false)])
        .into_iter()
        .flatten()
        .find_map(|a| match a {
            TreeAction::DropFolder {
                root,
                from,
                to_root,
                to,
            } => Some((root, from, to_root, to)),
            _ => None,
        });
    assert_eq!(
        dropped,
        Some((RootId(42), "2024/day1".into(), RootId(43), "trips".into()))
    );
}
/// A root dragged onto a folder of another root, or that root itself, is
/// dropped there (#586); onto a folder of its own, nothing is.
#[test]
fn a_root_dragged_onto_another_roots_folder_is_dropped_there() {
    use crate::catalog::FolderId;
    let ctx = egui::Context::default();
    let mut root = FolderNode::root(RootId(42), "Photos".into(), "/photos".into());
    root.folder = Some(FolderId(1));
    let node = |root: i64, logical: &str, id: u32| FolderNode {
        key: format!("root:{root}/{logical}"),
        name: logical.rsplit('/').next().unwrap().into(),
        in_root: RootId(root),
        logical: logical.into(),
        folder: Some(FolderId(id as _)),
        ..Default::default()
    };
    let (own, trips) = (node(42, "2024", 2), node(43, "trips", 3));
    let mut other = FolderNode::root(RootId(43), "Elsewhere".into(), "/elsewhere".into());
    other.folder = Some(FolderId(4));
    let mut expanded = HashSet::new();
    let mut frame = |events: Vec<egui::Event>| {
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(360., 240.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                for n in [&root, &own, &trips, &other] {
                    actions.push(folder_tree_row(
                        ui,
                        n,
                        0,
                        &mut expanded,
                        &Default::default(),
                        true,
                    ));
                }
            },
        );
        output.textures_delta.clear();
        actions
    };
    let press = |at: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let row = |n: usize| egui::pos2(120., 11. + 22. * n as f32);
    let mut drop_on = |n: usize| {
        frame(vec![]);
        frame(vec![egui::Event::PointerMoved(row(0)), press(row(0), true)]);
        for dy in 1..=12 {
            frame(vec![egui::Event::PointerMoved(
                row(0) + Vec2::new(0., dy as f32),
            )]);
        }
        frame(vec![egui::Event::PointerMoved(row(n))]);
        frame(vec![press(row(n), false)])
            .into_iter()
            .flatten()
            .find_map(|a| match a {
                TreeAction::DropFolder {
                    root,
                    from,
                    to_root,
                    to,
                } => Some((root, from, to_root, to)),
                _ => None,
            })
    };
    assert_eq!(
        drop_on(2),
        Some((RootId(42), String::new(), RootId(43), "trips".into()))
    );
    assert_eq!(
        drop_on(3),
        Some((RootId(42), String::new(), RootId(43), String::new()))
    );
    // Into a folder of its own: no drop.
    assert_eq!(drop_on(1), None);
}
/// A folder moved onto a drive that spells it otherwise (composed, on FAT,
/// exFAT and SMB shares) keeps what was selected and unfolded in it, by the
/// names the catalog gives its folders once read again.
#[test]
fn a_moved_folder_s_selection_follows_the_names_the_catalog_gives_it() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let photos = directory.path().join("photos");
    for f in ["Cafe\u{301}/day/a.RAF", "Cafe\u{301}/b.RAF", "trips/c.RAF"] {
        let path = photos.join(f);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(&path, b"synthetic raw")?;
    }
    let db = directory.path().join("photos.rawmakase");
    Catalog::create(&db)?.add_folder(&photos)?;
    let mut library = Library::load(&db, egui::Context::default())?;
    let root = library.session.roots()[0].0;
    let key = |l: &str| format!("root:{root}/{l}");
    let day = library
        .session
        .folders()
        .iter()
        .find(|f| f.relative == "Cafe\u{301}/day")
        .unwrap()
        .id;
    library.selected_folders = folder_selection::FolderSelection::one(&key("Cafe\u{301}/day"));
    library.expanded = [key("Cafe\u{301}"), key("Cafe\u{301}/day"), key("trips")].into();
    library.folder_renamed(root, "Cafe\u{301}", root, "trips/Cafe\u{301}");
    // What the move committed: its folders named as the copies are, composed.
    library.session.catalog().db_for_tests().execute(
        "UPDATE folder_paths SET path = 'trips/Caf\u{e9}' || substr(path, 6)
         WHERE path LIKE 'Cafe_%'",
        [],
    )?;
    library.reread_after(&[], &[])?;
    assert!(
        library
            .selected_folders
            .contains(&key("trips/Caf\u{e9}/day")),
        "{:?}",
        library.selected_folders
    );
    let mut expanded: Vec<_> = library.expanded.iter().cloned().collect();
    expanded.sort();
    assert_eq!(
        expanded,
        [
            key("trips"),
            key("trips/Caf\u{e9}"),
            key("trips/Caf\u{e9}/day")
        ]
    );
    assert_eq!(library.filters.folder_scope, Some([day].into()));
    Ok(())
}
/// A root's menu offers Move Folder… (#586), never Rename Folder… or Move
/// to Trash….
#[test]
fn a_root_s_menu_offers_move_folder() {
    use crate::catalog::FolderId;
    let mut root = FolderNode::root(RootId(42), "Photos".into(), "/missing".into());
    root.ids.insert(FolderId(1));
    let (labels, action) = tree_menu(&root, "Move Folder…", true);
    assert!(!labels.iter().any(|l| l == "Rename Folder…"), "{labels:?}");
    assert!(!labels.iter().any(|l| l == "Move to Trash…"), "{labels:?}");
    assert!(
        matches!(&action, Some(TreeAction::MoveFolder { root: RootId(42), logical }) if logical.is_empty()),
        "not asked where it goes: {labels:?}"
    );
}
/// The labels of `node`'s right-click menu, and the action a click on
/// `choose` gives.
fn tree_menu(
    node: &FolderNode,
    choose: &str,
    subfolders: bool,
) -> (Vec<String>, Option<TreeAction>) {
    tree_menu_in(node, choose, subfolders, &Default::default())
}
/// [`tree_menu`] while the folders `selected` are chosen in the panel.
fn tree_menu_in(
    node: &FolderNode,
    choose: &str,
    subfolders: bool,
    selected: &folder_selection::FolderSelection,
) -> (Vec<String>, Option<TreeAction>) {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut expanded = HashSet::new();
    let mut frame = |events: Vec<egui::Event>| {
        let mut action = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(360., 400.),
                )),
                events,
                ..Default::default()
            },
            |ui| action = folder_tree_row(ui, node, 0, &mut expanded, selected, subfolders),
        );
        output.textures_delta.clear();
        (action, output.platform_output.accesskit_update)
    };
    let click = |at: egui::Pos2, button: egui::PointerButton, pressed: bool| {
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    let row = egui::pos2(120., 10.);
    frame(vec![]);
    frame(click(row, egui::PointerButton::Secondary, true));
    frame(click(row, egui::PointerButton::Secondary, false));
    let (_, update) = frame(vec![]);
    let update = update.expect("accessibility is on");
    let buttons: Vec<(String, egui::Pos2)> = update
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == egui::accesskit::Role::Button)
        .filter_map(|(_, n)| {
            let b = n.bounds()?;
            Some((
                n.label()?.to_string(),
                egui::pos2(((b.x0 + b.x1) / 2.) as f32, ((b.y0 + b.y1) / 2.) as f32),
            ))
        })
        .collect();
    let labels = buttons.iter().map(|(l, _)| l.clone()).collect();
    let Some((_, at)) = buttons.iter().find(|(l, _)| l == choose) else {
        return (labels, None);
    };
    frame(click(*at, egui::PointerButton::Primary, true));
    let (action, _) = frame(click(*at, egui::PointerButton::Primary, false));
    (labels, action)
}
#[test]
fn a_folder_s_menu_offers_move_to_trash_and_a_root_s_doesnt() {
    use crate::catalog::FolderId;
    let folder = FolderNode {
        key: "root:42/2024".into(),
        name: "2024".into(),
        in_root: RootId(42),
        logical: "2024".into(),
        folder: Some(FolderId(1)),
        ids: [FolderId(1)].into_iter().collect(),
        ..Default::default()
    };
    let (labels, action) = tree_menu(&folder, "Move to Trash…", true);
    assert!(labels.iter().any(|l| l == "Move to Trash…"), "{labels:?}");
    assert!(
        matches!(&action, Some(TreeAction::TrashFolder { root: RootId(42), logical }) if logical == "2024"),
        "not asked to trash it"
    );
    // A root with folders: neither Move to Trash nor its own removal.
    let mut root = FolderNode::root(RootId(42), "Photos".into(), "/missing".into());
    root.ids.insert(FolderId(1));
    let (labels, _) = tree_menu(&root, "", true);
    assert!(!labels.iter().any(|l| l == "Move to Trash…"), "{labels:?}");
    // A root with nothing left in the catalog can be removed.
    let empty = FolderNode::root(RootId(42), "Photos".into(), "/missing".into());
    let (labels, action) = tree_menu(&empty, "Remove from Catalog…", true);
    assert!(!labels.iter().any(|l| l == "Move to Trash…"), "{labels:?}");
    assert!(
        matches!(&action, Some(TreeAction::RemoveRoot(RootId(42), name)) if name == "Photos"),
        "not asked to remove the root"
    );
}
#[test]
fn a_folder_holding_only_folders_can_be_located() {
    use crate::catalog::FolderId;
    let mut root = FolderNode::root(RootId(42), "2026".into(), "/missing".into());
    root.insert(
        &Folder {
            id: FolderId(1),
            root: RootId(42),
            relative: "Wedding/RAW/Card 1".into(),
            path: PathBuf::from("/missing/Wedding/RAW/Card 1"),
            count: 3,
        },
        &HashMap::new(),
    );
    root.finish();
    let wedding = &root.children["Wedding"];
    assert!(wedding.folder.is_none(), "no catalog folder of its own");
    let (labels, action) = tree_menu(wedding, "Locate this folder…", true);
    assert!(
        labels.iter().any(|l| l == "Locate this folder…"),
        "{labels:?}"
    );
    assert!(
        matches!(&action, Some(TreeAction::RelinkFolder { root: RootId(42), logical }) if logical == "Wedding"),
        "not asked to locate it"
    );
    // A folder with photos of its own is located by its path too.
    let card = &wedding.children["RAW"].children["Card 1"];
    let (_, action) = tree_menu(card, "Locate this folder…", true);
    assert!(
        matches!(&action, Some(TreeAction::RelinkFolder { root: RootId(42), logical }) if logical == "Wedding/RAW/Card 1"),
        "not asked to locate it"
    );
    // A root keeps its own entry.
    let (labels, action) = tree_menu(&root, "Locate root folder…", true);
    assert!(
        !labels.iter().any(|l| l == "Locate this folder…"),
        "{labels:?}"
    );
    assert!(matches!(action, Some(TreeAction::RelinkRoot(RootId(42)))));
}

/// A Library over `names` in one folder, and their ids in that order.
fn stack_library(names: &[&str]) -> Result<(tempfile::TempDir, Library, Vec<PhotoId>)> {
    let d = tempfile::tempdir()?;
    let folder = d.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in names {
        std::fs::write(folder.join(name), b"fixture")?;
    }
    let path = d.path().join("stacks.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let library = Library::load(&path, egui::Context::default())?;
    let ids = names
        .iter()
        .map(|n| {
            library
                .session
                .photos()
                .iter()
                .find(|p| p.filename == *n)
                .unwrap()
                .id
        })
        .collect();
    Ok((d, library, ids))
}

#[test]
fn a_stack_shows_where_its_top_sorts_and_the_filters_show_every_match() -> Result<()> {
    let (_d, mut library, ids) = stack_library(&["a.RAF", "b.RAF", "c.RAF", "d.RAF", "e.RAF"])?;
    let [a, b, c, d, e] = ids[..] else { panic!() };
    library.select(Some(d));
    library.selection.selected = [b, d].into();
    library.stack_action(StackAction::Group, vec![b, d]);
    // The active photo is the top; collapsed, it shows alone where it sorts.
    assert_eq!(library.session.catalog().stack_of(b)?, [d, b]);
    assert_eq!(library.shown(), [a, c, d, e]);
    assert_eq!(library.selected(), Some(d));
    library.stack_action(StackAction::Toggle, vec![d]);
    assert_eq!(library.shown(), [a, c, d, b, e]);
    // Reversed, the stack keeps its own order.
    library.filters.reverse = true;
    library.filter();
    assert_eq!(library.shown(), [e, d, b, c, a]);
    library.filters.reverse = false;

    // Collapsed, a filter hiding the top shows the stack's photo that matches.
    library.stack_action(StackAction::Toggle, vec![d]);
    library.session.set_ratings(&[(b, 3, 0, String::new())])?;
    library.filters.rating = Some(3);
    library.filter();
    assert_eq!(library.shown(), [b]);
    library.filters.rating = None;
    library.filter();

    // A collection lists its photos one by one.
    let quick = library.session.ensure_quick_collection()?;
    library.change_collection(quick, &[b, d], &[])?;
    library.select_collection(quick);
    assert_eq!(library.shown(), [b, d]);
    Ok(())
}

#[test]
fn collapsing_hands_the_selection_to_the_photo_its_stack_shows() -> Result<()> {
    let (_d, mut library, ids) = stack_library(&["a.RAF", "b.RAF", "c.RAF"])?;
    let [a, b, c] = ids[..] else { panic!() };
    library.select(Some(a));
    library.stack_action(StackAction::Group, vec![a, b, c]);
    library.stack_action(StackAction::Toggle, vec![a]);
    library.select(Some(c));
    library.stack_action(StackAction::Toggle, vec![c]);
    assert_eq!(library.shown(), [a]);
    assert_eq!(library.selected(), Some(a));
    // Showing a photo a collapsed stack hides expands the stack.
    library.reveal(b);
    assert_eq!(library.shown(), [a, b, c]);
    assert_eq!(library.selected(), Some(b));
    assert!(!library.session.catalog().stack_places()?[&b].collapsed);
    Ok(())
}

#[test]
fn grouping_a_collapsed_stack_takes_all_of_its_photos() -> Result<()> {
    let (_d, mut library, ids) = stack_library(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let [a, b, c, d] = ids[..] else { panic!() };
    library.select(Some(a));
    library.stack_action(StackAction::Group, vec![a, b]);
    library.stack_action(StackAction::Group, vec![c, d]);
    // Both shown collapsed by their tops; d active, so c's stack comes first.
    library.select(Some(c));
    library.stack_action(StackAction::Group, vec![a, c]);
    assert_eq!(library.session.catalog().stack_of(a)?, [c, d, a, b]);
    // Unstack on the collapsed top takes the whole stack apart.
    library.stack_action(StackAction::Unstack, vec![c]);
    assert!(library.session.catalog().stack_places()?.is_empty());
    assert_eq!(library.shown(), [a, b, c, d]);
    // A single photo is no stack.
    library.stack_action(StackAction::Group, vec![a]);
    assert!(
        library.messages.line().contains("two photos"),
        "{}",
        library.messages.line()
    );
    Ok(())
}

#[test]
fn auto_stack_stacks_runs_of_the_source_in_one_undoable_command() -> Result<()> {
    let (_d, mut library, ids) = stack_library(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let [a, b, c, d] = ids[..] else { panic!() };
    let times = [
        (a, "2024-03-02T10:00:00.000"),
        (b, "2024-03-02T10:00:20.000"),
        (c, "2024-03-02T10:05:00.000"),
        (d, "2024-03-02T10:05:30.000"),
    ];
    for photo in library.session.photos_mut_for_tests() {
        if let Some((_, t)) = times.iter().find(|(id, _)| *id == photo.id) {
            photo.captured = (*t).into();
        }
    }
    assert_eq!(library.auto_stacks(60.), [vec![a, b], vec![c, d]]);
    assert_eq!(library.auto_stacks(25.), [vec![a, b]]);
    let stacks = library.auto_stacks(60.);
    library.auto_stack_now(stacks)?;
    assert_eq!(library.shown(), [a, c]);
    let done = library.take_stack_done();
    assert_eq!(done.len(), 1);
    library.restore_stacks(&done[0].before)?;
    assert_eq!(library.shown(), [a, b, c, d]);
    Ok(())
}

#[test]
fn auto_stack_groups_camera_bursts_as_the_camera_numbered_them() -> Result<()> {
    use crate::exif::sequence_fixture::sony_raw;
    let (d, mut library, ids) =
        stack_library(&["a.ARW", "b.ARW", "c.ARW", "d.ARW", "e.ARW", "f.ARW"])?;
    let [a, b, c, e, f, x] = ids[..] else {
        panic!()
    };
    // Two bursts half a second apart, a single shot, and a photo whose
    // camera says nothing, all within a minute.
    let files = [
        (a, sony_raw("1", 1), "2024-03-02T10:00:00.000"),
        (b, sony_raw("1", 2), "2024-03-02T10:00:00.200"),
        (c, sony_raw("1", 1), "2024-03-02T10:00:00.700"),
        (e, sony_raw("1", 2), "2024-03-02T10:00:00.900"),
        (f, sony_raw("1", 0), "2024-03-02T10:00:05.000"),
        (x, b"fixture".to_vec(), "2024-03-02T10:00:10.000"),
    ];
    for photo in library.session.photos_mut_for_tests() {
        let (_, bytes, time) = files.iter().find(|(id, ..)| *id == photo.id).unwrap();
        std::fs::write(&photo.path, bytes)?;
        photo.captured = (*time).into();
    }
    assert_eq!(library.auto_stacks(60.), [vec![a, b, c, e, f, x]]);
    let mut dialog = super::stacks::AutoStack::default();
    dialog.bursts = true;
    finish_sequences(&mut library, &mut dialog, crate::exif::sequence);
    assert_eq!(library.auto_stacks_of(&dialog), [vec![a, b], vec![c, e]]);
    let stacks = library.auto_stacks_of(&dialog);
    library.auto_stack_now(stacks)?;
    assert_eq!(library.shown(), [a, c, f, x]);
    let done = library.take_stack_done();
    assert_eq!(done.len(), 1, "one undo step");
    library.restore_stacks(&done[0].before)?;
    assert_eq!(library.shown(), [a, b, c, e, f, x]);
    library.restore_stacks(&done[0].after)?;
    assert_eq!(library.shown(), [a, c, f, x]);
    // What the files said is kept: a new window reads none of them again.
    library.restore_stacks(&done[0].before)?;
    let mut again = super::stacks::AutoStack::default();
    again.bursts = true;
    finish_sequences(&mut library, &mut again, |_| panic!("read again"));
    assert!(again.can_stack());
    assert_eq!(library.auto_stacks_of(&again), [vec![a, b], vec![c, e]]);
    // A file replaced in place is read again; one offline stacks by time,
    // and what was read of it stays for when it is back.
    let paths: std::collections::HashMap<PhotoId, std::path::PathBuf> = library
        .session
        .photos()
        .iter()
        .map(|p| (p.id, p.path.clone()))
        .collect();
    let path = |id| paths[&id].clone();
    std::fs::write(path(e), sony_raw("22", 0))?;
    std::fs::remove_file(path(f))?;
    let mut again = super::stacks::AutoStack::default();
    again.bursts = true;
    finish_sequences(&mut library, &mut again, crate::exif::sequence);
    assert_eq!(library.auto_stacks_of(&again), [vec![a, b], vec![f, x]]);
    let stored = library.session.catalog().sequences()?;
    assert_eq!(
        stored[&e].sequence.as_ref().map(|s| &s.mark),
        Some(&crate::exif::Mark::Single)
    );
    assert_eq!(
        stored[&f].sequence.as_ref().map(|s| &s.mark),
        Some(&crate::exif::Mark::Single)
    );
    // A file whose contents can't be read now, though its size and time
    // can, is never saved as saying nothing: allowed again with the same
    // stamp, it is read.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let denied =
            |mode| std::fs::set_permissions(path(c), std::fs::Permissions::from_mode(mode));
        library
            .session
            .catalog()
            .db_for_tests()
            .execute("DELETE FROM photo_sequences WHERE photo=?", [c.0])?;
        denied(0o000)?;
        // Root reads it anyway.
        if std::fs::read(path(c)).is_err() {
            let mut again = super::stacks::AutoStack::default();
            again.bursts = true;
            finish_sequences(&mut library, &mut again, crate::exif::sequence);
            assert!(!library.session.catalog().sequences()?.contains_key(&c));
        }
        denied(0o644)?;
        let mut again = super::stacks::AutoStack::default();
        again.bursts = true;
        finish_sequences(&mut library, &mut again, crate::exif::sequence);
        assert_eq!(
            library.session.catalog().sequences()?[&c]
                .sequence
                .as_ref()
                .map(|s| &s.mark),
            Some(&crate::exif::Mark::Frame(1))
        );
    }
    drop(d);
    Ok(())
}

/// Runs Group Camera Bursts' check of the candidates to its end, each file
/// read by `read`.
fn finish_sequences(
    library: &mut Library,
    dialog: &mut super::stacks::AutoStack,
    read: fn(&std::path::Path) -> Option<crate::exif::Sequence>,
) {
    let start = std::time::Instant::now();
    while library.read_sequences_by(dialog, read) {
        assert!(start.elapsed().as_secs() < 30, "reading never finished");
        std::thread::yield_now();
    }
}

#[test]
fn auto_stack_checks_bursts_again_under_a_new_generation_and_never_stacks_after_a_lost_read()
-> Result<()> {
    let (_d, mut library, ids) = stack_library(&["a.ARW", "b.ARW"])?;
    let [a, b] = ids[..] else { panic!() };
    for photo in library.session.photos_mut_for_tests() {
        photo.captured = "2024-03-02T10:00:00".into();
    }
    let mut dialog = super::stacks::AutoStack::default();
    dialog.bursts = true;
    // The worker is lost before reading anything: nothing counts as read,
    // so the photos aren't stacked by time in its stead.
    finish_sequences(&mut library, &mut dialog, |_| panic!("worker lost"));
    assert!(!library.read_sequences(&mut dialog));
    assert!(!dialog.can_stack(), "a lost read blocks Stack");
    // Unticking and ticking again reads them again; by time when the
    // cameras say nothing.
    dialog.bursts = false;
    assert!(!library.read_sequences(&mut dialog));
    dialog.bursts = true;
    finish_sequences(&mut library, &mut dialog, |_| None);
    assert!(dialog.can_stack());
    assert_eq!(library.auto_stacks_of(&dialog), [vec![a, b]]);
    // A new structural generation checks them again, against what the
    // catalog kept: their files are unchanged, so none is read.
    // (The check may finish within its first poll, every file kept.)
    library.session.bump_generation();
    finish_sequences(&mut library, &mut dialog, |_| panic!("read again"));
    assert!(dialog.can_stack());
    assert_eq!(library.auto_stacks_of(&dialog), [vec![a, b]]);
    Ok(())
}

#[test]
fn grouping_puts_the_active_photo_on_top_even_for_a_stack_whose_top_is_filtered_out() -> Result<()>
{
    let (_d, mut library, ids) = stack_library(&["a.RAF", "b.RAF", "c.RAF"])?;
    let [a, b, c] = ids[..] else { panic!() };
    library.select(Some(a));
    library.stack_action(StackAction::Group, vec![a, b]);
    library
        .session
        .set_ratings(&[(b, 3, 0, String::new()), (c, 3, 0, String::new())])?;
    library.filters.rating = Some(3);
    library.filter();
    // a is filtered out: b shows for the collapsed stack.
    assert_eq!(library.shown(), [b, c]);
    library.select(Some(b));
    library.selection.selected = [b, c].into();
    library.stack_action(StackAction::Group, vec![b, c]);
    assert_eq!(library.session.catalog().stack_of(a)?, [b, a, c]);
    assert_eq!(library.shown(), [b]);
    assert_eq!(library.selected(), Some(b));
    Ok(())
}

#[test]
fn a_filmstrip_badge_collapses_an_open_stack_shown_whole() -> Result<()> {
    let (_d, mut library, ids) = stack_library(&["a.RAF", "b.RAF"])?;
    let [a, b] = ids[..] else { panic!() };
    library.select(Some(a));
    library.stack_action(StackAction::Group, vec![a, b]);
    library.stack_action(StackAction::Toggle, vec![a]);
    assert_eq!(library.shown(), [a, b]);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1200., 800.));
    let frame = |library: &mut Library, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                library.filmstrip_panel(ui, Some(a), Module::Library, None);
            },
        );
        output.textures_delta.clear();
    };
    frame(&mut library, vec![]);
    let badge = ctx
        .read_response(egui::Id::new(("strip-stack-badge", a)))
        .expect("the top photo's badge")
        .rect
        .center();
    let click = |pressed| egui::Event::PointerButton {
        pos: badge,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut library, vec![egui::Event::PointerMoved(badge)]);
    frame(&mut library, vec![click(true)]);
    // The click shortens the list under the strip as it draws.
    frame(&mut library, vec![click(false)]);
    assert_eq!(library.shown(), [a]);
    frame(&mut library, vec![]);
    Ok(())
}
#[test]
fn edited_previews_are_asked_ahead_only_at_full_pace_in_order_from_the_view() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let (queue, jobs) = previews::EditQueue::detached();
    let (result_tx, results) = std::sync::mpsc::channel();
    library.cache.edit_tx = queue;
    library.cache.edit_rx = results;
    let photos = library.session.photos().to_vec();
    let order: Vec<usize> = (0..photos.len()).collect();
    let edit = |_| Some(previews::EditSource::saved(Default::default()));
    let asked = |jobs: &previews::Sent| {
        std::iter::from_fn(|| jobs.try_recv())
            .map(|job| match job {
                previews::EditJob::Render { id, ahead, .. } => {
                    assert!(ahead);
                    id
                }
                previews::EditJob::Store { .. } | previews::EditJob::Convert { .. } => {
                    panic!("not a render")
                }
            })
            .collect::<Vec<_>>()
    };
    // Develop in front: nothing ahead.
    library.cache.request_ahead(&photos, (0, &order), 2, edit);
    assert!(asked(&jobs).is_empty());
    library.cache.set_pace(Pace::Full);
    // Not while embedded previews asked for are still coming.
    library.cache.pending.insert(photos[0].path.clone());
    library.cache.request_ahead(&photos, (0, &order), 2, edit);
    assert!(asked(&jobs).is_empty());
    library.cache.pending.clear();
    // Before the grid is drawn its range ends at usize::MAX: from the first.
    library
        .cache
        .request_ahead(&photos, (0, &order), usize::MAX, |_| None);
    assert!(asked(&jobs).is_empty());
    assert_eq!(library.cache.edited_requested.len(), photos.len());
    library.cache.edited_requested.clear();
    // Photo b is shown, so asked already; the rest from after the view on.
    library.cache.edited_requested.insert(photos[1].id, 99);
    library.cache.request_ahead(&photos, (0, &order), 2, edit);
    assert_eq!(asked(&jobs), [photos[2].id, photos[3].id, photos[0].id]);
    assert_eq!(library.cache.ahead.len(), 3);
    assert_eq!(library.cache.edits_pending, 0);
    // Asked once.
    library.cache.request_ahead(&photos, (0, &order), 2, edit);
    assert!(asked(&jobs).is_empty());
    // Kept: asked again only when shown, from the cache.
    let ticket = library.cache.edited_requested[&photos[2].id];
    result_tx.send(previews::EditResult::Kept(photos[2].id, ticket))?;
    library.poll_previews();
    assert!(library.cache.kept.contains(&photos[2].id));
    assert!(!library.cache.edited_requested.contains_key(&photos[2].id));
    assert_eq!(library.cache.ahead.len(), 2);
    assert!(!library.has_edited_thumbnail(photos[2].id));
    library.cache.request_ahead(&photos, (0, &order), 2, edit);
    assert!(asked(&jobs).is_empty());
    // Given up for Develop: asked ahead again once back at full pace.
    let ticket = library.cache.edited_requested[&photos[3].id];
    result_tx.send(previews::EditResult::Skipped(photos[3].id, ticket))?;
    library.poll_previews();
    library.cache.request_ahead(&photos, (0, &order), 2, edit);
    assert_eq!(asked(&jobs), [photos[3].id]);
    // Another list from the same position, as another folder at its top:
    // asked over again, the first photo after the view first.
    let other = [3, 2, 1, 0];
    library.cache.edited_requested.remove(&photos[1].id);
    library.cache.request_ahead(&photos, (1, &other), 2, edit);
    assert_eq!(asked(&jobs), [photos[1].id]);
    // Failed ahead, its file offline say: tried again once shown, not before.
    let ticket = library.cache.edited_requested[&photos[3].id];
    result_tx.send(previews::EditResult::Failed(photos[3].id, ticket))?;
    library.poll_previews();
    library.cache.request_ahead(&photos, (1, &other), 2, edit);
    assert!(asked(&jobs).is_empty());
    library
        .cache
        .request_edited_in(PreviewSlot::Grid, &photos[3], || edit(photos[3].id));
    assert!(matches!(
        jobs.try_recv(),
        Some(previews::EditJob::Render { ahead: false, .. })
    ));
    // Another list again: what was asked ahead and not started is dropped.
    library.cache.edited_requested.remove(&photos[0].id);
    library.cache.request_ahead(&photos, (2, &other), 2, edit);
    assert_eq!(jobs.dropped(), 0);
    library.cache.request_ahead(&photos, (3, &other), 2, edit);
    assert_eq!(jobs.dropped(), 1);
    assert_eq!(asked(&jobs), [photos[0].id]);
    // Shown by the time it is done: shown.
    let ticket = library.cache.edited_requested[&photos[0].id];
    result_tx.send(previews::EditResult::Ready(
        photos[0].id,
        ticket,
        image::RgbImage::new(4, 4),
    ))?;
    library.poll_previews();
    assert!(library.has_edited_thumbnail(photos[0].id));
    Ok(())
}
/// An immediate-mode demand pass unions drawn consumers, clears only un-drawn
/// consumers at pass end, and triggers `request_ahead` from `grid_shown.end`.
#[test]
fn egui_demand_pass_clears_undrawn_consumers_and_drives_request_ahead() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF", "c.RAF", "d.RAF"])?;
    let photos = library.session.photos().to_vec();
    for p in &photos {
        let r = crate::model::recipe::Recipe {
            exposure: 0.5,
            ..Default::default()
        };
        let identity = crate::storage::Identity::read(&p.path)?;
        library.session.save_edit(
            p.id,
            &p.path,
            &identity,
            &r,
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )?;
    }
    let (thumb_tx, _thumb_rx) = std::sync::mpsc::sync_channel(16);
    library.cache.thumb_tx = thumb_tx;
    let jobs = library.detach_edited_previews();
    library.set_preview_pace(Pace::Full);
    library.grid_shown = 0..2;

    // Pass 1: Grid draws photo 0 and Filmstrip draws photo 1.
    library.begin_egui_demand_pass();
    library.begin_preview_slot(PreviewSlot::Grid);
    library.request_previews_in(PreviewSlot::Grid, &photos[0]);
    library.commit_preview_slot(PreviewSlot::Grid, 0);
    library.begin_preview_slot(PreviewSlot::Filmstrip);
    library.request_previews_in(PreviewSlot::Filmstrip, &photos[1]);
    library.commit_preview_slot(PreviewSlot::Filmstrip, 0);
    library.cache.pending.clear();
    library.end_egui_demand_pass();

    assert!(library.cache.slot_contains_photo(photos[0].id));
    assert!(library.cache.slot_contains_photo(photos[1].id));
    let queued_ahead: Vec<PhotoId> = std::iter::from_fn(|| jobs.try_recv())
        .filter_map(|job| match job {
            previews::EditJob::Render {
                id, ahead: true, ..
            } => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(queued_ahead, vec![photos[2].id, photos[3].id]);

    // Pass 2: Filmstrip still draws photo 1, Grid is hidden (e.g. Develop).
    library.begin_egui_demand_pass();
    library.begin_preview_slot(PreviewSlot::Filmstrip);
    library.request_previews_in(PreviewSlot::Filmstrip, &photos[1]);
    library.commit_preview_slot(PreviewSlot::Filmstrip, 0);
    library.end_egui_demand_pass();

    assert!(!library.cache.slot_contains_photo(photos[0].id));
    assert!(library.cache.slot_contains_photo(photos[1].id));
    Ok(())
}
/// Page Up and Page Down move the active photo a screen of rows, in its
/// column, and Shift extends the selection; past the ends they stop at the
/// first or last photo.
#[test]
fn page_keys_move_the_active_photo_a_screen_at_a_time() -> Result<()> {
    let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i"].map(|n| format!("{n}.RAF"));
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (_directory, mut library) = library_of(&names)?;
    let ids = ids_of(&library);
    // Two columns and two rows a screen: rows ab, cd, ef, gh, i.
    library.grid_columns = 2;
    library.grid_page_rows = 2;
    let ctx = egui::Context::default();
    let press = |library: &mut Library, key, modifiers| {
        let events = vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }];
        let mut output = ctx.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| library.selection_keys(ui.ctx()),
        );
        output.textures_delta.clear();
    };
    library.select(Some(ids[1]));
    press(&mut library, egui::Key::PageDown, egui::Modifiers::NONE);
    assert_eq!(library.selected(), Some(ids[5]));
    assert!(library.scroll_to_active);
    press(&mut library, egui::Key::PageDown, egui::Modifiers::NONE);
    assert_eq!(library.selected(), Some(ids[8]));
    press(&mut library, egui::Key::PageUp, egui::Modifiers::NONE);
    assert_eq!(library.selected(), Some(ids[4]));
    press(&mut library, egui::Key::PageUp, egui::Modifiers::SHIFT);
    assert_eq!(library.selected(), Some(ids[0]));
    assert_eq!(library.selected_ids(), ids[..5]);
    press(&mut library, egui::Key::PageUp, egui::Modifiers::NONE);
    assert_eq!(library.selected_ids(), [ids[0]]);
    Ok(())
}
/// A page is the rows wholly in view: with the grid scrolled half a row,
/// Page Down lands on the row cut off at the bottom, never past it.
#[test]
fn a_page_is_the_rows_wholly_in_view() -> Result<()> {
    let names: Vec<String> = (0..60).map(|n| format!("{n:02}.RAF")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (_directory, mut library) = library_of(&names)?;
    let ids = ids_of(&library);
    let ctx = egui::Context::default();
    let run = |library: &mut Library, events: Vec<egui::Event>| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000., 700.),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            library.selection_keys(ui.ctx());
            library.grid(
                ui,
                &mut Default::default(),
                false,
                None,
                Default::default(),
                Default::default(),
            );
        });
        output.textures_delta.clear();
    };
    let key = |key| {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    };
    // 1000 by 700 less 16 px margins: five columns of 193 px rows in a
    // 668 px view, three rows and a half.
    run(&mut library, vec![]);
    assert_eq!(library.grid_columns, 5);
    assert_eq!(library.grid_page_rows, 3);
    // Scrolled half a row: rows 1 and 2 are whole, 0 and 3 cut off.
    library.ui.grid_offset = 96.;
    library.keep_in_place = Some((ids[0], 0));
    run(&mut library, vec![]);
    assert_eq!(library.ui.grid_offset, 96.);
    assert_eq!(library.grid_page_rows, 2);
    library.select(Some(ids[5]));
    run(&mut library, key(egui::Key::PageDown));
    assert_eq!(library.selected(), Some(ids[15]));
    // The grid scrolls to show all of row 3, and the page is whole again.
    run(&mut library, vec![]);
    assert!(library.ui.grid_offset <= 3. * 193. && 4. * 193. <= library.ui.grid_offset + 668.);
    assert_eq!(library.grid_page_rows, 3);
    run(&mut library, key(egui::Key::PageUp));
    assert_eq!(library.selected(), Some(ids[0]));
    Ok(())
}

/// Issue 808 (M3): a virtual copy removed while the catalog cannot be read again
/// leaves what the Library shows and selects, as its id may be given to the next
/// new photo.
#[test]
fn a_copy_removed_when_the_catalog_cannot_be_read_again_leaves_the_library() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    image::RgbImage::new(8, 8).save(photos.join("a.jpg"))?;
    let db = dir.path().join("test.rawmakase");
    crate::catalog::Catalog::create(&db)?.add_folder(&photos)?;
    let mut library = Library::load(&db, egui::Context::default())?;
    let a = library.session.photos()[0].id;
    let copy = library.create_virtual_copy(a)?.value;
    assert!(library.is_selected(copy) && library.shown().contains(&copy));
    library
        .session
        .catalog()
        .db_for_tests()
        .execute_batch("ALTER TABLE collections RENAME TO collections_gone")?;
    let removed = library.remove_virtual_copy(copy)?;
    assert!(removed.listed.is_err());
    assert!(library.photo(copy).is_none());
    assert!(!library.shown().contains(&copy));
    assert!(!library.is_selected(copy));
    Ok(())
}

/// When the catalog can't be read again after a change made through another
/// connection, the Library shows no photo, folder or root, so none can be changed
/// under an id that may now name another; collections and overrides stay as
/// listed, and what background readers read before is dropped.
#[test]
fn a_failed_reread_after_a_change_leaves_nothing_to_change() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    image::RgbImage::new(8, 8).save(photos.join("a.jpg"))?;
    image::RgbImage::new(8, 8).save(photos.join("b.jpg"))?;
    let db = dir.path().join("test.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&db)?;
    catalog.add_folder(&photos)?;
    let a = catalog.photos()?[0].id;
    let quick = catalog.quick_collection()?;
    catalog.change_collection(quick, &[a], &[])?;
    drop(catalog);
    let mut library = Library::load(&db, egui::Context::default())?;
    let folder = library.session.folders()[0].id;
    library.filters.folder_scope = Some(HashSet::from([folder]));
    library.selected_folders = folder_selection::FolderSelection::one("all");
    assert_eq!(library.shown().len(), 2);
    assert!(!library.session.roots().is_empty());
    let ids = |l: &Library| {
        l.session
            .collections()
            .iter()
            .map(|c| c.id)
            .collect::<Vec<_>>()
    };
    let collections = ids(&library);
    assert!(!collections.is_empty());
    let overrides = library.session.overrides().clone();
    let generation = library.session.generation();
    library
        .session
        .catalog()
        .db_for_tests()
        .execute_batch("ALTER TABLE collections RENAME TO collections_gone")?;

    assert!(library.reread_after(&[], &[]).is_err());
    assert!(library.session.photos().is_empty());
    assert!(library.session.folders().is_empty());
    assert!(library.session.roots().is_empty());
    assert!(library.session.collection_photos().is_empty());
    assert!(library.session.previous_import().is_empty());
    assert_eq!(ids(&library), collections);
    assert_eq!(library.session.overrides(), &overrides);
    assert_ne!(library.session.generation(), generation);
    assert!(library.filters.folder_scope.is_none());
    assert!(library.selected_folders.is_empty());
    assert!(library.shown().is_empty());
    assert!(library.photo(a).is_none());
    Ok(())
}

/// A Loupe on the middle of three photos, `a`, `b` and `c`.
fn loupe_on_middle() -> Result<(tempfile::TempDir, Library, [PhotoId; 3])> {
    let directory = tempfile::tempdir()?;
    let photos = directory.path().join("photos");
    std::fs::create_dir(&photos)?;
    for f in ["a.RAF", "b.RAF", "c.RAF"] {
        std::fs::write(photos.join(f), b"synthetic raw")?;
    }
    let db = directory.path().join("photos.rawmakase");
    Catalog::create(&db)?.add_folder(&photos)?;
    let mut library = Library::load(&db, egui::Context::default())?;
    library.wait_for_availability();
    let id = |l: &Library, name: &str| {
        l.session
            .photos()
            .iter()
            .find(|p| p.filename == name)
            .unwrap()
            .id
    };
    let ids = [
        id(&library, "a.RAF"),
        id(&library, "b.RAF"),
        id(&library, "c.RAF"),
    ];
    library.select(Some(ids[1]));
    library.open_loupe();
    Ok((directory, library, ids))
}

#[test]
fn the_loupe_keeps_its_photo_moved_or_renamed() -> Result<()> {
    let (_d, mut library, [_, b, _]) = loupe_on_middle()?;
    library.reread_after(&[], &[b])?;
    assert!(library.loupe_open());
    assert_eq!(library.selected(), Some(b));
    Ok(())
}

#[test]
fn the_loupe_keeps_its_photo_said_removed_but_still_in_the_catalog() -> Result<()> {
    // A file operation whose outcome is unknown forgets all its photos as if
    // they were removed; one still in the catalog stays in the Loupe.
    let (_d, mut library, [_, b, _]) = loupe_on_middle()?;
    library.reread_after(&[b], &[])?;
    assert!(library.loupe_open());
    assert_eq!(library.selected(), Some(b));
    Ok(())
}

/// A neighbour the Loupe prepared ahead and had not taken yet when its file
/// was saved again is of the version before: dropped, and the new version
/// shown when it is chosen.
#[test]
fn a_neighbour_prepared_before_a_save_is_not_shown() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().canonicalize()?.join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::from_pixel(300, 200, image::Rgb([200, 120, 40])).save(folder.join("a.jpg"))?;
    image::RgbImage::from_pixel(300, 200, image::Rgb([40, 120, 200])).save(folder.join("b.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let id = |library: &Library, name: &str| {
        library
            .session
            .photos()
            .iter()
            .find(|p| p.filename == name)
            .unwrap()
            .id
    };
    let (a, b) = (id(&library, "a.jpg"), id(&library, "b.jpg"));
    library.select(Some(a));
    library.open_loupe();
    let frame = |library: &mut Library| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200., 800.),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            library.grid(
                ui,
                &mut Default::default(),
                true,
                None,
                Default::default(),
                Default::default(),
            );
        });
        output.textures_delta.clear();
    };
    frame(&mut library);
    library.ui.loupe.wait(&ctx);
    // b is prepared ahead; its result comes in, not taken by a frame yet.
    frame(&mut library);
    std::thread::sleep(std::time::Duration::from_millis(1500));
    // b saved again, upright now.
    let b_path = folder.join("b.jpg");
    image::RgbImage::from_pixel(200, 300, image::Rgb([40, 120, 200])).save(&b_path)?;
    library.file_rewritten(&b_path);
    library.select(Some(b));
    frame(&mut library);
    library.ui.loupe.wait(&ctx);
    frame(&mut library);
    let [w, h] = library.ui.loupe.texture_size().expect("shown");
    assert!(h > w, "the version saved, upright: {w} × {h}");
    Ok(())
}
/// Read Metadata from Files gives a photo without a location the one its
/// camera's EXIF has, keeps a location the user removed, and Undo takes it
/// back with the rest.
#[test]
fn read_metadata_from_files_fills_the_cameras_gps() -> Result<()> {
    use crate::metadata::Location;
    let (dir, mut library) = library_of(&["a.tif", "b.tif", "c.tif"])?;
    let tiff = crate::exif::gps_fixture::tiff(&crate::exif::gps_fixture::coordinates(
        "N",
        [(40, 1), (42, 1), (5363, 100)],
        "W",
        [(73, 1), (59, 1), (5480, 100)],
    ));
    for name in ["a.tif", "b.tif", "c.tif"] {
        std::fs::write(dir.path().join("photos").join(name), &tiff)?;
    }
    // A sidecar that can't be read may hold a location: none is guessed.
    std::fs::write(dir.path().join("photos/c.tif.xmp"), b"<x:xmpmeta><rdf:RDF>")?;
    let id = |library: &Library, name: &str| {
        library
            .session
            .photos()
            .iter()
            .find(|p| p.filename == name)
            .unwrap()
            .id
    };
    let (a, b, c) = (
        id(&library, "a.tif"),
        id(&library, "b.tif"),
        id(&library, "c.tif"),
    );
    library
        .session
        .catalog_mut_for_tests()
        .clear_location(&[b])?;
    library.read_metadata_from_files(&[a, b, c], Default::default(), Default::default())?;
    while library.reread.is_some() {
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_reread();
    }
    let location =
        |library: &Library, id| library.session.catalog().descriptive(id).unwrap().location;
    assert!(
        matches!(location(&library, a), Some(Location::At { lat, lon, .. })
            if (lat - 40.7148972).abs() < 1e-6 && (lon + 73.9985556).abs() < 1e-6)
    );
    assert_eq!(location(&library, b), Some(Location::Cleared));
    assert_eq!(location(&library, c), None);
    let done = library.take_descriptive_done();
    assert_eq!(done.len(), 1);
    library.restore_descriptive(&done[0].before, &done[0].after, &done[0].ratings_before)?;
    assert_eq!(location(&library, a), None);
    Ok(())
}

/// Folders `keys` of root 42, chosen in the Folders panel as Cmd-clicks
/// choose them.
fn several_chosen(keys: &[&str]) -> folder_selection::FolderSelection {
    use super::folder_selection::Click;
    let mut selected = folder_selection::FolderSelection::default();
    for key in keys {
        selected.click(&format!("root:42/{key}"), Click::Toggle, &[]);
    }
    selected
}
/// A folder of several chosen, dragged, takes them all: dropped where
/// every one can go, never where one already is, and the pointer says how
/// many go.
#[test]
fn a_folder_of_several_chosen_drags_them_all() {
    use crate::catalog::FolderId;
    let ctx = egui::Context::default();
    let node = |logical: &str, id: u32| FolderNode {
        key: format!("root:42/{logical}"),
        name: logical.rsplit('/').next().unwrap().into(),
        in_root: RootId(42),
        logical: logical.into(),
        folder: Some(FolderId(id as _)),
        ..Default::default()
    };
    let (day1, y2025, y2023) = (node("2024/day1", 1), node("2025", 2), node("2023", 3));
    let selected = several_chosen(&["2024/day1", "2023/day3"]);
    let mut expanded = HashSet::new();
    let mut frame = |events: Vec<egui::Event>| {
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(360., 240.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                for n in [&day1, &y2025, &y2023] {
                    actions.push(folder_tree_row(ui, n, 0, &mut expanded, &selected, true));
                }
            },
        );
        output.textures_delta.clear();
        let texts: Vec<String> = output
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect();
        (actions, texts)
    };
    let press = |at: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let (row1, row2, row3) = (
        egui::pos2(120., 11.),
        egui::pos2(120., 33.),
        egui::pos2(120., 55.),
    );
    frame(vec![]);
    frame(vec![egui::Event::PointerMoved(row1), press(row1, true)]);
    frame(vec![egui::Event::PointerMoved(row1 + Vec2::new(0., 12.))]);
    let (_, texts) = frame(vec![egui::Event::PointerMoved(row2)]);
    assert!(texts.iter().any(|t| t == "2 folders"), "{texts:?}");
    let (actions, _) = frame(vec![press(row2, false)]);
    let dropped = actions.into_iter().flatten().find_map(|a| match a {
        TreeAction::DropFolders {
            folders,
            to_root,
            to,
        } => Some((folders, to_root, to)),
        _ => None,
    });
    assert_eq!(
        dropped,
        Some((
            vec![
                (RootId(42), "2023/day3".to_string()),
                (RootId(42), "2024/day1".to_string())
            ],
            RootId(42),
            "2025".to_string()
        ))
    );
    // Onto the folder one of them is in: no drop.
    frame(vec![egui::Event::PointerMoved(row1), press(row1, true)]);
    frame(vec![egui::Event::PointerMoved(row1 + Vec2::new(0., 12.))]);
    frame(vec![egui::Event::PointerMoved(row3)]);
    let (actions, _) = frame(vec![press(row3, false)]);
    assert!(!actions.into_iter().flatten().any(|a| matches!(
        a,
        TreeAction::DropFolders { .. } | TreeAction::DropFolder { .. }
    )));
}
/// The menu of a folder of several chosen moves them all; of a folder not
/// among them, that folder alone.
#[test]
fn a_folder_of_several_chosen_offers_to_move_them_all() {
    use crate::catalog::FolderId;
    let node = |logical: &str| FolderNode {
        key: format!("root:42/{logical}"),
        name: logical.rsplit('/').next().unwrap().into(),
        in_root: RootId(42),
        logical: logical.into(),
        folder: Some(FolderId(1)),
        ids: [FolderId(1)].into_iter().collect(),
        ..Default::default()
    };
    let selected = several_chosen(&["2024/day1", "2024/day2", "2023/day3"]);
    let (labels, action) = tree_menu_in(&node("2024/day2"), "Move 3 Folders…", true, &selected);
    assert!(!labels.iter().any(|l| l == "Move Folder…"), "{labels:?}");
    match action {
        Some(TreeAction::MoveFolders { folders }) => assert_eq!(
            folders,
            [
                (RootId(42), "2023/day3".to_string()),
                (RootId(42), "2024/day1".to_string()),
                (RootId(42), "2024/day2".to_string())
            ]
        ),
        _ => panic!("not asked where they go: {labels:?}"),
    }
    let (labels, action) = tree_menu_in(&node("2025"), "Move Folder…", true, &selected);
    assert!(
        matches!(&action, Some(TreeAction::MoveFolder { logical, .. }) if logical == "2025"),
        "{labels:?}"
    );
}
/// A folder dragged onto a drive's row lights it and is dropped there, to
/// go beside its root folders; a root folder dragged there isn't taken.
#[test]
fn a_folder_dragged_onto_a_drive_row_is_dropped_there() {
    use crate::catalog::FolderId;
    let ctx = egui::Context::default();
    let node = |logical: &str, root: Option<RootId>| FolderNode {
        key: match logical {
            "" => "root:42".into(),
            l => format!("root:42/{l}"),
        },
        name: logical.rsplit('/').next().unwrap_or("Lightroom").into(),
        in_root: RootId(42),
        root,
        logical: logical.into(),
        folder: Some(FolderId(1)),
        ..Default::default()
    };
    let drive = crate::platform::volume::Volume {
        name: "Images".into(),
        mount: Some("/Volumes/Images".into()),
        id: None,
    };
    let selected = folder_selection::FolderSelection::default();
    let mut expanded = HashSet::new();
    let mut run = |source: &FolderNode, events: Vec<egui::Event>| {
        let mut dropped = None;
        let mut lit = false;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(360., 240.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                let takes = |d: &DraggedFolder| d.folders.iter().all(|(_, f)| !f.is_empty());
                let row = volumes::volume_row(ui, &drive, Some(true), None, 3, true, &takes);
                lit = row
                    .dnd_hover_payload::<DraggedFolder>()
                    .is_some_and(|d| takes(&d));
                if let Some(d) = tree::released::<DraggedFolder>(&row)
                    && takes(&d)
                {
                    dropped = Some(d.folders.clone());
                }
                folder_tree_row(ui, source, 0, &mut expanded, &selected, true);
            },
        );
        output.textures_delta.clear();
        (dropped, lit)
    };
    let press = |at: egui::Pos2, pressed: bool| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let (drive_at, row_at) = (egui::pos2(120., 14.), egui::pos2(120., 39.));
    let day = node("2022", None);
    run(&day, vec![]);
    run(
        &day,
        vec![egui::Event::PointerMoved(row_at), press(row_at, true)],
    );
    run(
        &day,
        vec![egui::Event::PointerMoved(row_at - Vec2::new(0., 12.))],
    );
    let (_, lit) = run(&day, vec![egui::Event::PointerMoved(drive_at)]);
    assert!(lit, "the drive row is lit");
    let (dropped, _) = run(&day, vec![press(drive_at, false)]);
    assert_eq!(dropped, Some(vec![(RootId(42), "2022".to_string())]));
    // A root folder isn't taken there.
    let root = node("", Some(RootId(42)));
    run(
        &root,
        vec![egui::Event::PointerMoved(row_at), press(row_at, true)],
    );
    run(
        &root,
        vec![egui::Event::PointerMoved(row_at - Vec2::new(0., 12.))],
    );
    let (_, lit) = run(&root, vec![egui::Event::PointerMoved(drive_at)]);
    assert!(!lit);
    let (dropped, _) = run(&root, vec![press(drive_at, false)]);
    assert_eq!(dropped, None);
}

/// Where folders dropped on a drive go: the folder its root folders are in,
/// never above the drive's top, nor inside a root.
#[test]
fn folders_dropped_on_a_drive_go_beside_its_root_folders() {
    let images = crate::platform::volume::Volume {
        name: "Images".into(),
        mount: Some("/Volumes/Images".into()),
        id: None,
    };
    let p = |s: &str| PathBuf::from(s);
    let at = |roots: &[&str]| {
        volumes::beside_roots(&images, &roots.iter().map(|r| p(r)).collect::<Vec<_>>())
    };
    assert_eq!(
        at(&["/Volumes/Images/2023", "/Volumes/Images/Lightroom"]),
        Some(p("/Volumes/Images"))
    );
    // Deeper than the drive's top: beside them, where they are.
    assert_eq!(
        at(&["/Volumes/Images/Photos/2023", "/Volumes/Images/Photos/2024"]),
        Some(p("/Volumes/Images/Photos"))
    );
    assert_eq!(
        at(&[
            "/Volumes/Images/Photos/2023",
            "/Volumes/Images/Archive/old/2019"
        ]),
        Some(p("/Volumes/Images"))
    );
    // A root that is the whole drive holds everything on it.
    assert_eq!(at(&["/Volumes/Images"]), None);
    assert_eq!(at(&["/Volumes/Images", "/Volumes/Images/2023"]), None);
    let startup = crate::platform::volume::Volume {
        name: "Macintosh HD".into(),
        mount: None,
        id: None,
    };
    assert_eq!(
        volumes::beside_roots(&startup, &[p("/Users/me/Pictures/2023")]),
        Some(p("/Users/me/Pictures"))
    );
    assert_eq!(volumes::beside_roots(&startup, &[p("/Photos")]), None);
}

/// A Windows drive's root folders, kept canonical with `\\?\`, go beside
/// them on the drive its letter names, however each path is written.
#[cfg(windows)]
#[test]
fn folders_dropped_on_a_windows_drive_go_beside_its_canonical_root_folders() {
    let d = crate::platform::volume::Volume {
        name: "Images (D:)".into(),
        mount: Some(r"D:\".into()),
        id: Some("1234-ABCD".into()),
    };
    let p = |s: &str| PathBuf::from(s);
    let at =
        |roots: &[&str]| volumes::beside_roots(&d, &roots.iter().map(|r| p(r)).collect::<Vec<_>>());
    assert_eq!(at(&[r"\\?\D:\Photos\2023"]), Some(p(r"D:\Photos")));
    assert_eq!(
        at(&[r"\\?\D:\Photos\2023", r"D:\Photos\2024"]),
        Some(p(r"D:\Photos"))
    );
    // Not on another drive, nor above a root that is the whole drive.
    assert_eq!(at(&[r"\\?\E:\Photos\2023"]), None);
    assert_eq!(at(&[r"\\?\D:\"]), None);
}

/// Windows' system drive is its startup disk: nothing goes into its top,
/// nor into `C:\Users` beside the folders of several users.
#[cfg(windows)]
#[test]
fn folders_dropped_on_the_windows_system_drive_go_two_folders_down() {
    let c = crate::platform::volume::Volume {
        name: "Windows (C:)".into(),
        mount: Some(r"C:\".into()),
        id: Some("1234-ABCD".into()),
    };
    let p = |s: &str| PathBuf::from(s);
    let at =
        |roots: &[&str]| volumes::beside_roots(&c, &roots.iter().map(|r| p(r)).collect::<Vec<_>>());
    assert_eq!(at(&[r"\\?\C:\Photos"]), None);
    assert_eq!(
        at(&[r"C:\Users\a\Pictures\2023", r"C:\Users\b\Pictures\2024"]),
        None
    );
    assert_eq!(
        at(&[r"\\?\C:\Users\me\Pictures\2023"]),
        Some(p(r"C:\Users\me\Pictures"))
    );
}

/// A drive row lit as a folder is dragged over it, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]): the drive "Images" with its root folders,
/// and Lightroom's `2022` being dragged onto it.
#[test]
fn shots_of_a_folder_dragged_onto_a_drive() {
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return;
    }
    let node = |key: &str, name: &str, logical: &str, root: Option<RootId>| FolderNode {
        key: key.into(),
        name: name.into(),
        in_root: RootId(1),
        root,
        logical: logical.into(),
        count: 120,
        own_count: 120,
        ..Default::default()
    };
    let images = crate::platform::volume::Volume {
        name: "Images".into(),
        mount: Some("/Volumes/Images".into()),
        id: None,
    };
    let mut lightroom = node("root:4", "Lightroom", "", Some(RootId(4)));
    for year in ["2022", "2024", "2025", "2026"] {
        lightroom.children.insert(
            year.into(),
            node(&format!("root:4/{year}"), year, year, None),
        );
    }
    let roots = [
        node("root:1", "2023", "", Some(RootId(1))),
        node("root:2", "2024", "", Some(RootId(2))),
        node("root:3", "2025", "", Some(RootId(3))),
        lightroom,
    ];
    let selected = folder_selection::FolderSelection::default();
    crate::app::ui::shots::shot_hovering(
        "drive-row-folder-dropped",
        Vec2::new(320., 260.),
        Some(egui::pos2(150., 22.)),
        |_, ctx| {
            egui::DragAndDrop::set_payload(
                ctx,
                DraggedFolder {
                    folders: vec![(RootId(4), "2022".into())],
                    name: "2022".into(),
                },
            );
        },
        move |_, ctx| {
            let mut expanded: HashSet<String> = ["root:4".to_string()].into();
            crate::app::ui::shots::panel(ctx, 300., |ui| {
                let takes = |_: &DraggedFolder| true;
                volumes::volume_row(
                    ui,
                    &images,
                    Some(true),
                    Some((1_743_000_000_000, 4_000_000_000_000)),
                    480,
                    true,
                    &takes,
                );
                for root in &roots {
                    folder_tree_row(ui, root, 0, &mut expanded, &selected, true);
                }
            });
        },
    );
}
/// Zoomed in Compare, both photos show their 1:1 pixels at the same level and
/// place while focus is linked, and a drag on one pans both; unlinked, Z zooms
/// the active photo alone, and Sync matches the candidate to the select.
/// Leaving Compare lets go of both photos' pixels.
#[test]
fn compare_zooms_and_pans_both_photos_while_focus_is_linked() -> Result<()> {
    use compare::Side;
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    // Photos of different sizes: a linked drag keeps the same point of both
    // in the middle.
    for (name, width, height) in [("a.jpg", 3000, 2000), ("b.jpg", 1500, 1000)] {
        image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        })
        .save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut frame = |library: &mut Library, events: Vec<egui::Event>| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    None,
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
    };
    let settled = |library: &mut Library, frame: &mut dyn FnMut(&mut Library, Vec<egui::Event>)| {
        frame(library, vec![]);
        for pane in &mut library.ui.compare.panes {
            pane.regions.wait();
        }
        frame(library, vec![]);
    };
    frame(&mut library, vec![]);
    let pans = |library: &Library| library.ui.compare.panes.each_ref().map(|p| p.zoom.pan);
    // Z zooms both in, each read from its own file at 1:1.
    library.toggle_compare_zoom();
    settled(&mut library, &mut frame);
    for ((pane, id), full) in library
        .ui
        .compare
        .panes
        .iter()
        .zip(&ids)
        .zip([[3000, 2000], [1500, 1000]])
    {
        assert!(pane.zoom.on);
        assert_eq!(pane.regions.photo, Some(*id));
        assert_eq!(pane.regions.full, Some(full));
        assert!(pane.regions.region.is_some());
    }
    // A drag on the candidate pans both alike.
    let on = egui::pos2(900., 300.);
    let press = |pressed| egui::Event::PointerButton {
        pos: on,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(
        &mut library,
        vec![egui::Event::PointerMoved(on), press(true)],
    );
    let dragged = on - egui::vec2(200., 100.);
    frame(&mut library, vec![egui::Event::PointerMoved(dragged)]);
    frame(
        &mut library,
        vec![egui::Event::PointerMoved(dragged), press(false)],
    );
    frame(&mut library, vec![]);
    let [select, candidate] = pans(&library);
    assert_eq!(select, candidate);
    assert!(select[0] > 0.5 && select[1] > 0.5, "{select:?}");
    // A click on the select's caption makes it active, and leaves the zoom.
    // The caption is the pane's foot: the toolbar under it is the editor's,
    // not drawn here.
    let caption = egui::pos2(200., 800. - stage::MARGIN - 13.);
    let click = |pressed| egui::Event::PointerButton {
        pos: caption,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(
        &mut library,
        vec![egui::Event::PointerMoved(caption), click(true)],
    );
    frame(&mut library, vec![click(false)]);
    assert_eq!(library.ui.compare.active, Side::Select);
    assert!(library.ui.compare.panes.iter().all(|p| p.zoom.on));
    // Unlinked, Z zooms the active photo alone back to Fit, and Sync zooms
    // the candidate as the select is.
    library.ui.compare.unlinked = true;
    library.ui.compare.active = Side::Candidate;
    library.toggle_compare_zoom();
    settled(&mut library, &mut frame);
    let on = library.ui.compare.panes.each_ref().map(|p| p.zoom.on);
    assert_eq!(on, [true, false]);
    assert!(!library.ui.compare.panes[1].regions.holds());
    library.ui.compare.copy_zoom(Side::Select);
    settled(&mut library, &mut frame);
    assert!(library.ui.compare.panes[1].zoom.on);
    assert_eq!(pans(&library)[0], pans(&library)[1]);
    // Back to the grid, neither photo's pixels are held.
    library.close_compare();
    frame(&mut library, vec![]);
    for pane in &library.ui.compare.panes {
        assert!(!pane.regions.holds());
    }
    Ok(())
}

/// A two-finger scroll of `delta` points, as a trackpad sends it.
fn swipe(delta: egui::Vec2) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta,
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Zoomed in Compare, a two-finger scroll over a photo pans it as a drag
/// does, both ways at once: with focus linked the other photo follows, and
/// unlinked it stays. It does nothing at Fit, over a caption or while a
/// button is held, and leaves the active photo as it is. Under the lens that
/// follows the pointer, only a sideways scroll pans, as in Develop: the rest
/// steps the lens's level.
#[test]
fn a_two_finger_scroll_pans_the_photos_zoomed_in_compare() -> Result<()> {
    use compare::Side;
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::from_pixel(3000, 2000, image::Rgb([90, 120, 90]))
            .save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    let mut frame = |library: &mut Library, magnify: bool, events: Vec<egui::Event>| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                magnifier.on = magnify;
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    magnify.then_some(&mut magnifier),
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
        magnifier.level(1.)
    };
    // The pointer at `at`, then a scroll there, with the button `held` or
    // not, and frames until egui's smoothing has handed all of it out.
    let held = std::cell::Cell::new(false);
    let mut scroll = |library: &mut Library, magnify: bool, at: egui::Pos2, delta: egui::Vec2| {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(library, magnify, vec![egui::Event::PointerMoved(at)]);
        for pane in &mut library.ui.compare.panes {
            pane.regions.wait();
        }
        frame(library, magnify, vec![]);
        if held.get() {
            frame(library, magnify, vec![button(true)]);
        }
        let mut level = frame(library, magnify, vec![swipe(delta)]);
        for _ in 0..120 {
            level = frame(library, magnify, vec![]);
        }
        if held.get() {
            // Held too long to be a click, which would zoom out.
            frame(library, magnify, vec![button(false)]);
        }
        level
    };
    let pans = |library: &Library| library.ui.compare.panes.each_ref().map(|p| p.zoom.pan);
    let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3;
    let candidate = egui::pos2(900., 300.);
    let delta = egui::vec2(-300., -200.);
    let middle = [0.5, 0.5];
    // At Fit, nothing to pan.
    scroll(&mut library, false, candidate, delta);
    assert_eq!(pans(&library), [middle, middle]);
    // At 100% each photo is 3000 x 2000 points across: focus linked, both
    // pan alike.
    library.toggle_compare_zoom();
    scroll(&mut library, false, candidate, delta);
    let panned = [0.6, 0.6];
    for pan in pans(&library) {
        assert!(near(pan, panned), "{pan:?}");
    }
    assert_eq!(library.ui.compare.active, Side::Select);
    // Not over the caption at the pane's foot, as for a drag.
    let caption = egui::pos2(900., 800. - stage::MARGIN - 13.);
    scroll(&mut library, false, caption, delta);
    assert!(near(pans(&library)[1], panned), "{:?}", pans(&library));
    // Nor while a button is held, as for a drag.
    held.set(true);
    scroll(&mut library, false, candidate, delta);
    held.set(false);
    assert!(library.ui.compare.panes.iter().all(|p| p.zoom.on));
    assert!(near(pans(&library)[1], panned), "{:?}", pans(&library));
    // Unlinked, the photo scrolled over alone.
    library.ui.compare.unlinked = true;
    scroll(&mut library, false, candidate, -delta);
    assert!(near(pans(&library)[0], panned), "{:?}", pans(&library));
    assert!(near(pans(&library)[1], middle), "{:?}", pans(&library));
    // Under the lens, which shows once the previews are drawn, a vertical
    // scroll steps its level, and a sideways one pans.
    let started = std::time::Instant::now();
    let mut shown = scroll(&mut library, true, candidate, egui::Vec2::ZERO);
    while library.ui.compare.panes[1].lens.is_none() {
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        library.poll_previews();
        shown = scroll(&mut library, true, candidate, egui::Vec2::ZERO);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let stepped = scroll(&mut library, true, candidate, egui::vec2(0., 200.));
    assert_ne!(stepped, shown);
    assert!(near(pans(&library)[1], middle), "{:?}", pans(&library));
    let after = scroll(&mut library, true, candidate, egui::vec2(-300., 0.));
    assert_eq!(after, stepped);
    assert!(near(pans(&library)[1], [0.6, 0.5]), "{:?}", pans(&library));
    Ok(())
}

/// With focus linked in Compare, the photos share one place, which reaches as
/// far as the larger one's edges: a scroll over a photo that fits its pane, or
/// is stopped at its edge, pans the other from where it is rather than making
/// it jump, and a scroll over one still loading leaves it where it is. Both
/// photos move in the same frame.
#[test]
fn a_scroll_over_the_smaller_linked_photo_never_makes_the_other_jump() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    let sizes = [
        ("a.jpg", 3000, 2000),
        ("b.jpg", 500, 400),
        ("c.jpg", 1500, 1000),
        ("d.jpg", 3000, 2000),
    ];
    for (name, width, height) in sizes {
        image::RgbImage::from_pixel(width, height, image::Rgb([90, 120, 90]))
            .save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut frame = |library: &mut Library, events: Vec<egui::Event>| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    None,
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
    };
    // The select beside `candidate`, both zoomed in and panned to `pan`.
    let show = |library: &mut Library,
                frame: &mut dyn FnMut(&mut Library, Vec<egui::Event>),
                candidate: usize,
                pan: [f32; 2]| {
        library.ui.compare.candidate = Some(ids[candidate]);
        for pane in &mut library.ui.compare.panes {
            pane.zoom.set(1.);
            pane.zoom.pan = pan;
        }
        let started = std::time::Instant::now();
        let mut frames = 0;
        while frames < 3 || library.ui.compare.panes.iter().any(|p| p.lens.is_none()) {
            assert!(started.elapsed() < std::time::Duration::from_secs(20));
            frames += 1;
            frame(library, vec![]);
            library.poll_previews();
            for pane in &mut library.ui.compare.panes {
                pane.regions.wait();
            }
        }
        // Read at another size until now, a photo may have been kept within it.
        for pane in &mut library.ui.compare.panes {
            pane.zoom.pan = pan;
        }
        frame(library, vec![]);
    };
    // A scroll over the candidate, and frames until egui's smoothing has
    // handed all of it out.
    let scroll = |library: &mut Library,
                  frame: &mut dyn FnMut(&mut Library, Vec<egui::Event>),
                  delta: egui::Vec2| {
        frame(library, vec![swipe(delta)]);
        for _ in 0..120 {
            frame(library, vec![]);
        }
    };
    let pan = |library: &Library| library.ui.compare.panes[0].zoom.pan;
    let drawn = |library: &Library| {
        let panes = &library.ui.compare.panes;
        panes.each_ref().map(|p| p.lens.as_ref().expect("drawn").at)
    };
    let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3;
    let over = egui::pos2(900., 300.);
    frame(&mut library, vec![egui::Event::PointerMoved(over)]);

    // The candidate fits its pane: the select alone moves, as far as the
    // fingers do.
    show(&mut library, &mut frame, 1, [0.6, 0.6]);
    let before = drawn(&library);
    scroll(&mut library, &mut frame, egui::vec2(0., 20.));
    assert!(near(pan(&library), [0.6, 0.59]), "{:?}", pan(&library));
    let after = drawn(&library);
    assert!((after[0].top() - before[0].top() - 20.).abs() < 0.1);
    assert_eq!(after[1], before[1]);

    // The candidate is stopped at its right edge, short of where the select
    // is: a scroll up or down leaves the select where it is sideways, and one
    // back moves it from there.
    show(&mut library, &mut frame, 2, [0.9, 0.6]);
    scroll(&mut library, &mut frame, egui::vec2(0., 20.));
    assert!(near(pan(&library), [0.9, 0.58]), "{:?}", pan(&library));
    scroll(&mut library, &mut frame, egui::vec2(15., 0.));
    assert!(near(pan(&library), [0.89, 0.58]), "{:?}", pan(&library));

    // A candidate just stepped to, still loading, leaves the select alone.
    show(&mut library, &mut frame, 1, [0.3, 0.3]);
    library.ui.compare.candidate = Some(ids[3]);
    frame(&mut library, vec![swipe(egui::vec2(-5., 0.))]);
    let [x, y] = pan(&library);
    assert!((x - 0.3).abs() < 0.01 && (y - 0.3).abs() < 0.01, "{x} {y}");

    // Two photos of one size are drawn in step in every frame of a scroll.
    show(&mut library, &mut frame, 3, [0.5, 0.5]);
    let before = drawn(&library);
    frame(&mut library, vec![swipe(egui::vec2(-60., -40.))]);
    let after = drawn(&library);
    let moved = [0, 1].map(|i| after[i].min - before[i].min);
    assert!(moved[1].x < -1., "{moved:?}");
    assert!((moved[0] - moved[1]).length() < 0.1, "{moved:?}");
    Ok(())
}

/// Zoomed in on a photo the Loupe shows itself, a JPEG without an edit, a
/// two-finger scroll pans it as over a photo developed there. At Fit it does
/// nothing. Under the lens that follows the pointer, only a sideways scroll
/// pans: the rest steps the lens's level. While that lens waits for the
/// preview of the photo's edit, all of it pans.
#[test]
fn a_two_finger_scroll_pans_a_photo_the_loupe_shows_itself() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::from_pixel(3000, 2000, image::Rgb([90, 120, 90]))
        .save(folder.join("a.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_loupe();
    assert!(library.loupe_develops().is_none());
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    let mut frame = |library: &mut Library,
                     zoom: &mut crate::app::view::navigator::Zoom,
                     magnify: bool,
                     events: Vec<egui::Event>| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                magnifier.on = magnify;
                library.grid(
                    ui,
                    zoom,
                    true,
                    magnify.then_some(&mut magnifier),
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
        magnifier.level(1.)
    };
    let delta = egui::vec2(-300., 200.);
    let over = egui::Event::PointerMoved(egui::pos2(600., 400.));
    let mut scroll = |library: &mut Library,
                      zoom: &mut crate::app::view::navigator::Zoom,
                      magnify: bool,
                      delta: egui::Vec2| {
        frame(library, zoom, magnify, vec![over.clone()]);
        library.ui.loupe.regions.wait();
        frame(library, zoom, magnify, vec![]);
        let mut level = frame(library, zoom, magnify, vec![swipe(delta)]);
        for _ in 0..120 {
            level = frame(library, zoom, magnify, vec![]);
        }
        level
    };
    scroll(&mut library, &mut zoom, false, delta);
    assert_eq!(zoom.pan, [0.5, 0.5]);
    // At 100% the photo is 3000 x 2000 points across.
    zoom.set(1.);
    scroll(&mut library, &mut zoom, false, delta);
    let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3;
    assert!(near(zoom.pan, [0.6, 0.4]), "{:?}", zoom.pan);
    let shown = scroll(&mut library, &mut zoom, true, egui::Vec2::ZERO);
    let stepped = scroll(&mut library, &mut zoom, true, egui::vec2(0., 200.));
    assert_ne!(stepped, shown);
    assert!(near(zoom.pan, [0.6, 0.4]), "{:?}", zoom.pan);
    let after = scroll(&mut library, &mut zoom, true, egui::vec2(300., 0.));
    assert_eq!(after, stepped);
    assert!(near(zoom.pan, [0.5, 0.4]), "{:?}", zoom.pan);
    // The photo is edited, and the preview of that edit is still to come: the
    // lens waits for it, so the whole scroll pans.
    let edited = library.photo(ids[0]).unwrap().path.clone();
    library.set_loupe_stored(Some(crate::app::library::core::LoupeStored {
        photo: ids[0],
        path: edited,
        available: true,
        edit_stamp: 0,
        identity: "edited".into(),
        has_standard: true,
        one_to_one_size: Some([3000, 2000]),
        hdr_enabled: false,
        requires_live: false,
        standard_failed: false,
        one_to_one_failed: false,
        use_stored: true,
        next_checked: None,
        next_hdr_display: false,
        next: None,
    }));
    library.reads_suspended = true;
    let waiting = scroll(&mut library, &mut zoom, true, delta);
    assert_eq!(waiting, after);
    assert!(near(zoom.pan, [0.6, 0.3]), "{:?}", zoom.pan);
    Ok(())
}

/// Zoomed in, Compare and the Loupe say "Loading…" until a photo's first
/// pixels are in, and not again while a pan waits for the next ones, with the
/// last still drawn.
#[test]
fn a_pan_zoomed_in_does_not_say_loading_again() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::from_pixel(3000, 2000, image::Rgb([90, 120, 90]))
            .save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    for compare in [true, false] {
        let ctx = egui::Context::default();
        let mut library = Library::load(&path, ctx.clone())?;
        library.wait_for_availability();
        let ids = ids_of(&library);
        library.select(Some(ids[0]));
        let mut zoom = crate::app::view::navigator::Zoom::default();
        if compare {
            library.open_compare();
            library.toggle_compare_zoom();
        } else {
            library.open_loupe();
            zoom.set(1.);
        }
        // Whether a frame says so, and whether the view then waits for pixels.
        let mut frame = |library: &mut Library, events: Vec<egui::Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200., 800.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    library.grid(
                        ui,
                        &mut zoom,
                        true,
                        None,
                        Default::default(),
                        Default::default(),
                    );
                },
            );
            output.textures_delta.clear();
            let says = output
                .shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Loading…"));
            let waits = if compare {
                library.ui.compare.panes.iter().any(|p| p.regions.pending())
            } else {
                library.ui.loupe.regions.pending()
            };
            (says, waits)
        };
        let over = egui::Event::PointerMoved(egui::pos2(900., 300.));
        assert_eq!(frame(&mut library, vec![over]), (true, true));
        // The pixels are in before the previews under them, which are not
        // waited for.
        for pane in &mut library.ui.compare.panes {
            pane.regions.wait();
        }
        library.ui.loupe.regions.wait();
        assert!(!frame(&mut library, vec![]).0, "{compare}");
        let started = std::time::Instant::now();
        while frame(&mut library, vec![]) != (false, false) {
            assert!(started.elapsed() < std::time::Duration::from_secs(20));
            library.poll_previews();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        // The other photo of Compare follows a frame later.
        for events in [vec![swipe(egui::vec2(-300., -200.))], vec![]] {
            assert_eq!(frame(&mut library, events), (false, true), "{compare}");
        }
    }
    Ok(())
}

/// Two photos of rings, one sharp and one blurred, in a catalog for Compare
/// shots.
fn compare_shot_catalog() -> Result<(tempfile::TempDir, PathBuf)> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    let rings = image::RgbImage::from_fn(3000, 2000, |x, y| {
        let (dx, dy) = (x as f32 - 1500., y as f32 - 1000.);
        let v = if (((dx * dx + dy * dy).sqrt() / 6.) as u32).is_multiple_of(2) {
            230
        } else {
            30
        };
        image::Rgb([v, v, v])
    });
    rings.save(folder.join("a.jpg"))?;
    image::imageops::blur(&rings, 2.).save(folder.join("b.jpg"))?;
    let catalog = directory.path().join("shots.rawmakase");
    Catalog::create(&catalog)?.add_folder(&folder)?;
    Ok((directory, catalog))
}

/// Draws Compare of [`compare_shot_catalog`]'s photos as a shot `name`, with
/// its toolbar, after `setup`, the pointer resting at `pointer`; frames are
/// drawn until both photos and any lens's pixels are in.
fn compare_shot(
    name: &str,
    pointer: Option<egui::Pos2>,
    setup: impl FnOnce(&mut crate::app::Editor) + 'static,
) -> Result<()> {
    let (_directory, catalog) = compare_shot_catalog()?;
    let size = egui::vec2(1200., 760.);
    crate::app::ui::shots::shot_after(
        name,
        size,
        move |e, ctx| {
            let mut library = Library::load(&catalog, ctx.clone()).unwrap();
            library.wait_for_availability();
            let ids = ids_of(&library);
            library.select(Some(ids[0]));
            library.open_compare();
            e.set_library(library);
            e.core.module = crate::app::Module::Library;
            setup(e);
        },
        move |e, ctx| {
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            egui::Area::new(egui::Id::new("shot-compare"))
                .fixed_pos(egui::Pos2::ZERO)
                .show(ctx, |ui| {
                    ui.scope_builder(egui::UiBuilder::new().max_rect(window), |ui| {
                        e.library_view(ui, true);
                        let mut host = e.library_host().unwrap();
                        host.poll_previews();
                        for pane in &mut host.ui.compare.panes {
                            pane.regions.wait();
                        }
                    });
                });
        },
        |harness| {
            if let Some(at) = pointer {
                harness.hover_at(at);
            }
            // The previews, and then the lens's pixels, come from workers.
            for _ in 0..40 {
                harness.run_steps(1);
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        },
    );
    Ok(())
}

/// Compare zoomed in with focus linked: a sharp photo and a blurred one at
/// 100%, the padlock closed on the toolbar, the magnifier's controls beside it.
#[test]
fn shots_of_compare_zoomed_in() -> Result<()> {
    compare_shot("compare-zoomed", None, |e| {
        e.library_host().unwrap().toggle_compare_zoom();
    })
}

/// Compare at Fit with the magnifier following the pointer over the select:
/// with focus linked, a second lens over the same point of the candidate.
#[test]
fn shots_of_the_compare_magnifier() -> Result<()> {
    compare_shot(
        "compare-magnifier-linked",
        Some(egui::pos2(380., 300.)),
        |e| e.toggle_magnifier(),
    )?;
    compare_shot(
        "compare-magnifier-unlinked",
        Some(egui::pos2(380., 300.)),
        |e| {
            e.toggle_magnifier();
            e.library_host().unwrap().ui.compare.unlinked = true;
        },
    )?;
    compare_shot("compare-magnifier-parked", None, |e| {
        e.toggle_magnifier();
        e.view
            .magnifier
            .set_mode(crate::app::view::magnifier::Mode::Parked);
    })
}

/// Compare's one parked loupe, moved over the candidate, and across the gap
/// between the photos, where it shows the one its glass is over; and
/// tracking the pointer over the select while parked over the candidate.
#[test]
fn shots_of_compare_s_parked_loupe() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    for (name, at, mode, pointer) in [
        ("compare-parked-candidate", [0.75, 0.5], Mode::Parked, None),
        ("compare-parked-across", [0.47, 0.45], Mode::Parked, None),
        (
            "compare-parked-tracking",
            [0.75, 0.5],
            Mode::Track,
            Some(egui::pos2(300., 330.)),
        ),
    ] {
        compare_shot(name, pointer, move |e| {
            e.toggle_magnifier();
            e.view.magnifier.set_mode(mode);
            e.view.magnifier.park_at(at);
        })?;
    }
    Ok(())
}

/// A region read at 1:1 shows on the frame its worker wakes, with no input
/// to draw another; reopened later, Compare starts at Fit.
#[test]
fn compare_shows_a_zoomed_region_on_the_frame_it_comes_in() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::from_pixel(1500, 1000, image::Rgb([120, 90, 60]))
            .save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut frame = |library: &mut Library| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    None,
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
    };
    let region_drawn = || {
        ctx.tex_manager()
            .read()
            .allocated()
            .any(|(_, meta)| meta.name == "library-compare-region")
    };
    frame(&mut library);
    library.toggle_compare_zoom();
    frame(&mut library);
    assert!(!region_drawn());
    // The worker reads both regions and wakes the app: one frame, no input.
    std::thread::sleep(std::time::Duration::from_secs(1));
    frame(&mut library);
    assert!(region_drawn());
    library.close_compare();
    library.open_compare();
    assert!(library.ui.compare.panes.iter().all(|p| !p.zoom.on));
    Ok(())
}

/// With the magnifier on, Compare at Fit reads the 1:1 pixels under the lens
/// over the photo hovered, from its file, and zooms neither photo; with focus
/// linked the other photo's lens reads the same point of it, whatever its
/// size; unlinked, only the photo hovered follows the pointer. Off, neither
/// photo's pixels are held.
#[test]
fn compare_magnifies_the_photo_hovered_and_the_same_point_of_the_other() -> Result<()> {
    use compare::Side;
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for (name, width, height) in [("a.jpg", 3000, 2000), ("b.jpg", 1500, 1000)] {
        image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        })
        .save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    magnifier.on = true;
    let mut frame = |library: &mut Library, at: egui::Pos2, on: bool| {
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events: vec![egui::Event::PointerMoved(at)],
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    on.then_some(&mut magnifier),
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
    };
    let mut settled = |library: &mut Library, at: egui::Pos2| {
        // A pixel of each is read first, for its size; then the region under
        // the lens.
        for _ in 0..3 {
            frame(library, at, true);
            for pane in &mut library.ui.compare.panes {
                pane.regions.wait();
            }
        }
        frame(library, at, true);
    };
    let centre = |library: &Library, side: Side| {
        let (_, [x, y, w, h]) = library.ui.compare.panes[side as usize]
            .regions
            .lens
            .as_ref()
            .expect("a lens region");
        [x + w / 2., y + h / 2.]
    };
    let photo = |library: &Library, side: Side| {
        library.ui.compare.panes[side as usize]
            .lens
            .as_ref()
            .expect("drawn")
            .at
    };
    // Until both previews are drawn, there is nothing to magnify.
    let started = std::time::Instant::now();
    while library.ui.compare.panes.iter().any(|p| p.lens.is_none()) {
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        library.poll_previews();
        settled(&mut library, egui::pos2(0., 0.));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // A third of the way into the select, from its top left.
    let select = photo(&library, Side::Select);
    let over = select.min + select.size() / 3.;
    settled(&mut library, over);
    for (pane, (id, full)) in library
        .ui
        .compare
        .panes
        .iter()
        .zip(ids.iter().zip([[3000, 2000], [1500, 1000]]))
    {
        assert!(!pane.zoom.on);
        assert_eq!(pane.regions.photo, Some(*id));
        assert_eq!(pane.regions.full, Some(full));
        assert!(pane.regions.region.is_none());
    }
    // Regions are placed in steps of a quarter of what the lens shows, 50
    // pixels at 1×: a twentieth of the smaller photo's height.
    let (a, b) = (
        centre(&library, Side::Select),
        centre(&library, Side::Candidate),
    );
    for i in 0..2 {
        assert!((a[i] - 1. / 3.).abs() < 0.03, "{a:?}");
        assert!((b[i] - 1. / 3.).abs() < 0.03, "{b:?}");
    }
    // Unlinked, the candidate's lens stays where it was as the select's
    // follows the pointer.
    library.ui.compare.unlinked = true;
    let over = select.min + select.size() * 0.6;
    settled(&mut library, over);
    let (a, b2) = (
        centre(&library, Side::Select),
        centre(&library, Side::Candidate),
    );
    assert!((a[0] - 0.6).abs() < 0.03, "{a:?}");
    assert_eq!(b, b2);
    // Off, neither photo's pixels are held.
    frame(&mut library, over, false);
    for pane in &library.ui.compare.panes {
        assert!(!pane.regions.holds());
    }
    Ok(())
}

/// Parked, Compare's loupe stays where it is while the photo under it is
/// still having its size read, as the app's controls do: only its glass
/// waits.
#[test]
fn compare_s_parked_loupe_stays_while_the_photos_load() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::from_fn(1500, 1000, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        })
        .save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    magnifier.set_mode(crate::app::view::magnifier::Mode::Parked);
    magnifier.on = true;
    let level = egui::Id::new("magnifier-parked").with("level");
    // Whether the select, which the loupe starts over, was drawn before its
    // size was read: the loupe is drawn over it then, as a response of that
    // frame's.
    let mut waited = false;
    let started = std::time::Instant::now();
    while library
        .ui
        .compare
        .panes
        .iter()
        .any(|p| p.regions.full.is_none())
    {
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        library.poll_previews();
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    Some(&mut magnifier),
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
        let select = &library.ui.compare.panes[0];
        if select.lens.is_some() {
            assert!(ctx.read_response(level).is_some());
            waited |= select.regions.full.is_none();
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(waited);
    Ok(())
}

/// Parked over a photo whose size can't be read, as a damaged file's,
/// Compare's loupe is left empty rather than waiting for ever.
#[test]
fn compare_s_parked_loupe_does_not_wait_on_a_damaged_photo() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::new(1500, 1000).save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    // Its thumbnail was made before it was damaged.
    for photo in library.session.photos().to_vec() {
        library
            .cache
            .insert_thumb(photo.path, &image::RgbImage::new(300, 200));
    }
    library.sync_textures(&ctx);
    std::fs::write(&library.photo(ids[0]).unwrap().path, b"not a jpeg")?;
    library.select(Some(ids[0]));
    library.open_compare();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    magnifier.set_mode(crate::app::view::magnifier::Mode::Parked);
    magnifier.on = true;
    // The loupe starts over the select, the damaged one.
    let started = std::time::Instant::now();
    loop {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "still waiting"
        );
        library.poll_previews();
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    Some(&mut magnifier),
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
        let compare = &library.ui.compare;
        let select = &compare.panes[0];
        if select.lens.is_some()
            && select.regions.lens_unreadable(
                ids[0],
                &library.photo(ids[0]).unwrap().path,
                &super::zoom::Source::File,
            )
        {
            assert!(!compare.parked_waits());
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok(())
}

/// Parked, Compare has one loupe, which moves anywhere over the two photos
/// as in a view of one: with Stay in Place alone it magnifies the photo
/// under its own glass, and dragged over the candidate, shows that one.
/// With Track Pointer, it shows the photo the pointer is on.
#[test]
fn compare_parks_one_loupe_over_both_photos() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.jpg", "b.jpg"] {
        image::RgbImage::from_fn(1500, 1000, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        })
        .save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    magnifier.set_mode(Mode::Parked);
    magnifier.on = true;
    /// A frame of Compare with the pointer `at`, and its button `pressed`
    /// or let go there.
    fn draw(
        ctx: &egui::Context,
        library: &mut Library,
        magnifier: &mut crate::app::view::magnifier::Magnifier,
        at: egui::Pos2,
        pressed: Option<bool>,
    ) {
        let mut events = vec![egui::Event::PointerMoved(at)];
        events.extend(pressed.map(|pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }));
        let mut zoom = crate::app::view::navigator::Zoom::default();
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    Some(magnifier),
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
    }
    /// Frames with the pointer `at` as the photos' pixels come in.
    fn settle(
        ctx: &egui::Context,
        library: &mut Library,
        magnifier: &mut crate::app::view::magnifier::Magnifier,
        at: egui::Pos2,
    ) {
        for _ in 0..4 {
            draw(ctx, library, magnifier, at, None);
            for pane in &mut library.ui.compare.panes {
                pane.regions.wait();
            }
        }
        draw(ctx, library, magnifier, at, None);
    }
    let level = egui::Id::new("magnifier-parked").with("level");
    let loupe = |ctx: &egui::Context| ctx.read_response(level).expect("one loupe").rect;
    let started = std::time::Instant::now();
    while library
        .ui
        .compare
        .panes
        .iter()
        .any(|p| p.lens.is_none() || p.regions.full.is_none())
    {
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        library.poll_previews();
        settle(&ctx, &mut library, &mut magnifier, egui::Pos2::ZERO);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // One loupe, not one in each photo.
    for side in ["Select", "Candidate"] {
        let each = egui::Id::new(("magnifier-parked", side)).with("level");
        assert!(ctx.read_response(each).is_none(), "{side}");
    }
    // It starts in the bottom left, over the select, and magnifies it alone:
    // the candidate's lens lane holds no more than the pixel read for its
    // size.
    let photos = library
        .ui
        .compare
        .panes
        .each_ref()
        .map(|p| p.lens.as_ref().unwrap().at);
    let shown = |library: &Library| {
        library
            .ui
            .compare
            .panes
            .each_ref()
            .map(|p| p.regions.lens.as_ref().is_some_and(|(_, r)| r[2] > 0.01))
    };
    assert!(photos[0].contains(loupe(&ctx).center()) || loupe(&ctx).center().x < photos[1].left());
    assert_eq!(shown(&library), [true, false]);

    // Dragged by its body into the middle of the candidate, it shows the
    // candidate there.
    let from = loupe(&ctx).center() + egui::vec2(0., -40.);
    let to = photos[1].center();
    draw(&ctx, &mut library, &mut magnifier, from, Some(true));
    for k in 1..=10 {
        draw(
            &ctx,
            &mut library,
            &mut magnifier,
            from.lerp(to, k as f32 / 10.),
            None,
        );
    }
    draw(&ctx, &mut library, &mut magnifier, to, Some(false));
    let away = egui::pos2(5., 5.);
    settle(&ctx, &mut library, &mut magnifier, away);
    assert!(
        photos[1].contains(loupe(&ctx).center()),
        "{:?}",
        loupe(&ctx)
    );
    assert!(shown(&library)[1]);

    // Tracking the pointer, it shows the photo the pointer is on, wherever
    // it is parked.
    magnifier.set_mode(Mode::Track);
    library.ui.compare.panes[1].regions.release_lens();
    let over = photos[0].left_top() + photos[0].size() / 3.;
    settle(&ctx, &mut library, &mut magnifier, over);
    assert!(photos[1].contains(loupe(&ctx).center()));
    let (_, [x, y, w, h]) = library.ui.compare.panes[0]
        .regions
        .lens
        .as_ref()
        .expect("the select magnified");
    assert!(((x + w / 2.) - 1. / 3.).abs() < 0.05, "{x} {w}");
    assert!(((y + h / 2.) - 1. / 3.).abs() < 0.05, "{y} {h}");
    Ok(())
}

/// Parked over the candidate, Compare's loupe stays where it is while the
/// next candidate loads, rather than moving with the photos it can see.
#[test]
fn compare_s_parked_loupe_stays_over_a_candidate_that_loads() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.jpg", "b.jpg", "c.jpg"] {
        image::RgbImage::new(1500, 1000).save(folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    magnifier.set_mode(Mode::Parked);
    magnifier.on = true;
    let mut draw = |library: &mut Library, at: egui::Pos2, pressed: Option<bool>| {
        let mut events = vec![egui::Event::PointerMoved(at)];
        events.extend(pressed.map(|pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }));
        let mut zoom = crate::app::view::navigator::Zoom::default();
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    Some(&mut magnifier),
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
    };
    let level = egui::Id::new("magnifier-parked").with("level");
    let loupe = |ctx: &egui::Context| ctx.read_response(level).expect("one loupe").rect;
    let away = egui::pos2(5., 5.);
    let started = std::time::Instant::now();
    while library
        .ui
        .compare
        .panes
        .iter()
        .any(|p| p.lens.is_none() || p.regions.full.is_none())
    {
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        library.poll_previews();
        draw(&mut library, away, None);
        for pane in &mut library.ui.compare.panes {
            pane.regions.wait();
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    for _ in 0..4 {
        draw(&mut library, away, None);
        for pane in &mut library.ui.compare.panes {
            pane.regions.wait();
        }
    }
    draw(&mut library, away, None);
    let candidate = library.ui.compare.panes[1].lens.as_ref().unwrap().at;
    // Dragged by its body into the middle of the candidate.
    let from = loupe(&ctx).center() + egui::vec2(0., -40.);
    draw(&mut library, from, Some(true));
    for k in 1..=10 {
        draw(
            &mut library,
            from.lerp(candidate.center(), k as f32 / 10.),
            None,
        );
    }
    draw(&mut library, candidate.center(), Some(false));
    draw(&mut library, away, None);
    let parked = loupe(&ctx).center();
    assert!(candidate.contains(parked), "{parked:?}");

    library.step_candidate(1);
    for _ in 0..3 {
        draw(&mut library, away, None);
    }
    assert!(
        library.ui.compare.panes[1].lens.is_none(),
        "the next candidate is still loading"
    );
    assert!(
        loupe(&ctx).center().distance(parked) < 1.,
        "{:?} from {parked:?}",
        loupe(&ctx).center()
    );
    Ok(())
}

/// In Compare's Stay in Place mode, `compare_magnifier_view` reports the scale
/// of the photo under the parked loupe rather than a stale side from earlier.
#[test]
fn compare_magnifier_view_tracks_the_side_under_a_parked_loupe() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::new(1500, 1000).save(folder.join("a.jpg"))?;
    image::RgbImage::new(3000, 2000).save(folder.join("b.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    magnifier.set_mode(Mode::Parked);
    magnifier.on = true;
    let mut draw = |library: &mut Library, at: egui::Pos2, pressed: Option<bool>| {
        let mut events = vec![egui::Event::PointerMoved(at)];
        events.extend(pressed.map(|pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }));
        let mut zoom = crate::app::view::navigator::Zoom::default();
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    Some(&mut magnifier),
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
    };
    let level = egui::Id::new("magnifier-parked").with("level");
    let loupe = |ctx: &egui::Context| ctx.read_response(level).expect("one loupe").rect;
    let away = egui::pos2(5., 5.);
    let started = std::time::Instant::now();
    while library
        .ui
        .compare
        .panes
        .iter()
        .any(|p| p.lens.is_none() || p.regions.full.is_none())
    {
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        library.poll_previews();
        draw(&mut library, away, None);
        for pane in &mut library.ui.compare.panes {
            pane.regions.wait();
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    for _ in 0..4 {
        draw(&mut library, away, None);
        for pane in &mut library.ui.compare.panes {
            pane.regions.wait();
        }
    }
    draw(&mut library, away, None);
    let select_scale = library
        .compare_magnifier_view()
        .expect("select scale while parked over select");
    let candidate = library.ui.compare.panes[1].lens.as_ref().unwrap().at;
    let from = loupe(&ctx).center() + egui::vec2(0., -40.);
    draw(&mut library, from, Some(true));
    for k in 1..=10 {
        draw(
            &mut library,
            from.lerp(candidate.center(), k as f32 / 10.),
            None,
        );
    }
    draw(&mut library, candidate.center(), Some(false));
    draw(&mut library, away, None);
    assert!(candidate.contains(loupe(&ctx).center()));
    let candidate_scale = library
        .compare_magnifier_view()
        .expect("candidate scale while parked over candidate");
    // Candidate is twice the resolution of Select in an equal-sized pane,
    // so its screen-px-per-image-px scale is roughly half Select's.
    assert!(
        candidate_scale < select_scale * 0.75,
        "expected candidate scale (~half of {select_scale}), got {candidate_scale}"
    );
    Ok(())
}

/// In Compare's Track Pointer mode, if the hovered Candidate disappears while
/// Select remains active, the parked loupe falls back to Select rather than
/// staying empty on the missing side.
#[test]
fn compare_track_pointer_falls_back_when_candidate_disappears() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::new(1500, 1000).save(folder.join("a.jpg"))?;
    image::RgbImage::new(3000, 2000).save(folder.join("b.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    magnifier.set_mode(Mode::Track);
    magnifier.on = true;
    let mut draw = |library: &mut Library, at: egui::Pos2| {
        let mut zoom = crate::app::view::navigator::Zoom::default();
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events: vec![egui::Event::PointerMoved(at)],
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    Some(&mut magnifier),
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
    };
    let away = egui::pos2(5., 5.);
    let started = std::time::Instant::now();
    while library
        .ui
        .compare
        .panes
        .iter()
        .any(|p| p.lens.is_none() || p.regions.full.is_none())
    {
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        library.poll_previews();
        draw(&mut library, away);
        for pane in &mut library.ui.compare.panes {
            pane.regions.wait();
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    draw(&mut library, away);
    let select_scale = library
        .compare_magnifier_view()
        .expect("select scale before hovering candidate");
    let candidate = library.ui.compare.panes[1].lens.as_ref().unwrap().at;
    // Hover Candidate so the parked loupe tracks it while Select stays active.
    draw(&mut library, candidate.center());
    draw(&mut library, away);
    let candidate_scale = library
        .compare_magnifier_view()
        .expect("candidate scale after hovering candidate");
    assert!(
        candidate_scale < select_scale * 0.75,
        "hovering candidate should switch parked view: {candidate_scale} vs {select_scale}"
    );

    // Candidate is filtered out while Select remains shown and active.
    library.filters.query = "a.jpg".into();
    library.filter();
    draw(&mut library, away);
    assert_eq!(library.ui.compare.candidate, None);
    assert_eq!(library.compare_magnifier_view(), Some(select_scale));
    assert_eq!(library.ui.compare.parked_side_for_test(), "Select");
    Ok(())
}

/// Track Pointer in Compare follows the pointer onto a photo, not onto the
/// margin of its pane around it, as in Develop.
#[test]
fn compare_track_pointer_ignores_a_pane_margin() -> Result<()> {
    use crate::app::view::magnifier::Mode;
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    image::RgbImage::new(1500, 1000).save(folder.join("a.jpg"))?;
    image::RgbImage::new(3000, 2000).save(folder.join("b.jpg"))?;
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    magnifier.set_mode(Mode::Track);
    magnifier.on = true;
    let mut draw = |library: &mut Library, at: egui::Pos2| {
        let mut zoom = crate::app::view::navigator::Zoom::default();
        ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events: vec![egui::Event::PointerMoved(at)],
                ..Default::default()
            },
            |ui| {
                library.grid(
                    ui,
                    &mut zoom,
                    true,
                    Some(&mut magnifier),
                    Default::default(),
                    Default::default(),
                );
            },
        )
        .textures_delta
        .clear();
    };
    let away = egui::pos2(5., 5.);
    let started = std::time::Instant::now();
    while library
        .ui
        .compare
        .panes
        .iter()
        .any(|p| p.lens.is_none() || p.regions.full.is_none())
    {
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        library.poll_previews();
        draw(&mut library, away);
        for pane in &mut library.ui.compare.panes {
            pane.regions.wait();
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let select = library.ui.compare.panes[0].lens.as_ref().unwrap().at;
    draw(&mut library, select.center());
    draw(&mut library, away);
    assert_eq!(library.ui.compare.parked_side_for_test(), "Select");
    // Both photos are landscape, side by side in a window taller than
    // they are at Fit: their panes reach well below them.
    let photo = library.ui.compare.panes[1].lens.as_ref().unwrap().at;
    let margin = egui::pos2(photo.center().x, photo.bottom() + 12.);
    assert!(
        photo.height() < 500. && margin.y < 700.,
        "test setup: {margin:?} must be in the candidate pane, off its photo {photo:?}"
    );
    draw(&mut library, margin);
    draw(&mut library, margin);
    assert_eq!(
        library.ui.compare.parked_side_for_test(),
        "Select",
        "the candidate pane's margin must not switch the tracked photo"
    );
    draw(&mut library, photo.center());
    draw(&mut library, photo.center());
    assert_eq!(library.ui.compare.parked_side_for_test(), "Candidate");
    Ok(())
}

/// With the magnifier on, Compare asks for both RAWs' 1:1 previews of their
/// edits at Fit, as zooming in does; off, for neither.
#[test]
fn compare_asks_for_one_to_one_previews_while_magnifying() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF"])?;
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let ctx = egui::Context::default();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    magnifier.on = true;
    let mut frame = |library: &mut Library, on: bool| {
        ctx.run_ui(Default::default(), |ui| {
            library.grid(
                ui,
                &mut zoom,
                true,
                on.then_some(&mut magnifier),
                Default::default(),
                Default::default(),
            );
        })
        .textures_delta
        .clear();
    };
    frame(&mut library, false);
    assert!(library.ui.compare.wants.is_empty());
    frame(&mut library, true);
    let wanted: Vec<_> = library.ui.compare.wants.iter().map(|(id, _)| *id).collect();
    assert_eq!(wanted, ids);
    frame(&mut library, false);
    assert!(library.ui.compare.wants.is_empty());
    Ok(())
}

/// A 1:1 preview whose build was stopped is asked for again when Compare
/// opens with the magnifier on, as turning the magnifier on in Compare
/// does, though it was on as Compare was left.
#[test]
fn compare_asks_again_for_one_to_one_previews_when_reopened_magnifying() -> Result<()> {
    let (_directory, mut library) = library_of(&["a.RAF", "b.RAF"])?;
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let ctx = egui::Context::default();
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    magnifier.on = true;
    let mut frame = |library: &mut Library| {
        ctx.run_ui(Default::default(), |ui| {
            library.grid(
                ui,
                &mut zoom,
                true,
                Some(&mut magnifier),
                Default::default(),
                Default::default(),
            );
        })
        .textures_delta
        .clear();
    };
    frame(&mut library);
    let path = library.photo(ids[0]).expect("the photo").path.clone();
    let stopped = (ids[0], path, "identity".to_owned());
    library.ui.compare.asked.insert(stopped.clone());
    library.close_compare();
    frame(&mut library);
    library.open_compare();
    frame(&mut library);
    assert!(!library.ui.compare.asked.contains(&stopped));
    Ok(())
}

/// While a RAW's 1:1 preview is being built, Compare's magnifier reads the
/// camera's embedded preview instead, at its own size and through the
/// edit's crop, so the lens shows at once; once the 1:1 preview is stored,
/// it reads that. A camera preview read for an edit that has since turned
/// the photo, or for a photo no longer compared, is dropped.
#[test]
fn compare_magnifies_a_raw_s_camera_preview_while_its_one_to_one_preview_builds() -> Result<()> {
    use super::zoom::{Regions, Source, Turn};
    use crate::catalog::preview_cache::{PreviewCache, PreviewKind, Previews, Stamp};
    use compare::{Framing, OneToOne, Side};
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.dng", "b.dng", "c.dng"] {
        let made = tempfile::tempdir()?;
        let preview = image::RgbImage::from_fn(720, 480, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        });
        let raw = crate::environment::preview_reads::fixture::with_previews(
            made.path(),
            &[preview],
            None,
        );
        std::fs::copy(raw, folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    // The 1:1 previews are read from a cache of the test's own.
    let cache = directory.path().join("previews.sqlite3");
    for pane in &mut library.ui.compare.panes {
        pane.regions =
            Regions::with_previews(crate::app::shell::host::noop_wake(), Previews::new(&cache));
    }
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    magnifier.on = true;
    // A frame drawn with the pointer `at`; settled, drawn again as the
    // workers bring a pixel of each photo, for its size, and then the
    // region under the lens.
    let mut frame = |library: &mut Library, at: egui::Pos2, settle: bool| {
        for k in 0..if settle { 4 } else { 1 } {
            if k > 0 {
                for pane in &mut library.ui.compare.panes {
                    pane.regions.wait();
                }
            }
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200., 800.),
                    )),
                    events: vec![egui::Event::PointerMoved(at)],
                    ..Default::default()
                },
                |ui| {
                    library.grid(
                        ui,
                        &mut zoom,
                        true,
                        Some(&mut magnifier),
                        Default::default(),
                        Default::default(),
                    );
                },
            )
            .textures_delta
            .clear();
        }
    };
    // What the editor finds of the photos' 1:1 previews: being built, or
    // stored, for an edit framed as `framing` says.
    let found = |library: &mut Library, framing: &dyn Fn(PhotoId) -> Framing, stored: bool| {
        for (id, stamp) in library.compare_wants_one_to_one(!stored) {
            let path = library.photo(id).unwrap().path.clone();
            let found = OneToOne {
                stamp,
                path,
                identity: "edit".into(),
                stored,
                standard: false,
                framing: Some(framing(id)),
                dimensions: None,
            };
            library.set_compare_one_to_one(id, found, true);
        }
    };
    // The select's edit keeps the right half of the photo.
    let cropped = |id: PhotoId| Framing {
        crop: if id == ids[0] {
            [0.5, 0., 1., 1.]
        } else {
            [0., 0., 1., 1.]
        },
        ..Framing::default()
    };
    let upright = Source::Embedded(Turn::default());
    let started = std::time::Instant::now();
    while library.ui.compare.panes.iter().any(|p| p.lens.is_none()) {
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        library.poll_previews();
        frame(&mut library, egui::pos2(0., 0.), true);
        found(&mut library, &cropped, false);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // The screen previews of the edits, which the lens maps the crop onto,
    // are drawn.
    library.screen.wait();
    library.poll_previews();
    frame(&mut library, egui::pos2(0., 0.), true);
    let select = library.ui.compare.panes[0].lens.as_ref().unwrap().at;
    let over = select.min + select.size() / 3.;
    frame(&mut library, over, true);
    for (pane, id) in library.ui.compare.panes.iter().zip(&ids) {
        assert!(
            pane.regions
                .reads(*id, &library.photo(*id).unwrap().path, &upright),
            "{:?}",
            pane.regions.source()
        );
        // The camera's preview, at its own size: not the photo's.
        assert_eq!(pane.regions.full, Some([720, 480]));
    }
    let centre = |library: &Library, side: Side| {
        let (_, [x, y, w, h]) = library.ui.compare.panes[side as usize]
            .regions
            .lens
            .as_ref()
            .expect("a lens region");
        [x + w / 2., y + h / 2.]
    };
    // A third of the way into the select's crop is two thirds of the way
    // across its camera preview; the candidate's is not cropped.
    let (a, b) = (
        centre(&library, Side::Select),
        centre(&library, Side::Candidate),
    );
    assert!(
        (a[0] - 2. / 3.).abs() < 0.05 && (a[1] - 1. / 3.).abs() < 0.05,
        "{a:?}"
    );
    assert!(
        (b[0] - 1. / 3.).abs() < 0.05 && (b[1] - 1. / 3.).abs() < 0.05,
        "{b:?}"
    );

    // The select's edit turns the photo a quarter: the camera preview read
    // upright goes at once, and is read again turned.
    let turned = Source::Embedded(Turn {
        quarters: 1,
        ..Turn::default()
    });
    let turning = |id: PhotoId| Framing {
        turn: Turn {
            quarters: u8::from(id == ids[0]),
            ..Turn::default()
        },
        ..Framing::default()
    };
    // As the editor finds it after the edit: at the same stamp here, so
    // nothing in between lets the old preview go.
    let mut again = library.ui.compare.one_to_one[&ids[0]].clone();
    again.framing = Some(turning(ids[0]));
    library.set_compare_one_to_one(ids[0], again, true);
    frame(&mut library, over, false);
    let pane = &library.ui.compare.panes[Side::Select as usize];
    assert_eq!(pane.regions.source(), &turned);
    assert_eq!(
        (pane.regions.full, pane.regions.lens.is_some()),
        (None, false)
    );
    frame(&mut library, over, true);
    let pane = &library.ui.compare.panes[Side::Select as usize];
    assert_eq!(pane.regions.full, Some([480, 720]));

    // Its 1:1 preview is stored: the lens reads it instead.
    PreviewCache::open(&cache)?.store_sized(
        &library.photo(ids[0]).unwrap().path.clone(),
        "edit",
        PreviewKind::OneToOne,
        &Stamp::read(&library.photo(ids[0]).unwrap().path)?,
        0,
        &image::RgbImage::new(1440, 960),
    )?;
    let mut stored = library.ui.compare.one_to_one[&ids[0]].clone();
    stored.stored = true;
    library.set_compare_one_to_one(ids[0], stored, true);
    frame(&mut library, over, true);
    let pane = &library.ui.compare.panes[Side::Select as usize];
    let stored = Source::Stored("edit".into());
    assert!(
        pane.regions
            .reads(ids[0], &library.photo(ids[0]).unwrap().path, &stored),
        "{:?}",
        pane.regions.source()
    );
    assert_eq!(pane.regions.full, Some([1440, 960]));
    assert!(pane.regions.lens.is_some());

    // Another candidate: the last one's camera preview goes with it, and
    // the new one's stands in once its 1:1 preview is being built.
    library.step_candidate(1);
    assert_eq!(library.ui.compare.candidate, Some(ids[2]));
    frame(&mut library, over, false);
    let pane = &library.ui.compare.panes[Side::Candidate as usize];
    assert_eq!(
        (pane.regions.full, pane.regions.lens.is_some()),
        (None, false)
    );
    assert!(!pane.regions.holds());
    let started = std::time::Instant::now();
    while !library.ui.compare.panes[Side::Candidate as usize]
        .regions
        .reads(ids[2], &library.photo(ids[2]).unwrap().path, &upright)
    {
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
        library.poll_previews();
        found(&mut library, &cropped, false);
        frame(&mut library, over, true);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let pane = &library.ui.compare.panes[Side::Candidate as usize];
    assert_eq!(pane.regions.full, Some([720, 480]));
    Ok(())
}

/// Until a RAW's screen preview of its edit comes in, Compare draws the
/// camera's own thumbnail, which the edit hasn't cropped or turned: while
/// its 1:1 preview builds, the lens reads the camera's preview upright and
/// aims where the pointer is on that thumbnail. Once the edit is drawn, it
/// reads the preview turned and aims through the crop, and what was read
/// upright is never shown over it.
#[test]
fn compare_s_lens_follows_the_camera_s_thumbnail_until_the_edit_is_drawn() -> Result<()> {
    use super::zoom::{Regions, Source, Turn};
    use crate::catalog::preview_cache::Previews;
    use compare::{Framing, OneToOne, Side};
    let directory = tempfile::tempdir()?;
    let folder = directory.path().join("photos");
    std::fs::create_dir(&folder)?;
    for name in ["a.dng", "b.dng"] {
        let made = tempfile::tempdir()?;
        let preview = image::RgbImage::from_fn(720, 480, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])
        });
        let raw = crate::environment::preview_reads::fixture::with_previews(
            made.path(),
            &[preview],
            None,
        );
        std::fs::copy(raw, folder.join(name))?;
    }
    let path = directory.path().join("library.rawmakase");
    Catalog::create(&path)?.add_folder(&folder)?;
    let ctx = egui::Context::default();
    let mut library = Library::load(&path, ctx.clone())?;
    library.wait_for_availability();
    let ids = ids_of(&library);
    library.select(Some(ids[0]));
    library.open_compare();
    let cache = directory.path().join("previews.sqlite3");
    for pane in &mut library.ui.compare.panes {
        pane.regions =
            Regions::with_previews(crate::app::shell::host::noop_wake(), Previews::new(&cache));
    }
    // The camera's thumbnails, as the preview workers would bring them. The
    // screen previews of the edits are not taken in until the previews are
    // polled.
    for photo in library.session.photos().to_vec() {
        library
            .cache
            .insert_thumb(photo.path, &image::RgbImage::new(300, 200));
    }
    library.sync_textures(&ctx);
    let mut zoom = crate::app::view::navigator::Zoom::default();
    let mut magnifier = crate::app::view::magnifier::Magnifier::default();
    magnifier.on = true;
    let mut frame = |library: &mut Library, at: egui::Pos2, settle: bool| {
        for k in 0..if settle { 4 } else { 1 } {
            if k > 0 {
                for pane in &mut library.ui.compare.panes {
                    pane.regions.wait();
                }
            }
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1200., 800.),
                    )),
                    events: vec![egui::Event::PointerMoved(at)],
                    ..Default::default()
                },
                |ui| {
                    library.grid(
                        ui,
                        &mut zoom,
                        true,
                        Some(&mut magnifier),
                        Default::default(),
                        Default::default(),
                    );
                },
            )
            .textures_delta
            .clear();
        }
    };
    // The select's edit turns the photo a quarter and keeps its right half;
    // its 1:1 preview is being built.
    let turned = Turn {
        quarters: 1,
        ..Turn::default()
    };
    let framing = Framing {
        turn: turned,
        crop: [0.5, 0., 1., 1.],
    };
    frame(&mut library, egui::Pos2::ZERO, false);
    for (id, stamp) in library.compare_wants_one_to_one(true) {
        let path = library.photo(id).unwrap().path.clone();
        let found = OneToOne {
            stamp,
            path,
            identity: "edit".into(),
            standard: false,
            stored: false,
            framing: Some(if id == ids[0] {
                framing
            } else {
                Framing::default()
            }),
            dimensions: None,
        };
        library.set_compare_one_to_one(id, found, true);
    }
    frame(&mut library, egui::Pos2::ZERO, false);
    let select = |library: &Library| {
        library.ui.compare.panes[Side::Select as usize]
            .lens
            .as_ref()
            .expect("drawn")
            .at
    };
    let centre = |library: &Library| {
        let (_, [x, y, w, h]) = library.ui.compare.panes[Side::Select as usize]
            .regions
            .lens
            .as_ref()
            .expect("a lens region");
        [x + w / 2., y + h / 2.]
    };
    let at = select(&library);
    let over = at.min + at.size() / 3.;
    frame(&mut library, over, true);
    let pane = &library.ui.compare.panes[Side::Select as usize];
    let upright = Source::Embedded(Turn::default());
    assert!(
        pane.regions
            .reads(ids[0], &library.photo(ids[0]).unwrap().path, &upright),
        "{:?}",
        pane.regions.source()
    );
    assert_eq!(pane.regions.full, Some([720, 480]));
    let c = centre(&library);
    assert!(
        (c[0] - 1. / 3.).abs() < 0.05 && (c[1] - 1. / 3.).abs() < 0.05,
        "{c:?}"
    );

    // The screen previews of the edits come in.
    library.screen.wait();
    library.poll_previews();
    frame(&mut library, over, false);
    let pane = &library.ui.compare.panes[Side::Select as usize];
    assert_eq!(pane.regions.source(), &Source::Embedded(turned));
    assert_eq!(
        (pane.regions.full, pane.regions.lens.is_some()),
        (None, false)
    );
    frame(&mut library, over, true);
    let at = select(&library);
    let over = at.min + at.size() / 3.;
    frame(&mut library, over, true);
    let pane = &library.ui.compare.panes[Side::Select as usize];
    assert!(
        pane.regions.reads(
            ids[0],
            &library.photo(ids[0]).unwrap().path,
            &Source::Embedded(turned)
        ),
        "{:?}",
        pane.regions.source()
    );
    assert_eq!(pane.regions.full, Some([480, 720]));
    // A third of the way into the crop is two thirds of the way across the
    // turned preview.
    let c = centre(&library);
    assert!(
        (c[0] - 2. / 3.).abs() < 0.05 && (c[1] - 1. / 3.).abs() < 0.05,
        "{c:?}"
    );
    Ok(())
}

/// Read Metadata from Files leaves a photo whose file's develop settings
/// can't be worked out as it was, lists it, and records no step for it.
#[test]
fn read_metadata_from_files_leaves_a_photo_it_cannot_convert() -> Result<()> {
    let (dir, mut library) = library_of(&["DSC_0001.NEF"])?;
    let xmp_path = dir.path().join("photos/DSC_0001.xmp");
    let id = library.session.photos()[0].id;
    // As the catalog keeps it: /private/var on macOS, \\?\ on Windows.
    let nef = library.photo(id).unwrap().path.clone();
    assert!(!library.photo(id).unwrap().has_lightroom_edits);

    std::fs::write(
        &xmp_path,
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
            <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                    crs:WhiteBalance="Custom" crs:Temperature="4034" crs:Tint="+20"
                    crs:Exposure2012="+0.75" crs:HasSettings="True"/>
            </rdf:RDF>
        </x:xmpmeta>"#,
    )?;
    library.read_metadata_from_files(&[id], Default::default(), Default::default())?;
    while library.reread.is_some() {
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_reread();
    }
    assert_eq!(library.take_reread_finished(), Some(Vec::new()));
    assert!(!library.photo(id).unwrap().has_lightroom_edits);
    assert!(!library.session.catalog().has_edit(id)?);
    assert!(library.take_descriptive_done().is_empty());
    let left_out = library.take_reread_left_out().0;
    assert_eq!(left_out.len(), 1, "{left_out:?}");
    assert!(
        left_out[0].starts_with(&format!(
            "{}: its develop settings can't be used",
            nef.display()
        )),
        "{left_out:?}"
    );

    // Cancelling an in-flight reread clears pending edit signals and leaves the catalog intact.
    library.read_metadata_from_files(&[id], Default::default(), Default::default())?;
    library.cancel_reread();
    assert_eq!(library.take_reread_finished(), Some(Vec::new()));

    // A generation mismatch while rereading never re-emits stale edited IDs.
    library.read_metadata_from_files(&[id], Default::default(), Default::default())?;
    library.refresh()?;
    while library.reread.is_some() {
        std::thread::sleep(std::time::Duration::from_millis(5));
        library.poll_reread();
    }
    assert_eq!(library.take_reread_finished(), Some(Vec::new()));
    Ok(())
}

/// Photos listed again by an import that ends keep what the online check found
/// of them: a drive gone meanwhile leaves them offline.
#[test]
fn photos_listed_again_keep_what_the_online_check_found() -> Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir_all(&photos)?;
    std::fs::write(photos.join("a.ARW"), b"raw")?;
    let path = d.path().join("catalog.rawmakase");
    Catalog::create(&path)?.add_folder(&photos)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    library.wait_for_availability();
    let photo = library.session.photos()[0].clone();
    library.availability.set_available(HashSet::new());
    library.photos_added(&[photo.id])?;
    assert!(!library.is_available(&photo.path));
    Ok(())
}

/// Photos the catalog gained, read again while Find Missing Photos runs, are
/// online meanwhile: they were just added.
#[test]
fn photos_read_again_during_find_missing_photos_are_online() -> Result<()> {
    let d = tempfile::tempdir()?;
    let (photos, more) = (d.path().join("photos"), d.path().join("more"));
    for (dir, name) in [(&photos, "a.ARW"), (&more, "b.ARW")] {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join(name), b"raw")?;
    }
    let path = d.path().join("catalog.rawmakase");
    Catalog::create(&path)?.add_folder(&photos)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    library.wait_for_availability();
    Catalog::open(&path)?.add_folder(&more)?;
    library.find_missing_photos();
    library.reread_after_added()?;
    let added = library
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "b.ARW");
    let added = added.expect("listed").path.clone();
    assert!(library.is_available(&added), "offline while the check runs");
    library.wait_for_availability();
    assert!(library.is_available(&added));
    Ok(())
}

/// Virtual-copy operations reload the catalog while a background import may
/// have committed new photos ahead of its UI notification. Any photo gained by
/// that reload must be marked online, while an already-offline photo keeps its
/// offline status even when a virtual copy is made of it.
#[test]
fn virtual_copy_reload_marks_concurrently_added_photos_online_and_keeps_offline_photos_offline()
-> Result<()> {
    let d = tempfile::tempdir()?;
    let (photos, more_b, more_c, more_d) = (
        d.path().join("photos"),
        d.path().join("more_b"),
        d.path().join("more_c"),
        d.path().join("more_d"),
    );
    std::fs::create_dir_all(&photos)?;
    std::fs::write(photos.join("a.ARW"), b"raw")?;
    std::fs::write(photos.join("offline.ARW"), b"raw")?;
    for (dir, name) in [(&more_b, "b.ARW"), (&more_c, "c.ARW"), (&more_d, "d.ARW")] {
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join(name), b"raw")?;
    }
    let path = d.path().join("catalog.rawmakase");
    Catalog::create(&path)?.add_folder(&photos)?;
    let mut library = Library::load(&path, egui::Context::default())?;
    library.wait_for_availability();

    let a = library
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "a.ARW")
        .expect("a")
        .clone();
    let offline = library
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "offline.ARW")
        .expect("offline")
        .clone();
    let copy = library.create_virtual_copy(a.id)?.value;
    // Mark only `a.ARW` online so `offline.ARW` is verified offline under `Checked::All`.
    library.availability.set_available(HashSet::from([a.path]));
    assert!(!library.is_available(&offline.path));

    // Removing a virtual copy picks up concurrently committed `b.ARW`; it must
    // be online immediately and remain online when `photos_added` arrives later.
    Catalog::open(&path)?.add_folder(&more_b)?;
    library.remove_virtual_copy(copy)?;
    let b = library
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "b.ARW")
        .expect("b listed")
        .clone();
    assert!(
        library.is_available(&b.path),
        "b.ARW should be online after copy removal"
    );
    library.photos_added(&[b.id])?;
    assert!(
        library.is_available(&b.path),
        "b.ARW should stay online after photos_added"
    );
    assert!(!library.is_available(&offline.path));

    // Creating a virtual copy of an offline photo picks up `c.ARW` as online
    // without falsely marking `offline.ARW` online.
    Catalog::open(&path)?.add_folder(&more_c)?;
    let _offline_copy = library.create_virtual_copy(offline.id)?.value;
    let c = library
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "c.ARW")
        .expect("c listed")
        .clone();
    assert!(
        library.is_available(&c.path),
        "c.ARW should be online after copy creation"
    );
    assert!(
        !library.is_available(&offline.path),
        "virtual copy of offline photo must not mark it online"
    );

    // Creating a collection with new virtual copies also marks gained photos online
    // without changing the offline master's status.
    Catalog::open(&path)?.add_folder(&more_d)?;
    library.create_collection(false, "Copies", None, &[offline.id], true)?;
    let d_photo = library
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "d.ARW")
        .expect("d listed")
        .clone();
    assert!(
        library.is_available(&d_photo.path),
        "d.ARW should be online after make_copies"
    );
    assert!(
        !library.is_available(&offline.path),
        "collection virtual copy of offline photo must not mark it online"
    );
    Ok(())
}

/// Opening an externally overwritten photo in Develop calls `note_original`
/// with the live file identity: mismatched rows in the preview cache are
/// purged off the UI thread and in-memory previews are marked for renewal.
#[test]
fn note_original_with_changed_stamp_purges_cached_previews_and_renews_in_memory() -> Result<()> {
    let (dir, mut library) = library_of(&["a.png"])?;
    let photo = library.session.photos()[0].clone();
    image::RgbImage::from_pixel(12, 8, image::Rgb([10, 20, 30])).save(&photo.path)?;
    let previews =
        crate::catalog::preview_cache::Previews::new(dir.path().join("previews.sqlite3"));
    {
        let mut cache = previews.open()?;
        let old_stamp = crate::catalog::preview_cache::Stamp::read(&photo.path)?;
        let old_img = image::RgbImage::from_pixel(12, 8, image::Rgb([10, 20, 30]));
        cache.store(&photo.path, &old_stamp, &old_img)?;
    }
    library.cache = crate::app::library::textures::PreviewTextures::with_cache(
        crate::app::shell::host::noop_wake(),
        previews.clone(),
    );
    library
        .cache
        .insert_thumb(photo.path.clone(), &image::RgbImage::new(12, 8));

    // Silently overwrite the file on disk outside RAWmakase.
    image::RgbImage::from_pixel(24, 16, image::Rgb([120, 140, 160])).save(&photo.path)?;
    let live = crate::storage::Identity::read(&photo.path)?;
    library.note_original(photo.id, &live);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !library.cache.renew.contains_key(&photo.path) {
        assert!(
            std::time::Instant::now() < deadline,
            "note_original did not renew in-memory preview after stamp mismatch"
        );
        library.poll_previews();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        previews.open()?.load_cached(&photo.path)?.is_none(),
        "stale cached thumbnail row should be purged"
    );
    Ok(())
}

/// `file_rewritten_at` (`Edit In`) marks thumbnails to renew immediately,
/// purges pre-rewrite cached rows off the UI thread while sparing rows already
/// written for the live stamp, and signals `renewed_files` strictly after the
/// purge completes so separate-connection readers never read stale rows.
#[test]
fn file_rewritten_at_purges_before_signalling_renewed_files() -> Result<()> {
    let (dir, mut library) = library_of(&["a.png"])?;
    let photo = library.session.photos()[0].clone();
    image::RgbImage::from_pixel(12, 8, image::Rgb([10, 20, 30])).save(&photo.path)?;
    let previews =
        crate::catalog::preview_cache::Previews::new(dir.path().join("previews.sqlite3"));
    let old_stamp = crate::catalog::preview_cache::Stamp::read(&photo.path)?;
    {
        let mut cache = previews.open()?;
        let old_img = image::RgbImage::from_pixel(12, 8, image::Rgb([10, 20, 30]));
        cache.store_sized(
            &photo.path,
            "edit-1",
            crate::catalog::preview_cache::PreviewKind::OneToOne,
            &old_stamp,
            0,
            &old_img,
        )?;
    }
    library.cache = crate::app::library::textures::PreviewTextures::with_cache(
        crate::app::shell::host::noop_wake(),
        previews.clone(),
    );

    // Rewrite file and store a fresh thumbnail at the new stamp before the
    // purge runs, simulating a fast thumbnail renewal.
    image::RgbImage::from_pixel(24, 16, image::Rgb([120, 140, 160])).save(&photo.path)?;
    let live_stamp = crate::catalog::preview_cache::Stamp::read(&photo.path)?;
    {
        let mut cache = previews.open()?;
        let new_thumb = image::RgbImage::from_pixel(24, 16, image::Rgb([120, 140, 160]));
        cache.store_unchecked(&photo.path, &live_stamp, &new_thumb)?;
    }

    library.file_rewritten_at(&photo.path, Some(live_stamp));
    assert!(
        library.cache.renew.contains_key(&photo.path),
        "thumbnail should be marked for immediate renewal"
    );
    assert!(
        library.ui_signals.renewed_files.is_empty(),
        "separate-connection readers must not be signalled before stale rows are purged"
    );
    // Simulate the thumbnail renewal completing before the purge finishes.
    library.cache.renew.remove(&photo.path);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while library.ui_signals.renewed_files.is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "file_rewritten_at did not signal renewed_files after purge"
        );
        library.poll_previews();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(library.ui_signals.renewed_files, vec![photo.path.clone()]);
    assert!(
        !library.cache.renew.contains_key(&photo.path),
        "post-purge notification should not re-renew an already renewed thumbnail"
    );
    let cache = previews.open()?;
    assert!(
        cache
            .load_sized_cached(
                &photo.path,
                "edit-1",
                crate::catalog::preview_cache::PreviewKind::OneToOne,
            )?
            .is_none(),
        "stale pre-rewrite 1:1 preview must be gone when renewed_files fires"
    );
    assert!(
        cache.load_cached(&photo.path)?.is_some(),
        "live-stamp thumbnail must be spared"
    );
    Ok(())
}
