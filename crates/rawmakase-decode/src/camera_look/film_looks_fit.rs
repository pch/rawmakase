//! Fitting the built-in film looks (`camera_profiles::film_looks`) to a camera's own
//! renders of a lattice of camera-RGB patches: a tool, run by hand, not a test of the
//! build (docs/lightroom-profiles.md#fuji-ish-film-looks, `scripts/film-looks`).
//!
//! `scripts/film-looks/prepare_fit.py` writes the work folder this reads: the lattice's
//! white-balanced camera RGB (`camera_rgb.f32`), the camera's render of it per film
//! simulation (`<sim>.f32`, sRGB-encoded), its white balance (`wb.f32`) and the looks to
//! fit (`sims.txt`: name and `mono`, `colour` or `grey-tone` per line). It writes each look's table
//! and curve beside them (`<sim>.table.f32`, `<sim>.curve.f32`), and optional
//! channel curves (`<sim>.channels.f32`). Sepia writes its original channel pairs.
//!
//! The patches are laid out as flat blocks in an image of a raw file of the same camera
//! (`RAWMAKASE_FILM_LOOKS_RAF`, for its matrix, size and exposure shift; the photo
//! itself is not used) and run through RAWmakase's own scene stage, so each pair is what
//! the look will receive.
use super::*;
use rawmakase_model::{
    camera_data::{CameraImage, Decode},
    camera_profiles::{
        RGB_TO_PRO, film_looks,
        fitted::{FittedLook, TABLE_DIMS},
    },
    color::curve::CurveLut,
};
use std::{path::PathBuf, sync::atomic::AtomicBool};

/// Pixels per patch block in the synthetic image, and its margin: the stage crops a
/// raw file's default inset, 8 pixels at half size on X-Trans.
const BLOCK: u32 = 6;
const MARGIN: u32 = 24;

fn read_f32(path: &Path) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}
fn read_rgb(path: &Path) -> Vec<Rgb> {
    read_f32(path).as_chunks::<3>().0.to_vec()
}
fn write_f32(path: &Path, values: impl IntoIterator<Item = f32>) {
    let bytes: Vec<u8> = values.into_iter().flat_map(f32::to_le_bytes).collect();
    std::fs::write(path, bytes).unwrap();
}

/// `im` as shot under the white balance `wb` (multipliers, green 1); its pixels are
/// replaced before they are read.
fn with_wb(im: &CameraImage, wb: Rgb) -> CameraImage {
    let mut metadata = im.metadata.clone();
    metadata.wb = wb;
    CameraImage {
        width: im.width,
        height: im.height,
        recovered: Default::default(),
        pixels: im.pixels.clone(),
        metadata,
        fast: im.fast,
        scale_factor: im.scale_factor,
        scale_clipped: im.scale_clipped,
        hdr: Default::default(),
        infrared: Default::default(),
    }
}

fn place(k: usize, per_row: u32) -> (u32, u32) {
    let (bx, by) = (k as u32 % per_row, k as u32 / per_row);
    (MARGIN + bx * BLOCK, MARGIN + by * BLOCK)
}

/// The scene stage's colour at the middle of each value's block, without lens
/// corrections or geometry: what a look over `base` receives for those camera colours.
fn scene_of(
    im: &CameraImage,
    values: &[Rgb],
    base: &CameraProfile,
    cancel: Cancel<'_>,
) -> Vec<Rgb> {
    let per_row = (im.width - 2 * MARGIN) / BLOCK;
    assert!(
        values.len() as u32 <= per_row * ((im.height - 2 * MARGIN) / BLOCK),
        "The raw file is too small for the lattice"
    );
    let mut pixels = vec![[0.18f32; 3]; (im.width * im.height) as usize];
    for (k, v) in values.iter().enumerate() {
        let (x0, y0) = place(k, per_row);
        for y in y0..y0 + BLOCK {
            for x in x0..x0 + BLOCK {
                pixels[(y * im.width + x) as usize] = *v;
            }
        }
    }
    let mut metadata = im.metadata.clone();
    metadata.flip = 0;
    metadata.camera_crop = None;
    metadata.lens = None;
    let sim = CameraImage {
        width: im.width,
        height: im.height,
        recovered: Default::default(),
        pixels: pixels.into(),
        metadata,
        fast: im.fast,
        scale_factor: im.scale_factor,
        scale_clipped: im.scale_clipped,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let mut recipe = pairing_recipe(&sim.metadata, Some(base.clone()));
    recipe.lens_builtin = false;
    let out =
        develop::quality::render_stage(&sim, &recipe, develop::quality::Stage::SceneOutput, cancel)
            .unwrap();
    let (ox, oy) = ((sim.width - out.width) / 2, (sim.height - out.height) / 2);
    (0..values.len())
        .map(|k| {
            let (x0, y0) = place(k, per_row);
            let (x, y) = (x0 + BLOCK / 2 - ox, y0 + BLOCK / 2 - oy);
            out.pixels[(y * out.width + x) as usize]
        })
        .collect()
}

/// The table cells and weights `Table::lookup` gives linear ProPhoto `p` (clamped to
/// 0–1, value sRGB-encoded), and its HSV value.
fn cells(p: Rgb) -> ([(usize, f32); 8], f32) {
    let rgb = p.map(|v| v.clamp(0., 1.));
    let max = rgb.into_iter().fold(0f32, f32::max);
    let min = rgb.into_iter().fold(f32::INFINITY, f32::min);
    let d = max - min;
    let h = if d < 1e-9 {
        0.
    } else if max == rgb[0] {
        ((rgb[1] - rgb[2]) / d).rem_euclid(6.) / 6.
    } else if max == rgb[1] {
        ((rgb[2] - rgb[0]) / d + 2.) / 6.
    } else {
        ((rgb[0] - rgb[1]) / d + 4.) / 6.
    };
    let sat = if max > 0. { d / max } else { 0. };
    let [nh, ns, nv] = TABLE_DIMS;
    let coords = [
        h.rem_euclid(1.) * nh as f32,
        sat * (ns - 1) as f32,
        srgb_encode(max) * (nv - 1) as f32,
    ];
    let base = coords.map(|v| v.floor() as usize);
    let f: [f32; 3] = std::array::from_fn(|c| coords[c] - base[c] as f32);
    let mut out = [(0, 0.); 8];
    for (i, (z, y, x)) in (0..2)
        .flat_map(|z| (0..2).flat_map(move |y| (0..2).map(move |x| (z, y, x))))
        .enumerate()
    {
        let w = [x, y, z]
            .into_iter()
            .enumerate()
            .map(|(c, n)| if n == 0 { 1. - f[c] } else { f[c] })
            .product::<f32>();
        let at =
            ((base[2] + z).min(nv - 1) * nh + (base[0] + x) % nh) * ns + (base[1] + y).min(ns - 1);
        out[i] = (at, w);
    }
    (out, max)
}

/// The weight, in pairs, of a cell's neighbours in the black and white fit.
const PULL: f64 = 1.;

/// Each cell's mean over its neighbours along hue (wrapping), saturation and value.
fn neighbours_mean(k: &[f32]) -> Vec<f32> {
    let [nh, ns, nv] = TABLE_DIMS;
    let at = |h: usize, s: usize, v: usize| k[(v * nh + h) * ns + s];
    let mut out = vec![0.; k.len()];
    for v in 0..nv {
        for h in 0..nh {
            for s in 0..ns {
                let mut sum = at((h + 1) % nh, s, v) + at((h + nh - 1) % nh, s, v);
                let mut n = 2.;
                for (ok, ss, vv) in [
                    (s > 0, s.wrapping_sub(1), v),
                    (s + 1 < ns, s + 1, v),
                    (v > 0, s, v.wrapping_sub(1)),
                    (v + 1 < nv, s, v + 1),
                ] {
                    if ok {
                        sum += at(h, ss, vv);
                        n += 1.;
                    }
                }
                out[(v * nh + h) * ns + s] = sum / n;
            }
        }
    }
    out
}

/// A black and white look over `base`: a table that takes saturation to 0 and scales
/// each cell's (sRGB-encoded) value, the camera's colour filter, so that the grey after
/// the base's tone curve is the camera's `target` (linear).
fn mono_look(base: &CameraProfile, scene: &[Rgb], target: &[f32]) -> FittedLook {
    let n = 4096;
    let tone: Vec<f32> = (0..=n)
        .map(|i| base.finish([i as f32 / n as f32; 3])[1])
        .collect();
    let untone = |y: f32| -> f32 {
        let i = tone.partition_point(|t| *t < y).clamp(1, n);
        let (a, b) = (tone[i - 1], tone[i]);
        ((i - 1) as f32 + if b > a { (y - a) / (b - a) } else { 0. }) / n as f32
    };
    let want: Vec<f32> = target.iter().map(|y| untone(*y)).collect();
    let cells: Vec<_> = scene.iter().map(|p| cells(*p)).collect();
    let count = TABLE_DIMS.iter().product::<usize>();
    let mut k = vec![1f32; count];
    for _ in 0..40 {
        let (mut num, mut den) = (vec![0f64; count], vec![0f64; count]);
        for ((w, max), g) in cells.iter().zip(&want) {
            if *max < 1e-4 || *g <= 0. {
                continue;
            }
            let pred = w.iter().map(|(i, wt)| k[*i] * wt).sum::<f32>() * srgb_encode(*max);
            let ratio = (srgb_encode(*g) / pred.max(1e-6)).clamp(0.25, 4.);
            for (i, wt) in w {
                num[*i] += f64::from(wt * ratio);
                den[*i] += f64::from(*wt);
            }
        }
        // Each cell is pulled towards its neighbours' mean with the weight of one
        // pair: cells the lattice barely reaches follow the cells around them instead
        // of wandering, and well-measured cells don't notice.
        let smooth = neighbours_mean(&k);
        for i in 0..count {
            let data = k[i] as f64 * num[i];
            k[i] = ((data + f64::from(smooth[i]) * PULL) / (den[i] + PULL)) as f32;
            k[i] = k[i].clamp(0., 10.);
        }
        // Grey has no hue: a value row's unsaturated cells are one colour, so they
        // take one scale, the mean their data gives.
        let [nh, ns, nv] = TABLE_DIMS;
        for v in 0..nv {
            let at = |h: usize| (v * nh + h) * ns;
            let (sum, weight) = (0..nh).fold((0., 0.), |(s, w), h| {
                (
                    s + f64::from(k[at(h)]) * (den[at(h)] + PULL),
                    w + den[at(h)] + PULL,
                )
            });
            for h in 0..nh {
                k[at(h)] = (sum / weight) as f32;
            }
        }
    }
    FittedLook {
        table: k.iter().map(|v| [0., 0., *v]).collect(),
        ..FittedLook::identity()
    }
}

/// How many times a pair counts in the fit: real photos are mostly near neutral, and
/// one tone curve serves every colour, so greys must not be outvoted by the lattice's
/// saturated corners.
fn copies(scene: Rgb) -> usize {
    let max = scene.iter().copied().fold(0f32, f32::max);
    let min = scene.iter().copied().fold(f32::INFINITY, f32::min);
    let sat = if max > 0. {
        (max - min.max(0.)) / max
    } else {
        0.
    };
    match sat {
        s if s < 0.04 => 200,
        s if s < 0.15 => 20,
        s if s < 0.4 => 5,
        _ => 1,
    }
}

/// The SDR engine applies look RGB curves to encoded ProPhoto after the HSV table
/// and the profile's shared tone curves. `finish` stops before those RGB curves.
fn finish(profile: &CameraProfile, scene: Rgb, channels: Option<&[CurveLut; 3]>) -> Rgb {
    let rgb = profile.finish(scene);
    channels.map_or(rgb, |curves| {
        let pro = mul(RGB_TO_PRO, rgb).map(|v| srgb_encode(v.clamp(0., 1.)));
        let pro = std::array::from_fn(|c| srgb_decode(curves[c].evaluate_as_look(pro[c])));
        mul(PRO_TO_RGB, pro)
    })
}

fn median_de(
    profile: &CameraProfile,
    scene: &[Rgb],
    target: &[Rgb],
    channels: Option<&[CurveLut; 3]>,
) -> (f64, f64) {
    let mut de: Vec<f64> = scene
        .iter()
        .zip(target)
        .map(|(s, t)| {
            let a = finish(profile, *s, channels).map(|v| f64::from(v.clamp(0., 1.)));
            let b = t.map(f64::from);
            crate::color_difference::delta_e2000(
                crate::color_difference::lab(a),
                crate::color_difference::lab(b),
            )
        })
        .collect();
    de.sort_by(f64::total_cmp);
    (de[de.len() / 2], de[de.len() * 95 / 100])
}

/// Fit the three channels from the genuine grey ramp, before the lattice's
/// near-neutral weighting can spread the tint into adjacent HSV cells.
fn grey_curves(profile: &CameraProfile, scene: &[Rgb], target: &[Rgb]) -> [CurveLut; 3] {
    let pairs: Vec<_> = scene
        .iter()
        .zip(target)
        .map(|(s, t)| {
            let input = mul(RGB_TO_PRO, profile.finish(*s)).map(|v| srgb_encode(v.clamp(0., 1.)));
            let output = mul(RGB_TO_PRO, *t).map(|v| srgb_encode(v.clamp(0., 1.)));
            (input, output)
        })
        .collect();
    std::array::from_fn(|c| {
        let mut pairs: Vec<_> = pairs
            .iter()
            .map(|(input, output)| (input[c], output[c]))
            .filter(|(x, _)| *x > 0. && *x < 1.)
            .collect();
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        pairs.dedup_by(|a, b| a.0 == b.0);
        let mut points = vec![(0., 0.)];
        for (x, y) in pairs {
            points.push((x, y.max(points.last().unwrap().1)));
        }
        points.push((1., 1.));
        CurveLut::from_fn(|i| {
            let x = i as f32 / 4096.;
            let upper = points.partition_point(|p| p.0 < x).max(1);
            let (x0, y0) = points[upper - 1];
            let (x1, y1) = points[upper];
            y0 + (y1 - y0) * ((x - x0) / (x1 - x0))
        })
    })
}

fn inverse_curve(curve: &CurveLut, y: f32) -> f32 {
    let samples = curve.values();
    let upper = samples.partition_point(|v| *v < y).clamp(1, 4096);
    let lo = samples[upper - 1];
    let hi = samples[upper];
    let fraction = if hi > lo {
        ((y - lo) / (hi - lo)).clamp(0., 1.)
    } else {
        0.
    };
    (upper as f32 - 1. + fraction) / 4096.
}

fn check_raf_model(raf: &str, lattice: &str) {
    assert!(
        raf.trim().eq_ignore_ascii_case(lattice),
        "RAF model {raf} does not match lattice model {lattice}"
    );
}

#[test]
#[should_panic(expected = "RAF model X100F does not match lattice model X100VI")]
fn reject_another_cameras_raf() {
    check_raf_model("X100F", "X100VI");
}

#[test]
#[ignore = "a fitting tool run by hand (scripts/film-looks)"]
fn fit_film_looks() {
    let work = PathBuf::from(std::env::var("RAWMAKASE_FILM_LOOKS").expect("RAWMAKASE_FILM_LOOKS"));
    let raf =
        PathBuf::from(std::env::var("RAWMAKASE_FILM_LOOKS_RAF").expect("RAWMAKASE_FILM_LOOKS_RAF"));
    let flag = AtomicBool::new(false);
    let cancel = Cancel::new(&flag);
    let raw = crate::photo::open(&raf, &crate::photo::LensProfiles::none()).unwrap();
    let model = std::fs::read_to_string(work.join("model.txt"))
        .expect("Run prepare_fit.py to record the lattice camera model");
    check_raf_model(&raw.metadata.model, model.trim());
    let wb = read_f32(&work.join("wb.f32"));
    let im = with_wb(
        &raw.develop(Decode::Half, cancel).unwrap(),
        [wb[0], wb[1], wb[2]],
    );
    let base = film_looks::base(&im.metadata).expect("The raw file has no colour matrix");
    let standard = rawmakase_model::camera_profiles::open::standard(&im.metadata).unwrap();
    eprintln!(
        "{} Standard profile {:.5}, film base {:.5}, recipe camera exposure {:.5} EV",
        im.metadata.model,
        standard.exposure(),
        base.exposure(),
        pairing_recipe(&im.metadata, None).camera_exposure
    );
    let camera = read_rgb(&work.join("camera_rgb.f32"));
    let scene = scene_of(&im, &camera, &base, cancel);
    let sims = std::fs::read_to_string(work.join("sims.txt")).unwrap();
    for line in sims.lines().filter(|l| !l.trim().is_empty()) {
        let (name, kind) = line.split_once(' ').unwrap();
        let jpeg = read_rgb(&work.join(format!("{name}.f32")));
        assert_eq!(jpeg.len(), camera.len(), "{name}: lattice size");
        let (mut s, mut t, mut t_linear) = (Vec::new(), Vec::new(), Vec::new());
        for (sc, j) in scene.iter().zip(&jpeg) {
            // Channels at the encoding's ends say nothing of where the colour went.
            if j.iter().any(|v| *v <= 1. / 255. || *v >= 254. / 255.) {
                continue;
            }
            for _ in 0..copies(*sc) {
                s.push(*sc);
                t.push(mul(RGB_TO_PRO, j.map(srgb_decode)));
                t_linear.push(j.map(srgb_decode));
            }
        }
        let grey: Vec<_> = camera
            .iter()
            .zip(scene.iter().zip(&jpeg))
            .filter(|(raw, _)| raw[0] == raw[1] && raw[1] == raw[2])
            .map(|(_, (sc, jpg))| (*sc, *jpg))
            .collect();
        let (grey_scene, grey_target): (Vec<_>, Vec<_>) = grey
            .iter()
            .map(|(sc, jpg)| (*sc, jpg.map(srgb_decode)))
            .unzip();
        // A single outlying patch can be quantization or a local correction.
        let tinted = kind == "colour"
            && grey.windows(2).any(|pair| {
                pair.iter().all(|(_, jpg)| {
                    jpg[1] > 1. / 255.
                        && jpg[1] < 254. / 255.
                        && ((jpg[0] - jpg[1]).abs() > 1. / 255.
                            || (jpg[2] - jpg[1]).abs() > 1. / 255.)
                })
            });
        let mut look = if kind == "mono" {
            // The camera's grey; for Sepia, the mean of its channels.
            let grey: Vec<f32> = t_linear
                .iter()
                .map(|p| p.iter().sum::<f32>() / 3.)
                .collect();
            mono_look(&base, &s, &grey)
        } else {
            solve::colour_look(&base, &s, &t)
        };
        let mut profile = fitted::with_look(&base, &look).unwrap();
        let mut channels = None;
        if tinted || kind == "grey-tone" {
            let before = median_de(&profile, &s, &t_linear, None);
            let grey_before = median_de(&profile, &grey_scene, &grey_target, None).0;
            eprintln!(
                "{name:15} before grey fit median {:.2} p95 {:.2} grey {:.2}",
                before.0, before.1, grey_before
            );
            // The table leaves its neutral column fixed. Anchor the shared curve
            // to the measured ramp so saturated patches cannot pull greys off tone.
            let ramp = grey_curves(&base, &grey_scene, &grey_target);
            let mut candidate = FittedLook {
                curve: (0..=4096)
                    .map(|i| ramp.iter().map(|c| c.values()[i]).sum::<f32>() / 3.)
                    .collect(),
                ..FittedLook::identity()
            };
            let master = fitted::with_look(&base, &candidate).unwrap();
            let seed = tinted.then(|| grey_curves(&master, &grey_scene, &grey_target));
            let untinted: Vec<Rgb> = t
                .iter()
                .map(|target| {
                    seed.as_ref().map_or(*target, |curves| {
                        std::array::from_fn(|c| {
                            srgb_decode(inverse_curve(&curves[c], srgb_encode(target[c])))
                        })
                    })
                })
                .collect();
            for _ in 0..6 {
                solve::refine_table(&base, &mut candidate, &s, &untinted);
            }
            let trial = fitted::with_look(&base, &candidate).unwrap();
            let mut best_channels = seed;
            let mut best = median_de(&trial, &s, &t_linear, best_channels.as_ref());
            if tinted {
                let refined = grey_curves(&trial, &grey_scene, &grey_target);
                let error = median_de(&trial, &s, &t_linear, Some(&refined));
                if error.0 < best.0 {
                    best = error;
                    best_channels = Some(refined);
                }
            }
            let grey_after = median_de(&trial, &grey_scene, &grey_target, best_channels.as_ref()).0;
            if best.0 < before.0 && grey_after < grey_before {
                look = candidate;
                profile = trial;
                channels = best_channels;
            }
        }
        let channels_path = work.join(format!("{name}.channels.f32"));
        let (median, p95) = median_de(&profile, &s, &t_linear, channels.as_ref());
        eprintln!(
            "{name:15} pairs {:6} fit dE00 median {median:.2} p95 {p95:.2}",
            s.len()
        );
        if !grey.is_empty() {
            let (median, _) = median_de(&profile, &grey_scene, &grey_target, channels.as_ref());
            eprintln!("{name:15} grey ramp dE00 median {median:.2}");
            let (mid_scene, mid_target): (Vec<_>, Vec<_>) = grey_scene
                .iter()
                .zip(&grey_target)
                .filter(|(_, rgb)| (0.30..0.93).contains(&srgb_encode(rgb[1])))
                .map(|(scene, target)| (*scene, *target))
                .unzip();
            if !mid_scene.is_empty() {
                let (mid, tail) = median_de(&profile, &mid_scene, &mid_target, channels.as_ref());
                eprintln!("{name:15} grey 30–93% dE00 median {mid:.2} p95 {tail:.2}");
            }
        }
        if let Some(curves) = &channels {
            write_f32(
                &channels_path,
                curves.iter().flat_map(|c| c.values().iter().copied()),
            );
        } else if name != "sepia" && channels_path.exists() {
            std::fs::remove_file(&channels_path).unwrap();
        }
        // The camera's render of the same lattice under tungsten, if captured: the
        // base must not move it.
        let tungsten = work.join(format!("{name}.tungsten.f32"));
        if tungsten.exists() {
            let wb_t = read_f32(&work.join("wb.tungsten.f32"));
            let im_t = with_wb(&im, [wb_t[0], wb_t[1], wb_t[2]]);
            let base_t = film_looks::base(&im_t.metadata).unwrap();
            let scene_t = scene_of(&im_t, &camera, &base_t, cancel);
            let target_t: Vec<Rgb> = read_rgb(&tungsten)
                .iter()
                .map(|j| j.map(srgb_decode))
                .collect();
            let (st, tt): (Vec<Rgb>, Vec<Rgb>) = scene_t
                .iter()
                .zip(&target_t)
                .filter(|(_, j)| j.iter().all(|v| *v > 1e-4 && *v < 0.99))
                .map(|(a, b)| (*a, *b))
                .unzip();
            let (median, p95) = median_de(
                &fitted::with_look(&base_t, &look).unwrap(),
                &st,
                &tt,
                channels.as_ref(),
            );
            eprintln!("{name:15} under tungsten: median {median:.2} p95 {p95:.2}");
        }
        if name == "sepia" {
            write_f32(
                &work.join("sepia.channels.f32"),
                s.iter().zip(&t).flat_map(|(sc, tp)| {
                    let grey = profile.finish(*sc)[1];
                    [srgb_encode(grey.clamp(0., 1.))]
                        .into_iter()
                        .chain(tp.map(|v| srgb_encode(v.clamp(0., 1.))))
                }),
            );
        }
        write_f32(
            &work.join(format!("{name}.table.f32")),
            look.table.iter().flatten().copied(),
        );
        write_f32(
            &work.join(format!("{name}.curve.f32")),
            look.curve.iter().copied(),
        );
    }
}
