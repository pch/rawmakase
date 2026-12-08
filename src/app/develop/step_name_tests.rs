//! How a History step gets its name: each edit operation carries its own
//! optional [`Step`], or passes `None` so History describes what changed.
//! These tests pin down step naming across discrete edits, gestures,
//! navigation, presets, and resets.
use crate::app::Editor;
use crate::app::develop::gestures::HoldKind;
use crate::app::develop::step_name::StepName;
use crate::app::history::Step;
use eframe::egui;

fn editor(ctx: &egui::Context) -> Editor {
    Editor::with_context(
        ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    )
}

/// The names of the steps History holds, oldest first.
fn steps(editor: &Editor) -> Vec<String> {
    let (steps, applied) = editor.core.document.edit.history().steps();
    steps[..applied].iter().map(|s| s.name.clone()).collect()
}

#[test]
fn the_last_name_collected_wins() {
    let mut step_name = StepName::default();
    step_name.name("Reset Basic".into(), String::new());
    step_name.name("Exposure".into(), "+0.50".into());
    assert_eq!(step_name.given(), Some(("Exposure".into(), "+0.50".into())));
    assert_eq!(step_name.take(), Some(Step::new("Exposure", "+0.50")));
    assert_eq!(step_name.given(), None);
}

#[test]
fn navigating_to_another_photo_drops_any_in_flight_gesture_name() {
    let ctx = egui::Context::default();
    let mut e = editor(&ctx);
    e.edit_gesture(
        crate::app::develop::gestures::id::INSPECTOR,
        HoldKind::Pointer,
        Some(Step::new("Exposure", "+0.50")),
        |r| r.exposure = 0.5,
    );
    e.open_raw(std::path::PathBuf::from("missing-step-name.ARW"), None);
    e.change_edit(None, |r| r.contrast = 0.2);
    assert_eq!(steps(&e).len(), 1);
    assert_ne!(steps(&e), ["Exposure"]);
}

#[test]
fn a_no_op_edit_leaves_no_name_for_the_next_unnamed_edit() {
    let ctx = egui::Context::default();
    let mut e = editor(&ctx);
    e.change_edit(Some(Step::new("Reset Basic", "")), |_| {});
    assert!(steps(&e).is_empty());
    e.change_edit(None, |r| r.exposure = 0.5);
    assert_eq!(steps(&e), ["Edit"]);
}

#[test]
fn a_gesture_that_ends_where_it_began_leaves_no_step_or_lingering_name() {
    let ctx = egui::Context::default();
    let mut e = editor(&ctx);
    e.edit_gesture(
        crate::app::develop::gestures::id::INSPECTOR,
        HoldKind::Pointer,
        Some(Step::new("Exposure", "+0.50")),
        |r| r.exposure = 0.5,
    );
    assert!(e.core.document.edit.history().in_gesture());
    e.edit_gesture(
        crate::app::develop::gestures::id::INSPECTOR,
        HoldKind::Pointer,
        Some(Step::new("Exposure", "0.00")),
        |r| r.exposure = 0.,
    );
    e.release_gesture(crate::app::develop::gestures::id::INSPECTOR);
    assert!(!e.core.document.edit.history().in_gesture());
    assert!(steps(&e).is_empty());
    e.change_edit(None, |r| r.contrast = 0.5);
    assert_eq!(steps(&e), ["Edit"]);
}

#[test]
fn a_drag_is_one_step_named_by_the_last_name_given_while_it_was_held() {
    let ctx = egui::Context::default();
    let mut e = editor(&ctx);
    e.edit_gesture(
        crate::app::develop::gestures::id::INSPECTOR,
        HoldKind::Pointer,
        Some(Step::new("Exposure", "+0.30")),
        |r| r.exposure = 0.3,
    );
    e.edit_gesture(
        crate::app::develop::gestures::id::INSPECTOR,
        HoldKind::Pointer,
        Some(Step::new("Exposure", "+0.50")),
        |r| r.exposure = 0.5,
    );
    e.release_gesture(crate::app::develop::gestures::id::INSPECTOR);
    let (all, applied) = e.core.document.edit.history().steps();
    assert_eq!(applied, 1);
    assert_eq!(
        (all[0].name.as_str(), all[0].value.as_str()),
        ("Exposure", "+0.50")
    );
}

#[test]
fn undo_never_reuses_the_previous_step_name_for_the_next_unnamed_edit() {
    let ctx = egui::Context::default();
    let mut e = editor(&ctx);
    e.change_edit(Some(Step::new("Exposure", "+0.50")), |r| r.exposure = 0.5);
    e.undo();
    assert!(steps(&e).is_empty());
    e.change_edit(None, |r| r.whites = 0.1);
    assert_eq!(steps(&e), ["Edit"]);
}

/// An editor for a photo with `presets` (each with an Amount), named and set
/// as XMP gives them.
fn preset_editor(ctx: &egui::Context, presets: &[(&str, &str)]) -> Editor {
    let mut e = editor(ctx);
    e.core.document.metadata = Some(crate::camera_data::Metadata {
        wb: [2., 1., 1.8],
        daylight_wb: [2., 1., 1.8],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    });
    let preset = |(name, settings): &(&str, &str)| {
        let text = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:HasSettings="True" crs:SupportsAmount="True" {settings}><crs:Name><rdf:Alt><rdf:li xml:lang="x-default">{name}</rdf:li></rdf:Alt></crs:Name></rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        crate::xmp::parse(std::path::Path::new(&format!("{name}.xmp")), &text).unwrap()
    };
    e.core.presets.library = std::sync::Arc::new(crate::presets::Library {
        presets: presets.iter().map(preset).collect(),
        errors: Vec::new(),
    });
    e
}

#[test]
fn the_preset_amount_drops_its_name_when_another_edit_ended_it() {
    let ctx = egui::Context::default();
    let mut e = preset_editor(&ctx, &[("Bright", r#"crs:Exposure2012="+1.00""#)]);
    e.apply_preset(0).unwrap();
    assert!(e.core.presets.amount.is_some());
    e.change_edit(None, |r| r.contrast = 0.2);
    assert_eq!(
        e.set_preset_amount(0.5),
        crate::app::presets::AmountChange::Same
    );
    assert!(e.core.presets.amount.is_none());
    assert_ne!(steps(&e).last().map(String::as_str), Some("Preset Amount"));
}

#[test]
fn the_preset_amount_drops_its_name_when_it_changes_nothing() {
    let ctx = egui::Context::default();
    let mut e = preset_editor(&ctx, &[("Bright", r#"crs:Exposure2012="+1.00""#)]);
    e.apply_preset(0).unwrap();
    assert!(e.core.presets.amount.is_some());
    let before = steps(&e);
    assert_eq!(
        e.set_preset_amount(1.),
        crate::app::presets::AmountChange::Same
    );
    assert_eq!(steps(&e), before);
    e.change_edit(None, |r| r.whites = 0.1);
    assert_ne!(steps(&e).last().map(String::as_str), Some("Preset Amount"));
}

#[test]
fn a_reset_of_settings_already_at_their_defaults_leaves_no_name() {
    let ctx = egui::Context::default();
    let mut e = editor(&ctx);
    e.reset_settings();
    assert!(steps(&e).is_empty());
    e.change_edit(None, |r| r.exposure = 0.5);
    assert_eq!(steps(&e), ["Edit"]);
}
