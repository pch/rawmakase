//! AI Denoise's model pack: which files it holds and the folder it is kept in.
//! Whether a folder holds it is the model's `storage::pinned`, so asking needs
//! no installer: installing it is the app's (`app/develop/model_installer.rs`,
//! through `rawmakase-install`), on its own thread and only on the
//! user's choice. Select Subject's and Sky's packs sit beside it in the same
//! `models` folder, installed there by the AI masks extension
//! (`extensions/ai-masks`); nothing here lists or cleans that folder, so
//! neither is taken for an orphan.
use rawmakase_inference::manifest::denoise_files;
use rawmakase_model::storage::pinned::{self, PinnedFile};
use std::path::{Path, PathBuf};

/// AI Denoise's model, with its `LICENSE` and `NOTICE`: an install without them
/// is not one.
pub fn files() -> Vec<PinnedFile> {
    denoise_files()
        .into_iter()
        .map(|f| PinnedFile {
            name: f.name,
            size_bytes: f.size_bytes,
            sha256: f.sha256,
            url: f.url,
            fallback: f.fallback,
        })
        .collect()
}
/// The pack's size in bytes.
pub fn bytes() -> u64 {
    files().iter().map(|f| f.size_bytes).sum()
}
/// Where it is kept under `local_data`, a computer's own data folder (never a
/// synced one): in `models`, in a folder named for the model and its contract
/// version, so a replacement model sits beside it.
pub fn dir(local_data: &Path) -> PathBuf {
    let (id, version) = (
        rawmakase_inference::RAWNIND.id,
        rawmakase_inference::RAWNIND.version,
    );
    local_data
        .join(pinned::MODELS)
        .join(format!("{id}-v{version}"))
}
/// Whether every file is in place and verified in `dir`, a folder of the pack's
/// own (its [`dir`] or another the caller chose).
pub fn is_installed_in(dir: &Path) -> bool {
    pinned::is_installed(dir, &files())
}
/// The megabytes the drawer quotes.
pub fn megabytes() -> u64 {
    bytes().div_ceil(1_000_000)
}

#[cfg(test)]
mod tests;
