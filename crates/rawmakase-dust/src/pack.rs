//! The pinned v6 film dust model pack (`r22-dual`, 3-channel RGB + monochrome),
//! published at `gradusnikov/film-dust` release `v0.6.0` (mirrored on Hugging Face
//! at `wgradkowski/film-dust` tag `v0.6.0`).
//!
//! Which files the pack holds and where they live under the app's local data
//! folder live here; downloading and verifying them is `rawmakase-install`'s job,
//! and asking whether a folder holds them is `rawmakase-pack`'s.
use rawmakase_pack::PinnedFile;
use std::path::{Path, PathBuf};

/// Folder name under `<local_data>/models/` for the v6 `r22-dual` pack.
pub const DIR_NAME: &str = "film-dust-r22-dual-v6";
/// Release URL prefix for the pinned v6 pack on GitHub Releases.
pub const RELEASE_BASE: &str = "https://github.com/gradusnikov/film-dust/releases/download/v0.6.0";
/// Fallback mirror URL prefix for the pinned v6 pack on Hugging Face.
pub const HF_FALLBACK_BASE: &str = "https://huggingface.co/wgradkowski/film-dust/resolve/v0.6.0";

/// The manifest file (`dust-model.json`) pinned to release `v0.6.0`.
pub const MANIFEST_FILE: PinnedFile = PinnedFile {
    name: "dust-model.json",
    size_bytes: 3_746,
    sha256: "532dd33f0d3a4463de8a6dff763cd2d675c7fea7ab51076f715d2ed7a6a9a5b0",
    url: "https://github.com/gradusnikov/film-dust/releases/download/v0.6.0/dust-model.json",
    fallback: Some("https://huggingface.co/wgradkowski/film-dust/resolve/v0.6.0/dust-model.json"),
};

/// The ONNX weights (`model.onnx`) pinned to release `v0.6.0`.
pub const MODEL_FILE: PinnedFile = PinnedFile {
    name: "model.onnx",
    size_bytes: 11_751_658,
    sha256: "081e84ffe63224a50e9b8418e154e9d9c14aad9001b2e23d1b041e0898d0f5d9",
    url: "https://github.com/gradusnikov/film-dust/releases/download/v0.6.0/model.onnx",
    fallback: Some("https://huggingface.co/wgradkowski/film-dust/resolve/v0.6.0/model.onnx"),
};

/// Credit and licence note shown before downloading the pack.
pub const ATTRIBUTION: &str = "AI Film Dust Removal uses film-dust v6 (r22-dual, RGB + monochrome) \
from https://github.com/gradusnikov/film-dust (MIT licence; mirrored at \
https://huggingface.co/wgradkowski/film-dust). Trained on synthetic pairs, IR-verified clean \
colour film crops, and real B&W blower-pair scans using defect shapes from FILM-AA / \
FilmDamageSimulator (D. Ivanova, J. Williamson, P. Henderson, Eurographics 2023, \
https://doi.org/10.1111/cgf.14749).";

/// The files of the v6 film dust model pack.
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
            let fb = file.fallback.expect("Hugging Face fallback mirror");
            assert!(fb.starts_with(HF_FALLBACK_BASE), "{fb}");
            assert!(fb.ends_with(file.name), "{fb}");
        }
        assert_eq!(megabytes(), 12);
    }
}
