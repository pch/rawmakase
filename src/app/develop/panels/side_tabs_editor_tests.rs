//! Editor tests of `side_tabs`: Develop's tab panel on either side of the photo.
use crate::app::develop::panels::side_tabs::rail_id;
use crate::app::preferences::session::Session;
use crate::app::shell::panels::{DevelopTab, TabsSide, WorkspacePanel};
use crate::app::testing::*;
use crate::app::*;
use eframe::egui::{Pos2, Rect, Vec2};

/// A frame of the whole window, wide enough for the tab panel beside the
/// catalog's sidebar and the adjustments. Returns the accessibility tree.
fn wide_frame(e: &mut Editor, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1800., 1000.))),
            events,
            ..Default::default()
        },
        |ui| e.draw(ui),
    );
    output.textures_delta.clear();
    output
        .platform_output
        .accesskit_update
        .expect("accessibility is on")
}

fn develop(session: Session) -> Editor {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut e = Editor::with_context(&ctx, None, session, None);
    e.module = Module::Develop;
    e.onboarding.visible = false;
    for _ in 0..3 {
        wide_frame(&mut e, vec![]);
    }
    e
}

/// The tab panel's place, if it is drawn.
fn tab_panel(e: &Editor) -> Option<Rect> {
    e.context
        .read_response(egui::Id::new("presets").with("__resize"))
        .map(|_| {
            egui::containers::panel::PanelState::load(&e.context, egui::Id::new("presets"))
                .expect("a drawn panel keeps its state")
                .outer_rect
        })
}

fn adjustments_drawn(e: &Editor) -> bool {
    e.context
        .read_response(egui::Id::new("adjustments").with("__resize"))
        .is_some()
}

fn on_the_left() -> Session {
    Session {
        develop_tabs_side: TabsSide::Left,
        ..Default::default()
    }
}

#[test]
fn on_the_right_by_default_the_tab_panel_sits_between_the_photo_and_adjustments() {
    let e = develop(Session::default());
    let panel = tab_panel(&e).expect("room for the tab panel");
    let photo = e.drop_area.expect("the photo's place");
    assert!(panel.left() >= photo.right() - 1., "{panel:?} {photo:?}");
    let rail = e
        .context
        .read_response(rail_id(DevelopTab::Presets))
        .unwrap();
    assert!(rail.rect.left() > panel.right());
}

#[test]
fn on_the_left_the_tab_panel_sits_between_the_sidebar_and_the_photo() {
    let e = develop(on_the_left());
    let panel = tab_panel(&e).expect("room for the tab panel");
    let photo = e.drop_area.expect("the photo's place");
    assert!(panel.right() <= photo.left() + 1., "{panel:?} {photo:?}");
    // Clear of the catalog's sidebar, its tabs' buttons on a rail of their own
    // between them.
    let sidebar =
        egui::containers::panel::PanelState::load(&e.context, egui::Id::new("library-sidebar"))
            .expect("the sidebar")
            .outer_rect;
    let rail = e
        .context
        .read_response(rail_id(DevelopTab::History))
        .expect("the History button")
        .rect;
    assert!(rail.left() >= sidebar.right(), "{rail:?} {sidebar:?}");
    assert!(rail.right() <= panel.left(), "{rail:?} {panel:?}");
    // The adjustments and their rail stay on the right.
    assert!(adjustments_drawn(&e));
    assert!(
        e.context
            .read_response(crate::app::develop::panels::side_tabs::edit_id())
            .unwrap()
            .rect
            .left()
            > photo.right()
    );
}

/// What Develop draws around the photo, in a frame of [`wide_frame`].
#[derive(Debug, PartialEq, Eq)]
struct Drawn {
    sidebar: bool,
    /// Where the Presets and History buttons are: `Some(true)` on a rail
    /// left of the photo, `Some(false)` on the right rail.
    tab_buttons: Option<bool>,
    tab_panel: bool,
    adjustments: bool,
    right_rail: bool,
}
fn drawn(e: &Editor) -> Drawn {
    let ctx = &e.context;
    let photo = e.drop_area.expect("the photo's place");
    Drawn {
        sidebar: ctx
            .read_response(egui::Id::new("library-sidebar").with("__resize"))
            .is_some(),
        tab_buttons: ctx
            .read_response(rail_id(DevelopTab::Presets))
            .map(|r| r.rect.right() <= photo.left()),
        tab_panel: tab_panel(e).is_some(),
        adjustments: adjustments_drawn(e),
        right_rail: ctx
            .read_response(crate::app::develop::panels::side_tabs::edit_id())
            .is_some(),
    }
}
/// A key pressed, then a frame for the panels to settle.
fn key(e: &mut Editor, key: egui::Key, modifiers: egui::Modifiers) -> Drawn {
    wide_frame(e, key_down(key, modifiers));
    wide_frame(e, vec![]);
    drawn(e)
}
const NONE: egui::Modifiers = egui::Modifiers::NONE;
const SHIFT: egui::Modifiers = egui::Modifiers::SHIFT;

#[test]
fn on_the_left_each_key_hides_its_own_part() {
    let mut e = develop(on_the_left());
    let all = Drawn {
        sidebar: true,
        tab_buttons: Some(true),
        tab_panel: true,
        adjustments: true,
        right_rail: true,
    };
    assert_eq!(drawn(&e), all);
    // F7 hides the catalog's sidebar alone: Presets and History stay, their
    // rail at the window's left edge.
    let no_sidebar = Drawn {
        sidebar: false,
        ..all
    };
    assert_eq!(key(&mut e, egui::Key::F7, NONE), no_sidebar);
    let rail = e
        .context
        .read_response(rail_id(DevelopTab::Presets))
        .unwrap()
        .rect;
    assert!(rail.left() < 20., "{rail:?} hugs the window's edge");
    assert!(tab_panel(&e).unwrap().right() <= e.drop_area.unwrap().left() + 1.);
    // Shift+F8 folds the panel; its rail stays to bring it back.
    let folded = Drawn {
        tab_panel: false,
        ..no_sidebar
    };
    assert_eq!(key(&mut e, egui::Key::F8, SHIFT), folded);
    assert_eq!(key(&mut e, egui::Key::F8, SHIFT), no_sidebar);
    assert_eq!(key(&mut e, egui::Key::F7, NONE), all);
    // F8 hides the adjustments and their rail, not the left side.
    let no_right = Drawn {
        adjustments: false,
        right_rail: false,
        ..all
    };
    assert_eq!(key(&mut e, egui::Key::F8, NONE), no_right);
    assert_eq!(key(&mut e, egui::Key::F8, NONE), all);
    // Tab hides every side panel, the left rail too, and brings them back.
    let none = Drawn {
        sidebar: false,
        tab_buttons: None,
        tab_panel: false,
        adjustments: false,
        right_rail: false,
    };
    assert_eq!(key(&mut e, egui::Key::Tab, NONE), none);
    assert_eq!(key(&mut e, egui::Key::Tab, NONE), all);
    // So does hiding each by hand: the left rail goes with the last of them.
    key(&mut e, egui::Key::F7, NONE);
    key(&mut e, egui::Key::F8, SHIFT);
    assert_eq!(key(&mut e, egui::Key::F8, NONE), none);
    // The sidebar's state is the Library's too, as before.
    e.module = Module::Library;
    assert!(!e.panel_shown(WorkspacePanel::Left));
}

#[test]
fn on_the_right_each_key_hides_its_own_part_as_before() {
    let mut e = develop(Session::default());
    let all = Drawn {
        sidebar: true,
        tab_buttons: Some(false),
        tab_panel: true,
        adjustments: true,
        right_rail: true,
    };
    assert_eq!(drawn(&e), all);
    let no_sidebar = Drawn {
        sidebar: false,
        ..all
    };
    assert_eq!(key(&mut e, egui::Key::F7, NONE), no_sidebar);
    assert_eq!(key(&mut e, egui::Key::F7, NONE), all);
    let folded = Drawn {
        tab_panel: false,
        ..all
    };
    assert_eq!(key(&mut e, egui::Key::F8, SHIFT), folded);
    assert_eq!(key(&mut e, egui::Key::F8, SHIFT), all);
    // F8 takes the right side whole: the rail, its tab buttons and panel.
    let no_right = Drawn {
        tab_buttons: None,
        tab_panel: false,
        adjustments: false,
        right_rail: false,
        ..all
    };
    assert_eq!(key(&mut e, egui::Key::F8, NONE), no_right);
    assert_eq!(key(&mut e, egui::Key::F8, NONE), all);
    let none = Drawn {
        sidebar: false,
        tab_buttons: None,
        tab_panel: false,
        adjustments: false,
        right_rail: false,
    };
    assert_eq!(key(&mut e, egui::Key::Tab, NONE), none);
    assert_eq!(key(&mut e, egui::Key::Tab, NONE), all);
}

fn button(at: Pos2, button: egui::PointerButton, pressed: bool) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(at),
        egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

/// Right-clicks the Presets button on whichever rail has it, and chooses `item`.
fn move_by_menu(e: &mut Editor, item: &str) {
    let at = e
        .context
        .read_response(rail_id(DevelopTab::Presets))
        .expect("the Presets button")
        .rect
        .center();
    wide_frame(e, button(at, egui::PointerButton::Secondary, true));
    wide_frame(e, button(at, egui::PointerButton::Secondary, false));
    let tree = wide_frame(e, vec![]);
    let row = centre(labelled(&tree, item).unwrap_or_else(|| panic!("{item} in the menu")));
    wide_frame(e, button(row, egui::PointerButton::Primary, true));
    wide_frame(e, button(row, egui::PointerButton::Primary, false));
    wide_frame(e, vec![]);
    wide_frame(e, vec![]);
}

#[test]
fn a_right_click_on_a_tab_moves_the_panel_and_the_session_keeps_it() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("session.json");
    // Written to a file of its own, without the launch a session file brings.
    let mut e = develop(Session::default());
    e.session.set_file(Some(file.clone()));
    move_by_menu(&mut e, "Show on the Left");
    assert_eq!(e.panels.develop_tabs_side, TabsSide::Left);
    let photo = e.drop_area.unwrap();
    assert!(tab_panel(&e).expect("drawn").right() <= photo.left() + 1.);
    let saved: Session = serde_json::from_slice(&std::fs::read(&file)?)?;
    assert_eq!(saved.develop_tabs_side, TabsSide::Left);
    // And back, from the left rail.
    move_by_menu(&mut e, "Show on the Right");
    assert_eq!(e.panels.develop_tabs_side, TabsSide::Right);
    assert!(tab_panel(&e).expect("drawn").left() >= e.drop_area.unwrap().right() - 1.);
    let saved: Session = serde_json::from_slice(&std::fs::read(&file)?)?;
    assert_eq!(saved.develop_tabs_side, TabsSide::Right);
    Ok(())
}

/// Develop with the adjustments and the tab panel on either side, with the
/// catalog's sidebar, and on the left also without it, at a laptop's width
/// and a wide one: `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_develops_tab_panel() -> anyhow::Result<()> {
    let window = |e: &mut Editor, ctx: &egui::Context| {
        let mut ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::new("tabs-shot"),
            egui::UiBuilder::new()
                .layer_id(egui::LayerId::background())
                .max_rect(ctx.content_rect()),
        );
        e.draw(&mut ui);
    };
    let (dir, _, _) = editor_with_catalog(&["one.ARW", "two.ARW", "three.ARW"])?;
    let catalog = dir.path().join("test.rawmakase");
    for (side, sidebar, side_name) in [
        (TabsSide::Right, true, "right"),
        (TabsSide::Left, true, "left"),
        (TabsSide::Left, false, "left-no-sidebar"),
    ] {
        for (tab, tab_name) in [
            (DevelopTab::Presets, "presets"),
            (DevelopTab::History, "history"),
        ] {
            for (size, size_name) in [
                (egui::vec2(1512., 982.), "laptop"),
                (egui::vec2(2560., 1300.), "wide"),
            ] {
                crate::app::ui::shots::shot(
                    &format!("develop-tabs-{side_name}-{tab_name}-{size_name}"),
                    size,
                    |e, ctx| {
                        let library = crate::app::library::Library::load(&catalog, ctx.clone())
                            .expect("the catalog");
                        e.library = Some(Box::new(library));
                        e.module = Module::Develop;
                        e.onboarding.visible = false;
                        e.panels.develop_tabs_side = side;
                        e.panels.develop_tab = tab;
                        if !sidebar {
                            e.change_panels(crate::app::shell::panels::PanelChange::Toggle(
                                WorkspacePanel::Left,
                            ));
                        }
                        e.document.metadata = Some(blue_image().metadata.clone());
                        e.document.set_image(blue_image());
                    },
                    window,
                );
            }
        }
    }
    Ok(())
}
