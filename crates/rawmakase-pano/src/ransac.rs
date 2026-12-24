//! A pair's matches checked against one homography: RANSAC (Fischler &
//! Bolles 1981) over four-point fits by the normalised direct linear
//! transform (Hartley & Zisserman, "Multiple View Geometry", §4.4), refitted
//! to all inliers, and kept only when the inliers are many enough that the
//! frames truly overlap (Brown & Lowe 2007, §3.2: more than 8 + 0.3 × the
//! matches). Also the focal length a homography between two views from one
//! centre implies.
//!
//! Positions are in the full upright frame's pixels relative to its centre,
//! where the principal point is taken to be.

use crate::linalg::{M3, apply, invert, symmetric_eigen};
use crate::random::Rng;

/// RANSAC's iterations at most, and the confidence that stops it sooner.
const ITERATIONS: usize = 2000;
const CONFIDENCE: f64 = 0.999;

/// A verified pair: the homography from the first frame's positions to the
/// second's, and which matches it explains.
#[derive(Clone, Debug)]
pub(crate) struct Fit {
    pub(crate) h: M3,
    pub(crate) inliers: Vec<usize>,
}

/// The homography mapping `a[i]` to `b[i]` best, by least squares on the
/// algebraic error after normalising both sets; `None` for fewer than four
/// points or a degenerate set.
pub(crate) fn homography(a: &[[f64; 2]], b: &[[f64; 2]]) -> Option<M3> {
    if a.len() < 4 || a.len() != b.len() {
        return None;
    }
    let ta = normaliser(a)?;
    let tb = normaliser(b)?;
    let mut ata = [0f64; 81];
    for (p, q) in a.iter().zip(b) {
        let [x, y, _] = apply(&ta, [p[0], p[1], 1.]);
        let [u, v, _] = apply(&tb, [q[0], q[1], 1.]);
        let rows = [
            [-x, -y, -1., 0., 0., 0., u * x, u * y, u],
            [0., 0., 0., -x, -y, -1., v * x, v * y, v],
        ];
        for r in rows {
            for i in 0..9 {
                for j in 0..9 {
                    ata[i * 9 + j] += r[i] * r[j];
                }
            }
        }
    }
    let (_, vectors) = symmetric_eigen(&ata, 9);
    let h = &vectors[0];
    let hn = [[h[0], h[1], h[2]], [h[3], h[4], h[5]], [h[6], h[7], h[8]]];
    // Undo the normalisations: H = Tb⁻¹ Hn Ta.
    let m = crate::linalg::mul(&invert(&tb)?, &crate::linalg::mul(&hn, &ta));
    let s = m[2][2];
    if s.abs() < 1e-300 || !s.is_finite() {
        return None;
    }
    Some(m.map(|r| r.map(|v| v / s)))
}

/// The similarity moving `points`' centroid to the origin and their mean
/// distance from it to √2.
fn normaliser(points: &[[f64; 2]]) -> Option<M3> {
    let n = points.len() as f64;
    let cx = points.iter().map(|p| p[0]).sum::<f64>() / n;
    let cy = points.iter().map(|p| p[1]).sum::<f64>() / n;
    let mean = points
        .iter()
        .map(|p| ((p[0] - cx).powi(2) + (p[1] - cy).powi(2)).sqrt())
        .sum::<f64>()
        / n;
    if mean <= 1e-12 {
        return None;
    }
    let s = std::f64::consts::SQRT_2 / mean;
    Some([[s, 0., -s * cx], [0., s, -s * cy], [0., 0., 1.]])
}

/// Where `h` takes `p`, `None` behind the camera or at infinity.
pub(crate) fn map(h: &M3, p: [f64; 2]) -> Option<[f64; 2]> {
    let [x, y, w] = apply(h, [p[0], p[1], 1.]);
    (w > 1e-12).then_some([x / w, y / w])
}

fn error2(h: &M3, a: [f64; 2], b: [f64; 2]) -> f64 {
    map(h, a).map_or(f64::INFINITY, |m| {
        (m[0] - b[0]).powi(2) + (m[1] - b[1]).powi(2)
    })
}

/// The homography most of the matched positions `a[i]` ↔ `b[i]` agree with
/// within `threshold` pixels, refitted to them, if they are enough to show
/// that the frames overlap.
pub(crate) fn fit(a: &[[f64; 2]], b: &[[f64; 2]], threshold: f64, seed: u64) -> Option<Fit> {
    let n = a.len();
    if n < 8 {
        return None;
    }
    let t2 = threshold * threshold;
    let mut rng = Rng::new(seed);
    let mut best: Vec<usize> = Vec::new();
    let mut best_h = None;
    let mut needed = ITERATIONS;
    let mut i = 0;
    while i < needed.min(ITERATIONS) {
        i += 1;
        let mut sample = [0usize; 4];
        for k in 0..4 {
            loop {
                let s = rng.below(n);
                if !sample[..k].contains(&s) {
                    sample[k] = s;
                    break;
                }
            }
        }
        let sa: Vec<[f64; 2]> = sample.iter().map(|&s| a[s]).collect();
        let sb: Vec<[f64; 2]> = sample.iter().map(|&s| b[s]).collect();
        let Some(h) = homography(&sa, &sb) else {
            continue;
        };
        let inliers: Vec<usize> = (0..n).filter(|&k| error2(&h, a[k], b[k]) < t2).collect();
        if inliers.len() > best.len() {
            best = inliers;
            best_h = Some(h);
            let w = best.len() as f64 / n as f64;
            let p = 1. - w.powi(4);
            needed = if p <= 0. {
                0
            } else {
                ((1. - CONFIDENCE).ln() / p.ln()).ceil() as usize
            };
        }
    }
    if best.len() < 4 {
        return None;
    }
    // Refit to the inliers, then take the inliers of the refit, twice; a
    // refit that explains fewer keeps the sample's homography (it optimises
    // an algebraic error, not the count).
    let mut h = best_h;
    for _ in 0..2 {
        let fa: Vec<[f64; 2]> = best.iter().map(|&k| a[k]).collect();
        let fb: Vec<[f64; 2]> = best.iter().map(|&k| b[k]).collect();
        let Some(refit) = homography(&fa, &fb) else {
            break;
        };
        let inliers: Vec<usize> = (0..n)
            .filter(|&k| error2(&refit, a[k], b[k]) < t2)
            .collect();
        if inliers.len() < best.len() {
            break;
        }
        best = inliers;
        h = Some(refit);
    }
    let h = h?;
    (best.len() as f64 > 8. + 0.3 * n as f64).then_some(Fit { h, inliers: best })
}

/// The focal lengths, in pixels, that the homography `h` between two views
/// from one centre with the same focal length implies: for `h` ∝ K R K⁻¹
/// with K = diag(f, f, 1), the matrix diag(1/f, 1/f, 1) · h · diag(f, f, 1)
/// is a rotation, so its first two columns, and its first two rows, are
/// orthogonal and of equal length. Each of the four conditions gives f²
/// alone; those that are positive and well conditioned are returned.
pub(crate) fn focals(h: &M3) -> Vec<f64> {
    let [[h00, h01, h02], [h10, h11, h12], [h20, h21, _]] = *h;
    let candidates = [
        (-(h00 * h01 + h10 * h11), h20 * h21),
        (
            h01 * h01 + h11 * h11 - h00 * h00 - h10 * h10,
            h20 * h20 - h21 * h21,
        ),
        (-h02 * h12, h00 * h10 + h01 * h11),
        (
            h12 * h12 - h02 * h02,
            h00 * h00 + h01 * h01 - h10 * h10 - h11 * h11,
        ),
    ];
    candidates
        .iter()
        .filter(|(_, d)| d.abs() > 1e-14)
        .map(|(n, d)| n / d)
        .filter(|f2| *f2 > 0. && f2.is_finite())
        .map(f64::sqrt)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linalg::{mul, rotation};

    fn k(f: f64) -> M3 {
        [[f, 0., 0.], [0., f, 0.], [0., 0., 1.]]
    }

    fn rotation_homography(f: f64, w: [f64; 3]) -> M3 {
        mul(&k(f), &mul(&rotation(w), &invert(&k(f)).unwrap()))
    }

    #[test]
    fn the_direct_linear_transform_recovers_a_homography() {
        let h = rotation_homography(1200., [0.02, 0.3, 0.01]);
        let a: Vec<[f64; 2]> = (0..20)
            .map(|i| [(i % 5) as f64 * 150. - 300., (i / 5) as f64 * 120. - 200.])
            .collect();
        let b: Vec<[f64; 2]> = a.iter().map(|p| map(&h, *p).unwrap()).collect();
        let fitted = homography(&a, &b).unwrap();
        let scale = h[2][2];
        for i in 0..3 {
            for j in 0..3 {
                assert!((fitted[i][j] - h[i][j] / scale).abs() < 1e-6 * (1. + h[i][j].abs()));
            }
        }
    }

    #[test]
    fn ransac_keeps_the_inliers_and_drops_outliers() {
        let h = rotation_homography(900., [0.01, -0.25, 0.02]);
        let mut rng = Rng::new(3);
        let mut a = Vec::new();
        let mut b = Vec::new();
        for i in 0..200 {
            let p = [rng.uniform() * 800. - 400., rng.uniform() * 600. - 300.];
            let q = if i % 4 == 0 {
                [rng.uniform() * 800. - 400., rng.uniform() * 600. - 300.]
            } else {
                let m = map(&h, p).unwrap();
                [m[0] + rng.uniform() - 0.5, m[1] + rng.uniform() - 0.5]
            };
            a.push(p);
            b.push(q);
        }
        let fit = fit(&a, &b, 3., 1).unwrap();
        assert!(
            fit.inliers.len() >= 148 && fit.inliers.len() <= 152,
            "{}",
            fit.inliers.len()
        );
        assert!(fit.inliers.iter().all(|i| i % 4 != 0 || {
            let m = map(&h, a[*i]).unwrap();
            (m[0] - b[*i][0]).abs() < 3. && (m[1] - b[*i][1]).abs() < 3.
        }));
    }

    /// Matches of a pan through a barrel-distorting lens, with noise near
    /// the threshold, are kept: a refit that explains one inlier fewer than
    /// the best sample doesn't lose the pair.
    #[test]
    fn a_pair_near_the_threshold_is_kept() {
        let (f, radius, k0) = (3000., 4900., -0.08);
        let h = rotation_homography(f, [0., 0.4, 0.]);
        let distort = |p: [f64; 2]| {
            let r2 = (p[0] * p[0] + p[1] * p[1]) / (radius * radius);
            let s = 1. + k0 * r2;
            [p[0] * s, p[1] * s]
        };
        let mut rng = Rng::new(17);
        let mut lost = 0;
        for pair in 0..100 {
            let (mut a, mut b) = (Vec::new(), Vec::new());
            while a.len() < 300 {
                let p = [rng.uniform() * 7000. - 3500., rng.uniform() * 4600. - 2300.];
                let Some(q) = map(&h, p) else { continue };
                if q[0].abs() > 3500. || q[1].abs() > 2300. {
                    continue;
                }
                let noise = |rng: &mut Rng| {
                    // About normal, σ ≈ 3 pixels.
                    (0..6).map(|_| rng.uniform() - 0.5).sum::<f64>() * 3. * 2f64.sqrt()
                };
                let (pa, pb) = if a.len() % 10 < 3 {
                    (
                        p,
                        [rng.uniform() * 7000. - 3500., rng.uniform() * 4600. - 2300.],
                    )
                } else {
                    let (dp, dq) = (distort(p), distort(q));
                    (
                        [dp[0] + noise(&mut rng), dp[1] + noise(&mut rng)],
                        [dq[0] + noise(&mut rng), dq[1] + noise(&mut rng)],
                    )
                };
                a.push(pa);
                b.push(pb);
            }
            if fit(&a, &b, 9., pair).is_none() {
                lost += 1;
            }
        }
        assert_eq!(lost, 0, "{lost} of 100 pairs lost");
    }

    #[test]
    fn too_few_inliers_is_no_overlap() {
        let mut rng = Rng::new(5);
        let a: Vec<[f64; 2]> = (0..100)
            .map(|_| [rng.uniform() * 800., rng.uniform() * 600.])
            .collect();
        let b: Vec<[f64; 2]> = (0..100)
            .map(|_| [rng.uniform() * 800., rng.uniform() * 600.])
            .collect();
        assert!(fit(&a, &b, 3., 1).is_none());
    }

    #[test]
    fn focal_lengths_from_a_rotation_homography() {
        for w in [[0.05, 0.4, 0.02], [0.3, 0.05, -0.04], [0.2, 0.3, 0.1]] {
            let h = rotation_homography(2500., w);
            let f = focals(&h);
            assert!(!f.is_empty());
            for f in f {
                assert!((f - 2500.).abs() < 1e-3, "{f}");
            }
        }
    }
}
