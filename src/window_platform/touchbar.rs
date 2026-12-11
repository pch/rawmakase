//! Native macOS Touch Bar transport (AppKit `NSTouchBar`).
//!
//! Plain Touch Bar state and action values stay independent of AppKit so the
//! editor's state mapping and routing can be tested on every platform without
//! Touch Bar hardware.
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::{clear, install, take_actions, update};

/// Which Touch Bar layout the window should present.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    /// No catalog is open or onboarding is active; hide custom items.
    #[default]
    Hidden,
    Library,
    Develop,
}

/// Photo pick/reject flag values shown on the Touch Bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flag {
    Pick,
    Reject,
}

impl Flag {
    pub(crate) fn from_catalog(flag: i32) -> Option<Self> {
        match flag {
            1 => Some(Self::Pick),
            -1 => Some(Self::Reject),
            _ => None,
        }
    }

    pub(crate) fn as_catalog(self) -> i32 {
        match self {
            Self::Pick => 1,
            Self::Reject => -1,
        }
    }
}

/// Standard Lightroom-compatible color labels shown on the Touch Bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ColorLabel {
    None,
    Red,
    Yellow,
    Green,
    Blue,
    Purple,
}

impl ColorLabel {
    /// Maps a catalog label string to a standard color, or `None` for a custom
    /// label-set value.
    pub(crate) fn from_catalog(label: &str) -> Option<Self> {
        match label {
            "" => Some(Self::None),
            "Red" => Some(Self::Red),
            "Yellow" => Some(Self::Yellow),
            "Green" => Some(Self::Green),
            "Blue" => Some(Self::Blue),
            "Purple" => Some(Self::Purple),
            _ => None,
        }
    }

    pub(crate) fn as_catalog(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Red => "Red",
            Self::Yellow => "Yellow",
            Self::Green => "Green",
            Self::Blue => "Blue",
            Self::Purple => "Purple",
        }
    }
}

/// Enable/active state of a toggleable Touch Bar button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Toggle {
    pub(crate) enabled: bool,
    pub(crate) active: bool,
}

/// Flag, star rating and color label state for the active photo or selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MetadataState {
    pub(crate) enabled: bool,
    pub(crate) flag: Option<Flag>,
    pub(crate) rating: Option<u8>,
    pub(crate) label: Option<ColorLabel>,
}

/// Develop-mode Touch Bar controls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DevelopState {
    pub(crate) can_undo: bool,
    pub(crate) can_redo: bool,
    pub(crate) before_after: Toggle,
    pub(crate) clipping: Toggle,
    pub(crate) can_auto_tone: bool,
    pub(crate) crop: Toggle,
}

/// Snapshot of the editor state mirrored onto the macOS Touch Bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct State {
    pub(crate) mode: Mode,
    pub(crate) can_export: bool,
    pub(crate) metadata: MetadataState,
    pub(crate) develop: DevelopState,
}

/// Typed actions emitted by Touch Bar controls and handled on the UI thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Flag(Flag),
    Rating(u8),
    ColorLabel(ColorLabel),
    Undo,
    Redo,
    BeforeAfter,
    Clipping,
    AutoTone,
    Crop,
    Export,
}
