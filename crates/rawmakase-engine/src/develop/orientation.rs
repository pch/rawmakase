//! [`model::orientation`](crate::model::orientation)'s Rotate and Flip checked
//! against [`Geometry`]: after each, the crop frames the same part of the photo as
//! the engine renders it.
use crate::model::orientation::{Mirror, QuarterTurn, mirror, turn};
use crate::model::recipe::Recipe;
use crate::{camera_data::CameraImage, develop::Geometry};

fn photo() -> CameraImage {
    CameraImage {
        width: 300,
        height: 200,
        pixels: vec![[0.2; 3]; 300 * 200].into(),
        metadata: crate::camera_data::Metadata {
            width: 300,
            height: 200,
            wb: [1.; 3],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
        recovered: Default::default(),
    }
}

/// Where each corner of the crop and its centre come from in the photo as decoded,
/// in no particular order.
fn framed(r: &Recipe) -> Vec<[f32; 2]> {
    let g = Geometry::new(&photo(), r, 0);
    let mut points: Vec<[f32; 2]> = [[0., 0.], [1., 0.], [1., 1.], [0., 1.], [0.5, 0.5]]
        .iter()
        .map(|&[u, v]| g.source(u, v))
        .collect();
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    points
}

fn assert_same(a: &[[f32; 2]], b: &[[f32; 2]], what: &str) {
    for (p, q) in a.iter().zip(b) {
        assert!(
            (p[0] - q[0]).abs() < 0.05 && (p[1] - q[1]).abs() < 0.05,
            "{what}: {a:?} != {b:?}"
        );
    }
}

fn cropped() -> Vec<Recipe> {
    let mut out = Vec::new();
    for rotation in 0..4 {
        for (flip_x, flip_y) in [(false, false), (true, false), (false, true), (true, true)] {
            out.push(Recipe {
                crop: [0.1, 0.2, 0.55, 0.9],
                straighten: 7.,
                rotation,
                flip_x,
                flip_y,
                ..Default::default()
            });
        }
    }
    out
}

#[test]
fn turning_keeps_the_crop_on_the_same_part_of_the_photo() {
    for r in cropped() {
        for t in [QuarterTurn::Left, QuarterTurn::Right] {
            let mut turned = r.clone();
            turn(&mut turned, t);
            let what = format!("{t:?} from {r:?}");
            assert_same(&framed(&turned), &framed(&r), &what);
            assert_eq!(turned.straighten, r.straighten, "{what}");
        }
    }
}

#[test]
fn rotate_right_turns_the_shown_photo_clockwise() {
    for r in cropped() {
        let mut turned = r.clone();
        turn(&mut turned, QuarterTurn::Right);
        let (before, after) = (
            Geometry::new(&photo(), &r, 0),
            Geometry::new(&photo(), &turned, 0),
        );
        // The crop's top-left corner moves to its top-right.
        let (a, b) = (before.source(0., 0.), after.source(1., 0.));
        assert!(
            (a[0] - b[0]).abs() < 0.05 && (a[1] - b[1]).abs() < 0.05,
            "{r:?}: {a:?} {b:?}"
        );
    }
}

#[test]
fn mirroring_keeps_the_crop_on_the_same_part_of_the_photo() {
    for r in cropped() {
        for m in [Mirror::Horizontal, Mirror::Vertical] {
            let mut mirrored = r.clone();
            mirror(&mut mirrored, m);
            let what = format!("{m:?} from {r:?}");
            assert_same(&framed(&mirrored), &framed(&r), &what);
            // Mirrored on screen: the crop's top-left corner is now its top-right
            // (horizontal) or bottom-left (vertical).
            let (before, after) = (
                Geometry::new(&photo(), &r, 0),
                Geometry::new(&photo(), &mirrored, 0),
            );
            let corner = match m {
                Mirror::Horizontal => [1., 0.],
                Mirror::Vertical => [0., 1.],
            };
            let (a, b) = (before.source(0., 0.), after.source(corner[0], corner[1]));
            assert!(
                (a[0] - b[0]).abs() < 0.05 && (a[1] - b[1]).abs() < 0.05,
                "{what}: {a:?} {b:?}"
            );
        }
    }
}
