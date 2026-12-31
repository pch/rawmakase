//! Raw defaults, as in Lightroom Classic's Preferences > Presets > Raw Defaults: the
//! settings a photo without an edit starts from, and what Reset returns to. A
//! master choice applies to every camera unless a camera has its own.
//!
//! Only photos without a RAWmakase or Lightroom edit follow these. Lightroom edits
//! are stored relative to Adobe's defaults, so they always convert from Adobe
//! Default, and a saved edit stays as it is until Reset.
use crate::model::panels::{Panel, PanelState};
use crate::model::recipe::{
    ProfileCorrections, ProfilePreference, Recipe, camera_matching_names, camera_matching_profile,
    is_monochrome,
};
use crate::{camera_data::Metadata, camera_profiles::CameraProfile, xmp::Preset};
use serde::{Deserialize, Deserializer, Serialize};
use std::sync::Arc;

/// The raw defaults as chosen in Preferences and kept in the session.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RawDefaults {
    #[serde(deserialize_with = "lenient")]
    pub master: DefaultChoice,
    /// "Override global setting for specific camera". Off keeps the cameras' own
    /// choices without using them, as Lightroom does.
    pub camera_overrides: bool,
    #[serde(deserialize_with = "lenient_list")]
    pub cameras: Vec<CameraDefault>,
    /// Per-(camera, in-camera picture style) overrides, applied independently of
    /// `camera_overrides`.
    #[serde(default, deserialize_with = "lenient_list")]
    pub styles: Vec<StyleDefault>,
    /// Enables profile lens corrections (an imported Adobe lens profile, or the
    /// camera's optional stored lens data such as Sony built-in, Nikon Z mode-1,
    /// or Canon R5 II / R6 III) by default on unedited RAWs and Reset, layered
    /// after the resolved raw default without replacing its color profile.
    #[serde(
        default,
        skip_serializing_if = "is_false",
        deserialize_with = "lenient"
    )]
    pub lens_profile_corrections: bool,
    /// Enables automatic lateral chromatic-aberration removal (`AutoLateralCA`)
    /// by default on unedited RAWs and Reset, layered after the resolved raw
    /// default without replacing its color profile.
    #[serde(
        default,
        skip_serializing_if = "is_false",
        deserialize_with = "lenient"
    )]
    pub remove_chromatic_aberration: bool,
    /// Apply the camera's viewfinder Aspect Marker (for example Sony's
    /// `0x2049`) as the starting crop on unedited RAW photos. Off by default to
    /// match Lightroom and Camera Raw.
    #[serde(
        default,
        skip_serializing_if = "is_false",
        deserialize_with = "lenient"
    )]
    pub apply_aspect_marker: bool,
}
fn is_false(v: &bool) -> bool {
    !*v
}
/// Omits `styles` when empty and the opt-in defaults when off so
/// `format!("{defaults:?}")` — which keys the Library's unedited preview cache
/// — stays byte-for-byte identical on upgrade until a rule or opt-in default
/// is enabled.
impl std::fmt::Debug for RawDefaults {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct("RawDefaults");
        s.field("master", &self.master)
            .field("camera_overrides", &self.camera_overrides)
            .field("cameras", &self.cameras);
        if !self.styles.is_empty() {
            s.field("styles", &self.styles);
        }
        if self.lens_profile_corrections {
            s.field("lens_profile_corrections", &true);
        }
        if self.remove_chromatic_aberration {
            s.field("remove_chromatic_aberration", &true);
        }
        if self.apply_aspect_marker {
            s.field("apply_aspect_marker", &true);
        }
        s.finish()
    }
}
/// What a photo starts from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DefaultChoice {
    /// Lightroom's Adobe Default: Adobe Color, else Adobe Standard, else the
    /// DNG's own profile, else RAWmakase Color.
    #[default]
    Adobe,
    /// The same settings with RAWmakase Color wherever it fits the camera.
    Rawmakase,
    /// Lightroom's Camera Settings: the same settings with the imported
    /// camera-matching profile for the camera's standard look (Camera Standard,
    /// say), else Adobe Default.
    CameraSettings,
    /// A specific compatible camera or look profile applied at 100%.
    Profile {
        /// The profile's name (`CameraProfile::name`).
        name: String,
        /// The look's UUID for enhanced profiles, so a renamed look still resolves.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uuid: Option<String>,
    },
    /// A Develop preset applied over Adobe Default.
    Preset {
        /// `Preset::id`: `"builtin:<UUID>"` or the installed file's path.
        id: String,
        /// Shown while the preset cannot be found.
        name: String,
    },
}
impl DefaultChoice {
    pub fn label(&self) -> String {
        match self {
            DefaultChoice::Adobe => "Adobe Default".into(),
            DefaultChoice::Rawmakase => "RAWmakase Default".into(),
            DefaultChoice::CameraSettings => "Camera Settings".into(),
            DefaultChoice::Profile { name, .. } => name.clone(),
            DefaultChoice::Preset { name, .. } => crate::presets::display_name(name),
        }
    }
    /// Choosing `profile` as a raw default. `None` for per-photo fitted looks
    /// (`Camera Look (fitted)`), which cannot be a camera or picture-style default.
    pub fn profile(profile: &CameraProfile) -> Option<Self> {
        if crate::camera_profiles::fitted::is_fitted(profile) {
            return None;
        }
        let uuid = profile
            .enhanced
            .as_ref()
            .map(|e| e.uuid.clone())
            .filter(|u| !u.is_empty());
        Some(DefaultChoice::Profile {
            name: profile.name.clone(),
            uuid,
        })
    }
    /// Whether this choice gives photo `m` exactly `profile` out of `profiles`, its
    /// camera's: not when that one is gone, or when another found first by the same
    /// name would be used instead.
    pub fn gives(
        &self,
        profile: &CameraProfile,
        m: &Metadata,
        profiles: &[Arc<CameraProfile>],
    ) -> bool {
        matches!(self, DefaultChoice::Profile { name, uuid }
            if resolve_default_profile(name, uuid.as_deref(), m, profiles)
                .is_some_and(|found| *found == *profile))
    }
    pub fn preset(preset: &Preset) -> Self {
        DefaultChoice::Preset {
            id: preset.id.clone(),
            name: preset.name.clone(),
        }
    }
}
/// A camera's own choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CameraDefault {
    /// As Lightroom names the camera (see [`camera_name`]).
    pub camera: String,
    pub choice: DefaultChoice,
}
/// A `(camera, in-camera picture style)` choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleDefault {
    /// As Lightroom names the camera (see [`camera_name`]).
    pub camera: String,
    /// In-camera picture style key (`Metadata::camera_look`), matched
    /// case-insensitively after trimming.
    pub style: String,
    pub choice: DefaultChoice,
}
impl RawDefaults {
    /// The matched picture-style rule for `m`, if any (independent of
    /// `camera_overrides`).
    pub fn style_for(&self, m: &Metadata) -> Option<&StyleDefault> {
        let look = m
            .camera_look
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        self.styles
            .iter()
            .find(|s| same_camera(&s.camera, m) && same_style(&s.style, look))
    }
    /// The camera override (when `camera_overrides` is on) else the master,
    /// ignoring picture-style rules.
    pub fn non_style_choice_for(&self, m: &Metadata) -> &DefaultChoice {
        self.camera_overrides
            .then(|| self.cameras.iter().find(|c| same_camera(&c.camera, m)))
            .flatten()
            .map_or(&self.master, |c| &c.choice)
    }
    /// The matched picture-style rule, else the camera's own choice (when
    /// overrides are on), else the master.
    pub fn choice_for(&self, m: &Metadata) -> &DefaultChoice {
        self.style_for(m)
            .map_or_else(|| self.non_style_choice_for(m), |s| &s.choice)
    }
    /// These defaults with `choice` as the default of `m`'s camera, for a one-click
    /// "use for this camera". `None` where that would do more or less than it says:
    /// the camera has a choice of its own, or starts from a preset whose other
    /// settings would be lost; overrides are off while other cameras have choices,
    /// which turning them on would bring back; or a picture-style rule decides for
    /// `m`, or it starts from `choice` already.
    pub fn with_camera_default(&self, m: &Metadata, choice: DefaultChoice) -> Option<Self> {
        let current = self.choice_for(m);
        if *current == choice
            || matches!(current, DefaultChoice::Preset { .. })
            || self.style_for(m).is_some()
            || self.cameras.iter().any(|c| same_camera(&c.camera, m))
            || !(self.camera_overrides || self.cameras.is_empty())
        {
            return None;
        }
        let mut changed = self.clone();
        changed.camera_overrides = true;
        changed.set_camera(&camera_name(m), choice);
        Some(changed)
    }
    /// Sets `camera`'s own choice, replacing any it had under this name or
    /// another for the same camera ("ILCE-7CR" and "Sony ILCE-7CR").
    pub fn set_camera(&mut self, camera: &str, choice: DefaultChoice) {
        match self.camera(camera) {
            Some(c) => {
                c.camera = camera.into();
                c.choice = choice;
            }
            None => {
                self.cameras.push(CameraDefault {
                    camera: camera.into(),
                    choice,
                });
                self.cameras.sort_by(|a, b| a.camera.cmp(&b.camera));
            }
        }
    }
    fn camera(&mut self, camera: &str) -> Option<&mut CameraDefault> {
        self.cameras
            .iter_mut()
            .find(|c| same_name(&c.camera, camera))
    }
    /// `camera`'s own choice, under this name or another for the same camera.
    pub fn camera_choice(&self, camera: &str) -> Option<&DefaultChoice> {
        self.cameras
            .iter()
            .find(|c| same_name(&c.camera, camera))
            .map(|c| &c.choice)
    }
    /// Sets the default for `(camera, style)`, replacing any rule matching the
    /// same camera (`same_name`) and style (trimmed, ASCII case-insensitive).
    /// Ignores an empty camera or style.
    pub fn set_style(&mut self, camera: &str, style: &str, choice: DefaultChoice) {
        let (camera, style) = (camera.trim(), style.trim());
        if camera.is_empty() || style.is_empty() {
            return;
        }
        match self
            .styles
            .iter_mut()
            .find(|s| same_name(&s.camera, camera) && same_style(&s.style, style))
        {
            Some(s) => {
                s.camera = camera.into();
                s.style = style.into();
                s.choice = choice;
            }
            None => {
                self.styles.push(StyleDefault {
                    camera: camera.into(),
                    style: style.into(),
                    choice,
                });
                self.styles
                    .sort_by(|a, b| a.camera.cmp(&b.camera).then(a.style.cmp(&b.style)));
            }
        }
    }
    /// Removes the rule for `(camera, style)`, matching by `same_name` and
    /// trimmed case-insensitive style.
    pub fn remove_style(&mut self, camera: &str, style: &str) {
        self.styles
            .retain(|s| !(same_name(&s.camera, camera) && same_style(&s.style, style)));
    }
    /// The rule's choice for `(camera, style)`, if any.
    pub fn style_choice(&self, camera: &str, style: &str) -> Option<&DefaultChoice> {
        self.styles
            .iter()
            .find(|s| same_name(&s.camera, camera) && same_style(&s.style, style))
            .map(|s| &s.choice)
    }
    /// Follows a preset that moved to `id` (renamed), wherever it is chosen.
    pub fn rename_preset(&mut self, old: &str, id: &str, name: &str) {
        let choices = std::iter::once(&mut self.master)
            .chain(self.cameras.iter_mut().map(|c| &mut c.choice))
            .chain(self.styles.iter_mut().map(|s| &mut s.choice));
        for choice in choices {
            if matches!(choice, DefaultChoice::Preset { id: was, .. } if was == old) {
                *choice = DefaultChoice::Preset {
                    id: id.into(),
                    name: name.into(),
                };
            }
        }
    }
    fn choices(&self) -> impl Iterator<Item = &DefaultChoice> {
        std::iter::once(&self.master)
            .chain(self.cameras.iter().map(|c| &c.choice))
            .chain(self.styles.iter().map(|s| &s.choice))
    }
}

/// Whether two picture-style keys match (trimmed, ASCII case-insensitive).
pub fn same_style(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    !a.is_empty() && a.eq_ignore_ascii_case(b)
}

/// A camera as Lightroom names it: the model, after the make unless the model
/// already names it ("Canon EOS R5", "Fujifilm X100F").
pub fn camera_name(m: &Metadata) -> String {
    let (make, model) = (m.make.trim(), m.model.trim());
    let brand = make.split(' ').next().unwrap_or_default();
    if model.is_empty() {
        make.into()
    } else if make.is_empty() || model.to_lowercase().starts_with(&brand.to_lowercase()) {
        model.into()
    } else {
        format!("{make} {model}")
    }
}
/// Camera makers as they lead a camera's name, lower case. Only these are taken
/// off a name, so "EOS M10" (Canon) stays apart from "M10" (Leica).
const MAKES: &[&str] = &[
    "apple",
    "canon",
    "dji",
    "fujifilm",
    "google",
    "gopro",
    "hasselblad",
    "huawei",
    "kodak",
    "konica minolta",
    "leaf",
    "leica",
    "mamiya",
    "minolta",
    "nikon",
    "olympus",
    "om digital solutions",
    "panasonic",
    "pentax",
    "phase one",
    "ricoh",
    "samsung",
    "sigma",
    "sony",
    "xiaomi",
];
/// Whether two camera names are the same camera: equal, or one the other after
/// its maker ("ILCE-7CR", "Sony ILCE-7CR").
pub fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim().to_lowercase(), b.trim().to_lowercase());
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    !short.is_empty()
        && (short == long
            || long
                .strip_suffix(short.as_str())
                .and_then(|make| make.strip_suffix(' '))
                .is_some_and(|make| MAKES.contains(&make.trim())))
}
/// Whether `name`, from this catalog or Lightroom's, is the photo's camera. Lightroom
/// names some cameras by model alone ("ILCE-7CR"), others with the make. The
/// file's own model is the camera too: a body sold under several names is named
/// for the body ("EOS 850D") while its files and Lightroom give the regional name
/// ("Canon EOS Rebel T8i").
pub fn same_camera(name: &str, m: &Metadata) -> bool {
    let name = name.trim();
    !name.is_empty()
        && ([
            camera_name(m),
            m.model.trim().to_string(),
            format!("{} {}", m.make.trim(), m.model.trim()),
        ]
        .iter()
        .any(|c| c.eq_ignore_ascii_case(name))
            || same_name(name, &m.exif_model))
}

/// The raw defaults ready to apply: the choices, with the presets they name read.
/// Cheap to share between threads behind an `Arc`. Equal when the choices and the
/// presets as read are: a preset file can change under the same id. (The
/// Lensfun database is the context's, the same for every defaults it makes.)
#[derive(Clone)]
pub struct DevelopDefaults {
    settings: RawDefaults,
    presets: Vec<Preset>,
    /// The Lensfun database a default preset's Lensfun lens resolves against;
    /// none unless given ([`Self::with_lensfun`]).
    lensfun: crate::lens::lensfun::installed::Handle,
}
/// A photo's starting settings, which choice they came from, and why they are
/// Adobe Default instead of the preset asked for, if they are.
#[derive(Clone, Debug)]
pub struct Resolved {
    pub recipe: Recipe,
    pub name: String,
    pub note: Option<String>,
}
impl Default for DevelopDefaults {
    fn default() -> Self {
        Self::with_presets(RawDefaults::default(), |_| None)
    }
}
/// The settings and the presets, without the Lensfun database: the Library
/// identifies a preview of a photo on its defaults by this text, which is
/// what it was before the defaults carried a database.
impl std::fmt::Debug for DevelopDefaults {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DevelopDefaults")
            .field("settings", &self.settings)
            .field("presets", &self.presets)
            .finish()
    }
}
impl PartialEq for DevelopDefaults {
    fn eq(&self, other: &Self) -> bool {
        (&self.settings, &self.presets) == (&other.settings, &other.presets)
    }
}
impl DevelopDefaults {
    /// Reads the presets `settings` names from the preset library.
    pub fn load(settings: RawDefaults) -> Self {
        Self::with_presets(settings, crate::presets::find_preset)
    }
    /// As [`load`](Self::load), finding presets with `find`.
    pub fn with_presets(settings: RawDefaults, find: impl Fn(&str) -> Option<Preset>) -> Self {
        let mut presets: Vec<Preset> = Vec::new();
        for choice in settings.choices() {
            if let DefaultChoice::Preset { id, .. } = choice
                && !presets.iter().any(|p| p.id == *id)
                && let Some(p) = find(id)
            {
                presets.push(p);
            }
        }
        Self {
            settings,
            presets,
            lensfun: crate::lens::lensfun::installed::Handle::none(),
        }
    }
    /// These defaults, resolving a default preset's Lensfun lens against
    /// `lensfun`, the database installed now.
    pub fn with_lensfun(mut self, lensfun: crate::lens::lensfun::installed::Handle) -> Self {
        self.lensfun = lensfun;
        self
    }
    pub fn settings(&self) -> &RawDefaults {
        &self.settings
    }
    /// The presets these defaults name, as read when they were loaded.
    pub fn presets(&self) -> &[Preset] {
        &self.presets
    }
    /// What a photo from this camera starts from. Never fails: a matched
    /// picture-style rule that is missing or does not apply falls back to the
    /// photo's non-style default (camera override if on, else master, else
    /// Adobe Default) with a note explaining why; if the fallback also fails,
    /// both reasons are combined in `Resolved.note` and Adobe Default is used.
    /// Raw Defaults are for raw files: a JPEG, PNG or TIFF starts from
    /// [`Recipe::for_new_rendered`] whatever they say.
    pub fn resolve(&self, m: &Metadata, profiles: &[Arc<CameraProfile>]) -> Resolved {
        if m.is_rendered() {
            return Resolved {
                recipe: Recipe::for_new_rendered(m),
                name: DefaultChoice::Adobe.label(),
                note: None,
            };
        }
        let adobe = || Recipe::with_profiles(m, profiles);
        let mut resolved = if let Some(style) = self.settings.style_for(m) {
            match self.resolve_choice(&style.choice, m, profiles) {
                Ok(resolved) => resolved,
                Err(style_reason) => {
                    let base_choice = self.settings.non_style_choice_for(m);
                    match self.resolve_choice(base_choice, m, profiles) {
                        Ok(mut fallback) => {
                            fallback.note = Some(format!(
                                "Picture style ‘{}’: {style_reason}; using {}",
                                style.style.trim(),
                                fallback.name
                            ));
                            fallback
                        }
                        Err(base_reason) => Resolved {
                            recipe: adobe(),
                            name: DefaultChoice::Adobe.label(),
                            note: Some(format!(
                                "Picture style ‘{}’: {style_reason}; {base_reason}; using Adobe Default",
                                style.style.trim()
                            )),
                        },
                    }
                }
            }
        } else {
            let choice = self.settings.non_style_choice_for(m);
            self.resolve_choice(choice, m, profiles)
                .unwrap_or_else(|reason| Resolved {
                    recipe: adobe(),
                    name: DefaultChoice::Adobe.label(),
                    note: Some(format!("{reason}; using Adobe Default")),
                })
        };
        self.apply_optical_defaults(&mut resolved.recipe, m);
        self.apply_aspect_marker_default(&mut resolved.recipe, m);
        resolved
    }

    /// Layers the opt-in camera aspect marker crop onto an uncropped,
    /// unstraightened RAW starting recipe when the file has no in-camera
    /// `camera_crop`.
    fn apply_aspect_marker_default(&self, recipe: &mut Recipe, m: &Metadata) {
        if self.settings.apply_aspect_marker
            && m.camera_crop.is_none()
            && recipe.crop == [0., 0., 1., 1.]
            && recipe.straighten == 0.
            && !recipe.straighten_pending()
            && let Some(crop) = m.aspect_marker_crop()
        {
            recipe.crop = crop;
        }
    }

    /// Layers the independent opt-in optical defaults onto a resolved RAW
    /// starting recipe without altering its color profile, white balance or
    /// unrelated settings.
    fn apply_optical_defaults(&self, recipe: &mut Recipe, m: &Metadata) {
        if !self.settings.lens_profile_corrections && !self.settings.remove_chromatic_aberration {
            return;
        }
        if recipe.panels.state(Panel::LensCorrections) == PanelState::Off {
            // Re-enabling a preset-bypassed Lens Corrections panel must match
            // `Panel::LensCorrections::bypass` so dormant controls (manual
            // distortion, vignette, defringe, scales, profile choice, CA) do
            // not wake up unexpectedly.
            let defaults = Recipe::default();
            recipe.lens_file_correction = defaults.lens_file_correction;
            recipe.set_profile_corrections(m, ProfileCorrections::Off);
            recipe.lens_profile_choice = defaults.lens_profile_choice;
            recipe.lens_ca = false;
            recipe.lens_distortion = defaults.lens_distortion;
            recipe.lens_vignetting = defaults.lens_vignetting;
            recipe.lens_manual_distortion = defaults.lens_manual_distortion;
            recipe.effects.defringe = [0.; 2];
            recipe.effects.defringe_ranges = defaults.effects.defringe_ranges;
            recipe.effects.lens_vignette = 0.;
            recipe.effects.lens_vignette_midpoint = defaults.effects.lens_vignette_midpoint;
            recipe.panels.set(Panel::LensCorrections, PanelState::On);
        }
        if self.settings.lens_profile_corrections {
            recipe.set_profile_corrections(m, ProfileCorrections::On);
        }
        if self.settings.remove_chromatic_aberration {
            recipe.lens_ca = true;
        }
    }

    fn resolve_choice(
        &self,
        choice: &DefaultChoice,
        m: &Metadata,
        profiles: &[Arc<CameraProfile>],
    ) -> Result<Resolved, String> {
        let adobe = || Recipe::with_profiles(m, profiles);
        match choice {
            DefaultChoice::Adobe => Ok(Resolved {
                recipe: adobe(),
                name: choice.label(),
                note: None,
            }),
            DefaultChoice::Rawmakase => Ok(Resolved {
                recipe: Recipe::with_profile_preference(m, profiles, ProfilePreference::Rawmakase),
                name: choice.label(),
                note: None,
            }),
            DefaultChoice::CameraSettings => {
                if camera_matching_profile(m, profiles).is_none() {
                    return Err(format!(
                        "Camera Settings: no {} profile for {} is imported",
                        camera_matching_names(m).join(" or "),
                        camera_name(m)
                    ));
                }
                Ok(Resolved {
                    recipe: Recipe::with_profile_preference(m, profiles, ProfilePreference::Camera),
                    name: choice.label(),
                    note: None,
                })
            }
            DefaultChoice::Profile { name, uuid } => {
                let Some(p) = resolve_default_profile(name, uuid.as_deref(), m, profiles) else {
                    return Err(format!(
                        "Raw default profile ‘{name}’ is missing or doesn't fit {}",
                        camera_name(m)
                    ));
                };
                let mut r = adobe();
                r.profile = Some(p.clone());
                r.profile_amount = 1.;
                r.use_camera_baseline(m);
                r.reset_white_balance(m);
                r.effects.monochrome = is_monochrome(Some(&p));
                Ok(Resolved {
                    recipe: r,
                    name: p.name.clone(),
                    note: None,
                })
            }
            DefaultChoice::Preset { id, .. } => {
                let Some(preset) = self.presets.iter().find(|p| p.id == *id) else {
                    return Err(format!(
                        "Raw default preset ‘{}’ is missing",
                        choice.label()
                    ));
                };
                // No photo: Auto settings in a default are not measured, so the
                // photo opens, resets and previews the same everywhere.
                match preset.apply(&adobe(), m, profiles, None, &self.lensfun) {
                    Ok(mut recipe) => {
                        // Upright is worked out for one photo: analysed on each
                        // (which every view would have to wait for) or stored from
                        // the preset's own. A default leaves it off.
                        recipe.upright = Default::default();
                        Ok(Resolved {
                            recipe,
                            name: choice.label(),
                            note: None,
                        })
                    }
                    Err(e) => Err(format!(
                        "Raw default ‘{}’ doesn't apply to this photo ({e:#})",
                        choice.label()
                    )),
                }
            }
        }
    }
}

/// Resolves a `DefaultChoice::Profile` without calling any `Preset` method and
/// never matching per-photo fitted looks (`Camera Look (fitted)`).
fn resolve_default_profile(
    name: &str,
    uuid: Option<&str>,
    m: &Metadata,
    profiles: &[Arc<CameraProfile>],
) -> Option<Arc<CameraProfile>> {
    if name == crate::camera_profiles::fitted::LOOK {
        return None;
    }
    let allowed: Vec<Arc<CameraProfile>> = profiles
        .iter()
        .filter(|p| !crate::camera_profiles::fitted::is_fitted(p))
        .cloned()
        .collect();
    match uuid.filter(|u| !u.is_empty()) {
        Some(uuid) => crate::xmp::look_named(name, Some(uuid), m, &allowed),
        None => crate::xmp::profile_named(name, m, &allowed),
    }
}

/// A value that no longer reads (from a newer release, say) is the default,
/// rather than losing the whole session.
fn lenient<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(
    d: D,
) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}
/// Entries that no longer read are left out; the rest are kept.
fn lenient_list<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    let serde_json::Value::Array(items) = value else {
        return Ok(Vec::new());
    };
    Ok(items
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect())
}
/// For the session: raw defaults that no longer read are the out-of-the-box ones.
pub fn lenient_settings<'de, D: Deserializer<'de>>(d: D) -> Result<RawDefaults, D::Error> {
    lenient(d)
}

/// A synthetic preset that raises Exposure by 0.7, with this id.
#[cfg(any(test, feature = "test-support"))]
fn brighter_preset(id: &str) -> Preset {
    let text = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal" crs:Version="15.0" crs:Exposure2012="+0.70"><crs:Name><rdf:Alt><rdf:li xml:lang="x-default">Brighter</rdf:li></rdf:Alt></crs:Name></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    let mut p = crate::xmp::parse(std::path::Path::new(id), text).unwrap();
    p.id = id.into();
    p
}
/// Raw defaults whose master is that preset.
#[cfg(any(test, feature = "test-support"))]
pub fn brighter_defaults() -> DevelopDefaults {
    DevelopDefaults::with_presets(
        RawDefaults {
            master: DefaultChoice::Preset {
                id: "brighter".into(),
                name: "Brighter".into(),
            },
            ..Default::default()
        },
        |id| (id == "brighter").then(|| brighter_preset(id)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera_profiles::open;

    /// "Use for This Camera" changes that camera alone, and is refused where it would
    /// replace a choice of the user's or change another camera's photos.
    #[test]
    fn a_camera_default_is_given_only_where_nothing_else_changes() {
        let camera = |model: &str| Metadata {
            make: "NIKON".into(),
            model: model.into(),
            camera_look: Some("Standard".into()),
            ..Default::default()
        };
        let (zf, z8) = (camera("Z f"), camera("Z 8"));
        let color = DefaultChoice::Profile {
            name: "NIKON Z F Color".into(),
            uuid: Some("A".into()),
        };
        let given = RawDefaults::default()
            .with_camera_default(&zf, color.clone())
            .expect("nothing chosen yet");
        assert_eq!(*given.choice_for(&zf), color);
        assert_eq!(*given.choice_for(&z8), DefaultChoice::Adobe);
        assert_eq!(given.with_camera_default(&zf, color.clone()), None, "set");

        // Another camera's choice in use stays; one switched off is not revived.
        let mut others = RawDefaults::default();
        others.set_camera("NIKON Z 8", DefaultChoice::Rawmakase);
        assert_eq!(others.with_camera_default(&zf, color.clone()), None);
        others.camera_overrides = true;
        let given = others.with_camera_default(&zf, color.clone()).unwrap();
        assert_eq!(*given.choice_for(&zf), color);
        assert_eq!(*given.choice_for(&z8), DefaultChoice::Rawmakase);

        // The camera's own choice, a preset and a picture-style rule are the user's.
        let mut own = others.clone();
        own.set_camera("NIKON Z f", DefaultChoice::CameraSettings);
        assert_eq!(own.with_camera_default(&zf, color.clone()), None);
        let preset = RawDefaults {
            master: DefaultChoice::Preset {
                id: "p".into(),
                name: "Mine".into(),
            },
            ..Default::default()
        };
        assert_eq!(preset.with_camera_default(&zf, color.clone()), None);
        let mut style = RawDefaults::default();
        style.set_style("NIKON Z f", "Standard", DefaultChoice::Rawmakase);
        assert_eq!(style.with_camera_default(&zf, color), None);
    }

    /// The Library's previews of photos on their defaults are identified by
    /// the defaults' `Debug` text, so the Lensfun database they are given and
    /// an empty `styles` list mustn't change it, while adding a style rule must.
    #[test]
    fn the_lensfun_database_given_leaves_the_defaults_text_as_it_was() {
        let plain = DevelopDefaults::default();
        let given = DevelopDefaults::default().with_lensfun(
            crate::lens::lensfun::installed::Handle::installed_in("/data/lensfun".into()),
        );
        assert_eq!(format!("{given:?}"), format!("{plain:?}"));
        // Pinned exact pre-change literal so empty `styles` never invalidates
        // Library preview caches on upgrade.
        assert_eq!(
            format!("{plain:?}"),
            "DevelopDefaults { settings: RawDefaults { master: Adobe, camera_overrides: false, cameras: [] }, presets: [] }"
        );
        let mut with_style = RawDefaults::default();
        with_style.set_style("Nikon Z f", "Monochrome", DefaultChoice::Rawmakase);
        let styled = DevelopDefaults::with_presets(with_style, |_| None);
        assert_ne!(format!("{styled:?}"), format!("{plain:?}"));
        assert!(format!("{styled:?}").contains("styles:"));
    }

    #[allow(clippy::approx_constant)] // Exact camera matrix coefficients, not mathematical constants.
    fn x100f() -> Metadata {
        Metadata {
            make: "Fujifilm".into(),
            model: "X100F".into(),
            wb: [2.0198677, 1., 1.8874172],
            cam_xyz: [
                [1.1434, -0.4948, -0.121],
                [-0.3746, 1.2042, 0.1903],
                [-0.0666, 0.1479, 0.5235],
            ],
            ..Default::default()
        }
    }
    fn other_camera() -> Metadata {
        Metadata {
            make: "Canon".into(),
            model: "EOS R5".into(),
            ..x100f()
        }
    }
    /// RAWmakase's own profiles, and Adobe Color made from one of them.
    fn profiles(m: &Metadata) -> Vec<Arc<CameraProfile>> {
        let mut adobe = open::standard(m).unwrap();
        adobe.name = "Adobe Color".into();
        [open::standard(m), open::color(m), Some(adobe)]
            .into_iter()
            .flatten()
            .map(Arc::new)
            .collect()
    }
    fn preset_choice(id: &str) -> DefaultChoice {
        DefaultChoice::Preset {
            id: id.into(),
            name: "Brighter".into(),
        }
    }
    fn load(settings: RawDefaults) -> DevelopDefaults {
        DevelopDefaults::with_presets(settings, |id| {
            (id == "brighter").then(|| brighter_preset(id))
        })
    }

    #[test]
    fn defaults_are_equal_only_when_their_presets_read_the_same() {
        let settings = RawDefaults {
            master: preset_choice("brighter"),
            ..RawDefaults::default()
        };
        assert_eq!(load(settings.clone()), load(settings.clone()));
        assert_ne!(load(settings.clone()), DevelopDefaults::default());
        // The same id, the file changed since.
        let edited = DevelopDefaults::with_presets(settings, |id| {
            let mut preset = brighter_preset(id);
            preset
                .settings
                .insert("Exposure2012".into(), "+0.50".into());
            Some(preset)
        });
        assert_ne!(load(edited.settings.clone()), edited);
    }

    #[test]
    fn out_of_the_box_defaults_are_adobe_default() {
        let m = x100f();
        let profiles = profiles(&m);
        let r = DevelopDefaults::default().resolve(&m, &profiles);
        assert_eq!(r.recipe, Recipe::with_profiles(&m, &profiles));
        assert_eq!(r.recipe.profile.unwrap().name, "Adobe Color");
        assert_eq!(r.name, "Adobe Default");
        assert!(r.note.is_none());
    }

    #[test]
    fn rawmakase_default_uses_rawmakase_color_even_with_adobe_profiles() {
        let m = x100f();
        let profiles = profiles(&m);
        let defaults = load(RawDefaults {
            master: DefaultChoice::Rawmakase,
            ..Default::default()
        });
        let r = defaults.resolve(&m, &profiles);
        assert_eq!(r.recipe.profile.as_ref().unwrap().name, open::COLOR);
        // Only the profile differs from Adobe Default.
        let adobe = Recipe::with_profiles(&m, &profiles);
        assert_eq!(
            Recipe {
                profile: adobe.profile.clone(),
                ..r.recipe
            },
            adobe
        );
        // Without RAWmakase Color for this camera, as Adobe Default.
        let only_adobe: Vec<_> = profiles
            .iter()
            .filter(|p| p.name != open::COLOR)
            .cloned()
            .collect();
        let r = defaults.resolve(&m, &only_adobe);
        assert_eq!(r.recipe.profile.unwrap().name, "Adobe Color");
    }

    #[test]
    fn raw_defaults_leave_a_rendered_file_as_it_is() {
        let rendered = Metadata {
            source: crate::camera_data::Source::Rendered,
            ..x100f()
        };
        let profiles = profiles(&rendered);
        let mut per_camera = RawDefaults {
            master: DefaultChoice::Adobe,
            camera_overrides: true,
            ..Default::default()
        };
        per_camera.set_camera("Fujifilm X100F", preset_choice("brighter"));
        for settings in [
            RawDefaults {
                master: preset_choice("brighter"),
                ..Default::default()
            },
            RawDefaults {
                master: DefaultChoice::CameraSettings,
                ..Default::default()
            },
            per_camera,
        ] {
            let r = load(settings).resolve(&rendered, &profiles);
            assert_eq!(r.recipe, Recipe::for_new_rendered(&rendered));
            assert_eq!(r.name, DefaultChoice::Adobe.label());
            assert!(r.note.is_none());
        }
    }

    #[test]
    fn a_camera_override_beats_the_master_while_overrides_are_on() {
        let (m, other) = (x100f(), other_camera());
        let mut settings = RawDefaults {
            master: DefaultChoice::Rawmakase,
            camera_overrides: true,
            ..Default::default()
        };
        settings.set_camera("Fujifilm X100F", preset_choice("brighter"));
        let defaults = load(settings.clone());
        let r = defaults.resolve(&m, &profiles(&m));
        assert_eq!(r.name, "Brighter");
        assert_eq!(r.recipe.exposure, 0.7);
        assert_eq!(r.recipe.profile.unwrap().name, "Adobe Color");
        // Another camera has the master.
        let r = defaults.resolve(&other, &profiles(&other));
        assert_eq!(r.name, "RAWmakase Default");
        assert_eq!(r.recipe.exposure, 0.);
        // Overrides off: the master for every camera, the camera's choice kept.
        settings.camera_overrides = false;
        let defaults = load(settings);
        assert_eq!(
            defaults.resolve(&m, &profiles(&m)).name,
            "RAWmakase Default"
        );
        assert_eq!(defaults.settings().cameras.len(), 1);
    }

    #[test]
    fn a_missing_or_unusable_preset_falls_back_to_adobe_default_with_a_note() {
        let m = x100f();
        let profiles = profiles(&m);
        let adobe = Recipe::with_profiles(&m, &profiles);
        let defaults = load(RawDefaults {
            master: preset_choice("gone"),
            ..Default::default()
        });
        let r = defaults.resolve(&m, &profiles);
        assert_eq!(r.recipe, adobe);
        assert_eq!(r.name, "Adobe Default");
        assert!(r.note.unwrap().contains("‘Brighter’ is missing"));
        // A preset for another camera only.
        let mut restricted = brighter_preset("brighter");
        restricted
            .blockers
            .push("This preset is for another camera".into());
        let defaults = DevelopDefaults::with_presets(
            RawDefaults {
                master: preset_choice("brighter"),
                ..Default::default()
            },
            |_| Some(restricted.clone()),
        );
        let r = defaults.resolve(&m, &profiles);
        assert_eq!(r.recipe, adobe);
        assert!(r.note.unwrap().contains("another camera"));
    }

    /// `profiles` plus a camera-matching profile by this name.
    fn with_camera_profile(m: &Metadata, name: &str) -> Vec<Arc<CameraProfile>> {
        let mut camera = open::standard(m).unwrap();
        camera.name = name.into();
        let mut all = profiles(m);
        all.push(Arc::new(camera));
        all
    }
    fn sony() -> Metadata {
        Metadata {
            make: "Sony".into(),
            model: "ILCE-7M2".into(),
            ..x100f()
        }
    }

    #[test]
    fn camera_settings_start_from_the_camera_matching_profile() {
        let defaults = load(RawDefaults {
            master: DefaultChoice::CameraSettings,
            ..Default::default()
        });
        let m = sony();
        let profiles = with_camera_profile(&m, "Camera Standard");
        let r = defaults.resolve(&m, &profiles);
        assert_eq!(r.name, "Camera Settings");
        assert!(r.note.is_none());
        assert_eq!(r.recipe.profile.as_ref().unwrap().name, "Camera Standard");
        // Only the profile differs from Adobe Default.
        let adobe = Recipe::with_profiles(&m, &profiles);
        assert_eq!(
            Recipe {
                profile: adobe.profile.clone(),
                ..r.recipe
            },
            adobe
        );
        // Fujifilm names its standard look after the film simulation.
        let m = x100f();
        let profiles = with_camera_profile(&m, "Camera PROVIA/Standard");
        let r = defaults.resolve(&m, &profiles);
        assert_eq!(r.recipe.profile.unwrap().name, "Camera PROVIA/Standard");
    }

    #[test]
    fn camera_settings_without_an_imported_camera_profile_are_adobe_default_with_a_note() {
        let defaults = load(RawDefaults {
            master: DefaultChoice::CameraSettings,
            ..Default::default()
        });
        let m = sony();
        let profiles = profiles(&m);
        let r = defaults.resolve(&m, &profiles);
        assert_eq!(r.recipe, Recipe::with_profiles(&m, &profiles));
        assert_eq!(r.name, "Adobe Default");
        let note = r.note.unwrap();
        assert!(note.contains("Camera Standard"), "{note}");
        assert!(note.contains("Sony ILCE-7M2"), "{note}");
        // Another camera's Camera Standard doesn't fit this one.
        let mut other = open::standard(&other_camera()).unwrap();
        other.name = "Camera Standard".into();
        other.camera = "Canon EOS R5".into();
        let mut with_other = profiles;
        with_other.push(Arc::new(other));
        assert_eq!(defaults.resolve(&m, &with_other).name, "Adobe Default");
        // Nothing imported at all: RAWmakase's own profile, as Adobe Default.
        let r = defaults.resolve(&m, &[]);
        assert_eq!(r.recipe, Recipe::with_profiles(&m, &[]));
        assert!(r.note.is_some());
    }

    #[test]
    fn camera_settings_can_be_one_cameras_own_default() {
        let mut settings = RawDefaults {
            camera_overrides: true,
            ..Default::default()
        };
        settings.set_camera("ILCE-7M2", DefaultChoice::CameraSettings);
        let defaults = load(settings);
        let m = sony();
        let r = defaults.resolve(&m, &with_camera_profile(&m, "Camera Standard"));
        assert_eq!(r.recipe.profile.unwrap().name, "Camera Standard");
        // Another camera keeps the master, Adobe Default.
        let other = other_camera();
        let r = defaults.resolve(&other, &with_camera_profile(&other, "Camera Standard"));
        assert_eq!(r.name, "Adobe Default");
        assert_eq!(r.recipe.profile.unwrap().name, "Adobe Color");
    }

    #[test]
    fn a_camera_has_one_default_whichever_name_it_was_set_under() {
        let mut settings = RawDefaults::default();
        settings.set_camera("ILCE-7CR", DefaultChoice::Rawmakase);
        settings.set_camera("Sony ILCE-7CR", preset_choice("brighter"));
        assert_eq!(settings.cameras.len(), 1);
        assert_eq!(settings.cameras[0].camera, "Sony ILCE-7CR");
        assert_eq!(
            settings.camera_choice("ilce-7cr"),
            Some(&preset_choice("brighter"))
        );
        settings.set_camera("ILCE-7C", DefaultChoice::Rawmakase);
        assert_eq!(settings.cameras.len(), 2);
        // Another maker's model by the same name stays apart.
        settings.set_camera("M10", DefaultChoice::Rawmakase);
        settings.set_camera("EOS M10", DefaultChoice::Adobe);
        assert_eq!(settings.cameras.len(), 4);
        assert!(same_name("Canon EOS M10", "EOS M10"));
    }

    #[test]
    fn a_renamed_preset_stays_the_default() {
        let mut settings = RawDefaults {
            master: preset_choice("a.xmp"),
            ..Default::default()
        };
        settings.set_camera("Canon EOS R5", preset_choice("a.xmp"));
        settings.set_camera("Fujifilm X100F", preset_choice("other.xmp"));
        settings.rename_preset("a.xmp", "b.xmp", "Brightest");
        let renamed = DefaultChoice::Preset {
            id: "b.xmp".into(),
            name: "Brightest".into(),
        };
        assert_eq!(settings.master, renamed);
        assert_eq!(settings.camera_choice("Canon EOS R5"), Some(&renamed));
        assert_eq!(
            settings.camera_choice("Fujifilm X100F"),
            Some(&preset_choice("other.xmp"))
        );
    }

    #[test]
    fn a_default_preset_leaves_upright_off() {
        let m = x100f();
        let profiles = profiles(&m);
        let mut upright = brighter_preset("upright");
        upright
            .settings
            .insert("PerspectiveUpright".into(), "1".into());
        // The preset itself sets Auto Upright, to be analysed on the photo.
        let applied = upright
            .apply(
                &Recipe::with_profiles(&m, &profiles),
                &m,
                &profiles,
                None,
                &crate::lens::lensfun::installed::Handle::none(),
            )
            .unwrap();
        assert_ne!(
            applied.upright.mode,
            crate::model::transform::UprightMode::Off
        );
        let defaults = DevelopDefaults::with_presets(
            RawDefaults {
                master: preset_choice("upright"),
                ..Default::default()
            },
            |_| Some(upright.clone()),
        );
        let r = defaults.resolve(&m, &profiles);
        assert_eq!(r.recipe.upright, Default::default());
        assert_eq!(r.recipe.exposure, 0.7);
    }

    #[test]
    fn cameras_match_by_lightroom_name_or_model() {
        let m = x100f();
        assert_eq!(camera_name(&m), "Fujifilm X100F");
        assert_eq!(camera_name(&other_camera()), "Canon EOS R5");
        let sony = Metadata {
            make: "Sony".into(),
            model: "ILCE-7CR".into(),
            ..Default::default()
        };
        assert!(same_camera("ILCE-7CR", &sony));
        assert!(same_camera("sony ilce-7cr", &sony));
        assert!(same_camera("Canon EOS R5", &other_camera()));
        assert!(!same_camera("Canon EOS R6", &other_camera()));
        assert!(!same_camera("", &Metadata::default()));
    }

    /// A body sold under several names is named for the body, while its
    /// files and Lightroom name it by the regional name; a default set under
    /// that name, or under the one RAWmakase gave it before it knew the body,
    /// is still the camera's.
    #[test]
    fn cameras_match_by_the_files_own_name_too() {
        let t8i = Metadata {
            make: "Canon".into(),
            model: "EOS 850D".into(),
            exif_make: "Canon".into(),
            exif_model: "Canon EOS Rebel T8i".into(),
            ..Default::default()
        };
        assert!(same_camera("Canon EOS 850D", &t8i));
        assert!(same_camera("Canon EOS Rebel T8i", &t8i));
        assert!(same_camera("EOS Rebel T8i", &t8i));
        assert!(!same_camera("Rebel T8i", &t8i));
        assert!(!same_camera("Canon EOS Rebel T7i", &t8i));
    }

    #[test]
    fn settings_round_trip_and_read_old_or_newer_files() {
        let mut settings = RawDefaults {
            master: preset_choice("brighter"),
            camera_overrides: true,
            ..Default::default()
        };
        settings.set_camera("Canon EOS R5", DefaultChoice::Rawmakase);
        settings.set_camera("Sony ILCE-7M2", DefaultChoice::CameraSettings);
        let json = serde_json::to_string(&settings).unwrap();
        assert!(json.contains(r#"{"kind":"camera_settings"}"#), "{json}");
        assert_eq!(
            serde_json::from_str::<RawDefaults>(&json).unwrap(),
            settings
        );
        // Before raw defaults: none.
        assert_eq!(
            serde_json::from_str::<RawDefaults>("{}").unwrap(),
            RawDefaults::default()
        );
        // A choice from a newer release is Adobe Default; its camera and style
        // entries that don't read are left out, the rest kept.
        let newer = r#"{"master":{"kind":"auto_tone"},"camera_overrides":true,
            "cameras":[{"camera":"A","choice":{"kind":"hdr"}},
                       {"camera":"B","choice":{"kind":"rawmakase"}}],
            "styles":[{"camera":"A","style":"Mono","choice":{"kind":"future"}},
                      {"camera":"B","style":"Monochrome","choice":{"kind":"profile","name":"My B&W","uuid":"11111111111111111111111111111111"}}],
            "later":1}"#;
        let read: RawDefaults = serde_json::from_str(newer).unwrap();
        assert_eq!(read.master, DefaultChoice::Adobe);
        assert_eq!(read.cameras.len(), 1);
        assert_eq!(read.cameras[0].camera, "B");
        assert_eq!(read.styles.len(), 1);
        assert_eq!(read.styles[0].camera, "B");
        assert_eq!(read.styles[0].style, "Monochrome");
        assert_eq!(
            read.styles[0].choice,
            DefaultChoice::Profile {
                name: "My B&W".into(),
                uuid: Some("11111111111111111111111111111111".into()),
            }
        );
    }

    #[test]
    fn style_rule_precedence_is_independent_of_camera_overrides_and_case_insensitive() {
        let mut m = x100f();
        m.camera_look = Some("  Classic Chrome ".into());
        let mut settings = RawDefaults {
            master: DefaultChoice::Adobe,
            camera_overrides: true,
            ..Default::default()
        };
        settings.set_camera("Fujifilm X100F", DefaultChoice::Rawmakase);
        settings.set_style("X100F", "classic chrome", preset_choice("brighter"));
        let r = load(settings.clone()).resolve(&m, &profiles(&m));
        assert_eq!(r.name, "Brighter");
        assert_eq!(r.recipe.exposure, 0.7);
        assert!(r.note.is_none());

        // Still applies when `camera_overrides` is off.
        settings.camera_overrides = false;
        let r = load(settings.clone()).resolve(&m, &profiles(&m));
        assert_eq!(r.name, "Brighter");
        assert_eq!(r.recipe.exposure, 0.7);

        // A different in-camera look falls through to camera override (if on) else master.
        m.camera_look = Some("Provia".into());
        assert_eq!(
            load(settings.clone()).resolve(&m, &profiles(&m)).name,
            "Adobe Default"
        );
        settings.camera_overrides = true;
        assert_eq!(
            load(settings.clone()).resolve(&m, &profiles(&m)).name,
            "RAWmakase Default"
        );

        // Rendered files ignore style rules too.
        let rendered = Metadata {
            source: crate::camera_data::Source::Rendered,
            camera_look: Some("Classic Chrome".into()),
            ..x100f()
        };
        let r = load(settings).resolve(&rendered, &profiles(&rendered));
        assert_eq!(r.recipe, Recipe::for_new_rendered(&rendered));
        assert!(r.note.is_none());
    }

    #[test]
    fn profile_choice_survives_look_rename_and_refuses_fitted_and_other_cameras() {
        let m = x100f();
        // A monochrome enhanced look with a UUID.
        let mut mono = open::color(&m).unwrap();
        mono.name = "My B&W Look".into();
        if let Some(e) = mono.enhanced.as_mut() {
            e.uuid = "ABCDEF0123456789ABCDEF0123456789".into();
            e.monochrome = true;
        }
        let choice = DefaultChoice::profile(&mono).unwrap();
        assert_eq!(
            choice,
            DefaultChoice::Profile {
                name: "My B&W Look".into(),
                uuid: Some("ABCDEF0123456789ABCDEF0123456789".into()),
            }
        );
        // Simulate rename in profile library: name changed, UUID kept.
        let mut renamed = mono.clone();
        renamed.name = "Studio B&W".into();
        let mut list = profiles(&m);
        list.push(Arc::new(renamed));
        let mut settings = RawDefaults::default();
        settings.set_style("Fujifilm X100F", "Acros", choice);
        let mut m_acros = m.clone();
        m_acros.camera_look = Some("Acros".into());
        let r = load(settings).resolve(&m_acros, &list);
        assert!(r.note.is_none(), "{:?}", r.note);
        assert_eq!(r.name, "Studio B&W");
        assert_eq!(r.recipe.profile.as_ref().unwrap().name, "Studio B&W");
        assert_eq!(r.recipe.profile_amount, 1.);
        assert_eq!(r.recipe.wb, [1.; 3]);
        assert!(r.recipe.effects.monochrome);

        // Fitted camera look is refused both by DefaultChoice::profile and during resolve
        // (even if someone crafted a Profile choice with its name or UUID).
        let base = open::standard(&m).unwrap();
        let fitted = crate::camera_profiles::fitted::with_look(
            &base,
            &crate::camera_profiles::fitted::FittedLook::identity(),
        )
        .unwrap();
        assert!(DefaultChoice::profile(&fitted).is_none());
        let fitted_uuid = fitted.enhanced.as_ref().unwrap().uuid.clone();
        let mut with_fitted = profiles(&m);
        with_fitted.push(Arc::new(fitted));
        for bad in [
            DefaultChoice::Profile {
                name: crate::camera_profiles::fitted::LOOK.into(),
                uuid: None,
            },
            DefaultChoice::Profile {
                name: "Not Fitted Name".into(),
                uuid: Some(fitted_uuid),
            },
        ] {
            let mut s = RawDefaults::default();
            s.set_style("Fujifilm X100F", "Acros", bad);
            let r = load(s).resolve(&m_acros, &with_fitted);
            assert!(r.note.is_some());
            assert_ne!(
                r.recipe.profile.as_ref().unwrap().name,
                crate::camera_profiles::fitted::LOOK
            );
        }

        // Cross-camera refusal: another camera's DCP is never chosen.
        let mut foreign = open::standard(&other_camera()).unwrap();
        foreign.name = "Canon Custom".into();
        foreign.camera = "Canon EOS R5".into();
        let mut with_foreign = profiles(&m);
        with_foreign.push(Arc::new(foreign));
        let mut s = RawDefaults::default();
        s.set_style(
            "Fujifilm X100F",
            "Acros",
            DefaultChoice::Profile {
                name: "Canon Custom".into(),
                uuid: None,
            },
        );
        let r = load(s).resolve(&m_acros, &with_foreign);
        assert!(r.note.is_some());
        assert_eq!(r.name, "Adobe Default");
        assert_eq!(r.recipe.profile.as_ref().unwrap().name, "Adobe Color");
    }

    #[test]
    fn style_fallback_uses_non_style_default_and_combines_double_fallback_notes() {
        let mut m = x100f();
        m.camera_look = Some("Velvia".into());
        let list = profiles(&m);
        // Single fallback: missing style profile falls back to camera override (Rawmakase).
        let mut settings = RawDefaults {
            master: DefaultChoice::Adobe,
            camera_overrides: true,
            ..Default::default()
        };
        settings.set_camera("Fujifilm X100F", DefaultChoice::Rawmakase);
        settings.set_style(
            "Fujifilm X100F",
            "Velvia",
            DefaultChoice::Profile {
                name: "Gone Profile".into(),
                uuid: None,
            },
        );
        let r = load(settings).resolve(&m, &list);
        assert_eq!(r.name, "RAWmakase Default");
        assert_eq!(r.recipe.profile.as_ref().unwrap().name, open::COLOR);
        let note = r.note.unwrap();
        assert!(note.contains("Velvia"), "{note}");
        assert!(note.contains("Gone Profile"), "{note}");
        assert!(note.contains("RAWmakase Default"), "{note}");

        // Double fallback: missing style profile AND missing camera override preset ->
        // Adobe Default with BOTH reasons combined in Resolved.note.
        let mut both_bad = RawDefaults {
            master: DefaultChoice::Adobe,
            camera_overrides: true,
            ..Default::default()
        };
        both_bad.set_camera("Fujifilm X100F", preset_choice("gone-preset"));
        both_bad.set_style(
            "Fujifilm X100F",
            "Velvia",
            DefaultChoice::Profile {
                name: "Gone Profile".into(),
                uuid: None,
            },
        );
        let r = load(both_bad).resolve(&m, &list);
        assert_eq!(r.name, "Adobe Default");
        assert_eq!(r.recipe, Recipe::with_profiles(&m, &list));
        let note = r.note.unwrap();
        assert!(note.contains("Velvia"), "{note}");
        assert!(note.contains("Gone Profile"), "{note}");
        assert!(note.contains("Brighter"), "{note}");
        assert!(note.contains("Adobe Default"), "{note}");
    }

    #[test]
    fn style_rules_deduplicate_load_presets_and_follow_preset_renames() {
        let mut settings = RawDefaults::default();
        settings.set_style("ILCE-7CR", "B&W", preset_choice("a.xmp"));
        settings.set_style("Sony ILCE-7CR", " b&w ", preset_choice("b.xmp"));
        assert_eq!(settings.styles.len(), 1);
        assert_eq!(
            settings.style_choice("ilce-7cr", "B&W"),
            Some(&preset_choice("b.xmp"))
        );
        // Preset named only in a style rule is loaded by DevelopDefaults::with_presets.
        let loaded = DevelopDefaults::with_presets(settings.clone(), |id| {
            (id == "b.xmp").then(|| brighter_preset(id))
        });
        let mut m = Metadata {
            make: "Sony".into(),
            model: "ILCE-7CR".into(),
            camera_look: Some("B&W".into()),
            ..x100f()
        };
        let r = loaded.resolve(&m, &profiles(&m));
        assert_eq!(r.recipe.exposure, 0.7);
        // Rename follows style rules too.
        settings.rename_preset("b.xmp", "c.xmp", "Brightest");
        assert_eq!(
            settings.style_choice("Sony ILCE-7CR", "b&w"),
            Some(&DefaultChoice::Preset {
                id: "c.xmp".into(),
                name: "Brightest".into(),
            })
        );
        // Remove deduplicates by (same_name, case-insensitive trimmed style).
        settings.remove_style("ILCE-7CR", " b&w");
        assert!(settings.styles.is_empty());
        m.camera_look = Some("B&W".into());
        assert_eq!(
            load(settings).resolve(&m, &profiles(&m)).name,
            "Adobe Default"
        );
    }

    fn synthetic_correction(source: &str, default_on: bool) -> crate::optics::LensCorrection {
        crate::optics::LensCorrection {
            source: source.into(),
            default_on,
            distortion: crate::optics::Radial::new(vec![0., 1.], vec![1., 1.02]),
            vignetting: crate::optics::Radial::new(vec![0., 1.], vec![1., 1.2]),
            ..Default::default()
        }
    }

    #[test]
    fn optical_defaults_layer_after_master_camera_and_picture_style_preserving_profile() {
        let mut m = sony();
        m.camera_look = Some("FL".into());
        m.lens_stand_in = Some(synthetic_correction("Sony built-in", false));
        let mut list = with_camera_profile(&m, "Camera Standard");
        let mut fl_profile = open::color(&m).unwrap();
        fl_profile.name = "Sony FL".into();
        list.push(Arc::new(fl_profile));

        // 1. Master choice (Adobe / RAWmakase / CameraSettings / Preset)
        for master in [
            DefaultChoice::Adobe,
            DefaultChoice::Rawmakase,
            DefaultChoice::CameraSettings,
            preset_choice("brighter"),
        ] {
            let base = load(RawDefaults {
                master: master.clone(),
                ..Default::default()
            })
            .resolve(&m, &list);
            let with_both = load(RawDefaults {
                master,
                lens_profile_corrections: true,
                remove_chromatic_aberration: true,
                ..Default::default()
            })
            .resolve(&m, &list);
            assert_eq!(with_both.name, base.name);
            assert_eq!(with_both.recipe.profile, base.recipe.profile);
            assert_eq!(with_both.recipe.wb, base.recipe.wb);
            assert_eq!(with_both.recipe.exposure, base.recipe.exposure);
            assert!(with_both.recipe.lens_profile);
            assert!(with_both.recipe.lens_ca);
            assert_eq!(
                with_both
                    .recipe
                    .builtin_correction(&m)
                    .map(|l| l.source.as_str()),
                Some("Sony built-in")
            );
        }

        // 2. Camera override + independent toggles
        let mut cam_settings = RawDefaults {
            master: DefaultChoice::Adobe,
            camera_overrides: true,
            lens_profile_corrections: true,
            remove_chromatic_aberration: false,
            ..Default::default()
        };
        cam_settings.set_camera("Sony ILCE-7M2", DefaultChoice::Rawmakase);
        let r = load(cam_settings.clone()).resolve(&m, &list);
        assert_eq!(r.recipe.profile.as_ref().unwrap().name, open::COLOR);
        assert!(r.recipe.lens_profile);
        assert!(!r.recipe.lens_ca);

        cam_settings.lens_profile_corrections = false;
        cam_settings.remove_chromatic_aberration = true;
        let r = load(cam_settings).resolve(&m, &list);
        assert_eq!(r.recipe.profile.as_ref().unwrap().name, open::COLOR);
        assert!(!r.recipe.lens_profile);
        assert!(r.recipe.lens_ca);

        // 3. Picture Style rule preserves its profile and layers optical defaults
        let mut style_settings = RawDefaults {
            master: DefaultChoice::Adobe,
            lens_profile_corrections: true,
            remove_chromatic_aberration: true,
            ..Default::default()
        };
        style_settings.set_style(
            "Sony ILCE-7M2",
            "FL",
            DefaultChoice::Profile {
                name: "Sony FL".into(),
                uuid: None,
            },
        );
        let r = load(style_settings).resolve(&m, &list);
        assert_eq!(r.name, "Sony FL");
        assert_eq!(r.recipe.profile.as_ref().unwrap().name, "Sony FL");
        assert!(r.recipe.lens_profile);
        assert!(r.recipe.lens_ca);
        assert_eq!(
            r.recipe.builtin_correction(&m).map(|l| l.source.as_str()),
            Some("Sony built-in")
        );

        // 4. Fallback path (missing style profile -> camera override -> Adobe) still applies optical defaults
        let mut fallback_settings = RawDefaults {
            master: DefaultChoice::Rawmakase,
            lens_profile_corrections: true,
            remove_chromatic_aberration: true,
            ..Default::default()
        };
        fallback_settings.set_style(
            "Sony ILCE-7M2",
            "FL",
            DefaultChoice::Profile {
                name: "Missing Style Profile".into(),
                uuid: None,
            },
        );
        let r = load(fallback_settings).resolve(&m, &list);
        assert!(r.note.is_some());
        assert_eq!(r.name, "RAWmakase Default");
        assert!(r.recipe.lens_profile);
        assert!(r.recipe.lens_ca);
    }

    #[test]
    fn optical_defaults_activate_optional_builtin_and_leave_rendered_files_untouched() {
        // Optional camera-stored correction (Nikon Z mode-1 / Canon R5 II / R6 III: default_on = false)
        let optional = Metadata {
            lens: Some(synthetic_correction("Nikon Z built-in", false)),
            ..x100f()
        };
        let list = profiles(&optional);
        let off = DevelopDefaults::default().resolve(&optional, &list);
        assert!(!off.recipe.lens_profile);
        assert!(!off.recipe.lens_builtin);
        assert!(off.recipe.builtin_correction(&optional).is_none());

        let on = load(RawDefaults {
            lens_profile_corrections: true,
            ..Default::default()
        })
        .resolve(&optional, &list);
        assert!(on.recipe.lens_profile);
        assert!(
            on.recipe.lens_builtin,
            "optional camera-stored lens data must activate via set_profile_corrections"
        );
        assert_eq!(
            on.recipe
                .builtin_correction(&optional)
                .map(|l| l.source.as_str()),
            Some("Nikon Z built-in")
        );

        // Always-on camera-stored correction (default_on = true) stays active either way
        let always = Metadata {
            lens: Some(synthetic_correction("Fujifilm built-in", true)),
            ..x100f()
        };
        let always_on = load(RawDefaults {
            lens_profile_corrections: true,
            remove_chromatic_aberration: true,
            ..Default::default()
        })
        .resolve(&always, &profiles(&always));
        assert!(always_on.recipe.lens_profile);
        assert!(always_on.recipe.lens_builtin);
        assert!(always_on.recipe.lens_file_correction);
        assert!(always_on.recipe.lens_ca);

        // Rendered files ignore optical defaults too
        let rendered = Metadata {
            source: crate::camera_data::Source::Rendered,
            ..x100f()
        };
        let r = load(RawDefaults {
            lens_profile_corrections: true,
            remove_chromatic_aberration: true,
            ..Default::default()
        })
        .resolve(&rendered, &profiles(&rendered));
        assert_eq!(r.recipe, Recipe::for_new_rendered(&rendered));
        assert!(!r.recipe.lens_profile);
        assert!(!r.recipe.lens_ca);
    }

    #[test]
    fn optical_defaults_preserve_active_preset_lens_scales_and_neutralize_bypassed_panel() {
        // 1. Active Lens Corrections panel: custom scales from the preset are preserved.
        let m = x100f();
        let list = profiles(&m);
        let mut active = brighter_preset("custom-lens");
        active
            .settings
            .insert("LensProfileDistortionScale".into(), "60".into());
        active
            .settings
            .insert("LensProfileVignettingScale".into(), "40".into());
        let active_resolved = DevelopDefaults::with_presets(
            RawDefaults {
                master: preset_choice("custom-lens"),
                lens_profile_corrections: true,
                remove_chromatic_aberration: true,
                ..Default::default()
            },
            |_| Some(active.clone()),
        )
        .resolve(&m, &list);
        assert!(active_resolved.recipe.lens_profile);
        assert!(active_resolved.recipe.lens_ca);
        assert_eq!(
            active_resolved.recipe.panels.state(Panel::LensCorrections),
            PanelState::On
        );
        assert!((active_resolved.recipe.lens_distortion - 0.6).abs() < 1e-4);
        assert!((active_resolved.recipe.lens_vignetting - 0.4).abs() < 1e-4);

        // 2. Bypassed Lens Corrections panel (`EnableLensCorrections=False`):
        // re-enabling the panel for an optical default keeps all previously
        // bypassed controls (manual distortion, vignette, defringe, scales,
        // profile choice, CA) neutral in both CA-only and profile-only modes.
        let optional = Metadata {
            lens: Some(synthetic_correction("Nikon Z optional", false)),
            ..x100f()
        };
        let optional_list = profiles(&optional);
        let mut bypassed = brighter_preset("bypassed-manual");
        bypassed
            .settings
            .insert("EnableLensCorrections".into(), "False".into());
        bypassed
            .settings
            .insert("LensProfileEnable".into(), "1".into());
        bypassed.settings.insert("AutoLateralCA".into(), "1".into());
        bypassed
            .settings
            .insert("LensManualDistortionAmount".into(), "50".into());
        bypassed
            .settings
            .insert("VignetteAmount".into(), "-30".into());
        bypassed
            .settings
            .insert("DefringePurpleAmount".into(), "10".into());
        bypassed
            .settings
            .insert("LensProfileDistortionScale".into(), "0".into());
        bypassed
            .settings
            .insert("LensProfileVignettingScale".into(), "0".into());

        let ca_only = DevelopDefaults::with_presets(
            RawDefaults {
                master: preset_choice("bypassed-manual"),
                remove_chromatic_aberration: true,
                ..Default::default()
            },
            |_| Some(bypassed.clone()),
        )
        .resolve(&optional, &optional_list);
        assert_eq!(
            ca_only.recipe.panels.state(Panel::LensCorrections),
            PanelState::On
        );
        assert!(ca_only.recipe.lens_ca);
        assert!(!ca_only.recipe.lens_profile);
        assert!(!ca_only.recipe.lens_builtin);
        assert!(ca_only.recipe.lens_file_correction);
        assert!((ca_only.recipe.lens_manual_distortion).abs() < 1e-4);
        assert!((ca_only.recipe.effects.lens_vignette).abs() < 1e-4);
        assert_eq!(ca_only.recipe.effects.defringe, [0.; 2]);
        assert!((ca_only.recipe.lens_distortion - 1.0).abs() < 1e-4);
        assert!((ca_only.recipe.lens_vignetting - 1.0).abs() < 1e-4);

        let profile_only = DevelopDefaults::with_presets(
            RawDefaults {
                master: preset_choice("bypassed-manual"),
                lens_profile_corrections: true,
                ..Default::default()
            },
            |_| Some(bypassed.clone()),
        )
        .resolve(&optional, &optional_list);
        assert_eq!(
            profile_only.recipe.panels.state(Panel::LensCorrections),
            PanelState::On
        );
        assert!(profile_only.recipe.lens_profile);
        assert!(profile_only.recipe.lens_builtin);
        assert!(!profile_only.recipe.lens_ca);
        assert!(profile_only.recipe.lens_file_correction);
        assert!((profile_only.recipe.lens_manual_distortion).abs() < 1e-4);
        assert!((profile_only.recipe.effects.lens_vignette).abs() < 1e-4);
        assert_eq!(profile_only.recipe.effects.defringe, [0.; 2]);
        assert!((profile_only.recipe.lens_distortion - 1.0).abs() < 1e-4);
        assert!((profile_only.recipe.lens_vignetting - 1.0).abs() < 1e-4);
    }

    #[test]
    fn optical_defaults_key_debug_serde_and_xmp_round_trip() {
        // Debug representation stays identical when both flags are false, and
        // distinguishes every enabled combination for Library preview caching.
        let plain = DevelopDefaults::default();
        let profile_only = DevelopDefaults::with_presets(
            RawDefaults {
                lens_profile_corrections: true,
                ..Default::default()
            },
            |_| None,
        );
        let ca_only = DevelopDefaults::with_presets(
            RawDefaults {
                remove_chromatic_aberration: true,
                ..Default::default()
            },
            |_| None,
        );
        let both = DevelopDefaults::with_presets(
            RawDefaults {
                lens_profile_corrections: true,
                remove_chromatic_aberration: true,
                ..Default::default()
            },
            |_| None,
        );
        let texts: std::collections::HashSet<String> = [&plain, &profile_only, &ca_only, &both]
            .into_iter()
            .map(|d| format!("{d:?}"))
            .collect();
        assert_eq!(texts.len(), 4);
        assert!(!format!("{plain:?}").contains("lens_profile_corrections"));
        assert!(!format!("{plain:?}").contains("remove_chromatic_aberration"));

        // Serde omits false flags, round-trips true flags, and handles malformed input leniently.
        let default_json = serde_json::to_string(&RawDefaults::default()).unwrap();
        assert!(!default_json.contains("lens_profile_corrections"));
        assert!(!default_json.contains("remove_chromatic_aberration"));

        let enabled = RawDefaults {
            lens_profile_corrections: true,
            remove_chromatic_aberration: true,
            ..Default::default()
        };
        let json = serde_json::to_string(&enabled).unwrap();
        assert_eq!(serde_json::from_str::<RawDefaults>(&json).unwrap(), enabled);

        let malformed: RawDefaults = serde_json::from_str(
            r#"{"lens_profile_corrections":"yes","remove_chromatic_aberration":42}"#,
        )
        .unwrap();
        assert!(!malformed.lens_profile_corrections);
        assert!(!malformed.remove_chromatic_aberration);

        // XMP round-trip of a recipe resolved with optical defaults uses standard
        // Lightroom LensProfileEnable and AutoLateralCA keys.
        let optional = Metadata {
            lens: Some(synthetic_correction("Canon R5 II built-in", false)),
            ..x100f()
        };
        let list = profiles(&optional);
        let resolved = both.resolve(&optional, &list).recipe;
        let xmp = crate::xmp::write::packet(
            &resolved,
            &optional,
            &crate::xmp::write::Photo {
                settings: true,
                ..Default::default()
            },
        );
        assert!(xmp.contains(r#"crs:LensProfileEnable="1""#), "{xmp}");
        assert!(xmp.contains(r#"crs:AutoLateralCA="1""#), "{xmp}");
        let parsed = crate::xmp::parse(std::path::Path::new("roundtrip.xmp"), &xmp).unwrap();
        let base = Recipe::with_profiles(&optional, &list);
        let roundtripped = parsed
            .apply(
                &base,
                &optional,
                &list,
                None,
                &crate::lens::lensfun::installed::Handle::none(),
            )
            .unwrap();
        assert!(roundtripped.lens_profile);
        assert!(roundtripped.lens_builtin);
        assert!(roundtripped.lens_ca);
    }

    #[test]
    fn apply_aspect_marker_default_is_opt_in_and_preserves_cache_key_when_off() {
        let off = RawDefaults::default();
        assert!(!off.apply_aspect_marker);
        assert!(
            !format!("{off:?}").contains("apply_aspect_marker"),
            "Debug format must omit apply_aspect_marker when off"
        );
        assert!(
            !serde_json::to_string(&off)
                .unwrap()
                .contains("apply_aspect_marker")
        );

        let m = Metadata {
            make: "Sony".into(),
            model: "ILCE-7M5".into(),
            width: 7040,
            height: 4688,
            crop_width: 7008,
            crop_height: 4672,
            aspect_marker: Some(2.35),
            ..x100f()
        };
        assert_eq!(
            load(off.clone()).resolve(&m, &profiles(&m)).recipe.crop,
            [0., 0., 1., 1.]
        );

        let on = RawDefaults {
            apply_aspect_marker: true,
            ..off
        };
        assert!(format!("{on:?}").contains("apply_aspect_marker: true"));
        let expected = m.aspect_marker_crop().unwrap();
        assert_eq!(
            load(on.clone()).resolve(&m, &profiles(&m)).recipe.crop,
            expected
        );

        // Raw Defaults are for RAWs only: a rendered JPEG keeps its default full frame.
        let rendered = Metadata {
            source: crate::camera_data::Source::Rendered,
            width: 7008,
            height: 4672,
            crop_width: 0,
            crop_height: 0,
            aspect_marker: Some(2.35),
            ..Metadata::default()
        };
        assert_eq!(
            load(on.clone()).resolve(&rendered, &[]).recipe.crop,
            [0., 0., 1., 1.]
        );

        // An explicit camera_crop is never overwritten by the aspect marker.
        let with_camera_crop = Metadata {
            camera_crop: Some([0., 0.1, 1., 0.9]),
            ..m.clone()
        };
        assert_eq!(
            load(on)
                .resolve(&with_camera_crop, &profiles(&with_camera_crop))
                .recipe
                .crop,
            [0., 0.1, 1., 0.9]
        );

        // A preset with a straighten angle (even at full-frame crop) is not
        // overwritten by the aspect marker.
        let mut straightened = brighter_preset("straightened");
        straightened
            .settings
            .insert("RAWmakasePreset".into(), "2".into());
        straightened
            .settings
            .insert("CropAngle".into(), "2.5".into());
        let straight_resolved = DevelopDefaults::with_presets(
            RawDefaults {
                master: preset_choice("straightened"),
                apply_aspect_marker: true,
                ..Default::default()
            },
            |_| Some(straightened.clone()),
        )
        .resolve(&m, &profiles(&m));
        assert_eq!(straight_resolved.recipe.crop, [0., 0., 1., 1.]);
        assert!((straight_resolved.recipe.straighten - 2.5).abs() < 1e-4);

        // A preset with an explicit crop is not overwritten by the aspect marker.
        let mut cropped = brighter_preset("cropped");
        cropped.settings.insert("CropLeft".into(), "0.1".into());
        cropped.settings.insert("CropTop".into(), "0.1".into());
        cropped.settings.insert("CropRight".into(), "0.9".into());
        cropped.settings.insert("CropBottom".into(), "0.9".into());
        let cropped_resolved = DevelopDefaults::with_presets(
            RawDefaults {
                master: preset_choice("cropped"),
                apply_aspect_marker: true,
                ..Default::default()
            },
            |_| Some(cropped.clone()),
        )
        .resolve(&m, &profiles(&m));
        assert_eq!(cropped_resolved.recipe.crop, [0.1, 0.1, 0.9, 0.9]);

        // Composes with optical defaults without interfering with either.
        let combined = RawDefaults {
            lens_profile_corrections: true,
            remove_chromatic_aberration: true,
            apply_aspect_marker: true,
            ..Default::default()
        };
        let combined_resolved = load(combined).resolve(&m, &profiles(&m));
        assert_eq!(combined_resolved.recipe.crop, expected);
        assert!(combined_resolved.recipe.lens_profile);
        assert!(combined_resolved.recipe.lens_ca);

        // Malformed JSON for `apply_aspect_marker` falls back leniently to `false`.
        let malformed: RawDefaults =
            serde_json::from_str(r#"{"apply_aspect_marker":"yes"}"#).unwrap();
        assert!(!malformed.apply_aspect_marker);
    }
}
