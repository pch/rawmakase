//! The solve on synthetic panoramas: frames rendered from a sphere of blobs
//! through cameras of known rotation and focal length.

use super::*;
use crate::linalg::{V3, apply, rotation};
use crate::random::Rng;

/// A scene on the sphere: blobs of light on a dim ground, binned by
/// longitude and latitude in 2° cells so a pixel only looks near itself.
/// A blob: its centre, angular radius and brightness.
type Blob = (V3, f64, f64);

struct Scene {
    cells: std::collections::HashMap<(i32, i32), Vec<Blob>>,
}

const CELL: f64 = 2.;

fn cell_of(d: V3) -> (i32, i32) {
    let lon = d[0].atan2(d[2]).to_degrees();
    let lat = d[1].atan2((d[0] * d[0] + d[2] * d[2]).sqrt()).to_degrees();
    ((lon / CELL).floor() as i32, (lat / CELL).floor() as i32)
}

impl Scene {
    fn new(seed: u64, count: usize) -> Self {
        let mut rng = Rng::new(seed);
        let mut cells: std::collections::HashMap<(i32, i32), Vec<Blob>> =
            std::collections::HashMap::new();
        for _ in 0..count {
            let lon = (rng.uniform() * 200. - 100.).to_radians();
            let lat = (rng.uniform() * 80. - 40.).to_radians();
            let d = [lat.cos() * lon.sin(), lat.sin(), lat.cos() * lon.cos()];
            let radius = (0.15 + 0.6 * rng.uniform()).to_radians();
            let amplitude = 0.05 + 0.3 * rng.uniform();
            cells
                .entry(cell_of(d))
                .or_default()
                .push((d, radius, amplitude));
        }
        Self { cells }
    }

    fn light(&self, d: V3) -> f64 {
        let (cx, cy) = cell_of(d);
        let mut v = 0.02;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for (c, r, a) in self.cells.get(&(cx + dx, cy + dy)).into_iter().flatten() {
                    let cos = crate::linalg::dot(d, *c).clamp(-1., 1.);
                    let angle = cos.acos();
                    if angle < 4. * r {
                        v += a * (-angle * angle / (2. * r * r)).exp();
                    }
                }
            }
        }
        v
    }

    /// A `w` × `h` frame through rotation `r` and focal length `f`, its light
    /// times `gain`.
    fn frame(&self, r: &M3, f: f64, w: usize, h: usize, gain: f64) -> Vec<[f32; 3]> {
        let rt = crate::linalg::transpose(r);
        (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (
                    (i % w) as f64 + 0.5 - w as f64 / 2.,
                    (i / w) as f64 + 0.5 - h as f64 / 2.,
                );
                let d = crate::linalg::normalized(apply(&rt, [x / f, y / f, 1.]));
                let v = (self.light(d) * gain).min(1.) as f32;
                [v, v, v]
            })
            .collect()
    }
}

fn camera(yaw: f64, pitch: f64, roll: f64) -> M3 {
    // Turn the world, then tilt, then roll: the camera's view of the world.
    crate::linalg::mul(
        &rotation([0., 0., roll.to_radians()]),
        &crate::linalg::mul(
            &rotation([pitch.to_radians(), 0., 0.]),
            &rotation([0., yaw.to_radians(), 0.]),
        ),
    )
}

fn input(scene: &Scene, name: &str, r: &M3, f: f64, gain: f64, ev: f64) -> Input {
    let (w, h) = (480, 320);
    let pixels = scene.frame(r, f, w, h, gain);
    let clipped: Vec<bool> = pixels.iter().map(|p| p[1] >= 1.).collect();
    let proxy = Proxy::new(w, h, &pixels, &clipped, 0, [w as u32, h as u32]);
    let log = proxy.log();
    let features = sift::detect(&log, proxy.width, proxy.height, FEATURES);
    let sharpness = sharpness(&log, &proxy);
    Input {
        name: name.into(),
        proxy,
        features,
        ev,
        sharpness,
        focal_mm: 0.,
        focal_35mm: 0.,
        focal_px: None,
    }
}

fn no_progress(_: Stage) {}

#[test]
fn a_row_with_a_burst_and_a_bracket() {
    let scene = Scene::new(42, 6000);
    let f = 420.;
    let yaws = [-30., -10., 10., 30.];
    let mut inputs = Vec::new();
    for (i, yaw) in yaws.iter().enumerate() {
        let r = camera(*yaw, 3., 0.);
        inputs.push(input(&scene, &format!("{i}"), &r, f, 1., 0.));
        if i == 1 {
            // A burst: the same place, a hair turned.
            let r2 = camera(yaw + 0.02, 3., 0.);
            inputs.push(input(&scene, "1-burst", &r2, f, 1., 0.));
            // A bracket: the same place, a stop brighter.
            inputs.push(input(&scene, "1-bright", &r, f, 2., 1.));
        }
    }
    let solution = solve_inputs(inputs, None, &no_progress, Cancel::NEVER).unwrap();
    assert_eq!(solution.positions.len(), 4, "{solution:#?}");
    let place = |name: &str| {
        solution
            .shots
            .iter()
            .find(|s| s.name == name)
            .unwrap()
            .position
            .unwrap()
    };
    assert_eq!(place("1"), place("1-burst"));
    assert_eq!(place("1"), place("1-bright"));
    let kept_of_place: Vec<&Shot> = solution
        .shots
        .iter()
        .filter(|s| s.position == Some(place("1")) && s.kept)
        .collect();
    assert_eq!(
        kept_of_place.len(),
        2,
        "one per exposure: {kept_of_place:#?}"
    );
    assert!((solution.focal - f).abs() < 0.01 * f, "{}", solution.focal);
    assert!(solution.rms < 1., "{}", solution.rms);
    let mut yaws_found: Vec<f64> = solution.positions.iter().map(|p| p.yaw).collect();
    yaws_found.sort_by(f64::total_cmp);
    for w in yaws_found.windows(2) {
        assert!((w[1] - w[0] - 20.).abs() < 0.15, "{yaws_found:?}");
    }
    // Straightened: no roll, and the 3° the row was aimed up or down kept
    // for every position.
    for p in &solution.positions {
        assert!(p.roll.abs() < 0.2, "{p:?}");
        assert!((p.pitch.abs() - 3.).abs() < 0.6, "{p:?}");
        assert!((p.pitch - solution.positions[0].pitch).abs() < 0.2, "{p:?}");
    }
    // The gains undo the exposures the references were taken at: the bright
    // frame's light was doubled.
    let exposed: Vec<f64> = solution
        .positions
        .iter()
        .map(|p| p.gain * solution.shots[p.reference].ev.exp2())
        .collect();
    for e in &exposed {
        assert!((e / exposed[0] - 1.).abs() < 0.05, "{exposed:?}");
    }
    // 60° of turns plus a frame's 2·atan(240/420) ≈ 59.5°.
    let wide = solution.extent[0][1] - solution.extent[0][0];
    assert!((wide - 119.5).abs() < 1.5, "{wide}");
}

#[test]
fn a_photo_that_overlaps_nothing_is_named() {
    let scene = Scene::new(7, 6000);
    let f = 420.;
    let inputs = vec![
        input(&scene, "a", &camera(-10., 0., 0.), f, 1., 0.),
        input(&scene, "b", &camera(10., 0., 0.), f, 1., 0.),
        input(&scene, "away", &camera(90., 0., 0.), f, 1., 0.),
    ];
    let error = solve_inputs(inputs, None, &no_progress, Cancel::NEVER).unwrap_err();
    assert_eq!(error, Error::NoOverlap(vec!["away".into()]));
}
