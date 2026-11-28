//! The face models' pack: which files it holds and where it is installed. Installing is
//! [`rawmakase_model_install`]'s, into this computer's `models` folder beside AI
//! Denoise's and the AI masks extension's packs, in a folder of its own; the caller
//! runs an install on its own thread, only once the user has turned finding people on.
use crate::manifest::{FACES, face_files};
use std::path::{Path, PathBuf};

pub use rawmakase_model_install::{InstallError, Progress};

/// The pack's size in bytes.
pub fn bytes() -> u64 {
    face_files().iter().map(|f| f.size_bytes).sum()
}

/// Where it is kept: under this computer's own data folder, in a folder named for the
/// pair and its version, so a replacement sits beside it.
pub fn dir() -> PathBuf {
    rawmakase_model_install::models_dir().join(FACES.key())
}

/// Whether every file is in place and verified in `dir`, a folder of the pack's own
/// (its [`dir`] or another the caller chose).
pub fn is_installed_in(dir: &Path) -> bool {
    rawmakase_model_install::is_installed(dir, &face_files())
}

/// Fetches or copies the pack's files into `dir` (its [`dir`] or another the caller
/// chose) and checks them; see [`rawmakase_model_install::install`].
pub fn install(dir: &Path, import: Option<&Path>, progress: &Progress) -> Result<(), InstallError> {
    rawmakase_model_install::install(dir, &face_files(), import, progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pack is installed from a folder holding its files only once each matches its
    /// digest; a file that doesn't is refused and nothing counts as installed.
    #[test]
    fn a_pack_installs_only_when_every_file_is_verified() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        for file in face_files() {
            std::fs::write(
                source.path().join(file.name),
                vec![0u8; file.size_bytes as usize],
            )
            .unwrap();
        }
        let progress = Progress::default();
        assert!(install(target.path(), Some(source.path()), &progress).is_err());
        assert!(!is_installed_in(target.path()));
        assert_eq!(bytes(), 232_589 + 1_085 + 38_696_353 + 11_358);
        assert!(dir().ends_with("yunet-2023mar-sface-2021dec-v1"));
    }
}
