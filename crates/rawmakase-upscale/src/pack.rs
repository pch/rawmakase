//! AI Upscale's model pack: pinned files (`SPAN_X2`) and local install folder.
//!
//! Installing the pack is the app's / CLI's (`rawmakase-install`); checking whether a
//! folder holds a verified pack is `rawmakase-pack`'s.
use rawmakase_inference::manifest::upscale_files;
use rawmakase_pack::PinnedFile;
use std::path::{Path, PathBuf};

/// AI Upscale's model, with its `LICENSE`, `NOTICE` and `MODEL_CARD.md`.
pub fn files() -> Vec<PinnedFile> {
    upscale_files()
}

/// Total pack size in bytes.
pub fn bytes() -> u64 {
    files().iter().map(|f| f.size_bytes).sum()
}

/// Folder under `local_data` where this model pack lives (`models/span-x2-ch48-v1`).
pub fn dir(local_data: &Path) -> PathBuf {
    let (id, version) = (
        rawmakase_inference::SPAN_X2.id,
        rawmakase_inference::SPAN_X2.version,
    );
    local_data
        .join(rawmakase_pack::MODELS)
        .join(format!("{id}-v{version}"))
}

/// Whether every file of the pack is present and verified in `dir`.
pub fn is_installed_in(dir: &Path) -> bool {
    rawmakase_pack::is_installed(dir, &files())
}

/// Rounded-up megabytes quoted by the UI.
pub fn megabytes() -> u64 {
    bytes().div_ceil(1_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_dir_and_files_match_span_x2_contract() {
        let files = files();
        assert_eq!(files.len(), 4);
        assert_eq!(files[0].name, "model_x2.onnx");
        assert!(bytes() > 1_600_000 && megabytes() >= 2);
        let dir = dir(Path::new("/local"));
        assert_eq!(dir, PathBuf::from("/local/models/span-x2-ch48-v1"));
        assert!(!is_installed_in(Path::new(
            "/nonexistent-rawmakase-upscale"
        )));
    }
}
