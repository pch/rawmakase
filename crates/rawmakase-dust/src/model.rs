//! The loaded dust network: a pack's model in an ONNX Runtime session, one tile
//! at a time, through `rawmakase-inference`'s shared process-wide runtime.
use crate::InferenceError;
use crate::contract::Pack;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::TensorRef;
use rawmakase_cancel::Cancel;
use rawmakase_inference::runtime::{self, LoadOptions, Provider};

/// What answers one square tile: a confidence in 0 to 1 per pixel (`side` × `side`
/// row by row) for a planar tile of `channels` × `side` × `side` inputs.
pub trait TileModel {
    fn run(
        &mut self,
        input: &[f32],
        side: usize,
        cancel: Cancel<'_>,
    ) -> Result<Vec<f32>, InferenceError>;
}

/// A dust model pack's network, loaded through `rawmakase-inference`.
pub struct DustModel {
    session: Session,
    pack: Pack,
    provider: Provider,
}

impl DustModel {
    /// Opens the runtime `options` lists and the network of `pack`.
    pub fn load(pack: Pack, options: &LoadOptions) -> Result<Self, InferenceError> {
        let provider = options.provider.unwrap_or_default();
        let environment = runtime::load_runtime_with(options)?;
        let threads = options
            .threads
            .unwrap_or_else(runtime::default_threads)
            .max(1);
        let path = pack.model_path();
        let session = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // The bytes [`Pack::open`] verified, not the file opened again.
            runtime::build_session_from_memory(
                &environment,
                &path,
                &pack.weights,
                threads,
                GraphOptimizationLevel::All,
                provider,
            )
        }))
        .map_err(|_| {
            InferenceError::Failed("ONNX Runtime panicked while loading the model".into())
        })??;
        let model = Self {
            session,
            pack,
            provider,
        };
        model.check_signature()?;
        Ok(model)
    }

    fn check_signature(&self) -> Result<(), InferenceError> {
        let contract = &self.pack.contract;
        let has_input = self
            .session
            .inputs()
            .iter()
            .any(|i| i.name() == contract.input.name);
        let has_output = self
            .session
            .outputs()
            .iter()
            .any(|o| o.name() == contract.output.name);
        if !has_input || !has_output {
            return Err(InferenceError::ModelInvalid(format!(
                "the model has no input `{}` or no output `{}`",
                contract.input.name, contract.output.name
            )));
        }
        Ok(())
    }

    pub fn pack(&self) -> &Pack {
        &self.pack
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// Runs the network on one `[1, channels, height, width]` planar tensor and
    /// returns its `[1, 1, height, width]` answer, checked finite and in `0..=1`.
    pub fn run_tensor(
        &mut self,
        input: &[f32],
        width: usize,
        height: usize,
        cancel: Cancel<'_>,
    ) -> Result<Vec<f32>, InferenceError> {
        runtime::cancelled(cancel)?;
        let channels = self.pack.contract.input.channels;
        let expected_len = channels
            .checked_mul(width)
            .and_then(|n| n.checked_mul(height))
            .ok_or_else(|| {
                InferenceError::Failed(format!(
                    "a tensor of {channels} × {width} × {height} overflows"
                ))
            })?;
        if input.len() != expected_len || expected_len == 0 {
            return Err(InferenceError::Failed(format!(
                "a tensor of {} values is not {channels} × {width} × {height}",
                input.len()
            )));
        }
        let (input_name, output_name) = (
            self.pack.contract.input.name.clone(),
            self.pack.contract.output.name.clone(),
        );
        let session = &mut self.session;
        let out = runtime::guarded(cancel, |options| {
            let tensor = TensorRef::from_array_view(([1usize, channels, height, width], input))
                .map_err(runtime::failed)?;
            let outputs = session
                .run_with_options(ort::inputs![input_name.as_str() => tensor], options)
                .map_err(runtime::failed)?;
            let output = outputs.get(output_name.as_str()).ok_or_else(|| {
                InferenceError::ModelInvalid(format!("the model has no output `{output_name}`"))
            })?;
            let (shape, data) = output
                .try_extract_tensor::<f32>()
                .map_err(runtime::failed)?;
            let expected = [1, 1, height as i64, width as i64];
            if **shape != expected {
                return Err(InferenceError::OutputInvalid(format!(
                    "the model answered with shape {shape:?}, expected {expected:?}"
                )));
            }
            Ok(data.to_vec())
        })?;
        if let Some(bad) = out.iter().find(|v| !(0. ..=1.).contains(*v)) {
            return Err(InferenceError::OutputInvalid(format!(
                "the model answered {bad}, outside 0 to 1"
            )));
        }
        Ok(out)
    }
}

impl TileModel for DustModel {
    fn run(
        &mut self,
        input: &[f32],
        side: usize,
        cancel: Cancel<'_>,
    ) -> Result<Vec<f32>, InferenceError> {
        self.run_tensor(input, side, side, cancel)
    }
}
