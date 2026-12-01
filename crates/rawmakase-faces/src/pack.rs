//! The face models' pack: which files it holds and the folder it is kept in. Whether
//! a folder holds it is `rawmakase-pack`'s to answer, so asking needs no installer:
//! installing it is the app's, on its own thread and only once the user has turned
//! finding people on. It sits beside AI Denoise's and the AI masks extension's packs
//! in the same `models` folder.
use crate::manifest::{FACES, face_files};
use rawmakase_pack::PinnedFile;
use std::path::{Path, PathBuf};

/// Both models, each with its licence text: an install without them is not one.
pub fn files() -> Vec<PinnedFile> {
    face_files()
}

/// The pack's size in bytes.
pub fn bytes() -> u64 {
    files().iter().map(|f| f.size_bytes).sum()
}

/// Where it is kept under `local_data`, a computer's own data folder (never a synced
/// one): in `models`, in a folder named for the pair and its version, so a
/// replacement sits beside it.
pub fn dir(local_data: &Path) -> PathBuf {
    local_data.join(rawmakase_pack::MODELS).join(FACES.key())
}

/// Whether every file is in `dir` at its size, with the receipt an install writes
/// once it has checked their digests; `dir` is a folder of the pack's own (its
/// [`dir`] or another the caller chose).
pub fn is_installed_in(dir: &Path) -> bool {
    rawmakase_pack::is_installed(dir, &files())
}

#[cfg(test)]
mod tests;
