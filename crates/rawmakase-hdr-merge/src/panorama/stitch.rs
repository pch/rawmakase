//! Decode one RAW at a time and feather the overlap in linear camera RGB.
use super::{AlignError, Camera, Pose, Projection, Proxy, align_row};
use crate::{Encoded, Error, FrameInput, LinearImage, WHITE, crop, decode, encoded, facts, name};
use rawmakase_cancel::Cancel;
use rawmakase_decode::{photo, raw::Raw};
use rawmakase_interop::exif::{self, tag};
use rawmakase_model::camera_data::{Decode, Demosaic, Metadata};
use rawmakase_model::model::image_frame::ImageFrame;
use rayon::prelude::*;
use std::path::Path;

const PROXY_EDGE: usize = 640;
/// Limits the two float canvas buffers to about 2 GiB before DNG encoding.
const MAX_PIXELS: usize = 125_000_000;

pub const MAX_FRAMES: usize = 12;

/// The panorama settings captured when the job starts.
pub struct StitchOptions {
    pub projection: Projection,
    pub auto_crop: bool,
    pub demosaic: Demosaic,
    pub software: String,
}

/// The stages of a panorama, reported at cancellation boundaries.
#[derive(Clone, Copy, Debug)]
pub enum StitchStage {
    Read(usize),
    Align,
    Blend(usize),
    Encode,
}

/// An editable linear DNG and the suggested crop in its upright image space.
pub struct Stitched {
    pub dng: Encoded,
    pub size: [u32; 2],
    /// Same camera facts and framing at preview size, for composing the
    /// starting edit and embedded JPEG without reopening a large canvas.
    pub reduced: Option<Encoded>,
    pub crop: Option<[f32; 4]>,
}

struct View {
    camera: Camera,
    frame: ImageFrame,
    flip: i32,
    width: usize,
    height: usize,
}

impl View {
    fn new(m: &Metadata, width: u32, height: u32, frame: ImageFrame, focal: f32) -> Option<Self> {
        let [mut w, mut h] = frame.size();
        if matches!(m.flip, 4 | 7) {
            (w, h) = (h, w);
        }
        let scale = (width as f32).hypot(height as f32) / (m.width as f32).hypot(m.height as f32);
        let camera = Camera::new([w.round() as usize, h.round() as usize], focal * scale)?;
        Some(Self {
            camera,
            frame,
            flip: m.flip,
            width: width as usize,
            height: height as usize,
        })
    }

    fn sample(&self, pixels: &[[f32; 3]], [x, y]: [f32; 2]) -> [f32; 3] {
        let [w, h] = self.camera.size.map(|v| v as f32);
        let (x, y) = ((x + 0.5) / w, (y + 0.5) / h);
        // ImageFrame handles camera quarter-turns. These four EXIF orientations
        // also mirror the stored image.
        let oriented = match self.flip {
            1 => [1. - x, y],
            2 => [x, 1. - y],
            4 => [y, x],
            7 => [1. - y, 1. - x],
            _ => [x, y],
        };
        let [x, y] = self.frame.to_source(oriented);
        let x = x.clamp(0., (self.width - 1) as f32);
        let y = y.clamp(0., (self.height - 1) as f32);
        let (i, j) = (x as usize, y as usize);
        let (r, b) = ((i + 1).min(self.width - 1), (j + 1).min(self.height - 1));
        let mix = |a, b, t| a + (b - a) * t;
        std::array::from_fn(|c| {
            mix(
                mix(
                    pixels[j * self.width + i][c],
                    pixels[j * self.width + r][c],
                    x.fract(),
                ),
                mix(
                    pixels[b * self.width + i][c],
                    pixels[b * self.width + r][c],
                    x.fract(),
                ),
                y.fract(),
            )
        })
    }
}

fn camera_focal(raw: &mut Raw, path: &Path) -> Option<f32> {
    let diag = (raw.metadata.width as f32).hypot(raw.metadata.height as f32);
    let actual = raw.metadata.focal;
    let equivalent = raw.metadata.focal_35mm;
    let positive = |value: f32| value.is_finite() && value > 0.;
    // Some RW2 files put the equivalent focal length in the preview's EXIF.
    let equivalent = positive(equivalent).then_some(equivalent).or_else(|| {
        let preview = raw.thumbnail().ok()?;
        let meta = exif::read_jpeg(&preview)?;
        let value = meta.get(tag::FOCAL_LENGTH_IN_35MM)?.number()? as f32;
        positive(value).then_some(value)
    });
    let focal = if let Some(equivalent) = equivalent {
        equivalent * diag / 36f32.hypot(24.)
    } else {
        let exif = photo::camera_exif(path)?;
        let px_per_unit = exif.get(tag::FOCAL_PLANE_X_RESOLUTION)?.number()? as f32;
        let mm_per_unit = match exif.get(tag::FOCAL_PLANE_RESOLUTION_UNIT)?.number()? as u32 {
            2 => 25.4,
            3 => 10.,
            4 => 1.,
            5 => 0.001,
            _ => return None,
        };
        actual * px_per_unit / mm_per_unit
    };
    (focal.is_finite() && (0.25..=50.).contains(&(focal / diag))).then_some(focal)
}

fn reject(path: &Path, why: impl Into<String>) -> Error {
    Error::Unreadable {
        photo: name(path),
        why: why.into(),
    }
}

fn check_cancel(cancel: Cancel<'_>) -> Result<(), Error> {
    if cancel.is_cancelled() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

fn allocate<T: Clone>(count: usize, value: T) -> Result<Vec<T>, Error> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|_| Error::Invalid("not enough memory for the panorama"))?;
    values.resize(count, value);
    Ok(values)
}

/// Stitch a single row in capture order. Each RAW is decoded at half size for
/// alignment and then at full size for the DNG. The input identities must also
/// be passed to the publisher, which checks them after staging the output.
pub fn stitch(
    inputs: &[FrameInput],
    options: &StitchOptions,
    progress: &dyn Fn(StitchStage, f32),
    cancel: Cancel<'_>,
) -> Result<Stitched, Error> {
    if !(2..=MAX_FRAMES).contains(&inputs.len()) {
        return Err(Error::Invalid("choose two to twelve overlapping RAWs"));
    }
    let mut owned = Vec::new();
    let mut cameras = Vec::new();
    let mut focal_lengths: Vec<f32> = Vec::new();
    let mut first: Option<Metadata> = None;
    // Read one frame at a time. Only the alignment proxies survive this pass.
    for (i, input) in inputs.iter().enumerate() {
        check_cancel(cancel)?;
        progress(StitchStage::Read(i), 0.35 * i as f32 / inputs.len() as f32);
        if inputs[..i]
            .iter()
            .any(|other| other.identity == input.identity)
        {
            return Err(reject(&input.path, "choose each source file once"));
        }
        let mut raw = photo::open(&input.path, &photo::LensProfiles::none())
            .map_err(|e| reject(&input.path, e.to_string()))?;
        let focal = camera_focal(&mut raw, &input.path).ok_or_else(|| {
            reject(
                &input.path,
                "panorama alignment needs a focal length recorded by the camera",
            )
        })?;
        if let Some(m) = &first
            && (m.make != raw.metadata.make
                || m.model != raw.metadata.model
                || m.width != raw.metadata.width
                || m.height != raw.metadata.height
                || m.flip != raw.metadata.flip
                || (focal / focal_lengths[0] - 1.0_f32).abs() > 0.035)
        {
            return Err(reject(
                &input.path,
                "use the same camera, focal length, size and orientation",
            ));
        }
        let exposure = |m: &Metadata| {
            (m.shutter > 0. && m.iso > 0. && m.aperture > 0.)
                .then(|| m.shutter * m.iso / m.aperture.powi(2))
        };
        if let Some((first, next)) = first
            .as_ref()
            .and_then(exposure)
            .zip(exposure(&raw.metadata))
            && (next / first).log2().abs() > 0.25
        {
            return Err(reject(&input.path, "use one exposure across the panorama"));
        }
        first.get_or_insert_with(|| raw.metadata.clone());
        let im = raw.develop(Decode::Half, cancel);
        check_cancel(cancel)?;
        let im = im.map_err(|e| reject(&input.path, e.to_string()))?;
        let view = View::new(
            &im.metadata,
            im.width,
            im.height,
            ImageFrame::new(&im),
            focal,
        )
        .ok_or_else(|| reject(&input.path, "the frame has no usable camera geometry"))?;
        let [w, h] = view.camera.size;
        let step = (w.max(h) as f32 / PROXY_EDGE as f32).max(1.);
        let size = [
            (w as f32 / step).round() as usize,
            (h as f32 / step).round() as usize,
        ];
        let camera = Camera::new(size, view.camera.focal / step)
            .ok_or_else(|| reject(&input.path, "the frame is too small to align"))?;
        let [pw, ph] = camera.size;
        let [cx, cy] = camera.centre();
        let [sx, sy] = view.camera.centre();
        let pixels = im.pixels.as_ref();
        let green = im.metadata.wb[1].max(f32::EPSILON);
        let proxy: Vec<f32> = (0..pw * ph)
            .into_par_iter()
            .map(|i| {
                let x = (i % pw) as f32 - cx;
                let y = (i / pw) as f32 - cy;
                let at = [x * step + sx, y * step + sy];
                let spread = (step - 1.) * 0.25;
                let offsets = [
                    [-spread, -spread],
                    [-spread, spread],
                    [spread, -spread],
                    [spread, spread],
                ];
                let value: f32 = offsets
                    .into_iter()
                    .map(|[dx, dy]| view.sample(pixels, [at[0] + dx, at[1] + dy])[1])
                    .sum();
                (value * 0.25 / green).max(0.0002).ln()
            })
            .collect();
        check_cancel(cancel)?;
        owned.push((camera, proxy));
        focal_lengths.push(focal);
        // Reconstruct the full-size active dimensions with the same framing.
        let frame = ImageFrame::for_metadata(&im.metadata);
        cameras.push(
            View::new(
                &im.metadata,
                im.metadata.width,
                im.metadata.height,
                frame,
                focal,
            )
            .ok_or_else(|| reject(&input.path, "the frame has no usable camera geometry"))?
            .camera,
        );
    }
    progress(StitchStage::Align, 0.35);
    let proxies: Vec<_> = owned
        .iter()
        .map(|(c, p)| Proxy::new(*c, p).expect("proxy dimensions"))
        .collect();
    let poses = align_row(&proxies, cancel).map_err(|e| match e {
        AlignError::Cancelled(_) => Error::Cancelled,
        AlignError::TooFew => Error::Invalid("choose two or more overlapping RAWs"),
        AlignError::NoOverlap(i) => reject(
            &inputs[i + 1].path,
            format!(
                "could not align with {}. Choose neighbouring photos with more overlap",
                name(&inputs[i].path)
            ),
        ),
    })?;
    let mut bounds = Vec::new();
    for (&camera, &pose) in cameras.iter().zip(&poses) {
        bounds.push(frame_bounds(camera, pose, options.projection)?);
    }
    let low: [f32; 2] =
        std::array::from_fn(|c| bounds.iter().map(|b| b[0][c]).fold(f32::INFINITY, f32::min));
    let high: [f32; 2] = std::array::from_fn(|c| {
        bounds
            .iter()
            .map(|b| b[1][c])
            .fold(f32::NEG_INFINITY, f32::max)
    });
    let focal = cameras[cameras.len() / 2].focal;
    let origin = low.map(|v| (v * focal).floor());
    let [w, h] = std::array::from_fn(|c| ((high[c] * focal).ceil() - origin[c]) as usize);
    let count = w
        .checked_mul(h)
        .filter(|&n| n > 0 && n <= MAX_PIXELS)
        .ok_or(Error::Invalid(
            "the panorama is too large; choose fewer frames",
        ))?;
    let mut pixels = allocate(count, [0.; 3])?;
    let mut weights = allocate(count, 0.)?;
    let mut reference = None;
    let projection = options.projection;
    let horizontal: Vec<_> = (0..w)
        .map(|x| ((x as f32 + 0.5 + origin[0]) / focal).sin_cos())
        .collect();
    for (i, (input, pose)) in inputs.iter().zip(poses).enumerate() {
        check_cancel(cancel)?;
        progress(
            StitchStage::Blend(i),
            0.4 + 0.5 * i as f32 / inputs.len() as f32,
        );
        let frame = decode(&input.path, options.demosaic, cancel)?;
        let image_frame = ImageFrame::for_metadata(&frame.metadata);
        let view = View::new(
            &frame.metadata,
            frame.width,
            frame.height,
            image_frame,
            focal_lengths[i],
        )
        .ok_or_else(|| reject(&input.path, "the frame has no usable camera geometry"))?;
        if view.camera.size != cameras[i].size {
            return Err(reject(
                &input.path,
                "the full-size RAW has different dimensions from the alignment frame",
            ));
        }
        if i == 0 {
            reference = Some(frame.metadata.clone());
        }
        let [[left, top], [right, bottom]] = bounds[i];
        let range = |a: f32, b: f32, c: usize, limit: usize| {
            let start = ((a * focal - origin[c]).floor() as usize).saturating_sub(1);
            let end = ((b * focal - origin[c]).ceil() as usize + 1).min(limit);
            start.min(end)..end
        };
        let ys = range(top, bottom, 1, h);
        let xs = range(left, right, 0, w);
        let [cw, ch] = view.camera.size.map(|n| n as f32);
        pixels[ys.start * w..ys.end * w]
            .par_chunks_mut(w)
            .zip(weights[ys.start * w..ys.end * w].par_chunks_mut(w))
            .enumerate()
            .for_each(|(y, (row, weights))| {
                if cancel.is_cancelled() {
                    return;
                }
                let v = ((y + ys.start) as f32 + 0.5 + origin[1]) / focal;
                let (sy, cy) = match projection {
                    Projection::Cylindrical => (v, 1.),
                    Projection::Spherical => v.sin_cos(),
                };
                for x in xs.clone() {
                    let (sx, cx) = horizontal[x];
                    let Some(at @ [u, v]) = pose.pixel(view.camera, [sx * cy, sy, cx * cy]) else {
                        continue;
                    };
                    let confidence = frame_confidence([u, v], [cw, ch]);
                    if confidence <= 0. {
                        continue;
                    }
                    blend(
                        &mut row[x],
                        &mut weights[x],
                        view.sample(&frame.pixels, at),
                        confidence,
                    );
                }
            });
    }
    check_cancel(cancel)?;
    let coverage: Vec<bool> = weights.iter().map(|&v| v > 0.).collect();
    let crop = options
        .auto_crop
        .then(|| crop::covered(&coverage, w as u32, [0, 0, w as u32, h as u32]))
        .flatten();
    drop(weights);
    pixels.par_iter_mut().for_each(|p| {
        *p = p.map(|v| v * WHITE as f32);
    });
    check_cancel(cancel)?;
    let mask: Vec<u8> = coverage
        .into_iter()
        .map(|covered| if covered { 255 } else { 0 })
        .collect();
    let m = reference.expect("at least two inputs");
    let exif = photo::camera_exif(&inputs[0].path);
    let baseline = f64::from(rawmakase_model::camera_profiles::reference::baseline_exposure(&m));
    let mut facts = facts(&m, &exif, &m, baseline, &options.software)?;
    facts.orientation = 1;
    facts.default_crop = None;
    progress(StitchStage::Encode, 0.9);
    let reduced = if w.max(h) > 2048 {
        let step = w.max(h).div_ceil(2048);
        let (small, coverage, size) = reduced_pixels(&pixels, &mask, [w, h], step);
        check_cancel(cancel)?;
        Some(encoded(
            &LinearImage {
                width: size[0] as u32,
                height: size[1] as u32,
                pixels: &small,
                coverage: Some(&coverage),
            },
            &facts,
            cancel,
        )?)
    } else {
        None
    };
    let dng = encoded(
        &LinearImage {
            width: w as u32,
            height: h as u32,
            pixels: &pixels,
            coverage: Some(&mask),
        },
        &facts,
        cancel,
    )?;
    Ok(Stitched {
        dng,
        size: [w as u32, h as u32],
        reduced,
        crop,
    })
}

/// Box average the covered pixels; transparent borders do not darken a box.
fn reduced_pixels(
    pixels: &[[f32; 3]],
    mask: &[u8],
    [w, h]: [usize; 2],
    step: usize,
) -> (Vec<[f32; 3]>, Vec<u8>, [usize; 2]) {
    let size = [w.div_ceil(step), h.div_ceil(step)];
    let (reduced, coverage) = (0..size[0] * size[1])
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % size[0] * step, i / size[0] * step);
            let (mut sum, mut count) = ([0.; 3], 0);
            for y in y..(y + step).min(h) {
                for j in y * w + x..y * w + (x + step).min(w) {
                    if mask[j] != 0 {
                        count += 1;
                        for (value, sample) in sum.iter_mut().zip(pixels[j]) {
                            *value += sample;
                        }
                    }
                }
            }
            let area = (x + step).min(w).saturating_sub(x) * (y + step).min(h).saturating_sub(y);
            let coverage = (count * 255 / area) as u8;
            (sum.map(|v| v / count.max(1) as f32), coverage)
        })
        .unzip();
    (reduced, coverage, size)
}

fn frame_bounds(
    camera: Camera,
    pose: Pose,
    projection: Projection,
) -> Result<[[f32; 2]; 2], Error> {
    let [w, h] = camera.size.map(|s| s as f32);
    let mut bounds = [[f32::INFINITY; 2], [f32::NEG_INFINITY; 2]];
    let centre = projection.project(pose.direction(camera, camera.centre()))[0];
    for i in 0..=64 {
        let t = i as f32 / 64.;
        for at in [
            [w * t - 0.5, -0.5],
            [w * t - 0.5, h - 0.5],
            [-0.5, h * t - 0.5],
            [w - 0.5, h * t - 0.5],
        ] {
            let point = projection.project(pose.direction(camera, at));
            if (point[0] - centre).abs() > std::f32::consts::PI
                || !point.into_iter().all(f32::is_finite)
            {
                return Err(Error::Invalid(
                    "the panorama wraps past the back of its projection",
                ));
            }
            for (i, p) in point.into_iter().enumerate() {
                bounds[0][i] = bounds[0][i].min(p);
                bounds[1][i] = bounds[1][i].max(p);
            }
        }
    }
    Ok(bounds)
}

fn frame_confidence([x, y]: [f32; 2], [w, h]: [f32; 2]) -> f32 {
    let horizontal = (x + 0.5).min(w - 0.5 - x);
    let vertical = (y + 0.5).min(h - 0.5 - y);
    // Favor the horizontal centre of the row, but lose confidence at all four edges.
    horizontal.min(2. * vertical).max(0.)
}

/// Prefer the frame nearer its horizontal centre and cross-fade only near
/// the handoff. Blending the whole overlap doubles detail when parallax or
/// a slightly imperfect fit puts that detail in two places.
fn blend(pixel: &mut [f32; 3], best: &mut f32, sample: [f32; 3], confidence: f32) {
    let alpha = if *best == 0. {
        1.
    } else {
        let t = (0.5 + (confidence - *best) / 64.).clamp(0., 1.);
        let t = t * t * (3. - 2. * t);
        let incoming = t * confidence.min(32.);
        incoming / (incoming + (1. - t) * best.min(32.))
    };
    for (p, v) in pixel.iter_mut().zip(sample) {
        *p += (v - *p) * alpha;
    }
    *best = best.max(confidence);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrored_exif_orientations_sample_the_upright_image() {
        let pixels = [[0.; 3], [1.; 3], [2.; 3], [3.; 3], [4.; 3], [5.; 3]];
        for (flip, size, first, last) in [
            (1, [3, 2], 2., 3.),
            (2, [3, 2], 3., 2.),
            (4, [2, 3], 0., 5.),
            (7, [2, 3], 5., 0.),
        ] {
            let m = Metadata {
                width: 3,
                height: 2,
                flip,
                ..Default::default()
            };
            let view = View::new(&m, 3, 2, ImageFrame::for_metadata(&m), 3.).unwrap();
            assert_eq!(view.camera.size, size);
            assert!((view.sample(&pixels, [0., 0.])[0] - first).abs() < 1e-6);
            let last_point = size.map(|d| (d - 1) as f32);
            assert!((view.sample(&pixels, last_point)[0] - last).abs() < 1e-6);
        }
    }

    #[test]
    fn reduced_preview_averages_covered_light_without_darkening_the_edge() {
        let (pixels, coverage, size) = reduced_pixels(
            &[[1.; 3], [3.; 3], [5.; 3], [2.; 3], [8.; 3], [0.; 3]],
            &[255, 0, 255, 255, 255, 0],
            [3, 2],
            2,
        );
        assert_eq!(size, [2, 1]);
        assert_eq!(pixels, [[11. / 3.; 3], [5.; 3]]);
        assert_eq!(coverage, [191, 127]);
    }

    #[test]
    fn a_frame_entering_the_overlap_through_its_top_edge_fades_in() {
        let size = [1000., 600.];
        let existing = frame_confidence([99.5, 300.], size);
        let (mut pixel, mut best) = ([0.2; 3], existing);
        blend(
            &mut pixel,
            &mut best,
            [0.8; 3],
            frame_confidence([299.5, 0.], size),
        );
        assert!(pixel[0] < 0.22, "first row jumps to {}", pixel[0]);
        blend(
            &mut pixel,
            &mut best,
            [0.8; 3],
            frame_confidence([299.5, 200.], size),
        );
        assert!((pixel[0] - 0.8).abs() < 1e-6);
    }

    #[test]
    fn blends_near_the_handoff_and_uses_one_frame_elsewhere() {
        let (mut pixel, mut best) = ([0.; 3], 0.);
        blend(&mut pixel, &mut best, [0.2; 3], 300.);
        blend(&mut pixel, &mut best, [0.8; 3], 100.);
        assert_eq!(pixel, [0.2; 3]);
        blend(&mut pixel, &mut best, [0.8; 3], 300.);
        assert_eq!(pixel, [0.5; 3]);
    }
}
