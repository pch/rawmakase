//! The pinned v1 film dust model pack (`film-dust-unet` 0.4.0-mixed / `r4-mixed`),
//! published at `gradusnikov/film-dust` release `v0.1.0`.
//!
//! Which files the pack holds and where they live under the app's local data
//! folder live here; downloading and verifying them is `rawmakase-install`'s job,
//! and asking whether a folder holds them is `rawmakase-pack`'s.
use rawmakase_pack::PinnedFile;
use std::path::{Path, PathBuf};

/// Folder name under `<local_data>/models/` for the v1 `r4-mixed` pack.
pub const DIR_NAME: &str = "film-dust-r4-mixed-v1";
/// Release URL prefix for the pinned v1 pack.
pub const RELEASE_BASE: &str = "https://github.com/gradusnikov/film-dust/releases/download/v0.1.0";

/// The manifest file (`dust-model.json`) pinned to release `v0.1.0`.
pub const MANIFEST_FILE: PinnedFile = PinnedFile {
    name: "dust-model.json",
    size_bytes: 10_583,
    sha256: "6d092d8d8e5d37de4349b046045f437e45abb871a730fe870c2f71a595328986",
    url: "https://github.com/gradusnikov/film-dust/releases/download/v0.1.0/dust-model.json",
    fallback: None,
};

/// The ONNX weights (`model.onnx`) pinned to release `v0.1.0`.
pub const MODEL_FILE: PinnedFile = PinnedFile {
    name: "model.onnx",
    size_bytes: 7_859_301,
    sha256: "ab6a11d8ad41a9889600094349875d517b7ce0f80a3fcf8022e3be3076f4030a",
    url: "https://github.com/gradusnikov/film-dust/releases/download/v0.1.0/model.onnx",
    fallback: None,
};

/// Credit and licence note shown before downloading the pack.
pub const ATTRIBUTION: &str = "AI Film Dust Removal uses film-dust-unet 0.4.0-mixed (r4-mixed) \
from https://github.com/gradusnikov/film-dust (MIT licence). Trained on synthetic pairs using \
defect shapes from FILM-AA / FilmDamageSimulator (D. Ivanova, J. Williamson, P. Henderson, \
Eurographics 2023, https://doi.org/10.1111/cgf.14749).";

/// The files of the v1 film dust model pack.
pub fn files() -> Vec<PinnedFile> {
    vec![MANIFEST_FILE, MODEL_FILE]
}

/// The pack's total size in bytes.
pub fn bytes() -> u64 {
    MANIFEST_FILE.size_bytes + MODEL_FILE.size_bytes
}

/// The pack's size in megabytes, rounded up, for the download UI.
pub fn megabytes() -> u64 {
    bytes().div_ceil(1_000_000)
}

/// Where the pack lives under `local_data` (a computer's own data folder, beside
/// AI Denoise's and the selection models' folders under `models/`).
pub fn dir(local_data: &Path) -> PathBuf {
    local_data.join(rawmakase_pack::MODELS).join(DIR_NAME)
}

/// Whether `dir` holds every pinned file at its size and the matching receipt.
pub fn is_installed_in(dir: &Path) -> bool {
    rawmakase_pack::is_installed(dir, &files())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_files_have_valid_digests_and_release_urls() {
        let all = files();
        assert_eq!(
            all.iter().map(|f| f.name).collect::<Vec<_>>(),
            ["dust-model.json", "model.onnx"]
        );
        for file in &all {
            assert_eq!(file.sha256.len(), 64, "{}", file.name);
            assert!(
                file.sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
            assert!(file.url.starts_with(RELEASE_BASE), "{}", file.url);
            assert!(file.url.ends_with(file.name), "{}", file.url);
            assert_eq!(file.fallback, None);
        }
        assert_eq!(megabytes(), 8);
    }
}
