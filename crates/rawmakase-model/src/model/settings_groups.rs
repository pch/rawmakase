//! The settings Copy, Paste and Sync transfer between photos, in groups, listed
//! by the inspector panel that edits them.
//!
//! Every recipe setting is one of three kinds. Most belong to a group and transfer as
//! the user set them. Some are worked out for the photo they apply to (white balance
//! gains, the camera's exposure baseline, Upright's analysis, which camera profile
//! file a profile name means). The rest are the photo's own and never transfer: its
//! orientation, the preset it came from, and settings from a newer release.
use crate::model::panels::Panel;
use crate::model::recipe::Recipe;
use crate::{camera_data::Metadata, camera_profiles::CameraProfile};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

mod mask_transfer;
pub use mask_transfer::{
    Frames, GeneratedRaster, LeftOff, MaskChange, MaskChoice, MaskOutcome, MaskReport, MaskTally,
    travels,
};

/// A setting group, the smallest unit Copy Settings can choose.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingGroup {
    WhiteBalance,
    Exposure,
    Contrast,
    Highlights,
    Shadows,
    Whites,
    Blacks,
    HighDynamicRange,
    Texture,
    Clarity,
    Dehaze,
    Vibrance,
    Saturation,
    TreatmentAndProfile,
    ToneCurve,
    ColorAdjustments,
    BlackWhiteMix,
    ColorGrading,
    Sharpening,
    LuminanceNoiseReduction,
    ColorNoiseReduction,
    AiDenoise,
    AiUpscale,
    LensProfileCorrections,
    ChromaticAberration,
    LensVignetting,
    UprightMode,
    UprightTransforms,
    TransformAdjustments,
    PostCropVignetting,
    Grain,
    ProcessVersion,
    Calibration,
    SpotRemoval,
    Crop,
    Masking,
    /// Film negative conversion: RAWmakase's own, not in Lightroom's dialog. A roll's
    /// frames share their film, so Paste and Sync carry it.
    NegativeConversion,
    /// Infrared Dust Removal's switch and sensitivity: RAWmakase's own. A roll shares
    /// them, where it doesn't share spots, so it is a group apart from Spot Removal;
    /// each photo's mask is worked out from its own infrared plane.
    InfraredDustRemoval,
    /// Global extension filters (`Recipe::filters`), paired with
    /// [`Panel::ExtensionFilters`]. Never written to XMP.
    ExtensionFilters,
}

/// A section of the list Sync Scope, Copy Settings and New Develop Preset
/// show: a panel of Develop's inspector, two adjacent panels people take
/// together, or the tools. Sections follow the inspector's order, so a
/// setting is found where it is edited; their runs group what is usually
/// carried or left out together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InspectorSection {
    /// The section's name: the panel's, as its header in the inspector shows
    /// it, or what the panels it spans have in common.
    pub title: &'static str,
    /// The groups, in the inspector's order, in runs.
    pub runs: &'static [Run],
}

/// Groups of an [`InspectorSection`] listed together. A run with a title is
/// one the list can check or clear as a whole, as the inspector's subheading
/// of that name parts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub title: Option<&'static str>,
    pub groups: &'static [SettingGroup],
}

impl Run {
    const fn of(groups: &'static [SettingGroup]) -> Self {
        Self {
            title: None,
            groups,
        }
    }
    const fn titled(title: &'static str, groups: &'static [SettingGroup]) -> Self {
        Self {
            title: Some(title),
            groups,
        }
    }
}

impl InspectorSection {
    /// Every group of the section, in order.
    pub fn groups(&self) -> impl Iterator<Item = SettingGroup> + '_ {
        self.runs.iter().flat_map(|run| run.groups.iter().copied())
    }
}

impl SettingGroup {
    pub const ALL: [SettingGroup; 39] = [
        SettingGroup::WhiteBalance,
        SettingGroup::Exposure,
        SettingGroup::Contrast,
        SettingGroup::Highlights,
        SettingGroup::Shadows,
        SettingGroup::Whites,
        SettingGroup::Blacks,
        SettingGroup::HighDynamicRange,
        SettingGroup::Texture,
        SettingGroup::Clarity,
        SettingGroup::Dehaze,
        SettingGroup::Vibrance,
        SettingGroup::Saturation,
        SettingGroup::TreatmentAndProfile,
        SettingGroup::ToneCurve,
        SettingGroup::ColorAdjustments,
        SettingGroup::BlackWhiteMix,
        SettingGroup::ColorGrading,
        SettingGroup::Sharpening,
        SettingGroup::LuminanceNoiseReduction,
        SettingGroup::ColorNoiseReduction,
        SettingGroup::AiDenoise,
        SettingGroup::AiUpscale,
        SettingGroup::LensProfileCorrections,
        SettingGroup::ChromaticAberration,
        SettingGroup::LensVignetting,
        SettingGroup::UprightMode,
        SettingGroup::UprightTransforms,
        SettingGroup::TransformAdjustments,
        SettingGroup::PostCropVignetting,
        SettingGroup::Grain,
        SettingGroup::ProcessVersion,
        SettingGroup::Calibration,
        SettingGroup::SpotRemoval,
        SettingGroup::Crop,
        SettingGroup::Masking,
        SettingGroup::NegativeConversion,
        SettingGroup::InfraredDustRemoval,
        SettingGroup::ExtensionFilters,
    ];
    /// Whether this group's settings scale with a preset's Amount, so a preset
    /// holding it may offer one. Adobe's own presets with lens or chromatic
    /// aberration corrections don't. Applying an Amount also refuses some changes
    /// within groups that do scale, such as adding Point Color swatches: see
    /// `presets::amount`.
    pub fn scales_with_amount(self) -> bool {
        use SettingGroup::*;
        !matches!(
            self,
            LensProfileCorrections
                | ChromaticAberration
                | UprightMode
                | UprightTransforms
                | TransformAdjustments
                | SpotRemoval
                | Crop
                | Masking
                | HighDynamicRange
                | NegativeConversion
                | InfraredDustRemoval
                | ExtensionFilters
                | AiUpscale
        )
    }
    /// The inspector's panels, in the order it draws them, with each group under
    /// the panel that edits it. With [`SettingGroup::TOOLS`] and
    /// [`SettingGroup::MASKING`] they hold every group once. Process Version,
    /// which the inspector doesn't show, is under Calibration, as Lightroom
    /// Classic shows Process there.
    ///
    /// Basic's Tone and Presence, and White Balance on its own, are what is
    /// most often left out of a Sync, so each can be checked apart, as in
    /// Lightroom's Copy Settings. Color takes in the Color Mixer and Color
    /// Grading panels, which sit together in the inspector, so a photo's
    /// color can be carried or left out in one click, as in Lightroom.
    pub const PANELS: [InspectorSection; 10] = {
        use SettingGroup::*;
        [
            InspectorSection {
                title: "Basic",
                runs: &[
                    Run::of(&[TreatmentAndProfile, HighDynamicRange, WhiteBalance]),
                    Run::titled(
                        "Tone",
                        &[Exposure, Contrast, Highlights, Shadows, Whites, Blacks],
                    ),
                    Run::titled(
                        "Presence",
                        &[Texture, Clarity, Dehaze, Vibrance, Saturation],
                    ),
                ],
            },
            InspectorSection {
                title: "Tone Curve",
                runs: &[Run::of(&[ToneCurve])],
            },
            InspectorSection {
                title: "Color",
                runs: &[Run::of(&[ColorAdjustments, BlackWhiteMix, ColorGrading])],
            },
            InspectorSection {
                title: "Detail",
                runs: &[Run::of(&[
                    Sharpening,
                    LuminanceNoiseReduction,
                    ColorNoiseReduction,
                    AiDenoise,
                    AiUpscale,
                ])],
            },
            InspectorSection {
                title: "Lens Corrections",
                runs: &[Run::of(&[
                    LensProfileCorrections,
                    ChromaticAberration,
                    LensVignetting,
                ])],
            },
            InspectorSection {
                title: "Transform",
                runs: &[Run::of(&[
                    UprightMode,
                    UprightTransforms,
                    TransformAdjustments,
                ])],
            },
            InspectorSection {
                title: "Effects",
                runs: &[Run::of(&[PostCropVignetting, Grain])],
            },
            InspectorSection {
                title: "Calibration",
                runs: &[Run::of(&[ProcessVersion, Calibration])],
            },
            InspectorSection {
                title: "Filters",
                runs: &[Run::of(&[ExtensionFilters])],
            },
            InspectorSection {
                title: "Negative",
                runs: &[Run::of(&[NegativeConversion])],
            },
        ]
    };
    /// What the tool rail edits rather than a panel.
    pub const TOOLS: InspectorSection = {
        use SettingGroup::*;
        InspectorSection {
            title: "Tools",
            runs: &[Run::of(&[Crop, SpotRemoval, InfraredDustRemoval])],
        }
    };
    /// Masking, a section of its own: it is chosen mask by mask, so its list
    /// is the photo's masks, not settings, and it is headed by what it lists.
    pub const MASKING: InspectorSection = InspectorSection {
        title: "Masks",
        runs: &[Run::of(&[SettingGroup::Masking])],
    };
    /// The checkbox label, as in Lightroom.
    pub fn label(self) -> &'static str {
        use SettingGroup::*;
        match self {
            WhiteBalance => "White Balance",
            Exposure => "Exposure",
            Contrast => "Contrast",
            Highlights => "Highlights",
            Shadows => "Shadows",
            Whites => "White Clipping",
            Blacks => "Black Clipping",
            HighDynamicRange => "High Dynamic Range",
            Texture => "Texture",
            Clarity => "Clarity",
            Dehaze => "Dehaze",
            Vibrance => "Vibrance",
            Saturation => "Saturation",
            TreatmentAndProfile => "Treatment & Profile",
            ToneCurve => "Tone Curve",
            ColorAdjustments => "Color Adjustments",
            BlackWhiteMix => "Black & White Mix",
            ColorGrading => "Color Grading",
            Sharpening => "Sharpening",
            LuminanceNoiseReduction => "Luminance Noise Reduction",
            ColorNoiseReduction => "Color Noise Reduction",
            AiDenoise => "AI Denoise",
            AiUpscale => "AI Upscale",
            LensProfileCorrections => "Lens Profile Corrections",
            ChromaticAberration => "Chromatic Aberration",
            LensVignetting => "Lens Vignetting",
            UprightMode => "Upright Mode",
            UprightTransforms => "Upright Transforms",
            TransformAdjustments => "Transform Adjustments",
            PostCropVignetting => "Post-Crop Vignetting",
            Grain => "Grain",
            ProcessVersion => "Process Version",
            Calibration => "Calibration",
            SpotRemoval => "Spot Removal",
            Crop => "Crop",
            Masking => "Masking",
            NegativeConversion => "Negative Conversion",
            InfraredDustRemoval => "Infrared Dust Removal",
            ExtensionFilters => "Filters",
        }
    }
    /// The panel whose switch travels with this group: every group of a panel with a
    /// switch carries it.
    pub fn panel(self) -> Option<Panel> {
        use SettingGroup::*;
        Some(match self {
            ToneCurve => Panel::ToneCurve,
            ColorAdjustments => Panel::ColorMixer,
            BlackWhiteMix => Panel::BlackWhiteMix,
            ColorGrading => Panel::ColorGrading,
            Sharpening | LuminanceNoiseReduction | ColorNoiseReduction | AiDenoise | AiUpscale => {
                Panel::Detail
            }
            LensProfileCorrections | ChromaticAberration | LensVignetting => Panel::LensCorrections,
            UprightMode | UprightTransforms | TransformAdjustments => Panel::Transform,
            PostCropVignetting | Grain => Panel::Effects,
            Calibration => Panel::Calibration,
            SpotRemoval => Panel::SpotRemoval,
            Masking => Panel::Masks,
            ExtensionFilters => Panel::ExtensionFilters,
            _ => return None,
        })
    }
    /// Copies this group's settings from `from` into `to`, as the user set them.
    fn copy(self, from: &Recipe, to: &mut Recipe) {
        use SettingGroup::*;
        let (f, e) = (&from.effects, &mut to.effects);
        match self {
            WhiteBalance => {
                to.temperature = from.temperature;
                to.tint = from.tint;
                to.incremental_temperature = from.incremental_temperature;
                to.incremental_tint = from.incremental_tint;
            }
            Exposure => to.exposure = from.exposure,
            Contrast => to.contrast = from.contrast,
            Highlights => to.highlights = from.highlights,
            Shadows => to.shadows = from.shadows,
            Whites => to.whites = from.whites,
            Blacks => to.blacks = from.blacks,
            // The mode, the limit and the SDR rendition travel together; the profile
            // stays with Treatment & Profile.
            HighDynamicRange => to.hdr = from.hdr,
            Texture => {
                e.texture = f.texture;
            }
            Clarity => {
                e.clarity = f.clarity;
            }
            Dehaze => e.dehaze = f.dehaze,
            Vibrance => to.vibrance = from.vibrance,
            Saturation => to.saturation = from.saturation,
            TreatmentAndProfile => {
                to.profile = from.profile.clone();
                to.profile_amount = from.profile_amount;
                // The Treatment as it renders: a black & white profile that another
                // camera can't use still leaves the photo black & white.
                e.monochrome = from.treatment() == super::recipe::Treatment::BlackWhite;
            }
            ToneCurve => {
                to.curve = from.curve.clone();
                to.curve_saturation = from.curve_saturation;
                to.black_point = from.black_point;
                to.white_point = from.white_point;
                to.midtone = from.midtone;
                e.channels = f.channels.clone();
                e.parametric = f.parametric;
                e.splits = f.splits;
            }
            ColorAdjustments => {
                to.hsl = from.hsl;
                to.point_colors = from.point_colors.clone();
            }
            BlackWhiteMix => e.gray_mix = f.gray_mix,
            ColorGrading => {
                to.grading = from.grading;
                e.balance = f.balance;
                e.blending = f.blending;
                e.global_grade = f.global_grade;
            }
            Sharpening => {
                to.sharpening = from.sharpening;
                to.sharpening_radius = from.sharpening_radius;
                to.sharpening_detail = from.sharpening_detail;
                to.sharpening_masking = from.sharpening_masking;
            }
            LuminanceNoiseReduction => {
                to.noise_luma = from.noise_luma;
                e.luma_detail = f.luma_detail;
                e.luma_contrast = f.luma_contrast;
            }
            AiDenoise => to.ai_denoise = from.ai_denoise,
            AiUpscale => to.ai_upscale = from.ai_upscale,
            ColorNoiseReduction => {
                to.noise_chroma = from.noise_chroma;
                e.chroma_detail = f.chroma_detail;
                e.chroma_smoothness = f.chroma_smoothness;
            }
            LensProfileCorrections => {
                to.lens_builtin = from.lens_builtin;
                to.lens_file_correction = from.lens_file_correction;
                to.lens_profile = from.lens_profile;
                to.lens_profile_choice = from.lens_profile_choice.clone();
                to.lens_distortion = from.lens_distortion;
                to.lens_vignetting = from.lens_vignetting;
                to.lens_manual_distortion = from.lens_manual_distortion;
            }
            ChromaticAberration => {
                to.lens_ca = from.lens_ca;
                e.defringe = f.defringe;
                e.defringe_ranges = f.defringe_ranges;
            }
            LensVignetting => {
                e.lens_vignette = f.lens_vignette;
                e.lens_vignette_midpoint = f.lens_vignette_midpoint;
            }
            UprightMode => to.upright.mode = from.upright.mode,
            // The correction exactly as solved or analysed on the source, guides and all,
            // as Lightroom's Upright Transforms copies it.
            UprightTransforms => to.upright = from.upright.clone(),
            TransformAdjustments => to.transform = from.transform,
            PostCropVignetting => {
                e.vignette = f.vignette;
                e.vignette_midpoint = f.vignette_midpoint;
                e.vignette_roundness = f.vignette_roundness;
                e.vignette_feather = f.vignette_feather;
                e.vignette_highlights = f.vignette_highlights;
                e.vignette_style = f.vignette_style;
            }
            Grain => {
                e.grain = f.grain;
                e.grain_size = f.grain_size;
                e.grain_roughness = f.grain_roughness;
                e.grain_seed = f.grain_seed;
            }
            // One engine renders every edit: the group has nothing of its own to copy.
            ProcessVersion => {}
            Calibration => {
                e.calibration = f.calibration;
                e.shadow_tint = f.shadow_tint;
            }
            // An AI Remove spot's patch is the photo it was made on: it never
            // goes to another, and the target keeps its own.
            SpotRemoval => {
                let own: Vec<_> = to
                    .retouch
                    .drain(..)
                    .filter(|op| op.is_generated())
                    .collect();
                to.retouch = from
                    .retouch
                    .iter()
                    .filter(|op| !op.is_generated())
                    .cloned()
                    .chain(own)
                    .collect();
            }
            Crop => {
                to.crop = from.crop;
                to.straighten = from.straighten;
                to.straighten_auto = from.auto_straighten();
                to.constrain_crop = from.constrain_crop;
            }
            Masking => {
                // Copies: masks of their own wherever they are pasted, even
                // on the photo they came from, so they carry no identity
                // from its edit session. Filter `instance_id`s stay intact
                // here so `GroupSelection::changed` compares unchanged masked
                // filters as equal; `transfer` assigns fresh IDs on copy.
                to.masks = from.masks.clone();
                for mask in &mut to.masks {
                    mask.id = None;
                }
            }
            NegativeConversion => to.negative = from.negative.clone(),
            InfraredDustRemoval => to.infrared_dust = from.infrared_dust.clone(),
            ExtensionFilters => to.filters = from.filters.clone(),
        }
        if let Some(panel) = self.panel() {
            to.panels.set(panel, from.panels.state(panel));
        }
    }
}

/// Which groups a Copy, Paste or Sync transfers, and of Masking, which masks
/// ([`MaskChoice`]).
///
/// Saved as the list of its groups alone, as every release has saved it: the
/// masks left out are saved beside it by whatever keeps it (Sync Scope's in
/// the session), so a release that reads the list still reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GroupSelection {
    groups: BTreeSet<SettingGroup>,
    #[serde(skip)]
    masks: MaskChoice,
}

impl Default for GroupSelection {
    /// As Lightroom's Paste Settings: everything but spot removal and masks, which
    /// belong to the photo they were made on, and Upright Transforms, which copies the
    /// correction made for that photo rather than analysing this one.
    /// Infrared Dust Removal, which Lightroom lacks, is chosen by hand.
    fn default() -> Self {
        Self::of(SettingGroup::ALL.into_iter().filter(|g| {
            !matches!(
                g,
                SettingGroup::SpotRemoval
                    | SettingGroup::Masking
                    | SettingGroup::UprightTransforms
                    | SettingGroup::InfraredDustRemoval
            )
        }))
    }
}

impl GroupSelection {
    /// What Sync and Auto Sync start with, until the scope is changed: Paste's
    /// default without Crop, so every setting that belongs to one photo's
    /// frame (its crop, spot removal and masks) stays with it. Lightroom
    /// Classic's own Synchronize default has not been checked against this.
    pub fn sync_default() -> Self {
        let mut groups = Self::default();
        groups.set(SettingGroup::Crop, GroupInclusion::Excluded);
        groups
    }
    /// `groups`, with every mask.
    fn of(groups: impl IntoIterator<Item = SettingGroup>) -> Self {
        Self {
            groups: groups.into_iter().collect(),
            masks: MaskChoice::default(),
        }
    }
    pub fn all() -> Self {
        Self::of(SettingGroup::ALL)
    }
    pub fn none() -> Self {
        Self::of([])
    }
    pub fn contains(&self, group: SettingGroup) -> bool {
        self.groups.contains(&group)
    }
    pub fn set(&mut self, group: SettingGroup, included: GroupInclusion) {
        match included {
            GroupInclusion::Included => self.groups.insert(group),
            GroupInclusion::Excluded => self.groups.remove(&group),
        };
    }
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }
    pub fn groups(&self) -> impl Iterator<Item = SettingGroup> + '_ {
        self.groups.iter().copied()
    }
    /// Which masks Masking takes.
    pub fn masks(&self) -> &MaskChoice {
        &self.masks
    }
    pub fn masks_mut(&mut self) -> &mut MaskChoice {
        &mut self.masks
    }
    /// The groups of this selection whose own settings `after` changed from `before`:
    /// what Auto Sync takes from one History step. Each side is copied onto the same
    /// blank recipe and the copies are compared, so what copying works out from the
    /// settings (the order it gives spots, the Treatment a profile implies) is no
    /// change. A panel's switch belongs to no one group of the panel, so turning it
    /// on or off changes none of them (see [`Self::switches_changed`]).
    ///
    /// Of Masking, only the masks the step changed go, and only as much of
    /// each as changed ([`MaskChoice::changed`]).
    pub fn changed(&self, before: &Recipe, after: &Recipe) -> Self {
        let copied = |group: SettingGroup, from: &Recipe| {
            let mut to = Recipe::default();
            group.copy(from, &mut to);
            to.panels = Default::default();
            to
        };
        let masks = self
            .contains(SettingGroup::Masking)
            .then(|| self.masks.changed(&before.masks, &after.masks))
            .flatten();
        let mut changed = Self::of(self.groups().filter(|group| {
            *group != SettingGroup::Masking && copied(*group, before) != copied(*group, after)
        }));
        if let Some(masks) = masks {
            changed.set(SettingGroup::Masking, GroupInclusion::Included);
            changed.masks = masks;
        }
        changed
    }
    /// The panels of this selection's groups whose switch `after` turned on or off
    /// from `before`.
    pub fn switches_changed(&self, before: &Recipe, after: &Recipe) -> BTreeSet<Panel> {
        self.groups()
            .filter_map(SettingGroup::panel)
            .filter(|panel| before.panels.state(*panel) != after.panels.state(*panel))
            .collect()
    }
    /// Every group but this selection's.
    pub fn complement(&self) -> Self {
        Self::of(
            SettingGroup::ALL
                .into_iter()
                .filter(|group| !self.contains(*group)),
        )
    }
    /// Copies this selection's settings from `from` into `to` as the user set them,
    /// with their panels' switches. Unlike [`transfer`], it works nothing out for
    /// another photo: both recipes are of the same one.
    pub fn copy_as_set(&self, from: &Recipe, to: &mut Recipe) {
        let copying_ai_denoise = self.contains(SettingGroup::AiDenoise);
        let copying_ai_upscale = self.contains(SettingGroup::AiUpscale);
        if to.ai_denoise.enabled
            && ((copying_ai_denoise && !from.ai_denoise.enabled)
                || (copying_ai_upscale && from.ai_upscale.enabled && !copying_ai_denoise))
        {
            to.switch_ai_denoise(false);
        }
        if copying_ai_denoise
            && from.ai_denoise.enabled
            && !copying_ai_upscale
            && to.ai_upscale.enabled
        {
            to.ai_upscale.enabled = false;
        }
        for group in self.groups() {
            group.copy(from, to);
        }
        if to.ai_denoise.enabled && to.ai_upscale.enabled {
            to.ai_upscale.enabled = false;
        }
    }
    /// Adds `other`'s groups to this selection: the selection of a step,
    /// joined with the next step's ([`Self::changed`]), so both go as one.
    pub fn add(&mut self, other: &Self) {
        match (
            self.contains(SettingGroup::Masking),
            other.contains(SettingGroup::Masking),
        ) {
            (true, true) => self.masks.add(&other.masks),
            (false, true) => self.masks = other.masks.clone(),
            _ => {}
        }
        self.groups.extend(other.groups());
    }
    /// Whether [`transfer`] reads the target photo's [`Metadata`].
    pub fn needs_target_metadata(&self) -> bool {
        self.contains(SettingGroup::AiDenoise)
            || self.contains(SettingGroup::LensProfileCorrections)
            || self.contains(SettingGroup::WhiteBalance)
            || self.contains(SettingGroup::TreatmentAndProfile)
            || self.contains(SettingGroup::NegativeConversion)
            || self.contains(SettingGroup::TransformAdjustments)
            || self.contains(SettingGroup::ProcessVersion)
            // A brush goes only to a frame of its photo's shape.
            || self.contains(SettingGroup::Masking)
    }
    /// Whether [`transfer`] reads the target photo's installed camera profiles.
    pub fn needs_target_profiles(&self) -> bool {
        self.contains(SettingGroup::TreatmentAndProfile)
    }
}

/// Whether a group is part of a selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupInclusion {
    Included,
    Excluded,
}

/// The photo settings are transferred to: its camera, and the camera profiles
/// imported for it.
#[derive(Clone, Copy)]
pub struct Target<'a> {
    pub metadata: &'a Metadata,
    pub profiles: &'a [Arc<CameraProfile>],
}

/// The target's new recipe, and what could not transfer as it was.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transferred {
    pub recipe: Recipe,
    pub notes: Vec<String>,
    /// What became of each mask sent, for a batch to sum up over its photos
    /// ([`MaskTally`]).
    pub masks: Vec<MaskReport>,
}

/// The photo settings come from: its recipe and its camera.
#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub recipe: &'a Recipe,
    pub metadata: &'a Metadata,
}

/// The shape of a photo's frame as displayed, width over height, which a brush
/// stroke needs to land where it was drawn: `None` when the photo's size isn't
/// known.
fn frame_shape(r: &Recipe, m: &Metadata) -> Option<f32> {
    if m.width == 0 || m.height == 0 {
        return None;
    }
    let aspect = crate::model::image_frame::ImageFrame::for_metadata(m).aspect();
    // Turned a quarter by the user, the displayed frame is the other way up.
    Some(if r.rotation % 2 == 1 {
        1. / aspect
    } else {
        aspect
    })
}

/// How a photo is turned and flipped for display (see [`crate::model::transform::display_axes`]).
fn display_axes(r: &Recipe, m: &Metadata) -> [[f32; 2]; 2] {
    let (turns, flip_x, flip_y) =
        crate::model::image_frame::ImageFrame::for_metadata(m).displayed(r);
    crate::model::transform::display_axes(turns, flip_x, flip_y)
}

/// Automatic model features (`FEATURE_SUBJECT`, `FEATURE_SKY`) that transferring
/// `source`'s masks in `selection` over `to` needs generated for `target`.
pub fn needed_mask_features(
    source: Source<'_>,
    to: &Recipe,
    selection: &GroupSelection,
    target_metadata: &Metadata,
) -> Vec<&'static str> {
    if !selection.contains(SettingGroup::Masking) {
        return Vec::new();
    }
    let frames = Frames {
        source: frame_shape(source.recipe, source.metadata),
        target: frame_shape(to, target_metadata),
    };
    mask_transfer::needed_features(&source.recipe.masks, &to.masks, &selection.masks, frames)
}

/// The source's settings in `selection` applied over `to`, with everything that depends
/// on the photo worked out again for `target`. A Lensfun lens takes the target's camera
/// as `lensfun`, the database installed now, knows it.
pub fn transfer(
    source: Source<'_>,
    to: &Recipe,
    selection: &GroupSelection,
    target: Target<'_>,
    lensfun: &crate::lens::lensfun::installed::Handle,
) -> Transferred {
    transfer_with(source, to, selection, target, lensfun, &BTreeMap::new())
}

/// Like [`transfer`], supplying `generated` rasters for automatic model masks
/// (`FEATURE_SUBJECT`, `FEATURE_SKY`) the target photo does not yet have.
pub fn transfer_with(
    source: Source<'_>,
    to: &Recipe,
    selection: &GroupSelection,
    target: Target<'_>,
    lensfun: &crate::lens::lensfun::installed::Handle,
    generated: &BTreeMap<&'static str, GeneratedRaster>,
) -> Transferred {
    let from = source.recipe;
    let mut recipe = to.clone();
    let mut notes = Vec::new();
    let m = target.metadata;
    // AI Denoise works on a RAW's mosaic: a rendered file keeps its own setting, which a
    // RAW's would leave on with nothing to run (and its export failing). The group is
    // not copied at all, so it does not carry the Detail panel's switch either.
    let skip_ai = selection.contains(SettingGroup::AiDenoise) && m.is_rendered();
    if skip_ai && from.ai_denoise != to.ai_denoise {
        notes.push("AI Denoise applies to RAW files only".into());
    }
    // Enforce mutual exclusion between AI Denoise and AI Upscale on Paste/Sync:
    // enabling AI Upscale clears an existing AI Denoise (restoring default color NR
    // before any selected ColorNoiseReduction group is copied), and symmetrically
    // enabling AI Denoise clears an existing AI Upscale so `Recipe::validate()` holds.
    let copying_ai_denoise = selection.contains(SettingGroup::AiDenoise) && !skip_ai;
    let copying_ai_upscale = selection.contains(SettingGroup::AiUpscale);
    if recipe.ai_denoise.enabled
        && ((copying_ai_denoise && !from.ai_denoise.enabled)
            || (copying_ai_upscale && from.ai_upscale.enabled && !copying_ai_denoise))
    {
        recipe.switch_ai_denoise(false);
    }
    if copying_ai_denoise
        && from.ai_denoise.enabled
        && !copying_ai_upscale
        && recipe.ai_upscale.enabled
    {
        recipe.ai_upscale.enabled = false;
    }
    for group in selection.groups() {
        if skip_ai && group == SettingGroup::AiDenoise {
            continue;
        }
        group.copy(from, &mut recipe);
    }
    if recipe.ai_denoise.enabled && recipe.ai_upscale.enabled {
        recipe.ai_upscale.enabled = false;
    }
    // A Lensfun lens takes the target's camera, which its correction is scaled for.
    if selection.contains(SettingGroup::LensProfileCorrections) {
        recipe.lens_profile_choice.for_photo(m, lensfun);
    }
    // RAW and rendered files keep white balance in different terms (Kelvin against
    // relative) and have profiles of their own: between them, the target keeps its
    // white balance and profile, and everything else transfers.
    let separate = source.metadata.is_rendered() != m.is_rendered()
        && (selection.contains(SettingGroup::WhiteBalance)
            || selection.contains(SettingGroup::TreatmentAndProfile));
    if separate {
        recipe.keep_white_balance_and_profile(to);
        notes.push("White balance and profile apply to RAW and rendered files separately".into());
    }
    // A conversion's film base is in the decoded values of its scan, which a RAW's
    // camera RGB and a rendered file's linear ProPhoto RGB don't share: between them,
    // the target keeps its own.
    if selection.contains(SettingGroup::NegativeConversion) {
        // Kept even when equal: the same values are in light the two don't share.
        if source.metadata.is_rendered() != m.is_rendered() {
            recipe.negative = to.negative.clone();
            if from.negative != to.negative {
                notes.push(
                    "Negative Conversion applies to RAW and rendered files separately".into(),
                );
            }
        } else {
            // In the decoded values of the photo it comes from, which a linear scan
            // (`NegativeConversion::transferred`) mustn't take for an earlier
            // release's and carry again.
            recipe.negative = from
                .negative
                .as_ref()
                .map(|n| n.transferred(source.metadata, m));
        }
    }
    // Mask by mask, matched by name, over the target's own (`mask_transfer`).
    // Copying the group above set its panel's switch; its masks are set here.
    let mut masks = Vec::new();
    if selection.contains(SettingGroup::Masking) {
        let frames = Frames {
            source: frame_shape(from, source.metadata),
            target: frame_shape(&recipe, m),
        };
        (recipe.masks, masks) =
            mask_transfer::merge(&from.masks, &to.masks, &selection.masks, frames, generated);
    }
    if selection.contains(SettingGroup::TransformAdjustments) {
        // The sliders as shown on the source photo, along the target's displayed axes.
        recipe.transform = from
            .transform
            .displayed(display_axes(from, source.metadata))
            .recorded(display_axes(&recipe, m));
    }
    // RAWmakase Standard over the target's RAWmakase Color at 100% only takes the
    // look off (a colour negative conversion's start, `Recipe::set_negative_film`),
    // and over its RAWmakase Standard changes nothing: the target takes its own
    // Color's Standard or keeps its own, and keeps its white balance and baseline
    // exposure, which that profile shares.
    let look_off = (selection.contains(SettingGroup::TreatmentAndProfile)
        && !separate
        && to.profile_amount == 1.)
        .then(|| to.profile.as_deref().zip(from.profile.as_deref()))
        .flatten()
        .and_then(|(own, incoming)| crate::camera_profiles::open::look_taken_off(own, incoming));
    if let Some(standard) = look_off.clone() {
        recipe.profile = Some(Arc::new(standard));
        recipe.profile_amount = to.profile_amount;
    } else if selection.contains(SettingGroup::TreatmentAndProfile)
        && !separate
        && let Some(profile) = &from.profile
    {
        // A profile file belongs to one photo's camera (or its DNG): use the target's of
        // that name, else the source's when it fits this camera, else keep the target's.
        // A fitted camera look is the source photo's own, never another fit of its name.
        let name = profile.name.as_str();
        let same_name = (!crate::camera_profiles::fitted::is_fitted(profile))
            .then(|| {
                target
                    .profiles
                    .iter()
                    .find(|p| p.name == name && p.ensure_camera(m).is_ok())
            })
            .flatten();
        match same_name {
            Some(p) => recipe.profile = Some(p.clone()),
            None if profile.ensure_camera(m).is_ok() => {}
            None => {
                recipe.profile = to.profile.clone();
                recipe.profile_amount = to.profile_amount;
                notes.push(format!(
                    "{name} isn't available for this camera; kept its profile"
                ));
            }
        }
    } else if selection.contains(SettingGroup::TreatmentAndProfile)
        && !separate
        && from.profile.is_none()
        && m.is_rendered()
        && to.profile.is_some()
    {
        // A rendered target (JPEG/PNG/TIFF) keeps its Embedded profile rather than
        // dropping to `profile: None` when syncing from an unprofiled source edit.
        recipe.profile = to.profile.clone();
        recipe.profile_amount = to.profile_amount;
    }
    // A Custom lens profile this camera can't use (not imported, or made for a smaller
    // sensor) is kept as the edit names it, and said, as on import.
    let embedded = recipe
        .lens_profile_choice
        .adobe()
        .is_some_and(|id| id.embedded);
    if selection.contains(SettingGroup::LensProfileCorrections)
        && (embedded
            || recipe.lens_profile_in_use(m).missing.is_some()
            || recipe.lensfun_in_use().is_some())
    {
        notes.extend(recipe.missing_lens_profile(m));
    }
    // The baseline depends on the profile; Process Version brings the target's own.
    let new_profile = selection.contains(SettingGroup::TreatmentAndProfile) && look_off.is_none();
    if new_profile || selection.contains(SettingGroup::ProcessVersion) {
        recipe.use_camera_baseline(m);
    }
    if separate {
        // The target's own white balance and profile, unchanged.
    } else if selection.contains(SettingGroup::WhiteBalance) {
        // The same Temperature and Tint mean different gains on another camera.
        recipe.update_wb(m);
        recipe.auto_white_balance = None;
    } else if new_profile {
        // A new profile maps the same gains to other Temperature and Tint values.
        recipe.sync_white_balance_controls(m);
    }
    // An angle Auto measured on the source is measured on this photo too, which keeps
    // its own until then. Lightroom copies the source's angle.
    if selection.contains(SettingGroup::Crop) && from.auto_straighten().is_some() {
        recipe.straighten = to.straighten;
        recipe.straighten_auto = Some(crate::model::transform::AutoStraighten::Pending(
            to.straighten,
        ));
    }
    // Upright's corrections are analysed from the photo as its lens corrections render
    // it: new lens settings call for a new analysis, which the editor runs.
    let exact = selection.contains(SettingGroup::UprightTransforms);
    if !exact
        && crate::model::transform::LensInputs::of(&recipe)
            != crate::model::transform::LensInputs::of(to)
    {
        // Guided solves again from this photo's guides.
        let guided = recipe.upright.mode == crate::model::transform::UprightMode::Guided;
        recipe.upright.analyse_again();
        if guided && recipe.upright.mode != crate::model::transform::UprightMode::Guided {
            notes.push(
                "New lens corrections need Guided Upright's guides drawn again; left Off".into(),
            );
        }
    }
    // Only the mode transfers: the target keeps the corrections analysed from it, and
    // the editor analyses one it lacks. Guided needs guides drawn on the photo itself;
    // Upright Transforms copies the source's correction instead.
    let upright = &mut recipe.upright;
    if selection.contains(SettingGroup::UprightMode)
        && !exact
        && upright.mode == crate::model::transform::UprightMode::Guided
        && upright.corrections.len() <= upright.mode.code()
        && upright.guides.is_empty()
    {
        upright.mode = crate::model::transform::UprightMode::Off;
        notes.push("Guided Upright needs guides drawn on this photo; left Off".into());
    }
    Transferred {
        recipe,
        notes,
        masks,
    }
}

/// Every recipe setting's kind, for the coverage test. Taken apart without `..`, so
/// adding a field to `Recipe` or `Effects` is a compile error here until it is placed.
#[cfg(test)]
pub(crate) fn every_setting(r: &Recipe) -> Vec<(&'static str, Kind)> {
    use Kind::*;
    use SettingGroup::*;
    let Recipe {
        lens_builtin: _,
        lens_file_correction: _,
        lens_profile: _,
        lens_profile_choice: _,
        lens_distortion: _,
        lens_vignetting: _,
        lens_manual_distortion: _,
        lens_ca: _,
        negative: _,
        infrared_dust: _,
        film_dust: _,
        effects,
        preset_name: _,
        profile: _,
        profile_amount: _,
        sharpening_radius: _,
        sharpening_detail: _,
        sharpening_masking: _,
        exposure: _,
        camera_exposure: _,
        temperature: _,
        tint: _,
        incremental_temperature: _,
        incremental_tint: _,
        wb: _,
        auto_white_balance: _,
        contrast: _,
        highlights: _,
        shadows: _,
        whites: _,
        blacks: _,
        black_point: _,
        white_point: _,
        midtone: _,
        curve: _,
        curve_saturation: _,
        saturation: _,
        vibrance: _,
        hsl: _,
        point_colors: _,
        grading: _,
        noise_luma: _,
        noise_chroma: _,
        ai_denoise: _,
        ai_upscale: _,
        hdr: _,
        sharpening: _,
        crop: _,
        straighten: _,
        straighten_auto: _,
        constrain_crop: _,
        transform: _,
        upright: _,
        rotation: _,
        flip_x: _,
        flip_y: _,
        retouch: _,
        red_eye: _,
        masks: _,
        filters: _,
        panels: _,
        unknown: _,
    } = r;
    let crate::model::effects::Effects {
        channels: _,
        parametric: _,
        splits: _,
        calibration: _,
        shadow_tint: _,
        monochrome: _,
        gray_mix: _,
        balance: _,
        blending: _,
        global_grade: _,
        clarity: _,
        texture: _,
        dehaze: _,
        grain: _,
        grain_size: _,
        grain_roughness: _,
        grain_seed: _,
        vignette: _,
        vignette_midpoint: _,
        vignette_roundness: _,
        vignette_feather: _,
        vignette_highlights: _,
        vignette_style: _,
        lens_vignette: _,
        lens_vignette_midpoint: _,
        defringe: _,
        defringe_ranges: _,
        luma_detail: _,
        luma_contrast: _,
        chroma_detail: _,
        chroma_smoothness: _,
    } = effects;
    vec![
        ("lens_builtin", Group(LensProfileCorrections)),
        ("lens_file_correction", Group(LensProfileCorrections)),
        ("lens_profile", Group(LensProfileCorrections)),
        ("lens_profile_choice", Group(LensProfileCorrections)),
        ("lens_distortion", Group(LensProfileCorrections)),
        ("lens_vignetting", Group(LensProfileCorrections)),
        ("lens_manual_distortion", Group(LensProfileCorrections)),
        ("lens_ca", Group(ChromaticAberration)),
        ("negative", Group(NegativeConversion)),
        ("infrared_dust", Group(InfraredDustRemoval)),
        ("filters", Group(ExtensionFilters)),
        ("film_dust", PhotosOwn),
        ("preset_name", PhotosOwn),
        ("profile", Group(TreatmentAndProfile)),
        ("profile_amount", Group(TreatmentAndProfile)),
        ("sharpening_radius", Group(Sharpening)),
        ("sharpening_detail", Group(Sharpening)),
        ("sharpening_masking", Group(Sharpening)),
        ("exposure", Group(Exposure)),
        ("camera_exposure", Derived),
        ("temperature", Group(WhiteBalance)),
        ("tint", Group(WhiteBalance)),
        ("incremental_temperature", Group(WhiteBalance)),
        ("incremental_tint", Group(WhiteBalance)),
        ("wb", Derived),
        ("auto_white_balance", Derived),
        ("contrast", Group(Contrast)),
        ("highlights", Group(Highlights)),
        ("shadows", Group(Shadows)),
        ("whites", Group(Whites)),
        ("blacks", Group(Blacks)),
        ("black_point", Group(ToneCurve)),
        ("white_point", Group(ToneCurve)),
        ("midtone", Group(ToneCurve)),
        ("curve", Group(ToneCurve)),
        ("curve_saturation", Group(ToneCurve)),
        ("saturation", Group(Saturation)),
        ("vibrance", Group(Vibrance)),
        ("hsl", Group(ColorAdjustments)),
        ("point_colors", Group(ColorAdjustments)),
        ("grading", Group(ColorGrading)),
        ("noise_luma", Group(LuminanceNoiseReduction)),
        ("noise_chroma", Group(ColorNoiseReduction)),
        ("ai_denoise", Group(AiDenoise)),
        ("ai_upscale", Group(AiUpscale)),
        ("hdr", Group(HighDynamicRange)),
        ("sharpening", Group(Sharpening)),
        ("crop", Group(Crop)),
        ("straighten", Group(Crop)),
        ("straighten_auto", Group(Crop)),
        ("constrain_crop", Group(Crop)),
        ("transform", Group(TransformAdjustments)),
        // The mode transfers; its corrections are analysed for each photo.
        ("upright", Group(UprightMode)),
        ("rotation", PhotosOwn),
        ("flip_x", PhotosOwn),
        ("flip_y", PhotosOwn),
        ("retouch", Group(SpotRemoval)),
        // As in Lightroom, whose Copy Settings has no red eye group.
        ("red_eye", PhotosOwn),
        ("masks", Group(Masking)),
        // Each switch travels with its panel's groups.
        ("panels", Derived),
        ("unknown", PhotosOwn),
        ("effects.channels", Group(ToneCurve)),
        ("effects.parametric", Group(ToneCurve)),
        ("effects.splits", Group(ToneCurve)),
        ("effects.calibration", Group(Calibration)),
        ("effects.shadow_tint", Group(Calibration)),
        ("effects.monochrome", Group(TreatmentAndProfile)),
        ("effects.gray_mix", Group(BlackWhiteMix)),
        ("effects.balance", Group(ColorGrading)),
        ("effects.blending", Group(ColorGrading)),
        ("effects.global_grade", Group(ColorGrading)),
        ("effects.clarity", Group(Clarity)),
        ("effects.texture", Group(Texture)),
        ("effects.dehaze", Group(Dehaze)),
        ("effects.grain", Group(Grain)),
        ("effects.grain_size", Group(Grain)),
        ("effects.grain_roughness", Group(Grain)),
        ("effects.grain_seed", Group(Grain)),
        ("effects.vignette", Group(PostCropVignetting)),
        ("effects.vignette_midpoint", Group(PostCropVignetting)),
        ("effects.vignette_roundness", Group(PostCropVignetting)),
        ("effects.vignette_feather", Group(PostCropVignetting)),
        ("effects.vignette_highlights", Group(PostCropVignetting)),
        ("effects.vignette_style", Group(PostCropVignetting)),
        ("effects.lens_vignette", Group(LensVignetting)),
        ("effects.lens_vignette_midpoint", Group(LensVignetting)),
        ("effects.defringe", Group(ChromaticAberration)),
        ("effects.defringe_ranges", Group(ChromaticAberration)),
        ("effects.luma_detail", Group(LuminanceNoiseReduction)),
        ("effects.luma_contrast", Group(LuminanceNoiseReduction)),
        ("effects.chroma_detail", Group(ColorNoiseReduction)),
        ("effects.chroma_smoothness", Group(ColorNoiseReduction)),
    ]
}

/// How a setting transfers (see the module documentation).
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Group(SettingGroup),
    Derived,
    PhotosOwn,
}

#[cfg(test)]
mod tests;
