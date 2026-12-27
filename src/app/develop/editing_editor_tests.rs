//! Editor tests of `editing`: the whole editor driven through its frames.
use crate::app::*;
use crate::camera_data::Metadata;
use crate::catalog::PhotoId;
use std::sync::Arc;

#[test]
fn develop_history_survives_reopening_the_photo() -> anyhow::Result<()> {
    use worker::LoadedHeader;
    let dir = tempfile::tempdir()?;
    let raw = dir.path().join("photo.ARW");
    std::fs::write(&raw, b"identity fixture")?;
    let path = dir.path().join("photos.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&path)?;
    catalog.add_folder(dir.path())?;
    let id = catalog.photos()?[0].id;
    drop(catalog);
    let ctx = egui::Context::default();
    let open = |editor: &mut Editor| {
        editor.core.document.reset(Some(id));
        let (generation, _) = editor.core.document.start_load();
        editor
            .core
            .tx
            .send(Event::Header(Box::new(LoadedHeader {
                from: Default::default(),
                id: generation,
                file: crate::storage::Identity::read(&raw.clone()).ok(),
                path: raw.clone(),
                metadata: Metadata::default(),
                recipe: Recipe::default(),
                export: Default::default(),
                status: "Original".into(),
            })))
            .unwrap();
        editor.events(&ctx);
    };
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(library::Library::load(&path, ctx.clone())?);
    open(&mut editor);
    for exposure in [0.5, 1.] {
        let before = editor.core.document.edit.recipe().clone();
        editor.core.document.edit.setup_mut().exposure = exposure;
        editor.commit_edit(before, None);
    }
    assert!(editor.flush());
    // Another photo, or a restart, starts a new document.
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.set_library(library::Library::load(&path, ctx.clone())?);
    open(&mut editor);
    assert_eq!(editor.core.document.edit.recipe().exposure, 1.);
    assert_eq!(editor.core.document.edit.history().steps().0.len(), 2);
    let mut recipe = editor.core.document.edit.recipe().clone();
    assert!(editor.core.document.edit.history_mut().undo(&mut recipe));
    assert_eq!(recipe.exposure, 0.5);
    Ok(())
}

/// A rendered file's saved edit belongs to its file as a RAW's does: once the
/// file is rewritten, opening it again starts from the file, with the saved edit
/// protected rather than shown or replaced.
#[test]
fn an_edited_jpeg_whose_file_changed_reopens_from_the_file() -> anyhow::Result<()> {
    use worker::LoadedHeader;
    for (name, source) in [
        ("photo.ARW", crate::camera_data::Source::Raw),
        ("photo.jpg", crate::camera_data::Source::Rendered),
    ] {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join(name);
        let write = |side: u32| -> anyhow::Result<()> {
            if source == crate::camera_data::Source::Rendered {
                image::RgbImage::from_pixel(side, side, image::Rgb([90, 120, 150])).save(&file)?;
            } else {
                std::fs::write(&file, vec![7u8; side as usize])?;
            }
            Ok(())
        };
        write(16)?;
        let path = dir.path().join("photos.rawmakase");
        let mut catalog = crate::catalog::Catalog::create(&path)?;
        catalog.add_folder(dir.path())?;
        let id = catalog.photos()?[0].id;
        let saved = Recipe {
            exposure: 1.,
            ..Default::default()
        };
        catalog.save_edit(
            id,
            &file,
            &crate::storage::Identity::read(&file)?,
            &saved,
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )?;
        drop(catalog);
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        editor.set_library(library::Library::load(&path, ctx.clone())?);
        let open = |editor: &mut Editor| {
            editor.core.document.reset(Some(id));
            let (generation, _) = editor.core.document.start_load();
            editor
                .core
                .tx
                .send(Event::Header(Box::new(LoadedHeader {
                    from: Default::default(),
                    id: generation,
                    file: crate::storage::Identity::read(&file.clone()).ok(),
                    path: file.clone(),
                    metadata: Metadata {
                        source,
                        ..Default::default()
                    },
                    recipe: Recipe::default(),
                    export: Default::default(),
                    status: "Original".into(),
                })))
                .unwrap();
            editor.events(&ctx);
        };
        open(&mut editor);
        assert_eq!(editor.core.document.edit.recipe().exposure, 1., "{name}");
        assert!(
            !editor.core.document.edit.save_state().is_protected(),
            "{name}"
        );

        write(32)?;
        open(&mut editor);
        assert_eq!(editor.core.document.edit.recipe().exposure, 0., "{name}");
        assert!(
            editor.core.document.edit.save_state().is_protected(),
            "{name}"
        );
        assert!(
            editor
                .core
                .document
                .lightroom_notice
                .contains("Photo changed"),
            "{name}: {}",
            editor.core.document.lightroom_notice
        );
    }
    Ok(())
}

/// A stored History this release can't read (a newer release's, or a damaged
/// one) is never replaced by a save: the photo opens with its edit, protected
/// and saying which it is, and the History stays in the catalog unchanged.
#[test]
fn an_unreadable_history_protects_the_edit() -> anyhow::Result<()> {
    use std::io::Write as _;
    use worker::LoadedHeader;
    let later = {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
        z.write_all(br#"{"version": 99}"#)?;
        z.finish()?
    };
    for (blob, why) in [
        (later, "from a newer release"),
        (b"not zlib".to_vec(), "can't be read"),
    ] {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("photo.ARW");
        std::fs::write(&file, vec![7u8; 16])?;
        let path = dir.path().join("photos.rawmakase");
        let mut catalog = crate::catalog::Catalog::create(&path)?;
        catalog.add_folder(dir.path())?;
        let id = catalog.photos()?[0].id;
        let saved = Recipe {
            exposure: 1.,
            ..Default::default()
        };
        catalog.save_edit(
            id,
            &file,
            &crate::storage::Identity::read(&file)?,
            &saved,
            &Default::default(),
            crate::catalog::HistoryUpdate::Keep,
        )?;
        drop(catalog);
        rusqlite::Connection::open(&path)?.execute(
            "INSERT INTO develop_history(photo, data) VALUES (?, ?)",
            rusqlite::params![id.0, blob],
        )?;
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        editor.set_library(library::Library::load(&path, ctx.clone())?);
        editor.core.document.reset(Some(id));
        let (generation, _) = editor.core.document.start_load();
        editor
            .core
            .tx
            .send(Event::Header(Box::new(LoadedHeader {
                from: Default::default(),
                id: generation,
                file: crate::storage::Identity::read(&file).ok(),
                path: file.clone(),
                metadata: Metadata::default(),
                recipe: Recipe::default(),
                export: Default::default(),
                status: "Original".into(),
            })))
            .unwrap();
        editor.events(&ctx);
        assert_eq!(editor.core.document.edit.recipe().exposure, 1.);
        assert!(editor.core.document.edit.save_state().is_protected());
        let notice = &editor.core.document.lightroom_notice;
        assert!(
            notice.contains("History") && notice.contains(why),
            "{notice}"
        );
        let stored: Vec<u8> = rusqlite::Connection::open(&path)?.query_row(
            "SELECT data FROM develop_history WHERE photo=?",
            [id.0],
            |row| row.get(0),
        )?;
        assert_eq!(stored, blob);
    }
    Ok(())
}

/// A photo with no saved edit has no stored identity to protect it: the edit is
/// saved for the file it was opened as, so a file replaced while it is open gets
/// none of it, whether autosave or a save before navigation writes it. The edit
/// stays unsaved.
#[test]
fn a_first_save_after_the_file_was_replaced_is_refused() -> anyhow::Result<()> {
    use worker::LoadedHeader;
    for autosave in [false, true] {
        let dir = tempfile::tempdir()?;
        let raw = dir.path().join("photo.ARW");
        std::fs::write(&raw, b"identity fixture")?;
        let path = dir.path().join("photos.rawmakase");
        let mut catalog = crate::catalog::Catalog::create(&path)?;
        catalog.add_folder(dir.path())?;
        let id = catalog.photos()?[0].id;
        drop(catalog);
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        editor.set_library(library::Library::load(&path, ctx.clone())?);
        editor.core.document.reset(Some(id));
        let (generation, _) = editor.core.document.start_load();
        editor
            .core
            .tx
            .send(Event::Header(Box::new(LoadedHeader {
                from: Default::default(),
                id: generation,
                file: crate::storage::Identity::read(&raw.clone()).ok(),
                path: raw.clone(),
                metadata: Metadata::default(),
                recipe: Recipe::default(),
                export: Default::default(),
                status: "Original".into(),
            })))
            .unwrap();
        editor.events(&ctx);

        std::fs::write(&raw, b"another photo, same name")?;
        let before = editor.core.document.edit.recipe().clone();
        editor.core.document.edit.setup_mut().exposure = 1.;
        editor.commit_edit(before, None);
        if autosave {
            *editor.core.document.edit.save_state_mut() = save_state::SaveState::Pending(
                std::time::Instant::now() - std::time::Duration::from_secs(1),
            );
            editor.autosave(&ctx);
            while editor.core.autosave.busy() {
                std::thread::sleep(std::time::Duration::from_millis(5));
                editor.autosave(&ctx);
            }
        } else {
            assert!(!editor.flush(), "autosave {autosave}");
        }
        let catalog = editor.core.library.as_ref().unwrap().session.catalog();
        assert!(
            catalog.edit_record(id)?.saved(&raw)?.is_none(),
            "autosave {autosave}: the replaced file got the edit"
        );
        assert!(
            editor.core.document.edit.save_state().needs_save(),
            "autosave {autosave}"
        );
    }
    Ok(())
}

#[test]
fn navigation_during_a_gesture_cannot_dirty_the_next_document() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.edit_gesture(
        crate::app::develop::gestures::id::INSPECTOR,
        crate::app::develop::gestures::HoldKind::Pointer,
        None,
        |r| r.exposure = 1.25,
    );
    editor.core.presets.preview = Some(editor.core.document.edit.recipe().clone());
    editor.view.crop_drag = Some(crate::app::develop::tools::crop_drag::CropDrag::new(
        [0., 0., 1., 1.],
        None,
        false,
        false,
    ));
    // This does not need a valid RAW: navigation resets state before asynchronous decoding.
    editor.open_raw(
        std::path::PathBuf::from("missing-navigation-fixture.ARW"),
        None,
    );
    editor.release_gesture(crate::app::develop::gestures::id::INSPECTOR);
    editor.reconcile_view();
    assert!(!editor.core.document.edit.save_state().needs_save());
    assert!(!editor.core.document.edit.history().can_undo());
    assert!(!editor.core.document.edit.history().in_gesture());
    assert!(editor.core.gestures.is_empty());
    assert!(editor.core.document.full().is_none());
    assert!(editor.core.presets.preview.is_none());
    assert!(editor.view.crop_drag.is_none());
}

/// Finishing a gesture id against a fresh session that never started it records
/// nothing and does not dirty its save state.
#[test]
fn a_gesture_finished_against_another_session_records_nothing() {
    use crate::edit_session::EditSession;
    let mut first = EditSession::default();
    first.edit_gesture(crate::app::develop::gestures::id::INSPECTOR, None, |r| {
        r.exposure = 0.5
    });
    let mut next = EditSession::default();
    next.setup_mut().exposure = 1.;
    assert!(!next.finish_gesture_if(crate::app::develop::gestures::id::INSPECTOR));
    assert_eq!(next.history().steps().1, 0);
    assert!(!next.save_state().needs_save());
}

#[test]
fn changing_a_setting_in_a_panel_that_is_off_turns_it_back_on() {
    use crate::model::panels::{Panel, PanelState};
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.change_edit(None, |r| {
        r.panels.set(Panel::BlackWhiteMix, PanelState::Off);
        r.panels.set(Panel::Detail, PanelState::Off);
    });
    // An edit made in a panel that was off turns that panel back on.
    editor.change_edit(None, |r| r.effects.gray_mix[0] = 0.3);
    let r = editor.core.document.edit.recipe();
    assert_eq!(r.panels.state(Panel::BlackWhiteMix), PanelState::On);
    // Other panels stay off, and render, so export, at their defaults.
    assert_eq!(r.panels.state(Panel::Detail), PanelState::Off);
    editor.change_edit(None, |r| r.exposure = 0.5);
    assert_eq!(
        editor
            .core
            .document
            .edit
            .recipe()
            .panels
            .state(Panel::Detail),
        PanelState::Off
    );
    // The edit and its switch are one step, undone together.
    editor.undo();
    editor.undo();
    let r = editor.core.document.edit.recipe();
    assert_eq!(r.effects.gray_mix[0], 0.);
    assert_eq!(r.panels.state(Panel::BlackWhiteMix), PanelState::Off);
}

/// Develop opens every photo with the edit the shared resolver gives it, so a photo
/// synchronized or exported without being opened is developed as it would be on
/// screen: a saved edit with its masks, a Lightroom edit, and the raw defaults.
#[test]
fn develop_opens_photos_with_the_edit_the_catalog_resolves() -> anyhow::Result<()> {
    use crate::edits::{self, Origin};
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let chart =
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("tests/corpus/charts/synthetic-d65.dng");
    for name in ["a.dng", "b.dng", "c.dng"] {
        std::fs::copy(&chart, photos.join(name))?;
    }
    let catalog = dir.path().join("test.rawmakase");
    let mut c = crate::catalog::Catalog::create(&catalog)?;
    c.add_folder(&photos)?;
    let ids: Vec<(PhotoId, std::path::PathBuf)> =
        c.photos()?.into_iter().map(|p| (p.id, p.path)).collect();
    let metadata = crate::photo::open(&ids[0].1, &crate::photo::LensProfiles::none())?.metadata;
    let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&metadata);
    let mut saved = Recipe::with_profiles(&metadata, &profiles);
    saved.exposure = 0.4;
    saved.masks.push(crate::model::masks::MaskGroup {
        components: vec![crate::model::masks::MaskComponent::new(
            crate::model::masks::MaskShape::Radial {
                center: [0.5, 0.5],
                radii: [0.2, 0.1],
                angle: 0.,
                feather: 0.5,
            },
        )],
        adjust: crate::model::masks::LocalAdjust {
            shadows: 0.5,
            ..Default::default()
        },
        ..Default::default()
    });
    c.save_edit(
        ids[0].0,
        &ids[0].1,
        &crate::storage::Identity::read(&ids[0].1)?,
        &saved,
        &Default::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    rusqlite::Connection::open(&catalog)?.execute(
        "UPDATE photos SET lightroom_develop='s = { Exposure2012 = 0.25, Contrast2012 = 10 }' WHERE id=?",
        [ids[1].0.0],
    )?;
    rusqlite::Connection::open(&catalog)?.execute("UPDATE photos SET orientation='BC'", [])?;
    drop(c);
    let ctx = egui::Context::default();
    let library = crate::app::library::Library::load(&catalog, ctx.clone())?;
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    // Not this machine's own raw defaults. Adobe Default needs no preset, so the
    // preset scan the editor starts leaves them as they are.
    editor.core.set_raw_defaults(Arc::new(
        crate::raw_defaults::DevelopDefaults::with_presets(Default::default(), |_| None),
    ));
    editor.set_library(library);
    for ((id, path), origin) in ids
        .iter()
        .zip([Origin::Saved, Origin::Lightroom, Origin::Defaults])
    {
        editor.open_raw(path.clone(), Some(*id));
        // Opened once the decode is in: the header and profiles come before it.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while editor.core.document.full().is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "{} not opened",
                path.display()
            );
            editor.events(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let record = editor
            .core
            .library
            .as_ref()
            .unwrap()
            .session
            .catalog()
            .edit_record(*id)?;
        let resolved = edits::resolve(
            &record,
            path,
            editor.core.document.metadata.as_ref().unwrap(),
            &editor.core.document.profiles,
            editor.core.raw_defaults(),
        )?;
        assert_eq!(resolved.origin, origin);
        assert_eq!(resolved.recipe.rotation, u8::from(origin != Origin::Saved));
        assert_eq!(editor.photo_defaults().unwrap().recipe.rotation, 1);
        assert!(!editor.core.document.edit.save_state().needs_save());
        assert_eq!(
            *editor.core.document.edit.recipe(),
            resolved.recipe,
            "{origin:?}"
        );
        assert!(resolved.warnings.is_empty(), "{:?}", resolved.warnings);
    }
    Ok(())
}

#[test]
fn reconcile_view_is_pure_frame_free_and_idempotent() {
    use crate::app::develop::state::Tool;
    use crate::camera_data::{CameraImage, Metadata};
    use std::sync::Arc;

    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
    editor.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 16,
        height: 16,
        pixels: vec![[0.2; 3]; 256].into(),
        metadata: Metadata {
            width: 16,
            height: 16,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    // Stale tool state: FilmBase open while recipe has no negative conversion.
    editor.view.set_tool(Tool::FilmBase);
    let recipe_before = editor.core.document.edit.recipe().clone();
    let steps_before = editor.core.document.edit.history().steps().0.len();

    // Opening Crop changes `render_modes().crop`, so `reconcile_view` schedules once.
    editor.reconcile_view();
    assert!(editor.view.is(Tool::None));
    assert_eq!(*editor.core.document.edit.recipe(), recipe_before);
    assert_eq!(
        editor.core.document.edit.history().steps().0.len(),
        steps_before
    );
    assert!(!editor.core.document.edit.save_state().needs_save());

    editor.view.set_tool(Tool::Crop);
    let gen_before = editor.preview.task.id();
    editor.reconcile_view();
    let gen_after_first = editor.preview.task.id();
    assert_ne!(
        gen_after_first, gen_before,
        "view mode change must schedule a render"
    );

    // Calling `reconcile_view` again with no changes is a pure no-op.
    editor.reconcile_view();
    assert_eq!(
        editor.preview.task.id(),
        gen_after_first,
        "second reconcile_view must be idempotent"
    );
}

#[test]
fn editor_tick_enforces_gesture_lease_focus_loss_and_occluded_dial_deadlines() {
    use crate::app::develop::gestures::HoldKind;
    use crate::app::shell::host::HostState;
    use crate::edit_session::GestureId;
    use std::time::{Duration, Instant};

    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
    let t0 = Instant::now();

    // 1. Dial turned while unfocused & occluded stays held until its deadline,
    //    schedules a wake at that deadline, and commits 1 History step on expiry.
    let dial = GestureId::next();
    let deadline = t0 + Duration::from_millis(400);
    editor.edit_gesture(dial, HoldKind::Timed { deadline }, None, |r| {
        r.exposure = 0.5;
    });
    let sched = editor.tick(HostState::occluded(t0 + Duration::from_millis(100)));
    assert_eq!(
        sched.next_deadline,
        Some(Duration::from_millis(300)),
        "tick must schedule wake for remaining dial deadline"
    );
    assert_eq!(editor.core.document.edit.history().steps().1, 0);

    editor.edit_gesture(
        dial,
        HoldKind::Timed {
            deadline: t0 + Duration::from_millis(500),
        },
        None,
        |r| r.exposure = 1.0,
    );
    editor.tick(HostState::occluded(t0 + Duration::from_millis(500)));
    assert_eq!(editor.core.document.edit.history().steps().1, 1);
    assert_eq!(editor.core.document.edit.current_gesture(), None);

    // 2. Pointer hold clears cleanly on focus loss without stranding a gesture.
    let drag = GestureId::next();
    editor.edit_gesture(drag, HoldKind::Pointer, None, |r| r.contrast = 25.0);
    assert_eq!(editor.core.document.edit.current_gesture(), Some(drag));
    editor.tick(HostState {
        now: t0 + Duration::from_millis(600),
        visible: true,
        focused: false,
        pointer_down: true,
        closing: false,
        text_focused: false,
    });
    assert_eq!(editor.core.document.edit.current_gesture(), None);
    assert_eq!(editor.core.document.edit.history().steps().1, 2);
}

#[test]
fn reset_paste_snapshot_and_history_jump_schedule_renders() {
    use crate::app::testing::editor_with_blue_photo;
    use crate::catalog::{Snapshot, SnapshotSettings};
    use crate::model::settings_groups::GroupSelection;

    let ctx = egui::Context::default();
    let (mut editor, _) = editor_with_blue_photo(&ctx, Default::default(), true);
    let start_mark = editor.core.document.edit.history().start();

    // 1. Establish a baseline edit and capture its settings for Paste.
    editor.change_edit(None, |r| r.exposure = 1.25);
    editor.copy_settings(GroupSelection::all());
    let task_after_edit = editor.preview.task.id();
    let rev_after_edit = editor.core.automation.revision;

    // 2. Reset All Settings must schedule a render and bump automation.revision.
    editor.reset_settings();
    assert_ne!(
        editor.preview.task.id(),
        task_after_edit,
        "reset_settings must schedule a preview render"
    );
    assert_ne!(editor.core.automation.revision, rev_after_edit);
    let task_after_reset = editor.preview.task.id();
    let rev_after_reset = editor.core.automation.revision;

    // 3. Paste Settings must schedule a render and bump automation.revision.
    editor.paste_settings();
    assert_eq!(editor.core.document.edit.recipe().exposure, 1.25);
    assert_ne!(
        editor.preview.task.id(),
        task_after_reset,
        "paste_settings must schedule a preview render"
    );
    assert_ne!(editor.core.automation.revision, rev_after_reset);
    let task_after_paste = editor.preview.task.id();
    let rev_after_paste = editor.core.automation.revision;

    // 4. Applying a Snapshot must schedule a render and bump automation.revision.
    let mut snap_recipe = editor.core.document.edit.recipe().clone();
    snap_recipe.exposure = -0.75;
    editor.core.document.snapshots.list.push(Snapshot {
        id: 1,
        name: "Darker".into(),
        settings: SnapshotSettings::Recipe(Box::new(snap_recipe)),
    });
    editor.apply_snapshot(1);
    assert_eq!(editor.core.document.edit.recipe().exposure, -0.75);
    assert_ne!(
        editor.preview.task.id(),
        task_after_paste,
        "apply_snapshot must schedule a preview render"
    );
    assert_ne!(editor.core.automation.revision, rev_after_paste);
    let task_after_snap = editor.preview.task.id();
    let rev_after_snap = editor.core.automation.revision;

    // 5. Clicking a History row (`jump_history`) must schedule a render and bump automation.revision.
    assert!(editor.jump_history(start_mark));
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.0);
    assert_ne!(
        editor.preview.task.id(),
        task_after_snap,
        "jump_history must schedule a preview render"
    );
    assert_ne!(editor.core.automation.revision, rev_after_snap);
}

#[test]
fn tone_curve_histogram_releases_when_decoded_photo_becomes_none() {
    use crate::app::testing::editor_with_blue_photo;

    let ctx = egui::Context::default();
    let (mut editor, _) = editor_with_blue_photo(&ctx, Default::default(), true);
    editor.onboarding.visible = false;

    let draw_frame = |e: &mut Editor| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(1200., 4000.),
                )),
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
    };

    // Frame 1: decoded photo present -> curve histogram worker receives a request.
    draw_frame(&mut editor);
    assert!(
        !editor.core.curve_histogram.is_released(),
        "Tone Curve panel with a decoded photo should request its histogram"
    );

    // Frame 2: next photo opens (not yet decoded, `document.full() == None`) while
    // the Tone Curve panel stays expanded -> previous photo's request/cache must release.
    editor.core.document.close();
    assert!(editor.core.document.full().is_none());
    draw_frame(&mut editor);
    assert!(
        editor.core.curve_histogram.is_released(),
        "Tone Curve histogram must release while the next photo has not decoded"
    );
}

#[test]
fn shortcut_opening_crop_in_same_frame_as_panel_edit_keeps_remembered_crop() {
    use crate::app::develop::state::Tool;
    use crate::app::testing::editor_with_blue_photo;
    use crate::edit_session::crop;

    let ctx = egui::Context::default();
    let (mut editor, _) = editor_with_blue_photo(&ctx, Default::default(), true);
    editor.onboarding.visible = false;
    editor.view.remember_aspect = true;
    editor.view.chosen_aspect = crop::ASPECTS
        .iter()
        .find(|a| a.2 == "16x9")
        .map(|a| a.0)
        .unwrap();
    editor.view.aspect_carried = false;
    editor.view.aspect_read = false;
    assert_eq!(editor.core.document.edit.recipe().crop, [0., 0., 1., 1.]);

    // Press `R` in a full draw pass: `develop_shortcuts` opens Crop, and
    // `ensure_aspect_read` runs before panel drafts are cloned.
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(1200., 1200.),
            )),
            events: vec![
                egui::Event::Key {
                    key: egui::Key::R,
                    physical_key: Some(egui::Key::R),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::Key {
                    key: egui::Key::R,
                    physical_key: Some(egui::Key::R),
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
        |ui| editor.draw(ui),
    );
    output.textures_delta.clear();
    assert!(editor.view.is(Tool::Crop));
    let expected_crop = editor.core.document.edit.recipe().crop;
    assert_ne!(
        expected_crop,
        [0., 0., 1., 1.],
        "opening Crop with a remembered 1:1 aspect should crop an uncropped photo"
    );
    // A panel draft cloned after `develop_shortcuts` + `ensure_aspect_read`
    // carries `expected_crop` and therefore preserves it when committed.
    let mut draft = editor.begin_draft();
    draft.exposure = 0.5;
    editor.commit_pointer_draft(
        crate::app::develop::gestures::id::INSPECTOR,
        false,
        false,
        None,
        draft,
    );
    assert_eq!(editor.core.document.edit.recipe().crop, expected_crop);
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.5);
}

#[test]
fn stale_draft_cannot_overwrite_newer_edit_or_document() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
    editor.core.document.open(None);

    // 1. A draft forked before another edit is rejected rather than overwriting it.
    let mut stale = editor.begin_draft();
    editor.change_edit(None, |r| r.contrast = 0.4);
    stale.exposure = 0.7;
    assert!(!editor.commit_pointer_draft(
        crate::app::develop::gestures::id::INSPECTOR,
        false,
        false,
        None,
        stale,
    ));
    assert_eq!(editor.core.document.edit.recipe().contrast, 0.4);
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.0);

    // 2. A draft forked before switching documents is rejected on the next document.
    let mut from_prev = editor.begin_draft();
    editor.core.document.open(None);
    from_prev.exposure = 1.0;
    assert!(!editor.commit_pointer_draft(
        crate::app::develop::gestures::id::INSPECTOR,
        false,
        false,
        None,
        from_prev,
    ));
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.0);
}
