//! Finding a 24-patch chart in a photo's camera RGB: flat, roughly square areas are
//! collected, lattices of 6 × 4 are grown from each and its neighbours, and of those
//! that fit, the one whose colors are closest to the chart's is taken, which also
//! tells its orientation.
use super::{COLUMNS, PATCHES, ROWS, Rgb, mean_error, unconstrained};
use rawmakase_cancel::Cancel;
use rayon::prelude::*;

/// Fewest patches a lattice must meet as flat areas of their own.
const LEAST_MET: usize = 14;
/// The largest mean ΔE00, after a free 3 × 3 fit, of colors taken to be the chart's.
const MOST_ERROR: f64 = 7.;
/// The most flat areas looked at, the largest first.
const MOST_AREAS: usize = 600;
/// Half the side of the area measured in a patch, and samples along it. A patch's
/// center is a whole number on the lattice; its edge is about 0.4 from it.
const HALF: f64 = 0.22;
const ALONG: usize = 5;

/// A chart's place: the homography from its lattice (column, row) to pixels.
#[derive(Clone, Copy, Debug)]
pub(super) struct Place([f64; 9]);

fn cell(patch: usize) -> [f64; 2] {
    [(patch % COLUMNS) as f64, (patch / COLUMNS) as f64]
}

impl Place {
    /// The least squares homography taking each patch to its point, in coordinates
    /// scaled by `size` to keep the system well conditioned.
    fn through(points: &[(usize, [f64; 2])], size: f64) -> Option<Self> {
        let mut a = vec![vec![0f64; 9]; 8];
        for (patch, [u, v]) in points {
            let [x, y] = cell(*patch);
            let (u, v) = (u / size, v / size);
            for row in [
                [x, y, 1., 0., 0., 0., -u * x, -u * y, u],
                [0., 0., 0., x, y, 1., -v * x, -v * y, v],
            ] {
                for i in 0..8 {
                    for k in 0..9 {
                        a[i][k] += row[i] * row[k];
                    }
                }
            }
        }
        let h = crate::camera_look::solve::gauss_solve(a)?;
        Some(Self(std::array::from_fn(|i| match i {
            0..6 => h[i] * size,
            6 | 7 => h[i],
            _ => 1.,
        })))
    }
    pub(super) fn at(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let h = &self.0;
        let w = h[6] * x + h[7] * y + h[8];
        [
            (h[0] * x + h[1] * y + h[2]) / w,
            (h[3] * x + h[4] * y + h[5]) / w,
        ]
    }
    /// The corners of the area measured in `patch`.
    pub(super) fn quad(&self, patch: usize) -> [[f64; 2]; 4] {
        let [x, y] = cell(patch);
        [(-HALF, -HALF), (HALF, -HALF), (HALF, HALF), (-HALF, HALF)]
            .map(|(dx, dy)| self.at([x + dx, y + dy]))
    }
    /// Each patch's samples; `None` when one falls outside the photo.
    pub(super) fn samples(&self, pixels: &[Rgb], w: usize, h: usize) -> Option<Vec<Vec<Rgb>>> {
        let step = |i: usize| HALF * (2. * i as f64 / (ALONG - 1) as f64 - 1.);
        (0..PATCHES)
            .map(|patch| {
                let [x, y] = cell(patch);
                (0..ALONG * ALONG)
                    .map(|i| {
                        let [u, v] = self.at([x + step(i % ALONG), y + step(i / ALONG)]);
                        let (u, v) = (u.round(), v.round());
                        if !(u >= 0. && v >= 0. && u < w as f64 && v < h as f64) {
                            return None;
                        }
                        let p = pixels[v as usize * w + u as usize];
                        p.iter().all(|c| c.is_finite()).then_some(p)
                    })
                    .collect()
            })
            .collect()
    }
}

/// A flat area: its center and the side of a square of its size.
#[derive(Clone, Copy, Debug)]
struct Area {
    at: [f64; 2],
    side: f64,
}

/// The largest change to a neighbouring pixel, over the channels, in stops.
fn steps(pixels: &[Rgb], w: usize, h: usize) -> Vec<f32> {
    let log: Vec<Rgb> = pixels
        .iter()
        .map(|p| p.map(|v| (if v.is_finite() { v.max(0.) } else { 0. } + 0.004).log2()))
        .collect();
    // A Gaussian of one pixel, along x and then y.
    let kernel = [0.054_49f32, 0.244_2, 0.402_62, 0.244_2, 0.054_49];
    let blur = |src: &[Rgb], stride: usize| -> Vec<Rgb> {
        (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (at, len) = match stride {
                    1 => (i % w, w),
                    _ => (i / w, h),
                };
                std::array::from_fn(|c| {
                    kernel
                        .iter()
                        .enumerate()
                        .map(|(k, g)| {
                            let to = (at + k).saturating_sub(2).min(len - 1);
                            g * src[i + to * stride - at * stride][c]
                        })
                        .sum()
                })
            })
            .collect()
    };
    let smooth = blur(&blur(&log, 1), w);
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                return f32::INFINITY;
            }
            (0..3)
                .map(|c| {
                    let dx = smooth[i + 1][c] - smooth[i - 1][c];
                    let dy = smooth[i + w][c] - smooth[i - w][c];
                    dx.hypot(dy) / 2.
                })
                .fold(0., f32::max)
        })
        .collect()
}

/// The roughly square flat areas, at three limits of flatness: noise breaks up a dark
/// patch at the strictest, and blur joins patches to their frame at the loosest.
fn areas(pixels: &[Rgb], w: usize, h: usize, cancel: Cancel<'_>) -> Vec<Area> {
    let steps = steps(pixels, w, h);
    let mut found = Vec::new();
    let mut stack = Vec::new();
    for limit in [0.03f32, 0.06, 0.1] {
        if cancel.is_cancelled() {
            break;
        }
        let mut open: Vec<bool> = steps.iter().map(|s| *s < limit).collect();
        for start in 0..w * h {
            if !open[start] {
                continue;
            }
            open[start] = false;
            stack.push(start);
            let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
            let (mut count, mut sum) = (0usize, [0usize; 2]);
            while let Some(i) = stack.pop() {
                let (x, y) = (i % w, i / w);
                (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
                count += 1;
                sum = [sum[0] + x, sum[1] + y];
                // The border is never open, so every neighbour is in the photo.
                for next in [i - 1, i + 1, i - w, i + w] {
                    if open[next] {
                        open[next] = false;
                        stack.push(next);
                    }
                }
            }
            let (bw, bh) = (x1 - x0 + 1, y1 - y0 + 1);
            let (short, long) = (bw.min(bh), bw.max(bh));
            // A chart turned 45° fills half its box.
            if short >= 10
                && long <= w.max(h) / 5
                && long * 10 <= short * 19
                && count * 100 >= bw * bh * 45
            {
                found.push(Area {
                    at: sum.map(|s| s as f64 / count as f64),
                    side: (count as f64).sqrt(),
                });
            }
        }
    }
    found.sort_by(|a, b| b.side.total_cmp(&a.side));
    let mut kept: Vec<Area> = Vec::new();
    for area in found {
        if kept.len() == MOST_AREAS {
            break;
        }
        if kept
            .iter()
            .all(|k| distance(k.at, area.at) > 0.4 * area.side)
        {
            kept.push(area);
        }
    }
    kept
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The areas by the square of `SQUARE` pixels their center is in, a row of `across`
/// squares after another: a lattice looks up places, thousands of them in a photo of a
/// regular grid.
struct Places {
    squares: Vec<Vec<[f64; 2]>>,
    across: usize,
}
const SQUARE: f64 = 24.;
impl Places {
    fn new(areas: &[Area], w: usize, h: usize) -> Self {
        let across = (w as f64 / SQUARE) as usize + 1;
        let mut squares = vec![Vec::new(); across * ((h as f64 / SQUARE) as usize + 1)];
        for a in areas {
            let [x, y] = a.at.map(|v| (v / SQUARE) as usize);
            squares[y * across + x].push(a.at);
        }
        Self { squares, across }
    }
    /// The center nearest `at`, within `reach`.
    fn nearest(&self, at: [f64; 2], reach: f64) -> Option<[f64; 2]> {
        // Casting takes what is left of or above the photo to its first square.
        let [x0, y0] = at.map(|v| ((v - reach) / SQUARE) as usize);
        let [x1, y1] = at.map(|v| ((v + reach) / SQUARE) as usize);
        let down = self.squares.len() / self.across;
        (y0..=y1.min(down - 1))
            .flat_map(|y| (x0..=x1.min(self.across - 1)).map(move |x| y * self.across + x))
            .flat_map(|i| &self.squares[i])
            .map(|p| (distance(*p, at), *p))
            .filter(|(d, _)| *d < reach)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, p)| p)
    }
}

/// The lattice with `patch` at `seed` and steps `u` along a row and `v` along a
/// column, grown outwards from there and fitted again as it meets more areas.
fn grow(
    places: &Places,
    seed: Area,
    [u, v]: [[f64; 2]; 2],
    patch: usize,
    size: f64,
) -> Option<Place> {
    let [c0, r0] = cell(patch);
    let straight = |[c, r]: [f64; 2]| -> [f64; 2] {
        std::array::from_fn(|i| seed.at[i] + (c - c0) * u[i] + (r - r0) * v[i])
    };
    let mut place: Option<Place> = None;
    for ring in 1..COLUMNS {
        let met: Vec<(usize, [f64; 2])> = (0..PATCHES)
            .filter(|p| {
                let [c, r] = cell(*p);
                (c - c0).abs().max((r - r0).abs()) <= ring as f64
            })
            .filter_map(|p| {
                let at = place.map_or_else(|| straight(cell(p)), |h| h.at(cell(p)));
                Some((p, places.nearest(at, 0.35 * seed.side)?))
            })
            .collect();
        if met.len() < 4 {
            return None;
        }
        // Four or five points can lie on one line, or nearly fix no perspective.
        if met.len() >= 6 {
            place = Some(Place::through(&met, size)?);
        }
        if ring + 1 == COLUMNS && met.len() < LEAST_MET {
            return None;
        }
    }
    place
}

/// The chart in `pixels` (camera RGB, `w` pixels a row), if there is one.
pub(super) fn chart(pixels: &[Rgb], w: usize, h: usize, cancel: Cancel<'_>) -> Option<Place> {
    if w < 3 || h < 3 {
        return None;
    }
    let areas = areas(pixels, w, h, cancel);
    let places = Places::new(&areas, w, h);
    let size = w.max(h) as f64;
    let from = |seed: &Area| -> Option<(f64, Place)> {
        let near: Vec<[f64; 2]> = areas
            .iter()
            .filter(|a| {
                let d = distance(a.at, seed.at);
                (0.9..2.1).contains(&(d / seed.side)) && (0.6..1.6).contains(&(a.side / seed.side))
            })
            .map(|a| [a.at[0] - seed.at[0], a.at[1] - seed.at[1]])
            .collect();
        let mut best: Option<(f64, Place)> = None;
        for u in &near {
            for v in &near {
                let [lu, lv] = [u, v].map(|d| d[0].hypot(d[1]));
                if (u[0] * v[0] + u[1] * v[1]).abs() > 0.45 * lu * lv {
                    continue;
                }
                // Wherever the seed is on the chart, a quarter of its surroundings
                // is too.
                let around = [[1., 1.], [1., -1.], [-1., 1.], [-1., -1.]]
                    .iter()
                    .any(|[a, b]| {
                        let at = std::array::from_fn(|i| seed.at[i] + a * u[i] + b * v[i]);
                        places.nearest(at, 0.35 * seed.side).is_some()
                    });
                if !around {
                    continue;
                }
                for patch in 0..PATCHES {
                    if cancel.is_cancelled() {
                        return None;
                    }
                    let Some(place) = grow(&places, *seed, [*u, *v], patch, size) else {
                        continue;
                    };
                    let Some(error) = place.samples(pixels, w, h).and_then(|s| likeness(&s)) else {
                        continue;
                    };
                    if best.is_none_or(|(least, _)| error < least) {
                        best = Some((error, place));
                    }
                }
            }
        }
        best
    };
    areas
        .par_iter()
        .filter_map(from)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .filter(|(error, _)| *error <= MOST_ERROR && !cancel.is_cancelled())
        .map(|(_, place)| place)
}

/// How far `samples` are from the chart's colors, a mean ΔE00 after the 3 × 3 matrix
/// that brings them closest; `None` when their greys don't darken as the chart's do.
fn likeness(samples: &[Vec<Rgb>]) -> Option<f64> {
    let colors: Vec<[f64; 3]> = samples.iter().map(|s| super::middle(s)).collect();
    let greys = colors[3 * COLUMNS..].iter().map(|c| c.iter().sum::<f64>());
    if !greys.is_sorted_by(|a, b| a > b) {
        return None;
    }
    let m = unconstrained(&colors)?;
    Some(mean_error(&m, &colors))
}

const _: () = assert!(COLUMNS * ROWS == PATCHES);
