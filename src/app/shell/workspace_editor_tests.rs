//! Editor tests of `workspace`: the whole editor driven through its frames.
use crate::app::testing::*;
use crate::app::*;
use crate::camera_data::Metadata;
use eframe::egui::{Pos2, Rect};

#[test]
fn a_tools_drawer_takes_the_adjustments_place_beside_the_tabs() {
    // The rail's first group (Edit and the tools) switches the adjustments
    // panel; Presets and History keep their panel beside it.
    use crate::app::develop::panels::side_tabs::{edit_id, rail_id};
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
    // Room for the tab panel beside the photo.
    assert!(e.change_panels(PanelChange::Toggle(WorkspacePanel::Left)));
    let tabs_drawn = |ctx: &egui::Context| {
        ctx.read_response(egui::Id::new("presets").with("__resize"))
            .is_some()
    };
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
        panel_frame(e, vec![], FocusedButton::No);
    };
    for _ in 0..3 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    assert!(tabs_drawn(&ctx));
    // Crop's drawer leaves the Presets tab open.
    e.view.set_tool(crate::app::develop::state::Tool::Crop);
    panel_frame(&mut e, vec![], FocusedButton::No);
    assert!(tabs_drawn(&ctx));
    // Switching the tab keeps the tool.
    click(&mut e, rail_id(DevelopTab::History));
    assert_eq!(e.core.panels.develop_tab, DevelopTab::History);
    assert_eq!(e.view.tool(), crate::app::develop::state::Tool::Crop);
    assert!(tabs_drawn(&ctx));
    // Edit closes the drawer, the tab panel stays.
    click(&mut e, edit_id());
    assert_eq!(e.view.tool(), crate::app::develop::state::Tool::None);
    assert!(tabs_drawn(&ctx));
    // Folding the tabs leaves a tool open.
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    click(&mut e, rail_id(DevelopTab::History));
    assert!(!tabs_drawn(&ctx));
    assert_eq!(e.view.tool(), crate::app::develop::state::Tool::Mask);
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
fn a_narrow_window_folds_develops_tabs_until_one_is_asked_for() {
    use crate::app::develop::panels::side_tabs::rail_id;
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
    let drawn = |ctx: &egui::Context| {
        ctx.read_response(egui::Id::new("presets").with("__resize"))
            .is_some()
    };
    for _ in 0..3 {
        panel_frame(&mut e, vec![], FocusedButton::No);
    }
    // 1200 points leave no room for it beside the sidebar and adjustments:
    // folded to its rail, the photo keeps its width.
    assert!(e.panel_shown(WorkspacePanel::Presets));
    assert!(!drawn(&ctx));
    assert!(e.view.viewport.x > 400.);
    let at = ctx
        .read_response(rail_id(DevelopTab::History))
        .expect("the rail's History button")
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
    panel_frame(&mut e, vec![], FocusedButton::No);
    // Asked for, it opens on that tab; the layout saved is unchanged.
    assert_eq!(e.core.panels.develop_tab, DevelopTab::History);
    assert!(drawn(&ctx));
    assert!(e.panel_shown(WorkspacePanel::Presets));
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
    // Develop's tab panel last, with room made for it by hiding the sidebar.
    for (module, panels) in [
        (Module::Library, &["library-sidebar", "library-info"][..]),
        (Module::Develop, &["library-sidebar", "adjustments"][..]),
        (Module::Develop, &["presets"][..]),
    ] {
        e.core.module = module;
        if panels == ["presets"] {
            e.change_panels(crate::app::shell::panels::PanelChange::Toggle(
                crate::app::shell::panels::WorkspacePanel::Left,
            ));
        }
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
    use crate::app::shell::workspace::{
        ADJUSTMENTS_MIN, LIBRARY_INFO_MIN, LIBRARY_SIDEBAR_MIN, PRESETS_MIN,
    };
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
        // Last: hiding the sidebar for it hides it in the Library too.
        (Module::Develop, "presets", 1200., PRESETS_MIN),
        (Module::Develop, "adjustments", 1200., ADJUSTMENTS_MIN),
    ] {
        e.core.module = module;
        // The window has room for Develop's tab panel without the sidebar.
        if panel == "presets" {
            e.change_panels(crate::app::shell::panels::PanelChange::Toggle(
                crate::app::shell::panels::WorkspacePanel::Left,
            ));
        }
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
            (Module::Develop, "presets") => inner("adjustments"),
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
    let presets = panel_rect(&ctx, "presets");

    // Status bar and filmstrip stay bounded horizontally between the left
    // sidebar and the leftmost right panel (Presets), while right panels & tool
    // rail run full window height down to screen.bottom().
    assert!(
        (status.left() - sidebar.right()).abs() <= 1.,
        "status {status:?} vs sidebar {sidebar:?}"
    );
    assert!(
        (status.right() - presets.left()).abs() <= 1.,
        "status right {:.1} != presets left {:.1}",
        status.right(),
        presets.left()
    );
    assert!(
        (status.bottom() - screen.bottom()).abs() <= 1.,
        "status bottom {:.1} != screen bottom {:.1}",
        status.bottom(),
        screen.bottom()
    );
    for (name, r) in [
        ("adjustments", adjustments),
        ("rail", rail),
        ("presets", presets),
    ] {
        assert!(
            (r.bottom() - screen.bottom()).abs() <= 1.,
            "{name} bottom {:.1} should reach screen bottom {:.1} (status top {:.1})",
            r.bottom(),
            screen.bottom(),
            status.top()
        );
    }
    // Filmstrip is bounded horizontally between left sidebar and leftmost right panel,
    // and sits directly above the status bar.
    assert!(
        (filmstrip.left() - sidebar.right()).abs() <= 1.,
        "filmstrip left {:.1} != sidebar right {:.1}",
        filmstrip.left(),
        sidebar.right()
    );
    assert!(
        (filmstrip.right() - presets.left()).abs() <= 1.,
        "filmstrip right {:.1} != presets left {:.1}",
        filmstrip.right(),
        presets.left()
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
