//! Serializable Develop parameter state and incremental JSON patch model for
//! the browser UI.
//!
//! All slider values are exchanged in familiar Lightroom UI units so the front
//! end stays thin and declarative:
//! - Exposure: `-5.0..=5.0` EV (valid up to `±8.0`)
//! - Tone, Presence, Vibrance, Saturation, Parametric Curve, HSL, Vignette Amount,
//!   Grading Balance & Luminance: `-100.0..=100.0`
//! - Grain Amount/Size/Roughness, Vignette Midpoint/Feather, Grading Saturation/Blending: `0.0..=100.0`
//! - Grading Hue: `0.0..=359.0` degrees
//! - RAW White Balance: `temperature` in `2000..=50000` K, `tint` in `-150..=150`
//! - Rendered White Balance: `temperature` & `tint` in `-100..=100`
use anyhow::Result;
use rawmakase_cancel::Cancel;
use rawmakase_engine::develop;
use rawmakase_model::{
    camera_data::{CameraImage, Metadata},
    color::curve::ToneCurve,
    model::{
        color_grading::{
            Region, hue_degrees, hue_from_degrees, luminance_from_percent, saturation_from_percent,
            whole_percent,
        },
        recipe::{EXPOSURE_LIMIT, Recipe, TEMPERATURE_MAX, TEMPERATURE_MIN, TINT_LIMIT},
    },
};
use serde::{Deserialize, Serialize};

/// One Color Grading wheel `[hue_deg, sat_pct, lum_pct]`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradingWheel {
    pub hue: f32,
    pub sat: f32,
    pub lum: f32,
}

impl GradingWheel {
    fn from_slice(raw: &[f32; 3]) -> Self {
        Self {
            hue: hue_degrees(raw[0]),
            sat: whole_percent(raw[1]),
            lum: whole_percent(raw[2]),
        }
    }

    fn apply_to(self, target: &mut [f32; 3]) {
        if let Some(h) = hue_from_degrees(self.hue) {
            target[0] = h;
        }
        if let Some(s) = saturation_from_percent(self.sat) {
            target[1] = s;
        }
        if let Some(l) = luminance_from_percent(self.lum) {
            target[2] = l;
        }
    }
}

/// Complete Color Grading state.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorGradingState {
    pub shadows: GradingWheel,
    pub midtones: GradingWheel,
    pub highlights: GradingWheel,
    pub global: GradingWheel,
    pub blending: f32,
    pub balance: f32,
}

/// Optional partial Color Grading patch.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorGradingPatch {
    pub shadows: Option<GradingWheel>,
    pub midtones: Option<GradingWheel>,
    pub highlights: Option<GradingWheel>,
    pub global: Option<GradingWheel>,
    pub blending: Option<f32>,
    pub balance: Option<f32>,
}

/// Point curves for Master RGB and individual R/G/B channels (`[[x, y], ...]` in `0..=1`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurvesState {
    pub master: Vec<[f32; 2]>,
    pub red: Vec<[f32; 2]>,
    pub green: Vec<[f32; 2]>,
    pub blue: Vec<[f32; 2]>,
}

/// Optional partial point-curve patch.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurvesPatch {
    pub master: Option<Vec<[f32; 2]>>,
    pub red: Option<Vec<[f32; 2]>>,
    pub green: Option<Vec<[f32; 2]>>,
    pub blue: Option<Vec<[f32; 2]>>,
}

/// Snapshot of every Develop control shown in the browser UI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamsState {
    pub wb_mode: String,
    pub temperature: f32,
    pub tint: f32,
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub vibrance: f32,
    pub saturation: f32,
    pub texture: f32,
    pub clarity: f32,
    pub dehaze: f32,
    pub parametric_shadows: f32,
    pub parametric_darks: f32,
    pub parametric_lights: f32,
    pub parametric_highlights: f32,
    pub curves: CurvesState,
    /// 8 color bands (Red, Orange, Yellow, Green, Aqua, Blue, Purple, Magenta), each `[hue, sat, lum]` in `-100..=100`.
    pub hsl: [[f32; 3]; 8],
    pub grading: ColorGradingState,
    pub grain_amount: f32,
    pub grain_size: f32,
    pub grain_roughness: f32,
    pub vignette_amount: f32,
    pub vignette_midpoint: f32,
    pub vignette_feather: f32,
    pub monochrome: bool,
}

impl ParamsState {
    /// Extracts UI-scaled Develop values from `recipe` and `metadata`.
    pub fn from_recipe(recipe: &Recipe, metadata: &Metadata) -> Self {
        let (temperature, tint) = if metadata.is_rendered() {
            (
                round_1(recipe.incremental_temperature),
                round_1(recipe.incremental_tint),
            )
        } else {
            (recipe.temperature.round(), recipe.tint.round())
        };
        let wb_mode = if recipe.auto_white_balance.is_some() {
            "auto"
        } else if is_as_shot(recipe, metadata) {
            "as_shot"
        } else {
            "custom"
        };
        let pct = |v: f32| (v * 100.).round() + 0.;
        let hsl = std::array::from_fn(|band| {
            [
                pct(recipe.hsl[band][0]),
                pct(recipe.hsl[band][1]),
                pct(recipe.hsl[band][2]),
            ]
        });
        Self {
            wb_mode: wb_mode.to_owned(),
            temperature,
            tint,
            exposure: round_2(recipe.exposure),
            contrast: pct(recipe.contrast),
            highlights: pct(recipe.highlights),
            shadows: pct(recipe.shadows),
            whites: pct(recipe.whites),
            blacks: pct(recipe.blacks),
            vibrance: pct(recipe.vibrance),
            saturation: pct(recipe.saturation),
            texture: pct(recipe.effects.texture),
            clarity: pct(recipe.effects.clarity),
            dehaze: pct(recipe.effects.dehaze),
            parametric_shadows: pct(recipe.effects.parametric[0]),
            parametric_darks: pct(recipe.effects.parametric[1]),
            parametric_lights: pct(recipe.effects.parametric[2]),
            parametric_highlights: pct(recipe.effects.parametric[3]),
            curves: CurvesState {
                master: recipe.curve.points.clone(),
                red: recipe.effects.channels[0].points.clone(),
                green: recipe.effects.channels[1].points.clone(),
                blue: recipe.effects.channels[2].points.clone(),
            },
            hsl,
            grading: ColorGradingState {
                shadows: GradingWheel::from_slice(Region::Shadows.grade(recipe)),
                midtones: GradingWheel::from_slice(Region::Midtones.grade(recipe)),
                highlights: GradingWheel::from_slice(Region::Highlights.grade(recipe)),
                global: GradingWheel::from_slice(Region::Global.grade(recipe)),
                blending: pct(recipe.effects.blending),
                balance: pct(recipe.effects.balance),
            },
            grain_amount: pct(recipe.effects.grain),
            grain_size: pct(recipe.effects.grain_size),
            grain_roughness: pct(recipe.effects.grain_roughness),
            vignette_amount: pct(recipe.effects.vignette),
            vignette_midpoint: pct(recipe.effects.vignette_midpoint),
            vignette_feather: pct(recipe.effects.vignette_feather),
            monochrome: recipe.effects.monochrome
                || rawmakase_model::model::recipe::is_monochrome(recipe.profile.as_deref()),
        }
    }
}

/// Incremental JSON patch sent by the browser UI.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamsPatch {
    /// When `false`, updates the recipe without pushing an Undo snapshot
    /// (used during continuous slider drags; release commits with `true`).
    pub record_history: Option<bool>,
    /// Optional one-shot action: `"auto_wb"` or `"auto_tone"`.
    pub action: Option<String>,
    /// White Balance mode: `"as_shot"`, `"auto"`, or `"custom"`.
    pub wb_mode: Option<String>,
    pub temperature: Option<f32>,
    pub tint: Option<f32>,
    pub exposure: Option<f32>,
    pub contrast: Option<f32>,
    pub highlights: Option<f32>,
    pub shadows: Option<f32>,
    pub whites: Option<f32>,
    pub blacks: Option<f32>,
    pub vibrance: Option<f32>,
    pub saturation: Option<f32>,
    pub texture: Option<f32>,
    pub clarity: Option<f32>,
    pub dehaze: Option<f32>,
    pub parametric_shadows: Option<f32>,
    pub parametric_darks: Option<f32>,
    pub parametric_lights: Option<f32>,
    pub parametric_highlights: Option<f32>,
    pub curves: Option<CurvesPatch>,
    /// Full 8-band HSL matrix `[hue, sat, lum]` in `-100..=100`.
    pub hsl: Option<[[f32; 3]; 8]>,
    /// Single HSL band patch `{ band: 0..8, channel: 0..3, value: -100..100 }`.
    pub hsl_entry: Option<HslEntryPatch>,
    pub grading: Option<ColorGradingPatch>,
    pub grain_amount: Option<f32>,
    pub grain_size: Option<f32>,
    pub grain_roughness: Option<f32>,
    pub vignette_amount: Option<f32>,
    pub vignette_midpoint: Option<f32>,
    pub vignette_feather: Option<f32>,
    pub monochrome: Option<bool>,
}

/// Patch for a single HSL slider without resending all 24 values.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct HslEntryPatch {
    pub band: usize,
    pub channel: usize,
    pub value: f32,
}

/// Applies `patch` to `recipe` against `image`.
pub fn apply_patch(recipe: &mut Recipe, patch: &ParamsPatch, image: &CameraImage) -> Result<()> {
    let m = &image.metadata;
    if let Some(action) = patch.action.as_deref() {
        match action {
            "auto_wb" => {
                *recipe = develop::auto_white_balance(image, recipe, Cancel::NEVER)?;
            }
            "auto_tone" => {
                *recipe = develop::auto_tone(image, recipe, Cancel::NEVER)?;
            }
            other => anyhow::bail!("Unknown Develop action: {other}"),
        }
    }

    if let Some(mode) = patch.wb_mode.as_deref() {
        match mode {
            "as_shot" => {
                recipe.reset_white_balance(m);
            }
            "auto" => {
                *recipe = develop::auto_white_balance(image, recipe, Cancel::NEVER)?;
            }
            "custom" => {
                recipe.auto_white_balance = None;
            }
            other => anyhow::bail!("Unknown white balance mode: {other}"),
        }
    }

    let mut wb_changed = false;
    if let Some(temp) = patch.temperature.filter(|v| v.is_finite()) {
        if m.is_rendered() {
            recipe.incremental_temperature = temp.clamp(-100., 100.);
        } else {
            recipe.temperature = temp.clamp(TEMPERATURE_MIN, TEMPERATURE_MAX);
        }
        recipe.auto_white_balance = None;
        wb_changed = true;
    }
    if let Some(tint) = patch.tint.filter(|v| v.is_finite()) {
        if m.is_rendered() {
            recipe.incremental_tint = tint.clamp(-100., 100.);
        } else {
            recipe.tint = tint.clamp(-TINT_LIMIT, TINT_LIMIT);
        }
        recipe.auto_white_balance = None;
        wb_changed = true;
    }
    if wb_changed {
        recipe.update_wb(m);
    }

    let signed_pct = |v: f32| (v / 100.).clamp(-1., 1.);
    let unit_pct = |v: f32| (v / 100.).clamp(0., 1.);

    if let Some(v) = patch.exposure.filter(|v| v.is_finite()) {
        recipe.exposure = v.clamp(-EXPOSURE_LIMIT, EXPOSURE_LIMIT);
    }
    if let Some(v) = patch.contrast.filter(|v| v.is_finite()) {
        recipe.contrast = signed_pct(v);
    }
    if let Some(v) = patch.highlights.filter(|v| v.is_finite()) {
        recipe.highlights = signed_pct(v);
    }
    if let Some(v) = patch.shadows.filter(|v| v.is_finite()) {
        recipe.shadows = signed_pct(v);
    }
    if let Some(v) = patch.whites.filter(|v| v.is_finite()) {
        recipe.whites = signed_pct(v);
    }
    if let Some(v) = patch.blacks.filter(|v| v.is_finite()) {
        recipe.blacks = signed_pct(v);
    }
    if let Some(v) = patch.vibrance.filter(|v| v.is_finite()) {
        recipe.vibrance = signed_pct(v);
    }
    if let Some(v) = patch.saturation.filter(|v| v.is_finite()) {
        recipe.saturation = signed_pct(v);
    }
    if let Some(v) = patch.texture.filter(|v| v.is_finite()) {
        recipe.effects.texture = signed_pct(v);
    }
    if let Some(v) = patch.clarity.filter(|v| v.is_finite()) {
        recipe.effects.clarity = signed_pct(v);
    }
    if let Some(v) = patch.dehaze.filter(|v| v.is_finite()) {
        recipe.effects.dehaze = signed_pct(v);
    }
    if let Some(v) = patch.parametric_shadows.filter(|v| v.is_finite()) {
        recipe.effects.parametric[0] = signed_pct(v);
    }
    if let Some(v) = patch.parametric_darks.filter(|v| v.is_finite()) {
        recipe.effects.parametric[1] = signed_pct(v);
    }
    if let Some(v) = patch.parametric_lights.filter(|v| v.is_finite()) {
        recipe.effects.parametric[2] = signed_pct(v);
    }
    if let Some(v) = patch.parametric_highlights.filter(|v| v.is_finite()) {
        recipe.effects.parametric[3] = signed_pct(v);
    }

    if let Some(curves) = &patch.curves {
        if let Some(pts) = &curves.master {
            recipe.curve = sanitize_curve(pts)?;
        }
        if let Some(pts) = &curves.red {
            recipe.effects.channels[0] = sanitize_curve(pts)?;
        }
        if let Some(pts) = &curves.green {
            recipe.effects.channels[1] = sanitize_curve(pts)?;
        }
        if let Some(pts) = &curves.blue {
            recipe.effects.channels[2] = sanitize_curve(pts)?;
        }
    }

    if let Some(hsl) = patch.hsl {
        for (dst_band, src_band) in recipe.hsl.iter_mut().zip(hsl.iter()) {
            for (dst, &src) in dst_band.iter_mut().zip(src_band.iter()) {
                if src.is_finite() {
                    *dst = signed_pct(src);
                }
            }
        }
    }
    if let Some(entry) = patch.hsl_entry
        && entry.band < 8
        && entry.channel < 3
        && entry.value.is_finite()
    {
        recipe.hsl[entry.band][entry.channel] = signed_pct(entry.value);
    }

    if let Some(grading) = patch.grading {
        if let Some(w) = grading.shadows {
            w.apply_to(Region::Shadows.grade_mut(recipe));
        }
        if let Some(w) = grading.midtones {
            w.apply_to(Region::Midtones.grade_mut(recipe));
        }
        if let Some(w) = grading.highlights {
            w.apply_to(Region::Highlights.grade_mut(recipe));
        }
        if let Some(w) = grading.global {
            w.apply_to(Region::Global.grade_mut(recipe));
        }
        if let Some(b) = grading.blending.filter(|v| v.is_finite()) {
            recipe.effects.blending = unit_pct(b);
        }
        if let Some(b) = grading.balance.filter(|v| v.is_finite()) {
            recipe.effects.balance = signed_pct(b);
        }
    }

    if let Some(v) = patch.grain_amount.filter(|v| v.is_finite()) {
        recipe.effects.grain = unit_pct(v);
    }
    if let Some(v) = patch.grain_size.filter(|v| v.is_finite()) {
        recipe.effects.grain_size = unit_pct(v);
    }
    if let Some(v) = patch.grain_roughness.filter(|v| v.is_finite()) {
        recipe.effects.grain_roughness = unit_pct(v);
    }
    if let Some(v) = patch.vignette_amount.filter(|v| v.is_finite()) {
        recipe.effects.vignette = signed_pct(v);
    }
    if let Some(v) = patch.vignette_midpoint.filter(|v| v.is_finite()) {
        recipe.effects.vignette_midpoint = unit_pct(v);
    }
    if let Some(v) = patch.vignette_feather.filter(|v| v.is_finite()) {
        recipe.effects.vignette_feather = unit_pct(v);
    }
    if let Some(mono) = patch.monochrome {
        recipe.effects.monochrome = mono;
    }

    recipe.validate()?;
    Ok(())
}

fn sanitize_curve(raw: &[[f32; 2]]) -> Result<ToneCurve> {
    let mut points: Vec<[f32; 2]> = raw
        .iter()
        .filter(|p| p[0].is_finite() && p[1].is_finite())
        .map(|p| [p[0].clamp(0., 1.), p[1].clamp(0., 1.)])
        .collect();
    points.sort_by(|a, b| a[0].total_cmp(&b[0]));
    // Deduplicate points closer than MIN_INPUT_SPACING.
    let mut deduped: Vec<[f32; 2]> = Vec::with_capacity(points.len().min(32));
    for pt in points {
        if let Some(last) = deduped.last_mut()
            && (pt[0] - last[0]).abs() < 0.001
        {
            *last = pt;
            continue;
        }
        if deduped.len() < 32 {
            deduped.push(pt);
        }
    }
    if deduped.len() < 2 {
        deduped = vec![[0., 0.], [1., 1.]];
    }
    let curve = ToneCurve {
        points: deduped,
        smooth: true,
        natural: true,
    };
    curve.validate()?;
    Ok(curve)
}

fn is_as_shot(recipe: &Recipe, metadata: &Metadata) -> bool {
    if metadata.is_rendered() {
        recipe.incremental_temperature.abs() < 1e-3 && recipe.incremental_tint.abs() < 1e-3
    } else {
        let mut baseline = recipe.clone();
        baseline.reset_white_balance(metadata);
        (recipe.temperature - baseline.temperature).abs() < 1.
            && (recipe.tint - baseline.tint).abs() < 1.
    }
}

fn round_1(v: f32) -> f32 {
    (v * 10.).round() / 10. + 0.
}

fn round_2(v: f32) -> f32 {
    (v * 100.).round() / 100. + 0.
}
