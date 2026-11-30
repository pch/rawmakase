//! Each selection network's input and answer as values, for an app that runs a
//! network its own way (on the Neural Engine, say) and hands its answer back.
//!
//! The sessions feed and read their networks through these same functions
//! ([`SkySession::select`](crate::SkySession::select),
//! [`Session::analyze`](crate::Session::analyze)), so an answer from elsewhere
//! is checked and read exactly as theirs is. The steps, for Sky:
//! [`sky_input`], the model run on its tensor, then [`SkyAnswer::coverage`].
//! For Subject: [`encoder_input`] and [`panoptic_input`], both models run,
//! [`Embedding::from_outputs`](crate::Embedding::from_outputs) and
//! [`PanopticAnswer::labels`], then
//! [`Decoder::analyze_from`](crate::Decoder::analyze_from), which runs SAM 2's
//! decoder, loaded alone ([`Subject::load_decoder`](crate::Subject::load_decoder));
//! clicks on the photo go to [`Decoder::segment`](crate::Decoder::segment).
//!
//! Each network's inputs and outputs are named in [`names`], as its ONNX file
//! names them, and its sizes are its spec's in [`manifest`](crate::manifest); a
//! copy converted for another runtime takes and gives the same shapes.

use rawmakase_cancel::Cancel;
use rawmakase_inference::InferenceError;

use crate::kinds::{self, Kinds};
pub use crate::manifest::names;
use crate::manifest::{PANOPTIC, SKY, SUBJECT};
use crate::panoptic::{self, Labels};
use crate::process::{self, Coverage, RgbImage};

/// What a network is fed for one photo: the planar `[1, 3, height, width]`
/// float tensor, flat and channel-major, the photo scaled to the network's
/// input and normalized by its mean and deviation.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub width: usize,
    pub height: usize,
    pub tensor: Vec<f32>,
}

/// A network's output as a runtime gives it: its shape and its values, flat
/// and row-major. Checked where it is read: a shape that doesn't match its
/// values, or isn't the network's, is
/// [`InferenceError::OutputInvalid`].
#[derive(Clone, Debug, PartialEq)]
pub struct Tensor {
    pub shape: Vec<usize>,
    pub data: Vec<f32>,
}

impl Tensor {
    /// An output ONNX Runtime gave, whose dimensions are signed.
    pub(crate) fn from_runtime(shape: &[i64], data: &[f32]) -> Result<Self, InferenceError> {
        let shape = shape
            .iter()
            .map(|d| usize::try_from(*d))
            .collect::<Result<Vec<usize>, _>>()
            .map_err(|_| InferenceError::OutputInvalid(format!("an output has shape {shape:?}")))?;
        Ok(Tensor {
            shape,
            data: data.to_vec(),
        })
    }

    /// Its `N` dimensions, when it has `N` and as many values as they hold;
    /// `what` names it in the error.
    pub(crate) fn dims<const N: usize>(&self, what: &str) -> Result<[usize; N], InferenceError> {
        let dims: Option<[usize; N]> = self.shape.as_slice().try_into().ok();
        let count = dims.and_then(|d| d.iter().try_fold(1usize, |n, d| n.checked_mul(*d)));
        match dims {
            Some(dims) if count == Some(self.data.len()) => Ok(dims),
            _ => Err(InferenceError::OutputInvalid(format!(
                "{what} has shape {:?} and {} values",
                self.shape,
                self.data.len()
            ))),
        }
    }
}

/// What the sky model ([`SKY`]) is fed for `image`, as
/// [`SkySession::select`](crate::SkySession::select) feeds it: scaled to the
/// model's long edge, its proportions kept, unless that would leave a side
/// too short for the network.
pub fn sky_input(image: &RgbImage) -> Result<Input, InferenceError> {
    process::check_image(image)?;
    let (width, height) = sky_input_size(image.width, image.height);
    Ok(Input {
        width,
        height,
        tensor: process::preprocess_sized(image, width, height, SKY.mean, SKY.std)?,
    })
}

/// What the panoptic model ([`PANOPTIC`]) is fed for `image`, as
/// [`Session::analyze`](crate::Session::analyze) feeds it: scaled to the
/// model's long edge, its proportions kept. The model also takes a pixel mask
/// ([`names::PIXEL_MASK`]) of `[1, side, side]` ones, 64-bit integers, the
/// spec's [`pixel_mask_side`](crate::PanopticSpec::pixel_mask_side) on a side:
/// every pixel is real.
pub fn panoptic_input(image: &RgbImage) -> Result<Input, InferenceError> {
    process::check_image(image)?;
    let (width, height) = panoptic_input_size(image.width, image.height);
    Ok(Input {
        width,
        height,
        tensor: process::preprocess_sized(image, width, height, PANOPTIC.mean, PANOPTIC.std)?,
    })
}

/// The size of the sky model's input for a photo of `width` x `height`
/// ([`sky_input`]): for an app that asks whether a converted copy of the model
/// takes it before making the input.
pub fn sky_input_size(width: usize, height: usize) -> (usize, usize) {
    let scale = SKY.long_edge as f64 / width.max(height) as f64;
    let side = |v: usize| ((v as f64 * scale).round() as usize).max(SKY.min_side);
    (side(width), side(height))
}

/// The size of the panoptic model's input for a photo of `width` x `height`
/// ([`panoptic_input`]).
pub fn panoptic_input_size(width: usize, height: usize) -> (usize, usize) {
    let scale = PANOPTIC.long_edge as f64 / width.max(height) as f64;
    let side = |v: usize| ((v as f64 * scale).round() as usize).max(1);
    (side(width), side(height))
}

/// What SAM 2's image encoder ([`SUBJECT`]) is fed for `image`, as
/// [`Session::embed`](crate::Session::embed) feeds it: stretched to its
/// square input.
pub fn encoder_input(image: &RgbImage) -> Result<Input, InferenceError> {
    let size = SUBJECT.input_size;
    Ok(Input {
        width: size,
        height: size,
        tensor: process::preprocess(image, size, SUBJECT.mean, SUBJECT.std)?,
    })
}

/// The sky model's two answers for one [`Input`]: the sky's probability at
/// each of its pixels (`[1, height, width]`, [`names::SKY`]), and its class
/// scores (`[1, classes, height / 4, width / 4]`, [`names::SKY_SCORES`]).
#[derive(Clone, Debug, PartialEq)]
pub struct SkyAnswer {
    pub probability: Tensor,
    pub scores: Tensor,
}

impl SkyAnswer {
    /// The photo's sky as coverage in `image`'s frame, all zero when there is
    /// none, from this answer for `input` ([`sky_input`] of `image`):
    /// [`SkySession::select`](crate::SkySession::select)'s last step. Its time
    /// grows with the photo: about a quarter of a second at 1280 pixels on the
    /// long side, ten seconds at 4096. Cancellable.
    pub fn coverage(
        &self,
        image: &RgbImage,
        input: &Input,
        cancel: Cancel<'_>,
    ) -> Result<Coverage, InferenceError> {
        process::check_image(image)?;
        let kinds = self.kinds(input.width, input.height)?;
        crate::auto::sky_with_modes(
            image,
            &self.probability.data,
            input.width,
            input.height,
            &kinds,
            cancel,
        )
        .map(|(coverage, _)| coverage)
    }

    /// The kinds of sky the class scores show, checked against an input of
    /// `width` x `height`: one image, on a grid a quarter of the input's sides.
    pub(crate) fn kinds(&self, width: usize, height: usize) -> Result<Kinds, InferenceError> {
        if self.probability.dims::<3>("the sky model's probability")? != [1, height, width] {
            return Err(InferenceError::OutputInvalid(format!(
                "the sky model answered with shape {:?} for a {width}x{height} input",
                self.probability.shape
            )));
        }
        match self.scores.dims::<4>("the sky model's class scores")? {
            [1, classes, h, w] if h == height / 4 && w == width / 4 => {
                kinds::kinds(&self.scores.data, classes, w, h)
            }
            _ => Err(InferenceError::OutputInvalid(format!(
                "the sky model's class scores have shape {:?} for a {width}x{height} input",
                self.scores.shape
            ))),
        }
    }
}

/// The panoptic model's answer for one [`Input`]: its class logits
/// (`[1, queries, classes]`, the last class meaning "nothing";
/// [`names::PANOPTIC_LOGITS`]) and each query's mask logits
/// (`[1, queries, height, width]`; [`names::PANOPTIC_MASKS`]).
#[derive(Clone, Debug, PartialEq)]
pub struct PanopticAnswer {
    pub logits: Tensor,
    pub masks: Tensor,
}

impl PanopticAnswer {
    /// The people and animals the answer finds, largest first, as
    /// [`Session::analyze`](crate::Session::analyze) reads them.
    pub fn labels(&self) -> Result<Labels, InferenceError> {
        let [one, queries, classes] = self.logits.dims::<3>("the panoptic model's logits")?;
        let [batch, mask_queries, height, width] =
            self.masks.dims::<4>("the panoptic model's masks")?;
        if one != 1 || batch != 1 || mask_queries != queries {
            return Err(InferenceError::OutputInvalid(format!(
                "the panoptic output shapes are {:?} and {:?}",
                self.logits.shape, self.masks.shape
            )));
        }
        panoptic::decode(
            &PANOPTIC,
            &self.logits.data,
            &self.masks.data,
            queries,
            classes,
            width,
            height,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: usize, height: usize) -> RgbImage {
        RgbImage {
            width,
            height,
            data: (0..width * height * 3).map(|i| (i % 251) as u8).collect(),
        }
    }

    fn tensor(shape: &[usize]) -> Tensor {
        Tensor {
            shape: shape.to_vec(),
            data: vec![0.; shape.iter().product()],
        }
    }

    #[test]
    fn each_network_is_fed_its_size_normalized_as_the_sessions_feed_it() {
        let photo = image(1600, 1067);
        let sky = sky_input(&photo).unwrap();
        assert_eq!((sky.width, sky.height), (1024, 683));
        assert_eq!(
            sky.tensor,
            process::preprocess_sized(&photo, 1024, 683, SKY.mean, SKY.std).unwrap()
        );
        let panoptic = panoptic_input(&photo).unwrap();
        assert_eq!((panoptic.width, panoptic.height), (800, 534));
        assert_eq!(panoptic.tensor.len(), 3 * 800 * 534);
        let encoder = encoder_input(&photo).unwrap();
        assert_eq!((encoder.width, encoder.height), (1024, 1024));
        assert_eq!(encoder.tensor.len(), 3 * 1024 * 1024);
        // A narrow photo keeps a side the sky network can take.
        assert_eq!(
            (
                sky_input(&image(10, 4000)).unwrap().width,
                panoptic_input(&image(10, 4000)).unwrap().width
            ),
            (SKY.min_side, 2)
        );
        assert!(sky_input(&image(0, 0)).is_err());
    }

    #[test]
    fn a_sky_answer_is_read_only_in_the_models_shapes() {
        let photo = image(64, 64);
        let input = sky_input(&photo).unwrap();
        let (w, h) = (input.width, input.height);
        let answer = |probability: &[usize], scores: &[usize]| SkyAnswer {
            probability: tensor(probability),
            scores: tensor(scores),
        };
        let coverage = answer(&[1, h, w], &[1, 150, h / 4, w / 4])
            .coverage(&photo, &input, Cancel::NEVER)
            .unwrap();
        assert_eq!(
            (coverage.width, coverage.height),
            process::output_size(&photo)
        );
        assert!(coverage.data.iter().all(|&c| c == 0));
        for wrong in [
            answer(&[1, h, w - 1], &[1, 150, h / 4, w / 4]),
            answer(&[1, h, w], &[1, 150, h / 2, w / 2]),
            answer(&[1, h, w], &[2, 150, h / 4, w / 4]),
            answer(&[1, h, w], &[150, h / 4, w / 4]),
        ] {
            assert!(wrong.coverage(&photo, &input, Cancel::NEVER).is_err());
        }
        let mut short = answer(&[1, h, w], &[1, 150, h / 4, w / 4]);
        short.scores.data.pop();
        assert!(short.coverage(&photo, &input, Cancel::NEVER).is_err());
        // An input whose size overflows is refused, not multiplied.
        let huge = Input {
            width: usize::MAX / 2 + 1,
            height: 2,
            tensor: Vec::new(),
        };
        let answer = answer(&[1, h, w], &[1, 150, h / 4, w / 4]);
        assert!(answer.coverage(&photo, &huge, Cancel::NEVER).is_err());
        // A photo whose pixels don't fill it is refused, as the sessions refuse it.
        let mut short = photo;
        short.data.truncate(300);
        assert!(answer.coverage(&short, &input, Cancel::NEVER).is_err());
        assert!(
            answer
                .coverage(&image(0, 0), &input, Cancel::NEVER)
                .is_err()
        );
    }

    /// The model sure of sky over the top half of the photo: the coverage is the
    /// sky's there and nowhere near the bottom.
    #[test]
    fn a_sky_answer_from_elsewhere_selects_the_sky_it_finds() {
        let photo = image(256, 256);
        let input = sky_input(&photo).unwrap();
        let (w, h) = (input.width, input.height);
        let probability = (0..w * h)
            .map(|i| if i / w < h / 2 { 1. } else { 0. })
            .collect();
        let coverage = SkyAnswer {
            probability: Tensor {
                shape: vec![1, h, w],
                data: probability,
            },
            scores: tensor(&[1, 150, h / 4, w / 4]),
        }
        .coverage(&photo, &input, Cancel::NEVER)
        .unwrap();
        let row = |y: usize| &coverage.data[y * coverage.width..(y + 1) * coverage.width];
        assert!(row(coverage.height / 8).iter().all(|&c| c > 200));
        assert!(row(coverage.height * 7 / 8).iter().all(|&c| c < 50));
    }

    #[test]
    fn the_sky_model_is_fed_the_long_edge_and_never_too_narrow_a_side() {
        for (photo, fed) in [
            ((1280, 853), (1024, 682)),
            ((853, 1280), (682, 1024)),
            ((300, 200), (1024, 683)),
            ((1280, 20), (1024, 64)),
        ] {
            let input = sky_input(&image(photo.0, photo.1)).unwrap();
            assert_eq!((input.width, input.height), fed, "{photo:?}");
        }
    }

    #[test]
    fn the_sky_class_scores_are_one_image_on_a_quarter_grid() {
        let answer = |scores: &[usize]| SkyAnswer {
            probability: tensor(&[1, 682, 1024]),
            scores: tensor(scores),
        };
        let kinds = answer(&[1, 150, 170, 256]).kinds(1024, 682).unwrap();
        assert_eq!((kinds.width, kinds.height), (256, 170));
        for shape in [
            &[1, 150, 171, 256][..],
            &[2, 150, 170, 256],
            &[150, 170, 256],
            &[1, 150, 170, 256, 1],
        ] {
            assert!(
                matches!(
                    answer(shape).kinds(1024, 682),
                    Err(InferenceError::OutputInvalid(_))
                ),
                "{shape:?}"
            );
        }
    }

    #[test]
    fn a_panoptic_answer_is_read_only_in_the_models_shapes() {
        let answer = |logits: &[usize], masks: &[usize]| PanopticAnswer {
            logits: tensor(logits),
            masks: tensor(masks),
        };
        // Nothing the model is sure of: no people or animals.
        let labels = answer(&[1, 100, 134], &[1, 100, 200, 134])
            .labels()
            .unwrap();
        assert!(labels.instances.is_empty());
        for wrong in [
            answer(&[100, 134], &[1, 100, 200, 134]),
            answer(&[1, 100, 134], &[1, 99, 200, 134]),
            answer(&[2, 100, 134], &[2, 100, 200, 134]),
        ] {
            assert!(wrong.labels().is_err());
        }
    }

    #[test]
    fn a_runtimes_signed_shape_must_be_a_size() {
        assert_eq!(
            Tensor::from_runtime(&[1, 2], &[0., 0.])
                .unwrap()
                .dims::<2>("x")
                .unwrap(),
            [1, 2]
        );
        assert!(Tensor::from_runtime(&[1, -1], &[0.]).is_err());
        assert!(
            Tensor::from_runtime(&[1, 3], &[0.])
                .unwrap()
                .dims::<2>("x")
                .is_err()
        );
        let overflowing = Tensor {
            shape: vec![usize::MAX, 2],
            data: Vec::new(),
        };
        assert!(overflowing.dims::<2>("x").is_err());
    }
}
