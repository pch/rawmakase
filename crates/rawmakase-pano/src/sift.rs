//! Scale-invariant features, as Lowe describes them ("Distinctive Image
//! Features from Scale-Invariant Keypoints", IJCV 2004; the patent on the
//! method, US 6,711,293, expired in March 2020): extrema of the difference of
//! Gaussians across scale, refined to a fraction of a pixel and a scale,
//! given the dominant direction of their gradients and described by
//! histograms of gradient directions around them. Written from the paper.
//!
//! The image is found on as given: no doubling of the first octave, as the
//! proxies are already reduced from the full frame.

use rayon::prelude::*;

/// Scales sampled per octave.
const SCALES: usize = 3;
/// The blur of each octave's first image.
const SIGMA: f32 = 1.6;
/// The blur the input image is taken to have already.
const INPUT_SIGMA: f32 = 0.5;
/// An extremum's least contrast, in the normalised image's units, over the
/// [`SCALES`]: lower than the paper's 0.04, as the quota below keeps the count
/// down and dim night scenes need the weaker features.
const CONTRAST: f32 = 0.02;
/// The largest ratio of principal curvatures a feature may have: more, and it
/// lies on an edge, where it can't be placed along the edge.
const EDGE_RATIO: f32 = 10.;
/// Pixels left out at every octave's borders.
const BORDER: usize = 5;
/// The descriptor's spatial cells per side and its direction bins.
const CELLS: usize = 4;
const BINS: usize = 8;
/// The length of a descriptor.
pub(crate) const LENGTH: usize = CELLS * CELLS * BINS;
/// The grid the strongest features are kept per cell of, so that one bright
/// area doesn't take them all.
const GRID: usize = 8;

/// A feature: where it is (pixel centres at whole numbers), its scale (the
/// blur, in pixels) and its direction (radians, image axes).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Keypoint {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) sigma: f32,
    pub(crate) angle: f32,
    pub(crate) response: f32,
}

/// The features of an image and their descriptors, in the same order.
#[derive(Clone, Debug, Default)]
pub(crate) struct Features {
    pub(crate) points: Vec<Keypoint>,
    pub(crate) descriptors: Vec<[u8; LENGTH]>,
}

/// A grey image, row by row.
#[derive(Clone)]
struct Plane {
    w: usize,
    h: usize,
    v: Vec<f32>,
}

impl Plane {
    fn at(&self, x: usize, y: usize) -> f32 {
        self.v[y * self.w + x]
    }
}

/// An extremum found in an octave, before its direction.
struct Candidate {
    octave: usize,
    /// The scale within the octave, fractional.
    layer: f32,
    /// Its position in the octave's pixels.
    x: f32,
    y: f32,
    response: f32,
}

/// The features of the `w` × `h` image `image`: at most `max`, the strongest
/// of each cell of a [`GRID`] × [`GRID`] grid.
pub(crate) fn detect(image: &[f32], w: usize, h: usize, max: usize) -> Features {
    let normalised = normalise(image);
    let base = Plane {
        w,
        h,
        v: normalised,
    };
    let base = blur(&base, (SIGMA * SIGMA - INPUT_SIGMA * INPUT_SIGMA).sqrt());
    let octaves = ((w.min(h) as f32).log2() as usize).saturating_sub(4).max(1);
    let mut pyramid: Vec<Vec<Plane>> = Vec::with_capacity(octaves);
    let mut first = base;
    for _ in 0..octaves {
        let gaussians = octave(first.clone());
        first = half(&gaussians[SCALES]);
        pyramid.push(gaussians);
        if first.w < 2 * BORDER + 4 || first.h < 2 * BORDER + 4 {
            break;
        }
    }
    let dogs: Vec<Vec<Plane>> = pyramid
        .iter()
        .map(|g| {
            g.windows(2)
                .map(|p| Plane {
                    w: p[0].w,
                    h: p[0].h,
                    v: p[1].v.iter().zip(&p[0].v).map(|(b, a)| b - a).collect(),
                })
                .collect()
        })
        .collect();
    let mut candidates: Vec<Candidate> = dogs
        .par_iter()
        .enumerate()
        .flat_map_iter(|(o, d)| extrema(o, d))
        .collect();
    candidates = quota(candidates, w, h, max);
    let found: Vec<(Keypoint, [u8; LENGTH])> = candidates
        .par_iter()
        .flat_map_iter(|c| {
            let g = &pyramid[c.octave][(c.layer.round() as usize).min(SCALES + 2)];
            let sigma = SIGMA * 2f32.powf(c.layer / SCALES as f32);
            let factor = (1usize << c.octave) as f32;
            directions(g, c.x, c.y, sigma)
                .into_iter()
                .filter_map(move |angle| {
                    let d = describe(g, c.x, c.y, sigma, angle)?;
                    Some((
                        Keypoint {
                            x: c.x * factor,
                            y: c.y * factor,
                            sigma: sigma * factor,
                            angle,
                            response: c.response,
                        },
                        d,
                    ))
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let (points, descriptors) = found.into_iter().unzip();
    Features {
        points,
        descriptors,
    }
}

/// `image` mapped to 0–1 between its 0.1st and 99.9th percentiles, so the
/// contrast threshold means the same whatever the exposure.
fn normalise(image: &[f32]) -> Vec<f32> {
    let step = (image.len() / 100_000).max(1);
    let mut sample: Vec<f32> = image.iter().step_by(step).copied().collect();
    sample.sort_by(f32::total_cmp);
    if sample.is_empty() {
        return Vec::new();
    }
    let lo = sample[sample.len() / 1000];
    let hi = sample[sample.len() - 1 - sample.len() / 1000];
    let span = (hi - lo).max(1e-6);
    image
        .iter()
        .map(|v| ((v - lo) / span).clamp(0., 1.))
        .collect()
}

/// An octave's Gaussian images: `first`, at [`SIGMA`], and each next one
/// blurred by another factor of 2^(1/[`SCALES`]), [`SCALES`] + 3 in all.
fn octave(first: Plane) -> Vec<Plane> {
    let k = 2f32.powf(1. / SCALES as f32);
    let mut images = vec![first];
    for i in 1..SCALES + 3 {
        let previous = SIGMA * k.powi(i as i32 - 1);
        let next = previous * k;
        let extra = (next * next - previous * previous).sqrt();
        let image = blur(&images[i - 1], extra);
        images.push(image);
    }
    images
}

/// Every second pixel of every second row.
fn half(p: &Plane) -> Plane {
    let (w, h) = (p.w / 2, p.h / 2);
    let mut v = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            v.push(p.at(2 * x, 2 * y));
        }
    }
    Plane { w, h, v }
}

/// `p` blurred by a Gaussian of `sigma` pixels, its edges extended.
fn blur(p: &Plane, sigma: f32) -> Plane {
    let radius = (3. * sigma).ceil() as isize;
    let kernel: Vec<f32> = (-radius..=radius)
        .map(|i| (-(i * i) as f32 / (2. * sigma * sigma)).exp())
        .collect();
    let total: f32 = kernel.iter().sum();
    let kernel: Vec<f32> = kernel.iter().map(|k| k / total).collect();
    let (w, h) = (p.w, p.h);
    let mut rows = vec![0f32; w * h];
    rows.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
        let row = &p.v[y * w..][..w];
        for (x, o) in out.iter_mut().enumerate() {
            let mut s = 0.;
            for (k, kv) in kernel.iter().enumerate() {
                let xx = (x as isize + k as isize - radius).clamp(0, w as isize - 1) as usize;
                s += kv * row[xx];
            }
            *o = s;
        }
    });
    let mut v = vec![0f32; w * h];
    v.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
        for (k, kv) in kernel.iter().enumerate() {
            let yy = (y as isize + k as isize - radius).clamp(0, h as isize - 1) as usize;
            let row = &rows[yy * w..][..w];
            for (o, r) in out.iter_mut().zip(row) {
                *o += kv * r;
            }
        }
    });
    Plane { w, h, v }
}

/// The refined extrema of an octave's differences of Gaussians `d`.
fn extrema(octave: usize, d: &[Plane]) -> Vec<Candidate> {
    let (w, h) = (d[0].w, d[0].h);
    let mut found = Vec::new();
    if w <= 2 * BORDER || h <= 2 * BORDER {
        return found;
    }
    let threshold = 0.5 * CONTRAST / SCALES as f32;
    for s in 1..=SCALES {
        for y in BORDER..h - BORDER {
            for x in BORDER..w - BORDER {
                let v = d[s].at(x, y);
                if v.abs() <= threshold {
                    continue;
                }
                let mut is_max = true;
                let mut is_min = true;
                'neighbours: for plane in &d[s - 1..=s + 1] {
                    for yy in y - 1..=y + 1 {
                        for xx in x - 1..=x + 1 {
                            let n = plane.at(xx, yy);
                            if std::ptr::eq(plane, &d[s]) && xx == x && yy == y {
                                continue;
                            }
                            is_max &= v > n;
                            is_min &= v < n;
                            if !is_max && !is_min {
                                break 'neighbours;
                            }
                        }
                    }
                }
                if (is_max || is_min)
                    && let Some(c) = refine(octave, d, x, y, s)
                {
                    found.push(c);
                }
            }
        }
    }
    found
}

/// An extremum at `(x, y)` in layer `s`, moved to where a quadratic through
/// its neighbours peaks (at most five steps), if it is contrasted enough and
/// not on an edge.
fn refine(octave: usize, d: &[Plane], x: usize, y: usize, s: usize) -> Option<Candidate> {
    let (w, h) = (d[0].w, d[0].h);
    let (mut x, mut y, mut s) = (x, y, s);
    for _ in 0..5 {
        let at = |ds: isize, dx: isize, dy: isize| {
            d[(s as isize + ds) as usize].at((x as isize + dx) as usize, (y as isize + dy) as usize)
        };
        let v = at(0, 0, 0);
        let g = [
            (at(0, 1, 0) - at(0, -1, 0)) / 2.,
            (at(0, 0, 1) - at(0, 0, -1)) / 2.,
            (at(1, 0, 0) - at(-1, 0, 0)) / 2.,
        ];
        let dxx = at(0, 1, 0) + at(0, -1, 0) - 2. * v;
        let dyy = at(0, 0, 1) + at(0, 0, -1) - 2. * v;
        let dss = at(1, 0, 0) + at(-1, 0, 0) - 2. * v;
        let dxy = (at(0, 1, 1) - at(0, -1, 1) - at(0, 1, -1) + at(0, -1, -1)) / 4.;
        let dxs = (at(1, 1, 0) - at(1, -1, 0) - at(-1, 1, 0) + at(-1, -1, 0)) / 4.;
        let dys = (at(1, 0, 1) - at(1, 0, -1) - at(-1, 0, 1) + at(-1, 0, -1)) / 4.;
        let hess = [
            [f64::from(dxx), f64::from(dxy), f64::from(dxs)],
            [f64::from(dxy), f64::from(dyy), f64::from(dys)],
            [f64::from(dxs), f64::from(dys), f64::from(dss)],
        ];
        let inv = crate::linalg::invert(&hess)?;
        let step = crate::linalg::apply(&inv, g.map(f64::from)).map(|v| -v as f32);
        if step.iter().all(|v| v.abs() < 0.5) {
            let contrast = v + 0.5 * (g[0] * step[0] + g[1] * step[1] + g[2] * step[2]);
            if contrast.abs() < CONTRAST / SCALES as f32 {
                return None;
            }
            let trace = dxx + dyy;
            let det = dxx * dyy - dxy * dxy;
            if det <= 0. || trace * trace * EDGE_RATIO >= (EDGE_RATIO + 1.).powi(2) * det {
                return None;
            }
            return Some(Candidate {
                octave,
                layer: s as f32 + step[2],
                x: x as f32 + step[0],
                y: y as f32 + step[1],
                response: contrast.abs(),
            });
        }
        let nx = x as isize + step[0].round() as isize;
        let ny = y as isize + step[1].round() as isize;
        let ns = s as isize + step[2].round() as isize;
        if nx < BORDER as isize
            || ny < BORDER as isize
            || nx >= (w - BORDER) as isize
            || ny >= (h - BORDER) as isize
            || ns < 1
            || ns > SCALES as isize
        {
            return None;
        }
        (x, y, s) = (nx as usize, ny as usize, ns as usize);
    }
    None
}

/// The strongest candidates of each cell of a [`GRID`] × [`GRID`] grid over the
/// `w` × `h` image: an even share of `max` each.
fn quota(mut candidates: Vec<Candidate>, w: usize, h: usize, max: usize) -> Vec<Candidate> {
    candidates.sort_by(|a, b| b.response.total_cmp(&a.response));
    let per_cell = max.div_ceil(GRID * GRID).max(1);
    let mut counts = vec![0usize; GRID * GRID];
    candidates
        .into_iter()
        .filter(|c| {
            let factor = (1usize << c.octave) as f32;
            let cx = ((c.x * factor / w as f32) * GRID as f32) as usize;
            let cy = ((c.y * factor / h as f32) * GRID as f32) as usize;
            let cell = cy.min(GRID - 1) * GRID + cx.min(GRID - 1);
            counts[cell] += 1;
            counts[cell] <= per_cell
        })
        .collect()
}

/// The gradient's size and direction at a pixel.
fn gradient(g: &Plane, x: usize, y: usize) -> (f32, f32) {
    let dx = g.at(x + 1, y) - g.at(x - 1, y);
    let dy = g.at(x, y + 1) - g.at(x, y - 1);
    ((dx * dx + dy * dy).sqrt(), dy.atan2(dx))
}

/// The directions of a feature at `(x, y)` of blur `sigma` in its octave's
/// image `g`: the peaks of a 36-bin histogram of its gradients' directions
/// within 80% of the highest.
fn directions(g: &Plane, x: f32, y: f32, sigma: f32) -> Vec<f32> {
    const N: usize = 36;
    let weight_sigma = 1.5 * sigma;
    let radius = (3. * weight_sigma).round() as isize;
    let (cx, cy) = (x.round() as isize, y.round() as isize);
    let mut hist = [0f32; N];
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let (px, py) = (cx + dx, cy + dy);
            if px < 1 || py < 1 || px >= g.w as isize - 1 || py >= g.h as isize - 1 {
                continue;
            }
            let (mag, angle) = gradient(g, px as usize, py as usize);
            let weight = (-((dx * dx + dy * dy) as f32) / (2. * weight_sigma * weight_sigma)).exp();
            let bin =
                ((angle + std::f32::consts::PI) / std::f32::consts::TAU * N as f32) as usize % N;
            hist[bin] += weight * mag;
        }
    }
    for _ in 0..2 {
        let copy = hist;
        for i in 0..N {
            hist[i] = 0.25 * copy[(i + N - 1) % N] + 0.5 * copy[i] + 0.25 * copy[(i + 1) % N];
        }
    }
    let highest = hist.iter().copied().fold(0f32, f32::max);
    if highest <= 0. {
        return Vec::new();
    }
    (0..N)
        .filter_map(|i| {
            let (l, c, r) = (hist[(i + N - 1) % N], hist[i], hist[(i + 1) % N]);
            if c < 0.8 * highest || c <= l || c <= r {
                return None;
            }
            let offset = 0.5 * (l - r) / (l - 2. * c + r);
            let bin = i as f32 + 0.5 + offset;
            Some(bin / N as f32 * std::f32::consts::TAU - std::f32::consts::PI)
        })
        .collect()
}

/// The descriptor of a feature at `(x, y)` of blur `sigma` and direction
/// `angle` in its octave's image `g`: [`CELLS`] × [`CELLS`] histograms of
/// [`BINS`] gradient directions relative to `angle`, normalised, clamped at
/// 0.2 against lighting changes and normalised again, as bytes.
fn describe(g: &Plane, x: f32, y: f32, sigma: f32, angle: f32) -> Option<[u8; LENGTH]> {
    let cell = 3. * sigma;
    let radius = (cell * std::f32::consts::SQRT_2 * (CELLS as f32 + 1.) / 2.).round() as isize;
    let (sin, cos) = (-angle).sin_cos();
    let (cx, cy) = (x.round() as isize, y.round() as isize);
    let mut hist = [0f32; LENGTH];
    let half = CELLS as f32 / 2.;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let (px, py) = (cx + dx, cy + dy);
            if px < 1 || py < 1 || px >= g.w as isize - 1 || py >= g.h as isize - 1 {
                continue;
            }
            let (fx, fy) = (px as f32 - x, py as f32 - y);
            let rx = (cos * fx - sin * fy) / cell;
            let ry = (sin * fx + cos * fy) / cell;
            let (rbin, cbin) = (ry + half - 0.5, rx + half - 0.5);
            if rbin <= -1. || cbin <= -1. || rbin >= CELLS as f32 || cbin >= CELLS as f32 {
                continue;
            }
            let (mag, grad) = gradient(g, px as usize, py as usize);
            let weight = (-(rx * rx + ry * ry) / (2. * half * half)).exp() * mag;
            let mut obin = (grad - angle).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU
                * BINS as f32;
            if obin >= BINS as f32 {
                obin -= BINS as f32;
            }
            let (r0, c0, o0) = (rbin.floor(), cbin.floor(), obin.floor());
            let (dr, dc, d_o) = (rbin - r0, cbin - c0, obin - o0);
            for (ri, wr) in [(r0 as isize, 1. - dr), (r0 as isize + 1, dr)] {
                if ri < 0 || ri >= CELLS as isize {
                    continue;
                }
                for (ci, wc) in [(c0 as isize, 1. - dc), (c0 as isize + 1, dc)] {
                    if ci < 0 || ci >= CELLS as isize {
                        continue;
                    }
                    for (oi, wo) in [
                        (o0 as usize % BINS, 1. - d_o),
                        ((o0 as usize + 1) % BINS, d_o),
                    ] {
                        hist[(ri as usize * CELLS + ci as usize) * BINS + oi] +=
                            weight * wr * wc * wo;
                    }
                }
            }
        }
    }
    let norm = hist.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm <= 0. {
        return None;
    }
    for v in &mut hist {
        *v = (*v / norm).min(0.2);
    }
    let norm = hist.iter().map(|v| v * v).sum::<f32>().sqrt();
    Some(hist.map(|v| (v / norm * 512.).round().min(255.) as u8))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A test image: Gaussian blobs of many sizes on a grey ground, the
    /// pattern features are made for, rendered by `at` for a position.
    pub(crate) fn blobs(seed: u64, count: usize) -> Vec<(f64, f64, f64, f64)> {
        let mut rng = crate::random::Rng::new(seed);
        (0..count)
            .map(|_| {
                (
                    rng.uniform(),
                    rng.uniform(),
                    0.002 + 0.01 * rng.uniform(),
                    if rng.uniform() < 0.5 { -1. } else { 1. },
                )
            })
            .collect()
    }

    fn render(w: usize, h: usize, shift: (f32, f32), blobs: &[(f64, f64, f64, f64)]) -> Vec<f32> {
        let mut v = vec![0.5f32; w * h];
        for &(bx, by, r, sign) in blobs {
            let (bx, by, r) = (bx * 2. * w as f64, by * 2. * h as f64, r * 2. * w as f64);
            for y in 0..h {
                for x in 0..w {
                    let dx = x as f64 + f64::from(shift.0) - bx;
                    let dy = y as f64 + f64::from(shift.1) - by;
                    let d2 = (dx * dx + dy * dy) / (r * r);
                    if d2 < 16. {
                        v[y * w + x] += (0.4 * sign * (-d2 / 2.).exp()) as f32;
                    }
                }
            }
        }
        v
    }

    #[test]
    fn features_of_a_shifted_image_match_shifted() {
        let blobs = blobs(7, 400);
        let (w, h) = (320, 240);
        let a = detect(&render(w, h, (0., 0.), &blobs), w, h, 2000);
        let b = detect(&render(w, h, (12.5, 7.25), &blobs), w, h, 2000);
        assert!(a.points.len() > 50, "{}", a.points.len());
        let matches = crate::matching::matches(&a, &b);
        assert!(matches.len() > 30, "{}", matches.len());
        let good = matches
            .iter()
            .filter(|m| {
                let (p, q) = (a.points[m.0], b.points[m.1]);
                ((p.x - 12.5) - q.x).abs() < 0.6 && ((p.y - 7.25) - q.y).abs() < 0.6
            })
            .count();
        assert!(
            good * 10 >= matches.len() * 9,
            "{good} of {}",
            matches.len()
        );
    }
}
