//! Face models of the user's own choosing, in place of [`FACES`]' pack: a detector and
//! an embedder file that keep the same contract, so the rest of the pipeline is
//! unchanged. RAWmakase ships no such file and names none; whether a file may be used,
//! and how well its vectors group with [`FACES`]' thresholds, is the user's to judge.
//!
//! The contract, which [`crate::FaceFinder::load_files`] checks when it loads them:
//!
//! - **The detector** takes one input of `[1, 3, 640, 640]` 32-bit floats: the photo
//!   in BGR order, 0 to 255, scaled to fit and padded with black on the right and at the
//!   bottom. It answers on three grids of strides 8, 16 and 32, each with four outputs
//!   named for the stride, one row per cell in row-major order: `cls_<s>` and `obj_<s>`
//!   (`[1, cells, 1]`, a class and an objectness score, a face's score being the square
//!   root of their product), `bbox_<s>` (`[1, cells, 4]`, the offsets of the box's
//!   centre from the cell in strides and the logarithms of its width and height in
//!   strides) and `kps_<s>` (`[1, cells, 10]`, five landmarks' offsets from the cell in
//!   strides: the subject's right eye, left eye, nose tip, right and left mouth
//!   corners). The input's and outputs' dimensions may be left open in the file.
//! - **The embedder** takes one input of `[1, 3, 112, 112]` 32-bit floats: a face
//!   aligned to ArcFace's five-point template, in RGB order, 0 to 255. It answers with
//!   one output of `[1, n]`, a vector of any length, which is made a unit vector and
//!   compared by cosine distance.
//!
//! Each model is one file with its weights inside: it is read once, checked against
//! its digest and loaded from those bytes, so weights kept in a separate file aren't
//! found.
//!
//! Faces are stored under [`CustomModels::key`], made of both files' SHA-256 digests,
//! so they are never compared with another model's faces, and files changed since
//! they were chosen are refused rather than mixed with the faces found before.

use crate::manifest::FACES;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

/// One model file the user chose, with its digest when it was chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomFile {
    pub path: PathBuf,
    /// The SHA-256 of its bytes, in lower-case hex.
    pub sha256: String,
}

impl CustomFile {
    /// The file at `path`, read once for its digest.
    pub fn read(path: &Path) -> std::io::Result<Self> {
        Ok(Self {
            path: path.to_path_buf(),
            sha256: sha256(path)?,
        })
    }

    /// Whether the file's bytes are still those it was chosen with.
    pub fn unchanged(&self) -> std::io::Result<bool> {
        Ok(self.bytes_if_unchanged()?.is_some())
    }

    /// The file's bytes, read once, when they are still those it was chosen with:
    /// what a model is loaded from, so the bytes checked are the bytes run.
    pub fn bytes_if_unchanged(&self) -> std::io::Result<Option<Vec<u8>>> {
        let bytes = std::fs::read(&self.path)?;
        let digest = hex(&Sha256::digest(&bytes));
        Ok((digest == self.sha256).then_some(bytes))
    }
}

/// The detector and embedder files the user chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomModels {
    pub detector: CustomFile,
    pub embedder: CustomFile,
}

impl CustomModels {
    /// What the catalog stores with each face and scan, as [`crate::FaceModels::key`]:
    /// the start of both digests and the version of the crate's pre/post-processing,
    /// which is [`FACES`]'.
    pub fn key(&self) -> String {
        let short = |f: &CustomFile| f.sha256.chars().take(16).collect::<String>();
        format!(
            "custom-{}-{}-v{}",
            short(&self.detector),
            short(&self.embedder),
            FACES.version
        )
    }
}

/// The SHA-256 of the file at `path`, in lower-case hex, read a block at a time.
fn sha256(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut block = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut block)?;
        if read == 0 {
            break;
        }
        hasher.update(&block[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

/// `bytes` in lower-case hex.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_models_are_keyed_by_their_files_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let detector = CustomFile::read(&write("d.onnx", b"detector")).unwrap();
        let embedder = CustomFile::read(&write("e.onnx", b"embedder")).unwrap();
        assert_eq!(
            detector.sha256,
            "f2b3cbe41413047352141e5b863d87e696ec4f52b503040dba3a5700acd529a0"
        );
        let models = CustomModels {
            detector: detector.clone(),
            embedder: embedder.clone(),
        };
        let key = models.key();
        assert!(key.starts_with("custom-") && key.ends_with("-v1"), "{key}");
        assert_ne!(key, FACES.key());
        // The same bytes elsewhere are the same models; other bytes are others.
        let moved = CustomModels {
            detector: CustomFile::read(&write("d2.onnx", b"detector")).unwrap(),
            embedder: embedder.clone(),
        };
        assert_eq!(moved.key(), key);
        let swapped = CustomModels {
            detector: embedder,
            embedder: detector.clone(),
        };
        assert_ne!(swapped.key(), key);
        // A file rewritten since it was chosen is told apart, and its bytes are those
        // the digest was checked on.
        assert!(detector.unchanged().unwrap());
        assert_eq!(
            detector.bytes_if_unchanged().unwrap().as_deref(),
            Some(&b"detector"[..])
        );
        write("d.onnx", b"another detector");
        assert!(!detector.unchanged().unwrap());
        assert!(detector.bytes_if_unchanged().unwrap().is_none());
        assert!(CustomFile::read(&dir.path().join("missing.onnx")).is_err());
    }
}
