//! Reading `session.json` and its persisted schema, shared by the desktop app
//! and the command line without depending on `app`, `catalog`, or any GUI
//! crate.
//!
//! Runtime session persistence (`SessionState`, `LaunchGuard`) stays in
//! `app::preferences::session`; this module owns the on-disk schema, lenient
//! deserialization, panel/layout data types, cache/preview bounds, and the
//! read-only helpers CLI subcommands use to honor Preferences.
use crate::environment::data_dir;
use crate::ids::PhotoId;
use crate::model::panels::EditCategory;
use crate::storage::read_json_or_default;
use serde::{Deserialize, Deserializer, Serialize};
use std::path::PathBuf;

/// The module the workspace shows: the Library or Develop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Module {
    Library,
    Develop,
}

/// A panel the user can hide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspacePanel {
    /// The catalog, folders and collections, in both modules.
    Left,
    /// Develop's Histogram and adjustments, or the Library's photo info and
    /// metadata; in Develop also the tab panel and its rail.
    Right,
    /// The filmstrip with the status bar above it.
    Filmstrip,
    /// Develop's Presets, Looks and History view inside the single right panel.
    Presets,
    /// Develop's adjustments, which the rail's Edit folds; a tool's drawer
    /// shows in their place either way.
    Adjustments,
}

impl WorkspacePanel {
    const ALL: [Self; 5] = [
        Self::Left,
        Self::Right,
        Self::Filmstrip,
        Self::Presets,
        Self::Adjustments,
    ];
    /// The side panels `module` has, which Tab hides and shows together.
    fn sides(_module: Module) -> &'static [Self] {
        // Both Adjustments and Presets/Looks/History live inside the single
        // right panel, so Tab hides and restores them together with Right.
        &[Self::Left, Self::Right]
    }
}

/// How a request changes a module's panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelChange {
    /// One panel (F7, F8, F6, Shift+F8, its bar button, or Develop's tab rail).
    Toggle(WorkspacePanel),
    /// Both side panels (Tab).
    Sides,
    /// The side panels and the filmstrip (Shift+Tab).
    All,
}

/// Whether a panel is drawn. Saved by name; any other value reads as shown, so
/// a session from another version never hides a panel by mistake.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", from = "String")]
pub enum Visibility {
    #[default]
    Shown,
    Hidden,
}

impl From<String> for Visibility {
    fn from(name: String) -> Self {
        if name == "hidden" {
            Self::Hidden
        } else {
            Self::Shown
        }
    }
}

impl Visibility {
    const fn hidden() -> Self {
        Self::Hidden
    }
    fn flipped(self) -> Self {
        match self {
            Self::Shown => Self::Hidden,
            Self::Hidden => Self::Shown,
        }
    }
}

/// One module's panels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelLayout {
    pub left: Visibility,
    pub right: Visibility,
    pub filmstrip: Visibility,
    /// Develop's Presets, Looks and History view inside the right panel;
    /// hidden by default so Develop opens on Edit sliders.
    #[serde(default = "Visibility::hidden")]
    pub presets: Visibility,
    /// Develop's adjustments; the Library has none.
    pub adjustments: Visibility,
}

impl Default for PanelLayout {
    fn default() -> Self {
        Self {
            left: Visibility::Shown,
            right: Visibility::Shown,
            filmstrip: Visibility::Shown,
            presets: Visibility::Hidden,
            adjustments: Visibility::Shown,
        }
    }
}

impl PanelLayout {
    pub fn shown(self, panel: WorkspacePanel) -> bool {
        self.visibility(panel) == Visibility::Shown
    }
    fn visibility(self, panel: WorkspacePanel) -> Visibility {
        match panel {
            WorkspacePanel::Left => self.left,
            WorkspacePanel::Right => self.right,
            WorkspacePanel::Filmstrip => self.filmstrip,
            WorkspacePanel::Presets => self.presets,
            WorkspacePanel::Adjustments => self.adjustments,
        }
    }
    fn slot(&mut self, panel: WorkspacePanel) -> &mut Visibility {
        match panel {
            WorkspacePanel::Left => &mut self.left,
            WorkspacePanel::Right => &mut self.right,
            WorkspacePanel::Filmstrip => &mut self.filmstrip,
            WorkspacePanel::Presets => &mut self.presets,
            WorkspacePanel::Adjustments => &mut self.adjustments,
        }
    }
    /// `module`'s layout after `change`. A group hides when any of it shows,
    /// and shows again only once all of it is hidden, as Lightroom's Tab does.
    pub fn changed(self, change: PanelChange, module: Module) -> Self {
        let sides = WorkspacePanel::sides(module);
        let group: Vec<WorkspacePanel> = match change {
            PanelChange::Toggle(panel) => {
                let mut layout = self;
                *layout.slot(panel) = self.visibility(panel).flipped();
                return layout;
            }
            PanelChange::Sides => sides.to_vec(),
            PanelChange::All => [sides, &[WorkspacePanel::Filmstrip]].concat(),
        };
        let to = if group.iter().any(|panel| self.shown(*panel)) {
            Visibility::Hidden
        } else {
            Visibility::Shown
        };
        let mut layout = self;
        for panel in group {
            *layout.slot(panel) = to;
        }
        layout
    }
    /// The layout after `change`, and what it hid for the next Tab or
    /// Shift+Tab to bring back. Given what the last one hid, the same key
    /// again brings that layout back, unless the panels changed since.
    pub fn changed_from(
        self,
        change: PanelChange,
        last: Option<Tabbed>,
        module: Module,
    ) -> (Self, Option<Tabbed>) {
        if let Some(last) = last
            && last.change == change
            && last.after == self
        {
            return (last.before, None);
        }
        let next = self.changed(change, module);
        let hid =
            !matches!(change, PanelChange::Toggle(_)) && self.hidden_by(next).next().is_some();
        (
            next,
            hid.then_some(Tabbed {
                change,
                before: self,
                after: next,
            }),
        )
    }
    /// The panels shown here and hidden in `next`.
    pub fn hidden_by(self, next: Self) -> impl Iterator<Item = WorkspacePanel> {
        WorkspacePanel::ALL
            .into_iter()
            .filter(move |panel| self.shown(*panel) && !next.shown(*panel))
    }
}

/// What a Tab or Shift+Tab hid: the layout before, to bring back, and the
/// layout it left, which must still stand for that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tabbed {
    change: PanelChange,
    before: PanelLayout,
    after: PanelLayout,
}

/// The tab Develop's tab panel shows. Saved by name; any other value reads as
/// Presets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", from = "String")]
pub enum DevelopTab {
    #[default]
    Presets,
    /// Every profile and look as a tile of the photo (`app::looks`).
    Looks,
    /// Snapshots over History, as in Lightroom.
    History,
}

impl From<String> for DevelopTab {
    fn from(name: String) -> Self {
        if name == "history" {
            Self::History
        } else if name == "looks" {
            Self::Looks
        } else {
            Self::Presets
        }
    }
}

/// Develop's panels and the Library's, as the session keeps them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspacePanels {
    pub develop: PanelLayout,
    pub library: PanelLayout,
    pub develop_tab: DevelopTab,
    /// Which adjustment category Develop's right rail shows when Edit is open.
    #[serde(default)]
    pub edit_category: EditCategory,
    /// Marks sessions written after Presets / Looks / History moved into the
    /// single right panel so legacy `session.json` files (which saved
    /// `"presets": "shown"` for the old side-by-side column) migrate once to
    /// opening Develop on Edit sliders.
    #[serde(default)]
    single_right_panel: bool,
}

impl Default for WorkspacePanels {
    fn default() -> Self {
        Self {
            develop: PanelLayout::default(),
            library: PanelLayout::default(),
            develop_tab: DevelopTab::default(),
            edit_category: EditCategory::default(),
            single_right_panel: true,
        }
    }
}

impl WorkspacePanels {
    pub fn of(self, module: Module) -> PanelLayout {
        match module {
            Module::Develop => self.develop,
            Module::Library => self.library,
        }
    }
    /// Sets `module`'s layout. The left panel and the filmstrip go to both
    /// modules, so hiding one in the Library hides it in Develop too.
    pub fn set(&mut self, module: Module, layout: PanelLayout) {
        match module {
            Module::Develop => self.develop = layout,
            Module::Library => self.library = layout,
        }
        for other in [&mut self.develop, &mut self.library] {
            other.left = layout.left;
            other.filmstrip = layout.filmstrip;
        }
    }
    /// The panels with the shared ones made the same in both modules. A
    /// session saved while each module kept its own shows a shared panel if
    /// either module showed it, so none hides by surprise.
    fn shared(mut self) -> Self {
        let either = |a: Visibility, b: Visibility| {
            if a == Visibility::Shown || b == Visibility::Shown {
                Visibility::Shown
            } else {
                Visibility::Hidden
            }
        };
        let left = either(self.develop.left, self.library.left);
        let filmstrip = either(self.develop.filmstrip, self.library.filmstrip);
        for layout in [&mut self.develop, &mut self.library] {
            layout.left = left;
            layout.filmstrip = filmstrip;
        }
        self
    }
}

/// The session's panels, or all shown if what was saved does not read.
pub fn lenient_panels<'de, D: Deserializer<'de>>(d: D) -> Result<WorkspacePanels, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    let mut panels = serde_json::from_value::<WorkspacePanels>(value)
        .unwrap_or_default()
        .shared();
    if !panels.single_right_panel {
        if panels.develop.presets == Visibility::Shown {
            panels.develop.adjustments = Visibility::Shown;
        }
        panels.develop.presets = Visibility::Hidden;
        panels.library.presets = Visibility::Hidden;
        panels.single_right_panel = true;
    }
    Ok(panels)
}

/// Preferences > Standard Preview Size: the fixed long edges offered beside
/// [`StandardPreviewSize::Auto`].
pub const STANDARD_SIZES: [u32; 3] = [1440, 2048, 2560];
/// Fallback long edge for [`StandardPreviewSize::Auto`] when the display's size
/// is not known (such as headless runs and tests).
pub const DEFAULT_STANDARD_SIZE: u32 = 2048;
/// Minimum and maximum long edge [`StandardPreviewSize::Auto`] chooses from the
/// display's physical pixel dimensions.
pub const AUTO_STANDARD_SIZE_RANGE: std::ops::RangeInclusive<u32> = 1440..=5120;

/// Preferences > Standard Preview Size: either following the current display's
/// long edge (`Auto`) or a fixed pixel edge from [`STANDARD_SIZES`].
///
/// Saved in `session.json` as `standard_preview_size: Option<u32>`, where `0`
/// means `Auto` (older releases ignore `0` and fall back to 2048) and a fixed
/// choice saves its pixel count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StandardPreviewSize {
    #[default]
    Auto,
    Pixels(u32),
}

impl StandardPreviewSize {
    /// Resolves this choice to a target long edge in pixels, given the display's
    /// physical long edge when known.
    pub fn resolve(self, display_long_edge: Option<u32>) -> u32 {
        match self {
            Self::Auto => {
                display_long_edge
                    .filter(|&edge| edge > 0)
                    .map_or(DEFAULT_STANDARD_SIZE, |edge| {
                        edge.clamp(
                            *AUTO_STANDARD_SIZE_RANGE.start(),
                            *AUTO_STANDARD_SIZE_RANGE.end(),
                        )
                    })
            }
            Self::Pixels(px) => px,
        }
    }

    /// Value persisted in `Session::standard_preview_size`.
    pub fn to_session(self) -> u32 {
        match self {
            Self::Auto => 0,
            Self::Pixels(px) => px,
        }
    }

    /// Reads `Session::standard_preview_size`, falling back to `Auto` when
    /// absent or unrecognized.
    pub fn from_session(saved: Option<u32>) -> Self {
        match saved {
            Some(0) | None => Self::Auto,
            Some(size) if STANDARD_SIZES.contains(&size) => Self::Pixels(size),
            Some(_) => Self::Auto,
        }
    }
}

/// Preferences > Display > Interface: the fixed UI scaling percentages offered
/// beside [`InterfaceScale::Auto`].
pub const INTERFACE_SCALES: [u16; 4] = [100, 115, 125, 150];

/// Preferences > Display > Interface: either following the desktop's text
/// scale (`Auto`) or a fixed percentage from [`INTERFACE_SCALES`].
///
/// Saved in `session.json` as `interface_scale: Option<u16>`, omitted at
/// `Auto` so older releases ignore it cleanly, and storing the percentage
/// (for example `125`) when fixed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InterfaceScale {
    #[default]
    Auto,
    Percent(u16),
}

impl InterfaceScale {
    /// Resolves this choice to an interface zoom factor, given the desktop's
    /// text scale when known.
    pub fn factor(self, desktop_scale: f32) -> f32 {
        match self {
            Self::Percent(pct) if INTERFACE_SCALES.contains(&pct) => f32::from(pct) / 100.,
            Self::Auto | Self::Percent(_) => {
                if desktop_scale.is_finite() && desktop_scale > 0. {
                    desktop_scale
                } else {
                    1.
                }
            }
        }
    }

    /// Value persisted in `Session::interface_scale`.
    pub fn to_session(self) -> Option<u16> {
        match self {
            Self::Percent(pct) if INTERFACE_SCALES.contains(&pct) => Some(pct),
            Self::Auto | Self::Percent(_) => None,
        }
    }

    /// Reads `Session::interface_scale`, falling back to `Auto` when absent
    /// or unrecognized.
    pub fn from_session(saved: Option<u16>) -> Self {
        match saved {
            Some(pct) if INTERFACE_SCALES.contains(&pct) => Self::Percent(pct),
            _ => Self::Auto,
        }
    }
}
/// Preferences > Automatically Discard 1:1 Previews: the choices, in days
/// unused, as Lightroom offers them; `None` is Never.
pub const DISCARD_CHOICES: [(Option<u32>, &str); 4] = [
    (Some(1), "After One Day"),
    (Some(7), "After One Week"),
    (Some(30), "After 30 Days"),
    (None, "Never"),
];
pub const DEFAULT_DISCARD_DAYS: Option<u32> = Some(30);

/// Default Thumbnail Cache size in MiB, matching
/// `catalog::preview_cache::DEFAULT_THUMBNAIL_BUDGET` without linking the
/// catalog crate here.
pub const DEFAULT_THUMBNAIL_CACHE_SIZE_MIB: u32 = 512;
/// The Thumbnail Cache sizes offered, in MiB: the default 512 MiB holds about
/// 6,000 thumbnails.
pub const THUMBNAIL_CACHE_SIZES: [u32; 6] = [512, 1024, 2048, 4096, 8192, 16384];
/// The Thumbnail Cache sizes kept when read, in MiB: those offered and others
/// a later release may offer, so that reading its session here and saving it
/// again doesn't replace the user's choice.
pub const THUMBNAIL_CACHE_SIZE_RANGE: std::ops::RangeInclusive<u32> = 64..=1_048_576;

pub use rawmakase_cli::preferences::DECODED_CACHE_SIZE_RANGE;

/// `Session::copy_groups` as releases before AI Denoise read it: without AI Denoise's,
/// High Dynamic Range's and Negative Conversion's groups, which are saved apart.
mod known_groups {
    use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    pub(super) fn serialize<S: Serializer>(
        groups: &Option<GroupSelection>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        groups
            .as_ref()
            .map(|g| {
                g.groups()
                    .filter(|g| {
                        !matches!(
                            g,
                            SettingGroup::AiDenoise
                                | SettingGroup::AiUpscale
                                | SettingGroup::HighDynamicRange
                                | SettingGroup::NegativeConversion
                                | SettingGroup::InfraredDustRemoval
                                | SettingGroup::ExtensionFilters
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .serialize(s)
    }
    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<GroupSelection>, D::Error> {
        let names =
            Option::<Vec<serde_json::Value>>::deserialize(serde_json::Value::deserialize(d)?)
                .unwrap_or_default();
        Ok(names.map(|names| {
            let mut groups = GroupSelection::none();
            for group in names
                .into_iter()
                .filter_map(|n| serde_json::from_value::<SettingGroup>(n).ok())
            {
                groups.set(group, GroupInclusion::Included);
            }
            groups
        }))
    }
}

/// Reads a session field, or its default when the value does not read: a malformed
/// field resets itself, not the whole session.
fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    Ok(T::deserialize(serde_json::Value::deserialize(d)?).unwrap_or_default())
}

/// A catalog in [`Session::recent_catalogs`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedCatalog {
    /// Where it was opened, which is what Open Recent shows and opens.
    pub path: PathBuf,
    /// The file `path` led to then, through links, where that is another path:
    /// it tells that two paths are one catalog without asking the drive.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub file: Option<PathBuf>,
    /// What a later release keeps about the catalog, written back as it was
    /// read, as [`Session::unknown`] is.
    #[serde(flatten)]
    pub unknown: serde_json::Map<String, serde_json::Value>,
}

impl From<PathBuf> for SavedCatalog {
    fn from(path: PathBuf) -> Self {
        Self {
            path,
            file: None,
            unknown: Default::default(),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct Session {
    #[serde(default, deserialize_with = "lenient")]
    pub last_path: Option<PathBuf>,
    /// The catalogs opened last, newest first, for Open Recent.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub recent_catalogs: Vec<SavedCatalog>,
    /// Preferences > Monitor profile: a chosen ICC profile; none follows the
    /// system, or with `monitor_srgb` shows sRGB as it is.
    #[serde(default, deserialize_with = "lenient")]
    pub monitor: Option<PathBuf>,
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub monitor_srgb: bool,
    /// The window was maximized when last seen; it opens maximized again.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub maximized: bool,
    /// Titles of panel sections the user collapsed; all others start open unless
    /// marked collapsed by default.
    #[serde(default, deserialize_with = "lenient")]
    pub collapsed: std::collections::BTreeSet<String>,
    /// Titles of default-collapsed panel sections (such as Negative) the user expanded.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::collections::BTreeSet::is_empty"
    )]
    pub expanded: std::collections::BTreeSet<String>,
    /// The sides of the window in Solo Mode, where opening a panel closes the
    /// others: "develop-left", "develop-right", "library-left", "library-right".
    #[serde(default, deserialize_with = "lenient")]
    pub solo: std::collections::BTreeSet<String>,
    /// The panels Develop and the Library show; all of them by default.
    #[serde(default, deserialize_with = "lenient_panels")]
    pub panels: WorkspacePanels,
    /// The user floated the Masks list when there are masks and room to show it.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub masks_floating: bool,
    /// The first-run setup was completed; until then it opens on launch.
    #[serde(default, deserialize_with = "lenient")]
    pub onboarding_done: bool,
    /// Where the user was in the last catalog: the Library folder, the
    /// selected photo, and whether Develop was open.
    #[serde(default, deserialize_with = "lenient")]
    pub library_source: String,
    #[serde(default, deserialize_with = "lenient")]
    pub selected_photo: Option<PhotoId>,
    #[serde(default, deserialize_with = "lenient")]
    pub develop: bool,
    /// Which demosaic full-size decodes use.
    #[serde(default, deserialize_with = "lenient")]
    pub demosaic: crate::camera_data::Demosaic,
    /// Preferences > General > Develop: how HDR edits render SDR outputs and
    /// previews (`HdrOff` by default, or `CameraRaw`). Omitted at its default so
    /// earlier releases ignore it cleanly.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "crate::model::hdr::SdrRenditionMode::is_default"
    )]
    pub sdr_rendition: crate::model::hdr::SdrRenditionMode,
    /// The user turned off checking for updates, which is on by default.
    #[serde(default, deserialize_with = "lenient")]
    pub no_update_checks: bool,
    /// The user turned off putting each export in its own subfolder when
    /// multiple checked exports share a folder.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub no_export_batch_subfolders: bool,
    /// Preferences › General's Map: shown under the Metadata panel's GPS
    /// row; off by default, as its tiles tell the server where photos were taken.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub map: bool,
    /// The map's tile server address, with `{z}`, `{x}` and `{y}`; none is
    /// OpenStreetMap's.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub map_tiles: Option<String>,
    /// The credit shown on the map; none is OpenStreetMap's.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub map_credit: Option<String>,
    /// Quitting asks first; off by default.
    #[serde(default, deserialize_with = "lenient")]
    pub confirm_quit: bool,
    /// A release the user chose to skip; newer ones are still offered.
    #[serde(default, deserialize_with = "lenient")]
    pub skipped_version: Option<String>,
    /// The interface's palette file; None is RAWmakase's own greys.
    #[serde(default, deserialize_with = "lenient")]
    pub theme: Option<String>,
    /// The user picked `theme`. Until then Omarchy's theme is followed on
    /// an Omarchy desktop, and RAWmakase's greys elsewhere.
    #[serde(default, deserialize_with = "lenient")]
    pub theme_chosen: bool,
    /// Preferences > Display > Interface: fixed UI scale percentage from
    /// [`INTERFACE_SCALES`], or `None` for Auto (follow the desktop's text
    /// scale).
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub interface_scale: Option<u16>,
    /// Photo > Auto Advance: a rating, flag or label moves to the next photo.
    #[serde(default, deserialize_with = "lenient")]
    pub auto_advance: bool,
    /// The user turned off applying the Auto mix when first converting to black &
    /// white, which is on by default.
    #[serde(default, deserialize_with = "lenient")]
    pub no_auto_black_white_mix: bool,
    /// Preferences > Profiles & Presets: the user turned off Lens Corrections'
    /// suggestions of Lensfun profiles, which are on by default.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub no_lensfun_suggestions: bool,
    /// Cameras ("make model", lower case) whose community camera-profile offer the
    /// user dismissed under Develop's Profile menu.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::collections::BTreeSet::is_empty"
    )]
    pub dismissed_community_profiles: std::collections::BTreeSet<String>,
    /// The groups Manage Profiles hides from Develop's Profile menu, by name.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::collections::BTreeSet::is_empty"
    )]
    pub hidden_profile_groups: std::collections::BTreeSet<String>,
    /// The profiles the Profile menu lists first, by `camera_profiles::manage::key`:
    /// a look by its UUID, which a rename keeps, another profile by its name.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::collections::BTreeSet::is_empty"
    )]
    pub favorite_profiles: std::collections::BTreeSet<String>,
    /// Preferences > General > Develop: the user turned on the reduced previews that
    /// come before a slow render while an edit changes, which are off by default.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub draft_previews: bool,
    /// Preferences > Catalog: the user paused reading checksums.
    #[serde(default, deserialize_with = "lenient")]
    pub pause_checksums: bool,
    /// How the Library showed its photos last time.
    #[serde(default, deserialize_with = "lenient")]
    pub library_layout: LibraryLayout,
    /// The groups Copy Settings copied last time; None until it has been used. Written
    /// with only the groups releases before AI Denoise know (an unknown one makes them
    /// drop the whole session) and read leniently, skipping names this release does
    /// not know; AI Denoise's group is in `copy_ai_denoise`, High Dynamic Range's in
    /// `copy_hdr`, Negative Conversion's in `copy_negative`, Infrared Dust Removal's in
    /// `copy_infrared_dust`.
    #[serde(default, with = "known_groups")]
    pub copy_groups: Option<crate::model::settings_groups::GroupSelection>,
    /// The sync scope: the groups Sync and Auto Sync apply, Sync's own and apart
    /// from `copy_groups`. None until it has been changed, when Sync uses
    /// `GroupSelection::sync_default`. Read leniently, skipping names this release
    /// does not know.
    #[serde(
        default,
        deserialize_with = "known_groups::deserialize",
        skip_serializing_if = "Option::is_none"
    )]
    pub sync_groups: Option<crate::model::settings_groups::GroupSelection>,
    /// The masks Sync Scope leaves out of Masking, by name. Apart from
    /// `sync_groups`, which releases before masks went by name read as a
    /// list of groups, so they skip it.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::collections::BTreeSet::is_empty"
    )]
    pub sync_masks_left_out: std::collections::BTreeSet<String>,
    /// Develop's Auto Sync: an edit of the open photo goes to the other selected
    /// photos too.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub auto_sync: bool,
    /// Whether Copy Settings includes AI Denoise, apart from `copy_groups`.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub copy_ai_denoise: Option<bool>,
    /// Whether Copy Settings includes AI Upscale, apart from `copy_groups`.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub copy_ai_upscale: Option<bool>,
    /// Whether Copy Settings includes High Dynamic Range, apart from `copy_groups`.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub copy_hdr: Option<bool>,
    /// Whether Copy Settings includes Negative Conversion, apart from `copy_groups`.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub copy_negative: Option<bool>,
    /// Whether Copy Settings includes Infrared Dust Removal, apart from `copy_groups`;
    /// off until chosen.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub copy_infrared_dust: Option<bool>,
    /// Whether Copy Settings includes Extension Filters, apart from `copy_groups`.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub copy_extension_filters: Option<bool>,
    /// Develop's Presets panel shows its presets as a list of names rather than
    /// as thumbnails of the photo.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub preset_list: bool,
    /// Develop's Looks tab shows its looks as a list of names rather than as
    /// thumbnails of the photo.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub look_list: bool,
    /// The color behind the photo, by name ("white", "gray", "black"); none, or
    /// a name this version does not know, is the theme's.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub backdrop: Option<String>,
    /// The zoom level a click on the photo zooms to, in screen pixels per
    /// image pixel (1 is 100%): the level last chosen, zoomed in or not. None
    /// is 100%.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub zoom_level: Option<f32>,
    /// The corner of the view the zoomed-in minimap sits in, by
    /// `app::view::minimap::Corner::key`; none, or a name this version does not
    /// know, is the bottom right.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub minimap_corner: Option<String>,
    /// The magnifier's mode in each photo view, by the view's key to the
    /// mode's (`app::view::magnifier::Screen::key`, `Mode::key`). A view
    /// missing, or a name this version does not know, follows the pointer;
    /// entries it doesn't know are written back as they were read.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::collections::BTreeMap::is_empty"
    )]
    pub magnifier_modes: std::collections::BTreeMap<String, String>,
    /// The Crop tool's guide overlay.
    #[serde(default, deserialize_with = "lenient")]
    pub crop_guides: CropGuideLayout,
    /// Develop's histogram was hidden from its menu; it shows by default.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub histogram_hidden: bool,
    /// Develop's Slider Keys mode is turned on; off by default.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub slider_keys: bool,
    /// Before/After views apply After's rendered lens profile corrections to
    /// Before for display; off by default to match Lightroom Classic.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub before_match_lens_profile: bool,
    /// Develop's vectorscope under the histogram; not written while it is hidden
    /// with its other choices at their defaults.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "VectorscopeLayout::is_default"
    )]
    pub vectorscope: VectorscopeLayout,
    /// The Crop tool's aspect last chosen from its menu, by stable name ("original",
    /// "free", "1x1", "4x5", …): whether the crop is locked, and the aspect an
    /// uncropped photo opens with when `crop_remember_aspect` is on. A name this
    /// version does not know reads as Original.
    #[serde(default, deserialize_with = "lenient")]
    pub crop_aspect: String,
    /// Preferences > General: opening the Crop tool on an uncropped photo crops
    /// it to `crop_aspect`. Off by default, so each photo opens at its own aspect.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub crop_remember_aspect: bool,
    /// Preferences > Raw Defaults: what photos without an edit start from.
    #[serde(default, deserialize_with = "crate::raw_defaults::lenient_settings")]
    pub raw_defaults: crate::raw_defaults::RawDefaults,
    /// Preferences > Standard Preview Size: `0` means Auto, or a fixed long edge
    /// in pixels.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub standard_preview_size: Option<u32>,
    /// Preferences > Performance > Thumbnail cache: how many MiB of Library
    /// thumbnails the preview cache keeps, one of [`THUMBNAIL_CACHE_SIZES`] or
    /// another in [`THUMBNAIL_CACHE_SIZE_RANGE`] a later release offers.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub thumbnail_cache_size_mib: Option<u32>,
    /// Preferences > Catalog: decoded-image disk cache limit in GiB.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub decoded_cache_size_gib: Option<u32>,
    /// Preferences > Performance: the folder chosen for decoded images; `None`
    /// keeps them in the per-user cache directory.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub decoded_cache_folder: Option<PathBuf>,
    /// Preferences > Automatically Discard 1:1 Previews, in days unused; 0 is
    /// Never.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub one_to_one_discard_days: Option<u32>,
    /// Preferences > Performance > AI Denoise: run it on the Neural Engine (Apple
    /// Silicon). Off unless chosen; a release before it ignores the field.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub ai_denoise_neural_engine: bool,
    /// Preferences > External Editing: the programs Edit In opens photos in,
    /// in the order the user put them; the first is Cmd+E's.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub external_editors: Vec<PathBuf>,
    /// Preferences > External Editing: the color space of Edit In's TIFFs, by
    /// [`crate::color::OutputSpace::name`]; none, or a name this
    /// version does not know, is ProPhoto RGB.
    #[serde(
        default,
        deserialize_with = "lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub edit_in_color_space: Option<String>,
    /// Fields this release does not know, written by a later or an earlier one: kept
    /// as they were read and written back, so going back to that release keeps them.
    #[serde(flatten)]
    pub unknown: Unknown,
}

/// A session's fields this release does not know. A retired field that earlier
/// releases still read strictly is kept only when it reads as they expect: a
/// malformed one would make them drop the whole session.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Unknown(serde_json::Map<String, serde_json::Value>);

impl<'de> Deserialize<'de> for Unknown {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut fields = serde_json::Map::deserialize(d)?;
        fields.retain(|name, value| match name.as_str() {
            // Pinned panels, read by v0.3.0 to v0.4.7.
            "pinned" => std::collections::BTreeSet::<String>::deserialize(value.clone()).is_ok(),
            _ => true,
        });
        Ok(Self(fields))
    }
}

impl Session {
    /// The Copy Settings groups saved last time, with AI Denoise's, High Dynamic
    /// Range's and Negative Conversion's (saved apart), which a session from before
    /// them includes, as they are by default.
    pub fn copy_groups(&self) -> Option<crate::model::settings_groups::GroupSelection> {
        use crate::model::settings_groups::{GroupInclusion, SettingGroup};
        let mut groups = self.copy_groups.clone()?;
        let inclusion = if self.copy_ai_denoise.unwrap_or(true) {
            GroupInclusion::Included
        } else {
            GroupInclusion::Excluded
        };
        groups.set(SettingGroup::AiDenoise, inclusion);
        let inclusion = if self.copy_ai_upscale.unwrap_or(true) {
            GroupInclusion::Included
        } else {
            GroupInclusion::Excluded
        };
        groups.set(SettingGroup::AiUpscale, inclusion);
        let inclusion = if self.copy_hdr.unwrap_or(true) {
            GroupInclusion::Included
        } else {
            GroupInclusion::Excluded
        };
        groups.set(SettingGroup::HighDynamicRange, inclusion);
        let inclusion = if self.copy_negative.unwrap_or(true) {
            GroupInclusion::Included
        } else {
            GroupInclusion::Excluded
        };
        groups.set(SettingGroup::NegativeConversion, inclusion);
        let inclusion = if self.copy_infrared_dust.unwrap_or(false) {
            GroupInclusion::Included
        } else {
            GroupInclusion::Excluded
        };
        groups.set(SettingGroup::InfraredDustRemoval, inclusion);
        let inclusion = if self.copy_extension_filters.unwrap_or(true) {
            GroupInclusion::Included
        } else {
            GroupInclusion::Excluded
        };
        groups.set(SettingGroup::ExtensionFilters, inclusion);
        Some(groups)
    }
    /// The Thumbnail Cache size in MiB, or the default when none in
    /// [`THUMBNAIL_CACHE_SIZE_RANGE`] was saved.
    pub fn thumbnail_cache_size_mib(&self) -> u32 {
        self.thumbnail_cache_size_mib
            .filter(|size| THUMBNAIL_CACHE_SIZE_RANGE.contains(size))
            .unwrap_or(DEFAULT_THUMBNAIL_CACHE_SIZE_MIB)
    }
    pub fn decoded_cache_size_gib(&self) -> u32 {
        rawmakase_cli::preferences::decoded_cache_size_gib(self.decoded_cache_size_gib)
    }
    /// The Standard Preview Size choice, or `Auto` when none of the offered
    /// sizes was saved.
    pub fn standard_preview_size(&self) -> StandardPreviewSize {
        StandardPreviewSize::from_session(self.standard_preview_size)
    }
    /// After how many days unused 1:1 previews are discarded; `None` keeps them.
    pub fn discard_one_to_one_after(&self) -> Option<u32> {
        match self.one_to_one_discard_days {
            Some(0) => None,
            Some(days) if DISCARD_CHOICES.iter().any(|(d, _)| *d == Some(days)) => Some(days),
            _ => DEFAULT_DISCARD_DAYS,
        }
    }
    /// Preferences > Display > Interface: the UI scale choice, defaulting to
    /// [`InterfaceScale::Auto`].
    pub fn interface_scale(&self) -> InterfaceScale {
        InterfaceScale::from_session(self.interface_scale)
    }
    /// Whether restoring this session would reopen Develop, a non-Grid Library
    /// view (Loupe, Compare or Survey) or a selected photo.
    pub fn has_photo_or_view(&self) -> bool {
        self.develop
            || self.selected_photo.is_some()
            || (!self.library_layout.view.is_empty() && self.library_layout.view != "grid")
    }
}

/// The Crop tool's guide overlay, which way round it is and when it shows, by stable
/// names as [`LibraryLayout`]; a name this version does not know reads as the default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CropGuideLayout {
    /// "grid", "thirds", "diagonal", "triangle", "golden-ratio" or "golden-spiral".
    pub guide: String,
    pub orientation: u32,
    /// "always", "auto" or "never".
    pub show: String,
}

/// Develop's vectorscope: whether it shows, with the skin wedge, at twice
/// the scale, showing the Reference View photo's trace (`reference_color`), the
/// side it was dragged to in points, and whether it shows the whole photo while
/// a mask is selected rather than what the mask selects. Each is false or unset
/// by default, so a missing field reads as it. Before the reference could be
/// left out, color was the default and wasn't written, so a session from then
/// reads as not showing it unless it chose the outline. The outline has since
/// gone: `reference_outline` is still read, as showing it, but never written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VectorscopeLayout {
    pub shown: bool,
    pub skin_wedge: bool,
    pub zoomed: bool,
    #[serde(skip_serializing)]
    pub reference_outline: bool,
    pub reference_color: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<u16>,
    pub whole_photo_with_mask: bool,
}

impl VectorscopeLayout {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// How the Library shows its photos: its view, filter bar, sort and grid,
/// kept across launches. Names are stable keys, so a layout from another
/// version reads as far as it is understood and the rest is the default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibraryLayout {
    /// "grid", "loupe", "compare" or "survey".
    pub view: String,
    pub sort: String,
    pub reverse: bool,
    pub cell_style: String,
    pub thumb_size: Option<f32>,
    pub query: String,
    pub flags: Vec<i32>,
    pub rating: Option<i32>,
    pub rating_op: String,
    /// Color names, "none" for no label and "other" for any other.
    pub labels: Vec<String>,
    pub kind: String,
    /// "all", "edited" or "unedited".
    pub edit: String,
    /// Cmd+L turned the filter bar off.
    pub filters_off: bool,
    /// Show Photos in Subfolders turned off.
    pub subfolders_hidden: bool,
    /// The Metadata filter's choices, by attribute key ("camera", "lens",
    /// "focal_length", "aperture", "shutter_speed", "iso", "file_type",
    /// "keyword"); null is the photos without a value.
    pub metadata: std::collections::BTreeMap<String, Vec<Option<String>>>,
    /// Whether the Metadata strip shows under the filter bar.
    pub metadata_strip: bool,
    /// The attribute keys of the strip's four columns, left to right.
    pub metadata_columns: Vec<String>,
    /// Whether the Metadata filter's keywords are chosen by path (`Paris <
    /// France`), as since keywords of one name were told apart; earlier
    /// layouts chose them by name alone, which chooses every one of it.
    pub keyword_paths: bool,
    /// The Keywording panel's Keyword Set: the set's name, none for Recent
    /// Keywords.
    pub keyword_set: Option<String>,
    /// Its nine slots as Edit Set changed them; empty when unchanged.
    pub keyword_slots: Vec<String>,
}

/// Reads the user's `session.json`, or returns defaults if absent or unreadable.
pub fn load_session() -> Session {
    read_json_or_default(&data_dir().join("session.json"))
}

/// Where Preferences keep decoded photos and AI Denoise's results, and how
/// much of them: the folder chosen for them, if one was, and the limits the
/// desktop's caches run with, so the command line keeps them as the app does
/// and never trims the desktop's cache below what the user chose.
pub fn user_caches() -> (Option<PathBuf>, crate::libraries::CacheLimits) {
    rawmakase_cli::preferences::user_caches()
}

/// The raw defaults chosen in Preferences, as choices: what the command line
/// gives the library.
pub fn user_raw_default_choices() -> crate::raw_defaults::RawDefaults {
    rawmakase_cli::preferences::user_raw_default_choices()
}

/// The raw defaults chosen in Preferences, as the app opens a photo with no edit,
/// for the command line, resolving Lensfun lenses in its `libraries`.
pub fn user_raw_defaults(
    libraries: &crate::libraries::Libraries,
) -> crate::raw_defaults::DevelopDefaults {
    rawmakase_cli::preferences::user_raw_defaults(libraries)
}

/// The AI Denoise cache of `libraries` as the app keeps it: in the folder
/// `session`'s Preferences chose for decoded images, or the default one.
pub fn ai_denoise_cache_for(
    libraries: &crate::libraries::Libraries,
    session: &Session,
) -> crate::ai_cache::AiCache {
    let cache = libraries.ai_denoise.clone();
    cache.set_folder(session.decoded_cache_folder.as_deref());
    cache
}

/// The AI Denoise cache of the command line's `libraries`, where the app
/// keeps it.
pub fn user_ai_denoise_cache(libraries: &crate::libraries::Libraries) -> crate::ai_cache::AiCache {
    ai_denoise_cache_for(libraries, &load_session())
}

/// The AI Upscale cache of `libraries` as the app keeps it: in the folder
/// `session`'s Preferences chose for decoded images, or the default one.
pub fn ai_upscale_cache_for(
    libraries: &crate::libraries::Libraries,
    session: &Session,
) -> crate::ai_upscale_cache::UpscaleCache {
    let cache = libraries.ai_upscale.clone();
    cache.set_folder(session.decoded_cache_folder.as_deref());
    cache
}

/// The AI Upscale cache of the command line's `libraries`, where the app
/// keeps it.
pub fn user_ai_upscale_cache(
    libraries: &crate::libraries::Libraries,
) -> crate::ai_upscale_cache::UpscaleCache {
    ai_upscale_cache_for(libraries, &load_session())
}

#[cfg(test)]
mod panel_tests {
    use super::*;

    const HIDDEN: Visibility = Visibility::Hidden;
    const SHOWN: Visibility = Visibility::Shown;

    fn layout(left: Visibility, right: Visibility, filmstrip: Visibility) -> PanelLayout {
        PanelLayout {
            left,
            right,
            filmstrip,
            presets: HIDDEN,
            adjustments: SHOWN,
        }
    }

    #[test]
    fn tab_hides_both_sides_while_either_shows_and_brings_both_back() {
        let all = PanelLayout::default();
        let sides_hidden = all.changed(PanelChange::Sides, Module::Library);
        assert_eq!(sides_hidden, layout(HIDDEN, HIDDEN, SHOWN));
        assert_eq!(
            sides_hidden.changed(PanelChange::Sides, Module::Library),
            all
        );
        // One side already hidden: Tab hides the other first.
        let left_only = layout(SHOWN, HIDDEN, SHOWN);
        assert_eq!(
            left_only.changed(PanelChange::Sides, Module::Library),
            sides_hidden
        );
    }

    #[test]
    fn a_second_tab_brings_back_what_the_first_hid() {
        // The left panel hidden with its button; Tab hides the right one.
        let right_only = layout(HIDDEN, SHOWN, SHOWN);
        let (hidden, tabbed) = right_only.changed_from(PanelChange::Sides, None, Module::Library);
        assert_eq!(hidden, layout(HIDDEN, HIDDEN, SHOWN));
        // Tab again: the right panel alone comes back.
        let (back, tabbed) = hidden.changed_from(PanelChange::Sides, tabbed, Module::Library);
        assert_eq!(back, right_only);
        assert_eq!(tabbed, None);

        // Shift+Tab restores the layout it hid, filmstrip and all.
        let (none, tabbed) = right_only.changed_from(PanelChange::All, None, Module::Library);
        assert_eq!(none, layout(HIDDEN, HIDDEN, HIDDEN));
        assert_eq!(
            none.changed_from(PanelChange::All, tabbed, Module::Library)
                .0,
            right_only
        );

        // A panel changed in between: Tab starts from the panels as they are.
        let (hidden, tabbed) = right_only.changed_from(PanelChange::Sides, None, Module::Library);
        let (filmstrip_gone, tabbed) = hidden.changed_from(
            PanelChange::Toggle(WorkspacePanel::Filmstrip),
            tabbed,
            Module::Library,
        );
        assert_eq!(tabbed, None);
        assert_eq!(
            filmstrip_gone
                .changed_from(PanelChange::Sides, tabbed, Module::Library)
                .0,
            layout(SHOWN, SHOWN, HIDDEN)
        );
        // Shift+Tab after Tab is its own change, not Tab's undo.
        let (sides, tabbed) = right_only.changed_from(PanelChange::Sides, None, Module::Library);
        assert_eq!(
            sides
                .changed_from(PanelChange::All, tabbed, Module::Library)
                .0,
            layout(HIDDEN, HIDDEN, HIDDEN)
        );
    }

    #[test]
    fn shift_tab_takes_the_filmstrip_with_the_sides() {
        let all = PanelLayout::default();
        let none = all.changed(PanelChange::All, Module::Library);
        assert_eq!(none, layout(HIDDEN, HIDDEN, HIDDEN));
        assert_eq!(none.changed(PanelChange::All, Module::Library), all);
        // Tab's hidden sides with the filmstrip still up: Shift+Tab hides it too.
        assert_eq!(
            layout(HIDDEN, HIDDEN, SHOWN).changed(PanelChange::All, Module::Library),
            none
        );
    }

    #[test]
    fn a_single_toggle_changes_only_its_panel() {
        let all = PanelLayout::default();
        let right = all.changed(PanelChange::Toggle(WorkspacePanel::Right), Module::Library);
        assert_eq!(right, layout(SHOWN, HIDDEN, SHOWN));
        assert_eq!(
            all.hidden_by(right).collect::<Vec<_>>(),
            [WorkspacePanel::Right]
        );
        assert_eq!(
            right.changed(PanelChange::Toggle(WorkspacePanel::Right), Module::Library),
            all
        );
    }

    #[test]
    fn a_session_with_each_modules_own_panels_shows_a_shared_one_either_showed() {
        let panels: WorkspacePanels = lenient_panels(serde_json::json!({
            "library": {"left": "hidden", "filmstrip": "hidden", "right": "hidden"},
            "develop": {"left": "shown", "filmstrip": "hidden"},
        }))
        .unwrap();
        assert_eq!(panels.library, layout(SHOWN, HIDDEN, HIDDEN));
        assert_eq!(panels.develop, layout(SHOWN, SHOWN, HIDDEN));
    }

    #[test]
    fn develops_tab_stays_preserved_across_tab_toggles() {
        let all = PanelLayout::default();
        assert!(!all.shown(WorkspacePanel::Presets));
        let sides = all.changed(PanelChange::Sides, Module::Develop);
        assert_eq!(sides, layout(HIDDEN, HIDDEN, SHOWN));
        assert_eq!(sides.changed(PanelChange::Sides, Module::Develop), all);
        // Presets opened inside the right panel: Tab hides Left and Right while
        // preserving Presets for when Right returns.
        let presets_open = all.changed(
            PanelChange::Toggle(WorkspacePanel::Presets),
            Module::Develop,
        );
        assert!(presets_open.shown(WorkspacePanel::Presets));
        let hidden = presets_open.changed(PanelChange::Sides, Module::Develop);
        assert_eq!(
            hidden,
            PanelLayout {
                presets: SHOWN,
                ..layout(HIDDEN, HIDDEN, SHOWN)
            }
        );
        assert_eq!(
            hidden.changed(PanelChange::Sides, Module::Develop),
            presets_open
        );
        // The Library has no tab panel: it never keeps Tab from showing its sides.
        let library_sides = all.changed(PanelChange::Sides, Module::Library);
        assert_eq!(
            library_sides.changed(PanelChange::Sides, Module::Library),
            all
        );
    }

    #[test]
    fn saved_panels_read_back_and_unknown_values_show() {
        let panels = WorkspacePanels {
            develop: layout(HIDDEN, SHOWN, HIDDEN),
            library: PanelLayout::default(),
            develop_tab: DevelopTab::History,
            edit_category: EditCategory::Color,
            single_right_panel: true,
        };
        let json = serde_json::to_value(panels).unwrap();
        assert_eq!(json["develop"]["left"], "hidden");
        assert_eq!(json["develop_tab"], "history");
        assert_eq!(json["edit_category"], "color");
        assert_eq!(
            serde_json::from_value::<WorkspacePanels>(json).unwrap(),
            panels
        );
        let odd: WorkspacePanels = serde_json::from_str(
            r#"{"develop":{"left":"folded","right":"hidden","extra":1},"future":{},"develop_tab":"ai","edit_category":"future"}"#,
        )
        .unwrap();
        assert_eq!(odd.develop, layout(SHOWN, HIDDEN, SHOWN));
        assert_eq!(odd.library, PanelLayout::default());
        assert_eq!(odd.develop_tab, DevelopTab::Presets);
        assert_eq!(odd.edit_category, EditCategory::Basic);
        // Missing presets field defaults to hidden so Develop opens on Edit sliders.
        assert!(!odd.develop.shown(WorkspacePanel::Presets));

        // A legacy session.json from before the single-right-panel layout saved
        // `"presets": "shown"` without `single_right_panel`: upgrading resets
        // Develop to open on Edit sliders instead of Presets.
        let legacy: WorkspacePanels = lenient_panels(serde_json::json!({
            "develop": {"left": "shown", "right": "shown", "filmstrip": "shown", "presets": "shown", "adjustments": "shown"},
            "library": {"left": "shown", "right": "shown", "filmstrip": "shown"},
            "develop_tab": "presets",
        }))
        .unwrap();
        assert!(!legacy.develop.shown(WorkspacePanel::Presets));
        assert!(legacy.develop.shown(WorkspacePanel::Adjustments));
        assert!(!legacy.library.shown(WorkspacePanel::Presets));
        assert!(legacy.single_right_panel);
        // Legacy session that had folded Adjustments while keeping Presets open
        // unfolds Adjustments on migration instead of landing on a bare rail.
        let legacy_folded_edit: WorkspacePanels = lenient_panels(serde_json::json!({
            "develop": {"left": "shown", "right": "shown", "filmstrip": "shown", "presets": "shown", "adjustments": "hidden"},
            "library": {"left": "shown", "right": "shown", "filmstrip": "shown", "presets": "shown"},
            "develop_tab": "presets",
        }))
        .unwrap();
        assert!(!legacy_folded_edit.develop.shown(WorkspacePanel::Presets));
        assert!(
            legacy_folded_edit
                .develop
                .shown(WorkspacePanel::Adjustments)
        );
        assert!(!legacy_folded_edit.library.shown(WorkspacePanel::Presets));
        // Legacy session that deliberately folded both stays folded.
        let legacy_both_folded: WorkspacePanels = lenient_panels(serde_json::json!({
            "develop": {"left": "shown", "right": "shown", "filmstrip": "shown", "presets": "hidden", "adjustments": "hidden"},
            "library": {"left": "shown", "right": "shown", "filmstrip": "shown"},
            "develop_tab": "presets",
        }))
        .unwrap();
        assert!(!legacy_both_folded.develop.shown(WorkspacePanel::Presets));
        assert!(
            !legacy_both_folded
                .develop
                .shown(WorkspacePanel::Adjustments)
        );
        // Once migrated, explicitly keeping Presets open persists across launches.
        let migrated: WorkspacePanels = lenient_panels(serde_json::json!({
            "develop": {"left": "shown", "right": "shown", "filmstrip": "shown", "presets": "shown", "adjustments": "shown"},
            "library": {"left": "shown", "right": "shown", "filmstrip": "shown"},
            "develop_tab": "looks",
            "single_right_panel": true,
        }))
        .unwrap();
        assert!(migrated.develop.shown(WorkspacePanel::Presets));
        assert_eq!(migrated.develop_tab, DevelopTab::Looks);
    }
}

#[cfg(test)]
mod raw_defaults_tests {
    use super::Session;
    use crate::raw_defaults::{DefaultChoice, RawDefaults};

    /// A session saved while RAWmakase offered LibRaw's demosaic reads as
    /// RAWmakase's, and keeps every other preference: an unreadable session
    /// would reset them all.
    #[test]
    fn a_session_that_chose_libraws_demosaic_keeps_its_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        std::fs::write(
            &path,
            r#"{"last_path":"/photos/a.ARW","monitor":null,"demosaic":"Libraw",
                "onboarding_done":true,"auto_advance":true,"theme":"nord.toml",
                "skipped_version":"1.2.3","decoded_cache_size_gib":16}"#,
        )
        .unwrap();
        let session: Session = crate::storage::read_json_or_default(&path);
        assert_eq!(session.demosaic, crate::camera_data::Demosaic::Rawmakase);
        assert_eq!(
            session.last_path.as_deref(),
            Some(std::path::Path::new("/photos/a.ARW"))
        );
        assert!(session.onboarding_done && session.auto_advance);
        assert_eq!(session.theme.as_deref(), Some("nord.toml"));
        assert_eq!(session.skipped_version.as_deref(), Some("1.2.3"));
        assert_eq!(session.decoded_cache_size_gib(), 16);
        // Saved again, it is RAWmakase's.
        let saved = serde_json::to_value(&session).unwrap();
        assert_eq!(saved["demosaic"], "Rawmakase");
    }

    #[test]
    fn the_neural_engine_choice_round_trips_and_is_off_unless_chosen() {
        let old: Session = serde_json::from_str(r#"{"last_path":null,"monitor":null}"#).unwrap();
        assert!(!old.ai_denoise_neural_engine);
        let off = serde_json::to_string(&Session::default()).unwrap();
        assert!(!off.contains("ai_denoise_neural_engine"), "{off}");
        let on = Session {
            ai_denoise_neural_engine: true,
            ..Default::default()
        };
        let back: Session = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.ai_denoise_neural_engine);
        // A value another release wrote that isn't a boolean leaves it off.
        let odd: Session =
            serde_json::from_str(r#"{"last_path":null,"ai_denoise_neural_engine":"yes"}"#).unwrap();
        assert!(!odd.ai_denoise_neural_engine);
    }

    #[test]
    fn thumbnail_cache_size_round_trips_and_old_or_invalid_sizes_use_default() {
        let old: Session = serde_json::from_str(r#"{"last_path":null,"monitor":null}"#).unwrap();
        assert_eq!(old.thumbnail_cache_size_mib(), 512);
        for size in super::THUMBNAIL_CACHE_SIZES {
            let session = Session {
                thumbnail_cache_size_mib: Some(size),
                ..Default::default()
            };
            let back: Session =
                serde_json::from_str(&serde_json::to_string(&session).unwrap()).unwrap();
            assert_eq!(back.thumbnail_cache_size_mib(), size);
        }
        // One a later release offers is kept, so that saving doesn't replace it.
        for size in [64, 3072, 32768] {
            let session = Session {
                thumbnail_cache_size_mib: Some(size),
                ..Default::default()
            };
            assert_eq!(session.thumbnail_cache_size_mib(), size);
        }
        for size in [0, 63, 1_048_577, u32::MAX] {
            let session = Session {
                thumbnail_cache_size_mib: Some(size),
                ..Default::default()
            };
            assert_eq!(session.thumbnail_cache_size_mib(), 512);
        }
        // A value of the wrong type reads as none, not as an unreadable session.
        let typed: Session = serde_json::from_str(
            r#"{"last_path":null,"monitor":null,"thumbnail_cache_size_mib":"big"}"#,
        )
        .unwrap();
        assert_eq!(typed.thumbnail_cache_size_mib(), 512);
    }

    #[test]
    fn decoded_cache_size_round_trips_and_old_or_invalid_sizes_use_default() {
        let old: Session = serde_json::from_str(r#"{"last_path":null,"monitor":null}"#).unwrap();
        assert_eq!(old.decoded_cache_size_gib(), 4);
        for size in [1, 32, 1024, 1025, 1_048_576] {
            let session = Session {
                decoded_cache_size_gib: Some(size),
                ..Default::default()
            };
            let back: Session =
                serde_json::from_str(&serde_json::to_string(&session).unwrap()).unwrap();
            assert_eq!(back.decoded_cache_size_gib(), size);
        }
        for size in [0, 1_048_577, u32::MAX] {
            let session = Session {
                decoded_cache_size_gib: Some(size),
                ..Default::default()
            };
            assert_eq!(session.decoded_cache_size_gib(), 4);
        }
    }

    #[test]
    fn raw_defaults_survive_the_session_and_unreadable_ones_reset() {
        let mut settings = RawDefaults {
            camera_overrides: true,
            ..Default::default()
        };
        settings.set_camera("Canon EOS R5", DefaultChoice::Rawmakase);
        // A session from before raw defaults, or with ones that don't read, keeps
        // everything else.
        let old: Session =
            serde_json::from_str(r#"{"last_path":null,"monitor":null,"auto_advance":true}"#)
                .unwrap();
        assert_eq!(old.raw_defaults, RawDefaults::default());
        let odd: Session = serde_json::from_str(
            r#"{"last_path":null,"monitor":null,"auto_advance":true,"raw_defaults":7}"#,
        )
        .unwrap();
        assert!(odd.auto_advance);
        assert_eq!(odd.raw_defaults, RawDefaults::default());
        let session = Session {
            raw_defaults: settings.clone(),
            ..Default::default()
        };
        let json = serde_json::to_string(&session).unwrap();
        let back: Session = serde_json::from_str(&json).unwrap();
        assert_eq!(back.raw_defaults, settings);
    }

    /// Pins schema parity between desktop `Session` and `rawmakase_cli::preferences`:
    /// any field rename in `Session` for raw defaults or decoded cache settings fails here.
    #[test]
    fn headless_preferences_reader_matches_serialized_desktop_session() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        let mut raw_defaults = RawDefaults {
            master: DefaultChoice::Rawmakase,
            camera_overrides: true,
            lens_profile_corrections: true,
            remove_chromatic_aberration: true,
            apply_aspect_marker: true,
            ..Default::default()
        };
        raw_defaults.set_camera("Canon EOS R5", DefaultChoice::Adobe);
        let cache_dir = std::path::PathBuf::from("/srv/rawmakase-cache");
        let session = Session {
            raw_defaults: raw_defaults.clone(),
            decoded_cache_size_gib: Some(24),
            decoded_cache_folder: Some(cache_dir.clone()),
            ..Default::default()
        };
        std::fs::write(&path, serde_json::to_string(&session).unwrap()).unwrap();
        let (folder, limits) = rawmakase_cli::preferences::user_caches_in(&path);
        assert_eq!(folder, Some(cache_dir));
        assert_eq!(limits.decoded, 24u64 << 30);
        assert_eq!(
            rawmakase_cli::preferences::user_raw_default_choices_in(&path),
            raw_defaults
        );
    }
}

#[cfg(test)]
mod copy_groups_tests {
    use super::Session;
    use crate::model::settings_groups::{GroupInclusion, GroupSelection, SettingGroup};

    /// Releases before AI Denoise drop a whole session holding a group name they do not
    /// know: its group is saved apart, and names a later release adds are skipped.
    #[test]
    fn copy_groups_stay_readable_by_releases_before_ai_denoise() {
        for included in [true, false] {
            let mut groups = GroupSelection::default();
            let inclusion = if included {
                GroupInclusion::Included
            } else {
                GroupInclusion::Excluded
            };
            groups.set(SettingGroup::AiDenoise, inclusion);
            groups.set(SettingGroup::AiUpscale, inclusion);
            groups.set(SettingGroup::HighDynamicRange, inclusion);
            groups.set(SettingGroup::NegativeConversion, inclusion);
            groups.set(SettingGroup::InfraredDustRemoval, inclusion);
            let session = Session {
                copy_groups: Some(groups.clone()),
                copy_ai_denoise: Some(groups.contains(SettingGroup::AiDenoise)),
                copy_ai_upscale: Some(groups.contains(SettingGroup::AiUpscale)),
                copy_hdr: Some(groups.contains(SettingGroup::HighDynamicRange)),
                copy_negative: Some(groups.contains(SettingGroup::NegativeConversion)),
                copy_infrared_dust: Some(groups.contains(SettingGroup::InfraredDustRemoval)),
                ..Default::default()
            };
            let json = serde_json::to_value(&session).unwrap();
            let names = json["copy_groups"].as_array().unwrap();
            assert!(!names.iter().any(|n| n == "ai_denoise"), "{names:?}");
            assert!(!names.iter().any(|n| n == "ai_upscale"), "{names:?}");
            assert_eq!(json["copy_ai_upscale"], included);
            assert!(
                !names.iter().any(|n| n == "high_dynamic_range"),
                "{names:?}"
            );
            assert!(
                !names.iter().any(|n| n == "negative_conversion"),
                "{names:?}"
            );
            assert_eq!(json["copy_negative"], included);
            assert!(
                !names.iter().any(|n| n == "infrared_dust_removal"),
                "{names:?}"
            );
            assert_eq!(json["copy_infrared_dust"], included);
            assert!(names.iter().any(|n| n == "color_noise_reduction"));
            let read: Session = serde_json::from_value(json).unwrap();
            assert_eq!(read.copy_groups(), Some(groups));
        }
        // A session from before AI Denoise: included, as by default. One from a later
        // release with a group this one does not know: read without it.
        let older: Session =
            serde_json::from_str(r#"{"copy_groups":["exposure","some_later_group"]}"#).unwrap();
        let groups = older.copy_groups().unwrap();
        assert!(groups.contains(SettingGroup::Exposure));
        assert!(groups.contains(SettingGroup::AiDenoise));
        assert!(groups.contains(SettingGroup::AiUpscale));
        assert!(groups.contains(SettingGroup::HighDynamicRange));
        assert!(groups.contains(SettingGroup::NegativeConversion));
        // Infrared Dust Removal is chosen by hand.
        assert!(!groups.contains(SettingGroup::InfraredDustRemoval));
        assert!(!groups.contains(SettingGroup::Contrast));
    }
}

#[cfg(test)]
mod external_editing_tests {
    use super::{SavedCatalog, Session};
    use std::path::PathBuf;

    #[test]
    fn recent_catalogs_round_trip_and_old_or_malformed_ones_read_none() {
        let session = Session {
            recent_catalogs: vec![
                SavedCatalog {
                    path: "/link.rawmakase".into(),
                    file: Some("/b.rawmakase".into()),
                    unknown: Default::default(),
                },
                PathBuf::from("/a.rawmakase").into(),
            ],
            ..Default::default()
        };
        let text = serde_json::to_string(&session).unwrap();
        let read: Session = serde_json::from_str(&text).unwrap();
        assert_eq!(read.recent_catalogs, session.recent_catalogs);

        let old: Session = serde_json::from_str(r#"{"auto_advance":true}"#).unwrap();
        assert!(old.recent_catalogs.is_empty());
        let empty = serde_json::to_value(&old).unwrap();
        assert!(empty.get("recent_catalogs").is_none());

        let malformed: Session =
            serde_json::from_str(r#"{"recent_catalogs":7,"auto_advance":true}"#).unwrap();
        assert!(malformed.recent_catalogs.is_empty() && malformed.auto_advance);
    }

    /// The external editors and the TIFF's color space survive a save; a
    /// session without them, or with a malformed list, reads as none and
    /// ProPhoto RGB, keeping its other preferences.
    #[test]
    fn external_editors_round_trip_and_old_sessions_read_none() {
        let session = Session {
            external_editors: vec!["/Applications/A.app".into(), "/usr/bin/gimp".into()],
            edit_in_color_space: Some("adobe-rgb".into()),
            ..Default::default()
        };
        let text = serde_json::to_string(&session).unwrap();
        let read: Session = serde_json::from_str(&text).unwrap();
        assert_eq!(read.external_editors, session.external_editors);
        assert_eq!(read.edit_in_color_space.as_deref(), Some("adobe-rgb"));

        let old: Session = serde_json::from_str(r#"{"auto_advance":true}"#).unwrap();
        assert!(old.external_editors.is_empty() && old.edit_in_color_space.is_none());
        let empty = serde_json::to_value(&old).unwrap();
        assert!(empty.get("external_editors").is_none());

        let malformed: Session =
            serde_json::from_str(r#"{"external_editors":7,"auto_advance":true}"#).unwrap();
        assert!(malformed.external_editors.is_empty() && malformed.auto_advance);
    }
}

#[cfg(test)]
mod standard_preview_size_tests {
    use super::{DEFAULT_STANDARD_SIZE, Session, StandardPreviewSize};

    #[test]
    fn auto_follows_display_long_edge_within_bounds_and_falls_back_to_default() {
        assert_eq!(
            StandardPreviewSize::Auto.resolve(None),
            DEFAULT_STANDARD_SIZE
        );
        assert_eq!(
            StandardPreviewSize::Auto.resolve(Some(0)),
            DEFAULT_STANDARD_SIZE
        );
        assert_eq!(StandardPreviewSize::Auto.resolve(Some(900)), 1440);
        assert_eq!(StandardPreviewSize::Auto.resolve(Some(2880)), 2880);
        assert_eq!(StandardPreviewSize::Auto.resolve(Some(3840)), 3840);
        assert_eq!(StandardPreviewSize::Auto.resolve(Some(7680)), 5120);
        assert_eq!(StandardPreviewSize::Pixels(1440).resolve(Some(3840)), 1440);
        assert_eq!(StandardPreviewSize::Pixels(2560).resolve(None), 2560);
    }

    #[test]
    fn session_round_trips_auto_as_zero_and_keeps_fixed_sizes() {
        let auto = Session {
            standard_preview_size: Some(StandardPreviewSize::Auto.to_session()),
            ..Default::default()
        };
        assert_eq!(auto.standard_preview_size, Some(0));
        let json = serde_json::to_string(&auto).unwrap();
        let read: Session = serde_json::from_str(&json).unwrap();
        assert_eq!(read.standard_preview_size(), StandardPreviewSize::Auto);

        let absent: Session = serde_json::from_str("{}").unwrap();
        assert_eq!(absent.standard_preview_size(), StandardPreviewSize::Auto);

        let fixed: Session = serde_json::from_str(r#"{"standard_preview_size":2560}"#).unwrap();
        assert_eq!(
            fixed.standard_preview_size(),
            StandardPreviewSize::Pixels(2560)
        );

        let unknown: Session = serde_json::from_str(r#"{"standard_preview_size":9999}"#).unwrap();
        assert_eq!(unknown.standard_preview_size(), StandardPreviewSize::Auto);
    }
}

#[cfg(test)]
mod interface_scale_tests {
    use super::{INTERFACE_SCALES, InterfaceScale, Session};

    #[test]
    fn factor_follows_desktop_when_auto_and_uses_fixed_percentage_otherwise() {
        assert_eq!(InterfaceScale::Auto.factor(1.0), 1.0);
        assert_eq!(InterfaceScale::Auto.factor(1.25), 1.25);
        assert_eq!(InterfaceScale::Auto.factor(0.0), 1.0);
        assert_eq!(InterfaceScale::Auto.factor(-1.0), 1.0);
        assert_eq!(InterfaceScale::Auto.factor(f32::NAN), 1.0);
        assert_eq!(InterfaceScale::Auto.factor(f32::INFINITY), 1.0);

        for pct in INTERFACE_SCALES {
            let expected = f32::from(pct) / 100.;
            assert_eq!(InterfaceScale::Percent(pct).factor(1.25), expected);
            assert_eq!(InterfaceScale::Percent(pct).factor(1.0), expected);
        }

        // Unlisted percentages fall back to the desktop scale rather than
        // allowing an extreme zoom factor.
        assert_eq!(InterfaceScale::Percent(500).factor(1.25), 1.25);
        assert_eq!(InterfaceScale::Percent(0).factor(1.0), 1.0);
    }

    #[test]
    fn session_omits_auto_round_trips_fixed_scales_and_ignores_unrecognized_values() {
        let auto = Session {
            interface_scale: InterfaceScale::Auto.to_session(),
            ..Default::default()
        };
        assert_eq!(auto.interface_scale, None);
        let auto_value = serde_json::to_value(&auto).unwrap();
        assert!(auto_value.get("interface_scale").is_none());

        let absent: Session = serde_json::from_str("{}").unwrap();
        assert_eq!(absent.interface_scale(), InterfaceScale::Auto);

        for pct in INTERFACE_SCALES {
            let session = Session {
                interface_scale: InterfaceScale::Percent(pct).to_session(),
                ..Default::default()
            };
            let json = serde_json::to_string(&session).unwrap();
            let read: Session = serde_json::from_str(&json).unwrap();
            assert_eq!(read.interface_scale(), InterfaceScale::Percent(pct));
        }

        for raw in [
            r#"{"interface_scale":0}"#,
            r#"{"interface_scale":50}"#,
            r#"{"interface_scale":500}"#,
            r#"{"interface_scale":"large"}"#,
            r#"{"interface_scale":-100}"#,
        ] {
            let read: Session = serde_json::from_str(raw).unwrap();
            assert_eq!(read.interface_scale(), InterfaceScale::Auto, "raw={raw}");
        }
    }
}
