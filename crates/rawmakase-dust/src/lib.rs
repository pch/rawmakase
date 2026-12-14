//! AI film dust and hair detection for scanned film negatives, inference only.
//!
//! A pinned model pack ([`pack`], [`contract`]) verifies an ONNX U-Net by size and
//! SHA-256 and runs it tile by tile ([`tiler`]) over linear transmission RGB or
//! intensity ([`intensity`]) through `rawmakase-inference`'s shared ONNX Runtime
//! ([`DustModel`]). An operating-point contrast filter ([`operating`]) measures
//! each candidate pixel against its local film grain so faint grain clumps can be
//! dropped without re-running the network.
//!
//! This crate knows no catalog, edit, decoder or renderer: it turns linear
//! transmission samples into confidence and sparse contrast-scored candidates.
pub mod contract;
pub mod intensity;
mod model;
pub mod operating;
pub mod pack;
pub mod tiler;

pub use contract::{Contract, Pack};
pub use model::{DustModel, TileModel};
pub use rawmakase_inference::InferenceError;
