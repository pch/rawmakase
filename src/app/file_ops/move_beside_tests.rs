//! Moving folders onto a drive in the Folders panel: out of their root
//! folders into the folder the drive's root folders are in, each becoming a
//! root folder of its own; by a drop on the drive's row or Move Folder…'s
//! drive row, with one question; driven by keys and frames on a catalog of
//! synthetic files in a temporary folder (on the startup disk, whose root
//! folders here are in that temporary folder).
use super::merge_folders_tests::TestTrash;
use super::move_folder_tests::editor_with_two_roots;
use super::move_tests::photo;
use super::tests::{settle, tap};
use super::trash_folder_tests::ids_proven;
use crate::app::Editor;
use crate::catalog::RootId;
use eframe::egui::{Key, Modifiers};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;

/// Lightroom's day folders below `2023/` of the root `photos/`, and a
/// second root `elsewhere/` beside it; the folder both are in. Its Trash
/// is `trash/` there, so a folder a merge empties never reaches the
/// system's.
fn lightroom() -> anyhow::Result<(tempfile::TempDir, Editor, RootId, RootId, PathBuf)> {
    let (d, mut e, mine, other) = editor_with_two_roots(
        &[
            "2023/2022/a.RAF",
            "2023/2022/a.xmp",
            "2023/2022/sub/b.RAF",
            "2023/2024/c.RAF",
            "2023/old/elsewhere/d.RAF",
        ],
        &["x.RAF"],
    )?;
    let top = d.path().to_path_buf();
    let trash = top.join("trash");
    std::fs::create_dir(&trash)?;
    e.file_ops.trash = Arc::new(TestTrash {
        dir: trash,
        n: AtomicUsize::new(0),
    });
    Ok((d, e, mine, other, top))
}

/// Says yes to the question, shown first as it is now.
fn confirm(e: &mut Editor) {
    super::tests::frame(e, Vec::new());
    tap(e, Key::Tab, Modifiers::NONE);
    tap(e, Key::Enter, Modifiers::NONE);
    settle(e);
}

/// The catalog's root at `path`, if it has one.
fn root_at(e: &Editor, path: &Path) -> Option<RootId> {
    let library = e.library.as_ref().unwrap();
    let want = path.canonicalize().ok()?;
    library
        .session
        .catalog()
        .roots()
        .unwrap()
        .into_iter()
        .find(|(_, original, location)| {
            Path::new(location.as_deref().unwrap_or(original))
                .canonicalize()
                .ok()
                == Some(want.clone())
        })
        .map(|(id, ..)| id)
}

/// Where the catalog says photo `id`'s file is, below the temporary folder
/// ([`super::merge_folders_tests::at`]).
fn at(e: &Editor, d: &tempfile::TempDir, id: crate::catalog::PhotoId) -> String {
    super::merge_folders_tests::at(e, d, id).expect("the photo's file")
}

#[test]
fn move_folder_offers_the_drive_and_the_folder_becomes_a_root() -> anyhow::Result<()> {
    let (d, mut e, mine, _, top) = lightroom()?;
    let (a, b) = (
        photo(&e, &d, "2023/2022/a.RAF"),
        photo(&e, &d, "2023/2022/sub/b.RAF"),
    );
    // The drives are those the Folders panel found, as it is drawn: on
    // Windows the temporary folder is on a drive letter, offered only once
    // it is found attached.
    super::tests::frame(&mut e, Vec::new());
    e.library.as_ref().unwrap().wait_for_drives();
    e.choose_parent_for(mine, "2023/2022".into());
    let offered = e.beside_choices();
    let [(drive, dir, label)] = &offered[..] else {
        panic!("{offered:?}")
    };
    assert_eq!(dir.canonicalize()?, top.canonicalize()?, "beside its roots");
    assert_eq!(*label, format!("{drive} (beside its root folders)"));
    let drive = drive.clone();
    e.choose_beside_for_tests(&drive);
    settle(&mut e);
    let (title, lines, actions) = e.file_ops.question().expect("it asks");
    assert_eq!(title, format!("Move folder “2022” to “{drive}”?"));
    assert_eq!(actions, ["Move"]);
    assert!(
        lines.iter().any(|l| l
            .starts_with("It leaves its root folder and becomes a root folder of its own at ")
            && l.ends_with("2022, with its 2 photos and the folders in it.")),
        "{lines:?}"
    );
    // Return alone cancels.
    tap(&mut e, Key::Enter, Modifiers::NONE);
    settle(&mut e);
    assert!(d.path().join("photos/2023/2022/a.RAF").is_file());
    e.choose_parent_for(mine, "2023/2022".into());
    e.choose_beside_for_tests(&drive);
    settle(&mut e);
    confirm(&mut e);
    assert!(!e.core.activity.is_busy());
    assert_eq!(at(&e, &d, a), "2022/a.RAF");
    assert_eq!(at(&e, &d, b), "2022/sub/b.RAF");
    assert!(d.path().join("2022/a.xmp").is_file());
    let new = root_at(&e, &top.join("2022")).expect("a root folder now");
    assert_ne!(new, mine);
    assert_eq!(
        e.core.messages.line(),
        format!("Moved folder 2022 to {drive}: it is a root folder now")
    );
    // Shown where it went: the new root.
    let library = e.library.as_ref().unwrap();
    assert!(
        library
            .selected_folder_keys()
            .iter()
            .all(|k| !k.contains("2023/2022")),
        "{:?}",
        library.selected_folder_keys()
    );
    // A root folder isn't offered the drive: it is there already.
    e.choose_parent_for(new, String::new());
    assert!(e.beside_choices().is_empty());
    Ok(())
}

#[test]
fn several_folders_dropped_on_the_drive_each_become_a_root_and_one_that_can_t_stays()
-> anyhow::Result<()> {
    let (d, mut e, mine, _, top) = lightroom()?;
    // A file has the second one's name there.
    std::fs::write(top.join("2024"), b"notes")?;
    let set = vec![
        (mine, "2023/2022".to_string()),
        (mine, "2023/2024".to_string()),
    ];
    e.request_folders_beside(set, top.clone(), "Disk".into());
    settle(&mut e);
    let (title, lines, _) = e.file_ops.question().expect("it asks");
    assert_eq!(title, "Move folder “2022” to “Disk”?");
    assert!(
        lines
            .iter()
            .any(|l| l == "“2024” stays where it is: A file or folder named 2024 is already there."),
        "{lines:?}"
    );
    confirm(&mut e);
    assert!(root_at(&e, &top.join("2022")).is_some());
    assert!(d.path().join("photos/2023/2024/c.RAF").is_file());
    assert_eq!(
        e.core.messages.line(),
        "Moved 1 of 2 folders to Disk · 2024 stayed: A file or folder named 2024 is already there."
    );
    Ok(())
}

#[test]
fn a_root_folder_of_its_name_there_is_merged_with_when_chosen() -> anyhow::Result<()> {
    let (d, mut e, mine, other, top) = lightroom()?;
    let dd = photo(&e, &d, "2023/old/elsewhere/d.RAF");
    e.request_folders_beside(
        vec![(mine, "2023/old/elsewhere".into())],
        top.clone(),
        "Disk".into(),
    );
    settle(&mut e);
    let (title, _, actions) = e.file_ops.question().expect("it asks");
    assert_eq!(
        title,
        "Merge folder “elsewhere” into the root folder of its name?"
    );
    assert_eq!(actions, ["Merge"]);
    confirm(&mut e);
    assert_eq!(at(&e, &d, dd), "elsewhere/d.RAF");
    assert!(d.path().join("elsewhere/x.RAF").is_file());
    assert_eq!(root_at(&e, &top.join("elsewhere")), Some(other));
    Ok(())
}

#[test]
fn a_folder_of_its_name_the_catalog_doesn_t_know_is_merged_with_and_becomes_a_root()
-> anyhow::Result<()> {
    let (d, mut e, mine, _, top) = lightroom()?;
    let c = photo(&e, &d, "2023/2024/c.RAF");
    // An empty folder `2024` beside the roots that the catalog doesn't know.
    std::fs::create_dir(top.join("2024"))?;
    let ask = |e: &mut Editor| {
        e.request_folders_beside(
            vec![(mine, "2023/2024".into())],
            top.clone(),
            "Images".into(),
        );
        settle(e);
        e.file_ops.question().expect("it asks")
    };
    let (title, lines, actions) = ask(&mut e);
    assert_eq!(title, "Merge folder “2024” into the folder of its name?");
    assert_eq!(actions, ["Merge"]);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("“2024” there isn't in the catalog yet")),
        "{lines:?}"
    );
    // Return alone cancels: nothing changes.
    tap(&mut e, Key::Enter, Modifiers::NONE);
    settle(&mut e);
    assert!(!e.file_ops.confirming());
    assert!(root_at(&e, &top.join("2024")).is_none());
    assert_eq!(at(&e, &d, c), "photos/2023/2024/c.RAF");
    ask(&mut e);
    confirm(&mut e);
    assert!(!e.core.activity.is_busy());
    assert_eq!(at(&e, &d, c), "2024/c.RAF");
    // An emptied folder goes to the Trash only where file ids are proven.
    if !ids_proven(&d) {
        return Ok(());
    }
    assert!(
        !d.path().join("photos/2023/2024").exists(),
        "emptied, in the Trash"
    );
    let new = root_at(&e, &top.join("2024")).expect("a root folder now");
    assert_ne!(new, mine);
    assert_eq!(
        e.core.messages.line(),
        "Merged 2024 into the folder of its name in Images: 1 photo moved"
    );
    let library = e.library.as_ref().unwrap();
    assert!(
        library
            .selected_folder_keys()
            .iter()
            .all(|k| !k.contains("2023/2024")),
        "{:?}",
        library.selected_folder_keys()
    );
    Ok(())
}

#[test]
fn a_name_taken_after_the_question_moves_nothing() -> anyhow::Result<()> {
    let (d, mut e, mine, _, top) = lightroom()?;
    e.request_folders_beside(vec![(mine, "2023/2022".into())], top.clone(), "Disk".into());
    settle(&mut e);
    assert!(e.file_ops.confirming());
    std::fs::create_dir(top.join("2022"))?;
    confirm(&mut e);
    assert!(!e.core.activity.is_busy());
    assert!(d.path().join("photos/2023/2022/a.RAF").is_file());
    assert!(root_at(&e, &top.join("2022")).is_none());
    // Said once, of the folder, not as a photo left.
    let line = e.core.messages.line();
    let why = line.strip_prefix("Folder 2022 not moved: ").expect(line);
    assert!(!why.is_empty() && !why.contains(" · "), "{line}");
    Ok(())
}

#[test]
fn a_folder_merged_beside_others_counts_only_what_it_merged() -> anyhow::Result<()> {
    let (d, mut e, mine, _, top) = lightroom()?;
    // `old/elsewhere` is merged with the root folder of its name; `2022`,
    // with two photos, moves whole.
    let set = vec![
        (mine, "2023/2022".to_string()),
        (mine, "2023/old/elsewhere".to_string()),
    ];
    e.request_folders_beside(set, top, "Disk".into());
    settle(&mut e);
    confirm(&mut e);
    assert!(d.path().join("elsewhere/d.RAF").is_file());
    assert_eq!(
        e.core.messages.line(),
        "Moved 1 folder to Disk · Merged elsewhere into the folder of its name in Disk: 1 photo moved"
    );
    Ok(())
}

/// The drive row lit as folders are dragged over it, and the question, for
/// `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]).
#[test]
fn shots_of_moving_folders_onto_a_drive() -> anyhow::Result<()> {
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return Ok(());
    }
    let (d, e, mine, _, top) = lightroom()?;
    drop(e);
    let path = d.path().join("test.rawmakase");
    let load = |e: &mut Editor, ctx: &eframe::egui::Context| {
        e.library = Some(Box::new(
            crate::app::library::Library::load(&path, ctx.clone()).unwrap(),
        ));
        e.module = crate::app::Module::Library;
        e.onboarding.visible = false;
    };
    let size = eframe::egui::Vec2::new(620., 520.);
    let set = vec![
        (mine, "2023/2022".to_string()),
        (mine, "2023/2024".to_string()),
    ];
    // Shown as the drive the temporary folder stands for.
    super::SHOWN_AS.with(|s| *s.borrow_mut() = Some((top.clone(), "/Volumes/Images".into())));
    crate::app::ui::shots::shot(
        "move-folders-onto-drive-question",
        size,
        |e, ctx| {
            load(e, ctx);
            e.request_folders_beside(set, top.clone(), "Images".into());
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !e.file_ops.confirming() && std::time::Instant::now() < until {
                e.events(ctx);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert!(e.file_ops.confirming(), "{}", e.core.messages.line());
        },
        |e, ctx| e.file_op_window(ctx),
    );
    crate::app::ui::shots::shot(
        "move-folder-choose-drive",
        size,
        |e, ctx| {
            load(e, ctx);
            e.choose_parent_for(mine, "2023/2022".into());
        },
        |e, ctx| e.file_op_window(ctx),
    );
    Ok(())
}
