//! One channel of a Laplacian pyramid: the 5-tap binomial reduce and expand that
//! Texture and luminance noise reduction share, and the photo's level a reduced
//! decode's pyramid starts at, which color noise reduction uses too.
use crate::camera_data::CameraImage;
use rawmakase_cancel::Cancel;
use rayon::prelude::*;

/// The photo's pyramid level that `im`'s finest level shows, `−log₂` of its
/// [`photo_scale`](CameraImage::photo_scale): 0 for a photo decoded in full, 1 for a
/// half-size decode, a little under 1 for the half-size decode of a photo with an odd
/// side (`demosaic::half` rounds up).
pub(crate) fn photo_level_offset(im: &CameraImage) -> f32 {
    -im.photo_scale().log2()
}
/// How much of a level at the photo's level `photo_level` the photo filters, when it
/// filters every level finer than `residual` and none from it on: all of a level that
/// ends by then, the part before it of one that straddles it, and none of one past it.
/// A reduced decode's level that straddles the start of the residual is filtered in
/// proportion to its part before it, so noise reduction fades out continuously with
/// the decode's scale instead of stopping a level early or late.
pub(crate) fn filtered_share(photo_level: f32, residual: usize) -> f32 {
    (residual as f32 - photo_level).clamp(0., 1.)
}
/// `gain`, the share of a level's detail filtering keeps, for a level of which
/// `share` is filtered ([`filtered_share`]): the rest of the level keeps all of it.
/// A level filtered whole keeps `gain` as it is.
pub(crate) fn partial_gain(gain: f32, share: f32) -> f32 {
    if share >= 1. {
        gain
    } else {
        1. - share * (1. - gain)
    }
}

/// One channel at one pyramid level.
pub(crate) struct Plane {
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) data: Vec<f32>,
}
/// The 5-tap binomial filter, and its expanding weights for even and odd samples.
const TAPS: [f32; 5] = [1. / 16., 4. / 16., 6. / 16., 4. / 16., 1. / 16.];
const EVEN: [f32; 3] = [TAPS[0] * 2., TAPS[2] * 2., TAPS[4] * 2.];
const ODD: f32 = TAPS[1] * 2.;
/// `v` reflected into `0..n` about its ends, without repeating them.
pub(crate) fn mirror(v: isize, n: usize) -> usize {
    let n = n as isize;
    let v = v.abs();
    (if v >= n { 2 * n - 2 - v } else { v }).clamp(0, n - 1) as usize
}
#[inline]
fn down_row(row: &[f32], out: &mut [f32]) {
    let src_w = row.len();
    let dst_w = out.len();
    if dst_w == 0 {
        return;
    }
    let interior_end = src_w.saturating_sub(2) / 2;
    let first_end = dst_w.min(1);
    for (x, o) in out[..first_end].iter_mut().enumerate() {
        *o = (0..5)
            .map(|k| row[mirror(2 * x as isize + k - 2, src_w)] * TAPS[k as usize])
            .sum();
    }
    if interior_end > 1 && 1 < dst_w {
        let end = interior_end.min(dst_w);
        for (idx, o) in out[1..end].iter_mut().enumerate() {
            let i = 2 * (idx + 1);
            *o = (((row[i - 2] * TAPS[0] + row[i - 1] * TAPS[1]) + row[i] * TAPS[2])
                + row[i + 1] * TAPS[3])
                + row[i + 2] * TAPS[4];
        }
        for (idx, o) in out[end..].iter_mut().enumerate() {
            let x = end + idx;
            *o = (0..5)
                .map(|k| row[mirror(2 * x as isize + k - 2, src_w)] * TAPS[k as usize])
                .sum();
        }
    } else if dst_w > first_end {
        for (idx, o) in out[first_end..].iter_mut().enumerate() {
            let x = first_end + idx;
            *o = (0..5)
                .map(|k| row[mirror(2 * x as isize + k - 2, src_w)] * TAPS[k as usize])
                .sum();
        }
    }
}

#[inline]
fn down_col(wide: &[f32], w: usize, src_h: usize, y: usize, out: &mut [f32]) {
    let r0 = &wide[mirror(2 * y as isize - 2, src_h) * w..][..w];
    let r1 = &wide[mirror(2 * y as isize - 1, src_h) * w..][..w];
    let r2 = &wide[mirror(2 * y as isize, src_h) * w..][..w];
    let r3 = &wide[mirror(2 * y as isize + 1, src_h) * w..][..w];
    let r4 = &wide[mirror(2 * y as isize + 2, src_h) * w..][..w];
    for x in 0..w {
        out[x] = (((r0[x] * TAPS[0] + r1[x] * TAPS[1]) + r2[x] * TAPS[2]) + r3[x] * TAPS[3])
            + r4[x] * TAPS[4];
    }
}

#[inline]
fn up_row(row: &[f32], out: &mut [f32]) {
    let src_w = row.len();
    let dst_w = out.len();
    if dst_w == 0 {
        return;
    }
    let interior_pairs = src_w.saturating_sub(1).min(dst_w / 2);
    if interior_pairs > 1 {
        // Pair 0 (x = 0, 1)
        out[0] =
            row[mirror(-1, src_w)] * EVEN[0] + row[0] * EVEN[1] + row[mirror(1, src_w)] * EVEN[2];
        out[1] = (row[0] + row[mirror(1, src_w)]) * ODD;
        for c in 1..interior_pairs {
            out[2 * c] = row[c - 1] * EVEN[0] + row[c] * EVEN[1] + row[c + 1] * EVEN[2];
            out[2 * c + 1] = (row[c] + row[c + 1]) * ODD;
        }
        for (idx, o) in out[2 * interior_pairs..].iter_mut().enumerate() {
            let x = 2 * interior_pairs + idx;
            let c = (x / 2) as isize;
            *o = if x.is_multiple_of(2) {
                row[mirror(c - 1, src_w)] * EVEN[0]
                    + row[mirror(c, src_w)] * EVEN[1]
                    + row[mirror(c + 1, src_w)] * EVEN[2]
            } else {
                (row[mirror(c, src_w)] + row[mirror(c + 1, src_w)]) * ODD
            };
        }
    } else {
        for (x, o) in out.iter_mut().enumerate() {
            let c = (x / 2) as isize;
            *o = if x.is_multiple_of(2) {
                row[mirror(c - 1, src_w)] * EVEN[0]
                    + row[mirror(c, src_w)] * EVEN[1]
                    + row[mirror(c + 1, src_w)] * EVEN[2]
            } else {
                (row[mirror(c, src_w)] + row[mirror(c + 1, src_w)]) * ODD
            };
        }
    }
}

#[inline]
fn up_col(wide: &[f32], w: usize, src_h: usize, y: usize, out: &mut [f32]) {
    let c = (y / 2) as isize;
    if y.is_multiple_of(2) {
        let r0 = &wide[mirror(c - 1, src_h) * w..][..w];
        let r1 = &wide[mirror(c, src_h) * w..][..w];
        let r2 = &wide[mirror(c + 1, src_h) * w..][..w];
        for x in 0..w {
            out[x] = r0[x] * EVEN[0] + r1[x] * EVEN[1] + r2[x] * EVEN[2];
        }
    } else {
        let r0 = &wide[mirror(c, src_h) * w..][..w];
        let r1 = &wide[mirror(c + 1, src_h) * w..][..w];
        for x in 0..w {
            out[x] = (r0[x] + r1[x]) * ODD;
        }
    }
}

#[inline]
fn down_sym_row(row: &[f32], out: &mut [f32]) {
    let src_w = row.len();
    let dst_w = out.len();
    let clamp = |i: isize, n: usize| i.clamp(0, n as isize - 1) as usize;
    if src_w == dst_w {
        out.copy_from_slice(row);
    } else if src_w.is_multiple_of(2) {
        if dst_w >= 2 {
            out[0] = (row[0] + row[clamp(2, src_w)]) * 0.125 + (row[0] + row[1]) * 0.375;
            for (idx, o) in out[1..dst_w - 1].iter_mut().enumerate() {
                let i = 2 * (idx + 1);
                *o = (row[i - 1] + row[i + 2]) * 0.125 + (row[i] + row[i + 1]) * 0.375;
            }
            let last = dst_w - 1;
            let i = 2 * last as isize;
            out[last] = (row[clamp(i - 1, src_w)] + row[clamp(i + 2, src_w)]) * 0.125
                + (row[i as usize] + row[clamp(i + 1, src_w)]) * 0.375;
        } else {
            for (x, o) in out.iter_mut().enumerate() {
                let i = 2 * x as isize;
                *o = (row[clamp(i - 1, src_w)] + row[clamp(i + 2, src_w)]) * 0.125
                    + (row[i as usize] + row[clamp(i + 1, src_w)]) * 0.375;
            }
        }
    } else {
        down_row(row, out);
    }
}

#[inline]
fn down_sym_col(wide: &[f32], w: usize, src_h: usize, dst_h: usize, y: usize, out: &mut [f32]) {
    let clamp = |i: isize, n: usize| i.clamp(0, n as isize - 1) as usize;
    if src_h == dst_h {
        out.copy_from_slice(&wide[y * w..(y + 1) * w]);
    } else if src_h.is_multiple_of(2) {
        let i = 2 * y as isize;
        let r0 = &wide[clamp(i - 1, src_h) * w..][..w];
        let r1 = &wide[i as usize * w..][..w];
        let r2 = &wide[clamp(i + 1, src_h) * w..][..w];
        let r3 = &wide[clamp(i + 2, src_h) * w..][..w];
        for x in 0..w {
            out[x] = (r0[x] + r3[x]) * 0.125 + (r1[x] + r2[x]) * 0.375;
        }
    } else {
        down_col(wide, w, src_h, y, out);
    }
}

#[inline]
fn up_sym_row(row: &[f32], out: &mut [f32]) {
    let src_w = row.len();
    let dst_w = out.len();
    let clamp = |i: isize, n: usize| i.clamp(0, n as isize - 1) as usize;
    if dst_w == src_w {
        out.copy_from_slice(row);
    } else if dst_w.is_multiple_of(2) && src_w == dst_w / 2 {
        if src_w >= 2 {
            out[0] = row[0] * 0.25 + row[0] * 0.75;
            out[1] = row[0] * 0.75 + row[1] * 0.25;
            for c in 1..src_w - 1 {
                out[2 * c] = row[c - 1] * 0.25 + row[c] * 0.75;
                out[2 * c + 1] = row[c] * 0.75 + row[c + 1] * 0.25;
            }
            let last = src_w - 1;
            out[2 * last] = row[last - 1] * 0.25 + row[last] * 0.75;
            out[2 * last + 1] = row[last] * 0.75 + row[last] * 0.25;
        } else {
            for (x, o) in out.iter_mut().enumerate() {
                let c = (x / 2) as isize;
                *o = if x.is_multiple_of(2) {
                    row[clamp(c - 1, src_w)] * 0.25 + row[c as usize] * 0.75
                } else {
                    row[c as usize] * 0.75 + row[clamp(c + 1, src_w)] * 0.25
                };
            }
        }
    } else {
        up_row(row, out);
    }
}

#[inline]
fn up_sym_col(wide: &[f32], w: usize, src_h: usize, dst_h: usize, y: usize, out: &mut [f32]) {
    let clamp = |i: isize, n: usize| i.clamp(0, n as isize - 1) as usize;
    if dst_h == src_h {
        out.copy_from_slice(&wide[y * w..(y + 1) * w]);
    } else if dst_h.is_multiple_of(2) && src_h == dst_h / 2 {
        let c = (y / 2) as isize;
        let (ra, rb, wa, wb) = if y.is_multiple_of(2) {
            (
                &wide[clamp(c - 1, src_h) * w..][..w],
                &wide[c as usize * w..][..w],
                0.25f32,
                0.75f32,
            )
        } else {
            (
                &wide[c as usize * w..][..w],
                &wide[clamp(c + 1, src_h) * w..][..w],
                0.75f32,
                0.25f32,
            )
        };
        for x in 0..w {
            out[x] = ra[x] * wa + rb[x] * wb;
        }
    } else {
        up_col(wide, w, src_h, y, out);
    }
}

impl Plane {
    /// Blurred and halved sequentially into `dst`, reusing `scratch` (for callers already
    /// parallelized across independent pyramids).
    pub(crate) fn down_seq(
        src: &[f32],
        src_w: usize,
        src_h: usize,
        dst: &mut Vec<f32>,
        scratch: &mut Vec<f32>,
    ) -> (usize, usize) {
        let (w, h) = (src_w.div_ceil(2), src_h.div_ceil(2));
        scratch.resize(w * src_h, 0.);
        for (out, row) in scratch.chunks_exact_mut(w).zip(src.chunks_exact(src_w)) {
            down_row(row, out);
        }
        dst.resize(w * h, 0.);
        for (y, out) in dst.chunks_exact_mut(w).enumerate() {
            down_col(scratch, w, src_h, y, out);
        }
        (w, h)
    }

    /// Expanded sequentially to `w` × `h` into `dst`, reusing `scratch`.
    pub(crate) fn up_seq(
        src: &[f32],
        src_w: usize,
        src_h: usize,
        w: usize,
        h: usize,
        dst: &mut Vec<f32>,
        scratch: &mut Vec<f32>,
    ) {
        scratch.resize(w * src_h, 0.);
        for (out, row) in scratch.chunks_exact_mut(w).zip(src.chunks_exact(src_w)) {
            up_row(row, out);
        }
        dst.resize(w * h, 0.);
        for (y, out) in dst.chunks_exact_mut(w).enumerate() {
            up_col(scratch, w, src_h, y, out);
        }
    }

    /// Symmetric counterpart to [`Self::down_seq`].
    pub(crate) fn down_sym_seq(
        src: &[f32],
        src_w: usize,
        src_h: usize,
        dst: &mut Vec<f32>,
        scratch: &mut Vec<f32>,
    ) -> (usize, usize) {
        let (w, h) = (src_w.div_ceil(2), src_h.div_ceil(2));
        scratch.resize(w * src_h, 0.);
        for (out, row) in scratch.chunks_exact_mut(w).zip(src.chunks_exact(src_w)) {
            down_sym_row(row, out);
        }
        dst.resize(w * h, 0.);
        for (y, out) in dst.chunks_exact_mut(w).enumerate() {
            down_sym_col(scratch, w, src_h, h, y, out);
        }
        (w, h)
    }

    /// Symmetric counterpart to [`Self::up_seq`].
    pub(crate) fn up_sym_seq(
        src: &[f32],
        src_w: usize,
        src_h: usize,
        w: usize,
        h: usize,
        dst: &mut Vec<f32>,
        scratch: &mut Vec<f32>,
    ) {
        scratch.resize(w * src_h, 0.);
        for (out, row) in scratch.chunks_exact_mut(w).zip(src.chunks_exact(src_w)) {
            up_sym_row(row, out);
        }
        dst.resize(w * h, 0.);
        for (y, out) in dst.chunks_exact_mut(w).enumerate() {
            up_sym_col(scratch, w, src_h, h, y, out);
        }
    }

    /// Blurred and halved. Rows started after `cancel` is set are left at 0, so a
    /// caller that can cancel checks it before using the result.
    pub(crate) fn down(&self, cancel: Cancel<'_>) -> Self {
        let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let mut wide = vec![0.; w * self.h];
        wide.par_chunks_mut(w)
            .zip(self.data.par_chunks(self.w))
            .for_each(|(out, row)| {
                if cancel.is_cancelled() {
                    return;
                }
                down_row(row, out);
            });
        let mut data = vec![0.; w * h];
        data.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
            if cancel.is_cancelled() {
                return;
            }
            down_col(&wide, w, self.h, y, out);
        });
        Plane { w, h, data }
    }
    /// Doubled to `w` × `h` and blurred, as a Laplacian pyramid expands a level. Rows
    /// started after `cancel` is set are left at 0, as in [`Plane::down`].
    pub(crate) fn up(&self, w: usize, h: usize, cancel: Cancel<'_>) -> Self {
        let mut wide = vec![0.; w * self.h];
        wide.par_chunks_mut(w)
            .zip(self.data.par_chunks(self.w))
            .for_each(|(out, row)| {
                if cancel.is_cancelled() {
                    return;
                }
                up_row(row, out);
            });
        let mut data = vec![0.; w * h];
        data.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
            if cancel.is_cancelled() {
                return;
            }
            up_col(&wide, w, self.h, y, out);
        });
        Plane { w, h, data }
    }
    /// Blurred and halved with exact left-right / top-bottom symmetry at every size.
    ///
    /// On an odd dimension, `0, 2, …, n − 1` already brackets both borders symmetrically
    /// under the 5-tap binomial filter. On an even dimension (`n → n / 2`), sampling only
    /// even indices shifts the center of mass by half a pixel per level, drifting a `1×1`
    /// coarsest level toward `(0, 0)` by ~15% of the frame; the centered 4-tap filter
    /// `[1, 3, 3, 1] / 8` at `2x + 0.5` keeps the center of mass at `0.5` and makes the
    /// full-depth pyramid invariant to 90°/180° rotations and flips.
    #[cfg(test)]
    pub(crate) fn down_sym(&self, cancel: Cancel<'_>) -> Self {
        let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let mut wide = vec![0.; w * self.h];
        wide.par_chunks_mut(w)
            .zip(self.data.par_chunks(self.w))
            .for_each(|(out, row)| {
                if cancel.is_cancelled() {
                    return;
                }
                down_sym_row(row, out);
            });
        let mut data = vec![0.; w * h];
        data.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
            if cancel.is_cancelled() {
                return;
            }
            down_sym_col(&wide, w, self.h, h, y, out);
        });
        Plane { w, h, data }
    }
}
