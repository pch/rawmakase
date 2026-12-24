//! The pinned v7 film dust model pack (`r26-dual-v7`, 3-channel RGB + monochrome),
//! published at `gradusnikov/film-dust` release `v0.7.0` (mirrored on Hugging Face
//! at `wgradkowski/film-dust` tag `v0.7.0`).
//!
//! Which files the pack holds and where they live under the app's local data
//! folder live here; downloading and verifying them is `rawmakase-install`'s job,
//! and asking whether a folder holds them is `rawmakase-pack`'s.
use rawmakase_pack::PinnedFile;
use std::path::{Path, PathBuf};

/// Folder name under `<local_data>/models/` for the v7 `r26-dual-v7` pack.
pub const DIR_NAME: &str = "film-dust-r26-dual-v7";
/// Display title shown in the desktop model download card.
pub const TITLE: &str = "film-dust v7 (r26-dual-v7)";
/// Release URL prefix for the pinned v7 pack on GitHub Releases.
pub const RELEASE_BASE: &str = "https://github.com/gradusnikov/film-dust/releases/download/v0.7.0";
/// Fallback mirror URL prefix for the pinned v7 pack on Hugging Face.
pub const HF_FALLBACK_BASE: &str = "https://huggingface.co/wgradkowski/film-dust/resolve/v0.7.0";

/// The manifest file (`dust-model.json`) pinned to release `v0.7.0`.
pub const MANIFEST_FILE: PinnedFile = PinnedFile {
    name: "dust-model.json",
    size_bytes: 3_763,
    sha256: "d69d8a30807fac0acc9c43c027280f827bc0c609944eaaddf2bd73452527bb0f",
    url: "https://github.com/gradusnikov/film-dust/releases/download/v0.7.0/dust-model.json",
    fallback: Some("https://huggingface.co/wgradkowski/film-dust/resolve/v0.7.0/dust-model.json"),
};

/// The ONNX weights (`model.onnx`) pinned to release `v0.7.0`.
pub const MODEL_FILE: PinnedFile = PinnedFile {
    name: "model.onnx",
    size_bytes: 12_251_303,
    sha256: "4bb75c8d6f8b19f266e66a484004aa460e938288c5830bb6a023967cbb7fd283",
    url: "https://github.com/gradusnikov/film-dust/releases/download/v0.7.0/model.onnx",
    fallback: Some("https://huggingface.co/wgradkowski/film-dust/resolve/v0.7.0/model.onnx"),
};

/// Credit and licence note shown before downloading the pack.
pub const ATTRIBUTION: &str = "AI Film Dust Removal uses film-dust v7 (r26-dual-v7, RGB + monochrome) \
from https://github.com/gradusnikov/film-dust (MIT licence; mirrored at \
https://huggingface.co/wgradkowski/film-dust). Trained on synthetic pairs, IR-verified clean \
colour film crops, real B&W blower-pair scans, and synthetic scratch/clump pairs using defect \
shapes from FILM-AA / FilmDamageSimulator (D. Ivanova, J. Williamson, P. Henderson, Eurographics \
2023, https://doi.org/10.1111/cgf.14749).";

/// The files of the v7 film dust model pack.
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
        assert_eq!(megabytes(), 13);
        let variant = DIR_NAME
            .strip_prefix("film-dust-")
            .expect("DIR_NAME starts with film-dust-");
        assert!(TITLE.contains(variant), "{TITLE}");
        assert!(
            ATTRIBUTION.contains(TITLE.trim_end_matches(')')),
            "{ATTRIBUTION} does not match {TITLE}"
        );
    }
}
