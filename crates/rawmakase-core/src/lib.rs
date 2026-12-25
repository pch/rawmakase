//! RAWmakase as a library: open, decode, edit, render and export photos as
//! RAWmakase does, without the desktop app. The guide is `docs/embedding.md`;
//! the plan it is built by is `docs/embedding-plan.md`.
//!
//! One photo, start to finish: what is here, and what was left until an app
//! asks for it, is in the guide. Nothing here is stable before 1.0.
//!
//! ```no_run
//! # #[cfg(feature = "export")] {
//! use rawmakase_core::{
//!     CacheLimits, Cancel, Context, Decode, ExportRequest, Parameter, RawDefaults, View,
//! };
//!
//! let ctx = Context::builder()
//!     .data_dirs(["/app/data"])
//!     .cache("/app/cache", CacheLimits::default(), "my-app 1.0 (build 42)")
//!     .build()?;
//!
//! // What a photo without an edit starts from: Adobe Default here.
//! let defaults = ctx.raw_defaults(&RawDefaults::default());
//!
//! let photo = ctx.open("photo.dng", Cancel::NEVER)?;
//! let mut recipe = photo.starting_recipe(&defaults)?.recipe;
//! photo.set(&mut recipe, Parameter::Temperature, 5200.)?; // white balance follows
//! recipe.curve_mut().insert([0.25, 0.2]); // the point curve, by its own methods
//!
//! let image = photo.decode(Decode::Full, Cancel::NEVER)?; // reads the file again
//! let frame = ctx.render(&image, &recipe, View::Fit(2048), Cancel::NEVER)?;
//! let rgba = frame.rgba8();
//!
//! let exported = photo.export(&recipe, &ExportRequest::new("photo.jpg"), Cancel::NEVER, |_| {})?;
//! for notice in &exported.notices {
//!     eprintln!("photo.jpg: {notice}");
//! }
//! # let _ = rgba;
//! # }
//! # Ok::<(), rawmakase_core::Error>(())
//! ```
//!
//! # The parts
//!
//! - **Handles of the library's own** for what an app does things with: a
//!   [`Photo`], a decoded [`Image`], a [`Renderer`] and its [`Frame`]s, a
//!   [`Preset`], a [`Profile`]. The crates' own types are not shown through
//!   them.
//! - **The edit, changed by the library's rules.** A [`Recipe`] is the
//!   library's type over the model's: a slider is set with [`Photo::set`],
//!   so what depends on it follows, and the point curve with
//!   [`ToneCurve`]'s `insert`, `move_point` and `remove`. A photo's
//!   [`Metadata`] and the export's `ExportSettings` are plain values.
//! - **AI Denoise** (the `ai-denoise` feature): an `AiDenoise` service the
//!   context makes and the app owns, which an export of an edit with AI
//!   Denoise on runs.
//! - **AI Upscale** (the `ai-upscale` feature): an `AiUpscale` service the
//!   context makes and the app owns, which an export of an edit with AI
//!   Upscale on runs.
//! - **An edit session** (the `edit` feature, on by default): an
//!   `EditSession` holds a recipe while it is edited, with its History for
//!   Undo and Redo and whether it has changes not yet saved, over the same
//!   changes.
//!
//! Every RAWmakase type the library's items name is one an app names from
//! the library, never a type of a crate under it. Third-party types show
//! where the re-exported
//! values carry them (`ToneCurve::validate`'s `anyhow::Result`, `serde`'s
//! traits on the plain values).
//! - **A [`Context`]**, which holds the configuration and is where
//!   operations start.
//!
//! # Configuration
//!
//! RAWmakase's code in the library reads no environment variable and starts
//! no program to configure itself: what it needs is given to the
//! [`Context`]. (`scripts/ambient.py` checks that the crates under it look
//! nothing up either.)
//!
//! # Errors
//!
//! Every operation returns [`Error`], whose [`ErrorKind`] says what happened
//! for the kinds a caller treats differently: cancelled, unsupported,
//! missing, changed, exists, invalid, or anything else. Its message is the
//! chain of causes, printed with `{:#}`.
//!
//! # Threads
//!
//! Everything is synchronous. [`Context`], [`Photo`], [`Image`] and
//! [`Error`] are `Send` and `Sync`; a [`Renderer`] is `Send` and belongs to
//! the one thread that renders. Long operations take a [`Cancel`], and one
//! that was cancelled returns [`ErrorKind::Cancelled`]. Pixel work runs on
//! rayon's pool. The worker threads the library starts are AI Denoise's worker
//! (the `ai-denoise` feature, owned and stopped by `AiDenoise`) and AI
//! Upscale's worker (the `ai-upscale` feature, owned and stopped by
//! `AiUpscale`).
//!
//! An editor that renders while its controls move runs a [`RenderLoop`] on
//! its render thread and submits each edit to it: the one waiting is
//! replaced, the running one finishes and shows, a draft comes first when
//! [`Renderer::draft_due`] asks for one, and a frame older than the one shown
//! is never given to it.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[cfg(feature = "ai-denoise")]
mod ai_denoise;
#[cfg(feature = "ai-upscale")]
mod ai_upscale;
mod context;
mod defaults;
mod edit;
#[cfg(feature = "edit")]
mod editor;
mod error;
#[cfg(feature = "export")]
mod export;
#[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
mod gpu;
mod image;
mod info;
mod mailbox;
mod photo;
mod recipe;
mod render;
mod render_loop;
#[cfg(feature = "edit")]
mod session;

#[cfg(feature = "ai-denoise")]
pub use ai_denoise::AiDenoise;
#[cfg(feature = "ai-upscale")]
pub use ai_upscale::AiUpscale;
pub use context::{CacheLimits, Context, ContextBuilder};
pub use defaults::{CameraDefault, DefaultChoice, Defaults, RawDefaults, StyleDefault};
pub use edit::{Applied, Control, Film, GuidedUpright, Parameter, Preset, Scale, UprightIssue};
#[cfg(feature = "edit")]
pub use editor::{Closed, Current, Edited, Editor, Opened, PhotoKey, Renders, Snapshot};
pub use error::{Error, ErrorKind, Missing, Result};
#[cfg(feature = "export")]
pub use export::{Existing, ExportRequest, ExportSettings, Exported, Notice};
#[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
pub use gpu::{Gpu, GpuBackend, GpuOptions};
pub use image::{DecodeStats, Image};
pub use info::{Metadata, Profile};
pub use photo::{Decode, Photo, Started};
/// The values an [`ExportSettings`]'s fields take.
#[cfg(feature = "export")]
pub use rawmakase_interop::export_settings::Include;
#[cfg(feature = "export")]
pub use rawmakase_model::color::OutputSpace;
#[cfg(feature = "export")]
pub use rawmakase_model::color::hdr_output::{HdrGamut, HdrOutput, HdrTransfer};
#[cfg(feature = "export")]
pub use rawmakase_model::model::hdr::SdrRenditionMode;
pub use recipe::{CurveMut, Recipe};
pub use render::{Frame, Renderer, View};
pub use render_loop::{RenderJob, RenderLoop, Rendered};
#[cfg(feature = "edit")]
pub use session::{EditSession, Gesture, Save};
/// wgpu, whose instance flags, power preference and adapter description the
/// GPU's options and [`Context::gpu_adapter`] name.
#[cfg(any(feature = "gpu-metal", feature = "gpu-vulkan", feature = "gpu-dx12"))]
pub use wgpu;

pub use rawmakase_cancel::{Cancel, Cancelled};
pub use rawmakase_model::color::curve::{Inserted, ToneCurve};

#[cfg(test)]
mod tests;
