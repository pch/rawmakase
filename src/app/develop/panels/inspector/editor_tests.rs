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
    // The frame that closed it still had its items, under the WB preset; a
    // click comes a frame later.
    controls_frame(&ctx, &mut editor, vec![]);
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
    lens_corrections_shot_with(name, m, on, file, None);
}

/// [`lens_corrections_shot`] with Lensfun's database `db` installed and its
/// suggestions on.
fn lens_corrections_shot_with(
    name: &str,
    m: Metadata,
    on: bool,
    file: bool,
    db: Option<std::sync::Arc<crate::lens::lensfun::installed::Installed>>,
) {
    lens_corrections_shot_at(name, m, on, file, db, 340.);
}

/// [`lens_corrections_shot_with`] in a panel `width` wide.
fn lens_corrections_shot_at(
    name: &str,
    m: Metadata,
    on: bool,
    file: bool,
    db: Option<std::sync::Arc<crate::lens::lensfun::installed::Installed>>,
    width: f32,
) {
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
        suggest: db.is_some(),
        db,
        running: None,
        progress: None,
        failure: None,
    };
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
}

/// The Profile part of Lens Corrections in the states people meet with
/// Lensfun's profiles installed: a photo that names no lens, one Lensfun
/// matches, the Lensfun lens chosen, and an imported Adobe profile in use.
#[test]
fn shots_of_the_lens_profile_section() {
    use crate::lens::lensfun::fixture;
    use crate::optics::{LensCorrection, Radial};
    let db = fixture::installed(0.02, 1).get();
    let dng = LensCorrection {
        source: LensCorrection::DNG_OPCODES.into(),
        default_on: true,
        distortion: Radial::new(vec![0., 1.], vec![1., 1.02]),
        ..Default::default()
    };
    let unnamed = Metadata {
        lens_model: String::new(),
        lens: Some(dng),
        ..fixture::photo()
    };
    lens_corrections_shot_with(
        "lens-profile-unnamed",
        unnamed.clone(),
        false,
        true,
        db.clone(),
    );
    // The panel at its narrowest, less its frame's margins.
    let narrowest = crate::app::shell::workspace::ADJUSTMENTS_MIN - 2. * 8.;
    lens_corrections_shot_at(
        "lens-profile-unnamed-narrowest",
        unnamed,
        false,
        true,
        db.clone(),
        narrowest,
    );
    let matched = fixture::photo();
    lens_corrections_shot_with(
        "lens-profile-matched",
        matched.clone(),
        false,
        true,
        db.clone(),
    );
    lens_corrections_shot_with("lens-profile-on", matched, true, true, db.clone());
    let mut adobe = Metadata {
        focal: 35.,
        aperture: 2.,
        width: 6000,
        height: 4000,
        ..sony_photo()
    };
    let lcp = crate::lens::lcp::test_profile(
        "SONY",
        &adobe.lens_model,
        "Adobe (Sony FE 55mm F1.8 ZA)",
        -0.05,
        -0.5,
    );
    adobe.lens_profiles =
        crate::lens::lcp::Library::from_texts([("sony.lcp", lcp.as_str())]).for_photo(&adobe);
    lens_corrections_shot_with("lens-profile-adobe-on", adobe, true, true, db);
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
                    || super::panels::tone_curve::CurveBackdrop {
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
            controls_with_open(e, ui, &["Basic"]);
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
            controls_with_open(e, ui, &["Basic"]);
        },
    );
    assert_fits(
        "Basic (profiles unavailable, no Adobe)",
        |e, _| {
            e.core.document.profile_errors = vec!["a profile that would not read".into(); 12];
        },
        |e, ui| {
            controls_with_open(e, ui, &["Basic"]);
        },
    );
    assert_fits(
        "Tone Curve (Parametric)",
        |e, _| e.view.parametric_curve = true,
        |e, ui| {
            controls_with_open(e, ui, &["Tone Curve"]);
        },
    );
    assert_fits(
        "Tone Curve (Point)",
        |e, _| e.view.parametric_curve = false,
        |e, ui| {
            controls_with_open(e, ui, &["Tone Curve"]);
        },
    );
    assert_fits(
        "Color Mixer (HSL)",
        |e, _| {
            e.view.mixer_tab = MixerTab::Mixer;
            e.view.mixer_color = false;
        },
        |e, ui| {
            controls_with_open(e, ui, &["Color Mixer"]);
        },
    );
    assert_fits(
        "Color Mixer (Color)",
        |e, _| {
            e.view.mixer_tab = MixerTab::Mixer;
            e.view.mixer_color = true;
        },
        |e, ui| {
            controls_with_open(e, ui, &["Color Mixer"]);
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
            controls_with_open(e, ui, &["Color Mixer"]);
        },
    );
    assert_fits(
        "Color Mixer (PointColor empty)",
        |e, _| e.view.mixer_tab = MixerTab::PointColor,
        |e, ui| {
            controls_with_open(e, ui, &["Color Mixer"]);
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
            controls_with_open(e, ui, &["B&W"]);
        },
    );
    assert_fits(
        "Color Grading (3-Way)",
        |_, _| {},
        |e, ui| {
            controls_with_open(e, ui, &["Color Grading"]);
        },
    );
    assert_fits(
        "Detail",
        |_, _| {},
        |e, ui| {
            controls_with_open(e, ui, &["Detail"]);
        },
    );
    assert_fits(
        "Lens Corrections",
        |_, _| {},
        |e, ui| {
            controls_with_open(e, ui, &["Lens Corrections"]);
        },
    );
    assert_fits(
        "Transform",
        |_, _| {},
        |e, ui| {
            controls_with_open(e, ui, &["Transform"]);
        },
    );
    assert_fits(
        "Transform (Guided)",
        |e, _| {
            e.core.document.edit.setup_mut().upright.mode = UprightMode::Guided;
            e.view.set_tool(Tool::Guided);
        },
        |e, ui| {
            controls_with_open(e, ui, &["Transform"]);
        },
    );
    assert_fits(
        "Effects",
        |_, _| {},
        |e, ui| {
            controls_with_open(e, ui, &["Effects"]);
        },
    );
    assert_fits(
        "Calibration",
        |_, _| {},
        |e, ui| {
            controls_with_open(e, ui, &["Calibration"]);
        },
    );
    assert_fits(
        "Negative",
        |_, _| {},
        |e, ui| {
            controls_with_open(e, ui, &["Negative"]);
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

/// Develop's right panel at its narrowest width (`ADJUSTMENTS_MIN`), across the
/// sections and tool drawers whose layouts adapt to it, for `RAWMAKASE_UI_SHOTS`.
#[test]
fn shots_of_the_narrow_adjustments_panel() {
    use crate::app::develop::state::{MixerTab, Tool};
    use crate::app::shell::workspace::ADJUSTMENTS_MIN;
    use crate::app::ui::widgets::{LabelColumn, SectionGroup, SectionSide};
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

    crate::app::ui::shots::shot(
        "narrow-adjustments-basic",
        Vec2::new(ADJUSTMENTS_MIN, 1300.),
        |_, _| {},
        |e, ctx| {
            draw_panel(ctx, 1284., &mut |ui| {
                e.scope_cards(ui, true);
                controls_with_open(e, ui, &["Basic"]);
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
                controls_with_open(e, ui, &["Basic"]);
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
                controls_with_open(e, ui, &["Tone Curve", "Color Mixer"]);
            });
        },
    );

    crate::app::ui::shots::shot(
        "narrow-adjustments-point-color-and-grading",
        Vec2::new(ADJUSTMENTS_MIN, 1300.),
        |e, _| {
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
                controls_with_open(e, ui, &["Color Mixer", "Color Grading"]);
            });
        },
    );

    // Upright's mode on its caption: Auto at the default width, and Guided,
    // with its guides' row, at the narrowest.
    for (name, panel, mode) in [
        (
            "default-adjustments-upright-auto",
            crate::app::shell::workspace::ADJUSTMENTS_DEFAULT,
            crate::model::transform::UprightMode::Auto,
        ),
        (
            "narrow-adjustments-upright-guided",
            ADJUSTMENTS_MIN,
            crate::model::transform::UprightMode::Guided,
        ),
    ] {
        crate::app::ui::shots::shot(
            name,
            Vec2::new(panel, 700.),
            move |e, _| {
                e.core.document.edit.setup_mut().upright.mode = mode;
                if mode == crate::model::transform::UprightMode::Guided {
                    e.view.set_tool(Tool::Guided);
                }
            },
            move |e, ctx| {
                draw_panel_at(ctx, panel, 684., &mut |ui| {
                    controls_with_open(e, ui, &["Transform"]);
                });
            },
        );
    }

    // The mixer's line of tabs and its targeted button, at the narrowest
    // panel and the default.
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
                e.view.mixer_tab = MixerTab::Mixer;
                e.view.mixer_color = false;
            },
            move |e, ctx| {
                draw_panel_at(ctx, panel, 984., &mut |ui| {
                    controls_with_open(e, ui, &["Color Mixer"]);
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
                controls_with_open(e, ui, &["Color Mixer", "Lens Corrections"]);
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
                controls_with_open(e, ui, &["Transform", "Calibration", "Negative"]);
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
    use crate::app::ui::widgets::{SectionGroup, SectionSide};

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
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
                        controls_with_open(&mut e, ui, &["Color Grading"]);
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
    use crate::app::ui::widgets::{LabelColumn, SectionGroup, SectionSide};
    use crate::model::point_color::PointColor;
    use crate::model::transform::UprightMode;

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
                                    controls_with_open(&mut e, ui, &[only]);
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
    use crate::app::ui::widgets::{SectionGroup, SectionSide};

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
                            controls_with_open(&mut e, ui, &["Calibration"]);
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
                            controls_with_open(&mut e, ui, &["Basic"]);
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
/// its switch, and Point Color's range captions end on the label column, as
/// a control row's caption does.
#[test]
fn painted_captions_keep_clear_of_their_controls_at_every_panel_width() {
    use crate::app::develop::state::MixerTab;
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    use crate::app::ui::widgets::{LABEL_GAP, SectionGroup, SectionSide};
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
                        controls_with_open(&mut e, ui, &["Color Mixer", "Lens Corrections"]);
                    });
                },
            );
            out.textures_delta.clear();
            output = Some(out);
        }
        let output = output.unwrap();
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
        let tree = output
            .platform_output
            .accesskit_update
            .as_ref()
            .expect("accessibility is on");
        let switch = labelled(tree, SWITCH_CAPTION)
            .and_then(|n| n.bounds())
            .expect("the file's correction has a switch");
        let caption = painted(SWITCH_CAPTION);
        assert!(
            f64::from(caption.right()) <= switch.x0,
            "the switch caption ends at {:.1}, past its switch at {:.1}, in a {panel} pt panel",
            caption.right(),
            switch.x0
        );
        // From the section's contents' left, where the Adjust caption starts.
        let left = painted("ADJUST").left();
        let caption_end = left + caption_end;
        for range in ["Hue Range", "Sat Range", "Lum Range"] {
            let caption = painted(range);
            assert!(
                (caption.right() - caption_end).abs() <= 1.,
                "{range} ends at {:.1}, not on the label column's {caption_end:.1}, \
                 in a {panel} pt panel",
                caption.right()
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

    for (tool, caption) in [(Tool::Remove, "Spot Removal"), (Tool::RedEye, "Red Eye")] {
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

/// The edit panel on each of its tabs, for a raw photo with edits in Detail and
/// Effects, for judging its hierarchy and spacing ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_edit_panel() {
    use crate::app::develop::panels::inspector::EditTab;
    const HEIGHT: f32 = 1800.;
    for tab in EditTab::ALL {
        crate::app::ui::shots::shot(
            &format!("edit-panel-{}", tab.label().to_lowercase()),
            Vec2::new(340., HEIGHT),
            |e, _| {
                e.core.document.opened_at("/photos/Portrait.ARW".into());
                e.core.document.metadata = Some(Metadata {
                    make: "Sony".into(),
                    model: "ILCE-7M3".into(),
                    lens_model: "FE 55mm F1.8 ZA".into(),
                    iso: 100.,
                    width: 6000,
                    height: 4000,
                    ..Default::default()
                });
                e.refresh_photo_defaults();
                // Edits in Detail and Effects, which their headers and tabs mark.
                e.core.document.edit.change(None, |r| {
                    r.sharpening = 0.6;
                    r.effects.grain = 0.2;
                });
                e.view.edit_tab = tab;
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 320., |ui| {
                    let _side = crate::app::ui::widgets::SectionSide::enter(
                        ui,
                        crate::app::ui::widgets::SectionGroup::DevelopRight,
                    );
                    e.edit_tabs(ui);
                    egui::ScrollArea::vertical()
                        .max_height(HEIGHT)
                        .min_scrolled_height(HEIGHT)
                        .show(ui, |ui| {
                            e.ensure_aspect_read();
                            e.controls(ui);
                            e.reconcile_view();
                        });
                });
            },
        );
    }
}

/// The Color Mixer's Color mode with its first and last swatch chosen, and its
/// Sat tab, at the default and narrowest panel widths, for judging the swatch
/// row against the tab line and the sliders ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_color_mixer() {
    use crate::app::develop::state::MixerTab;
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    let states: [(&str, Option<usize>); 3] =
        [("red", Some(0)), ("magenta", Some(7)), ("sat", None)];
    for (width_name, width) in [
        ("default", ADJUSTMENTS_DEFAULT),
        ("narrow", ADJUSTMENTS_MIN),
    ] {
        for (state, band) in states {
            crate::app::ui::shots::shot(
                &format!("color-mixer-{width_name}-{state}"),
                Vec2::new(width + 20., 420.),
                |e, _| {
                    e.view.mixer_tab = MixerTab::Mixer;
                    match band {
                        Some(i) => {
                            e.view.mixer_color = true;
                            e.view.selected_band = i;
                        }
                        None => {
                            e.view.mixer_color = false;
                            e.view.mixer_adjust = 1;
                        }
                    }
                },
                |e, ctx| {
                    crate::app::ui::shots::panel(ctx, width, |ui| {
                        let _side = crate::app::ui::widgets::SectionSide::enter(
                            ui,
                            crate::app::ui::widgets::SectionGroup::DevelopRight,
                        );
                        controls_with_open(e, ui, &["Color Mixer"]);
                    });
                },
            );
        }
    }
}

/// The Calibration panel, its primaries' Hue and Saturation rails in the Color
/// Mixer's colors: at rest and with every slider moved, at the default and
/// narrowest panel widths ([`crate::app::ui::shots`]).
#[test]
fn shots_of_calibration() {
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    for (width_name, width) in [
        ("default", ADJUSTMENTS_DEFAULT),
        ("narrow", ADJUSTMENTS_MIN),
    ] {
        for edited in [false, true] {
            let state = if edited { "edited" } else { "rest" };
            crate::app::ui::shots::shot(
                &format!("calibration-{width_name}-{state}"),
                Vec2::new(width + 20., 760.),
                |e, _| {
                    if edited {
                        let effects = &mut e.core.document.edit.setup_mut().effects;
                        effects.shadow_tint = 0.3;
                        effects.calibration = [[-0.5, 0.4], [0.6, -0.3], [0.25, 0.8]];
                    }
                },
                |e, ctx| {
                    crate::app::ui::shots::panel(ctx, width, |ui| {
                        let _side = crate::app::ui::widgets::SectionSide::enter(
                            ui,
                            crate::app::ui::widgets::SectionGroup::DevelopRight,
                        );
                        controls_with_open(e, ui, &["Calibration"]);
                    });
                },
            );
        }
    }
}

/// The Color Mixer's Point Color tab: empty, with a shifted swatch, and with
/// its ranges open and Visualize Range on, at the default and narrowest panel
/// widths ([`crate::app::ui::shots`]).
#[test]
fn shots_of_point_color() {
    use crate::app::develop::state::MixerTab;
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    use crate::model::point_color::PointColor;
    for (width_name, width) in [
        ("default", ADJUSTMENTS_DEFAULT),
        ("narrow", ADJUSTMENTS_MIN),
    ] {
        for state in ["empty", "shifted", "ranges", "edited-ranges"] {
            crate::app::ui::shots::shot(
                &format!("point-color-{width_name}-{state}"),
                Vec2::new(width + 20., 640.),
                |e, _| {
                    e.view.mixer_tab = MixerTab::PointColor;
                    if state == "empty" {
                        return;
                    }
                    let mut skin = PointColor::sampled([0.35, 0.45, 0.55]);
                    skin.shift = [0.3, -0.25, 0.2];
                    let points = e.core.document.edit.setup_mut();
                    points.point_colors.push(skin);
                    points
                        .point_colors
                        .push(PointColor::sampled([4., 0.6, 0.4]));
                    e.view.point_color.selected = Some(0);
                    if state == "ranges" {
                        e.view.point_color.ranges = true;
                        e.view.point_color.visualize = true;
                    }
                    if state == "edited-ranges" {
                        let skin = &mut e.core.document.edit.setup_mut().point_colors[0];
                        skin.hue_range[1] = 0.25;
                    }
                },
                |e, ctx| {
                    crate::app::ui::shots::panel(ctx, width, |ui| {
                        let _side = crate::app::ui::widgets::SectionSide::enter(
                            ui,
                            crate::app::ui::widgets::SectionGroup::DevelopRight,
                        );
                        controls_with_open(e, ui, &["Color Mixer"]);
                    });
                },
            );
        }
    }
}

/// The edit panel's tabs at panel widths from the narrowest to the default, one
/// row each, with Detail and Effects edited ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_edit_tabs_by_width() {
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    use crate::app::ui::widgets::TabStyle;
    const WIDTHS: [f32; 5] = [ADJUSTMENTS_MIN, 250., 270., 290., ADJUSTMENTS_DEFAULT];
    for style in TabStyle::ALL {
        let name = match style.key() {
            None => "edit-tabs-by-width".to_string(),
            Some(key) => format!("edit-tabs-by-width-{key}"),
        };
        crate::app::ui::shots::shot(
            &name,
            Vec2::new(ADJUSTMENTS_DEFAULT, 72. * WIDTHS.len() as f32),
            move |e, _| {
                e.core.document.opened_at("/photos/Portrait.ARW".into());
                e.core.document.metadata = Some(Metadata {
                    make: "Sony".into(),
                    model: "ILCE-7M3".into(),
                    iso: 100.,
                    width: 6000,
                    height: 4000,
                    ..Default::default()
                });
                e.refresh_photo_defaults();
                e.core.document.edit.change(None, |r| {
                    r.sharpening = 0.6;
                    r.effects.grain = 0.2;
                });
                e.view.edit_tab = crate::app::develop::panels::inspector::EditTab::Optics;
                e.view.edit_tab_style = style;
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, ADJUSTMENTS_DEFAULT, |ui| {
                    for width in WIDTHS {
                        // The panel's frame takes 8 pt each side.
                        ui.push_id(width as u32, |ui| {
                            ui.allocate_ui(Vec2::new(width - 16., 56.), |ui| {
                                ui.set_width(width - 16.);
                                e.edit_tabs(ui);
                            });
                        });
                        ui.add_space(16.);
                    }
                });
            },
        );
    }
}

/// The accent dots on the edit panel 320 pt wide, by their centres: the
/// 2.5 pt ones the tabs once had, then the 3 pt ones after section titles.
fn edited_dots(ctx: &egui::Context, editor: &mut Editor) -> (Vec<Pos2>, Vec<Pos2>) {
    let accent = crate::app::ui::theme::palette(ctx).accent();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(320., 6000.))),
            ..Default::default()
        },
        |ui| {
            let _side = crate::app::ui::widgets::SectionSide::enter(
                ui,
                crate::app::ui::widgets::SectionGroup::DevelopRight,
            );
            egui::CentralPanel::default().show(ui, |ui| {
                editor.edit_tabs(ui);
                editor.controls(ui);
            });
        },
    );
    output.textures_delta.clear();
    let dots = |radius: f32| -> Vec<Pos2> {
        output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Circle(c) if c.radius == radius && c.fill == accent => Some(c.center),
                _ => None,
            })
            .collect()
    };
    (dots(2.5), dots(3.))
}

/// A panel whose settings differ from the photo's raw defaults has a dot after
/// its title, and only that panel: a raw photo's default sharpening is no edit.
/// Its tab has no dot: the tab row stays plain, and the dot shows once the tab
/// is open.
#[test]
fn an_edited_panel_has_a_dot_after_its_title_but_not_its_tab() {
    use crate::app::develop::panels::inspector::EditTab;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.core.document.opened_at("/photos/Portrait.ARW".into());
    e.core.document.metadata = Some(Metadata {
        make: "Sony".into(),
        model: "ILCE-7M3".into(),
        iso: 100.,
        width: 6000,
        height: 4000,
        ..Default::default()
    });
    e.refresh_photo_defaults();
    e.view.edit_tab = EditTab::Detail;
    assert_eq!(edited_dots(&ctx, &mut e), (vec![], vec![]));
    e.core
        .document
        .edit
        .change(None, |r| r.sharpening = (r.sharpening + 0.2).min(1.5));
    let (tabs, titles) = edited_dots(&ctx, &mut e);
    assert_eq!((tabs.len(), titles.len()), (0, 1), "{tabs:?} {titles:?}");
    e.view.edit_tab = EditTab::Light;
    assert_eq!(
        edited_dots(&ctx, &mut e),
        (vec![], vec![]),
        "Detail isn't drawn on Light, and its tab has no dot"
    );
}

/// The edit panel's tabs each show only their own panels: Light opens on Basic
/// and Tone Curve, and a click on Optics shows Lens Corrections and Transform
/// in their place.
#[test]
fn a_tab_shows_only_its_own_panels() {
    use crate::app::develop::panels::inspector::EditTab;
    use crate::app::testing::press_and_release;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(320., 1600.))),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    e.edit_tabs(ui);
                    e.controls(ui);
                });
            },
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accessibility is on")
    };
    let headers = |tree: &egui::accesskit::TreeUpdate| {
        [
            "Basic",
            "Tone Curve",
            "Color Mixer",
            "Detail",
            "Lens Corrections",
            "Transform",
        ]
        .into_iter()
        .filter(|title| labelled(tree, &format!("Reset {title}")).is_some())
        .collect::<Vec<_>>()
    };
    let tree = frame(&mut e, vec![]);
    assert_eq!(e.view.edit_tab, EditTab::Light);
    assert_eq!(headers(&tree), ["Basic", "Tone Curve"]);
    let optics = labelled(&tree, "Optics").expect("the Optics tab").clone();
    let [down, up] = press_and_release(crate::app::testing::centre(&optics));
    frame(&mut e, down);
    frame(&mut e, up);
    assert_eq!(e.view.edit_tab, EditTab::Optics);
    let tree = frame(&mut e, vec![]);
    assert_eq!(headers(&tree), ["Lens Corrections", "Transform"]);
    assert_eq!(
        labelled(&tree, "Optics").and_then(|n| n.toggled()),
        Some(egui::accesskit::Toggled::True),
        "a screen reader hears Optics as the current tab"
    );
}

/// Tone Curve's Levels folds under its caption: folded while it holds no edit,
/// open once it does, and a click on the caption opens and folds it.
#[test]
fn tone_curve_levels_fold_under_their_caption() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    // Basic folded, so Tone Curve's controls are on screen.
    crate::app::ui::widgets::seed_sections(
        &ctx,
        &["Basic".to_string()].into(),
        &Default::default(),
        &Default::default(),
    );
    let tree = controls_frame(&ctx, &mut e, vec![]);
    assert!(labelled(&tree, "Black point").is_none(), "folded");
    let caption = labelled(&tree, "Levels").expect("the caption").clone();
    click(&ctx, &mut e, &caption);
    let tree = controls_frame(&ctx, &mut e, vec![]);
    assert!(labelled(&tree, "Black point").is_some(), "opened");
    click(&ctx, &mut e, &caption);
    let tree = controls_frame(&ctx, &mut e, vec![]);
    assert!(labelled(&tree, "Black point").is_none(), "folded again");

    // A photo whose edit sets Levels shows them.
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.core.document.edit.change(None, |r| r.midtone = 1.2);
    let tree = controls_frame(&ctx, &mut e, vec![]);
    assert!(
        labelled(&tree, "Black point").is_some(),
        "open with an edit"
    );
}

/// Draws the edit panel with only the sections titled in `open` open, on each
/// tab that holds one of them, a tab's panels below the previous tab's.
fn controls_with_open(e: &mut Editor, ui: &mut egui::Ui, open: &[&str]) {
    use crate::app::develop::panels::inspector::EditTab;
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
    for name in SECTIONS {
        crate::app::ui::widgets::set_section_open(ui, name, open.contains(&name));
    }
    for tab in EditTab::ALL {
        if open.iter().any(|&name| EditTab::showing(name) == tab) {
            e.view.edit_tab = tab;
            e.controls(ui);
        }
    }
}

/// Black & White and HDR are toggles on the Profile caption's line, above its
/// drop-down, sharing a middle, right after the caption's word as a pair,
/// nearer each other than B&W is to the caption; they take no row of their
/// own. White Balance's preset follows its caption's word in the same way,
/// the selector, a tool, alone at the line's end, with Temp right under it.
#[test]
fn black_white_and_hdr_sit_on_the_profile_caption() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.core.document.opened_at("/photos/Portrait.ARW".into());
    e.core.document.metadata = Some(Metadata {
        make: "Sony".into(),
        model: "ILCE-7M3".into(),
        iso: 100.,
        width: 6000,
        height: 4000,
        ..Default::default()
    });
    e.refresh_photo_defaults();
    let mut tree = None;
    for _ in 0..2 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(320., 2000.))),
                ..Default::default()
            },
            |ui| {
                let _side = crate::app::ui::widgets::SectionSide::enter(
                    ui,
                    crate::app::ui::widgets::SectionGroup::DevelopRight,
                );
                egui::CentralPanel::default().show(ui, |ui| {
                    e.edit_tabs(ui);
                    e.controls(ui);
                });
            },
        );
        output.textures_delta.clear();
        tree = output.platform_output.accesskit_update;
    }
    let tree = tree.expect("accesskit is on");
    let bounds = |label: &str| {
        let b = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .and_then(|(_, n)| n.bounds())
            .unwrap_or_else(|| panic!("{label}"));
        Rect::from_min_max(
            Pos2::new(b.x0 as f32, b.y0 as f32),
            Pos2::new(b.x1 as f32, b.y1 as f32),
        )
    };
    let (bw, hdr, profile, browse) = (
        bounds("Black & White"),
        bounds("HDR"),
        bounds("Profile"),
        bounds("Browse looks"),
    );
    assert!(
        (bw.center().y - hdr.center().y).abs() < 0.5,
        "{bw:?} {hdr:?}"
    );
    assert!(bw.right() < hdr.left(), "{bw:?} {hdr:?}");
    assert!(hdr.bottom() <= profile.top(), "{hdr:?} {profile:?}");
    assert!(
        profile.top() - hdr.bottom() < space::L,
        "{hdr:?} {profile:?}"
    );
    // On the left half of the line, where the eye starts, not at its end.
    let middle = (profile.left() + browse.right()) / 2.;
    assert!(
        bw.left() > profile.left() && hdr.right() < middle,
        "{bw:?} {hdr:?} {middle}"
    );
    assert!(
        hdr.left() - bw.right() <= space::XXS + 0.5,
        "{bw:?} {hdr:?}"
    );
    assert!(hdr.right() < browse.left(), "{hdr:?} {browse:?}");
    let (white_balance, selector, temp) = (
        bounds("White balance"),
        bounds("White balance selector"),
        bounds("Temp"),
    );
    assert!(
        (white_balance.height() - crate::app::ui::widgets::CAPTION_TOOL_HEIGHT).abs() < 0.5,
        "{white_balance:?}"
    );
    assert!(white_balance.left() < middle, "{white_balance:?} {middle}");
    // The selector ends the line on its own, well clear of the preset.
    assert!(
        selector.left() - white_balance.right() > space::XL,
        "{white_balance:?} {selector:?}"
    );
    assert!(
        white_balance.bottom() <= temp.top(),
        "{white_balance:?} {temp:?}"
    );
    assert!(
        temp.top() - white_balance.bottom() < space::XXL,
        "{white_balance:?} {temp:?}"
    );
}

/// The top of the Light tab with Black & White and HDR both on, for judging
/// their toggles on the Profile caption ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_profile_caption_toggles_on() {
    const HEIGHT: f32 = 700.;
    crate::app::ui::shots::shot(
        "edit-panel-light-toggles-on",
        Vec2::new(340., HEIGHT),
        |e, _| {
            e.core.document.opened_at("/photos/Portrait.ARW".into());
            e.core.document.metadata = Some(Metadata {
                make: "Sony".into(),
                model: "ILCE-7M3".into(),
                iso: 100.,
                width: 6000,
                height: 4000,
                ..Default::default()
            });
            e.refresh_photo_defaults();
            e.core.document.edit.change(None, |r| {
                r.hdr.enabled = true;
                r.effects.monochrome = true;
            });
        },
        |e, ctx| {
            crate::app::ui::shots::panel(ctx, 320., |ui| {
                let _side = crate::app::ui::widgets::SectionSide::enter(
                    ui,
                    crate::app::ui::widgets::SectionGroup::DevelopRight,
                );
                e.edit_tabs(ui);
                e.controls(ui);
            });
        },
    );
}

/// The community profile offer in each state it shows, one card under
/// another: available, another downloading, downloading, installed, in use,
/// failed, and two profiles for one camera ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_community_profile_offer() {
    use crate::app::develop::profile_download::{Offer, Offered};
    use crate::camera_profiles::catalogue::{Status, catalogue};
    let entries = catalogue().entries();
    let offered = |i: usize, status: Status, in_use: bool, failure: Option<&str>| Offered {
        entry: &entries[i % entries.len()],
        status,
        in_use,
        failure: failure.map(str::to_owned),
    };
    let one = |o: Offered| Offer {
        profiles: vec![o],
        running: None,
    };
    let id = entries[0].profile.id.as_str();
    let offers = [
        one(offered(0, Status::Available, false, None)),
        Offer {
            profiles: vec![offered(0, Status::Available, false, None)],
            running: Some((id, 0.4, true)),
        },
        one(offered(0, Status::Installed("x.dcp".into()), false, None)),
        one(offered(0, Status::Installed("x.dcp".into()), true, None)),
        one(offered(
            0,
            Status::Available,
            false,
            Some("the server answered 503"),
        )),
        Offer {
            profiles: vec![
                offered(0, Status::Available, false, None),
                offered(1, Status::Available, false, None),
            ],
            running: None,
        },
    ];
    crate::app::ui::shots::shot(
        "community-profile-offer",
        Vec2::new(340., 1300.),
        |_, _| {},
        |_, ctx| {
            crate::app::ui::shots::panel(ctx, 320., |ui| {
                let _side = crate::app::ui::widgets::SectionSide::enter(
                    ui,
                    crate::app::ui::widgets::SectionGroup::DevelopRight,
                );
                ui.add_space(space::M);
                for (i, offer) in offers.iter().enumerate() {
                    ui.push_id(i, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(16, 0))
                            .show(ui, |ui| super::profile_offer::card(ui, offer));
                    });
                    ui.add_space(space::L);
                }
            });
        },
    );
}

/// The Color Mixer chooses what its sliders show on one line of tabs under
/// Mixer and Point Color: first Color, where it opens, for one color's
/// three, then Hue, Sat, Lum and All for every color, as the Color and HSL
/// mixers did.
#[test]
fn the_color_mixer_chooses_its_sliders_on_one_line_of_tabs() {
    use crate::app::develop::state::MixerTab;
    use egui::accesskit::Role;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::app::ui::icons::install(&ctx);
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.core.document.opened_at("/photos/Portrait.ARW".into());
    e.core.document.metadata = Some(Metadata {
        make: "Sony".into(),
        model: "ILCE-7M3".into(),
        width: 6000,
        height: 4000,
        ..Default::default()
    });
    e.refresh_photo_defaults();
    e.view.mixer_tab = MixerTab::Mixer;
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(320., 2000.))),
                events,
                ..Default::default()
            },
            |ui| {
                let _side = crate::app::ui::widgets::SectionSide::enter(
                    ui,
                    crate::app::ui::widgets::SectionGroup::DevelopRight,
                );
                egui::CentralPanel::default().show(ui, |ui| {
                    controls_with_open(e, ui, &["Color Mixer"]);
                });
            },
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accesskit is on")
    };
    frame(&mut e, vec![]);
    let tree = frame(&mut e, vec![]);
    let node = |tree: &egui::accesskit::TreeUpdate, label: &str| {
        tree.nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label) && n.role() == Role::RadioButton)
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| panic!("no {label} tab"))
    };
    let tabs: Vec<_> = ["Color", "Hue", "Sat", "Lum", "All"]
        .map(|label| node(&tree, label))
        .into_iter()
        .collect();
    let point_color = centre(&node(&tree, "Point Color"));
    for tab in &tabs {
        assert!((centre(tab).y - centre(&tabs[0]).y).abs() < 0.5);
        assert!(centre(tab).y > point_color.y);
    }
    for pair in tabs.windows(2) {
        assert!(centre(&pair[0]).x < centre(&pair[1]).x);
    }
    assert_eq!(tabs[0].toggled(), Some(egui::accesskit::Toggled::True));
    // The old rows' labels are gone with their rows.
    assert!(!tree.nodes.iter().any(|(_, n)| n.label() == Some("HSL")));
    let click = |e: &mut Editor, at: Pos2| {
        let [down, up] = press_and_release(at);
        frame(e, down);
        frame(e, up);
        frame(e, vec![])
    };
    click(&mut e, centre(&tabs[2]));
    assert!(!e.view.mixer_color);
    assert_eq!(e.view.mixer_adjust, 1);
    click(&mut e, centre(&tabs[0]));
    assert!(e.view.mixer_color);
}

/// The Color Mixer's tab line spans the column, as the Mixer and Point Color
/// switch above it does: Color starts on the switch's left edge and All ends a
/// gap before the targeted button at the line's end. It doesn't stop near the
/// centred swatch track's width, which would stack two rows of nearly the same
/// width.
#[test]
fn the_color_mixer_tabs_span_the_column() {
    use crate::app::develop::state::MixerTab;
    use crate::app::ui::design::space;
    use egui::accesskit::Role;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::app::ui::icons::install(&ctx);
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.core.document.opened_at("/photos/Portrait.ARW".into());
    e.refresh_photo_defaults();
    e.view.mixer_tab = MixerTab::Mixer;
    e.view.mixer_color = true;
    let frame = |e: &mut Editor| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(320., 2000.))),
                ..Default::default()
            },
            |ui| {
                let _side = crate::app::ui::widgets::SectionSide::enter(
                    ui,
                    crate::app::ui::widgets::SectionGroup::DevelopRight,
                );
                egui::CentralPanel::default().show(ui, |ui| {
                    controls_with_open(e, ui, &["Color Mixer"]);
                });
            },
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accesskit is on")
    };
    frame(&mut e);
    let tree = frame(&mut e);
    let bounds = |label: &str| {
        tree.nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label) && n.role() == Role::RadioButton)
            .and_then(|(_, n)| n.bounds())
            .unwrap_or_else(|| panic!("no {label}"))
    };
    // The switch's segments sit inset in its track by space::XXS.
    let switch_left = bounds("Mixer").x0 - space::XXS as f64;
    let switch_right = bounds("Point Color").x1 + space::XXS as f64;
    let color = bounds("Color");
    let all = bounds("All");
    assert!(
        (color.x0 - switch_left).abs() < 0.5,
        "{color:?} {switch_left}"
    );
    // The targeted button is 22 pt and overhangs the column by 4 pt.
    let before_button = switch_right - 18. - space::M as f64;
    assert!(
        (all.x1 - before_button).abs() < 0.5,
        "{all:?} {before_button}"
    );
}

/// Point Color chooses its colors first: Range, its ranges and Visualize Range
/// sit under the swatches, above the Adjust caption and the shifts and
/// Variance under it.
#[test]
fn point_color_chooses_its_colors_above_what_it_does_to_them() {
    use crate::app::develop::state::MixerTab;
    use crate::model::point_color::PointColor;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::app::ui::icons::install(&ctx);
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.core.document.opened_at("/photos/Portrait.ARW".into());
    e.refresh_photo_defaults();
    e.core
        .document
        .edit
        .setup_mut()
        .point_colors
        .push(PointColor::sampled([1., 0.5, 0.5]));
    e.view.mixer_tab = MixerTab::PointColor;
    e.view.point_color.selected = Some(0);
    let frame = |e: &mut Editor| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(320., 2000.))),
                ..Default::default()
            },
            |ui| {
                let _side = crate::app::ui::widgets::SectionSide::enter(
                    ui,
                    crate::app::ui::widgets::SectionGroup::DevelopRight,
                );
                egui::CentralPanel::default().show(ui, |ui| {
                    controls_with_open(e, ui, &["Color Mixer"]);
                });
            },
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accesskit is on")
    };
    frame(&mut e);
    let tree = frame(&mut e);
    let y = |label: &str| {
        tree.nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .map(|(_, n)| centre(n).y)
            .unwrap_or_else(|| panic!("no {label}"))
    };
    let order = [
        "Range",
        "Ranges",
        "Visualize Range",
        "Hue Shift",
        "Sat Shift",
        "Lum Shift",
        "Variance",
    ];
    for pair in order.windows(2) {
        assert!(y(pair[0]) < y(pair[1]), "{} above {}", pair[0], pair[1]);
    }
    // Ranges opens on a click anywhere on its row, its caption included.
    let ranges = tree
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Ranges"))
        .map(|(_, n)| n.bounds().expect("Ranges has bounds"))
        .unwrap();
    assert!(!e.view.point_color.ranges);
    let at = Pos2::new(ranges.x0 as f32 + 10., y("Ranges"));
    for events in press_and_release(at) {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(320., 2000.))),
                events,
                ..Default::default()
            },
            |ui| {
                let _side = crate::app::ui::widgets::SectionSide::enter(
                    ui,
                    crate::app::ui::widgets::SectionGroup::DevelopRight,
                );
                egui::CentralPanel::default().show(ui, |ui| {
                    controls_with_open(&mut e, ui, &["Color Mixer"]);
                });
            },
        );
        output.textures_delta.clear();
    }
    assert!(e.view.point_color.ranges);
}

/// Upright's six modes are one track of two rows under its caption, Update at
/// the caption's end: Off, Auto and Guided over Level, Vertical and Full, in
/// columns, above Constrain Crop. A click on any of them sets the mode.
#[test]
fn upright_shows_its_modes_as_one_track_of_two_rows() {
    use crate::model::transform::UprightMode;
    use egui::accesskit::Role;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::app::ui::icons::install(&ctx);
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.core.document.opened_at("/photos/Portrait.ARW".into());
    e.core.document.metadata = Some(Metadata {
        make: "Sony".into(),
        model: "ILCE-7M3".into(),
        width: 6000,
        height: 4000,
        ..Default::default()
    });
    e.refresh_photo_defaults();
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(320., 2000.))),
                events,
                ..Default::default()
            },
            |ui| {
                let _side = crate::app::ui::widgets::SectionSide::enter(
                    ui,
                    crate::app::ui::widgets::SectionGroup::DevelopRight,
                );
                egui::CentralPanel::default().show(ui, |ui| {
                    controls_with_open(e, ui, &["Transform"]);
                });
            },
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accesskit is on")
    };
    frame(&mut e, vec![]);
    let tree = frame(&mut e, vec![]);
    let find = |label: &str, role: Option<Role>| {
        tree.nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label) && role.is_none_or(|r| n.role() == r))
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| panic!("no {label}"))
    };
    let modes = ["Off", "Auto", "Guided", "Level", "Vertical", "Full"]
        .map(|label| centre(&find(label, Some(Role::RadioButton))));
    let (top, bottom) = modes.split_at(3);
    for (above, below) in top.iter().zip(bottom) {
        assert!((above.x - below.x).abs() < 0.5, "{above:?} {below:?}");
        assert!(above.y < below.y, "{above:?} {below:?}");
    }
    for row in [top, bottom] {
        assert!(
            row.windows(2)
                .all(|p| (p[0].y - p[1].y).abs() < 0.5 && p[0].x < p[1].x)
        );
    }
    let update = centre(&find("Update", None));
    assert!(update.y < top[0].y && update.x > top[2].x - 40.);
    assert!(bottom[0].y < centre(&find("Constrain Crop", None)).y);
    assert_eq!(
        find("Off", Some(Role::RadioButton)).toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    let [down, up] = press_and_release(modes[3]);
    frame(&mut e, down);
    frame(&mut e, up);
    assert_eq!(
        e.core.document.edit.recipe().upright.mode,
        UprightMode::Level
    );
}

/// A right click on an edit tab opens a menu of the tabs' styles. Choosing
/// Icons and Text shows the tabs that way, keeps the current tab, and saves the
/// style in the session for the next launch.
#[test]
fn a_right_click_on_the_tabs_chooses_their_style_kept_in_the_session() -> anyhow::Result<()> {
    use crate::app::develop::panels::inspector::EditTab;
    use crate::app::preferences::session::Session;
    use crate::app::ui::widgets::TabStyle;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("session.json");
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut e = Editor::with_context(&ctx, None, Session::default(), Some(file.clone()));
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(320., 400.))),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| e.edit_tabs(ui));
            },
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accessibility is on")
    };
    let click = |at: Pos2, button: egui::PointerButton| {
        [true, false].map(|pressed| {
            vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        })
    };
    let tree = frame(&mut e, vec![]);
    assert_eq!(e.view.edit_tab_style, TabStyle::Text);
    let color = centre(labelled(&tree, "Color").expect("the Color tab"));
    for events in click(color, egui::PointerButton::Secondary) {
        frame(&mut e, events);
    }
    let tree = frame(&mut e, vec![]);
    for style in TabStyle::ALL {
        assert!(
            labelled(&tree, style.label()).is_some(),
            "{} in the menu",
            style.label()
        );
    }
    let stacked = centre(labelled(&tree, "Icons and Text").expect("Icons and Text"));
    for events in click(stacked, egui::PointerButton::Primary) {
        frame(&mut e, events);
    }
    assert_eq!(e.view.edit_tab_style, TabStyle::IconsAndText);
    assert_eq!(
        e.view.edit_tab,
        EditTab::Light,
        "a right click doesn't choose the tab"
    );
    let saved: Session = serde_json::from_slice(&std::fs::read(&file)?)?;
    assert_eq!(saved.edit_tab_style.as_deref(), Some("icons-and-text"));
    let reopened = Editor::with_context(&ctx, None, saved, None);
    assert_eq!(reopened.view.edit_tab_style, TabStyle::IconsAndText);
    // The default keeps nothing, so older sessions and this one agree.
    let json = serde_json::to_value(Session::default())?;
    assert!(json.get("edit_tab_style").is_none());
    Ok(())
}

/// The menu a right click on the edit tabs opens, with the default checked
/// ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_edit_tabs_style_menu() {
    crate::app::ui::shots::shot_after(
        "edit-tabs-style-menu",
        Vec2::new(340., 200.),
        |_, _| {},
        |e, ctx| {
            crate::app::ui::shots::panel(ctx, 320., |ui| e.edit_tabs(ui));
        },
        |h| {
            use egui_kittest::kittest::Queryable;
            h.get_by_label("Color").click_secondary();
            h.run_steps(4);
        },
    );
}

/// The Tone Curve panel in each state its curve picker leads to, for
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]): the parametric curve, the
/// RGB point curve with and without a point selected, a channel curve with
/// Refine Saturation disabled, and a narrow panel. The parametric and Red
/// curves are edited, so the picker marks them.
#[test]
fn shots_of_the_tone_curve_targets() {
    use crate::app::ui::shots;
    fn recipe() -> crate::model::recipe::Recipe {
        let mut r = crate::model::recipe::Recipe::default();
        r.effects.parametric = [0.2, 0.1, -0.1, -0.25];
        r.effects.channels[0].points = vec![[0., 0.], [0.3, 0.24], [0.7, 0.78], [1., 1.]];
        r
    }
    // A photo's histogram: a broad hump with a second, smaller one in the
    // highlights.
    fn histogram() -> [[u32; 256]; 3] {
        let bin = |i: usize, shift: f32| {
            let x = i as f32 / 255. + shift;
            let hump = |c: f32, w: f32| (-((x - c) / w).powi(2)).exp();
            (4000. * hump(0.35, 0.18) + 2500. * hump(0.72, 0.08) + 200.) as u32
        };
        [0., 0.03, -0.04].map(|shift| std::array::from_fn(|i| bin(i, shift)))
    }
    let draw = |width: f32| {
        // One recipe for every frame, so a click's edit lasts.
        let mut r = recipe();
        move |e: &mut Editor, ctx: &egui::Context| {
            shots::panel(ctx, width, |ui| {
                super::panels::tone_curve::show(
                    ui,
                    &mut Default::default(),
                    &mut r,
                    &mut e.view,
                    || super::panels::tone_curve::CurveBackdrop {
                        histogram: histogram(),
                        hover_rgb: None,
                    },
                    None,
                    &[],
                );
            });
        }
    };
    let size = Vec2::new(300., 565.);
    shots::shot(
        "tone-curve-parametric",
        size,
        |e, _| e.view.parametric_curve = true,
        draw(284.),
    );
    shots::shot(
        "tone-curve-point-rgb",
        size,
        |e, _| e.view.parametric_curve = false,
        draw(284.),
    );
    shots::shot_clicking(
        "tone-curve-point-selected",
        size,
        &["Point curve"],
        None,
        |e, _| e.view.parametric_curve = false,
        draw(284.),
    );
    shots::shot(
        "tone-curve-point-red",
        size,
        |e, _| {
            e.view.parametric_curve = false;
            e.view.selected_curve = 1;
        },
        draw(284.),
    );
    shots::shot(
        "tone-curve-narrow",
        Vec2::new(220., 485.),
        |e, _| e.view.parametric_curve = false,
        draw(204.),
    );
}

/// The Tone Curve's one picker leads to every curve: the parametric curve, then
/// each channel's point curve, with no separate Parametric/Point switch.
#[test]
fn the_tone_curve_picker_switches_between_parametric_and_each_channel() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut view = crate::app::develop::state::ViewState {
        parametric_curve: true,
        ..Default::default()
    };
    let mut recipe = crate::model::recipe::Recipe::default();
    let mut frame = |view: &mut crate::app::develop::state::ViewState, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(300., 1200.))),
                events,
                ..Default::default()
            },
            |ui| {
                super::panels::tone_curve::show(
                    ui,
                    &mut Default::default(),
                    &mut recipe,
                    view,
                    || super::panels::tone_curve::CurveBackdrop {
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
    let pick = |view: &mut crate::app::develop::state::ViewState,
                frame: &mut dyn FnMut(
        &mut crate::app::develop::state::ViewState,
        Vec<egui::Event>,
    ) -> egui::accesskit::TreeUpdate,
                name: &str| {
        let tree = frame(view, vec![]);
        let target = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.role() == egui::accesskit::Role::RadioButton && n.label() == Some(name))
            .unwrap_or_else(|| panic!("no {name} target"))
            .clone();
        for events in press_and_release(centre(&target)) {
            frame(view, events);
        }
        frame(view, vec![])
    };
    let tree = pick(&mut view, &mut frame, "Red");
    assert!(!view.parametric_curve);
    assert_eq!(view.selected_curve, 1);
    assert!(
        tree.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Point curve")),
        "the Red point curve shows"
    );
    pick(&mut view, &mut frame, "Parametric");
    assert!(view.parametric_curve);
    pick(&mut view, &mut frame, "RGB");
    assert!(!view.parametric_curve);
    assert_eq!(view.selected_curve, 0);
}

/// Color Grading's views are centred over the wheels they choose between; and
/// Defringe's color selector, the lens Profile menu and AI Denoise's credit
/// end where White Balance's selector ends, at the end of the slider values.
#[test]
fn grading_views_centre_and_caption_tools_end_on_the_column() {
    use crate::app::develop::panels::inspector::EditTab;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.core.document.opened_at("/photos/Portrait.ARW".into());
    e.core.document.metadata = Some(Metadata {
        make: "Sony".into(),
        model: "ILCE-7M3".into(),
        lens_model: "FE 55mm F1.8 ZA".into(),
        iso: 100.,
        width: 6000,
        height: 4000,
        ..Default::default()
    });
    e.refresh_photo_defaults();
    let frame = |e: &mut Editor, tab: EditTab| {
        e.view.edit_tab = tab;
        let mut tree = None;
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(320., 3000.))),
                    ..Default::default()
                },
                |ui| {
                    let _side = crate::app::ui::widgets::SectionSide::enter(
                        ui,
                        crate::app::ui::widgets::SectionGroup::DevelopRight,
                    );
                    egui::CentralPanel::default().show(ui, |ui| {
                        e.edit_tabs(ui);
                        e.controls(ui);
                    });
                },
            );
            output.textures_delta.clear();
            tree = output.platform_output.accesskit_update;
        }
        tree.expect("accesskit is on")
    };
    let bounds = |tree: &egui::accesskit::TreeUpdate, label: &str| {
        let b = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .and_then(|(_, n)| n.bounds())
            .unwrap_or_else(|| panic!("{label}"));
        Rect::from_min_max(
            Pos2::new(b.x0 as f32, b.y0 as f32),
            Pos2::new(b.x1 as f32, b.y1 as f32),
        )
    };
    // The wheels are centred on the column, as the Color Mixer's full-width
    // Mixer | Point Color switch is, and so is the track.
    let color = frame(&mut e, EditTab::Color);
    let (three_way, global) = (bounds(&color, "3-Way"), bounds(&color, "Global"));
    let column = (bounds(&color, "Mixer").left() + bounds(&color, "Point Color").right()) / 2.;
    assert!(
        ((three_way.left() + global.right()) / 2. - column).abs() < 0.5,
        "{three_way:?} {global:?} {column}"
    );
    let light = frame(&mut e, EditTab::Light);
    let optics = frame(&mut e, EditTab::Optics);
    let detail = frame(&mut e, EditTab::Detail);
    let ends = [
        bounds(&light, "White balance selector").center().x,
        bounds(&optics, "Fringe color selector").center().x,
        bounds(&optics, "Import Adobe lens profiles").center().x,
        bounds(&detail, "ⓘ").center().x,
    ];
    assert!(ends.iter().all(|x| (x - ends[0]).abs() < 0.5), "{ends:?}");
}

/// Point Color's swatches sit on a track centred on the column, as the Color
/// Mixer's colors do, with the dropper just before the track, at the default
/// and narrowest panel widths.
#[test]
fn point_color_swatches_centre_on_the_column_with_the_dropper_before_them() {
    use crate::app::develop::state::MixerTab;
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    use crate::app::ui::design::space;
    use crate::app::ui::widgets::{TRACK_INSET, TRACK_TARGET, target_track_width};
    use crate::model::point_color::{MAX_SWATCHES, PointColor};
    for panel in [ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN] {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut e = Editor::with_context(&ctx, None, Default::default(), None);
        e.view.mixer_tab = MixerTab::PointColor;
        let points = e.core.document.edit.setup_mut();
        points
            .point_colors
            .push(PointColor::sampled([0.35, 0.45, 0.55]));
        let mut tree = None;
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(panel, 2000.))),
                    ..Default::default()
                },
                |ui| {
                    let _side = crate::app::ui::widgets::SectionSide::enter(
                        ui,
                        crate::app::ui::widgets::SectionGroup::DevelopRight,
                    );
                    egui::CentralPanel::default().show(ui, |ui| {
                        controls_with_open(&mut e, ui, &["Color Mixer"]);
                    });
                },
            );
            output.textures_delta.clear();
            tree = output.platform_output.accesskit_update;
        }
        let tree = tree.expect("accesskit is on");
        let bounds = |label: &str| {
            let b = tree
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label))
                .and_then(|(_, n)| n.bounds())
                .unwrap_or_else(|| panic!("no {label:?} at {panel} pt"));
            Rect::from_min_max(
                Pos2::new(b.x0 as f32, b.y0 as f32),
                Pos2::new(b.x1 as f32, b.y1 as f32),
            )
        };
        // The Mixer | Point Color switch spans the column, its segments inset
        // in its track.
        let (column_left, column_right) = (
            bounds("Mixer").left() - space::XXS,
            bounds("Point Color").right() + space::XXS,
        );
        let full = target_track_width(MAX_SWATCHES);
        let first = bounds("Swatch 1");
        // A swatch's rect is its cell, which starts the track's inset in.
        let track_left = first.left() - TRACK_INSET;
        if column_right - column_left >= full + 2. * (22. + space::S) {
            let expected = (column_left + column_right) / 2. - full / 2.;
            assert!(
                (track_left - expected).abs() < 0.5,
                "the track starts at {track_left:.1}, not centred at {expected:.1}, \
                 in a {panel} pt panel"
            );
            assert!((first.width() - TRACK_TARGET.x).abs() < 0.5, "{first:?}");
        }
        let dropper = bounds("Point Color dropper");
        assert!(
            (dropper.right() + space::S - track_left).abs() < 0.5,
            "the dropper ends at {:.1}, not {:.1} before the track at {track_left:.1}, \
             in a {panel} pt panel",
            dropper.right(),
            space::S
        );
        assert!(
            dropper.left() >= column_left - 0.5,
            "the dropper starts at {:.1}, before the column at {column_left:.1}, \
             in a {panel} pt panel",
            dropper.left()
        );
        let last = first.right() + (MAX_SWATCHES - 1) as f32 * first.width();
        assert!(
            last + TRACK_INSET <= column_right + 0.5,
            "the track ends at {:.1}, past the column at {column_right:.1}, in a {panel} pt panel",
            last + TRACK_INSET
        );
        assert!(
            (dropper.center().y - first.center().y).abs() < 0.5,
            "the dropper's middle {:.1} is off the swatches' {:.1}",
            dropper.center().y,
            first.center().y
        );
    }
}

/// Color Grading's views with Shadows and Global edited, in the 3-Way view and
/// with Global's wheel open, at the default and narrowest panel widths, for
/// judging the track against the Tone Curve's ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_color_grading_views() {
    use crate::app::develop::panels::color_grading::GradingView;
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    use crate::edit_session::color_grading::Region;
    for (width_name, width) in [
        ("default", ADJUSTMENTS_DEFAULT),
        ("narrow", ADJUSTMENTS_MIN),
    ] {
        for (state, view) in [
            ("three-way", GradingView::ThreeWay),
            ("global", GradingView::Single(Region::Global)),
        ] {
            crate::app::ui::shots::shot(
                &format!("color-grading-{width_name}-{state}"),
                Vec2::new(width + 20., 160.),
                |e, _| {
                    let r = e.core.document.edit.setup_mut();
                    r.grading[0] = [0.6, 0.3, 0.];
                    r.effects.global_grade = [0.1, 0.2, 0.];
                    e.view.grading = view;
                },
                |e, ctx| {
                    crate::app::ui::shots::panel(ctx, width, |ui| {
                        let _side = crate::app::ui::widgets::SectionSide::enter(
                            ui,
                            crate::app::ui::widgets::SectionGroup::DevelopRight,
                        );
                        controls_with_open(e, ui, &["Color Grading"]);
                    });
                },
            );
        }
    }
}
