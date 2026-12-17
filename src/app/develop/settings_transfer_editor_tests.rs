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
    editor.core.document.metadata = Some(first.clone());
    let mut copied = Recipe {
        temperature: 4200.,
        tint: 8.,
        exposure: 0.4,
        ..Default::default()
    };
    copied.update_wb(&first);
    editor.core.document.edit.replace(copied.clone());
    editor.copy_settings(crate::model::settings_groups::GroupSelection::default());
    // Pasted onto a photo from another camera.
    editor.core.document.metadata = Some(second.clone());
    editor.core.document.edit.replace(Recipe::default());
    editor.paste_settings();
    let pasted = editor.core.document.edit.recipe().clone();
    assert_eq!((pasted.temperature, pasted.exposure), (4200., 0.4));
    let mut expected = pasted.clone();
    expected.update_wb(&second);
    assert_eq!(pasted.wb, expected.wb);
    assert_ne!(pasted.wb, copied.wb);
    // Moving to another photo makes this one's settings the Previous; opening that
    // photo again leaves it.
    let other = std::path::PathBuf::from("missing-previous-fixture.ARW");
    editor.open_raw(other.clone(), None);
    editor.core.document.metadata = Some(first);
    editor.core.document.opened_at(other.clone());
    editor.core.document.edit.setup_mut().exposure = -1.;
    editor.open_raw(other, None);
    editor.core.document.metadata = Some(second);
    editor.paste_previous();
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.4);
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
    editor.core.document.metadata = Some(Metadata {
        wb: [2., 1., 1.8],
        daylight_wb: [2., 1., 1.8],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    });
    editor.core.document.edit.setup_mut().exposure = 0.6;
    editor.core.document.edit.setup_mut().contrast = 0.3;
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
    editor.core.document.edit.replace(Recipe::default());
    editor.paste_settings();
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.6);
    assert_eq!(editor.core.document.edit.recipe().contrast, 0.);
    // The next Copy Settings starts from that choice; Cancel copies nothing.
    editor.open_copy_dialog(crate::app::develop::settings_transfer::Transfer::Copy);
    let Some(Modal::CopySettings(dialog)) = &editor.modal else {
        panic!("Copy Settings is open");
    };
    assert!(dialog.groups.contains(SettingGroup::Exposure));
    assert!(!dialog.groups.contains(SettingGroup::Contrast));
    editor.core.document.edit.setup_mut().exposure = -1.;
    editor.close_copy_dialog(crate::app::develop::settings_transfer::CopyChoice::Cancel);
    editor.core.document.edit.replace(Recipe::default());
    editor.paste_settings();
    assert_eq!(editor.core.document.edit.recipe().exposure, 0.6);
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
    editor.core.document.metadata = Some(Metadata {
        wb: [2., 1., 1.8],
        daylight_wb: [2., 1., 1.8],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    });
    editor.core.document.edit.setup_mut().exposure = 0.6;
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
    assert!(editor.core.clipboard.is_none());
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
    let clipboard = editor.core.clipboard.as_ref().expect("settings copied");
    assert_eq!(clipboard.groups, chosen);
}

/// Copy Settings lists the groups as Sync Scope does: a panel's checkbox
/// checks or clears all of its settings, Default goes back to Copy's default
/// and is off while the choice is that, and with nothing checked Copy is off,
/// says why, and Return doesn't copy. New Develop Preset leaves out what a
/// preset can't hold.
#[test]
fn copy_settings_lists_by_panel_and_wont_copy_nothing() {
    use crate::app::develop::settings_transfer::Transfer;
    use crate::app::testing::{centre, labelled, press_and_release};
    use crate::model::settings_groups::{GroupSelection, SettingGroup};
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.core.document.metadata = Some(Metadata {
        wb: [2., 1., 1.8],
        daylight_wb: [2., 1., 1.8],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    });
    let frame = |editor: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 900.))),
                events,
                ..Default::default()
            },
            |ui| editor.draw(ui),
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accessibility is on")
    };
    // The dialog's checkbox, not the inspector's of that name behind it.
    let checkbox = |tree: &egui::accesskit::TreeUpdate, label: &str| {
        let dialog = ctx
            .memory(|m| m.area_rect(egui::Id::new("copy-settings")))
            .expect("shown");
        tree.nodes.iter().map(|(_, n)| n.clone()).find(|n| {
            n.label() == Some(label)
                && n.role() == egui::accesskit::Role::CheckBox
                && n.bounds().is_some_and(|_| dialog.contains(centre(n)))
        })
    };
    let click = |editor: &mut Editor, at: Pos2| {
        let [down, up] = press_and_release(at);
        frame(editor, down);
        frame(editor, up);
    };
    let groups = |editor: &Editor| match &editor.modal {
        Some(Modal::CopySettings(dialog)) => dialog.groups.clone(),
        _ => panic!("Copy Settings is open"),
    };

    editor.open_copy_dialog(Transfer::Copy);
    frame(&mut editor, vec![]);
    let tree = frame(&mut editor, vec![]);
    assert!(labelled(&tree, "Default").expect("Default").is_disabled());
    let basic = checkbox(&tree, "Basic").expect("Basic's checkbox");
    click(&mut editor, centre(&basic));
    let chosen = groups(&editor);
    assert!(
        SettingGroup::PANELS[0]
            .groups()
            .all(|g| !chosen.contains(g))
    );
    assert!(chosen.contains(SettingGroup::ToneCurve));

    let tree = frame(&mut editor, vec![]);
    let default = labelled(&tree, "Default").expect("Default");
    assert!(!default.is_disabled());
    click(&mut editor, centre(default));
    assert_eq!(groups(&editor), GroupSelection::default());

    // Basic's Tone clears its six settings and nothing else of Basic; its box
    // sits under Basic's name, and its settings' boxes under its own.
    let tree = frame(&mut editor, vec![]);
    let tone = checkbox(&tree, "Tone").expect("Tone's checkbox");
    let [basic_x, tone_x, exposure_x] = ["Basic", "Tone", "Exposure"]
        .map(|l| checkbox(&tree, l).and_then(|n| n.bounds()).expect(l).x0);
    assert!(
        basic_x < tone_x && tone_x < exposure_x,
        "{basic_x} {tone_x} {exposure_x}"
    );
    click(&mut editor, centre(&tone));
    let chosen = groups(&editor);
    use SettingGroup::*;
    for g in [Exposure, Contrast, Highlights, Shadows, Whites, Blacks] {
        assert!(!chosen.contains(g), "{g:?}");
    }
    for g in [WhiteBalance, TreatmentAndProfile, HighDynamicRange, Texture] {
        assert!(chosen.contains(g), "{g:?}");
    }
    let tree = frame(&mut editor, vec![]);
    let basic = checkbox(&tree, "Basic").expect("Basic");
    assert_eq!(
        basic.toggled(),
        Some(egui::accesskit::Toggled::Mixed),
        "Basic is partly checked"
    );

    // Color takes in the Color Mixer's and Color Grading's settings.
    click(
        &mut editor,
        centre(&checkbox(&tree, "Color").expect("Color")),
    );
    let chosen = groups(&editor);
    for g in [ColorAdjustments, BlackWhiteMix, ColorGrading] {
        assert!(!chosen.contains(g), "{g:?}");
    }
    assert!(chosen.contains(ToneCurve));
    let tree = frame(&mut editor, vec![]);
    click(
        &mut editor,
        centre(labelled(&tree, "Default").expect("Default")),
    );
    assert_eq!(groups(&editor), GroupSelection::default());

    let tree = frame(&mut editor, vec![]);
    click(
        &mut editor,
        centre(labelled(&tree, "Check None").expect("Check None")),
    );
    assert!(groups(&editor).is_empty());
    let tree = frame(&mut editor, vec![]);
    assert!(labelled(&tree, "Copy").expect("Copy").is_disabled());
    assert!(labelled(&tree, "Check a setting to copy").is_some());
    let enter = egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut editor, vec![enter]);
    frame(&mut editor, vec![]);
    assert!(editor.modal.is_some(), "Return copies nothing");
    assert!(editor.core.clipboard.is_none());
    editor.close_copy_dialog(crate::app::develop::settings_transfer::CopyChoice::Cancel);

    editor.open_copy_dialog(Transfer::NewPreset);
    frame(&mut editor, vec![]);
    let tree = frame(&mut editor, vec![]);
    assert!(checkbox(&tree, "Upright Mode").is_some());
    for left_out in [
        "Upright Transforms",
        "AI Denoise",
        "Negative",
        "Infrared Dust Removal",
    ] {
        assert!(checkbox(&tree, left_out).is_none(), "{left_out} is offered");
    }
}

/// New Develop Preset's labels start at the dialog's left edge, in line with
/// the list of settings, each on its field's middle, and the fields end in
/// line with the buttons at the right.
#[test]
fn new_develop_presets_labels_sit_on_their_fields_and_line_up_with_the_list() {
    use crate::app::testing::labelled;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.open_copy_dialog(crate::app::develop::settings_transfer::Transfer::NewPreset);
    let mut tree = None;
    for _ in 0..2 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 900.))),
                ..Default::default()
            },
            |ui| editor.copy_dialog_window(ui.ctx()),
        );
        output.textures_delta.clear();
        tree = output.platform_output.accesskit_update;
    }
    let tree = tree.expect("accessibility is on");
    let bounds = |label: &str, role: egui::accesskit::Role| {
        tree.nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() == role && (n.label() == Some(label) || n.value() == Some(label)))
            .and_then(|n| n.bounds())
            .unwrap_or_else(|| panic!("no {label}"))
    };
    let middle = |b: egui::accesskit::Rect| (b.y0 + b.y1) / 2.;
    let name = bounds("Preset Name", egui::accesskit::Role::Label);
    let group = bounds("Group", egui::accesskit::Role::Label);
    let basic = bounds("Basic", egui::accesskit::Role::CheckBox);
    let create = labelled(&tree, "Create")
        .and_then(|n| n.bounds())
        .expect("Create");
    let field = |at: egui::accesskit::Rect| {
        tree.nodes
            .iter()
            .map(|(_, n)| n)
            .filter(|n| n.role() == egui::accesskit::Role::TextInput)
            .filter_map(|n| n.bounds())
            .find(|b| b.y0 <= middle(at) && middle(at) <= b.y1)
            .expect("a field beside the label")
    };
    for label in [name, group] {
        let field = field(label);
        assert!(
            (middle(label) - middle(field)).abs() < 1.,
            "{label:?} {field:?}"
        );
        assert!((label.x0 - basic.x0).abs() < 4., "{label:?} {basic:?}");
    }
    assert!(
        (field(name).x1 - create.x1).abs() < 1.,
        "{:?} {create:?}",
        field(name)
    );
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
            e.core.presets.library = std::sync::Arc::new(crate::presets::Library {
                presets: vec![preset],
                errors: Vec::new(),
            });
            e.open_copy_dialog(crate::app::develop::settings_transfer::Transfer::NewPreset);
        },
        |e, ctx| e.copy_dialog_window(ctx),
    );
}

/// Copy Settings, listed as Sync Scope lists the groups: as it opens, with
/// nothing checked, in a window too short for the list, and with the open
/// photo's masks under Masking, and with White Balance, Exposure and Color
/// Grading left out, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]).
#[test]
fn shots_of_copy_settings() {
    for (name, size, empty, masks) in [
        ("copy-settings", egui::vec2(900., 900.), false, false),
        ("copy-settings-none", egui::vec2(900., 900.), true, false),
        ("copy-settings-short", egui::vec2(900., 560.), false, false),
        ("copy-settings-masks", egui::vec2(900., 1000.), false, true),
        ("copy-settings-partly", egui::vec2(900., 900.), false, false),
    ] {
        crate::app::ui::shots::shot(
            name,
            size,
            move |e, _| {
                if empty {
                    e.core.session.copy_groups =
                        crate::model::settings_groups::GroupSelection::none();
                }
                if name == "copy-settings-partly" {
                    use crate::model::settings_groups::{GroupInclusion, SettingGroup::*};
                    for g in [WhiteBalance, Exposure, ColorGrading] {
                        e.core.session.copy_groups.set(g, GroupInclusion::Excluded);
                    }
                }
                if masks {
                    e.core.document.edit.setup_mut().masks =
                        crate::app::develop::auto_sync::tests::shot_masks();
                    e.core.session.copy_groups.set(
                        crate::model::settings_groups::SettingGroup::Masking,
                        crate::model::settings_groups::GroupInclusion::Included,
                    );
                }
                e.open_copy_dialog(crate::app::develop::settings_transfer::Transfer::Copy);
            },
            |e, ctx| e.copy_dialog_window(ctx),
        );
    }
}

/// A mask pasted with Masking replaces the open photo's mask of its name, in
/// its place, even pasted onto the photo it was copied from: once a
/// selection was added to the mask copied, Paste puts the mask back as it was
/// copied. It stays the same mask, selected.
#[test]
fn a_pasted_mask_replaces_the_one_of_its_name() {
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
    editor.core.document.metadata = Some(Metadata {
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
    editor
        .core
        .document
        .edit
        .change(None, |r| r.masks = vec![brush]);
    let mut masking = GroupSelection::none();
    masking.set(SettingGroup::Masking, GroupInclusion::Included);
    editor.copy_settings(masking);
    // A selection subtracted from A.
    editor.core.document.edit.change(None, |r| {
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
    let a = editor.core.document.edit.recipe().masks[0].id;
    editor.paste_settings();
    let masks = &editor.core.document.edit.recipe().masks;
    assert_eq!(masks.len(), 1, "A replaced, not a second A beside it");
    assert_eq!(masks[0].components.len(), 1, "A as it was copied");
    assert_eq!(masks[0].id, a, "A is the same mask");
    assert_eq!(editor.selected_mask(), Some(0), "A stays selected");
}
