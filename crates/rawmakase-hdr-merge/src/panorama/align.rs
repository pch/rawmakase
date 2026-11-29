//! Match locally distinctive patches on cylindrical proxies, then fit the
//! rotation to their corresponding rays.
use super::{Projection, Proxy, Rotation, Vec3, cross, dot, unit};
use rawmakase_cancel::{Cancel, Cancelled};

const PATCH: usize = 49;
const BORDER: usize = 15;
const CELL: usize = 12;
const CANCELLED: &str = "Panorama alignment cancelled";

pub(super) struct Feature {
    ray: Vec3,
    descriptor: [f32; PATCH],
}

pub(super) fn features(image: &Proxy<'_>, cancel: Cancel<'_>) -> Result<Vec<Feature>, Cancelled> {
    let [w, h] = image.camera.size;
    if w <= 2 * BORDER || h <= 2 * BORDER {
        return Ok(Vec::new());
    }
    let [cx, cy] = image.camera.centre();
    let f = image.camera.focal;
    let ray = |x: f32, y: f32| Projection::Cylindrical.direction([(x - cx) / f, (y - cy) / f]);

    let mut light = vec![f32::NAN; w * h];
    for (y, row) in light.chunks_exact_mut(w).enumerate() {
        cancel.check(CANCELLED)?;
        for (x, value) in row.iter_mut().enumerate() {
            if let Some([x, y]) = image.camera.pixel(ray(x as f32, y as f32)) {
                let (xi, yi) = (x.floor() as usize, y.floor() as usize);
                if x >= 0. && y >= 0. && xi < w - 1 && yi < h - 1 {
                    let i = yi * w + xi;
                    let (dx, dy) = (x.fract(), y.fract());
                    let mix = |a, b, t| a + (b - a) * t;
                    *value = mix(
                        mix(image.light[i], image.light[i + 1], dx),
                        mix(image.light[i + w], image.light[i + w + 1], dx),
                        dy,
                    );
                }
            }
        }
    }

    let mut scores = vec![0.; w * h];
    for y in BORDER..h - BORDER {
        cancel.check(CANCELLED)?;
        for x in BORDER..w - BORDER {
            let (mut xx, mut yy, mut xy) = (0., 0., 0.);
            for j in y - 2..=y + 2 {
                for i in j * w + x - 2..=j * w + x + 2 {
                    let dx = light[i + 1] - light[i - 1];
                    let dy = light[i + w] - light[i - w];
                    xx += dx * dx;
                    yy += dy * dy;
                    xy += dx * dy;
                }
            }
            // Smaller eigenvalue of the gradient matrix: an edge alone scores zero.
            scores[y * w + x] = (xx + yy - (xx - yy).hypot(2. * xy)) * 0.5;
        }
    }

    let cols = w.div_ceil(CELL);
    let mut best = vec![(0., 0); cols * h.div_ceil(CELL)];
    for y in BORDER..h - BORDER {
        for x in BORDER..w - BORDER {
            let i = y * w + x;
            let s = scores[i];
            let slot = &mut best[y / CELL * cols + x / CELL];
            if s.is_finite() && s > slot.0 {
                *slot = (s, i);
            }
        }
    }
    Ok(best
        .into_iter()
        .filter(|&(s, _)| s > 0.)
        .filter_map(|(s, i)| {
            let refine = |lo: usize, hi: usize| {
                let (lo, hi) = (scores[lo], scores[hi]);
                let curvature = 2. * s - lo - hi;
                if curvature > 0. {
                    (0.5 * (hi - lo) / curvature).clamp(-0.5, 0.5)
                } else {
                    0.
                }
            };
            let (x, y) = (i % w, i / w);
            let mut descriptor =
                std::array::from_fn(|k| light[(y + 4 * (k / 7) - 12) * w + x + 4 * (k % 7) - 12]);
            let mean = descriptor.iter().sum::<f32>() / PATCH as f32;
            let norm = descriptor
                .iter()
                .map(|v| (v - mean).powi(2))
                .sum::<f32>()
                .sqrt();
            (norm.is_finite() && norm > f32::EPSILON).then(|| {
                for v in &mut descriptor {
                    *v = (*v - mean) / norm;
                }
                Feature {
                    ray: unit(ray(
                        x as f32 + refine(i - 1, i + 1),
                        y as f32 + refine(i - w, i + w),
                    )),
                    descriptor,
                }
            })
        })
        .collect())
}

pub(super) fn matches(
    left: &[Feature],
    right: &[Feature],
    cancel: Cancel<'_>,
) -> Result<Vec<(Vec3, Vec3)>, Cancelled> {
    let mut reverse = vec![(f32::INFINITY, usize::MAX); right.len()];
    let mut forward = Vec::new();
    for (i, a) in left.iter().enumerate() {
        cancel.check(CANCELLED)?;
        let (mut best, mut second, mut index) = (f32::INFINITY, f32::INFINITY, 0);
        for (j, b) in right.iter().enumerate() {
            let d: f32 = a
                .descriptor
                .iter()
                .zip(b.descriptor)
                .map(|(a, b)| (a - b).powi(2))
                .sum();
            if d < reverse[j].0 {
                reverse[j] = (d, i);
            }
            if d < best {
                (best, second, index) = (d, best, j);
            } else if d < second {
                second = d;
            }
        }
        if best < 0.65 && best < 0.75 * second {
            forward.push((best, i, index));
        }
    }
    forward.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    Ok(forward
        .into_iter()
        .filter(|&(_, i, j)| reverse[j].1 == i)
        .map(|(_, i, j)| (left[i].ray, right[j].ray))
        .collect())
}

pub(super) fn fit(
    matches: &[(Vec3, Vec3)],
    focal: f32,
    cancel: Cancel<'_>,
) -> Result<Option<Rotation>, Cancelled> {
    const MIN_INLIERS: usize = 8;
    // A ray error of about a pixel and a half.
    let threshold = (1.5 / focal).powi(2);
    let error = |r: Rotation, (left, right): (Vec3, Vec3)| {
        let p = r.apply(right);
        (p[0] - left[0]).powi(2) + (p[1] - left[1]).powi(2) + (p[2] - left[2]).powi(2)
    };
    let score = |r| {
        matches.iter().fold((0, 0.), |(n, sum), &m| {
            let e = error(r, m);
            (n + usize::from(e < threshold), sum + e.min(threshold))
        })
    };
    let candidates = &matches[..matches.len().min(64)];
    let mut supported = Vec::new();
    let (mut best, mut count, mut cost) = (Rotation::IDENTITY, 0, f32::INFINITY);
    for (i, &(a, b)) in candidates.iter().enumerate() {
        cancel.check(CANCELLED)?;
        for &(c, d) in &candidates[i + 1..] {
            let (ac, bd) = (cross(a, c), cross(b, d));
            if dot(ac, ac).min(dot(bd, bd)) < 0.01 {
                continue;
            }
            let (ac, bd) = (unit(ac), unit(bd));
            let r = Rotation([a, ac, cross(a, ac)])
                .transpose()
                .compose(Rotation([b, bd, cross(b, bd)]));
            let (n, e) = score(r);
            if n >= MIN_INLIERS {
                supported.push((r, n));
            }
            if (n > count) || (n == count && e < cost) {
                (best, count, cost) = (r, n, e);
            }
        }
    }
    if count < MIN_INLIERS || count < matches.len().div_ceil(8) {
        return Ok(None);
    }
    // Refine the rotation using the inliers. The normal equations solve
    // delta × predicted_ray = observed_ray − predicted_ray.
    for _ in 0..4 {
        let mut normal = [[0.; 4]; 3];
        for &m @ (a, b) in matches {
            if error(best, m) >= threshold {
                continue;
            }
            let p = best.apply(b);
            let rhs = cross(p, a);
            for i in 0..3 {
                for j in 0..3 {
                    normal[i][j] += f32::from(i == j) - p[i] * p[j];
                }
                normal[i][3] += rhs[i];
            }
        }
        let Some([x, y, z]) = solve(normal) else {
            break;
        };
        let update = Rotation([[1., -z, y], [z, 1., -x], [-y, x, 1.]]).compose(best);
        let x = unit(update.0[0]);
        let z = unit(cross(x, update.0[1]));
        let refined = Rotation([x, cross(z, x), z]);
        let (n, e) = score(refined);
        if n < count || e >= cost {
            break;
        }
        (best, count, cost) = (refined, n, e);
    }
    // Repeating scenery can support an incompatible rotation with different
    // matches. A perturbation supported by the same features is not a rival.
    let outliers: Vec<_> = matches
        .iter()
        .copied()
        .filter(|&m| error(best, m) >= threshold)
        .collect();
    let different = (8. / focal).powi(2);
    for (r, n) in supported {
        cancel.check(CANCELLED)?;
        if n * 5 >= count * 4
            && best
                .0
                .iter()
                .flatten()
                .zip(r.0.iter().flatten())
                .map(|(a, b)| (a - b).powi(2))
                .sum::<f32>()
                > different
            && outliers
                .iter()
                .copied()
                .filter(|&m| error(r, m) < threshold)
                .count()
                >= (count * 3).div_ceil(4).max(MIN_INLIERS)
        {
            return Ok(None);
        }
    }
    Ok(Some(best))
}

fn solve(mut a: [[f32; 4]; 3]) -> Option<Vec3> {
    for i in 0..3 {
        let pivot = (i..3).max_by(|&j, &k| a[j][i].abs().total_cmp(&a[k][i].abs()))?;
        a.swap(i, pivot);
        let d = a[i][i];
        if d.abs() < 1e-5 {
            return None;
        }
        a[i] = a[i].map(|v| v / d);
        for j in 0..3 {
            if i != j {
                let factor = a[j][i];
                for k in i..4 {
                    a[j][k] -= factor * a[i][k];
                }
            }
        }
    }
    Some(a.map(|row| row[3]))
}
