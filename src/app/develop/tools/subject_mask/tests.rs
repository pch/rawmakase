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
use rawmakase_extensions::protocol::viewer::Click;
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
    editor.set_library(library);
    editor.core.document.catalog_photo = Some(id);
    editor.core.document.opened_at(photo.clone());
    editor.core.document.set_image(image(level));
    let data = dir.path().join("data");
    let local = dir.path().join("local");
    if setup.models {
        rawmakase_ai_masks::fake::install_all(&local);
    }
    editor.core.extensions = Host::with_bundled_for_tests(
        &data,
        ID,
        program(&local, setup.endpoint, setup.report),
        rawmakase_extensions::session::QUEUE,
    );
    assert!(
        editor.core.extensions.get(ID).is_some(),
        "AI masks is bundled"
    );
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
        infrared: Default::default(),
    })
}

/// The tile `name` (Subject, Sky or Background) offers, asking for `target`.
fn tile(e: &Editor, name: &str, target: Target) -> Request {
    let (offer, why) = e
        .core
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
    e.core.document.edit.recipe().masks[n]
        .id
        .expect("an identified mask")
}
/// The first component of the first mask, made again.
fn regenerate_first(e: &Editor) -> Target {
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
        candidate: None,
        candidates: None,
    }
}
/// As [`generated`], an Object's raster.
fn generated_object(seed: u8) -> Generated {
    let mut g = generated(seed);
    g.source.feature = FEATURE_OBJECT.into();
    g
}
/// Selects mask `mask`'s first component in Masking, as a click on it does,
/// and the pass after: an Object's parts are picked.
fn pick(e: &mut Editor, mask: usize) {
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    e.select_mask(Some(mask), Some(0));
    e.end_aiming_off_mask();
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
    let guard = Guard::of(&editor.core.document.edit, request.target);
    let lifecycle = editor
        .core
        .extensions
        .mask_lifecycle(&request.generator.extension)
        .unwrap();
    editor.selection.pending = Some(Pending {
        request,
        guard,
        aimed,
        input: aimed.then(|| Collector::default().input()),
        call: Call {
            load: editor.core.document.load_id(),
            generation,
            cancel,
            lifecycle,
            phase: Phase::Preparing,
        },
        // Aiming's parts each join the parts before them; this one is the
        // first.
        join: (aimed && editor.selection.prompting.is_some()).then(Join::alone),
        viewport: None,
        candidate: None,
        edge: None,
        edge_open: false,
        anchor_bounds: None,
        cached_input: None,
        job_id: None,
        custom_name: None,
    });
    generation
}
fn finish(editor: &mut Editor, generation: u64, result: Result<Generated, Failure>) {
    let load = editor.core.document.load_id();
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
            e.core.messages.line()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn settled(e: &Editor) -> bool {
    e.selection.running().is_none()
}
/// What the extension was asked so far: each request's generator and input.
fn asked(e: &Editor) -> Vec<(String, Option<ViewerInput>)> {
    e.core
        .extensions
        .masks_sent()
        .iter()
        .map(|m| (m.generator.clone(), m.input.clone()))
        .collect()
}
/// The `n`th request's clicks and box, once it is sent, from Object.
fn object_click(e: &mut Editor, n: usize) -> (Vec<Click>, Option<[f32; 4]>) {
    pump(e, "the request to be sent", |e| asked(e).len() > n);
    match &asked(e)[n] {
        (generator, Some(ViewerInput::Prompt { clicks, bounds })) => {
            assert_eq!(generator, rawmakase_ai_masks::OBJECT);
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
    assert!(
        e.selection.prompting.is_some(),
        "{}",
        e.core.messages.line()
    );
}
/// The parts picked so far.
fn parts(e: &Editor) -> &Parts {
    &e.selection.prompting.as_ref().expect("picking parts").parts
}
/// Whether pixel `at` (fractions of the photo) of raster `id` is selected.
fn covers(id: &str, at: [f32; 2]) -> bool {
    let Ok(raster) = crate::storage::mask_assets::resolve_coverage(id) else {
        return false;
    };
    let (w, h) = (raster.width as usize, raster.height as usize);
    let x = ((at[0] * w as f32) as usize).min(w.saturating_sub(1));
    let y = ((at[1] * h as f32) as usize).min(h.saturating_sub(1));
    raster.data.get(y * w + x).is_some_and(|v| *v >= 128)
}

/// Whether component `component` of mask `mask` selects the pixel at `at`.
fn selects(e: &Editor, mask: usize, component: usize, at: [f32; 2]) -> bool {
    covers(&raster(e, mask, component).id, at)
}
/// The raster of component `component` of mask `mask`.
fn raster(e: &Editor, mask: usize, component: usize) -> BitmapMask {
    match &e.core.document.edit.recipe().masks[mask].components[component].shape {
        MaskShape::Bitmap(b) => b.clone(),
        other => panic!("not a raster: {other:?}"),
    }
}

fn draw_masking_panel(e: &mut Editor) {
    let ctx = e.context.clone();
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
    e.reconcile_view();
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
        let masks = &e.core.document.edit.recipe().masks;
        assert_eq!(masks.len(), n + 1);
        assert_eq!(masks[n].name, cut);
        let (steps, _) = e.core.document.edit.history().steps();
        assert_eq!(steps.last().unwrap().name, format!("Select {cut}"));
    }
}

/// An Object subtracted from an adjusted mask keeps it red for as long as the
/// photo waits for a pick, a failed one included, and no longer.
#[test]
fn picking_an_object_for_an_adjusted_mask_shows_it_in_red_until_it_ends() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    let g = begin(e, subject(e));
    finish(e, g, Ok(generated(10)));
    e.change_edit(None, |r| r.masks[0].adjust.exposure = 0.5);
    let target = Target::Component {
        mask: id(e, 0),
        op: MaskOp::Subtract,
    };
    e.compose_selected_mask();
    let request = tile(e, "Object", target);
    aim(e, request.clone());
    assert!(e.mask_overlay_on(), "waiting for the first pick");
    let g = begin_aimed(e, request);
    finish(e, g, Err(Failure::NothingThere));
    assert!(e.selection.prompting.is_some());
    assert!(e.mask_overlay_on(), "waiting for another try");
    e.selection.cancel_waiting();
    assert!(!e.mask_overlay_on());
    // Picked, then an older part deleted while more could be picked.
    e.compose_selected_mask();
    let request = tile(e, "Object", target);
    aim(e, request.clone());
    let g = begin_aimed(e, request);
    finish(e, g, Ok(generated_object(40)));
    assert!(e.selection.prompting.is_some());
    assert!(e.mask_overlay_on());
    e.remove_component(0, 0);
    e.end_aiming_off_mask();
    e.reconcile_view();
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 1);
    assert!(e.mask_overlay_on(), "the object is still there");
}

/// A selection given to an adjusted mask from its Add menu shows the mask in red
/// while it runs and once it is in, until the next adjustment; a failed one
/// leaves the mask as it was.
#[test]
fn a_selection_added_to_an_adjusted_mask_shows_it_in_red() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    let g = begin(e, subject(e));
    finish(e, g, Ok(generated(10)));
    e.change_edit(None, |r| r.masks[0].adjust.exposure = 0.5);
    assert!(!e.mask_overlay_on());
    let target = Target::Component {
        mask: id(e, 0),
        op: MaskOp::Subtract,
    };
    for (result, added) in [(Err(Failure::NoSky), false), (Ok(generated(30)), true)] {
        e.compose_selected_mask();
        let g = begin(e, tile(e, "Sky", target));
        assert!(e.mask_overlay_on(), "while it runs");
        finish(e, g, result);
        assert_eq!(e.mask_overlay_on(), added);
    }
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 2);
    e.change_edit(None, |r| r.masks[0].adjust.exposure = 1.);
    assert!(!e.mask_overlay_on());
    // Asked for by a command while no mask was selected, then selected before
    // it lands; O pressed meanwhile keeps the overlay off.
    for pressed_o in [false, true] {
        e.select_mask(None, None);
        let g = begin(e, tile(e, "Sky", target));
        e.select_mask(Some(0), Some(0));
        if pressed_o {
            e.view.masking.overlay_choice = Some(false);
        }
        finish(e, g, Ok(generated(50 + u8::from(pressed_o))));
        assert_eq!(e.mask_overlay_on(), !pressed_o);
    }
    // A click on the History step already shown.
    e.view.masking.overlay_choice = None;
    e.composed_selected_mask();
    assert!(e.mask_overlay_on());
    let now = e.core.document.edit.history().mark();
    e.jump_history(now);
    assert!(!e.mask_overlay_on());
}

/// A Point Color swatch is an adjustment as a slider is: it ends the red a new part
/// brought back, which would cover what the swatch changes.
#[test]
fn a_point_color_swatch_ends_the_red_a_new_part_brought_back() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    let g = begin(e, subject(e));
    finish(e, g, Ok(generated(10)));
    e.change_edit(None, |r| r.masks[0].adjust.exposure = 0.5);
    e.composed_selected_mask();
    assert!(e.mask_overlay_on());
    e.change_edit(None, |r| {
        r.masks[0].point_colors = vec![crate::model::point_color::PointColor::sampled([
            2., 0.6, 0.3,
        ])];
    });
    assert!(!e.mask_overlay_on());
}

#[test]
fn a_selection_becomes_one_named_mask_and_one_history_step() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    e.view.masking.overlay_choice = Some(false);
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
    let masks = &e.core.document.edit.recipe().masks;
    assert_eq!(masks.len(), 1);
    assert_eq!(masks[0].name, "Subject");
    assert!(masks[0].adjust.is_neutral());
    let MaskShape::Bitmap(b) = &masks[0].components[0].shape else {
        panic!("not a raster")
    };
    assert_eq!((b.width, b.height, b.sampling), (4, 3, BITMAP_SAMPLING));
    assert!(!masks[0].components[0].invert);
    assert_eq!(e.core.document.edit.history().steps().1, 1);
    assert_eq!(
        e.core.document.edit.history().steps().0[0].name,
        "Select Subject"
    );
    assert_eq!(e.selected_mask(), Some(0));
    assert!(e.mask_overlay_on());
    assert!(e.core.document.edit.save_state().needs_save());
    assert!(e.selection.running().is_none());
    // Undo removes it in one step.
    assert!(e.core.document.edit.undo());
    assert!(e.core.document.edit.recipe().masks.is_empty());
}

#[test]
fn background_is_an_inverted_component_not_an_inverted_mask() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, background(e));
    finish(e, g, Ok(generated(20)));
    let mask = &e.core.document.edit.recipe().masks[0];
    assert_eq!(mask.name, "Background");
    assert!(mask.components[0].invert && !mask.invert);
    assert_eq!(
        e.core.document.edit.history().steps().0[0].name,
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
    let mask = &e.core.document.edit.recipe().masks[0];
    assert_eq!(mask.components.len(), 2);
    assert_eq!(mask.components[1].op, MaskOp::Subtract);
    assert!(mask.components[1].invert);
    assert_eq!(e.selected_component().map(|(_, c)| c), Some(1));
}

fn subtract_subject_from_an_inverted_gradient(e: &mut Editor) -> u64 {
    e.change_edit(None, |r| {
        r.masks.push(MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.25, 0.5],
                to: [0.75, 0.5],
            })],
            invert: true,
            ..Default::default()
        });
    });
    let request = tile(
        e,
        "Subject",
        Target::Component {
            mask: id(e, 0),
            op: MaskOp::Subtract,
        },
    );
    begin(e, request)
}

#[test]
fn subtracting_subject_from_an_inverted_linear_gradient_reduces_coverage() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = subtract_subject_from_an_inverted_gradient(e);
    finish(e, g, Ok(generated(96)));

    let photo = image(0.2);
    let out = crate::rendered::Rendered {
        width: photo.width,
        height: photo.height,
        pixels: vec![[0.2; 3]; 48],
    };
    let recipe = e.core.document.edit.recipe();
    let overlay = crate::develop::masks::overlay_weights(&photo, recipe, 0, &out, None).unwrap();
    assert_eq!(recipe.masks[0].components.len(), 2);
    assert_eq!(
        overlay[0], 0.,
        "subtract must leave unselected pixels clear"
    );
    assert!((overlay[7] - (1. - 99. / 255.)).abs() < 0.01);
}

#[test]
fn an_in_flight_subject_subtraction_is_discarded_if_the_mask_is_inverted_again() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = subtract_subject_from_an_inverted_gradient(e);
    e.change_edit(None, |r| r.masks[0].invert = false);
    finish(e, g, Ok(generated(234)));

    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 1);
    assert_eq!(
        e.core.messages.line(),
        "The masks changed while selecting; nothing was added"
    );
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
    let before = e.core.document.edit.recipe().masks.clone();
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
    assert_eq!(e.core.document.edit.recipe().masks, before);
    assert_eq!(e.core.messages.line(), "A mask holds up to 32 components");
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
    let regenerating = tile(e, "Subject", regenerate_first(e));
    e.change_edit(None, |r| r.masks.clear());
    e.request_selection(request);
    assert!(e.selection.pending.is_none());
    assert!(e.core.document.edit.recipe().masks.is_empty());
    assert_eq!(
        e.core.messages.line(),
        "The masks changed. Start Subject again from the mask you want."
    );
    // Regenerating a component that is gone is refused before it runs too.
    e.core.messages.clear_line();
    e.request_selection(regenerating);
    assert!(e.selection.pending.is_none());
    assert_eq!(
        e.core.messages.line(),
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
    let before = e.core.document.edit.recipe().masks.clone();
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
    let masks = &e.core.document.edit.recipe().masks;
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
    assert!(e.core.document.edit.recipe().masks.is_empty());
    assert_eq!(e.core.document.edit.history().steps().1, 0);
    assert!(!e.core.document.edit.save_state().needs_save());
    assert_eq!(
        e.selection.failure.as_ref().map(|f| &f.failure),
        Some(&Failure::NoSubject)
    );
    assert_eq!(e.core.messages.line(), "No person or animal found");
    assert!(e.selection.running().is_none());

    e.selection.failure = None;
    let g = begin(e, subject(e));
    finish(e, g, Err(Failure::Cancelled));
    assert!(e.selection.failure.is_none() && e.selection.running().is_none());
    assert!(e.core.document.edit.recipe().masks.is_empty());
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
    assert!(e.core.document.edit.recipe().masks.is_empty());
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
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
    assert!(mask_assets::is_held(&taken_id));
    // Once the newer one finished with another raster, the late one is let go of.
    assert!(!mask_assets::is_held(&held_late));
    // Undone, the raster stays: History still names it.
    assert!(e.core.document.edit.undo());
    e.discard_raster(&taken_id);
    assert!(mask_assets::is_held(&taken_id));
    assert!(
        e.core
            .document
            .edit
            .jump(e.core.document.edit.history().steps().0[0].at())
    );

    // A result for another photo is dropped.
    let g = begin(e, subject(e));
    let wrong_load = e.core.document.load_id() + 5;
    e.selection_done(Done {
        load: wrong_load,
        generation: g,
        result: Ok(generated(42)),
    });
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
    // Cancelling stops it being applied even if the worker had finished, and with
    // nothing running its raster is let go of.
    e.selection.cancel();
    let stray = generated(43);
    let stray_id = stray.id.clone();
    finish(e, g, Ok(stray));
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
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
    let masks = &e.core.document.edit.recipe().masks;
    assert_eq!(masks.len(), 2, "{}", e.core.messages.line());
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
    let r = e.core.document.edit.recipe();
    assert_eq!(r.masks.len(), 3);
    assert_eq!(
        (
            r.exposure,
            r.masks[0].adjust.exposure,
            r.masks[0].name.as_str()
        ),
        (1., 0.5, "Sky")
    );
    // A second Select Subject is numbered, as a second brush is, so Sync
    // tells the two apart.
    assert_eq!(
        (r.masks[1].name.as_str(), r.masks[2].name.as_str()),
        ("Subject", "Subject 2")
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
    assert!(e.core.document.edit.recipe().masks.is_empty());
    // Changed and changed back is a different input, not the same one.
    let g = begin(e, subject(e));
    let before = e.core.document.edit.recipe().retouch.clone();
    e.change_edit(None, |r| r.retouch.clear());
    e.change_edit(None, |r| r.retouch = before);
    finish(e, g, Ok(generated(61)));
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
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
    let old = e.core.document.edit.recipe().masks[0].components[0]
        .shape
        .clone();
    let regenerate = tile(e, "Subject", regenerate_first(e));
    let g = begin(e, regenerate.clone());
    finish(e, g, Ok(generated(71)));
    let m = &e.core.document.edit.recipe().masks[0];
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
        e.core
            .document
            .edit
            .history()
            .steps()
            .0
            .last()
            .unwrap()
            .name,
        "Regenerate Subject"
    );

    // A failed regeneration leaves the old result in place.
    let before = e.core.document.edit.recipe().clone();
    let g = begin(e, regenerate.clone());
    finish(e, g, Err(Failure::Failed("boom".into())));
    assert_eq!(*e.core.document.edit.recipe(), before);

    // A correction to the shape while it runs cancels the result.
    let g = begin(e, regenerate);
    e.change_edit(None, |r| {
        r.masks[0].components[0].shape = MaskShape::Linear {
            from: [0.; 2],
            to: [1.; 2],
        }
    });
    let edited = e.core.document.edit.recipe().clone();
    finish(e, g, Ok(generated(72)));
    assert_eq!(*e.core.document.edit.recipe(), edited);
}

#[test]
fn a_new_photo_forgets_the_selection_that_was_running() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, subject(e));
    e.selection.clear_document();
    assert!(e.selection.running().is_none());
    finish(e, g, Ok(generated(80)));
    assert!(e.core.document.edit.recipe().masks.is_empty());
}

#[test]
fn a_selected_mask_survives_saving_and_reopening_without_the_store() {
    let mut f = fixture(0.2);
    let id;
    {
        let e = &mut f.editor;
        let g = begin(e, subject(e));
        // A seed no other test uses: registering the same raster elsewhere,
        // in a test running alongside, marks it unsaved again.
        let made = generated(201);
        id = made.id.clone();
        finish(e, g, Ok(made));
        assert!(e.flush());
        assert!(!e.core.document.edit.save_state().needs_save());
    }
    // The raster is in the catalog now; the process forgets it and reads it back.
    let catalog = f.editor.core.library.as_ref().unwrap().session.catalog();
    let loaded = catalog
        .load_edit(f.editor.core.document.catalog_photo.unwrap(), &f.photo)
        .unwrap()
        .unwrap();
    assert_eq!(
        loaded.recipe.mask_asset_ids().collect::<Vec<_>>(),
        [id.as_str()]
    );
    assert!(mask_assets::unsaved([id.as_str()]).is_empty());
    let read = catalog.mask_asset_loader().load(&id).unwrap().unwrap();
    assert_eq!(read.data, (0..12).map(|i| 201 + i).collect::<Vec<u8>>());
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
    let prev_tool = e.view.tool();
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400., 1400.),
            )),
            ..Default::default()
        },
        |ui| e.tool_drawer(ui),
    );
    e.view.set_tool(prev_tool);
    output.textures_delta.clear();
    e.reconcile_view();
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
    let mask = e.core.document.edit.mask_id(0).expect("the mask");
    e.view.masking.select_after_selection(mask, 0, &e.context);
    assert_eq!(said(e, "Regenerate"), 1, "the component is shown");

    // A new mask's selection failed.
    e.selection.failure = Some(Failed {
        request: subject(e),
        failure: Failure::NoSubject,
        guard: Guard::of(&e.core.document.edit, Target::NewMask),
        input: None,
        aimed: false,
        join: None,
        viewport: None,
        candidate: None,
        edge: None,
    });
    assert_eq!(said(e, "No person or animal found"), 1);
    assert_eq!(said(e, "Try again"), 1);
    assert_eq!(said(e, "Dismiss"), 1);

    // The component's own regeneration failed.
    e.selection.failure = Some(Failed {
        request: tile(e, "Subject", regenerate_first(e)),
        failure: Failure::Failed("boom".into()),
        guard: Guard::of(&e.core.document.edit, regenerate_first(e)),
        input: None,
        aimed: false,
        join: None,
        viewport: None,
        candidate: None,
        edge: None,
    });
    assert_eq!(said(e, "Selection failed: boom"), 1);
    assert_eq!(said(e, "Try again"), 1);
    e.selection.failure = None;

    // Running, for a new mask and for the component.
    let g = begin(e, sky(e));
    assert_eq!(said(e, "Finding the sky…"), 1);
    finish(e, g, Err(Failure::Cancelled));
    let g = begin(e, tile(e, "Subject", regenerate_first(e)));
    assert_eq!(said(e, "Finding the subject…"), 1);

    // A setup waiting while the component regenerates: the top shows the
    // progress in place of the setup card, so the card is under the component.
    let setup = Prompt::Setup {
        request: sky(e),
        setup: NeedsSetup {
            what: "the sky model".into(),
            bytes: 243_000_000,
        },
        guard: Guard::of(&e.core.document.edit, Target::NewMask),
        then: Resume::Select,
    };
    e.selection.prompt = Some(setup);
    assert_eq!(said(e, "Before “Select Sky” can run"), 1);
    assert_eq!(said(e, "Finding the subject…"), 1);
    finish(e, g, Err(Failure::Cancelled));
    // And with nothing running, in the tiles' place.
    assert_eq!(said(e, "Before “Select Sky” can run"), 1);
    e.selection.prompt = None;

    // Waiting for an Object's first part, and the part found nothing: said
    // in the waiting card, which can try again.
    let object = tile(e, "Object", Target::NewMask);
    e.selection.prompting = Some(Prompting::parts(object.clone(), None));
    e.selection.failure = Some(Failed {
        request: object,
        failure: Failure::NothingThere,
        guard: Guard::of(&e.core.document.edit, regenerate_first(e)),
        input: None,
        aimed: false,
        join: None,
        viewport: None,
        candidate: None,
        edge: None,
    });
    assert_eq!(
        said(
            e,
            "Nothing found there. Click directly on an object or drag a box around it.",
        ),
        1
    );
    assert_eq!(said(e, "Try again"), 1);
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
    let guard = Guard::of(&e.core.document.edit, Target::NewMask);
    e.selection.failure = Some(Failed {
        request: subject(e),
        failure: Failure::NoSubject,
        guard,
        input: None,
        aimed: false,
        join: None,
        viewport: None,
        candidate: None,
        edge: None,
    });
    draw_masking_panel(e);
    e.selection.failure = None;
    // Waiting for an Object's first part, and picking one's parts.
    let object = tile(e, "Object", Target::NewMask);
    e.selection.prompting = Some(Prompting::parts(object.clone(), None));
    draw_masking_panel(e);
    let mut prompting = Prompting::parts(object, None);
    prompting.parts.mask = Some(id(e, 0));
    prompting.parts.made = Some(Made {
        component: 0,
        op: MaskOp::Add,
        invert: false,
    });
    prompting.parts.parts.push(Part {
        raster: "part".into(),
        given: "part".into(),
        remove: false,
    });
    e.selection.prompting = Some(prompting);
    draw_masking_panel(e);
    e.selection.prompting = None;
    e.selection.prompt = Some(Prompt::Setup {
        request: subject(e),
        setup: NeedsSetup {
            what: "the selection models".into(),
            bytes: 270_000_000,
        },
        guard: Guard::of(&e.core.document.edit, Target::NewMask),
        then: Resume::Select,
    });
    draw_masking_panel(e);
    e.core.library = None;
    draw_masking_panel(e); // disabled with its reason
}

/// A part's result belongs to the picking that clicked it. Waiting that
/// begins while it runs (a setup finishing) takes up nothing of it: its
/// first part makes its own mask, rather than joining the one the earlier
/// picking's part made.
#[test]
fn a_new_aiming_takes_up_nothing_of_an_earlier_aimings_result() {
    let mut f = fixture(0.27);
    let e = &mut f.editor;
    // The click that asked for the setup was made picking parts, in Masking.
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    let waiting = tile(e, "Object", Target::NewMask);
    e.selection.prompt = Some(Prompt::Setup {
        request: waiting.clone(),
        setup: NeedsSetup {
            what: "the selection models".into(),
            bytes: 270_000_000,
        },
        guard: Guard::of(&e.core.document.edit, Target::NewMask),
        then: Resume::Aim,
    });
    // Picking an Object's parts, a part in flight.
    aim(e, waiting.clone());
    let g = begin_aimed(e, waiting.clone());
    // The setup finishes: waiting for a new mask begins again.
    e.mask_setup_done(
        &waiting.generator.extension,
        &waiting.generator.generator,
        Ok(serde_json::Value::Null),
    );
    let p = e.selection.prompting.as_ref().expect("waiting again");
    assert_eq!(p.request, waiting);
    finish(e, g, Ok(generated(120)));
    assert_eq!(
        e.core.document.edit.recipe().masks.len(),
        1,
        "the part is applied"
    );
    assert!(e.selection.prompting.is_some(), "still waiting");
    let parts = parts(e);
    assert!(parts.parts.is_empty() && parts.mask.is_none());
}

/// A setup resumes as its request was made, not as picking is when the
/// download was asked for: a part whose waiting ended while it ran (Escape)
/// goes back to waiting once set up, so nothing is found by itself; an
/// automatic request made while waiting for a part runs again by itself.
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
    let object = tile(e, "Object", Target::NewMask);
    aim(e, object.clone());
    let g = begin_aimed(e, object.clone());
    // Escape while the part runs.
    e.selection.cancel_waiting();
    finish(e, g, Err(setup()));
    let Some(Prompt::Setup { then, .. }) = &e.selection.prompt else {
        panic!("a setup card")
    };
    assert_eq!(*then, Resume::Aim);
    let before = e.core.document.edit.recipe().masks.clone();
    e.mask_setup_done(
        &object.generator.extension,
        &object.generator.generator,
        Ok(serde_json::Value::Null),
    );
    assert!(e.selection.pending.is_none(), "nothing found by itself");
    assert_eq!(e.core.document.edit.recipe().masks, before);
    let p = e.selection.prompting.as_ref().expect("waiting again");
    assert_eq!(p.request, object);

    // Sky from C's Add menu while waiting for a part: it runs again.
    let mut f = fixture(0.29);
    let e = &mut f.editor;
    three_masks(e, [true, true]);
    e.view.set_tool(Tool::Mask);
    aim(e, tile(e, "Object", Target::NewMask));
    let g = begin(e, sky(e));
    finish(e, g, Err(setup()));
    let Some(Prompt::Setup { then, .. }) = &e.selection.prompt else {
        panic!("a setup card")
    };
    assert_eq!(*then, Resume::Select);
}

/// One frame of the Masking panel with `events`, as its accessibility tree.
fn masking_panel_tree(e: &mut Editor, events: Vec<egui::Event>) -> egui::accesskit::TreeUpdate {
    masking_panel_tree_at(e, 400., events)
}
/// As [`masking_panel_tree`], the panel `width` points wide.
fn masking_panel_tree_at(
    e: &mut Editor,
    width: f32,
    events: Vec<egui::Event>,
) -> egui::accesskit::TreeUpdate {
    let prev_tool = e.view.tool();
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    let ctx = e.context.clone();
    ctx.enable_accesskit();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 900.),
            )),
            events,
            ..Default::default()
        },
        |ui| e.tool_drawer(ui),
    );
    e.view.set_tool(prev_tool);
    output.textures_delta.clear();
    e.reconcile_view();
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

/// Try again on the waiting card retries the request that failed: Sky from
/// C's Add menu, which found nothing while an Object waited for its first
/// part, runs again as it was asked, not as a part.
#[test]
fn the_aiming_cards_try_again_retries_the_request_that_failed() {
    use crate::app::develop::state::Tool;
    let mut f = fixture(0.33);
    let e = &mut f.editor;
    three_masks(e, [true, true]);
    e.view.set_tool(Tool::Mask);
    aim(e, tile(e, "Object", Target::NewMask));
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
    assert!(e.selection.prompting.is_some(), "still waiting");
    click_in_masking_panel(e, "Try again");
    assert_eq!(e.selection.running(), Some(&sky));
    assert!(e.selection.failure.is_none());
    answered(e);
}

/// Waiting for an Object's first part in B, a click that found nothing
/// there, shown on the waiting card.
fn aimed_click_failed_on_b(e: &mut Editor) {
    use crate::app::develop::state::Tool;
    three_masks(e, [false, false]);
    e.view.set_tool(Tool::Mask);
    let request = tile(
        e,
        "Object",
        Target::Component {
            mask: id(e, 1),
            op: MaskOp::Subtract,
        },
    );
    aim(e, request);
    e.prompt_click([0.5, 0.5], true);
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

/// The waiting card's Try again once the mask it waits for a part of was
/// deleted says the masks changed and ends the waiting too, which could only
/// refuse every click after.
#[test]
fn trying_again_once_the_mask_aimed_at_is_gone_ends_the_aiming() {
    let mut f = fixture(0.36);
    let e = &mut f.editor;
    aimed_click_failed_on_b(e);
    e.change_edit(None, |r| {
        r.masks.remove(1);
    });
    // The drawer settles after the deletion before anyone clicks.
    masking_panel_tree(e, vec![]);
    click_in_masking_panel(e, "Try again");
    assert!(e.selection.pending.is_none());
    assert!(e.selection.failure.is_none());
    assert!(e.selection.prompting.is_none(), "waiting ended");
    assert_eq!(
        e.core.messages.line(),
        "The masks changed. Start Object again from the mask you want."
    );
}

/// Try again on the drawer's card, for a part that failed after its
/// waiting ended (Escape while it ran), sends that click again: a raster
/// picked by hand is not found by itself.
#[test]
fn the_cards_try_again_retries_a_click_with_its_clicks() {
    use crate::app::develop::state::Tool;
    let mut f = fixture(0.34);
    let e = &mut f.editor;
    three_masks(e, [true, true]);
    e.view.set_tool(Tool::Mask);
    aim(e, tile(e, "Object", Target::NewMask));
    e.prompt_click([0.5, 0.5], true);
    let asked = e.selection.running().cloned().expect("the click runs");
    let pending = e.selection.pending.as_ref().unwrap();
    let (g, clicked) = (pending.call.generation, pending.input.clone());
    e.selection.cancel_waiting();
    finish(e, g, Err(Failure::NothingThere));
    click_in_masking_panel(e, "Try again");
    assert_eq!(e.selection.running(), Some(&asked));
    let pending = e.selection.pending.as_ref().unwrap();
    assert_eq!(pending.input, clicked, "with its click");
    assert!(!pending.aimed, "no picking takes up its result");
    answered(e);
}

/// A setup that finishes while another selection runs (one started from a
/// component's Regenerate, which the setup card doesn't hide) can't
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
        guard: Guard::of(&e.core.document.edit, Target::NewMask),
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
        e.core.messages.line().contains("Select Subject again"),
        "{}",
        e.core.messages.line()
    );
    finish(e, g, Err(Failure::Cancelled));
}

/// The drawer offers Subject and Background across the top row, then Object
/// and Sky, whatever order the extension lists them in; each asks its own
/// generator: Background is Subject's, inverted.
#[test]
fn the_tiles_are_subject_background_object_and_sky() {
    let f = fixture(0.2);
    let tiles = f.editor.core.extensions.mask_tiles();
    let tiles = super::ui::ordered(tiles);
    let named: Vec<_> = tiles
        .iter()
        .map(|(o, _)| (o.name.as_str(), o.generator.as_str(), o.invert, o.feature()))
        .collect();
    assert_eq!(
        named,
        [
            ("Subject", "subject", false, Some(Feature::Subject)),
            ("Background", "subject", true, Some(Feature::Background)),
            ("Object", "object", false, Some(Feature::Object)),
            ("Sky", "sky", false, Some(Feature::Sky)),
        ]
    );
    // Subject aims; Sky doesn't; Object only aims.
    assert!(tiles[0].0.takes_prompt() && !tiles[3].0.takes_prompt());
    assert!(tiles[2].0.takes_prompt() && !tiles[2].0.takes_none());
    assert_eq!(
        tiles[0].0.aim_hint(),
        "Click the subject on the photo, or drag a box around it"
    );
    // What the model names an Object mask by, whether or not the extension
    // is there.
    assert_eq!(tiles[2].0.provenance, FEATURE_OBJECT);
}

#[test]
fn aiming_at_something_new_starts_with_no_parts() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let object = tile(e, "Object", Target::NewMask);
    e.selection.prompting = Some(Prompting::parts(object.clone(), None));
    // Outside the photo, and a leave-out click before anything is selected, do nothing.
    e.prompt_click([1.5, 0.5], true);
    e.prompt_click([0.5, 0.5], false);
    assert!(e.selection.running().is_none());
    assert!(parts(e).parts.is_empty());
    // A first result makes the mask: the first part.
    let g = begin_aimed(e, object.clone());
    finish(e, g, Ok(generated_object(110)));
    assert_eq!(parts(e).mask, Some(id(e, 0)));
    assert_eq!(parts(e).parts.len(), 1);
    assert_eq!(parts(e).made.map(|m| m.component), Some(0));
    // Ending leaves the mask; leaving the photo does too.
    e.selection.end_prompting();
    assert!(e.selection.prompting.is_none() && e.core.document.edit.recipe().masks.len() == 1);
    // Boxes too small to be a drag are ignored.
    e.selection.prompting = Some(Prompting::parts(object, None));
    e.prompt_box([0.5, 0.5], [0.501, 0.501]);
    assert!(e.selection.running().is_none());
    e.selection.clear_document();
    assert!(e.selection.prompting.is_none());
}

/// Choosing Object from a menu puts a mask's White Balance selector away: the photo's next
/// click is the object's.
#[test]
fn aiming_puts_a_masks_white_balance_selector_away() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, sky(e));
    finish(e, g, Ok(generated(120)));
    for target in [
        Target::NewMask,
        Target::Component {
            mask: id(e, 0),
            op: MaskOp::Add,
        },
    ] {
        e.view.set_tool(crate::app::develop::state::Tool::Mask);
        e.select_mask(Some(0), Some(0));
        let mask = id(e, 0);
        e.take_mask_eyedropper(Some(
            crate::app::develop::tools::mask_tool::MaskEyedropper::WhiteBalance(mask),
        ));
        assert_eq!(e.light_pick_mask(), Some(0));
        e.request_selection(tile(e, "Object", target));
        assert!(e.selection.prompting.is_some());
        assert_eq!(e.light_pick_mask(), None);
        e.selection.end_prompting();
    }
}

/// A selection that runs by itself puts a mask's White Balance selector away as it starts, and
/// so does trying it again: one that finds nothing leaves no selector for the next click.
#[test]
fn a_running_selection_puts_a_masks_white_balance_selector_away() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, sky(e));
    finish(e, g, Ok(generated(120)));
    let pick = |e: &mut Editor| {
        e.view.set_tool(crate::app::develop::state::Tool::Mask);
        e.select_mask(Some(0), Some(0));
        let mask = id(e, 0);
        e.take_mask_eyedropper(Some(
            crate::app::develop::tools::mask_tool::MaskEyedropper::WhiteBalance(mask),
        ));
        assert_eq!(e.light_pick_mask(), Some(0));
    };
    let fail = |e: &mut Editor| {
        let running = e.selection.pending.as_ref().expect("a selection runs");
        let g = running.call.generation;
        finish(e, g, Err(Failure::NothingThere));
    };
    for target in [
        Target::NewMask,
        Target::Component {
            mask: id(e, 0),
            op: MaskOp::Add,
        },
    ] {
        pick(e);
        e.request_selection(tile(e, "Sky", target));
        assert_eq!(e.light_pick_mask(), None, "started");
        fail(e);
        assert_eq!(e.light_pick_mask(), None, "failed");
        pick(e);
        e.retry_failed_selection();
        assert_eq!(e.light_pick_mask(), None, "tried again");
        fail(e);
    }
}

#[test]
fn sky_is_a_plain_mask_of_its_own_and_background_is_the_inverted_subject() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, sky(e));
    let mut made = generated(120);
    made.source.feature = FEATURE_SKY.into();
    finish(e, g, Ok(made));
    let m = &e.core.document.edit.recipe().masks[0];
    assert_eq!(m.name, "Sky");
    assert!(!m.components[0].invert);
    assert_eq!(m.components[0].shape.kind(), "Sky");
    let MaskShape::Bitmap(b) = &m.components[0].shape else {
        panic!()
    };
    assert_eq!(feature_of(b, false), Feature::Sky);
    assert_eq!(feature_of(b, true), Feature::Sky);
    assert_eq!(
        e.core.document.edit.history().steps().0[0].name,
        "Select Sky"
    );
    // A photo without sky says so and adds nothing.
    let g = begin(e, sky(e));
    finish(e, g, Err(Failure::NoSky));
    assert_eq!(e.core.messages.line(), "No sky found");
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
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
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 1);
}

#[test]
fn a_box_starts_over_without_the_clicks_before_it() {
    let mut input = collector(vec![at(0.2, 0.2, true)], None);
    assert!(input.drag([0.3, 0.3], [0.7, 0.8]));
    assert!(input.clicks.is_empty());
    assert_eq!(input.bounds, Some([0.3, 0.3, 0.7, 0.8]));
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
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
    assert!(mask_assets::resolve(&id).is_ok());
}

#[test]
fn a_camera_exposure_change_while_selecting_invalidates_the_result() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    let g = begin(e, subject(e));
    e.change_edit(None, |r| r.camera_exposure += 0.5);
    finish(e, g, Ok(generated(160)));
    assert!(e.core.document.edit.recipe().masks.is_empty());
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
}

/// A raster saved before extensions, by Select Subject or Sky (and one that
/// saved no provenance, which only Select Subject made), finds the bundled
/// generator again by its provenance: Subject's, named Background when
/// inverted, or Sky's. Both are automatic, so Regenerate finds them again.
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
    for feature in [FEATURE_SUBJECT, FEATURE_SKY] {
        assert!(
            e.raster_generator(&saved(Some(feature)), false)
                .unwrap()
                .takes_none()
        );
    }
    // Built-in AI masks are already identified by their card header, so they
    // need no extra source line.
    assert_eq!(e.raster_source_text(&saved(Some(FEATURE_SUBJECT))), None);
    assert_eq!(e.raster_source_text(&saved(Some(FEATURE_SKY))), None);
    assert_eq!(e.raster_source_text(&saved(None)), None);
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
            e.core.document.edit.recipe().masks.len(),
            n + 1,
            "{}",
            e.core.messages.line()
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
    let masks = &e.core.document.edit.recipe().masks;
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
    assert_eq!(e.core.messages.line(), "A photo holds up to 16 masks");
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
        guard: Guard::of(&e.core.document.edit, Target::NewMask),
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
    assert_eq!(e.core.messages.line(), "A photo holds up to 16 masks");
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
    let before = e.core.document.edit.recipe().masks.clone();
    // The card's "Click the subject…", then a click on the photo.
    e.begin_aiming(request);
    assert!(e.selection.prompting.is_none(), "no aiming");
    assert_eq!(e.core.messages.line(), "A photo holds up to 16 masks");
    e.prompt_click([0.5, 0.5], true);
    assert!(e.selection.pending.is_none());
    assert_eq!(e.core.document.edit.recipe().masks, before);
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
    let before = e.core.document.edit.recipe().masks.clone();
    e.prompt_click([0.5, 0.5], true);
    if e.selection.pending.is_some() {
        answered(e);
    }
    assert_eq!(e.core.document.edit.recipe().masks, before);
    assert_eq!(e.core.messages.line(), "A photo holds up to 16 masks");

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
    let before = e.core.document.edit.recipe().masks.clone();
    e.prompt_click([0.5, 0.5], true);
    if e.selection.pending.is_some() {
        answered(e);
    }
    assert_eq!(e.core.document.edit.recipe().masks, before);
    // The mask aimed at is still the one aimed at, now full.
    assert_eq!(e.core.messages.line(), "A mask holds up to 32 components");
    e.selection.end_prompting();
    // Aiming that would begin on a full mask, as a failed selection's card
    // or a finished setup begins it, is refused for the limit before it
    // starts.
    e.begin_aiming(request);
    assert!(e.selection.prompting.is_none(), "no aiming");
    assert_eq!(e.core.messages.line(), "A mask holds up to 32 components");
    e.prompt_click([0.5, 0.5], true);
    assert!(e.selection.pending.is_none());
    assert_eq!(e.core.document.edit.recipe().masks, before);
}

/// Each part is asked for alone, and the parts make one component: the
/// union of their rasters. A click or box selects afresh, Shift adds a
/// part, and an Alt-click takes out what the model finds there; each is
/// one "Select Object" step.
#[test]
fn picking_parts_asks_for_each_part_alone() {
    let mut f = fixture(0.23);
    let e = &mut f.editor;
    let object = tile(e, "Object", Target::NewMask);
    aim(e, object.clone());
    let steps = |e: &Editor| {
        let (steps, count) = e.core.document.edit.history().steps();
        (count, steps[count - 1].name.clone())
    };
    // A first click makes the mask.
    e.prompt_click([0.2, 0.3], true);
    assert_eq!(object_click(e, 0), (vec![at(0.2, 0.3, true)], None));
    assert_eq!(e.selection.pending.as_ref().unwrap().request, object);
    answered(e);
    let masks = &e.core.document.edit.recipe().masks;
    assert_eq!((masks.len(), masks[0].name.as_str()), (1, "Object"));
    assert_eq!(
        raster(e, 0, 0).source.unwrap().feature,
        FEATURE_OBJECT,
        "an Object mask records the Object generator"
    );
    let (first, _) = steps(e);
    let regenerate = Target::Regenerate {
        mask: id(e, 0),
        component: 0,
    };
    // Shift-click: another part, asked alone, joined into the component.
    e.add_part_click([0.8, 0.7]);
    assert_eq!(object_click(e, 1), (vec![at(0.8, 0.7, true)], None));
    assert_eq!(
        e.selection.pending.as_ref().unwrap().request.target,
        regenerate
    );
    answered(e);
    // Shift-drag: another, a box alone.
    e.add_part_box([0.6, 0.05], [0.95, 0.2]);
    assert_eq!(object_click(e, 2), (vec![], Some([0.6, 0.05, 0.95, 0.2])));
    answered(e);
    let components = &e.core.document.edit.recipe().masks[0].components;
    assert_eq!(components.len(), 1, "{}", e.core.messages.line());
    assert!(components[0].op == MaskOp::Add && !components[0].invert);
    assert_eq!(parts(e).parts.len(), 3);
    for at in [[0.2, 0.3], [0.8, 0.7], [0.8, 0.1]] {
        assert!(selects(e, 0, 0, at), "the union selects {at:?}");
    }
    assert!(!selects(e, 0, 0, [0.5, 0.95]));
    let source = raster(e, 0, 0).source.unwrap();
    assert_eq!(
        source.feature, FEATURE_OBJECT,
        "the union is still an Object"
    );
    assert_eq!(steps(e), (first + 2, "Select Object".to_owned()));
    // Alt-click on the second part asks what is there, alone, and takes it
    // out; the others stay selected.
    e.prompt_click([0.75, 0.75], false);
    assert_eq!(object_click(e, 3), (vec![at(0.75, 0.75, true)], None));
    assert_eq!(
        e.selection.pending.as_ref().unwrap().request.target,
        regenerate
    );
    answered(e);
    assert!(!selects(e, 0, 0, [0.8, 0.7]), "taken out");
    assert!(selects(e, 0, 0, [0.2, 0.3]) && selects(e, 0, 0, [0.8, 0.1]));
    assert_eq!(steps(e), (first + 3, "Select Object".to_owned()));
    assert_eq!(parts(e).parts.len(), 4);
    // A plain click selects afresh: one part, in place of the others, in
    // one step.
    e.prompt_click([0.5, 0.5], true);
    assert_eq!(object_click(e, 4), (vec![at(0.5, 0.5, true)], None));
    answered(e);
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 1);
    assert_eq!(parts(e).parts.len(), 1);
    assert!(selects(e, 0, 0, [0.5, 0.5]) && !selects(e, 0, 0, [0.2, 0.3]));
    assert_eq!(steps(e), (first + 4, "Select Object".to_owned()));
    // A part alone is its own raster.
    assert_eq!(raster(e, 0, 0).id, parts(e).parts[0].raster);
    // So does a plain box.
    e.add_part_click([0.1, 0.9]);
    answered(e);
    e.prompt_box([0.2, 0.2], [0.4, 0.6]);
    assert_eq!(object_click(e, 6), (vec![], Some([0.2, 0.2, 0.4, 0.6])));
    answered(e);
    assert_eq!(parts(e).parts.len(), 1);

    // Clicks and boxes while a selection runs are ignored, not queued, and
    // so are Alt-clicks.
    e.add_part_click([0.5, 0.5]);
    e.add_part_click([0.6, 0.6]);
    e.prompt_box([0.1, 0.1], [0.9, 0.9]);
    e.prompt_click([0.3, 0.4], false);
    assert_eq!(object_click(e, 7).0, [at(0.5, 0.5, true)]);
    answered(e);
    assert_eq!(asked(e).len(), 8, "nothing else was sent");
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 1);
    assert_eq!(parts(e).parts.len(), 2);
}

/// One frame of the photo in Masking, with `events` and `modifiers` held, as
/// the viewport reads them.
fn photo_frame(e: &mut Editor, events: Vec<egui::Event>, modifiers: egui::Modifiers) {
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::splat(200.),
            )),
            events: std::iter::once(egui::Event::ModifiersChanged(modifiers))
                .chain(events)
                .collect(),
            ..Default::default()
        },
        |ui| {
            e.mask_keys(ui.ctx());
            e.viewport_ui(ui);
            e.reconcile_view();
        },
    );
    output.textures_delta.clear();
}
/// A press at `a` let go at `b` on the photo, with `modifiers` held: a
/// click when they are the same.
fn gesture_on_photo(e: &mut Editor, a: egui::Pos2, b: egui::Pos2, modifiers: egui::Modifiers) {
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    };
    photo_frame(e, vec![egui::Event::PointerMoved(a)], modifiers);
    photo_frame(e, vec![button(a, true)], modifiers);
    for k in 1..=4 {
        let at = a + (b - a) * (k as f32 / 4.);
        photo_frame(e, vec![egui::Event::PointerMoved(at)], modifiers);
    }
    photo_frame(e, vec![button(b, false)], modifiers);
    photo_frame(e, vec![], modifiers);
}

/// Escape stops an Object waiting for its first part and keeps Masking
/// open, as it drops a gradient waiting to be drawn; the next closes it.
#[test]
fn escape_stops_an_object_waiting_for_its_first_part() {
    use crate::app::develop::state::Tool;
    let escape = || egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let mut f = fixture(0.28);
    let e = &mut f.editor;
    e.view.set_tool(Tool::Mask);
    aim(e, tile(e, "Object", Target::NewMask));
    assert!(e.selection.waits_for_a_part());
    photo_frame(e, vec![escape()], egui::Modifiers::NONE);
    assert!(e.selection.prompting.is_none(), "waiting stopped");
    assert!(e.view.is(Tool::Mask), "Masking stays open");
    photo_frame(e, vec![escape()], egui::Modifiers::NONE);
    assert!(e.view.is(Tool::None), "the next Escape closes Masking");
}

/// While an Object waits for its parts, a pinch or Ctrl/Cmd+wheel zooms the
/// photo, to pick at its edges up close, and asks for no part.
#[test]
fn zooming_while_an_object_waits_picks_nothing() {
    use crate::app::develop::state::Tool;
    use egui::{Modifiers, Pos2, Vec2};
    let mut f = fixture(0.31);
    let e = &mut f.editor;
    e.preview.texture = Some(
        e.context
            .load_texture(
                "photo",
                egui::ColorImage::filled([8, 6], egui::Color32::GRAY),
                egui::TextureOptions::LINEAR,
            )
            .into(),
    );
    e.view.set_tool(Tool::Mask);
    aim(e, tile(e, "Object", Target::NewMask));
    let over = egui::Event::PointerMoved(Pos2::new(100., 100.));
    photo_frame(e, vec![over], Modifiers::NONE);
    let fitted = e.view.zoom;
    let wheel = egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: Vec2::new(0., 2.),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::COMMAND,
    };
    photo_frame(e, vec![wheel], Modifiers::COMMAND);
    for _ in 0..60 {
        photo_frame(e, vec![], Modifiers::NONE);
    }
    assert!(e.view.zoom.on);
    assert!(e.view.zoom.level > fitted.level, "{:?}", e.view.zoom);
    let wheeled = e.view.zoom.level;
    // The 8-pixel photo fits far past the closest level, so pinch out.
    photo_frame(e, vec![egui::Event::Zoom(0.5)], Modifiers::NONE);
    assert!(e.view.zoom.level < wheeled * 0.6, "{:?}", e.view.zoom);
    assert!(e.selection.waits_for_a_part(), "no part was asked for");
    assert!(e.view.is(Tool::Mask));
}

#[test]
fn a_spent_click_does_not_pick_an_object() {
    use crate::app::develop::state::Tool;
    use egui::{Modifiers, Pos2, Vec2};
    let mut f = fixture(0.31);
    let e = &mut f.editor;
    e.preview.texture = Some(
        e.context
            .load_texture(
                "photo",
                egui::ColorImage::filled([8, 6], egui::Color32::GRAY),
                egui::TextureOptions::LINEAR,
            )
            .into(),
    );
    e.view.set_tool(Tool::Mask);
    aim(e, tile(e, "Object", Target::NewMask));
    let at = Pos2::new(100., 100.);
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    photo_frame(e, vec![egui::Event::PointerMoved(at)], Modifiers::NONE);
    photo_frame(e, vec![button(true)], Modifiers::NONE);
    e.selection.prompting.as_mut().unwrap().viewport = None;
    let ctx = e.context.clone();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::splat(200.))),
            events: vec![button(false)],
            ..Default::default()
        },
        |ui| {
            e.view.masking.spent.spend(ui.ctx());
            e.viewport_ui(ui);
        },
    );
    output.textures_delta.clear();

    assert!(e.selection.waits_for_a_part());
    assert!(e.selection.running().is_none());
    assert!(e.selection.prompting.as_ref().unwrap().viewport.is_some());
}

/// On the photo, what the gestures say: a click or a box selects a part,
/// with Shift another one, and a plain box replaces them all. Alt is
/// [`alt_click_and_alt_drag_take_out_what_is_selected_there`].
#[test]
fn shift_on_the_photo_adds_a_part_and_a_box_replaces_them() {
    use crate::app::develop::state::Tool;
    use egui::{Modifiers, Pos2};
    let mut f = fixture(0.29);
    let e = &mut f.editor;
    e.preview.texture = Some(
        e.context
            .load_texture(
                "photo",
                egui::ColorImage::filled([8, 6], egui::Color32::GRAY),
                egui::TextureOptions::LINEAR,
            )
            .into(),
    );
    e.view.set_tool(Tool::Mask);
    aim(e, tile(e, "Object", Target::NewMask));
    photo_frame(e, vec![], Modifiers::NONE);
    let click = |e: &mut Editor, at: Pos2, modifiers| gesture_on_photo(e, at, at, modifiers);
    let target = |e: &Editor| e.selection.running().map(|r| r.target);

    click(e, Pos2::new(60., 100.), Modifiers::NONE);
    let (clicks, _) = object_click(e, 0);
    assert!(clicks.len() == 1 && clicks[0].positive);
    assert_eq!(target(e), Some(Target::NewMask));
    answered(e);
    let mask = id(e, 0);
    click(e, Pos2::new(140., 100.), Modifiers::SHIFT);
    let (clicks, _) = object_click(e, 1);
    assert!(clicks.len() == 1 && clicks[0].positive);
    let another = Target::Regenerate { mask, component: 0 };
    assert_eq!(target(e), Some(another));
    answered(e);
    gesture_on_photo(
        e,
        Pos2::new(40., 40.),
        Pos2::new(100., 80.),
        Modifiers::SHIFT,
    );
    let (clicks, bounds) = object_click(e, 2);
    assert!(clicks.is_empty() && bounds.is_some());
    assert_eq!(target(e), Some(another));
    answered(e);
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 1);
    assert_eq!(parts(e).parts.len(), 3);
    gesture_on_photo(
        e,
        Pos2::new(40., 40.),
        Pos2::new(100., 80.),
        Modifiers::NONE,
    );
    object_click(e, 3);
    answered(e);
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 1);
    assert_eq!(parts(e).parts.len(), 1);
}

/// Alt deselects: an Alt-click asks the model what is there, as a click
/// does, and takes it out of the Object, keeping the rest; an Alt-drag does
/// the same with its box, rather than replacing every part with it. In
/// Deselect, a click, Shift or not, does what an Alt-click does.
#[test]
fn alt_and_deselect_take_out_what_the_model_finds() {
    use crate::app::develop::state::Tool;
    use egui::{Modifiers, Pos2};
    let mut f = fixture(0.29);
    let e = &mut f.editor;
    e.preview.texture = Some(
        e.context
            .load_texture(
                "photo",
                egui::ColorImage::filled([8, 6], egui::Color32::GRAY),
                egui::TextureOptions::LINEAR,
            )
            .into(),
    );
    e.view.set_tool(Tool::Mask);
    aim(e, tile(e, "Object", Target::NewMask));
    photo_frame(e, vec![], Modifiers::NONE);
    let click = |e: &mut Editor, at: Pos2, modifiers| gesture_on_photo(e, at, at, modifiers);
    let steps = |e: &Editor| {
        let (steps, count) = e.core.document.edit.history().steps();
        (count, steps[count - 1].name.clone())
    };
    let target = |e: &Editor| e.selection.running().map(|r| r.target);
    // An Alt-click before anything is selected asks nothing.
    click(e, Pos2::new(40., 90.), Modifiers::ALT);
    assert!(e.selection.pending.is_none());
    // Two discs, left and right, and a band along the bottom.
    click(e, Pos2::new(40., 90.), Modifiers::NONE);
    object_click(e, 0);
    answered(e);
    click(e, Pos2::new(160., 90.), Modifiers::SHIFT);
    object_click(e, 1);
    answered(e);
    gesture_on_photo(
        e,
        Pos2::new(20., 155.),
        Pos2::new(180., 170.),
        Modifiers::SHIFT,
    );
    object_click(e, 2);
    answered(e);
    let (left, right, band) = ([0.2, 0.43], [0.8, 0.43], [0.5, 0.9]);
    for at in [left, right, band] {
        assert!(selects(e, 0, 0, at), "{at:?} selected");
    }
    let first = steps(e).0;
    let part = Target::Regenerate {
        mask: id(e, 0),
        component: 0,
    };

    // Alt-click on the right disc asks for what is there, and takes it out.
    click(e, Pos2::new(160., 90.), Modifiers::ALT);
    let (clicks, bounds) = object_click(e, 3);
    assert!(clicks.len() == 1 && clicks[0].positive && bounds.is_none());
    assert_eq!(target(e), Some(part));
    answered(e);
    assert!(!selects(e, 0, 0, right), "the right disc is out");
    assert!(selects(e, 0, 0, left) && selects(e, 0, 0, band));
    assert_eq!(steps(e), (first + 1, "Select Object".to_owned()));
    let p = &parts(e).parts;
    assert_eq!(p.len(), 4);
    assert!(p[3].remove, "the part taken out");

    // Alt-drag around the left disc takes it out; the band stays.
    gesture_on_photo(e, Pos2::new(5., 50.), Pos2::new(85., 140.), Modifiers::ALT);
    let (clicks, bounds) = object_click(e, 4);
    assert!(clicks.is_empty() && bounds.is_some());
    answered(e);
    assert!(!selects(e, 0, 0, left), "the left disc is out");
    assert!(selects(e, 0, 0, band), "the band stays");
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 1);

    // A part added after one taken out is selected again.
    click(e, Pos2::new(160., 90.), Modifiers::SHIFT);
    object_click(e, 5);
    answered(e);
    assert!(selects(e, 0, 0, right), "selected again");

    // In Deselect, a plain click and a Shift-click take out.
    e.selection.deselect = true;
    click(e, Pos2::new(160., 90.), Modifiers::NONE);
    object_click(e, 6);
    answered(e);
    assert!(!selects(e, 0, 0, right));
    assert!(selects(e, 0, 0, band));
    click(e, Pos2::new(100., 162.), Modifiers::SHIFT);
    object_click(e, 7);
    answered(e);
    assert!(parts(e).parts.last().unwrap().remove);
}

/// Taking a part out takes with it what is left of a patch it cut into when
/// that is under a tenth of the patch, as the model's edges move: a cow
/// deselected leaves no outline, and a shirt that loses its sleeve keeps
/// the rest.
#[test]
fn taking_out_leaves_no_outline_of_what_it_took() {
    let (w, h) = (30usize, 16usize);
    let rect = |x0: usize, x1: usize, y0: usize, y1: usize| {
        let mut d = vec![0u8; w * h];
        for y in y0..y1 {
            for x in x0..x1 {
                d[y * w + x] = 255;
            }
        }
        d
    };
    // A cow 12 by 12, taken out one pixel in from its edge: its outline goes.
    let mut data = rect(2, 14, 2, 14);
    take_out(&mut data, &rect(3, 14, 2, 14), w, h);
    assert!(data.iter().all(|v| *v == 0), "no outline left");
    // A shirt 10 by 14 with a sleeve 2 by 14 at its side: the shirt stays.
    let mut data = rect(16, 26, 1, 15);
    take_out(&mut data, &rect(24, 26, 1, 15), w, h);
    assert_eq!(data, rect(16, 24, 1, 15));
}

/// A mask's Subtract menu offers Object, which only aims: its parts are
/// taken out of that mask.
#[test]
fn a_masks_subtract_menu_aims_object_at_it() {
    use crate::app::develop::state::Tool;
    let mut f = fixture(0.31);
    let e = &mut f.editor;
    let g = begin(e, sky(e));
    finish(e, g, Ok(generated(33)));
    e.view.set_tool(Tool::Mask);
    e.select_mask(Some(0), Some(0));
    click_in_masking_panel(e, "Subtract");
    click_in_masking_panel(e, "Object");
    let p = e.selection.prompting.as_ref().expect("waiting");
    assert_eq!(
        p.request.target,
        Target::Component {
            mask: id(e, 0),
            op: MaskOp::Subtract
        }
    );
    assert_eq!(p.request.generator.generator, rawmakase_ai_masks::OBJECT);
    assert!(p.parts.made.is_none(), "waiting for the first part");
}

/// Undo while picking parts takes the part it undid away from the picking
/// too, and Redo puts it back. Once the component is changed by other
/// means, the next part starts afresh, and once the mask itself is undone,
/// the next click makes a new one.
#[test]
fn undoing_a_part_takes_it_out_of_the_aiming() {
    let mut f = fixture(0.24);
    let e = &mut f.editor;
    aim(e, tile(e, "Object", Target::NewMask));
    e.prompt_click([0.2, 0.3], true);
    answered(e);
    e.add_part_click([0.8, 0.7]);
    answered(e);
    assert!(selects(e, 0, 0, [0.8, 0.7]));
    e.undo();
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 1);
    assert!(!selects(e, 0, 0, [0.8, 0.7]));
    // Another part joins the first alone.
    e.add_part_click([0.2, 0.8]);
    let join = e.selection.pending.as_ref().unwrap().join.clone().unwrap();
    assert_eq!(join.others.len(), 1, "the undone part is gone");
    assert_eq!(
        e.selection.pending.as_ref().unwrap().request.target,
        regenerate_first(e)
    );
    answered(e);
    assert_eq!(parts(e).parts.len(), 2);
    // Undo that, and the part undone before is still undone; Shift adds it
    // again, and Undo then Redo keeps both.
    e.undo();
    e.add_part_click([0.8, 0.7]);
    object_click(e, 3);
    answered(e);
    e.undo();
    e.end_aiming_off_mask();
    assert_eq!(parts(e).parts.len(), 1, "Undo took the part out");
    e.redo();
    e.end_aiming_off_mask();
    assert_eq!(parts(e).parts.len(), 2, "Redo put the second part back");
    // An Alt-click takes the second out of what Redo put back.
    e.prompt_click([0.8, 0.7], false);
    object_click(e, 4);
    answered(e);
    assert!(!selects(e, 0, 0, [0.8, 0.7]) && selects(e, 0, 0, [0.2, 0.3]));
    assert_eq!(parts(e).parts.len(), 3);
    // A component replaced with an unseen raster (even at a different size) is
    // split into its own patches, and Shift-click joins a new part beside them.
    e.change_edit(None, |r| {
        if let MaskShape::Bitmap(b) = &mut r.masks[0].components[0].shape {
            b.id = generated(77).id;
        }
    });
    e.add_part_click([0.8, 0.7]);
    object_click(e, 5);
    answered(e);
    assert_eq!(parts(e).parts.len(), 2, "unseen raster split and joined");
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 1);
    // Once the mask is gone, the next part makes a new one.
    e.change_edit(None, |r| r.masks.clear());
    assert!(e.selection.prompting.is_some(), "still aiming");
    e.add_part_click([0.5, 0.5]);
    object_click(e, 6);
    assert_eq!(
        e.selection.pending.as_ref().unwrap().request.target,
        Target::NewMask
    );
    answered(e);
    assert_eq!(e.core.document.edit.recipe().masks.len(), 1);
}

/// The parts make one component, however their mask asks: an inverted
/// tile's (Background picked by hand) is inverted, so what is outside every
/// part is selected; a mask's Subtract or Intersect parts take away, or
/// keep, their union.
#[test]
fn parts_join_as_their_mask_asks() {
    let mut f = fixture(0.25);
    let e = &mut f.editor;
    aim(e, background(e));
    e.prompt_click([0.2, 0.3], true);
    answered(e);
    e.add_part_click([0.8, 0.7]);
    answered(e);
    let components = &e.core.document.edit.recipe().masks[0].components;
    assert_eq!(
        components
            .iter()
            .map(|c| (c.op, c.invert))
            .collect::<Vec<_>>(),
        [(MaskOp::Add, true)]
    );
    assert!(selects(e, 0, 0, [0.2, 0.3]) && selects(e, 0, 0, [0.8, 0.7]));
    e.selection.end_prompting();

    let aimed = |e: &Editor, op| tile(e, "Object", Target::Component { mask: id(e, 0), op });
    for (op, n) in [(MaskOp::Subtract, 2), (MaskOp::Intersect, 3)] {
        aim(e, aimed(e, op));
        e.prompt_click([0.2, 0.3], true);
        answered(e);
        e.add_part_click([0.8, 0.7]);
        answered(e);
        let components = &e.core.document.edit.recipe().masks[0].components;
        assert_eq!(components.len(), n, "{}", e.core.messages.line());
        assert_eq!(
            (components[n - 1].op, components[n - 1].invert),
            (op, false)
        );
        assert!(selects(e, 0, n - 1, [0.2, 0.3]) && selects(e, 0, n - 1, [0.8, 0.7]));
        // A plain click replaces the parts, in the same component.
        e.prompt_click([0.5, 0.5], true);
        answered(e);
        assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), n);
        assert!(!selects(e, 0, n - 1, [0.2, 0.3]));
        e.selection.end_prompting();
    }
}

/// A part that failed, tried again, joins the parts it was asked beside:
/// another part is added, and a part selected afresh replaces them.
#[test]
fn trying_a_part_again_joins_the_parts_it_was_asked_beside() {
    let mut f = fixture(0.26);
    let e = &mut f.editor;
    aim(e, tile(e, "Object", Target::NewMask));
    let fail = |e: &mut Editor| {
        let g = e
            .selection
            .pending
            .as_ref()
            .expect("the click")
            .call
            .generation;
        finish(e, g, Err(Failure::NothingThere));
    };
    e.prompt_click([0.2, 0.3], true);
    answered(e);
    e.add_part_click([0.8, 0.7]);
    fail(e);
    e.retry_failed_selection();
    answered(e);
    assert_eq!(parts(e).parts.len(), 2, "{}", e.core.messages.line());
    assert!(selects(e, 0, 0, [0.2, 0.3]) && selects(e, 0, 0, [0.8, 0.7]));
    e.prompt_click([0.5, 0.5], true);
    fail(e);
    assert_eq!(parts(e).parts.len(), 2);
    e.retry_failed_selection();
    answered(e);
    assert_eq!(parts(e).parts.len(), 1, "{}", e.core.messages.line());
    assert!(!selects(e, 0, 0, [0.2, 0.3]));
}

/// A part that fails after the picking ended still joins the parts it was
/// asked beside when it is tried again: their own rasters wait for Try
/// again rather than being let go of with the picking.
#[test]
fn trying_a_part_again_after_the_picking_ended_keeps_its_parts() {
    let mut f = fixture(0.30);
    let e = &mut f.editor;
    aim(e, tile(e, "Object", Target::NewMask));
    e.prompt_click([0.2, 0.3], true);
    answered(e);
    e.add_part_click([0.8, 0.7]);
    answered(e);
    e.add_part_click([0.5, 0.95]);
    object_click(e, 2);
    e.selection.end_prompting();
    let g = e
        .selection
        .pending
        .as_ref()
        .expect("the click")
        .call
        .generation;
    finish(e, g, Err(Failure::NothingThere));
    e.check_mask_requests();
    e.retry_failed_selection();
    answered(e);
    e.check_mask_requests();
    assert!(
        selects(e, 0, 0, [0.2, 0.3])
            && selects(e, 0, 0, [0.8, 0.7])
            && selects(e, 0, 0, [0.5, 0.95]),
        "joined the parts it was asked beside: {}",
        e.core.messages.line()
    );
}

/// Aiming holds each part's own raster while it is open and lets go of it
/// once it ends; the union the component names stays, as does a part that
/// was the component by itself. A part whose answer
/// comes after Done still joins the parts it was asked beside.
#[test]
fn ending_aiming_lets_go_of_the_parts_own_rasters() {
    let mut f = fixture(0.27);
    let e = &mut f.editor;
    aim(e, tile(e, "Object", Target::NewMask));
    e.prompt_click([0.2, 0.3], true);
    answered(e);
    e.add_part_click([0.8, 0.7]);
    answered(e);
    let own: Vec<String> = parts(e).parts.iter().map(|p| p.raster.clone()).collect();
    let union = raster(e, 0, 0).id;
    assert!(!own.contains(&union));
    assert!(own.iter().all(|id| mask_assets::is_held(id)));
    // Another part, still running when aiming ends.
    e.add_part_click([0.5, 0.95]);
    object_click(e, 2);
    e.selection.end_prompting();
    answered(e);
    e.check_mask_requests();
    assert!(
        selects(e, 0, 0, [0.2, 0.3])
            && selects(e, 0, 0, [0.8, 0.7])
            && selects(e, 0, 0, [0.5, 0.95]),
        "joined the parts it was asked beside: {}",
        e.core.messages.line()
    );
    let kept = raster(e, 0, 0).id;
    assert!(mask_assets::is_held(&kept) && mask_assets::is_held(&union));
    // The first part was the component by itself, as History's first step
    // still says; the second was only ever a part.
    assert!(mask_assets::is_held(&own[0]));
    assert!(
        !mask_assets::is_held(&own[1]),
        "a part's own raster is let go of"
    );
}

/// The parts' own rasters stay in memory, unsaved, while the picking goes
/// on, so they count towards what a photo's masks may use: Deselects that
/// leave the mask as it was still hold a raster each, and once they fill the
/// budget another part is refused rather than taking more memory.
#[test]
fn the_parts_own_rasters_count_towards_the_masks_memory() {
    let mut f = fixture(0.29);
    let e = &mut f.editor;
    aim(e, tile(e, "Object", Target::NewMask));
    e.prompt_click([0.2, 0.3], true);
    answered(e);
    // Parts picked earlier in this picking, as Deselects that took nothing
    // out leave them: the largest rasters a mask takes, enough of them to
    // fill the budget.
    let side = mask_assets::MAX_SIDE;
    let count = mask_assets::EDIT_BYTES / (side as usize * side as usize) + 1;
    let held: Vec<Part> = (0..count)
        .map(|n| {
            let mut data = vec![0u8; side as usize * side as usize];
            data[n] = 255;
            let raster = mask_assets::register(Bitmap {
                width: side,
                height: side,
                channels: 1,
                depth: 1,
                data,
            })
            .unwrap();
            Part {
                raster,
                given: format!("held {n}"),
                remove: true,
            }
        })
        .collect();
    let parts = &mut e.selection.prompting.as_mut().unwrap().parts;
    parts.seen.push(("an earlier union".into(), held));
    let steps = e.core.document.edit.history().steps().1;
    e.add_part_click([0.8, 0.7]);
    answered(e);
    assert_eq!(
        e.core.messages.line(),
        "This photo's masks use too much memory for another selection"
    );
    assert_eq!(e.core.document.edit.history().steps().1, steps);
    assert!(!selects(e, 0, 0, [0.8, 0.7]));
}

/// A saved Object mask is labelled and drawn as an Object, and selecting it
/// picks its parts with its own generator; Subject, Sky and Background,
/// which find what they mask by themselves, are never picked so.
#[test]
fn an_object_mask_is_named_and_picked_when_selected() {
    let mut f = fixture(0.28);
    let e = &mut f.editor;
    aim(e, tile(e, "Object", Target::NewMask));
    e.prompt_click([0.2, 0.3], true);
    answered(e);
    e.selection.end_prompting();
    let b = raster(e, 0, 0);
    assert_eq!(feature_of(&b, false), Feature::Object);
    assert_eq!(e.raster_source_text(&b), None);
    let generator = e.raster_generator(&b, false).unwrap();
    assert_eq!(generator.generator, rawmakase_ai_masks::OBJECT);
    pick(e, 0);
    let p = e.selection.prompting.as_ref().expect("picking its parts");
    assert_eq!(p.request.generator.generator, rawmakase_ai_masks::OBJECT);
    assert_eq!(p.request.target, regenerate_first(e));
    assert_eq!(parts(e).parts.len(), 1);
    // Another mask selected ends it; a Subject selected starts none.
    let g = begin(e, subject(e));
    finish(e, g, Ok(generated(28)));
    e.end_aiming_off_mask();
    assert!(e.selection.prompting.is_none());
    pick(e, 1);
    assert!(e.selection.prompting.is_none(), "a Subject is not picked");
    pick(e, 0);
    assert!(e.selection.prompting.is_some());
    // Leaving Masking ends it.
    e.view.set_tool(crate::app::develop::state::Tool::None);
    e.end_aiming_off_mask();
    assert!(e.selection.prompting.is_none());
}

/// A raster of the largest size holding 17 squares of 80 by 80 pixels,
/// apart from each other, `n` moving them, so each such raster and each of
/// its patches is another.
fn many_patches(n: usize) -> String {
    let side = mask_assets::MAX_SIDE as usize;
    let mut data = vec![0u8; side * side];
    for k in 0..17 {
        let (x0, y0) = (100 + n + (k % 6) * 600, 100 + (k / 6) * 600);
        for y in y0..y0 + 80 {
            data[y * side + x0..y * side + x0 + 80].fill(255);
        }
    }
    mask_assets::register(Bitmap {
        width: side as u32,
        height: side as u32,
        channels: 1,
        depth: 1,
        data,
    })
    .unwrap()
}

/// An Object of many patches at the largest raster size is split into no
/// more parts than half the free memory holds; the patches past them are
/// one part, so the union is still the whole. With no room for a part
/// beside the rest, the Object is one part by itself.
#[test]
fn splitting_a_large_object_keeps_to_the_memory_budget() {
    let id = many_patches(0);
    let source = BitmapSource {
        feature: FEATURE_OBJECT.into(),
        model: "test@0".into(),
        input: "split".into(),
    };
    let bytes =
        |parts: &[Part]| mask_assets::decoded_bytes(parts.iter().map(|p| p.raster.as_str()));
    for free in [
        mask_assets::EDIT_BYTES,
        mask_assets::EDIT_BYTES - (144 << 20),
    ] {
        let parts = split(&id, free);
        assert!(bytes(&parts) <= free / 2, "{} parts", parts.len());
        assert!(parts.len() > 1, "still split into parts");
        let union = union(&parts, &source).unwrap().0;
        assert_eq!(union.id, id, "the parts' union is the Object");
    }
    let raster = (mask_assets::MAX_SIDE as usize).pow(2);
    let parts = split(&id, 4 * raster - 1);
    assert_eq!(parts.len(), 1);
    assert_eq!(
        parts[0].raster, id,
        "the Object itself, taking nothing more"
    );
}

/// Picking an Object's parts again keeps what the edit, its History and the
/// picking hold within the masks' memory: a split takes only what the
/// others leave.
#[test]
fn picking_an_objects_parts_counts_what_the_edit_holds() {
    let mut f = fixture(0.31);
    let e = &mut f.editor;
    let side = mask_assets::MAX_SIDE;
    // Nine masks holding 144 MiB of rasters, then the Object.
    for n in 1..=10 {
        let mut made = generated_object(n as u8);
        (made.id, made.width, made.height) = (many_patches(n), side, side);
        let g = begin(e, tile(e, "Object", Target::NewMask));
        finish(e, g, Ok(made));
    }
    let masks = e.core.document.edit.recipe().masks.len();
    assert_eq!(masks, 10, "{}", e.core.messages.line());
    pick(e, masks - 1);
    let edit = &e.core.document.edit;
    let history = edit.history().saved(edit.recipe());
    let held = history.mask_asset_ids();
    let own = parts(e).own_rasters();
    let used = mask_assets::decoded_bytes(
        (edit.recipe().mask_asset_ids())
            .chain(held.iter().copied())
            .chain(own.iter().map(String::as_str)),
    );
    assert!(used <= mask_assets::EDIT_BYTES, "{} MiB", used >> 20);
    assert!(parts(e).parts.len() > 1, "the Object is still in parts");
}

/// While a selection runs, the parts of each Object picked before stay in
/// memory, set aside until it finishes: picking one Object after another
/// meanwhile still keeps what is held within the masks' memory.
#[test]
fn picking_objects_while_a_selection_runs_counts_the_parts_set_aside() {
    let mut f = fixture(0.32);
    let e = &mut f.editor;
    let side = mask_assets::MAX_SIDE;
    for n in 0..3 {
        let mut made = generated_object(n as u8);
        (made.id, made.width, made.height) = (many_patches(20 + n), side, side);
        let g = begin(e, tile(e, "Object", Target::NewMask));
        finish(e, g, Ok(made));
    }
    assert_eq!(e.core.document.edit.recipe().masks.len(), 3);
    // A selection that has not finished yet.
    begin(e, subject(e));
    for mask in [0, 1, 2] {
        pick(e, mask);
        assert!(e.selection.prompting.is_some(), "picking Object {mask}");
        let edit = &e.core.document.edit;
        let history = edit.history().saved(edit.recipe());
        let saved = history.mask_asset_ids();
        let own = parts(e).own_rasters();
        let used = mask_assets::decoded_bytes(
            (edit.recipe().mask_asset_ids())
                .chain(saved.iter().copied())
                .chain(own.iter().map(String::as_str))
                .chain(e.selection.deferred.iter().map(String::as_str)),
        );
        assert!(
            used <= mask_assets::EDIT_BYTES,
            "Object {mask}: {} MiB",
            used >> 20
        );
    }
}

/// Selecting an Object made earlier picks its patches as parts: cows apart
/// in a field are each a part, with the box around it. Specks too
/// small to be a part stay until a click replaces every part.
#[test]
fn selecting_an_object_picks_its_patches_as_parts() {
    let mut f = fixture(0.23);
    let e = &mut f.editor;
    // Two cows on a 200 by 100 raster, and a speck smaller than a part.
    let (w, h) = (200usize, 100usize);
    let mut data = vec![0u8; w * h];
    for (x0, x1) in [(20, 60), (120, 180)] {
        for y in 40..80 {
            for x in x0..x1 {
                data[y * w + x] = 255;
            }
        }
    }
    data[4 * w + 100] = 255;
    let id = mask_assets::register(Bitmap {
        width: w as u32,
        height: h as u32,
        channels: 1,
        depth: 1,
        data: data.clone(),
    })
    .unwrap();
    let mut made = generated_object(175);
    (made.id, made.width, made.height) = (id.clone(), w as u32, h as u32);
    let g = begin(e, tile(e, "Object", Target::NewMask));
    finish(e, g, Ok(made));
    pick(e, 0);
    let p = parts(e);
    assert_eq!(p.parts.len(), 3, "two cows and the speck");
    let union = union(&p.parts, &raster(e, 0, 0).source.unwrap()).unwrap();
    assert_eq!(union.0.id, id, "the parts make the raster");
    // A plain click replaces every part, the speck too.
    e.prompt_click([0.2, 0.5], true);
    object_click(e, 0);
    answered(e);
    assert_eq!(parts(e).parts.len(), 1);
    assert!(!selects(e, 0, 0, [0.5025, 0.045]));
}

/// Nothing found, the drawer offers to select it as an Object instead; for
/// Background, the Object is inverted as the Background would have been.
#[test]
fn a_background_that_found_nothing_is_picked_as_an_inverted_object() {
    // An all-black photo: the stand-in finds no subject in it.
    let mut f = fixture(0.);
    let e = &mut f.editor;
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    e.request_selection(background(e));
    answered(e);
    assert_eq!(
        e.selection.failure.as_ref().map(|f| &f.failure),
        Some(&Failure::NoSubject)
    );
    assert_eq!(e.core.messages.line(), "No person or animal found");
    assert_eq!(asked(e)[0], ("subject".to_string(), None));
    // Both the 2×2 tiles and the failure card underneath have a "Select Object"
    // button; click the one in the failure card (the lower one).
    let tree = masking_panel_tree(e, vec![]);
    let card_button = tree
        .nodes
        .iter()
        .map(|(_, n)| n)
        .filter(|n| n.label() == Some("Select Object"))
        .max_by(|a, b| a.bounds().unwrap().y0.total_cmp(&b.bounds().unwrap().y0))
        .expect("Select Object button on failure card");
    let at = crate::app::testing::centre(card_button);
    for events in crate::app::testing::press_and_release(at) {
        masking_panel_tree(e, events);
    }
    let p = e.selection.prompting.as_ref().expect("waiting for a part");
    assert_eq!(p.request.generator.generator, rawmakase_ai_masks::OBJECT);
    assert!(p.request.generator.invert);
    assert_eq!(p.request.target, Target::NewMask);
    assert!(e.selection.failure.is_none());
    // A box, which the stand-in fills whatever the photo.
    e.prompt_box([0.1, 0.1], [0.6, 0.6]);
    assert_eq!(object_click(e, 1), (vec![], Some([0.1, 0.1, 0.6, 0.6])));
    answered(e);
    let c = &e.core.document.edit.recipe().masks[0].components[0];
    assert!(c.invert, "{}", e.core.messages.line());
    let MaskShape::Bitmap(b) = &c.shape else {
        panic!()
    };
    assert_eq!(feature_of(b, c.invert), Feature::Object);
    // Another part keeps the inversion.
    e.add_part_box([0.7, 0.7], [0.9, 0.9]);
    object_click(e, 2);
    answered(e);
    let m = &e.core.document.edit.recipe().masks;
    assert_eq!((m.len(), m[0].components.len()), (1, 1));
    assert!(m[0].components[0].invert);
}

/// As [`three_masks`], `true` making an Object's raster.
fn object_masks(e: &mut Editor, kinds: [bool; 2]) {
    three_masks(e, [false, false]);
    for (m, object) in kinds.into_iter().enumerate() {
        if object {
            let g = begin(e, tile(e, "Object", Target::NewMask));
            finish(e, g, Ok(generated_object(60 + m as u8)));
            e.change_edit(None, |r| {
                let made = r.masks.pop().unwrap();
                r.masks[m + 1].components = made.components;
            });
        }
    }
    e.select_mask(None, None);
    e.core.messages.clear_line();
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
    e.core.messages.clear_line();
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
    let before = e.core.document.edit.recipe().masks.clone();
    e.prompt_click([0.5, 0.5], true);
    settle(e);
    let masks = &e.core.document.edit.recipe().masks;
    assert_eq!(masks[0].components.len(), 2, "{}", e.core.messages.line());
    assert_eq!(masks[1], before[1], "C is left as it was");
    assert!(e.selection.prompting.is_some(), "still aiming");
}

/// Picking parts names its mask by identity too: once a mask before it is
/// deleted, a box replaces its parts where it is now, and nothing of C,
/// which sits where it was.
#[test]
fn picking_a_mask_that_moved_picks_it_where_it_is() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    object_masks(e, [true, true]);
    pick(e, 1);
    assert!(e.selection.prompting.is_some());
    e.change_edit(None, |r| {
        r.masks.remove(0);
    });
    let before = e.core.document.edit.recipe().masks.clone();
    e.prompt_box([0.2, 0.2], [0.7, 0.7]);
    settle(e);
    let masks = &e.core.document.edit.recipe().masks;
    assert_ne!(masks[0], before[0], "B: {}", e.core.messages.line());
    assert_eq!(masks[1], before[1], "C is left as it was");
}

/// A part whose click failed shows the card; its Try again, once a mask
/// before it is deleted, picks that mask's part where it is now and replaces
/// no gradient of C, which sits where it was.
#[test]
fn trying_a_part_again_after_the_masks_moved_picks_its_own_mask() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    object_masks(e, [true, false]);
    pick(e, 1);
    e.prompt_click([0.5, 0.5], true);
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
    let before = e.core.document.edit.recipe().masks.clone();
    e.retry_failed_selection();
    assert!(e.selection.pending.is_some(), "{}", e.core.messages.line());
    settle(e);
    let masks = &e.core.document.edit.recipe().masks;
    assert_ne!(masks[0], before[0], "B picked again");
    assert_eq!(masks[1], before[1], "C is left as it was");
}

/// A selection made from a mask's menu while picking another's parts is not
/// the picking's: it joins C, and selecting what it made ends the picking
/// of B, whose parts are left as they were.
#[test]
fn aiming_does_not_take_up_a_result_from_a_masks_menu() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    object_masks(e, [true, true]);
    pick(e, 1);
    let b = e.core.document.edit.recipe().masks[1].clone();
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
    let masks = &e.core.document.edit.recipe().masks;
    assert_eq!(masks[2].components.len(), 2, "{}", e.core.messages.line());
    assert_eq!(masks[1], b, "B is left as it was");
    assert_eq!(parts(e).mask, Some(id(e, 1)));
    e.end_aiming_off_mask();
    assert!(e.selection.prompting.is_none(), "C's Sky is selected");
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
        // A box while picking B's parts.
        let mut f = fixture(0.22);
        let e = &mut f.editor;
        object_masks(e, [true, true]);
        pick(e, 1);
        e.change_edit(None, |r| edit(&mut r.masks[1]));
        e.prompt_box([0.2, 0.2], [0.7, 0.7]);
        assert_eq!(
            e.selection.running().map(|r| r.target),
            Some(Target::Regenerate {
                mask: id(e, 1),
                component: 0
            }),
            "{what}: {}",
            e.core.messages.line()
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
            e.core.messages.line()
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
    assert!(e.selection.pending.is_some(), "{}", e.core.messages.line());
    answered(e);
    assert_eq!(e.core.document.edit.recipe().masks[1].components.len(), 2);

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
        e.core.messages.line()
    );
    answered(e);
    assert_eq!(e.core.document.edit.recipe().masks[1].components.len(), 2);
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
    let regenerate = tile(e, "Subject", regenerate_first(e));
    // In flight.
    let g = begin(e, regenerate.clone());
    e.change_edit(None, |r| {
        r.masks[0].components.remove(0);
    });
    let before = e.core.document.edit.recipe().masks.clone();
    finish(e, g, Ok(generated(71)));
    assert_eq!(
        e.core.document.edit.recipe().masks,
        before,
        "the Background"
    );
    assert_eq!(
        e.core.messages.line(),
        "The masks changed while selecting; nothing was added"
    );
    // Kept on a card.
    assert!(e.core.document.edit.undo());
    let g = begin(e, regenerate);
    finish(e, g, Err(Failure::NoSubject));
    e.change_edit(None, |r| {
        r.masks[0].components.remove(0);
    });
    e.retry_failed_selection();
    assert!(e.selection.pending.is_none());
    assert_eq!(e.core.document.edit.recipe().masks, before);
    assert_eq!(
        e.core.messages.line(),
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
    let gradient = e.core.document.edit.recipe().masks[0].clone();
    let g = begin(e, subject(e));
    e.change_edit(None, |r| {
        r.masks
            .resize(crate::model::masks::MAX_GROUPS, gradient.clone())
    });
    let before = e.core.document.edit.recipe().masks.clone();
    let result = generated(80);
    let raster = result.id.clone();
    finish(e, g, Ok(result));
    assert_eq!(e.core.document.edit.recipe().masks, before);
    assert_eq!(e.core.messages.line(), "A photo holds up to 16 masks");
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
    let before = e.core.document.edit.recipe().masks.clone();
    finish(e, g, Ok(generated(81)));
    assert_eq!(e.core.document.edit.recipe().masks, before);
    assert_eq!(e.core.messages.line(), "A mask holds up to 32 components");
}

/// A result in flight for B, a component to add or a raster to make again,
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
            assert!(e.core.document.edit.undo());
        }),
    ];
    for (what, move_b) in moves {
        for regenerate in [false, true] {
            let mut f = fixture(0.39);
            let e = &mut f.editor;
            three_masks(e, [true, false]);
            let target = if regenerate {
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
            let b = e.core.document.edit.recipe().masks[1].clone();
            let g = begin(e, tile(e, "Subject", target));
            move_b(e);
            let at = e.core.document.edit.mask_index(b.id.unwrap()).expect("B");
            let c = e.core.document.edit.recipe().masks[at + 1].clone();
            finish(e, g, Ok(generated(90)));
            let masks = &e.core.document.edit.recipe().masks;
            assert_ne!(masks[at], b, "{what}, regenerate {regenerate}: B changed");
            let components = if regenerate { 1 } else { 2 };
            assert_eq!(masks[at].components.len(), components, "{what}");
            assert_eq!(
                masks[at + 1],
                c,
                "{what}, regenerate {regenerate}: C as it was"
            );
        }
    }
}

/// Only a raster is made again: a request naming a gradient is refused before
/// it runs.
#[test]
fn regenerating_a_gradient_is_refused() {
    let mut f = fixture(0.22);
    let e = &mut f.editor;
    three_masks(e, [false, false]);
    let before = e.core.document.edit.recipe().masks.clone();
    e.request_selection(tile(e, "Subject", regenerate_first(e)));
    settle(e);
    assert_eq!(e.core.document.edit.recipe().masks, before);
    assert_eq!(
        e.core.messages.line(),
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
    let guard = Guard::of(&e.core.document.edit, Target::NewMask);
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
    assert!(e.core.document.edit.recipe().masks.is_empty());
    draw_masking_panel(e);
    // Download: the selection goes on once they are in.
    e.setup_generator(&request.generator);
    pump(e, "the mask after the download", |e| {
        e.core.document.edit.recipe().masks.len() == 1 && settled(e)
    });
    assert_eq!(e.selection.prompt, None);
    assert!(
        e.core.messages.line().contains("selected"),
        "{}",
        e.core.messages.line()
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
        e.core.document.edit.recipe().masks.len(),
        1,
        "{}",
        e.core.messages.line()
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
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 2);
    // An Object joins it from the analysis the worker kept.
    aim(
        e,
        tile(
            e,
            "Object",
            Target::Component {
                mask: id(e, 0),
                op: MaskOp::Add,
            },
        ),
    );
    e.prompt_click([0.7, 0.5], true);
    answered(e);
    let calls = calls.lock().unwrap().clone();
    assert_eq!((calls.analyses, calls.skies, calls.segments), (1, 1, 1));
    assert_eq!(e.core.document.edit.recipe().masks[0].components.len(), 3);
    // A cancelled request applies nothing, and the drawer moves on.
    e.selection.end_prompting();
    let before = e.core.document.edit.recipe().clone();
    e.request_selection(background(e));
    e.cancel_selection();
    assert_eq!(e.core.messages.line(), "Selection cancelled");
    pump(e, "the cancel to reach the program", |e| {
        e.core.extensions.mask_ledger(ID).unwrap().in_use() == 0
    });
    assert_eq!(*e.core.document.edit.recipe(), before);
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
    assert_eq!(e.core.document.edit.recipe().masks.len(), 0);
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
    assert_eq!(e.core.document.edit.recipe().masks.len(), 2);
    assert!(e.flush());
    let (subject_raster, sky_raster) = (raster(e, 0, 0), raster(e, 1, 0));
    let render = |e: &Editor, recipe: &Recipe| {
        let image = e.core.document.full().cloned().unwrap();
        crate::develop::render(&image, &recipe.checked().unwrap(), 400, Cancel::NEVER).unwrap()
    };
    let mut lit = e.core.document.edit.recipe().clone();
    lit.masks[0].adjust.exposure = 2.;
    lit.masks[1].adjust.exposure = -2.;
    let base = render(e, &Recipe::default());
    let shown = render(e, &lit);
    assert_ne!(base.pixels, shown.pixels);
    let check = |e: &mut Editor, why: &str| {
        assert_eq!(render(e, &lit).pixels, shown.pixels, "{why}");
        assert_eq!(e.raster_source_text(&subject_raster), None);
        assert_eq!(e.raster_source_text(&sky_raster), None);
        assert_eq!(e.raster_generator(&subject_raster, false), Err(why.into()));
        assert_eq!(e.raster_generator(&sky_raster, false), Err(why.into()));
        pick(e, 0);
        assert!(e.selection.prompting.is_none());
        let mask = e.core.document.edit.mask_id(0).expect("the mask");
        e.view.masking.select_after_selection(mask, 0, &e.context);
        draw_masking_panel(e);
    };
    e.set_extension_enabled(ID, false);
    assert!(e.core.extensions.mask_tiles().is_empty());
    check(e, "AI Masks is disabled");
    // Its program missing beside the app: the tiles say why.
    e.core.extensions = Host::with_search_dirs_for_tests(&f.data.join("other"), Vec::new());
    let missing = format!(
        "{} is not installed beside RAWmakase",
        rawmakase_extensions::bundled::program_name("rawmakase-ai-masks")
    );
    let tiles = e.core.extensions.mask_tiles();
    assert_eq!(tiles.len(), 4);
    assert!(
        tiles
            .iter()
            .all(|(_, why)| why.as_deref() == Some(&*missing))
    );
    check(e, &missing);
    // No extensions at all.
    e.core.extensions = Host::inert();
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
    e.core.extensions = Host::with_search_dirs_for_tests(&f.data, vec![target]);
    let mut aimed = sky(e);
    aimed.generator.prompt = true;
    aim(e, aimed);
    e.prompt_click([0.5, 0.5], true);
    answered(e);
    let failure = e.selection.failure.clone().expect("an answer").failure;
    assert_eq!(failure, Failure::Failed("sky takes no such input".into()));
    pump(e, "the request's buffers to be let go of", |e| {
        e.core.extensions.mask_ledger(ID).unwrap().in_use() == 0
    });
    assert!(e.core.document.edit.recipe().masks.is_empty());
    e.core
        .extensions
        .stop(Instant::now() + Duration::from_secs(2));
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
    e.core.extensions =
        Host::with_bundled_for_tests(&f.data, ID, launch, rawmakase_extensions::session::QUEUE);
    e.core.document.set_image(image.clone());
    aim(e, subject(e));
    e.prompt_click([0.5, 0.62], true);
    let until = Instant::now() + Duration::from_secs(120);
    let ctx = e.context.clone();
    while !settled(e) {
        e.events(&ctx);
        e.extensions_frame(&ctx);
        assert!(
            Instant::now() < until,
            "no result: {}",
            e.core.messages.line()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        e.core.document.edit.recipe().masks.len(),
        1,
        "{}",
        e.core.messages.line()
    );
    // The mask selects part of the photo: lift it and compare the two regions.
    let mut recipe = e.core.document.edit.recipe().clone();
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

/// No control of the Masking drawer reaches past its column, at the narrowest
/// the adjustments column goes and at the usual width, whatever a selection
/// has to say: a failed or running one's row wraps instead. Ported from #1512.
#[test]
fn the_masking_drawer_fits_its_column() {
    type Situate = fn(&mut Editor);
    let masked: Situate = |_| {};
    let failed: Situate = |e| {
        e.selection.failure = Some(Failed {
            request: subject(e),
            failure: Failure::NoSubject,
            guard: Guard::of(&e.core.document.edit, Target::NewMask),
            input: None,
            aimed: false,
            join: None,
            viewport: None,
            candidate: None,
            edge: None,
        });
    };
    let running: Situate = |e| {
        begin(e, subject(e));
    };
    let aiming: Situate = |e| {
        let request = tile(e, "Object", Target::NewMask);
        e.begin_aiming(request);
    };
    let picking: Situate = |e| {
        let g = begin(e, tile(e, "Object", Target::NewMask));
        finish(e, g, Ok(generated_object(32)));
        pick(e, 1);
    };
    let setup: Situate = |e| {
        e.selection.prompt = Some(Prompt::Setup {
            request: subject(e),
            setup: NeedsSetup {
                what: "the very detailed foreground and people model".into(),
                bytes: 176_000_000,
            },
            guard: Guard::of(&e.core.document.edit, Target::NewMask),
            then: Resume::Select,
        });
    };
    for column in [crate::app::shell::workspace::ADJUSTMENTS_MIN, 360.] {
        for (what, situate, extra) in [
            ("masks", masked, "Intersect"),
            ("a failed selection", failed, "Dismiss"),
            ("a running selection", running, "Cancel"),
            ("waiting", aiming, "Select Object"),
            (
                "picking",
                picking,
                "Click or drag a box to reselect. Shift adds a part; Alt deselects.",
            ),
            ("a setup", setup, "Not now"),
        ] {
            let mut f = fixture(0.31);
            let e = &mut f.editor;
            let g = begin(e, sky(e));
            finish(e, g, Ok(generated(31)));
            e.change_edit(None, |r| {
                r.masks[0]
                    .components
                    .push(crate::model::masks::MaskComponent {
                        op: crate::model::masks::MaskOp::Intersect,
                        ..crate::model::masks::MaskComponent::new(
                            crate::model::masks::MaskShape::Linear {
                                from: [0.5, 0.05],
                                to: [0.5, 0.55],
                            },
                        )
                    });
            });
            e.select_mask(Some(0), Some(0));
            situate(e);
            masking_panel_tree_at(e, column, vec![]);
            let tree = masking_panel_tree_at(e, column, vec![]);
            assert!(
                crate::app::testing::labelled(&tree, extra).is_some(),
                "{what} at {column}: no {extra}"
            );
            for (_, node) in &tree.nodes {
                let (Some(label), Some(b)) = (node.label(), node.bounds()) else {
                    continue;
                };
                assert!(
                    b.x1 as f32 <= column + 0.5,
                    "{what} at {column}: {label} ends at {}",
                    b.x1
                );
            }
        }
    }
}

/// A row's right-click menu stays open when a selection ends and its card
/// above the rows goes. Ported from #1512.
#[test]
fn a_rows_menu_stays_open_as_a_selection_ends() {
    use egui_kittest::kittest::Queryable;
    for (row, item) in [("Sky", "Duplicate"), ("− Brush", "Remove Brush")] {
        let mut f = fixture(0.49);
        let e = &mut f.editor;
        let g = begin(e, sky(e));
        finish(e, g, Ok(generated(49)));
        e.change_edit(None, |r| {
            r.masks[0]
                .components
                .push(crate::model::masks::MaskComponent {
                    op: crate::model::masks::MaskOp::Subtract,
                    ..crate::model::masks::MaskComponent::new(
                        crate::model::masks::MaskShape::Brush {
                            strokes: Vec::new(),
                        },
                    )
                });
        });
        e.view.set_tool(crate::app::develop::state::Tool::Mask);
        e.select_mask(Some(0), Some(0));
        let request = subject(e);
        begin(e, request);
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(360., 1400.))
            .with_step_dt(0.05)
            .build_ui_state(
                |ui, f: &mut Fixture| {
                    f.editor.tool_drawer(ui);
                    f.editor.reconcile_view();
                },
                f,
            );
        h.run_steps(4);
        assert!(h.query_by_label("Cancel").is_some(), "a selection runs");
        h.get_by_label(row).click_secondary();
        h.run_steps(4);
        h.get_by_label(item);
        h.state_mut().editor.cancel_selection();
        h.run_steps(4);
        assert!(h.query_by_label("Cancel").is_none(), "the selection ended");
        assert!(h.query_by_label(item).is_some(), "{row}");
    }
}

/// An active AI selection status card (such as the setup prompt) counts toward
/// the pinned layout budget so a moderately tall drawer unpins instead of
/// squeezing the adjustment sliders into a narrow slit.
#[test]
fn status_card_unpins_drawer_instead_of_squeezing_adjustments() {
    use crate::model::masks::{MaskComponent, MaskGroup, MaskShape};
    use egui_kittest::kittest::Queryable;

    let mut f = fixture(0.42);
    let e = &mut f.editor;
    e.core.document.edit.setup_mut().masks = vec![MaskGroup {
        name: "Midtones".into(),
        components: vec![MaskComponent::new(MaskShape::LuminanceRange {
            low: 0.5,
            high: 1.,
            falloff: [0.15, 0.],
        })],
        ..Default::default()
    }];
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    e.select_mask(Some(0), Some(0));
    let req = subject(e);
    e.selection.prompt = Some(Prompt::Setup {
        request: req,
        setup: NeedsSetup {
            what: "the Subject selection model".into(),
            bytes: 271_000_000,
        },
        guard: Guard::of(&e.core.document.edit, Target::NewMask),
        then: Resume::Select,
    });
    // 620 pt tall: Luminance Range alone pins (needs ~529 pt), but with a tall
    // setup card above the list there isn't enough room for both pinned list
    // and the adjustments pane.
    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(320., 620.))
        .with_step_dt(0.05)
        .build_ui_state(
            |ui, f: &mut Fixture| {
                f.editor.mask_panel(ui);
                f.editor.reconcile_view();
            },
            f,
        );
    h.run_steps(4);
    let midtones_before = h.get_by_label("Midtones").rect();
    h.hover_at(egui::Pos2::new(160., 300.));
    h.run_steps(2);
    h.input_mut().events.push(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::Vec2::new(0., -200.),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(4);
    let midtones_after = h.get_by_label("Midtones").rect();
    assert!(
        midtones_after.top() < midtones_before.top() - 80.,
        "setup card should unpin the drawer so mask list and adjustments scroll together (before={midtones_before:?}, after={midtones_after:?})"
    );
}

/// Holding Alt while picking an Object mask temporarily highlights Deselect
/// and shows the deselect hint without mutating the stored mode.
#[test]
fn holding_alt_highlights_deselect_without_changing_the_stored_mode() {
    use egui_kittest::kittest::Queryable;
    let mut f = fixture(0.51);
    let e = &mut f.editor;
    let object = tile(e, "Object", Target::NewMask);
    aim(e, object);
    e.prompt_click([0.4, 0.4], true);
    answered(e);
    assert!(!e.selection.deselect);

    let mut h = egui_kittest::Harness::builder()
        .with_size(egui::vec2(360., 900.))
        .with_step_dt(0.05)
        .build_ui_state(
            |ui, f: &mut Fixture| {
                f.editor.mask_panel(ui);
            },
            f,
        );
    h.run_steps(2);
    assert!(
        h.query_by_label("Click or drag a box to reselect. Shift adds a part; Alt deselects.")
            .is_some()
    );

    h.ctx.input_mut(|i| i.modifiers.alt = true);
    h.run_steps(2);
    assert!(
        h.query_by_label("Click or drag a box over an area to remove it.")
            .is_some(),
        "holding Alt shows the Deselect hint"
    );
    assert!(
        !h.state().editor.selection.deselect,
        "holding Alt must not flip the stored deselect mode"
    );

    h.ctx.input_mut(|i| i.modifiers.alt = false);
    h.run_steps(2);
    assert!(
        h.query_by_label("Click or drag a box to reselect. Shift adds a part; Alt deselects.")
            .is_some(),
        "releasing Alt restores the Select hint"
    );
}

/// Selecting an Object part's candidate scope re-runs the same prompt with the
/// requested candidate index, preserves the popup's anchor bounds, ignores
/// re-selecting the active index, and clears once Undo replaces the raster.
#[test]
fn stepping_object_candidate_re_asks_with_requested_scope_and_hides_after_undo() {
    let mut f = fixture(0.51);
    let e = &mut f.editor;
    let object = tile(e, "Object", Target::NewMask);
    aim(e, object);
    e.prompt_click([0.4, 0.4], true);
    let g = e.selection.pending.as_ref().unwrap().call.generation;
    let mut first = generated_object(10);
    first.candidate = Some(1);
    first.candidates = Some(3);
    finish(e, g, Ok(first));
    let (cand, total, initial_bounds) = e.active_candidates().expect("active candidates");
    assert_eq!((cand, total), (1, 3));

    // Selecting candidate 0 re-asks for 0 and preserves the initial anchor bounds. The
    // mask's White Balance selector gives way to it.
    let mask = id(e, 0);
    e.take_mask_eyedropper(Some(
        crate::app::develop::tools::mask_tool::MaskEyedropper::WhiteBalance(mask),
    ));
    e.select_candidate(0);
    assert_eq!(e.light_pick_mask(), None);
    let pending = e.selection.pending.as_ref().expect("selecting starts job");
    assert_eq!(pending.candidate, Some(0));
    assert_eq!(pending.anchor_bounds, Some(initial_bounds));
    let g = pending.call.generation;
    let mut tighter = generated_object(20);
    tighter.candidate = Some(0);
    tighter.candidates = Some(3);
    finish(e, g, Ok(tighter));
    assert_eq!(e.active_candidates(), Some((0, 3, initial_bounds)));

    // Re-selecting the active candidate (0) is a no-op.
    e.select_candidate(0);
    assert!(e.selection.pending.is_none());

    // Undo replaces the raster, so the stale scope popup disappears.
    e.undo();
    assert_eq!(e.active_candidates(), None);
}

/// Deselecting an attached part (like a sleeve on a shirt) whose outer edge is
/// a few pixels tighter than the original selection strips the thin connected
/// rim along the deleted sleeve without eroding the torso seam or thin details
/// elsewhere on the mask.
#[test]
fn take_out_strips_attached_outer_fringe_without_eating_torso_or_distant_details() {
    let (w, h) = (640usize, 640usize);
    let mut data = vec![0u8; w * h];
    let mut removed = vec![0u8; w * h];
    // Torso [100..260, 100..400] + attached sleeve [260..360, 100..400].
    for y in 100..400 {
        for x in 100..360 {
            data[y * w + x] = 255;
        }
    }
    // Thin 4px detail on the far left of the torso [60..100, 100..104], away from the sleeve.
    for y in 100..104 {
        for x in 60..100 {
            data[y * w + x] = 255;
        }
    }
    // Removed sleeve is 5 px tighter on the outer right and bottom edges with a
    // soft 2px anti-aliased ramp, leaving a connected fringe along the sleeve.
    for y in 100..395 {
        for x in 260..355 {
            let edge = (354 - x).min(394 - y);
            removed[y * w + x] = match edge {
                0 => 180,
                1 => 235,
                _ => 255,
            };
        }
    }

    take_out(&mut data, &removed, w, h);

    // Outer sleeve rim and soft-edge residue are gone.
    assert_eq!(
        data[250 * w + 354],
        0,
        "soft ramp residue should be stripped"
    );
    assert_eq!(
        data[250 * w + 358],
        0,
        "outer sleeve rim should be stripped"
    );
    assert_eq!(data[398 * w + 310], 0, "bottom cuff rim should be stripped");
    // Torso and its seam right beside the removed sleeve stay intact.
    assert_eq!(data[250 * w + 180], 255, "torso interior stays selected");
    assert_eq!(data[250 * w + 259], 255, "torso seam stays crisp");
    // Thin detail away from the removed sleeve stays intact.
    assert_eq!(
        data[102 * w + 80],
        255,
        "distant thin detail stays selected"
    );
}

/// When a fresh Alt-click's default scope removes the entire mask (e.g.
/// Alt-clicking a sleeve picks the whole shirt), Object picking automatically
/// retries the next tighter candidate instead of failing immediately.
#[test]
fn deselect_that_empties_mask_auto_tightens_to_smaller_candidate() {
    let mut f = fixture(0.51);
    let e = &mut f.editor;
    let object = tile(e, "Object", Target::NewMask);
    aim(e, object);

    // Select a full 4x3 solid mask.
    e.prompt_click([0.5, 0.5], true);
    let g = e.selection.pending.as_ref().unwrap().call.generation;
    let solid = mask_assets::register(crate::storage::bitmaps::Bitmap {
        width: 4,
        height: 3,
        channels: 1,
        depth: 1,
        data: vec![255; 12],
    })
    .unwrap();
    finish(
        e,
        g,
        Ok(Generated {
            id: solid.clone(),
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "shirt".into(),
            },
            candidate: Some(1),
            candidates: Some(2),
        }),
    );

    // Alt-click: default candidate 1 also returns the full solid mask, which
    // would leave nothing selected -> should auto-retry candidate 0.
    e.prompt_click([0.8, 0.5], false);
    let g = e.selection.pending.as_ref().unwrap().call.generation;
    finish(
        e,
        g,
        Ok(Generated {
            id: solid,
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "whole-shirt".into(),
            },
            candidate: Some(1),
            candidates: Some(2),
        }),
    );

    let retry = e
        .selection
        .pending
        .as_ref()
        .expect("should auto-retry tighter candidate");
    assert_eq!(retry.candidate, Some(0));
    let g = retry.call.generation;
    // Candidate 0 removes only half the mask.
    let half = mask_assets::register(crate::storage::bitmaps::Bitmap {
        width: 4,
        height: 3,
        channels: 1,
        depth: 1,
        data: vec![0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255],
    })
    .unwrap();
    finish(
        e,
        g,
        Ok(Generated {
            id: half,
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "sleeve".into(),
            },
            candidate: Some(0),
            candidates: Some(2),
        }),
    );
    assert_eq!(e.active_candidates().map(|(c, n, _)| (c, n)), Some((0, 2)));

    // Explicitly selecting candidate 1 (which empties the mask) is allowed
    // without error and keeps the popup active so the user can switch back.
    e.select_candidate(1);
    let g = e.selection.pending.as_ref().unwrap().call.generation;
    finish(
        e,
        g,
        Ok(Generated {
            id: mask_assets::register(crate::storage::bitmaps::Bitmap {
                width: 4,
                height: 3,
                channels: 1,
                depth: 1,
                data: vec![255; 12],
            })
            .unwrap(),
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "whole-shirt".into(),
            },
            candidate: Some(1),
            candidates: Some(2),
        }),
    );
    assert!(e.selection.pending.is_none());
    assert_eq!(e.active_candidates().map(|(c, n, _)| (c, n)), Some((1, 2)));
}

#[test]
fn refine_last_pick_reruns_with_edge_and_next_pick_resets_defaults() {
    use rawmakase_extensions::protocol::method::{MaskEdge, MaskEdgeMode};
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    e.begin_aiming(tile(e, "Object", Target::NewMask));
    e.prompt_click([0.4, 0.4], true);
    let g = e.selection.pending.as_ref().unwrap().call.generation;
    finish(
        e,
        g,
        Ok(Generated {
            id: generated(200).id,
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "first".into(),
            },
            candidate: None,
            candidates: Some(1),
        }),
    );
    // Even a single-candidate pick gets LastPick so Refine Edge is available.
    let initial_bounds = {
        let pick = e
            .active_pick_mut()
            .expect("single-candidate pick is active");
        assert_eq!(pick.edge, MaskEdge::default());
        assert!(!pick.edge_open);
        pick.edge_open = true;
        pick.bounds
    };

    let custom = MaskEdge {
        mode: MaskEdgeMode::Crisp,
        shift: 0.25,
        feather: 0.4,
    };
    e.refine_last_pick(custom);
    let pending = e.selection.pending.as_ref().expect("refine started");
    assert_eq!(pending.edge, Some(custom));
    assert!(pending.edge_open);
    assert_eq!(pending.anchor_bounds, Some(initial_bounds));
    let g = pending.call.generation;
    finish(
        e,
        g,
        Ok(Generated {
            id: generated(180).id,
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "refined".into(),
            },
            candidate: None,
            candidates: Some(1),
        }),
    );
    {
        let pick = e.active_pick_mut().expect("refined pick stays active");
        assert_eq!(pick.edge, custom);
        assert_eq!(pick.applied_edge, custom);
        assert!(pick.edge_open);
        assert_eq!(pick.bounds, initial_bounds);
    }

    // A new click starts fresh with default edge settings and closed popover.
    e.prompt_click([0.7, 0.7], true);
    let pending = e.selection.pending.as_ref().expect("new pick started");
    assert_eq!(pending.edge, None);
    assert!(!pending.edge_open);
    assert!(!e.selection.is_refining_pick());
}

/// A Refine Edge that failed, or was cancelled, stays stopped: the frames
/// after it ask for nothing until the user changes a control again.
#[test]
fn a_failed_or_cancelled_refinement_is_not_asked_for_again_by_itself() {
    use rawmakase_extensions::protocol::method::MaskEdge;
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    e.begin_aiming(tile(e, "Object", Target::NewMask));
    e.prompt_click([0.4, 0.4], true);
    let g = e.selection.pending.as_ref().unwrap().call.generation;
    finish(e, g, Ok(generated_object(201)));
    // Develop shows the photo, with the popup over it.
    let ctx = egui::Context::default();
    e.core.module = crate::app::Module::Develop;
    e.preview.texture = Some(
        ctx.load_texture(
            "photo",
            egui::ColorImage::filled([8, 6], egui::Color32::GRAY),
            egui::TextureOptions::LINEAR,
        )
        .into(),
    );
    let frame = |e: &mut Editor| {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800., 600.),
                )),
                ..Default::default()
            },
            |ui| e.reference_and_viewport_ui(ui),
        );
        output.textures_delta.clear();
    };
    for cancel in [false, true] {
        // Feather dragged in the open popover, and let go.
        let feather = MaskEdge {
            feather: if cancel { 0.6 } else { 0.3 },
            ..MaskEdge::default()
        };
        {
            let pick = e.active_pick_mut().expect("the pick");
            pick.edge_open = true;
            pick.edge = feather;
        }
        frame(e);
        let g = e
            .selection
            .pending
            .as_ref()
            .expect("refining")
            .call
            .generation;
        if cancel {
            e.selection.cancel();
        } else {
            finish(e, g, Err(Failure::Failed("no".into())));
        }
        for _ in 0..3 {
            frame(e);
        }
        assert!(
            e.selection.pending.is_none(),
            "asked again by itself (cancelled: {cancel})"
        );
        if !cancel {
            assert!(e.selection.failure.is_some(), "the failure stays shown");
        }
        e.selection.failure = None;
    }
}

#[test]
fn in_flight_edge_edits_are_preserved_when_previous_refinement_lands() {
    use rawmakase_extensions::protocol::method::{MaskEdge, MaskEdgeMode};
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    e.begin_aiming(tile(e, "Object", Target::NewMask));
    e.prompt_click([0.4, 0.4], true);
    let g = e.selection.pending.as_ref().unwrap().call.generation;
    finish(
        e,
        g,
        Ok(Generated {
            id: generated(200).id,
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "first".into(),
            },
            candidate: None,
            candidates: Some(1),
        }),
    );

    let first_edge = MaskEdge {
        mode: MaskEdgeMode::Soft,
        shift: 0.0,
        feather: 0.2,
    };
    e.refine_last_pick(first_edge);
    assert!(e.selection.is_refining_pick());
    let g = e.selection.pending.as_ref().unwrap().call.generation;

    // While `first_edge` is still running, the user drags Feather further.
    let newer_edge = MaskEdge {
        mode: MaskEdgeMode::Soft,
        shift: 0.0,
        feather: 0.6,
    };
    {
        let pick = e
            .active_pick_mut()
            .expect("pick stays active while refining");
        pick.edge = newer_edge;
        pick.edge_open = true;
    }

    finish(
        e,
        g,
        Ok(Generated {
            id: generated(180).id,
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "refined-1".into(),
            },
            candidate: None,
            candidates: Some(1),
        }),
    );
    let pick = e
        .active_pick_mut()
        .expect("pick stays active after landing");
    assert_eq!(pick.applied_edge, first_edge);
    assert_eq!(pick.edge, newer_edge);
    assert!(pick.edge_open);
}

#[test]
fn deleting_or_inverting_selected_object_does_not_leave_prompting_waiting() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    e.begin_aiming(tile(e, "Object", Target::NewMask));
    e.prompt_click([0.4, 0.4], true);
    let g = e.selection.pending.as_ref().unwrap().call.generation;
    finish(
        e,
        g,
        Ok(Generated {
            id: generated(200).id,
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "obj-0".into(),
            },
            candidate: None,
            candidates: None,
        }),
    );
    e.follow_selected_object();
    assert!(e.selection.prompting.is_some());
    assert!(!e.selection.waits_for_a_part());

    // Inverting the selected Object component should re-attach prompting with
    // the new invert flag instead of leaving it stuck waiting for a first part.
    e.change_edit(None, |r| {
        r.masks[0].components[0].invert ^= true;
    });
    e.follow_selected_object();
    assert!(
        !e.selection.waits_for_a_part(),
        "inverting Object must not leave prompting waiting for a part"
    );
    let p = e
        .selection
        .prompting
        .as_ref()
        .expect("still attached to the inverted Object");
    assert!(p.parts.made.unwrap().invert);

    // Add a Brush component after the Object, then delete the Object so the
    // Brush shifts into index 0 (same `(mask, 0)`). Prompting must end.
    e.change_edit(None, |r| {
        r.masks[0]
            .components
            .push(MaskComponent::new(MaskShape::Brush {
                strokes: Vec::new(),
            }));
    });
    e.change_edit(None, |r| {
        r.masks[0].components.remove(0);
    });
    e.follow_selected_object();
    assert!(
        e.selection.prompting.is_none(),
        "deleting Object when another shape shifts into index 0 must end prompting"
    );
}

#[test]
fn discard_raster_preserves_parts_held_by_active_prompting() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    e.begin_aiming(tile(e, "Object", Target::NewMask));
    e.prompt_click([0.2, 0.2], true);
    let g = e.selection.pending.as_ref().unwrap().call.generation;
    let first = generated(180);
    finish(
        e,
        g,
        Ok(Generated {
            id: first.id,
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "p1".into(),
            },
            candidate: None,
            candidates: None,
        }),
    );
    // Shift-add a second part with complementary coverage so the union gets its
    // own raster and `second_id` is only held by active `prompting.parts`.
    e.aim_click([0.8, 0.8], Pick::Another);
    let g = e.selection.pending.as_ref().unwrap().call.generation;
    let second_id = mask_assets::register(Bitmap {
        width: 4,
        height: 3,
        channels: 1,
        depth: 1,
        data: vec![0, 0, 0, 0, 0, 0, 220, 220, 220, 220, 220, 220],
    })
    .unwrap();
    finish(
        e,
        g,
        Ok(Generated {
            id: second_id.clone(),
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "p2".into(),
            },
            candidate: None,
            candidates: None,
        }),
    );
    assert!(e.selection.pending.is_none());
    let edit = &e.core.document.edit;
    assert!(
        !edit.recipe().mask_asset_ids().any(|id| id == second_id),
        "private part raster must not be in the current recipe"
    );
    assert!(
        !edit
            .history()
            .saved(edit.recipe())
            .mask_asset_ids()
            .contains(second_id.as_str()),
        "private part raster must not be in History"
    );
    // Attempting to discard a part raster held by active prompting must keep it.
    e.discard_raster(&second_id);
    assert!(
        crate::storage::mask_assets::resolve_coverage(&second_id).is_ok(),
        "part raster held by active prompting was evicted"
    );
}

#[test]
fn deselect_auto_step_down_stops_if_extension_ignores_candidate() {
    let mut f = fixture(0.2);
    let e = &mut f.editor;
    e.begin_aiming(tile(e, "Object", Target::NewMask));
    e.prompt_click([0.4, 0.4], true);
    let g = e.selection.pending.as_ref().unwrap().call.generation;
    finish(
        e,
        g,
        Ok(Generated {
            id: generated(200).id,
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "p1".into(),
            },
            candidate: Some(1),
            candidates: Some(2),
        }),
    );

    // Deselect with full coverage (wiping the mask) and candidate: Some(2).
    // First empty result steps down to candidate: Some(1).
    let full_id = mask_assets::register(Bitmap {
        width: 4,
        height: 3,
        channels: 1,
        depth: 1,
        data: vec![255u8; 12],
    })
    .unwrap();
    e.selection.deselect = true;
    e.prompt_click([0.4, 0.4], true);
    let g = e.selection.pending.as_ref().unwrap().call.generation;
    finish(
        e,
        g,
        Ok(Generated {
            id: full_id,
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "rm-1".into(),
            },
            candidate: Some(2),
            candidates: Some(3),
        }),
    );
    let pending = e
        .selection
        .pending
        .as_ref()
        .expect("should step down once to candidate 1");
    assert_eq!(pending.candidate, Some(1));
    let g = pending.call.generation;

    // Extension ignores candidate=1 and returns candidate=2 again with a fresh
    // registered raster: the union runs cleanly and the step-down guard stops it.
    let full_id_2 = mask_assets::register(Bitmap {
        width: 4,
        height: 3,
        channels: 1,
        depth: 1,
        data: vec![255u8; 12],
    })
    .unwrap();
    let steps_before = e.core.document.edit.history().steps().1;
    finish(
        e,
        g,
        Ok(Generated {
            id: full_id_2,
            width: 4,
            height: 3,
            source: BitmapSource {
                feature: FEATURE_OBJECT.into(),
                model: "test@0".into(),
                input: "rm-2".into(),
            },
            candidate: Some(2),
            candidates: Some(3),
        }),
    );
    assert!(
        e.selection.pending.is_none(),
        "step-down must stop when candidate does not strictly decrease"
    );
    assert!(
        e.core.document.edit.history().steps().1 > steps_before,
        "retry result must apply cleanly rather than failing on a missing raster"
    );
}

/// What the model is given changes with Infrared Dust Removal, which heals a scan's
/// pixels before they are sent: its switch, and its sensitivity while it is on. A
/// sensitivity kept while it is off changes nothing.
#[test]
fn infrared_dust_removal_is_part_of_what_the_model_is_given() {
    use crate::model::infrared_dust::InfraredDust;
    let with = |dust| crate::model::recipe::Recipe {
        infrared_dust: dust,
        ..Default::default()
    };
    let off = super::content(&with(InfraredDust::default()));
    let on = super::content(&with(InfraredDust::new(true, 50.)));
    assert_ne!(off, on);
    assert_ne!(on, super::content(&with(InfraredDust::new(true, 80.))));
    assert_eq!(off, super::content(&with(InfraredDust::new(false, 80.))));
}

/// Writes an 8×6 RGB PNG of uniform shade `shade` for real decode + AI mask
/// generation in end-to-end Sync/Paste tests.
fn write_png(path: &Path, shade: u8) {
    let img = image::RgbImage::from_pixel(8, 6, image::Rgb([shade, shade, shade]));
    img.save(path).unwrap();
}

/// Sync Now and Develop single-photo Paste both generate missing Background
/// (Subject) masks through the bundled `rawmakase.ai-masks` extension over
/// shared memory, persist the new rasters in the catalog, and release all
/// leased buffers.
#[test]
fn sync_and_develop_paste_generate_background_masks_through_extension() {
    use crate::model::masks::LocalAdjust;
    use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};

    let dir = tempfile::tempdir().unwrap();
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos).unwrap();
    let p1 = photos.join("p1.png");
    let p2 = photos.join("p2.png");
    let p3 = photos.join("p3.png");
    write_png(&p1, 90);
    write_png(&p2, 130);
    write_png(&p3, 170);

    let catalog_path = dir.path().join("test.rawmakase");
    let mut c = crate::catalog::Catalog::create(&catalog_path).unwrap();
    c.add_folder(&photos).unwrap();
    drop(c);

    let ctx = egui::Context::default();
    let library = crate::app::library::Library::load(&catalog_path, ctx.clone()).unwrap();
    let ids: Vec<_> = library.session.photos().iter().map(|p| p.id).collect();
    assert_eq!(ids.len(), 3);

    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.set_library(library);
    let data = dir.path().join("data");
    let local = dir.path().join("local");
    rawmakase_ai_masks::fake::install_all(&local);
    e.core.extensions = Host::with_bundled_for_tests(
        &data,
        ID,
        program(&local, None, None),
        rawmakase_extensions::session::QUEUE,
    );

    // Open p1 in Develop and give it a Background mask with cooler white balance.
    e.core.module = crate::app::Module::Develop;
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.document.opened_at(p1);
    let img1 = image(0.35);
    e.core.document.metadata = Some(img1.metadata.clone());
    e.core.document.set_image(img1);
    let src_raster = mask_assets::register(Bitmap {
        width: 8,
        height: 6,
        channels: 1,
        depth: 1,
        data: vec![180u8; 48],
    })
    .unwrap();
    let mut bg = MaskComponent::new(MaskShape::Bitmap(BitmapMask {
        id: src_raster.clone(),
        width: 8,
        height: 6,
        sampling: BITMAP_SAMPLING,
        source: Some(BitmapSource {
            feature: FEATURE_SUBJECT.into(),
            model: "src".into(),
            input: "src-input".into(),
        }),
    }));
    bg.invert = true;
    let mut r = e.core.document.edit.recipe().clone();
    r.masks.push(MaskGroup {
        name: "Background".into(),
        components: vec![bg],
        adjust: LocalAdjust {
            temperature: -0.25,
            ..Default::default()
        },
        ..Default::default()
    });
    e.replace_edit(r, None);

    // Select p1 and p2, scope to Masking, and click Sync Now.
    let mut masking = GroupSelection::none();
    masking.set(SettingGroup::Masking, GroupInclusion::Included);
    e.set_sync_groups(masking.clone());
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    e.core.library.as_mut().unwrap().select_range_to(ids[1]);
    e.sync_now();
    assert!(e.core.activity.is_syncing());
    pump(
        &mut e,
        "Sync batch with AI mask generation to finish",
        |e| !e.core.activity.is_syncing(),
    );
    pump(&mut e, "Sync mask buffers to be released", |e| {
        e.core.extensions.mask_ledger(ID).unwrap().in_use() == 0
    });

    // p2 now has a saved Background mask with its own generated raster.
    let c = crate::catalog::Catalog::open(&catalog_path).unwrap();
    let p2_edit = c.load_edit(ids[1], &p2).unwrap().expect("p2 saved");
    assert_eq!(p2_edit.recipe.masks.len(), 1);
    assert_eq!(p2_edit.recipe.masks[0].name, "Background");
    assert!(p2_edit.recipe.masks[0].components[0].invert);
    assert_eq!(p2_edit.recipe.masks[0].adjust.temperature, -0.25);
    match &p2_edit.recipe.masks[0].components[0].shape {
        MaskShape::Bitmap(b) => {
            assert_ne!(b.id, src_raster);
            assert_eq!(
                b.source.as_ref().map(|s| s.feature.as_str()),
                Some(FEATURE_SUBJECT)
            );
            assert!(mask_assets::resolve(&b.id).is_ok());
        }
        other => panic!("expected bitmap mask on p2, got {other:?}"),
    }

    // Copy settings from p1, switch to p3 alone in Develop, and Paste.
    e.copy_settings(masking);
    e.core.document.catalog_photo = Some(ids[2]);
    e.core.document.opened_at(p3.clone());
    let img3 = image(0.67);
    e.core.document.metadata = Some(img3.metadata.clone());
    e.core.document.set_image(img3);
    e.core.document.edit.forget_unsaved_changes();
    e.replace_edit(crate::model::recipe::Recipe::default(), None);
    e.core.library.as_mut().unwrap().select(Some(ids[2]));
    e.paste_settings();
    assert!(
        e.core.activity.is_syncing(),
        "Develop Paste with a missing AI mask runs through the async batch"
    );
    pump(&mut e, "Develop Paste batch with AI mask generation", |e| {
        !e.core.activity.is_syncing()
    });
    pump(&mut e, "Paste mask buffers to be released", |e| {
        e.core.extensions.mask_ledger(ID).unwrap().in_use() == 0
    });
    let p3_edit = c.load_edit(ids[2], &p3).unwrap().expect("p3 saved");
    assert_eq!(p3_edit.recipe.masks.len(), 1);
    assert_eq!(p3_edit.recipe.masks[0].name, "Background");
    assert!(p3_edit.recipe.masks[0].components[0].invert);
    assert_eq!(p3_edit.recipe.masks[0].adjust.temperature, -0.25);
}

/// When the AI model pack is not installed, Sync reports that once and leaves
/// the mask off without leaking buffers or failing the batch.
#[test]
fn sync_ai_mask_without_installed_model_warns_cleanly() {
    use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};

    let dir = tempfile::tempdir().unwrap();
    let photos = dir.path().join("photos");
    std::fs::create_dir(&photos).unwrap();
    let p1 = photos.join("p1.png");
    let p2 = photos.join("p2.png");
    write_png(&p1, 100);
    write_png(&p2, 140);

    let catalog_path = dir.path().join("test.rawmakase");
    let mut c = crate::catalog::Catalog::create(&catalog_path).unwrap();
    c.add_folder(&photos).unwrap();
    drop(c);

    let ctx = egui::Context::default();
    let library = crate::app::library::Library::load(&catalog_path, ctx.clone()).unwrap();
    let ids: Vec<_> = library.session.photos().iter().map(|p| p.id).collect();

    let mut e = Editor::with_context(
        &ctx,
        None,
        crate::app::preferences::session::Session::default(),
        None,
    );
    e.set_library(library);
    let data = dir.path().join("data");
    let local = dir.path().join("local");
    // Models intentionally not installed in `local`.
    e.core.extensions = Host::with_bundled_for_tests(
        &data,
        ID,
        program(&local, None, None),
        rawmakase_extensions::session::QUEUE,
    );

    e.core.module = crate::app::Module::Develop;
    e.core.document.catalog_photo = Some(ids[0]);
    e.core.document.opened_at(p1);
    let img1 = image(0.39);
    e.core.document.metadata = Some(img1.metadata.clone());
    e.core.document.set_image(img1);
    let src_raster = mask_assets::register(Bitmap {
        width: 8,
        height: 6,
        channels: 1,
        depth: 1,
        data: vec![190u8; 48],
    })
    .unwrap();
    let mut bg = MaskComponent::new(MaskShape::Bitmap(BitmapMask {
        id: src_raster,
        width: 8,
        height: 6,
        sampling: BITMAP_SAMPLING,
        source: Some(BitmapSource {
            feature: FEATURE_SUBJECT.into(),
            model: "src".into(),
            input: "src-input".into(),
        }),
    }));
    bg.invert = true;
    let mut r = e.core.document.edit.recipe().clone();
    r.masks.push(MaskGroup {
        name: "Background".into(),
        components: vec![bg],
        ..Default::default()
    });
    e.replace_edit(r, None);

    let mut masking = GroupSelection::none();
    masking.set(SettingGroup::Masking, GroupInclusion::Included);
    e.set_sync_groups(masking);
    e.core.library.as_mut().unwrap().select(Some(ids[0]));
    e.core.library.as_mut().unwrap().select_range_to(ids[1]);
    e.sync_now();
    pump(&mut e, "Sync without model to finish", |e| {
        !e.core.activity.is_syncing()
    });
    pump(&mut e, "buffers to be released", |e| {
        e.core.extensions.mask_ledger(ID).unwrap().in_use() == 0
    });
    let c = crate::catalog::Catalog::open(&catalog_path).unwrap();
    assert!(c.load_edit(ids[1], &p2).unwrap().is_none());
    let line = e.core.messages.line();
    assert!(
        line.contains("Background left off 1 photo"),
        "expected left-off warning, got: {line}"
    );
}

#[test]
fn control_mask_commands_drive_ai_selections_and_handle_lifecycle_failures() {
    use crate::app::shell::commands::{Command, Operation, Target};
    use rawmakase_protocol::request::{MaskOp as WireMaskOp, MaskSource};

    // 1. Happy path: Background mask + Subtract Sky component through the real AI Masks extension.
    let mut f = fixture(0.41);
    let e = &mut f.editor;
    e.core.module = crate::app::Module::Develop;
    e.onboarding.visible = false;
    e.core.document.metadata = Some(e.core.document.full().unwrap().metadata.clone());
    let ctx = e.context.clone();

    let state = e.command_state();
    let started = e
        .execute_command(
            Command {
                operation: Operation::CreateMask {
                    name: None,
                    source: MaskSource::Background,
                },
                target: Target {
                    photo_id: state.photo_id,
                    generation: Some(state.generation),
                    revision: Some(state.revision),
                    mask: None,
                },
            },
            &ctx,
        )
        .unwrap();
    let started = serde_json::to_value(&started).unwrap();
    assert_eq!(started["status"], "running");
    let id = started["selection_id"].as_u64().unwrap();
    assert!(e.command_state().selection_running);
    assert_eq!(
        e.open_photo_unready(),
        Some("a mask selection is still running")
    );
    // Concurrent AI selection is refused with busy.
    assert_eq!(
        e.execute_command(
            Command::new(Operation::CreateMask {
                name: None,
                source: MaskSource::Sky,
            }),
            &ctx,
        )
        .unwrap_err()
        .code,
        "busy"
    );

    // A gradient handle drag started while the AI selection is in flight must
    // end when the selection completes and selects the new AI mask.
    e.view
        .masking
        .begin_handle_drag_for_tests(MaskShape::Radial {
            center: [0.5, 0.5],
            radii: [0.25, 0.2],
            angle: 0.,
            feather: 0.5,
        });
    assert!(e.view.masking.has_active_drag());

    pump(e, "background control selection", settled);
    assert!(!e.view.masking.has_active_drag());
    let done = serde_json::to_value(
        e.execute_command(Command::new(Operation::Selection(id)), &ctx)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(done["status"], "completed");
    assert_eq!(done["mask"], 0);
    assert_eq!(done["component"], 0);
    let state = e.command_state();
    assert!(!state.selection_running);
    assert_eq!(done["generation"], state.generation);
    assert_eq!(done["revision"], state.revision);
    assert_eq!(state.masks.len(), 1);
    assert_eq!(state.masks[0].components[0].kind, "background");
    assert!(!state.masks[0].components[0].invert);

    // Subtract Sky onto mask 0, adjusted and with its overlay turned off.
    e.view.set_tool(crate::app::develop::state::Tool::Mask);
    e.change_edit(None, |r| r.masks[0].adjust.exposure = 0.5);
    e.select_mask(Some(0), Some(0));
    e.view.masking.overlay_choice = Some(false);
    let state = e.command_state();
    let started2 = serde_json::to_value(
        e.execute_command(
            Command {
                operation: Operation::AddMaskComponent {
                    op: WireMaskOp::Subtract,
                    source: MaskSource::Sky,
                },
                target: Target {
                    photo_id: state.photo_id,
                    generation: Some(state.generation),
                    revision: Some(state.revision),
                    mask: Some(0),
                },
            },
            &ctx,
        )
        .unwrap(),
    )
    .unwrap();
    let id2 = started2["selection_id"].as_u64().unwrap();
    assert!(e.mask_overlay_on(), "shown while the part is found");
    e.select_mask(None, None);
    pump(e, "subtract sky control selection", settled);
    assert_eq!(e.selected_mask(), Some(0));
    assert!(e.mask_overlay_on(), "and once it is in");
    let done2 = serde_json::to_value(
        e.execute_command(Command::new(Operation::Selection(id2)), &ctx)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(done2["status"], "completed");
    assert_eq!(done2["mask"], 0);
    assert_eq!(done2["component"], 1);
    let state = e.command_state();
    assert_eq!(state.masks[0].components.len(), 2);
    assert_eq!(state.masks[0].components[1].op, "subtract");
    assert_eq!(state.masks[0].components[1].kind, "sky");

    // 1b. Concurrent 256-byte custom-name collision during an async AI mask
    // selection stays unique and within MAX_NAME_BYTES.
    let long_name = "a".repeat(crate::model::masks::MAX_NAME_BYTES);
    let started_long = serde_json::to_value(
        e.execute_command(
            Command::new(Operation::CreateMask {
                name: Some(long_name.clone()),
                source: MaskSource::Sky,
            }),
            &ctx,
        )
        .unwrap(),
    )
    .unwrap();
    let id_long = started_long["selection_id"].as_u64().unwrap();
    // Another mask takes the same 256-byte name while Sky is in flight.
    e.change_edit(None, |r| {
        r.masks.push(MaskGroup {
            name: long_name.clone(),
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.0, 0.0],
                to: [1.0, 0.0],
            })],
            ..Default::default()
        });
    });
    pump(e, "256-byte collision sky selection", settled);
    let done_long = serde_json::to_value(
        e.execute_command(Command::new(Operation::Selection(id_long)), &ctx)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(done_long["status"], "completed");
    let added_idx = done_long["mask"].as_u64().unwrap() as usize;
    let added_name = &e.core.document.edit.recipe().masks[added_idx].name;
    assert!(added_name.len() <= crate::model::masks::MAX_NAME_BYTES);
    assert_ne!(added_name, &long_name);
    let names = crate::model::masks::display_names(&e.core.document.edit.recipe().masks);
    let unique: std::collections::HashSet<&String> = names.iter().collect();
    assert_eq!(unique.len(), names.len(), "mask names must remain unique");

    // 2. Cancellation transitions a tracked selection job to failed (cancelled).
    let started3 = serde_json::to_value(
        e.execute_command(
            Command::new(Operation::CreateMask {
                name: None,
                source: MaskSource::Subject,
            }),
            &ctx,
        )
        .unwrap(),
    )
    .unwrap();
    let id3 = started3["selection_id"].as_u64().unwrap();
    e.cancel_selection();
    let cancelled = serde_json::to_value(
        e.execute_command(Command::new(Operation::Selection(id3)), &ctx)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(cancelled["status"], "failed");
    assert_eq!(cancelled["code"], "cancelled");

    // 3. Document change transitions a tracked selection job to failed (stale_target).
    let started4 = serde_json::to_value(
        e.execute_command(
            Command::new(Operation::CreateMask {
                name: None,
                source: MaskSource::Subject,
            }),
            &ctx,
        )
        .unwrap(),
    )
    .unwrap();
    let id4 = started4["selection_id"].as_u64().unwrap();
    e.selection.clear_document();
    let stale = serde_json::to_value(
        e.execute_command(Command::new(Operation::Selection(id4)), &ctx)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(stale["status"], "failed");
    assert_eq!(stale["code"], "stale_target");

    // 4. Disabling AI Masks while a selection is in Phase::Sent fails that job
    // with extension_unavailable (not cancelled), and subsequent requests fail
    // immediately with extension_unavailable.
    let started4b = serde_json::to_value(
        e.execute_command(
            Command::new(Operation::CreateMask {
                name: None,
                source: MaskSource::Subject,
            }),
            &ctx,
        )
        .unwrap(),
    )
    .unwrap();
    let id4b = started4b["selection_id"].as_u64().unwrap();
    // Pump only `events` (not `extensions_frame`) so `mask_prepared` transitions
    // deterministically to `Phase::Sent` without `mask_answered` completing first.
    let until = Instant::now() + Duration::from_secs(20);
    while !matches!(
        e.selection.pending.as_ref().map(|p| &p.call.phase),
        Some(Phase::Sent { .. })
    ) {
        assert!(
            Instant::now() < until,
            "selection never reached Phase::Sent"
        );
        e.events(&ctx);
        std::thread::sleep(Duration::from_millis(1));
    }
    e.set_extension_enabled(ID, false);
    pump(e, "disabled selection to settle", settled);
    let disabled_midflight = serde_json::to_value(
        e.execute_command(Command::new(Operation::Selection(id4b)), &ctx)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(disabled_midflight["status"], "failed");
    assert_eq!(disabled_midflight["code"], "extension_unavailable");

    assert_eq!(
        e.execute_command(
            Command::new(Operation::CreateMask {
                name: None,
                source: MaskSource::Subject,
            }),
            &ctx,
        )
        .unwrap_err()
        .code,
        "extension_unavailable"
    );

    // 5. Missing models report needs_setup without leaving self.selection.prompt
    // set, so subsequent AI mask commands are not locked out with busy.
    let mut f_missing = fixture_with(
        0.42,
        Setup {
            models: false,
            ..Default::default()
        },
    );
    let em = &mut f_missing.editor;
    em.core.module = crate::app::Module::Develop;
    em.onboarding.visible = false;
    em.core.document.metadata = Some(em.core.document.full().unwrap().metadata.clone());
    let ctxm = em.context.clone();
    let started5 = serde_json::to_value(
        em.execute_command(
            Command::new(Operation::CreateMask {
                name: None,
                source: MaskSource::Subject,
            }),
            &ctxm,
        )
        .unwrap(),
    )
    .unwrap();
    let id5 = started5["selection_id"].as_u64().unwrap();
    pump(em, "needs_setup control selection", settled);
    let missing = serde_json::to_value(
        em.execute_command(Command::new(Operation::Selection(id5)), &ctxm)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(missing["status"], "failed");
    assert_eq!(missing["code"], "needs_setup");
    assert!(em.selection.prompt.is_none());
    assert!(em.selection.failure.is_none());
    // A follow-up AI mask command starts cleanly rather than failing with busy.
    let followup = serde_json::to_value(
        em.execute_command(
            Command::new(Operation::CreateMask {
                name: None,
                source: MaskSource::Sky,
            }),
            &ctxm,
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(followup["status"], "running");
    em.cancel_selection();
}
