//! The editor behind the window: one photo, its edit session and the render
//! thread, all on the Rust side. What an interface sends is small (a control's
//! name and value, a curve point added, moved or removed, Undo and Redo) and
//! what it gets back is the controls' state as JSON and frames as RGBA. Every
//! answer to a change carries the session's `history`: whether there is a
//! step to undo or redo, and whether the edit has changes not yet saved.
//!
//! Every edit carries a number the interface chose, and the frame it gives
//! carries it back, so the interface knows which edit a frame shows. The
//! render thread runs the library's [`RenderLoop`]: the newest edit renders
//! next, a draft first when one is due, and a frame older than the one shown
//! never reaches the interface.
#![forbid(unsafe_code)]
use rawmakase_core::{
    CacheLimits, Cancel, Context, Decode, Defaults, EditSession, Existing, ExportRequest, Frame,
    Gesture, Gpu, GpuOptions, Image, Inserted, Parameter, Photo, RawDefaults, Recipe, RenderJob,
    RenderLoop, Rendered, Renderer, ToneCurve, View,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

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
/// How long a draft stands, with no newer edit, before its frame is rendered:
/// longer than the gap between a dragged slider's changes (a frame at 60 Hz
/// is 17 ms), so that a drag goes on in drafts.
const QUIET: Duration = Duration::from_millis(50);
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
    NoPhoto,
    UnknownControl(String),
    NoSuchPoint(u32),
    /// Another photo took the place of the one asked for: while it was
    /// opening, or before a save or an export of it ran.
    Superseded,
    /// The render thread could not be started.
    Thread(String),
    /// The edit could not be written where it was to be saved.
    Write(std::io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Library(e) => write!(f, "{e:#}"),
            Self::NoPhoto => f.write_str("No photo is open"),
            Self::UnknownControl(name) => write!(f, "No control is named {name:?}"),
            Self::NoSuchPoint(index) => write!(f, "The curve has no point {index}"),
            Self::Superseded => f.write_str("Another photo was opened meanwhile"),
            Self::Thread(e) => write!(f, "The render thread could not start: {e}"),
            Self::Write(e) => write!(f, "The edit could not be saved: {e}"),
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

/// What one render is given: the photo's pixels, the edit and the view, as
/// they were when the edit was made.
pub struct Work {
    pub image: Image,
    pub recipe: Recipe,
    pub view: View,
}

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

/// What the editor sends its interface from the render thread.
pub enum Update {
    Frame {
        edit: u32,
        draft: bool,
        pixels: Pixels,
        /// The render, from the recipe to RGBA, in milliseconds.
        render_ms: f64,
    },
    Failed {
        edit: u32,
        message: String,
    },
}

/// One render, as the render thread makes it: the work's view, or its draft,
/// as RGBA. Public so that the same call can be timed without the app.
pub fn render(
    renderer: &mut Renderer,
    work: &Work,
    draft: bool,
    cancel: Cancel<'_>,
) -> rawmakase_core::Result<Pixels> {
    let (image, recipe, view) = (&work.image, &work.recipe, work.view);
    let frame = if draft {
        renderer.render_draft(image, recipe, view, cancel)?
    } else {
        renderer.render(image, recipe, view, cancel)?
    };
    Ok(frame.into())
}

struct Document {
    photo: Arc<Photo>,
    image: Image,
    /// The recipe, its History and whether it has changes not yet saved.
    session: EditSession,
    /// The recipe the photo opened with, which a control resets to.
    start: Recipe,
    /// The edit that asked for this photo, which the interface knows it by.
    asked: u32,
}

struct State {
    document: Option<Document>,
    /// The long edge the view shows the photo at; `None` until the interface
    /// says, and nothing renders before.
    max_edge: Option<u32>,
    last_edit: u32,
    /// The flag of the renders of the current photo and view.
    cancel: Arc<AtomicBool>,
    /// Counts the photos asked for, so an older open that finishes late is
    /// dropped.
    opening: u64,
}

impl State {
    /// Stops the renders made for the photo and view that are going away, and
    /// gives the next ones a flag of their own.
    fn retire_renders(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::default();
    }
}

struct Shared {
    ctx: Context,
    /// What a photo opened without an edit starts from: Adobe Default.
    defaults: Defaults,
    state: Mutex<State>,
    /// Held through each save, from its snapshot to its result: writes to one
    /// file land in the order their recipes were taken, so an older one never
    /// finishes last and leaves the file behind the edit.
    saves: Mutex<()>,
    /// The render thread's loop, which the library runs.
    renders: RenderLoop,
}

/// The render thread ends after the render it is in; nothing waits for it.
impl Drop for Shared {
    fn drop(&mut self) {
        self.renders.close();
    }
}

/// The editor. Cheap to clone; every clone is the same editor.
#[derive(Clone)]
pub struct Editor {
    shared: Arc<Shared>,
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
        let renders = RenderLoop::new().quiet(QUIET);
        let (running, renderers) = (renders.clone(), ctx.clone());
        std::thread::Builder::new()
            .name("render".into())
            .spawn(move || {
                running.run(&renderers, |rendered| {
                    sink(match rendered {
                        Rendered::Frame { tag, frame, took } => {
                            let started = Instant::now();
                            let draft = frame.is_draft();
                            let pixels = Pixels::from(frame);
                            Update::Frame {
                                edit: tag as u32,
                                draft,
                                pixels,
                                render_ms: (took + started.elapsed()).as_secs_f64() * 1000.,
                            }
                        }
                        Rendered::Failed { tag, error } => Update::Failed {
                            edit: tag as u32,
                            message: format!("{error:#}"),
                        },
                    })
                });
            })
            .map_err(|e| Error::Thread(e.to_string()))?;
        Ok(Self {
            shared: Arc::new(Shared {
                defaults: ctx.raw_defaults(&RawDefaults::default()),
                ctx,
                state: Mutex::new(State {
                    document: None,
                    max_edge: None,
                    last_edit: 0,
                    cancel: Arc::default(),
                    opening: 0,
                }),
                saves: Mutex::default(),
                renders,
            }),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Opens and decodes the photo at `path` and makes it the editor's, as edit
    /// `edit`. Takes as long as the decode: call it off the interface's thread.
    /// The photo already open stays, and keeps rendering, until this one is
    /// ready; if it cannot be opened, nothing changes. Returns the editor's
    /// state, as [`Editor::describe`].
    pub fn open(&self, path: &Path, edit: u32) -> Result<String> {
        let opening = {
            let mut state = self.state();
            state.opening += 1;
            state.opening
        };
        let ctx = &self.shared.ctx;
        let photo = ctx.open(path, Cancel::NEVER)?;
        let image = photo.decode(Decode::Full, Cancel::NEVER)?;
        let recipe = photo.starting_recipe(&self.shared.defaults)?.recipe;
        let mut state = self.state();
        if state.opening != opening {
            return Err(Error::Superseded);
        }
        state.retire_renders();
        state.document = Some(Document {
            photo: Arc::new(photo),
            image,
            start: recipe.clone(),
            session: EditSession::new(recipe),
            asked: edit,
        });
        // Edits made while this photo was opening went to the one before it. Its
        // first frame is numbered after them, so it is never taken for an older
        // one.
        let edit = edit.max(state.last_edit.saturating_add(1));
        self.submit(&mut state, edit);
        Ok(describe(&state).to_string())
    }

    /// Renders the current recipe as edit `edit`; the render thread decides
    /// whether a draft comes first.
    fn submit(&self, state: &mut State, edit: u32) {
        state.last_edit = edit;
        let (Some(document), Some(max_edge)) = (&state.document, state.max_edge) else {
            return;
        };
        self.shared.renders.submit(RenderJob {
            tag: edit.into(),
            image: document.image.clone(),
            recipe: document.session.recipe().clone(),
            view: view_at(max_edge),
            cancel: state.cancel.clone(),
        });
    }

    /// The long edge, in pixels, the view shows the photo at (0 for its full
    /// size). A new size cancels the renders of the old one.
    pub fn set_view(&self, max_edge: u32, edit: u32) {
        let mut state = self.state();
        if state.max_edge == Some(max_edge) {
            return;
        }
        state.max_edge = Some(max_edge);
        state.retire_renders();
        self.submit(&mut state, edit);
    }

    /// Changes the open photo's recipe with `change`, one History step once
    /// `held` is false, and renders it as `edit`. Returns what `change` returns,
    /// with the session's `history`.
    fn edit(
        &self,
        edit: u32,
        held: bool,
        change: impl FnOnce(&Photo, &mut Recipe) -> Result<Value>,
    ) -> Result<String> {
        let gesture = if held {
            Gesture::Held
        } else {
            Gesture::Released
        };
        let mut state = self.state();
        let document = state.document.as_mut().ok_or(Error::NoPhoto)?;
        let photo = document.photo.clone();
        let mut out = document
            .session
            .edit(gesture, |recipe| change(&photo, recipe))?;
        out["history"] = history(&document.session);
        self.submit(&mut state, edit);
        Ok(out.to_string())
    }

    /// Sets the control named `name` to `value`, in the recipe's units, while
    /// it is `held` or as it is let go. Returns the control's new state as JSON.
    pub fn set_parameter(&self, name: &str, value: f32, held: bool, edit: u32) -> Result<String> {
        let id = Parameter::named(name).ok_or_else(|| Error::UnknownControl(name.into()))?;
        self.edit(edit, held, |photo, recipe| {
            photo.set(recipe, id, value)?;
            Ok(json!(photo.control(recipe, id)))
        })
    }

    /// Sets the control named `name` back to what the photo opened with.
    pub fn reset_parameter(&self, name: &str, edit: u32) -> Result<String> {
        let id = Parameter::named(name).ok_or_else(|| Error::UnknownControl(name.into()))?;
        let start = self.document_start()?;
        self.edit(edit, false, |photo, recipe| {
            photo.set(recipe, id, photo.value(&start, id))?;
            Ok(json!(photo.control(recipe, id)))
        })
    }

    /// Adds a point to the tone curve at `x`, `y` (0 to 1), as a drag of it
    /// begins. Returns the curve, the index of the point to drag (the new one,
    /// the one already at that input, or, when the curve is full, the nearest)
    /// and whether it was added.
    pub fn curve_insert(&self, x: f32, y: f32, edit: u32) -> Result<String> {
        self.edit(edit, true, |_, recipe| {
            let inserted = recipe.curve_mut().insert([x, y]);
            Ok(json!({
                "index": inserted.index(),
                "added": matches!(inserted, Inserted::Added(_)),
                "curve": curve(recipe.curve()),
            }))
        })
    }

    /// Moves the curve's point `index` to `x`, `y`, kept between its neighbours,
    /// while the drag is `held`. Returns the curve.
    pub fn curve_move(&self, index: u32, x: f32, y: f32, held: bool, edit: u32) -> Result<String> {
        self.edit(edit, held, |_, recipe| {
            let mut points = recipe.curve_mut();
            if !points.move_point(index as usize, [x, y]) {
                return Err(Error::NoSuchPoint(index));
            }
            Ok(curve(&points))
        })
    }

    /// Removes the curve's point `index`; its ends stay. Returns the curve.
    pub fn curve_remove(&self, index: u32, edit: u32) -> Result<String> {
        self.edit(edit, false, |_, recipe| {
            recipe.curve_mut().remove(index as usize);
            Ok(curve(recipe.curve()))
        })
    }

    /// Puts the whole curve back to the straight line, its ends too. Returns
    /// the curve.
    pub fn curve_reset(&self, edit: u32) -> Result<String> {
        self.edit(edit, false, |_, recipe| {
            *recipe.curve_mut() = ToneCurve::default();
            Ok(curve(recipe.curve()))
        })
    }

    /// Ends a drag let go without a last change as its History step. Returns
    /// the session's `history`.
    pub fn release(&self) -> Result<String> {
        let mut state = self.state();
        let document = state.document.as_mut().ok_or(Error::NoPhoto)?;
        document.session.release();
        Ok(history(&document.session).to_string())
    }

    /// Undoes the latest step and renders the recipe as `edit`. Returns the
    /// editor's state, as [`Editor::describe`].
    pub fn undo(&self, edit: u32) -> Result<String> {
        self.step(edit, EditSession::undo)
    }

    /// Redoes the step undone last and renders the recipe as `edit`. Returns
    /// the editor's state, as [`Editor::describe`].
    pub fn redo(&self, edit: u32) -> Result<String> {
        self.step(edit, EditSession::redo)
    }

    fn step(&self, edit: u32, step: fn(&mut EditSession) -> bool) -> Result<String> {
        let mut state = self.state();
        let document = state.document.as_mut().ok_or(Error::NoPhoto)?;
        if step(&mut document.session) {
            self.submit(&mut state, edit);
        }
        Ok(describe(&state).to_string())
    }

    /// The recipe the open photo opened with.
    fn document_start(&self) -> Result<Recipe> {
        let state = self.state();
        let document = state.document.as_ref().ok_or(Error::NoPhoto)?;
        Ok(document.start.clone())
    }

    /// The editor's state as JSON: the photo, its controls, its curve and the
    /// number of the newest edit; no photo, controls or curve while none is open.
    pub fn describe(&self) -> String {
        describe(&self.state()).to_string()
    }

    /// Exports the photo opened as edit `asked`, with its recipe as it is now,
    /// to `out`, in the format its extension names, replacing a file there:
    /// the user chose it in the save dialog, which asked. The photo is named
    /// when Export is pressed, before its dialog: once another has taken its
    /// place, the export is refused as [`Error::Superseded`]. Takes as long as
    /// a full-size render: call it off the interface's thread. Returns what
    /// the export says of the file, as text for the interface, one notice to
    /// a line, if anything.
    pub fn export(&self, asked: u32, out: &Path) -> Result<Option<String>> {
        let (photo, recipe) = self.document(asked)?;
        let request = ExportRequest {
            existing: Existing::Replace,
            ..ExportRequest::new(out)
        };
        let exported = photo.export(&recipe, &request, Cancel::NEVER, |_| {})?;
        let notices: Vec<String> = exported.notices.iter().map(ToString::to_string).collect();
        Ok((!notices.is_empty()).then(|| notices.join("\n")))
    }

    /// The photo opened as edit `asked` and its recipe as it is now; refused
    /// once another photo has taken its place.
    fn document(&self, asked: u32) -> Result<(Arc<Photo>, Recipe)> {
        let state = self.state();
        let document = state.document.as_ref().ok_or(Error::NoPhoto)?;
        if document.asked != asked {
            return Err(Error::Superseded);
        }
        Ok((document.photo.clone(), document.session.recipe().clone()))
    }

    /// Saves the edit of the photo opened as edit `asked`, as it is when the
    /// write's turn comes, at `path`: the whole recipe in RAWmakase's saved
    /// form ([`Recipe::to_json`]), which leaves no unsaved changes unless the
    /// recipe changes while it is written. The
    /// photo is named when Save is pressed, before its dialog: once another
    /// has taken its place, the save is refused as [`Error::Superseded`] and
    /// writes nothing. A save waits for one already writing. Takes as long as
    /// the write: call it off the interface's thread. Returns the session's
    /// `history`.
    pub fn save_edit(&self, asked: u32, path: &Path) -> Result<String> {
        self.save_with(asked, path, |recipe, path| {
            std::fs::write(path, recipe.to_json())
        })
    }

    /// Saves the recipe of the photo opened as edit `asked` as a RAWmakase
    /// preset at `path`, for other photos to start from and for `rawmakase
    /// render --recipe`: not the whole edit, and no save of it.
    pub fn save_as_preset(&self, asked: u32, path: &Path) -> Result<()> {
        let (photo, recipe) = self.document(asked)?;
        Ok(photo.save_as_preset(&recipe, path)?)
    }

    /// [`Editor::save_edit`], writing with `write`: for a test to hold a
    /// write while another save begins.
    #[doc(hidden)]
    pub fn save_with(
        &self,
        asked: u32,
        path: &Path,
        write: impl FnOnce(&Recipe, &Path) -> std::io::Result<()>,
    ) -> Result<String> {
        let _ordered = self.shared.saves.lock().unwrap_or_else(|e| e.into_inner());
        let (save, recipe) = {
            let mut state = self.state();
            let document = state.document.as_mut().ok_or(Error::NoPhoto)?;
            if document.asked != asked {
                return Err(Error::Superseded);
            }
            let save = document.session.begin_save();
            // Saved as asked even with nothing unsaved: it is another file.
            let recipe = save
                .as_ref()
                .map_or_else(|| document.session.recipe().clone(), |s| s.recipe().clone());
            (save, recipe)
        };
        let written = write(&recipe, path);
        let mut state = self.state();
        let document = state.document.as_mut().ok_or(Error::NoPhoto)?;
        // A save of a photo since replaced counts for nothing in the new one's
        // session.
        if let Some(save) = save {
            let result = written.as_ref().map(|_| ()).map_err(ToString::to_string);
            document.session.finish_save(save, result);
        }
        written.map_err(Error::Write)?;
        Ok(history(&document.session).to_string())
    }
}

fn describe(state: &State) -> Value {
    let Some(document) = &state.document else {
        return json!({ "photo": null, "controls": [], "curve": null, "history": null });
    };
    let photo = &document.photo;
    let recipe = document.session.recipe();
    let metadata = photo.metadata();
    let (width, height) = document.image.output_size(recipe).unwrap_or_default();
    let stats = document.image.stats();
    let controls: Vec<Value> = CONTROLS
        .iter()
        .filter_map(|name| Parameter::named(name))
        .map(|id| json!(photo.control(recipe, id)))
        .collect();
    json!({
        "photo": {
            "asked": document.asked,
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
        "history": history(&document.session),
        "edit": state.last_edit,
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
