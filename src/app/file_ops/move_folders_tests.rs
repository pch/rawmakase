//! Moving several folders in the app: the folders chosen in the Folders
//! panel into one folder, with one question, one run and one line in the
//! top bar; driven by keys and frames on a catalog of synthetic files in a
//! temporary folder.
use super::move_folder_tests::editor_with_two_roots;
use super::move_tests::{folder, photo};
use super::tests::{settle, tap};
use crate::app::Editor;
use crate::catalog::RootId;
use eframe::egui::{Key, Modifiers};

/// Lightroom's day folders below `2023/` of `photos/`, and a second root
/// `elsewhere/` they go into.
fn days() -> anyhow::Result<(tempfile::TempDir, Editor, RootId, RootId)> {
    editor_with_two_roots(
        &[
            "2023/2023-04-20/a.RAF",
            "2023/2023-04-20/a.xmp",
            "2023/2023-04-21/b.RAF",
            "2023/2023-04-21/sub/c.RAF",
            "2023/2023-04-22/d.RAF",
        ],
        &["x.RAF"],
    )
}

fn chosen(root: RootId, folders: &[&str]) -> Vec<(RootId, String)> {
    folders.iter().map(|f| (root, (*f).to_string())).collect()
}

/// Says yes to the question.
fn confirm(e: &mut Editor) {
    tap(e, Key::Tab, Modifiers::NONE);
    tap(e, Key::Enter, Modifiers::NONE);
    settle(e);
}

#[test]
fn several_folders_move_into_another_root_with_one_question() -> anyhow::Result<()> {
    let (d, mut e, mine, other) = days()?;
    let (a, c) = (
        photo(&e, &d, "2023/2023-04-20/a.RAF"),
        photo(&e, &d, "2023/2023-04-21/sub/c.RAF"),
    );
    let day = folder(&e, "2023/2023-04-21").unwrap();
    let set = chosen(mine, &["2023/2023-04-20", "2023/2023-04-21"]);
    // Both shown, as when chosen in the Folders panel.
    e.core.library.as_mut().unwrap().select_folders_for_tests(&[
        &format!("root:{mine}/2023/2023-04-20"),
        &format!("root:{mine}/2023/2023-04-21"),
    ]);
    e.request_folders_move(set.clone(), other, String::new());
    settle(&mut e);
    let (title, lines, actions) = e.file_ops.question().expect("it asks");
    assert_eq!(title, "Move 2 folders into “elsewhere”?");
    assert_eq!(actions, ["Move"]);
    assert!(
        lines
            .iter()
            .any(|l| l == "The folders move on disk with the 3 photos and the folders in them."),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l == "2023-04-20, 2023-04-21"),
        "{lines:?}"
    );
    // Return alone cancels.
    tap(&mut e, Key::Enter, Modifiers::NONE);
    settle(&mut e);
    assert!(d.path().join("photos/2023/2023-04-20/a.RAF").is_file());
    e.request_folders_move(set, other, String::new());
    settle(&mut e);
    confirm(&mut e);
    assert!(!e.core.activity.is_busy());
    assert!(d.path().join("elsewhere/2023-04-20/a.xmp").is_file());
    assert!(d.path().join("elsewhere/2023-04-21/sub/c.RAF").is_file());
    assert!(d.path().join("photos/2023/2023-04-22/d.RAF").is_file());
    let path = |id| {
        e.core
            .library
            .as_ref()
            .unwrap()
            .photo(id)
            .unwrap()
            .path
            .clone()
    };
    assert_eq!(
        path(a).canonicalize()?,
        d.path().join("elsewhere/2023-04-20/a.RAF").canonicalize()?
    );
    assert_eq!(
        path(c).canonicalize()?,
        d.path()
            .join("elsewhere/2023-04-21/sub/c.RAF")
            .canonicalize()?
    );
    assert_eq!(folder(&e, "2023-04-21"), Some(day), "the same folder");
    assert_eq!(e.core.messages.line(), "Moved 2 folders into elsewhere");
    // What was shown still is, where the folders went.
    let library = e.core.library.as_ref().unwrap();
    let mut shown = library.selected_folder_keys();
    shown.sort();
    assert_eq!(
        shown,
        [
            format!("root:{other}/2023-04-20"),
            format!("root:{other}/2023-04-21")
        ]
    );
    Ok(())
}

#[test]
fn a_folder_that_can_t_go_stays_and_the_others_move() -> anyhow::Result<()> {
    let (d, mut e, mine, other) = days()?;
    // A file has the second one's name there.
    std::fs::write(d.path().join("elsewhere/2023-04-21"), b"notes")?;
    e.request_folders_move(
        chosen(mine, &["2023/2023-04-20", "2023/2023-04-21"]),
        other,
        String::new(),
    );
    settle(&mut e);
    let (title, lines, _) = e.file_ops.question().expect("it asks");
    assert_eq!(title, "Move 1 folder into “elsewhere”?");
    assert!(
        lines.iter().any(|l| l
            == "“2023-04-21” stays where it is: A file or folder named 2023-04-21 is already there."),
        "{lines:?}"
    );
    confirm(&mut e);
    assert!(!e.core.activity.is_busy());
    assert!(d.path().join("elsewhere/2023-04-20/a.RAF").is_file());
    assert!(d.path().join("photos/2023/2023-04-21/b.RAF").is_file());
    assert_eq!(
        e.core.messages.line(),
        "Moved 1 of 2 folders into elsewhere · 2023-04-21 stayed: \
         A file or folder named 2023-04-21 is already there."
    );
    // When none can go, nothing is asked, and the first says why.
    e.request_folders_move(chosen(mine, &["2023/2023-04-21"]), other, String::new());
    settle(&mut e);
    assert!(!e.file_ops.confirming());
    assert!(!e.core.activity.is_busy());
    let line = e.core.messages.line();
    assert!(line.starts_with("Folder not moved: "), "{line}");
    assert!(line.contains("already there"), "{line}");
    // A folder and one inside it refuse them all.
    e.request_folders_move(
        chosen(mine, &["2023", "2023/2023-04-21"]),
        other,
        String::new(),
    );
    settle(&mut e);
    let line = e.core.messages.line();
    assert!(line.contains("“2023-04-21” is inside “2023”"), "{line}");
    Ok(())
}

#[test]
fn a_folder_that_doesn_t_move_when_its_turn_comes_stays_and_the_rest_go() -> anyhow::Result<()> {
    let (d, mut e, mine, other) = days()?;
    e.request_folders_move(
        chosen(
            mine,
            &["2023/2023-04-20", "2023/2023-04-21", "2023/2023-04-22"],
        ),
        other,
        String::new(),
    );
    settle(&mut e);
    assert!(e.file_ops.confirming());
    // The second's name is taken there while the question is open.
    std::fs::write(d.path().join("elsewhere/2023-04-21"), b"notes")?;
    confirm(&mut e);
    assert!(!e.core.activity.is_busy());
    assert!(d.path().join("elsewhere/2023-04-20/a.RAF").is_file());
    assert!(d.path().join("photos/2023/2023-04-21/b.RAF").is_file());
    assert!(d.path().join("elsewhere/2023-04-22/d.RAF").is_file());
    assert_eq!(
        e.core.messages.line(),
        "Moved 2 of 3 folders into elsewhere · 2023-04-21 not moved: \
         A file or folder named 2023-04-21 is already there."
    );
    Ok(())
}

#[test]
fn move_folders_offers_only_where_every_one_can_go() -> anyhow::Result<()> {
    let (_d, mut e, mine, other) = editor_with_two_roots(
        &["2023/day1/a.RAF", "2023/day1/sub/b.RAF", "2024/day2/c.RAF"],
        &["trips/x.RAF"],
    )?;
    e.choose_parents_for(chosen(mine, &["2023/day1", "2024/day2"]));
    let offered = e.parent_choices();
    let has = |root: RootId, l: &str| offered.contains(&(root, l.to_string()));
    assert!(has(other, "trips"), "{offered:?}");
    assert!(has(other, ""), "{offered:?}");
    assert!(has(mine, ""), "{offered:?}");
    // Where either is now, either itself, or a folder in one.
    for l in ["2023", "2024", "2023/day1", "2023/day1/sub", "2024/day2"] {
        assert!(!has(mine, l), "{l}: {offered:?}");
    }
    assert_eq!(e.parent_title().as_deref(), Some("Move 2 Folders"));
    Ok(())
}

/// Move 3 Folders… and its question, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]): Lightroom's day folders below
/// `Lightroom/2023`, going into the root folder `2023`.
#[test]
fn shots_of_moving_several_folders() -> anyhow::Result<()> {
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return Ok(());
    }
    let (d, e, mine, other) = editor_with_two_roots(
        &[
            "2023/2023-04-20/a.RAF",
            "2023/2023-04-20/a.xmp",
            "2023/2023-04-21/b.RAF",
            "2023/2023-04-22/c.RAF",
            "2023/2023-04-22/d.RAF",
            "2023/2023-05-01/e.RAF",
            "2022/2022-01-07/f.RAF",
        ],
        &["2023-01-02/g.RAF", "2023-03-14/h.RAF"],
    )?;
    drop(e);
    let path = d.path().join("test.rawmakase");
    let set = chosen(
        mine,
        &["2023/2023-04-20", "2023/2023-04-21", "2023/2023-04-22"],
    );
    let load = |e: &mut Editor, ctx: &eframe::egui::Context| {
        e.set_library(crate::app::library::Library::load(&path, ctx.clone()).unwrap());
        e.core.module = crate::app::Module::Library;
        e.onboarding.visible = false;
    };
    let size = eframe::egui::Vec2::new(620., 560.);
    let folders = set.clone();
    crate::app::ui::shots::shot(
        "move-several-folders-choose",
        size,
        |e, ctx| {
            load(e, ctx);
            e.choose_parents_for(folders);
        },
        |e, ctx| e.file_op_window(ctx),
    );
    crate::app::ui::shots::shot(
        "move-several-folders-question",
        size,
        |e, ctx| {
            load(e, ctx);
            e.request_folders_move(set, other, String::new());
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !e.file_ops.confirming() && std::time::Instant::now() < until {
                e.events(ctx);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(e.file_ops.confirming(), "{}", e.core.messages.line());
        },
        |e, ctx| e.file_op_window(ctx),
    );
    Ok(())
}

/// What several folders' question says of those copied to another drive:
/// how many of them, and of those on a network share, which stay there.
#[test]
fn several_folders_question_counts_those_copied_and_those_that_stay() {
    let across = |files, stay| crate::catalog::file_ops::Across {
        files,
        companions: 0,
        bytes: 3_000_000,
        volume: super::tests::DRIVE.0.into(),
        available: 2_000_000_000,
        originals_stay: stay,
    };
    let line = super::folders_across_line;
    let drive = super::tests::DRIVE.1;
    assert_eq!(
        line(3, 3, &across(5, 0)),
        format!(
            "All 3 folders are copied to “{drive}” with 5 files (3 MB of 2 GB free), checked, and then the originals put in the Trash."
        )
    );
    assert_eq!(
        line(3, 2, &across(5, 0)),
        format!(
            "2 of the 3 folders are copied to “{drive}” with 5 files (3 MB of 2 GB free), checked, and then the originals put in the Trash."
        )
    );
    assert_eq!(
        line(3, 1, &across(1, 1)),
        format!(
            "1 of the 3 folders is copied to “{drive}” with 1 file (3 MB of 2 GB free) and checked. The original stays on the network share: it has no Trash."
        )
    );
    assert_eq!(
        line(3, 3, &across(5, 1)),
        format!(
            "All 3 folders are copied to “{drive}” with 5 files (3 MB of 2 GB free), checked, and then the originals put in the Trash, but for 1 on a network share, which has no Trash: it stays there."
        )
    );
    assert_eq!(
        line(2, 2, &across(0, 0)),
        format!("Both folders are made on “{drive}”, and then the originals put in the Trash.")
    );
}

/// A run stopped before any folder moved leaves each folder that didn't
/// stay as it is, though another of them, which stayed, has its name.
#[test]
fn a_folder_left_as_it_is_is_said_beside_one_of_its_name_that_stayed() {
    let set = vec![
        (RootId(1), "a/m".to_string()),
        (RootId(2), "b/x".to_string()),
        (RootId(3), "c/x".to_string()),
    ];
    let stays = vec![(
        "x".to_string(),
        "Another of the folders is named x too, and only one of them can go there.".to_string(),
    )];
    let line = super::folders_moved(
        &crate::catalog::file_ops::Outcome::default(),
        &set,
        "into elsewhere",
        &stays,
        &super::merge::Merged::default(),
    );
    assert!(line.ends_with(" · Left as they are: m, x"), "{line}");
}

/// What Stop's tip says it does: while files are compared, that nothing
/// moves; while several folders move, what becomes of those under way and
/// of the rest; while photos go one by one, the photo under way finishes.
#[test]
fn stop_says_what_it_does() {
    let several = super::Verb::MoveFolders {
        folders: vec![(RootId(1), "a".into()), (RootId(1), "b".into())],
        to_root: RootId(2),
        to: String::new(),
        into: "elsewhere".into(),
        stays: Vec::new(),
        merged: super::merge::Merged::default(),
    };
    assert_eq!(
        several.stop_tip(true),
        "Stop comparing the files: nothing is moved"
    );
    assert_eq!(
        several.stop_tip(false),
        "Stop: the folders not begun stay where they are, a folder being renamed finishes, and one being copied to another drive is undone"
    );
    assert_eq!(
        super::Verb::Trash.stop_tip(false),
        "Stop after the photo under way"
    );
}
