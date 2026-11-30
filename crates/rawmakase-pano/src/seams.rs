//! Where one frame hands over to the next: each spot of the canvas belongs to
//! the frame that sees it nearest its centre (the largest feathering weight:
//! seams as Brown & Lowe 2007 place them before blending), and each frame's
//! share is that assignment blurred a little, so frames blend only in a
//! narrow band along their seams. Feathering over the whole overlap ghosts
//! whatever differs between the frames there (what moved, what stands near
//! the camera); a narrow band ghosts it only where a seam crosses it.
//!
//! The assignment is made on a grid [`SCALE`] times coarser than the canvas
//! and read back bilinearly, so a gigapixel canvas needs a few tens of
//! megabytes for it.

use crate::render::{Camera, Canvas, inverse};
use rawmakase_cancel::Cancel;
use rayon::prelude::*;

/// Canvas pixels per cell of the seam grid, on each axis.
pub(crate) const SCALE: u32 = 8;
/// The blur's reach, in cells, each of its two passes: the band frames
/// blend over is about 4 × [`RADIUS`] × [`SCALE`] canvas pixels wide.
const RADIUS: usize = 2;
/// A frame's feathering weight times this is added to its share, so a pixel
/// at the panorama's edge the grid gives to no frame still takes the frames
/// that see it.
pub(crate) const FALLBACK: f32 = 1e-3;

/// One frame's share of the canvas on the seam grid: 0 to 1 within its box
/// (cells `x0..x0 + w`, `y0..y0 + h`), 0 outside.
pub(crate) struct Share {
    pub(crate) x0: i64,
    pub(crate) y0: i64,
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) v: Vec<f32>,
}

impl Share {
    fn at(&self, x: i64, y: i64) -> f32 {
        let (i, j) = (x - self.x0, y - self.y0);
        if i < 0 || j < 0 || i >= self.w as i64 || j >= self.h as i64 {
            0.
        } else {
            self.v[j as usize * self.w + i as usize]
        }
    }

    /// The share at a canvas position (pixel centres at `n + 0.5`), read
    /// bilinearly between the cells' centres.
    pub(crate) fn weight(&self, x: f64, y: f64) -> f32 {
        let s = f64::from(SCALE);
        let (u, v) = (x / s - 0.5, y / s - 0.5);
        let (fu, fv) = (u.floor(), v.floor());
        let (tu, tv) = ((u - fu) as f32, (v - fv) as f32);
        let (i, j) = (fu as i64, fv as i64);
        let top = self.at(i, j) * (1. - tu) + self.at(i + 1, j) * tu;
        let bottom = self.at(i, j + 1) * (1. - tu) + self.at(i + 1, j + 1) * tu;
        top * (1. - tv) + bottom * tv
    }

    /// The cells of rows `y0..y0 + rows` of the canvas the bilinear reading
    /// needs: their box (`x0`, `y0`, `w`, `h` in cells) and values, row by
    /// row. Empty where the share has none.
    pub(crate) fn rows(&self, y0: u32, rows: u32) -> ([i64; 4], Vec<f32>) {
        let first = (i64::from(y0) / i64::from(SCALE) - 1).max(self.y0);
        let last = ((i64::from(y0 + rows)).div_euclid(i64::from(SCALE)) + 1)
            .min(self.y0 + self.h as i64 - 1);
        if last < first {
            return ([self.x0, first, self.w as i64, 0], Vec::new());
        }
        let start = (first - self.y0) as usize * self.w;
        let end = (last - self.y0 + 1) as usize * self.w;
        (
            [self.x0, first, self.w as i64, last - first + 1],
            self.v[start..end].to_vec(),
        )
    }
}

/// Every frame's share of `canvas`, in the cameras' order; empty soon after
/// `cancel` is set.
pub(crate) fn shares(canvas: &Canvas, cameras: &[Camera<'_>], cancel: Cancel<'_>) -> Vec<Share> {
    let s = SCALE as usize;
    let (gw, gh) = (
        (canvas.size[0] as usize).div_ceil(s),
        (canvas.size[1] as usize).div_ceil(s),
    );
    // Each cell's frame: the one that sees its centre nearest its own.
    let labels: Vec<i16> = (0..gw * gh)
        .into_par_iter()
        .map(|k| {
            if cancel.is_cancelled() {
                return -1;
            }
            let (i, j) = (k % gw, k / gw);
            let p = [
                canvas.origin[0] + ((i * s) as f64 + s as f64 / 2.),
                canvas.origin[1] + ((j * s) as f64 + s as f64 / 2.),
            ];
            let Some(d) = inverse(canvas.projection, p, canvas.lens.focal) else {
                return -1;
            };
            let mut best = (-1i16, 0f64);
            for (c, camera) in cameras.iter().enumerate() {
                if let Some(w) = camera.feather(&canvas.lens, d)
                    && w > best.1
                {
                    best = (c as i16, w);
                }
            }
            best.0
        })
        .collect();
    if cancel.is_cancelled() {
        return Vec::new();
    }
    (0..cameras.len())
        .into_par_iter()
        .map(|c| share(&labels, gw, gh, c as i16))
        .collect()
}

/// Camera `c`'s share: where `labels` give it the cell, blurred by two box
/// passes of [`RADIUS`].
fn share(labels: &[i16], gw: usize, gh: usize, c: i16) -> Share {
    let (mut min, mut max) = ([usize::MAX; 2], [0usize; 2]);
    for (k, l) in labels.iter().enumerate() {
        if *l == c {
            let (i, j) = (k % gw, k / gw);
            min = [min[0].min(i), min[1].min(j)];
            max = [max[0].max(i), max[1].max(j)];
        }
    }
    if min[0] == usize::MAX {
        return Share {
            x0: 0,
            y0: 0,
            w: 0,
            h: 0,
            v: Vec::new(),
        };
    }
    let pad = 2 * RADIUS + 1;
    let x0 = min[0] as i64 - pad as i64;
    let y0 = min[1] as i64 - pad as i64;
    let (w, h) = (max[0] - min[0] + 1 + 2 * pad, max[1] - min[1] + 1 + 2 * pad);
    let mut v = vec![0f32; w * h];
    for j in 0..h {
        let gj = y0 + j as i64;
        if gj < 0 || gj >= gh as i64 {
            continue;
        }
        for i in 0..w {
            let gi = x0 + i as i64;
            if gi >= 0 && gi < gw as i64 && labels[gj as usize * gw + gi as usize] == c {
                v[j * w + i] = 1.;
            }
        }
    }
    for _ in 0..2 {
        v = box_blur(&v, w, h);
    }
    Share { x0, y0, w, h, v }
}

/// `v` (`w` × `h`) averaged over squares of side 2 × [`RADIUS`] + 1, zero
/// outside.
fn box_blur(v: &[f32], w: usize, h: usize) -> Vec<f32> {
    let n = (2 * RADIUS + 1) as f32;
    let mut rows = vec![0f32; w * h];
    for j in 0..h {
        for i in 0..w {
            let (a, b) = (i.saturating_sub(RADIUS), (i + RADIUS).min(w - 1));
            rows[j * w + i] = v[j * w + a..=j * w + b].iter().sum::<f32>() / n;
        }
    }
    let mut out = vec![0f32; w * h];
    for j in 0..h {
        let (a, b) = (j.saturating_sub(RADIUS), (j + RADIUS).min(h - 1));
        for i in 0..w {
            out[j * w + i] = (a..=b).map(|jj| rows[jj * w + i]).sum::<f32>() / n;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_reads_back_bilinearly() {
        let share = Share {
            x0: 2,
            y0: 1,
            w: 2,
            h: 1,
            v: vec![1., 0.],
        };
        let s = f64::from(SCALE);
        // At the first cell's centre, halfway to the second, and outside.
        assert_eq!(share.weight(2.5 * s, 1.5 * s), 1.);
        assert_eq!(share.weight(3. * s, 1.5 * s), 0.5);
        assert_eq!(share.weight(10. * s, 1.5 * s), 0.);
    }

    #[test]
    fn blurring_keeps_a_flat_share() {
        let v = vec![1f32; 25];
        let out = box_blur(&v, 5, 5);
        assert!((out[12] - 1.).abs() < 1e-6);
        // At the corner, half the square on each axis is outside.
        assert!((out[0] - 9. / 25.).abs() < 1e-6);
    }
}
