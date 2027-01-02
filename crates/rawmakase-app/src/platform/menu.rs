//! Native menu transport. The editor owns command availability and execution;
//! AppKit only sends typed choices and wakes the event loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Preferences,
    NewCatalog,
    OpenCatalog,
    /// File › Open Recent: a catalog by its place in the list offered, which
    /// has [`OFFERED`](crate::app::preferences::recent_catalogs::OFFERED) at most.
    OpenRecent(usize),
    /// File › Open Recent › Clear Menu
    ClearRecent,
    AddFolder,
    /// File › Import Photos…
    ImportPhotos,
    /// File › Find Missing Photos
    FindMissingPhotos,
    Export,
    Close,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    /// Photo › Edit in External Editor: the first of Preferences' editors.
    EditIn,
    /// Photo › Photo Merge › HDR…
    MergeHdr,
    /// Photo › Photo Merge › Panorama…
    MergePano,
    /// Photo › Stacking › Auto-Stack by Capture Time…
    AutoStack,
    /// Photo › Develop Settings › Apply Camera Aspect Marker
    ApplyAspectMarker,
    Library,
    Develop,
    Sidebar,
    Inspector,
    Filmstrip,
    /// View › Show Histogram, in Develop.
    Histogram,
    /// View › Show Vectorscope, in Develop.
    Vectorscope,
    /// View › Before/After › Match Lens Profile, in Develop.
    BeforeMatchLensProfile,
    /// View › Lights Out, which cycles dim, off and on.
    LightsOut,
    Fullscreen,
    Shortcuts,
    ReportIssue,
    /// A command of the key map, by its id: runs as a press of its key.
    Command(&'static str),
}

/// A menu item's key equivalent, as AppKit takes it: the character it
/// matches and the modifiers held with it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyEquivalent {
    /// A character, lower case for a letter, or one of AppKit's function-key
    /// characters (F1, the arrows, Forward Delete…).
    pub key: String,
    pub command: bool,
    pub shift: bool,
    pub option: bool,
    pub control: bool,
}

impl Action {
    /// Every item, in the menus' order; Open Recent's first catalog stands for
    /// the others.
    pub const ALL: [Self; 33] = [
        Self::Preferences,
        Self::NewCatalog,
        Self::OpenCatalog,
        Self::OpenRecent(0),
        Self::ClearRecent,
        Self::AddFolder,
        Self::ImportPhotos,
        Self::FindMissingPhotos,
        Self::Export,
        Self::Close,
        Self::Undo,
        Self::Redo,
        Self::Cut,
        Self::Copy,
        Self::Paste,
        Self::SelectAll,
        Self::EditIn,
        Self::MergeHdr,
        Self::MergePano,
        Self::AutoStack,
        Self::ApplyAspectMarker,
        Self::Library,
        Self::Develop,
        Self::Sidebar,
        Self::Inspector,
        Self::Filmstrip,
        Self::Histogram,
        Self::Vectorscope,
        Self::BeforeMatchLensProfile,
        Self::LightsOut,
        Self::Fullscreen,
        Self::Shortcuts,
        Self::ReportIssue,
    ];

    /// The key equivalent of an item whose key never changes
    /// ([`Action::fixed_key`]), if it has one. No command of the key map may
    /// have these, on any platform's check, so a Mac never has two items on
    /// one key.
    pub fn fixed_key_equivalent(self) -> Option<KeyEquivalent> {
        self.native_key_equivalent().filter(|_| self.fixed_key())
    }

    /// The key equivalent the item had before its keys followed the key map:
    /// the fixed ones, and Preferences, Import Photos, Export, Edit In and
    /// Keyboard Shortcuts'.
    pub fn native_key_equivalent(self) -> Option<KeyEquivalent> {
        let (key, shift) = match self {
            Self::Preferences => (",", false),
            Self::OpenCatalog => ("o", false),
            Self::AddFolder => ("o", true),
            Self::ImportPhotos => ("i", true),
            Self::Export => ("e", true),
            Self::EditIn => ("e", false),
            Self::Close => ("w", false),
            Self::Undo => ("z", false),
            Self::Redo => ("z", true),
            Self::Cut => ("x", false),
            Self::Copy => ("c", false),
            Self::Paste => ("v", false),
            Self::SelectAll => ("a", false),
            Self::Shortcuts => ("/", false),
            _ => return None,
        };
        Some(KeyEquivalent {
            key: key.into(),
            command: true,
            shift,
            option: false,
            control: false,
        })
    }

    /// Whether the item's key equivalent never changes: the Edit menu's text
    /// keys and Close Window, which the system owns, and the items that are
    /// no command of the key map.
    #[cfg_attr(
        not(any(target_os = "macos", test)),
        allow(dead_code, reason = "the macOS menu's alone")
    )]
    pub fn fixed_key(self) -> bool {
        matches!(
            self,
            Self::Undo
                | Self::Redo
                | Self::Cut
                | Self::Copy
                | Self::Paste
                | Self::SelectAll
                | Self::Close
                | Self::NewCatalog
                | Self::OpenCatalog
                | Self::OpenRecent(_)
                | Self::ClearRecent
                | Self::AddFolder
                | Self::FindMissingPhotos
                | Self::MergeHdr
                | Self::MergePano
                | Self::AutoStack
                | Self::ApplyAspectMarker
                | Self::BeforeMatchLensProfile
                | Self::Fullscreen
                | Self::ReportIssue
        )
    }
}
