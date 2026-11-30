//! The solve on synthetic panoramas: frames rendered from a sphere of blobs
//! through cameras of known rotation and focal length.

use super::*;
use crate::linalg::{V3, apply, normalized, rotation};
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

    /// The scene with one more blob: something only some frames saw.
    fn with(&self, d: V3, radius: f64, amplitude: f64) -> Self {
        let mut cells = self.cells.clone();
        cells
            .entry(cell_of(d))
            .or_default()
            .push((d, radius, amplitude));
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
    let solution = solve_inputs(inputs, None, false, &no_progress, Cancel::NEVER).unwrap();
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

/// A window's preview of the solve: each place's outline on the canvas,
/// a crop the outlines cover, and the same cameras in another projection.
#[test]
fn the_preview_outlines_the_frames_and_crops_within_them() {
    let scene = Scene::new(42, 6000);
    let f = 420.;
    let inputs: Vec<Input> = [-30., -10., 10., 30.]
        .iter()
        .enumerate()
        .map(|(i, yaw)| input(&scene, &format!("{i}"), &camera(*yaw, 3., 0.), f, 1., 0.))
        .collect();
    let solution = solve_inputs(inputs, None, false, &no_progress, Cancel::NEVER).unwrap();
    let outlines = solution.outlines();
    assert_eq!(outlines.len(), solution.positions.len());
    let [w, h] = solution.canvas.map(|v| v as f64);
    for o in &outlines {
        assert_eq!(o.len(), 64);
        for p in o {
            assert!(
                (-1. ..=w + 1.).contains(&p[0]) && (-1. ..=h + 1.).contains(&p[1]),
                "{p:?} outside {w} × {h}"
            );
        }
    }
    // Frames turned about one axis leave the canvas's corners uncovered.
    let [l, t, r, b] = solution.crop_estimate().unwrap();
    assert!(0. <= l && l < r && r <= 1. && 0. <= t && t < b && b <= 1.);
    assert!((r - l) * (b - t) < 0.99, "{:?}", [l, t, r, b]);
    // Its corners are inside a frame.
    for (x, y) in [(l, t), (r, t), (l, b), (r, b)] {
        let p = [
            (f64::from(x) * w).clamp(1., w - 1.),
            (f64::from(y) * h).clamp(1., h - 1.),
        ];
        assert!(
            outlines.iter().any(|o| crate::preview::tests::covers(o, p)),
            "{p:?}"
        );
    }
    // Only the canvas changes with the projection, and Auto chooses again.
    let other = if solution.projection == Projection::Spherical {
        Projection::Cylindrical
    } else {
        Projection::Spherical
    };
    let moved = solution.reprojected(Some(other)).unwrap();
    assert_eq!(moved.projection, other);
    assert_eq!(moved.positions, solution.positions);
    assert_ne!(moved.canvas, solution.canvas);
    assert_eq!(moved.reprojected(None).unwrap(), solution);
}

#[test]
fn a_photo_given_twice_is_refused_before_decoding() {
    let a = PathBuf::from("no-such-folder/IMG_1.CR3");
    let b = PathBuf::from("no-such-folder/IMG_2.CR3");
    let error = solve(
        &[a.clone(), b, a],
        &Options {
            demosaic: Demosaic::Rawmakase,
            projection: None,
            hdr: false,
        },
        &no_progress,
        Cancel::NEVER,
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "IMG_1.CR3 is given twice");
}

#[test]
fn photos_of_another_lens_or_focal_length_are_refused() {
    let first = Camera {
        make: "Canon".into(),
        model: "EOS R5".into(),
        size: [8192, 5464],
        lens: "RF24-105mm F4 L IS USM".into(),
        focal_mm: 40.,
    };
    let like = |change: &dyn Fn(&mut Camera)| {
        let mut c = Camera {
            make: first.make.clone(),
            model: first.model.clone(),
            lens: first.lens.clone(),
            ..first
        };
        change(&mut c);
        first.unlike(&c)
    };
    assert_eq!(like(&|_| {}), None);
    assert_eq!(like(&|c| c.size = [5464, 8192]), None, "portrait");
    assert_eq!(like(&|c| c.focal_mm = 40.4), None, "EXIF rounding");
    assert_eq!(like(&|c| c.lens.clear()), None, "lens unknown");
    assert_eq!(like(&|c| c.focal_mm = 0.), None, "focal length unknown");
    assert_eq!(
        like(&|c| c.lens = "RF50mm F1.8 STM".into()),
        Some("was taken with another lens")
    );
    assert_eq!(
        like(&|c| c.focal_mm = 50.),
        Some("was taken at another focal length")
    );
    assert_eq!(
        like(&|c| c.model = "EOS R6".into()),
        Some("is from another camera")
    );
}

/// A place whose overlap can't be measured (a night sky, all below
/// [`DARK`]) takes its gain from its EXIF exposure, not the fixed place's.
#[test]
fn an_unmeasured_place_keeps_its_exif_exposure() {
    let scene = Scene::new(7, 600);
    let f = 420.;
    let inputs = vec![
        input(&scene, "0", &camera(-10., 0., 0.), f, 1., 0.),
        input(&scene, "1", &camera(10., 0., 0.), f, 2., 1.),
        input(&scene, "2", &camera(30., 0., 0.), f, 2., 1.),
    ];
    let unmeasured = |a, b| solve::Link {
        a,
        b,
        h: crate::linalg::IDENTITY,
        matches: Vec::new(),
    };
    let g = gains(
        &inputs,
        &[0, 1, 2],
        &[unmeasured(0, 1), unmeasured(1, 2)],
        0,
    );
    // Places 1 and 2 were exposed a stop more than place 0: half its gain.
    assert!((g[1] / g[0] - 0.5).abs() < 1e-3, "{g:?}");
    assert!((g[2] / g[0] - 0.5).abs() < 1e-3, "{g:?}");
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
    let error = solve_inputs(inputs, None, false, &no_progress, Cancel::NEVER).unwrap_err();
    assert_eq!(error, Error::NoOverlap(vec!["away".into()]));
}

#[test]
fn the_stitch_shows_the_scene_where_the_frames_saw_it() {
    use crate::render::{Camera, Canvas, InMemory, band};
    let scene = Scene::new(3, 6000);
    let f = 420.;
    let (w, h) = (480usize, 320usize);
    let truth: Vec<M3> = [-12., 8., 28.].iter().map(|y| camera(*y, 2., 0.)).collect();
    let frames: Vec<InMemory> = truth
        .iter()
        .map(|r| InMemory {
            width: w as u32,
            height: h as u32,
            pixels: scene.frame(r, f, w, h, 1.),
        })
        .collect();
    let inputs = truth
        .iter()
        .enumerate()
        .map(|(i, r)| input(&scene, &format!("{i}"), r, f, 1., 0.))
        .collect();
    let solution = solve_inputs(inputs, None, false, &no_progress, Cancel::NEVER).unwrap();
    assert_eq!(solution.positions.len(), 3);
    let cameras: Vec<Camera<'_>> = solution
        .positions
        .iter()
        .zip(&solution.rotations)
        .map(|(p, r)| Camera {
            source: &frames[p.reference],
            turns: 0,
            rotation: *r,
            gain: p.gain as f32,
        })
        .collect();
    let canvas = Canvas {
        projection: solution.projection,
        size: [solution.canvas[0] as u32, solution.canvas[1] as u32],
        origin: solution.origin,
        lens: solution.lens,
    };
    let shares = crate::seams::shares(&canvas, &cameras, Cancel::NEVER);
    let mut checked = 0;
    let mut covered = 0usize;
    for y0 in (0..canvas.size[1]).step_by(64) {
        let rows = 64.min(canvas.size[1] - y0);
        let (pixels, coverage) = band(&canvas, &cameras, &shares, y0, rows, Cancel::NEVER).unwrap();
        covered += coverage.iter().filter(|c| **c == 255).count();
        for dy in (0..rows).step_by(7) {
            for x in (0..canvas.size[0]).step_by(11) {
                let i = (dy * canvas.size[0] + x) as usize;
                if coverage[i] != 255 {
                    continue;
                }
                let p = [
                    canvas.origin[0] + f64::from(x) + 0.5,
                    canvas.origin[1] + f64::from(y0 + dy) + 0.5,
                ];
                let d = crate::render::inverse(canvas.projection, p, canvas.lens.focal).unwrap();
                // Where the camera that weighs most sees it, and what the
                // scene shows there.
                let (k, u) = cameras
                    .iter()
                    .enumerate()
                    .filter_map(|(k, c)| {
                        let [x, y, z] = apply(&c.rotation, d);
                        (z > 0.).then(|| {
                            let u = canvas
                                .lens
                                .distort([canvas.lens.focal * x / z, canvas.lens.focal * y / z]);
                            (k, u)
                        })
                    })
                    .filter(|(_, u)| {
                        u[0].abs() < w as f64 / 2. - 20. && u[1].abs() < h as f64 / 2. - 20.
                    })
                    .min_by(|a, b| {
                        (a.1[0].abs() / w as f64)
                            .max(a.1[1].abs() / h as f64)
                            .total_cmp(&(b.1[0].abs() / w as f64).max(b.1[1].abs() / h as f64))
                    })
                    .unwrap_or((usize::MAX, [0.; 2]));
                if k == usize::MAX {
                    continue;
                }
                let reference = solution.positions[k].reference;
                let true_d = normalized(apply(
                    &crate::linalg::transpose(&truth[reference]),
                    [u[0] / f, u[1] / f, 1.],
                ));
                let expected = scene.light(true_d).min(1.) as f32 * cameras[k].gain;
                let got = pixels[i][1];
                assert!(
                    (got - expected).abs() < 0.02 + 0.05 * expected,
                    "at ({x}, {}): {got} for {expected}",
                    y0 + dy
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 500, "{checked}");
    // Three frames of 480 × 320 overlapping by about half: far more than one
    // frame, less than three.
    let one = (w * h) as f64;
    assert!(
        covered as f64 > 1.8 * one && (covered as f64) < 2.6 * one,
        "{covered}"
    );
}

#[test]
fn the_gpu_renders_as_the_cpu_does() {
    use crate::render::{Camera, Canvas, InMemory, band_cpu, regions};
    let gpu = match crate::gpu::Gpu::new(&Default::default()) {
        Ok(gpu) => gpu,
        Err(e) => {
            eprintln!("No GPU, so the GPU's stitch isn't checked: {e}");
            return;
        }
    };
    let scene = Scene::new(5, 6000);
    let f = 420.;
    let (w, h) = (480usize, 320usize);
    // Turned frames too, so the orientation is checked.
    let truth: Vec<M3> = [-12., 8., 28.].iter().map(|y| camera(*y, 2., 0.)).collect();
    let frames: Vec<InMemory> = truth
        .iter()
        .map(|r| InMemory {
            width: w as u32,
            height: h as u32,
            pixels: scene.frame(r, f, w, h, 1.),
        })
        .collect();
    let inputs = truth
        .iter()
        .enumerate()
        .map(|(i, r)| input(&scene, &format!("{i}"), r, f, 1., 0.))
        .collect();
    let solution = solve_inputs(inputs, None, false, &no_progress, Cancel::NEVER).unwrap();
    // The same frames stored turned a quarter turn the other way, as a
    // portrait RAW is, with the cameras told to turn them back.
    let stored: Vec<InMemory> = frames
        .iter()
        .map(|f| {
            let (fw, fh) = (f.width as usize, f.height as usize);
            let mut pixels = Vec::with_capacity(fw * fh);
            for y in 0..fw {
                for x in 0..fh {
                    pixels.push(f.pixels[x * fw + (fw - 1 - y)]);
                }
            }
            InMemory {
                width: fh as u32,
                height: fw as u32,
                pixels,
            }
        })
        .collect();
    for (sources, turns) in [(&frames, 0u8), (&stored, 1u8)] {
        let cameras: Vec<Camera<'_>> = solution
            .positions
            .iter()
            .zip(&solution.rotations)
            .map(|(p, r)| Camera {
                source: &sources[p.reference],
                turns,
                rotation: *r,
                gain: p.gain as f32,
            })
            .collect();
        let canvas = Canvas {
            projection: solution.projection,
            size: [solution.canvas[0] as u32, solution.canvas[1] as u32],
            origin: solution.origin,
            lens: solution.lens,
        };
        let (y0, rows) = (canvas.size[1] / 3, 96);
        let shares = crate::seams::shares(&canvas, &cameras, Cancel::NEVER);
        let regions = regions(&canvas, &cameras, y0, rows).unwrap();
        let (cpu, cpu_coverage) = band_cpu(
            &canvas,
            &cameras,
            &shares,
            &regions,
            y0,
            rows,
            Cancel::NEVER,
        );
        let (gpu_pixels, gpu_coverage) = gpu
            .band(
                &canvas,
                &cameras,
                &shares,
                &regions,
                y0,
                rows,
                Cancel::NEVER,
            )
            .unwrap();
        let differ = cpu_coverage
            .iter()
            .zip(&gpu_coverage)
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            differ * 1000 <= cpu.len(),
            "{differ} of {} pixels' coverage differs",
            cpu.len()
        );
        let mut worst = 0f32;
        for ((c, g), (cc, gc)) in cpu
            .iter()
            .zip(&gpu_pixels)
            .zip(cpu_coverage.iter().zip(&gpu_coverage))
        {
            if *cc == 255 && *gc == 255 {
                for k in 0..3 {
                    worst = worst.max((c[k] - g[k]).abs() / (1. + c[k]));
                }
            }
        }
        assert!(worst < 2e-3, "turns {turns}: worst difference {worst}");
        assert!(cpu_coverage.iter().filter(|c| **c == 255).count() > cpu.len() / 2);
    }
}

#[test]
fn what_one_frame_alone_saw_is_not_ghosted() {
    use crate::render::{Camera, Canvas, InMemory, band};
    let scene = Scene::new(9, 6000);
    let f = 420.;
    let (w, h) = (480usize, 320usize);
    let truth = [camera(-10., 0., 0.), camera(10., 0., 0.)];
    // A bright thing 7° from the middle, on the side of the seam the first
    // frame keeps (`camera(-10.)` turns the world left: it looks 10° right),
    // that only the first frame saw.
    let lon = 7f64.to_radians();
    let object = [lon.sin(), 0., lon.cos()];
    let seen = scene.with(object, 0.8f64.to_radians(), 0.6);
    let frames = [
        InMemory {
            width: w as u32,
            height: h as u32,
            pixels: seen.frame(&truth[0], f, w, h, 1.),
        },
        InMemory {
            width: w as u32,
            height: h as u32,
            pixels: scene.frame(&truth[1], f, w, h, 1.),
        },
    ];
    let inputs = vec![
        input(&seen, "left", &truth[0], f, 1., 0.),
        input(&scene, "right", &truth[1], f, 1., 0.),
    ];
    let solution = solve_inputs(inputs, None, false, &no_progress, Cancel::NEVER).unwrap();
    let cameras: Vec<Camera<'_>> = solution
        .positions
        .iter()
        .zip(&solution.rotations)
        .map(|(p, r)| Camera {
            source: &frames[p.reference],
            turns: 0,
            rotation: *r,
            gain: p.gain as f32,
        })
        .collect();
    let canvas = Canvas {
        projection: solution.projection,
        size: [solution.canvas[0] as u32, solution.canvas[1] as u32],
        origin: solution.origin,
        lens: solution.lens,
    };
    let shares = crate::seams::shares(&canvas, &cameras, Cancel::NEVER);
    let (pixels, coverage) =
        band(&canvas, &cameras, &shares, 0, canvas.size[1], Cancel::NEVER).unwrap();
    // Where the left camera sees the object's centre.
    let left = solution
        .positions
        .iter()
        .position(|p| solution.shots[p.reference].name == "left")
        .unwrap();
    let true_u = {
        let [x, y, z] = apply(&truth[0], object);
        [f * x / z, f * y / z]
    };
    let (mut best, mut at) = (f64::INFINITY, 0usize);
    for y in 0..canvas.size[1] as usize {
        for x in 0..canvas.size[0] as usize {
            let p = [
                canvas.origin[0] + x as f64 + 0.5,
                canvas.origin[1] + y as f64 + 0.5,
            ];
            let d = crate::render::inverse(canvas.projection, p, canvas.lens.focal).unwrap();
            let [cx, cy, cz] = apply(&cameras[left].rotation, d);
            if cz <= 0. {
                continue;
            }
            let u = canvas
                .lens
                .distort([canvas.lens.focal * cx / cz, canvas.lens.focal * cy / cz]);
            let e = (u[0] - true_u[0]).hypot(u[1] - true_u[1]);
            if e < best {
                (best, at) = (e, y * canvas.size[0] as usize + x);
            }
        }
    }
    assert!(best < 1., "{best}");
    assert_eq!(coverage[at], 255);
    let with = seen.light(object) as f32 * cameras[left].gain;
    let without = scene.light(object) as f32 * cameras[left].gain;
    let got = pixels[at][1];
    // Feathering gave about the mean of the two.
    assert!(
        (got - with).abs() < 0.05 * with,
        "{got}: the object at {with}, without it {without}"
    );
}

#[test]
fn an_hdr_place_is_solved_with_the_frame_its_bracket_aligns_to() {
    let scene = Scene::new(42, 6000);
    let f = 420.;
    let mut inputs = Vec::new();
    for (i, yaw) in [-20., 0., 20.].iter().enumerate() {
        let r = camera(*yaw, 0., 0.);
        // The brighter frame first: the darker of two is the one Merge to
        // HDR aligns a bracket to, whatever the order they were taken in.
        inputs.push(input(&scene, &format!("{i}-bright"), &r, f, 2., 1.));
        inputs.push(input(&scene, &format!("{i}"), &r, f, 1., 0.));
    }
    let solution = solve_inputs(inputs, None, true, &no_progress, Cancel::NEVER).unwrap();
    assert_eq!(solution.positions.len(), 3);
    for p in &solution.positions {
        assert_eq!(p.shots.len(), 2);
        assert_eq!(
            solution.shots[p.reference].ev, 0.,
            "{:?}",
            solution.shots[p.reference]
        );
    }
}

/// Every HDR place's bracket merges at the step measured over all of them:
/// here the EXIF says a stop, the light is 1.8 times (0.85 stops), and one
/// place's brighter frame saw less, as a single place's measurement can be
/// off. That place still takes the others' step, so its shadows, which
/// come from its brighter frame, match its neighbours' at the seams.
#[test]
fn every_place_merges_its_bracket_at_one_measured_step() {
    let scene = Scene::new(42, 6000);
    let f = 420.;
    let mut inputs = Vec::new();
    for (i, yaw) in [-20., 0., 20.].iter().enumerate() {
        let r = camera(*yaw, 0., 0.);
        let bright = if i == 2 { 1.4 } else { 1.8 };
        let dark = input(&scene, &format!("{i}"), &r, f, 1., 0.);
        let lit = input(&scene, &format!("{i}-bright"), &r, f, bright, 1.);
        // One place's brighter photo first, so its link runs from it to
        // the reference.
        if i == 1 {
            inputs.extend([lit, dark]);
        } else {
            inputs.extend([dark, lit]);
        }
    }
    let solution = solve_inputs(inputs, None, true, &no_progress, Cancel::NEVER).unwrap();
    assert_eq!(solution.positions.len(), 3);
    for (p, exposures) in solution.positions.iter().zip(&solution.exposures) {
        let exposures = exposures.as_ref().expect("a bracket's exposures");
        for (&s, e) in p.shots.iter().zip(exposures) {
            let wanted = if solution.shots[s].ev == 0. {
                0.
            } else {
                1.8f64.log2()
            };
            assert!((e - wanted).abs() < 0.05, "{}: {e}", solution.shots[s].name);
        }
    }
    // Without HDR nothing is merged, so nothing is measured.
    let mut plain = Vec::new();
    for yaw in [-20., 0., 20.] {
        plain.push(input(
            &scene,
            &format!("{yaw}"),
            &camera(yaw, 0., 0.),
            f,
            1.,
            0.,
        ));
    }
    let solution = solve_inputs(plain, None, false, &no_progress, Cancel::NEVER).unwrap();
    assert!(solution.exposures.iter().all(Option::is_none));
}

/// One camera on a canvas wider than it sees, for the renderer alone.
fn one_camera_canvas<'a>(
    frame: &'a crate::render::InMemory,
    f: f64,
    k: [f64; 2],
    lon: f64,
    lat: f64,
) -> (crate::render::Canvas, Vec<crate::render::Camera<'a>>) {
    let (w, h) = (f64::from(frame.width), f64::from(frame.height));
    let canvas = crate::render::Canvas {
        projection: Projection::Spherical,
        size: [
            (2. * lon.to_radians() * f) as u32,
            (2. * lat.to_radians() * f) as u32,
        ],
        origin: [-lon.to_radians() * f, -lat.to_radians() * f],
        lens: crate::solve::Lens {
            focal: f,
            k,
            radius: (w * w + h * h).sqrt() / 2.,
        },
    };
    let cameras = vec![crate::render::Camera {
        source: frame,
        turns: 0,
        rotation: crate::linalg::IDENTITY,
        gain: 1.,
    }];
    (canvas, cameras)
}

fn direction_at(canvas: &crate::render::Canvas, x: u32, y: u32) -> V3 {
    let p = [
        canvas.origin[0] + f64::from(x) + 0.5,
        canvas.origin[1] + f64::from(y) + 0.5,
    ];
    crate::render::inverse(canvas.projection, p, canvas.lens.focal).unwrap()
}

/// A lens with barrel distortion bends rays back past a turning point: a
/// direction well outside the frame must not land in it again and be drawn.
#[test]
fn a_barrel_lens_doesnt_fold_back_into_the_frame() {
    let frame = crate::render::InMemory {
        width: 480,
        height: 320,
        pixels: vec![[0.5; 3]; 480 * 320],
    };
    let (canvas, cameras) = one_camera_canvas(&frame, 300., [-0.04, 0.], 100., 60.);
    let shares = crate::seams::shares(&canvas, &cameras, Cancel::NEVER);
    let (_, coverage) =
        crate::render::band(&canvas, &cameras, &shares, 0, canvas.size[1], Cancel::NEVER).unwrap();
    let mut folded = 0;
    for y in 0..canvas.size[1] {
        for x in 0..canvas.size[0] {
            let d = direction_at(&canvas, x, y);
            // The frame reaches 39° off its axis; far past it, nothing.
            if d[2].acos() > 72f64.to_radians()
                && coverage[(y * canvas.size[0] + x) as usize] == 255
            {
                folded += 1;
            }
        }
    }
    assert_eq!(folded, 0);
}

/// A wide frame on a spherical canvas is stretched at its edges: every pixel
/// clearly inside it is drawn, however far its band's grid points land apart.
#[test]
fn a_wide_frame_is_drawn_to_its_edges() {
    let frame = crate::render::InMemory {
        width: 480,
        height: 320,
        pixels: vec![[0.5; 3]; 480 * 320],
    };
    // 116° across: its corners are stretched several times on the canvas.
    let (canvas, cameras) = one_camera_canvas(&frame, 150., [0., 0.], 89., 70.);
    let shares = crate::seams::shares(&canvas, &cameras, Cancel::NEVER);
    let mut missed = 0;
    for y0 in (0..canvas.size[1]).step_by(64) {
        let rows = 64.min(canvas.size[1] - y0);
        let (_, coverage) =
            crate::render::band(&canvas, &cameras, &shares, y0, rows, Cancel::NEVER).unwrap();
        for dy in 0..rows {
            for x in 0..canvas.size[0] {
                let [cx, cy, cz] = direction_at(&canvas, x, y0 + dy);
                if cz <= 0. {
                    continue;
                }
                let u = [150. * cx / cz, 150. * cy / cz];
                // Clearly inside: three pixels from the edges.
                if u[0].abs() < 240. - 3.
                    && u[1].abs() < 160. - 3.
                    && coverage[(dy * canvas.size[0] + x) as usize] != 255
                {
                    missed += 1;
                }
            }
        }
    }
    assert_eq!(missed, 0);
}
