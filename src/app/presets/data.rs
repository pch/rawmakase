//! Window-free Presets browser data model, cached grouping and preset Amount
//! state owned by [`crate::app::core::AppCore`].
use crate::model::recipe::Recipe;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long a preset is hovered before the photo previews it.
pub(in crate::app) const HOVER_PREVIEW: Duration = Duration::from_millis(300);

/// What a Manage Profiles job did, carried back by `Event::ProfilesManaged`.
pub(crate) struct Managed {
    pub(super) generation: u64,
    pub(super) entries: Vec<crate::camera_profiles::manage::Entry>,
    /// What to say, or why it failed.
    pub(super) said: Result<String, String>,
    /// Whether any file changed.
    pub(super) changed: bool,
    /// A whole group renamed: its old name and its new.
    pub(super) renamed_group: Option<(String, String)>,
}

/// The Manage Profiles change running on the profile library, if any. Kept on
/// [`crate::app::core::AppCore`] rather than the window, so closing the window
/// while a change runs keeps imports and downloads waiting for it, and a window
/// opened again doesn't start a second one.
#[derive(Debug, Default)]
pub(crate) struct Jobs {
    pub(super) generation: u64,
    pub(super) running: Option<u64>,
}

/// Whether an Amount change changed the photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum AmountChange {
    Same,
    Changed,
}

/// A preset applied to the open photo, as the status bar and the control API report it.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(in crate::app) struct AppliedPreset {
    pub name: String,
    /// The profile used in place of one the preset names but this camera lacks.
    pub substitute: Option<String>,
    /// The settings that do not fit this photo and were left as they were.
    pub skipped: Vec<String>,
}

impl std::fmt::Display for AppliedPreset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Applied {}", self.name)?;
        if let Some(used) = &self.substitute {
            write!(f, " · using {used}")?;
        }
        if !self.skipped.is_empty() {
            write!(f, " · skipped: {}", self.skipped.join("; "))?;
        }
        Ok(())
    }
}

/// How the Presets panel shows its presets: as tiles of the open photo with each
/// applied, or as a list of names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum PresetView {
    #[default]
    Grid,
    List,
}

/// Lightroom's preset Amount while it shows: after a preset is applied, until
/// anything else changes the photo. A preset without an Amount shows it dimmed,
/// so the list below stays where it was from one preset to the next.
pub(in crate::app) struct AmountSession {
    pub(in crate::app) name: String,
    pub(in crate::app) amount: f32,
    /// `None` for a preset without an Amount.
    pub(in crate::app) scale: Option<crate::presets::amount::PresetAmount>,
    /// The settings it last set, to notice any other change.
    pub(in crate::app) shown: Recipe,
}

impl AmountSession {
    /// Whether `current` is still what this Amount set. Upright's corrections are
    /// analysed from the photo and land whenever the analysis finishes, so they don't
    /// count; a new Upright mode or guide does.
    pub(in crate::app) fn still_shown(&self, current: &Recipe) -> bool {
        if current.upright.corrections == self.shown.upright.corrections {
            return self.shown == *current;
        }
        let mut shown = self.shown.clone();
        shown
            .upright
            .corrections
            .clone_from(&current.upright.corrections);
        shown == *current
    }
}

/// One displayed preset group with its preset indices and formatted display names.
pub(in crate::app) struct PresetGroup {
    pub(in crate::app) imported: bool,
    pub(in crate::app) name: String,
    pub(in crate::app) presets: Vec<(usize, String)>,
}

impl PresetGroup {
    pub(in crate::app) fn key(&self) -> String {
        crate::presets::PresetLayout::group_key(self.imported, &self.name)
    }
}

/// The preset list as shown: its groups in order, each with its presets'
/// indices and display names. Building it means formatting and matching
/// every preset, so it is kept until the search, the filters, the library,
/// the favorites or the photo's compatibility change.
pub(in crate::app) struct PresetList {
    library: Arc<crate::presets::Library>,
    filter: String,
    favorites_only: bool,
    compatible_only: bool,
    revision: u64,
    pub(in crate::app) groups: Arc<Vec<PresetGroup>>,
}

impl PresetList {
    /// Whether this list is still the one to show; compares without
    /// allocating, as it runs every frame.
    pub(in crate::app) fn shows(&self, browser: &PresetBrowser) -> bool {
        Arc::ptr_eq(&self.library, &browser.library)
            && self.filter == browser.filter
            && self.favorites_only == browser.favorites_only
            && self.compatible_only == browser.compatible_only
            && self.revision == browser.revision
    }
    pub(in crate::app) fn build(browser: &PresetBrowser) -> Self {
        let groups = preset_groups(
            &browser.library,
            &browser.filter,
            &browser.layout,
            |i, p| {
                let issue = browser.issues.get(i).and_then(Option::as_ref);
                !browser.layout.hidden.contains(&p.id)
                    && !(browser.compatible_only && issue.is_some())
                    && !(browser.favorites_only && !browser.favorites.contains(&p.id))
            },
        );
        Self {
            library: browser.library.clone(),
            filter: browser.filter.clone(),
            favorites_only: browser.favorites_only,
            compatible_only: browser.compatible_only,
            revision: browser.revision,
            groups: Arc::new(groups),
        }
    }
}

/// The presets of `library` that `keep` keeps and whose group or name contains
/// `filter`, in their groups: built-in groups first, in Lightroom's order, then
/// imported groups by name, unless `layout` orders them. A built-in and an imported
/// group of the same name stay apart.
pub(in crate::app) fn preset_groups(
    library: &crate::presets::Library,
    filter: &str,
    layout: &crate::presets::PresetLayout,
    keep: impl Fn(usize, &crate::xmp::Preset) -> bool,
) -> Vec<PresetGroup> {
    let query = filter.to_lowercase();
    let mut groups: std::collections::BTreeMap<(bool, usize, String), Vec<(usize, String)>> =
        Default::default();
    for (i, p) in library.presets.iter().enumerate() {
        if !keep(i, p)
            || !crate::presets::display_name(&format!("{} {}", p.group, p.name))
                .to_lowercase()
                .contains(&query)
        {
            continue;
        }
        let rank = if p.builtin {
            crate::presets::builtin::group_rank(&p.group)
        } else {
            0
        };
        groups
            .entry((!p.builtin, rank, p.group.clone()))
            .or_default()
            .push((i, crate::presets::display_name(&p.name)));
    }
    let mut groups: Vec<PresetGroup> = groups
        .into_iter()
        .map(|((imported, _, name), presets)| PresetGroup {
            imported,
            name,
            presets,
        })
        .collect();
    // Stable, so groups the layout doesn't name keep their default order.
    groups.sort_by_key(|g| layout.rank(&g.key()));
    groups
}

#[derive(Default)]
pub(in crate::app) struct PresetBrowser {
    pub(in crate::app) library: Arc<crate::presets::Library>,
    issues: Vec<Option<String>>,
    /// Per preset: the profile it names and the one it renders with instead.
    substitutes: Vec<Option<(String, String)>>,
    pub(in crate::app) filter: String,
    /// The search in the Library's Saved Preset chooser.
    pub(in crate::app) chooser_filter: String,
    favorites: BTreeSet<String>,
    /// The groups' order and the hidden presets, from Manage Presets.
    layout: crate::presets::PresetLayout,
    pub(in crate::app) compatible_only: bool,
    pub(in crate::app) favorites_only: bool,
    pub(in crate::app) selected: String,
    pub(in crate::app) preview: Option<Recipe>,
    pub(in crate::app) hover: Option<(usize, Instant)>,
    /// The list as last shown, kept until what it is built from changes.
    list: Option<PresetList>,
    /// Counts changes to `favorites`, `layout` and `issues`, which the list depends on.
    revision: u64,
    /// Numbers library scans, so only the latest one is shown.
    scans: u64,
    /// Whether a scan has finished since the app started, so `library` lists
    /// every preset rather than none yet.
    pub(in crate::app) scanned: bool,
    /// The Amount of the preset just applied, while nothing else has changed.
    pub(in crate::app) amount: Option<AmountSession>,
    /// Grid or List, as last chosen.
    pub(in crate::app) view: PresetView,
}

impl PresetBrowser {
    /// Builds a preset browser with saved favorites, layout and view mode.
    pub(in crate::app) fn new(
        favorites: BTreeSet<String>,
        layout: crate::presets::PresetLayout,
        view: PresetView,
    ) -> Self {
        Self {
            favorites,
            layout,
            view,
            ..Default::default()
        }
    }
    /// Per-preset compatibility issues for the open photo.
    pub(in crate::app) fn issues(&self) -> &[Option<String>] {
        &self.issues
    }
    /// Compatibility issue for preset index `i`, if any.
    pub(in crate::app) fn issue(&self, i: usize) -> Option<&String> {
        self.issues.get(i).and_then(Option::as_ref)
    }
    /// Substituted profile pair `(named, rendered)` for preset index `i`, if any.
    pub(in crate::app) fn substitute(&self, i: usize) -> Option<&(String, String)> {
        self.substitutes.get(i).and_then(Option::as_ref)
    }
    /// Saved favorite preset ids.
    pub(in crate::app) fn favorites(&self) -> &BTreeSet<String> {
        &self.favorites
    }
    /// Saved group ordering and hidden preset ids.
    pub(in crate::app) fn layout(&self) -> &crate::presets::PresetLayout {
        &self.layout
    }
    /// Cache-invalidation revision bumped on every change to `favorites`, `layout` or `issues`.
    #[cfg(test)]
    pub(in crate::app) fn revision(&self) -> u64 {
        self.revision
    }
    /// Replaces per-photo compatibility issues and profile substitutes, bumping `revision`.
    pub(in crate::app) fn set_support(
        &mut self,
        issues: Vec<Option<String>>,
        substitutes: Vec<Option<(String, String)>>,
    ) {
        self.issues = issues;
        self.substitutes = substitutes;
        self.revision += 1;
    }
    /// Clears per-photo compatibility issues and substitutes, bumping `revision`.
    pub(in crate::app) fn clear_support(&mut self) {
        self.issues.clear();
        self.substitutes.clear();
        self.revision += 1;
    }
    /// Replaces the group ordering and hidden-preset layout, bumping `revision`.
    pub(in crate::app) fn set_layout(&mut self, layout: crate::presets::PresetLayout) {
        self.layout = layout;
        self.revision += 1;
    }
    /// Toggles `id` in favorites, bumping `revision`, and returns whether it is now favorited.
    pub(in crate::app) fn toggle_favorite(&mut self, id: String) -> bool {
        let added = if self.favorites.remove(&id) {
            false
        } else {
            self.favorites.insert(id);
            true
        };
        self.revision += 1;
        added
    }
    /// Removes `id` from favorites if present, bumping `revision` when removed.
    pub(in crate::app) fn remove_favorite(&mut self, id: &str) -> bool {
        if self.favorites.remove(id) {
            self.revision += 1;
            true
        } else {
            false
        }
    }
    /// Renames `old` to `new` in favorites if present, bumping `revision` when changed.
    pub(in crate::app) fn rename_favorite(&mut self, old: &str, new: String) -> bool {
        if self.favorites.remove(old) {
            self.favorites.insert(new);
            self.revision += 1;
            true
        } else {
            false
        }
    }
    /// Renames `old` to `new` in `layout.hidden` if present, bumping `revision` when changed.
    pub(in crate::app) fn rename_hidden(&mut self, old: &str, new: String) -> bool {
        if self.layout.hidden.remove(old) {
            self.layout.hidden.insert(new);
            self.revision += 1;
            true
        } else {
            false
        }
    }
    #[cfg(test)]
    pub(in crate::app) fn insert_favorite_for_test(&mut self, id: String) {
        self.favorites.insert(id);
        self.revision += 1;
    }
    #[cfg(test)]
    pub(in crate::app) fn extend_favorites_for_test(
        &mut self,
        ids: impl IntoIterator<Item = String>,
    ) {
        self.favorites.extend(ids);
        self.revision += 1;
    }
    #[cfg(test)]
    pub(in crate::app) fn set_issues_for_test(&mut self, issues: Vec<Option<String>>) {
        self.issues = issues;
        self.revision += 1;
    }
    #[cfg(test)]
    pub(in crate::app) fn set_issue_for_test(&mut self, i: usize, issue: Option<String>) {
        self.issues[i] = issue;
        self.revision += 1;
    }
    /// Starts counting a new library scan.
    pub(in crate::app) fn next_scan(&mut self) -> u64 {
        self.scans += 1;
        self.scans
    }
    /// Whether `scan` is the latest one started.
    pub(in crate::app) fn is_latest(&self, scan: u64) -> bool {
        scan == self.scans
    }
    /// Clears per-document compatibility, hover, preview and Amount state.
    pub(crate) fn clear_document(&mut self) {
        self.revision += 1;
        self.issues.clear();
        self.substitutes.clear();
        self.selected.clear();
        self.preview = None;
        self.hover = None;
        self.amount = None;
    }
    /// The preset list for the current search and filters; see [`PresetList`].
    pub(in crate::app) fn preset_list(&mut self) -> Arc<Vec<PresetGroup>> {
        let list = match self.list.take() {
            Some(list) if list.shows(self) => list,
            _ => PresetList::build(self),
        };
        let groups = list.groups.clone();
        self.list = Some(list);
        groups
    }
}
