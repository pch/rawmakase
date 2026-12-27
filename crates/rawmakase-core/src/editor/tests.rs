//! The editor as an app drives it, on color-chart DNGs.
use super::*;
use crate::RawDefaults;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

fn chart(name: &str) -> PathBuf {
    Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join(format!("../../tests/corpus/charts/{name}"))
}

const A: &str = "synthetic-d65.dng";
const B: &str = "canon-eos-r100-d65.dng";

fn context() -> Context {
    Context::builder().build().unwrap()
}

/// An editor whose render thread sends each frame's revision on the channel
/// it returns.
fn editor() -> (Editor, Defaults, mpsc::Receiver<u64>) {
    let ctx = context();
    let (editor, renders) = Editor::new(&ctx);
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut renders = renders;
        renders.run(|rendered| {
            if let Rendered::Frame { tag, frame, .. } = rendered
                && !frame.is_draft()
            {
                let _ = tx.send(tag);
            }
        })
    });
    let defaults = ctx.raw_defaults(&RawDefaults::default());
    (editor, defaults, rx)
}

fn open(editor: &Editor, defaults: &Defaults, name: &str) -> Opened {
    let key = editor.ask();
    editor.open(key, chart(name), defaults, None).unwrap()
}

fn shown(editor: &Editor) -> Option<PhotoKey> {
    editor.read_shown(|current| current.key())
}

#[test]
fn an_editor_is_shared_between_threads() {
    fn shared<T: Send + Sync>() {}
    shared::<Editor>();
    fn sent<T: Send>() {}
    sent::<Renders>();
    sent::<Closed>();
}

/// Opens land in the order they were asked, however their threads reach the
/// editor: an older one finishing last is dropped, failed or not.
#[test]
fn opens_are_ordered_as_they_were_asked() {
    let (editor, defaults, _) = editor();
    let p = editor.ask();
    let q = editor.ask();
    assert!(p < q);
    let opened = editor.open(q, chart(B), &defaults, None).unwrap();
    assert!(opened.replaced.is_none());
    for path in [chart(A), PathBuf::from("/nonexistent/photo.dng")] {
        let late = editor.open(p, path, &defaults, None).unwrap_err();
        assert_eq!(late.kind(), ErrorKind::Cancelled, "{late:#}");
    }
    assert_eq!(shown(&editor), Some(q));
}

/// Asking for a photo cancels the open still under way: its decode stops.
#[test]
fn asking_for_another_photo_cancels_the_open_under_way() {
    let (editor, defaults, _) = editor();
    let p = editor.ask();
    let flag = editor.state().asked.as_ref().unwrap().1.clone();
    let _q = editor.ask();
    assert!(flag.load(Ordering::Relaxed));
    let late = editor.open(p, chart(A), &defaults, None).unwrap_err();
    assert_eq!(late.kind(), ErrorKind::Cancelled);
}

#[test]
fn a_failed_open_changes_nothing() {
    let (editor, defaults, frames) = editor();
    editor.set_view(View::Fit(64));
    let a = open(&editor, &defaults, A);
    let missing = editor.ask();
    let failed = editor
        .open(missing, "/nonexistent/photo.dng", &defaults, None)
        .unwrap_err();
    assert_ne!(failed.kind(), ErrorKind::Cancelled);
    assert_eq!(shown(&editor), Some(a.key));
    let revision = editor
        .edit(a.key, Gesture::Released, |photo, recipe| {
            photo.set(recipe, Parameter::Exposure, 0.5)
        })
        .unwrap()
        .revision;
    while frames.recv_timeout(Duration::from_secs(60)).unwrap() != revision {}
}

/// A stored edit opens with nothing to save, and a reset goes to what the
/// photo starts from, not to the edit it opened with.
#[test]
fn a_stored_edit_opens_clean_and_resets_to_the_photos_start() {
    let (editor, defaults, _) = editor();
    let key = editor.ask();
    let photo = context().open(chart(A), Cancel::NEVER).unwrap();
    let mut stored = photo.starting_recipe(&defaults).unwrap().recipe;
    let start = photo.value(&stored, Parameter::Exposure);
    photo.set(&mut stored, Parameter::Exposure, 1.5).unwrap();
    editor.open(key, chart(A), &defaults, Some(stored)).unwrap();
    let exposure = |e: &Editor| {
        e.read(shown(e).unwrap(), |c| {
            c.photo().value(c.session().recipe(), Parameter::Exposure)
        })
        .unwrap()
    };
    assert_eq!(exposure(&editor), 1.5);
    assert!(
        !editor
            .read(shown(&editor).unwrap(), |c| c
                .session()
                .has_unsaved_changes())
            .unwrap()
    );
    editor.reset(key, Parameter::Exposure).unwrap();
    assert_eq!(exposure(&editor), start);
    assert!(
        editor
            .read(shown(&editor).unwrap(), |c| c.session().can_undo())
            .unwrap()
    );
}

/// A call naming a photo that was replaced changes nothing of the one shown.
#[test]
fn a_call_for_a_replaced_photo_changes_nothing() {
    let (editor, defaults, _) = editor();
    let a = open(&editor, &defaults, A);
    let b = open(&editor, &defaults, B);
    let before = editor
        .read(shown(&editor).unwrap(), |c| c.session().recipe().clone())
        .unwrap();
    let not_open = |r: Result<()>| assert_eq!(r.unwrap_err().kind(), ErrorKind::NotOpen);
    not_open(
        editor
            .edit(a.key, Gesture::Released, |photo, recipe| {
                photo.set(recipe, Parameter::Exposure, 1.)
            })
            .map(|_| ()),
    );
    not_open(editor.reset(a.key, Parameter::Exposure).map(|_| ()));
    not_open(editor.undo(a.key).map(|_| ()));
    not_open(editor.redo(a.key).map(|_| ()));
    not_open(editor.snapshot(a.key).map(|_| ()));
    let mut written = false;
    not_open(
        editor
            .save(a.key, |_| {
                written = true;
                Ok::<(), String>(())
            })
            .map(|_| ()),
    );
    assert!(!written);
    editor.release(a.key);
    not_open(editor.close(a.key).map(|_| ()));
    let session = |c: &Current<'_>| {
        (
            c.session().recipe().clone(),
            c.session().can_undo(),
            c.session().has_unsaved_changes(),
        )
    };
    assert_eq!(editor.read(b.key, session).unwrap(), (before, false, false));
    assert_eq!(shown(&editor), Some(b.key));
}

/// The photo replaced is handed back with what was done to it while the next
/// one opened, a drag still held ended as its step.
#[test]
fn the_photo_replaced_is_handed_back_with_its_edit() {
    let (editor, defaults, _) = editor();
    let a = open(&editor, &defaults, A);
    let next = editor.ask();
    editor
        .edit(a.key, Gesture::Released, |photo, recipe| {
            photo.set(recipe, Parameter::Exposure, 0.5)
        })
        .unwrap()
        .value
        .unwrap();
    editor
        .edit(a.key, Gesture::Held, |photo, recipe| {
            photo.set(recipe, Parameter::Exposure, 1.)
        })
        .unwrap()
        .value
        .unwrap();
    let opened = editor.open(next, chart(B), &defaults, None).unwrap();
    let mut closed = opened.replaced.unwrap();
    assert_eq!(closed.key, a.key);
    assert!(closed.session.has_unsaved_changes());
    assert!(closed.session.undo());
    assert_eq!(
        closed
            .photo
            .value(closed.session.recipe(), Parameter::Exposure),
        0.5
    );
    let closed = editor.close(opened.key).unwrap();
    assert!(!closed.session.has_unsaved_changes());
    assert_eq!(shown(&editor), None);
}

/// A photo isn't let go of in the middle of its save: the next photo waits
/// for the write, and the edit handed back has no save under way.
#[test]
fn a_photo_is_replaced_only_between_saves() {
    let (editor, defaults, _) = editor();
    let a = open(&editor, &defaults, A);
    editor
        .edit(a.key, Gesture::Released, |photo, recipe| {
            photo.set(recipe, Parameter::Exposure, 0.5)
        })
        .unwrap()
        .value
        .unwrap();
    let (started, wait) = (mpsc::channel(), mpsc::channel::<()>());
    let saving = {
        let editor = editor.clone();
        std::thread::spawn(move || {
            editor
                .save(a.key, |_| {
                    started.0.send(()).unwrap();
                    wait.1.recv().unwrap();
                    Ok::<(), String>(())
                })
                .unwrap()
        })
    };
    started.1.recv().unwrap();
    let next = editor.ask();
    let opening = {
        let editor = editor.clone();
        std::thread::spawn(move || editor.open(next, chart(B), &defaults, None).unwrap())
    };
    std::thread::sleep(Duration::from_millis(500));
    assert!(!opening.is_finished(), "the photo was replaced mid-write");
    assert_eq!(shown(&editor), Some(a.key));
    wait.0.send(()).unwrap();
    saving.join().unwrap().unwrap();
    let closed = opening.join().unwrap().replaced.unwrap();
    assert!(!closed.session.has_unsaved_changes());
}

/// A save writes the recipe as it is when its turn comes; an edit made
/// during the write still needs saving; a failed write is the app's own
/// error and stays the session's.
#[test]
fn saves_keep_what_changed_during_the_write_and_their_failure() {
    let (editor, defaults, _) = editor();
    let a = open(&editor, &defaults, A);
    editor
        .edit(a.key, Gesture::Released, |photo, recipe| {
            photo.set(recipe, Parameter::Exposure, 0.5)
        })
        .unwrap()
        .value
        .unwrap();
    let mut written = None;
    editor
        .save(a.key, |recipe| {
            written = Some(recipe.clone());
            editor
                .edit(a.key, Gesture::Released, |photo, recipe| {
                    photo.set(recipe, Parameter::Exposure, 1.)
                })
                .unwrap()
                .value
                .unwrap();
            Ok::<(), String>(())
        })
        .unwrap()
        .unwrap();
    let photo = editor
        .read(shown(&editor).unwrap(), |c| c.photo().clone())
        .unwrap();
    assert_eq!(photo.value(&written.unwrap(), Parameter::Exposure), 0.5);
    assert!(
        editor
            .read(shown(&editor).unwrap(), |c| c
                .session()
                .has_unsaved_changes())
            .unwrap()
    );
    #[derive(Debug, PartialEq)]
    struct Full;
    impl std::fmt::Display for Full {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("disk full")
        }
    }
    assert_eq!(editor.save(a.key, |_| Err(Full)).unwrap(), Err(Full));
    let error = editor.read(a.key, |c| c.session().save_error().map(str::to_owned));
    assert_eq!(error.unwrap().as_deref(), Some("disk full"));
    editor.save(a.key, |_| Ok::<(), Full>(())).unwrap().unwrap();
    assert!(
        !editor
            .read(shown(&editor).unwrap(), |c| c
                .session()
                .has_unsaved_changes())
            .unwrap()
    );
}

/// Nothing renders before there is a view; the same view again submits
/// nothing; revisions rise across photos and are what the frames carry.
#[test]
fn renders_follow_the_view_and_carry_the_revision() {
    let (editor, defaults, frames) = editor();
    let a = open(&editor, &defaults, A);
    assert!(frames.recv_timeout(Duration::from_millis(300)).is_err());
    editor.set_view(View::Fit(64));
    let first = frames.recv_timeout(Duration::from_secs(60)).unwrap();
    let same = editor.state().revision;
    editor.set_view(View::Fit(64));
    assert_eq!(editor.state().revision, same);
    let flag = editor.state().renders.clone();
    let b = open(&editor, &defaults, B);
    assert!(
        flag.load(Ordering::Relaxed),
        "the old photo's renders cancelled"
    );
    assert!(b.revision > first);
    let revision = editor
        .edit(b.key, Gesture::Released, |photo, recipe| {
            photo.set(recipe, Parameter::Exposure, 0.5)
        })
        .unwrap()
        .revision;
    assert!(revision > b.revision);
    while frames.recv_timeout(Duration::from_secs(60)).unwrap() != revision {}
    let _ = a;
}

/// Dropping the last editor ends the render thread's loop.
#[test]
fn dropping_the_editor_ends_its_renders() {
    let (editor, renders) = Editor::new(&context());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut renders = renders;
        renders.run(|_| {});
        tx.send(()).unwrap();
    });
    let clone = editor.clone();
    drop(editor);
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    drop(clone);
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
}

/// A panic in an app's closure leaves the editor usable.
#[test]
fn a_panic_in_a_closure_leaves_the_editor_usable() {
    let (editor, defaults, _) = editor();
    let a = open(&editor, &defaults, A);
    let panicked = std::panic::catch_unwind(AssertUnwindSafe(|| {
        editor.edit(a.key, Gesture::Released, |_, _| panic!("the app's bug"))
    }));
    assert!(panicked.is_err());
    let panicked = std::panic::catch_unwind(AssertUnwindSafe(|| {
        editor.read(shown(&editor).unwrap(), |_| panic!("the app's bug"))
    }));
    assert!(panicked.is_err());
    editor
        .edit(a.key, Gesture::Released, |photo, recipe| {
            photo.set(recipe, Parameter::Exposure, 0.5)
        })
        .unwrap()
        .value
        .unwrap();
    editor
        .save(a.key, |_| Ok::<(), String>(()))
        .unwrap()
        .unwrap();
}

use std::panic::AssertUnwindSafe;

/// A change that changes nothing renders nothing new, and the same view
/// again neither; both give the last revision. A read of a photo replaced
/// is refused.
#[test]
fn what_changes_nothing_renders_nothing() {
    let (editor, defaults, _) = editor();
    let first = editor.set_view(View::Fit(64));
    assert_eq!(editor.set_view(View::Fit(64)), first);
    let a = open(&editor, &defaults, A);
    let Edited {
        value: set,
        revision,
        ..
    } = editor
        .edit(a.key, Gesture::Released, |photo, recipe| {
            photo.set(recipe, Parameter::Exposure, 99.)
        })
        .unwrap();
    assert!(set.is_err());
    assert_eq!(revision, a.revision);
    let reset = editor.reset(a.key, Parameter::Exposure).unwrap();
    assert_eq!(reset, a.revision);
    assert!(!editor.read(a.key, |c| c.session().can_undo()).unwrap());
    let b = open(&editor, &defaults, B);
    let late = editor.read(a.key, |_| ()).unwrap_err();
    assert_eq!(late.kind(), ErrorKind::NotOpen);
    assert_eq!(shown(&editor), Some(b.key));
}

/// The photo handed back is saved as the editor saves: once, when it has
/// changes, and its failure kept.
#[test]
fn a_photo_handed_back_saves_its_edit() {
    let (editor, defaults, _) = editor();
    let a = open(&editor, &defaults, A);
    let mut closed = editor.close(a.key).unwrap();
    let mut writes = 0;
    closed
        .save(|_| {
            writes += 1;
            Ok::<(), String>(())
        })
        .unwrap();
    assert_eq!(writes, 0, "nothing to save");
    let b = open(&editor, &defaults, B);
    editor
        .edit(b.key, Gesture::Released, |photo, recipe| {
            photo.set(recipe, Parameter::Exposure, 0.5)
        })
        .unwrap()
        .value
        .unwrap();
    let mut closed = editor.close(b.key).unwrap();
    assert_eq!(closed.save(|_| Err("disk full")), Err("disk full"));
    assert_eq!(closed.session.save_error(), Some("disk full"));
    closed
        .save(|recipe| {
            assert_eq!(closed_exposure(recipe), 0.5);
            writes += 1;
            Ok::<(), String>(())
        })
        .unwrap();
    assert_eq!(writes, 1);
    assert!(!closed.session.has_unsaved_changes());
}

fn closed_exposure(recipe: &Recipe) -> f32 {
    context()
        .open(chart(B), Cancel::NEVER)
        .unwrap()
        .value(recipe, Parameter::Exposure)
}

/// A change that panics after changing the recipe leaves it as it was: the
/// change worked on a copy.
#[test]
fn a_change_that_panics_changes_nothing() {
    let (editor, defaults, _) = editor();
    let a = open(&editor, &defaults, A);
    let before = editor
        .read(a.key, |c| c.session().recipe().clone())
        .unwrap();
    let panicked = std::panic::catch_unwind(AssertUnwindSafe(|| {
        editor.edit(a.key, Gesture::Released, |photo, recipe| {
            photo.set(recipe, Parameter::Exposure, 1.).unwrap();
            panic!("the app's bug");
        })
    }));
    assert!(panicked.is_err());
    let after = editor
        .read(a.key, |c| c.session().recipe().clone())
        .unwrap();
    assert_eq!(after, before);
    let unsaved = editor.read(a.key, |c| c.session().has_unsaved_changes());
    assert!(!unsaved.unwrap());
}

/// A render thread whose callback panicked can run the loop again: the next
/// change renders.
#[test]
fn a_render_loop_goes_on_after_its_callback_panicked() {
    let ctx = context();
    let (editor, mut renders) = Editor::new(&ctx);
    let (tx, rx) = mpsc::channel();
    let (restarted, restart) = mpsc::channel();
    std::thread::spawn(move || {
        let mut first = true;
        loop {
            let ran = std::panic::catch_unwind(AssertUnwindSafe(|| {
                renders.run(|rendered| {
                    if std::mem::take(&mut first) {
                        panic!("the app's bug");
                    }
                    if let Rendered::Frame { tag, frame, .. } = rendered
                        && !frame.is_draft()
                    {
                        let _ = tx.send(tag);
                    }
                })
            }));
            if ran.is_ok() {
                return;
            }
            let _ = restarted.send(());
        }
    });
    let defaults = ctx.raw_defaults(&RawDefaults::default());
    editor.set_view(View::Fit(64));
    let a = open(&editor, &defaults, A);
    restart.recv_timeout(Duration::from_secs(60)).unwrap();
    let revision = editor
        .edit(a.key, Gesture::Released, |photo, recipe| {
            photo.set(recipe, Parameter::Exposure, 0.5)
        })
        .unwrap()
        .revision;
    while rx.recv_timeout(Duration::from_secs(60)).unwrap() != revision {}
}

/// Auto measured on a snapshot's decode, off the editor's lock, is set only
/// while the recipe is still the snapshot's: an edit made meanwhile is kept.
#[test]
fn auto_on_a_snapshot_keeps_an_edit_made_meanwhile() {
    let (editor, defaults, _) = editor();
    let a = open(&editor, &defaults, A);
    let auto = |snapshot: &Snapshot| {
        snapshot
            .photo()
            .auto_tone(snapshot.recipe(), snapshot.image(), Cancel::NEVER)
            .unwrap()
    };
    let apply = |snapshot: &Snapshot, measured: Recipe| {
        editor
            .edit(a.key, Gesture::Released, |_, recipe| {
                if recipe == snapshot.recipe() {
                    *recipe = measured;
                }
            })
            .unwrap()
    };
    let snapshot = editor.snapshot(a.key).unwrap();
    let start = snapshot.recipe().clone();
    let measured = auto(&snapshot);
    assert_ne!(measured, start, "Auto changes the chart");
    apply(&snapshot, measured.clone());
    let shown = editor.read(a.key, |c| c.session().recipe().clone());
    assert_eq!(shown.unwrap(), measured);
    // One step: one Undo goes back to where it started.
    assert!(editor.undo(a.key).unwrap().is_some());
    // Measured on a snapshot, then the photo edited before the result lands.
    let snapshot = editor.snapshot(a.key).unwrap();
    assert_eq!(*snapshot.recipe(), start);
    let measured = auto(&snapshot);
    editor
        .edit(a.key, Gesture::Released, |photo, recipe| {
            photo.set(recipe, Parameter::Exposure, 0.25)
        })
        .unwrap()
        .value
        .unwrap();
    let edited = editor
        .read(a.key, |c| c.session().recipe().clone())
        .unwrap();
    assert_ne!(edited, measured);
    apply(&snapshot, measured);
    let shown = editor.read(a.key, |c| c.session().recipe().clone());
    assert_eq!(shown.unwrap(), edited);
}
