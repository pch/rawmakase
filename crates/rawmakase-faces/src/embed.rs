//! The embedder's answer as a face's identity: a unit vector, compared with another by
//! cosine distance.

use crate::align::{similarity, warp};
use crate::detect::Detection;
use crate::image::RgbImage;
use crate::manifest::EmbedderSpec;

/// `vector` scaled to length 1; `None` when it holds a value that isn't finite or has
/// no length, which no face should give.
pub fn normalized(mut vector: Vec<f32>) -> Option<Vec<f32>> {
    if vector.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let length = vector
        .iter()
        .map(|v| f64::from(*v) * f64::from(*v))
        .sum::<f64>()
        .sqrt();
    if length <= 1e-12 {
        return None;
    }
    for v in &mut vector {
        *v = (f64::from(*v) / length) as f32;
    }
    Some(vector)
}

/// One minus the cosine similarity of two unit vectors: 0 for the same direction, 1
/// for unrelated ones, 2 for opposite ones.
pub fn cosine_distance(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    (1.0 - dot).clamp(0.0, 2.0)
}

/// The embedder's input for `face` in `image`: the face aligned to the template, as
/// planes of red, green and blue, 0 to 255 (OpenCV's `alignCrop`, then `blobFromImage`
/// swapping blue and red back). `None` when its landmarks give no transform.
pub fn input(image: &RgbImage<'_>, face: &Detection, spec: &EmbedderSpec) -> Option<Vec<f32>> {
    let transform = similarity(&face.landmarks, &spec.template)?;
    warp(image, &transform, spec.side)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vectors_are_made_unit_and_compared_by_angle() {
        let a = normalized(vec![3.0, 4.0]).unwrap();
        assert!((a[0] - 0.6).abs() < 1e-6 && (a[1] - 0.8).abs() < 1e-6);
        assert!(normalized(vec![0.0, 0.0]).is_none());
        assert!(normalized(vec![1.0, f32::NAN]).is_none());
        let b = normalized(vec![-4.0, 3.0]).unwrap();
        assert!(cosine_distance(&a, &a).abs() < 1e-6);
        assert!((cosine_distance(&a, &b) - 1.0).abs() < 1e-6);
        let c: Vec<f32> = a.iter().map(|v| -v).collect();
        assert!((cosine_distance(&a, &c) - 2.0).abs() < 1e-6);
    }
}
