//! The selection models' sessions: Subject's three networks and Sky's one, loaded
//! through the ONNX Runtime that [`rawmakase_inference::runtime`] opens.

use rawmakase_cancel::Cancel;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ort::environment::Environment;
use ort::session::Session as OrtSession;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::TensorRef;
use rawmakase_inference::InferenceError;
use rawmakase_inference::runtime::{
    LoadOptions, Provider, build_session, build_session_from_memory, cancelled, check_files,
    default_threads, failed, guarded, load_runtime_with, view,
};

use crate::auto::{self, SIDE};
use crate::kinds::Kinds;
use crate::manifest::{ModelSpec, PANOPTIC, SKY, SUBJECT, all_files, decoder_files, sky_files};
use crate::networks::{self, Input, PanopticAnswer, SkyAnswer, Tensor, names};
use crate::onnx_patch;
use crate::panoptic::{self, Labels};
use crate::process::{self, Coverage, Prompt, RgbImage};

/// Namespace for loading the selection model.
pub struct Subject;

impl Subject {
    /// Opens the runtime `options` names and the model in folder `dir`.
    pub fn load_with(dir: &Path, options: &LoadOptions) -> Result<Session, InferenceError> {
        let environment = load_runtime_with(options)?;
        let spec = SUBJECT;
        check_files(dir, &all_files())?;
        let threads = options.threads.unwrap_or_else(default_threads).max(1);
        let provider = options.provider.unwrap_or_default();
        // The runtime API panics on internal misuse; a panic must never reach
        // the app from a background job.
        let (encoder, decoder, panoptic) = catch_unwind(AssertUnwindSafe(|| {
            Ok::<_, InferenceError>((
                build_session(
                    &environment,
                    &dir.join(spec.encoder_file),
                    threads,
                    GraphOptimizationLevel::All,
                    provider,
                )?,
                Decoder::network(&environment, dir, threads, provider)?,
                // The half-precision graph breaks the full fusion pass.
                build_session(
                    &environment,
                    &dir.join(PANOPTIC.file.name),
                    threads,
                    GraphOptimizationLevel::Level1,
                    provider,
                )?,
            ))
        }))
        .map_err(|_| {
            InferenceError::Failed("ONNX Runtime panicked while loading the model".into())
        })??;
        Ok(Session {
            encoder,
            panoptic,
            decoder: Decoder {
                network: decoder,
                spec,
                provider,
            },
        })
    }

    /// Opens the runtime `options` names and SAM 2's decoder alone in folder `dir`,
    /// which needs only the decoder's files ([`decoder_files`]).
    pub fn load_decoder(dir: &Path, options: &LoadOptions) -> Result<Decoder, InferenceError> {
        let environment = load_runtime_with(options)?;
        let spec = SUBJECT;
        check_files(dir, &decoder_files())?;
        let threads = options.threads.unwrap_or_else(default_threads).max(1);
        let provider = options.provider.unwrap_or_default();
        let network = catch_unwind(AssertUnwindSafe(|| {
            Decoder::network(&environment, dir, threads, provider)
        }))
        .map_err(|_| {
            InferenceError::Failed("ONNX Runtime panicked while loading the model".into())
        })??;
        Ok(Decoder {
            network,
            spec,
            provider,
        })
    }
}

/// Namespace for loading the sky model.
pub struct Sky;

impl Sky {
    /// Opens the runtime as [`Subject::load_with`] does and the sky model in folder `dir`.
    pub fn load_with(dir: &Path, options: &LoadOptions) -> Result<SkySession, InferenceError> {
        let (network, provider) = Self::network(dir, options)?;
        Ok(SkySession {
            network: Some((network, provider)),
            provider,
            last: None,
            dir: dir.to_path_buf(),
            options: options.clone(),
            #[cfg(target_vendor = "apple")]
            gpu: None,
            gpu_failure: None,
        })
    }

    /// The sky model in folder `dir` on Apple Silicon's GPU, converted for Core ML
    /// (`core_ml`, on Apple platforms only), where this computer can run it; elsewhere as
    /// [`Sky::load_with`]. A photo whose input size the converted model has no function for
    /// is selected with ONNX Runtime as [`Sky::load_with`] would, opened with `options`
    /// when first needed, and so is every photo after the converted model failed.
    pub fn load_on_gpu(dir: &Path, options: &LoadOptions) -> Result<SkySession, InferenceError> {
        #[cfg(target_vendor = "apple")]
        if crate::core_ml::supported() {
            check_files(dir, &sky_files())?;
            return Ok(SkySession {
                network: None,
                provider: Provider::CoreML,
                last: None,
                dir: dir.to_path_buf(),
                options: options.clone(),
                gpu: Some(crate::core_ml::CoreMlSky::new(dir)),
                gpu_failure: None,
            });
        }
        Self::load_with(dir, options)
    }

    /// ONNX Runtime's session of the sky model in folder `dir`, and the provider it
    /// accepted.
    fn network(
        dir: &Path,
        options: &LoadOptions,
    ) -> Result<(OrtSession, Provider), InferenceError> {
        let environment = load_runtime_with(options)?;
        check_files(dir, &sky_files())?;
        let threads = options.threads.unwrap_or_else(default_threads).max(1);
        let provider = options.provider.unwrap_or_default();
        let path = dir.join(SKY.file.name);
        let model = onnx_patch::read_for_patch(&path, SKY.logits)
            .map_err(|e| {
                InferenceError::ModelInvalid(format!("cannot read {}: {e}", path.display()))
            })
            .and_then(|file| onnx_patch::expose_output(file, SKY.logits))?;
        let network = catch_unwind(AssertUnwindSafe(|| {
            build_session_from_memory(
                &environment,
                &path,
                &model,
                threads,
                GraphOptimizationLevel::All,
                provider,
            )
        }))
        .map_err(|_| {
            InferenceError::Failed("ONNX Runtime panicked while loading the model".into())
        })??;
        Ok((network, provider))
    }
}

/// The loaded sky model. One run at a time; dropping it releases the model's memory.
pub struct SkySession {
    /// ONNX Runtime's session and the provider it accepted: opened when the session is, or,
    /// beside the converted model, when a photo first needs it.
    network: Option<(OrtSession, Provider)>,
    provider: Provider,
    last: Option<SkyTimings>,
    /// The model's folder and the options ONNX Runtime's session is opened with.
    dir: PathBuf,
    options: LoadOptions,
    /// The converted model on the GPU ([`Sky::load_on_gpu`]), until it fails.
    #[cfg(target_vendor = "apple")]
    gpu: Option<crate::core_ml::CoreMlSky>,
    /// Why the converted model was let go of, until [`SkySession::take_gpu_failure`].
    gpu_failure: Option<InferenceError>,
}

/// Where the time of one [`SkySession::select`] went.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyTimings {
    /// Preparing the input, running the model and reading its classes into kinds.
    pub model: Duration,
    /// Everything after the model: the sky's edge, [`SkyTimings::modes`] included.
    pub edge: Duration,
    /// The part of [`SkyTimings::edge`] spent weighing and running the edge modes, beyond
    /// the model's answer snapped to the photo.
    pub modes: Duration,
    /// Whether the sparse mode ran (a crown in the photo).
    pub sparse: bool,
    /// Whether the dense mode ran (a lattice the model is sure of).
    pub dense: bool,
}

impl SkySession {
    /// The provider the runtime accepted, as [`Session::provider`]. Beside the converted
    /// model ([`Sky::load_on_gpu`]), the one the last selection ran on:
    /// [`Provider::CoreML`] for the converted model on the GPU.
    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// Why the converted model failed and was let go of, once: the selection itself goes on
    /// on the CPU, so this is the only place the reason is kept, for the caller's log.
    pub fn take_gpu_failure(&mut self) -> Option<InferenceError> {
        self.gpu_failure.take()
    }

    /// Where the time of the last successful [`SkySession::select`] went.
    pub fn last_timings(&self) -> Option<SkyTimings> {
        self.last
    }

    /// The photo's sky as coverage in its frame, all zero when there is none. A few
    /// seconds; cancellable.
    pub fn select(
        &mut self,
        image: &RgbImage,
        cancel: Cancel<'_>,
    ) -> Result<Coverage, InferenceError> {
        let started = Instant::now();
        self.last = None;
        cancelled(cancel)?;
        let input = networks::sky_input(image)?;
        cancelled(cancel)?;
        let answered = self.on_gpu(&input);
        // The converted model's run can't be cancelled: a cancel that came meanwhile is
        // seen here, before its answer is used or ONNX Runtime is opened in its place.
        cancelled(cancel)?;
        let (answer, kinds) = match answered {
            Some(answer) => answer,
            None => self.on_cpu(&input, cancel)?,
        };
        // The class scores are read into kinds: only the probability is kept for the edge.
        let SkyAnswer { probability, .. } = answer;
        let modelled = Instant::now();
        let (coverage, modes) = auto::sky_with_modes(
            image,
            &probability.data,
            input.width,
            input.height,
            &kinds,
            cancel,
        )?;
        self.last = Some(SkyTimings {
            model: modelled - started,
            edge: modelled.elapsed(),
            modes: modes.took,
            sparse: modes.sparse,
            dense: modes.dense,
        });
        Ok(coverage)
    }

    /// The converted model's answer for `input`, and the kinds of sky read from its class
    /// scores. `None` when there is no converted model or it has no function for the
    /// size; a failure lets go of it, so this photo and the later ones are selected on the
    /// CPU, and keeps why ([`SkySession::take_gpu_failure`]).
    #[cfg(target_vendor = "apple")]
    fn on_gpu(&mut self, input: &Input) -> Option<(SkyAnswer, Kinds)> {
        let gpu = self.gpu.as_mut()?;
        if !crate::core_ml::CoreMlSky::fits(input.width, input.height) {
            return None;
        }
        let answer = gpu
            .run(&input.tensor, input.width, input.height)
            .and_then(|answer| {
                let kinds = answer.kinds(input.width, input.height)?;
                Ok((answer, kinds))
            });
        match answer {
            Ok(answer) => {
                self.provider = Provider::CoreML;
                Some(answer)
            }
            Err(e) => {
                self.gpu = None;
                self.gpu_failure = Some(e);
                None
            }
        }
    }

    #[cfg(not(target_vendor = "apple"))]
    fn on_gpu(&mut self, _: &Input) -> Option<(SkyAnswer, Kinds)> {
        None
    }

    /// ONNX Runtime's answer for `input`, as [`SkySession::on_gpu`]'s, its session opened
    /// first when it is not yet.
    fn on_cpu(
        &mut self,
        input: &Input,
        cancel: Cancel<'_>,
    ) -> Result<(SkyAnswer, Kinds), InferenceError> {
        let (width, height) = (input.width, input.height);
        if self.network.is_none() {
            // Opening the session reads the whole sky model: not for a photo already cancelled.
            cancelled(cancel)?;
            self.network = Some(Sky::network(&self.dir, &self.options)?);
        }
        let (network, provider) = self.network.as_mut().expect("opened above");
        self.provider = *provider;
        guarded(cancel, |options| {
            let pixels =
                TensorRef::from_array_view(([1usize, 3, height, width], &input.tensor[..]))
                    .map_err(failed)?;
            let outputs = network
                .run_with_options(ort::inputs![names::PIXEL_VALUES => pixels], options)
                .map_err(failed)?;
            let get = |name: &str| {
                let output = outputs.get(name).ok_or_else(|| {
                    InferenceError::ModelInvalid(format!("the sky model has no output `{name}`"))
                })?;
                output.try_extract_tensor::<f32>().map_err(failed)
            };
            let (shape, probability) = get(names::SKY)?;
            let probability = Tensor::from_runtime(shape, probability)?;
            let (shape, logits) = get(SKY.logits)?;
            let answer = SkyAnswer {
                probability,
                scores: Tensor::from_runtime(shape, logits)?,
            };
            let kinds = answer.kinds(width, height)?;
            Ok((answer, kinds))
        })
    }
}

/// What the image encoder made of one photo: reused for every click on it. The
/// photo itself is kept for the edge refinement of each result.
pub struct Embedding {
    features: [([usize; 4], Vec<f32>); 3],
    image: RgbImage,
}
impl Embedding {
    /// The image encoder's three outputs for `image` ([`names::ENCODER_OUTPUTS`], each
    /// `[1, channels, height, width]`, none of them empty), from a run on [`networks::encoder_input`] of it:
    /// for an app that runs the encoder its own way. Checked as
    /// [`Session::embed`]'s are.
    pub fn from_outputs(outputs: [Tensor; 3], image: RgbImage) -> Result<Self, InferenceError> {
        process::check_image(&image)?;
        let checked = |output: Tensor| match output.dims::<4>("an encoder output")? {
            dims @ [1, ..] if !dims.contains(&0) => Ok((dims, output.data)),
            _ => Err(InferenceError::OutputInvalid(format!(
                "an encoder output has shape {:?}",
                output.shape
            ))),
        };
        let [f0, f1, f2] = outputs.map(checked);
        Ok(Embedding {
            features: [f0?, f1?, f2?],
            image,
        })
    }

    /// Bytes held.
    pub fn bytes(&self) -> usize {
        self.features
            .iter()
            .map(|(_, v)| v.len() * 4)
            .sum::<usize>()
            + self.image.data.len()
    }
}

/// A loaded model: the image encoder, the panoptic model and SAM 2's decoder. Not
/// `Sync`: one run at a time per session, which is also what ONNX Runtime's `Run`
/// expects here. Dropping it releases the model's memory.
pub struct Session {
    encoder: OrtSession,
    panoptic: OrtSession,
    decoder: Decoder,
}

/// SAM 2's prompt encoder and mask decoder alone ([`Subject::load_decoder`]): what
/// answers a prompt on an embedding, and finishes Subject from an embedding and labels
/// made elsewhere. For an app that runs the image encoder and the panoptic model its
/// own way, which then loads one network of tens of megabytes, not three of hundreds.
/// Not `Sync`; dropping it releases the network's memory.
pub struct Decoder {
    network: OrtSession,
    spec: ModelSpec,
    provider: Provider,
}

/// What the models made of one photo: reused for every selection on it. Subject is chosen
/// from it without running a model again; clicks need the embedding.
pub struct Analysis {
    embedding: Embedding,
    /// What SAM 2 drew for each person and animal DETR found, together (0..=1, on the
    /// [`SIDE`] grid).
    subject_mask: Vec<f32>,
}
impl Analysis {
    /// The photo's people and animals as coverage in its frame, all zero when there are
    /// none.
    pub fn subject(&self) -> Result<Coverage, InferenceError> {
        auto::subject(&self.embedding.image, &self.subject_mask)
    }
    /// The embedding, for [`Session::segment`] or [`Decoder::segment`].
    pub fn embedding(&self) -> &Embedding {
        &self.embedding
    }
    /// Bytes held.
    pub fn bytes(&self) -> usize {
        self.embedding.bytes() + self.subject_mask.len() * 4
    }
}

/// The result of segmenting a prompt: the chosen mask's coverage, plus which
/// distinct scope (`candidate` of `candidates`, ordered smallest to largest)
/// was returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentResult {
    pub coverage: Coverage,
    /// Index of this mask in the area-ordered candidates (`0..candidates`), or
    /// `0` when empty.
    pub candidate: usize,
    /// Number of distinct non-empty candidates SAM 2 offered (`0..=3`).
    pub candidates: usize,
}

/// All distinct unrefined candidate masks returned by a single SAM 2 decoder
/// run, ordered from tightest to broadest, so switching scopes or tweaking edge
/// controls reuses the cached decoder output without invoking ONNX again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawCandidates {
    width: usize,
    height: usize,
    candidates: Vec<Coverage>,
    default: usize,
}

impl RawCandidates {
    /// Selects `candidate` (clamped to `0..len()`), or the highest-scoring
    /// candidate when `None`. Returns all-zero coverage with `candidates == 0`
    /// when no object was found.
    pub fn pick(&self, candidate: Option<usize>) -> SegmentResult {
        let total = self.candidates.len();
        if total == 0 {
            return SegmentResult {
                coverage: Coverage {
                    width: self.width,
                    height: self.height,
                    data: vec![0; self.width * self.height],
                },
                candidate: 0,
                candidates: 0,
            };
        }
        let chosen = candidate.map_or(self.default, |i| i.min(total - 1));
        SegmentResult {
            coverage: self.candidates[chosen].clone(),
            candidate: chosen,
            candidates: total,
        }
    }

    /// Number of distinct non-empty candidates (`0..=3`).
    pub fn len(&self) -> usize {
        self.candidates.len()
    }

    /// Whether no object was found (`len() == 0`).
    pub fn is_empty(&self) -> bool {
        self.candidates.is_empty()
    }
}

/// The decoder's answer to one prompt.
struct Decoded {
    /// Three candidate masks' logits, one after the other.
    logits: Vec<f32>,
    scores: Vec<f32>,
    object: f32,
}

impl Session {
    pub fn spec(&self) -> &ModelSpec {
        &self.decoder.spec
    }

    /// The provider the runtime accepted for these sessions. Loading failed
    /// outright when a requested accelerator could not be registered, so this
    /// never names hardware the sessions were not built with.
    pub fn provider(&self) -> Provider {
        self.decoder.provider
    }

    /// Runs the image encoder on `image`. This is the expensive step (about a second);
    /// what it returns serves any number of [`Session::segment`] calls on the photo.
    ///
    /// `cancel` is checked before and polled while the network runs (which terminates
    /// the run), so a raised flag never yields an embedding.
    pub fn embed(
        &mut self,
        image: &RgbImage,
        cancel: Cancel<'_>,
    ) -> Result<Embedding, InferenceError> {
        embed_with(&mut self.encoder, image, cancel)
    }

    /// Everything Subject needs of a photo: the embedding, where DETR finds its people and
    /// animals, and SAM 2's outline of each. About two seconds; cancellable.
    pub fn analyze(
        &mut self,
        image: &RgbImage,
        cancel: Cancel<'_>,
    ) -> Result<Analysis, InferenceError> {
        // The two networks do not depend on each other: run them together.
        let (embedding, labels) = {
            let (encoder, panoptic) = (&mut self.encoder, &mut self.panoptic);
            std::thread::scope(|scope| {
                let embedding = scope.spawn(move || embed_with(encoder, image, cancel));
                let labels = panoptic_with(panoptic, image, cancel);
                let embedding = embedding.join().unwrap_or_else(|_| {
                    Err(InferenceError::Failed(
                        "the image encoder stopped unexpectedly".into(),
                    ))
                });
                (embedding, labels)
            })
        };
        self.decoder.analyze_from(embedding?, labels?, cancel)
    }

    /// [`Decoder::segment`] by this session's decoder.
    pub fn segment(
        &mut self,
        embedding: &Embedding,
        prompt: &Prompt,
        cancel: Cancel<'_>,
    ) -> Result<Coverage, InferenceError> {
        self.decoder.segment(embedding, prompt, cancel)
    }

    /// [`Decoder::segment_candidate`] by this session's decoder.
    pub fn segment_candidate(
        &mut self,
        embedding: &Embedding,
        prompt: &Prompt,
        candidate: Option<usize>,
        cancel: Cancel<'_>,
    ) -> Result<SegmentResult, InferenceError> {
        self.decoder
            .segment_candidate(embedding, prompt, candidate, cancel)
    }

    /// [`Decoder::segment_candidate_raw`] by this session's decoder.
    pub fn segment_candidate_raw(
        &mut self,
        embedding: &Embedding,
        prompt: &Prompt,
        candidate: Option<usize>,
        cancel: Cancel<'_>,
    ) -> Result<SegmentResult, InferenceError> {
        self.decoder
            .segment_candidate_raw(embedding, prompt, candidate, cancel)
    }

    /// [`Decoder::segment_raw_candidates`] by this session's decoder.
    pub fn segment_raw_candidates(
        &mut self,
        embedding: &Embedding,
        prompt: &Prompt,
        cancel: Cancel<'_>,
    ) -> Result<RawCandidates, InferenceError> {
        self.decoder
            .segment_raw_candidates(embedding, prompt, cancel)
    }

    /// [`Decoder::segment_candidate_with_edge`] by this session's decoder.
    pub fn segment_candidate_with_edge(
        &mut self,
        embedding: &Embedding,
        prompt: &Prompt,
        candidate: Option<usize>,
        edge: crate::refine::EdgeOptions,
        cancel: Cancel<'_>,
    ) -> Result<SegmentResult, InferenceError> {
        self.decoder
            .segment_candidate_with_edge(embedding, prompt, candidate, edge, cancel)
    }

    /// [`Decoder::analyze_from`] by this session's decoder.
    pub fn analyze_from(
        &mut self,
        embedding: Embedding,
        labels: Labels,
        cancel: Cancel<'_>,
    ) -> Result<Analysis, InferenceError> {
        self.decoder.analyze_from(embedding, labels, cancel)
    }
}

impl Decoder {
    /// SAM 2's decoder in folder `dir` as ONNX Runtime's session, as both
    /// [`Subject::load_with`] and [`Subject::load_decoder`] open it.
    fn network(
        environment: &Environment,
        dir: &Path,
        threads: usize,
        provider: Provider,
    ) -> Result<OrtSession, InferenceError> {
        build_session(
            environment,
            &dir.join(SUBJECT.decoder_file),
            threads,
            GraphOptimizationLevel::All,
            provider,
        )
    }

    /// The provider the runtime accepted for the decoder.
    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// The mask for `prompt` on an embedded photo, as 8-bit coverage at the photo's
    /// own size (capped at [`process::MAX_COVERAGE_SIDE`]), its edge moved onto the
    /// photo's. All zero when the model finds no object at the prompt.
    pub fn segment(
        &mut self,
        embedding: &Embedding,
        prompt: &Prompt,
        cancel: Cancel<'_>,
    ) -> Result<Coverage, InferenceError> {
        Ok(self
            .segment_candidate(embedding, prompt, None, cancel)?
            .coverage)
    }

    /// Like [`Decoder::segment`], returning a specific scope (`candidate`, ordered
    /// smallest to largest among the distinct non-empty candidates SAM 2 offered)
    /// when `candidate` is `Some`, or the highest-scoring candidate when `None`.
    pub fn segment_candidate(
        &mut self,
        embedding: &Embedding,
        prompt: &Prompt,
        candidate: Option<usize>,
        cancel: Cancel<'_>,
    ) -> Result<SegmentResult, InferenceError> {
        self.segment_candidate_with_edge(
            embedding,
            prompt,
            candidate,
            crate::refine::EdgeOptions::default(),
            cancel,
        )
    }

    /// Like [`Decoder::segment_candidate`], returning the resampled coverage
    /// *before* photo-guided edge refinement so callers can re-apply
    /// [`crate::refine::refine_with`] cheaply when only edge controls change.
    pub fn segment_candidate_raw(
        &mut self,
        embedding: &Embedding,
        prompt: &Prompt,
        candidate: Option<usize>,
        cancel: Cancel<'_>,
    ) -> Result<SegmentResult, InferenceError> {
        let decoded = self.decode(embedding, prompt, cancel)?;
        let (width, height) = process::output_size(&embedding.image);
        if decoded.object < 0.0 {
            return Ok(SegmentResult {
                coverage: Coverage {
                    width,
                    height,
                    data: vec![0; width * height],
                },
                candidate: 0,
                candidates: 0,
            });
        }
        let side = self.spec.mask_size;
        let (raw_index, chosen, total) = decoded.pick(side, candidate);
        if total == 0 {
            return Ok(SegmentResult {
                coverage: Coverage {
                    width,
                    height,
                    data: vec![0; width * height],
                },
                candidate: 0,
                candidates: 0,
            });
        }
        let coverage = process::postprocess(
            &decoded.logits[raw_index * side * side..(raw_index + 1) * side * side],
            &self.spec,
            width,
            height,
        )?;
        Ok(SegmentResult {
            coverage,
            candidate: chosen,
            candidates: total,
        })
    }

    /// Runs SAM 2's decoder once and returns all distinct non-empty candidates
    /// before edge refinement, ordered tightest to broadest, so callers can
    /// switch scopes or re-apply edge refinement without invoking ONNX again.
    pub fn segment_raw_candidates(
        &mut self,
        embedding: &Embedding,
        prompt: &Prompt,
        cancel: Cancel<'_>,
    ) -> Result<RawCandidates, InferenceError> {
        let decoded = self.decode(embedding, prompt, cancel)?;
        let (width, height) = process::output_size(&embedding.image);
        if decoded.object < 0.0 {
            return Ok(RawCandidates {
                width,
                height,
                candidates: Vec::new(),
                default: 0,
            });
        }
        let side = self.spec.mask_size;
        let (raw_indices, default) = decoded.distinct(side);
        let mut candidates = Vec::with_capacity(raw_indices.len());
        for raw_index in raw_indices {
            let coverage = process::postprocess(
                &decoded.logits[raw_index * side * side..(raw_index + 1) * side * side],
                &self.spec,
                width,
                height,
            )?;
            candidates.push(coverage);
        }
        Ok(RawCandidates {
            width,
            height,
            candidates,
            default,
        })
    }

    /// Like [`Decoder::segment_candidate`], refining the mask edge with `edge`.
    pub fn segment_candidate_with_edge(
        &mut self,
        embedding: &Embedding,
        prompt: &Prompt,
        candidate: Option<usize>,
        edge: crate::refine::EdgeOptions,
        cancel: Cancel<'_>,
    ) -> Result<SegmentResult, InferenceError> {
        let mut result = self.segment_candidate_raw(embedding, prompt, candidate, cancel)?;
        if result.candidates > 0 {
            crate::refine::refine_with(&mut result.coverage, &embedding.image, edge);
        }
        Ok(result)
    }

    /// [`Session::analyze`] from an embedding and the panoptic model's labels made
    /// elsewhere, by an app that runs those networks its own way
    /// ([`Embedding::from_outputs`], [`PanopticAnswer::labels`]): SAM 2's outline of each
    /// person and animal, by this decoder.
    pub fn analyze_from(
        &mut self,
        embedding: Embedding,
        labels: Labels,
        cancel: Cancel<'_>,
    ) -> Result<Analysis, InferenceError> {
        let side = self.spec.mask_size;
        debug_assert_eq!(side, SIDE);
        // Labels may be an app's own: each mask is on the grid before it is read.
        for instance in &labels.instances {
            auto::check(instance.mask.len())?;
        }
        let candidates = |decoded: &Decoded| -> Vec<Vec<bool>> {
            (0..3)
                .map(|k| {
                    decoded.logits[k * side * side..(k + 1) * side * side]
                        .iter()
                        .map(|l| *l > 0.0)
                        .collect()
                })
                .collect()
        };
        // Each person and animal: SAM 2 is asked for it with its box and points inside,
        // and the candidate that agrees best with what DETR found is kept (DETR's own
        // mask where none does).
        let mut subject_mask = vec![0f32; SIDE * SIDE];
        for (k, instance) in labels.instances.iter().enumerate() {
            let others: Vec<&panoptic::Instance> = labels
                .instances
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != k)
                .map(|(_, o)| o)
                .collect();
            let decoded = self.decode(&embedding, &auto::aim(instance, &others), cancel)?;
            let detr: Vec<bool> = instance.mask.iter().map(|v| *v > 0.5).collect();
            let best = candidates(&decoded)
                .into_iter()
                .enumerate()
                .map(|(c, mask)| (auto::iou(&mask, &detr), c))
                .max_by(|a, b| a.0.total_cmp(&b.0));
            let drawn = match best {
                Some((agreement, c)) if agreement >= 0.5 && decoded.object >= 0.0 => decoded.logits
                    [c * side * side..(c + 1) * side * side]
                    .iter()
                    .map(|l| 1.0 / (1.0 + (-l).exp()))
                    .collect::<Vec<f32>>(),
                _ => instance.mask.clone(),
            };
            for (m, d) in subject_mask.iter_mut().zip(&drawn) {
                *m = m.max(*d);
            }
        }
        Ok(Analysis {
            embedding,
            subject_mask,
        })
    }

    fn decode(
        &mut self,
        embedding: &Embedding,
        prompt: &Prompt,
        cancel: Cancel<'_>,
    ) -> Result<Decoded, InferenceError> {
        cancelled(cancel)?;
        prompt.validate()?;
        let (points, labels, bounds) = prompt.tensors(&self.spec);
        let n = labels.len();
        let boxes = bounds.len() / 4;
        let decoder = &mut self.network;
        let (logits, scores, object) = guarded(cancel, |options| {
            let [f0, f1, f2] = &embedding.features;
            let outputs = decoder
                .run_with_options(
                    ort::inputs![
                        names::DECODER_POINTS => TensorRef::from_array_view(([1usize, 1, n, 2], &points[..])).map_err(failed)?,
                        names::DECODER_LABELS => TensorRef::from_array_view(([1usize, 1, n], &labels[..])).map_err(failed)?,
                        names::DECODER_BOXES => TensorRef::from_array_view(([1usize, boxes, 4], &bounds[..])).map_err(failed)?,
                        names::ENCODER_OUTPUTS[0] => view(f0)?,
                        names::ENCODER_OUTPUTS[1] => view(f1)?,
                        names::ENCODER_OUTPUTS[2] => view(f2)?,
                    ],
                    options,
                )
                .map_err(failed)?;
            let get = |name: &str| -> Result<Vec<f32>, InferenceError> {
                let output = outputs.get(name).ok_or_else(|| {
                    InferenceError::ModelInvalid(format!("the decoder has no output `{name}`"))
                })?;
                let (_, data) = output.try_extract_tensor::<f32>().map_err(failed)?;
                Ok(data.to_vec())
            };
            Ok((
                get(names::DECODER_MASKS)?,
                get(names::DECODER_SCORES)?,
                get(names::DECODER_OBJECT)?,
            ))
        })?;
        let side = self.spec.mask_size;
        if scores.len() != 3
            || logits.len() != 3 * side * side
            || object.len() != 1
            || scores.iter().any(|s| !s.is_finite())
            || logits.iter().any(|l| !l.is_finite())
            || !object[0].is_finite()
        {
            return Err(InferenceError::OutputInvalid(format!(
                "the decoder returned {} masks of {} values",
                scores.len(),
                logits.len()
            )));
        }
        Ok(Decoded {
            logits,
            scores,
            object: object[0],
        })
    }
}

/// Masks with IoU at or above this threshold are treated as the same scope and
/// deduplicated so stepping between candidates always changes the selection.
const CANDIDATE_DEDUP_IOU: f32 = 0.92;

impl Decoded {
    /// The candidate the model rates highest.
    fn best(&self) -> usize {
        (0..3)
            .max_by(|a, b| self.scores[*a].total_cmp(&self.scores[*b]))
            .unwrap_or(0)
    }

    /// Distinct non-empty candidate raw indices ordered by mask area ascending
    /// (tightest to broadest), plus the position of the highest-scoring one.
    fn distinct(&self, side: usize) -> (Vec<usize>, usize) {
        let plane = side * side;
        let mut by_score: Vec<(usize, Vec<bool>, usize)> = (0..3)
            .filter_map(|k| {
                let mask: Vec<bool> = self.logits[k * plane..(k + 1) * plane]
                    .iter()
                    .map(|l| *l > 0.0)
                    .collect();
                let area = mask.iter().filter(|&&v| v).count();
                (area > 0).then_some((k, mask, area))
            })
            .collect();
        if by_score.is_empty() {
            return (Vec::new(), 0);
        }
        // Keep the higher-scoring mask whenever two candidates are near-identical.
        by_score.sort_by(|a, b| self.scores[b.0].total_cmp(&self.scores[a.0]));
        let mut distinct: Vec<(usize, Vec<bool>, usize)> = Vec::with_capacity(3);
        for item in by_score {
            if distinct
                .iter()
                .all(|kept| auto::iou(&item.1, &kept.1) < CANDIDATE_DEDUP_IOU)
            {
                distinct.push(item);
            }
        }
        // Order smallest to largest so stepping left/right means tighter/broader.
        distinct.sort_by(|a, b| {
            a.2.cmp(&b.2)
                .then_with(|| self.scores[b.0].total_cmp(&self.scores[a.0]))
        });
        let total = distinct.len();
        let best = (0..total)
            .max_by(|&a, &b| self.scores[distinct[a].0].total_cmp(&self.scores[distinct[b].0]))
            .unwrap_or(0);
        (distinct.into_iter().map(|(k, _, _)| k).collect(), best)
    }

    /// Distinct non-empty candidates ordered by mask area ascending (tightest to
    /// broadest), returning `(raw_mask_index, chosen_position, total_distinct)`.
    /// When `requested` is `None`, picks the highest-scoring candidate.
    fn pick(&self, side: usize, requested: Option<usize>) -> (usize, usize, usize) {
        let (indices, best) = self.distinct(side);
        let total = indices.len();
        if total == 0 {
            return (self.best(), 0, 0);
        }
        let chosen = requested.map_or(best, |i| i.min(total - 1));
        (indices[chosen], chosen, total)
    }
}

fn embed_with(
    encoder: &mut OrtSession,
    image: &RgbImage,
    cancel: Cancel<'_>,
) -> Result<Embedding, InferenceError> {
    cancelled(cancel)?;
    let input = networks::encoder_input(image)?;
    cancelled(cancel)?;
    let outputs = guarded(cancel, |options| {
        let pixels =
            TensorRef::from_array_view(([1usize, 3, input.height, input.width], &input.tensor[..]))
                .map_err(failed)?;
        let outputs = encoder
            .run_with_options(ort::inputs![names::PIXEL_VALUES => pixels], options)
            .map_err(failed)?;
        let output = |index: usize| {
            let name = names::ENCODER_OUTPUTS[index];
            let output = outputs.get(name).ok_or_else(|| {
                InferenceError::ModelInvalid(format!("the encoder has no output `{name}`"))
            })?;
            let (shape, data) = output.try_extract_tensor::<f32>().map_err(failed)?;
            Tensor::from_runtime(shape, data)
        };
        Ok([output(0)?, output(1)?, output(2)?])
    })?;
    cancelled(cancel)?;
    Embedding::from_outputs(outputs, image.clone())
}

/// Where the photo's people and animals are, on the [`SIDE`] grid.
fn panoptic_with(
    network: &mut OrtSession,
    image: &RgbImage,
    cancel: Cancel<'_>,
) -> Result<Labels, InferenceError> {
    cancelled(cancel)?;
    let input = networks::panoptic_input(image)?;
    cancelled(cancel)?;
    let answer = guarded(cancel, |options| {
        let pixels =
            TensorRef::from_array_view(([1usize, 3, input.height, input.width], &input.tensor[..]))
                .map_err(failed)?;
        // Every pixel is real: the model takes this mask at a fixed size.
        let side = PANOPTIC.pixel_mask_side;
        let valid = vec![1i64; side * side];
        let mask =
            TensorRef::from_array_view(([1usize, side, side], &valid[..])).map_err(failed)?;
        let outputs = network
            .run_with_options(
                ort::inputs![names::PIXEL_VALUES => pixels, names::PIXEL_MASK => mask],
                options,
            )
            .map_err(failed)?;
        let get = |name: &str| {
            let output = outputs.get(name).ok_or_else(|| {
                InferenceError::ModelInvalid(format!("the panoptic model has no output `{name}`"))
            })?;
            let (shape, data) = output.try_extract_tensor::<f32>().map_err(failed)?;
            Tensor::from_runtime(shape, data)
        };
        Ok(PanopticAnswer {
            logits: get(names::PANOPTIC_LOGITS)?,
            masks: get(names::PANOPTIC_MASKS)?,
        })
    })?;
    answer.labels()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// On a Mac that runs the converted model, an installed sky model of the right size whose
    /// contents aren't RAWmakase's: the GPU refuses to make the model from it and lets go of
    /// it, and the photo goes to ONNX Runtime, which can't read it either.
    #[cfg(target_vendor = "apple")]
    #[test]
    fn a_converted_model_that_cant_be_made_leaves_the_photo_to_the_cpu() {
        if !crate::core_ml::supported() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(dir.path().join(SKY.file.name)).unwrap();
        file.set_len(SKY.file.size_bytes).unwrap();
        let mut session = Sky::load_on_gpu(dir.path(), &LoadOptions::default()).unwrap();
        assert_eq!(session.provider(), Provider::CoreML);
        let photo = RgbImage {
            width: 1536,
            height: 1024,
            data: vec![128; 1536 * 1024 * 3],
        };
        assert!(session.select(&photo, Cancel::NEVER).is_err());
        assert!(session.gpu.is_none(), "the converted model is let go of");
        let why = session.take_gpu_failure().expect("why is kept");
        assert!(
            why.to_string().contains("not the one RAWmakase installs"),
            "{why}"
        );
        assert!(session.take_gpu_failure().is_none(), "and given once");
        assert!(
            session.network.is_none(),
            "ONNX Runtime couldn't open it either"
        );
        assert!(!crate::core_ml::folder(dir.path()).join("NOTICE").exists());
    }

    /// A photo the converted model couldn't answer goes to ONNX Runtime, but not once it is
    /// cancelled: the session isn't opened for it, and the selection says it was cancelled.
    #[test]
    fn a_cancelled_photo_never_opens_onnx_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = SkySession {
            network: None,
            provider: Provider::Cpu,
            last: None,
            dir: dir.path().to_path_buf(),
            options: LoadOptions::default(),
            #[cfg(target_vendor = "apple")]
            gpu: None,
            gpu_failure: None,
        };
        let raised = std::sync::atomic::AtomicBool::new(true);
        let input = Input {
            width: 4,
            height: 4,
            tensor: vec![0.; 3 * 4 * 4],
        };
        let answer = session.on_cpu(&input, Cancel::new(&raised));
        assert!(matches!(answer, Err(InferenceError::Cancelled)));
        assert!(session.network.is_none());
    }

    /// An embedding made elsewhere has the encoder's shapes: one image each, and as
    /// many values as its shape holds.
    #[test]
    fn an_embedding_from_elsewhere_must_have_the_encoders_shapes() {
        let image = RgbImage {
            width: 1,
            height: 1,
            data: vec![0, 0, 0],
        };
        let output = |shape: &[usize]| Tensor {
            shape: shape.to_vec(),
            data: vec![0.; shape.iter().product()],
        };
        let good = || {
            [
                output(&[1, 2, 2, 2]),
                output(&[1, 1, 2, 2]),
                output(&[1, 1, 1, 1]),
            ]
        };
        let mut short = image.clone();
        short.data.pop();
        assert!(Embedding::from_outputs(good(), short).is_err());
        let embedding = Embedding::from_outputs(good(), image.clone()).unwrap();
        assert_eq!(embedding.bytes(), (8 + 4 + 1) * 4 + 3);
        let mut short = good();
        short[1].data.pop();
        assert!(Embedding::from_outputs(short, image.clone()).is_err());
        let mut batch = good();
        batch[0] = output(&[2, 1, 2, 2]);
        assert!(Embedding::from_outputs(batch, image.clone()).is_err());
        let mut flat = good();
        flat[2] = output(&[1, 1]);
        assert!(Embedding::from_outputs(flat, image.clone()).is_err());
        let mut empty = good();
        empty[1] = output(&[1, 0, 2, 2]);
        assert!(Embedding::from_outputs(empty, image).is_err());
    }

    #[test]
    fn a_missing_or_wrong_sized_model_file_is_invalid_before_the_runtime_is_touched() {
        let dir =
            std::env::temp_dir().join(format!("rawmakase-inference-size-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(matches!(
            check_files(&dir, &all_files()),
            Err(InferenceError::ModelInvalid(_))
        ));
        for file in all_files() {
            std::fs::write(dir.join(file.name), b"short").unwrap();
        }
        let err = check_files(&dir, &all_files()).unwrap_err();
        std::fs::remove_dir_all(&dir).ok();
        assert!(matches!(err, InferenceError::ModelInvalid(_)));
    }

    /// SAM 2's decoder loads from its own files: the image encoder's and the panoptic
    /// model's need not be installed.
    #[test]
    fn the_decoder_needs_only_its_own_files() {
        let dir = tempfile::tempdir().unwrap();
        for file in decoder_files() {
            std::fs::File::create(dir.path().join(file.name))
                .unwrap()
                .set_len(file.size_bytes)
                .unwrap();
        }
        assert_eq!(decoder_files().len(), 2);
        assert!(check_files(dir.path(), &decoder_files()).is_ok());
        assert!(check_files(dir.path(), &all_files()).is_err());
    }

    #[test]
    fn subject_needs_nothing_of_the_sky_model_and_sky_nothing_of_subjects() {
        let dir =
            std::env::temp_dir().join(format!("rawmakase-inference-sky-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(check_files(&dir, &sky_files()).is_err());
        for file in sky_files() {
            std::fs::File::create(dir.join(file.name))
                .unwrap()
                .set_len(file.size_bytes)
                .unwrap();
        }
        let sky = check_files(&dir, &sky_files());
        let subject = check_files(&dir, &all_files());
        std::fs::remove_dir_all(&dir).ok();
        assert!(sky.is_ok());
        assert!(subject.is_err());
    }

    #[test]
    fn decoded_pick_orders_by_area_and_deduplicates_near_identical_masks() {
        let side = 4;
        let plane = side * side;
        let plane_with = |ones: usize| -> Vec<f32> {
            (0..plane)
                .map(|i| if i < ones { 2.0 } else { -2.0 })
                .collect()
        };
        // Three distinct sizes: raw 0 = large (12 px), raw 1 = small (2 px), raw 2 = medium (6 px).
        // Highest score is raw 2 (medium).
        let decoded = Decoded {
            logits: [plane_with(12), plane_with(2), plane_with(6)].concat(),
            scores: vec![0.7, 0.8, 0.95],
            object: 1.0,
        };
        // Default picks highest score (raw 2), which sits at index 1 of 3 when sorted by area.
        assert_eq!(decoded.pick(side, None), (2, 1, 3));
        assert_eq!(decoded.pick(side, Some(0)), (1, 0, 3)); // tightest
        assert_eq!(decoded.pick(side, Some(2)), (0, 2, 3)); // broadest
        assert_eq!(decoded.pick(side, Some(9)), (0, 2, 3)); // clamped

        // Two identical large masks collapse into one, leaving 2 distinct scopes.
        let dup = Decoded {
            logits: [plane_with(12), plane_with(2), plane_with(12)].concat(),
            scores: vec![0.9, 0.8, 0.7],
            object: 1.0,
        };
        assert_eq!(dup.pick(side, None), (0, 1, 2));
        assert_eq!(dup.pick(side, Some(0)), (1, 0, 2));
    }
}
