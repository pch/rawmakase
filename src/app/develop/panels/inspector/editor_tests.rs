//! Editor tests of `inspector`: the whole editor driven through its frames.
use crate::app::testing::*;
use crate::app::*;
use crate::camera_data::Metadata;
use eframe::egui::{Pos2, Rect, Vec2};

#[test]
fn double_clicking_a_defringe_hue_resets_it_to_its_colors_default() {
    let ctx = egui::Context::default();
    let mut effects = crate::model::effects::Effects {
        // Green below its default, as the fringe selector can leave it.
        defringe_ranges: [[0.1, 0.95], [0.0, 0.2]],
        ..Default::default()
    };
    let mut time = 0.;
    let mut step = crate::app::develop::step_name::StepName::default();
    let mut frame = |effects: &mut crate::model::effects::Effects,
                     events: Vec<egui::Event>,
                     wait: f64| {
        time += wait;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(320., 400.))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| crate::app::develop::panels::inspector::defringe_sliders(ui, &mut step, effects),
        );
        output.textures_delta.clear();
    };
    // Six rows, Purple then Green: Amount, Hue (low end), Hue (high end).
    frame(&mut effects, vec![], 0.);
    use crate::app::ui::widgets::{SLIDER_GAP, SLIDER_LABEL, SLIDER_ROW};
    let row = SLIDER_GAP + SLIDER_ROW + ctx.global_style().spacing.item_spacing.y;
    // The middle of a row's rail, under its label line.
    let rail = SLIDER_GAP + SLIDER_LABEL + (SLIDER_ROW - SLIDER_LABEL) / 2.;
    // Either end resets the whole range: Purple's high end, Green's low end.
    for i in [2, 4] {
        let at = Pos2::new(
            40.,
            ctx.global_style().spacing.window_margin.top as f32 + row * i as f32 + rail,
        );
        let click = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        // Apart in time, so egui never counts a triple click.
        frame(&mut effects, vec![egui::Event::PointerMoved(at)], 1.);
        for pressed in [true, false, true, false] {
            frame(&mut effects, vec![click(pressed)], 0.05);
        }
    }
    assert_eq!(effects.defringe_ranges, [[0.3, 0.7], [0.4, 0.6]]);
    // History names the range reset, not the value the clamped end briefly took.
    assert_eq!(
        step.given(),
        Some(("Defringe Green Hue".to_string(), "40 / 60".to_string()))
    );
}

#[test]
fn the_crop_drawer_keeps_its_layout_whatever_its_buttons_show() {
    let ctx = egui::Context::default();
    crate::app::ui::icons::install(&ctx);
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.view.set_tool(crate::app::develop::state::Tool::Crop);
    let size = |e: &mut Editor, width: f32| {
        let mut rect = Rect::NOTHING;
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(width);
                    let frame = e.begin_edit_frame();
                    rect = ui.scope(|ui| e.tool_drawer(ui)).response.rect;
                    e.finish_edit_frame(
                        frame,
                        crate::app::develop::editing::frame_input_from_ctx(&ctx),
                    );
                },
            );
            output.textures_delta.clear();
        }
        rect
    };
    let plain = size(&mut e, 320.);
    e.view.ruler = crate::app::develop::tools::crop_tool::Ruler::Armed;
    let _ = e.document.straighten.start();
    e.view.aspect = 0.8;
    e.view
        .crop_guides
        .pick(crate::app::develop::tools::crop_tool::Guide::GoldenSpiral);
    let busy = size(&mut e, 320.);
    assert_eq!(plain.size(), busy.size());
}

#[test]
fn the_basic_panel_offers_relative_white_balance_for_a_jpeg() {
    use egui::accesskit::Role;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let m = Metadata {
        source: crate::camera_data::Source::Rendered,
        width: 64,
        height: 48,
        ..Default::default()
    };
    let (profiles, _) = crate::camera_profiles::ProfileLibrary::none().installed(&m);
    editor.document.reset(None);
    let (generation, _) = editor.document.start_load();
    for event in [
        Event::Header(Box::new(worker::LoadedHeader {
            from: Default::default(),
            id: generation,
            file: None,
            path: "photo.jpg".into(),
            metadata: m.clone(),
            recipe: Recipe::for_rendered(&m),
            export: Default::default(),
            status: "Original".into(),
        })),
        Event::Profiles {
            id: generation,
            profiles,
            errors: Vec::new(),
            groups: Default::default(),
            imported: false,
        },
    ] {
        editor.tx.send(event).unwrap();
    }
    editor.events(&ctx);
    controls_frame(&ctx, &mut editor, vec![]);
    let update = controls_frame(&ctx, &mut editor, vec![]);
    let nodes = || update.nodes.iter().map(|(_, node)| node);
    let combo = |value: &str| {
        nodes()
            .find(|n| n.role() == Role::ComboBox && n.value() == Some(value))
            .cloned()
            .unwrap_or_else(|| panic!("no {value} menu"))
    };
    let white_balance = combo("As Shot");
    let below = centre(&white_balance).y;
    // The first slider under the WB menu is relative Temp, then Tint: ±100 each.
    let mut numbers: Vec<_> = nodes()
        .filter(|n| n.role() == Role::SpinButton && centre(n).y > below)
        .collect();
    numbers.sort_by(|a, b| centre(a).y.total_cmp(&centre(b).y));
    for number in &numbers[..2] {
        assert_eq!(
            (number.min_numeric_value(), number.max_numeric_value()),
            (Some(-100.), Some(100.))
        );
    }
    // The profile is the file's own; nothing to import.
    let profile = combo("Embedded");
    let [down, up] = press_and_release(centre(&profile));
    controls_frame(&ctx, &mut editor, down);
    controls_frame(&ctx, &mut editor, up);
    let menu = controls_frame(&ctx, &mut editor, vec![]);
    let labels: Vec<String> = menu
        .nodes
        .iter()
        // A drop-down shows the choice it holds beside its name.
        .flat_map(|(_, n)| [n.label(), n.value()])
        .flatten()
        .map(String::from)
        .collect();
    let count = |labels: &[String], label: &str| labels.iter().filter(|l| *l == label).count();
    // Open: the menu lists the profile beside the box showing it.
    assert_eq!(count(&labels, "Embedded"), 2, "{labels:?}");
    for absent in [
        "Default (camera matrix)",
        "Import Adobe profiles for this camera",
        "Import profiles…",
        "Import profiles from folder…",
        "Import LUTs…",
    ] {
        assert_eq!(count(&labels, absent), 0, "{absent}: {labels:?}");
    }
    // Close it, then open the WB menu: no Kelvin presets.
    let closed = controls_frame(
        &ctx,
        &mut editor,
        vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    let [down, up] = press_and_release(centre(&white_balance));
    controls_frame(&ctx, &mut editor, down);
    controls_frame(&ctx, &mut editor, up);
    let menu = controls_frame(&ctx, &mut editor, vec![]);
    // What the menu adds to the panels, which have controls of the same names
    // (Basic's Auto, Upright's).
    let shown = |frame: &egui::accesskit::TreeUpdate| -> Vec<String> {
        frame
            .nodes
            .iter()
            // A drop-down shows the choice it holds beside its name.
            .flat_map(|(_, n)| [n.label(), n.value()])
            .flatten()
            .map(String::from)
            .collect()
    };
    let (labels, closed) = (shown(&menu), shown(&closed));
    let added = |label: &str| count(&labels, label) - count(&closed, label);
    // The box shows As Shot, and the menu offers it with Auto and Custom.
    assert_eq!(count(&labels, "As Shot"), 2, "{labels:?}");
    for offered in ["As Shot", "Auto", "Custom"] {
        assert_eq!(added(offered), 1, "{offered}: {labels:?}");
    }
    assert_eq!(count(&labels, "Daylight"), 0, "{labels:?}");
}

#[test]
fn the_crop_aspect_names_the_crops_ratio_beside_its_padlock() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::app::ui::icons::install(&ctx);
    let drawer = |crop_aspect: &str, crop: [f32; 4]| {
        let mut e = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session {
                crop_aspect: crop_aspect.into(),
                ..Default::default()
            },
            None,
        );
        e.document
            .set_image(std::sync::Arc::new(crate::camera_data::CameraImage {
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
            }));
        e.document.edit.setup_mut().crop = crop;
        e.view.toggle(crate::app::develop::state::Tool::Crop);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 800.))),
                ..Default::default()
            },
            |ui| {
                let frame = e.begin_edit_frame();
                e.tool_drawer(ui);
                e.finish_edit_frame(
                    frame,
                    crate::app::develop::editing::frame_input_from_ctx(&ctx),
                );
            },
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accessibility is on")
    };
    let custom = [0., 0., 0.75, 1.];
    // Free: Custom, as Lightroom shows it, beside an open padlock (measured).
    let free = drawer("free", custom);
    assert!(labelled(&free, "Custom").is_some());
    assert!(labelled(&free, "Aspect unlocked").is_some());
    assert!(labelled(&free, "Aspect locked").is_none());
    // Unlocked and uncropped, the photo's own ratio is named.
    let whole = drawer("free", [0., 0., 1., 1.]);
    assert!(labelled(&whole, "Original").is_some());
    assert!(labelled(&whole, "Aspect unlocked").is_some());
    // A ratio chosen locks the Custom crop as read.
    let locked = drawer("original", custom);
    assert!(labelled(&locked, "Custom").is_some());
    assert!(labelled(&locked, "Aspect locked").is_some());
}

#[test]
fn clicking_the_crop_padlock_locks_and_unlocks_the_aspect() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::app::ui::icons::install(&ctx);
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session {
            crop_aspect: "free".into(),
            ..Default::default()
        },
        None,
    );
    e.document
        .set_image(std::sync::Arc::new(crate::camera_data::CameraImage {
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
        }));
    e.document.edit.setup_mut().crop = [0., 0., 0.75, 1.];
    e.view.toggle(crate::app::develop::state::Tool::Crop);
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 800.))),
                events,
                ..Default::default()
            },
            |ui| {
                let frame = e.begin_edit_frame();
                e.tool_drawer(ui);
                e.finish_edit_frame(
                    frame,
                    crate::app::develop::editing::frame_input_from_ctx(&ctx),
                );
            },
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accessibility is on")
    };
    let click = |e: &mut Editor, label: &str| {
        let tree = frame(e, vec![]);
        let at = centre(labelled(&tree, label).expect(label));
        let [down, up] = press_and_release(at);
        frame(e, down);
        frame(e, up);
        frame(e, vec![])
    };
    let tree = click(&mut e, "Aspect unlocked");
    assert!(labelled(&tree, "Aspect locked").is_some());
    assert!(e.crop_constraint().is_some());
    let tree = click(&mut e, "Aspect locked");
    assert!(labelled(&tree, "Aspect unlocked").is_some());
    assert_eq!(e.crop_constraint(), None);
}

/// Picking an overlay from the Crop panel's menu starts it the right way round, as
/// O does, even when it is the overlay already shown.
#[test]
fn picking_an_overlay_from_the_crop_panel_starts_it_upright() {
    use crate::app::develop::tools::crop_tool::{CropGuides, Guide};
    use egui::accesskit::Role;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    crate::app::ui::icons::install(&ctx);
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.view.toggle(crate::app::develop::state::Tool::Crop);
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 800.))),
                events,
                ..Default::default()
            },
            |ui| {
                let frame = e.begin_edit_frame();
                e.tool_drawer(ui);
                e.finish_edit_frame(
                    frame,
                    crate::app::develop::editing::frame_input_from_ctx(&ctx),
                );
            },
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accessibility is on")
    };
    let press = |e: &mut Editor, at: Pos2| {
        let [down, up] = press_and_release(at);
        frame(e, down);
        frame(e, up);
        frame(e, vec![])
    };
    let pick = |e: &mut Editor, name: &str| {
        let tree = frame(e, vec![]);
        let menu = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() == Role::ComboBox && n.label() == Some("Overlay"))
            .expect("the Overlay menu");
        let tree = press(e, centre(menu));
        let item = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() != Role::ComboBox && n.label() == Some(name))
            .unwrap_or_else(|| panic!("no {name} in the menu"));
        press(e, centre(item));
    };
    let turned = |guide| CropGuides::new(guide, 1, Default::default());
    // Another overlay starts upright.
    e.set_crop_guides(turned(Guide::GoldenSpiral));
    pick(&mut e, "Triangle");
    assert_eq!(
        (e.view.crop_guides.guide(), e.view.crop_guides.orientation()),
        (Guide::Triangle, 0)
    );
    // So does the one already shown, turned.
    e.set_crop_guides(turned(Guide::Triangle));
    pick(&mut e, "Triangle");
    assert_eq!(
        (e.view.crop_guides.guide(), e.view.crop_guides.orientation()),
        (Guide::Triangle, 0)
    );
}

/// At the adjustments panel's narrowest, the Tone Curve's toolbar in Point mode
/// fits its column: the channel dots never pass the contents' edge, which keeps
/// them clear of the scroll bar.
#[test]
fn the_tone_curve_toolbar_fits_the_narrowest_panel() {
    let ctx = egui::Context::default();
    // The panel at its minimum, less its frame's margins on both sides.
    let width = crate::app::shell::workspace::ADJUSTMENTS_MIN - 2. * 8.;
    let mut view = crate::app::develop::state::ViewState {
        parametric_curve: false,
        ..Default::default()
    };
    let mut recipe = crate::model::recipe::Recipe::default();
    let mut step = crate::app::develop::step_name::StepName::default();
    let mut used = Rect::NOTHING;
    for _ in 0..2 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 1200.))),
                ..Default::default()
            },
            |ui| {
                // In the adjustments, whose sections have the wider inset.
                let _side = crate::app::ui::widgets::SectionSide::enter(
                    ui,
                    crate::app::ui::widgets::SectionGroup::DevelopRight,
                );
                let column = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 1200.));
                used = ui
                    .scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                        super::panels::tone_curve::show(
                            ui,
                            &mut step,
                            &mut recipe,
                            &mut view,
                            || [[0; 256]; 3],
                            None,
                            &[],
                        );
                    })
                    .response
                    .rect;
            },
        );
        output.textures_delta.clear();
    }
    assert!(
        used.right() <= width + 0.5,
        "the toolbar reaches {} in a {width} pt panel",
        used.right()
    );
}

/// The Crop drawer, its aspect and overlay drop-downs beside its buttons, for
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_crop_drawer() {
    crate::app::ui::shots::shot(
        "crop-drawer",
        Vec2::new(340., 330.),
        |e, _| e.view.set_tool(crate::app::develop::state::Tool::Crop),
        |e, ctx| {
            crate::app::ui::shots::panel(ctx, 320., |ui| {
                let frame = e.begin_edit_frame();
                e.tool_drawer(ui);
                e.finish_edit_frame(
                    frame,
                    crate::app::develop::editing::frame_input_from_ctx(ctx),
                );
            });
        },
    );
}

/// A photo whose file carries the lens correction `lens`, for the Lens Corrections
/// shots.
fn lens_photo(lens: crate::optics::LensCorrection) -> Metadata {
    Metadata {
        make: "Samsung".into(),
        model: "SM-S911B".into(),
        lens_model: "Samsung Galaxy S23 Rear Main Camera".into(),
        lens: Some(lens),
        width: 4000,
        height: 3000,
        ..Default::default()
    }
}

/// Draws the Lens Corrections panel for photo `m`, with Enable Profile Corrections
/// `on` and the file's own correction `file`, as `<name>.png`
/// ([`crate::app::ui::shots`]).
fn lens_corrections_shot(name: &str, m: Metadata, on: bool, file: bool) {
    use crate::model::recipe::{ProfileCorrections, Recipe};
    let mut recipe = Recipe {
        lens_file_correction: file,
        ..Recipe::for_metadata(&m)
    };
    let state = if on {
        ProfileCorrections::On
    } else {
        ProfileCorrections::Off
    };
    recipe.set_profile_corrections(&m, state);
    let mut step = crate::app::develop::step_name::StepName::default();
    let mut view = crate::app::develop::state::ViewState::default();
    let lensfun = super::lensfun::View {
        db: None,
        running: None,
        progress: None,
        failure: None,
        suggest: false,
    };
    let width = 340.;
    crate::app::ui::shots::shot(
        name,
        Vec2::new(width + 20., if on { 720. } else { 640. }),
        |_, _| {},
        |_, ctx| {
            let palette = crate::app::ui::theme::palette(ctx);
            crate::app::ui::shots::panel(ctx, width, |ui| {
                let _side = crate::app::ui::widgets::SectionSide::enter(
                    ui,
                    crate::app::ui::widgets::SectionGroup::DevelopRight,
                );
                super::panels::lens_corrections::show(
                    ui,
                    &mut step,
                    &mut recipe,
                    &mut view,
                    Some(&m),
                    &lensfun,
                    &palette,
                );
            });
        },
    );
}

/// Lens Corrections for a phone DNG whose warp the file stores (#1289): the switch
/// for the file's own correction, on and off, with Enable Profile Corrections off
/// and on; a Nikon optional profile, which follows Enable Profile Corrections, gets
/// no switch and no note; Sony's lateral CA is only part of the file's data, and
/// with Enable Profile Corrections on its stand-in renders whatever the switch says,
/// so the switch is disabled.
#[test]
fn shots_of_lens_corrections_stored_in_the_file() {
    use crate::optics::{LensCorrection, Radial};
    let warp = |source: &str, default_on| LensCorrection {
        source: source.into(),
        default_on,
        distortion: Radial::new(vec![0., 1.], vec![1., 1.02]),
        ..Default::default()
    };
    let dng = lens_photo(warp(LensCorrection::DNG_OPCODES, true));
    for (name, on, file) in [
        ("lens-corrections-dng-off", false, true),
        ("lens-corrections-dng-on", true, true),
        ("lens-corrections-dng-file-off", false, false),
        ("lens-corrections-dng-file-off-profile-on", true, false),
    ] {
        lens_corrections_shot(name, dng.clone(), on, file);
    }
    let nikon = Metadata {
        make: "Nikon".into(),
        model: "Z 8".into(),
        lens_model: "NIKKOR Z 14-24mm f/2.8 S".into(),
        ..lens_photo(warp("Nikon built-in", false))
    };
    lens_corrections_shot(
        "lens-corrections-nikon-optional-off",
        nikon.clone(),
        false,
        true,
    );
    lens_corrections_shot("lens-corrections-nikon-optional-on", nikon, true, true);
    let sony = sony_photo();
    lens_corrections_shot("lens-corrections-sony-off", sony.clone(), false, true);
    lens_corrections_shot("lens-corrections-sony-file-off", sony.clone(), false, false);
    lens_corrections_shot("lens-corrections-sony-on", sony, true, true);
}

/// A Sony photo whose lateral CA always applies and whose fuller tables stand in
/// for a profile.
fn sony_photo() -> Metadata {
    use crate::optics::{LensCorrection, Radial};
    let ca = LensCorrection {
        source: LensCorrection::SONY_BUILTIN.into(),
        default_on: true,
        distortion: Radial::new(vec![0., 1.], vec![1., 1.02]),
        ..Default::default()
    };
    Metadata {
        make: "Sony".into(),
        model: "ILCE-7M3".into(),
        lens_model: "FE 55mm F1.8 ZA".into(),
        lens_stand_in: Some(LensCorrection {
            vignetting: Radial::new(vec![0., 1.], vec![1., 1.8]),
            ..ca.clone()
        }),
        ..lens_photo(ca)
    }
}

/// The switch for the file's own lens correction, as a click reaches it: shown for
/// a correction the file always applies and turning it off and on again; not shown
/// for one that follows Enable Profile Corrections; disabled while a stand-in renders
/// it anyway (#1289).
#[test]
fn the_files_lens_correction_switch_turns_it_off_and_on() {
    use crate::model::recipe::{ProfileCorrections, Recipe};
    use crate::optics::{LensCorrection, Radial};
    use egui_kittest::kittest::Queryable;
    const LABEL: &str = "Lens correction stored in the file";
    let harness = |m: Metadata, profile: bool| {
        let mut recipe = Recipe::for_metadata(&m);
        if profile {
            recipe.set_profile_corrections(&m, ProfileCorrections::On);
        }
        let mut step = crate::app::develop::step_name::StepName::default();
        let mut view = crate::app::develop::state::ViewState::default();
        let lensfun = super::lensfun::View {
            db: None,
            running: None,
            progress: None,
            failure: None,
            suggest: false,
        };
        egui_kittest::Harness::builder()
            .with_size(Vec2::new(360., 720.))
            .build_ui_state(
                move |ui, r: &mut Recipe| {
                    let palette = crate::app::ui::theme::palette(ui.ctx());
                    super::panels::lens_corrections::show(
                        ui,
                        &mut step,
                        r,
                        &mut view,
                        Some(&m),
                        &lensfun,
                        &palette,
                    );
                },
                recipe,
            )
    };
    let warp = |default_on| LensCorrection {
        source: LensCorrection::DNG_OPCODES.into(),
        default_on,
        distortion: Radial::new(vec![0., 1.], vec![1., 1.02]),
        ..Default::default()
    };
    let mut dng = harness(lens_photo(warp(true)), false);
    dng.run();
    assert!(dng.state().lens_file_correction);
    dng.get_by_label(LABEL).click();
    dng.run();
    assert!(!dng.state().lens_file_correction);
    dng.get_by_label(LABEL).click();
    dng.run();
    assert!(dng.state().lens_file_correction);
    let mut optional = harness(lens_photo(warp(false)), true);
    optional.run();
    assert!(optional.query_by_label(LABEL).is_none());
    let mut sony = harness(sony_photo(), true);
    sony.run();
    sony.get_by_label(LABEL).click();
    sony.run();
    assert!(
        sony.state().lens_file_correction,
        "disabled while the stand-in renders"
    );
}

/// The point curve's right-click menu, as Lightroom's: a curve copied from one
/// channel pastes into another as one named step, and Reset All Channels puts
/// every channel back to linear.
#[test]
fn the_point_curve_menu_copies_pastes_and_resets_channels() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut view = crate::app::develop::state::ViewState {
        parametric_curve: false,
        ..Default::default()
    };
    let mut recipe = crate::model::recipe::Recipe::default();
    recipe.curve.points = vec![[0., 0.], [0.5, 0.7], [1., 1.]];
    let mut step = crate::app::develop::step_name::StepName::default();
    let frame = |recipe: &mut crate::model::recipe::Recipe,
                 view: &mut crate::app::develop::state::ViewState,
                 step: &mut crate::app::develop::step_name::StepName,
                 events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 1200.))),
                events,
                ..Default::default()
            },
            |ui| {
                super::panels::tone_curve::show(
                    ui,
                    step,
                    recipe,
                    view,
                    || [[0; 256]; 3],
                    None,
                    &[],
                );
            },
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.expect("on")
    };
    let node = |tree: &egui::accesskit::TreeUpdate, label: &str| {
        tree.nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.label() == Some(label))
            .cloned()
            .unwrap_or_else(|| panic!("no {label}"))
    };
    let right_click = |at: Pos2| {
        [true, false].map(|pressed| {
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        })
    };
    // Right-clicks the well's empty top-left corner and picks `item`.
    let choose = |recipe: &mut _, view: &mut _, step: &mut _, item: &str| {
        let tree = frame(recipe, view, step, vec![]);
        let well = node(&tree, "Point curve").bounds().expect("placed");
        let corner = Pos2::new(well.x0 as f32 + 20., well.y0 as f32 + 20.);
        for events in right_click(corner) {
            frame(recipe, view, step, events);
        }
        let menu = frame(recipe, view, step, vec![]);
        for events in press_and_release(centre(&node(&menu, item))) {
            frame(recipe, view, step, events);
        }
        frame(recipe, view, step, vec![]);
    };
    let points = recipe.curve.points.clone();
    choose(&mut recipe, &mut view, &mut step, "Copy RGB Curve");
    assert_eq!(recipe.curve.points, points, "copying changes nothing");
    assert!(step.given().is_none());
    view.selected_curve = 1;
    choose(&mut recipe, &mut view, &mut step, "Paste RGB Curve");
    assert_eq!(recipe.effects.channels[0], recipe.curve);
    assert_eq!(
        step.given(),
        Some(("Point Curve".into(), "Paste RGB into Red".into()))
    );
    choose(&mut recipe, &mut view, &mut step, "Reset Red Channel");
    assert_eq!(recipe.effects.channels[0], Default::default());
    assert_eq!(recipe.curve.points, points, "only the channel shown resets");
    choose(&mut recipe, &mut view, &mut step, "Reset All Channels");
    assert_eq!(recipe.curve, crate::color::curve::ToneCurve::default());
    assert_eq!(
        step.given(),
        Some(("Point Curve".into(), "Reset All Channels".into()))
    );
}

/// Pasting a curve that already matches the channel records no History step and
/// never leaks its name onto the next unnamed edit.
#[test]
fn pasting_the_same_curve_leaves_no_history_step_and_does_not_name_the_next_edit() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.view.parametric_curve = false;
    e.document.edit.setup_mut().curve.points = vec![[0., 0.], [0.5, 0.7], [1., 1.]];
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 1200.))),
                events,
                ..Default::default()
            },
            |ui| {
                let edit = e.begin_edit_frame();
                let (r, _) = e.document.recipe_and_colors();
                super::panels::tone_curve::show(
                    ui,
                    &mut e.step_name,
                    r,
                    &mut e.view,
                    || [[0; 256]; 3],
                    None,
                    &[],
                );
                e.finish_edit_frame(
                    edit,
                    crate::app::develop::editing::frame_input_from_ctx(ui.ctx()),
                );
            },
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.expect("on")
    };
    let node = |tree: &egui::accesskit::TreeUpdate, label: &str| {
        tree.nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.label() == Some(label))
            .cloned()
            .unwrap_or_else(|| panic!("no {label}"))
    };
    let right_click = |at: Pos2| {
        [true, false].map(|pressed| {
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        })
    };
    let choose = |e: &mut Editor, item: &str| {
        let tree = frame(e, vec![]);
        let well = node(&tree, "Point curve").bounds().expect("placed");
        let corner = Pos2::new(well.x0 as f32 + 20., well.y0 as f32 + 20.);
        for events in right_click(corner) {
            frame(e, events);
        }
        let menu = frame(e, vec![]);
        for events in press_and_release(centre(&node(&menu, item))) {
            frame(e, events);
        }
        frame(e, vec![]);
    };
    choose(&mut e, "Copy RGB Curve");
    // Pasting RGB back onto RGB changes nothing: no History step, no leaked name.
    choose(&mut e, "Paste RGB Curve");
    assert_eq!(e.document.edit.history().steps().1, 0);
    // The next unnamed edit keeps its own name rather than "Point Curve".
    let edit = e.begin_edit_frame();
    e.document.edit.recipe_mut().exposure = 0.5;
    e.finish_edit_frame(
        edit,
        crate::app::develop::editing::frame_input_from_ctx(&ctx),
    );
    let (steps, applied) = e.document.edit.history().steps();
    assert_eq!(applied, 1);
    assert_ne!(
        steps[0].name, "Point Curve",
        "no-op paste leaked its step name: {:?}",
        steps[0]
    );
}

/// Clicking an uncovered spot in the curve well to dismiss an open curve menu
/// only closes the menu and does not insert a curve point.
#[test]
fn clicking_the_curve_well_to_dismiss_its_menu_does_not_add_a_point() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut view = crate::app::develop::state::ViewState {
        parametric_curve: false,
        ..Default::default()
    };
    let mut recipe = crate::model::recipe::Recipe::default();
    let mut step = crate::app::develop::step_name::StepName::default();
    let mut frame = |recipe: &mut crate::model::recipe::Recipe, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 1200.))),
                events,
                ..Default::default()
            },
            |ui| {
                super::panels::tone_curve::show(
                    ui,
                    &mut step,
                    recipe,
                    &mut view,
                    || [[0; 256]; 3],
                    None,
                    &[],
                );
            },
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.expect("on")
    };
    let tree = frame(&mut recipe, vec![]);
    let well = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Point curve"))
        .and_then(|(_, n)| n.bounds())
        .expect("the well");
    // Open the menu near the well's top-left corner.
    let corner = Pos2::new(well.x0 as f32 + 20., well.y0 as f32 + 20.);
    for pressed in [true, false] {
        frame(
            &mut recipe,
            vec![
                egui::Event::PointerMoved(corner),
                egui::Event::PointerButton {
                    pos: corner,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    let menu = frame(&mut recipe, vec![]);
    assert!(
        menu.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Reset All Channels")),
        "menu opened"
    );
    // Left-click the bottom-right corner of the well, outside the menu popup.
    let outside_menu = Pos2::new(well.x1 as f32 - 30., well.y1 as f32 - 30.);
    for events in press_and_release(outside_menu) {
        frame(&mut recipe, events);
    }
    let after = frame(&mut recipe, vec![]);
    assert_eq!(
        recipe.curve.points.len(),
        2,
        "dismissing the menu must not add a point: {:?}",
        recipe.curve.points
    );
    assert!(
        !after
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Reset All Channels")),
        "menu closed"
    );
}

/// Right-clicking a point still removes it, without opening the menu.
#[test]
fn right_clicking_a_point_curve_point_removes_it_without_the_menu() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut view = crate::app::develop::state::ViewState {
        parametric_curve: false,
        ..Default::default()
    };
    let mut recipe = crate::model::recipe::Recipe::default();
    recipe.curve.points = vec![[0., 0.], [0.5, 0.7], [1., 1.]];
    let mut step = crate::app::develop::step_name::StepName::default();
    let mut frame = |recipe: &mut crate::model::recipe::Recipe, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 1200.))),
                events,
                ..Default::default()
            },
            |ui| {
                super::panels::tone_curve::show(
                    ui,
                    &mut step,
                    recipe,
                    &mut view,
                    || [[0; 256]; 3],
                    None,
                    &[],
                );
            },
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.expect("on")
    };
    let tree = frame(&mut recipe, vec![]);
    let well = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Point curve"))
        .and_then(|(_, n)| n.bounds())
        .expect("the well");
    // The well is square, with the curve 5 points in from its edges.
    let inner = (well.x1 - well.x0) as f32 - 10.;
    let point = Pos2::new(
        well.x0 as f32 + 5. + 0.5 * inner,
        well.y1 as f32 - 5. - 0.7 * inner,
    );
    for pressed in [true, false] {
        frame(
            &mut recipe,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    let menu = frame(&mut recipe, vec![]);
    assert_eq!(recipe.curve.points.len(), 2);
    assert!(
        !menu
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Reset All Channels")),
        "no menu"
    );
}

/// The Point curve with a point selected, and its right-click menu with a Red
/// curve copied, for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_point_curve_and_its_menu() {
    use crate::app::ui::widgets::{CurveMenu, curve_menu_items};
    crate::app::ui::shots::shot(
        "point-curve",
        Vec2::new(320., 560.),
        |e, _| {
            e.view.parametric_curve = false;
            e.view.selected_curve = 2;
        },
        |e, ctx| {
            let mut recipe = crate::model::recipe::Recipe::default();
            recipe.effects.channels[1].points = vec![[0., 0.], [0.3, 0.22], [0.7, 0.8], [1., 1.]];
            crate::app::ui::shots::panel(ctx, 300., |ui| {
                super::panels::tone_curve::show(
                    ui,
                    &mut Default::default(),
                    &mut recipe,
                    &mut e.view,
                    || [[0; 256]; 3],
                    None,
                    &[],
                );
            });
        },
    );
    for (name, menu) in [
        (
            "point-curve-menu",
            CurveMenu {
                any_changed: true,
                copied: Some(1),
            },
        ),
        ("point-curve-menu-nothing-copied", CurveMenu::default()),
    ] {
        crate::app::ui::shots::shot(
            name,
            Vec2::new(220., 150.),
            |_, _| {},
            |_, ctx| {
                egui::Area::new(egui::Id::new("menu"))
                    .fixed_pos(Pos2::new(10., 10.))
                    .show(ctx, |ui| {
                        egui::Frame::menu(ui.style()).show(ui, |ui| {
                            ui.set_width(180.);
                            curve_menu_items(ui, 2, menu.any_changed, menu);
                        });
                    });
            },
        );
    }
}

/// The HDR histogram, laid out as Lightroom Classic 15.6's: SDR over half its width,
/// then four stops above white whatever the HDR limit. With the limit at 8 and light
/// past four stops, it piles at the right end and the highlight triangle lights; at
/// a limit of 2.3 the light is flattened there and the triangle stays unlit. With
/// the clipping warning on, the HDR section is tinted yellow up to the display's
/// headroom and red from it to the limit, as Lightroom's; without it, only what the
/// display can't show is dimmed; with Visualize HDR, each stop's color at the foot.
#[test]
fn shots_of_the_hdr_histogram() {
    for (name, exposure, limit, headroom, warned, visualize) in [
        (
            "hdr-histogram-light-past-four-stops",
            5.,
            8.,
            4.,
            true,
            false,
        ),
        ("hdr-histogram-limit-2-3", 5., 2.3, 4., true, false),
        (
            "hdr-histogram-warning-one-stop-headroom",
            1.5,
            2.3,
            2.,
            true,
            false,
        ),
        (
            "hdr-histogram-no-warning-one-stop-headroom",
            1.5,
            2.3,
            2.,
            false,
            false,
        ),
        (
            "hdr-histogram-warning-sdr-display",
            1.5,
            2.3,
            1.,
            true,
            false,
        ),
        ("hdr-histogram-visualize", 1.5, 8., 2., false, true),
    ] {
        crate::app::ui::shots::shot(
            name,
            Vec2::new(300., 140.),
            |e, ctx| {
                *e = crate::app::testing::editor_with_blue_photo(ctx, Default::default(), true).0;
                e.view.hdr_display = crate::app::shell::display::HdrDisplay {
                    headroom,
                    potential: 16.,
                    float_surface: true,
                    ..Default::default()
                };
                let r = e.document.edit.setup_mut();
                r.hdr.enabled = true;
                r.hdr.limit = limit;
                r.exposure = exposure;
                if warned {
                    e.view.toggle_clipping_both();
                }
                e.view.visualize_hdr = visualize;
                // Measured once, before the frames are drawn.
                let _ = e.histogram_source();
                e.hdr_histogram.wait_for_result();
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 280., |ui| {
                    let edit = e.begin_edit_frame();
                    e.histogram_ui(ui);
                    e.finish_edit_frame(
                        edit,
                        crate::app::develop::editing::frame_input_from_ctx(ui.ctx()),
                    );
                });
            },
        );
    }
}

/// Hovering the highlight triangle shows the clipping warning, so the HDR histogram
/// tints its section in the same frame, as it does with the warning toggled on, and
/// drops Visualize HDR's stops from its foot, as the photo shows the warning alone.
#[test]
fn hovering_the_highlight_triangle_tints_the_hdr_histogram() {
    let ctx = egui::Context::default();
    let mut e = crate::app::testing::editor_with_blue_photo(&ctx, Default::default(), true).0;
    e.view.hdr_display = crate::app::shell::display::HdrDisplay {
        headroom: 2.,
        potential: 16.,
        float_surface: true,
        ..Default::default()
    };
    let r = e.document.edit.setup_mut();
    r.hdr.enabled = true;
    r.exposure = 1.5;
    e.view.visualize_hdr = true;
    let _ = e.histogram_source();
    e.hdr_histogram.wait_for_result();
    let within = super::tinted(super::WITHIN_HEADROOM);
    let [r, g, b] = crate::rendered::HDR_STOP_COLORS[0];
    let first_stop = egui::Color32::from_rgb(r, g, b);
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(280., 200.));
    let enabled = std::cell::Cell::new(true);
    let tinted = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut hit = Rect::NOTHING;
        let mut faded = 1.;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                let edit = e.begin_develop_frame();
                // Where the histogram lays itself out: the full width, 96 points high.
                let rect =
                    Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), 96.));
                hit = super::ClipTriangle::new(rect, super::ClipSide::Highlights).hit;
                faded = ui.visuals().disabled_alpha();
                // As Before alone and a busy activity show the histogram: disabled.
                ui.add_enabled_ui(enabled.get(), |ui| e.histogram_ui(ui));
                e.finish_edit_frame(
                    edit,
                    crate::app::develop::editing::frame_input_from_ctx(ui.ctx()),
                );
            },
        );
        output.textures_delta.clear();
        // A disabled histogram paints faded, as egui fades a disabled Ui.
        let filled = |fill: egui::Color32| {
            output.shapes.iter().any(|s| {
                matches!(&s.shape, egui::Shape::Rect(r)
                    if r.fill == fill || r.fill == fill.gamma_multiply(faded))
            })
        };
        (filled(within), filled(first_stop), hit)
    };
    let (tint, stops, hit) = tinted(&mut e, vec![]);
    assert!(!tint && stops, "Visualize HDR's stops, no tint");
    // A drag begun on the histogram and carried over the triangle doesn't hover it:
    // the photo keeps Visualize HDR, and so does the histogram.
    let button = |pressed: bool, at: Pos2| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let inside = hit.center() - Vec2::new(120., -30.);
    tinted(
        &mut e,
        vec![egui::Event::PointerMoved(inside), button(true, inside)],
    );
    for _ in 0..2 {
        let (tint, stops, _) = tinted(&mut e, vec![egui::Event::PointerMoved(hit.center())]);
        assert!(!tint && stops, "dragged over, not hovered");
        assert!(
            !e.view.clipping.overlay().any(),
            "the photo shows no warning"
        );
    }
    tinted(
        &mut e,
        vec![button(false, hit.center()), egui::Event::PointerGone],
    );
    for _ in 0..2 {
        let (tint, stops, _) = tinted(&mut e, vec![egui::Event::PointerMoved(hit.center())]);
        assert!(tint, "the hovered triangle's warning tints the histogram");
        assert!(!stops, "and takes Visualize HDR's place");
    }
    // The histogram disabled under the resting pointer (Before alone, say): from its
    // first frame, the triangle isn't hovered, and the photo shows Visualize HDR.
    enabled.set(false);
    for _ in 0..2 {
        let (tint, stops, _) = tinted(&mut e, vec![egui::Event::PointerMoved(hit.center())]);
        assert!(!tint && stops, "a disabled triangle isn't hovered");
    }
}

/// Right-clicking the histogram opens its menu, whose Show Vectorscope shows
/// the vectorscope, though the histogram's tone drag lies over the same area.
#[test]
fn right_clicking_the_histogram_offers_the_vectorscope() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 600.))),
                events,
                ..Default::default()
            },
            |ui| {
                let edit = e.begin_edit_frame();
                e.histogram_ui(ui);
                e.finish_edit_frame(
                    edit,
                    crate::app::develop::editing::frame_input_from_ctx(ui.ctx()),
                );
            },
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.expect("on")
    };
    let middle = Pos2::new(200., 48.);
    frame(&mut e, vec![]);
    for pressed in [true, false] {
        frame(
            &mut e,
            vec![
                egui::Event::PointerMoved(middle),
                egui::Event::PointerButton {
                    pos: middle,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    let menu = frame(&mut e, vec![]);
    let item = menu
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.label() == Some("Show Vectorscope"))
        .expect("the histogram's menu is open");
    for events in press_and_release(centre(item)) {
        frame(&mut e, events);
    }
    assert!(e.view.vectorscope.shown);
    assert_eq!(e.document.edit.history().steps().1, 0, "no tone drag");
}

/// Show Histogram in the histogram's menu hides it. With the vectorscope hidden
/// too, an empty band is left whose menu shows the vectorscope again; with the
/// vectorscope alone, its own menu shows the histogram again. A right-click on
/// the card's padding, which no scope takes, offers the same items. The scope
/// card is drawn as the right panel draws it.
#[test]
fn the_histogram_hides_from_its_menu_and_returns_from_the_vectorscopes() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    // Each frame's tree, and the area the card took.
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut card = Rect::NOTHING;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 600.))),
                events,
                ..Default::default()
            },
            |ui| {
                let edit = e.begin_edit_frame();
                e.scope_cards(ui, true);
                card = ui.min_rect();
                e.finish_edit_frame(
                    edit,
                    crate::app::develop::editing::frame_input_from_ctx(ui.ctx()),
                );
            },
        );
        output.textures_delta.clear();
        (output.platform_output.accesskit_update.expect("on"), card)
    };
    // Right-clicks `at` and picks `item`.
    let choose = |e: &mut Editor, at: Pos2, item: &str| {
        for pressed in [true, false] {
            frame(
                e,
                vec![
                    egui::Event::PointerMoved(at),
                    egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        let (menu, _) = frame(e, vec![]);
        let node = menu
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.label() == Some(item))
            .unwrap_or_else(|| panic!("no {item} in the menu"))
            .clone();
        for events in press_and_release(centre(&node)) {
            frame(e, events);
        }
        frame(e, vec![]);
    };
    let (_, with_histogram) = frame(&mut e, vec![]);
    assert!(with_histogram.height() > 96.);
    // The card's bottom padding, under the histogram's text line.
    let padding = Pos2::new(with_histogram.center().x, with_histogram.bottom() - 3.);
    choose(&mut e, padding, "Show Vectorscope");
    assert!(e.view.vectorscope.shown);
    e.toggle_vectorscope();
    frame(&mut e, vec![]);
    choose(&mut e, with_histogram.center(), "Show Histogram");
    assert!(!e.view.histogram_shown);
    let (tree, band) = frame(&mut e, vec![]);
    assert!(band.height() < 40., "only a band: {band:?}");
    let band = tree
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.label() == Some("Hidden scopes"))
        .expect("the band");
    // A left-click there does nothing.
    for events in press_and_release(centre(band)) {
        frame(&mut e, events);
    }
    assert!(!e.view.vectorscope.shown && !e.view.histogram_shown);
    choose(&mut e, centre(band), "Show Vectorscope");
    assert!(e.view.vectorscope.shown && !e.view.histogram_shown);

    let (_, scope_alone) = frame(&mut e, vec![]);
    assert!(scope_alone.height() > 100.);
    choose(&mut e, scope_alone.center(), "Show Histogram");
    assert!(e.view.histogram_shown && e.view.vectorscope.shown);
    let (_, both) = frame(&mut e, vec![]);
    assert!(both.height() > scope_alone.height() + 96.);
}
