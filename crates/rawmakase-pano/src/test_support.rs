//! A solved panorama made without photos, for tests of what shows and
//! stitches one (the app's window). Only `test-support` builds it.

use crate::linalg::rotation;
use crate::{Position, Shot, Solution, lay_out, solve};

/// A row of `names.len()` photos, one place each, 20° apart at a focal
/// length of 1000 pixels, each 1200 × 800 pixels, every second one two
/// exposures of a bracket when `brackets`.
pub fn row(names: &[&str], brackets: bool) -> Solution {
    let f = 1000.;
    let mut shots = Vec::new();
    let mut positions: Vec<Position> = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let joins = brackets && i % 2 == 1 && !positions.is_empty();
        if joins {
            let p = positions.len() - 1;
            positions[p].shots.push(i);
        } else {
            positions.push(Position {
                shots: vec![i],
                reference: i,
                yaw: 0.,
                pitch: 0.,
                roll: 0.,
                gain: 1.,
            });
        }
        shots.push(Shot {
            name: (*name).to_owned(),
            ev: if joins { 1. } else { 0. },
            position: Some(positions.len() - 1),
            kept: true,
            features: 1000,
        });
    }
    let rotations: Vec<_> = (0..positions.len())
        .map(|p| {
            let yaw = (p as f64 - (positions.len() - 1) as f64 / 2.) * 20f64.to_radians();
            positions[p].yaw = yaw.to_degrees();
            rotation([0., yaw, 0.])
        })
        .collect();
    let sizes = vec![[1200, 800]; positions.len()];
    let layout = lay_out(None, &rotations, f, &sizes).expect("a row lays out");
    Solution {
        // A bracket's second exposure, a stop brighter, as measured.
        exposures: positions
            .iter()
            .map(|p| (p.shots.len() > 1).then(|| p.shots.iter().map(|&s| shots[s].ev).collect()))
            .collect(),
        within: positions
            .iter()
            .map(|p| {
                p.shots
                    .iter()
                    .map(|_| Some(crate::linalg::IDENTITY))
                    .collect()
            })
            .collect(),
        shots,
        positions,
        focal: f,
        focal_from_exif: true,
        distortion: [0., 0.],
        rms: 0.5,
        median: 0.4,
        worst: None,
        projection: layout.projection,
        extent: layout.extent,
        canvas: layout.canvas,
        rotations,
        lens: solve::Lens {
            focal: f,
            k: [0., 0.],
            radius: 721.,
        },
        origin: layout.origin,
        sizes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_has_its_brackets_and_lays_out() {
        let s = row(&["a", "b", "c", "d"], true);
        assert_eq!(s.positions.len(), 2);
        assert_eq!(s.positions[0].shots, vec![0, 1]);
        assert!(s.crop_estimate().is_some());
        assert!(s.reprojected(Some(crate::Projection::Perspective)).is_ok());
    }
}
