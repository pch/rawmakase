//! Editor tests of `treatment`: the whole editor driven through its frames.
use crate::app::testing::*;
use crate::app::*;
use eframe::egui::{Pos2, Rect};

#[test]
fn v_converts_to_black_and_white_with_the_auto_mix_as_one_step() {
    let ctx = egui::Context::default();
    let (mut editor, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    let before = editor.core.document.edit.recipe().clone();
    // V, through a whole frame of the Develop module.
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
            events: vec![egui::Event::Key {
                key: egui::Key::V,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| editor.draw(ui),
    );
    output.textures_delta.clear();
    // Held down, V repeats; the repeats change nothing.
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
            events: vec![egui::Event::Key {
                key: egui::Key::V,
                physical_key: None,
                pressed: true,
                repeat: true,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| editor.draw(ui),
    );
    output.textures_delta.clear();
    let auto = editor
        .photo_colors()
        .unwrap()
        .auto_mix()
        .for_recipe(editor.core.document.edit.recipe());
    let r = editor.core.document.edit.recipe();
    assert!(r.effects.monochrome);
    assert_ne!(auto, [0.; 8]);
    assert_eq!(r.effects.gray_mix, auto);
    let (steps, applied) = editor.core.document.edit.history().steps();
    assert_eq!(
        (applied, steps[0].name.as_str()),
        (1, "Convert to Black & White")
    );
    // Back to color keeps the mix for the next conversion, as Lightroom does.
    in_edit_frame(&ctx, &mut editor, Editor::toggle_treatment);
    assert!(!editor.core.document.edit.recipe().effects.monochrome);
    assert_eq!(editor.core.document.edit.recipe().effects.gray_mix, auto);
    let (steps, applied) = editor.core.document.edit.history().steps();
    assert_eq!((applied, steps[1].name.as_str()), (2, "Convert to Color"));
    editor.undo();
    editor.undo();
    assert_eq!(*editor.core.document.edit.recipe(), before);

    // The B&W panel's Auto brings back the Auto mix after a slider moved, as one step.
    editor.redo();
    editor.change_edit(None, |r| r.effects.gray_mix[3] = 0.6);
    editor.auto_black_white_mix();
    assert_eq!(editor.core.document.edit.recipe().effects.gray_mix, auto);
    let (steps, applied) = editor.core.document.edit.history().steps();
    assert_eq!(applied, 3);
    assert_eq!(
        (steps[2].name.as_str(), steps[2].value.as_str()),
        ("Black & White Mix", "Auto")
    );
    // With the preference off, the first conversion keeps the mix at zero.
    let session = crate::app::preferences::session::Session {
        no_auto_black_white_mix: true,
        ..Default::default()
    };
    let (mut editor, _) = editor_with_blue_photo(&ctx, session, true);
    in_edit_frame(&ctx, &mut editor, Editor::toggle_treatment);
    assert!(editor.core.document.edit.recipe().effects.monochrome);
    assert_eq!(editor.core.document.edit.recipe().effects.gray_mix, [0.; 8]);
}

#[test]
fn converting_while_the_photo_decodes_waits_for_its_auto_mix() {
    let ctx = egui::Context::default();
    // V twice while decoding: the second cancels the first.
    let (mut editor, image) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        false,
    );
    in_edit_frame(&ctx, &mut editor, Editor::toggle_treatment);
    in_edit_frame(&ctx, &mut editor, Editor::toggle_treatment);
    editor.core.document.set_image(image);
    editor.finish_pending_treatment();
    assert!(!editor.core.document.edit.recipe().effects.monochrome);
    assert_eq!(editor.core.document.edit.history().steps().1, 0);
    // Once: the conversion waits for the photo.
    let (mut editor, image) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        false,
    );
    in_edit_frame(&ctx, &mut editor, Editor::toggle_treatment);
    assert!(!editor.core.document.edit.recipe().effects.monochrome);
    assert_eq!(editor.core.document.edit.history().steps().1, 0);
    editor.core.document.set_image(image);
    editor.finish_pending_treatment();
    let r = editor.core.document.edit.recipe();
    assert!(r.effects.monochrome);
    assert_ne!(r.effects.gray_mix, [0.; 8]);
    let (steps, applied) = editor.core.document.edit.history().steps();
    assert_eq!(
        (applied, steps[0].name.as_str()),
        (1, "Convert to Black & White")
    );
    // An edit in the frame the photo decodes in drops the request too.
    let (mut editor, image) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        false,
    );
    in_edit_frame(&ctx, &mut editor, Editor::toggle_treatment);
    editor.core.document.set_image(image);
    editor.change_edit(None, |r| r.exposure = 0.3);
    assert!(!editor.core.document.edit.recipe().effects.monochrome);
    editor.finish_pending_treatment();
    assert!(!editor.core.document.edit.recipe().effects.monochrome);
    // A request lapses when the recipe changes otherwise before the photo decodes.
    let (mut editor, image) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        false,
    );
    let before_exposure = editor.core.document.edit.recipe().exposure;
    in_edit_frame(&ctx, &mut editor, Editor::toggle_treatment);
    editor.change_edit(None, |r| r.exposure = 0.5);
    // Undone again before it decodes: the request still lapsed.
    editor.undo();
    assert_eq!(editor.core.document.edit.recipe().exposure, before_exposure);
    editor.core.document.set_image(image);
    editor.finish_pending_treatment();
    assert!(!editor.core.document.edit.recipe().effects.monochrome);
}

#[test]
fn auto_ends_a_conversion_waiting_for_the_photo() {
    let ctx = egui::Context::default();
    let (mut editor, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        false,
    );
    in_edit_frame(&ctx, &mut editor, Editor::toggle_treatment);
    assert!(editor.core.document.pending_treatment.is_some());
    let mut auto = editor.core.document.edit.recipe().clone();
    auto.exposure = 1.;
    editor.auto_ready(worker::AutoKind::Settings, Ok(Box::new(auto)), false);
    // Any other edit drops the waiting conversion, as an edit made with a slider does.
    assert_eq!(editor.core.document.edit.recipe().exposure, 1.);
    assert!(editor.core.document.pending_treatment.is_none());
}

/// With Adobe Monochrome imported for the camera, V changes the profile to it, as
/// Lightroom Classic's Treatment does, in the one step; V again goes back to the
/// photo's default profile, and Undo brings back the profile as it was (#666).
#[test]
fn v_changes_to_adobe_monochrome_when_the_photo_has_it() {
    let ctx = egui::Context::default();
    let (mut editor, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    let before = editor.core.document.edit.recipe().clone();
    let m = editor
        .core
        .document
        .metadata
        .clone()
        .expect("the photo is read");
    let mono = {
        let mut p = crate::camera_profiles::CameraProfile::camera_matrix_default(&m)
            .expect("a matrix profile for the photo")
            .with_test_tables();
        p.name = "Adobe Monochrome".into();
        p.enhanced.as_mut().unwrap().monochrome = true;
        std::sync::Arc::new(p)
    };
    editor.core.document.profiles.push(mono.clone());
    in_edit_frame(&ctx, &mut editor, Editor::toggle_treatment);
    let r = editor.core.document.edit.recipe();
    assert!(std::sync::Arc::ptr_eq(r.profile.as_ref().unwrap(), &mono));
    assert_eq!(r.treatment(), crate::model::recipe::Treatment::BlackWhite);
    let (steps, applied) = editor.core.document.edit.history().steps();
    assert_eq!(
        (applied, steps[0].name.as_str()),
        (1, "Convert to Black & White")
    );
    in_edit_frame(&ctx, &mut editor, Editor::toggle_treatment);
    let r = editor.core.document.edit.recipe();
    assert!(!crate::model::recipe::is_monochrome(r.profile.as_deref()));
    assert_eq!(r.treatment(), crate::model::recipe::Treatment::Color);
    editor.undo();
    editor.undo();
    assert_eq!(*editor.core.document.edit.recipe(), before);
}

#[test]
fn pending_bw_conversion_resolved_from_tick_records_named_step_and_marks_dirty() {
    use crate::app::shell::host::HostState;
    use std::time::Instant;

    let ctx = egui::Context::default();
    let (mut editor, image) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        false,
    );
    in_edit_frame(&ctx, &mut editor, Editor::toggle_treatment);
    assert!(editor.core.document.pending_treatment.is_some());
    assert!(!editor.core.document.edit.save_state().needs_save());

    editor.core.document.set_image(image);
    // Resolved out-of-frame by `tick`, without needing an edit frame or draw pass.
    editor.tick(HostState::occluded(Instant::now()));

    assert!(editor.core.document.pending_treatment.is_none());
    assert!(editor.core.document.edit.recipe().effects.monochrome);
    assert_ne!(editor.core.document.edit.recipe().effects.gray_mix, [0.; 8]);
    assert!(editor.core.document.edit.save_state().needs_save());
    let (steps, applied) = editor.core.document.edit.history().steps();
    assert_eq!(
        (applied, steps[0].name.as_str()),
        (1, "Convert to Black & White")
    );
}
