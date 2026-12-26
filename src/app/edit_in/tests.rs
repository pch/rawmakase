//! Edit In's settings, its TIFFs' way into the catalog and to their program
//! (with a stub in place of starting it), and following a file saved again.
use super::*;
use crate::app::testing::editor_with_catalog;
use crate::export::batch::Outcome;
use std::time::{Duration, Instant};

#[test]
fn the_settings_name_a_16_bit_tiff_beside_the_original() {
    let settings = settings(OutputSpace::ProPhoto);
    let source = Path::new("/photos/DSC_3150.ARW");
    let (name, notes) = settings.file_name_for(source, &crate::export_settings::NameContext::ONE);
    assert_eq!(name, "DSC_3150-Edit.tif");
    assert!(notes.is_empty());
    assert_eq!(
        settings.base_folder(source, &Default::default()).as_deref(),
        Some(Path::new("/photos"))
    );
    assert_eq!(settings.format, Format::Tiff);
    assert_eq!(settings.color_space, OutputSpace::ProPhoto);
    assert!(!settings.resize && !settings.watermark && settings.hdr.is_none());
    // The edit is in the pixels: its settings would be applied again.
    assert!(!settings.develop);
    settings.check_output().unwrap();
    for space in [OutputSpace::AdobeRgb, OutputSpace::Srgb] {
        assert_eq!(super::settings(space).color_space, space);
    }
}

#[test]
fn the_color_space_reads_from_the_session_and_defaults_to_prophoto() {
    assert_eq!(EditIn::new(Vec::new(), None).space, OutputSpace::ProPhoto);
    assert_eq!(
        EditIn::new(Vec::new(), Some("adobe-rgb")).space,
        OutputSpace::AdobeRgb
    );
    assert_eq!(
        EditIn::new(Vec::new(), Some("a later space")).space,
        OutputSpace::ProPhoto
    );
}

#[test]
fn a_save_is_taken_up_once_it_has_settled_and_a_missing_file_dropped() -> anyhow::Result<()> {
    use crate::storage::Stamp;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a-Edit.tif");
    std::fs::write(&file, b"rendered")?;
    let baseline = Stamp::read(&file)?;
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    assert_eq!(look(&file, baseline, None, at(0)), Look::Same);
    std::fs::write(&file, b"saved again by the editor")?;
    let stamp = Stamp::read(&file)?;
    // Seen: not taken up until it has stayed as it is for SETTLE.
    assert_eq!(look(&file, baseline, None, at(0)), Look::Changing(stamp));
    let seen = Some((stamp, at(0)));
    assert_eq!(look(&file, baseline, seen, at(250)), Look::Changing(stamp));
    assert_eq!(
        look(&file, baseline, seen, at(300)),
        Look::Settled(Identity::read(&file)?)
    );
    // Still being written since it was seen: not settled.
    std::fs::write(&file, b"saved again by the editor, more")?;
    let more = Stamp::read(&file)?;
    assert_eq!(look(&file, baseline, seen, at(600)), Look::Changing(more));
    std::fs::remove_file(&file)?;
    assert_eq!(look(&file, baseline, seen, at(900)), Look::Gone);
    Ok(())
}

/// Announces a change to every file sent out, as the system's events do,
/// and looks at them until each change, if any, has been taken up, as the
/// passes do in front or behind: a look on its worker, then again once
/// SETTLE has passed (made to pass here).
fn follow(e: &mut Editor) {
    let paths = e.edit_in.sent.iter().map(|s| s.path.clone()).collect();
    e.sent_changed(paths);
    looks(e);
}

/// Looks at the files with a change announced, a few rounds, time made to
/// pass between them.
fn looks(e: &mut Editor) {
    let ctx = e.context.clone();
    let deadline = Instant::now() + Duration::from_secs(10);
    for _ in 0..4 {
        if e.edit_in.due.is_some() {
            e.edit_in.due = Some(Instant::now());
        }
        e.watch_sent(&ctx);
        while e.edit_in.looking && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
            e.events(&ctx);
        }
        for sent in &mut e.edit_in.sent {
            if let Some((_, since)) = &mut sent.seen {
                *since -= SETTLE;
            }
        }
    }
}

/// A change that can't be taken up yet (the catalog busy) stays pending,
/// the file's version as it was, and is taken up at a later look.
#[test]
fn a_save_that_cant_be_followed_yet_is_tried_again() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG"])?;
    e.edit_in.launched = Some(Vec::new());
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[0]));
    let was = e.edit_in.sent[0].identity.clone();
    std::fs::write(&path, b"saved again by the editor")?;
    assert!(e.core.activity.begin_folder_change());
    follow(&mut e);
    assert_eq!(e.edit_in.sent[0].identity, was, "still the version before");
    assert!(e.edit_in.sent[0].seen.is_some(), "still pending");
    e.core.activity.finish_dialog();
    follow(&mut e);
    assert_eq!(e.edit_in.sent[0].identity, Identity::read(&path)?);
    assert!(e.edit_in.sent[0].seen.is_none());
    Ok(())
}

/// A file sent from a catalog stops being followed once another is open, and
/// a save is not taken up for a photo that is no longer that file.
#[test]
fn a_save_is_followed_only_for_its_catalog_and_photo() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG", "IMG_2.JPG"])?;
    e.edit_in.launched = Some(Vec::new());
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    // Sent as the other photo, whose file this isn't: not followed.
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[1]));
    std::fs::write(&path, b"a file put there by someone else")?;
    follow(&mut e);
    assert!(e.edit_in.sent.is_empty(), "not followed");
    // Sent as its own photo, then another catalog open: no longer followed.
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[0]));
    assert_eq!(e.edit_in.sent.len(), 1);
    let (_other, other, _) = editor_with_catalog(&["IMG_9.JPG"])?;
    e.core.library = other.core.library;
    let ctx = e.context.clone();
    e.watch_sent(&ctx);
    assert!(e.edit_in.sent.is_empty());
    Ok(())
}

/// Delivers events, as frames do, until the TIFFs waiting are added.
fn settle(e: &mut Editor) {
    let ctx = e.context.clone();
    let deadline = Instant::now() + Duration::from_secs(10);
    while (e.edit_in.adding.is_some() || !e.edit_in.waiting.is_empty()) && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(5));
        e.events(&ctx);
        e.add_edits();
    }
    assert!(e.edit_in.adding.is_none() && e.edit_in.waiting.is_empty());
    assert!(!e.core.activity.is_busy());
}

#[test]
fn a_tiff_is_added_stacked_on_its_original_and_opened_then_followed() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.CR3"])?;
    e.edit_in.launched = Some(Vec::new());
    let editor = dir.path().join("Editor.app");
    // Beside its original, as the catalog spells the original's path.
    let tiff = dir.path().canonicalize()?.join("photos/IMG_1-Edit.tif");
    std::fs::write(&tiff, b"rendered")?;
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.edit_in_rendered(
        Sending {
            editor: editor.clone(),
            catalog: Some(catalog),
            collection: None,
            originals: vec![Some((
                ids[0],
                e.core
                    .library
                    .as_ref()
                    .unwrap()
                    .photo(ids[0])
                    .unwrap()
                    .path
                    .clone(),
            ))],
        },
        &[Outcome::Exported {
            path: tiff.clone(),
            notes: Vec::new(),
            size: (0, 0),
        }],
    );
    assert_eq!(
        e.closing_waits_for().as_deref(),
        Some(crate::app::work::FOLDER_CHANGE)
    );
    settle(&mut e);
    let photo = e
        .catalog_photo_at(&tiff)
        .unwrap_or_else(|| panic!("the TIFF is in the Library: {}", e.core.messages.line()));
    let library = e.core.library.as_ref().unwrap();
    let stack = library.photo(photo).unwrap().stack.expect("stacked");
    assert!(stack.is_top());
    assert_eq!(stack.count, 2);
    assert_eq!(
        library.photo(ids[0]).unwrap().stack.map(|s| s.id),
        Some(stack.id)
    );
    assert_eq!(e.edit_in.launched, Some(vec![(editor, tiff)]));
    assert_eq!(e.core.messages.line(), "Opened IMG_1-Edit.tif in Editor");

    Ok(())
}

/// A TIFF shown in Develop with a change not saved yet, saved again by its
/// editor: the change is saved for the new version and the photo opens
/// again with it, decoded from the new file, its edit not protected.
#[test]
fn a_save_reopens_the_photo_shown_keeping_its_unsaved_change() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().canonicalize()?.join("photos");
    std::fs::create_dir(&photos)?;
    let tiff = photos.join("IMG_1-Edit.tif");
    image::RgbImage::from_pixel(64, 48, image::Rgb([200, 120, 40])).save(&tiff)?;
    let path = dir.path().join("t.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(&photos)?;
    let ctx = eframe::egui::Context::default();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.set_library(crate::app::library::Library::load(&path, ctx.clone())?);
    let id = e.core.library.as_ref().unwrap().session.photos()[0].id;
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    let opened = |e: &mut Editor| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while (e.core.document.loading() || e.core.document.full().is_none_or(|f| f.fast))
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(5));
            e.events(&ctx);
        }
        assert!(!e.core.document.loading() && e.core.document.full().is_some_and(|f| !f.fast));
    };
    e.develop_catalog_photo(id);
    opened(&mut e);
    e.edit_in.launched = Some(Vec::new());
    e.launch_editor(dir.path(), &tiff, Some(&catalog), Some(id));
    e.change_edit(None, |r| r.exposure = 0.7);
    image::RgbImage::from_pixel(80, 60, image::Rgb([40, 120, 200])).save(&tiff)?;
    let now = Identity::read(&tiff)?;
    follow(&mut e);
    assert_eq!(e.edit_in.sent[0].identity, now);
    opened(&mut e);
    assert_eq!(
        e.core.document.full().unwrap().width,
        80,
        "decoded from the new file"
    );
    assert_eq!(e.core.document.edit.recipe().exposure, 0.7);
    assert!(!e.core.document.edit.save_state().is_protected());
    let library = e.core.library.as_ref().unwrap();
    let saved = library.session.catalog().load_edit(id, &tiff)?;
    assert_eq!(saved.map(|s| s.recipe.exposure), Some(0.7));
    Ok(())
}

#[test]
fn without_a_catalog_the_tiff_opens_at_once() -> anyhow::Result<()> {
    let (dir, mut e, _) = editor_with_catalog(&[])?;
    e.edit_in.launched = Some(Vec::new());
    let tiff = dir.path().join("photo-Edit.tif");
    std::fs::write(&tiff, b"rendered")?;
    let editor = dir.path().join("Editor.app");
    e.edit_in_rendered(
        Sending {
            editor: editor.clone(),
            catalog: None,
            collection: None,
            originals: vec![None],
        },
        &[Outcome::Exported {
            path: tiff.clone(),
            notes: Vec::new(),
            size: (0, 0),
        }],
    );
    assert!(!e.core.activity.is_busy());
    assert_eq!(e.edit_in.launched, Some(vec![(editor, tiff)]));
    Ok(())
}

#[test]
fn edit_in_with_no_editor_opens_preferences_on_its_page() -> anyhow::Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&["IMG_1.CR3"])?;
    e.edit_in(ids, 0);
    assert!(e.preferences.open);
    assert!(e.preferences.tab() == crate::app::preferences::Tab::ExternalEditing);
    Ok(())
}

#[test]
fn a_program_gone_is_said_and_nothing_rendered() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.CR3"])?;
    e.edit_in.set_editors(vec![dir.path().join("Gone.app")]);
    e.edit_in(ids, 0);
    assert!(
        e.core.messages.line().contains("Gone is no longer at"),
        "{}",
        e.core.messages.line()
    );
    assert!(!e.exporting());
    Ok(())
}

/// An Edit In TIFF shows its thumbnail as soon as the grid draws it: it is
/// asked for in the frame that adds it and made from the file just written.
#[test]
fn an_added_tiff_shows_its_thumbnail_at_once() -> anyhow::Result<()> {
    use eframe::egui;
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.CR3"])?;
    e.onboarding.visible = false;
    e.edit_in.launched = Some(Vec::new());
    let tiff = dir.path().canonicalize()?.join("photos/IMG_1-Edit.tif");
    image::RgbImage::from_pixel(64, 48, image::Rgb([200, 120, 40])).save(&tiff)?;
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    let ctx = e.context.clone();
    let frame = |e: &mut Editor| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(1200., 800.),
                )),
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
    };
    frame(&mut e);
    e.edit_in_rendered(
        Sending {
            editor: dir.path().join("Editor.app"),
            catalog: Some(catalog),
            collection: None,
            originals: vec![Some((
                ids[0],
                e.core
                    .library
                    .as_ref()
                    .unwrap()
                    .photo(ids[0])
                    .unwrap()
                    .path
                    .clone(),
            ))],
        },
        &[Outcome::Exported {
            path: tiff.clone(),
            notes: Vec::new(),
            size: (0, 0),
        }],
    );
    let started = Instant::now();
    let shown = loop {
        frame(&mut e);
        let photo = e.catalog_photo_at(&tiff);
        if let Some(photo) = photo
            && e.library_host_ref().unwrap().thumbnail(photo).is_some()
        {
            break started.elapsed();
        }
        assert!(started.elapsed() < Duration::from_secs(5), "no thumbnail");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(shown < Duration::from_secs(2), "{shown:?}");
    Ok(())
}

/// Files followed and resting cost nothing: no pass is asked for later, as
/// a timer would (a wake now is the system's event for a change, which the
/// real watcher here may send for the test's own writes). A change announced
/// (here a fake event, through the same channel as the system's) is looked
/// at, and passes asked for only until it is taken up.
#[test]
fn followed_files_at_rest_ask_for_no_pass() -> anyhow::Result<()> {
    let (dir, mut e, _) = editor_with_catalog(&[])?;
    let woken = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let record = woken.clone();
    let ctx = e.context.clone();
    ctx.set_request_repaint_callback(move |info| record.lock().unwrap().push(info.delay));
    let pass = |e: &mut Editor| {
        let mut output = ctx.run_ui(Default::default(), |ui| e.background(ui.ctx()));
        output.textures_delta.clear();
    };
    let file = dir.path().canonicalize()?.join("a-Edit.tif");
    std::fs::write(&file, b"rendered")?;
    e.edit_in.launched = Some(Vec::new());
    e.launch_editor(dir.path(), &file, None, None);
    // egui's own first passes ask for more; once it has settled, nothing does.
    for _ in 0..3 {
        pass(&mut e);
    }
    assert!(watch::follows(&e.edit_in.watch, &file));
    woken.lock().unwrap().clear();
    for _ in 0..3 {
        pass(&mut e);
    }
    let timed = |woken: &std::sync::Mutex<Vec<Duration>>| {
        woken.lock().unwrap().iter().any(|delay| !delay.is_zero())
    };
    assert!(!timed(&woken), "{:?}", woken.lock().unwrap());
    // A save, told by an event.
    std::fs::write(&file, b"saved again by the editor")?;
    let _ = e
        .core
        .tx
        .send(crate::app::worker::Event::EditInChanged(vec![file.clone()]));
    pass(&mut e);
    assert!(e.edit_in.sent[0].pending);
    looks(&mut e);
    assert_eq!(e.edit_in.sent[0].identity, Identity::read(&file)?);
    assert!(!e.edit_in.sent[0].pending);
    woken.lock().unwrap().clear();
    for _ in 0..3 {
        pass(&mut e);
    }
    assert!(!timed(&woken), "{:?}", woken.lock().unwrap());
    Ok(())
}

/// A save is told without any help, by the system's event for the folder.
#[test]
fn a_save_is_told_by_the_watch() -> anyhow::Result<()> {
    let (dir, mut e, _) = editor_with_catalog(&[])?;
    let file = dir.path().canonicalize()?.join("a-Edit.tif");
    std::fs::write(&file, b"rendered")?;
    e.edit_in.launched = Some(Vec::new());
    e.launch_editor(dir.path(), &file, None, None);
    let ctx = e.context.clone();
    e.watch_sent(&ctx);
    // The watching thread sets the watch up on its own; an editor's save
    // comes later than this.
    std::thread::sleep(Duration::from_millis(1000));
    // A save by deleting and writing again, as some editors do.
    std::fs::remove_file(&file)?;
    std::fs::write(&file, b"saved again by the editor")?;
    let deadline = Instant::now() + Duration::from_secs(15);
    while !e.edit_in.sent[0].pending && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        e.events(&ctx);
    }
    assert!(e.edit_in.sent[0].pending, "told of the save");
    Ok(())
}

/// A save to a file whose folder the catalog reaches through a symbolic
/// link is told too: macOS names the folder by where the link leads.
#[cfg(unix)]
#[test]
fn a_save_through_a_linked_folder_is_told_by_the_watch() -> anyhow::Result<()> {
    let (dir, mut e, _) = editor_with_catalog(&[])?;
    let real = dir.path().canonicalize()?.join("real");
    std::fs::create_dir(&real)?;
    let link = dir.path().canonicalize()?.join("link");
    std::os::unix::fs::symlink(&real, &link)?;
    let file = link.join("a-Edit.tif");
    std::fs::write(&file, b"rendered")?;
    e.edit_in.launched = Some(Vec::new());
    e.launch_editor(dir.path(), &file, None, None);
    let ctx = e.context.clone();
    e.watch_sent(&ctx);
    std::thread::sleep(Duration::from_millis(1000));
    std::fs::write(&file, b"saved again by the editor")?;
    let deadline = Instant::now() + Duration::from_secs(15);
    while !e.edit_in.sent[0].pending && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        e.events(&ctx);
    }
    assert!(
        e.edit_in.sent[0].pending,
        "told of the save through the link"
    );
    assert_eq!(
        e.edit_in.sent[0].path, file,
        "followed as the catalog names it"
    );
    Ok(())
}

/// The slow look tells of a change once, not at every look after.
#[test]
fn the_slow_look_tells_of_a_change_once() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a-Edit.tif");
    std::fs::write(&file, b"rendered")?;
    let followed = vec![(file.clone(), crate::storage::Stamp::read(&file)?)];
    let mut reported = std::collections::HashMap::new();
    assert!(watch::changed(&followed, &mut reported).is_empty());
    std::fs::write(&file, b"saved again by the editor")?;
    assert_eq!(
        watch::changed(&followed, &mut reported),
        std::slice::from_ref(&file)
    );
    assert!(watch::changed(&followed, &mut reported).is_empty());
    // Missing: nothing to tell.
    std::fs::remove_file(&file)?;
    assert!(watch::changed(&followed, &mut reported).is_empty());
    Ok(())
}

/// A file missing while its change is looked at (deleted and being written
/// again) is still followed, and its save taken up once it is back.
#[test]
fn a_file_missing_mid_save_is_still_followed() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG"])?;
    e.edit_in.launched = Some(Vec::new());
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[0]));
    std::fs::remove_file(&path)?;
    follow(&mut e);
    assert_eq!(e.edit_in.sent.len(), 1, "still followed");
    assert!(e.edit_in.sent[0].pending, "still looked at");
    std::fs::write(&path, b"saved again by the editor")?;
    looks(&mut e);
    assert_eq!(e.edit_in.sent[0].identity, Identity::read(&path)?);
    Ok(())
}

/// A save whose photo has left the catalog can never be taken up: the file
/// is no longer followed, once, rather than tried again and again.
#[test]
fn a_save_that_can_never_be_followed_ends_the_following() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG", "IMG_2.JPG"])?;
    e.edit_in.launched = Some(Vec::new());
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[0]));
    std::fs::write(&path, b"saved again by the editor")?;
    let paths = vec![path.clone()];
    e.sent_changed(paths);
    // Its photo left the catalog between the save and its look.
    let mut sent = e.edit_in.sent[0].clone();
    sent.photo = Some(ids[1]);
    let now = Identity::read(&path)?;
    assert!(matches!(
        e.follow_save(&sent, &now),
        Err(NotFollowed::Never(_))
    ));
    e.edit_in.sent[0].photo = Some(ids[1]);
    let ctx = e.context.clone();
    e.watch_sent(&ctx);
    assert!(e.edit_in.sent.is_empty(), "no longer followed");
    Ok(())
}

/// With Edit Original, a photo and its virtual copy share one file, which
/// opens once.
#[test]
fn edit_original_opens_a_shared_file_once() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG"])?;
    e.virtual_copy(crate::app::library::CopyAction::Create(ids[0]));
    let ids: Vec<PhotoId> = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .photos()
        .iter()
        .map(|p| p.id)
        .collect();
    assert_eq!(ids.len(), 2);
    ask(&mut e, dir.path(), ids);
    let asking = e.edit_in.asking.take().expect("asked how");
    e.edit_in_as(asking);
    assert_eq!(e.edit_in.launched.as_ref().unwrap().len(), 1);
    assert_eq!(e.edit_in.sent.len(), 1);
    Ok(())
}

#[test]
fn a_copy_is_named_after_its_original_with_its_own_extension() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let source = dir.path().join("IMG_1.JPG");
    assert_eq!(copy_name(&source, &[]), dir.path().join("IMG_1-Edit.JPG"));
    std::fs::write(dir.path().join("IMG_1-Edit.JPG"), b"taken")?;
    assert_eq!(copy_name(&source, &[]), dir.path().join("IMG_1-Edit-2.JPG"));
    Ok(())
}

/// An editor that exists, and Edit In on `ids` with it.
fn ask(e: &mut Editor, dir: &Path, ids: Vec<PhotoId>) {
    e.edit_in.launched = Some(Vec::new());
    e.edit_in.set_editors(vec![dir.to_path_buf()]);
    e.edit_in(ids, 0);
}

#[test]
fn a_raw_is_rendered_without_asking() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.CR3"])?;
    ask(&mut e, dir.path(), ids);
    assert!(e.edit_in.asking.is_none());
    // Queued for Edit In, whether or not its export has run already.
    assert_eq!(e.rendering_for_editing(), 1);
    Ok(())
}

#[test]
fn edit_original_opens_the_file_itself_and_follows_it() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG"])?;
    ask(&mut e, dir.path(), ids.clone());
    let asking = e.edit_in.asking.take().expect("asked how");
    assert_eq!(asking.how, How::Original, "the default");
    assert!(!asking.adjusted);
    e.edit_in_as(asking);
    let original = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    assert_eq!(
        e.edit_in.launched,
        Some(vec![(dir.path().to_path_buf(), original.clone())])
    );
    assert_eq!(e.edit_in.sent[0].path, original);
    assert!(!e.exporting());
    assert_eq!(e.core.library.as_ref().unwrap().session.photos().len(), 1);
    Ok(())
}

#[test]
fn edit_a_copy_adds_the_file_as_it_is_stacked_on_top() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG"])?;
    for name in ["IMG_1-Edit.JPG", "IMG_1-Edit-2.JPG"] {
        ask(&mut e, dir.path(), vec![ids[0]]);
        let mut asking = e.edit_in.asking.take().expect("asked how");
        asking.how = How::Copy;
        e.edit_in_as(asking);
        settle(&mut e);
        assert!(!e.exporting());
        let copy = dir.path().canonicalize()?.join("photos").join(name);
        assert_eq!(std::fs::read(&copy)?, b"fixture", "copied as it is");
        let photo = e
            .catalog_photo_at(&copy)
            .unwrap_or_else(|| panic!("{name} is in the Library: {}", e.core.messages.line()));
        let library = e.core.library.as_ref().unwrap();
        assert!(
            library
                .photo(photo)
                .unwrap()
                .stack
                .expect("stacked")
                .is_top()
        );
        assert_eq!(e.edit_in.launched.as_ref().unwrap().last().unwrap().1, copy);
    }
    Ok(())
}

#[test]
fn a_copy_with_adjustments_is_rendered_and_raws_always_are() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.CR3", "IMG_2.JPG"])?;
    ask(&mut e, dir.path(), ids);
    let asking = e.edit_in.asking.take().expect("asked about the JPEG");
    assert_eq!(asking.plain.len(), 1);
    // Edit Original for the JPEG: the RAW is still rendered.
    e.edit_in_as(asking);
    assert_eq!(e.rendering_for_editing(), 1);
    assert_eq!(e.edit_in.launched.as_ref().unwrap().len(), 1);

    let (dir, mut e, ids) = editor_with_catalog(&["IMG_2.JPG"])?;
    ask(&mut e, dir.path(), ids);
    let mut asking = e.edit_in.asking.take().expect("asked how");
    asking.how = How::Adjusted;
    e.edit_in_as(asking);
    assert_eq!(e.rendering_for_editing(), 1);
    assert_eq!(e.edit_in.launched, Some(Vec::new()));
    Ok(())
}

/// Edit In's question for a JPEG with an edit, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]).
#[test]
fn shots_of_the_edit_in_question() {
    crate::app::ui::shots::shot(
        "edit-in-question",
        eframe::egui::Vec2::new(900., 600.),
        |e, _| {
            e.onboarding.visible = false;
            // The question is about the catalog open.
            let (dir, other, _) = editor_with_catalog(&["IMG_2.JPG"]).unwrap();
            std::mem::forget(dir);
            e.core.library = other.core.library;
            let catalog = e
                .core
                .library
                .as_ref()
                .unwrap()
                .session
                .catalog()
                .location()
                .clone();
            e.edit_in.asking = Some(Asking {
                catalog,
                collection: None,
                ids: vec![PhotoId(1), PhotoId(2)],
                plain: vec![(PhotoId(2), PathBuf::from("/photos/IMG_2.JPG"))],
                editor: PathBuf::from("/Applications/Affinity.app"),
                how: How::Original,
                adjusted: true,
            });
        },
        |e, ctx| e.edit_in_window(ctx),
    );
}

/// Two copies of one file asked for together (a photo and its virtual copy)
/// each get a name of their own: the second never takes the first's file.
#[test]
fn copies_of_one_file_are_each_published_under_their_own_name() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG"])?;
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.edit_in.launched = Some(Vec::new());
    e.edit_in_as(Asking {
        catalog,
        collection: None,
        ids: vec![ids[0], ids[0]],
        plain: vec![(ids[0], path.clone()), (ids[0], path)],
        editor: dir.path().to_path_buf(),
        how: How::Copy,
        adjusted: false,
    });
    settle(&mut e);
    let photos = dir.path().canonicalize()?.join("photos");
    let launched: Vec<PathBuf> = e
        .edit_in
        .launched
        .as_ref()
        .unwrap()
        .iter()
        .map(|l| l.1.clone())
        .collect();
    assert_eq!(
        launched,
        [
            photos.join("IMG_1-Edit.JPG"),
            photos.join("IMG_1-Edit-2.JPG")
        ]
    );
    for copy in &launched {
        assert_eq!(std::fs::read(copy)?, b"fixture");
    }
    // Nothing staged is left behind.
    let left: Vec<_> = std::fs::read_dir(&photos)?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().ends_with(".partial"))
        .collect();
    assert!(left.is_empty());
    Ok(())
}

/// A TIFF whose photo has gone, its id now another photo's, is added but
/// stacked with nothing.
#[test]
fn a_tiff_is_stacked_only_with_the_photo_it_was_made_from() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.CR3"])?;
    e.edit_in.launched = Some(Vec::new());
    let tiff = dir.path().canonicalize()?.join("photos/IMG_1-Edit.tif");
    std::fs::write(&tiff, b"rendered")?;
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.edit_in_rendered(
        Sending {
            editor: dir.path().to_path_buf(),
            catalog: Some(catalog),
            collection: None,
            // Made from a photo at another file, whose id this one has now.
            originals: vec![Some((ids[0], dir.path().join("photos/GONE.CR3")))],
        },
        &[Outcome::Exported {
            path: tiff.clone(),
            notes: Vec::new(),
            size: (0, 0),
        }],
    );
    settle(&mut e);
    let photo = e.catalog_photo_at(&tiff).expect("added");
    assert!(
        e.core
            .library
            .as_ref()
            .unwrap()
            .photo(photo)
            .unwrap()
            .stack
            .is_none()
    );
    Ok(())
}

/// The question is about the catalog it was asked in: with another open, it
/// closes and does nothing there.
#[test]
fn the_question_ends_with_its_catalog() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG"])?;
    e.edit_in.launched = Some(Vec::new());
    e.edit_in.set_editors(vec![dir.path().to_path_buf()]);
    e.edit_in(ids, 0);
    let asking = e.edit_in.asking.take().expect("asked");
    let (_other_dir, other, _) = editor_with_catalog(&["IMG_1.JPG"])?;
    e.core.library = other.core.library;
    e.edit_in.asking = Some(asking);
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(Default::default(), |ui| e.edit_in_window(ui.ctx()));
    output.textures_delta.clear();
    assert!(e.edit_in.asking.is_none());
    assert!(e.core.messages.line().contains("another catalog"));
    assert_eq!(e.edit_in.launched, Some(Vec::new()));
    Ok(())
}

/// A catalog of one small TIFF, `name`, in an editor, its window behind
/// another: frames run unfocused, as a second screen leaves it.
fn unfocused_editor_with_tiff(
    name: &str,
) -> anyhow::Result<(tempfile::TempDir, Editor, PhotoId, PathBuf)> {
    let dir = tempfile::tempdir()?;
    let photos = dir.path().canonicalize()?.join("photos");
    std::fs::create_dir(&photos)?;
    let tiff = photos.join(name);
    image::RgbImage::from_pixel(64, 48, image::Rgb([200, 120, 40])).save(&tiff)?;
    let path = dir.path().join("t.rawmakase");
    crate::catalog::Catalog::create(&path)?.add_folder(&photos)?;
    let ctx = eframe::egui::Context::default();
    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
    e.onboarding.visible = false;
    e.set_library(crate::app::library::Library::load(&path, ctx)?);
    let id = e.core.library.as_ref().unwrap().session.photos()[0].id;
    e.edit_in.launched = Some(Vec::new());
    Ok((dir, e, id, tiff))
}

/// Frames, unfocused, until `done` or a few seconds.
fn frames_until(e: &mut Editor, done: impl Fn(&Editor) -> bool) -> bool {
    use eframe::egui;
    let ctx = e.context.clone();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(1400., 900.),
                )),
                focused: false,
                ..Default::default()
            },
            |ui| e.draw(ui),
        );
        output.textures_delta.clear();
        if done(e) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

/// A save in the editor, told as the system's event tells it.
fn save_as(e: &mut Editor, file: &Path, width: u32) -> anyhow::Result<()> {
    image::RgbImage::from_pixel(width, width * 3 / 4, image::Rgb([40, 120, 200])).save(file)?;
    let _ = e
        .core
        .tx
        .send(crate::app::worker::Event::EditInChanged(vec![
            file.to_path_buf(),
        ]));
    Ok(())
}

/// Edit In from Develop: the copy takes the original's place, selected and
/// open in Develop, so the photo shown is the file being edited; a save to
/// it then shows there, with the window behind the editor.
#[test]
fn the_copy_opens_in_place_of_the_photo_open_and_shows_its_saves() -> anyhow::Result<()> {
    let (_dir, mut e, id, original) = unfocused_editor_with_tiff("IMG_1.tif")?;
    e.develop_catalog_photo(id);
    let loaded =
        |e: &Editor| !e.core.document.loading() && e.core.document.full().is_some_and(|f| !f.fast);
    assert!(frames_until(&mut e, loaded));
    let tiff = original.with_file_name("IMG_1-Edit.tif");
    image::RgbImage::from_pixel(64, 48, image::Rgb([90, 90, 90])).save(&tiff)?;
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.edit_in_rendered(
        Sending {
            editor: original.parent().unwrap().to_path_buf(),
            catalog: Some(catalog),
            collection: None,
            originals: vec![Some((id, original.clone()))],
        },
        &[Outcome::Exported {
            path: tiff.clone(),
            notes: Vec::new(),
            size: (0, 0),
        }],
    );
    assert!(frames_until(&mut e, |e| e
        .catalog_photo_at(&tiff)
        .is_some()));
    let copy = e.catalog_photo_at(&tiff).unwrap();
    assert!(frames_until(&mut e, loaded));
    assert_eq!(
        e.core.document.catalog_photo,
        Some(copy),
        "the copy is open"
    );
    assert_eq!(e.core.document.path.as_deref(), Some(tiff.as_path()));
    assert_eq!(e.core.library.as_ref().unwrap().selected(), Some(copy));
    save_as(&mut e, &tiff, 80)?;
    assert!(
        frames_until(&mut e, |e| loaded(e)
            && e.core.document.full().is_some_and(|f| f.width == 80)),
        "the save shows in Develop"
    );
    Ok(())
}

/// The Library's Loupe shows its own preview of an unedited TIFF: a save
/// makes it again, with the window behind the editor.
#[test]
fn the_loupe_shows_a_save() -> anyhow::Result<()> {
    let (dir, mut e, id, tiff) = unfocused_editor_with_tiff("IMG_1-Edit.tif")?;
    e.core.module = crate::app::Module::Library;
    e.core.library.as_mut().unwrap().select(Some(id));
    e.library_host().unwrap().open_loupe();
    let size = |e: &Editor| e.library_host_ref().unwrap().loupe_texture_size_for_tests();
    assert!(frames_until(&mut e, |e| size(e) == Some([64, 48])));
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.launch_editor(dir.path(), &tiff, Some(&catalog), Some(id));
    save_as(&mut e, &tiff, 80)?;
    assert!(
        frames_until(&mut e, |e| size(e) == Some([80, 60])),
        "the save shows in the Loupe: {:?}",
        size(&e)
    );
    Ok(())
}

/// Copies made of the photos selected are selected in their stead, the copy
/// of the active photo active.
#[test]
fn the_copies_are_selected_in_place_of_their_originals() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG", "IMG_2.JPG", "IMG_3.JPG"])?;
    let library = e.core.library.as_mut().unwrap();
    library.select(Some(ids[1]));
    library.select_all();
    library.make_active(ids[1]);
    let paths: Vec<PathBuf> = ids[..2]
        .iter()
        .map(|id| library.photo(*id).unwrap().path.clone())
        .collect();
    let catalog = library.session.catalog().location().clone();
    e.edit_in.launched = Some(Vec::new());
    e.edit_in_as(Asking {
        catalog,
        collection: None,
        ids: ids[..2].to_vec(),
        plain: vec![(ids[0], paths[0].clone()), (ids[1], paths[1].clone())],
        editor: dir.path().to_path_buf(),
        how: How::Copy,
        adjusted: false,
    });
    settle(&mut e);
    let copies: Vec<PhotoId> = ["IMG_1-Edit.JPG", "IMG_2-Edit.JPG"]
        .iter()
        .map(|name| e.catalog_photo_at(&paths[0].with_file_name(name)).unwrap())
        .collect();
    let library = e.core.library.as_ref().unwrap();
    let mut selected = library.selected_ids();
    selected.sort();
    let mut wanted = vec![copies[0], copies[1], ids[2]];
    wanted.sort();
    assert_eq!(selected, wanted);
    assert_eq!(library.selected(), Some(copies[1]));
    Ok(())
}

/// Opened again in its editor after a save not taken up yet: the version it
/// is followed from stays the one the catalog's edit is bound to, so the
/// save is still taken up and the edit follows it.
#[test]
fn opening_a_file_again_keeps_the_version_it_is_followed_from() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG"])?;
    e.edit_in.launched = Some(Vec::new());
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    let was = Identity::read(&path)?;
    let recipe = crate::model::recipe::Recipe {
        exposure: 0.5,
        ..Default::default()
    };
    e.core.library.as_mut().unwrap().session.save_edit(
        ids[0],
        &path,
        &was,
        &recipe,
        &Default::default(),
        crate::catalog::HistoryUpdate::Keep,
    )?;
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[0]));
    std::fs::write(&path, b"saved again by the editor")?;
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[0]));
    assert_eq!(e.edit_in.sent[0].identity, was);
    looks(&mut e);
    assert_eq!(e.edit_in.sent[0].identity, Identity::read(&path)?);
    let library = e.core.library.as_ref().unwrap();
    let saved = library.session.catalog().load_edit(ids[0], &path)?;
    assert_eq!(saved.map(|s| s.recipe.exposure), Some(0.5));
    Ok(())
}

/// A save taken up while the photo shown can't be opened again yet (the file
/// changed once more before its edit could be saved) is taken up all the
/// same; the next save follows on from it, and the change not saved in
/// Develop is kept.
#[test]
fn a_save_followed_by_another_before_the_reopen_keeps_every_edit() -> anyhow::Result<()> {
    let (_dir, mut e, id, tiff) = unfocused_editor_with_tiff("IMG_1-Edit.tif")?;
    e.develop_catalog_photo(id);
    let loaded =
        |e: &Editor| !e.core.document.loading() && e.core.document.full().is_some_and(|f| !f.fast);
    assert!(frames_until(&mut e, loaded));
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.launch_editor(tiff.parent().unwrap(), &tiff, Some(&catalog), Some(id));
    e.change_edit(None, |r| r.exposure = 0.7);
    // B saved and settled; C lands before B is taken up.
    image::RgbImage::from_pixel(72, 54, image::Rgb([1, 2, 3])).save(&tiff)?;
    let b = Identity::read(&tiff)?;
    image::RgbImage::from_pixel(80, 60, image::Rgb([4, 5, 6])).save(&tiff)?;
    let announced = e.edit_in.sent[0].announced;
    e.edit_in.sent[0].pending = true;
    e.sent_looked(Looked {
        looks: vec![(tiff.clone(), announced, Look::Settled(b.clone()))],
        at: Instant::now(),
    });
    assert_eq!(e.edit_in.sent[0].identity, b, "B taken up");
    assert!(e.edit_in.sent[0].reopen, "its reopening waits");
    // C is announced and taken up from B.
    let _ = e
        .core
        .tx
        .send(crate::app::worker::Event::EditInChanged(vec![tiff.clone()]));
    looks(&mut e);
    assert!(frames_until(&mut e, |e| loaded(e)
        && e.core.document.full().is_some_and(|f| f.width == 80)));
    assert_eq!(e.edit_in.sent[0].identity, Identity::read(&tiff)?);
    assert_eq!(e.core.document.edit.recipe().exposure, 0.7);
    assert!(!e.core.document.edit.save_state().is_protected());
    let library = e.core.library.as_ref().unwrap();
    let saved = library.session.catalog().load_edit(id, &tiff)?;
    assert_eq!(saved.map(|s| s.recipe.exposure), Some(0.7));
    Ok(())
}

/// A name taken by a link that leads nowhere is passed over, not tried
/// again and again.
#[cfg(unix)]
#[test]
fn a_copy_passes_over_a_name_a_dangling_link_takes() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG"])?;
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    std::os::unix::fs::symlink(
        dir.path().join("nowhere"),
        path.with_file_name("IMG_1-Edit.JPG"),
    )?;
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.edit_in.launched = Some(Vec::new());
    e.edit_in_as(Asking {
        catalog,
        collection: None,
        ids: vec![ids[0]],
        plain: vec![(ids[0], path.clone())],
        editor: dir.path().to_path_buf(),
        how: How::Copy,
        adjusted: false,
    });
    settle(&mut e);
    let launched = &e.edit_in.launched.as_ref().unwrap()[0].1;
    assert_eq!(*launched, path.with_file_name("IMG_1-Edit-2.JPG"));
    assert_eq!(
        copy_name(&path, &[]),
        path.with_file_name("IMG_1-Edit-3.JPG")
    );
    Ok(())
}

/// A look started before a change was announced can't settle it, and an
/// earlier launch's failure doesn't end a later launch's following.
#[test]
fn stale_results_leave_newer_news_standing() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG"])?;
    e.edit_in.launched = Some(Vec::new());
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[0]));
    let before = e.edit_in.sent[0].announced;
    e.sent_changed(vec![path.clone()]);
    e.sent_looked(Looked {
        looks: vec![(path.clone(), before, Look::Same)],
        at: Instant::now(),
    });
    assert!(e.edit_in.sent[0].pending, "the newer change stands");
    let first = e.edit_in.launches;
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[0]));
    e.editor_launched(Launched {
        file: path.clone(),
        launch: first,
        program: "Editor".into(),
        result: Err("gone".into()),
    });
    assert_eq!(e.edit_in.sent.len(), 1, "still followed");
    Ok(())
}

/// Re-launching a file already opened in an external editor must not stop
/// following it if the second launch fails.
#[test]
fn a_failed_second_launch_keeps_following_an_already_opened_file() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG"])?;
    e.edit_in.launched = Some(Vec::new());
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[0]));
    let first = e.edit_in.launches;
    e.editor_launched(Launched {
        file: path.clone(),
        launch: first,
        program: "Editor 1".into(),
        result: Ok(()),
    });
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[0]));
    let second = e.edit_in.launches;
    e.editor_launched(Launched {
        file: path,
        launch: second,
        program: "Editor 2".into(),
        result: Err("not found".into()),
    });
    assert_eq!(
        e.edit_in.sent.len(),
        1,
        "a failed second launch must not drop the watch for the already-running editor"
    );
    Ok(())
}

/// If the first (and only) launch fails, the file is no longer followed; if
/// two launches are in flight, the first failing keeps the watch until the
/// second resolves.
#[test]
fn a_failed_only_launch_stops_following_the_file() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG"])?;
    e.edit_in.launched = Some(Vec::new());
    let path = e
        .core
        .library
        .as_ref()
        .unwrap()
        .photo(ids[0])
        .unwrap()
        .path
        .clone();
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[0]));
    let first = e.edit_in.launches;
    e.editor_launched(Launched {
        file: path.clone(),
        launch: first,
        program: "Editor".into(),
        result: Err("not found".into()),
    });
    assert!(
        e.edit_in.sent.is_empty(),
        "single failed launch drops watch"
    );

    // Two concurrent launches: first failing keeps watch until second also fails.
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[0]));
    let l1 = e.edit_in.launches;
    e.launch_editor(dir.path(), &path, Some(&catalog), Some(ids[0]));
    let l2 = e.edit_in.launches;
    e.editor_launched(Launched {
        file: path.clone(),
        launch: l2,
        program: "Editor 2".into(),
        result: Err("not found".into()),
    });
    assert_eq!(
        e.edit_in.sent.len(),
        1,
        "watch must stay while earlier launch is still in flight"
    );
    e.editor_launched(Launched {
        file: path,
        launch: l1,
        program: "Editor 1".into(),
        result: Err("not found".into()),
    });
    assert!(
        e.edit_in.sent.is_empty(),
        "watch drops once every in-flight launch has failed"
    );
    Ok(())
}

/// The watching thread ends, dropping the system watcher, once asked; a
/// folder on this computer's own drive gets no slow look.
#[test]
fn the_watch_ends_on_its_own_thread() -> anyhow::Result<()> {
    let (dir, mut e, _) = editor_with_catalog(&[])?;
    assert!(!watch::looks_at(&dir.path().canonicalize()?));
    let file = dir.path().canonicalize()?.join("a-Edit.tif");
    std::fs::write(&file, b"rendered")?;
    e.edit_in.launched = Some(Vec::new());
    e.launch_editor(dir.path(), &file, None, None);
    let ctx = e.context.clone();
    e.watch_sent(&ctx);
    let thread = e.edit_in.stop_watching().expect("a thread");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !thread.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(thread.is_finished());
    Ok(())
}

/// In a regular collection, Edit In adds each copy to the collection, stays
/// in that collection, and selects the copies in place of their originals.
#[test]
fn copies_keep_the_selection_in_a_collection() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG", "IMG_2.JPG"])?;
    let library = e.core.library.as_mut().unwrap();
    let trip = library.create_collection(false, "Trip", None, &ids, false)?;
    library.select_collection(trip);
    library.select(Some(ids[0]));
    library.select_all();
    library.make_active(ids[0]);
    let paths: Vec<PathBuf> = ids
        .iter()
        .map(|id| library.photo(*id).unwrap().path.clone())
        .collect();
    e.edit_in.set_editors(vec![dir.path().to_path_buf()]);
    e.edit_in.launched = Some(Vec::new());
    e.edit_in(ids, 0);
    let mut asking = e
        .edit_in
        .asking
        .take()
        .expect("Edit In asks for plain photos");
    assert_eq!(asking.collection, Some(trip));
    asking.how = How::Copy;
    e.edit_in_as(asking);
    settle(&mut e);
    let copies: Vec<PhotoId> = ["IMG_1-Edit.JPG", "IMG_2-Edit.JPG"]
        .iter()
        .map(|name| e.catalog_photo_at(&paths[0].with_file_name(name)).unwrap())
        .collect();
    let library = e.core.library.as_ref().unwrap();
    assert_eq!(
        library.filters.collection,
        Some(trip),
        "Edit In stays in the collection instead of clearing it"
    );
    let members = library.session.collection_photos().get(&trip).unwrap();
    assert!(members.contains(&copies[0]) && members.contains(&copies[1]));
    assert_eq!(library.selected(), Some(copies[0]));
    let mut selected = library.selected_ids();
    selected.sort();
    assert_eq!(selected, copies);
    Ok(())
}

/// Issue #1695: Edit In on a DNG while the Library Metadata filter is set to
/// DNG keeps the DNG filter intact, leaves the DNG selected and open in
/// Develop, still stacks the rendered TIFF on top of the DNG, and opens the
/// TIFF in the external editor (continuing to follow saves to it).
#[test]
fn edit_in_keeps_metadata_filter_when_tiff_is_filtered_out() -> anyhow::Result<()> {
    use crate::collection_rules::Attribute;
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.DNG", "IMG_2.JPG"])?;
    e.edit_in.launched = Some(Vec::new());
    let editor = dir.path().join("Editor.app");
    let library = e.core.library.as_mut().unwrap();
    let dng_path = library.photo(ids[0]).unwrap().path.clone();
    let catalog = library.session.catalog().location().clone();
    library
        .filters
        .metadata
        .insert(Attribute::FileType, [Some("DNG".into())].into());
    library.filter();
    assert_eq!(library.shown(), vec![ids[0]]);
    library.select(Some(ids[0]));
    e.core.module = Module::Develop;
    e.core.document.catalog_photo = Some(ids[0]);

    let tiff = dng_path.with_file_name("IMG_1-Edit.tif");
    std::fs::write(&tiff, b"rendered")?;
    e.edit_in_rendered(
        Sending {
            editor: editor.clone(),
            catalog: Some(catalog),
            collection: None,
            originals: vec![Some((ids[0], dng_path))],
        },
        &[Outcome::Exported {
            path: tiff.clone(),
            notes: Vec::new(),
            size: (0, 0),
        }],
    );
    settle(&mut e);

    let copy = e
        .catalog_photo_at(&tiff)
        .expect("the rendered TIFF is in the catalog");
    assert_eq!(
        e.core.messages.quiet_line(),
        "IMG_1-Edit.tif was added, hidden by the active filter"
    );
    let library = e.core.library.as_ref().unwrap();
    assert_eq!(
        library.filters.metadata.get(&Attribute::FileType),
        Some(&[Some("DNG".into())].into()),
        "the DNG metadata filter must not be cleared"
    );
    assert!(library.filters.enabled, "the filter bar stays enabled");
    assert_eq!(
        library.shown(),
        vec![ids[0]],
        "only the DNG stays visible under the DNG filter"
    );
    assert_eq!(
        library.selected(),
        Some(ids[0]),
        "the original DNG stays selected while its TIFF is filtered out"
    );
    assert_eq!(
        e.core.document.catalog_photo,
        Some(ids[0]),
        "Develop stays on the visible DNG while the TIFF is filtered out"
    );
    let stack = library.photo(copy).unwrap().stack.expect("stacked");
    assert!(stack.is_top());
    assert_eq!(stack.count, 2);
    assert_eq!(
        library.photo(ids[0]).unwrap().stack.map(|s| s.id),
        Some(stack.id)
    );
    assert_eq!(e.edit_in.launched, Some(vec![(editor, tiff.clone())]));

    // A save in the external editor is still followed without clearing the filter.
    std::fs::write(&tiff, b"saved by photoshop")?;
    follow(&mut e);
    assert_eq!(e.edit_in.sent[0].identity, Identity::read(&tiff)?);
    let library = e.core.library.as_ref().unwrap();
    assert_eq!(
        library.filters.metadata.get(&Attribute::FileType),
        Some(&[Some("DNG".into())].into())
    );

    // Turning filters off reveals the stack with the new TIFF on top.
    let library = e.core.library.as_mut().unwrap();
    library.filters.enabled = false;
    library.filter();
    assert!(library.shown().contains(&copy));
    Ok(())
}

/// In a regular collection with an active DNG Metadata filter, Edit In still
/// adds the rendered TIFF to the collection while keeping both the collection
/// and the DNG filter intact.
#[test]
fn edit_in_in_collection_with_dng_filter_adds_tiff_and_keeps_filter() -> anyhow::Result<()> {
    use crate::collection_rules::Attribute;
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.DNG", "IMG_2.JPG"])?;
    e.edit_in.launched = Some(Vec::new());
    let library = e.core.library.as_mut().unwrap();
    let trip = library.create_collection(false, "Trip", None, &ids, false)?;
    library.select_collection(trip);
    library
        .filters
        .metadata
        .insert(Attribute::FileType, [Some("DNG".into())].into());
    library.filter();
    library.select(Some(ids[0]));
    let dng_path = library.photo(ids[0]).unwrap().path.clone();
    let catalog = library.session.catalog().location().clone();
    assert_eq!(writable_collection(library), Some(trip));

    let tiff = dng_path.with_file_name("IMG_1-Edit.tif");
    std::fs::write(&tiff, b"rendered")?;
    e.edit_in_rendered(
        Sending {
            editor: dir.path().join("Editor.app"),
            catalog: Some(catalog),
            collection: Some(trip),
            originals: vec![Some((ids[0], dng_path))],
        },
        &[Outcome::Exported {
            path: tiff.clone(),
            notes: Vec::new(),
            size: (0, 0),
        }],
    );
    settle(&mut e);

    let copy = e.catalog_photo_at(&tiff).expect("TIFF added");
    let library = e.core.library.as_ref().unwrap();
    assert_eq!(library.filters.collection, Some(trip));
    assert_eq!(
        library.filters.metadata.get(&Attribute::FileType),
        Some(&[Some("DNG".into())].into())
    );
    assert!(
        library
            .session
            .collection_photos()
            .get(&trip)
            .is_some_and(|m| m.contains(&copy)),
        "the TIFF joined the collection"
    );
    assert_eq!(library.shown(), vec![ids[0]]);
    assert_eq!(library.selected(), Some(ids[0]));

    // Disabling filters reveals the TIFF inside the collection.
    let library = e.core.library.as_mut().unwrap();
    library.filters.enabled = false;
    library.filter();
    assert!(library.shown().contains(&copy));
    Ok(())
}

/// Edit In from the Quick Collection adds the copy to the Quick Collection and
/// keeps the Quick Collection active.
#[test]
fn edit_in_in_quick_collection_adds_copy_and_keeps_selection() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.JPG"])?;
    let library = e.core.library.as_mut().unwrap();
    let quick = library.session.ensure_quick_collection()?;
    library.change_collection(quick, &[ids[0]], &[])?;
    library.select_collection(quick);
    library.select(Some(ids[0]));
    let path = library.photo(ids[0]).unwrap().path.clone();
    e.edit_in.set_editors(vec![dir.path().to_path_buf()]);
    e.edit_in.launched = Some(Vec::new());
    e.edit_in(vec![ids[0]], 0);
    let mut asking = e.edit_in.asking.take().expect("asking");
    assert_eq!(asking.collection, Some(quick));
    asking.how = How::Copy;
    e.edit_in_as(asking);
    settle(&mut e);

    let copy = e
        .catalog_photo_at(&path.with_file_name("IMG_1-Edit.JPG"))
        .expect("copy added");
    let library = e.core.library.as_ref().unwrap();
    assert_eq!(library.filters.collection, Some(quick));
    assert!(library.in_quick(copy));
    assert_eq!(library.selected(), Some(copy));
    Ok(())
}

/// In a smart collection (which cannot be edited directly), Edit In does not
/// leave the smart collection when the new TIFF does not match its rules.
#[test]
fn edit_in_in_smart_collection_keeps_source_when_copy_does_not_match() -> anyhow::Result<()> {
    use crate::catalog::SmartRules;
    use crate::collection_rules::{Combine, Group, Item, Rule, lua::Value};
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.DNG", "IMG_2.JPG"])?;
    e.edit_in.launched = Some(Vec::new());
    let library = e.core.library.as_mut().unwrap();
    let rules = Group::new(
        Combine::Intersect,
        vec![Item::Rule(Rule::new(
            "fileFormat",
            "==",
            Some(Value::Str("DNG".into())),
        ))],
    );
    let smart = library
        .session
        .create_smart_collection("DNGs", None, &SmartRules::new(&rules))?;
    library.select_collection(smart);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !library.source_settled() && Instant::now() < deadline {
        library.poll_smart();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(library.source_settled());
    library.select(Some(ids[0]));
    assert_eq!(writable_collection(library), None);
    let dng_path = library.photo(ids[0]).unwrap().path.clone();
    let catalog = library.session.catalog().location().clone();

    let tiff = dng_path.with_file_name("IMG_1-Edit.tif");
    std::fs::write(&tiff, b"rendered")?;
    e.edit_in_rendered(
        Sending {
            editor: dir.path().join("Editor.app"),
            catalog: Some(catalog),
            collection: None,
            originals: vec![Some((ids[0], dng_path))],
        },
        &[Outcome::Exported {
            path: tiff,
            notes: Vec::new(),
            size: (0, 0),
        }],
    );
    settle(&mut e);
    let deadline = Instant::now() + Duration::from_secs(10);
    while (!e.core.library.as_ref().unwrap().source_settled()
        || !e.edit_in.pending_smart.is_empty())
        && Instant::now() < deadline
    {
        e.settle_smart_edits();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(e.core.library.as_ref().unwrap().source_settled());
    assert!(e.edit_in.pending_smart.is_empty());

    let library = e.core.library.as_ref().unwrap();
    assert_eq!(
        library.filters.collection,
        Some(smart),
        "Edit In must not kick the user out of a smart collection"
    );
    assert_eq!(library.shown(), vec![ids[0]]);
    assert_eq!(library.selected(), Some(ids[0]));
    assert_eq!(
        e.core.messages.quiet_line(),
        "IMG_1-Edit.tif was added, outside the current view"
    );
    Ok(())
}

/// In a smart collection whose rules match the new Edit In copy (e.g. "Without
/// Keywords"), Edit In waits for smart membership to settle and then selects
/// the copy in place of its original without leaving the smart collection or
/// emitting a false "outside the current view" note.
#[test]
fn edit_in_in_matching_smart_collection_selects_copy_after_settling() -> anyhow::Result<()> {
    use crate::catalog::SmartRules;
    use crate::collection_rules::{Combine, Group, Item, Rule};
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.DNG"])?;
    e.edit_in.launched = Some(Vec::new());
    let library = e.core.library.as_mut().unwrap();
    let rules = Group::new(
        Combine::Intersect,
        vec![Item::Rule(Rule::new("keywords", "empty", None))],
    );
    let smart = library.session.create_smart_collection(
        "Without Keywords",
        None,
        &SmartRules::new(&rules),
    )?;
    library.select_collection(smart);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !library.source_settled() && Instant::now() < deadline {
        library.poll_smart();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(library.source_settled());
    library.select(Some(ids[0]));
    let dng_path = library.photo(ids[0]).unwrap().path.clone();
    let catalog = library.session.catalog().location().clone();

    let tiff = dng_path.with_file_name("IMG_1-Edit.tif");
    std::fs::write(&tiff, b"rendered")?;
    e.edit_in_rendered(
        Sending {
            editor: dir.path().join("Editor.app"),
            catalog: Some(catalog),
            collection: None,
            originals: vec![Some((ids[0], dng_path))],
        },
        &[Outcome::Exported {
            path: tiff.clone(),
            notes: Vec::new(),
            size: (0, 0),
        }],
    );
    settle(&mut e);
    let deadline = Instant::now() + Duration::from_secs(10);
    while (!e.core.library.as_ref().unwrap().source_settled()
        || !e.edit_in.pending_smart.is_empty())
        && Instant::now() < deadline
    {
        e.settle_smart_edits();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(e.core.library.as_ref().unwrap().source_settled());
    assert!(e.edit_in.pending_smart.is_empty());

    let copy = e.catalog_photo_at(&tiff).expect("TIFF added");
    let library = e.core.library.as_ref().unwrap();
    assert_eq!(library.filters.collection, Some(smart));
    assert!(library.shown().contains(&copy));
    assert_eq!(library.selected(), Some(copy));
    assert_ne!(
        e.core.messages.quiet_line(),
        "IMG_1-Edit.tif was added, outside the current view"
    );
    Ok(())
}

/// While a foreground catalog activity (such as importing the next photo in a
/// multi-photo Edit In batch) holds the catalog busy, a settled smart
/// collection handover stays queued until the activity finishes so Develop can
/// accept the handover without being dropped.
#[test]
fn edit_in_keeps_smart_handover_pending_while_activity_is_busy() -> anyhow::Result<()> {
    use crate::catalog::SmartRules;
    use crate::collection_rules::{Combine, Group, Item, Rule};
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.DNG"])?;
    e.edit_in.launched = Some(Vec::new());
    let library = e.core.library.as_mut().unwrap();
    let rules = Group::new(
        Combine::Intersect,
        vec![Item::Rule(Rule::new("keywords", "empty", None))],
    );
    let smart = library.session.create_smart_collection(
        "Without Keywords",
        None,
        &SmartRules::new(&rules),
    )?;
    library.select_collection(smart);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !library.source_settled() && Instant::now() < deadline {
        library.poll_smart();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(library.source_settled());
    library.select(Some(ids[0]));
    e.core.module = Module::Develop;
    e.core.document.catalog_photo = Some(ids[0]);
    let dng_path = library.photo(ids[0]).unwrap().path.clone();
    let catalog = library.session.catalog().location().clone();

    let tiff = dng_path.with_file_name("IMG_1-Edit.tif");
    image::RgbImage::from_pixel(16, 16, image::Rgb([120, 120, 120])).save(&tiff)?;
    // Hold smart evaluation across `settle(&mut e)` so it cannot complete
    // before the busy activity below is acquired.
    e.core.library.as_mut().unwrap().suspend_background_reads();
    e.edit_in_rendered(
        Sending {
            editor: dir.path().join("Editor.app"),
            catalog: Some(catalog),
            collection: None,
            originals: vec![Some((ids[0], dng_path))],
        },
        &[Outcome::Exported {
            path: tiff.clone(),
            notes: Vec::new(),
            size: (16, 16),
        }],
    );
    settle(&mut e);

    // Wait until smart membership settles while holding the catalog busy
    // (as a second photo's import in the same batch would).
    assert!(e.core.activity.begin_folder_change());
    e.core.library.as_mut().unwrap().resume_background_reads();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !e.core.library.as_ref().unwrap().source_settled() && Instant::now() < deadline {
        e.settle_smart_edits();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(e.core.library.as_ref().unwrap().source_settled());
    assert!(
        !e.edit_in.pending_smart.is_empty(),
        "handover must stay queued while activity is busy"
    );
    assert_eq!(e.core.library.as_ref().unwrap().selected(), Some(ids[0]));
    assert_eq!(e.core.document.catalog_photo, Some(ids[0]));

    // Once the activity finishes, the handover completes for both Library and Develop.
    e.core.activity.finish_dialog();
    e.settle_smart_edits();
    let copy = e.catalog_photo_at(&tiff).expect("TIFF added");
    assert!(e.edit_in.pending_smart.is_empty());
    assert_eq!(e.core.library.as_ref().unwrap().selected(), Some(copy));
    assert_eq!(e.core.document.catalog_photo, Some(copy));
    Ok(())
}

/// Under an EXIF-backed Metadata filter (such as Camera), Edit In populates
/// `photo_info` during import so the new TIFF matches the filter immediately,
/// takes the original's place in selection, emits no false "hidden by the
/// active filter" note, and keeps selection intact when background reads run.
#[test]
fn edit_in_keeps_exif_camera_filter_and_selects_matching_tiff() -> anyhow::Result<()> {
    use crate::collection_rules::Attribute;
    use crate::export::{Embed, Replace, export_with};
    use crate::export_settings::ExportOptions;
    use crate::metadata::PhotoInfo;
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.DNG"])?;
    e.edit_in.launched = Some(Vec::new());
    let library = e.core.library.as_mut().unwrap();
    let dng_path = library.photo(ids[0]).unwrap().path.clone();
    let catalog = library.session.catalog().location().clone();
    // Wait for initial photo_info backfill to finish, then record camera "ILCE-7M2".
    let deadline = Instant::now() + Duration::from_secs(10);
    while library.session.reading_photo_info() && Instant::now() < deadline {
        library.poll_photo_info();
        std::thread::sleep(Duration::from_millis(5));
    }
    crate::catalog_environment::catalogs()
        .open(&catalog)?
        .fill_photo_info(&[(
            ids[0],
            Some(PhotoInfo {
                camera: Some("SONY ILCE-7M2".into()),
                ..Default::default()
            }),
        )])?;
    library.reload()?;
    library
        .filters
        .metadata
        .insert(Attribute::Camera, [Some("SONY ILCE-7M2".into())].into());
    library.filter();
    assert_eq!(library.shown(), vec![ids[0]]);
    library.select(Some(ids[0]));

    let tiff = dng_path.with_file_name("IMG_1-Edit.tif");
    let image = crate::rendered::Rendered {
        width: 8,
        height: 4,
        pixels: vec![[0.5; 3]; 32],
    };
    let camera = crate::exif::CameraExif {
        main: vec![
            crate::exif::Field::ascii(0x010f, "SONY"),
            crate::exif::Field::ascii(0x0110, "ILCE-7M2"),
        ],
        exif: vec![crate::exif::Field::ascii(0x9003, "2018:08:26 10:39:33")],
        gps: Vec::new(),
    };
    export_with(
        &tiff,
        &dng_path,
        &image,
        &rawmakase_model::camera_data::Metadata::default(),
        &ExportOptions::default(),
        &Embed {
            camera: Some(camera),
            ..Default::default()
        },
        Replace::NoClobber,
    )?;
    e.edit_in_rendered(
        Sending {
            editor: dir.path().join("Editor.app"),
            catalog: Some(catalog),
            collection: None,
            originals: vec![Some((ids[0], dng_path))],
        },
        &[Outcome::Exported {
            path: tiff.clone(),
            notes: Vec::new(),
            size: (0, 0),
        }],
    );
    settle(&mut e);

    let copy = e.catalog_photo_at(&tiff).expect("TIFF added");
    let library = e.core.library.as_mut().unwrap();
    assert_eq!(
        library.filters.metadata.get(&Attribute::Camera),
        Some(&[Some("SONY ILCE-7M2".into())].into()),
        "the Camera metadata filter stays intact"
    );
    assert_eq!(
        library.selected(),
        Some(copy),
        "the matching TIFF takes the original's place immediately"
    );
    assert!(library.shown().contains(&copy));
    assert_eq!(
        library.photo(copy).unwrap().captured,
        "2018-08-26T10:39:33.000",
        "EXIF capture time is populated during import"
    );
    assert_ne!(
        e.core.messages.quiet_line(),
        "IMG_1-Edit.tif was added, hidden by the active filter"
    );

    // Background photo_info polling does not drop selection.
    let library = e.core.library.as_mut().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while library.session.reading_photo_info() && Instant::now() < deadline {
        library.poll_photo_info();
        std::thread::sleep(Duration::from_millis(5));
    }
    library.poll_photo_info();
    assert_eq!(library.selected(), Some(copy));
    Ok(())
}

/// If the captured collection is deleted or the original is removed from it
/// before Edit In's file arrives, adding to the collection is skipped cleanly.
#[test]
fn edit_in_skips_deleted_or_unmembered_collection() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.DNG", "IMG_2.DNG"])?;
    e.edit_in.launched = Some(Vec::new());
    let library = e.core.library.as_mut().unwrap();
    let deleted = library.create_collection(false, "Gone", None, &[ids[0]], false)?;
    let kept = library.create_collection(false, "Kept", None, &[ids[1]], false)?;
    let path0 = library.photo(ids[0]).unwrap().path.clone();
    let path1 = library.photo(ids[1]).unwrap().path.clone();
    let catalog = library.session.catalog().location().clone();

    // Delete `deleted` and remove `ids[1]` from `kept` before files arrive.
    library.delete_collection(deleted)?;
    library.change_collection(kept, &[], &[ids[1]])?;

    let tiff0 = path0.with_file_name("IMG_1-Edit.tif");
    let tiff1 = path1.with_file_name("IMG_2-Edit.tif");
    std::fs::write(&tiff0, b"rendered")?;
    std::fs::write(&tiff1, b"rendered")?;
    e.edit_in_rendered(
        Sending {
            editor: dir.path().join("Editor.app"),
            catalog: Some(catalog.clone()),
            collection: Some(deleted),
            originals: vec![Some((ids[0], path0))],
        },
        &[Outcome::Exported {
            path: tiff0.clone(),
            notes: Vec::new(),
            size: (0, 0),
        }],
    );
    e.edit_in_rendered(
        Sending {
            editor: dir.path().join("Editor.app"),
            catalog: Some(catalog),
            collection: Some(kept),
            originals: vec![Some((ids[1], path1))],
        },
        &[Outcome::Exported {
            path: tiff1.clone(),
            notes: Vec::new(),
            size: (0, 0),
        }],
    );
    settle(&mut e);

    let copy0 = e.catalog_photo_at(&tiff0).expect("copy0 added");
    let copy1 = e.catalog_photo_at(&tiff1).expect("copy1 added");
    let library = e.core.library.as_ref().unwrap();
    assert!(library.collection(deleted).is_none());
    assert!(
        library
            .session
            .collection_photos()
            .get(&kept)
            .is_none_or(|m| !m.contains(&copy1)),
        "copy1 must not join a collection its original left"
    );
    assert!(library.photo(copy0).unwrap().stack.is_some());
    assert!(library.photo(copy1).unwrap().stack.is_some());
    Ok(())
}

#[test]
fn edit_in_imports_separate_derivative_and_skips_paired_sidecar_names() -> anyhow::Result<()> {
    let (dir, mut e, ids) = editor_with_catalog(&["IMG_1.CR3"])?;
    let photos_dir = dir.path().canonicalize()?.join("photos");
    // Place a RAW whose stem matches `IMG_1-Edit` with a paired `IMG_1-Edit.JPG`
    // sidecar (missing on disk, still claimed in the catalog's photo_sidecars)
    // to verify Edit In skips catalog-claimed sidecar names AND creates an
    // independent photo even when default RAW+JPEG pairing is active.
    let edit_raw = photos_dir.join("IMG_1-Edit.CR3");
    let edit_raw_jpg = photos_dir.join("IMG_1-Edit.JPG");
    std::fs::write(&edit_raw, b"raw edit")?;
    std::fs::write(&edit_raw_jpg, b"paired jpeg")?;
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .catalog_mut_for_tests()
        .add_folder(&photos_dir)?;
    e.core.library.as_mut().unwrap().refresh()?;
    // Remove IMG_1-Edit.JPG from disk so only the catalog's photo_sidecars
    // claims that name.
    std::fs::remove_file(&edit_raw_jpg)?;

    let orig_jpg = photos_dir.join("IMG_1.JPG");
    std::fs::write(&orig_jpg, b"standalone jpg")?;
    let sep = crate::catalog::NewPhotoDefaults::default().with_treat_jpeg_separate(true);
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .catalog_mut_for_tests()
        .add_folder_with(&photos_dir, &sep)?;
    e.core.library.as_mut().unwrap().refresh()?;
    let jpg_id = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "IMG_1.JPG")
        .unwrap()
        .id;
    let catalog = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .catalog()
        .location()
        .clone();
    e.edit_in.launched = Some(Vec::new());
    e.edit_in_as(Asking {
        catalog,
        collection: None,
        ids: vec![jpg_id],
        plain: vec![(jpg_id, orig_jpg)],
        editor: dir.path().to_path_buf(),
        how: How::Copy,
        adjusted: false,
    });
    settle(&mut e);
    let launched: Vec<PathBuf> = e
        .edit_in
        .launched
        .as_ref()
        .unwrap()
        .iter()
        .map(|l| l.1.clone())
        .collect();
    assert_eq!(
        launched,
        [photos_dir.join("IMG_1-Edit-2.JPG")],
        "must skip IMG_1-Edit.JPG claimed by photo_sidecars"
    );
    assert!(
        e.catalog_photo_at(&launched[0]).is_some(),
        "Edit In derivative must be imported as an independent catalog photo"
    );

    // Case-differing candidate (`IMG_1.jpg` -> `IMG_1-Edit.jpg`) must also skip
    // offline `IMG_1-Edit.JPG` claimed in `photo_sidecars` instead of writing
    // an uncataloged `IMG_1-Edit.jpg`.
    let lower_jpg = photos_dir.join("IMG_1.jpg");
    std::fs::write(&lower_jpg, b"lowercase standalone jpg")?;
    e.core
        .library
        .as_mut()
        .unwrap()
        .session
        .catalog_mut_for_tests()
        .add_folder_with(&photos_dir, &sep)?;
    e.core.library.as_mut().unwrap().refresh()?;
    if let Some(lower_id) = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .photos()
        .iter()
        .find(|p| p.filename == "IMG_1.jpg")
        .map(|p| p.id)
    {
        let catalog = e
            .core
            .library
            .as_ref()
            .unwrap()
            .session
            .catalog()
            .location()
            .clone();
        e.edit_in.launched = Some(Vec::new());
        e.edit_in_as(Asking {
            catalog,
            collection: None,
            ids: vec![lower_id],
            plain: vec![(lower_id, lower_jpg)],
            editor: dir.path().to_path_buf(),
            how: How::Copy,
            adjusted: false,
        });
        settle(&mut e);
        let launched_lower: Vec<PathBuf> = e
            .edit_in
            .launched
            .as_ref()
            .unwrap()
            .iter()
            .map(|l| l.1.clone())
            .collect();
        assert_eq!(
            launched_lower,
            [photos_dir.join("IMG_1-Edit-3.jpg")],
            "must skip both IMG_1-Edit.JPG (photo_sidecars) and IMG_1-Edit-2.JPG (photos)"
        );
        assert!(
            e.catalog_photo_at(&launched_lower[0]).is_some(),
            "case-differing Edit In derivative must be added to the catalog"
        );
    }
    let _ = ids;
    Ok(())
}
