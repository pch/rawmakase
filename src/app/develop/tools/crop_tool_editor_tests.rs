//! Editor tests of `crop_tool`: the whole editor driven through its frames.
use crate::app::testing::*;
use crate::app::*;
use crate::camera_data::{CameraImage, Metadata};
use std::sync::Arc;

#[test]
fn crop_tool_reads_each_photos_own_aspect() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: 300,
        height: 200,
        pixels: vec![[0.1; 3]; 60000].into(),
        metadata: Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    editor.core.document.set_image(image);
    let open = |editor: &mut Editor, crop: [f32; 4]| {
        editor.view.set_tool(crate::app::develop::state::Tool::None);
        editor.core.document.edit.setup_mut().crop = crop;
        editor.view.toggle(crate::app::develop::state::Tool::Crop);
        editor.ensure_aspect_read();
        assert_eq!(
            editor.core.document.edit.recipe().crop,
            crop,
            "reading changes no crop"
        );
        editor.view.aspect
    };
    // Original is chosen (the default session), so each crop's aspect is locked as
    // read; with Free it would stay unlocked (`free_stays_unlocked_when_crop_reopens`).
    // The last photo's XPan crop does not carry over to an uncropped photo.
    editor.view.aspect = 65. / 24.;
    assert_eq!(open(&mut editor, [0., 0., 1., 1.]), -1.);
    // 300 × 111 is 65 x 24 to within rounding.
    let xpan = [0., 0.223, 1., 0.777];
    assert_eq!(open(&mut editor, xpan), 65. / 24.);
    let custom = open(&mut editor, [0., 0., 0.5, 1.]);
    assert!((custom - 0.75).abs() < 1e-6);
    assert_eq!(open(&mut editor, [0.1, 0.1, 0.9, 0.9]), -1.);
}

#[test]
fn crop_tool_stays_open_from_photo_to_photo() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            crop_aspect: "1x1".into(),
            crop_remember_aspect: true,
            ..Default::default()
        },
        None,
    );
    editor.core.module = Module::Develop;
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: 300,
        height: 200,
        pixels: vec![[0.1; 3]; 60000].into(),
        metadata: Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    // Another photo, opened while Crop is: the tool stays and reads it as if
    // opened on it.
    let next = |editor: &mut Editor, crop: [f32; 4]| {
        editor.open_raw("missing-crop-fixture.ARW".into(), None);
        assert!(editor.view.is(crate::app::develop::state::Tool::Crop));
        editor.core.document.set_image(image.clone());
        editor.core.document.edit.setup_mut().crop = crop;
        editor.ensure_aspect_read();
        editor.view.aspect
    };
    let crop = |editor: &Editor| editor.core.document.edit.recipe().crop;
    let steps = |editor: &Editor| editor.core.document.edit.history().steps().0.len();
    editor.core.document.set_image(image.clone());
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    // A cropped photo keeps its crop and shows its own aspect: 300 × 111 is
    // 65 x 24 to within rounding.
    let xpan = [0., 0.223, 1., 0.777];
    assert_eq!(next(&mut editor, xpan), 65. / 24.);
    assert_eq!(crop(&editor), xpan);
    assert!(!editor.core.document.edit.save_state().needs_save());
    // An uncropped photo shows its own aspect and stays uncropped, though 1 x 1 is
    // remembered for opening the tool: moving through photos edits none of them.
    let full = [0., 0., 1., 1.];
    let before = steps(&editor);
    assert_eq!(next(&mut editor, full), -1.);
    assert_eq!(crop(&editor), full);
    assert_eq!(steps(&editor), before);
    assert!(!editor.core.document.edit.save_state().needs_save());
    // The same photo loaded again (after a Sync's Undo, say) reads the edit it
    // loads: its own crop's aspect, and an uncropped one stays uncropped.
    let path = std::path::PathBuf::from("missing-crop-fixture.ARW");
    let reload = |editor: &mut Editor, crop: [f32; 4]| {
        editor.core.document.opened_at(path.clone());
        editor.open_raw(path.clone(), None);
        assert!(editor.view.is(crate::app::develop::state::Tool::Crop));
        editor.core.document.set_image(image.clone());
        editor.core.document.edit.setup_mut().crop = crop;
        editor.ensure_aspect_read();
        assert_eq!(editor.core.document.edit.recipe().crop, crop);
        assert_eq!(editor.core.document.edit.history().steps().0.len(), 0);
        assert!(!editor.core.document.edit.save_state().needs_save());
        editor.view.aspect
    };
    assert_eq!(reload(&mut editor, xpan), 65. / 24.);
    assert_eq!(reload(&mut editor, full), -1.);
    // Removing the photo closes it.
    editor.close_removed_document();
    assert!(editor.view.is(crate::app::develop::state::Tool::None));
}

#[test]
fn by_default_an_uncropped_photo_opens_at_its_own_aspect() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let session = dir.path().join("session.json");
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            crop_aspect: "4x5".into(),
            ..Default::default()
        },
        None,
    );
    editor.core.session.set_file(Some(session.clone()));
    editor.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 300,
        height: 200,
        pixels: vec![[0.1; 3]; 60000].into(),
        metadata: Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    let full = [0., 0., 1., 1.];
    let open = |editor: &mut Editor| {
        editor.view.set_tool(crate::app::develop::state::Tool::None);
        editor.core.document.edit.setup_mut().crop = full;
        editor.view.toggle(crate::app::develop::state::Tool::Crop);
        editor.ensure_aspect_read();
        editor.view.aspect
    };
    // 4 x 5 was chosen before, but Crop opens on an uncropped photo at Original, as
    // Lightroom's does, locked and uncropped, with nothing recorded.
    assert_eq!(open(&mut editor), -1.);
    assert_eq!(editor.core.document.edit.recipe().crop, full);
    assert_eq!(editor.core.document.edit.history().steps().0.len(), 0);
    assert!(!editor.core.document.edit.save_state().needs_save());
    // Choosing 4 x 5 from the menu still crops the photo at once.
    editor.choose_aspect(1.25);
    let c = editor.core.document.edit.recipe().crop;
    assert!(((c[2] - c[0]) * 300. / ((c[3] - c[1]) * 200.) - 1.25).abs() < 1e-3);
    // The preference is off unless turned on, and saved only when on.
    editor.save_session()?;
    let saved: crate::app::preferences::session::Session =
        serde_json::from_slice(&std::fs::read(&session)?)?;
    assert!(!saved.crop_remember_aspect);
    assert!(!String::from_utf8(std::fs::read(&session)?)?.contains("crop_remember_aspect"));
    Ok(())
}

#[test]
fn choosing_the_photos_own_aspect_leaves_an_uncropped_photo_alone() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    // 100 × 99: the photo's ratio over itself is not exactly 1 in f32.
    editor.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 100,
        height: 99,
        pixels: vec![[0.1; 3]; 9900].into(),
        metadata: Metadata {
            width: 100,
            height: 99,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    editor.ensure_aspect_read();
    let steps = editor.core.document.edit.history().steps().0.len();
    editor.choose_aspect(-1.);
    assert_eq!(editor.core.document.edit.recipe().crop, [0., 0., 1., 1.]);
    assert_eq!(editor.core.document.edit.history().steps().0.len(), steps);
}

#[test]
fn fitting_a_crop_dragged_to_its_smallest_keeps_it_valid() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 300,
        height: 200,
        pixels: vec![[0.1; 3]; 60000].into(),
        metadata: Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    editor.view.set_tool(crate::app::develop::state::Tool::Crop);
    editor.view.aspect = -1.;
    // A handle dragged to the smallest crop: 0.11 - 0.1 is just under 0.01 in f32,
    // though the crop is already at the photo's aspect.
    editor.change_edit(None, |r| r.crop = [0.1, 0.1, 0.1 + 0.01, 0.1 + 0.01]);
    editor.fit_aspect();
    editor.core.document.edit.recipe().validate().unwrap();
}

#[test]
fn the_chosen_aspect_is_its_own_edit_before_the_next_operation() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            crop_aspect: "1x1".into(),
            crop_remember_aspect: true,
            ..Default::default()
        },
        None,
    );
    editor.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 300,
        height: 200,
        pixels: vec![[0.1; 3]; 60000].into(),
        metadata: Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    editor
        .core
        .document
        .edit
        .change(None, |r| r.exposure = 1.25);
    editor.sync_command_revision();
    let revision = editor.core.automation.revision;
    let steps = editor.core.document.edit.history().steps().0.len();
    // A queued command opens Crop; the next command's frame (a Navigate, say, which
    // drops its frame with the photo) finds the photo uncropped.
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    editor.ensure_aspect_read();
    // The crop is already recorded and to be saved, and an Undo takes back the crop
    // rather than the edit before it.
    let c = editor.core.document.edit.recipe().crop;
    assert!(((c[2] - c[0]) * 300. / ((c[3] - c[1]) * 200.) - 1.).abs() < 1e-3);
    assert_eq!(
        editor.core.document.edit.history().steps().0.len(),
        steps + 1
    );
    assert!(editor.core.document.edit.save_state().needs_save());
    // Commands see the cropped settings as a revision of their own, before the
    // frame's command reads them.
    assert_eq!(editor.core.automation.revision, revision + 1);
    editor.sync_command_revision();
    assert_eq!(editor.core.automation.revision, revision + 1);
    assert!(editor.core.document.edit.undo());
    assert_eq!(editor.core.document.edit.recipe().crop, [0., 0., 1., 1.]);
    assert_eq!(editor.core.document.edit.recipe().exposure, 1.25);
}

#[test]
fn the_chosen_aspect_ends_a_held_slider_drag_first() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            crop_aspect: "1x1".into(),
            crop_remember_aspect: true,
            ..Default::default()
        },
        None,
    );
    editor.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 300,
        height: 200,
        pixels: vec![[0.1; 3]; 60000].into(),
        metadata: Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    // Exposure dragged to +1.25, the button still held as R opens Crop.
    editor.edit_gesture(
        crate::app::develop::gestures::id::INSPECTOR,
        crate::app::develop::gestures::HoldKind::Pointer,
        None,
        |r| r.exposure = 1.25,
    );
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    editor.ensure_aspect_read();
    editor.release_gesture(crate::app::develop::gestures::id::INSPECTOR);
    // The drag and the crop are a step each: Undo takes back the crop alone, then
    // the exposure.
    assert!(editor.core.document.edit.undo());
    assert_eq!(editor.core.document.edit.recipe().crop, [0., 0., 1., 1.]);
    assert_eq!(editor.core.document.edit.recipe().exposure, 1.25);
    assert!(editor.core.document.edit.undo());
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.);
}

#[test]
fn a_remembered_aspect_crops_uncropped_photos_as_the_tool_opens() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let session = dir.path().join("session.json");
    let ctx = egui::Context::default();
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: 300,
        height: 200,
        pixels: vec![[0.1; 3]; 60000].into(),
        metadata: Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    let new_editor = |s: crate::app::preferences::session::Session| {
        let mut editor = Editor::with_context(&ctx, None, s, None);
        editor.core.session.set_file(Some(session.clone()));
        editor.core.document.set_image(image.clone());
        editor
    };
    let open = |editor: &mut Editor, crop: [f32; 4]| {
        editor.view.set_tool(crate::app::develop::state::Tool::None);
        editor.core.document.edit.setup_mut().crop = crop;
        editor.view.toggle(crate::app::develop::state::Tool::Crop);
        editor.ensure_aspect_read();
        editor.view.aspect
    };
    let crop = |editor: &Editor| editor.core.document.edit.recipe().crop;
    // The crop's width over its height on the 300 × 200 photo.
    let ratio = |editor: &Editor| {
        let c = crop(editor);
        (c[2] - c[0]) * 300. / ((c[3] - c[1]) * 200.)
    };
    let steps = |editor: &Editor| editor.core.document.edit.history().steps().0.len();
    let mut editor = new_editor(crate::app::preferences::session::Session {
        crop_remember_aspect: true,
        ..Default::default()
    });
    let full = [0., 0., 1., 1.];
    // Until one is chosen an uncropped photo shows Original, and stays uncropped.
    let before = steps(&editor);
    assert_eq!(open(&mut editor, full), -1.);
    assert_eq!(crop(&editor), full);
    assert_eq!(steps(&editor), before);
    // 4 x 5 chosen from the menu constrains this photo's crop...
    editor.choose_aspect(1.25);
    assert!((ratio(&editor) - 1.25).abs() < 1e-3);
    // ...and the next uncropped photo takes it as the tool opens, as one undoable step.
    let before = steps(&editor);
    assert_eq!(open(&mut editor, full), 1.25);
    assert!((ratio(&editor) - 1.25).abs() < 1e-3);
    assert_eq!(steps(&editor), before + 1);
    assert!(editor.core.document.edit.undo());
    assert_eq!(crop(&editor), full);
    // Choosing it again from the menu crops that photo again.
    editor.choose_aspect(1.25);
    assert!((ratio(&editor) - 1.25).abs() < 1e-3);
    // A cropped photo keeps its crop and shows its own aspect, and does not replace
    // the choice.
    let xpan = [0., 0.223, 1., 0.777];
    assert_eq!(open(&mut editor, xpan), 65. / 24.);
    assert_eq!(crop(&editor), xpan);
    assert_eq!(open(&mut editor, full), 1.25);
    // Swapping a photo's crop to portrait leaves the choice following each photo.
    editor.swap_crop_orientation();
    assert_eq!(open(&mut editor, full), 1.25);
    assert!((ratio(&editor) - 1.25).abs() < 1e-3);
    // Free is a choice too, and leaves an uncropped photo uncropped.
    editor.choose_aspect(0.);
    assert_eq!(open(&mut editor, full), 0.);
    assert_eq!(crop(&editor), full);
    // The choice is kept in the session for the next launch.
    editor.choose_aspect(16. / 9.);
    let saved: crate::app::preferences::session::Session =
        serde_json::from_slice(&std::fs::read(&session)?)?;
    assert_eq!(saved.crop_aspect, "16x9");
    assert!(saved.crop_remember_aspect);
    let mut relaunched = new_editor(saved);
    assert_eq!(open(&mut relaunched, full), 16. / 9.);
    assert!((ratio(&relaunched) - 16. / 9.).abs() < 1e-3);
    // A name this version does not know reads as Original.
    let mut unknown = new_editor(crate::app::preferences::session::Session {
        crop_aspect: "golden".into(),
        ..Default::default()
    });
    assert_eq!(open(&mut unknown, full), -1.);
    Ok(())
}

#[test]
fn crop_keys_swap_and_cycle_the_overlay_but_not_while_typing() -> anyhow::Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    let session = d.path().join("session.json");
    e.core.session.set_file(Some(session.clone()));
    e.core.module = Module::Develop;
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 300,
        height: 200,
        pixels: vec![[0.1; 3]; 60000].into(),
        metadata: Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    let crop = [0.1, 0.2, 0.5, 0.6];
    e.core.document.edit.setup_mut().crop = crop;
    e.view.toggle(crate::app::develop::state::Tool::Crop);
    let ctx = e.context.clone();
    let press = |e: &mut Editor, key: egui::Key, shift: bool, typing: bool| {
        let modifiers = egui::Modifiers {
            shift,
            ..Default::default()
        };
        let mut text = String::new();
        // A text field takes focus in one frame and has it for the keys in the next.
        for events in [vec![], vec![true, false]] {
            let input = egui::RawInput {
                events: std::iter::once(egui::Event::ModifiersChanged(modifiers))
                    .chain(events.into_iter().map(|pressed| egui::Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed,
                        repeat: false,
                        modifiers,
                    }))
                    .collect(),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                if typing {
                    ui.text_edit_singleline(&mut text).request_focus();
                }
                e.metadata_shortcuts(&ctx);
                e.ensure_aspect_read();
                e.develop_shortcuts(&ctx);
                e.reconcile_view();
            });
            output.textures_delta.clear();
        }
    };
    // Typing an X or an O in a field changes nothing.
    press(&mut e, egui::Key::X, false, true);
    press(&mut e, egui::Key::O, false, true);
    assert_eq!(e.core.document.edit.recipe().crop, crop);
    assert_eq!(e.view.crop_guides, Default::default());
    // X swaps the 120 × 80 crop to 80 × 120 about its centre, and rejects nothing.
    press(&mut e, egui::Key::X, false, false);
    let c = e.core.document.edit.recipe().crop;
    assert!(
        ((c[2] - c[0]) * 300. - 80.).abs() < 1e-3 && ((c[3] - c[1]) * 200. - 120.).abs() < 1e-3,
        "{c:?}"
    );
    assert!(((c[0] + c[2]) / 2. - 0.3).abs() < 1e-6 && ((c[1] + c[3]) / 2. - 0.4).abs() < 1e-6);
    assert_eq!(
        e.core.library.as_ref().unwrap().photo(ids[0]).unwrap().flag,
        0
    );
    // O cycles the overlay and Shift+O turns it; both are kept in the session.
    use crate::app::develop::tools::crop_tool::Guide;
    press(&mut e, egui::Key::O, false, false);
    assert_eq!(e.view.crop_guides.guide(), Guide::Diagonal);
    press(&mut e, egui::Key::O, false, false);
    press(&mut e, egui::Key::O, true, false);
    assert_eq!(
        (e.view.crop_guides.guide(), e.view.crop_guides.orientation()),
        (Guide::Triangle, 1)
    );
    // Shift released before the frame is drawn: the press still had it.
    let shifted = egui::Modifiers {
        shift: true,
        ..Default::default()
    };
    let mut output = ctx.run_ui(
        egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(shifted),
                egui::Event::Key {
                    key: egui::Key::O,
                    physical_key: Some(egui::Key::O),
                    pressed: true,
                    repeat: false,
                    modifiers: shifted,
                },
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            ],
            ..Default::default()
        },
        |_| e.develop_shortcuts(&ctx),
    );
    output.textures_delta.clear();
    assert_eq!(
        (e.view.crop_guides.guide(), e.view.crop_guides.orientation()),
        (Guide::Triangle, 0)
    );
    press(&mut e, egui::Key::O, true, false);
    let saved: crate::app::preferences::session::Session =
        serde_json::from_slice(&std::fs::read(&session)?)?;
    assert_eq!(saved.crop_guides.guide, "triangle");
    assert_eq!(saved.crop_guides.orientation, 1);
    // Outside the Crop tool X rejects as before.
    e.view.set_tool(crate::app::develop::state::Tool::None);
    press(&mut e, egui::Key::X, false, false);
    assert_eq!(
        e.core.library.as_ref().unwrap().photo(ids[0]).unwrap().flag,
        -1
    );
    Ok(())
}

/// A 300 × 200 photo with a preview to draw, for crop drags on the viewport.
fn editor_for_crop_drags(ctx: &egui::Context, crop_aspect: &str) -> Editor {
    let mut editor = Editor::with_context(
        ctx,
        None,
        crate::app::preferences::session::Session {
            crop_aspect: crop_aspect.into(),
            ..Default::default()
        },
        None,
    );
    editor.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 300,
        height: 200,
        pixels: vec![[0.1; 3]; 60000].into(),
        metadata: Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    editor.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled([300, 200], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    editor
}

/// A frame of Develop's viewport given `events`, as the window draws it.
fn viewport_frame(ctx: &egui::Context, editor: &mut Editor, events: Vec<egui::Event>) {
    viewport_frame_with(ctx, editor, events, egui::Modifiers::NONE);
}

/// The pointer shows what a press on the crop takes: a corner's or a side's arrows
/// within reach of its handle, else a hand for the whole crop, closed while it is
/// dragged; held on a corner, the arrows stay however far the pointer goes. With
/// Cmd held it is the Straighten ruler's crosshair.
#[test]
fn the_pointer_shows_the_crops_handle_it_would_take() {
    use egui::CursorIcon;
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", [0.2, 0.2, 0.8, 0.8]);
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    let at = |x: f32, y: f32| rect.min + egui::vec2(x, y) * rect.size();
    let hover = |editor: &mut Editor, p: egui::Pos2, m: egui::Modifiers| {
        viewport_frame_with(&ctx, editor, vec![egui::Event::PointerMoved(p)], m)
    };
    let near = egui::vec2(6., 6.);
    let none = egui::Modifiers::NONE;
    for (p, cursor) in [
        (at(0.2, 0.2) + near, CursorIcon::ResizeNwSe),
        (at(0.8, 0.8) - near, CursorIcon::ResizeNwSe),
        (at(0.8, 0.2) + egui::vec2(-6., 6.), CursorIcon::ResizeNeSw),
        (at(0.2, 0.8) + egui::vec2(6., -6.), CursorIcon::ResizeNeSw),
        (
            at(0.2, 0.5) + egui::vec2(8., 0.),
            CursorIcon::ResizeHorizontal,
        ),
        (
            at(0.2, 0.5) + egui::vec2(-4., 0.),
            CursorIcon::ResizeHorizontal,
        ),
        (
            at(0.5, 0.8) + egui::vec2(0., -8.),
            CursorIcon::ResizeVertical,
        ),
        (
            at(0.5, 0.8) + egui::vec2(0., 4.),
            CursorIcon::ResizeVertical,
        ),
        (at(0.5, 0.5), CursorIcon::Grab),
    ] {
        assert_eq!(hover(&mut editor, p, none), cursor, "at {p:?}");
    }
    assert_eq!(
        hover(&mut editor, at(0.5, 0.5), egui::Modifiers::COMMAND),
        CursorIcon::Crosshair
    );
    // Held on the top-left corner and dragged to the middle of the crop.
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: none,
    };
    // From the press on, before the drag has started.
    let corner = at(0.2, 0.2);
    assert_eq!(
        viewport_frame_with(
            &ctx,
            &mut editor,
            vec![egui::Event::PointerMoved(corner), button(corner, true)],
            none,
        ),
        CursorIcon::ResizeNwSe
    );
    assert_eq!(
        hover(&mut editor, at(0.3, 0.3), none),
        CursorIcon::ResizeNwSe
    );
    assert_eq!(
        hover(&mut editor, at(0.45, 0.45), none),
        CursorIcon::ResizeNwSe
    );
    viewport_frame_with(&ctx, &mut editor, vec![button(at(0.45, 0.45), false)], none);
    // Held in the middle of the crop, now smaller, a closed hand.
    let (cx, cy) = crop_centre(editor.core.document.edit.recipe().crop);
    let middle = at(cx, cy);
    viewport_frame_with(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(middle), button(middle, true)],
        none,
    );
    assert_eq!(
        hover(&mut editor, middle + egui::vec2(20., 0.), none),
        CursorIcon::Grabbing
    );
    // Let go, an open hand again.
    assert_eq!(
        viewport_frame_with(
            &ctx,
            &mut editor,
            vec![button(middle + egui::vec2(20., 0.), false)],
            none,
        ),
        CursorIcon::Grab
    );
}

/// A frame of Develop's viewport given `events`, with `modifiers` held, and the
/// pointer it shows.
fn viewport_frame_with(
    ctx: &egui::Context,
    editor: &mut Editor,
    events: Vec<egui::Event>,
    modifiers: egui::Modifiers,
) -> egui::CursorIcon {
    let mut events = events;
    events.insert(0, egui::Event::ModifiersChanged(modifiers));
    editor.ensure_aspect_read();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::splat(400.),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            editor.viewport_ui(ui);
        },
    );
    output.textures_delta.clear();
    editor.reconcile_view();
    output.platform_output.cursor_icon
}

/// Drags the crop's `handle` (as the viewport numbers them: 5 is the right side, 7 the
/// bottom) by `by`, a fraction of the photo's width and height, with the pointer.
fn drag_crop_handle(ctx: &egui::Context, editor: &mut Editor, handle: usize, by: egui::Vec2) {
    let handle = match handle {
        5 => (1, 0),
        7 => (0, 1),
        _ => unreachable!("not used here"),
    };
    drag_crop(ctx, editor, handle, &[(by, egui::Modifiers::NONE)]);
}

/// Presses the crop's handle `(x, y)` (−1 left or top, 0 the middle, 1 right or bottom)
/// and moves the pointer through `path`, offsets from the press as fractions of the
/// photo's width and height, a frame each, with each one's modifiers held; then releases
/// it where it ends, with the last modifiers still held.
fn drag_crop(
    ctx: &egui::Context,
    editor: &mut Editor,
    (x, y): (i8, i8),
    path: &[(egui::Vec2, egui::Modifiers)],
) {
    // A frame first, so the photo's place on screen is known.
    viewport_frame(ctx, editor, vec![]);
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    let c = editor.core.document.edit.recipe().crop;
    let side = |s: i8, min: f32, max: f32| match s {
        -1 => min,
        1 => max,
        _ => (min + max) / 2.,
    };
    let from = egui::Pos2::new(
        rect.left() + side(x, c[0], c[2]) * rect.width(),
        rect.top() + side(y, c[1], c[3]) * rect.height(),
    );
    let first = path.first().map_or(egui::Modifiers::NONE, |p| p.1);
    let button = |pos, pressed, modifiers| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    viewport_frame_with(
        ctx,
        editor,
        vec![egui::Event::PointerMoved(from), button(from, true, first)],
        first,
    );
    // A few points first, as a hand moves: the drag starts by the handle it pressed.
    let to = from + path[0].0 * rect.size();
    let step = from + (to - from).normalized() * 8.;
    viewport_frame_with(ctx, editor, vec![egui::Event::PointerMoved(step)], first);
    let mut last = (from, first);
    for &(by, modifiers) in path {
        let to = from + by * rect.size();
        viewport_frame_with(ctx, editor, vec![egui::Event::PointerMoved(to)], modifiers);
        last = (to, modifiers);
    }
    viewport_frame_with(ctx, editor, vec![button(last.0, false, last.1)], last.1);
}

/// Closes and opens the Crop tool again, as R pressed twice does.
fn reopen_crop(ctx: &egui::Context, editor: &mut Editor) {
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    viewport_frame(ctx, editor, vec![]);
}

fn assert_near(a: f32, b: f32, what: &str) {
    assert!((a - b).abs() < 0.01, "{what}: {a} is not {b}");
}

#[test]
fn free_stays_unlocked_when_crop_reopens() {
    let ctx = egui::Context::default();
    let mut editor = editor_for_crop_drags(&ctx, "free");
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    // The right side dragged in: the crop is 225 × 200, a Custom ratio.
    drag_crop_handle(&ctx, &mut editor, 5, egui::vec2(-0.25, 0.));
    assert_near(editor.core.document.edit.recipe().crop[2], 0.75, "right");
    // Lightroom keeps its padlock open through R pressed twice (measured), so the
    // reopened tool still lets the next drag change the ratio.
    reopen_crop(&ctx, &mut editor);
    assert_eq!(editor.crop_constraint(), None);
    assert_near(
        editor.core.document.edit.recipe().crop[2],
        0.75,
        "right on reopening",
    );
    drag_crop_handle(&ctx, &mut editor, 7, egui::vec2(0., -0.2));
    let c = editor.core.document.edit.recipe().crop;
    assert_near(c[2] - c[0], 0.75, "width after the bottom is dragged");
    assert_near(c[3] - c[1], 0.8, "height after the bottom is dragged");
}

#[test]
fn a_chosen_ratio_still_locks_a_reopened_custom_crop() {
    let ctx = egui::Context::default();
    let mut editor = editor_for_crop_drags(&ctx, "4x5");
    editor.core.document.edit.setup_mut().crop = [0., 0., 0.75, 1.];
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    viewport_frame(&ctx, &mut editor, vec![]);
    // Locked, the photo's own Custom ratio is kept: 0.75 of the width over the
    // whole height, in the crop's 0–1 coordinates.
    let ratio = editor.crop_constraint().expect("locked");
    assert_near(ratio, 0.75, "the crop's ratio");
    drag_crop_handle(&ctx, &mut editor, 7, egui::vec2(0., -0.2));
    let c = editor.core.document.edit.recipe().crop;
    assert_near((c[2] - c[0]) / (c[3] - c[1]), 0.75, "ratio after the drag");
}

#[test]
fn free_drags_stay_free_while_crop_stays_open() {
    let ctx = egui::Context::default();
    let mut editor = editor_for_crop_drags(&ctx, "free");
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    drag_crop_handle(&ctx, &mut editor, 5, egui::vec2(-0.25, 0.));
    drag_crop_handle(&ctx, &mut editor, 7, egui::vec2(0., -0.2));
    drag_crop_handle(&ctx, &mut editor, 5, egui::vec2(-0.25, 0.));
    let c = editor.core.document.edit.recipe().crop;
    assert_near(c[2] - c[0], 0.5, "width");
    assert_near(c[3] - c[1], 0.8, "height");
    assert_eq!(editor.crop_constraint(), None);
}

#[test]
fn free_stays_unlocked_from_photo_to_photo_and_on_reload() {
    let ctx = egui::Context::default();
    let mut editor = editor_for_crop_drags(&ctx, "free");
    editor.core.module = Module::Develop;
    let image = editor.core.document.full().cloned().unwrap();
    let custom = [0., 0., 0.75, 1.];
    let full = [0., 0., 1., 1.];
    let path = std::path::PathBuf::from("missing-crop-fixture.ARW");
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    // Another photo with a Custom crop, then the same photo loaded again, cropped and
    // uncropped: each reads unlocked, and reading makes no edit.
    for (again, crop) in [(false, custom), (true, custom), (true, full)] {
        if again {
            editor.core.document.opened_at(path.clone());
        }
        editor.open_raw(path.clone(), None);
        assert!(editor.view.is(crate::app::develop::state::Tool::Crop));
        editor.core.document.set_image(image.clone());
        editor.core.document.edit.setup_mut().crop = crop;
        editor.ensure_aspect_read();
        assert_eq!(
            editor.crop_constraint(),
            None,
            "reloaded: {again}, {crop:?}"
        );
        assert_eq!(editor.core.document.edit.recipe().crop, crop);
        assert_eq!(editor.core.document.edit.history().steps().0.len(), 0);
        assert!(!editor.core.document.edit.save_state().needs_save());
    }
}

#[test]
fn free_stays_unlocked_after_a_relaunch() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let session = dir.path().join("session.json");
    let ctx = egui::Context::default();
    let mut editor = editor_for_crop_drags(&ctx, "1x1");
    editor.core.session.set_file(Some(session.clone()));
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    viewport_frame(&ctx, &mut editor, vec![]);
    editor.choose_aspect(0.);
    let saved: crate::app::preferences::session::Session =
        serde_json::from_slice(&std::fs::read(&session)?)?;
    let mut relaunched = editor_for_crop_drags(&ctx, &saved.crop_aspect);
    relaunched.core.document.edit.setup_mut().crop = [0., 0., 0.75, 1.];
    relaunched
        .view
        .toggle(crate::app::develop::state::Tool::Crop);
    viewport_frame(&ctx, &mut relaunched, vec![]);
    assert_eq!(relaunched.crop_constraint(), None);
    assert_eq!(
        relaunched.core.document.edit.recipe().crop,
        [0., 0., 0.75, 1.]
    );
    Ok(())
}

#[test]
fn a_and_the_padlock_lock_the_crop_at_its_ratio_and_unlock_it() {
    let ctx = egui::Context::default();
    let mut editor = editor_for_crop_drags(&ctx, "free");
    editor.core.document.edit.setup_mut().crop = [0., 0., 0.75, 1.];
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    viewport_frame(&ctx, &mut editor, vec![]);
    let steps = editor.core.document.edit.history().steps().0.len();
    let press_a = |editor: &mut Editor| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::A,
                    physical_key: Some(egui::Key::A),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |_| {
                editor.ensure_aspect_read();
                editor.develop_shortcuts(&ctx);
                editor.reconcile_view();
            },
        );
        output.textures_delta.clear();
    };
    // Locking a Custom crop keeps that ratio on this photo, with Original the choice
    // an uncropped photo opens with; the crop itself is not changed.
    press_a(&mut editor);
    assert_near(
        editor.crop_constraint().expect("locked"),
        0.75,
        "locked ratio",
    );
    assert_eq!(editor.view.chosen_aspect, -1.);
    assert_eq!(editor.core.document.edit.recipe().crop, [0., 0., 0.75, 1.]);
    assert_eq!(editor.core.document.edit.history().steps().0.len(), steps);
    drag_crop_handle(&ctx, &mut editor, 7, egui::vec2(0., -0.2));
    let c = editor.core.document.edit.recipe().crop;
    assert_near((c[2] - c[0]) / (c[3] - c[1]), 0.75, "ratio after the drag");
    // A again unlocks, as Free does.
    press_a(&mut editor);
    assert_eq!(editor.crop_constraint(), None);
    assert_eq!(editor.view.chosen_aspect, 0.);
    // A crop at a preset, either way round, locks to that preset as the menu would.
    // 150 × 200 is 3 x 4 turned (the photo is landscape).
    editor
        .core
        .document
        .edit
        .change(None, |r| r.crop = [0., 0., 0.5, 1.]);
    press_a(&mut editor);
    assert_eq!(editor.view.chosen_aspect, 4. / 3.);
    assert_eq!(editor.view.aspect, 3. / 4.);
}

const ALT: egui::Modifiers = egui::Modifiers::ALT;
const PLAIN: egui::Modifiers = egui::Modifiers::NONE;

/// A 300 × 200 photo cropped to `crop`, with the Crop tool open at `crop_aspect`.
fn editor_with_crop(ctx: &egui::Context, crop_aspect: &str, crop: [f32; 4]) -> Editor {
    let mut editor = editor_for_crop_drags(ctx, crop_aspect);
    editor.core.document.edit.setup_mut().crop = crop;
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    viewport_frame(ctx, &mut editor, vec![]);
    editor
}

fn crop_centre(c: [f32; 4]) -> (f32, f32) {
    ((c[0] + c[2]) / 2., (c[1] + c[3]) / 2.)
}

#[test]
fn alt_drags_resize_a_free_crop_about_its_centre_from_every_handle() {
    let ctx = egui::Context::default();
    for (x, y) in [
        (-1, -1),
        (1, -1),
        (1, 1),
        (-1, 1),
        (-1, 0),
        (1, 0),
        (0, -1),
        (0, 1),
    ] {
        let mut editor = editor_with_crop(&ctx, "free", [0.3, 0.3, 0.7, 0.7]);
        let out = egui::vec2(f32::from(x), f32::from(y)) * 0.1;
        drag_crop(&ctx, &mut editor, (x, y), &[(out, ALT)]);
        let c = editor.core.document.edit.recipe().crop;
        let what = format!("handle {x}, {y}: {c:?}");
        let (cx, cy) = crop_centre(c);
        assert_near(cx, 0.5, &what);
        assert_near(cy, 0.5, &what);
        assert_near(c[2] - c[0], if x == 0 { 0.4 } else { 0.6 }, &what);
        assert_near(c[3] - c[1], if y == 0 { 0.4 } else { 0.6 }, &what);
    }
}

#[test]
fn alt_drags_keep_a_locked_crops_ratio_and_centre() {
    let ctx = egui::Context::default();
    // Original locks the crop to the photo's own 3:2, which is 1:1 in 0–1 terms.
    for (x, y) in [(1, 1), (-1, 0), (0, 1)] {
        let mut editor = editor_with_crop(&ctx, "original", [0.3, 0.3, 0.7, 0.7]);
        let ratio = editor.crop_constraint().expect("locked");
        assert_near(ratio, 1., "Original in 0–1 terms");
        drag_crop(
            &ctx,
            &mut editor,
            (x, y),
            &[(egui::vec2(0.1, 0.1) * f32::from(x + y).signum(), ALT)],
        );
        let c = editor.core.document.edit.recipe().crop;
        let what = format!("handle {x}, {y}: {c:?}");
        let (cx, cy) = crop_centre(c);
        assert_near(cx, 0.5, &what);
        assert_near(cy, 0.5, &what);
        assert_near((c[2] - c[0]) / (c[3] - c[1]), 1., &what);
        assert!(c[2] - c[0] > 0.45, "{what}: grew");
    }
}

#[test]
fn alt_pressed_and_released_mid_drag_changes_how_the_rest_resizes() {
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", [0.2, 0.3, 0.6, 0.7]);
    let steps = editor.core.document.edit.history().steps().0.len();
    // The right side out by 0.1 alone; Alt pressed with the pointer still, which moves
    // nothing; out 0.05 more with Alt, which moves the left side too; Alt released and
    // out 0.05 more, the right side alone again.
    drag_crop(
        &ctx,
        &mut editor,
        (1, 0),
        &[
            (egui::vec2(0.1, 0.), PLAIN),
            (egui::vec2(0.1, 0.), ALT),
            (egui::vec2(0.15, 0.), ALT),
            (egui::vec2(0.15, 0.), PLAIN),
            (egui::vec2(0.2, 0.), PLAIN),
        ],
    );
    let c = editor.core.document.edit.recipe().crop;
    assert_near(c[0], 0.15, "left");
    assert_near(c[2], 0.8, "right");
    assert_eq!([c[1], c[3]], [0.3, 0.7], "top and bottom untouched");
    // One gesture, one History step, whatever the modifiers did meanwhile.
    assert_eq!(
        editor.core.document.edit.history().steps().0.len(),
        steps + 1
    );
    editor.undo();
    assert_eq!(
        editor.core.document.edit.recipe().crop,
        [0.2, 0.3, 0.6, 0.7]
    );
}

#[test]
fn an_alt_drag_stops_at_the_photos_edge_and_at_the_smallest_crop() {
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", [0.1, 0.3, 0.5, 0.7]);
    // Out past the left edge, then back in: the drag follows the pointer, not where it
    // stopped.
    drag_crop(
        &ctx,
        &mut editor,
        (1, 0),
        &[(egui::vec2(0.5, 0.), ALT), (egui::vec2(0.05, 0.), ALT)],
    );
    let c = editor.core.document.edit.recipe().crop;
    assert_near(c[0], 0.05, "left");
    assert_near(c[2], 0.55, "right");
    drag_crop(&ctx, &mut editor, (1, 0), &[(egui::vec2(0.5, 0.), ALT)]);
    let c = editor.core.document.edit.recipe().crop;
    assert_near(c[0], 0., "left at the edge");
    assert_near(c[2], 0.6, "right");
    // In across the centre: the smallest crop, still about it.
    drag_crop(&ctx, &mut editor, (-1, 0), &[(egui::vec2(0.8, 0.), ALT)]);
    let c = editor.core.document.edit.recipe().crop;
    assert_near(crop_centre(c).0, 0.3, "centre");
    editor.core.document.edit.recipe().validate().unwrap();
}

#[test]
fn a_quick_drag_takes_the_handle_it_was_pressed_on() {
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", [0.2, 0.2, 0.8, 0.8]);
    viewport_frame(&ctx, &mut editor, vec![]);
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    let from = egui::pos2(rect.left() + 0.8 * rect.width(), rect.center().y);
    // 40 points in the first frame of the drag, well past the handle's reach.
    let to = from - egui::vec2(40., 0.);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: PLAIN,
    };
    viewport_frame(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(from), button(from, true)],
    );
    viewport_frame(&ctx, &mut editor, vec![egui::Event::PointerMoved(to)]);
    viewport_frame(&ctx, &mut editor, vec![button(to, false)]);
    let c = editor.core.document.edit.recipe().crop;
    assert_near(c[0], 0.2, "left stays");
    assert!(c[2] < 0.75, "the right side moved in: {c:?}");
}

/// A locked crop's corner resizes it from the opposite corner, which stays where it is,
/// as in Lightroom. Fitting the dragged crop to its aspect about its centre moved the
/// opposite corner too, so the whole crop seemed to slide.
#[test]
fn a_locked_corner_drag_keeps_the_opposite_corner() {
    let ctx = egui::Context::default();
    for (x, y) in [(-1, -1), (1, -1), (1, 1), (-1, 1)] {
        let mut editor = editor_with_crop(&ctx, "original", [0.2, 0.2, 0.8, 0.8]);
        assert_near(
            editor.crop_constraint().expect("locked"),
            1.,
            "1:1 in 0–1 terms",
        );
        // Inwards, mostly across: the crop shrinks towards the opposite corner.
        let by = egui::vec2(-f32::from(x) * 0.2, -f32::from(y) * 0.05);
        drag_crop(&ctx, &mut editor, (x, y), &[(by, PLAIN)]);
        let c = editor.core.document.edit.recipe().crop;
        let what = format!("corner {x}, {y}: {c:?}");
        let opposite = (
            if x < 0 { c[2] } else { c[0] },
            if y < 0 { c[3] } else { c[1] },
        );
        let expected = (if x < 0 { 0.8 } else { 0.2 }, if y < 0 { 0.8 } else { 0.2 });
        assert_near(opposite.0, expected.0, &what);
        assert_near(opposite.1, expected.1, &what);
        assert_near((c[2] - c[0]) / (c[3] - c[1]), 1., &what);
        assert!(c[2] - c[0] < 0.55, "{what}: shrank");
    }
}

/// A locked crop grows from a side dragged outwards, the other dimension growing about
/// its middle, until it meets the photo's edge. The fit used to shrink it straight back.
#[test]
fn a_locked_side_dragged_out_grows_the_crop() {
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "original", [0.3, 0.3, 0.7, 0.7]);
    drag_crop(&ctx, &mut editor, (1, 0), &[(egui::vec2(0.1, 0.), PLAIN)]);
    let c = editor.core.document.edit.recipe().crop;
    assert_near(c[0], 0.3, "left stays");
    assert_near(c[2], 0.8, "right follows the pointer");
    assert_near(c[1], 0.25, "top");
    assert_near(c[3], 0.75, "bottom");
    // Far past the photo: the height stops it at the top and bottom edges.
    drag_crop(&ctx, &mut editor, (1, 0), &[(egui::vec2(0.9, 0.), PLAIN)]);
    let c = editor.core.document.edit.recipe().crop;
    assert_near(c[0], 0.3, "left still stays");
    assert_near(c[2] - c[0], c[3] - c[1], "ratio");
    assert!(c.iter().all(|v| (0. ..=1.).contains(v)), "{c:?}");
    assert_near(c[2], 1., "right at the edge");
    editor.core.document.edit.recipe().validate().unwrap();
}

/// Presses at `from` and moves the pointer through `path`, a frame each, then releases it
/// where it ends, with `modifiers` held throughout.
fn drag_pointer(
    ctx: &egui::Context,
    editor: &mut Editor,
    from: egui::Pos2,
    path: &[egui::Pos2],
    modifiers: egui::Modifiers,
) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    viewport_frame_with(
        ctx,
        editor,
        vec![egui::Event::PointerMoved(from), button(from, true)],
        modifiers,
    );
    let mut last = from;
    for &to in path {
        viewport_frame_with(ctx, editor, vec![egui::Event::PointerMoved(to)], modifiers);
        last = to;
    }
    viewport_frame_with(ctx, editor, vec![button(last, false)], modifiers);
}

/// Outside the crop, away from its handles and sides, the pointer is the turn's curved
/// arrow, which is drawn, so the system's is hidden; on the backdrop around the photo
/// too. Anywhere along a side, just inside or outside it, it is that side's arrows.
/// With Cmd held over the photo it is still the ruler's crosshair.
#[test]
fn the_pointer_turns_outside_the_crop_and_resizes_along_its_sides() {
    use egui::CursorIcon;
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", [0.2, 0.2, 0.8, 0.8]);
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    let at = |x: f32, y: f32| rect.min + egui::vec2(x, y) * rect.size();
    let hover = |editor: &mut Editor, p: egui::Pos2, m: egui::Modifiers| {
        viewport_frame_with(&ctx, editor, vec![egui::Event::PointerMoved(p)], m)
    };
    let none = egui::Modifiers::NONE;
    for (p, cursor) in [
        (at(0.05, 0.5), CursorIcon::None),
        (at(0.5, 0.05), CursorIcon::None),
        (at(0.95, 0.95), CursorIcon::None),
        (rect.center_top() - egui::vec2(0., 10.), CursorIcon::None),
        // Along the left side, far from its handle, just outside and inside it.
        (
            at(0.2, 0.3) - egui::vec2(2.5, 0.),
            CursorIcon::ResizeHorizontal,
        ),
        (at(0.2, 0.3) - egui::vec2(5., 0.), CursorIcon::None),
        (
            at(0.2, 0.7) + egui::vec2(5., 0.),
            CursorIcon::ResizeHorizontal,
        ),
        (
            at(0.35, 0.8) + egui::vec2(0., 2.5),
            CursorIcon::ResizeVertical,
        ),
        (at(0.35, 0.8) + egui::vec2(0., 5.), CursorIcon::None),
        (at(0.5, 0.5), CursorIcon::Grab),
    ] {
        assert_eq!(hover(&mut editor, p, none), cursor, "at {p:?}");
    }
    assert_eq!(
        hover(&mut editor, at(0.05, 0.5), egui::Modifiers::COMMAND),
        CursorIcon::Crosshair
    );
}

/// A drag outside the crop turns the photo by as much as the pointer goes round its
/// centre, clockwise for a positive Straighten, as one History step named by its
/// angle; the crop stays on the part of the photo it was on. Undo gives back both.
#[test]
fn a_drag_outside_the_crop_turns_the_photo_as_one_step() {
    let ctx = egui::Context::default();
    let start = [0.3, 0.3, 0.6, 0.6];
    let mut editor = editor_with_crop(&ctx, "free", start);
    let before = editor.core.document.edit.history().steps().1;
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    let centre = rect.center();
    // From level with the centre on the right, clockwise round by 10°, in steps.
    let r = rect.width() * 0.45;
    let point = |deg: f32| centre + egui::Vec2::angled(deg.to_radians()) * r;
    let path: Vec<egui::Pos2> = (1..=5).map(|i| point(2. * i as f32)).collect();
    drag_pointer(&ctx, &mut editor, point(0.), &path, egui::Modifiers::NONE);
    let recipe = editor.core.document.edit.recipe();
    assert_near(recipe.straighten, 10., "turned clockwise");
    let c = recipe.crop;
    assert!(c != start, "the crop followed the photo");
    let (steps, applied) = editor.core.document.edit.history().steps();
    assert_eq!(applied, before + 1, "one step");
    assert_eq!(
        (
            steps[applied - 1].name.as_str(),
            steps[applied - 1].value.as_str()
        ),
        ("Straighten", "+10.00")
    );
    assert!(editor.view.crop_turn.is_none(), "let go");
    editor.undo();
    assert_eq!(editor.core.document.edit.recipe().straighten, 0.);
    assert_eq!(editor.core.document.edit.recipe().crop, start);
}

/// Shift held on a free crop's corner keeps the ratio the crop had, as Lightroom does,
/// and the crop resizes from the opposite corner.
#[test]
fn a_shift_drag_keeps_a_free_crops_ratio() {
    let ctx = egui::Context::default();
    let start = [0.2, 0.2, 0.6, 0.4];
    let mut editor = editor_with_crop(&ctx, "free", start);
    assert_eq!(editor.crop_constraint(), None);
    drag_crop(
        &ctx,
        &mut editor,
        (1, 1),
        &[(egui::vec2(0.2, 0.), egui::Modifiers::SHIFT)],
    );
    let c = editor.core.document.edit.recipe().crop;
    assert_near((c[2] - c[0]) / (c[3] - c[1]), 2., &format!("{c:?}"));
    assert_eq!([c[0], c[1]], [0.2, 0.2]);
    assert!(c[2] > 0.65, "{c:?}: grew");
    // Without Shift the same drag widens it alone.
    let mut editor = editor_with_crop(&ctx, "free", start);
    drag_crop(
        &ctx,
        &mut editor,
        (1, 1),
        &[(egui::vec2(0.2, 0.), egui::Modifiers::NONE)],
    );
    let c = editor.core.document.edit.recipe().crop;
    assert_near(c[3] - c[1], 0.2, &format!("{c:?}"));
}

/// The Crop tool's overlay on a bright photo, to look at: the pointer outside the crop
/// (the turn's drawn arrow), on a side, and partway through a turn (the angle beside
/// the pointer and the grid). `RAWMAKASE_UI_SHOTS=<dir>` writes them.
#[test]
fn shots_of_the_crop_tool() {
    use eframe::egui::{Color32, Pos2, Vec2};
    let Some(dir) = std::env::var_os("RAWMAKASE_UI_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the shots folder");
    let size = Vec2::new(720., 480.);
    // The photo's place, set by the viewport's own layout once drawn.
    let shown = std::rc::Rc::new(std::cell::Cell::new(egui::Rect::NOTHING));
    let new_harness = || {
        let shown = shown.clone();
        egui_kittest::Harness::builder()
            .with_size(size)
            .with_pixels_per_point(2.)
            .wgpu()
            .build_ui_state(
                move |ui, editor: &mut Option<Editor>| {
                    let editor = editor.get_or_insert_with(|| {
                        crate::app::install_fonts(ui.ctx(), &fastframe_text::detect());
                        crate::app::ui::icons::install(ui.ctx());
                        let mut e = editor_for_crop_drags(ui.ctx(), "free");
                        e.core.module = crate::app::Module::Develop;
                        // A bright sky over darker ground, where a white frame alone is
                        // lost.
                        let (w, h) = (300, 200);
                        let pixels = (0..w * h)
                            .map(|i| {
                                let y = i / w;
                                if y < 120 {
                                    Color32::from_gray(235 - (y / 6) as u8)
                                } else {
                                    Color32::from_rgb(70, 85, 60)
                                }
                            })
                            .collect();
                        e.preview.texture = Some(
                            ui.ctx()
                                .load_texture(
                                    "photo",
                                    egui::ColorImage::new([w, h], pixels),
                                    egui::TextureOptions::LINEAR,
                                )
                                .into(),
                        );
                        e.core
                            .document
                            .edit
                            .change(None, |r| r.crop = [0.2, 0.15, 0.75, 0.8]);
                        e.view.set_tool(crate::app::develop::state::Tool::Crop);
                        e
                    });
                    editor.ensure_aspect_read();
                    editor.viewport_ui(ui);
                    editor.reconcile_view();
                    if let Some(r) = editor.view.shown_rect {
                        shown.set(r);
                    }
                },
                None,
            )
    };
    let save = |harness: &mut egui_kittest::Harness<'_, Option<Editor>>, name: &str| {
        let image = harness.render().expect("wgpu could not draw the shot");
        image
            .save(dir.join(format!("crop-{name}.png")))
            .expect("the shot");
    };
    let at = |x: f32, y: f32| {
        let r = shown.get();
        r.min + Vec2::new(x, y) * r.size()
    };
    for (name, x, y) in [("turn-pointer", 0.9, 0.3), ("side-pointer", 0.75, 0.55)] {
        let mut harness = new_harness();
        harness.run_steps(6);
        harness.hover_at(at(x, y));
        harness.run_steps(2);
        save(&mut harness, name);
    }
    // Held outside the crop and taken a little way round, clockwise.
    let mut harness = new_harness();
    harness.run_steps(6);
    let centre = shown.get().center();
    let r = shown.get().width() * 0.45;
    let point = |deg: f32| centre + Vec2::angled(deg.to_radians()) * r;
    let press = |pos: Pos2, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    harness.hover_at(point(-20.));
    harness.input_mut().events.push(press(point(-20.), true));
    harness.run_steps(1);
    for deg in [-18., -16., -15.] {
        harness.hover_at(point(deg));
        harness.run_steps(1);
    }
    save(&mut harness, "turning");
    // Uncropped photo in the full Develop window (with side panels), hovering in the
    // margin right outside the top-right corner to show the padding and turn cursor.
    let window_shown = std::rc::Rc::new(std::cell::Cell::new(egui::Rect::NOTHING));
    let window_shown_ref = window_shown.clone();
    let mut window = egui_kittest::Harness::builder()
        .with_size(Vec2::new(1200., 760.))
        .with_pixels_per_point(2.)
        .wgpu()
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let editor = editor.get_or_insert_with(|| {
                    crate::app::install_fonts(ui.ctx(), &fastframe_text::detect());
                    crate::app::ui::icons::install(ui.ctx());
                    let mut e = editor_for_crop_drags(ui.ctx(), "free");
                    e.core.module = crate::app::Module::Develop;
                    e.onboarding.visible = false;
                    let (w, h) = (300, 200);
                    let pixels = (0..w * h)
                        .map(|i| {
                            let y = i / w;
                            if y < 120 {
                                Color32::from_gray(235 - (y / 6) as u8)
                            } else {
                                Color32::from_rgb(70, 85, 60)
                            }
                        })
                        .collect();
                    e.preview.texture = Some(
                        ui.ctx()
                            .load_texture(
                                "photo",
                                egui::ColorImage::new([w, h], pixels),
                                egui::TextureOptions::LINEAR,
                            )
                            .into(),
                    );
                    e.core.document.edit.setup_mut().crop = [0., 0., 1., 1.];
                    e.view.set_tool(crate::app::develop::state::Tool::Crop);
                    e
                });
                editor.draw(ui);
                if let Some(r) = editor.view.shown_rect {
                    window_shown_ref.set(r);
                }
            },
            None,
        );
    window.run_steps(6);
    let r = window_shown.get();
    window.hover_at(r.right_top() + Vec2::new(12., -12.));
    window.run_steps(2);
    save(&mut window, "uncropped-corner-turn");
}

/// Closing the Crop tool partway through a turn or a resize (Esc while the button is
/// held) ends the gesture, so when Crop opens again no drag is held over from it,
/// which would keep the overlay showing as if dragged.
#[test]
fn closing_crop_mid_drag_leaves_no_drag_behind() {
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", [0.3, 0.3, 0.6, 0.6]);
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    let outside = rect.min + egui::vec2(0.9, 0.5) * rect.size();
    let button = |pos| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    };
    viewport_frame(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(outside), button(outside)],
    );
    viewport_frame(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(outside + egui::vec2(0., 30.))],
    );
    assert!(editor.view.crop_turn.is_some(), "turning");
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    assert!(editor.view.crop_turn.is_none() && editor.view.crop_drag.is_none());
    editor.view.crop_drag = Some(crate::app::develop::tools::crop_drag::CropDrag::new(
        [0.3, 0.3, 0.6, 0.6],
        None,
        false,
        false,
    ));
    editor.view.set_tool(crate::app::develop::state::Tool::None);
    assert!(editor.view.crop_drag.is_none());
}

/// Double-clicks `at` on the viewport, with `modifiers` held.
fn double_click(
    ctx: &egui::Context,
    editor: &mut Editor,
    at: egui::Pos2,
    modifiers: egui::Modifiers,
) {
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    viewport_frame_with(
        ctx,
        editor,
        vec![egui::Event::PointerMoved(at), button(true)],
        modifiers,
    );
    viewport_frame_with(ctx, editor, vec![button(false)], modifiers);
    viewport_frame_with(ctx, editor, vec![button(true)], modifiers);
    viewport_frame_with(ctx, editor, vec![button(false)], modifiers);
}

/// As in Lightroom, a double-click inside the crop applies it, as Enter does: the tool
/// closes and the crop stays where it was, with nothing added to History.
#[test]
fn a_double_click_inside_the_crop_applies_it() {
    let ctx = egui::Context::default();
    let crop = [0.2, 0.2, 0.8, 0.8];
    let mut editor = editor_with_crop(&ctx, "free", crop);
    let steps = editor.core.document.edit.history().steps().0.len();
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    double_click(&ctx, &mut editor, rect.center(), PLAIN);
    assert_eq!(
        editor.view.tool(),
        crate::app::develop::state::Tool::None,
        "the double-click applied the crop"
    );
    assert_eq!(editor.core.document.edit.recipe().crop, crop);
    assert_eq!(editor.core.document.edit.history().steps().0.len(), steps);
    // Both clicks in one frame, as a busy frame brings them: egui says the photo was
    // clicked, not by which release, so nothing is applied; double-click again.
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", crop);
    let button = |pressed| egui::Event::PointerButton {
        pos: rect.center(),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: PLAIN,
    };
    viewport_frame(
        &ctx,
        &mut editor,
        vec![
            egui::Event::PointerMoved(rect.center()),
            button(true),
            button(false),
            button(true),
            button(false),
        ],
    );
    assert_eq!(
        editor.view.tool(),
        crate::app::develop::state::Tool::Crop,
        "a double-click in one frame"
    );
}

/// Only the inside of the crop applies it. A double-click on a handle, along a side,
/// outside the crop where a drag turns the photo, on the backdrop, or with Cmd held
/// for the Straighten ruler leaves the tool open; so does a single click inside.
#[test]
fn a_double_click_elsewhere_leaves_the_crop_tool_open() {
    let crop = [0.2, 0.2, 0.8, 0.8];
    // Each case on a context of its own, so no click carries over into the next.
    let rect = editor_with_crop(&egui::Context::default(), "free", crop)
        .view
        .shown_rect
        .expect("the photo is drawn");
    let at = |x: f32, y: f32| rect.min + egui::vec2(x, y) * rect.size();
    for (p, modifiers, what) in [
        (at(0.8, 0.8), PLAIN, "a corner handle"),
        (at(0.8, 0.5), PLAIN, "the right side's handle"),
        (at(0.2, 0.35), PLAIN, "along the left side"),
        (at(0.05, 0.5), PLAIN, "outside the crop"),
        (
            rect.center_top() - egui::vec2(0., 10.),
            PLAIN,
            "the backdrop",
        ),
        (rect.center(), egui::Modifiers::COMMAND, "Cmd for the ruler"),
    ] {
        let ctx = egui::Context::default();
        let mut editor = editor_with_crop(&ctx, "free", crop);
        double_click(&ctx, &mut editor, p, modifiers);
        assert_eq!(
            editor.view.tool(),
            crate::app::develop::state::Tool::Crop,
            "{what}"
        );
    }
    // Both clicks outside the crop, with the pointer inside it by the end of the frame
    // of the second release: where the button was let go counts (Codex review).
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", crop);
    let outside = at(0.05, 0.5);
    let button = |pressed| egui::Event::PointerButton {
        pos: outside,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: PLAIN,
    };
    viewport_frame(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(outside), button(true)],
    );
    viewport_frame(&ctx, &mut editor, vec![button(false)]);
    viewport_frame(&ctx, &mut editor, vec![button(true)]);
    viewport_frame(
        &ctx,
        &mut editor,
        vec![button(false), egui::Event::PointerMoved(rect.center())],
    );
    assert_eq!(
        editor.view.tool(),
        crate::app::develop::state::Tool::Crop,
        "released outside, then moved in"
    );
    // A right-click then one left-click inside: egui counts them as a double-click
    // (Codex review); only the primary button's count.
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", crop);
    let click = |button, pressed| egui::Event::PointerButton {
        pos: rect.center(),
        button,
        pressed,
        modifiers: PLAIN,
    };
    let (right, left) = (egui::PointerButton::Secondary, egui::PointerButton::Primary);
    viewport_frame(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(rect.center()), click(right, true)],
    );
    viewport_frame(&ctx, &mut editor, vec![click(right, false)]);
    viewport_frame(&ctx, &mut editor, vec![click(left, true)]);
    viewport_frame(&ctx, &mut editor, vec![click(left, false)]);
    assert_eq!(
        editor.view.tool(),
        crate::app::develop::state::Tool::Crop,
        "a right-click, then a left-click"
    );
    // A right-click between two left-clicks parts them.
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", crop);
    viewport_frame(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(rect.center()), click(left, true)],
    );
    for event in [
        click(left, false),
        click(right, true),
        click(right, false),
        click(left, true),
        click(left, false),
    ] {
        viewport_frame(&ctx, &mut editor, vec![event]);
    }
    assert_eq!(
        editor.view.tool(),
        crate::app::develop::state::Tool::Crop,
        "a left-click, a right-click, then a left-click"
    );
    // The release of a press spent by a dropped mask shape is no first click.
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", crop);
    viewport_frame(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(rect.center()), click(left, true)],
    );
    editor.view.masking.spent.spend_held();
    for event in [click(left, false), click(left, true), click(left, false)] {
        viewport_frame(&ctx, &mut editor, vec![event]);
    }
    assert_eq!(
        editor.view.tool(),
        crate::app::develop::state::Tool::Crop,
        "a spent release, then a click"
    );
    // A left-click, then a right-click and a left-click in one frame (Codex review).
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", crop);
    viewport_frame(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(rect.center()), click(left, true)],
    );
    viewport_frame(&ctx, &mut editor, vec![click(left, false)]);
    viewport_frame(
        &ctx,
        &mut editor,
        vec![
            click(right, true),
            click(right, false),
            click(left, true),
            click(left, false),
        ],
    );
    assert_eq!(
        editor.view.tool(),
        crate::app::develop::state::Tool::Crop,
        "a right-click between two left-clicks in one frame"
    );
    // A drag that comes back where it began, its release batched with one click: the
    // drag's release is no first click (Codex review).
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", crop);
    viewport_frame(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(rect.center()), click(left, true)],
    );
    for to in [rect.center() + egui::vec2(20., 0.), rect.center()] {
        viewport_frame(&ctx, &mut editor, vec![egui::Event::PointerMoved(to)]);
    }
    viewport_frame(
        &ctx,
        &mut editor,
        vec![click(left, false), click(left, true), click(left, false)],
    );
    assert_eq!(
        editor.view.tool(),
        crate::app::develop::state::Tool::Crop,
        "a drag's release, then one click, in one frame"
    );
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", crop);
    let button = |pressed| egui::Event::PointerButton {
        pos: rect.center(),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: PLAIN,
    };
    viewport_frame(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(rect.center()), button(true)],
    );
    viewport_frame(&ctx, &mut editor, vec![button(false)]);
    assert_eq!(
        editor.view.tool(),
        crate::app::develop::state::Tool::Crop,
        "a single click"
    );
}

/// On a locked crop Shift does nothing: pressed partway through a drag, the crop ends
/// where the same drag without it leaves it (Codex review: it started a new part of
/// the drag and lost that frame's movement).
#[test]
fn shift_mid_drag_leaves_a_locked_crop_alone() {
    let ctx = egui::Context::default();
    let none = egui::Modifiers::NONE;
    let shift = egui::Modifiers::SHIFT;
    let mut crops = Vec::new();
    for second in [none, shift] {
        let mut editor = editor_with_crop(&ctx, "original", [0.2, 0.2, 0.6, 0.6]);
        assert!(editor.crop_constraint().is_some(), "locked");
        drag_crop(
            &ctx,
            &mut editor,
            (1, 0),
            &[
                (egui::vec2(0.05, 0.), none),
                (egui::vec2(0.1, 0.), second),
                (egui::vec2(0.15, 0.), second),
            ],
        );
        crops.push(editor.core.document.edit.recipe().crop);
    }
    assert_eq!(crops[0], crops[1]);
}

/// The corners of the meshes drawn with `texture` in a frame of the viewport.
fn texture_corners(
    ctx: &egui::Context,
    editor: &mut Editor,
    texture: egui::TextureId,
) -> Vec<Vec<egui::Pos2>> {
    editor.ensure_aspect_read();
    let output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::splat(400.),
            )),
            ..Default::default()
        },
        |ui| {
            editor.viewport_ui(ui);
        },
    );
    editor.reconcile_view();
    let mut output = output;
    output.textures_delta.clear();
    output
        .shapes
        .into_iter()
        .filter_map(|s| match s.shape {
            egui::Shape::Mesh(m) if m.texture_id == texture => {
                Some(m.vertices.iter().map(|v| v.pos).collect())
            }
            _ => None,
        })
        .collect()
}

/// While the photo is turned in the Crop tool, the last render, made at another angle,
/// is drawn turned to the new one until the render for it lands, so the photo follows
/// the pointer smoothly instead of jumping from render to render. Once a render at the
/// angle shown lands it is drawn upright, filling the frame.
#[test]
fn a_render_at_another_angle_is_drawn_turned_until_the_next_lands() {
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", [0.2, 0.2, 0.8, 0.8]);
    let texture = editor.preview.texture.as_ref().expect("a render").id();
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    editor.preview.crop = Some([0., 0., 1., 1.]);
    editor.preview.straighten = Some(0.);
    editor
        .core
        .document
        .edit
        .change(None, |r| r.straighten = 10.);
    // Rendered as the photo is turned and flipped now, as renders record.
    editor
        .preview
        .texture
        .as_mut()
        .expect("a render")
        .orientation = Some(crate::app::develop::state::Orientation::of(
        editor.core.document.edit.recipe(),
    ));
    let meshes = texture_corners(&ctx, &mut editor, texture);
    assert_eq!(meshes.len(), 1, "{meshes:?}");
    let [top_left, top_right] = [meshes[0][0], meshes[0][1]];
    // Turned clockwise: its top edge runs down to the right. Enlarged by the turn, it
    // reaches past the frame's top-left corner.
    assert!(top_right.y > top_left.y + 10., "{:?}", meshes[0]);
    assert!(
        top_left.x < rect.left() && top_left.y < rect.top(),
        "{top_left:?} {rect:?}"
    );
    // At the angle rendered: upright over the frame.
    editor.preview.straighten = Some(10.);
    let meshes = texture_corners(&ctx, &mut editor, texture);
    // Where the photo is now: the turn changes its size, and with it, on whole
    // pixels, its place.
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    assert!(
        meshes[0][0].distance(rect.left_top()) < 0.5,
        "{:?}",
        meshes[0]
    );
    // Outside the Crop tool the render is cropped, and drawn as it is.
    editor.preview.straighten = Some(0.);
    editor.view.set_tool(crate::app::develop::state::Tool::None);
    let meshes = texture_corners(&ctx, &mut editor, texture);
    assert!(
        meshes.iter().all(|m| m[0].x <= m[1].x && m[0].y == m[1].y),
        "{meshes:?}"
    );
}

/// A render waiting on a flip is not drawn turned: Flip turns Straighten the other way,
/// and the old render is of the photo unflipped, so turning it would show a turn that
/// never happened (Codex review). Nor does a 100% region, rendered at the old angle,
/// cover the render drawn turned (Codex review: below Fit, Crop keeps a region).
#[test]
fn only_a_render_of_the_photo_as_shown_is_drawn_turned_and_alone() {
    use crate::app::develop::state::{Orientation, TextureMode};
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", [0.2, 0.2, 0.8, 0.8]);
    let texture = editor.preview.texture.as_ref().expect("a render").id();
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    editor.preview.crop = Some([0., 0., 1., 1.]);
    editor.preview.straighten = Some(30.);
    editor
        .core
        .document
        .edit
        .change(None, |r| r.straighten = -30.);
    let flipped = |flip_x| Orientation {
        turns: 0,
        flip_x,
        flip_y: false,
    };
    // Rendered unflipped; the photo is now flipped.
    editor.core.document.edit.change(None, |r| r.flip_x = true);
    editor
        .preview
        .texture
        .as_mut()
        .expect("a render")
        .orientation = Some(flipped(false));
    let meshes = texture_corners(&ctx, &mut editor, texture);
    assert!(
        meshes[0][0].distance(rect.left_top()) < 0.5,
        "{:?}",
        meshes[0]
    );
    // Rendered flipped, at another angle: drawn turned, and the region over it is not.
    editor
        .preview
        .texture
        .as_mut()
        .expect("a render")
        .orientation = Some(flipped(true));
    let region: crate::app::develop::state::Picture = ctx
        .load_texture(
            "region",
            egui::ColorImage::filled([300, 200], egui::Color32::RED),
            egui::TextureOptions::LINEAR,
        )
        .into();
    let region_id = region.id();
    editor.preview.region = Some(region);
    editor.preview.mode = TextureMode::Region([0, 0, 300, 200]);
    editor.preview.region_frame = [300, 200];
    editor.preview.region_straighten = Some(30.);
    assert!(texture_corners(&ctx, &mut editor, region_id).is_empty());
    let meshes = texture_corners(&ctx, &mut editor, texture);
    assert!(
        meshes[0][0].distance(rect.left_top()) > 5.,
        "{:?}",
        meshes[0]
    );
    // A region rendered at the angle shown lands, and shows, though the whole render
    // below Fit is not rendered again (Codex review).
    editor.preview.region_straighten = Some(-30.);
    assert_eq!(texture_corners(&ctx, &mut editor, region_id).len(), 1);
    // Turning back to the whole render's own angle still hides the stale region rendered
    // at -30° until a region at +30° lands.
    editor
        .core
        .document
        .edit
        .change(None, |r| r.straighten = 30.);
    assert!(
        texture_corners(&ctx, &mut editor, region_id).is_empty(),
        "stale region at -30° must not cover the whole render already at +30°"
    );
    editor.preview.region_straighten = Some(30.);
    assert_eq!(texture_corners(&ctx, &mut editor, region_id).len(), 1);
}

/// Pressing Cmd partway through a turn drag keeps the turn cursor instead of switching to
/// the Straighten ruler's crosshair while still turning; with the ruler armed from the
/// panel, hovering or dragging on the backdrop does not show the turn cursor or turn the
/// photo.
#[test]
fn cmd_mid_turn_and_armed_ruler_on_backdrop_stay_consistent() {
    use crate::app::develop::tools::crop_tool::Ruler;
    use egui::CursorIcon;
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", [0.3, 0.3, 0.7, 0.7]);
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    let start = rect.min + egui::vec2(0.9, 0.5) * rect.size();
    let press = egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    };
    viewport_frame_with(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(start), press],
        egui::Modifiers::NONE,
    );
    let step1 = start + egui::vec2(0., 20.);
    let cursor = viewport_frame_with(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(step1)],
        egui::Modifiers::NONE,
    );
    assert_eq!(cursor, CursorIcon::None, "turning");
    assert!(editor.view.crop_turn.is_some());
    // Pressing Cmd mid-turn must keep the turn cursor rather than showing Crosshair.
    let step2 = step1 + egui::vec2(0., 20.);
    let cursor = viewport_frame_with(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(step2)],
        egui::Modifiers::COMMAND,
    );
    assert_eq!(cursor, CursorIcon::None, "still turning with Cmd held");
    assert!(editor.view.crop_turn.is_some());
    viewport_frame_with(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerButton {
            pos: step2,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
        egui::Modifiers::NONE,
    );
    // With the Straighten ruler armed from the panel, the backdrop around the photo does
    // not show the turn cursor or start turning the photo.
    let angle_before = editor.core.document.edit.recipe().straighten;
    editor.view.ruler = Ruler::Armed;
    let backdrop = rect.center_top() - egui::vec2(0., 15.);
    let cursor = viewport_frame_with(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(backdrop)],
        egui::Modifiers::NONE,
    );
    assert_ne!(cursor, CursorIcon::None, "no turn cursor while ruler armed");
    drag_pointer(
        &ctx,
        &mut editor,
        backdrop,
        &[backdrop + egui::vec2(30., 0.)],
        egui::Modifiers::NONE,
    );
    assert_eq!(editor.core.document.edit.recipe().straighten, angle_before);
}

/// The drawn turn cursor stays visible when a turn drag leaves the viewport, and passes
/// through the pointer even when hovering right on the photo's centre (with an off-centre
/// crop).
#[test]
fn turn_cursor_draws_unclipped_outside_viewport_and_on_pivot() {
    fn collect_arcs(
        shape: &egui::Shape,
        clip: egui::Rect,
        out: &mut Vec<(egui::Pos2, egui::Rect)>,
    ) {
        match shape {
            egui::Shape::Path(p) if p.points.len() == 17 => out.push((p.points[8], clip)),
            egui::Shape::Vec(list) => {
                for s in list {
                    collect_arcs(s, clip, out);
                }
            }
            _ => {}
        }
    }
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", [0., 0., 0.4, 0.4]);
    let run = |editor: &mut Editor, events: Vec<egui::Event>| {
        editor.ensure_aspect_read();
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(600., 400.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                // Viewport occupies only the left 400×400, leaving room beside it like an
                // inspector panel.
                ui.allocate_ui(egui::Vec2::splat(400.), |ui| {
                    editor.viewport_ui(ui);
                });
            },
        );
        editor.reconcile_view();
        let mut output = output;
        output.textures_delta.clear();
        output
    };
    // Warm up once at the 600×400 layout so `shown_rect` reflects this viewport.
    run(&mut editor, vec![]);
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    let pivot = rect.center();
    // Hovering right on the pivot: the arc's midpoint sits at the pointer, not 13 pt off.
    let output = run(&mut editor, vec![egui::Event::PointerMoved(pivot)]);
    let mut arcs = Vec::new();
    for s in &output.shapes {
        collect_arcs(&s.shape, s.clip_rect, &mut arcs);
    }
    assert!(!arcs.is_empty(), "turn cursor arc drawn at pivot");
    assert!(
        arcs.iter().all(|(m, _)| m.distance(pivot) < 0.5),
        "expected arc midpoint at {pivot:?}, got {arcs:?}"
    );
    // Dragging a turn outside the viewport's right edge (into the 400..600 area): the
    // drawn turn cursor's clip rect must still cover the pointer.
    let start = rect.min + egui::vec2(0.9, 0.5) * rect.size();
    run(
        &mut editor,
        vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    let outside = egui::Pos2::new(450., start.y + 30.);
    let output = run(&mut editor, vec![egui::Event::PointerMoved(outside)]);
    assert_eq!(output.platform_output.cursor_icon, egui::CursorIcon::None);
    let mut arcs = Vec::new();
    for s in &output.shapes {
        collect_arcs(&s.shape, s.clip_rect, &mut arcs);
    }
    let visible_outside = arcs
        .iter()
        .any(|(mid, clip)| mid.distance(outside) < 0.5 && clip.contains(outside));
    assert!(
        visible_outside,
        "turn cursor must not be clipped out while dragging past the viewport edge: {arcs:?}"
    );
}

/// Leaving a photo clears the cached Straighten angles on `PreviewState`.
#[test]
fn clear_document_resets_preview_straighten_angles() {
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", [0.2, 0.2, 0.8, 0.8]);
    editor.preview.straighten = Some(12.);
    editor.preview.region_straighten = Some(12.);
    editor.preview.clear_document();
    assert_eq!(editor.preview.straighten, None);
    assert_eq!(editor.preview.region_straighten, None);
}

#[test]
fn remembered_aspect_before_change_edit_records_crop_first_without_frame_or_tick() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            crop_aspect: "1x1".into(),
            crop_remember_aspect: true,
            ..Default::default()
        },
        None,
    );
    editor.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 300,
        height: 200,
        pixels: vec![[0.1; 3]; 60000].into(),
        metadata: Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    // Open Crop, then run `change_edit` with no edit frame and no `tick`.
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    editor.change_edit(
        Some(crate::app::history::Step::new("Exposure", "+0.75")),
        |r| r.exposure = 0.75,
    );

    let (steps, applied) = editor.core.document.edit.history().steps();
    assert_eq!(applied, 2, "expected crop step first, then exposure step");
    assert_eq!(steps[0].name, "Crop");
    assert_eq!(steps[1].name, "Exposure");
    let c = editor.core.document.edit.recipe().crop;
    assert!(((c[2] - c[0]) * 300. / ((c[3] - c[1]) * 200.) - 1.).abs() < 1e-3);
    // Undoing once reverts exposure while keeping the crop step; undoing again reverts crop.
    assert!(editor.core.document.edit.undo());
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.);
    assert_eq!(editor.core.document.edit.recipe().crop, c);
    assert!(editor.core.document.edit.undo());
    assert_eq!(editor.core.document.edit.recipe().crop, [0., 0., 1., 1.]);
}

#[test]
fn remembered_aspect_ignored_by_state_request_and_refused_command() {
    use crate::app::shell::commands::{Command, Operation, Param, Target};
    use crate::model::params::ParameterId;

    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            crop_aspect: "1x1".into(),
            crop_remember_aspect: true,
            ..Default::default()
        },
        None,
    );
    editor.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 300,
        height: 200,
        pixels: vec![[0.1; 3]; 60000].into(),
        metadata: Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    editor.view.toggle(crate::app::develop::state::Tool::Crop);

    // Read-only `state` request records nothing.
    editor
        .execute_command(Command::new(Operation::State), &ctx)
        .unwrap();
    assert_eq!(editor.core.document.edit.recipe().crop, [0., 0., 1., 1.]);
    assert_eq!(editor.core.document.edit.history().steps().0.len(), 0);
    assert!(!editor.core.document.edit.save_state().needs_save());

    // Refused command (stale target generation) records nothing.
    let mut refused = Command::new(Operation::Set(Param::Setting(ParameterId::Exposure), 0.5));
    refused.target = Target {
        generation: Some(editor.core.document.load_id() + 99),
        ..Default::default()
    };
    assert!(editor.execute_command(refused, &ctx).is_err());
    assert_eq!(editor.core.document.edit.recipe().crop, [0., 0., 1., 1.]);
    assert_eq!(editor.core.document.edit.history().steps().0.len(), 0);
    assert!(!editor.core.document.edit.save_state().needs_save());
}

#[test]
fn browsing_with_crop_open_through_tick_never_crops_uncropped_photos() {
    use crate::app::shell::host::HostState;
    use std::time::Instant;

    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            crop_aspect: "1x1".into(),
            crop_remember_aspect: true,
            ..Default::default()
        },
        None,
    );
    let image = Arc::new(CameraImage {
        recovered: Default::default(),
        width: 300,
        height: 200,
        pixels: vec![[0.1; 3]; 60000].into(),
        metadata: Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    let full = [0., 0., 1., 1.];
    let now = Instant::now();

    // Opening Crop fresh on an uncropped photo and running a visible tick applies 1x1.
    editor.core.document.set_image(Arc::clone(&image));
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    editor.tick(HostState::visible_at(now));
    let c = editor.core.document.edit.recipe().crop;
    assert!(((c[2] - c[0]) * 300. / ((c[3] - c[1]) * 200.) - 1.).abs() < 1e-3);
    assert_eq!(editor.core.document.edit.history().steps().0.len(), 1);

    // Moving to another uncropped photo while Crop stays open carries the tool and
    // must NOT crop or record any step during `tick`.
    editor.open_raw("missing-crop-fixture.ARW".into(), None);
    assert!(editor.view.is(crate::app::develop::state::Tool::Crop));
    editor.core.document.set_image(image);
    editor.core.document.edit.setup_mut().crop = full;
    editor.tick(HostState::visible_at(now));
    assert_eq!(editor.view.aspect, -1.);
    assert_eq!(editor.core.document.edit.recipe().crop, full);
    assert_eq!(editor.core.document.edit.history().steps().0.len(), 0);
    assert!(!editor.core.document.edit.save_state().needs_save());
}

#[test]
fn remembered_aspect_survives_auto_whole_recipe_change_edit() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            crop_aspect: "1x1".into(),
            crop_remember_aspect: true,
            ..Default::default()
        },
        None,
    );
    editor.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: 300,
        height: 200,
        pixels: vec![[0.1; 3]; 60000].into(),
        metadata: Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));
    // Open Crop, then deliver an Auto Settings whole-recipe result before any
    // frame or visible tick runs.
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    let mut auto = editor.core.document.edit.recipe().clone();
    auto.exposure = 0.8;
    editor.auto_ready(
        crate::app::worker::AutoKind::Settings,
        Ok(Box::new(auto)),
        false,
    );

    let (steps, applied) = editor.core.document.edit.history().steps();
    assert_eq!(applied, 2, "expected Crop first, then Auto Settings");
    assert_eq!(steps[0].name, "Crop");
    assert_eq!(steps[1].name, "Auto Settings");
    let c = editor.core.document.edit.recipe().crop;
    assert!(
        ((c[2] - c[0]) * 300. / ((c[3] - c[1]) * 200.) - 1.).abs() < 1e-3,
        "remembered 1x1 crop must survive Auto's whole-recipe write: {c:?}"
    );
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.8);
}

/// A frame of a strip that takes drags, 60 points wide, beside Develop's viewport.
fn strip_and_viewport_frame(ctx: &egui::Context, editor: &mut Editor, events: Vec<egui::Event>) {
    editor.ensure_aspect_read();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::splat(400.),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            ui.horizontal(|ui| {
                ui.allocate_exact_size(egui::vec2(60., 400.), egui::Sense::click_and_drag());
                editor.viewport_ui(ui);
            });
        },
    );
    output.textures_delta.clear();
    editor.reconcile_view();
}

/// A drag from another widget let go over the crop, batched with a press inside it:
/// egui gives the photo that press a frame late, and the double-click it begins still
/// applies the crop (Codex review).
#[test]
fn a_double_click_begun_as_another_widgets_drag_ends_applies_the_crop() {
    let ctx = egui::Context::default();
    let mut editor = editor_for_crop_drags(&ctx, "free");
    editor.core.document.edit.setup_mut().crop = [0.2, 0.2, 0.8, 0.8];
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    strip_and_viewport_frame(&ctx, &mut editor, vec![]);
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    assert!(
        rect.left() >= 60.,
        "the photo is beside the strip: {rect:?}"
    );
    let inside = rect.center();
    let strip = egui::pos2(30., 200.);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: PLAIN,
    };
    let frames = [
        vec![egui::Event::PointerMoved(strip), button(strip, true)],
        vec![egui::Event::PointerMoved(strip + egui::vec2(20., 0.))],
        vec![egui::Event::PointerMoved(inside)],
        vec![button(inside, false), button(inside, true)],
        vec![button(inside, false)],
        vec![button(inside, true)],
        vec![button(inside, false)],
    ];
    for events in frames {
        strip_and_viewport_frame(&ctx, &mut editor, events);
    }
    assert_eq!(editor.view.tool(), crate::app::develop::state::Tool::None);
}

/// A widget over the crop pressed and let go in the frame that also brings a click on
/// the photo beside it: the widget's release is no first click (Codex review).
#[test]
fn another_widgets_release_batched_with_a_click_does_not_apply_the_crop() {
    let ctx = egui::Context::default();
    let mut editor = editor_with_crop(&ctx, "free", [0.2, 0.2, 0.8, 0.8]);
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    let on_widget = rect.center();
    let beside = on_widget + egui::vec2(4., 0.);
    let frame = |editor: &mut Editor, events: Vec<egui::Event>| {
        editor.ensure_aspect_read();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::splat(400.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                editor.viewport_ui(ui);
                egui::Area::new(egui::Id::new("over-the-crop"))
                    .fixed_pos(on_widget - egui::vec2(10., 10.))
                    .order(egui::Order::Foreground)
                    .show(ui.ctx(), |ui| {
                        ui.allocate_exact_size(egui::vec2(12., 20.), egui::Sense::click());
                    });
            },
        );
        output.textures_delta.clear();
        editor.reconcile_view();
    };
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: PLAIN,
    };
    // The widget's place is known from its first frame on.
    frame(&mut editor, vec![]);
    frame(
        &mut editor,
        vec![
            egui::Event::PointerMoved(on_widget),
            button(on_widget, true),
        ],
    );
    frame(
        &mut editor,
        vec![
            button(on_widget, false),
            egui::Event::PointerMoved(beside),
            button(beside, true),
            button(beside, false),
        ],
    );
    assert_eq!(editor.view.tool(), crate::app::develop::state::Tool::Crop);
    // A whole click on the widget, the pointer then moved onto the photo in the same
    // frame: egui gives that click to the photo, under the pointer as the frame ends.
    // Where it was let go is the widget's (Codex review).
    frame(
        &mut editor,
        vec![
            egui::Event::PointerMoved(on_widget),
            button(on_widget, true),
            button(on_widget, false),
            egui::Event::PointerMoved(beside),
        ],
    );
    frame(&mut editor, vec![button(beside, true)]);
    frame(&mut editor, vec![button(beside, false)]);
    assert_eq!(
        editor.view.tool(),
        crate::app::develop::state::Tool::Crop,
        "the widget's click, then one on the photo"
    );
}

/// In the whole window, with its panels and bars around the photo, a double-click
/// inside the crop applies it.
#[test]
fn a_double_click_inside_the_crop_applies_it_in_the_window() {
    let ctx = egui::Context::default();
    let mut editor = editor_for_crop_drags(&ctx, "free");
    editor.core.module = Module::Develop;
    editor.onboarding.visible = false;
    editor.core.document.edit.setup_mut().crop = [0.2, 0.2, 0.8, 0.8];
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    let frame = |editor: &mut Editor, events: Vec<egui::Event>, time: f64| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| editor.draw(ui),
        );
        output.textures_delta.clear();
    };
    frame(&mut editor, vec![], 0.);
    frame(&mut editor, vec![], 0.02);
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    let at = rect.center();
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: PLAIN,
    };
    frame(&mut editor, vec![egui::Event::PointerMoved(at)], 0.05);
    for (pressed, time) in [(true, 0.1), (false, 0.15), (true, 0.2), (false, 0.25)] {
        assert_eq!(
            editor.view.tool(),
            crate::app::develop::state::Tool::Crop,
            "before the second click"
        );
        frame(&mut editor, vec![button(pressed)], time);
    }
    assert_eq!(editor.view.tool(), crate::app::develop::state::Tool::None);
}

/// On an uncropped photo in the whole Develop window, every side and corner leaves
/// interactive margin around the frame where hovering shows the turn cursor (starting
/// just outside the handles and sides, and reaching right up to the surrounding panels)
/// and dragging turns the photo.
#[test]
fn uncropped_photo_in_develop_window_can_rotate_around_every_side_and_corner() {
    use egui::CursorIcon;
    let ctx = egui::Context::default();
    let mut editor = editor_for_crop_drags(&ctx, "free");
    editor.core.module = Module::Develop;
    editor.onboarding.visible = false;
    editor.core.document.edit.setup_mut().crop = [0., 0., 1., 1.];
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    let frame = |editor: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events,
                ..Default::default()
            },
            |ui| editor.draw(ui),
        );
        output.textures_delta.clear();
        output.platform_output.cursor_icon
    };
    frame(&mut editor, vec![]);
    frame(&mut editor, vec![]);
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    let drop = editor.drop_area.expect("the photo stage is known");
    let margin = crate::app::shell::workspace::PHOTO_MARGIN;
    // The photo stays aligned to PHOTO_MARGIN (matching the toolbar below it)
    // without shrinking when Crop opens.
    assert!(
        (rect.left() - (drop.left() + margin)).abs() <= 1.
            && ((drop.right() - margin) - rect.right()).abs() <= 1.,
        "photo {rect:?} should align with PHOTO_MARGIN ({margin}) inside stage {drop:?}"
    );
    // Just outside every corner and every side, and right near the stage's outer
    // edge (inside PHOTO_MARGIN, just clear of the side panels' edge-resize rim),
    // the pointer is the turn cursor.
    for (label, pos) in [
        (
            "outside top-right corner",
            rect.right_top() + egui::vec2(5., -5.),
        ),
        (
            "outside bottom-left corner",
            rect.left_bottom() + egui::vec2(-5., 5.),
        ),
        (
            "just outside right side",
            egui::pos2(rect.right() + 4., rect.center().y - 30.),
        ),
        (
            "beside right midpoint handle",
            egui::pos2(rect.right() + 6., rect.center().y),
        ),
        (
            "near right panel edge",
            egui::pos2(drop.right() - 6., rect.center().y),
        ),
        (
            "near left edge",
            egui::pos2(drop.left() + 6., rect.center().y),
        ),
        (
            "near top edge",
            egui::pos2(rect.center().x, drop.top() + 2.),
        ),
        (
            "near bottom edge",
            egui::pos2(rect.center().x, drop.bottom() - 2.),
        ),
    ] {
        assert_eq!(
            frame(&mut editor, vec![egui::Event::PointerMoved(pos)]),
            CursorIcon::None,
            "expected turn cursor {label} at {pos:?} (photo {rect:?}, stage {drop:?})"
        );
    }
    // Dragging in the outer margin right beside the right panel turns the photo.
    let start = egui::pos2(drop.right() - 6., rect.center().y);
    let end = start + egui::vec2(0., 40.);
    frame(
        &mut editor,
        vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: PLAIN,
            },
        ],
    );
    frame(&mut editor, vec![egui::Event::PointerMoved(end)]);
    frame(
        &mut editor,
        vec![egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: PLAIN,
        }],
    );
    assert!(
        editor.core.document.edit.recipe().straighten > 1.,
        "drag in outer right margin should turn the photo, got {}",
        editor.core.document.edit.recipe().straighten
    );
}

/// While Crop is open on an uncropped photo in Develop, the photo-side boundary
/// of neighboring side panels' resize grab strip (`edge.max.x` for the left
/// sidebar, `edge.min.x` for the right adjustments panel) keeps `ResizeHorizontal`
/// with no drawn turn cursor and drags resize the panel rather than turning the
/// photo.
#[test]
fn side_panel_resize_edges_stay_clean_while_crop_is_open() {
    use egui::CursorIcon;
    fn has_turn_arc(shape: &egui::Shape) -> bool {
        match shape {
            egui::Shape::Path(p) => p.points.len() == 17,
            egui::Shape::Vec(list) => list.iter().any(has_turn_arc),
            _ => false,
        }
    }
    let ctx = egui::Context::default();
    let mut editor = editor_for_crop_drags(&ctx, "free");
    editor.core.module = Module::Develop;
    editor.onboarding.visible = false;
    editor.core.document.edit.setup_mut().crop = [0., 0., 1., 1.];
    editor.view.toggle(crate::app::develop::state::Tool::Crop);
    let run = |editor: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 800.),
                )),
                events,
                ..Default::default()
            },
            |ui| editor.draw(ui),
        );
        output.textures_delta.clear();
        let turn_drawn = output.shapes.iter().any(|s| has_turn_arc(&s.shape));
        (output.platform_output.cursor_icon, turn_drawn)
    };
    for _ in 0..3 {
        run(&mut editor, vec![]);
    }
    for (panel, photo_side_min, drag_dx) in
        [("library-sidebar", false, -20.), ("adjustments", true, 20.)]
    {
        let edge_rect = ctx
            .read_response(egui::Id::new(panel).with("__resize"))
            .unwrap_or_else(|| panic!("{panel} resize edge"))
            .rect;
        let boundary_x = if photo_side_min {
            edge_rect.min.x
        } else {
            edge_rect.max.x
        };
        let at = egui::pos2(boundary_x, 400.);
        let (cursor, turn_drawn) = run(&mut editor, vec![egui::Event::PointerMoved(at)]);
        assert_eq!(
            cursor,
            CursorIcon::ResizeHorizontal,
            "{panel} at photo-side resize boundary {at:?}"
        );
        assert!(
            !turn_drawn,
            "{panel} at {at:?} must not draw a turn cursor over ResizeHorizontal"
        );
        let width_before = egui::containers::panel::PanelState::load(&ctx, egui::Id::new(panel))
            .expect("panel state")
            .outer_rect
            .width();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: PLAIN,
        };
        run(&mut editor, vec![button(at, true)]);
        let to = at + egui::vec2(drag_dx, 0.);
        for _ in 0..2 {
            run(&mut editor, vec![egui::Event::PointerMoved(to)]);
        }
        run(&mut editor, vec![button(to, false)]);
        run(&mut editor, vec![]);
        let width_after = egui::containers::panel::PanelState::load(&ctx, egui::Id::new(panel))
            .expect("panel state")
            .outer_rect
            .width();
        assert!(
            (width_after - width_before).abs() > 5.,
            "{panel} should resize from its photo-side boundary: before={width_before}, after={width_after}"
        );
        assert_eq!(
            editor.core.document.edit.recipe().straighten,
            0.,
            "{panel} resize drag must not turn the photo"
        );
    }
    // Hovering or dragging just inside the adjacent bottom toolbar (within
    // egui's 5 pt interact_radius of the stage's bottom edge) must not show the
    // turn cursor or start a turn drag.
    let drop = editor.drop_area.expect("the photo stage is known");
    let rect = editor.view.shown_rect.expect("the photo is drawn");
    let in_toolbar = egui::pos2(rect.center().x, drop.bottom() + 3.);
    let (cursor, turn_drawn) = run(&mut editor, vec![egui::Event::PointerMoved(in_toolbar)]);
    assert_ne!(
        cursor,
        CursorIcon::None,
        "toolbar padding at {in_toolbar:?} must not hide cursor for turn"
    );
    assert!(
        !turn_drawn,
        "toolbar padding at {in_toolbar:?} must not draw a turn cursor"
    );
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: PLAIN,
    };
    run(&mut editor, vec![button(in_toolbar, true)]);
    run(
        &mut editor,
        vec![egui::Event::PointerMoved(in_toolbar + egui::vec2(40., 0.))],
    );
    run(
        &mut editor,
        vec![button(in_toolbar + egui::vec2(40., 0.), false)],
    );
    assert_eq!(
        editor.core.document.edit.recipe().straighten,
        0.,
        "drag starting in toolbar padding must not turn the photo"
    );
}

#[test]
fn choose_aspect_marker_fits_crop_without_polluting_chosen_aspect() {
    let ctx = egui::Context::default();
    let mut editor = editor_for_crop_drags(&ctx, "original");
    editor.choose_aspect_marker(2.35);
    let c = editor.core.document.edit.recipe().crop;
    // `editor_for_crop_drags` creates a 3:2 photo (300x200).
    let ratio = (c[2] - c[0]) * 300. / ((c[3] - c[1]) * 200.);
    assert!((ratio - 2.35).abs() < 1e-3, "expected 2.35:1 crop: {c:?}");
    assert_eq!(
        editor.view.chosen_aspect,
        crate::edit_session::crop::ORIGINAL,
        "custom marker ratio must not overwrite persisted chosen_aspect"
    );
    // Standard preset marker (16:9) updates chosen_aspect normally.
    editor.choose_aspect_marker(16. / 9.);
    assert_eq!(editor.view.chosen_aspect, 16. / 9.);
}

#[test]
fn choose_aspect_marker_follows_rotation_on_square_photos() {
    let ctx = egui::Context::default();
    let square_editor = |rendered_orientation: u8, rotation: u8| {
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let metadata = Metadata {
            width: 200,
            height: 200,
            source: crate::camera_data::Source::Rendered,
            rendered_orientation,
            aspect_marker: Some(2.35),
            ..Default::default()
        };
        editor.core.document.metadata = Some(metadata.clone());
        editor.core.document.set_image(Arc::new(CameraImage {
            recovered: Default::default(),
            width: 200,
            height: 200,
            pixels: vec![[0.1; 3]; 40000].into(),
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
        editor.core.document.edit.setup_mut().rotation = rotation;
        editor
    };

    // Quarter-turned square photo (recipe.rotation = 1) produces a vertical 1:2.35 crop.
    let mut turned = square_editor(1, 1);
    turned.choose_aspect_marker(2.35);
    let c = turned.core.document.edit.recipe().crop;
    let ratio = (c[2] - c[0]) / (c[3] - c[1]);
    assert!(
        (ratio - 1. / 2.35).abs() < 1e-3,
        "expected vertical 1:2.35 crop on quarter-turned square photo: {c:?}"
    );

    // Square rendered photo with EXIF orientation 6 also produces a vertical crop.
    let mut exif_turned = square_editor(6, 0);
    exif_turned.choose_aspect_marker(2.35);
    let c = exif_turned.core.document.edit.recipe().crop;
    let ratio = (c[2] - c[0]) / (c[3] - c[1]);
    assert!(
        (ratio - 1. / 2.35).abs() < 1e-3,
        "expected vertical 1:2.35 crop on orientation-6 square photo: {c:?}"
    );
}

/// Crop drawer with a Sony Camera Marker aspect ratio (selected and narrow panel),
/// pinning that the Aspect dropdown truncates instead of pushing the padlock/swap
/// controls past the right edge of the panel.
#[test]
fn shots_of_crop_camera_aspect_marker() {
    let setup = |e: &mut Editor, select_marker: bool| {
        let metadata = Metadata {
            make: "SONY".into(),
            model: "ILCE-7M5".into(),
            width: 300,
            height: 200,
            aspect_marker: Some(2.35),
            ..Default::default()
        };
        e.core.document.metadata = Some(metadata.clone());
        e.core.document.set_image(Arc::new(CameraImage {
            recovered: Default::default(),
            width: 300,
            height: 200,
            pixels: vec![[0.1; 3]; 60000].into(),
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
        e.core.module = Module::Develop;
        e.onboarding.visible = false;
        e.view.set_tool(crate::app::develop::state::Tool::Crop);
        e.ensure_aspect_read();
        if select_marker {
            e.choose_aspect_marker(2.35);
        }
    };

    for (name, width, select_marker) in [
        ("crop-camera-marker-selected", 260., true),
        ("crop-camera-marker-narrow", 220., true),
        ("crop-camera-marker-original", 260., false),
    ] {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(width + 20., 360.),
            move |e, _| setup(e, select_marker),
            move |e, ctx| {
                crate::app::ui::shots::panel(ctx, width, |ui| e.tool_drawer(ui));
            },
        );
    }

    // Pin that the Swap orientation icon stays within a 220px crop drawer even when
    // "Camera Marker (2.35:1)" is selected.
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
    setup(&mut editor, true);
    let mut tree = None;
    for _ in 0..3 {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(240., 360.),
                )),
                ..Default::default()
            },
            |ui| {
                crate::app::ui::shots::panel(ui.ctx(), 220., |ui| editor.tool_drawer(ui));
            },
        );
        out.textures_delta.clear();
        tree = out.platform_output.accesskit_update;
    }
    let tree = tree.expect("accesskit enabled");
    let swap = tree
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.label().is_some_and(|l| l.contains("Swap portrait")))
        .expect("swap orientation button");
    let b = swap.bounds().expect("swap bounds");
    assert!(
        b.x1 <= 225.,
        "Swap orientation button overflowed narrow 220px Crop drawer: {b:?}"
    );
}
