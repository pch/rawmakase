//! A pack: the files a model is downloaded as (AI Denoise's, the selection
//! models'), each pinned by a release by its size and SHA-256, and the receipt
//! that says a folder's copies of them were checked.
//!
//! Which files a pack holds is its owner's; whether a folder holds one is
//! answered here, so the
//! installer that writes the receipt and the programs that ask whether a pack
//! is installed read it the same way, and asking needs no HTTP client.
//!
//! A crate of its own, depending on nothing: the installer must not reach
//! ONNX Runtime, and what runs the models must not reach the edit model, so
//! neither can own it for the other.
#![forbid(unsafe_code)]
use std::path::Path;

/// One file a release pins: its name in the folder it is installed in, its
/// size and SHA-256, and where it is fetched from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinnedFile {
    pub name: &'static str,
    pub size_bytes: u64,
    /// The SHA-256 of its bytes, in lowercase hex.
    pub sha256: &'static str,
    /// Where it is fetched from, pinned to an immutable revision, and checked
    /// against `sha256` whatever the host sends.
    pub url: &'static str,
    /// A second source for the same bytes, tried when `url` cannot be reached.
    pub fallback: Option<&'static str>,
}

/// The folder of a local data folder that holds every installed pack, each in
/// a folder of its own: AI Denoise's and the selection models'.
pub const MODELS: &str = "models";

/// The receipt's file name in an installed folder.
pub const RECEIPT: &str = "verified.txt";

/// The receipt of `files`: one line each, `<sha256> <size> <name>`, in order.
/// Packs installed by earlier releases carry this text, so it does not change.
pub fn receipt(files: &[PinnedFile]) -> String {
    files
        .iter()
        .map(|f| format!("{} {} {}\n", f.sha256, f.size_bytes, f.name))
        .collect()
}

/// Whether `dir` holds `files`: each there at its size, and the receipt the
/// installer wrote after checking each one's SHA-256 naming exactly these.
pub fn is_installed(dir: &Path, files: &[PinnedFile]) -> bool {
    files.iter().all(|f| has(dir, f))
        && std::fs::read_to_string(dir.join(RECEIPT)).is_ok_and(|r| r == receipt(files))
}

/// Whether `file` is in `dir` at its size; its digest is not read.
pub fn has(dir: &Path, file: &PinnedFile) -> bool {
    std::fs::metadata(dir.join(file.name)).is_ok_and(|m| m.is_file() && m.len() == file.size_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: PinnedFile = PinnedFile {
        name: "model.onnx",
        size_bytes: 3,
        sha256: "abc",
        url: "https://example.invalid/model.onnx",
        fallback: None,
    };

    /// A pack an earlier release installed is still found installed: the
    /// receipt's text is the one that release wrote.
    #[test]
    fn the_receipt_reads_as_earlier_releases_wrote_it() {
        assert_eq!(
            receipt(&[FILE, FILE]),
            "abc 3 model.onnx\nabc 3 model.onnx\n"
        );
    }

    #[test]
    fn installed_needs_each_file_at_its_size_and_the_receipt() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_installed(dir.path(), &[FILE]));
        std::fs::write(dir.path().join(FILE.name), b"abc").unwrap();
        assert!(!is_installed(dir.path(), &[FILE]), "no receipt");
        std::fs::write(dir.path().join(RECEIPT), receipt(&[FILE])).unwrap();
        assert!(is_installed(dir.path(), &[FILE]));
        std::fs::write(dir.path().join(FILE.name), b"ab").unwrap();
        assert!(!is_installed(dir.path(), &[FILE]), "the wrong size");
    }
}
