//! A dust model pack: a folder with the ONNX model and `dust-model.json`, its
//! manifest (`rawmakase-film-dust-pack` version 1). The manifest pins the model
//! file by size and SHA-256 and states the preprocessing and tiling contract, so
//! a pack trained on another contract is refused rather than run silently.
use rawmakase_inference::InferenceError;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The manifest's file name in a pack.
pub const MANIFEST: &str = "dust-model.json";
/// The manifest format this crate reads.
pub const FORMAT: &str = "rawmakase-film-dust-pack";
pub const FORMAT_VERSION: u32 = 1;
/// The 1-channel preprocessing contract (`v1`).
pub const PREPROCESSING: &str = "scanner-intensity-transmission";
pub const PREPROCESSING_VERSION: u32 = 1;
/// The 3-channel RGB preprocessing contract (`v2`; monochrome scans replicated to `[I, I, I]`).
pub const PREPROCESSING_RGB: &str = "scanner-rgb-transmission";
pub const PREPROCESSING_RGB_VERSION: u32 = 1;
const MAX_TILE: usize = 2048;
const MIN_TILE: usize = 32;

/// A pack's manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    pub format: String,
    pub format_version: u32,
    pub id: String,
    pub version: String,
    pub model: ModelFile,
    pub input: Tensor,
    pub output: Tensor,
    pub preprocessing: Preprocessing,
    pub tiling: Tiling,
    pub opset: u32,
    #[serde(default)]
    pub training: serde_json::Value,
}

/// The ONNX file and its pins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelFile {
    pub file: String,
    pub size_bytes: u64,
    /// Lowercase hexadecimal SHA-256 of the file.
    pub sha256: String,
}

/// A named tensor of `[N, channels, H, W]` floats.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tensor {
    pub name: String,
    pub channels: usize,
}

/// What the input is made from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preprocessing {
    pub name: String,
    pub version: u32,
}

/// How a frame is cut into tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tiling {
    pub tile: usize,
    pub overlap: usize,
}

impl Contract {
    /// Parses and checks a manifest's text.
    pub fn parse(text: &str) -> Result<Self, InferenceError> {
        let contract: Self = serde_json::from_str(text)
            .map_err(|e| InferenceError::ModelInvalid(format!("{MANIFEST} doesn't read: {e}")))?;
        contract.check()?;
        Ok(contract)
    }

    /// Refuses a contract this crate doesn't implement.
    pub fn check(&self) -> Result<(), InferenceError> {
        let invalid = |why: String| Err(InferenceError::ModelInvalid(why));
        if self.format != FORMAT || self.format_version != FORMAT_VERSION {
            return invalid(format!(
                "the pack is {} version {}, not {FORMAT} version {FORMAT_VERSION}",
                self.format, self.format_version
            ));
        }
        let expected_input_channels =
            match (self.preprocessing.name.as_str(), self.preprocessing.version) {
                (PREPROCESSING, PREPROCESSING_VERSION) => 1,
                (PREPROCESSING_RGB, PREPROCESSING_RGB_VERSION) => 3,
                _ => {
                    return invalid(format!(
                        "the model takes {} version {}, not {PREPROCESSING} version \
                     {PREPROCESSING_VERSION} or {PREPROCESSING_RGB} version \
                     {PREPROCESSING_RGB_VERSION}",
                        self.preprocessing.name, self.preprocessing.version
                    ));
                }
            };
        if self.input.channels != expected_input_channels || self.output.channels != 1 {
            return invalid(format!(
                "the model must take {expected_input_channels} channel(s) and answer one channel"
            ));
        }
        let Tiling { tile, overlap } = self.tiling;
        if !(MIN_TILE..=MAX_TILE).contains(&tile) || !tile.is_multiple_of(16) {
            return invalid(format!(
                "a tile of {tile} pixels: tiles are {MIN_TILE} to {MAX_TILE}, a multiple of 16"
            ));
        }
        if overlap.saturating_mul(2) >= tile {
            return invalid(format!(
                "an overlap of {overlap} pixels must be less than half the {tile}-pixel tile"
            ));
        }
        let name = Path::new(&self.model.file);
        if name.components().count() != 1 || name.file_name().is_none() {
            return invalid(format!(
                "the model file `{}` must be a bare file name",
                self.model.file
            ));
        }
        let hex = &self.model.sha256;
        if hex.len() != 64
            || !hex
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return invalid("the model's SHA-256 must be 64 lowercase hexadecimal digits".into());
        }
        Ok(())
    }
}

/// A pack checked on disk: its folder, its contract, and the manifest's digest.
#[derive(Debug, Clone)]
pub struct Pack {
    pub dir: PathBuf,
    pub contract: Contract,
    /// Lowercase hexadecimal SHA-256 of the manifest's bytes.
    pub digest: String,
    /// The model file's bytes, the ones whose size and SHA-256 were checked: the
    /// session is built from these, not from the file read a second time, so
    /// what the runtime loads is what the manifest pins.
    pub weights: std::sync::Arc<[u8]>,
}

impl Pack {
    /// Reads and verifies the pack in `dir`: manifest schema, model file size and SHA-256.
    pub fn open(dir: &Path) -> Result<Self, InferenceError> {
        let manifest = dir.join(MANIFEST);
        let bytes = std::fs::read(&manifest).map_err(|e| {
            InferenceError::ModelInvalid(format!(
                "no dust model pack in {}: cannot read {MANIFEST}: {e}",
                dir.display()
            ))
        })?;
        let text = std::str::from_utf8(&bytes).map_err(|_| {
            InferenceError::ModelInvalid(format!("{} is not UTF-8", manifest.display()))
        })?;
        let contract = Contract::parse(text)?;
        let model = dir.join(&contract.model.file);
        let meta = std::fs::metadata(&model).map_err(|e| {
            InferenceError::ModelInvalid(format!("cannot read {}: {e}", model.display()))
        })?;
        if meta.len() != contract.model.size_bytes {
            return Err(InferenceError::ModelInvalid(format!(
                "{} is {} bytes, not the {} its manifest pins",
                model.display(),
                meta.len(),
                contract.model.size_bytes
            )));
        }
        // One byte more than expected at most: a file that grew since its size
        // was read is refused below, not read whole.
        let mut weights = Vec::new();
        {
            use std::io::Read;
            std::fs::File::open(&model)
                .and_then(|file| {
                    file.take(contract.model.size_bytes.saturating_add(1))
                        .read_to_end(&mut weights)
                })
                .map_err(|e| {
                    InferenceError::ModelInvalid(format!("cannot read {}: {e}", model.display()))
                })?;
        }
        if weights.len() as u64 != contract.model.size_bytes {
            return Err(InferenceError::ModelInvalid(format!(
                "{} changed size while it was read",
                model.display()
            )));
        }
        let actual = sha256_hex(&weights);
        if actual != contract.model.sha256 {
            return Err(InferenceError::ModelInvalid(format!(
                "{} has SHA-256 {actual}, not the {} its manifest pins",
                model.display(),
                contract.model.sha256
            )));
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            digest: sha256_hex(&bytes),
            contract,
            weights: weights.into(),
        })
    }

    /// The model file's path.
    pub fn model_path(&self) -> PathBuf {
        self.dir.join(&self.contract.model.file)
    }
}

/// Lowercase hexadecimal SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Streamed lowercase hexadecimal SHA-256 of the file at `path`.
pub fn file_sha256_hex(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(model: &[u8]) -> Contract {
        Contract {
            format: FORMAT.into(),
            format_version: FORMAT_VERSION,
            id: "test".into(),
            version: "0".into(),
            model: ModelFile {
                file: "model.onnx".into(),
                size_bytes: model.len() as u64,
                sha256: sha256_hex(model),
            },
            input: Tensor {
                name: "intensity".into(),
                channels: 1,
            },
            output: Tensor {
                name: "confidence".into(),
                channels: 1,
            },
            preprocessing: Preprocessing {
                name: PREPROCESSING.into(),
                version: PREPROCESSING_VERSION,
            },
            tiling: Tiling {
                tile: 512,
                overlap: 64,
            },
            opset: 17,
            training: serde_json::Value::Null,
        }
    }

    fn pack(dir: &Path, contract: &Contract, model: &[u8]) {
        std::fs::write(dir.join("model.onnx"), model).unwrap();
        std::fs::write(dir.join(MANIFEST), serde_json::to_string(contract).unwrap()).unwrap();
    }

    #[test]
    fn a_pinned_pack_opens_and_rejects_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let contract = manifest(b"weights");
        pack(dir.path(), &contract, b"weights");
        let opened = Pack::open(dir.path()).unwrap();
        assert_eq!(opened.contract, contract);
        std::fs::write(dir.path().join("model.onnx"), b"weightz").unwrap();
        assert!(matches!(
            Pack::open(dir.path()),
            Err(InferenceError::ModelInvalid(_))
        ));
    }

    #[test]
    fn rgb_contract_is_accepted_with_three_input_channels_only() {
        let mut rgb = manifest(b"weights");
        rgb.preprocessing = Preprocessing {
            name: PREPROCESSING_RGB.into(),
            version: PREPROCESSING_RGB_VERSION,
        };
        rgb.input = Tensor {
            name: "rgb".into(),
            channels: 3,
        };
        assert!(rgb.check().is_ok());
        rgb.input.channels = 1;
        assert!(rgb.check().is_err());
        rgb.input.channels = 3;
        rgb.output.channels = 3;
        assert!(rgb.check().is_err());
    }

    #[test]
    fn huge_overlap_is_rejected_without_overflow() {
        let mut c = manifest(b"weights");
        c.tiling.overlap = usize::MAX / 2 + 1;
        assert!(c.check().is_err());
    }
}
