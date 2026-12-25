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
    /// Lateral CA was already applied before Color noise reduction on this image.
    pub(crate) ca_applied: bool,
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
            ca_applied: false,
        }
    }
    pub(crate) fn with_ca_applied(mut self, ca_applied: bool) -> Self {
        self.ca_applied = ca_applied;
        self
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
    /// Lateral CA was already applied before Color noise reduction on `image`.
    pub(crate) ca_applied: bool,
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
            ca_applied: self.ca_applied,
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
    let mut copy = preview_source(im.into(), max);
    if let Some(light) = im.hdr() {
        copy = if (copy.width, copy.height) == (im.width, im.height) {
            copy.shares_hdr(im)
        } else {
            let (w, h) = (copy.width, copy.height);
            let reduced = light.reduced(w, h, |p| {
                box_reduce_slice(p, light.width(), light.height(), w, h)
            });
            match reduced.and_then(|light| copy.clone().with_hdr(std::sync::Arc::new(light))) {
                Some(paired) => paired,
                None => unreachable!("a light reduced to its preview's size pairs with it"),
            }
        };
    }
    // If `im`'s own pixels are already highlight-recovered (a 2× AI Upscale
    // base or a dust-healed copy whose `recovered` shares the exact same buffer
    // with no patch differences), preserve that marker on the reduced copy so
    // non-idempotent RAW highlight reconstruction does not run a second time.
    if im
        .recovered
        .get()
        .is_some_and(|rec| im.pixels.shares_identical_buffer(&rec.pixels))
    {
        copy.pixels.share();
        let _ = copy.recovered.set(std::sync::Arc::new(copy.clone()));
    }
    copy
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
/// Builds both [`measurement_source`] (clipped to `clipped_max`) and
/// [`signed_measurement_source`] (signed to `signed_max`) in a single scan over
/// `im`'s rows while each source row is hot in cache, producing bit-identical
/// pixels to calling the two functions separately.
pub(crate) fn measurement_source_pair(
    im: Source,
    clipped_max: u32,
    signed_max: u32,
    file_correction: bool,
) -> (CameraImage, CameraImage) {
    let crop = crate::develop::local_tone::inner_crop_rect(im.image)
        .map(|[x0, y0, x1, y1]| (x0 as u32, y0 as u32, x1 as u32, y1 as u32));
    let (wa, ha) = measurement_size(im.width, im.height, clipped_max);
    let (wb, hb) = measurement_size(im.width, im.height, signed_max);
    if (wa, ha) == (im.width, im.height)
        || (wb, hb) == (im.width, im.height)
        || wa == 0
        || ha == 0
        || wb == 0
        || hb == 0
        || ha > im.height
        || hb > im.height
    {
        return (
            measurement_source(im, clipped_max, file_correction),
            signed_measurement_source(im, signed_max, file_correction),
        );
    }
    let (pixels_a, pixels_b) =
        box_reduce_pixels_pair(&im.image.pixels, im.width, im.height, wa, ha, wb, hb, crop);
    let make = |width, height, pixels: Vec<[f32; 3]>| CameraImage {
        recovered: Default::default(),
        width,
        height,
        pixels: pixels.into(),
        metadata: im.metadata.clone(),
        fast: im.fast,
        scale_factor: im.scale_factor,
        scale_clipped: im.scale_clipped,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    (
        finish_measurement_source(make(wa, ha, pixels_a), file_correction),
        finish_measurement_source(make(wb, hb, pixels_b), file_correction),
    )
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
    let (w, h) = measurement_size(im.width, im.height, max);
    // When `clip_black` is true, clip negative demosaiced noise samples with
    // `clip_at_black` before box reduction so `PhotoMeasures::dark`, `default_black`,
    // and the local-tone measurement copy stay calibrated to non-negative shadow levels
    // without introducing color bias.
    let pixels = if clip_black {
        reduce_or_copy_pixels::<true>(&im.image.pixels, im.width, im.height, w, h, crop)
    } else {
        reduce_or_copy_pixels::<false>(&im.image.pixels, im.width, im.height, w, h, crop)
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
        let width = im.width as usize;
        let has_negative = (0..im.height as usize)
            .into_par_iter()
            .map_init(Vec::new, |scratch, y| {
                let start = y * width;
                let row = im.image.pixels.read_range(start..start + width, scratch);
                row.iter().any(|p| p[0] < 0. || p[1] < 0. || p[2] < 0.)
            })
            .any(|neg| neg);
        if !has_negative {
            return im.image.clone();
        }
        let pixels = copy_clamped_rows::<true>(&im.image.pixels, im.width, im.height, None);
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
    let pixels = box_reduce_pixels::<true>(&im.image.pixels, im.width, im.height, w, h, None);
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
#[inline]
fn maybe_clip<const CLIP_BLACK: bool>(p: [f32; 3]) -> [f32; 3] {
    if CLIP_BLACK {
        crate::develop::color_noise::clip_at_black(p)
    } else {
        p
    }
}
fn reduce_or_copy_pixels<const CLIP_BLACK: bool>(
    pixels: &crate::camera_data::Pixels,
    width: u32,
    height: u32,
    w: u32,
    h: u32,
    crop: Option<(u32, u32, u32, u32)>,
) -> Vec<[f32; 3]> {
    if (w, h) == (width, height) {
        copy_clamped_rows::<CLIP_BLACK>(pixels, width, height, crop)
    } else {
        box_reduce_pixels::<CLIP_BLACK>(pixels, width, height, w, h, crop)
    }
}
fn copy_clamped_rows<const CLIP_BLACK: bool>(
    pixels: &crate::camera_data::Pixels,
    width: u32,
    height: u32,
    crop: Option<(u32, u32, u32, u32)>,
) -> Vec<[f32; 3]> {
    let (cx0, cy0, cx1, cy1) = crop.unwrap_or((0, 0, width, height));
    let mut out = vec![[0.; 3]; width as usize * height as usize];
    if width == 0 || height == 0 {
        return out;
    }
    let stride = width as usize;
    out.par_chunks_exact_mut(stride)
        .enumerate()
        .for_each_init(Vec::new, |scratch, (y, dst)| {
            let src_y = (y as u32).clamp(cy0, cy1 - 1) as usize;
            let row_start = src_y * stride + cx0 as usize;
            let row_end = src_y * stride + cx1 as usize;
            let src = pixels.read_range(row_start..row_end, scratch);
            if cx0 == 0 && cx1 == width {
                for (d, &p) in dst.iter_mut().zip(src) {
                    *d = maybe_clip::<CLIP_BLACK>(p);
                }
            } else {
                let left = maybe_clip::<CLIP_BLACK>(src[0]);
                for d in &mut dst[..cx0 as usize] {
                    *d = left;
                }
                for (d, &p) in dst[cx0 as usize..cx1 as usize].iter_mut().zip(src) {
                    *d = maybe_clip::<CLIP_BLACK>(p);
                }
                let right = maybe_clip::<CLIP_BLACK>(*src.last().unwrap());
                for d in &mut dst[cx1 as usize..] {
                    *d = right;
                }
            }
        });
    out
}
#[inline]
fn accumulate_row<const CLIP_BLACK: bool>(
    out_row: &mut [[f32; 3]],
    x_bounds: &[(u32, u32)],
    src: &[[f32; 3]],
    cx0: u32,
    cx1: u32,
) {
    for (out, &(x0, x1)) in out_row.iter_mut().zip(x_bounds) {
        if x0 >= cx0 && x1 <= cx1 {
            let slice = &src[(x0 - cx0) as usize..(x1 - cx0) as usize];
            for &p in slice {
                let p = maybe_clip::<CLIP_BLACK>(p);
                out[0] += p[0];
                out[1] += p[1];
                out[2] += p[2];
            }
        } else {
            for xx in x0..x1 {
                let p = maybe_clip::<CLIP_BLACK>(src[(xx.clamp(cx0, cx1 - 1) - cx0) as usize]);
                out[0] += p[0];
                out[1] += p[1];
                out[2] += p[2];
            }
        }
    }
}
/// A `width` × `height` contiguous slice reduced to `w` × `h` by box integration.
pub(crate) fn box_reduce_slice(
    src: &[[f32; 3]],
    width: u32,
    height: u32,
    w: u32,
    h: u32,
) -> Vec<[f32; 3]> {
    let x_bounds: Vec<(u32, u32)> = (0..w)
        .map(|x| {
            let x0 = x * width / w;
            let x1 = ((x + 1) * width / w).max(x0 + 1);
            (x0, x1)
        })
        .collect();
    let mut pixels = vec![[0.; 3]; w as usize * h as usize];
    if w == 0 || h == 0 {
        return pixels;
    }
    let stride = width as usize;
    pixels
        .par_chunks_exact_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let y = y as u32;
            let y0 = y * height / h;
            let y1 = ((y + 1) * height / h).max(y0 + 1);
            let rows = y1 - y0;
            for yy in y0..y1 {
                let base = yy as usize * stride;
                let src_row = &src[base..base + stride];
                accumulate_row::<false>(row, &x_bounds, src_row, 0, width);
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
/// A `width` × `height` [`Pixels`](crate::camera_data::Pixels) reduced to `w` × `h`
/// by box integration, reading each source row once through
/// [`Pixels::read_range`](crate::camera_data::Pixels::read_range) and applying any
/// inner-crop clamp per row.
fn box_reduce_pixels<const CLIP_BLACK: bool>(
    src: &crate::camera_data::Pixels,
    width: u32,
    height: u32,
    w: u32,
    h: u32,
    crop: Option<(u32, u32, u32, u32)>,
) -> Vec<[f32; 3]> {
    let x_bounds: Vec<(u32, u32)> = (0..w)
        .map(|x| {
            let x0 = x * width / w;
            let x1 = ((x + 1) * width / w).max(x0 + 1);
            (x0, x1)
        })
        .collect();
    let mut pixels = vec![[0.; 3]; w as usize * h as usize];
    if w == 0 || h == 0 {
        return pixels;
    }
    let (cx0, cy0, cx1, cy1) = crop.unwrap_or((0, 0, width, height));
    let stride = width as usize;
    // Process output rows in parallel, scanning each source row linearly once so
    // the full-resolution input stays sequential in cache while preserving the exact
    // row-major accumulation order per output pixel.
    pixels
        .par_chunks_exact_mut(w as usize)
        .enumerate()
        .for_each_init(Vec::new, |scratch, (y, row)| {
            let y = y as u32;
            let y0 = y * height / h;
            let y1 = ((y + 1) * height / h).max(y0 + 1);
            let rows = y1 - y0;
            for yy in y0..y1 {
                let src_y = yy.clamp(cy0, cy1 - 1) as usize;
                let start = src_y * stride + cx0 as usize;
                let end = src_y * stride + cx1 as usize;
                let src_row = src.read_range(start..end, scratch);
                accumulate_row::<CLIP_BLACK>(row, &x_bounds, src_row, cx0, cx1);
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
/// Reduces `src` (`width` × `height`) simultaneously to `wa` × `ha` (clipped with
/// `clip_at_black`) and `wb` × `hb` (unclipped signed) in one scan over each
/// source row, preserving the exact per-pixel row-major accumulation order of
/// two separate [`box_reduce_pixels`] calls.
#[allow(clippy::too_many_arguments)]
fn box_reduce_pixels_pair(
    src: &crate::camera_data::Pixels,
    width: u32,
    height: u32,
    wa: u32,
    ha: u32,
    wb: u32,
    hb: u32,
    crop: Option<(u32, u32, u32, u32)>,
) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
    let bounds = |out_dim: u32, src_dim: u32| -> Vec<(u32, u32)> {
        (0..out_dim)
            .map(|i| {
                let b0 = i * src_dim / out_dim;
                let b1 = ((i + 1) * src_dim / out_dim).max(b0 + 1);
                (b0, b1)
            })
            .collect()
    };
    let x_bounds_a = bounds(wa, width);
    let x_bounds_b = bounds(wb, width);
    let y_bounds_a = |y: u32| {
        let y0 = y * height / ha;
        let y1 = ((y + 1) * height / ha).max(y0 + 1);
        (y0, y1)
    };
    let y_bounds_b = |y: u32| {
        let y0 = y * height / hb;
        let y1 = ((y + 1) * height / hb).max(y0 + 1);
        (y0, y1)
    };
    let (cx0, cy0, cx1, cy1) = crop.unwrap_or((0, 0, width, height));
    let stride = width as usize;
    let mut pixels_a = vec![[0.; 3]; wa as usize * ha as usize];
    let mut pixels_b = vec![[0.; 3]; wb as usize * hb as usize];
    let chunks = rayon::current_num_threads().clamp(1, hb as usize);
    let mut rem_a = pixels_a.as_mut_slice();
    let mut rem_b = pixels_b.as_mut_slice();
    let mut next_ya = 0u32;
    let mut tasks = Vec::with_capacity(chunks);
    let mut straddling = Vec::new();
    for c in 0..chunks {
        let yb0 = (c * hb as usize / chunks) as u32;
        let yb1 = ((c + 1) * hb as usize / chunks) as u32;
        let (chunk_b, rest_b) = rem_b.split_at_mut((yb1 - yb0) as usize * wb as usize);
        rem_b = rest_b;
        let sy0 = y_bounds_b(yb0).0;
        let sy1 = y_bounds_b(yb1 - 1).1;
        while next_ya < ha && y_bounds_a(next_ya).0 < sy0 {
            let (row_a, rest_a) = rem_a.split_at_mut(wa as usize);
            rem_a = rest_a;
            straddling.push((next_ya, row_a));
            next_ya += 1;
        }
        let ya_start = next_ya;
        while next_ya < ha && y_bounds_a(next_ya).1 <= sy1 {
            next_ya += 1;
        }
        let ya_end = next_ya;
        let (chunk_a, rest_a) = rem_a.split_at_mut((ya_end - ya_start) as usize * wa as usize);
        rem_a = rest_a;
        tasks.push((yb0, yb1, chunk_b, ya_start, ya_end, chunk_a));
    }
    while next_ya < ha {
        let (row_a, rest_a) = rem_a.split_at_mut(wa as usize);
        rem_a = rest_a;
        straddling.push((next_ya, row_a));
        next_ya += 1;
    }
    debug_assert!(rem_a.is_empty() && rem_b.is_empty());
    let normalize = |row: &mut [[f32; 3]], x_bounds: &[(u32, u32)], rows: u32| {
        for (out, &(x0, x1)) in row.iter_mut().zip(x_bounds) {
            let n = ((x1 - x0) * rows) as f32;
            out[0] /= n;
            out[1] /= n;
            out[2] /= n;
        }
    };
    tasks.into_par_iter().for_each_init(
        Vec::new,
        |scratch, (yb0, yb1, chunk_b, ya_start, ya_end, chunk_a)| {
            let mut cur_ya = ya_start;
            for yb in yb0..yb1 {
                let b_idx = (yb - yb0) as usize * wb as usize;
                let out_b = &mut chunk_b[b_idx..b_idx + wb as usize];
                let (by0, by1) = y_bounds_b(yb);
                for yy in by0..by1 {
                    let src_y = yy.clamp(cy0, cy1 - 1) as usize;
                    let start = src_y * stride + cx0 as usize;
                    let end = src_y * stride + cx1 as usize;
                    let src_row = src.read_range(start..end, scratch);
                    accumulate_row::<false>(out_b, &x_bounds_b, src_row, cx0, cx1);
                    if cur_ya < ya_end {
                        let (ay0, ay1) = y_bounds_a(cur_ya);
                        if yy >= ay0 && yy < ay1 {
                            let a_idx = (cur_ya - ya_start) as usize * wa as usize;
                            let out_a = &mut chunk_a[a_idx..a_idx + wa as usize];
                            accumulate_row::<true>(out_a, &x_bounds_a, src_row, cx0, cx1);
                            if yy + 1 == ay1 {
                                normalize(out_a, &x_bounds_a, ay1 - ay0);
                                cur_ya += 1;
                            }
                        }
                    }
                }
                normalize(out_b, &x_bounds_b, by1 - by0);
            }
        },
    );
    straddling
        .into_par_iter()
        .for_each_init(Vec::new, |scratch, (ya, out_a)| {
            let (ay0, ay1) = y_bounds_a(ya);
            for yy in ay0..ay1 {
                let src_y = yy.clamp(cy0, cy1 - 1) as usize;
                let start = src_y * stride + cx0 as usize;
                let end = src_y * stride + cx1 as usize;
                let src_row = src.read_range(start..end, scratch);
                accumulate_row::<true>(out_a, &x_bounds_a, src_row, cx0, cx1);
            }
            normalize(out_a, &x_bounds_a, ay1 - ay0);
        });
    (pixels_a, pixels_b)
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
