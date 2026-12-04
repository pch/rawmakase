//! RAWmakase's desktop application and command line, composed over the workspace's
//! domain crates.
//!
//! The crates' modules are re-exported at this root, so paths read the same on
//! either side: what an edit is, as values ([`model`], [`camera_profiles`], [`lens`],
//! [`optics`], [`storage`]…, crates/rawmakase-model); the file formats and presets
//! over them, and which edit a photo develops with ([`xmp`], [`presets`],
//! [`raw_defaults`], [`edits`], crates/rawmakase-interop); the catalog ([`catalog`],
//! crates/rawmakase-catalog); rendering ([`develop`], crates/rawmakase-engine);
//! opening and decoding photos with RAWmakase's own RAW decoders and color
//! management ([`raw`], [`photo`], [`color_management`], crates/rawmakase-decode);
//! and exports ([`export`], crates/rawmakase-export).
//!
//! AI Denoise's service, shared by the app and the command line, is [`ai_denoise`]
//! (crates/rawmakase-denoise), with `ai_denoise::pack`, the files its model pack holds.
//!
//! `edit_session` (crates/rawmakase-editing) keeps an open photo's edits, history
//! and saved state together.
//!
//! This crate's own modules compose those APIs: [`app`] is the desktop editor,
//! `catalog_session` holds the open catalog, [`comparison`] provides
//! reference-image validation and `platform` isolates OS integration.
//!
//! The repository's `docs/code-map.md` maps implementation files and runtime flows,
//! and `docs/architecture.md` records ownership rules. This library exists for the
//! RAWmakase binary, its examples and its tests; it is not a stable public API.
// The catalog (crates/rawmakase-catalog).
pub use rawmakase_catalog::catalog;
// Rendering (crates/rawmakase-engine).
pub use rawmakase_engine::develop;
// Developing and writing exports, with their watermarks (crates/rawmakase-export).
pub use rawmakase_export::{export, watermark};
// RAW decoding, color management, demosaicing, opening and decoding a photo
// (crates/rawmakase-decode), and its development tools. Its `ai::denoise` is
// reached by its crate path: this crate's own `ai_denoise` is the service.
pub use rawmakase_decode::ai::cache as ai_cache;
#[cfg(all(test, feature = "egui"))]
pub(crate) use rawmakase_decode::decode;
pub use rawmakase_decode::dev::{decode_dump, fingerprint, half_check};
#[cfg(feature = "egui")]
pub(crate) use rawmakase_decode::raster;
pub use rawmakase_decode::{camera_look, color_management, decode_cache, libraries, photo, raw};
// AI Denoise's service, shared by the app and the command line, and the model pack
// it runs (crates/rawmakase-denoise).
pub use rawmakase_denoise as ai_denoise;
// What is downloaded on request (crates/rawmakase-install): model packs, and
// Lensfun's lens database, which the command line's `lensfun` installs too.
pub use rawmakase_install::lensfun as lensfun_install;
#[cfg(feature = "egui")]
pub(crate) use rawmakase_install::models as model_install;
// The library other apps link (crates/rawmakase-core), which the command line's
// `render` and `render-batch` are written over; the desktop never uses it.
pub use rawmakase_core as library;
// The edit session, apart from the window (crates/rawmakase-editing).
#[cfg(feature = "egui")]
pub(crate) use rawmakase_editing as edit_session;
// File formats and presets over the model, and which edit a photo develops with
// (crates/rawmakase-interop).
pub use rawmakase_interop::{
    edits, exif, export_settings, import, jpeg, keyword_sets, lr_develop, presets, raw_defaults,
    xmp,
};
// The values a photo's edit is made of, built on their own (crates/rawmakase-model).
#[cfg(feature = "egui")]
pub(crate) use rawmakase_model::time;
pub use rawmakase_model::{
    camera_data, camera_profiles, cameras, collection_rules, color, dng, ids, lens, metadata,
    model, optics, rendered, storage, tiff, xml,
};
// Headless CLI library (crates/rawmakase-cli): environment policy, render/render-batch,
// file-only commands and thumbnails shared with the standalone `rawmakase-cli` binary.
pub use rawmakase_cli::{commands, environment, render_command, thumbnail};
// Headless desktop application core, catalog session, workers and window-free
// OS services (crates/rawmakase-app).
pub use rawmakase_app::{
    build_info, catalog_environment, catalog_session, diagnostics, merge_hdr, merge_pano, platform,
    session, updates,
};
#[cfg(feature = "egui")]
pub mod app;
pub mod catalog_command;
pub mod comparison;
pub mod denoise_command;
pub mod merge_command;
pub mod pano_command;
#[cfg(feature = "egui")]
pub(crate) mod window_platform;
/// For `rawmakase system-info`: reports the Linux display server when built
/// with the windowing frontend.
pub fn linux_display_server() -> Option<diagnostics::Field> {
    #[cfg(feature = "egui")]
    {
        window_platform::linux_display_server()
    }
    #[cfg(not(feature = "egui"))]
    {
        None
    }
}
/// For headless commands: whether a path's volume is mounted.
pub use platform::volume::mounted as volume_mounted;
/// For `rawmakase extensions remove`: deletes the keys extension `id` left
/// in the system's credential store when it was removed, opening the store
/// only when there are some.
pub fn delete_forgotten_keys(data_dir: &std::path::Path, id: &str) -> anyhow::Result<()> {
    platform::credentials::delete_forgotten_keys(
        platform::credentials::system_store,
        &rawmakase_extensions::store::Store::new(data_dir),
        id,
    )
}

#[cfg(test)]
mod tests {
    /// Exports name the app's release, though the export crate has its own version.
    #[test]
    fn exports_name_this_release() {
        assert_eq!(
            rawmakase_export::build_info::SOFTWARE,
            concat!("RAWmakase ", env!("CARGO_PKG_VERSION"))
        );
    }

    /// `rawmakase-app` carries crate version `0.1.0`, yet every user-facing
    /// version surface (sidecar CreatorTool, extension manifest check,
    /// diagnostics, updates, crash log, map User-Agent, HDR/pano merges) must
    /// report the desktop release version from the root `Cargo.toml`.
    #[test]
    fn app_core_reports_this_release() {
        let release = env!("CARGO_PKG_VERSION");
        assert_eq!(rawmakase_app::build_info::VERSION, release);
        assert_eq!(
            rawmakase_app::build_info::SOFTWARE,
            concat!("RAWmakase ", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(
            rawmakase_app::diagnostics::Build::current().version,
            release
        );
        assert_eq!(
            rawmakase_app::app::extensions::host::app_version().to_string(),
            release
        );
        // Ignore RAWMAKASE_PRETEND_VERSION if set in environment; check the
        // build's own constant and default update version when unset.
        if std::env::var_os("RAWMAKASE_PRETEND_VERSION").is_none() {
            assert_eq!(rawmakase_app::updates::config().current_version, release);
        }
    }
}
