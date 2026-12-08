//! Merge to Panorama's lifecycle in the editor, with stubs in place of the
//! solve and the stitch: what the window shows and lets start, what is
//! added, stacked and shown, and how every other ending leaves the catalog
//! and the busy state.
use super::*;
use crate::app::testing::editor_with_catalog;
use crate::camera_data::Demosaic;
use crate::model::recipe::Recipe;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Out of the order they were taken in: the window sorts them.
const NAMES: [&str; 4] = ["IMG_3.CR3", "IMG_1.CR3", "IMG_4.CR3", "IMG_2.CR3"];

/// A solve that reads the photos' identities and lays out a row of them,
/// with brackets when HDR is asked for, after `before`.
fn solving(
    before: impl Fn(&Options, Cancel<'_>) -> Result<()> + Send + Sync + 'static,
) -> SolveStub {
    Arc::new(move |paths, options, cancel| {
        before(options, cancel)?;
        let names: Vec<String> = paths.iter().map(|p| file_name(p)).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        Ok(Solved {
            inputs: paths
                .iter()
                .map(|p| rawmakase_hdr_merge::FrameInput::read(p))
                .collect::<Result<_, _>>()?,
            solution: rawmakase_pano::test_support::row(&names, options.hdr),
        })
    })
}

/// A stitch that publishes a file beside the first photo, after `before`.
fn publishing(before: impl Fn(Cancel<'_>) -> Result<()> + Send + Sync + 'static) -> Stub {
    Arc::new(move |job, cancel| {
        before(cancel)?;
        let first = &job.sources[0];
        let stem = first.file_stem().unwrap().to_string_lossy();
        let path = first.with_file_name(format!("{stem}-Pano.dng"));
        std::fs::write(&path, b"fixture")?;
        Ok(Published {
            path,
            recipe: Recipe {
                crop: [0.05, 0.1, 0.95, 0.9],
                ..Default::default()
            },
            notes: Vec::new(),
        })
    })
}

/// Waits for `cancel`, as a real solve or stitch stops at its next check;
/// sets `seen` when it did.
fn until_cancelled(cancel: Cancel<'_>, seen: &AtomicBool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !cancel.is_cancelled() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    seen.store(cancel.is_cancelled(), Ordering::SeqCst);
    Err(rawmakase_pano::Error::Cancelled.into())
}

/// Delivers events, as frames do, until `done` holds.
fn pump(e: &mut Editor, what: &str, done: impl Fn(&Editor) -> bool) {
    let ctx = e.context.clone();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(e) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
        e.events(&ctx);
        e.add_stitched();
    }
    assert!(done(e), "{what} never happened");
}

fn solved(e: &Editor) -> bool {
    e.merge_pano
        .dialog
        .as_ref()
        .is_some_and(|d| !matches!(d.solve, Solve::Solving { .. }))
}

/// Opens the window on every photo and waits for its solve.
fn open(e: &mut Editor, ids: &[PhotoId], solve: SolveStub) {
    e.merge_pano.solve_stub = Some(solve);
    e.open_merge_pano(ids.to_vec());
    pump(e, "the solve", solved);
}

/// Merges what the window shows, with Create Stack and Open after Merge as
/// given.
fn merge(e: &mut Editor, stack: bool, open: bool, stub: Stub) {
    e.merge_pano.stub = Some(stub);
    let mut dialog = e.merge_pano.dialog.take().expect("the window is open");
    dialog.stack = stack;
    dialog.open = open;
    e.start_merge_pano(dialog);
    assert!(e.merge_pano.running.is_some(), "{}", e.core.messages.line());
}

/// Delivers events until the stitch has ended, and checks it left nothing
/// busy.
fn settle(e: &mut Editor) {
    pump(e, "the end of the stitch", |e| {
        e.merge_pano.running.is_none()
    });
    assert!(!e.core.activity.is_busy());
    assert_eq!(e.closing_waits_for(), None);
}

fn listed(e: &Editor, name: &str) -> Option<PhotoId> {
    e.core
        .library
        .as_ref()?
        .session
        .photos()
        .iter()
        .find(|p| p.filename == name)
        .map(|p| p.id)
}

#[test]
fn the_window_orders_the_photos_and_merges_once_solved() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    let release = Arc::new(AtomicBool::new(false));
    let wait = release.clone();
    e.merge_pano.solve_stub = Some(solving(move |_, _| {
        while !wait.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }));
    e.open_merge_pano(ids);
    // Sorted by name, as their capture times are the same.
    let names: Vec<String> = e
        .merge_pano
        .dialog_photos()
        .unwrap()
        .iter()
        .map(|id| {
            e.core
                .library
                .as_ref()
                .unwrap()
                .photo(*id)
                .unwrap()
                .filename
                .clone()
        })
        .collect();
    assert_eq!(names, ["IMG_1.CR3", "IMG_2.CR3", "IMG_3.CR3", "IMG_4.CR3"]);
    assert!(!e.merge_pano.can_merge(), "Merge waits for the solve");
    release.store(true, Ordering::SeqCst);
    pump(&mut e, "the solve", solved);
    assert!(e.merge_pano.can_merge());
    Ok(())
}

#[test]
fn a_panorama_is_added_stacked_on_its_photos_and_selected() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    open(&mut e, &ids, solving(|_, _| Ok(())));
    merge(&mut e, true, false, publishing(|_| Ok(())));
    assert_eq!(e.closing_waits_for().as_deref(), Some(MERGE_PANO));
    settle(&mut e);
    let photo = listed(&e, "IMG_1-Pano.dng").expect("the panorama is in the Library");
    let library = e.core.library.as_ref().unwrap();
    assert_eq!(library.selected(), Some(photo));
    let stack = library.photo(photo).unwrap().stack.expect("stacked");
    assert!(stack.is_top());
    assert_eq!(stack.count, 5);
    assert_eq!(e.core.messages.line(), "Merged to Panorama: IMG_1-Pano.dng");
    Ok(())
}

#[test]
fn a_projection_redraws_without_solving_again() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    let solves = Arc::new(AtomicUsize::new(0));
    let counted = solves.clone();
    open(
        &mut e,
        &ids,
        solving(move |_, _| {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }),
    );
    let dialog = e.merge_pano.dialog.as_mut().unwrap();
    let before = dialog.solution().unwrap().projection;
    let other = if before == Projection::Spherical {
        Projection::Cylindrical
    } else {
        Projection::Spherical
    };
    dialog.projection = Some(other);
    reproject(dialog);
    assert_eq!(dialog.solution().unwrap().projection, other);
    assert!(dialog.can_merge());
    assert_eq!(solves.load(Ordering::SeqCst), 1);
    Ok(())
}

/// A Merge refused because the open edit can't be saved leaves the window
/// open with its solve: Merge works once the catalog is free, without
/// solving again.
#[test]
fn a_merge_refused_before_it_starts_keeps_the_window_and_its_solve() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    let solves = Arc::new(AtomicUsize::new(0));
    let counted = solves.clone();
    open(
        &mut e,
        &ids,
        solving(move |_, _| {
            counted.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }),
    );
    // A file operation holds the catalog's writes, so nothing can be saved.
    assert!(e.core.activity.begin_file_change());
    let dialog = e.merge_pano.dialog.take().expect("the window is open");
    e.start_merge_pano(dialog);
    assert!(e.merge_pano.running.is_none());
    assert!(
        e.core.messages.line().contains("couldn't be saved first"),
        "{}",
        e.core.messages.line()
    );
    assert!(e.merge_pano.dialog_open(), "the window stays open");
    assert!(e.merge_pano.can_merge(), "with its solve");
    e.core.activity.finish_file_change();
    merge(&mut e, false, false, publishing(|_| Ok(())));
    settle(&mut e);
    assert_eq!(solves.load(Ordering::SeqCst), 1);
    assert!(listed(&e, "IMG_1-Pano.dng").is_some());
    Ok(())
}

/// The window's picture is stopped once it can't be shown: when HDR solves
/// again, and when Merge closes the window.
#[test]
fn a_new_solve_or_merge_stops_the_picture() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    e.merge_pano.thumbnail_stub = Some(grey(Arc::new(Mutex::new(Vec::new()))));
    let before = e.merge_pano.drawing.id();
    open(&mut e, &ids, solving(|_, _| Ok(())));
    // The solve's event started a picture. Its generation is checked, not
    // whether it is still running, which depends on how fast it is.
    let first = e.merge_pano.drawing.id();
    assert!(first > before && e.merge_pano.drawing.counts(first));
    e.merge_pano.dialog.as_mut().unwrap().hdr = true;
    e.solve_pano();
    assert!(!e.merge_pano.drawing.counts(first), "a new solve stops it");
    pump(&mut e, "the HDR solve", solved);
    let second = e.merge_pano.drawing.id();
    assert!(e.merge_pano.drawing.counts(second));
    merge(&mut e, false, false, publishing(|_| Ok(())));
    assert!(!e.merge_pano.drawing.counts(second), "Merge stops it");
    settle(&mut e);
    Ok(())
}

/// A thumbnail stub that gives every photo a grey thumbnail and records which
/// it was asked for.
fn grey(asked: Arc<Mutex<Vec<String>>>) -> ThumbnailStub {
    Arc::new(move |path| {
        asked.lock().unwrap().push(file_name(path));
        Some(image::RgbImage::from_pixel(
            300,
            200,
            image::Rgb([120, 120, 120]),
        ))
    })
}

#[test]
fn the_solve_is_drawn_from_its_places_thumbnails() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    let asked = Arc::new(Mutex::new(Vec::new()));
    e.merge_pano.thumbnail_stub = Some(grey(asked.clone()));
    // The first solve, without HDR, waits to be replaced: only the HDR
    // solve's thumbnails are read.
    let seen = Arc::new(AtomicBool::new(false));
    e.merge_pano.solve_stub = Some(solving(move |options, cancel| {
        if options.hdr {
            Ok(())
        } else {
            until_cancelled(cancel, &seen)
        }
    }));
    e.open_merge_pano(ids);
    e.merge_pano.dialog.as_mut().unwrap().hdr = true;
    let ctx = e.context.clone();
    e.solve_pano();
    pump(&mut e, "the HDR solve", solved);
    // A bracket's place is drawn from its reference photo alone.
    let mut names = asked.lock().unwrap().clone();
    names.sort();
    assert_eq!(names, ["IMG_1.CR3", "IMG_3.CR3"]);
    // The picture comes from a thread of its own, after the outlines.
    pump(&mut e, "the picture", |e| picture(e).is_some());
    let first = picture(&e).unwrap();
    assert_eq!(first.width.max(first.height), PICTURE_EDGE);
    assert!(first.pixels.iter().any(|p| p == &[120, 120, 120, 255]));
    let dialog = e.merge_pano.dialog.as_mut().unwrap();
    let Solve::Done {
        shown: Ok(shown), ..
    } = &mut dialog.solve
    else {
        panic!("solved");
    };
    assert!(shown.texture(&ctx).is_some());
    // Another projection is drawn again, from the same thumbnails; until it
    // is, the outlines show, not the other projection's picture.
    let other = if shown.solution.projection == Projection::Spherical {
        Projection::Cylindrical
    } else {
        Projection::Spherical
    };
    dialog.projection = Some(other);
    assert!(reproject(dialog));
    assert!(picture(&e).is_none());
    e.draw_pano();
    pump(&mut e, "the picture again", |e| picture(e).is_some());
    let again = picture(&e).unwrap();
    assert!(again != first, "drawn again in {other:?}");
    assert_eq!(asked.lock().unwrap().len(), 2);
    Ok(())
}

/// The picture the open window shows, once stitched.
fn picture(e: &Editor) -> Option<Picture> {
    match &e.merge_pano.dialog.as_ref()?.solve {
        Solve::Done {
            shown: Ok(shown), ..
        } => shown.picture.clone(),
        _ => None,
    }
}

#[test]
fn a_picture_for_an_earlier_projection_is_dropped() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    e.merge_pano.thumbnail_stub = Some(grey(Arc::new(Mutex::new(Vec::new()))));
    open(&mut e, &ids, solving(|_, _| Ok(())));
    let ctx = e.context.clone();
    // The first picture's result is dropped: the projection changed before
    // it arrived, and its own picture replaced it.
    let dialog = e.merge_pano.dialog.as_mut().unwrap();
    dialog.projection = Some(Projection::Perspective);
    assert!(reproject(dialog));
    e.draw_pano();
    pump(&mut e, "the Perspective picture", |e| picture(e).is_some());
    e.events(&ctx);
    let dialog = e.merge_pano.dialog.as_ref().unwrap();
    assert_eq!(
        dialog.solution().unwrap().projection,
        Projection::Perspective
    );
    let drawn = picture(&e).unwrap();
    let canvas = dialog.solution().unwrap().canvas;
    let edge = canvas[0].max(canvas[1]) as f64;
    let expected = (canvas[0] as f64 * f64::from(PICTURE_EDGE) / edge).round() as u32;
    assert_eq!(drawn.width, expected);
    Ok(())
}

#[test]
fn a_thumbnail_that_panics_leaves_a_hole_not_a_failed_solve() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    e.merge_pano.thumbnail_stub = Some(Arc::new(|path| {
        assert!(file_name(path) != "IMG_2.CR3", "a hostile preview");
        Some(image::RgbImage::from_pixel(
            300,
            200,
            image::Rgb([90, 90, 90]),
        ))
    }));
    open(&mut e, &ids, solving(|_, _| Ok(())));
    let dialog = e.merge_pano.dialog.as_ref().unwrap();
    let Solve::Done { frames, .. } = &dialog.solve else {
        panic!("solved");
    };
    assert_eq!(frames.iter().filter(|f| f.is_none()).count(), 1);
    assert!(dialog.can_merge());
    pump(&mut e, "the picture", |e| picture(e).is_some());
    Ok(())
}

#[test]
fn without_thumbnails_the_frames_are_outlined() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    e.merge_pano.thumbnail_stub = Some(Arc::new(|_| None));
    open(&mut e, &ids, solving(|_, _| Ok(())));
    let dialog = e.merge_pano.dialog.as_ref().unwrap();
    let Solve::Done {
        shown: Ok(shown), ..
    } = &dialog.solve
    else {
        panic!("solved");
    };
    assert!(shown.picture.is_none());
    assert_eq!(shown.outlines.len(), 4);
    assert!(dialog.can_merge());
    Ok(())
}

#[test]
fn hdr_solves_again_and_an_older_solve_is_dropped() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    let release = Arc::new(AtomicBool::new(false));
    let wait = release.clone();
    // Without HDR the solve waits to be let go; with HDR it is quick.
    e.merge_pano.solve_stub = Some(solving(move |options, _| {
        while !options.hdr && !wait.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }));
    e.open_merge_pano(ids);
    e.merge_pano.dialog.as_mut().unwrap().hdr = true;
    e.solve_pano();
    pump(&mut e, "the HDR solve", solved);
    release.store(true, Ordering::SeqCst);
    // The first solve's result comes, and is not the one shown.
    let ctx = e.context.clone();
    let deadline = Instant::now() + Duration::from_millis(300);
    while Instant::now() < deadline {
        e.events(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    let dialog = e.merge_pano.dialog.as_ref().unwrap();
    assert!(matches!(dialog.solve, Solve::Done { hdr: true, .. }));
    assert!(dialog.brackets.is_some(), "a row with brackets");
    assert!(dialog.can_merge());
    Ok(())
}

#[test]
fn closing_the_window_cancels_its_solve() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    let seen = Arc::new(AtomicBool::new(false));
    let flag = seen.clone();
    e.merge_pano.solve_stub = Some(solving(move |_, cancel| until_cancelled(cancel, &flag)));
    e.open_merge_pano(ids);
    e.merge_pano.close_dialog();
    for thread in e.merge_pano.solve_threads.drain(..) {
        thread.join().unwrap();
    }
    assert!(seen.load(Ordering::SeqCst), "the solve saw its cancel");
    // Its result, cancelled, opens nothing again.
    let ctx = e.context.clone();
    e.events(&ctx);
    assert!(!e.merge_pano.dialog_open());
    Ok(())
}

#[test]
fn a_failed_solve_says_why_and_merge_stays_off() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    open(
        &mut e,
        &ids,
        solving(|_, _| Err(rawmakase_pano::Error::NoOverlap(vec!["IMG_3.CR3".into()]).into())),
    );
    let dialog = e.merge_pano.dialog.as_ref().unwrap();
    let Solve::Failed(why) = &dialog.solve else {
        panic!("the solve failed");
    };
    assert!(why.contains("IMG_3.CR3"), "{why}");
    assert!(!dialog.can_merge());
    Ok(())
}

#[test]
fn a_cancelled_stitch_publishes_and_adds_nothing() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    open(&mut e, &ids, solving(|_, _| Ok(())));
    let seen = Arc::new(AtomicBool::new(false));
    let flag = seen.clone();
    merge(
        &mut e,
        false,
        false,
        Arc::new(move |_, cancel| {
            until_cancelled(cancel, &flag)?;
            unreachable!()
        }),
    );
    e.cancel_merge_pano();
    assert!(e.merge_pano.running.is_none());
    assert_eq!(e.core.messages.line(), "Merge to Panorama cancelled");
    e.merge_pano.thread.take().unwrap().join().unwrap();
    assert!(seen.load(Ordering::SeqCst));
    let ctx = e.context.clone();
    e.events(&ctx);
    assert_eq!(listed(&e, "IMG_1-Pano.dng"), None);
    assert!(!e.core.activity.is_busy());
    Ok(())
}

#[test]
fn a_failed_stitch_adds_nothing_and_says_why() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    open(&mut e, &ids, solving(|_, _| Ok(())));
    merge(
        &mut e,
        false,
        false,
        Arc::new(|_, _| anyhow::bail!("the disk is full")),
    );
    settle(&mut e);
    assert_eq!(
        e.core.messages.line(),
        "Merge to Panorama: the disk is full"
    );
    assert_eq!(listed(&e, "IMG_1-Pano.dng"), None);
    Ok(())
}

#[test]
fn a_stitch_that_panics_ends_and_clears_busy() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    open(&mut e, &ids, solving(|_, _| Ok(())));
    merge(&mut e, false, false, Arc::new(|_, _| panic!("a bug")));
    settle(&mut e);
    assert!(
        e.core.messages.line().starts_with("Merge to Panorama:"),
        "{}",
        e.core.messages.line()
    );
    Ok(())
}

#[test]
fn quitting_cancels_the_solve_and_the_stitch() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    open(&mut e, &ids, solving(|_, _| Ok(())));
    let seen = Arc::new(AtomicBool::new(false));
    let flag = seen.clone();
    merge(
        &mut e,
        false,
        false,
        Arc::new(move |_, cancel| {
            until_cancelled(cancel, &flag)?;
            unreachable!()
        }),
    );
    let waited = task::wait_for(e.merge_pano.stop(), Duration::from_secs(10));
    assert_eq!(waited.detached, 0, "the threads stopped in time");
    assert!(seen.load(Ordering::SeqCst));
    assert!(!e.merge_pano.running());
    assert!(!e.merge_pano.dialog_open());
    Ok(())
}

#[test]
fn the_window_says_why_photos_cant_be_a_panorama() {
    let one = [("A.CR3", Path::new("/p/A.CR3"))];
    assert_eq!(
        problem(&one, &[None]).as_deref(),
        Some("A panorama needs two photos or more.")
    );
    let twice = [
        ("A.CR3", Path::new("/p/A.CR3")),
        ("A.CR3", Path::new("/p/A.CR3")),
    ];
    assert!(
        problem(&twice, &[None, None])
            .unwrap()
            .contains("chosen twice")
    );
    let two = [
        ("A.CR3", Path::new("/p/A.CR3")),
        ("B.CR3", Path::new("/p/B.CR3")),
    ];
    let cameras = [Some("Canon EOS R5".into()), Some("Nikon Z 8".into())];
    assert!(
        problem(&two, &cameras)
            .unwrap()
            .contains("more than one camera")
    );
    assert_eq!(problem(&two, &[Some("Canon EOS R5".into()), None]), None);
}

#[test]
fn the_window_merges_nothing_once_another_catalog_is_open() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    open(&mut e, &ids, solving(|_, _| Ok(())));
    let (_other_dir, other, _) = editor_with_catalog(&["X.CR3", "Y.CR3"])?;
    let mut other = other;
    e.core.library = other.core.library.take();
    e.merge_pano.stub = Some(publishing(|_| Ok(())));
    let dialog = e.merge_pano.dialog.take().unwrap();
    e.start_merge_pano(dialog);
    assert!(e.merge_pano.running.is_none());
    assert!(
        e.core
            .messages
            .line()
            .contains("another catalog is open now"),
        "{}",
        e.core.messages.line()
    );
    Ok(())
}

#[test]
fn a_failed_hdr_solve_leaves_hdr_to_turn_off_again() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    // With HDR the solve fails; without it, it works.
    open(
        &mut e,
        &ids,
        solving(|options, _| {
            if options.hdr {
                anyhow::bail!("the brackets don't agree")
            }
            Ok(())
        }),
    );
    e.merge_pano.dialog.as_mut().unwrap().brackets = Some("2 places have 2 exposures".into());
    e.merge_pano.dialog.as_mut().unwrap().hdr = true;
    e.solve_pano();
    pump(&mut e, "the HDR solve", solved);
    let dialog = e.merge_pano.dialog.as_ref().unwrap();
    assert!(matches!(dialog.solve, Solve::Failed(_)));
    assert!(!dialog.can_merge());
    // Merge exposures (HDR) is still offered, with what was found before.
    assert!(dialog.brackets.is_some());
    e.merge_pano.dialog.as_mut().unwrap().hdr = false;
    e.solve_pano();
    pump(&mut e, "the solve without HDR", solved);
    assert!(e.merge_pano.can_merge());
    Ok(())
}

#[test]
fn a_photo_changed_since_the_solve_stops_merge_before_stitching() -> Result<()> {
    let (_dir, mut e, ids) = editor_with_catalog(&NAMES)?;
    open(&mut e, &ids, solving(|_, _| Ok(())));
    let first = e.merge_pano.dialog.as_ref().unwrap().sources[0].clone();
    std::fs::write(&first, b"edited elsewhere, and longer than it was")?;
    let stitched = Arc::new(AtomicBool::new(false));
    let flag = stitched.clone();
    merge(
        &mut e,
        false,
        false,
        publishing(move |_| {
            flag.store(true, Ordering::SeqCst);
            Ok(())
        }),
    );
    settle(&mut e);
    assert!(!stitched.load(Ordering::SeqCst), "nothing was stitched");
    assert_eq!(
        e.core.messages.line(),
        "Merge to Panorama: IMG_1.CR3 changed since the window solved it. Open Merge to \
         Panorama again."
    );
    assert_eq!(listed(&e, "IMG_1-Pano.dng"), None);
    Ok(())
}

/// The window as a shot sets it: `count` photos, solved as `solve` says.
fn shot_dialog(count: usize, solve: impl FnOnce(&[String]) -> Solve) -> Dialog {
    let names: Vec<String> = (0..count)
        .map(|i| format!("407A{}.CR3", 6200 + i))
        .collect();
    let solve = solve(&names);
    Dialog {
        catalog: CatalogLocation::File("/shots/Photos.rawmakase".into()),
        photos: (1..=names.len() as i64).map(PhotoId).collect(),
        sources: names
            .iter()
            .map(|n| PathBuf::from("/shots").join(n))
            .collect(),
        active: PhotoId(1),
        problem: None,
        solve,
        projection: None,
        hdr: false,
        brackets: None,
        auto_crop: true,
        stack: false,
        open: true,
    }
}

/// A made-up thumbnail for the shots, the same in every place: a dusk sky
/// over a dark band of ground, so the picture's seams and edges show.
fn dusk(width: u32, height: u32) -> Thumbnail {
    let pixels = (0..height)
        .flat_map(|y| {
            let t = y as f32 / height as f32;
            (0..width).map(move |_| {
                if t > 0.72 {
                    [38, 36, 44]
                } else {
                    let s = t / 0.72;
                    let mix = |a: f32, b: f32| (a + (b - a) * s) as u8;
                    [mix(52., 236.), mix(86., 150.), mix(160., 96.)]
                }
            })
        })
        .collect();
    Thumbnail {
        width,
        height,
        pixels,
    }
}

fn shot_solved(names: &[String], brackets: bool, hdr: bool) -> Solve {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let solution = rawmakase_pano::test_support::row(&names, brackets);
    let frames: Vec<_> = solution
        .positions
        .iter()
        .map(|_| Some(dusk(480, 320)))
        .collect();
    let mut shown = Shown::of(&solution, None);
    if let Ok(shown) = &mut shown {
        shown.picture = shown.solution.picture(&frames, PICTURE_EDGE, Cancel::NEVER);
    }
    Solve::Done {
        hdr,
        demosaic: Demosaic::default(),
        shown,
        frames: Arc::new(frames),
        solved: Box::new(Solved {
            inputs: Vec::new(),
            solution,
        }),
        projection: None,
    }
}

/// The shown solve's picture stitched here, as its thread would.
fn draw_now(d: &mut Dialog) {
    if let Solve::Done {
        frames,
        shown: Ok(shown),
        ..
    } = &mut d.solve
    {
        shown.picture = shown.solution.picture(frames, PICTURE_EDGE, Cancel::NEVER);
    }
}

/// A shot's name and the window it draws.
type ShotState = (&'static str, fn() -> Dialog);

/// Merge to Panorama's window in each state, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]): solving, ready, with brackets found and HDR
/// on, Perspective chosen, a solve that failed, and photos the catalog
/// already refuses.
#[test]
fn shots_of_merge_to_panorama() {
    use crate::app::ui::shots::shot;
    let size = egui::vec2(760., 640.);
    let states: [ShotState; 6] = [
        (
            "merge-pano-solving",
            (|| {
                shot_dialog(61, |_| Solve::Solving {
                    generation: 1,
                    hdr: false,
                    demosaic: Demosaic::default(),
                    progress: Arc::new(Mutex::new(Some(Stage::Decode(27)))),
                })
            }),
        ),
        (
            "merge-pano-ready",
            (|| shot_dialog(12, |n| shot_solved(n, false, false))),
        ),
        (
            "merge-pano-hdr",
            (|| {
                let mut d = shot_dialog(24, |n| shot_solved(n, true, true));
                d.hdr = true;
                d.brackets = Some("12 places have 2 exposures".into());
                d.stack = true;
                d
            }),
        ),
        (
            "merge-pano-perspective",
            (|| {
                let mut d = shot_dialog(5, |n| shot_solved(n, false, false));
                d.projection = Some(Projection::Perspective);
                reproject(&mut d);
                draw_now(&mut d);
                d
            }),
        ),
        (
            "merge-pano-failed",
            (|| {
                shot_dialog(12, |_| {
                    Solve::Failed(
                        rawmakase_pano::Error::NoOverlap(vec!["407A6207.CR3".into()]).to_string(),
                    )
                })
            }),
        ),
        (
            "merge-pano-problem",
            (|| {
                let mut d = shot_dialog(2, |_| Solve::Failed(String::new()));
                d.problem = Some(
                    "The photos were taken with more than one camera: Canon EOS R5 and Nikon Z 8."
                        .into(),
                );
                d
            }),
        ),
    ];
    for (name, dialog) in states {
        shot(
            name,
            size,
            |e, _| e.merge_pano.dialog = Some(dialog()),
            |e, ctx| e.merge_pano_window(ctx),
        );
    }
}

/// The window on real panorama RAWs, which can't be committed: set
/// `RAWMAKASE_PANORAMA` to a folder of them and run with `--ignored`. The
/// real solve is drawn, and Merge stitches, adds and stacks the panorama
/// with its photos.
#[test]
#[ignore = "needs a folder of real panorama RAWs"]
fn real_photos_solve_stitch_and_stack() -> Result<()> {
    let Ok(folder) = std::env::var("RAWMAKASE_PANORAMA") else {
        return Ok(());
    };
    let dir = tempfile::tempdir()?;
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos)?;
    for entry in std::fs::read_dir(&folder)? {
        let path = entry?.path();
        if crate::storage::is_raw(&path) {
            let copy = photos.join(path.file_name().unwrap());
            std::fs::hard_link(&path, &copy).or_else(|_| std::fs::copy(&path, &copy).map(drop))?;
        }
    }
    let catalog = dir.path().join("Photos.rawmakase");
    crate::catalog::Catalog::create(&catalog)?.add_folder(&photos)?;
    let ctx = egui::Context::default();
    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.set_library(crate::app::library::Library::load(&catalog, ctx)?);
    e.core.module = Module::Library;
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
    // The photos' own thumbnails, made from their files as the Library
    // makes them: tests never read the preview cache.
    e.merge_pano.thumbnail_stub = Some(Arc::new(|path| {
        crate::app::library::thumbnail_of(path, THUMBNAIL_EDGE).ok()
    }));
    let started = Instant::now();
    e.open_merge_pano(ids.clone());
    let deadline = Instant::now() + Duration::from_secs(300);
    let ctx = e.context.clone();
    while !solved(&e) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        e.events(&ctx);
    }
    pump(&mut e, "the picture", |e| picture(e).is_some());
    let dialog = e.merge_pano.dialog.as_ref().expect("the window is open");
    let solution = dialog
        .solution()
        .unwrap_or_else(|| panic!("solved: {:?}", matches!(dialog.solve, Solve::Failed(_))));
    let estimate = solution.crop_estimate();
    eprintln!(
        "Solved in {:.0?}: {}; crop estimate {estimate:?}; brackets {:?}",
        started.elapsed(),
        summary(solution, ids.len()),
        dialog.brackets
    );
    assert!(dialog.can_merge());
    let drawn = picture(&e).expect("drawn from the thumbnails");
    eprintln!("Its picture {} × {}", drawn.width, drawn.height);
    // Another projection, stitched again on the picture's thread.
    let dialog = e.merge_pano.dialog.as_mut().unwrap();
    let auto = dialog.projection;
    let other = if dialog.solution().unwrap().projection == Projection::Spherical {
        Projection::Cylindrical
    } else {
        Projection::Spherical
    };
    let redraw = Instant::now();
    dialog.projection = Some(other);
    assert!(reproject(dialog));
    e.draw_pano();
    pump(&mut e, "the picture again", |e| picture(e).is_some());
    eprintln!("Drawn again in {other:?} in {:.0?}", redraw.elapsed());
    let dialog = e.merge_pano.dialog.as_mut().unwrap();
    dialog.projection = auto;
    reproject(dialog);
    let mut dialog = e.merge_pano.dialog.take().unwrap();
    dialog.stack = true;
    dialog.open = false;
    let stitch = Instant::now();
    e.start_merge_pano(dialog);
    let deadline = Instant::now() + Duration::from_secs(600);
    while e.merge_pano.running.is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        e.events(&ctx);
        e.add_stitched();
    }
    eprintln!(
        "Stitched in {:.0?}: {}",
        stitch.elapsed(),
        e.core.messages.line()
    );
    let first = e
        .core
        .library
        .as_ref()
        .unwrap()
        .session
        .photos()
        .iter()
        .find(|p| p.filename.ends_with("-Pano.dng"))
        .map(|p| p.id)
        .expect("the panorama is in the Library");
    let library = e.core.library.as_ref().unwrap();
    let stack = library.photo(first).unwrap().stack.expect("stacked");
    assert_eq!(stack.count, ids.len() + 1);
    let path = &library.photo(first).unwrap().path;
    let edit = library.session.catalog().load_edit(first, path)?.unwrap();
    eprintln!("Its crop {:?}", edit.recipe.crop);
    assert_ne!(edit.recipe.crop, [0., 0., 1., 1.]);
    Ok(())
}
