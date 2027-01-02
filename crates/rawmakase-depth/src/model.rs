//! The loaded depth network: Depth Anything V2 Small in an ONNX Runtime
//! session, run through `rawmakase-inference`'s shared process-wide runtime.
use crate::InferenceError;
use crate::pack;
use crate::preprocess;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::TensorRef;
use rawmakase_cancel::Cancel;
use rawmakase_inference::runtime::{self, LoadOptions, Provider};
use std::path::Path;

/// A normalized 16-bit depth map (`0` = Near, `65535` = Far) covering the
/// camera-oriented default-crop image frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DepthMap {
    pub width: u32,
    pub height: u32,
    /// Row-major `width × height` normalized depth samples (`0` = Near, `65535` = Far).
    pub data: Vec<u16>,
    /// Model provenance string recorded in the mask component.
    pub model: String,
}

/// Estimates a normalized 16-bit depth map from an 8-bit sRGB RGB image.
/// Implemented by [`DepthModel`] for real ONNX inference and by test doubles.
pub trait DepthEstimator {
    fn estimate(
        &mut self,
        rgb: &[u8],
        width: u32,
        height: u32,
        cancel: Cancel<'_>,
    ) -> Result<DepthMap, InferenceError>;
}

/// Depth Anything V2 Small loaded through `rawmakase-inference`.
pub struct DepthModel {
    session: Session,
    provider: Provider,
}

impl DepthModel {
    /// Opens the runtime `options` lists and the Depth Anything V2 Small pack in `dir`.
    pub fn load(dir: &Path, options: &LoadOptions) -> Result<Self, InferenceError> {
        let provider = options.provider.unwrap_or_default();
        let environment = runtime::load_runtime_with(options)?;
        runtime::check_files(dir, &pack::files())?;
        let threads = options
            .threads
            .unwrap_or_else(runtime::default_threads)
            .max(1);
        let graph_path = dir.join(pack::GRAPH_FILE.name);
        let session = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime::build_session(
                &environment,
                &graph_path,
                threads,
                GraphOptimizationLevel::All,
                provider,
            )
        }))
        .map_err(|_| {
            InferenceError::Failed("ONNX Runtime panicked while loading the depth model".into())
        })??;
        let model = Self { session, provider };
        model.check_signature()?;
        Ok(model)
    }

    fn check_signature(&self) -> Result<(), InferenceError> {
        let has_input = self
            .session
            .inputs()
            .iter()
            .any(|i| i.name() == pack::INPUT_NAME);
        let has_output = self
            .session
            .outputs()
            .iter()
            .any(|o| o.name() == pack::OUTPUT_NAME);
        if !has_input || !has_output {
            return Err(InferenceError::ModelInvalid(format!(
                "the depth model has no input `{}` or no output `{}`",
                pack::INPUT_NAME,
                pack::OUTPUT_NAME
            )));
        }
        Ok(())
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// Runs the network on a `[1, 3, height, width]` planar normalized tensor
    /// and returns the raw disparity plane (`height × width` `f32`).
    pub fn run_tensor(
        &mut self,
        input: &[f32],
        width: usize,
        height: usize,
        cancel: Cancel<'_>,
    ) -> Result<Vec<f32>, InferenceError> {
        runtime::cancelled(cancel)?;
        let expected_len = 3usize
            .checked_mul(width)
            .and_then(|n| n.checked_mul(height))
            .ok_or_else(|| {
                InferenceError::Failed(format!("a tensor of 3 × {width} × {height} overflows"))
            })?;
        if input.len() != expected_len || expected_len == 0 {
            return Err(InferenceError::Failed(format!(
                "a tensor of {} values is not 3 × {width} × {height}",
                input.len()
            )));
        }
        let session = &mut self.session;
        runtime::guarded(cancel, |options| {
            let tensor = TensorRef::from_array_view(([1usize, 3, height, width], input))
                .map_err(runtime::failed)?;
            let outputs = session
                .run_with_options(ort::inputs![pack::INPUT_NAME => tensor], options)
                .map_err(runtime::failed)?;
            let output = outputs.get(pack::OUTPUT_NAME).ok_or_else(|| {
                InferenceError::ModelInvalid(format!(
                    "the depth model has no output `{}`",
                    pack::OUTPUT_NAME
                ))
            })?;
            let (shape, data) = output
                .try_extract_tensor::<f32>()
                .map_err(runtime::failed)?;
            let h = height as i64;
            let w = width as i64;
            let valid_shape = **shape == [1, h, w] || **shape == [1, 1, h, w];
            if !valid_shape {
                return Err(InferenceError::OutputInvalid(format!(
                    "the depth model answered with shape {shape:?}, expected [1, {h}, {w}]"
                )));
            }
            Ok(data.to_vec())
        })
    }
}

impl DepthEstimator for DepthModel {
    fn estimate(
        &mut self,
        rgb: &[u8],
        width: u32,
        height: u32,
        cancel: Cancel<'_>,
    ) -> Result<DepthMap, InferenceError> {
        runtime::cancelled(cancel)?;
        let expected_rgb = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(3));
        if width == 0 || height == 0 || expected_rgb.is_none_or(|len| rgb.len() < len) {
            return Err(InferenceError::Failed(
                "the input image for depth estimation is empty or truncated".into(),
            ));
        }
        let (dst_w, dst_h) = preprocess::model_dimensions(width, height);
        let tensor = preprocess::prepare_tensor(rgb, width, height, dst_w, dst_h);
        runtime::cancelled(cancel)?;
        let disparity = self.run_tensor(&tensor, dst_w, dst_h, cancel)?;
        let data = preprocess::disparity_to_depth_u16(&disparity);
        Ok(DepthMap {
            width: dst_w as u32,
            height: dst_h as u32,
            data,
            model: pack::model_provenance(),
        })
    }
}
