//! The editor behind the window: the library's [`rawmakase_core::Editor`],
//! with what this app adds to it. The library holds the photo, its decode, its
//! edit session and the renders of what is shown, numbers the revisions frames
//! carry, and keeps opens and saves in order. This module builds the context
//! from the app's folders, runs the render thread, and turns each operation
//! into what the interface sends (a control's name and value, a curve point
//! added, moved or removed, Undo and Redo) and gets back (the controls' state
//! as JSON, frames as RGBA). Every answer to a change carries the session's
//! `history` (whether there is a step to undo or redo, and whether the edit has
//! changes not yet saved) and the `revision` its frames carry.
//!
//! Every call about a photo names it by the key it was opened as (`photo.key`
//! in [`Editor::describe`]). One naming a photo another has replaced is
//! refused, as the library's [`ErrorKind::NotOpen`] or this module's
//! [`Error::Superseded`], and changes nothing.
#![forbid(unsafe_code)]
use rawmakase_core::{
    CacheLimits, Context, Current, Defaults, EditSession, ErrorKind, Existing, ExportRequest,
    Frame, Gesture, Gpu, GpuOptions, Inserted, Parameter, PhotoKey, RawDefaults, Rendered,
    ToneCurve, View,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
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
pub struct Config {
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    /// What the cache's entries belong to: the app's build.
    pub build_id: String,
    /// The folder of DirectX 12's shader compiler, `dxcompiler.dll`, on
    /// Windows: the addon's own, where an app would ship it. Without the file
    /// there, DirectX 12 compiles with Windows' FXC.
    pub dxc_dir: Option<PathBuf>,
    /// Whether frames render on the GPU, where there is one; the measures
    /// compare it with the CPU.
    pub gpu: bool,
}

/// What the editor refuses, besides what the library reports.
#[derive(Debug)]
pub enum Error {
    Library(rawmakase_core::Error),
    UnknownControl(String),
    NoSuchPoint(u32),
    /// Another photo took the place of the one named after the library
    /// answered for it, before its state was read for the interface.
    Superseded,
    /// The render thread could not be started.
    Thread(String),
}

impl Error {
    /// Whether the call came too late to matter: its open was superseded, or
    /// the photo it names was replaced. It changed nothing, and an interface
    /// says nothing of it.
    pub fn is_too_late(&self) -> bool {
        match self {
            Self::Superseded => true,
            Self::Library(e) => matches!(e.kind(), ErrorKind::Cancelled | ErrorKind::NotOpen),
            _ => false,
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Library(e) => write!(f, "{e:#}"),
            Self::UnknownControl(name) => write!(f, "No control is named {name:?}"),
            Self::NoSuchPoint(index) => write!(f, "The curve has no point {index}"),
            Self::Superseded => f.write_str("Another photo was opened meanwhile"),
            Self::Thread(e) => write!(f, "The render thread could not start: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rawmakase_core::Error> for Error {
    fn from(e: rawmakase_core::Error) -> Self {
        Self::Library(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Rendered pixels on their way to the window.
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Whether the GPU rendered them.
    pub gpu: bool,
}

impl From<Frame> for Pixels {
    fn from(frame: Frame) -> Self {
        Self {
            width: frame.width(),
            height: frame.height(),
            gpu: frame.on_gpu(),
            rgba: frame.into_rgba8(),
        }
    }
}

/// What the editor sends its interface from the render thread. `revision` is
/// the one the change that asked for the frame answered with.
pub enum Update {
    Frame {
        revision: u64,
        draft: bool,
        pixels: Pixels,
        /// The render, from the recipe to RGBA, in milliseconds.
        render_ms: f64,
    },
    Failed {
        revision: u64,
        message: String,
    },
}

/// The editor. Cheap to clone; every clone is the same editor. The render
/// thread ends after the last clone is dropped.
#[derive(Clone)]
pub struct Editor {
    editor: rawmakase_core::Editor,
    /// What a photo starts from: Adobe Default.
    defaults: Defaults,
}

impl Editor {
    /// An editor that sends its frames to `sink`, on its render thread.
    pub fn new(config: Config, mut sink: impl FnMut(Update) + Send + 'static) -> Result<Self> {
        // The GPU of the backend this target turns on (Cargo.toml), as the
        // library opens it by default, but for the compiler's folder.
        let gpu = match config.gpu {
            true => Gpu::Open(GpuOptions {
                dxc_dir: config.dxc_dir,
                ..GpuOptions::default()
            }),
            false => Gpu::Off,
        };
        let ctx = Context::builder()
            .data_dirs([&config.data_dir])
            .cache(&config.cache_dir, CacheLimits::default(), config.build_id)
            .gpu(gpu)
            .build()?;
        let (editor, renders) = rawmakase_core::Editor::new(&ctx);
        std::thread::Builder::new()
            .name("render".into())
            .spawn(move || {
                renders.run(|rendered| {
                    sink(match rendered {
                        Rendered::Frame { tag, frame, took } => {
                            let started = Instant::now();
                            let draft = frame.is_draft();
                            let pixels = Pixels::from(frame);
                            Update::Frame {
                                revision: tag,
                                draft,
                                pixels,
                                render_ms: (took + started.elapsed()).as_secs_f64() * 1000.,
                            }
                        }
                        Rendered::Failed { tag, error } => Update::Failed {
                            revision: tag,
                            message: format!("{error:#}"),
                        },
                    })
                })
            })
            .map_err(|e| Error::Thread(e.to_string()))?;
        Ok(Self {
            defaults: ctx.raw_defaults(&RawDefaults::default()),
            editor,
        })
    }

    /// Names the photo about to be opened, where the user chose it: a photo
    /// asked for later supersedes it, and stops its decode.
    pub fn ask(&self) -> PhotoKey {
        self.editor.ask()
    }

    /// Opens and decodes the photo at `path` as photo `key`, from [`Editor::ask`],
    /// and makes it the one shown. Takes as long as the decode: call it off
    /// the interface's thread. The photo shown stays, and keeps rendering,
    /// until this one is ready; if it can't be opened, or was superseded,
    /// nothing changes. Returns the editor's state, as [`Editor::describe`],
    /// with `revision`, the first of this photo's frames (a frame of a lower
    /// one is of the photo before), and `note`, what the defaults could not
    /// do for it, if anything.
    ///
    /// The photo replaced is let go of with its edit: this example has no
    /// prompt for unsaved changes.
    pub fn open(&self, key: PhotoKey, path: &Path) -> Result<Value> {
        let opened = self.editor.open(key, path, &self.defaults, None)?;
        let mut state = self.shown(key, describe)?;
        state["revision"] = opened.revision.into();
        state["note"] = opened.note.into();
        Ok(state)
    }

    /// The long edge, in pixels, the view shows the photo at (0 for its full
    /// size). A new size cancels the renders of the old one.
    pub fn set_view(&self, max_edge: u32) {
        self.editor.set_view(view_at(max_edge));
    }

    /// Sets the control named `name` of photo `key` to `value`, in the
    /// recipe's units, while it is `held` or as it is let go. Returns the
    /// control's new state.
    pub fn set_parameter(
        &self,
        key: PhotoKey,
        name: &str,
        value: f32,
        held: bool,
    ) -> Result<Value> {
        let id = parameter(name)?;
        let (control, revision) = self.editor.edit(key, gesture(held), |photo, recipe| {
            photo.set(recipe, id, value)?;
            Ok::<_, Error>(json!(photo.control(recipe, id)))
        })?;
        self.answer(key, control?, revision)
    }

    /// Sets the control named `name` of photo `key` back to what the photo
    /// starts from.
    pub fn reset_parameter(&self, key: PhotoKey, name: &str) -> Result<Value> {
        let id = parameter(name)?;
        let revision = self.editor.reset(key, id)?;
        let control = self.shown(key, |c| json!(c.photo().control(c.session().recipe(), id)))?;
        self.answer(key, control, revision)
    }

    /// Adds a point to photo `key`'s tone curve at `x`, `y` (0 to 1), as a
    /// drag of it begins. Returns the curve, the index of the point to drag
    /// (the new one, the one already at that input, or, when the curve is
    /// full, the nearest) and whether it was added.
    pub fn curve_insert(&self, key: PhotoKey, x: f32, y: f32) -> Result<Value> {
        let (added, revision) = self.editor.edit(key, Gesture::Held, |_, recipe| {
            let inserted = recipe.curve_mut().insert([x, y]);
            json!({
                "index": inserted.index(),
                "added": matches!(inserted, Inserted::Added(_)),
                "curve": curve(recipe.curve()),
            })
        })?;
        self.answer(key, added, revision)
    }

    /// Moves point `index` of photo `key`'s curve to `x`, `y`, kept between
    /// its neighbours, while the drag is `held`. Returns the curve.
    pub fn curve_move(
        &self,
        key: PhotoKey,
        index: u32,
        x: f32,
        y: f32,
        held: bool,
    ) -> Result<Value> {
        let (moved, revision) = self.editor.edit(key, gesture(held), |_, recipe| {
            let mut points = recipe.curve_mut();
            match points.move_point(index as usize, [x, y]) {
                true => Ok(curve(&points)),
                false => Err(Error::NoSuchPoint(index)),
            }
        })?;
        self.answer(key, moved?, revision)
    }

    /// Removes point `index` of photo `key`'s curve; its ends stay. Returns
    /// the curve.
    pub fn curve_remove(&self, key: PhotoKey, index: u32) -> Result<Value> {
        let (removed, revision) = self.editor.edit(key, Gesture::Released, |_, recipe| {
            recipe.curve_mut().remove(index as usize);
            curve(recipe.curve())
        })?;
        self.answer(key, removed, revision)
    }

    /// Puts photo `key`'s whole curve back to the straight line, its ends
    /// too. Returns the curve.
    pub fn curve_reset(&self, key: PhotoKey) -> Result<Value> {
        let (reset, revision) = self.editor.edit(key, Gesture::Released, |_, recipe| {
            *recipe.curve_mut() = ToneCurve::default();
            curve(recipe.curve())
        })?;
        self.answer(key, reset, revision)
    }

    /// Ends a drag on photo `key` let go without a last change as its
    /// History step. Returns the session's `history`.
    pub fn release(&self, key: PhotoKey) -> Result<Value> {
        self.editor.release(key);
        self.shown(key, |c| history(c.session()))
    }

    /// Undoes photo `key`'s latest step. Returns the editor's state, as
    /// [`Editor::describe`], with the `revision` that shows it when there was
    /// a step.
    pub fn undo(&self, key: PhotoKey) -> Result<Value> {
        let revision = self.editor.undo(key)?;
        self.stepped(key, revision)
    }

    /// Redoes the step of photo `key` undone last, as [`Editor::undo`].
    pub fn redo(&self, key: PhotoKey) -> Result<Value> {
        let revision = self.editor.redo(key)?;
        self.stepped(key, revision)
    }

    fn stepped(&self, key: PhotoKey, revision: Option<u64>) -> Result<Value> {
        let mut state = self.shown(key, describe)?;
        if let Some(revision) = revision {
            state["revision"] = revision.into();
        }
        Ok(state)
    }

    /// The editor's state: the photo, its controls, its curve and its
    /// session's history; no photo, controls or curve while none is open.
    pub fn describe(&self) -> Value {
        self.editor.read(describe).unwrap_or_else(
            || json!({ "photo": null, "controls": [], "curve": null, "history": null }),
        )
    }

    /// Exports photo `key`, with its recipe as it is now, to `out`, in the
    /// format its extension names, replacing a file there: the user chose it
    /// in the save dialog, which asked. Takes as long as a full-size render:
    /// call it off the interface's thread. Returns what the export says of
    /// the file, as text for the interface, one notice to a line, if anything.
    pub fn export(&self, key: PhotoKey, out: &Path) -> Result<Option<String>> {
        let snapshot = self.editor.snapshot(key)?;
        let request = ExportRequest {
            existing: Existing::Replace,
            ..ExportRequest::new(out)
        };
        let exported = snapshot.photo().export(
            snapshot.recipe(),
            &request,
            rawmakase_core::Cancel::NEVER,
            |_| {},
        )?;
        let notices: Vec<String> = exported.notices.iter().map(ToString::to_string).collect();
        Ok((!notices.is_empty()).then(|| notices.join("\n")))
    }

    /// Saves photo `key`'s edit, as it is when the write's turn comes, at
    /// `path`: the whole recipe in RAWmakase's saved form
    /// ([`Recipe::save_to`](rawmakase_core::Recipe::save_to), written whole or
    /// not at all), which leaves no unsaved changes unless the recipe changes
    /// while it is written. Takes as long as the write: call it off the
    /// interface's thread. Returns the session's `history`.
    pub fn save_edit(&self, key: PhotoKey, path: &Path) -> Result<Value> {
        self.editor.save(key, |recipe| recipe.save_to(path))??;
        self.shown(key, |c| history(c.session()))
    }

    /// Saves photo `key`'s recipe as a RAWmakase preset at `path`, for other
    /// photos to start from and for `rawmakase render --recipe`: not the
    /// whole edit, and no save of it.
    pub fn save_as_preset(&self, key: PhotoKey, path: &Path) -> Result<()> {
        let snapshot = self.editor.snapshot(key)?;
        Ok(snapshot.photo().save_as_preset(snapshot.recipe(), path)?)
    }

    /// Reads photo `key` with `read`, while it is the one shown.
    fn shown<T>(&self, key: PhotoKey, read: impl FnOnce(&Current<'_>) -> T) -> Result<T> {
        self.editor
            .read(|current| (current.key() == key).then(|| read(current)))
            .flatten()
            .ok_or(Error::Superseded)
    }

    /// The answer to a change of photo `key`: `out`, with the session's
    /// `history` and the `revision` that shows the change.
    fn answer(&self, key: PhotoKey, mut out: Value, revision: u64) -> Result<Value> {
        out["history"] = self.shown(key, |c| history(c.session()))?;
        out["revision"] = revision.into();
        Ok(out)
    }
}

fn parameter(name: &str) -> Result<Parameter> {
    Parameter::named(name).ok_or_else(|| Error::UnknownControl(name.into()))
}

fn gesture(held: bool) -> Gesture {
    match held {
        true => Gesture::Held,
        false => Gesture::Released,
    }
}

fn describe(current: &Current<'_>) -> Value {
    let photo = current.photo();
    let recipe = current.session().recipe();
    let metadata = photo.metadata();
    let (width, height) = current.image().output_size(recipe).unwrap_or_default();
    let stats = current.image().stats();
    let controls: Vec<Value> = CONTROLS
        .iter()
        .filter_map(|name| Parameter::named(name))
        .map(|id| json!(photo.control(recipe, id)))
        .collect();
    json!({
        "photo": {
            "key": current.key().get(),
            "path": photo.path().to_string_lossy(),
            "name": photo.path().file_name().map(|name| name.to_string_lossy()),
            "camera": format!("{} {}", metadata.make, metadata.model).trim(),
            "width": width,
            "height": height,
            "clippedSamples": stats.clipped_samples,
            "highestLevel": stats.highest_level,
        },
        "controls": controls,
        "curve": curve(recipe.curve()),
        "history": history(current.session()),
    })
}

/// What the interface shows of the session: whether Undo and Redo have a step,
/// and whether the edit has changes not yet saved.
fn history(session: &EditSession) -> Value {
    json!({
        "canUndo": session.can_undo(),
        "canRedo": session.can_redo(),
        "unsaved": session.has_unsaved_changes(),
    })
}

/// The tone curve for drawing: its points, and `[input, output]` at evenly
/// spaced inputs from 0 to 1, as the library evaluates it.
fn curve(curve: &ToneCurve) -> Value {
    json!({ "points": curve.points, "samples": curve.sampled(CURVE_SAMPLES) })
}

/// The library's view of the whole photo within `max_edge` pixels, as the
/// interface sends it: 0 for its full size.
pub fn view_at(max_edge: u32) -> View {
    match max_edge {
        0 => View::Full,
        edge => View::Fit(edge),
    }
}
