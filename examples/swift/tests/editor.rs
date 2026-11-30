//! The editor as the Swift side drives it, on a color-chart DNG, without
//! Swift: photos named by the key the editor gave, edits by a control's name,
//! the curve, the slider mapping and the library's error kinds across the
//! binding's types. The order between opens and saves is the library's, and
//! its tests (`rawmakase_core::Editor`) cover it.
//!
//! Whether a draft comes first is the library's rule, by how long the last
//! frames took, so these tests skip drafts and wait for frames; the render
//! loop's handling of a draft is tested in the library (`RenderLoop`).
use rawmakase_swift::editor::{
    Config, Editor, EditorError, EditorState, Frame, FrameSink, History, Kind, SliderScale,
    Snapshot, slider_position, slider_value,
};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SOON: Duration = Duration::from_secs(30);

fn chart() -> String {
    let path: PathBuf =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/charts/synthetic-d65.dng");
    path.to_string_lossy().into_owned()
}

struct Sink(Mutex<Sender<Frame>>);

impl FrameSink for Sink {
    fn frame(&self, frame: Frame) {
        assert_eq!(frame.rgba.len(), (frame.width * frame.height * 4) as usize);
        let _ = self.0.lock().unwrap().send(frame);
    }
    fn failed(&self, revision: u64, message: String) {
        panic!("revision {revision} failed to render: {message}")
    }
}

fn editor(home: &Path) -> (Arc<Editor>, Receiver<Frame>) {
    editor_on(home, true)
}

/// An editor that renders on the GPU where there is one (`gpu`), or on the CPU.
fn editor_on(home: &Path, gpu: bool) -> (Arc<Editor>, Receiver<Frame>) {
    let (frames_tx, frames) = channel();
    let config = Config {
        data_dir: home.join("data").to_string_lossy().into_owned(),
        cache_dir: home.join("cache").to_string_lossy().into_owned(),
        build_id: "test".into(),
        gpu,
    };
    let editor = Editor::new(config, Box::new(Sink(Mutex::new(frames_tx)))).unwrap();
    (editor, frames)
}

/// Asks for the photo at `path` and opens it, as the window does: its key and
/// its state.
fn open(editor: &Editor, path: String) -> (u64, EditorState) {
    let key = editor.ask();
    (key, editor.open(key, path).unwrap().state)
}

/// The next frame of `revision` or later that is not a draft, skipping what
/// came before it.
fn frame_of(frames: &Receiver<Frame>, revision: u64) -> Frame {
    loop {
        let frame = frames.recv_timeout(SOON).expect("a frame");
        if frame.revision >= revision && !frame.draft {
            return frame;
        }
    }
}

/// The mean of a frame's red, green and blue.
fn mean(frame: &Frame) -> f64 {
    let sum: u64 = frame
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2]))
        .sum();
    sum as f64 / (frame.rgba.len() / 4 * 3) as f64
}

#[test]
fn a_photo_opens_with_its_controls_and_renders_once_the_view_is_known() {
    let home = tempfile::tempdir().unwrap();
    let (editor, frames) = editor(home.path());
    assert_eq!(editor.state().photo, None);
    let key = editor.ask();
    let opened = editor.open(key, chart()).unwrap();
    let state = opened.state;
    assert_eq!(editor.state(), state);
    let photo = state.photo.unwrap();
    assert_eq!(photo.name, "synthetic-d65.dng");
    assert_eq!((photo.width, photo.height), (970, 742));
    let names: Vec<&str> = state.controls.iter().map(|c| c.id.as_str()).collect();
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
    let exposure = &state.controls[2];
    assert_eq!(
        (exposure.label.as_str(), exposure.min, exposure.max),
        ("Exposure", -5., 5.)
    );
    assert_eq!(exposure.text, "0.00");
    assert_eq!(state.controls[0].scale, SliderScale::Reciprocal);
    let curve = state.curve.unwrap();
    assert_eq!(curve.points.len(), 2);
    assert_eq!(curve.samples.len(), 65);
    // Nothing renders until the interface says how large the view is.
    assert!(frames.recv_timeout(Duration::from_millis(200)).is_err());
    editor.set_view(400);
    let frame = frame_of(&frames, opened.revision + 1);
    assert_eq!(frame.width.max(frame.height), 400);
}

#[test]
fn an_edit_crosses_as_a_name_and_a_value_and_changes_the_pixels() {
    let home = tempfile::tempdir().unwrap();
    let (editor, frames) = editor(home.path());
    let (key, _) = open(&editor, chart());
    editor.set_view(300);
    let before = frame_of(&frames, 0);
    let control = editor
        .set_parameter(key, "exposure".into(), 1., false)
        .unwrap();
    assert_eq!((control.value, control.text.as_str()), (1., "+1.00"));
    let after = mean(&frame_of(&frames, before.revision + 1));
    assert!(after > mean(&before) + 10., "{} → {after}", mean(&before));
    let reset = editor.reset_parameter(key, "exposure".into()).unwrap();
    assert_eq!(reset.text, "0.00");

    let added = editor.curve_insert(key, 0.5, 0.4).unwrap();
    assert_eq!((added.index, added.added), (1, true));
    assert_eq!(added.curve.points.len(), 3);
    let moved = editor.curve_move(key, 1, 2., 0.3, false).unwrap();
    assert!(moved.points[1].x > 0.99 && moved.points[1].x < 1.);
    assert_eq!(editor.curve_remove(key, 1).unwrap().points.len(), 2);

    assert!(matches!(
        editor.set_parameter(key, "no such control".into(), 0., false),
        Err(EditorError::UnknownControl { .. })
    ));
    assert!(matches!(
        editor.set_parameter(key, "exposure".into(), 99., false),
        Err(EditorError::Library {
            kind: Kind::Invalid,
            ..
        })
    ));
    assert!(matches!(
        editor.curve_move(key, 9, 0.5, 0.5, false),
        Err(EditorError::NoSuchPoint { index: 9 })
    ));
    assert!(matches!(
        editor.open(editor.ask(), "/no/such/photo.dng".into()),
        Err(EditorError::Library { .. })
    ));
}

/// Undo, Redo and whether there are unsaved changes come from the edit
/// session: a drag is one step once let go, and saving the recipe leaves none.
#[test]
fn history_and_unsaved_changes_cross_from_the_edit_session() {
    let home = tempfile::tempdir().unwrap();
    let (editor, frames) = editor(home.path());
    assert_eq!(editor.history(), None);
    let (key, state) = open(&editor, chart());
    let history = |can_undo, can_redo, unsaved| {
        Some(History {
            can_undo,
            can_redo,
            unsaved,
        })
    };
    assert_eq!(state.history, history(false, false, false));
    editor.set_view(300);
    // A slider dragged and let go: one step.
    editor
        .set_parameter(key, "exposure".into(), 0.2, true)
        .unwrap();
    editor
        .set_parameter(key, "exposure".into(), 0.5, true)
        .unwrap();
    editor.release(key);
    // A curve point added and dragged: another.
    editor.curve_insert(key, 0.5, 0.4).unwrap();
    editor.curve_move(key, 1, 0.5, 0.6, false).unwrap();
    assert_eq!(editor.history(), history(true, false, true));

    let undone = editor.undo(key).unwrap();
    assert_eq!(undone.curve.unwrap().points.len(), 2);
    assert_eq!(undone.controls[2].text, "+0.50");
    let undone = editor.undo(key).unwrap();
    assert_eq!(undone.controls[2].text, "0.00");
    assert_eq!(undone.history, history(false, true, true));
    let redone = editor.redo(key).unwrap();
    assert_eq!(redone.controls[2].text, "+0.50");
    frame_of(&frames, 0);

    let saved = home.path().join("edit.json");
    editor
        .save_edit(key, saved.to_string_lossy().into())
        .unwrap();
    assert_eq!(editor.history(), history(true, true, false));
    assert!(saved.exists());
    editor
        .set_parameter(key, "contrast".into(), 0.1, false)
        .unwrap();
    assert_eq!(editor.history(), history(true, false, true));
    // A save that fails (onto a folder) leaves it unsaved.
    assert!(
        editor
            .save_edit(key, home.path().to_string_lossy().into())
            .is_err()
    );
    assert_eq!(editor.history(), history(true, false, true));
}

/// Temp's slider moves evenly in its reciprocal, by the library's mapping, and
/// lands on its step.
#[test]
fn a_slider_maps_its_position_by_the_librarys_scale() {
    let home = tempfile::tempdir().unwrap();
    let (editor, _frames) = editor(home.path());
    let (_, state) = open(&editor, chart());
    let temp = &state.controls[0];
    assert_eq!(slider_position(temp, temp.min), 0.);
    assert_eq!(slider_position(temp, temp.max), 1.);
    let middle = slider_value(temp, 0.5);
    let reciprocal = 2. / (1. / temp.min + 1. / temp.max);
    assert!(
        (middle - reciprocal).abs() <= temp.step,
        "{middle} {reciprocal}"
    );
    let exposure = &state.controls[2];
    assert_eq!(slider_value(exposure, 0.5), 0.);
    assert_eq!(slider_value(exposure, 0.75), 2.5);
}

#[test]
fn an_export_writes_the_file_it_is_given() {
    let home = tempfile::tempdir().unwrap();
    let (editor, _frames) = editor(home.path());
    let (key, _) = open(&editor, chart());
    editor
        .set_parameter(key, "exposure".into(), 0.5, false)
        .unwrap();
    let out = home.path().join("out.tiff");
    let taken = editor.snapshot(key).unwrap();
    taken.export(out.to_string_lossy().into()).unwrap();
    let image = image::open(&out).unwrap();
    assert_eq!((image.width(), image.height()), (970, 742));
}

/// An export writes the photo and the recipe its snapshot took, not what the
/// editor holds by the time it runs: an edit made and a photo opened in
/// between change nothing in the file, and the photo that was replaced can no
/// longer be asked for.
#[test]
fn an_export_writes_what_its_snapshot_took() {
    let home = tempfile::tempdir().unwrap();
    let (editor, _frames) = editor(home.path());
    let export = |snapshot: &Snapshot, name: &str| {
        let out = home.path().join(name);
        snapshot.export(out.to_string_lossy().into()).unwrap();
        let pixels = image::open(&out).unwrap().into_rgb8();
        pixels.iter().map(|&v| f64::from(v)).sum::<f64>() / pixels.len() as f64
    };
    let (first, _) = open(&editor, chart());
    let taken = editor.snapshot(first).unwrap();
    let before = export(&taken, "before.png");

    editor
        .set_parameter(first, "exposure".into(), -3., false)
        .unwrap();
    let darker = export(&editor.snapshot(first).unwrap(), "darker.png");
    assert!(darker < before - 10., "{darker} against {before}");
    assert_eq!(export(&taken, "edited.png"), before);

    let (second, _) = open(&editor, chart());
    assert!(matches!(
        editor.snapshot(first),
        Err(EditorError::Library {
            kind: Kind::NotOpen,
            ..
        })
    ));
    assert_eq!(export(&taken, "replaced.png"), before);
    assert_eq!(export(&editor.snapshot(second).unwrap(), "new.png"), before);
}

/// A photo asked for later supersedes an open, failed or not, so its failure
/// never shows beside the newer photo; and every call naming a photo another
/// has replaced is refused as `NotOpen` and changes nothing: no edit, no
/// Undo, no save written.
#[test]
fn calls_for_a_superseded_or_replaced_photo_change_nothing() {
    let home = tempfile::tempdir().unwrap();
    let (editor, _frames) = editor(home.path());
    let older = editor.ask();
    let (first, _) = open(&editor, chart());
    for path in [chart(), "/no/such/photo.dng".into()] {
        assert!(matches!(
            editor.open(older, path),
            Err(EditorError::Library {
                kind: Kind::Cancelled,
                ..
            })
        ));
    }
    editor
        .set_parameter(first, "exposure".into(), 0.5, false)
        .unwrap();
    let (second, state) = open(&editor, chart().replace("synthetic-d65", "synthetic-d50"));
    assert_eq!(state.photo.unwrap().name, "synthetic-d50.dng");

    let not_open = |result: Result<(), EditorError>| {
        assert!(
            matches!(
                result,
                Err(EditorError::Library {
                    kind: Kind::NotOpen,
                    ..
                })
            ),
            "{result:?}"
        )
    };
    let saved = home.path().join("edit.json");
    not_open(
        editor
            .set_parameter(first, "exposure".into(), 1., false)
            .map(drop),
    );
    not_open(editor.reset_parameter(first, "exposure".into()).map(drop));
    not_open(editor.curve_insert(first, 0.5, 0.4).map(drop));
    not_open(editor.undo(first).map(drop));
    not_open(editor.redo(first).map(drop));
    not_open(editor.save_edit(first, saved.to_string_lossy().into()));
    editor.release(first);
    assert!(!saved.exists());
    let shown = editor.state();
    assert_eq!(shown.controls[2].text, "0.00");
    assert_eq!(
        shown.history,
        Some(History {
            can_undo: false,
            can_redo: false,
            unsaved: false
        })
    );
    editor
        .save_edit(second, saved.to_string_lossy().into())
        .unwrap();
    assert!(saved.exists());
}

/// Frames render on the CPU when the GPU is turned off, and otherwise on Metal
/// where there is a GPU (a Mac's, but not every virtual machine's), to the same
/// pixels within the GPU's rounding.
#[test]
fn frames_render_on_the_gpu_where_there_is_one_and_on_the_cpu_when_asked() {
    let home = tempfile::tempdir().unwrap();
    let mut means = Vec::new();
    for gpu in [true, false] {
        let (editor, frames) = editor_on(home.path(), gpu);
        open(&editor, chart());
        editor.set_view(400);
        let frame = frame_of(&frames, 0);
        if !gpu {
            assert!(!frame.gpu);
        }
        means.push(mean(&frame));
    }
    assert!((means[0] - means[1]).abs() < 0.5, "{means:?}");
}
