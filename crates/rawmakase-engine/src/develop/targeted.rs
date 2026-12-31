//! Lightroom's Targeted Adjustment Tool: dragging up or down on the photo moves the
//! sliders that change the color under the pointer. The color is sampled where each
//! control sees it (`quality::targeted_sample`), not from the screen, and a drag is
//! shared among the sliders as the render weighs them for that color:
//!
//! - Tone Curve: the parametric region the pixel's curve input falls in, or a
//!   control point on the active point curve (RGB, Red, Green or Blue).
//! - Color Mixer: each band's smoothstep hue weight (`hsl_band_weights`) at that
//!   color's linear ProPhoto HSV hue (zero for neutrals).
//! - The black & white mix: the two bands either side of the color's Oklab hue, as
//!   the render interpolates them.
//!
//! The band most involved moves with the pointer and the others in proportion.
use crate::color::curve::{Inserted, ToneCurve};
use crate::develop::effects::EffectsRendering;
use crate::model::panels::{Panel, PanelState};
use crate::model::recipe::Recipe;

/// The Color Mixer's bands, in slider order.
pub const BANDS: [&str; 8] = [
    "Red", "Orange", "Yellow", "Green", "Aqua", "Blue", "Purple", "Magenta",
];
/// The parametric curve's regions, in slider order.
pub const REGIONS: [&str; 4] = ["Shadows", "Darks", "Lights", "Highlights"];

/// Slider units (−1..=1) a drag moves the most involved slider by, per point of
/// pointer travel: 250 points take it from 0 to 100.
pub const DRAG_RATE: f32 = 1. / 250.;

/// The point curve channel names, in selector order.
pub const CURVE_CHANNELS: [&str; 4] = ["RGB", "Red", "Green", "Blue"];

/// Which curve in the Tone Curve panel is active.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveMode {
    /// The four-region parametric curve.
    Parametric,
    /// A point curve: 0 is RGB, 1–3 are Red, Green and Blue.
    Point(usize),
}

/// What the tool adjusts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The Tone Curve panel's active curve (parametric or point).
    ToneCurve,
    /// One of the Color Mixer's HSL slider sets.
    Hsl(HslChannel),
    /// The black & white mix.
    BlackWhite,
}

/// The Color Mixer's Hue, Saturation and Luminance sliders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HslChannel {
    Hue,
    Saturation,
    Luminance,
}
impl HslChannel {
    pub const ALL: [Self; 3] = [Self::Hue, Self::Saturation, Self::Luminance];
    /// Its place in a band's `[hue, saturation, luminance]`.
    pub fn index(self) -> usize {
        self as usize
    }
    pub fn name(self) -> &'static str {
        ["Hue", "Saturation", "Luminance"][self.index()]
    }
}

/// A pixel as the controls the tool drives see it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetSample {
    /// The parametric curve's input luma, 0–1 over its axis.
    pub tone: f32,
    /// Encoded ProPhoto RGB entering the tone curves, 0–1, or above 1 for an HDR edit's
    /// light above white.
    pub curve_input: [f32; 3],
    /// How far the tone curves' axes go for the photo ([`Recipe::curve_top`]).
    pub curve_top: f32,
    /// Linear ProPhoto RGB where the color mixer works.
    pub mixer: [f32; 3],
    /// Oklab where the black & white mix takes the hue.
    pub color: [f32; 3],
}

/// The Rec. 601 luma of an encoded RGB triple (0–1), as the tone curves use it.
pub fn curve_luma(rgb: [f32; 3]) -> f32 {
    luma(rgb, 1.)
}
/// [`curve_luma`] of a triple within 0–`top`.
fn luma([r, g, b]: [f32; 3], top: f32) -> f32 {
    (0.299 * r + 0.587 * g + 0.114 * b).clamp(0., top)
}

/// The input coordinate of a pixel on `mode`, given its encoded ProPhoto RGB entering
/// the tone curves (`curve_input`), the current [`Recipe`] and how far the curves' axes go
/// (`top`, [`Recipe::curve_top`]): 0–`top` on a point curve, and 0–1 over the parametric
/// curve's whole axis.
pub fn curve_input_value(curve_input: [f32; 3], mode: CurveMode, r: &Recipe, top: f32) -> f32 {
    match mode {
        CurveMode::Parametric => luma(curve_input, top) / top,
        CurveMode::Point(channel) => {
            let (rgb, channels) = super::pipeline::point_curve_inputs(curve_input, r, top > 1.);
            if channel == 0 {
                luma(rgb, top)
            } else {
                channels[(channel - 1).min(2)].clamp(0., top)
            }
        }
    }
}

/// The input coordinate (0–1) of a pixel on a mask's point curve `channel`
/// (`0` = RGB, `1..=3` = Red, Green, Blue), given its encoded ProPhoto RGB
/// entering `mask`'s local curve (`PixelOutput::LocalCurveInput`).
pub fn local_curve_input_value(
    enc_pro: [f32; 3],
    channel: usize,
    mask: &crate::model::masks::MaskGroup,
) -> f32 {
    let q = enc_pro.map(|v| v.clamp(0., 1.));
    if channel == 0 {
        return curve_luma(q);
    }
    let after_master = if mask.amount > 0. && !mask.curves.master.is_identity() {
        let lut = super::masks::local::scale_curve_lut(&mask.curves.master, mask.amount);
        crate::color::curve::apply_master(
            q,
            |x| lut.evaluate(x),
            mask.curves.refine_saturation.clamp(0., 1.),
        )
    } else {
        q
    };
    after_master[(channel - 1).min(2)].clamp(0., 1.)
}

/// How close (in 0–1 input units) a targeted click on a point curve must be to
/// an existing control point to drag that point rather than add a new one.
const POINT_SNAP_DISTANCE: f32 = 5. / 255.;

/// The point curve of `channel` (0 is RGB, 1–3 are Red, Green and Blue).
fn point_curve(r: &Recipe, channel: usize) -> &ToneCurve {
    match channel {
        0 => &r.curve,
        c => &r.effects.channels[(c - 1).min(2)],
    }
}

/// Mutable reference to the point curve of `channel` (0 is RGB, 1–3 are Red,
/// Green and Blue).
fn point_curve_mut(r: &mut Recipe, channel: usize) -> &mut ToneCurve {
    match channel {
        0 => &mut r.curve,
        c => &mut r.effects.channels[(c - 1).min(2)],
    }
}

/// A targeted adjustment drag on a point curve (RGB, Red, Green or Blue):
/// moves one control point vertically from its starting output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointCurveDrag {
    /// 0 is RGB, 1–3 are Red, Green and Blue.
    pub channel: usize,
    /// Input coordinate of the dragged point, 0–`top`.
    pub input: f32,
    /// Output coordinate of the dragged point before this drag.
    pub start_output: f32,
    /// Index of the point in the curve while this drag is applied.
    pub point_index: usize,
    /// Whether this drag inserts a new point (rather than moving an existing one).
    pub added: bool,
    /// How far the curve's axes go ([`TargetSample::curve_top`]).
    pub top: f32,
}

impl PointCurveDrag {
    /// Resolves which point on `channel` a drag at `sample` moves, starting from
    /// `start`: the nearest point within [`POINT_SNAP_DISTANCE`], or a new one.
    /// None when there is no point that near and the curve already holds
    /// [`MAX_POINTS`](crate::color::curve::MAX_POINTS), so a point elsewhere on
    /// the curve doesn't move instead.
    pub fn new(channel: usize, sample: &TargetSample, start: &Recipe) -> Option<Self> {
        let channel = channel.min(3);
        let top = sample.curve_top;
        let raw_x = curve_input_value(sample.curve_input, CurveMode::Point(channel), start, top);
        let start_curve = point_curve(start, channel);
        let snap = |v: f32| {
            let v = v.clamp(0., top);
            if start_curve.natural {
                (v * 255.).round() / 255.
            } else {
                v
            }
        };
        let x = snap(raw_x);
        if let Some((i, pt)) = start_curve
            .points
            .iter()
            .enumerate()
            .filter(|(_, p)| p[0] <= top && (p[0] - x).abs() <= POINT_SNAP_DISTANCE)
            .min_by(|(_, a), (_, b)| (a[0] - x).abs().total_cmp(&(b[0] - x).abs()))
        {
            return Some(Self {
                channel,
                input: pt[0],
                // One above white lies at white where the curve is cut there.
                start_output: pt[1].min(top),
                point_index: i,
                added: false,
                top,
            });
        }
        let start_output = snap(start_curve.evaluate_to(x, top));
        let mut probe = start_curve.clone();
        match probe.insert_to([x, start_output], top) {
            Inserted::Added(i) => Some(Self {
                channel,
                input: x,
                start_output,
                point_index: i,
                added: true,
                top,
            }),
            // Past the axis, just beyond white: out of reach here.
            Inserted::Existing(i) if start_curve.points[i][0] > top => None,
            Inserted::Existing(i) => Some(Self {
                channel,
                input: start_curve.points[i][0],
                start_output: start_curve.points[i][1].min(top),
                point_index: i,
                added: false,
                top,
            }),
            Inserted::Full(_) => None,
        }
    }

    /// Sets the dragged channel's point curve to `start`'s with the target point
    /// moved vertically by `amount` (0–1 output units), and turns the Tone Curve
    /// panel on when the curve changes. With no change, the curve and panel are
    /// `start`'s.
    pub fn apply(&self, start: &Recipe, amount: f32, r: &mut Recipe) {
        let start_curve = point_curve(start, self.channel);
        // A natural curve's outputs move in 1/255 steps.
        let snap = |v: f32| {
            if start_curve.natural {
                (v * 255.).round() / 255.
            } else {
                v
            }
        };
        let top = self.top;
        let y = snap((self.start_output + amount).clamp(0., top));
        // Back where it started (or not moved yet): the curve and the panel as
        // they were. Moving a point would turn the panel on and make a legacy
        // straight-segment curve smooth, which would be an edit nobody made. A
        // point between steps (0.5, say) counts as unmoved on the step it rounds
        // to, so the snap alone doesn't move it.
        if (y - snap(self.start_output)).abs() < 1e-6 {
            *point_curve_mut(r, self.channel) = start_curve.clone();
            r.panels
                .set(Panel::ToneCurve, start.panels.state(Panel::ToneCurve));
            return;
        }
        r.panels.set(Panel::ToneCurve, PanelState::On);
        let mut curve = start_curve.clone();
        if self.added {
            curve.insert_to([self.input, self.start_output], top);
        }
        curve.move_point_to(self.point_index, [self.input, y], top);
        *point_curve_mut(r, self.channel) = curve;
    }

    /// The History step for a drag that left `r`.
    pub fn step(&self, r: &Recipe) -> (String, String) {
        let name = CURVE_CHANNELS[self.channel.min(3)];
        let pt = point_curve(r, self.channel)
            .points
            .get(self.point_index)
            .copied()
            .unwrap_or([self.input, self.start_output]);
        (
            "Point Curve".to_owned(),
            format!("{name} {:.0} → {:.0}", pt[0] * 255., pt[1] * 255.),
        )
    }
}

/// How a targeted adjustment drag moves its controls once the sample is in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TargetAction {
    /// Slider weights: parametric regions, Color Mixer HSL, or B&W mix.
    Sliders(TargetWeights),
    /// A single control point on a point curve (RGB, Red, Green or Blue).
    PointCurve(PointCurveDrag),
    /// Nothing: the point curve is full and no point is near the sample.
    CurveFull,
}

impl TargetAction {
    /// Resolves how a drag for `target` (with `curve_mode` active in the Tone
    /// Curve panel) moves controls at `sample`, starting from `r`.
    pub fn new(target: Target, curve_mode: CurveMode, sample: &TargetSample, r: &Recipe) -> Self {
        match (target, curve_mode) {
            (Target::ToneCurve, CurveMode::Point(channel)) => {
                PointCurveDrag::new(channel, sample, r).map_or(Self::CurveFull, Self::PointCurve)
            }
            _ => Self::Sliders(TargetWeights::new(target, sample, r)),
        }
    }

    /// Whether the drag would move nothing.
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Sliders(w) => w.is_empty(),
            Self::PointCurve(_) => false,
            Self::CurveFull => true,
        }
    }

    /// Applies `amount` from `start` into `r`.
    pub fn apply(&self, start: &Recipe, amount: f32, r: &mut Recipe) {
        match self {
            Self::Sliders(w) => w.apply(start, amount, r),
            Self::PointCurve(p) => p.apply(start, amount, r),
            Self::CurveFull => {}
        }
    }

    /// The History step for a drag that left `r`.
    pub fn step(&self, r: &Recipe) -> (String, String) {
        match self {
            Self::Sliders(w) => w.step(r),
            Self::PointCurve(p) => p.step(r),
            Self::CurveFull => (String::new(), String::new()),
        }
    }

    /// The slider weights, if this drag drives sliders.
    pub fn weights(&self) -> Option<&TargetWeights> {
        match self {
            Self::Sliders(w) if !w.is_empty() => Some(w),
            _ => None,
        }
    }

    /// The point curve drag, if this drag drives a point curve.
    pub fn point_curve(&self) -> Option<PointCurveDrag> {
        match self {
            Self::PointCurve(p) => Some(*p),
            Self::Sliders(_) | Self::CurveFull => None,
        }
    }
}

/// Below this Oklab chroma a color has no hue to speak of, and the color controls
/// change it little: the tool leaves such colors alone.
const NEUTRAL_CHROMA: f32 = 0.01;
/// The same for the measured mixer, as HSV saturation of its linear ProPhoto input.
const NEUTRAL_SATURATION: f32 = 0.02;
/// Bands changing a color less than this share of the most involved band are left
/// alone, so measurement noise in unrelated bands doesn't move them.
const MIN_SHARE: f32 = 0.1;

/// How a drag is shared among the target's sliders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetWeights {
    pub target: Target,
    /// Each slider's share of the drag, the largest 1; regions use the first four.
    pub shares: [f32; 8],
}

impl TargetWeights {
    /// The shares for `sample`, rendered with `r`.
    pub fn new(target: Target, sample: &TargetSample, r: &Recipe) -> Self {
        // Neutral where the shares come from: the measured mixer's input, or the
        // Oklab color the hue weights take.
        let neutral = if matches!(target, Target::Hsl(_)) {
            let max = sample.mixer.into_iter().fold(0f32, f32::max);
            let min = sample.mixer.into_iter().fold(f32::INFINITY, f32::min);
            max <= 1e-6 || (max - min) / max < NEUTRAL_SATURATION
        } else {
            sample.color[1].hypot(sample.color[2]) < NEUTRAL_CHROMA
        };
        let shares = match target {
            Target::Hsl(_) | Target::BlackWhite if neutral => [0.; 8],
            Target::ToneCurve => {
                let mut shares = [0.; 8];
                shares[r.effects.parametric_region(sample.tone)] = 1.;
                shares
            }
            Target::Hsl(channel) => normalized(super::color_mixer::band_responses(
                sample.mixer,
                channel.index(),
            )),
            Target::BlackWhite => hue_shares(sample.color),
        };
        Self { target, shares }
    }
    /// Whether the drag would move nothing: a neutral color, or black.
    pub fn is_empty(&self) -> bool {
        self.shares.iter().all(|s| *s == 0.)
    }
    /// Sets the sliders to `start`'s moved by `amount` (slider units, −1..=1) times
    /// each share, within their range, and turns their panel on.
    pub fn apply(&self, start: &Recipe, amount: f32, r: &mut Recipe) {
        // A change in a panel that is off turns it on, as a slider's does.
        let panel = match self.target {
            Target::ToneCurve => Panel::ToneCurve,
            Target::Hsl(_) => Panel::ColorMixer,
            Target::BlackWhite => Panel::BlackWhiteMix,
        };
        r.panels.set(panel, PanelState::On);
        let moved = |from: f32, share: f32| (from + amount * share).clamp(-1., 1.);
        match self.target {
            Target::ToneCurve => {
                for i in 0..4 {
                    if self.shares[i] > 0. {
                        r.effects.parametric[i] =
                            moved(start.effects.parametric[i], self.shares[i]);
                    }
                }
            }
            Target::Hsl(channel) => {
                let c = channel.index();
                for (band, share) in self.shares.iter().enumerate() {
                    if *share > 0. {
                        r.hsl[band][c] = moved(start.hsl[band][c], *share);
                    }
                }
            }
            Target::BlackWhite => {
                for (band, share) in self.shares.iter().enumerate() {
                    if *share > 0. {
                        r.effects.gray_mix[band] = moved(start.effects.gray_mix[band], *share);
                    }
                }
            }
        }
    }
    /// The History step for a drag that left `r`: the most involved slider and its
    /// value, as the slider itself names it ("Orange Saturation", "+12").
    pub fn step(&self, r: &Recipe) -> (String, String) {
        let main = (0..8)
            .max_by(|a, b| self.shares[*a].total_cmp(&self.shares[*b]))
            .unwrap_or(0);
        let (name, value) = match self.target {
            Target::ToneCurve => (
                format!("Region {}", REGIONS[main.min(3)]),
                r.effects.parametric[main.min(3)],
            ),
            Target::Hsl(channel) => (
                format!("{} {}", BANDS[main], channel.name()),
                r.hsl[main][channel.index()],
            ),
            Target::BlackWhite => (
                format!("Black & White Mix {}", BANDS[main]),
                r.effects.gray_mix[main],
            ),
        };
        (name, format!("{:+.0}", value * 100.))
    }
}

/// The bands either side of the Oklab `color`'s hue, weighted as the render
/// interpolates them.
fn hue_shares(color: [f32; 3]) -> [f32; 8] {
    let hue = color[2].atan2(color[1]).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
    normalized(super::pipeline::hue_weights(hue))
}

/// `weights` scaled so the largest is 1, with those under [`MIN_SHARE`] of it
/// dropped; none when every weight is (nearly) zero.
fn normalized(weights: [f32; 8]) -> [f32; 8] {
    let max = weights.iter().copied().fold(0f32, f32::max);
    if max < 1e-4 {
        return [0.; 8];
    }
    weights.map(|w| if w / max < MIN_SHARE { 0. } else { w / max })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::curve::MAX_POINTS;

    /// An Oklab color of `hue` (turns) and `chroma` at lightness 0.6.
    fn oklab(hue: f32, chroma: f32) -> [f32; 3] {
        let a = hue * std::f32::consts::TAU;
        [0.6, a.cos() * chroma, a.sin() * chroma]
    }

    fn sample(color: [f32; 3]) -> TargetSample {
        TargetSample {
            tone: 0.5,
            curve_input: [0.5; 3],
            curve_top: 1.,
            mixer: [0.5; 3],
            color,
        }
    }

    #[test]
    fn black_and_white_shares_follow_the_mixs_hue_weights() {
        let r = Recipe::default();
        // Between the orange and yellow centres (0.151 and 0.305), a third of the way.
        let hue = 0.151 + (0.305 - 0.151) / 3.;
        let w = TargetWeights::new(Target::BlackWhite, &sample(oklab(hue, 0.1)), &r);
        let weights = super::super::pipeline::hue_weights(hue);
        assert!((weights[1] - 2. / 3.).abs() < 1e-4, "{weights:?}");
        assert!((w.shares[1] - 1.).abs() < 1e-6, "{:?}", w.shares);
        assert!(
            (w.shares[2] - weights[2] / weights[1]).abs() < 1e-5,
            "{:?}",
            w.shares
        );
        assert!(
            w.shares
                .iter()
                .enumerate()
                .all(|(i, s)| i == 1 || i == 2 || *s == 0.)
        );
        // A neutral has no hue: nothing moves.
        assert!(TargetWeights::new(Target::BlackWhite, &sample(oklab(hue, 0.002)), &r).is_empty());
    }

    #[test]
    fn a_drag_moves_the_main_band_fully_and_the_other_in_proportion() {
        let mut start = Recipe::default();
        start.effects.gray_mix[1] = 0.2;
        let hue = 0.151 + (0.305 - 0.151) / 3.;
        let w = TargetWeights::new(Target::BlackWhite, &sample(oklab(hue, 0.1)), &start);
        let mut r = start.clone();
        w.apply(&start, 0.3, &mut r);
        assert!((r.effects.gray_mix[1] - 0.5).abs() < 1e-6);
        assert!((r.effects.gray_mix[2] - 0.3 * w.shares[2]).abs() < 1e-6);
        assert_eq!(r.effects.gray_mix[0], 0.);
        assert_eq!(
            w.step(&r),
            ("Black & White Mix Orange".to_string(), "+50".to_string())
        );
        // Sliders stop at their ends.
        w.apply(&start, 5., &mut r);
        assert_eq!(r.effects.gray_mix[1], 1.);
    }

    #[test]
    fn the_tone_curve_moves_the_region_the_sample_falls_in() {
        let mut r = Recipe::default();
        r.effects.splits = [0.2, 0.5, 0.8];
        for (tone, region) in [(0.1, 0), (0.3, 1), (0.6, 2), (0.9, 3)] {
            let s = TargetSample {
                tone,
                ..sample([0.6, 0., 0.])
            };
            let w = TargetWeights::new(Target::ToneCurve, &s, &r);
            let mut moved = r.clone();
            w.apply(&r, -0.25, &mut moved);
            let mut expected = [0.; 4];
            expected[region] = -0.25;
            assert_eq!(moved.effects.parametric, expected, "tone {tone}");
            assert_eq!(w.step(&moved).0, format!("Region {}", REGIONS[region]));
        }
    }

    #[test]
    fn shares_rank_bands_by_how_much_they_change_the_color() {
        // A skin tone, in linear ProPhoto RGB as the measured mixer sees it.
        let skin = [0.42, 0.30, 0.22];
        let r = Recipe::default();
        let pro_to_rgb = |p| crate::color::mul(crate::camera_profiles::PRO_TO_RGB, p);
        for channel in HslChannel::ALL {
            let w = TargetWeights::new(
                Target::Hsl(channel),
                &TargetSample {
                    mixer: skin,
                    ..sample(oklab(0.15, 0.08))
                },
                &r,
            );
            // Orange is the band for skin, as in Lightroom.
            assert_eq!(w.shares[1], 1., "{channel:?} {:?}", w.shares);
            // How far each band's slider at +100 moves the color through the mixer:
            // the band moving it most leads, and bands that barely touch it stay put.
            let change: Vec<f32> = (0..8)
                .map(|band| {
                    let mut moved = r.clone();
                    moved.hsl[band][channel.index()] = 1.;
                    let mixer = super::super::color_mixer::ColorMixer::new(&moved).unwrap();
                    let out = mixer.apply(pro_to_rgb(skin));
                    let rgb = pro_to_rgb(skin);
                    (0..3).map(|c| (out[c] - rgb[c]).abs()).sum()
                })
                .collect();
            let most = (0..8)
                .max_by(|a, b| change[*a].total_cmp(&change[*b]))
                .unwrap();
            assert_eq!(most, 1, "{channel:?} {change:?}");
            for band in 0..8 {
                if change[band] < change[1] * 0.02 {
                    assert_eq!(w.shares[band], 0., "{channel:?} band {band} {change:?}");
                }
            }
        }
        // A neutral gray: no band changes it much, and none moves.
        let gray = TargetSample {
            mixer: [0.3; 3],
            ..sample([0.6, 0.001, 0.])
        };
        let w = TargetWeights::new(Target::Hsl(HslChannel::Saturation), &gray, &r);
        assert!(w.is_empty(), "{:?}", w.shares);
        // Neutrality is judged where the mixer looks: a skin tone whose finished color
        // an earlier Saturation −100 grayed is still adjustable.
        let grayed = TargetSample {
            mixer: skin,
            ..sample([0.6, 0.001, 0.])
        };
        let w = TargetWeights::new(Target::Hsl(HslChannel::Saturation), &grayed, &r);
        assert_eq!(w.shares[1], 1., "{:?}", w.shares);
    }

    #[test]
    fn point_curve_drag_inserts_moves_and_snaps_to_existing_point() {
        let mut r = Recipe::default();
        r.panels.set(Panel::ToneCurve, PanelState::Off);
        let s = TargetSample {
            tone: 0.4,
            curve_input: [0.6, 0.4, 0.2],
            ..sample([0.6, 0., 0.])
        };
        let drag = PointCurveDrag::new(0, &s, &r).unwrap();
        assert!(drag.added);
        assert_eq!(drag.point_index, 1);

        // Zero travel does not add a point or turn the panel on.
        let mut unchanged = r.clone();
        drag.apply(&r, 0., &mut unchanged);
        assert_eq!(unchanged, r);

        // Positive travel inserts a point on the RGB curve and lifts it.
        let mut lifted = r.clone();
        drag.apply(&r, 0.15, &mut lifted);
        assert_eq!(lifted.panels.state(Panel::ToneCurve), PanelState::On);
        assert_eq!(lifted.curve.points.len(), 3);
        let pt = lifted.curve.points[1];
        assert!((pt[0] - drag.input).abs() < 1e-6);
        assert!((pt[1] - (drag.start_output + 0.15)).abs() < 1. / 255.);
        assert_eq!(drag.step(&lifted).0, "Point Curve");
        assert!(drag.step(&lifted).1.starts_with("RGB "));

        // A second drag within POINT_SNAP_DISTANCE grabs the existing point instead
        // of adding a duplicate.
        let nearby = TargetSample {
            curve_input: [0.605, 0.405, 0.205],
            ..s
        };
        let second = PointCurveDrag::new(0, &nearby, &lifted).unwrap();
        assert!(!second.added);
        assert_eq!(second.point_index, 1);
        let mut lowered = lifted.clone();
        second.apply(&lifted, -0.1, &mut lowered);
        assert_eq!(lowered.curve.points.len(), 3);
        assert!(lowered.curve.points[1][1] < lifted.curve.points[1][1]);
    }

    /// A full curve with no point near the sample moves nothing, rather than the
    /// point nearest where a new one would have gone. A point near the sample
    /// still moves.
    #[test]
    fn a_full_curve_moves_only_a_point_near_the_sample() {
        let mut r = Recipe::default();
        r.curve.points = (0..MAX_POINTS - 1)
            .map(|i| i as f32 / 255.)
            .chain([1.])
            .map(|x| [x, x])
            .collect();
        r.curve.validate().unwrap();
        let at = |x: f32| TargetSample {
            curve_input: [x; 3],
            ..sample([0.6, 0., 0.])
        };
        let action = TargetAction::new(Target::ToneCurve, CurveMode::Point(0), &at(0.5), &r);
        assert_eq!(action, TargetAction::CurveFull);
        assert!(action.is_empty());
        assert_eq!(action.point_curve(), None);

        let near = PointCurveDrag::new(0, &at(10. / 255.), &r).expect("a point is near");
        assert!(!near.added);
        assert_eq!(near.point_index, 10);
        let mut lowered = r.clone();
        near.apply(&r, -0.02, &mut lowered);
        assert!(lowered.curve.points[10][1] < r.curve.points[10][1]);
        assert_eq!(lowered.curve.points[MAX_POINTS - 1], [1., 1.]);
    }

    /// A drag that comes back to where it started leaves the edit as it was: the
    /// panel off, a legacy straight-segment curve not made smooth, no point added,
    /// and a natural curve's point between 1/255 steps not snapped to one.
    #[test]
    fn a_point_drag_back_where_it_started_changes_nothing() {
        for (at, natural) in [(0.6, false), (0.5, true)] {
            point_drag_back_where_it_started(at, natural);
        }
    }

    fn point_drag_back_where_it_started(at: f32, natural: bool) {
        let mut r = Recipe::default();
        r.panels.set(Panel::ToneCurve, PanelState::Off);
        r.curve.points = vec![[0., 0.], [at, at], [1., 1.]];
        r.curve.smooth = false;
        r.curve.natural = natural;
        let s = TargetSample {
            curve_input: [at; 3],
            ..sample([0.6, 0., 0.])
        };
        let existing = PointCurveDrag::new(0, &s, &r).unwrap();
        assert!(!existing.added);
        let elsewhere = TargetSample {
            curve_input: [0.3; 3],
            ..s
        };
        let added = PointCurveDrag::new(0, &elsewhere, &r).unwrap();
        assert!(added.added);
        for drag in [existing, added] {
            let mut moved = r.clone();
            drag.apply(&r, 0.1, &mut moved);
            assert_ne!(moved, r);
            drag.apply(&r, 0., &mut moved);
            assert_eq!(moved, r, "{drag:?}");
            // Less than half a step on a natural curve rounds back too.
            if natural {
                let mut nudged = r.clone();
                drag.apply(&r, 0.4 / 255., &mut nudged);
                assert_eq!(nudged, r, "{drag:?}");
            }
        }
    }

    /// In HDR a drag on light above white takes hold of the point curve there, and the
    /// parametric curve's axis goes just as far.
    #[test]
    fn a_drag_on_light_above_white_moves_the_curve_there() {
        let mut r = Recipe::default();
        let bright = TargetSample {
            tone: 0.8,
            curve_input: [1.5; 3],
            ..sample([0.9, 0., 0.])
        };
        let sdr = PointCurveDrag::new(0, &bright, &r).unwrap();
        assert_eq!((sdr.input, sdr.added), (1., false));
        r.hdr.enabled = true;
        let top = r.curve_top(&Default::default());
        assert_eq!(top, crate::color::curve::TOP);
        let bright = TargetSample {
            curve_top: top,
            ..bright
        };
        let drag = PointCurveDrag::new(0, &bright, &r).unwrap();
        assert!(
            drag.added && (drag.input - 1.5).abs() < 1. / 255.,
            "{drag:?}"
        );
        assert!((drag.start_output - 1.5).abs() < 1. / 255., "{drag:?}");
        let mut lowered = r.clone();
        drag.apply(&r, -0.2, &mut lowered);
        assert!((lowered.curve.points[2][1] - 1.3).abs() < 1. / 255.);
        lowered.checked().unwrap();
        // The red curve takes in what the master curve gives.
        let red = curve_input_value([1.5; 3], CurveMode::Point(1), &lowered, top);
        assert!((red - 1.3).abs() < 0.01, "{red}");
        let x = curve_input_value([1.5; 3], CurveMode::Parametric, &r, top);
        assert!((x - 1.5 / top).abs() < 1e-5, "{x}");
        // With HDR off the curve is cut at white, and a point that goes above it is dragged
        // from there.
        r.curve.points = vec![[0., 0.], [0.5, 1.25], [1., 1.], [top, top]];
        r.hdr.enabled = false;
        let gray = TargetSample {
            curve_input: [0.5; 3],
            curve_top: r.curve_top(&Default::default()),
            ..bright
        };
        let drag = PointCurveDrag::new(0, &gray, &r).unwrap();
        assert_eq!((drag.point_index, drag.start_output), (1, 1.));
        let mut nudged = r.clone();
        drag.apply(&r, -0.2, &mut nudged);
        assert!((nudged.curve.points[1][1] - 0.8).abs() < 1. / 255.);
        // One just past white isn't there to take hold of, near as it is.
        r.curve.points = vec![[0., 0.], [1.0005, 1.4], [top, top]];
        let white = TargetSample {
            curve_input: [1.; 3],
            ..gray
        };
        assert_eq!(PointCurveDrag::new(0, &white, &r), None);
    }

    #[test]
    fn curve_input_value_follows_preceding_curves_per_channel() {
        let mut r = Recipe::default();
        // Brighten midtones with the parametric curve and RGB point curve.
        r.effects.parametric = [0., 0., 0.5, 0.];
        r.curve.points = vec![[0., 0.], [0.5, 0.65], [1., 1.]];
        let rgb = [0.7, 0.5, 0.3];
        let param_x = curve_input_value(rgb, CurveMode::Parametric, &r, 1.);
        let rgb_x = curve_input_value(rgb, CurveMode::Point(0), &r, 1.);
        let red_x = curve_input_value(rgb, CurveMode::Point(1), &r, 1.);
        let blue_x = curve_input_value(rgb, CurveMode::Point(3), &r, 1.);
        // Parametric lights lift the input seen by the RGB point curve.
        assert!(rgb_x > param_x, "rgb_x={rgb_x} param_x={param_x}");
        // Red channel sees a higher input than Blue channel.
        assert!(red_x > blue_x, "red_x={red_x} blue_x={blue_x}");
    }

    #[test]
    fn local_curve_input_value_reflects_mask_master_amount_and_refine_saturation() {
        let mut mask = crate::model::masks::MaskGroup::default();
        let enc = [0.6, 0.4, 0.2];
        assert!((local_curve_input_value(enc, 0, &mask) - curve_luma(enc)).abs() < 1e-6);
        assert!((local_curve_input_value(enc, 1, &mask) - 0.6).abs() < 1e-6);
        assert!((local_curve_input_value(enc, 2, &mask) - 0.4).abs() < 1e-6);
        assert!((local_curve_input_value(enc, 3, &mask) - 0.2).abs() < 1e-6);

        // Lifting master curve increases Red/Green/Blue channel inputs, while RGB stays luma(enc).
        mask.curves.master.points = vec![[0., 0.], [0.5, 0.75], [1., 1.]];
        assert!((local_curve_input_value(enc, 0, &mask) - curve_luma(enc)).abs() < 1e-6);
        let r_at_1 = local_curve_input_value(enc, 1, &mask);
        assert!(r_at_1 > 0.6, "r_at_1={r_at_1}");

        // Scaling amount to 0.5 halves the shift; amount 0 leaves it untouched.
        mask.amount = 0.5;
        let r_at_half = local_curve_input_value(enc, 1, &mask);
        assert!(r_at_half > 0.6 && r_at_half < r_at_1);
        mask.amount = 0.0;
        assert!((local_curve_input_value(enc, 1, &mask) - 0.6).abs() < 1e-6);

        // Refine Saturation = 0 produces a different channel input than 100 on saturated colors.
        mask.amount = 1.0;
        mask.curves.refine_saturation = 0.0;
        let r_refine0 = local_curve_input_value(enc, 1, &mask);
        assert!((r_refine0 - r_at_1).abs() > 1e-3);
    }
}
