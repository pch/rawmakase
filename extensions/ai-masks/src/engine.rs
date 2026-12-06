//! What runs the selection models on this computer: the ONNX sessions of
//! `rawmakase-selection`, or a test's stand-in ([`crate::fake`]). The remote
//! worker's client is [`crate::inference`]'s, beside it.
use rawmakase_cancel::Cancel;
use rawmakase_inference::InferenceError;
use rawmakase_selection::{
    Analysis, Coverage, EdgeOptions, Embedding, Prompt, RawCandidates, Refiner, RgbImage,
    SegmentResult, Session, Sky, SkySession, Subject,
};
use std::path::Path;

/// How many SAM 2 image embeddings [`Onnx`] keeps at once: three lets the full
/// photo, a zoomed-in viewport, and a cropped box stay warm between requests.
const EMBEDDING_CACHE_CAP: usize = 3;

/// The selection models, loaded from the folder each call names. A call that
/// names a photo by `key` may answer from what it kept of the photo it last
/// analysed under that key.
pub trait Engine: Send {
    /// The photo's people and animals: all zero where there are none.
    fn subject(
        &mut self,
        models: &Path,
        photo: &RgbImage,
        key: &str,
        cancel: Cancel<'_>,
    ) -> Result<Coverage, InferenceError>;
    /// What the clicks and box of `prompt` outline on the photo. `candidate`
    /// selects a specific area-ordered scope when `Some`, or the highest-scoring
    /// scope when `None`. `edge` controls boundary refinement.
    #[allow(clippy::too_many_arguments)]
    fn segment(
        &mut self,
        models: &Path,
        photo: &RgbImage,
        key: &str,
        prompt: &Prompt,
        candidate: Option<usize>,
        edge: EdgeOptions,
        cancel: Cancel<'_>,
    ) -> Result<SegmentResult, InferenceError>;
    /// The photo's sky, from the sky model in `models`.
    fn sky(
        &mut self,
        models: &Path,
        photo: &RgbImage,
        cancel: Cancel<'_>,
    ) -> Result<Coverage, InferenceError>;
    /// Lets go of the loaded models and what was kept of the photo, so their
    /// files can be removed.
    fn unload(&mut self);
}

/// Cached unrefined SAM 2 decoder output (all distinct candidates) for the
/// most recent prompt, so switching scopes or tweaking edge controls re-runs
/// only CPU edge refinement without invoking the neural network again.
struct RawSegment {
    key: String,
    prompt: Prompt,
    matte_id: u64,
    candidates: RawCandidates,
}

/// The models on this computer: on its CPU, but for Sky on Apple Silicon's GPU
/// ([`Sky::load_on_gpu`]). One loaded session of each, the full analysis of the
/// photo last selected automatically, and up to [`EMBEDDING_CACHE_CAP`] SAM 2
/// embeddings (so both the full photo and a cropped sub-region stay warm and a
/// follow-up click takes milliseconds instead of a second). Each loads when
/// first needed: the sky model is large and nothing else uses it.
#[derive(Default)]
pub struct Onnx {
    session: Option<Session>,
    sky_session: Option<SkySession>,
    analysis: Option<(String, Analysis)>,
    /// Most recently used embedding at the back.
    embeddings: Vec<(String, Embedding)>,
    last_raw: Option<RawSegment>,
    next_matte_id: u64,
    refiner: Refiner,
}

impl Onnx {
    fn ensure_session(&mut self, models: &Path) -> Result<&mut Session, InferenceError> {
        if self.session.is_none() {
            self.session = Some(Subject::load_with(models, &crate::runtime::load_options())?);
        }
        Ok(self.session.as_mut().expect("loaded above"))
    }

    /// The subject session and the photo's automatic analysis, loading and
    /// analysing as needed.
    fn analysed(
        &mut self,
        models: &Path,
        photo: &RgbImage,
        key: &str,
        cancel: Cancel<'_>,
    ) -> Result<(&mut Session, &Analysis), InferenceError> {
        if self.session.is_none() {
            self.session = Some(Subject::load_with(models, &crate::runtime::load_options())?);
        }
        let session = self.session.as_mut().expect("loaded above");
        if self.analysis.as_ref().is_none_or(|(k, _)| *k != key) {
            self.analysis = None;
            let analysis = session.analyze(photo, cancel)?;
            self.analysis = Some((key.to_string(), analysis));
        }
        let (_, analysis) = self.analysis.as_ref().expect("analysed above");
        Ok((session, analysis))
    }

    /// Segments `prompt` on `photo`, reusing the cached unrefined decoder output
    /// when only `candidate` or `edge` changed, or the cached embedding from
    /// `analysis` / `embeddings` when `key` matches, and otherwise running only
    /// SAM 2's image encoder (skipping DETR panoptic).
    #[allow(clippy::too_many_arguments)]
    fn segment_cached(
        &mut self,
        models: &Path,
        photo: &RgbImage,
        key: &str,
        prompt: &Prompt,
        candidate: Option<usize>,
        edge: EdgeOptions,
        cancel: Cancel<'_>,
    ) -> Result<SegmentResult, InferenceError> {
        if cancel.is_cancelled() {
            return Err(InferenceError::Cancelled);
        }
        let hit = self
            .last_raw
            .as_ref()
            .is_some_and(|r| r.key == key && r.prompt == *prompt);
        if !hit {
            let _ = self.ensure_session(models)?;
            let session = self.session.as_mut().expect("loaded above");
            let candidates =
                if let Some((_, analysis)) = self.analysis.as_ref().filter(|(k, _)| k == key) {
                    session.segment_raw_candidates(analysis.embedding(), prompt, cancel)?
                } else {
                    if let Some(pos) = self.embeddings.iter().position(|(k, _)| k == key) {
                        let entry = self.embeddings.remove(pos);
                        self.embeddings.push(entry);
                    } else {
                        let embedding = session.embed(photo, cancel)?;
                        if self.embeddings.len() >= EMBEDDING_CACHE_CAP {
                            self.embeddings.remove(0);
                        }
                        self.embeddings.push((key.to_string(), embedding));
                    }
                    let (_, embedding) = self.embeddings.last().expect("inserted above");
                    session.segment_raw_candidates(embedding, prompt, cancel)?
                };
            self.next_matte_id += 1;
            self.last_raw = Some(RawSegment {
                key: key.to_string(),
                prompt: prompt.clone(),
                matte_id: self.next_matte_id,
                candidates,
            });
        }
        let raw = self.last_raw.as_ref().expect("populated above");
        let mut result = raw.candidates.pick(candidate);
        if cancel.is_cancelled() {
            return Err(InferenceError::Cancelled);
        }
        if result.candidates > 0 {
            self.refiner.refine(
                key,
                photo,
                raw.matte_id,
                result.candidate,
                &mut result.coverage,
                edge,
            );
        }
        Ok(result)
    }
}

impl Engine for Onnx {
    fn subject(
        &mut self,
        models: &Path,
        photo: &RgbImage,
        key: &str,
        cancel: Cancel<'_>,
    ) -> Result<Coverage, InferenceError> {
        let (_, analysis) = self.analysed(models, photo, key, cancel)?;
        analysis.subject()
    }

    fn segment(
        &mut self,
        models: &Path,
        photo: &RgbImage,
        key: &str,
        prompt: &Prompt,
        candidate: Option<usize>,
        edge: EdgeOptions,
        cancel: Cancel<'_>,
    ) -> Result<SegmentResult, InferenceError> {
        self.segment_cached(models, photo, key, prompt, candidate, edge, cancel)
    }

    fn sky(
        &mut self,
        models: &Path,
        photo: &RgbImage,
        cancel: Cancel<'_>,
    ) -> Result<Coverage, InferenceError> {
        if self.sky_session.is_none() {
            // On Apple Silicon, Sky's network runs on the GPU, converted for Core ML: the
            // whole selection about 6 times as fast as on the CPU, where it runs elsewhere.
            self.sky_session = Some(Sky::load_on_gpu(models, &crate::runtime::load_options())?);
        }
        let session = self.sky_session.as_mut().expect("loaded above");
        let selected = session.select(photo, cancel);
        // The photo went on to the CPU; the program's stderr is the extension's log.
        if let Some(why) = session.take_gpu_failure() {
            eprintln!("rawmakase-ai-masks: Select Sky left the GPU for the CPU: {why}");
        }
        selected
    }

    fn unload(&mut self) {
        *self = Self::default();
    }
}
