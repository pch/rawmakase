//! Infrared Dust Removal: dust, hairs and scratches found in a film scan's infrared
//! plane and healed before anything else renders. RAWmakase's own, with no Lightroom
//! or XMP equivalent; saved as a top-level setting, so releases that predate it keep
//! it as an unknown setting (and render the dust untreated). Only the switch and
//! the sensitivity are saved: the mask and the healed pixels are worked out from
//! each photo's own plane.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The sensitivity a photo starts with, and the slider's middle.
pub const DEFAULT_SENSITIVITY: f32 = 50.;
/// The sensitivity's range.
pub const SENSITIVITY_MAX: f32 = 100.;

/// The setting, read leniently: a member a later release adds is kept and written
/// back as it was, rather than refusing the edit or dropping it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InfraredDust {
    pub enabled: bool,
    /// 0 to 100: higher finds fainter defects ([`Self::threshold`]). Kept while the
    /// removal is off.
    pub sensitivity: f32,
    /// Members of a later release's setting, kept as they were read.
    #[serde(flatten)]
    pub unknown: BTreeMap<String, serde_json::Value>,
}

impl Default for InfraredDust {
    fn default() -> Self {
        Self::new(false, DEFAULT_SENSITIVITY)
    }
}

impl InfraredDust {
    /// The removal on or off at `sensitivity`.
    pub const fn new(enabled: bool, sensitivity: f32) -> Self {
        Self {
            enabled,
            sensitivity,
            unknown: BTreeMap::new(),
        }
    }
    /// Whether this is the setting a photo starts with, which isn't saved.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (0. ..=SENSITIVITY_MAX).contains(&self.sensitivity),
            "Infrared dust sensitivity out of bounds"
        );
        Ok(())
    }
    /// What the sensitivity means: a pixel is a defect where its infrared falls below
    /// this fraction of its local level. 0 asks for an 8% loss, 50 for 3% and 100 for
    /// 2%, linearly in between; 50's 3% is about four times the infrared's noise in
    /// the flat sky of the one scan measured (`ir-dust` consult, variant B).
    pub fn threshold(&self) -> f32 {
        let s = self.sensitivity.clamp(0., SENSITIVITY_MAX);
        let loss = if s <= 50. {
            0.08 + (0.03 - 0.08) * s / 50.
        } else {
            0.03 + (0.02 - 0.03) * (s - 50.) / 50.
        };
        1. - loss
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_sensitivity_asks_for_a_three_percent_loss() {
        let at = |sensitivity| InfraredDust::new(true, sensitivity);
        assert!((at(50.).threshold() - 0.97).abs() < 1e-6);
        assert!((at(0.).threshold() - 0.92).abs() < 1e-6);
        assert!((at(100.).threshold() - 0.98).abs() < 1e-6);
        assert!(at(75.).threshold() > at(50.).threshold());
    }

    #[test]
    fn a_sensitivity_outside_its_range_is_refused() {
        let bad = InfraredDust::new(true, 101.);
        assert!(bad.validate().is_err());
        assert!(InfraredDust::default().validate().is_ok());
    }
}
