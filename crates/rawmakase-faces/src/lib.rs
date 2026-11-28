//! Finding people in photos: faces detected, aligned and embedded with local ONNX
//! models.
//!
//! This crate owns the face models' pinned contracts ([`manifest`]) and their pack
//! ([`model_install`]); the pure steps of the pipeline, from an 8-bit RGB [`RgbImage`]
//! to the detector's input and its answer read back as faces ([`detect`]), each face
//! aligned to the embedder's template ([`align`]) and its vector made a unit one
//! ([`embed`]); and the two models' sessions ([`runtime`]). It knows no photo, edit,
//! catalog, renderer, decoder or extension: callers pass pixels and get faces back in
//! the same frame. Where faces are stored, when photos are scanned and which result is
//! stale are the callers'.
//!
//! The ONNX Runtime loader, the provider choice, the session helpers, `ModelFile`
//! and `InferenceError` are `rawmakase-inference`'s; the pack's download and
//! verification are `rawmakase-model-install`'s.
#![forbid(unsafe_code)]

pub mod align;
pub mod detect;
pub mod embed;
mod image;
pub mod manifest;
pub mod model_install;
pub mod runtime;

pub use image::RgbImage;
pub use manifest::{DetectorSpec, EmbedderSpec, FACES, FaceModels, GroupingParams};
pub use runtime::{Face, FaceFinder};
