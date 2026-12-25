use super::*;

/// The camera of the tests: what it records of XYZ D50, white recorded as [1, 1, 1].
const CAMERA: [[f64; 3]; 3] = [
    [1.25, -0.18, -0.03],
    [-0.35, 1.25, 0.11],
    [0.02, 0.05, 1.13],
];
/// The light's color on the chart, in camera RGB.
const LIGHT: [f64; 3] = [1.3, 1., 0.6];

fn recorded(lab: [f64; 3], exposure: f64) -> Rgb {
    let xyz = to_xyz(lab);
    let white: [f64; 3] = CAMERA.map(|r| (0..3).map(|i| r[i] * solve::D50[i]).sum());
    std::array::from_fn(|c| {
        let v: f64 = (0..3).map(|i| CAMERA[c][i] * xyz[i]).sum();
        (v / white[c] * LIGHT[c] * exposure) as f32
    })
}

/// A photo of a chart on grey felt, `turned` in degrees, tilted, in uneven light.
/// `patches` below 24 leaves the others black.
fn photo(turned: f64, exposure: f64, patches: usize) -> (Vec<Rgb>, usize, usize) {
    let (w, h) = (900usize, 700usize);
    let (sin, cos) = turned.to_radians().sin_cos();
    let pixels = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f64 - 450., (i / w) as f64 - 350.);
            // Felt: a pattern, so it is no flat area.
            let felt = 45. + 12. * ((x * 1.3).sin() * (y * 1.7).cos());
            let depth = 1. + x * 2e-4;
            let (x, y) = (x / depth, y / depth);
            let light = exposure * (1. + 3e-4 * x);
            let (u, v) = (
                (cos * x + sin * y) / 60. + 2.5,
                (cos * y - sin * x) / 60. + 1.5,
            );
            if !(-0.9..5.9).contains(&u) || !(-0.9..3.9).contains(&v) {
                return recorded([felt, 0., 0.], light);
            }
            let (c, r) = (u.round(), v.round());
            let patch = r.clamp(0., 3.) as usize * COLUMNS + c.clamp(0., 5.) as usize;
            let inside = (u - c).abs() < 0.4
                && (v - r).abs() < 0.4
                && (0. ..=5.).contains(&c)
                && (0. ..=3.).contains(&r)
                && patch < patches;
            recorded(if inside { CHART[patch] } else { [12., 0., 0.] }, light)
        })
        .collect();
    (pixels, w, h)
}

/// Whichever way the chart lies, its patches are found in their own order.
#[test]
fn a_chart_is_found_turned_and_tilted() {
    for turned in [0., 12., 45., 90., 180., 263.] {
        let (pixels, w, h) = photo(turned, 0.5, PATCHES);
        let place = detect::chart(&pixels, w, h, Cancel::NEVER)
            .unwrap_or_else(|| panic!("not found at {turned}°"));
        let (sin, cos) = f64::to_radians(turned).sin_cos();
        for patch in 0..PATCHES {
            let (x, y) = (
                ((patch % COLUMNS) as f64 - 2.5) * 60.,
                ((patch / COLUMNS) as f64 - 1.5) * 60.,
            );
            let (x, y) = (cos * x - sin * y, sin * x + cos * y);
            let depth = 1. / (1. - x * 2e-4);
            let quad = place.quad(patch);
            let middle: [f64; 2] =
                std::array::from_fn(|i| quad.iter().map(|q| q[i]).sum::<f64>() / 4.);
            let off = (middle[0] - 450. - x * depth).hypot(middle[1] - 350. - y * depth);
            assert!(off < 6., "patch {patch} is {off} pixels off at {turned}°");
        }
    }
}

/// No chart, or one with its greys hidden, is not taken for one.
#[test]
fn a_photo_without_a_whole_chart_has_none() {
    for patches in [0, 18] {
        let (pixels, w, h) = photo(0., 0.5, patches);
        assert!(detect::chart(&pixels, w, h, Cancel::NEVER).is_none());
    }
}

/// The white balance and matrix undo the light and the camera, in uneven light too.
#[test]
fn the_camera_and_the_light_are_recovered() {
    let (pixels, w, h) = photo(12., 0.5, PATCHES);
    let samples = detect::chart(&pixels, w, h, Cancel::NEVER)
        .unwrap()
        .samples(&pixels, w, h)
        .unwrap();
    let found = fit(&samples, &[false; PATCHES]).unwrap();
    for c in 0..3 {
        // The chart's greys are themselves a little off neutral.
        let expected = LIGHT[1] / LIGHT[c];
        assert!((f64::from(found.gains[c]) / expected - 1.).abs() < 0.02);
    }
    let forward = found.forward.map(|r| r.map(f64::from));
    let colors: Vec<[f64; 3]> = samples
        .iter()
        .map(|s| {
            let c = middle(s);
            std::array::from_fn(|i| c[i] * f64::from(found.gains[i]))
        })
        .collect();
    let error = mean_error(&forward, &colors);
    assert!(error < 1.5, "mean error {error}");
}

fn flat(exposure: f64) -> Vec<Vec<Rgb>> {
    CHART
        .iter()
        .map(|lab| vec![recorded(*lab, exposure); 25])
        .collect()
}

/// A clipped patch is left out, whatever it reads; clipped greys refuse the chart.
#[test]
fn clipped_patches_are_not_measured() {
    let mut samples = flat(0.5);
    let mut clipped = [false; PATCHES];
    clipped[14] = true;
    let without = fit(&samples, &clipped).unwrap().forward;
    // Red as it reads with its red channel cut short.
    samples[14].iter_mut().for_each(|p| p[0] *= 0.5);
    assert_eq!(fit(&samples, &clipped).unwrap().forward, without);
    assert_ne!(fit(&samples, &[false; PATCHES]).unwrap().forward, without);
    clipped[20] = true;
    assert!(fit(&samples, &clipped).is_err());
}

/// One grey patch covered by something colored refuses the chart rather than tint
/// the photo.
#[test]
fn greys_that_disagree_give_no_white_balance() {
    let mut samples = flat(0.5);
    samples[19].iter_mut().for_each(|p| p[2] *= 0.4);
    let refused = fit(&samples, &[false; PATCHES]).err().unwrap();
    assert!(refused.to_string().contains("grey patches"), "{refused}");
}

/// A wall of equal tiles fits a lattice wherever it is laid: it is no chart, and is
/// told so without comparing every tile with every other each time.
#[test]
fn a_wall_of_tiles_is_no_chart() {
    let (w, h) = (1600usize, 1066usize);
    let pixels: Vec<Rgb> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let grout = x % 53 < 12 || y % 53 < 12;
            let shade = 40. + ((x / 53 * 7 + y / 53 * 13) % 40) as f64;
            recorded(
                if grout {
                    [10., 0., 0.]
                } else {
                    [shade, 0., 0.]
                },
                0.5,
            )
        })
        .collect();
    let start = std::time::Instant::now();
    assert!(detect::chart(&pixels, w, h, Cancel::NEVER).is_none());
    println!("{:.1?}", start.elapsed());
}

/// A real chart photo end to end: `RAWMAKASE_CHART=<raw>[,<raw>…]`.
#[test]
#[ignore = "needs photos of a ColorChecker"]
fn chart_photos_are_measured() {
    let files = std::env::var("RAWMAKASE_CHART").unwrap();
    for file in files.split(',').map(Path::new) {
        let lenses = crate::photo::LensProfiles::none();
        let m = crate::photo::open(file, &lenses).unwrap().metadata;
        let start = std::time::Instant::now();
        let found = measure(
            file,
            &lenses,
            &Recipe::with_profiles(&m, &[]),
            tempfile::tempdir().unwrap(),
            Cancel::NEVER,
        )
        .unwrap();
        println!(
            "{}: {} {:.2} -> {:.2}, gains {:?}, {:.1?}",
            file.display(),
            found.profile.name,
            found.error_before,
            found.error_after,
            found.gains,
            start.elapsed()
        );
        assert!(found.error_after < found.error_before);
    }
}
