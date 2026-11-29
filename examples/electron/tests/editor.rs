//! The editor as the Node addon drives it, on a color-chart DNG: edits by a
//! control's name, the curve, a change of view or photo.
//!
//! Whether a draft comes first is the library's rule, by how long the last
//! frames took, so these tests skip drafts and wait for frames; the render
//! loop's handling of a draft is tested in the library (`RenderLoop`).
use rawmakase_electron::editor::{Config, Editor, Error, Update};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

const SOON: Duration = Duration::from_secs(30);

fn chart() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/charts/synthetic-d65.dng")
}

/// A frame as the tests look at it.
#[derive(Debug, PartialEq)]
struct Frame {
    edit: u32,
    draft: bool,
    edge: u32,
}

fn editor(home: &Path) -> (Editor, Receiver<Frame>) {
    let (frames_tx, frames) = channel();
    let config = Config {
        data_dir: home.join("data"),
        cache_dir: home.join("cache"),
        build_id: "test".into(),
        dxc_dir: None,
        gpu: true,
    };
    let editor = Editor::new(config, move |update| match update {
        Update::Frame {
            edit,
            draft,
            pixels,
            ..
        } => {
            assert_eq!(
                pixels.rgba.len(),
                (pixels.width * pixels.height * 4) as usize
            );
            let edge = pixels.width.max(pixels.height);
            let _ = frames_tx.send(Frame { edit, draft, edge });
        }
        Update::Failed { edit, message } => panic!("edit {edit} failed to render: {message}"),
    })
    .unwrap();
    (editor, frames)
}

/// The next frame of `edit` that is not a draft, skipping what came before it.
fn frame_of(frames: &Receiver<Frame>, edit: u32) -> Frame {
    loop {
        let frame = frames.recv_timeout(SOON).expect("a frame");
        if frame.edit == edit && !frame.draft {
            return frame;
        }
    }
}

fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn a_photo_opens_with_its_controls_and_renders_once_the_view_is_known() {
    let home = tempfile::tempdir().unwrap();
    let (editor, frames) = editor(home.path());
    assert_eq!(json(&editor.describe())["photo"], Value::Null);
    let state = json(&editor.open(&chart(), 1).unwrap());
    assert_eq!(state["photo"]["name"], "synthetic-d65.dng");
    assert_eq!(
        (&state["photo"]["width"], &state["photo"]["height"]),
        (&970.into(), &742.into())
    );
    let names: Vec<&str> = state["controls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|control| control["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "temperature",
            "tint",
            "exposure",
            "contrast",
            "highlights",
            "shadows",
            "whites",
            "blacks"
        ]
    );
    let exposure = &state["controls"][2];
    assert_eq!(
        (
            &exposure["label"],
            &exposure["min"],
            &exposure["max"],
            &exposure["text"]
        ),
        (
            &"Exposure".into(),
            &(-5.0).into(),
            &5.0.into(),
            &"0.00".into()
        )
    );
    assert_eq!(state["controls"][0]["scale"], "reciprocal");
    assert_eq!(state["curve"]["points"], json("[[0.0,0.0],[1.0,1.0]]"));
    let samples = state["curve"]["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 65);
    assert_eq!(
        samples[32],
        json("[0.5,0.5]"),
        "the straight curve, sampled"
    );
    // Nothing renders until the interface says how large the view is.
    assert!(frames.recv_timeout(Duration::from_millis(200)).is_err());
    editor.set_view(400, 1);
    assert_eq!(
        frame_of(&frames, 1),
        Frame {
            edit: 1,
            draft: false,
            edge: 400
        }
    );
}

#[test]
fn edits_cross_as_a_name_and_a_value_and_come_back_as_the_controls_state() {
    let home = tempfile::tempdir().unwrap();
    let (editor, frames) = editor(home.path());
    editor.open(&chart(), 1).unwrap();
    editor.set_view(300, 1);
    let control = json(&editor.set_parameter("exposure", 0.5, false, 2).unwrap());
    assert_eq!(
        (&control["value"], &control["text"]),
        (&0.5.into(), &"+0.50".into())
    );
    let control = json(
        &editor
            .set_parameter("temperature", 4000., false, 3)
            .unwrap(),
    );
    assert_eq!(control["text"], "4000");
    frame_of(&frames, 3);
    let reset = json(&editor.reset_parameter("exposure", 4).unwrap());
    assert_eq!(reset["text"], "0.00");

    let added = json(&editor.curve_insert(0.5, 0.4, 5).unwrap());
    assert_eq!(
        (&added["index"], &added["added"]),
        (&1.into(), &true.into())
    );
    assert_eq!(added["curve"]["points"].as_array().unwrap().len(), 3);
    // A point already at that input is the one to drag.
    let again = json(&editor.curve_insert(0.5, 0.9, 5).unwrap());
    assert_eq!(
        (&again["index"], &again["added"]),
        (&1.into(), &false.into())
    );
    assert_eq!(again["curve"], added["curve"]);
    // A point stays between its neighbours however far it is dragged.
    let moved = json(&editor.curve_move(1, 2., 0.3, false, 6).unwrap());
    let x = moved["points"][1][0].as_f64().unwrap();
    assert!(x > 0.99 && x < 1., "{x}");
    let removed = json(&editor.curve_remove(1, 7).unwrap());
    assert_eq!(removed["points"].as_array().unwrap().len(), 2);
    frame_of(&frames, 7);

    assert!(matches!(
        editor.set_parameter("no such control", 0., false, 8),
        Err(Error::UnknownControl(_))
    ));
    match editor.set_parameter("exposure", 99., false, 8) {
        Err(Error::Library(e)) => assert_eq!(e.kind(), rawmakase_core::ErrorKind::Invalid),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        editor.curve_move(9, 0.5, 0.5, false, 8),
        Err(Error::NoSuchPoint(9))
    ));
    // Reset puts a moved end back too.
    editor.curve_move(0, 0., 0.2, false, 9).unwrap();
    let reset = json(&editor.curve_reset(10).unwrap());
    assert_eq!(reset["points"], serde_json::json!([[0.0, 0.0], [1.0, 1.0]]));
}

/// Undo, Redo and whether there are unsaved changes come from the edit
/// session: a drag is one step once let go, and saving the recipe leaves none.
#[test]
fn history_and_unsaved_changes_cross_from_the_edit_session() {
    let home = tempfile::tempdir().unwrap();
    let (editor, frames) = editor(home.path());
    let state = json(&editor.open(&chart(), 1).unwrap());
    let history = |canundo: bool, canredo: bool, unsaved: bool| serde_json::json!({ "canUndo": canundo, "canRedo": canredo, "unsaved": unsaved });
    assert_eq!(state["history"], history(false, false, false));
    editor.set_view(300, 1);
    // A slider dragged and let go: one step.
    editor.set_parameter("exposure", 0.2, true, 2).unwrap();
    let held = json(&editor.set_parameter("exposure", 0.5, true, 3).unwrap());
    assert_eq!(held["history"], history(true, false, true));
    assert_eq!(json(&editor.release().unwrap()), history(true, false, true));
    // A curve point added and dragged: another.
    editor.curve_insert(0.5, 0.4, 4).unwrap();
    let moved = json(&editor.curve_move(1, 0.5, 0.6, false, 5).unwrap());
    assert_eq!(moved["history"], history(true, false, true));

    let undone = json(&editor.undo(6).unwrap());
    assert_eq!(undone["curve"]["points"].as_array().unwrap().len(), 2);
    assert_eq!(undone["controls"][2]["text"], "+0.50");
    frame_of(&frames, 6);
    let undone = json(&editor.undo(7).unwrap());
    assert_eq!(undone["controls"][2]["text"], "0.00");
    assert_eq!(undone["history"], history(false, true, true));
    let redone = json(&editor.redo(8).unwrap());
    assert_eq!(redone["controls"][2]["text"], "+0.50");
    assert_eq!(redone["history"], history(true, true, true));
    frame_of(&frames, 8);

    let saved = home.path().join("edit.json");
    assert_eq!(
        json(&editor.save_recipe(1, &saved).unwrap()),
        history(true, true, false)
    );
    assert!(saved.exists());
    // A new change drops the step undone, and needs saving again.
    let changed = json(&editor.set_parameter("contrast", 0.1, false, 9).unwrap());
    assert_eq!(changed["history"], history(true, false, true));
    // A save that fails (onto a folder) leaves it unsaved.
    assert!(editor.save_recipe(1, home.path()).is_err());
    assert_eq!(
        json(&editor.describe())["history"],
        history(true, false, true)
    );
}

/// A new view or photo cancels the renders of the old one; whatever of them was
/// stopped shows nothing and fails nothing (the sink above panics on a failure).
#[test]
fn a_change_of_view_or_photo_leaves_only_the_new_ones_frames() {
    let home = tempfile::tempdir().unwrap();
    let (editor, frames) = editor(home.path());
    editor.open(&chart(), 1).unwrap();
    for (edge, edit) in [(900, 1), (850, 2), (800, 3), (333, 4)] {
        editor.set_view(edge, edit);
        editor
            .set_parameter("contrast", edge as f32 / 2000., false, edit)
            .unwrap();
    }
    assert_eq!(frame_of(&frames, 4).edge, 333);
    let other = chart().with_file_name("synthetic-d50.dng");
    let state = json(&editor.open(&other, 5).unwrap());
    assert_eq!(state["photo"]["name"], "synthetic-d50.dng");
    assert_eq!(
        state["controls"][3]["text"], "0",
        "the new photo's own recipe"
    );
    assert_eq!(frame_of(&frames, 5).edge, 333);
    assert!(
        frames.recv_timeout(Duration::from_millis(300)).is_err(),
        "nothing stale follows"
    );
    // A photo that cannot be opened leaves the one that is open.
    assert!(editor.open(Path::new("/nonexistent.dng"), 6).is_err());
    assert_eq!(
        json(&editor.describe())["photo"]["name"],
        "synthetic-d50.dng"
    );
}

/// A save started while another is writing waits for it, so writes land in
/// the order their recipes were taken: the file ends with the newest recipe,
/// never an older one whose write finished last, and nothing is left unsaved.
#[test]
fn a_save_during_another_leaves_the_file_with_the_newer_recipe() {
    let home = tempfile::tempdir().unwrap();
    let (editor, _frames) = editor(home.path());
    editor.open(&chart(), 1).unwrap();
    let saved = home.path().join("edit.json");
    editor.set_parameter("exposure", 0.5, false, 2).unwrap();
    // The first save's write is held until the test lets it go.
    let (started, has_started) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let first = {
        let (editor, saved) = (editor.clone(), saved.clone());
        std::thread::spawn(move || {
            editor
                .save_with(1, &saved, |photo, recipe, path| {
                    started.send(()).unwrap();
                    released.recv().unwrap();
                    photo.save_recipe(recipe, path)
                })
                .unwrap()
        })
    };
    has_started.recv().unwrap();
    editor.set_parameter("exposure", 1., false, 3).unwrap();
    let (done, second_done) = std::sync::mpsc::channel();
    let second = {
        let (editor, saved) = (editor.clone(), saved.clone());
        std::thread::spawn(move || {
            let history = editor.save_recipe(1, &saved).unwrap();
            done.send(()).unwrap();
            history
        })
    };
    // The second waits for the first: it does not finish while the first
    // write is held (unordered, it would, and the first would then land last).
    let finished_first = second_done
        .recv_timeout(std::time::Duration::from_millis(500))
        .is_ok();
    release.send(()).unwrap();
    first.join().unwrap();
    second.join().unwrap();
    assert!(!finished_first, "the second save did not wait");
    let file = json(&std::fs::read_to_string(&saved).unwrap());
    assert_eq!(file["recipe"]["exposure"].as_f64().unwrap() as f32, 1.);
    assert_eq!(json(&editor.describe())["history"]["unsaved"], false);
}

/// A save names its photo when it is asked for: one waiting behind another's
/// write while another photo opens writes nothing and marks nothing, rather
/// than that photo's recipe to the file chosen for the first.
#[test]
fn a_save_whose_photo_was_replaced_writes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let (editor, _frames) = editor(home.path());
    editor.open(&chart(), 1).unwrap();
    editor.set_parameter("exposure", 0.5, false, 2).unwrap();
    let held = home.path().join("held.json");
    let saved = home.path().join("edit.json");
    let (started, has_started) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let first = {
        let (editor, held) = (editor.clone(), held.clone());
        std::thread::spawn(move || {
            editor
                .save_with(1, &held, |photo, recipe, path| {
                    started.send(()).unwrap();
                    released.recv().unwrap();
                    photo.save_recipe(recipe, path)
                })
                .unwrap()
        })
    };
    has_started.recv().unwrap();
    // Another photo opens while the save asked for the first (edit 1) waits.
    let other = chart().with_file_name("synthetic-d50.dng");
    editor.open(&other, 3).unwrap();
    let second = {
        let (editor, saved) = (editor.clone(), saved.clone());
        std::thread::spawn(move || editor.save_recipe(1, &saved))
    };
    editor.set_parameter("exposure", 1., false, 4).unwrap();
    release.send(()).unwrap();
    first.join().unwrap();
    assert!(matches!(second.join().unwrap(), Err(Error::Superseded)));
    assert!(!saved.exists());
    assert_eq!(json(&editor.describe())["history"]["unsaved"], true);
    // Asked for the photo shown, it saves.
    let shown = json(&editor.describe())["photo"]["asked"].as_u64().unwrap() as u32;
    assert_eq!(shown, 3);
    editor.save_recipe(shown, &saved).unwrap();
    assert_eq!(json(&editor.describe())["history"]["unsaved"], false);
}

/// An export names its photo when it is asked for, as a save does: once
/// another photo has opened in its place (as one opening at launch can while
/// Export's dialog is up), it writes nothing.
#[test]
fn an_export_whose_photo_was_replaced_writes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let (editor, _frames) = editor(home.path());
    editor.open(&chart(), 1).unwrap();
    let out = home.path().join("out.png");
    editor
        .open(&chart().with_file_name("synthetic-d50.dng"), 3)
        .unwrap();
    assert!(matches!(editor.export(1, &out), Err(Error::Superseded)));
    assert!(!out.exists());
    editor.export(3, &out).unwrap();
    assert!(out.exists());
}
