//! Local monocular depth estimation for Depth Range masks, inference only.
//!
//! A pinned model pack ([`pack`], Depth Anything V2 Small, Apache-2.0) verifies
//! the ONNX graph and external weights by size and SHA-256 and runs it through
//! `rawmakase-inference`'s shared ONNX Runtime ([`DepthModel`]). Preprocessing
//! ([`preprocess`]) resizes an 8-bit sRGB image to an aspect-preserving multiple
//! of the ViT patch size (`14`), applies ImageNet normalization, and converts
//! the model's relative inverse depth (disparity) into a normalized 16-bit
//! near-to-far depth map (`0` = Near, `65535` = Far).
//!
//! This crate knows no catalog, edit, decoder or renderer: it turns sRGB pixels
//! into a normalized 16-bit depth map. Saved Depth Range masks render in
//! `rawmakase-engine` without this crate or ONNX Runtime.
#![forbid(unsafe_code)]

pub mod model;
pub mod pack;
pub mod preprocess;

pub use model::{DepthEstimator, DepthMap, DepthModel};
pub use rawmakase_inference::InferenceError;
