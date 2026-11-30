//! The editor as the Node addon drives it, on a color-chart DNG: edits by a
//! control's name, the curve, a change of view or photo, and calls naming a
//! photo another has replaced.
//!
//! Whether a draft comes first is the library's rule, by how long the last
//! frames took, so these tests skip drafts and wait for frames; the render
//! loop's handling of a draft is tested in the library (`RenderLoop`), and so
//! is the order of opens and saves (`Editor`).
use rawmakase_core::{ErrorKind, PhotoKey};
use rawmakase_electron::editor::{Config, Editor, Error, Update};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

const SOON: Duration = Duration::from_secs(30);

fn chart() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/charts/synthetic-d65.dng")
}

fn other_chart() -> PathBuf {
    chart().with_file_name("synthetic-d50.dng")
}

/// A frame as the tests look at it.
#[derive(Debug, PartialEq)]
struct Frame {
    revision: u64,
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
            revision,
            draft,
            pixels,
            ..
        } => {
            assert_eq!(
                pixels.rgba.len(),
                (pixels.width * pixels.height * 4) as usize
            );
            let edge = pixels.width.max(pixels.height);
            let _ = frames_tx.send(Frame {
                revision,
                draft,
                edge,
            });
        }
        Update::Failed { revision, message } => {
            panic!("revision {revision} failed to render: {message}")
        }
    })
    .unwrap();
    (editor, frames)
}

/// Opens the photo at `path`, as the addon does: asked for, then opened.
fn open(editor: &Editor, path: &Path) -> (PhotoKey, Value) {
    let key = editor.ask();
    (key, editor.open(key, path).unwrap())
}

/// The revision an answer says shows it.
fn revision(answer: &Value) -> u64 {
    answer["revision"].as_u64().expect("a revision")
}

/// The next frame, not a draft, of `revision` or a later one, skipping what
/// came before it.
fn frame_from(frames: &Receiver<Frame>, revision: u64) -> Frame {
    loop {
        let frame = frames.recv_timeout(SOON).expect("a frame");
        if frame.revision >= revision && !frame.draft {
            return frame;
        }
    }
}

fn too_late(result: Result<Value, Error>) -> bool {
    matches!(result, Err(e) if e.is_too_late())
}

#[test]
fn a_photo_opens_with_its_controls_and_renders_once_the_view_is_known() {
    let home = tempfile::tempdir().unwrap();
    let (editor, frames) = editor(home.path());
    assert_eq!(editor.describe()["photo"], Value::Null);
    let (key, state) = open(&editor, &chart());
    assert_eq!(state["photo"]["name"], "synthetic-d65.dng");
    assert_eq!(state["photo"]["key"], key.get());
    assert_eq!(state["note"], Value::Null);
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
    assert_eq!(state["curve"]["points"], json!([[0.0, 0.0], [1.0, 1.0]]));
    let samples = state["curve"]["samples"].as_array().unwrap();
    assert_eq!(samples.len(), 65);
    assert_eq!(
        samples[32],
        json!([0.5, 0.5]),
        "the straight curve, sampled"
    );
    // Nothing renders until the interface says how large the view is.
    assert!(frames.recv_timeout(Duration::from_millis(200)).is_err());
    editor.set_view(400);
    let frame = frame_from(&frames, revision(&state));
    assert_eq!((frame.draft, frame.edge), (false, 400));
}

#[test]
fn edits_cross_as_a_name_and_a_value_and_come_back_as_the_controls_state() {
    let home = tempfile::tempdir().unwrap();
    let (editor, frames) = editor(home.path());
    let (key, _) = open(&editor, &chart());
    editor.set_view(300);
    let control = editor.set_parameter(key, "exposure", 0.5, false).unwrap();
    assert_eq!(
        (&control["value"], &control["text"]),
        (&0.5.into(), &"+0.50".into())
    );
    let control = editor
        .set_parameter(key, "temperature", 4000., false)
        .unwrap();
    assert_eq!(control["text"], "4000");
    assert!(revision(&control) > 0);
    frame_from(&frames, revision(&control));
    let reset = editor.reset_parameter(key, "exposure").unwrap();
    assert_eq!(reset["text"], "0.00");
    assert!(revision(&reset) > revision(&control));

    let added = editor.curve_insert(key, 0.5, 0.4).unwrap();
    assert_eq!(
        (&added["index"], &added["added"]),
        (&1.into(), &true.into())
    );
    assert_eq!(added["curve"]["points"].as_array().unwrap().len(), 3);
    // A point already at that input is the one to drag.
    let again = editor.curve_insert(key, 0.5, 0.9).unwrap();
    assert_eq!(
        (&again["index"], &again["added"]),
        (&1.into(), &false.into())
    );
    assert_eq!(again["curve"], added["curve"]);
    // A point stays between its neighbours however far it is dragged.
    let moved = editor.curve_move(key, 1, 2., 0.3, false).unwrap();
    let x = moved["points"][1][0].as_f64().unwrap();
    assert!(x > 0.99 && x < 1., "{x}");
    let removed = editor.curve_remove(key, 1).unwrap();
    assert_eq!(removed["points"].as_array().unwrap().len(), 2);
    frame_from(&frames, revision(&removed));

    assert!(matches!(
        editor.set_parameter(key, "no such control", 0., false),
        Err(Error::UnknownControl(_))
    ));
    match editor.set_parameter(key, "exposure", 99., false) {
        Err(Error::Library(e)) => assert_eq!(e.kind(), ErrorKind::Invalid),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        editor.curve_move(key, 9, 0.5, 0.5, false),
        Err(Error::NoSuchPoint(9))
    ));
    // Reset puts a moved end back too.
    editor.curve_move(key, 0, 0., 0.2, false).unwrap();
    let reset = editor.curve_reset(key).unwrap();
    assert_eq!(reset["points"], json!([[0.0, 0.0], [1.0, 1.0]]));
}

/// Undo, Redo and whether there are unsaved changes come from the edit
/// session: a drag is one step once let go, and saving the recipe leaves none.
#[test]
fn history_and_unsaved_changes_cross_from_the_edit_session() {
    let home = tempfile::tempdir().unwrap();
    let (editor, frames) = editor(home.path());
    let (key, state) = open(&editor, &chart());
    let history = |can_undo: bool, can_redo: bool, unsaved: bool| json!({ "canUndo": can_undo, "canRedo": can_redo, "unsaved": unsaved });
    assert_eq!(state["history"], history(false, false, false));
    editor.set_view(300);
    // A slider dragged and let go: one step.
    editor.set_parameter(key, "exposure", 0.2, true).unwrap();
    let held = editor.set_parameter(key, "exposure", 0.5, true).unwrap();
    assert_eq!(held["history"], history(true, false, true));
    assert_eq!(editor.release(key).unwrap(), history(true, false, true));
    // A curve point added and dragged: another.
    editor.curve_insert(key, 0.5, 0.4).unwrap();
    let moved = editor.curve_move(key, 1, 0.5, 0.6, false).unwrap();
    assert_eq!(moved["history"], history(true, false, true));

    let undone = editor.undo(key).unwrap();
    assert_eq!(undone["curve"]["points"].as_array().unwrap().len(), 2);
    assert_eq!(undone["controls"][2]["text"], "+0.50");
    frame_from(&frames, revision(&undone));
    let undone = editor.undo(key).unwrap();
    assert_eq!(undone["controls"][2]["text"], "0.00");
    assert_eq!(undone["history"], history(false, true, true));
    // Nothing left to undo: no step, and nothing to render.
    assert_eq!(editor.undo(key).unwrap()["revision"], Value::Null);
    let redone = editor.redo(key).unwrap();
    assert_eq!(redone["controls"][2]["text"], "+0.50");
    assert_eq!(redone["history"], history(true, true, true));
    frame_from(&frames, revision(&redone));

    let saved = home.path().join("edit.json");
    assert_eq!(
        editor.save_edit(key, &saved).unwrap(),
        history(true, true, false)
    );
    assert!(saved.exists());
    // A new change drops the step undone, and needs saving again.
    let changed = editor.set_parameter(key, "contrast", 0.1, false).unwrap();
    assert_eq!(changed["history"], history(true, false, true));
    // A save that fails (onto a folder) leaves it unsaved.
    assert!(editor.save_edit(key, home.path()).is_err());
    assert_eq!(editor.describe()["history"], history(true, false, true));
}

/// A new view or photo cancels the renders of the old one; whatever of them was
/// stopped shows nothing and fails nothing (the sink above panics on a failure).
#[test]
fn a_change_of_view_or_photo_leaves_only_the_new_ones_frames() {
    let home = tempfile::tempdir().unwrap();
    let (editor, frames) = editor(home.path());
    let (key, _) = open(&editor, &chart());
    let mut last = 0;
    for edge in [900, 850, 800, 333] {
        editor.set_view(edge);
        let set = editor
            .set_parameter(key, "contrast", edge as f32 / 2000., false)
            .unwrap();
        last = revision(&set);
    }
    assert_eq!(frame_from(&frames, last).edge, 333);
    let (_, state) = open(&editor, &other_chart());
    assert_eq!(state["photo"]["name"], "synthetic-d50.dng");
    assert_eq!(
        state["controls"][3]["text"], "0",
        "the new photo's own recipe"
    );
    assert!(
        revision(&state) > last,
        "its frames are told from the last's"
    );
    // Every frame from here is the new photo's.
    let frame = loop {
        let frame = frames.recv_timeout(SOON).expect("a frame");
        assert!(frame.revision >= revision(&state), "{frame:?} is stale");
        if !frame.draft {
            break frame;
        }
    };
    assert_eq!(frame.edge, 333);
    assert!(
        frames.recv_timeout(Duration::from_millis(300)).is_err(),
        "nothing stale follows"
    );
    // A photo that cannot be opened leaves the one that is open.
    let key = editor.ask();
    assert!(editor.open(key, Path::new("/nonexistent.dng")).is_err());
    assert_eq!(editor.describe()["photo"]["name"], "synthetic-d50.dng");
}

/// An open superseded by one asked for after it is dropped as too late, and
/// leaves the photo that the later one opened.
#[test]
fn an_open_asked_for_before_another_is_dropped() {
    let home = tempfile::tempdir().unwrap();
    let (editor, _frames) = editor(home.path());
    let first = editor.ask();
    let (second, _) = open(&editor, &other_chart());
    assert!(too_late(editor.open(first, &chart())));
    assert_eq!(editor.describe()["photo"]["key"], second.get());
}

/// A change, save or export names the photo it was made for: once another
/// has opened in its place (as one opening at launch can while a slider is
/// dragged, or while Save's or Export's dialog is up), it is refused as too
/// late, writes nothing and changes nothing of the photo shown.
#[test]
fn calls_naming_a_replaced_photo_change_nothing() {
    let home = tempfile::tempdir().unwrap();
    let (editor, _frames) = editor(home.path());
    let (old, _) = open(&editor, &chart());
    editor.set_parameter(old, "exposure", 0.5, false).unwrap();
    let (new, _) = open(&editor, &other_chart());
    let saved = home.path().join("edit.json");
    let out = home.path().join("out.png");
    let preset = home.path().join("preset.json");

    assert!(too_late(editor.set_parameter(old, "exposure", 1., false)));
    assert!(too_late(editor.curve_insert(old, 0.5, 0.4)));
    assert!(too_late(editor.reset_parameter(old, "exposure")));
    assert!(too_late(editor.undo(old)));
    assert!(too_late(editor.release(old)));
    assert!(too_late(editor.save_edit(old, &saved)));
    assert!(matches!(editor.export(old, &out), Err(e) if e.is_too_late()));
    assert!(matches!(editor.save_as_preset(old, &preset), Err(e) if e.is_too_late()));
    assert!(!saved.exists() && !out.exists() && !preset.exists());
    let state = editor.describe();
    assert_eq!(state["photo"]["key"], new.get());
    assert_eq!(state["controls"][2]["text"], "0.00");
    assert_eq!(state["history"]["canUndo"], false);

    // Named by its own key, the photo shown saves and exports.
    editor.save_edit(new, &saved).unwrap();
    editor.export(new, &out).unwrap();
    assert!(saved.exists() && out.exists());
}
