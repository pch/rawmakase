//! The editor as the Swift side drives it, on a color-chart DNG, without
//! Swift: edits by a control's name, the curve, the slider mapping and the
//! library's error kinds across the binding's types.
//!
//! Whether a draft comes first is the library's rule, by how long the last
//! frames took, so these tests skip drafts and wait for frames; the render
//! loop's handling of a draft is tested in the library (`RenderLoop`).
use rawmakase_swift::editor::{
    Config, Editor, EditorError, Frame, FrameSink, History, Kind, SliderScale, Snapshot,
    slider_position, slider_value,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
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
    fn failed(&self, edit: u32, message: String) {
        panic!("edit {edit} failed to render: {message}")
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

/// The next frame of `edit` that is not a draft, skipping what came before it.
fn frame_of(frames: &Receiver<Frame>, edit: u32) -> Frame {
    loop {
        let frame = frames.recv_timeout(SOON).expect("a frame");
        if frame.edit == edit && !frame.draft {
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
    let state = editor.open(chart(), 1).unwrap();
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
    // An edit numbered at or below the last takes the next number.
    editor.set_view(400, 1);
    assert_eq!(editor.state().edit, 2);
    let frame = frame_of(&frames, 2);
    assert_eq!(frame.width.max(frame.height), 400);
}

#[test]
fn an_edit_crosses_as_a_name_and_a_value_and_changes_the_pixels() {
    let home = tempfile::tempdir().unwrap();
    let (editor, frames) = editor(home.path());
    editor.open(chart(), 1).unwrap();
    editor.set_view(300, 2);
    let before = mean(&frame_of(&frames, 2));
    let control = editor
        .set_parameter("exposure".into(), 1., false, 3)
        .unwrap();
    assert_eq!((control.value, control.text.as_str()), (1., "+1.00"));
    let after = mean(&frame_of(&frames, 3));
    assert!(after > before + 10., "{before} → {after}");
    let reset = editor.reset_parameter("exposure".into(), 4).unwrap();
    assert_eq!(reset.text, "0.00");

    let added = editor.curve_insert(0.5, 0.4, 5).unwrap();
    assert_eq!((added.index, added.added), (1, true));
    assert_eq!(added.curve.points.len(), 3);
    let moved = editor.curve_move(1, 2., 0.3, false, 6).unwrap();
    assert!(moved.points[1].x > 0.99 && moved.points[1].x < 1.);
    assert_eq!(editor.curve_remove(1, 7).unwrap().points.len(), 2);
    frame_of(&frames, 7);

    assert!(matches!(
        editor.set_parameter("no such control".into(), 0., false, 8),
        Err(EditorError::UnknownControl { .. })
    ));
    assert!(matches!(
        editor.set_parameter("exposure".into(), 99., false, 8),
        Err(EditorError::Library {
            kind: Kind::Invalid,
            ..
        })
    ));
    assert!(matches!(
        editor.curve_move(9, 0.5, 0.5, false, 8),
        Err(EditorError::NoSuchPoint { index: 9 })
    ));
    assert!(matches!(
        editor.open("/no/such/photo.dng".into(), 9),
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
    let state = editor.open(chart(), 1).unwrap();
    let history = |can_undo, can_redo, unsaved| {
        Some(History {
            can_undo,
            can_redo,
            unsaved,
        })
    };
    assert_eq!(state.history, history(false, false, false));
    editor.set_view(300, 2);
    // A slider dragged and let go: one step.
    editor
        .set_parameter("exposure".into(), 0.2, true, 3)
        .unwrap();
    editor
        .set_parameter("exposure".into(), 0.5, true, 4)
        .unwrap();
    editor.release();
    // A curve point added and dragged: another.
    editor.curve_insert(0.5, 0.4, 5).unwrap();
    editor.curve_move(1, 0.5, 0.6, false, 6).unwrap();
    assert_eq!(editor.history(), history(true, false, true));

    let undone = editor.undo(7).unwrap();
    assert_eq!(undone.curve.unwrap().points.len(), 2);
    assert_eq!(undone.controls[2].text, "+0.50");
    frame_of(&frames, 7);
    let undone = editor.undo(8).unwrap();
    assert_eq!(undone.controls[2].text, "0.00");
    assert_eq!(undone.history, history(false, true, true));
    let redone = editor.redo(9).unwrap();
    assert_eq!(redone.controls[2].text, "+0.50");
    frame_of(&frames, 9);

    let saved = home.path().join("edit.json");
    assert_eq!(
        Some(
            editor
                .save_recipe(saved.to_string_lossy().into(), 1)
                .unwrap()
        ),
        history(true, true, false)
    );
    assert!(saved.exists());
    editor
        .set_parameter("contrast".into(), 0.1, false, 10)
        .unwrap();
    assert_eq!(editor.history(), history(true, false, true));
    // A save that fails (onto a folder) leaves it unsaved.
    assert!(
        editor
            .save_recipe(home.path().to_string_lossy().into(), 1)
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
    let state = editor.open(chart(), 1).unwrap();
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
    assert!(matches!(editor.snapshot(1), Err(EditorError::NoPhoto)));
    editor.open(chart(), 1).unwrap();
    editor
        .set_parameter("exposure".into(), 0.5, false, 2)
        .unwrap();
    let out = home.path().join("out.tiff");
    let taken = editor.snapshot(1).unwrap();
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
    editor.open(chart(), 1).unwrap();
    let taken = editor.snapshot(1).unwrap();
    let before = export(&taken, "before.png");

    editor
        .set_parameter("exposure".into(), -3., false, 2)
        .unwrap();
    let darker = export(&editor.snapshot(1).unwrap(), "darker.png");
    assert!(darker < before - 10., "{darker} against {before}");
    assert_eq!(export(&taken, "edited.png"), before);

    editor.open(chart(), 3).unwrap();
    assert!(matches!(editor.snapshot(1), Err(EditorError::Superseded)));
    assert_eq!(export(&taken, "replaced.png"), before);
    assert_eq!(export(&editor.snapshot(3).unwrap(), "new.png"), before);
}

/// An open older than the newest one asked for is dropped, failed or not, so
/// its failure never shows beside the newer photo, whatever order the opens'
/// threads reach the editor in.
#[test]
fn an_older_open_is_superseded_even_when_it_fails() {
    let home = tempfile::tempdir().unwrap();
    let (editor, _frames) = editor(home.path());
    editor.open(chart(), 2).unwrap();
    assert!(matches!(
        editor.open("/no/such/photo.dng".into(), 1),
        Err(EditorError::Superseded)
    ));
    assert!(matches!(
        editor.open(chart(), 1),
        Err(EditorError::Superseded)
    ));
    assert_eq!(editor.state().photo.unwrap().name, "synthetic-d65.dng");
    assert!(matches!(
        editor.open("/no/such/photo.dng".into(), 3),
        Err(EditorError::Library { .. })
    ));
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
        editor.open(chart(), 1).unwrap();
        editor.set_view(400, 2);
        let frame = frame_of(&frames, 2);
        if !gpu {
            assert!(!frame.gpu);
        }
        means.push(mean(&frame));
    }
    assert!((means[0] - means[1]).abs() < 0.5, "{means:?}");
}

/// A save started while another is writing waits for it, so writes land in
/// the order their recipes were taken: the file ends with the newest recipe,
/// never an older one whose write finished last, and nothing is left unsaved.
#[test]
fn a_save_during_another_leaves_the_file_with_the_newer_recipe() {
    let home = tempfile::tempdir().unwrap();
    let (editor, _frames) = editor(home.path());
    editor.open(chart(), 1).unwrap();
    let saved = home.path().join("edit.json");
    editor
        .set_parameter("exposure".into(), 0.5, false, 2)
        .unwrap();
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
    editor
        .set_parameter("exposure".into(), 1., false, 3)
        .unwrap();
    let (done, second_done) = std::sync::mpsc::channel();
    let second = {
        let (editor, saved) = (editor.clone(), saved.to_string_lossy().into_owned());
        std::thread::spawn(move || {
            let history = editor.save_recipe(saved, 1).unwrap();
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
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&saved).unwrap()).unwrap();
    assert_eq!(file["recipe"]["exposure"].as_f64().unwrap() as f32, 1.);
    assert!(!editor.history().unwrap().unsaved);
}

/// A save names its photo when it is asked for: one waiting behind another's
/// write while another photo opens writes nothing and marks nothing, rather
/// than that photo's recipe to the file chosen for the first.
#[test]
fn a_save_whose_photo_was_replaced_writes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let (editor, _frames) = editor(home.path());
    editor.open(chart(), 1).unwrap();
    editor
        .set_parameter("exposure".into(), 0.5, false, 2)
        .unwrap();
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
    editor
        .open(chart().replace("synthetic-d65", "synthetic-d50"), 3)
        .unwrap();
    let second = {
        let (editor, saved) = (editor.clone(), saved.to_string_lossy().into_owned());
        std::thread::spawn(move || editor.save_recipe(saved, 1))
    };
    editor
        .set_parameter("exposure".into(), 1., false, 4)
        .unwrap();
    release.send(()).unwrap();
    first.join().unwrap();
    assert!(matches!(
        second.join().unwrap(),
        Err(EditorError::Superseded)
    ));
    assert!(!saved.exists());
    assert!(editor.history().unwrap().unsaved);
    // Asked for the photo shown, it saves.
    editor
        .save_recipe(saved.to_string_lossy().into(), 3)
        .unwrap();
    assert!(!editor.history().unwrap().unsaved);
}
