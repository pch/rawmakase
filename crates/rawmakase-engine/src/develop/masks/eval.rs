//! Mask weights for a rendered region: each output pixel is traced back to image space
//! (geometry, then lens distortion) and every mask evaluated there.
use super::brush::{self, Raster};
use super::range::{self, RangeInput};
use super::{LocalCurveLut, LocalDelta};
use crate::develop::Geometry;
use crate::develop::color_grade_curves::ChannelCurves;
use crate::develop::masks::local::LocalDeltas;
use crate::develop::point_color::{PointColors, Rendered as PointColored};
use crate::model::image_frame::ImageFrame;
use crate::model::image_frame::LongEdge;
use crate::model::masks::{MaskGroup, MaskOp, MaskShape};
use crate::model::recipe::Recipe;
use crate::rendered::unit_to_u8;
use crate::{
    camera_data::CameraImage,
    develop::{image_space::LensMap, retouch::profile},
};
use rawmakase_model::storage::mask_assets::{self, AssetError};
use rayon::prelude::*;
use std::sync::{Arc, Weak};

/// Weights of the rendered masks over a region: one byte per mask and pixel,
/// pixel-major, the owning `Recipe::masks` group index for each active slot,
/// and each mask's slider values times its Amount, with lazily packed GPU words
/// (`4` mask weights per `u32`) cached across slider edits that only change the
/// masks' deltas.
pub(crate) struct MaskWeights {
    pub(crate) deltas: Vec<LocalDelta>,
    pub(crate) hdr_hue: Vec<super::local::HdrHueMask>,
    pub(crate) grades: Vec<Option<ChannelCurves>>,
    pub(crate) curves: Vec<Option<LocalCurveLut>>,
    /// Each mask's own Point Color swatches, their shifts times its Amount.
    pub(crate) point_colors: Vec<Option<PointColors>>,
    pub(crate) group_indices: Vec<usize>,
    pub(crate) data: Arc<Vec<u8>>,
    packed: Arc<std::sync::OnceLock<Arc<Vec<u32>>>>,
}
impl MaskWeights {
    #[cfg(test)]
    pub(crate) fn new(deltas: Vec<LocalDelta>, data: Arc<Vec<u8>>) -> Self {
        let n = deltas.len();
        let group_indices = (0..n).collect();
        let hdr_hue = deltas
            .iter()
            .map(|d| {
                let cap = d[super::local::slot::HUE_MAX];
                if cap > 0. {
                    let h = d[super::local::slot::HUE];
                    super::local::hdr_hue_delta(cap.copysign(h), h.abs() / cap)
                } else {
                    super::local::hdr_hue_delta(d[super::local::slot::HUE], 1.)
                }
            })
            .collect();
        Self::with_groups(
            deltas,
            hdr_hue,
            vec![None; n],
            vec![None; n],
            vec![None; n],
            group_indices,
            data,
        )
    }
    pub(crate) fn with_groups(
        deltas: Vec<LocalDelta>,
        hdr_hue: Vec<super::local::HdrHueMask>,
        grades: Vec<Option<ChannelCurves>>,
        curves: Vec<Option<LocalCurveLut>>,
        point_colors: Vec<Option<PointColors>>,
        group_indices: Vec<usize>,
        data: Arc<Vec<u8>>,
    ) -> Self {
        Self {
            deltas,
            hdr_hue,
            grades,
            curves,
            point_colors,
            group_indices,
            data,
            packed: Default::default(),
        }
    }
    /// Whether any active mask carries an HDR Hue rotation.
    pub(crate) fn has_hdr_hue(&self) -> bool {
        self.hdr_hue.iter().any(|h| h[2] > 0. && h[3] > 0.)
    }
    /// The accumulated HDR Hue rotation at pixel `i`.
    pub(crate) fn hdr_hue_at(&self, i: usize) -> super::local::HdrHueDelta {
        let n = self.hdr_hue.len();
        let w = &self.data[i * n..(i + 1) * n];
        let mut sum = [0.; 4];
        for (h, &v) in self.hdr_hue.iter().zip(w) {
            if v > 0 && h[2] > 0. && h[3] > 0. {
                super::local::accumulate_hdr_hue(&mut sum, h, v as f32 / 255.);
            }
        }
        sum
    }
    /// Whether any active mask carries Color Grading curves.
    pub(crate) fn has_grades(&self) -> bool {
        self.grades.iter().any(Option::is_some)
    }
    pub(crate) fn groups(&self) -> usize {
        self.deltas.len()
    }
    /// Whether any active mask carries a non-identity local point curve.
    pub(crate) fn has_curves(&self) -> bool {
        self.curves.iter().any(Option::is_some)
    }
    /// Whether any active mask carries a local point curve or Color Grading.
    pub(crate) fn has_curves_or_grades(&self) -> bool {
        self.has_curves() || self.has_grades()
    }
    /// Whether any active mask carries Point Color swatches that render.
    pub(crate) fn has_point_colors(&self) -> bool {
        self.point_colors.iter().any(Option::is_some)
    }
    /// Whether a mask's swatch shows its selection (Visualize Range), which changes
    /// the pixels no mask reaches too.
    pub(crate) fn visualizes_range(&self) -> bool {
        self.point_colors
            .iter()
            .flatten()
            .any(PointColors::visualizes_range)
    }
    /// Each active mask's Point Color swatches on linear ProPhoto RGB, in mask-list
    /// order: `render` takes a color through one mask's swatches, and the mask's weight
    /// blends the result in, as its curves and Color Grading are
    /// ([`Self::apply_curves_and_grades`]). That order and blend follow theirs and are
    /// not measured against Camera Raw.
    fn blend_point_colors(
        &self,
        pixel: usize,
        mut pro: [f32; 3],
        render: impl Fn(&PointColors, [f32; 3]) -> PointColored,
    ) -> PointColored {
        let n = self.deltas.len();
        let weights = &self.data[pixel * n..(pixel + 1) * n];
        let mut selection = self.visualizes_range().then_some(0.);
        for (swatches, &byte) in self.point_colors.iter().zip(weights) {
            let Some(swatches) = swatches.as_ref().filter(|_| byte > 0) else {
                continue;
            };
            let weight = byte as f32 / 255.;
            let out = render(swatches, pro);
            if let Some(selected) = out.selection {
                selection = Some(selected * weight);
            }
            for c in 0..3 {
                pro[c] += (out.color[c] - pro[c]) * weight;
            }
        }
        PointColored {
            color: pro,
            selection,
        }
    }
    /// The masks' Point Color on linear display RGB, and how much a swatch showing its
    /// selection selects the pixel, times its mask's weight.
    pub(crate) fn apply_point_colors(&self, pixel: usize, rgb: [f32; 3]) -> PointColored {
        let n = self.deltas.len();
        let reached = self
            .point_colors
            .iter()
            .zip(&self.data[pixel * n..(pixel + 1) * n])
            .any(|(swatches, &byte)| swatches.is_some() && byte > 0);
        // A pixel no mask reaches keeps its exact color, without the matrices' rounding.
        if !reached {
            return PointColored {
                color: rgb,
                selection: self.visualizes_range().then_some(0.),
            };
        }
        let pro = crate::color::mul(crate::camera_profiles::RGB_TO_PRO, rgb);
        let out = self.blend_point_colors(pixel, pro, |p, pro| p.render_prophoto(pro));
        PointColored {
            color: crate::color::mul(crate::camera_profiles::PRO_TO_RGB, out.color),
            ..out
        }
    }
    /// [`Self::apply_point_colors`] on an HDR master's linear ProPhoto RGB, each mask's
    /// swatches working as the photo's do there
    /// ([`PointColors::apply_hdr_prophoto`]).
    pub(crate) fn apply_point_colors_hdr(&self, pixel: usize, pro: [f32; 3]) -> [f32; 3] {
        self.blend_point_colors(pixel, pro, |p, pro| PointColored {
            color: p.apply_hdr_prophoto(pro),
            selection: None,
        })
        .color
    }
    /// Applies each active mask's point curves and Color Grading sequentially in
    /// mask-list order in linear ProPhoto RGB.
    ///
    /// Measured against Camera Raw 19.0.1: within each mask, Point Curves run
    /// first (in sRGB-encoded ProPhoto `[0, 1]`, decoded back to linear ProPhoto)
    /// and Color Grading runs second on that result; the mask's spatial weight
    /// `w` blends once per mask in linear ProPhoto RGB (`pro + (out - pro) * w`).
    /// Converts `rgb -> pro` lazily on the first covering mask with a curve or
    /// grade so uncovered pixels avoid matrix round-trip drift.
    pub(crate) fn apply_curves_and_grades(&self, pixel: usize, rgb: [f32; 3]) -> [f32; 3] {
        let n = self.deltas.len();
        let w_slice = &self.data[pixel * n..(pixel + 1) * n];
        let mut pro = [0.; 3];
        let mut changed = false;
        for (g, &byte) in w_slice.iter().enumerate() {
            if byte == 0 {
                continue;
            }
            let curve = self.curves[g].as_ref();
            let grade = self.grades[g].as_ref();
            if curve.is_none() && grade.is_none() {
                continue;
            }
            if !changed {
                pro = crate::color::mul(crate::camera_profiles::RGB_TO_PRO, rgb);
                changed = true;
            }
            let mut out = pro;
            if let Some(curve) = curve {
                let q = out.map(|v| crate::color::srgb_encode(v.clamp(0., 1.)));
                let m = match &curve.master {
                    Some(lut) => {
                        crate::color::curve::apply_master(q, |x| lut.evaluate(x), curve.refine)
                    }
                    None => q,
                };
                let enc: [f32; 3] = std::array::from_fn(|c| match &curve.channels[c] {
                    Some(lut) => lut.evaluate(m[c]),
                    None => m[c],
                });
                out = enc.map(crate::color::srgb_decode);
            }
            if let Some(grade) = grade {
                for (c, v) in out.iter_mut().enumerate() {
                    *v = grade.channel(c, *v);
                }
            }
            let weight = byte as f32 / 255.;
            for c in 0..3 {
                pro[c] += (out[c] - pro[c]) * weight;
            }
        }
        if !changed {
            return rgb;
        }
        crate::color::mul(crate::camera_profiles::PRO_TO_RGB, pro)
    }
    /// HDR counterpart of [`Self::apply_curves_and_grades`] on unclipped linear
    /// ProPhoto RGB (`1` = graphics white, non-negative).
    ///
    /// Measured on Camera Raw 19.0.1: within each active mask, Point Curves run first
    /// (in `hdr_curve::encode` space, scaled by `CorrectionAmount`, using `hdr_curve::apply_master`
    /// for the master curve and `evaluate_scaled` + `CEILING` for channel curves) and
    /// Color Grading runs second in the normalized `hdr_look::encode(x) / hdr_look::encode(16)`
    /// domain (`ChannelCurves::channel_hdr_local`); the mask's spatial weight `w` blends
    /// once per mask in linear ProPhoto RGB (`pro + (out - pro) * w`).
    pub(crate) fn apply_curves_and_grades_hdr(&self, pixel: usize, mut pro: [f32; 3]) -> [f32; 3] {
        use crate::color::hdr_curve;
        let n = self.deltas.len();
        let w_slice = &self.data[pixel * n..(pixel + 1) * n];
        for (g, &byte) in w_slice.iter().enumerate() {
            if byte == 0 {
                continue;
            }
            let curve = self.curves[g].as_ref();
            let grade = self.grades[g].as_ref();
            if curve.is_none() && grade.is_none() {
                continue;
            }
            let mut out = pro.map(|v| v.max(0.));
            if let Some(curve) = curve
                && (curve.hdr_master.is_some() || curve.hdr_channels.iter().any(Option::is_some))
            {
                let q = out.map(hdr_curve::encode);
                let a = curve.amount;
                let m = match &curve.hdr_master {
                    Some(c) => {
                        hdr_curve::apply_master(q, |e| c.evaluate_scaled(e, a), curve.refine)
                    }
                    None => q,
                };
                let enc: [f32; 3] = std::array::from_fn(|ch| match &curve.hdr_channels[ch] {
                    Some(c) => c.evaluate_scaled(m[ch], a),
                    None => m[ch],
                });
                out = enc.map(|e| hdr_curve::decode(e).min(hdr_curve::CEILING));
            }
            if let Some(grade) = grade {
                for (c, v) in out.iter_mut().enumerate() {
                    *v = grade.channel_hdr_local(c, *v);
                }
            }
            let weight = byte as f32 / 255.;
            for c in 0..3 {
                pro[c] = (pro[c] + (out[c] - pro[c]) * weight).max(0.);
            }
        }
        pro
    }
    /// Slot index in `data` for `Recipe::masks[group_index]`, if active.
    pub(crate) fn slot_for_group(&self, group_index: usize) -> Option<usize> {
        self.group_indices
            .iter()
            .position(|&idx| idx == group_index)
    }
    /// Extracts the single-channel `f32` (`0..=1`) coverage plane for `group_index`.
    pub(crate) fn extract_mask_f32(&self, group_index: usize, pixels: usize) -> Option<Vec<f32>> {
        let slot = self.slot_for_group(group_index)?;
        let n = self.groups();
        if n == 0 || self.data.len() != pixels * n {
            return None;
        }
        let mut out = vec![0.0f32; pixels];
        for (i, dst) in out.iter_mut().enumerate() {
            *dst = self.data[i * n + slot] as f32 / 255.0;
        }
        Some(out)
    }
    /// Packs `self.data` into four 8-bit weights per `u32` for the GPU develop pass,
    /// caching the result so slider drags reuse the same `Arc<Vec<u32>>` without
    /// repacking or re-uploading megabytes of unchanged mask weights.
    pub(crate) fn packed(&self) -> Arc<Vec<u32>> {
        let n = self.groups();
        if n == 0 {
            return Arc::default();
        }
        self.packed
            .get_or_init(|| {
                let words = n.div_ceil(4);
                let pixels = self.data.len() / n;
                let mut out = vec![0u32; pixels * words];
                let pack_slice = |src: &[u8], dst: &mut [u32]| {
                    for (pixel, out_words) in src.chunks_exact(n).zip(dst.chunks_exact_mut(words)) {
                        for (k, v) in pixel.iter().enumerate() {
                            out_words[k / 4] |= u32::from(*v) << (8 * (k % 4));
                        }
                    }
                };
                const CHUNK_PIXELS: usize = 65_536;
                if pixels >= CHUNK_PIXELS * 2 {
                    out.par_chunks_mut(CHUNK_PIXELS * words)
                        .zip(self.data.par_chunks(CHUNK_PIXELS * n))
                        .for_each(|(dst, src)| pack_slice(src, dst));
                } else {
                    pack_slice(&self.data, &mut out);
                }
                Arc::new(out)
            })
            .clone()
    }
    /// The summed slider values at pixel `i`, or `None` when no mask reaches it.
    pub(crate) fn delta(&self, i: usize) -> Option<LocalDelta> {
        let n = self.deltas.len();
        let w = &self.data[i * n..(i + 1) * n];
        if w.iter().all(|v| *v == 0) {
            return None;
        }
        let mut sum = [0.; super::local::LEN];
        for (d, v) in self.deltas.iter().zip(w) {
            if *v > 0 {
                super::local::accumulate(&mut sum, d, *v as f32 / 255.);
            }
        }
        Some(sum)
    }
    /// The summed value of one slider at pixel `i`. Not for [`super::local::slot::HUE`],
    /// whose masks are capped one by one.
    pub(crate) fn slider(&self, i: usize, slot: usize) -> f32 {
        let n = self.deltas.len();
        self.deltas
            .iter()
            .zip(&self.data[i * n..(i + 1) * n])
            .map(|(d, v)| d[slot] * (*v as f32 / 255.))
            .sum()
    }
    /// Whether any mask changes one of `slots`.
    pub(crate) fn uses(&self, slots: &[usize]) -> bool {
        self.deltas.iter().any(|d| super::local::uses(d, slots))
    }
    pub(crate) fn bytes(&self) -> usize {
        let n = self.deltas.len();
        let packed = self
            .data
            .len()
            .checked_div(n)
            .map_or(0, |pixels| pixels * n.div_ceil(4) * 4);
        let curve_bytes: usize = self.curves.iter().flatten().map(LocalCurveLut::bytes).sum();
        self.data.len()
            + packed
            + n * super::local::LEN * 4
            + n * 4 * 4
            + self.point_colors.len() * std::mem::size_of::<Option<PointColors>>()
            + self.grades.len() * std::mem::size_of::<Option<ChannelCurves>>()
            + curve_bytes
    }
    /// The same weights with the active masks' current slider values, Color
    /// Grading curves, local point curves, and current `Recipe::masks` indices,
    /// which may have changed since the weights were made (for example after
    /// hiding and deleting an earlier mask). Returns `None` on active-count
    /// mismatch so the caller recomputes safely rather than panicking.
    pub(crate) fn with_deltas(
        &self,
        masks: &[MaskGroup],
        filters: &crate::develop::filters::ResolvedFilters,
    ) -> Option<Self> {
        let mut deltas = Vec::with_capacity(self.groups());
        let mut hdr_hue = Vec::with_capacity(self.groups());
        let mut grades = Vec::with_capacity(self.groups());
        let mut curves = Vec::with_capacity(self.groups());
        let mut point_colors = Vec::with_capacity(self.groups());
        let mut group_indices = Vec::with_capacity(self.groups());
        for (idx, m) in super::active_masks(masks, filters) {
            group_indices.push(idx);
            deltas.push(m.adjust.delta(m.amount));
            hdr_hue.push(super::local::hdr_hue_delta(m.adjust.hue, m.amount));
            grades.push(ChannelCurves::for_local(&m.adjust.grading, m.amount));
            curves.push(LocalCurveLut::from_curves(&m.curves, m.amount));
            point_colors.push(PointColors::for_mask(m));
        }
        if deltas.len() != self.groups() {
            return None;
        }
        Some(Self {
            deltas,
            hdr_hue,
            grades,
            curves,
            point_colors,
            group_indices,
            data: self.data.clone(),
            packed: self.packed.clone(),
        })
    }
}
/// Which masks to evaluate.
#[derive(Clone, Copy)]
pub(crate) enum Selection<'a> {
    /// The masks that render (with built-in adjustments or runnable filters).
    Active(&'a crate::develop::filters::ResolvedFilters),
    /// One mask, whatever its adjustment (the overlay).
    One(usize),
}
/// What a brush raster was made from: its strokes, the frame's proportions and, for
/// Auto Mask, the image whose colors guided it.
struct RasterKey {
    strokes: u64,
    space: [u32; 2],
    /// Weak, so a cached raster keeps no photo alive, while its address cannot be
    /// reused by another image as long as the entry exists.
    guide: Option<Weak<CameraImage>>,
}
impl PartialEq for RasterKey {
    fn eq(&self, other: &Self) -> bool {
        self.strokes == other.strokes
            && self.space == other.space
            && match (&self.guide, &other.guide) {
                (None, None) => true,
                (Some(a), Some(b)) => a.ptr_eq(b),
                _ => false,
            }
    }
}
/// Brush rasters kept between renders.
#[derive(Default)]
pub(crate) struct RasterCache {
    entries: Vec<(RasterKey, Arc<Raster>)>,
}
impl RasterCache {
    fn get(&mut self, key: RasterKey, make: impl FnOnce() -> Arc<Raster>) -> Arc<Raster> {
        if let Some(i) = self.entries.iter().position(|e| e.0 == key) {
            let e = self.entries.remove(i);
            let raster = e.1.clone();
            self.entries.insert(0, e);
            return raster;
        }
        let raster = make();
        self.entries.insert(0, (key, raster.clone()));
        // Keep the most recent rasters within 256 MB.
        let mut total = 0;
        self.entries.retain(|e| {
            total += e.1.bytes();
            total <= 256 << 20
        });
        raster
    }
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}
enum Shape {
    EntireImage,
    Brush(Arc<Raster>),
    /// Start and direction over its squared length, in long-edge units.
    Linear([f32; 2], [f32; 2]),
    Radial {
        center: [f32; 2],
        radii: [f32; 2],
        sin_cos: (f32, f32),
        feather: f32,
    },
    Color(Vec<crate::model::masks::ColorSample>, f32),
    Luminance(f32, f32, [f32; 2]),
    /// Coverage over the whole image frame.
    Bitmap(Arc<rawmakase_model::storage::bitmaps::Bitmap>),
    Depth {
        low: f32,
        high: f32,
        falloff: [f32; 2],
        raster: Arc<rawmakase_model::storage::bitmaps::Bitmap>,
    },
}
/// Bilinear normalized depth (`0` = Near, `1` = Far) of a 16-bit depth map at
/// image-space `p` (`[0,1]²` over the frame), sampled at pixel centres and
/// clamped at the raster's edge; `None` outside the frame.
pub(crate) fn raster_depth(
    raster: &rawmakase_model::storage::bitmaps::Bitmap,
    p: [f32; 2],
) -> Option<f32> {
    if !(0. ..=1.).contains(&p[0])
        || !(0. ..=1.).contains(&p[1])
        || raster.channels != 1
        || raster.depth != 2
    {
        return None;
    }
    let (w, h) = (raster.width as usize, raster.height as usize);
    if w == 0
        || h == 0
        || w.checked_mul(h)
            .and_then(|n| n.checked_mul(2))
            .is_none_or(|len| raster.data.len() < len)
    {
        return None;
    }
    let fx = p[0] * w as f32 - 0.5;
    let fy = p[1] * h as f32 - 0.5;
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let at = |x: f32, y: f32| {
        let x = (x as isize).clamp(0, w as isize - 1) as usize;
        let y = (y as isize).clamp(0, h as isize - 1) as usize;
        let idx = (y * w + x) * 2;
        u16::from_le_bytes([raster.data[idx], raster.data[idx + 1]]) as f32 / 65_535.
    };
    Some(
        (at(x0, y0) * (1. - tx) + at(x0 + 1., y0) * tx) * (1. - ty)
            + (at(x0, y0 + 1.) * (1. - tx) + at(x0 + 1., y0 + 1.) * tx) * ty,
    )
}
/// Bilinear coverage of a frame-sized raster at image-space `p` (`[0,1]²` over the
/// frame), sampled at pixel centres and clamped at the raster's edge; zero outside
/// the frame.
fn raster_coverage(raster: &rawmakase_model::storage::bitmaps::Bitmap, p: [f32; 2]) -> Option<f32> {
    if !(0. ..=1.).contains(&p[0]) || !(0. ..=1.).contains(&p[1]) {
        return None;
    }
    let (w, h) = (raster.width as usize, raster.height as usize);
    if w == 0 || h == 0 || w.checked_mul(h).is_none_or(|len| raster.data.len() < len) {
        return None;
    }
    let fx = p[0] * w as f32 - 0.5;
    let fy = p[1] * h as f32 - 0.5;
    let (x0, y0) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - x0, fy - y0);
    let at = |x: f32, y: f32| {
        let x = (x as isize).clamp(0, w as isize - 1) as usize;
        let y = (y as isize).clamp(0, h as isize - 1) as usize;
        raster.data[y * w + x] as f32 / 255.
    };
    Some(
        (at(x0, y0) * (1. - tx) + at(x0 + 1., y0) * tx) * (1. - ty)
            + (at(x0, y0 + 1.) * (1. - tx) + at(x0 + 1., y0 + 1.) * tx) * ty,
    )
}
struct Component {
    op: MaskOp,
    invert: bool,
    invert_after: bool,
    opacity: f32,
    shape: Shape,
}
struct Group {
    invert: bool,
    components: Vec<Component>,
}
/// Evaluates the recipe's masks at image-space positions.
pub(crate) struct Weigher {
    space: LongEdge,
    groups: Vec<Group>,
    group_indices: Vec<usize>,
    deltas: Vec<LocalDelta>,
    hdr_hue: Vec<super::local::HdrHueMask>,
    grades: Vec<Option<ChannelCurves>>,
    curves: Vec<Option<LocalCurveLut>>,
    point_colors: Vec<Option<PointColors>>,
    ranges: bool,
}
impl Weigher {
    /// `image` supplies Auto Mask colors and the image frame. A mask whose
    /// raster cannot be provided at the size it describes is an error, even
    /// when a check before found it: the store may have dropped it since, and
    /// reading it again may fail.
    pub(crate) fn new(
        image: &CameraImage,
        masks: &[MaskGroup],
        selection: Selection<'_>,
    ) -> Result<Self, AssetError> {
        Self::build(image, masks, selection, None)
    }
    /// As `new`, with brush rasters kept in `cache` between renders.
    pub(crate) fn cached(
        image: &Arc<CameraImage>,
        masks: &[MaskGroup],
        selection: Selection<'_>,
        cache: Option<&mut RasterCache>,
    ) -> Result<Self, AssetError> {
        Self::build(
            image,
            masks,
            selection,
            cache.map(|cache| (cache, Arc::downgrade(image))),
        )
    }
    fn build(
        image: &CameraImage,
        masks: &[MaskGroup],
        selection: Selection<'_>,
        cache: Option<(&mut RasterCache, Weak<CameraImage>)>,
    ) -> Result<Self, AssetError> {
        let frame = ImageFrame::new(image);
        let space = frame.long_edges();
        let guide = brush::Guide { image, frame };
        let mut cache = cache;
        let mut groups = Vec::new();
        let mut group_indices = Vec::new();
        let mut deltas = Vec::new();
        let mut hdr_hue = Vec::new();
        let mut grades = Vec::new();
        let mut curves = Vec::new();
        let mut point_colors = Vec::new();
        let selected: Vec<(usize, &MaskGroup)> = match selection {
            Selection::Active(filters) => super::active_masks(masks, filters).collect(),
            Selection::One(k) => masks
                .get(k)
                .filter(|m| !m.components.is_empty())
                .map(|m| (k, m))
                .into_iter()
                .collect(),
        };
        for (i, m) in selected {
            let components = m
                .components
                .iter()
                .map(|c| {
                    Ok(Component {
                        op: c.op,
                        invert: c.invert,
                        invert_after: c.invert_after,
                        opacity: c.opacity,
                        shape: match &c.shape {
                            MaskShape::EntireImage => Shape::EntireImage,
                            MaskShape::Brush { strokes } => {
                                let auto = strokes.iter().any(|s| s.auto_mask);
                                let make =
                                    || brush::rasterize(strokes, space, auto.then_some(&guide));
                                Shape::Brush(match &mut cache {
                                    Some((cache, guide_image)) => cache.get(
                                        RasterKey {
                                            strokes: brush::key(strokes),
                                            space: space.scale().map(f32::to_bits),
                                            guide: auto.then(|| guide_image.clone()),
                                        },
                                        make,
                                    ),
                                    None => make(),
                                })
                            }
                            MaskShape::Linear { from, to } => {
                                let (a, b) = (space.to(*from), space.to(*to));
                                let d = [b[0] - a[0], b[1] - a[1]];
                                let len2 = (d[0] * d[0] + d[1] * d[1]).max(1e-12);
                                Shape::Linear(a, [d[0] / len2, d[1] / len2])
                            }
                            MaskShape::Radial {
                                center,
                                radii,
                                angle,
                                feather,
                            } => Shape::Radial {
                                center: space.to(*center),
                                radii: *radii,
                                sin_cos: angle.to_radians().sin_cos(),
                                feather: *feather,
                            },
                            MaskShape::ColorRange { samples, amount } => {
                                Shape::Color(samples.clone(), *amount)
                            }
                            MaskShape::LuminanceRange { low, high, falloff } => {
                                Shape::Luminance(*low, *high, *falloff)
                            }
                            MaskShape::Bitmap(b) => Shape::Bitmap(
                                mask_assets::resolve_coverage_shaped(&b.id, b.width, b.height)?,
                            ),
                            MaskShape::DepthRange {
                                low,
                                high,
                                falloff,
                                depth,
                            } => Shape::Depth {
                                low: *low,
                                high: *high,
                                falloff: *falloff,
                                raster: mask_assets::resolve_depth_shaped(
                                    &depth.id,
                                    depth.width,
                                    depth.height,
                                )?,
                            },
                        },
                    })
                })
                .collect::<Result<_, AssetError>>()?;
            groups.push(Group {
                invert: m.invert,
                components,
            });
            group_indices.push(i);
            deltas.push(m.adjust.delta(m.amount));
            hdr_hue.push(super::local::hdr_hue_delta(m.adjust.hue, m.amount));
            grades.push(match selection {
                Selection::Active(_) => ChannelCurves::for_local(&m.adjust.grading, m.amount),
                Selection::One(_) => None,
            });
            point_colors.push(match selection {
                Selection::Active(_) => PointColors::for_mask(m),
                Selection::One(_) => None,
            });
            curves.push(match selection {
                Selection::Active(_) => LocalCurveLut::from_curves(&m.curves, m.amount),
                Selection::One(_) => None,
            });
        }
        let ranges = masks
            .iter()
            .any(|m| m.components.iter().any(|c| c.shape.is_range()));
        Ok(Self {
            space,
            groups,
            group_indices,
            deltas,
            hdr_hue,
            grades,
            curves,
            point_colors,
            ranges,
        })
    }
    /// Whether the evaluated masks need developed colors.
    pub(crate) fn needs_range(&self) -> bool {
        self.ranges
            && self.groups.iter().any(|g| {
                g.components
                    .iter()
                    .any(|c| matches!(c.shape, Shape::Color(..) | Shape::Luminance(..)))
            })
    }
    /// Weight of group `g` at image position `p`, with the developed color's Oklab
    /// for range components.
    fn weight(&self, g: &Group, p: [f32; 2], lab: Option<[f32; 3]>) -> f32 {
        let q = self.space.to(p);
        let mut m = 0f32;
        for c in &g.components {
            // A raster's contribution is zero outside the frame, inverted or not.
            if let Shape::Bitmap(raster) = &c.shape {
                let inside = raster_coverage(raster, p);
                let v = inside.map_or(0., |v| if c.invert { 1. - v } else { v }) * c.opacity;
                m = match c.op {
                    MaskOp::Add => m.max(v),
                    MaskOp::Subtract => (m - v).max(0.),
                    MaskOp::Intersect => m.min(v),
                };
                if c.invert_after {
                    m = 1. - m;
                }
                continue;
            }
            if let Shape::Depth {
                low,
                high,
                falloff,
                raster,
            } = &c.shape
            {
                let inside =
                    raster_depth(raster, p).map(|d| range::depth_weight(*low, *high, *falloff, d));
                let v = inside.map_or(0., |v| if c.invert { 1. - v } else { v }) * c.opacity;
                m = match c.op {
                    MaskOp::Add => m.max(v),
                    MaskOp::Subtract => (m - v).max(0.),
                    MaskOp::Intersect => m.min(v),
                };
                if c.invert_after {
                    m = 1. - m;
                }
                continue;
            }
            let v = match &c.shape {
                Shape::EntireImage => 1.,
                Shape::Brush(r) => r.sample(q),
                Shape::Linear(a, d) => {
                    let t = (q[0] - a[0]) * d[0] + (q[1] - a[1]) * d[1];
                    1. - smooth(t.clamp(0., 1.))
                }
                Shape::Radial {
                    center,
                    radii,
                    sin_cos: (s, co),
                    feather,
                } => {
                    let (x, y) = (q[0] - center[0], q[1] - center[1]);
                    let (u, v) = (co * x + s * y, -s * x + co * y);
                    let d = ((u / radii[0]).powi(2) + (v / radii[1]).powi(2)).sqrt();
                    profile(d, 1. - feather, 1.)
                }
                Shape::Color(samples, amount) => {
                    lab.map_or(0., |lab| range::color_weight(samples, *amount, lab))
                }
                Shape::Luminance(low, high, falloff) => lab.map_or(0., |lab| {
                    range::luminance_weight(*low, *high, *falloff, lab)
                }),
                Shape::Bitmap(_) | Shape::Depth { .. } => unreachable!("handled above"),
            };
            let v = if c.invert { 1. - v } else { v } * c.opacity;
            m = match c.op {
                MaskOp::Add => m.max(v),
                MaskOp::Subtract => (m - v).max(0.),
                MaskOp::Intersect => m.min(v),
            };
            if c.invert_after {
                m = 1. - m;
            }
        }
        if g.invert { 1. - m } else { m }
    }
    /// Weights of every evaluated mask over `region` of the output `g` describes,
    /// rendered from `image` (the photo or a pyramid level). `range` holds the
    /// region's developed pixels when range components need them.
    pub(crate) fn weights(
        &self,
        image: &CameraImage,
        r: &Recipe,
        g: &Geometry,
        region: [u32; 4],
        range: Option<RangeInput>,
    ) -> MaskWeights {
        let [x0, y0, w, h] = region;
        if let Some(im) = range {
            debug_assert_eq!(
                (im.width, im.height),
                (w, h),
                "range frame dimensions must match weigher region"
            );
        }
        let frame = ImageFrame::new(image);
        let lens = LensMap::new(image, r);
        let n = self.groups.len();
        let mut data = vec![0u8; w as usize * h as usize * n];
        if n > 0 {
            data.par_chunks_mut(w as usize * n)
                .enumerate()
                .for_each(|(row, out)| {
                    let y = y0 + row as u32;
                    for x in 0..w {
                        let [sx, sy] = g.source(
                            (x0 + x) as f32 / g.width as f32 + 0.5 / g.width as f32,
                            (y as f32 + 0.5) / g.height as f32,
                        );
                        if g.outside(sx, sy) {
                            continue;
                        }
                        let [sx, sy] = lens.as_ref().map_or([sx, sy], |l| l.forward(sx, sy));
                        let p = frame.to_image(sx, sy);
                        let i = row * w as usize + x as usize;
                        let lab = range.map(|im| range::oklab(im.pixels[i]));
                        for (k, group) in self.groups.iter().enumerate() {
                            let v = self.weight(group, p, lab);
                            out[x as usize * n + k] = unit_to_u8(v);
                        }
                    }
                });
        }
        MaskWeights::with_groups(
            self.deltas.clone(),
            self.hdr_hue.clone(),
            self.grades.clone(),
            self.curves.clone(),
            self.point_colors.clone(),
            self.group_indices.clone(),
            Arc::new(data),
        )
    }
}
/// The linear gradient's transition.
fn smooth(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}
