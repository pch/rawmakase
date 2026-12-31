//! Natural cubic point curves and compatible legacy linear/monotone curves.
use anyhow::{Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ToneCurve {
    pub points: Vec<[f32; 2]>,
    pub smooth: bool,
    pub natural: bool,
}
impl Default for ToneCurve {
    fn default() -> Self {
        Self {
            points: vec![[0., 0.], [1., 1.]],
            smooth: true,
            natural: true,
        }
    }
}
impl<'de> Deserialize<'de> for ToneCurve {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Data {
            points: Vec<[f32; 2]>,
            smooth: bool,
            #[serde(default)]
            natural: bool,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Stored {
            Legacy([f32; 5]),
            Current(Data),
        }
        Ok(match Stored::deserialize(d)? {
            Stored::Legacy(values) => Self {
                points: values
                    .into_iter()
                    .enumerate()
                    .map(|(i, y)| [i as f32 / 4., y])
                    .collect(),
                smooth: false,
                natural: false,
            },
            Stored::Current(data) => Self {
                points: data.points,
                smooth: data.smooth,
                natural: data.natural,
            },
        })
    }
}
/// The most points a curve has.
pub const MAX_POINTS: usize = 32;
/// The highest input and output a point of an edit's own curves can have: 500 on Camera
/// Raw's scale, where white is 255. In HDR they work on light encoded by
/// [`super::hdr_curve::encode`], which puts it four stops above white. Camera Raw 19.1
/// ignores a curve with a point beyond it.
pub const TOP: f32 = 500. / 255.;

/// What [`ToneCurve::insert`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inserted {
    /// Added a point, at this index.
    Added(usize),
    /// Nothing: a point is already at that input, at this index.
    Existing(usize),
    /// Nothing: the curve holds [`MAX_POINTS`]. The index is of the point
    /// nearest where it would have gone.
    Full(usize),
}

impl Inserted {
    /// The index of the point added, or of the one that was already there or
    /// is nearest.
    pub fn index(self) -> usize {
        match self {
            Self::Added(i) | Self::Existing(i) | Self::Full(i) => i,
        }
    }
}
/// How far apart consecutive inputs must be.
pub const MIN_INPUT_SPACING: f32 = 0.00049;

impl ToneCurve {
    /// A curve whose points lie from black to white.
    pub fn validate(&self) -> Result<()> {
        self.validate_to(1.)
    }
    /// An edit's own curve, whose points can lie above white, up to [`TOP`].
    pub fn validate_extended(&self) -> Result<()> {
        self.validate_to(self.reachable(TOP))
    }
    fn validate_to(&self, top: f32) -> Result<()> {
        ensure!(
            (2..=MAX_POINTS).contains(&self.points.len()),
            "Curve needs 2–32 points"
        );
        ensure!(
            self.points
                .iter()
                .flatten()
                .all(|v| v.is_finite() && (0. ..=top).contains(v)),
            "Invalid curve point"
        );
        ensure!(
            self.natural || (self.points[0][0] == 0. && self.points.last().unwrap()[0] == 1.),
            "Curve endpoints must span 0–1"
        );
        ensure!(
            self.points
                .windows(2)
                .all(|p| p[1][0] - p[0][0] >= MIN_INPUT_SPACING),
            "Curve points must have distinct increasing inputs"
        );
        Ok(())
    }
    /// Whether a point lies above white, which only an HDR render can follow. SDR cuts
    /// the curve at white, as Camera Raw does with HDR off.
    pub fn reaches_above_white(&self) -> bool {
        self.points.iter().flatten().any(|v| *v > 1.)
    }
    /// The curve from black to white alone, as Camera Raw writes it beside one that goes
    /// on above white, for programs that don't know those: its points up to white if one
    /// is there, else 16 even ones along it.
    pub fn cut_at_white(&self) -> Self {
        if !self.reaches_above_white() {
            return self.clone();
        }
        let white = self.points.iter().position(|p| p[0] == 1.);
        let points = match white {
            Some(white) if white > 0 && self.points[..=white].iter().all(|p| p[1] <= 1.) => {
                self.points[..=white].to_vec()
            }
            _ => (0..16)
                .map(|k| {
                    let x = (17 * k) as f32 / 255.;
                    [x, (self.evaluate(x) * 255.).round() / 255.]
                })
                .collect(),
        };
        Self {
            points,
            ..Default::default()
        }
    }
    /// Adds a point at `p` (each clamped to 0..1), unless one is already at
    /// that input or the curve holds [`MAX_POINTS`]; says which.
    pub fn insert(&mut self, p: [f32; 2]) -> Inserted {
        self.insert_to(p, 1.)
    }
    /// [`Self::insert`], with `p` clamped to 0..`top`, or to 0..1 on a legacy curve,
    /// which has to end at white.
    pub fn insert_to(&mut self, p: [f32; 2], top: f32) -> Inserted {
        let top = self.reachable(top);
        let x = p[0].clamp(0., top);
        let y = p[1].clamp(0., top);
        if let Some(i) = self.points.iter().position(|q| (q[0] - x).abs() < 0.001) {
            return Inserted::Existing(i);
        }
        let i = self.points.partition_point(|q| q[0] < x);
        if self.points.len() == MAX_POINTS {
            return Inserted::Full(i.min(MAX_POINTS - 1));
        }
        self.points.insert(i, [x, y]);
        self.smooth = true;
        Inserted::Added(i)
    }
    /// How high up to `top` this curve's points can go: no higher than white where they
    /// aren't joined by the natural spline, as Camera Raw's are.
    fn reachable(&self, top: f32) -> f32 {
        if self.natural && self.smooth {
            top
        } else {
            top.min(1.)
        }
    }
    /// Moves point `i` to `p`, kept between its neighbours' inputs (an end
    /// point keeps its input unless the curve is natural); false, with
    /// nothing changed, when there is no point `i`.
    ///
    /// The input stays at least 0.0005 from each neighbour's. Where the
    /// neighbours leave less room than that (which [`Self::validate`]'s
    /// [`MIN_INPUT_SPACING`] allows), the point can still move towards that
    /// room but no further than its own input, which is already valid.
    pub fn move_point(&mut self, i: usize, p: [f32; 2]) -> bool {
        self.move_point_to(i, p, 1.)
    }
    /// [`Self::move_point`], with `p` kept within 0..`top`, or 0..1 on a legacy curve.
    pub fn move_point_to(&mut self, i: usize, p: [f32; 2], top: f32) -> bool {
        let top = self.reachable(top);
        if i >= self.points.len() {
            return false;
        }
        let last = self.points.len() - 1;
        let own = self.points[i][0];
        let between = |lo: f32, hi: f32| p[0].clamp(lo.min(own), hi.max(own));
        let x = if i == 0 {
            if self.natural {
                between(0., (self.points[1][0] - 0.0005).min(top))
            } else {
                0.
            }
        } else if i == last {
            if self.natural {
                between(self.points[last - 1][0] + 0.0005, top)
            } else {
                1.
            }
        } else {
            between(
                self.points[i - 1][0] + 0.0005,
                (self.points[i + 1][0] - 0.0005).min(top),
            )
        };
        self.points[i] = [x, p[1].clamp(0., top)];
        self.smooth = true;
        true
    }
    pub fn remove(&mut self, i: usize) -> bool {
        if i == 0 || i + 1 >= self.points.len() {
            return false;
        }
        self.points.remove(i);
        self.smooth = true;
        true
    }
    fn slope(&self, i: usize) -> f32 {
        let a = self.points[i];
        let b = self.points[i + 1];
        (b[1] - a[1]) / (b[0] - a[0])
    }
    fn tangent(&self, i: usize) -> f32 {
        if i == 0 {
            return self.slope(0);
        }
        if i + 1 == self.points.len() {
            return self.slope(i - 1);
        }
        let a = self.slope(i - 1);
        let b = self.slope(i);
        if a * b <= 0. {
            return 0.;
        }
        let h0 = self.points[i][0] - self.points[i - 1][0];
        let h1 = self.points[i + 1][0] - self.points[i][0];
        let w0 = 2. * h1 + h0;
        let w1 = h1 + 2. * h0;
        (w0 + w1) / (w0 / a + w1 / b)
    }
    /// The identity over the whole domain: points on the diagonal from black to white or
    /// above. A curve whose ends are inside 0–1 clamps the rest, so it is not one.
    pub fn is_identity(&self) -> bool {
        self.points.first() == Some(&[0., 0.])
            && self.points.last().is_some_and(|p| p[0] >= 1.)
            && self.points.iter().all(|p| p[0] == p[1])
    }
    /// The curve's slope at its last point, before the output is clamped to 0–1: a
    /// natural spline's own derivative there (which is negative where the spline
    /// overshoots white), a legacy monotone curve's end tangent, a linear curve's last
    /// segment. Camera Raw continues a point curve above white along it in HDR
    /// ([`super::hdr_curve`]).
    pub fn end_slope(&self) -> f32 {
        if self.natural && self.smooth {
            return NaturalSpline::new(&self.points).end_slope() as f32;
        }
        let last = self.points.len() - 1;
        if self.smooth {
            self.tangent(last)
        } else {
            self.slope(last - 1)
        }
    }
    /// The curve at `n` inputs evenly spaced from 0 to 1, for drawing it:
    /// `[input, output]` each. Fewer than two give the two ends.
    pub fn sampled(&self, n: usize) -> Vec<[f32; 2]> {
        let n = n.max(2);
        (0..n)
            .map(|i| {
                let x = i as f32 / (n - 1) as f32;
                [x, self.evaluate(x)]
            })
            .collect()
    }
    /// The curve at `x`, where `top` is 1 for the curve as SDR has it, cut at white, or up
    /// to [`TOP`] for one that goes on above it: as in HDR ([`Self::unbounded`]), held within
    /// 0–`top`.
    pub fn evaluate_to(&self, x: f32, top: f32) -> f32 {
        if top <= 1. {
            return self.evaluate(x);
        }
        self.unbounded(x).clamp(0., top)
    }
    /// The curve at `x` as in HDR, along its end slope beyond its last point, and also where
    /// it leaves the scale.
    pub fn unbounded(&self, x: f32) -> f32 {
        let [end, value] = self.points[self.points.len() - 1];
        if x > end {
            value + self.end_slope() * (x - end)
        } else if self.natural && self.smooth {
            NaturalSpline::new(&self.points).unclamped(x)
        } else {
            self.evaluate(x)
        }
    }
    pub fn evaluate(&self, x: f32) -> f32 {
        if self.natural && self.smooth {
            return NaturalSpline::new(&self.points).evaluate(x);
        }
        let x = x.clamp(0., 1.);
        let i = self
            .points
            .partition_point(|p| p[0] <= x)
            .saturating_sub(1)
            .min(self.points.len() - 2);
        let a = self.points[i];
        let b = self.points[i + 1];
        let h = b[0] - a[0];
        let t = (x - a[0]) / h;
        if !self.smooth {
            return a[1] * (1. - t) + b[1] * t;
        }
        let t2 = t * t;
        let t3 = t2 * t;
        ((2. * t3 - 3. * t2 + 1.) * a[1]
            + (t3 - 2. * t2 + t) * h * self.tangent(i)
            + (-2. * t3 + 3. * t2) * b[1]
            + (t3 - t2) * h * self.tangent(i + 1))
        .clamp(a[1].min(b[1]), a[1].max(b[1]))
    }
    /// Scales this point curve by a mask's `CorrectionAmount` (`0..=2`), matching
    /// Camera Raw 19.0.1's `[0, 255]` integer-knot scaling and resampling:
    ///
    /// - `0 <= a <= 1`: scales the first knot toward `(0, 0)`, the last toward
    ///   `(255, 255)`, and interior knots vertically toward the diagonal (`y = x`),
    ///   rounding half-up on the `[0, 255]` grid.
    /// - `1 < a <= 2`: forms `g = scale_for_mask(a - 1)` and composes `g(f(x))`:
    ///   2-point curves spanning to white (`x₁ == 1`) anchored at black (`y₀ == 0`)
    ///   remain 2-point lines, while all other curves resample 16 evenly spaced knots
    ///   `x_k = 17·k / 255` (`k = 0..=15`) rounded half-up to `[0, 255]` and refit a
    ///   natural cubic spline.
    ///
    /// Both SDR (`CurveLut`) and HDR (`HdrPointCurve`, whose above-white extension
    /// follows the refitted spline's end slope) share this exact scaled curve.
    pub fn scale_for_mask(&self, amount: f32) -> Self {
        if !amount.is_finite() || self.points.len() < 2 {
            return self.clone();
        }
        let a = amount.clamp(0., 2.) as f64;
        if (a - 1.).abs() < 1e-6 {
            return self.clone();
        }
        if a <= 0. {
            return Self::default();
        }
        let rhalf = |v: f64| (v + 0.5).floor().clamp(0., 255.);
        let scale_01 = |t: f64| -> Self {
            let last = self.points.len() - 1;
            let mut points = Vec::with_capacity(self.points.len());
            let mut prev_nx = 0f64;
            for (i, &[px, py]) in self.points.iter().enumerate() {
                let (x, y) = (px as f64 * 255., py as f64 * 255.);
                let (nx, ny) = if i == 0 {
                    // Keep strictly below the next knot even for sub-integer float curves.
                    let cap = (self.points[1][0] as f64 * 255. - 0.125).max(0.);
                    (rhalf(t * x).min(cap), rhalf(t * y))
                } else if i == last {
                    // Floor against the previous knot's computed x so 2-point sub-integer
                    // curves never collapse onto duplicate x coordinates when both move.
                    let floor = (prev_nx + 0.125).min(255.);
                    (
                        rhalf(255. + t * (x - 255.)).max(floor),
                        rhalf(255. + t * (y - 255.)),
                    )
                } else {
                    (x, rhalf(x + t * (y - x)))
                };
                prev_nx = nx;
                points.push([(nx / 255.) as f32, (ny / 255.) as f32]);
            }
            Self {
                points,
                smooth: self.smooth,
                natural: self.natural,
            }
        };
        if a <= 1. {
            return scale_01(a);
        }
        let g = scale_01(a - 1.);
        if self.points.len() == 2 && self.points[0][1] == 0. && self.points[1][0] == 1. {
            let f0x = self.points[0][0] as f64 * 255.;
            let f1x = self.points[1][0] as f64 * 255.;
            let f1y = self.points[1][1] as f64 * 255.;
            let g0x = g.points[0][0] as f64 * 255.;
            let y1 = rhalf(g.evaluate(self.points[1][1]) as f64 * 255.);
            let x0 = if f1y <= 1e-6 {
                0.
            } else {
                rhalf(f0x + (f1x - f0x) * (g0x / f1y)).min((f1x - 0.125).max(f0x))
            };
            return Self {
                points: vec![
                    [(x0 / 255.) as f32, 0.],
                    [(f1x / 255.) as f32, (y1 / 255.) as f32],
                ],
                smooth: true,
                natural: true,
            };
        }
        let points = (0..16)
            .map(|k| {
                let x = (17 * k) as f32 / 255.;
                let y = rhalf(g.evaluate(self.evaluate(x)) as f64 * 255.) / 255.;
                [x, y as f32]
            })
            .collect();
        Self {
            points,
            smooth: true,
            natural: true,
        }
    }
}
/// Natural cubic spline: zero second derivatives at the two control endpoints.
/// Unlike the legacy monotone interpolator this permits smooth overshoot,
/// clipped only to the output range. Endpoint clipping follows the point domain.
struct NaturalSpline {
    points: Vec<[f64; 2]>,
    second: Vec<f64>,
}
impl NaturalSpline {
    fn new(points: &[[f32; 2]]) -> Self {
        let points: Vec<_> = points.iter().map(|p| [p[0] as f64, p[1] as f64]).collect();
        let n = points.len();
        let mut second = vec![0.; n];
        let mut upper = vec![0.; n];
        for i in 1..n - 1 {
            let left = points[i][0] - points[i - 1][0];
            let right = points[i + 1][0] - points[i][0];
            let diagonal = 2. * (left + right) - left * upper[i - 1];
            let rhs = 6.
                * ((points[i + 1][1] - points[i][1]) / right
                    - (points[i][1] - points[i - 1][1]) / left);
            upper[i] = right / diagonal;
            second[i] = (rhs - left * second[i - 1]) / diagonal;
        }
        for i in (1..n - 1).rev() {
            second[i] -= upper[i] * second[i + 1];
        }
        Self { points, second }
    }
    /// The derivative at the last point, where the second derivative is 0.
    fn end_slope(&self) -> f64 {
        let n = self.points.len();
        let [a, b] = [self.points[n - 2], self.points[n - 1]];
        let h = b[0] - a[0];
        (b[1] - a[1]) / h + h * self.second[n - 2] / 6.
    }
    fn evaluate(&self, x: f32) -> f32 {
        self.unclamped(x).clamp(0., 1.)
    }
    /// The spline between its end points and held beyond them, also where it leaves 0–1.
    fn unclamped(&self, x: f32) -> f32 {
        let x = x as f64;
        let last = self.points.len() - 1;
        if x <= self.points[0][0] {
            return self.points[0][1] as f32;
        }
        if x >= self.points[last][0] {
            return self.points[last][1] as f32;
        }
        let i = self
            .points
            .partition_point(|p| p[0] <= x)
            .saturating_sub(1)
            .min(last - 1);
        let h = self.points[i + 1][0] - self.points[i][0];
        let a = (self.points[i + 1][0] - x) / h;
        let b = (x - self.points[i][0]) / h;
        (a * self.points[i][1]
            + b * self.points[i + 1][1]
            + ((a * a * a - a) * self.second[i] + (b * b * b - b) * self.second[i + 1]) * h * h
                / 6.) as f32
    }
}

/// A curve sampled at 4097 points over 0..=1, read with linear interpolation: how
/// the pipeline, the GPU port, the curve editor and camera profile looks all
/// evaluate a tone curve. It serializes as its 4097 samples.
///
/// The samples (16 KiB) live on the heap. A render's curve set holds eight of these
/// tables, and Rayon can nest whole renders on one worker thread while it waits for
/// a join, so tables held inline put several copies of that set on a 2 MiB stack at
/// once and overflowed it.
#[derive(Clone, Debug, PartialEq)]
pub struct CurveLut(Box<[f32; 4097]>);
impl CurveLut {
    /// The table whose sample `i` is `f(i)`.
    pub fn from_fn(f: impl FnMut(usize) -> f32) -> Self {
        let samples: Box<[f32]> = (0..4097).map(f).collect();
        Self(samples.try_into().expect("4097 samples"))
    }
    pub fn new(curve: &ToneCurve) -> Self {
        if curve.natural && curve.smooth {
            let spline = NaturalSpline::new(&curve.points);
            Self::from_fn(|i| spline.evaluate(i as f32 / 4096.))
        } else {
            Self::from_fn(|i| curve.evaluate(i as f32 / 4096.))
        }
    }
    /// The table of an edit's own curve in HDR, over 0..=`top`, not cut at white.
    pub(crate) fn hdr(curve: &ToneCurve, top: f32) -> Self {
        let at = |i: usize| i as f32 / 4096. * top;
        if curve.natural && curve.smooth {
            let spline = NaturalSpline::new(&curve.points);
            Self::from_fn(|i| spline.unclamped(at(i)).max(0.))
        } else {
            Self::from_fn(|i| curve.evaluate(at(i)))
        }
    }
    pub fn values(&self) -> &[f32; 4097] {
        &self.0
    }
    /// Whether every sample is its input, to rounding.
    pub fn is_identity(&self) -> bool {
        self.0
            .iter()
            .enumerate()
            .all(|(i, y)| (y - i as f32 / 4096.).abs() < 1e-6)
    }
    pub fn evaluate(&self, x: f32) -> f32 {
        let p = x.clamp(0., 1.) * 4096.;
        let i = (p as usize).min(4095);
        let t = p - i as f32;
        self.0[i] * (1. - t) + self.0[i + 1] * t
    }
    /// The same interpolation written as a step from the lower sample, as camera
    /// profile looks have always evaluated their curve. It can round differently
    /// from [`evaluate`](Self::evaluate) in the last bit, and saved edits must keep
    /// rendering exactly as they did.
    pub fn evaluate_as_look(&self, x: f32) -> f32 {
        let p = x.clamp(0., 1.) * 4096.;
        let i = (p as usize).min(4095);
        self.0[i] + (self.0[i + 1] - self.0[i]) * (p - i as f32)
    }
}

impl Serialize for CurveLut {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_slice().serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for CurveLut {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let samples = Vec::<f32>::deserialize(deserializer)?;
        let len = samples.len();
        Box::<[f32; 4097]>::try_from(samples.into_boxed_slice())
            .map(Self)
            .map_err(|_| serde::de::Error::invalid_length(len, &"4097 curve samples"))
    }
}

/// Photoshop's luma weights with which Camera Raw 18.7's Refine Saturation measures a
/// color's lightness in encoded ProPhoto RGB (measured to `[0.3000, 0.5900, 0.1100]` on
/// the synthetic chart).
const REFINE_LUMA: [f32; 3] = [0.30, 0.59, 0.11];

/// Camera Raw 18.7's C1-smooth hue-preserving master point curve on encoded ProPhoto RGB.
///
/// Plain DNG RGBTone evaluates the curve at `lo` and `hi`, which creates a derivative kink
/// wherever two channels cross (`mid == lo` or `mid == hi`). Camera Raw pulls the two
/// evaluation points inward toward `mid` by `u = 0.5 * h * (1 - h)` where
/// `h = (mid - lo) / (hi - lo)`, extrapolates the secant through `(a_in, curve(a_in))`
/// and `(b_in, curve(b_in))` back to `lo` and `hi`, clamps those endpoints (`0..=1` when
/// `white_bound`, `>= 0` in HDR), and maps `mid` linearly between them so
/// `(mid - lo) / (hi - lo)` is preserved exactly. For any affine curve this reduces
/// identically to applying `curve` per channel.
fn master_tone(p: [f32; 3], curve: impl Fn(f32) -> f32, white_bound: bool) -> [f32; 3] {
    let bound = |v: f32| {
        if white_bound {
            v.clamp(0., 1.)
        } else {
            v.max(0.)
        }
    };
    let lo = p[0].min(p[1]).min(p[2]);
    let hi = p[0].max(p[1]).max(p[2]);
    let diff = hi - lo;
    if diff <= 1e-8 {
        return [bound(curve(lo)); 3];
    }
    let mid = (p[0] + p[1] + p[2] - lo - hi).clamp(lo, hi);
    let h = (mid - lo) / diff;
    let u = 0.5 * h * (1. - h);
    let fa = curve(lo + u * (hi - mid));
    let fb = curve(hi - u * (mid - lo));
    let span = (fb - fa) / (1. - u);
    let a = bound(fa - span * u * (1. - h));
    let b = bound(fb + span * u * h);
    p.map(|v| a + (b - a) * ((v - lo) / diff))
}

/// Camera Raw 18.7's master point curve with Refine Saturation (`amount` in 0–1; values
/// above 1 render as 1) on encoded ProPhoto RGB `input`.
///
/// At 1 this renders the C1-smooth hue-preserving master curve. At 0 the color keeps its
/// channel differences from `input` and takes its Photoshop luma (`0.30 R + 0.59 G + 0.11 B`)
/// from the per-channel curved color `[curve(R), curve(G), curve(B)]`, scaled down only as
/// far as needed to stay within 0–1. Intermediate amounts blend linearly between 0 and 1.
pub fn apply_master(input: [f32; 3], curve: impl Fn(f32) -> f32, amount: f32) -> [f32; 3] {
    apply_master_inner(input, curve, amount, true)
}

/// [`apply_master`] in an HDR master, on values that go on above white: kept within 0
/// but not within 1 ([`super::hdr_curve::apply_master`]).
pub(crate) fn apply_master_unbounded_above(
    input: [f32; 3],
    curve: impl Fn(f32) -> f32,
    amount: f32,
) -> [f32; 3] {
    apply_master_inner(input, curve, amount, false)
}

fn apply_master_inner(
    input: [f32; 3],
    curve: impl Fn(f32) -> f32,
    amount: f32,
    white_bound: bool,
) -> [f32; 3] {
    let curved = master_tone(input, &curve, white_bound);
    let amount = amount.clamp(0., 1.);
    if amount == 1. {
        return curved;
    }
    let bound = |v: f32| {
        if white_bound {
            v.clamp(0., 1.)
        } else {
            v.max(0.)
        }
    };
    let per_channel = input.map(|v| bound(curve(v)));
    refine(input, curved, per_channel, amount, white_bound)
}

/// Lightroom's Refine Saturation on the master point curve, in encoded ProPhoto RGB:
/// `input` before the curve, `curved` after the hue-preserving master curve, and
/// `per_channel` after applying the curve to each channel independently. At 0 the color
/// keeps its channel differences from `input` and takes its luma from `per_channel`,
/// scaled down only as far as it must to stay within 0–1. Other amounts blend linearly
/// toward `curved`, and amounts above 1 render as 1, as Camera Raw does.
#[cfg(test)]
pub(crate) fn refine_saturation(
    input: [f32; 3],
    curved: [f32; 3],
    per_channel: [f32; 3],
    amount: f32,
) -> [f32; 3] {
    refine(input, curved, per_channel, amount, true)
}

/// [`refine_saturation`] in an HDR master, on values that go on above white: kept within
/// 0 but not within 1 ([`super::hdr_curve::refine_saturation`]).
#[cfg(test)]
pub(crate) fn refine_saturation_unbounded_above(
    input: [f32; 3],
    curved: [f32; 3],
    per_channel: [f32; 3],
    amount: f32,
) -> [f32; 3] {
    refine(input, curved, per_channel, amount, false)
}

fn refine(
    input: [f32; 3],
    curved: [f32; 3],
    per_channel: [f32; 3],
    amount: f32,
    white_bound: bool,
) -> [f32; 3] {
    let amount = amount.clamp(0., 1.);
    if amount == 1. {
        return curved;
    }
    let luma = |p: [f32; 3]| (0..3).map(|c| p[c] * REFINE_LUMA[c]).sum::<f32>();
    let target = luma(per_channel);
    let base = luma(input);
    let offset = input.map(|v| v - base);
    let high = offset.into_iter().fold(0f32, f32::max);
    let low = offset.into_iter().fold(0f32, f32::min);
    let mut scale = 1f32;
    if white_bound && high > 1e-6 {
        scale = scale.min((1. - target) / high);
    }
    if low < -1e-6 {
        scale = scale.min(target / -low);
    }
    let scale = scale.max(0.);
    std::array::from_fn(|c| {
        let kept = target + offset[c] * scale;
        kept + (curved[c] - kept) * amount
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    /// An edit's own curve can have points up to four stops above white, which every other
    /// curve refuses, and cut at white it is the one Camera Raw writes beside it.
    #[test]
    fn a_curve_above_white_is_cut_at_white_for_sdr() {
        let units = |points: &[[i32; 2]]| ToneCurve {
            points: points.iter().map(|p| p.map(|v| v as f32 / 255.)).collect(),
            ..Default::default()
        };
        let curve = units(&[[0, 0], [209, 309], [344, 452], [500, 500]]);
        assert!(curve.validate().is_err());
        curve.validate_extended().unwrap();
        assert!(units(&[[0, 0], [501, 300]]).validate_extended().is_err());
        assert!(curve.reaches_above_white() && !ToneCurve::default().reaches_above_white());
        // Without a point at white, 16 even ones; SDR renders the curve itself.
        let cut = curve.cut_at_white();
        cut.validate().unwrap();
        assert_eq!(cut.points.len(), 16);
        for x in [0.1, 0.4, 0.7, 0.9, 1.] {
            assert!((cut.evaluate(x) - curve.evaluate(x)).abs() < 0.01, "{x}");
        }
        assert_eq!(curve.evaluate(0.9), 1.);
        assert_eq!(CurveLut::new(&curve).evaluate(0.9), 1.);
        // With one, the points up to it, unless they already lie above white.
        let pulled = units(&[[0, 0], [255, 255], [500, 476]]);
        assert_eq!(pulled.cut_at_white(), ToneCurve::default());
        let lifted = units(&[[0, 0], [128, 300], [255, 400], [500, 500]]);
        assert_eq!(lifted.cut_at_white().points.len(), 16);
        lifted.cut_at_white().validate().unwrap();
        // On the diagonal it changes nothing, in SDR or HDR.
        assert!(units(&[[0, 0], [255, 255], [500, 500]]).is_identity());
        assert!(!pulled.is_identity());
        // Points added and moved for SDR stay at white or below.
        let mut moved = pulled;
        assert!(moved.move_point(1, [1.4, 1.4]));
        assert_eq!(moved.points[1], [1., 1.]);
        moved.move_point_to(1, [1.4, 1.4], TOP);
        assert_eq!(moved.points[1], [1.4, 1.4]);
        assert_eq!(moved.insert_to([1.7, 3.], TOP), Inserted::Added(2));
        assert_eq!(moved.points[2], [1.7, TOP]);
        // A legacy curve has to end at white, so it stays there whatever is shown.
        let mut legacy: ToneCurve = serde_json::from_str("[0.0,0.2,0.5,0.8,1.0]").unwrap();
        assert_eq!(legacy.insert_to([1.5, 1.5], TOP), Inserted::Existing(4));
        assert!(legacy.move_point_to(3, [0.8, 1.6], TOP));
        assert_eq!(legacy.points[3], [0.8, 1.]);
        legacy.validate().unwrap();
        legacy.points[3][1] = 1.5;
        assert!(legacy.validate_extended().is_err());
        let straight = ToneCurve {
            smooth: false,
            ..units(&[[0, 0], [255, 128], [459, 459]])
        };
        assert!(straight.validate_extended().is_err());
        // The first point stays within what is shown too.
        let mut above = units(&[[0, 0], [400, 500]]);
        assert!(above.move_point(0, [1.4, 0.]));
        assert_eq!(above.points[0], [1., 0.]);
        // White as the first point leaves no curve below it to keep.
        let bright = units(&[[255, 100], [500, 476]]).cut_at_white();
        assert_eq!(bright.points.len(), 16);
        bright.validate().unwrap();
    }
    /// Neighbours closer than `move_point`'s 0.0005 margin, which `validate`
    /// allows, leave the point movable towards the room there is and keep the
    /// curve valid; they don't panic.
    #[test]
    fn moving_a_point_between_close_neighbours_keeps_the_curve_valid() {
        let dense = |points: Vec<[f32; 2]>| {
            let curve = ToneCurve {
                points,
                smooth: true,
                natural: true,
            };
            curve.validate().unwrap();
            curve
        };
        let cases = [
            // Interior: neighbours 0.00099 apart.
            (
                dense(vec![
                    [0., 0.],
                    [0.5, 0.5],
                    [0.500495, 0.6],
                    [0.50099, 0.7],
                    [1., 1.],
                ]),
                2,
            ),
            // The black end, with the next point 0.000495 in.
            (dense(vec![[0., 0.], [0.000495, 0.1], [1., 1.]]), 0),
            // The white end, with the point before it 0.000495 short.
            (dense(vec![[0., 0.], [0.999505, 0.9], [1., 1.]]), 2),
        ];
        for (curve, i) in cases {
            for x in [0., 0.5, 1.] {
                let mut moved = curve.clone();
                assert!(moved.move_point(i, [x, 0.3]));
                moved.validate().unwrap();
                assert_eq!(moved.points[i][1], 0.3);
            }
            // A vertical drag keeps the point's own input.
            let mut lifted = curve.clone();
            lifted.move_point(i, [curve.points[i][0], 0.3]);
            assert_eq!(lifted.points[i][0], curve.points[i][0]);
        }
    }
    #[test]
    fn a_table_serializes_as_its_samples_and_reads_back_only_whole() {
        let lut = CurveLut::from_fn(|i| i as f32 / 4096.);
        let json = serde_json::to_string(&lut).unwrap();
        let samples: Vec<f32> = serde_json::from_str(&json).unwrap();
        assert_eq!(samples.as_slice(), lut.values().as_slice());
        assert_eq!(serde_json::from_str::<CurveLut>(&json).unwrap(), lut);
        assert!(serde_json::from_str::<CurveLut>("[0.0, 1.0]").is_err());
    }
    #[test]
    fn natural_curve_matches_independent_cubic_reference() {
        let curve = ToneCurve {
            points: vec![
                [0., 0.],
                [0.25, 0.125],
                [0.5, 0.625],
                [0.75, 0.875],
                [1., 1.],
            ],
            smooth: true,
            natural: true,
        };
        // Golden samples generated independently with SciPy's natural cubic solver.
        let reference = [
            (0.125, 0.018973214),
            (0.375, 0.36495536),
            (0.625, 0.78683036),
            (0.875, 0.94084823),
        ];
        let lut = CurveLut::new(&curve);
        for (x, y) in reference {
            assert!(
                (lut.evaluate(x) - y).abs() < 1e-6,
                "{} vs {}",
                lut.evaluate(x),
                y
            );
        }
    }
    #[test]
    fn saved_curves_keep_legacy_interpolation_and_new_endpoints_clip() {
        let old: ToneCurve =
            serde_json::from_str(r#"{"points":[[0,0],[0.4,0.7],[1,1]],"smooth":true}"#).unwrap();
        assert!(!old.natural);
        let new = ToneCurve {
            points: vec![[0.2, 0.1], [0.6, 0.9]],
            smooth: true,
            natural: true,
        };
        new.validate().unwrap();
        assert_eq!(new.evaluate(0.), 0.1);
        assert_eq!(new.evaluate(1.), 0.9);
        assert!((new.evaluate(0.4) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn insert_move_remove_and_endpoints() -> Result<()> {
        let mut c = ToneCurve::default();
        assert_eq!(c.insert([0.4, 0.3]), Inserted::Added(1));
        assert_eq!(c.insert([0.4005, 0.9]), Inserted::Existing(1));
        assert!(c.move_point(1, [0.65, 0.7]));
        assert_eq!(c.points[1], [0.65, 0.7]);
        assert!(c.move_point(0, [0.2, 0.1]));
        assert_eq!(c.points[0], [0.2, 0.1]);
        let before = c.clone();
        assert!(!c.move_point(3, [0.5, 0.5]), "no point 3");
        assert_eq!(c, before);
        assert!(!c.remove(0));
        assert!(c.remove(1));
        assert_eq!(c.points.len(), 2);
        c.validate()
    }
    #[test]
    fn a_curve_is_sampled_evenly_from_end_to_end() {
        let mut c = ToneCurve::default();
        c.insert([0.5, 0.7]);
        let s = c.sampled(5);
        assert_eq!(s.len(), 5);
        assert_eq!((s[0][0], s[4][0]), (0., 1.));
        assert_eq!(s[2], [0.5, c.evaluate(0.5)]);
        assert_eq!(c.sampled(0).len(), 2);
    }
    #[test]
    fn a_full_curve_takes_no_point_and_says_so() {
        let mut c = ToneCurve::default();
        for k in 1..MAX_POINTS - 1 {
            assert!(matches!(
                c.insert([k as f32 / 40., 0.5]),
                Inserted::Added(_)
            ));
        }
        assert_eq!(c.points.len(), MAX_POINTS);
        let before = c.clone();
        assert_eq!(c.insert([0.99, 0.2]), Inserted::Full(MAX_POINTS - 1));
        assert_eq!(c, before);
    }
    #[test]
    fn legacy_curve_keeps_exact_linear_shape() -> Result<()> {
        let c: ToneCurve = serde_json::from_str("[0.1,0.2,0.55,0.8,1.0]")?;
        assert!(!c.smooth);
        assert!((c.evaluate(0.375) - 0.375).abs() < 1e-6);
        let loaded: ToneCurve = serde_json::from_str(&serde_json::to_string(&c)?)?;
        assert_eq!(c, loaded);
        Ok(())
    }
    #[test]
    fn smooth_curve_hits_points_is_monotonic_and_has_no_overshoot() {
        let c = ToneCurve {
            points: vec![[0., 0.05], [0.12, 0.06], [0.4, 0.5], [0.8, 0.9], [1., 0.95]],
            smooth: true,
            natural: false,
        };
        let mut prev = 0.;
        for i in 0..=10000 {
            let y = c.evaluate(i as f32 / 10000.);
            assert!(y + 1e-6 >= prev);
            assert!((0.05..=0.95).contains(&y));
            prev = y;
        }
        for [x, y] in &c.points {
            assert!((c.evaluate(*x) - y).abs() < 1e-6);
        }
        for [x, _] in &c.points[1..c.points.len() - 1] {
            let left = (c.evaluate(*x) - c.evaluate(x - 0.0001)) / 0.0001;
            let right = (c.evaluate(x + 0.0001) - c.evaluate(*x)) / 0.0001;
            assert!((left - right).abs() < 0.01);
        }
    }
    #[test]
    fn lut_tracks_spline() {
        let c = ToneCurve {
            points: vec![[0., 0.], [0.3, 0.1], [0.6, 0.8], [1., 1.]],
            smooth: true,
            natural: false,
        };
        let lut = CurveLut::new(&c);
        for i in 0..1000 {
            let x = i as f32 / 1000.;
            assert!((c.evaluate(x) - lut.evaluate(x)).abs() < 1e-5);
        }
    }
    #[test]
    fn nonmonotonic_creative_curve_stays_in_range() -> Result<()> {
        let c = ToneCurve {
            points: vec![[0., 0.], [0.25, 0.8], [0.7, 0.1], [1., 1.]],
            smooth: true,
            natural: false,
        };
        c.validate()?;
        for i in 0..1000 {
            assert!((0. ..=1.).contains(&c.evaluate(i as f32 / 1000.)));
        }
        Ok(())
    }

    #[test]
    fn apply_master_is_exact_on_affine_curves_preserves_hue_and_is_c1_smooth() {
        // Affine curve: reduces identically to f(p) at Refine Saturation = 100.
        let affine = |x: f32| (0.7 * x + 0.15).clamp(0., 1.);
        for p in [
            [0.85, 0.55, 0.10],
            [0.20, 0.70, 0.90],
            [0.50, 0.50, 0.50],
            [0.0, 0.30, 1.0],
        ] {
            let got = apply_master(p, affine, 1.);
            let want = p.map(affine);
            for c in 0..3 {
                assert!(
                    (got[c] - want[c]).abs() < 1e-6,
                    "{p:?}: {got:?} vs {want:?}"
                );
            }
        }

        // Strong S-curve: preserves encoded hue (mid - lo) / (hi - lo) even when
        // extrapolated endpoints clip to 0 or 1.
        let s = ToneCurve {
            points: vec![
                [0., 0.],
                [64. / 255., 28. / 255.],
                [128. / 255., 128. / 255.],
                [192. / 255., 228. / 255.],
                [1., 1.],
            ],
            ..Default::default()
        };
        let lut = CurveLut::new(&s);
        for p in [[0.833, 0.6445, 0.2894], [0.9126, 0.2808, 0.0]] {
            let out = apply_master(p, |x| lut.evaluate(x), 1.);
            let hue = |v: [f32; 3]| {
                let mut s = v;
                s.sort_by(f32::total_cmp);
                (s[1] - s[0]) / (s[2] - s[0])
            };
            assert!((hue(out) - hue(p)).abs() < 1e-5, "{p:?} -> {out:?}");
        }

        // C1 smoothness across channel crossings (G crossing B at 0.25 with R = 0.85):
        // left and right finite differences of R with respect to G agree at G == B.
        let eps = 1e-3f32;
        let below = apply_master([0.85, 0.25 - eps, 0.25], |x| lut.evaluate(x), 1.);
        let at = apply_master([0.85, 0.25, 0.25], |x| lut.evaluate(x), 1.);
        let above = apply_master([0.85, 0.25 + eps, 0.25], |x| lut.evaluate(x), 1.);
        for c in 0..3 {
            let left = (at[c] - below[c]) / eps;
            let right = (above[c] - at[c]) / eps;
            assert!(
                (left - right).abs() < 0.02,
                "kink on channel {c}: left={left} right={right}"
            );
        }
    }

    #[test]
    fn scale_for_mask_matches_camera_raw_above_amount_100() {
        let curve = |pts: &[(u8, u8)]| ToneCurve {
            points: pts
                .iter()
                .map(|&(x, y)| [x as f32 / 255., y as f32 / 255.])
                .collect(),
            ..Default::default()
        };
        // Camera Raw 19.0.1 measured above-white end slopes for bright (0,0)(128,160)(255,255):
        // note the non-monotonic jump from 1.00 -> 1.01 -> 1.05 -> 1.25 -> 1.50 -> 2.00 caused by
        // 16-knot [0, 255] integer resampling before natural-spline refitting.
        let bright = curve(&[(0, 0), (128, 160), (255, 255)]);
        for (amt, want_slope) in [
            (0.50, 0.8115),
            (1.00, 0.6230),
            (1.01, 0.6715),
            (1.05, 0.5712),
            (1.10, 0.5730),
            (1.25, 0.6127),
            (1.50, 0.5538),
            (1.75, 0.4950),
            (2.00, 0.4357),
        ] {
            let s = bright.scale_for_mask(amt);
            assert!(s.validate().is_ok(), "amt={amt}");
            assert!(
                (s.end_slope() - want_slope).abs() < 5e-3,
                "bright amt={amt}: got {} want {want_slope}",
                s.end_slope()
            );
        }
        // Dark and S-curve at 1.50 and 2.00.
        let dark = curve(&[(0, 0), (128, 100), (255, 255)]);
        assert!((dark.scale_for_mask(1.50).end_slope() - 1.5255).abs() < 5e-3);
        assert!((dark.scale_for_mask(2.00).end_slope() - 1.7778).abs() < 5e-3);
        let scurve = curve(&[(0, 0), (64, 48), (128, 128), (192, 208), (255, 255)]);
        assert!((scurve.scale_for_mask(1.50).end_slope() - 0.5415).abs() < 5e-3);
        assert!((scurve.scale_for_mask(2.00).end_slope() - 0.4224).abs() < 5e-3);
        // 2-point curves anchored at black stay 2-point lines; lifted black resamples 16 knots.
        let crush = curve(&[(0, 0), (255, 225)]);
        let crush15 = crush.scale_for_mask(1.50);
        assert_eq!(crush15.points.len(), 2);
        assert!((crush15.end_slope() - 0.8314).abs() < 5e-3);
        let rblack = curve(&[(30, 0), (255, 255)]);
        let rblack15 = rblack.scale_for_mask(1.50);
        assert_eq!(rblack15.points.len(), 2);
        assert!((rblack15.end_slope() - 1.2028).abs() < 5e-3);
        let lift = curve(&[(0, 30), (255, 255)]);
        let lift15 = lift.scale_for_mask(1.50);
        assert_eq!(lift15.points.len(), 16);
        assert!((lift15.end_slope() - 0.8239).abs() < 5e-3);
        assert!(bright.scale_for_mask(0.).is_identity());
        assert_eq!(bright.scale_for_mask(f32::NAN), bright);
        // Sub-integer adjacent knots never collide when endpoints round to [0, 255].
        let tight = ToneCurve {
            points: vec![[0.1, 0.], [0.1005, 0.5], [1., 1.]],
            ..Default::default()
        };
        let tight_scaled = tight.scale_for_mask(1.99);
        assert!(tight_scaled.validate().is_ok());
        assert!(tight_scaled.end_slope().is_finite());
        // 2-point curves ending left of white resample g(f(x)) above Amount 100% rather
        // than freezing at Amount 100%, and narrow 2-point curves never retreat x0.
        let left_end = ToneCurve {
            points: vec![[0., 0.], [0.8, 1.]],
            ..Default::default()
        };
        let left_100 = left_end.scale_for_mask(1.0);
        let left_150 = left_end.scale_for_mask(1.5);
        let left_200 = left_end.scale_for_mask(2.0);
        assert_eq!(left_150.points.len(), 16);
        assert!(left_150.validate().is_ok() && left_200.validate().is_ok());
        assert!(
            left_150.evaluate(0.5) > left_100.evaluate(0.5) + 0.04,
            "left-of-white 2-point curve must steepen at Amount 150%: 100%={} 150%={}",
            left_100.evaluate(0.5),
            left_150.evaluate(0.5),
        );
        assert!(
            left_200.evaluate(0.5) > left_150.evaluate(0.5) + 0.04,
            "left-of-white 2-point curve must steepen further at Amount 200%: 150%={} 200%={}",
            left_150.evaluate(0.5),
            left_200.evaluate(0.5),
        );
        let narrow = ToneCurve {
            points: vec![[0.999, 0.], [1., 1.]],
            ..Default::default()
        };
        let narrow_150 = narrow.scale_for_mask(1.5);
        assert!(narrow_150.validate().is_ok());
        assert!(
            narrow_150.points[0][0] >= narrow.points[0][0],
            "narrow 2-point curve must not retreat x0: {} < {}",
            narrow_150.points[0][0],
            narrow.points[0][0],
        );
        // 2-point sub-integer curves straddling a half-integer must never collapse onto
        // duplicate x coordinates or produce NaNs at Amount < 1 or Amount = 2.0.
        for smooth in [true, false] {
            let straddle = ToneCurve {
                points: vec![[127.6 / 255., 0.2], [128.4 / 255., 0.8]],
                smooth,
                natural: true,
            };
            assert!(straddle.validate().is_ok());
            for amt in [0.9999, 1.5, 2.0] {
                let scaled = straddle.scale_for_mask(amt);
                assert!(
                    scaled.validate().is_ok(),
                    "smooth={smooth} amt={amt}: {:?}",
                    scaled.points
                );
                assert!(scaled.end_slope().is_finite());
                let lut = CurveLut::new(&scaled);
                assert!(lut.0.iter().all(|v| v.is_finite()));
                assert!(lut.evaluate(0.5).is_finite());
            }
        }
    }
}
