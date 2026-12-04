//! Copy Settings, Paste Settings and Paste from Previous: settings moving from one
//! photo to another by group (see `model::settings_groups`).
use crate::model::recipe::Recipe;
use crate::{
    camera_data::Metadata,
    model::settings_groups::GroupSelection,
};

/// A photo's settings with its camera, as Copy or leaving a photo keeps them.
#[derive(Clone, Debug)]
pub(in crate::app) struct Settings {
    pub(in crate::app) recipe: Recipe,
    pub(in crate::app) metadata: Metadata,
}

/// Settings copied from a photo, and the groups Paste applies.
#[derive(Clone, Debug)]
pub(in crate::app) struct Clipboard {
    pub(in crate::app) settings: Settings,
    pub(in crate::app) groups: GroupSelection,
}

/// Copy Settings or Synchronize Settings while it is open: the groups being chosen.
#[derive(Clone, Debug)]
pub(in crate::app) struct CopyDialog {
    pub(in crate::app) purpose: Transfer,
    pub(in crate::app) groups: GroupSelection,
    /// New Develop Preset's name and group.
    pub(in crate::app) preset: PresetForm,
}

/// What New Develop Preset asks for beside the settings.
#[derive(Clone, Debug)]
pub(in crate::app) struct PresetForm {
    pub(in crate::app) name: String,
    pub(in crate::app) group: String,
}
impl Default for PresetForm {
    fn default() -> Self {
        Self {
            name: String::new(),
            group: "User Presets".into(),
        }
    }
}

/// Where the chosen groups go: the clipboard, or the other selected photos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Transfer {
    Copy,
    Sync,
    /// New Develop Preset: the chosen groups as a preset in the user library.
    NewPreset,
}
impl Transfer {
    pub(super) fn title(self) -> &'static str {
        match self {
            Transfer::Copy => "Copy Settings",
            Transfer::Sync => "Synchronize Settings",
            Transfer::NewPreset => "New Develop Preset",
        }
    }
    pub(super) fn button(self) -> &'static str {
        match self {
            Transfer::Copy => "Copy",
            Transfer::Sync => "Synchronize",
            Transfer::NewPreset => "Create",
        }
    }
}

/// What the user did in the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum CopyChoice {
    Confirm,
    Cancel,
}

