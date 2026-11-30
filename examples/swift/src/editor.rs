//! The binding of the library's [`rawmakase_core::Editor`] to Swift: the
//! records UniFFI writes the Swift side from, the render thread that sends
//! frames to Swift, and one call for each thing the window does. What Swift
//! sends is small (the photo it asks for, a control's name and value, a curve
//! point added, moved or removed, Undo and Redo) and what it gets back is the
//! controls' state and the session's history as records, and frames as RGBA.
//!
//! The library's editor holds the photo, its decode, its edit session and its
//! renders, and keeps the order between photos: Swift asks for a photo with
//! [`Editor::ask`] where the user picks it, and every later call names the
//! photo by the key that returns. A call naming a photo another has replaced
//! is refused as [`Kind::NotOpen`] and changes nothing. Each frame carries the
//! revision the library numbered it with, which only rises.
use rawmakase_core::{
    CacheLimits, Cancel, Context, Current, Defaults, EditSession, ErrorKind, Existing,
    ExportRequest, Gesture, Gpu, Inserted, Parameter, Photo, PhotoKey, RawDefaults, Recipe,
    Rendered, Scale, ToneCurve, View,
};
use std::path::PathBuf;
use std::sync::Arc;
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
    /// The photo a call names is no longer the one shown: another took its
    /// place. The call came too late and changed nothing.
    NotOpen,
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
            ErrorKind::NotOpen => Self::NotOpen,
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
    UnknownControl {
        name: String,
    },
    NoSuchPoint {
        index: u32,
    },
    /// The render thread could not be started.
    Thread {
        message: String,
    },
}

impl std::fmt::Display for EditorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Library { message, .. } => f.write_str(message),
            Self::UnknownControl { name } => write!(f, "No control is named {name:?}"),
            Self::NoSuchPoint { index } => write!(f, "The curve has no point {index}"),
            Self::Thread { message } => write!(f, "The render thread could not start: {message}"),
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

/// The editor's state: the photo, its controls, its curve and its edit
/// session's history; no photo, controls, curve or history while none is
/// open.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct EditorState {
    pub photo: Option<PhotoInfo>,
    pub controls: Vec<Control>,
    pub curve: Option<Curve>,
    pub history: Option<History>,
}

/// A photo [`Editor::open`] opened.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Opened {
    /// The revision of its first frame: a frame of a lower one is of the photo
    /// before.
    pub revision: u64,
    pub state: EditorState,
}

/// A rendered frame on its way to the window, as RGBA.
#[derive(Debug, uniffi::Record)]
pub struct Frame {
    /// The revision the library numbered the change it shows with.
    pub revision: u64,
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
    fn failed(&self, revision: u64, message: String);
}

/// The editor. Swift holds it as a reference; every reference is the same
/// editor.
#[derive(uniffi::Object)]
pub struct Editor {
    editor: rawmakase_core::Editor,
    /// What a photo opened without an edit starts from: Adobe Default.
    defaults: Defaults,
}

#[uniffi::export]
impl Editor {
    /// An editor that sends its frames to `sink`, on its render thread, which
    /// ends once Swift lets go of the editor.
    #[uniffi::constructor]
    pub fn new(config: Config, sink: Box<dyn FrameSink>) -> Result<Arc<Self>> {
        let ctx = Context::builder()
            .data_dirs([PathBuf::from(config.data_dir)])
            .cache(config.cache_dir, CacheLimits::default(), config.build_id)
            // The GPU as the library opens it by default, Metal's here.
            .gpu(if config.gpu { Gpu::default() } else { Gpu::Off })
            .build()?;
        let (editor, renders) = rawmakase_core::Editor::new(&ctx);
        std::thread::Builder::new()
            .name("render".into())
            .spawn(move || {
                let mut renders = renders;
                renders.run(|rendered| match rendered {
                    Rendered::Frame { tag, frame, took } => {
                        let started = Instant::now();
                        let (draft, gpu) = (frame.is_draft(), frame.on_gpu());
                        let (width, height) = (frame.width(), frame.height());
                        let rgba = frame.into_rgba8();
                        sink.frame(Frame {
                            revision: tag,
                            draft,
                            width,
                            height,
                            rgba,
                            gpu,
                            render_ms: (took + started.elapsed()).as_secs_f64() * 1000.,
                        });
                    }
                    Rendered::Failed { tag, error } => sink.failed(tag, format!("{error:#}")),
                })
            })
            .map_err(|e| EditorError::Thread {
                message: e.to_string(),
            })?;
        Ok(Arc::new(Self {
            defaults: ctx.raw_defaults(&RawDefaults::default()),
            editor,
        }))
    }

    /// Names the photo about to be opened, for [`Editor::open`] and every call
    /// about it after: call it where the user picks the photo, on the main
    /// thread, so opens land in the order they were asked. An open still
    /// under way is cancelled.
    pub fn ask(&self) -> u64 {
        self.editor.ask().get()
    }

    /// Opens and decodes the photo at `path` as photo `key`, which
    /// [`Editor::ask`] gave. Takes as long as the decode: call it off the main
    /// thread. The photo already open stays, and keeps rendering, until this
    /// one is ready; if it cannot be opened, nothing changes. A photo asked
    /// for later supersedes it: [`Kind::Cancelled`]. The photo it replaces is
    /// let go of with its edit: this example has no store to save it to, and
    /// says nothing of unsaved changes before another photo opens.
    pub fn open(&self, key: u64, path: String) -> Result<Opened> {
        let opened = self
            .editor
            .open(PhotoKey::from_u64(key), path, &self.defaults, None)?;
        Ok(Opened {
            revision: opened.revision,
            state: self.read(key, state)?,
        })
    }

    /// The long edge, in pixels, the view shows the photo at (0 for its full
    /// size). A new size cancels the renders of the old one.
    pub fn set_view(&self, max_edge: u32) {
        self.editor.set_view(match max_edge {
            0 => View::Full,
            edge => View::Fit(edge),
        });
    }

    /// Sets photo `key`'s control named `name` to `value`, in the recipe's
    /// units, while it is `held` or as it is let go, and returns its new state.
    pub fn set_parameter(&self, key: u64, name: String, value: f32, held: bool) -> Result<Control> {
        let id = parameter(name)?;
        self.edit(key, held, |photo, recipe| {
            photo.set(recipe, id, value)?;
            Ok(photo.control(recipe, id).into())
        })
    }

    /// Sets photo `key`'s control named `name` back to what the photo starts
    /// from without an edit.
    pub fn reset_parameter(&self, key: u64, name: String) -> Result<Control> {
        let id = parameter(name)?;
        self.editor.reset(PhotoKey::from_u64(key), id)?;
        self.read(key, |c| c.photo().control(c.session().recipe(), id).into())
    }

    /// Adds a point to photo `key`'s tone curve at `x`, `y` (0 to 1), as a
    /// drag of it begins.
    pub fn curve_insert(&self, key: u64, x: f32, y: f32) -> Result<CurveInsert> {
        self.edit(key, true, |_, recipe| {
            let inserted = recipe.curve_mut().insert([x, y]);
            Ok(CurveInsert {
                index: inserted.index() as u32,
                added: matches!(inserted, Inserted::Added(_)),
                curve: curve(recipe.curve()),
            })
        })
    }

    /// Moves the curve's point `index` to `x`, `y`, kept between its
    /// neighbours, while the drag is `held`.
    pub fn curve_move(&self, key: u64, index: u32, x: f32, y: f32, held: bool) -> Result<Curve> {
        self.edit(key, held, |_, recipe| {
            let mut points = recipe.curve_mut();
            if !points.move_point(index as usize, [x, y]) {
                return Err(EditorError::NoSuchPoint { index });
            }
            Ok(curve(&points))
        })
    }

    /// Removes the curve's point `index`; its ends stay.
    pub fn curve_remove(&self, key: u64, index: u32) -> Result<Curve> {
        self.edit(key, false, |_, recipe| {
            recipe.curve_mut().remove(index as usize);
            Ok(curve(recipe.curve()))
        })
    }

    /// Puts the whole curve back to the straight line, its ends too.
    pub fn curve_reset(&self, key: u64) -> Result<Curve> {
        self.edit(key, false, |_, recipe| {
            *recipe.curve_mut() = ToneCurve::default();
            Ok(curve(recipe.curve()))
        })
    }

    /// Ends a drag of photo `key` let go without a last change as its History
    /// step.
    pub fn release(&self, key: u64) {
        self.editor.release(PhotoKey::from_u64(key));
    }

    /// Undoes photo `key`'s latest step.
    pub fn undo(&self, key: u64) -> Result<EditorState> {
        self.editor.undo(PhotoKey::from_u64(key))?;
        self.read(key, state)
    }

    /// Redoes photo `key`'s step undone last.
    pub fn redo(&self, key: u64) -> Result<EditorState> {
        self.editor.redo(PhotoKey::from_u64(key))?;
        self.read(key, state)
    }

    /// The edit session's history, while a photo is open.
    pub fn history(&self) -> Option<History> {
        self.editor.read_shown(|c| c.session().into())
    }

    /// The editor's state.
    pub fn state(&self) -> EditorState {
        self.editor.read_shown(state).unwrap_or(EditorState {
            photo: None,
            controls: Vec::new(),
            curve: None,
            history: None,
        })
    }

    /// Photo `key` with its recipe as it is now, for an export that runs
    /// later, off the main thread and after the user chose where. Refused as
    /// [`Kind::NotOpen`] once another photo has taken its place.
    pub fn snapshot(&self, key: u64) -> Result<Arc<Snapshot>> {
        Ok(Arc::new(Snapshot(
            self.editor.snapshot(PhotoKey::from_u64(key))?,
        )))
    }

    /// Saves photo `key`'s edit, as it is when the write's turn comes, at
    /// `path`: the whole recipe in RAWmakase's saved form
    /// ([`Recipe::save_to`], written whole or not at all), which leaves no
    /// unsaved changes unless the recipe changes while it is written. Saves
    /// land in the order they were asked for. Refused as [`Kind::NotOpen`],
    /// writing nothing, once another photo has taken its place. Takes as long
    /// as the write: call it off the main thread.
    pub fn save_edit(&self, key: u64, path: String) -> Result<()> {
        Ok(self
            .editor
            .save(PhotoKey::from_u64(key), |recipe| recipe.save_to(&path))??)
    }
}

/// A photo and its recipe as [`Editor::snapshot`] took them: what an export
/// writes, whatever is opened or changed before it runs.
#[derive(uniffi::Object)]
pub struct Snapshot(rawmakase_core::Snapshot);

#[uniffi::export]
impl Snapshot {
    /// Exports the photo to `path`, in the format its extension names,
    /// replacing a file there: the user chose it in the save panel, which
    /// asked. Returns its warnings, if the export had any, one to a line.
    /// Takes as long as a full-size render: call it off the main thread.
    pub fn export(&self, path: String) -> Result<Option<String>> {
        let request = ExportRequest {
            existing: Existing::Replace,
            ..ExportRequest::new(path)
        };
        let exported = self
            .0
            .photo()
            .export(self.0.recipe(), &request, Cancel::NEVER, |_| {})?;
        let notices: Vec<String> = exported.notices.iter().map(ToString::to_string).collect();
        Ok((!notices.is_empty()).then(|| notices.join("\n")))
    }
}

impl Editor {
    /// Changes photo `key`'s recipe with `change`, one History step once
    /// `held` is false.
    fn edit<T>(
        &self,
        key: u64,
        held: bool,
        change: impl FnOnce(&Photo, &mut Recipe) -> Result<T>,
    ) -> Result<T> {
        let gesture = if held {
            Gesture::Held
        } else {
            Gesture::Released
        };
        self.editor
            .edit(PhotoKey::from_u64(key), gesture, change)?
            .value
    }

    /// Reads photo `key` while it is the one shown, as an edit or Undo just
    /// left it.
    fn read<T>(&self, key: u64, read: impl FnOnce(&Current<'_>) -> T) -> Result<T> {
        Ok(self.editor.read(PhotoKey::from_u64(key), read)?)
    }
}

fn parameter(name: String) -> Result<Parameter> {
    Parameter::named(&name).ok_or(EditorError::UnknownControl { name })
}

fn state(current: &Current<'_>) -> EditorState {
    let photo = current.photo();
    let recipe = current.session().recipe();
    let metadata = photo.metadata();
    let (width, height) = current.image().output_size(recipe).unwrap_or_default();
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
        history: Some(current.session().into()),
    }
}
