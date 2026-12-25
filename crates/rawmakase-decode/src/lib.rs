//! Opening and decoding photos: RAW files read by RAWmakase's own decoders ([`raw`]),
//! color management of what is shown and exported ([`color_management`]) and color
//! difference ([`color_difference`]), RAWmakase's own demosaicing (`demosaic`),
//! opening a photo ([`photo`]) and its full-size decode through the decode cache
//! ([`decode`], [`decode_cache`]), and opening a JPEG, PNG, TIFF, WebP, AVIF, HEIF or
//! JPEG XL, which is not developed ([`raster`]). It also holds what AI Denoise needs
//! from a decode, with no model knowledge ([`ai`]), fitting Camera Look to a RAW's
//! embedded JPEG ([`camera_look`]), measuring a profile on a photo of a color chart
//! ([`color_checker`]), and the command line's regression and diagnosis
//! tools ([`dev`]). What a file says of itself without being developed (its
//! info and capture time) is [`file_info`]. Editable previews, the reduced copies Develop edits an
//! offline photo from, are opened by [`editable_preview`]; export writes them.
//!
//! No C library is built or bundled: a HEIC's pixels come from the operating
//! system's ImageIO or Windows Imaging Component on macOS and Windows, and
//! elsewhere from the system's libheif, opened at run time. Highlight recovery
//! after a decode is the renderer's (crates/rawmakase-engine).
use rawmakase_engine::develop;
use rawmakase_model::{camera_data, camera_profiles, dng, optics, storage, tiff};

pub mod ai;
pub mod camera_look;
pub mod color_checker;
pub mod color_difference;
pub mod color_management;
pub mod decode;
pub mod decode_cache;
mod demosaic;
pub mod dev;
pub mod editable_preview;
pub mod file_info;
pub mod libraries;
pub mod photo;
pub mod raster;
pub mod raw;
