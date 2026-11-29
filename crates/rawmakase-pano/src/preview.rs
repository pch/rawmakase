//! What a window shows of a solved panorama before it is stitched: where
//! each place's frame falls on the canvas, the same panorama in another
//! projection, and Auto Crop as near as the frames' outlines tell. All of it
//! comes from the solve's cameras, without decoding a frame again.
//!
//! The outlines are the frames' rectangles as the canvas is measured
//! ([`crate::projection`]): without the lens's distortion, which moves a
//! frame's edges by a few pixels at most. So the crop drawn here can differ
//! from the stitch's, which is measured on what the frames cover, by a little
//! at its edges.

use crate::linalg::{apply, normalized, transpose};
use crate::{Error, Projection, Solution};

/// Points along each edge of an outline.
const STEPS: usize = 16;
/// The crop estimate's grid has at most this many cells along its longer
/// side.
const CELLS: usize = 512;

impl Solution {
    /// Each place's frame on the canvas, in [`Self::positions`]' order: its
    /// border in canvas pixels (x right, y down, from the canvas's top left
    /// corner), in order around the frame. A point the projection can't show
    /// is left out.
    pub fn outlines(&self) -> Vec<Vec<[f64; 2]>> {
        let f = self.lens.focal;
        self.rotations
            .iter()
            .zip(&self.sizes)
            .map(|(r, size)| {
                let (w, h) = (f64::from(size[0]) / 2., f64::from(size[1]) / 2.);
                let rt = transpose(r);
                let corners = [[-w, -h], [w, -h], [w, h], [-w, h]];
                (0..4)
                    .flat_map(|edge| {
                        let (a, b) = (corners[edge], corners[(edge + 1) % 4]);
                        (0..STEPS).map(move |i| {
                            let t = i as f64 / STEPS as f64;
                            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
                        })
                    })
                    .filter_map(|p| {
                        let d = normalized(apply(&rt, [p[0] / f, p[1] / f, 1.]));
                        let q = self.projection.forward(d, f)?;
                        Some([q[0] - self.origin[0], q[1] - self.origin[1]])
                    })
                    .collect()
            })
            .collect()
    }

    /// Auto Crop as the outlines tell it: the largest rectangle they cover
    /// wholly, as a recipe's crop (`[left, top, right, bottom]` in 0–1 of the
    /// canvas). `None` when they cover the whole canvas.
    pub fn crop_estimate(&self) -> Option<[f32; 4]> {
        let [w, h] = self.canvas.map(|v| v as f64);
        let cell = (w.max(h) / CELLS as f64).max(1.);
        let (gw, gh) = ((w / cell).ceil() as usize, (h / cell).ceil() as usize);
        let outlines = self.outlines();
        // Each outline's bounding box, so a point outside it isn't tested
        // against its edges.
        let boxes: Vec<[f64; 4]> = outlines
            .iter()
            .map(|o| {
                o.iter().fold(
                    [
                        f64::INFINITY,
                        f64::INFINITY,
                        f64::NEG_INFINITY,
                        f64::NEG_INFINITY,
                    ],
                    |b, p| {
                        [
                            b[0].min(p[0]),
                            b[1].min(p[1]),
                            b[2].max(p[0]),
                            b[3].max(p[1]),
                        ]
                    },
                )
            })
            .collect();
        // Whether each corner of the grid's cells is inside a frame.
        let covered: Vec<bool> = (0..=gh)
            .flat_map(|j| (0..=gw).map(move |i| (i, j)))
            .map(|(i, j)| {
                let p = [
                    (i as f64 * cell).min(w - 0.5).max(0.5),
                    (j as f64 * cell).min(h - 0.5).max(0.5),
                ];
                outlines.iter().zip(&boxes).any(|(o, b)| {
                    (b[0]..=b[2]).contains(&p[0]) && (b[1]..=b[3]).contains(&p[1]) && inside(o, p)
                })
            })
            .collect();
        let at = |i: usize, j: usize| covered[j * (gw + 1) + i];
        let open: Vec<bool> = (0..gh)
            .flat_map(|j| (0..gw).map(move |i| (i, j)))
            .map(|(i, j)| !(at(i, j) && at(i + 1, j) && at(i, j + 1) && at(i + 1, j + 1)))
            .collect();
        if !open.contains(&true) {
            return None;
        }
        let [x, y, cw, ch] = crate::crop::largest(&open, gw, gh)?;
        Some([
            (x as f64 * cell / w) as f32,
            (y as f64 * cell / h) as f32,
            (((x + cw) as f64 * cell).min(w) / w) as f32,
            (((y + ch) as f64 * cell).min(h) / h) as f32,
        ])
    }

    /// The same panorama in `projection` (`None` chooses one by the field of
    /// view, as the solve does): only the canvas changes, so this is
    /// immediate. An error when the photos span too wide a field for it.
    pub fn reprojected(&self, projection: Option<Projection>) -> Result<Solution, Error> {
        let layout = crate::lay_out(projection, &self.rotations, self.lens.focal, &self.sizes)?;
        Ok(Solution {
            projection: layout.projection,
            extent: layout.extent,
            canvas: layout.canvas,
            origin: layout.origin,
            ..self.clone()
        })
    }
}

/// Whether `p` is inside the polygon `outline` (even–odd rule).
fn inside(outline: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut inside = false;
    let n = outline.len();
    for k in 0..n {
        let (a, b) = (outline[k], outline[(k + n - 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if p[0] < x {
                inside = !inside;
            }
        }
    }
    inside
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Whether `p` is inside `outline`, for other modules' tests.
    pub(crate) fn covers(outline: &[[f64; 2]], p: [f64; 2]) -> bool {
        inside(outline, p)
    }

    #[test]
    fn a_point_inside_and_outside_a_square() {
        let square = [[0., 0.], [2., 0.], [2., 2.], [0., 2.]];
        assert!(inside(&square, [1., 1.]));
        assert!(!inside(&square, [3., 1.]));
        assert!(!inside(&square, [1., -0.5]));
    }
}
