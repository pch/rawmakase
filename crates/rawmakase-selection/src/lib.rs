//! Subject, Background and Sky selection with local ONNX models.
//!
//! This crate owns the selection models' pinned contracts ([`manifest`]), the pure
//! image to tensor and matte to coverage mappings ([`process`]), reading the
//! panoptic model's answer ([`panoptic`]), automatic Subject and Sky from what the
//! models said ([`auto`]), edge refinement ([`refine`]) and the models' sessions
//! ([`runtime`]), with Sky's model converted for Core ML on Apple platforms (`core_ml`),
//! and each network's input and answer as values ([`networks`]), for an app that runs a
//! network its own way and hands its answer back. Callers pass an 8-bit sRGB
//! [`RgbImage`] and get 8-bit [`Coverage`] back in the same frame. It knows no edit, catalog, renderer,
//! decoder or extension host.
//!
//! The ONNX Runtime loader, the provider choice, the session helpers and
//! [`InferenceError`](rawmakase_inference::InferenceError) are
//! `rawmakase-inference`'s, shared with AI Denoise; the only other workspace crates
//! this one depends on are the cancellation token (`rawmakase-cancel`) and the
//! pinned-file record its files are named with (`rawmakase-pack`). Where the
//! model files live, how they are downloaded and verified, job scheduling and cache
//! identity belong to the callers.
#![forbid(unsafe_code)]

pub mod auto;
#[cfg(target_vendor = "apple")]
pub mod core_ml;
mod kinds;
pub mod manifest;
pub mod networks;
mod onnx_patch;
pub mod panoptic;
pub mod process;
pub mod refine;
pub mod runtime;
mod sky_edge;

pub use manifest::{ModelSpec, PANOPTIC, PanopticSpec, SKY, SUBJECT, SkySpec};
pub use process::{Coverage, Point, Prompt, RgbImage};
pub use refine::{EdgeMode, EdgeOptions, Refiner};
pub use runtime::{
    Analysis, Decoder, Embedding, RawCandidates, SegmentResult, Session, Sky, SkySession,
    SkyTimings, Subject,
};
