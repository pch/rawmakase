//! Editor tests of Infrared Dust Removal's section of the Remove drawer: the whole
//! editor driven through its frames, the section clicked and dragged where it is
//! drawn, and its states drawn for `RAWMAKASE_UI_SHOTS`.
use crate::app::testing::{centre, press_and_release};
use crate::app::*;
use crate::camera_data::{CameraImage, InfraredPlane, InfraredSlot, Metadata, Source};
use crate::model::infrared_dust::InfraredDust;
use egui::accesskit::{Node, Role, TreeUpdate};
use std::sync::Arc;

const SWITCH: &str = "Remove dust using infrared";
const W: u32 = 320;
const H: u32 = 240;

/// A scan's infrared plane, `W` × `H`: a dark holder 12 samples wide around film,
/// with `specks` (centre and radius) blocking a third of the infrared. `film`
/// false leaves film only in the top left corner, which the analysis refuses.
fn plane(specks: &[([u32; 2], u32)], film: bool) -> InfraredPlane {
    let samples = (0..W * H)
        .map(|i| {
            let (x, y) = (i % W, i / W);
            let holder = x < 12 || y < 12 || x >= W - 12 || y >= H - 12;
            if holder || (!film && (x > W / 3 || y > H / 3)) {
                return 2000;
            }
            let speck = specks.iter().any(|([cx, cy], r)| {
                (x as f32 - *cx as f32).hypot(y as f32 - *cy as f32) <= *r as f32
            });
            if speck { 40000 } else { 60000 }
        })
        .collect();
    InfraredPlane::new(W, H, samples).unwrap()
}

/// A rendered scan, `W` × `H`, with `plane` as its infrared when there is one.
fn scan(plane: Option<InfraredPlane>) -> Arc<CameraImage> {
    let image = CameraImage {
        recovered: Default::default(),
        width: W,
        height: H,
        pixels: vec![[0.3; 3]; (W * H) as usize].into(),
        metadata: Metadata {
            width: W,
            height: H,
            source: Source::Rendered,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            has_infrared: plane.is_some(),
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: plane
            .map(|p| InfraredSlot::new(Arc::new(p)))
            .unwrap_or_default(),
    };
    Arc::new(
        crate::develop::quality::with_recovered(image, rawmakase_cancel::Cancel::NEVER).unwrap(),
    )
}

/// An editor in Develop with `image` open and the Remove tool's drawer showing.
fn editor_with(ctx: &egui::Context, image: Arc<CameraImage>) -> Editor {
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut editor = Editor::with_context(ctx, None, Default::default(), None);
    editor.core.module = Module::Develop;
    editor.core.document.metadata = Some(image.metadata.clone());
    editor.core.document.set_image(image);
    editor
        .view
        .set_tool(crate::app::develop::state::Tool::Remove);
    editor
}

/// The accessibility tree of `editor`'s tool drawer, drawn as Develop's right panel
/// holds it, in a frame given `events`.
fn controls_frame(
    ctx: &egui::Context,
    editor: &mut Editor,
    events: Vec<egui::Event>,
) -> TreeUpdate {
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(340., 900.),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| in_drawer(editor, ui));
        },
    );
    output.textures_delta.clear();
    output
        .platform_output
        .accesskit_update
        .expect("accessibility is on")
}

/// Draws `editor`'s tool drawer in `ui` as Develop's right panel holds it.
fn in_drawer(editor: &mut Editor, ui: &mut egui::Ui) {
    let _side = crate::app::ui::widgets::SectionSide::enter(
        ui,
        crate::app::ui::widgets::SectionGroup::DevelopRight,
    );
    let _labels = crate::app::ui::widgets::LabelColumn::enter(
        ui,
        crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
    );
    editor.ensure_aspect_read();
    editor.tool_drawer(ui);
    editor.reconcile_view();
}

fn node(update: &TreeUpdate, role: Role, label: &str) -> Option<Node> {
    update
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| {
            n.role() == role
                && (n.label() == Some(label) || n.value() == Some(label))
                && n.bounds().is_some()
        })
        .cloned()
}

/// The last History step applied: its name, value, and how many are applied.
fn last_step(editor: &Editor) -> (String, String, usize) {
    let (steps, applied) = editor.core.document.edit.history().steps();
    match applied {
        0 => (String::new(), String::new(), 0),
        _ => {
            let step = steps[applied - 1];
            (step.name.clone(), step.value.clone(), applied)
        }
    }
}

/// The section shows only for a photo with an infrared plane.
#[test]
fn the_section_shows_only_for_a_scan_with_infrared() {
    let ctx = egui::Context::default();
    let mut plain = editor_with(&ctx, scan(None));
    let shown = controls_frame(&ctx, &mut plain, vec![]);
    assert!(node(&shown, Role::CheckBox, SWITCH).is_none());
    assert!(node(&shown, Role::CheckBox, "Show detected dust").is_none());
    let mut infrared = editor_with(&ctx, scan(Some(plane(&[], true))));
    let shown = controls_frame(&ctx, &mut infrared, vec![]);
    assert!(node(&shown, Role::CheckBox, SWITCH).is_some());
}

/// The switch is one History step, named for the removal and whether it turned on;
/// Undo takes it back. A Sensitivity drag over several frames is one step too, as
/// other sliders' are; Show Detected Dust, the view's, is none.
#[test]
fn the_switch_and_a_sensitivity_drag_are_one_step_each() {
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, scan(Some(plane(&[], true))));
    let shown = controls_frame(&ctx, &mut editor, vec![]);
    let switch = node(&shown, Role::CheckBox, SWITCH).expect("the switch");
    let [down, up] = press_and_release(centre(&switch));
    controls_frame(&ctx, &mut editor, down);
    controls_frame(&ctx, &mut editor, up);
    assert!(editor.core.document.edit.recipe().infrared_dust.enabled);
    assert_eq!(
        last_step(&editor),
        ("Infrared Dust Removal".into(), "On".into(), 1)
    );
    editor.undo();
    assert!(!editor.core.document.edit.recipe().infrared_dust.enabled);
    editor.redo();
    assert!(editor.core.document.edit.recipe().infrared_dust.enabled);

    let shown = controls_frame(&ctx, &mut editor, vec![]);
    let slider = node(&shown, Role::SpinButton, "Sensitivity").expect("the slider");
    let from = centre(&slider);
    let press = |at: egui::Pos2, pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    controls_frame(
        &ctx,
        &mut editor,
        vec![egui::Event::PointerMoved(from), press(from, true)],
    );
    for step in 1..=4 {
        let at = from + egui::vec2(12. * step as f32, 0.);
        controls_frame(&ctx, &mut editor, vec![egui::Event::PointerMoved(at)]);
    }
    let end = from + egui::vec2(48., 0.);
    controls_frame(&ctx, &mut editor, vec![press(end, false)]);
    controls_frame(&ctx, &mut editor, vec![]);
    let dust = editor.core.document.edit.recipe().infrared_dust.clone();
    assert!(dust.enabled && dust.sensitivity > 55., "{dust:?}");
    let (name, _, applied) = last_step(&editor);
    assert_eq!((name.as_str(), applied), ("Infrared Dust Sensitivity", 2));
    editor.undo();
    assert_eq!(
        editor.core.document.edit.recipe().infrared_dust,
        InfraredDust::new(true, 50.)
    );

    let shown = controls_frame(&ctx, &mut editor, vec![]);
    let show = node(&shown, Role::CheckBox, "Show detected dust").expect("the checkbox");
    let [down, up] = press_and_release(centre(&show));
    controls_frame(&ctx, &mut editor, down);
    controls_frame(&ctx, &mut editor, up);
    assert!(editor.view.retouch.show_dust);
    assert_eq!(last_step(&editor).2, 1);
}

/// The switch's label sits on the switch's middle, and the switch, the checkbox
/// below and the status line start at one left edge.
#[test]
fn the_switch_sits_on_its_labels_middle_and_the_section_on_one_edge() {
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, scan(Some(plane(&[], true))));
    let shown = controls_frame(&ctx, &mut editor, vec![]);
    let bounds = |role, label: &str| {
        node(&shown, role, label)
            .unwrap_or_else(|| panic!("no {label}"))
            .bounds()
            .unwrap()
    };
    let switch = bounds(Role::CheckBox, SWITCH);
    let label = bounds(Role::Label, SWITCH);
    let middle = |b: egui::accesskit::Rect| (b.y0 + b.y1) / 2.;
    assert!(
        (middle(switch) - middle(label)).abs() <= 1.,
        "switch {switch:?} label {label:?}"
    );
    let show = bounds(Role::CheckBox, "Show detected dust");
    let status = bounds(
        Role::Label,
        "Turn on to remove dust using the infrared scan.",
    );
    assert!((switch.x0 - show.x0).abs() <= 1., "{switch:?} {show:?}");
    assert!((switch.x0 - status.x0).abs() <= 1., "{switch:?} {status:?}");
}

/// The section keeps its switch, captions and checkbox inside the drawer and
/// apart from each other at every width of Develop's right panel, its long
/// captions wrapping in a narrow one.
#[test]
fn the_section_fits_every_panel_width() {
    use crate::app::shell::workspace::{ADJUSTMENTS_DEFAULT, ADJUSTMENTS_MIN};
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, scan(Some(plane(&[], true))));
    let mut crowded = Vec::new();
    for panel in ADJUSTMENTS_MIN as u32..=ADJUSTMENTS_DEFAULT as u32 {
        // The panel less its frame's margins on both sides.
        let width = panel as f32 - 2. * 8.;
        let mut tree = None;
        for _ in 0..3 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800., 900.),
                    )),
                    ..Default::default()
                },
                |ui| {
                    let column =
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 900.));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                        in_drawer(&mut editor, ui)
                    });
                },
            );
            output.textures_delta.clear();
            tree = output.platform_output.accesskit_update;
        }
        let tree = tree.expect("accessibility is on");
        crowded.extend(
            crate::app::testing::crowded_controls(&tree, width)
                .into_iter()
                .map(|c| format!("{panel} pt: {c}")),
        );
    }
    crowded.truncate(8);
    assert!(crowded.is_empty(), "{}", crowded.join("\n"));
}

/// The files of the section and of Show Detected Dust's overlay that asked for a
/// frame while `editor`'s drawer and the overlay over a `W` × `H` photo were drawn.
fn dust_repaints(ctx: &egui::Context, editor: &mut Editor) -> Vec<String> {
    let mut causes = Vec::new();
    // egui hands a pass the requests the pass before it made.
    for _ in 0..2 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(340. + W as f32, 900.),
                )),
                ..Default::default()
            },
            |ui| {
                causes = ui.ctx().repaint_causes();
                let photo =
                    egui::Rect::from_min_size(egui::pos2(340., 0.), egui::vec2(W as f32, H as f32));
                let response = ui.allocate_rect(photo, egui::Sense::click_and_drag());
                editor.retouch_overlay(ui, &response, photo);
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(340., 900.),
                    )),
                    |ui| in_drawer(editor, ui),
                );
            },
        );
        output.textures_delta.clear();
    }
    causes
        .iter()
        .map(|cause| cause.file.to_string())
        .filter(|file| file.ends_with("retouch_tool.rs") || file.ends_with("infrared_dust.rs"))
        .collect()
}

/// Show Detected Dust on a photo the removal doesn't apply to (one without a plane,
/// its edit pasted from a scan's) draws nothing and asks for no frame, as nothing
/// will ever be found in it, and heals nothing.
#[test]
fn show_detected_dust_on_a_photo_without_a_plane_asks_for_nothing() {
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, scan(None));
    editor.core.document.edit.setup_mut().infrared_dust = InfraredDust::new(true, 50.);
    editor.view.retouch.show_dust = true;
    assert_eq!(dust_repaints(&ctx, &mut editor), Vec::<String>::new());
    assert!(!editor.core.document.infrared_heal.is_running());
}

/// While the edit's render is finding the dust, the section and Show Detected Dust
/// wait for it to land, which asks for the frame that shows it: they ask for no
/// frames on a timer, and start no heal of their own.
#[test]
fn while_the_edits_render_finds_the_dust_nothing_polls() {
    let ctx = egui::Context::default();
    let mut editor = editor_with(&ctx, scan(Some(plane(&[([160, 120], 5)], true))));
    editor.core.document.edit.setup_mut().infrared_dust = InfraredDust::new(true, 50.);
    editor.view.retouch.show_dust = true;
    editor.preview.task.start();
    assert_eq!(dust_repaints(&ctx, &mut editor), Vec::<String>::new());
    assert!(!editor.core.document.infrared_heal.is_running());
}

/// With nothing rendering the edit's sensitivity (Before rendered another, and
/// After's frame came from its cache), the section has the scan healed at the
/// edit's sensitivity off the interface's thread, and says what it found once that
/// is done, in place of finding it forever.
#[test]
fn the_section_has_the_scan_healed_when_no_render_will() {
    const FINDING: &str = "Finding dust…";
    let ctx = egui::Context::default();
    let image = scan(Some(plane(&[([160, 120], 5)], true)));
    let mut editor = editor_with(&ctx, image.clone());
    editor.core.document.edit.setup_mut().infrared_dust = InfraredDust::new(true, 80.);
    let mut before = editor.core.document.edit.recipe().clone();
    before.infrared_dust.sensitivity = 50.;
    crate::develop::quality::prepare_source(&image, &before, rawmakase_cancel::Cancel::NEVER)
        .unwrap();
    let shown = controls_frame(&ctx, &mut editor, vec![]);
    assert!(node(&shown, Role::Label, FINDING).is_some());
    assert!(
        editor.core.document.infrared_heal.is_running(),
        "no heal started"
    );
    let started = std::time::Instant::now();
    while editor.core.document.infrared_heal.is_running() {
        assert!(started.elapsed().as_secs() < 60, "the heal never finished");
        std::thread::sleep(std::time::Duration::from_millis(5));
        editor.events(&ctx);
    }
    let shown = controls_frame(&ctx, &mut editor, vec![]);
    assert!(
        node(&shown, Role::Label, FINDING).is_none(),
        "still finding"
    );
}

/// What the section says in each state, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]): a photo without a plane (no section), the removal
/// off (Sensitivity disabled), on while finding, on with what it healed, on with
/// nothing found, and on with a plane or a mask it refused.
#[test]
fn shots_of_infrared_dust_removal() {
    use crate::develop::retouch::infrared::found;
    let specks = [([100, 80], 4), ([200, 150], 3), ([250, 60], 2)];
    let lattice: Vec<([u32; 2], u32)> = (0..36)
        .flat_map(|i| (0..26).map(move |j| ([16 + 8 * i, 16 + 8 * j], 2)))
        .collect();
    let states: [(&str, Option<InfraredPlane>, Option<bool>); 7] = [
        ("infrared-dust-absent", None, None),
        ("infrared-dust-off", Some(plane(&specks, true)), Some(false)),
        ("infrared-dust-finding", Some(plane(&specks, true)), None),
        (
            "infrared-dust-healed",
            Some(plane(&specks, true)),
            Some(true),
        ),
        (
            "infrared-dust-none-found",
            Some(plane(&[], true)),
            Some(true),
        ),
        ("infrared-dust-refused", Some(plane(&[], false)), Some(true)),
        (
            "infrared-dust-too-much",
            Some(plane(&lattice, true)),
            Some(true),
        ),
    ];
    for (name, plane, rendered) in states {
        crate::app::ui::shots::shot(
            name,
            egui::Vec2::new(340., 560.),
            move |e, _| {
                let image = scan(plane);
                let on = rendered != Some(false) && image.metadata.has_infrared;
                e.core.module = Module::Develop;
                e.core.document.metadata = Some(image.metadata.clone());
                e.core.document.set_image(image.clone());
                e.core.document.edit.setup_mut().infrared_dust.enabled = on;
                e.view.retouch.show_dust = on;
                e.view.set_tool(crate::app::develop::state::Tool::Remove);
                if rendered.is_none() && on {
                    // Still finding: the edit's render, which heals it, under way.
                    e.preview.task.start();
                }
                if rendered == Some(true) {
                    // As the render worker heals it before the drawer reads it.
                    let recipe = e.core.document.edit.recipe().clone();
                    crate::develop::render_fitted(
                        &image,
                        &recipe,
                        64,
                        rawmakase_cancel::Cancel::NEVER,
                    )
                    .unwrap();
                    assert!(found(&image, &recipe.infrared_dust).is_some());
                }
            },
            draw_drawer,
        );
    }
    // At the narrowest panel, where the switch's caption wraps.
    crate::app::ui::shots::shot(
        "infrared-dust-narrow",
        egui::Vec2::new(crate::app::shell::workspace::ADJUSTMENTS_MIN, 560.),
        |e, _| {
            let image = scan(Some(plane(&[], true)));
            e.core.module = Module::Develop;
            e.core.document.metadata = Some(image.metadata.clone());
            e.core.document.set_image(image);
            e.view.set_tool(crate::app::develop::state::Tool::Remove);
        },
        |e, ctx| draw_drawer_in(e, ctx, crate::app::shell::workspace::ADJUSTMENTS_MIN),
    );
}

/// Draws the Remove drawer as the adjustments panel holds it.
fn draw_drawer(e: &mut Editor, ctx: &egui::Context) {
    draw_drawer_in(e, ctx, 340.);
}

/// Draws the Remove drawer as an adjustments panel `panel` wide holds it.
fn draw_drawer_in(e: &mut Editor, ctx: &egui::Context, panel: f32) {
    let fill = crate::app::ui::theme::palette(ctx).tone(crate::app::ui::design::Tone::WINDOW);
    egui::Area::new(egui::Id::new("shot-panel"))
        .fixed_pos(egui::Pos2::ZERO)
        .show(ctx, |ui| {
            egui::Frame::side_top_panel(&ctx.global_style())
                .fill(fill)
                .show(ui, |ui| {
                    let size = egui::Vec2::new(panel - 20., 540.);
                    ui.set_min_size(size);
                    ui.set_max_size(size);
                    in_drawer(e, ui);
                });
        });
}

/// Holding Sensitivity's label shows the photo at the default sensitivity until it
/// is released, as every slider label does, and edits nothing: no History step, no
/// unsaved change, the edit's sensitivity kept. Drawn as the app draws the drawer,
/// inside Develop's peek scope.
#[test]
fn holding_sensitivitys_label_shows_the_default_and_edits_nothing() {
    use crate::app::ui::widgets::LABEL_CLICK;
    let ctx = egui::Context::default();
    let mut e = editor_with(&ctx, scan(Some(plane(&[], true))));
    e.onboarding.visible = false;
    e.core.document.edit.setup_mut().infrared_dust = InfraredDust::new(true, 80.);
    let mut time = 0.;
    let mut frame = |e: &mut Editor, after: f64, events: Vec<egui::Event>| {
        time += after;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1200., 1600.),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.unwrap()
    };
    frame(&mut e, 0.1, vec![]);
    let tree = frame(&mut e, 0.1, vec![]);
    let slider = node(&tree, Role::SpinButton, "Sensitivity").expect("the slider");
    // The label: the start of the row the value sits at the end of.
    let value = slider.bounds().unwrap();
    let row = tree
        .nodes
        .iter()
        .filter_map(|(_, n)| n.bounds())
        .filter(|b| b.y0 == value.y0 && b.x1 < value.x0)
        .min_by(|a, b| a.x0.total_cmp(&b.x0))
        .expect("the label's row");
    let at = egui::pos2(row.x0 as f32 + 10., ((row.y0 + row.y1) / 2.) as f32);
    let [down, up] = press_and_release(at);
    frame(&mut e, 0.01, down);
    frame(&mut e, LABEL_CLICK + 0.05, vec![]);
    frame(&mut e, 0.1, vec![]);
    assert_eq!(
        e.effective_recipe().infrared_dust.sensitivity,
        50.,
        "the default shows while held"
    );
    assert_eq!(e.core.document.edit.recipe().infrared_dust.sensitivity, 80.);
    frame(&mut e, 0.5, vec![]);
    frame(&mut e, 0.01, up);
    frame(&mut e, 0.1, vec![]);
    assert_eq!(e.effective_recipe().infrared_dust.sensitivity, 80.);
    assert_eq!(e.core.document.edit.recipe().infrared_dust.sensitivity, 80.);
    assert!(!e.core.document.edit.history().can_undo());
    assert!(!e.core.document.edit.save_state().needs_save());
}
