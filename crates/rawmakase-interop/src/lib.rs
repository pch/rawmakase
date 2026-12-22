//! File formats and presets over the model: Adobe XMP settings and packets,
//! Lightroom's Develop settings, native and XMP presets, raw defaults, EXIF and
//! JPEG segments, export settings, which edit a photo develops with (`edits`),
//! and importing profiles and presets from the files a user chooses
//! (`import`). Like the model, it builds without the RAW decoders, the renderer, wgpu or the GUI.
#![forbid(unsafe_code)]
#[cfg(test)]
use rawmakase_model::dng;
use rawmakase_model::{
    camera_data, camera_profiles, color, lens, metadata, model, optics, storage, tiff, xml,
};

pub mod edits;
pub mod exif;
pub mod export_settings;
pub mod import;
pub mod isobmff;
pub mod jpeg;
pub mod keyword_sets;
pub mod lr_develop;
pub mod lua;
pub mod presets;
pub mod raf;
pub mod raw_defaults;
pub mod riff;
pub mod xmp;
