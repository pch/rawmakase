use super::*;
use crate::app::Module;
use crate::model::params::ParameterId;
use serde_json::Value;
fn json(value: impl serde::Serialize) -> Value {
    serde_json::to_value(value).unwrap()
}
use std::sync::Arc;
fn editor() -> (Editor, egui::Context) {
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.onboarding.visible = false;
    e.core.module = Module::Develop;
    let metadata = crate::camera_data::Metadata {
        width: 12,
        height: 8,
        wb: [1.; 3],
        ..Default::default()
    };
    e.core.document.metadata = Some(metadata.clone());
    e.core
        .document
        .set_image(Arc::new(crate::camera_data::CameraImage {
            recovered: Default::default(),
            width: 12,
            height: 8,
            pixels: vec![[0.2, 0.1, 0.05]; 96].into(),
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
    (e, ctx)
}
fn set(e: &mut Editor, ctx: &egui::Context, value: f32) -> Result<Outcome> {
    e.execute_command(
        Command::new(Operation::Set(Param::Setting(ParameterId::Exposure), value)),
        ctx,
    )
}
#[test]
fn every_automation_action_is_a_command_in_its_order() {
    let names = Action::names();
    for name in &names {
        assert!(
            registry::command_by_id(name).is_some(),
            "{name} is not a command"
        );
    }
    // The registry starts with them, in their order: automation's
    // `capabilities` lists them so.
    let ids: Vec<&str> = registry::COMMANDS
        .iter()
        .take(names.len())
        .map(|c| c.id)
        .collect();
    assert_eq!(ids, names);
}

#[test]
fn the_automation_action_names_are_unchanged() {
    assert_eq!(
        Action::names(),
        [
            "undo",
            "redo",
            "rating:0",
            "rating:1",
            "rating:2",
            "rating:3",
            "rating:4",
            "rating:5",
            "pick",
            "reject",
            "unflag",
            "label:red",
            "label:yellow",
            "label:green",
            "label:blue",
            "label:purple",
            "label:none",
            "toggle_label:red",
            "toggle_label:yellow",
            "toggle_label:green",
            "toggle_label:blue",
            "toggle_label:purple",
            "copy",
            "paste",
            "paste_previous",
            "sync",
            "reset",
            "auto_tone",
            "auto_white_balance",
            "curve:linear",
            "curve:medium_contrast",
            "curve:strong_contrast",
            "export_dialog",
            "export_previous",
            "toggle:bw",
            "treatment:bw",
            "treatment:color",
            "compare",
            "camera_thumbnail",
            "clipping",
            "zoom",
            "fit",
            "crop",
            "remove",
            "white_balance",
            "mask",
            "mixer:hue",
            "mixer:sat",
            "mixer:lum",
            "library",
            "develop",
            "loupe",
            "next",
            "previous",
            "panels:sides",
            "panels:all",
            "panels:left",
            "panels:right",
            "panels:filmstrip",
            "panels:presets",
            "chrome",
        ]
    );
}

#[test]
fn command_edit_records_history_and_undo_returns_post_action_state() {
    let (mut e, ctx) = editor();
    let initial = e.core.document.edit.recipe().exposure;
    set(&mut e, &ctx, 1.25).unwrap();
    assert_eq!(json(e.command_state())["values"]["exposure"], 1.25);
    assert!(e.core.document.edit.save_state().needs_save());
    assert!(e.core.automation.revision > 0);
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().exposure, initial);
    e.execute_command(Command::new(Operation::Action(Action::Redo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().exposure, 1.25);
}
#[test]
fn straighten_is_a_global_parameter_in_degrees() {
    let (mut e, ctx) = editor();
    e.execute_command(
        Command::new(Operation::Set(Param::Setting(ParameterId::Straighten), 1.5)),
        &ctx,
    )
    .unwrap();
    assert_eq!(e.core.document.edit.recipe().straighten, 1.5);
    assert_eq!(json(e.command_state())["values"]["straighten"], 1.5);
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().straighten, 0.);
}
#[test]
fn detail_parameters_edit_globally_record_history_and_reject_masks() {
    use crate::model::panels::{Panel, PanelState};

    let (mut e, ctx) = editor();
    let initial_luma = e.core.document.edit.recipe().noise_luma;
    let initial_masking = e.core.document.edit.recipe().sharpening_masking;
    // Switching off the Detail panel turns back on when a Detail parameter changes.
    e.core
        .document
        .edit
        .setup_mut()
        .panels
        .set(Panel::Detail, PanelState::Off);

    e.execute_command(
        Command::new(Operation::Set(
            Param::Setting(ParameterId::LuminanceNoise),
            20.,
        )),
        &ctx,
    )
    .unwrap();
    assert!((e.core.document.edit.recipe().noise_luma - 0.2).abs() < 1e-6);
    assert_eq!(
        e.core.document.edit.recipe().panels.state(Panel::Detail),
        PanelState::On
    );
    assert_eq!(json(e.command_state())["values"]["luminance_noise"], 20.);

    e.execute_command(
        Command::new(Operation::Set(
            Param::Setting(ParameterId::SharpeningMasking),
            75.,
        )),
        &ctx,
    )
    .unwrap();
    assert!((e.core.document.edit.recipe().sharpening_masking - 0.75).abs() < 1e-6);
    assert_eq!(json(e.command_state())["values"]["sharpening_masking"], 75.);

    let history_names: Vec<&str> = e
        .core
        .document
        .edit
        .history()
        .steps()
        .0
        .iter()
        .map(|row| row.step().name.as_str())
        .collect();
    assert!(
        history_names.ends_with(&["Luminance Noise Reduction", "Sharpening Masking"]),
        "unexpected history: {history_names:?}"
    );

    // Each edit is one undo step.
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(
        e.core.document.edit.recipe().sharpening_masking,
        initial_masking
    );
    assert!((e.core.document.edit.recipe().noise_luma - 0.2).abs() < 1e-6);
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().noise_luma, initial_luma);

    // Mask scope is rejected without altering the global recipe.
    e.core
        .document
        .edit
        .setup_mut()
        .masks
        .push(Default::default());
    let state = e.command_state();
    let mut masked = Command::new(Operation::Set(
        Param::Setting(ParameterId::LuminanceNoise),
        40.,
    ));
    masked.target = Target {
        mask: Some(0),
        generation: Some(state.generation),
        revision: Some(state.revision),
        ..Default::default()
    };
    let err = e.execute_command(masked, &ctx).unwrap_err();
    assert_eq!(err.code, "unsupported_parameter");
    assert_eq!(e.core.document.edit.recipe().noise_luma, initial_luma);

    // Relative turns on a Detail parameter turn on a switched-off Detail panel,
    // coalesce into one undo step, and also reject mask scope.
    e.core
        .document
        .edit
        .setup_mut()
        .panels
        .set(Panel::Detail, PanelState::Off);
    let initial_amount = e.core.document.edit.recipe().sharpening;
    let initial_shown = json(e.command_state())["values"]["sharpening_amount"]
        .as_f64()
        .unwrap();
    e.execute_command(
        Command::new(Operation::Adjust(
            Param::Setting(ParameterId::SharpeningAmount),
            1,
        )),
        &ctx,
    )
    .unwrap();
    e.execute_command(
        Command::new(Operation::Adjust(
            Param::Setting(ParameterId::SharpeningAmount),
            2,
        )),
        &ctx,
    )
    .unwrap();
    assert_eq!(
        e.core.document.edit.recipe().panels.state(Panel::Detail),
        PanelState::On
    );
    assert!(
        (json(e.command_state())["values"]["sharpening_amount"]
            .as_f64()
            .unwrap()
            - (initial_shown + 3.))
            .abs()
            < 1e-3
    );
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert!((e.core.document.edit.recipe().sharpening - initial_amount).abs() < 1e-6);

    let state = e.command_state();
    let mut masked_turn = Command::new(Operation::Adjust(
        Param::Setting(ParameterId::SharpeningAmount),
        1,
    ));
    masked_turn.target = Target {
        mask: Some(0),
        generation: Some(state.generation),
        revision: Some(state.revision),
        ..Default::default()
    };
    let err = e.execute_command(masked_turn, &ctx).unwrap_err();
    assert_eq!(err.code, "unsupported_parameter");
    assert!((e.core.document.edit.recipe().sharpening - initial_amount).abs() < 1e-6);
}
#[test]
fn presets_are_listed_and_applied_by_name_as_one_history_step() {
    let (mut e, ctx) = editor();
    let xmp = |exposure: &str| {
        format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:HasSettings="True" crs:Exposure2012="{exposure}"/></rdf:RDF></x:xmpmeta>"#
        )
    };
    let preset = |name: &str, exposure: &str| crate::xmp::Preset {
        name: name.into(),
        group: "Mine".into(),
        ..crate::xmp::parse(std::path::Path::new(&format!("{name}.xmp")), &xmp(exposure)).unwrap()
    };
    assert_eq!(
        e.execute_command(Command::new(Operation::Presets { group: None }), &ctx)
            .unwrap_err()
            .code,
        "not_ready"
    );
    e.core.presets.library = Arc::new(crate::presets::Library {
        presets: vec![preset("Bright", "+1.00"), preset("Brighter", "+2.00")],
        errors: Vec::new(),
    });
    e.core.presets.scanned = true;
    let listed = json(
        e.execute_command(Command::new(Operation::Presets { group: None }), &ctx)
            .unwrap(),
    );
    assert_eq!(listed["presets"][1]["name"], "Brighter");
    assert_eq!(listed["presets"][1]["group"], "Mine");
    let named = |name: &str| {
        Command::new(Operation::Preset(PresetTarget::Name {
            name: name.into(),
            group: None,
        }))
    };
    let applied = json(e.execute_command(named("bright"), &ctx).unwrap());
    assert_eq!(applied["applied"]["name"], "Bright");
    assert_eq!(e.core.document.edit.recipe().exposure, 1.);
    assert_eq!(json(e.command_state())["preset"], "Bright");
    let (steps, applied) = e.core.document.edit.history().steps();
    assert_eq!(steps[applied - 1].name, "Preset");
    // Applied again after another edit, it is still named for the preset.
    set(&mut e, &ctx, 0.5).unwrap();
    e.execute_command(named("bright"), &ctx).unwrap();
    let (steps, applied) = e.core.document.edit.history().steps();
    assert_eq!(steps[applied - 1].name, "Preset");
    assert_eq!(steps[applied - 1].value, "Bright");
    // Applied once more, it changes nothing and leaves no name for the next edit.
    e.execute_command(named("bright"), &ctx).unwrap();
    set(&mut e, &ctx, 0.25).unwrap();
    let (steps, applied) = e.core.document.edit.history().steps();
    assert_ne!(steps[applied - 1].name, "Preset");
    // An edit no listed preset made names none.
    e.core.document.edit.setup_mut().preset_name = "Imported Lightroom edit".into();
    assert_eq!(json(e.command_state())["preset"], Value::Null);
    assert_eq!(
        e.execute_command(named("Bri"), &ctx).unwrap_err().code,
        "ambiguous"
    );
    e.core.module = Module::Library;
    assert_eq!(
        e.execute_command(named("Brighter"), &ctx).unwrap_err().code,
        "no_document"
    );
    assert_eq!(e.core.document.edit.recipe().exposure, 0.25);
}
#[test]
fn profiles_are_listed_reported_in_state_and_set_as_one_history_step() {
    let (mut e, ctx) = editor();
    let meta = crate::camera_data::Metadata {
        width: 12,
        height: 8,
        wb: [1.; 3],
        make: "Test".into(),
        model: "Camera".into(),
        cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
        ..Default::default()
    };
    e.core.document.metadata = Some(meta.clone());
    let listed = crate::camera_profiles::listed_from(&[], &meta);
    e.core.document.profiles = listed.profiles;
    e.core.document.profile_groups = listed.groups;

    // Initial RAW state with no chosen profile reports Default (camera matrix) and null amount.
    let initial_state = json(e.command_state());
    assert_eq!(initial_state["profile"], "Default (camera matrix)");
    assert_eq!(initial_state["profile_amount"], Value::Null);

    // Listing profiles includes camera-matrix first (active) plus built-in profiles and film looks.
    let all = json(
        e.execute_command(Command::new(Operation::Profiles { group: None }), &ctx)
            .unwrap(),
    );
    let profiles = all["profiles"].as_array().unwrap();
    assert_eq!(profiles[0]["id"], "camera-matrix");
    assert_eq!(profiles[0]["name"], "Default (camera matrix)");
    assert_eq!(profiles[0]["active"], true);
    assert_eq!(profiles[0]["supports_amount"], false);

    // Group filter returns only matching group entries.
    let film_group = crate::camera_profiles::film_looks::GROUP;
    let grouped = json(
        e.execute_command(
            Command::new(Operation::Profiles {
                group: Some(film_group.to_lowercase()),
            }),
            &ctx,
        )
        .unwrap(),
    );
    let film_profiles = grouped["profiles"].as_array().unwrap();
    assert!(!film_profiles.is_empty());
    assert!(film_profiles.iter().all(|p| p["group"] == film_group));

    // Set a look profile with explicit amount in one History step.
    let look_id = film_profiles[0]["id"].as_str().unwrap().to_owned();
    let look_name = film_profiles[0]["name"].as_str().unwrap().to_owned();
    let applied = json(
        e.execute_command(
            Command::new(Operation::Profile {
                target: ProfileTarget::Id(look_id.clone()),
                amount: Some(0.75),
            }),
            &ctx,
        )
        .unwrap(),
    );
    assert_eq!(applied["profile"]["id"], look_id);
    assert_eq!(applied["profile"]["name"], look_name);
    assert_eq!(applied["profile"]["supports_amount"], true);
    assert_eq!(applied["profile"]["amount"], 75.0);
    assert_eq!(applied["profile"]["changed"], true);

    let after = json(e.command_state());
    assert_eq!(after["profile"], look_name);
    assert_eq!(after["profile_amount"], 75.0);
    let (steps, cursor) = e.core.document.edit.history().steps();
    assert_eq!(steps[cursor - 1].name, "Profile");
    let count_after_set = cursor;

    // Re-selecting the active profile without amount is a no-op that preserves amount.
    let noop = json(
        e.execute_command(
            Command::new(Operation::Profile {
                target: ProfileTarget::Name {
                    name: look_name.clone(),
                    group: Some(film_group.into()),
                },
                amount: None,
            }),
            &ctx,
        )
        .unwrap(),
    );
    assert_eq!(noop["profile"]["changed"], false);
    assert_eq!(noop["profile"]["amount"], 75.0);
    assert_eq!(e.core.document.edit.history().steps().1, count_after_set);

    // Adjusting Profile Amount alone creates one Profile Amount History step.
    let tuned = json(
        e.execute_command(
            Command::new(Operation::Profile {
                target: ProfileTarget::Current,
                amount: Some(1.25),
            }),
            &ctx,
        )
        .unwrap(),
    );
    assert_eq!(tuned["profile"]["changed"], true);
    assert_eq!(tuned["profile"]["amount"], 125.0);
    assert_eq!(json(e.command_state())["profile_amount"], 125.0);
    let (steps, cursor) = e.core.document.edit.history().steps();
    assert_eq!(steps[cursor - 1].name, "Profile Amount");

    // Undo reverts amount, then reverts the profile switch in one step each.
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(json(e.command_state())["profile"], look_name);
    assert_eq!(json(e.command_state())["profile_amount"], 75.0);
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(
        json(e.command_state())["profile"],
        "Default (camera matrix)"
    );
    assert_eq!(json(e.command_state())["profile_amount"], Value::Null);

    // Setting a monochrome profile transitions Treatment to B&W and Undo restores Color.
    let mut mono = (*e
        .core
        .document
        .profiles
        .iter()
        .find(|p| p.supports_amount())
        .unwrap()
        .as_ref())
    .clone();
    mono.name = "Test Monochrome".into();
    let mono_enhanced = mono.enhanced.as_mut().unwrap();
    mono_enhanced.uuid = "11111111222233334444555566667777".into();
    mono_enhanced.monochrome = true;
    e.core.document.profiles.push(Arc::new(mono));
    let listed_with_mono = json(
        e.execute_command(Command::new(Operation::Profiles { group: None }), &ctx)
            .unwrap(),
    );
    let mono_entry = listed_with_mono["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Test Monochrome")
        .expect("monochrome profile listed");
    assert_eq!(mono_entry["monochrome"], true);
    e.execute_command(
        Command::new(Operation::Profile {
            target: ProfileTarget::Name {
                name: "Test Monochrome".into(),
                group: None,
            },
            amount: None,
        }),
        &ctx,
    )
    .unwrap();
    assert_eq!(json(e.command_state())["black_and_white"], true);
    assert_eq!(json(e.command_state())["profile"], "Test Monochrome");
    // Switching away from a monochrome profile back to a color profile restores Color.
    e.execute_command(
        Command::new(Operation::Profile {
            target: ProfileTarget::Id(look_id.clone()),
            amount: None,
        }),
        &ctx,
    )
    .unwrap();
    assert_eq!(json(e.command_state())["black_and_white"], false);
    assert_eq!(json(e.command_state())["profile"], look_name);
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(json(e.command_state())["black_and_white"], true);
    assert_eq!(json(e.command_state())["profile"], "Test Monochrome");
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(json(e.command_state())["black_and_white"], false);
    assert_eq!(
        json(e.command_state())["profile"],
        "Default (camera matrix)"
    );

    // Amount-only updates work on an embedded look absent from document.profiles,
    // returning id: null while updating state.profile_amount as one undo step.
    let mut embedded = (*e
        .core
        .document
        .profiles
        .iter()
        .find(|p| p.supports_amount())
        .unwrap()
        .as_ref())
    .clone();
    embedded.name = "Embedded Look".into();
    embedded.enhanced.as_mut().unwrap().uuid = "99999999888877776666555544443333".into();
    e.core.document.edit.setup_mut().profile = Some(Arc::new(embedded));
    e.core.document.edit.setup_mut().profile_amount = 1.0;
    let embedded_tuned = json(
        e.execute_command(
            Command::new(Operation::Profile {
                target: ProfileTarget::Current,
                amount: Some(0.6),
            }),
            &ctx,
        )
        .unwrap(),
    );
    assert_eq!(embedded_tuned["profile"]["id"], Value::Null);
    assert_eq!(embedded_tuned["profile"]["name"], "Embedded Look");
    assert_eq!(embedded_tuned["profile"]["amount"], 60.0);
    assert_eq!(json(e.command_state())["profile_amount"], 60.0);
    e.core.document.edit.setup_mut().profile = None;
    e.core.document.edit.setup_mut().profile_amount = 1.0;

    // Passing amount on a profile that does not support Amount fails without mutating.
    assert_eq!(
        e.execute_command(
            Command::new(Operation::Profile {
                target: ProfileTarget::Name {
                    name: crate::camera_profiles::open::STANDARD.into(),
                    group: None,
                },
                amount: Some(0.5),
            }),
            &ctx,
        )
        .unwrap_err()
        .code,
        "unsupported_amount"
    );
    assert_eq!(
        json(e.command_state())["profile"],
        "Default (camera matrix)"
    );

    // Setting a non-amount profile reports null profile_amount and refuses Current amount updates.
    e.execute_command(
        Command::new(Operation::Profile {
            target: ProfileTarget::Name {
                name: crate::camera_profiles::open::STANDARD.into(),
                group: None,
            },
            amount: None,
        }),
        &ctx,
    )
    .unwrap();
    assert_eq!(
        json(e.command_state())["profile"],
        crate::camera_profiles::open::STANDARD
    );
    assert_eq!(json(e.command_state())["profile_amount"], Value::Null);
    assert_eq!(
        e.execute_command(
            Command::new(Operation::Profile {
                target: ProfileTarget::Current,
                amount: Some(0.5),
            }),
            &ctx,
        )
        .unwrap_err()
        .code,
        "unsupported_amount"
    );

    // Mask scope, stale target, busy modal, loading state, missing profile,
    // and Library mode are refused cleanly.
    let mut masked = Command::new(Operation::Profile {
        target: ProfileTarget::Id("camera-matrix".into()),
        amount: None,
    });
    masked.target.mask = Some(0);
    masked.target.generation = Some(e.core.document.load_id());
    masked.target.revision = Some(e.core.automation.revision);
    assert_eq!(
        e.execute_command(masked, &ctx).unwrap_err().code,
        "unsupported_scope"
    );
    let mut stale = Command::new(Operation::Profile {
        target: ProfileTarget::Id("camera-matrix".into()),
        amount: None,
    });
    stale.target.generation = Some(e.core.document.load_id() + 1);
    assert_eq!(
        e.execute_command(stale, &ctx).unwrap_err().code,
        "stale_target"
    );
    e.preferences.open = true;
    assert_eq!(
        e.execute_command(
            Command::new(Operation::Profile {
                target: ProfileTarget::Id("camera-matrix".into()),
                amount: None,
            }),
            &ctx,
        )
        .unwrap_err()
        .code,
        "busy"
    );
    e.preferences.open = false;
    let (loading_gen, _) = e.core.document.start_load();
    assert_eq!(
        e.execute_command(Command::new(Operation::Profiles { group: None }), &ctx)
            .unwrap_err()
            .code,
        "not_ready"
    );
    assert_eq!(
        e.execute_command(
            Command::new(Operation::Profile {
                target: ProfileTarget::Id("camera-matrix".into()),
                amount: None,
            }),
            &ctx,
        )
        .unwrap_err()
        .code,
        "not_ready"
    );
    e.core.document.finish_load(loading_gen);
    assert_eq!(
        e.execute_command(
            Command::new(Operation::Profile {
                target: ProfileTarget::Id("/etc/hosts".into()),
                amount: None,
            }),
            &ctx,
        )
        .unwrap_err()
        .code,
        "not_found"
    );

    // Rendered photos do not offer camera-matrix.
    let rendered = crate::camera_data::Metadata {
        source: crate::camera_data::Source::Rendered,
        ..meta
    };
    e.core.document.metadata = Some(rendered.clone());
    let rendered_listed = crate::camera_profiles::listed_from(&[], &rendered);
    e.core.document.profiles = rendered_listed.profiles;
    e.core.document.profile_groups = rendered_listed.groups;
    let rendered_profiles = json(
        e.execute_command(Command::new(Operation::Profiles { group: None }), &ctx)
            .unwrap(),
    );
    assert!(
        rendered_profiles["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["id"] != "camera-matrix")
    );
    assert_eq!(
        e.execute_command(
            Command::new(Operation::Profile {
                target: ProfileTarget::Id("camera-matrix".into()),
                amount: None,
            }),
            &ctx,
        )
        .unwrap_err()
        .code,
        "not_found"
    );

    // Library mode reports null profile and refuses profiles/profile.
    e.core.module = Module::Library;
    assert_eq!(json(e.command_state())["profile"], Value::Null);
    assert_eq!(json(e.command_state())["profile_amount"], Value::Null);
    assert_eq!(
        e.execute_command(Command::new(Operation::Profiles { group: None }), &ctx)
            .unwrap_err()
            .code,
        "no_document"
    );
    assert_eq!(
        e.execute_command(
            Command::new(Operation::Profile {
                target: ProfileTarget::Id(look_id),
                amount: None,
            }),
            &ctx,
        )
        .unwrap_err()
        .code,
        "no_document"
    );
}
#[test]
fn edits_reject_library_loading_modal_and_stale_targets() {
    let (mut e, ctx) = editor();
    let original = e.core.document.edit.recipe().clone();
    e.core.module = Module::Library;
    assert_eq!(set(&mut e, &ctx, 1.).unwrap_err().code, "no_document");
    e.core.module = Module::Develop;
    e.preferences.open = true;
    assert_eq!(set(&mut e, &ctx, 1.).unwrap_err().code, "busy");
    e.preferences.open = false;
    let (generation, _) = e.core.document.start_load();
    assert_eq!(set(&mut e, &ctx, 1.).unwrap_err().code, "not_ready");
    e.core.document.finish_load(generation);
    let mut command = Command::new(Operation::Set(Param::Setting(ParameterId::Exposure), 1.));
    command.target.generation = Some(generation + 1);
    assert_eq!(
        e.execute_command(command, &ctx).unwrap_err().code,
        "stale_target"
    );
    assert_eq!(*e.core.document.edit.recipe(), original);
}
#[test]
fn explicit_mask_has_local_units_and_rejects_stale_index() {
    let (mut e, ctx) = editor();
    e.core
        .document
        .edit
        .setup_mut()
        .masks
        .push(Default::default());
    let target = Target {
        mask: Some(0),
        generation: Some(e.core.document.load_id()),
        revision: Some(e.core.automation.revision),
        ..Default::default()
    };
    let command = Command {
        operation: Operation::Set(Param::Setting(ParameterId::Temperature), 35.),
        target: target.clone(),
    };
    let global = e.core.document.edit.recipe().temperature;
    e.execute_command(command.clone(), &ctx).unwrap();
    assert_eq!(e.core.document.edit.recipe().temperature, global);
    assert_eq!(
        e.core.document.edit.recipe().masks[0].adjust.temperature,
        0.35
    );
    assert_eq!(
        e.execute_command(command, &ctx).unwrap_err().code,
        "stale_target"
    );
    let target = Target {
        revision: Some(e.core.automation.revision),
        ..target
    };
    let before = e.core.document.edit.recipe().clone();
    assert_eq!(
        e.execute_command(
            Command {
                operation: Operation::Set(Param::Setting(ParameterId::Vibrance), 20.),
                target
            },
            &ctx
        )
        .unwrap_err()
        .code,
        "unsupported_parameter"
    );
    assert_eq!(*e.core.document.edit.recipe(), before);
}
/// A command's History step names its mask as the mask list does: by the
/// name it was given, or by its place.
#[test]
fn a_mask_commands_step_names_the_mask_as_the_list_does() {
    let (mut e, ctx) = editor();
    let masks = &mut e.core.document.edit.setup_mut().masks;
    masks.push(crate::model::masks::MaskGroup {
        name: "Sky".into(),
        ..Default::default()
    });
    masks.push(Default::default());
    for mask in [0, 1] {
        e.command_state();
        let mut command = Command::new(Operation::Set(Param::Setting(ParameterId::Exposure), 1.));
        command.target = Target {
            mask: Some(mask),
            generation: Some(e.core.document.load_id()),
            revision: Some(e.core.automation.revision),
            ..Default::default()
        };
        e.execute_command(command, &ctx).unwrap();
    }
    let (steps, applied) = e.core.document.edit.history().steps();
    let names: Vec<&str> = steps[..applied].iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Sky Exposure", "Mask Exposure"]);
}
#[test]
fn black_white_action_matches_existing_treatment_workflow() {
    let (mut e, ctx) = editor();
    let (mut reference, reference_ctx) = editor();
    crate::app::testing::in_edit_frame(&reference_ctx, &mut reference, |r| r.toggle_treatment());
    e.execute_command(Command::new(Operation::Action(Action::ToggleMono)), &ctx)
        .unwrap();
    assert_eq!(
        e.core.document.edit.recipe(),
        reference.core.document.edit.recipe()
    );
}
#[test]
fn named_actions_are_discoverable_and_parameter_values_are_finite() {
    for name in Action::names() {
        assert_eq!(Action::parse(name).unwrap().name(), name);
    }
    let (mut e, ctx) = editor();
    assert_eq!(
        set(&mut e, &ctx, f32::NAN).unwrap_err().code,
        "invalid_value"
    );
    let capabilities = e
        .execute_command(Command::new(Operation::Capabilities), &ctx)
        .unwrap();
    let capabilities = json(capabilities);
    assert_eq!(capabilities["protocol"], PROTOCOL);
    assert!(
        capabilities["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == "temperature"
                && v["unit"] == "kelvin"
                && v["mask_unit"] == "percent")
    );
    assert!(
        capabilities["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == "straighten"
                && v["unit"] == "degrees"
                && v["min"] == -45.
                && v["max"] == 45.
                && v["mask"] == false)
    );
    for (name, unit, min, max) in [
        ("sharpening_amount", "amount", 0., 150.),
        ("sharpening_radius", "pixels", 0.5, 3.),
        ("sharpening_detail", "percent", 0., 100.),
        ("sharpening_masking", "percent", 0., 100.),
        ("luminance_noise", "percent", 0., 100.),
        ("luminance_detail", "percent", 0., 100.),
        ("luminance_contrast", "percent", 0., 100.),
        ("color_noise", "percent", 0., 100.),
        ("color_noise_detail", "percent", 0., 100.),
        ("color_noise_smoothness", "percent", 0., 100.),
    ] {
        assert!(
            capabilities["parameters"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["name"] == name
                    && v["unit"] == unit
                    && v["min"] == min
                    && v["max"] == max
                    && v["mask"] == false),
            "missing capability for {name}"
        );
    }
}
#[test]
fn refused_open_does_not_claim_another_photo_opened() -> anyhow::Result<()> {
    let (mut e, ctx) = editor();
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let missing = photos.join("missing.DNG");
    std::fs::write(&missing, b"fixture")?;
    let db = dir.path().join("catalog.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&db)?;
    catalog.add_folder(&photos)?;
    drop(catalog);
    e.set_library(crate::app::library::Library::load(&db, ctx.clone())?);
    let id = e.core.library.as_ref().unwrap().session.photos()[0].id;
    std::fs::remove_file(missing)?;
    e.core.document.catalog_photo = Some(PhotoId(999));
    let error = e
        .execute_command(Command::new(Operation::Open(PhotoTarget::Id(id))), &ctx)
        .unwrap_err();
    assert_eq!(error.code, "not_editable");
    assert_eq!(e.core.document.catalog_photo, Some(PhotoId(999)));
    assert!(e.core.module == Module::Develop);
    Ok(())
}
#[test]
fn a_jpeg_opens_in_develop_by_command() -> anyhow::Result<()> {
    let (mut e, ctx) = editor();
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    image::RgbImage::new(8, 8).save(photos.join("a.jpg"))?;
    let db = dir.path().join("catalog.rawmakase");
    crate::catalog::Catalog::create(&db)?.add_folder(&photos)?;
    e.set_library(crate::app::library::Library::load(&db, ctx.clone())?);
    e.core.module = Module::Library;
    let id = e.core.library.as_ref().unwrap().session.photos()[0].id;
    let outcome = e
        .execute_command(Command::new(Operation::Open(PhotoTarget::Id(id))), &ctx)
        .map_err(|error| anyhow::anyhow!("{}: {}", error.code, error.message))?;
    assert!(matches!(outcome, Outcome::Opened { .. }));
    assert_eq!(e.core.document.catalog_photo, Some(id));
    assert!(e.core.module == Module::Develop);
    Ok(())
}
/// Next and Previous in Develop pass over a photo Develop can't edit, as the
/// arrow keys do.
#[test]
fn navigating_develop_by_command_steps_past_a_photo_it_cannot_edit() -> anyhow::Result<()> {
    use image::ImageEncoder;
    let (mut e, ctx) = editor();
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    image::RgbImage::new(8, 8).save(photos.join("a.jpg"))?;
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(photos.join("b.jpg"))?);
    encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
    encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
    image::RgbImage::new(8, 8).save(photos.join("c.jpg"))?;
    let db = dir.path().join("catalog.rawmakase");
    crate::catalog::Catalog::create(&db)?.add_folder(&photos)?;
    e.set_library(crate::app::library::Library::load(&db, ctx.clone())?);
    e.core.module = Module::Library;
    let library = e.core.library.as_ref().unwrap();
    let id = |name: &str| {
        library
            .session
            .photos()
            .iter()
            .find(|p| p.filename == name)
            .map(|p| p.id)
            .unwrap()
    };
    let (a, b, c) = (id("a.jpg"), id("b.jpg"), id("c.jpg"));
    assert_eq!(library.navigate(a, 1), Some(b));
    let run = |e: &mut Editor, operation| {
        e.execute_command(Command::new(operation), &ctx)
            .map_err(|error| anyhow::anyhow!("{}: {}", error.code, error.message))
    };
    run(&mut e, Operation::Open(PhotoTarget::Id(a)))?;
    run(&mut e, Operation::Navigate(1))?;
    assert_eq!(e.core.document.catalog_photo, Some(c));
    run(&mut e, Operation::Navigate(-1))?;
    assert_eq!(e.core.document.catalog_photo, Some(a));
    Ok(())
}
#[test]
fn output_job_publishes_the_captured_revision_and_never_clobbers() -> anyhow::Result<()> {
    let (mut e, ctx) = editor();
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("synthetic.dng");
    // The decoded synthetic pixels are supplied directly; no private RAW fixture.
    std::fs::write(&source, b"synthetic")?;
    e.core.document.opened_at(source);
    let path = dir.path().join("preview.jpg");
    let result = e
        .execute_command(
            Command::new(Operation::Output {
                path: path.clone(),
                fit: Some(crate::export_settings::Fit::long_edge(16)),
                space: crate::color::OutputSpace::Srgb,
                quality: None,
                ppi: None,
                output_sharpening: None,
            }),
            &ctx,
        )
        .unwrap();
    let result = json(result);
    let id = result["job_id"].as_u64().unwrap();
    let revision = result["revision"].clone();
    set(&mut e, &ctx, 1.).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let job = loop {
        let job = e
            .execute_command(Command::new(Operation::Job(id)), &ctx)
            .unwrap();
        let job = json(job);
        if job["status"] != "running" {
            break job;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "output never completed"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    assert_eq!(job["status"], "completed", "{job}");
    assert_eq!(job["revision"], revision);
    assert!(path.is_file());
    assert_eq!(
        e.execute_command(
            Command::new(Operation::Output {
                path,
                fit: Some(crate::export_settings::Fit::long_edge(16)),
                space: crate::color::OutputSpace::Srgb,
                quality: None,
                ppi: None,
                output_sharpening: None,
            }),
            &ctx
        )
        .unwrap_err()
        .code,
        "already_exists"
    );
    Ok(())
}

/// Output exports the open photo only once its edit is final, as Export does:
/// a Lightroom edit still being applied (or Auto, Upright, a protected edit)
/// is refused, and nothing is written.
#[test]
fn output_waits_for_the_open_photo_as_export_does() -> anyhow::Result<()> {
    let (mut e, ctx) = editor();
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("synthetic.dng");
    std::fs::write(&source, b"synthetic")?;
    e.core.document.opened_at(source);
    e.core.document.pending_lightroom = Some("<x:xmpmeta/>".into());
    let path = dir.path().join("early.jpg");
    let error = e
        .execute_command(
            Command::new(Operation::Output {
                path: path.clone(),
                fit: Some(crate::export_settings::Fit::long_edge(16)),
                space: crate::color::OutputSpace::Srgb,
                quality: None,
                ppi: None,
                output_sharpening: None,
            }),
            &ctx,
        )
        .unwrap_err();
    assert_eq!(error.code, "not_ready", "{}", error.message);
    assert!(error.message.contains("Lightroom"), "{}", error.message);
    assert!(!path.exists());
    // The state says why, so a client knows what it waits for.
    let state = json(e.command_state());
    let why = state["output_waits"].as_str().unwrap_or_default();
    assert!(why.contains("Lightroom"), "{state}");
    // A protected edit doesn't clear by waiting: `protected`, with its reason.
    e.core.document.pending_lightroom = None;
    e.core
        .document
        .edit
        .save_state_mut()
        .protect("its History is from a newer RAWmakase".into());
    let error = e
        .execute_command(
            Command::new(Operation::Output {
                path: path.clone(),
                fit: Some(crate::export_settings::Fit::long_edge(16)),
                space: crate::color::OutputSpace::Srgb,
                quality: None,
                ppi: None,
                output_sharpening: None,
            }),
            &ctx,
        )
        .unwrap_err();
    assert_eq!(error.code, "protected", "{}", error.message);
    assert!(error.message.contains("newer"), "{}", error.message);
    assert!(!path.exists());
    Ok(())
}

/// An Upright analysis that failed isn't running: Export says so, rather
/// than that it is still analysing.
#[test]
fn an_upright_analysis_that_isnt_running_is_not_said_to_be() -> anyhow::Result<()> {
    let (mut e, _ctx) = editor();
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("synthetic.dng");
    std::fs::write(&source, b"synthetic")?;
    e.core.document.opened_at(source);
    e.core.document.edit.setup_mut().upright.mode = crate::model::transform::UprightMode::Auto;
    assert!(!e.core.document.upright.is_running());
    let why = e.open_photo_unready().unwrap();
    assert!(!why.contains("still"), "{why}");
    assert!(why.contains("Upright"), "{why}");
    // On the half-size draft the analysis hasn't started yet: it does once
    // the full size is here, so it is still to come.
    let mut draft = (**e.core.document.full().unwrap()).clone();
    draft.fast = true;
    e.core.document.set_image(Arc::new(draft));
    e.core.document.edit.setup_mut().upright.mode = crate::model::transform::UprightMode::Auto;
    let why = e.open_photo_unready().unwrap();
    assert!(why.contains("still"), "{why}");
    Ok(())
}

/// An export the path's format can't hold in its color space is refused before a job
/// starts, and nothing is written; ProPhoto RGB as TIFF is exported with its profile.
#[test]
fn an_output_in_a_colour_space_its_format_cant_hold_is_refused() -> anyhow::Result<()> {
    use crate::color::OutputSpace;
    let (mut e, ctx) = editor();
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("synthetic.dng");
    std::fs::write(&source, b"synthetic")?;
    e.core.document.opened_at(source);
    let output = |e: &mut Editor, path: &std::path::Path, space| {
        e.execute_command(
            Command::new(Operation::Output {
                path: path.to_path_buf(),
                fit: Some(crate::export_settings::Fit::long_edge(16)),
                space,
                quality: None,
                ppi: None,
                output_sharpening: None,
            }),
            &ctx,
        )
    };
    for name in ["wide.jpg", "wide.png"] {
        let path = dir.path().join(name);
        let error = output(&mut e, &path, OutputSpace::ProPhoto).unwrap_err();
        assert_eq!(error.code, "invalid_request", "{name}");
        assert!(error.message.contains("TIFF"), "{}", error.message);
        assert!(!path.exists());
    }
    let path = dir.path().join("wide.tif");
    let id = json(output(&mut e, &path, OutputSpace::ProPhoto).unwrap())["job_id"]
        .as_u64()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let job = json(
            e.execute_command(Command::new(Operation::Job(id)), &ctx)
                .unwrap(),
        );
        if job["status"] != "running" {
            assert_eq!(job["status"], "completed", "{job}");
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "output never completed"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let facts = crate::exif::colour_facts(&path).unwrap();
    assert_eq!(facts.color_space, Some(0xffff));
    Ok(())
}

/// Control/MCP `Operation::Output` (`preview` and `export`) honors the active
/// `Session::sdr_rendition` preference on HDR edits.
#[test]
fn operation_output_honors_session_sdr_rendition() -> anyhow::Result<()> {
    use crate::color::OutputSpace;
    use crate::model::hdr::SdrRenditionMode;
    let (mut e, ctx) = editor();
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("synthetic.dng");
    std::fs::write(&source, b"synthetic")?;
    let metadata = crate::camera_data::Metadata {
        width: 16,
        height: 12,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let pixels = (0..16 * 12)
        .map(|i| {
            let v = if i % 16 < 8 { 0.08 } else { 0.85 };
            [v, v * 0.9, v * 0.8]
        })
        .collect::<Vec<_>>();
    e.core.document.metadata = Some(metadata.clone());
    e.core
        .document
        .set_image(Arc::new(crate::camera_data::CameraImage {
            recovered: Default::default(),
            width: 16,
            height: 12,
            pixels: pixels.into(),
            metadata: metadata.clone(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
    e.core.document.opened_at(source);
    let profile = crate::camera_profiles::CameraProfile::creative_for_test(&metadata);
    e.change_edit(None, |r| {
        r.profile = Some(std::sync::Arc::new(profile));
        r.hdr.enabled = true;
        r.exposure = 2.0;
    });

    let run = |e: &mut Editor, name: &str| -> anyhow::Result<Vec<u8>> {
        let path = dir.path().join(name);
        let id = json(
            e.execute_command(
                Command::new(Operation::Output {
                    path: path.clone(),
                    fit: Some(crate::export_settings::Fit::long_edge(16)),
                    space: OutputSpace::Srgb,
                    quality: None,
                    ppi: None,
                    output_sharpening: None,
                }),
                &ctx,
            )
            .unwrap(),
        )["job_id"]
            .as_u64()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let job = json(
                e.execute_command(Command::new(Operation::Job(id)), &ctx)
                    .unwrap(),
            );
            if job["status"] != "running" {
                assert_eq!(job["status"], "completed", "{job}");
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "output never completed"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Ok(image::open(&path)?.to_rgb8().into_raw())
    };

    e.core.session.sdr_rendition = SdrRenditionMode::HdrOff;
    let hdr_off = run(&mut e, "hdr-off.png")?;
    e.core.session.sdr_rendition = SdrRenditionMode::CameraRaw;
    let camera_raw = run(&mut e, "camera-raw.png")?;
    assert_ne!(
        hdr_off, camera_raw,
        "Operation::Output must render Camera Raw SDR when Session::sdr_rendition is CameraRaw"
    );
    Ok(())
}

/// Control export supports desktop Resize to Fit, Output Sharpening, JPEG
/// quality and PPI resolution tags, matching a direct desktop Export job
/// byte-for-byte, and refuses incompatible combinations before starting a job.
#[test]
fn output_export_applies_fit_sharpening_quality_and_ppi_and_refuses_invalid() -> anyhow::Result<()>
{
    use crate::export_settings::{
        ExportSettings, Fit, FitMode, Format, OutputSharpening, SharpenAmount, SharpenMedia,
        SizeUnit,
    };
    let (mut e, ctx) = editor();
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("synthetic.dng");
    std::fs::write(&source, b"synthetic")?;
    e.core.document.opened_at(source);
    // Replace the uniform 12x8 test frame with a 120x80 patterned image so
    // resizing, sharpening and JPEG quality each produce measurable effects.
    let (w, h) = (120usize, 80usize);
    let mut pixels = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let edge = if ((x / 4) + (y / 4)) % 2 == 0 {
                0.7
            } else {
                0.1
            };
            pixels.push([edge, edge * 0.8, edge * 0.5]);
        }
    }
    let metadata = crate::camera_data::Metadata {
        source: crate::camera_data::Source::Rendered,
        width: w as u32,
        height: h as u32,
        wb: [1.; 3],
        ..Default::default()
    };
    e.core.document.metadata = Some(metadata.clone());
    *e.core.document.edit.setup_mut() = crate::model::recipe::Recipe::for_rendered(&metadata);
    e.core
        .document
        .set_image(Arc::new(crate::camera_data::CameraImage {
            recovered: Default::default(),
            width: w as u32,
            height: h as u32,
            pixels: pixels.into(),
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));

    let run_output = |e: &mut Editor, op: Operation| {
        let id = json(e.execute_command(Command::new(op), &ctx).unwrap())["job_id"]
            .as_u64()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let job = json(
                e.execute_command(Command::new(Operation::Job(id)), &ctx)
                    .unwrap(),
            );
            if job["status"] != "running" {
                assert_eq!(job["status"], "completed", "{job}");
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "output never completed"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };

    // 1. Width & Height fit + Glossy Paper Standard sharpening + quality 95 + 300 ppi
    //    must match a direct desktop export byte-for-byte.
    let fit_wh = Fit {
        mode: FitMode::WidthHeight,
        unit: SizeUnit::Pixels,
        width: 60.0,
        height: 40.0,
        ..Default::default()
    };
    let glossy = OutputSharpening {
        enabled: true,
        media: SharpenMedia::GlossyPaper,
        amount: SharpenAmount::Standard,
        ..Default::default()
    };
    let control_jpg = dir.path().join("control.jpg");
    run_output(
        &mut e,
        Operation::Output {
            path: control_jpg.clone(),
            fit: Some(fit_wh),
            space: crate::color::OutputSpace::Srgb,
            quality: Some(95),
            ppi: Some(300),
            output_sharpening: Some(glossy),
        },
    );
    let desktop_jpg = dir.path().join("desktop.jpg");
    let mut desktop_settings = ExportSettings {
        format: Format::Jpeg,
        quality: 95,
        resize: true,
        fit: fit_wh,
        ppi: 300,
        output_sharpening: glossy,
        ..Default::default()
    };
    desktop_settings.choose_sdr_rendition(Some(e.core.session.sdr_rendition));
    crate::export::job::run(
        e.export_photo().unwrap(),
        &desktop_settings,
        &desktop_jpg,
        crate::export::Replace::NoClobber,
        None,
        rawmakase_cancel::Cancel::NEVER,
        |_| {},
    )?;
    let control_bytes = std::fs::read(&control_jpg)?;
    let desktop_bytes = std::fs::read(&desktop_jpg)?;
    assert_eq!(control_bytes, desktop_bytes);
    assert_eq!(image::image_dimensions(&control_jpg)?, (60, 40));

    // Verify EXIF XResolution/YResolution/ResolutionUnit written as 300 ppi.
    let mut segs = crate::jpeg::Segments::new(std::io::Cursor::new(&control_bytes))?.unwrap();
    let mut exif_tiff = None;
    while let Some(seg) = segs.next_segment()? {
        if seg.marker == 0xe1 && seg.length >= 6 {
            let start = seg.offset as usize;
            let end = start + seg.length;
            if control_bytes[start..end].starts_with(b"Exif\0\0") {
                exif_tiff = Some(&control_bytes[start + 6..end]);
                break;
            }
        }
    }
    let exif_tiff = exif_tiff.expect("JPEG missing Exif APP1 segment");
    let mut tiff =
        crate::tiff::Tiff::open_within(std::io::Cursor::new(exif_tiff), 0, exif_tiff.len() as u64)
            .unwrap();
    let ifd0 = tiff.ifd(tiff.first).unwrap();
    assert_eq!(
        tiff.numbers(&ifd0[&crate::exif::tag::X_RESOLUTION]),
        Some(vec![300.0])
    );
    assert_eq!(
        tiff.numbers(&ifd0[&crate::exif::tag::Y_RESOLUTION]),
        Some(vec![300.0])
    );
    assert_eq!(
        tiff.numbers(&ifd0[&crate::exif::tag::RESOLUTION_UNIT]),
        Some(vec![2.0])
    );

    // 2. Output sharpening changes rendered pixels compared to unsharpened export.
    let unsharpened_jpg = dir.path().join("unsharpened.jpg");
    run_output(
        &mut e,
        Operation::Output {
            path: unsharpened_jpg.clone(),
            fit: Some(fit_wh),
            space: crate::color::OutputSpace::Srgb,
            quality: Some(95),
            ppi: Some(300),
            output_sharpening: None,
        },
    );
    assert_ne!(
        image::open(&control_jpg)?.to_rgb8().into_raw(),
        image::open(&unsharpened_jpg)?.to_rgb8().into_raw()
    );

    // 3. Lower JPEG quality produces a smaller file than quality 95.
    let low_q_jpg = dir.path().join("low_q.jpg");
    run_output(
        &mut e,
        Operation::Output {
            path: low_q_jpg.clone(),
            fit: Some(fit_wh),
            space: crate::color::OutputSpace::Srgb,
            quality: Some(40),
            ppi: Some(300),
            output_sharpening: Some(glossy),
        },
    );
    assert!(std::fs::metadata(&low_q_jpg)?.len() < std::fs::metadata(&control_jpg)?.len());

    // 4. Physical unit sizing (120x80 with ShortEdge 0.1 in @ 300 ppi = 30 px
    //    short edge -> 45x30) + PNG pHYs.
    let short_in_png = dir.path().join("short_in.png");
    run_output(
        &mut e,
        Operation::Output {
            path: short_in_png.clone(),
            fit: Some(Fit {
                mode: FitMode::ShortEdge,
                unit: SizeUnit::Inches,
                short_edge: 0.1,
                ..Default::default()
            }),
            space: crate::color::OutputSpace::Srgb,
            quality: None,
            ppi: Some(300),
            output_sharpening: None,
        },
    );
    assert_eq!(image::image_dimensions(&short_in_png)?, (45, 30));
    let png_bytes = std::fs::read(&short_in_png)?;
    let phys_pos = png_bytes
        .windows(4)
        .position(|w| w == b"pHYs")
        .expect("PNG missing pHYs chunk");
    let phys_data = &png_bytes[phys_pos + 4..phys_pos + 13];
    let xppu = u32::from_be_bytes(phys_data[0..4].try_into().unwrap());
    let yppu = u32::from_be_bytes(phys_data[4..8].try_into().unwrap());
    let unit = phys_data[8];
    let expected_ppm = (300.0_f64 / 0.0254).round() as u32;
    assert_eq!((xppu, yppu, unit), (expected_ppm, expected_ppm, 1));

    // 4b. TIFF writes resolution tags at the requested PPI.
    let ppi_tif = dir.path().join("ppi.tif");
    run_output(
        &mut e,
        Operation::Output {
            path: ppi_tif.clone(),
            fit: Some(Fit {
                mode: FitMode::Percentage,
                percent: 50.0,
                ..Default::default()
            }),
            space: crate::color::OutputSpace::Srgb,
            quality: None,
            ppi: Some(300),
            output_sharpening: Some(OutputSharpening {
                enabled: true,
                media: SharpenMedia::Custom,
                custom_amount: 80.0,
                custom_radius: 0.8,
                custom_threshold: 1.5,
                ..Default::default()
            }),
        },
    );
    assert_eq!(image::image_dimensions(&ppi_tif)?, (60, 40));
    let tif_bytes = std::fs::read(&ppi_tif)?;
    let mut tif =
        crate::tiff::Tiff::open_within(std::io::Cursor::new(&tif_bytes), 0, tif_bytes.len() as u64)
            .unwrap();
    let tif_ifd0 = tif.ifd(tif.first).unwrap();
    assert_eq!(
        tif.numbers(&tif_ifd0[&crate::exif::tag::X_RESOLUTION]),
        Some(vec![300.0])
    );
    assert_eq!(
        tif.numbers(&tif_ifd0[&crate::exif::tag::Y_RESOLUTION]),
        Some(vec![300.0])
    );
    assert_eq!(
        tif.numbers(&tif_ifd0[&crate::exif::tag::RESOLUTION_UNIT]),
        Some(vec![2.0])
    );

    // 5. Invalid options are refused upfront with `invalid_request` and write nothing.
    for (name, fit, quality, ppi, sharpen) in [
        ("bad_q.png", None, Some(90), None, None),
        ("bad_q.tif", None, Some(90), None, None),
        (
            "too_big.jpg",
            Some(Fit {
                mode: FitMode::LongEdge,
                unit: SizeUnit::Inches,
                long_edge: 200.0,
                ..Default::default()
            }),
            None,
            Some(300),
            None,
        ),
        (
            "too_small.jpg",
            Some(Fit {
                mode: FitMode::LongEdge,
                unit: SizeUnit::Inches,
                long_edge: 0.001,
                ..Default::default()
            }),
            None,
            Some(10),
            None,
        ),
        ("bad_ppi.jpg", None, None, Some(0), None),
        (
            "bad_custom.jpg",
            None,
            None,
            None,
            Some(OutputSharpening {
                enabled: true,
                media: SharpenMedia::Custom,
                custom_radius: 5.0,
                ..Default::default()
            }),
        ),
    ] {
        let path = dir.path().join(name);
        let err = e
            .execute_command(
                Command::new(Operation::Output {
                    path: path.clone(),
                    fit,
                    space: crate::color::OutputSpace::Srgb,
                    quality,
                    ppi,
                    output_sharpening: sharpen,
                }),
                &ctx,
            )
            .unwrap_err();
        assert_eq!(err.code, "invalid_request", "{name}: {}", err.message);
        assert!(!path.exists(), "{name}");
    }

    // 6. A derived resize long edge above MAX_EDGE (e.g. ShortEdge or Percentage
    //    on an oversized panorama) is refused upfront before starting a job.
    let (pano_w, pano_h) = (40_000u32, 10u32);
    let pano_meta = crate::camera_data::Metadata {
        source: crate::camera_data::Source::Rendered,
        width: pano_w,
        height: pano_h,
        wb: [1.; 3],
        ..Default::default()
    };
    e.core.document.metadata = Some(pano_meta.clone());
    *e.core.document.edit.setup_mut() = crate::model::recipe::Recipe::for_rendered(&pano_meta);
    e.core
        .document
        .set_image(Arc::new(crate::camera_data::CameraImage {
            recovered: Default::default(),
            width: pano_w,
            height: pano_h,
            pixels: vec![[0.2, 0.2, 0.2]; (pano_w * pano_h) as usize].into(),
            metadata: pano_meta,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
    for (name, fit) in [
        (
            "pano_short.jpg",
            Fit {
                mode: FitMode::ShortEdge,
                unit: SizeUnit::Pixels,
                short_edge: 8.0,
                ..Default::default()
            },
        ),
        (
            "pano_pct.jpg",
            Fit {
                mode: FitMode::Percentage,
                percent: 80.0,
                ..Default::default()
            },
        ),
    ] {
        let path = dir.path().join(name);
        let err = e
            .execute_command(
                Command::new(Operation::Output {
                    path: path.clone(),
                    fit: Some(fit),
                    space: crate::color::OutputSpace::Srgb,
                    quality: None,
                    ppi: None,
                    output_sharpening: None,
                }),
                &ctx,
            )
            .unwrap_err();
        assert_eq!(err.code, "invalid_request", "{name}: {}", err.message);
        assert!(err.message.contains("30000"), "{name}: {}", err.message);
        assert!(!path.exists(), "{name}");
    }
    // Same upfront refusal while Develop still holds a half-size draft (`fast: true`),
    // using the full-resolution dimensions in `metadata`.
    let draft_meta = crate::camera_data::Metadata {
        source: crate::camera_data::Source::Rendered,
        width: pano_w,
        height: pano_h,
        wb: [1.; 3],
        ..Default::default()
    };
    e.core
        .document
        .set_image(Arc::new(crate::camera_data::CameraImage {
            recovered: Default::default(),
            width: pano_w / 2,
            height: pano_h / 2,
            pixels: vec![[0.2, 0.2, 0.2]; ((pano_w / 2) * (pano_h / 2)) as usize].into(),
            metadata: draft_meta,
            fast: true,
            scale_factor: 0.5,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
    let draft_path = dir.path().join("pano_draft_pct.jpg");
    let err = e
        .execute_command(
            Command::new(Operation::Output {
                path: draft_path.clone(),
                fit: Some(Fit {
                    mode: FitMode::Percentage,
                    percent: 80.0,
                    ..Default::default()
                }),
                space: crate::color::OutputSpace::Srgb,
                quality: None,
                ppi: None,
                output_sharpening: None,
            }),
            &ctx,
        )
        .unwrap_err();
    assert_eq!(err.code, "invalid_request", "{}", err.message);
    assert!(err.message.contains("30000"), "{}", err.message);
    assert!(!draft_path.exists());
    assert!(!e.core.automation.outputs_running());
    Ok(())
}

#[test]
fn save_rejects_protected_and_uncataloged_edits() {
    let (mut e, ctx) = editor();
    set(&mut e, &ctx, 1.).unwrap();
    assert_eq!(
        e.execute_command(Command::new(Operation::Save), &ctx)
            .unwrap_err()
            .code,
        "no_catalog"
    );
    assert!(e.core.document.edit.save_state().needs_save());
    e.core
        .document
        .edit
        .save_state_mut()
        .protect("Conflicting source identity".into());
    assert_eq!(
        e.execute_command(Command::new(Operation::Save), &ctx)
            .unwrap_err()
            .code,
        "protected"
    );
    assert!(e.core.document.edit.save_state().is_protected());
}

#[test]
fn save_success_means_the_catalog_contains_the_current_edit() -> anyhow::Result<()> {
    let (mut e, ctx) = editor();
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let source = photos.join("synthetic.DNG");
    std::fs::write(&source, b"fixture")?;
    let db = dir.path().join("catalog.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&db)?;
    catalog.add_folder(&photos)?;
    drop(catalog);
    e.set_library(crate::app::library::Library::load(&db, ctx.clone())?);
    let id = e.core.library.as_ref().unwrap().session.photos()[0].id;
    e.core.document.catalog_photo = Some(id);
    e.core.document.opened_at(source.clone());
    set(&mut e, &ctx, 1.25).unwrap();
    let result = e
        .execute_command(Command::new(Operation::Save), &ctx)
        .unwrap();
    assert_eq!(json(result)["saved"], true);
    assert!(!e.core.document.edit.save_state().needs_save());
    assert_eq!(
        e.core
            .library
            .as_ref()
            .unwrap()
            .session
            .catalog()
            .load_edit(id, &source)?
            .unwrap()
            .recipe
            .exposure,
        1.25
    );
    Ok(())
}

#[test]
fn curve_save_is_modal_for_commands_and_state() {
    let (mut e, ctx) = editor();
    crate::app::testing::in_edit_frame(&ctx, &mut e, |e| {
        e.choose_point_curve(crate::app::develop::panels::curve_menu::CurveChoice::Save(
            crate::app::develop::panels::curve_menu::CurveTarget::Global,
        ))
    });
    assert_eq!(json(e.command_state())["modal"], true);
    assert_eq!(set(&mut e, &ctx, 1.).unwrap_err().code, "busy");
    assert_eq!(
        e.execute_command(Command::new(Operation::Action(Action::Reset)), &ctx)
            .unwrap_err()
            .code,
        "busy"
    );
    assert!(
        e.execute_command(Command::new(Operation::State), &ctx)
            .is_ok()
    );
}

#[test]
fn asynchronous_edits_and_out_of_frame_undo_invalidate_guards() {
    let (mut e, ctx) = editor();
    let initial = json(e.command_state())["revision"].as_u64().unwrap();
    let mut auto = e.core.document.edit.recipe().clone();
    auto.exposure = 1.25;
    e.auto_ready(
        crate::app::worker::AutoKind::Settings,
        Ok(Box::new(auto)),
        false,
    );
    let mut command = Command::new(Operation::Set(Param::Setting(ParameterId::Contrast), 10.));
    command.target.revision = Some(initial);
    assert_eq!(
        e.execute_command(command, &ctx).unwrap_err().code,
        "stale_target"
    );
    let after_auto = json(e.command_state())["revision"].as_u64().unwrap();
    assert!(after_auto > initial);
    e.undo();
    let after_undo = json(e.command_state())["revision"].as_u64().unwrap();
    assert!(after_undo > after_auto);
    // Direct worker-style recipe changes must also be caught when command state is read.
    e.core.document.edit.setup_mut().straighten = 1.;
    assert!(json(e.command_state())["revision"].as_u64().unwrap() > after_undo);
}

#[test]
fn no_op_parameters_do_not_name_the_next_unrelated_edit() {
    let (mut e, ctx) = editor();
    let exposure = e.core.document.edit.recipe().exposure;
    set(&mut e, &ctx, exposure).unwrap();
    let old = e.core.document.edit.recipe().clone();
    e.core.document.edit.setup_mut().preset_name = "Example".into();
    e.commit_edit(old, None);
    assert_eq!(
        e.core
            .document
            .edit
            .history()
            .steps()
            .0
            .last()
            .unwrap()
            .name,
        "Preset"
    );
    set(&mut e, &ctx, 100.).unwrap();
    e.execute_command(
        Command::new(Operation::Adjust(Param::Setting(ParameterId::Exposure), 1)),
        &ctx,
    )
    .unwrap();
    e.core.automation.end_turn();
    e.finish_gesture();
    let old = e.core.document.edit.recipe().clone();
    e.core.document.edit.setup_mut().preset_name = "Another".into();
    e.commit_edit(old, None);
    assert_eq!(
        e.core
            .document
            .edit
            .history()
            .steps()
            .0
            .last()
            .unwrap()
            .name,
        "Preset"
    );
}

#[test]
fn turns_group_only_the_same_parameter_and_scope() {
    let (mut e, ctx) = editor();
    for _ in 0..2 {
        e.execute_command(
            Command::new(Operation::Adjust(Param::Setting(ParameterId::Exposure), 1)),
            &ctx,
        )
        .unwrap();
    }
    let exposure = e.core.document.edit.recipe().exposure;
    e.execute_command(
        Command::new(Operation::Adjust(Param::Setting(ParameterId::Contrast), 1)),
        &ctx,
    )
    .unwrap();
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().contrast, 0.);
    assert_eq!(e.core.document.edit.recipe().exposure, exposure);
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().exposure, 0.);
    e.core
        .document
        .edit
        .setup_mut()
        .masks
        .push(Default::default());
    e.command_state();
    e.execute_command(
        Command::new(Operation::Adjust(Param::Setting(ParameterId::Exposure), 1)),
        &ctx,
    )
    .unwrap();
    let global = e.core.document.edit.recipe().exposure;
    let mut command = Command::new(Operation::Adjust(Param::Setting(ParameterId::Exposure), 1));
    command.target = Target {
        mask: Some(0),
        generation: Some(e.core.document.load_id()),
        revision: Some(e.core.automation.revision),
        ..Default::default()
    };
    e.execute_command(command, &ctx).unwrap();
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().masks[0].adjust.exposure, 0.);
    assert_eq!(e.core.document.edit.recipe().exposure, global);
}

#[test]
fn point_curve_edits_validate_preserve_channels_and_undo() {
    let (mut e, ctx) = editor();
    let original = e.core.document.edit.recipe().clone();
    let points = vec![[0., 0.], [0.25, 0.2], [0.75, 0.8], [1., 1.]];
    e.execute_command(
        Command::new(Operation::Curve(CurveChannel::Red, points.clone())),
        &ctx,
    )
    .unwrap();
    assert_eq!(
        e.core.document.edit.recipe().effects.channels[0].points,
        points
    );
    assert_eq!(e.core.document.edit.recipe().curve, original.curve);
    assert_eq!(
        json(e.command_state())["tone_curve"]["red"]["points"][1][0],
        0.25
    );
    let before = e.core.document.edit.recipe().clone();
    for points in [
        vec![[0., 0.]],
        vec![[0.5, 0.], [0.5, 1.]],
        vec![[0., -1.], [1., 1.]],
        vec![[0., f32::NAN], [1., 1.]],
        vec![[0., 0.], [1., 2.]],
    ] {
        assert_eq!(
            e.execute_command(
                Command::new(Operation::Curve(CurveChannel::Rgb, points)),
                &ctx
            )
            .unwrap_err()
            .code,
            "invalid_curve"
        );
        assert_eq!(*e.core.document.edit.recipe(), before);
    }
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(*e.core.document.edit.recipe(), original);
    e.execute_command(Command::new(Operation::Action(Action::CurveMedium)), &ctx)
        .unwrap();
    assert_eq!(
        e.core.document.edit.recipe().curve,
        crate::presets::curves::BuiltinCurve::MediumContrast.curve()
    );
    assert_eq!(
        e.core.document.edit.recipe().effects.channels,
        original.effects.channels
    );
}

#[test]
fn auto_rejects_an_already_running_job() {
    let (mut e, ctx) = editor();
    let (id, _) = e.core.document.auto.start();
    for action in [Action::AutoTone, Action::AutoWhiteBalance] {
        assert_eq!(
            e.execute_command(Command::new(Operation::Action(action)), &ctx)
                .unwrap_err()
                .code,
            "busy"
        );
        assert_eq!(e.core.document.auto.id(), id);
        assert!(e.core.document.auto.is_running());
    }
}

#[test]
fn ui_edit_during_dial_gesture_has_its_own_undo_step() {
    let (mut e, ctx) = editor();
    e.execute_command(
        Command::new(Operation::Adjust(Param::Setting(ParameterId::Exposure), 3)),
        &ctx,
    )
    .unwrap();
    let exposure = e.core.document.edit.recipe().exposure;
    e.toggle_treatment();
    assert!(e.core.document.edit.recipe().effects.monochrome);
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert!(!e.core.document.edit.recipe().effects.monochrome);
    assert_eq!(e.core.document.edit.recipe().exposure, exposure);
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().exposure, 0.);
}

#[test]
fn idle_frames_keep_turns_grouped_but_transport_changes_split_them() {
    let (mut e, ctx) = editor();
    for _ in 0..2 {
        e.execute_command_from(
            Command::new(Operation::Adjust(Param::Setting(ParameterId::Exposure), 1)),
            Source::Device {
                session: 1,
                device: 1,
                epoch: 0,
            },
            &ctx,
        )
        .unwrap();
        e.reconcile_view();
    }
    let midi_exposure = e.core.document.edit.recipe().exposure;
    e.execute_command(
        Command::new(Operation::Adjust(Param::Setting(ParameterId::Exposure), 1)),
        &ctx,
    )
    .unwrap();
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().exposure, midi_exposure);
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().exposure, 0.);
}

#[test]
fn library_metadata_requires_stable_id_despite_selection_changes() -> anyhow::Result<()> {
    let (mut e, ctx) = editor();
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    for name in ["a.DNG", "b.DNG"] {
        std::fs::write(photos.join(name), b"synthetic")?;
    }
    let db = dir.path().join("catalog.rawmakase");
    let mut catalog = crate::catalog::Catalog::create(&db)?;
    catalog.add_folder(&photos)?;
    drop(catalog);
    e.set_library(crate::app::library::Library::load(&db, ctx.clone())?);
    e.core.module = Module::Library;
    let library = e.core.library.as_mut().unwrap();
    let first = library.session.photos()[0].id;
    let second = library.session.photos()[1].id;
    library.make_active(first);
    let state = e.command_state();
    e.core.library.as_mut().unwrap().make_active(second);
    let mut command = Command::new(Operation::Action(Action::Rating(4)));
    command.target.generation = Some(state.generation);
    command.target.revision = Some(state.revision);
    assert_eq!(
        e.execute_command(command.clone(), &ctx).unwrap_err().code,
        "target_required"
    );
    // A previously open Develop photo must not override an explicit Library ID.
    e.core.document.catalog_photo = Some(second);
    command.target.photo_id = Some(first);
    e.execute_command(command, &ctx).unwrap();
    let library = e.core.library.as_ref().unwrap();
    assert_eq!(library.photo(first).unwrap().rating, 4);
    assert_eq!(library.photo(second).unwrap().rating, 0);
    Ok(())
}

#[test]
fn absolute_controls_use_parameter_ranges_and_devices_have_separate_undo() {
    let (mut e, ctx) = editor();
    e.execute_command_from(
        Command::new(Operation::ControlValue(
            Param::Setting(ParameterId::Exposure),
            127,
        )),
        Source::Device {
            session: 1,
            device: 1,
            epoch: 0,
        },
        &ctx,
    )
    .unwrap();
    assert_eq!(e.core.document.edit.recipe().exposure, 5.);
    e.execute_command_from(
        Command::new(Operation::ControlValue(
            Param::Setting(ParameterId::Exposure),
            0,
        )),
        Source::Device {
            session: 1,
            device: 2,
            epoch: 0,
        },
        &ctx,
    )
    .unwrap();
    assert_eq!(e.core.document.edit.recipe().exposure, -5.);
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().exposure, 5.);
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().exposure, 0.);
    e.core
        .document
        .edit
        .setup_mut()
        .masks
        .push(Default::default());
    let state = e.command_state();
    let mut command = Command::new(Operation::ControlValue(
        Param::Setting(ParameterId::Exposure),
        127,
    ));
    command.target = Target {
        mask: Some(0),
        generation: Some(state.generation),
        revision: Some(state.revision),
        ..Default::default()
    };
    e.execute_command_from(
        command,
        Source::Device {
            session: 1,
            device: 1,
            epoch: 1,
        },
        &ctx,
    )
    .unwrap();
    assert_eq!(e.core.document.edit.recipe().masks[0].adjust.exposure, 4.);
    assert_eq!(e.core.document.edit.recipe().exposure, 0.);
}

#[test]
fn absolute_controls_preserve_endpoints_neutral_and_monotonicity() {
    for (_, param) in Param::all() {
        for mask in [false, true] {
            let (min, max) = param.range(mask);
            assert_eq!(param.control_value(0, mask), min);
            assert_eq!(param.control_value(127, mask), max);
            if min < 0. && max > 0. {
                assert_eq!(param.control_value(64, mask), 0.);
            } else {
                assert_eq!(
                    param.control_value(64, mask),
                    min + (max - min) * 64. / 127.
                );
            }
            for value in 1..=127 {
                assert!(param.control_value(value, mask) > param.control_value(value - 1, mask));
            }
        }
    }
}
#[test]
fn the_protocol_states_the_curve_limits_the_app_enforces() {
    use crate::color::curve::{MAX_POINTS, MIN_INPUT_SPACING, TOP};
    use rawmakase_protocol::curve::{MAXIMUM, MINIMUM_INPUT_SPACING, POINT_COUNT};
    assert_eq!(POINT_COUNT, [2, MAX_POINTS]);
    assert_eq!(MINIMUM_INPUT_SPACING, MIN_INPUT_SPACING);
    assert_eq!(MAXIMUM, TOP);
}
/// The points of an HDR edit's curve that `state` reports, some of them above white, are
/// taken back as they are.
#[test]
fn a_curve_above_white_is_set_as_state_reports_it() {
    let (mut e, ctx) = editor();
    let points = vec![[0., 0.], [1., 0.9], [crate::color::curve::TOP, 1.8]];
    let set = |e: &mut Editor, points| {
        let command = Command::new(Operation::Curve(CurveChannel::Rgb, points));
        e.execute_command(command, &ctx).unwrap();
    };
    set(&mut e, points.clone());
    let reported = json(e.command_state())["tone_curve"]["rgb"]["points"].clone();
    let reported: Vec<[f32; 2]> = serde_json::from_value(reported).unwrap();
    set(&mut e, reported);
    assert_eq!(e.core.document.edit.recipe().curve.points, points);
}
#[test]
fn panels_presets_opens_develops_tab_panel_in_a_narrow_window_as_the_rail_does() {
    use crate::app::shell::panels::{DevelopTab, WorkspacePanel};
    let (mut e, ctx) = editor();
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    let frame = |e: &mut Editor| {
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::Vec2::new(1200., 800.),
                    )),
                    ..Default::default()
                },
                |ui| e.draw(ui),
            );
            output.textures_delta.clear();
        }
        ctx.read_response(crate::app::develop::panels::side_tabs::tray_id())
            .is_some()
    };
    let run = |e: &mut Editor| {
        e.execute_command(
            Command::new(Operation::Action(Action::parse("panels:presets").unwrap())),
            &ctx,
        )
        .unwrap();
    };
    // Develop opens on Edit sliders; panels:presets switches to Presets and back.
    assert!(!frame(&mut e));
    assert_eq!(e.core.panels.develop_tab, DevelopTab::Presets);
    run(&mut e);
    assert!(frame(&mut e), "panels:presets opens it");
    run(&mut e);
    assert!(!frame(&mut e), "and returns to Edit sliders");
    assert!(!e.panel_shown(WorkspacePanel::Presets));
    // From the Library it toggles Develop's presets state.
    e.core.module = Module::Library;
    run(&mut e);
    assert!(e.core.panels.develop.shown(WorkspacePanel::Presets));
    run(&mut e);
    assert!(!e.core.panels.develop.shown(WorkspacePanel::Presets));
    e.core.module = Module::Develop;
    // Opening Presets while a tool drawer is open switches the right panel to
    // Presets cleanly (1:1 rail swap).
    e.view.set_tool(crate::app::develop::state::Tool::Crop);
    assert!(!frame(&mut e), "Crop's drawer does not open Presets");
    run(&mut e);
    assert_eq!(e.view.tool(), crate::app::develop::state::Tool::None);
    assert!(frame(&mut e), "Presets takes the right panel");
}
#[test]
fn panel_actions_hide_the_open_modules_panels_and_state_reports_them() {
    let (mut e, ctx) = editor();
    let run = |e: &mut Editor, name: &str| {
        e.execute_command(
            Command::new(Operation::Action(Action::parse(name).unwrap())),
            &ctx,
        )
        .unwrap();
    };
    run(&mut e, "panels:sides");
    let state = json(e.command_state());
    assert_eq!(state["panels"]["left"], "hidden");
    assert_eq!(state["panels"]["right"], "hidden");
    assert_eq!(state["panels"]["filmstrip"], "shown");
    run(&mut e, "panels:filmstrip");
    run(&mut e, "panels:left");
    assert_eq!(json(e.command_state())["panels"]["left"], "shown");
    run(&mut e, "panels:all");
    let state = json(e.command_state());
    assert!(
        ["left", "right", "filmstrip"]
            .iter()
            .all(|p| state["panels"][p] == "hidden")
    );
    // The Library's are its own.
    e.core.module = Module::Library;
    assert_eq!(json(e.command_state())["panels"]["right"], "shown");
    assert!(Action::names().contains(&"panels:right"));
}
#[test]
fn temp_and_tint_on_a_rendered_photo_move_its_relative_white_balance() {
    let (mut e, ctx) = editor();
    let m = crate::camera_data::Metadata {
        source: crate::camera_data::Source::Rendered,
        width: 12,
        height: 8,
        ..Default::default()
    };
    e.core.document.metadata = Some(m.clone());
    *e.core.document.edit.setup_mut() = crate::model::recipe::Recipe::for_rendered(&m);
    let run = |e: &mut Editor, operation| e.execute_command(Command::new(operation), &ctx).unwrap();
    // The socket's value, a dial's turn and a fader's position.
    run(
        &mut e,
        Operation::Set(Param::Setting(ParameterId::Temperature), 30.),
    );
    assert_eq!(e.core.document.edit.recipe().incremental_temperature, 30.);
    run(
        &mut e,
        Operation::Adjust(Param::Setting(ParameterId::Temperature), 2),
    );
    assert!(e.core.document.edit.recipe().incremental_temperature > 30.);
    run(
        &mut e,
        Operation::ControlValue(Param::Setting(ParameterId::Tint), 127),
    );
    let r = e.core.document.edit.recipe();
    assert_eq!(r.incremental_tint, 100.);
    assert_eq!((r.temperature, r.tint), (6500., 0.));
    // Temp and Tint carry a rendered photo's white balance; its gains stay 1.
    assert_eq!(r.wb, [1.; 3]);
}
#[test]
fn a_cmyk_jpeg_is_not_editable_by_command() -> anyhow::Result<()> {
    use image::ImageEncoder;
    let (mut e, ctx) = editor();
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(photos.join("print.jpg"))?);
    encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
    encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;
    let db = dir.path().join("catalog.rawmakase");
    crate::catalog::Catalog::create(&db)?.add_folder(&photos)?;
    e.set_library(crate::app::library::Library::load(&db, ctx.clone())?);
    e.core.module = Module::Library;
    let id = e.core.library.as_ref().unwrap().session.photos()[0].id;
    let error = e
        .execute_command(Command::new(Operation::Open(PhotoTarget::Id(id))), &ctx)
        .unwrap_err();
    assert_eq!(error.code, "not_editable");
    assert!(error.message.contains("CMYK"), "{}", error.message);
    assert!(e.core.module == Module::Library);
    assert_eq!(e.core.document.catalog_photo, None);
    Ok(())
}

/// A turn ends once it pauses even while the window is hidden and no frame is
/// drawn, so its step is taken and autosave is no longer held off (#791).
#[test]
fn a_paused_turn_ends_without_drawing() {
    let (mut e, ctx) = editor();
    // The last drawn frame had the button down; the window then lost focus,
    // and the release never reached egui.
    let pressed = |pressed| egui::Event::PointerButton {
        pos: egui::pos2(1., 1.),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let input = egui::RawInput {
        events: vec![egui::Event::PointerMoved(egui::pos2(1., 1.)), pressed(true)],
        ..Default::default()
    };
    ctx.run_ui(input, |_| {}).textures_delta.clear();
    e.execute_command(
        Command::new(Operation::Adjust(Param::Setting(ParameterId::Exposure), 1)),
        &ctx,
    )
    .unwrap();
    let hidden = egui::RawInput {
        focused: false,
        events: vec![pressed(false)],
        ..Default::default()
    };
    let logic = |e: &mut Editor| {
        let _ = ctx.run_logic(&hidden, |ctx| {
            eframe::App::logic(e, ctx, &mut eframe::Frame::_new_kittest());
        });
    };
    logic(&mut e);
    assert!(
        e.core.document.edit.history().in_gesture(),
        "ended while turning"
    );
    let paused = std::time::Instant::now() - std::time::Duration::from_secs(1);
    if let Some(id) = e.core.automation.turn_gesture() {
        e.core.gestures.hold_until(id, paused);
    }
    e.core.automation.set_turn_at(paused);
    logic(&mut e);
    assert!(!e.core.automation.has_turn());
    assert!(!e.core.document.edit.history().in_gesture());
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().exposure, 0.);
}

/// A control-surface turn still going ends as its own step before the next
/// frame's edit takes the name its control gave it.
#[test]
fn an_edit_during_a_turn_is_named_after_the_turn_ends() {
    let (mut e, ctx) = editor();
    e.execute_command(
        Command::new(Operation::Adjust(Param::Setting(ParameterId::Exposure), 1)),
        &ctx,
    )
    .unwrap();
    assert!(e.core.automation.has_turn());
    e.change_edit(
        Some(crate::app::history::Step::new("Contrast", "+20")),
        |r| r.contrast = 0.2,
    );
    assert!(!e.core.automation.has_turn());
    let (steps, applied) = e.core.document.edit.history().steps();
    let names: Vec<&str> = steps[..applied].iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Exposure", "Contrast"]);
}

/// `photos` finds a day, a month or a year by the capture time the catalog
/// holds, as an agent finds a trip's days (issue 1207).
#[test]
fn photos_are_found_by_capture_date() {
    let photo = |filename: &str, captured: &str| Photo {
        filename: filename.into(),
        captured: captured.into(),
        ..Default::default()
    };
    let nara = photo("DSCF0042.RAF", "2026-09-25T10:42:07");
    let undated = photo("scan.tif", "");
    assert!(lists_photo(&nara, "", Some("2026-09-25")));
    assert!(lists_photo(&nara, "", Some("2026-09")));
    assert!(lists_photo(&nara, "", Some("2026")));
    assert!(lists_photo(&nara, "dscf", Some("2026-09-25")));
    assert!(!lists_photo(&nara, "", Some("2026-09-24")));
    assert!(!lists_photo(&nara, "img", Some("2026-09-25")));
    assert!(!lists_photo(&undated, "", Some("2026")));
    assert!(lists_photo(&undated, "", None));
}

/// Commands read live `host.pointer_down` rather than assuming released, so a
/// command arriving while the user holds a pointer drag keeps the gesture open.
#[test]
fn command_preserves_live_host_pointer_hold_for_open_gesture() {
    use crate::app::develop::gestures::HoldKind;
    use crate::app::shell::host::HostState;
    use std::time::Instant;

    let (mut e, ctx) = editor();
    let now = Instant::now();
    // A pointer drag stays open while the host window is focused with pointer_down.
    e.edit_gesture(
        crate::app::develop::gestures::id::INSPECTOR,
        HoldKind::Pointer,
        None,
        |r| {
            r.exposure = 0.5;
        },
    );
    e.tick(HostState {
        pointer_down: true,
        ..HostState::visible_at(now)
    });
    assert!(
        e.core.document.edit.history().in_gesture(),
        "held host pointer must keep the pointer drag gesture open"
    );

    // A discrete Set command finishes the prior gesture and commits immediately.
    e.execute_command(
        Command::new(Operation::Set(Param::Setting(ParameterId::Contrast), 20.)),
        &ctx,
    )
    .unwrap();
    assert!(
        !e.core.document.edit.history().in_gesture(),
        "discrete Set command commits immediately"
    );

    // A stale pointer_down while unfocused must not keep a pointer gesture open.
    e.edit_gesture(
        crate::app::develop::gestures::id::INSPECTOR,
        HoldKind::Pointer,
        None,
        |r| {
            r.exposure = 0.75;
        },
    );
    e.tick(HostState {
        focused: false,
        pointer_down: true,
        ..HostState::visible_at(now)
    });
    assert!(
        !e.core.document.edit.history().in_gesture(),
        "unfocused stale pointer_down must end the pointer gesture"
    );
}

#[test]
fn crop_commands_report_state_fit_aspect_validate_and_undo() {
    assert_eq!(
        rawmakase_protocol::crop::MINIMUM_SIZE,
        crate::model::recipe::Recipe::MIN_CROP_SIZE
    );
    let (mut e, ctx) = editor();
    // Capabilities advertise crop alongside tone_curve.
    let Outcome::Capabilities(caps) = e
        .execute_command(Command::new(Operation::Capabilities), &ctx)
        .unwrap()
    else {
        panic!("expected capabilities");
    };
    assert!(caps.commands.contains(&"crop"));
    assert_eq!(caps.crop.modes, ["rect", "aspect", "reset"]);
    assert_eq!(caps.crop.minimum_size, 0.01);

    // State reports the normalized crop in Develop and null outside Develop.
    assert_eq!(json(e.command_state())["crop"], json([0.0, 0.0, 1.0, 1.0]));

    // Explicit rectangle edit: one undo step, reflected in state and undoable.
    let steps = e.core.document.edit.history().steps().0.len();
    e.execute_command(
        Command::new(Operation::Crop(CropCommand::Rect([0.1, 0.2, 0.8, 0.9]))),
        &ctx,
    )
    .unwrap();
    assert_eq!(e.core.document.edit.recipe().crop, [0.1, 0.2, 0.8, 0.9]);
    assert_eq!(e.core.document.edit.history().steps().0.len(), steps + 1);
    let state = json(e.command_state());
    assert_eq!(state["crop"], json([0.1_f32, 0.2_f32, 0.8_f32, 0.9_f32]));
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().crop, [0., 0., 1., 1.]);

    // Aspect ratio fit: 148:100 on the 12x8 (3:2) fixture trims left/right symmetrically.
    let cursor = e.core.document.edit.history().steps().1;
    e.execute_command(
        Command::new(Operation::Crop(CropCommand::Aspect {
            aspect: 148. / 100.,
            center: None,
        })),
        &ctx,
    )
    .unwrap();
    assert_eq!(e.core.document.edit.history().steps().1, cursor + 1);
    let c = e.core.document.edit.recipe().crop;
    assert_eq!(c[1], 0.);
    assert_eq!(c[3], 1.);
    assert!((c[2] - c[0] - 148. / 150.).abs() < 1e-5, "{c:?}");
    assert!(((c[0] + c[2]) / 2. - 0.5).abs() < 1e-5, "{c:?}");
    // Export geometry at realistic resolution produces the exact 1.48:1 ratio.
    let meta_3x2 = crate::camera_data::Metadata {
        width: 3000,
        height: 2000,
        wb: [1.; 3],
        ..Default::default()
    };
    let g = crate::develop::Geometry::for_metadata(&meta_3x2, e.core.document.edit.recipe());
    assert_eq!((g.width, g.height), (2960, 2000));

    // Custom center shifts along the cropped axis and clamps near edges.
    e.execute_command(
        Command::new(Operation::Crop(CropCommand::Aspect {
            aspect: 1.,
            center: Some([0.1, 0.5]),
        })),
        &ctx,
    )
    .unwrap();
    let c = e.core.document.edit.recipe().crop;
    assert_eq!(c[0], 0.);
    assert!((c[2] - 2. / 3.).abs() < 1e-5, "{c:?}");

    // Straighten + rotation are preserved by CropCommand::Reset.
    e.change_edit(None, |r| {
        r.straighten = 2.5;
        r.rotation = 1;
    });
    // On a 90-degree rotated 12x8 photo (8x12 portrait), literal 148:100 stays landscape.
    e.execute_command(
        Command::new(Operation::Crop(CropCommand::Aspect {
            aspect: 148. / 100.,
            center: None,
        })),
        &ctx,
    )
    .unwrap();
    let c = e.core.document.edit.recipe().crop;
    assert_eq!(c[0], 0.);
    assert_eq!(c[2], 1.);
    let rotated_ratio = (c[2] - c[0]) * 8. / ((c[3] - c[1]) * 12.);
    assert!((rotated_ratio - 1.48).abs() < 1e-5, "{c:?}");

    let steps = e.core.document.edit.history().steps().0.len();
    e.execute_command(Command::new(Operation::Crop(CropCommand::Reset)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().crop, [0., 0., 1., 1.]);
    assert_eq!(e.core.document.edit.recipe().straighten, 2.5);
    assert_eq!(e.core.document.edit.recipe().rotation, 1);
    assert_eq!(e.core.document.edit.history().steps().0.len(), steps + 1);
    // Resetting an already uncropped photo is a no-op (no extra History step).
    e.execute_command(Command::new(Operation::Crop(CropCommand::Reset)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.history().steps().0.len(), steps + 1);

    // Invalid inputs fail without changing recipe or history.
    let before = e.core.document.edit.recipe().clone();
    let before_steps = e.core.document.edit.history().steps().0.len();
    for bad in [
        CropCommand::Rect([-0.1, 0., 1., 1.]),
        CropCommand::Rect([0.5, 0., 0.505, 1.]),
        CropCommand::Rect([0., f32::NAN, 1., 1.]),
        CropCommand::Aspect {
            aspect: 0.,
            center: None,
        },
        CropCommand::Aspect {
            aspect: 1000.,
            center: None,
        },
        CropCommand::Aspect {
            aspect: 1.5,
            center: Some([1.5, 0.5]),
        },
    ] {
        assert_eq!(
            e.execute_command(Command::new(Operation::Crop(bad)), &ctx)
                .unwrap_err()
                .code,
            "invalid_crop",
            "{bad:?}"
        );
        assert_eq!(*e.core.document.edit.recipe(), before);
        assert_eq!(e.core.document.edit.history().steps().0.len(), before_steps);
    }

    // Mask scope is refused.
    let mut masked = Command::new(Operation::Crop(CropCommand::Reset));
    masked.target = Target {
        generation: Some(e.core.document.load_id()),
        revision: Some(e.core.automation.revision),
        mask: Some(0),
        ..Default::default()
    };
    assert_eq!(
        e.execute_command(masked, &ctx).unwrap_err().code,
        "unsupported_scope"
    );

    // Stale revision is refused.
    let mut stale = Command::new(Operation::Crop(CropCommand::Rect([0.1, 0.1, 0.9, 0.9])));
    stale.target.revision = Some(e.core.automation.revision + 99);
    assert_eq!(
        e.execute_command(stale, &ctx).unwrap_err().code,
        "stale_target"
    );

    // When Tool::Crop is open with remember_aspect and unread aspect, an explicit crop
    // command still applies in one History step and reconciles view.aspect without
    // mutating on failure.
    e.view.set_tool(Tool::Crop);
    e.view.remember_aspect = true;
    e.view.chosen_aspect = 1.;
    e.view.aspect_read = false;
    let before = e.core.document.edit.recipe().clone();
    let before_steps = e.core.document.edit.history().steps().0.len();
    assert_eq!(
        e.execute_command(
            Command::new(Operation::Crop(CropCommand::Rect([0.5, 0., 0.5, 1.]))),
            &ctx,
        )
        .unwrap_err()
        .code,
        "invalid_crop"
    );
    assert_eq!(*e.core.document.edit.recipe(), before);
    assert_eq!(e.core.document.edit.history().steps().0.len(), before_steps);

    e.execute_command(
        Command::new(Operation::Crop(CropCommand::Aspect {
            aspect: 148. / 100.,
            center: None,
        })),
        &ctx,
    )
    .unwrap();
    assert_eq!(
        e.core.document.edit.history().steps().0.len(),
        before_steps + 1
    );
    assert!(e.view.aspect_read);

    // An invalid crop command does not finalize an active dial turn.
    let turn_steps = e.core.document.edit.history().steps().0.len();
    e.execute_command(
        Command::new(Operation::Adjust(Param::Setting(ParameterId::Exposure), 1)),
        &ctx,
    )
    .unwrap();
    assert!(e.core.automation.has_turn());
    assert_eq!(
        e.execute_command(
            Command::new(Operation::Crop(CropCommand::Aspect {
                aspect: 1000.,
                center: None,
            })),
            &ctx,
        )
        .unwrap_err()
        .code,
        "invalid_crop"
    );
    assert!(e.core.automation.has_turn());
    e.execute_command(
        Command::new(Operation::Adjust(Param::Setting(ParameterId::Exposure), 1)),
        &ctx,
    )
    .unwrap();
    assert!(e.core.document.edit.history().in_gesture());
    assert_eq!(e.core.document.edit.history().steps().0.len(), turn_steps);
    e.finish_gesture();
    assert_eq!(
        e.core.document.edit.history().steps().0.len(),
        turn_steps + 1
    );

    // A valid crop command clears any held crop drag or turn so the next frame
    // cannot overwrite the accepted crop.
    e.view.crop_drag = Some(crate::edit_session::crop::CropDrag::new(
        e.core.document.edit.recipe().crop,
        None,
        false,
        false,
    ));
    e.view.crop_turn = Some(crate::edit_session::crop::CropTurn::new(
        e.core.document.edit.recipe().crop,
        0.,
        [0., 0.],
        [10., 0.],
    ));
    e.execute_command(Command::new(Operation::Crop(CropCommand::Reset)), &ctx)
        .unwrap();
    assert!(e.view.crop_drag.is_none());
    assert!(e.view.crop_turn.is_none());

    // Outside Develop, state.crop is null and crop commands fail with no_document.
    e.core.module = Module::Library;
    assert_eq!(json(e.command_state())["crop"], Value::Null);
    assert_eq!(
        e.execute_command(Command::new(Operation::Crop(CropCommand::Reset)), &ctx)
            .unwrap_err()
            .code,
        "no_document"
    );
}

fn wait_for_job(e: &mut Editor, ctx: &egui::Context, id: u64) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let job = json(
            e.execute_command(Command::new(Operation::Job(id)), ctx)
                .unwrap(),
        );
        if job["status"] != "running" {
            return job;
        }
        assert!(std::time::Instant::now() < deadline, "job {id} timed out");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Measuring the rendered edit runs in memory without writing a file, tracks
/// generation and revision, reflects subsequent edits (like exposure or
/// temperature), reports preview vs. full size, and leaves edit history and
/// open gestures untouched.
#[test]
fn measure_reports_edit_changes_without_mutating_state_or_writing_files() {
    use crate::app::develop::gestures::HoldKind;
    use crate::rendered::{MeasureOptions, MeasureRect, MeasureSpace};

    let ctx = egui::Context::default();
    let (mut e, _) = crate::app::testing::editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    e.onboarding.visible = false;
    let dir = tempfile::tempdir().unwrap();
    let photo_dir = dir.path().join("photos");
    let cache_dir = dir.path().join("decode-cache");
    std::fs::create_dir_all(&photo_dir).unwrap();
    std::fs::create_dir_all(&cache_dir).unwrap();
    e.core.document.path = Some(photo_dir.join("blue.dng"));
    e.core.libraries.decoded =
        crate::decode_cache::DecodeCache::new(cache_dir.clone(), u64::MAX, "test");
    let region = MeasureRect {
        label: Some("center".into()),
        x: 0.25,
        y: 0.25,
        width: 0.5,
        height: 0.5,
    };

    // Start an open pointer gesture and verify read-only measure does not close it
    // or advance history/revision.
    e.edit_gesture(
        crate::app::develop::gestures::id::INSPECTOR,
        HoldKind::Pointer,
        None,
        |r| r.exposure = 0.25,
    );
    assert!(
        e.core.document.edit.history().in_gesture(),
        "test setup must have an active gesture"
    );
    let rev_before = json(e.command_state())["revision"].as_u64().unwrap();
    let gen_before = json(e.command_state())["generation"].as_u64().unwrap();

    // Preview render downscaled to max_edge = 16 (photo is 32×24).
    let started = json(
        e.execute_command(
            Command {
                operation: Operation::Measure(MeasureOptions {
                    max_edge: 16,
                    full: false,
                    space: MeasureSpace::Srgb,
                    histogram: true,
                    regions: vec![region.clone()],
                }),
                target: Target {
                    generation: Some(gen_before),
                    revision: Some(rev_before),
                    ..Default::default()
                },
            },
            &ctx,
        )
        .unwrap(),
    );
    assert!(started.get("path").is_none(), "measure writes no file");
    assert!(
        e.core.document.edit.history().in_gesture(),
        "read-only measure must not commit or end an active gesture"
    );
    let done1 = wait_for_job(&mut e, &ctx, started["job_id"].as_u64().unwrap());
    assert_eq!(done1["status"], "completed", "{done1}");
    assert_eq!(done1["generation"], gen_before);
    assert_eq!(done1["revision"], rev_before);
    let m1 = &done1["measurement"];
    assert_eq!(m1["source"], "preview");
    assert_eq!(m1["color_space"], "srgb");
    assert_eq!(m1["width"], 16);
    assert_eq!(m1["height"], 12);
    assert_eq!(m1["full_width"], 32);
    assert_eq!(m1["full_height"], 24);
    assert_eq!(m1["histogram"]["luminance"].as_array().unwrap().len(), 256);
    assert_eq!(m1["regions"][0]["label"], "center");
    let before_luma = m1["regions"][0]["luma_mean"].as_f64().unwrap();
    assert!(before_luma > 0.0, "expected non-black photo: {m1}");

    // Raise exposure, then measure at full resolution in Melissa RGB without histogram.
    set(&mut e, &ctx, 1.5).unwrap();
    let rev_after = json(e.command_state())["revision"].as_u64().unwrap();
    assert!(rev_after > rev_before);

    let started2 = json(
        e.execute_command(
            Command {
                operation: Operation::Measure(MeasureOptions {
                    max_edge: 1600,
                    full: true,
                    space: MeasureSpace::Melissa,
                    histogram: false,
                    regions: vec![region],
                }),
                target: Target {
                    generation: Some(gen_before),
                    revision: Some(rev_after),
                    ..Default::default()
                },
            },
            &ctx,
        )
        .unwrap(),
    );
    let done2 = wait_for_job(&mut e, &ctx, started2["job_id"].as_u64().unwrap());
    assert_eq!(done2["status"], "completed", "{done2}");
    assert_eq!(done2["revision"], rev_after);
    let m2 = &done2["measurement"];
    assert_eq!(m2["source"], "full");
    assert_eq!(m2["color_space"], "melissa");
    assert_eq!(m2["width"], 32);
    assert_eq!(m2["height"], 24);
    assert!(m2.get("histogram").is_none());
    let after_luma = m2["regions"][0]["luma_mean"].as_f64().unwrap();
    assert!(
        after_luma > before_luma,
        "raising exposure must brighten measured region: before={before_luma}, after={after_luma}"
    );
    assert_eq!(std::fs::read_dir(&photo_dir).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(&cache_dir).unwrap().count(), 0);
}

/// Measure enforces target guards, refuses masks, and respects protected and
/// unready edit states just like output jobs.
#[test]
fn measure_enforces_guards_scope_and_readiness() {
    use crate::rendered::{MeasureOptions, MeasureSpace};

    let (mut e, ctx) = editor();
    let make = |target| Command {
        operation: Operation::Measure(MeasureOptions {
            max_edge: 16,
            full: false,
            space: MeasureSpace::Srgb,
            histogram: false,
            regions: vec![],
        }),
        target,
    };

    // Stale revision.
    let err = e
        .execute_command(
            make(Target {
                revision: Some(999),
                ..Default::default()
            }),
            &ctx,
        )
        .unwrap_err();
    assert_eq!(err.code, "stale_target");

    // Mask scope refused.
    let state = json(e.command_state());
    let err = e
        .execute_command(
            make(Target {
                generation: state["generation"].as_u64(),
                revision: state["revision"].as_u64(),
                mask: Some(0),
                ..Default::default()
            }),
            &ctx,
        )
        .unwrap_err();
    assert_eq!(err.code, "unsupported_scope");

    // Unready (Lightroom edit still being applied).
    e.core.document.pending_lightroom = Some("<x:xmpmeta/>".into());
    let err = e
        .execute_command(make(Target::default()), &ctx)
        .unwrap_err();
    assert_eq!(err.code, "not_ready");

    // Protected edit.
    e.core.document.pending_lightroom = None;
    e.core
        .document
        .edit
        .save_state_mut()
        .protect("from a newer RAWmakase".into());
    let err = e
        .execute_command(make(Target::default()), &ctx)
        .unwrap_err();
    assert_eq!(err.code, "protected");

    // Capabilities advertises `measure`.
    let caps = json(
        e.execute_command(Command::new(Operation::Capabilities), &ctx)
            .unwrap(),
    );
    assert!(
        caps["commands"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("measure"))
    );
}

/// A photo opened from an offline editable preview refuses `full: true`
/// immediately with `not_editable`, while preview measurement stays available,
/// reports the original's `full_width`/`full_height` from metadata, and never
/// reads `document.path` on disk.
#[test]
fn measure_on_editable_preview_refuses_full_and_keeps_preview_with_original_dimensions() {
    use crate::app::worker::{EditablePreviewSource, OpenedFrom};
    use crate::rendered::{MeasureOptions, MeasureSpace};

    let ctx = egui::Context::default();
    let (mut e, image) = crate::app::testing::editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    e.onboarding.visible = false;
    let dir = tempfile::tempdir().unwrap();
    let reappeared = dir.path().join("original.dng");
    std::fs::write(&reappeared, b"unverified replacement bytes").unwrap();
    let mut reduced = (*image).clone();
    reduced.fast = true;
    reduced.metadata.width = 640;
    reduced.metadata.height = 480;
    e.core.document.metadata = Some(reduced.metadata.clone());
    e.core.document.set_image(Arc::new(reduced));
    let original_id = crate::storage::Identity {
        size: 100,
        modified_ns: 0,
        prefix_hash: "original".into(),
    };
    let copy_id = crate::storage::Identity {
        size: 50,
        modified_ns: 0,
        prefix_hash: "copy".into(),
    };
    e.core.document.path = Some(reappeared);
    e.core.document.file = Some(original_id.clone());
    e.core.document.image_file = Some(copy_id);
    e.core.document.from = OpenedFrom::EditablePreview(EditablePreviewSource {
        file: dir.path().join("copy.dng"),
        original: original_id.clone(),
    });
    assert_eq!(
        e.export_photo().unwrap().file.as_ref(),
        Some(&original_id),
        "export_photo must bind Photo::file to the original RAW, not the editable preview copy"
    );
    assert_eq!(
        e.measure_photo().unwrap().file.as_ref(),
        Some(&original_id),
        "measure_photo must bind Photo::file to the original RAW, not the editable preview copy"
    );

    // `full: true` is refused immediately before spawning a job.
    let err = e
        .execute_command(
            Command::new(Operation::Measure(MeasureOptions {
                max_edge: 1600,
                full: true,
                space: MeasureSpace::Srgb,
                histogram: false,
                regions: vec![],
            })),
            &ctx,
        )
        .unwrap_err();
    assert_eq!(err.code, "not_editable");

    // Preview measurement succeeds without reading `reappeared` and reports the
    // original's 640×480 dimensions beside `source: "preview"`.
    let started = json(
        e.execute_command(
            Command::new(Operation::Measure(MeasureOptions {
                max_edge: 1600,
                full: false,
                space: MeasureSpace::Srgb,
                histogram: false,
                regions: vec![],
            })),
            &ctx,
        )
        .unwrap(),
    );
    let done = wait_for_job(&mut e, &ctx, started["job_id"].as_u64().unwrap());
    assert_eq!(done["status"], "completed", "{done}");
    let m = &done["measurement"];
    assert_eq!(m["source"], "preview");
    assert_eq!(m["width"], 32);
    assert_eq!(m["height"], 24);
    assert_eq!(m["full_width"], 640);
    assert_eq!(m["full_height"], 480);
}

#[test]
fn set_parameters_applies_global_and_mask_batches_in_one_undo_step_and_revision() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};

    let (mut e, ctx) = editor();
    let caps = json(
        e.execute_command(Command::new(Operation::Capabilities), &ctx)
            .unwrap(),
    );
    assert!(
        caps["commands"]
            .as_array()
            .unwrap()
            .contains(&serde_json::json!("set_parameters"))
    );

    let initial_recipe = e.core.document.edit.recipe().clone();
    let initial_state = e.command_state();
    let initial_rev = initial_state.revision;
    let initial_gen = initial_state.generation;
    let initial_steps = e.core.document.edit.history().steps().0.len();

    let batch = vec![
        (Param::Setting(ParameterId::Exposure), 0.85),
        (Param::Setting(ParameterId::Contrast), 5.0),
        (Param::Setting(ParameterId::Highlights), -65.0),
        (Param::Setting(ParameterId::Shadows), 38.0),
    ];

    // Stale revision leaves the recipe, History and revision untouched.
    let mut stale = Command::new(Operation::SetParameters(batch.clone()));
    stale.target.generation = Some(initial_gen);
    stale.target.revision = Some(initial_rev + 1);
    assert_eq!(
        e.execute_command(stale, &ctx).unwrap_err().code,
        "stale_target"
    );
    assert_eq!(*e.core.document.edit.recipe(), initial_recipe);
    assert_eq!(e.core.automation.revision, initial_rev);

    // Valid guarded batch applies all four sliders in one step and one revision.
    let mut cmd = Command::new(Operation::SetParameters(batch.clone()));
    cmd.target.generation = Some(initial_gen);
    cmd.target.revision = Some(initial_rev);
    e.execute_command(cmd, &ctx).unwrap();

    let after = e.command_state();
    assert_eq!(after.revision, initial_rev + 1);
    assert_eq!(
        e.core.document.edit.history().steps().0.len(),
        initial_steps + 1
    );
    let (steps, applied) = e.core.document.edit.history().steps();
    assert_eq!(steps[applied - 1].name, "Set Parameters");
    let values = json(&after)["values"].clone();
    assert_eq!(values["exposure"], 0.85);
    assert_eq!(values["contrast"], 5.0);
    assert_eq!(values["highlights"], -65.0);
    assert_eq!(values["shadows"], 38.0);

    // Re-applying identical values does not add a History step or advance revision.
    let mut noop = Command::new(Operation::SetParameters(batch));
    noop.target.generation = Some(after.generation);
    noop.target.revision = Some(after.revision);
    e.execute_command(noop, &ctx).unwrap();
    assert_eq!(e.command_state().revision, after.revision);
    assert_eq!(
        e.core.document.edit.history().steps().0.len(),
        initial_steps + 1
    );

    // Single Undo restores all four sliders; single Redo reapplies all four.
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(*e.core.document.edit.recipe(), initial_recipe);
    e.execute_command(Command::new(Operation::Action(Action::Redo)), &ctx)
        .unwrap();
    assert!((e.core.document.edit.recipe().exposure - 0.85).abs() < 1e-6);
    assert!((e.core.document.edit.recipe().shadows - 0.38).abs() < 1e-6);

    // Mask-scoped batch: requires generation/revision, validates all params atomically,
    // and undoes in one step.
    e.change_edit(None, |r| {
        r.masks.push(MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.0, 0.0],
                to: [1.0, 1.0],
            })],
            ..Default::default()
        });
    });
    let mask_state = e.command_state();
    let mask_recipe_before = e.core.document.edit.recipe().clone();
    let mask_steps_before = e.core.document.edit.history().steps().0.len();

    let mut unguarded_mask = Command::new(Operation::SetParameters(vec![
        (Param::Setting(ParameterId::Exposure), 0.5),
        (Param::Setting(ParameterId::Contrast), 10.0),
    ]));
    unguarded_mask.target.mask = Some(0);
    assert_eq!(
        e.execute_command(unguarded_mask, &ctx).unwrap_err().code,
        "target_required"
    );

    let mut bad_mask = Command::new(Operation::SetParameters(vec![
        (Param::Setting(ParameterId::Exposure), 1.0),
        (Param::Setting(ParameterId::Vibrance), 20.0),
    ]));
    bad_mask.target.generation = Some(mask_state.generation);
    bad_mask.target.revision = Some(mask_state.revision);
    bad_mask.target.mask = Some(0);
    assert_eq!(
        e.execute_command(bad_mask, &ctx).unwrap_err().code,
        "unsupported_parameter"
    );
    assert_eq!(*e.core.document.edit.recipe(), mask_recipe_before);
    assert_eq!(e.command_state().revision, mask_state.revision);

    let mut good_mask = Command::new(Operation::SetParameters(vec![
        (Param::Setting(ParameterId::Exposure), 0.5),
        (Param::Setting(ParameterId::Temperature), 35.0),
    ]));
    good_mask.target.generation = Some(mask_state.generation);
    good_mask.target.revision = Some(mask_state.revision);
    good_mask.target.mask = Some(0);
    e.execute_command(good_mask, &ctx).unwrap();
    assert_eq!(e.command_state().revision, mask_state.revision + 1);
    assert_eq!(
        e.core.document.edit.history().steps().0.len(),
        mask_steps_before + 1
    );
    assert!((e.core.document.edit.recipe().masks[0].adjust.exposure - 0.5).abs() < 1e-6);
    assert!((e.core.document.edit.recipe().masks[0].adjust.temperature - 0.35).abs() < 1e-6);

    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(*e.core.document.edit.recipe(), mask_recipe_before);

    // Single-entry SetParameters keeps the individual slider's History step label and value.
    let single_state = e.command_state();
    let mut single = Command::new(Operation::SetParameters(vec![(
        Param::Setting(ParameterId::Exposure),
        0.5,
    )]));
    single.target.generation = Some(single_state.generation);
    single.target.revision = Some(single_state.revision);
    e.execute_command(single, &ctx).unwrap();
    let (steps, applied) = e.core.document.edit.history().steps();
    assert_eq!(steps[applied - 1].name, "Exposure");
    assert_eq!(steps[applied - 1].value, "+0.50");

    // SetParameters ends an active turn gesture so Undo separates them.
    let before_turn = e.core.document.edit.recipe().clone();
    let steps_before_turn = e.core.document.edit.history().steps().0.len();
    e.execute_command(
        Command::new(Operation::Adjust(Param::Setting(ParameterId::Contrast), 5)),
        &ctx,
    )
    .unwrap();
    let after_turn = e.core.document.edit.recipe().clone();
    let turn_state = e.command_state();
    let mut after_turn_batch = Command::new(Operation::SetParameters(vec![
        (Param::Setting(ParameterId::Highlights), -20.0),
        (Param::Setting(ParameterId::Shadows), 20.0),
    ]));
    after_turn_batch.target.generation = Some(turn_state.generation);
    after_turn_batch.target.revision = Some(turn_state.revision);
    e.execute_command(after_turn_batch, &ctx).unwrap();
    assert_eq!(
        e.core.document.edit.history().steps().0.len(),
        steps_before_turn + 2
    );
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(*e.core.document.edit.recipe(), after_turn);
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(*e.core.document.edit.recipe(), before_turn);
}

#[test]
fn set_parameters_remaps_relative_white_balance_on_rendered_photos() {
    use crate::camera_data::{Metadata, Source};
    let (mut e, ctx) = editor();
    let rendered = Metadata {
        width: 12,
        height: 8,
        wb: [1.; 3],
        source: Source::Rendered,
        ..Default::default()
    };
    e.core.document.metadata = Some(rendered);
    e.core.document.edit.setup_mut().auto_white_balance = Some([5000., 0.]);
    let state = e.command_state();
    let mut cmd = Command::new(Operation::SetParameters(vec![
        (Param::Setting(ParameterId::Temperature), 25.0),
        (Param::Setting(ParameterId::Tint), -15.0),
    ]));
    cmd.target.generation = Some(state.generation);
    cmd.target.revision = Some(state.revision);
    e.execute_command(cmd, &ctx).unwrap();
    let r = e.core.document.edit.recipe();
    assert!((r.incremental_temperature - 25.0).abs() < 1e-6);
    assert!((r.incremental_tint + 15.0).abs() < 1e-6);
    assert_eq!(r.auto_white_balance, None);
    assert_eq!(r.wb, [1.; 3]);
}

#[test]
fn rejected_mask_batch_never_applies_remembered_crop() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};

    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            crop_aspect: "1x1".into(),
            crop_remember_aspect: true,
            ..Default::default()
        },
        None,
    );
    e.onboarding.visible = false;
    e.core.module = Module::Develop;
    let metadata = crate::camera_data::Metadata {
        width: 300,
        height: 200,
        wb: [1.; 3],
        ..Default::default()
    };
    e.core.document.metadata = Some(metadata.clone());
    e.core
        .document
        .set_image(Arc::new(crate::camera_data::CameraImage {
            recovered: Default::default(),
            width: 300,
            height: 200,
            pixels: vec![[0.1; 3]; 60_000].into(),
            metadata,
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }));
    e.core.document.edit.setup_mut().masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.0, 0.0],
            to: [1.0, 1.0],
        })],
        ..Default::default()
    });
    e.view.toggle(Tool::Crop);

    let state = e.command_state();
    let before = e.core.document.edit.recipe().clone();
    let steps_before = e.core.document.edit.history().steps().0.len();

    for (params, mask, expected) in [
        (
            vec![
                (Param::Setting(ParameterId::Exposure), 1.0),
                (Param::Setting(ParameterId::Vibrance), 20.0),
            ],
            0,
            "unsupported_parameter",
        ),
        (
            vec![(Param::Setting(ParameterId::Vibrance), 20.0)],
            0,
            "unsupported_parameter",
        ),
        (
            vec![(Param::Setting(ParameterId::Exposure), 0.5)],
            5,
            "unknown_mask",
        ),
    ] {
        let mut cmd = Command::new(Operation::SetParameters(params));
        cmd.target.generation = Some(state.generation);
        cmd.target.revision = Some(state.revision);
        cmd.target.mask = Some(mask);
        assert_eq!(e.execute_command(cmd, &ctx).unwrap_err().code, expected);
        assert_eq!(*e.core.document.edit.recipe(), before);
        assert_eq!(e.core.document.edit.recipe().crop, [0., 0., 1., 1.]);
        assert_eq!(e.core.document.edit.history().steps().0.len(), steps_before);
        assert_eq!(e.command_state().revision, state.revision);
        assert!(!e.core.document.edit.save_state().needs_save());
    }
}

#[test]
fn set_parameters_enables_switched_off_panels_in_mixed_batches_and_undoes_in_one_step() {
    use crate::model::panels::{Panel, PanelState};

    let (mut e, ctx) = editor();
    let initial_exposure = e.core.document.edit.recipe().exposure;
    let initial_luma = e.core.document.edit.recipe().noise_luma;
    {
        let setup = e.core.document.edit.setup_mut();
        setup.panels.set(Panel::Detail, PanelState::Off);
        setup.panels.set(Panel::ColorMixer, PanelState::Off);
    }
    let state = e.command_state();
    let steps_before = e.core.document.edit.history().steps().0.len();

    let mut cmd = Command::new(Operation::SetParameters(vec![
        (Param::Setting(ParameterId::Exposure), 0.6),
        (Param::Setting(ParameterId::LuminanceNoise), 25.0),
        (Param::Hsl(0, 1), 15.0),
    ]));
    cmd.target.generation = Some(state.generation);
    cmd.target.revision = Some(state.revision);
    e.execute_command(cmd, &ctx).unwrap();

    let recipe = e.core.document.edit.recipe();
    assert!((recipe.exposure - 0.6).abs() < 1e-6);
    assert!((recipe.noise_luma - 0.25).abs() < 1e-6);
    assert!((recipe.hsl[0][1] - 0.15).abs() < 1e-6);
    assert_eq!(recipe.panels.state(Panel::Detail), PanelState::On);
    assert_eq!(recipe.panels.state(Panel::ColorMixer), PanelState::On);
    assert_eq!(e.command_state().revision, state.revision + 1);
    assert_eq!(
        e.core.document.edit.history().steps().0.len(),
        steps_before + 1
    );

    // One Undo restores every changed value and switches both panels back Off.
    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    let undone = e.core.document.edit.recipe();
    assert_eq!(undone.exposure, initial_exposure);
    assert_eq!(undone.noise_luma, initial_luma);
    assert_eq!(undone.hsl[0][1], 0.0);
    assert_eq!(undone.panels.state(Panel::Detail), PanelState::Off);
    assert_eq!(undone.panels.state(Panel::ColorMixer), PanelState::Off);
}

#[test]
fn mask_commands_create_combine_invert_delete_and_undo() {
    use crate::model::masks::{MaskOp, MaskShape};
    use rawmakase_protocol::request::{MaskColorSample, MaskOp as WireMaskOp, MaskSource};

    let (mut e, ctx) = editor();
    let fresh_target = |e: &mut Editor, mask: Option<usize>| {
        let state = e.command_state();
        Target {
            photo_id: state.photo_id,
            generation: Some(state.generation),
            revision: Some(state.revision),
            mask,
        }
    };

    // 1. Create Luminance Range mask with custom name.
    let target = fresh_target(&mut e, None);
    let outcome = e
        .execute_command(
            Command {
                operation: Operation::CreateMask {
                    name: Some("Highlights".into()),
                    source: MaskSource::LuminanceRange {
                        low: 0.6,
                        high: 1.0,
                        falloff: [0.15, 0.0],
                    },
                },
                target,
            },
            &ctx,
        )
        .unwrap();
    let val = serde_json::to_value(&outcome).unwrap();
    assert_eq!(val["mask"], 0);
    assert_eq!(val["component"], 0);
    assert_eq!(val["status"], "completed");
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
    assert_eq!(e.core.document.edit.recipe().masks[0].name, "Highlights");

    // 2. Subtract a Linear Gradient and Intersect a Radial Gradient on mask 0,
    // which shows an adjusted mask in red again, as the Subtract menu does.
    e.change_edit(None, |r| r.masks[0].adjust.exposure = 0.5);
    e.select_mask(Some(0), Some(0));
    e.view.masking.overlay_choice = Some(false);
    let target = fresh_target(&mut e, Some(0));
    let out = e
        .execute_command(
            Command {
                operation: Operation::AddMaskComponent {
                    op: WireMaskOp::Subtract,
                    source: MaskSource::Linear {
                        from: [0.5, 0.0],
                        to: [0.5, 0.5],
                    },
                },
                target,
            },
            &ctx,
        )
        .unwrap();
    assert_eq!(serde_json::to_value(&out).unwrap()["component"], 1);
    assert!(e.mask_overlay_on());

    let target = fresh_target(&mut e, Some(0));
    let out = e
        .execute_command(
            Command {
                operation: Operation::AddMaskComponent {
                    op: WireMaskOp::Intersect,
                    source: MaskSource::Radial {
                        center: [0.5, 0.5],
                        radii: [0.3, 0.2],
                        angle: 15.0,
                        feather: 0.4,
                    },
                },
                target,
            },
            &ctx,
        )
        .unwrap();
    assert_eq!(serde_json::to_value(&out).unwrap()["component"], 2);
    let mask = &e.core.document.edit.recipe().masks[0];
    assert_eq!(mask.components.len(), 3);
    assert_eq!(mask.components[1].op, MaskOp::Subtract);
    assert_eq!(mask.components[2].op, MaskOp::Intersect);

    // 3. Create Color Range mask from point and area samples.
    let target = fresh_target(&mut e, None);
    let out = e
        .execute_command(
            Command {
                operation: Operation::CreateMask {
                    name: None,
                    source: MaskSource::ColorRange {
                        point: Some([0.5, 0.5]),
                        area: Some([0.2, 0.2, 0.8, 0.8]),
                        samples: vec![MaskColorSample::Point([0.1, 0.9])],
                        amount: 0.4,
                    },
                },
                target,
            },
            &ctx,
        )
        .unwrap();
    assert_eq!(serde_json::to_value(&out).unwrap()["mask"], 1);
    match &e.core.document.edit.recipe().masks[1].components[0].shape {
        MaskShape::ColorRange { samples, amount } => {
            assert_eq!(samples.len(), 3);
            assert!((amount - 0.4).abs() < 1e-6);
        }
        other => panic!("expected ColorRange, got {other:?}"),
    }

    // 4. Invert mask 0, then invert component 1, and verify State.masks.
    let target = fresh_target(&mut e, Some(0));
    e.execute_command(
        Command {
            operation: Operation::InvertMask { component: None },
            target,
        },
        &ctx,
    )
    .unwrap();
    let state = e.command_state();
    assert!(state.masks[0].invert);
    assert_eq!(state.masks[0].components.len(), 3);
    assert_eq!(state.masks[0].components[0].kind, "luminance_range");
    assert_eq!(state.masks[0].components[1].op, "subtract");
    assert_eq!(state.masks[0].components[1].kind, "linear");
    assert_eq!(state.masks[0].components[2].op, "intersect");
    assert_eq!(state.masks[0].components[2].kind, "radial");

    let target = fresh_target(&mut e, Some(0));
    e.execute_command(
        Command {
            operation: Operation::InvertMask { component: Some(1) },
            target,
        },
        &ctx,
    )
    .unwrap();
    assert!(e.core.document.edit.recipe().masks[0].components[1].invert);

    // 5. Adding a component to an inverted mask preserves invert_after.
    let target = fresh_target(&mut e, Some(0));
    e.execute_command(
        Command {
            operation: Operation::AddMaskComponent {
                op: WireMaskOp::Add,
                source: MaskSource::LuminanceRange {
                    low: 0.0,
                    high: 0.3,
                    falloff: [0.0, 0.1],
                },
            },
            target,
        },
        &ctx,
    )
    .unwrap();
    assert!(!e.core.document.edit.recipe().masks[0].invert);
    assert!(e.core.document.edit.recipe().masks[0].components[2].invert_after);
    let state = e.command_state();
    assert!(state.masks[0].components[2].invert_after);

    // 5b. Duplicate custom mask names are refused with already_exists.
    let target = fresh_target(&mut e, None);
    let dup = e
        .execute_command(
            Command {
                operation: Operation::CreateMask {
                    name: Some("Highlights".into()),
                    source: MaskSource::LuminanceRange {
                        low: 0.2,
                        high: 0.5,
                        falloff: [0.0, 0.0],
                    },
                },
                target,
            },
            &ctx,
        )
        .unwrap_err();
    assert_eq!(dup.code, "already_exists");

    // 5c. Deleting a component on an unselected mask preserves the selected
    // mask's selected component index.
    let target = fresh_target(&mut e, Some(1));
    e.execute_command(
        Command {
            operation: Operation::AddMaskComponent {
                op: WireMaskOp::Add,
                source: MaskSource::Linear {
                    from: [0.0, 0.0],
                    to: [1.0, 0.0],
                },
            },
            target,
        },
        &ctx,
    )
    .unwrap();
    e.select_mask(Some(0), Some(2));
    assert_eq!(e.selected_component(), Some((0, 2)));
    let target = fresh_target(&mut e, Some(1));
    e.execute_command(
        Command {
            operation: Operation::DeleteMask { component: Some(1) },
            target,
        },
        &ctx,
    )
    .unwrap();
    assert_eq!(e.selected_component(), Some((0, 2)));

    // 6. Delete a single component, then delete a single-component mask via component: Some(0).
    let target = fresh_target(&mut e, Some(0));
    e.execute_command(
        Command {
            operation: Operation::DeleteMask { component: Some(3) },
            target,
        },
        &ctx,
    )
    .unwrap();
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 3);
    assert!(e.core.document.edit.recipe().masks[0].invert);

    let target = fresh_target(&mut e, Some(1));
    let deleted_last = e
        .execute_command(
            Command {
                operation: Operation::DeleteMask { component: Some(0) },
                target,
            },
            &ctx,
        )
        .unwrap();
    let deleted_last = serde_json::to_value(&deleted_last).unwrap();
    assert_eq!(deleted_last["mask"], 1);
    assert!(deleted_last.get("component").is_none());
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
    assert!(e.modal.is_none());

    // 7. Delete the remaining mask and undo it cleanly.
    let target = fresh_target(&mut e, Some(0));
    e.execute_command(
        Command {
            operation: Operation::DeleteMask { component: None },
            target,
        },
        &ctx,
    )
    .unwrap();
    assert!(e.core.document.edit.recipe().masks.is_empty());

    e.execute_command(Command::new(Operation::Action(Action::Undo)), &ctx)
        .unwrap();
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
}

#[test]
fn mask_commands_enforce_guards_scope_limits_and_protected_edits() {
    use rawmakase_protocol::request::{MaskOp as WireMaskOp, MaskSource};

    let (mut e, ctx) = editor();
    let linear = MaskSource::Linear {
        from: [0.0, 0.0],
        to: [1.0, 0.0],
    };

    // create_mask rejects target.mask.
    let state = e.command_state();
    let err = e
        .execute_command(
            Command {
                operation: Operation::CreateMask {
                    name: None,
                    source: linear.clone(),
                },
                target: Target {
                    generation: Some(state.generation),
                    revision: Some(state.revision),
                    mask: Some(0),
                    ..Default::default()
                },
            },
            &ctx,
        )
        .unwrap_err();
    assert_eq!(err.code, "unsupported_scope");

    // add_mask_component / invert_mask / delete_mask require target.mask.
    for op in [
        Operation::AddMaskComponent {
            op: WireMaskOp::Add,
            source: linear.clone(),
        },
        Operation::InvertMask { component: None },
        Operation::DeleteMask { component: None },
    ] {
        let state = e.command_state();
        let err = e
            .execute_command(
                Command {
                    operation: op,
                    target: Target {
                        generation: Some(state.generation),
                        revision: Some(state.revision),
                        ..Default::default()
                    },
                },
                &ctx,
            )
            .unwrap_err();
        assert_eq!(err.code, "target_required");
    }

    // Out-of-bounds mask and component return not_found.
    let state = e.command_state();
    let err = e
        .execute_command(
            Command {
                operation: Operation::DeleteMask { component: None },
                target: Target {
                    generation: Some(state.generation),
                    revision: Some(state.revision),
                    mask: Some(0),
                    ..Default::default()
                },
            },
            &ctx,
        )
        .unwrap_err();
    assert_eq!(err.code, "not_found");

    // Create MAX_GROUPS masks; the next one returns limit_reached.
    for _ in 0..crate::model::masks::MAX_GROUPS {
        let state = e.command_state();
        e.execute_command(
            Command {
                operation: Operation::CreateMask {
                    name: None,
                    source: linear.clone(),
                },
                target: Target {
                    generation: Some(state.generation),
                    revision: Some(state.revision),
                    ..Default::default()
                },
            },
            &ctx,
        )
        .unwrap();
    }
    let state = e.command_state();
    let err = e
        .execute_command(
            Command {
                operation: Operation::CreateMask {
                    name: None,
                    source: linear,
                },
                target: Target {
                    generation: Some(state.generation),
                    revision: Some(state.revision),
                    ..Default::default()
                },
            },
            &ctx,
        )
        .unwrap_err();
    assert_eq!(err.code, "limit_reached");

    // Protected edits refuse mask mutations.
    let prev = e.core.document.edit.recipe().clone();
    e.core
        .document
        .edit
        .save_state_mut()
        .protect("newer release".into());
    let state = e.command_state();
    let err = e
        .execute_command(
            Command {
                operation: Operation::DeleteMask { component: None },
                target: Target {
                    generation: Some(state.generation),
                    revision: Some(state.revision),
                    mask: Some(0),
                    ..Default::default()
                },
            },
            &ctx,
        )
        .unwrap_err();
    assert_eq!(err.code, "protected");
    assert_eq!(*e.core.document.edit.recipe(), prev);
}

#[test]
fn color_range_command_samples_committed_recipe_ignoring_crop_tool_and_before_compare() {
    use crate::app::develop::before_after::Compare;
    use crate::app::develop::state::Tool;
    use crate::model::masks::MaskShape;
    use rawmakase_protocol::request::MaskSource;

    let (mut e, ctx) = editor();
    // Build a two-tone image: left half dark, right half bright, then crop to
    // the right half so committed `[0.25, 0.5]` is bright whereas uncropped
    // `[0.25, 0.5]` (when Tool::Crop is active) would be dark.
    let mut pixels = Vec::with_capacity(64 * 48);
    for _y in 0..48 {
        for x in 0..64 {
            let v = if x < 32 { 0.02 } else { 0.8 };
            pixels.push([v, v, v]);
        }
    }
    let metadata = crate::camera_data::Metadata {
        width: 64,
        height: 48,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let im = Arc::new(crate::camera_data::CameraImage {
        recovered: Default::default(),
        width: 64,
        height: 48,
        pixels: pixels.into(),
        metadata: metadata.clone(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    e.core.document.metadata = Some(metadata);
    e.core.document.set_image(im);
    e.change_edit(None, |r| {
        r.crop = [0.5, 0.0, 1.0, 1.0];
        r.exposure = 1.0;
    });

    let sample_at = |e: &mut Editor, point: [f32; 2], area: Option<[f32; 4]>| {
        let state = e.command_state();
        let source = match area {
            Some(rect) => MaskSource::ColorRange {
                point: None,
                area: Some(rect),
                samples: Vec::new(),
                amount: 0.5,
            },
            None => MaskSource::ColorRange {
                point: Some(point),
                area: None,
                samples: Vec::new(),
                amount: 0.5,
            },
        };
        e.execute_command(
            Command {
                operation: Operation::CreateMask { name: None, source },
                target: Target {
                    generation: Some(state.generation),
                    revision: Some(state.revision),
                    ..Default::default()
                },
            },
            &ctx,
        )
        .unwrap();
        let last = e.core.document.edit.recipe().masks.last().unwrap();
        match &last.components[0].shape {
            MaskShape::ColorRange { samples, .. } => samples[0].clone(),
            other => panic!("expected ColorRange, got {other:?}"),
        }
    };

    // Baseline in normal view.
    let baseline_pt = sample_at(&mut e, [0.25, 0.5], None);
    let baseline_area = sample_at(&mut e, [0.0, 0.0], Some([0.1, 0.2, 0.4, 0.8]));

    // With Crop tool active and BeforeOnly compare active, control sampling
    // must still match the committed recipe (`preview_photo`).
    e.view.set_tool(Tool::Crop);
    e.set_compare(Compare::BeforeOnly);
    let under_crop_before_pt = sample_at(&mut e, [0.25, 0.5], None);
    let under_crop_before_area = sample_at(&mut e, [0.0, 0.0], Some([0.1, 0.2, 0.4, 0.8]));
    assert_eq!(under_crop_before_pt, baseline_pt);
    assert_eq!(under_crop_before_area, baseline_area);
}

#[test]
fn color_range_point_sampling_uses_ai_denoise_source() {
    use crate::camera_data::CameraImage;
    use crate::develop::AiSource;
    use crate::model::masks::MaskShape;
    use rawmakase_protocol::request::MaskSource;

    let (mut e, ctx) = editor();
    let (w, h) = (12usize, 8usize);
    let metadata = crate::camera_data::Metadata {
        source: crate::camera_data::Source::Rendered,
        width: w as u32,
        height: h as u32,
        wb: [1.; 3],
        ..Default::default()
    };
    let blue = Arc::new(CameraImage {
        recovered: Default::default(),
        width: w as u32,
        height: h as u32,
        pixels: vec![[0.1, 0.2, 0.7]; w * h].into(),
        metadata: metadata.clone(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    e.core.document.metadata = Some(metadata.clone());
    *e.core.document.edit.setup_mut() = crate::model::recipe::Recipe::for_rendered(&metadata);
    e.core.document.set_image(blue.clone());

    let denoised = CameraImage {
        recovered: Default::default(),
        width: w as u32,
        height: h as u32,
        pixels: vec![[0.1, 0.7, 0.2]; w * h].into(),
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let source = AiSource::recover(denoised, rawmakase_cancel::Cancel::NEVER).unwrap();
    e.core.document.ai.begin_test_request(&blue);
    e.ai_denoise_update(crate::ai_denoise::Update {
        plain: Arc::downgrade(&blue),
        state: crate::ai_denoise::State::Ready(source),
    });
    e.core.document.edit.setup_mut().ai_denoise.enabled = true;
    e.core.document.edit.setup_mut().ai_denoise.amount = 1.;

    let sample_point = |e: &mut Editor| {
        let state = e.command_state();
        e.execute_command(
            Command {
                operation: Operation::CreateMask {
                    name: None,
                    source: MaskSource::ColorRange {
                        point: Some([0.5, 0.5]),
                        area: None,
                        samples: Vec::new(),
                        amount: 0.5,
                    },
                },
                target: Target {
                    generation: Some(state.generation),
                    revision: Some(state.revision),
                    ..Default::default()
                },
            },
            &ctx,
        )
        .unwrap();
        let last = e.core.document.edit.recipe().masks.last().unwrap();
        match &last.components[0].shape {
            MaskShape::ColorRange { samples, .. } => samples[0].colors()[0],
            other => panic!("expected ColorRange, got {other:?}"),
        }
    };

    let ai_lab = sample_point(&mut e);
    assert!(
        ai_lab[1] < -0.05 && ai_lab[2] > 0.,
        "expected green from AI Denoise source, got {ai_lab:?}"
    );

    e.core.document.edit.setup_mut().ai_denoise.enabled = false;
    let raw_lab = sample_point(&mut e);
    assert!(
        raw_lab[2] < -0.05,
        "expected blue from un-denoised image once AI Denoise is off, got {raw_lab:?}"
    );
}

#[test]
fn duplicate_create_mask_name_does_not_apply_remembered_crop() {
    use super::Tool;
    use rawmakase_protocol::request::MaskSource;

    let (mut e, ctx) = editor();
    let linear = MaskSource::Linear {
        from: [0.0, 0.0],
        to: [1.0, 1.0],
    };
    let state = e.command_state();
    e.execute_command(
        Command {
            operation: Operation::CreateMask {
                name: Some("Sky".into()),
                source: linear.clone(),
            },
            target: Target {
                generation: Some(state.generation),
                revision: Some(state.revision),
                ..Default::default()
            },
        },
        &ctx,
    )
    .unwrap();

    // Activate Crop with a remembered aspect ratio that hasn't been read yet.
    e.view.set_tool(Tool::Crop);
    e.view.remember_aspect = true;
    e.view.aspect_read = false;
    e.view.aspect_carried = false;
    e.view.chosen_aspect = 1.0;

    let before_state = e.command_state();
    let before_crop = e.core.document.edit.recipe().crop;
    assert_eq!(before_crop, [0., 0., 1., 1.]);

    let err = e
        .execute_command(
            Command {
                operation: Operation::CreateMask {
                    name: Some("Sky".into()),
                    source: linear,
                },
                target: Target {
                    generation: Some(before_state.generation),
                    revision: Some(before_state.revision),
                    ..Default::default()
                },
            },
            &ctx,
        )
        .unwrap_err();
    assert_eq!(err.code, "already_exists");
    assert_eq!(e.core.document.edit.recipe().crop, [0., 0., 1., 1.]);
    assert_eq!(e.command_state().revision, before_state.revision);
}

#[test]
fn color_range_sampling_uses_pending_remembered_crop() {
    use super::Tool;
    use crate::camera_data::CameraImage;
    use crate::model::masks::MaskShape;
    use rawmakase_protocol::request::MaskSource;

    let (mut e, ctx) = editor();
    // 24x8 image: outer thirds blue, center 8x8 square green.
    let (w, h) = (24usize, 8usize);
    let mut pixels = Vec::with_capacity(w * h);
    for _y in 0..h {
        for x in 0..w {
            if (8..16).contains(&x) {
                pixels.push([0.1, 0.7, 0.2]);
            } else {
                pixels.push([0.1, 0.2, 0.7]);
            }
        }
    }
    let metadata = crate::camera_data::Metadata {
        source: crate::camera_data::Source::Rendered,
        width: w as u32,
        height: h as u32,
        wb: [1.; 3],
        ..Default::default()
    };
    e.core.document.metadata = Some(metadata.clone());
    *e.core.document.edit.setup_mut() = crate::model::recipe::Recipe::for_rendered(&metadata);
    e.core.document.set_image(Arc::new(CameraImage {
        recovered: Default::default(),
        width: w as u32,
        height: h as u32,
        pixels: pixels.into(),
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }));

    // Unread 1:1 remembered crop will crop to the center 8x8 green square.
    e.view.set_tool(Tool::Crop);
    e.view.remember_aspect = true;
    e.view.aspect_read = false;
    e.view.aspect_carried = false;
    e.view.chosen_aspect = 1.0;

    let state = e.command_state();
    e.execute_command(
        Command {
            operation: Operation::CreateMask {
                name: None,
                source: MaskSource::ColorRange {
                    // [0.1, 0.5] is blue on the uncropped 24x8 image, but green
                    // inside the committed 1:1 center square.
                    point: Some([0.1, 0.5]),
                    area: None,
                    samples: Vec::new(),
                    amount: 0.5,
                },
            },
            target: Target {
                generation: Some(state.generation),
                revision: Some(state.revision),
                ..Default::default()
            },
        },
        &ctx,
    )
    .unwrap();

    let crop = e.core.document.edit.recipe().crop;
    assert!((crop[0] - 1.0 / 3.0).abs() < 1e-4, "crop={crop:?}");
    assert!((crop[2] - 2.0 / 3.0).abs() < 1e-4, "crop={crop:?}");
    let lab = match &e.core.document.edit.recipe().masks[0].components[0].shape {
        MaskShape::ColorRange { samples, .. } => samples[0].colors()[0],
        other => panic!("expected ColorRange, got {other:?}"),
    };
    assert!(
        lab[1] < -0.05 && lab[2] > 0.,
        "expected green from committed square crop, got {lab:?}"
    );
}

#[test]
fn create_and_add_mask_end_active_mask_drag() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use rawmakase_protocol::request::{MaskOp as WireMaskOp, MaskSource};

    let (mut e, ctx) = editor();
    let radial = MaskShape::Radial {
        center: [0.5, 0.5],
        radii: [0.25, 0.2],
        angle: 0.,
        feather: 0.5,
    };
    e.change_edit(None, |r| {
        r.masks.push(MaskGroup {
            name: "Radial".into(),
            components: vec![MaskComponent::new(radial.clone())],
            ..Default::default()
        });
    });
    e.select_mask(Some(0), Some(0));
    e.view.masking.begin_handle_drag_for_tests(radial.clone());
    assert!(e.view.masking.has_active_drag());

    let state = e.command_state();
    e.execute_command(
        Command {
            operation: Operation::CreateMask {
                name: None,
                source: MaskSource::Linear {
                    from: [0.0, 0.0],
                    to: [1.0, 1.0],
                },
            },
            target: Target {
                generation: Some(state.generation),
                revision: Some(state.revision),
                ..Default::default()
            },
        },
        &ctx,
    )
    .unwrap();
    assert!(!e.view.masking.has_active_drag());

    e.select_mask(Some(0), Some(0));
    e.view.masking.begin_handle_drag_for_tests(radial.clone());
    assert!(e.view.masking.has_active_drag());
    let state = e.command_state();
    e.execute_command(
        Command {
            operation: Operation::AddMaskComponent {
                op: WireMaskOp::Subtract,
                source: MaskSource::Linear {
                    from: [0.5, 0.0],
                    to: [0.5, 1.0],
                },
            },
            target: Target {
                generation: Some(state.generation),
                revision: Some(state.revision),
                mask: Some(0),
                ..Default::default()
            },
        },
        &ctx,
    )
    .unwrap();
    assert!(!e.view.masking.has_active_drag());

    e.select_mask(Some(0), Some(0));
    e.view.masking.begin_handle_drag_for_tests(radial);
    assert!(e.view.masking.has_active_drag());
    let state = e.command_state();
    e.execute_command(
        Command {
            operation: Operation::DeleteMask { component: Some(1) },
            target: Target {
                generation: Some(state.generation),
                revision: Some(state.revision),
                mask: Some(0),
                ..Default::default()
            },
        },
        &ctx,
    )
    .unwrap();
    assert!(!e.view.masking.has_active_drag());
}

/// A client reads from `state` and `capabilities` which units and range a mask's Temp and
/// Tint take, and the values at that range's ends are set as given.
#[test]
fn a_kelvin_masks_temp_and_tint_are_advertised_in_its_units() {
    let (mut e, ctx) = editor();
    let masks = &mut e.core.document.edit.setup_mut().masks;
    masks.push(Default::default());
    masks.push(Default::default());
    masks[1].use_kelvin(5500., 0.);
    let state = serde_json::to_value(e.command_state()).unwrap();
    assert_eq!(state["masks"][0]["white_balance"], "relative");
    assert_eq!(state["masks"][1]["white_balance"], "kelvin");
    let listed = serde_json::to_value(parameter::capabilities()).unwrap();
    for listed in listed.as_array().unwrap() {
        let name = listed["name"].as_str().unwrap();
        let Some(range) = listed.get("kelvin_mask") else {
            assert!(!["temperature", "tint"].contains(&name), "{name}");
            continue;
        };
        assert_eq!(listed["mask_unit"], "percent");
        for end in ["min", "max"] {
            let value = range[end].as_f64().unwrap() as f32;
            let state = e.command_state();
            let mut command = Command::new(Operation::Set(Param::parse(name).unwrap(), value));
            command.target = Target {
                mask: Some(1),
                generation: Some(state.generation),
                revision: Some(state.revision),
                ..Default::default()
            };
            e.execute_command(command, &ctx).unwrap();
            let got = e.command_state().masks[1].values[name];
            assert!((got - value).abs() < 0.5, "{name} {end}: {got}");
        }
    }
}

/// A MIDI control covers the range its mask's Temp and Tint take: kelvin and tint units on
/// a Kelvin mask, the relative sliders' on any other.
#[test]
fn a_control_covers_the_range_its_masks_white_balance_takes() {
    let (mut e, ctx) = editor();
    let masks = &mut e.core.document.edit.setup_mut().masks;
    masks.push(Default::default());
    masks.push(Default::default());
    masks[1].use_kelvin(5500., 0.);
    for (name, mask, at) in [
        ("temperature", 0, [-100., 0., 100.]),
        ("tint", 0, [-100., 0., 100.]),
        (
            "temperature",
            1,
            [2000., 2000. + 48000. * 64. / 127., 50000.],
        ),
        ("tint", 1, [-150., 0., 150.]),
    ] {
        for (value, want) in [0, 64, 127].into_iter().zip(at) {
            let state = e.command_state();
            let param = Param::parse(name).unwrap();
            let mut command = Command::new(Operation::ControlValue(param, value));
            command.target = Target {
                mask: Some(mask),
                generation: Some(state.generation),
                revision: Some(state.revision),
                ..Default::default()
            };
            e.execute_command(command, &ctx).unwrap();
            let got = e.command_state().masks[mask].values[name];
            assert!(
                (got - want).abs() < 1.,
                "{name} of mask {mask} at {value}: {got}"
            );
        }
    }
}
