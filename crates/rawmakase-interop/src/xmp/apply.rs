use super::PhotoMeasures;
use super::Preset;
use crate::lens::lensfun::installed::Handle;
use crate::model::camera_raw as crs;
use crate::model::color_grading::Region;
use crate::model::recipe::Recipe;
use crate::{camera_data::Metadata, camera_profiles::CameraProfile};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
fn number(values: &BTreeMap<String, String>, key: &str) -> Result<Option<f32>> {
    values
        .get(key)
        .map(|s| {
            let v = s
                .parse::<f32>()
                .with_context(|| format!("Invalid {key}: {s}"))?;
            ensure!(v.is_finite(), "Non-finite {key}");
            Ok(v)
        })
        .transpose()
}
pub(crate) fn boolean(values: &BTreeMap<String, String>, key: &str) -> Result<Option<bool>> {
    values
        .get(key)
        // Lightroom writes some flags empty (e.g. ConvertToGrayscale=""),
        // meaning not set.
        .filter(|s| !s.trim().is_empty())
        .map(|s| match s.to_ascii_lowercase().as_str() {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            _ => anyhow::bail!("Invalid boolean {key}"),
        })
        .transpose()
}
/// The settings Lightroom's Auto Settings sets.
pub(crate) const AUTO_TONE_KEYS: [&str; 8] = [
    crs::EXPOSURE.key,
    crs::CONTRAST.key,
    crs::HIGHLIGHTS.key,
    crs::SHADOWS.key,
    crs::WHITES.key,
    crs::BLACKS.key,
    crs::VIBRANCE.key,
    crs::SATURATION.key,
];
/// The value Lightroom's catalog holds in each of [`AUTO_TONE_KEYS`] while an Auto
/// Settings is still to be measured.
pub(crate) const UNMEASURED: f32 = -999999.;
/// Whether `key` holds Lightroom's placeholder for an Auto Settings not measured
/// yet: [`UNMEASURED`], with `AutoTone` on. Any other value is read as it is.
fn unmeasured(values: &BTreeMap<String, String>, key: &str) -> Result<bool> {
    Ok(AUTO_TONE_KEYS.contains(&key)
        && boolean(values, "AutoTone")? == Some(true)
        && values
            .get(key)
            .is_some_and(|v| v.trim().parse::<f32>().ok() == Some(UNMEASURED)))
}
struct Settings<'a> {
    values: &'a BTreeMap<String, String>,
    seen: BTreeSet<String>,
}
impl Settings<'_> {
    /// [`Self::assign`], leaving `out` as it is for an Auto Settings still to be
    /// measured (see [`unmeasured`]).
    fn assign_tone(&mut self, slider: crs::Slider, out: &mut f32) -> Result<()> {
        if unmeasured(self.values, slider.key)? {
            self.seen.insert(slider.key.to_string());
            return Ok(());
        }
        let limit = if slider == crs::EXPOSURE { 8. } else { 1. };
        self.assign(slider, out, -limit, limit)
    }
    /// `slider`'s value in recipe units into `out`, when it is set; an error outside
    /// `lo..=hi` (in recipe units).
    fn assign(&mut self, slider: crs::Slider, out: &mut f32, lo: f32, hi: f32) -> Result<()> {
        let key = slider.key;
        self.seen.insert(key.to_string());
        if let Some(value) = number(self.values, key)? {
            let value = value * slider.scale();
            ensure!(
                (lo..=hi).contains(&value),
                "{key} is outside supported range"
            );
            *out = value;
        }
        Ok(())
    }
}
pub(crate) fn is_metadata_key(key: &str) -> bool {
    METADATA.contains(&key)
}
const METADATA: &[&str] = &[
    "Version",
    "ProcessVersion",
    "HasSettings",
    "HasCrop",
    "PresetType",
    "Cluster",
    "UUID",
    "SupportsAmount",
    "SupportsAmount2",
    "SupportsColor",
    "SupportsMonochrome",
    "SupportsHighDynamicRange",
    "SupportsNormalDynamicRange",
    "SupportsSceneReferred",
    "SupportsOutputReferred",
    "CameraModelRestriction",
    "Copyright",
    "ContactInfo",
    "Name",
    "ShortName",
    "SortName",
    "Description",
    "Group",
    "ToneCurveName",
    "ToneCurveName2012",
    "ExtendedToneCurveName2012",
    "CameraProfileDigest",
    // Bookkeeping/provenance keys Camera Raw writes alongside resolved edits;
    // verified 0 pixel diff in Camera Raw 19.0.1 (#1617).
    "AutoToneDigest",
    "AutoToneDigestNoSat",
    "AutoToneDigestPV2",
    "AutoWhiteVersion",
    "ToggleStyleAmount",
    "ToggleStyleDigest",
    "MissingCameraProfile",
    "MissingCameraProfileDigest",
    "ShowInPresets",
    "ShowInQuickActions",
    "OverrideLookVignette",
    "CompatibleVersion",
    "AlreadyApplied",
    // Lightroom 18 marks presets that may carry filters; `FilterList` holds them.
    "AllowFilters",
    "RawFileName",
    // Marks a preset made in RAWmakase, which it may update, rename or delete.
    "RAWmakasePreset",
    // Operators and white balance a recipe of an earlier RAWmakase kept from before
    // they were measured; one engine now renders every edit, so they are ignored.
    "RAWmakaseOriginal",
    "RAWmakaseMarkers",
    "RAWmakaseWhiteBalanceModel",
];
/// The profile named `name` that fits `m` (DCP, embedded DNG profile,
/// built-in, or enhanced look), without any Adobe fallback.
pub(crate) fn profile_named(
    name: &str,
    m: &Metadata,
    profiles: &[Arc<CameraProfile>],
) -> Option<Arc<CameraProfile>> {
    profiles
        .iter()
        .find(|p| p.name == name && p.ensure_camera(m).is_ok())
        .cloned()
}

/// The enhanced look named `name` (with optional `uuid`) that fits `m`,
/// without any Adobe fallback: prefers an exact `(name, uuid)` match, then
/// `uuid` alone (so a renamed look still resolves), or `name` alone when
/// `uuid` is `None`. Never matches a non-enhanced DCP.
pub(crate) fn look_named(
    name: &str,
    uuid: Option<&str>,
    m: &Metadata,
    profiles: &[Arc<CameraProfile>],
) -> Option<Arc<CameraProfile>> {
    let looks = || {
        profiles
            .iter()
            .filter(|p| p.ensure_camera(m).is_ok())
            .filter_map(|p| Some((p, p.enhanced.as_ref()?)))
    };
    looks()
        .find(|(p, look)| {
            p.name == name && uuid.is_none_or(|uuid| look.uuid.eq_ignore_ascii_case(uuid))
        })
        .or_else(|| {
            let uuid = uuid?;
            looks().find(|(_, look)| look.uuid.eq_ignore_ascii_case(uuid))
        })
        .map(|(p, _)| p)
        .cloned()
}

impl Preset {
    /// Apply to a private recipe, publishing only after every stage validates. A
    /// Lensfun lens the settings name resolves against `lensfun`.
    pub fn apply(
        &self,
        base: &Recipe,
        m: &Metadata,
        profiles: &[Arc<CameraProfile>],
        image: Option<&dyn PhotoMeasures>,
        lensfun: &Handle,
    ) -> Result<Recipe> {
        ensure!(self.blockers.is_empty(), "{}", self.blockers.join("; "));
        let mut settings = Settings {
            values: &self.settings,
            seen: METADATA.iter().map(|key| key.to_string()).collect(),
        };
        let mut recipe = base.clone();
        self.apply_profile(&mut settings, &mut recipe, m, profiles)?;
        self.apply_treatment(&mut settings, &mut recipe, m, profiles)?;
        self.apply_basic(&mut settings, &mut recipe)?;
        // Auto white balance is measured on the crop, so geometry comes first.
        self.apply_geometry(&mut settings, &mut recipe, m, lensfun)?;
        // Before white balance: Auto measures the photo as Upright frames it.
        self.apply_upright(&mut settings, &mut recipe)?;
        self.apply_white_balance(&mut settings, &mut recipe, m, image)?;
        self.apply_color_mixer(&mut settings, &mut recipe)?;
        self.apply_curves(&mut settings, &mut recipe)?;
        self.apply_grading(&mut settings, &mut recipe)?;
        self.apply_effects(&mut settings, &mut recipe)?;
        self.apply_auto_gray_mix(&mut settings, &mut recipe, m, image)?;
        self.apply_auto_tone(&mut settings, &mut recipe, image)?;
        self.apply_panels(&mut settings, &mut recipe)?;
        self.apply_hdr(&mut settings, &mut recipe)?;
        let skipped = self.apply_local(&mut recipe, m);
        ensure!(skipped.is_empty(), "{}", skipped.join("; "));
        self.validate_remaining(&mut settings, m, &recipe)?;
        self.keep_upright_fitting(base, &mut recipe);
        recipe.preset_name = self.name.clone();
        recipe.validate()?;
        Ok(recipe)
    }
    /// Lightroom-style best effort: when `apply` rejects the preset (missing
    /// profile, camera restriction, unsupported settings), apply every stage
    /// that validates, keep the base values for stages that don't, and return
    /// what was skipped. Fails if the combined recipe is invalid. A Lensfun lens
    /// resolves against `lensfun`.
    pub fn apply_lenient(
        &self,
        base: &Recipe,
        m: &Metadata,
        profiles: &[Arc<CameraProfile>],
        image: Option<&dyn PhotoMeasures>,
        lensfun: &Handle,
    ) -> Result<(Recipe, Vec<String>)> {
        if let Ok(recipe) = self.apply(base, m, profiles, image, lensfun) {
            return Ok((recipe, self.ignored_white_balance(m).into_iter().collect()));
        }
        let mut warnings = self.blockers.clone();
        warnings.extend(self.ignored_white_balance(m));
        let mut settings = Settings {
            values: &self.settings,
            seen: METADATA.iter().map(|key| key.to_string()).collect(),
        };
        let mut recipe = base.clone();
        let mut stage = |recipe: &mut Recipe, result: &dyn Fn(&mut Recipe) -> Result<()>| {
            let backup = recipe.clone();
            if let Err(e) = result(recipe) {
                *recipe = backup;
                warnings.push(format!("{e:#}"));
            }
        };
        let settings = std::cell::RefCell::new(&mut settings);
        stage(&mut recipe, &|r| {
            self.apply_profile(&mut settings.borrow_mut(), r, m, profiles)
        });
        stage(&mut recipe, &|r| {
            self.apply_treatment(&mut settings.borrow_mut(), r, m, profiles)
        });
        stage(&mut recipe, &|r| {
            self.apply_basic(&mut settings.borrow_mut(), r)
        });
        stage(&mut recipe, &|r| {
            self.apply_geometry(&mut settings.borrow_mut(), r, m, lensfun)
        });
        stage(&mut recipe, &|r| {
            self.apply_upright(&mut settings.borrow_mut(), r)
        });
        stage(&mut recipe, &|r| {
            self.apply_white_balance(&mut settings.borrow_mut(), r, m, image)
        });
        stage(&mut recipe, &|r| {
            self.apply_color_mixer(&mut settings.borrow_mut(), r)
        });
        stage(&mut recipe, &|r| {
            self.apply_curves(&mut settings.borrow_mut(), r)
        });
        stage(&mut recipe, &|r| {
            self.apply_grading(&mut settings.borrow_mut(), r)
        });
        stage(&mut recipe, &|r| {
            self.apply_effects(&mut settings.borrow_mut(), r)
        });
        stage(&mut recipe, &|r| {
            self.apply_auto_gray_mix(&mut settings.borrow_mut(), r, m, image)
        });
        stage(&mut recipe, &|r| {
            self.apply_auto_tone(&mut settings.borrow_mut(), r, image)
        });
        stage(&mut recipe, &|r| {
            self.apply_panels(&mut settings.borrow_mut(), r)
        });
        stage(&mut recipe, &|r| {
            self.apply_hdr(&mut settings.borrow_mut(), r)
        });
        stage(&mut recipe, &|r| {
            self.validate_remaining(&mut settings.borrow_mut(), m, r)
        });
        // Spots and masks that convert apply; the rest are reported.
        let skipped = self.apply_local(&mut recipe, m);
        warnings.extend(skipped);
        self.keep_upright_fitting(base, &mut recipe);
        recipe.preset_name = self.name.clone();
        recipe.validate()?;
        Ok((recipe, warnings))
    }
    /// Upright corrections analysed through other lens settings than the result's no
    /// longer fit the photo: they are dropped for a new analysis, unless these settings
    /// bring Lightroom's own corrections, made with them.
    fn keep_upright_fitting(&self, base: &Recipe, r: &mut Recipe) {
        use crate::model::transform::LensInputs;
        // Whether the Upright stage installs corrections of its own: tried on a copy,
        // since a lenient apply rolls back a stage that fails.
        let mut trial = r.clone();
        trial.upright.corrections.clear();
        let mut settings = Settings {
            values: &self.settings,
            seen: BTreeSet::new(),
        };
        let brought = self.apply_upright(&mut settings, &mut trial).is_ok()
            && !trial.upright.corrections.is_empty();
        if !brought && LensInputs::of(r) != LensInputs::of(base) {
            r.upright.analyse_again();
        }
    }
    /// The camera profile this preset asks for, if any.
    fn requested_profile(&self) -> Option<&str> {
        self.settings
            .get("CameraProfile")
            .map(|name| match name.as_str() {
                "Default Profile" => "Adobe Standard",
                name => name,
            })
    }
    /// The imported profile named `name` for this camera. Built-in presets and a
    /// photo's own Lightroom edit fall back from Adobe Standard to the DNG's own
    /// profile, then RAWmakase Standard, and from Adobe Color to RAWmakase Color, so
    /// they render close to what was intended without Adobe's files (an edit made on
    /// Adobe Standard would otherwise keep RAWmakase Color, the new-photo default).
    /// Imported presets still need the exact profile. Another camera's profile is
    /// never used, and one Adobe look never stands in for another.
    fn resolve_profile(
        &self,
        name: &str,
        m: &Metadata,
        profiles: &[Arc<CameraProfile>],
    ) -> Option<Arc<CameraProfile>> {
        profile_named(name, m, profiles).or_else(|| {
            if !self.falls_back() {
                return None;
            }
            match name {
                "Adobe Standard" => crate::camera_profiles::builtin(m)
                    .or_else(|| profile_named(crate::camera_profiles::open::STANDARD, m, profiles)),
                "Adobe Color" => profile_named(crate::camera_profiles::open::COLOR, m, profiles),
                _ => None,
            }
        })
    }
    /// The imported enhanced look this preset names (Lightroom writes Adobe Color and
    /// the other Adobe looks as a `Look` over Adobe Standard). Where `resolve_profile`
    /// falls back, Adobe Color falls back to RAWmakase Color too. A look renamed in
    /// the library since is found by the UUID the preset carries.
    fn resolve_look(
        &self,
        m: &Metadata,
        profiles: &[Arc<CameraProfile>],
    ) -> Option<Arc<CameraProfile>> {
        look_named(&self.look, self.look_uuid(), m, profiles).or_else(|| {
            (self.falls_back() && self.look == "Adobe Color")
                .then(|| profile_named(crate::camera_profiles::open::COLOR, m, profiles))
                .flatten()
        })
    }
    /// The fitted camera look these settings carry (`rawmakase:FittedProfile`), for
    /// a look that names one: an error when it is missing, damaged, altered or for
    /// another camera, which the settings then can't render as they were made.
    fn fitted_profile(&self, m: &Metadata) -> Result<Option<CameraProfile>> {
        let carried = self.settings.get(super::FITTED_PROFILE_KEY);
        if self.look != crate::camera_profiles::fitted::LOOK && carried.is_none() {
            return Ok(None);
        }
        let carried = carried.context("The fitted camera look's profile is missing")?;
        let p = crate::camera_profiles::fitted::from_carried(carried, m)
            .context("The fitted camera look can't be used")?;
        if let Some(uuid) = self.settings.get("RAWmakaseLookUUID") {
            let own = p.enhanced.as_ref().map(|e| e.uuid.as_str()).unwrap_or("");
            ensure!(
                own.eq_ignore_ascii_case(uuid),
                "The fitted camera look does not match its UUID"
            );
        }
        Ok(Some(p))
    }
    /// The UUID of the look this preset names, when it carries one.
    fn look_uuid(&self) -> Option<&str> {
        self.settings
            .get("RAWmakaseLookUUID")
            .map(String::as_str)
            .filter(|uuid| !uuid.is_empty())
    }
    /// Whether this preset's look, if it names one, can be rendered here.
    pub fn look_available(&self, m: &Metadata, profiles: &[Arc<CameraProfile>]) -> bool {
        self.look.is_empty() || self.resolve_look(m, profiles).is_some()
    }
    /// Built-in presets and a photo's own Lightroom edit stand in RAWmakase's profiles
    /// for missing Adobe ones; imported presets need the exact profile.
    fn falls_back(&self) -> bool {
        self.builtin || self.photo_settings
    }
    /// When this preset will render with a different profile than it names (see
    /// `resolve_profile`), the names of both.
    pub fn profile_substitute(
        &self,
        m: &Metadata,
        profiles: &[Arc<CameraProfile>],
    ) -> Option<(String, String)> {
        let (name, used) = if self.look.is_empty() {
            let name = self.requested_profile()?;
            (name, self.resolve_profile(name, m, profiles)?)
        } else {
            (self.look.as_str(), self.resolve_look(m, profiles)?)
        };
        // The very look, renamed in the library since, stands in for nothing.
        let same_look = !self.look.is_empty()
            && self.look_uuid().is_some_and(|uuid| {
                used.enhanced
                    .as_ref()
                    .is_some_and(|look| look.uuid.eq_ignore_ascii_case(uuid))
            });
        (used.name != name && !same_look).then(|| (name.to_string(), used.name.clone()))
    }
    fn apply_profile(
        &self,
        settings: &mut Settings<'_>,
        r: &mut Recipe,
        m: &Metadata,
        profiles: &[Arc<CameraProfile>],
    ) -> Result<()> {
        let v = settings.values;
        if let Some(model) = v.get("CameraModelRestriction").filter(|s| !s.is_empty()) {
            ensure!(
                model.eq_ignore_ascii_case(&m.model)
                    || model.eq_ignore_ascii_case(&format!("{} {}", m.make, m.model)),
                "Preset is restricted to {model}"
            );
        }
        settings.seen.insert("RequiresRGBTables".into());
        ensure!(
            boolean(v, "RequiresRGBTables")? != Some(true),
            "Preset requires external RGB tables"
        );
        settings.seen.insert("CameraProfile".into());
        settings.seen.insert(super::FITTED_PROFILE_KEY.into());
        settings.seen.insert("RAWmakaseLookUUID".into());
        // A fitted camera look renders from the profile the settings carry, checked,
        // never from a profile of its name: no other photo's fit is this one.
        if let Some(fitted) = self.fitted_profile(m)? {
            r.profile = Some(Arc::new(fitted));
        } else {
            if let Some(name) = self.requested_profile() {
                r.profile = Some(self.resolve_profile(name, m, profiles).ok_or_else(|| {
                    rawmakase_model::error::MissingProfile::new(format!(
                        "Missing camera profile ‘{name}’ for {}",
                        m.model
                    ))
                })?);
            }
            if !self.look.is_empty() {
                r.profile = Some(self.resolve_look(m, profiles).with_context(|| {
                    format!(
                        "Missing or unsupported enhanced profile ‘{}’ for {}",
                        self.look, m.model
                    )
                })?);
            }
        }
        // A new profile starts at 100%; a look that supports Amount takes the preset's.
        settings.seen.insert(super::look::SETTING.into());
        if v.contains_key("CameraProfile") || !self.look.is_empty() {
            r.profile_amount = 1.;
        }
        if let Some(amount) = v.get(super::look::SETTING)
            && !self.look.is_empty()
            && r.profile.as_ref().is_some_and(|p| p.supports_amount())
        {
            r.profile_amount = super::look::LookAmount::parse(amount)?.0;
        }
        if v.contains_key("CameraProfile") || !self.look.is_empty() {
            r.use_camera_baseline(m);
        }
        Ok(())
    }

    fn apply_basic(&self, settings: &mut Settings<'_>, r: &mut Recipe) -> Result<()> {
        settings.assign_tone(crs::EXPOSURE, &mut r.exposure)?;
        settings.assign_tone(crs::CONTRAST, &mut r.contrast)?;
        settings.assign_tone(crs::HIGHLIGHTS, &mut r.highlights)?;
        settings.assign_tone(crs::SHADOWS, &mut r.shadows)?;
        settings.assign_tone(crs::WHITES, &mut r.whites)?;
        settings.assign_tone(crs::BLACKS, &mut r.blacks)?;
        settings.assign_tone(crs::SATURATION, &mut r.saturation)?;
        settings.assign_tone(crs::VIBRANCE, &mut r.vibrance)?;
        settings.assign(crs::SHARPNESS, &mut r.sharpening, 0., 1.)?;
        settings.assign(crs::SHARPEN_RADIUS, &mut r.sharpening_radius, 0.5, 3.)?;
        settings.assign(crs::SHARPEN_DETAIL, &mut r.sharpening_detail, 0., 1.)?;
        settings.assign(crs::SHARPEN_EDGE_MASKING, &mut r.sharpening_masking, 0., 1.)?;
        settings.assign(crs::LUMINANCE_SMOOTHING, &mut r.noise_luma, 0., 1.)?;
        settings.assign(crs::COLOR_NOISE_REDUCTION, &mut r.noise_chroma, 0., 1.)?;
        // Lightroom's Denoise, from the Enhance filter (`filter_list`): AI Denoise at its
        // Amount. Without one, the photo's own setting stays.
        let key = super::filter_list::AI_DENOISE;
        settings.seen.insert(key.into());
        if let Some(amount) = number(settings.values, key)? {
            ensure!(
                (0. ..=100.).contains(&amount),
                "{key} is outside supported range"
            );
            r.ai_denoise = crate::model::ai_denoise::AiDenoise {
                enabled: true,
                amount: amount / 100.,
            };
            r.ai_upscale = Default::default();
        }
        // Lightroom's 2× Super Resolution, from the Enhance filter (`filter_list`):
        // imports as AI Upscale, clearing any conflicting AI Denoise. Without one,
        // the photo's own setting stays (symmetrically with AI Denoise above).
        let upscale_key = super::filter_list::AI_UPSCALE;
        settings.seen.insert(upscale_key.into());
        if boolean(settings.values, upscale_key)? == Some(true) {
            r.ai_upscale = crate::model::ai_upscale::AiUpscale { enabled: true };
            r.ai_denoise.enabled = false;
        }
        Ok(())
    }

    fn apply_white_balance(
        &self,
        settings: &mut Settings<'_>,
        r: &mut Recipe,
        m: &Metadata,
        image: Option<&dyn PhotoMeasures>,
    ) -> Result<()> {
        let v = settings.values;
        settings.seen.insert("WhiteBalance".into());
        settings.seen.insert("Temperature".into());
        settings.seen.insert("Tint".into());
        if m.is_rendered() {
            return self.apply_relative_white_balance(settings, r, m, image);
        }
        match v.get("WhiteBalance").map(String::as_str) {
            Some("As Shot") => {
                r.reset_white_balance(m);
                // Photo sidecars/catalogs contain resolved WB numbers, even when
                // the provenance label remains As Shot. Presets retain camera-relative semantics.
                if self.photo_settings
                    && let (Some(temperature), Some(tint)) =
                        (number(v, "Temperature")?, number(v, "Tint")?)
                {
                    r.temperature = temperature;
                    r.tint = tint;
                    r.update_wb(m);
                }
            }
            Some("Auto") => {
                if self.photo_settings
                    && let (Some(temperature), Some(tint)) =
                        (number(v, "Temperature")?, number(v, "Tint")?)
                {
                    r.temperature = temperature;
                    r.tint = tint;
                    r.update_wb(m);
                    r.auto_white_balance = Some([r.temperature, r.tint]);
                } else if let Some(photo) = image {
                    // Settings without resolved values get the WB menu's Auto.
                    *r = photo.auto_white_balance(r)?;
                }
            }
            Some("Custom") | None => {
                let mut changed = false;
                if let Some(t) = number(v, "Temperature")? {
                    r.temperature = t;
                    changed = true;
                }
                if let Some(t) = number(v, "Tint")? {
                    r.tint = t;
                    changed = true;
                }
                if changed {
                    r.update_wb(m);
                }
            }
            // Lightroom's named presets. Photo settings carry the values Lightroom
            // resolved for the camera; a preset may name the mode alone.
            Some(name)
                if let Some(named) =
                    crate::model::white_balance::NamedWhiteBalance::from_name(name) =>
            {
                let values = named.values();
                r.temperature = number(v, "Temperature")?.unwrap_or(values.temperature);
                r.tint = number(v, "Tint")?.unwrap_or(values.tint);
                r.update_wb(m);
                r.auto_white_balance = None;
            }
            Some(other) => anyhow::bail!("Unsupported white balance mode: {other}"),
        }
        Ok(())
    }

    /// A rendered file's white balance, as Lightroom keeps it: relative Temp and Tint
    /// (`IncrementalTemperature`, `IncrementalTint`). Kelvin values and the named
    /// modes are for RAW files and are ignored (see `ignored_white_balance`).
    fn apply_relative_white_balance(
        &self,
        settings: &mut Settings<'_>,
        r: &mut Recipe,
        m: &Metadata,
        image: Option<&dyn PhotoMeasures>,
    ) -> Result<()> {
        let v = settings.values;
        let keys = ["IncrementalTemperature", "IncrementalTint"];
        settings.seen.extend(keys.map(String::from));
        let given = keys.iter().any(|key| v.contains_key(*key));
        match v.get("WhiteBalance").map(String::as_str) {
            Some("As Shot") => r.reset_white_balance(m),
            // Photo settings carry the values Auto resolved to; a preset names the
            // mode alone and gets the WB menu's Auto.
            Some("Auto") if !(self.photo_settings && given) => {
                if let Some(photo) = image {
                    *r = photo.auto_white_balance(r)?;
                }
                return Ok(());
            }
            Some("Auto" | "Custom") | None => {}
            Some(name)
                if crate::model::white_balance::NamedWhiteBalance::from_name(name).is_some() => {}
            Some(other) => anyhow::bail!("Unsupported white balance mode: {other}"),
        }
        settings.assign(
            crs::INCREMENTAL_TEMPERATURE,
            &mut r.incremental_temperature,
            -100.,
            100.,
        )?;
        settings.assign(crs::INCREMENTAL_TINT, &mut r.incremental_tint, -100., 100.)?;
        if given {
            r.update_wb(m);
            r.auto_white_balance = None;
        }
        Ok(())
    }

    /// Whether these settings ask for an Auto white balance measurement on `m`
    /// (as opposed to carrying Lightroom's resolved values in photo settings).
    pub(crate) fn auto_white_balance_pending(&self, m: &Metadata) -> bool {
        let v = &self.settings;
        if v.get("WhiteBalance").map(String::as_str) != Some("Auto") {
            return false;
        }
        if !self.photo_settings {
            return true;
        }
        if m.is_rendered() {
            !["IncrementalTemperature", "IncrementalTint"]
                .iter()
                .any(|key| v.contains_key(*key))
        } else {
            !(matches!(number(v, "Temperature"), Ok(Some(_)))
                && matches!(number(v, "Tint"), Ok(Some(_))))
        }
    }

    /// The note for white balance these settings carry that photo `m` ignores:
    /// Kelvin Temperature and Tint, and the named modes they stand for, apply to RAW
    /// files only, as in Lightroom. [`Preset::apply`] leaves it out without
    /// saying so; [`Preset::apply_lenient`] says so.
    pub fn ignored_white_balance(&self, m: &Metadata) -> Option<String> {
        let v = &self.settings;
        let kelvin = v.contains_key("Temperature")
            || v.contains_key("Tint")
            || v.get("WhiteBalance").is_some_and(|name| {
                crate::model::white_balance::NamedWhiteBalance::from_name(name).is_some()
            });
        (m.is_rendered() && kelvin)
            .then(|| "Temperature in Kelvin applies to RAW files only".to_string())
    }

    fn apply_color_mixer(&self, settings: &mut Settings<'_>, r: &mut Recipe) -> Result<()> {
        let v = settings.values;
        settings.seen.insert("PointColors".into());
        settings.seen.insert("ColorVariance".into());
        if let Some(points) = v.get("PointColors") {
            r.point_colors = crate::model::point_color::parse_list(
                points,
                v.get("ColorVariance").map(String::as_str),
            )?;
        }
        let bands = crs::HSL.iter().zip(&mut r.hsl);
        for ((sliders, band), (gray_slider, gray)) in
            bands.zip(crs::GRAY_MIXER.iter().zip(&mut r.effects.gray_mix))
        {
            for (slider, value) in sliders.iter().zip(band) {
                settings.assign(*slider, value, -1., 1.)?;
            }
            settings.assign(*gray_slider, gray, -1., 1.)?;
        }
        for (sliders, primary) in crs::CALIBRATION.iter().zip(&mut r.effects.calibration) {
            for (slider, value) in sliders.iter().zip(primary) {
                settings.assign(*slider, value, -1., 1.)?;
            }
        }
        settings.assign(crs::SHADOW_TINT, &mut r.effects.shadow_tint, -1., 1.)?;
        Ok(())
    }

    fn apply_curves(&self, settings: &mut Settings<'_>, r: &mut Recipe) -> Result<()> {
        for (slider, value) in crs::PARAMETRIC.iter().zip(&mut r.effects.parametric) {
            settings.assign(*slider, value, -1., 1.)?;
        }
        settings.assign(
            crs::CURVE_REFINE_SATURATION,
            &mut r.curve_saturation,
            0.,
            2.,
        )?;
        for (slider, value) in crs::PARAMETRIC_SPLITS.iter().zip(&mut r.effects.splits) {
            settings.assign(*slider, value, 0.01, 0.99)?;
        }
        let keys = self.point_curve_keys();
        if let Some(c) = keys.iter().find_map(|prefix| self.curves.get(*prefix)) {
            r.curve = c.clone();
        }
        // Camera Raw reads the Red, Green and Blue curves only as the full set, with
        // the master curve, that Lightroom writes; a partial set changes nothing.
        let channel_set = |prefix: &str| {
            self.curves.get(prefix)?;
            let [red, green, blue] =
                ["Red", "Green", "Blue"].map(|name| self.curves.get(&format!("{prefix}{name}")));
            Some([red?, green?, blue?])
        };
        let set = (self.channel_curve_keys().into_iter()).find_map(channel_set);
        if let Some(set) = set {
            r.effects.channels = set.map(Clone::clone);
        }
        Ok(())
    }

    /// The Treatment. A look that carries its own settings decides it, as in Camera
    /// Raw 18.7: on the synthetic chart a color look renders in color over a photo
    /// set to black & white, a black & white look in black & white over a photo set
    /// to color, and a look whose settings leave the flag out in color, whatever
    /// its `SupportsMonochrome` and Amount (#666). Without such a look, or when the
    /// look isn't the profile the settings end up with, the photo's own flag does.
    fn apply_treatment(
        &self,
        settings: &mut Settings<'_>,
        r: &mut Recipe,
        m: &Metadata,
        profiles: &[Arc<CameraProfile>],
    ) -> Result<()> {
        let v = settings.values;
        settings.seen.insert("ConvertToGrayscale".into());
        settings.seen.insert(super::look::GRAYSCALE.into());
        if let Some(b) = boolean(v, "ConvertToGrayscale")? {
            r.effects.monochrome = b;
        }
        let look_applied = || {
            !self.look.is_empty()
                && self
                    .resolve_look(m, profiles)
                    .zip(r.profile.as_ref())
                    .is_some_and(|(look, used)| Arc::ptr_eq(&look, used))
        };
        if let Some(b) = boolean(v, super::look::GRAYSCALE)?
            && look_applied()
        {
            r.effects.monochrome = b;
        }
        Ok(())
    }

    /// Lightroom resolves Auto black & white into the stored `GrayMixer` values,
    /// which then render as Auto off does in Camera Raw, so stored values are kept.
    /// Without them (a preset naming Auto alone), the Auto mix is estimated from the
    /// photo as the B&W panel's Auto does; without the photo the current mix stays,
    /// as Auto white balance leaves white balance.
    fn apply_auto_gray_mix(
        &self,
        settings: &mut Settings<'_>,
        r: &mut Recipe,
        m: &Metadata,
        image: Option<&dyn PhotoMeasures>,
    ) -> Result<()> {
        settings.seen.insert("AutoGrayscaleMix".into());
        if self.leaves_auto_gray_mix(r)?
            && let Some(photo) = image
        {
            r.effects.gray_mix = photo.auto_gray_mix(r, m);
        }
        Ok(())
    }
    /// Whether Auto black & white applies to a black & white result (by Treatment
    /// or a monochrome profile) without the mixer values Lightroom resolves for it.
    fn leaves_auto_gray_mix(&self, r: &Recipe) -> Result<bool> {
        let v = &self.settings;
        let auto = boolean(v, "AutoGrayscaleMix")? == Some(true);
        Ok(auto
            && r.with_profile_adjustments().effects.monochrome
            && !v.keys().any(|k| k.starts_with("GrayMixer")))
    }

    fn apply_grading(&self, settings: &mut Settings<'_>, r: &mut Recipe) -> Result<()> {
        let v = settings.values;
        for (n, region) in [Region::Shadows, Region::Highlights]
            .into_iter()
            .enumerate()
        {
            let [hue, saturation, luminance] = region.grade_mut(r);
            settings.assign(crs::SPLIT_TONING_HUE[n], hue, 0., 1.)?;
            settings.assign(crs::SPLIT_TONING_SATURATION[n], saturation, 0., 1.)?;
            settings.assign(crs::COLOR_GRADE_LUM[n], luminance, -1., 1.)?;
        }
        let [hue, saturation, luminance] = Region::Midtones.grade_mut(r);
        settings.assign(crs::COLOR_GRADE_MIDTONE_HUE, hue, 0., 1.)?;
        settings.assign(crs::COLOR_GRADE_MIDTONE_SAT, saturation, 0., 1.)?;
        settings.assign(crs::COLOR_GRADE_MIDTONE_LUM, luminance, -1., 1.)?;
        settings.assign(crs::SPLIT_TONING_BALANCE, &mut r.effects.balance, -1., 1.)?;
        // Adobe's pre-Color-Grading split toning used full tonal overlap.
        // Only split-tone records without any modern grading keys imply that mode.
        if v.keys().any(|key| key.starts_with("SplitToning"))
            && !v.keys().any(|key| key.starts_with("ColorGrade"))
        {
            r.effects.blending = 1.;
            *Region::Midtones.grade_mut(r) = [0.; 3];
            Region::Shadows.grade_mut(r)[2] = 0.;
            Region::Highlights.grade_mut(r)[2] = 0.;
            *Region::Global.grade_mut(r) = [0.; 3];
        }
        settings.assign(crs::COLOR_GRADE_BLENDING, &mut r.effects.blending, 0., 1.)?;
        let global = crs::COLOR_GRADE_GLOBAL
            .iter()
            .zip(Region::Global.grade_mut(r));
        for (i, (slider, value)) in global.enumerate() {
            settings.assign(*slider, value, if i == 2 { -1. } else { 0. }, 1.)?;
        }
        Ok(())
    }

    fn apply_effects(&self, settings: &mut Settings<'_>, r: &mut Recipe) -> Result<()> {
        let v = settings.values;
        settings.assign(crs::CLARITY, &mut r.effects.clarity, -1., 1.)?;
        settings.assign(crs::TEXTURE, &mut r.effects.texture, -1., 1.)?;
        settings.assign(crs::DEHAZE, &mut r.effects.dehaze, -1., 1.)?;
        settings.assign(crs::GRAIN_AMOUNT, &mut r.effects.grain, 0., 1.)?;
        settings.assign(crs::GRAIN_SIZE, &mut r.effects.grain_size, 0., 1.)?;
        settings.assign(crs::GRAIN_FREQUENCY, &mut r.effects.grain_roughness, 0., 1.)?;
        settings.seen.insert("GrainSeed".into());
        if let Some(seed) = v.get("GrainSeed") {
            r.effects.grain_seed = seed.parse().context("Invalid grain seed")?;
        }
        settings.assign(
            crs::POST_CROP_VIGNETTE_AMOUNT,
            &mut r.effects.vignette,
            -1.,
            1.,
        )?;
        settings.assign(
            crs::POST_CROP_VIGNETTE_MIDPOINT,
            &mut r.effects.vignette_midpoint,
            0.,
            1.,
        )?;
        settings.assign(
            crs::POST_CROP_VIGNETTE_ROUNDNESS,
            &mut r.effects.vignette_roundness,
            -1.,
            1.,
        )?;
        settings.assign(
            crs::POST_CROP_VIGNETTE_FEATHER,
            &mut r.effects.vignette_feather,
            0.,
            1.,
        )?;
        settings.assign(
            crs::POST_CROP_VIGNETTE_HIGHLIGHT_CONTRAST,
            &mut r.effects.vignette_highlights,
            0.,
            1.,
        )?;
        settings.seen.insert("PostCropVignetteStyle".into());
        if let Some(style) = v.get("PostCropVignetteStyle") {
            r.effects.vignette_style = style
                .parse::<u8>()
                .ok()
                .and_then(|code| code.try_into().ok())
                .with_context(|| format!("Unsupported PostCropVignetteStyle {style}"))?;
        }
        settings.assign(crs::VIGNETTE_AMOUNT, &mut r.effects.lens_vignette, -1., 1.)?;
        settings.assign(
            crs::VIGNETTE_MIDPOINT,
            &mut r.effects.lens_vignette_midpoint,
            0.,
            1.,
        )?;
        for i in 0..2 {
            settings.assign(crs::DEFRINGE_AMOUNT[i], &mut r.effects.defringe[i], 0., 1.)?;
            settings.assign(
                crs::DEFRINGE_HUE_LO[i],
                &mut r.effects.defringe_ranges[i][0],
                0.,
                1.,
            )?;
            settings.assign(
                crs::DEFRINGE_HUE_HI[i],
                &mut r.effects.defringe_ranges[i][1],
                0.,
                1.,
            )?;
        }
        settings.assign(
            crs::LUMINANCE_NOISE_REDUCTION_DETAIL,
            &mut r.effects.luma_detail,
            0.,
            1.,
        )?;
        settings.assign(
            crs::LUMINANCE_NOISE_REDUCTION_CONTRAST,
            &mut r.effects.luma_contrast,
            0.,
            1.,
        )?;
        settings.assign(
            crs::COLOR_NOISE_REDUCTION_DETAIL,
            &mut r.effects.chroma_detail,
            0.,
            1.,
        )?;
        settings.assign(
            crs::COLOR_NOISE_REDUCTION_SMOOTHNESS,
            &mut r.effects.chroma_smoothness,
            0.,
            1.,
        )?;
        Ok(())
    }

    /// Lightroom's Auto Settings saved in settings (`AutoTone`). A preset saves the
    /// flag alone, and Lightroom's catalog [`UNMEASURED`] placeholders until it is
    /// measured: the engine's Auto then sets all eight sliders on this photo, over
    /// any tone value saved with it, as Lightroom's Auto does. Settings Lightroom
    /// resolved carry the values Auto chose (with an Exposure), which are kept, so
    /// every route (open, reset, history, hover) renders the same edit. Without the
    /// photo (raw defaults, a catalog record read before the photo opens) the
    /// sliders stay as they were.
    fn apply_auto_tone(
        &self,
        settings: &mut Settings<'_>,
        r: &mut Recipe,
        image: Option<&dyn PhotoMeasures>,
    ) -> Result<()> {
        settings.seen.insert("AutoTone".into());
        if self.auto_tone_pending()?
            && let Some(photo) = image
        {
            *r = photo.auto_tone(r)?;
        }
        Ok(())
    }
    /// Whether these settings ask for an Auto Settings Lightroom has not measured.
    fn auto_tone_pending(&self) -> Result<bool> {
        let v = &self.settings;
        Ok(boolean(v, "AutoTone")? == Some(true)
            && (!v.contains_key("Exposure2012") || unmeasured(v, "Exposure2012")?))
    }
    /// Whether this preset requests an unmeasured Auto Tone pass whose measured
    /// values replace every key in [`Self::is_auto_tone_key`] upon application.
    pub fn is_auto_tone_pending(&self) -> bool {
        self.auto_tone_pending().unwrap_or(false)
    }
    /// Whether `key` is one of the eight tone/color sliders overwritten by
    /// Lightroom's Auto Settings pass.
    pub fn is_auto_tone_key(key: &str) -> bool {
        AUTO_TONE_KEYS.contains(&key)
    }
    /// Whether a pre-2012 photo sidecar asks for an Auto Settings measurement
    /// once legacy tone normalization replaces any dormant `Exposure2012`.
    fn legacy_auto_tone_pending(&self) -> Result<bool> {
        let v = &self.settings;
        Ok(self.photo_settings
            && v.get("ProcessVersion")
                .is_some_and(|pv| super::before_process_2012(pv))
            && boolean(v, "AutoTone")? == Some(true)
            && !v
                .get("Exposure")
                .and_then(|e| e.trim().parse::<f64>().ok())
                .is_some_and(|e| e.is_finite() && e != UNMEASURED as f64))
    }
    /// Whether applying these settings may measure the photo (Auto Settings, Auto
    /// white balance or Auto black & white), so a caller without it decoded yet
    /// knows to decode it first. Settings that can't be read count as measuring.
    pub fn measures_photo(&self) -> bool {
        let v = &self.settings;
        self.auto_tone_pending().unwrap_or(true)
            || self.legacy_auto_tone_pending().unwrap_or(true)
            || (boolean(v, "AutoTone").ok().flatten() == Some(true)
                && !number(v, "Exposure2012")
                    .ok()
                    .flatten()
                    .is_some_and(|e| (-8. ..=8.).contains(&e)))
            || boolean(v, "AutoGrayscaleMix").unwrap_or(Some(true)) == Some(true)
            || v.get("WhiteBalance").is_some_and(|wb| wb == "Auto")
    }

    /// Whether these settings name an Upright mode, which a preset applied
    /// to a photo keeps without the corrections it records, the photo being
    /// analysed for its own. Settings that can't be read count as naming one.
    pub fn names_upright(&self) -> bool {
        number(&self.settings, "PerspectiveUpright")
            .unwrap_or(Some(1.))
            .is_some_and(|mode| mode != 0.)
    }

    /// What state these settings assign to `panel` (`None` when the settings do
    /// not name any of its Lightroom keys). A panel is off when any of its keys
    /// says so, and on when a key says so and none says off.
    pub fn panel_state(
        &self,
        panel: crate::model::panels::Panel,
    ) -> Result<Option<crate::model::panels::PanelState>> {
        use crate::model::panels::PanelState;
        let mut state = None;
        for key in panel.lightroom_keys() {
            match boolean(&self.settings, key)? {
                Some(false) => state = Some(PanelState::Off),
                Some(true) if state.is_none() => state = Some(PanelState::On),
                _ => {}
            }
        }
        Ok(state)
    }

    /// Lightroom's panel switches. A panel is off when any of its keys says so, and
    /// turned back on by a setting that says it is on.
    fn apply_panels(&self, settings: &mut Settings<'_>, r: &mut Recipe) -> Result<()> {
        use crate::model::panels::Panel;
        for panel in Panel::ALL {
            for key in panel.lightroom_keys() {
                settings.seen.insert(key.to_string());
            }
            if let Some(state) = self.panel_state(panel)? {
                r.panels.set(panel, state);
            }
        }
        Ok(())
    }

    /// Straighten, lens corrections, Transform and crop.
    #[allow(clippy::too_many_lines)]
    fn apply_geometry(
        &self,
        settings: &mut Settings<'_>,
        r: &mut Recipe,
        m: &Metadata,
        lensfun: &Handle,
    ) -> Result<()> {
        let v = settings.values;
        // An angle the settings give is theirs, not Auto's, even Auto's own number.
        if v.contains_key("CropAngle") {
            r.straighten_auto = None;
        }
        settings.seen.insert("LensProfileEnable".into());
        // Which Adobe profile the edit uses. Whether Lightroom took it from the RAW
        // instead does not change which profile is named.
        for key in [
            "LensProfileSetup",
            "LensProfileName",
            "LensProfileFilename",
            "LensProfileDigest",
            "LensProfileIsEmbedded",
        ] {
            settings.seen.insert(key.into());
        }
        let embedded = boolean(v, "LensProfileIsEmbedded")?.unwrap_or(false);
        let text = |key: &str| v.get(key).map(|s| s.trim().to_string()).unwrap_or_default();
        let (name, filename) = (text("LensProfileName"), text("LensProfileFilename"));
        let id = (!name.is_empty() || !filename.is_empty()).then(|| {
            crate::lens::choice::LensProfileId {
                name,
                filename,
                digest: text("LensProfileDigest"),
                embedded,
            }
        });
        let id = id.map(crate::lens::choice::LensProfileRef::Adobe);
        if let Some(setup) = v.get("LensProfileSetup") {
            // A Setup names its profile, or none (a preset's "Default").
            r.lens_profile_choice = crate::lens::choice::LensProfileChoice {
                setup: crate::lens::choice::LensProfileSetup::from_xmp(setup.trim()),
                id,
            };
        } else if id.is_some() {
            r.lens_profile_choice.id = id;
        }
        // A Lensfun lens RAWmakase wrote, over the Setup it writes for Lightroom
        // ("Auto"): resolved against the installed database now, which is the edit;
        // without it, or without the lens, it stays named, unresolved.
        for key in super::LENSFUN_KEYS {
            settings.seen.insert(key.into());
        }
        if let Some(choice) = lensfun_choice(v)? {
            let choice = lensfun
                .get()
                .and_then(|installed| choice.resolved(&installed.db, m))
                .unwrap_or(choice);
            r.lens_profile_choice.choose_lensfun(choice);
        }
        settings.assign(
            crs::LENS_PROFILE_DISTORTION_SCALE,
            &mut r.lens_distortion,
            0.,
            2.,
        )?;
        settings.assign(
            crs::LENS_PROFILE_VIGNETTING_SCALE,
            &mut r.lens_vignetting,
            0.,
            2.,
        )?;
        if let Some(enable) = number(v, "LensProfileEnable")? {
            let state = if enable != 0. {
                crate::model::recipe::ProfileCorrections::On
            } else {
                crate::model::recipe::ProfileCorrections::Off
            };
            r.set_profile_corrections(m, state);
        }
        settings.seen.insert(super::FILE_LENS_CORRECTION_KEY.into());
        if let Some(on) = boolean(v, super::FILE_LENS_CORRECTION_KEY)? {
            r.lens_file_correction = on;
        }
        settings.assign(
            crs::LENS_MANUAL_DISTORTION_AMOUNT,
            &mut r.lens_manual_distortion,
            -1.,
            1.,
        )?;
        settings.seen.insert("AutoLateralCA".into());
        if let Some(ca) = number(v, "AutoLateralCA")? {
            r.lens_ca = ca != 0.;
        }
        let t = &mut r.transform;
        settings.assign(crs::PERSPECTIVE_VERTICAL, &mut t.vertical, -1., 1.)?;
        settings.assign(crs::PERSPECTIVE_HORIZONTAL, &mut t.horizontal, -1., 1.)?;
        settings.assign(crs::PERSPECTIVE_ROTATE, &mut t.rotate, -10., 10.)?;
        settings.assign(crs::PERSPECTIVE_ASPECT, &mut t.aspect, -1., 1.)?;
        settings.assign(crs::PERSPECTIVE_SCALE, &mut t.scale, 0.5, 1.5)?;
        settings.assign(crs::PERSPECTIVE_X, &mut t.offset_x, -1., 1.)?;
        settings.assign(crs::PERSPECTIVE_Y, &mut t.offset_y, -1., 1.)?;
        // HasCrop False without all four corners is the whole frame, even for a photo the
        // camera cropped to another aspect ratio, which Camera Raw records as a crop.
        // Camera Raw crops to the four corners the settings give whatever HasCrop says
        // (docs/transform.md). Without HasCrop or crop values the photo keeps its
        // starting crop.
        let all_corners = crs::CROP.iter().all(|edge| v.contains_key(edge.key));
        if boolean(v, "HasCrop")? == Some(false) && !all_corners {
            // Without a crop Camera Raw leaves the photo unturned too.
            let mut angle = 0.;
            settings.assign(crs::CROP_ANGLE, &mut angle, -45., 45.)?;
            r.crop = [0., 0., 1., 1.];
            r.straighten = 0.;
            for name in ["Left", "Top", "Right", "Bottom"] {
                settings.seen.insert(format!("Crop{name}"));
            }
        } else {
            // Lightroom records the crop on the frame before the camera orientation, as
            // the camera records its aspect-ratio crop; RAWmakase's is of the photo as
            // shown. Rotate and Flip stay out of XMP (docs/transform.md). Presets from
            // RAWmakase before #483 (marked 1) hold the crop as shown, and keep meaning it.
            let marker = v.get("RAWmakasePreset").map(String::as_str);
            let mut frame = crate::model::image_frame::ImageFrame::for_lightroom(m);
            if marker == Some("1") {
                frame.turns = 0;
                frame.mirrored = false;
            }
            // Presets from RAWmakase before #1059 (marked 1 or 2) hold its own crop of the
            // straightened photo and its own Straighten, and keep meaning them. Everything
            // else holds Lightroom's turned crop (`crop.rs`).
            let own = matches!(marker, Some("1" | "2"));
            let [w, h] = frame.size();
            let size = if frame.turns % 2 == 1 { [h, w] } else { [w, h] };
            let unrotated = frame.rect_to_unrotated(r.crop);
            let start = if own {
                (unrotated, r.straighten)
            } else {
                super::crop::to_lightroom(unrotated, frame.handed(r.straighten), size)
            };
            let (mut corners, mut angle) = start;
            for (edge, out) in crs::CROP.into_iter().zip(&mut corners) {
                settings.assign(edge, out, 0., 1.)?;
            }
            settings.assign(crs::CROP_ANGLE, &mut angle, -45., 45.)?;
            // Camera Raw leaves a photo whose settings give an angle without all four
            // corners unturned and uncropped, so an uncropped photo stays so.
            if !own && !all_corners && start == (super::crop::WHOLE, 0.) {
                angle = 0.;
            }
            if (corners, angle) != start {
                let (crop, straighten) = if own {
                    // Turning sorts the edges, so a reversed crop is refused before it is.
                    let ordered = corners[0] < corners[2] && corners[1] < corners[3];
                    ordered.then_some((corners, angle))
                } else {
                    // The whole frame where it makes no rectangle at its angle (a landscape
                    // frame at +45) renders unturned and uncropped in Camera Raw 19. Other
                    // such crops were not measured and are still refused.
                    let whole = corners == super::crop::WHOLE;
                    super::crop::from_lightroom(corners, angle, size)
                        .or(whole.then_some((super::crop::WHOLE, 0.)))
                }
                .context("Invalid crop")?;
                r.crop = frame.rect_from_unrotated(crop);
                if !own {
                    r.crop = super::crop::at_least_minimum(r.crop);
                }
                r.straighten = if own {
                    straighten
                } else {
                    frame.handed(straighten)
                };
            }
        }
        // Lightroom's Constrain Crop, not to be confused with `CropConstrainToUnitSquare`.
        settings.seen.insert("CropConstrainToWarp".into());
        if let Some(constrain) = number(v, "CropConstrainToWarp")? {
            r.constrain_crop = constrain != 0.;
        }
        Ok(())
    }

    /// Lightroom's Upright mode and the corrections it stored for every mode.
    fn apply_upright(&self, settings: &mut Settings<'_>, r: &mut Recipe) -> Result<()> {
        use crate::model::transform::UprightMode;
        let v = settings.values;
        settings.seen.insert("PerspectiveUpright".into());
        let mut lightroom = BTreeMap::new();
        let mut corrections = Vec::new();
        let mut guides = Vec::new();
        for (key, value) in v.range("Upright".to_string()..) {
            let Some(name) = key.strip_prefix("Upright") else {
                break;
            };
            settings.seen.insert(key.clone());
            if name == "TransformCount" || name == "FourSegmentsCount" {
                continue;
            }
            // Guided's guides: "x1,y1,x2,y2" in 0–1 of the frame as recorded.
            if let Some(i) = name.strip_prefix("FourSegments_") {
                let i: usize = i
                    .parse()
                    .ok()
                    .filter(|&i| i < crate::model::transform::MAX_GUIDES)
                    .with_context(|| format!("Unsupported {key}"))?;
                let guide = crate::model::transform::parse_guide(value)
                    .with_context(|| format!("Invalid {key}"))?;
                if guides.len() <= i {
                    guides.resize(i + 1, None);
                }
                guides[i] = Some(guide);
                continue;
            }
            let Some(i) = name.strip_prefix("Transform_") else {
                lightroom.insert(key.clone(), value.clone());
                continue;
            };
            let i: usize = i
                .parse()
                .ok()
                .filter(|&i| i < UprightMode::ALL.len())
                .with_context(|| format!("Unsupported {key}"))?;
            let m: Vec<f32> = value
                .split(',')
                .map(|x| x.trim().parse::<f32>())
                .collect::<Result<_, _>>()
                .with_context(|| format!("Invalid {key}"))?;
            let m: [f32; 9] = m
                .try_into()
                .ok()
                .filter(|m: &[f32; 9]| m.iter().all(|x| x.is_finite()))
                .with_context(|| format!("Invalid {key}"))?;
            if corrections.len() <= i {
                corrections.resize(i + 1, None);
            }
            corrections[i] = Some(m);
        }
        // Lightroom stores every mode; keep only the unbroken run from Off, so a mode
        // without its own correction is never stood in for by an identity.
        let corrections: Vec<[f32; 9]> = corrections.into_iter().map_while(|m| m).collect();
        let guides: Vec<_> = guides.into_iter().flatten().collect();
        let Some(code) = number(v, "PerspectiveUpright")? else {
            ensure!(
                corrections.is_empty(),
                "Upright corrections without PerspectiveUpright"
            );
            return Ok(());
        };
        let mode = UprightMode::from_code(code as usize)
            .filter(|_| code.fract() == 0.)
            .with_context(|| format!("Unsupported PerspectiveUpright {code}"))?;
        // A preset names only the mode; the app analyses each photo it is applied to.
        // A photo's own settings always carry Lightroom's corrections.
        let stored = mode == UprightMode::Off || mode.code() < corrections.len();
        ensure!(
            stored || !self.photo_settings,
            "PerspectiveUpright without Lightroom's stored correction is not supported yet"
        );
        // Guided can't be analysed without its guides.
        ensure!(
            stored || mode != UprightMode::Guided,
            "Guided Upright without Lightroom's stored correction is not supported yet"
        );
        r.upright = crate::model::transform::Upright {
            mode,
            corrections,
            guides,
            lightroom,
        };
        Ok(())
    }

    /// Lightroom's spot removal, red eye corrections and masks, replacing the recipe's when the settings
    /// have them; returns what could not be converted.
    fn apply_local(&self, r: &mut Recipe, m: &Metadata) -> Vec<String> {
        if self.local.is_empty() {
            return Vec::new();
        }
        let edits = super::local::convert(
            &self.local,
            crate::model::image_frame::ImageFrame::for_lightroom(m),
        );
        if let Some(retouch) = edits.retouch {
            r.retouch = retouch;
        }
        if let Some(red_eye) = edits.red_eye {
            r.red_eye = red_eye.into();
        }
        if let Some(masks) = edits.masks {
            r.masks = masks;
        }
        edits.skipped
    }
    /// High Dynamic Range's mode, limit and SDR rendition. Camera Raw 18.7 replaces a
    /// limit outside its range with its default and an SDR slider outside -100..+100
    /// with 0, rather than refusing them: they are read the same way. Values kept while
    /// HDR is off are read too, so switching HDR on restores them.
    fn apply_hdr(&self, settings: &mut Settings<'_>, r: &mut Recipe) -> Result<()> {
        use crate::model::hdr::{DEFAULT_LIMIT, LIMIT_RANGE};
        let v = settings.values;
        let mode = "HDREditMode";
        settings.seen.insert(mode.into());
        if let Some(on) = number(v, mode)? {
            ensure!(on == 0. || on == 1., "Invalid {mode}");
            r.hdr.enabled = on == 1.;
        }
        settings.seen.insert(crs::HDR_MAX_VALUE.key.into());
        if let Some(limit) = number(v, crs::HDR_MAX_VALUE.key)? {
            r.hdr.limit = if LIMIT_RANGE.contains(&limit) {
                limit
            } else {
                DEFAULT_LIMIT
            };
        }
        for (slider, out) in crs::SDR_RENDITION.iter().zip(r.hdr.sdr.values_mut()) {
            settings.seen.insert(slider.key.into());
            if let Some(value) = number(v, slider.key)? {
                let value = value * slider.scale();
                *out = if (-1. ..=1.).contains(&value) {
                    value
                } else {
                    0.
                };
            }
        }
        Ok(())
    }
    fn validate_remaining(
        &self,
        settings: &mut Settings<'_>,
        m: &Metadata,
        applied: &Recipe,
    ) -> Result<()> {
        let v = settings.values;
        // No-op geometry/default flags are safe; active unsupported operations are explicit blockers.
        for (key, default) in [
            ("IncrementalTemperature", "0"),
            ("IncrementalTint", "0"),
            // Camera Raw 18.6 effects without rendering support yet.
            ("Glow", "0"),
            ("ReshapeAmount", "0"),
            // Legacy Camera Raw / LRTimelapse settings that are no-ops at 0 (the lens
            // profile's scale also while profile corrections are off, below).
            ("ChromaticAberrationB", "0"),
            ("ChromaticAberrationR", "0"),
            ("Defringe", "0"),
            ("LensProfileChromaticAberrationScale", "0"),
            ("ToneMapStrength", "0"),
        ] {
            // A rendered file's relative white balance is applied with white balance.
            if m.is_rendered() && key.starts_with("Incremental") {
                continue;
            }
            settings.seen.insert(key.into());
            // The scale of a lens profile's chromatic aberration correction scales
            // nothing while profile corrections are off. LRTimelapse writes its
            // default, 100, beside LensProfileEnable 0 into every sidecar. Off
            // must have applied: settings whose geometry failed leniently leave
            // the photo's corrections as they were.
            if key == "LensProfileChromaticAberrationScale"
                && !applied.lens_profile
                && v.get("LensProfileEnable")
                    .and_then(|on| on.trim().parse::<f32>().ok())
                    == Some(0.)
            {
                continue;
            }
            if let Some(value) = v.get(key) {
                ensure!(
                    value.parse::<f32>().ok() == default.parse::<f32>().ok(),
                    "Active {key} requires rendering support not yet available"
                );
            }
        }
        // Lightroom 15 records whether the crop is kept inside the image; it only
        // constrains the crop tool and does not change rendering.
        settings.seen.insert("CropConstrainToUnitSquare".into());
        // Lightroom 15 writes these into every record. Glow's own controls do nothing
        // while Glow is 0 (an active Glow is refused above), and Distraction Removal's
        // switch changes nothing without removals, which are reported on their own.
        let at_rest = |key: &str| v.get(key).is_none_or(|value| value.parse() == Ok(0f32));
        let mut neutral = vec!["EnableDistractionRemoval"];
        if at_rest("Glow") {
            neutral.extend(["GlowRange", "GlowSpread", "GlowStyle", "GlowWarmth"]);
        }
        // Upgraded PV2012+ sidecars can retain inert PV2003/2010 tone keys beside
        // the active 2012 sliders; Camera Raw ignores them under ProcessVersion >= 6.7.
        if v.get("ProcessVersion")
            .is_some_and(|pv| super::is_process_2012_or_later(pv))
        {
            neutral.extend(super::LEGACY_TONE_KEYS);
        }
        settings.seen.extend(neutral.into_iter().map(String::from));
        // Tables a look or a filter names, which Lightroom writes beside the settings
        // as `Table_<md5>` (a user look's table, #666). The look renders from the
        // profile library and the filter list reads its own, so they are data here.
        settings
            .seen
            .extend(v.keys().filter(|k| k.starts_with("Table_")).cloned());
        let unknown: Vec<_> = v
            .keys()
            .filter(|k| !settings.seen.contains(*k))
            .cloned()
            .collect();
        ensure!(
            unknown.is_empty(),
            "Unsupported preset settings: {}",
            unknown.join(", ")
        );
        Ok(())
    }
}

/// The Lensfun lens RAWmakase's own settings name (`LENSFUN_KEYS`), unresolved.
fn lensfun_choice(
    v: &BTreeMap<String, String>,
) -> Result<Option<crate::lens::lensfun::LensfunChoice>> {
    let text = |key: &str| v.get(key).map(|s| s.trim().to_string()).unwrap_or_default();
    let model = text("rawmakase:LensfunModel");
    if model.is_empty() {
        return Ok(None);
    }
    let number = |key: &str| -> Result<f32> {
        let n: f32 = text(key)
            .parse()
            .with_context(|| format!("Invalid {key}"))?;
        ensure!(n.is_finite() && n > 0., "Invalid {key}");
        Ok(n)
    };
    let lens = crate::lens::lensfun::LensfunLens {
        maker: text("rawmakase:LensfunMaker"),
        model,
        mounts: text("rawmakase:LensfunMounts")
            .split(';')
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty())
            .collect(),
        crop: number("rawmakase:LensfunCrop")?,
        aspect: number("rawmakase:LensfunAspect")?.max(1.),
    };
    let database = text("rawmakase:LensfunDatabase").parse().unwrap_or(0);
    Ok(Some(crate::lens::lensfun::LensfunChoice::unresolved(
        lens,
        text("rawmakase:LensfunName"),
        database,
    )))
}
