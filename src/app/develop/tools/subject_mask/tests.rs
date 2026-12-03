//! Select Subject, Sky and Background through the bundled AI masks extension
//! (`rawmakase.ai-masks`), whose program is this test binary started again
//! with [`PROGRAM`] set: the real extension, its models a stand-in
//! (`rawmakase_ai_masks::fake`) that answers from the photo's pixels and the
//! clicks, so every case runs with no model, runtime or remote worker
//! present.
//!
//! The state machine's own cases start a request and hand it a result
//! (`begin`, `finish`), and start no program. The pins of what each gesture
//! asks (the request the extension was sent) and what the edit becomes run
//! through the program; each test starts one and runs its cases in turn.
use super::*;
use crate::app::Editor;
use crate::app::extensions::Host;
use crate::app::extensions::viewer_input::Collector;
use crate::camera_data::{CameraImage, Metadata};
use crate::storage::bitmaps::Bitmap;
use crate::storage::mask_assets;
use eframe::egui;
use rawmakase_cancel::Cancel;
use rawmakase_extensions::protocol::message::NeedsSetup;
use rawmakase_extensions::protocol::viewer::{Click, MAX_CLICKS};
use rawmakase_extensions::session::Launch;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Set in the environment of the program the tests start.
const PROGRAM: &str = "RAWMAKASE_AI_MASKS_TEST";
/// The program's remote worker, when it has one.
const ENDPOINT: &str = "RAWMAKASE_AI_MASKS_TEST_ENDPOINT";
/// The app's local data folder, as the program sees it.
const LOCAL: &str = "RAWMAKASE_AI_MASKS_TEST_LOCAL";
/// Where the program writes the runtime variables it was started with.
const REPORT: &str = "RAWMAKASE_AI_MASKS_TEST_REPORT";
/// Set when the program runs the real models.
const REAL: &str = "RAWMAKASE_AI_MASKS_TEST_REAL";
const ID: &str = rawmakase_ai_masks::ID;

/// The AI masks extension's program, when this binary is started as it,
/// with the stand-in models and an install that writes their files at once;
/// a test that does nothing otherwise.
#[test]
fn ai_masks_program() {
    if std::env::var_os(PROGRAM).is_none() {
        return;
    }
    let var = |name| std::env::var_os(name).unwrap_or_default();
    if let Some(report) = std::env::var_os(REPORT) {
        let runtime = rawmakase_inference::runtime::HOST_RUNTIME_DIRS;
        let text = format!(
            "{:?}\n{:?}\n",
            std::env::var_os(runtime),
            std::env::var_os(rawmakase_inference::RUNTIME_ENV)
        );
        std::fs::write(report, text).unwrap();
    }
    let engine: Box<dyn rawmakase_ai_masks::Engine> = match std::env::var_os(REAL) {
        Some(_) => Box::new(rawmakase_ai_masks::Onnx::default()),
        None => Box::new(rawmakase_ai_masks::fake::Fake::default()),
    };
    let options = rawmakase_ai_masks::Options {
        engine,
        install: Box::new(rawmakase_ai_masks::fake::install),
        local_data: PathBuf::from(var(LOCAL)),
        remote: rawmakase_ai_masks::Remote::Fixed(
            std::env::var(ENDPOINT).ok().filter(|e| !e.is_empty()),
        ),
    };
    let code = i32::from(rawmakase_ai_masks::extension(options).run().is_err());
    std::process::exit(code);
}

fn program(local: &Path, endpoint: Option<&str>, report: Option<&Path>) -> Launch {
    let mut env = vec![(PROGRAM.into(), "1".into()), (LOCAL.into(), local.into())];
    if let Some(endpoint) = endpoint {
        env.push((ENDPOINT.into(), endpoint.into()));
    }
    if let Some(report) = report {
        env.push((REPORT.into(), report.into()));
    }
    Launch {
        program: std::env::current_exe().expect("the test binary"),
        args: [
            "app::develop::tools::subject_mask::tests::ai_masks_program",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ]
        .map(Into::into)
        .to_vec(),
        dir: PathBuf::new(),
        env,
        log: PathBuf::new(),
    }
}

/// An editor with a decoded photo in a catalog, as Develop has one, and the
/// bundled AI masks extension, which starts at its first request.
struct Fixture {
    _dir: tempfile::TempDir,
    editor: Editor,
    photo: PathBuf,
    /// The app's data folder, with `extensions.json`.
    data: PathBuf,
}

/// How a fixture's extension runs.
#[derive(Clone, Copy, Default)]
struct Setup<'a> {
    /// Its models are installed.
    models: bool,
    /// Its remote worker.
    endpoint: Option<&'a str>,
    /// Where the program reports the runtime variables it was started with.
    report: Option<&'a Path>,
}

/// [`fixture_with`] a photo of grey `level` and the models installed.
///
/// The raster store is the process's, shared by the tests running at once,
/// and a raster's id is its content: each test uses a level of its own, so
/// the stand-in models' coverage, and their rasters, are its own too.
fn fixture(level: f32) -> Fixture {
    fixture_with(
        level,
        Setup {
            models: true,
            ..Default::default()
        },
    )
}

fn fixture_with(level: f32, setup: Setup<'_>) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos).unwrap();
    let photo = photos.join("image.ARW");
    std::fs::write(&photo, b"identity fixture").unwrap();
    let catalog = dir.path().join("test.rawmakase");
    let mut c = crate::catalog::Catalog::create(&catalog).unwrap();
    c.add_folder(&photos).unwrap();
    drop(c);
    let ctx = egui::Context::default();
    let library = crate::app::library::Library::load(&catalog, ctx.clone()).unwrap();
    let id = library.session.photos()[0].id;
    let mut editor = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    editor.library = Some(Box::new(library));
    editor.document.catalog_photo = Some(id);
    editor.document.opened_at(photo.clone());
    editor.document.set_image(image(level));
    let data = dir.path().join("data");
    let local = dir.path().join("local");
    if setup.models {
        rawmakase_ai_masks::fake::install_all(&local);
    }
    editor.extensions = Host::with_bundled_for_tests(
        &data,
        ID,
        program(&local, setup.endpoint, setup.report),
        rawmakase_extensions::session::QUEUE,
    );
    assert!(editor.extensions.get(ID).is_some(), "AI masks is bundled");
    Fixture {
        _dir: dir,
        editor,
        photo,
        data,
    }
}

/// The photo: 8 by 6 pixels of an even grey.
fn image(level: f32) -> Arc<CameraImage> {
    let metadata = Metadata {
        width: 8,
        height: 6,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    Arc::new(CameraImage {
        recovered: Default::default(),
        width: 8,
        height: 6,
        pixels: vec![[level; 3]; 48].into(),
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
    })
}

/// The tile `name` (Subject, Sky or Background) offers, asking for `target`.
fn tile(e: &Editor, name: &str, target: Target) -> Request {
    let (offer, why) = e
        .extensions
        .mask_tiles()
        .into_iter()
        .find(|(o, _)| o.name == name)
        .unwrap_or_else(|| panic!("no tile {name}"));
    assert_eq!(why, None);
    Request {
        generator: offer,
        target,
    }
}
fn subject(e: &Editor) -> Request {
    tile(e, "Subject", Target::NewMask)
}
fn sky(e: &Editor) -> Request {
    tile(e, "Sky", Target::NewMask)
}
fn background(e: &Editor) -> Request {
    tile(e, "Background", Target::NewMask)
}
/// The identity of mask `n`, which the edit session has given it.
fn id(e: &Editor, n: usize) -> MaskId {
    e.document.edit.recipe().masks[n]
        .id
        .expect("an identified mask")
}
/// Refining the first component of the first mask.
fn refine(e: &Editor) -> Target {
    Target::Regenerate {
        mask: id(e, 0),
        component: 0,
    }
}

/// A raster of the kind a selection registers (distinct per `seed`).
fn generated(seed: u8) -> Generated {
    let id = mask_assets::register(Bitmap {
        width: 4,
        height: 3,
        channels: 1,
        depth: 1,
        data: (0..12).map(|i| seed.wrapping_add(i)).collect(),
    })
    .unwrap();
    Generated {
        id,
        width: 4,
        height: 3,
        source: BitmapSource {
            feature: FEATURE_SUBJECT.into(),
            model: "test@0".into(),
            input: format!("{seed}"),
        },
    }
}
/// Starts a selection as a request would, without sending it.
fn begin(editor: &mut Editor, request: Request) -> u64 {
    start(editor, request, false)
}
/// As [`begin`], as aiming's click or box starts it.
fn begin_aimed(editor: &mut Editor, request: Request) -> u64 {
    start(editor, request, true)
}
fn start(editor: &mut Editor, request: Request, aimed: bool) -> u64 {
    let (generation, cancel) = editor.selection.task.start();
    let guard = Guard::of(&editor.document.edit, request.target);
    let lifecycle = editor
        .extensions
        .mask_lifecycle(&request.generator.extension)
        .unwrap();
    editor.selection.pending = Some(Pending {
        request,
        guard,
        aimed,
        input: aimed.then(|| Collector::default().input()),
        call: Call {
            load: editor.document.load_id(),
            generation,
            cancel,
            lifecycle,
            phase: Phase::Preparing,
        },
    });
    generation
}
fn finish(editor: &mut Editor, generation: u64, result: Result<Generated, Failure>) {
    let load = editor.document.load_id();
    editor.selection_done(Done {
        load,
        generation,
        result,
    });
}
/// Clicks and a box, as aiming collects them.
fn collector(clicks: Vec<Click>, bounds: Option<[f32; 4]>) -> Collector {
    let mut input = Collector::default();
    input.clicks = clicks;
    input.bounds = bounds;
    input
}
const fn at(x: f32, y: f32, positive: bool) -> Click {
    Click { x, y, positive }
}

/// Runs frames, as the app does, until `done` holds, or fails after 20 s.
fn pump(e: &mut Editor, what: &str, done: impl Fn(&Editor) -> bool) {
    let ctx = e.context.clone();
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        e.events(&ctx);
        e.extensions_frame(&ctx);
        if done(e) {
            return;
        }
        assert!(
            Instant::now() < until,
            "timed out waiting for {what}: {}",
            e.messages.line()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn settled(e: &Editor) -> bool {
    e.selection.running().is_none()
}
/// What the extension was asked so far: each request's generator and input.
fn asked(e: &Editor) -> Vec<(String, Option<ViewerInput>)> {
    e.extensions
        .masks_sent()
        .iter()
        .map(|m| (m.generator.clone(), m.input.clone()))
        .collect()
}
/// The `n`th request's clicks and box, once it is sent.
fn click(e: &mut Editor, n: usize) -> (Vec<Click>, Option<[f32; 4]>) {
    pump(e, "the request to be sent", |e| asked(e).len() > n);
    match &asked(e)[n] {
        (generator, Some(ViewerInput::Prompt { clicks, bounds })) => {
            assert_eq!(generator, rawmakase_ai_masks::SUBJECT);
            (clicks.clone(), bounds.map(|b| [b.x0, b.y0, b.x1, b.y1]))
        }
        other => panic!("asked {other:?}, not clicks"),
    }
}
/// Waits for the running request's answer and applies it.
fn answered(e: &mut Editor) {
    pump(e, "the answer", settled);
}
fn aim(e: &mut Editor, request: Request) {
    e.begin_aiming(request);
    assert!(e.selection.prompting.is_some(), "{}", e.messages.line());
}
/// The raster of component `component` of mask `mask`.
fn raster(e: &Editor, mask: usize, component: usize) -> BitmapMask {
    match &e.document.edit.recipe().masks[mask].components[component].shape {
        MaskShape::Bitmap(b) => b.clone(),
        other => panic!("not a raster: {other:?}"),
    }
}

fn draw_masking_panel(e: &mut Editor) {
    let ctx = e.context.clone();
    let frame = e.begin_edit_frame();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400., 900.),
            )),
            ..Default::default()
        },
        |ui| e.mask_panel(ui),
    );
    output.textures_delta.clear();
    e.finish_edit_frame(frame, &ctx);
}

/// A generator's name longer than a mask holds names its mask, and its
/// History step, cut short at a character's start, as Rename and the XMP
/// import cut theirs; a cut that ends on a space leaves none at the end.
#[test]
fn a_generators_long_name_is_cut_to_the_longest_a_mask_holds() {
    use crate::model::masks::MAX_NAME_BYTES;
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    let cut = "S".repeat(MAX_NAME_BYTES - 1);
    // "é" is two bytes, across the limit.
    for (n, name) in [format!("{cut}é and more"), format!("{cut} and more")]
        .into_iter()
        .enumerate()
    {
        let mut request = subject(e);
        request.generator.name = name;
        let g = begin(e, request);
        finish(e, g, Ok(generated(10 + n as u8)));
        let masks = &e.document.edit.recipe().masks;
        assert_eq!(masks.len(), n + 1);
        assert_eq!(masks[n].name, cut);
        let (steps, _) = e.document.edit.history().steps();
        assert_eq!(steps.last().unwrap().name, format!("Select {cut}"));
    }
}

#[test]
fn a_selection_becomes_one_named_mask_and_one_history_step() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    e.view.masking.overlay = false;
    let g = begin(e, subject(e));
    let renders = e.preview.task.id();
    finish(e, g, Ok(generated(10)));
    // The mask is selected with its overlay, and the photo rendered again after that so
    // the overlay is in it (a neutral mask changes no pixel otherwise).
    assert!(
        e.preview.task.id() >= renders + 2,
        "no render after selecting"
    );
    assert!(matches!(
        e.overlay(),
        crate::app::worker::Overlay::Mask { index: 0, .. }
    ));
    let masks = &e.document.edit.recipe().masks;
    assert_eq!(masks.len(), 1);
    assert_eq!(masks[0].name, "Subject");
    assert!(masks[0].adjust.is_neutral());
    let MaskShape::Bitmap(b) = &masks[0].components[0].shape else {
        panic!("not a raster")
    };
    assert_eq!((b.width, b.height, b.sampling), (4, 3, BITMAP_SAMPLING));
    assert!(!masks[0].components[0].invert);
    assert_eq!(e.document.edit.history().steps().1, 1);
    assert_eq!(
        e.document.edit.history().steps().0[0].name,
        "Select Subject"
    );
    assert_eq!(e.selected_mask(), Some(0));
    assert!(e.view.masking.overlay);
    assert!(e.document.edit.save_state().needs_save());
    assert!(e.selection.running().is_none());
    // Undo removes it in one step.
    assert!(e.document.edit.undo());
    assert!(e.document.edit.recipe().masks.is_empty());
}

#[test]
fn background_is_an_inverted_component_not_an_inverted_mask() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, background(e));
    finish(e, g, Ok(generated(20)));
    let mask = &e.document.edit.recipe().masks[0];
    assert_eq!(mask.name, "Background");
    assert!(mask.components[0].invert && !mask.invert);
    assert_eq!(
        e.document.edit.history().steps().0[0].name,
        "Select Background"
    );
}

#[test]
fn a_selection_can_join_a_mask_as_a_component() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, subject(e));
    finish(e, g, Ok(generated(30)));
    let request = tile(
        e,
        "Background",
        Target::Component {
            mask: id(e, 0),
            op: MaskOp::Subtract,
        },
    );
    let g = begin(e, request);
    finish(e, g, Ok(generated(31)));
    let mask = &e.document.edit.recipe().masks[0];
    assert_eq!(mask.components.len(), 2);
    assert_eq!(mask.components[1].op, MaskOp::Subtract);
    assert!(mask.components[1].invert);
    assert_eq!(e.selected_component().map(|(_, c)| c), Some(1));
}

/// A mask with as many components as it holds takes no generated one, and
/// the refusal names the component limit, not the mask limit.
#[test]
fn a_full_mask_refuses_another_component_for_the_component_limit() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let gradient = MaskComponent::new(MaskShape::Linear {
        from: [0.; 2],
        to: [1.; 2],
    });
    e.change_edit(None, |r| {
        r.masks.push(MaskGroup {
            components: vec![gradient; crate::model::masks::MAX_COMPONENTS],
            ..Default::default()
        })
    });
    let before = e.document.edit.recipe().masks.clone();
    let request = tile(
        e,
        "Subject",
        Target::Component {
            mask: id(e, 0),
            op: MaskOp::Add,
        },
    );
    e.request_selection(request);
    assert!(e.selection.pending.is_none());
    assert_eq!(e.document.edit.recipe().masks, before);
    assert_eq!(e.messages.line(), "A mask holds up to 32 components");
}

/// A failed selection's card keeps its request. Tried again once the mask it
/// was for is deleted, it says the masks changed, not that the photo is full.
#[test]
fn a_retry_for_a_mask_that_is_gone_says_the_masks_changed() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let gradient = MaskComponent::new(MaskShape::Linear {
        from: [0.; 2],
        to: [1.; 2],
    });
    e.change_edit(None, |r| {
        r.masks.push(MaskGroup {
            components: vec![gradient],
            ..Default::default()
        })
    });
    let request = tile(
        e,
        "Subject",
        Target::Component {
            mask: id(e, 0),
            op: MaskOp::Add,
        },
    );
    let g = begin(e, request);
    finish(e, g, Err(Failure::NoSubject));
    let request = e.selection.failure.clone().expect("a card").request;
    let refining = tile(e, "Subject", refine(e));
    e.change_edit(None, |r| r.masks.clear());
    e.request_selection(request);
    assert!(e.selection.pending.is_none());
    assert!(e.document.edit.recipe().masks.is_empty());
    assert_eq!(
        e.messages.line(),
        "The masks changed. Start Subject again from the mask you want."
    );
    // Refining a component that is gone is refused before it runs too.
    e.messages.clear_line();
    e.request_selection(refining);
    assert!(e.selection.pending.is_none());
    assert_eq!(
        e.messages.line(),
        "The masks changed. Start Subject again from the mask you want."
    );
}

/// With the masks as they were, Try again asks for the same selection.
#[test]
fn a_retry_with_the_masks_unchanged_runs_again() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, subject(e));
    finish(e, g, Ok(generated(33)));
    let request = tile(
        e,
        "Subject",
        Target::Component {
            mask: id(e, 0),
            op: MaskOp::Subtract,
        },
    );
    let g = begin(e, request.clone());
    finish(e, g, Err(Failure::NoSubject));
    e.retry_failed_selection();
    assert!(e.selection.failure.is_none());
    assert_eq!(e.selection.running(), Some(&request));
}

/// A failed selection's card keeps its request, which names its mask by
/// its identity. Tried again once a mask before it is deleted and another's
/// gradient moved, it joins that mask where it is now, not C, which now
/// sits where it was.
#[test]
fn a_retry_after_the_masks_moved_joins_its_own_mask() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let gradient = MaskComponent::new(MaskShape::Linear {
        from: [0.; 2],
        to: [1.; 2],
    });
    e.change_edit(None, |r| {
        for name in ["A", "B", "C"] {
            r.masks.push(MaskGroup {
                name: name.into(),
                components: vec![gradient.clone()],
                ..Default::default()
            })
        }
    });
    let request = tile(
        e,
        "Subject",
        Target::Component {
            mask: id(e, 1),
            op: MaskOp::Subtract,
        },
    );
    let g = begin(e, request);
    finish(e, g, Err(Failure::NoSubject));
    // Deleting A puts C where B was; C's gradient moved.
    e.change_edit(None, |r| {
        r.masks.remove(0);
        r.masks[1].components[0].shape = MaskShape::Linear {
            from: [0.5; 2],
            to: [1.; 2],
        };
    });
    let before = e.document.edit.recipe().masks.clone();
    e.retry_failed_selection();
    assert!(e.selection.failure.is_none(), "the card is gone");
    let g = e
        .selection
        .pending
        .as_ref()
        .expect("tried again")
        .call
        .generation;
    finish(e, g, Ok(generated(32)));
    let masks = &e.document.edit.recipe().masks;
    assert_eq!(masks[0].name, "B");
    assert_eq!(masks[0].components.len(), 2, "subtracted from B");
    assert_eq!(masks[1], before[1], "C is left as it was");
}

#[test]
fn failures_and_cancellation_record_no_edit() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, subject(e));
    finish(e, g, Err(Failure::NoSubject));
    assert!(e.document.edit.recipe().masks.is_empty());
    assert_eq!(e.document.edit.history().steps().1, 0);
    assert!(!e.document.edit.save_state().needs_save());
    assert_eq!(
        e.selection.failure.as_ref().map(|f| &f.failure),
        Some(&Failure::NoSubject)
    );
    assert_eq!(e.messages.line(), "No person or animal found");
    assert!(e.selection.running().is_none());

    e.selection.failure = None;
    let g = begin(e, subject(e));
    finish(e, g, Err(Failure::Cancelled));
    assert!(e.selection.failure.is_none() && e.selection.running().is_none());
    assert!(e.document.edit.recipe().masks.is_empty());
}

#[test]
fn an_obsolete_result_is_dropped_and_cannot_finish_a_newer_request() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let old = begin(e, subject(e));
    let new = begin(e, subject(e));
    assert_ne!(old, new);
    // The first one's success and failure both arrive late. Its raster is kept while
    // the newer selection runs, which could produce the same one.
    let late = generated(40);
    let late_id = late.id.clone();
    finish(e, old, Ok(late));
    finish(e, old, Err(Failure::Failed("late".into())));
    assert!(e.document.edit.recipe().masks.is_empty());
    assert!(mask_assets::is_held(&late_id));
    let held_late = late_id;
    assert!(
        e.selection.running().is_some(),
        "the newer request is still wanted"
    );
    assert!(e.selection.failure.is_none());
    let taken = generated(41);
    let taken_id = taken.id.clone();
    finish(e, new, Ok(taken));
    assert_eq!(e.document.edit.recipe().masks.len(), 1);
    assert!(mask_assets::is_held(&taken_id));
    // Once the newer one finished with another raster, the late one is let go of.
    assert!(!mask_assets::is_held(&held_late));
    // Undone, the raster stays: History still names it.
    assert!(e.document.edit.undo());
    e.discard_raster(&taken_id);
    assert!(mask_assets::is_held(&taken_id));
    assert!(
        e.document
            .edit
            .jump(e.document.edit.history().steps().0[0].at())
    );

    // A result for another photo is dropped.
    let g = begin(e, subject(e));
    let wrong_load = e.document.load_id() + 5;
    e.selection_done(Done {
        load: wrong_load,
        generation: g,
        result: Ok(generated(42)),
    });
    assert_eq!(e.document.edit.recipe().masks.len(), 1);
    // Cancelling stops it being applied even if the worker had finished, and with
    // nothing running its raster is let go of.
    e.selection.cancel();
    let stray = generated(43);
    let stray_id = stray.id.clone();
    finish(e, g, Ok(stray));
    assert_eq!(e.document.edit.recipe().masks.len(), 1);
    assert!(
        !mask_assets::is_held(&stray_id),
        "a result nobody took stays in memory"
    );
}

/// A new mask's selection asks nothing of the masks there: one added while
/// the model runs leaves the result a mask of its own after it.
#[test]
fn a_new_masks_result_is_applied_over_masks_added_meanwhile() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, subject(e));
    // The user adds a mask while the model runs.
    e.change_edit(None, |r| {
        r.masks.push(MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.; 2],
                to: [1.; 2],
            })],
            ..Default::default()
        })
    });
    finish(e, g, Ok(generated(50)));
    let masks = &e.document.edit.recipe().masks;
    assert_eq!(masks.len(), 2, "{}", e.messages.line());
    assert!(matches!(
        masks[0].components[0].shape,
        MaskShape::Linear { .. }
    ));
    assert!(matches!(masks[1].components[0].shape, MaskShape::Bitmap(_)));

    // Sliders, names and visibility survive an accepted result.
    let g = begin(e, subject(e));
    e.change_edit(None, |r| {
        r.exposure = 1.;
        r.masks[0].adjust.exposure = 0.5;
        r.masks[0].name = "Sky".into();
        r.masks[0].hidden = true;
    });
    finish(e, g, Ok(generated(51)));
    let r = e.document.edit.recipe();
    assert_eq!(r.masks.len(), 3);
    assert_eq!(
        (
            r.exposure,
            r.masks[0].adjust.exposure,
            r.masks[0].name.as_str()
        ),
        (1., 0.5, "Sky")
    );
}

#[test]
fn spots_changed_while_selecting_invalidate_the_result() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, subject(e));
    e.change_edit(None, |r| {
        r.retouch.push(crate::model::retouch::RetouchOp {
            mode: Default::default(),
            shape: crate::model::retouch::RetouchShape::Spot {
                center: [0.5, 0.5],
                radius: 0.05,
            },
            feather: 0.5,
            opacity: 1.,
            offset: [0.1, 0.],
            patch: None,
        });
    });
    finish(e, g, Ok(generated(60)));
    assert!(e.document.edit.recipe().masks.is_empty());
    // Changed and changed back is a different input, not the same one.
    let g = begin(e, subject(e));
    let before = e.document.edit.recipe().retouch.clone();
    e.change_edit(None, |r| r.retouch.clear());
    e.change_edit(None, |r| r.retouch = before);
    finish(e, g, Ok(generated(61)));
    assert_eq!(e.document.edit.recipe().masks.len(), 1);
}

#[test]
fn regeneration_replaces_only_the_raster() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, subject(e));
    finish(e, g, Ok(generated(70)));
    e.change_edit(None, |r| {
        r.masks[0].adjust.exposure = 0.7;
        r.masks[0].invert = true;
        r.masks[0].components[0].opacity = 0.5;
        r.masks[0].components[0].op = MaskOp::Intersect;
    });
    let old = e.document.edit.recipe().masks[0].components[0]
        .shape
        .clone();
    let regenerate = tile(e, "Subject", refine(e));
    let g = begin(e, regenerate.clone());
    finish(e, g, Ok(generated(71)));
    let m = &e.document.edit.recipe().masks[0];
    assert_ne!(m.components[0].shape, old);
    assert_eq!(
        (
            m.adjust.exposure,
            m.invert,
            m.components[0].opacity,
            m.components[0].op
        ),
        (0.7, true, 0.5, MaskOp::Intersect)
    );
    assert_eq!(
        e.document.edit.history().steps().0.last().unwrap().name,
        "Refine Subject"
    );

    // A failed regeneration leaves the old result in place.
    let before = e.document.edit.recipe().clone();
    let g = begin(e, regenerate.clone());
    finish(e, g, Err(Failure::Failed("boom".into())));
    assert_eq!(*e.document.edit.recipe(), before);

    // A correction to the shape while it runs cancels the result.
    let g = begin(e, regenerate);
    e.change_edit(None, |r| {
        r.masks[0].components[0].shape = MaskShape::Linear {
            from: [0.; 2],
            to: [1.; 2],
        }
    });
    let edited = e.document.edit.recipe().clone();
    finish(e, g, Ok(generated(72)));
    assert_eq!(*e.document.edit.recipe(), edited);
}

#[test]
fn a_new_photo_forgets_the_selection_that_was_running() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, subject(e));
    e.selection.clear_document();
    assert!(e.selection.running().is_none());
    finish(e, g, Ok(generated(80)));
    assert!(e.document.edit.recipe().masks.is_empty());
}

#[test]
fn a_selected_mask_survives_saving_and_reopening_without_the_store() {
    let mut f = fixture(0.2);
    let id;
    {
        let e = &mut f.editor;
        let g = begin(e, subject(e));
        let made = generated(90);
        id = made.id.clone();
        finish(e, g, Ok(made));
        assert!(e.flush());
        assert!(!e.document.edit.save_state().needs_save());
    }
    // The raster is in the catalog now; the process forgets it and reads it back.
    let catalog = f.editor.library.as_ref().unwrap().session.catalog();
    let loaded = catalog
        .load_edit(f.editor.document.catalog_photo.unwrap(), &f.photo)
        .unwrap()
        .unwrap();
    assert_eq!(
        loaded.recipe.mask_asset_ids().collect::<Vec<_>>(),
        [id.as_str()]
    );
    assert!(mask_assets::unsaved([id.as_str()]).is_empty());
    let read = catalog.mask_asset_loader().load(&id).unwrap().unwrap();
    assert_eq!(read.data, (0..12).map(|i| 90 + i).collect::<Vec<u8>>());
}

/// The text the Masking drawer paints, one entry per label.
fn masking_panel_texts(e: &mut Editor) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
            egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
            _ => {}
        }
    }
    let ctx = e.context.clone();
    let frame = e.begin_edit_frame();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400., 1400.),
            )),
            ..Default::default()
        },
        |ui| e.mask_panel(ui),
    );
    output.textures_delta.clear();
    e.finish_edit_frame(frame, &ctx);
    let mut out = Vec::new();
    output.shapes.iter().for_each(|s| walk(&s.shape, &mut out));
    out
}

/// How often the drawer says `text`.
fn said(e: &mut Editor, text: &str) -> usize {
    masking_panel_texts(e).iter().filter(|t| *t == text).count()
}

/// What a selection is doing or why it failed is said once in the drawer,
/// also while a generated component is selected, whose Regenerate showed it
/// a second time, under the component, whatever the selection was for.
#[test]
fn a_selections_status_is_said_once_with_a_generated_component_selected() {
    let mut f = fixture(0.41);
    let e = &mut f.editor;
    let g = begin(e, subject(e));
    finish(e, g, Ok(generated(41)));
    let mask = e.document.edit.mask_id(0).expect("the mask");
    e.view.masking.select_after_selection(mask, 0, &e.context);
    let source = masking_panel_texts(e)
        .into_iter()
        .filter(|t| t.starts_with("Found by"))
        .count();
    assert_eq!(source, 1, "the component is shown");

    // A new mask's selection failed.
    e.selection.failure = Some(Failed {
        request: subject(e),
        failure: Failure::NoSubject,
        guard: Guard::of(&e.document.edit, Target::NewMask),
        input: None,
        aimed: false,
    });
    assert_eq!(said(e, "No person or animal found"), 1);
    assert_eq!(said(e, "Try again"), 1);
    assert_eq!(said(e, "Dismiss"), 1);

    // The component's own regeneration failed.
    e.selection.failure = Some(Failed {
        request: tile(e, "Subject", refine(e)),
        failure: Failure::Failed("boom".into()),
        guard: Guard::of(&e.document.edit, refine(e)),
        input: None,
        aimed: false,
    });
    assert_eq!(said(e, "Selection failed: boom"), 1);
    assert_eq!(said(e, "Try again"), 1);
    e.selection.failure = None;

    // Running, for a new mask and for the component.
    let g = begin(e, sky(e));
    assert_eq!(said(e, "Finding the sky…"), 1);
    finish(e, g, Err(Failure::Cancelled));
    let g = begin(e, tile(e, "Subject", refine(e)));
    assert_eq!(said(e, "Finding the subject…"), 1);

    // A setup waiting while the component regenerates: the top shows the
    // progress in place of the setup card, so the card is under the component.
    let setup = Prompt::Setup {
        request: sky(e),
        setup: NeedsSetup {
            what: "the sky model".into(),
            bytes: 243_000_000,
        },
        guard: Guard::of(&e.document.edit, Target::NewMask),
        then: Resume::Select,
    };
    e.selection.prompt = Some(setup);
    assert_eq!(said(e, "Before “Select Sky” can run"), 1);
    assert_eq!(said(e, "Finding the subject…"), 1);
    finish(e, g, Err(Failure::Cancelled));
    // And with nothing running, in the tiles' place.
    assert_eq!(said(e, "Before “Select Sky” can run"), 1);
    e.selection.prompt = None;

    // Refining the component with clicks, and the clicks found nothing: said
    // in the clicking card, which can try again.
    let mut prompting = Prompting::new(
        tile(e, "Subject", refine(e)),
        Some((id(e, 0), 0)),
        &e.document.edit,
    );
    prompting.input = collector(vec![at(0.5, 0.5, true)], None);
    e.selection.prompting = Some(prompting);
    e.selection.failure = Some(Failed {
        request: tile(e, "Subject", refine(e)),
        failure: Failure::NothingThere,
        guard: Guard::of(&e.document.edit, refine(e)),
        input: None,
        aimed: false,
    });
    assert_eq!(
        said(e, "Nothing selected there; click on the subject itself"),
        1
    );
    assert_eq!(said(e, "Try again"), 1);
}

/// A generated component's Regenerate and Refine with Clicks… are in the menu
/// on its row's "…", and ask for the component, not a new mask.
#[test]
fn regenerate_and_refine_are_in_the_generated_components_menu() {
    use egui_kittest::kittest::Queryable;
    let mut f = fixture(0.43);
    let e = &mut f.editor;
    let g = begin(e, subject(e));
    finish(e, g, Ok(generated(43)));
    e.select_mask(Some(0), Some(0));
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(360., 1400.))
        .with_step_dt(0.05)
        .build_ui_state(
            |ui, f: &mut Fixture| {
                let frame = f.editor.begin_edit_frame();
                f.editor.mask_panel(ui);
                f.editor.finish_edit_frame(frame, ui.ctx());
            },
            f,
        );
    harness.run_steps(4);
    let open = |h: &mut egui_kittest::Harness<'_, Fixture>, item: &str| {
        h.get_by_label("Subject component actions").click();
        h.run_steps(4);
        h.get_by_label(item).click();
        h.run_steps(4);
    };
    open(&mut harness, "Regenerate");
    let e = &mut harness.state_mut().editor;
    let mask = e.document.edit.mask_id(0).expect("the mask");
    let target = e.selection.running().map(|r| r.target);
    let regenerate = Target::Regenerate { mask, component: 0 };
    assert_eq!(target, Some(regenerate));
    harness.state_mut().editor.cancel_selection();
    harness.run_steps(4);

    open(&mut harness, "Refine with Clicks…");
    let prompting = harness.state().editor.selection.prompting.as_ref();
    assert_eq!(prompting.and_then(|p| p.applied), Some((mask, 0)));
}

#[test]
fn the_drawer_draws_in_every_state_a_selection_can_be_in() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    draw_masking_panel(e);
    let g = begin(e, subject(e));
    draw_masking_panel(e); // running
    finish(e, g, Ok(generated(100)));
    draw_masking_panel(e); // with a generated component selected
    let guard = Guard::of(&e.document.edit, Target::NewMask);
    e.selection.failure = Some(Failed {
        request: subject(e),
        failure: Failure::NoSubject,
        guard,
        input: None,
        aimed: false,
    });
    draw_masking_panel(e);
    e.selection.failure = None;
    let mut prompting = Prompting::new(subject(e), None, &e.document.edit);
    prompting.input = collector(vec![at(0.5, 0.5, true)], Some([0.1, 0.1, 0.9, 0.9]));
    e.selection.prompting = Some(prompting);
    draw_masking_panel(e);
    e.selection.prompting = None;
    e.selection.prompt = Some(Prompt::Setup {
        request: subject(e),
        setup: NeedsSetup {
            what: "the selection models".into(),
            bytes: 270_000_000,
        },
        guard: Guard::of(&e.document.edit, Target::NewMask),
        then: Resume::Select,
    });
    draw_masking_panel(e);
    e.library = None;
    draw_masking_panel(e); // disabled with its reason
}

/// A click's result belongs to the aiming that clicked. Aiming that begins
/// while it runs (a setup finishing, waiting to aim) takes up nothing of it:
/// its first click makes its own mask, rather than refining the one the
/// earlier aiming's click made or refined.
#[test]
fn a_new_aiming_takes_up_nothing_of_an_earlier_aimings_result() {
    let mut f = fixture(0.27);
    let e = &mut f.editor;
    three_masks(e, [true, true]);
    // The click that asked for the setup was made aiming, in Masking.
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    let waiting = subject(e);
    e.selection.prompt = Some(Prompt::Setup {
        request: waiting.clone(),
        setup: NeedsSetup {
            what: "the selection models".into(),
            bytes: 270_000_000,
        },
        guard: Guard::of(&e.document.edit, Target::NewMask),
        then: Resume::Aim,
    });
    // Refining B by hand, a click in flight.
    e.begin_refining(1, 0);
    let g = begin_aimed(
        e,
        tile(
            e,
            "Subject",
            Target::Regenerate {
                mask: id(e, 1),
                component: 0,
            },
        ),
    );
    // The setup finishes: aiming for a new mask begins.
    e.mask_setup_done(
        &waiting.generator.extension,
        &waiting.generator.generator,
        Ok(serde_json::Value::Null),
    );
    let p = e.selection.prompting.as_ref().expect("aiming again");
    assert_eq!(p.request, waiting);
    finish(e, g, Ok(generated(120)));
    let p = e.selection.prompting.as_ref().expect("still aiming");
    assert_eq!(p.applied, None);
    assert_eq!(p.target(), Target::NewMask);
}

/// A setup resumes as its request was made, not as aiming is when the
/// download was asked for: a click whose aiming ended while it ran (Done)
/// goes back to aiming once set up, so the raster B was being refined by
/// hand is never found again by itself; an automatic request made while
/// aiming at something else runs again by itself.
#[test]
fn a_setup_resumes_as_its_request_was_made() {
    use crate::app::develop::state::Tool;
    let setup = || {
        Failure::NeedsSetup(NeedsSetup {
            what: "the selection models".into(),
            bytes: 270_000_000,
        })
    };
    let mut f = fixture(0.29);
    let e = &mut f.editor;
    three_masks(e, [true, true]);
    e.view.set_tool(Tool::Mask);
    e.begin_refining(1, 0);
    let refining = e
        .selection
        .prompting
        .as_ref()
        .expect("aiming")
        .request
        .clone();
    let g = begin_aimed(e, refining.clone());
    // Done while the click runs.
    e.selection.end_prompting();
    finish(e, g, Err(setup()));
    let Some(Prompt::Setup { then, .. }) = &e.selection.prompt else {
        panic!("a setup card")
    };
    assert_eq!(*then, Resume::Aim);
    let before = e.document.edit.recipe().masks.clone();
    e.mask_setup_done(
        &refining.generator.extension,
        &refining.generator.generator,
        Ok(serde_json::Value::Null),
    );
    assert!(e.selection.pending.is_none(), "nothing found by itself");
    assert_eq!(e.document.edit.recipe().masks, before);
    let p = e.selection.prompting.as_ref().expect("aiming at B again");
    assert_eq!(p.request.target, refining.target);

    // Sky from C's Add menu while aiming at a new mask: it runs again.
    let mut f = fixture(0.29);
    let e = &mut f.editor;
    three_masks(e, [true, true]);
    e.view.set_tool(Tool::Mask);
    aim(e, subject(e));
    let g = begin(e, sky(e));
    finish(e, g, Err(setup()));
    let Some(Prompt::Setup { then, .. }) = &e.selection.prompt else {
        panic!("a setup card")
    };
    assert_eq!(*then, Resume::Select);
}

/// One frame of the Masking panel with `events`, as its accessibility tree.
fn masking_panel_tree(e: &mut Editor, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
    let ctx = e.context.clone();
    ctx.enable_accesskit();
    let frame = e.begin_edit_frame();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400., 900.),
            )),
            events,
            ..Default::default()
        },
        |ui| e.mask_panel(ui),
    );
    output.textures_delta.clear();
    e.finish_edit_frame(frame, &ctx);
    output
        .platform_output
        .accesskit_update
        .expect("accessibility is on")
}
/// Clicks the Masking panel's button `label`.
fn click_in_masking_panel(e: &mut Editor, label: &str) {
    let tree = masking_panel_tree(e, vec![]);
    let node = crate::app::testing::labelled(&tree, label).unwrap_or_else(|| panic!("no {label}"));
    let at = crate::app::testing::centre(node);
    for events in crate::app::testing::press_and_release(at) {
        masking_panel_tree(e, events);
    }
}

/// Try again on the aiming card retries the request that failed: Sky from
/// C's Add menu, which found nothing while aiming at a new mask, runs again
/// as it was asked, not as aiming's clicks.
#[test]
fn the_aiming_cards_try_again_retries_the_request_that_failed() {
    use crate::app::develop::state::Tool;
    let mut f = fixture(0.33);
    let e = &mut f.editor;
    three_masks(e, [true, true]);
    e.view.set_tool(Tool::Mask);
    aim(e, subject(e));
    let sky = tile(
        e,
        "Sky",
        Target::Component {
            mask: id(e, 2),
            op: MaskOp::Add,
        },
    );
    let g = begin(e, sky.clone());
    finish(e, g, Err(Failure::NoSky));
    assert!(e.selection.prompting.is_some(), "still aiming");
    click_in_masking_panel(e, "Try again");
    assert_eq!(e.selection.running(), Some(&sky));
    assert!(e.selection.failure.is_none());
    answered(e);
}

/// Aiming at B with a click that found nothing there: `then` runs on the
/// aiming card with the failure shown.
fn aimed_click_failed_on_b(e: &mut Editor) {
    use crate::app::develop::state::Tool;
    three_masks(e, [false, false]);
    e.view.set_tool(Tool::Mask);
    let request = tile(
        e,
        "Subject",
        Target::Component {
            mask: id(e, 1),
            op: MaskOp::Subtract,
        },
    );
    aim(e, request);
    let p = e.selection.prompting.as_mut().expect("aiming");
    p.input = collector(vec![at(0.5, 0.5, true)], None);
    e.run_prompt();
    let g = e
        .selection
        .pending
        .as_ref()
        .expect("the click")
        .call
        .generation;
    finish(e, g, Err(Failure::NothingThere));
    assert!(e.selection.failure.is_some());
}

/// The aiming card's Try again once the mask aimed at was deleted says the
/// masks changed and ends that aiming too, which could only refuse every
/// click after.
#[test]
fn trying_again_once_the_mask_aimed_at_is_gone_ends_the_aiming() {
    let mut f = fixture(0.36);
    let e = &mut f.editor;
    aimed_click_failed_on_b(e);
    e.change_edit(None, |r| {
        r.masks.remove(1);
    });
    click_in_masking_panel(e, "Try again");
    assert!(e.selection.pending.is_none());
    assert!(e.selection.failure.is_none());
    assert!(e.selection.prompting.is_none(), "aiming ended");
    assert_eq!(
        e.messages.line(),
        "The masks changed. Start Subject again from the mask you want."
    );
}

/// Start over forgets the clicks and the failure they ended in: no Try
/// again is left to send the clicks forgotten.
#[test]
fn start_over_forgets_the_failure_with_the_clicks() {
    let mut f = fixture(0.37);
    let e = &mut f.editor;
    aimed_click_failed_on_b(e);
    assert_eq!(said(e, "Try again"), 1);
    click_in_masking_panel(e, "Start over");
    assert!(e.selection.failure.is_none());
    assert_eq!(said(e, "Try again"), 0);
    let p = e.selection.prompting.as_ref().expect("still aiming");
    assert!(p.input.clicks.is_empty());
}

/// Try again on the drawer's card, for a click that failed after its
/// aiming ended (Done while it ran), sends that click again: B's raster,
/// refined by hand, is not found again by itself.
#[test]
fn the_cards_try_again_retries_a_click_with_its_clicks() {
    use crate::app::develop::state::Tool;
    let mut f = fixture(0.34);
    let e = &mut f.editor;
    three_masks(e, [true, true]);
    e.view.set_tool(Tool::Mask);
    e.begin_refining(1, 0);
    let p = e.selection.prompting.as_mut().expect("aiming");
    p.input = collector(vec![at(0.5, 0.5, true)], None);
    let clicked = p.input.input();
    e.run_prompt();
    let refining = e.selection.running().cloned().expect("the click runs");
    let g = e.selection.pending.as_ref().unwrap().call.generation;
    e.selection.end_prompting();
    finish(e, g, Err(Failure::NothingThere));
    click_in_masking_panel(e, "Try again");
    assert_eq!(e.selection.running(), Some(&refining));
    let pending = e.selection.pending.as_ref().unwrap();
    assert_eq!(pending.input.as_ref(), Some(&clicked), "with its click");
    assert!(!pending.aimed, "no aiming refines its result");
    answered(e);
}

/// A setup that finishes while another selection runs (one started from a
/// component's Refine or Regenerate, which the setup card doesn't hide) can't
/// go on by itself: the user is told to ask again, rather than seeing
/// "installed" and then nothing.
#[test]
fn a_setup_finishing_during_another_selection_says_to_ask_again() {
    let mut f = fixture(0.27);
    let e = &mut f.editor;
    let waiting = subject(e);
    e.selection.prompt = Some(Prompt::Setup {
        request: waiting.clone(),
        setup: NeedsSetup {
            what: "the selection models".into(),
            bytes: 270_000_000,
        },
        guard: Guard::of(&e.document.edit, Target::NewMask),
        then: Resume::Select,
    });
    let g = begin(e, sky(e));
    e.mask_setup_done(
        &waiting.generator.extension,
        &waiting.generator.generator,
        Ok(serde_json::Value::Null),
    );
    assert_eq!(e.selection.prompt, None);
    assert!(
        e.messages.line().contains("Select Subject again"),
        "{}",
        e.messages.line()
    );
    finish(e, g, Err(Failure::Cancelled));
}

/// The drawer offers Subject, Sky and Background in that order, as it always
/// did, whatever order the extension lists them in, and each asks its own
/// generator: Background is Subject's, inverted.
#[test]
fn the_tiles_are_subject_sky_and_background() {
    let f = fixture(0.2);
    let tiles = f.editor.extensions.mask_tiles();
    let tiles = super::ui::ordered(tiles);
    let named: Vec<_> = tiles
        .iter()
        .map(|(o, _)| (o.name.as_str(), o.generator.as_str(), o.invert, o.feature()))
        .collect();
    assert_eq!(
        named,
        [
            ("Subject", "subject", false, Some(Feature::Subject)),
            ("Sky", "sky", false, Some(Feature::Sky)),
            ("Background", "subject", true, Some(Feature::Background)),
        ]
    );
    // Subject aims; Sky doesn't.
    assert!(tiles[0].0.takes_prompt() && !tiles[1].0.takes_prompt());
    assert_eq!(
        tiles[0].0.aim_hint(),
        "Click the subject on the photo, or drag a box around it"
    );
}

#[test]
fn aiming_starts_with_nothing_and_each_click_refines_the_same_mask() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    e.selection.prompting = Some(Prompting::new(subject(e), None, &e.document.edit));
    // Outside the photo, and a leave-out click before anything is selected, do nothing.
    e.prompt_click([1.5, 0.5], true);
    e.prompt_click([0.5, 0.5], false);
    assert!(e.selection.running().is_none());
    assert!(
        e.selection
            .prompting
            .as_ref()
            .unwrap()
            .input
            .clicks
            .is_empty()
    );
    // A first result makes the mask and remembers it; later ones replace its raster.
    let g = begin_aimed(e, subject(e));
    finish(e, g, Ok(generated(110)));
    assert_eq!(
        e.selection.prompting.as_ref().unwrap().applied,
        Some((id(e, 0), 0))
    );
    let g = begin_aimed(e, tile(e, "Subject", refine(e)));
    finish(e, g, Ok(generated(111)));
    assert_eq!(e.document.edit.recipe().masks.len(), 1);
    assert_eq!(
        e.document.edit.history().steps().0.last().unwrap().name,
        "Refine Subject"
    );
    // Done ends aiming and leaves the mask; leaving the photo does too.
    e.selection.end_prompting();
    assert!(e.selection.prompting.is_none() && e.document.edit.recipe().masks.len() == 1);
    // Boxes too small to be a drag are ignored.
    e.selection.prompting = Some(Prompting::new(subject(e), None, &e.document.edit));
    e.prompt_box([0.5, 0.5], [0.501, 0.501]);
    assert!(
        e.selection
            .prompting
            .as_ref()
            .unwrap()
            .input
            .bounds
            .is_none()
    );
    e.selection.clear_document();
    assert!(e.selection.prompting.is_none());
}

#[test]
fn sky_is_a_plain_mask_of_its_own_and_background_is_the_inverted_subject() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, sky(e));
    let mut made = generated(120);
    made.source.feature = FEATURE_SKY.into();
    finish(e, g, Ok(made));
    let m = &e.document.edit.recipe().masks[0];
    assert_eq!(m.name, "Sky");
    assert!(!m.components[0].invert);
    assert_eq!(m.components[0].shape.kind(), "Sky");
    let MaskShape::Bitmap(b) = &m.components[0].shape else {
        panic!()
    };
    assert_eq!(feature_of(b, false), Feature::Sky);
    assert_eq!(feature_of(b, true), Feature::Sky);
    assert_eq!(e.document.edit.history().steps().0[0].name, "Select Sky");
    // A photo without sky says so and adds nothing.
    let g = begin(e, sky(e));
    finish(e, g, Err(Failure::NoSky));
    assert_eq!(e.messages.line(), "No sky found");
    assert_eq!(e.document.edit.recipe().masks.len(), 1);
}

#[test]
fn a_different_mask_of_the_same_kind_in_the_same_place_is_not_the_one_asked_for() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let line = |to: f32| MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.; 2],
            to: [to; 2],
        })],
        ..Default::default()
    };
    e.change_edit(None, |r| r.masks.push(line(1.)));
    let request = tile(
        e,
        "Subject",
        Target::Component {
            mask: id(e, 0),
            op: MaskOp::Add,
        },
    );
    let g = begin(e, request);
    // Undo, a snapshot: another linear gradient now sits where the first one was.
    e.change_edit(None, |r| r.masks[0] = line(0.5));
    finish(e, g, Ok(generated(140)));
    assert_eq!(e.document.edit.recipe().masks[0].components.len(), 1);
}

#[test]
fn a_box_starts_over_without_the_clicks_before_it() {
    let f = fixture(0.2);
    let mut p = Prompting::new(subject(&f.editor), None, &f.editor.document.edit);
    p.input = collector(vec![at(0.2, 0.2, true)], None);
    assert!(p.input.drag([0.3, 0.3], [0.7, 0.8]));
    assert!(p.input.clicks.is_empty());
    assert_eq!(p.input.bounds, Some([0.3, 0.3, 0.7, 0.8]));
}

#[test]
fn a_stale_result_does_not_drop_the_raster_a_running_selection_may_share() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let old = begin(e, subject(e));
    let new = begin(e, subject(e));
    // Both produce the same coverage: one ID. The stale one arrives first.
    finish(e, old, Ok(generated(150)));
    let same = generated(150);
    let id = same.id.clone();
    assert!(mask_assets::is_held(&id));
    finish(e, new, Ok(same));
    assert_eq!(e.document.edit.recipe().masks.len(), 1);
    assert!(mask_assets::resolve(&id).is_ok());
}

#[test]
fn a_camera_exposure_change_while_selecting_invalidates_the_result() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, subject(e));
    e.change_edit(None, |r| r.camera_exposure += 0.5);
    finish(e, g, Ok(generated(160)));
    assert!(e.document.edit.recipe().masks.is_empty());
}

#[test]
fn a_saved_mask_is_labelled_from_its_provenance_alone() {
    let source = |feature: &str| BitmapMask {
        source: Some(BitmapSource {
            feature: feature.into(),
            model: "m@0".into(),
            input: "i".into(),
        }),
        id: "x".into(),
        width: 4,
        height: 3,
        sampling: BITMAP_SAMPLING,
    };
    let subject = source(FEATURE_SUBJECT);
    let sky = source(FEATURE_SKY);
    let other = source("someone-else/thing");
    assert_eq!(
        [
            feature_of(&subject, false),
            feature_of(&subject, true),
            feature_of(&sky, true),
            feature_of(&other, false),
        ],
        [
            Feature::Subject,
            Feature::Background,
            Feature::Sky,
            Feature::Subject
        ]
    );
    assert_eq!(
        [&subject, &sky, &other].map(source_text),
        [
            "Found by the subject models",
            "Found by the sky detector",
            "A raster mask",
        ]
    );
}

/// A raster saved before extensions, by Select Subject or Sky (and one that
/// saved no provenance, which only Select Subject made), finds the bundled
/// generator again by its provenance: Subject's, named Background when
/// inverted, or Sky's. Refining is offered only by Subject's, which takes
/// clicks, as before.
#[test]
fn rasters_saved_before_extensions_find_the_bundled_generators() {
    let f = fixture(0.2);
    let e = &f.editor;
    let saved = |feature: Option<&str>| BitmapMask {
        source: feature.map(|feature| BitmapSource {
            feature: feature.into(),
            model: "sam2.1-hiera-small@0123456789abcdef".into(),
            input: "0123456789abcdef".into(),
        }),
        id: "x".into(),
        width: 4,
        height: 3,
        sampling: BITMAP_SAMPLING,
    };
    let found = |feature, invert| {
        let offer = e.raster_generator(&saved(feature), invert).unwrap();
        (offer.extension, offer.generator, offer.name, offer.invert)
    };
    let of = |generator: &str, name: &str, invert| {
        (
            ID.to_string(),
            generator.to_string(),
            name.to_string(),
            invert,
        )
    };
    assert_eq!(
        found(Some(FEATURE_SUBJECT), false),
        of(FEATURE_SUBJECT, "Subject", false)
    );
    assert_eq!(
        found(Some(FEATURE_SUBJECT), true),
        of(FEATURE_SUBJECT, "Background", true)
    );
    assert_eq!(
        found(Some(FEATURE_SKY), false),
        of(FEATURE_SKY, "Sky", false)
    );
    assert_eq!(found(None, false), of(FEATURE_SUBJECT, "Subject", false));
    assert!(
        e.raster_generator(&saved(Some(FEATURE_SUBJECT)), false)
            .unwrap()
            .takes_prompt()
    );
    assert!(
        !e.raster_generator(&saved(Some(FEATURE_SKY)), false)
            .unwrap()
            .takes_prompt()
    );
    // Labelled as before, from the provenance alone.
    assert_eq!(
        e.raster_source_text(&saved(Some(FEATURE_SUBJECT))),
        "Found by the subject models"
    );
    assert_eq!(
        e.raster_source_text(&saved(Some(FEATURE_SKY))),
        "Found by the sky detector"
    );
}

/// What the extension makes records what Select Subject and Sky recorded:
/// `subject` for Subject and Background, `sky` for Sky, the network that
/// made it, and an input identity of the same form. Automatic Subject,
/// Background and Sky each ask their own generator with no input, and the
/// coverage is the models' at the input's size.
#[test]
fn each_tile_asks_its_generator_and_records_what_made_the_mask() {
    let mut f = fixture(0.21);
    let e = &mut f.editor;
    for (n, request) in [subject(e), sky(e), background(e)].into_iter().enumerate() {
        e.request_selection(request.clone());
        answered(e);
        assert_eq!(
            e.document.edit.recipe().masks.len(),
            n + 1,
            "{}",
            e.messages.line()
        );
        // The bundled generators' ids are the built-in selections' features,
        // which their rasters' input identities are made from.
        let generator = if request.generator.name == "Sky" {
            FEATURE_SKY
        } else {
            FEATURE_SUBJECT
        };
        assert_eq!(asked(e)[n], (generator.to_string(), None));
    }
    let masks = &e.document.edit.recipe().masks;
    assert_eq!(
        masks.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
        ["Subject", "Sky", "Background"]
    );
    let sources: Vec<_> = (0..3).map(|m| raster(e, m, 0).source.unwrap()).collect();
    assert_eq!(
        sources
            .iter()
            .map(|s| s.feature.as_str())
            .collect::<Vec<_>>(),
        [FEATURE_SUBJECT, FEATURE_SKY, FEATURE_SUBJECT]
    );
    assert!(sources[0].model.starts_with("sam2.1-hiera-small@"));
    assert!(sources[1].model.starts_with("upernet-convnext-base@"));
    assert_eq!(sources[0].model, sources[2].model);
    for s in &sources {
        assert_eq!(s.input.len(), 16, "{}", s.input);
        assert!(s.input.chars().all(|c| c.is_ascii_hexdigit()));
    }
    // Subject and Background asked the same thing of the same photo.
    assert_eq!(sources[0].input, sources[2].input);
    assert_ne!(sources[0].input, sources[1].input);
    assert!(masks[2].components[0].invert && !masks[0].components[0].invert);
    let subject = raster(e, 0, 0);
    let pixels = mask_assets::resolve(&subject.id).unwrap();
    assert_eq!(
        (pixels.width, pixels.height),
        (subject.width, subject.height)
    );
    // The stand-in's Subject is the left half of the photo.
    let row = &pixels.data[..pixels.width as usize];
    assert!(row[0] > 0 && row[row.len() - 1] == 0, "{row:?}");
}

/// A tile for a generator that only aims asks the limit before aiming
/// begins, not first at the click: on a full photo no aiming starts.
#[test]
fn a_full_photo_is_not_aimed_at() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    let one = MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.; 2],
            to: [1.; 2],
        })],
        ..Default::default()
    };
    e.change_edit(None, |r| {
        r.masks = vec![one; crate::model::masks::MAX_GROUPS]
    });
    let mut request = subject(e);
    request.generator.auto = false;
    e.request_selection(request);
    assert!(e.selection.prompting.is_none(), "no aiming");
    assert!(e.selection.pending.is_none());
    assert_eq!(e.messages.line(), "A photo holds up to 16 masks");
}

/// A setup that resumes aiming once its download finishes asks the limit
/// as the tile does: masks made meanwhile that fill the photo start no
/// aiming.
#[test]
fn a_setup_resumed_on_a_full_photo_starts_no_aiming() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    let waiting = subject(e);
    e.selection.prompt = Some(Prompt::Setup {
        request: waiting.clone(),
        setup: NeedsSetup {
            what: "the selection models".into(),
            bytes: 270_000_000,
        },
        guard: Guard::of(&e.document.edit, Target::NewMask),
        then: Resume::Aim,
    });
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    let one = MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.; 2],
            to: [1.; 2],
        })],
        ..Default::default()
    };
    e.change_edit(None, |r| {
        r.masks = vec![one; crate::model::masks::MAX_GROUPS]
    });
    e.mask_setup_done(
        &waiting.generator.extension,
        &waiting.generator.generator,
        Ok(serde_json::Value::Null),
    );
    assert!(e.selection.prompting.is_none(), "no aiming");
    assert_eq!(e.messages.line(), "A photo holds up to 16 masks");
}

/// A failed selection's card offers to aim instead. A mask made since can
/// fill the photo: "Click the subject…" then starts no aiming, as the tile
/// doesn't, rather than aiming that refuses each click.
#[test]
fn aiming_from_a_failed_selections_card_on_a_full_photo_starts_no_aiming() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    let gradient = MaskComponent::new(MaskShape::Linear {
        from: [0.; 2],
        to: [1.; 2],
    });
    let one = MaskGroup {
        components: vec![gradient],
        ..Default::default()
    };
    e.change_edit(None, |r| {
        r.masks = vec![one.clone(); crate::model::masks::MAX_GROUPS - 1]
    });
    let g = begin(e, subject(e));
    finish(e, g, Err(Failure::NoSubject));
    let request = e.selection.failure.clone().expect("a card").request;
    e.change_edit(None, |r| r.masks.push(one));
    let before = e.document.edit.recipe().masks.clone();
    // The card's "Click the subject…", then a click on the photo.
    e.begin_aiming(request);
    assert!(e.selection.prompting.is_none(), "no aiming");
    assert_eq!(e.messages.line(), "A photo holds up to 16 masks");
    e.prompt_click([0.5, 0.5], true);
    assert!(e.selection.pending.is_none());
    assert_eq!(e.document.edit.recipe().masks, before);
}

/// Aiming is checked against the limits at every click, not only when it
/// began: a mask duplicated meanwhile can fill the photo, and components
/// added meanwhile can fill the mask aimed at.
#[test]
fn an_aimed_selection_never_passes_the_limits() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    let gradient = MaskComponent::new(MaskShape::Linear {
        from: [0.; 2],
        to: [1.; 2],
    });
    e.change_edit(None, |r| {
        r.masks = vec![
            MaskGroup {
                components: vec![gradient.clone()],
                ..Default::default()
            };
            crate::model::masks::MAX_GROUPS - 1
        ]
    });
    aim(e, subject(e));
    e.change_edit(None, |r| {
        crate::model::masks::duplicate(&mut r.masks, 0).unwrap();
    });
    let before = e.document.edit.recipe().masks.clone();
    e.prompt_click([0.5, 0.5], true);
    if e.selection.pending.is_some() {
        answered(e);
    }
    assert_eq!(e.document.edit.recipe().masks, before);
    assert_eq!(e.messages.line(), "A photo holds up to 16 masks");

    e.selection.end_prompting();
    let request = tile(
        e,
        "Subject",
        Target::Component {
            mask: id(e, 0),
            op: MaskOp::Add,
        },
    );
    aim(e, request.clone());
    e.change_edit(None, |r| {
        r.masks[0].components = vec![gradient; crate::model::masks::MAX_COMPONENTS]
    });
    let before = e.document.edit.recipe().masks.clone();
    e.prompt_click([0.5, 0.5], true);
    if e.selection.pending.is_some() {
        answered(e);
    }
    assert_eq!(e.document.edit.recipe().masks, before);
    // The mask aimed at is still the one aimed at, now full.
    assert_eq!(e.messages.line(), "A mask holds up to 32 components");
    e.selection.end_prompting();
    // Aiming that would begin on a full mask, as a failed selection's card
    // or a finished setup begins it, is refused for the limit before it
    // starts.
    e.begin_aiming(request);
    assert!(e.selection.prompting.is_none(), "no aiming");
    assert_eq!(e.messages.line(), "A mask holds up to 32 components");
    e.prompt_click([0.5, 0.5], true);
    assert!(e.selection.pending.is_none());
    assert_eq!(e.document.edit.recipe().masks, before);
}

/// Pins of what each gesture asks the generator (#965): a box, then clicks
/// that each ask for the box with every click so far; every result after the
/// first refines the mask the first made; a new box starts over.
#[test]
fn a_box_and_then_clicks_ask_for_the_box_with_every_click() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    aim(e, subject(e));
    e.prompt_box([0.8, 0.9], [0.2, 0.1]);
    let bounds = Some([0.2, 0.1, 0.8, 0.9]);
    assert_eq!(click(e, 0), (vec![], bounds));
    assert_eq!(e.selection.pending.as_ref().unwrap().request, subject(e));
    answered(e);
    e.prompt_click([0.5, 0.5], true);
    assert_eq!(click(e, 1), (vec![at(0.5, 0.5, true)], bounds));
    // Every result after the first refines the mask the first one made.
    assert_eq!(
        e.selection.pending.as_ref().unwrap().request.target,
        refine(e)
    );
    answered(e);
    e.prompt_click([0.3, 0.4], false);
    assert_eq!(
        click(e, 2),
        (vec![at(0.5, 0.5, true), at(0.3, 0.4, false)], bounds)
    );
    answered(e);
    assert_eq!(e.document.edit.recipe().masks.len(), 1);
    assert_eq!(e.document.edit.history().steps().1, 3, "one step each");
    // A new box starts over: it is sent without the clicks before it.
    e.prompt_box([0.1, 0.1], [0.4, 0.4]);
    assert_eq!(click(e, 3), (vec![], Some([0.1, 0.1, 0.4, 0.4])));
    answered(e);

    // Clicks and boxes while a selection runs are ignored, not queued.
    e.selection.end_prompting();
    aim(e, tile(e, "Subject", Target::NewMask));
    e.prompt_click([0.5, 0.5], true);
    e.prompt_click([0.6, 0.6], true);
    e.prompt_box([0.1, 0.1], [0.9, 0.9]);
    let p = e.selection.prompting.as_ref().unwrap();
    assert_eq!((p.input.clicks.len(), p.input.bounds), (1, None));
    assert_eq!(click(e, 4).0, [at(0.5, 0.5, true)]);
    answered(e);
    assert_eq!(asked(e).len(), 5, "nothing else was sent");
    // Once it has answered, the next click is taken, and the lost ones are not.
    e.prompt_click([0.7, 0.7], true);
    assert_eq!(click(e, 5).0, [at(0.5, 0.5, true), at(0.7, 0.7, true)]);
    answered(e);

    // Clicks past the limit ask again without the extra point.
    e.selection.prompting.as_mut().unwrap().input =
        collector(vec![at(0.5, 0.5, true); MAX_CLICKS], None);
    e.prompt_click([0.1, 0.1], true);
    let (sent, _) = click(e, 6);
    assert_eq!(sent.len(), MAX_CLICKS);
    assert!(!sent.contains(&at(0.1, 0.1, true)));
    answered(e);

    // A drag under a hundredth of the photo is not a box.
    e.prompt_box([0.5, 0.2], [0.509, 0.8]);
    e.prompt_box([0.2, 0.5], [0.8, 0.509]);
    assert!(settled(e));
    e.prompt_box([0.5, 0.2], [0.52, 0.8]);
    click(e, 7);
    answered(e);
    assert_eq!(asked(e).len(), 8);
}

/// Leaving something out first, when refining a mask already made, sends the
/// mask's extent as the box, however thin.
#[test]
fn leaving_out_first_on_a_thin_mask_sends_its_extent_as_the_box() {
    let mut f = fixture(0.23);
    let e = &mut f.editor;
    // One column of 200 selected: an extent far under the drag minimum.
    let mut data = vec![0; 200];
    data[0] = 255;
    let id = mask_assets::register(Bitmap {
        width: 200,
        height: 1,
        channels: 1,
        depth: 1,
        data,
    })
    .unwrap();
    assert_eq!(super::raster_extent(&id), Some([0.0, 0.0, 0.005, 1.0]));
    let mut made = generated(174);
    made.id = id;
    (made.width, made.height) = (200, 1);
    let g = begin(e, subject(e));
    finish(e, g, Ok(made));
    e.begin_refining(0, 0);
    e.prompt_click([0.002, 0.5], false);
    assert_eq!(
        click(e, 0),
        (vec![at(0.002, 0.5, false)], Some([0.0, 0.0, 0.005, 1.0]))
    );
    assert_eq!(
        e.selection.pending.as_ref().unwrap().request.target,
        refine(e)
    );
    answered(e);
}

/// Nothing found, the drawer offers aiming at the subject for Background; that
/// and refining a Background ask Subject's generator, and the result stays
/// inverted.
#[test]
fn background_aimed_or_refined_by_hand_asks_for_the_subject_and_stays_inverted() {
    // An all-black photo: the stand-in finds no subject in it.
    let mut f = fixture(0.);
    let e = &mut f.editor;
    e.request_selection(background(e));
    answered(e);
    assert_eq!(
        e.selection.failure.as_ref().map(|f| &f.failure),
        Some(&Failure::NoSubject)
    );
    assert_eq!(e.messages.line(), "No person or animal found");
    assert_eq!(asked(e)[0], ("subject".to_string(), None));
    draw_masking_panel(e);
    // A box, which the stand-in fills whatever the photo.
    aim(e, background(e));
    e.prompt_box([0.1, 0.1], [0.6, 0.6]);
    assert_eq!(click(e, 1), (vec![], Some([0.1, 0.1, 0.6, 0.6])));
    assert_eq!(e.selection.pending.as_ref().unwrap().request, background(e));
    answered(e);
    let c = &e.document.edit.recipe().masks[0].components[0];
    assert!(c.invert, "{}", e.messages.line());
    let MaskShape::Bitmap(b) = &c.shape else {
        panic!()
    };
    assert_eq!(feature_of(b, c.invert), Feature::Background);
    assert_eq!(e.document.edit.recipe().masks[0].name, "Background");
    e.selection.end_prompting();
    // Refining it aims at the subject again, and the result keeps the inversion.
    e.begin_refining(0, 0);
    e.prompt_box([0.2, 0.2], [0.7, 0.7]);
    click(e, 2);
    let pending = e.selection.pending.as_ref().unwrap().request.clone();
    assert_eq!(pending.generator.feature(), Some(Feature::Background));
    assert_eq!(pending.target, refine(e));
    answered(e);
    let m = &e.document.edit.recipe().masks;
    assert_eq!(m.len(), 1);
    assert!(m[0].components[0].invert);
    assert_eq!(
        e.document.edit.history().steps().0.last().unwrap().name,
        "Refine Background"
    );
}

/// Masks A (a gradient), B and C, by `kinds`: `true` makes a Subject raster,
/// `false` a gradient.
fn three_masks(e: &mut Editor, kinds: [bool; 2]) {
    let gradient = |name: &str| MaskGroup {
        name: name.into(),
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.; 2],
            to: [1.; 2],
        })],
        ..Default::default()
    };
    e.change_edit(None, |r| r.masks = vec![gradient("A")]);
    for (name, raster) in ["B", "C"].into_iter().zip(kinds) {
        if raster {
            let g = begin(e, subject(e));
            finish(e, g, Ok(generated(if name == "B" { 50 } else { 51 })));
        } else {
            e.change_edit(None, |r| r.masks.push(gradient(name)));
        }
    }
    e.selection.end_prompting();
    e.messages.clear_line();
}
/// Runs what a click started, if anything.
fn settle(e: &mut Editor) {
    if e.selection.pending.is_some() {
        answered(e);
    }
}

/// Aiming names its mask by its identity. Once a mask before it is deleted,
/// a click joins it where it is now, not C, which sits where it was.
#[test]
fn aiming_at_a_mask_that_moved_joins_it_where_it_is() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    three_masks(e, [false, false]);
    let request = tile(
        e,
        "Subject",
        Target::Component {
            mask: id(e, 1),
            op: MaskOp::Subtract,
        },
    );
    aim(e, request);
    e.change_edit(None, |r| {
        r.masks.remove(0);
    });
    let before = e.document.edit.recipe().masks.clone();
    e.prompt_click([0.5, 0.5], true);
    settle(e);
    let masks = &e.document.edit.recipe().masks;
    assert_eq!(masks[0].components.len(), 2, "{}", e.messages.line());
    assert_eq!(masks[1], before[1], "C is left as it was");
    assert!(e.selection.prompting.is_some(), "still aiming");
}

/// Refining by hand names its mask by identity too: once a mask before it
/// is deleted, a box refines it where it is now, and nothing of C, which
/// sits where it was.
#[test]
fn refining_a_mask_that_moved_refines_it_where_it_is() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    three_masks(e, [true, true]);
    e.begin_refining(1, 0);
    assert!(e.selection.prompting.is_some());
    e.change_edit(None, |r| {
        r.masks.remove(0);
    });
    let before = e.document.edit.recipe().masks.clone();
    e.prompt_box([0.2, 0.2], [0.7, 0.7]);
    settle(e);
    let masks = &e.document.edit.recipe().masks;
    assert_ne!(
        raster(e, 0, 0),
        {
            let MaskShape::Bitmap(b) = &before[0].components[0].shape else {
                panic!("B is a raster")
            };
            b.clone()
        },
        "{}",
        e.messages.line()
    );
    assert_eq!(masks[1], before[1], "C is left as it was");
    assert!(e.selection.prompting.is_some());
}

/// A refine whose click failed shows the card in the component drawer; its
/// Try again, once a mask before it is deleted, refines that mask where it
/// is now and replaces no gradient of C, which sits where it was.
#[test]
fn trying_a_refine_again_after_the_masks_moved_refines_its_own_mask() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    three_masks(e, [true, false]);
    e.begin_refining(1, 0);
    let p = e.selection.prompting.as_mut().expect("aiming");
    p.input = collector(vec![at(0.5, 0.5, true)], None);
    e.run_prompt();
    let g = e
        .selection
        .pending
        .as_ref()
        .expect("the click")
        .call
        .generation;
    finish(e, g, Err(Failure::NothingThere));
    assert!(e.selection.failure.is_some(), "a card");
    e.change_edit(None, |r| {
        r.masks.remove(0);
    });
    let before = e.document.edit.recipe().masks.clone();
    e.retry_failed_selection();
    assert!(e.selection.pending.is_some(), "{}", e.messages.line());
    settle(e);
    let masks = &e.document.edit.recipe().masks;
    assert_ne!(masks[0], before[0], "B refined");
    assert_eq!(masks[1], before[1], "C is left as it was");
}

/// A selection made from a mask's menu while aiming at another is not the
/// aiming's: the next box refines the mask aimed at, and neither that
/// selection nor the mask it joined.
#[test]
fn aiming_does_not_take_up_a_result_from_a_masks_menu() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    three_masks(e, [true, true]);
    e.begin_refining(1, 0);
    assert!(e.selection.prompting.is_some());
    // C's Add menu ▸ Sky.
    let sky = tile(
        e,
        "Sky",
        Target::Component {
            mask: id(e, 2),
            op: MaskOp::Add,
        },
    );
    e.request_selection(sky);
    answered(e);
    let before = e.document.edit.recipe().masks.clone();
    assert_eq!(before[2].components.len(), 2, "{}", e.messages.line());
    e.prompt_box([0.2, 0.2], [0.7, 0.7]);
    settle(e);
    let masks = &e.document.edit.recipe().masks;
    assert_ne!(masks[1], before[1], "B refined: {}", e.messages.line());
    assert_eq!(masks[2], before[2], "C and its Sky are left as they were");
    assert!(e.selection.prompting.is_some());
}

/// Edits to a mask's values, not to which masks and components there are,
/// leave an aimed click and a failed selection's Try again alone: the mask
/// named by place is still the same one.
#[test]
fn edits_to_a_masks_values_refuse_no_aimed_or_retried_selection() {
    type Edit = (&'static str, fn(&mut MaskGroup));
    let edits: [Edit; 5] = [
        ("name", |g| g.name = "Renamed".into()),
        ("Amount", |g| g.amount = 0.5),
        ("hidden", |g| g.hidden = true),
        ("exposure", |g| g.adjust.exposure = 1.),
        ("opacity", |g| g.components[0].opacity = 0.5),
    ];
    for (what, edit) in edits {
        // A click while refining B.
        let mut f = fixture(0.22);
        let e = &mut f.editor;
        three_masks(e, [true, true]);
        e.begin_refining(1, 0);
        e.change_edit(None, |r| edit(&mut r.masks[1]));
        e.prompt_box([0.2, 0.2], [0.7, 0.7]);
        assert_eq!(
            e.selection.running().map(|r| r.target),
            Some(Target::Regenerate {
                mask: id(e, 1),
                component: 0
            }),
            "{what}: {}",
            e.messages.line()
        );
        answered(e);

        // Try again on the card of a Subtract from B that failed.
        let mut f = fixture(0.22);
        let e = &mut f.editor;
        three_masks(e, [true, true]);
        let request = tile(
            e,
            "Subject",
            Target::Component {
                mask: id(e, 1),
                op: MaskOp::Subtract,
            },
        );
        let g = begin(e, request.clone());
        finish(e, g, Err(Failure::NoSubject));
        e.change_edit(None, |r| edit(&mut r.masks[1]));
        e.retry_failed_selection();
        assert_eq!(
            e.selection.running(),
            Some(&request),
            "{what}: {}",
            e.messages.line()
        );
        answered(e);
    }
}

/// A request kept for later names its own mask, so a shape edit of another
/// mask (A's gradient moved) refuses neither an aimed click nor a failed
/// selection's Try again.
#[test]
fn a_shape_edit_of_another_mask_refuses_no_kept_request() {
    let move_a = |r: &mut crate::model::recipe::Recipe| {
        r.masks[0].components[0].shape = MaskShape::Linear {
            from: [0.5; 2],
            to: [1.; 2],
        }
    };
    // A click while aiming at B.
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    three_masks(e, [false, false]);
    let request = tile(
        e,
        "Subject",
        Target::Component {
            mask: id(e, 1),
            op: MaskOp::Subtract,
        },
    );
    aim(e, request);
    e.change_edit(None, move_a);
    e.prompt_click([0.5, 0.5], true);
    assert!(e.selection.pending.is_some(), "{}", e.messages.line());
    answered(e);
    assert_eq!(e.document.edit.recipe().masks[1].components.len(), 2);

    // Try again on the card of a Subtract from B that failed.
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    three_masks(e, [false, false]);
    let request = tile(
        e,
        "Subject",
        Target::Component {
            mask: id(e, 1),
            op: MaskOp::Subtract,
        },
    );
    let g = begin(e, request.clone());
    finish(e, g, Err(Failure::NoSubject));
    e.change_edit(None, move_a);
    e.retry_failed_selection();
    assert_eq!(
        e.selection.running(),
        Some(&request),
        "{}",
        e.messages.line()
    );
    answered(e);
    assert_eq!(e.document.edit.recipe().masks[1].components.len(), 2);
}

/// Subject and Background made from one selection share a raster and differ
/// by their inversion: a Regenerate of the Subject component, once that
/// component is removed and the Background takes its place, replaces
/// nothing of the Background, in flight or kept on a card.
#[test]
fn a_regenerate_of_a_subject_is_never_applied_to_its_background() {
    let mut f = fixture(0.35);
    let e = &mut f.editor;
    let g = begin(e, subject(e));
    finish(e, g, Ok(generated(70)));
    e.change_edit(None, |r| {
        let mut background = r.masks[0].components[0].clone();
        background.invert = true;
        r.masks[0].components.push(background);
    });
    let regenerate = tile(e, "Subject", refine(e));
    // In flight.
    let g = begin(e, regenerate.clone());
    e.change_edit(None, |r| {
        r.masks[0].components.remove(0);
    });
    let before = e.document.edit.recipe().masks.clone();
    finish(e, g, Ok(generated(71)));
    assert_eq!(e.document.edit.recipe().masks, before, "the Background");
    assert_eq!(
        e.messages.line(),
        "The masks changed while selecting; nothing was added"
    );
    // Kept on a card.
    assert!(e.document.edit.undo());
    let g = begin(e, regenerate);
    finish(e, g, Err(Failure::NoSubject));
    e.change_edit(None, |r| {
        r.masks[0].components.remove(0);
    });
    e.retry_failed_selection();
    assert!(e.selection.pending.is_none());
    assert_eq!(e.document.edit.recipe().masks, before);
    assert_eq!(
        e.messages.line(),
        "The masks changed. Start Subject again from the mask you want."
    );
}

/// A result in flight while the masks fill up is refused at completion for
/// the limit, by the same model call that adds it: a new mask once the
/// photo holds as many as it can, a component once its mask does.
#[test]
fn a_result_in_flight_is_refused_once_the_masks_are_full() {
    let mut f = fixture(0.38);
    let e = &mut f.editor;
    three_masks(e, [false, false]);
    let gradient = e.document.edit.recipe().masks[0].clone();
    let g = begin(e, subject(e));
    e.change_edit(None, |r| {
        r.masks
            .resize(crate::model::masks::MAX_GROUPS, gradient.clone())
    });
    let before = e.document.edit.recipe().masks.clone();
    let result = generated(80);
    let raster = result.id.clone();
    finish(e, g, Ok(result));
    assert_eq!(e.document.edit.recipe().masks, before);
    assert_eq!(e.messages.line(), "A photo holds up to 16 masks");
    assert!(!mask_assets::is_held(&raster), "its raster let go of");

    let mut f = fixture(0.38);
    let e = &mut f.editor;
    three_masks(e, [false, false]);
    let request = tile(
        e,
        "Subject",
        Target::Component {
            mask: id(e, 1),
            op: MaskOp::Subtract,
        },
    );
    let g = begin(e, request);
    e.change_edit(None, |r| {
        let c = r.masks[1].components[0].clone();
        r.masks[1].components = vec![c; crate::model::masks::MAX_COMPONENTS];
    });
    let before = e.document.edit.recipe().masks.clone();
    finish(e, g, Ok(generated(81)));
    assert_eq!(e.document.edit.recipe().masks, before);
    assert_eq!(e.messages.line(), "A mask holds up to 32 components");
}

/// A result in flight for B, a component to add or a raster to refine,
/// lands on B once A is deleted before it, and once B itself is deleted
/// and Undo brings it back: never on C, which sits where B was.
#[test]
fn a_result_in_flight_lands_on_its_mask_wherever_it_moved() {
    type Moves = fn(&mut Editor);
    let moves: [(&str, Moves); 2] = [
        ("A deleted", |e| {
            e.change_edit(None, |r| {
                r.masks.remove(0);
            })
        }),
        ("B deleted and undone", |e| {
            e.change_edit(None, |r| {
                r.masks.remove(1);
            });
            assert!(e.document.edit.undo());
        }),
    ];
    for (what, move_b) in moves {
        for refine in [false, true] {
            let mut f = fixture(0.39);
            let e = &mut f.editor;
            three_masks(e, [true, false]);
            let target = if refine {
                Target::Regenerate {
                    mask: id(e, 1),
                    component: 0,
                }
            } else {
                Target::Component {
                    mask: id(e, 1),
                    op: MaskOp::Subtract,
                }
            };
            let b = e.document.edit.recipe().masks[1].clone();
            let g = begin(e, tile(e, "Subject", target));
            move_b(e);
            let at = e.document.edit.mask_index(b.id.unwrap()).expect("B");
            let c = e.document.edit.recipe().masks[at + 1].clone();
            finish(e, g, Ok(generated(90)));
            let masks = &e.document.edit.recipe().masks;
            assert_ne!(masks[at], b, "{what}, refine {refine}: B changed");
            let components = if refine { 1 } else { 2 };
            assert_eq!(masks[at].components.len(), components, "{what}");
            assert_eq!(masks[at + 1], c, "{what}, refine {refine}: C as it was");
        }
    }
}

/// Only a raster is refined: a request naming a gradient is refused before
/// it runs.
#[test]
fn a_refine_of_a_gradient_is_refused() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    three_masks(e, [false, false]);
    let before = e.document.edit.recipe().masks.clone();
    e.request_selection(tile(e, "Subject", refine(e)));
    settle(e);
    assert_eq!(e.document.edit.recipe().masks, before);
    assert_eq!(
        e.messages.line(),
        "The masks changed. Start Subject again from the mask you want."
    );
}

#[test]
fn switching_tools_ends_aiming() {
    let mut f = fixture(0.24);
    let e = &mut f.editor;
    aim(e, subject(e));
    e.prompt_click([0.5, 0.5], true);
    answered(e);
    let ctx = e.context.clone();
    // A pass with the Mask tool keeps it.
    e.background(&ctx);
    assert!(e.selection.prompting.is_some());
    e.view.toggle(crate::app::develop::state::Tool::Crop);
    e.background(&ctx);
    e.view.toggle(crate::app::develop::state::Tool::Mask);
    e.background(&ctx);
    assert!(e.selection.prompting.is_none(), "the old prompt came back");
    // A click on the photo now aims at nothing.
    e.prompt_click([0.6, 0.6], true);
    assert!(settled(e));
    assert_eq!(asked(e).len(), 1);
}

/// Masking left for another tool and opened again before a pass has run
/// ends aiming all the same, as Done would: aiming belongs to one stay in
/// Masking, not to the tool being Mask whenever a pass looks.
#[test]
fn leaving_masking_and_coming_back_in_one_pass_ends_aiming() {
    use crate::app::develop::state::Tool;
    let mut f = fixture(0.23);
    let e = &mut f.editor;
    aim(e, subject(e));
    let ctx = e.context.clone();
    e.view.toggle(Tool::Crop);
    e.view.toggle(Tool::Mask);
    e.background(&ctx);
    assert!(e.view.is(Tool::Mask));
    assert!(e.selection.prompting.is_none(), "the old aiming came back");
    // Aiming begun again after it is kept.
    aim(e, subject(e));
    e.background(&ctx);
    assert!(e.selection.prompting.is_some());
    // Left and opened again later in a frame whose pass has run already
    // (two keys, or a key and the rail): the panel drawn next doesn't show
    // the old aiming, nor do its keys and the photo take it up.
    e.view.toggle(Tool::Crop);
    e.view.toggle(Tool::Mask);
    draw_masking_panel(e);
    assert!(
        e.selection.prompting.is_none(),
        "the panel showed the old aiming"
    );
    // Aiming begun in that frame, before any pass, is this stay's.
    e.view.toggle(Tool::Crop);
    e.view.toggle(Tool::Mask);
    aim(e, subject(e));
    e.background(&ctx);
    assert!(e.selection.prompting.is_some(), "the new aiming was ended");
}

/// Without the models, each selection asks for its own before it runs, as
/// the drawer always did: the download, with what and how much. Download installs them and the selection goes on
/// by itself. Sky's are its own: having Subject's doesn't install them.
/// Aiming without them asks at the first click and goes back to aiming.
#[test]
fn each_selection_asks_for_its_own_models_once_and_then_runs() {
    let mut f = fixture_with(0.25, Setup::default());
    let e = &mut f.editor;
    // The models are the first thing asked for; no download starts.
    let request = subject(e);
    let guard = Guard::of(&e.document.edit, Target::NewMask);
    e.request_selection(request.clone());
    answered(e);
    fn what(what: &'static str, megabytes: std::ops::Range<u64>) -> impl Fn(&NeedsSetup) -> bool {
        move |setup| setup.what == what && megabytes.contains(&setup.bytes.div_ceil(1_000_000))
    }
    match &e.selection.prompt {
        Some(Prompt::Setup {
            request: r,
            setup,
            guard: g,
            then: Resume::Select,
        }) if *r == request && *g == guard => {
            assert!(what("the selection models", 250..300)(setup), "{setup:?}")
        }
        other => panic!("{other:?}"),
    }
    assert!(e.document.edit.recipe().masks.is_empty());
    draw_masking_panel(e);
    // Download: the selection goes on once they are in.
    e.setup_generator(&request.generator);
    pump(e, "the mask after the download", |e| {
        e.document.edit.recipe().masks.len() == 1 && settled(e)
    });
    assert_eq!(e.selection.prompt, None);
    assert!(
        e.messages.line().contains("selected"),
        "{}",
        e.messages.line()
    );
    // Sky asks for its own.
    e.request_selection(sky(e));
    answered(e);
    match &e.selection.prompt {
        Some(Prompt::Setup { setup, .. }) => {
            assert!(what("the sky model", 200..260)(setup), "{setup:?}")
        }
        other => panic!("{other:?}"),
    }
    e.selection.prompt = None;
    // Subject's in place, aiming needs nothing more.
    aim(e, subject(e));
    e.selection.end_prompting();
    std::fs::remove_dir_all(f._dir.path().join("local/models")).unwrap();
    // Without them, aiming starts, and its first click asks for them, then
    // aims again once they are in.
    let e = &mut f.editor;
    aim(e, subject(e));
    e.prompt_click([0.5, 0.5], true);
    answered(e);
    assert!(e.selection.prompting.is_none());
    assert!(matches!(
        e.selection.prompt,
        Some(Prompt::Setup {
            then: Resume::Aim,
            ..
        })
    ));
    e.setup_generator(&subject(e).generator);
    pump(e, "aiming again", |e| e.selection.prompting.is_some());
}

/// With a remote worker configured, the models don't have to be here:
/// Subject, its clicks and Sky run on the worker, through the extension, and
/// make masks as they do here. One that is gone fails as a missing runtime
/// does, and a cancelled answer applies nothing.
#[test]
fn a_selection_runs_through_the_remote_worker_into_one_mask() {
    let (endpoint, calls) = rawmakase_ai_masks::fake::remote_worker();
    let mut f = fixture_with(
        0.26,
        Setup {
            endpoint: Some(&endpoint),
            ..Default::default()
        },
    );
    let e = &mut f.editor;
    e.request_selection(subject(e));
    answered(e);
    assert_eq!(
        e.document.edit.recipe().masks.len(),
        1,
        "{}",
        e.messages.line()
    );
    assert_eq!(e.selection.prompt, None, "nothing to download");
    let b = raster(e, 0, 0);
    assert_eq!(b.source.as_ref().unwrap().feature, FEATURE_SUBJECT);
    // A sky on the same photo, as a component of the same mask.
    e.request_selection(tile(
        e,
        "Sky",
        Target::Component {
            mask: id(e, 0),
            op: MaskOp::Add,
        },
    ));
    answered(e);
    assert_eq!(e.document.edit.recipe().masks[0].components.len(), 2);
    // Clicks refine it from the analysis the worker kept.
    e.begin_refining(0, 0);
    e.prompt_click([0.7, 0.5], true);
    answered(e);
    let calls = calls.lock().unwrap().clone();
    assert_eq!((calls.analyses, calls.skies, calls.segments), (1, 1, 1));
    assert_eq!(e.document.edit.recipe().masks[0].components.len(), 2);
    // A cancelled request applies nothing, and the drawer moves on.
    e.selection.end_prompting();
    let before = e.document.edit.recipe().clone();
    e.request_selection(background(e));
    e.cancel_selection();
    assert_eq!(e.messages.line(), "Selection cancelled");
    pump(e, "the cancel to reach the program", |e| {
        e.extensions.mask_ledger(ID).unwrap().in_use() == 0
    });
    assert_eq!(*e.document.edit.recipe(), before);
    assert!(e.selection.pending.is_none());

    // Nothing listens here.
    let mut f = fixture_with(
        0.27,
        Setup {
            endpoint: Some("127.0.0.1:1"),
            ..Default::default()
        },
    );
    let e = &mut f.editor;
    e.request_selection(subject(e));
    answered(e);
    let failure = e.selection.failure.clone().unwrap().failure;
    assert!(
        matches!(failure, Failure::RuntimeUnavailable(_)),
        "{failure:?}"
    );
    assert_eq!(e.document.edit.recipe().masks.len(), 0);
}

/// The bundled program is told where the app looks for ONNX Runtime, and
/// inherits the user's RAWMAKASE_ORT_LIB as it is.
#[test]
fn the_program_is_told_the_apps_runtime_folders() {
    let dir = tempfile::tempdir().unwrap();
    let report = dir.path().join("report");
    let mut f = fixture_with(
        0.29,
        Setup {
            models: true,
            report: Some(&report),
            ..Default::default()
        },
    );
    let e = &mut f.editor;
    e.request_selection(subject(e));
    answered(e);
    let text = std::fs::read_to_string(&report).unwrap();
    let mut lines = text.lines();
    let dirs = std::env::join_paths(crate::environment::onnx_runtime_dirs()).unwrap();
    assert_eq!(lines.next(), Some(format!("{:?}", Some(dirs)).as_str()));
    assert_eq!(
        lines.next(),
        Some(format!("{:?}", std::env::var_os(rawmakase_inference::RUNTIME_ENV)).as_str())
    );
}

/// A saved Subject, Sky or Background mask with the AI masks extension
/// disabled, its program missing, or no extensions at all: it renders, keeps
/// its label, and what would make it again says why it can't.
#[test]
fn saved_masks_render_and_keep_their_labels_without_the_extension() {
    let mut f = fixture(0.3);
    let e = &mut f.editor;
    e.request_selection(subject(e));
    answered(e);
    e.request_selection(sky(e));
    answered(e);
    assert_eq!(e.document.edit.recipe().masks.len(), 2);
    assert!(e.flush());
    let (subject_raster, sky_raster) = (raster(e, 0, 0), raster(e, 1, 0));
    let render = |e: &Editor, recipe: &Recipe| {
        let image = e.document.full().cloned().unwrap();
        crate::develop::render(&image, &recipe.checked().unwrap(), 400, Cancel::NEVER).unwrap()
    };
    let mut lit = e.document.edit.recipe().clone();
    lit.masks[0].adjust.exposure = 2.;
    lit.masks[1].adjust.exposure = -2.;
    let base = render(e, &Recipe::default());
    let shown = render(e, &lit);
    assert_ne!(base.pixels, shown.pixels);
    let check = |e: &mut Editor, why: &str| {
        assert_eq!(render(e, &lit).pixels, shown.pixels, "{why}");
        assert_eq!(
            e.raster_source_text(&subject_raster),
            "Found by the subject models"
        );
        assert_eq!(
            e.raster_source_text(&sky_raster),
            "Found by the sky detector"
        );
        assert_eq!(e.raster_generator(&subject_raster, false), Err(why.into()));
        assert_eq!(e.raster_generator(&sky_raster, false), Err(why.into()));
        e.begin_refining(0, 0);
        assert!(e.selection.prompting.is_none());
        let mask = e.document.edit.mask_id(0).expect("the mask");
        e.view.masking.select_after_selection(mask, 0, &e.context);
        draw_masking_panel(e);
    };
    e.set_extension_enabled(ID, false);
    assert!(e.extensions.mask_tiles().is_empty());
    check(e, "AI Masks is disabled");
    // Its program missing beside the app: the tiles say why.
    e.extensions = Host::with_search_dirs_for_tests(&f.data.join("other"), Vec::new());
    let missing = format!(
        "{} is not installed beside RAWmakase",
        rawmakase_extensions::bundled::program_name("rawmakase-ai-masks")
    );
    let tiles = e.extensions.mask_tiles();
    assert_eq!(tiles.len(), 3);
    assert!(
        tiles
            .iter()
            .all(|(_, why)| why.as_deref() == Some(&*missing))
    );
    check(e, &missing);
    // No extensions at all.
    e.extensions = Host::inert();
    check(e, "Made by rawmakase.ai-masks, which isn't installed");
}

/// The built `rawmakase-ai-masks`, found beside the test binary's folder as a
/// release finds it beside the app: it starts at the first request, takes the
/// photo through shared memory and answers. It is asked what it refuses before
/// it looks for any model (Sky with clicks), so it reads and moves no model
/// folder of this computer's. Run `cargo build -p rawmakase-ai-masks` first,
/// as `make check` does.
#[test]
fn the_built_program_answers_a_request() {
    let program = crate::app::testing::built_program("rawmakase-ai-masks")
        .expect("rawmakase-ai-masks is missing: build it with cargo build -p rawmakase-ai-masks");
    let target = program.parent().unwrap().to_path_buf();
    let mut f = fixture(0.31);
    let e = &mut f.editor;
    e.extensions = Host::with_search_dirs_for_tests(&f.data, vec![target]);
    let mut aimed = sky(e);
    aimed.generator.prompt = true;
    aim(e, aimed);
    e.prompt_click([0.5, 0.5], true);
    answered(e);
    let failure = e.selection.failure.clone().expect("an answer").failure;
    assert_eq!(failure, Failure::Failed("sky takes no such input".into()));
    pump(e, "the request's buffers to be let go of", |e| {
        e.extensions.mask_ledger(ID).unwrap().in_use() == 0
    });
    assert!(e.document.edit.recipe().masks.is_empty());
    e.extensions.stop(Instant::now() + Duration::from_secs(2));
}

/// The real models through the extension: a click on the photo's subject
/// becomes a mask that changes the render, and survives a save. The models
/// are linked in as the app's install from before, so their folder is left as
/// it is. With RAWMAKASE_REMOTE_ENDPOINT set, the same selection runs through
/// the remote worker instead.
#[test]
#[cfg(unix)]
#[ignore = "needs RAWMAKASE_TEST_MODEL, RAWMAKASE_ORT_LIB and RAWMAKASE_TEST_RAW; with \
            RAWMAKASE_REMOTE_ENDPOINT the same selection runs through the remote worker"]
fn the_real_model_selects_through_the_extension_and_the_mask_changes_the_render() {
    let model = PathBuf::from(std::env::var("RAWMAKASE_TEST_MODEL").unwrap());
    let raw = PathBuf::from(std::env::var("RAWMAKASE_TEST_RAW").unwrap());
    let endpoint = std::env::var("RAWMAKASE_REMOTE_ENDPOINT")
        .ok()
        .filter(|endpoint| !endpoint.is_empty());
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let image = Arc::new(
        crate::photo::open(&raw, &crate::photo::LensProfiles::none())
            .unwrap()
            .develop(
                crate::camera_data::Decode::full(Default::default()),
                Cancel::new(&cancel),
            )
            .unwrap(),
    );
    let mut f = fixture_with(
        0.32,
        Setup {
            endpoint: endpoint.as_deref(),
            ..Default::default()
        },
    );
    let local = f._dir.path().join("local/models");
    std::fs::create_dir_all(&local).unwrap();
    std::os::unix::fs::symlink(
        &model,
        local.join(rawmakase_ai_masks::model_folder(
            rawmakase_ai_masks::SUBJECT,
        )),
    )
    .unwrap();
    let mut launch = program(&f._dir.path().join("local"), endpoint.as_deref(), None);
    launch.env.push((REAL.into(), "1".into()));
    let e = &mut f.editor;
    e.extensions =
        Host::with_bundled_for_tests(&f.data, ID, launch, rawmakase_extensions::session::QUEUE);
    e.document.set_image(image.clone());
    aim(e, subject(e));
    e.prompt_click([0.5, 0.62], true);
    let until = Instant::now() + Duration::from_secs(120);
    let ctx = e.context.clone();
    while !settled(e) {
        e.events(&ctx);
        e.extensions_frame(&ctx);
        assert!(Instant::now() < until, "no result: {}", e.messages.line());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        e.document.edit.recipe().masks.len(),
        1,
        "{}",
        e.messages.line()
    );
    // The mask selects part of the photo: lift it and compare the two regions.
    let mut recipe = e.document.edit.recipe().clone();
    recipe.masks[0].adjust.exposure = 2.;
    let base = crate::develop::render(
        &image,
        &Recipe::default().checked().unwrap(),
        400,
        Cancel::NEVER,
    )
    .unwrap();
    let lit =
        crate::develop::render(&image, &recipe.checked().unwrap(), 400, Cancel::NEVER).unwrap();
    let changed = base
        .pixels
        .iter()
        .zip(&lit.pixels)
        .filter(|(a, b)| (a[1] - b[1]).abs() > 0.02)
        .count();
    let share = changed as f32 / base.pixels.len() as f32;
    assert!((0.01..0.9).contains(&share), "mask covers {share}");
    // And it survives a save.
    assert!(e.flush());
}

/// The right column's width in the shots, in points: the width the Masking
/// drawer was reported at, inside the column's own margins.
const SHOT_COLUMN: f32 = 360.;
/// How far down the column a 14-inch laptop's full-height window ends, in
/// points from the column's top: where scrolling starts. An assumption for
/// the shots, drawn as a dashed line; the histogram card's height is in it.
const SHOT_FOLD: f32 = 840.;
/// What the histogram card above the drawer takes, in points, drawn as a
/// placeholder so the drawer starts where it does in the app.
const SHOT_SCOPES: f32 = 170.;

/// A synthetic photo for the shots: a sky over hills with a figure, `w` by `h`.
fn landscape(w: usize, h: usize) -> Arc<CameraImage> {
    let metadata = Metadata {
        width: w as u32,
        height: h as u32,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let pixels: Vec<[f32; 3]> = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
            if shot_figure(x, y) > 0.5 {
                [0.12, 0.08, 0.07]
            } else if y < shot_horizon(x) {
                [0.18 + 0.2 * y, 0.32 + 0.2 * y, 0.62]
            } else {
                [0.10 + 0.1 * y, 0.22 + 0.08 * y, 0.06]
            }
        })
        .collect();
    Arc::new(CameraImage {
        recovered: Default::default(),
        width: w as u32,
        height: h as u32,
        pixels: pixels.into(),
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
    })
}
fn shot_horizon(x: f32) -> f32 {
    0.52 + 0.08 * (x * 7.).sin()
}
/// A standing figure, right of centre.
fn shot_figure(x: f32, y: f32) -> f32 {
    let head = ((x - 0.66).powi(2) * 9. + (y - 0.42).powi(2) * 4.) < 0.0016;
    let body = (x - 0.66).abs() < 0.035 + 0.03 * (y - 0.47).max(0.) && (0.46..0.95).contains(&y);
    if head || body { 1. } else { 0. }
}
/// A raster of `w` by `h` from `coverage`, as a selection registers one.
fn shot_raster(feature: &str, w: u32, h: u32, coverage: impl Fn(f32, f32) -> f32) -> Generated {
    let data = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
            (coverage(x, y).clamp(0., 1.) * 255.) as u8
        })
        .collect();
    let id = mask_assets::register(Bitmap {
        width: w,
        height: h,
        channels: 1,
        depth: 1,
        data,
    })
    .unwrap();
    Generated {
        id,
        width: w,
        height: h,
        source: BitmapSource {
            feature: feature.into(),
            model: "shot@0".into(),
            input: "shot".into(),
        },
    }
}
fn shot_stroke(points: &[[f32; 2]], radius: f32, erase: bool) -> crate::model::masks::BrushStroke {
    crate::model::masks::BrushStroke {
        points: points.to_vec().into(),
        radius,
        feather: 0.5,
        flow: 1.,
        density: 1.,
        erase,
        auto_mask: false,
    }
}
fn shot_component(op: MaskOp, shape: MaskShape) -> crate::model::masks::MaskComponent {
    crate::model::masks::MaskComponent {
        op,
        ..crate::model::masks::MaskComponent::new(shape)
    }
}
fn shot_mask(name: &str, shapes: Vec<crate::model::masks::MaskComponent>) -> MaskGroup {
    MaskGroup {
        name: name.into(),
        components: shapes,
        ..Default::default()
    }
}

/// Prepares `e` as [`fixture_with`] does, in `dir`, with the landscape: a
/// catalog photo, decoded, the bundled AI masks with their models, Masking open.
fn shot_editor(e: &mut Editor, ctx: &egui::Context, dir: &Path) {
    let photos = dir.join("photos");
    std::fs::create_dir(&photos).unwrap();
    let photo = photos.join("image.ARW");
    std::fs::write(&photo, b"shot fixture").unwrap();
    let catalog = dir.join("test.rawmakase");
    let mut c = crate::catalog::Catalog::create(&catalog).unwrap();
    c.add_folder(&photos).unwrap();
    drop(c);
    let library = crate::app::library::Library::load(&catalog, ctx.clone()).unwrap();
    let id = library.session.photos()[0].id;
    e.library = Some(Box::new(library));
    e.document.catalog_photo = Some(id);
    e.document.opened_at(photo);
    e.document.set_image(landscape(96, 64));
    let local = dir.join("local");
    rawmakase_ai_masks::fake::install_all(&local);
    e.extensions = Host::with_bundled_for_tests(
        &dir.join("data"),
        ID,
        program(&local, None, None),
        rawmakase_extensions::session::QUEUE,
    );
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
}

/// A sky mask made by Select Sky, with a brush taken away from it and a
/// gradient it is limited to: its Sky component selected.
fn shot_sky_mask(e: &mut Editor) {
    let g = begin(e, sky(e));
    finish(
        e,
        g,
        Ok(shot_raster(FEATURE_SKY, 96, 64, |x, y| {
            if y < shot_horizon(x) { 1. } else { 0. }
        })),
    );
    e.change_edit(None, |r| {
        let m = &mut r.masks[0];
        m.adjust.exposure = -0.45;
        m.adjust.highlights = -0.3;
        m.adjust.dehaze = 0.15;
        m.components.push(shot_component(
            MaskOp::Subtract,
            MaskShape::Brush {
                strokes: vec![shot_stroke(
                    &[[0.1, 0.3], [0.3, 0.25], [0.42, 0.32]],
                    0.05,
                    false,
                )],
            },
        ));
        m.components.push(shot_component(
            MaskOp::Intersect,
            MaskShape::Linear {
                from: [0.5, 0.05],
                to: [0.5, 0.55],
            },
        ));
    });
    e.select_mask(Some(0), Some(0));
}

/// Nine masks of every kind, the fourth selected.
fn shot_many_masks(e: &mut Editor) {
    let g = begin(e, subject(e));
    finish(e, g, Ok(shot_raster(FEATURE_SUBJECT, 96, 64, shot_figure)));
    let g = begin(e, sky(e));
    finish(
        e,
        g,
        Ok(shot_raster(FEATURE_SKY, 96, 64, |x, y| {
            if y < shot_horizon(x) { 1. } else { 0. }
        })),
    );
    e.change_edit(None, |r| {
        let add = |shape| shot_component(MaskOp::Add, shape);
        r.masks.push(shot_mask(
            "Sky darker",
            vec![add(MaskShape::Linear {
                from: [0.5, 0.],
                to: [0.5, 0.5],
            })],
        ));
        r.masks.push(shot_mask(
            "Vignette",
            vec![MaskComponent {
                invert: true,
                ..add(MaskShape::Radial {
                    center: [0.5, 0.5],
                    radii: [0.45, 0.3],
                    angle: 0.,
                    feather: 0.6,
                })
            }],
        ));
        r.masks.push(shot_mask(
            "",
            vec![add(MaskShape::Brush {
                strokes: vec![shot_stroke(
                    &[[0.2, 0.7], [0.4, 0.8], [0.55, 0.75]],
                    0.06,
                    false,
                )],
            })],
        ));
        r.masks.push(shot_mask(
            "Grass",
            vec![add(MaskShape::ColorRange {
                samples: vec![crate::model::masks::ColorSample::point([0.45, -0.05, 0.08])],
                amount: 0.5,
            })],
        ));
        r.masks.push(shot_mask(
            "Shadows",
            vec![add(MaskShape::LuminanceRange {
                low: 0.,
                high: 0.3,
                falloff: [0., 0.15],
            })],
        ));
        r.masks.push(shot_mask(
            "Face light",
            vec![add(MaskShape::Radial {
                center: [0.66, 0.42],
                radii: [0.05, 0.06],
                angle: 0.,
                feather: 0.5,
            })],
        ));
        r.masks.push(shot_mask(
            "Horizon burn",
            vec![
                add(MaskShape::Linear {
                    from: [0.5, 0.4],
                    to: [0.5, 0.6],
                }),
                shot_component(
                    MaskOp::Subtract,
                    MaskShape::Brush {
                        strokes: vec![shot_stroke(&[[0.6, 0.5], [0.7, 0.55]], 0.05, false)],
                    },
                ),
            ],
        ));
    });
    e.select_mask(Some(3), Some(0));
}

/// A new Subject mask that found no subject.
fn shot_failure(e: &mut Editor) {
    e.selection.failure = Some(Failed {
        request: subject(e),
        failure: Failure::NoSubject,
        guard: Guard::of(&e.document.edit, Target::NewMask),
        input: None,
        aimed: false,
    });
}

/// Subject aimed with clicks, the photo's masks as they are.
fn shot_aiming(e: &mut Editor) {
    shot_sky_mask(e);
    let request = subject(e);
    e.begin_aiming(request);
    assert!(e.selection.prompting.is_some());
}

/// Subject waiting for its model to be downloaded.
fn shot_setup(e: &mut Editor) {
    shot_sky_mask(e);
    e.selection.prompt = Some(Prompt::Setup {
        request: subject(e),
        setup: NeedsSetup {
            what: "the Subject model".into(),
            bytes: 176_000_000,
        },
        guard: Guard::of(&e.document.edit, Target::NewMask),
        then: Resume::Select,
    });
}

/// A shot of the drawer: its name, how the editor is set up for it, what is
/// clicked once it is drawn, and what the pointer then rests on.
type Situation = (
    &'static str,
    fn(&mut Editor),
    &'static [&'static str],
    Option<&'static str>,
);

/// The Masking drawer in an adjustments column of `column` points, `situate`d.
fn column_harness(
    column: f32,
    situate: fn(&mut Editor),
) -> (
    tempfile::TempDir,
    egui_kittest::Harness<'static, Option<Editor>>,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(column, 1500.))
        .with_step_dt(0.05)
        .build_ui_state(
            move |ui, editor: &mut Option<Editor>| {
                let ctx = ui.ctx().clone();
                let e = editor.get_or_insert_with(|| {
                    crate::app::install_fonts(&ctx, &fastframe_text::detect());
                    crate::app::ui::icons::install(&ctx);
                    let mut e = Editor::with_context(&ctx, None, Default::default(), None);
                    shot_editor(&mut e, &ctx, &path);
                    situate(&mut e);
                    e
                });
                crate::app::ui::shots::panel(&ctx, column - 16., |ui| {
                    let _side = crate::app::ui::widgets::SectionSide::enter(
                        ui,
                        crate::app::ui::widgets::SectionGroup::DevelopRight,
                    );
                    let _labels = crate::app::ui::widgets::LabelColumn::enter(
                        ui,
                        crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
                    );
                    let frame = e.begin_edit_frame();
                    e.tool_drawer(ui);
                    e.finish_edit_frame(frame, &ctx);
                });
            },
            None,
        );
    harness.run_steps(6);
    (dir, harness)
}

/// Nothing in the Masking drawer reaches past the adjustments column, at its
/// usual width and the narrowest it can be dragged to, whatever the drawer
/// says above the masks: a row too wide would push every row below it, and
/// each mask's "…" with it, under the column's edge.
#[test]
fn the_masking_drawer_fits_its_column() {
    let masked: fn(&mut Editor) = shot_sky_mask;
    let failed: fn(&mut Editor) = |e| {
        shot_sky_mask(e);
        shot_failure(e);
    };
    let running: fn(&mut Editor) = |e| {
        shot_sky_mask(e);
        begin(e, subject(e));
    };
    let narrow = crate::app::shell::workspace::ADJUSTMENTS_MIN;
    for column in [SHOT_COLUMN, narrow] {
        for (what, situate, extra) in [
            ("masks", masked, "Intersect"),
            ("a failed selection", failed, "Dismiss"),
            ("a running selection", running, "Cancel"),
            ("aiming", shot_aiming, "Start over"),
            ("a setup", shot_setup, "Not now"),
            (
                "a long setup",
                |e| {
                    shot_setup(e);
                    if let Some(Prompt::Setup { setup, .. }) = &mut e.selection.prompt {
                        setup.what = "the very detailed foreground and people model".into();
                    }
                },
                "Not now",
            ),
        ] {
            use egui_kittest::kittest::Queryable;
            let (_dir, harness) = column_harness(column, situate);
            // The usual width has room for a row's buttons on one line.
            if column == SHOT_COLUMN && extra == "Dismiss" {
                let y = |label| harness.get_by_label(label).rect().center().y;
                assert_eq!(y("Dismiss"), y("Try again"));
            }
            if column == SHOT_COLUMN && extra == "Cancel" {
                let y = |label| harness.get_by_label(label).rect().center().y;
                let off = y("Cancel") - y("Finding the subject…");
                assert!(off.abs() < 1., "Cancel is {off} below its text");
            }
            for label in [
                extra,
                "Sky mask actions",
                "New Luminance Range mask",
                "Intersect",
            ] {
                let right = harness.get_by_label(label).rect().right();
                assert!(
                    right <= column - 16.,
                    "{what} at {column}: {label} ends at {right}"
                );
            }
        }
    }
}

/// A component made by an extension that isn't installed says so once.
#[test]
fn a_missing_extension_is_said_once() {
    let mut f = fixture(0.5);
    let e = &mut f.editor;
    let g = begin(e, sky(e));
    finish(e, g, Ok(generated(50)));
    e.change_edit(None, |r| {
        if let MaskShape::Bitmap(b) = &mut r.masks[0].components[0].shape
            && let Some(source) = &mut b.source
        {
            source.feature = "dev.someone.gone/people".into();
        }
    });
    e.select_mask(Some(0), Some(0));
    assert_eq!(
        said(e, "Made by dev.someone.gone, which isn't installed"),
        1
    );
}

/// What a waiting tool wants done is said on Show Overlay's line, at the
/// narrowest column too: the masks under it don't move. Nor do they with a
/// wider interface font, as Linux's bundled Inter is next to the Mac's.
#[test]
fn a_waiting_tools_hint_moves_no_row() {
    use egui_kittest::kittest::Queryable;
    for wider in [1., 1.2] {
        let (_dir, mut harness) =
            column_harness(crate::app::shell::workspace::ADJUSTMENTS_MIN, shot_sky_mask);
        let mut fonts = harness.ctx.fonts(|f| f.definitions().clone());
        for font in fonts.font_data.values_mut() {
            std::sync::Arc::make_mut(font).tweak.scale *= wider;
        }
        harness.ctx.set_fonts(fonts);
        harness.run_steps(6);
        let top = harness.get_by_label("Sky mask actions").rect().top();
        for tool in ["Linear Gradient", "Radial Gradient", "Color Range"] {
            harness.get_by_label(&format!("New {tool} mask")).click();
            harness.run_steps(6);
            assert_eq!(
                harness.get_by_label("Sky mask actions").rect().top(),
                top,
                "{tool}, font {wider}"
            );
        }
    }
}

/// The short hint beside Show Overlay says the whole of it on hover, the box
/// a Color Range can be dragged from too.
#[test]
fn a_waiting_tools_hint_says_all_of_it_on_hover() {
    use egui_kittest::kittest::Queryable;
    for (tool, short, full) in [
        (
            "Linear Gradient",
            "Drag on the photo",
            "Drag on the photo to draw the gradient",
        ),
        (
            "Radial Gradient",
            "Drag from centre",
            "Drag on the photo from the centre outward",
        ),
        (
            "Color Range",
            "Click or drag",
            "Click a color on the photo, or drag a box over an area of it",
        ),
    ] {
        let (_dir, mut harness) =
            column_harness(crate::app::shell::workspace::ADJUSTMENTS_MIN, shot_sky_mask);
        harness.get_by_label(&format!("New {tool} mask")).click();
        harness.run_steps(6);
        harness.get_by_label(short).hover();
        harness.run_steps(40);
        assert!(harness.query_by_label(full).is_some(), "{tool}");
    }
}

/// The Masking drawer, at the right column's width under a placeholder for the
/// histogram, in the situations it is seen in most, for `RAWMAKASE_UI_SHOTS`
/// ([`crate::app::ui::shots`]). The dashed line is where a 14-inch laptop's
/// window ends.
#[test]
fn shots_of_the_masking_drawer() {
    let situations: [Situation; 19] = [
        ("masking-1-no-masks", |_| {}, &[], None),
        ("masking-2-components", shot_sky_mask, &[], None),
        ("masking-3-failed", shot_failure, &[], None),
        (
            "masking-4-failed-with-sky-selected",
            |e| {
                shot_sky_mask(e);
                shot_failure(e);
            },
            &[],
            None,
        ),
        ("masking-5-many", shot_many_masks, &[], None),
        (
            "masking-6-brush",
            |e| {
                shot_sky_mask(e);
                e.select_mask(Some(0), Some(1));
            },
            &[],
            None,
        ),
        (
            "masking-7-mask-menu",
            shot_many_masks,
            &["Vignette mask actions"],
            None,
        ),
        (
            "masking-8-component-menu",
            shot_sky_mask,
            &["Sky component actions"],
            None,
        ),
        (
            "masking-9-component-menu-while-selecting",
            |e| {
                shot_sky_mask(e);
                begin(e, subject(e));
            },
            &["Sky component actions"],
            None,
        ),
        (
            "masking-10-new-row-hover",
            shot_sky_mask,
            &[],
            Some("Select Subject"),
        ),
        (
            "masking-11-selecting-with-masks",
            |e| {
                shot_sky_mask(e);
                begin(e, subject(e));
            },
            &[],
            Some("Select Sky"),
        ),
        (
            "masking-12-drawing-a-radial",
            shot_sky_mask,
            &["New Radial Gradient mask"],
            None,
        ),
        (
            "masking-13-unavailable",
            |e| {
                shot_sky_mask(e);
                e.library = None;
            },
            &[],
            None,
        ),
        (
            "masking-14-picking-a-color",
            shot_sky_mask,
            &["New Color Range mask"],
            None,
        ),
        (
            "masking-15-experimental-note",
            shot_sky_mask,
            &[],
            Some("Experimental · early version"),
        ),
        ("masking-16-aiming", shot_aiming, &[], Some("Select Sky")),
        ("masking-17-setup", shot_setup, &[], Some("Select Sky")),
        // The other drawers whose caption says they are experimental.
        (
            "drawer-remove",
            |e| e.view.set_tool(crate::app::develop::state::Tool::Remove),
            &[],
            None,
        ),
        (
            "drawer-red-eye",
            |e| e.view.set_tool(crate::app::develop::state::Tool::RedEye),
            &[],
            None,
        ),
    ];
    // Also at the narrowest the adjustments column can be dragged to.
    let narrow = crate::app::shell::workspace::ADJUSTMENTS_MIN;
    for ((name, situate, clicks, hover), (column, suffix)) in situations
        .into_iter()
        .flat_map(|s| [(s, (SHOT_COLUMN, "")), (s, (narrow, "-narrow"))])
    {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        crate::app::ui::shots::shot_clicking(
            &format!("{name}{suffix}"),
            egui::vec2(column, 1500.),
            clicks,
            hover,
            move |e, ctx| {
                shot_editor(e, ctx, &path);
                situate(e);
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, column - 16., |ui| {
                    let _side = crate::app::ui::widgets::SectionSide::enter(
                        ui,
                        crate::app::ui::widgets::SectionGroup::DevelopRight,
                    );
                    let _labels = crate::app::ui::widgets::LabelColumn::enter(
                        ui,
                        crate::app::develop::panels::inspector::DRAWER_LABEL_COLUMN,
                    );
                    let (scopes, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), SHOT_SCOPES),
                        egui::Sense::hover(),
                    );
                    ui.painter()
                        .rect_filled(scopes.shrink(2.), 4., egui::Color32::from_gray(30));
                    ui.painter().text(
                        scopes.center(),
                        egui::Align2::CENTER_CENTER,
                        "histogram",
                        egui::FontId::proportional(11.),
                        egui::Color32::from_gray(90),
                    );
                    let frame = e.begin_edit_frame();
                    e.tool_drawer(ui);
                    e.finish_edit_frame(frame, ctx);
                });
                let painter = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::new("fold"),
                ));
                let y = SHOT_FOLD;
                painter.add(egui::Shape::dashed_line(
                    &[egui::pos2(0., y), egui::pos2(column, y)],
                    egui::Stroke::new(1.5, egui::Color32::from_rgb(240, 90, 90)),
                    6.,
                    4.,
                ));
                painter.text(
                    egui::pos2(column - 6., y + 3.),
                    egui::Align2::RIGHT_TOP,
                    "window ends (14-inch laptop)",
                    egui::FontId::proportional(10.),
                    egui::Color32::from_rgb(240, 90, 90),
                );
            },
        );
        drop(dir);
    }
}

/// A harness drawing the Masking drawer over `f`'s editor.
fn panel_harness(f: Fixture) -> egui_kittest::Harness<'static, Fixture> {
    let mut harness = egui_kittest::Harness::builder()
        .with_size(egui::vec2(360., 1400.))
        .with_step_dt(0.05)
        .build_ui_state(
            |ui, f: &mut Fixture| {
                let frame = f.editor.begin_edit_frame();
                f.editor.mask_panel(ui);
                f.editor.finish_edit_frame(frame, ui.ctx());
            },
            f,
        );
    harness.run_steps(4);
    harness
}

/// Clicks `label` and returns what the selection it started asks for, then
/// cancels it.
fn clicked_request(harness: &mut egui_kittest::Harness<'static, Fixture>, label: &str) -> Request {
    use egui_kittest::kittest::Queryable;
    harness.get_by_label(label).click();
    harness.run_steps(4);
    let request = harness
        .state()
        .editor
        .selection
        .running()
        .cloned()
        .unwrap_or_else(|| panic!("{label} started no selection"));
    harness.state_mut().editor.cancel_selection();
    harness.run_steps(4);
    request
}

/// With no masks, Subject, Sky and Background are large tiles over the
/// Create row. Once the photo has a mask they are small buttons in one New
/// row with the five Create tools, with the same accessible names, and each
/// asks for what its tile asked for: a new mask from the same generator.
#[test]
fn the_tiles_become_the_new_rows_buttons_once_the_photo_has_a_mask() {
    use egui_kittest::kittest::Queryable;
    const SELECTS: [&str; 3] = ["Select Subject", "Select Sky", "Select Background"];
    const TOOLS: [&str; 5] = [
        "New Brush mask",
        "New Linear Gradient mask",
        "New Radial Gradient mask",
        "New Color Range mask",
        "New Luminance Range mask",
    ];
    let mut f = fixture(0.47);
    let tiles = masking_panel_texts(&mut f.editor);
    assert!(tiles.iter().any(|t| t == "Create") && !tiles.iter().any(|t| t == "New"));
    let mut harness = panel_harness(f);
    let tall = harness.get_by_label("Select Subject").rect();
    assert!(tall.height() > 40., "a tile: {tall:?}");
    let from_tiles: Vec<Request> = SELECTS
        .iter()
        .map(|label| clicked_request(&mut harness, label))
        .collect();
    assert!(
        harness
            .state()
            .editor
            .document
            .edit
            .recipe()
            .masks
            .is_empty()
    );

    let mut f = harness.into_state();
    let request = sky(&f.editor);
    let g = begin(&mut f.editor, request);
    finish(&mut f.editor, g, Ok(generated(47)));
    let texts = masking_panel_texts(&mut f.editor);
    assert!(texts.iter().any(|t| t == "New") && !texts.iter().any(|t| t == "Create"));
    assert!(
        !texts.iter().any(|t| t == "Background"),
        "no tile names: {texts:?}"
    );
    let mut harness = panel_harness(f);
    let row: Vec<_> = SELECTS
        .iter()
        .chain(&TOOLS)
        .map(|label| harness.get_by_label(label).rect())
        .collect();
    for (rect, label) in row.iter().zip(SELECTS.iter().chain(&TOOLS)) {
        assert!(rect.height() < 30., "{label}: {rect:?}");
        assert!(
            (rect.center().y - row[0].center().y).abs() < 0.5,
            "{label} is in the row"
        );
    }
    assert!(
        row.windows(2).all(|w| w[0].right() <= w[1].left()),
        "Subject, Sky, Background, then the tools: {row:?}"
    );
    for (label, tile) in SELECTS.iter().zip(&from_tiles) {
        let asked = clicked_request(&mut harness, label);
        assert_eq!(asked.target, Target::NewMask, "{label}");
        assert_eq!(asked.target, tile.target, "{label}");
        assert_eq!(asked.generator, tile.generator, "{label}");
    }
}

/// While a card at the top stands in for the Select actions, the New row's
/// Select buttons are disabled and the card is said once; a failure is said
/// once, above the row.
#[test]
fn the_new_row_waits_for_the_selection_said_once_above_it() {
    use egui_kittest::kittest::{NodeT, Queryable};
    let mut f = fixture(0.48);
    let e = &mut f.editor;
    let g = begin(e, sky(e));
    finish(e, g, Ok(generated(48)));
    let g = begin(e, subject(e));
    assert_eq!(said(e, "Finding the subject…"), 1);
    let mut harness = panel_harness(f);
    let finding = harness.get_by_label("Cancel").rect();
    for label in ["Select Subject", "Select Sky", "Select Background"] {
        let button = harness.get_by_label(label);
        assert!(button.accesskit_node().is_disabled(), "{label}");
        assert!(
            finding.bottom() <= button.rect().top(),
            "the card is above the row"
        );
    }
    harness.get_by_label("Select Sky").hover();
    harness.run_steps(12);
    assert!(
        harness
            .query_by_label("Select Sky\nAnother selection is running")
            .is_some()
    );
    let mut f = harness.into_state();
    let e = &mut f.editor;
    finish(e, g, Err(Failure::Cancelled));
    shot_failure(e);
    assert_eq!(said(e, "No person or animal found"), 1);
    assert_eq!(said(e, "Try again"), 1);
    let harness = panel_harness(f);
    let failed = harness.get_by_label("Dismiss").rect();
    assert!(failed.bottom() <= harness.get_by_label("Select Sky").rect().top());
    assert!(
        !harness
            .get_by_label("Select Sky")
            .accesskit_node()
            .is_disabled()
    );
}

/// While a selection is aimed or waits for its setup, too, the New row's
/// Select buttons are disabled and say what to finish first.
#[test]
fn the_new_row_waits_while_aiming_and_for_a_setup() {
    use egui_kittest::kittest::{NodeT, Queryable};
    let aiming: fn(&mut Editor) = shot_aiming;
    let cases = [
        (aiming, "Finish clicking first: Done or Escape"),
        (shot_setup, "Set up or dismiss the selection above first"),
    ];
    for (situate, why) in cases {
        let (_dir, mut harness) = column_harness(SHOT_COLUMN, situate);
        let sky = harness.get_by_label("Select Sky");
        assert!(sky.accesskit_node().is_disabled(), "{why}");
        sky.hover();
        harness.run_steps(12);
        harness.get_by_label(&format!("Select Sky\n{why}"));
    }
}

/// A row's right-click menu stays open when a selection ends and its card
/// above the rows goes.
#[test]
fn a_rows_menu_stays_open_as_a_selection_ends() {
    use egui_kittest::kittest::Queryable;
    for (row, item) in [("Sky", "Duplicate"), ("− Brush", "Remove")] {
        let mut f = fixture(0.49);
        shot_sky_mask(&mut f.editor);
        let request = subject(&f.editor);
        begin(&mut f.editor, request);
        let mut harness = panel_harness(f);
        // The mask's row comes before its component's of the same name.
        harness
            .get_all_by_label(row)
            .next()
            .unwrap()
            .click_secondary();
        harness.run_steps(4);
        harness.get_by_label(item);
        harness.state_mut().editor.cancel_selection();
        harness.run_steps(4);
        assert!(harness.query_by_label(item).is_some(), "{row}");
    }
}

/// With no enabled extension offering a selection, the drawer doesn't say why
/// none can be made, with masks or without.
#[test]
fn without_generators_the_drawer_gives_no_reason_for_them() {
    use egui_kittest::kittest::Queryable;
    for masks in [true, false] {
        let mut f = fixture(0.49);
        let e = &mut f.editor;
        if masks {
            let g = begin(e, sky(e));
            finish(e, g, Ok(generated(49)));
        }
        e.library = None;
        let ids: Vec<String> = e
            .select_offers()
            .iter()
            .map(|(offer, _)| offer.extension.clone())
            .collect();
        for id in ids {
            e.extensions.set_enabled(&id, false).unwrap();
        }
        assert!(e.select_offers().is_empty());
        let harness = panel_harness(f);
        assert!(
            harness
                .query_by_label("Add this photo to a catalog to use AI masks")
                .is_none(),
            "masks: {masks}"
        );
    }
}

/// The New row's Select buttons are disabled for the reasons the tiles were,
/// and say so, with their name, on hover; the Create tools beside them are
/// not.
#[test]
fn the_new_rows_select_buttons_say_why_they_are_disabled() {
    use egui_kittest::kittest::{NodeT, Queryable};
    let mut f = fixture(0.49);
    let e = &mut f.editor;
    let g = begin(e, sky(e));
    finish(e, g, Ok(generated(49)));
    // Not in a catalog: no AI masks.
    e.library = None;
    let mut harness = panel_harness(f);
    for name in ["Subject", "Sky", "Background"] {
        let label = format!("Select {name}");
        assert!(
            harness.get_by_label(&label).accesskit_node().is_disabled(),
            "{label}"
        );
        harness.get_by_label(&label).hover();
        harness.run_steps(12);
        let tip = format!("{label}\nAdd this photo to a catalog to use AI masks");
        assert!(harness.query_by_label(&tip).is_some(), "{tip}");
    }
    // In the drawer too, not only on hover.
    assert!(
        harness
            .query_by_label("Add this photo to a catalog to use AI masks")
            .is_some()
    );
    harness.get_by_label("Select Subject").click();
    harness.run_steps(4);
    let e = &harness.state().editor;
    assert!(e.selection.running().is_none() && e.selection.prompt.is_none());
    assert_eq!(e.document.edit.recipe().masks.len(), 1);
    assert!(
        !harness
            .get_by_label("New Brush mask")
            .accesskit_node()
            .is_disabled()
    );
}
