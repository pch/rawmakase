//! The pinned Depth Anything V2 Small ONNX model pack, published at
//! `onnx-community/depth-anything-v2-small-ONNX` (Apache-2.0, immutable commit).
//!
//! Which files the pack holds and where they live under the app's local data
//! folder live here; downloading and verifying them is `rawmakase-install`'s job,
//! and asking whether a folder holds them is `rawmakase-pack`'s.
use rawmakase_pack::PinnedFile;
use std::path::{Path, PathBuf};

/// Model identifier recorded in mask provenance and folder naming.
pub const MODEL_ID: &str = "depth-anything-v2-small";
/// Contract version bumped when preprocessing, output convention or weights change.
pub const CONTRACT_VERSION: u32 = 1;
/// Folder name under `<local_data>/models/` for this depth model pack.
pub const DIR_NAME: &str = "depth-anything-v2-small-v1";
/// Display title shown in the desktop model download prompt.
pub const TITLE: &str = "Depth Anything V2 Small";
/// Immutable Hugging Face commit URL prefix for the pinned ONNX export.
/// Once mirrored under `pch/rawmakase-models`, move the mirror URL to `url`
/// and keep this upstream URL as `fallback`, matching `rawmakase-selection`.
pub const HF_BASE: &str = "https://huggingface.co/onnx-community/depth-anything-v2-small-ONNX/resolve/c3b67641fd837b2368757101311e5d21e511441e/onnx";

/// ONNX input tensor name verified on `model.onnx`.
pub const INPUT_NAME: &str = "pixel_values";
/// ONNX output tensor name verified on `model.onnx`.
pub const OUTPUT_NAME: &str = "predicted_depth";

/// The ONNX graph (`model.onnx`), which references external weights in
/// `model.onnx_data` sitting beside it.
pub const GRAPH_FILE: PinnedFile = PinnedFile {
    name: "model.onnx",
    size_bytes: 127_382,
    sha256: "345f249eda90f33e0548890f2fe1e89662c1dbb5a8b7c10a50492558f65e85a3",
    url: "https://huggingface.co/onnx-community/depth-anything-v2-small-ONNX/resolve/c3b67641fd837b2368757101311e5d21e511441e/onnx/model.onnx",
    fallback: None,
};

/// The ONNX external weights (`model.onnx_data`).
pub const WEIGHTS_FILE: PinnedFile = PinnedFile {
    name: "model.onnx_data",
    size_bytes: 98_798_080,
    sha256: "c4fba31e921953367d8c5348b92296b2bf41f9cef9745ffaca01e2b1653e6d08",
    url: "https://huggingface.co/onnx-community/depth-anything-v2-small-ONNX/resolve/c3b67641fd837b2368757101311e5d21e511441e/onnx/model.onnx_data",
    fallback: None,
};

/// Credit and licence note shown before downloading the pack.
pub const ATTRIBUTION: &str = "Depth Range masks use Depth Anything V2 Small \
(Yang et al., 2024, Apache-2.0; ONNX export by onnx-community on Hugging Face).";

/// Model identifier + graph digest string stored in [`BitmapSource::model`].
pub fn model_provenance() -> String {
    format!(
        "{MODEL_ID}-v{CONTRACT_VERSION}:{}",
        &WEIGHTS_FILE.sha256[..16]
    )
}

/// The files of the depth model pack.
pub fn files() -> Vec<PinnedFile> {
    vec![GRAPH_FILE, WEIGHTS_FILE]
}

/// The pack's total size in bytes.
pub fn bytes() -> u64 {
    GRAPH_FILE.size_bytes + WEIGHTS_FILE.size_bytes
}

/// The pack's size in megabytes, rounded up, for the download UI.
pub fn megabytes() -> u64 {
    bytes().div_ceil(1_000_000)
}

/// Where the pack lives under `local_data` (a computer's own data folder, beside
/// AI Denoise's, AI Film Dust's and the selection models' folders under `models/`).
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
    fn pinned_files_have_valid_digests_and_urls() {
        let all = files();
        assert_eq!(
            all.iter().map(|f| f.name).collect::<Vec<_>>(),
            ["model.onnx", "model.onnx_data"]
        );
        for file in &all {
            assert_eq!(file.sha256.len(), 64, "{}", file.name);
            assert!(
                file.sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
            assert!(file.url.starts_with(HF_BASE), "{}", file.url);
            assert!(file.url.ends_with(file.name), "{}", file.url);
        }
        assert_eq!(megabytes(), 99);
        assert!(ATTRIBUTION.contains(TITLE));
    }
}
