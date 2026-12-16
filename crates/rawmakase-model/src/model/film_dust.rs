//! AI Film Dust Removal: dust and hairs detected from visible linear negative
//! samples by the pinned `film-dust-unet` model, stored as a content-addressed
//! sparse candidate map (`asset`) so saved edits render everywhere without the
//! model installed, with adjustable Sensitivity and per-region exclusions.
//!
//! RAWmakase's own setting, with no Lightroom or XMP equivalent; omitted from
//! saved recipes at its default.
use crate::storage::bitmaps::Bitmap;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Default sensitivity (maps to the frozen v1 operating point: confidence ≥ 0.5,
/// contrast ≥ 4.0).
pub const DEFAULT_SENSITIVITY: f32 = 50.;
/// Upper bound of the Sensitivity slider.
pub const SENSITIVITY_MAX: f32 = 100.;
/// Maximum number of manually excluded points per photo.
pub const MAX_EXCLUDED: usize = 4096;

/// Identity and provenance of the persisted sparse dust map stored in the
/// catalog's `bitmaps` table (`Kind::DustMap`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilmDustAsset {
    /// Content ID (`sha256:...`) of the stored [`crate::storage::dust_maps::DustMap`].
    pub id: String,
    /// Frame width the map was detected on, in upright pixels.
    pub width: u32,
    /// Frame height the map was detected on, in upright pixels.
    pub height: u32,
    /// SHA-256 of the model pack's `dust-model.json` that produced this map.
    pub manifest_sha256: String,
    /// Whether the input met the SilverFast linear negative scanner contract
    /// (false for camera-digitized negatives or generic scans).
    #[serde(default)]
    pub within_contract: bool,
    /// Members a later release adds, preserved on round-trip.
    #[serde(flatten, default)]
    pub unknown: BTreeMap<String, serde_json::Value>,
}

impl FilmDustAsset {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            Bitmap::is_valid_id(&self.id),
            "Film dust asset ID is not a valid content hash"
        );
        ensure!(
            self.width > 0 && self.height > 0,
            "Film dust asset has empty dimensions"
        );
        ensure!(
            !self.manifest_sha256.is_empty() && self.manifest_sha256.len() <= 128,
            "Film dust asset manifest digest is invalid"
        );
        Ok(())
    }
}

/// AI Film Dust Removal setting on a [`crate::model::recipe::Recipe`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilmDust {
    pub enabled: bool,
    /// 0 to 100: higher finds fainter defects; 50 is the frozen v1 operating point.
    pub sensitivity: f32,
    /// Persisted sparse candidate map, once detection has run on this photo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<FilmDustAsset>,
    /// Image-space coordinates (`[0..1, 0..1]`) of detected regions the user
    /// clicked to exclude from healing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<[f32; 2]>,
    /// Members a later release adds, preserved on round-trip.
    #[serde(flatten)]
    pub unknown: BTreeMap<String, serde_json::Value>,
}

impl Default for FilmDust {
    fn default() -> Self {
        Self {
            enabled: false,
            sensitivity: DEFAULT_SENSITIVITY,
            asset: None,
            excluded: Vec::new(),
            unknown: BTreeMap::new(),
        }
    }
}

impl FilmDust {
    /// Whether this is the default setting (omitted when serialising).
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The content ID of the persisted dust map, if any.
    pub fn asset_id(&self) -> Option<&str> {
        self.asset.as_ref().map(|a| a.id.as_str())
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.sensitivity.is_finite() && (0. ..=SENSITIVITY_MAX).contains(&self.sensitivity),
            "Film dust sensitivity out of bounds"
        );
        if let Some(asset) = &self.asset {
            asset.validate()?;
        }
        ensure!(
            self.excluded.len() <= MAX_EXCLUDED,
            "Too many excluded film dust points"
        );
        for p in &self.excluded {
            ensure!(
                p[0].is_finite()
                    && p[1].is_finite()
                    && (0. ..=1.).contains(&p[0])
                    && (0. ..=1.).contains(&p[1]),
                "Excluded film dust point out of bounds"
            );
        }
        Ok(())
    }

    /// Maps `sensitivity` (`0..=100`) to `(confidence_threshold, min_contrast)`:
    /// - `50` → exact frozen v1 operating point `(0.50, 4.0)`
    /// - `0`  → stricter `(0.70, 7.0)`
    /// - `100` → more permissive `(0.30, 1.5)` (above the `0.25` stored candidate floor)
    pub fn operating_point(&self) -> (f32, f64) {
        let s = self.sensitivity.clamp(0., SENSITIVITY_MAX);
        if s <= 50. {
            let t = s / 50.;
            let threshold = 0.70 + (0.50 - 0.70) * t;
            let contrast = 7.0 + (4.0 - 7.0) * f64::from(t);
            (threshold, contrast)
        } else {
            let t = (s - 50.) / 50.;
            let threshold = 0.50 + (0.30 - 0.50) * t;
            let contrast = 4.0 + (1.5 - 4.0) * f64::from(t);
            (threshold, contrast)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_sensitivity_is_exact_v1_operating_point() {
        let at = |s| FilmDust {
            enabled: true,
            sensitivity: s,
            ..Default::default()
        };
        assert_eq!(at(50.).operating_point(), (0.50, 4.0));
        let (t0, c0) = at(0.).operating_point();
        let (t100, c100) = at(100.).operating_point();
        assert!((t0 - 0.70).abs() < 1e-6 && (c0 - 7.0).abs() < 1e-9);
        assert!((t100 - 0.30).abs() < 1e-6 && (c100 - 1.5).abs() < 1e-9);
        assert!(t0 > 0.50 && (0.25..0.50).contains(&t100));
        assert!(c0 > 4.0 && 4.0 > c100);
    }

    #[test]
    fn validation_catches_bad_values() {
        assert!(FilmDust::default().validate().is_ok());
        assert!(
            FilmDust {
                sensitivity: 101.,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            FilmDust {
                excluded: vec![[1.2, 0.5]],
                ..Default::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn unknown_asset_fields_survive_round_trip() {
        let json = serde_json::json!({
            "enabled": true,
            "sensitivity": 50.0,
            "asset": {
                "id": format!("sha256:{}", "a".repeat(64)),
                "width": 100,
                "height": 80,
                "manifest_sha256": "b".repeat(64),
                "within_contract": true,
                "future_asset_field": 42
            },
            "future_field": "kept"
        });
        let parsed: FilmDust = serde_json::from_value(json).unwrap();
        assert!(parsed.validate().is_ok());
        let written = serde_json::to_value(&parsed).unwrap();
        assert_eq!(written["future_field"], "kept");
        assert_eq!(written["asset"]["future_asset_field"], 42);
    }
}
