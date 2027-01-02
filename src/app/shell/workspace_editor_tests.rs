//! Editor tests of `workspace`: the whole editor driven through its frames.
use crate::app::testing::*;
use crate::app::*;
use crate::camera_data::Metadata;
use eframe::egui::{Pos2, Rect};

#[test]
fn rail_switches_single_right_panel_one_to_one_between_edit_tools_and_tabs() {
    // The right rail switches the single right panel 1:1 between Edit sliders,
    // canvas tool drawers, and Presets / Looks / History.
    use crate::app::develop::panels::side_tabs::{edit_id, rail_id, tray_id};
    use crate::app::shell::panels::{DevelopTab, WorkspacePanel};
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    let tabs_drawn = |ctx: &egui::Context| ctx.read_response(tray_id()).is_some();
    let click = |e: &mut Editor, id: egui::Id| {
        let at = ctx
            .read_response(id)
            .expect("the rail's button")
            .rect
            .center();
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        panel_frame(e, vec![egui::Event::PointerMoved(at)], FocusedButton::No);
        panel_frame(e, vec![button(true)], FocusedButton::No);
        panel_frame(e, vec![button(false)], FocusedButton::No);
        for _ in 0..2 {
            panel_frame(e, vec![], FocusedButton::No);
        }
    };
    for _ in 0..3 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    // Develop starts on Edit sliders, not Presets.
    assert!(!tabs_drawn(&ctx));
    assert!(!e.panel_shown(WorkspacePanel::Presets));
    // Clicking Presets replaces Edit with Presets inside the single right panel.
    click(&mut e, rail_id(DevelopTab::Presets));
    assert_eq!(e.core.panels.develop_tab, DevelopTab::Presets);
    assert!(tabs_drawn(&ctx));
    // Clicking History switches tabs in place.
    click(&mut e, rail_id(DevelopTab::History));
    assert_eq!(e.core.panels.develop_tab, DevelopTab::History);
    assert!(tabs_drawn(&ctx));
    // Opening a canvas tool replaces the tab with the tool drawer.
    e.view.set_tool(crate::app::develop::state::Tool::Crop);
    for _ in 0..2 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    assert!(!tabs_drawn(&ctx));
    assert_eq!(e.view.tool(), crate::app::develop::state::Tool::Crop);
    // Clicking History on the rail closes Crop and shows History.
    click(&mut e, rail_id(DevelopTab::History));
    assert_eq!(e.view.tool(), crate::app::develop::state::Tool::None);
    assert_eq!(e.core.panels.develop_tab, DevelopTab::History);
    assert!(tabs_drawn(&ctx));
    // Clicking Edit returns cleanly from History back to Edit sliders.
    click(&mut e, edit_id());
    assert!(!tabs_drawn(&ctx));
    assert!(e.panel_shown(WorkspacePanel::Adjustments));
}

/// Leaving Masking by the rail's Edit button drops the shape waiting to be
/// drawn, as Done does.
#[test]
fn the_rails_edit_button_drops_a_waiting_gradient() {
    use crate::app::develop::panels::side_tabs::edit_id;
    use crate::app::develop::state::Tool;
    use crate::app::develop::tools::mask_tool::Kind;
    use crate::app::shell::panels::{PanelChange, WorkspacePanel};
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    assert!(e.change_panels(PanelChange::Toggle(WorkspacePanel::Left)));
    e.view.set_tool(Tool::Mask);
    for _ in 0..3 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    in_edit_frame(&ctx, &mut e, |e| e.create_mask(Kind::Linear, None));
    assert!(e.view.masking.is_placing());
    let at = ctx
        .read_response(edit_id())
        .expect("the rail's Edit button")
        .rect
        .center();
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    panel_frame(
        &mut e,
        vec![egui::Event::PointerMoved(at)],
        FocusedButton::No,
    );
    panel_frame(&mut e, vec![button(true)], FocusedButton::No);
    panel_frame(&mut e, vec![button(false)], FocusedButton::No);
    assert_eq!(e.view.tool(), Tool::None, "Masking closed");
    assert!(!e.view.masking.is_placing(), "the gradient is dropped");
}

#[test]
fn presets_view_fits_inside_right_panel_without_crowding_the_photo() {
    use crate::app::develop::panels::side_tabs::{edit_id, rail_id, tray_id};
    use crate::app::shell::panels::{DevelopTab, WorkspacePanel};
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    for _ in 0..3 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    let btn = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    // Open Presets on a 1200-point window with the universal left sidebar open.
    let pre_at = ctx
        .read_response(rail_id(DevelopTab::Presets))
        .expect("Presets rail button")
        .rect
        .center();
    panel_frame(
        &mut e,
        vec![egui::Event::PointerMoved(pre_at)],
        FocusedButton::No,
    );
    panel_frame(&mut e, vec![btn(pre_at, true)], FocusedButton::No);
    panel_frame(&mut e, vec![btn(pre_at, false)], FocusedButton::No);
    for _ in 0..2 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    assert!(e.panel_shown(WorkspacePanel::Presets));
    let tray = ctx.read_response(tray_id()).expect("Presets view").rect;
    let adjustments = egui::containers::panel::PanelState::load(&ctx, egui::Id::new("adjustments"))
        .expect("adjustments panel")
        .outer_rect;
    assert!(tray.left() >= adjustments.left() - 1. && tray.right() <= adjustments.right() + 1.);
    assert!(
        e.view.viewport.x > 500.,
        "photo width {}",
        e.view.viewport.x
    );

    // Clicking History on the rail switches tabs cleanly inside the same right panel.
    let history_at = ctx
        .read_response(rail_id(DevelopTab::History))
        .expect("History rail button")
        .rect
        .center();
    panel_frame(
        &mut e,
        vec![egui::Event::PointerMoved(history_at)],
        FocusedButton::No,
    );
    panel_frame(&mut e, vec![btn(history_at, true)], FocusedButton::No);
    panel_frame(&mut e, vec![btn(history_at, false)], FocusedButton::No);
    for _ in 0..2 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    assert_eq!(e.core.panels.develop_tab, DevelopTab::History);

    // Clicking Edit on the rail returns cleanly to Edit sliders.
    let edit_at = ctx
        .read_response(edit_id())
        .expect("Edit rail button")
        .rect
        .center();
    panel_frame(
        &mut e,
        vec![egui::Event::PointerMoved(edit_at)],
        FocusedButton::No,
    );
    panel_frame(&mut e, vec![btn(edit_at, true)], FocusedButton::No);
    panel_frame(&mut e, vec![btn(edit_at, false)], FocusedButton::No);
    for _ in 0..2 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    assert!(!e.panel_shown(WorkspacePanel::Presets));
    assert!(ctx.read_response(tray_id()).is_none());
}

#[test]
fn long_lens_names_keep_the_develop_panel_on_screen() {
    // Issues 362 and 363: a long lens or lens profile name widened the panel past
    // the window, and the photo was drawn over the panel's left part.
    let viewport = |lens: &str, profile: &str| {
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            crate::app::preferences::session::Session::default(),
            None,
        );
        let mut m = Metadata {
            make: "Testcam".into(),
            lens_model: lens.into(),
            focal: 35.,
            aperture: 2.,
            width: 600,
            height: 400,
            ..Default::default()
        };
        let lcp = crate::lens::lcp::test_profile("Testcam", lens, profile, -0.05, -0.5);
        m.lens_profiles =
            crate::lens::lcp::Library::from_texts([("Testcam - RAW.lcp", lcp.as_str())])
                .for_photo(&m);
        assert_eq!(m.lens_profiles.all().len(), 1);
        editor.core.document.metadata = Some(m);
        editor.core.document.edit.setup_mut().lens_profile = true;
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1400., 800.));
        for _ in 0..5 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| editor.draw(ui),
            );
            output.textures_delta.clear();
        }
        let panel = egui::containers::panel::PanelState::load(&ctx, egui::Id::new("adjustments"))
            .expect("the Develop panel is shown");
        assert!(
            panel.outer_rect.max.x <= screen.max.x,
            "panel {:?} leaves the window",
            panel.outer_rect
        );
        editor.view.viewport
    };
    let long = "AF-S VR Zoom-Nikkor 70-200mm f/2.8G IF-ED with a converter's long description";
    let short = viewport("35mm F2", "Adobe (35mm F2)");
    assert_eq!(viewport(long, "Adobe (35mm F2)"), short);
    assert_eq!(
        viewport("35mm F2", &format!("Adobe ({long}, Testcam)")),
        short
    );
}

#[test]
fn a_side_panels_edge_shows_the_resize_cursor() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("photos.rawmakase");
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    // Enough photos that the grid's cells reach the panels' edges.
    for i in 0..60 {
        std::fs::write(photos.join(format!("a{i}.ARW")), format!("fixture {i}"))?;
    }
    crate::catalog::Catalog::create(&path)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.set_library(library::Library::load(&path, ctx.clone())?);
    e.onboarding.visible = false;
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
                events,
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
        output.platform_output.cursor_icon
    };
    for (module, panels) in [
        (Module::Library, &["library-sidebar", "library-info"][..]),
        (Module::Develop, &["library-sidebar", "adjustments"][..]),
    ] {
        e.core.module = module;
        for _ in 0..3 {
            frame(&mut e, vec![]);
        }
        for &panel in panels {
            let edge = ctx
                .read_response(egui::Id::new(panel).with("__resize"))
                .expect("the panel's edge")
                .rect;
            // Both halves of its grab area: the panel's and the one over the
            // grid or the photo, whose cells are drawn later.
            let half = edge.width() / 2. - 1.;
            for at in [
                edge.center(),
                edge.center() - Vec2::new(half, 0.),
                edge.center() + Vec2::new(half, 0.),
            ] {
                frame(&mut e, vec![egui::Event::PointerMoved(at)]);
                let cursor = frame(&mut e, vec![egui::Event::PointerMoved(at)]);
                assert!(
                    matches!(
                        cursor,
                        egui::CursorIcon::ResizeHorizontal
                            | egui::CursorIcon::ResizeEast
                            | egui::CursorIcon::ResizeWest
                    ),
                    "{panel} at {at:?}: {cursor:?}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn side_panels_stop_where_their_contents_stop() -> anyhow::Result<()> {
    // Dragged narrower than its contents, a panel was painted only that wide
    // but laid out as wide as them: the strip between showed the window's
    // black. Each one stops at its minimum, which its contents fit.
    use crate::app::shell::workspace::{ADJUSTMENTS_MIN, LIBRARY_INFO_MIN, LIBRARY_SIDEBAR_MIN};
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("photos.rawmakase");
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("a.ARW"), b"fixture")?;
    crate::catalog::Catalog::create(&path)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.set_library(library::Library::load(&path, ctx.clone())?);
    e.onboarding.visible = false;
    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200., 800.))),
                events,
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
    };
    let button = |at: Pos2, pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    for (module, panel, outward, min) in [
        (Module::Develop, "library-sidebar", 0., LIBRARY_SIDEBAR_MIN),
        (Module::Library, "library-sidebar", 0., LIBRARY_SIDEBAR_MIN),
        (Module::Library, "library-info", 1200., LIBRARY_INFO_MIN),
        (Module::Develop, "adjustments", 1200., ADJUSTMENTS_MIN),
    ] {
        e.core.module = module;
        for _ in 0..3 {
            frame(&mut e, vec![]);
        }
        let edge = |ctx: &egui::Context| {
            ctx.read_response(egui::Id::new(panel).with("__resize"))
                .expect("the panel's edge")
                .rect
                .center()
                .x
        };
        let start = Pos2::new(edge(&ctx), 400.);
        frame(&mut e, vec![egui::Event::PointerMoved(start)]);
        frame(&mut e, vec![button(start, true)]);
        // Mid-drag, as far as it goes: laid out at its minimum, as painted.
        let to = Pos2::new(outward, start.y);
        for _ in 0..3 {
            frame(&mut e, vec![egui::Event::PointerMoved(to)]);
        }
        // Develop's tab panel stops at the adjustments, and they at the tab
        // rail, not the window's edge.
        let inner = |id: &str| {
            egui::containers::panel::PanelState::load(&ctx, egui::Id::new(id))
                .expect("the panel beside")
                .outer_rect
                .left()
        };
        let stop = match (module, panel) {
            (Module::Develop, "adjustments") => inner("develop-rail"),
            _ => outward,
        };
        let laid_out = (edge(&ctx) - stop).abs();
        assert!(
            (laid_out - min).abs() <= 1.,
            "{panel}: laid out {laid_out}, painted {min}"
        );
        frame(&mut e, vec![button(to, false)]);
        for _ in 0..2 {
            frame(&mut e, vec![]);
        }
    }
    Ok(())
}

#[test]
fn a_tools_drawer_keeps_the_adjustments_width() {
    let ctx = egui::Context::default();
    crate::app::ui::icons::install(&ctx);
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    let width = |e: &mut Editor| {
        for _ in 0..3 {
            panel_frame(e, vec![], FocusedButton::No);
        }
        egui::containers::panel::PanelState::load(&ctx, egui::Id::new("adjustments"))
            .unwrap()
            .outer_rect
            .width()
    };
    let edit = width(&mut e);
    for tool in [
        crate::app::develop::state::Tool::Crop,
        crate::app::develop::state::Tool::Remove,
        crate::app::develop::state::Tool::RedEye,
        crate::app::develop::state::Tool::Mask,
    ] {
        e.view.set_tool(tool);
        assert_eq!(width(&mut e), edit, "{tool:?} widened the panel");
        e.view.set_tool(crate::app::develop::state::Tool::None);
        assert_eq!(width(&mut e), edit, "after {tool:?}");
    }
}

/// The sidebar puts `+` on the Folders and Collections headers (aligned on one
/// right column) and pairs equal-width Import… and Export… buttons in the
/// footer above the utility icons. Clicking Collections' `+` opens its three
/// creation choices, and clicking Import… opens Import Photos.
#[test]
fn sidebar_header_actions_and_footer_layout() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Photos.rawmakase");
    let photos = dir.path().join("rawmakase");
    std::fs::create_dir(&photos)?;
    std::fs::write(photos.join("a.ARW"), b"fixture")?;
    crate::catalog::Catalog::create(&path)?.add_folder(&photos)?;

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.set_library(library::Library::load(&path, ctx.clone())?);
    e.core.module = Module::Library;
    e.onboarding.visible = false;

    let frame = |e: &mut Editor, events: Vec<egui::Event>| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000., 800.))),
                events,
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
        output.platform_output.accesskit_update.expect("accesskit")
    };
    let node = |update: &egui::accesskit::TreeUpdate, label: &str| {
        update
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.label() == Some(label))
            .cloned()
            .unwrap_or_else(|| panic!("no {label}"))
    };

    frame(&mut e, vec![]);
    let tree = frame(&mut e, vec![]);

    let add_folder = node(&tree, "Add Folder…").bounds().expect("Add Folder…");
    let add_col = node(&tree, "New Collection…")
        .bounds()
        .expect("New Collection…");
    // Catalog sits above Folders (a `section` without a header button must render).
    assert!(
        add_folder.y0 > 160.,
        "Folders started too high ({add_folder:?}): Catalog section did not render"
    );
    let import_btn = node(&tree, "Import…").bounds().expect("Import…");
    let export_btn = node(&tree, "Export…").bounds().expect("Export…");
    let report_btn = node(&tree, "Report an issue")
        .bounds()
        .expect("Report an issue");

    // Both header `+` buttons share one right column and identical size.
    let mid_x = |b: egui::accesskit::Rect| (b.x0 + b.x1) / 2.;
    assert!(
        (mid_x(add_folder) - mid_x(add_col)).abs() <= 1.,
        "header + misaligned: {add_folder:?} vs {add_col:?}"
    );
    assert!(
        ((add_folder.x1 - add_folder.x0) - (add_col.x1 - add_col.x0)).abs() <= 1.,
        "header + widths differ"
    );

    // Import… and Export… sit on one row with equal width and height, separated
    // by `space::S` (6 pt), above the utility icons.
    assert!(
        (import_btn.y0 - export_btn.y0).abs() <= 1. && (import_btn.y1 - export_btn.y1).abs() <= 1.,
        "footer buttons not on one row: {import_btn:?} vs {export_btn:?}"
    );
    assert!(
        ((import_btn.x1 - import_btn.x0) - (export_btn.x1 - export_btn.x0)).abs() <= 1.,
        "footer buttons not equal width: {import_btn:?} vs {export_btn:?}"
    );
    let gap = export_btn.x0 - import_btn.x1;
    assert!(
        (gap - crate::app::ui::design::space::S as f64).abs() <= 1.,
        "footer button gap {gap}, expected {}",
        crate::app::ui::design::space::S
    );
    assert!(
        import_btn.y1 < report_btn.y0,
        "footer actions should sit above utility icons: {import_btn:?} vs {report_btn:?}"
    );

    // In Develop, Export… stays disabled until the full image is loaded
    // (matching Develop's photo menu) while Import… stays enabled.
    e.core.module = Module::Develop;
    let first_photo = e.core.library.as_ref().unwrap().shown()[0];
    e.core.document.catalog_photo = Some(first_photo);
    let dev_tree = frame(&mut e, vec![]);
    assert!(!node(&dev_tree, "Import…").is_disabled());
    assert!(node(&dev_tree, "Export…").is_disabled());
    e.core.document.set_image(blue_image());
    let dev_ready_tree = frame(&mut e, vec![]);
    assert!(!node(&dev_ready_tree, "Export…").is_disabled());
    e.core.document.reset(None);
    e.core.module = Module::Library;
    let tree = frame(&mut e, vec![]);

    // Clicking Collections' `+` opens its three-item create menu with distinct
    // AccessKit names from the trigger button.
    let [down, up] = press_and_release(centre(&node(&tree, "New Collection…")));
    frame(&mut e, down);
    frame(&mut e, up);
    let menu = frame(&mut e, vec![]);
    assert!(
        menu.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Create Collection…")),
        "Collections + menu did not list Create Collection…"
    );
    assert!(
        menu.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Create Collection Set…")),
        "Collections + menu did not list Create Collection Set…"
    );
    assert!(
        menu.nodes
            .iter()
            .any(|(_, n)| n.label() == Some("Create Smart Collection…")),
        "Collections + menu did not list Create Smart Collection…"
    );
    // Choosing Create Collection… opens its dialog (distinct from the trigger).
    let [down, up] = press_and_release(centre(&node(&menu, "Create Collection…")));
    frame(&mut e, down);
    frame(&mut e, up);
    let dialog_tree = frame(&mut e, vec![]);
    assert!(
        e.collection_dialog_open(),
        "Create Collection… did not open"
    );
    // Close the collection dialog so the footer is clickable again.
    let [down, up] = press_and_release(centre(&node(&dialog_tree, "Cancel")));
    frame(&mut e, down);
    frame(&mut e, up);
    frame(&mut e, vec![]);
    assert!(!e.collection_dialog_open(), "Cancel did not close dialog");

    // Empty-state notes do not enter the Tab focus ring.
    let idle_tree = frame(&mut e, vec![]);
    let no_collections = idle_tree
        .nodes
        .iter()
        .map(|(_, n)| n)
        .find(|n| n.label() == Some("No collections") || n.value() == Some("No collections"))
        .expect("No collections");
    assert!(
        !no_collections.supports_action(egui::accesskit::Action::Focus),
        "No collections should not be Tab-focusable"
    );

    // While busy, Import… and Export… disable and an open Collections menu
    // disables its items, while Report an issue remains enabled.
    let tree = frame(&mut e, vec![]);
    let [down, up] = press_and_release(centre(&node(&tree, "New Collection…")));
    frame(&mut e, down);
    frame(&mut e, up);
    e.core.activity.begin_file_change();
    let busy_tree = frame(&mut e, vec![]);
    assert!(node(&busy_tree, "Import…").is_disabled());
    assert!(node(&busy_tree, "Export…").is_disabled());
    assert!(!node(&busy_tree, "Report an issue").is_disabled());
    assert!(node(&busy_tree, "Create Collection…").is_disabled());
    let [down, up] = press_and_release(centre(&node(&busy_tree, "Create Collection…")));
    frame(&mut e, down);
    frame(&mut e, up);
    frame(&mut e, vec![]);
    assert!(
        !e.collection_dialog_open(),
        "Create Collection… acted while busy"
    );
    e.core.activity.finish_file_change();
    // Clicking Import… opens Import Photos once idle.
    let tree = frame(&mut e, vec![]);
    let [down, up] = press_and_release(centre(&node(&tree, "Import…")));
    frame(&mut e, down);
    frame(&mut e, up);
    frame(&mut e, vec![]);
    assert!(
        e.file_ops.import_open(),
        "Import… did not open Import Photos"
    );

    Ok(())
}

/// Visual shots of the Library sidebar ([`crate::app::ui::shots`]): typical
/// populated catalog, the Collections `+` popover open, an empty catalog, and
/// the minimum width with Export… disabled.
#[test]
fn shots_of_the_library_sidebar() -> anyhow::Result<()> {
    use crate::app::shell::workspace::LIBRARY_SIDEBAR_MIN;
    use crate::catalog::CollectionKind;
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let catalog_path = dir.path().join("Photos.rawmakase");
    let root = dir.path().join("rawmakase");
    for sub in [
        "Canon EOS R8 Mark II",
        "Hala Koszyki & Łazienki",
        "Sony 7CR",
        "A Very Long Folder Name That Ellipsizes Cleanly",
    ] {
        let folder = root.join(sub);
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join("a.ARW"), b"fixture")?;
    }
    let mut catalog = crate::catalog::Catalog::create(&catalog_path)?;
    catalog.add_folder(&root)?;
    let set = catalog.create_collection(CollectionKind::Set, "Portfolio", None)?;
    catalog.create_collection(CollectionKind::Collection, "Favorites", Some(set))?;
    drop(catalog);

    let empty_path = dir.path().join("Empty.rawmakase");
    drop(crate::catalog::Catalog::create(&empty_path)?);

    let draw_sidebar =
        |e: &mut Editor, ctx: &egui::Context| {
            let mut ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::new("sidebar-shot"),
                egui::UiBuilder::new()
                    .layer_id(egui::LayerId::background())
                    .max_rect(ctx.content_rect()),
            );
            e.library_left_panel(&mut ui);
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(
                    crate::app::ui::theme::palette(ctx).tone(crate::app::ui::design::Tone::DEEP),
                ))
                .show(&mut ui, |_| {});
        };

    let load = |e: &mut Editor, ctx: &egui::Context, path: &std::path::Path, module: Module| {
        let lib = library::Library::load(path, ctx.clone()).expect("catalog");
        lib.volumes.wait();
        e.set_library(lib);
        e.core.module = module;
        e.onboarding.visible = false;
    };

    crate::app::ui::shots::shot(
        "sidebar-typical",
        egui::vec2(280., 640.),
        |e, ctx| load(e, ctx, &catalog_path, Module::Library),
        draw_sidebar,
    );
    crate::app::ui::shots::shot_clicking(
        "sidebar-collections-menu",
        egui::vec2(300., 640.),
        &["New Collection…"],
        None,
        |e, ctx| load(e, ctx, &catalog_path, Module::Library),
        draw_sidebar,
    );
    crate::app::ui::shots::shot(
        "sidebar-empty",
        egui::vec2(280., 520.),
        |e, ctx| load(e, ctx, &empty_path, Module::Library),
        draw_sidebar,
    );
    crate::app::ui::shots::shot(
        "sidebar-narrow-disabled",
        egui::vec2(LIBRARY_SIDEBAR_MIN, 520.),
        |e, ctx| load(e, ctx, &catalog_path, Module::Develop),
        |e, ctx| {
            let mut ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::new("sidebar-narrow-shot"),
                egui::UiBuilder::new()
                    .layer_id(egui::LayerId::background())
                    .max_rect(Rect::from_min_size(
                        Pos2::ZERO,
                        Vec2::new(LIBRARY_SIDEBAR_MIN, 520.),
                    )),
            );
            e.library_left_panel(&mut ui);
        },
    );
    crate::app::ui::shots::shot(
        "top-bar-module-switch",
        egui::vec2(220., 44.),
        |_, _| {},
        |_, ctx| {
            let mut ui = egui::Ui::new(
                ctx.clone(),
                egui::Id::new("module-switch-shot"),
                egui::UiBuilder::new()
                    .layer_id(egui::LayerId::background())
                    .max_rect(ctx.content_rect()),
            );
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(
                            crate::app::ui::theme::palette(ctx)
                                .tone(crate::app::ui::design::Tone::BAR),
                        )
                        .inner_margin(crate::app::ui::design::margin_same(0.)),
                )
                .show(&mut ui, |ui| {
                    ui.centered_and_justified(|ui| {
                        crate::app::ui::widgets::segment_bar(
                            ui,
                            ["Library", "Develop"],
                            Some(0),
                            &crate::app::ui::widgets::TOP_BAR_SEGMENTS,
                        );
                    });
                });
        },
    );
    Ok(())
}

/// Both Develop and Library run their right-hand panels (tool rail,
/// Adjustments, Presets/History; Library Info) full height down to the status
/// bar, while the filmstrip stays bounded horizontally between the left
/// Catalog sidebar and the right panels.
#[test]
fn right_panels_reach_status_bar_and_filmstrip_stays_in_center_column() -> anyhow::Result<()> {
    let (_d, mut e, ids) = editor_with_catalog(&["a.RAF", "b.RAF", "c.RAF"])?;
    let ctx = e.context.clone();
    e.onboarding.visible = false;
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.library.as_mut().unwrap().select(Some(ids[0]));

    let panel_rect = |ctx: &egui::Context, id: &str| {
        egui::containers::panel::PanelState::load(ctx, egui::Id::new(id))
            .map(|s| s.outer_rect)
            .unwrap_or_else(|| panic!("panel {id:?} was not drawn"))
    };

    // 1. Develop at 1440×900 with Catalog + Presets + Adjustments + Rail + Filmstrip.
    e.core.module = Module::Develop;
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1440., 900.));
    for _ in 0..4 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
    }
    let sidebar = panel_rect(&ctx, "library-sidebar");
    let status = panel_rect(&ctx, "status");
    let filmstrip = panel_rect(&ctx, "filmstrip");
    let adjustments = panel_rect(&ctx, "adjustments");
    let rail = panel_rect(&ctx, "develop-rail");

    // Status bar and filmstrip stay bounded horizontally between the left
    // sidebar and the single right adjustments panel, while the right panel &
    // tool rail run full window height down to screen.bottom().
    assert!(
        (status.left() - sidebar.right()).abs() <= 1.,
        "status {status:?} vs sidebar {sidebar:?}"
    );
    assert!(
        (status.right() - adjustments.left()).abs() <= 1.,
        "status right {:.1} != adjustments left {:.1}",
        status.right(),
        adjustments.left()
    );
    assert!(
        (status.bottom() - screen.bottom()).abs() <= 1.,
        "status bottom {:.1} != screen bottom {:.1}",
        status.bottom(),
        screen.bottom()
    );
    for (name, r) in [("adjustments", adjustments), ("rail", rail)] {
        assert!(
            (r.bottom() - screen.bottom()).abs() <= 1.,
            "{name} bottom {:.1} should reach screen bottom {:.1} (status top {:.1})",
            r.bottom(),
            screen.bottom(),
            status.top()
        );
    }
    // Filmstrip is bounded horizontally between left sidebar and the single
    // right adjustments panel, and sits directly above the status bar.
    assert!(
        (filmstrip.left() - sidebar.right()).abs() <= 1.,
        "filmstrip left {:.1} != sidebar right {:.1}",
        filmstrip.left(),
        sidebar.right()
    );
    assert!(
        (filmstrip.right() - adjustments.left()).abs() <= 1.,
        "filmstrip right {:.1} != adjustments left {:.1}",
        filmstrip.right(),
        adjustments.left()
    );
    assert!(
        (filmstrip.bottom() - status.top()).abs() <= 1.,
        "filmstrip bottom {:.1} != status top {:.1}",
        filmstrip.bottom(),
        status.top()
    );

    // 2. Narrow laptop (1280×800) with all panels open: filmstrip stays bounded
    // and Sync Scope still anchors cleanly when opened.
    let laptop = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280., 800.));
    e.open_sync_scope();
    for _ in 0..3 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(laptop),
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
    }
    let filmstrip_narrow = panel_rect(&ctx, "filmstrip");
    let sidebar_narrow = panel_rect(&ctx, "library-sidebar");
    let adj_narrow = panel_rect(&ctx, "adjustments");
    assert!(filmstrip_narrow.left() >= sidebar_narrow.right() - 1.);
    assert!(filmstrip_narrow.right() <= adj_narrow.left() + 1.);
    let popover = ctx
        .memory(|m| m.area_rect(crate::app::develop::sync_scope::popover_id()))
        .expect("Sync Scope popover is visible");
    assert!(
        popover.left() >= laptop.left() - 1. && popover.right() <= laptop.right() + 1.,
        "Sync Scope popover {popover:?} out of {laptop:?}"
    );
    e.sync_scope.open = false;

    // 3. Library at 1440×900: right info panel runs full window height and both
    // status bar and filmstrip stay bounded between left sidebar and right info.
    e.core.module = Module::Library;
    for _ in 0..4 {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
    }
    let lib_sidebar = panel_rect(&ctx, "library-sidebar");
    let lib_status = panel_rect(&ctx, "library-status");
    let lib_info = panel_rect(&ctx, "library-info");
    let lib_filmstrip = panel_rect(&ctx, "filmstrip");
    assert!(
        (lib_info.bottom() - screen.bottom()).abs() <= 1.,
        "library-info bottom {:.1} should reach screen bottom {:.1}",
        lib_info.bottom(),
        screen.bottom()
    );
    assert!(
        (lib_status.left() - lib_sidebar.right()).abs() <= 1.,
        "library status left {:.1} != sidebar right {:.1}",
        lib_status.left(),
        lib_sidebar.right()
    );
    assert!(
        (lib_status.right() - lib_info.left()).abs() <= 1.,
        "library status right {:.1} != info left {:.1}",
        lib_status.right(),
        lib_info.left()
    );
    assert!(
        (lib_filmstrip.left() - lib_sidebar.right()).abs() <= 1.,
        "library filmstrip left {:.1} != sidebar right {:.1}",
        lib_filmstrip.left(),
        lib_sidebar.right()
    );
    assert!(
        (lib_filmstrip.right() - lib_info.left()).abs() <= 1.,
        "library filmstrip right {:.1} != info left {:.1}",
        lib_filmstrip.right(),
        lib_info.left()
    );
    assert!(
        (lib_filmstrip.bottom() - lib_status.top()).abs() <= 1.,
        "library filmstrip bottom {:.1} != status top {:.1}",
        lib_filmstrip.bottom(),
        lib_status.top()
    );
    Ok(())
}

/// Visual shots of the full Develop and Library windows with full-height right
/// panels and center-scoped filmstrip (`RAWMAKASE_UI_SHOTS`).
#[test]
fn shots_of_develop_center_filmstrip() -> anyhow::Result<()> {
    use crate::app::shell::panels::{PanelChange, WorkspacePanel};
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let catalog_path = dir.path().join("Photos.rawmakase");
    let root = dir.path().join("Trip");
    std::fs::create_dir_all(&root)?;
    for name in [
        "DSCF0101.RAF",
        "DSCF0102.RAF",
        "DSCF0103.RAF",
        "DSCF0104.RAF",
        "DSCF0105.RAF",
    ] {
        std::fs::write(root.join(name), b"fixture")?;
    }
    let mut catalog = crate::catalog::Catalog::create(&catalog_path)?;
    catalog.add_folder(&root)?;
    drop(catalog);

    let setup_window = |e: &mut Editor, ctx: &egui::Context, module: Module, presets_open: bool| {
        let lib = library::Library::load(&catalog_path, ctx.clone()).expect("catalog");
        lib.volumes.wait();
        let first = lib.session.photos().first().map(|p| p.id);
        e.set_library(lib);
        if let Some(id) = first {
            e.core.library.as_mut().unwrap().select(Some(id));
            e.core.document.catalog_photo = Some(id);
        }
        e.core.module = module;
        e.onboarding.visible = false;
        if !presets_open && e.panel_shown(WorkspacePanel::Presets) {
            e.change_panels(PanelChange::Toggle(WorkspacePanel::Presets));
        }
        let r = e.core.document.edit.setup_mut();
        r.exposure = 0.45;
        r.highlights = -0.35;
        r.shadows = 0.25;
    };

    let draw_window = |e: &mut Editor, ctx: &egui::Context| {
        let mut ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::new("workspace-center-filmstrip-shot"),
            egui::UiBuilder::new()
                .layer_id(egui::LayerId::background())
                .max_rect(ctx.content_rect()),
        );
        e.draw(&mut ui);
    };

    crate::app::ui::shots::shot(
        "develop-window-laptop-1440",
        egui::vec2(1440., 900.),
        |e, ctx| setup_window(e, ctx, Module::Develop, false),
        draw_window,
    );
    crate::app::ui::shots::shot(
        "develop-window-laptop-1280-all-panels",
        egui::vec2(1280., 800.),
        |e, ctx| setup_window(e, ctx, Module::Develop, true),
        draw_window,
    );
    crate::app::ui::shots::shot(
        "library-window-center-filmstrip",
        egui::vec2(1440., 900.),
        |e, ctx| setup_window(e, ctx, Module::Library, false),
        draw_window,
    );
    Ok(())
}

/// Visual shots of Develop's single right panel (1:1 rail swap with pinned
/// Histogram across Edit, Presets, Looks, and History, plus the Visual
/// Fingerprint card at the foot of Presets) while keeping the universal left
/// Library sidebar open.
#[test]
fn shots_of_develop_single_right_panel() -> anyhow::Result<()> {
    use crate::app::shell::panels::{DevelopTab, PanelChange, WorkspacePanel};
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let catalog_path = dir.path().join("Photos.rawmakase");
    let root = dir.path().join("Julka 2026 RAW");
    std::fs::create_dir_all(&root)?;
    for name in [
        "DSCF0101.RAF",
        "DSCF0102.RAF",
        "DSCF0103.RAF",
        "DSCF0104.RAF",
        "DSCF0105.RAF",
    ] {
        std::fs::write(root.join(name), b"fixture")?;
    }
    let mut catalog = crate::catalog::Catalog::create(&catalog_path)?;
    catalog.add_folder(&root)?;
    drop(catalog);

    let make_presets = || {
        let mut presets = Vec::new();
        for (group, names) in [
            (
                "01 Portra 160",
                &[
                    "Portra 160 Warm",
                    "Portra 160 Neutral",
                    "Portra 160 +1 Push",
                ][..],
            ),
            (
                "GG Kodachrome",
                &["Kodachrome 64 Vivid", "Kodachrome 25 Classic"][..],
            ),
            (
                "VSCO Film 06 Cross Process",
                &[
                    "VSCO 06 Agfa Optima Cross",
                    "VSCO 06 Fuji Provia 400X",
                    "VSCO 06 Kodak Ektachrome",
                ][..],
            ),
            (
                "VSCO Film 06 Push & Pull",
                &["VSCO 06 Tri-X 400 ++", "VSCO 06 HP5+ Pull"][..],
            ),
            ("Archipelago-LXC", &["LXC 01 Matte", "LXC 02 Clean"][..]),
        ] {
            for name in names {
                let mut settings = std::collections::BTreeMap::new();
                let mut curves = std::collections::BTreeMap::new();
                if *name == "Portra 160 Warm" {
                    settings.insert("Exposure2012".into(), "+0.25".into());
                    settings.insert("Contrast2012".into(), "-8".into());
                    settings.insert("Highlights2012".into(), "-24".into());
                    settings.insert("Shadows2012".into(), "+32".into());
                    settings.insert("GrainAmount".into(), "18".into());
                    settings.insert("HueAdjustmentRed".into(), "+12".into());
                    settings.insert("CameraProfile".into(), "Film".into());
                    curves.insert(
                        "ToneCurvePV2012".into(),
                        crate::color::curve::ToneCurve {
                            points: vec![[0., 0.06], [0.25, 0.22], [0.75, 0.79], [1., 0.96]],
                            smooth: true,
                            natural: true,
                        },
                    );
                    curves.insert(
                        "ToneCurvePV2012Red".into(),
                        crate::color::curve::ToneCurve {
                            points: vec![[0., 0.02], [0.5, 0.54], [1., 1.]],
                            smooth: true,
                            natural: true,
                        },
                    );
                    curves.insert(
                        "ToneCurvePV2012Green".into(),
                        crate::color::curve::ToneCurve {
                            points: vec![[0., 0.], [0.5, 0.5], [1., 1.]],
                            smooth: true,
                            natural: true,
                        },
                    );
                    curves.insert(
                        "ToneCurvePV2012Blue".into(),
                        crate::color::curve::ToneCurve {
                            points: vec![[0., 0.04], [0.5, 0.45], [1., 0.95]],
                            smooth: true,
                            natural: true,
                        },
                    );
                }
                presets.push(crate::xmp::Preset {
                    id: format!("{group}/{name}"),
                    name: (*name).into(),
                    group: group.into(),
                    path: std::path::PathBuf::from(format!("{name}.xmp")),
                    settings,
                    curves,
                    look: String::new(),
                    blockers: Vec::new(),
                    notes: Vec::new(),
                    photo_settings: false,
                    local: Default::default(),
                    builtin: false,
                });
            }
        }
        crate::presets::Library {
            presets,
            errors: Vec::new(),
        }
    };

    let setup_window = |e: &mut Editor,
                        ctx: &egui::Context,
                        tab: DevelopTab,
                        tray_open: bool,
                        adjustments_open: bool| {
        let lib = library::Library::load(&catalog_path, ctx.clone()).expect("catalog");
        lib.volumes.wait();
        let first = lib.session.photos().first().map(|p| p.id);
        e.set_library(lib);
        if let Some(id) = first {
            e.core.library.as_mut().unwrap().select(Some(id));
            e.core.document.catalog_photo = Some(id);
        }
        e.core.module = Module::Develop;
        e.onboarding.visible = false;
        let mut image = (*blue_image()).clone();
        image.metadata.iso = 4000.;
        image.metadata.focal = 23.;
        image.metadata.aperture = 2.8;
        image.metadata.shutter = 1. / 60.;
        image.metadata.width = 6000;
        image.metadata.height = 4000;
        e.core.document.metadata = Some(image.metadata.clone());
        e.core.document.set_image(std::sync::Arc::new(image));
        // Synthetic 3:2 photo preview so the viewport shows realistic framing.
        let (pw, ph) = (480usize, 320usize);
        let mut rgba = Vec::with_capacity(pw * ph * 4);
        for y in 0..ph {
            for x in 0..pw {
                let fx = x as f32 / pw as f32;
                let fy = y as f32 / ph as f32;
                let r = (38. + 175. * (1. - fy) * (0.4 + 0.6 * fx)) as u8;
                let g = (48. + 140. * (1. - (fy - 0.35).abs() * 1.4).max(0.)) as u8;
                let b = (62. + 150. * fy * (1. - 0.4 * fx)) as u8;
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        e.preview.texture = Some(
            ctx.load_texture(
                "split-tray-shot-photo",
                egui::ColorImage::from_rgba_unmultiplied([pw, ph], &rgba),
                egui::TextureOptions::LINEAR,
            )
            .into(),
        );
        e.preview.histogram.bins = {
            let mut bins = [[0u32; 256]; 3];
            for (ch, center, spread, peak, base) in [
                (0usize, 0.62f32, 0.22f32, 400.0f32, 20u32),
                (1, 0.50, 0.24, 450.0, 25),
                (2, 0.36, 0.20, 380.0, 18),
            ] {
                for (i, slot) in bins[ch].iter_mut().enumerate() {
                    let t = i as f32 / 255.;
                    *slot = (peak * (-((t - center) / spread).powi(2)).exp()) as u32 + base;
                }
            }
            bins
        };
        // Prevent the startup background preset scan from overwriting the
        // deterministic shot fixture.
        let _ = e.core.presets.next_scan();
        e.core.presets.library = std::sync::Arc::new(make_presets());
        e.refresh_preset_support();
        e.core.presets.selected = "01 Portra 160/Portra 160 Warm".into();
        e.set_develop_tab(tab);
        if e.panel_shown(WorkspacePanel::Presets) != tray_open {
            e.change_panels(PanelChange::Toggle(WorkspacePanel::Presets));
        }
        if e.panel_shown(WorkspacePanel::Adjustments) != adjustments_open {
            e.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments));
        }
        e.core.document.edit.change(
            Some(crate::app::history::Step::new("Exposure", "+0.25")),
            |r| {
                r.exposure = 0.25;
            },
        );
        e.core.document.edit.change(
            Some(crate::app::history::Step::new(
                "Preset: Portra 160 Warm",
                "",
            )),
            |r| {
                r.contrast = -0.08;
                r.highlights = -0.24;
                r.shadows = 0.32;
                r.vibrance = 0.14;
            },
        );
    };

    let draw_window = |e: &mut Editor, ctx: &egui::Context| {
        let mut ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::new("split-right-tray-shot"),
            egui::UiBuilder::new()
                .layer_id(egui::LayerId::background())
                .max_rect(ctx.content_rect()),
        );
        e.draw(&mut ui);
    };

    crate::app::ui::shots::shot(
        "rail-swap-edit-1440",
        egui::vec2(1440., 900.),
        |e, ctx| setup_window(e, ctx, DevelopTab::Presets, false, true),
        draw_window,
    );
    crate::app::ui::shots::shot(
        "rail-swap-presets-1440",
        egui::vec2(1440., 900.),
        |e, ctx| setup_window(e, ctx, DevelopTab::Presets, true, true),
        draw_window,
    );
    crate::app::ui::shots::shot(
        "rail-swap-presets-idle-1440",
        egui::vec2(1440., 900.),
        |e, ctx| {
            setup_window(e, ctx, DevelopTab::Presets, true, true);
            e.core.presets.selected.clear();
        },
        draw_window,
    );
    crate::app::ui::shots::shot(
        "rail-swap-presets-1280",
        egui::vec2(1280., 800.),
        |e, ctx| setup_window(e, ctx, DevelopTab::Presets, true, true),
        draw_window,
    );
    crate::app::ui::shots::shot(
        "rail-swap-looks-1440",
        egui::vec2(1440., 900.),
        |e, ctx| setup_window(e, ctx, DevelopTab::Looks, true, true),
        draw_window,
    );
    crate::app::ui::shots::shot(
        "rail-swap-history-1440",
        egui::vec2(1440., 900.),
        |e, ctx| setup_window(e, ctx, DevelopTab::History, true, true),
        draw_window,
    );
    // Narrowest right panel (`ADJUSTMENTS_MIN = 224pt`) verifying the Visual
    // Fingerprint card stacks the mini Tone Curve cleanly below the spark-bars.
    let min_w = crate::app::shell::workspace::ADJUSTMENTS_MIN;
    crate::app::ui::shots::shot(
        "rail-swap-presets-narrow-224",
        egui::vec2(min_w, 760.),
        |e, ctx| setup_window(e, ctx, DevelopTab::Presets, true, true),
        move |e, ctx| {
            let fill =
                crate::app::ui::theme::palette(ctx).tone(crate::app::ui::design::Tone::WINDOW);
            egui::Area::new(egui::Id::new("narrow-presets-shot"))
                .fixed_pos(Pos2::ZERO)
                .show(ctx, |ui| {
                    egui::Frame::side_top_panel(&ctx.global_style())
                        .fill(fill)
                        .show(ui, |ui| {
                            let size = Vec2::new(min_w - 16., 744.);
                            ui.set_min_size(size);
                            ui.set_max_size(size);
                            e.scope_cards(ui, true);
                            e.develop_tray_pane(ui);
                        });
                });
        },
    );
    Ok(())
}

/// Clicking `Edit →` inside the Visual Fingerprint card switches the right
/// panel straight back to Edit sliders (even if Adjustments had been folded).
#[test]
fn fingerprint_edit_button_jumps_back_to_edit_sliders() {
    use crate::app::develop::panels::side_tabs::tray_id;
    use crate::app::presets::fingerprint::edit_button_id;
    use crate::app::shell::panels::{DevelopTab, PanelChange, WorkspacePanel};
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    let mut settings = std::collections::BTreeMap::new();
    settings.insert("Exposure2012".into(), "+0.40".into());
    let preset = crate::xmp::Preset {
        id: "test/warm".into(),
        name: "Warm Film".into(),
        group: "Film".into(),
        path: Default::default(),
        settings,
        curves: Default::default(),
        look: String::new(),
        blockers: Vec::new(),
        notes: Vec::new(),
        photo_settings: false,
        local: Default::default(),
        builtin: false,
    };
    // Bump the scan counter so the initial startup scan doesn't overwrite our fixture.
    let _ = e.core.presets.next_scan();
    e.core.presets.library = std::sync::Arc::new(crate::presets::Library {
        presets: vec![preset],
        errors: Vec::new(),
    });
    e.core.presets.selected = "test/warm".into();
    e.set_develop_tab(DevelopTab::Presets);
    assert!(e.open_develop_tabs());
    assert!(e.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments)));
    for _ in 0..3 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    let at = ctx
        .read_response(edit_button_id())
        .expect("Edit → button on Visual Fingerprint card")
        .rect
        .center();
    let btn = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    panel_frame(
        &mut e,
        vec![egui::Event::PointerMoved(at)],
        FocusedButton::No,
    );
    panel_frame(&mut e, vec![btn(true)], FocusedButton::No);
    panel_frame(&mut e, vec![btn(false)], FocusedButton::No);
    for _ in 0..2 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    assert!(!e.panel_shown(WorkspacePanel::Presets));
    assert!(e.panel_shown(WorkspacePanel::Adjustments));
    assert!(ctx.read_response(tray_id()).is_none());
}

/// Hovering a preset near the bottom of the Presets panel must never shrink the
/// scroll viewport out from under the pointer or oscillate `presets.hover`.
#[test]
fn hovering_bottom_preset_does_not_oscillate_or_shift_fingerprint_card() {
    use crate::app::presets::fingerprint::card_id;
    use crate::app::shell::panels::DevelopTab;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    let img = blue_image();
    e.core.document.metadata = Some(img.metadata.clone());
    e.core.document.set_image(img);
    e.core.presets.view = crate::app::presets::PresetView::List;
    let _ = e.core.presets.next_scan();
    let presets: Vec<_> = (0..25)
        .map(|i| {
            let mut settings = std::collections::BTreeMap::new();
            settings.insert(
                "Exposure2012".into(),
                format!("+{:.2}", 0.1 + i as f32 * 0.05),
            );
            settings.insert("Contrast2012".into(), "+15".into());
            settings.insert("Highlights2012".into(), "-20".into());
            settings.insert("Shadows2012".into(), "+25".into());
            settings.insert("GrainAmount".into(), "18".into());
            settings.insert("CameraProfile".into(), "Film".into());
            let mut curves = std::collections::BTreeMap::new();
            curves.insert(
                "ToneCurvePV2012".into(),
                crate::color::curve::ToneCurve {
                    points: vec![[0., 0.06], [0.5, 0.52], [1., 0.96]],
                    smooth: true,
                    natural: true,
                },
            );
            crate::xmp::Preset {
                id: format!("Group/Preset {i:02}"),
                name: format!("Preset {i:02}"),
                group: "Group".into(),
                path: Default::default(),
                settings,
                curves,
                look: String::new(),
                blockers: Vec::new(),
                notes: Vec::new(),
                photo_settings: false,
                local: Default::default(),
                builtin: false,
            }
        })
        .collect();
    e.core.presets.library = std::sync::Arc::new(crate::presets::Library {
        presets,
        errors: Vec::new(),
    });
    e.refresh_preset_support();
    e.core.presets.selected.clear();
    e.set_develop_tab(DevelopTab::Presets);
    assert!(e.open_develop_tabs());
    // Expand the preset group by setting a filter matching every preset.
    e.core.presets.filter = "Preset".into();
    for _ in 0..3 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    let rect_before = ctx
        .read_response(card_id())
        .expect("fixed-height fingerprint card in idle state")
        .rect;
    // Place the pointer on a preset row just above the Visual Fingerprint card.
    let probe = Pos2::new(rect_before.center().x, rect_before.top() - 22.);
    let mut stable_hover = None;
    for frame_idx in 0..6 {
        panel_frame(
            &mut e,
            vec![egui::Event::PointerMoved(probe)],
            FocusedButton::No,
        );
        let rect_now = ctx
            .read_response(card_id())
            .expect("fixed-height fingerprint card while hovering")
            .rect;
        assert!(
            (rect_now.top() - rect_before.top()).abs() <= 0.5
                && (rect_now.height() - rect_before.height()).abs() <= 0.5,
            "preview shifted on frame {frame_idx}: before={rect_before:?} now={rect_now:?}"
        );
        let hovered = e.core.presets.hover.as_ref().map(|(i, _)| *i);
        assert!(
            hovered.is_some(),
            "hover dropped on frame {frame_idx} under stationary pointer"
        );
        if let Some(prev) = stable_hover {
            assert_eq!(hovered, Some(prev), "hover oscillated on frame {frame_idx}");
        } else {
            stable_hover = hovered;
        }
    }
}

/// Cmd-dragging a rail button moves it anywhere on the rail, across the kinds of
/// button, without clicking it, and the session keeps the order; Escape, losing
/// focus or a release off the rail leaves it, as a drag without Cmd does. Tools
/// move without a photo open too.
#[test]
fn dragging_a_rail_button_reorders_the_rail() {
    use crate::app::develop::panels::side_tabs::{category_id, rail_id, tool_id};
    use crate::app::develop::state::Tool;
    use crate::app::shell::panels::{DevelopTab, EditCategory, WorkspacePanel};
    use eframe::egui::{Event, Key, Modifiers, vec2};
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    for _ in 0..3 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    let center = |id| ctx.read_response(id).expect("a rail button").rect.center();
    let button = |pos, pressed, modifiers| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    let press = |e: &mut Editor, pos, pressed| {
        let held = ctx.input(|i| i.modifiers);
        panel_frame(e, vec![button(pos, pressed, held)], FocusedButton::No);
    };
    let escape = Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    };
    let basic = category_id(EditCategory::Basic);
    let drag = |e: &mut Editor, id, to: Pos2, cancel: Option<Event>| {
        let from = center(id);
        panel_frame(e, vec![Event::PointerMoved(from)], FocusedButton::No);
        press(e, from, true);
        for at in [from.lerp(to, 0.5), to] {
            panel_frame(e, vec![Event::PointerMoved(at)], FocusedButton::No);
        }
        panel_frame(e, vec![], FocusedButton::No);
        let held = center(id);
        if let Some(cancel) = cancel {
            panel_frame(e, vec![cancel], FocusedButton::No);
        }
        // Where the pointer goes within the release's frame doesn't matter.
        let held_keys = ctx.input(|i| i.modifiers);
        let away = Event::PointerMoved(center(basic) + vec2(0., 100.));
        panel_frame(
            e,
            vec![button(to, false, held_keys), away],
            FocusedButton::No,
        );
        for _ in 0..2 {
            panel_frame(e, vec![], FocusedButton::No);
        }
        held
    };
    let presets = rail_id(DevelopTab::Presets);
    let top = center(basic) - vec2(0., 10.);

    drag(&mut e, presets, top, None);
    assert!(e.view.rail_order.is_empty(), "moved without Cmd");
    let cmd = Event::ModifiersChanged(Modifiers::COMMAND);
    panel_frame(&mut e, vec![cmd.clone()], FocusedButton::No);
    let kept = center(presets);
    // The others make room while it is held, and close up again on Escape.
    let held = drag(&mut e, presets, top, Some(escape));
    assert_eq!(held, center(basic));
    assert_eq!(center(presets), kept);
    drag(&mut e, presets, top - vec2(300., 0.), None);
    assert!(e.view.rail_order.is_empty());
    drag(&mut e, presets, top, Some(Event::WindowFocused(false)));
    assert!(e.view.rail_order.is_empty(), "moved after losing focus");
    let events = vec![Event::WindowFocused(true), cmd];
    panel_frame(&mut e, events, FocusedButton::No);

    drag(&mut e, presets, top, None);
    assert!(center(presets).y < center(basic).y);
    assert!(!e.panel_shown(WorkspacePanel::Presets), "a drag clicked");
    drag(
        &mut e,
        rail_id(DevelopTab::Looks),
        center(basic) - vec2(0., 10.),
        None,
    );
    let crop = tool_id(Tool::Crop);
    let end = center(rail_id(DevelopTab::History)) + vec2(0., 10.);
    drag(&mut e, crop, end, None);
    let order = [
        "tab:Presets",
        "tab:Looks",
        "category:Basic",
        "category:Color",
        "category:Detail",
        "category:Optics",
        "category:Effects",
        "separator",
        "tool:Remove",
        "tool:RedEye",
        "tool:Mask",
        "separator",
        "tab:History",
        "tool:Crop",
    ];
    assert_eq!(e.view.rail_order, order);
    assert!(center(crop).y > center(rail_id(DevelopTab::History)).y);

    // Cmd-click opens the rail's menu and leaves the button alone, also when
    // Cmd is let go and the pointer leaves the rail within the click's last
    // frame.
    let at = center(presets);
    panel_frame(&mut e, vec![Event::PointerMoved(at)], FocusedButton::No);
    press(&mut e, at, true);
    let events = vec![
        button(at, false, Modifiers::COMMAND),
        Event::ModifiersChanged(Modifiers::NONE),
        Event::PointerMoved(at - vec2(300., 0.)),
    ];
    panel_frame(&mut e, events, FocusedButton::No);
    panel_frame(&mut e, vec![], FocusedButton::No);
    assert!(egui::Popup::is_any_open(&ctx));
    assert!(!e.panel_shown(WorkspacePanel::Presets), "Cmd-click clicked");
    egui::Popup::close_all(&ctx);

    let saved = serde_json::to_string(&e.session_snapshot().0).unwrap();
    let session = serde_json::from_str(&saved).unwrap();
    let e = Editor::with_context(&egui::Context::default(), None, session, None);
    assert_eq!(e.view.rail_order, order);
}

/// Customize Rail moves a row where it is dropped, unless Escape came first,
/// and removes a separator, each at once on the rail.
#[test]
fn customize_rail_moves_rows_and_removes_separators() {
    use crate::app::develop::panels::rail_window::{remove_id, row_id};
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    e.modal = Some(Modal::CustomizeRail);
    // The window grows to its list over its first frames.
    for _ in 0..10 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    let press = |e: &mut Editor, from: Pos2, to: Pos2, cancel: Option<egui::Event>| {
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let steps = [
            egui::Event::PointerMoved(from),
            button(from, true),
            egui::Event::PointerMoved(from.lerp(to, 0.5)),
            egui::Event::PointerMoved(to),
        ];
        for event in steps.into_iter().chain(cancel) {
            panel_frame(e, vec![event], FocusedButton::No);
        }
        // Where the pointer goes within the release's frame doesn't matter.
        let release = vec![button(to, false), egui::Event::PointerMoved(from)];
        panel_frame(e, release, FocusedButton::No);
        // Read back once drawn twice: `read_response` prefers the pass before.
        for _ in 0..2 {
            panel_frame(e, vec![], FocusedButton::No);
        }
    };
    let rect = |id| ctx.read_response(id).expect("a row").rect;
    // The first separator follows the five categories.
    let first = rect(row_id("category:Basic", 0));
    let from = rect(row_id("separator", 0)).center();
    let to = first.center() - egui::vec2(0., first.height() / 4.);
    let escape = egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    press(&mut e, from, to, Some(escape));
    assert!(e.view.rail_order.is_empty(), "moved after Escape");
    assert!(matches!(e.modal, Some(Modal::CustomizeRail)));
    press(&mut e, from, to, None);
    assert_eq!(e.view.rail_order[..2], ["separator", "category:Basic"]);
    let remove = rect(remove_id(row_id("separator", 0))).center();
    press(&mut e, remove, remove, None);
    assert_eq!(e.view.rail_order[0], "category:Basic");
    assert_eq!(
        e.view
            .rail_order
            .iter()
            .filter(|k| *k == "separator")
            .count(),
        1
    );
    assert!(matches!(e.modal, Some(Modal::CustomizeRail)));
}

/// The rail's menu, a button being moved, and Customize Rail
/// (`RAWMAKASE_UI_SHOTS`).
#[test]
fn shots_of_customize_rail() {
    use crate::app::develop::panels::side_tabs::rail_id;
    use crate::app::shell::panels::DevelopTab;
    use crate::app::ui::shots::{shot, shot_after};
    let size = egui::vec2(1200., 800.);
    let develop = |e: &mut Editor, _: &egui::Context| {
        e.core.module = Module::Develop;
        e.onboarding.visible = false;
    };
    let draw = |e: &mut Editor, ctx: &egui::Context| {
        let mut ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::new("customize-rail-shot"),
            egui::UiBuilder::new()
                .layer_id(egui::LayerId::background())
                .max_rect(ctx.content_rect()),
        );
        e.draw(&mut ui);
    };
    let button = |pos, button, pressed, modifiers| egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers,
    };
    let presets = |ctx: &egui::Context| {
        let button = ctx.read_response(rail_id(DevelopTab::Presets));
        button.expect("the Presets button").rect.center()
    };
    shot_after("customize-rail-menu", size, develop, draw, |harness| {
        let at = presets(&harness.ctx);
        harness.hover_at(at);
        for pressed in [true, false] {
            let secondary = egui::PointerButton::Secondary;
            harness.event(button(at, secondary, pressed, egui::Modifiers::NONE));
            harness.run_steps(2);
        }
    });
    shot_after("customize-rail-drag", size, develop, draw, |harness| {
        let at = presets(&harness.ctx);
        let cmd = egui::Modifiers::COMMAND;
        harness.event(egui::Event::ModifiersChanged(cmd));
        harness.hover_at(at);
        harness.event(button(at, egui::PointerButton::Primary, true, cmd));
        harness.run_steps(1);
        for y in [100., 200., 300.] {
            harness.hover_at(at - egui::vec2(0., y));
            harness.run_steps(1);
        }
    });
    shot(
        "customize-rail-window",
        size,
        |e, ctx| {
            develop(e, ctx);
            e.modal = Some(Modal::CustomizeRail);
        },
        draw,
    );
}

/// Clicking each of the 5 Edit categories on Develop's 44 pt right rail switches
/// the single right panel 1:1, clicking the active category folds Adjustments,
/// and switching between categories, tools, and Presets keeps strictly one active.
#[test]
fn edit_category_rail_switches_1_to_1_and_active_click_folds() {
    use crate::app::develop::panels::side_tabs::{category_id, rail_id, tool_id};
    use crate::app::develop::state::Tool;
    use crate::app::shell::panels::{DevelopTab, EditCategory, WorkspacePanel};
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    let img = blue_image();
    e.core.document.metadata = Some(img.metadata.clone());
    e.core.document.set_image(img);

    let click_id = |e: &mut Editor, id: egui::Id| {
        for _ in 0..2 {
            panel_frame(e, vec![], FocusedButton::No);
        }
        let at = ctx
            .read_response(id)
            .unwrap_or_else(|| panic!("missing rail button {id:?}"))
            .rect
            .center();
        let btn = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        panel_frame(e, vec![egui::Event::PointerMoved(at)], FocusedButton::No);
        panel_frame(e, vec![btn(true)], FocusedButton::No);
        panel_frame(e, vec![btn(false)], FocusedButton::No);
        for _ in 0..2 {
            panel_frame(e, vec![], FocusedButton::No);
        }
    };

    assert_eq!(e.core.panels.edit_category, EditCategory::Basic);
    for cat in [
        EditCategory::Color,
        EditCategory::Detail,
        EditCategory::Optics,
        EditCategory::Effects,
        EditCategory::Basic,
    ] {
        click_id(&mut e, category_id(cat));
        assert_eq!(e.core.panels.edit_category, cat);
        assert!(e.panel_shown(WorkspacePanel::Adjustments));
        assert!(!e.panel_shown(WorkspacePanel::Presets));
        assert_eq!(e.view.tool(), Tool::None);
    }

    // Clicking the already-active category folds Adjustments.
    click_id(&mut e, category_id(EditCategory::Basic));
    assert!(!e.panel_shown(WorkspacePanel::Adjustments));
    assert_eq!(e.core.panels.edit_category, EditCategory::Basic);

    // Clicking another category while folded unfolds straight into that category.
    click_id(&mut e, category_id(EditCategory::Optics));
    assert!(e.panel_shown(WorkspacePanel::Adjustments));
    assert_eq!(e.core.panels.edit_category, EditCategory::Optics);

    // Opening Crop displaces Edit; clicking Detail closes Crop and opens Detail.
    click_id(&mut e, tool_id(Tool::Crop));
    assert_eq!(e.view.tool(), Tool::Crop);
    click_id(&mut e, category_id(EditCategory::Detail));
    assert_eq!(e.view.tool(), Tool::None);
    assert_eq!(e.core.panels.edit_category, EditCategory::Detail);

    // Opening Presets displaces Edit; clicking Effects closes Presets and opens Effects.
    click_id(&mut e, rail_id(DevelopTab::Presets));
    assert!(e.panel_shown(WorkspacePanel::Presets));
    click_id(&mut e, category_id(EditCategory::Effects));
    assert!(!e.panel_shown(WorkspacePanel::Presets));
    assert_eq!(e.core.panels.edit_category, EditCategory::Effects);
}

/// `Option+1..5` switches idempotently to each Edit category (unfolding if
/// needed, never folding on repeat), `Option+Up`/`Option+Down` wraps cleanly,
/// existing tool shortcuts (`R`, `Q`, `Shift+W`) stay intact, and `.` auto-switches
/// back to Basic when another Edit category is showing.
#[test]
fn edit_category_shortcuts_are_idempotent_and_cycle_cleanly() {
    use crate::app::develop::state::Tool;
    use crate::app::shell::panels::{EditCategory, PanelChange, WorkspacePanel};
    use eframe::egui::{Event, Key, Modifiers};

    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    let img = blue_image();
    e.core.document.metadata = Some(img.metadata.clone());
    e.core.document.set_image(img);

    let tap = |e: &mut Editor, key: Key, mods: Modifiers| {
        panel_frame(
            e,
            vec![
                Event::ModifiersChanged(mods),
                Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: mods,
                },
                Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: false,
                    repeat: false,
                    modifiers: mods,
                },
                Event::ModifiersChanged(Modifiers::NONE),
            ],
            FocusedButton::No,
        );
    };

    // Option+1..5 jump directly to each category.
    for (key, expected) in [
        (Key::Num2, EditCategory::Color),
        (Key::Num3, EditCategory::Detail),
        (Key::Num4, EditCategory::Optics),
        (Key::Num5, EditCategory::Effects),
        (Key::Num1, EditCategory::Basic),
    ] {
        tap(&mut e, key, Modifiers::ALT);
        assert_eq!(e.core.panels.edit_category, expected);
        assert!(e.panel_shown(WorkspacePanel::Adjustments));
    }

    // Repeat press on active category is idempotent (does NOT fold).
    tap(&mut e, Key::Num1, Modifiers::ALT);
    assert!(e.panel_shown(WorkspacePanel::Adjustments));
    assert_eq!(e.core.panels.edit_category, EditCategory::Basic);

    // Option+2 unfolds Adjustments and closes an open Crop tool.
    assert!(e.change_panels(PanelChange::Toggle(WorkspacePanel::Adjustments)));
    tap(&mut e, Key::R, Modifiers::NONE);
    assert_eq!(e.view.tool(), Tool::Crop);
    tap(&mut e, Key::Num2, Modifiers::ALT);
    assert_eq!(e.view.tool(), Tool::None);
    assert!(e.panel_shown(WorkspacePanel::Adjustments));
    assert_eq!(e.core.panels.edit_category, EditCategory::Color);

    // Option+Up / Option+Down wrap across all 5 categories.
    tap(&mut e, Key::ArrowUp, Modifiers::ALT);
    assert_eq!(e.core.panels.edit_category, EditCategory::Basic);
    tap(&mut e, Key::ArrowUp, Modifiers::ALT);
    assert_eq!(e.core.panels.edit_category, EditCategory::Effects);
    tap(&mut e, Key::ArrowDown, Modifiers::ALT);
    assert_eq!(e.core.panels.edit_category, EditCategory::Basic);

    // Basic slider stepping (`.`): auto-switches back to Basic when another
    // Edit category is showing, but leaves an open tool alone.
    tap(&mut e, Key::Num4, Modifiers::ALT);
    assert_eq!(e.core.panels.edit_category, EditCategory::Optics);
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1440., 900.))),
            events: vec![
                Event::Key {
                    key: Key::Period,
                    physical_key: Some(Key::Period),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                },
                Event::Key {
                    key: Key::Period,
                    physical_key: Some(Key::Period),
                    pressed: false,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
        |ui| {
            e.draw(ui);
            e.develop_key_steps(ui.ctx(), false);
        },
    );
    out.textures_delta.clear();
    assert_eq!(e.core.panels.edit_category, EditCategory::Basic);

    // Existing shortcuts (Q for Spot Removal, Shift+W for Masking) still work.
    tap(&mut e, Key::Q, Modifiers::NONE);
    assert_eq!(e.view.tool(), Tool::Remove);
    tap(&mut e, Key::W, Modifiers::SHIFT);
    assert_eq!(e.view.tool(), Tool::Mask);
}

/// Clicking module chips inside the Visual Fingerprint card jumps straight to
/// the matching Edit category (or opens Masking for `Masks`), while `+N more`
/// stays non-clickable.
#[test]
fn fingerprint_module_chips_jump_to_matching_category_and_masking() {
    use crate::app::develop::state::Tool;
    use crate::app::presets::fingerprint::{FingerprintJump, chip_id, chip_jump};
    use crate::app::shell::panels::{DevelopTab, EditCategory, WorkspacePanel};

    assert_eq!(
        chip_jump("Color Mixer"),
        Some(FingerprintJump::Category(EditCategory::Color))
    );
    assert_eq!(
        chip_jump("Noise Reduction"),
        Some(FingerprintJump::Category(EditCategory::Detail))
    );
    assert_eq!(
        chip_jump("Lens"),
        Some(FingerprintJump::Category(EditCategory::Optics))
    );
    assert_eq!(chip_jump("Masks"), Some(FingerprintJump::Mask));
    assert_eq!(chip_jump("+3 more"), None);

    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    let img = blue_image();
    e.core.document.metadata = Some(img.metadata.clone());
    e.core.document.set_image(img);
    let mut settings = std::collections::BTreeMap::new();
    settings.insert("Exposure2012".into(), "+0.25".into());
    settings.insert("HueAdjustmentRed".into(), "+10".into());
    settings.insert("LensProfileEnable".into(), "1".into());
    let mut local = std::collections::BTreeMap::new();
    local.insert(
        "MaskGroupBasedCorrections".into(),
        crate::xmp::local::Node::List(Vec::new()),
    );
    let preset = crate::xmp::Preset {
        id: "test/rich".into(),
        name: "Rich".into(),
        group: "Test".into(),
        path: Default::default(),
        settings,
        curves: Default::default(),
        look: String::new(),
        blockers: Vec::new(),
        notes: Vec::new(),
        photo_settings: false,
        local,
        builtin: false,
    };
    let _ = e.core.presets.next_scan();
    e.core.presets.library = std::sync::Arc::new(crate::presets::Library {
        presets: vec![preset],
        errors: Vec::new(),
    });
    e.core.presets.selected = "test/rich".into();

    let click_chip = |e: &mut Editor, label: &str| {
        e.set_develop_tab(DevelopTab::Presets);
        assert!(e.open_develop_tabs());
        for _ in 0..3 {
            panel_frame(e, vec![], FocusedButton::No);
        }
        let at = ctx
            .read_response(chip_id(label))
            .unwrap_or_else(|| panic!("missing chip {label}"))
            .rect
            .center();
        let btn = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        panel_frame(e, vec![egui::Event::PointerMoved(at)], FocusedButton::No);
        panel_frame(e, vec![btn(true)], FocusedButton::No);
        panel_frame(e, vec![btn(false)], FocusedButton::No);
        for _ in 0..2 {
            panel_frame(e, vec![], FocusedButton::No);
        }
    };

    click_chip(&mut e, "Color Mixer");
    assert!(!e.panel_shown(WorkspacePanel::Presets));
    assert_eq!(e.core.panels.edit_category, EditCategory::Color);

    click_chip(&mut e, "Lens");
    assert!(!e.panel_shown(WorkspacePanel::Presets));
    assert_eq!(e.core.panels.edit_category, EditCategory::Optics);

    click_chip(&mut e, "Masks");
    assert!(!e.panel_shown(WorkspacePanel::Presets));
    assert_eq!(e.view.tool(), Tool::Mask);

    // In Before-only view the Masks chip must not be interactive or open Masking.
    e.view.set_tool(Tool::None);
    e.view.compare = crate::app::develop::before_after::Compare::BeforeOnly;
    e.set_develop_tab(DevelopTab::Presets);
    assert!(e.open_develop_tabs());
    for _ in 0..3 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    assert!(
        ctx.read_response(chip_id("Masks")).is_none(),
        "Masks chip should not register click interaction in Before-only view"
    );
}

/// Whole-window mode (`F`) must reveal chrome rather than inverting the saved
/// `Right`/`Adjustments`/`Presets` visibility when category or tab commands run.
#[test]
fn category_and_tab_commands_in_whole_window_mode_do_not_invert_panels() {
    use crate::app::shell::panels::{DevelopTab, EditCategory, WorkspacePanel};
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    assert!(e.panel_shown(WorkspacePanel::Right));
    assert!(e.panel_shown(WorkspacePanel::Adjustments));

    // Enter whole-window mode (all panels hidden via chrome, layout still Shown).
    e.toggle_chrome();
    assert!(e.core.chrome.hidden(Module::Develop));
    assert!(!e.panel_shown(WorkspacePanel::Right));

    e.show_develop_edit_category(EditCategory::Color);
    assert!(!e.core.chrome.hidden(Module::Develop));
    assert!(e.panel_shown(WorkspacePanel::Right));
    assert!(e.panel_shown(WorkspacePanel::Adjustments));
    assert!(!e.panel_shown(WorkspacePanel::Presets));
    assert_eq!(e.core.panels.edit_category, EditCategory::Color);

    // Same for opening a tab while in whole-window mode.
    e.toggle_chrome();
    assert!(e.core.chrome.hidden(Module::Develop));
    e.set_develop_tab(DevelopTab::Presets);
    assert!(e.open_develop_tabs());
    assert!(!e.core.chrome.hidden(Module::Develop));
    assert!(e.panel_shown(WorkspacePanel::Right));
    assert!(e.panel_shown(WorkspacePanel::Presets));
}

/// Solo Mode stays scoped to the active Edit category so enabling it in Basic
/// never leaves Detail, Color, Optics, or Effects collapsed when switched to.
#[test]
fn solo_mode_stays_scoped_to_each_edit_category() {
    use crate::app::shell::panels::EditCategory;
    use crate::app::ui::widgets::{open_section, section_is_open, set_solo_mode};
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    e.core.document.set_image(blue_image());

    // Visit Basic and Detail so both scopes exist, turn Solo Mode on in Basic,
    // and open Basic.
    e.set_edit_category(EditCategory::Detail);
    panel_frame(&mut e, vec![], FocusedButton::No);
    e.set_edit_category(EditCategory::Basic);
    panel_frame(&mut e, vec![], FocusedButton::No);
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1440., 900.))),
            ..Default::default()
        },
        |ui| {
            let _side = crate::app::ui::widgets::SectionSide::enter_scoped(
                ui,
                crate::app::ui::widgets::SectionGroup::DevelopRight,
                EditCategory::Basic.label(),
                &["Basic", "Tone Curve", "Negative"],
            );
            set_solo_mode(ui, true);
            open_section(ui, "Basic");
            assert!(!section_is_open(ui, "Tone Curve"));
            assert!(
                section_is_open(ui, "Detail"),
                "Solo Mode in Basic must not collapse Detail"
            );
            assert!(
                section_is_open(ui, "Color Mixer"),
                "Solo Mode in Basic must not collapse Color Mixer"
            );
        },
    );
    out.textures_delta.clear();
}

/// Switching Lens Corrections from Manual back to Profile (or leaving Optics)
/// puts away the Fringe Color Selector (`Tool::Defringe`).
#[test]
fn defringe_picker_clears_when_leaving_optics_manual() {
    use crate::app::develop::state::Tool;
    use crate::app::shell::panels::EditCategory;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.core.module = Module::Develop;
    e.onboarding.visible = false;
    e.set_edit_category(EditCategory::Optics);
    e.view.lens_manual = true;
    e.view.set_tool(Tool::Defringe);
    e.reconcile_view();
    assert_eq!(e.view.tool(), Tool::Defringe);

    e.view.lens_manual = false;
    e.reconcile_view();
    assert_eq!(e.view.tool(), Tool::None);

    e.view.lens_manual = true;
    e.view.set_tool(Tool::Defringe);
    e.set_edit_category(EditCategory::Basic);
    e.reconcile_view();
    assert_eq!(e.view.tool(), Tool::None);

    // Switching the right panel to Presets also puts away Defringe and PointColor.
    e.set_edit_category(EditCategory::Optics);
    e.view.lens_manual = true;
    e.view.set_tool(Tool::Defringe);
    assert!(e.open_develop_tabs());
    e.reconcile_view();
    assert_eq!(e.view.tool(), Tool::None);
}

/// Tone Curve's Levels disclosure starts collapsed when untouched, expands on
/// click, auto-opens when a photo carries non-default Levels values, stays open
/// when a slider crosses its default value mid-drag, and resets per photo.
#[test]
fn tone_curve_levels_starts_collapsed_and_auto_opens_when_edited() {
    let run_frame = |ctx: &egui::Context, e: &mut Editor, events: Vec<egui::Event>| {
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360., 3000.))),
                events,
                ..Default::default()
            },
            |ui| {
                let _side = crate::app::ui::widgets::SectionSide::enter(
                    ui,
                    crate::app::ui::widgets::SectionGroup::DevelopRight,
                );
                e.controls(ui);
            },
        );
        out.textures_delta.clear();
        out.platform_output.accesskit_update.unwrap()
    };

    // 1. Untouched starts collapsed, expands on click, and closing it does NOT
    //    prevent the next edited photo from auto-opening after clear_document().
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    let untouched = run_frame(&ctx, &mut e, vec![]);
    assert!(
        labelled(&untouched, "Black point").is_none(),
        "Levels sliders stay collapsed when untouched"
    );
    let btn = labelled(&untouched, "Levels").expect("Levels disclosure button");
    let [down, up] = press_and_release(centre(btn));
    run_frame(&ctx, &mut e, down);
    run_frame(&ctx, &mut e, up);
    let opened = run_frame(&ctx, &mut e, vec![]);
    assert!(
        labelled(&opened, "Black point").is_some(),
        "clicking Levels expands its sliders"
    );
    // Close it again, then move to a new photo with non-default Levels.
    let btn = labelled(&opened, "Levels").expect("Levels disclosure button");
    let [down, up] = press_and_release(centre(btn));
    run_frame(&ctx, &mut e, down);
    run_frame(&ctx, &mut e, up);
    assert!(labelled(&run_frame(&ctx, &mut e, vec![]), "Black point").is_none());

    e.view.clear_document();
    e.core.document.edit.setup_mut().midtone = 1.35;
    let edited = run_frame(&ctx, &mut e, vec![]);
    assert!(
        labelled(&edited, "Black point").is_some(),
        "non-default Levels auto-opens on a new photo even after earlier manual close"
    );

    // 2. Returning midtone to 1.0 (as happens mid-drag across the magnetic
    //    detent) must NOT collapse Levels out from under the pointer.
    e.core.document.edit.setup_mut().midtone = 1.0;
    let after_detent = run_frame(&ctx, &mut e, vec![]);
    assert!(
        labelled(&after_detent, "Black point").is_some(),
        "Levels must not collapse mid-drag when values cross default"
    );
}

/// Visual shots of all 5 Edit categories, Optics Profile vs Manual, edited dots
/// on the 44 pt right rail, Presets with clickable Visual Fingerprint chips, and
/// narrow width (`ADJUSTMENTS_MIN`).
#[test]
fn shots_of_develop_edit_categories() -> anyhow::Result<()> {
    use crate::app::shell::panels::{DevelopTab, EditCategory, PanelChange, WorkspacePanel};
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let catalog_path = dir.path().join("Photos.rawmakase");
    let root = dir.path().join("Edit Categories RAW");
    std::fs::create_dir_all(&root)?;
    for name in ["DSCF0201.RAF", "DSCF0202.RAF", "DSCF0203.RAF"] {
        std::fs::write(root.join(name), b"fixture")?;
    }
    let mut catalog = crate::catalog::Catalog::create(&catalog_path)?;
    catalog.add_folder(&root)?;
    drop(catalog);

    let setup_window = |e: &mut Editor,
                        ctx: &egui::Context,
                        category: EditCategory,
                        lens_manual: bool,
                        presets_open: bool| {
        let lib = library::Library::load(&catalog_path, ctx.clone()).expect("catalog");
        lib.volumes.wait();
        let first = lib.session.photos().first().map(|p| p.id);
        e.set_library(lib);
        if let Some(id) = first {
            e.core.library.as_mut().unwrap().select(Some(id));
            e.core.document.catalog_photo = Some(id);
        }
        e.core.module = Module::Develop;
        e.onboarding.visible = false;
        let mut image = (*blue_image()).clone();
        image.metadata.iso = 800.;
        image.metadata.focal = 35.;
        image.metadata.aperture = 2.0;
        image.metadata.shutter = 1. / 250.;
        image.metadata.width = 6000;
        image.metadata.height = 4000;
        image.metadata.lens_model = "XF35mmF1.4 R".into();
        e.core.document.metadata = Some(image.metadata.clone());
        e.core.document.set_image(std::sync::Arc::new(image));
        let (pw, ph) = (480usize, 320usize);
        let mut rgba = Vec::with_capacity(pw * ph * 4);
        for y in 0..ph {
            for x in 0..pw {
                let fx = x as f32 / pw as f32;
                let fy = y as f32 / ph as f32;
                let r = (36. + 185. * (1. - fy) * (0.35 + 0.65 * fx)) as u8;
                let g = (46. + 145. * (1. - (fy - 0.38).abs() * 1.35).max(0.)) as u8;
                let b = (68. + 148. * fy * (1. - 0.35 * fx)) as u8;
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        e.preview.texture = Some(
            ctx.load_texture(
                "edit-categories-shot-photo",
                egui::ColorImage::from_rgba_unmultiplied([pw, ph], &rgba),
                egui::TextureOptions::LINEAR,
            )
            .into(),
        );
        e.preview.histogram.bins = {
            let mut bins = [[0u32; 256]; 3];
            for (ch, center, spread, peak, base) in [
                (0usize, 0.58f32, 0.22f32, 420.0f32, 20u32),
                (1, 0.48, 0.24, 460.0, 24),
                (2, 0.38, 0.21, 390.0, 18),
            ] {
                for (i, slot) in bins[ch].iter_mut().enumerate() {
                    let t = i as f32 / 255.;
                    *slot = (peak * (-((t - center) / spread).powi(2)).exp()) as u32 + base;
                }
            }
            bins
        };
        // Seed defaults and apply realistic edits across Basic, Color, and
        // Effects so edited dots show on those three rail buttons and headers.
        let defaults = e.core.document.edit.recipe().clone();
        e.core.document.defaults = Some(crate::raw_defaults::Resolved {
            recipe: defaults,
            name: String::new(),
            note: None,
        });
        e.core
            .document
            .edit
            .change(Some(crate::app::history::Step::new("Adjust", "")), |r| {
                r.exposure = 0.35;
                r.contrast = 0.14;
                r.highlights = -0.22;
                r.shadows = 0.28;
                r.vibrance = 0.12;
                r.effects.shadow_tint = 0.12;
                r.effects.grain = 0.22;
                r.effects.vignette = -0.18;
            });
        e.set_edit_category(category);
        e.view.lens_manual = lens_manual;
        let _ = e.core.presets.next_scan();
        let mut settings = std::collections::BTreeMap::new();
        settings.insert("Exposure2012".into(), "+0.35".into());
        settings.insert("Contrast2012".into(), "+14".into());
        settings.insert("Highlights2012".into(), "-22".into());
        settings.insert("Shadows2012".into(), "+28".into());
        settings.insert("GrainAmount".into(), "22".into());
        settings.insert("HueAdjustmentRed".into(), "+12".into());
        settings.insert("LensProfileEnable".into(), "1".into());
        let mut curves = std::collections::BTreeMap::new();
        curves.insert(
            "ToneCurvePV2012".into(),
            crate::color::curve::ToneCurve {
                points: vec![[0., 0.04], [0.25, 0.21], [0.75, 0.80], [1., 0.97]],
                smooth: true,
                natural: true,
            },
        );
        e.core.presets.library = std::sync::Arc::new(crate::presets::Library {
            presets: vec![crate::xmp::Preset {
                id: "Film/Portra 400".into(),
                name: "Portra 400".into(),
                group: "Film".into(),
                path: std::path::PathBuf::from("Portra 400.xmp"),
                settings,
                curves,
                look: String::new(),
                blockers: Vec::new(),
                notes: Vec::new(),
                photo_settings: false,
                local: std::collections::BTreeMap::from([(
                    "MaskGroupBasedCorrections".into(),
                    crate::xmp::local::Node::List(Vec::new()),
                )]),
                builtin: false,
            }],
            errors: Vec::new(),
        });
        e.refresh_preset_support();
        e.core.presets.selected = "Film/Portra 400".into();
        e.set_develop_tab(DevelopTab::Presets);
        if e.panel_shown(WorkspacePanel::Presets) != presets_open {
            e.change_panels(PanelChange::Toggle(WorkspacePanel::Presets));
        }
    };

    let draw_window = |e: &mut Editor, ctx: &egui::Context| {
        let mut ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::new("edit-categories-shot"),
            egui::UiBuilder::new()
                .layer_id(egui::LayerId::background())
                .max_rect(ctx.content_rect()),
        );
        e.draw(&mut ui);
    };

    for (name, cat, manual, presets) in [
        ("edit-cat-basic-1440", EditCategory::Basic, false, false),
        ("edit-cat-color-1440", EditCategory::Color, false, false),
        ("edit-cat-detail-1440", EditCategory::Detail, false, false),
        (
            "edit-cat-optics-profile-1440",
            EditCategory::Optics,
            false,
            false,
        ),
        (
            "edit-cat-optics-manual-1440",
            EditCategory::Optics,
            true,
            false,
        ),
        ("edit-cat-effects-1440", EditCategory::Effects, false, false),
        ("edit-cat-presets-1440", EditCategory::Basic, false, true),
    ] {
        crate::app::ui::shots::shot(
            name,
            egui::vec2(1440., 900.),
            move |e, ctx| setup_window(e, ctx, cat, manual, presets),
            draw_window,
        );
    }
    crate::app::ui::shots::shot(
        "edit-cat-tone-curve-1440",
        egui::vec2(1440., 900.),
        move |e, ctx| {
            setup_window(e, ctx, EditCategory::Basic, false, false);
            ctx.data_mut(|d| {
                d.get_temp_mut_or_default::<std::collections::BTreeSet<String>>(
                    crate::app::ui::widgets::collapsed_sections_id(),
                )
                .insert("Basic".into());
            });
        },
        draw_window,
    );
    Ok(())
}
