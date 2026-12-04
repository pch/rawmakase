//! Window-free Looks browser state and cached section layout owned by
//! [`crate::app::core::AppCore`].
use super::choice::same;
use super::profile_layout;
use crate::app::presets::data::PresetView;
use crate::app::presets::menu_choices::MenuChoices;
use crate::camera_profiles::CameraProfile;
use std::sync::Arc;
use std::time::Instant;

/// The camera matrix's tile, named as the Profile menu names it.
pub(in crate::app) const MATRIX: &str = "Default (camera matrix)";

/// A tile's key. The favorites key alone is not enough: two DCPs of one name for
/// one camera share it, and the listing tells them apart only by their titles.
pub(in crate::app) fn tile_key(profile: Option<&Arc<CameraProfile>>, title: &str) -> String {
    match profile {
        None => "camera-matrix".into(),
        Some(p) => format!("{}\u{1f}{title}", favorite_key(p)),
    }
}

/// The key Manage Profiles stars a profile by.
pub(in crate::app) fn favorite_key(p: &CameraProfile) -> String {
    crate::camera_profiles::manage::key(&p.name, p.enhanced.as_ref().map(|l| l.uuid.as_str()))
}

/// Distinguishes the built-in Favorites and Profiles sections from a user
/// group that happens to share a name with them.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::app) enum SectionId {
    Favorites,
    Profiles,
    Group(String),
}

pub(in crate::app) struct Tile {
    pub(in crate::app) title: String,
    pub(in crate::app) profile: Option<Arc<CameraProfile>>,
    pub(in crate::app) key: String,
}

pub(in crate::app) struct Section {
    pub(in crate::app) id: SectionId,
    pub(in crate::app) name: String,
    pub(in crate::app) tiles: Vec<Tile>,
    /// Open until the user closes it.
    pub(in crate::app) open: bool,
}

/// Cached built sections and active tile key for the Looks tab, reused across
/// frames while its inputs are unchanged.
pub(in crate::app) struct SectionCache {
    profiles: Vec<Arc<CameraProfile>>,
    groups: crate::camera_profiles::Groups,
    choices: MenuChoices,
    matrix: bool,
    current: Option<Arc<CameraProfile>>,
    filter: String,
    pub(in crate::app) sections: Arc<Vec<Section>>,
    pub(in crate::app) selected_key: Option<String>,
}

impl SectionCache {
    pub(in crate::app) fn matches(
        &self,
        profiles: &[Arc<CameraProfile>],
        groups: &crate::camera_profiles::Groups,
        choices: &MenuChoices,
        matrix: bool,
        current: Option<&Arc<CameraProfile>>,
        filter: &str,
    ) -> bool {
        self.matrix == matrix
            && self.filter == filter
            && match (&self.current, current) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
            && self.profiles.len() == profiles.len()
            && self
                .profiles
                .iter()
                .zip(profiles)
                .all(|(a, b)| Arc::ptr_eq(a, b))
            && self.choices == *choices
            && self.groups == *groups
    }
    pub(in crate::app) fn build(
        profiles: &[Arc<CameraProfile>],
        groups: &crate::camera_profiles::Groups,
        choices: &MenuChoices,
        matrix: bool,
        current: Option<&Arc<CameraProfile>>,
        filter: &str,
    ) -> Self {
        let built = sections(profiles, groups, choices, matrix, current, filter);
        let selected_key = built.iter().find_map(|s| {
            s.tiles
                .iter()
                .find(|t| same(t.profile.as_ref(), current))
                .map(|t| t.key.clone())
        });
        Self {
            profiles: profiles.to_vec(),
            groups: groups.clone(),
            choices: choices.clone(),
            matrix,
            current: current.cloned(),
            filter: filter.to_owned(),
            sections: Arc::new(built),
            selected_key,
        }
    }
}

/// The tab's sections in the Profile menu's order: Favorites, the top level
/// ("Profiles", the camera matrix first where the menu offers it), then each
/// group shown. A search keeps the tiles whose title or section has it; a section
/// left empty goes.
pub(in crate::app) fn sections(
    profiles: &[Arc<CameraProfile>],
    groups: &crate::camera_profiles::Groups,
    choices: &MenuChoices,
    matrix: bool,
    current: Option<&Arc<CameraProfile>>,
    filter: &str,
) -> Vec<Section> {
    let layout = profile_layout::layout(profiles, groups, choices);
    let tiles = |items: Vec<(String, &Arc<CameraProfile>)>| -> Vec<Tile> {
        items
            .into_iter()
            .map(|(title, p)| Tile {
                key: tile_key(Some(p), &title),
                title,
                profile: Some(p.clone()),
            })
            .collect()
    };
    let mut top = Vec::new();
    if matrix {
        top.push(Tile {
            title: MATRIX.into(),
            profile: None,
            key: tile_key(None, MATRIX),
        });
    }
    top.extend(tiles(layout.top));
    let mut out = vec![
        Section {
            id: SectionId::Favorites,
            name: "Favorites".into(),
            tiles: tiles(layout.favorites),
            open: true,
        },
        Section {
            id: SectionId::Profiles,
            name: "Profiles".into(),
            tiles: top,
            open: true,
        },
    ];
    for (name, group) in layout.groups {
        let tiles = tiles(group.into_iter().flat_map(|(_, items)| items).collect());
        // The group holding the photo's look starts open.
        let open = tiles.iter().any(|t| same(t.profile.as_ref(), current));
        let id = SectionId::Group(name.clone());
        out.push(Section {
            id,
            name,
            tiles,
            open,
        });
    }
    let query = filter.trim().to_lowercase();
    for section in &mut out {
        if !query.is_empty() && !section.name.to_lowercase().contains(&query) {
            section
                .tiles
                .retain(|t| t.title.to_lowercase().contains(&query));
        }
    }
    out.retain(|s| !s.tiles.is_empty());
    out
}

/// The Looks tab's state (`app::looks`).
#[derive(Default)]
pub(in crate::app) struct LookBrowser {
    pub(in crate::app) filter: String,
    /// Grid or List, as last chosen.
    pub(in crate::app) view: PresetView,
    /// The tile under the pointer, by its key, and since when. Its preview is
    /// the Presets tab's: one shows at a time.
    pub(in crate::app) hover: Option<(String, Instant)>,
    /// The profile under the pointer in Basic's open Profile menu (`None`: the
    /// camera matrix), and since when. Kept apart from `hover` because the tab
    /// ends its own hover in every frame the pointer is off its tiles; the
    /// preview is still the Presets tab's.
    pub(in crate::app) menu_hover: Option<(Option<Arc<CameraProfile>>, Instant)>,
    /// Whether Basic's panel was drawn this frame, so the menu could report its
    /// hover. A frame without it (a tool's drawer in its place, the panels
    /// hidden, the Library) ends the menu's preview.
    pub(in crate::app) menu_drawn: bool,
    /// The tile "Browse looks" asked to show, by its section's id and its key:
    /// that section opens, and the tile is scrolled into view once drawn.
    pub(in crate::app) reveal: Option<(SectionId, String)>,
    /// The tab's built sections and active tile key, reused while its inputs
    /// stay unchanged.
    pub(in crate::app) cache: Option<SectionCache>,
}

impl LookBrowser {
    /// Forgets the closed photo's hover, reveal target and cached sections.
    pub(in crate::app) fn clear_document(&mut self) {
        self.hover = None;
        self.menu_hover = None;
        self.reveal = None;
        self.cache = None;
    }
}
