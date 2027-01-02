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
///
/// Before [`crate::model::recipe::Recipe::validate`] refused them, a swatch could
/// be saved holding NaN or infinity, which JSON writes as `null`. A stored `null`
/// therefore reads as NaN, so the swatch reads and [`read_list`] drops it, rather
/// than the whole edit failing to read.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PointColor {
    /// The sampled color: HSV hue in sixths of a turn (0–6), saturation (0–1) and
    /// value (linear, 0–1) of linear ProPhoto RGB.
    #[serde(deserialize_with = "numbers")]
    pub source: [f32; 3],
    /// Hue, Saturation and Luminance shifts, −1 to 1 (Lightroom's −100 to 100).
    #[serde(deserialize_with = "numbers")]
    pub shift: [f32; 3],
    /// Range, 0–1 (Lightroom's 0–100; 50 by default).
    #[serde(deserialize_with = "number")]
    pub range: f32,
    /// Hue range: outer and inner points, 0–1 across the swatch's hue window with the
    /// swatch at 0.5.
    #[serde(deserialize_with = "numbers")]
    pub hue_range: [f32; 4],
    /// Saturation range: outer and inner points on HSV saturation.
    #[serde(deserialize_with = "numbers")]
    pub saturation_range: [f32; 4],
    /// Luminance range: outer and inner points on sRGB-encoded HSV value.
    #[serde(deserialize_with = "numbers")]
    pub luminance_range: [f32; 4],
    /// Variance, −1 to 1 (Lightroom's −100 to 100).
    #[serde(default, deserialize_with = "number")]
    pub variance: f32,
    /// How the swatch renders: its adjustment, or (while Visualize Range is on, never
    /// saved) its selection.
    #[serde(skip)]
    pub view: SwatchView,
}

/// A stored swatch value, NaN where it was saved as `null` (see [`PointColor`]).
fn number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    Ok(Option::<f32>::deserialize(d)?.unwrap_or(f32::NAN))
}

/// Stored swatch values, NaN where one was saved as `null` (see [`PointColor`]).
fn numbers<'de, D: serde::Deserializer<'de>, const N: usize>(d: D) -> Result<[f32; N], D::Error>
where
    [Option<f32>; N]: Deserialize<'de>,
{
    Ok(<[Option<f32>; N]>::deserialize(d)?.map(|v| v.unwrap_or(f32::NAN)))
}

/// Reads a recipe's stored swatches (`Recipe::point_colors`) as the renderer used
/// them: the first [`MAX_SWATCHES`], then only those among them Camera Raw accepts
/// ([`PointColor::is_valid`]). The validity rule is XMP's [`parse_list`]'s, but
/// not the order: it keeps the first eight valid swatches, as each keeps what its
/// own past render used. Earlier releases could save invalid swatches, which
/// rendered as nothing, so leaving them out keeps the picture as it was and lets
/// the edit save again.
pub(crate) fn read_list<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<PointColor>, D::Error> {
    let mut list = Vec::<PointColor>::deserialize(d)?;
    // In the renderer's order: dropping an invalid swatch first would bring a
    // ninth into the picture.
    list.truncate(MAX_SWATCHES);
    list.retain(PointColor::is_valid);
    Ok(list)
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
    /// range does not hold the sampled color between its inner points. Every value
    /// is range-checked, so NaN and infinity are refused too.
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
    /// Whether the swatch changes the picture as it is now viewed: it is active, or
    /// it shows its selection ([`SwatchView::VisualizeRange`]).
    pub fn renders(&self) -> bool {
        self.is_active() || self.view != SwatchView::Adjust
    }
    /// The swatch with its shifts and Variance times a mask's Amount (0–2), kept
    /// within the sliders' reach. What it selects stays.
    pub fn scaled(&self, amount: f32) -> Self {
        let scale = |v: f32| (v * amount).clamp(-1., 1.);
        Self {
            shift: self.shift.map(scale),
            variance: scale(self.variance),
            ..*self
        }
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
    /// The range's name as the panel labels it, and as History names a change
    /// to it (see `rawmakase_editing::history::point_color_range_step`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Hue => "Hue Range",
            Self::Saturation => "Sat Range",
            Self::Luminance => "Lum Range",
        }
    }
}

/// One of a range's four points, as a front end takes it to drag: the outer points
/// where the selection starts, and the inner points where it is full.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Handle {
    OuterLow,
    InnerLow,
    InnerHigh,
    OuterHigh,
}

impl Handle {
    /// The handles in the order of a range's points, from 0 to 1, so the handle of
    /// point `i` is `Handle::ALL.get(i)` and [`Handle::index`] goes back.
    pub const ALL: [Self; 4] = [
        Self::OuterLow,
        Self::InnerLow,
        Self::InnerHigh,
        Self::OuterHigh,
    ];
    /// The index of this handle's point among the range's points.
    pub fn index(self) -> usize {
        self as usize
    }
}

/// What a range's inner points must keep, so Camera Raw accepts the swatch (see
/// [`PointColor::is_valid`]).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hold {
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
    fn hold(&self, range: Range) -> Hold {
        let [_, s, v] = self.source;
        match range {
            Range::Hue => Hold::InnerSpan,
            Range::Saturation => Hold::Value(s),
            Range::Luminance => Hold::Value(srgb_encode(v)),
        }
    }
    /// The range's points as a new sample of this color has them.
    fn default_points(&self, range: Range) -> [f32; 4] {
        Self::sampled(self.source).range_points(range)
    }
    /// Puts the range's points back as a new sample of this color has them
    /// (Lightroom's double-click reset).
    pub fn reset_points(&mut self, range: Range) {
        *self.range_points_mut(range) = self.default_points(range);
    }
    /// The handle a press at `t` on the range takes. None when `t` isn't finite, or
    /// the range's points can't move (see [`PointColor::move_handle`]).
    pub fn nearest_handle(&self, range: Range, t: f32) -> Option<Handle> {
        let points = self.range_points(range);
        if !t.is_finite() || !movable(&points) {
            return None;
        }
        Some(Handle::ALL[nearest(&points, t)])
    }
    /// Moves the range's `handle` towards `t`, as far as its neighbours let it go
    /// and keeping what Camera Raw asks of the inner points: some span between
    /// the hue range's, and the sampled value between the others'.
    ///
    /// A `t` that isn't finite moves nothing, and neither does any `t` on a range
    /// whose points aren't in order within 0–1.
    ///
    /// The rest of the swatch may be invalid: a drag can put right a range that
    /// misses the sampled value, and moves one range while another is broken.
    pub fn move_handle(&mut self, range: Range, handle: Handle, t: f32) {
        // Stored edits are read without such swatches, but this takes any swatch a
        // caller builds, and the neighbours' limits below need the points in order
        // and finite.
        if !t.is_finite() || !movable(&self.range_points(range)) {
            return;
        }
        let hold = self.hold(range);
        move_point(self.range_points_mut(range), handle.index(), t, hold);
    }
}

/// Whether a range's points are within 0–1 (so finite) and in order, as moving a
/// handle between its neighbours needs.
fn movable(points: &[f32; 4]) -> bool {
    points.iter().all(|p| (0. ..=1.).contains(p)) && points.is_sorted()
}

/// The handle a press at `t` takes: the nearest one; among handles on one spot, the
/// last when the press is right of them, else the first. `t` and the points must
/// be finite, so that some handle is nearest.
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
    // Adding 0 turns a press at −0 into 0 and leaves every other value as it is.
    points[k] = t.clamp(lo, hi) + 0.;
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

    /// Issue #1426: a value that is not a finite number, in any of a swatch's
    /// fields, makes it one Camera Raw drops; one saved as `null` reads as NaN.
    /// A value of another type still fails to read, as before.
    #[test]
    fn a_value_that_is_not_a_finite_number_makes_the_swatch_invalid() {
        let mut p = PointColor::sampled([1.5, 0.6, 0.3]);
        p.shift = [0.25, -0.5, 0.];
        assert!(p.is_valid());
        let stored = serde_json::to_value(p).unwrap();
        let mut places = Vec::new();
        for (key, value) in stored.as_object().unwrap() {
            match value.as_array() {
                Some(list) => places.extend((0..list.len()).map(|i| (key.clone(), Some(i)))),
                None => places.push((key.clone(), None)),
            }
        }
        assert_eq!(places.len(), 20);
        let set = |value: &mut serde_json::Value, (key, i): &(String, Option<usize>), to| match i {
            Some(i) => value[key][*i] = to,
            None => value[key] = to,
        };
        for place in &places {
            let mut saved = stored.clone();
            set(&mut saved, place, serde_json::Value::Null);
            let read: PointColor = serde_json::from_value(saved).unwrap();
            assert!(!read.is_valid(), "{place:?}");
            let json = serde_json::to_value(read).unwrap();
            let nans: Vec<_> = places
                .iter()
                .filter(|(key, i)| match i {
                    Some(i) => json[key][*i].is_null(),
                    None => json[key].is_null(),
                })
                .collect();
            assert_eq!(nans, [place]);
            for to in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                let mut q = read;
                let fields: [&mut [f32]; 7] = [
                    &mut q.source,
                    &mut q.shift,
                    std::slice::from_mut(&mut q.range),
                    &mut q.hue_range,
                    &mut q.saturation_range,
                    &mut q.luminance_range,
                    std::slice::from_mut(&mut q.variance),
                ];
                for v in fields.into_iter().flatten() {
                    if v.is_nan() {
                        *v = to;
                    }
                }
                assert!(!q.is_valid(), "{place:?} {to}");
            }
            let mut text = stored.clone();
            set(&mut text, place, serde_json::json!("0.5"));
            assert!(serde_json::from_value::<PointColor>(text).is_err());
        }
    }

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
            assert_eq!(p.default_points(range), p.range_points(range));
        }
    }

    #[test]
    fn dragged_handles_keep_the_swatch_valid_and_reset_to_the_sample() {
        let source = [1., 0.5, 0.3];
        let mut p = PointColor::sampled(source);
        // Every inner handle dragged to either end stops at its limit.
        for range in Range::ALL {
            for (handle, t) in [
                (Handle::InnerLow, 1.),
                (Handle::InnerHigh, 0.),
                (Handle::OuterLow, 1.),
                (Handle::OuterHigh, 0.),
            ] {
                p.move_handle(range, handle, t);
                assert!(
                    p.is_valid(),
                    "{range:?} {handle:?} {:?}",
                    p.range_points(range)
                );
            }
        }
        assert_eq!(p.saturation_range[1], 0.5);
        assert_eq!(p.luminance_range[2], srgb_encode(0.3));
        assert!(p.hue_range[2] - p.hue_range[1] >= 0.0099);
        // A press takes the nearest handle, and a reset puts the sample's ranges back.
        let q = PointColor::sampled(source);
        assert_eq!(
            q.nearest_handle(Range::Saturation, 0.),
            Some(Handle::OuterLow)
        );
        assert_eq!(
            q.nearest_handle(Range::Saturation, 0.6),
            Some(Handle::InnerHigh)
        );
        for range in Range::ALL {
            p.reset_points(range);
        }
        assert_eq!(p, q);
    }

    /// A range out of order (read from a catalog's JSON, which nothing checks
    /// it against) makes the swatch render as nothing; a drag of one of its
    /// handles changes nothing, rather than panicking.
    #[test]
    fn a_handle_of_a_range_out_of_order_does_not_move() {
        let mut swatch = PointColor::sampled([0.5, 0.5, 0.5]);
        swatch.hue_range = [0.6, 0.4, 0.5, 0.7];
        let before = swatch;
        for handle in Handle::ALL {
            swatch.move_handle(Range::Hue, handle, 0.55);
        }
        assert_eq!(swatch, before);
        assert_eq!(swatch.nearest_handle(Range::Hue, 0.55), None);
        swatch.hue_range = [0.4, f32::NAN, 0.5, 0.7];
        swatch.move_handle(Range::Hue, Handle::InnerLow, 0.45);
        assert!(swatch.hue_range[1].is_nan());
        assert_eq!(swatch.nearest_handle(Range::Hue, 0.45), None);
    }

    /// A swatch Camera Raw drops because one range misses its sampled value is
    /// put right by dragging that range's handle, and its other ranges still move.
    #[test]
    fn a_drag_repairs_a_range_that_misses_the_sample() {
        let mut p = PointColor::sampled([1., 0.5, 0.5]);
        p.saturation_range = [0., 0.6, 0.7, 1.];
        assert!(!p.is_valid());
        let hue = p.hue_range;
        p.move_handle(Range::Hue, Handle::InnerLow, hue[1] - 0.05);
        assert_ne!(p.hue_range, hue);
        p.move_handle(Range::Saturation, Handle::InnerLow, 0.4);
        assert_eq!(p.saturation_range, [0., 0.4, 0.7, 1.]);
        assert!(p.is_valid());
        // A range out of order elsewhere doesn't freeze this one.
        let mut q = PointColor::sampled([1., 0.5, 0.5]);
        q.hue_range = [0.6, 0.4, 0.5, 0.7];
        q.move_handle(Range::Saturation, Handle::OuterLow, 0.1);
        assert_eq!(q.saturation_range[0], 0.1);
        // A range outside 0–1 doesn't move.
        q.luminance_range = [-0.5, 0.2, 0.8, 1.];
        let before = q.luminance_range;
        q.move_handle(Range::Luminance, Handle::OuterHigh, 0.9);
        assert_eq!(q.luminance_range, before);
    }

    /// A front end maps a point's index with `Handle::ALL.get(i)`, so an index past
    /// the four points has no handle rather than panicking.
    #[test]
    fn handles_follow_the_order_of_the_points() {
        for (i, handle) in Handle::ALL.into_iter().enumerate() {
            assert_eq!(handle.index(), i);
        }
        assert_eq!(Handle::ALL.get(4), None);
    }

    /// A press or drag at a position that isn't a number (a front end's
    /// arithmetic gone wrong) takes no handle and moves none: a NaN point would
    /// save as `null` and fail to read back.
    #[test]
    fn a_press_or_drag_off_the_rail_changes_nothing() {
        let p = PointColor::sampled([1., 0.5, 0.5]);
        for t in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for range in Range::ALL {
                assert_eq!(p.nearest_handle(range, t), None, "{range:?} {t}");
                for handle in Handle::ALL {
                    let mut q = p;
                    q.move_handle(range, handle, t);
                    assert_eq!(q, p, "{range:?} {handle:?} {t}");
                }
            }
        }
    }

    /// A press at −0 moves a handle to 0, not −0, which History and the text form
    /// would show as "-0".
    #[test]
    fn a_drag_to_negative_zero_stores_zero() {
        let mut p = PointColor::sampled([1., 0.5, 0.5]);
        p.move_handle(Range::Hue, Handle::OuterLow, -0.0);
        assert!(p.hue_range[0].is_sign_positive(), "{:?}", p.hue_range);
    }

    #[test]
    fn a_handle_gives_back_its_index() {
        for (i, handle) in Handle::ALL.into_iter().enumerate() {
            assert_eq!(handle.index(), i);
        }
    }

    /// A range read from a catalog's JSON as `[1e300, …]` holds infinities as
    /// f32; a press on it takes no handle.
    #[test]
    fn a_press_on_a_range_of_infinities_takes_no_handle() {
        let mut p: PointColor = serde_json::from_value({
            let mut v = serde_json::to_value(PointColor::sampled([1., 0.5, 0.5])).unwrap();
            v["hue_range"] = serde_json::json!([1e300, 1e300, 1e300, 1e300]);
            v
        })
        .unwrap();
        assert!(p.hue_range[0].is_infinite());
        assert_eq!(p.nearest_handle(Range::Hue, 0.5), None);
        p.move_handle(Range::Hue, Handle::OuterLow, 0.5);
        assert!(p.hue_range[0].is_infinite());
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
        for (range, handle, t) in [
            (Range::Hue, Handle::InnerLow, 0.4),
            (Range::Saturation, Handle::InnerHigh, 0.45),
            (Range::Luminance, Handle::InnerLow, 0.7),
        ] {
            let mut q = p;
            q.move_handle(range, handle, t);
            assert!(q.is_valid(), "{range:?} {:?}", q.range_points(range));
        }
        let mut q = p;
        q.hue_range = [0., 0.695, 0.7, 0.7];
        q.move_handle(Range::Hue, Handle::InnerHigh, 0.);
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
