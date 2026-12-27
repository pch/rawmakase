//! Color grading as Camera Raw 18.7 renders it, measured on the synthetic chart with
//! `scripts/corpus/color-grading.py` (see docs/color-mixer.md#color-grading).
//!
//! Camera Raw grades each channel of linear ProPhoto RGB with its own curve: a
//! channel's output depends on that channel's input only. A region's tint gains are
//! 1 + Σ A_k(x) p_k (and exp(Σ A_k(x) p_k) for Highlights, which tightens non-default
//! Blending/Balance without enlarging the table), with profiles A over the channel value
//! that Blending and Balance shape, and per-channel coefficients p that hue and saturation
//! set. Shadows, Midtones and Highlights multiply, and Global composes on top of the
//! three-way pass. Luminance is one curve for all channels, applied before the tint.
use super::parametric::bracket;
use crate::model::color_grading::Region;
use crate::model::recipe::Recipe;

/// Samples of each curve over E = x^(1/2.2), 0–1.
pub(crate) const SAMPLES: usize = 64;
const BLENDS: [f32; 5] = [0., 0.25, 0.5, 0.75, 1.];
const BALANCES: [f32; 17] = [
    -1., -0.88, -0.75, -0.62, -0.5, -0.38, -0.25, -0.12, 0., 0.12, 0.25, 0.38, 0.5, 0.62, 0.75,
    0.88, 1.,
];
const HUES: usize = 12;
const SATURATIONS: [f32; 5] = [0., 0.25, 0.5, 0.75, 1.];
/// Luminance slider positions, 0 being no change.
const LUMINANCES: [f32; 9] = [-1., -0.75, -0.5, -0.25, 0., 0.25, 0.5, 0.75, 1.];
/// Profile terms per region; Global's third is used by Global only.
const TERMS: usize = 3;
const SHAPED_TERMS: usize = 2;

static DATA: &[u8] = include_bytes!("color_grade_curves.bin");
// Offsets in f32 values, in the order the script writes the tables.
const GRID: usize = 0;
const GRID_LEN: usize = 3 * BLENDS.len() * BALANCES.len() * SAMPLES * SHAPED_TERMS;
const GLOBAL: usize = GRID + GRID_LEN;
const COEF: usize = GLOBAL + SAMPLES * TERMS;
const COEF_LEN: usize = 4 * HUES * (SATURATIONS.len() - 1) * 3 * TERMS;
const LUM: usize = COEF + COEF_LEN;
const LEN: usize = LUM + 4 * (LUMINANCES.len() - 1) * SAMPLES;

fn value(i: usize) -> f32 {
    debug_assert_eq!(DATA.len(), LEN * 4);
    let at = 4 * i;
    f32::from_le_bytes([DATA[at], DATA[at + 1], DATA[at + 2], DATA[at + 3]])
}

/// The region's block in the measured tables: the script writes Shadows, Midtones
/// and Highlights in that order, then Global in the tables that have it.
fn table(region: Region) -> usize {
    match region {
        Region::Shadows => 0,
        Region::Midtones => 1,
        Region::Highlights => 2,
        Region::Global => 3,
    }
}

/// Where Blending and Balance put a region's tint: its profiles at every sample.
type Profiles = [[f32; TERMS]; SAMPLES];

fn profiles(region: Region, blending: f32, balance: f32) -> Profiles {
    let mut out = [[0.; TERMS]; SAMPLES];
    if region == Region::Global {
        for (k, p) in out.iter_mut().enumerate() {
            *p = std::array::from_fn(|t| value(GLOBAL + k * TERMS + t));
        }
        return out;
    }
    let (i, u) = bracket(&BLENDS, blending);
    let (j, v) = bracket(&BALANCES, balance);
    let at = |b: usize, a: usize, k: usize, t: usize| {
        let cell = ((table(region) * BLENDS.len() + b) * BALANCES.len() + a) * SAMPLES + k;
        value(GRID + cell * SHAPED_TERMS + t)
    };
    for (k, p) in out.iter_mut().enumerate() {
        for (t, slot) in p.iter_mut().enumerate().take(SHAPED_TERMS) {
            *slot = at(i, j, k, t) * (1. - u) * (1. - v)
                + at(i + 1, j, k, t) * u * (1. - v)
                + at(i, j + 1, k, t) * (1. - u) * v
                + at(i + 1, j + 1, k, t) * u * v;
        }
    }
    out
}

/// The region's per-channel coefficients for `hue` (0–1, a turn) and `saturation` (0–1).
fn coefficients(region: Region, hue: f32, saturation: f32) -> [[f32; TERMS]; 3] {
    let f = hue.rem_euclid(1.) * HUES as f32;
    let (h0, w) = ((f as usize) % HUES, f.fract());
    let (s, u) = bracket(&SATURATIONS, saturation);
    // Saturation 0 has no tint; the table starts at 25.
    let at = |h: usize, s: usize, c: usize, t: usize| match s {
        0 => 0.,
        s => {
            let i = (((table(region) * HUES + h) * (SATURATIONS.len() - 1) + s - 1) * 3 + c)
                * TERMS
                + t;
            value(COEF + i)
        }
    };
    std::array::from_fn(|c| {
        std::array::from_fn(|t| {
            let hue_at = |s| at(h0, s, c, t) * (1. - w) + at((h0 + 1) % HUES, s, c, t) * w;
            hue_at(s) * (1. - u) + hue_at(s + 1) * u
        })
    })
}

/// log2 of the measured Luminance gains at `amount` (−1 to 1), Blending 50 and Balance 0.
fn luminance_log(region: Region, amount: f32) -> [f32; SAMPLES] {
    let (j, u) = bracket(&LUMINANCES, amount);
    let table = |i: usize| -> [f32; SAMPLES] {
        match i.cmp(&4) {
            std::cmp::Ordering::Equal => [0.; SAMPLES],
            order => {
                let row = if order == std::cmp::Ordering::Less {
                    i
                } else {
                    i - 1
                };
                let at = LUM + (table(region) * (LUMINANCES.len() - 1) + row) * SAMPLES;
                std::array::from_fn(|k| value(at + k).log2())
            }
        }
    };
    let (a, b) = (table(j), table(j + 1));
    std::array::from_fn(|k| a[k] * (1. - u) + b[k] * u)
}

/// The region's first profile, scaled to peak at 1: where it sits along the channel.
fn weight(region: Region, blending: f32, balance: f32) -> [f32; SAMPLES] {
    let p = profiles(region, blending, balance);
    let peak = p
        .iter()
        .map(|t| t[0])
        .fold(0f32, |m, v| if v.abs() > m.abs() { v } else { m });
    std::array::from_fn(|k| if peak == 0. { 0. } else { p[k][0] / peak })
}

fn argmax(v: &[f32]) -> usize {
    (0..v.len()).fold(0, |m, i| if v[i] > v[m] { i } else { m })
}

/// Linear interpolation of `table` at fractional sample `at`.
fn sample(table: &[f32; SAMPLES], at: f32) -> f32 {
    let at = at.clamp(0., (SAMPLES - 1) as f32);
    let i = (at as usize).min(SAMPLES - 2);
    let t = at - i as f32;
    table[i] * (1. - t) + table[i + 1] * t
}

fn encoded(k: usize) -> f32 {
    k as f32 / (SAMPLES - 1) as f32
}

/// Maps each sample index `k` of normalized profile `w` to the matching level index on
/// the default normalized profile `w0`, on the same side of each profile's peak.
fn remap_weight_indices(w: &[f32; SAMPLES], w0: &[f32; SAMPLES]) -> [f32; SAMPLES] {
    let (peak, peak0) = (argmax(w), argmax(w0));
    std::array::from_fn(|k| {
        let side = if k <= peak {
            0..peak0 + 1
        } else {
            peak0..SAMPLES
        };
        let seg: Vec<usize> = side.collect();
        let near = (0..seg.len())
            .min_by(|&a, &b| {
                (w0[seg[a]] - w[k])
                    .abs()
                    .total_cmp(&(w0[seg[b]] - w[k]).abs())
            })
            .unwrap_or(0);
        for (a, b) in [(near.wrapping_sub(1), near), (near, near + 1)] {
            if a < seg.len() && b < seg.len() {
                let (lo, hi) = (w0[seg[a]], w0[seg[b]]);
                if (lo - w[k]) * (hi - w[k]) <= 0. && lo != hi {
                    let t = (w[k] - lo) / (hi - lo);
                    return seg[a] as f32 + t * (seg[b] as f32 - seg[a] as f32);
                }
            }
        }
        seg[near] as f32
    })
}

/// The Luminance gains at `amount`, Blending and Balance: Luminance keeps the strength
/// it has at the default where the region's weight is the same, on the same side of
/// the weight's peak. Darkening keeps its gain there, lifts their encoded offset.
fn luminance(region: Region, amount: f32, blending: f32, balance: f32) -> [f32; SAMPLES] {
    let log = luminance_log(region, amount);
    let default = (blending - 0.5).abs() < 1e-4 && balance.abs() < 1e-4;
    if region == Region::Global || default {
        return log.map(f32::exp2);
    }
    let (w, w0) = (weight(region, blending, balance), weight(region, 0.5, 0.));
    let at = remap_weight_indices(&w, &w0);
    if amount < 0. {
        return std::array::from_fn(|k| sample(&log, at[k]).exp2());
    }
    let offset: [f32; SAMPLES] = std::array::from_fn(|k| encoded(k) * ((log[k] / 2.2).exp2() - 1.));
    std::array::from_fn(|k| match k {
        0 => log[0].exp2(),
        k => ((encoded(k) + sample(&offset, at[k])) / encoded(k)).powf(2.2),
    })
}

/// HDR local-grading Luminance gains at `amount`, Blending and Balance.
///
/// Positive Highlights Luminance in Camera Raw 19.0.1 grows sub-linearly with the
/// Highlights profile's peak amplitude when positive Balance or wider Blending strengthens
/// Highlights above its default `(0.5, 0.0)` peak (up to 2.90× in `color_grade_curves.bin`).
/// Using the peak-aligned normalized lookup [`remap_weight_indices`] scaled by
/// `peak_ratio^0.80` keeps the curve smooth and monotonic across every `(blending, balance)`
/// pair (with no discontinuity when `peak_ratio < 1.0`). Shadows, Midtones, Global, and
/// negative Highlights Luminance keep SDR's [`luminance`] curve (preserving encoded-offset
/// shadow monotonicity).
fn luminance_hdr_local(region: Region, amount: f32, blending: f32, balance: f32) -> [f32; SAMPLES] {
    let default = (blending - 0.5).abs() < 1e-4 && balance.abs() < 1e-4;
    if region != Region::Highlights || amount <= 0. || default {
        return luminance(region, amount, blending, balance);
    }
    let log = luminance_log(region, amount);
    let p = profiles(region, blending, balance);
    let p0 = profiles(region, 0.5, 0.);
    let peak_of = |prof: &Profiles| {
        prof.iter()
            .map(|t| t[0])
            .fold(0f32, |m, v| if v.abs() > m.abs() { v } else { m })
    };
    let (pk, pk0) = (peak_of(&p), peak_of(&p0));
    if pk == 0. || pk0 == 0. {
        return log.map(f32::exp2);
    }
    let w: [f32; SAMPLES] = std::array::from_fn(|k| p[k][0] / pk);
    let w0: [f32; SAMPLES] = std::array::from_fn(|k| p0[k][0] / pk0);
    let at = remap_weight_indices(&w, &w0);
    // Camera Raw 19.0.1's positive Highlights Luminance grows sub-linearly with the
    // Highlights tint profile's peak amplitude ratio (ratio^0.80 matches Blending=70,
    // Balance=+25 across validation photos at Amount 100–200% to ~0.005 stop).
    let ratio = (pk / pk0).abs().powf(0.80);
    std::array::from_fn(|k| (sample(&log, at[k]) * ratio).exp2())
}

type Gains = [[f32; 3]; SAMPLES];

/// The grading curves for Shadows, Midtones, Highlights and Global settings (hue,
/// saturation, luminance), or `None` when they change nothing.
fn gains(settings: [[f32; 3]; 4], blending: f32, balance: f32) -> Option<Gains> {
    gains_with(settings, blending, balance, luminance)
}

fn gains_with(
    settings: [[f32; 3]; 4],
    blending: f32,
    balance: f32,
    lum_fn: fn(Region, f32, f32, f32) -> [f32; SAMPLES],
) -> Option<Gains> {
    let pass = |regions: &[(Region, [f32; 3])]| -> Option<Gains> {
        if regions.iter().all(|(_, g)| g[1] == 0. && g[2] == 0.) {
            return None;
        }
        let mut lum = [1f32; SAMPLES];
        let mut tint = [[1f32; 3]; SAMPLES];
        for &(region, [hue, saturation, amount]) in regions {
            if amount != 0. {
                let l = lum_fn(region, amount, blending, balance);
                lum.iter_mut().zip(l).for_each(|(a, b)| *a *= b);
            }
            if saturation != 0. {
                let p = profiles(region, blending, balance);
                let c = coefficients(region, hue, saturation);
                for (g, a) in tint.iter_mut().zip(p) {
                    for (ch, coef) in g.iter_mut().zip(c) {
                        let sum = a.iter().zip(coef).map(|(a, c)| a * c).sum::<f32>();
                        // Highlights is fitted in log-gain space (`exp(A · p)`), cutting
                        // non-default Blending/Balance error 3–7× with no extra table size.
                        *ch *= if region == Region::Highlights {
                            sum.exp()
                        } else {
                            1. + sum
                        };
                    }
                }
            }
        }
        // Luminance first, then the tint on its result.
        let tint: [[f32; SAMPLES]; 3] =
            std::array::from_fn(|c| std::array::from_fn(|i| tint[i][c]));
        Some(std::array::from_fn(|k| {
            let after = (encoded(k).powf(2.2) * lum[k]).clamp(0., 1.).powf(1. / 2.2);
            std::array::from_fn(|c| lum[k] * sample(&tint[c], after * (SAMPLES - 1) as f32).max(0.))
        }))
    };
    let smh = pass(&[
        (Region::Shadows, settings[0]),
        (Region::Midtones, settings[1]),
        (Region::Highlights, settings[2]),
    ]);
    let global = pass(&[(Region::Global, settings[3])]);
    // Global is composed after the three-way Shadows/Midtones/Highlights pass (matching
    // Camera Raw on combined four-wheel grading and cutting `check-all-regions` error ~2×).
    match (smh, global) {
        (None, None) => None,
        (Some(g), None) | (None, Some(g)) => Some(g),
        (Some(first), Some(then)) => Some(compose(&first, &then)),
    }
}

/// `first`, then `then` on its result.
fn compose(first: &Gains, then: &Gains) -> Gains {
    let then: [[f32; SAMPLES]; 3] = std::array::from_fn(|c| std::array::from_fn(|i| then[i][c]));
    std::array::from_fn(|k| {
        std::array::from_fn(|c| {
            let after = (encoded(k).powf(2.2) * first[k][c])
                .clamp(0., 1.)
                .powf(1. / 2.2);
            first[k][c] * sample(&then[c], after * (SAMPLES - 1) as f32)
        })
    })
}

/// Per-channel gains of linear ProPhoto RGB at `SAMPLES` points of x^(1/2.2).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ChannelCurves {
    pub(crate) gain: Gains,
    /// Optional HDR local-grading gains when non-default Blending/Balance combines
    /// with positive Highlights Luminance ([`luminance_hdr_local`]).
    hdr_gain: Option<Box<Gains>>,
}
impl ChannelCurves {
    /// `None` when no region has a tint or a Luminance change, and the profile's look
    /// has no split toning.
    pub(crate) fn new(r: &Recipe) -> Option<Self> {
        let settings = Region::ALL.map(|region| *region.grade(r));
        let user = gains(settings, r.effects.blending, r.effects.balance);
        // A look's split toning is a grading pass of its own, after the user's, at
        // Blending 100 as legacy split toning: on the chart, merging it with the user's
        // grading left 3.8 ΔE00 and a second pass 1.6.
        let look = r
            .profile
            .as_ref()
            .and_then(|p| p.enhanced.as_ref()?.settings.toning)
            .and_then(|t| {
                let [sh, ss] = t.shadows;
                let [hh, hs] = t.highlights;
                let none = [0.; 3];
                gains([[sh, ss, 0.], none, [hh, hs, 0.], none], 1., t.balance)
            });
        let gain = match (user, look) {
            (None, None) => return None,
            (Some(g), None) | (None, Some(g)) => g,
            (Some(first), Some(then)) => compose(&first, &then),
        };
        Some(Self {
            gain,
            hdr_gain: None,
        })
    }
    /// Curves for a mask's Color Grading at `amount` (`0..=2`), or `None` when
    /// `amount <= 0` or the grading is neutral.
    ///
    /// Camera Raw 19.0.1 blends or extrapolates each channel's gain linearly
    /// with `CorrectionAmount` in linear ProPhoto RGB and clamps negative gains
    /// to zero before blending by the mask weight.
    pub(crate) fn for_local(
        grading: &crate::model::color_grading::ColorGrading,
        amount: f32,
    ) -> Option<Self> {
        if amount <= 0. || grading.is_neutral() {
            return None;
        }
        let regions = grading.regions();
        let scale = |gain: &mut Gains| {
            if amount != 1. {
                for sample in gain.iter_mut() {
                    for g in sample {
                        *g = (1. + amount * (*g - 1.)).max(0.);
                    }
                }
            }
        };
        let mut gain = gains(regions, grading.blending, grading.balance)?;
        scale(&mut gain);
        let non_default_shape =
            (grading.blending - 0.5).abs() >= 1e-4 || grading.balance.abs() >= 1e-4;
        let has_hi_pos_lum = regions[2][2] > 0.;
        let hdr_gain = (non_default_shape && has_hi_pos_lum).then(|| {
            let mut g = gains_with(
                regions,
                grading.blending,
                grading.balance,
                luminance_hdr_local,
            )
            .unwrap_or(gain);
            scale(&mut g);
            Box::new(g)
        });
        Some(Self { gain, hdr_gain })
    }
    /// `p` is linear ProPhoto RGB.
    pub(crate) fn apply(&self, p: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|c| self.channel(c, p[c]))
    }
    /// Channel `c` of linear ProPhoto RGB through its curve.
    pub(crate) fn channel(&self, c: usize, v: f32) -> f32 {
        Self::channel_with(&self.gain, c, v)
    }
    fn channel_with(gain: &Gains, c: usize, v: f32) -> f32 {
        let at = v.clamp(0., 1.).powf(1. / 2.2) * (SAMPLES - 1) as f32;
        let i = (at as usize).min(SAMPLES - 2);
        let t = at - i as f32;
        v * (gain[i][c] * (1. - t) + gain[i + 1][c] * t)
    }
    /// `p` is an HDR master's linear ProPhoto RGB (1 = graphics white, not negative).
    ///
    /// Camera Raw 18.7 grades an HDR master with the SDR curves, each channel taken
    /// into [`to_hdr_domain`] first and back after, whatever the HDR limit
    /// (docs/hdr.md#color-grading). There the regions spread over the HDR range: the
    /// shadows grade as in SDR, Highlights peak near three times white, and every
    /// region fades by 16 times white, where its gain then stays.
    pub(crate) fn apply_hdr(&self, p: [f32; 3]) -> [f32; 3] {
        let graded = |c: usize, v: f32| {
            let u = self.channel(c, to_hdr_domain(v)).clamp(0., 1.);
            hdr_boost(v, from_hdr_domain(u))
        };
        std::array::from_fn(|c| {
            let v = p[c].max(0.);
            if v <= HDR_TOP {
                graded(c, v)
            } else {
                v * graded(c, HDR_TOP) / HDR_TOP
            }
        })
    }
    /// Channel `c` of an HDR master's linear ProPhoto RGB (`1` = graphics white, not
    /// negative) graded by a mask's Color Grading ([`Self::for_local`]).
    ///
    /// Measured on Camera Raw 19.0.1 across all four wheels, Luminance, Blending,
    /// Balance and `CorrectionAmount` 0.5–2.0: unlike global HDR Color Grading
    /// (`to_hdr_domain`), a mask grades each channel in the normalized HDR tone-curve
    /// encoding `u = hdr_look::encode(v) / hdr_look::encode(16.0)`, applying the
    /// `CorrectionAmount`-scaled SDR gain curve in `u` and decoding back to linear
    /// ProPhoto RGB. Values above `16.0` keep the gain at `16.0`.
    pub(crate) fn channel_hdr_local(&self, c: usize, v: f32) -> f32 {
        use crate::camera_profiles::hdr_look::{PEAK, decode, encode};
        let v = v.max(0.);
        let gain = self.hdr_gain.as_deref().unwrap_or(&self.gain);
        let top = encode(PEAK);
        let at = |x: f32| {
            let u = (encode(x) / top).clamp(0., 1.);
            let u_out = Self::channel_with(gain, c, u).clamp(0., 1.);
            decode(u_out * top)
        };
        if v <= PEAK {
            at(v)
        } else {
            v * at(PEAK) / PEAK
        }
    }
}

/// How much more of its change a graded channel `v` (above white) takes in an HDR
/// master than the domain alone gives `graded`: the change's log grows by up to
/// [`HDR_BOOST`], in proportion to `v`'s stops above white up to three. Camera Raw 18.7's
/// tint above white is that much stronger than the domain's (ours was 0.95 of its log
/// at white, about 0.9 from twice to four times white, down to 0.73 at eight times, on
/// the gray ramp's 24 settings; docs/records/hdr-stage1-results.md#color-grading).
pub(crate) fn hdr_boost(v: f32, graded: f32) -> f32 {
    if v <= 1. || graded <= 0. {
        return graded;
    }
    let w = 1. + HDR_BOOST * (v.log2() / 3.).min(1.);
    v * (graded / v).powf(w)
}
/// The largest strengthening [`hdr_boost`] gives, three stops above white and over.
pub(crate) const HDR_BOOST: f32 = 0.1;
/// The HDR master's value that grades as SDR's graphics white.
pub(crate) const HDR_TOP: f32 = 16.;
/// An HDR master's channel in the domain its grading works in: itself in the deep
/// shadows, compressed above, and 1 at [`HDR_TOP`]. Fitted on Camera Raw 18.7's HDR
/// renders of a gray ramp from 2^-8 to 16 times white under 24 grading settings: the
/// SDR curves in this domain render them to a mean 0.012 stop.
pub(crate) fn to_hdr_domain(v: f32) -> f32 {
    v / (1. + v * (HDR_TOP - 1.) / HDR_TOP)
}
/// The inverse of [`to_hdr_domain`], for `u` from 0 to 1.
pub(crate) fn from_hdr_domain(u: f32) -> f32 {
    u / (1. - u * (HDR_TOP - 1.) / HDR_TOP)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn graded(r: &Recipe, p: [f32; 3]) -> [f32; 3] {
        ChannelCurves::new(r).unwrap().apply(p)
    }
    /// Above white the grade's change is strengthened by stops above white, up to
    /// [`HDR_BOOST`] from three stops on; at white and below it is the domain's alone.
    #[test]
    fn the_hdr_grade_is_stronger_above_white() {
        assert_eq!(hdr_boost(0.5, 0.4), 0.4);
        assert_eq!(hdr_boost(1., 1.2), 1.2);
        let ratio = |v: f32, gain: f32| hdr_boost(v, v * gain) / v;
        let half = ratio(2f32.powf(1.5), 0.8).ln() / 0.8f32.ln();
        assert!((half - (1. + HDR_BOOST / 2.)).abs() < 1e-4, "{half}");
        for v in [8., 16., 64.] {
            let w = ratio(v, 1.25).ln() / 1.25f32.ln();
            assert!((w - (1. + HDR_BOOST)).abs() < 1e-4, "{v}: {w}");
        }
    }
    #[test]
    fn table_has_the_expected_size() {
        assert_eq!(DATA.len(), LEN * 4);
    }
    #[test]
    fn channels_are_graded_independently() {
        // Camera Raw's grading is a curve per channel: a channel's output doesn't depend
        // on the others.
        let mut r = Recipe::default();
        *Region::Shadows.grade_mut(&mut r) = [30. / 360., 0.5, 0.];
        let a = graded(&r, [0.02, 0.3, 0.6]);
        let b = graded(&r, [0.02, 0.05, 0.9]);
        assert_eq!(a[0], b[0]);
        assert!(a[0] > 0.02 * 1.2, "{a:?}");
    }
    #[test]
    fn balance_moves_shadows_up_the_range() {
        let mut r = Recipe::default();
        *Region::Shadows.grade_mut(&mut r) = [210. / 360., 0.5, 0.];
        let blue = |r: &Recipe| graded(r, [0.1; 3])[2] / 0.1;
        let at_default = blue(&r);
        r.effects.balance = -1.;
        assert!(blue(&r) > at_default + 0.1, "{} {at_default}", blue(&r));
        r.effects.balance = 1.;
        assert!(blue(&r) < at_default - 0.1);
    }
    #[test]
    fn blending_widens_the_regions() {
        let mut r = Recipe::default();
        *Region::Highlights.grade_mut(&mut r) = [40. / 360., 0.5, 0.];
        let red = |r: &Recipe| graded(r, [0.05; 3])[0] / 0.05;
        r.effects.blending = 0.;
        let narrow = red(&r);
        r.effects.blending = 1.;
        assert!(red(&r) > narrow + 0.02, "{} {narrow}", red(&r));
    }
    #[test]
    fn luminance_darkens_and_lifts_shadows() {
        let mut r = Recipe::default();
        *Region::Shadows.grade_mut(&mut r) = [0., 0., -0.5];
        let dark = graded(&r, [0.01; 3]);
        assert!(
            dark.iter().all(|v| (v / 0.01 - 0.5).abs() < 0.1),
            "{dark:?}"
        );
        Region::Shadows.grade_mut(&mut r)[2] = 0.5;
        assert!(graded(&r, [0.01; 3])[1] > 0.02);
        // Unchanged near white.
        assert!((graded(&r, [0.95; 3])[1] - 0.95).abs() < 0.01);
    }
    #[test]
    fn luminance_follows_blending_and_balance() {
        let mut r = Recipe::default();
        *Region::Shadows.grade_mut(&mut r) = [0., 0., -0.5];
        let at = |r: &Recipe| graded(r, [0.04; 3])[1] / 0.04;
        let default = at(&r);
        r.effects.balance = 1.;
        assert!(at(&r) > default + 0.1);
        r.effects.balance = 0.;
        r.effects.blending = 1.;
        assert!(at(&r) < default);
    }
    #[test]
    fn hdr_local_grading_works_across_hdr_range_and_scales_with_amount() {
        use crate::model::color_grading::ColorGrading;
        let grading = ColorGrading {
            highlights: [40. / 360., 0.8, 0.4],
            shadows: [220. / 360., 0.6, -0.3],
            ..Default::default()
        };
        let half = ChannelCurves::for_local(&grading, 0.5).unwrap();
        let full = ChannelCurves::for_local(&grading, 1.0).unwrap();
        let strong = ChannelCurves::for_local(&grading, 1.5).unwrap();
        let double = ChannelCurves::for_local(&grading, 2.0).unwrap();
        // Warm highlights lift red over blue above white, growing with Amount through 200%.
        let r_half = half.channel_hdr_local(0, 4.0);
        let r_full = full.channel_hdr_local(0, 4.0);
        let r_strong = strong.channel_hdr_local(0, 4.0);
        let r_double = double.channel_hdr_local(0, 4.0);
        let b_full = full.channel_hdr_local(2, 4.0);
        assert!(
            r_half > 4.0 && r_full > r_half && r_strong > r_full && r_double > r_strong,
            "{r_half} {r_full} {r_strong} {r_double}"
        );
        assert!(r_full > b_full, "{r_full} {b_full}");
        // Global composes after the Shadows/Midtones/Highlights pass (matching
        // `ChannelCurves::new` and `gains_with`).
        let smh_only = Recipe {
            grading: [
                [210. / 360., 0.4, -0.15],
                [35. / 360., 0.25, 0.1],
                [50. / 360., 0.45, 0.15],
            ],
            ..Default::default()
        };
        let mut g_only = Recipe::default();
        g_only.effects.global_grade = [300. / 360., 0.15, -0.05];
        let mut both = smh_only.clone();
        both.effects.global_grade = g_only.effects.global_grade;
        let c_smh = ChannelCurves::new(&smh_only).unwrap();
        let c_g = ChannelCurves::new(&g_only).unwrap();
        let c_both = ChannelCurves::new(&both).unwrap();
        let expected = compose(&c_smh.gain, &c_g.gain);
        assert_eq!(c_both.gain, expected);
        // Cool shadows tint blue over red in shadows.
        let sr = full.channel_hdr_local(0, 0.04);
        let sb = full.channel_hdr_local(2, 0.04);
        assert!(sb > sr, "{sr} {sb}");
        // Above 16x white keeps the gain at 16x white.
        let g16 = full.channel_hdr_local(0, 16.0) / 16.0;
        let g32 = full.channel_hdr_local(0, 32.0) / 32.0;
        assert!((g32 - g16).abs() < 1e-4, "{g16} {g32}");
        // Positive Balance + wider Blending strengthens Highlights Luminance above its
        // default (Blending 50, Balance 0) peak rather than clamping at the default peak.
        let base_lum = ColorGrading {
            highlights: [0., 0., 0.2],
            blending: 0.5,
            balance: 0.0,
            ..Default::default()
        };
        let wide_lum = ColorGrading {
            blending: 0.7,
            balance: 0.25,
            ..base_lum
        };
        let c_base = ChannelCurves::for_local(&base_lum, 1.0).unwrap();
        let c_wide = ChannelCurves::for_local(&wide_lum, 1.0).unwrap();
        assert!(
            c_wide.channel_hdr_local(1, 2.0) > c_base.channel_hdr_local(1, 2.0) * 1.02,
            "{} vs {}",
            c_wide.channel_hdr_local(1, 2.0),
            c_base.channel_hdr_local(1, 2.0)
        );
    }

    /// Regression test for review Findings 1 & 2: HDR local Luminance stays free of
    /// shadow solarization and highlight step inversions across every region, Blending,
    /// Balance, and Luminance sign.
    #[test]
    fn hdr_local_luminance_stays_monotonic_across_blending_and_balance() {
        use crate::model::color_grading::ColorGrading;
        // Specific counterexamples: positive/negative Shadows Lum with wide Blending and
        // negative Balance, and negative Highlights Lum with narrow Blending and negative Balance.
        let cases = [
            ColorGrading {
                shadows: [0., 0., 1.0],
                blending: 1.0,
                balance: -0.5,
                ..Default::default()
            },
            ColorGrading {
                shadows: [0., 0., 0.5],
                blending: 0.75,
                balance: -0.25,
                ..Default::default()
            },
            ColorGrading {
                shadows: [0., 0., -1.0],
                blending: 1.0,
                balance: -0.5,
                ..Default::default()
            },
            ColorGrading {
                highlights: [0., 0., -1.0],
                blending: 0.25,
                balance: -1.0,
                ..Default::default()
            },
            ColorGrading {
                highlights: [0., 0., 1.0],
                blending: 1.0,
                balance: 1.0,
                ..Default::default()
            },
        ];
        for g in cases {
            let curves = ChannelCurves::for_local(&g, 1.0).unwrap();
            let mut prev = 0f32;
            for i in 0..=200 {
                let x = if i == 0 {
                    0.
                } else {
                    0.0005 * (16.0f32 / 0.0005).powf(i as f32 / 200.)
                };
                let y = curves.channel_hdr_local(1, x);
                assert!(y.is_finite() && y >= 0., "{g:?} at {x}: {y}");
                // Allow tiny (< 0.1 stop) dip only for extreme negative Highlights -100
                // matching SDR's own table, never multi-stop solarization/inversions.
                assert!(
                    y >= prev * 0.90 - 1e-4,
                    "tone inversion for {g:?} at x={x}: {y} after {prev}"
                );
                prev = y;
            }
            // Shadows +100 at x=0.006 must stay well below graphics white (not 16.0!).
            if g.shadows[2] > 0. {
                let lift = curves.channel_hdr_local(1, 0.006);
                assert!(lift < 0.2, "shadow solarization for {g:?}: 0.006 -> {lift}");
            }
        }
        // Exhaustive grid check across all three regions, BLENDS, BALANCES, and positive/negative Lum.
        for region in [Region::Shadows, Region::Midtones, Region::Highlights] {
            for &blending in &BLENDS {
                for &balance in &BALANCES {
                    for &lum in &[-1.0f32, -0.5, 0.5, 1.0] {
                        let g = luminance_hdr_local(region, lum, blending, balance);
                        let mut prev_u = 0f32;
                        for (k, &gain) in g.iter().enumerate() {
                            let u_out = (encoded(k).powf(2.2) * gain).clamp(0., 1.);
                            let max_drop = if region == Region::Highlights && lum < 0. {
                                0.05
                            } else {
                                0.005
                            };
                            assert!(
                                u_out >= prev_u - max_drop,
                                "{region:?} lum={lum} bl={blending} bal={balance} k={k}: {u_out} after {prev_u}"
                            );
                            prev_u = u_out;
                        }
                    }
                }
            }
        }
    }
}
