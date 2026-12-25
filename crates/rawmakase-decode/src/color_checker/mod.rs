//! Profile → ColorChecker…: finds a 24-patch ColorChecker Classic in a RAW and
//! measures the camera's color on it
//! (docs/lightroom-profiles.md#profiles-measured-on-a-colorchecker).
//!
//! The patches are read from the camera input stage, before any profile, through the
//! edit's own geometry, so a tighter crop narrows the search. White balance comes from
//! the grey patches and the forward matrix from every patch that didn't clip, by
//! Camera Look's solver, which asks each color only for its direction: uneven light
//! over the chart changes brightness more than color. The library is
//! left alone: the profile's DCP waits in a temporary folder to be imported.
mod detect;

use crate::camera_look::{PRO_TO_XYZ, clip_indicator, solve};
use crate::color_difference::delta_e2000;
use anyhow::{Context, Result, ensure};
use rawmakase_cancel::Cancel;
use rawmakase_engine::develop::{self, black_white::TreatmentChoice, quality::Stage};
use rawmakase_model::{
    camera_data::{Decode, Metadata},
    camera_profiles::{CameraProfile, fitted, measured},
    color::mul,
    model::recipe::Recipe,
    rendered::Rendered,
};
use std::{path::Path, sync::Arc};

type Rgb = [f32; 3];
const COLUMNS: usize = 6;
const ROWS: usize = 4;
const PATCHES: usize = 24;
/// Neutral 8 to neutral 3.5: white is the first patch to clip and black is mostly glare.
const GREYS: std::ops::Range<usize> = 19..23;
/// The long edge the chart is looked for at, and the preview's.
const EDGE: u32 = 1600;
const PREVIEW_EDGE: u32 = 1000;
/// Fewest unclipped patches a matrix is fitted to.
const LEAST_PATCHES: usize = 18;
/// How far a grey patch's red or blue, against its green, may be from the greys' median:
/// one in another light, or partly covered, is further.
const MOST_GREY_SPREAD: f64 = 0.12;

/// The ColorChecker Classic's patches made since November 2014, row by row from dark
/// skin, in CIELAB under D50 for the 2° observer, as X-Rite publishes them.
const CHART: [[f64; 3]; PATCHES] = [
    [37.54, 14.37, 14.92],
    [64.66, 19.27, 17.5],
    [49.32, -3.82, -22.54],
    [43.46, -12.74, 22.72],
    [54.94, 9.61, -24.79],
    [70.48, -32.26, -0.37],
    [62.73, 35.83, 56.5],
    [39.43, 10.75, -45.17],
    [50.57, 48.64, 16.67],
    [30.1, 22.54, -20.87],
    [71.77, -24.13, 58.19],
    [71.51, 18.24, 67.37],
    [28.37, 15.42, -49.8],
    [54.38, -39.72, 32.27],
    [42.43, 51.05, 28.62],
    [81.8, 2.67, 80.41],
    [50.63, 51.28, -14.12],
    [49.57, -29.71, -28.32],
    [95.19, -1.03, 2.93],
    [81.29, -0.57, 0.44],
    [66.89, -0.75, -0.06],
    [50.76, -0.13, 0.14],
    [35.63, -0.46, -0.48],
    [20.64, 0.07, -0.46],
];

/// What a chart photo gave.
#[derive(Clone, Debug)]
pub struct Measured {
    pub profile: Arc<CameraProfile>,
    /// The profile's DCP, to import into the profile library; it is deleted with the
    /// last copy of `staging`.
    pub dcp: std::path::PathBuf,
    pub staging: Arc<tempfile::TempDir>,
    /// The white balance that makes the chart's greys neutral, as the neutral picker
    /// gives it.
    pub gains: Rgb,
    /// The areas measured, as fractions of the photo as it is cropped.
    pub patches: Vec<[[f32; 2]; 4]>,
    /// Mean ΔE00 from the chart's published colors, lightness scaled to its greys:
    /// under RAWmakase Standard as shot, and with the profile and white balance found.
    pub error_before: f64,
    pub error_after: f64,
    /// The photo as edited, and with the profile and white balance found.
    pub before: image::RgbImage,
    pub after: image::RgbImage,
}

/// Puts a measured profile and its white balance into `r`, as a Profile menu choice and
/// the neutral picker would.
pub fn apply(r: &mut Recipe, profile: Arc<CameraProfile>, gains: Rgb, m: &Metadata) {
    let old = r.choose_profile(Some(profile), Some(m));
    r.follow_profile_treatment(old.as_deref(), None);
    r.pick_white_balance(gains, m);
    r.auto_white_balance = None;
}

/// Measures the chart in the RAW at `path`, shown as `recipe` crops it. The DCP goes
/// in `staging`.
pub fn measure(
    path: &Path,
    lenses: &crate::photo::LensProfiles,
    recipe: &Recipe,
    staging: tempfile::TempDir,
    cancel: Cancel<'_>,
) -> Result<Measured> {
    let raw = crate::photo::open(path, lenses)?;
    let m = raw.metadata.clone();
    ensure!(
        !m.is_rendered() && !m.monochrome,
        "A profile needs a color RAW"
    );
    let standard = fitted::standard_base(&m).context("The camera has no usable color matrix")?;
    let im = raw.develop(Decode::Half, cancel)?;
    let mut as_shot = recipe.clone();
    as_shot.choose_profile(Some(Arc::new(standard.clone())), Some(&m));
    as_shot.reset_white_balance(&m);
    let stage =
        develop::quality::render_stage_sized(&im, &as_shot, Stage::CameraInput, EDGE, cancel)?;
    let (w, h) = (stage.width as usize, stage.height as usize);
    let place = detect::chart(&stage.pixels, w, h, cancel);
    cancel.check("Cancelled")?;
    let place = place.context(
        "No ColorChecker Classic found. Its 24 patches must all be visible; if they are small in the photo, crop closer to them and try again",
    )?;
    let samples = place
        .samples(&stage.pixels, w, h)
        .context("The chart reaches outside the photo")?;
    // Clipping is the sensor's: the stage's own values also carry the lens correction.
    let clipping = develop::quality::render_stage_sized(
        &clip_indicator(&im),
        &as_shot,
        Stage::CameraInput,
        EDGE,
        cancel,
    )?;
    let clipped: Vec<bool> = place
        .samples(&clipping.pixels, w, h)
        .context("The photo's stages differ in size")?
        .iter()
        .map(|s| s.iter().flatten().any(|v| *v > 0.))
        .collect();
    let found = fit(&samples, &clipped)?;

    let when = crate::file_info::capture_time(path)
        .map(|t| t.chars().take(19).collect::<String>())
        .filter(|t| t.len() == 19)
        .map(|t| t.replace('T', " ").replace(':', "."))
        .unwrap_or_else(|| {
            path.file_stem()
                .map(|s| s.to_string_lossy().chars().take(40).collect())
                .unwrap_or_default()
        });
    let (profile, dcp) = measured::profile(&m, &format!("ColorChecker {when}"), found.forward)?;
    let file = staging.path().join(format!("{}.dcp", profile.name));
    std::fs::write(&file, dcp)?;
    let profile = Arc::new(profile);
    let mut balanced = as_shot.clone();
    apply(&mut balanced, profile.clone(), found.gains, &m);
    // Temp and Tint end somewhere, and gains past them become the nearest they show.
    ensure!(
        (0..3).all(|c| {
            let shown = balanced.wb[c] / balanced.wb[1];
            (shown * found.gains[1] / found.gains[c] - 1.).abs() < 0.01
        }),
        "The light on the chart is beyond the range of Temp and Tint"
    );
    let error = |r: &Recipe, p: &CameraProfile, gains: Rgb| {
        let to_pro = p.camera_matrix_at(r.temperature, r.tint);
        let colors: Vec<[f64; 3]> = samples
            .iter()
            .map(|s| {
                let c = middle(s);
                let c = std::array::from_fn(|i| c[i] as f32 * gains[i]);
                mul(PRO_TO_XYZ, mul(to_pro, c)).map(f64::from)
            })
            .collect();
        mean_error(&[[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]], &colors)
    };
    let mut applied = recipe.clone();
    apply(&mut applied, profile.clone(), found.gains, &m);
    // A copy with twice the pixels shown serves the two renders, however tight the crop.
    let [left, top, right, bottom] = recipe.crop;
    let shown = (right - left).min(bottom - top).clamp(0.05, 1.);
    let small = develop::preview(&im, (2. * PREVIEW_EDGE as f32 / shown) as u32);
    let render = |r: &Recipe| -> Result<image::RgbImage> {
        let Rendered {
            width,
            height,
            pixels,
            ..
        } = develop::render(&small, &r.checked()?, PREVIEW_EDGE, cancel)?;
        let bytes = pixels
            .iter()
            .flatten()
            .map(|v| (v.clamp(0., 1.) * 255. + 0.5) as u8)
            .collect();
        image::RgbImage::from_raw(width, height, bytes).context("The preview's size is wrong")
    };
    Ok(Measured {
        error_before: error(&as_shot, &standard, [1.; 3]),
        error_after: error(&balanced, &profile, found.gains),
        before: render(recipe)?,
        after: render(&applied)?,
        patches: (0..PATCHES)
            .map(|p| {
                place
                    .quad(p)
                    .map(|[x, y]| [(x / w as f64) as f32, (y / h as f64) as f32])
            })
            .collect(),
        gains: found.gains,
        profile,
        dcp: file,
        staging: Arc::new(staging),
    })
}

struct Found {
    gains: Rgb,
    forward: [[f32; 3]; 3],
}

/// The white balance and forward matrix of a chart's `samples`, the patches `clipped`
/// left out.
fn fit(samples: &[Vec<Rgb>], clipped: &[bool]) -> Result<Found> {
    ensure!(
        GREYS.clone().all(|g| !clipped[g])
            && clipped.iter().filter(|c| !**c).count() >= LEAST_PATCHES,
        "The chart is overexposed: too many of its patches are clipped"
    );
    let mut grey = [0f64; 3];
    for g in GREYS {
        let c = middle(&samples[g]);
        (0..3).for_each(|i| grey[i] += c[i]);
    }
    ensure!(
        grey.iter().all(|v| *v > 1e-3),
        "The chart is too dark to measure"
    );
    for c in [0, 2] {
        let mut sorted: Vec<f64> = GREYS
            .map(|g| middle(&samples[g]))
            .map(|p| p[c] / p[1])
            .collect();
        sorted.sort_by(f64::total_cmp);
        let median = (sorted[1] + sorted[2]) / 2.;
        ensure!(
            sorted
                .iter()
                .all(|r| (r / median - 1.).abs() <= MOST_GREY_SPREAD),
            "The chart's grey patches don't agree on the light: one is covered, reflects something or is lit differently"
        );
    }
    let gains: Rgb = grey.map(|v| (grey[1] / v) as f32);
    let (mut camera, mut xyz) = (Vec::new(), Vec::new());
    for (patch, s) in samples.iter().enumerate().filter(|(p, _)| !clipped[*p]) {
        let target = to_xyz(CHART[patch]).map(|v| v as f32);
        for p in s {
            camera.push(std::array::from_fn(|c| p[c] * gains[c]));
            xyz.push(target);
        }
    }
    let forward = solve::forward_matrix(&camera, &xyz).map_err(anyhow::Error::msg)?;
    Ok(Found { gains, forward })
}

/// The median of each channel.
fn middle(samples: &[Rgb]) -> [f64; 3] {
    std::array::from_fn(|c| {
        let mut v: Vec<f32> = samples.iter().map(|p| p[c]).collect();
        v.sort_by(f32::total_cmp);
        f64::from(v[v.len() / 2])
    })
}

fn to_xyz([l, a, b]: [f64; 3]) -> [f64; 3] {
    let y = (l + 16.) / 116.;
    let f = [y + a / 500., y, y - b / 200.];
    std::array::from_fn(|i| {
        let t = match f[i] {
            t if t > 6. / 29. => t.powi(3),
            t => (t - 4. / 29.) * 108. / 841.,
        };
        t * solve::D50[i]
    })
}
fn to_lab(xyz: [f64; 3]) -> [f64; 3] {
    let f: [f64; 3] = std::array::from_fn(|i| match xyz[i] / solve::D50[i] {
        t if t > 216. / 24389. => t.cbrt(),
        t => t.max(0.) * 841. / 108. + 4. / 29.,
    });
    [
        116. * f[1] - 16.,
        500. * (f[0] - f[1]),
        200. * (f[1] - f[2]),
    ]
}

/// The 3 × 3 matrix taking the patches' `colors` closest to the chart's XYZ.
fn unconstrained(colors: &[[f64; 3]]) -> Option<[[f64; 3]; 3]> {
    let (mut cc, mut tc) = ([[0f64; 3]; 3], [[0f64; 3]; 3]);
    for (c, lab) in colors.iter().zip(CHART) {
        let t = to_xyz(lab);
        for i in 0..3 {
            for k in 0..3 {
                cc[i][k] += c[i] * c[k];
                tc[i][k] += t[i] * c[k];
            }
        }
    }
    let inverse = solve::invert(cc)?;
    Some(std::array::from_fn(|i| {
        std::array::from_fn(|k| (0..3).map(|j| tc[i][j] * inverse[j][k]).sum())
    }))
}

/// The mean ΔE00 of the patches' `colors` through `m` from the chart's, at the
/// exposure that brings its greys closest.
fn mean_error(m: &[[f64; 3]; 3], colors: &[[f64; 3]]) -> f64 {
    let xyz: Vec<[f64; 3]> = colors
        .iter()
        .map(|c| m.map(|r| r[0] * c[0] + r[1] * c[1] + r[2] * c[2]))
        .collect();
    let relative = |g: usize| xyz[g][1] / to_xyz(CHART[g])[1];
    let exposure =
        GREYS.map(relative).sum::<f64>() / GREYS.map(|g| relative(g).powi(2)).sum::<f64>();
    let total: f64 = xyz
        .iter()
        .zip(CHART)
        .map(|(c, chart)| delta_e2000(to_lab(c.map(|v| v * exposure)), chart))
        .sum();
    total / PATCHES as f64
}

#[cfg(test)]
mod tests;
