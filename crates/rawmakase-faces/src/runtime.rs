//! The two models' sessions, and a photo's faces from them: detected, aligned and
//! embedded, in the photo's own frame.

use crate::detect::{self, Detection, Grid};
use crate::embed;
use crate::image::RgbImage;
use crate::manifest::{FACES, face_files};
use rawmakase_cancel::Cancel;
use rawmakase_inference::runtime::{
    build_session, cancelled, check_files, default_threads, failed, load_runtime_with,
};
use rawmakase_inference::{InferenceError, LoadOptions, Provider};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use ort::session::Session as OrtSession;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::TensorRef;

/// A face found in a photo, in its image's frame as fractions of its width and height
/// (0 to 1), with its identity.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    /// Left, top, width and height, clamped to the image.
    pub bbox: [f32; 4],
    /// The detector's score, 0 to 1.
    pub score: f32,
    /// The subject's right eye, left eye, nose tip, right and left mouth corners.
    pub landmarks: [[f32; 2]; 5],
    /// The box's shorter side in the image's pixels: whether the face is big enough to
    /// recognise.
    pub pixels: f32,
    /// The embedder's unit vector of [`crate::EmbedderSpec::dims`] numbers.
    pub embedding: Vec<f32>,
}

/// The loaded detector and embedder. One photo at a time; dropping it releases their
/// memory.
pub struct FaceFinder {
    detector: OrtSession,
    embedder: OrtSession,
    provider: Provider,
}

impl FaceFinder {
    /// Opens the runtime as `rawmakase_selection::Subject::load_with` does and both
    /// models in folder `dir`, the pack's ([`crate::pack`]). The CPU unless
    /// `options` asks for another provider: on Apple Silicon, CoreML takes both graphs
    /// as they are, their input shapes being fixed.
    pub fn load_with(dir: &Path, options: &LoadOptions) -> Result<Self, InferenceError> {
        let provider = supported(options)?;
        check_files(dir, &face_files())?;
        let environment = load_runtime_with(options)?;
        let threads = options.threads.unwrap_or_else(default_threads).max(1);
        let open = |name: &str, provider: Provider| {
            catch_unwind(AssertUnwindSafe(|| {
                build_session(
                    &environment,
                    &dir.join(name),
                    threads,
                    GraphOptimizationLevel::All,
                    provider,
                )
            }))
            .map_err(|_| {
                InferenceError::Failed("ONNX Runtime panicked while loading the model".into())
            })?
        };
        // Asked for the Neural Engine, the embedder still runs on the CPU, where it is
        // faster: measured on an M4 Pro over 60 photos, 17 ms a photo with the
        // detector alone on the Neural Engine against 29 ms with both there. CoreML
        // (every compute unit) is taken as asked for both: it was not measured, and
        // the real-model test runs both graphs there to check CoreML takes them.
        let embedder = if provider == Provider::NeuralEngine {
            Provider::Cpu
        } else {
            provider
        };
        Ok(Self {
            detector: open(FACES.detector.file.name, provider)?,
            embedder: open(FACES.embedder.file.name, embedder)?,
            provider,
        })
    }

    /// The provider the runtime accepted.
    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// The faces in upright `image`, best scored first: each found, aligned and
    /// embedded. A face whose landmarks can't be aligned is left out; an embedder
    /// answering with a vector that isn't finite or has no length is
    /// [`InferenceError::OutputInvalid`] for the whole photo, which a scan counts among
    /// the models' failures rather than storing the photo without that face.
    pub fn find(
        &mut self,
        image: &RgbImage<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Vec<Face>, InferenceError> {
        let detections = self.detect(image, cancel)?;
        faces_of(detections, image, |detection| {
            cancelled(cancel)?;
            self.embed(image, detection, cancel)
        })
    }

    /// The faces the detector finds in upright `image`, in its pixels, best scored
    /// first: from the image fitted to the input, and fitted smaller for faces too large
    /// for it ([`crate::DetectorSpec::close_up`]), overlapping ones removed.
    pub fn detect(
        &mut self,
        image: &RgbImage<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Vec<Detection>, InferenceError> {
        let spec = &FACES.detector;
        let mut found = self.detect_fitted(image, spec.side, cancel)?;
        found.extend(self.detect_fitted(image, spec.close_up, cancel)?);
        Ok(detect::suppress(found, spec.nms_iou, spec.top_k))
    }

    /// [`FaceFinder::detect`]'s pass with the image fitted to `fit` pixels square.
    fn detect_fitted(
        &mut self,
        image: &RgbImage<'_>,
        fit: usize,
        cancel: Cancel<'_>,
    ) -> Result<Vec<Detection>, InferenceError> {
        cancelled(cancel)?;
        let spec = &FACES.detector;
        let (input, scale) = detect::input(image, spec, fit);
        let side = spec.side;
        let input_name = spec.input;
        let detector = &mut self.detector;
        let outputs = unwatched(cancel, || {
            let tensor = TensorRef::from_array_view(([1usize, 3, side, side], &input[..]))
                .map_err(failed)?;
            let outputs = detector
                .run(ort::inputs![input_name => tensor])
                .map_err(failed)?;
            let mut read = Vec::new();
            for kind in ["cls", "obj", "bbox", "kps"] {
                for stride in spec.strides {
                    let name = format!("{kind}_{stride}");
                    let output = outputs.get(name.as_str()).ok_or_else(|| {
                        InferenceError::ModelInvalid(format!("the detector has no output `{name}`"))
                    })?;
                    let (_, data) = output.try_extract_tensor::<f32>().map_err(failed)?;
                    read.push(data.to_vec());
                }
            }
            Ok(read)
        })?;
        let grids: Vec<Grid<'_>> = (0..3)
            .map(|g| Grid {
                stride: spec.strides[g],
                cls: &outputs[g],
                obj: &outputs[3 + g],
                bbox: &outputs[6 + g],
                kps: &outputs[9 + g],
            })
            .collect();
        detect::decode(&grids, scale, spec)
    }

    /// The unit vector of `face` in `image`; `None` when its landmarks can't be aligned.
    pub fn embed(
        &mut self,
        image: &RgbImage<'_>,
        face: &Detection,
        cancel: Cancel<'_>,
    ) -> Result<Option<Vec<f32>>, InferenceError> {
        let spec = &FACES.embedder;
        let Some(input) = embed::input(image, face, spec) else {
            return Ok(None);
        };
        let (input_name, output_name, dims) = (spec.input, spec.output, spec.dims);
        let embedder = &mut self.embedder;
        let vector = unwatched(cancel, || {
            let side = spec.side;
            let tensor = TensorRef::from_array_view(([1usize, 3, side, side], &input[..]))
                .map_err(failed)?;
            let outputs = embedder
                .run(ort::inputs![input_name => tensor])
                .map_err(failed)?;
            let output = outputs.get(output_name).ok_or_else(|| {
                InferenceError::ModelInvalid(format!("the embedder has no output `{output_name}`"))
            })?;
            let (shape, data) = output.try_extract_tensor::<f32>().map_err(failed)?;
            let fits = **shape == [1, dims as i64];
            // The model's own contract broken: no face can be told by it.
            if !fits {
                return Err(InferenceError::ModelInvalid(format!(
                    "the embedder answered with shape {shape:?}, expected [1, {dims}]"
                )));
            }
            Ok(data.to_vec())
        })?;
        embed::normalized(vector).map(Some).ok_or_else(|| {
            InferenceError::OutputInvalid("the embedder's vector is not finite".into())
        })
    }
}

/// The faces of `detections` in `image`, each with the vector `embed` gives it, in the
/// image's frame ([`Face`]), as [`FaceFinder::find`] has them. A detection's box is cut to the image first: one the
/// detector put beyond it (in the black padding of its input, which the close-up pass
/// mostly is) or showing less than [`crate::DetectorSpec::min_face_px`] of itself
/// inside it is no face, and is not embedded. `pixels` stays the whole box's shorter
/// side: a face cut by the frame is as large as it is.
fn faces_of(
    detections: Vec<Detection>,
    image: &RgbImage<'_>,
    mut embed: impl FnMut(&Detection) -> Result<Option<Vec<f32>>, InferenceError>,
) -> Result<Vec<Face>, InferenceError> {
    let (width, height) = (image.width() as f32, image.height() as f32);
    let min = FACES.detector.min_face_px;
    let mut faces = Vec::with_capacity(detections.len());
    for detection in detections {
        let [x, y, w, h] = detection.bbox;
        let (left, top) = (x.clamp(0.0, width), y.clamp(0.0, height));
        let (right, bottom) = ((x + w).clamp(0.0, width), (y + h).clamp(0.0, height));
        if right - left < min || bottom - top < min {
            continue;
        }
        let embedding = match embed(&detection) {
            Ok(Some(embedding)) => embedding,
            Ok(None) => continue,
            Err(e) => return Err(e),
        };
        faces.push(Face {
            bbox: [
                left / width,
                top / height,
                (right - left) / width,
                (bottom - top) / height,
            ],
            score: detection.score,
            landmarks: detection
                .landmarks
                .map(|[px, py]| [px / width, py / height]),
            pixels: detection.short_side(),
            embedding,
        });
    }
    Ok(faces)
}

/// The provider `options` asks for, unless finding faces doesn't run on it.
fn supported(options: &LoadOptions) -> Result<Provider, InferenceError> {
    let provider = options.provider.unwrap_or_default();
    if !matches!(
        provider,
        Provider::Cpu | Provider::CoreML | Provider::NeuralEngine
    ) {
        return Err(InferenceError::Failed(format!(
            "finding faces does not run on {}",
            provider.name()
        )));
    }
    Ok(provider)
}

/// Runs `work`, a single run of a model, unless `cancel` is raised, with a panic in the
/// runtime turned into an error. Unlike
/// [`guarded`](rawmakase_inference::runtime::guarded) no watcher stops a run part way:
/// either model runs in a few milliseconds, so a cancel is seen between runs, and the
/// watcher's own wait (up to its 15 ms poll) would more than double each run.
fn unwatched<T>(
    cancel: Cancel<'_>,
    work: impl FnOnce() -> Result<T, InferenceError>,
) -> Result<T, InferenceError> {
    cancelled(cancel)?;
    catch_unwind(AssertUnwindSafe(work))
        .map_err(|_| InferenceError::Failed("ONNX Runtime panicked during inference".into()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a_run_is_not_started_once_cancelled_and_a_panic_is_an_error() {
        let raised = AtomicBool::new(true);
        let mut ran = false;
        let result = unwatched(Cancel::new(&raised), || {
            ran = true;
            Ok(())
        });
        assert_eq!(result, Err(InferenceError::Cancelled));
        assert!(!ran);
        let lowered = AtomicBool::new(false);
        let result: Result<(), _> = unwatched(Cancel::new(&lowered), || panic!("in the runtime"));
        assert!(matches!(result, Err(InferenceError::Failed(_))));
        assert_eq!(unwatched(Cancel::new(&lowered), || Ok(7)), Ok(7));
    }

    fn detection(bbox: [f32; 4]) -> Detection {
        let [x, y, w, h] = bbox;
        Detection {
            bbox,
            score: 0.9,
            landmarks: [[x + w / 2.0, y + h / 2.0]; 5],
        }
    }

    /// A detection the detector put beyond the image (in the padding of the close-up
    /// pass) is no face, and is never embedded; one partly outside is cut to the image.
    #[test]
    fn faces_are_clamped_to_the_image_and_those_outside_it_left_out() {
        let pixels = vec![0u8; 100 * 50 * 3];
        let image = RgbImage::new(100, 50, &pixels).unwrap();
        let mut embedded = 0;
        let faces = faces_of(
            vec![
                detection([120.0, 10.0, 40.0, 40.0]),
                detection([10.0, 60.0, 30.0, 30.0]),
                detection([-10.0, 20.0, 40.0, 40.0]),
            ],
            &image,
            |_| {
                embedded += 1;
                Ok(Some(vec![1.0, 0.0]))
            },
        )
        .unwrap();
        assert_eq!(faces.len(), 1, "{faces:?}");
        assert_eq!(faces[0].bbox, [0.0, 0.4, 0.3, 0.6]);
        assert!(faces[0].bbox.iter().all(|v| (0.0..=1.0).contains(v)));
        assert_eq!(embedded, 1);
    }

    /// A face whose landmarks can't be aligned is left out; an embedder answering with
    /// a vector that isn't one fails the photo, so the scan counts it among the models'
    /// failures rather than storing the photo without that face for good.
    #[test]
    fn an_unalignable_face_is_left_out_and_a_broken_vector_fails_the_photo() {
        let pixels = vec![0u8; 100 * 100 * 3];
        let image = RgbImage::new(100, 100, &pixels).unwrap();
        let faces = faces_of(
            vec![
                detection([10.0, 10.0, 40.0, 40.0]),
                detection([50.0, 50.0, 40.0, 40.0]),
            ],
            &image,
            |d| Ok((d.bbox[0] > 20.0).then(|| vec![0.0, 1.0])),
        )
        .unwrap();
        assert_eq!(faces.len(), 1);
        let broken = faces_of(vec![detection([10.0, 10.0, 40.0, 40.0])], &image, |_| {
            Err(InferenceError::OutputInvalid("not finite".into()))
        });
        assert!(matches!(broken, Err(InferenceError::OutputInvalid(_))));
    }

    #[test]
    fn missing_models_or_another_provider_are_errors_before_any_run() {
        let empty = std::env::temp_dir().join("rawmakase-faces-no-models");
        let options = LoadOptions {
            provider: Some(Provider::Cuda),
            ..Default::default()
        };
        assert!(matches!(
            FaceFinder::load_with(&empty, &options),
            Err(InferenceError::Failed(_))
        ));
    }
}
