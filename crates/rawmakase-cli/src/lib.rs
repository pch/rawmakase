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
//!   `inspect` and `install-model`.
//! - [`thumbnail`]: upright embedded-preview and rendered-photo thumbnails.

pub mod commands;
pub mod environment;
pub mod preferences;
pub mod render_command;
pub mod thumbnail;
