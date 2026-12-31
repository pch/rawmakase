//! Headless desktop orchestration for Depth Range masks:
//! - [`model_dir`]: where the pinned Depth Anything V2 Small ONNX pack is
//!   installed; installing and removing it is [`crate::app::develop::model_installer`]'s.
//! - [`estimate_on_image`]: renders the camera-oriented uncropped sRGB input
//!   ([`crate::develop::masks::selection_input`]), runs `rawmakase-depth` through
//!   `rawmakase-inference`'s shared ONNX Runtime, and prepares the 16-bit
//!   normalized depth map (`0` = Near, `65535` = Far) for `mask_assets`, where
//!   the editor publishes it once it accepts the non-stale result.
use crate::camera_data::CameraImage;
use crate::model::masks::{BITMAP_SAMPLING, BitmapMask, BitmapSource, FEATURE_DEPTH};
use crate::model::recipe::Recipe;
use crate::storage::bitmaps::Bitmap;
use crate::storage::mask_assets;
use rawmakase_cancel::Cancel;
use rawmakase_depth::{DepthEstimator, DepthModel, pack};
use rawmakase_inference::runtime::{LoadOptions, Provider};
use std::path::{Path, PathBuf};

/// Output of a completed off-thread depth map estimation run.
#[derive(Clone, Debug)]
pub struct Generated {
    /// Asset descriptor stored in `MaskShape::DepthRange { depth, .. }`.
    pub depth: BitmapMask,
    /// Prepared 16-bit depth map raster, not yet published to `mask_assets`:
    /// published only when the UI thread accepts the non-stale result.
    pub map: mask_assets::Prepared,
}

/// Depth Range's pack folder under this computer's local data folder.
pub fn model_dir() -> PathBuf {
    pack::dir(&crate::environment::local_data_dir())
}

/// Runs monocular depth estimation on `image` with `recipe` using the pinned
/// ONNX pack in `pack_dir` and returns the prepared 16-bit depth map.
pub fn estimate_on_image(
    image: &CameraImage,
    recipe: &Recipe,
    pack_dir: &Path,
    runtime_candidates: &[PathBuf],
    cancel: Cancel<'_>,
) -> Result<Generated, String> {
    if !pack::is_installed_in(pack_dir) {
        return Err(
            "the depth model is not installed; download it from the Depth Range panel".into(),
        );
    }
    let mut model = load_model(pack_dir, runtime_candidates)?;
    estimate_with(&mut model, image, recipe, cancel)
}

/// Loads `DepthModel`, preferring CoreML on Apple Silicon and falling back to
/// CPU if the accelerated provider cannot compile the dynamic-shape graph.
fn load_model(pack_dir: &Path, runtime_candidates: &[PathBuf]) -> Result<DepthModel, String> {
    if cfg!(target_vendor = "apple") {
        let coreml = LoadOptions {
            runtime: runtime_candidates.to_vec(),
            provider: Some(Provider::CoreML),
            threads: None,
        };
        if let Ok(model) = DepthModel::load(pack_dir, &coreml) {
            return Ok(model);
        }
    }
    let cpu = LoadOptions {
        runtime: runtime_candidates.to_vec(),
        provider: Some(Provider::Cpu),
        threads: None,
    };
    DepthModel::load(pack_dir, &cpu).map_err(|e| e.to_string())
}

/// Runs depth estimation with an arbitrary [`DepthEstimator`] (the real ONNX
/// [`DepthModel`] in production, or a deterministic stand-in in tests).
pub fn estimate_with<E: DepthEstimator>(
    estimator: &mut E,
    image: &CameraImage,
    recipe: &Recipe,
    cancel: Cancel<'_>,
) -> Result<Generated, String> {
    cancel
        .check("Depth estimation cancelled")
        .map_err(|e| e.to_string())?;
    let input = crate::develop::masks::selection_input(image, recipe, cancel)
        .map_err(|e| format!("{e:#}"))?;
    let rgb = input.rgb8();
    let depth_map = estimator
        .estimate(&rgb, input.width, input.height, cancel)
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::with_capacity(depth_map.data.len() * 2);
    for sample in &depth_map.data {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    let bitmap = Bitmap {
        width: depth_map.width,
        height: depth_map.height,
        channels: 1,
        depth: 2,
        data: bytes,
    };
    let map = mask_assets::prepare(bitmap).map_err(|e| format!("{e:#}"))?;
    let input_tag = format!("{}x{}", input.width, input.height);
    let depth = BitmapMask {
        id: map.id().to_string(),
        width: depth_map.width,
        height: depth_map.height,
        sampling: BITMAP_SAMPLING,
        source: Some(BitmapSource {
            feature: FEATURE_DEPTH.into(),
            model: depth_map.model,
            input: input_tag,
        }),
    };
    cancel
        .check("Depth estimation cancelled")
        .map_err(|e| e.to_string())?;
    Ok(Generated { depth, map })
}
