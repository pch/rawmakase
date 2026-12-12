//! Lightroom's per-panel switches: a panel switched off keeps its settings but renders
//! as if they were at their defaults.
//!
//! Lightroom stores one `Enable*` flag per panel in each photo's develop settings. The
//! settings each switch covers follow the panel layout Lightroom Classic 15 names in
//! its own history (the Basic panel and crop have no switch).
use super::recipe::Recipe;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A Develop panel with a switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Panel {
    ToneCurve,
    ColorMixer,
    BlackWhiteMix,
    ColorGrading,
    Detail,
    LensCorrections,
    Transform,
    Effects,
    Calibration,
    SpotRemoval,
    RedEye,
    Masks,
}

/// Whether a panel's settings are applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelState {
    On,
    Off,
}

impl Panel {
    pub const ALL: [Panel; 12] = [
        Panel::ToneCurve,
        Panel::ColorMixer,
        Panel::BlackWhiteMix,
        Panel::ColorGrading,
        Panel::Detail,
        Panel::LensCorrections,
        Panel::Transform,
        Panel::Effects,
        Panel::Calibration,
        Panel::SpotRemoval,
        Panel::RedEye,
        Panel::Masks,
    ];
    /// Lightroom's develop-settings keys for this switch; the first is the one written.
    /// Masks have one switch since Lightroom 11 and three for the older local tools,
    /// which RAWmakase converts into the same masks.
    pub fn lightroom_keys(self) -> &'static [&'static str] {
        match self {
            Panel::ToneCurve => &["EnableToneCurve"],
            Panel::ColorMixer => &["EnableColorAdjustments"],
            Panel::BlackWhiteMix => &["EnableGrayscaleMix"],
            Panel::ColorGrading => &["EnableSplitToning"],
            Panel::Detail => &["EnableDetail"],
            Panel::LensCorrections => &["EnableLensCorrections"],
            Panel::Transform => &["EnableTransform"],
            Panel::Effects => &["EnableEffects"],
            Panel::Calibration => &["EnableCalibration"],
            Panel::SpotRemoval => &["EnableRetouch"],
            Panel::RedEye => &["EnableRedEye"],
            Panel::Masks => &[
                "EnableMaskGroupBasedCorrections",
                "EnablePaintBasedCorrections",
                "EnableGradientBasedCorrections",
                "EnableCircularGradientBasedCorrections",
            ],
        }
    }
    /// Whether `after` differs from `before` only in this panel's settings, as an
    /// edit in the panel leaves it.
    pub fn holds_change(self, before: &Recipe, after: &Recipe) -> bool {
        if before == after {
            return false;
        }
        let defaults = Recipe::default();
        let (mut a, mut b) = (before.clone(), after.clone());
        self.bypass(&mut a, &defaults);
        self.bypass(&mut b, &defaults);
        // The camera's built-in correction stays through the bypass, but Enable
        // Profile Corrections sets it with the profile, so it is the panel's too.
        if self == Panel::LensCorrections {
            a.lens_builtin = b.lens_builtin;
        }
        a == b
    }
    /// Whether `r` holds settings of this panel other than those of `defaults`,
    /// such as the open photo's raw defaults.
    pub fn is_edited(self, r: &Recipe, defaults: &Recipe) -> bool {
        let mut x = r.clone();
        self.copy_settings(&mut x, defaults);
        x != *r
    }
    /// Sets this panel's settings in `r` to those of `src`. This is the one list of
    /// the settings each switch covers.
    fn copy_settings(self, r: &mut Recipe, src: &Recipe) {
        let (e, s) = (&mut r.effects, &src.effects);
        match self {
            Panel::ToneCurve => {
                r.curve = src.curve.clone();
                r.curve_saturation = src.curve_saturation;
                e.channels = s.channels.clone();
                e.parametric = s.parametric;
                e.splits = s.splits;
            }
            Panel::ColorMixer => {
                r.hsl = src.hsl;
                r.point_colors = src.point_colors.clone();
            }
            Panel::BlackWhiteMix => e.gray_mix = s.gray_mix,
            Panel::ColorGrading => super::color_grading::set_defaults(r, src),
            Panel::Detail => {
                r.sharpening = src.sharpening;
                r.sharpening_radius = src.sharpening_radius;
                r.sharpening_detail = src.sharpening_detail;
                r.sharpening_masking = src.sharpening_masking;
                r.noise_luma = src.noise_luma;
                r.noise_chroma = src.noise_chroma;
                r.ai_denoise = src.ai_denoise;
                e.luma_detail = s.luma_detail;
                e.luma_contrast = s.luma_contrast;
                e.chroma_detail = s.chroma_detail;
                e.chroma_smoothness = s.chroma_smoothness;
            }
            // The correction a camera stores in its RAW stays: Lightroom applies it
            // outside the panel's controls (inferred; not yet measured).
            Panel::LensCorrections => {
                r.lens_file_correction = src.lens_file_correction;
                r.lens_profile = src.lens_profile;
                r.lens_profile_choice = src.lens_profile_choice.clone();
                r.lens_ca = src.lens_ca;
                r.lens_distortion = src.lens_distortion;
                r.lens_vignetting = src.lens_vignetting;
                r.lens_manual_distortion = src.lens_manual_distortion;
                e.defringe = s.defringe;
                e.defringe_ranges = s.defringe_ranges;
                e.lens_vignette = s.lens_vignette;
                e.lens_vignette_midpoint = s.lens_vignette_midpoint;
            }
            Panel::Transform => {
                r.transform = src.transform;
                r.upright = src.upright.clone();
                r.constrain_crop = src.constrain_crop;
            }
            Panel::Effects => e.copy_post_crop(s),
            Panel::Calibration => {
                e.calibration = s.calibration;
                e.shadow_tint = s.shadow_tint;
            }
            Panel::SpotRemoval => r.retouch = src.retouch.clone(),
            Panel::RedEye => r.red_eye = src.red_eye.clone(),
            Panel::Masks => r.masks = src.masks.clone(),
        }
    }
    /// Sets this panel's settings in `r` to the values of `defaults`, with its
    /// amounts at zero: a panel switched off neither sharpens, reduces noise nor
    /// corrects the lens, whatever the defaults say.
    fn bypass(self, r: &mut Recipe, defaults: &Recipe) {
        self.copy_settings(r, defaults);
        match self {
            Panel::Detail => {
                r.sharpening = 0.;
                r.noise_luma = 0.;
                r.noise_chroma = 0.;
            }
            Panel::LensCorrections => {
                r.lens_profile = false;
                r.lens_ca = false;
                r.effects.defringe = [0.; 2];
                r.effects.lens_vignette = 0.;
            }
            Panel::SpotRemoval => r.retouch.clear(),
            Panel::RedEye => r.red_eye.clear(),
            Panel::Masks => r.masks.clear(),
            _ => {}
        }
    }
}

/// The panels switched off in a recipe. Every panel is on by default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelSwitches {
    off: BTreeSet<Panel>,
}

impl PanelSwitches {
    pub fn state(&self, panel: Panel) -> PanelState {
        if self.off.contains(&panel) {
            PanelState::Off
        } else {
            PanelState::On
        }
    }
    pub fn set(&mut self, panel: Panel, state: PanelState) {
        match state {
            PanelState::On => self.off.remove(&panel),
            PanelState::Off => self.off.insert(panel),
        };
    }
    pub fn all_on(&self) -> bool {
        self.off.is_empty()
    }
    pub fn switched_off(&self) -> impl Iterator<Item = Panel> + '_ {
        self.off.iter().copied()
    }
}

impl Recipe {
    /// The recipe with every switched-off panel at its defaults, as preview, export and
    /// thumbnails render it. The stored settings are unchanged.
    pub fn as_rendered(&self) -> std::borrow::Cow<'_, Recipe> {
        if self.panels.all_on() {
            return std::borrow::Cow::Borrowed(self);
        }
        let defaults = Recipe::default();
        let mut r = self.clone();
        for panel in self.panels.switched_off() {
            panel.bypass(&mut r, &defaults);
        }
        // The switches stay, so `Recipe::resolved`, which knows the camera, can also
        // turn off lens data that is only on because of the panel.
        std::borrow::Cow::Owned(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With Detail switched off, moving AI Denoise's Amount is still Detail's change
    /// (so editing it switches the panel back on), and the edit keeps the Amount.
    #[test]
    fn ai_denoise_amount_belongs_to_detail_when_it_is_off() {
        let mut before = Recipe::default();
        before.ai_denoise.enabled = true;
        before.panels.set(Panel::Detail, PanelState::Off);
        let mut after = before.clone();
        after.ai_denoise.amount = 0.8;
        assert!(Panel::Detail.holds_change(&before, &after));
        assert!(!after.as_rendered().ai_denoise.renders());
        assert_eq!(after.ai_denoise.amount, 0.8);
    }
    /// A panel is edited by a change to its own settings only, measured against the
    /// photo's defaults rather than the engine's: a raw photo's default Color noise
    /// reduction is not an edit.
    #[test]
    fn a_panel_is_edited_only_by_its_own_settings() {
        let defaults = Recipe {
            noise_chroma: 0.25,
            ..Recipe::default()
        };
        let mut r = defaults.clone();
        assert!(Panel::ALL.iter().all(|p| !p.is_edited(&r, &defaults)));
        r.exposure = 0.5;
        assert!(Panel::ALL.iter().all(|p| !p.is_edited(&r, &defaults)));
        r.sharpening = 0.6;
        let edited: Vec<_> = Panel::ALL
            .into_iter()
            .filter(|p| p.is_edited(&r, &defaults))
            .collect();
        assert_eq!(edited, [Panel::Detail]);
        // A switched-off panel's settings still count: they come back with it.
        r.panels.set(Panel::Detail, PanelState::Off);
        assert!(Panel::Detail.is_edited(&r, &defaults));
    }
    #[test]
    fn a_change_inside_one_panel_is_held_by_that_panel_alone() {
        let before = Recipe::default();
        let mut after = before.clone();
        after.effects.gray_mix[0] = 0.3;
        assert!(Panel::BlackWhiteMix.holds_change(&before, &after));
        assert!(!Panel::Detail.holds_change(&before, &after));
        after.exposure = 0.5;
        assert!(!Panel::BlackWhiteMix.holds_change(&before, &after));
        // Enable Profile Corrections sets the camera's built-in correction with it.
        let mut after = before.clone();
        after.lens_profile = !before.lens_profile;
        after.lens_builtin = !before.lens_builtin;
        assert!(Panel::LensCorrections.holds_change(&before, &after));
        let mut after = before.clone();
        after.effects.lens_vignette = -0.4;
        assert!(Panel::LensCorrections.holds_change(&before, &after));
        let mut after = before.clone();
        after.effects.grain = 0.4;
        assert!(Panel::Effects.holds_change(&before, &after));
        let mut after = before.clone();
        after.add_retouch(crate::model::retouch::RetouchOp {
            mode: crate::model::retouch::RetouchMode::Clone,
            shape: crate::model::retouch::RetouchShape::Spot {
                center: [0.3, 0.3],
                radius: 0.05,
            },
            feather: 0.5,
            opacity: 1.,
            offset: [0.2, 0.],
            patch: None,
        });
        assert!(Panel::SpotRemoval.holds_change(&before, &after));
        // Detail's reset sets the default sharpening.
        let mut before = before;
        before.sharpening = 0.35;
        let mut after = before.clone();
        after.set_sharpening_defaults();
        assert!(Panel::Detail.holds_change(&before, &after));
    }
}
