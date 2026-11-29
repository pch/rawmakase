//! Aligning a face for the embedder: the similarity transform (rotation, uniform scale
//! and translation) that best takes its five landmarks onto the embedder's template, and
//! the face warped through it, as OpenCV's `FaceRecognizerSF::alignCrop` does.

use crate::image::RgbImage;

/// `[a, b, tx, ty]`: a point `(x, y)` goes to `(a·x − b·y + tx, b·x + a·y + ty)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Similarity(pub [f32; 4]);

impl Similarity {
    pub fn apply(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [a, b, tx, ty] = self.0;
        [a * x - b * y + tx, b * x + a * y + ty]
    }

    /// The transform back, `None` when this one collapses the plane or either isn't
    /// finite.
    pub fn inverse(&self) -> Option<Similarity> {
        let [a, b, tx, ty] = self.0;
        let norm = a * a + b * b;
        if !norm.is_finite() || norm <= f32::EPSILON {
            return None;
        }
        let (ia, ib) = (a / norm, -b / norm);
        let back = [ia, ib, -(ia * tx - ib * ty), -(ib * tx + ia * ty)];
        back.iter()
            .all(|v| v.is_finite())
            .then_some(Similarity(back))
    }
}

/// The similarity taking `from` onto `to` with the least squared error, without a
/// reflection (Umeyama's estimate, in closed form for the plane). `None` when the points
/// of `from` all coincide or any is not finite.
pub fn similarity(from: &[[f32; 2]; 5], to: &[[f32; 2]; 5]) -> Option<Similarity> {
    if from.iter().chain(to).flatten().any(|v| !v.is_finite()) {
        return None;
    }
    let mean = |points: &[[f32; 2]; 5]| {
        let (sx, sy) = points.iter().fold((0.0f64, 0.0f64), |(x, y), p| {
            (x + f64::from(p[0]), y + f64::from(p[1]))
        });
        (sx / 5.0, sy / 5.0)
    };
    let (fx, fy) = mean(from);
    let (tx, ty) = mean(to);
    let (mut dot, mut cross, mut norm) = (0.0f64, 0.0f64, 0.0f64);
    for (f, t) in from.iter().zip(to) {
        let (x, y) = (f64::from(f[0]) - fx, f64::from(f[1]) - fy);
        let (u, v) = (f64::from(t[0]) - tx, f64::from(t[1]) - ty);
        dot += x * u + y * v;
        cross += x * v - y * u;
        norm += x * x + y * y;
    }
    if norm <= 1e-12 {
        return None;
    }
    let (a, b) = (dot / norm, cross / norm);
    Some(Similarity([
        a as f32,
        b as f32,
        (tx - (a * fx - b * fy)) as f32,
        (ty - (b * fx + a * fy)) as f32,
    ]))
}

/// The `side × side` face `transform` takes out of `image` (which maps the image's
/// pixels to the face's), as planes of red, green and blue, 0 to 255: each pixel read
/// between the image's four nearest, black beyond its edges, as OpenCV's `warpAffine`
/// with linear interpolation and a constant border.
pub fn warp(image: &RgbImage<'_>, transform: &Similarity, side: usize) -> Option<Vec<f32>> {
    let back = transform.inverse()?;
    let mut out = vec![0.0f32; 3 * side * side];
    for y in 0..side {
        for x in 0..side {
            let [sx, sy] = back.apply([x as f32, y as f32]);
            for c in 0..3 {
                out[c * side * side + y * side + x] = image.bilinear(sx, sy, c);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::FACES;

    const TEMPLATE: [[f32; 2]; 5] = FACES.embedder.template;

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
    }

    #[test]
    fn a_rotated_scaled_and_moved_template_is_found_exactly() {
        // Turned 30 degrees, scaled 2.5 times and moved: the estimate undoes it.
        let (s, c) = (30f32.to_radians().sin(), 30f32.to_radians().cos());
        let truth = Similarity([2.5 * c, 2.5 * s, 400.0, -120.0]);
        let landmarks = TEMPLATE.map(|p| truth.apply(p));
        let found = similarity(&landmarks, &TEMPLATE).unwrap();
        for (l, t) in landmarks.iter().zip(TEMPLATE) {
            assert!(close(found.apply(*l), t), "{:?}", found.apply(*l));
        }
        let back = found.inverse().unwrap();
        for (l, t) in landmarks.iter().zip(TEMPLATE) {
            assert!(close(back.apply(t), *l));
        }
    }

    #[test]
    fn noisy_landmarks_get_the_least_squares_fit_and_mirrored_ones_no_reflection() {
        let mut landmarks = TEMPLATE.map(|[x, y]| [x * 2.0 + 10.0, y * 2.0 + 20.0]);
        landmarks[2][0] += 3.0;
        let found = similarity(&landmarks, &TEMPLATE).unwrap();
        // Close to halving and moving back; the nose's error is shared out.
        assert!(
            (found.0[0] - 0.5).abs() < 0.01 && found.0[1].abs() < 0.01,
            "{found:?}"
        );
        // A mirrored face is never flipped back, which a transform with a reflection
        // would do exactly: its left eye can't land on the template's left eye.
        let mirrored = TEMPLATE.map(|[x, y]| [-x, y]);
        let found = similarity(&mirrored, &TEMPLATE).unwrap();
        assert!(!close(found.apply(mirrored[0]), TEMPLATE[0]));
        // Degenerate input has none.
        assert!(similarity(&[[1.0, 1.0]; 5], &TEMPLATE).is_none());
        let mut nan = TEMPLATE;
        nan[0][0] = f32::NAN;
        assert!(similarity(&nan, &TEMPLATE).is_none());
    }

    #[test]
    fn warping_takes_the_face_out_upright() {
        // A 300 × 300 image, red at the left eye, green at the right mouth corner (the
        // image's left), each a 5 × 5 square, of a face twice the template's size
        // moved by (50, 60).
        let mut pixels = vec![0u8; 300 * 300 * 3];
        let place = |p: [f32; 2]| [p[0] * 2.0 + 50.0, p[1] * 2.0 + 60.0];
        let mut paint = |at: [f32; 2], c: usize| {
            for dy in -2..=2 {
                for dx in -2..=2 {
                    let (x, y) = (
                        (at[0].round() as i32 + dx) as usize,
                        (at[1].round() as i32 + dy) as usize,
                    );
                    pixels[(y * 300 + x) * 3 + c] = 255;
                }
            }
        };
        let landmarks = TEMPLATE.map(place);
        paint(landmarks[1], 0);
        paint(landmarks[3], 1);
        let image = RgbImage::new(300, 300, &pixels).unwrap();
        let transform = similarity(&landmarks, &TEMPLATE).unwrap();
        let side = FACES.embedder.side;
        let face = warp(&image, &transform, side).unwrap();
        let at = |c: usize, p: [f32; 2]| {
            face[c * side * side + p[1].round() as usize * side + p[0].round() as usize]
        };
        assert_eq!(at(0, TEMPLATE[1]), 255.0);
        assert_eq!(at(1, TEMPLATE[3]), 255.0);
        assert_eq!(at(0, TEMPLATE[0]), 0.0);
        // Nothing beyond the image: a face at its corner reads black outside.
        let corner = similarity(&TEMPLATE.map(|[x, y]| [x - 60.0, y - 60.0]), &TEMPLATE).unwrap();
        let face = warp(&image, &corner, side).unwrap();
        assert_eq!(face[0], 0.0);
    }

    /// A transform that isn't finite has no inverse, nor one whose inverse isn't.
    #[test]
    fn a_transform_that_is_not_finite_has_no_inverse() {
        assert!(
            Similarity([f32::INFINITY, 0.0, 0.0, 0.0])
                .inverse()
                .is_none()
        );
        assert!(Similarity([1.0, 0.0, f32::NAN, 0.0]).inverse().is_none());
        assert!(
            Similarity([1.0, 0.0, 0.0, f32::INFINITY])
                .inverse()
                .is_none()
        );
        assert!(Similarity([1e30, 1e30, 0.0, 0.0]).inverse().is_none());
        assert!(Similarity([1.0, 0.0, 5.0, 0.0]).inverse().is_some());
    }
}
