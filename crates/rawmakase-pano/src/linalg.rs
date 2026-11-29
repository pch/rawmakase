//! The small linear algebra the solve needs, in `f64`: 3-vectors and 3 × 3
//! matrices, rotations as Rodrigues vectors, a symmetric eigensolver (Jacobi)
//! and a Cholesky solve for the bundle adjustment's normal equations.

pub(crate) type V3 = [f64; 3];
/// Row-major.
pub(crate) type M3 = [[f64; 3]; 3];

pub(crate) const IDENTITY: M3 = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

pub(crate) fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(crate) fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}

pub(crate) fn normalized(a: V3) -> V3 {
    let n = norm(a);
    if n == 0. { a } else { a.map(|v| v / n) }
}

pub(crate) fn mul(a: &M3, b: &M3) -> M3 {
    let mut m = [[0.; 3]; 3];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    m
}

pub(crate) fn apply(m: &M3, v: V3) -> V3 {
    [dot(m[0], v), dot(m[1], v), dot(m[2], v)]
}

pub(crate) fn transpose(m: &M3) -> M3 {
    [
        [m[0][0], m[1][0], m[2][0]],
        [m[0][1], m[1][1], m[2][1]],
        [m[0][2], m[1][2], m[2][2]],
    ]
}

pub(crate) fn determinant(m: &M3) -> f64 {
    dot(m[0], cross(m[1], m[2]))
}

/// The inverse, `None` when `m` is (nearly) singular.
pub(crate) fn invert(m: &M3) -> Option<M3> {
    let det = determinant(m);
    let scale = m.iter().flatten().fold(0f64, |a, v| a.max(v.abs()));
    if !det.is_finite() || det.abs() <= 1e-12 * scale.powi(3) {
        return None;
    }
    // The adjugate's rows are the cross products of the columns.
    let c = transpose(m);
    let rows = [cross(c[1], c[2]), cross(c[2], c[0]), cross(c[0], c[1])];
    Some(rows.map(|r| r.map(|v| v / det)))
}

/// The rotation by `|w|` radians about `w` (Rodrigues' formula).
pub(crate) fn rotation(w: V3) -> M3 {
    let theta = norm(w);
    let k = if theta < 1e-12 {
        [0., 0., 0.]
    } else {
        w.map(|v| v / theta)
    };
    let (s, c) = theta.sin_cos();
    let kx = [[0., -k[2], k[1]], [k[2], 0., -k[0]], [-k[1], k[0], 0.]];
    let kk = mul(&kx, &kx);
    let mut r = IDENTITY;
    for i in 0..3 {
        for j in 0..3 {
            r[i][j] += s * kx[i][j] + (1. - c) * kk[i][j];
        }
    }
    r
}

/// The Rodrigues vector of the rotation `r`: [`rotation`]'s inverse.
pub(crate) fn log(r: &M3) -> V3 {
    let trace = r[0][0] + r[1][1] + r[2][2];
    let cos = ((trace - 1.) / 2.).clamp(-1., 1.);
    let theta = cos.acos();
    let axis = [r[2][1] - r[1][2], r[0][2] - r[2][0], r[1][0] - r[0][1]];
    if theta < 1e-9 {
        return axis.map(|v| v / 2.);
    }
    if std::f64::consts::PI - theta < 1e-6 {
        // Near a half turn the skew part vanishes: the axis is the column of
        // `r + I` with the largest norm.
        let col = (0..3)
            .map(|j| [r[0][j], r[1][j], r[2][j]])
            .enumerate()
            .map(|(j, mut c)| {
                c[j] += 1.;
                c
            })
            .max_by(|a, b| norm(*a).total_cmp(&norm(*b)))
            .unwrap_or([1., 0., 0.]);
        return normalized(col).map(|v| v * theta);
    }
    let s = theta / (2. * theta.sin());
    axis.map(|v| v * s)
}

/// The rotation nearest `m` (its orthogonal polar factor), by Newton's
/// iteration `X ← (X + X⁻ᵀ) / 2`; `None` when `m` is singular.
pub(crate) fn nearest_rotation(m: &M3) -> Option<M3> {
    let mut x = *m;
    for _ in 0..30 {
        let inv = invert(&x)?;
        let it = transpose(&inv);
        let next: M3 = std::array::from_fn(|i| std::array::from_fn(|j| (x[i][j] + it[i][j]) / 2.));
        let change: f64 = (0..3)
            .flat_map(|i| (0..3).map(move |j| (i, j)))
            .map(|(i, j)| (next[i][j] - x[i][j]).abs())
            .sum();
        x = next;
        if change < 1e-13 {
            break;
        }
    }
    (determinant(&x) > 0.).then_some(x)
}

/// The eigenvalues and eigenvectors of the symmetric `n × n` matrix `a`
/// (row-major), by cyclic Jacobi rotations: the values ascending, each vector
/// a row of the second result.
pub(crate) fn symmetric_eigen(a: &[f64], n: usize) -> (Vec<f64>, Vec<Vec<f64>>) {
    let mut a = a.to_vec();
    let mut v = vec![0.; n * n];
    for i in 0..n {
        v[i * n + i] = 1.;
    }
    for _sweep in 0..100 {
        let off: f64 = (0..n)
            .flat_map(|i| (0..n).filter(move |j| *j != i).map(move |j| (i, j)))
            .map(|(i, j)| a[i * n + j] * a[i * n + j])
            .sum();
        let scale: f64 = (0..n).map(|i| a[i * n + i] * a[i * n + i]).sum::<f64>() + off;
        if off <= 1e-30 * scale.max(1e-300) {
            break;
        }
        for p in 0..n {
            for q in p + 1..n {
                let apq = a[p * n + q];
                if apq.abs() < 1e-300 {
                    continue;
                }
                let theta = (a[q * n + q] - a[p * n + p]) / (2. * apq);
                // The smaller root of t² + 2θt − 1 = 0, the tangent of the
                // angle that zeroes a[p][q].
                let sign = if theta >= 0. { 1. } else { -1. };
                let t = sign / (theta.abs() + (theta * theta + 1.).sqrt());
                let c = 1. / (t * t + 1.).sqrt();
                let s = t * c;
                for k in 0..n {
                    let akp = a[k * n + p];
                    let akq = a[k * n + q];
                    a[k * n + p] = c * akp - s * akq;
                    a[k * n + q] = s * akp + c * akq;
                }
                for k in 0..n {
                    let apk = a[p * n + k];
                    let aqk = a[q * n + k];
                    a[p * n + k] = c * apk - s * aqk;
                    a[q * n + k] = s * apk + c * aqk;
                }
                for k in 0..n {
                    let vkp = v[k * n + p];
                    let vkq = v[k * n + q];
                    v[k * n + p] = c * vkp - s * vkq;
                    v[k * n + q] = s * vkp + c * vkq;
                }
            }
        }
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&i, &j| a[i * n + i].total_cmp(&a[j * n + j]));
    let values = order.iter().map(|&i| a[i * n + i]).collect();
    let vectors = order
        .iter()
        .map(|&j| (0..n).map(|k| v[k * n + j]).collect())
        .collect();
    (values, vectors)
}

/// Solves `a x = b` for the symmetric positive definite `n × n` matrix `a`
/// (row-major) by Cholesky factorisation; `None` when `a` isn't positive
/// definite.
pub(crate) fn cholesky_solve(a: &[f64], b: &[f64], n: usize) -> Option<Vec<f64>> {
    let mut l = vec![0.; n * n];
    for i in 0..n {
        for j in 0..=i {
            let s: f64 = (0..j).map(|k| l[i * n + k] * l[j * n + k]).sum();
            if i == j {
                let d = a[i * n + i] - s;
                if d <= 0. || !d.is_finite() {
                    return None;
                }
                l[i * n + i] = d.sqrt();
            } else {
                l[i * n + j] = (a[i * n + j] - s) / l[j * n + j];
            }
        }
    }
    let mut y = vec![0.; n];
    for i in 0..n {
        let s: f64 = (0..i).map(|k| l[i * n + k] * y[k]).sum();
        y[i] = (b[i] - s) / l[i * n + i];
    }
    let mut x = vec![0.; n];
    for i in (0..n).rev() {
        let s: f64 = (i + 1..n).map(|k| l[k * n + i] * x[k]).sum();
        x[i] = (y[i] - s) / l[i * n + i];
    }
    Some(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &M3, b: &M3, tol: f64) -> bool {
        (0..3).all(|i| (0..3).all(|j| (a[i][j] - b[i][j]).abs() < tol))
    }

    #[test]
    fn rotation_and_log_round_trip() {
        for w in [
            [0.1, -0.2, 0.3],
            [1e-10, 0., 0.],
            [0., 3.0, 0.],
            [0., 0., std::f64::consts::PI - 1e-8],
        ] {
            let r = rotation(w);
            assert!(close(&mul(&r, &transpose(&r)), &IDENTITY, 1e-12));
            assert!((determinant(&r) - 1.).abs() < 1e-12);
            let back = rotation(log(&r));
            assert!(close(&r, &back, 1e-6), "{w:?}");
        }
    }

    #[test]
    fn nearest_rotation_recovers_a_perturbed_rotation() {
        let r = rotation([0.3, 0.5, -0.2]);
        let mut m = r.map(|row| row.map(|v| v * 2.5));
        m[0][1] += 1e-4;
        let n = nearest_rotation(&m).unwrap();
        assert!(close(&n, &r, 1e-4));
    }

    #[test]
    fn inverse_of_a_matrix() {
        let m = [[2., 1., 0.], [0., 3., 1.], [1., 0., 4.]];
        let i = invert(&m).unwrap();
        assert!(close(&mul(&m, &i), &IDENTITY, 1e-12));
        assert!(invert(&[[1., 2., 3.], [2., 4., 6.], [0., 0., 1.]]).is_none());
    }

    #[test]
    fn eigen_of_a_symmetric_matrix() {
        let a = [4., 1., 2., 1., 3., 0., 2., 0., 5.];
        let (values, vectors) = symmetric_eigen(&a, 3);
        for (lambda, v) in values.iter().zip(&vectors) {
            for i in 0..3 {
                let av: f64 = (0..3).map(|k| a[i * 3 + k] * v[k]).sum();
                assert!((av - lambda * v[i]).abs() < 1e-10);
            }
        }
        assert!(values.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn cholesky_solves_and_refuses() {
        let a = [4., 2., 2., 3.];
        let x = cholesky_solve(&a, &[2., 1.], 2).unwrap();
        assert!((4. * x[0] + 2. * x[1] - 2.).abs() < 1e-12);
        assert!((2. * x[0] + 3. * x[1] - 1.).abs() < 1e-12);
        assert!(cholesky_solve(&[1., 2., 2., 1.], &[1., 1.], 2).is_none());
    }
}
