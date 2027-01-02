//! What a photo without an edit starts from: the raw defaults, as the
//! desktop's Preferences choose them, and read, ready for each photo.
use crate::{Context, Preset, Profile};
use rawmakase_interop::raw_defaults::{self as desktop, DevelopDefaults};
use std::sync::Arc;

/// What photos without an edit start from, for every camera or for each, as
/// the desktop's Preferences choose them. [`Context::raw_defaults`] reads the
/// presets they name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RawDefaults {
    /// The choice for every camera.
    pub master: DefaultChoice,
    /// Whether the cameras' own choices are used: off keeps them without
    /// using them, as Lightroom's "Override global setting for specific
    /// camera" does.
    pub camera_overrides: bool,
    /// Each camera's own choice.
    pub cameras: Vec<CameraDefault>,
    /// Per-(camera, in-camera picture style) choices. Checked before per-camera
    /// overrides and the global master, regardless of `camera_overrides`.
    pub styles: Vec<StyleDefault>,
    /// Whether to enable profile lens corrections (an imported Adobe lens
    /// profile or optional camera-stored lens data) by default for unedited
    /// RAW photos, layered on top of the resolved raw default.
    pub lens_profile_corrections: bool,
    /// Whether to enable Remove Chromatic Aberration (`AutoLateralCA`) by
    /// default for unedited RAW photos, layered on top of the resolved raw
    /// default.
    pub remove_chromatic_aberration: bool,
    /// Apply the camera's viewfinder Aspect Marker (for example Sony's
    /// `0x2049`) as the starting crop on unedited RAW photos. Off by default.
    pub apply_aspect_marker: bool,
}

/// What a photo starts from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DefaultChoice {
    /// Lightroom's Adobe Default: Adobe Color, else Adobe Standard, else the
    /// DNG's own profile, else RAWmakase Color.
    #[default]
    Adobe,
    /// The same settings with RAWmakase Color wherever it fits the camera.
    Rawmakase,
    /// Lightroom's Camera Settings: the same settings with the camera
    /// maker's standard look, when its profile is installed, else Adobe
    /// Default.
    CameraSettings,
    /// A Develop preset applied over Adobe Default.
    Preset {
        /// The preset's [`Preset::id`].
        id: String,
        /// Its name, for showing the choice.
        name: String,
    },
    /// A compatible camera profile, look or LUT applied over Adobe Default.
    Profile {
        /// The profile's [`Profile::name`].
        name: String,
        /// The look's UUID when it is an enhanced look or LUT, so renaming it
        /// keeps the match.
        uuid: Option<String>,
    },
}

impl DefaultChoice {
    /// Choosing `preset`.
    pub fn preset(preset: &Preset) -> Self {
        Self::Preset {
            id: preset.id().into(),
            name: preset.name().into(),
        }
    }

    /// Choosing `profile`: a camera profile, look or LUT that fits a camera.
    /// Returns `None` for `Camera Look (fitted)`, which is fitted to a single
    /// photo rather than a reusable library profile.
    pub fn profile(profile: &Profile) -> Option<Self> {
        desktop::DefaultChoice::profile(&profile.0).map(from_desktop_choice)
    }

    /// The choice as the desktop names it: "Adobe Default", a profile's or
    /// preset's name.
    pub fn label(&self) -> String {
        self.desktop().label()
    }

    fn desktop(&self) -> desktop::DefaultChoice {
        match self {
            Self::Adobe => desktop::DefaultChoice::Adobe,
            Self::Rawmakase => desktop::DefaultChoice::Rawmakase,
            Self::CameraSettings => desktop::DefaultChoice::CameraSettings,
            Self::Preset { id, name } => desktop::DefaultChoice::Preset {
                id: id.clone(),
                name: name.clone(),
            },
            Self::Profile { name, uuid } => desktop::DefaultChoice::Profile {
                name: name.clone(),
                uuid: uuid.clone(),
            },
        }
    }
}

fn from_desktop_choice(c: desktop::DefaultChoice) -> DefaultChoice {
    match c {
        desktop::DefaultChoice::Adobe => DefaultChoice::Adobe,
        desktop::DefaultChoice::Rawmakase => DefaultChoice::Rawmakase,
        desktop::DefaultChoice::CameraSettings => DefaultChoice::CameraSettings,
        desktop::DefaultChoice::Preset { id, name } => DefaultChoice::Preset { id, name },
        desktop::DefaultChoice::Profile { name, uuid } => DefaultChoice::Profile { name, uuid },
    }
}

/// A camera's own choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraDefault {
    /// The camera as Lightroom names it: its maker and model, "Sony
    /// ILCE-7CR", or the model alone.
    pub camera: String,
    /// What its photos start from.
    pub choice: DefaultChoice,
}

/// A camera and in-camera picture style's own choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyleDefault {
    /// The camera, matched by [`CameraDefault::camera`] rules.
    pub camera: String,
    /// The in-camera picture style name, matched case-insensitively after
    /// trimming against [`Metadata::camera_look`](crate::Metadata::camera_look).
    pub style: String,
    /// What photos matching both camera and picture style start from.
    pub choice: DefaultChoice,
}

impl RawDefaults {
    fn desktop(&self) -> desktop::RawDefaults {
        desktop::RawDefaults {
            master: self.master.desktop(),
            camera_overrides: self.camera_overrides,
            cameras: self
                .cameras
                .iter()
                .map(|c| desktop::CameraDefault {
                    camera: c.camera.clone(),
                    choice: c.choice.desktop(),
                })
                .collect(),
            styles: self
                .styles
                .iter()
                .map(|s| desktop::StyleDefault {
                    camera: s.camera.clone(),
                    style: s.style.clone(),
                    choice: s.choice.desktop(),
                })
                .collect(),
            lens_profile_corrections: self.lens_profile_corrections,
            remove_chromatic_aberration: self.remove_chromatic_aberration,
            apply_aspect_marker: self.apply_aspect_marker,
        }
    }
}

/// Raw defaults, read: the choices with the presets they name, ready for
/// [`Photo::starting_recipe`](crate::Photo::starting_recipe). Made by
/// [`Context::raw_defaults`]. Cheap to clone, and `Send` and `Sync`.
///
/// The presets are read once, as these are made: a preset changed or
/// removed afterwards is seen by the next ones made, as the desktop reads
/// them again when its Preferences change.
#[derive(Clone)]
pub struct Defaults(pub(crate) Arc<DevelopDefaults>);

impl Defaults {
    /// The choices these were made from.
    pub fn choices(&self) -> RawDefaults {
        let settings = self.0.settings();
        RawDefaults {
            master: from_desktop_choice(settings.master.clone()),
            camera_overrides: settings.camera_overrides,
            cameras: settings
                .cameras
                .iter()
                .map(|c| CameraDefault {
                    camera: c.camera.clone(),
                    choice: from_desktop_choice(c.choice.clone()),
                })
                .collect(),
            styles: settings
                .styles
                .iter()
                .map(|s| StyleDefault {
                    camera: s.camera.clone(),
                    style: s.style.clone(),
                    choice: from_desktop_choice(s.choice.clone()),
                })
                .collect(),
            lens_profile_corrections: settings.lens_profile_corrections,
            remove_chromatic_aberration: settings.remove_chromatic_aberration,
            apply_aspect_marker: settings.apply_aspect_marker,
        }
    }
}

impl std::fmt::Debug for Defaults {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Defaults").field(&self.choices()).finish()
    }
}

impl Context {
    /// `defaults`, read: the presets they name are read now, from the file
    /// each preset's id names (or RAWmakase's own, for a built-in one's). A
    /// preset that is gone gives Adobe Default, as on the desktop. An app
    /// whose preferences change makes new ones; what was started from the
    /// old ones keeps them.
    pub fn raw_defaults(&self, defaults: &RawDefaults) -> Defaults {
        Defaults(Arc::new(
            DevelopDefaults::load(defaults.desktop()).with_lensfun(self.lensfun().clone()),
        ))
    }
}
