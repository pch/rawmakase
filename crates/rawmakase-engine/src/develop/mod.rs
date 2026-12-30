//! Headless RAW development: recipes, geometry, color and detail rendering.
pub mod ai_denoise;
mod auto;
mod basic_tone;
mod basic_tone_data;
pub mod black_white;
pub(crate) mod calibration;
pub mod clarity;
mod clarity_rule;
mod clarity_rule_data;
pub mod color;
pub mod color_grade;
mod color_grade_curves;
pub mod color_mixer;
pub mod color_noise;
mod crop_constraint;
pub mod cube_lut;
pub mod draft;
// Develop code names the curve primitives as `develop::curve`, where they began.
use crate::color::curve;
pub mod effects;
mod export_image;
pub mod filters;
#[cfg(test)]
mod filters_tests;
mod geometry;
pub mod gpu;
pub mod guided;
mod hdr_highlights;
mod image_space;
mod laplacian;
mod local_tone;
mod local_tone_rule;
mod local_tone_rule_data;
mod local_tone_rule_ext_data;
mod local_tone_rule_pair_data;
mod luminance_noise;
pub mod masks;
mod negative;
#[cfg(test)]
mod orientation;
pub mod parametric;
mod pipeline;
pub mod point_color;
mod preview_renderer;
mod pyramid;
mod rule_dump;
pub mod sharpening;
mod slots;
pub mod targeted;
pub mod texture;
mod tone_lut;
pub mod upright;
pub use ai_denoise::{AiSource, effective_base};
pub use export_image::{ExportFormat, ExportImage, ExportPixels};
pub use gpu::{
    EXPORT_GPU_ENV, ExportBackend, ExportBackendPolicy, ExportBackendStatus, ExportFallbackKind,
};
pub use preview_renderer::{PreviewRenderer, render_fitted, render_fitted_with_filters};
pub mod quality;
mod recipe;
pub mod red_eye;
pub mod rendered;
pub mod retouch;
mod scene_tone;
pub(crate) mod sdr_rendition;
mod sdr_rendition_data;
pub(crate) mod sdr_tonemap;
mod stage_cache;
mod threshold;
pub use sdr_tonemap::hdr_rendered;
pub use threshold::{HdrMarks, HdrThreshold};
pub mod thumbnails;

pub use crate::color::{mul, srgb_encode};
pub use auto::{AutoTone, Measures, auto_tone, auto_tone_basis, auto_white_balance};
pub use black_white::{AutoMix, ColorSpread};
pub use cube_lut::{
    CubeLut, DEFAULT_LUT_SIZE, MAX_LUT_SIZE, MIN_LUT_SIZE, bake_cube_lut, export_cube_lut,
};
pub use geometry::{Geometry, rendered_crop};
pub use image_space::ViewMapping;
pub use negative::{
    AutoLevels, FilmBaseRefusal, auto_negative, film_base_pick, negatives_rendered,
};
pub(crate) use pipeline::{Camera, camera_stage, render_base};
pub use pipeline::{
    MeasureCrop, neutral_pick, pick_fringe, preview, render, render_export,
    render_export_with_filters, render_export_with_sharpening, render_region,
    render_region_with_ai, render_with_ai, render_with_filters,
};
pub use quality::{
    CameraRawSdrRender, check_hdr_master, render_camera_raw_sdr_preview_with_filters,
    render_camera_raw_sdr_with_filters, render_camera_raw_sdr_with_sharpening, render_hdr,
    render_hdr_and_camera_raw_sdr_with_filters, render_hdr_preview,
    render_hdr_preview_with_filters, render_hdr_region, render_hdr_region_with_filters,
    render_hdr_with_filters, threshold_master, threshold_master_with_filters,
};
