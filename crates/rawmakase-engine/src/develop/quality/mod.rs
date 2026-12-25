//! Full-resolution detail processing shared by Fit, 100% regions and exports.
use crate::develop::masks::{MaskWeights, local::slot};
use crate::develop::sharpening::Sharpener;
use crate::develop::{
    pipeline::Toned,
    preview_renderer::Stages,
    stage_cache::{StageCache, TextureKey},
};
use crate::rendered::Rendered;
use crate::{
    camera_data::CameraImage,
    develop::{self, Geometry},
    model::{recipe::Recipe, valid::ValidRecipe},
};
use anyhow::{Result, ensure};
use rawmakase_cancel::Cancel;
use rayon::prelude::*;
use std::sync::Arc;

fn check_cancel(cancel: Cancel<'_>) -> Result<()> {
    cancel.check("Render superseded")?;
    Ok(())
}

pub fn fit_edge(width: u32, height: u32, viewport: [u32; 2]) -> u32 {
    let scale = (viewport[0].max(1) as f64 / width as f64)
        .min(viewport[1].max(1) as f64 / height as f64)
        .min(1.);
    ((width.max(height) as f64 * scale).round() as u32).max(1)
}
/// The size in pixels of a Fit render of a `width` × `height` photo in a view
/// `viewport` pixels in size, rounded as the render rounds it, so a view can draw
/// the render one texel to one screen pixel.
pub fn fit_size(width: u32, height: u32, viewport: [u32; 2]) -> (u32, u32) {
    output_size(width, height, fit_edge(width, height, viewport))
}
/// The size a preview render of `image` with `recipe` comes out at, its long
/// edge at most `max_edge` (0 for full size): the recipe checked and resolved
/// for the photo as the render resolves it (a panel switched off included),
/// then scaled and rounded as its Fit is.
pub fn rendered_size(image: &CameraImage, recipe: &Recipe, max_edge: u32) -> Result<(u32, u32)> {
    rendered_size_with_ai(image, recipe, None, max_edge)
}
/// [`rendered_size`] accounting for an active 2× AI Upscale source when provided.
pub fn rendered_size_with_ai(
    image: &CameraImage,
    recipe: &Recipe,
    ai: Option<&crate::develop::AiSource>,
    max_edge: u32,
) -> Result<(u32, u32)> {
    let (image, _) = crate::develop::effective_base(image, recipe, ai);
    let checked = recipe.checked()?;
    let full = resolve(image, &checked).geometry;
    Ok(output_size(full.width, full.height, max_edge))
}

pub(crate) fn output_size(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    if max_edge == 0 || width.max(height) <= max_edge {
        return (width, height);
    }
    let scale = max_edge as f64 / width.max(height) as f64;
    (
        (width as f64 * scale).round().max(1.) as u32,
        (height as f64 * scale).round().max(1.) as u32,
    )
}
/// `out` box-reduced to fit within `max_edge` (its size by [`output_size`]), each
/// pixel the mean of the pixels it covers, clamped to 0–1 first: what the GPU's
/// `reduce.wgsl` makes of a presented frame, which holds 8-bit display values, so
/// the vectorscope's copy is the same whichever renders the frame.
pub fn reduced(out: &Rendered, max_edge: u32) -> Rendered {
    let (w, h) = output_size(out.width, out.height, max_edge);
    let (fw, fh) = (out.width as usize, out.height as usize);
    let pixels = (0..h as usize)
        .flat_map(|y| (0..w as usize).map(move |x| (x, y)))
        .map(|(x, y)| {
            let span = |i: usize, from: usize, to: usize| {
                let a = i * from / to;
                (a, ((i + 1) * from / to).max(a + 1))
            };
            let ((x0, x1), (y0, y1)) = (span(x, fw, w as usize), span(y, fh, h as usize));
            let mut sum = [0f32; 3];
            for row in y0..y1 {
                for p in &out.pixels[row * fw + x0..row * fw + x1] {
                    for c in 0..3 {
                        sum[c] += if p[c].is_nan() {
                            0.
                        } else {
                            p[c].clamp(0., 1.)
                        };
                    }
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as f32;
            sum.map(|v| v / n)
        })
        .collect();
    Rendered {
        width: w,
        height: h,
        pixels,
    }
}
/// An SDR preview render: pixels on the CPU, with the photo judged in Melissa RGB
/// for its histogram and clipping warnings, or a frame presented into a texture on
/// the GPU when a display was given.
pub enum Output {
    Pixels(Rendered, crate::rendered::Judged),
    Frame(Box<develop::gpu::Frame>),
}
/// What a preview render made inside the engine: pixels in the stages' space (sRGB,
/// or ProPhoto for a threshold view or the photo's judging), an SDR frame, or an HDR
/// master's preview presented for the window, which only
/// `PreviewRenderer::render_hdr_to` and its kind ask for and take apart.
pub(crate) enum Rendering {
    Pixels(Rendered),
    Frame(Box<develop::gpu::Frame>),
    Hdr(Box<develop::gpu::HdrFrame>),
    /// An HDR master's pixels read back after its limit (linear ProPhoto, 1 =
    /// graphics white), for `PreviewRenderer`'s threshold view to judge: never
    /// shown as they are.
    Master(Rendered),
    /// Only the photo's Melissa RGB histogram counted on the GPU without reading back
    /// pixels ([`develop::PreviewRenderer::judge_histogram`]).
    Histogram(Box<crate::rendered::Histogram>),
}
impl Rendering {
    pub(crate) fn pixels(pixels: Rendered) -> Self {
        Self::Pixels(pixels)
    }
    /// The pixels of a render made without a display, which is never a frame.
    pub(crate) fn into_pixels(self) -> Result<Rendered> {
        match self {
            Self::Pixels(pixels) => Ok(pixels),
            Self::Frame(_) => Err(anyhow::anyhow!("A render without a display gave a frame")),
            Self::Hdr(_) | Self::Master(_) => {
                Err(anyhow::anyhow!("An SDR render gave an HDR master"))
            }
            Self::Histogram(_) => Err(anyhow::anyhow!("A pixel render gave a histogram")),
        }
    }
}
/// An HDR master's preview the GPU port doesn't render; the CPU's master
/// (`render_hdr`) is the fallback, never an SDR stage.
#[derive(Debug)]
pub(crate) struct HdrNotOnGpu;
impl std::fmt::Display for HdrNotOnGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The GPU doesn't render this HDR preview")
    }
}
impl std::error::Error for HdrNotOnGpu {}
pub fn resize(image: Rendered, max_edge: u32) -> Rendered {
    let mut out = resize_unbounded(image, max_edge);
    for p in &mut out.pixels {
        *p = p.map(|v| v.clamp(0., 1.));
    }
    out
}
/// [`resize`] that preserves `NaN` pixels marking uncovered canvas outside the
/// photo (`threshold::mark_outside`): cells covering only `NaN` stay `NaN`, and
/// boundary cells average only their finite pixels so uncovered white never
/// bleeds into interior edge pixels. Falls back to [`resize`] when all pixels
/// are finite.
pub(crate) fn resize_masked(image: Rendered, max_edge: u32) -> Rendered {
    if max_edge == 0 || image.width.max(image.height) <= max_edge {
        return image;
    }
    if image.pixels.iter().all(|p| p.iter().all(|v| v.is_finite())) {
        return resize(image, max_edge);
    }
    let (w, h) = output_size(image.width, image.height, max_edge);
    let (fw, fh) = (image.width as usize, image.height as usize);
    let pixels = (0..h as usize)
        .flat_map(|y| (0..w as usize).map(move |x| (x, y)))
        .map(|(x, y)| {
            let span = |i: usize, from: usize, to: usize| {
                let a = i * from / to;
                (a, ((i + 1) * from / to).max(a + 1))
            };
            let (x0, x1) = span(x, fw, w as usize);
            let (y0, y1) = span(y, fh, h as usize);
            let mut sum = [0f64; 3];
            let mut count = 0u64;
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let p = image.pixels[sy * fw + sx];
                    if p.iter().all(|v| v.is_finite()) {
                        for (s, v) in sum.iter_mut().zip(p) {
                            *s += f64::from(v.clamp(0., 1.));
                        }
                        count += 1;
                    }
                }
            }
            if count == 0 {
                [f32::NAN; 3]
            } else {
                let n = count as f64;
                sum.map(|s| (s / n) as f32)
            }
        })
        .collect();
    Rendered {
        width: w,
        height: h,
        pixels,
    }
}
/// [`resize`] without clipping at 1: for an HDR master's encoded values, which its
/// caller bounds. `image`'s resize clips float samples to 0–1, so values above 1 are
/// scaled into that range first, with room for Lanczos's overshoot, and back after;
/// values at most 1 (every SDR render's) are resized as they are.
pub(crate) fn resize_unbounded(image: Rendered, max_edge: u32) -> Rendered {
    if max_edge == 0 || image.width.max(image.height) <= max_edge {
        return image;
    }
    let (w, h) = output_size(image.width, image.height, max_edge);
    let top = image.pixels.iter().flatten().copied().fold(0f32, f32::max);
    let scale = if top > 1. { 2. * top } else { 1. };
    let buffer = image::Rgb32FImage::from_raw(
        image.width,
        image.height,
        image
            .pixels
            .into_iter()
            .flatten()
            .map(|v| if scale == 1. { v } else { v / scale })
            .collect(),
    )
    .unwrap();
    let buffer = image::imageops::resize(&buffer, w, h, image::imageops::FilterType::Lanczos3);
    Rendered {
        width: w,
        height: h,
        pixels: buffer
            .into_raw()
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| {
                if scale == 1. {
                    [p[0], p[1], p[2]]
                } else {
                    [p[0] * scale, p[1] * scale, p[2] * scale]
                }
            })
            .collect(),
    }
}

/// Single authoritative pipeline halo calculation for SDR regions, zoomed-out regions,
/// HDR regions, and GPU export bands.
///
/// Sums:
/// - active `display`-stage extension filters (`stage_halo(Display, scale)`)
/// - HDR defringe radius (pass `0` for SDR, or `hdr_defringe::radius(im)` when active in HDR)
/// - Sharpening + active mask Sharpness (`gaussian(sigma).0`)
/// - active mask Noise (`+2` for the 5×5 window in `local_noise`)
/// - active `finish`-stage extension filters (`stage_halo(Finish, scale)`)
///
/// Returns `(halo_x, halo_y, align)` where `align` is the power-of-two coarse grid
/// divisor (`1, 2, 4, or 8`) required for phase-locked tile/region/band snapping.
pub(crate) fn pipeline_halo(
    r: &Recipe,
    filters: &crate::develop::filters::ResolvedFilters,
    sigma: f32,
    scale: f32,
    hdr_defringe_radius: u32,
) -> (u32, u32, u32) {
    let (dx, dy, da) = filters.stage_halo(crate::model::filters::FilterStage::Display, scale);
    let (fx, fy, fa) = filters.stage_halo(crate::model::filters::FilterStage::Finish, scale);
    let active_masks = || crate::develop::masks::active_masks(&r.masks, filters);
    let sharpens = r.sharpening > 0. || active_masks().any(|(_, m)| m.adjust.sharpness != 0.);
    let sharp_r = if sharpens {
        gaussian(sigma).0.max(0) as u32
    } else {
        0
    };
    let noise_r = if active_masks().any(|(_, m)| m.adjust.noise > 0.) {
        2
    } else {
        0
    };
    let builtin = hdr_defringe_radius
        .saturating_add(sharp_r)
        .saturating_add(noise_r);
    (
        dx.saturating_add(builtin).saturating_add(fx),
        dy.saturating_add(builtin).saturating_add(fy),
        da.max(fa).max(1),
    )
}

/// Phase-locked region expansion: expands `region = [x, y, w, h]` inside `full = [fw, fh]`
/// by `(halo_x, halo_y)` and snaps `left`/`top` down and `right`/`bottom` up to multiples
/// of power-of-two `align` (clamped to `[0, fw] × [0, fh]`).
pub(crate) fn expand_region(
    region: [u32; 4],
    full: [u32; 2],
    halo_x: u32,
    halo_y: u32,
    align: u32,
) -> [u32; 4] {
    let [x, y, w, h] = region;
    let [fw, fh] = full;
    let a = align.max(1);
    debug_assert!(a.is_power_of_two());
    let mask = !(a - 1);
    let ceil_align = |v: u32| (v.saturating_add(a - 1)) & mask;
    let left = x.saturating_sub(halo_x) & mask;
    let top = y.saturating_sub(halo_y) & mask;
    let right = ceil_align(x.saturating_add(w).saturating_add(halo_x)).min(fw);
    let bottom = ceil_align(y.saturating_add(h).saturating_add(halo_y)).min(fh);
    [
        left,
        top,
        right.saturating_sub(left),
        bottom.saturating_sub(top),
    ]
}

/// Phase-locked horizontal-band vertical expansion for GPU export banding.
pub(crate) fn expand_band(
    sy_min: u32,
    sy_max: u32,
    full_h: u32,
    halo_y: u32,
    align: u32,
) -> (u32, u32) {
    let a = align.max(1);
    debug_assert!(a.is_power_of_two());
    let mask = !(a - 1);
    let ceil_align = |v: u32| (v.saturating_add(a - 1)) & mask;
    let y0 = sy_min.saturating_sub(halo_y) & mask;
    let y1 = ceil_align(sy_max.saturating_add(halo_y)).min(full_h);
    (y0, y1)
}

mod detail;
mod hdr;
mod hdr_defringe;
mod highlights;
mod local;
mod prepare;
mod render;
mod samples;
pub(crate) use detail::*;
pub use hdr::{
    CameraRawSdrRender, check_hdr_master, render_camera_raw_sdr_preview_with_filters,
    render_camera_raw_sdr_with_filters, render_camera_raw_sdr_with_sharpening, render_hdr,
    render_hdr_and_camera_raw_sdr_with_filters, render_hdr_preview,
    render_hdr_preview_with_filters, render_hdr_region, render_hdr_region_with_filters,
    render_hdr_with_filters, threshold_master, threshold_master_with_filters,
};
pub(crate) use hdr::{
    build_camera_raw_sdr_plan, hdr_file_recipe, hdr_file_scene, render_camera_raw_sdr_region_pair,
    render_camera_raw_sdr_region_preview_pair, render_camera_raw_sdr_whole_pair,
};
pub use highlights::*;
pub(crate) use local::*;
pub(crate) use prepare::{Resolved, resolve, resolve_hdr};
pub use render::*;
pub use samples::*;

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    /// A reduction averages the pixels each one covers, clamped to 0–1 as a
    /// presented frame's are, keeps the aspect within the edge, and leaves a frame
    /// already within it as it is.
    #[test]
    fn a_reduced_frame_averages_what_each_pixel_covers() {
        let out = Rendered {
            width: 4,
            height: 2,
            pixels: vec![
                [1., 0., 0.],
                [0., 0., 1.],
                [0.2; 3],
                [0.4; 3],
                [1., 0., 0.],
                [0., 0., 1.],
                [1.6, -0.2, f32::NAN],
                [0.4; 3],
            ],
        };
        let half = reduced(&out, 2);
        assert_eq!((half.width, half.height), (2, 1));
        assert_eq!(half.pixels[0], [0.5, 0., 0.5]);
        assert_eq!(half.pixels[1], [0.5, 0.25, 0.25]);
        let same = reduced(&out, 8);
        assert_eq!((same.width, same.height), (4, 2));
        assert_eq!(same.pixels[6], [1., 0., 0.]);
    }
    #[test]
    fn cancelled_highlight_recovery_keeps_nothing() {
        let cancel = AtomicBool::new(true);
        let image = fixture();
        let Err(e) = recover_highlights(&image, Cancel::new(&cancel)) else {
            panic!("a cancelled recovery returned an image");
        };
        assert!(e.is::<rawmakase_cancel::Cancelled>(), "{e:#}");
        assert!(image.recovered.get().is_none());
    }
    pub(super) fn fixture() -> CameraImage {
        CameraImage {
            width: 96,
            height: 80,
            pixels: (0..96 * 80)
                .map(|i| {
                    let y = (i % 96) as f32 / 192. + 0.05;
                    [y * 0.8, y, y * 0.6]
                })
                .collect(),
            metadata: crate::camera_data::Metadata {
                width: 96,
                height: 80,
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
            recovered: Default::default(),
        }
    }
    /// [`fixture`] with highlights at and above the sensor's white, bright areas
    /// recovery pulls a little and dark ones it leaves alone.
    fn clipped() -> CameraImage {
        let mut im = fixture();
        for y in 20..40 {
            for x in 30..60 {
                im.pixels[y * 96 + x] = [1., 0.6 + x as f32 * 0.01, 0.4];
            }
        }
        for p in &mut im.pixels[..96 * 10] {
            *p = [0.1, 0.12, 0.05];
        }
        // A color matrix, which Auto white balance needs.
        im.metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        im
    }
    /// Every bit of every pixel, read without copying the image out.
    fn bits(image: &CameraImage) -> Vec<[u32; 3]> {
        let pixels = image.pixels.range(0..image.pixels.len());
        pixels.iter().map(|p| p.map(f32::to_bits)).collect()
    }
    /// Highlights recovered in a decode's own buffer are the pixels a second
    /// buffer would hold, bit for bit; the decode still reads as it was decoded,
    /// and the two images hold one buffer between them.
    #[test]
    fn recovering_in_place_gives_the_same_two_images_from_one_buffer() -> Result<()> {
        // With a zero recovery gives another sign and a channel that is not a
        // number, which only a comparison of bits tells apart.
        let odd = || {
            let mut im = clipped();
            im.pixels[96 * 50 + 7] = [-0., 0.9, 0.5];
            im.pixels[96 * 50 + 9] = [f32::NAN, 0.9, 0.5];
            im
        };
        let decoded = odd();
        let expected = recover_highlights(&decoded, Cancel::NEVER)?;
        assert_eq!(expected.pixels[96 * 50 + 7][0].to_bits(), 0f32.to_bits());
        let changed = (bits(&decoded).iter().zip(bits(&expected)))
            .filter(|(a, b)| **a != *b)
            .count();
        assert!(changed > 600 && changed < decoded.pixels.len() - 900);
        let image = with_recovered(odd(), Cancel::NEVER)?;
        let made = recovered(&image, Cancel::NEVER)?;
        assert!(Arc::ptr_eq(&made, image.recovered.get().unwrap()));
        assert_eq!(bits(&made), bits(&expected));
        assert_eq!(bits(&image), bits(&decoded));
        assert!(image.pixels.shares_buffer(&made.pixels));
        assert_eq!(image.pixels.differing().count(), changed);
        // The recovered image is the decode's copy in all but its pixels, as
        // `recover_highlights` makes it: the same Auto CA measurement, no
        // recovered image of its own.
        assert!(made.recovered.get().is_none());
        assert!(Arc::ptr_eq(
            &made.metadata.lateral_ca,
            &image.metadata.lateral_ca
        ));
        // Once recovered, an image is left as it is.
        let again = with_recovered(image, Cancel::NEVER)?;
        assert!(Arc::ptr_eq(&made, again.recovered.get().unwrap()));
        assert!(again.pixels.shares_buffer(&made.pixels));
        Ok(())
    }
    /// Where recovery changes nothing the two images are one buffer outright: a
    /// RAW without a bright pixel, and a rendered file, whose recovered image
    /// is the file as it is.
    #[test]
    fn images_recovery_leaves_alone_are_one_buffer() -> Result<()> {
        let mut dark = fixture();
        dark.pixels.fill([0.2, 0.1, 0.05]);
        let dark = with_recovered(dark, Cancel::NEVER)?;
        let made = recovered(&dark, Cancel::NEVER)?;
        assert_eq!(dark.pixels.differing().count(), 0);
        assert_eq!(dark.pixels.as_ptr(), made.pixels.as_ptr());
        assert!(dark.pixels.shares_buffer(&made.pixels));
        // An image without a pixel is recovered too, to one without a pixel.
        let mut none = fixture();
        (none.width, none.height, none.pixels) = (0, 0, Default::default());
        let none = with_recovered(none, Cancel::NEVER)?;
        assert!(recovered(&none, Cancel::NEVER)?.pixels.is_empty());

        let file = || {
            let mut file = clipped();
            file.metadata.source = crate::camera_data::Source::Rendered;
            file
        };
        let expected = bits(&file());
        // Owned: recovered in place.
        let owned = with_recovered(file(), Cancel::NEVER)?;
        // Borrowed: one buffer when the file's pixels are shared, as a file opens.
        let mut opened = file();
        opened.pixels.share();
        // Borrowed with a buffer of its own: a copy, as it always was.
        let apart = file();
        for (image, one_buffer) in [(&owned, true), (&opened, true), (&apart, false)] {
            let made = recovered(image, Cancel::NEVER)?;
            assert_eq!(bits(&made), expected);
            assert_eq!(bits(image), expected);
            assert_eq!(image.pixels.shares_buffer(&made.pixels), one_buffer);
            assert_eq!(image.pixels.as_ptr() == made.pixels.as_ptr(), one_buffer);
        }
        Ok(())
    }
    /// A cancelled recovery in place is an error, as a cancelled recovery is.
    #[test]
    fn a_cancelled_recovery_in_place_is_an_error() {
        let cancel = AtomicBool::new(true);
        assert!(with_recovered(clipped(), Cancel::new(&cancel)).is_err());
    }
    /// A decode that holds one buffer with its recovered image renders, measures
    /// and samples as a decode with a buffer of its own does, whichever of its
    /// two images the reader takes; and none of it copies the decode out, which
    /// would spend the memory again.
    #[test]
    fn a_decode_holding_one_buffer_renders_and_measures_the_same() -> Result<()> {
        use crate::develop::{auto, upright};
        let one = with_recovered(clipped(), Cancel::NEVER)?;
        let apart = clipped();
        let made = recovered(&one, Cancel::NEVER)?;
        assert_ne!(bits(&one), bits(&made));
        let never = Cancel::NEVER;
        let mut edited = Recipe {
            highlights: -0.8,
            shadows: 0.5,
            lens_ca: true,
            ..Default::default()
        };
        edited.effects.texture = 0.3;
        for r in [Recipe::default(), edited] {
            let valid = r.checked()?;
            // Rendered from the recovered image, whole, reduced and a region.
            for (edge, region) in [(0, None), (40, None), (0, Some([30, 15, 40, 30]))] {
                assert_eq!(
                    render(&one, &valid, edge, region, never)?.pixels,
                    render(&apart, &valid, edge, region, never)?.pixels,
                    "{edge} {region:?}"
                );
            }
            // Reduced from the decode itself, then recovered: the Tone Curve's histogram.
            assert_eq!(
                curve_input_histogram(&one, &valid, None, 48, never)?,
                curve_input_histogram(&apart, &valid, None, 48, never)?
            );
            // Auto white balance reads the decode, Auto tone its recovered image.
            assert_eq!(
                auto::auto_white_balance(&one, &r, never)?.wb,
                auto::auto_white_balance(&apart, &r, never)?.wb
            );
            let (a, b) = (
                auto::auto_tone(&one, &r, never)?,
                auto::auto_tone(&apart, &r, never)?,
            );
            assert_eq!(
                (a.exposure, a.highlights, a.shadows),
                (b.exposure, b.highlights, b.shadows)
            );
            // The decode's own samples, before recovery, and a stage after it.
            for stage in [Stage::CameraInput, Stage::SceneInput] {
                assert_eq!(
                    render_stage(&one, &r, stage, never)?.pixels,
                    render_stage(&apart, &r, stage, never)?.pixels,
                    "{stage:?}"
                );
            }
            assert_eq!(
                point_color_pick(&one, &r, 0.45, 0.4, never)?,
                point_color_pick(&apart, &r, 0.45, 0.4, never)?
            );
            // Upright analyses the decode pixel by pixel.
            assert_eq!(
                upright::analysis_image(&one, &r),
                upright::analysis_image(&apart, &r)
            );
        }
        // Auto black & white measures the decode's colors row by row.
        assert_eq!(
            crate::develop::ColorSpread::measure(&one, None),
            crate::develop::ColorSpread::measure(&apart, None)
        );
        assert!(
            one.pixels.shares_buffer(&made.pixels),
            "a reader copied the decode out"
        );
        Ok(())
    }
    #[test]
    fn preset_effects_match_tiles_and_survive_serialization() -> Result<()> {
        let im = fixture();
        let mut r = Recipe::default();
        r.effects.grain = 0.5;
        r.effects.vignette = -0.3;
        r.effects.clarity = 0.4;
        r.effects.texture = -0.2;
        r.effects.channels[0].insert([0.4, 0.5]);
        r.effects.calibration[2] = [0.2, -0.1];
        r.effects.parametric = [0.1, -0.2, 0.1, 0.];
        let saved = serde_json::to_vec(&r)?;
        let restored: Recipe = serde_json::from_slice(&saved)?;
        assert_eq!(r, restored);
        let full = render(&im, &r.checked()?, 0, None, Cancel::NEVER)?;
        let tile = render(&im, &r.checked()?, 0, Some([30, 25, 40, 40]), Cancel::NEVER)?;
        for y in 0..40 {
            for x in 0..40 {
                let a = tile.pixels[y * 40 + x];
                let b = full.pixels[(y + 25) * 96 + x + 30];
                for c in 0..3 {
                    assert!((a[c] - b[c]).abs() < 2e-6);
                }
            }
        }
        assert_eq!(
            full.pixels,
            render(&im, &r.checked()?, 0, None, Cancel::NEVER)?.pixels
        );
        assert_ne!(
            full.pixels,
            render(&im, &Recipe::default().checked()?, 0, None, Cancel::NEVER)?.pixels
        );
        Ok(())
    }
    #[test]
    fn region_matches_full_with_large_radius_and_local_tones() -> Result<()> {
        let im = fixture();
        // Every scene stage control: a region measures the whole photo.
        let mut r = Recipe {
            sharpening_radius: 3.,
            sharpening: 0.8,
            shadows: 0.5,
            highlights: -0.4,
            whites: 0.5,
            blacks: -0.3,
            ..Default::default()
        };
        r.effects.clarity = -0.4;
        r.effects.texture = 0.3;
        // Both positive and negative Dehaze read the photo's haze.
        for dehaze in [-0.3, 0.6] {
            r.effects.dehaze = dehaze;
            let full = render(&im, &r.checked()?, 0, None, Cancel::NEVER)?;
            for [x, y, w, h] in [[0, 0, 20, 30], [30, 25, 40, 40], [80, 60, 16, 20]] {
                let tile = render(&im, &r.checked()?, 0, Some([x, y, w, h]), Cancel::NEVER)?;
                for yy in 0..h {
                    for xx in 0..w {
                        let a = tile.pixels[(yy * w + xx) as usize];
                        let b = full.pixels[((yy + y) * full.width + xx + x) as usize];
                        for c in 0..3 {
                            assert!((a[c] - b[c]).abs() < 2e-6, "{dehaze}");
                        }
                    }
                }
            }
        }
        Ok(())
    }
    #[test]
    fn final_fit_is_export_resized_after_detail() -> Result<()> {
        let im = fixture();
        let r = Recipe {
            sharpening: 0.8,
            ..Default::default()
        };
        let full = render(&im, &r.checked()?, 0, None, Cancel::NEVER)?;
        let expected = resize(full, 48);
        let fit = render(&im, &r.checked()?, 48, None, Cancel::NEVER)?;
        assert_eq!(fit.pixels, expected.pixels);
        Ok(())
    }
    #[test]
    fn cancellation_does_not_publish_partial_frame() {
        let im = fixture();
        assert!(
            render(
                &im,
                &Recipe::default().checked().unwrap(),
                0,
                None,
                Cancel::new(&std::sync::atomic::AtomicBool::new(true))
            )
            .is_err()
        );
    }
    #[test]
    fn sharpening_increases_edge_contrast_without_tint() {
        let mut im = Rendered {
            width: 32,
            height: 32,
            pixels: (0..1024)
                .map(|i| [if i % 32 < 16 { 0.3 } else { 0.6 }; 3])
                .collect(),
        };
        sharpen(&mut im, &Recipe::default(), None, Cancel::NEVER).unwrap();
        assert!(im.pixels[15][0] < 0.3);
        assert!(im.pixels[16][0] > 0.6);
        assert!(im.pixels.iter().all(|p| p[0] == p[1] && p[1] == p[2]));
    }
    #[test]
    fn physical_fit_size_has_no_fixed_ceiling() {
        assert_eq!(fit_edge(6000, 4000, [3000, 2000]), 3000);
        assert_eq!(fit_edge(6000, 4000, [1000, 2000]), 1000);
    }
    #[test]
    fn sharpening_preserves_flat_fields() {
        let mut im = Rendered {
            width: 20,
            height: 20,
            pixels: vec![[0.4, 0.3, 0.2]; 400],
        };
        let before = im.pixels.clone();
        sharpen(&mut im, &Recipe::default(), None, Cancel::NEVER).unwrap();
        for (a, b) in im.pixels.iter().zip(before) {
            for c in 0..3 {
                assert!((a[c] - b[c]).abs() < 1e-6);
            }
        }
    }
    #[test]
    fn bayer_lateral_ca_with_color_nr_suppresses_fine_detail_fringes_and_outer_noise() -> Result<()>
    {
        let (w, h) = (256u32, 256u32);
        let cx = w as f32 * 0.5;
        let cy = h as f32 * 0.5;
        // Built-in Bayer lateral CA (red shifted outward ~2 px at x=220).
        let ca_scale = 1.022f32;
        let red = crate::optics::Radial::new(vec![0., 1.], vec![ca_scale, ca_scale]).unwrap();
        let blue = crate::optics::Radial::new(vec![0., 1.], vec![1., 1.]).unwrap();
        let lens = crate::optics::LensCorrection {
            source: "Sony built-in".into(),
            default_on: true,
            chromatic: Some([red, blue]),
            ..Default::default()
        };
        let mut metadata = crate::camera_data::Metadata {
            width: w,
            height: h,
            xtrans: false,
            lens: Some(lens),
            wb: [1., 1., 1.],
            ..Default::default()
        };
        metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        // Deterministic pseudo-random neutral luminance + mild chroma sensor noise,
        // plus two outer probes:
        // 1) Right outer patch (200..240, 108..148): neutral 3 px fine detail
        //    (modeling Bayer colour-difference demosaicing locking R to G).
        // 2) Left outer patch (16..56, 108..148): broad neutral step edge with
        //    real optical CA (R shifted outward by `ca_scale` relative to G).
        let hash = |x: u32, y: u32, s: u32| -> f32 {
            let mut v = x
                .wrapping_mul(374_761_393)
                .wrapping_add(y.wrapping_mul(668_265_263))
                .wrapping_add(s.wrapping_mul(2_246_822_519));
            v = (v ^ (v >> 13)).wrapping_mul(1_274_126_177);
            ((v ^ (v >> 16)) as f32 / u32::MAX as f32) - 0.5
        };
        let broad_edge = |x: f32| {
            // Smooth 10 px sigmoid step centered at x = 36
            let t = ((x - 36.) / 3.0).clamp(-6., 6.);
            0.12 + 0.24 / (1. + (-t).exp())
        };
        let mut pixels = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let xf = x as f32 + 0.5;
                let yf = y as f32 + 0.5;
                let nl = hash(x, y, 1) * 0.03;
                let ncr = hash(x, y, 2) * 0.015;
                let ncb = hash(x, y, 3) * 0.015;
                let base = if (200..240).contains(&x) && (108..148).contains(&y) {
                    // Neutral fine detail (period 3 px): R == G == B before CA.
                    let g = 0.22 + 0.025 * (std::f32::consts::TAU * xf / 3.0).sin() + nl;
                    [g + ncr, g, g + ncb]
                } else if (16..56).contains(&x) && (108..148).contains(&y) {
                    // Broad optical-CA edge: R is imaged at sensor radius `r_g * ca_scale`,
                    // so at sensor x, R samples the scene at `cx + (xf - cx) / ca_scale`.
                    let x_scene_r = cx + (xf - cx) / ca_scale;
                    let g = broad_edge(xf) + nl * 0.2;
                    let r = broad_edge(x_scene_r) + nl * 0.2;
                    let _ = yf - cy;
                    [r, g, g]
                } else {
                    let g = 0.22 + nl;
                    [g + ncr, g, g + ncb]
                };
                pixels.push(base);
            }
        }
        let im = CameraImage {
            width: w,
            height: h,
            pixels: pixels.into(),
            metadata,
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let rg_rms = |out: &Rendered, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>| -> f32 {
            let mut sum = 0f32;
            let mut n = 0usize;
            for y in ys {
                for x in xs.clone() {
                    let p = out.pixels[(y * out.width + x) as usize];
                    sum += (p[0] - p[1]).powi(2);
                    n += 1;
                }
            }
            (sum / n as f32).sqrt()
        };
        let r_cnr25 = Recipe {
            lens_builtin: true,
            lens_file_correction: true,
            noise_chroma: 0.25,
            ..Default::default()
        };
        let r_cnr0 = Recipe {
            noise_chroma: 0.0,
            ..r_cnr25.clone()
        };
        let r_noca = Recipe {
            lens_file_correction: false,
            ..r_cnr25.clone()
        };
        let out_25 = render(&im, &r_cnr25.checked()?, 0, None, Cancel::NEVER)?;
        let out_0 = render(&im, &r_cnr0.checked()?, 0, None, Cancel::NEVER)?;
        let out_noca = render(&im, &r_noca.checked()?, 0, None, Cancel::NEVER)?;

        // 1. Fine-detail outer patch: Color NR = 25 must strongly suppress CA-induced R-G fringes.
        let fine_25 = rg_rms(&out_25, 206..234, 114..142);
        let fine_0 = rg_rms(&out_0, 206..234, 114..142);
        assert!(
            fine_25 < fine_0 * 0.4,
            "Expected Color NR 25 after CA to suppress fine-detail fringes: cnr25={fine_25:.5}, cnr0={fine_0:.5}"
        );

        // 2. Outer noisy flat patch: CA must not regenerate chroma noise after Color NR 25.
        let outer_noise_25 = rg_rms(&out_25, 204..236, 20..52);
        let outer_noise_0 = rg_rms(&out_0, 204..236, 20..52);
        assert!(
            outer_noise_25 < outer_noise_0 * 0.25,
            "Expected Color NR 25 to suppress outer-frame chroma noise after CA: cnr25={outer_noise_25:.5}, cnr0={outer_noise_0:.5}"
        );

        // 3. Broad optical-CA edge: lateral CA correction must still remove the real wide halo.
        let broad_ca = rg_rms(&out_25, 22..50, 114..142);
        let broad_noca = rg_rms(&out_noca, 22..50, 114..142);
        assert!(
            broad_ca < broad_noca * 0.35,
            "Expected broad optical-CA edge to remain corrected: with_ca={broad_ca:.5}, noca={broad_noca:.5}"
        );
        Ok(())
    }
    #[test]
    fn pre_denoise_ca_invalidates_denoise_key_and_inverts_distortion() {
        use crate::develop::color_noise::PreDenoiseCa;
        use crate::develop::recipe::RenderedRecipe;
        let (w, h) = (128u32, 96u32);
        let distortion =
            crate::optics::Radial::new(vec![0., 0.5, 1.0, 1.5], vec![1., 1.01, 1.05, 1.12])
                .unwrap();
        let red =
            crate::optics::Radial::new(vec![0., 0.5, 1.0, 1.5], vec![1., 1.001, 1.004, 1.009])
                .unwrap();
        let blue =
            crate::optics::Radial::new(vec![0., 0.5, 1.0, 1.5], vec![1., 0.999, 0.997, 0.994])
                .unwrap();
        let lens = crate::optics::LensCorrection {
            source: "Test built-in".into(),
            default_on: true,
            distortion: Some(distortion.clone()),
            chromatic: Some([red.clone(), blue.clone()]),
            centre: [0.48, 0.52],
            ..Default::default()
        };
        let im = CameraImage {
            width: w,
            height: h,
            pixels: vec![[0.2; 3]; (w * h) as usize].into(),
            metadata: crate::camera_data::Metadata {
                width: w,
                height: h,
                xtrans: false,
                lens: Some(lens),
                ..Default::default()
            },
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let r_on = Recipe {
            lens_builtin: true,
            lens_file_correction: true,
            noise_chroma: 0.25,
            ..Default::default()
        };
        let r_off = Recipe {
            lens_file_correction: false,
            ..r_on.clone()
        };
        let d_on = r_on.denoise_for(&im, None).unwrap();
        let d_off = r_off.denoise_for(&im, None).unwrap();
        assert!(d_on.applies_ca());
        assert!(!d_off.applies_ca());
        assert_ne!(
            d_on, d_off,
            "Toggling lens_file_correction must invalidate RetouchCache/GpuDenoised"
        );
        // Verify source-radius re-tabulation matches output-radius CA composed with distortion.
        let ca = PreDenoiseCa::for_image(&im, &r_on).unwrap();
        for r_out in [0.1f32, 0.4, 0.75, 0.95] {
            let rg = r_out * distortion.eval(r_out);
            let err_r = (ca.chromatic[0].eval(rg) - red.eval(r_out)).abs();
            let err_b = (ca.chromatic[1].eval(rg) - blue.eval(r_out)).abs();
            assert!(
                err_r < 2e-5 && err_b < 2e-5,
                "r_out={r_out}, rg={rg}: err_r={err_r}, err_b={err_b}"
            );
        }
        // X-Trans keeps CA in LensWarp (for stripe_ca_sample).
        let mut xtrans_im = im;
        xtrans_im.metadata.xtrans = true;
        assert!(PreDenoiseCa::for_image(&xtrans_im, &r_on).is_none());
    }
    #[test]
    fn pre_denoise_ca_handles_barrel_folding_and_deeply_reduced_decodes() {
        use crate::develop::color_noise::PreDenoiseCa;
        let (w, h) = (128u32, 96u32);
        let red =
            crate::optics::Radial::new(vec![0., 0.5, 1.0, 1.5], vec![1., 1.002, 1.006, 1.012])
                .unwrap();
        let blue =
            crate::optics::Radial::new(vec![0., 0.5, 1.0, 1.5], vec![1., 0.998, 0.994, 0.988])
                .unwrap();
        let make_im = |distortion: crate::optics::Radial, scale_factor: f32| CameraImage {
            width: w,
            height: h,
            pixels: vec![[0.2; 3]; (w * h) as usize].into(),
            metadata: crate::camera_data::Metadata {
                width: w,
                height: h,
                xtrans: false,
                lens: Some(crate::optics::LensCorrection {
                    source: "Test built-in".into(),
                    default_on: true,
                    distortion: Some(distortion),
                    chromatic: Some([red.clone(), blue.clone()]),
                    ..Default::default()
                }),
                ..Default::default()
            },
            recovered: Default::default(),
            fast: false,
            scale_factor,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let r = Recipe {
            lens_builtin: true,
            lens_file_correction: true,
            noise_chroma: 0.25,
            ..Default::default()
        };

        // 1. Monotone barrel distortion (`d < 1`): bisection recovers `out_r` accurately.
        let barrel =
            crate::optics::Radial::new(vec![0., 0.5, 1.0, 1.5], vec![1., 0.97, 0.90, 0.84])
                .unwrap();
        let im_barrel = make_im(barrel.clone(), 1.0);
        let ca = PreDenoiseCa::for_image(&im_barrel, &r).unwrap();
        for r_out in [0.1f32, 0.4, 0.75, 0.95] {
            let rg = r_out * barrel.eval(r_out);
            assert!(
                (ca.chromatic[0].eval(rg) - red.eval(r_out)).abs() < 2e-5
                    && (ca.chromatic[1].eval(rg) - blue.eval(r_out)).abs() < 2e-5,
                "barrel r_out={r_out}, rg={rg}"
            );
        }

        // 2. Folding distortion inside the active frame: falls back to `LensWarp` (`None`).
        let folding = crate::optics::Radial::new(vec![0., 0.5, 1.0], vec![1.0, 0.92, 0.6]).unwrap();
        let im_fold = make_im(folding, 1.0);
        assert!(PreDenoiseCa::for_image(&im_fold, &r).is_none());

        // 3. Deeply reduced decode (`photo_scale <= 1/32`, `filtered_share == 0`): falls back to `LensWarp`.
        let mut im_tiny = make_im(barrel, 1.0);
        im_tiny.fast = true;
        im_tiny.metadata.width = w * 64;
        im_tiny.metadata.height = h * 64;
        assert!(PreDenoiseCa::for_image(&im_tiny, &r).is_none());
    }
}
