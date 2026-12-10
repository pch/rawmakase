//! The detector's side of the pipeline, without the runtime: the photo made into its
//! input, and its answer read back as faces in the photo's pixels.
//!
//! The decoding is OpenCV's `FaceDetectorYN` for YuNet 2023mar (OpenCV 4.8 and later):
//! each cell of each grid predicts one face, whose score is the geometric mean of its
//! class and object scores, whose centre is the cell's position plus an offset, whose
//! size is the stride times an exponent, and whose five landmarks are offsets from the
//! cell, all in strides.

use crate::image::RgbImage;
use crate::manifest::DetectorSpec;
use rawmakase_inference::InferenceError;

/// A face the detector found, in the pixels of the image it was given (`(0, 0)` the
/// centre of the top-left pixel, as OpenCV has it).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Detection {
    /// Left, top, width and height.
    pub bbox: [f32; 4],
    /// 0 to 1.
    pub score: f32,
    /// The subject's right eye, left eye, nose tip, right and left mouth corners.
    pub landmarks: [[f32; 2]; 5],
}

impl Detection {
    /// The box's shorter side.
    pub fn short_side(&self) -> f32 {
        self.bbox[2].min(self.bbox[3])
    }

    fn area(&self) -> f32 {
        self.bbox[2].max(0.0) * self.bbox[3].max(0.0)
    }

    /// The area two boxes share over the area they cover.
    pub(crate) fn iou(&self, other: &Detection) -> f32 {
        let [ax, ay, aw, ah] = self.bbox;
        let [bx, by, bw, bh] = other.bbox;
        let w = ((ax + aw).min(bx + bw) - ax.max(bx)).max(0.0);
        let h = ((ay + ah).min(by + bh) - ay.max(by)).max(0.0);
        let shared = w * h;
        let union = self.area() + other.area() - shared;
        if union > 0.0 { shared / union } else { 0.0 }
    }
}

/// The detector's input for `image`: scaled to fit `fit` pixels square (at most
/// `spec.side`), keeping its proportions, padded with black to `spec.side` on the
/// right and at the bottom, as planes of blue, green and red, 0 to 255 (OpenCV's
/// `blobFromImage` without swapping channels). Also the scales from the image's pixels
/// to the input's, across and down.
pub fn input(image: &RgbImage<'_>, spec: &DetectorSpec, fit: usize) -> (Vec<f32>, [f32; 2]) {
    let side = spec.side;
    let fit = fit.clamp(1, side);
    let scale = fit as f32 / image.width().max(image.height()) as f32;
    let width = ((image.width() as f32 * scale).round() as usize).clamp(1, fit);
    let height = ((image.height() as f32 * scale).round() as usize).clamp(1, fit);
    let planes = image.resized_planes(width, height, [2, 1, 0]);
    let mut out = vec![0.0f32; 3 * side * side];
    for c in 0..3 {
        for y in 0..height {
            out[c * side * side + y * side..][..width]
                .copy_from_slice(&planes[c * width * height + y * width..][..width]);
        }
    }
    // Once rounded, the axes are scaled by slightly different factors, so the faces
    // are mapped back by each axis's own.
    let scale = [
        width as f32 / image.width() as f32,
        height as f32 / image.height() as f32,
    ];
    (out, scale)
}

/// One grid's outputs, as the graph returns them: per cell, its class score, object
/// score, box (4) and landmarks (10).
pub struct Grid<'a> {
    pub stride: usize,
    pub cls: &'a [f32],
    pub obj: &'a [f32],
    pub bbox: &'a [f32],
    pub kps: &'a [f32],
}

/// The faces the grids hold, in the image's pixels (the input's divided by `scale`,
/// across and down),
/// best first: those scoring at least the threshold and at least `spec.min_face_px` on
/// their shorter side, overlapping ones removed ([`suppress`]), at most `spec.top_k`.
pub fn decode(
    grids: &[Grid<'_>],
    scale: [f32; 2],
    spec: &DetectorSpec,
) -> Result<Vec<Detection>, InferenceError> {
    let [sx, sy] = scale;
    let mut found = Vec::new();
    for grid in grids {
        if grid.stride == 0 {
            return Err(InferenceError::ModelInvalid(
                "the detector has a grid of stride 0".into(),
            ));
        }
        let cols = spec.side / grid.stride;
        let cells = cols * cols;
        if grid.cls.len() != cells
            || grid.obj.len() != cells
            || grid.bbox.len() != 4 * cells
            || grid.kps.len() != 10 * cells
        {
            return Err(InferenceError::OutputInvalid(format!(
                "the detector's grid of stride {} doesn't hold {cells} cells",
                grid.stride
            )));
        }
        let stride = grid.stride as f32;
        for cell in 0..cells {
            let (row, col) = ((cell / cols) as f32, (cell % cols) as f32);
            let cls = grid.cls[cell].clamp(0.0, 1.0);
            let obj = grid.obj[cell].clamp(0.0, 1.0);
            let score = (cls * obj).sqrt();
            if score.is_nan() || score < spec.score_threshold {
                continue;
            }
            let b = &grid.bbox[cell * 4..][..4];
            let k = &grid.kps[cell * 10..][..10];
            let cx = (col + b[0]) * stride;
            let cy = (row + b[1]) * stride;
            let w = b[2].exp() * stride;
            let h = b[3].exp() * stride;
            let mut landmarks = [[0.0f32; 2]; 5];
            for (n, point) in landmarks.iter_mut().enumerate() {
                *point = [
                    (k[2 * n] + col) * stride / sx,
                    (k[2 * n + 1] + row) * stride / sy,
                ];
            }
            let face = Detection {
                bbox: [(cx - w / 2.0) / sx, (cy - h / 2.0) / sy, w / sx, h / sy],
                score,
                landmarks,
            };
            let finite = face.bbox.iter().all(|v| v.is_finite())
                && face.landmarks.iter().flatten().all(|v| v.is_finite());
            if finite && face.short_side() >= spec.min_face_px {
                found.push(face);
            }
        }
    }
    Ok(suppress(found, spec.nms_iou, spec.top_k))
}

/// Greedy non-maximum suppression, as OpenCV's `NMSBoxes`: the best scored face is
/// kept and every face overlapping it by more than `iou` dropped, then the next. At
/// most `top_k` are kept, counted after suppression (`NMSBoxes` counts the candidates
/// before it). Ties keep the order the faces came in.
pub fn suppress(mut faces: Vec<Detection>, iou: f32, top_k: usize) -> Vec<Detection> {
    faces.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Detection> = Vec::new();
    for face in faces {
        if kept.len() == top_k {
            break;
        }
        if kept.iter().all(|k| k.iou(&face) <= iou) {
            kept.push(face);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::FACES;

    const SPEC: DetectorSpec = FACES.detector;

    /// Empty grids of the detector's shape, every score 0.
    struct Grids {
        cls: Vec<Vec<f32>>,
        obj: Vec<Vec<f32>>,
        bbox: Vec<Vec<f32>>,
        kps: Vec<Vec<f32>>,
    }
    impl Grids {
        fn new() -> Self {
            let cells: Vec<usize> = SPEC
                .strides
                .iter()
                .map(|s| (SPEC.side / s).pow(2))
                .collect();
            Self {
                cls: cells.iter().map(|n| vec![0.0; *n]).collect(),
                obj: cells.iter().map(|n| vec![0.0; *n]).collect(),
                bbox: cells.iter().map(|n| vec![0.0; 4 * n]).collect(),
                kps: cells.iter().map(|n| vec![0.0; 10 * n]).collect(),
            }
        }
        /// A face in grid `g` at cell (`row`, `col`), with scores, box offsets and
        /// landmark offsets in strides.
        fn set(
            &mut self,
            g: usize,
            row: usize,
            col: usize,
            scores: (f32, f32),
            b: [f32; 4],
            k: [f32; 10],
        ) {
            let cell = row * (SPEC.side / SPEC.strides[g]) + col;
            self.cls[g][cell] = scores.0;
            self.obj[g][cell] = scores.1;
            self.bbox[g][cell * 4..][..4].copy_from_slice(&b);
            self.kps[g][cell * 10..][..10].copy_from_slice(&k);
        }
        fn grids(&self) -> Vec<Grid<'_>> {
            (0..3)
                .map(|g| Grid {
                    stride: SPEC.strides[g],
                    cls: &self.cls[g],
                    obj: &self.obj[g],
                    bbox: &self.bbox[g],
                    kps: &self.kps[g],
                })
                .collect()
        }
    }

    #[test]
    fn a_cell_decodes_to_its_box_score_and_landmarks() {
        let mut grids = Grids::new();
        // Stride 16, row 10, column 20: a 64 × 32 face (e^2 and e^1 strides) centred a
        // quarter stride right of the cell, scored sqrt(0.81 × 1.0).
        let (w, h) = (4f32.ln(), 2f32.ln());
        let k = [0.0, 0.0, 1.0, 0.0, 0.5, 0.5, 0.0, 1.0, 1.0, 1.0];
        grids.set(1, 10, 20, (0.81, 1.0), [0.25, 0.0, w, h], k);
        let faces = decode(&grids.grids(), [0.5, 0.5], &SPEC).unwrap();
        assert_eq!(faces.len(), 1);
        let face = faces[0];
        assert!((face.score - 0.9).abs() < 1e-6);
        // Centre (20.25 × 16, 10 × 16) = (324, 160) in the input; half scale: doubled.
        let expected = [(324.0 - 32.0) * 2.0, (160.0 - 16.0) * 2.0, 128.0, 64.0];
        for (got, want) in face.bbox.iter().zip(expected) {
            assert!((got - want).abs() < 1e-3, "{:?}", face.bbox);
        }
        assert_eq!(face.landmarks[0], [640.0, 320.0]);
        assert_eq!(face.landmarks[1], [672.0, 320.0]);
        assert_eq!(face.landmarks[2], [656.0, 336.0]);
        assert_eq!(face.landmarks[4], [672.0, 352.0]);
    }

    #[test]
    fn low_scores_small_faces_and_nonsense_are_dropped() {
        let mut grids = Grids::new();
        let k = [0.0; 10];
        // Below the threshold: sqrt(0.9 × 0.5).
        grids.set(2, 1, 1, (0.9, 0.5), [0.0, 0.0, 1.0, 1.0], k);
        // Tiny: one stride of 8 pixels.
        grids.set(0, 5, 5, (1.0, 1.0), [0.0, 0.0, 0.0, 0.0], k);
        // Not a number.
        grids.set(2, 3, 3, (f32::NAN, 1.0), [0.0, 0.0, 1.0, 1.0], k);
        grids.set(2, 5, 5, (1.0, 1.0), [0.0, f32::INFINITY, 1.0, 1.0], k);
        // Scores beyond 0 to 1 are clamped, as OpenCV does: this one counts as 1.
        grids.set(2, 9, 9, (1.7, 1.2), [0.0, 0.0, 1.0, 1.0], k);
        let faces = decode(&grids.grids(), [1.0, 1.0], &SPEC).unwrap();
        assert_eq!(faces.len(), 1, "{faces:?}");
        assert_eq!(faces[0].score, 1.0);
        assert!((faces[0].bbox[2] - 32.0 * std::f32::consts::E).abs() < 1e-3);
    }

    #[test]
    fn a_grid_of_the_wrong_shape_is_an_error() {
        let grids = Grids::new();
        let mut list = grids.grids();
        list[0].kps = &list[0].kps[1..];
        assert!(matches!(
            decode(&list, [1.0, 1.0], &SPEC),
            Err(InferenceError::OutputInvalid(_))
        ));
    }

    #[test]
    fn overlapping_faces_keep_the_best_and_distant_ones_stay() {
        let face = |x: f32, score: f32| Detection {
            bbox: [x, 0.0, 100.0, 100.0],
            score,
            landmarks: [[0.0; 2]; 5],
        };
        // 10 apart: IoU 90/110; 60 apart: IoU 40/160; 200 apart: none.
        let kept = suppress(
            vec![
                face(10.0, 0.8),
                face(0.0, 0.9),
                face(60.0, 0.85),
                face(200.0, 0.7),
            ],
            0.3,
            10,
        );
        let xs: Vec<f32> = kept.iter().map(|f| f.bbox[0]).collect();
        assert_eq!(xs, [0.0, 60.0, 200.0]);
        // At most top_k.
        assert_eq!(suppress(kept, 0.3, 2).len(), 2);
        assert!((face(0.0, 1.0).iou(&face(50.0, 1.0)) - 50.0 / 150.0).abs() < 1e-6);
    }

    #[test]
    fn the_input_is_letterboxed_bgr_with_its_scale() {
        // 1280 × 640, red: scaled by a half to 640 × 320, the rest black.
        let pixels: Vec<u8> = std::iter::repeat_n([200u8, 0, 10], 1280 * 640)
            .flatten()
            .collect();
        let image = RgbImage::new(1280, 640, &pixels).unwrap();
        let (input, scale) = input(&image, &SPEC, SPEC.side);
        assert_eq!(scale, [0.5, 0.5]);
        let side = SPEC.side;
        assert_eq!(input.len(), 3 * side * side);
        let at = |c: usize, x: usize, y: usize| input[c * side * side + y * side + x];
        // Blue, green, red.
        assert_eq!((at(0, 5, 5), at(1, 5, 5), at(2, 5, 5)), (10.0, 0.0, 200.0));
        assert_eq!(at(2, 639, 319), 200.0);
        assert_eq!(at(2, 5, 320), 0.0);
        // A small image is enlarged to the input.
        let small = RgbImage::new(64, 32, &pixels[..64 * 32 * 3]).unwrap();
        assert_eq!(super::input(&small, &SPEC, SPEC.side).1, [10.0, 10.0]);
        // Fitted to a smaller square, in the corner of the input.
        let (half, scale) = super::input(&image, &SPEC, SPEC.close_up);
        assert_eq!(scale, [SPEC.close_up as f32 / 1280.0; 2]);
        let at = |c: usize, x: usize, y: usize| half[c * side * side + y * side + x];
        assert_eq!((at(2, 5, 5), at(2, SPEC.close_up + 1, 5)), (200.0, 0.0));
    }

    /// Each axis is mapped back by its own scale: on a 3:2 photo fitted to the
    /// close-up pass, 1600 pixels become 320 (a fifth) and 1067 become 213, not quite
    /// a fifth, and a face must come back where it was on both axes.
    #[test]
    fn each_axis_is_scaled_back_by_its_own_factor() {
        let pixels = vec![0u8; 1600 * 1067 * 3];
        let image = RgbImage::new(1600, 1067, &pixels).unwrap();
        let (_, scale) = super::input(&image, &SPEC, SPEC.close_up);
        assert_eq!(scale, [320.0 / 1600.0, 213.0 / 1067.0]);
        // Stride 32, row 5, column 9: a 64 × 64 face centred at (304, 176) in the
        // input, so its corner at (272, 144), and its landmarks at the cell, (288, 160).
        let mut grids = Grids::new();
        let (k, w, h) = ([0.0; 10], 2f32.ln(), 2f32.ln());
        grids.set(2, 5, 9, (1.0, 1.0), [0.5, 0.5, w, h], k);
        let face = decode(&grids.grids(), scale, &SPEC).unwrap()[0];
        let want = [272.0 / scale[0], 144.0 / scale[1]];
        assert!((face.bbox[0] - want[0]).abs() < 1e-2, "{:?}", face.bbox);
        assert!((face.bbox[1] - want[1]).abs() < 1e-2, "{:?}", face.bbox);
        assert!((face.landmarks[0][1] - 160.0 / scale[1]).abs() < 1e-2);
    }

    #[test]
    fn a_grid_of_stride_zero_is_an_error() {
        let grids = Grids::new();
        let mut list = grids.grids();
        list[0].stride = 0;
        assert!(matches!(
            decode(&list, [1.0, 1.0], &SPEC),
            Err(InferenceError::ModelInvalid(_))
        ));
    }
}
