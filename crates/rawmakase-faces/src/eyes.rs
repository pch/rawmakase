//! Which eye of a face to check for focus, and which face of a photo to check
//! first: the magnifier's Track Eyes shows the photo's main subject's nearer
//! eye, the one a photographer focuses on, so sharpness can be judged while
//! flipping through photos.
//!
//! Everything here is in the frame the faces were found in, as fractions of
//! its width and height ([`crate::Face`]); `aspect` is that frame's width over
//! its height, so that distances are measured in the photo's own proportions.

/// Which of the five landmarks ([`crate::Face::landmarks`]) are the eyes and
/// the nose tip.
const RIGHT_EYE: usize = 0;
const LEFT_EYE: usize = 1;
const NOSE: usize = 2;

/// The eye nearer the camera, of a face with `landmarks`. A face turned away
/// from the camera shows its far eye foreshortened, close to the nose tip,
/// and its near eye further out; so the eye further from the nose tip is the
/// near one. Facing the camera, the two are about as far, and either will do.
pub fn nearer_eye(landmarks: &[[f32; 2]; 5], aspect: f32) -> [f32; 2] {
    let nose = landmarks[NOSE];
    let from_nose = |[x, y]: [f32; 2]| ((x - nose[0]) * aspect).hypot(y - nose[1]);
    let (right, left) = (landmarks[RIGHT_EYE], landmarks[LEFT_EYE]);
    if from_nose(left) > from_nose(right) {
        left
    } else {
        right
    }
}

/// Of faces with boxes `bboxes` (left, top, width, height), the one that is
/// most likely the photo's subject: the largest, by its area, unless a face
/// nearly as large is nearer the middle. A face in a corner counts for half
/// its area, one in the middle for all of it, so a large face at the edge
/// still wins over a small one in the middle, as a passer-by behind the
/// subject. None when there are no faces.
pub fn main_face(bboxes: &[[f32; 4]], aspect: f32) -> Option<usize> {
    let weight = |[x, y, w, h]: [f32; 4]| {
        // How far its middle is from the photo's, 1 at a corner.
        let (dx, dy) = ((x + w / 2. - 0.5) * aspect, y + h / 2. - 0.5);
        let corner = (0.5 * aspect).hypot(0.5);
        let off = (dx.hypot(dy) / corner).min(1.);
        w * aspect * h * (1. - 0.5 * off)
    };
    bboxes
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| weight(**a).total_cmp(&weight(**b)))
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Five landmarks with the eyes at `right` and `left` and the nose tip at
    /// `nose`.
    fn face(right: [f32; 2], left: [f32; 2], nose: [f32; 2]) -> [[f32; 2]; 5] {
        [right, left, nose, [0.45, 0.6], [0.55, 0.6]]
    }

    #[test]
    fn the_eye_further_from_the_nose_is_the_nearer_one() {
        // Turned to the photo's left: the nose tip sits near the left eye.
        let turned = face([0.40, 0.4], [0.56, 0.4], [0.53, 0.5]);
        assert_eq!(nearer_eye(&turned, 1.), [0.40, 0.4]);
        // Turned the other way.
        let turned = face([0.44, 0.4], [0.60, 0.4], [0.47, 0.5]);
        assert_eq!(nearer_eye(&turned, 1.), [0.60, 0.4]);
    }

    #[test]
    fn the_nearer_eye_is_measured_in_the_photos_proportions() {
        // In a frame three times as wide as it is high, a fraction across is
        // three times as long as one down: the right eye, a little across,
        // is further than the left, further down.
        let tilted = face([0.40, 0.5], [0.5, 0.65], [0.5, 0.5]);
        assert_eq!(nearer_eye(&tilted, 3.), [0.40, 0.5]);
        assert_eq!(nearer_eye(&tilted, 1.), [0.5, 0.65]);
    }

    #[test]
    fn the_main_face_is_the_largest_unless_one_as_large_is_more_central() {
        let middle = [0.45, 0.45, 0.1, 0.1];
        let corner_large = [0.0, 0.0, 0.2, 0.2];
        let corner_same = [0.0, 0.0, 0.1, 0.1];
        assert_eq!(main_face(&[], 1.), None);
        assert_eq!(main_face(&[middle], 1.), Some(0));
        // Four times the area at the edge outweighs being in the middle.
        assert_eq!(main_face(&[middle, corner_large], 1.), Some(1));
        // As large, the one in the middle is the subject.
        assert_eq!(main_face(&[corner_same, middle], 1.), Some(1));
    }
}
