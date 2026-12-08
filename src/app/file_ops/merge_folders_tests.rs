//! Merging a folder moved where a folder of its name already is: asked in
//! the move's question, with what to do with duplicates (the same bytes,
//! by SHA-256) and with names taken by other files; driven by keys and
//! frames on a catalog of synthetic files in a temporary folder, with a
//! Trash that moves what it takes into a folder beside them.
use super::move_folder_tests::editor_with_two_roots;
use super::move_tests::photo;
use super::tests::{settle, tap};
use super::trash_folder_tests::ids_proven;
use super::*;
use crate::app::Editor;
use crate::catalog::RootId;
use crate::catalog::file_ops::{Collisions, Duplicates, MergeChoice};
use eframe::egui::{Key, Modifiers};
use std::path::PathBuf;
use std::sync::atomic::AtomicUsize;

/// A Trash that moves what it takes into `dir`, each under a name of its
/// own.
pub(super) struct TestTrash {
    pub(super) dir: PathBuf,
    pub(super) n: AtomicUsize,
}

impl Trash for TestTrash {
    fn trash(&self, path: &Path) -> Result<TrashReceipt, TrashError> {
        let n = self.n.fetch_add(1, Ordering::Relaxed);
        let location = self.dir.join(format!(
            "{n}-{}",
            path.file_name().unwrap().to_string_lossy()
        ));
        std::fs::rename(path, &location).map_err(|e| TrashError::Failed(e.to_string()))?;
        Ok(TrashReceipt { location })
    }
}

/// The day folder `2023/2023-04-21` of `photos/`, and the folder of its
/// name in the second root, `elsewhere/`: `a` there already byte for byte
/// with its sidecar, `b` there as another file, `c` and the folder `sub`
/// not there, and the folder `deep` there with other photos in it.
fn clash() -> anyhow::Result<(tempfile::TempDir, Editor, RootId, RootId, PathBuf)> {
    let (d, mut e, mine, other) = editor_with_two_roots(
        &[
            "2023/2023-04-21/a.RAF",
            "2023/2023-04-21/a.xmp",
            "2023/2023-04-21/b.RAF",
            "2023/2023-04-21/c.RAF",
            "2023/2023-04-21/sub/d.RAF",
            "2023/2023-04-21/deep/e.RAF",
            "2023/2023-04-22/g.RAF",
        ],
        &[
            "2023-04-21/a.RAF",
            "2023-04-21/a.xmp",
            "2023-04-21/b.RAF",
            "2023-04-21/deep/f.RAF",
        ],
    )?;
    for name in ["a.RAF", "a.xmp"] {
        let bytes = format!("the same {name}");
        std::fs::write(d.path().join("photos/2023/2023-04-21").join(name), &bytes)?;
        std::fs::write(d.path().join("elsewhere/2023-04-21").join(name), &bytes)?;
    }
    let trash = d.path().join("trash");
    std::fs::create_dir(&trash)?;
    e.file_ops.trash = Arc::new(TestTrash {
        dir: trash.clone(),
        n: AtomicUsize::new(0),
    });
    Ok((d, e, mine, other, trash))
}

/// Moves the day folder into `elsewhere/`, and waits for the question.
fn ask(e: &mut Editor, mine: RootId, other: RootId) {
    e.request_folder_move(mine, "2023/2023-04-21".into(), other, String::new());
    settle(e);
}

/// Chooses the day folder in the Folders panel; its tree key.
fn select_day(e: &mut Editor, mine: RootId) -> String {
    let key = format!("root:{mine}/2023/2023-04-21");
    e.core
        .library
        .as_mut()
        .unwrap()
        .select_folders_for_tests(&[&key]);
    key
}

/// Says yes to the question, shown first as it is now.
fn confirm(e: &mut Editor) {
    super::tests::frame(e, Vec::new());
    tap(e, Key::Tab, Modifiers::NONE);
    tap(e, Key::Enter, Modifiers::NONE);
    settle(e);
}

/// Where the catalog says photo `id`'s file is, below the temporary folder,
/// with `/` between names on every system; `None` when the file isn't
/// there. The catalog's path is read as it is, not canonicalized, so a
/// Windows path written partly with `/` fails here rather than being
/// normalized away.
pub(super) fn at(e: &Editor, d: &tempfile::TempDir, id: crate::catalog::PhotoId) -> Option<String> {
    let path = &e.core.library.as_ref().unwrap().photo(id)?.path;
    if !path.is_file() {
        return None;
    }
    // The temporary folder as it was made, or canonical: macOS's /var is
    // /private/var, and Windows' canonical paths start with `\\?\`.
    let top = d.path();
    let below = match path.strip_prefix(top) {
        Ok(below) => below,
        Err(_) => path.strip_prefix(top.canonicalize().ok()?).ok()?,
    };
    let below = below.to_string_lossy();
    assert!(
        std::path::MAIN_SEPARATOR == '/' || !below.contains('/'),
        "a path written with both separators: {}",
        path.display()
    );
    Some(below.replace(std::path::MAIN_SEPARATOR, "/"))
}

#[test]
fn a_folder_moved_where_one_of_its_name_is_asks_to_merge_and_cancel_leaves_it() -> anyhow::Result<()>
{
    let (d, mut e, mine, other, _) = clash()?;
    ask(&mut e, mine, other);
    let (title, lines, actions) = e.file_ops.question().expect("it asks");
    assert_eq!(
        title,
        "Merge folder “2023-04-21” into the one in “elsewhere”?"
    );
    assert_eq!(actions, ["Merge"]);
    assert!(
        lines.iter().any(|l| l
            == "“2023-04-21” is already in “elsewhere”. Merging moves 3 photos and the folders in it into that folder; nothing there is replaced."),
        "{lines:?}"
    );
    // A duplicate and a name taken, each left where it is unless chosen.
    assert_eq!(
        e.file_ops.merge_choices(),
        [
            "(•) Leave duplicates",
            "( ) Trash duplicates",
            "(•) Leave collisions",
            "( ) Keep both"
        ]
    );
    let summary = e.file_ops.summary().unwrap();
    let [m] = &summary.merges[..] else {
        panic!("{summary:?}")
    };
    assert_eq!((m.duplicates, m.duplicates_kept), (1, 0));
    assert_eq!((m.collisions, m.collisions_unnamed), (1, 0));
    // Return alone cancels: nothing moves.
    tap(&mut e, Key::Enter, Modifiers::NONE);
    settle(&mut e);
    assert!(!e.core.activity.is_busy());
    assert!(d.path().join("photos/2023/2023-04-21/c.RAF").is_file());
    assert!(!d.path().join("elsewhere/2023-04-21/c.RAF").exists());
    Ok(())
}

#[test]
fn merging_moves_what_is_free_into_it_and_leaves_the_clashes() -> anyhow::Result<()> {
    let (d, mut e, mine, other, _) = clash()?;
    let (a, b, c, dd, ee) = (
        photo(&e, &d, "2023/2023-04-21/a.RAF"),
        photo(&e, &d, "2023/2023-04-21/b.RAF"),
        photo(&e, &d, "2023/2023-04-21/c.RAF"),
        photo(&e, &d, "2023/2023-04-21/sub/d.RAF"),
        photo(&e, &d, "2023/2023-04-21/deep/e.RAF"),
    );
    ask(&mut e, mine, other);
    confirm(&mut e);
    assert!(!e.core.activity.is_busy());
    // The free photo, the folder whose name is free, and the folder merged
    // in turn.
    assert_eq!(at(&e, &d, c).as_deref(), Some("elsewhere/2023-04-21/c.RAF"));
    assert_eq!(
        at(&e, &d, dd).as_deref(),
        Some("elsewhere/2023-04-21/sub/d.RAF")
    );
    assert_eq!(
        at(&e, &d, ee).as_deref(),
        Some("elsewhere/2023-04-21/deep/e.RAF")
    );
    assert!(d.path().join("elsewhere/2023-04-21/deep/f.RAF").is_file());
    // The clashes stay, and so does their folder.
    assert_eq!(
        at(&e, &d, a).as_deref(),
        Some("photos/2023/2023-04-21/a.RAF")
    );
    assert_eq!(
        at(&e, &d, b).as_deref(),
        Some("photos/2023/2023-04-21/b.RAF")
    );
    assert_eq!(
        std::fs::read_to_string(d.path().join("elsewhere/2023-04-21/b.RAF"))?,
        "fixture elsewhere 2023-04-21/b.RAF",
        "nothing is replaced"
    );
    assert!(d.path().join("photos/2023/2023-04-21/a.xmp").is_file());
    // An emptied folder goes to the Trash only where file ids are proven.
    if !ids_proven(&d) {
        return Ok(());
    }
    // The folder merged in turn is emptied, and goes to the Trash.
    assert!(!d.path().join("photos/2023/2023-04-21/deep").exists());
    assert_eq!(
        e.core.messages.line(),
        "Merged 2023-04-21 into the folder of its name in elsewhere: 3 photos moved · \
         Left in 2023-04-21: 1 duplicate already there, 1 photo whose name is taken there"
    );
    Ok(())
}

#[test]
fn duplicates_go_to_the_trash_and_collisions_keep_both_when_chosen() -> anyhow::Result<()> {
    let (d, mut e, mine, other, trash) = clash()?;
    let (a, b) = (
        photo(&e, &d, "2023/2023-04-21/a.RAF"),
        photo(&e, &d, "2023/2023-04-21/b.RAF"),
    );
    ask(&mut e, mine, other);
    e.file_ops.choose_merge(Some(MergeChoice {
        duplicates: Duplicates::Trash,
        collisions: Collisions::KeepBoth,
    }));
    assert_eq!(
        e.file_ops.merge_choices(),
        [
            "( ) Leave duplicates",
            "(•) Trash duplicates",
            "( ) Leave collisions",
            "(•) Keep both"
        ]
    );
    confirm(&mut e);
    assert!(!e.core.activity.is_busy());
    // The duplicate went to the Trash with its sidecar; the copies there
    // stay.
    assert!(e.core.library.as_ref().unwrap().photo(a).is_none());
    assert_eq!(
        std::fs::read_to_string(d.path().join("elsewhere/2023-04-21/a.RAF"))?,
        "the same a.RAF"
    );
    assert!(d.path().join("elsewhere/2023-04-21/a.xmp").is_file());
    // Both kept: the moved one under the next free name.
    assert_eq!(
        at(&e, &d, b).as_deref(),
        Some("elsewhere/2023-04-21/b-2.RAF")
    );
    assert_eq!(
        std::fs::read_to_string(d.path().join("elsewhere/2023-04-21/b.RAF"))?,
        "fixture elsewhere 2023-04-21/b.RAF"
    );
    // An emptied folder goes to the Trash only where file ids are proven.
    if !ids_proven(&d) {
        return Ok(());
    }
    // Emptied, the folder went to the Trash too.
    assert!(!d.path().join("photos/2023/2023-04-21").exists());
    let trashed: Vec<String> = std::fs::read_dir(&trash)?
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    // The duplicate and its sidecar, the folder merged into `deep`, then
    // the folder itself.
    assert_eq!(trashed.len(), 4, "{trashed:?}");
    assert!(
        trashed.iter().any(|n| n.ends_with("-2023-04-21")),
        "{trashed:?}"
    );
    assert_eq!(
        e.core.messages.line(),
        "Merged 2023-04-21 into the folder of its name in elsewhere: 4 photos moved, \
         1 duplicate already there moved to the Trash"
    );
    Ok(())
}

#[test]
fn a_duplicate_with_work_in_the_catalog_stays_even_when_duplicates_are_trashed()
-> anyhow::Result<()> {
    let (d, mut e, mine, other, _) = clash()?;
    let a = photo(&e, &d, "2023/2023-04-21/a.RAF");
    e.core.library.as_mut().unwrap().edit_metadata(
        a,
        crate::app::library::photo_metadata::Edit::Rating(4),
        false,
    )?;
    ask(&mut e, mine, other);
    let summary = e.file_ops.summary().unwrap();
    assert_eq!(
        (
            summary.merges[0].duplicates,
            summary.merges[0].duplicates_kept
        ),
        (1, 1)
    );
    e.file_ops.choose_merge(Some(MergeChoice {
        duplicates: Duplicates::Trash,
        collisions: Collisions::Leave,
    }));
    confirm(&mut e);
    assert_eq!(
        at(&e, &d, a).as_deref(),
        Some("photos/2023/2023-04-21/a.RAF")
    );
    assert_eq!(e.core.library.as_ref().unwrap().photo(a).unwrap().rating, 4);
    assert!(
        e.core
            .messages
            .line()
            .contains("Left in 2023-04-21: 1 duplicate already there")
    );
    Ok(())
}

#[test]
fn several_folders_merge_or_stay_as_chosen_and_the_others_move() -> anyhow::Result<()> {
    let (d, mut e, mine, other, _) = clash()?;
    let set = vec![
        (mine, "2023/2023-04-21".to_string()),
        (mine, "2023/2023-04-22".to_string()),
    ];
    e.request_folders_move(set, other, String::new());
    settle(&mut e);
    let (title, lines, actions) = e.file_ops.question().expect("it asks");
    assert_eq!(title, "Move 2 folders into “elsewhere”?");
    assert_eq!(actions, ["Move"]);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Already in “elsewhere”: 2023-04-21.")),
        "{lines:?}"
    );
    assert_eq!(e.file_ops.merge_choices()[0], "(•) Merge");
    // Left where it is: only the other one moves.
    e.file_ops.choose_merge(None);
    let (title, lines, _) = e.file_ops.question().unwrap();
    assert_eq!(title, "Move 1 folder into “elsewhere”?");
    assert!(
        lines
            .iter()
            .any(|l| l
                == "“2023-04-21” stays where it is: A folder named 2023-04-21 is already there."),
        "{lines:?}"
    );
    confirm(&mut e);
    assert!(
        d.path().join("elsewhere/2023-04-22/g.RAF").is_file(),
        "{}",
        e.core.messages.line()
    );
    assert!(d.path().join("photos/2023/2023-04-21/c.RAF").is_file());
    assert_eq!(
        e.core.messages.line(),
        "Moved 1 of 2 folders into elsewhere · 2023-04-21 stayed: A folder named 2023-04-21 is already there."
    );
    Ok(())
}

#[test]
fn a_change_on_disk_after_the_question_moves_nothing() -> anyhow::Result<()> {
    let (d, mut e, mine, other, _) = clash()?;
    let day = select_day(&mut e, mine);
    ask(&mut e, mine, other);
    e.file_ops.choose_merge(Some(MergeChoice {
        duplicates: Duplicates::Trash,
        collisions: Collisions::Leave,
    }));
    // The copy there is changed while the question is open: the duplicate
    // isn't one any more.
    std::fs::write(d.path().join("elsewhere/2023-04-21/a.RAF"), "not the same")?;
    confirm(&mut e);
    assert!(!e.core.activity.is_busy());
    assert!(d.path().join("photos/2023/2023-04-21/a.RAF").is_file());
    assert!(d.path().join("photos/2023/2023-04-21/c.RAF").is_file());
    assert_eq!(
        e.core.messages.line(),
        "Folder 2023-04-21 not merged into the folder of its name in elsewhere · stopped: \
         Something in the folders changed since you were asked, so nothing was moved. Try again."
    );
    // Still shown where it is.
    assert_eq!(
        e.core.library.as_ref().unwrap().selected_folder_keys(),
        [day]
    );
    Ok(())
}

#[test]
fn stop_while_files_are_compared_moves_nothing() -> anyhow::Result<()> {
    let (d, mut e, mine, other, _) = clash()?;
    e.file_ops.stop_planning = true;
    ask(&mut e, mine, other);
    assert!(!e.file_ops.confirming());
    assert!(!e.core.activity.is_busy());
    assert_eq!(e.core.messages.line(), "Folder not moved: Stopped.");
    assert!(d.path().join("photos/2023/2023-04-21/c.RAF").is_file());
    Ok(())
}

#[test]
fn a_file_of_the_folder_s_name_there_still_refuses_the_move() -> anyhow::Result<()> {
    let (d, mut e, mine, other) = editor_with_two_roots(&["2023/day/a.RAF"], &["x.RAF"])?;
    std::fs::write(d.path().join("elsewhere/day"), b"notes")?;
    e.request_folder_move(mine, "2023/day".into(), other, String::new());
    settle(&mut e);
    assert!(!e.file_ops.confirming());
    let line = e.core.messages.line();
    assert!(line.starts_with("Folder not moved: "), "{line}");
    assert!(line.contains("already there"), "{line}");
    Ok(())
}

/// Merged photos keep their ids, so a change made before (a rating) is
/// still undone on them; a file operation itself isn't a step for Undo.
#[test]
fn undo_still_reaches_a_merged_photo() -> anyhow::Result<()> {
    let (d, mut e, mine, other, _) = clash()?;
    let c = photo(&e, &d, "2023/2023-04-21/c.RAF");
    e.core.library.as_mut().unwrap().edit_metadata(
        c,
        crate::app::library::photo_metadata::Edit::Rating(2),
        false,
    )?;
    e.sync_undo();
    ask(&mut e, mine, other);
    confirm(&mut e);
    assert_eq!(at(&e, &d, c).as_deref(), Some("elsewhere/2023-04-21/c.RAF"));
    e.undo();
    let library = e.core.library.as_ref().unwrap();
    assert_eq!(library.photo(c).unwrap().rating, 0);
    assert_eq!(at(&e, &d, c).as_deref(), Some("elsewhere/2023-04-21/c.RAF"));
    Ok(())
}

/// The merge question, for `RAWMAKASE_UI_SHOTS` ([`crate::app::ui::shots`]):
/// one folder with duplicates and names taken, and several folders with one
/// of them merged.
#[test]
fn shots_of_merging_folders() -> anyhow::Result<()> {
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return Ok(());
    }
    let (d, e, mine, other, _) = clash()?;
    drop(e);
    let path = d.path().join("test.rawmakase");
    let load = |e: &mut Editor, ctx: &eframe::egui::Context| {
        e.set_library(crate::app::library::Library::load(&path, ctx.clone()).unwrap());
        e.core.module = crate::app::Module::Library;
        e.onboarding.visible = false;
    };
    let wait = |e: &mut Editor, ctx: &eframe::egui::Context| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !e.file_ops.confirming() && std::time::Instant::now() < until {
            e.events(ctx);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(e.file_ops.confirming(), "{}", e.core.messages.line());
    };
    let size = eframe::egui::Vec2::new(620., 620.);
    crate::app::ui::shots::shot(
        "merge-folder-question",
        size,
        |e, ctx| {
            load(e, ctx);
            e.request_folder_move(mine, "2023/2023-04-21".into(), other, String::new());
            wait(e, ctx);
        },
        |e, ctx| e.file_op_window(ctx),
    );
    crate::app::ui::shots::shot(
        "merge-folder-question-chosen",
        size,
        |e, ctx| {
            load(e, ctx);
            e.request_folder_move(mine, "2023/2023-04-21".into(), other, String::new());
            wait(e, ctx);
            e.file_ops.choose_merge(Some(MergeChoice {
                duplicates: Duplicates::Trash,
                collisions: Collisions::KeepBoth,
            }));
        },
        |e, ctx| e.file_op_window(ctx),
    );
    let set = vec![
        (mine, "2023/2023-04-21".to_string()),
        (mine, "2023/2023-04-22".to_string()),
    ];
    crate::app::ui::shots::shot(
        "merge-several-folders-question",
        size,
        |e, ctx| {
            load(e, ctx);
            e.request_folders_move(set, other, String::new());
            wait(e, ctx);
        },
        |e, ctx| e.file_op_window(ctx),
    );
    Ok(())
}

#[test]
fn a_folder_left_holding_photos_by_its_merge_stays_chosen() -> anyhow::Result<()> {
    let (_d, mut e, mine, other, _) = clash()?;
    let day = select_day(&mut e, mine);
    ask(&mut e, mine, other);
    // As first offered: the duplicate and the name taken stay.
    confirm(&mut e);
    assert!(e.core.messages.line().starts_with("Merged 2023-04-21"));
    assert_eq!(
        e.core.library.as_ref().unwrap().selected_folder_keys(),
        [day]
    );
    Ok(())
}

#[test]
fn a_folder_emptied_by_its_merge_is_followed_to_the_one_it_merged_with() -> anyhow::Result<()> {
    let (d, mut e, mine, other, _) = clash()?;
    select_day(&mut e, mine);
    ask(&mut e, mine, other);
    e.file_ops.choose_merge(Some(MergeChoice {
        duplicates: Duplicates::Trash,
        collisions: Collisions::KeepBoth,
    }));
    confirm(&mut e);
    // An emptied folder goes to the Trash only where file ids are proven.
    if !ids_proven(&d) {
        return Ok(());
    }
    assert!(!d.path().join("photos/2023/2023-04-21").exists());
    assert_eq!(
        e.core.library.as_ref().unwrap().selected_folder_keys(),
        [format!("root:{other}/2023-04-21")]
    );
    Ok(())
}

#[test]
fn one_folder_merged_of_several_asks_to_merge_that_folder() -> anyhow::Result<()> {
    let (d, mut e, mine, other, _) = clash()?;
    // The other one can't go: a file there has its name.
    std::fs::write(d.path().join("elsewhere/2023-04-22"), b"notes")?;
    let set = vec![
        (mine, "2023/2023-04-21".to_string()),
        (mine, "2023/2023-04-22".to_string()),
    ];
    e.request_folders_move(set, other, String::new());
    settle(&mut e);
    let (title, _, actions) = e.file_ops.question().expect("it asks");
    assert_eq!(
        title,
        "Merge folder “2023-04-21” into the one in “elsewhere”?"
    );
    assert_eq!(actions, ["Merge"]);
    Ok(())
}

/// Merged, with nothing else of them to move: the top bar says the merge
/// and the folder that stayed, not that none of the others moved.
#[test]
fn a_merge_beside_a_folder_that_stays_says_both() -> anyhow::Result<()> {
    let (d, mut e, mine, other, _) = clash()?;
    std::fs::write(d.path().join("elsewhere/2023-04-22"), b"notes")?;
    let set = vec![
        (mine, "2023/2023-04-21".to_string()),
        (mine, "2023/2023-04-22".to_string()),
    ];
    e.request_folders_move(set, other, String::new());
    settle(&mut e);
    confirm(&mut e);
    assert!(!e.core.activity.is_busy());
    assert!(d.path().join("elsewhere/2023-04-21/c.RAF").is_file());
    let line = e.core.messages.line();
    assert!(
        line.starts_with("Merged 2023-04-21 into the folder of its name in elsewhere: "),
        "{line}"
    );
    assert!(
        line.ends_with(" · 2023-04-22 stayed: A file or folder named 2023-04-22 is already there."),
        "{line}"
    );
    Ok(())
}

/// What the top bar says while folders move: the folders, or with merges
/// the steps, which are photos and duplicates too.
#[test]
fn a_run_with_merges_counts_steps_not_folders() -> anyhow::Result<()> {
    let (_d, mut e, mine, other, _) = clash()?;
    let set = vec![
        (mine, "2023/2023-04-21".to_string()),
        (mine, "2023/2023-04-22".to_string()),
    ];
    e.request_folders_move(set.clone(), other, String::new());
    settle(&mut e);
    let counts = e.file_ops.summary().unwrap().merges.clone();
    let moving = |choice| Verb::MoveFolders {
        folders: set.clone(),
        to_root: other,
        to: String::new(),
        into: "elsewhere".into(),
        stays: Vec::new(),
        merged: Merged {
            counts: counts.clone(),
            choice,
        },
    };
    assert_eq!(
        super::running_line(&moving(Some(super::merge::FIRST_CHOICE)), 36, 120, 0),
        "Moving and merging folders: step 37 of 120…"
    );
    assert_eq!(
        super::running_line(&moving(None), 1, 2, 0),
        "Moving folder 2 of 2…"
    );
    Ok(())
}

/// A Trash that takes files, as [`TestTrash`] does, but no folder.
struct NoFolderTrash(TestTrash);

impl Trash for NoFolderTrash {
    fn trash(&self, path: &Path) -> Result<TrashReceipt, TrashError> {
        match path.is_dir() {
            true => Err(TrashError::Failed("the Trash refused it".into())),
            false => self.0.trash(path),
        }
    }
}

#[test]
fn an_emptied_folder_the_trash_refuses_is_said_to_be_left_not_a_photo() -> anyhow::Result<()> {
    let (d, mut e, mine, other, trash) = clash()?;
    e.file_ops.trash = Arc::new(NoFolderTrash(TestTrash {
        dir: trash,
        n: AtomicUsize::new(0),
    }));
    ask(&mut e, mine, other);
    e.file_ops.choose_merge(Some(MergeChoice {
        duplicates: Duplicates::Trash,
        collisions: Collisions::KeepBoth,
    }));
    confirm(&mut e);
    assert!(!e.core.activity.is_busy());
    // An emptied folder goes to the Trash only where file ids are proven.
    if !ids_proven(&d) {
        return Ok(());
    }
    assert!(d.path().join("photos/2023/2023-04-21").is_dir());
    let line = e.core.messages.line();
    assert!(!line.contains("photo not moved"), "{line}");
    assert!(!line.contains("photos not moved"), "{line}");
    // The folder inside it the Trash refused stays, so the folder merged
    // isn't emptied and isn't tried.
    assert!(
        line.ends_with(" · 1 emptied folder left where it is: the Trash refused it"),
        "{line}"
    );
    Ok(())
}

/// A catalog that can't be read after a merge doesn't make the folder
/// merged look emptied: it stays shown where it is.
#[test]
fn a_folder_merged_is_not_followed_when_the_catalog_can_t_be_read() {
    let counts = vec![MergeCounts {
        folder: "2023-04-21".into(),
        root: RootId(1),
        from: "2023/2023-04-21".into(),
        with: crate::catalog::file_ops::MergeWith::Folder(RootId(2), "2023-04-21".into()),
        photos: 3,
        duplicates: 0,
        duplicates_kept: 0,
        collisions: 0,
        collisions_unnamed: 0,
        left: Vec::new(),
    }];
    fn unread<T>() -> anyhow::Result<T> {
        anyhow::bail!("the catalog is busy")
    }
    assert_eq!(super::merged_away(&counts, unread(), Ok(Vec::new())), []);
    assert_eq!(super::merged_away(&counts, Ok(Vec::new()), unread()), []);
    // Read, with nothing of it left: followed to the folder it merged with.
    assert_eq!(
        super::merged_away(&counts, Ok(Vec::new()), Ok(Vec::new())),
        [(
            RootId(1),
            "2023/2023-04-21".into(),
            RootId(2),
            "2023-04-21".into()
        )]
    );
}

/// The question says every reason a duplicate stays when duplicates go to
/// the Trash, a drive with no Trash among them.
#[test]
fn the_question_says_a_duplicate_stays_on_a_drive_with_no_trash() {
    let line = super::merge::kept_line(1, 2);
    assert!(line.starts_with("1 of them stays even so: "), "{line}");
    assert!(line.ends_with(", or the drive has no Trash."), "{line}");
}
