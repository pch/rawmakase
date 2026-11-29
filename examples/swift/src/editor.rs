//! The editor behind the window: one photo, its edit session and the render
//! thread, all on the Rust side. What Swift sends is small (a control's name
//! and value, a curve point added, moved or removed, Undo and Redo) and what
//! it gets back is the controls' state and the session's history as records,
//! and frames as RGBA.
//!
//! Every edit carries a number Swift chose, and the frame it gives carries it
//! back, so the interface knows which edit a frame shows. The editor keeps the
//! numbers rising in the order edits reach it: an edit numbered at or below
//! one already made takes the next number instead, as when Swift numbered it
//! before it knew of a photo opened meanwhile. The render thread
//! runs the library's [`RenderLoop`]: the newest edit renders next, a draft
//! first when one is due, and a frame older than the one shown never reaches
//! Swift.
use rawmakase_core::{
    CacheLimits, Cancel, Context, Decode, Defaults, EditSession, ErrorKind, Existing,
    ExportRequest, Gesture, Gpu, Image, Inserted, Parameter, Photo, RawDefaults, Recipe, RenderJob,
    RenderLoop, Rendered, Scale, ToneCurve, View,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

/// The sliders the editor shows, by the library's names, in the panel's order.
const CONTROLS: [&str; 8] = [
    "temperature",
    "tint",
    "exposure",
    "contrast",
    "highlights",
    "shadows",
    "whites",
    "blacks",
];
/// How many points of the tone curve are sent for drawing it.
const CURVE_SAMPLES: usize = 65;

/// Where the app keeps RAWmakase's data, as values it chose.
#[derive(uniffi::Record)]
pub struct Config {
    pub data_dir: String,
    pub cache_dir: String,
    /// What the cache's entries belong to: the app's build.
    pub build_id: String,
    /// Whether frames render on the GPU, where there is one; the measures
    /// compare it with the CPU.
    pub gpu: bool,
}

/// The library's kinds of error, as Swift sees them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Kind {
    Cancelled,
    Unsupported,
    Missing,
    Changed,
    Exists,
    Invalid,
    Other,
}

impl From<ErrorKind> for Kind {
    fn from(kind: ErrorKind) -> Self {
        match kind {
            ErrorKind::Cancelled => Self::Cancelled,
            ErrorKind::Unsupported => Self::Unsupported,
            ErrorKind::Missing(_) => Self::Missing,
            ErrorKind::Changed => Self::Changed,
            ErrorKind::Exists => Self::Exists,
            ErrorKind::Invalid => Self::Invalid,
            _ => Self::Other,
        }
    }
}

/// What the editor refuses, besides what the library reports.
#[derive(Debug, uniffi::Error)]
pub enum EditorError {
    /// The library's error: its kind, and its chain of causes as text.
    Library {
        kind: Kind,
        message: String,
    },
    NoPhoto,
    UnknownControl {
        name: String,
    },
    NoSuchPoint {
        index: u32,
    },
    /// Another photo was asked for while this one was opening.
    Superseded,
    /// The render thread could not be started.
    Thread {
        message: String,
    },
    /// The edit could not be written where it was to be saved.
    Write {
        message: String,
    },
}

impl std::fmt::Display for EditorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Library { message, .. } => f.write_str(message),
            Self::NoPhoto => f.write_str("No photo is open"),
            Self::UnknownControl { name } => write!(f, "No control is named {name:?}"),
            Self::NoSuchPoint { index } => write!(f, "The curve has no point {index}"),
            Self::Superseded => f.write_str("Another photo was opened meanwhile"),
            Self::Thread { message } => write!(f, "The render thread could not start: {message}"),
            Self::Write { message } => write!(f, "The edit could not be saved: {message}"),
        }
    }
}

impl std::error::Error for EditorError {}

impl From<rawmakase_core::Error> for EditorError {
    fn from(e: rawmakase_core::Error) -> Self {
        Self::Library {
            kind: e.kind().into(),
            message: format!("{e:#}"),
        }
    }
}

pub type Result<T> = std::result::Result<T, EditorError>;

/// How a slider's position maps to its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SliderScale {
    Linear,
    /// Evenly in the value's reciprocal, as Temp's slider moves.
    Reciprocal,
}

/// A slider as the library describes it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Control {
    /// The library's name for it (`exposure`).
    pub id: String,
    pub label: String,
    /// The slider's ends, in the recipe's units.
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub scale: SliderScale,
    pub value: f32,
    /// The value as the panel shows it.
    pub text: String,
}

impl From<rawmakase_core::Control> for Control {
    fn from(c: rawmakase_core::Control) -> Self {
        Self {
            id: c.id.into(),
            label: c.label.into(),
            min: c.min,
            max: c.max,
            step: c.step,
            scale: match c.scale {
                Scale::Reciprocal => SliderScale::Reciprocal,
                _ => SliderScale::Linear,
            },
            value: c.value,
            text: c.text,
        }
    }
}

fn scale(control: &Control) -> Scale {
    match control.scale {
        SliderScale::Linear => Scale::Linear,
        SliderScale::Reciprocal => Scale::Reciprocal,
    }
}

/// Where along its slider, from 0 to 1, `value` of `control` sits.
#[uniffi::export]
pub fn slider_position(control: &Control, value: f32) -> f32 {
    scale(control).position(value, &(control.min..=control.max))
}

/// The value of `control` at `position` (0 to 1) along its slider, on its step.
#[uniffi::export]
pub fn slider_value(control: &Control, position: f32) -> f32 {
    let value = scale(control).value_at(position, &(control.min..=control.max));
    ((value / control.step).round() * control.step).clamp(control.min, control.max)
}

/// A point of the tone curve, input and output from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct CurvePoint {
    pub x: f32,
    pub y: f32,
}

/// The tone curve for drawing: its points, and the curve at evenly spaced
/// inputs from 0 to 1, as the library evaluates it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Curve {
    pub points: Vec<CurvePoint>,
    pub samples: Vec<CurvePoint>,
}

fn curve(curve: &ToneCurve) -> Curve {
    let point = |[x, y]: [f32; 2]| CurvePoint { x, y };
    Curve {
        points: curve.points.iter().copied().map(point).collect(),
        samples: curve
            .sampled(CURVE_SAMPLES)
            .into_iter()
            .map(point)
            .collect(),
    }
}

/// A point added to the curve: the index of the point to drag (the new one,
/// the one already at that input, or, when the curve is full, the nearest) and
/// whether it was added.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CurveInsert {
    pub index: u32,
    pub added: bool,
    pub curve: Curve,
}

/// The open photo, as the window describes it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PhotoInfo {
    pub name: String,
    pub camera: String,
    /// The size it renders at in full, after its crop.
    pub width: u32,
    pub height: u32,
}

/// What the window shows of the edit session: whether Undo and Redo have a
/// step, and whether the edit has changes not yet saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct History {
    pub can_undo: bool,
    pub can_redo: bool,
    pub unsaved: bool,
}

impl From<&EditSession> for History {
    fn from(session: &EditSession) -> Self {
        Self {
            can_undo: session.can_undo(),
            can_redo: session.can_redo(),
            unsaved: session.has_unsaved_changes(),
        }
    }
}

/// The editor's state: the photo, its controls, its curve, its edit session's
/// history and the number of the newest edit; no photo, controls, curve or
/// history while none is open.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct EditorState {
    pub photo: Option<PhotoInfo>,
    pub controls: Vec<Control>,
    pub curve: Option<Curve>,
    pub history: Option<History>,
    pub edit: u32,
}

/// A rendered frame on its way to the window, as RGBA.
#[derive(Debug, uniffi::Record)]
pub struct Frame {
    pub edit: u32,
    pub draft: bool,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Whether the GPU rendered it.
    pub gpu: bool,
    /// The render, from the recipe to RGBA, in milliseconds.
    pub render_ms: f64,
}

/// Where the render thread sends what it rendered: Swift's side, called on the
/// render thread.
#[uniffi::export(callback_interface)]
pub trait FrameSink: Send + Sync {
    fn frame(&self, frame: Frame);
    fn failed(&self, edit: u32, message: String);
}

struct Document {
    photo: Arc<Photo>,
    image: Image,
    /// The recipe, its History and whether it has changes not yet saved.
    session: EditSession,
    /// The recipe the photo opened with, which a control resets to.
    start: Recipe,
    /// The edit that asked for this photo, which Swift knows it by.
    asked: u32,
}

struct Inner {
    document: Option<Document>,
    /// The long edge the view shows the photo at; `None` until the window
    /// says, and nothing renders before.
    max_edge: Option<u32>,
    last_edit: u32,
    /// The flag of the renders of the current photo and view.
    cancel: Arc<AtomicBool>,
    /// The number of the newest edit that asked for a photo, so an older open
    /// is dropped however the opens' threads reach the editor and finish.
    opening: u32,
}

impl Inner {
    /// Stops the renders made for the photo and view that are going away, and
    /// gives the next ones a flag of their own.
    fn retire_renders(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
    }
}

/// The editor. Swift holds it as a reference; every reference is the same
/// editor.
#[derive(uniffi::Object)]
pub struct Editor {
    ctx: Context,
    /// What a photo opened without an edit starts from: Adobe Default.
    defaults: Defaults,
    inner: Mutex<Inner>,
    /// Held through each save, from its snapshot to its result: writes to one
    /// file land in the order their recipes were taken, so an older one never
    /// finishes last and leaves the file behind the edit.
    saves: Mutex<()>,
    /// The render thread's loop, which the library runs.
    renders: RenderLoop,
}

/// The render thread ends after the render it is in; nothing waits for it.
impl Drop for Editor {
    fn drop(&mut self) {
        self.renders.close();
    }
}

#[uniffi::export]
impl Editor {
    /// An editor that sends its frames to `sink`, on its render thread.
    #[uniffi::constructor]
    pub fn new(config: Config, sink: Box<dyn FrameSink>) -> Result<Arc<Self>> {
        let ctx = Context::builder()
            .data_dirs([PathBuf::from(config.data_dir)])
            .cache(config.cache_dir, CacheLimits::default(), config.build_id)
            // The GPU as the library opens it by default, Metal's here.
            .gpu(if config.gpu { Gpu::default() } else { Gpu::Off })
            .build()?;
        let renders = RenderLoop::new();
        let (running, renderers) = (renders.clone(), ctx.clone());
        std::thread::Builder::new()
            .name("render".into())
            .spawn(move || {
                running.run(&renderers, |rendered| match rendered {
                    Rendered::Frame { tag, frame, took } => {
                        let started = Instant::now();
                        let (edit, draft, gpu) = (tag as u32, frame.is_draft(), frame.on_gpu());
                        let (width, height) = (frame.width(), frame.height());
                        let rgba = frame.into_rgba8();
                        sink.frame(Frame {
                            edit,
                            draft,
                            width,
                            height,
                            rgba,
                            gpu,
                            render_ms: (took + started.elapsed()).as_secs_f64() * 1000.,
                        });
                    }
                    Rendered::Failed { tag, error } => {
                        sink.failed(tag as u32, format!("{error:#}"))
                    }
                });
            })
            .map_err(|e| EditorError::Thread {
                message: e.to_string(),
            })?;
        Ok(Arc::new(Self {
            defaults: ctx.raw_defaults(&RawDefaults::default()),
            ctx,
            inner: Mutex::new(Inner {
                document: None,
                max_edge: None,
                last_edit: 0,
                cancel: Arc::default(),
                opening: 0,
            }),
            saves: Mutex::default(),
            renders,
        }))
    }

    /// Opens and decodes the photo at `path` and makes it the editor's, as edit
    /// `edit`. Takes as long as the decode: call it off the main thread. The
    /// photo already open stays, and keeps rendering, until this one is ready;
    /// if it cannot be opened, nothing changes.
    pub fn open(&self, path: String, edit: u32) -> Result<EditorState> {
        {
            let mut inner = self.inner();
            inner.opening = inner.opening.max(edit);
        }
        let loaded = (|| {
            let photo = self.ctx.open(&path, Cancel::NEVER)?;
            let image = photo.decode(Decode::Full, Cancel::NEVER)?;
            let recipe = photo.starting_recipe(&self.defaults)?.recipe;
            Ok::<_, rawmakase_core::Error>((photo, image, recipe))
        })();
        let mut inner = self.inner();
        // A newer photo was asked for: this one is dropped, failed or not.
        if inner.opening > edit {
            return Err(EditorError::Superseded);
        }
        let (photo, image, recipe) = loaded?;
        inner.retire_renders();
        inner.document = Some(Document {
            photo: Arc::new(photo),
            image,
            start: recipe.clone(),
            session: EditSession::new(recipe),
            asked: edit,
        });
        // Edits made while this photo was opening went to the one before it. Its
        // first frame is numbered after them (by `submit`), so it is never taken
        // for an older one.
        self.submit(&mut inner, edit);
        Ok(state(&inner))
    }

    /// The long edge, in pixels, the view shows the photo at (0 for its full
    /// size). A new size cancels the renders of the old one.
    pub fn set_view(&self, max_edge: u32, edit: u32) {
        let mut inner = self.inner();
        if inner.max_edge == Some(max_edge) {
            return;
        }
        inner.max_edge = Some(max_edge);
        inner.retire_renders();
        self.submit(&mut inner, edit);
    }

    /// Sets the control named `name` to `value`, in the recipe's units, while
    /// it is `held` or as it is let go, and returns its new state.
    pub fn set_parameter(
        &self,
        name: String,
        value: f32,
        held: bool,
        edit: u32,
    ) -> Result<Control> {
        let id = Parameter::named(&name).ok_or(EditorError::UnknownControl { name })?;
        self.edit(edit, held, |photo, recipe| {
            photo.set(recipe, id, value)?;
            Ok(photo.control(recipe, id).into())
        })
    }

    /// Sets the control named `name` back to what the photo opened with.
    pub fn reset_parameter(&self, name: String, edit: u32) -> Result<Control> {
        let id = Parameter::named(&name).ok_or(EditorError::UnknownControl { name })?;
        let start = {
            let inner = self.inner();
            let document = inner.document.as_ref().ok_or(EditorError::NoPhoto)?;
            document.start.clone()
        };
        self.edit(edit, false, |photo, recipe| {
            photo.set(recipe, id, photo.value(&start, id))?;
            Ok(photo.control(recipe, id).into())
        })
    }

    /// Adds a point to the tone curve at `x`, `y` (0 to 1), as a drag of it
    /// begins.
    pub fn curve_insert(&self, x: f32, y: f32, edit: u32) -> Result<CurveInsert> {
        self.edit(edit, true, |_, recipe| {
            let inserted = recipe.curve_mut().insert([x, y]);
            Ok(CurveInsert {
                index: inserted.index() as u32,
                added: matches!(inserted, Inserted::Added(_)),
                curve: curve(recipe.curve()),
            })
        })
    }

    /// Moves the curve's point `index` to `x`, `y`, kept between its neighbours,
    /// while the drag is `held`.
    pub fn curve_move(&self, index: u32, x: f32, y: f32, held: bool, edit: u32) -> Result<Curve> {
        self.edit(edit, held, |_, recipe| {
            let mut points = recipe.curve_mut();
            if !points.move_point(index as usize, [x, y]) {
                return Err(EditorError::NoSuchPoint { index });
            }
            Ok(curve(&points))
        })
    }

    /// Removes the curve's point `index`; its ends stay.
    pub fn curve_remove(&self, index: u32, edit: u32) -> Result<Curve> {
        self.edit(edit, false, |_, recipe| {
            recipe.curve_mut().remove(index as usize);
            Ok(curve(recipe.curve()))
        })
    }

    /// Puts the whole curve back to the straight line, its ends too.
    pub fn curve_reset(&self, edit: u32) -> Result<Curve> {
        self.edit(edit, false, |_, recipe| {
            *recipe.curve_mut() = ToneCurve::default();
            Ok(curve(recipe.curve()))
        })
    }

    /// Ends a drag let go without a last change as its History step.
    pub fn release(&self) {
        if let Some(document) = self.inner().document.as_mut() {
            document.session.release();
        }
    }

    /// Undoes the latest step and renders the recipe as `edit`.
    pub fn undo(&self, edit: u32) -> Result<EditorState> {
        self.step(edit, EditSession::undo)
    }

    /// Redoes the step undone last and renders the recipe as `edit`.
    pub fn redo(&self, edit: u32) -> Result<EditorState> {
        self.step(edit, EditSession::redo)
    }

    /// The edit session's history, while a photo is open.
    pub fn history(&self) -> Option<History> {
        let inner = self.inner();
        inner.document.as_ref().map(|d| History::from(&d.session))
    }

    /// The editor's state.
    pub fn state(&self) -> EditorState {
        state(&self.inner())
    }

    /// The photo opened as edit `photo`, with its recipe as it is now, for an
    /// export that runs later, off the main thread and after the user chose
    /// where. Refused as [`EditorError::Superseded`] when another photo has
    /// taken its place, so the interface never exports a photo it isn't
    /// showing yet.
    pub fn snapshot(&self, photo: u32) -> Result<Arc<Snapshot>> {
        let inner = self.inner();
        let document = inner.document.as_ref().ok_or(EditorError::NoPhoto)?;
        if document.asked != photo {
            return Err(EditorError::Superseded);
        }
        Ok(Arc::new(Snapshot {
            photo: document.photo.clone(),
            recipe: document.session.recipe().clone(),
        }))
    }

    /// Saves the edit of the photo opened as edit `photo`, as it is when the
    /// write's turn comes, at `path`: the whole recipe in RAWmakase's saved
    /// form ([`Recipe::to_json`]), which leaves no unsaved changes unless the
    /// recipe changes while it is written. The
    /// photo is named when Save is pressed, before its panel, as
    /// [`Editor::snapshot`]'s is: once another has taken its place, the save
    /// is refused as [`EditorError::Superseded`] and writes nothing. A save
    /// waits for one already writing. Takes as long as the write: call it off
    /// the main thread.
    pub fn save_edit(&self, path: String, photo: u32) -> Result<History> {
        self.save_with(photo, Path::new(&path), |recipe, path| {
            std::fs::write(path, recipe.to_json())
        })
    }
}

/// A photo and its recipe as [`Editor::snapshot`] took them: what an export
/// writes, whatever is opened or changed before it runs.
#[derive(uniffi::Object)]
pub struct Snapshot {
    photo: Arc<Photo>,
    recipe: Recipe,
}

#[uniffi::export]
impl Snapshot {
    /// Exports the photo to `path`, in the format its extension names,
    /// replacing a file there: the user chose it in the save panel, which
    /// asked. Returns its warnings, if the export had any, one to a line. Takes as long as a
    /// full-size render: call it off the main thread.
    pub fn export(&self, path: String) -> Result<Option<String>> {
        let request = ExportRequest {
            existing: Existing::Replace,
            ..ExportRequest::new(path)
        };
        let exported = self
            .photo
            .export(&self.recipe, &request, Cancel::NEVER, |_| {})?;
        let notices: Vec<String> = exported.notices.iter().map(ToString::to_string).collect();
        Ok((!notices.is_empty()).then(|| notices.join("\n")))
    }
}

impl Editor {
    /// [`Editor::save_edit`], writing with `write`: for a test to hold a
    /// write while another save begins.
    #[doc(hidden)]
    pub fn save_with(
        &self,
        asked: u32,
        path: &Path,
        write: impl FnOnce(&Recipe, &Path) -> std::io::Result<()>,
    ) -> Result<History> {
        let _ordered = self.saves.lock().unwrap_or_else(|e| e.into_inner());
        let (save, recipe) = {
            let mut inner = self.inner();
            let document = inner.document.as_mut().ok_or(EditorError::NoPhoto)?;
            if document.asked != asked {
                return Err(EditorError::Superseded);
            }
            let save = document.session.begin_save();
            // Saved as asked even with nothing unsaved: it is another file.
            let recipe = save
                .as_ref()
                .map_or_else(|| document.session.recipe().clone(), |s| s.recipe().clone());
            (save, recipe)
        };
        let written = write(&recipe, path);
        let mut inner = self.inner();
        let document = inner.document.as_mut().ok_or(EditorError::NoPhoto)?;
        // A save of a photo since replaced counts for nothing in the new one's
        // session.
        if let Some(save) = save {
            let result = written.as_ref().map(|_| ()).map_err(ToString::to_string);
            document.session.finish_save(save, result);
        }
        written.map_err(|e| EditorError::Write {
            message: e.to_string(),
        })?;
        Ok(History::from(&document.session))
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Renders the current recipe as edit `edit`, or as the next number when
    /// `edit` is not above the last; the render thread decides whether a draft
    /// comes first.
    fn submit(&self, inner: &mut Inner, edit: u32) {
        let edit = edit.max(inner.last_edit.saturating_add(1));
        inner.last_edit = edit;
        let (Some(document), Some(max_edge)) = (&inner.document, inner.max_edge) else {
            return;
        };
        self.renders.submit(RenderJob {
            tag: edit.into(),
            image: document.image.clone(),
            recipe: document.session.recipe().clone(),
            view: view_at(max_edge),
            cancel: inner.cancel.clone(),
        });
    }

    /// Changes the open photo's recipe with `change`, one History step once
    /// `held` is false, and renders it as `edit`.
    fn edit<T>(
        &self,
        edit: u32,
        held: bool,
        change: impl FnOnce(&Photo, &mut Recipe) -> Result<T>,
    ) -> Result<T> {
        let gesture = if held {
            Gesture::Held
        } else {
            Gesture::Released
        };
        let mut inner = self.inner();
        let document = inner.document.as_mut().ok_or(EditorError::NoPhoto)?;
        let photo = document.photo.clone();
        let out = document
            .session
            .edit(gesture, |recipe| change(&photo, recipe))?;
        self.submit(&mut inner, edit);
        Ok(out)
    }

    /// Undoes or redoes with `step`, rendering the recipe as `edit` if it moved.
    fn step(&self, edit: u32, step: fn(&mut EditSession) -> bool) -> Result<EditorState> {
        let mut inner = self.inner();
        let document = inner.document.as_mut().ok_or(EditorError::NoPhoto)?;
        if step(&mut document.session) {
            self.submit(&mut inner, edit);
        }
        Ok(state(&inner))
    }
}

fn state(inner: &Inner) -> EditorState {
    let Some(document) = &inner.document else {
        return EditorState {
            photo: None,
            controls: Vec::new(),
            curve: None,
            history: None,
            edit: inner.last_edit,
        };
    };
    let photo = &document.photo;
    let recipe = document.session.recipe();
    let metadata = photo.metadata();
    let (width, height) = document.image.output_size(recipe).unwrap_or_default();
    EditorState {
        photo: Some(PhotoInfo {
            name: photo
                .path()
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            camera: format!("{} {}", metadata.make, metadata.model)
                .trim()
                .to_owned(),
            width,
            height,
        }),
        controls: CONTROLS
            .iter()
            .filter_map(|name| Parameter::named(name))
            .map(|id| photo.control(recipe, id).into())
            .collect(),
        curve: Some(curve(recipe.curve())),
        history: Some(History::from(&document.session)),
        edit: inner.last_edit,
    }
}

/// The library's view of the whole photo within `max_edge` pixels, as the
/// interface sends it: 0 for its full size.
pub fn view_at(max_edge: u32) -> View {
    match max_edge {
        0 => View::Full,
        edge => View::Fit(edge),
    }
}
