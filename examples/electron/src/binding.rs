//! The Node addon: the editor's operations as functions JavaScript calls, and
//! its frames as calls back into JavaScript.
//!
//! Quick operations run on the calling (JavaScript) thread: they change the
//! recipe and hand the render to the editor's own thread. Opening, saving and
//! exporting take as long as a decode, a write or a full-size render, so they
//! run on Node's thread pool and return promises. A photo is named by its key
//! (`photo.key` in the editor's state), a JavaScript number.
use crate::editor::{self, Config, Editor, Update};
use napi::bindgen_prelude::{AsyncTask, Buffer, Function};
use napi::threadsafe_function::ThreadsafeFunctionCallMode;
use napi::{Env, Status, Task};
use napi_derive::napi;
use rawmakase_core::PhotoKey;
use std::path::PathBuf;

/// An editor error for JavaScript: its message, and as its `code` what the caller
/// may act on (`InvalidArg` for a value or file the editor refuses, `Cancelled`
/// for a call that came too late: an open superseded by a later one, or a
/// change of a photo another has replaced, which changed nothing).
fn js_error(error: editor::Error) -> napi::Error {
    use rawmakase_core::ErrorKind;
    let status = match &error {
        _ if error.is_too_late() => Status::Cancelled,
        editor::Error::Library(e) => match e.kind() {
            ErrorKind::Invalid | ErrorKind::Unsupported | ErrorKind::Missing(_) => {
                Status::InvalidArg
            }
            _ => Status::GenericFailure,
        },
        _ => Status::InvalidArg,
    };
    napi::Error::new(status, error.to_string())
}

/// The editor's answer as JSON for the page.
fn js(answer: editor::Result<serde_json::Value>) -> napi::Result<String> {
    answer.map(|value| value.to_string()).map_err(js_error)
}

/// The key JavaScript carries as a number.
fn key(key: i64) -> PhotoKey {
    PhotoKey::from_u64(key as u64)
}

/// Where the app keeps RAWmakase's data.
#[napi(object)]
pub struct Folders {
    pub data_dir: String,
    pub cache_dir: String,
    pub build_id: String,
    /// The folder DirectX 12's shader compiler is looked for in, on Windows.
    pub dxc_dir: Option<String>,
    /// Whether frames render on the GPU, where there is one.
    pub gpu: bool,
}

/// A rendered frame, or a render's failure, as JavaScript receives it.
#[napi(object)]
pub struct Rendered {
    /// The revision this shows, as the change that asked for it answered.
    pub revision: i64,
    /// Whether this is a draft, with the frame to follow.
    pub draft: bool,
    pub width: u32,
    pub height: u32,
    /// The render on the Rust side, in milliseconds.
    pub render_ms: f64,
    /// Whether the GPU rendered it.
    pub gpu: bool,
    /// RGBA, 8 bits a channel; absent when the render failed.
    pub pixels: Option<Buffer>,
    pub error: Option<String>,
}

#[napi]
pub struct Addon {
    editor: Editor,
}

#[napi]
impl Addon {
    /// An editor that calls `on_rendered` for every frame.
    #[napi(constructor)]
    pub fn new(folders: Folders, on_rendered: Function<'_, Rendered, ()>) -> napi::Result<Self> {
        let rendered = on_rendered
            .build_threadsafe_function::<Rendered>()
            .callee_handled::<false>()
            // The render thread holding it doesn't keep Node running.
            .weak::<true>()
            .build()?;
        let config = Config {
            data_dir: folders.data_dir.into(),
            cache_dir: folders.cache_dir.into(),
            build_id: folders.build_id,
            dxc_dir: folders.dxc_dir.map(Into::into),
            gpu: folders.gpu,
        };
        let editor = Editor::new(config, move |update| {
            let message = match update {
                Update::Frame {
                    revision,
                    draft,
                    pixels,
                    render_ms,
                } => Rendered {
                    revision: revision as i64,
                    draft,
                    width: pixels.width,
                    height: pixels.height,
                    render_ms,
                    gpu: pixels.gpu,
                    pixels: Some(pixels.rgba.into()),
                    error: None,
                },
                Update::Failed { revision, message } => Rendered {
                    revision: revision as i64,
                    draft: false,
                    width: 0,
                    height: 0,
                    render_ms: 0.,
                    gpu: false,
                    pixels: None,
                    error: Some(message),
                },
            };
            rendered.call(message, ThreadsafeFunctionCallMode::NonBlocking);
        })
        .map_err(js_error)?;
        Ok(Self { editor })
    }

    /// Opens a photo; resolves with the editor's state as JSON. The photo is
    /// asked for now, on JavaScript's thread, so opens land in the order
    /// they were called.
    #[napi]
    pub fn open(&self, path: String) -> AsyncTask<Open> {
        AsyncTask::new(Open {
            editor: self.editor.clone(),
            key: self.editor.ask(),
            path: path.into(),
        })
    }

    #[napi]
    pub fn set_view(&self, max_edge: u32) {
        self.editor.set_view(max_edge);
    }

    #[napi]
    pub fn set_parameter(
        &self,
        photo: i64,
        name: String,
        value: f64,
        held: bool,
    ) -> napi::Result<String> {
        js(self
            .editor
            .set_parameter(key(photo), &name, value as f32, held))
    }

    #[napi]
    pub fn reset_parameter(&self, photo: i64, name: String) -> napi::Result<String> {
        js(self.editor.reset_parameter(key(photo), &name))
    }

    #[napi]
    pub fn curve_insert(&self, photo: i64, x: f64, y: f64) -> napi::Result<String> {
        js(self.editor.curve_insert(key(photo), x as f32, y as f32))
    }

    #[napi]
    pub fn curve_move(
        &self,
        photo: i64,
        index: u32,
        x: f64,
        y: f64,
        held: bool,
    ) -> napi::Result<String> {
        js(self
            .editor
            .curve_move(key(photo), index, x as f32, y as f32, held))
    }

    #[napi]
    pub fn curve_remove(&self, photo: i64, index: u32) -> napi::Result<String> {
        js(self.editor.curve_remove(key(photo), index))
    }

    #[napi]
    pub fn curve_reset(&self, photo: i64) -> napi::Result<String> {
        js(self.editor.curve_reset(key(photo)))
    }

    #[napi]
    pub fn release(&self, photo: i64) -> napi::Result<String> {
        js(self.editor.release(key(photo)))
    }

    #[napi]
    pub fn undo(&self, photo: i64) -> napi::Result<String> {
        js(self.editor.undo(key(photo)))
    }

    #[napi]
    pub fn redo(&self, photo: i64) -> napi::Result<String> {
        js(self.editor.redo(key(photo)))
    }

    #[napi]
    pub fn describe(&self) -> String {
        self.editor.describe().to_string()
    }

    /// Saves the edit of photo `photo`; resolves with the session's history.
    #[napi]
    pub fn save_edit(&self, path: String, photo: i64) -> AsyncTask<SaveEdit> {
        AsyncTask::new(SaveEdit {
            editor: self.editor.clone(),
            path: path.into(),
            key: key(photo),
        })
    }

    /// Exports photo `photo`; resolves with what the export has to say, if
    /// anything.
    #[napi]
    pub fn export(&self, path: String, photo: i64) -> AsyncTask<Export> {
        AsyncTask::new(Export {
            editor: self.editor.clone(),
            path: path.into(),
            key: key(photo),
        })
    }
}

pub struct Open {
    editor: Editor,
    key: PhotoKey,
    path: PathBuf,
}

impl Task for Open {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> napi::Result<String> {
        js(self.editor.open(self.key, &self.path))
    }

    fn resolve(&mut self, _env: Env, state: String) -> napi::Result<String> {
        Ok(state)
    }
}

pub struct Export {
    editor: Editor,
    path: PathBuf,
    key: PhotoKey,
}

impl Task for Export {
    type Output = Option<String>;
    type JsValue = Option<String>;

    fn compute(&mut self) -> napi::Result<Option<String>> {
        self.editor.export(self.key, &self.path).map_err(js_error)
    }

    fn resolve(&mut self, _env: Env, note: Option<String>) -> napi::Result<Option<String>> {
        Ok(note)
    }
}

pub struct SaveEdit {
    editor: Editor,
    path: PathBuf,
    key: PhotoKey,
}

impl Task for SaveEdit {
    type Output = String;
    type JsValue = String;

    fn compute(&mut self) -> napi::Result<String> {
        js(self.editor.save_edit(self.key, &self.path))
    }

    fn resolve(&mut self, _env: Env, history: String) -> napi::Result<String> {
        Ok(history)
    }
}
