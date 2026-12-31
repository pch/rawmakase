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
                    e.ensure_aspect_read();
                    rect = ui.scope(|ui| e.tool_drawer(ui)).response.rect;
                    e.reconcile_view();
                },
            );
            output.textures_delta.clear();
        }
        rect
    };
    let plain = size(&mut e, 320.);
    e.view.ruler = crate::app::develop::tools::crop_tool::Ruler::Armed;
    let _ = e.core.document.straighten.start();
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
    editor.core.document.reset(None);
    let (generation, _) = editor.core.document.start_load();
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
        editor.core.tx.send(event).unwrap();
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
    controls_frame(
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
    // Let the closed Profile popup leave egui's previous-frame hit layer before
    // clicking the WB drop-down directly underneath it.
    controls_frame(&ctx, &mut editor, vec![]);
    let closed = controls_frame(&ctx, &mut editor, vec![]);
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
        e.core
            .document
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
                infrared: Default::default(),
            }));
        e.core.document.edit.setup_mut().crop = crop;
        e.view.toggle(crate::app::develop::state::Tool::Crop);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 800.))),
                ..Default::default()
            },
            |ui| {
                e.ensure_aspect_read();
                e.tool_drawer(ui);
                e.reconcile_view();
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
    e.core
        .document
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
            infrared: Default::default(),
        }));
    e.core.document.edit.setup_mut().crop = [0., 0., 0.75, 1.];
    e.view.toggle(crate::app::develop::state::Tool::Crop);
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 800.))),
                events,
                ..Default::default()
            },
            |ui| {
                e.ensure_aspect_read();
                e.tool_drawer(ui);
                e.reconcile_view();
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
                e.ensure_aspect_read();
                e.tool_drawer(ui);
                e.reconcile_view();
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
                            || super::panels::tone_curve::CurveBackdrop {
                                top: 1.,
                                histogram: [[0; 256]; 3],
                                hover_rgb: None,
                            },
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
                e.ensure_aspect_read();
                e.tool_drawer(ui);
                e.reconcile_view();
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
        matched: None,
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
    lens_corrections_shot("lens-corrections-sony-on", sony.clone(), true, true);
    // An imported Adobe profile without chromatic models keeps Sony's lateral CA,
    // so the switch stays live and the note says what the profile keeps.
    let ca = Radial::new(vec![0., 1.], vec![1., 1.0004]).unwrap();
    let mut sony_lcp = Metadata {
        lens: Some(LensCorrection {
            source: LensCorrection::SONY_BUILTIN.into(),
            default_on: true,
            chromatic: Some([ca.clone(), ca]),
            ..Default::default()
        }),
        focal: 35.,
        aperture: 2.,
        ..sony
    };
    let lcp = crate::lens::lcp::test_profile(
        "SONY",
        &sony_lcp.lens_model,
        "Adobe (Sony FE 55mm F1.8 ZA)",
        -0.05,
        -0.5,
    );
    sony_lcp.lens_profiles =
        crate::lens::lcp::Library::from_texts([("sony.lcp", lcp.as_str())]).for_photo(&sony_lcp);
    lens_corrections_shot(
        "lens-corrections-sony-profile-on",
        sony_lcp.clone(),
        true,
        true,
    );
    lens_corrections_shot(
        "lens-corrections-sony-profile-file-off",
        sony_lcp,
        true,
        false,
    );
    // A merged panorama DNG whose embedded XMP sets
    // `aux:DistortionCorrectionAlreadyApplied="True"` (#1391): the note says
    // profile distortion is skipped, and the profile Distortion amount slider
    // is disabled while Vignetting and manual Distortion stay enabled.
    let mut pano = Metadata {
        make: "SONY".into(),
        model: "ILCE-7M3".into(),
        lens_model: "FE 55mm F1.8 ZA".into(),
        focal: 35.,
        aperture: 2.,
        width: 12000,
        height: 4000,
        distortion_correction_already_applied: true,
        ..Default::default()
    };
    lens_corrections_shot("lens-corrections-pano-off", pano.clone(), false, true);
    lens_corrections_shot("lens-corrections-pano-on-no-lcp", pano.clone(), true, true);
    pano.lens_profiles =
        crate::lens::lcp::Library::from_texts([("sony.lcp", lcp.as_str())]).for_photo(&pano);
    lens_corrections_shot("lens-corrections-pano-on-lcp", pano, true, true);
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
            matched: None,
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

/// On a DNG with `aux:DistortionCorrectionAlreadyApplied="True"` and Enable
/// Profile Corrections on, the Profile › Amount › Distortion slider is disabled
/// while Profile › Vignetting and manual Distortion stay enabled (#1391).
#[test]
fn profile_distortion_slider_is_disabled_when_already_applied() {
    use crate::model::recipe::{ProfileCorrections, Recipe};
    use egui_kittest::kittest::{NodeT, Queryable};

    let mut pano = Metadata {
        make: "SONY".into(),
        model: "ILCE-7M3".into(),
        lens_model: "FE 55mm F1.8 ZA".into(),
        focal: 35.,
        aperture: 2.,
        width: 12000,
        height: 4000,
        distortion_correction_already_applied: true,
        ..Default::default()
    };
    let lcp = crate::lens::lcp::test_profile(
        "SONY",
        "FE 55mm F1.8 ZA",
        "Adobe (Sony FE 55mm F1.8 ZA)",
        -0.05,
        -0.5,
    );
    pano.lens_profiles =
        crate::lens::lcp::Library::from_texts([("sony.lcp", lcp.as_str())]).for_photo(&pano);
    let mut recipe = Recipe::for_metadata(&pano);
    recipe.set_profile_corrections(&pano, ProfileCorrections::On);
    let mut step = crate::app::develop::step_name::StepName::default();
    let mut view = crate::app::develop::state::ViewState::default();
    let lensfun = super::lensfun::View {
        db: None,
        matched: None,
        running: None,
        progress: None,
        failure: None,
        suggest: false,
    };
    let mut harness = egui_kittest::Harness::builder()
        .with_size(Vec2::new(360., 760.))
        .build_ui_state(
            move |ui, r: &mut Recipe| {
                let palette = crate::app::ui::theme::palette(ui.ctx());
                super::panels::lens_corrections::show(
                    ui,
                    &mut step,
                    r,
                    &mut view,
                    Some(&pano),
                    &lensfun,
                    &palette,
                );
            },
            recipe,
        );
    harness.run();

    let sliders: Vec<_> = harness
        .query_all_by_role(egui::accesskit::Role::SpinButton)
        .collect();
    let find_slider = |label: &str| {
        sliders
            .iter()
            .find(|n| n.accesskit_node().label().as_deref() == Some(label))
            .unwrap_or_else(|| panic!("missing slider {label}"))
            .accesskit_node()
    };
    assert!(
        find_slider("Distortion").is_disabled(),
        "profile Distortion slider must be disabled"
    );
    assert!(
        !find_slider("Vignetting").is_disabled(),
        "profile Vignetting slider must remain enabled"
    );
    assert!(
        harness
            .query_by_label(
                "Distortion correction is already applied to this file, so profile distortion is skipped."
            )
            .is_some()
    );
    // Switch to the Manual tab and verify manual Distortion ("Amount") stays enabled.
    harness.get_by_label("Manual").click();
    harness.run();
    let manual_sliders: Vec<_> = harness
        .query_all_by_role(egui::accesskit::Role::SpinButton)
        .collect();
    let manual_distortion = manual_sliders
        .iter()
        .find(|n| n.accesskit_node().label().as_deref() == Some("Amount"))
        .expect("missing manual Distortion slider Amount")
        .accesskit_node();
    assert!(
        !manual_distortion.is_disabled(),
        "manual Distortion slider must remain enabled"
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
                    || super::panels::tone_curve::CurveBackdrop {
                        top: 1.,
                        histogram: [[0; 256]; 3],
                        hover_rgb: None,
                    },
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
    e.core.document.edit.setup_mut().curve.points = vec![[0., 0.], [0.5, 0.7], [1., 1.]];
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 1200.))),
                events,
                ..Default::default()
            },
            |ui| {
                let mut draft = e.begin_draft();
                let mut step = crate::app::develop::step_name::StepName::default();
                super::panels::tone_curve::show(
                    ui,
                    &mut step,
                    &mut draft,
                    &mut e.view,
                    || super::panels::tone_curve::CurveBackdrop {
                        top: 1.,
                        histogram: [[0; 256]; 3],
                        hover_rgb: None,
                    },
                    None,
                    &[],
                );
                let primary_down = ui.input(|i| i.pointer.primary_down());
                let drag_cancelled = crate::app::ui::widgets::slider_drag_cancelled(ui.ctx());
                e.commit_pointer_draft(
                    crate::app::develop::gestures::id::INSPECTOR,
                    primary_down,
                    drag_cancelled,
                    step.take(),
                    draft,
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
    assert_eq!(e.core.document.edit.history().steps().1, 0);
    // The next unnamed edit keeps its own name rather than "Point Curve".
    e.change_edit(None, |r| r.exposure = 0.5);
    let (steps, applied) = e.core.document.edit.history().steps();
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
                    || super::panels::tone_curve::CurveBackdrop {
                        top: 1.,
                        histogram: [[0; 256]; 3],
                        hover_rgb: None,
                    },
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
                    || super::panels::tone_curve::CurveBackdrop {
                        top: 1.,
                        histogram: [[0; 256]; 3],
                        hover_rgb: None,
                    },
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
                    || super::panels::tone_curve::CurveBackdrop {
                        top: 1.,
                        histogram: [[0; 256]; 3],
                        hover_rgb: None,
                    },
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

/// The curves of an HDR edit, whose axes go four stops above white, with a pixel above it
/// under the pointer; and with HDR off, where the same curve is cut at white and its point
/// above that lies at the top edge.
#[test]
fn shots_of_curves_above_white() {
    use crate::app::develop::state::Tool;
    use crate::develop::targeted::Target;
    for (name, hdr, parametric, channel) in [
        ("hdr-point-curve", true, false, 0),
        ("hdr-point-curve-red", true, false, 1),
        ("hdr-parametric-curve", true, true, 0),
        ("hdr-point-curve-hdr-off", false, false, 0),
    ] {
        crate::app::ui::shots::shot(
            name,
            Vec2::new(320., 560.),
            move |e, _| {
                e.view.parametric_curve = parametric;
                e.view.selected_curve = channel;
                e.view.set_tool(Tool::Targeted(Target::ToneCurve));
            },
            move |e, ctx| {
                let mut recipe = crate::model::recipe::Recipe::default();
                recipe.hdr.enabled = hdr;
                recipe.curve.points = [[0, 0], [110, 96], [209, 262], [500, 440]]
                    .map(|p| p.map(|v: i32| v as f32 / 255.))
                    .to_vec();
                recipe.effects.channels[0].points = vec![[0., 0.], [1., 0.93], [1.9, 1.7]];
                recipe.effects.parametric = [0., 0.2, -0.35, 0.];
                let top = recipe.curve_top(&Default::default());
                crate::app::ui::shots::panel(ctx, 300., |ui| {
                    super::panels::tone_curve::show(
                        ui,
                        &mut Default::default(),
                        &mut recipe,
                        &mut e.view,
                        || super::panels::tone_curve::CurveBackdrop {
                            top,
                            // Mostly midtones, and a sky above white.
                            histogram: std::array::from_fn(|c| {
                                std::array::from_fn(|i| {
                                    let x = i as f32 / 255. * top - 0.03 * c as f32;
                                    let hill = |at: f32| (-((x - at) / 0.17).powi(2)).exp();
                                    (1000. * (hill(0.45) + 0.4 * hill(1.3))) as u32
                                })
                            }),
                            hover_rgb: Some([1.35_f32.min(top); 3]),
                        },
                        None,
                        &[],
                    );
                });
            },
        );
    }
}

#[test]
fn shots_of_tone_curve_hover_indicator() {
    use crate::app::develop::state::Tool;
    use crate::app::develop::tools::targeted_tool::CurveGrab;
    use crate::develop::targeted::Target;
    use crate::develop::targeted::{CurveMode, TargetAction, TargetWeights};
    // Dragging in the Lights while the pointer is over a dark pixel.
    let lights = CurveGrab {
        mode: CurveMode::Parametric,
        input: 0.62,
        action: TargetAction::Sliders(TargetWeights {
            target: Target::ToneCurve,
            shares: [0., 0., 1., 0., 0., 0., 0., 0.],
        }),
    };
    for (name, parametric, channel, hover_rgb, grab) in [
        ("tone-curve-hover-rgb", false, 0, [0.42, 0.42, 0.42], None),
        ("tone-curve-hover-green", false, 2, [0.3, 0.55, 0.25], None),
        (
            "tone-curve-hover-parametric",
            true,
            0,
            [0.62, 0.62, 0.62],
            None,
        ),
        (
            "tone-curve-drag-parametric",
            true,
            0,
            [0.2, 0.2, 0.2],
            Some(lights),
        ),
    ] {
        crate::app::ui::shots::shot(
            name,
            Vec2::new(320., 560.),
            move |e, _| {
                e.view.parametric_curve = parametric;
                e.view.selected_curve = channel;
                e.view.set_tool(Tool::Targeted(Target::ToneCurve));
            },
            move |e, ctx| {
                let mut recipe = crate::model::recipe::Recipe::default();
                recipe.curve.points = vec![[0., 0.], [0.3, 0.22], [0.7, 0.8], [1., 1.]];
                recipe.effects.channels[1].points =
                    vec![[0., 0.], [0.35, 0.25], [0.7, 0.82], [1., 1.]];
                recipe.effects.parametric = [0., -0.2, 0.35, 0.];
                crate::app::ui::shots::panel(ctx, 300., |ui| {
                    super::panels::tone_curve::show(
                        ui,
                        &mut Default::default(),
                        &mut recipe,
                        &mut e.view,
                        || super::panels::tone_curve::CurveBackdrop {
                            top: 1.,
                            histogram: [[0; 256]; 3],
                            hover_rgb: Some(hover_rgb),
                        },
                        grab,
                        &[],
                    );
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
                let r = e.core.document.edit.setup_mut();
                r.hdr.enabled = true;
                r.hdr.limit = limit;
                r.exposure = exposure;
                if warned {
                    e.view.toggle_clipping_both();
                }
                e.view.visualize_hdr = visualize;
                // Measured once, before the frames are drawn.
                let _ = e.histogram_source();
                e.core.hdr_histogram.wait_for_result();
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 280., |ui| {
                    e.histogram_ui(ui);
                    e.reconcile_view();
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
    let r = e.core.document.edit.setup_mut();
    r.hdr.enabled = true;
    r.exposure = 1.5;
    e.view.visualize_hdr = true;
    let _ = e.histogram_source();
    e.core.hdr_histogram.wait_for_result();
    let within = super::tinted(super::WITHIN_HEADROOM);
    let [r, g, b] = crate::rendered::HDR_STOP_COLORS[0];
    let first_stop = egui::Color32::from_rgb(r, g, b);
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(280., 200.));
    let enabled = std::cell::Cell::new(true);
    let tinted = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut hit = Rect::NOTHING;
        let mut shadow_hit = Rect::NOTHING;
        let mut faded = 1.;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                // Where the histogram lays itself out: the full width, 96 points high.
                let rect =
                    Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), 96.));
                hit = super::ClipTriangle::new(rect, super::ClipSide::Highlights).hit;
                shadow_hit = super::ClipTriangle::new(rect, super::ClipSide::Shadows).hit;
                faded = ui.visuals().disabled_alpha();
                // As Before alone and a busy activity show the histogram: disabled.
                ui.add_enabled_ui(enabled.get(), |ui| e.histogram_ui(ui));
                e.reconcile_view();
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
        (filled(within), filled(first_stop), hit, shadow_hit)
    };
    let (tint, stops, hit, shadow_hit) = tinted(&mut e, vec![]);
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
        let (tint, stops, _, _) = tinted(&mut e, vec![egui::Event::PointerMoved(hit.center())]);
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
        let (tint, stops, _, _) = tinted(&mut e, vec![egui::Event::PointerMoved(hit.center())]);
        assert!(tint, "the hovered triangle's warning tints the histogram");
        assert!(!stops, "and takes Visualize HDR's place");
    }
    // Leaving the triangle clears the tint and restores Visualize HDR on the first frame.
    let (tint, stops, _, _) = tinted(&mut e, vec![egui::Event::PointerMoved(inside)]);
    assert!(
        !tint && stops,
        "leaving the triangle clears the tint at once"
    );
    assert!(!e.view.clipping.overlay().any(), "and clears the hover");
    // Hovering the shadow triangle hides Visualize HDR's stops without tinting highlights.
    let (tint, stops, _, _) = tinted(&mut e, vec![egui::Event::PointerMoved(shadow_hit.center())]);
    assert!(
        !tint && !stops,
        "shadow hover hides Visualize HDR without highlight tint"
    );
    // Back onto the highlight triangle, then disable the histogram under the resting
    // pointer (Before alone, say): from its first frame, the triangle isn't hovered,
    // and the photo shows Visualize HDR.
    let (tint, stops, _, _) = tinted(&mut e, vec![egui::Event::PointerMoved(hit.center())]);
    assert!(tint && !stops, "hovered again before disabling");
    enabled.set(false);
    for _ in 0..2 {
        let (tint, stops, _, _) = tinted(&mut e, vec![egui::Event::PointerMoved(hit.center())]);
        assert!(!tint && stops, "a disabled triangle isn't hovered");
        assert!(!e.view.clipping.overlay().any(), "disabled clears hover");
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
                e.histogram_ui(ui);
                e.reconcile_view();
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
    assert_eq!(e.core.document.edit.history().steps().1, 0, "no tone drag");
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
                e.scope_cards(ui, true);
                card = ui.min_rect();
                e.reconcile_view();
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

/// Every adjustment section, mode, scope card and tool drawer in Develop's right
/// panel fits at every width from
/// [`crate::app::shell::workspace::ADJUSTMENTS_MIN`] to
/// [`crate::app::shell::workspace::ADJUSTMENTS_DEFAULT`], so dragging the panel
/// never leaves a black gap beside it, including just past a width where a
/// layout switches between one row and two.
#[test]
fn every_right_panel_view_fits_every_panel_width() {
    use crate::app::develop::state::{MixerTab, Tool};
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    use crate::app::ui::widgets::{LabelColumn, SectionGroup, SectionSide};
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use crate::model::point_color::PointColor;
    use crate::model::recipe::Treatment;
    use crate::model::transform::UprightMode;

    let assert_fits = |name: &str,
                       setup: fn(&mut Editor, &egui::Context),
                       draw: fn(&mut Editor, &mut egui::Ui)| {
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        setup(&mut e, &ctx);
        // Each whole point of panel width, less its frame's margins on both
        // sides.
        for panel in ADJUSTMENTS_MIN as u32..=ADJUSTMENTS_DEFAULT as u32 {
            let width = panel as f32 - 2. * 8.;
            let mut used = Rect::NOTHING;
            for _ in 0..3 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 4000.))),
                        ..Default::default()
                    },
                    |ui| {
                        let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                        let column = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 4000.));
                        used = ui
                            .scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                                draw(&mut e, ui);
                            })
                            .response
                            .rect;
                    },
                );
                output.textures_delta.clear();
            }
            assert!(
                used.right() <= width + 0.5,
                "{name} reaches {:.1} pt in a {width:.1} pt column (panel {panel} pt)",
                used.right(),
            );
        }
    };

    fn category_for_section(section: &str) -> crate::model::panels::EditCategory {
        use crate::model::panels::EditCategory;
        match section {
            "Basic" | "Tone Curve" | "Negative" => EditCategory::Basic,
            "Color Mixer" | "B&W" | "Color Grading" | "Calibration" => EditCategory::Color,
            "Detail" => EditCategory::Detail,
            "Lens Corrections" | "Transform" => EditCategory::Optics,
            "Effects" | "Filters" => EditCategory::Effects,
            other => panic!("unknown section {other}"),
        }
    }

    fn close_others_and_open(e: &mut Editor, ui: &egui::Ui, only: &str) {
        use crate::app::ui::widgets::set_section_open;
        e.core.panels.edit_category = category_for_section(only);
        for name in [
            "Basic",
            "Tone Curve",
            "Color Mixer",
            "B&W",
            "Color Grading",
            "Detail",
            "Lens Corrections",
            "Transform",
            "Effects",
            "Calibration",
            "Negative",
        ] {
            set_section_open(ui, name, name == only);
        }
    }

    assert_fits(
        "scopes (hist+vec)",
        |e, _| {
            e.view.histogram_shown = true;
            e.view.vectorscope.shown = true;
        },
        |e, ui| e.scope_cards(ui, true),
    );
    assert_fits(
        "Basic",
        |_, _| {},
        |e, ui| {
            close_others_and_open(e, ui, "Basic");
            e.controls(ui);
        },
    );
    assert_fits(
        "Basic (profiles unavailable)",
        |e, _| {
            e.core.document.metadata = Some(crate::camera_data::Metadata {
                make: "Fujifilm".into(),
                model: "X-T5".into(),
                ..Default::default()
            });
            e.core.adobe_profiles_mut().insert(
                ("Fujifilm".into(), "X-T5".into()),
                vec!["Fujifilm X-T5 Camera Standard.dcp".into()],
            );
            e.core.document.profile_errors = vec!["a profile that would not read".into()];
        },
        |e, ui| {
            close_others_and_open(e, ui, "Basic");
            e.controls(ui);
        },
    );
    assert_fits(
        "Basic (profiles unavailable, no Adobe)",
        |e, _| {
            e.core.document.profile_errors = vec!["a profile that would not read".into(); 12];
        },
        |e, ui| {
            close_others_and_open(e, ui, "Basic");
            e.controls(ui);
        },
    );
    assert_fits(
        "Tone Curve (Parametric)",
        |e, _| e.view.parametric_curve = true,
        |e, ui| {
            close_others_and_open(e, ui, "Tone Curve");
            e.controls(ui);
        },
    );
    assert_fits(
        "Tone Curve (Point)",
        |e, _| e.view.parametric_curve = false,
        |e, ui| {
            close_others_and_open(e, ui, "Tone Curve");
            e.controls(ui);
        },
    );
    assert_fits(
        "Color Mixer (HSL)",
        |e, _| {
            e.view.mixer_tab = MixerTab::Mixer;
            e.view.mixer_color = false;
        },
        |e, ui| {
            close_others_and_open(e, ui, "Color Mixer");
            e.controls(ui);
        },
    );
    assert_fits(
        "Color Mixer (Color)",
        |e, _| {
            e.view.mixer_tab = MixerTab::Mixer;
            e.view.mixer_color = true;
        },
        |e, ui| {
            close_others_and_open(e, ui, "Color Mixer");
            e.controls(ui);
        },
    );
    assert_fits(
        "Color Mixer (PointColor)",
        |e, _| {
            e.view.mixer_tab = MixerTab::PointColor;
            e.core
                .document
                .edit
                .setup_mut()
                .point_colors
                .push(PointColor::sampled([1., 0.5, 0.5]));
            e.view.point_color.selected = Some(0);
        },
        |e, ui| {
            close_others_and_open(e, ui, "Color Mixer");
            e.controls(ui);
        },
    );
    assert_fits(
        "Color Mixer (PointColor empty)",
        |e, _| e.view.mixer_tab = MixerTab::PointColor,
        |e, ui| {
            close_others_and_open(e, ui, "Color Mixer");
            e.controls(ui);
        },
    );
    assert_fits(
        "B&W Mix",
        |e, _| {
            use crate::develop::black_white::TreatmentChoice;
            e.core
                .document
                .edit
                .setup_mut()
                .set_treatment(Treatment::BlackWhite, None);
        },
        |e, ui| {
            close_others_and_open(e, ui, "B&W");
            e.controls(ui);
        },
    );
    assert_fits(
        "Color Grading (3-Way)",
        |_, _| {},
        |e, ui| {
            close_others_and_open(e, ui, "Color Grading");
            e.controls(ui);
        },
    );
    assert_fits(
        "Detail",
        |_, _| {},
        |e, ui| {
            close_others_and_open(e, ui, "Detail");
            e.controls(ui);
        },
    );
    assert_fits(
        "Lens Corrections",
        |_, _| {},
        |e, ui| {
            close_others_and_open(e, ui, "Lens Corrections");
            e.controls(ui);
        },
    );
    assert_fits(
        "Lens Corrections (Manual)",
        |e, _| e.view.lens_manual = true,
        |e, ui| {
            close_others_and_open(e, ui, "Lens Corrections");
            e.controls(ui);
        },
    );
    assert_fits(
        "Transform",
        |_, _| {},
        |e, ui| {
            close_others_and_open(e, ui, "Transform");
            e.controls(ui);
        },
    );
    assert_fits(
        "Transform (Guided)",
        |e, _| {
            e.core.document.edit.setup_mut().upright.mode = UprightMode::Guided;
            e.view.set_tool(Tool::Guided);
        },
        |e, ui| {
            close_others_and_open(e, ui, "Transform");
            e.controls(ui);
        },
    );
    assert_fits(
        "Effects",
        |_, _| {},
        |e, ui| {
            close_others_and_open(e, ui, "Effects");
            e.controls(ui);
        },
    );
    assert_fits(
        "Calibration",
        |_, _| {},
        |e, ui| {
            close_others_and_open(e, ui, "Calibration");
            e.controls(ui);
        },
    );
    assert_fits(
        "Negative",
        |_, _| {},
        |e, ui| {
            close_others_and_open(e, ui, "Negative");
            e.controls(ui);
        },
    );
    assert_fits(
        "Drawer: Crop",
        |e, _| e.view.set_tool(Tool::Crop),
        |e, ui| {
            let _l = LabelColumn::enter(
                ui,
                crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
            );
            e.tool_drawer(ui);
        },
    );
    assert_fits(
        "Drawer: Remove",
        |e, _| e.view.set_tool(Tool::Remove),
        |e, ui| {
            let _l = LabelColumn::enter(
                ui,
                crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
            );
            e.tool_drawer(ui);
        },
    );
    assert_fits(
        "Drawer: Red Eye",
        |e, _| e.view.set_tool(Tool::RedEye),
        |e, ui| {
            let _l = LabelColumn::enter(
                ui,
                crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
            );
            e.tool_drawer(ui);
        },
    );
    assert_fits(
        "Drawer: Mask (empty)",
        |e, _| e.view.set_tool(Tool::Mask),
        |e, ui| {
            let _l = LabelColumn::enter(
                ui,
                crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
            );
            e.tool_drawer(ui);
        },
    );
    assert_fits(
        "Drawer: Mask (brush)",
        |e, _| {
            e.view.set_tool(Tool::Mask);
            e.core.document.edit.setup_mut().masks.push(MaskGroup {
                name: "Mask 1".into(),
                components: vec![MaskComponent::new(MaskShape::Brush { strokes: vec![] })],
                ..Default::default()
            });
            e.select_mask(Some(0), Some(0));
        },
        |e, ui| {
            let _l = LabelColumn::enter(
                ui,
                crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
            );
            e.tool_drawer(ui);
        },
    );
}

/// Visual shots of the Basic panel's HDR SDR-settings note when `SDRBlend` is set,
/// showing that Highlight Saturation is flagged unrendered under `HDR-off` and rendered
/// under `Camera Raw`.
#[test]
fn shots_of_hdr_sdr_rendition_note() {
    use crate::app::ui::widgets::{SectionGroup, SectionSide, set_section_open};
    use crate::model::hdr::SdrRenditionMode;

    for (name, mode) in [
        ("basic-hdr-sdr-note-hdr-off", SdrRenditionMode::HdrOff),
        ("basic-hdr-sdr-note-camera-raw", SdrRenditionMode::CameraRaw),
    ] {
        crate::app::ui::shots::shot(
            name,
            Vec2::new(320., 680.),
            move |e, ctx| {
                *e = crate::app::testing::editor_with_blue_photo(ctx, Default::default(), true).0;
                e.core.session.sdr_rendition = mode;
                e.core.document.edit.setup_mut().hdr.enabled = true;
                e.core.document.edit.setup_mut().hdr.sdr.blend = 0.4;
                e.core.document.edit.setup_mut().hdr.sdr.brightness = 0.2;
            },
            |e, ctx| {
                let fill =
                    crate::app::ui::theme::palette(ctx).tone(crate::app::ui::design::Tone::WINDOW);
                egui::Area::new(egui::Id::new("basic-hdr-sdr-shot"))
                    .fixed_pos(Pos2::ZERO)
                    .show(ctx, |ui| {
                        egui::Frame::side_top_panel(&ctx.global_style())
                            .fill(fill)
                            .show(ui, |ui| {
                                let size = Vec2::new(304., 664.);
                                ui.set_min_size(size);
                                ui.set_max_size(size);
                                let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                                set_section_open(ui, "Basic", true);
                                e.controls(ui);
                            });
                    });
            },
        );
    }
}

/// Develop's right panel at its narrowest width (`ADJUSTMENTS_MIN`), across the
/// sections and tool drawers whose layouts adapt to it, for `RAWMAKASE_UI_SHOTS`.
#[test]
fn shots_of_the_narrow_adjustments_panel() {
    use crate::app::develop::state::{MixerTab, Tool};
    use crate::app::shell::workspace::ADJUSTMENTS_MIN;
    use crate::app::ui::widgets::{LabelColumn, SectionGroup, SectionSide, set_section_open};
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use crate::model::point_color::PointColor;

    let draw_panel_at =
        |ctx: &egui::Context, panel: f32, height: f32, add: &mut dyn FnMut(&mut egui::Ui)| {
            let inner = panel - 2. * 8.;
            let fill =
                crate::app::ui::theme::palette(ctx).tone(crate::app::ui::design::Tone::WINDOW);
            egui::Area::new(egui::Id::new("narrow-shot-panel"))
                .fixed_pos(Pos2::ZERO)
                .show(ctx, |ui| {
                    egui::Frame::side_top_panel(&ctx.global_style())
                        .fill(fill)
                        .show(ui, |ui| {
                            let size = Vec2::new(inner, height);
                            ui.set_min_size(size);
                            ui.set_max_size(size);
                            let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                            add(ui);
                        });
                });
        };
    let draw_panel = |ctx: &egui::Context, height: f32, add: &mut dyn FnMut(&mut egui::Ui)| {
        draw_panel_at(ctx, ADJUSTMENTS_MIN, height, add);
    };

    fn only_open(ui: &egui::Ui, keep: &[&str]) {
        for name in [
            "Basic",
            "Tone Curve",
            "Color Mixer",
            "B&W",
            "Color Grading",
            "Detail",
            "Lens Corrections",
            "Transform",
            "Effects",
            "Calibration",
            "Negative",
        ] {
            set_section_open(ui, name, keep.contains(&name));
        }
    }

    crate::app::ui::shots::shot(
        "narrow-adjustments-basic",
        Vec2::new(ADJUSTMENTS_MIN, 1300.),
        |_, _| {},
        |e, ctx| {
            draw_panel(ctx, 1284., &mut |ui| {
                e.scope_cards(ui, true);
                only_open(ui, &["Basic"]);
                e.controls(ui);
            });
        },
    );

    // Profiles that would not read, with Adobe's to import instead.
    crate::app::ui::shots::shot(
        "narrow-adjustments-basic-profile-errors",
        Vec2::new(ADJUSTMENTS_MIN, 1300.),
        |e, _| {
            e.core.document.metadata = Some(crate::camera_data::Metadata {
                make: "Fujifilm".into(),
                model: "X-T5".into(),
                ..Default::default()
            });
            e.core.adobe_profiles_mut().insert(
                ("Fujifilm".into(), "X-T5".into()),
                vec!["Fujifilm X-T5 Camera Standard.dcp".into()],
            );
            e.core.document.profile_errors = vec!["a profile that would not read".into()];
        },
        |e, ctx| {
            draw_panel(ctx, 1284., &mut |ui| {
                only_open(ui, &["Basic"]);
                e.controls(ui);
            });
        },
    );

    crate::app::ui::shots::shot(
        "narrow-adjustments-curve-and-mixer",
        Vec2::new(ADJUSTMENTS_MIN, 1100.),
        |e, _| {
            e.view.parametric_curve = false;
            e.view.mixer_tab = MixerTab::Mixer;
            e.view.mixer_color = true;
        },
        |e, ctx| {
            draw_panel(ctx, 1084., &mut |ui| {
                e.core.panels.edit_category = crate::model::panels::EditCategory::Basic;
                only_open(ui, &["Tone Curve"]);
                e.controls(ui);
            });
        },
    );

    crate::app::ui::shots::shot(
        "narrow-adjustments-point-color-and-grading",
        Vec2::new(ADJUSTMENTS_MIN, 1300.),
        |e, _| {
            e.core.panels.edit_category = crate::model::panels::EditCategory::Color;
            e.view.mixer_tab = MixerTab::PointColor;
            e.core
                .document
                .edit
                .setup_mut()
                .point_colors
                .push(PointColor::sampled([1., 0.5, 0.5]));
            e.view.point_color.selected = Some(0);
            // H 180 and S 100: the fields' widest numbers.
            e.core.document.edit.setup_mut().grading = [[0.5, 1., 0.]; 3];
        },
        |e, ctx| {
            draw_panel(ctx, 1284., &mut |ui| {
                only_open(ui, &["Color Mixer", "Color Grading"]);
                e.controls(ui);
            });
        },
    );

    // HSL's Adjust row sits beside its label wherever its tabs fit there,
    // and above them only in a narrow panel.
    for (name, panel) in [
        ("narrow-adjustments-hsl", ADJUSTMENTS_MIN),
        (
            "default-adjustments-hsl",
            crate::app::shell::workspace::ADJUSTMENTS_DEFAULT,
        ),
    ] {
        crate::app::ui::shots::shot(
            name,
            Vec2::new(panel, 1000.),
            |e, _| {
                e.core.panels.edit_category = crate::model::panels::EditCategory::Color;
                e.view.mixer_tab = MixerTab::Mixer;
                e.view.mixer_color = false;
            },
            move |e, ctx| {
                draw_panel_at(ctx, panel, 984., &mut |ui| {
                    only_open(ui, &["Color Mixer"]);
                    e.controls(ui);
                });
            },
        );
    }

    // The rows the review found crowded at the narrowest width: an
    // exposure baseline to apply, a negative's levels, a guided Upright's
    // guides, the file's own lens correction and Point Color's ranges.
    crate::app::ui::shots::shot(
        "narrow-adjustments-crowded-rows",
        Vec2::new(ADJUSTMENTS_MIN, 2400.),
        |e, _| {
            use crate::optics::{LensCorrection, Radial};
            let m = Metadata {
                lens_model: "Samsung Galaxy S23 Rear Main Camera".into(),
                baseline_exposure: Some(0.5),
                wb: [2., 1., 1.5],
                daylight_wb: [2., 1., 1.5],
                ..lens_photo(LensCorrection {
                    source: LensCorrection::DNG_OPCODES.into(),
                    default_on: true,
                    distortion: Radial::new(vec![0., 1.], vec![1., 1.02]),
                    ..Default::default()
                })
            };
            let identity = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
            let profile = crate::camera_profiles::fitted::matrix_base(&m, identity).unwrap();
            let mut r = crate::model::recipe::Recipe {
                lens_file_correction: true,
                ..crate::model::recipe::Recipe::for_metadata(&m)
            };
            r.profile = Some(std::sync::Arc::new(profile));
            r.camera_exposure = 0.;
            r.negative = Some(crate::model::negative::NegativeConversion::new(
                crate::model::negative::FilmType::Colour,
            ));
            r.upright.mode = crate::model::transform::UprightMode::Guided;
            r.point_colors.push(PointColor::sampled([1., 0.5, 0.5]));
            *e.core.document.edit.setup_mut() = r;
            e.core.document.metadata = Some(m);
            e.view.set_tool(Tool::Guided);
            e.view.mixer_tab = MixerTab::PointColor;
            e.view.point_color.selected = Some(0);
            e.view.point_color.ranges = true;
        },
        |e, ctx| {
            draw_panel(ctx, 2384., &mut |ui| {
                e.core.panels.edit_category = crate::model::panels::EditCategory::Optics;
                only_open(ui, &["Lens Corrections", "Transform"]);
                e.controls(ui);
            });
        },
    );

    crate::app::ui::shots::shot(
        "narrow-adjustments-crowded-rows-2",
        Vec2::new(ADJUSTMENTS_MIN, 2700.),
        |e, _| {
            use crate::optics::{LensCorrection, Radial};
            let m = Metadata {
                lens_model: "Samsung Galaxy S23 Rear Main Camera".into(),
                baseline_exposure: Some(0.5),
                wb: [2., 1., 1.5],
                daylight_wb: [2., 1., 1.5],
                ..lens_photo(LensCorrection {
                    source: LensCorrection::DNG_OPCODES.into(),
                    default_on: true,
                    distortion: Radial::new(vec![0., 1.], vec![1., 1.02]),
                    ..Default::default()
                })
            };
            let identity = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
            let profile = crate::camera_profiles::fitted::matrix_base(&m, identity).unwrap();
            let mut r = crate::model::recipe::Recipe {
                lens_file_correction: true,
                ..crate::model::recipe::Recipe::for_metadata(&m)
            };
            r.profile = Some(std::sync::Arc::new(profile));
            r.camera_exposure = 0.;
            r.negative = Some(crate::model::negative::NegativeConversion::new(
                crate::model::negative::FilmType::Colour,
            ));
            r.upright.mode = crate::model::transform::UprightMode::Guided;
            r.point_colors.push(PointColor::sampled([1., 0.5, 0.5]));
            *e.core.document.edit.setup_mut() = r;
            e.core.document.metadata = Some(m);
            e.view.set_tool(Tool::Guided);
            e.view.mixer_tab = MixerTab::PointColor;
            e.view.point_color.selected = Some(0);
            e.view.point_color.ranges = true;
        },
        |e, ctx| {
            draw_panel(ctx, 2684., &mut |ui| {
                e.core.panels.edit_category = crate::model::panels::EditCategory::Color;
                only_open(ui, &["Color Mixer", "Calibration"]);
                e.controls(ui);
            });
        },
    );

    // Golden Spiral, the longest overlay name, just wide enough for Show to
    // sit beside it.
    crate::app::ui::shots::shot(
        "narrow-drawer-crop-golden-spiral",
        Vec2::new(290., 410.),
        |e, _| {
            use crate::app::develop::tools::crop_tool::{CropGuides, Guide, GuideShow};
            e.view.set_tool(Tool::Crop);
            e.view.crop_guides = CropGuides::new(Guide::GoldenSpiral, 3, GuideShow::Auto);
        },
        |e, ctx| {
            draw_panel_at(ctx, 290., 394., &mut |ui| {
                let _l = LabelColumn::enter(
                    ui,
                    crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
                );
                e.ensure_aspect_read();
                e.tool_drawer(ui);
                e.reconcile_view();
            });
        },
    );

    crate::app::ui::shots::shot(
        "narrow-drawer-crop",
        Vec2::new(ADJUSTMENTS_MIN, 410.),
        |e, _| e.view.set_tool(Tool::Crop),
        |e, ctx| {
            draw_panel(ctx, 394., &mut |ui| {
                let _l = LabelColumn::enter(
                    ui,
                    crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
                );
                e.ensure_aspect_read();
                e.tool_drawer(ui);
                e.reconcile_view();
            });
        },
    );

    crate::app::ui::shots::shot(
        "narrow-drawer-mask",
        Vec2::new(ADJUSTMENTS_MIN, 1850.),
        |e, _| {
            e.view.set_tool(Tool::Mask);
            e.core.document.edit.setup_mut().masks.push(MaskGroup {
                name: "Mask 1".into(),
                components: vec![MaskComponent::new(MaskShape::Brush { strokes: vec![] })],
                ..Default::default()
            });
            e.select_mask(Some(0), Some(0));
        },
        |e, ctx| {
            draw_panel(ctx, 1834., &mut |ui| {
                let _l = LabelColumn::enter(
                    ui,
                    crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
                );
                e.tool_drawer(ui);
                e.reconcile_view();
            });
        },
    );
}

/// Each Color Grading wheel's hue and saturation fields stay side by side
/// without overlapping at every panel width, even holding their widest
/// numbers, so a drag or click on one never lands on the other.
#[test]
fn color_grading_fields_stay_apart_at_every_panel_width() {
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    use crate::app::ui::widgets::{SectionGroup, SectionSide, set_section_open};

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.core.panels.edit_category = crate::model::panels::EditCategory::Color;
    // H 180 and S 100: three digits each.
    e.core.document.edit.setup_mut().grading = [[0.5, 1., 0.]; 3];
    for panel in ADJUSTMENTS_MIN as u32..=ADJUSTMENTS_DEFAULT as u32 {
        let width = panel as f32 - 2. * 8.;
        let mut tree = None;
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 4000.))),
                    ..Default::default()
                },
                |ui| {
                    let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                    let column = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 4000.));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                        for name in ["Basic", "Tone Curve", "Color Mixer", "B&W", "Color Grading"] {
                            set_section_open(ui, name, name == "Color Grading");
                        }
                        e.controls(ui);
                    });
                },
            );
            output.textures_delta.clear();
            tree = output.platform_output.accesskit_update;
        }
        let tree = tree.expect("accessibility is on");
        let field = |label: &str| {
            let node = crate::app::testing::labelled(&tree, label)
                .unwrap_or_else(|| panic!("no {label} field at {panel} pt"));
            node.bounds().expect("placed")
        };
        for region in ["Shadow", "Midtone", "Highlight"] {
            let hue = field(&format!("{region} Hue"));
            let saturation = field(&format!("{region} Saturation"));
            assert!(
                hue.x1 <= saturation.x0,
                "{region}'s hue field ends at {:.1} past its saturation field's start {:.1} \
                 in a {panel} pt panel",
                hue.x1,
                saturation.x0
            );
        }
    }
}

/// The controls and captions of Develop's right panel in states the default
/// editor doesn't reach (a photo's exposure baseline to apply, a negative, a
/// guided Upright, a lens correction the file stores, Point Color's ranges, a
/// long overlay name) keep apart from each other and inside the panel at every
/// width from [`crate::app::shell::workspace::ADJUSTMENTS_MIN`] to
/// [`crate::app::shell::workspace::ADJUSTMENTS_DEFAULT`], so none is drawn over
/// another or hidden past the panel's edge.
#[test]
fn right_panel_controls_keep_apart_at_every_panel_width() {
    use crate::app::develop::state::{MixerTab, Tool};
    use crate::app::develop::tools::crop_tool::{CropGuides, Guide, GuideShow};
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    use crate::app::ui::widgets::{LabelColumn, SectionGroup, SectionSide, set_section_open};
    use crate::model::point_color::PointColor;
    use crate::model::transform::UprightMode;

    const SECTIONS: [&str; 11] = [
        "Basic",
        "Tone Curve",
        "Color Mixer",
        "B&W",
        "Color Grading",
        "Detail",
        "Lens Corrections",
        "Transform",
        "Effects",
        "Calibration",
        "Negative",
    ];
    let run = |name: &str, setup: &dyn Fn(&mut Editor), section: Option<&str>| {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        setup(&mut e);
        let mut failures = Vec::new();
        for panel in ADJUSTMENTS_MIN as u32..=ADJUSTMENTS_DEFAULT as u32 {
            let width = panel as f32 - 2. * 8.;
            let mut tree = None;
            for _ in 0..3 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 4000.))),
                        ..Default::default()
                    },
                    |ui| {
                        let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                        let column = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 4000.));
                        ui.scope_builder(
                            egui::UiBuilder::new().max_rect(column),
                            |ui| match section {
                                Some(only) => {
                                    e.core.panels.edit_category = match only {
                                        "Basic" | "Tone Curve" | "Negative" => {
                                            crate::model::panels::EditCategory::Basic
                                        }
                                        "Color Mixer" | "B&W" | "Color Grading" | "Calibration" => {
                                            crate::model::panels::EditCategory::Color
                                        }
                                        "Detail" => crate::model::panels::EditCategory::Detail,
                                        "Lens Corrections" | "Transform" => {
                                            crate::model::panels::EditCategory::Optics
                                        }
                                        "Effects" | "Filters" => {
                                            crate::model::panels::EditCategory::Effects
                                        }
                                        other => panic!("unknown section {other}"),
                                    };
                                    for s in SECTIONS {
                                        set_section_open(ui, s, s == only);
                                    }
                                    e.controls(ui);
                                }
                                None => {
                                    let _l = LabelColumn::enter(
                                        ui,
                                        crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
                                    );
                                    e.tool_drawer(ui);
                                }
                            },
                        );
                    },
                );
                output.textures_delta.clear();
                tree = output.platform_output.accesskit_update;
            }
            let tree = tree.expect("accessibility is on");
            failures.extend(
                crowded_controls(&tree, width)
                    .into_iter()
                    .map(|f| format!("{panel} pt: {f}")),
            );
        }
        // The first few at the narrowest width each fails at.
        failures.dedup();
        failures.truncate(6);
        failures
            .into_iter()
            .map(|f| format!("{name}: {f}"))
            .collect::<Vec<_>>()
    };
    let mut failures = Vec::new();

    failures.extend(run(
        "Calibration with an exposure baseline to apply",
        &|e| {
            let m = Metadata {
                make: "Canon".into(),
                model: "EOS R5".into(),
                baseline_exposure: Some(0.5),
                wb: [2., 1., 1.5],
                daylight_wb: [2., 1., 1.5],
                ..Default::default()
            };
            let identity = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
            let profile = crate::camera_profiles::fitted::matrix_base(&m, identity).unwrap();
            e.core.document.metadata = Some(m);
            let r = e.core.document.edit.setup_mut();
            r.profile = Some(std::sync::Arc::new(profile));
            r.camera_exposure = 0.;
        },
        Some("Calibration"),
    ));
    failures.extend(run(
        "Negative",
        &|e| {
            use crate::model::negative::{FilmType, NegativeConversion};
            e.core.document.edit.setup_mut().negative =
                Some(NegativeConversion::new(FilmType::Colour));
        },
        Some("Negative"),
    ));
    failures.extend(run(
        "Transform (Guided)",
        &|e| {
            e.core.document.edit.setup_mut().upright.mode = UprightMode::Guided;
            e.view.set_tool(Tool::Guided);
        },
        Some("Transform"),
    ));
    failures.extend(run(
        "Lens Corrections stored in the file",
        &|e| {
            use crate::optics::{LensCorrection, Radial};
            let m = lens_photo(LensCorrection {
                source: LensCorrection::DNG_OPCODES.into(),
                default_on: true,
                distortion: Radial::new(vec![0., 1.], vec![1., 1.02]),
                ..Default::default()
            });
            *e.core.document.edit.setup_mut() = crate::model::recipe::Recipe {
                lens_file_correction: true,
                ..crate::model::recipe::Recipe::for_metadata(&m)
            };
            e.core.document.metadata = Some(m);
        },
        Some("Lens Corrections"),
    ));
    failures.extend(run(
        "Lens Corrections (Manual)",
        &|e| {
            e.view.lens_manual = true;
        },
        Some("Lens Corrections"),
    ));
    failures.extend(run(
        "Point Color ranges",
        &|e| {
            e.view.mixer_tab = MixerTab::PointColor;
            e.core
                .document
                .edit
                .setup_mut()
                .point_colors
                .push(PointColor::sampled([1., 0.5, 0.5]));
            e.view.point_color.selected = Some(0);
            e.view.point_color.ranges = true;
        },
        Some("Color Mixer"),
    ));
    for guide in [Guide::GoldenSpiral, Guide::GoldenRatio] {
        failures.extend(run(
            &format!("Crop with {}", guide.name()),
            &|e| {
                e.view.set_tool(Tool::Crop);
                e.view.crop_guides = CropGuides::new(guide, 3, GuideShow::Auto);
            },
            None,
        ));
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// Calibration's baseline button and Basic's unavailable-profiles note stay
/// inside the section's left and right content edges at every panel width
/// (including without Adobe profiles installed, and with a wider interface
/// font).
#[test]
fn rail_button_and_profile_errors_stay_inside_section_margins() {
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    use crate::app::ui::design::inset;
    use crate::app::ui::widgets::{SectionGroup, SectionSide, set_section_open};

    // Calibration: "Use camera exposure baseline" must never step left of the
    // section's content inset (e.g. via negative add_space when unindented).
    {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        let m = Metadata {
            make: "Canon".into(),
            model: "EOS R5".into(),
            baseline_exposure: Some(0.5),
            wb: [2., 1., 1.5],
            daylight_wb: [2., 1., 1.5],
            ..Default::default()
        };
        let identity = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        let profile = crate::camera_profiles::fitted::matrix_base(&m, identity).unwrap();
        e.core.document.metadata = Some(m);
        e.core.panels.edit_category = crate::model::panels::EditCategory::Color;
        let r = e.core.document.edit.setup_mut();
        r.profile = Some(std::sync::Arc::new(profile));
        r.camera_exposure = 0.;

        for panel in ADJUSTMENTS_MIN as u32..=ADJUSTMENTS_DEFAULT as u32 {
            let width = panel as f32 - 2. * 8.;
            let mut tree = None;
            for _ in 0..3 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 4000.))),
                        ..Default::default()
                    },
                    |ui| {
                        let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                        let column = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 4000.));
                        ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                            for name in [
                                "Basic",
                                "Tone Curve",
                                "Color Mixer",
                                "B&W",
                                "Color Grading",
                                "Detail",
                                "Lens Corrections",
                                "Transform",
                                "Effects",
                                "Calibration",
                                "Negative",
                            ] {
                                set_section_open(ui, name, name == "Calibration");
                            }
                            e.controls(ui);
                        });
                    },
                );
                output.textures_delta.clear();
                tree = output.platform_output.accesskit_update;
            }
            let tree = tree.expect("accessibility is on");
            let bounds = labelled(&tree, "Use camera exposure baseline")
                .and_then(|n| n.bounds())
                .expect("baseline button");
            let content_left = f64::from(inset::ADJUSTMENT_CONTENT);
            let content_right = f64::from(width - inset::ADJUSTMENT_CONTENT);
            assert!(
                bounds.x0 >= content_left - 0.5,
                "baseline button starts at {:.1}, left of content edge {content_left:.1} \
                 in a {panel} pt panel",
                bounds.x0
            );
            assert!(
                bounds.x1 <= content_right + 0.5,
                "baseline button ends at {:.1}, past content edge {content_right:.1} \
                 in a {panel} pt panel",
                bounds.x1
            );
        }
    }

    // Basic: "12 profiles unavailable" without Adobe profiles must stay inside
    // the section's content edges even at the narrowest panel and with a wider
    // interface font.
    for font_scale in [1., 1.2] {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        if font_scale != 1. {
            let mut warmup = ctx.run_ui(Default::default(), |_| {});
            warmup.textures_delta.clear();
            let mut fonts = ctx.fonts(|f| f.definitions().clone());
            for font in fonts.font_data.values_mut() {
                std::sync::Arc::make_mut(font).tweak.scale *= font_scale;
            }
            ctx.set_fonts(fonts);
        }
        e.core.document.profile_errors = vec!["a profile that would not read".into(); 12];

        for panel in ADJUSTMENTS_MIN as u32..=ADJUSTMENTS_DEFAULT as u32 {
            let width = panel as f32 - 2. * 8.;
            let mut tree = None;
            for _ in 0..3 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 4000.))),
                        ..Default::default()
                    },
                    |ui| {
                        let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                        let column = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 4000.));
                        ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                            for name in [
                                "Basic",
                                "Tone Curve",
                                "Color Mixer",
                                "B&W",
                                "Color Grading",
                                "Detail",
                                "Lens Corrections",
                                "Transform",
                                "Effects",
                                "Calibration",
                                "Negative",
                            ] {
                                set_section_open(ui, name, name == "Basic");
                            }
                            e.controls(ui);
                        });
                    },
                );
                output.textures_delta.clear();
                tree = output.platform_output.accesskit_update;
            }
            let tree = tree.expect("accessibility is on");
            let bounds = labelled(&tree, "12 profiles unavailable")
                .and_then(|n| n.bounds())
                .expect("unavailable profiles note");
            let content_left = f64::from(inset::ADJUSTMENT_CONTENT);
            let content_right = f64::from(width - inset::ADJUSTMENT_CONTENT);
            assert!(
                bounds.x0 >= content_left - 0.5,
                "profiles note starts at {:.1}, left of content edge {content_left:.1} \
                 in a {panel} pt panel (font {font_scale})",
                bounds.x0
            );
            assert!(
                bounds.x1 <= content_right + 0.5,
                "profiles note ends at {:.1}, past content edge {content_right:.1} \
                 in a {panel} pt panel (font {font_scale})",
                bounds.x1
            );
        }
    }
}

/// Captions the panels paint rather than lay out keep to their places at
/// every panel width: Lens Corrections' long switch caption ends short of
/// its switch, and Point Color's stacked range captions align with the
/// section's content left edge above their full-width bars.
#[test]
fn painted_captions_keep_clear_of_their_controls_at_every_panel_width() {
    use crate::app::develop::state::MixerTab;
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    use crate::app::ui::widgets::{LABEL_GAP, SectionGroup, SectionSide, set_section_open};
    use crate::model::point_color::PointColor;
    use crate::optics::{LensCorrection, Radial};

    const SWITCH_CAPTION: &str = "Lens correction stored in the file";
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    let m = lens_photo(LensCorrection {
        source: LensCorrection::DNG_OPCODES.into(),
        default_on: true,
        distortion: Radial::new(vec![0., 1.], vec![1., 1.02]),
        ..Default::default()
    });
    *e.core.document.edit.setup_mut() = crate::model::recipe::Recipe {
        lens_file_correction: true,
        ..crate::model::recipe::Recipe::for_metadata(&m)
    };
    e.core.document.metadata = Some(m);
    e.view.mixer_tab = MixerTab::PointColor;
    e.core
        .document
        .edit
        .setup_mut()
        .point_colors
        .push(PointColor::sampled([1., 0.5, 0.5]));
    e.view.point_color.selected = Some(0);
    e.view.point_color.ranges = true;

    for panel in ADJUSTMENTS_MIN as u32..=ADJUSTMENTS_DEFAULT as u32 {
        let width = panel as f32 - 2. * 8.;
        let run_category = |e: &mut Editor, category: crate::model::panels::EditCategory| {
            e.core.panels.edit_category = category;
            let mut output = None;
            let mut caption_end = 0.;
            for _ in 0..3 {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 4000.))),
                        ..Default::default()
                    },
                    |ui| {
                        let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                        let column = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 4000.));
                        ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                            caption_end = crate::app::ui::widgets::label_column(ui) - LABEL_GAP;
                            for name in ["Basic", "Tone Curve", "Color Grading", "B&W"] {
                                set_section_open(ui, name, false);
                            }
                            set_section_open(ui, "Color Mixer", true);
                            set_section_open(ui, "Lens Corrections", true);
                            e.controls(ui);
                        });
                    },
                );
                out.textures_delta.clear();
                output = Some(out);
            }
            (output.unwrap(), caption_end)
        };
        let painted = |output: &egui::FullOutput, text: &str| {
            output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(t) if t.galley.text().starts_with(text) => {
                        Some(t.galley.rect.translate(t.pos.to_vec2()))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no {text:?} painted at {panel} pt"))
        };
        let (optics_out, _) = run_category(&mut e, crate::model::panels::EditCategory::Optics);
        let optics_tree = optics_out
            .platform_output
            .accesskit_update
            .as_ref()
            .expect("accessibility is on");
        let switch = labelled(optics_tree, SWITCH_CAPTION)
            .and_then(|n| n.bounds())
            .expect("the file's correction has a switch");
        let caption = painted(&optics_out, SWITCH_CAPTION);
        assert!(
            f64::from(caption.right()) <= switch.x0,
            "the switch caption ends at {:.1}, past its switch at {:.1}, in a {panel} pt panel",
            caption.right(),
            switch.x0
        );
        let (color_out, _) = run_category(&mut e, crate::model::panels::EditCategory::Color);
        let color_tree = color_out
            .platform_output
            .accesskit_update
            .as_ref()
            .expect("accessibility is on");
        // From the section's contents' left, where Visualize Range and the
        // stacked sliders start, to the right content edge.
        let left = labelled(color_tree, "Visualize Range")
            .and_then(|n| n.bounds())
            .expect("Point Color shows Visualize Range")
            .x0 as f32;
        let right = width - crate::app::ui::design::inset::ADJUSTMENT_CONTENT;
        for range in ["Hue Range", "Sat Range", "Lum Range"] {
            let caption = painted(&color_out, range);
            assert!(
                (caption.left() - left).abs() <= 1.,
                "{range} starts at {:.1}, not at the content left {left:.1}, \
                 in a {panel} pt panel",
                caption.left()
            );
            let bar = color_tree
                .nodes
                .iter()
                .map(|(_, n)| n)
                .find(|n| n.label().is_some_and(|l| l.starts_with(range)))
                .and_then(|n| n.bounds())
                .unwrap_or_else(|| panic!("{range} has an accessible range bar at {panel} pt"));
            assert!(
                bar.y0 >= f64::from(caption.bottom()) - 1.,
                "{range} bar top ({:.1}) overlaps its caption bottom ({:.1}) in a {panel} pt panel",
                bar.y0,
                caption.bottom()
            );
            // The bar's hit area extends 4 pt past each end for outer edge
            // handles, so it spans at least the full content width while
            // staying inside the panel margins.
            assert!(
                bar.x0 <= f64::from(left) + 0.5 && bar.x0 >= 0.,
                "{range} bar left ({:.1}) out of alignment with {left:.1} in a {panel} pt panel",
                bar.x0
            );
            assert!(
                bar.x1 >= f64::from(right) - 0.5 && bar.x1 <= f64::from(width),
                "{range} bar right ({:.1}) out of alignment with {right:.1} in a {panel} pt panel",
                bar.x1
            );
        }
    }
}

/// Spot Removal's and Red Eye's experimental tags keep clear of their
/// drawers' captions at every panel width.
#[test]
fn the_experimental_tag_keeps_clear_of_the_drawer_caption_at_every_panel_width() {
    use crate::app::develop::state::Tool;
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    use crate::app::ui::widgets::{LabelColumn, SectionGroup, SectionSide};

    for (tool, caption) in [(Tool::Remove, "SPOT REMOVAL"), (Tool::RedEye, "RED EYE")] {
        let ctx = egui::Context::default();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        e.view.set_tool(tool);
        for panel in ADJUSTMENTS_MIN as u32..=ADJUSTMENTS_DEFAULT as u32 {
            let width = panel as f32 - 2. * 8.;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 2000.))),
                    ..Default::default()
                },
                |ui| {
                    let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                    let column = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 2000.));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                        let _l = LabelColumn::enter(
                            ui,
                            crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
                        );
                        e.tool_drawer(ui);
                    });
                },
            );
            output.textures_delta.clear();
            let painted = |text: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        egui::Shape::Text(t) if t.galley.text().starts_with(text) => {
                            Some(t.galley.rect.translate(t.pos.to_vec2()))
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("no {text:?} painted at {panel} pt"))
            };
            let title = painted(caption);
            let tag = painted("Experimental");
            assert!(
                title.right() < tag.left(),
                "{caption} ends at {:.1}, past its tag's start {:.1}, in a {panel} pt panel",
                title.right(),
                tag.left()
            );
        }
    }
}

/// Pins Basic's layout invariants via AccessKit bounds across every width in
/// `ADJUSTMENTS_MIN..=ADJUSTMENTS_DEFAULT`: Auto button height (`size::ROW`)
/// and vertical midline alignment with the "Tone" heading, exact 12 pt
/// clearance from the Tone heading row to the Exposure slider label, and zero
/// overlap between Basic controls.
#[test]
fn basic_tone_auto_button_and_heading_clearance_invariants() {
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    use crate::app::ui::design::{size, space};
    use crate::app::ui::widgets::{SectionGroup, SectionSide, set_section_open};

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);

    for panel in [ADJUSTMENTS_MIN, 260., 300., ADJUSTMENTS_DEFAULT] {
        let width = panel - 2. * 8.;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 2000.))),
                ..Default::default()
            },
            |ui| {
                let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                for name in [
                    "Tone Curve",
                    "Color Mixer",
                    "B&W",
                    "Color Grading",
                    "Detail",
                    "Lens Corrections",
                    "Transform",
                    "Effects",
                    "Calibration",
                    "Negative",
                ] {
                    set_section_open(ui, name, false);
                }
                set_section_open(ui, "Basic", true);
                let column = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 2000.));
                ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                    e.controls(ui);
                });
            },
        );
        output.textures_delta.clear();
        let tree = output
            .platform_output
            .accesskit_update
            .as_ref()
            .expect("accessibility is on");

        // Profile and WB inline rows align their dropdowns on the same left/right
        // edges and center each trailing square icon button on its dropdown midline.
        let profile_combo = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() == egui::accesskit::Role::ComboBox && n.label() == Some("Profile"))
            .and_then(|n| n.bounds())
            .expect("Profile combo");
        let wb_combo = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| {
                n.role() == egui::accesskit::Role::ComboBox && n.label() == Some("White balance")
            })
            .and_then(|n| n.bounds())
            .expect("White balance combo");
        let looks_btn = labelled(tree, "Browse looks")
            .and_then(|n| n.bounds())
            .expect("Browse looks button");
        let wb_btn = labelled(tree, "White balance selector")
            .and_then(|n| n.bounds())
            .expect("White balance selector button");
        assert!(
            (profile_combo.x0 - wb_combo.x0).abs() <= 0.5
                && (profile_combo.x1 - wb_combo.x1).abs() <= 0.5,
            "Profile {profile_combo:?} and WB {wb_combo:?} dropdowns misaligned at {panel} pt"
        );
        assert!(
            (looks_btn.x0 - wb_btn.x0).abs() <= 0.5 && (looks_btn.x1 - wb_btn.x1).abs() <= 0.5,
            "Browse looks {looks_btn:?} and WB selector {wb_btn:?} buttons misaligned at {panel} pt"
        );
        let mid = |b: egui::accesskit::Rect| ((b.y0 + b.y1) / 2.) as f32;
        assert!(
            (mid(profile_combo) - mid(looks_btn)).abs() <= 0.5,
            "Profile dropdown and Browse looks button off midline at {panel} pt"
        );
        assert!(
            (mid(wb_combo) - mid(wb_btn)).abs() <= 0.5,
            "WB dropdown and eyedropper button off midline at {panel} pt"
        );

        // Locate painted "Tone" heading text.
        let tone_text = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(t) if t.galley.text() == "Tone" => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()))
                }
                _ => None,
            })
            .expect("Tone heading text is painted");

        // Locate Auto button and Exposure SpinButton via AccessKit.
        let auto = labelled(tree, "Auto")
            .and_then(|n| n.bounds())
            .expect("Auto button");
        let exposure = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| {
                n.role() == egui::accesskit::Role::SpinButton && n.label() == Some("Exposure")
            })
            .and_then(|n| n.bounds())
            .expect("Exposure spin button");

        let auto_h = (auto.y1 - auto.y0) as f32;
        assert!(
            (auto_h - size::ROW).abs() <= 0.5,
            "Auto height {auto_h} != {} at {panel} pt",
            size::ROW
        );
        let auto_mid = ((auto.y0 + auto.y1) / 2.) as f32;
        assert!(
            (auto_mid - tone_text.center().y).abs() <= 1.0,
            "Auto midline {auto_mid:.1} off Tone heading {:.1} at {panel} pt",
            tone_text.center().y
        );
        // Clear space from bottom of Tone heading / Auto button to Exposure label top.
        let clearance = exposure.y0 as f32 - auto.y1 as f32;
        assert!(
            (clearance - space::L).abs() <= 0.5,
            "Tone-to-Exposure clearance {clearance:.1} != {} at {panel} pt",
            space::L
        );

        // No overlapping interactive AccessKit widgets inside Basic.
        let mut rects: Vec<(&str, Rect)> = tree
            .nodes
            .iter()
            .filter_map(|(_, n)| {
                let role = n.role();
                if matches!(
                    role,
                    egui::accesskit::Role::Button
                        | egui::accesskit::Role::CheckBox
                        | egui::accesskit::Role::ComboBox
                        | egui::accesskit::Role::SpinButton
                ) {
                    let b = n.bounds()?;
                    let r = Rect::from_min_max(
                        Pos2::new(b.x0 as f32, b.y0 as f32),
                        Pos2::new(b.x1 as f32, b.y1 as f32),
                    );
                    if r.width() > 0. && r.height() > 0. {
                        return Some((n.label().unwrap_or(""), r));
                    }
                }
                None
            })
            .collect();
        rects.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                let inter = rects[i].1.intersect(rects[j].1);
                assert!(
                    inter.width() <= 0.5 || inter.height() <= 0.5,
                    "overlap between {:?} ({:?}) and {:?} ({:?}) at {panel} pt",
                    rects[i].0,
                    rects[i].1,
                    rects[j].0,
                    rects[j].1,
                );
            }
        }
    }
}

/// First-item subheadings inside a section (e.g. Detail's Sharpening) omit the
/// top hairline, while mid-section subheadings (Noise Reduction, AI Denoise)
/// draw a 1 pt `Tone::CARD` hairline above them.
#[test]
fn first_item_subheading_omits_hairline_and_mid_section_draws_it() {
    use crate::app::shell::workspace::ADJUSTMENTS_DEFAULT;
    use crate::app::ui::design::Tone;
    use crate::app::ui::widgets::{SectionGroup, SectionSide, set_section_open};

    let ctx = egui::Context::default();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.core.panels.edit_category = crate::model::panels::EditCategory::Detail;
    let width = ADJUSTMENTS_DEFAULT - 2. * 8.;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800., 2000.))),
            ..Default::default()
        },
        |ui| {
            let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
            for name in [
                "Basic",
                "Tone Curve",
                "Color Mixer",
                "B&W",
                "Color Grading",
                "Lens Corrections",
                "Transform",
                "Effects",
                "Calibration",
                "Negative",
            ] {
                set_section_open(ui, name, false);
            }
            set_section_open(ui, "Detail", true);
            let column = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 2000.));
            ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                e.controls(ui);
            });
        },
    );
    output.textures_delta.clear();
    let card = crate::app::ui::theme::palette(&ctx).tone(Tone::CARD);
    let text_y = |label: &str| {
        output
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == label => Some(t.pos.y),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no heading {label:?}"))
    };
    let shar = text_y("Sharpening");
    let nr = text_y("Noise Reduction");
    let ai = text_y("AI Denoise");
    let hairlines: Vec<f32> = output
        .shapes
        .iter()
        .filter_map(|c| match &c.shape {
            egui::Shape::LineSegment { points, stroke }
                if (points[0].y - points[1].y).abs() < 0.5
                    && (points[1].x - points[0].x) > 100.
                    && stroke.color == card =>
            {
                Some(points[0].y)
            }
            _ => None,
        })
        .collect();
    // No hairline just above Sharpening (first item in Detail).
    assert!(
        !hairlines.iter().any(|&y| y < shar && shar - y < 30.),
        "first-item subheading Sharpening should omit top hairline; lines={hairlines:?}, shar={shar}"
    );
    // Hairlines sit ~10-15 pt above Noise Reduction and AI Denoise.
    assert!(
        hairlines.iter().any(|&y| y < nr && nr - y < 25.),
        "mid-section Noise Reduction should have a hairline above it; lines={hairlines:?}, nr={nr}"
    );
    assert!(
        hairlines.iter().any(|&y| y < ai && ai - y < 25.),
        "mid-section AI Denoise should have a hairline above it; lines={hairlines:?}, ai={ai}"
    );
}

/// Visual shots of the redesigned Develop Basic panel on a laptop viewport
/// height and of Detail's first-item vs mid-section subheadings
/// (`RAWMAKASE_UI_SHOTS`).
#[test]
fn shots_of_develop_basic_redesign() {
    use crate::app::develop::state::Tool;
    use crate::app::shell::workspace::ADJUSTMENTS_DEFAULT;
    use crate::app::ui::widgets::{LabelColumn, SectionGroup, SectionSide, set_section_open};

    let draw_panel = |ctx: &egui::Context, height: f32, add: &mut dyn FnMut(&mut egui::Ui)| {
        let inner = ADJUSTMENTS_DEFAULT - 2. * 8.;
        let fill = crate::app::ui::theme::palette(ctx).tone(crate::app::ui::design::Tone::WINDOW);
        egui::Area::new(egui::Id::new("basic-redesign-shot"))
            .fixed_pos(Pos2::ZERO)
            .show(ctx, |ui| {
                egui::Frame::side_top_panel(&ctx.global_style())
                    .fill(fill)
                    .show(ui, |ui| {
                        let size = Vec2::new(inner, height);
                        ui.set_min_size(size);
                        ui.set_max_size(size);
                        let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                        add(ui);
                    });
            });
    };

    fn only_open(ui: &egui::Ui, keep: &[&str]) {
        for name in [
            "Basic",
            "Tone Curve",
            "Color Mixer",
            "B&W",
            "Color Grading",
            "Detail",
            "Lens Corrections",
            "Transform",
            "Effects",
            "Calibration",
            "Negative",
        ] {
            set_section_open(ui, name, keep.contains(&name));
        }
    }

    // Laptop right-panel height (~830 pt): Histogram + Basic with a realistic
    // mix of unmodified (dimmed) and modified (bright) sliders.
    crate::app::ui::shots::shot(
        "develop-basic-laptop",
        Vec2::new(ADJUSTMENTS_DEFAULT, 846.),
        |e, _| {
            let r = e.core.document.edit.setup_mut();
            r.exposure = 0.45;
            r.highlights = -0.32;
            r.shadows = 0.28;
            r.vibrance = 0.18;
        },
        |e, ctx| {
            draw_panel(ctx, 830., &mut |ui| {
                e.scope_cards(ui, true);
                only_open(ui, &["Basic"]);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    e.controls(ui);
                });
            });
        },
    );

    // First-item subheading (Sharpening, no hairline) vs mid-section
    // subheadings (Noise Reduction, AI Denoise, with hairline).
    crate::app::ui::shots::shot(
        "develop-subheadings-detail",
        Vec2::new(ADJUSTMENTS_DEFAULT, 760.),
        |e, _| {
            e.core.panels.edit_category = crate::model::panels::EditCategory::Detail;
            let r = e.core.document.edit.setup_mut();
            r.noise_luma = 0.25;
        },
        |e, ctx| {
            draw_panel(ctx, 744., &mut |ui| {
                only_open(ui, &["Detail"]);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    e.controls(ui);
                });
            });
        },
    );

    // Decluttered Crop & Straighten drawer at default adjustments width.
    crate::app::ui::shots::shot(
        "develop-crop-drawer",
        Vec2::new(ADJUSTMENTS_DEFAULT, 360.),
        |e, _| {
            e.view.set_tool(Tool::Crop);
            e.core.document.edit.setup_mut().straighten = -5.34;
        },
        |e, ctx| {
            draw_panel(ctx, 344., &mut |ui| {
                let _l = LabelColumn::enter(
                    ui,
                    crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
                );
                e.ensure_aspect_read();
                e.tool_drawer(ui);
                e.reconcile_view();
            });
        },
    );

    // Color Mixer opening in default Color (swatches) mode with two modified
    // bands so the swatch indicator dots and compact 3-slider layout show.
    crate::app::ui::shots::shot(
        "develop-color-mixer-color",
        Vec2::new(ADJUSTMENTS_DEFAULT, 420.),
        |e, _| {
            e.core.panels.edit_category = crate::model::panels::EditCategory::Color;
            e.view.selected_band = 1; // Orange
            let r = e.core.document.edit.setup_mut();
            r.hsl[1] = [-0.08, 0.14, 0.10];
            r.hsl[5] = [-0.12, -0.18, -0.14];
        },
        |e, ctx| {
            draw_panel(ctx, 404., &mut |ui| {
                only_open(ui, &["Color Mixer"]);
                e.controls(ui);
            });
        },
    );

    // Tone Curve at default adjustments width showing the right-aligned
    // crosshair targeted adjustment button.
    crate::app::ui::shots::shot(
        "develop-tone-curve",
        Vec2::new(ADJUSTMENTS_DEFAULT, 440.),
        |e, _| {
            e.view.parametric_curve = false;
        },
        |e, ctx| {
            draw_panel(ctx, 424., &mut |ui| {
                only_open(ui, &["Tone Curve"]);
                e.controls(ui);
            });
        },
    );
}

/// Pin layout and interaction invariants for the decluttered Crop & Straighten
/// drawer and Color Mixer panel via AccessKit node bounds.
#[test]
fn crop_drawer_and_color_mixer_declutter_invariants() {
    use crate::app::develop::state::Tool;
    use crate::app::develop::tools::crop_tool::{Guide, GuideShow};
    use crate::app::shell::workspace::ADJUSTMENTS_DEFAULT;
    use crate::app::ui::widgets::{LabelColumn, SectionGroup, SectionSide, set_section_open};
    use egui::accesskit::Role;

    // 1. Crop drawer: trailing lock/swap aligned with Aspect dropdown, Ruler
    //    and Auto aligned on the Straighten row above Angle, and Overlay menu
    //    sets both guide and visibility.
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (mut e, _) = editor_with_blue_photo(&ctx, Default::default(), true);
    e.view.set_tool(Tool::Crop);
    let mut time = 0.;
    let mut crop_frame = |e: &mut Editor, events: Vec<egui::Event>| {
        time += 0.05;
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(ADJUSTMENTS_DEFAULT, 600.),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                let _l = LabelColumn::enter(
                    ui,
                    crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
                );
                e.ensure_aspect_read();
                e.tool_drawer(ui);
                e.reconcile_view();
            },
        );
        out.textures_delta.clear();
        out.platform_output.accesskit_update.unwrap()
    };
    crop_frame(&mut e, vec![]);
    let tree = crop_frame(&mut e, vec![]);
    let find_bounds = |role: Role, label: &str| {
        tree.nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() == role && n.label() == Some(label))
            .and_then(|n| n.bounds())
            .unwrap_or_else(|| panic!("missing {role:?} {label:?}"))
    };
    let aspect = find_bounds(Role::ComboBox, "Aspect");
    let lock = find_bounds(Role::Button, "Aspect locked");
    let swap = find_bounds(Role::Button, "Swap portrait and landscape · X");
    assert!(
        aspect.x1 <= lock.x0 && lock.x1 <= swap.x0,
        "Aspect dropdown must precede trailing lock and swap: aspect={aspect:?} lock={lock:?} swap={swap:?}"
    );
    let mid = |b: egui::accesskit::Rect| (b.y0 + b.y1) / 2.;
    assert!((mid(aspect) - mid(lock)).abs() < 1.5);
    assert!((mid(aspect) - mid(swap)).abs() < 1.5);

    let ruler_node = tree
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.role() == Role::Button && n.label() == Some("Ruler"))
        .expect("Ruler button");
    assert_eq!(ruler_node.toggled(), Some(egui::accesskit::Toggled::False));
    let ruler = ruler_node.bounds().unwrap();
    let auto = find_bounds(Role::Button, "Auto");
    let angle = find_bounds(Role::SpinButton, "Angle");
    assert!(
        ruler.x1 <= auto.x0 && (mid(ruler) - mid(auto)).abs() < 1.5,
        "Ruler and Auto must sit side-by-side on Straighten's row: ruler={ruler:?} auto={auto:?}"
    );
    assert!(
        auto.y1 < angle.y0,
        "Straighten tools must sit above Angle slider: auto={auto:?} angle={angle:?}"
    );
    // Arming the Ruler reports toggled=True to AccessKit.
    let [down, up] = press_and_release(Pos2::new(
        (ruler.x0 + ruler.x1) as f32 / 2.,
        (ruler.y0 + ruler.y1) as f32 / 2.,
    ));
    crop_frame(&mut e, down);
    crop_frame(&mut e, up);
    let armed_tree = crop_frame(&mut e, vec![]);
    let armed_ruler = armed_tree
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.role() == Role::Button && n.label() == Some("Ruler"))
        .expect("armed Ruler button");
    assert_eq!(armed_ruler.toggled(), Some(egui::accesskit::Toggled::True));

    // Open Overlay menu and pick Show -> Always.
    let overlay = find_bounds(Role::ComboBox, "Overlay");
    let overlay_center = Pos2::new(
        (overlay.x0 + overlay.x1) as f32 / 2.,
        (overlay.y0 + overlay.y1) as f32 / 2.,
    );
    let [down, up] = press_and_release(overlay_center);
    crop_frame(&mut e, down);
    crop_frame(&mut e, up);
    let open = crop_frame(&mut e, vec![]);
    let always = open
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.role() != Role::ComboBox && n.label() == Some("Always"))
        .and_then(|n| n.bounds())
        .expect("Always item inside Overlay menu");
    let [down, up] = press_and_release(Pos2::new(
        (always.x0 + always.x1) as f32 / 2.,
        (always.y0 + always.y1) as f32 / 2.,
    ));
    crop_frame(&mut e, down);
    crop_frame(&mut e, up);
    crop_frame(&mut e, vec![]);
    assert_eq!(e.view.crop_guides.show(), GuideShow::Always);
    assert_eq!(e.view.crop_guides.guide(), Guide::Thirds);

    // 2. Color Mixer: defaults to Color mode with selected radio states;
    //    switching to HSL and toggling between Hue and All keeps both the Hue
    //    tab and the Color/HSL view switch stationary.
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (mut e, _) = editor_with_blue_photo(&ctx, Default::default(), true);
    assert!(
        e.view.mixer_color,
        "Color Mixer should default to Color mode"
    );
    let mut time = 0.;
    let mut mixer_frame = |e: &mut Editor, events: Vec<egui::Event>| {
        time += 0.05;
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(ADJUSTMENTS_DEFAULT, 800.),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                for name in [
                    "Basic",
                    "Tone Curve",
                    "Color Mixer",
                    "B&W",
                    "Color Grading",
                    "Detail",
                    "Lens Corrections",
                    "Transform",
                    "Effects",
                    "Calibration",
                    "Negative",
                ] {
                    set_section_open(ui, name, name == "Color Mixer");
                }
                e.controls(ui);
            },
        );
        out.textures_delta.clear();
        out.platform_output.accesskit_update.unwrap()
    };
    e.core.panels.edit_category = crate::model::panels::EditCategory::Color;
    mixer_frame(&mut e, vec![]);
    let color_tree = mixer_frame(&mut e, vec![]);
    fn find_radio<'a>(
        tree: &'a egui::accesskit::TreeUpdate,
        label: &str,
    ) -> &'a egui::accesskit::Node {
        tree.nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() == Role::RadioButton && n.label() == Some(label))
            .unwrap_or_else(|| panic!("missing radio {label:?}"))
    }
    assert_eq!(
        find_radio(&color_tree, "Color").toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    assert_eq!(
        find_radio(&color_tree, "HSL").toggled(),
        Some(egui::accesskit::Toggled::False)
    );
    assert_eq!(
        find_radio(&color_tree, "Red").toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    let hsl_btn = find_radio(&color_tree, "HSL").bounds().unwrap();
    let hsl_x_color = hsl_btn.x0;
    let [down, up] = press_and_release(Pos2::new(
        (hsl_btn.x0 + hsl_btn.x1) as f32 / 2.,
        (hsl_btn.y0 + hsl_btn.y1) as f32 / 2.,
    ));
    mixer_frame(&mut e, down);
    mixer_frame(&mut e, up);
    let hsl_tree = mixer_frame(&mut e, vec![]);
    assert!(!e.view.mixer_color);
    assert_eq!(
        find_radio(&hsl_tree, "HSL").toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    assert_eq!(
        find_radio(&hsl_tree, "Hue").toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    let hue_x_single = find_radio(&hsl_tree, "Hue").bounds().unwrap().x0;
    let hsl_x_single = find_radio(&hsl_tree, "HSL").bounds().unwrap().x0;
    assert!(
        (hsl_x_color - hsl_x_single).abs() < 0.5,
        "HSL switch jumped horizontally between Color ({hsl_x_color}) and HSL ({hsl_x_single})"
    );
    let all_btn = find_radio(&hsl_tree, "All").bounds().unwrap();
    let [down, up] = press_and_release(Pos2::new(
        (all_btn.x0 + all_btn.x1) as f32 / 2.,
        (all_btn.y0 + all_btn.y1) as f32 / 2.,
    ));
    mixer_frame(&mut e, down);
    mixer_frame(&mut e, up);
    let all_tree = mixer_frame(&mut e, vec![]);
    assert_eq!(e.view.mixer_adjust, 3);
    assert_eq!(
        find_radio(&all_tree, "All").toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    let hue_x_all = find_radio(&all_tree, "Hue").bounds().unwrap().x0;
    let hsl_x_all = find_radio(&all_tree, "HSL").bounds().unwrap().x0;
    assert!(
        (hue_x_single - hue_x_all).abs() < 0.5,
        "Hue tab jumped horizontally between Hue ({hue_x_single}) and All ({hue_x_all})"
    );
    assert!(
        (hsl_x_single - hsl_x_all).abs() < 0.5,
        "HSL switch jumped horizontally between Hue ({hsl_x_single}) and All ({hsl_x_all})"
    );
}
