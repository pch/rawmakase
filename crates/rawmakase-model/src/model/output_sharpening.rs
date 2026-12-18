//! Post-resize output sharpening settings and kernel resolution.
//!
//! This is RAWmakase's own output sharpening, applied to the final pixels after
//! resizing, in the output color space, before watermarking and encoding. It is
//! an export choice rather than a develop setting and is never saved with an
//! edit recipe or written to XMP.

use crate::error::Invalid;
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// Minimum custom sharpening amount (0 disables sharpening).
pub const CUSTOM_AMOUNT_MIN: f32 = 0.0;
/// Maximum custom sharpening amount (Capture One scale).
pub const CUSTOM_AMOUNT_MAX: f32 = 300.0;
/// Default custom sharpening amount.
pub const CUSTOM_AMOUNT_DEFAULT: f32 = 60.0;

/// Minimum custom Gaussian blur radius, in output pixels.
pub const CUSTOM_RADIUS_MIN: f32 = 0.2;
/// Maximum custom Gaussian blur radius, in output pixels.
pub const CUSTOM_RADIUS_MAX: f32 = 3.0;
/// Default custom Gaussian blur radius, in output pixels.
pub const CUSTOM_RADIUS_DEFAULT: f32 = 0.6;

/// Minimum custom edge threshold (0 disables thresholding).
pub const CUSTOM_THRESHOLD_MIN: f32 = 0.0;
/// Maximum custom edge threshold.
pub const CUSTOM_THRESHOLD_MAX: f32 = 10.0;
/// Default custom edge threshold.
pub const CUSTOM_THRESHOLD_DEFAULT: f32 = 2.0;

/// Maximum resolved Gaussian sigma in output pixels across all media and PPI values.
pub const MAX_SIGMA: f32 = 3.5;

/// The output medium an export is sharpened for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SharpenMedia {
    #[default]
    Screen,
    MattePaper,
    GlossyPaper,
    Custom,
}

impl SharpenMedia {
    /// Every supported output medium in dialog menu order.
    pub const ALL: [Self; 4] = [
        Self::Screen,
        Self::MattePaper,
        Self::GlossyPaper,
        Self::Custom,
    ];

    /// Display label for the Export dialog menu.
    pub fn label(self) -> &'static str {
        match self {
            Self::Screen => "Screen",
            Self::MattePaper => "Matte Paper",
            Self::GlossyPaper => "Glossy Paper",
            Self::Custom => "Custom",
        }
    }

    /// Whether this medium scales its blur radius with the export's PPI.
    pub fn uses_ppi(self) -> bool {
        matches!(self, Self::MattePaper | Self::GlossyPaper)
    }
}

/// Preset strength for Screen, Matte Paper, and Glossy Paper output sharpening.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SharpenAmount {
    Low,
    #[default]
    Standard,
    High,
}

impl SharpenAmount {
    /// Every preset strength in dialog menu order.
    pub const ALL: [Self; 3] = [Self::Low, Self::Standard, Self::High];

    /// Display label for the Export dialog menu.
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Standard => "Standard",
            Self::High => "High",
        }
    }
}

/// User-facing output sharpening settings stored in `export.json` and export presets.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputSharpening {
    /// Whether post-resize output sharpening is enabled.
    pub enabled: bool,
    /// Target output medium or [`SharpenMedia::Custom`].
    pub media: SharpenMedia,
    /// Preset strength for Screen, Matte Paper, and Glossy Paper.
    pub amount: SharpenAmount,
    /// Custom sharpening strength in `0..=300`.
    pub custom_amount: f32,
    /// Custom Gaussian blur radius in output pixels (`0.2..=3.0`).
    pub custom_radius: f32,
    /// Custom edge threshold in `0..=10` (`0` sharpens all detail).
    pub custom_threshold: f32,
}

impl Default for OutputSharpening {
    fn default() -> Self {
        Self {
            enabled: false,
            media: SharpenMedia::Screen,
            amount: SharpenAmount::Standard,
            custom_amount: CUSTOM_AMOUNT_DEFAULT,
            custom_radius: CUSTOM_RADIUS_DEFAULT,
            custom_threshold: CUSTOM_THRESHOLD_DEFAULT,
        }
    }
}

impl OutputSharpening {
    /// Whether every field equals [`Self::default`] (used to omit the object from
    /// saved JSON when output sharpening has never been configured).
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Resolves these settings into concrete luminance unsharp-mask parameters for
    /// an export at `ppi` pixels per inch. Returns `None` when disabled or when
    /// Custom amount is zero.
    pub fn resolve(self, ppi: u32) -> Option<OutputSharpenParams> {
        if !self.enabled {
            return None;
        }
        let ppi_scale = ppi.clamp(72, 1200) as f32 / 300.0;
        let params = match self.media {
            SharpenMedia::Screen => match self.amount {
                SharpenAmount::Low => OutputSharpenParams {
                    sigma: 0.55,
                    amount: 0.55,
                    threshold: 0.008,
                    halo: 0.10,
                    dark: 0.65,
                },
                SharpenAmount::Standard => OutputSharpenParams {
                    sigma: 0.65,
                    amount: 0.90,
                    threshold: 0.006,
                    halo: 0.10,
                    dark: 0.65,
                },
                SharpenAmount::High => OutputSharpenParams {
                    sigma: 0.75,
                    amount: 1.35,
                    threshold: 0.004,
                    halo: 0.11,
                    dark: 0.65,
                },
            },
            SharpenMedia::GlossyPaper => match self.amount {
                SharpenAmount::Low => OutputSharpenParams {
                    sigma: (0.90 * ppi_scale).clamp(0.45, 3.0),
                    amount: 0.85,
                    threshold: 0.008,
                    halo: 0.12,
                    dark: 0.65,
                },
                SharpenAmount::Standard => OutputSharpenParams {
                    sigma: (1.10 * ppi_scale).clamp(0.50, 3.0),
                    amount: 1.30,
                    threshold: 0.006,
                    halo: 0.12,
                    dark: 0.65,
                },
                SharpenAmount::High => OutputSharpenParams {
                    sigma: (1.30 * ppi_scale).clamp(0.55, 3.0),
                    amount: 1.85,
                    threshold: 0.004,
                    halo: 0.13,
                    dark: 0.65,
                },
            },
            SharpenMedia::MattePaper => match self.amount {
                SharpenAmount::Low => OutputSharpenParams {
                    sigma: (1.20 * ppi_scale).clamp(0.55, MAX_SIGMA),
                    amount: 1.05,
                    threshold: 0.008,
                    halo: 0.13,
                    dark: 0.65,
                },
                SharpenAmount::Standard => OutputSharpenParams {
                    sigma: (1.45 * ppi_scale).clamp(0.60, MAX_SIGMA),
                    amount: 1.60,
                    threshold: 0.006,
                    halo: 0.13,
                    dark: 0.65,
                },
                SharpenAmount::High => OutputSharpenParams {
                    sigma: (1.70 * ppi_scale).clamp(0.65, MAX_SIGMA),
                    amount: 2.25,
                    threshold: 0.004,
                    halo: 0.14,
                    dark: 0.65,
                },
            },
            SharpenMedia::Custom => {
                let amt = if self.custom_amount.is_finite() {
                    self.custom_amount
                        .clamp(CUSTOM_AMOUNT_MIN, CUSTOM_AMOUNT_MAX)
                } else {
                    0.0
                };
                if amt <= 0.0 {
                    return None;
                }
                let radius = if self.custom_radius.is_finite() {
                    self.custom_radius
                        .clamp(CUSTOM_RADIUS_MIN, CUSTOM_RADIUS_MAX)
                } else {
                    CUSTOM_RADIUS_DEFAULT
                };
                let thresh = if self.custom_threshold.is_finite() {
                    self.custom_threshold
                        .clamp(CUSTOM_THRESHOLD_MIN, CUSTOM_THRESHOLD_MAX)
                } else {
                    CUSTOM_THRESHOLD_DEFAULT
                };
                OutputSharpenParams {
                    sigma: radius,
                    amount: (amt / 100.0) * 1.5,
                    threshold: (thresh / 100.0) * 0.3,
                    halo: 0.11,
                    dark: 0.65,
                }
            }
        };
        Some(params)
    }
}

/// Resolved luminance unsharp-mask parameters passed to the CPU and GPU export
/// pipelines.
///
/// The delta formula matches the engine's halo-shaped luminance unsharp mask:
/// `mask = clamp(|d| / threshold, 0, 1)` (or `1` when `threshold == 0`),
/// `shaped = d / (1 + (|d| / halo)^3)`, scaled by `amount * mask` (and `dark`
/// for negative deltas), added equally to R, G, and B in the encoded output
/// color space and clamped to `[0, 1]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputSharpenParams {
    /// Gaussian blur sigma in output pixels.
    pub sigma: f32,
    /// Effective sharpening multiplier applied to shaped high-pass detail.
    pub amount: f32,
    /// Encoded luminance high-pass below which sharpening fades to zero (`0` = none).
    pub threshold: f32,
    /// Halo-shaping knee in encoded luminance units.
    pub halo: f32,
    /// Dark-halo multiplier relative to light halos.
    pub dark: f32,
}

impl OutputSharpenParams {
    /// Validates that every parameter is finite and within safe rendering bounds.
    pub fn validate(&self) -> Result<()> {
        if !self.sigma.is_finite() || self.sigma <= 0.0 || self.sigma > MAX_SIGMA {
            return Err(Invalid::new(format!(
                "Output sharpening radius must be between 0 and {MAX_SIGMA} pixels"
            ))
            .into());
        }
        if !self.amount.is_finite() || self.amount < 0.0 || self.amount > 10.0 {
            return Err(Invalid::new("Output sharpening amount is out of range").into());
        }
        if !self.threshold.is_finite() || self.threshold < 0.0 || self.threshold > 1.0 {
            return Err(Invalid::new("Output sharpening threshold is out of range").into());
        }
        if !self.halo.is_finite() || self.halo <= 0.0 {
            return Err(Invalid::new("Output sharpening halo must be positive").into());
        }
        if !self.dark.is_finite() || !(0.0..=1.0).contains(&self.dark) {
            return Err(Invalid::new("Output sharpening dark factor is out of range").into());
        }
        Ok(())
    }

    /// Evaluates the luminance delta for high-pass `d` (luminance minus blur).
    #[inline]
    pub fn delta(&self, d: f32) -> f32 {
        let mask = if self.threshold == 0.0 {
            1.0
        } else {
            (d.abs() / self.threshold).clamp(0.0, 1.0)
        };
        let k = self.amount * mask;
        let r = d.abs() / self.halo;
        let shaped = d / (1.0 + r * r * r);
        k * if shaped < 0.0 {
            shaped * self.dark
        } else {
            shaped
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_disabled_and_resolves_to_none() {
        let s = OutputSharpening::default();
        assert!(!s.enabled);
        assert!(s.is_default());
        assert_eq!(s.resolve(240), None);
    }

    #[test]
    fn screen_ignores_ppi_and_increases_with_strength() {
        let mut s = OutputSharpening {
            enabled: true,
            media: SharpenMedia::Screen,
            amount: SharpenAmount::Low,
            ..Default::default()
        };
        let low = s.resolve(72).unwrap();
        assert_eq!(low, s.resolve(600).unwrap());

        s.amount = SharpenAmount::Standard;
        let std = s.resolve(240).unwrap();
        s.amount = SharpenAmount::High;
        let high = s.resolve(240).unwrap();

        assert!(low.amount < std.amount && std.amount < high.amount);
        assert!(low.sigma < std.sigma && std.sigma < high.sigma);
        for p in [low, std, high] {
            assert!(p.validate().is_ok());
        }
    }

    #[test]
    fn print_media_scale_radius_with_ppi() {
        for media in [SharpenMedia::GlossyPaper, SharpenMedia::MattePaper] {
            let s = OutputSharpening {
                enabled: true,
                media,
                amount: SharpenAmount::Standard,
                ..Default::default()
            };
            let at_240 = s.resolve(240).unwrap();
            let at_300 = s.resolve(300).unwrap();
            let at_600 = s.resolve(600).unwrap();
            assert!(at_240.sigma < at_300.sigma);
            assert!(at_300.sigma < at_600.sigma);
            assert!(at_600.sigma <= MAX_SIGMA);
            assert!(at_240.validate().is_ok());
            assert!(at_300.validate().is_ok());
            assert!(at_600.validate().is_ok());
        }
    }

    #[test]
    fn custom_zero_amount_disables_sharpening() {
        let s = OutputSharpening {
            enabled: true,
            media: SharpenMedia::Custom,
            custom_amount: 0.0,
            ..Default::default()
        };
        assert_eq!(s.resolve(300), None);
    }

    #[test]
    fn custom_defaults_match_screen_standard_strength() {
        let screen = OutputSharpening {
            enabled: true,
            media: SharpenMedia::Screen,
            amount: SharpenAmount::Standard,
            ..Default::default()
        }
        .resolve(300)
        .unwrap();
        let custom = OutputSharpening {
            enabled: true,
            media: SharpenMedia::Custom,
            ..Default::default()
        }
        .resolve(300)
        .unwrap();
        assert!((custom.amount - screen.amount).abs() < 1e-6);
        assert!((custom.threshold - screen.threshold).abs() < 1e-6);
        assert!(custom.validate().is_ok());
    }
}
