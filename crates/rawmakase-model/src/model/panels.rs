//! Lightroom's per-panel switches: a panel switched off keeps its settings but renders
//! as if they were at their defaults.
//!
//! Lightroom stores one `Enable*` flag per panel in each photo's develop settings. The
//! settings each switch covers follow the panel layout Lightroom Classic 15 names in
//! its own history (the Basic panel and crop have no switch).
use super::recipe::Recipe;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Which adjustment category Develop's right rail shows inside Edit.
/// Saved by name in `session.json`; any unrecognized value reads as
/// [`Self::Basic`].
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case", from = "String")]
pub enum EditCategory {
    #[default]
    Basic,
    Color,
    Detail,
    Optics,
    Effects,
}

impl From<String> for EditCategory {
    fn from(name: String) -> Self {
        match name.as_str() {
            "color" => Self::Color,
            "detail" => Self::Detail,
            "optics" => Self::Optics,
            "effects" => Self::Effects,
            _ => Self::Basic,
        }
    }
}

impl EditCategory {
    /// Every category in its top-to-bottom order on Develop's right rail.
    pub const ALL: [Self; 5] = [
        Self::Basic,
        Self::Color,
        Self::Detail,
        Self::Optics,
        Self::Effects,
    ];
    /// Display name for tooltips, screen readers and the shortcut card.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Basic => "Basic",
            Self::Color => "Color",
            Self::Detail => "Detail",
            Self::Optics => "Optics",
            Self::Effects => "Effects",
        }
    }
    /// Next category down the rail, wrapping from [`Self::Effects`] to [`Self::Basic`].
    pub const fn next(self) -> Self {
        match self {
            Self::Basic => Self::Color,
            Self::Color => Self::Detail,
            Self::Detail => Self::Optics,
            Self::Optics => Self::Effects,
            Self::Effects => Self::Basic,
        }
    }
    /// Previous category up the rail, wrapping from [`Self::Basic`] to [`Self::Effects`].
    pub const fn prev(self) -> Self {
        match self {
            Self::Basic => Self::Effects,
            Self::Color => Self::Basic,
            Self::Detail => Self::Color,
            Self::Optics => Self::Detail,
            Self::Effects => Self::Optics,
        }
    }
    /// Whether any adjustment section in this category differs from `defaults`.
    pub fn is_edited(self, r: &Recipe, defaults: &Recipe) -> bool {
        EditSection::ALL
            .into_iter()
            .filter(|section| section.category() == self)
            .any(|section| section.is_edited(r, defaults))
    }
}

/// One adjustment section drawn inside Develop's inspector.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EditSection {
    Basic,
    ToneCurve,
    Negative,
    ColorMixer,
    ColorGrading,
    Calibration,
    Detail,
    LensCorrections,
    Transform,
    Effects,
    ExtensionFilters,
}

impl EditSection {
    pub const ALL: [Self; 11] = [
        Self::Basic,
        Self::ToneCurve,
        Self::Negative,
        Self::ColorMixer,
        Self::ColorGrading,
        Self::Calibration,
        Self::Detail,
        Self::LensCorrections,
        Self::Transform,
        Self::Effects,
        Self::ExtensionFilters,
    ];
    /// The right-rail category that owns this section.
    pub const fn category(self) -> EditCategory {
        match self {
            Self::Basic | Self::ToneCurve | Self::Negative => EditCategory::Basic,
            Self::ColorMixer | Self::ColorGrading | Self::Calibration => EditCategory::Color,
            Self::Detail => EditCategory::Detail,
            Self::LensCorrections | Self::Transform => EditCategory::Optics,
            Self::Effects | Self::ExtensionFilters => EditCategory::Effects,
        }
    }
    /// The section key used by the UI's collapsible section headers (`B&W` shares
    /// `"Color Mixer"`).
    pub const fn section_key(self) -> &'static str {
        match self {
            Self::Basic => "Basic",
            Self::ToneCurve => "Tone Curve",
            Self::Negative => "Negative",
            Self::ColorMixer => "Color Mixer",
            Self::ColorGrading => "Color Grading",
            Self::Calibration => "Calibration",
            Self::Detail => "Detail",
            Self::LensCorrections => "Lens Corrections",
            Self::Transform => "Transform",
            Self::Effects => "Effects",
            Self::ExtensionFilters => "Filters",
        }
    }
    /// Whether this section's stored settings in `r` differ from `defaults`.
    pub fn is_edited(self, r: &Recipe, d: &Recipe) -> bool {
        let (e, de) = (&r.effects, &d.effects);
        match self {
            Self::Basic => {
                r.profile != d.profile
                    || (r.profile.as_ref().is_some_and(|p| p.supports_amount())
                        && r.profile_amount != d.profile_amount)
                    || e.monochrome != de.monochrome
                    || r.hdr != d.hdr
                    || r.temperature != d.temperature
                    || r.tint != d.tint
                    || r.incremental_temperature != d.incremental_temperature
                    || r.incremental_tint != d.incremental_tint
                    || r.wb != d.wb
                    || r.exposure != d.exposure
                    || r.contrast != d.contrast
                    || r.highlights != d.highlights
                    || r.shadows != d.shadows
                    || r.whites != d.whites
                    || r.blacks != d.blacks
                    || e.texture != de.texture
                    || e.clarity != de.clarity
                    || e.dehaze != de.dehaze
                    || r.vibrance != d.vibrance
                    || r.saturation != d.saturation
            }
            Self::ToneCurve => {
                r.panels.state(Panel::ToneCurve) != d.panels.state(Panel::ToneCurve)
                    || r.curve != d.curve
                    || r.curve_saturation != d.curve_saturation
                    || e.channels != de.channels
                    || e.parametric != de.parametric
                    || e.splits != de.splits
                    || r.black_point != d.black_point
                    || r.white_point != d.white_point
                    || r.midtone != d.midtone
            }
            Self::Negative => r.negative != d.negative,
            Self::ColorMixer => {
                if r.treatment() == super::recipe::Treatment::BlackWhite {
                    r.panels.state(Panel::BlackWhiteMix) != d.panels.state(Panel::BlackWhiteMix)
                        || e.gray_mix != de.gray_mix
                } else {
                    r.panels.state(Panel::ColorMixer) != d.panels.state(Panel::ColorMixer)
                        || r.hsl != d.hsl
                        || r.point_colors != d.point_colors
                }
            }
            Self::ColorGrading => {
                r.panels.state(Panel::ColorGrading) != d.panels.state(Panel::ColorGrading)
                    || r.grading != d.grading
                    || e.global_grade != de.global_grade
                    || e.blending != de.blending
                    || e.balance != de.balance
            }
            Self::Calibration => {
                r.panels.state(Panel::Calibration) != d.panels.state(Panel::Calibration)
                    || e.calibration != de.calibration
                    || e.shadow_tint != de.shadow_tint
                    || r.camera_exposure != d.camera_exposure
            }
            Self::Detail => {
                r.panels.state(Panel::Detail) != d.panels.state(Panel::Detail)
                    || r.sharpening != d.sharpening
                    || r.sharpening_radius != d.sharpening_radius
                    || r.sharpening_detail != d.sharpening_detail
                    || r.sharpening_masking != d.sharpening_masking
                    || r.noise_luma != d.noise_luma
                    || r.noise_chroma != d.noise_chroma
                    || e.luma_detail != de.luma_detail
                    || e.luma_contrast != de.luma_contrast
                    || e.chroma_detail != de.chroma_detail
                    || e.chroma_smoothness != de.chroma_smoothness
                    || r.ai_denoise != d.ai_denoise
                    || r.ai_upscale != d.ai_upscale
            }
            Self::LensCorrections => {
                r.panels.state(Panel::LensCorrections) != d.panels.state(Panel::LensCorrections)
                    || r.lens_ca != d.lens_ca
                    || r.lens_builtin != d.lens_builtin
                    || r.lens_profile != d.lens_profile
                    || r.lens_profile_choice != d.lens_profile_choice
                    || r.lens_file_correction != d.lens_file_correction
                    || r.lens_distortion != d.lens_distortion
                    || r.lens_vignetting != d.lens_vignetting
                    || r.lens_manual_distortion != d.lens_manual_distortion
                    || e.defringe != de.defringe
                    || e.defringe_ranges != de.defringe_ranges
                    || e.lens_vignette != de.lens_vignette
                    || e.lens_vignette_midpoint != de.lens_vignette_midpoint
            }
            Self::Transform => {
                r.panels.state(Panel::Transform) != d.panels.state(Panel::Transform)
                    || r.transform != d.transform
                    || r.upright != d.upright
                    || r.constrain_crop != d.constrain_crop
            }
            Self::Effects => {
                r.panels.state(Panel::Effects) != d.panels.state(Panel::Effects)
                    || e.vignette != de.vignette
                    || e.vignette_midpoint != de.vignette_midpoint
                    || e.vignette_roundness != de.vignette_roundness
                    || e.vignette_feather != de.vignette_feather
                    || e.vignette_highlights != de.vignette_highlights
                    || e.vignette_style != de.vignette_style
                    || e.grain != de.grain
                    || e.grain_size != de.grain_size
                    || e.grain_roughness != de.grain_roughness
            }
            Self::ExtensionFilters => {
                r.panels.state(Panel::ExtensionFilters) != d.panels.state(Panel::ExtensionFilters)
                    || r.filters != d.filters
            }
        }
    }
}

/// The section keys (`"Basic"`, `"Color Mixer"`, …) whose stored settings in `r`
/// differ from `defaults`.
pub fn edited_section_keys(r: &Recipe, defaults: &Recipe) -> BTreeSet<String> {
    EditSection::ALL
        .into_iter()
        .filter(|s| s.is_edited(r, defaults))
        .map(|s| s.section_key().to_owned())
        .collect()
}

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
    ExtensionFilters,
}

/// Whether a panel's settings are applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelState {
    On,
    Off,
}

impl Panel {
    pub const ALL: [Panel; 13] = [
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
        Panel::ExtensionFilters,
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
            // RAWmakase's own extension filters: never written to XMP.
            Panel::ExtensionFilters => &[],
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
    /// Sets this panel's settings in `r` to the values of `defaults`.
    fn bypass(self, r: &mut Recipe, defaults: &Recipe) {
        let (e, d) = (&mut r.effects, &defaults.effects);
        match self {
            Panel::ToneCurve => {
                r.curve = defaults.curve.clone();
                r.curve_saturation = defaults.curve_saturation;
                e.channels = d.channels.clone();
                e.parametric = d.parametric;
                e.splits = d.splits;
            }
            Panel::ColorMixer => {
                r.hsl = defaults.hsl;
                r.point_colors = defaults.point_colors.clone();
            }
            Panel::BlackWhiteMix => e.gray_mix = d.gray_mix,
            Panel::ColorGrading => super::color_grading::set_defaults(r, defaults),
            Panel::Detail => {
                r.sharpening = 0.;
                r.sharpening_radius = defaults.sharpening_radius;
                r.sharpening_detail = defaults.sharpening_detail;
                r.sharpening_masking = defaults.sharpening_masking;
                r.noise_luma = 0.;
                r.noise_chroma = 0.;
                // Off. The recipe this works on is a copy (`as_rendered`,
                // `holds_change`): the edit keeps its Amount for when the panel is on.
                r.ai_denoise = defaults.ai_denoise;
                r.ai_upscale = defaults.ai_upscale;
                e.luma_detail = d.luma_detail;
                e.luma_contrast = d.luma_contrast;
                e.chroma_detail = d.chroma_detail;
                e.chroma_smoothness = d.chroma_smoothness;
            }
            // The correction a camera stores in its RAW stays: Lightroom applies it
            // outside the panel's controls (inferred; not yet measured).
            Panel::LensCorrections => {
                r.lens_file_correction = defaults.lens_file_correction;
                r.lens_profile = false;
                r.lens_profile_choice = defaults.lens_profile_choice.clone();
                r.lens_ca = false;
                r.lens_distortion = defaults.lens_distortion;
                r.lens_vignetting = defaults.lens_vignetting;
                r.lens_manual_distortion = defaults.lens_manual_distortion;
                e.defringe = [0.; 2];
                e.defringe_ranges = d.defringe_ranges;
                e.lens_vignette = 0.;
                e.lens_vignette_midpoint = d.lens_vignette_midpoint;
            }
            Panel::Transform => {
                r.transform = defaults.transform;
                r.upright = defaults.upright.clone();
                r.constrain_crop = defaults.constrain_crop;
            }
            Panel::Effects => e.reset_post_crop(),
            Panel::Calibration => {
                e.calibration = d.calibration;
                e.shadow_tint = d.shadow_tint;
            }
            Panel::SpotRemoval => r.retouch.clear(),
            Panel::RedEye => r.red_eye.clear(),
            Panel::Masks => r.masks.clear(),
            Panel::ExtensionFilters => r.filters.clear(),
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

        let mut upscale_before = Recipe::default();
        upscale_before.panels.set(Panel::Detail, PanelState::Off);
        let mut upscale_after = upscale_before.clone();
        upscale_after.ai_upscale.enabled = true;
        assert!(Panel::Detail.holds_change(&upscale_before, &upscale_after));
        assert!(!upscale_after.as_rendered().ai_upscale.renders());
        assert!(upscale_after.ai_upscale.enabled);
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

    #[test]
    fn edit_category_navigation_wraps_and_deserializes_leniently() {
        assert_eq!(EditCategory::Basic.next(), EditCategory::Color);
        assert_eq!(EditCategory::Effects.next(), EditCategory::Basic);
        assert_eq!(EditCategory::Basic.prev(), EditCategory::Effects);
        assert_eq!(EditCategory::Optics.prev(), EditCategory::Detail);

        for cat in EditCategory::ALL {
            let json = serde_json::to_string(&cat).unwrap();
            let roundtrip: EditCategory = serde_json::from_str(&json).unwrap();
            assert_eq!(roundtrip, cat);
        }
        let unknown: EditCategory = serde_json::from_str("\"future_tab\"").unwrap();
        assert_eq!(unknown, EditCategory::Basic);
    }

    #[test]
    fn edit_category_reports_only_modified_sections_relative_to_defaults() {
        let mut defaults = Recipe::default();
        defaults.set_sharpening_defaults();
        defaults.set_color_noise_defaults();
        let mut r = defaults.clone();
        for cat in EditCategory::ALL {
            assert!(!cat.is_edited(&r, &defaults), "fresh default: {cat:?}");
        }
        assert!(edited_section_keys(&r, &defaults).is_empty());

        r.exposure = 0.25;
        assert!(EditCategory::Basic.is_edited(&r, &defaults));
        assert!(!EditCategory::Color.is_edited(&r, &defaults));
        assert!(edited_section_keys(&r, &defaults).contains("Basic"));

        r.hsl[0][1] = 0.3;
        assert!(EditCategory::Color.is_edited(&r, &defaults));
        assert!(edited_section_keys(&r, &defaults).contains("Color Mixer"));

        r.sharpening = 0.7;
        assert!(EditCategory::Detail.is_edited(&r, &defaults));
        assert!(edited_section_keys(&r, &defaults).contains("Detail"));

        r.lens_ca = true;
        assert!(EditCategory::Optics.is_edited(&r, &defaults));
        assert!(edited_section_keys(&r, &defaults).contains("Lens Corrections"));

        r.effects.grain = 0.2;
        assert!(EditCategory::Effects.is_edited(&r, &defaults));
        assert!(edited_section_keys(&r, &defaults).contains("Effects"));

        // Switching a panel bypass off is itself an edit against default-on RAWs.
        let mut bypassed = defaults.clone();
        bypassed.panels.set(Panel::Detail, PanelState::Off);
        assert!(EditCategory::Detail.is_edited(&bypassed, &defaults));
        assert!(edited_section_keys(&bypassed, &defaults).contains("Detail"));

        // AI Upscale lives in Detail and lights up Detail's edited dot.
        let mut upscaled = defaults.clone();
        upscaled.ai_upscale.enabled = true;
        assert!(EditCategory::Detail.is_edited(&upscaled, &defaults));
        assert!(edited_section_keys(&upscaled, &defaults).contains("Detail"));
    }
}
