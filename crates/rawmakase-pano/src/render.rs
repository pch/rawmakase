//! The stitch's pixels, a band of the canvas at a time: each canvas pixel's
//! direction in the projection, seen through each camera that sees it (its
//! rotation, the lens's distortion, the frame's orientation), sampled from
//! the frame by Catmull–Rom interpolation, times the place's gain, and the
//! frames blended by their shares of the canvas (`seams`). This is the CPU form; only the part of each frame a band needs is
//! read.

use crate::linalg::{M3, V3, apply, normalized};
use crate::projection::Projection;
use crate::seams::{FALLBACK, Share};
use crate::solve::Lens;
use rawmakase_cancel::Cancel;
use rayon::prelude::*;

/// A decoded frame the stitch reads from: camera RGB, 1 the sensor's white,
/// in the sensor's orientation.
pub(crate) trait Source: Sync {
    /// Its size as decoded, unturned.
    fn size(&self) -> [u32; 2];
    /// The `w` × `h` pixels from `(x, y)`, row by row.
    fn read(&self, x: u32, y: u32, w: u32, h: u32) -> std::io::Result<Vec<[f32; 3]>>;
}

/// A camera of the stitch: its frame and how it was taken.
pub(crate) struct Camera<'a> {
    pub(crate) source: &'a dyn Source,
    /// Clockwise quarter turns from the frame as decoded to upright.
    pub(crate) turns: u8,
    pub(crate) rotation: M3,
    pub(crate) gain: f32,
}

/// The canvas: its projection, size, where its top left falls in the
/// projection's coordinates, and the lens all cameras share.
pub(crate) struct Canvas {
    pub(crate) projection: Projection,
    pub(crate) size: [u32; 2],
    pub(crate) origin: [f64; 2],
    pub(crate) lens: Lens,
}

/// The direction a point of the projection shows: [`Projection::forward`]
/// undone.
pub(crate) fn inverse(projection: Projection, p: [f64; 2], f: f64) -> Option<V3> {
    let (a, b) = (p[0] / f, p[1] / f);
    match projection {
        Projection::Spherical => {
            if b.abs() > std::f64::consts::FRAC_PI_2 {
                return None;
            }
            Some([b.cos() * a.sin(), b.sin(), b.cos() * a.cos()])
        }
        Projection::Cylindrical => Some(normalized([a.sin(), b, a.cos()])),
        Projection::Perspective => Some(normalized([a, b, 1.])),
    }
}

impl Camera<'_> {
    /// The frame's upright size.
    pub(crate) fn upright(&self) -> [u32; 2] {
        let [w, h] = self.source.size();
        if self.turns % 2 == 1 { [h, w] } else { [w, h] }
    }

    /// Where the camera sees direction `d`: the upright frame's pixel
    /// coordinates (pixel centres at whole numbers), `None` behind it.
    fn locate(&self, lens: &Lens, d: V3) -> Option<[f64; 2]> {
        let [x, y, z] = apply(&self.rotation, d);
        if z <= 1e-9 {
            return None;
        }
        let u = [lens.focal * x / z, lens.focal * y / z];
        // Past the distortion's turning point a direction would fold back
        // into the frame: the camera doesn't see it.
        if (u[0] * u[0] + u[1] * u[1]).sqrt() >= lens.reach() * lens.radius {
            return None;
        }
        let u = lens.distort(u);
        let [w, h] = self.upright().map(f64::from);
        Some([u[0] + w / 2. - 0.5, u[1] + h / 2. - 0.5])
    }

    /// An upright position in the frame as decoded.
    fn decoded(&self, p: [f64; 2]) -> [f64; 2] {
        let [mut cw, mut ch] = self.upright().map(f64::from);
        let [mut x, mut y] = p;
        for _ in 0..self.turns % 4 {
            // Undo a quarter turn clockwise: the previous image was `ch`
            // wide and `cw` high.
            (x, y) = (y, cw - 1. - x);
            (cw, ch) = (ch, cw);
        }
        [x, y]
    }

    /// The camera's feathered weight for direction `d`, `None` where it
    /// doesn't see it.
    pub(crate) fn feather(&self, lens: &Lens, d: V3) -> Option<f64> {
        let u = self.locate(lens, d)?;
        let w = self.weight(u);
        (w > 0.).then_some(w)
    }

    /// The feathered weight at an upright position: the product of its
    /// distances from the frame's edges, each over half the frame, so 1 at
    /// the centre and 0 at the edges.
    fn weight(&self, p: [f64; 2]) -> f64 {
        let [w, h] = self.upright().map(f64::from);
        let wx = ((p[0] + 0.5).min(w - 0.5 - p[0]) / (w / 2.)).max(0.);
        let wy = ((p[1] + 0.5).min(h - 0.5 - p[1]) / (h / 2.)).max(0.);
        wx * wy
    }
}

/// Catmull–Rom's four weights for a fraction `t` of a pixel.
fn catmull_rom(t: f64) -> [f64; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        0.5 * (-t3 + 2. * t2 - t),
        0.5 * (3. * t3 - 5. * t2 + 2.),
        0.5 * (-3. * t3 + 4. * t2 + t),
        0.5 * (t3 - t2),
    ]
}

/// A region of a frame read for a band: its top left and size in the frame
/// as decoded, and its pixels, row by row.
pub(crate) struct Region {
    pub(crate) x: i64,
    pub(crate) y: i64,
    pub(crate) w: i64,
    pub(crate) h: i64,
    pub(crate) pixels: Vec<[f32; 3]>,
}

impl Region {
    /// The frame sampled at decoded position `p`, whose 4 × 4 neighbourhood
    /// the region must hold.
    fn sample(&self, p: [f64; 2]) -> Option<[f32; 3]> {
        let (fx, fy) = (p[0].floor(), p[1].floor());
        let (x0, y0) = (fx as i64 - 1 - self.x, fy as i64 - 1 - self.y);
        if x0 < 0 || y0 < 0 || x0 + 4 > self.w || y0 + 4 > self.h {
            return None;
        }
        let (wx, wy) = (catmull_rom(p[0] - fx), catmull_rom(p[1] - fy));
        let mut out = [0f64; 3];
        for (j, wyj) in wy.iter().enumerate() {
            let row = ((y0 + j as i64) * self.w + x0) as usize;
            for (i, wxi) in wx.iter().enumerate() {
                let v = self.pixels[row + i];
                let w = wyj * wxi;
                for c in 0..3 {
                    out[c] += w * f64::from(v[c]);
                }
            }
        }
        Some(out.map(|v| v.max(0.) as f32))
    }
}

/// The region of `camera`'s frame that canvas rows `y0..y0 + rows` need,
/// found from where a grid over the band lands; `None` when it sees none of
/// them.
fn region(canvas: &Canvas, camera: &Camera<'_>, y0: u32, rows: u32) -> Option<[i64; 4]> {
    const STEP: u32 = 32;
    let [sw, sh] = camera.source.size().map(i64::from);
    let [uw, uh] = camera.upright().map(f64::from);
    let ys: Vec<u32> = (y0..y0 + rows)
        .step_by(STEP as usize)
        .chain([y0 + rows - 1])
        .collect();
    let xs: Vec<u32> = (0..canvas.size[0])
        .step_by(STEP as usize)
        .chain([canvas.size[0] - 1])
        .collect();
    // Where each grid point lands in the upright frame.
    let grid: Vec<Vec<Option<[f64; 2]>>> = ys
        .iter()
        .map(|&y| {
            xs.iter()
                .map(|&x| {
                    let p = [
                        canvas.origin[0] + f64::from(x) + 0.5,
                        canvas.origin[1] + f64::from(y) + 0.5,
                    ];
                    let d = inverse(canvas.projection, p, canvas.lens.focal)?;
                    camera.locate(&canvas.lens, d)
                })
                .collect()
        })
        .collect();
    let near = |u: [f64; 2], margin: f64| {
        u[0] >= -margin && u[1] >= -margin && u[0] <= uw + margin && u[1] <= uh + margin
    };
    // How far apart neighbouring grid points land near the frame: where it
    // is stretched on the canvas (a wide lens's corners), many times the
    // grid's step. A band's edge between two of them can be that far out.
    let mut spacing = f64::from(STEP);
    for (j, row) in grid.iter().enumerate() {
        for (i, u) in row.iter().enumerate() {
            let Some(u) = u else { continue };
            for v in [row.get(i + 1), grid.get(j + 1).and_then(|r| r.get(i))]
                .into_iter()
                .flatten()
                .flatten()
            {
                if near(*u, 2. * f64::from(STEP)) || near(*v, 2. * f64::from(STEP)) {
                    spacing = spacing.max((u[0] - v[0]).hypot(u[1] - v[1]));
                }
            }
        }
    }
    let mut min = [f64::INFINITY; 2];
    let mut max = [f64::NEG_INFINITY; 2];
    for u in grid.iter().flatten().flatten() {
        // Points well outside the frame don't count, but those within a
        // grid spacing of its edge do: a grid cell may straddle it.
        if !near(*u, 2. * spacing) {
            continue;
        }
        let s = camera.decoded(*u);
        for a in 0..2 {
            min[a] = min[a].min(s[a]);
            max[a] = max[a].max(s[a]);
        }
    }
    if !min[0].is_finite() {
        return None;
    }
    // Room for the grid's spacing and the kernel.
    let pad = spacing + 3.;
    let x0 = ((min[0] - pad).floor() as i64).clamp(0, sw);
    let y0 = ((min[1] - pad).floor() as i64).clamp(0, sh);
    let x1 = ((max[0] + pad).ceil() as i64).clamp(0, sw);
    let y1 = ((max[1] + pad).ceil() as i64).clamp(0, sh);
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1 - x0, y1 - y0])
}

/// The part of each camera's frame that canvas rows `y0..y0 + rows` need,
/// read; `None` for a camera that sees none of them.
pub(crate) fn regions(
    canvas: &Canvas,
    cameras: &[Camera<'_>],
    y0: u32,
    rows: u32,
) -> std::io::Result<Vec<Option<Region>>> {
    cameras
        .iter()
        .map(|camera| {
            region(canvas, camera, y0, rows)
                .map(|[x, y, w, h]| {
                    Ok(Region {
                        x,
                        y,
                        w,
                        h,
                        pixels: camera.source.read(x as u32, y as u32, w as u32, h as u32)?,
                    })
                })
                .transpose()
        })
        .collect()
}

/// Canvas rows `y0..y0 + rows`: each pixel's light (camera RGB, 1 the
/// sensor's white, times the gains) and its coverage (255 where any frame
/// sees it, else 0).
#[cfg(test)]
pub(crate) fn band(
    canvas: &Canvas,
    cameras: &[Camera<'_>],
    shares: &[Share],
    y0: u32,
    rows: u32,
    cancel: Cancel<'_>,
) -> std::io::Result<(Vec<[f32; 3]>, Vec<u8>)> {
    let regions = regions(canvas, cameras, y0, rows)?;
    Ok(band_cpu(
        canvas, cameras, shares, &regions, y0, rows, cancel,
    ))
}

/// A band (as `band`, for tests, makes one) from regions already read, on the CPU: the reference the GPU's
/// form (`gpu`) is checked against.
pub(crate) fn band_cpu(
    canvas: &Canvas,
    cameras: &[Camera<'_>],
    shares: &[Share],
    regions: &[Option<Region>],
    y0: u32,
    rows: u32,
    cancel: Cancel<'_>,
) -> (Vec<[f32; 3]>, Vec<u8>) {
    let width = canvas.size[0] as usize;
    let mut pixels = vec![[0f32; 3]; width * rows as usize];
    let mut coverage = vec![0u8; width * rows as usize];
    pixels
        .par_chunks_mut(width)
        .zip(coverage.par_chunks_mut(width))
        .enumerate()
        .for_each(|(dy, (out, covered))| {
            if cancel.is_cancelled() {
                return;
            }
            let cy = f64::from(y0) + dy as f64 + 0.5;
            let y = canvas.origin[1] + cy;
            for (x, (o, c)) in out.iter_mut().zip(covered.iter_mut()).enumerate() {
                let cx = x as f64 + 0.5;
                let p = [canvas.origin[0] + cx, y];
                let Some(d) = inverse(canvas.projection, p, canvas.lens.focal) else {
                    continue;
                };
                let mut sum = [0f64; 3];
                let mut total = 0f64;
                for ((camera, region), share) in cameras.iter().zip(regions).zip(shares) {
                    let Some(region) = region else { continue };
                    let Some(u) = camera.locate(&canvas.lens, d) else {
                        continue;
                    };
                    let feather = camera.weight(u);
                    if feather <= 0. {
                        continue;
                    }
                    let w = f64::from(share.weight(cx, cy)) + f64::from(FALLBACK) * feather;
                    let Some(v) = region.sample(camera.decoded(u)) else {
                        continue;
                    };
                    let g = f64::from(camera.gain);
                    for ch in 0..3 {
                        sum[ch] += w * g * f64::from(v[ch]);
                    }
                    total += w;
                }
                if total > 0. {
                    *o = sum.map(|s| (s / total) as f32);
                    *c = 255;
                }
            }
        });
    (pixels, coverage)
}

/// A frame held in memory, for tests.
#[cfg(test)]
pub(crate) struct InMemory {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels: Vec<[f32; 3]>,
}

#[cfg(test)]
impl Source for InMemory {
    fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    fn read(&self, x: u32, y: u32, w: u32, h: u32) -> std::io::Result<Vec<[f32; 3]>> {
        let mut out = Vec::with_capacity((w * h) as usize);
        for row in y..y + h {
            let start = (row * self.width + x) as usize;
            out.extend_from_slice(&self.pixels[start..start + w as usize]);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_undoes_forward() {
        let d = normalized([0.3, -0.2, 0.9]);
        for projection in [
            Projection::Spherical,
            Projection::Cylindrical,
            Projection::Perspective,
        ] {
            let p = projection.forward(d, 1000.).unwrap();
            let back = inverse(projection, p, 1000.).unwrap();
            for a in 0..3 {
                assert!((back[a] - d[a]).abs() < 1e-12, "{projection:?}");
            }
        }
    }

    #[test]
    fn turns_are_undone() {
        // A 3 × 2 frame turned once is 2 wide and 3 high; its top left pixel
        // came from the decoded frame's bottom left.
        let frame = InMemory {
            width: 3,
            height: 2,
            pixels: vec![[0.; 3]; 6],
        };
        let camera = Camera {
            source: &frame,
            turns: 1,
            rotation: crate::linalg::IDENTITY,
            gain: 1.,
        };
        assert_eq!(camera.upright(), [2, 3]);
        assert_eq!(camera.decoded([0., 0.]), [0., 1.]);
        assert_eq!(camera.decoded([1., 0.]), [0., 0.]);
        assert_eq!(camera.decoded([0., 2.]), [2., 1.]);
    }

    #[test]
    fn catmull_rom_keeps_a_constant() {
        for t in [0., 0.25, 0.5, 0.9] {
            let w = catmull_rom(t);
            assert!((w.iter().sum::<f64>() - 1.).abs() < 1e-12);
        }
    }
}
