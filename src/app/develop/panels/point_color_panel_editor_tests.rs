//! Editor tests of `point_color_panel`: the whole editor driven through its frames.
use crate::app::testing::*;
use crate::app::*;
use eframe::egui::{Pos2, Rect};

#[test]
fn a_swatch_added_while_visualize_range_is_on_is_visualized_at_once() {
    let ctx = egui::Context::default();
    let (mut editor, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    editor.core.panels.edit_category = crate::model::panels::EditCategory::Color;
    editor.view.mixer_tab = crate::app::develop::state::MixerTab::PointColor;
    editor.view.point_color.visualize = true;
    editor
        .view
        .toggle(crate::app::develop::state::Tool::PointColor);
    let sampled = editor.core.document.edit.recipe().clone();
    editor.point_color_sample_ready(None, &sampled, Ok([2., 0.6, 0.3]));
    assert_eq!(editor.view.point_color.selected, Some(0));
    // The render scheduled with the swatch shows its range, with no other change.
    let pending = editor.preview.pending.recipe.as_ref().unwrap();
    assert_eq!(
        pending.point_colors[0].view,
        crate::model::point_color::SwatchView::VisualizeRange
    );
}

#[test]
fn point_colors_dropper_adds_a_selected_swatch_as_one_step_and_visualizes_it() {
    use crate::develop::point_color::SampleRefusal;
    let ctx = egui::Context::default();
    let (mut editor, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    editor.core.panels.edit_category = crate::model::panels::EditCategory::Color;
    editor.view.mixer_tab = crate::app::develop::state::MixerTab::PointColor;
    editor
        .view
        .toggle(crate::app::develop::state::Tool::PointColor);
    assert!(editor.view.picks_color());
    // Sampled off the UI thread; a second click while it runs is ignored.
    let sample = |editor: &mut Editor| {
        editor.start_point_color_sample(0.7, 0.5);
        assert!(editor.core.document.point_color_pick.is_running());
        editor.start_point_color_sample(0.1, 0.5);
        let start = std::time::Instant::now();
        while editor.core.document.point_color_pick.is_running() {
            assert!(start.elapsed().as_secs() < 60, "sampling did not finish");
            std::thread::sleep(std::time::Duration::from_millis(5));
            editor.events(&ctx);
        }
    };
    sample(&mut editor);
    let (steps, applied) = editor.core.document.edit.history().steps();
    assert_eq!(applied, 1);
    assert_eq!(
        (steps[0].name.as_str(), steps[0].value.as_str()),
        ("Point Color", "Add Swatch")
    );
    let swatch = editor.core.document.edit.recipe().point_colors[0];
    // The photo is blue: a hue near 4 sixths of a turn, sampled with default ranges.
    assert!((swatch.source[0] - 4.).abs() < 0.5, "{swatch:?}");
    assert!(swatch.is_valid());
    assert_eq!(editor.view.point_color.selected, Some(0));
    assert_eq!(editor.view.tool(), crate::app::develop::state::Tool::None);
    // The same color again is refused, and changes nothing.
    editor
        .view
        .toggle(crate::app::develop::state::Tool::PointColor);
    sample(&mut editor);
    assert_eq!(
        editor.core.messages.line(),
        SampleRefusal::AlreadySampled.message()
    );
    assert_eq!(editor.core.document.edit.recipe().point_colors.len(), 1);
    // A sample still being taken when the dropper is put away is dropped.
    assert_eq!(
        editor.view.tool(),
        crate::app::develop::state::Tool::PointColor
    );
    in_edit_frame(&ctx, &mut editor, |e| {
        e.start_point_color_sample(0.2, 0.5);
        e.view.toggle(crate::app::develop::state::Tool::PointColor);
    });
    assert!(!editor.core.document.point_color_pick.is_running());
    std::thread::sleep(std::time::Duration::from_millis(200));
    editor.events(&ctx);
    assert_eq!(editor.core.document.edit.recipe().point_colors.len(), 1);
    editor
        .view
        .toggle(crate::app::develop::state::Tool::PointColor);
    // Nor when the Library or Before opens meanwhile: the sample stops at once.
    for leave in [
        (|e: &mut Editor| e.core.module = Module::Library) as fn(&mut Editor),
        |e: &mut Editor| e.view.compare = crate::app::develop::before_after::Compare::BeforeOnly,
    ] {
        in_edit_frame(&ctx, &mut editor, |e| e.start_point_color_sample(0.2, 0.5));
        leave(&mut editor);
        editor.events(&ctx);
        assert!(!editor.core.document.point_color_pick.is_running());
        std::thread::sleep(std::time::Duration::from_millis(200));
        editor.events(&ctx);
        assert_eq!(editor.core.document.edit.recipe().point_colors.len(), 1);
        editor.core.module = Module::Develop;
        editor.view.compare = crate::app::develop::before_after::Compare::Off;
        editor
            .view
            .set_tool(crate::app::develop::state::Tool::PointColor);
    }
    // A sample of a photo edited meanwhile is dropped.
    let mut changed = editor.core.document.edit.recipe().clone();
    changed.exposure = 1.;
    editor.point_color_sample_ready(None, &changed, Ok([2., 0.6, 0.3]));
    assert_eq!(editor.core.document.edit.recipe().point_colors.len(), 1);
    editor.view.set_tool(crate::app::develop::state::Tool::None);
    editor.view.mixer_tab = crate::app::develop::state::MixerTab::Mixer;
    // Visualize Range shows the selected swatch while the tab is open, on a color photo.
    assert_eq!(editor.visualized_swatch(), None);
    editor.core.panels.edit_category = crate::model::panels::EditCategory::Color;
    editor.view.mixer_tab = crate::app::develop::state::MixerTab::PointColor;
    editor.view.point_color.visualize = true;
    editor.view.point_color.ranges = true;
    assert_eq!(editor.visualized_swatch(), Some(0));
    // The whole panel draws, ranges open.
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 1600.))),
            ..Default::default()
        },
        |ui| editor.draw(ui),
    );
    output.textures_delta.clear();
    editor.core.document.edit.setup_mut().effects.monochrome = true;
    assert_eq!(editor.visualized_swatch(), None);
    editor.core.document.edit.setup_mut().effects.monochrome = false;
    // The preview's identity includes it, so a picker never takes it for the photo.
    editor.schedule();
    let pending = editor.preview.pending.recipe.as_ref().unwrap();
    assert_eq!(
        pending.point_colors[0].view,
        crate::model::point_color::SwatchView::VisualizeRange
    );
    assert_ne!(Some(pending), Some(&editor.effective_recipe()));
    // Not in Before, which shows the photo's defaults.
    editor.view.compare = crate::app::develop::before_after::Compare::BeforeOnly;
    assert_eq!(editor.visualized_swatch(), None);
    editor.view.compare = crate::app::develop::before_after::Compare::Off;
    // Not while an eyedropper is out, which samples the photo as it renders.
    editor
        .view
        .toggle(crate::app::develop::state::Tool::Defringe);
    assert_eq!(editor.visualized_swatch(), None);
    assert_eq!(editor.view.loupe_prompt(), "Pick a purple or green fringe");
    editor
        .view
        .toggle(crate::app::develop::state::Tool::PointColor);
    assert_eq!(editor.visualized_swatch(), None);
    assert_eq!(editor.view.loupe_prompt(), "Pick a color to adjust");
    // The dropper goes with the tab: on the Mixer tab a click adds no hidden swatch.
    in_edit_frame(&ctx, &mut editor, |e| {
        e.view.mixer_tab = crate::app::develop::state::MixerTab::Mixer
    });
    assert_eq!(editor.view.tool(), crate::app::develop::state::Tool::None);
    // And leaving the Color category also puts away Point Color and Visualize Range.
    editor.view.mixer_tab = crate::app::develop::state::MixerTab::PointColor;
    editor.view.point_color.visualize = true;
    editor
        .view
        .set_tool(crate::app::develop::state::Tool::PointColor);
    assert_eq!(editor.visualized_swatch(), None);
    in_edit_frame(&ctx, &mut editor, |e| {
        e.set_edit_category(crate::model::panels::EditCategory::Basic);
    });
    assert_eq!(editor.view.tool(), crate::app::develop::state::Tool::None);
    assert_eq!(editor.visualized_swatch(), None);
    editor.set_edit_category(crate::model::panels::EditCategory::Color);
    editor.view.mixer_tab = crate::app::develop::state::MixerTab::PointColor;
    // Nor while a tool's drawer, as Masking's, takes the tab's place.
    assert_eq!(editor.visualized_swatch(), Some(0));
    editor.view.set_tool(crate::app::develop::state::Tool::Mask);
    assert_eq!(editor.visualized_swatch(), None);
    editor.view.set_tool(crate::app::develop::state::Tool::None);
    // Nor in the Library.
    editor.core.module = Module::Library;
    assert_eq!(editor.visualized_swatch(), None);
    editor.core.module = Module::Develop;
    // One History step, which Undo takes back.
    let mut recipe = editor.core.document.edit.recipe().clone();
    assert!(editor.core.document.edit.history_mut().undo(&mut recipe));
    assert!(recipe.point_colors.is_empty());
    assert_eq!(editor.visualized_swatch(), Some(0));
}

#[test]
fn a_swatch_added_while_color_mixer_is_off_turns_it_on() {
    use crate::model::panels::{Panel, PanelState};
    let ctx = egui::Context::default();
    let (mut editor, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    editor
        .core
        .document
        .edit
        .setup_mut()
        .panels
        .set(Panel::ColorMixer, PanelState::Off);
    editor.core.panels.edit_category = crate::model::panels::EditCategory::Color;
    editor.view.mixer_tab = crate::app::develop::state::MixerTab::PointColor;
    editor
        .view
        .toggle(crate::app::develop::state::Tool::PointColor);
    editor.start_point_color_sample(0.7, 0.5);
    let start = std::time::Instant::now();
    while editor.core.document.point_color_pick.is_running() {
        assert!(start.elapsed().as_secs() < 60, "sampling did not finish");
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.events(&ctx);
    }
    assert_eq!(editor.core.document.edit.recipe().point_colors.len(), 1);
    // As a slider moved in a switched-off panel does, so the swatch shows.
    assert_eq!(
        editor
            .core
            .document
            .edit
            .recipe()
            .panels
            .state(Panel::ColorMixer),
        PanelState::On
    );
    editor.undo();
    assert_eq!(
        editor
            .core
            .document
            .edit
            .recipe()
            .panels
            .state(Panel::ColorMixer),
        PanelState::Off
    );
}

#[test]
fn point_color_range_bars_drag_and_double_click_reset() {
    use crate::app::develop::state::MixerTab;
    use crate::app::shell::workspace::ADJUSTMENTS_DEFAULT;
    use crate::app::ui::widgets::{SectionGroup, SectionSide, set_section_open};
    use crate::model::point_color::{PointColor, Range};

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (mut editor, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    editor.core.panels.edit_category = crate::model::panels::EditCategory::Color;
    editor.view.mixer_tab = MixerTab::PointColor;
    let initial = PointColor::sampled([0.6, 0.7, 0.55]);
    editor
        .core
        .document
        .edit
        .setup_mut()
        .point_colors
        .push(initial);
    editor.view.point_color.selected = Some(0);
    editor.view.point_color.ranges = true;

    let run = |editor: &mut Editor, input: egui::RawInput| {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(ADJUSTMENTS_DEFAULT, 1200.),
                )),
                ..input
            },
            |ui| {
                let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                let col =
                    Rect::from_min_size(Pos2::ZERO, Vec2::new(ADJUSTMENTS_DEFAULT - 16., 1200.));
                ui.scope_builder(egui::UiBuilder::new().max_rect(col), |ui| {
                    set_section_open(ui, "Color Mixer", true);
                    editor.controls(ui);
                });
            },
        );
        out.textures_delta.clear();
        out
    };

    let out = run(&mut editor, egui::RawInput::default());
    let tree = out
        .platform_output
        .accesskit_update
        .as_ref()
        .expect("accessibility is on");
    let hue_bounds = tree
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.label().is_some_and(|l| l.starts_with("Hue Range:")))
        .and_then(|n| n.bounds())
        .expect("Hue Range accessible bar");

    // Drag the left outer handle (starting near x0) inward to 20% of the bar.
    let start = Pos2::new(
        hue_bounds.x0 as f32 + 4.,
        (hue_bounds.y0 + hue_bounds.y1) as f32 * 0.5,
    );
    let end = Pos2::new(
        egui::lerp(
            (hue_bounds.x0 as f32 + 4.)..=(hue_bounds.x1 as f32 - 4.),
            0.2,
        ),
        start.y,
    );
    let out = run(
        &mut editor,
        egui::RawInput {
            time: Some(0.05),
            events: vec![
                egui::Event::PointerMoved(start),
                egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
    );
    // Press-down before drag threshold keeps the resize cursor instead of flickering.
    assert_eq!(
        out.platform_output.cursor_icon,
        egui::CursorIcon::ResizeHorizontal
    );
    let _ = run(
        &mut editor,
        egui::RawInput {
            time: Some(0.10),
            events: vec![egui::Event::PointerMoved(end)],
            ..Default::default()
        },
    );
    let before_release =
        editor.core.document.edit.recipe().point_colors[0].range_points(Range::Hue);
    let release_end = Pos2::new(end.x + 6., start.y);
    let _ = run(
        &mut editor,
        egui::RawInput {
            time: Some(0.15),
            events: vec![
                egui::Event::PointerMoved(release_end),
                egui::Event::PointerButton {
                    pos: release_end,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
    );
    let moved = editor.core.document.edit.recipe().point_colors[0].range_points(Range::Hue);
    let expected_release = egui::remap_clamp(
        release_end.x,
        (hue_bounds.x0 as f32 + 5.)..=(hue_bounds.x1 as f32 - 5.),
        0. ..=1.,
    );
    assert!(
        moved[0] > before_release[0] && (moved[0] - expected_release).abs() < 1e-3,
        "release-frame pointer move should advance point 0 from {:.4} to {expected_release:.4}: after={moved:?}",
        before_release[0]
    );
    let (steps, applied) = editor.core.document.edit.history().steps();
    assert_eq!(applied, 1);
    assert_eq!(steps[0].name, "Point Color Hue Range");

    // Aborting a drag with Escape stops without applying that frame's pointer move.
    let before_escape = editor.core.document.edit.recipe().point_colors[0].range_points(Range::Hue);
    let drag_mid = Pos2::new(release_end.x + 10., start.y);
    let further = Pos2::new(release_end.x + 22., start.y);
    let _ = run(
        &mut editor,
        egui::RawInput {
            time: Some(0.20),
            events: vec![
                egui::Event::PointerMoved(release_end),
                egui::Event::PointerButton {
                    pos: release_end,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
    );
    let _ = run(
        &mut editor,
        egui::RawInput {
            time: Some(0.25),
            events: vec![egui::Event::PointerMoved(drag_mid)],
            ..Default::default()
        },
    );
    let at_escape = editor.core.document.edit.recipe().point_colors[0].range_points(Range::Hue);
    assert!(
        at_escape[0] > before_escape[0],
        "drag must cross egui's click threshold before testing Escape abort: before={before_escape:?}, at_escape={at_escape:?}"
    );
    let _ = run(
        &mut editor,
        egui::RawInput {
            time: Some(0.30),
            events: vec![
                egui::Event::PointerMoved(further),
                egui::Event::Key {
                    key: egui::Key::Escape,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
    );
    assert_eq!(
        editor.core.document.edit.recipe().point_colors[0].range_points(Range::Hue),
        at_escape,
        "Escape abort must not apply that frame's moved pointer position (before={before_escape:?})"
    );
    // Release pointer cleanly before the double-click reset below and confirm
    // the release leaves the aborted range untouched.
    let _ = run(
        &mut editor,
        egui::RawInput {
            time: Some(0.35),
            events: vec![egui::Event::PointerButton {
                pos: further,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
    );
    assert_eq!(
        editor.core.document.edit.recipe().point_colors[0].range_points(Range::Hue),
        at_escape,
        "releasing after Escape must leave the range unchanged"
    );

    // Double-clicking the bar resets the range back to the swatch's defaults.
    let center = Pos2::new(
        (hue_bounds.x0 + hue_bounds.x1) as f32 * 0.5,
        (hue_bounds.y0 + hue_bounds.y1) as f32 * 0.5,
    );
    for t in [0.50, 0.60] {
        let _ = run(
            &mut editor,
            egui::RawInput {
                time: Some(t),
                events: vec![
                    egui::Event::PointerMoved(center),
                    egui::Event::PointerButton {
                        pos: center,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos: center,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
        );
    }
    assert_eq!(
        editor.core.document.edit.recipe().point_colors[0].range_points(Range::Hue),
        initial.range_points(Range::Hue)
    );

    // Coincident handles at the left edge ([0, 0, ...]): pressing inside the
    // left edge strip and dragging right must select the movable inner handle.
    let mut low_sat = PointColor::sampled([0.6, 0.14, 0.55]);
    low_sat.saturation_range = [0.0, 0.0, 0.28, 0.83];
    editor.core.document.edit.setup_mut().point_colors[0] = low_sat;
    let out = run(&mut editor, egui::RawInput::default());
    let sat_bounds = out
        .platform_output
        .accesskit_update
        .as_ref()
        .expect("accessibility is on")
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.label().is_some_and(|l| l.starts_with("Sat Range:")))
        .and_then(|n| n.bounds())
        .expect("Sat Range accessible bar");
    // 0.5 pt inside rail.left() (which is hit_area.left() + 4.0) maps to rail_inner left (0.0).
    let edge_press = Pos2::new(
        sat_bounds.x0 as f32 + 4.5,
        (sat_bounds.y0 + sat_bounds.y1) as f32 * 0.5,
    );
    let drag_right = Pos2::new(edge_press.x + 24., edge_press.y);
    let _ = run(
        &mut editor,
        egui::RawInput {
            time: Some(0.80),
            events: vec![
                egui::Event::PointerMoved(edge_press),
                egui::Event::PointerButton {
                    pos: edge_press,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
    );
    // Hold stationary past max_click_duration (0.8 s) so drag_started fires at t == at.
    let _ = run(
        &mut editor,
        egui::RawInput {
            time: Some(1.70),
            events: vec![egui::Event::PointerMoved(edge_press)],
            ..Default::default()
        },
    );
    let _ = run(
        &mut editor,
        egui::RawInput {
            time: Some(1.75),
            events: vec![egui::Event::PointerMoved(drag_right)],
            ..Default::default()
        },
    );
    let _ = run(
        &mut editor,
        egui::RawInput {
            time: Some(1.80),
            events: vec![egui::Event::PointerButton {
                pos: drag_right,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
    );
    let sat_after =
        editor.core.document.edit.recipe().point_colors[0].range_points(Range::Saturation);
    assert!(
        sat_after[1] > 0.05,
        "dragging right after hold from coincident [0, 0, ...] edge handles must move InnerLow: {sat_after:?}"
    );
}

#[test]
fn point_color_range_bars_clear_active_when_disabled_and_hide_crowded_readout() {
    use crate::app::develop::state::MixerTab;
    use crate::app::ui::widgets::{SectionGroup, SectionSide, set_section_open};
    use crate::model::point_color::PointColor;

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (mut editor, _) = editor_with_blue_photo(
        &ctx,
        crate::app::preferences::session::Session::default(),
        true,
    );
    editor.core.panels.edit_category = crate::model::panels::EditCategory::Color;
    editor.view.mixer_tab = MixerTab::PointColor;
    editor
        .core
        .document
        .edit
        .setup_mut()
        .point_colors
        .push(PointColor::sampled([0.6, 0.7, 0.55]));
    editor.view.point_color.selected = Some(0);
    editor.view.point_color.ranges = true;

    let run = |editor: &mut Editor, width: f32, enabled: bool, input: egui::RawInput| {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 1200.))),
                ..input
            },
            |ui| {
                let _side = SectionSide::enter(ui, SectionGroup::DevelopRight);
                let col = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 1200.));
                ui.scope_builder(egui::UiBuilder::new().max_rect(col), |ui| {
                    ui.add_enabled_ui(enabled, |ui| {
                        set_section_open(ui, "Color Mixer", true);
                        editor.controls(ui);
                    });
                });
            },
        );
        out.textures_delta.clear();
        out
    };

    // Narrow enough that "Hue Range" + "0 / 33 / 67 / 100" would collide.
    let out = run(&mut editor, 120., true, egui::RawInput::default());
    let tree = out
        .platform_output
        .accesskit_update
        .as_ref()
        .expect("accessibility is on");
    let hue_bounds = tree
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.label().is_some_and(|l| l.starts_with("Hue Range:")))
        .and_then(|n| n.bounds())
        .expect("Hue Range accessible bar");
    let mid = Pos2::new(
        (hue_bounds.x0 + hue_bounds.x1) as f32 * 0.5,
        (hue_bounds.y0 + hue_bounds.y1) as f32 * 0.5,
    );

    let hovered = run(
        &mut editor,
        120.,
        true,
        egui::RawInput {
            events: vec![egui::Event::PointerMoved(mid)],
            ..Default::default()
        },
    );
    assert_eq!(
        hovered.platform_output.cursor_icon,
        egui::CursorIcon::ResizeHorizontal
    );
    let painted_readout = hovered.shapes.iter().any(|clipped| match &clipped.shape {
        egui::Shape::Text(t) => t.galley.text().contains(" / "),
        _ => false,
    });
    assert!(
        !painted_readout,
        "hover readout must be omitted when it would overlap the caption"
    );

    // Start a real drag while enabled (> 6 pt travel), then disable mid-drag
    // and re-enable without a new press: active handle state must be cleared.
    use crate::model::point_color::Range;
    let initial = editor.core.document.edit.recipe().point_colors[0].range_points(Range::Hue);
    let left_handle = Pos2::new(hue_bounds.x0 as f32 + 4., mid.y);
    let drag_to = Pos2::new(left_handle.x + 12., mid.y);
    let while_disabled = Pos2::new(left_handle.x + 20., mid.y);
    let after_reenable = Pos2::new(left_handle.x + 24., mid.y);
    let _ = run(
        &mut editor,
        120.,
        true,
        egui::RawInput {
            time: Some(0.10),
            events: vec![
                egui::Event::PointerMoved(left_handle),
                egui::Event::PointerButton {
                    pos: left_handle,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
    );
    let _ = run(
        &mut editor,
        120.,
        true,
        egui::RawInput {
            time: Some(0.15),
            events: vec![egui::Event::PointerMoved(drag_to)],
            ..Default::default()
        },
    );
    let moved = editor.core.document.edit.recipe().point_colors[0].range_points(Range::Hue);
    assert!(
        moved[0] > initial[0],
        "drag must start before disabling mid-drag: initial={initial:?}, moved={moved:?}"
    );
    let disabled = run(
        &mut editor,
        120.,
        false,
        egui::RawInput {
            time: Some(0.20),
            events: vec![egui::Event::PointerMoved(while_disabled)],
            ..Default::default()
        },
    );
    assert_ne!(
        disabled.platform_output.cursor_icon,
        egui::CursorIcon::ResizeHorizontal,
        "disabled range bar must not keep an active resize cursor"
    );
    assert_eq!(
        editor.core.document.edit.recipe().point_colors[0].range_points(Range::Hue),
        moved,
        "disabled range bar must not move handles"
    );
    let _ = run(
        &mut editor,
        120.,
        true,
        egui::RawInput {
            time: Some(0.25),
            events: vec![egui::Event::PointerMoved(after_reenable)],
            ..Default::default()
        },
    );
    assert_eq!(
        editor.core.document.edit.recipe().point_colors[0].range_points(Range::Hue),
        moved,
        "re-enabling without a new press must not resume the cleared handle drag"
    );
}

/// Visual shots of Point Color's integrated full-width range bars across
/// default width, narrow width, custom asymmetric ranges, and light theme
/// (`RAWMAKASE_UI_SHOTS`).
#[test]
fn shots_of_point_color_ranges() {
    use crate::app::develop::state::MixerTab;
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    use crate::app::ui::widgets::{SectionGroup, SectionSide, set_section_open};
    use crate::model::point_color::{Handle, PointColor, Range};

    let draw_panel =
        |ctx: &egui::Context, width: f32, height: f32, add: &mut dyn FnMut(&mut egui::Ui)| {
            let inner = width - 2. * 8.;
            let fill =
                crate::app::ui::theme::palette(ctx).tone(crate::app::ui::design::Tone::WINDOW);
            egui::Area::new(egui::Id::new("point-color-ranges-shot"))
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

    let setup_swatches = |e: &mut Editor, modified: bool| {
        let blue = PointColor::sampled([3.8, 0.5, 0.6]);
        let mut ochre = PointColor::sampled([0.6, 0.72, 0.58]);
        if modified {
            ochre.shift = [0.18, 0.25, -0.08];
            ochre.move_handle(Range::Hue, Handle::OuterLow, 0.14);
            ochre.move_handle(Range::Hue, Handle::InnerLow, 0.34);
            ochre.move_handle(Range::Hue, Handle::InnerHigh, 0.66);
            ochre.move_handle(Range::Hue, Handle::OuterHigh, 0.86);
            ochre.move_handle(Range::Saturation, Handle::OuterLow, 0.22);
            ochre.move_handle(Range::Luminance, Handle::OuterHigh, 0.92);
        }
        let r = e.core.document.edit.setup_mut();
        r.point_colors = vec![blue, ochre];
        e.core.panels.edit_category = crate::model::panels::EditCategory::Color;
        e.view.mixer_tab = MixerTab::PointColor;
        e.view.point_color.selected = Some(1);
        e.view.point_color.ranges = true;
    };

    let draw_color_mixer = |e: &mut Editor, ui: &mut egui::Ui| {
        for name in ["Color Mixer", "Color Grading", "Calibration"] {
            set_section_open(ui, name, name == "Color Mixer");
        }
        e.controls(ui);
    };

    crate::app::ui::shots::shot(
        "point-color-ranges-default",
        Vec2::new(ADJUSTMENTS_DEFAULT, 590.),
        |e, _| setup_swatches(e, false),
        |e, ctx| {
            draw_panel(ctx, ADJUSTMENTS_DEFAULT, 574., &mut |ui| {
                draw_color_mixer(e, ui);
            });
        },
    );

    crate::app::ui::shots::shot(
        "point-color-ranges-modified",
        Vec2::new(ADJUSTMENTS_DEFAULT, 590.),
        |e, _| setup_swatches(e, true),
        |e, ctx| {
            draw_panel(ctx, ADJUSTMENTS_DEFAULT, 574., &mut |ui| {
                draw_color_mixer(e, ui);
            });
        },
    );

    crate::app::ui::shots::shot(
        "point-color-ranges-narrow",
        Vec2::new(ADJUSTMENTS_MIN, 590.),
        |e, _| setup_swatches(e, true),
        |e, ctx| {
            draw_panel(ctx, ADJUSTMENTS_MIN, 574., &mut |ui| {
                draw_color_mixer(e, ui);
            });
        },
    );

    crate::app::ui::shots::shot_hovering(
        "point-color-ranges-hover",
        Vec2::new(ADJUSTMENTS_DEFAULT, 590.),
        Some(Pos2::new(120., 376.)),
        |e, _| setup_swatches(e, true),
        |e, ctx| {
            draw_panel(ctx, ADJUSTMENTS_DEFAULT, 574., &mut |ui| {
                draw_color_mixer(e, ui);
            });
        },
    );

    crate::app::ui::shots::shot(
        "point-color-ranges-light",
        Vec2::new(ADJUSTMENTS_DEFAULT, 590.),
        |e, ctx| {
            setup_swatches(e, true);
            let light = <crate::app::ui::theme::Palette as fastframe_theme::Palette>::base(
                fastframe_theme::Base::Light,
            );
            crate::app::ui::theme::apply(ctx, light, &fastframe_text::detect());
        },
        |e, ctx| {
            draw_panel(ctx, ADJUSTMENTS_DEFAULT, 574., &mut |ui| {
                draw_color_mixer(e, ui);
            });
        },
    );
}
