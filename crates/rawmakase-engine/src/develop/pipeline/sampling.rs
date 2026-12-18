//! Sampling the camera image: the source, previews and footprint sampling.
use super::*;

/// The crop and aspect constraint a render measures a converted negative inside when
/// the view itself is rendered uncropped (such as in the Crop tool), so a cropped-out
/// film holder does not shift tone while adjusting the crop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeasureCrop {
    pub crop: [f32; 4],
    pub constrain_crop: bool,
}

/// Camera pixels as the pipeline samples them, with the copies the photo is measured on.
#[derive(Clone, Copy)]
pub(crate) struct Source<'a> {
    pub(super) image: &'a CameraImage,
    /// The image before the measured Texture, which the photo's measures leave out.
    pub(crate) untextured: Option<&'a CameraImage>,
    /// The photo's measurement copy (see [`Toned::measured`]).
    pub(crate) measured: Option<&'a std::sync::Arc<CameraImage>>,
    /// Its copy without retouching (see [`Toned::unretouched`]).
    pub(crate) unretouched: Option<&'a std::sync::Arc<CameraImage>>,
    /// The full-resolution photo box-reduced to `scene_tone::MAX_EDGE` (128 px) without
    /// `clip_at_black` and before noise reduction or retouching, so high-ISO zero-mean
    /// shadow read noise averages cleanly instead of rectifying upward when measuring
    /// Camera Raw's Contrast pivot.
    pub(crate) signed_measured: Option<&'a std::sync::Arc<CameraImage>>,
    /// Where the measures of that copy are kept (see [`Toned::measures`]).
    pub(crate) measures: Option<&'a crate::develop::stage_cache::MeasuresCache>,
    /// Crop override for negative measurements while displaying the uncropped frame.
    pub(crate) measure_crop: Option<MeasureCrop>,
}
impl<'a> Source<'a> {
    pub(crate) fn new(image: &'a CameraImage) -> Self {
        Self {
            image,
            untextured: None,
            measured: None,
            unretouched: None,
            signed_measured: None,
            measures: None,
            measure_crop: None,
        }
    }
    pub(super) fn px(&self, i: usize) -> [f32; 3] {
        self.image.pixels[i]
    }
}
impl std::ops::Deref for Source<'_> {
    type Target = CameraImage;
    fn deref(&self) -> &CameraImage {
        self.image
    }
}
impl<'a> From<&'a CameraImage> for Source<'a> {
    fn from(image: &'a CameraImage) -> Self {
        Self::new(image)
    }
}
/// A camera image and its copies, as the pixel stages take them.
pub(crate) struct Toned {
    pub(crate) image: std::sync::Arc<CameraImage>,
    /// The image's size relative to the full-resolution photo.
    pub(crate) scale: f32,
    /// `image` before the measured Texture, when it has it.
    pub(crate) untextured: Option<std::sync::Arc<CameraImage>>,
    /// The full-resolution photo (recovered and retouched, without Texture and Clarity)
    /// reduced for measuring it, whatever resolution `image` has, so Fit previews,
    /// regions and exports measure the same pixels.
    pub(crate) measured: Option<std::sync::Arc<CameraImage>>,
    /// `measured` without red eye corrections and spot removal (the same copy without
    /// them), for the photo's darkest level (`PhotoMeasures::dark`).
    pub(crate) unretouched: Option<std::sync::Arc<CameraImage>>,
    /// The signed (unclipped) `MAX_EDGE` measurement copy for Contrast pivot measurement
    /// (see [`Source::signed_measured`]).
    pub(crate) signed_measured: Option<std::sync::Arc<CameraImage>>,
    /// The stage cache's measures of `measured`, so slider edits that do not change
    /// them reuse them; without it each render measures the photo.
    pub(crate) measures: Option<std::sync::Arc<crate::develop::stage_cache::MeasuresCache>>,
    /// Crop override for negative measurements while displaying the uncropped frame.
    pub(crate) measure_crop: Option<MeasureCrop>,
}
impl Toned {
    pub(crate) fn source(&self) -> Source<'_> {
        Source {
            untextured: self.untextured.as_deref(),
            measured: self.measured.as_ref(),
            unretouched: self.unretouched.as_ref(),
            signed_measured: self.signed_measured.as_ref(),
            measures: self.measures.as_deref(),
            measure_crop: self.measure_crop,
            ..Source::new(&self.image)
        }
    }
}
pub(super) fn sample(im: Source, x: f32, y: f32) -> [f32; 3] {
    let x = x.clamp(0., (im.width - 1) as f32);
    let y = y.clamp(0., (im.height - 1) as f32);
    let ix = x as u32;
    let iy = y as u32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let at =
        |x: u32, y: u32| im.px((y.min(im.height - 1) * im.width + x.min(im.width - 1)) as usize);
    let (a, b, c, d) = (
        at(ix, iy),
        at(ix + 1, iy),
        at(ix, iy + 1),
        at(ix + 1, iy + 1),
    );
    std::array::from_fn(|i| {
        (a[i] * (1. - fx) + b[i] * fx) * (1. - fy) + (c[i] * (1. - fx) + d[i] * fx) * fy
    })
}
/// The photo reduced to `max` for previews. An HDR file's light is reduced with it,
/// over the same footprints, or shared when the photo is small enough already: the
/// one derived image that keeps it (docs/records/hdr-stage4-design.md).
pub fn preview(im: &CameraImage, max: u32) -> CameraImage {
    let copy = preview_source(im.into(), max);
    let Some(light) = im.hdr() else {
        return copy;
    };
    if (copy.width, copy.height) == (im.width, im.height) {
        return copy.shares_hdr(im);
    }
    let (w, h) = (copy.width, copy.height);
    let reduced = light.reduced(w, h, |p| {
        box_reduce(light.width(), light.height(), w, h, |i| p[i])
    });
    match reduced.and_then(|light| copy.clone().with_hdr(std::sync::Arc::new(light))) {
        Some(paired) => paired,
        None => unreachable!("a light reduced to its preview's size pairs with it"),
    }
}
/// The photo reduced to `max` for measuring it. A DNG's OpcodeList3 GainMap (its lens
/// shading) and FixVignetteRadial are part of the photo as Camera Raw measures it, so
/// the copy carries them in full: the scene tone stage's measures, the haze and the
/// Shadows/Highlights and Clarity maps read the shading the render corrects. (The
/// render applies them at the lens Vignetting amount and with the built-in correction
/// on; the copy, kept per image, does not follow either.) Other vignetting, a camera
/// maker's own table or an OpcodeList2 opcode, is not on the copy.
///
/// With `file_correction` false (the edit turned the file's own correction off and
/// nothing replaces it, [`Recipe::file_lens_correction_left_out`]) the copy is the
/// photo without any of it: no shading and no clamp of the corners its distortion
/// would leave out of frame.
pub(crate) fn measurement_source(im: Source, max: u32, file_correction: bool) -> CameraImage {
    finish_measurement_source(crop_clamped_preview(im, max), file_correction)
}
/// As [`measurement_source`], but integrates signed below-black demosaiced noise samples
/// without `clip_at_black` so zero-mean shadow noise averages out before measuring
/// Camera Raw's Contrast pivot.
pub(crate) fn signed_measurement_source(
    im: Source,
    max: u32,
    file_correction: bool,
) -> CameraImage {
    finish_measurement_source(crop_clamped_preview_mode(im, max, false), file_correction)
}
/// Dimensions of [`crop_clamped_preview`] for a `width` × `height` image reduced to `max`.
pub(crate) fn measurement_size(width: u32, height: u32, max: u32) -> (u32, u32) {
    if max == 0 || width == 0 || height == 0 || width.max(height) <= max {
        (width, height)
    } else {
        let scale = max as f32 / width.max(height) as f32;
        (
            ((width as f32 * scale).round() as u32).max(1),
            ((height as f32 * scale).round() as u32).max(1),
        )
    }
}
/// Applies the lens shading and distortion-corner clamping tail of [`measurement_source`]
/// to an already box-reduced measurement copy.
pub(crate) fn finish_measurement_source(
    mut copy: CameraImage,
    file_correction: bool,
) -> CameraImage {
    let lens = (copy.metadata.lens.as_ref()).filter(|l| file_correction || !l.default_on);
    let grid = lens.and_then(|l| l.gain_map.clone());
    let radial = lens
        .filter(|l| l.vignetting_measured)
        .and_then(|l| Some((l.vignetting.clone()?, l.centre)));
    if grid.is_some() || radial.is_some() {
        let (w, h) = (copy.width as usize, copy.height as usize);
        let (width, height) = (w as f32, h as f32);
        // Radius 1 is the half diagonal, from the correction's optical centre, as
        // [`VignetteField`] has it.
        let half = width.hypot(height) * 0.5;
        copy.pixels.par_iter_mut().enumerate().for_each(|(i, p)| {
            let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            let mut gain = (grid.as_ref()).map_or([1.; 3], |g| g.gain(y / height, x / width));
            if let Some((table, [cx, cy])) = &radial {
                let lift = table.eval((x - cx * width).hypot(y - cy * height) / half);
                gain = gain.map(|g| g * lift);
            }
            (0..3).for_each(|c| p[c] *= gain[c]);
        });
    }
    // Cameras with built-in barrel-distortion correction can leave optical black corners
    // outside the corrected default crop (e.g. Panasonic FZ1000 II). Clamp genuinely dark
    // out-of-frame corner cells (>3 stops darker than the rectified boundary) to the
    // nearest valid boundary pixel so black optical vignetting does not drag down the
    // dark floor while illuminated outer borders and Sony aspect-crop margins stay intact.
    if copy.width > 1
        && copy.height > 1
        && file_correction
        && copy
            .metadata
            .lens
            .as_ref()
            .is_some_and(|l| l.default_on && l.distortion.is_some())
    {
        let orig = copy.clone();
        if let Some(lens_map) = crate::develop::image_space::LensMap::builtin_default(&orig) {
            let inset = crate::model::image_frame::ImageFrame::new(&orig).inset;
            let [x0, y0, x1, y1] =
                if inset.iter().all(|v| v.is_finite()) && inset[2] > 0. && inset[3] > 0. {
                    let (w, h) = (orig.width as f32, orig.height as f32);
                    [
                        inset[0] * w,
                        inset[1] * h,
                        (inset[0] + inset[2]) * w,
                        (inset[1] + inset[3]) * h,
                    ]
                } else {
                    [0., 0., orig.width as f32, orig.height as f32]
                };
            let (min_x, max_x) = (x0, (x1 - 1.).max(x0));
            let (min_y, max_y) = (y0, (y1 - 1.).max(y0));
            let w = copy.width as usize;
            let src = Source::new(&orig);
            let peak = |c: [f32; 3]| c[0].max(c[1]).max(c[2]);
            copy.pixels.par_iter_mut().enumerate().for_each(|(i, p)| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let [cx, cy] = lens_map.inverse(x, y);
                if cx + 0.5 < x0 || cx + 0.5 > x1 || cy + 0.5 < y0 || cy + 0.5 > y1 {
                    let [sx, sy] = lens_map.forward(cx.clamp(min_x, max_x), cy.clamp(min_y, max_y));
                    let edge = sample(src, sx, sy);
                    if peak(*p) < 0.125 * peak(edge) {
                        *p = edge;
                    }
                }
            });
        }
    }
    copy
}
/// Reduces `im` to `max` for measuring it, clamping any pixels outside the camera's
/// default crop (`ImageFrame::inset`, e.g. optical-black sensor margins on Sony A7R VI)
/// to the nearest active pixel before box integration so out-of-crop borders do not
/// bleed black into the copy or drag down `PhotoMeasures::dark` and the tone histogram.
fn crop_clamped_preview(im: Source, max: u32) -> CameraImage {
    crop_clamped_preview_mode(im, max, true)
}
fn crop_clamped_preview_mode(im: Source, max: u32, clip_black: bool) -> CameraImage {
    let crop = crate::develop::local_tone::inner_crop_rect(im.image)
        .map(|[x0, y0, x1, y1]| (x0 as u32, y0 as u32, x1 as u32, y1 as u32));
    // When `clip_black` is true, clip negative demosaiced noise samples with
    // `clip_at_black` before box reduction so `PhotoMeasures::dark`, `default_black`,
    // and the local-tone measurement copy stay calibrated to non-negative shadow levels
    // without introducing color bias.
    let read = |i: usize| {
        let p = match crop {
            Some((x0, y0, x1, y1)) => {
                let x = (i as u32 % im.width).clamp(x0, x1 - 1);
                let y = (i as u32 / im.width).clamp(y0, y1 - 1);
                im.px((y * im.width + x) as usize)
            }
            None => im.px(i),
        };
        if clip_black {
            crate::develop::color_noise::clip_at_black(p)
        } else {
            p
        }
    };
    let (w, h) = measurement_size(im.width, im.height, max);
    let pixels = if (w, h) == (im.width, im.height) {
        (0..(w * h) as usize).into_par_iter().map(read).collect()
    } else {
        box_reduce(im.width, im.height, w, h, read)
    };
    CameraImage {
        recovered: Default::default(),
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata: im.metadata.clone(),
        fast: im.fast,
        scale_factor: im.scale_factor,
        scale_clipped: im.scale_clipped,
        hdr: Default::default(),
        infrared: Default::default(),
    }
}
pub(crate) fn preview_source(im: Source, max: u32) -> CameraImage {
    // Clip signed below-black noise before box reduction (and on already-small
    // images) so previews and Auto copies keep full-resolution shadow brightness
    // consistently at every size without magenta bias.
    let (w, h) = measurement_size(im.width, im.height, max);
    if (w, h) == (im.width, im.height) {
        let len = (im.width * im.height) as usize;
        if !(0..len).into_par_iter().any(|i| {
            let p = im.px(i);
            p[0] < 0. || p[1] < 0. || p[2] < 0.
        }) {
            return im.image.clone();
        }
        let pixels: Vec<[f32; 3]> = (0..len)
            .into_par_iter()
            .map(|i| crate::develop::color_noise::clip_at_black(im.px(i)))
            .collect();
        return CameraImage {
            recovered: Default::default(),
            width: im.width,
            height: im.height,
            pixels: pixels.into(),
            metadata: im.metadata.clone(),
            fast: im.fast,
            scale_factor: im.scale_factor,
            scale_clipped: im.scale_clipped,
            hdr: Default::default(),
            infrared: Default::default(),
        };
    }
    let pixels = box_reduce(im.width, im.height, w, h, |i| {
        crate::develop::color_noise::clip_at_black(im.px(i))
    });
    CameraImage {
        recovered: Default::default(),
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata: im.metadata.clone(),
        fast: im.fast,
        scale_factor: im.scale_factor,
        scale_clipped: im.scale_clipped,
        hdr: Default::default(),
        infrared: Default::default(),
    }
}
/// A `width` × `height` image whose pixel `i` is `px(i)` reduced to `w` × `h` by box
/// integration, which keeps fine detail from aliasing.
pub(crate) fn box_reduce(
    width: u32,
    height: u32,
    w: u32,
    h: u32,
    px: impl Fn(usize) -> [f32; 3] + Sync,
) -> Vec<[f32; 3]> {
    let x_bounds: Vec<(u32, u32)> = (0..w)
        .map(|x| {
            let x0 = x * width / w;
            let x1 = ((x + 1) * width / w).max(x0 + 1);
            (x0, x1)
        })
        .collect();
    let mut pixels = vec![[0.; 3]; w as usize * h as usize];
    // Process output rows in parallel, scanning each source row linearly once so
    // the full-resolution input stays sequential in cache while preserving the exact
    // row-major accumulation order per output pixel.
    pixels
        .par_chunks_exact_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let y = y as u32;
            let y0 = y * height / h;
            let y1 = ((y + 1) * height / h).max(y0 + 1);
            let rows = y1 - y0;
            for yy in y0..y1 {
                let base = (yy * width) as usize;
                for (out, &(x0, x1)) in row.iter_mut().zip(&x_bounds) {
                    for xx in x0..x1 {
                        let p = px(base + xx as usize);
                        out[0] += p[0];
                        out[1] += p[1];
                        out[2] += p[2];
                    }
                }
            }
            for (out, &(x0, x1)) in row.iter_mut().zip(&x_bounds) {
                let n = ((x1 - x0) * rows) as f32;
                out[0] /= n;
                out[1] /= n;
                out[2] /= n;
            }
        });
    pixels
}

/// A detail sample averaged over an output pixel's footprint: four taps at ±`spread`
/// source pixels, which with bilinear sampling approximate a box filter.
pub(super) fn footprint_sample(im: Source, x: f32, y: f32, spread: f32) -> [f32; 3] {
    if spread == 0. {
        return sample(im, x, y);
    }
    let mut sum = [0.; 3];
    for (dx, dy) in [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
        let p = sample(im, x + dx * spread, y + dy * spread);
        for c in 0..3 {
            sum[c] += p[c] * 0.25;
        }
    }
    sum
}
/// Tap offset for [`footprint_sample`] when one output pixel covers `footprint`
/// source pixels: the four taps add the variance a box of that width has beyond a
/// single bilinear sample's.
pub(crate) fn footprint_spread(footprint: f32) -> f32 {
    (footprint * footprint / 12. - 1. / 6.).max(0.).sqrt()
}
