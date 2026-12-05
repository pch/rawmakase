//! Headless command-line library and `rawmakase-cli` binary for RAWmakase.
//!
//! Works on photo files without the desktop GUI (`eframe`, `egui`, `winit`,
//! `rfd`) or SQLite catalogs (`rawmakase-catalog`). Both the standalone
//! `rawmakase-cli` binary and the desktop `rawmakase` binary share these
//! modules:
//!
//! - [`environment`]: data, local-data and cache folders, profile/preset
//!   libraries, ONNX Runtime discovery, watermark font folders and GPU options.
//! - [`preferences`]: read-only helpers for the headless subset of
//!   `session.json` (raw defaults and cache folder/size limit).
//! - [`render_command`]: `render` and `render-batch` over `rawmakase-core`
//!   (with optional catalog/sidecar callbacks injected by the desktop binary).
//! - [`commands`]: `import-profiles`, `import-lens-profiles`, `lensfun`,
//!   `inspect`, `install-model` and `export-lut`.
//! - [`thumbnail`]: upright embedded-preview and rendered-photo thumbnails.
//! - [`captured_job`]: render requests captured once into immutable jobs,
//!   and their execution.
//! - [`server`]: `serve` (HTTP) and `worker` (JSON lines on stdin) over
//!   captured jobs, with [`memory`] limits and [`safe_path`] local inputs.

pub mod captured_job;
pub mod commands;
pub mod environment;
pub mod memory;
pub mod preferences;
pub mod render_command;
pub mod safe_path;
pub mod server;
pub mod thumbnail;
