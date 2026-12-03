//! Editor tests of `settings_transfer`: the whole editor driven through its frames.
use crate::app::*;
use crate::camera_data::Metadata;
use eframe::egui::{Pos2, Rect};

#[test]
fn paste_works_out_white_balance_for_this_camera_and_previous_pastes_the_last_photo() {
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let camera = |wb: [f32; 3]| Metadata {
        wb,
        daylight_wb: wb,
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let (first, second) = (camera([2., 1., 1.8]), camera([2.6, 1., 1.3]));
    // A photo from one camera, its settings copied.
    editor.document.metadata = Some(first.clone());
    let mut copied = Recipe {
        temperature: 4200.,
        tint: 8.,
        exposure: 0.4,
        ..Default::default()
    };
    copied.update_wb(&first);
    editor.document.edit.replace(copied.clone());
    editor.copy_settings(crate::model::settings_groups::GroupSelection::default());
    // Pasted onto a photo from another camera.
    editor.document.metadata = Some(second.clone());
    editor.document.edit.replace(Recipe::default());
    editor.paste_settings();
    let pasted = editor.document.edit.recipe().clone();
    assert_eq!((pasted.temperature, pasted.exposure), (4200., 0.4));
    let mut expected = pasted.clone();
    expected.update_wb(&second);
    assert_eq!(pasted.wb, expected.wb);
    assert_ne!(pasted.wb, copied.wb);
    // Moving to another photo makes this one's settings the Previous; opening that
    // photo again leaves it.
    let other = std::path::PathBuf::from("missing-previous-fixture.ARW");
    editor.open_raw(other.clone(), None);
    editor.document.metadata = Some(first);
    editor.document.opened_at(other.clone());
    editor.document.edit.setup_mut().exposure = -1.;
    editor.open_raw(other, None);
    editor.document.metadata = Some(second);
    editor.paste_previous();
    assert_eq!(editor.document.edit.recipe().exposure, 0.4);
}

#[test]
fn copy_settings_copies_the_chosen_groups_and_remembers_them() {
    use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.document.metadata = Some(Metadata {
        wb: [2., 1., 1.8],
        daylight_wb: [2., 1., 1.8],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    });
    editor.document.edit.setup_mut().exposure = 0.6;
    editor.document.edit.setup_mut().contrast = 0.3;
    editor.open_copy_dialog(crate::app::develop::settings_transfer::Transfer::Copy);
    // The dialog draws, with its buttons in view in the smallest window.
    for _ in 0..2 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 650.))),
                ..Default::default()
            },
            |ui| editor.draw(ui),
        );
        output.textures_delta.clear();
    }
    let copy = ctx.memory(|m| m.area_rect(egui::Id::new("copy-settings")));
    assert!(copy.is_some_and(|r| r.bottom() <= 650.), "{copy:?}");
    let Some(Modal::CopySettings(dialog)) = &mut editor.modal else {
        panic!("Copy Settings is open");
    };
    dialog.groups = GroupSelection::none();
    dialog
        .groups
        .set(SettingGroup::Exposure, GroupInclusion::Included);
    editor.close_copy_dialog(crate::app::develop::settings_transfer::CopyChoice::Confirm);
    assert!(editor.modal.is_none());
    editor.document.edit.replace(Recipe::default());
    editor.paste_settings();
    assert_eq!(editor.document.edit.recipe().exposure, 0.6);
    assert_eq!(editor.document.edit.recipe().contrast, 0.);
    // The next Copy Settings starts from that choice; Cancel copies nothing.
    editor.open_copy_dialog(crate::app::develop::settings_transfer::Transfer::Copy);
    let Some(Modal::CopySettings(dialog)) = &editor.modal else {
        panic!("Copy Settings is open");
    };
    assert!(dialog.groups.contains(SettingGroup::Exposure));
    assert!(!dialog.groups.contains(SettingGroup::Contrast));
    editor.document.edit.setup_mut().exposure = -1.;
    editor.close_copy_dialog(crate::app::develop::settings_transfer::CopyChoice::Cancel);
    editor.document.edit.replace(Recipe::default());
    editor.paste_settings();
    assert_eq!(editor.document.edit.recipe().exposure, 0.6);
}

#[test]
fn return_confirms_copy_settings_and_escape_cancels_it() {
    use crate::model::settings_groups::GroupSelection;
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.document.metadata = Some(Metadata {
        wb: [2., 1., 1.8],
        daylight_wb: [2., 1., 1.8],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    });
    editor.document.edit.setup_mut().exposure = 0.6;
    let key = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let frame = |editor: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 650.))),
                events,
                ..Default::default()
            },
            |ui| editor.draw(ui),
        );
        output.textures_delta.clear();
    };
    // Escape cancels: nothing is copied.
    editor.open_copy_dialog(crate::app::develop::settings_transfer::Transfer::Copy);
    frame(&mut editor, vec![]);
    frame(&mut editor, vec![key(egui::Key::Escape)]);
    assert!(editor.modal.is_none());
    assert!(editor.clipboard.is_none());
    // Return confirms, even with a checkbox focused, which keeps its state.
    editor.open_copy_dialog(crate::app::develop::settings_transfer::Transfer::Copy);
    let chosen = GroupSelection::default();
    frame(&mut editor, vec![]);
    frame(&mut editor, vec![key(egui::Key::Tab)]);
    assert!(
        ctx.memory(|m| m.focused().is_some()),
        "a checkbox has focus"
    );
    frame(&mut editor, vec![key(egui::Key::Enter)]);
    frame(&mut editor, vec![]);
    assert!(editor.modal.is_none());
    let clipboard = editor.clipboard.as_ref().expect("settings copied");
    assert_eq!(clipboard.groups, chosen);
}

/// New Develop Preset with saved groups to pick from, for
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_new_develop_preset() {
    crate::app::ui::shots::shot(
        "new-develop-preset",
        egui::vec2(900., 900.),
        |e, _| {
            let text = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:HasSettings="True" crs:Group="Film" crs:Exposure2012="+0.50"><crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Warm</rdf:li></rdf:Alt></crs:Name></rdf:Description></rdf:RDF></x:xmpmeta>"#;
            let preset = crate::xmp::parse(std::path::Path::new("Warm.xmp"), text).unwrap();
            e.presets.library = std::sync::Arc::new(crate::presets::Library {
                presets: vec![preset],
                errors: Vec::new(),
            });
            e.open_copy_dialog(crate::app::develop::settings_transfer::Transfer::NewPreset);
        },
        |e, ctx| e.copy_dialog_window(ctx),
    );
}

/// Copy Settings, Negative Conversion's section first (New Develop Preset leaves it
/// out), for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_copy_settings() {
    crate::app::ui::shots::shot(
        "copy-settings",
        egui::vec2(900., 900.),
        |e, _| e.open_copy_dialog(crate::app::develop::settings_transfer::Transfer::Copy),
        |e, ctx| e.copy_dialog_window(ctx),
    );
}

/// Synchronize Settings with Auto Levels per Photo under Negative Conversion: off
/// (as it starts), on, and disabled with Negative Conversion left out, for
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_synchronize_settings() {
    use crate::model::settings_groups::{GroupInclusion, SettingGroup};
    for (name, on, negative) in [
        ("synchronize-settings", false, GroupInclusion::Included),
        (
            "synchronize-settings-auto-levels",
            true,
            GroupInclusion::Included,
        ),
        (
            "synchronize-settings-no-negative",
            true,
            GroupInclusion::Excluded,
        ),
    ] {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(900., 900.),
            |e, _| {
                e.open_copy_dialog(crate::app::develop::settings_transfer::Transfer::Sync);
                if let Some(Modal::CopySettings(dialog)) = &mut e.modal {
                    dialog.level_negative = on;
                    dialog
                        .groups
                        .set(SettingGroup::NegativeConversion, negative);
                }
            },
            |e, ctx| e.copy_dialog_window(ctx),
        );
    }
}

/// Copy Settings has no Auto Levels per Photo: Paste sets the open photo's settings
/// at once, with nothing to measure.
#[test]
fn only_synchronize_offers_auto_levels_per_photo() {
    use crate::app::develop::settings_transfer::{LEVEL_NEGATIVE, Transfer};
    use crate::model::settings_groups::{GroupInclusion, SettingGroup};
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    // Two frames: a modal's first only sizes it.
    let tree = |editor: &mut Editor| {
        let mut updates = (0..2).map(|_| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 900.))),
                    ..Default::default()
                },
                |ui| editor.draw(ui),
            );
            output.textures_delta.clear();
            output.platform_output.accesskit_update
        });
        updates.nth(1).flatten().expect("accessibility is on")
    };
    editor.open_copy_dialog(Transfer::Copy);
    assert!(crate::app::testing::labelled(&tree(&mut editor), LEVEL_NEGATIVE).is_none());
    editor.modal = None;
    editor.open_copy_dialog(Transfer::Sync);
    let found = tree(&mut editor);
    let option = crate::app::testing::labelled(&found, LEVEL_NEGATIVE).expect("the option");
    assert!(!option.is_disabled());
    // Left out with Negative Conversion, it can't be checked.
    if let Some(Modal::CopySettings(dialog)) = &mut editor.modal {
        dialog
            .groups
            .set(SettingGroup::NegativeConversion, GroupInclusion::Excluded);
    }
    let found = tree(&mut editor);
    let option = crate::app::testing::labelled(&found, LEVEL_NEGATIVE).expect("the option");
    assert!(option.is_disabled());
}

/// Masks pasted with Masking are the copied photo's, not masks of the open
/// photo's own, even pasted onto the photo they were copied from: once a
/// selection was added to the mask copied, Paste keeps that mask (it holds
/// a raster) and adds the copied brush beside it. The mask selected stays
/// selected, and the copied brush is a mask of its own.
#[test]
fn pasted_masks_are_masks_of_their_own() {
    use crate::model::masks::{
        BITMAP_SAMPLING, BitmapMask, MaskComponent, MaskGroup, MaskOp, MaskShape,
    };
    use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};
    let ctx = egui::Context::default();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.document.metadata = Some(Metadata {
        wb: [2., 1., 1.8],
        daylight_wb: [2., 1., 1.8],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    });
    let brush = MaskGroup {
        name: "A".into(),
        components: vec![MaskComponent::new(MaskShape::Brush { strokes: vec![] })],
        ..Default::default()
    };
    editor.document.edit.change(None, |r| r.masks = vec![brush]);
    let mut masking = GroupSelection::none();
    masking.set(SettingGroup::Masking, GroupInclusion::Included);
    editor.copy_settings(masking);
    // A selection subtracted from A.
    editor.document.edit.change(None, |r| {
        let mut raster = MaskComponent::new(MaskShape::Bitmap(BitmapMask {
            id: format!("sha256:{}", "cd".repeat(32)),
            width: 2,
            height: 2,
            sampling: BITMAP_SAMPLING,
            source: None,
        }));
        raster.op = MaskOp::Subtract;
        r.masks[0].components.push(raster);
    });
    editor.select_mask(Some(0), Some(1));
    let a = editor.document.edit.recipe().masks[0].id;
    editor.paste_settings();
    let masks = &editor.document.edit.recipe().masks;
    assert_eq!(masks.len(), 2, "the copied brush and A, kept");
    assert_eq!(masks[1].components.len(), 2, "A keeps its selection");
    assert_eq!(masks[1].id, a, "A is the same mask");
    assert_ne!(masks[0].id, a, "the copied brush is a mask of its own");
    assert_eq!(editor.selected_mask(), Some(1), "A stays selected");
}
