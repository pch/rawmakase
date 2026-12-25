//! Headless desktop application core, catalog session, background workers and
//! window-free OS services for RAWmakase frontends.
//!
//! This crate owns [`AppCore`], [`LibraryCore`], [`Document`], background
//! workers, two-tier [`AppCore::tick`], extension host orchestration, command
//! and undo cores, catalog session persistence, HDR/panorama merge pipelines,
//! diagnostics, update checks and window-free platform services — with zero
//! Any desktop frontend (`egui` on Linux/Windows/macOS, or a native macOS
//! Swift/AppKit frontend) drives [`AppCore`] through plain `&mut` methods and
//! [`AppCore::tick`] (returning the next `TickSchedule` alongside any unhandled
//! frontend events).

// Re-export lower workspace domain crates at the crate root so paths stay
// consistent across the workspace.
pub use rawmakase_catalog::catalog;
pub use rawmakase_cli::{environment, thumbnail};
pub use rawmakase_decode::ai::cache as ai_cache;
pub use rawmakase_decode::ai::upscale_cache as ai_upscale_cache;
pub use rawmakase_decode::dev::{decode_dump, fingerprint, half_check};
pub use rawmakase_decode::{camera_look, color_management, decode_cache, libraries, photo, raw};
pub(crate) use rawmakase_decode::{decode, editable_preview, file_info, raster};
pub use rawmakase_denoise as ai_denoise;
pub use rawmakase_editing as edit_session;
pub use rawmakase_engine::develop;
pub use rawmakase_export::{export, watermark};
pub use rawmakase_install::lensfun as lensfun_install;
pub use rawmakase_install::models as model_install;
pub use rawmakase_interop::{
    edits, exif, export_settings, import, jpeg, keyword_sets, lr_develop, presets, raw_defaults,
    xmp,
};
pub use rawmakase_model::{
    camera_data, camera_profiles, cameras, collection_rules, color, dng, ids, lens, metadata,
    model, optics, rendered, storage, tiff, time, xml,
};
pub use rawmakase_upscale as ai_upscale;

pub mod app;
pub mod build_info;
pub mod catalog_environment;
pub mod catalog_session;
pub mod diagnostics;
pub mod merge_hdr;
pub mod merge_pano;
pub mod platform;
pub mod session;
pub mod updates;

// Top-level headless frontend API re-exports.
pub use app::core::{AppCore, AppCoreInit};
pub use app::develop::document::Document;
pub use app::library::core::{LibraryCore, LibraryUiSignals, View as LibraryView};
pub use app::shell::commands_core::{CoreCommandOutcome, ViewCommandState};
pub use app::shell::host::{
    DialogRunner, HostDialogResult, HostRequest, HostState, TickSchedule, Wake,
};
pub use app::shell::undo_core::UndoStepOutcome;
pub use app::worker::Event;
