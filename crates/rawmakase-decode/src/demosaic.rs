//! RAWmakase's own demosaicing of unpacked sensor data.
//!
//! Input is the visible-area CFA, black-subtracted, normalized to white and white
//! balanced, with a 48×48 color pattern (0 red, 1 green, 2 blue), which covers Bayer
//! (2 or 16 pixel) and X-Trans (6 pixel) periods. Both Bayer and
//! X-Trans use the same two passes:
//!
//! 1. Green at red/blue sites, interpolated along the direction of least gradient
//!    (Hamilton–Adams with Laplacian correction on Bayer, where the color two pixels
//!    away is the same; gradient-weighted neighbours on X-Trans).
//! 2. Red and blue everywhere from the color difference to green (R − G, B − G) of
//!    the nearest same-color samples, which keeps edges aligned across channels.
use rayon::prelude::*;

mod stripes;
mod xtrans;
#[cfg(test)]
pub(crate) use xtrans::demosaic as xtrans_demosaic;
/// How far a sample can change the X-Trans demosaic's pixels, before its
/// stripe pass.
pub(crate) const XTRANS_REACH: usize = xtrans::CANDIDATE_EDGE;

/// Side of the color pattern: a common multiple of the 2, 6 and 16 pixel periods.
pub(crate) const PATTERN: usize = 48;

pub(crate) struct Cfa<'a> {
    pub data: &'a [f32],
    pub width: usize,
    pub height: usize,
    pub pattern: &'a [u8; PATTERN * PATTERN],
    /// Per color, the level of a sample at the sensor's white: its white balance.
    pub white: [f32; 3],
}
impl Cfa<'_> {
    #[inline]
    fn color(&self, x: usize, y: usize) -> u8 {
        self.pattern[(y % PATTERN) * PATTERN + x % PATTERN]
    }
    /// Mirrors coordinates at the borders, which keeps the Bayer color parity.
    #[inline]
    fn reflect(v: isize, n: usize) -> usize {
        let n = n as isize;
        let v = if v < 0 { -v } else { v };
        let v = if v >= n { 2 * (n - 1) - v } else { v };
        v.clamp(0, n - 1) as usize
    }
    #[inline]
    fn at(&self, x: isize, y: isize) -> f32 {
        let (x, y) = (Self::reflect(x, self.width), Self::reflect(y, self.height));
        self.data[y * self.width + x]
    }
    #[inline]
    fn color_at(&self, x: isize, y: isize) -> u8 {
        let (x, y) = (Self::reflect(x, self.width), Self::reflect(y, self.height));
        self.color(x, y)
    }
    /// A Bayer pattern repeats every two pixels with two greens per 2×2 block.
    fn is_bayer(&self) -> bool {
        (0..PATTERN).all(|y| (0..PATTERN).all(|x| self.color(x, y) == self.color(x % 2, y % 2)))
            && (0..2)
                .flat_map(|y| (0..2).map(move |x| (x, y)))
                .filter(|(x, y)| self.color(*x, *y) == 1)
                .count()
                == 2
    }
}

/// The source pixels of half-size pixel `i` on a side of `n` pixels, the layout
/// of every half-size draft ([`half()`], and an image that is not a mosaic beyond
/// [`crate::raw::HALF_BEYOND_PIXELS`]): ⌈n/2⌉ pixels, pixel `i` the two at `2i`, reaching
/// one pixel back where an odd side leaves a single one; a side of one pixel is
/// that pixel.
pub(crate) fn half_block(i: usize, n: usize) -> std::ops::Range<usize> {
    let start = (2 * i).min(n.saturating_sub(2));
    start..(start + 2).min(n)
}

/// An image of `width` x `height` at half size, laid out as every half-size
/// draft is ([`half_block`]): each pixel the mean of its block's, which `pixel`
/// gives by position. It makes no full-size image of its own; what `pixel`
/// reads from is the caller's.
pub(crate) fn halve(
    width: usize,
    height: usize,
    pixel: impl Fn(usize, usize) -> [f32; 3] + Sync,
) -> (usize, usize, Vec<[f32; 3]>) {
    let (w, h) = (width.div_ceil(2), height.div_ceil(2));
    let pixels = (0..w * h)
        .into_par_iter()
        .map(|k| {
            let (xs, ys) = (half_block(k % w, width), half_block(k / w, height));
            let n = (xs.len() * ys.len()) as f32;
            let mut sum = [0f32; 3];
            for y in ys {
                for x in xs.clone() {
                    let p = pixel(x, y);
                    for c in 0..3 {
                        sum[c] += p[c];
                    }
                }
            }
            sum.map(|v| v / n)
        })
        .collect();
    (w, h, pixels)
}

/// A half-size image of ⌈W/2⌉ × ⌈H/2⌉ pixels, for drafts: pixel (i, j) is
/// the 2 × 2 block of the mosaic at (2i, 2j), reaching one pixel back where
/// an odd side leaves a single row or column ([`half_block`]). A Bayer block
/// gives its red, its blue and the mean of its greens; another pattern is
/// demosaiced in full and the block's pixels averaged.
pub(crate) fn half(cfa: &Cfa) -> (usize, usize, Vec<[f32; 3]>) {
    #[cfg(target_arch = "wasm32")]
    if !cfa.is_bayer()
        && let Some(third) = xtrans_third(cfa)
    {
        return third;
    }

    let (w, h) = (cfa.width.div_ceil(2), cfa.height.div_ceil(2));
    // The block's corner, inside the image.
    let start = |i: usize, n: usize| half_block(i, n).start;
    let one = |n: usize| n < 2;
    let pixels = if cfa.is_bayer() && !one(cfa.width) && !one(cfa.height) {
        (0..w * h)
            .into_par_iter()
            .map(|k| {
                let (x0, y0) = (start(k % w, cfa.width), start(k / w, cfa.height));
                let mut sum = [0f32; 3];
                for y in y0..y0 + 2 {
                    for x in x0..x0 + 2 {
                        sum[usize::from(cfa.color(x, y))] += cfa.data[y * cfa.width + x];
                    }
                }
                [sum[0].max(0.), (sum[1] / 2.).max(0.), sum[2].max(0.)]
            })
            .collect()
    } else {
        let full = demosaic(cfa);
        // Signed below-black noise is clipped before averaging, so X-Trans
        // half-size drafts, Library previews and Camera Look fits match Fit
        // view and export shadow brightness without a magenta cast.
        let width = cfa.width;
        halve(width, cfa.height, |x, y| {
            rawmakase_engine::develop::color_noise::clip_at_black(full[y * width + x])
        })
        .2
    };
    (w, h, pixels)
}

/// Fast 3×3 block decode for Fujifilm X-Trans sensors in single-threaded WASM.
///
/// Every 3×3 tile of the 6×6 X-Trans CFA holds all three channels (5 G, 2 R, 2 B),
/// producing 2000–2576 px on 24–40 MP sensors (still above the 1600 px web preview)
/// in a single pass (~20 ms, ~10× less peak memory) instead of running the full
/// 4-direction X-Trans demosaic on all 24–40 M pixels on one WASM thread.
/// Desktop builds never call this and continue to run full `xtrans::demosaic`.
#[cfg(any(target_arch = "wasm32", test))]
fn xtrans_third(cfa: &Cfa) -> Option<(usize, usize, Vec<[f32; 3]>)> {
    if cfa.width < 3 || cfa.height < 3 {
        return None;
    }
    // Verify that every 3×3 window at any 6×6 phase contains all three channels
    // (including shifted trailing blocks when width/height is not a multiple of 3).
    for py in 0..PATTERN {
        for px in 0..PATTERN {
            let mut has = [false; 3];
            for dy in 0..3 {
                for dx in 0..3 {
                    has[usize::from(cfa.color(px + dx, py + dy))] = true;
                }
            }
            if !has.into_iter().all(|present| present) {
                return None;
            }
        }
    }

    let w = cfa.width.div_ceil(3);
    let h = cfa.height.div_ceil(3);
    let stride = cfa.width;
    let mut pixels = Vec::with_capacity(w * h);
    for by in 0..h {
        let y0 = (by * 3).min(cfa.height - 3);
        for bx in 0..w {
            let x0 = (bx * 3).min(cfa.width - 3);
            let mut sum = [0f32; 3];
            let mut count = [0u32; 3];
            for y in y0..y0 + 3 {
                let row = y * stride;
                for x in x0..x0 + 3 {
                    let c = usize::from(cfa.color(x, y));
                    sum[c] += cfa.data[row + x];
                    count[c] += 1;
                }
            }
            pixels.push([
                if count[0] > 0 {
                    (sum[0] / count[0] as f32).max(0.)
                } else {
                    0.
                },
                if count[1] > 0 {
                    (sum[1] / count[1] as f32).max(0.)
                } else {
                    0.
                },
                if count[2] > 0 {
                    (sum[2] / count[2] as f32).max(0.)
                } else {
                    0.
                },
            ]);
        }
    }
    Some((w, h, pixels))
}

pub(crate) fn demosaic(cfa: &Cfa) -> Vec<[f32; 3]> {
    if cfa.is_bayer() {
        // Samples below black stay negative through interpolation and into the
        // camera matrix, matching Camera Raw's working-space clip instead of
        // biasing high-gain R/B noise upward in camera space.
        colour_difference(cfa, &green_bayer(cfa))
    } else {
        xtrans::demosaic(cfa)
    }
}

fn green_bayer(cfa: &Cfa) -> Vec<f32> {
    let (w, h) = (cfa.width, cfa.height);
    let mut g = vec![0f32; w * h];
    g.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        // Two pixels or more from every border nothing is mirrored, so the
        // samples `green_at` reads are read directly.
        let inner = y >= 2 && y + 2 < h;
        for (x, out) in row.iter_mut().enumerate() {
            if cfa.color(x, y) == 1 {
                *out = cfa.data[y * w + x];
            } else if inner && x >= 2 && x + 2 < w {
                let i = y * w + x;
                let d = &cfa.data;
                *out = green_estimate(
                    d[i],
                    [d[i - 1], d[i + 1], d[i - w], d[i + w]],
                    [d[i - 2], d[i + 2], d[i - 2 * w], d[i + 2 * w]],
                );
            } else {
                *out = green_at(cfa, x, y);
            }
        }
    });
    g
}

/// Green at the red or blue sample (`x`, `y`) of [`green_bayer`], mirrored at the
/// borders.
fn green_at(cfa: &Cfa, x: usize, y: usize) -> f32 {
    let (x, y) = (x as isize, y as isize);
    green_estimate(
        cfa.at(x, y),
        [
            cfa.at(x - 1, y),
            cfa.at(x + 1, y),
            cfa.at(x, y - 1),
            cfa.at(x, y + 1),
        ],
        [
            cfa.at(x - 2, y),
            cfa.at(x + 2, y),
            cfa.at(x, y - 2),
            cfa.at(x, y + 2),
        ],
    )
}

/// Green at a red or blue sample `c`, from its neighbours one pixel away (left,
/// right, up, down) and the same color two pixels away (in the same order).
#[inline]
fn green_estimate(c: f32, [l, r, u, d]: [f32; 4], [l2, r2, u2, d2]: [f32; 4]) -> f32 {
    let lap_h = 2. * c - l2 - r2;
    let lap_v = 2. * c - u2 - d2;
    let gh = (l + r) * 0.5 + lap_h * 0.25;
    let gv = (u + d) * 0.5 + lap_v * 0.25;
    let dh = (l - r).abs() + lap_h.abs();
    let dv = (u - d).abs() + lap_v.abs();
    // Blend by inverse gradient instead of a hard switch, avoiding zipper edges.
    let (wh, wv) = (1. / (dh + 1e-5), 1. / (dv + 1e-5));
    let est = (gh * wh + gv * wv) / (wh + wv);
    // Keep the estimate within the neighbouring greens (no overshoot halos).
    let lo = l.min(r).min(u).min(d);
    let hi = l.max(r).max(u).max(d);
    est.clamp(lo, hi)
}

fn colour_difference(cfa: &Cfa, green: &[f32]) -> Vec<[f32; 3]> {
    let (w, h) = (cfa.width, cfa.height);
    // Away from the borders the nearest same-color samples are those at radius 1
    // (a Bayer block's 3 × 3 neighbourhood holds every site) and need no
    // mirroring, so each of the four sites has a fixed list of them; the borders
    // search as `colour_difference_at` does. Both visit the samples in the same
    // order with the same weights, so the result is the same.
    let sites: [[Source; 2]; 4] =
        std::array::from_fn(|site| [0, 2].map(|c| Source::of(cfa, site % 2, site / 2, c)));
    let mut out = vec![[0f32; 3]; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let inner = y > 0 && y + 1 < h;
        for (x, px) in row.iter_mut().enumerate() {
            if !(inner && x > 0 && x + 1 < w) {
                *px = colour_difference_at(cfa, green, x, y);
                continue;
            }
            let i = y * w + x;
            let gc = green[i];
            px[1] = gc;
            for (c, source) in [0, 2].into_iter().zip(&sites[(y % 2) * 2 + x % 2]) {
                px[c] = match source {
                    Source::Own => cfa.data[i],
                    Source::Ring { len, at } => {
                        let mut sum = 0.;
                        let mut total = 0.;
                        let mut all_non_neg = gc >= 0.;
                        for &([dx, dy], wgt) in &at[..*len] {
                            let j = (i as isize + dy * w as isize + dx) as usize;
                            let sample = cfa.data[j];
                            let gj = green[j];
                            all_non_neg &= sample >= 0. && gj >= 0.;
                            sum += (sample - gj) * wgt;
                            total += wgt;
                        }
                        // Prevent negative chromatic undershoots beside clean
                        // non-negative edges while leaving genuine below-black
                        // sensor noise completely unclipped.
                        let est = gc + if total > 0. { sum / total } else { 0. };
                        if all_non_neg { est.max(0.) } else { est }
                    }
                };
            }
        }
    });
    out
}

/// Where a Bayer site away from the borders takes red or blue from: its own
/// sample, or its same-color neighbours at radius 1, as `[dx, dy]` and weight, in
/// the order `colour_difference_at` visits them.
#[derive(Clone, Copy)]
enum Source {
    Own,
    Ring {
        len: usize,
        at: [([isize; 2], f32); 8],
    },
}
impl Source {
    /// Color `c` at the site (`x`, `y`) of the 2 × 2 Bayer block.
    fn of(cfa: &Cfa, x: usize, y: usize, c: u8) -> Self {
        if cfa.color(x, y) == c {
            return Self::Own;
        }
        let mut at = [([0, 0], 0.); 8];
        let mut len = 0;
        for dy in -1..=1isize {
            for dx in -1..=1isize {
                // Two pixels on keeps the site's color and the index positive.
                let (nx, ny) = (
                    (x as isize + dx + 2) as usize,
                    (y as isize + dy + 2) as usize,
                );
                if (dx, dy) == (0, 0) || cfa.color(nx, ny) != c {
                    continue;
                }
                at[len] = ([dx, dy], 1. / ((dx * dx + dy * dy) as f32).sqrt());
                len += 1;
            }
        }
        Self::Ring { len, at }
    }
}

/// Pixel (`x`, `y`) of [`colour_difference`]: red and blue from the color
/// difference to green of the nearest same-color samples, mirrored at the borders.
fn colour_difference_at(cfa: &Cfa, green: &[f32], x: usize, y: usize) -> [f32; 3] {
    let (w, h) = (cfa.width, cfa.height);
    let g = |x: isize, y: isize| green[Cfa::reflect(y, h) * w + Cfa::reflect(x, w)];
    let (xi, yi) = (x as isize, y as isize);
    let gc = g(xi, yi);
    let own = cfa.color(x, y);
    let mut px = [0., gc, 0.];
    for c in [0u8, 2] {
        if own == c {
            px[c as usize] = cfa.at(xi, yi);
            continue;
        }
        // Nearest same-color samples within radius 1, else 2, weighted by
        // inverse distance, interpolating their difference to green.
        let mut sum = 0.;
        let mut total = 0.;
        let mut all_non_neg = gc >= 0.;
        for radius in 1..=2isize {
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    if dx.abs().max(dy.abs()) != radius || cfa.color_at(xi + dx, yi + dy) != c {
                        continue;
                    }
                    let wgt = 1. / ((dx * dx + dy * dy) as f32).sqrt();
                    let sample = cfa.at(xi + dx, yi + dy);
                    let gj = g(xi + dx, yi + dy);
                    all_non_neg &= sample >= 0. && gj >= 0.;
                    sum += (sample - gj) * wgt;
                    total += wgt;
                }
            }
            if total > 0. {
                break;
            }
        }
        let est = gc + if total > 0. { sum / total } else { 0. };
        px[c as usize] = if all_non_neg { est.max(0.) } else { est };
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bayer_pattern() -> [u8; PATTERN * PATTERN] {
        std::array::from_fn(|i| match ((i / PATTERN) % 2, i % 2) {
            (0, 0) => 0,
            (1, 1) => 2,
            _ => 1,
        })
    }
    fn xtrans_pattern() -> [u8; PATTERN * PATTERN] {
        const X: [[u8; 6]; 6] = [
            [1, 1, 0, 1, 1, 2],
            [1, 1, 2, 1, 1, 0],
            [2, 0, 1, 0, 2, 1],
            [1, 1, 2, 1, 1, 0],
            [1, 1, 0, 1, 1, 2],
            [0, 2, 1, 2, 0, 1],
        ];
        std::array::from_fn(|i| X[(i / PATTERN) % 6][(i % PATTERN) % 6])
    }
    fn mosaic(
        pattern: &[u8; PATTERN * PATTERN],
        w: usize,
        h: usize,
        f: impl Fn(usize, usize) -> [f32; 3],
    ) -> Vec<f32> {
        (0..w * h)
            .map(|i| {
                f(i % w, i / w)[pattern[((i / w) % PATTERN) * PATTERN + (i % w) % PATTERN] as usize]
            })
            .collect()
    }
    #[test]
    fn bayer_away_from_the_borders_is_as_at_the_borders() {
        // Every Bayer phase, and the other blocks of two greens `is_bayer`
        // accepts (greens side by side, no blue, two blues), on noise with
        // samples below black, at sizes down to a single pixel.
        let phases = [
            [0, 1, 1, 2],
            [1, 0, 2, 1],
            [1, 2, 0, 1],
            [2, 1, 1, 0],
            [1, 1, 0, 2],
            [1, 0, 1, 2],
            [0, 1, 1, 0],
            [2, 1, 1, 2],
        ];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 40) as f32 / (1u64 << 24) as f32 * 1.2 - 0.1
        };
        for block in phases {
            let pattern: [u8; PATTERN * PATTERN] =
                std::array::from_fn(|i| block[((i / PATTERN) % 2) * 2 + i % 2]);
            for (w, h) in [(1, 1), (2, 3), (3, 2), (17, 12), (40, 31)] {
                let data: Vec<f32> = (0..w * h).map(|_| noise()).collect();
                let cfa = Cfa {
                    data: &data,
                    width: w,
                    height: h,
                    pattern: &pattern,
                    white: [1.; 3],
                };
                let green = green_bayer(&cfa);
                for (i, g) in green.iter().enumerate() {
                    let (x, y) = (i % w, i / w);
                    if cfa.color(x, y) != 1 {
                        let searched = green_at(&cfa, x, y);
                        assert_eq!(g.to_bits(), searched.to_bits(), "{block:?} {w}×{h} at {i}");
                    }
                }
                let out = colour_difference(&cfa, &green);
                for (i, p) in out.iter().enumerate() {
                    let searched = colour_difference_at(&cfa, &green, i % w, i / w);
                    assert_eq!(
                        p.map(f32::to_bits),
                        searched.map(f32::to_bits),
                        "{block:?} {w}×{h} at {i}"
                    );
                }
            }
        }
    }
    #[test]
    fn flat_colour_is_reconstructed_exactly() {
        for pattern in [bayer_pattern(), xtrans_pattern()] {
            let data = mosaic(&pattern, 24, 18, |_, _| [0.4, 0.3, 0.2]);
            let cfa = Cfa {
                data: &data,
                width: 24,
                height: 18,
                pattern: &pattern,
                white: [1.; 3],
            };
            for p in demosaic(&cfa) {
                assert!(
                    (p[0] - 0.4).abs() < 1e-5
                        && (p[1] - 0.3).abs() < 1e-5
                        && (p[2] - 0.2).abs() < 1e-5,
                    "{p:?}"
                );
            }
        }
    }
    #[test]
    fn gray_edges_stay_gray_and_sharp() {
        for pattern in [bayer_pattern(), xtrans_pattern()] {
            let data = mosaic(
                &pattern,
                32,
                24,
                |x, _| if x < 16 { [0.1; 3] } else { [0.8; 3] },
            );
            let cfa = Cfa {
                data: &data,
                width: 32,
                height: 24,
                pattern: &pattern,
                white: [1.; 3],
            };
            let out = demosaic(&cfa);
            for y in 4..20 {
                for x in 2..30 {
                    let p = out[y * 32 + x];
                    // Away from the edge the color is exact; at the edge no strong color fringe.
                    let spread = p.iter().fold(0f32, |a, b| a.max(*b))
                        - p.iter().fold(1f32, |a, b| a.min(*b));
                    assert!(spread < 0.25, "{x},{y}: {p:?}");
                    if !(13..=18).contains(&x) {
                        assert!(spread < 1e-4, "{x},{y}: {p:?}");
                    }
                }
            }
        }
    }
    #[test]
    fn fine_neutral_stripes_stay_neutral_on_xtrans() {
        let pattern = xtrans_pattern();
        let (w, h) = (96, 96);
        // Louvres about as fine as the sensor grid, horizontal and diagonal.
        let stripes: [fn(usize, usize) -> f32; 2] = [
            |_, y| [0.8, 0.2, 0.2][y % 3],
            |x, y| [0.8, 0.2, 0.2][(x + y) % 3],
        ];
        for stripe in stripes {
            let data = mosaic(&pattern, w, h, |x, y| [stripe(x, y); 3]);
            let cfa = Cfa {
                data: &data,
                width: w,
                height: h,
                pattern: &pattern,
                white: [1.; 3],
            };
            let out = demosaic(&cfa);
            let mut worst = 0f32;
            for y in 12..h - 12 {
                for x in 12..w - 12 {
                    let p = out[y * w + x];
                    worst = worst.max((p[0] - p[1]).abs()).max((p[2] - p[1]).abs());
                }
            }
            assert!(worst < 0.08, "color cast {worst}");
        }
    }
    /// `scene` sampled over each pixel's area, as a lens would.
    fn area_sampled(scene: impl Fn(f32, f32) -> [f32; 3]) -> impl Fn(usize, usize) -> [f32; 3] {
        move |x, y| {
            let mut sum = [0f32; 3];
            for sy in 0..4 {
                for sx in 0..4 {
                    let (fx, fy) = ((sx as f32 + 0.5) / 4., (sy as f32 + 0.5) / 4.);
                    let p = scene(x as f32 + fx, y as f32 + fy);
                    for c in 0..3 {
                        sum[c] += p[c] / 16.;
                    }
                }
            }
            sum
        }
    }
    /// The mean false color of 6 × 6 blocks, where moiré shows as bands: how far
    /// each block's R − G and B − G are from the scene's.
    fn colour_bands(
        out: &[[f32; 3]],
        (w, h): (usize, usize),
        truth: impl Fn(usize, usize) -> [f32; 3],
    ) -> f32 {
        let mut casts = Vec::new();
        for by in (12..h - 18).step_by(6) {
            for bx in (12..w - 18).step_by(6) {
                let mut c = [0f32; 2];
                for y in by..by + 6 {
                    for x in bx..bx + 6 {
                        let (p, t) = (out[y * w + x], truth(x, y));
                        c[0] += (p[0] - p[1]) - (t[0] - t[1]);
                        c[1] += (p[2] - p[1]) - (t[2] - t[1]);
                    }
                }
                casts.push((c[0] / 36.).abs().max((c[1] / 36.).abs()));
            }
        }
        casts.iter().sum::<f32>() / casts.len() as f32
    }
    #[test]
    fn coloured_stripes_finer_than_red_and_blue_stay_free_of_bands_on_xtrans() {
        // Warm slats and bluish gaps about three pixels apart, nearly upright, like
        // the mesh on X100F DSCF8231's tower. Their color alternates faster than the
        // red and blue samples, so only the candidate along the slats gets it right;
        // the others leave green and magenta bands that are smooth across a 3 × 3
        // window, which the color variation alone could not tell from real color.
        let pattern = xtrans_pattern();
        let (w, h) = (192, 192);
        let truth = area_sampled(|x, y| {
            if ((x + 0.004 * y) / 3.03).fract() < 0.5 {
                [0.13, 0.12, 0.10]
            } else {
                [0.04, 0.05, 0.065]
            }
        });
        let data = mosaic(&pattern, w, h, &truth);
        let cfa = Cfa {
            data: &data,
            width: w,
            height: h,
            pattern: &pattern,
            white: [1.; 3],
        };
        let bands = colour_bands(&demosaic(&cfa), (w, h), &truth);
        // Measured band error 0.000242; a four-pixel color reach leaves bands
        // above the limit because it falls back across the slats.
        assert!(bands < 0.0005, "color bands: mean {bands}");
    }
    #[test]
    fn faint_coloured_stripes_in_noise_stay_free_of_bands_on_xtrans() {
        // Faint warm slats and bluish gaps about three pixels apart under sensor
        // noise, like the lower mesh on X100F DSCF8231's tower. Against all of the
        // local variance, noise included, the stripes' share fell short and their
        // bands stayed; along lines averaged across the stripes, noise mostly
        // cancels.
        let pattern = xtrans_pattern();
        let (w, h) = (192, 192);
        let truth = area_sampled(|x, y| {
            if ((x + 0.004 * y) / 3.03).fract() < 0.5 {
                [0.095, 0.09, 0.08]
            } else {
                [0.06, 0.065, 0.075]
            }
        });
        let mut data = mosaic(&pattern, w, h, &truth);
        // Deterministic noise of about 0.005 (a sum of uniform values).
        let mut state = 0x2545_f491_4f6c_dd1du64;
        for v in &mut data {
            let mut n = 0.;
            for _ in 0..4 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                n += (state >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
            }
            *v += n * 0.0087;
        }
        let cfa = Cfa {
            data: &data,
            width: w,
            height: h,
            pattern: &pattern,
            white: [1.; 3],
        };
        let bands = colour_bands(&demosaic(&cfa), (w, h), &truth);
        // Measured band error 0.001015. Measuring unaveraged lines lets sensor
        // noise hide the stripes instead of suppressing their false color.
        assert!(bands < 0.0015, "color bands: mean {bands}");
    }
    #[test]
    fn coarser_coloured_detail_keeps_its_colour_on_xtrans() {
        // Red and blue stripes eight pixels apart, which the samples resolve, and a
        // dark edge with a two-pixel green fringe, like a lens's color fringe:
        // neither is taken for stripes too fine for their color.
        let pattern = xtrans_pattern();
        let (w, h) = (192, 192);
        let truth = area_sampled(|x, y| {
            if y < 96. {
                if (x / 8.).fract() < 0.5 {
                    [0.30, 0.10, 0.08]
                } else {
                    [0.06, 0.10, 0.28]
                }
            } else if x < 96. {
                [0.03; 3]
            } else if x < 98. {
                [0.10, 0.30, 0.10]
            } else {
                [0.40; 3]
            }
        });
        let data = mosaic(&pattern, w, h, &truth);
        let cfa = Cfa {
            data: &data,
            width: w,
            height: h,
            pattern: &pattern,
            white: [1.; 3],
        };
        let out = demosaic(&cfa);
        let mut kept = [0f32; 2];
        for (k, (ys, xs)) in [(20..76, 20..172), (110..180, 96..98)]
            .into_iter()
            .enumerate()
        {
            let (mut got, mut want) = (0f32, 0f32);
            for y in ys {
                for x in xs.clone() {
                    let (p, t) = (out[y * w + x], truth(x, y));
                    got += (p[0] - p[1]).abs() + (p[2] - p[1]).abs();
                    want += (t[0] - t[1]).abs() + (t[2] - t[1]).abs();
                }
            }
            kept[k] = got / want;
        }
        assert!(kept.iter().all(|&k| k > 0.8), "color kept: {kept:?}");
    }
    #[test]
    fn colour_changing_along_fine_stripes_is_kept_on_xtrans() {
        // Neutral stripes about three pixels apart, the period whose color the
        // samples cannot tell, on a surface whose color changes along them every
        // 24 pixels, which the directional demosaic resolves: only color across
        // the stripes is replaced by its mean.
        let pattern = xtrans_pattern();
        let (w, h) = (192, 288);
        let truth = area_sampled(|x, y| {
            let l = 0.16 + 0.07 * (std::f32::consts::TAU * x / 3.03).sin();
            let c = 0.04 * (std::f32::consts::TAU * y / 24.).sin();
            [l + c, l, l - c]
        });
        let data = mosaic(&pattern, w, h, &truth);
        let cfa = Cfa {
            data: &data,
            width: w,
            height: h,
            pattern: &pattern,
            white: [1.; 3],
        };
        let out = demosaic(&cfa);
        // The spread of each row's mean R − B, against the scene's.
        let spread = |f: &dyn Fn(usize, usize) -> f32| {
            let rows: Vec<f32> = (40..h - 40)
                .map(|y| (40..w - 40).map(|x| f(x, y)).sum::<f32>() / (w - 80) as f32)
                .collect();
            let mean = rows.iter().sum::<f32>() / rows.len() as f32;
            (rows.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / rows.len() as f32).sqrt()
        };
        let got = spread(&|x, y| out[y * w + x][0] - out[y * w + x][2]);
        let want = spread(&|x, y| {
            let t = truth(x, y);
            t[0] - t[2]
        });
        // Measured retained amplitude 0.746. An unconditional area mean erases
        // this resolved color variation along the slats.
        assert!(got / want > 0.65, "color kept: {}", got / want);
    }
    #[test]
    fn stripes_colour_stays_within_the_colours_it_averages() {
        // Small patches of fine stripes, along the rows and down the columns, in
        // noise: points near them can be weighted while nothing of their own axis
        // counts, and a mean taken over the rounding left in empty running sums
        // made a pixel thousands of times too bright.
        let (w, h) = (400, 600);
        let mut seed = 1u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32
        };
        let image: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let wave = |v: usize| 0.08 * (std::f32::consts::TAU * v as f32 / 3.03).sin();
                let l = 0.1
                    + match ((x / 20) % 4, (y / 20) % 4) {
                        (0, 0) => wave(x),
                        (2, 2) => wave(y),
                        _ => 0.,
                    };
                [l + 0.03 * noise(), l + 0.03 * noise(), l + 0.03 * noise()]
            })
            .collect();
        let mut out = image.clone();
        stripes::suppress(&mut out, w, h);
        let chroma = |p: &[f32; 3]| [p[0] - p[1], p[2] - p[1]];
        let (lo, hi) = image.iter().map(chroma).fold(
            ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]),
            |(lo, hi), c| {
                (
                    [lo[0].min(c[0]), lo[1].min(c[1])],
                    [hi[0].max(c[0]), hi[1].max(c[1])],
                )
            },
        );
        assert_ne!(out, image, "the stripes are suppressed");
        for p in &out {
            let c = chroma(p);
            assert!(
                (0..2).all(|k| c[k] >= lo[k] - 1e-4 && c[k] <= hi[k] + 1e-4),
                "{p:?} outside {lo:?}..{hi:?}"
            );
        }
    }
    #[test]
    fn fine_stripes_keep_constant_chromaticity() {
        // One uniformly colored material under alternating light and shade.
        // Constant channel differences give the dark slats a stronger tint than
        // the bright ones, even when the input has no false color at all.
        let (w, h) = (192, 192);
        let image: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                let l = 0.1 + 0.07 * (std::f32::consts::TAU * (i % w) as f32 / 3.03).sin();
                [1.08 * l, l, 0.92 * l]
            })
            .collect();
        let mut out = image;
        stripes::suppress(&mut out, w, h);
        let mut error = 0f32;
        for y in 40..h - 40 {
            for x in 40..w - 40 {
                let p = out[y * w + x];
                error = error.max((p[0] / p[1] - 1.08).abs());
                error = error.max((p[2] / p[1] - 0.92).abs());
            }
        }
        assert!(error < 0.001, "chromaticity error: {error}");
    }
    #[test]
    fn saturated_fine_stripes_keep_their_brightness_on_xtrans() {
        // Saturated red stripes about three pixels apart: their color's mean,
        // put on a dark stripe, would need a negative channel, and clipping it
        // added light (5% on average).
        let pattern = xtrans_pattern();
        let (w, h) = (192, 288);
        let truth = area_sampled(|x, _| {
            let a = 0.11 + 0.10 * (std::f32::consts::TAU * x / 3.03).sin();
            [2. * a, 0.3 * a, 0.1 * a]
        });
        let data = mosaic(&pattern, w, h, &truth);
        let cfa = Cfa {
            data: &data,
            width: w,
            height: h,
            pattern: &pattern,
            white: [1.; 3],
        };
        let out = demosaic(&cfa);
        let luminance = |p: [f32; 3]| (p[0] + 2. * p[1] + p[2]) / 4.;
        let (mut got, mut want) = (0f32, 0f32);
        for y in 40..h - 40 {
            for x in 40..w - 40 {
                got += luminance(out[y * w + x]);
                want += luminance(truth(x, y));
            }
        }
        assert!((got / want - 1.).abs() < 0.01, "brightness {}", got / want);
    }
    #[test]
    fn a_fine_mesh_stays_neutral_on_xtrans() {
        // Slats about 3 pixels apart crossed by rods about 4 pixels apart, like the
        // mesh on X100F DSCF8231's tower, area-sampled as a lens would. With an
        // isotropic candidate its smooth but wrong color won the blend: green and
        // magenta bands six pixels or more across.
        let pattern = xtrans_pattern();
        let (w, h) = (192, 192);
        let scene = area_sampled(|x, y| {
            if (x / 4.1).fract() < 0.3 {
                [0.04; 3]
            } else if ((y + 0.01 * x) / 3.05).fract() < 0.5 {
                [0.12; 3]
            } else {
                [0.05; 3]
            }
        });
        let data = mosaic(&pattern, w, h, &scene);
        let cfa = Cfa {
            data: &data,
            width: w,
            height: h,
            pattern: &pattern,
            white: [1.; 3],
        };
        let mean = colour_bands(&demosaic(&cfa), (w, h), &scene);
        // Measured band error 0.002175. An isotropic candidate can win on
        // smooth false color instead of keeping the neutral mesh neutral.
        assert!(mean < 0.0023, "color bands: mean {mean}");
    }
    #[test]
    fn extreme_samples_do_not_make_non_finite_pixels() {
        let pattern = xtrans_pattern();
        let (w, h) = (32, 40);
        let data = mosaic(&pattern, w, h, |x, y| {
            let v = if (x * 7 + y * 13) % 5 == 0 {
                65535.
            } else {
                0.
            };
            [v; 3]
        });
        let cfa = Cfa {
            data: &data,
            width: w,
            height: h,
            pattern: &pattern,
            white: [1.; 3],
        };
        assert!(demosaic(&cfa).iter().flatten().all(|v| v.is_finite()));
    }
    #[test]
    fn half_size_keeps_colour_and_rounds_odd_sides_up() {
        // X-Trans demosaics exactly away from tiny images' borders only.
        for (pattern, sizes) in [
            (bayer_pattern(), vec![(24, 18), (25, 19), (3, 2)]),
            (xtrans_pattern(), vec![(24, 18), (25, 19)]),
        ] {
            for (w, h) in sizes {
                let data = mosaic(&pattern, w, h, |_, _| [0.4, 0.3, 0.2]);
                let cfa = Cfa {
                    data: &data,
                    width: w,
                    height: h,
                    pattern: &pattern,
                    white: [1.; 3],
                };
                let (hw, hh, pixels) = half(&cfa);
                assert_eq!(
                    (hw, hh, pixels.len()),
                    (w.div_ceil(2), h.div_ceil(2), hw * hh)
                );
                for p in pixels {
                    for (got, want) in p.iter().zip([0.4, 0.3, 0.2]) {
                        assert!((got - want).abs() < 1e-5, "{w}x{h}: {p:?}");
                    }
                }
            }
        }
    }
    /// Both Bayer and X-Trans demosaics keep zero-mean negative sensor noise
    /// unbiased across white-balanced channels (no R/B upward bias before the
    /// camera matrix).
    #[test]
    fn noisy_dark_patch_stays_unbiased() {
        for (name, pattern) in [("bayer", bayer_pattern()), ("xtrans", xtrans_pattern())] {
            let (w, h) = (128, 128);
            let mut seed = 0x2545_f491_4f6c_dd1du64;
            let mut uniform = move || {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                ((seed >> 40) as f32 + 0.5) / (1u64 << 24) as f32
            };
            let gain = [1.6, 1., 3.0];
            let data: Vec<f32> = (0..w * h)
                .map(|i| {
                    let c = pattern[((i / w) % PATTERN) * PATTERN + (i % w) % PATTERN] as usize;
                    let n =
                        (-2. * uniform().ln()).sqrt() * (std::f32::consts::TAU * uniform()).cos();
                    0.002 + n * 0.008 * gain[c]
                })
                .collect();
            let cfa = Cfa {
                data: &data,
                width: w,
                height: h,
                pattern: &pattern,
                white: gain,
            };
            let out = demosaic(&cfa);
            let mut sum = [0f64; 3];
            let mut n = 0usize;
            let mut raw_sum = [0f64; 3];
            let mut raw_n = [0usize; 3];
            for y in 16..h - 16 {
                for x in 16..w - 16 {
                    let i = y * w + x;
                    let c = pattern[(y % PATTERN) * PATTERN + x % PATTERN] as usize;
                    raw_sum[c] += f64::from(data[i]);
                    raw_n[c] += 1;
                    let p = out[i];
                    for ch in 0..3 {
                        sum[ch] += f64::from(p[ch]);
                    }
                    n += 1;
                }
            }
            let mean = sum.map(|v| v / n as f64);
            let raw_mean = std::array::from_fn::<_, 3, _>(|c| raw_sum[c] / raw_n[c] as f64);
            // Clipped per-channel noise raises R/B well above the input CFA mean
            // (by +0.002 to +0.006 here); unclipped stays within 0.0005 of it.
            for c in 0..3 {
                assert!(
                    (mean[c] - raw_mean[c]).abs() < 5e-4,
                    "{name}: channel {c} mean={mean:?} vs raw_mean={raw_mean:?}"
                );
            }

            // A sharp non-negative saturated edge beside black never undershoots below 0.
            let edge = mosaic(&pattern, 48, 48, |x, _| {
                if x < 24 { [0., 0.8, 0.] } else { [0.; 3] }
            });
            let cfa_edge = Cfa {
                data: &edge,
                width: 48,
                height: 48,
                pattern: &pattern,
                white: [1.; 3],
            };
            for p in demosaic(&cfa_edge) {
                assert!(
                    p.iter().all(|&v| v >= 0.),
                    "{name}: negative edge undershoot: {p:?}"
                );
            }
        }
    }
    #[test]
    fn half_size_bayer_is_the_block_it_covers() {
        // A ramp: each block's red is its top-left sample, its blue the
        // bottom-right, its green the mean of the other two.
        let pattern = bayer_pattern();
        let (w, h) = (6, 4);
        let data: Vec<f32> = (0..w * h).map(|i| i as f32).collect();
        let cfa = Cfa {
            data: &data,
            width: w,
            height: h,
            pattern: &pattern,
            white: [1.; 3],
        };
        let (_, _, pixels) = half(&cfa);
        assert_eq!(pixels[0], [0., (1. + 6.) / 2., 7.]);
        assert_eq!(pixels[4], [14., (15. + 20.) / 2., 21.]);
    }
    #[test]
    fn half_size_xtrans_clips_signed_noise_before_averaging() {
        let pattern = xtrans_pattern();
        let (w, h) = (36, 36);
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let data: Vec<f32> = (0..w * h)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let u = ((seed >> 40) as f32 + 0.5) / (1u64 << 24) as f32;
                0.002 + (u - 0.5) * 0.04
            })
            .collect();
        let cfa = Cfa {
            data: &data,
            width: w,
            height: h,
            pattern: &pattern,
            white: [1.; 3],
        };
        let full = demosaic(&cfa);
        assert!(full.iter().flatten().any(|&v| v < 0.));
        let (hw, hh, reduced) = half(&cfa);
        assert_eq!((hw, hh), (w / 2, h / 2));
        for y in 0..hh {
            for x in 0..hw {
                let mut expected = [0f32; 3];
                for dy in 0..2 {
                    for dx in 0..2 {
                        let p = rawmakase_engine::develop::color_noise::clip_at_black(
                            full[(2 * y + dy) * w + (2 * x + dx)],
                        );
                        for c in 0..3 {
                            expected[c] += p[c] * 0.25;
                        }
                    }
                }
                assert_eq!(reduced[y * hw + x], expected, "block ({x}, {y})");
            }
        }
    }

    #[test]
    fn wasm_xtrans_third_preserves_flat_color_handles_odd_sizes_and_rejects_invalid_cfa() {
        let pattern = xtrans_pattern();
        let (w, h) = (19usize, 14usize); // non-multiples of 3
        let target = [0.62f32, 0.41, 0.23];
        let mut data = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                let c = pattern[(y % PATTERN) * PATTERN + (x % PATTERN)] as usize;
                data[y * w + x] = target[c];
            }
        }
        let cfa = Cfa {
            data: &data,
            width: w,
            height: h,
            pattern: &pattern,
            white: [1.; 3],
        };
        let (tw, th, pixels) = xtrans_third(&cfa).expect("valid X-Trans should succeed");
        assert_eq!((tw, th), (w.div_ceil(3), h.div_ceil(3)));
        assert_eq!(pixels.len(), tw * th);
        for px in &pixels {
            for c in 0..3 {
                assert!((px[c] - target[c]).abs() < 1e-6, "got {px:?}");
            }
        }

        // An all-green pattern lacks R and B and must return None.
        let bad_pattern = [1u8; PATTERN * PATTERN];
        let bad_cfa = Cfa {
            data: &data,
            width: w,
            height: h,
            pattern: &bad_pattern,
            white: [1.; 3],
        };
        assert!(xtrans_third(&bad_cfa).is_none());
    }
}
