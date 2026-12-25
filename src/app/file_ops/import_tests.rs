//! Import Photos in the app (#806): the dialog's choices as the engine's
//! request, the open edit saved first, the catalog let go however the run
//! ends, a stale scan dropped, and the reporter's Fujifilm RAF imported By
//! Date with a template; driven by frames on synthetic files in a temporary
//! folder, the scan's file reads given by the test.
use super::tests::frame;
use crate::app::Editor;
use crate::app::testing::editor_with_catalog;
use crate::catalog::file_ops::{self, DateFolders, FileOp, ImportOutcome, Organize};
use crate::export_settings::NameFields;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Frames until the dialog's scan and plan are in and no run is under way.
fn settle(e: &mut Editor) {
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        let ctx = e.context.clone();
        e.events(&ctx);
        frame(e, Vec::new());
        let busy = e.file_ops.import_running()
            || (e.file_ops.import_open() && e.file_ops.import_scanning());
        if !busy {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("Import Photos never settled");
}

/// Whether copies can be imported into `destination`'s drive: one that
/// proves file ids, which overlayfs in CI's Linux containers doesn't, and
/// is refused as any such drive is. The engine's tests cover that refusal
/// and every step on a test disk; these real-disk tests say so and end
/// there, as the folder Trash's do.
fn copies_proven(destination: &Path) -> bool {
    let proven = rawmakase_fs::volume_facts(destination).is_ok_and(|f| f.stable_ids);
    if !proven {
        eprintln!("{}: file ids not proven here", destination.display());
    }
    proven
}

/// A reader of the scan's files: each one taken on 24 April 2026, a minute
/// apart by its name's order, but `undated` ones.
fn dated_reader(undated: &'static [&'static str]) -> super::import::FileReader {
    Arc::new(move |path: &Path| {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let minute = name.bytes().map(u32::from).sum::<u32>() % 60;
        Ok(NameFields {
            captured: (!undated.contains(&name.as_str()))
                .then(|| format!("2026-04-24T10:{minute:02}:00.000")),
            ..Default::default()
        })
    })
}

/// A card of `names` below `DCIM/100FUJI`, its folder; each file last
/// modified at noon UTC on 1 May 2026, the date an undated one is filed
/// under in any time zone.
fn card(d: &Path, names: &[&str]) -> anyhow::Result<PathBuf> {
    let dcim = d.join("card/DCIM/100FUJI");
    std::fs::create_dir_all(&dcim)?;
    let noon = std::time::UNIX_EPOCH + Duration::from_secs(1_777_636_800);
    for name in names {
        std::fs::write(dcim.join(name), format!("card {name}"))?;
        std::fs::File::options()
            .write(true)
            .open(dcim.join(name))?
            .set_modified(noon)?;
    }
    Ok(d.join("card/DCIM").canonicalize()?)
}

/// An editor on a catalog of `a.RAF`, Import Photos open on a card of
/// `names` with the library folder as destination, scanned.
fn open_dialog(names: &[&str]) -> anyhow::Result<(tempfile::TempDir, Editor, PathBuf, PathBuf)> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let root = d.path().canonicalize()?;
    let source = card(&root, names)?;
    let library = root.join("library");
    std::fs::create_dir(&library)?;
    e.file_ops.import_reader = Some(dated_reader(&["IMG_3.RAF"]));
    e.request_import();
    assert!(e.file_ops.import_open());
    e.import_source(&source);
    e.file_ops.import_destination(&library);
    frame(&mut e, Vec::new());
    settle(&mut e);
    Ok((d, e, source, library))
}

/// A destination that isn't there is looked for again while the dialog is open:
/// Import works once the folder is back, with no choice changed. What is wrong
/// stays shown meanwhile.
#[test]
fn a_destination_made_again_can_be_imported_to() -> anyhow::Result<()> {
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    let gone = library.with_file_name("events");
    e.file_ops.import_destination(&gone);
    let can_run = |e: &mut Editor| {
        let plan = e.file_ops.import_plan()?;
        Some(plan.is_ok_and(|p| p.can_run()))
    };
    assert!(frames_until(&mut e, |e| can_run(e).is_some()));
    assert_eq!(can_run(&mut e), Some(false), "there is no such folder");
    std::fs::create_dir(&gone)?;
    let until = Instant::now() + Duration::from_secs(8);
    while can_run(&mut e) != Some(true) {
        assert!(Instant::now() < until, "still refused");
        assert!(can_run(&mut e).is_some(), "what is wrong stays shown");
        let ctx = e.context.clone();
        e.events(&ctx);
        frame(&mut e, Vec::new());
        std::thread::sleep(Duration::from_millis(10));
    }
    e.press_import();
    settle(&mut e);
    let line = e.core.messages.line().to_string();
    assert!(line.starts_with("Imported 1 photo into events"), "{line}");
    Ok(())
}

/// A destination chosen while one before it is still looked at (a share that
/// doesn't answer) is planned at once.
#[test]
fn another_destination_doesnt_wait_for_one_that_hangs() -> anyhow::Result<()> {
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    // Its plan never comes back.
    e.file_ops.hold_plans = true;
    e.file_ops
        .import_destination(&library.with_file_name("share"));
    frame(&mut e, Vec::new());
    e.file_ops.hold_plans = false;
    let other = library.with_file_name("other");
    std::fs::create_dir(&other)?;
    e.file_ops.import_destination(&other);
    assert!(frames_until(&mut e, |e| {
        e.file_ops
            .import_plan()
            .is_some_and(|p| p.is_ok_and(|p| p.can_run()))
    }));
    Ok(())
}

/// Going back and forth between destinations that don't answer doesn't look at
/// either twice at once: each look holds a thread until it is answered.
#[test]
fn a_destination_chosen_again_isnt_looked_at_twice() -> anyhow::Result<()> {
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF"])?;
    assert!(frames_until(&mut e, |e| e.file_ops.import_plan().is_some()));
    // Their plans never come back.
    e.file_ops.hold_plans = true;
    for name in ["share", "other", "share", "other"] {
        e.file_ops.import_destination(&library.with_file_name(name));
        frame(&mut e, Vec::new());
    }
    assert_eq!(e.file_ops.import_plans_under_way(), 2);
    Ok(())
}

/// Nor is one after an Import that couldn't start, which leaves the dialog as it
/// was.
#[test]
fn an_import_that_cant_start_keeps_what_is_looked_at() -> anyhow::Result<()> {
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    // Its plan never comes back.
    e.file_ops.hold_plans = true;
    let share = library.with_file_name("share");
    e.file_ops.import_destination(&share);
    frame(&mut e, Vec::new());
    e.file_ops.hold_plans = false;
    e.file_ops.import_destination(&library);
    assert!(frames_until(&mut e, |e| {
        e.file_ops
            .import_plan()
            .is_some_and(|p| p.is_ok_and(|p| p.can_run()))
    }));
    assert!(e.core.activity.begin_file_change());
    e.press_import();
    assert_eq!(e.core.messages.line(), "Finish what is running first");
    e.core.activity.finish_file_change();
    assert_eq!(e.file_ops.import_plans_under_way(), 1);
    Ok(())
}

#[test]
fn the_dialogs_choices_are_the_engines_request() -> anyhow::Result<()> {
    // `a.RAF` with the catalog's photo's bytes: a suspected duplicate.
    let (d, mut e, source, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF", "IMG_3.RAF"])?;
    std::fs::write(source.join("100FUJI/a.RAF"), b"fixture")?;
    // A new source is a new scan.
    e.import_source(&source);
    frame(&mut e, Vec::new());
    settle(&mut e);
    let rows = e.file_ops.import_rows();
    let names: Vec<(&str, bool, bool, bool)> = rows
        .iter()
        .map(|(n, checked, dup, dated)| (n.as_str(), *checked, *dup, *dated))
        .collect();
    assert_eq!(
        names,
        [
            ("IMG_1.RAF", true, false, true),
            ("IMG_2.RAF", true, false, true),
            // No date: marked so, and still checked.
            ("IMG_3.RAF", true, false, false),
            // A suspected duplicate is greyed out, not imported.
            ("a.RAF", false, true, true),
        ]
    );
    let settings = e.file_ops.import_settings_mut();
    settings.organize = Organize::ByDate(DateFolders::YearThenMonth);
    settings.rename = true;
    settings
        .naming
        .choose_tokens("{{custom_token}}-{{naming_sequenceNumber_3Digits}}");
    settings.naming.custom_text = "Porto".into();
    settings.naming.start_number = 7;
    settings.into_subfolder = true;
    settings.subfolder = " Trip ".into();
    settings.shoot_name = "Porto 2026".into();
    settings.extensions = crate::catalog::file_ops::ExtensionCase::Lowercase;
    settings.creator = "Ann Lee".into();
    settings.copyright = "© Ann Lee".into();
    settings.keywords = "Porto, Places > Portugal".into();
    e.file_ops.import_check("IMG_2.RAF", false);
    // Checking a greyed-out one takes nothing.
    e.file_ops.import_check("a.RAF", true);
    let request = e.file_ops.import_request().expect("something to import");
    let sources: Vec<String> = request
        .sources
        .iter()
        .map(|s| {
            s.file
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(sources, ["IMG_1.RAF", "IMG_3.RAF"]);
    assert_eq!(request.source, source);
    assert_eq!(request.destination, library);
    assert_eq!(request.subfolder, "Trip");
    assert_eq!(
        request.organize,
        Organize::ByDate(DateFolders::YearThenMonth)
    );
    let naming = request.naming.as_ref().expect("Rename Files");
    assert_eq!(naming.start, 7);
    assert_eq!(naming.text, "Porto");
    assert_eq!(request.shoot_name, "Porto 2026");
    assert_eq!(
        request.extensions,
        crate::catalog::file_ops::ExtensionCase::Lowercase
    );
    assert!(request.skip_duplicates);
    assert_eq!(
        request.apply,
        crate::catalog::file_ops::ImportMetadata {
            creator: "Ann Lee".into(),
            copyright: "© Ann Lee".into(),
            keywords: vec![
                vec!["Porto".into()],
                vec!["Places".into(), "Portugal".into()]
            ],
        }
    );
    // Without Don't Import Suspected Duplicates it is imported as checked.
    e.file_ops.import_settings_mut().skip_duplicates = false;
    let request = e.file_ops.import_request().unwrap();
    assert_eq!(request.sources.len(), 3);
    assert!(!request.skip_duplicates);
    // Keywords that don't read plan nothing.
    e.file_ops.import_settings_mut().keywords = "Places > ".into();
    assert!(e.file_ops.import_request().is_none());
    e.file_ops.import_settings_mut().keywords.clear();
    e.file_ops.import_settings_mut().into_subfolder = false;
    let request = e.file_ops.import_request().unwrap();
    assert_eq!(request.subfolder, "", "the name kept, not used");
    // What the scan read is what goes: the capture time with it.
    assert!(request.sources[0].captured.is_some());
    assert_eq!(request.sources[1].captured, None);
    // Keeping names: no template.
    e.file_ops.import_settings_mut().rename = false;
    assert!(e.file_ops.import_request().unwrap().naming.is_none());
    drop(d);
    Ok(())
}

/// With finding people and naming after an import on, the photos Import Photos
/// added are kept to offer their faces for naming once found; with either off,
/// nothing is.
#[test]
fn an_import_is_offered_for_naming_people_only_when_asked() -> anyhow::Result<()> {
    for asked in [false, true] {
        let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF"])?;
        if !copies_proven(&library) {
            return Ok(());
        }
        let shown = e.core.library.as_mut().unwrap();
        shown.set_finds_people(true)?;
        shown.set_names_people_after_import(asked)?;
        frame(&mut e, Vec::new());
        settle(&mut e);
        e.press_import();
        settle(&mut e);
        let shown = e.core.library.as_ref().unwrap();
        let offered = shown.people_offer_photos().cloned();
        if asked {
            assert_eq!(offered.as_ref(), Some(shown.session.previous_import()));
            assert_eq!(offered.map(|p| p.len()), Some(2));
        } else {
            assert_eq!(offered, None);
        }
        // Not until their faces are found: these files have none to find.
        assert_eq!(shown.people_offer(), None);
    }
    Ok(())
}

/// Add imports register their added photos for the post-import People offer
/// just like Copy imports, replacing an earlier offer when enabled.
#[test]
fn an_add_import_is_offered_for_naming_people_only_when_asked() -> anyhow::Result<()> {
    for asked in [false, true] {
        let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
        let archive = d.path().join("archive");
        std::fs::create_dir_all(&archive)?;
        std::fs::write(archive.join("IMG_1.RAF"), b"raw one")?;
        std::fs::write(archive.join("IMG_2.RAF"), b"raw two")?;

        let shown = e.core.library.as_mut().unwrap();
        let existing = shown.session.photos()[0].id;
        shown.set_finds_people(true)?;
        shown.set_names_people_after_import(asked)?;
        if asked {
            shown.offer_people_for_tests(&[existing], 1);
        }

        e.file_ops.import_reader = Some(dated_reader(&[]));
        e.file_ops.import_settings.mode = super::import::ImportMode::Add;
        e.file_ops.import_settings.subfolders = false;
        e.file_ops.import_settings.destination = None;
        e.request_import();
        e.import_source(&archive);
        frame(&mut e, Vec::new());
        settle(&mut e);
        e.press_import();
        settle(&mut e);

        let shown = e.core.library.as_ref().unwrap();
        let offered = shown.people_offer_photos().cloned();
        if asked {
            assert_eq!(offered.as_ref(), Some(shown.session.previous_import()));
            assert_eq!(offered.as_ref().map(|p| p.len()), Some(2));
            assert!(!offered.unwrap().contains(&existing));
        } else {
            assert_eq!(offered, None);
        }
        assert_eq!(shown.people_offer(), None);
    }
    Ok(())
}

#[test]
fn photos_are_copied_into_date_folders_named_by_the_template() -> anyhow::Result<()> {
    let (_d, mut e, source, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF", "IMG_3.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    let settings = e.file_ops.import_settings_mut();
    settings.organize = Organize::ByDate(DateFolders::YearThenDate);
    settings.rename = true;
    settings
        .naming
        .choose_tokens("{{custom_token}}-{{naming_sequenceNumber_1Digit}}");
    settings.naming.custom_text = "Trip".into();
    settings.naming.start_number = 7;
    frame(&mut e, Vec::new());
    settle(&mut e);
    let plan = e.file_ops.import_plan().expect("planned")?;
    assert!(plan.can_run(), "{plan:?}");
    e.press_import();
    // Held until it copies: it may have to decide first what a crash left.
    assert!(e.core.activity.is_changing_files());
    settle(&mut e);
    assert!(!e.core.activity.is_importing());
    let dated = library.join("2026/2026-04-24");
    let mut copied: Vec<String> = std::fs::read_dir(&dated)?
        .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    copied.sort();
    assert_eq!(copied, ["Trip-7.RAF", "Trip-8.RAF"]);
    // No capture time: filed and named by its file's modification date.
    assert!(library.join("2026/2026-05-01/Trip-9.RAF").is_file());
    // The originals stay.
    assert!(source.join("100FUJI/IMG_1.RAF").is_file());
    let shown = e.core.library.as_ref().unwrap();
    assert_eq!(shown.session.previous_import().len(), 3);
    assert!(
        e.core.messages.line().contains("Imported 3 photos"),
        "{}",
        e.core.messages.line()
    );
    // The choices are kept for the next import.
    assert_eq!(e.file_ops.import_settings.naming.start_number, 7);
    assert_eq!(
        e.file_ops.import_settings.destination.as_ref(),
        Some(&library)
    );
    Ok(())
}

#[test]
fn a_failed_save_stops_the_import_and_copies_nothing() -> anyhow::Result<()> {
    let (d, mut e, _, library) = open_dialog(&["IMG_1.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    let ids: Vec<_> = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .photos()
        .iter()
        .map(|p| p.id)
        .collect();
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.document.opened_at(d.path().join("photos/a.RAF"));
    let before = e.core.document.edit.recipe().clone();
    e.core.document.edit.setup_mut().exposure = 1.;
    e.commit_edit(before, None);
    e.core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .db_for_tests()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_save BEFORE UPDATE OF recipe ON photos
             BEGIN SELECT RAISE(FAIL, 'disk full'); END;",
        )?;
    assert!(e.file_ops.import_plan().expect("planned")?.can_run());
    e.press_import();
    settle(&mut e);
    assert!(!e.core.activity.is_busy());
    assert!(e.file_ops.import_open(), "the dialog stays");
    assert!(
        e.core.messages.line().contains("nothing was imported"),
        "{}",
        e.core.messages.line()
    );
    assert!(e.core.document.edit.save_state().needs_save());
    assert_eq!(std::fs::read_dir(&library)?.count(), 0, "nothing copied");
    Ok(())
}

/// No import holds folders and files any more, and the background reads and
/// sidecar writes it paused go on.
fn let_go(e: &Editor) -> bool {
    let library = e.core.library.as_ref().unwrap();
    let reads = !library.reads_suspended && !library.background_held_for_tests();
    reads && !e.core.activity.is_importing() && !e.core.activity.is_busy()
}

#[test]
fn the_catalog_is_let_go_when_the_run_fails_panics_or_is_stopped() -> anyhow::Result<()> {
    // Stopped before its first photo: nothing is copied.
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    e.file_ops.stop_first = true;
    e.press_import();
    settle(&mut e);
    assert!(let_go(&e));
    assert!(!e.file_ops.import_open());
    assert!(
        e.core.messages.line().contains("2 photos not imported"),
        "{}",
        e.core.messages.line()
    );
    assert_eq!(std::fs::read_dir(&library)?.count(), 0);

    // Its worker panics.
    let (_d, mut e, _, _) = open_dialog(&["IMG_1.RAF"])?;
    e.file_ops.import_panics = true;
    e.press_import();
    settle(&mut e);
    assert!(let_go(&e));
    assert!(
        e.core.messages.line().contains("Stopped unexpectedly"),
        "{}",
        e.core.messages.line()
    );

    // It fails: another window holds the catalog's file operations.
    let (d, mut e, _, library) = open_dialog(&["IMG_1.RAF"])?;
    let lock = std::fs::File::create(d.path().join("test.rawmakase.file-operations-lock"))?;
    lock.lock()?;
    e.press_import();
    settle(&mut e);
    assert!(let_go(&e));
    assert!(
        e.core.messages.line().contains("stopped"),
        "{}",
        e.core.messages.line()
    );
    assert_eq!(std::fs::read_dir(&library)?.count(), 0);
    Ok(())
}

#[test]
fn a_plan_changed_under_the_lock_is_shown_again_and_copies_nothing() -> anyhow::Result<()> {
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    e.file_ops.import_settings_mut().organize = Organize::IntoOneFolder;
    frame(&mut e, Vec::new());
    settle(&mut e);
    assert!(e.file_ops.import_plan().unwrap()?.can_run());
    // Taken meanwhile, by another program.
    std::fs::write(library.join("IMG_1.RAF"), b"someone else's")?;
    e.press_import();
    settle(&mut e);
    assert!(!e.core.activity.is_busy());
    assert!(e.file_ops.import_open() && e.file_ops.import_changed());
    let plan = e.file_ops.import_plan().unwrap()?;
    assert_eq!(
        plan.photos[0].destination.as_deref(),
        Some(library.join("IMG_1-2.RAF").as_path())
    );
    // Confirmed, it runs.
    e.press_import();
    settle(&mut e);
    assert_eq!(
        std::fs::read(library.join("IMG_1-2.RAF"))?,
        b"card IMG_1.RAF"
    );
    assert_eq!(std::fs::read(library.join("IMG_1.RAF"))?, b"someone else's");
    Ok(())
}

#[test]
fn a_scan_of_an_earlier_source_is_dropped() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let root = d.path().canonicalize()?;
    let first = root.join("first");
    let second = root.join("second");
    std::fs::create_dir_all(&first)?;
    std::fs::create_dir_all(&second)?;
    std::fs::write(first.join("OLD.RAF"), b"old")?;
    std::fs::write(second.join("NEW.RAF"), b"new")?;
    // The first source's read waits until the second one is scanned.
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = Arc::new(Mutex::new(wait));
    let reader_first = first.clone();
    e.file_ops.import_reader = Some(Arc::new(move |path: &Path| {
        if path.starts_with(&reader_first) {
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(10));
        }
        Ok(NameFields::default())
    }));
    e.request_import();
    e.import_source(&first);
    frame(&mut e, Vec::new());
    let stale = e.file_ops.import_generation();
    e.import_source(&second);
    frame(&mut e, Vec::new());
    assert_ne!(e.file_ops.import_generation(), stale);
    settle(&mut e);
    assert_eq!(e.file_ops.import_rows()[0].0, "NEW.RAF");
    // The first scan ends now, its last file read, and answers: dropped.
    release.send(())?;
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        let ctx = e.context.clone();
        e.events(&ctx);
        std::thread::sleep(Duration::from_millis(10));
    }
    let rows = e.file_ops.import_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, "NEW.RAF");
    Ok(())
}

#[test]
fn a_file_that_cant_be_read_is_listed_with_why_and_not_imported() -> anyhow::Result<()> {
    let (_d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let root = _d.path().canonicalize()?;
    let source = card(&root, &["IMG_1.RAF", "BAD.RAF"])?;
    // The catalog's photo, after the unreadable file in the card's order:
    // its mark stays on its own row.
    std::fs::write(source.join("100FUJI/a.RAF"), b"fixture")?;
    e.file_ops.import_reader = Some(Arc::new(|path: &Path| {
        match path.file_name().unwrap() == "BAD.RAF" {
            true => Err("BAD.RAF can't be read".into()),
            false => Ok(NameFields::default()),
        }
    }));
    e.request_import();
    e.import_source(&source);
    frame(&mut e, Vec::new());
    settle(&mut e);
    let rows = e.file_ops.import_rows();
    let marked: Vec<(&str, bool)> = rows.iter().map(|r| (r.0.as_str(), r.2)).collect();
    assert_eq!(marked, [("IMG_1.RAF", false), ("a.RAF", true)]);
    let unreadable = e.file_ops.import_unreadable();
    assert_eq!(unreadable.len(), 1);
    assert!(unreadable[0].0.ends_with("BAD.RAF"));
    assert_eq!(unreadable[0].1, "BAD.RAF can't be read");
    Ok(())
}

/// The reporter's case (#806): a Fujifilm X-T20 RAF from a card, By Date
/// from the capture time the RAF itself gives, named by a template with
/// Original filename and Import #. The file is raw.pixls.us' CC0 sample
/// (`scripts/corpus/pixls.py download`, never committed); without
/// RAWMAKASE_CORPUS, or the file, the test says so and passes.
#[test]
fn the_reporters_fujifilm_raf_is_imported_by_date_with_a_template() -> anyhow::Result<()> {
    let Some(corpus) = std::env::var_os("RAWMAKASE_CORPUS") else {
        eprintln!("skipped: RAWMAKASE_CORPUS isn't set");
        return Ok(());
    };
    let raf = PathBuf::from(corpus)
        .join("raws/pixls/Fujifilm/X-T20/Fujifilm - X-T20 - 14bit 14bit compressed (3:2).RAF");
    if !raf.is_file() {
        eprintln!("skipped: {} isn't there", raf.display());
        return Ok(());
    }
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let root = d.path().canonicalize()?;
    let dcim = root.join("card/DCIM/100_FUJI");
    std::fs::create_dir_all(&dcim)?;
    std::fs::copy(&raf, dcim.join("DSCF0001.RAF"))?;
    let library = root.join("library");
    std::fs::create_dir(&library)?;
    if !copies_proven(&library) {
        return Ok(());
    }
    // The real reader: the capture time is the RAF's own.
    e.request_import();
    e.import_source(&root.join("card/DCIM"));
    e.file_ops.import_destination(&library);
    let settings = e.file_ops.import_settings_mut();
    settings.organize = Organize::ByDate(DateFolders::YearThenDate);
    settings.rename = true;
    settings
        .naming
        .choose_tokens("{{naming_importNumber_3Digits}}_{{image_originalName}}");
    frame(&mut e, Vec::new());
    settle(&mut e);
    let rows = e.file_ops.import_rows();
    assert_eq!(rows.len(), 1, "{:?}", e.file_ops.import_unreadable());
    assert!(rows[0].3, "the RAF gives its capture time");
    let captured = e.file_ops.import_request().unwrap().sources[0]
        .captured
        .clone()
        .unwrap();
    let plan = e.file_ops.import_plan().expect("planned")?;
    assert!(plan.can_run(), "{plan:?}");
    let to = plan.photos[0].destination.clone().unwrap();
    let (year, date) = (&captured[0..4], &captured[0..10]);
    assert_eq!(to.parent().unwrap(), library.join(year).join(date));
    e.press_import();
    settle(&mut e);
    assert!(!e.core.activity.is_busy());
    assert!(to.is_file(), "{} not copied", to.display());
    assert_eq!(
        std::fs::metadata(&to)?.len(),
        std::fs::metadata(&raf)?.len()
    );
    let name = to.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.ends_with("DSCF0001.RAF"), "{name}");
    let shown = e.core.library.as_ref().unwrap();
    assert_eq!(shown.session.previous_import().len(), 1);
    Ok(())
}

#[test]
fn a_run_failing_after_photos_were_added_says_what_it_added() -> anyhow::Result<()> {
    let (_d, mut e, _source, _library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF"])?;
    if !copies_proven(&_library) {
        return Ok(());
    }
    // The run's end can't be journalled, every photo added before it.
    e.core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .db_for_tests()
        .execute_batch(
            "CREATE TRIGGER finish_fails BEFORE UPDATE OF state ON file_operations
             WHEN NEW.state='done' AND OLD.preconditions LIKE '%\"finish\"%'
             BEGIN SELECT RAISE(FAIL, 'disk full'); END",
        )?;
    let plan = e.file_ops.import_plan().expect("planned")?;
    assert!(plan.can_run(), "{plan:?}");
    e.press_import();
    settle(&mut e);
    assert!(!e.core.activity.is_busy());
    let line = e.core.messages.line();
    assert!(
        line.contains("Imported 2 photos") && line.contains("stopped"),
        "{line}"
    );
    assert_eq!(
        e.core
            .library
            .as_ref()
            .unwrap()
            .session
            .previous_import()
            .len(),
        2
    );
    Ok(())
}

#[test]
fn a_photo_found_in_the_catalog_since_the_scan_is_shown_as_a_duplicate() -> anyhow::Result<()> {
    let (_d, mut e, _source, _library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF"])?;
    if !copies_proven(&_library) {
        return Ok(());
    }
    assert!(
        e.file_ops.import_rows().iter().all(|r| !r.2),
        "none suspected at the scan"
    );
    // Another import added it meanwhile: the catalog knows its name and size.
    let size = "card IMG_1.RAF".len() as i64;
    e.core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .db_for_tests()
        .execute(
            "UPDATE photo_import_facts SET original_name='IMG_1.RAF', size=?1",
            [size],
        )?;
    // The next plan finds it, and the dialog shows it so, unchecked.
    e.file_ops.import_settings_mut().organize = Organize::ByDate(DateFolders::Date);
    frame(&mut e, Vec::new());
    settle(&mut e);
    let rows = e.file_ops.import_rows();
    let first = rows.iter().find(|r| r.0 == "IMG_1.RAF").unwrap();
    // (name, checked, suspected, dated)
    assert!(first.2 && !first.1, "{rows:?}");
    Ok(())
}

#[test]
fn a_photo_found_in_the_catalog_as_import_runs_is_shown_as_a_duplicate() -> anyhow::Result<()> {
    let (_d, mut e, _source, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    let plan = e.file_ops.import_plan().expect("planned")?;
    assert!(plan.can_run());
    // Another import adds it after the preview, before Import.
    let size = "card IMG_1.RAF".len() as i64;
    e.core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .db_for_tests()
        .execute(
            "UPDATE photo_import_facts SET original_name='IMG_1.RAF', size=?1",
            [size],
        )?;
    e.press_import();
    settle(&mut e);
    // Nothing copied; the dialog asks again, the photo marked and unchecked.
    assert!(e.file_ops.import_open());
    assert_eq!(std::fs::read_dir(&library)?.count(), 0);
    let rows = e.file_ops.import_rows();
    let first = rows.iter().find(|r| r.0 == "IMG_1.RAF").unwrap();
    // (name, checked, suspected, dated)
    assert!(first.2 && !first.1, "{rows:?}");
    Ok(())
}

/// A plan in flight when Import is pressed never comes back to the dialog:
/// a plan changed under the lock must leave the dialog planning again.
#[test]
fn the_dialog_plans_again_after_a_run_found_the_names_changed() -> anyhow::Result<()> {
    let (_d, mut e, _, _library) = open_dialog(&["IMG_1.RAF"])?;
    if !copies_proven(&_library) {
        return Ok(());
    }
    let a = e.file_ops.import_plan().unwrap()?;
    assert!(a.can_run());
    // A plan for other choices is in flight.
    e.file_ops.hold_plans = true;
    e.file_ops.import_settings_mut().organize = Organize::IntoOneFolder;
    frame(&mut e, Vec::new());
    // Back to the choices of the plan shown: Import is on again.
    e.file_ops.import_settings_mut().organize = Organize::ByDate(DateFolders::YearThenDate);
    frame(&mut e, Vec::new());
    e.file_ops.hold_plans = false;
    assert!(e.file_ops.import_plan().is_some(), "plan A shown again");
    // The name is taken meanwhile.
    let to = a.photos[0].destination.clone().unwrap();
    std::fs::create_dir_all(to.parent().unwrap())?;
    std::fs::write(&to, b"someone else's")?;
    e.press_import();
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until && !e.file_ops.import_open() {
        let ctx = e.context.clone();
        e.events(&ctx);
        frame(&mut e, Vec::new());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(e.file_ops.import_open() && e.file_ops.import_changed());
    // Now the user changes a choice: it must be planned.
    e.file_ops.import_settings_mut().organize = Organize::IntoOneFolder;
    let until = Instant::now() + Duration::from_secs(5);
    let mut planned = false;
    while Instant::now() < until {
        let ctx = e.context.clone();
        e.events(&ctx);
        frame(&mut e, Vec::new());
        if e.file_ops.import_plan().is_some() {
            planned = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(planned, "the dialog never plans again");
    Ok(())
}

/// A card of small JPEGs named `names` in `d`, so each has a thumbnail.
fn jpeg_card(d: &Path, names: &[&str]) -> anyhow::Result<PathBuf> {
    let folder = d.join("jpegs");
    std::fs::create_dir_all(&folder)?;
    for name in names {
        image::RgbImage::from_pixel(32, 24, image::Rgb([200, 120, 40]))
            .save_with_format(folder.join(name), image::ImageFormat::Jpeg)?;
    }
    Ok(folder.canonicalize()?)
}

/// Frames until `done` holds; `false` if it never does.
fn frames_until(e: &mut Editor, done: impl Fn(&mut Editor) -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        let ctx = e.context.clone();
        e.events(&ctx);
        frame(e, Vec::new());
        if done(e) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

/// A photo is shown, with its thumbnail, as soon as it is read: the well
/// doesn't wait for the rest of the card.
#[test]
fn photos_and_thumbnails_are_shown_while_the_card_is_still_read() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let source = jpeg_card(&d.path().canonicalize()?, &["A.JPG", "B.JPG", "C.JPG"])?;
    // C's read waits until the test lets it go.
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = Arc::new(Mutex::new(wait));
    e.file_ops.import_reader = Some(Arc::new(move |path: &Path| {
        if path.ends_with("C.JPG") {
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(10));
        }
        Ok(NameFields::default())
    }));
    e.request_import();
    e.import_source(&source);
    let shown = |e: &mut Editor| {
        let rows = e.file_ops.import_rows();
        let names: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
        names == ["A.JPG", "B.JPG"] && e.file_ops.import_thumbnails() == ["A.JPG", "B.JPG"]
    };
    let early = frames_until(&mut e, shown);
    assert!(e.file_ops.import_scanning(), "C is still being read");
    release.send(())?;
    assert!(early, "A and B weren't shown while C was read");
    settle(&mut e);
    let rows = e.file_ops.import_rows();
    let names: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(names, ["A.JPG", "B.JPG", "C.JPG"]);
    assert!(frames_until(&mut e, |e| e
        .file_ops
        .import_thumbnails()
        .len()
        == 3));
    Ok(())
}

/// Every photo is listed by name once the card is listed, however long the
/// first takes to read, and is one the import can take only once it is read.
#[test]
fn photos_are_listed_by_name_before_any_is_read() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let root = d.path().canonicalize()?;
    let names = ["A.RAF", "B.RAF", "C.RAF"];
    let source = card(&root, &names)?;
    // No read ends until the test lets it.
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = Arc::new(Mutex::new(wait));
    e.file_ops.import_reader = Some(Arc::new(move |_: &Path| {
        let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(10));
        Ok(NameFields::default())
    }));
    e.request_import();
    e.import_source(&source);
    let listed = frames_until(&mut e, |e| e.file_ops.import_waiting() == names);
    let rows = e.file_ops.import_rows();
    release.send(())?;
    let first = frames_until(&mut e, |e| {
        e.file_ops.import_rows().len() == 1 && e.file_ops.import_waiting() == ["B.RAF", "C.RAF"]
    });
    drop(release);
    assert!(listed, "the names weren't shown while the first was read");
    assert!(rows.is_empty(), "a photo not read can't be imported");
    assert!(first, "a photo read is still among those waiting");
    settle(&mut e);
    assert_eq!(e.file_ops.import_rows().len(), 3);
    assert!(e.file_ops.import_waiting().is_empty());
    Ok(())
}

/// The card's photos are read side by side, as Add Folder reads new
/// photos, and still listed in their names' order: IMG_2, read last here,
/// comes second. The first is read alone, before the others: its read loads
/// what all of them share (the imported lens profiles), once.
#[test]
fn photos_are_read_side_by_side_and_listed_in_order() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let root = d.path().canonicalize()?;
    let names = ["IMG_1.RAF", "IMG_2.RAF", "IMG_3.RAF", "IMG_4.RAF"];
    let source = card(&root, &names)?;
    // One core reads one photo at a time.
    let side_by_side = std::thread::available_parallelism().is_ok_and(|n| n.get() > 1);
    /// Reads under way, the most at once after the first, whether the
    /// first ended, whether another was under way with it, and whether
    /// IMG_3's ended.
    #[derive(Default)]
    struct Reads {
        now: usize,
        most: usize,
        first_done: bool,
        first_shared: bool,
        third_done: bool,
    }
    let state = Arc::new((Mutex::new(Reads::default()), std::sync::Condvar::new()));
    let reads = state.clone();
    e.file_ops.import_reader = Some(Arc::new(move |path: &Path| {
        let (lock, changed) = &*reads;
        let first = path.ends_with("IMG_1.RAF");
        let mut s = lock.lock().unwrap();
        s.now += 1;
        if !first {
            s.most = s.most.max(s.now);
        }
        changed.notify_all();
        // Each read after the first waits, up to a while, for another to be
        // under way with it; IMG_2's also for IMG_3's to end.
        let second = path.ends_with("IMG_2.RAF");
        let (mut s, _) = changed
            .wait_timeout_while(s, Duration::from_secs(5), |s| {
                side_by_side && !first && (s.most < 2 || (second && !s.third_done))
            })
            .unwrap();
        if first {
            s.first_shared = s.now > 1;
            s.first_done = true;
        }
        if path.ends_with("IMG_3.RAF") {
            s.third_done = true;
        }
        s.now -= 1;
        changed.notify_all();
        Ok(NameFields::default())
    }));
    e.request_import();
    e.import_source(&source);
    frame(&mut e, Vec::new());
    settle(&mut e);
    let s = state.0.lock().unwrap();
    assert!(
        s.first_done && !s.first_shared,
        "the first was read with others"
    );
    assert!(
        !side_by_side || s.most >= 2,
        "no two photos were read at once"
    );
    drop(s);
    let rows = e.file_ops.import_rows();
    let listed: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(listed, names);
    Ok(())
}

/// A scan that stops unexpectedly after some photos were shown lists none:
/// what it showed was never matched for duplicates, so it isn't imported.
#[test]
fn a_scan_that_fails_partway_withdraws_the_photos_it_showed() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let source = card(
        &d.path().canonicalize()?,
        &["IMG_1.RAF", "IMG_2.RAF", "IMG_3.RAF"],
    )?;
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = Arc::new(Mutex::new(wait));
    e.file_ops.import_reader = Some(Arc::new(move |path: &Path| {
        if path.ends_with("IMG_3.RAF") {
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(10));
            panic!("the reader broke");
        }
        Ok(NameFields::default())
    }));
    e.request_import();
    e.import_source(&source);
    let shown = frames_until(&mut e, |e| e.file_ops.import_rows().len() == 2);
    release.send(())?;
    assert!(shown);
    settle(&mut e);
    assert!(e.file_ops.import_rows().is_empty());
    assert!(e.file_ops.import_thumbnails().is_empty());
    assert!(e.file_ops.import_request().is_none());
    Ok(())
}

/// Runs the import planned, held once `after` photos are decided until what
/// is returned is dropped; the frames until then are drawn, so the photos it
/// added are shown.
fn hold_import(e: &mut Editor, after: usize) -> std::sync::mpsc::Sender<()> {
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    e.file_ops.import_hold = Some(Arc::new(move |decided| {
        if decided == after {
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(20));
        }
    }));
    let listed = e.core.library.as_ref().unwrap().session.photos().len();
    e.press_import();
    assert!(
        frames_until(e, |e| {
            let library = e.core.library.as_ref().unwrap();
            library.session.photos().len() == listed + after
        }),
        "the photos copied weren't shown while the rest waits"
    );
    assert!(e.file_ops.import_running());
    assert!(e.core.activity.is_importing() && !e.core.activity.is_busy());
    // The photos copied are culled: their previews are read, and nothing else.
    let library = e.core.library.as_ref().unwrap();
    assert!(!library.reads_suspended && library.background_held_for_tests());
    release
}

/// A photo whose read keeps the run waiting is named while it does and at the
/// end, with that the card may be faulty; the import itself went well.
#[test]
fn an_import_held_up_by_its_card_says_so() -> anyhow::Result<()> {
    let line = held_up(true)?;
    let Some(line) = line else { return Ok(()) };
    assert!(
        line.starts_with("Imported 3 photos into library")
            && line.contains("the card may be faulty: it didn't answer for")
            && line.ends_with("s at IMG_2.RAF"),
        "{line}"
    );
    Ok(())
}

/// What else a photo waits for (the catalog, the drive copied to) isn't the
/// card's doing.
#[test]
fn an_import_held_up_by_something_else_doesnt_blame_the_card() -> anyhow::Result<()> {
    let line = held_up(false)?;
    let Some(line) = line else { return Ok(()) };
    assert_eq!(line, "Imported 3 photos into library");
    Ok(())
}

/// The message of an import of three photos from a card, the second held up
/// for longer than a read may take: in its read (`reading`), or before it.
fn held_up(reading: bool) -> anyhow::Result<Option<String>> {
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF", "IMG_4.RAF"])?;
    if !copies_proven(&library) {
        return Ok(None);
    }
    e.file_ops.import_from_card();
    let long = Duration::from_millis(4600);
    // Held until it was named, however slowly the frames come.
    let (release, wait) = std::sync::mpsc::channel::<()>();
    if reading {
        let (once, wait) = (std::sync::Once::new(), Mutex::new(wait));
        e.file_ops.import_reading = Some(Arc::new(move |file| {
            if file.ends_with("IMG_2.RAF") {
                once.call_once(|| {
                    let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(20));
                });
            }
        }));
    } else {
        e.file_ops.import_hold = Some(Arc::new(move |decided| {
            if decided == 1 {
                std::thread::sleep(long);
            }
        }));
    }
    e.press_import();
    let waiting = |e: &mut Editor| {
        let said = e.import_progress();
        said.is_some_and(|(text, _)| {
            text.contains(" photos · waiting ") && text.ends_with(" s for IMG_2.RAF")
        })
    };
    let named = frames_until(&mut e, |e| waiting(e) || !e.file_ops.import_running());
    assert!(named);
    assert_eq!(e.file_ops.import_running(), reading, "the photo waited for");
    drop(release);
    settle(&mut e);
    Ok(Some(e.core.messages.line().to_string()))
}

fn photo_named(e: &Editor, name: &str) -> crate::catalog::Photo {
    let library = e.core.library.as_ref().unwrap();
    let mut photos = library.session.photos().iter();
    photos.find(|p| p.filename == name).unwrap().clone()
}

/// Opens catalog photo `name` as Develop would and brightens it.
fn edit_photo(e: &mut Editor, name: &str, exposure: f32) {
    let photo = photo_named(e, name);
    e.core.document.catalog_photo = Some(photo.id);
    e.core.document.opened_at(photo.path);
    let before = e.core.document.edit.recipe().clone();
    e.core.document.edit.setup_mut().exposure = exposure;
    e.commit_edit(before, None);
}

/// The exposure the catalog has for photo `name`.
fn saved_exposure(e: &Editor, name: &str) -> Option<f32> {
    let catalog = e.core.library.as_ref().unwrap().session.catalog();
    let photo = photo_named(e, name);
    let saved = catalog.load_edit(photo.id, &*photo.path).unwrap();
    saved.map(|edit| edit.recipe.exposure)
}

#[test]
fn photos_are_culled_and_edited_while_the_rest_is_copied() -> anyhow::Result<()> {
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF", "IMG_4.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    let release = hold_import(&mut e, 1);
    assert_eq!(
        e.import_progress(),
        Some(("Importing 2 of 3 photos…".to_string(), true))
    );
    // Previous Import is shown, with the photo in it, its capture time known.
    let first = photo_named(&e, "IMG_1.RAF");
    assert!(!first.captured.is_empty());
    let shown = e.core.library.as_mut().unwrap();
    assert!(shown.filters.previous_import);
    assert!(shown.is_available(&first.path));
    let generation = shown.session.generation();
    // It is rated; one there before is edited, and saved on leaving it.
    shown.set_metadata(&[(first.id, 5, 1, "Red".into())])?;
    shown.select(Some(first.id));
    edit_photo(&mut e, "a.RAF", 1.5);
    assert!(e.flush(), "{}", e.core.messages.line());
    assert_eq!(saved_exposure(&e, "a.RAF"), Some(1.5));
    // So is the photo just copied.
    edit_photo(&mut e, "IMG_1.RAF", 0.5);
    assert!(e.flush(), "{}", e.core.messages.line());
    // The user goes elsewhere in the Library, and stays there.
    let shown = e.core.library.as_mut().unwrap();
    shown.filters.previous_import = false;
    shown.filter();
    drop(release);
    settle(&mut e);

    let shown = e.core.library.as_ref().unwrap();
    assert_eq!(shown.session.photos().len(), 4);
    assert_eq!(shown.session.previous_import().len(), 3);
    assert!(!shown.filters.previous_import, "the view was changed");
    assert_eq!(shown.selected(), Some(first.id));
    assert_eq!(
        shown.session.generation(),
        generation,
        "nothing listed before was read again"
    );
    let first = photo_named(&e, "IMG_1.RAF");
    assert_eq!((first.rating, first.flag, &*first.label), (5, 1, "Red"));
    assert_eq!(saved_exposure(&e, "IMG_1.RAF"), Some(0.5));
    assert!(let_go(&e));
    // What was shown piece by piece is what the catalog holds.
    let listed: Vec<_> = shown_ids(&e);
    e.core.library.as_mut().unwrap().session.reload()?;
    assert_eq!(listed, shown_ids(&e));
    Ok(())
}

/// The photos listed, in order, each with its folder's count.
fn shown_ids(e: &Editor) -> Vec<(crate::catalog::PhotoId, String, usize)> {
    let session = &e.core.library.as_ref().unwrap().session;
    let count = |p: &crate::catalog::Photo| {
        let mut folders = session.folders().iter();
        folders.find(|f| f.id == p.folder).unwrap().count
    };
    (session.photos().iter())
        .map(|p| (p.id, p.captured.clone(), count(p)))
        .collect()
}

/// What would change the folders and files an import counts on waits for it,
/// and says so.
#[test]
fn folders_files_and_other_catalogs_wait_for_an_import() -> anyhow::Result<()> {
    let (d, mut e, _, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    let generation = |e: &Editor| e.core.library.as_ref().unwrap().session.generation();
    let before = generation(&e);
    let release = hold_import(&mut e, 1);
    assert_ne!(
        generation(&e),
        before,
        "a folder scanned before it would offer the copies as new photos"
    );
    assert!(!e.core.activity.begin_folder_change());
    assert!(!e.core.activity.begin_file_change());
    let catalog = e.core.library.as_ref().unwrap().session.catalog();
    let location = catalog.location().clone();
    let another = d.path().join("another.rawmakase");
    crate::catalog::Catalog::create(&another)?;
    let ctx = e.context.clone();
    e.load_catalog(another, &ctx);
    let line = e.core.messages.line().to_string();
    assert!(line.contains("Wait for the import"), "{line}");
    e.request_import();
    let line = e.core.messages.line().to_string();
    assert!(line.contains("Finish what is running"), "{line}");
    assert!(e.file_ops.import_running() && !e.file_ops.import_open());
    let library = e.core.library.as_ref().unwrap();
    assert_eq!(library.session.catalog().location(), &location);
    drop(release);
    settle(&mut e);
    assert!(let_go(&e) && e.core.activity.begin_folder_change());
    Ok(())
}

/// Closing stops the import after the photo under way and waits for it. Close
/// anyway doesn't wait, and saves the open photo's edit, made meanwhile.
#[test]
fn closing_during_an_import_waits_and_closing_anyway_saves_the_edit() -> anyhow::Result<()> {
    use crate::app::shell::close::{PendingModal, QuitDecision};
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF", "IMG_4.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    let release = hold_import(&mut e, 1);
    edit_photo(&mut e, "a.RAF", 2.);
    assert!(e.closing_waits_for().is_some());
    let decision = e.on_close_requested(Instant::now());
    assert!(
        matches!(decision, QuitDecision::Defer(PendingModal::PendingWork)),
        "{decision:?}"
    );
    assert_eq!(saved_exposure(&e, "a.RAF"), None, "not closed yet");
    e.core.close.request_close_anyway();
    let decision = e.on_close_requested(Instant::now());
    assert!(!matches!(decision, QuitDecision::Defer(_)), "{decision:?}");
    assert_eq!(saved_exposure(&e, "a.RAF"), Some(2.));
    drop(release);
    settle(&mut e);
    // It stopped after the photo it was at when asked.
    let session = &e.core.library.as_ref().unwrap().session;
    assert_eq!(session.previous_import().len(), 1);
    assert!(let_go(&e));
    Ok(())
}

/// The whole window while an import runs: the count and Stop in the top bar,
/// and the photos copied so far in Previous Import.
#[test]
fn shots_of_an_import_under_way() {
    use crate::app::ui::shots;
    use eframe::egui;
    if std::env::var_os("RAWMAKASE_UI_SHOTS").is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (source, library) = (root.join("card"), root.join("library"));
    let from = source.clone();
    // Never sent to: the run waits for it after its second photo.
    let (_release, wait) = std::sync::mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    shots::shot_after(
        "import-under-way",
        egui::Vec2::new(1440., 900.),
        move |e, ctx| {
            let photos = jpeg_card(&root, &["home.JPG"]).unwrap();
            let catalog = root.join("photos.rawmakase");
            crate::catalog::Catalog::create(&catalog)
                .unwrap()
                .add_folder(&photos)
                .unwrap();
            e.set_library(crate::app::library::Library::load(&catalog, ctx.clone()).unwrap());
            e.onboarding.visible = false;
            std::fs::create_dir(&source).unwrap();
            std::fs::create_dir(&library).unwrap();
            for i in 0..3 {
                image::RgbImage::from_pixel(96, 64, image::Rgb([90 + 40 * i, 120, 150]))
                    .save(source.join(format!("L105151{i}.jpg")))
                    .unwrap();
            }
            e.file_ops.import_hold = Some(Arc::new(move |decided| {
                if decided == 2 {
                    let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(20));
                }
            }));
            e.request_import();
            e.import_source(&from);
            e.file_ops.import_destination(&library);
        },
        |e, ctx| {
            let ctx = ctx.clone();
            e.events(&ctx);
            egui::Area::new(egui::Id::new("shot-window"))
                .order(egui::Order::Background)
                .fixed_pos(egui::Pos2::ZERO)
                .show(&ctx, |ui| {
                    ui.set_min_size(ctx.content_rect().size());
                    e.draw(ui);
                });
        },
        |harness| {
            let until = Instant::now() + Duration::from_secs(15);
            loop {
                harness.run_steps(1);
                let e = harness.state_mut().as_mut().unwrap();
                if e.file_ops.import_open() && e.file_ops.import_plan().is_some() {
                    e.press_import();
                }
                let library = e.core.library.as_ref().unwrap();
                if library.session.photos().len() == 3 {
                    break;
                }
                assert!(
                    Instant::now() < until,
                    "the import never began: {} photos, {:?}, open {}, {}",
                    library.session.photos().len(),
                    e.import_progress(),
                    e.file_ops.import_open(),
                    e.core.messages.line()
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            // Their thumbnails.
            for _ in 0..20 {
                harness.run_steps(1);
                std::thread::sleep(Duration::from_millis(20));
            }
        },
    );
}

/// Behind other windows, where nothing is drawn, the foreground is let go as
/// well once the import copies, so the open edit goes on being saved.
#[test]
fn an_import_lets_the_foreground_go_behind_other_windows() -> anyhow::Result<()> {
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    e.file_ops.import_hold = Some(Arc::new(move |decided| {
        if decided == 1 {
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(20));
        }
    }));
    e.press_import();
    let until = Instant::now() + Duration::from_secs(10);
    let ctx = e.context.clone();
    while !e.core.activity.is_importing() && Instant::now() < until {
        e.background(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(e.core.activity.is_importing() && !e.core.activity.is_busy());
    drop(release);
    settle(&mut e);
    assert!(let_go(&e));
    Ok(())
}

/// Undo in Previous Import goes back to the photo, with the photos that came
/// since still there; and where the selected photo stood on screen is kept as
/// earlier ones arrive.
#[test]
fn undo_during_an_import_keeps_the_photos_that_came_since() -> anyhow::Result<()> {
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    let release = hold_import(&mut e, 1);
    let place = e.core.library.as_ref().unwrap().place();
    assert_eq!(place.filters.members.len(), 1);
    drop(release);
    settle(&mut e);
    let shown = e.core.library.as_mut().unwrap();
    shown.go_to_place(&place);
    assert_eq!(shown.filters.members.len(), 2);
    Ok(())
}

/// An edit that can't be saved keeps the window open on Close anyway. Once it
/// is saved after all the window closes; or it is given up. The import still
/// runs either way.
#[test]
fn an_edit_not_saved_on_close_anyway_is_saved_later_or_given_up() -> anyhow::Result<()> {
    close_anyway_unsaved(true)?;
    close_anyway_unsaved(false)
}

fn close_anyway_unsaved(given_up: bool) -> anyhow::Result<()> {
    use crate::app::shell::close::QuitDecision;
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    let release = hold_import(&mut e, 1);
    edit_photo(&mut e, "a.RAF", 2.);
    let catalog = e.core.library.as_ref().unwrap().session.catalog();
    // Of the catalog, not of this connection: closing saves on another.
    catalog.db_for_tests().execute_batch(
        "CREATE TRIGGER fail_save BEFORE UPDATE OF recipe ON photos
         BEGIN SELECT RAISE(FAIL, 'disk full'); END;",
    )?;
    e.core.close.request_close_anyway();
    let decision = e.on_close_requested(Instant::now());
    assert!(matches!(decision, QuitDecision::Defer(_)), "{decision:?}");
    assert_eq!(e.poll_quit_decision(), None, "not saved yet");
    if given_up {
        e.close_without_saving_from_pending_work();
    } else {
        let catalog = e.core.library.as_ref().unwrap().session.catalog();
        catalog
            .db_for_tests()
            .execute_batch("DROP TRIGGER fail_save")?;
        assert!(e.flush());
        assert_eq!(e.poll_quit_decision(), Some(QuitDecision::ExitNow));
    }
    let decision = e.on_close_requested(Instant::now());
    assert_eq!(decision, QuitDecision::Allow);
    let saved = (!given_up).then_some(2.);
    assert_eq!(saved_exposure(&e, "a.RAF"), saved);
    assert!(e.file_ops.import_running());
    drop(release);
    Ok(())
}

/// Close anyway, its save failed, still closes the window when the import ends
/// before the save has gone through.
#[test]
fn close_anyway_closes_once_the_edit_is_saved_also_after_the_import() -> anyhow::Result<()> {
    use crate::app::shell::close::QuitDecision;
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    let release = hold_import(&mut e, 1);
    let run = import_run(&e);
    edit_photo(&mut e, "a.RAF", 2.);
    let catalog = e.core.library.as_ref().unwrap().session.catalog();
    let db = catalog.db_for_tests();
    db.execute_batch(
        "CREATE TRIGGER fail_save BEFORE UPDATE OF recipe ON photos
         BEGIN SELECT RAISE(FAIL, 'disk full'); END;",
    )?;
    e.core.close.request_close_anyway();
    let decision = e.on_close_requested(Instant::now());
    assert!(matches!(decision, QuitDecision::Defer(_)), "{decision:?}");
    // No frame sees the save go through while the import still runs.
    e.import_done(run, Err("the card is gone".into()));
    assert!(let_go(&e));
    let catalog = e.core.library.as_ref().unwrap().session.catalog();
    catalog
        .db_for_tests()
        .execute_batch("DROP TRIGGER fail_save")?;
    assert_eq!(e.poll_quit_decision(), Some(QuitDecision::ExitNow));
    let decision = e.on_close_requested(Instant::now());
    assert_eq!(decision, QuitDecision::Allow);
    assert_eq!(saved_exposure(&e, "a.RAF"), Some(2.));
    drop(release);
    Ok(())
}

/// What is being typed stays when the catalog is read again whole after an
/// import and it can't be saved just then, whether the catalog can be read or
/// not.
#[test]
fn typing_that_cant_be_saved_outlasts_an_import_that_fails() -> anyhow::Result<()> {
    typing_outlasts_a_failed_import(true)?;
    typing_outlasts_a_failed_import(false)
}

fn typing_outlasts_a_failed_import(readable: bool) -> anyhow::Result<()> {
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    let release = hold_import(&mut e, 1);
    let run = import_run(&e);
    let photo = photo_named(&e, "a.RAF").id;
    let mut shown = e.library_host().unwrap();
    shown.filters.previous_import = false;
    shown.filter();
    shown.select(Some(photo));
    let copy = shown.create_virtual_copy(photo)?.value;
    shown.select(Some(photo));
    shown.type_note_for_tests("Ask Anna");
    shown.type_copy_name_for_tests(copy, "Warm");
    let read_only = |e: &Editor, on: &str| {
        let catalog = e.core.library.as_ref().unwrap().session.catalog();
        let db = catalog.db_for_tests();
        db.execute_batch(&format!("PRAGMA query_only={on}"))
    };
    let rename = |e: &Editor, from: &str, to: &str| {
        let catalog = e.core.library.as_ref().unwrap().session.catalog();
        let db = catalog.db_for_tests();
        db.execute_batch(&format!("ALTER TABLE {from} RENAME TO {to}"))
    };
    // The worker's connection is done with the catalog: only this one is left.
    drop(release);
    let done = Instant::now() + Duration::from_secs(10);
    while e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .photos()?
        .len()
        < 4
    {
        assert!(Instant::now() < done, "the import never ended");
        std::thread::sleep(Duration::from_millis(5));
    }
    if !readable {
        rename(&e, "photos", "photos_away")?;
    }
    read_only(&e, "ON")?;
    e.import_done(run, Err("the card is gone".into()));
    for _ in 0..3 {
        frame(&mut e, Vec::new());
    }
    assert!(e.library_host_ref().unwrap().has_drafts());
    read_only(&e, "OFF")?;
    if !readable {
        rename(&e, "photos_away", "photos")?;
    }
    assert!(e.commit_library_drafts());
    let catalog = e.core.library.as_ref().unwrap().session.catalog();
    assert_eq!(catalog.notes_of(&[photo])?[&photo], "Ask Anna");
    let photos = catalog.photos()?;
    let copy = photos.iter().find(|p| p.id == copy).unwrap();
    assert_eq!(copy.copy_name, "Warm");
    Ok(())
}

/// The user who left Previous Import during an import isn't taken back there
/// when what it added can't be read.
#[test]
fn an_import_whose_result_cant_be_read_leaves_the_view() -> anyhow::Result<()> {
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    let release = hold_import(&mut e, 1);
    let run = import_run(&e);
    let mut shown = e.library_host().unwrap();
    assert!(shown.filters.previous_import);
    shown.filters.previous_import = false;
    shown.filter();
    // Any batch: its result is never read.
    let photo = photo_named(&e, "a.RAF").id;
    let catalog = e.core.library.as_ref().unwrap().session.catalog();
    let plan = file_ops::plan(
        catalog,
        FileOp::RemoveFromCatalog {
            photos: vec![photo],
        },
    )?;
    let unread = ImportOutcome::Unread {
        batch: plan.batch().clone(),
        error: "disk I/O error".into(),
    };
    e.import_done(run, Ok(unread));
    let shown = e.core.library.as_ref().unwrap();
    assert!(!shown.filters.previous_import);
    assert!(let_go(&e));
    drop(release);
    Ok(())
}

/// The run under way.
fn import_run(e: &Editor) -> u64 {
    e.file_ops.import_run().expect("no import runs")
}

/// The photos of an import cut short are listed once recovery finishes it.
#[test]
fn photos_recovery_imports_are_listed() -> anyhow::Result<()> {
    let (_d, mut e, _, library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF"])?;
    if !copies_proven(&library) {
        return Ok(());
    }
    // The worker dies once the first photo is in, the second journalled.
    e.file_ops.import_hold = Some(Arc::new(|decided| assert_ne!(decided, 1, "cut short")));
    e.press_import();
    settle(&mut e);
    assert!(let_go(&e));
    let names = |e: &Editor| {
        let photos = e.core.library.as_ref().unwrap().session.photos();
        let mut names: Vec<_> = photos.iter().map(|p| p.filename.clone()).collect();
        names.sort();
        names
    };
    assert_eq!(names(&e), ["IMG_1.RAF", "a.RAF"]);
    let catalog = e.core.library.as_ref().unwrap().session.catalog();
    let location = catalog.location().clone();
    e.recover_files_later(location);
    let both = ["IMG_1.RAF", "IMG_2.RAF", "a.RAF"];
    assert!(
        frames_until(&mut e, |e| names(e) == both),
        "{:?}, {}",
        names(&e),
        e.core.messages.line()
    );
    Ok(())
}

/// Add mode adds selected photos in place with no destination folder required,
/// applies Creator/Copyright/Keywords, leaves originals where they are, and
/// shows Previous Import.
#[test]
fn add_mode_imports_selected_files_in_place_with_metadata_and_no_destination() -> anyhow::Result<()>
{
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let archive = d.path().join("archive");
    std::fs::create_dir_all(archive.join("nested"))?;
    let p1 = archive.join("IMG_1.RAF");
    let p2 = archive.join("IMG_2.RAF");
    let deep = archive.join("nested/DEEP.RAF");
    std::fs::write(&p1, b"raw one")?;
    std::fs::write(&p2, b"raw two")?;
    std::fs::write(&deep, b"deep raw")?;

    e.file_ops.import_reader = Some(dated_reader(&[]));
    e.file_ops.import_settings.mode = super::import::ImportMode::Add;
    e.file_ops.import_settings.subfolders = false;
    e.file_ops.import_settings.destination = None;
    e.request_import();
    e.import_source(&archive);
    frame(&mut e, Vec::new());
    settle(&mut e);

    assert_eq!(e.file_ops.import_mode(), super::import::ImportMode::Add);
    assert_eq!(
        e.file_ops.import_add_rows(),
        vec![
            ("IMG_1.RAF".into(), true, false, true),
            ("IMG_2.RAF".into(), true, false, true),
        ]
    );
    e.file_ops.import_check("IMG_2.RAF", false);
    {
        let settings = e.file_ops.import_settings_mut();
        settings.creator = "Ada".into();
        settings.copyright = "© Ada".into();
        settings.keywords = "Archive, Places > Lab".into();
    }
    frame(&mut e, Vec::new());
    settle(&mut e);
    let plan = e
        .file_ops
        .import_add_plan()
        .expect("add plan ready")
        .expect("add plan ok");
    assert!(plan.can_run());
    assert_eq!(plan.add_count(), 1);

    e.press_import();
    settle(&mut e);
    assert!(let_go(&e));
    let library = e.core.library.as_ref().unwrap();
    let mut names: Vec<_> = library
        .session
        .photos()
        .iter()
        .map(|p| p.filename.clone())
        .collect();
    names.sort();
    assert_eq!(names, ["IMG_1.RAF", "a.RAF"]);
    assert!(library.filters.previous_import);
    let added = library
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "IMG_1.RAF")
        .unwrap();
    assert_eq!(added.path, p1.canonicalize()?);
    let meta = library.session.catalog().descriptive(added.id)?;
    assert_eq!(
        meta.creator,
        Some(crate::metadata::Value::Set(vec!["Ada".into()]))
    );
    Ok(())
}

/// In Add mode, files already in the catalog at that exact path are marked
/// already_in_catalog and cannot be checked or re-added even when Don't Import
/// Suspected Duplicates is turned off.
#[test]
fn add_mode_marks_already_cataloged_files_unselectable_even_without_skip_duplicates()
-> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let photos_dir = d.path().join("photos");
    std::fs::write(photos_dir.join("new.RAF"), b"brand new")?;
    e.file_ops.import_reader = Some(dated_reader(&[]));
    e.file_ops.import_settings.mode = super::import::ImportMode::Add;
    e.file_ops.import_settings.skip_duplicates = false;
    e.request_import();
    e.import_source(&photos_dir);
    frame(&mut e, Vec::new());
    settle(&mut e);

    assert_eq!(
        e.file_ops.import_add_rows(),
        vec![
            ("a.RAF".into(), false, true, true),
            ("new.RAF".into(), true, false, true),
        ]
    );
    // Attempting to check the already-cataloged photo has no effect on importability.
    e.file_ops.import_check("a.RAF", true);
    frame(&mut e, Vec::new());
    settle(&mut e);
    let plan = e.file_ops.import_add_plan().expect("add plan").expect("ok");
    assert_eq!(plan.add_count(), 1);
    assert_eq!(
        plan.photos[0].source.file_name().unwrap().to_string_lossy(),
        "new.RAF"
    );
    Ok(())
}

/// Switching between Copy and Add preserves the user's checked files.
#[test]
fn switching_between_copy_and_add_preserves_checked_selection() -> anyhow::Result<()> {
    let (_d, mut e, _, _library) = open_dialog(&["IMG_1.RAF", "IMG_2.RAF", "IMG_3.RAF"])?;
    e.file_ops.import_check("IMG_2.RAF", false);
    assert_eq!(
        e.file_ops
            .import_rows()
            .into_iter()
            .map(|(n, c, _, _)| (n, c))
            .collect::<Vec<_>>(),
        vec![
            ("IMG_1.RAF".into(), true),
            ("IMG_2.RAF".into(), false),
            ("IMG_3.RAF".into(), true),
        ]
    );
    e.file_ops.import_settings_mut().mode = super::import::ImportMode::Add;
    frame(&mut e, Vec::new());
    settle(&mut e);
    assert_eq!(
        e.file_ops
            .import_add_rows()
            .into_iter()
            .map(|(n, c, _, _)| (n, c))
            .collect::<Vec<_>>(),
        vec![
            ("IMG_1.RAF".into(), true),
            ("IMG_2.RAF".into(), false),
            ("IMG_3.RAF".into(), true),
        ]
    );
    e.file_ops.import_settings_mut().mode = super::import::ImportMode::Copy;
    frame(&mut e, Vec::new());
    settle(&mut e);
    assert_eq!(
        e.file_ops
            .import_rows()
            .into_iter()
            .map(|(n, c, _, _)| (n, c))
            .collect::<Vec<_>>(),
        vec![
            ("IMG_1.RAF".into(), true),
            ("IMG_2.RAF".into(), false),
            ("IMG_3.RAF".into(), true),
        ]
    );
    Ok(())
}

/// Opening multiple uncataloged files across different folders routes into Add
/// mode with Include Subfolders off, never scans subfolders, reads only the
/// selected files on disk, and adds only those files in one Previous Import
/// batch.
#[test]
fn opening_multiple_files_across_folders_never_scans_subfolders_and_adds_only_selected()
-> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let f1 = d.path().join("shoot1");
    let f2 = d.path().join("shoot2");
    std::fs::create_dir_all(f1.join("sub1"))?;
    std::fs::create_dir_all(f2.join("sub2"))?;
    let s1 = f1.join("one.ARW");
    let s2 = f2.join("two.ARW");
    std::fs::write(&s1, b"selected 1")?;
    std::fs::write(f1.join("sib1.ARW"), b"sib 1")?;
    std::fs::write(f1.join("sub1/deep1.ARW"), b"deep 1")?;
    std::fs::write(&s2, b"selected 2")?;
    std::fs::write(f2.join("sib2.ARW"), b"sib 2")?;
    std::fs::write(f2.join("sub2/deep2.ARW"), b"deep 2")?;

    e.file_ops.import_reader = Some(dated_reader(&[]));
    e.open_paths(vec![s1, s2]);
    assert!(e.file_ops.import_open());
    assert_eq!(e.file_ops.import_mode(), super::import::ImportMode::Add);
    assert!(!e.file_ops.import_settings_mut().subfolders);
    frame(&mut e, Vec::new());
    settle(&mut e);

    // Top-level siblings are listed without reading their bytes (`has_source = false`);
    // nested subfolders are absent.
    assert_eq!(
        e.file_ops.import_add_rows(),
        vec![
            ("one.ARW".into(), true, false, true),
            ("sib1.ARW".into(), false, false, false),
            ("sib2.ARW".into(), false, false, false),
            ("two.ARW".into(), true, false, true),
        ]
    );
    e.press_import();
    settle(&mut e);
    assert!(let_go(&e));

    let library = e.core.library.as_ref().unwrap();
    let mut names: Vec<_> = library
        .session
        .photos()
        .iter()
        .map(|p| p.filename.clone())
        .collect();
    names.sort();
    assert_eq!(names, ["a.RAF", "one.ARW", "two.ARW"]);
    assert!(library.filters.previous_import);
    assert_eq!(library.shown().len(), 2);
    Ok(())
}

/// Cancellation and worker panic in Add mode both release busy/file state and
/// leave the catalog clean.
#[test]
fn add_mode_cancel_and_worker_panic_clear_busy_state() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let folder = d.path().join("more");
    std::fs::create_dir(&folder)?;
    let raw = folder.join("b.ARW");
    std::fs::write(&raw, b"raw b")?;

    e.file_ops.import_reader = Some(dated_reader(&[]));
    // Cancel before worker writes.
    e.file_ops.stop_first = true;
    e.open(raw.clone());
    frame(&mut e, Vec::new());
    settle(&mut e);
    e.press_import();
    settle(&mut e);
    assert!(let_go(&e));
    assert_eq!(
        e.core.library.as_ref().unwrap().session.photos().len(),
        1,
        "cancelled Add import wrote nothing"
    );
    assert!(
        e.core.messages.line().contains("stopped"),
        "{}",
        e.core.messages.line()
    );

    // Worker panic also clears busy state.
    e.file_ops.stop_first = false;
    e.file_ops.import_panics = true;
    e.open(raw);
    frame(&mut e, Vec::new());
    settle(&mut e);
    e.press_import();
    settle(&mut e);
    assert!(let_go(&e));
    assert_eq!(e.core.library.as_ref().unwrap().session.photos().len(), 1);
    Ok(())
}

/// Opening a single already-cataloged file through a symlink closes Import
/// Photos automatically after the off-UI-thread scan recognizes it and opens
/// the photo directly in Develop.
#[cfg(unix)]
#[test]
fn opening_single_already_cataloged_file_via_symlink_opens_directly_in_develop()
-> anyhow::Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    let alias_dir = d.path().join("alias");
    std::os::unix::fs::symlink(d.path().join("photos"), &alias_dir)?;
    let symlinked = alias_dir.join("a.RAF");
    e.file_ops.import_reader = Some(dated_reader(&[]));
    e.open(symlinked);
    frame(&mut e, Vec::new());
    settle(&mut e);
    assert!(!e.file_ops.import_open());
    assert_eq!(e.core.document.catalog_photo, Some(ids[0]));
    assert!(e.core.module == crate::app::Module::Develop);
    Ok(())
}

/// Direct file symlinks (not only directory symlinks) resolve cleanly: an
/// already-cataloged target opens directly in Develop, and an uncataloged
/// target opens Import Photos in Add mode readable and ready to import.
#[cfg(unix)]
#[test]
fn opening_direct_file_symlink_opens_cataloged_and_adds_uncataloged() -> anyhow::Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    let links = d.path().join("links");
    std::fs::create_dir(&links)?;
    let link_known = links.join("alias_a.RAF");
    std::os::unix::fs::symlink(d.path().join("photos/a.RAF"), &link_known)?;

    e.file_ops.import_reader = Some(dated_reader(&[]));
    e.open(link_known);
    frame(&mut e, Vec::new());
    settle(&mut e);
    assert!(!e.file_ops.import_open());
    assert_eq!(e.core.document.catalog_photo, Some(ids[0]));
    assert!(e.core.module == crate::app::Module::Develop);

    // Direct file symlink to an uncataloged file opens Import Photos with the
    // target file readable and checked (not failing as "not a plain file").
    let uncat_dir = d.path().join("uncat");
    std::fs::create_dir(&uncat_dir)?;
    let target = uncat_dir.join("new.ARW");
    std::fs::write(&target, b"uncataloged raw")?;
    let link_new = links.join("alias_new.ARW");
    std::os::unix::fs::symlink(&target, &link_new)?;

    e.open(link_new);
    frame(&mut e, Vec::new());
    settle(&mut e);
    assert!(e.file_ops.import_open());
    assert!(e.file_ops.import_unreadable().is_empty());
    assert_eq!(
        e.file_ops.import_add_rows(),
        vec![("new.ARW".into(), true, false, true)]
    );
    e.press_import();
    settle(&mut e);
    assert!(let_go(&e));
    assert_eq!(e.core.library.as_ref().unwrap().session.photos().len(), 2);
    Ok(())
}

/// Switching Add -> Copy while a `selected_only` scan is still reading (before
/// rows have arrived) triggers a full rescan and preserves the checked file
/// without wedging Copy mode on unscanned `Found::Listed` siblings.
#[test]
fn switching_add_to_copy_mid_scan_rescans_and_preserves_selection() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let folder = d.path().join("shoot");
    let dest = d.path().join("dest");
    std::fs::create_dir_all(&folder)?;
    std::fs::create_dir_all(&dest)?;
    let sel = folder.join("one.ARW");
    std::fs::write(&sel, b"one")?;
    std::fs::write(folder.join("two.ARW"), b"two")?;

    // Hold the initial `selected_only` read on a bounded barrier so the scan
    // is deterministically still in flight (`Scan::Reading`) when we click Copy.
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = Arc::new(Mutex::new(wait));
    let gate = std::sync::atomic::AtomicBool::new(true);
    e.file_ops.import_reader = Some(Arc::new(move |path: &Path| {
        if gate.swap(false, std::sync::atomic::Ordering::SeqCst) {
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(10));
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let minute = name.bytes().map(u32::from).sum::<u32>() % 60;
        Ok(NameFields {
            captured: Some(format!("2026-04-24T10:{minute:02}:00.000")),
            ..Default::default()
        })
    }));
    e.file_ops.import_settings.destination = Some(dest);
    e.open(sel);
    assert!(e.file_ops.import_open());
    assert_eq!(e.file_ops.import_mode(), super::import::ImportMode::Add);
    // Click the actual "Copy" segmented button while the scan is still reading
    // (and `rows` is still empty).
    let ctx = e.context.clone();
    ctx.enable_accesskit();
    let mut copy_pos = None;
    for _ in 0..4 {
        let mut out = ctx.run_ui(
            eframe::egui::RawInput {
                screen_rect: Some(eframe::egui::Rect::from_min_size(
                    eframe::egui::Pos2::ZERO,
                    eframe::egui::vec2(1200., 820.),
                )),
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        out.textures_delta.clear();
        if let Some(update) = out.platform_output.accesskit_update {
            for (_, node) in update.nodes {
                if node.label() == Some("Copy")
                    && let Some(bounds) = node.bounds()
                {
                    copy_pos = Some(eframe::egui::pos2(
                        ((bounds.x0 + bounds.x1) * 0.5) as f32,
                        ((bounds.y0 + bounds.y1) * 0.5) as f32,
                    ));
                }
            }
        }
        if copy_pos.is_some() {
            break;
        }
    }
    assert!(
        e.file_ops.import_scanning(),
        "initial selected_only scan must still be in flight before clicking Copy"
    );
    assert!(
        e.file_ops.import_add_rows().is_empty(),
        "rows must still be empty when clicking Copy mid-scan"
    );
    let pos = copy_pos.expect("Copy button in header");
    let click = vec![
        eframe::egui::Event::PointerMoved(pos),
        eframe::egui::Event::PointerButton {
            pos,
            button: eframe::egui::PointerButton::Primary,
            pressed: true,
            modifiers: eframe::egui::Modifiers::NONE,
        },
        eframe::egui::Event::PointerButton {
            pos,
            button: eframe::egui::PointerButton::Primary,
            pressed: false,
            modifiers: eframe::egui::Modifiers::NONE,
        },
    ];
    frame(&mut e, click);
    let _ = release.send(());
    assert_eq!(e.file_ops.import_mode(), super::import::ImportMode::Copy);
    settle(&mut e);
    // Every row has full source metadata (`has_source == true`), Copy mode is
    // not wedged, and only the originally selected file remains checked.
    assert_eq!(
        e.file_ops.import_add_rows(),
        vec![
            ("one.ARW".into(), true, false, true),
            ("two.ARW".into(), false, false, true),
        ]
    );
    assert!(e.file_ops.import_request().is_some());
    Ok(())
}

/// Adding multiple uncataloged files while in Develop navigates to Library
/// Grid -> Previous Import once the import completes.
#[test]
fn multi_file_add_from_develop_navigates_to_library_grid_previous_import() -> anyhow::Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    e.develop_catalog_photo(ids[0]);
    assert!(e.core.module == crate::app::Module::Develop);

    let folder = d.path().join("more");
    std::fs::create_dir(&folder)?;
    let f1 = folder.join("b.ARW");
    let f2 = folder.join("c.ARW");
    std::fs::write(&f1, b"raw b")?;
    std::fs::write(&f2, b"raw c")?;

    e.file_ops.import_reader = Some(dated_reader(&[]));
    e.open_paths(vec![f1, f2]);
    frame(&mut e, Vec::new());
    settle(&mut e);
    e.press_import();
    settle(&mut e);
    assert!(let_go(&e));
    assert!(
        e.core.module == crate::app::Module::Library,
        "multi-file Add must navigate from Develop to Library Grid"
    );
    let lib = e.core.library.as_ref().unwrap();
    assert_eq!(lib.view(), rawmakase_app::app::library::core::View::Grid);
    assert_eq!(lib.session.photos().len(), 3);
    assert_eq!(lib.shown_count(), 2);
    Ok(())
}

/// In Copy mode with "Don't Import Suspected Duplicates" turned off, files
/// already in the catalog remain checked (only Add mode disables them).
#[test]
fn copy_mode_keeps_in_catalog_rows_checked_when_skip_duplicates_is_off() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let dest = d.path().join("dest");
    std::fs::create_dir(&dest)?;
    e.file_ops.import_reader = Some(dated_reader(&[]));
    e.file_ops.import_settings.mode = super::import::ImportMode::Copy;
    e.file_ops.import_settings.source = Some(d.path().join("photos"));
    e.file_ops.import_settings.destination = Some(dest);
    e.file_ops.import_settings.skip_duplicates = false;
    e.request_import();
    frame(&mut e, Vec::new());
    settle(&mut e);
    assert_eq!(
        e.file_ops.import_add_rows(),
        vec![("a.RAF".into(), true, true, true)]
    );
    Ok(())
}

/// Dropping a folder alongside a single photo file warns instead of silently
/// discarding the folder, opens Import Photos in Add mode for the photo, and
/// does not auto-jump to Develop.
#[test]
fn mixed_drop_warns_and_does_not_open_single_in_develop() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let other_dir = d.path().join("other_folder");
    let photo_dir = d.path().join("single_dir");
    std::fs::create_dir_all(&other_dir)?;
    std::fs::create_dir_all(&photo_dir)?;
    let raw = photo_dir.join("b.ARW");
    std::fs::write(&raw, b"raw b")?;

    e.file_ops.import_reader = Some(dated_reader(&[]));
    e.open_paths(vec![other_dir, raw]);
    assert!(e.file_ops.import_open());
    assert!(
        e.core.messages.line().contains("drop folders separately"),
        "{}",
        e.core.messages.line()
    );
    frame(&mut e, Vec::new());
    settle(&mut e);
    e.press_import();
    settle(&mut e);
    assert!(let_go(&e));
    assert!(
        e.core.module == crate::app::Module::Library,
        "mixed drop should stay in Library Previous Import rather than auto-jumping to Develop"
    );
    Ok(())
}

/// Rescanning after opening a single uncataloged file in a folder that also
/// contains an already-cataloged sibling must never close Import Photos or
/// jump to Develop on that unrelated cataloged sibling.
#[test]
fn rescan_after_single_file_open_never_jumps_to_unrelated_cataloged_sibling() -> anyhow::Result<()>
{
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let photos = d.path().join("photos");
    let uncat = photos.join("b.RAF");
    std::fs::write(&uncat, b"uncataloged sibling")?;
    let dest = d.path().join("dest");
    std::fs::create_dir(&dest)?;

    e.file_ops.import_reader = Some(dated_reader(&[]));
    e.file_ops.import_settings.destination = Some(dest);
    e.open(uncat);
    frame(&mut e, Vec::new());
    settle(&mut e);
    assert!(e.file_ops.import_open());

    // Click "Include Subfolders" on and back off via AccessKit so two rescans
    // run with `selected_only = None` and `preserve_checked = None` while
    // `a.RAF` (already in catalog) is the first row.
    let ctx = e.context.clone();
    ctx.enable_accesskit();
    for _ in 0..2 {
        let mut sub_pos = None;
        for _ in 0..4 {
            let mut out = ctx.run_ui(
                eframe::egui::RawInput {
                    screen_rect: Some(eframe::egui::Rect::from_min_size(
                        eframe::egui::Pos2::ZERO,
                        eframe::egui::vec2(1200., 820.),
                    )),
                    ..Default::default()
                },
                |ui| e.draw(ui),
            );
            out.textures_delta.clear();
            if let Some(update) = out.platform_output.accesskit_update {
                for (_, node) in update.nodes {
                    if node.label() == Some("Include Subfolders")
                        && let Some(bounds) = node.bounds()
                    {
                        sub_pos = Some(eframe::egui::pos2(
                            ((bounds.x0 + bounds.x1) * 0.5) as f32,
                            ((bounds.y0 + bounds.y1) * 0.5) as f32,
                        ));
                    }
                }
            }
            if sub_pos.is_some() {
                break;
            }
        }
        let pos = sub_pos.expect("Include Subfolders checkbox");
        frame(
            &mut e,
            vec![
                eframe::egui::Event::PointerMoved(pos),
                eframe::egui::Event::PointerButton {
                    pos,
                    button: eframe::egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: eframe::egui::Modifiers::NONE,
                },
                eframe::egui::Event::PointerButton {
                    pos,
                    button: eframe::egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: eframe::egui::Modifiers::NONE,
                },
            ],
        );
        settle(&mut e);
        assert!(
            e.file_ops.import_open(),
            "rescan must not close Import Photos"
        );
        assert!(
            e.core.module == crate::app::Module::Library,
            "rescan must not jump to Develop on unrelated cataloged sibling a.RAF"
        );
    }
    Ok(())
}

/// Opening multiple files from the same folder under different spellings
/// (`dir/a.ARW` and `dir/./b.ARW`, or via a symlinked directory alias) must
/// deduplicate the walked folder and produce no duplicate rows or skip warnings.
#[test]
fn opening_same_folder_under_different_spellings_produces_no_duplicate_rows() -> anyhow::Result<()>
{
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let shoot = d.path().join("shoot");
    std::fs::create_dir(&shoot)?;
    let one = shoot.join("one.ARW");
    let two = shoot.join(".").join("two.ARW");
    std::fs::write(&one, b"one")?;
    std::fs::write(shoot.join("two.ARW"), b"two")?;

    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut paths = vec![one, two];
    #[cfg(unix)]
    {
        let alias = d.path().join("shoot_alias");
        std::os::unix::fs::symlink(&shoot, &alias)?;
        std::fs::write(shoot.join("three.ARW"), b"three")?;
        paths.push(alias.join("three.ARW"));
    }

    e.file_ops.import_reader = Some(dated_reader(&[]));
    e.open_paths(paths);
    frame(&mut e, Vec::new());
    settle(&mut e);
    let rows = e.file_ops.import_add_rows();
    let names: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
    #[cfg(unix)]
    assert_eq!(names, vec!["one.ARW", "three.ARW", "two.ARW"]);
    #[cfg(not(unix))]
    assert_eq!(names, vec!["one.ARW", "two.ARW"]);
    e.press_import();
    settle(&mut e);
    assert!(let_go(&e));
    assert!(
        !e.core.messages.line().contains("not added"),
        "unexpected skip warning: {}",
        e.core.messages.line()
    );
    Ok(())
}

/// Dropping a directory whose name happens to end in a photo extension
/// (for example `trip.dng`) is detected off the UI thread and routed through
/// Add Photo Folder like any other folder drop.
#[test]
fn dropping_folder_with_photo_extension_adds_folder_to_library() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let folder = d.path().join("trip.dng");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("inside.ARW"), b"raw inside")?;

    e.file_ops.import_reader = Some(dated_reader(&[]));
    e.dropped(vec![folder]);
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        let ctx = e.context.clone();
        e.events(&ctx);
        frame(&mut e, Vec::new());
        if !e.file_ops.import_open()
            && !e.core.activity.is_busy()
            && e.core.library.as_ref().unwrap().session.photos().len() == 2
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!e.file_ops.import_open());
    assert_eq!(e.core.library.as_ref().unwrap().session.photos().len(), 2);
    Ok(())
}

/// Checking a top-level sibling that was initially listed via `read_dir` reads
/// its capture time on a worker before Add duplicate planning, so a distinct
/// photo sharing filename + byte size with an existing catalog photo (but a
/// different capture time) is not falsely blocked as a `NameAndSize` duplicate.
#[test]
fn checking_listed_sibling_reads_capture_time_before_duplicate_check() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    // Add `IMG.ARW` with capture time T1 and exact byte length 16 to the catalog.
    let existing_dir = d.path().join("existing");
    std::fs::create_dir(&existing_dir)?;
    let existing_file = existing_dir.join("IMG.ARW");
    std::fs::write(&existing_file, b"0123456789abcdef")?;
    let loc = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    {
        let mut cat = crate::catalog_environment::catalogs().open(&loc)?;
        let req = crate::catalog::AddImportRequest {
            files: vec![crate::catalog::AddImportFile {
                path: existing_file,
                captured: Some("2026-01-01T10:00:00.000".into()),
                size: Some(16),
                identity: None,
                paired_sidecars: Vec::new(),
            }],
            root_folder: Some(existing_dir),
            choices: Vec::new(),
            defaults: Default::default(),
            apply: Default::default(),
            skip_duplicates: true,
        };
        cat.execute_add_import(&req, rawmakase_cancel::Cancel::NEVER)?;
    }

    // Create a second folder with `first.ARW` and sibling `IMG.ARW` of the same
    // byte length (16) but a *different* capture time T2.
    let shoot = d.path().join("shoot");
    std::fs::create_dir(&shoot)?;
    let first = shoot.join("first.ARW");
    let sib = shoot.join("IMG.ARW");
    std::fs::write(&first, b"first raw bytes!")?;
    std::fs::write(&sib, b"fedcba9876543210")?;

    e.file_ops.import_reader = Some(Arc::new(|path: &Path| {
        let captured = if path.ends_with("IMG.ARW") {
            Some("2026-06-15T18:30:00.000".into())
        } else {
            Some("2026-06-15T18:00:00.000".into())
        };
        Ok(NameFields {
            captured,
            ..Default::default()
        })
    }));
    e.open(first);
    frame(&mut e, Vec::new());
    settle(&mut e);
    // Sibling starts unread (`has_source == false`).
    assert_eq!(
        e.file_ops.import_add_rows(),
        vec![
            ("IMG.ARW".into(), false, false, false),
            ("first.ARW".into(), true, false, true),
        ]
    );
    // Checking the sibling reads its capture time T2 on a worker before
    // planning, so T2 != T1 and both photos plan cleanly with `will_add: true`.
    e.file_ops.import_check("IMG.ARW", true);
    frame(&mut e, Vec::new());
    settle(&mut e);
    let plan = e.file_ops.import_add_plan().expect("add plan").expect("ok");
    assert_eq!(
        plan.add_count(),
        2,
        "distinct capture time must not be blocked: {plan:?}"
    );
    Ok(())
}

/// Unchecking an earlier matching file invalidates selection-dependent
/// `Duplicate::InImport` on the remaining file so it becomes importable again.
#[test]
fn unchecking_earlier_in_import_duplicate_restores_remaining_photo() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let f1 = d.path().join("f1");
    let f2 = d.path().join("f2");
    std::fs::create_dir_all(&f1)?;
    std::fs::create_dir_all(&f2)?;
    let p1 = f1.join("same.ARW");
    let p2 = f2.join("same.ARW");
    std::fs::write(&p1, b"identical-123456")?;
    std::fs::write(&p2, b"identical-123456")?;

    // Both files report the same capture time + filename + size.
    e.file_ops.import_reader = Some(Arc::new(|_| {
        Ok(NameFields {
            captured: Some("2026-05-01T12:00:00.000".into()),
            ..Default::default()
        })
    }));
    e.open_paths(vec![p1.clone(), p2.clone()]);
    frame(&mut e, Vec::new());
    settle(&mut e);
    let plan_both = e.file_ops.import_add_plan().expect("plan").expect("ok");
    assert_eq!(plan_both.add_count(), 1);
    assert_eq!(
        plan_both.photos[1].duplicate,
        Some(crate::catalog::file_ops::Duplicate::InImport)
    );

    // Unchecking the first copy restores eligibility for the second copy.
    e.file_ops.import_check_path(&p1, false);
    frame(&mut e, Vec::new());
    settle(&mut e);
    let plan_second = e.file_ops.import_add_plan().expect("plan").expect("ok");
    assert_eq!(plan_second.add_count(), 1);
    assert_eq!(plan_second.photos[0].source, p2);
    assert!(plan_second.photos[0].will_add);
    Ok(())
}

/// A panic while reading a newly checked `Found::Listed` sibling's metadata
/// clears busy/reading state, unchecks the failed sibling, records it as
/// unreadable, and leaves the remaining checked photos importable.
#[test]
fn panic_while_reading_checked_listed_sibling_clears_busy_state() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let shoot = d.path().join("shoot");
    std::fs::create_dir(&shoot)?;
    let good = shoot.join("good.ARW");
    let bad = shoot.join("boom.ARW");
    std::fs::write(&good, b"good raw")?;
    std::fs::write(&bad, b"bad raw")?;

    e.file_ops.import_reader = Some(Arc::new(|path: &Path| {
        if path.ends_with("boom.ARW") {
            panic!("simulated reader panic on listed sibling");
        }
        Ok(NameFields {
            captured: Some("2026-05-01T12:00:00.000".into()),
            ..Default::default()
        })
    }));
    e.open(good);
    frame(&mut e, Vec::new());
    settle(&mut e);

    // Checking `boom.ARW` triggers `scan::read_listed`, which panics on the worker.
    e.file_ops.import_check("boom.ARW", true);
    frame(&mut e, Vec::new());
    settle(&mut e);

    assert!(
        !e.file_ops.import_scanning(),
        "panic in read_listed must clear scanning/reading state"
    );
    assert!(
        e.file_ops
            .import_unreadable()
            .iter()
            .any(|(p, _)| p == &bad),
        "panicked sibling must be reported unreadable"
    );
    let plan = e
        .file_ops
        .import_add_plan()
        .expect("Add plan must still run for the remaining good photo")
        .expect("ok");
    assert_eq!(plan.add_count(), 1);
    Ok(())
}

/// Retrying a previously unreadable `Found::Listed` sibling after the error
/// clears removes the stale entry from `unreadable`.
#[test]
fn retrying_unreadable_listed_sibling_clears_previous_error() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let shoot = d.path().join("shoot");
    std::fs::create_dir(&shoot)?;
    let good = shoot.join("good.ARW");
    let flaky = shoot.join("flaky.ARW");
    std::fs::write(&good, b"good raw")?;
    std::fs::write(&flaky, b"flaky raw")?;

    let fail_once = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let flag = Arc::clone(&fail_once);
    e.file_ops.import_reader = Some(Arc::new(move |path: &Path| {
        if path.ends_with("flaky.ARW") && flag.swap(false, std::sync::atomic::Ordering::SeqCst) {
            return Err("transient read error".into());
        }
        Ok(NameFields {
            captured: Some("2026-05-01T12:00:00.000".into()),
            ..Default::default()
        })
    }));
    e.open(good);
    frame(&mut e, Vec::new());
    settle(&mut e);

    // First check fails and reports `flaky.ARW` as unreadable.
    e.file_ops.import_check("flaky.ARW", true);
    frame(&mut e, Vec::new());
    settle(&mut e);
    assert!(
        e.file_ops
            .import_unreadable()
            .iter()
            .any(|(p, _)| p == &flaky),
        "initial failure should list flaky.ARW as unreadable"
    );

    // Second check succeeds and clears the stale unreadable entry.
    e.file_ops.import_check("flaky.ARW", true);
    frame(&mut e, Vec::new());
    settle(&mut e);
    assert!(
        !e.file_ops
            .import_unreadable()
            .iter()
            .any(|(p, _)| p == &flaky),
        "successful retry must clear the previous unreadable entry"
    );
    let plan = e
        .file_ops
        .import_add_plan()
        .expect("Add plan ready")
        .expect("ok");
    assert_eq!(plan.add_count(), 2);
    Ok(())
}

/// Opening uncataloged file A, unchecking A, and importing sibling B alone
/// must navigate to Library Grid -> Previous Import rather than opening B in
/// Develop.
#[test]
fn importing_different_sibling_after_single_file_open_stays_in_library() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let shoot = d.path().join("shoot");
    std::fs::create_dir(&shoot)?;
    let a = shoot.join("opened_a.ARW");
    let b = shoot.join("sibling_b.ARW");
    std::fs::write(&a, b"raw a")?;
    std::fs::write(&b, b"raw b")?;

    e.file_ops.import_reader = Some(Arc::new(|_| Ok(NameFields::default())));
    e.open(a);
    frame(&mut e, Vec::new());
    settle(&mut e);

    // Uncheck A and check sibling B instead.
    e.file_ops.import_check("opened_a.ARW", false);
    e.file_ops.import_check("sibling_b.ARW", true);
    frame(&mut e, Vec::new());
    settle(&mut e);

    e.press_import();
    settle(&mut e);

    assert_eq!(
        e.core.module,
        crate::app::Module::Library,
        "importing a different sibling must stay in Library Grid, not open Develop"
    );
    let photos = e.core.library.as_ref().unwrap().session.photos();
    assert!(photos.iter().any(|p| p.filename == "sibling_b.ARW"));
    assert!(!photos.iter().any(|p| p.filename == "opened_a.ARW"));
    Ok(())
}

/// Opening a `.rawmakase` catalog together with photo paths while a foreground
/// dialog is already active must refuse cleanly without deferring the photos
/// onto a later unrelated catalog open.
#[test]
fn open_paths_with_catalog_while_busy_does_not_defer_photos() -> anyhow::Result<()> {
    let (d, mut e, _) = editor_with_catalog(&["a.RAF"])?;
    let other_catalog = d.path().join("other.rawmakase");
    crate::catalog::Catalog::create(&other_catalog)?;
    let photo = d.path().join("outside.ARW");
    std::fs::write(&photo, b"raw")?;

    assert!(e.core.activity.begin_dialog());
    e.open_paths(vec![other_catalog, photo]);
    e.core.activity.finish_dialog();

    assert!(
        !e.waiting.photo_waits(),
        "refused catalog open must not queue companion photo paths for a later catalog"
    );
    Ok(())
}

/// On case-sensitive volumes, opening an unrelated lowercase sibling `a.jpg`
/// beside cataloged `a.RAF` + paired `a.JPG` must NOT jump to Develop on
/// `a.RAF`, while opening paired `a.JPG` through a symlinked directory DOES
/// jump to Develop on `a.RAF`.
#[cfg(unix)]
#[test]
fn paired_jpeg_open_distinguishes_case_only_sibling_and_follows_symlink() -> anyhow::Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF", "a.JPG"])?;
    let photos = d.path().join("photos");
    let raw_id = ids[0];
    let paired_upper = photos.join("a.JPG");
    let distinct_lower = photos.join("a.jpg");
    std::fs::write(&distinct_lower, b"distinct lowercase jpeg")?;
    let is_case_sensitive =
        rawmakase_fs::entry(&paired_upper)?.id != rawmakase_fs::entry(&distinct_lower)?.id;

    if is_case_sensitive {
        e.file_ops.import_reader = Some(Arc::new(|_| Ok(NameFields::default())));
        e.open(distinct_lower);
        frame(&mut e, Vec::new());
        settle(&mut e);
        assert!(
            e.file_ops.import_open(),
            "distinct lowercase a.jpg must open Import Photos, not jump to a.RAF"
        );
        assert_eq!(e.core.module, crate::app::Module::Library);
        // Add plan reports a sidecar-name conflict rather than falsely marking
        // `a.jpg` as `already_in_catalog` or fabricating `PhotoId(0)`.
        let add_plan = e
            .file_ops
            .import_add_plan()
            .expect("Add plan ready")
            .expect("ok");
        assert_eq!(add_plan.photos.len(), 1);
        assert!(!add_plan.photos[0].will_add);
        assert!(!add_plan.photos[0].already_in_catalog);
        assert!(
            add_plan.photos[0]
                .skipped
                .as_deref()
                .is_some_and(|s| s.contains("sidecar")),
            "{:?}",
            add_plan.photos[0]
        );
        let rows = e.file_ops.import_add_rows();
        let lower_row = rows.iter().find(|r| r.0 == "a.jpg").expect("a.jpg row");
        assert!(lower_row.1, "row stays checked for switching to Copy mode");
        assert!(!lower_row.2, "row must not be marked already_in_catalog");
        e.file_ops.state = super::State::Idle;
    }

    let link_dir = d.path().join("photos_link");
    std::os::unix::fs::symlink(&photos, &link_dir)?;
    e.file_ops.import_reader = Some(Arc::new(|_| Ok(NameFields::default())));
    e.open(link_dir.join("a.JPG"));
    frame(&mut e, Vec::new());
    settle(&mut e);
    assert!(
        !e.file_ops.import_open(),
        "opening paired a.JPG via symlink must close Import Photos and open Develop"
    );
    assert_eq!(e.core.module, crate::app::Module::Develop);
    assert_eq!(e.core.document.catalog_photo, Some(raw_id));
    Ok(())
}

/// A mixed Add import that attaches a newly arrived JPEG onto an existing
/// catalog RAW master AND adds another new photo must refresh the existing
/// master in the session so its `sidecars` are immediately up to date.
#[test]
fn mixed_add_import_refreshes_existing_master_sidecars() -> anyhow::Result<()> {
    let (d, mut e, ids) = editor_with_catalog(&["a.RAF"])?;
    let photos = d.path().join("photos");
    let raw_id = ids[0];
    let paired_jpg = photos.join("a.JPG");
    let new_raw = photos.join("b.RAF");
    std::fs::write(&paired_jpg, b"newly arrived paired jpeg")?;
    std::fs::write(&new_raw, b"brand new raw")?;

    e.file_ops.import_reader = Some(Arc::new(|_| Ok(NameFields::default())));
    e.open_paths(vec![paired_jpg, new_raw]);
    frame(&mut e, Vec::new());
    settle(&mut e);
    assert!(e.file_ops.import_open());
    e.press_import();
    settle(&mut e);

    let session_photos = e.core.library.as_ref().unwrap().session.photos();
    let a = session_photos.iter().find(|p| p.id == raw_id).unwrap();
    assert_eq!(
        a.sidecars,
        ["JPG"],
        "existing master must refresh sidecars even when the Add run also added new photos"
    );
    assert!(
        session_photos.iter().any(|p| p.filename == "b.RAF"),
        "new photo b.RAF must also be in the session"
    );
    Ok(())
}
