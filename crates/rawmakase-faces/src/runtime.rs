//! The two models' sessions, and a photo's faces from them: detected, aligned and
//! embedded, in the photo's own frame.

use crate::detect::{self, Detection, Grid};
use crate::embed;
use crate::image::RgbImage;
use crate::manifest::{FACES, face_files};
use rawmakase_cancel::Cancel;
use rawmakase_inference::runtime::{
    build_session, build_session_from_memory, cancelled, check_files, default_threads, failed,
    load_runtime_with,
};
use rawmakase_inference::{InferenceError, LoadOptions, Provider};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use ort::session::Session as OrtSession;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::TensorRef;

/// A face found in a photo, in its image's frame as fractions of its width and height
/// (0 to 1, the frame Metadata Working Group regions use), with its identity.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    /// Left, top, width and height, clamped to the image.
    pub bbox: [f32; 4],
    /// The detector's score, 0 to 1.
    pub score: f32,
    /// The subject's right eye, left eye, nose tip, right and left mouth corners.
    pub landmarks: [[f32; 2]; 5],
    /// The box's shorter side in the image's pixels: whether the face is big enough to
    /// group ([`crate::GroupingParams::min_group_px`]).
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
    /// The graphs' input and output names, as their files have them.
    detector_input: String,
    embedder_input: String,
    embedder_output: String,
    /// The embedder's vector length, when its file says it.
    dims: Option<usize>,
}

impl FaceFinder {
    /// Opens the runtime as `rawmakase_selection::Subject::load_with` does and both
    /// models in folder `dir`, the pack's ([`crate::model_install`]). The CPU unless
    /// `options` asks for another provider: on Apple Silicon, CoreML takes both graphs
    /// as they are, their input shapes being fixed.
    pub fn load_with(dir: &Path, options: &LoadOptions) -> Result<Self, InferenceError> {
        supported(options)?;
        check_files(dir, &face_files())?;
        let finder = Self::open(
            (&dir.join(FACES.detector.file.name), None),
            (&dir.join(FACES.embedder.file.name), None),
            options,
        )?;
        let names = (
            finder.detector_input.as_str(),
            finder.embedder_input.as_str(),
            finder.embedder_output.as_str(),
        );
        if names
            != (
                FACES.detector.input,
                FACES.embedder.input,
                FACES.embedder.output,
            )
            || finder.dims.is_some_and(|d| d != FACES.embedder.dims)
        {
            return Err(InferenceError::ModelInvalid(
                "the pack's models are not the ones its manifest pins".into(),
            ));
        }
        Ok(Self {
            dims: Some(FACES.embedder.dims),
            ..finder
        })
    }

    /// [`FaceFinder::load_with`] for the user's own files, which keep the contract
    /// [`crate::custom`] describes: refused when either file changed since it was
    /// chosen, or its graph's inputs and outputs aren't the contract's.
    pub fn load_files(
        models: &crate::custom::CustomModels,
        options: &LoadOptions,
    ) -> Result<Self, InferenceError> {
        supported(options)?;
        // Read once: the bytes checked are the bytes loaded, whatever happens to the
        // file meanwhile.
        let read = |file: &crate::custom::CustomFile| match file.bytes_if_unchanged() {
            Ok(Some(bytes)) => Ok(bytes),
            Ok(None) => Err(InferenceError::ModelInvalid(format!(
                "{} changed since it was chosen; choose it again",
                file.path.display()
            ))),
            Err(e) => Err(InferenceError::ModelInvalid(format!(
                "cannot read {}: {e}",
                file.path.display()
            ))),
        };
        let detector = read(&models.detector)?;
        let embedder = read(&models.embedder)?;
        Self::open(
            (&models.detector.path, Some(&detector)),
            (&models.embedder.path, Some(&embedder)),
            options,
        )
    }

    /// Both models' sessions, from the files at `detector` and `embedder` or the bytes
    /// read from them, with their graphs checked against the contract.
    fn open(
        detector: (&Path, Option<&Vec<u8>>),
        embedder: (&Path, Option<&Vec<u8>>),
        options: &LoadOptions,
    ) -> Result<Self, InferenceError> {
        let provider = supported(options)?;
        let environment = load_runtime_with(options)?;
        let threads = options.threads.unwrap_or_else(default_threads).max(1);
        let open = |(path, bytes): (&Path, Option<&Vec<u8>>), provider: Provider| {
            catch_unwind(AssertUnwindSafe(|| match bytes {
                Some(bytes) => build_session_from_memory(
                    &environment,
                    path,
                    bytes,
                    threads,
                    GraphOptimizationLevel::All,
                    provider,
                ),
                None => build_session(
                    &environment,
                    path,
                    threads,
                    GraphOptimizationLevel::All,
                    provider,
                ),
            }))
            .map_err(|_| {
                InferenceError::Failed("ONNX Runtime panicked while loading the model".into())
            })?
        };
        let detector = open(detector, provider)?;
        // Asked for the Neural Engine, the embedder still runs on the CPU, where it is
        // faster: measured on an M4 Pro over 60 photos, 17 ms a photo with the
        // detector alone on the Neural Engine against 29 ms with both there. The
        // vectors were as alike to the CPU's either way (a mean cosine similarity of
        // 0.9985, the worst 0.89), the differences coming from the detector's
        // landmarks.
        let embedder = open(
            embedder,
            if provider == Provider::NeuralEngine {
                Provider::Cpu
            } else {
                provider
            },
        )?;
        let side = FACES.detector.side as i64;
        let detector_input = sole_input(&detector, "detector", [1, 3, side, side])?;
        for (kind, width) in [("cls", 1), ("obj", 1), ("bbox", 4), ("kps", 10)] {
            for stride in FACES.detector.strides {
                let name = format!("{kind}_{stride}");
                let Some(output) = detector.outputs().iter().find(|o| o.name() == name) else {
                    return Err(InferenceError::ModelInvalid(format!(
                        "the detector has no output `{name}`"
                    )));
                };
                let cells = (FACES.detector.side / stride).pow(2) as i64;
                floats_of(
                    output.dtype(),
                    &format!("the detector's `{name}`"),
                    &[1, cells, width],
                )?;
            }
        }
        let side = FACES.embedder.side as i64;
        let embedder_input = sole_input(&embedder, "embedder", [1, 3, side, side])?;
        let [output] = embedder.outputs() else {
            return Err(InferenceError::ModelInvalid(
                "the embedder doesn't have one output".into(),
            ));
        };
        if !matches!(
            output.dtype(),
            ort::value::ValueType::Tensor {
                ty: ort::value::TensorElementType::Float32,
                ..
            }
        ) {
            return Err(InferenceError::ModelInvalid(format!(
                "the embedder's output is {}, not 32-bit floats",
                described(output.dtype())
            )));
        }
        let dims = match output.dtype().tensor_shape().map(|s| &**s) {
            Some([1 | -1, n]) if *n > 0 => Some(*n as usize),
            Some([1 | -1, -1]) => None,
            shape => {
                return Err(InferenceError::ModelInvalid(format!(
                    "the embedder's output is {shape:?}, not [1, n]"
                )));
            }
        };
        let embedder_output = output.name().to_string();
        Ok(Self {
            detector,
            embedder,
            provider,
            detector_input,
            embedder_input,
            embedder_output,
            dims,
        })
    }

    /// The provider the runtime accepted.
    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// The faces in upright `image`, best scored first: each found, aligned and
    /// embedded. A face whose vector can't be had is left out.
    pub fn find(
        &mut self,
        image: &RgbImage<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Vec<Face>, InferenceError> {
        let detections = self.detect(image, cancel)?;
        let (width, height) = (image.width() as f32, image.height() as f32);
        let mut faces = Vec::with_capacity(detections.len());
        for detection in detections {
            cancelled(cancel)?;
            let embedding = match self.embed(image, &detection, cancel) {
                Ok(Some(embedding)) => embedding,
                Ok(None) | Err(InferenceError::OutputInvalid(_)) => continue,
                Err(e) => return Err(e),
            };
            let [x, y, w, h] = detection.bbox;
            let (left, top) = (x.max(0.0), y.max(0.0));
            let (right, bottom) = ((x + w).min(width), (y + h).min(height));
            faces.push(Face {
                bbox: [
                    left / width,
                    top / height,
                    (right - left).max(0.0) / width,
                    (bottom - top).max(0.0) / height,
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
        let input_name = self.detector_input.as_str();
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
        let (input_name, output_name, dims) = (
            self.embedder_input.as_str(),
            self.embedder_output.as_str(),
            self.dims,
        );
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
            let fits = match **shape {
                [1, n] => n > 0 && dims.is_none_or(|d| d as i64 == n),
                _ => false,
            };
            // The model's own contract broken: no face can be told by it.
            if !fits {
                return Err(InferenceError::ModelInvalid(format!(
                    "the embedder answered with shape {shape:?}, expected [1, {}]",
                    dims.map_or("n".to_string(), |d| d.to_string())
                )));
            }
            Ok(data.to_vec())
        })?;
        embed::normalized(vector).map(Some).ok_or_else(|| {
            InferenceError::OutputInvalid("the embedder's vector is not finite".into())
        })
    }
}

/// Refused unless `value`, which `what` names in errors, is a tensor of 32-bit floats
/// whose shape is `shape` where the file says: a dimension left open (negative) is
/// taken.
fn floats_of(
    value: &ort::value::ValueType,
    what: &str,
    shape: &[i64],
) -> Result<(), InferenceError> {
    let fits = match value {
        ort::value::ValueType::Tensor { ty, shape: has, .. } => {
            *ty == ort::value::TensorElementType::Float32
                && has.len() == shape.len()
                && has.iter().zip(shape).all(|(h, s)| h == s || *h < 0)
        }
        _ => false,
    };
    if fits {
        Ok(())
    } else {
        Err(InferenceError::ModelInvalid(format!(
            "{what} is {}, not 32-bit floats of {shape:?}",
            described(value)
        )))
    }
}

/// A graph's input or output as an error names it: its element type and shape, `?`
/// for a dimension left open.
fn described(value: &ort::value::ValueType) -> String {
    match value {
        ort::value::ValueType::Tensor { ty, shape, .. } => {
            let dims: Vec<String> = shape
                .iter()
                .map(|d| if *d < 0 { "?".into() } else { d.to_string() })
                .collect();
            format!(
                "{} of [{}]",
                format!("{ty:?}").to_lowercase(),
                dims.join(", ")
            )
        }
        _ => "not a tensor".into(),
    }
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

/// The name of `session`'s one input, `model` naming it in errors: refused unless the
/// graph has one input, of 32-bit floats, whose shape is `shape` where the file says.
fn sole_input(
    session: &OrtSession,
    model: &str,
    shape: [i64; 4],
) -> Result<String, InferenceError> {
    let [input] = session.inputs() else {
        return Err(InferenceError::ModelInvalid(format!(
            "the {model} doesn't have one input"
        )));
    };
    let fits = match input.dtype() {
        ort::value::ValueType::Tensor { ty, shape: has, .. } => {
            *ty == ort::value::TensorElementType::Float32
                && has.len() == 4
                && has.iter().zip(shape).all(|(h, s)| *h == s || *h < 0)
        }
        _ => false,
    };
    if !fits {
        return Err(InferenceError::ModelInvalid(format!(
            "the {model}'s input is {}, not 32-bit floats of {shape:?}",
            described(input.dtype())
        )));
    }
    Ok(input.name().to_string())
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
impl FaceFinder {
    /// The faces in `image`, stored as EXIF `orientation` (1 to 8) says, best scored
    /// first: found and embedded in the image turned upright, as the models were
    /// trained, and returned in the frame the image is stored in.
    fn find_oriented(
        &mut self,
        image: &RgbImage<'_>,
        orientation: u8,
        cancel: Cancel<'_>,
    ) -> Result<Vec<Face>, InferenceError> {
        let Some(turned) = crate::orient::upright(image, orientation) else {
            return self.find(image, cancel);
        };
        let (width, height) = (image.width(), image.height());
        let (uw, uh) = crate::orient::upright_size(orientation, width, height);
        let upright = RgbImage::new(uw, uh, &turned)?;
        let found = self.find(&upright, cancel)?;
        let back = |[u, v]: [f32; 2]| {
            let [x, y] = crate::orient::to_stored(
                orientation,
                width,
                height,
                [u * (uw - 1) as f32, v * (uh - 1) as f32],
            );
            [
                x / (width - 1).max(1) as f32,
                y / (height - 1).max(1) as f32,
            ]
        };
        Ok(found
            .into_iter()
            .map(|face| {
                let [x, y, w, h] = face.bbox;
                let [a, b] = [back([x, y]), back([x + w, y + h])];
                let (left, top) = (a[0].min(b[0]), a[1].min(b[1]));
                Face {
                    bbox: [
                        left.clamp(0.0, 1.0),
                        top.clamp(0.0, 1.0),
                        (a[0] - b[0]).abs().min(1.0 - left.clamp(0.0, 1.0)),
                        (a[1] - b[1]).abs().min(1.0 - top.clamp(0.0, 1.0)),
                    ],
                    landmarks: face.landmarks.map(back),
                    ..face
                }
            })
            .collect())
    }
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

    /// The real models on photos with faces, as `tests/real_models.rs` runs them:
    /// `RAWMAKASE_FACE_MODELS`, `RAWMAKASE_ORT_LIB` and `RAWMAKASE_FACE_IMAGES`.
    /// Photos are turned here only: the app's sources are upright already.
    fn finder() -> FaceFinder {
        let dir = std::env::var("RAWMAKASE_FACE_MODELS").expect("RAWMAKASE_FACE_MODELS");
        FaceFinder::load_with(Path::new(&dir), &LoadOptions::default()).unwrap()
    }

    fn photos() -> Vec<(std::path::PathBuf, image::RgbImage)> {
        let paths = std::env::var_os("RAWMAKASE_FACE_IMAGES").expect("RAWMAKASE_FACE_IMAGES");
        std::env::split_paths(&paths)
            .map(|path| {
                let image = image::open(&path).unwrap().to_rgb8();
                (path, image)
            })
            .collect()
    }

    fn find(finder: &mut FaceFinder, image: &image::RgbImage) -> Vec<Face> {
        let stop = AtomicBool::new(false);
        let view = RgbImage::new(
            image.width() as usize,
            image.height() as usize,
            image.as_raw(),
        )
        .unwrap();
        finder.find(&view, Cancel::new(&stop)).unwrap()
    }

    #[test]
    #[ignore = "needs the face models, an ONNX Runtime and photos with faces"]
    fn a_photo_stored_turned_finds_its_faces_upright() {
        let mut finder = finder();
        let stop = AtomicBool::new(false);
        for (path, image) in photos() {
            let upright = find(&mut finder, &image);
            // Stored a quarter anticlockwise, as a camera held upright stores it: EXIF 6
            // turns it back.
            let stored = image::imageops::rotate270(&image);
            let view = RgbImage::new(
                stored.width() as usize,
                stored.height() as usize,
                stored.as_raw(),
            )
            .unwrap();
            let turned = finder.find_oriented(&view, 6, Cancel::new(&stop)).unwrap();
            let sideways = finder.find(&view, Cancel::new(&stop)).unwrap();
            eprintln!(
                "{}: {} upright, {} turned back, {} sideways",
                path.display(),
                upright.len(),
                turned.len(),
                sideways.len()
            );
            for face in upright
                .iter()
                .filter(|f| f.pixels >= FACES.grouping.min_group_px)
            {
                let same = turned
                    .iter()
                    .map(|t| crate::embed::cosine_distance(&face.embedding, &t.embedding))
                    .fold(f32::MAX, f32::min);
                assert!(same < 1.0 - 0.363, "{}: {same}", path.display());
            }
            // In the stored frame: a box upright at (x, y) is stored at (y, 1 - x - w).
            for t in &turned {
                assert!(t.bbox.iter().all(|v| (0.0..=1.0).contains(v)));
            }
        }
    }
}
