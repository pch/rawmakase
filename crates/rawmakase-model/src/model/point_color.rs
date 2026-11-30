//! Point Color swatches as a recipe stores them (Color Mixer › Point Color): up to
//! eight sampled colors, each with Hue, Saturation and Luminance shifts, a Variance
//! and a selection range, in Camera Raw's units, and their text form in XMP and
//! catalogs. How they select and change colors is `develop::point_color`'s.
use crate::color::{hsv::hsv_to_rgb, srgb_encode};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// Camera Raw keeps at most eight swatches ("Only 8 samples are supported").
pub const MAX_SWATCHES: usize = 8;

/// One Point Color swatch, in Camera Raw's stored units (`crs:PointColors` and
/// `crs:ColorVariance`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PointColor {
    /// The sampled color: HSV hue in sixths of a turn (0–6), saturation (0–1) and
    /// value (linear, 0–1) of linear ProPhoto RGB.
    pub source: [f32; 3],
    /// Hue, Saturation and Luminance shifts, −1 to 1 (Lightroom's −100 to 100).
    pub shift: [f32; 3],
    /// Range, 0–1 (Lightroom's 0–100; 50 by default).
    pub range: f32,
    /// Hue range: outer and inner points, 0–1 across the swatch's hue window with the
    /// swatch at 0.5.
    pub hue_range: [f32; 4],
    /// Saturation range: outer and inner points on HSV saturation.
    pub saturation_range: [f32; 4],
    /// Luminance range: outer and inner points on sRGB-encoded HSV value.
    pub luminance_range: [f32; 4],
    /// Variance, −1 to 1 (Lightroom's −100 to 100).
    #[serde(default)]
    pub variance: f32,
    /// How the swatch renders: its adjustment, or (while Visualize Range is on, never
    /// saved) its selection.
    #[serde(skip)]
    pub view: SwatchView,
}

/// Point Color's Visualize Range: the selected swatch shows which colors it selects,
/// in color, with everything else gray.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwatchView {
    #[default]
    Adjust,
    VisualizeRange,
}

/// Swatches for a Visualize Range render of the one at `index`: every swatch as it
/// is, the selected one also showing its selection. `None` when there is no such
/// swatch.
pub fn visualize_range(list: &[PointColor], index: usize) -> Option<Vec<PointColor>> {
    list.get(index)?;
    let mut out = list.to_vec();
    out[index].view = SwatchView::VisualizeRange;
    Some(out)
}

/// The swatches as they adjust the photo, without Visualize Range.
pub fn without_visualization(list: &mut [PointColor]) {
    for p in list {
        p.view = SwatchView::Adjust;
    }
}

impl PointColor {
    /// A swatch sampled from a color, with Lightroom's default ranges and no shifts.
    pub fn sampled(source: [f32; 3]) -> Self {
        let around = |c: f32| [c - 0.73, c - 0.18, c + 0.18, c + 0.73].map(|v| v.clamp(0., 1.));
        Self {
            source,
            shift: [0.; 3],
            range: 0.5,
            hue_range: [0., 1. / 3., 2. / 3., 1.],
            saturation_range: around(source[1]),
            luminance_range: around(srgb_encode(source[2])),
            variance: 0.,
            view: SwatchView::Adjust,
        }
    }
    /// The sampled color as linear ProPhoto RGB.
    pub fn source_prophoto(&self) -> [f32; 3] {
        let [h, s, v] = self.source;
        hsv_to_rgb(h / 6. * TAU, s, v)
    }
    /// Whether Camera Raw accepts the swatch. It drops a swatch whose values are out
    /// of range, whose hue range has no inner span, or whose saturation or luminance
    /// range does not hold the sampled color between its inner points.
    pub fn is_valid(&self) -> bool {
        let [h, s, v] = self.source;
        let ordered = |r: &[f32; 4]| {
            r.iter().all(|x| (0. ..=1.).contains(x)) && r.windows(2).all(|w| w[0] <= w[1])
        };
        let holds = |r: &[f32; 4], x: f32| r[1] <= x + 1e-4 && x <= r[2] + 1e-4;
        (0. ..6.).contains(&h)
            && (0. ..=1.).contains(&s)
            && (0. ..=1.).contains(&v)
            && self.shift.iter().all(|x| (-1. ..=1.).contains(x))
            && (0. ..=1.).contains(&self.range)
            && (-1. ..=1.).contains(&self.variance)
            && ordered(&self.hue_range)
            && self.hue_range[1] < self.hue_range[2]
            && ordered(&self.saturation_range)
            && ordered(&self.luminance_range)
            && holds(&self.saturation_range, s)
            && holds(&self.luminance_range, srgb_encode(v))
    }
    /// Whether the swatch changes anything.
    pub fn is_active(&self) -> bool {
        self.shift != [0.; 3] || self.variance != 0.
    }
}

/// One of a swatch's three selection ranges, each four points from 0 to 1: the outer
/// points where the selection starts and the inner points where it is full. The
/// Range slider that scales them all is [`PointColor::range`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    Hue,
    Saturation,
    Luminance,
}

impl Range {
    /// The ranges in the order Lightroom shows them.
    pub const ALL: [Self; 3] = [Self::Hue, Self::Saturation, Self::Luminance];
}

/// What a range's inner points must keep, so Camera Raw accepts the swatch (see
/// [`PointColor::is_valid`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hold {
    /// Some span between the inner points (the hue range).
    InnerSpan,
    /// The sampled value between the inner points, in the range's units (HSV
    /// saturation, or sRGB-encoded HSV value).
    Value(f32),
}

impl PointColor {
    /// The points of one range.
    pub fn range_points(&self, range: Range) -> [f32; 4] {
        match range {
            Range::Hue => self.hue_range,
            Range::Saturation => self.saturation_range,
            Range::Luminance => self.luminance_range,
        }
    }
    fn range_points_mut(&mut self, range: Range) -> &mut [f32; 4] {
        match range {
            Range::Hue => &mut self.hue_range,
            Range::Saturation => &mut self.saturation_range,
            Range::Luminance => &mut self.luminance_range,
        }
    }
    /// What the range's inner points keep: some span for the hue range, the sampled
    /// saturation or encoded value for the others.
    pub fn hold(&self, range: Range) -> Hold {
        let [_, s, v] = self.source;
        match range {
            Range::Hue => Hold::InnerSpan,
            Range::Saturation => Hold::Value(s),
            Range::Luminance => Hold::Value(srgb_encode(v)),
        }
    }
    /// The range's points as a new sample of this color has them (Lightroom's
    /// double-click reset).
    pub fn default_range(&self, range: Range) -> [f32; 4] {
        Self::sampled(self.source).range_points(range)
    }
    /// Puts the range's points back to [`PointColor::default_range`].
    pub fn reset_range(&mut self, range: Range) {
        *self.range_points_mut(range) = self.default_range(range);
    }
    /// The handle (0–3) a press at `t` on the range takes.
    pub fn nearest_handle(&self, range: Range, t: f32) -> usize {
        nearest(&self.range_points(range), t)
    }
    /// Moves the range's handle `k` (0–3) towards `t`, as far as its neighbours and
    /// the range's [`Hold`] let it go.
    /// A swatch that isn't valid doesn't move.
    pub fn move_handle(&mut self, range: Range, k: usize, t: f32) {
        // A swatch that isn't valid (one read from a catalog's JSON, which
        // nothing checks) renders as nothing, and its ranges may be out of
        // order, which the limits below can't clamp to.
        if !self.is_valid() {
            return;
        }
        let hold = self.hold(range);
        move_point(self.range_points_mut(range), k, t, hold);
    }
}

/// The handle a press at `t` takes: the nearest one; among handles on one spot, the
/// last when the press is right of them, else the first.
fn nearest(points: &[f32; 4], t: f32) -> usize {
    let distance = |k: usize| (points[k] - t).abs();
    let best = (0..4).map(distance).fold(f32::INFINITY, f32::min);
    let tied: Vec<usize> = (0..4).filter(|k| distance(*k) - best < 1e-4).collect();
    if t > points[tied[0]] {
        tied[tied.len() - 1]
    } else {
        tied[0]
    }
}

/// Moves point `k` to `t`, between its neighbours, keeping what `hold` asks of the
/// inner points as far as the neighbours allow.
///
/// The neighbours win: Camera Raw accepts an inner hue span under the 0.01 a drag
/// keeps, and a sampled value up to 1e-4 outside the inner points, so on such a
/// swatch the hold alone would put the points out of order.
fn move_point(points: &mut [f32; 4], k: usize, t: f32, hold: Hold) {
    let lo = if k == 0 { 0. } else { points[k - 1] };
    let hi = if k == 3 { 1. } else { points[k + 1] };
    let mut t = t.clamp(lo, hi);
    match (hold, k) {
        (Hold::InnerSpan, 1) => t = t.min(points[2] - 0.01),
        (Hold::InnerSpan, 2) => t = t.max(points[1] + 0.01),
        (Hold::Value(v), 1) => t = t.min(v),
        (Hold::Value(v), 2) => t = t.max(v),
        _ => {}
    }
    points[k] = t.clamp(lo, hi);
}

/// Separates swatches (and variances) in the text form of `crs:PointColors` and
/// `crs:ColorVariance` that XMP and catalog imports pass on as one setting each.
pub const LIST_SEPARATOR: &str = "; ";

/// Reads swatches from that text form: 19 comma-separated values per swatch, and one
/// variance per swatch (0 where missing). Lightroom's empty selection (all -1) and
/// swatches Camera Raw would drop are left out; malformed numbers are an error.
pub fn parse_list(points: &str, variances: Option<&str>) -> anyhow::Result<Vec<PointColor>> {
    use anyhow::{Context, ensure};
    let numbers = |text: &str| -> anyhow::Result<Vec<f32>> {
        text.split(',')
            .filter(|v| !v.trim().is_empty())
            .map(|v| {
                let x: f32 = v
                    .trim()
                    .parse()
                    .with_context(|| format!("Invalid Point Color value {v}"))?;
                ensure!(x.is_finite(), "Non-finite Point Color value");
                Ok(x)
            })
            .collect()
    };
    let variances: Vec<f32> = variances
        .map(|v| {
            v.split(';')
                .map(|x| numbers(x).map(|n| n.first().copied().unwrap_or(0.)))
                .collect()
        })
        .transpose()?
        .unwrap_or_default();
    let mut out = Vec::new();
    for (i, entry) in points
        .split(';')
        .filter(|e| !e.trim().is_empty())
        .enumerate()
    {
        let v = numbers(entry)?;
        ensure!(
            v.len() == 19,
            "A Point Color swatch has {} values, not 19",
            v.len()
        );
        if v.iter().all(|x| *x == -1.) {
            continue;
        }
        let p = PointColor {
            source: [v[0], v[1], v[2]],
            shift: [v[3], v[4], v[5]],
            range: v[6],
            hue_range: [v[7], v[8], v[9], v[10]],
            saturation_range: [v[11], v[12], v[13], v[14]],
            luminance_range: [v[15], v[16], v[17], v[18]],
            variance: variances.get(i).copied().unwrap_or(0.),
            view: SwatchView::Adjust,
        };
        if p.is_valid() && out.len() < MAX_SWATCHES {
            out.push(p);
        }
    }
    Ok(out)
}

/// Swatches as Camera Raw writes them: one `crs:PointColors` item and one
/// `crs:ColorVariance` item each.
pub struct ListText {
    pub points: Vec<String>,
    pub variances: Vec<String>,
}

/// The text form of `parse_list`, with six decimals as Camera Raw writes it.
pub fn format_list(list: &[PointColor]) -> ListText {
    let fixed = |x: &f32| format!("{x:.6}");
    let (points, variances) = list
        .iter()
        .map(|p| {
            let values: Vec<String> = p
                .source
                .iter()
                .chain(&p.shift)
                .chain(std::iter::once(&p.range))
                .chain(&p.hue_range)
                .chain(&p.saturation_range)
                .chain(&p.luminance_range)
                .map(fixed)
                .collect();
            (values.join(", "), fixed(&p.variance))
        })
        .unzip();
    ListText { points, variances }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swatches_keep_their_stored_form() {
        let mut p = PointColor::sampled([1.5, 0.6, 0.3]);
        p.shift = [0.25, -0.5, 0.];
        p.view = SwatchView::VisualizeRange;
        let json = serde_json::to_value(p).unwrap();
        let keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "hue_range",
                "luminance_range",
                "range",
                "saturation_range",
                "shift",
                "source",
                "variance"
            ]
        );
        // Visualize Range is never saved, and older swatches had no Variance.
        let mut stored = json;
        stored.as_object_mut().unwrap().remove("variance");
        let back: PointColor = serde_json::from_value(stored).unwrap();
        assert_eq!(back.view, SwatchView::Adjust);
        assert_eq!(back.variance, 0.);
        assert_eq!(back.shift, p.shift);
        assert!(back.is_valid() && back.is_active());
    }

    #[test]
    fn range_handles_keep_their_order_and_the_sampled_value() {
        let mut p = [0., 0.4, 0.7, 1.];
        move_point(&mut p, 1, 0.9, Hold::Value(0.55));
        assert_eq!(p, [0., 0.55, 0.7, 1.]);
        move_point(&mut p, 2, 0.1, Hold::Value(0.55));
        assert_eq!(p, [0., 0.55, 0.55, 1.]);
        move_point(&mut p, 0, 0.8, Hold::Value(0.55));
        assert_eq!(p, [0.55, 0.55, 0.55, 1.]);
        let mut hue = [0., 1. / 3., 2. / 3., 1.];
        move_point(&mut hue, 1, 0.9, Hold::InnerSpan);
        assert!(hue[1] < hue[2]);
        // Stacked handles: a press right of them takes the last, left the first.
        let stacked = [0., 0., 0.5, 1.];
        assert_eq!(nearest(&stacked, 0.02), 1);
        assert_eq!(nearest(&stacked, 0.), 0);
        assert_eq!(nearest(&stacked, 0.7), 2);
    }

    #[test]
    fn each_range_holds_what_camera_raw_asks_of_it() {
        let p = PointColor::sampled([2., 0.6, 0.2]);
        assert_eq!(p.hold(Range::Hue), Hold::InnerSpan);
        assert_eq!(p.hold(Range::Saturation), Hold::Value(0.6));
        assert_eq!(p.hold(Range::Luminance), Hold::Value(srgb_encode(0.2)));
        for range in Range::ALL {
            assert_eq!(p.default_range(range), p.range_points(range));
        }
    }

    #[test]
    fn dragged_handles_keep_the_swatch_valid_and_reset_to_the_sample() {
        let source = [1., 0.5, 0.3];
        let mut p = PointColor::sampled(source);
        // Every inner handle dragged to either end stops at its limit.
        for range in Range::ALL {
            for (k, t) in [(1, 1.), (2, 0.), (0, 1.), (3, 0.)] {
                p.move_handle(range, k, t);
                assert!(p.is_valid(), "{range:?} {k} {:?}", p.range_points(range));
            }
        }
        assert_eq!(p.saturation_range[1], 0.5);
        assert_eq!(p.luminance_range[2], srgb_encode(0.3));
        assert!(p.hue_range[2] - p.hue_range[1] >= 0.0099);
        // A press takes the nearest handle, and a reset puts the sample's ranges back.
        let q = PointColor::sampled(source);
        assert_eq!(q.nearest_handle(Range::Saturation, 0.), 0);
        assert_eq!(q.nearest_handle(Range::Saturation, 0.6), 2);
        for range in Range::ALL {
            p.reset_range(range);
        }
        assert_eq!(p, q);
    }

    /// A swatch whose range is out of order (read from a catalog's JSON,
    /// which nothing checks it against) renders as nothing; a drag of one of
    /// its handles changes nothing, rather than panicking.
    #[test]
    fn a_handle_of_a_range_out_of_order_does_not_move() {
        let mut swatch = PointColor::sampled([0.5, 0.5, 0.5]);
        swatch.hue_range = [0.6, 0.4, 0.5, 0.7];
        let before = swatch;
        for k in 0..4 {
            swatch.move_handle(Range::Hue, k, 0.55);
        }
        assert_eq!(swatch, before);
        swatch.hue_range = [0.4, f32::NAN, 0.5, 0.7];
        swatch.move_handle(Range::Hue, 1, 0.45);
        assert!(swatch.hue_range[1].is_nan());
    }

    #[test]
    fn a_handle_on_a_narrow_range_keeps_the_swatch_valid() {
        // Camera Raw accepts an inner hue span under the 0.01 a drag keeps, and a
        // sampled value up to 1e-4 outside the inner points; moving a handle of
        // such a swatch must not put its points out of order.
        let mut p = PointColor::sampled([1., 0.5, 0.3]);
        p.hue_range = [0.3, 0.3, 0.305, 1.];
        p.saturation_range = [0., 0.4, 0.49995, 0.49995];
        p.luminance_range = [0.6, 0.6, 0.8, 1.];
        p.source[2] = crate::color::srgb_decode(0.59995);
        assert!(p.is_valid());
        for (range, k, t) in [
            (Range::Hue, 1, 0.4),
            (Range::Saturation, 2, 0.45),
            (Range::Luminance, 1, 0.7),
        ] {
            let mut q = p;
            q.move_handle(range, k, t);
            assert!(q.is_valid(), "{range:?} {:?}", q.range_points(range));
        }
        let mut q = p;
        q.hue_range = [0., 0.695, 0.7, 0.7];
        q.move_handle(Range::Hue, 2, 0.);
        assert!(q.is_valid(), "{:?}", q.hue_range);
    }

    #[test]
    fn the_text_form_reads_back_what_it_writes() {
        let mut p = PointColor::sampled([4.25, 0.4, 0.5]);
        p.variance = -0.3;
        let text = format_list(&[p, p]);
        let read = parse_list(
            &text.points.join(LIST_SEPARATOR),
            Some(&text.variances.join(LIST_SEPARATOR)),
        )
        .unwrap();
        assert_eq!(read.len(), 2);
        for r in read {
            assert!((r.source[0] - 4.25).abs() < 1e-6 && (r.variance + 0.3).abs() < 1e-6);
        }
        assert!(parse_list("1, 2", None).is_err());
        // Camera Raw keeps eight swatches.
        assert_eq!(MAX_SWATCHES, 8);
        assert!(parse_list(&["-1"; 19].join(", "), None).unwrap().is_empty());
    }
}
