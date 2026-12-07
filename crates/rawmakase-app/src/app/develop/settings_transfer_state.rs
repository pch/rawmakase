//! Copy Settings, Paste Settings and Paste from Previous: settings moving from one
//! photo to another by group (see `model::settings_groups`).
use crate::model::recipe::Recipe;
use crate::{camera_data::Metadata, model::settings_groups::GroupSelection};

/// A photo's settings with its camera, as Copy or leaving a photo keeps them.
#[derive(Clone, Debug)]
pub struct Settings {
    pub recipe: Recipe,
    pub metadata: Metadata,
}

/// Settings copied from a photo, and the groups Paste applies.
#[derive(Clone, Debug)]
pub struct Clipboard {
    pub settings: Settings,
    pub groups: GroupSelection,
}

/// Copy Settings or Synchronize Settings while it is open: the groups being chosen.
#[derive(Clone, Debug)]
pub struct CopyDialog {
    pub purpose: Transfer,
    pub groups: GroupSelection,
    /// New Develop Preset's name and group.
    pub preset: PresetForm,
}

/// What New Develop Preset asks for beside the settings.
#[derive(Clone, Debug)]
pub struct PresetForm {
    pub name: String,
    pub group: String,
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
pub enum Transfer {
    Copy,
    Sync,
    /// New Develop Preset: the chosen groups as a preset in the user library.
    NewPreset,
}
impl Transfer {
    pub fn title(self) -> &'static str {
        match self {
            Transfer::Copy => "Copy Settings",
            Transfer::Sync => "Synchronize Settings",
            Transfer::NewPreset => "New Develop Preset",
        }
    }
    pub fn button(self) -> &'static str {
        match self {
            Transfer::Copy => "Copy",
            Transfer::Sync => "Synchronize",
            Transfer::NewPreset => "Create",
        }
    }
}

/// What the user did in the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyChoice {
    Confirm,
    Cancel,
}
