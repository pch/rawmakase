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
pub(crate) fn model_dir() -> PathBuf {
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
    cancel
        .check("Depth estimation cancelled")
        .map_err(|e| e.to_string())?;
    if !pack::is_installed_in(pack_dir) {
        return Err(
            "the depth model is not installed; download it from the Depth Range panel".into(),
        );
    }
    let mut model = load_model(pack_dir, runtime_candidates)?;
    estimate_with(&mut model, image, recipe, cancel)
}

/// Loads `DepthModel` on the CPU execution provider.
///
/// ONNX Runtime's CoreML EP fails to initialize external-data ONNX graphs
/// (`model.onnx` + `model.onnx_data`) with `!model_path.empty() was false`,
/// whereas CPU inference on Depth Anything V2 Small runs in ~250–460 ms on
/// Apple Silicon with no stderr error spam or wasted fallback attempt.
fn load_model(pack_dir: &Path, runtime_candidates: &[PathBuf]) -> Result<DepthModel, String> {
    let cpu = LoadOptions {
        runtime: runtime_candidates.to_vec(),
        provider: Some(Provider::Cpu),
        threads: None,
    };
    DepthModel::load(pack_dir, &cpu).map_err(|e| e.to_string())
}

/// Runs depth estimation with an arbitrary [`DepthEstimator`] (the real ONNX
/// [`DepthModel`] in production, or a deterministic stand-in in tests).
fn estimate_with<E: DepthEstimator>(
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
    let depth = BitmapMask {
        id: map.id().to_string(),
        width: depth_map.width,
        height: depth_map.height,
        sampling: BITMAP_SAMPLING,
        source: Some(BitmapSource {
            feature: FEATURE_DEPTH.into(),
            model: depth_map.model,
            input: crate::develop::masks::selection_image_key(input.width, input.height, &rgb),
        }),
    };
    cancel
        .check("Depth estimation cancelled")
        .map_err(|e| e.to_string())?;
    Ok(Generated { depth, map })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawmakase_depth::DepthMap;
    use rawmakase_inference::InferenceError;

    struct Flat;
    impl DepthEstimator for Flat {
        fn estimate(
            &mut self,
            _rgb: &[u8],
            _width: u32,
            _height: u32,
            _cancel: Cancel<'_>,
        ) -> Result<DepthMap, InferenceError> {
            Ok(DepthMap {
                width: 2,
                height: 1,
                data: vec![0, 65_535],
                model: "test".into(),
            })
        }
    }

    fn photo(value: f32) -> CameraImage {
        let (width, height) = (16, 12);
        CameraImage {
            recovered: Default::default(),
            width,
            height,
            pixels: vec![[value; 3]; (width * height) as usize].into(),
            metadata: crate::camera_data::Metadata {
                width,
                height,
                wb: [1.; 3],
                daylight_wb: [1.; 3],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }
    }

    /// The recorded input tells photos of one size apart, and stays the same
    /// for the same photo.
    #[test]
    fn provenance_identifies_the_pixels_the_model_was_given() {
        let input = |value: f32| {
            let image = photo(value);
            let made = estimate_with(&mut Flat, &image, &Recipe::default(), Cancel::NEVER).unwrap();
            made.depth.source.unwrap().input
        };
        assert_eq!(input(0.05), input(0.05));
        assert_ne!(input(0.05), input(0.4));
    }
}
