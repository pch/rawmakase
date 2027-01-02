//! Open Recent: which catalogs it offers as they are opened, what choosing one
//! does, and how the Catalog menu shows them.
use crate::app::Editor;
use crate::app::preferences::recent_catalogs::RecentCatalogs;
use crate::app::preferences::session::Session;
use crate::catalog::{Catalog, CatalogLocation};
use crate::platform::menu::Action;
use eframe::egui;
use std::path::{Path, PathBuf};

fn editor(session: Session, file: Option<PathBuf>) -> Editor {
    let mut editor = Editor::with_context(&egui::Context::default(), None, session, file);
    editor.onboarding.visible = false;
    editor
}
fn catalog(dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let path = dir.join(format!("{name}.rawmakase"));
    Catalog::create(&path)?;
    Ok(path)
}
/// Takes events until the catalog being opened has opened or failed to.
fn settle(editor: &mut Editor) -> anyhow::Result<()> {
    let ctx = editor.context.clone();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while editor.core.activity.is_busy() {
        anyhow::ensure!(std::time::Instant::now() < until, "still opening");
        std::thread::sleep(std::time::Duration::from_millis(2));
        editor.events(&ctx);
    }
    Ok(())
}
fn open(editor: &mut Editor, path: &Path) -> anyhow::Result<()> {
    let ctx = editor.context.clone();
    editor.load_catalog(path.to_path_buf(), &ctx);
    settle(editor)
}
/// The list as the session file has it.
fn saved(file: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let session: Session = serde_json::from_slice(&std::fs::read(file)?)?;
    Ok(session
        .recent_catalogs
        .into_iter()
        .map(|c| c.path)
        .collect())
}
fn labels(editor: &Editor) -> Vec<String> {
    editor
        .recent_catalogs()
        .into_iter()
        .map(|r| r.label)
        .collect()
}
fn open_path(editor: &Editor) -> Option<PathBuf> {
    let library = editor.core.library.as_ref()?;
    let CatalogLocation::File(path) = library.session.catalog().location();
    Some(path.clone())
}

#[test]
fn opened_catalogs_are_offered_and_saved() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path();
    let file = folder.join("session.json");
    let (a, b) = (catalog(folder, "a")?, catalog(folder, "b")?);
    // As a release before the list left it: the catalog reopened is remembered.
    let session = Session {
        last_path: Some(a.clone()),
        onboarding_done: true,
        ..Default::default()
    };
    let mut e = editor(session, Some(file.clone()));
    let ctx = e.context.clone();
    assert!(!e.menu_state(Action::OpenRecent(0), &ctx).0);
    assert!(!e.menu_state(Action::ClearRecent, &ctx).0);

    settle(&mut e)?;
    assert!(labels(&e).is_empty(), "the open catalog isn't offered");
    open(&mut e, &b)?;
    assert_eq!(labels(&e), ["a"]);
    assert_eq!(saved(&file)?, [b.clone(), a.clone()]);

    // The menu's item opens it, and the one left takes its place.
    assert!(e.menu_state(Action::OpenRecent(0), &ctx).0);
    assert!(!e.menu_state(Action::OpenRecent(1), &ctx).0);
    e.menu_action(Action::OpenRecent(0), &ctx);
    settle(&mut e)?;
    assert_eq!(open_path(&e), Some(a.clone()));
    assert_eq!(labels(&e), ["b"]);

    e.menu_action(Action::ClearRecent, &ctx);
    assert!(labels(&e).is_empty());
    assert_eq!(saved(&file)?, [a]);
    assert!(b.exists(), "only the list is cleared");
    Ok(())
}

/// A catalog gone or on a drive that isn't connected: the open one stays open,
/// nothing is created in its place, and it stays offered for when it is back.
#[test]
fn a_recent_catalog_that_is_missing_leaves_the_open_one() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = catalog(dir.path(), "a")?;
    let missing = dir.path().join("missing.rawmakase");
    let mut e = editor(
        Session {
            recent_catalogs: vec![missing.clone().into()],
            ..Default::default()
        },
        None,
    );
    open(&mut e, &a)?;
    let ctx = e.context.clone();
    e.menu_action(Action::OpenRecent(0), &ctx);
    settle(&mut e)?;
    assert_eq!(open_path(&e), Some(a));
    assert!(!missing.exists());
    assert_eq!(labels(&e), ["missing"]);
    assert!(!e.core.activity.is_busy());
    let said = e.core.messages.line().to_string();
    assert!(said.contains("missing.rawmakase"), "{said}");
    Ok(())
}

/// A choice from the macOS menu that waited behind a key map command while
/// another catalog opened: its place in the list is another catalog's now, so
/// it opens none.
#[test]
fn a_choice_from_a_list_that_changed_since_opens_nothing() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path();
    let (a, b) = (catalog(folder, "a")?, catalog(folder, "b")?);
    let mut e = editor(Session::default(), None);
    open(&mut e, &a)?;
    open(&mut e, &b)?;
    let ctx = e.context.clone();
    // The menu as drawn, offering a.
    e.menu_actions(Vec::new(), &ctx);
    e.menu_commands.push("loupe");
    e.menu_actions(vec![Action::OpenRecent(0)], &ctx);
    assert!(!e.core.activity.is_busy(), "it waits for the command");
    open(&mut e, &a)?;
    e.menu_commands.clear();
    e.menu_actions(Vec::new(), &ctx);
    assert!(!e.core.activity.is_busy());
    assert_eq!(open_path(&e), Some(a));
    // Chosen from the list as it is, it opens.
    e.menu_actions(vec![Action::OpenRecent(0)], &ctx);
    settle(&mut e)?;
    assert_eq!(open_path(&e), Some(b));
    Ok(())
}

/// A click begun on a row of the Catalog menu's list and ended after another
/// catalog took the row's place opens neither.
#[test]
fn a_click_on_a_row_whose_catalog_changed_opens_nothing() {
    let list = |name: &str| {
        RecentCatalogs::from_session(&[std::env::temp_dir().join(name).into()]).offered()
    };
    let (a, b) = (list("a.rawmakase"), list("b.rawmakase"));
    let clicked = |released_over: &[_]| {
        let ctx = egui::Context::default();
        let at = egui::pos2(60., 20.);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let mut chosen = None;
        for (events, recent) in [
            (vec![egui::Event::PointerMoved(at)], &b[..]),
            (vec![button(true)], &b[..]),
            (vec![button(false)], released_over),
        ] {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                chosen = crate::app::shell::workspace::recent_rows(ui, recent);
            });
            output.textures_delta.clear();
        }
        chosen
    };
    assert_eq!(clicked(&b), Some(b[0].path.clone()));
    assert_eq!(clicked(&a), None);
}

/// The Catalog menu, with Open Recent on, off, and open.
#[test]
fn shots_of_open_recent_in_the_catalog_menu() {
    use egui_kittest::kittest::Queryable;
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return;
    }
    let many = [
        "2026/Matrimonio Rossi/Photos.rawmakase",
        "2025/Portraits/Photos.rawmakase",
        "2026/Landscapes.rawmakase",
        "2024/A very long catalog name that does not fit in the menu at all.rawmakase",
    ];
    for (name, recent, act) in [
        ("open-recent-empty", &[][..], false),
        ("open-recent-closed", &many[..], false),
        ("open-recent-open", &many[..], true),
    ] {
        crate::app::ui::shots::shot_after(
            name,
            egui::Vec2::new(600., 480.),
            move |e, _ctx| {
                let catalogs: Vec<_> = recent
                    .iter()
                    .map(|p| std::env::temp_dir().join(p).into())
                    .collect();
                e.core.session.recent_catalogs = RecentCatalogs::from_session(&catalogs);
                e.onboarding.visible = false;
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 268., |ui| e.catalog_menu(ui, ctx));
            },
            |harness| {
                if act {
                    harness.get_by_label("Open Recent").click();
                    harness.run_steps(4);
                }
            },
        );
    }
}
