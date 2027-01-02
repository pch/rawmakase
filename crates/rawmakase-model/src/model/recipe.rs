use super::panels::PanelSwitches;
use crate::model::point_color::{PointColor, SwatchView};
use crate::model::white_balance::{estimate_temperature, illuminant_camera, rendered_controls};
use crate::{camera_data::Metadata, color::curve::ToneCurve};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
/// Lightroom's white balance slider ranges for RAW files.
pub const TEMPERATURE_MIN: f32 = 2000.;
pub const TEMPERATURE_MAX: f32 = 50000.;
pub const TINT_LIMIT: f32 = 150.;
/// The Exposure a recipe may hold, in EV. The slider spans ±5; imported edits and
/// typed values may go further.
pub const EXPOSURE_LIMIT: f32 = 8.;
/// A photo's develop settings. Fields this build does not know (from a newer release)
/// are kept in `unknown` and saved again, so an older build never drops them; the
/// selectors of earlier releases' engines and operators are dropped as they are read.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Recipe {
    /// Apply the lens correction the camera stored in the RAW. Missing in older
    /// recipes, which therefore render without it.
    #[serde(default)]
    pub lens_builtin: bool,
    /// Apply the lens correction the file always carries
    /// ([`Self::fixed_lens_correction`]: a DNG's opcodes, the makers' `default_on`
    /// data). On by default and saved only when off, so every edit made before the
    /// switch existed renders as it did. Off, the photo renders and is measured
    /// without it; corrections that follow Enable Profile Corrections are not
    /// affected.
    #[serde(skip_serializing_if = "is_true")]
    pub lens_file_correction: bool,
    /// Lightroom's Enable Profile Corrections: use an imported Adobe lens profile that
    /// matches the lens, in place of the built-in correction.
    #[serde(default)]
    pub lens_profile: bool,
    /// Lightroom's profile Setup and the profile the edit names. Omitted at Default
    /// with no profile named, so releases that predate it read the recipe.
    #[serde(
        default,
        skip_serializing_if = "crate::lens::choice::LensProfileChoice::is_default"
    )]
    pub lens_profile_choice: crate::lens::choice::LensProfileChoice,
    /// Profile correction amounts, Lightroom's Distortion and Vignetting sliders
    /// (0–2, 1 = 100).
    #[serde(default = "one")]
    pub lens_distortion: f32,
    #[serde(default = "one")]
    pub lens_vignetting: f32,
    /// Lightroom's manual Distortion (Lens Corrections > Manual,
    /// `crs:LensManualDistortionAmount` / 100, −1 to 1): positive corrects barrel
    /// distortion, negative pincushion. Omitted at 0, so releases that predate it read
    /// the recipe (and keep the field when it is set).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lens_manual_distortion: f32,
    /// Lightroom's Remove Chromatic Aberration: red and blue fringing measured from the
    /// photo itself, in place of any lens data's lateral CA (`crs:AutoLateralCA`).
    #[serde(default)]
    pub lens_ca: bool,
    /// Film negative conversion: a scanned negative turned into a positive first in
    /// the per-pixel stage, before white balance (`develop::negative`). RAWmakase's
    /// own, so XMP neither reads nor writes it. Omitted when off, so a recipe without
    /// it is written as before; releases that predate it keep it as an unknown setting
    /// and render the scan as the negative it is. Saved with the decode its values are
    /// in, for a linear scan's ([`crate::model::negative::saved`]).
    #[serde(flatten, with = "crate::model::negative::saved")]
    pub negative: Option<crate::model::negative::NegativeConversion>,
    /// Infrared Dust Removal, for a film scan with an infrared plane: RAWmakase's own,
    /// so XMP neither reads nor writes it. Omitted at its default (off, at the middle
    /// sensitivity), so a recipe without it is written as before; releases that
    /// predate it keep it as an unknown setting and render the dust untreated.
    #[serde(
        default,
        skip_serializing_if = "crate::model::infrared_dust::InfraredDust::is_default"
    )]
    pub infrared_dust: crate::model::infrared_dust::InfraredDust,
    /// AI Film Dust Removal: visible-light dust and hair detection for scanned
    /// negatives, with a persisted sparse candidate map, Sensitivity and per-region
    /// exclusions. RAWmakase's own, omitted at default and ignored by XMP.
    #[serde(
        default,
        skip_serializing_if = "crate::model::film_dust::FilmDust::is_default"
    )]
    pub film_dust: crate::model::film_dust::FilmDust,
    pub effects: crate::model::effects::Effects,
    pub preset_name: String,
    /// A saved Embedded profile loads with today's tone curve (`CameraProfile::loaded`),
    /// wherever a recipe is read: sessions, the catalog, History, presets and sidecars.
    /// Written inline; a catalog stores it once and names it by id
    /// ([`crate::model::stored_recipe`]), and both forms are read.
    #[serde(deserialize_with = "loaded_profile")]
    pub profile: Option<std::sync::Arc<crate::camera_profiles::CameraProfile>>,
    /// Lightroom's Profile Amount (`crs:Look` `Amount`, 0–2, 1 = 100%): the strength of
    /// a look that supports it. Other profiles render at 100% whatever it is. Omitted
    /// at 1, so releases that predate it read the recipe.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub profile_amount: f32,
    pub sharpening_radius: f32,
    pub sharpening_detail: f32,
    pub sharpening_masking: f32,
    pub exposure: f32,
    #[serde(default)]
    pub camera_exposure: f32,
    pub temperature: f32,
    pub tint: f32,
    /// A rendered file's Temp and Tint, Lightroom's relative −100..+100 sliders; its
    /// kelvin `temperature` and `tint` stay 6500 and 0 so older builds still read the
    /// recipe. Omitted at 0, so RAW recipes save as before.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub incremental_temperature: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub incremental_tint: f32,
    pub wb: [f32; 3],
    /// Temperature and Tint that Auto white balance chose, so the WB menu shows Auto
    /// while the photo still has them: Kelvin for a RAW, the relative
    /// `incremental_temperature` and `incremental_tint` for a rendered file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_white_balance: Option<[f32; 2]>,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub black_point: f32,
    pub white_point: f32,
    pub midtone: f32,
    pub curve: ToneCurve,
    /// Lightroom's Refine Saturation (`crs:CurveRefineSaturation` / 100): how much of the
    /// saturation the master point curve adds or removes is kept. 1 is Lightroom's
    /// default; Camera Raw renders values above 1 as 1. Omitted at 1, so releases that
    /// predate it read the recipe (and keep the field when it is set).
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub curve_saturation: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub hsl: [[f32; 3]; 8],
    /// Lightroom's Point Color swatches, at most eight (`crs:PointColors` and
    /// `crs:ColorVariance`). Omitted when empty, so releases that predate it read the
    /// recipe (and keep the swatches when they are set).
    ///
    /// Swatches Camera Raw would drop, and any past the eighth, are left out as the
    /// recipe is read ([`crate::model::point_color::read_list`]) and refused on
    /// save ([`Self::validate`]).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::model::point_color::read_list"
    )]
    pub point_colors: Vec<crate::model::point_color::PointColor>,
    pub grading: [[f32; 3]; 3],
    pub noise_luma: f32,
    pub noise_chroma: f32,
    /// AI Denoise (Detail). Omitted when off at the default Amount, so releases that
    /// predate it read the recipe; any other value needs the saved format that knows it
    /// (`saved_format::schema_for`).
    #[serde(
        default,
        skip_serializing_if = "crate::model::ai_denoise::AiDenoise::is_default"
    )]
    pub ai_denoise: crate::model::ai_denoise::AiDenoise,
    /// AI Upscale (Detail): non-destructive 2× upscaling, mutually exclusive with AI
    /// Denoise. Omitted when off, so releases that predate it read the recipe; when on,
    /// saved with [`crate::model::saved_format::AI_UPSCALE_SCHEMA`].
    #[serde(
        default,
        skip_serializing_if = "crate::model::ai_upscale::AiUpscale::is_default"
    )]
    pub ai_upscale: crate::model::ai_upscale::AiUpscale,
    /// High Dynamic Range editing. Omitted when off with every value at its default,
    /// so releases that predate it read the recipe; an active HDR edit needs the saved
    /// format that knows it (`saved_format::schema_for`).
    #[serde(
        default,
        skip_serializing_if = "crate::model::hdr::HdrSettings::is_default"
    )]
    pub hdr: crate::model::hdr::HdrSettings,
    pub sharpening: f32,
    pub crop: [f32; 4],
    pub straighten: f32,
    /// Whether `straighten` is the Crop panel's Auto, which Copy, Paste and Sync of the
    /// Crop measure on each photo again; see [`Recipe::auto_straighten`]. Omitted
    /// when none, so releases that predate it read the recipe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub straighten_auto: Option<crate::model::transform::AutoStraighten>,
    /// Lightroom's Constrain Crop (`crs:CropConstrainToWarp`): the crop as rendered
    /// shrinks, keeping its aspect, to leave out the white areas Upright, the Transform
    /// sliders and manual Distortion uncover. `crop` stays as the user set it. Omitted
    /// when off, so releases that predate it read the recipe.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub constrain_crop: bool,
    /// Transform panel sliders.
    #[serde(default)]
    pub transform: crate::model::transform::Transform,
    /// Lightroom's Upright, applied before the Transform sliders.
    #[serde(
        default,
        skip_serializing_if = "crate::model::transform::Upright::is_default"
    )]
    pub upright: crate::model::transform::Upright,
    pub rotation: u8,
    pub flip_x: bool,
    pub flip_y: bool,
    /// Heal and Clone operations, in order. Saved apart from the recipe (see
    /// [`LocalEdits`]); omitted from recipe JSON when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retouch: Vec<crate::model::retouch::RetouchOp>,
    /// Red eye corrections, in order; saved apart, as `retouch`.
    #[serde(
        default,
        skip_serializing_if = "crate::model::red_eye::RedEyeList::is_blank"
    )]
    pub red_eye: crate::model::red_eye::RedEyeList,
    /// Masks with local adjustments; saved apart, as `retouch`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub masks: Vec<crate::model::masks::MaskGroup>,
    /// Global extension filter instances, ordered within their declared stage.
    /// Omitted when empty so filterless recipes save identically to earlier schemas.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<crate::model::filters::FilterInstance>,
    /// Lightroom's panel switches; omitted while every panel is on.
    #[serde(default, skip_serializing_if = "PanelSwitches::all_on")]
    pub panels: PanelSwitches,
    /// Settings from a newer release, preserved as they were. Those of earlier
    /// releases that chose an engine or operator are dropped as they are read
    /// (`saved_format::OBSOLETE_SETTINGS`).
    #[serde(
        flatten,
        deserialize_with = "crate::model::saved_format::unknown_settings"
    )]
    pub unknown: std::collections::BTreeMap<String, serde_json::Value>,
}
/// A recipe's spot removal, red eye corrections and masks (experimental). They are saved beside the recipe,
/// not in it, so releases that predate them still read every other setting.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct LocalEdits {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub retouch: Vec<crate::model::retouch::RetouchOp>,
    #[serde(skip_serializing_if = "crate::model::red_eye::RedEyeList::is_blank")]
    pub red_eye: crate::model::red_eye::RedEyeList,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub masks: Vec<crate::model::masks::MaskGroup>,
}
impl LocalEdits {
    pub fn is_empty(&self) -> bool {
        self.retouch.is_empty() && self.red_eye.is_blank() && self.masks.is_empty()
    }
    /// Whether the retouching, red eye and masks are whole. A failure is
    /// [`crate::error::Invalid`], printed as the check that failed.
    pub fn validate(&self) -> Result<()> {
        let check = || -> Result<()> {
            crate::model::retouch::validate(&self.retouch)?;
            crate::model::red_eye::validate(&self.red_eye)?;
            crate::model::masks::validate(&self.masks)
        };
        check().map_err(|e| crate::error::Invalid::from_error(e).into())
    }
}
impl Default for Recipe {
    fn default() -> Self {
        Self {
            lens_builtin: true,
            lens_file_correction: true,
            lens_profile: false,
            lens_profile_choice: Default::default(),
            lens_distortion: 1.,
            lens_vignetting: 1.,
            lens_manual_distortion: 0.,
            lens_ca: false,
            negative: None,
            infrared_dust: Default::default(),
            film_dust: Default::default(),
            effects: Default::default(),
            preset_name: String::new(),
            profile: None,
            sharpening_radius: 0.8,
            sharpening_detail: 0.25,
            sharpening_masking: 0.35,
            exposure: 0.,
            camera_exposure: 0.,
            temperature: 6500.,
            tint: 0.,
            incremental_temperature: 0.,
            incremental_tint: 0.,
            wb: [1.; 3],
            auto_white_balance: None,
            contrast: 0.,
            highlights: 0.,
            shadows: 0.,
            whites: 0.,
            blacks: 0.,
            black_point: 0.,
            white_point: 1.,
            midtone: 1.,
            curve: ToneCurve::default(),
            curve_saturation: 1.,
            profile_amount: 1.,
            saturation: 0.,
            vibrance: 0.,
            hsl: [[0.; 3]; 8],
            point_colors: Vec::new(),
            grading: [[0.; 3]; 3],
            noise_luma: 0.,
            noise_chroma: 0.,
            ai_denoise: Default::default(),
            ai_upscale: Default::default(),
            hdr: Default::default(),
            sharpening: 0.35,
            crop: [0., 0., 1., 1.],
            straighten: 0.,
            straighten_auto: None,
            constrain_crop: false,
            transform: Default::default(),
            upright: Default::default(),
            rotation: 0,
            flip_x: false,
            flip_y: false,
            retouch: Vec::new(),
            red_eye: Default::default(),
            masks: Vec::new(),
            filters: Vec::new(),
            panels: PanelSwitches::default(),
            unknown: Default::default(),
        }
    }
}
/// Which profile a photo's starting settings use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfilePreference {
    /// Adobe Color, else Adobe Standard, else the DNG's own, else RAWmakase Color.
    Adobe,
    /// RAWmakase Color wherever it fits the camera, else as `Adobe`.
    Rawmakase,
    /// Lightroom's Camera Settings: the imported profile matching the camera's
    /// standard look (see [`camera_matching_profile`]), else as `Adobe`.
    Camera,
}
/// Names of the camera-matching profile Adobe ships for a camera's standard
/// look, by maker. RAWmakase doesn't read the picture style set in the camera,
/// so Camera Settings always starts from this one.
pub fn camera_matching_names(m: &Metadata) -> &'static [&'static str] {
    let make = m.make.trim().to_ascii_lowercase();
    if make.starts_with("fujifilm") {
        &["Camera PROVIA/Standard"]
    } else {
        &["Camera Standard"]
    }
}
/// The imported camera-matching profile for this camera's standard look.
pub fn camera_matching_profile<'a>(
    m: &Metadata,
    profiles: &'a [std::sync::Arc<crate::camera_profiles::CameraProfile>],
) -> Option<&'a std::sync::Arc<crate::camera_profiles::CameraProfile>> {
    camera_matching_names(m).iter().find_map(|name| {
        profiles
            .iter()
            .find(|p| p.name == *name && p.ensure_camera(m).is_ok())
    })
}
impl Recipe {
    /// The values [`Self::crop`] may hold. A Lightroom crop on the photo keeps its place
    /// where it reaches past the frame Straighten enlarges, so it can lie outside 0–1
    /// (`xmp/crop.rs`); the photo's size is not known here, so the range is wider than
    /// any but a long panorama turned far needs; such a crop shrinks into the enlarged
    /// frame when read.
    pub const CROP_RANGE: std::ops::RangeInclusive<f32> = -1.0..=2.0;
    /// The smallest width and height [`Self::crop`] may have, in its 0–1 coordinates.
    pub const MIN_CROP_SIZE: f32 = 0.01;
    /// The Treatment the photo renders with: Black & White by its own setting or by a
    /// black & white profile.
    pub fn treatment(&self) -> Treatment {
        // As `with_profile_adjustments` renders it, without building the look.
        if self.effects.monochrome || is_monochrome(self.profile.as_deref()) {
            Treatment::BlackWhite
        } else {
            Treatment::Color
        }
    }

    /// The look at its Profile Amount, and its internal controls added to the user's
    /// sliders without changing them.
    pub fn with_profile_adjustments(&self) -> std::borrow::Cow<'_, Self> {
        let Some((profile, look)) = self
            .profile
            .as_ref()
            .and_then(|p| Some((p, p.enhanced.as_ref()?)))
        else {
            return std::borrow::Cow::Borrowed(self);
        };
        let amount = if look.amount.is_some() {
            self.profile_amount
        } else {
            1.
        };
        let adjustments = [
            look.highlights,
            look.shadows,
            look.clarity,
            look.contrast,
            look.blacks,
        ];
        if amount == 1.
            && adjustments.iter().all(|v| *v == 0.)
            && !look.monochrome
            && look.settings.is_default()
        {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut r = self.clone();
        let mut look = look.clone();
        if amount != 1. {
            let profile = profile.at_amount(amount);
            look = profile.enhanced.clone().unwrap_or(look);
            r.profile = Some(std::sync::Arc::new(profile));
            r.profile_amount = 1.;
        }
        r.highlights = (r.highlights + look.highlights).clamp(-1., 1.);
        r.shadows = (r.shadows + look.shadows).clamp(-1., 1.);
        r.effects.clarity = (r.effects.clarity + look.clarity).clamp(-1., 1.);
        r.contrast = (r.contrast + look.contrast).clamp(-1., 1.);
        r.blacks = (r.blacks + look.blacks).clamp(-1., 1.);
        r.effects.monochrome |= look.monochrome;
        r.add_look_settings(&look.settings);
        std::borrow::Cow::Owned(r)
    }
    /// A look's Exposure, Whites, Vibrance, Saturation, color mixer, Texture and
    /// calibration added to the user's, and its vignette in place of the user's, as
    /// Camera Raw 18.7 renders them. Its parametric curve and split toning render as
    /// passes of their own.
    fn add_look_settings(&mut self, s: &crate::camera_profiles::LookSettings) {
        let add = |a: f32, b: f32| (a + b).clamp(-1., 1.);
        self.exposure = (self.exposure + s.exposure).clamp(-8., 8.);
        self.saturation = add(self.saturation, s.saturation);
        self.whites = add(self.whites, s.whites);
        self.vibrance = add(self.vibrance, s.vibrance);
        for (band, look) in self.hsl.iter_mut().zip(s.hsl) {
            for (v, l) in band.iter_mut().zip(look) {
                *v = add(*v, l);
            }
        }
        let e = &mut self.effects;
        e.texture = add(e.texture, s.texture);
        for (primary, look) in e.calibration.iter_mut().zip(s.calibration) {
            for (v, l) in primary.iter_mut().zip(look) {
                *v = add(*v, l);
            }
        }
        e.shadow_tint = add(e.shadow_tint, s.shadow_tint);
        if let Some(v) = s.vignette {
            e.vignette = v.amount.clamp(-1., 1.);
            e.vignette_midpoint = v.midpoint;
            e.vignette_feather = v.feather;
            e.vignette_roundness = v.roundness;
            e.vignette_highlights = v.highlights;
            e.vignette_style = v.style.try_into().unwrap_or_default();
        }
    }

    pub fn for_metadata(m: &Metadata) -> Self {
        Self {
            profile: crate::camera_profiles::builtin(m),
            temperature: estimate_temperature(m),
            lens_builtin: m.lens.as_ref().is_none_or(|l| l.default_on),
            // As Camera Raw: the aspect ratio chosen in the camera is the crop a
            // photo starts with, which can be widened to the whole frame. The camera
            // records it on the unrotated frame; the crop is of the photo as shown.
            crop: m.camera_crop.map_or([0., 0., 1., 1.], |c| {
                crate::model::image_frame::ImageFrame::for_metadata(m).rect_from_unrotated(c)
            }),
            ..Default::default()
        }
    }
    /// A rendered file's starting edit, as Lightroom's for JPEG and TIFF: the
    /// Embedded profile, no baseline exposure, Sharpening and Color noise
    /// reduction at 0, white balance as shot.
    pub fn for_rendered(m: &Metadata) -> Self {
        Self {
            profile: Some(std::sync::Arc::new(
                crate::camera_profiles::CameraProfile::embedded(m),
            )),
            sharpening: 0.,
            noise_chroma: 0.,
            camera_exposure: 0.,
            temperature: 6500.,
            tint: 0.,
            wb: [1.; 3],
            ..Self::default()
        }
    }
    /// What a rendered photo without a saved edit starts from: [`Self::for_rendered`],
    /// and for an HDR file an HDR edit at a limit its own light renders within
    /// (docs/records/hdr-stage4-design.md). Saved edits, Lightroom's among them, read
    /// on `for_rendered`'s settings, where a missing HDR field means HDR off, as it
    /// did before HDR files opened.
    pub fn for_new_rendered(m: &Metadata) -> Self {
        let mut recipe = Self::for_rendered(m);
        if let Some(source) = m.hdr_source {
            recipe.hdr.enabled = true;
            recipe.hdr.limit = crate::model::hdr::limit_containing(source.peak);
        }
        recipe
    }
    /// Lightroom's Adobe Default: the settings a photo starts from.
    pub fn with_profiles(
        m: &Metadata,
        profiles: &[std::sync::Arc<crate::camera_profiles::CameraProfile>],
    ) -> Self {
        Self::with_profile_preference(m, profiles, ProfilePreference::Adobe)
    }
    /// The starting settings, with the profile `preference` picks.
    pub fn with_profile_preference(
        m: &Metadata,
        profiles: &[std::sync::Arc<crate::camera_profiles::CameraProfile>],
        preference: ProfilePreference,
    ) -> Self {
        if m.is_rendered() {
            return Self::for_rendered(m);
        }
        let mut recipe = Self::for_metadata(m);
        let find = |name: &str| {
            profiles
                .iter()
                .find(|p| p.name == name && p.ensure_camera(m).is_ok())
        };
        let own = match preference {
            ProfilePreference::Adobe => None,
            ProfilePreference::Rawmakase => find(crate::camera_profiles::open::COLOR),
            ProfilePreference::Camera => camera_matching_profile(m, profiles),
        };
        // As in Lightroom: Adobe Color, else Adobe Standard. Without those, a DNG
        // keeps the profile it embeds, and any other file gets RAWmakase Color, or
        // the Camera Look fitted as the default of a photo without color data (only
        // that photo's list has one).
        if let Some(profile) = own
            .or_else(|| find("Adobe Color"))
            .or_else(|| find("Adobe Standard"))
            .or_else(|| {
                recipe
                    .profile
                    .is_none()
                    .then(|| find(crate::camera_profiles::open::COLOR))
                    .flatten()
            })
            .or_else(|| {
                recipe
                    .profile
                    .is_none()
                    .then(|| find(crate::camera_profiles::fitted::LOOK))
                    .flatten()
            })
        {
            recipe.profile = Some(profile.clone());
        }
        recipe.set_sharpening_defaults();
        recipe.set_color_noise_defaults();
        recipe.use_camera_baseline(m);
        recipe.reset_white_balance(m);
        recipe
    }
    /// Whether every setting is in its range and every part is whole. A
    /// failure is [`crate::error::Invalid`], printed as the check that failed.
    pub fn validate(&self) -> Result<()> {
        self.check()
            .map_err(|e| crate::error::Invalid::from_error(e).into())
    }
    fn check(&self) -> Result<()> {
        self.effects.validate()?;
        if let Some(negative) = &self.negative {
            negative.validate()?;
        }
        self.infrared_dust.validate()?;
        self.film_dust.validate()?;
        ensure!(
            self.lens_profile_choice
                .lensfun()
                .is_none_or(|l| l.validate()),
            "Invalid Lensfun lens profile"
        );
        ensure!(
            (0.5..=3.).contains(&self.sharpening_radius)
                && (0. ..=1.).contains(&self.sharpening_detail)
                && (0. ..=1.).contains(&self.sharpening_masking),
            "Invalid sharpening controls"
        );
        if let Some(p) = &self.profile {
            p.validate()?;
        }
        ensure!(
            (-EXPOSURE_LIMIT..=EXPOSURE_LIMIT).contains(&self.exposure)
                && self.camera_exposure.is_finite()
                && self.camera_exposure.abs() <= 5.,
            "Exposure out of bounds"
        );
        ensure!(
            (TEMPERATURE_MIN..=TEMPERATURE_MAX).contains(&self.temperature)
                && self.tint.abs() <= TINT_LIMIT,
            "White balance out of bounds"
        );
        ensure!(
            self.incremental_temperature.abs() <= 100. && self.incremental_tint.abs() <= 100.,
            "Relative white balance out of bounds"
        );
        ensure!(
            self.wb
                .iter()
                .all(|v| v.is_finite() && *v >= 0.01 && *v <= 100.),
            "Invalid white balance"
        );
        for v in [
            self.contrast,
            self.highlights,
            self.shadows,
            self.whites,
            self.blacks,
            self.saturation,
            self.vibrance,
        ] {
            ensure!(v.abs() <= 1., "Adjustment out of bounds");
        }
        ensure!(
            self.black_point >= 0.
                && self.white_point <= 1.
                && self.white_point - self.black_point >= 0.01
                && (0.1..=4.).contains(&self.midtone),
            "Invalid levels"
        );
        self.curve.validate_extended()?;
        ensure!(
            self.hsl
                .iter()
                .flatten()
                .chain(self.grading.iter().flatten())
                .all(|v| v.abs() <= 1.),
            "Invalid color adjustment"
        );
        ensure!(
            [self.noise_luma, self.noise_chroma, self.sharpening]
                .iter()
                .all(|v| (0. ..=1.).contains(v)),
            "Invalid detail adjustment"
        );
        ensure!(self.ai_denoise.is_valid(), "Invalid AI Denoise Amount");
        ensure!(
            !(self.ai_denoise.enabled && self.ai_upscale.enabled),
            "AI Denoise and AI Upscale cannot both be enabled"
        );
        self.hdr.validate()?;
        ensure!(
            self.crop.iter().all(|v| Self::CROP_RANGE.contains(v))
                && self.crop[2] - self.crop[0] >= Self::MIN_CROP_SIZE
                && self.crop[3] - self.crop[1] >= Self::MIN_CROP_SIZE,
            "Invalid crop"
        );
        ensure!(
            self.rotation < 4 && self.straighten.abs() <= 45.,
            "Invalid rotation"
        );
        ensure!(self.transform.validate(), "Invalid transform");
        ensure!(self.upright.validate(), "Invalid Upright");
        ensure!(
            (0. ..=2.).contains(&self.lens_distortion)
                && (0. ..=2.).contains(&self.lens_vignetting)
                && (-1. ..=1.).contains(&self.lens_manual_distortion),
            "Invalid lens correction amount"
        );
        ensure!(
            (0. ..=2.).contains(&self.curve_saturation),
            "Invalid Refine Saturation"
        );
        ensure!(
            (0. ..=2.).contains(&self.profile_amount),
            "Invalid Profile Amount"
        );
        ensure!(
            self.point_colors.len() <= crate::model::point_color::MAX_SWATCHES,
            "More than 8 Point Color swatches"
        );
        ensure!(
            self.point_colors
                .iter()
                .all(crate::model::point_color::PointColor::is_valid),
            "Invalid Point Color swatch"
        );
        // Every other number is range-checked above, which also rejects NaN.
        crate::model::retouch::validate(&self.retouch)?;
        crate::model::red_eye::validate(&self.red_eye)?;
        crate::model::masks::validate(&self.masks)?;
        crate::model::filters::validate_list(
            &self.filters,
            crate::model::filters::MAX_GLOBAL_FILTERS,
        )?;
        Ok(())
    }
    /// The content IDs of the stored rasters this recipe refers to: its masks'
    /// rasters and its AI Remove patches, which the asset store, edit rows,
    /// History, snapshots and catalog export keep alike.
    pub fn mask_asset_ids(&self) -> impl Iterator<Item = &str> {
        crate::model::masks::bitmap_ids(&self.masks)
            .chain(crate::model::retouch::patch_ids(&self.retouch))
            .chain(self.film_dust.asset_id())
    }
    /// Whether this recipe uses AI Film Dust Removal (persisted dust map or non-default
    /// setting), requiring [`crate::model::saved_format::FILM_DUST_SCHEMA`].
    pub fn uses_film_dust(&self) -> bool {
        !self.film_dust.is_default()
    }
    /// Whether any mask holds a Depth Range component, requiring
    /// [`crate::model::saved_format::DEPTH_RANGE_SCHEMA`].
    pub fn uses_depth_range(&self) -> bool {
        self.masks.iter().any(|g| {
            g.components
                .iter()
                .any(|c| matches!(c.shape, crate::model::masks::MaskShape::DepthRange { .. }))
        })
    }
    /// The recipe as saved, without spots and masks, and those apart.
    pub fn split_local(&self) -> (Recipe, LocalEdits) {
        let mut saved = self.clone();
        let local = LocalEdits {
            retouch: std::mem::take(&mut saved.retouch),
            red_eye: std::mem::take(&mut saved.red_eye),
            masks: std::mem::take(&mut saved.masks),
        };
        (saved, local)
    }
    /// Adds spots and masks saved apart. Ones already in the recipe (written by
    /// development builds into the recipe itself) stay when `local` has none.
    pub fn with_local(mut self, local: LocalEdits) -> Recipe {
        if !local.retouch.is_empty() {
            self.retouch = local.retouch;
        }
        if !local.red_eye.is_blank() {
            self.red_eye = local.red_eye;
        }
        if !local.masks.is_empty() {
            self.masks = local.masks;
        }
        self
    }
    /// The camera profile used for rendering. Photos without an imported or bundled
    /// profile render through the DNG ColorMatrix default.
    pub fn color_profile(
        &self,
        m: &Metadata,
    ) -> Option<std::borrow::Cow<'_, crate::camera_profiles::CameraProfile>> {
        match &self.profile {
            Some(p) => Some(std::borrow::Cow::Borrowed(p.as_ref())),
            None => crate::camera_profiles::CameraProfile::camera_matrix_default(m)
                .map(std::borrow::Cow::Owned),
        }
    }
    /// Lightroom's Enable Profile Corrections: an imported Adobe lens profile, else the
    /// correction the camera stored in the RAW. Built-in data that is off by default
    /// (Nikon's for lenses with an optional correction) follows the switch; Fuji's, a
    /// DNG's and Sony's lateral CA stay on, as in Lightroom, while Sony's remaining
    /// tables stand in for the profile (`builtin_correction`).
    pub fn set_profile_corrections(&mut self, m: &Metadata, state: ProfileCorrections) {
        self.lens_profile = state == ProfileCorrections::On;
        if m.lens.as_ref().is_some_and(|l| !l.default_on) {
            self.lens_builtin = self.lens_profile;
        }
    }
    /// The imported Adobe profile Enable Profile Corrections uses here, and the one
    /// the edit names when it isn't imported.
    pub fn lens_profile_in_use<'c, 'p>(
        &'c self,
        m: &'p Metadata,
    ) -> crate::lens::choice::Resolved<'c, 'p> {
        if !self.lens_profile {
            return Default::default();
        }
        self.lens_profile_choice.resolve(&m.lens_profiles, m)
    }
    /// Whether this recipe holds any saved global or masked extension filters.
    pub fn has_filters(&self) -> bool {
        !self.filters.is_empty()
            || self
                .masks
                .iter()
                .any(crate::model::masks::MaskGroup::has_saved_filters)
    }
    /// Whether this recipe has any enabled global or masked extension filter
    /// whose owning panel and mask are active.
    pub fn has_active_filters(&self) -> bool {
        use crate::model::panels::{Panel, PanelState};
        let global = self.panels.state(Panel::ExtensionFilters) == PanelState::On
            && self.filters.iter().any(|f| f.enabled);
        let masked = self.panels.state(Panel::Masks) == PanelState::On
            && self.masks.iter().any(|m| {
                !m.hidden && !m.components.is_empty() && m.amount > 0. && m.has_enabled_filters()
            });
        global || masked
    }
    /// Whether a mask holds non-default Color Grading settings: it is saved in
    /// a format releases before it refuse (`saved_format::schema_for`).
    pub fn uses_mask_color_grading(&self) -> bool {
        self.masks.iter().any(|m| !m.adjust.grading.is_default())
    }
    /// Whether a mask has a light of its own, requiring
    /// [`crate::model::saved_format::MASK_WHITE_BALANCE_SCHEMA`].
    pub fn uses_mask_white_balance(&self) -> bool {
        self.masks.iter().any(|m| m.adjust.white_balance.is_some())
    }
    /// Whether a Point Color swatch that renders, the photo's or a mask's, shows its
    /// selection in place of the finished photo (Visualize Range).
    pub fn visualizes_range(&self) -> bool {
        let shows = |list: &[PointColor]| list.iter().any(|p| p.view != SwatchView::Adjust);
        shows(&self.point_colors)
            || self
                .masks
                .iter()
                .any(|m| m.is_active() && shows(&m.point_colors))
    }
    /// Turns Visualize Range off for every swatch, the photo's and the masks', so that
    /// they only adjust the photo, as an export or a range mask sees it.
    pub fn without_visualization(&mut self) {
        for p in self
            .point_colors
            .iter_mut()
            .chain(self.masks.iter_mut().flat_map(|m| &mut m.point_colors))
        {
            p.view = SwatchView::Adjust;
        }
    }
    /// Whether a mask has Point Color swatches or Grain, requiring
    /// [`crate::model::saved_format::MASK_POINT_COLOR_GRAIN_SCHEMA`].
    pub fn uses_mask_point_color_or_grain(&self) -> bool {
        self.masks
            .iter()
            .any(|m| !m.point_colors.is_empty() || m.adjust.grain != 0.)
    }
    /// Whether any mask holds non-default local point curves or Refine Saturation,
    /// requiring [`crate::model::saved_format::LOCAL_CURVES_SCHEMA`].
    pub fn uses_local_curves(&self) -> bool {
        self.masks.iter().any(|m| !m.curves.is_default())
    }
    /// Whether this recipe requires [`crate::model::saved_format::EXTENSION_FILTERS_SCHEMA`]
    /// (global filters, masked filters, or the Filters panel switched off).
    pub fn uses_extension_filters(&self) -> bool {
        use crate::model::panels::{Panel, PanelState};
        self.has_filters() || self.panels.state(Panel::ExtensionFilters) == PanelState::Off
    }
    /// Removes the global extension filter at `index`, resetting
    /// [`crate::model::panels::Panel::ExtensionFilters`] to `On` when the last
    /// global filter is removed.
    pub fn remove_global_filter(
        &mut self,
        index: usize,
    ) -> Option<crate::model::filters::FilterInstance> {
        if index >= self.filters.len() {
            return None;
        }
        let removed = self.filters.remove(index);
        if self.filters.is_empty() {
            self.panels.set(
                crate::model::panels::Panel::ExtensionFilters,
                crate::model::panels::PanelState::On,
            );
        }
        Some(removed)
    }
    /// Whether a mask holds a mid-stack inversion (`invert_after`): it is saved
    /// in a format releases before it refuse (`saved_format::schema_for`).
    pub fn uses_mask_invert_after(&self) -> bool {
        self.masks
            .iter()
            .flat_map(|m| &m.components)
            .any(|c| c.invert_after)
    }
    /// Whether a mask holds an Entire Image component: it is saved in a format
    /// releases before it refuse (`saved_format::schema_for`).
    pub fn uses_entire_image_mask(&self) -> bool {
        self.masks
            .iter()
            .flat_map(|m| &m.components)
            .any(|c| matches!(c.shape, crate::model::masks::MaskShape::EntireImage))
    }
    /// Whether a mask holds a Color Range area sample: it is saved in a format
    /// releases before area samples refuse (`saved_format::schema_for`).
    pub fn uses_area_samples(&self) -> bool {
        self.masks
            .iter()
            .flat_map(|m| &m.components)
            .any(|c| c.shape.has_area_samples())
    }
    /// Whether the edit holds an AI Remove spot (a generated patch): it is saved
    /// in a format releases before AI Remove refuse (`saved_format::schema_for`,
    /// the catalog's version 7), rather than dropping the spot.
    pub fn uses_generated(&self) -> bool {
        self.retouch
            .iter()
            .any(crate::model::retouch::RetouchOp::is_generated)
    }
    /// Whether the edit renders in HDR or uses an HDR camera profile: it is saved in
    /// a format releases before HDR refuse (`saved_format::schema_for`, the catalog's
    /// version 6). Values kept while HDR is off do not count.
    pub fn uses_hdr(&self) -> bool {
        self.hdr.is_active() || self.profile.as_ref().is_some_and(|p| p.is_hdr())
    }
    /// How far the tone curves' axes go for the photo `m` is of, for the editor, its histogram
    /// and what samples them alike: to white, or four stops above it
    /// ([`crate::color::curve::TOP`]) where the edit renders a raw's HDR master, not only its
    /// SDR rendition ([`crate::model::hdr::renders`]), which also takes a profile for the
    /// camera. An HDR file's master has no curves ([`crate::model::hdr::check_hdr_file`]), so
    /// there they are the SDR rendition's. Without `m`, while a photo opens, as the edit says.
    pub fn curve_top(&self, m: Option<&Metadata>) -> f32 {
        let has_master = |m: &Metadata| {
            let profile = match &self.profile {
                Some(profile) => profile.ensure_camera(m).is_ok(),
                None => crate::camera_profiles::CameraProfile::camera_matrix_default(m).is_some(),
            };
            profile && m.hdr_source.is_none() && !m.is_rendered()
        };
        if crate::model::hdr::renders(self) && m.is_none_or(has_master) {
            crate::color::curve::TOP
        } else {
            1.
        }
    }
    /// Whether a point of the edit's own curves lies above white: it is saved in a format
    /// releases before those refuse (`saved_format::schema_for`).
    pub fn uses_extended_curves(&self) -> bool {
        (std::iter::once(&self.curve).chain(&self.effects.channels))
            .any(crate::color::curve::ToneCurve::reaches_above_white)
    }
    /// Whether the edit names a Lensfun lens, in use or not, resolved or not: it is
    /// saved in a format releases before Lensfun refuse (`saved_format::schema_for`,
    /// the catalog's version 4).
    pub fn uses_lensfun(&self) -> bool {
        self.lens_profile_choice.lensfun().is_some()
    }
    /// The Lensfun lens Enable Profile Corrections uses, when the edit chose one.
    pub fn lensfun_in_use(&self) -> Option<&crate::lens::lensfun::LensfunChoice> {
        self.lens_profile
            .then(|| self.lens_profile_choice.lensfun())
            .flatten()
    }
    /// Why Enable Profile Corrections cannot render with the profile it should here,
    /// and what renders instead, when it is on.
    pub fn missing_lens_profile(&self, m: &Metadata) -> Option<String> {
        // A DNG's opcodes by what they are to the reader, not by their format's term.
        let builtin_name = |c: &crate::optics::LensCorrection| -> String {
            if c.source == crate::optics::LensCorrection::DNG_OPCODES {
                "the lens correction stored in the file".into()
            } else {
                c.source.clone()
            }
        };
        // A Lens Corrections panel switched off renders no lens correction at all.
        let panel = self
            .panels
            .state(crate::model::panels::Panel::LensCorrections);
        if panel == crate::model::panels::PanelState::Off || !self.lens_profile {
            return None;
        }
        // A Lensfun lens renders from the calibration the edit copied, as far as it
        // covers this photo; never from an Adobe profile.
        if let Some(lensfun) = self.lensfun_in_use() {
            let applied = lensfun.apply(m);
            if applied.notes.is_empty() {
                return None;
            }
            let why = applied.notes.join("; it ");
            let profile = format!("Lensfun profile \"{}\" {why}", lensfun.name());
            return Some(match (&applied.correction, self.builtin_correction(m)) {
                (Some(_), _) => profile,
                (None, Some(builtin)) => format!("{profile}; using {}", builtin_name(builtin)),
                (None, None) => format!("{profile}; no lens correction"),
            });
        }
        let resolved = self.lens_profile_in_use(m);
        // The profile the RAW carries renders as its built-in correction.
        if let Some(id) = self.lens_profile_choice.adobe().filter(|id| id.embedded) {
            // The file's own correction switched off is not a missing one.
            let none =
                self.builtin_correction(m).is_none() && !self.file_lens_correction_left_out(m);
            return none.then(|| {
                format!(
                    "Lens profile \"{}\" comes with the camera, but this file has none; no lens correction",
                    id.label()
                )
            });
        }
        let profile = match (resolved.missing, m.lens_model.as_str()) {
            (Some(id), _) => format!("Lens profile \"{}\" isn't imported", id.label()),
            (None, _) if resolved.used.is_some() => return None,
            (None, "") => "No matching imported Adobe lens profile for this lens".to_string(),
            (None, lens) => format!("No matching imported Adobe lens profile for {lens}"),
        };
        let instead = match (resolved.used, self.builtin_correction(m)) {
            (Some(used), _) => format!("using {}", used.profile.name),
            (None, Some(builtin)) => format!("using {}", builtin_name(builtin)),
            (None, None) => "no lens correction".to_string(),
        };
        Some(format!("{profile}; {instead}"))
    }
    /// Adds a Heal or Clone operation.
    pub fn add_retouch(&mut self, op: crate::model::retouch::RetouchOp) {
        self.retouch.push(op);
    }
    /// AI Denoise's switch, as Lightroom's Denoise switch edits: switched on, manual
    /// Luminance and Color noise reduction go to 0 (Camera Raw 18.7 writes them so; the
    /// AI result has no noise left for them); switched off, Color's defaults come back
    /// while it is still at the 0 switching on left (Camera Raw restores them). Amount is
    /// kept either way.
    pub fn switch_ai_denoise(&mut self, on: bool) {
        if self.ai_denoise.enabled == on {
            return;
        }
        if on {
            self.ai_upscale.enabled = false;
        }
        self.ai_denoise.enabled = on;
        if on {
            self.noise_luma = 0.;
            self.noise_chroma = 0.;
        } else if self.noise_chroma == 0. {
            self.set_color_noise_defaults();
        }
    }
    /// AI Upscale's switch: strictly mutually exclusive with AI Denoise, leaving
    /// Sharpening and manual Noise Reduction untouched.
    pub fn switch_ai_upscale(&mut self, on: bool) {
        if self.ai_upscale.enabled == on {
            return;
        }
        if on && self.ai_denoise.enabled {
            self.switch_ai_denoise(false);
        }
        self.ai_upscale.enabled = on;
    }
    /// Color noise reduction at its defaults: Lightroom's Amount 25 for raw files
    /// (Detail and Smoothness 50).
    pub fn set_color_noise_defaults(&mut self) {
        let d = crate::model::effects::Effects::default();
        self.noise_chroma = 0.25;
        self.effects.chroma_detail = d.chroma_detail;
        self.effects.chroma_smoothness = d.chroma_smoothness;
    }
    /// The Sharpening sliders at their defaults: Lightroom's for raw files (Amount 40,
    /// Radius 1.0, Detail 25, Masking 0).
    pub fn set_sharpening_defaults(&mut self) {
        let d = crate::model::operators::SharpeningSliders::defaults();
        self.sharpening = d.amount;
        self.sharpening_radius = d.radius;
        self.sharpening_detail = d.detail;
        self.sharpening_masking = d.masking;
    }
    /// The built-in correction this edit renders when no Adobe profile is in use: with
    /// Enable Profile Corrections on, the camera's fuller data where it has some (Sony's
    /// tables, standing in for the Adobe profile Lightroom would use), else what the
    /// camera applies; none with built-in corrections off. The file's always-on
    /// correction renders only while [`Self::lens_file_correction`] is on; a stand-in
    /// takes the place of a profile, so it renders either way, as it did before.
    pub fn builtin_correction<'a>(
        &self,
        m: &'a Metadata,
    ) -> Option<&'a crate::optics::LensCorrection> {
        if !self.lens_builtin {
            return None;
        }
        (m.lens_stand_in.as_ref())
            .filter(|_| self.lens_profile)
            .or(m
                .lens
                .as_ref()
                .filter(|l| !l.default_on || self.lens_file_correction))
    }
    /// The file's always-on correction this edit applies unless
    /// [`Self::lens_file_correction`] is off: the switch's subject, whatever else
    /// Enable Profile Corrections would use. None for a correction that follows that
    /// switch, or one an edit saved before `lens_builtin` existed keeps off.
    pub fn file_lens_correction<'a>(
        &self,
        m: &'a Metadata,
    ) -> Option<&'a crate::optics::LensCorrection> {
        m.lens
            .as_ref()
            .filter(|l| l.default_on && self.lens_builtin)
    }
    /// The file's always-on correction whose lateral CA the imported Adobe profile in
    /// use keeps: Camera Raw applies the CA the file always carries (Sony's, a DNG's
    /// warp opcode) alongside a profile without chromatic models of its own. Camera
    /// Raw 19.0 renders of ILCE-7M2 ARWs with the FE 35mm F2.8 ZA and FE 55mm F1.8 ZA
    /// profiles leave the same red and blue shift at the corners (within 0.03 px)
    /// with Enable Profile Corrections off and on. None while a Lensfun lens is chosen,
    /// when the profile corrects CA itself, or for a correction that follows Enable
    /// Profile Corrections (Nikon's optional profile, Canon's), which the imported
    /// profile replaces whole.
    pub fn profile_keeps_file_chromatic<'a>(
        &self,
        m: &'a Metadata,
    ) -> Option<&'a crate::optics::LensCorrection> {
        if self.lensfun_in_use().is_some() {
            return None;
        }
        let file = self
            .file_lens_correction(m)
            .filter(|l| l.chromatic.is_some())?;
        let profile = self.lens_profile_in_use(m).used?.correction(m)?;
        profile.chromatic.is_none().then_some(file)
    }
    /// Whether something else renders in place of the file's own correction now, so
    /// [`Self::lens_file_correction`] changes nothing: Enable Profile Corrections on
    /// with an imported profile or a Lensfun lens that corrects this photo, or with
    /// the camera's fuller data standing in for a profile (Sony's tables), which
    /// holds the file's correction. An imported profile that keeps the file's lateral
    /// CA ([`Self::profile_keeps_file_chromatic`]) leaves the switch that CA's.
    pub fn file_lens_correction_replaced(&self, m: &Metadata) -> bool {
        self.lens_profile
            && self.profile_keeps_file_chromatic(m).is_none()
            && (self.lens_profile_in_use(m).used.is_some()
                || self
                    .lensfun_in_use()
                    .is_some_and(|l| l.apply(m).correction.is_some())
                || (self.lens_builtin && m.lens_stand_in.is_some()))
    }
    /// Whether the render leaves the file's own correction out because
    /// [`Self::lens_file_correction`] is off; the photo's measures leave it out
    /// then too (`pipeline::measurement_source` in the engine). Beside a profile that
    /// keeps the file's lateral CA ([`Self::profile_keeps_file_chromatic`]) the switch
    /// leaves out only that CA, which the measures never apply, so it is not.
    pub fn file_lens_correction_left_out(&self, m: &Metadata) -> bool {
        !self.lens_file_correction
            && self.file_lens_correction(m).is_some()
            && !self.file_lens_correction_replaced(m)
            && self.profile_keeps_file_chromatic(m).is_none()
    }
    /// The correction stored in the file that renders whether Enable Profile
    /// Corrections is on or off, and whatever the profile amounts say: the file's
    /// `default_on` correction ([`Self::lens_amounts`]), unless the edit's choice
    /// holds an imported Adobe profile or a Lensfun lens that replaces it once the
    /// switch is on. Corrections that follow the switch
    /// (Nikon's optional profile, Canon's, Sony's tables beyond the lateral CA) are
    /// never it, nor is a correction an edit saved before `lens_builtin` existed
    /// keeps off. It is returned whichever way [`Self::lens_file_correction`] is set.
    pub fn fixed_lens_correction<'a>(
        &self,
        m: &'a Metadata,
    ) -> Option<&'a crate::optics::LensCorrection> {
        let lens = m
            .lens
            .as_ref()
            .filter(|l| l.default_on && self.lens_builtin)?;
        // What the choice would use with the switch on, so the answer is the same
        // whether it is on or off.
        let replaced = self
            .lens_profile_choice
            .resolve(&m.lens_profiles, m)
            .used
            .is_some()
            || (self.lens_profile_choice.lensfun())
                .is_some_and(|l| l.apply(m).correction.is_some());
        (!replaced).then_some(lens)
    }
    /// Lightroom's profile Distortion and Vignetting amounts (1 = 100%) as they apply
    /// to the lens correction in use. They scale a profile: an imported Adobe one, or
    /// the camera data standing in for it (Sony's tables, Nikon's optional "Camera
    /// Settings" profile). A correction the camera always applies (a DNG's opcodes,
    /// Fujifilm's, Olympus's, Panasonic's, Sony's CA and Nikon's required data)
    /// renders in full whatever the amounts and the switch, as Camera Raw 18.7 renders
    /// such files' opcodes, also where the stand-in repeats it (a Sony compact's
    /// distortion).
    pub fn lens_amounts(&self, m: &Metadata) -> [f32; 2] {
        let amounts = [self.lens_distortion, self.lens_vignetting];
        if self.lens_profile_in_use(m).used.is_some()
            || self
                .lensfun_in_use()
                .is_some_and(|l| l.apply(m).correction.is_some())
        {
            return amounts;
        }
        if !self.lens_profile {
            return [1., 1.];
        }
        match (&m.lens_stand_in, &m.lens) {
            (Some(_), Some(always)) => [
                if always.distortion.is_some() {
                    1.
                } else {
                    amounts[0]
                },
                if always.vignetting.is_some() {
                    1.
                } else {
                    amounts[1]
                },
            ],
            (Some(_), None) => amounts,
            (None, Some(lens)) if !lens.default_on => amounts,
            _ => [1., 1.],
        }
    }
    /// The lens correction to apply: the Lensfun lens the edit chose or the Adobe
    /// profile in use, else the built-in correction if enabled and present in the
    /// file. An imported Adobe profile without chromatic models of its own keeps the
    /// file's always-on lateral CA ([`Self::profile_keeps_file_chromatic`]) while
    /// [`Self::lens_file_correction`] is on. A Lensfun lens renders from the edit's own copy of its calibration; when it
    /// can't correct this photo (not resolved, or not covering it), the built-in
    /// correction renders, never an Adobe profile.
    ///
    /// When [`Metadata::distortion_correction_already_applied`] is set (for example
    /// on a merged panorama DNG whose stitch already undid lens distortion), profile
    /// distortion is stripped from the returned correction while vignetting,
    /// chromatic aberration and any explicit always-on file correction (`default_on`)
    /// stay intact.
    pub fn lens_correction<'a>(
        &self,
        m: &'a Metadata,
    ) -> Option<std::borrow::Cow<'a, crate::optics::LensCorrection>> {
        use std::borrow::Cow;
        let strip_profile_distortion = |correction: Cow<'a, crate::optics::LensCorrection>| {
            if !m.distortion_correction_already_applied || correction.distortion.is_none() {
                return Some(correction);
            }
            let mut stripped = correction.into_owned();
            stripped.distortion = None;
            (!stripped.is_empty()).then_some(Cow::Owned(stripped))
        };
        if let Some(lensfun) = self.lensfun_in_use() {
            if let Some(correction) = lensfun.apply(m).correction {
                return strip_profile_distortion(Cow::Owned(correction));
            }
        } else if let Some(lcp) = self
            .lens_profile_in_use(m)
            .used
            .and_then(|c| c.correction(m))
        {
            let correction = if let Some(file) = self
                .profile_keeps_file_chromatic(m)
                .filter(|_| self.lens_file_correction)
            {
                let mut combined = lcp.clone();
                combined.chromatic = file.chromatic.clone();
                combined.chromatic_at_source = file.chromatic_at_source;
                Cow::Owned(combined)
            } else {
                Cow::Borrowed(lcp)
            };
            return strip_profile_distortion(correction);
        }
        let builtin = self.builtin_correction(m)?;
        let is_profile_stand_in = !builtin.default_on
            || m.lens_stand_in
                .as_ref()
                .is_some_and(|s| std::ptr::eq(s, builtin));
        if is_profile_stand_in {
            strip_profile_distortion(Cow::Borrowed(builtin))
        } else {
            Some(Cow::Borrowed(builtin))
        }
    }
    /// Recipe as rendered in SDR: switched-off panels bypassed, profile-internal
    /// adjustments and the default profile. A monochrome photo renders without white
    /// balance gains, whatever an edit from another photo or a preset gave it.
    ///
    /// An HDR edit renders here as its SDR rendition: the edit with HDR off
    /// (docs/records/hdr-stage1-results.md#sdr-rendition). Only
    /// [`Self::resolved_hdr`] renders its HDR master, so no SDR caller can receive
    /// HDR pixels.
    ///
    /// The SDR rendition's sliders stay with an HDR edit's, which its SDR rendition
    /// renders (`develop::sdr_rendition`); an edit with HDR off has none, as Camera Raw
    /// keeps values set while HDR was off without applying them.
    pub fn resolved(&self, m: &Metadata) -> std::borrow::Cow<'_, Self> {
        let mut r = self.resolved_hdr(m);
        if r.hdr.is_active() {
            r.to_mut().hdr.enabled = false;
        } else if r.hdr.sdr != crate::model::hdr::SdrRendition::default() {
            r.to_mut().hdr.sdr = Default::default();
        }
        r
    }
    /// [`Self::resolved`] keeping HDR on: the recipe of an edit's HDR master.
    pub fn resolved_hdr(&self, m: &Metadata) -> std::borrow::Cow<'_, Self> {
        let mut r = match self.as_rendered() {
            std::borrow::Cow::Borrowed(r) => r.with_profile_adjustments(),
            std::borrow::Cow::Owned(r) => {
                std::borrow::Cow::Owned(r.with_profile_adjustments().into_owned())
            }
        };
        if m.monochrome && r.wb != [1.; 3] {
            r.to_mut().wb = [1.; 3];
        }
        // A Lens Corrections panel switched off also turns off built-in data that is
        // off by default (Nikon's optional), which Enable Profile Corrections turned on; what a
        // camera always applies (Fuji, DNG) stays, as the panel bypass leaves it.
        if self
            .panels
            .state(crate::model::panels::Panel::LensCorrections)
            == crate::model::panels::PanelState::Off
            && r.lens_builtin
            && m.lens.as_ref().is_some_and(|l| !l.default_on)
        {
            r.to_mut().lens_builtin = false;
        }
        if r.profile.is_some() {
            return r;
        }
        let Some(profile) = crate::camera_profiles::CameraProfile::camera_matrix_default(m) else {
            return r;
        };
        let mut r = r.into_owned();
        r.profile = Some(std::sync::Arc::new(profile));
        std::borrow::Cow::Owned(r)
    }
    /// Settings that follow a newly chosen profile: the camera baseline and white
    /// balance controls are those of the new profile.
    pub fn profile_changed(&mut self, m: &Metadata) {
        self.use_camera_baseline(m);
        self.sync_white_balance_controls(m);
    }
    /// Makes `profile` the photo's at 100%, as Lightroom's profile choice does, with
    /// the settings that follow it ([`Self::profile_changed`]) when the photo's
    /// metadata is known. Returns the old profile, for the Treatment to follow.
    pub fn choose_profile(
        &mut self,
        profile: Option<std::sync::Arc<crate::camera_profiles::CameraProfile>>,
        m: Option<&Metadata>,
    ) -> Option<std::sync::Arc<crate::camera_profiles::CameraProfile>> {
        let old = std::mem::replace(&mut self.profile, profile);
        self.profile_amount = 1.;
        if let Some(m) = m {
            self.profile_changed(m);
        }
        old
    }
    /// Sets the film of the negative conversion, or turns it off with `None`, as the
    /// Negative panel's Film switch does. A change of film keeps what was measured of
    /// the scan ([`NegativeConversion::with_film`]).
    ///
    /// Turning a colour conversion on, from off or from black & white, over RAWmakase
    /// Color at full Amount also makes the profile RAWmakase Standard, the base Color
    /// is built on ([`open::standard_of`]). RAWmakase Color is the default look, and
    /// its table and curve are colour enhancement made for digital captures: on a
    /// converted negative they add saturation and part of a cast. Standard has the same
    /// matrices and exposure, so nothing else changes, bit for bit: not the white
    /// balance's gains, Temp or Tint, nor a saved baseline exposure. The profile is
    /// replaced rather than chosen as [`Self::choose_profile`] chooses it, which reads
    /// Temp and Tint back through the new profile (a few thousandths off, which Sync
    /// and Auto Sync then carry as a change of white balance) and resets the baseline
    /// to the camera's. Any other profile, or RAWmakase Color at another Amount, was
    /// chosen and stays. Black & white, Off and the same film again never change the
    /// profile.
    ///
    /// [`NegativeConversion::with_film`]: crate::model::negative::NegativeConversion::with_film
    /// [`open::standard_of`]: crate::camera_profiles::open::standard_of
    pub fn set_negative_film(&mut self, film: Option<crate::model::negative::FilmType>) {
        use crate::camera_profiles::open;
        use crate::model::negative::{FilmType, NegativeConversion};
        let was = self.negative.as_ref().map(|n| n.film);
        self.negative = film.map(|film| match &self.negative {
            Some(n) => n.with_film(film),
            None => NegativeConversion::new(film),
        });
        if film == Some(FilmType::Colour)
            && was != film
            && self.profile_amount == 1.
            && let Some(standard) = self.profile.as_deref().and_then(open::standard_of)
        {
            self.profile = Some(std::sync::Arc::new(standard));
        }
    }
    /// The Crop panel's Auto straighten, while Straighten still has the angle it is
    /// about.
    pub fn auto_straighten(&self) -> Option<crate::model::transform::AutoStraighten> {
        self.straighten_auto
            .filter(|auto| auto.angle() == self.straighten)
    }
    /// Whether Straighten waits to be measured on this photo (see
    /// [`crate::model::transform::AutoStraighten::Pending`]).
    pub fn straighten_pending(&self) -> bool {
        matches!(
            self.auto_straighten(),
            Some(crate::model::transform::AutoStraighten::Pending(_))
        )
    }
    /// Sets the angle Auto straighten measured on this photo. Without one (no horizon
    /// or verticals to go by) the angle stays as it is, no longer Auto.
    pub fn set_auto_straighten(&mut self, measured: Option<f32>) {
        match measured {
            Some(angle) => {
                self.straighten = angle;
                self.straighten_auto =
                    Some(crate::model::transform::AutoStraighten::Measured(angle));
            }
            None => self.straighten_auto = None,
        }
    }
    pub fn use_camera_baseline(&mut self, m: &Metadata) {
        self.camera_exposure = crate::camera_profiles::reference::baseline_exposure(m);
    }
    /// Scales white-balance `gains` with the DNG SDK rule used by
    /// [`CameraProfile::white_balance`](crate::camera_profiles::CameraProfile::white_balance):
    /// divide by `min_c(gains[c] * m.wb[c])` so no raw channel is darkened.
    /// For normal Bayer RAWs (`m.wb[1] == 1`, red/blue `>= 1`), `[1.; 3]`
    /// stays `[1.; 3]`; when a channel of `m.wb` is below 1 (such as linear
    /// raw DNGs and Sony YCbCr small RAWs whose residual WB sits around 1),
    /// this keeps As Shot, eyedropper picks, Custom WB, and scene-tone
    /// as-shot measurements in the same exposure frame.
    fn normalize_profile_wb(gains: [f32; 3], m: &Metadata) -> [f32; 3] {
        if !gains.iter().all(|v| v.is_finite()) || !m.wb.iter().all(|v| v.is_finite()) {
            return gains;
        }
        let least = (0..3)
            .map(|c| gains[c] * m.wb[c].max(1e-6))
            .fold(f32::MAX, f32::min);
        if least.is_finite() && least > 1e-6 {
            gains.map(|v| (v / least).clamp(0.01, 100.))
        } else {
            gains
        }
    }
    /// As-shot white-balance gains for `m` under a color profile's DNG SDK
    /// scaling, or `[1.; 3]` for rendered/monochrome photos or without a color
    /// profile's as-shot white balance.
    pub fn as_shot_wb(m: &Metadata, has_profile_wb: bool) -> [f32; 3] {
        if m.is_rendered() || m.monochrome || !has_profile_wb {
            return [1.; 3];
        }
        Self::normalize_profile_wb([1.; 3], m)
    }
    pub fn reset_white_balance(&mut self, m: &Metadata) {
        if m.is_rendered() {
            self.incremental_temperature = 0.;
            self.incremental_tint = 0.;
            self.wb = [1.; 3];
            self.auto_white_balance = None;
            return;
        }
        let values = self
            .color_profile(m)
            .and_then(|p| p.as_shot_white_balance(m));
        let [temperature, tint] = values.unwrap_or([estimate_temperature(m), 0.]);
        self.temperature = temperature.clamp(TEMPERATURE_MIN, TEMPERATURE_MAX);
        self.tint = tint.clamp(-TINT_LIMIT, TINT_LIMIT);
        self.wb = Self::as_shot_wb(m, values.is_some());
        self.auto_white_balance = None;
    }
    pub fn sync_white_balance_controls(&mut self, m: &Metadata) {
        if m.is_rendered() || m.monochrome {
            // Temp and Tint are a rendered file's white balance (and keep Auto); its
            // gains stay 1, as a monochrome photo's, which has none.
            self.wb = [1.; 3];
            return;
        }
        let mut adjusted = m.clone();
        adjusted.wb = std::array::from_fn(|c| m.wb[c] * self.wb[c]);
        // A profile that cannot map gains back (no ColorMatrix1) is also left to the
        // fallback model, which is what update_wb then uses.
        let Some([temperature, tint]) = self
            .color_profile(m)
            .and_then(|p| p.as_shot_white_balance(&adjusted))
        else {
            self.sync_fallback_white_balance_controls(m);
            return;
        };
        self.temperature = temperature.clamp(TEMPERATURE_MIN, TEMPERATURE_MAX);
        self.tint = tint.clamp(-TINT_LIMIT, TINT_LIMIT);
        // Gains the controls cannot show become the nearest they can, so the next
        // Temperature or Tint edit does not jump.
        if self.temperature != temperature || self.tint != tint {
            self.update_wb(m);
        }
    }
    /// Temperature and Tint that [`Self::update_wb`] maps to the current gains, solved
    /// under its fallback model (recipes without a camera profile). Temperature sets the red/blue
    /// ratio and Tint scales both against green, so each is solved in turn.
    pub fn sync_fallback_white_balance_controls(&mut self, m: &Metadata) {
        let model = |temperature: f32| {
            let mut r = self.clone();
            r.temperature = temperature;
            r.tint = 0.;
            r.update_wb(m);
            r.wb
        };
        let red_blue = |wb: [f32; 3]| (wb[0].max(1e-6) / wb[2].max(1e-6)).ln();
        let target = red_blue(self.wb);
        // The model's locus covers 2000–15000 K; the ratio is monotonic along it.
        let (mut lo, mut hi) = (2000f32, 15000f32);
        let rising = red_blue(model(hi)) > red_blue(model(lo));
        for _ in 0..40 {
            let mid = (lo * hi).sqrt();
            if (red_blue(model(mid)) < target) == rising {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let temperature = (lo * hi).sqrt();
        let neutral = model(temperature);
        let tint = 50.
            * ((self.wb[0] * self.wb[2]).max(1e-12) / (neutral[0] * neutral[2]).max(1e-12)).log2();
        self.temperature = temperature.clamp(TEMPERATURE_MIN, TEMPERATURE_MAX);
        self.tint = tint.clamp(-TINT_LIMIT, TINT_LIMIT);
        // Gains the controls cannot reproduce become the ones they show, so the next
        // Temperature or Tint edit does not jump. That covers gains past either end of
        // the locus or the Tint limit, and a profile whose white balance Tint does not
        // scale the way the fallback model's does.
        let mut shown = self.clone();
        shown.update_wb(m);
        if (0..3).any(|c| (shown.wb[c] / self.wb[c].max(1e-6) - 1.).abs() > 1e-3) {
            self.wb = shown.wb;
        }
    }
    /// Between a RAW and a rendered file (JPEG, PNG, TIFF), which keep white balance in
    /// different terms (Kelvin against relative) and have profiles of their own: this
    /// recipe takes `own`'s white balance and profile, with the profile's baseline
    /// exposure, as Copy, Sync and presets apply settings from the other kind of file.
    pub fn keep_white_balance_and_profile(&mut self, own: &Recipe) {
        self.temperature = own.temperature;
        self.tint = own.tint;
        self.incremental_temperature = own.incremental_temperature;
        self.incremental_tint = own.incremental_tint;
        self.wb = own.wb;
        self.auto_white_balance = own.auto_white_balance;
        self.profile = own.profile.clone();
        self.profile_amount = own.profile_amount;
        self.camera_exposure = own.camera_exposure;
    }
    /// White balance from `gains` that make a picked color neutral (the eyedropper's,
    /// Auto's): a RAW's gains, or for a rendered file the nearest Temp and Tint, which
    /// carry its white balance (`white_balance::rendered_white_balance`).
    pub fn pick_white_balance(&mut self, gains: [f32; 3], m: &Metadata) {
        if m.is_rendered() {
            [self.incremental_temperature, self.incremental_tint] = rendered_controls(gains);
            self.wb = [1.; 3];
            return;
        }
        if m.monochrome {
            // Grey has no white balance to pick.
            self.wb = [1.; 3];
            return;
        }
        self.wb = gains;
        self.sync_white_balance_controls(m);
        if self
            .color_profile(m)
            .and_then(|p| p.white_balance(self.temperature, self.tint, m))
            .is_some()
        {
            self.wb = Self::normalize_profile_wb(self.wb, m);
        }
    }
    pub fn update_wb(&mut self, m: &Metadata) {
        if m.is_rendered() || m.monochrome {
            // Temp and Tint render as `white_balance::rendered_white_balance`; a
            // monochrome photo has no white balance (Lightroom disables it).
            self.wb = [1.; 3];
            return;
        }
        if let Some(wb) = self
            .color_profile(m)
            .and_then(|p| p.white_balance(self.temperature, self.tint, m))
        {
            self.wb = wb;
            return;
        }
        let current = illuminant_camera(self.temperature, m);
        let baseline = illuminant_camera(estimate_temperature(m), m);
        for c in 0..3 {
            self.wb[c] = ((baseline[c] / baseline[1]) / (current[c] / current[1]).max(0.001))
                .clamp(0.01, 100.);
        }
        self.wb[1] *= 2f32.powf(-self.tint / 100.);
        let g = self.wb[1];
        for v in &mut self.wb {
            *v /= g;
        }
    }
}
fn is_zero(v: &f32) -> bool {
    *v == 0.
}
/// [`Recipe::profile`] as a saved edit stores it: inline, with a stored Embedded
/// profile given today's tone curve, or as a catalog's reference to its stored copy
/// (a string, resolved by [`crate::storage::recipe_assets`]), or null. The branch is
/// on the JSON type, and an inline profile is read as before, strictly.
fn loaded_profile<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<std::sync::Arc<crate::camera_profiles::CameraProfile>>, D::Error> {
    struct Profile;
    impl<'de> serde::de::Visitor<'de> for Profile {
        type Value = Option<std::sync::Arc<crate::camera_profiles::CameraProfile>>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a camera profile, a stored profile's id or null")
        }
        fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
            d.deserialize_any(self)
        }
        fn visit_str<E: serde::de::Error>(self, id: &str) -> Result<Self::Value, E> {
            crate::storage::recipe_assets::profile(id)
                .map(Some)
                .map_err(E::custom)
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            let p = crate::camera_profiles::CameraProfile::deserialize(
                serde::de::value::MapAccessDeserializer::new(map),
            )?;
            Ok(Some(std::sync::Arc::new(
                crate::camera_profiles::asset::normalized(p),
            )))
        }
    }
    deserializer.deserialize_any(Profile)
}
fn is_one(v: &f32) -> bool {
    *v == 1.
}
/// The Basic panel's Treatment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Treatment {
    Color,
    BlackWhite,
}

/// Whether a profile renders black & white (an XMP look with `ConvertToGrayscale`).
pub fn is_monochrome(profile: Option<&crate::camera_profiles::CameraProfile>) -> bool {
    profile
        .and_then(|p| p.enhanced.as_ref())
        .is_some_and(|look| look.monochrome)
}

/// Whether Enable Profile Corrections is ticked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileCorrections {
    On,
    Off,
}
fn is_true(on: &bool) -> bool {
    *on
}
fn one() -> f32 {
    1.
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recipe as JSON whose profile is the Embedded one, edited by `change`.
    fn saved_embedded(change: impl FnOnce(&mut serde_json::Value)) -> String {
        let m = Metadata {
            source: crate::camera_data::Source::Rendered,
            ..Default::default()
        };
        let r = Recipe {
            profile: Some(std::sync::Arc::new(
                crate::camera_profiles::CameraProfile::embedded(&m),
            )),
            ..Recipe::default()
        };
        let mut v = serde_json::to_value(&r).unwrap();
        v["profile"]["tone"] = serde_json::json!([[0., 0.], [1., 1.]]);
        change(&mut v["profile"]);
        v.to_string()
    }
    fn tone_of(json: &str) -> serde_json::Value {
        let r: Recipe = serde_json::from_str(json).unwrap();
        serde_json::to_value(r).unwrap()["profile"]["tone"].clone()
    }

    /// A rendered photo's edit saved while the Embedded profile had no tone curve
    /// loads with Camera Raw's default tone curve, wherever the edit is read from:
    /// the Embedded profile's curve comes from the code, not from storage.
    #[test]
    fn a_saved_embedded_profile_loads_with_todays_tone_curve() {
        assert_eq!(
            tone_of(&saved_embedded(|_| {})),
            serde_json::to_value(crate::camera_profiles::default_tone()).unwrap()
        );
    }

    /// Only the Embedded profile itself: one named so with a color matrix or a look
    /// table, or any other profile, keeps the tone curve it was saved with.
    #[test]
    fn other_profiles_keep_their_saved_tone_curve() {
        let identity = serde_json::json!([[0., 0.], [1., 1.]]);
        let with_color = saved_embedded(|p| {
            p["color1"] = serde_json::json!([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]])
        });
        assert_eq!(tone_of(&with_color), identity);
        let with_look = saved_embedded(|p| {
            p["look"] =
                serde_json::json!({"dims": [1, 1, 1], "data": [[0., 0., 0.]], "srgb": false})
        });
        assert_eq!(tone_of(&with_look), identity);
        let other = saved_embedded(|p| p["name"] = "Adobe Standard".into());
        assert_eq!(tone_of(&other), identity);
    }

    /// The names a new recipe is saved with; renaming one would lose that setting
    /// from every saved edit. Settings at their defaults beyond these are left out.
    #[test]
    fn a_new_recipe_keeps_its_stored_names() {
        let stored = serde_json::to_value(Recipe::default()).unwrap();
        let keys: Vec<&str> = stored
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "black_point",
                "blacks",
                "camera_exposure",
                "contrast",
                "crop",
                "curve",
                "effects",
                "exposure",
                "flip_x",
                "flip_y",
                "grading",
                "highlights",
                "hsl",
                "lens_builtin",
                "lens_ca",
                "lens_distortion",
                "lens_profile",
                "lens_vignetting",
                "midtone",
                "noise_chroma",
                "noise_luma",
                "preset_name",
                "profile",
                "rotation",
                "saturation",
                "shadows",
                "sharpening",
                "sharpening_detail",
                "sharpening_masking",
                "sharpening_radius",
                "straighten",
                "temperature",
                "tint",
                "transform",
                "vibrance",
                "wb",
                "white_point",
                "whites",
            ]
        );
        assert_eq!(
            serde_json::from_value::<Recipe>(stored).unwrap(),
            Recipe::default()
        );
        assert_eq!(serde_json::to_string(&LocalEdits::default()).unwrap(), "{}");
    }

    /// A stored Point Color swatch Camera Raw accepts.
    fn stored_swatch() -> serde_json::Value {
        serde_json::json!({
            "source": [1.0, 0.5, 0.5], "shift": [0.25, 0.0, -0.5], "range": 0.5,
            "hue_range": [0.0, 0.25, 0.75, 1.0], "saturation_range": [0.0, 0.25, 0.75, 1.0],
            "luminance_range": [0.0, 0.25, 0.75, 1.0], "variance": 0.125,
        })
    }

    /// Issue #1426: a swatch Camera Raw would drop (ranges out of order, or a
    /// value that is not a finite number) is refused on save, like any other
    /// setting out of its range.
    #[test]
    fn validate_refuses_a_point_color_swatch_camera_raw_would_drop() {
        use crate::model::point_color::PointColor;
        let good: PointColor = serde_json::from_value(stored_swatch()).unwrap();
        let with = |bad: PointColor| Recipe {
            point_colors: vec![good, bad],
            ..Default::default()
        };
        assert!(with(good).validate().is_ok());
        let mut out_of_order = good;
        out_of_order.hue_range = [0.75, 0.25, 0.5, 1.0];
        let mut not_a_number = good;
        not_a_number.shift[1] = f32::NAN;
        let mut infinite = good;
        infinite.saturation_range[3] = f32::INFINITY;
        let mut infinite_source = good;
        infinite_source.source[0] = f32::NEG_INFINITY;
        for bad in [out_of_order, not_a_number, infinite, infinite_source] {
            let error = with(bad).validate().unwrap_err();
            assert!(error.is::<crate::error::Invalid>(), "{error:#}");
            assert!(format!("{error:#}").contains("Point Color"), "{error:#}");
        }
    }

    /// Issue #1426: a stored edit holding swatches Camera Raw would drop still
    /// opens, without them: one with its ranges out of order, and one with a value
    /// that was not a number, which JSON stores as `null`. The valid swatch and
    /// every other setting are kept, and the edit saves again.
    #[test]
    fn a_stored_edit_opens_without_the_swatches_camera_raw_would_drop() {
        let valid = stored_swatch();
        let mut out_of_order = valid.clone();
        out_of_order["hue_range"] = serde_json::json!([0.75, 0.25, 0.5, 1.0]);
        let mut not_a_number = valid.clone();
        not_a_number["shift"] = serde_json::json!([0.25, null, 0.0]);
        let stored = serde_json::json!({
            "exposure": 0.5,
            "point_colors": [out_of_order, valid, not_a_number],
            "from_a_later_release": [1, 2],
        });
        let r: Recipe = serde_json::from_value(stored).unwrap();
        assert_eq!(
            r,
            Recipe {
                exposure: 0.5,
                point_colors: vec![serde_json::from_value(valid.clone()).unwrap()],
                // Missing in older recipes, which render without it.
                lens_builtin: false,
                unknown: [("from_a_later_release".into(), serde_json::json!([1, 2]))].into(),
                ..Default::default()
            }
        );
        r.validate().unwrap();
        let saved = serde_json::to_value(&r).unwrap();
        assert_eq!(saved["point_colors"], serde_json::json!([valid]));
        assert_eq!(serde_json::from_value::<Recipe>(saved).unwrap(), r);
    }

    /// Issue #1426: before saves refused them, a swatch holding NaN or infinity
    /// was written with the value as `null`, which then failed to read back, and
    /// the whole edit with it. Such an edit now opens without that swatch.
    #[test]
    fn an_edit_saved_with_a_swatch_that_is_not_a_number_reads_back_without_it() {
        use crate::model::point_color::PointColor;
        let good: PointColor = serde_json::from_value(stored_swatch()).unwrap();
        let mut not_a_number = good;
        not_a_number.variance = f32::NAN;
        let mut infinite = good;
        infinite.range = f32::INFINITY;
        let edit = Recipe {
            contrast: 0.25,
            point_colors: vec![not_a_number, good, infinite],
            ..Default::default()
        };
        let text = crate::model::saved_format::to_text(&edit);
        assert!(
            text.contains(r#""variance":null"#) && text.contains(r#""range":null"#),
            "{text}"
        );
        let back = crate::model::saved_format::from_text(&text).unwrap();
        assert_eq!(
            back,
            Recipe {
                point_colors: vec![good],
                ..edit
            }
        );
    }

    /// Distinct valid swatches, as stored.
    fn stored_swatches(n: usize) -> Vec<serde_json::Value> {
        (0..n)
            .map(|i| {
                let p = crate::model::point_color::PointColor {
                    shift: [0.25, 0., 0.],
                    ..crate::model::point_color::PointColor::sampled([i as f32 * 0.45, 0.5, 0.5])
                };
                serde_json::to_value(p).unwrap()
            })
            .collect()
    }

    /// Reading keeps the swatches the renderer used before: the first eight, then
    /// the valid ones among them. Dropping an invalid one must not bring a ninth
    /// into the picture.
    #[test]
    fn a_stored_edit_keeps_the_swatches_the_renderer_used() {
        use crate::model::point_color::{MAX_SWATCHES, PointColor};
        let mut stored = stored_swatches(9);
        stored[3]["hue_range"] = serde_json::json!([0.75, 0.25, 0.5, 1.0]);
        let read: Recipe =
            serde_json::from_value(serde_json::json!({"point_colors": stored})).unwrap();
        let as_stored: Vec<PointColor> = stored
            .iter()
            .map(|p| serde_json::from_value(p.clone()).unwrap())
            .collect();
        let rendered: Vec<PointColor> = as_stored
            .iter()
            .take(MAX_SWATCHES)
            .filter(|p| p.is_valid())
            .copied()
            .collect();
        assert_eq!(rendered.len(), 7);
        assert_eq!(read.point_colors, rendered);
        read.validate().unwrap();

        let twelve = stored_swatches(12);
        let read: Recipe =
            serde_json::from_value(serde_json::json!({"point_colors": twelve})).unwrap();
        let first_eight: Vec<PointColor> = twelve[..MAX_SWATCHES]
            .iter()
            .map(|p| serde_json::from_value(p.clone()).unwrap())
            .collect();
        assert_eq!(read.point_colors, first_eight);
        read.validate().unwrap();
    }

    /// A save refuses more swatches than Camera Raw keeps.
    #[test]
    fn validate_refuses_more_than_eight_swatches() {
        use crate::model::point_color::{MAX_SWATCHES, PointColor};
        let list: Vec<PointColor> = stored_swatches(MAX_SWATCHES + 1)
            .into_iter()
            .map(|p| serde_json::from_value(p).unwrap())
            .collect();
        assert!(list.iter().all(PointColor::is_valid));
        let eight = Recipe {
            point_colors: list[..MAX_SWATCHES].to_vec(),
            ..Default::default()
        };
        eight.validate().unwrap();
        let error = Recipe {
            point_colors: list,
            ..Default::default()
        }
        .validate()
        .unwrap_err();
        assert!(error.is::<crate::error::Invalid>(), "{error:#}");
        assert!(format!("{error:#}").contains("Point Color"), "{error:#}");
    }

    /// Valid swatches read back exactly as they were saved, in their order.
    #[test]
    fn valid_point_color_swatches_round_trip_unchanged() {
        use crate::model::point_color::PointColor;
        let edit = Recipe {
            point_colors: vec![
                serde_json::from_value(stored_swatch()).unwrap(),
                PointColor::sampled([4.5, 0.25, 0.75]),
                PointColor::sampled([0.0, 1.0, 0.01]),
            ],
            ..Default::default()
        };
        assert!(edit.point_colors.iter().all(PointColor::is_valid));
        edit.validate().unwrap();
        let text = serde_json::to_string(&edit).unwrap();
        assert_eq!(serde_json::from_str::<Recipe>(&text).unwrap(), edit);
        let saved = crate::model::saved_format::to_text(&edit);
        assert_eq!(crate::model::saved_format::from_text(&saved).unwrap(), edit);
    }

    /// Settings a recipe was saved without take their defaults, and ones this build
    /// does not know are kept to be saved again.
    #[test]
    fn a_partly_stored_recipe_takes_defaults_and_keeps_unknown_settings() {
        let r: Recipe =
            serde_json::from_str(r#"{"exposure": 0.5, "from_a_later_release": [1, 2]}"#).unwrap();
        assert_eq!(r.exposure, 0.5);
        assert_eq!(r.contrast, Recipe::default().contrast);
        let saved = serde_json::to_value(&r).unwrap();
        assert_eq!(saved["from_a_later_release"], serde_json::json!([1, 2]));
        assert!(r.validate().is_ok());
    }

    /// Settings saved only when they differ from their defaults keep their names
    /// too: a renamed one would be read as unknown and lost from saved edits.
    #[test]
    fn settings_saved_only_when_set_keep_their_stored_names() {
        let stored = serde_json::json!({
            "lens_profile_choice": {"setup": "Custom"},
            "lens_vignetting": 0.5,
            "lens_file_correction": false,
            "lens_manual_distortion": 0.25,
            "profile_amount": 0.5,
            "incremental_temperature": 12.0,
            "auto_white_balance": [5000.0, 10.0],
            "curve_saturation": 0.5,
            "point_colors": [{
                "source": [1.0, 0.5, 0.5], "shift": [0.0, 0.0, 0.0], "range": 0.5,
                "hue_range": [0.0, 0.25, 0.75, 1.0], "saturation_range": [0.0, 0.25, 0.75, 1.0],
                "luminance_range": [0.0, 0.25, 0.75, 1.0], "variance": 0.0,
            }],
            "constrain_crop": true,
            "upright": {"mode": "auto"},
            "panels": {"off": ["detail"]},
        });
        let r: Recipe = serde_json::from_value(stored.clone()).unwrap();
        assert!(
            r.unknown.is_empty(),
            "read as unknown: {:?}",
            r.unknown.keys()
        );
        let saved = serde_json::to_value(&r).unwrap();
        for (key, value) in stored.as_object().unwrap() {
            assert_eq!(&saved[key], value, "{key}");
        }
        let local: LocalEdits = serde_json::from_value(serde_json::json!({
            "retouch": [{"mode": "Heal", "shape": {"Spot": {"center": [0.5, 0.5], "radius": 0.01}},
                "feather": 0.5, "opacity": 1.0, "offset": [0.1, 0.0]}],
            "red_eye": [{"center": [0.5, 0.5], "radius": [0.01, 0.01], "pupil_size": 0.5, "darken": 0.5}],
            "masks": [{"name": "Sky"}],
        }))
        .unwrap();
        assert_eq!(
            (local.retouch.len(), local.red_eye.len(), local.masks.len()),
            (1, 1, 1)
        );
    }

    #[test]
    fn a_rendered_photo_starts_from_lightrooms_non_raw_defaults() {
        use crate::camera_data::Source;
        let m = Metadata {
            source: Source::Rendered,
            make: "Apple".into(),
            model: "iPhone 15".into(),
            ..Default::default()
        };
        let r = Recipe::with_profile_preference(&m, &[], ProfilePreference::Camera);
        assert!(r.profile.as_ref().unwrap().is_embedded());
        assert_eq!(
            (r.sharpening, r.noise_chroma, r.camera_exposure),
            (0., 0., 0.)
        );
        assert!(r.validate().is_ok());
        assert_eq!(crate::camera_profiles::reference::baseline_exposure(&m), 0.);
    }
    /// Sony: Lightroom always applies the camera's lateral CA, while its other tables
    /// stand in for an Adobe profile only with Enable Profile Corrections on.
    #[test]
    fn sony_ca_always_applies_and_its_tables_stand_in_for_a_profile() {
        use crate::optics::{LensCorrection, Radial};
        let ca = Radial::new(vec![0., 1.], vec![1., 1.001]).unwrap();
        let full = LensCorrection {
            source: LensCorrection::SONY_BUILTIN.into(),
            default_on: true,
            vignetting: Radial::new(vec![0., 1.], vec![1., 1.8]),
            distortion: Radial::new(vec![0., 1.], vec![1., 1.02]),
            chromatic: Some([ca.clone(), ca]),
            gain_map: None,
            ..Default::default()
        };
        let m = Metadata {
            lens: Some(LensCorrection {
                vignetting: None,
                distortion: None,
                ..full.clone()
            }),
            lens_stand_in: Some(full),
            ..Default::default()
        };
        let mut r = Recipe::for_metadata(&m);
        assert!(r.lens_builtin);
        let vignetting = |r: &Recipe| r.lens_correction(&m).map(|c| c.vignetting.is_some());
        assert!(r.lens_correction(&m).unwrap().chromatic.is_some());
        assert_eq!(vignetting(&r), Some(false));
        r.set_profile_corrections(&m, ProfileCorrections::On);
        assert!(r.lens_builtin);
        assert_eq!(vignetting(&r), Some(true));
        assert!(
            r.missing_lens_profile(&m)
                .unwrap()
                .ends_with("using Sony built-in")
        );
        r.set_profile_corrections(&m, ProfileCorrections::Off);
        assert_eq!(vignetting(&r), Some(false));
        // The profile's amounts scale the stand-in only: a Lightroom edit with profile
        // corrections off keeps them for when they are turned on.
        r.lens_distortion = 0.;
        assert_eq!(r.lens_amounts(&m), [1., 1.]);
        r.set_profile_corrections(&m, ProfileCorrections::On);
        assert_eq!(r.lens_amounts(&m), [0., 1.]);
        // A compact's distortion, which Lightroom always applies, ignores its amount
        // with the stand-in in use too, while the stand-in's vignetting takes its own.
        let compact = Metadata {
            lens: Some(LensCorrection {
                distortion: m.lens_stand_in.as_ref().unwrap().distortion.clone(),
                ..m.lens.clone().unwrap()
            }),
            ..m.clone()
        };
        r.lens_vignetting = 0.5;
        assert_eq!(r.lens_amounts(&compact), [1., 0.5]);
        r.set_profile_corrections(&compact, ProfileCorrections::Off);
        assert_eq!(r.lens_amounts(&compact), [1., 1.]);
        r.set_profile_corrections(&compact, ProfileCorrections::On);
        r.lens_vignetting = 1.;
        // Without a stand-in, what the camera always applies ignores them either way.
        let opcodes = Metadata {
            lens_stand_in: None,
            ..m.clone()
        };
        assert_eq!(r.lens_amounts(&opcodes), [1., 1.]);
        r.set_profile_corrections(&m, ProfileCorrections::Off);
        // An edit saved with built-in corrections off keeps them off.
        r.lens_builtin = false;
        r.set_profile_corrections(&m, ProfileCorrections::On);
        assert!(r.lens_correction(&m).is_none());
    }

    /// The file's own lens correction has a switch: on by default and in every edit
    /// saved before it existed, saved only when off, and off it turns off only what
    /// the file always applies. A Sony stand-in, which takes a profile's place with
    /// Enable Profile Corrections on, still renders, scaled by the amounts in full;
    /// corrections that follow Enable Profile Corrections keep following it (#1289).
    #[test]
    fn the_files_own_lens_correction_switches_off_alone() {
        use crate::optics::{LensCorrection, Radial};
        let opcodes = LensCorrection {
            source: LensCorrection::DNG_OPCODES.into(),
            default_on: true,
            distortion: Radial::new(vec![0., 1.], vec![1., 1.02]),
            ..Default::default()
        };
        let dng = Metadata {
            lens: Some(opcodes.clone()),
            ..Default::default()
        };
        let mut r = Recipe::for_metadata(&dng);
        assert!(r.lens_file_correction && Recipe::default().lens_file_correction);
        let saved = serde_json::to_value(&r).unwrap();
        assert!(saved.get("lens_file_correction").is_none(), "{saved}");
        let old: Recipe = serde_json::from_str(r#"{"lens_builtin": true}"#).unwrap();
        assert!(old.lens_file_correction);
        assert!(r.lens_correction(&dng).is_some());
        r.lens_file_correction = false;
        let saved = serde_json::to_value(&r).unwrap();
        assert_eq!(saved["lens_file_correction"], serde_json::json!(false));
        let read: Recipe = serde_json::from_value(saved).unwrap();
        assert_eq!(read, r);
        for on in [ProfileCorrections::Off, ProfileCorrections::On] {
            r.set_profile_corrections(&dng, on);
            assert!(r.lens_correction(&dng).is_none());
            assert!(!r.lens_file_correction);
            // The switch governs this correction whichever way it is set.
            assert!(r.fixed_lens_correction(&dng).is_some());
        }
        // A switched-off panel renders its defaults: the correction is on again.
        let mut panel_off = r.clone();
        panel_off.panels.set(
            crate::model::panels::Panel::LensCorrections,
            crate::model::panels::PanelState::Off,
        );
        assert!(panel_off.resolved(&dng).lens_correction(&dng).is_some());
        // Nikon's optional correction follows Enable Profile Corrections, not it.
        let optional = Metadata {
            lens: Some(LensCorrection {
                default_on: false,
                ..opcodes
            }),
            ..Default::default()
        };
        let mut nikon = Recipe {
            lens_file_correction: false,
            ..Recipe::for_metadata(&optional)
        };
        assert!(nikon.fixed_lens_correction(&optional).is_none());
        nikon.set_profile_corrections(&optional, ProfileCorrections::On);
        assert!(nikon.lens_correction(&optional).is_some());
        // Sony: the CA it always applies goes; the stand-in still renders with
        // Enable Profile Corrections on, exactly as with the switch on.
        let ca = Radial::new(vec![0., 1.], vec![1., 1.001]).unwrap();
        let full = LensCorrection {
            source: LensCorrection::SONY_BUILTIN.into(),
            default_on: true,
            vignetting: Radial::new(vec![0., 1.], vec![1., 1.8]),
            distortion: Radial::new(vec![0., 1.], vec![1., 1.02]),
            chromatic: Some([ca.clone(), ca]),
            ..Default::default()
        };
        let sony = Metadata {
            lens: Some(LensCorrection {
                vignetting: None,
                ..full.clone()
            }),
            lens_stand_in: Some(full),
            ..Default::default()
        };
        let mut r = Recipe {
            lens_file_correction: false,
            lens_distortion: 0.5,
            lens_vignetting: 0.25,
            ..Recipe::for_metadata(&sony)
        };
        assert!(r.lens_correction(&sony).is_none());
        assert!(r.file_lens_correction_left_out(&sony));
        r.set_profile_corrections(&sony, ProfileCorrections::On);
        assert_eq!(
            r.lens_correction(&sony).as_deref(),
            sony.lens_stand_in.as_ref()
        );
        assert!(r.file_lens_correction_replaced(&sony));
        assert!(!r.file_lens_correction_left_out(&sony));
        assert_eq!(r.lens_amounts(&sony), [1., 0.25]);
        r.lens_file_correction = true;
        assert_eq!(r.lens_amounts(&sony), [1., 0.25]);
    }

    #[test]
    fn imported_profile_without_chromatic_keeps_builtin_lateral_ca() {
        use crate::optics::{LensCorrection, Radial};

        let lens = "FE 20-70mm F4 G";
        let red = Radial::new(vec![0., 1.], vec![1., 1.0004]).unwrap();
        let blue = Radial::new(vec![0., 1.], vec![1., 1.0002]).unwrap();
        let builtin_ca = [red, blue];

        let lcp_no_ca = crate::lens::lcp::test_profile(
            "SONY",
            lens,
            "Adobe (Sony FE 20-70mm F4 G)",
            -0.1,
            -0.4,
        );
        let mut m = Metadata {
            make: "SONY".into(),
            model: "ILCE-7M5".into(),
            lens_model: lens.into(),
            focal: 35.,
            aperture: 4.,
            width: 6000,
            height: 4000,
            lens: Some(LensCorrection {
                source: LensCorrection::SONY_BUILTIN.into(),
                default_on: true,
                chromatic: Some(builtin_ca.clone()),
                ..Default::default()
            }),
            ..Default::default()
        };
        m.lens_profiles =
            crate::lens::lcp::Library::from_texts([("sony.lcp", lcp_no_ca.as_str())]).for_photo(&m);

        // With Enable Profile Corrections on and lens_builtin on, an LCP that
        // omits chromatic models keeps the file's built-in lateral CA.
        let mut r = Recipe::for_metadata(&m);
        r.set_profile_corrections(&m, ProfileCorrections::On);
        let c = r.lens_correction(&m).unwrap();
        assert_eq!(c.chromatic.as_ref(), Some(&builtin_ca));
        assert!(!c.chromatic_at_source);
        assert!(c.distortion.is_some() && c.vignetting.is_some());

        // The file's correction switch keeps that CA live: off, the profile
        // renders without it. The measures, which never apply CA, stay as they are.
        assert!(!r.file_lens_correction_replaced(&m));
        let mut off = r.clone();
        off.lens_file_correction = false;
        assert!(off.lens_correction(&m).unwrap().chromatic.is_none());
        assert!(!off.file_lens_correction_left_out(&m));

        // Older saved edits with lens_builtin off do not gain built-in CA.
        let mut old = r.clone();
        old.lens_builtin = false;
        assert!(old.lens_correction(&m).unwrap().chromatic.is_none());

        // The file's `chromatic_at_source` flag comes with its CA.
        m.lens.as_mut().unwrap().chromatic_at_source = true;
        assert!(r.lens_correction(&m).unwrap().chromatic_at_source);

        // An optional correction (`default_on: false`: Nikon's mode-1 data,
        // Canon's) is a profile of its own, which the imported one replaces
        // whole, CA included; so is Sony's stand-in.
        let sony = m.lens.take();
        m.lens = Some(LensCorrection {
            source: "Nikon built-in".into(),
            default_on: false,
            chromatic: Some(builtin_ca.clone()),
            ..Default::default()
        });
        let mut opt = Recipe::for_metadata(&m);
        opt.set_profile_corrections(&m, ProfileCorrections::On);
        assert!(opt.lens_correction(&m).unwrap().chromatic.is_none());
        assert!(opt.file_lens_correction_replaced(&m));
        m.lens = None;
        m.lens_stand_in = sony;
        assert!(r.lens_correction(&m).unwrap().chromatic.is_none());
        m.lens_stand_in = None;

        // Without built-in CA, the LCP's chromatic stays None.
        m.lens = None;
        assert!(r.lens_correction(&m).unwrap().chromatic.is_none());

        // An LCP that defines its own chromatic models still replaces the
        // file's built-in CA.
        let lcp_with_ca = lcp_no_ca.replace(
            r#"<stCamera:VignetteModel"#,
            r#"<stCamera:ChromaticRedGreenModel stCamera:ScaleFactor="1.001" stCamera:RadialDistortParam1="0.0005"/>
            <stCamera:ChromaticBlueGreenModel stCamera:ScaleFactor="0.999" stCamera:RadialDistortParam1="-0.0005"/>
            <stCamera:VignetteModel"#,
        );
        m.lens = Some(LensCorrection {
            source: LensCorrection::SONY_BUILTIN.into(),
            default_on: true,
            chromatic: Some(builtin_ca.clone()),
            chromatic_at_source: true,
            ..Default::default()
        });
        m.lens_profiles =
            crate::lens::lcp::Library::from_texts([("sony.lcp", lcp_with_ca.as_str())])
                .for_photo(&m);
        let c_lcp = r.lens_correction(&m).unwrap();
        let [lcp_r, lcp_b] = c_lcp.chromatic.as_ref().expect("LCP chromatic");
        assert_ne!(lcp_r, &builtin_ca[0]);
        assert_ne!(lcp_b, &builtin_ca[1]);
        assert!((lcp_r.eval(0.) - 1.001).abs() < 1e-5, "{}", lcp_r.eval(0.));
        assert!((lcp_b.eval(0.) - 0.999).abs() < 1e-5, "{}", lcp_b.eval(0.));
        assert!(!c_lcp.chromatic_at_source);
        assert!(r.file_lens_correction_replaced(&m));
    }

    /// When a DNG declares `aux:DistortionCorrectionAlreadyApplied="True"`,
    /// profile distortion is stripped across Adobe LCP, Lensfun, stand-in and
    /// optional built-in profiles while vignetting, chromatic aberration and
    /// always-on DNG opcodes stay intact (#1391).
    #[test]
    fn distortion_already_applied_strips_only_profile_distortion() {
        use crate::lens::lensfun::{LensfunCamera, LensfunChoice, LensfunLens};
        use crate::optics::lensfun::{Calibration, Distortion, DistortionRow, VignettingRow};
        use crate::optics::{LensCorrection, Radial};
        use std::sync::Arc;

        let lcp_full = crate::lens::lcp::test_profile(
            "SONY",
            "FE 55mm F1.8 ZA",
            "Adobe (Sony FE 55mm F1.8 ZA)",
            -0.05,
            -0.5,
        )
        .replace(
            r#"<stCamera:VignetteModel"#,
            r#"<stCamera:ChromaticRedGreenModel stCamera:ScaleFactor="1.001" stCamera:RadialDistortParam1="0.0005"/>
            <stCamera:ChromaticBlueGreenModel stCamera:ScaleFactor="0.999" stCamera:RadialDistortParam1="-0.0005"/>
            <stCamera:VignetteModel"#,
        );
        let lcp_dist_only = crate::lens::lcp::test_profile(
            "SONY",
            "FE 55mm F1.8 ZA",
            "Adobe (Sony FE 55mm F1.8 ZA)",
            -0.05,
            0.,
        )
        .replace(
            r#"<stCamera:VignetteModel stCamera:VignetteModelParam1="0"/>"#,
            "",
        );
        let mut m = Metadata {
            make: "SONY".into(),
            model: "ILCE-7M3".into(),
            lens_model: "FE 55mm F1.8 ZA".into(),
            focal: 35.,
            aperture: 2.,
            width: 6000,
            height: 4000,
            distortion_correction_already_applied: true,
            ..Default::default()
        };
        m.lens_profiles =
            crate::lens::lcp::Library::from_texts([("full.lcp", lcp_full.as_str())]).for_photo(&m);

        // Adobe LCP with distortion + vignetting + CA: distortion stripped, rest kept.
        let mut r = Recipe::for_metadata(&m);
        r.set_profile_corrections(&m, ProfileCorrections::On);
        r.lens_distortion = 2.;
        let c = r.lens_correction(&m).expect("vignetting and CA remain");
        assert!(c.distortion.is_none());
        assert!(c.vignetting.is_some());
        assert!(c.chromatic.is_some());

        // Adobe LCP with distortion only: stripped to None.
        m.lens_profiles =
            crate::lens::lcp::Library::from_texts([("dist.lcp", lcp_dist_only.as_str())])
                .for_photo(&m);
        assert!(r.lens_correction(&m).is_none());
        m.lens_profiles = Default::default();

        // Lensfun with distortion + vignetting: distortion stripped, vignetting kept.
        let lf = |with_vignette: bool| {
            let mut choice = LensfunChoice::unresolved(
                LensfunLens {
                    maker: "Sony".into(),
                    model: "FE 55mm F1.8 ZA".into(),
                    crop: 1.,
                    aspect: 1.5,
                    mounts: vec!["Sony E".into()],
                },
                "FE 55mm F1.8 ZA".into(),
                1,
            );
            choice.camera = Some(LensfunCamera {
                make: "SONY".into(),
                model: "ILCE-7M3".into(),
                crop: 1.,
                aspect: Some(1.5),
                ..Default::default()
            });
            choice.calibration = Some(Arc::new(Calibration {
                crop: 1.,
                aspect: 1.5,
                focal: [35., 35.],
                distortion: vec![DistortionRow {
                    focal: 35.,
                    model: Distortion::Ptlens([0., -0.05, 0.]),
                }],
                vignetting: if with_vignette {
                    vec![VignettingRow {
                        focal: 35.,
                        aperture: 2.,
                        distance: 1000.,
                        k: [-0.4, 0., 0.],
                    }]
                } else {
                    Vec::new()
                },
                ..Default::default()
            }));
            choice
        };
        let mut r_lf = Recipe::for_metadata(&m);
        r_lf.lens_profile = true;
        r_lf.lens_profile_choice.choose_lensfun(lf(true));
        let c_lf = r_lf
            .lens_correction(&m)
            .expect("Lensfun vignetting remains");
        assert!(c_lf.distortion.is_none());
        assert!(c_lf.vignetting.is_some());

        // Lensfun with distortion only: stripped to None (does not fall back to built-in).
        r_lf.lens_profile_choice.choose_lensfun(lf(false));
        assert!(r_lf.lens_correction(&m).is_none());

        // Stand-in and optional built-in profiles: distortion stripped, vignetting kept.
        let warp = Radial::new(vec![0., 1.], vec![1., 1.03]);
        let vig = Radial::new(vec![0., 1.], vec![1., 1.4]);
        let mut stand_in_photo = Metadata {
            lens_stand_in: Some(LensCorrection {
                source: LensCorrection::SONY_BUILTIN.into(),
                default_on: false,
                distortion: warp.clone(),
                vignetting: vig.clone(),
                ..Default::default()
            }),
            distortion_correction_already_applied: true,
            ..Default::default()
        };
        let mut r_si = Recipe::for_metadata(&stand_in_photo);
        r_si.set_profile_corrections(&stand_in_photo, ProfileCorrections::On);
        let c_si = r_si.lens_correction(&stand_in_photo).unwrap();
        assert!(c_si.distortion.is_none());
        assert!(c_si.vignetting.is_some());

        stand_in_photo.lens_stand_in = None;
        stand_in_photo.lens = Some(LensCorrection {
            source: "Nikon built-in".into(),
            default_on: false,
            distortion: warp.clone(),
            vignetting: vig,
            ..Default::default()
        });
        let c_opt = r_si.lens_correction(&stand_in_photo).unwrap();
        assert!(c_opt.distortion.is_none());
        assert!(c_opt.vignetting.is_some());

        // Explicit always-on DNG opcodes stay intact (matches Camera Raw 19.0.1).
        stand_in_photo.lens.as_mut().unwrap().source = LensCorrection::DNG_OPCODES.into();
        stand_in_photo.lens.as_mut().unwrap().default_on = true;
        let c_op = r_si.lens_correction(&stand_in_photo).unwrap();
        assert_eq!(c_op.distortion, warp);
    }

    /// As Camera Raw 18.7 writes it: Denoise on sets manual noise reduction to 0, off
    /// brings Color's defaults back; the Amount stays.
    #[test]
    fn switching_ai_denoise_follows_lightrooms_noise_reduction() {
        let mut r = Recipe {
            noise_luma: 0.3,
            ..Default::default()
        };
        r.set_color_noise_defaults();
        r.ai_denoise.amount = 0.7;
        r.switch_ai_denoise(true);
        assert!(r.ai_denoise.enabled);
        assert_eq!((r.noise_luma, r.noise_chroma), (0., 0.));
        r.switch_ai_denoise(false);
        assert_eq!(r.noise_chroma, 0.25);
        assert_eq!(r.ai_denoise.amount, 0.7);
        // A Color amount set while on is the user's: kept when switching off.
        r.switch_ai_denoise(true);
        r.noise_chroma = 0.4;
        r.switch_ai_denoise(false);
        assert_eq!(r.noise_chroma, 0.4);
    }

    #[test]
    fn ai_upscale_is_mutually_exclusive_with_ai_denoise_and_preserves_manual_nr() {
        let mut r = Recipe {
            sharpening: 0.45,
            noise_luma: 0.3,
            noise_chroma: 0.25,
            ..Default::default()
        };
        r.switch_ai_upscale(true);
        assert!(r.ai_upscale.enabled);
        assert_eq!(
            (r.sharpening, r.noise_luma, r.noise_chroma),
            (0.45, 0.3, 0.25)
        );
        assert!(r.validate().is_ok());
        // Validation rejects having both enabled at once.
        let mut both = r.clone();
        both.ai_denoise.enabled = true;
        assert!(both.validate().is_err());
        // Switching AI Denoise on clears AI Upscale.
        r.switch_ai_denoise(true);
        assert!(r.ai_denoise.enabled && !r.ai_upscale.enabled);
        assert_eq!((r.noise_luma, r.noise_chroma), (0., 0.));
        assert!(r.validate().is_ok());
        // Switching AI Upscale back on turns AI Denoise off (restoring Color NR) and validates.
        r.switch_ai_upscale(true);
        assert!(r.ai_upscale.enabled && !r.ai_denoise.enabled);
        assert_eq!(r.noise_chroma, 0.25);
        assert!(r.validate().is_ok());
        // Turning AI Upscale off leaves manual NR untouched.
        r.switch_ai_upscale(false);
        assert!(!r.ai_upscale.enabled);
        assert_eq!(r.noise_chroma, 0.25);
    }

    /// A film negative conversion round-trips under its stored name; a recipe without
    /// one writes nothing for it, byte for byte as before, and stays at the schema
    /// every release since the one engine reads.
    #[test]
    fn a_negative_conversion_round_trips_and_is_omitted_when_off() {
        use crate::model::negative::{FilmType, NegativeConversion};
        let plain = Recipe {
            exposure: 0.5,
            ..Default::default()
        };
        let before = serde_json::to_string(&plain).unwrap();
        assert!(!before.contains("negative"), "{before}");
        let read: Recipe = serde_json::from_str(&before).unwrap();
        assert_eq!(read.negative, None);
        assert_eq!(serde_json::to_string(&read).unwrap(), before);

        let converted = Recipe {
            negative: Some(NegativeConversion {
                base: [0.9, 0.55, 0.3],
                dmin: [0.05, 0.1, 0.15],
                dmax: [1.1, 1.3, 1.4],
                ..NegativeConversion::new(FilmType::Colour)
            }),
            ..plain
        };
        let saved = serde_json::to_value(&converted).unwrap();
        assert_eq!(saved["negative"]["film"], "colour");
        let back: Recipe = serde_json::from_value(saved).unwrap();
        assert!(back.unknown.is_empty(), "{:?}", back.unknown.keys());
        assert_eq!(back, converted);
        back.validate().unwrap();
        assert_eq!(
            crate::model::saved_format::schema_for(&converted),
            crate::model::saved_format::SCHEMA
        );
    }

    /// Infrared Dust Removal round-trips as a top-level setting; at its default it
    /// writes nothing, and a sensitivity set while it is off is kept. It needs no
    /// new schema version, and an invalid sensitivity is refused.
    #[test]
    fn infrared_dust_round_trips_and_is_omitted_at_its_default() {
        use crate::model::infrared_dust::InfraredDust;
        let plain = Recipe::default();
        let before = serde_json::to_string(&plain).unwrap();
        assert!(!before.contains("infrared"), "{before}");
        let read: Recipe = serde_json::from_str(&before).unwrap();
        assert_eq!(read.infrared_dust, InfraredDust::default());
        for dust in [InfraredDust::new(true, 50.), InfraredDust::new(false, 80.)] {
            let edited = Recipe {
                infrared_dust: dust.clone(),
                ..Recipe::default()
            };
            let saved = serde_json::to_value(&edited).unwrap();
            assert_eq!(saved["infrared_dust"]["enabled"], dust.enabled);
            assert_eq!(saved["infrared_dust"]["sensitivity"], dust.sensitivity);
            let back: Recipe = serde_json::from_value(saved).unwrap();
            assert!(back.unknown.is_empty(), "{:?}", back.unknown.keys());
            assert_eq!(back, edited);
            back.validate().unwrap();
            assert_eq!(
                crate::model::saved_format::schema_for(&edited),
                crate::model::saved_format::schema_for(&plain)
            );
        }
        for sensitivity in [f32::NAN, -1., 100.5] {
            let bad = Recipe {
                infrared_dust: InfraredDust::new(true, sensitivity),
                ..Recipe::default()
            };
            assert!(bad.validate().is_err(), "{sensitivity}");
        }
    }

    /// A member a later release adds to the setting is kept, and written back as it
    /// was: the edit is neither refused nor stripped of it.
    #[test]
    fn a_later_releases_infrared_dust_member_is_kept() {
        let text = r#"{"infrared_dust":{"enabled":true,"sensitivity":40,"mode":"deep"}}"#;
        let read: Recipe = serde_json::from_str(text).unwrap();
        assert!(read.infrared_dust.enabled);
        assert_eq!(read.infrared_dust.sensitivity, 40.);
        read.validate().unwrap();
        let written = serde_json::to_value(&read).unwrap();
        assert_eq!(written["infrared_dust"]["mode"], "deep");
    }

    /// How 0.10.0 and 0.11.0, which predate Infrared Dust Removal, read a recipe
    /// holding it: as a top-level setting they don't know (their `Recipe` flattens
    /// unknown members into `unknown`, and `infrared_dust` isn't among their
    /// obsolete settings), kept and written back as it was. They render the dust
    /// untreated.
    #[test]
    fn a_release_before_infrared_dust_removal_keeps_it_as_an_unknown_setting() {
        use crate::model::infrared_dust::InfraredDust;
        #[derive(Deserialize, Serialize)]
        struct Older {
            exposure: f32,
            #[serde(flatten)]
            unknown: std::collections::BTreeMap<String, serde_json::Value>,
        }
        let healed = Recipe {
            exposure: 0.25,
            infrared_dust: InfraredDust::new(true, 65.),
            ..Default::default()
        };
        let written = serde_json::to_value(&healed).unwrap();
        let older: Older = serde_json::from_value(written.clone()).unwrap();
        assert_eq!(older.unknown["infrared_dust"], written["infrared_dust"]);
        assert!(!crate::model::saved_format::is_obsolete("infrared_dust"));
        let rewritten = serde_json::to_value(&older).unwrap();
        let back: Recipe = serde_json::from_value(rewritten).unwrap();
        assert_eq!(back.infrared_dust, healed.infrared_dust);
    }

    /// How a release that predates the conversion reads a recipe holding one: as a
    /// setting it doesn't know, kept and written back as it was, so going back to this
    /// release finds the conversion again. That release renders the scan unconverted.
    #[test]
    fn a_release_before_the_conversion_keeps_it_as_an_unknown_setting() {
        use crate::model::negative::{FilmType, NegativeConversion};
        /// The part of `Recipe` that matters here, as every release since unknown
        /// settings were kept reads it.
        #[derive(Deserialize, Serialize)]
        struct Older {
            exposure: f32,
            #[serde(flatten)]
            unknown: std::collections::BTreeMap<String, serde_json::Value>,
        }
        let converted = Recipe {
            exposure: 0.25,
            negative: Some(NegativeConversion {
                base: [0.8, 0.5, 0.3],
                ..NegativeConversion::new(FilmType::BlackWhite)
            }),
            ..Default::default()
        };
        let written = serde_json::to_value(&converted).unwrap();
        let older: Older = serde_json::from_value(written.clone()).unwrap();
        assert_eq!(older.unknown["negative"], written["negative"]);
        assert!(!crate::model::saved_format::is_obsolete("negative"));
        let rewritten = serde_json::to_value(&older).unwrap();
        let back: Recipe = serde_json::from_value(rewritten).unwrap();
        assert_eq!(back.negative, converted.negative);
    }

    /// `Recipe::validate` refuses a conversion its own validation refuses, and a
    /// conversion with a field this release doesn't know is not read as one.
    #[test]
    fn a_recipe_with_an_invalid_negative_conversion_is_refused() {
        use crate::model::negative::{FilmType, NegativeConversion};
        let mut r = Recipe {
            negative: Some(NegativeConversion::new(FilmType::Colour)),
            ..Default::default()
        };
        r.validate().unwrap();
        r.negative.as_mut().unwrap().base[1] = 0.;
        assert!(r.validate().is_err());
        r.negative.as_mut().unwrap().base[1] = 0.5;
        r.negative.as_mut().unwrap().dmax[2] = r.negative.as_ref().unwrap().dmin[2];
        assert!(r.validate().is_err());
        let json = serde_json::json!({"negative": {
            "film": "colour", "base": [1.0, 1.0, 1.0],
            "dmin": [0.0, 0.0, 0.0], "dmax": [1.0, 1.0, 1.0],
            "from_a_later_release": 1,
        }});
        assert!(serde_json::from_value::<Recipe>(json).is_err());
    }

    /// A camera with a color matrix, and its profiles as the Profile menu lists them.
    fn camera_and_profiles() -> (
        Metadata,
        Vec<std::sync::Arc<crate::camera_profiles::CameraProfile>>,
    ) {
        let m = Metadata {
            make: "Fujifilm".into(),
            model: "X100F".into(),
            wb: [2., 1., 1.8],
            daylight_wb: [2., 1., 1.8],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            cam_xyz: [[0.9, -0.3, -0.1], [-0.4, 1.2, 0.2], [-0.1, 0.2, 0.6]],
            ..Default::default()
        };
        let profiles = crate::camera_profiles::listed_from(&[], &m).profiles;
        (m, profiles)
    }

    /// Turning a colour conversion on, from off or from black & white, over RAWmakase
    /// Color, the default look, chooses RAWmakase Standard, its base: the same matrices
    /// and baseline without the look's colour enhancement. Only the profile and the
    /// conversion change; every other setting stays bit for bit, the white balance's
    /// gains, Temp and Tint, and a saved baseline exposure the camera's data no longer
    /// gives among them. (Choosing the profile as the Profile menu does read Temp and
    /// Tint back through it, a few thousandths off, which Auto Sync then took as a
    /// change of white balance, and reset the baseline.)
    #[test]
    fn turning_a_colour_conversion_on_over_rawmakase_color_changes_only_the_profile() {
        use crate::camera_profiles::open;
        use crate::model::negative::{FilmType, NegativeConversion};
        use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};
        let (m, profiles) = camera_and_profiles();
        let mut warm = Recipe::with_profile_preference(&m, &profiles, ProfilePreference::Rawmakase);
        assert_eq!(warm.profile.as_ref().unwrap().name, open::COLOR);
        warm.temperature = 4300.;
        warm.tint = 12.;
        warm.update_wb(&m);
        // A baseline saved by a release whose camera data differed.
        let mut saved_baseline = warm.clone();
        assert_ne!(saved_baseline.camera_exposure, 0.);
        saved_baseline.camera_exposure = 0.;
        // An as-shot white balance beyond what Temp and Tint can show: the gains are 1,
        // and the controls the nearest they reach.
        let far = Metadata {
            wb: [8., 1., 1.],
            ..m.clone()
        };
        let far_shot =
            Recipe::with_profile_preference(&far, &profiles, ProfilePreference::Rawmakase);
        assert_eq!(far_shot.wb, [1.; 3]);
        let measured = NegativeConversion {
            decode: Default::default(),
            base: [0.8, 0.5, 0.3],
            dmin: [0.05, 0.1, 0.15],
            dmax: [1.1, 1.3, 1.4],
            film: FilmType::BlackWhite,
        };
        for (photo, start) in [(&m, warm), (&m, saved_baseline), (&far, far_shot)] {
            let standard = std::sync::Arc::new(open::standard(photo).unwrap());
            for (from, conversion) in [
                (None, NegativeConversion::new(FilmType::Colour)),
                (Some(measured.clone()), measured.with_film(FilmType::Colour)),
            ] {
                let before = Recipe {
                    negative: from,
                    ..start.clone()
                };
                let mut r = before.clone();
                r.set_negative_film(Some(FilmType::Colour));
                let want = Recipe {
                    negative: Some(conversion),
                    profile: Some(standard.clone()),
                    ..before.clone()
                };
                assert_eq!(r, want);
                r.validate().unwrap();
                // What Sync and Auto Sync take from the step: the conversion and the
                // profile, never a white balance.
                let changed = GroupSelection::all().changed(&before, &r);
                let mut expected = GroupSelection::none();
                expected.set(SettingGroup::NegativeConversion, GroupInclusion::Included);
                expected.set(SettingGroup::TreatmentAndProfile, GroupInclusion::Included);
                assert_eq!(changed, expected);
            }
        }
    }

    /// Another photo of the same camera, with a white balance of its own, synced the
    /// step that turned a colour conversion on keeps its white balance and takes the
    /// conversion and RAWmakase Standard, bit for bit (see `settings_groups::transfer`).
    #[test]
    fn syncing_the_step_keeps_another_photos_white_balance() {
        use crate::camera_profiles::open;
        use crate::model::negative::FilmType;
        use crate::model::settings_groups::{GroupSelection, Source, Target, transfer};
        let (m, profiles) = camera_and_profiles();
        let mut before =
            Recipe::with_profile_preference(&m, &profiles, ProfilePreference::Rawmakase);
        before.temperature = 4300.;
        before.tint = 12.;
        before.update_wb(&m);
        let mut after = before.clone();
        after.set_negative_film(Some(FilmType::Colour));
        let mut other =
            Recipe::with_profile_preference(&m, &profiles, ProfilePreference::Rawmakase);
        other.temperature = 6500.;
        other.tint = -8.;
        other.update_wb(&m);
        let synced = transfer(
            Source {
                recipe: &after,
                metadata: &m,
            },
            &other,
            &GroupSelection::all().changed(&before, &after),
            Target {
                metadata: &m,
                profiles: &profiles,
            },
            &crate::lens::lensfun::installed::Handle::none(),
        )
        .recipe;
        assert_eq!(
            (synced.wb, synced.temperature, synced.tint),
            (other.wb, other.temperature, other.tint)
        );
        assert_eq!(synced.negative, after.negative);
        assert_eq!(synced.profile.as_ref().unwrap().name, open::STANDARD);
    }

    /// Any profile but RAWmakase Color at full Amount is a choice the user (or the
    /// default profile setting) made, and turning a colour conversion on keeps it: a
    /// DCP, Adobe Color, a creative look, the camera matrix, a rendered file's
    /// Embedded, and RAWmakase Color at another Amount. Black & white and Off never
    /// change the profile.
    #[test]
    fn a_chosen_profile_stays_when_a_conversion_is_turned_on_or_off() {
        use crate::camera_profiles::{CameraProfile, open};
        use crate::model::negative::{FilmType, NegativeConversion};
        use std::sync::Arc;
        let (m, profiles) = camera_and_profiles();
        let start = Recipe::with_profile_preference(&m, &profiles, ProfilePreference::Rawmakase);
        let color = start.profile.clone().unwrap();
        let renamed = |name: &str| {
            let mut p = (*color).clone();
            p.name = name.into();
            Some(Arc::new(p))
        };
        let mut dcp = CameraProfile::camera_matrix_default(&m).unwrap();
        dcp.name = "Fujifilm X100F Camera Provia".into();
        let look = profiles
            .iter()
            .find(|p| p.enhanced.is_some() && p.name != open::COLOR)
            .cloned()
            .expect("a creative look is listed");
        let kept = [
            (Some(Arc::new(dcp)), 1.),
            (renamed("Adobe Color"), 1.),
            (Some(look), 1.),
            (
                Some(Arc::new(CameraProfile::camera_matrix_default(&m).unwrap())),
                1.,
            ),
            (None, 1.),
            (Some(color.clone()), 0.6),
        ];
        for (profile, amount) in kept {
            let r = Recipe {
                profile,
                profile_amount: amount,
                ..start.clone()
            };
            let mut on = r.clone();
            on.set_negative_film(Some(FilmType::Colour));
            assert_eq!(
                (&on.profile, on.profile_amount),
                (&r.profile, r.profile_amount)
            );
        }
        let rendered = Metadata {
            source: crate::camera_data::Source::Rendered,
            ..Default::default()
        };
        let mut scan = Recipe::for_rendered(&rendered);
        let embedded = scan.profile.clone();
        scan.set_negative_film(Some(FilmType::Colour));
        assert_eq!(scan.profile, embedded);
        // Black & white and Off leave RAWmakase Color.
        let mut bw = start.clone();
        bw.set_negative_film(Some(FilmType::BlackWhite));
        assert_eq!(
            bw.negative,
            Some(NegativeConversion::new(FilmType::BlackWhite))
        );
        assert_eq!(bw.profile, Some(color.clone()));
        let mut off = Recipe {
            negative: Some(NegativeConversion::new(FilmType::Colour)),
            ..start
        };
        off.set_negative_film(None);
        assert_eq!((off.negative, off.profile), (None, Some(color)));
    }

    /// Choosing a profile, as the Profile menu and the Looks tab do: it starts at
    /// 100% whatever the old one's Amount was, and the old one comes back for the
    /// Treatment to follow.
    #[test]
    fn choosing_a_profile_starts_it_at_full_amount_and_returns_the_old_one() {
        use std::sync::Arc;
        let m = Metadata {
            source: crate::camera_data::Source::Rendered,
            ..Default::default()
        };
        let a = Arc::new(crate::camera_profiles::CameraProfile::embedded(&m));
        let mut b = (*a).clone();
        b.name = "B".into();
        let b = Arc::new(b);
        for metadata in [Some(&m), None] {
            let mut r = Recipe {
                profile: Some(a.clone()),
                profile_amount: 0.4,
                ..Recipe::default()
            };
            assert_eq!(r.choose_profile(Some(b.clone()), metadata), Some(a.clone()));
            assert_eq!(r.profile, Some(b.clone()));
            assert_eq!(r.profile_amount, 1.);
        }
    }

    /// When a photo's as-shot `Metadata::wb` (normalized to green = 1) has a
    /// channel below 1 — common for linear raw DNGs and Sony small RAWs whose
    /// residual WB sits around `[1, 1, 1]` — As Shot keeps the same DNG SDK
    /// scale (`min(r.wb * m.wb) == 1`) as Custom WB at the same Temp and Tint.
    #[test]
    fn as_shot_white_balance_matches_custom_when_residual_wb_has_channel_below_one() {
        let (mut m, profiles) = camera_and_profiles();
        let baked = [2150. / 1120., 1., 2050. / 1120.];
        let as_shot_sensor = [2688. / 1024., 1., 1636. / 1024.];
        m.dng_analog_balance = Some(baked);
        m.wb = std::array::from_fn(|c| as_shot_sensor[c] / baked[c]);
        assert!(m.wb[2] < 1., "expected residual blue gain < 1: {:?}", m.wb);

        let as_shot = Recipe::with_profile_preference(&m, &profiles, ProfilePreference::Rawmakase);
        let mut custom = as_shot.clone();
        custom.update_wb(&m);

        for c in 0..3 {
            assert!(
                (as_shot.wb[c] - custom.wb[c]).abs() < 1e-3,
                "As Shot {:?} vs Custom {:?} at ({}, {})",
                as_shot.wb,
                custom.wb,
                as_shot.temperature,
                as_shot.tint,
            );
        }
        let least = (0..3)
            .map(|c| as_shot.wb[c] * m.wb[c])
            .fold(f32::MAX, f32::min);
        assert!((least - 1.).abs() < 1e-4, "least={least}");

        // Picking a neutral gray pixel with the eyedropper keeps the same
        // DNG SDK scale instead of darkening back to [1; 3], and picking an
        // off-neutral color matches `update_wb` at the solved Temp and Tint.
        for pick in [[1.; 3], [0.8, 1., 1.2]] {
            let mut picked = as_shot.clone();
            picked.pick_white_balance(pick, &m);
            let mut from_controls = picked.clone();
            from_controls.update_wb(&m);
            for c in 0..3 {
                assert!(
                    (picked.wb[c] - from_controls.wb[c]).abs() < 1e-3,
                    "pick {pick:?}: picked {:?} vs controls {:?}",
                    picked.wb,
                    from_controls.wb,
                );
            }
            let picked_least = (0..3)
                .map(|c| picked.wb[c] * m.wb[c])
                .fold(f32::MAX, f32::min);
            assert!(
                (picked_least - 1.).abs() < 1e-4,
                "pick {pick:?}: least={picked_least}"
            );
        }
    }
}
