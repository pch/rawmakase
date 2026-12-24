//! One rotation per camera position and the focal length, from every
//! verified pair at once (Brown & Lowe 2007, §4): the rotations start along a
//! maximum spanning tree of the pairs, weighted by their inliers, and are
//! then adjusted together with the focal length by Levenberg–Marquardt,
//! minimising how far each match's ray, turned from one camera into the
//! other, lands from where it was found there, with a Huber loss so a wrong
//! match can't pull the solution.
//!
//! A rotation `R` maps a direction in the panorama's world to the camera's
//! (x right, y down, z forward); a position `u` (pixels from the frame's
//! centre) sees the direction `Rᵀ (u / f, 1)`.

use crate::linalg::{M3, invert, log, mul, nearest_rotation, rotation, transpose};

/// A verified pair between two cameras: matched positions, `a`'s and `b`'s,
/// and the homography from `a` to `b` they agree with.
#[derive(Clone, Debug)]
pub(crate) struct Link {
    pub(crate) a: usize,
    pub(crate) b: usize,
    pub(crate) h: M3,
    pub(crate) matches: Vec<([f64; 2], [f64; 2])>,
}

/// The lens all cameras share: its focal length and a radial distortion,
/// `u_d = u (1 + k₀ ρ² + k₁ ρ⁴)` for a position `u` seen undistorted at `ρ`
/// times `radius` from the centre. The distortion stands in for a lens
/// profile the frames weren't corrected with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lens {
    pub(crate) focal: f64,
    pub(crate) k: [f64; 2],
    /// Half the frame's diagonal, in pixels: what ρ is measured in.
    pub(crate) radius: f64,
}

impl Lens {
    fn scale(&self, u: [f64; 2]) -> f64 {
        let r2 = (u[0] * u[0] + u[1] * u[1]) / (self.radius * self.radius);
        1. + self.k[0] * r2 + self.k[1] * r2 * r2
    }

    /// How far from the centre, in [`Self::radius`], the distortion still
    /// moves a point outwards as it moves out: past this its polynomial
    /// turns back (barrel distortion, k₀ < 0), and directions far outside
    /// the frame would land in it again. Infinite where it never turns.
    pub(crate) fn reach(&self) -> f64 {
        // d/dρ [ρ (1 + k₀ρ² + k₁ρ⁴)] = 1 + 3k₀t + 5k₁t² with t = ρ²: its
        // first positive root.
        // Called for every pixel a camera locates: no allocation.
        let (a, b) = (5. * self.k[1], 3. * self.k[0]);
        let roots = if a.abs() < 1e-12 {
            [if b < 0. { -1. / b } else { f64::NAN }, f64::NAN]
        } else {
            let disc = b * b - 4. * a;
            if disc < 0. {
                [f64::NAN; 2]
            } else {
                let q = disc.sqrt();
                [(-b - q) / (2. * a), (-b + q) / (2. * a)]
            }
        };
        roots
            .into_iter()
            .filter(|t| *t > 0.)
            .fold(f64::INFINITY, f64::min)
            .sqrt()
    }

    pub(crate) fn distort(&self, u: [f64; 2]) -> [f64; 2] {
        let s = self.scale(u);
        [u[0] * s, u[1] * s]
    }

    /// The undistorted position seen at `d`, by fixed-point iteration.
    fn undistort(&self, d: [f64; 2]) -> [f64; 2] {
        let mut u = d;
        for _ in 0..8 {
            let s = self.scale(u);
            if s.abs() < 1e-6 {
                break;
            }
            u = [d[0] / s, d[1] / s];
        }
        u
    }
}

/// What the adjustment found.
#[derive(Clone, Debug)]
pub(crate) struct Cameras {
    pub(crate) rotations: Vec<M3>,
    pub(crate) lens: Lens,
    /// The root-mean-square and the median distance, in pixels, between
    /// matches and where the solved cameras put them.
    pub(crate) rms: f64,
    pub(crate) median: f64,
}

fn k(f: f64) -> M3 {
    [[f, 0., 0.], [0., f, 0.], [0., 0., 1.]]
}

/// The camera rotations of `n` cameras linked by `links`, along the maximum
/// spanning tree by inlier count from the best-linked camera, which keeps the
/// identity. `None` when the links don't join every camera.
pub(crate) fn initial(n: usize, links: &[Link], focal: f64) -> Option<Vec<M3>> {
    let mut weight = vec![0usize; n];
    for l in links {
        weight[l.a] += l.matches.len();
        weight[l.b] += l.matches.len();
    }
    let root = (0..n).max_by_key(|&i| weight[i])?;
    let kk = k(focal);
    let kinv = invert(&kk)?;
    let mut rotations: Vec<Option<M3>> = vec![None; n];
    rotations[root] = Some(crate::linalg::IDENTITY);
    // Prim's algorithm: always add the heaviest link leaving the tree.
    loop {
        let next = links
            .iter()
            .filter(|l| rotations[l.a].is_some() != rotations[l.b].is_some())
            .max_by_key(|l| l.matches.len());
        let Some(l) = next else { break };
        // h ∝ K R_b R_aᵀ K⁻¹, so R_b R_aᵀ ∝ K⁻¹ h K.
        let mut relative = mul(&kinv, &mul(&l.h, &kk));
        if crate::linalg::determinant(&relative) < 0. {
            relative = relative.map(|r| r.map(|v| -v));
        }
        let relative = nearest_rotation(&relative)?;
        if let Some(ra) = rotations[l.a] {
            rotations[l.b] = Some(mul(&relative, &ra));
        } else if let Some(rb) = rotations[l.b] {
            rotations[l.a] = Some(mul(&transpose(&relative), &rb));
        }
    }
    rotations.into_iter().collect()
}

/// Where camera `b` sees the ray camera `a` sees at `u`.
fn project(ra: &M3, rb: &M3, f: f64, u: [f64; 2]) -> Option<[f64; 2]> {
    let ray = [u[0] / f, u[1] / f, 1.];
    let world = crate::linalg::apply(&transpose(ra), ray);
    let [x, y, z] = crate::linalg::apply(rb, world);
    (z > 1e-9).then_some([f * x / z, f * y / z])
}

/// The residual of one match where `b` observed it, or a large one where
/// the ray turns away.
fn residual(ra: &M3, rb: &M3, lens: &Lens, m: &([f64; 2], [f64; 2])) -> [f64; 2] {
    project(ra, rb, lens.focal, lens.undistort(m.0)).map_or([1e6, 1e6], |p| {
        let p = lens.distort(p);
        [p[0] - m.1[0], p[1] - m.1[1]]
    })
}

/// Huber's loss of a residual of length `r` with threshold `delta`, and the
/// weight that makes least squares minimise it (iteratively reweighted).
fn huber(r: f64, delta: f64) -> (f64, f64) {
    if r <= delta {
        (r * r, 1.)
    } else {
        (2. * delta * r - delta * delta, delta / r)
    }
}

fn cost(rotations: &[M3], lens: &Lens, links: &[Link], delta: f64) -> f64 {
    links
        .iter()
        .flat_map(|l| {
            l.matches.iter().map(move |m| {
                let r = residual(&rotations[l.a], &rotations[l.b], lens, m);
                huber((r[0] * r[0] + r[1] * r[1]).sqrt(), delta).0
            })
        })
        .sum()
}

/// The parameters besides the rotations: log(focal) and the two distortion
/// terms.
const LENS_PARAMETERS: usize = 3;

/// How far the focal length may stray from the EXIF's, as a fraction, and the
/// distortion terms from 0, before their prior weighs as much as a quarter of
/// the matches each missing by a pixel: the rotations of one row turning
/// about one axis hardly fix the focal length, and the distortion would make
/// up the difference.
const FOCAL_SIGMA: f64 = 0.03;
const DISTORTION_SIGMA: f64 = 0.05;

/// The priors' residuals (focal, k₀, k₁) and their derivatives against the
/// lens parameters, each to be weighed by a quarter of the match count.
fn priors(lens: &Lens, focal: Option<f64>) -> [(f64, usize, f64); 3] {
    let f = focal.map_or((0., 0.), |f0| {
        ((lens.focal / f0).ln() / FOCAL_SIGMA, 1. / FOCAL_SIGMA)
    });
    [
        (f.0, 0, f.1),
        (lens.k[0] / DISTORTION_SIGMA, 1, 1. / DISTORTION_SIGMA),
        (lens.k[1] / DISTORTION_SIGMA, 2, 1. / DISTORTION_SIGMA),
    ]
}

fn prior_cost(lens: &Lens, focal: Option<f64>, weight: f64) -> f64 {
    priors(lens, focal)
        .iter()
        .map(|(r, _, _)| weight * r * r)
        .sum()
}

/// `lens` moved by `d` (log focal, k₀, k₁).
fn moved(lens: &Lens, d: &[f64]) -> Lens {
    Lens {
        focal: lens.focal * d[0].exp(),
        k: [lens.k[0] + d[1], lens.k[1] + d[2]],
        radius: lens.radius,
    }
}

/// The rotations and lens adjusted to the links, `fixed` keeping its
/// rotation (the problem doesn't change if all turn together). `delta` is the
/// Huber threshold, in pixels.
pub(crate) fn adjust(
    mut rotations: Vec<M3>,
    mut lens: Lens,
    prior: Option<f64>,
    links: &[Link],
    fixed: usize,
    delta: f64,
) -> Cameras {
    let n = rotations.len();
    let weight = links.iter().map(|l| l.matches.len()).sum::<usize>() as f64 / 4.;
    // Parameters: a small rotation for every camera but `fixed`, then the
    // lens's.
    let index = |i: usize| -> Option<usize> {
        match i.cmp(&fixed) {
            std::cmp::Ordering::Less => Some(3 * i),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(3 * (i - 1)),
        }
    };
    let p = 3 * (n - 1) + LENS_PARAMETERS;
    let first_lens = p - LENS_PARAMETERS;
    let mut lambda = 1e-3;
    let mut current = cost(&rotations, &lens, links, delta) + prior_cost(&lens, prior, weight);
    let step = 1e-6;
    for _ in 0..100 {
        let mut jtj = vec![0f64; p * p];
        let mut jtr = vec![0f64; p];
        for l in links {
            let (ia, ib) = (index(l.a), index(l.b));
            for m in &l.matches {
                let r0 = residual(&rotations[l.a], &rotations[l.b], &lens, m);
                let (_, w) = huber((r0[0] * r0[0] + r0[1] * r0[1]).sqrt(), delta);
                // Numeric derivatives against the up to nine parameters this
                // match depends on.
                let mut columns: Vec<(usize, [f64; 2])> = Vec::with_capacity(9);
                for (camera, base) in [(l.a, ia), (l.b, ib)] {
                    let Some(base) = base else { continue };
                    for axis in 0..3 {
                        let mut w3 = [0.; 3];
                        w3[axis] = step;
                        let turned = mul(&rotation(w3), &rotations[camera]);
                        let (ra, rb) = if camera == l.a {
                            (turned, rotations[l.b])
                        } else {
                            (rotations[l.a], turned)
                        };
                        let r = residual(&ra, &rb, &lens, m);
                        columns.push((base + axis, [(r[0] - r0[0]) / step, (r[1] - r0[1]) / step]));
                    }
                }
                for k in 0..LENS_PARAMETERS {
                    let mut d = [0.; LENS_PARAMETERS];
                    d[k] = step;
                    let r = residual(&rotations[l.a], &rotations[l.b], &moved(&lens, &d), m);
                    columns.push((
                        first_lens + k,
                        [(r[0] - r0[0]) / step, (r[1] - r0[1]) / step],
                    ));
                }
                for &(i, ji) in &columns {
                    jtr[i] += w * (ji[0] * r0[0] + ji[1] * r0[1]);
                    for &(j, jj) in &columns {
                        jtj[i * p + j] += w * (ji[0] * jj[0] + ji[1] * jj[1]);
                    }
                }
            }
        }
        for (r, k, d) in priors(&lens, prior) {
            let i = first_lens + k;
            jtr[i] += weight * d * r;
            jtj[i * p + i] += weight * d * d;
        }
        let mut improved = false;
        for _ in 0..10 {
            let mut a = jtj.clone();
            for i in 0..p {
                a[i * p + i] += lambda * jtj[i * p + i].max(1e-9);
            }
            let rhs: Vec<f64> = jtr.iter().map(|v| -v).collect();
            let Some(delta_p) = crate::linalg::cholesky_solve(&a, &rhs, p) else {
                lambda *= 10.;
                continue;
            };
            let mut trial = rotations.clone();
            for (i, r) in trial.iter_mut().enumerate() {
                if let Some(base) = index(i) {
                    *r = mul(
                        &rotation([delta_p[base], delta_p[base + 1], delta_p[base + 2]]),
                        r,
                    );
                }
            }
            let trial_lens = moved(&lens, &delta_p[first_lens..]);
            let trial_cost =
                cost(&trial, &trial_lens, links, delta) + prior_cost(&trial_lens, prior, weight);
            if trial_cost < current {
                let gain = (current - trial_cost) / current.max(1e-300);
                rotations = trial;
                lens = trial_lens;
                current = trial_cost;
                lambda = (lambda / 3.).max(1e-9);
                improved = gain > 1e-9;
                break;
            }
            lambda *= 10.;
        }
        if !improved {
            break;
        }
    }
    let mut errors: Vec<f64> = links
        .iter()
        .flat_map(|l| {
            let (ra, rb) = (rotations[l.a], rotations[l.b]);
            l.matches.iter().map(move |m| {
                let r = residual(&ra, &rb, &lens, m);
                (r[0] * r[0] + r[1] * r[1]).sqrt()
            })
        })
        .filter(|e| *e < 1e5)
        .collect();
    errors.sort_by(f64::total_cmp);
    let rms = if errors.is_empty() {
        0.
    } else {
        (errors.iter().map(|e| e * e).sum::<f64>() / errors.len() as f64).sqrt()
    };
    Cameras {
        rotations,
        lens,
        rms,
        median: errors.get(errors.len() / 2).copied().unwrap_or(0.),
    }
}

/// Each link's median distance between its matches and where the cameras
/// put them, in pixels.
pub(crate) fn link_errors(cameras: &Cameras, links: &[Link]) -> Vec<f64> {
    links
        .iter()
        .map(|l| {
            let mut e: Vec<f64> = l
                .matches
                .iter()
                .map(|m| {
                    let r = residual(
                        &cameras.rotations[l.a],
                        &cameras.rotations[l.b],
                        &cameras.lens,
                        m,
                    );
                    (r[0] * r[0] + r[1] * r[1]).sqrt()
                })
                .collect();
            e.sort_by(f64::total_cmp);
            e.get(e.len() / 2).copied().unwrap_or(0.)
        })
        .collect()
}

/// The angle, in radians, between two rotations.
pub(crate) fn angle(a: &M3, b: &M3) -> f64 {
    crate::linalg::norm(log(&mul(a, &transpose(b))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::random::Rng;

    /// Matches between cameras turned by `truth`, seen by focal `f`, with
    /// noise of about half a pixel.
    fn links(truth: &[M3], f: f64, pairs: &[(usize, usize)]) -> Vec<Link> {
        let mut rng = Rng::new(11);
        pairs
            .iter()
            .map(|&(a, b)| {
                let mut matches = Vec::new();
                while matches.len() < 60 {
                    let u = [rng.uniform() * 1600. - 800., rng.uniform() * 1000. - 500.];
                    if let Some(v) = project(&truth[a], &truth[b], f, u)
                        && v[0].abs() < 800.
                        && v[1].abs() < 500.
                    {
                        let noisy = [v[0] + rng.uniform() - 0.5, v[1] + rng.uniform() - 0.5];
                        matches.push((u, noisy));
                    }
                }
                let pa: Vec<[f64; 2]> = matches.iter().map(|m| m.0).collect();
                let pb: Vec<[f64; 2]> = matches.iter().map(|m| m.1).collect();
                let h = crate::ransac::homography(&pa, &pb).unwrap();
                Link { a, b, h, matches }
            })
            .collect()
    }

    #[test]
    fn the_adjustment_recovers_rotations_and_focal_length() {
        let f = 1500.;
        let truth: Vec<M3> = (0..5)
            .map(|i| rotation([0.01 * i as f64, -0.35 * i as f64, 0.005 * i as f64]))
            .collect();
        let pairs = [(0, 1), (1, 2), (2, 3), (3, 4), (0, 2), (2, 4)];
        let links = links(&truth, f, &pairs);
        let start = initial(5, &links, 1300.).unwrap();
        let fixed = (0..5)
            .find(|&i| angle(&start[i], &crate::linalg::IDENTITY) < 1e-12)
            .unwrap();
        let lens = Lens {
            focal: 1300.,
            k: [0.; 2],
            radius: 943.,
        };
        let cameras = adjust(start, lens, None, &links, fixed, 2.);
        assert!(
            (cameras.lens.focal - f).abs() < 3.,
            "{}",
            cameras.lens.focal
        );
        assert!(
            cameras.lens.k.iter().all(|k| k.abs() < 1e-3),
            "{:?}",
            cameras.lens
        );
        assert!(cameras.rms < 1., "{}", cameras.rms);
        // Relative rotations are what the matches fix.
        for i in 0..5 {
            for j in 0..5 {
                let solved = mul(&cameras.rotations[j], &transpose(&cameras.rotations[i]));
                let true_relative = mul(&truth[j], &transpose(&truth[i]));
                assert!(angle(&solved, &true_relative) < 0.001, "{i} {j}");
            }
        }
    }

    #[test]
    fn the_adjustment_recovers_a_radial_distortion() {
        let f = 1500.;
        let truth_lens = Lens {
            focal: f,
            k: [-0.04, 0.01],
            radius: 943.,
        };
        let truth: Vec<M3> = (0..4)
            .map(|i| rotation([0., -0.4 * i as f64, 0.]))
            .collect();
        // The same matches as an undistorted lens would see, observed through
        // the distorting one.
        let links: Vec<Link> = links(&truth, f, &[(0, 1), (1, 2), (2, 3), (0, 2), (1, 3)])
            .into_iter()
            .map(|l| Link {
                matches: l
                    .matches
                    .iter()
                    .map(|(a, b)| (truth_lens.distort(*a), truth_lens.distort(*b)))
                    .collect(),
                ..l
            })
            .collect();
        let start = initial(4, &links, f).unwrap();
        let fixed = (0..4)
            .find(|&i| angle(&start[i], &crate::linalg::IDENTITY) < 1e-12)
            .unwrap();
        let lens = Lens {
            focal: f * 0.95,
            k: [0.; 2],
            radius: 943.,
        };
        let cameras = adjust(start, lens, None, &links, fixed, 2.);
        assert!(cameras.rms < 1., "{}", cameras.rms);
        assert!(
            (cameras.lens.focal - f).abs() < 0.01 * f,
            "{:?}",
            cameras.lens
        );
        assert!(
            (cameras.lens.k[0] + 0.04).abs() < 0.01,
            "{:?}",
            cameras.lens
        );
    }

    #[test]
    fn a_barrel_lens_turns_back_where_its_slope_does() {
        let lens = |k| Lens {
            focal: 1000.,
            k,
            radius: 1.,
        };
        // ρ (1 − 0.04ρ²) stops growing at ρ² = 1 / 0.12.
        assert!((lens([-0.04, 0.]).reach() - (1f64 / 0.12).sqrt()).abs() < 1e-9);
        // Pincushion, or none, never turns back.
        assert_eq!(lens([0.02, 0.01]).reach(), f64::INFINITY);
        assert_eq!(lens([0., 0.]).reach(), f64::INFINITY);
        // 1 + 3k₀t + 5k₁t² with k₁ < 0 turns at its positive root.
        let l = lens([0., -0.01]);
        let t = l.reach().powi(2);
        assert!((1. - 0.05 * t * t).abs() < 1e-9);
    }

    #[test]
    fn cameras_the_links_dont_reach_are_refused() {
        let truth = vec![
            crate::linalg::IDENTITY,
            rotation([0., 0.3, 0.]),
            rotation([0., 0.6, 0.]),
        ];
        let links = links(&truth, 1000., &[(0, 1)]);
        assert!(initial(3, &links, 1000.).is_none());
    }
}
