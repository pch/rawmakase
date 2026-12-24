//! The panorama's surface: the horizon straightened (Brown & Lowe 2007,
//! §5.1, after Szeliski & Shum 1997), a projection chosen, and the canvas
//! the frames cover.
//!
//! World directions are (x right, y down, z forward) after straightening; a
//! direction's longitude is atan2(x, z) and its latitude atan2(y, √(x² + z²)),
//! positive downwards.

use crate::linalg::{M3, V3, apply, cross, dot, mul, normalized, symmetric_eigen, transpose};

/// How the panorama's directions are laid out on its canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Projection {
    /// Longitude and latitude both linear: any field of view.
    Spherical,
    /// Longitude linear, latitude by its tangent: verticals stay vertical.
    Cylindrical,
    /// A plane: straight lines stay straight, for fields under about 120°.
    Perspective,
}

impl Projection {
    /// Where the direction `d` falls, in pixels of focal length `f` from the
    /// canvas's origin; `None` where the projection can't show it.
    pub(crate) fn forward(self, d: V3, f: f64) -> Option<[f64; 2]> {
        let [x, y, z] = d;
        let horizontal = (x * x + z * z).sqrt();
        match self {
            Self::Spherical => Some([f * x.atan2(z), f * y.atan2(horizontal)]),
            Self::Cylindrical => (horizontal > 1e-9).then(|| [f * x.atan2(z), f * y / horizontal]),
            Self::Perspective => (z > 1e-9).then_some([f * x / z, f * y / z]),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Spherical => "spherical",
            Self::Cylindrical => "cylindrical",
            Self::Perspective => "perspective",
        }
    }
}

/// The rotation that straightens the panorama: its new y axis (down) is
/// perpendicular to every camera's x axis as nearly as one direction can be,
/// pointing the way the cameras' own y axes do on average, and its z axis
/// (forward) is the cameras' mean forward direction made perpendicular to
/// it. Rotations `R` become `R Gᵀ`.
pub(crate) fn straighten(rotations: &[M3]) -> M3 {
    // A camera's axes in the world are the rows of its rotation.
    let mut c = [0f64; 9];
    for r in rotations {
        let x = r[0];
        for i in 0..3 {
            for j in 0..3 {
                c[i * 3 + j] += x[i] * x[j];
            }
        }
    }
    let mean_down = normalized(sum(rotations.iter().map(|r| r[1])));
    let mean_forward = normalized(sum(rotations.iter().map(|r| r[2])));
    let mean_right = normalized(sum(rotations.iter().map(|r| r[0])));
    // The cameras' own down, made perpendicular to their mean x axis: what
    // straightening falls back to when their x axes don't span a plane.
    let own_down = normalized(sub(
        mean_down,
        mean_right.map(|a| a * dot(mean_down, mean_right)),
    ));
    let (values, vectors) = symmetric_eigen(&c, 3);
    // The cameras' x axes span a plane when they turn enough about one
    // axis: the middle eigenvalue then holds a real share (here an x axis
    // spread of more than about ±6°), and the smallest one's vector is the
    // plane's normal. With one camera, or a single column (every x axis
    // alike), the two smaller eigenvalues are both noise and their vectors
    // set by it.
    let planar = rotations.len() >= 2 && values[1] > 0.01 * values[2];
    let down = if planar {
        let v = [vectors[0][0], vectors[0][1], vectors[0][2]];
        // Its sign from the cameras' own down: their mean x axis, which
        // `own_down` is made perpendicular to, can be anything for a row all
        // round.
        if dot(v, mean_down) < 0. {
            v.map(|a| -a)
        } else {
            v
        }
    } else {
        own_down
    };
    let forward = normalized(sub(mean_forward, down.map(|a| a * dot(mean_forward, down))));
    let right = cross(down, forward);
    [right, down, forward]
}

fn sum(vs: impl Iterator<Item = V3>) -> V3 {
    vs.fold([0.; 3], |a, v| [a[0] + v[0], a[1] + v[1], a[2] + v[2]])
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// The cameras' rotations after straightening by `g`.
pub(crate) fn straightened(rotations: &[M3], g: &M3) -> Vec<M3> {
    let gt = transpose(g);
    rotations.iter().map(|r| mul(r, &gt)).collect()
}

/// The world directions along a frame's border, `size` pixels (upright),
/// seen through rotation `r` and focal length `f`.
fn border(r: &M3, f: f64, size: [u32; 2]) -> Vec<V3> {
    const STEPS: usize = 32;
    let (w, h) = (f64::from(size[0]) / 2., f64::from(size[1]) / 2.);
    let rt = transpose(r);
    let mut out = Vec::with_capacity(4 * STEPS);
    for i in 0..STEPS {
        let t = i as f64 / STEPS as f64;
        for p in [
            [-w + 2. * w * t, -h],
            [w, -h + 2. * h * t],
            [w - 2. * w * t, h],
            [-w, h - 2. * h * t],
        ] {
            out.push(normalized(apply(&rt, [p[0] / f, p[1] / f, 1.])));
        }
    }
    out
}

/// The extent of the straightened frames: longitudes and latitudes, in
/// radians, from least to most.
pub(crate) fn extent(rotations: &[M3], f: f64, sizes: &[[u32; 2]]) -> [[f64; 2]; 2] {
    let mut lon = [f64::INFINITY, f64::NEG_INFINITY];
    let mut lat = [f64::INFINITY, f64::NEG_INFINITY];
    for (r, s) in rotations.iter().zip(sizes) {
        for d in border(r, f, *s) {
            let [x, y, z] = d;
            let lo = x.atan2(z);
            let la = y.atan2((x * x + z * z).sqrt());
            lon = [lon[0].min(lo), lon[1].max(lo)];
            lat = [lat[0].min(la), lat[1].max(la)];
        }
    }
    [lon, lat]
}

/// Lightroom's Auto Select Projection, as near as its documentation says:
/// Perspective while the panorama spans less than 120° each way, else
/// Cylindrical while its latitudes stay within ±55°, else Spherical.
pub(crate) fn choose(extent: [[f64; 2]; 2]) -> Projection {
    let [lon, lat] = extent;
    let wide = (lon[1] - lon[0]).to_degrees();
    let tall = (lat[1] - lat[0]).to_degrees();
    let furthest = lon[0].abs().max(lon[1].abs()).to_degrees();
    if wide < 120. && tall < 120. && furthest < 70. {
        Projection::Perspective
    } else if lat[0].abs().max(lat[1].abs()).to_degrees() < 55. {
        Projection::Cylindrical
    } else {
        Projection::Spherical
    }
}

/// The canvas the frames cover in `projection`: its size in pixels, and
/// where its top left corner falls in the projection's coordinates. `None`
/// when a frame can't be shown in it (Perspective past 90° from forward).
pub(crate) fn canvas(
    projection: Projection,
    rotations: &[M3],
    f: f64,
    sizes: &[[u32; 2]],
) -> Option<([u64; 2], [f64; 2])> {
    let mut min = [f64::INFINITY; 2];
    let mut max = [f64::NEG_INFINITY; 2];
    for (r, s) in rotations.iter().zip(sizes) {
        for d in border(r, f, *s) {
            let p = projection.forward(d, f)?;
            for a in 0..2 {
                min[a] = min[a].min(p[a]);
                max[a] = max[a].max(p[a]);
            }
        }
    }
    let size = [0, 1].map(|a| (max[a] - min[a]).ceil().max(1.) as u64);
    Some((size, min))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linalg::rotation;
    use crate::solve::angle;

    #[test]
    fn straightening_levels_a_tilted_row() {
        // A row of cameras turning about a tilted axis, and rolled.
        let tilt = rotation([0.2, 0., 0.1]);
        let cameras: Vec<M3> = (0..6)
            .map(|i| mul(&rotation([0., 0.3 * i as f64, 0.]), &tilt))
            .collect();
        let g = straighten(&cameras);
        let level = straightened(&cameras, &g);
        // Every camera's x axis is now horizontal: no y component.
        for r in &level {
            assert!(r[0][1].abs() < 1e-9, "{:?}", r[0]);
        }
        // Their relative turns are unchanged.
        let a = mul(&level[3], &transpose(&level[0]));
        let b = mul(&cameras[3], &transpose(&cameras[0]));
        assert!(angle(&a, &b) < 1e-9);
    }

    #[test]
    fn straightening_keeps_a_level_column_level() {
        // A vertical column: one direction, aimed from 30° down to 30° up,
        // held by hand (a fraction of a degree of turn and roll each).
        let cameras: Vec<M3> = [(-30., 0.2, -0.1), (0., -0.15, 0.2), (30., 0.1, 0.05)]
            .iter()
            .map(|&(pitch, yaw, roll): &(f64, f64, f64)| {
                mul(
                    &rotation([0., 0., roll.to_radians()]),
                    &mul(
                        &rotation([pitch.to_radians(), 0., 0.]),
                        &rotation([0., yaw.to_radians(), 0.]),
                    ),
                )
            })
            .collect();
        let g = straighten(&cameras);
        // The world's down stays the true down within a degree: the column's
        // middle camera, held level, still looks at the horizon.
        assert!(
            angle_between(g[1], [0., 1., 0.]) < 1f64.to_radians(),
            "{:?}",
            g[1]
        );
    }

    fn angle_between(a: V3, b: V3) -> f64 {
        dot(normalized(a), normalized(b)).clamp(-1., 1.).acos()
    }

    #[test]
    fn the_projection_follows_the_field_of_view() {
        let narrow = [[-0.6, 0.6], [-0.4, 0.4]];
        let wide = [[-1.6, 1.6], [-0.4, 0.4]];
        let tall = [[-1.6, 1.6], [-1.2, 1.2]];
        assert_eq!(choose(narrow), Projection::Perspective);
        assert_eq!(choose(wide), Projection::Cylindrical);
        assert_eq!(choose(tall), Projection::Spherical);
    }

    #[test]
    fn a_row_of_frames_fills_a_canvas_of_its_span() {
        let f = 1000.;
        let cameras: Vec<M3> = (0..4)
            .map(|i| rotation([0., -0.5 * i as f64 + 0.75, 0.]))
            .collect();
        let sizes = vec![[800, 1200]; 4];
        let ([w, h], _) = canvas(Projection::Cylindrical, &cameras, f, &sizes).unwrap();
        // Four frames 2·atan(0.4) wide, turned 0.5 rad apart: 1.5 rad plus one
        // frame's width.
        let expected = f * (1.5 + 2. * 0.4f64.atan());
        assert!((w as f64 - expected).abs() < 3., "{w} {expected}");
        assert!((1200..1300).contains(&h), "{h}");
    }
}
