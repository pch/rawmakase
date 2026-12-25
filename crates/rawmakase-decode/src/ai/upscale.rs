//! AI Upscale's side of decoding, with no ONNX/model knowledge:
//! - dimension & memory guards ([`MAX_INPUT_PIXELS`], [`MAX_OUTPUT_EDGE`], [`check_limits`]);
//! - domain-accurate input preparation and inverse mapping ([`PreparedInput`], [`RawCompand`]):
//!   - RAW files start from highlight-recovered linear camera RGB
//!     (`rawmakase_engine::develop::quality::recovered`), green-anchored via immutable
//!     `Metadata::wb`, and mapped through pedestal-shifted reversible HDR log companding;
//!   - rendered files map from their pseudo-scene through
//!     `develop::rendered::rendered_from_scene` into `[0, 1]` ProPhoto RGB and back via
//!     `develop::rendered::scene_from_rendered`;
//! - cycle-free 2× [`CameraImage`] assembly ([`assemble`]) sharing `Pixels::Shared`
//!   with a twin in `recovered` so highlight recovery never runs a second time and
//!   dropping the 2× image leaks nothing;
//! - [`UpscaleBase`] / [`UpscaleService`], how export and the app request a photo's
//!   complete 2× base image.

use crate::camera_data::{CameraImage, Metadata};
use anyhow::{Result, ensure};
use rawmakase_cancel::Cancel;
use rawmakase_engine::develop;
use rayon::prelude::*;
use std::{path::Path, sync::Arc};

/// Maximum input pixel count accepted by AI Upscale (65 MP → 260 MP at 2×, capping a
/// single `f32x3` `CameraImage` buffer at ~3.12 GB).
pub const MAX_INPUT_PIXELS: u64 = 65_000_000;
/// Maximum output edge accepted by AI Upscale (16,384 px input → 32,768 px output).
pub const MAX_OUTPUT_EDGE: u32 = 32_768;

/// Companding knee parameter for pedestal-shifted HDR log companding.
const COMPAND_K: f32 = 32.0;
const MIN_PEDESTAL: f32 = 0.02;
const MAX_PEDESTAL: f32 = 0.25;
const MIN_PEAK: f32 = 4.0;

/// Why a photo cannot use AI Upscale, for the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpscaleUnsupported(pub &'static str);

impl std::fmt::Display for UpscaleUnsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for UpscaleUnsupported {}

/// Verifies that a `width × height` input image is within AI Upscale's memory and
/// dimension bounds ([`MAX_INPUT_PIXELS`], [`MAX_OUTPUT_EDGE`]).
pub fn check_limits(width: u32, height: u32) -> Result<()> {
    if width == 0 || height == 0 {
        return Err(UpscaleUnsupported("Photo has zero dimensions").into());
    }
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if pixels > MAX_INPUT_PIXELS
        || width.saturating_mul(2) > MAX_OUTPUT_EDGE
        || height.saturating_mul(2) > MAX_OUTPUT_EDGE
    {
        return Err(UpscaleUnsupported(
            "Photo exceeds the maximum size for AI Upscale (65 MP or 32,768 px output edge)",
        )
        .into());
    }
    Ok(())
}

/// Green-anchor divisor for a RAW [`CameraImage`]'s already As-Shot balanced pixels:
/// `CameraImage::pixels` holds `raw[c] * metadata.wb[c]`, so dividing by `metadata.wb[1]`
/// anchors green sensor white at `1.0` while keeping neutral colors balanced.
/// Returns `1.0` for monochrome or degenerate metadata.
pub fn green_anchor(metadata: &Metadata) -> f32 {
    if metadata.monochrome {
        return 1.0;
    }
    let wb = metadata.wb;
    if wb.iter().all(|v| v.is_finite() && *v > 0.0) {
        wb[1]
    } else if metadata
        .daylight_wb
        .iter()
        .all(|v| v.is_finite() && *v > 0.0)
    {
        metadata.daylight_wb[1]
    } else {
        1.0
    }
}

/// Pedestal-shifted reversible HDR log companding parameters for one RAW image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawCompand {
    /// Green-anchor divisor applied before companding and multiplied back on inverse.
    pub green_scale: f32,
    /// Pedestal shift keeping below-black demosaiced read noise strictly in `[0, 1]`.
    pub pedestal: f32,
    /// Upper bound (`>= 4.0`) preserving SDR headroom and HDR DNG highlights.
    pub peak: f32,
    /// Precomputed `ln(1 + k * (peak + pedestal))`.
    pub denom: f32,
}

impl RawCompand {
    /// Builds companding parameters from finite min/max of green-anchored linear pixels.
    pub fn from_range(green_scale: f32, min_val: f32, max_val: f32) -> Self {
        let min_val = if min_val.is_finite() { min_val } else { 0.0 };
        let max_val = if max_val.is_finite() { max_val } else { 0.0 };
        let pedestal = MIN_PEDESTAL.max(-min_val).min(MAX_PEDESTAL);
        let peak = MIN_PEAK.max(max_val);
        let denom = (1.0 + COMPAND_K * (peak + pedestal)).ln();
        Self {
            green_scale,
            pedestal,
            peak,
            denom,
        }
    }

    /// Maps one green-anchored linear pixel into `[0, 1]`.
    #[inline]
    pub fn forward(&self, pixel: [f32; 3]) -> [f32; 3] {
        let inv_scale = 1.0 / self.green_scale;
        let inv_denom = 1.0 / self.denom;
        pixel.map(|v| {
            let x = if v.is_finite() { v * inv_scale } else { 0.0 };
            let y = (1.0 + COMPAND_K * (x + self.pedestal).max(0.0)).ln() * inv_denom;
            y.clamp(0.0, 1.0)
        })
    }

    /// Maps one `[0, 1]` model output pixel back into `CameraImage::pixels` linear space.
    #[inline]
    pub fn inverse(&self, y: [f32; 3]) -> [f32; 3] {
        y.map(|v| {
            let c = if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let linear = ((c * self.denom).exp_m1() / COMPAND_K) - self.pedestal;
            linear * self.green_scale
        })
    }
}

/// Domain transform captured during input preparation so output tiles invert cleanly
/// back into the photo's native [`CameraImage`] pixel space.
#[derive(Clone, Copy, Debug)]
pub enum DomainTransform {
    Raw(RawCompand),
    Rendered,
}

impl DomainTransform {
    /// Inverts one `[0, 1]` model output pixel back into [`CameraImage::pixels`] space.
    #[inline]
    pub fn invert_pixel(&self, y: [f32; 3]) -> [f32; 3] {
        match self {
            Self::Raw(compand) => compand.inverse(y),
            Self::Rendered => {
                let clamped = y.map(|v| {
                    if v.is_finite() {
                        v.clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                });
                develop::rendered::scene_from_rendered(clamped)
            }
        }
    }
}

/// Prepared `[0, 1]` RGB input ready for the domain-free tiled upscaler, paired with
/// its exact inverse [`DomainTransform`].
pub struct PreparedInput {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[f32; 3]>,
    pub transform: DomainTransform,
}

/// Prepares `plain` (full-size, non-draft) into `[0, 1]` RGB for tiled 2× upscaling.
///
/// - RAW files start from highlight-recovered pixels (`develop::quality::recovered`),
///   green-anchored via immutable `Metadata::wb` and companded via [`RawCompand`].
/// - Rendered files map from their pseudo-scene back to `[0, 1]` ProPhoto RGB via
///   `develop::rendered::rendered_from_scene`.
pub fn prepare_input(plain: &CameraImage, cancel: Cancel<'_>) -> Result<PreparedInput> {
    ensure!(!plain.fast, "AI Upscale requires a full-size decode");
    check_limits(plain.width, plain.height)?;
    cancel.check("AI Upscale cancelled")?;

    let width = plain.width as usize;
    let height = plain.height as usize;

    if plain.metadata.is_rendered() {
        let pixels: Vec<[f32; 3]> = plain
            .pixels
            .par_iter()
            .map(|&p| {
                develop::rendered::rendered_from_scene(p).map(|v| {
                    if v.is_finite() {
                        v.clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                })
            })
            .collect();
        cancel.check("AI Upscale cancelled")?;
        return Ok(PreparedInput {
            width,
            height,
            pixels,
            transform: DomainTransform::Rendered,
        });
    }

    let recovered = develop::quality::recovered(plain, cancel)?;
    cancel.check("AI Upscale cancelled")?;
    let green_scale = green_anchor(&plain.metadata);
    let inv_scale = 1.0 / green_scale;

    let (min_val, max_val) = recovered
        .pixels
        .par_iter()
        .fold(
            || (f32::INFINITY, f32::NEG_INFINITY),
            |(mut lo, mut hi), p| {
                for &v in p {
                    if v.is_finite() {
                        let b = v * inv_scale;
                        if b < lo {
                            lo = b;
                        }
                        if b > hi {
                            hi = b;
                        }
                    }
                }
                (lo, hi)
            },
        )
        .reduce(
            || (f32::INFINITY, f32::NEG_INFINITY),
            |(lo1, hi1), (lo2, hi2)| (lo1.min(lo2), hi1.max(hi2)),
        );
    let compand = RawCompand::from_range(
        green_scale,
        if min_val.is_finite() { min_val } else { 0.0 },
        if max_val.is_finite() { max_val } else { 0.0 },
    );
    let pixels: Vec<[f32; 3]> = recovered
        .pixels
        .par_iter()
        .map(|&p| compand.forward(p))
        .collect();
    cancel.check("AI Upscale cancelled")?;

    Ok(PreparedInput {
        width,
        height,
        pixels,
        transform: DomainTransform::Raw(compand),
    })
}

/// Assembles a cycle-free 2× [`CameraImage`] from `plain` and 2× `pixels_2x`.
///
/// The pixel buffer is converted in-place into `Pixels::Shared` and shared with a
/// clone (`twin`) stored in `upscaled.recovered`, preventing self-referential `Arc`
/// cycles while ensuring highlight recovery never runs a second time on the 2× image.
pub fn assemble(plain: &CameraImage, pixels_2x: Vec<[f32; 3]>) -> Result<Arc<CameraImage>> {
    ensure!(!plain.fast, "AI Upscale requires a full-size decode");
    check_limits(plain.width, plain.height)?;
    let width = plain.width * 2;
    let height = plain.height * 2;
    let expected = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| anyhow::anyhow!("AI Upscale output size overflow"))?;
    ensure!(
        pixels_2x.len() == expected,
        "AI Upscale output has {} pixels, expected {expected}",
        pixels_2x.len()
    );

    let mut upscaled = CameraImage {
        width,
        height,
        recovered: Default::default(),
        pixels: pixels_2x.into(),
        metadata: plain.metadata.scaled_2x(),
        fast: false,
        scale_factor: 1.0,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: plain.infrared.clone(),
    };
    upscaled.pixels.share();
    let twin = upscaled.clone();
    let _ = upscaled.recovered.set(Arc::new(twin));
    Ok(Arc::new(upscaled))
}

/// Gets a photo's complete 2× AI Upscale base image: export, CLI and the app ask the
/// service, which loads from the disk cache, waits for an in-flight job, or computes it.
pub trait UpscaleBase: Send + Sync {
    /// Returns the complete 2× [`CameraImage`] for `path` (`file` read before decode,
    /// `plain` full-size decoded image). Never falls back to 1×: an error explains why
    /// the 2× result is unavailable (missing model/runtime, oversized photo, failed run,
    /// changed file, or cancellation).
    fn get(
        &self,
        path: &Path,
        file: &crate::storage::Identity,
        plain: &Arc<CameraImage>,
        cancel: Cancel<'_>,
    ) -> Result<Arc<CameraImage>>;
}

/// Cloneable handle to an [`UpscaleBase`] implementation.
#[derive(Clone)]
pub struct UpscaleService(pub Arc<dyn UpscaleBase>);

impl UpscaleService {
    /// One that has no service: any photo requesting AI Upscale fails with `reason`.
    pub fn refusing(reason: &'static str) -> Self {
        Self(Arc::new(RefusingUpscale(reason)))
    }
}

impl std::fmt::Debug for UpscaleService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UpscaleService")
    }
}

/// An [`UpscaleBase`] that always fails with `reason`.
pub struct RefusingUpscale(pub &'static str);

impl UpscaleBase for RefusingUpscale {
    fn get(
        &self,
        _: &Path,
        _: &crate::storage::Identity,
        _: &Arc<CameraImage>,
        _: Cancel<'_>,
    ) -> Result<Arc<CameraImage>> {
        anyhow::bail!("{}", self.0)
    }
}

/// Formats an AI Upscale failure as `"AI Upscale: <chain>"`, preserving
/// [`rawmakase_cancel::Cancelled`] unchanged.
pub fn failed(error: anyhow::Error) -> anyhow::Error {
    if error.chain().any(|c| c.is::<rawmakase_cancel::Cancelled>()) {
        error
    } else {
        anyhow::Error::new(UpscaleFailed(error))
    }
}

/// Typed AI Upscale failure carrying the underlying run error.
pub struct UpscaleFailed(anyhow::Error);

impl UpscaleFailed {
    pub fn run(&self) -> &anyhow::Error {
        &self.0
    }
}

impl std::fmt::Display for UpscaleFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AI Upscale: {:#}", self.0)
    }
}

impl std::fmt::Debug for UpscaleFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "UpscaleFailed({:?})", self.to_string())
    }
}

impl std::error::Error for UpscaleFailed {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_data::{Metadata, Source};

    fn sample_image(width: u32, height: u32, source: Source, pixels: Vec<[f32; 3]>) -> CameraImage {
        CameraImage {
            width,
            height,
            recovered: Default::default(),
            pixels: pixels.into(),
            metadata: Metadata {
                width,
                height,
                raw_width: width,
                raw_height: height,
                crop_width: width,
                crop_height: height,
                wb: [2.0, 1.0, 1.5],
                daylight_wb: [2.0, 1.0, 1.5],
                source,
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.0,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }
    }

    #[test]
    fn raw_compand_round_trips_signed_below_black_and_hdr_values() {
        let compand = RawCompand::from_range(1.0, -0.02, 8.0);
        assert!((compand.pedestal - 0.02).abs() < 1e-6);
        assert!((compand.peak - 8.0).abs() < 1e-6);
        for v in [-0.02f32, -0.005, 0.0, 0.01, 0.18, 1.0, 3.5, 8.0] {
            let enc = compand.forward([v, v, v]);
            assert!(
                enc.iter().all(|&x| (0.0..=1.0).contains(&x)),
                "{v} -> {enc:?}"
            );
            let dec = compand.inverse(enc);
            assert!(
                (dec[0] - v).abs() <= 1e-5 * v.abs().max(1.0),
                "{v} -> {dec:?}"
            );
        }
        // Zero-mean below-black read noise stays unbiased across forward + inverse.
        let noise: Vec<f32> = (0..1000)
            .map(|i| ((i as f32 / 999.0) * 2.0 - 1.0) * 0.005)
            .collect();
        let mean: f32 = noise
            .iter()
            .map(|&n| compand.inverse(compand.forward([n; 3]))[0])
            .sum::<f32>()
            / noise.len() as f32;
        assert!(mean.abs() < 1e-5, "mean bias {mean}");
    }

    #[test]
    fn rendered_prepare_and_invert_round_trips_pseudo_scene() {
        let linear = [0.25f32, 0.5, 0.8];
        let pseudo = develop::rendered::scene_from_rendered(linear);
        let im = sample_image(4, 4, Source::Rendered, vec![pseudo; 16]);
        let prepared = prepare_input(&im, Cancel::NEVER).unwrap();
        assert!(matches!(prepared.transform, DomainTransform::Rendered));
        for &p in &prepared.pixels {
            for c in 0..3 {
                assert!((p[c] - linear[c]).abs() < 1e-3, "{p:?} vs {linear:?}");
            }
            let back = prepared.transform.invert_pixel(p);
            for c in 0..3 {
                assert!((back[c] - pseudo[c]).abs() < 2e-3, "{back:?} vs {pseudo:?}");
            }
        }
    }

    #[test]
    fn assembled_2x_image_has_no_arc_cycle_and_reuses_recovered_pixels() {
        let plain = sample_image(8, 6, Source::Raw, vec![[0.2; 3]; 48]);
        let assembled = assemble(&plain, vec![[0.2; 3]; 16 * 12]).unwrap();
        assert_eq!((assembled.width, assembled.height), (16, 12));
        assert_eq!(
            (assembled.metadata.width, assembled.metadata.height),
            (16, 12)
        );
        assert!(Arc::ptr_eq(
            &plain.metadata.lateral_ca,
            &assembled.metadata.lateral_ca
        ));
        let rec = assembled.recovered.get().expect("recovered twin set");
        assert!(assembled.pixels.shares_buffer(&rec.pixels));
        assert!(rec.recovered.get().is_none(), "twin must not cycle");
        let weak = Arc::downgrade(&assembled);
        drop(assembled);
        assert!(
            weak.upgrade().is_none(),
            "2x CameraImage leaked an Arc cycle"
        );
    }

    #[test]
    fn limits_accept_61mp_and_reject_oversized_inputs() {
        // 61 MP full-frame (9504 × 6336 = 60.2 MP -> 19,008 × 12,672): accepted.
        assert!(check_limits(9504, 6336).is_ok());
        // > 65 MP input: rejected.
        assert!(check_limits(10_000, 7_000).is_err());
        // > 32,768 output edge (16,385 input): rejected.
        assert!(check_limits(16_385, 1000).is_err());
        assert!(check_limits(1000, 16_385).is_err());
        // Zero dims: rejected.
        assert!(check_limits(0, 100).is_err());
    }
}
