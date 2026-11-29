use super::*;

#[test]
fn both_projections_round_trip_directions() {
    let direction = unit([0.35, -0.4, 0.6]);
    for projection in [Projection::Cylindrical, Projection::Spherical] {
        let recovered = unit(projection.direction(projection.project(direction)));
        assert!(dot(recovered, direction) > 1. - 1e-6);
    }
    let direction = [0., 1., 1.];
    assert_eq!(Projection::Cylindrical.project(direction), [0., 1.]);
    assert_eq!(
        Projection::Spherical.project(direction),
        [0., std::f32::consts::FRAC_PI_4]
    );
}

fn rotation(yaw: f32, pitch: f32, roll: f32) -> Rotation {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let (sr, cr) = roll.sin_cos();
    Rotation([[cy, 0., sy], [0., 1., 0.], [-sy, 0., cy]])
        .compose(Rotation([[1., 0., 0.], [0., cp, -sp], [0., sp, cp]]))
        .compose(Rotation([[cr, -sr, 0.], [sr, cr, 0.], [0., 0., 1.]]))
}

fn photographed(camera: Camera, pose: Rotation, seed: u32, gain: f32) -> Vec<f32> {
    let mut state = seed;
    let mut next = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        ((state >> 16) as f32) / 65536.
    };
    let points: Vec<_> = (0..250)
        .map(|_| {
            (
                next() * 2.5 - 1.25,
                next() - 0.5,
                next() * 0.02 + 0.006,
                next(),
            )
        })
        .collect();
    let [w, h] = camera.size;
    (0..w * h)
        .map(|i| {
            let ray = pose.apply(camera.ray([(i % w) as f32, (i / w) as f32]));
            let [x, y] = Projection::Cylindrical.project(ray);
            gain * points.iter().fold(0.1, |v, &(px, py, r, intensity)| {
                let distance = (x - px).powi(2) + (y - py).powi(2);
                if distance < 9. * r * r {
                    v + intensity * (-distance / (2. * r * r)).exp()
                } else {
                    v
                }
            })
        })
        .collect()
}

#[test]
fn aligns_a_row_with_handheld_tilt_roll_and_different_brightness() {
    let camera = Camera::new([400, 280], 310.).unwrap();
    let known = [
        rotation(-0.50, -0.020, 0.028),
        Rotation::IDENTITY,
        rotation(0.53, 0.026, -0.021),
    ];
    let images = known
        .iter()
        .enumerate()
        .map(|(i, &pose)| photographed(camera, pose, 17, 0.8 + i as f32 * 0.25))
        .collect::<Vec<_>>();
    let proxies = images
        .iter()
        .map(|p| Proxy::new(camera, p).unwrap())
        .collect::<Vec<_>>();
    let poses = align_row(&proxies, Cancel::NEVER).unwrap();
    for (expected, actual) in known.into_iter().zip(poses) {
        for point in [[50., 60.], [200., 140.], [340., 210.]] {
            let expected = expected.apply(camera.ray(point));
            let [x, y] = actual.pixel(camera, expected).unwrap();
            assert!(
                (x - point[0]).hypot(y - point[1]) < 1.5,
                "{point:?} → {x}, {y}"
            );
        }
    }
}

#[test]
fn refuses_unrelated_or_featureless_inputs_and_honours_cancellation() {
    let camera = Camera::new([260, 200], 210.).unwrap();
    let a = photographed(camera, Rotation::IDENTITY, 14, 1.);
    let b = photographed(camera, Rotation::IDENTITY, 265, 1.);
    let blank = vec![0.; a.len()];
    let reference = || Proxy::new(camera, &a).unwrap();
    for other in [&b, &blank] {
        let proxies = [reference(), Proxy::new(camera, other).unwrap()];
        assert!(matches!(
            align_row(&proxies, Cancel::NEVER),
            Err(AlignError::NoOverlap(0))
        ));
    }
    let flag = std::sync::atomic::AtomicBool::new(true);
    assert!(matches!(
        align_row(&[reference(), reference()], Cancel::new(&flag)),
        Err(AlignError::Cancelled(_))
    ));
}

#[test]
fn incompatible_rotations_with_equal_support_are_refused() {
    let matches: Vec<_> = [(12f32, -0.25), (28., 0.25)]
        .into_iter()
        .flat_map(|(turn, y)| {
            let r = rotation(turn.to_radians(), 0., 0.);
            (0..8).map(move |i| {
                let ray = unit([-0.30 + 0.08 * i as f32, y, 1.]);
                (r.apply(ray), ray)
            })
        })
        .collect();
    assert!(align::fit(&matches, 400., Cancel::NEVER).unwrap().is_none());
}
