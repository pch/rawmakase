//! Editor tests of `shortcuts`: the whole editor driven through its frames.
use crate::app::testing::*;
use crate::app::*;
use eframe::egui::{Pos2, Rect};

#[test]
fn catalog_metadata_keys_work_in_both_modules_without_zoom_or_dialog_edits() -> anyhow::Result<()> {
    let d = tempfile::tempdir()?;
    let photos = d.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("a.RAF"), b"fixture")?;
    std::fs::write(photos.join("b.RAF"), b"fixture")?;
    let path = d.path().join("test.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&path)?;
    catalog.add_folder(&photos)?;
    drop(catalog);
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let mut library = crate::app::library::Library::load(&path, ctx.clone())?;
    let ids: Vec<_> = library.session.photos().iter().map(|p| p.id).collect();
    library.select(Some(ids[0]));
    e.set_library(library);
    for (library_mode, key, expected_rating, expected_flag) in [
        (true, egui::Key::Num5, 5, 0),
        (true, egui::Key::P, 5, 1),
        (false, egui::Key::Num1, 1, 0),
        (false, egui::Key::X, 1, -1),
        (false, egui::Key::U, 1, 0),
        (false, egui::Key::Num0, 0, 0),
    ] {
        e.core.module = if library_mode {
            Module::Library
        } else {
            Module::Develop
        };
        e.core.document.catalog_photo = Some(ids[1]);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
                events: vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
        let id = ids[usize::from(!library_mode)];
        let photo = e.core.library.as_ref().unwrap().photo(id).unwrap();
        assert_eq!((photo.rating, photo.flag), (expected_rating, expected_flag));
        assert!(!e.view.zoom.on);
    }
    assert!(e.core.activity.begin_dialog());
    let mut output = ctx.run_ui(
        egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Num5,
                physical_key: Some(egui::Key::Num5),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| e.draw(ui),
    );
    output.textures_delta.clear();
    assert_eq!(
        e.core
            .library
            .as_ref()
            .unwrap()
            .photo(ids[1])
            .unwrap()
            .rating,
        0
    );
    assert_eq!(
        e.core
            .library
            .as_ref()
            .unwrap()
            .photo(ids[0])
            .unwrap()
            .rating,
        5
    );
    let reopened = crate::catalog::Catalog::open(&path)?;
    assert_eq!(
        reopened
            .photos()?
            .iter()
            .find(|p| p.id == ids[0])
            .unwrap()
            .flag,
        1
    );
    Ok(())
}

#[test]
fn double_click_in_the_loupe_goes_back_to_the_grid() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    e.library_host().unwrap().open_loupe();
    let ctx = e.context.clone();
    let at = Pos2::new(600., 300.);
    let click = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let frame = |e: &mut Editor, events: Vec<egui::Event>, time: f64| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
    };
    frame(&mut e, vec![egui::Event::PointerMoved(at)], 0.0);
    frame(&mut e, vec![click(true)], 0.1);
    frame(&mut e, vec![click(false)], 0.15);
    frame(&mut e, vec![click(true)], 0.2);
    frame(&mut e, vec![click(false)], 0.25);
    frame(&mut e, vec![], 0.3);
    assert!(!e.core.library.as_ref().unwrap().loupe_open());
    // A click just before a double-click makes egui count a triple click.
    e.library_host().unwrap().open_loupe();
    for (pressed, time) in [
        (true, 1.0),
        (false, 1.05),
        (true, 1.2),
        (false, 1.25),
        (true, 1.4),
        (false, 1.45),
    ] {
        frame(&mut e, vec![click(pressed)], time);
    }
    frame(&mut e, vec![], 1.5);
    assert!(!e.core.library.as_ref().unwrap().loupe_open());
    Ok(())
}

#[test]
fn preferences_double_click_does_not_close_the_developed_loupe() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    e.library_host().unwrap().open_loupe();
    // Keep the online RAW on the Develop-backed Loupe path without decoding
    // the fixture or racing a background load.
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.set_loupe_tried(Some(ids[0]));
    e.preferences.open = true;
    let ctx = e.context.clone();
    let at = Pos2::new(600., 300.);
    let click = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let frame = |e: &mut Editor, events: Vec<egui::Event>, time: f64| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
    };
    frame(&mut e, vec![egui::Event::PointerMoved(at)], 0.0);
    for (pressed, time) in [(true, 0.1), (false, 0.15), (true, 0.2), (false, 0.25)] {
        frame(&mut e, vec![click(pressed)], time);
    }
    assert!(e.preferences.open);
    assert!(e.core.library.as_ref().unwrap().loupe_open());
    // The same gesture still closes this Loupe once Preferences is gone.
    e.preferences.open = false;
    frame(&mut e, vec![], 1.0);
    frame(&mut e, vec![], 1.05);
    for (pressed, time) in [(true, 1.1), (false, 1.15), (true, 1.2), (false, 1.25)] {
        frame(&mut e, vec![click(pressed)], time);
    }
    assert!(!e.core.library.as_ref().unwrap().loupe_open());
    Ok(())
}

/// Within egui's triple-click time of a spent release (a press held while a
/// key left Masking for the Loupe), a double-click the photo doesn't take
/// as its own primary click, on Preferences over it or with the middle
/// button, doesn't close the Loupe.
#[test]
fn a_double_click_not_on_the_photo_after_a_spent_release_keeps_the_loupe() -> anyhow::Result<()> {
    for over_preferences in [true, false] {
        let (_d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
        e.core.library.as_mut().unwrap().select(Some(ids[0]));
        e.library_host().unwrap().open_loupe();
        e.core.document.catalog_photo = Some(ids[0]);
        e.core.set_loupe_tried(Some(ids[0]));
        let ctx = e.context.clone();
        // A photo shown, so the viewport follows the spent press.
        e.preview.texture = Some(
            ctx.load_texture(
                "photo",
                egui::ColorImage::filled([200, 200], egui::Color32::GRAY),
                egui::TextureOptions::LINEAR,
            )
            .into(),
        );
        let at = Pos2::new(600., 300.);
        let button = |button, pressed| egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let frame = |e: &mut Editor, events: Vec<egui::Event>, time: f64| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| e.draw(ui),
            );
            output.textures_delta.clear();
        };
        let primary = egui::PointerButton::Primary;
        e.preferences.open = over_preferences;
        frame(&mut e, vec![egui::Event::PointerMoved(at)], 10.0);
        frame(&mut e, vec![button(primary, true)], 10.05);
        // As a key leaving Masking with the gradient's press held does.
        e.view.masking.spent.spend_held();
        frame(&mut e, vec![button(primary, false)], 10.1);
        assert!(e.core.library.as_ref().unwrap().loupe_open());
        let clicked = if over_preferences {
            primary
        } else {
            egui::PointerButton::Middle
        };
        for (pressed, time) in [(true, 10.2), (false, 10.25), (true, 10.3), (false, 10.35)] {
            frame(&mut e, vec![button(clicked, pressed)], time);
        }
        assert!(
            e.core.library.as_ref().unwrap().loupe_open(),
            "{clicked:?}, Preferences open: {over_preferences}"
        );
    }
    Ok(())
}

/// The developed Loupe of `a.RAF`, its photo drawn; and a frame of the
/// whole editor at a given time.
fn developed_loupe() -> anyhow::Result<(tempfile::TempDir, Editor)> {
    use crate::camera_data::Metadata;
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    e.library_host().unwrap().open_loupe();
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.set_loupe_tried(Some(ids[0]));
    // The photo's facts without a decoded image: no render runs, so only
    // the textures set here are ever drawn.
    e.core.document.metadata = Some(Metadata {
        width: 400,
        height: 400,
        wb: [1.; 3],
        ..Default::default()
    });
    e.preview.texture = Some(
        e.context
            .load_texture(
                "photo",
                egui::ColorImage::filled([200, 200], egui::Color32::GRAY),
                egui::TextureOptions::LINEAR,
            )
            .into(),
    );
    Ok((d, e))
}
fn editor_frame_at(e: &mut Editor, events: Vec<egui::Event>, time: f64) {
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ui| e.draw(ui),
    );
    output.textures_delta.clear();
}
fn primary_at(at: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// How a double-click counted around a spent release is only that frame's:
/// much later, on a Loupe whose photo isn't drawn yet (so the photo's
/// pointer isn't followed), a single click keeps the Loupe.
#[test]
fn a_click_counted_around_a_spent_release_is_that_frames_only() -> anyhow::Result<()> {
    let (_d, mut e) = developed_loupe()?;
    let at = Pos2::new(600., 300.);
    editor_frame_at(&mut e, vec![egui::Event::PointerMoved(at)], 10.0);
    editor_frame_at(&mut e, vec![primary_at(at, true)], 10.05);
    e.view.masking.spent.spend_held();
    editor_frame_at(&mut e, vec![primary_at(at, false)], 10.1);
    for (pressed, time) in [(true, 10.2), (false, 10.25), (true, 10.3), (false, 10.35)] {
        editor_frame_at(&mut e, vec![primary_at(at, pressed)], time);
    }
    assert!(
        !e.core.library.as_ref().unwrap().loupe_open(),
        "the double-click goes back to the grid"
    );
    editor_frame_at(&mut e, vec![], 10.4);
    // Much later, the Loupe again, its photo not drawn yet: neither the
    // whole photo nor the zoomed-in region the click before left. It isn't
    // loaded again, which would start the photo's tools afresh.
    e.library_host().unwrap().open_loupe();
    e.core.set_loupe_tried(e.core.document.catalog_photo);
    e.preview.texture = None;
    e.preview.region = None;
    editor_frame_at(&mut e, vec![], 60.0);
    assert!(e.core.library.as_ref().unwrap().loupe_open());
    editor_frame_at(&mut e, vec![primary_at(at, true)], 60.1);
    editor_frame_at(&mut e, vec![primary_at(at, false)], 60.15);
    assert!(
        e.preview.texture.is_none() && e.preview.region.is_none(),
        "still not drawn"
    );
    assert!(
        e.core.library.as_ref().unwrap().loupe_open(),
        "a single click keeps it"
    );
    Ok(())
}

/// A spent release soon after a click on the same spot is no second click:
/// the Loupe stays.
#[test]
fn a_spent_release_right_after_a_click_is_no_double_click() -> anyhow::Result<()> {
    let (_d, mut e) = developed_loupe()?;
    let at = Pos2::new(600., 300.);
    editor_frame_at(&mut e, vec![egui::Event::PointerMoved(at)], 10.0);
    editor_frame_at(&mut e, vec![primary_at(at, true)], 10.05);
    editor_frame_at(&mut e, vec![primary_at(at, false)], 10.1);
    editor_frame_at(&mut e, vec![primary_at(at, true)], 10.15);
    e.view.masking.spent.spend_held();
    editor_frame_at(&mut e, vec![primary_at(at, false)], 10.2);
    assert!(e.core.library.as_ref().unwrap().loupe_open());
    Ok(())
}

#[test]
fn quick_collection_toggles_shows_clears_and_undoes() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF"])?;
    let library = e.core.library.as_mut().unwrap();
    library.select(Some(ids[0]));
    library.select_range_to(ids[1]);
    press(&mut e, egui::Key::B, egui::Modifiers::NONE);
    press(&mut e, egui::Key::B, egui::Modifiers::COMMAND);
    let library = e.core.library.as_ref().unwrap();
    assert_eq!(library.shown(), ids[..2]);
    assert_eq!(library.source_name(), "Quick Collection");
    // B again on photos all in it takes them out.
    press(&mut e, egui::Key::B, egui::Modifiers::NONE);
    assert!(e.core.library.as_ref().unwrap().shown().is_empty());
    e.undo();
    assert_eq!(e.core.library.as_ref().unwrap().shown(), ids[..2]);
    press(
        &mut e,
        egui::Key::B,
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
    );
    assert!(e.core.library.as_ref().unwrap().shown().is_empty());
    e.undo();
    assert_eq!(e.core.library.as_ref().unwrap().shown(), ids[..2]);
    // Kept in the catalog.
    let reopened = crate::catalog::Catalog::open(
        e.core
            .library
            .as_ref()
            .unwrap()
            .session
            .catalog()
            .location(),
    )?;
    let quick = reopened
        .collections()?
        .into_iter()
        .find(|c| c.name == crate::catalog::QUICK_COLLECTION)
        .unwrap();
    assert_eq!(reopened.collection_photos()?[&quick.id].len(), 2);
    // Undo put them back where they were in its order, as B placed them.
    let positions: Vec<_> = reopened
        .collection_members(quick.id)?
        .into_iter()
        .map(|(id, p)| (id, p.map(|p| p.as_str().to_string())))
        .collect();
    // Listed by photo id, which needn't be the order B added them in.
    let mut expected = vec![(ids[0], Some("1".into())), (ids[1], Some("2".into()))];
    expected.sort();
    assert_eq!(positions, expected);
    Ok(())
}

#[test]
fn shift_cmd_c_and_v_reach_develop_though_winit_reads_them_as_the_clipboard() {
    use eframe::App as _;
    let ctx = egui::Context::default();
    let (mut editor, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    // egui-winit turns Cmd+C and Cmd+V with any other modifier into Copy and
    // Paste, without the key: what Shift+Cmd+C and Shift+Cmd+V arrive as.
    let frame = |editor: &mut Editor, event: egui::Event, modifiers: egui::Modifiers| {
        let mut input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
            // Released in the same frame, as a quick shortcut can be. egui-winit
            // drops only the press: the release comes through.
            events: vec![
                egui::Event::ModifiersChanged(modifiers),
                event.clone(),
                egui::Event::Key {
                    key: match event {
                        egui::Event::Copy => egui::Key::C,
                        _ => egui::Key::V,
                    },
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers,
                },
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            ],
            ..Default::default()
        };
        editor.raw_input_hook(&ctx, &mut input);
        let mut output = ctx.run_ui(input, |ui| editor.draw(ui));
        output.textures_delta.clear();
    };
    let shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    frame(&mut editor, egui::Event::Copy, shift);
    assert!(
        matches!(&editor.modal, Some(Modal::CopySettings(dialog))
            if dialog.purpose == crate::app::develop::settings_transfer::Transfer::Copy),
        "Shift+Cmd+C opens Copy Settings"
    );
    // The C, with its modifiers gone by the frame's end, is not Crop's.
    assert!(editor.view.tool() == crate::app::develop::state::Tool::None);
    editor.close_copy_dialog(crate::app::develop::settings_transfer::CopyChoice::Confirm);
    let copied = editor.core.document.edit.recipe().exposure;
    editor.core.document.edit.setup_mut().exposure = copied + 1.5;
    frame(&mut editor, egui::Event::Paste("text".into()), shift);
    assert_eq!(
        editor.core.document.edit.recipe().exposure,
        copied,
        "Shift+Cmd+V pastes"
    );
    // With no text on the system clipboard egui-winit sends the key itself.
    editor.core.document.edit.setup_mut().exposure = copied + 1.5;
    frame(
        &mut editor,
        egui::Event::Key {
            key: egui::Key::V,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: shift,
        },
        shift,
    );
    assert_eq!(
        editor.core.document.edit.recipe().exposure,
        copied,
        "Shift+Cmd+V pastes with an image or nothing on the clipboard"
    );
    // Plain Cmd+V arrives as a key then too. It stays the text fields': it
    // neither pastes the settings nor is V's Black & White.
    editor.core.document.edit.setup_mut().exposure = copied + 1.5;
    frame(
        &mut editor,
        egui::Event::Key {
            key: egui::Key::V,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        },
        egui::Modifiers::COMMAND,
    );
    assert_eq!(editor.core.document.edit.recipe().exposure, copied + 1.5);
    assert!(!editor.core.document.edit.recipe().effects.monochrome);
    // Not V: no Black & White, even with nothing copied to paste.
    editor.core.clipboard = None;
    frame(&mut editor, egui::Event::Paste("text".into()), shift);
    assert!(!editor.core.document.edit.recipe().effects.monochrome);
    // Plain Cmd+C stays the clipboard's: no Copy Settings.
    frame(&mut editor, egui::Event::Copy, egui::Modifiers::COMMAND);
    assert!(editor.modal.is_none());
}

/// The reference card over Develop, searched for its slider rows:
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_reference_card_in_develop() {
    use crate::app::testing::blue_image;
    crate::app::ui::shots::shot(
        "reference-card-develop-slider",
        egui::vec2(1300., 1000.),
        |e, ctx| {
            e.core.module = Module::Develop;
            e.onboarding.visible = false;
            e.core.document.metadata = Some(blue_image().metadata.clone());
            e.core.document.set_image(blue_image());
            e.view.shortcuts = true;
            ctx.data_mut(|d| {
                d.insert_temp(
                    egui::Id::new("keyboard-shortcuts-query"),
                    "slider".to_string(),
                )
            });
        },
        |e, ctx| {
            let mut ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::new("reference-card-shot"),
                egui::UiBuilder::new()
                    .layer_id(egui::LayerId::background())
                    .max_rect(ctx.content_rect()),
            );
            e.draw(&mut ui);
        },
    );
}

/// The reference card over Develop, searched for its zoom rows, the wheel and
/// trackpad gestures among them:
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_reference_cards_zoom_rows_in_develop() {
    use crate::app::testing::blue_image;
    crate::app::ui::shots::shot(
        "reference-card-develop-zoom",
        egui::vec2(1300., 1000.),
        |e, ctx| {
            e.core.module = Module::Develop;
            e.onboarding.visible = false;
            e.core.document.metadata = Some(blue_image().metadata.clone());
            e.core.document.set_image(blue_image());
            e.view.shortcuts = true;
            ctx.data_mut(|d| {
                d.insert_temp(
                    egui::Id::new("keyboard-shortcuts-query"),
                    "zoom".to_string(),
                )
            });
        },
        |e, ctx| {
            let mut ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::new("reference-card-shot"),
                egui::UiBuilder::new()
                    .layer_id(egui::LayerId::background())
                    .max_rect(ctx.content_rect()),
            );
            e.draw(&mut ui);
        },
    );
}
