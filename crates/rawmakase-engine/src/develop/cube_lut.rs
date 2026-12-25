//! Point-wise Adobe/DaVinci `.cube` 3D LUT baking over RAWmakase's real f32
//! Develop pipeline.
//!
//! Each node of a `size × size × size` sRGB lattice in `[0, 1]³` is converted into
//! its rendered linear-ProPhoto pseudo-scene via
//! [`crate::develop::rendered::scene_from_rendered`] and evaluated through the
//! point-wise stages of [`crate::develop::pipeline`] (white balance, camera
//! calibration, exposure, point-wise Shadows/Highlights, Whites/Blacks, active film
//! look + look amount, contrast, parametric & RGB/master tone curves, 8-band HSL,
//! vibrance/saturation, point color, monochrome/B&W mix, color grading, and sRGB
//! encoding). Spatial-only tools (grain, vignette, texture, clarity, dehaze,
//! sharpening, noise reduction, masks, retouching, lens corrections, crop/transform)
//! are omitted so every lattice entry depends solely on its input RGB color.
use crate::camera_data::{Metadata, Source};
use crate::camera_profiles::{CameraProfile, RGB_TO_PRO};
use crate::color::{mul, srgb_decode};
use crate::develop::pipeline::{CurveSet, camera_stage, process_pixel_pointwise};
use crate::develop::rendered::scene_from_rendered;
use crate::model::{point_color, recipe::Recipe, white_balance};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use std::fmt::Write as _;
use std::sync::Arc;

/// Default 3D LUT cube edge length (33 × 33 × 33 = 35,937 entries).
pub const DEFAULT_LUT_SIZE: u32 = 33;
/// Minimum allowed 3D LUT cube edge length.
pub const MIN_LUT_SIZE: u32 = 2;
/// Maximum allowed 3D LUT cube edge length.
pub const MAX_LUT_SIZE: u32 = 65;

const DEFAULT_TITLE: &str = "RAWmakase Look";
/// Leaves generous margin under the Adobe `.cube` 1.0 250-byte line limit for
/// `TITLE "..."` even with multi-byte UTF-8 characters.
const MAX_TITLE_BYTES: usize = 200;

/// Baked sRGB 3D lookup table over `[0, 1]³` in Adobe `.cube` red-fastest order
/// (`B` outer, `G` middle, `R` inner).
#[derive(Clone, Debug, PartialEq)]
pub struct CubeLut {
    pub size: u32,
    pub title: String,
    pub entries: Vec<[f32; 3]>,
}

impl CubeLut {
    /// Returns the output sRGB triple at grid index `(ri, gi, bi)`.
    pub fn at(&self, ri: usize, gi: usize, bi: usize) -> [f32; 3] {
        let n = self.size as usize;
        self.entries[ri + gi * n + bi * n * n]
    }

    /// Serializes this 3D LUT in Adobe/DaVinci `.cube` 1.0 format.
    pub fn to_cube_string(&self) -> String {
        let safe_title = sanitize_title(&self.title);
        // Each data line is ~27 bytes (`0.123456 0.123456 0.123456\n`).
        let mut out = String::with_capacity(self.entries.len() * 28 + 192);
        let _ = writeln!(out, "# Created by RAWmakase (sRGB 3D LUT)");
        let _ = writeln!(out, "TITLE \"{safe_title}\"");
        let _ = writeln!(out, "LUT_3D_SIZE {}", self.size);
        let _ = writeln!(out, "DOMAIN_MIN 0.0 0.0 0.0");
        let _ = writeln!(out, "DOMAIN_MAX 1.0 1.0 1.0");
        let _ = writeln!(out);
        for [r, g, b] in &self.entries {
            let _ = writeln!(out, "{r:.6} {g:.6} {b:.6}");
        }
        out
    }
}

/// Evaluates `recipe` (authored against `source_metadata`, RAW or rendered) over a
/// `size × size × size` sRGB lattice in f32 precision.
pub fn bake_cube_lut(
    recipe: &Recipe,
    source_metadata: &Metadata,
    size: u32,
    title: &str,
) -> Result<CubeLut> {
    ensure!(
        (MIN_LUT_SIZE..=MAX_LUT_SIZE).contains(&size),
        "LUT size must be between {MIN_LUT_SIZE} and {MAX_LUT_SIZE}, got {size}"
    );
    recipe.validate()?;

    let lut_meta = rendered_lut_metadata();
    let lut_recipe = adapt_recipe_for_lut(recipe, source_metadata, &lut_meta);
    let camera = camera_stage(&lut_meta, &lut_recipe);
    let curve_set = CurveSet::for_pointwise_lut(&lut_recipe, camera);

    let n = size as usize;
    let total = n * n * n;
    let inv_max = 1. / (size - 1) as f32;

    // Standard Adobe .cube ordering: Blue outermost, Green middle, Red innermost.
    let entries: Vec<[f32; 3]> = (0..total)
        .into_par_iter()
        .map(|idx| {
            let ri = idx % n;
            let gi = (idx / n) % n;
            let bi = idx / (n * n);
            let srgb = [
                ri as f32 * inv_max,
                gi as f32 * inv_max,
                bi as f32 * inv_max,
            ];
            let lin_srgb = srgb.map(srgb_decode);
            let pro = mul(RGB_TO_PRO, lin_srgb);
            let pseudo_scene = scene_from_rendered(pro);
            let out = process_pixel_pointwise(pseudo_scene, &lut_recipe, &curve_set, camera);
            out.map(|v| {
                if v.is_finite() {
                    v.clamp(0., 1.) + 0.
                } else {
                    0.
                }
            })
        })
        .collect();

    Ok(CubeLut {
        size,
        title: sanitize_title(title),
        entries,
    })
}

/// Bakes `recipe` and returns the serialized Adobe/DaVinci `.cube` text directly.
pub fn export_cube_lut(
    recipe: &Recipe,
    source_metadata: &Metadata,
    size: u32,
    title: &str,
) -> Result<String> {
    Ok(bake_cube_lut(recipe, source_metadata, size, title)?.to_cube_string())
}

fn rendered_lut_metadata() -> Metadata {
    Metadata {
        width: 1,
        height: 1,
        source: Source::Rendered,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        ..Default::default()
    }
}

/// Adapts a RAW or rendered [`Recipe`] into a point-wise rendered-source recipe for
/// sRGB LUT evaluation.
fn adapt_recipe_for_lut(
    recipe: &Recipe,
    source_metadata: &Metadata,
    lut_meta: &Metadata,
) -> Recipe {
    // Resolve panel switches, Profile Amount scaling, look-internal adjustments, and
    // SDR rendition against the original photo's metadata first.
    let mut r = recipe.resolved(source_metadata).into_owned();

    // Translate white balance: rendered edits keep incremental Temp/Tint directly;
    // RAW edits project any relative WB shift from as-shot into linear ProPhoto gains
    // and solve the matching rendered Temp/Tint controls.
    if source_metadata.is_rendered() {
        r.wb = [1.; 3];
    } else {
        let mut baseline = r.clone();
        baseline.reset_white_balance(source_metadata);
        let raw_rel: [f32; 3] = std::array::from_fn(|c| r.wb[c] / baseline.wb[c].max(1e-6));
        let g = raw_rel[1].max(1e-6);
        let rel_cam = [raw_rel[0] / g, 1., raw_rel[2] / g];
        let wb_changed = (rel_cam[0] - 1.).abs() > 1e-3 || (rel_cam[2] - 1.).abs() > 1e-3;
        if wb_changed && !source_metadata.monochrome {
            // `CameraProfile::camera_matrix_at` already returns camera RGB -> linear
            // ProPhoto RGB; only the profile-less fallback `source_metadata.matrix`
            // outputs linear sRGB and needs `RGB_TO_PRO`.
            let to_pro = match &r.profile {
                Some(p) => p.camera_matrix_at(r.temperature, r.tint),
                None => crate::color::mul_matrix(RGB_TO_PRO, source_metadata.matrix),
            };
            let neutral_pro = mul(to_pro, [1.; 3]);
            let shifted_pro = mul(to_pro, rel_cam);
            let gains = std::array::from_fn(|c| {
                if neutral_pro[c].abs() > 1e-6 {
                    (shifted_pro[c] / neutral_pro[c]).max(1e-4)
                } else {
                    1.
                }
            });
            let [inc_t, inc_n] = white_balance::rendered_controls(gains);
            r.incremental_temperature = inc_t;
            r.incremental_tint = inc_n;
        } else {
            r.incremental_temperature = 0.;
            r.incremental_tint = 0.;
        }
        r.wb = [1.; 3];
        r.temperature = 6500.;
        r.tint = 0.;
    }

    // Re-host the active look (already scaled by Profile Amount in `resolved()`) over
    // the Embedded rendered base profile so camera-specific RAW matrices and sensor
    // baseline exposures are not baked into a general sRGB LUT.
    let embedded = r.profile.as_ref().map_or_else(
        || CameraProfile::embedded(lut_meta),
        |p| p.over_embedded(lut_meta),
    );
    r.profile = Some(Arc::new(embedded));
    r.profile_amount = 1.;
    r.camera_exposure = 0.;

    // Omit spatial-only, lens-correction, and photo-specific operations that cannot
    // live in a point-wise 3D LUT. Preserve `r.hdr.sdr` as `Recipe::resolved` set it
    // (populated for HDR edits' SDR rendition, default when HDR is off).
    r.effects.clarity = 0.;
    r.effects.texture = 0.;
    r.effects.dehaze = 0.;
    r.effects.grain = 0.;
    r.effects.vignette = 0.;
    r.effects.lens_vignette = 0.;
    r.effects.defringe = [0.; 2];
    r.sharpening = 0.;
    r.noise_luma = 0.;
    r.noise_chroma = 0.;
    r.ai_denoise = Default::default();
    r.ai_upscale = Default::default();
    r.masks.clear();
    r.retouch.clear();
    r.red_eye = Default::default();
    r.filters.clear();
    r.negative = None;
    r.infrared_dust = Default::default();
    r.film_dust = Default::default();
    r.crop = [0., 0., 1., 1.];
    r.straighten = 0.;
    r.straighten_auto = None;
    r.transform = Default::default();
    r.upright = Default::default();
    r.rotation = 0;
    r.flip_x = false;
    r.flip_y = false;
    r.lens_builtin = false;
    r.lens_profile = false;
    r.lens_file_correction = false;
    point_color::without_visualization(&mut r.point_colors);
    r.hdr.enabled = false;

    r
}

fn sanitize_title(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len().min(MAX_TITLE_BYTES));
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch == '"' {
            continue;
        }
        // Collapse ASCII/Unicode whitespace (including `\n`, `\r`, `\t`) into a single
        // space before skipping other control characters so adjacent words stay separated.
        if ch.is_whitespace() {
            if !prev_space {
                if cleaned.len() + 1 > MAX_TITLE_BYTES {
                    break;
                }
                cleaned.push(' ');
                prev_space = true;
            }
            continue;
        }
        if ch.is_control() {
            continue;
        }
        if cleaned.len() + ch.len_utf8() > MAX_TITLE_BYTES {
            break;
        }
        cleaned.push(ch);
        prev_space = false;
    }
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        DEFAULT_TITLE.to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_profiles::film_looks;
    use crate::color::curve::ToneCurve;

    fn rendered_meta() -> Metadata {
        rendered_lut_metadata()
    }

    #[allow(clippy::approx_constant)]
    fn raw_meta() -> Metadata {
        let cam_xyz = [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ];
        // Camera RGB response to D65 white so as-shot WB sits at ~6500K, tint ~0.
        let d65_cam = mul(cam_xyz, [0.95047, 1.0, 1.08883]);
        let wb = [d65_cam[1] / d65_cam[0], 1.0, d65_cam[1] / d65_cam[2]];
        Metadata {
            width: 16,
            height: 16,
            make: "Fujifilm".into(),
            model: "X100VI".into(),
            source: Source::Raw,
            wb,
            daylight_wb: wb,
            cam_xyz,
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        }
    }

    #[test]
    fn header_format_and_title_sanitization() {
        let meta = rendered_meta();
        let recipe = Recipe::for_rendered(&meta);
        let cube = export_cube_lut(&recipe, &meta, 5, "  Classic \"Chrome\"\nLUT\tEdit  ").unwrap();
        let lines: Vec<&str> = cube.lines().collect();
        assert!(lines[0].starts_with("# Created by RAWmakase"));
        assert_eq!(lines[1], "TITLE \"Classic Chrome LUT Edit\"");
        assert_eq!(lines[2], "LUT_3D_SIZE 5");
        assert_eq!(lines[3], "DOMAIN_MIN 0.0 0.0 0.0");
        assert_eq!(lines[4], "DOMAIN_MAX 1.0 1.0 1.0");
        assert_eq!(lines[5], "");
        let data_lines = &lines[6..];
        assert_eq!(data_lines.len(), 5 * 5 * 5);
        for line in data_lines {
            let parts: Vec<f32> = line
                .split_whitespace()
                .map(|s| s.parse::<f32>().unwrap())
                .collect();
            assert_eq!(parts.len(), 3);
            assert!(
                parts
                    .iter()
                    .all(|v| v.is_finite() && (0. ..=1.).contains(v))
            );
        }

        // Round-trip through RAWmakase's own Adobe `.cube` 1.0 parser.
        let base_profile = CameraProfile::embedded(&meta);
        assert!(
            base_profile.with_cube_for_test(&cube).is_ok(),
            "Exported .cube must parse cleanly through RAWmakase's .cube parser"
        );

        // Multi-byte UTF-8 title stays within the Adobe .cube 250-byte line limit.
        let long_utf8 = "富士フィルム".repeat(40);
        let utf8_cube = export_cube_lut(&recipe, &meta, 2, &long_utf8).unwrap();
        let title_line = utf8_cube.lines().nth(1).unwrap();
        assert!(
            title_line.len() <= 250,
            "TITLE line exceeded 250 bytes: {} bytes",
            title_line.len()
        );

        // Manually mutated CubeLut.title is still sanitized on serialization.
        let mut lut = bake_cube_lut(&recipe, &meta, 2, "Safe").unwrap();
        lut.title = "Injected\"\nLUT_3D_SIZE 99".into();
        let serialized = lut.to_cube_string();
        assert_eq!(
            serialized.lines().nth(1).unwrap(),
            "TITLE \"Injected LUT_3D_SIZE 99\""
        );
        assert!(base_profile.with_cube_for_test(&serialized).is_ok());

        // Blank title falls back cleanly.
        let fallback = export_cube_lut(&recipe, &meta, 2, "  \"\"\n ").unwrap();
        assert!(fallback.contains("TITLE \"RAWmakase Look\""));
    }

    #[test]
    fn rejects_invalid_lut_sizes() {
        let meta = rendered_meta();
        let recipe = Recipe::for_rendered(&meta);
        assert!(bake_cube_lut(&recipe, &meta, 0, "Bad").is_err());
        assert!(bake_cube_lut(&recipe, &meta, 1, "Bad").is_err());
        assert!(bake_cube_lut(&recipe, &meta, 66, "Bad").is_err());
    }

    #[test]
    fn neutral_rendered_recipe_produces_red_fastest_identity_lattice() {
        let meta = rendered_meta();
        let recipe = Recipe::for_rendered(&meta);
        let size = 9u32;
        let lut = bake_cube_lut(&recipe, &meta, size, "Identity").unwrap();
        assert_eq!(lut.entries.len(), (size * size * size) as usize);

        let inv = 1. / (size - 1) as f32;
        let mut max_err = 0f32;
        for bi in 0..size as usize {
            for gi in 0..size as usize {
                for ri in 0..size as usize {
                    let expected = [ri as f32 * inv, gi as f32 * inv, bi as f32 * inv];
                    let got = lut.at(ri, gi, bi);
                    for c in 0..3 {
                        max_err = max_err.max((got[c] - expected[c]).abs());
                    }
                }
            }
        }
        assert!(
            max_err < 2e-3,
            "Neutral rendered recipe must produce an identity LUT, max error = {max_err}"
        );

        // Verify red-fastest ordering explicitly on the 2³ corners:
        // idx 1 is (R=1, G=0, B=0), idx 2 is (R=0, G=1, B=0), idx 4 is (R=0, G=0, B=1).
        let lut2 = bake_cube_lut(&recipe, &meta, 2, "Corners").unwrap();
        assert!(
            lut2.entries[1][0] > 0.99 && lut2.entries[1][1] < 0.01 && lut2.entries[1][2] < 0.01
        );
        assert!(
            lut2.entries[2][1] > 0.99 && lut2.entries[2][0] < 0.01 && lut2.entries[2][2] < 0.01
        );
        assert!(
            lut2.entries[4][2] > 0.99 && lut2.entries[4][0] < 0.01 && lut2.entries[4][1] < 0.01
        );
    }

    #[test]
    fn film_looks_and_look_amount_bake_faithfully() {
        let meta = rendered_meta();
        let looks = film_looks::listed_over_embedded(&meta);
        let classic_chrome = looks
            .iter()
            .find(|p| p.name == "Classic Chrome-ish")
            .cloned()
            .expect("Classic Chrome-ish look");
        let acros = looks
            .iter()
            .find(|p| p.name == "Acros-ish")
            .cloned()
            .expect("Acros-ish look");

        let neutral = bake_cube_lut(&Recipe::for_rendered(&meta), &meta, 9, "Neutral").unwrap();

        let mut cc_recipe = Recipe::for_rendered(&meta);
        cc_recipe.profile = Some(Arc::new(classic_chrome));
        cc_recipe.profile_amount = 1.0;
        let cc_100 = bake_cube_lut(&cc_recipe, &meta, 9, "Classic Chrome").unwrap();

        cc_recipe.profile_amount = 0.0;
        let cc_0 = bake_cube_lut(&cc_recipe, &meta, 9, "Classic Chrome 0%").unwrap();

        cc_recipe.profile_amount = 1.5;
        let cc_150 = bake_cube_lut(&cc_recipe, &meta, 9, "Classic Chrome 150%").unwrap();

        let diff = |a: &CubeLut, b: &CubeLut| -> f32 {
            a.entries
                .iter()
                .zip(&b.entries)
                .flat_map(|(x, y)| (0..3).map(move |c| (x[c] - y[c]).abs()))
                .fold(0f32, f32::max)
        };
        assert!(
            diff(&cc_100, &neutral) > 0.05,
            "Classic Chrome-ish must visibly transform colors"
        );
        assert!(
            diff(&cc_0, &neutral) < 5e-3,
            "Classic Chrome-ish at 0% amount must return near identity, got {}",
            diff(&cc_0, &neutral)
        );
        assert!(
            diff(&cc_150, &cc_100) > 0.01,
            "Classic Chrome-ish at 150% must differ from 100%"
        );

        // Acros-ish must output strictly neutral monochrome RGB across all lattice points.
        let mut acros_recipe = Recipe::for_rendered(&meta);
        acros_recipe.profile = Some(Arc::new(acros));
        let acros_lut = bake_cube_lut(&acros_recipe, &meta, 9, "Acros").unwrap();
        for [r, g, b] in &acros_lut.entries {
            assert!(
                (r - g).abs() < 1e-4 && (g - b).abs() < 1e-4,
                "Acros-ish must be monochrome, got [{r}, {g}, {b}]"
            );
        }
    }

    #[test]
    fn develop_adjustments_affect_lut_output_as_expected() {
        let meta = rendered_meta();
        let base_recipe = Recipe::for_rendered(&meta);
        let neutral = bake_cube_lut(&base_recipe, &meta, 9, "Neutral").unwrap();
        let mid = |lut: &CubeLut| lut.at(4, 4, 4);

        // Exposure +1 EV brightens mid-gray.
        let mut exp_r = base_recipe.clone();
        exp_r.exposure = 1.0;
        let exp_lut = bake_cube_lut(&exp_r, &meta, 9, "Exp").unwrap();
        assert!(mid(&exp_lut)[0] > mid(&neutral)[0] + 0.1);

        // Contrast +50 increases separation between darks and lights.
        let mut con_r = base_recipe.clone();
        con_r.contrast = 0.5;
        let con_lut = bake_cube_lut(&con_r, &meta, 9, "Contrast").unwrap();
        assert!(con_lut.at(2, 2, 2)[0] < neutral.at(2, 2, 2)[0]);
        assert!(con_lut.at(6, 6, 6)[0] > neutral.at(6, 6, 6)[0]);

        // Shadows +60 lifts darks; Highlights -60 pulls down brights.
        let mut sh_r = base_recipe.clone();
        sh_r.shadows = 0.6;
        let sh_lut = bake_cube_lut(&sh_r, &meta, 9, "Shadows").unwrap();
        assert!(
            sh_lut.at(1, 1, 1)[0] > neutral.at(1, 1, 1)[0] + 0.02,
            "Shadows +60 should lift darks: got {:?} vs {:?}",
            sh_lut.at(1, 1, 1),
            neutral.at(1, 1, 1)
        );

        let mut hi_r = base_recipe.clone();
        hi_r.highlights = -0.6;
        let hi_lut = bake_cube_lut(&hi_r, &meta, 9, "Highlights").unwrap();
        assert!(
            hi_lut.at(7, 7, 7)[0] < neutral.at(7, 7, 7)[0] - 0.02,
            "Highlights -60 should pull down brights: got {:?} vs {:?}",
            hi_lut.at(7, 7, 7),
            neutral.at(7, 7, 7)
        );

        // Whites & Blacks.
        let mut wb_tone = base_recipe.clone();
        wb_tone.blacks = 0.5;
        let bl_lut = bake_cube_lut(&wb_tone, &meta, 9, "Blacks").unwrap();
        assert!(bl_lut.at(1, 1, 1)[0] > neutral.at(1, 1, 1)[0]);

        // Rendered White Balance warming raises R above B on mid-gray.
        let mut warm_r = base_recipe.clone();
        warm_r.incremental_temperature = 50.;
        let warm_lut = bake_cube_lut(&warm_r, &meta, 9, "Warm").unwrap();
        let warm_mid = mid(&warm_lut);
        assert!(
            warm_mid[0] > warm_mid[2] + 0.05,
            "Warm WB should raise R over B: {warm_mid:?}"
        );

        // Tone curve & parametric curve.
        let mut curve_r = base_recipe.clone();
        curve_r.curve = ToneCurve {
            points: vec![[0., 0.1], [0.5, 0.6], [1., 0.9]],
            ..Default::default()
        };
        let curve_lut = bake_cube_lut(&curve_r, &meta, 9, "Curve").unwrap();
        assert!(curve_lut.at(0, 0, 0)[0] > 0.05);
        assert!(curve_lut.at(8, 8, 8)[0] < 0.95);

        // Saturation -100 desaturates saturated red to gray.
        let mut sat_r = base_recipe.clone();
        sat_r.saturation = -1.0;
        let sat_lut = bake_cube_lut(&sat_r, &meta, 9, "Desat").unwrap();
        let red_out = sat_lut.at(8, 0, 0);
        assert!(
            (red_out[0] - red_out[1]).abs() < 0.02 && (red_out[1] - red_out[2]).abs() < 0.02,
            "Saturation -100 must desaturate red: {red_out:?}"
        );

        // 8-band HSL shifts pure red's luminance/saturation.
        let mut hsl_r = base_recipe.clone();
        hsl_r.hsl[0][2] = -0.8;
        let hsl_lut = bake_cube_lut(&hsl_r, &meta, 9, "HSL").unwrap();
        assert!(hsl_lut.at(8, 1, 1)[0] < neutral.at(8, 1, 1)[0] - 0.05);

        // Color grading tints midtones/shadows.
        let mut grade_r = base_recipe.clone();
        grade_r.grading[0] = [0.6, 0.8, 0.]; // cool blue shadows
        let grade_lut = bake_cube_lut(&grade_r, &meta, 9, "Grade").unwrap();
        let dark = grade_lut.at(2, 2, 2);
        assert!(
            dark[2] > dark[0] + 0.02,
            "Blue shadow grading should tint shadows blue: {dark:?}"
        );

        // Camera Calibration shifts saturated primaries.
        let mut cal_r = base_recipe.clone();
        cal_r.effects.calibration[0][0] = 0.5;
        let cal_lut = bake_cube_lut(&cal_r, &meta, 9, "Calibration").unwrap();
        assert_ne!(cal_lut.at(7, 1, 1), neutral.at(7, 1, 1));

        // Spatial-only and lens-correction tools (including Defringe) are omitted and
        // leave the LUT identical to neutral.
        let mut spatial_r = base_recipe;
        spatial_r.effects.grain = 0.8;
        spatial_r.effects.vignette = -0.7;
        spatial_r.effects.texture = 0.6;
        spatial_r.effects.clarity = 0.5;
        spatial_r.effects.dehaze = 0.4;
        spatial_r.effects.defringe = [1.0, 1.0];
        let spatial_lut = bake_cube_lut(&spatial_r, &meta, 9, "Spatial").unwrap();
        assert_eq!(spatial_lut.entries, neutral.entries);
    }

    #[test]
    fn raw_recipe_projects_relative_wb_and_film_look_without_camera_matrix_bias() {
        let m = raw_meta();
        let mut raw_recipe = Recipe::for_metadata(&m);
        // As-shot RAW with RAWmakase Standard -> neutral identity LUT.
        let std_profile = crate::camera_profiles::open::standard(&m).unwrap();
        raw_recipe.choose_profile(Some(Arc::new(std_profile)), Some(&m));
        let neutral_raw = bake_cube_lut(&raw_recipe, &m, 5, "RAW Neutral").unwrap();
        let mid = neutral_raw.at(2, 2, 2);
        assert!(
            (mid[0] - 0.5).abs() < 5e-3 && (mid[0] - mid[2]).abs() < 5e-3,
            "As-shot RAW Standard should be neutral identity at mid-gray: {mid:?}"
        );

        // Warming RAW white balance must match the exact ProPhoto chromaticity shift
        // without double-applying `RGB_TO_PRO` (which attenuated R/G and shifted tint green).
        let mut warm_raw = raw_recipe.clone();
        warm_raw.temperature = 8500.;
        warm_raw.update_wb(&m);
        let warm_lut = bake_cube_lut(&warm_raw, &m, 5, "RAW Warm").unwrap();
        let warm_mid = warm_lut.at(2, 2, 2);
        let lut_pro = scene_from_rendered(mul(RGB_TO_PRO, warm_mid.map(srgb_decode)));

        // Compare against the direct linear ProPhoto WB shift through the profile's
        // camera matrix (`camera_matrix_at` already outputs linear ProPhoto RGB).
        let to_pro = warm_raw
            .profile
            .as_ref()
            .unwrap()
            .camera_matrix_at(warm_raw.temperature, warm_raw.tint);
        let g = warm_raw.wb[1];
        let expected_pro = mul(to_pro, [warm_raw.wb[0] / g, 1., warm_raw.wb[2] / g]);
        let lut_rg = (lut_pro[0] / lut_pro[1]).log2();
        let exp_rg = (expected_pro[0] / expected_pro[1]).log2();
        let lut_bg = (lut_pro[2] / lut_pro[1]).log2();
        let exp_bg = (expected_pro[2] / expected_pro[1]).log2();
        assert!(
            (lut_rg - exp_rg).abs() < 0.05 && (lut_bg - exp_bg).abs() < 0.05,
            "RAW WB projection drifted from ProPhoto target: got log2(R/G)={lut_rg:.3} (want {exp_rg:.3}), log2(B/G)={lut_bg:.3} (want {exp_bg:.3})"
        );
    }

    #[test]
    fn preserves_hdr_sdr_rendition_custom_dcp_tone_and_high_amount_looks() {
        let meta = rendered_meta();
        let neutral = bake_cube_lut(&Recipe::for_rendered(&meta), &meta, 5, "Neutral").unwrap();

        // 1. HDR edit with SDR rendition sliders preserves `hdr.sdr` in the SDR LUT.
        let mut hdr_r = Recipe::for_rendered(&meta);
        hdr_r.hdr.enabled = true;
        hdr_r.hdr.sdr.contrast = 0.5;
        hdr_r.hdr.sdr.brightness = 0.4;
        let hdr_lut = bake_cube_lut(&hdr_r, &meta, 5, "HDR SDR Rendition").unwrap();
        assert_ne!(
            hdr_lut.at(2, 2, 2),
            neutral.at(2, 2, 2),
            "HDR SDR rendition sliders must apply to the exported SDR LUT"
        );

        // 2. SDR DCP with a custom `ProfileToneCurve` preserves its tone curve
        // (`for_hdr_light` replaces the ACR3 default curve with a linear ramp while
        // keeping `DynamicRange::Standard`).
        let mut custom_dcp = CameraProfile::embedded(&meta).for_hdr_light();
        custom_dcp.name = "Custom Linear Tone".into();
        let mut dcp_r = Recipe::for_rendered(&meta);
        dcp_r.profile = Some(Arc::new(custom_dcp));
        let dcp_lut = bake_cube_lut(&dcp_r, &meta, 5, "Custom DCP").unwrap();
        assert!(
            (dcp_lut.at(1, 1, 1)[0] - neutral.at(1, 1, 1)[0]).abs() > 0.03,
            "Custom SDR DCP tone curve must change tones relative to default: got {:?} vs {:?}",
            dcp_lut.at(1, 1, 1),
            neutral.at(1, 1, 1)
        );

        // An HDR DCP's overrange-encoded `look` table and `tone` curve are NOT copied
        // onto the SDR Embedded base profile.
        let hdr_dcp = CameraProfile::embedded(&meta)
            .for_hdr_light()
            .with_test_hdr_tables()
            .as_hdr_for_test();
        let mut hdr_dcp_r = Recipe::for_rendered(&meta);
        hdr_dcp_r.profile = Some(Arc::new(hdr_dcp));
        let hdr_dcp_lut = bake_cube_lut(&hdr_dcp_r, &meta, 5, "HDR DCP").unwrap();
        assert_eq!(hdr_dcp_lut.entries, neutral.entries);

        // 3. Valid look with a high-range Table scaled by `profile_amount = 2.0` must
        // not fail post-`resolved()` static table validation.
        let base_look = film_looks::listed_over_embedded(&meta)
            .into_iter()
            .find(|p| p.name == "Classic Chrome-ish")
            .unwrap();
        let mut json = serde_json::to_value(&base_look).unwrap();
        // Valid before scaling (|200| <= 360), scales to 400 at profile_amount = 2.0.
        json["enhanced"]["table"]["data"][0][0] = serde_json::json!(200.0);
        let look_profile: CameraProfile = serde_json::from_value(json).unwrap();
        let mut high_amt_r = Recipe::for_rendered(&meta);
        high_amt_r.profile = Some(Arc::new(look_profile));
        high_amt_r.profile_amount = 2.0;
        assert!(
            bake_cube_lut(&high_amt_r, &meta, 3, "High Amount").is_ok(),
            "High profile_amount on a valid look table must bake without validation failure"
        );
    }

    #[test]
    fn cube_lut_clears_ai_upscale() {
        let meta = rendered_meta();
        let base = Recipe::for_rendered(&meta);
        let mut upscaled = base.clone();
        upscaled.switch_ai_upscale(true);
        let lut_base = bake_cube_lut(&base, &meta, 5, "Base").unwrap();
        let lut_up = bake_cube_lut(&upscaled, &meta, 5, "Upscale").unwrap();
        assert_eq!(lut_base.entries, lut_up.entries);
    }
}
