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
    color::curve::{TOP, ToneCurve},
    model::{
        color_grading::{
            Region, hue_degrees, hue_from_degrees, luminance_from_percent, saturation_from_percent,
            whole_percent,
        },
        effects::{Effects, VignetteStyle},
        orientation::{self, Mirror, QuarterTurn},
        panels::{Panel, PanelState},
        recipe::{
            EXPOSURE_LIMIT, ProfileCorrections, Recipe, TEMPERATURE_MAX, TEMPERATURE_MIN,
            TINT_LIMIT,
        },
    },
};
use serde::{Deserialize, Serialize};

/// Per-panel bypass switches (`true` = enabled, `false` = bypassed while preserving stored settings).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelSwitchesState {
    pub tone_curve: bool,
    pub color_mixer: bool,
    pub color_grading: bool,
    pub detail: bool,
    pub lens_corrections: bool,
    pub effects: bool,
}

impl Default for PanelSwitchesState {
    fn default() -> Self {
        Self {
            tone_curve: true,
            color_mixer: true,
            color_grading: true,
            detail: true,
            lens_corrections: true,
            effects: true,
        }
    }
}

impl PanelSwitchesState {
    fn from_recipe(recipe: &Recipe) -> Self {
        let on = |p: Panel| recipe.panels.state(p) == PanelState::On;
        Self {
            tone_curve: on(Panel::ToneCurve),
            color_mixer: on(Panel::ColorMixer),
            color_grading: on(Panel::ColorGrading),
            detail: on(Panel::Detail),
            lens_corrections: on(Panel::LensCorrections),
            effects: on(Panel::Effects),
        }
    }
}

/// Optional partial panel bypass patch.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelSwitchesPatch {
    pub tone_curve: Option<bool>,
    pub color_mixer: Option<bool>,
    pub color_grading: Option<bool>,
    pub detail: Option<bool>,
    pub lens_corrections: Option<bool>,
    pub effects: Option<bool>,
}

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

/// Point curves for Master RGB and individual R/G/B channels (`[[x, y], ...]`, black at 0
/// and white at 1; an HDR edit's can go on above white, to 500/255).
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
    pub vignette_roundness: f32,
    pub vignette_feather: f32,
    pub vignette_highlights: f32,
    pub vignette_style: String,
    pub sharpening: f32,
    pub sharpening_radius: f32,
    pub sharpening_detail: f32,
    pub sharpening_masking: f32,
    pub noise_luma: f32,
    pub noise_chroma: f32,
    pub lens_builtin: bool,
    pub lens_profile: bool,
    pub lens_ca: bool,
    pub lens_distortion: f32,
    pub lens_vignetting: f32,
    pub lens_manual_distortion: f32,
    pub lens_vignette: f32,
    /// Normalized crop box `[left, top, right, bottom]` in `0..=1`.
    pub crop: [f32; 4],
    /// Straighten angle in degrees (`-45..=45`).
    pub straighten: f32,
    /// Quarter-turns clockwise (`0..=3`).
    pub rotation: u8,
    pub flip_x: bool,
    pub flip_y: bool,
    pub monochrome: bool,
    pub panels: PanelSwitchesState,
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
            vignette_roundness: pct(recipe.effects.vignette_roundness),
            vignette_feather: pct(recipe.effects.vignette_feather),
            vignette_highlights: pct(recipe.effects.vignette_highlights),
            vignette_style: vignette_style_name(recipe.effects.vignette_style).to_owned(),
            sharpening: (recipe.sharpening * 150.).round() + 0.,
            sharpening_radius: round_1(recipe.sharpening_radius),
            sharpening_detail: pct(recipe.sharpening_detail),
            sharpening_masking: pct(recipe.sharpening_masking),
            noise_luma: pct(recipe.noise_luma),
            noise_chroma: pct(recipe.noise_chroma),
            lens_builtin: recipe.lens_builtin,
            lens_profile: recipe.lens_profile,
            lens_ca: recipe.lens_ca,
            lens_distortion: pct(recipe.lens_distortion),
            lens_vignetting: pct(recipe.lens_vignetting),
            lens_manual_distortion: pct(recipe.lens_manual_distortion),
            lens_vignette: pct(recipe.effects.lens_vignette),
            crop: recipe.crop,
            straighten: round_1(recipe.straighten),
            rotation: recipe.rotation,
            flip_x: recipe.flip_x,
            flip_y: recipe.flip_y,
            monochrome: recipe.effects.monochrome
                || rawmakase_model::model::recipe::is_monochrome(recipe.profile.as_deref()),
            panels: PanelSwitchesState::from_recipe(recipe),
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
    pub vignette_roundness: Option<f32>,
    pub vignette_feather: Option<f32>,
    pub vignette_highlights: Option<f32>,
    pub vignette_style: Option<String>,
    /// Sharpening Amount in Lightroom UI units (`0..=150`).
    pub sharpening: Option<f32>,
    /// Sharpening Radius in pixels (`0.5..=3.0`).
    pub sharpening_radius: Option<f32>,
    /// Sharpening Detail (`0..=100`).
    pub sharpening_detail: Option<f32>,
    /// Sharpening Masking (`0..=100`).
    pub sharpening_masking: Option<f32>,
    /// Luminance Noise Reduction (`0..=100`).
    pub noise_luma: Option<f32>,
    /// Color Noise Reduction (`0..=100`).
    pub noise_chroma: Option<f32>,
    pub lens_builtin: Option<bool>,
    pub lens_profile: Option<bool>,
    pub lens_ca: Option<bool>,
    /// Lens distortion scale (`0..=200`, default `100`).
    pub lens_distortion: Option<f32>,
    /// Lens vignetting scale (`0..=200`, default `100`).
    pub lens_vignetting: Option<f32>,
    /// Manual lens distortion (`-100..=100`, default `0`).
    pub lens_manual_distortion: Option<f32>,
    /// Manual lens vignetting (`-100..=100`, default `0`).
    pub lens_vignette: Option<f32>,
    /// Normalized crop box `[left, top, right, bottom]` in `0..=1`.
    pub crop: Option<[f32; 4]>,
    /// Straighten angle in degrees (`-45..=45`).
    pub straighten: Option<f32>,
    /// Quarter-turns clockwise (`0..=3`).
    pub rotation: Option<u8>,
    pub flip_x: Option<bool>,
    pub flip_y: Option<bool>,
    pub monochrome: Option<bool>,
    pub panels: Option<PanelSwitchesPatch>,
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
            "reset_basic" => {
                recipe.reset_white_balance(m);
                recipe.exposure = 0.;
                recipe.contrast = 0.;
                recipe.highlights = 0.;
                recipe.shadows = 0.;
                recipe.whites = 0.;
                recipe.blacks = 0.;
                recipe.vibrance = 0.;
                recipe.saturation = 0.;
            }
            "reset_presence" => {
                recipe.effects.texture = 0.;
                recipe.effects.clarity = 0.;
                recipe.effects.dehaze = 0.;
            }
            "reset_tone_curve" => {
                let d = Recipe::default();
                recipe.black_point = d.black_point;
                recipe.white_point = d.white_point;
                recipe.midtone = d.midtone;
                recipe.curve = d.curve;
                recipe.curve_saturation = d.curve_saturation;
                recipe.effects.channels = d.effects.channels;
                recipe.effects.parametric = d.effects.parametric;
                recipe.effects.splits = d.effects.splits;
                recipe.panels.set(Panel::ToneCurve, PanelState::On);
            }
            "reset_hsl" => {
                recipe.hsl = [[0.; 3]; 8];
                recipe.point_colors.clear();
                recipe.panels.set(Panel::ColorMixer, PanelState::On);
            }
            "reset_grading" => {
                recipe.grading = [[0.; 3]; 3];
                recipe.effects.global_grade = [0.; 3];
                recipe.effects.blending = Effects::default().blending;
                recipe.effects.balance = Effects::default().balance;
                recipe.panels.set(Panel::ColorGrading, PanelState::On);
            }
            "reset_detail" => {
                let d = if m.is_rendered() {
                    Recipe::for_new_rendered(m)
                } else {
                    let mut r = Recipe::for_metadata(m);
                    r.set_sharpening_defaults();
                    r.set_color_noise_defaults();
                    r
                };
                let ed = Effects::default();
                recipe.sharpening = d.sharpening;
                recipe.sharpening_radius = d.sharpening_radius;
                recipe.sharpening_detail = d.sharpening_detail;
                recipe.sharpening_masking = d.sharpening_masking;
                recipe.noise_luma = d.noise_luma;
                recipe.noise_chroma = d.noise_chroma;
                recipe.effects.luma_detail = ed.luma_detail;
                recipe.effects.luma_contrast = ed.luma_contrast;
                recipe.effects.chroma_detail = ed.chroma_detail;
                recipe.effects.chroma_smoothness = ed.chroma_smoothness;
                recipe.panels.set(Panel::Detail, PanelState::On);
            }
            "reset_lens" => {
                let d = Recipe::default();
                let ed = Effects::default();
                recipe.lens_builtin = m.lens.as_ref().is_none_or(|l| l.default_on);
                recipe.lens_file_correction = d.lens_file_correction;
                recipe.lens_profile = d.lens_profile;
                recipe.lens_profile_choice = d.lens_profile_choice;
                recipe.lens_ca = d.lens_ca;
                recipe.lens_distortion = d.lens_distortion;
                recipe.lens_vignetting = d.lens_vignetting;
                recipe.lens_manual_distortion = d.lens_manual_distortion;
                recipe.effects.lens_vignette = ed.lens_vignette;
                recipe.effects.lens_vignette_midpoint = ed.lens_vignette_midpoint;
                recipe.effects.defringe = ed.defringe;
                recipe.effects.defringe_ranges = ed.defringe_ranges;
                recipe.panels.set(Panel::LensCorrections, PanelState::On);
            }
            "reset_effects" => {
                recipe.effects.reset_post_crop();
                recipe.panels.set(Panel::Effects, PanelState::On);
            }
            "reset_crop" => orientation::reset_crop(recipe),
            "rotate_cw" => {
                orientation::turn(recipe, QuarterTurn::Right);
                ensure_min_crop(&mut recipe.crop);
            }
            "rotate_ccw" => {
                orientation::turn(recipe, QuarterTurn::Left);
                ensure_min_crop(&mut recipe.crop);
            }
            "flip_h" => {
                orientation::mirror(recipe, Mirror::Horizontal);
                ensure_min_crop(&mut recipe.crop);
            }
            "flip_v" => {
                orientation::mirror(recipe, Mirror::Vertical);
                ensure_min_crop(&mut recipe.crop);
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
    let mut touched_tone_curve = false;
    if let Some(v) = patch.parametric_shadows.filter(|v| v.is_finite()) {
        recipe.effects.parametric[0] = signed_pct(v);
        touched_tone_curve = true;
    }
    if let Some(v) = patch.parametric_darks.filter(|v| v.is_finite()) {
        recipe.effects.parametric[1] = signed_pct(v);
        touched_tone_curve = true;
    }
    if let Some(v) = patch.parametric_lights.filter(|v| v.is_finite()) {
        recipe.effects.parametric[2] = signed_pct(v);
        touched_tone_curve = true;
    }
    if let Some(v) = patch.parametric_highlights.filter(|v| v.is_finite()) {
        recipe.effects.parametric[3] = signed_pct(v);
        touched_tone_curve = true;
    }

    if let Some(curves) = &patch.curves {
        if let Some(pts) = &curves.master {
            recipe.curve = sanitize_curve(pts)?;
            touched_tone_curve = true;
        }
        if let Some(pts) = &curves.red {
            recipe.effects.channels[0] = sanitize_curve(pts)?;
            touched_tone_curve = true;
        }
        if let Some(pts) = &curves.green {
            recipe.effects.channels[1] = sanitize_curve(pts)?;
            touched_tone_curve = true;
        }
        if let Some(pts) = &curves.blue {
            recipe.effects.channels[2] = sanitize_curve(pts)?;
            touched_tone_curve = true;
        }
    }
    if touched_tone_curve {
        recipe.panels.set(Panel::ToneCurve, PanelState::On);
    }

    let mut touched_hsl = false;
    if let Some(hsl) = patch.hsl {
        for (dst_band, src_band) in recipe.hsl.iter_mut().zip(hsl.iter()) {
            for (dst, &src) in dst_band.iter_mut().zip(src_band.iter()) {
                if src.is_finite() {
                    *dst = signed_pct(src);
                    touched_hsl = true;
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
        touched_hsl = true;
    }
    if touched_hsl {
        recipe.panels.set(Panel::ColorMixer, PanelState::On);
    }

    if let Some(grading) = patch.grading {
        let mut touched_grading = false;
        if let Some(w) = grading.shadows {
            w.apply_to(Region::Shadows.grade_mut(recipe));
            touched_grading = true;
        }
        if let Some(w) = grading.midtones {
            w.apply_to(Region::Midtones.grade_mut(recipe));
            touched_grading = true;
        }
        if let Some(w) = grading.highlights {
            w.apply_to(Region::Highlights.grade_mut(recipe));
            touched_grading = true;
        }
        if let Some(w) = grading.global {
            w.apply_to(Region::Global.grade_mut(recipe));
            touched_grading = true;
        }
        if let Some(b) = grading.blending.filter(|v| v.is_finite()) {
            recipe.effects.blending = unit_pct(b);
            touched_grading = true;
        }
        if let Some(b) = grading.balance.filter(|v| v.is_finite()) {
            recipe.effects.balance = signed_pct(b);
            touched_grading = true;
        }
        if touched_grading {
            recipe.panels.set(Panel::ColorGrading, PanelState::On);
        }
    }

    let mut touched_effects = false;
    if let Some(v) = patch.grain_amount.filter(|v| v.is_finite()) {
        recipe.effects.grain = unit_pct(v);
        touched_effects = true;
    }
    if let Some(v) = patch.grain_size.filter(|v| v.is_finite()) {
        recipe.effects.grain_size = unit_pct(v);
        touched_effects = true;
    }
    if let Some(v) = patch.grain_roughness.filter(|v| v.is_finite()) {
        recipe.effects.grain_roughness = unit_pct(v);
        touched_effects = true;
    }
    if let Some(v) = patch.vignette_amount.filter(|v| v.is_finite()) {
        recipe.effects.vignette = signed_pct(v);
        touched_effects = true;
    }
    if let Some(v) = patch.vignette_midpoint.filter(|v| v.is_finite()) {
        recipe.effects.vignette_midpoint = unit_pct(v);
        touched_effects = true;
    }
    if let Some(v) = patch.vignette_roundness.filter(|v| v.is_finite()) {
        recipe.effects.vignette_roundness = signed_pct(v);
        touched_effects = true;
    }
    if let Some(v) = patch.vignette_feather.filter(|v| v.is_finite()) {
        recipe.effects.vignette_feather = unit_pct(v);
        touched_effects = true;
    }
    if let Some(v) = patch.vignette_highlights.filter(|v| v.is_finite()) {
        recipe.effects.vignette_highlights = unit_pct(v);
        touched_effects = true;
    }
    if let Some(style) = patch.vignette_style.as_deref() {
        recipe.effects.vignette_style = parse_vignette_style(style)?;
        touched_effects = true;
    }
    if touched_effects {
        recipe.panels.set(Panel::Effects, PanelState::On);
    }

    let mut touched_detail = false;
    if let Some(v) = patch.sharpening.filter(|v| v.is_finite()) {
        recipe.sharpening = (v / 150.).clamp(0., 1.);
        touched_detail = true;
    }
    if let Some(v) = patch.sharpening_radius.filter(|v| v.is_finite()) {
        recipe.sharpening_radius = v.clamp(0.5, 3.);
        touched_detail = true;
    }
    if let Some(v) = patch.sharpening_detail.filter(|v| v.is_finite()) {
        recipe.sharpening_detail = unit_pct(v);
        touched_detail = true;
    }
    if let Some(v) = patch.sharpening_masking.filter(|v| v.is_finite()) {
        recipe.sharpening_masking = unit_pct(v);
        touched_detail = true;
    }
    if let Some(v) = patch.noise_luma.filter(|v| v.is_finite()) {
        recipe.noise_luma = unit_pct(v);
        touched_detail = true;
    }
    if let Some(v) = patch.noise_chroma.filter(|v| v.is_finite()) {
        recipe.noise_chroma = unit_pct(v);
        touched_detail = true;
    }
    if touched_detail {
        recipe.panels.set(Panel::Detail, PanelState::On);
    }

    let mut touched_lens = false;
    if let Some(v) = patch.lens_profile {
        recipe.set_profile_corrections(
            m,
            if v {
                ProfileCorrections::On
            } else {
                ProfileCorrections::Off
            },
        );
        touched_lens = true;
    }
    if let Some(v) = patch.lens_builtin {
        recipe.lens_builtin = v;
        touched_lens = true;
    }
    if let Some(v) = patch.lens_ca {
        recipe.lens_ca = v;
        touched_lens = true;
    }
    if let Some(v) = patch.lens_distortion.filter(|v| v.is_finite()) {
        recipe.lens_distortion = (v / 100.).clamp(0., 2.);
        touched_lens = true;
    }
    if let Some(v) = patch.lens_vignetting.filter(|v| v.is_finite()) {
        recipe.lens_vignetting = (v / 100.).clamp(0., 2.);
        touched_lens = true;
    }
    if let Some(v) = patch.lens_manual_distortion.filter(|v| v.is_finite()) {
        recipe.lens_manual_distortion = signed_pct(v);
        touched_lens = true;
    }
    if let Some(v) = patch.lens_vignette.filter(|v| v.is_finite()) {
        recipe.effects.lens_vignette = signed_pct(v);
        touched_lens = true;
    }
    if touched_lens {
        recipe.panels.set(Panel::LensCorrections, PanelState::On);
    }

    if let Some(mut crop) = patch.crop
        && crop.iter().all(|v| v.is_finite())
    {
        clamp_crop(&mut crop);
        recipe.crop = crop;
    }
    if let Some(angle) = patch.straighten.filter(|v| v.is_finite()) {
        recipe.straighten = angle.clamp(-45., 45.);
        recipe.straighten_auto = None;
    }
    if let Some(rot) = patch.rotation {
        recipe.rotation = rot % 4;
    }
    if let Some(fx) = patch.flip_x {
        recipe.flip_x = fx;
    }
    if let Some(fy) = patch.flip_y {
        recipe.flip_y = fy;
    }

    if let Some(mono) = patch.monochrome {
        recipe.effects.monochrome = mono;
    }

    if let Some(panels) = patch.panels {
        let apply_switch = |r: &mut Recipe, panel: Panel, flag: Option<bool>| {
            if let Some(enabled) = flag {
                r.panels.set(
                    panel,
                    if enabled {
                        PanelState::On
                    } else {
                        PanelState::Off
                    },
                );
            }
        };
        apply_switch(recipe, Panel::ToneCurve, panels.tone_curve);
        apply_switch(recipe, Panel::ColorMixer, panels.color_mixer);
        apply_switch(recipe, Panel::ColorGrading, panels.color_grading);
        apply_switch(recipe, Panel::Detail, panels.detail);
        apply_switch(recipe, Panel::LensCorrections, panels.lens_corrections);
        apply_switch(recipe, Panel::Effects, panels.effects);
    }

    recipe.validate()?;
    Ok(())
}

fn ensure_min_crop(crop: &mut [f32; 4]) {
    let (left, right) = ensure_min_crop_span(crop[0], crop[2]);
    let (top, bottom) = ensure_min_crop_span(crop[1], crop[3]);
    *crop = [left, top, right, bottom];
}

fn ensure_min_crop_span(mut a: f32, mut b: f32) -> (f32, f32) {
    let lo = *Recipe::CROP_RANGE.start();
    let hi = *Recipe::CROP_RANGE.end();
    a = a.clamp(lo, hi - Recipe::MIN_CROP_SIZE);
    b = b.clamp(a, hi);
    if b - a >= Recipe::MIN_CROP_SIZE {
        return (a, b);
    }
    // Keep crops already inside 0..=1 within 0..=1 when nudging past f32 rounding.
    let (lower, upper) = if a >= 0. && b <= 1. {
        (0., 1.)
    } else {
        (lo, hi)
    };
    while b - a < Recipe::MIN_CROP_SIZE {
        if b < upper {
            b = b.next_up().min(upper);
        } else {
            a = a.next_down().max(lower);
        }
    }
    (a, b)
}

fn clamp_crop(crop: &mut [f32; 4]) {
    let (left, right) = clamp_crop_span(crop[0], crop[2]);
    let (top, bottom) = clamp_crop_span(crop[1], crop[3]);
    *crop = [left, top, right, bottom];
}

fn clamp_crop_span(start: f32, end: f32) -> (f32, f32) {
    let mut a = start.clamp(0., 1. - Recipe::MIN_CROP_SIZE);
    let mut b = end.clamp(a + Recipe::MIN_CROP_SIZE, 1.);
    // Guard against IEEE-754 f32 rounding where `(a + MIN_CROP_SIZE) - a < MIN_CROP_SIZE`
    // or `1.0 - (1.0 - MIN_CROP_SIZE) < MIN_CROP_SIZE`.
    while b - a < Recipe::MIN_CROP_SIZE {
        if b < 1. {
            b = b.next_up().min(1.);
        } else {
            a = a.next_down().max(0.);
        }
    }
    (a, b)
}

fn vignette_style_name(style: VignetteStyle) -> &'static str {
    match style {
        VignetteStyle::HighlightPriority => "highlight_priority",
        VignetteStyle::ColorPriority => "color_priority",
        VignetteStyle::PaintOverlay => "paint_overlay",
    }
}

fn parse_vignette_style(name: &str) -> Result<VignetteStyle> {
    match name {
        "highlight_priority" => Ok(VignetteStyle::HighlightPriority),
        "color_priority" => Ok(VignetteStyle::ColorPriority),
        "paint_overlay" => Ok(VignetteStyle::PaintOverlay),
        other => anyhow::bail!("Unknown vignette style: {other}"),
    }
}

fn sanitize_curve(raw: &[[f32; 2]]) -> Result<ToneCurve> {
    let mut points: Vec<[f32; 2]> = raw
        .iter()
        .filter(|p| p[0].is_finite() && p[1].is_finite())
        .map(|p| p.map(|v| v.clamp(0., TOP)))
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
    curve.validate_extended()?;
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
