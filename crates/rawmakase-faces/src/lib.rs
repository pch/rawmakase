//! Finding people in photos: faces detected, aligned and embedded with local ONNX
//! models.
//!
//! This crate owns the face models' pinned contracts ([`manifest`]) and the pure steps
//! of the pipeline, from an 8-bit RGB [`RgbImage`] to the detector's input and its
//! answer read back as faces ([`detect`]), each face aligned to the embedder's template
//! ([`align`]) and its vector made a unit one ([`embed`]). It knows no photo, edit,
//! catalog, renderer, decoder or extension: callers pass pixels and get faces back in
//! the same frame. Where faces are stored, when photos are scanned and which result
//! is stale are the callers'.
//!
//! `InferenceError` is `rawmakase-inference`'s; the pinned files' record is
//! `rawmakase-pack`'s.
#![forbid(unsafe_code)]

pub mod align;
pub mod detect;
pub mod embed;
mod image;
pub mod manifest;

pub use image::RgbImage;
pub use manifest::{DetectorSpec, EmbedderSpec, FACES, FaceModels};
