//! Export presets, listed on the Export dialog's left as tabs: an unsaved
//! `Custom` tab plus each saved preset in the data folder's `Export Presets`
//! (in the same JSON form `export.json` keeps the last export's). Clicking a
//! tab shows and edits its settings live on the right; unsaved edits to a
//! preset mark it dirty until saved or reverted, and exporting always uses
//! each tab's live settings. Ticking multiple tabs exports the photos once
//! with each, in turn, into a subfolder named after it.
use super::{Editor, Scope};
use crate::app::ui::design::{Tone, radius, size, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets;
use crate::export_settings::ExportSettings;
use eframe::egui;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

/// A tab in the Export dialog's left pane: the unsaved `Custom` settings or a
/// saved preset by name.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum TabId {
    #[default]
    Custom,
    Preset(String),
}

impl TabId {
    pub(super) fn preset_name(&self) -> Option<&str> {
        match self {
            Self::Custom => None,
            Self::Preset(name) => Some(name),
        }
    }
}

/// A queued export from `export_ticked`: `subfolder` is `Some` when multiple
/// tabs were checked so their outputs stay apart.
pub(super) struct QueuedExport {
    pub(super) subfolder: Option<String>,
    pub(super) settings: ExportSettings,
    pub(super) scope: Scope,
    /// Identifies all tabs queued by one `export_ticked` call so confirming or
    /// cancelling the extension-filter preflight applies to the whole batch.
    pub(super) group: u64,
    /// Extension filter host generation already confirmed for this group.
    pub(super) confirmed_filter_gen: Option<u64>,
}

/// Destination-relevant fields of `ExportSettings`, used to key the UI's
/// `shares_folder` preview cache so redraws don't rescan the filesystem.
#[derive(Clone, Debug, PartialEq)]
struct DestinationKey {
    destination: crate::export_settings::Destination,
    folder: Option<PathBuf>,
    subfolder: bool,
    subfolder_name: String,
}

impl DestinationKey {
    fn of(s: &ExportSettings) -> Self {
        Self {
            destination: s.destination,
            folder: s.folder.clone(),
            subfolder: s.subfolder,
            subfolder_name: s.subfolder_name.clone(),
        }
    }
}

/// What [`ExportPresets::shares_folder`]'s answer depends on, short of the
/// folders themselves.
#[derive(PartialEq)]
struct SharesKey {
    sources_len: usize,
    sources_hash: u64,
    ticked: BTreeSet<TabId>,
    draft_dest: DestinationKey,
}

struct SharesCache {
    key: SharesKey,
    shares: bool,
}

/// The Export dialog's presets and tab state.
pub(super) struct ExportPresets {
    /// The folder their files are in.
    pub(super) dir: PathBuf,
    /// Their names, as listed.
    pub(super) names: Vec<String>,
    /// Each name's file, whatever case its extension has.
    paths: HashMap<String, PathBuf>,
    /// Tabs checked to export with.
    pub(super) ticked: BTreeSet<TabId>,
    /// The tab currently shown and edited in `Exports::draft`.
    pub(super) active: TabId,
    /// `Custom`'s settings while a saved preset tab is active.
    custom: Option<ExportSettings>,
    /// Each loaded or saved preset's on-disk settings, to tell when it has
    /// unsaved edits.
    saved: HashMap<String, ExportSettings>,
    /// Unsaved in-memory edits for inactive preset tabs.
    edits: HashMap<String, ExportSettings>,
    /// Name being typed for New Preset.
    pub(super) naming: Option<String>,
    /// New Preset was just clicked: its field takes the focus once.
    focus_name: bool,
    /// Inline rename / save-from-Custom in progress: `(tab, typed_name)`.
    pub(super) renaming: Option<(TabId, String)>,
    /// Rename just started: its field takes the focus once.
    focus_rename: bool,
    /// When multiple checked tabs target the same folder, put each in its own
    /// named subfolder so outputs don't collide.
    pub(super) batch_subfolders: bool,
    /// Cached result of `shares_folder` for the dialog footer, invalidated on
    /// tab/preset/destination/scope changes so redraws avoid filesystem scans.
    shares_cache: Option<SharesCache>,
    /// The checked tabs still to export with, each with the photos it exports.
    pub(super) later: VecDeque<QueuedExport>,
    /// Monotonic id assigned to each `export_ticked` group.
    next_group: u64,
}

impl Default for ExportPresets {
    fn default() -> Self {
        Self {
            dir: PathBuf::new(),
            names: Vec::new(),
            paths: HashMap::new(),
            ticked: [TabId::Custom].into(),
            active: TabId::Custom,
            custom: None,
            saved: HashMap::new(),
            edits: HashMap::new(),
            naming: None,
            focus_name: false,
            renaming: None,
            focus_rename: false,
            batch_subfolders: true,
            shares_cache: None,
            later: VecDeque::new(),
            next_group: 0,
        }
    }
}

/// Where the presets are kept: `Export Presets` in the data folder.
pub(super) fn folder() -> PathBuf {
    crate::environment::data_dir().join("Export Presets")
}

/// `name` trimmed, if a preset's file, and a batch's folder, can be called
/// it on every system: no path or Windows-forbidden characters, no leading
/// or trailing dot, no Windows device name.
pub(super) fn valid_name(name: &str) -> Result<&str, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        Err("Type a name for the preset")
    } else if name.starts_with('.')
        || name.ends_with('.')
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
    {
        Err("A preset's name can't start or end with . or have / \\ : * ? \" < > |")
    } else if name.chars().count() > 120 || name.len() > 240 {
        Err("A preset's name can be 120 characters at most")
    } else if crate::export_settings::reserved(name.split('.').next().unwrap_or(name)) {
        Err("A preset can't be named as a Windows device (CON, NUL, COM1…)")
    } else {
        Ok(name)
    }
}

/// `settings` as a batch exports them: into a folder named after the preset,
/// inside the subfolder it names, so presets that share a folder keep their
/// files apart.
pub(super) fn in_own_folder(mut settings: ExportSettings, name: &str) -> ExportSettings {
    let within = settings.subfolder_name.trim();
    settings.subfolder_name = if settings.subfolder && !within.is_empty() {
        format!("{within}/{name}")
    } else {
        name.to_string()
    };
    settings.subfolder = true;
    settings
}

/// Why `settings` can't be exported with its watermark from `marks`: it
/// names none there, or a graphic one whose image has gone.
pub(super) fn watermark_problem(
    settings: &ExportSettings,
    marks: &crate::watermark::Watermarks,
) -> Option<String> {
    if !settings.watermark {
        return None;
    }
    let name = &settings.watermark_name;
    match marks.named(name) {
        None => Some(format!("watermark not found: {name}")),
        Some(w) if w.image_missing(marks) => Some(format!("watermark image not found: {name}")),
        Some(_) => None,
    }
}

/// The height of the sidebar's buttons and name field.
const BUTTON: f32 = size::FIELD;

/// A quiet button filling half the column's width, its label centred.
fn half(ui: &mut egui::Ui, label: &str, tip: &str) -> bool {
    let size = egui::vec2(ui.available_width(), BUTTON);
    ui.add_sized(
        size,
        egui::Button::new(label).wrap_mode(egui::TextWrapMode::Truncate),
    )
    .on_hover_text(tip)
    .clicked()
}

impl ExportPresets {
    /// Display label for `tab`: `"Custom"` for the built-in tab, or a
    /// disambiguated `"Custom (Unsaved)"` when a saved preset is also named
    /// `Custom` (case-insensitively).
    pub(super) fn tab_label(&self, tab: &TabId) -> String {
        match tab {
            TabId::Preset(name) => name.clone(),
            TabId::Custom => {
                let taken =
                    |candidate: &str| self.names.iter().any(|n| n.eq_ignore_ascii_case(candidate));
                if !taken("Custom") {
                    "Custom".to_string()
                } else if !taken("Custom (Unsaved)") {
                    "Custom (Unsaved)".to_string()
                } else {
                    (2..)
                        .map(|i| format!("Custom (Unsaved {i})"))
                        .find(|c| !taken(c))
                        .unwrap_or_else(|| "Custom (Unsaved)".to_string())
                }
            }
        }
    }
    /// The presets in `dir`, as the dialog opens: `Custom` active and checked.
    pub(super) fn open(&mut self, dir: PathBuf) {
        self.dir = dir;
        self.ticked.clear();
        self.ticked.insert(TabId::Custom);
        self.active = TabId::Custom;
        self.custom = None;
        self.saved.clear();
        self.edits.clear();
        self.naming = None;
        self.renaming = None;
        self.shares_cache = None;
        self.reload(None);
    }
    fn reload(&mut self, draft: Option<&mut ExportSettings>) {
        self.shares_cache = None;
        let mut found: Vec<(String, PathBuf)> = match std::fs::read_dir(&self.dir) {
            Ok(d) => d
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter_map(|e| {
                    let path = e.path();
                    let stem = path.file_stem()?.to_str()?.to_string();
                    // Only files Save could have named, whatever the
                    // extension's case, so none escapes its folder.
                    (path.extension()?.eq_ignore_ascii_case("json")
                        && valid_name(&stem) == Ok(stem.as_str()))
                    .then_some((stem, path))
                })
                .collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            // Preserve the in-memory list and tab state when enumeration fails
            // (for example, a directory that is writable but not readable).
            Err(_) => return,
        };
        found.sort_by(|a, b| {
            a.0.to_lowercase()
                .cmp(&b.0.to_lowercase())
                .then(a.1.cmp(&b.1))
        });
        // One preset a name, case aside: a folder on a case-sensitive disk
        // can hold `Web.json` and `web.JSON`.
        found.dedup_by(|b, a| a.0.to_lowercase() == b.0.to_lowercase());
        self.names = found.iter().map(|(n, _)| n.clone()).collect();
        self.paths = found.into_iter().collect();
        let names = &self.names;
        self.ticked.retain(|tab| match tab {
            TabId::Custom => true,
            TabId::Preset(n) => names.contains(n),
        });
        self.saved.retain(|n, _| names.contains(n));
        self.edits.retain(|n, _| names.contains(n));
        if let TabId::Preset(n) = &self.active
            && !names.contains(n)
        {
            self.active = TabId::Custom;
            if let Some(draft) = draft
                && let Some(custom) = self.custom.clone()
            {
                *draft = custom;
            }
        }
        if let Some((TabId::Preset(orig), _)) = &self.renaming
            && !names.contains(orig)
        {
            self.renaming = None;
        }
    }
    /// Preset `name`'s file: the one listed, or a new `name.json`.
    fn path(&self, name: &str) -> PathBuf {
        self.paths
            .get(name)
            .cloned()
            .unwrap_or_else(|| self.dir.join(format!("{name}.json")))
    }
    /// Preset `name`'s settings from disk; `None` when its file can't be read.
    pub(super) fn load(&self, name: &str) -> Option<ExportSettings> {
        ExportSettings::load_from(&self.path(name))
    }
    /// Whether preset `name` has unsaved in-memory edits relative to disk.
    pub(super) fn is_dirty(&self, name: &str, draft: &ExportSettings) -> bool {
        if self.active.preset_name() == Some(name) {
            self.saved.get(name).is_some_and(|base| base != draft)
        } else {
            self.edits
                .get(name)
                .is_some_and(|edited| self.saved.get(name).is_none_or(|base| base != edited))
        }
    }
    /// Live settings for `tab`: the active tab's `draft`, an inactive tab's
    /// in-memory edits if any, or the preset's saved file on disk.
    pub(super) fn live_settings(
        &self,
        tab: &TabId,
        draft: &ExportSettings,
    ) -> Option<ExportSettings> {
        if &self.active == tab {
            return Some(draft.clone());
        }
        match tab {
            TabId::Custom => self.custom.clone(),
            TabId::Preset(name) => self
                .edits
                .get(name)
                .cloned()
                .or_else(|| self.saved.get(name).cloned())
                .or_else(|| self.load(name)),
        }
    }
    /// Like [`Self::live_settings`], caching any preset loaded from disk into
    /// `self.saved` so UI redraws don't re-read and re-parse JSON every frame.
    pub(super) fn live_settings_cached(
        &mut self,
        tab: &TabId,
        draft: &ExportSettings,
    ) -> Option<ExportSettings> {
        if &self.active == tab {
            return Some(draft.clone());
        }
        match tab {
            TabId::Custom => self.custom.clone(),
            TabId::Preset(name) => {
                if let Some(edited) = self.edits.get(name) {
                    return Some(edited.clone());
                }
                if let Some(base) = self.saved.get(name) {
                    return Some(base.clone());
                }
                let loaded = self.load(name)?;
                self.saved.insert(name.clone(), loaded.clone());
                Some(loaded)
            }
        }
    }
    /// Switches the active tab to `target`, preserving the outgoing tab's
    /// live edits in memory and loading `target`'s live settings into `draft`.
    pub(super) fn switch_to(
        &mut self,
        target: TabId,
        draft: &mut ExportSettings,
    ) -> Result<(), String> {
        if self.active == target {
            return Ok(());
        }
        let next = match &target {
            TabId::Custom => self.custom.clone().unwrap_or_else(|| draft.clone()),
            TabId::Preset(name) => {
                if let Some(edited) = self.edits.get(name) {
                    edited.clone()
                } else if let Some(base) = self.saved.get(name) {
                    base.clone()
                } else {
                    let loaded = self
                        .load(name)
                        .ok_or_else(|| format!("Export preset “{name}” can't be read"))?;
                    self.saved.insert(name.clone(), loaded.clone());
                    loaded
                }
            }
        };
        match &self.active {
            TabId::Custom => {
                self.custom = Some(draft.clone());
            }
            TabId::Preset(current) => {
                if self.saved.get(current).is_some_and(|base| base == draft) {
                    self.edits.remove(current);
                } else {
                    self.edits.insert(current.clone(), draft.clone());
                }
            }
        }
        if let TabId::Preset(name) = &target {
            self.edits.remove(name);
        }
        // In single-export mode (at most one tab checked), switching tabs
        // moves the check mark along so what is shown is what exports.
        if self.ticked.len() <= 1 {
            self.ticked.clear();
            self.ticked.insert(target.clone());
        }
        self.active = target;
        *draft = next;
        self.shares_cache = None;
        Ok(())
    }
    /// Saves `settings` as preset `name`, over one of that name, and marks it
    /// clean without switching tabs if another tab is active.
    pub(super) fn save(&mut self, name: &str, settings: &ExportSettings) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let path = self.path(name);
        if let Err(e) = settings.save_to(&path) {
            // The file may have been replaced before the folder failed to
            // sync: Revert and the modified dot compare with what is there.
            // One that can't be read keeps the last baseline, so the tab stays
            // modified and Update can be tried again.
            if let Some(base) = ExportSettings::load_from(&path) {
                self.saved.insert(name.to_string(), base);
            }
            return Err(e);
        }
        self.saved.insert(name.to_string(), settings.clone());
        self.edits.remove(name);
        self.paths.insert(name.to_string(), path);
        if !self.names.iter().any(|n| n == name) {
            self.names.push(name.to_string());
            self.names.sort_by_key(|a| a.to_lowercase());
        }
        self.reload(None);
        Ok(())
    }
    /// Saves `settings` under a new preset `name` and activates that preset
    /// tab (like Save As in a text editor). In single-export mode the check
    /// mark moves to the new preset; in batch mode it transfers from `Custom`
    /// if `Custom` was active and checked.
    pub(super) fn save_as(&mut self, name: &str, settings: &ExportSettings) -> anyhow::Result<()> {
        let source = self.active.clone();
        let mut draft = settings.clone();
        self.save_as_from(&source, name, settings, &mut draft)
    }
    /// Saves `settings` (from `source`, which may be inactive — e.g. double-
    /// clicking `Custom` while a saved preset is active) under `name` and
    /// activates the new preset tab, preserving the outgoing active tab's
    /// live `draft` and loading `settings` into `draft`.
    pub(super) fn save_as_from(
        &mut self,
        source: &TabId,
        name: &str,
        settings: &ExportSettings,
        draft: &mut ExportSettings,
    ) -> anyhow::Result<()> {
        let prev = self.active.clone();
        self.save(name, settings)?;
        let target = TabId::Preset(name.to_string());
        match &prev {
            TabId::Custom => {
                self.custom = Some(draft.clone());
            }
            TabId::Preset(current) if current.to_lowercase() != name.to_lowercase() => {
                if self.saved.get(current).is_some_and(|base| base == draft) {
                    self.edits.remove(current);
                } else {
                    self.edits.insert(current.clone(), draft.clone());
                }
            }
            TabId::Preset(_) => {}
        }
        if self.ticked.len() <= 1 {
            self.ticked.clear();
            self.ticked.insert(target.clone());
        } else if *source == TabId::Custom && self.ticked.remove(&TabId::Custom) {
            self.ticked.insert(target.clone());
        }
        self.active = target;
        *draft = settings.clone();
        self.shares_cache = None;
        Ok(())
    }
    /// Reverts preset `name` to its saved on-disk settings, clearing any
    /// unsaved edits. Returns `true` if the saved settings were restored.
    pub(super) fn revert(&mut self, name: &str, draft: &mut ExportSettings) -> bool {
        let Some(base) = self.saved.get(name).cloned().or_else(|| self.load(name)) else {
            return false;
        };
        self.saved.insert(name.to_string(), base.clone());
        self.edits.remove(name);
        if self.active.preset_name() == Some(name) {
            *draft = base;
        }
        self.shares_cache = None;
        true
    }
    /// Duplicates preset `name` (using its live settings) under a unique
    /// `"<name> Copy"` name, switches to the duplicate tab, and returns the
    /// new preset's name so the caller can immediately start inline renaming.
    pub(super) fn duplicate(
        &mut self,
        name: &str,
        draft: &mut ExportSettings,
    ) -> Result<String, String> {
        let settings = self
            .live_settings(&TabId::Preset(name.to_string()), draft)
            .ok_or_else(|| format!("Export preset “{name}” can't be read"))?;
        let copy = self.unique_copy_name(name);
        self.save(&copy, &settings)
            .map_err(|e| format!("Export preset not saved: {e:#}"))?;
        self.switch_to(TabId::Preset(copy.clone()), draft)?;
        Ok(copy)
    }
    /// Whether the preset folder has a file the list would show as `name`,
    /// whatever the case of its name or extension, as [`Self::reload`] reads
    /// them: one added since the list was read, or `web.JSON` beside a new
    /// `Web.json` on a case-sensitive volume.
    pub(super) fn file_named(&self, name: &str) -> bool {
        if self.dir.join(format!("{name}.json")).exists() {
            return true;
        }
        let name = name.to_lowercase();
        std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .any(|p| {
                p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                    && p.file_stem()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| s.to_lowercase() == name)
            })
    }
    fn unique_copy_name(&self, base: &str) -> String {
        let taken = |candidate: &str| {
            self.names
                .iter()
                .any(|n| n.to_lowercase() == candidate.to_lowercase())
                || self.file_named(candidate)
        };
        for i in 1u32.. {
            let suffix = if i == 1 {
                " Copy".to_string()
            } else {
                format!(" Copy {i}")
            };
            let max_chars = 120usize.saturating_sub(suffix.chars().count());
            let max_bytes = 240usize.saturating_sub(suffix.len());
            let mut prefix = String::new();
            for ch in base.chars().take(max_chars) {
                if prefix.len() + ch.len_utf8() > max_bytes {
                    break;
                }
                prefix.push(ch);
            }
            let prefix = prefix.trim_end_matches([' ', '.']);
            let candidate = format!("{prefix}{suffix}").trim().to_string();
            if valid_name(&candidate) == Ok(candidate.as_str()) && !taken(&candidate) {
                return candidate;
            }
        }
        unreachable!()
    }
    /// Whether renaming `from` to `to` would collide with another existing
    /// preset (including a different file differing only in case on a
    /// case-sensitive filesystem).
    pub(super) fn rename_conflicts(&self, from: &str, to: &str) -> bool {
        if from == to {
            return false;
        }
        if to.to_lowercase() != from.to_lowercase()
            && self
                .names
                .iter()
                .any(|n| n.to_lowercase() == to.to_lowercase())
        {
            return true;
        }
        let old_path = self.path(from);
        let ext = old_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("json");
        let new_path = self.dir.join(format!("{to}.{ext}"));
        if std::fs::symlink_metadata(&new_path).is_ok() && !same_file(&old_path, &new_path) {
            return true;
        }
        if ext != "json" {
            let json_path = self.dir.join(format!("{to}.json"));
            if std::fs::symlink_metadata(&json_path).is_ok() && !same_file(&old_path, &json_path) {
                return true;
            }
        }
        // Any other file the list would show as `to`, whatever the case of
        // its name or extension: on a case-sensitive volume `web.JSON` would
        // become the preset after the rename, and Update would overwrite it.
        let to = to.to_lowercase();
        std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .any(|p| {
                p.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                    && p.file_stem()
                        .and_then(|s| s.to_str())
                        .is_some_and(|s| s.to_lowercase() == to)
                    // The preset's own entry, not another one linked to the
                    // same file: on a case-sensitive volume `web.json` can be a
                    // hard link to `Web.json`, and renaming onto it leaves both.
                    && p.file_name() != old_path.file_name()
            })
    }
    /// Renames preset `from` to `to`, keeping its saved baseline, any unsaved
    /// in-memory edits, active state, and checked state intact.
    pub(super) fn rename(&mut self, from: &str, to: &str) -> anyhow::Result<()> {
        if from == to {
            return Ok(());
        }
        if self.rename_conflicts(from, to) {
            anyhow::bail!("A preset is already named “{to}”");
        }
        let old_path = self.path(from);
        let ext = old_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("json");
        let new_path = self.dir.join(format!("{to}.{ext}"));
        std::fs::rename(&old_path, &new_path)?;
        self.paths.remove(from);
        self.paths.insert(to.to_string(), new_path);
        if let Some(slot) = self.names.iter_mut().find(|n| n.as_str() == from) {
            *slot = to.to_string();
            self.names.sort_by_key(|a| a.to_lowercase());
        }
        if let Some(base) = self.saved.remove(from) {
            self.saved.insert(to.to_string(), base);
        }
        if let Some(edited) = self.edits.remove(from) {
            self.edits.insert(to.to_string(), edited);
        }
        if self.ticked.remove(&TabId::Preset(from.to_string())) {
            self.ticked.insert(TabId::Preset(to.to_string()));
        }
        if self.active == TabId::Preset(from.to_string()) {
            self.active = TabId::Preset(to.to_string());
        }
        self.reload(None);
        Ok(())
    }
    /// Deletes preset `name`'s file, and any other of its name in another
    /// case, which the list showed as the same preset. If `name` was the
    /// active tab, restores `Custom`'s saved draft into `draft`.
    pub(super) fn remove(&mut self, name: &str, draft: &mut ExportSettings) -> anyhow::Result<()> {
        let alike = |p: &std::path::Path| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                && p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.to_lowercase() == name.to_lowercase())
        };
        // Each such file there now, so a Remove stopped half way can be
        // tried again; the list follows what is left either way.
        let removed = std::fs::read_dir(&self.dir)
            .map_err(anyhow::Error::from)
            .and_then(|d| {
                for entry in d.flatten() {
                    if entry.file_type().is_ok_and(|t| t.is_file()) && alike(&entry.path()) {
                        std::fs::remove_file(entry.path())?;
                    }
                }
                Ok(())
            });
        let was_active = self.active.preset_name() == Some(name);
        self.reload(Some(draft));
        if was_active && self.active == TabId::Custom && self.ticked.is_empty() {
            self.ticked.insert(TabId::Custom);
        }
        removed
    }
    /// Checked tabs in display order: `Custom` first (if checked), then saved
    /// presets as listed.
    pub(super) fn ordered_ticked(&self) -> Vec<TabId> {
        let mut out = Vec::with_capacity(self.ticked.len());
        if self.ticked.contains(&TabId::Custom) {
            out.push(TabId::Custom);
        }
        for name in &self.names {
            let tab = TabId::Preset(name.clone());
            if self.ticked.contains(&tab) {
                out.push(tab);
            }
        }
        out
    }
    /// Cached preview of [`Self::shares_folder`] for the dialog footer, so
    /// redraws don't rescan every destination folder on every frame. Confirmation
    /// in `export_ticked` always calls [`Self::shares_folder`] directly.
    pub(super) fn shares_folder_cached(
        &mut self,
        photos: &[super::Chosen],
        draft: &ExportSettings,
    ) -> bool {
        if self.ticked.len() <= 1 {
            return false;
        }
        let key = self.shares_key(photos, draft);
        if let Some(cache) = &self.shares_cache
            && cache.key == key
        {
            return cache.shares;
        }
        let shares = self.shares_folder(photos.iter().map(|p| p.source.as_path()), draft);
        self.shares_cache = Some(SharesCache { key, shares });
        shares
    }
    /// Records `shares`, the answer found at confirmation, and whether it
    /// differs from the one the footer last showed for the same photos, tabs
    /// and folders: a symlink changed since then can change it.
    fn shown_shares_differ(
        &mut self,
        photos: &[super::Chosen],
        draft: &ExportSettings,
        shares: bool,
    ) -> bool {
        let key = self.shares_key(photos, draft);
        match &mut self.shares_cache {
            Some(cache) if cache.key == key && cache.shares != shares => {
                cache.shares = shares;
                true
            }
            _ => false,
        }
    }
    fn shares_key(&self, photos: &[super::Chosen], draft: &ExportSettings) -> SharesKey {
        let mut hasher = DefaultHasher::new();
        for p in photos {
            p.source.parent().unwrap_or(&p.source).hash(&mut hasher);
        }
        SharesKey {
            sources_len: photos.len(),
            sources_hash: hasher.finish(),
            ticked: self.ticked.clone(),
            draft_dest: DestinationKey::of(draft),
        }
    }
    /// Whether two or more checked tabs resolve to the same destination folder
    /// for any photo in `sources`. Comparison is case-folded so nonexistent
    /// destinations that differ only in case are still separated on
    /// case-insensitive volumes.
    pub(super) fn shares_folder<'a>(
        &self,
        sources: impl IntoIterator<Item = &'a std::path::Path>,
        draft: &ExportSettings,
    ) -> bool {
        if self.ticked.len() <= 1 {
            return false;
        }
        let tabs: Vec<ExportSettings> = self
            .ordered_ticked()
            .into_iter()
            .filter_map(|tab| self.live_settings(&tab, draft))
            .collect();
        if tabs.len() <= 1 {
            return false;
        }
        // Deduplicate by source folder so large selections don't re-check
        // identical parent directories.
        let mut source_samples: Vec<&std::path::Path> = Vec::new();
        let mut seen_parents = std::collections::HashSet::new();
        for src in sources {
            if seen_parents.insert(src.parent().unwrap_or(src)) {
                source_samples.push(src);
            }
        }
        if source_samples.is_empty() {
            source_samples.push(std::path::Path::new(""));
        }
        let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for src in source_samples {
            for (tab_idx, settings) in tabs.iter().enumerate() {
                let Some(target) =
                    settings.target(src, &Editor::user_folders(settings.destination))
                else {
                    continue;
                };
                if let Some(folder) = target.parent() {
                    let norm = crate::export::batch::folder_key(folder);
                    match seen.entry(norm) {
                        std::collections::hash_map::Entry::Occupied(e) if *e.get() != tab_idx => {
                            return true;
                        }
                        std::collections::hash_map::Entry::Vacant(e) => {
                            e.insert(tab_idx);
                        }
                        std::collections::hash_map::Entry::Occupied(_) => {}
                    }
                }
            }
        }
        false
    }
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
            (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(ca), Ok(cb)) => ca == cb,
            _ => false,
        }
    }
}

impl Editor {
    /// The dialog's left vertical-tab sidebar: `Custom` and the saved presets,
    /// each with a checkbox to include it in export. When the active saved
    /// preset has unsaved edits, quiet Update / Revert actions appear directly
    /// inside its tab; New Preset / Delete live quietly at the foot.
    pub(super) fn presets_column(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        // Before the list draws: a preset's menu that Escape closes this
        // frame is still open here, so Escape is the menu's alone.
        let popup_open = egui::Popup::is_any_open(ui.ctx());
        let pane = ui.max_rect();
        // The pane extends 1px across the vertical divider so the active tab
        // can attach flush to the right-hand settings pane; footer controls
        // stay inset by 8px from the divider.
        let inner_right = pane.right() - 9.;
        let buttons = egui::Rect::from_min_max(
            egui::pos2(pane.left(), pane.bottom() - BUTTON),
            egui::pos2(inner_right, pane.bottom()),
        );
        let name_field = egui::Rect::from_min_max(
            egui::pos2(pane.left(), buttons.top() - space::S - BUTTON),
            egui::pos2(inner_right, buttons.top() - space::S),
        );
        let footer_top = if self.exports.presets.naming.is_some() {
            name_field.top()
        } else {
            buttons.top()
        };
        let sep_y = footer_top - space::M;
        // Match `section()`'s top spacing so the first tab aligns with Export Location.
        ui.add_space(space::S);
        let list_height = (sep_y - space::S - ui.cursor().top()).max(0.);
        egui::ScrollArea::vertical()
            .id_salt("export-presets")
            .max_height(list_height)
            .min_scrolled_height(list_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                self.tab_row(ui, &TabId::Custom, popup_open);
                if self.exports.presets.names.is_empty() {
                    ui.add_space(space::M);
                    egui::Frame::new()
                        .inner_margin(egui::Margin {
                            left: space::M as i8,
                            right: (space::M + 9.) as i8,
                            top: 0,
                            bottom: 0,
                        })
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(
                                        "Save presets to reuse or batch-export settings",
                                    )
                                    .size(text::SMALL)
                                    .color(palette.tone(Tone::MUTED)),
                                )
                                .wrap(),
                            );
                        });
                } else {
                    ui.add_space(space::L);
                    ui.horizontal(|ui| {
                        ui.add_space(space::M);
                        ui.label(
                            egui::RichText::new("PRESETS")
                                .size(text::SMALL)
                                .color(palette.tone(Tone::MUTED)),
                        );
                    });
                    ui.add_space(space::XS);
                    for name in self.exports.presets.names.clone() {
                        self.tab_row(ui, &TabId::Preset(name), popup_open);
                    }
                }
            });
        ui.painter().hline(
            pane.left() - 8.0..=pane.right() - 1.0,
            sep_y,
            egui::Stroke::new(1., palette.tone(Tone::RAISED)),
        );
        let mut foot = ui.new_child(egui::UiBuilder::new().max_rect(buttons));
        if let Some(mut typed) = self.exports.presets.naming.take() {
            let field = ui.put(
                name_field,
                egui::TextEdit::singleline(&mut typed)
                    .hint_text("Preset name")
                    .vertical_align(egui::Align::Center),
            );
            widgets::named(field.clone(), "Preset name");
            if std::mem::take(&mut self.exports.presets.focus_name) {
                field.request_focus();
            }
            let mut keep = true;
            foot.columns(2, |c| {
                let enter = field.lost_focus() && c[0].input(|i| i.key_pressed(egui::Key::Enter));
                if half(
                    &mut c[0],
                    "Create",
                    "Create a new preset with these settings",
                ) || enter
                {
                    match valid_name(&typed) {
                        Err(why) => self.core.messages.warn(why),
                        Ok(name)
                            if self
                                .exports
                                .presets
                                .names
                                .iter()
                                .any(|n| n.to_lowercase() == name.to_lowercase()) =>
                        {
                            self.core.messages.warn(format!(
                                "A preset is named “{name}”: select it and click Update"
                            ))
                        }
                        // The disk's own answer too: one that folds case or
                        // Unicode forms finds a file the list names otherwise.
                        Ok(name) if self.exports.presets.file_named(name) => {
                            self.core.messages.warn(format!(
                                "A preset is named “{name}”: select it and click Update"
                            ))
                        }
                        Ok(name) => {
                            let name = name.to_string();
                            self.commit_send_to_drafts();
                            match self.exports.presets.save_as(&name, &self.exports.draft) {
                                Ok(()) => keep = false,
                                Err(e) => self
                                    .core
                                    .messages
                                    .fail(format!("Export preset not saved: {e:#}")),
                            }
                        }
                    }
                }
                // Escape is a menu's or a window's over the dialog while one is
                // open; else it is taken here, so the dialog doesn't close on it.
                let escape = !popup_open
                    && !egui::Popup::is_any_open(c[1].ctx())
                    && self.exports.watermark_editor.is_none()
                    && self.exports.name_editor.is_none()
                    && c[1].input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                if half(&mut c[1], "Cancel", "Don't create a new preset") || escape {
                    keep = false;
                }
            });
            if keep {
                self.exports.presets.naming = Some(typed);
            }
            return;
        }
        if half(
            &mut foot,
            "New Preset…",
            "Create a new preset from these settings",
        ) {
            self.exports.presets.renaming = None;
            self.exports.presets.naming = Some(String::new());
            self.exports.presets.focus_name = true;
        }
    }

    /// Switches the Export dialog to `target`, committing any in-progress
    /// Send To text fields first.
    pub(super) fn switch_export_tab(&mut self, target: TabId) {
        if self.exports.presets.active == target {
            return;
        }
        self.commit_send_to_drafts();
        match self
            .exports
            .presets
            .switch_to(target, &mut self.exports.draft)
        {
            Ok(()) => self.exports.option_form = Default::default(),
            Err(why) => self.core.messages.fail(why),
        }
    }

    /// Duplicates preset `name` and starts renaming the copy, which becomes
    /// the active tab. The tab it leaves, whichever preset was duplicated,
    /// keeps Send To's options still being typed, as on any tab switch.
    pub(super) fn duplicate_export_preset(&mut self, name: &str) {
        self.commit_send_to_drafts();
        match self
            .exports
            .presets
            .duplicate(name, &mut self.exports.draft)
        {
            Ok(copy) => {
                self.exports.option_form = Default::default();
                self.exports.presets.naming = None;
                self.exports.presets.renaming = Some((TabId::Preset(copy.clone()), copy));
                self.exports.presets.focus_rename = true;
            }
            Err(why) => self.core.messages.fail(why),
        }
    }

    /// Send To's options still being typed, into the settings shown, so a
    /// preset saved or exported from them has them.
    pub(super) fn commit_send_to_drafts(&mut self) {
        if let Some(key) = self.exports.draft.send_to.clone() {
            self.take_send_to_drafts(&key, true);
        }
    }

    fn remove_preset(&mut self, name: &str) {
        let was_active = self.exports.presets.active.preset_name() == Some(name);
        if let Err(e) = self.exports.presets.remove(name, &mut self.exports.draft) {
            self.core
                .messages
                .fail(format!("Export preset not removed: {e:#}"));
        }
        if was_active && self.exports.presets.active == TabId::Custom {
            self.exports.option_form = Default::default();
        }
    }

    /// A tab row: its checkbox to include it in export, and its name, which
    /// switches the right-hand settings pane to it when clicked; lit while
    /// active, with a dot and quiet inline Update / Revert buttons when a
    /// saved preset has unsaved edits.
    fn tab_row(&mut self, ui: &mut egui::Ui, tab: &TabId, popup_open: bool) {
        let palette = theme::palette(ui.ctx());
        let label = self.exports.presets.tab_label(tab);
        let dirty = tab
            .preset_name()
            .is_some_and(|n| self.exports.presets.is_dirty(n, &self.exports.draft));
        let active = &self.exports.presets.active == tab;
        let show_actions = active && dirty && tab.preset_name().is_some();
        let card_height = if show_actions { 60. } else { 28. };
        let (card, card_resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), card_height),
            egui::Sense::click(),
        );
        let rect =
            egui::Rect::from_min_max(card.min, egui::pos2(card.right() - 9., card.top() + 28.));
        if active {
            let tab_r = radius::CONTROL as u8;
            let corners = egui::CornerRadius {
                nw: tab_r,
                sw: tab_r,
                ne: 0,
                se: 0,
            };
            // Match the right-hand settings pane's surface and extend flush
            // over the vertical divider so the active tab attaches to it.
            ui.painter()
                .rect_filled(card, corners, palette.tone(Tone::CARD));
            let border = egui::Stroke::new(1., palette.tone(Tone::RAISED));
            ui.painter().hline(
                card.left() + 2.0..=card.right() - 1.,
                card.top() + 0.5,
                border,
            );
            ui.painter().hline(
                card.left() + 2.0..=card.right() - 1.,
                card.bottom() - 0.5,
                border,
            );
            let indicator = egui::Rect::from_min_max(
                egui::pos2(card.left(), card.top()),
                egui::pos2(card.left() + 3., card.bottom()),
            );
            ui.painter().rect_filled(
                indicator,
                egui::CornerRadius {
                    nw: tab_r,
                    sw: tab_r,
                    ne: 0,
                    se: 0,
                },
                palette.accent(),
            );
        } else if card_resp.hovered() {
            let hover_rect =
                egui::Rect::from_min_max(card.min, egui::pos2(card.right() - 9., card.bottom()));
            ui.painter()
                .rect_filled(hover_rect, radius::CONTROL, palette.tone(Tone::FIELD));
        }
        let mut ticked = self.exports.presets.ticked.contains(tab);
        let tick = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 16., rect.center().y),
            egui::vec2(16., 16.),
        );
        let tick = ui
            .scope(|ui| {
                // Keep an unchecked box clearly visible against the active tab highlight.
                if active && !ticked {
                    ui.visuals_mut().widgets.inactive.bg_fill = palette.tone(Tone::FIELD);
                    ui.visuals_mut().widgets.inactive.bg_stroke =
                        egui::Stroke::new(1., palette.tone(Tone::MUTED));
                }
                widgets::named(
                    ui.put(tick, egui::Checkbox::without_text(&mut ticked)),
                    &format!("Export with {label}"),
                )
            })
            .inner;
        if tick.changed() {
            if ticked {
                self.exports.presets.ticked.insert(tab.clone());
            } else {
                self.exports.presets.ticked.remove(tab);
            }
        }
        let renaming_this = self
            .exports
            .presets
            .renaming
            .as_ref()
            .is_some_and(|(t, _)| t == tab);
        let more_rect = egui::Rect::from_center_size(
            egui::pos2(rect.right() - 12., rect.center().y),
            egui::vec2(20., 20.),
        );
        let more_response = tab.preset_name().filter(|_| !renaming_this).map(|name| {
            ui.interact(
                more_rect,
                ui.make_persistent_id(("export-preset-more", name)),
                egui::Sense::click(),
            )
        });
        let menu_open = more_response.as_ref().is_some_and(|r| {
            egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(r))
        });
        let show_more = more_response
            .as_ref()
            .is_some_and(|r| card_resp.hovered() || r.hovered() || r.has_focus() || menu_open);
        let right_pad = if renaming_this {
            8.
        } else if tab.preset_name().is_some() {
            // Always reserve space for the hover `…` menu so neither the
            // truncated label nor the modified dot shifts on hover.
            if dirty { 36. } else { 24. }
        } else {
            8.
        };
        let text = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 30., rect.top()),
            egui::pos2(rect.right() - right_pad, rect.bottom()),
        );
        if renaming_this && let Some((target_tab, mut typed)) = self.exports.presets.renaming.take()
        {
            let edit_rect = text.shrink2(egui::vec2(0., 2.));
            let mut edit =
                egui::TextEdit::singleline(&mut typed).vertical_align(egui::Align::Center);
            if target_tab == TabId::Custom {
                edit = edit.hint_text("Preset name");
            }
            let field = ui.put(edit_rect, edit);
            widgets::named(
                field.clone(),
                if target_tab == TabId::Custom {
                    "Save as preset"
                } else {
                    "Rename preset"
                },
            );
            if std::mem::take(&mut self.exports.presets.focus_rename) {
                field.request_focus();
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), field.id) {
                    let len = typed.chars().count();
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::two(
                            egui::text::CCursor::new(0),
                            egui::text::CCursor::new(len),
                        )));
                    state.store(ui.ctx(), field.id);
                }
            }
            let escape = !popup_open
                && self.exports.watermark_editor.is_none()
                && self.exports.name_editor.is_none()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let commit = enter || field.lost_focus();
            let mut keep = true;
            if escape {
                keep = false;
            } else if commit {
                match &target_tab {
                    TabId::Custom => {
                        if typed.trim().is_empty() && !enter {
                            keep = false;
                        } else {
                            match valid_name(&typed) {
                                Err(why) => {
                                    if enter {
                                        self.core.messages.warn(why);
                                    } else {
                                        keep = false;
                                    }
                                }
                                Ok(name)
                                    if self
                                        .exports
                                        .presets
                                        .names
                                        .iter()
                                        .any(|n| n.to_lowercase() == name.to_lowercase())
                                        || self.exports.presets.file_named(name) =>
                                {
                                    self.core
                                        .messages
                                        .warn(format!("A preset is already named “{name}”"));
                                    if !enter {
                                        keep = false;
                                    }
                                }
                                Ok(name) => {
                                    let name = name.to_string();
                                    self.commit_send_to_drafts();
                                    if let Some(settings) = self
                                        .exports
                                        .presets
                                        .live_settings(&TabId::Custom, &self.exports.draft)
                                    {
                                        match self.exports.presets.save_as_from(
                                            &TabId::Custom,
                                            &name,
                                            &settings,
                                            &mut self.exports.draft,
                                        ) {
                                            Ok(()) => {
                                                if !active {
                                                    self.exports.option_form = Default::default();
                                                }
                                                keep = false;
                                            }
                                            Err(e) => {
                                                self.core.messages.fail(format!(
                                                    "Export preset not saved: {e:#}"
                                                ));
                                                keep = false;
                                            }
                                        }
                                    } else {
                                        keep = false;
                                    }
                                }
                            }
                        }
                    }
                    TabId::Preset(orig) => match valid_name(&typed) {
                        Err(why) => {
                            if enter {
                                self.core.messages.warn(why);
                            } else {
                                keep = false;
                            }
                        }
                        Ok(name) if name == orig => {
                            keep = false;
                        }
                        Ok(name) if self.exports.presets.rename_conflicts(orig, name) => {
                            self.core
                                .messages
                                .warn(format!("A preset is already named “{name}”"));
                            if !enter {
                                keep = false;
                            }
                        }
                        Ok(name) => {
                            let name = name.to_string();
                            let was_preset = self.exports.presets.active.preset_name().is_some();
                            match self.exports.presets.rename(orig, &name) {
                                Ok(()) => {
                                    if was_preset && self.exports.presets.active == TabId::Custom {
                                        if let Some(custom) = self.exports.presets.custom.clone() {
                                            self.exports.draft = custom;
                                        }
                                        self.exports.option_form = Default::default();
                                    }
                                    keep = false;
                                }
                                Err(e) => {
                                    self.core
                                        .messages
                                        .fail(format!("Export preset not renamed: {e:#}"));
                                    keep = false;
                                }
                            }
                        }
                    },
                }
            }
            if keep {
                self.exports.presets.renaming = Some((target_tab, typed));
            }
        } else {
            // Cut short with "…", so a long name doesn't pass for a whole one.
            let galley = egui::WidgetText::from(label.as_str()).into_galley(
                ui,
                Some(egui::TextWrapMode::Truncate),
                text.width().max(1.),
                egui::FontId::proportional(text::LABEL),
            );
            let text_end = text.left() + galley.size().x;
            ui.painter().galley(
                egui::pos2(text.left(), text.center().y - galley.size().y / 2.),
                galley,
                palette.tone(if active { Tone::STRONG } else { Tone::TEXT }),
            );
            if dirty {
                ui.painter().circle_filled(
                    egui::pos2(text_end + 6., rect.center().y),
                    3.,
                    egui::Color32::from_rgb(230, 170, 100),
                );
            }
            if show_more && let Some(more) = &more_response {
                if more.hovered() || menu_open {
                    ui.painter().rect_filled(
                        more_rect,
                        radius::CONTROL,
                        palette.tone(Tone::OUTLINE),
                    );
                }
                icons::paint_at(
                    ui.painter(),
                    Icon::More,
                    more_rect.center(),
                    14.,
                    palette.tone(if more.hovered() || menu_open {
                        Tone::STRONG
                    } else {
                        Tone::SECONDARY
                    }),
                );
            }
        }
        if show_actions && let Some(name) = tab.preset_name() {
            let actions_rect = egui::Rect::from_min_max(
                egui::pos2(card.left() + 30., card.top() + 30.),
                egui::pos2(card.right() - 16., card.bottom() - 8.),
            );
            let mut actions = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(actions_rect)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            actions.spacing_mut().item_spacing.x = space::S;
            let small_btn = |ui: &mut egui::Ui, text: &str, tip: &str| {
                ui.add(
                    egui::Button::new(egui::RichText::new(text).size(text::SMALL))
                        .fill(palette.tone(Tone::FIELD))
                        .stroke(egui::Stroke::new(1., egui::Color32::from_white_alpha(28)))
                        .min_size(egui::vec2(0., 22.)),
                )
                .on_hover_text(tip)
                .clicked()
            };
            if small_btn(
                &mut actions,
                "Update",
                "Update this preset with the current settings",
            ) {
                self.commit_send_to_drafts();
                match self.exports.presets.save(name, &self.exports.draft) {
                    Ok(()) => self
                        .core
                        .messages
                        .note(format!("Export preset “{name}” updated")),
                    Err(e) => self
                        .core
                        .messages
                        .fail(format!("Export preset not saved: {e:#}")),
                }
            }
            if small_btn(
                &mut actions,
                "Revert",
                "Discard unsaved changes to this preset",
            ) {
                self.exports.option_form = Default::default();
                self.exports.presets.revert(name, &mut self.exports.draft);
            }
        }
        let tip = if dirty {
            format!("{label} (modified)")
        } else {
            label.clone()
        };
        let row = card_resp.on_hover_text(tip);
        row.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label.as_str())
        });
        let mut more_clicked = false;
        if let Some(name) = tab.preset_name() {
            enum PresetAction {
                Rename,
                Duplicate,
                Delete,
            }
            let mut action = None;
            let mut menu = |ui: &mut egui::Ui| {
                widgets::menu_width(ui, 136.);
                ui.spacing_mut().item_spacing.y = 0.;
                if widgets::menu_item(ui, "Rename", "", true, false) {
                    action = Some(PresetAction::Rename);
                    ui.close();
                }
                if widgets::menu_item(ui, "Duplicate", "", true, false) {
                    action = Some(PresetAction::Duplicate);
                    ui.close();
                }
                widgets::menu_separator(ui);
                if widgets::menu_item(ui, "Delete", "", true, false) {
                    action = Some(PresetAction::Delete);
                    ui.close();
                }
            };
            if let Some(more) = more_response {
                let more = more.on_hover_text("Preset options");
                more.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        true,
                        format!("{name} options"),
                    )
                });
                more_clicked = more.clicked();
                egui::Popup::menu(&more).show(&mut menu);
            }
            widgets::context_menu(&row, &mut menu);
            match action {
                Some(PresetAction::Rename) => {
                    self.exports.presets.naming = None;
                    self.exports.presets.renaming =
                        Some((TabId::Preset(name.to_string()), name.to_string()));
                    self.exports.presets.focus_rename = true;
                }
                Some(PresetAction::Duplicate) => self.duplicate_export_preset(name),
                Some(PresetAction::Delete) => {
                    self.remove_preset(name);
                }
                None => {}
            }
        }
        if !more_clicked {
            if row.double_clicked() {
                self.exports.presets.naming = None;
                let initial = tab.preset_name().unwrap_or_default().to_string();
                self.exports.presets.renaming = Some((tab.clone(), initial));
                self.exports.presets.focus_rename = true;
            } else if row.clicked() && !renaming_this {
                self.switch_export_tab(tab.clone());
            }
        }
    }

    /// Export with the checked tabs: each tab's live settings are read and
    /// validated first, so nothing is exported when one can't be; then
    /// exported in turn. When multiple tabs are checked, each writes into a
    /// subfolder named after it so their files stay apart.
    pub(super) fn export_ticked(&mut self) -> Result<(), String> {
        self.commit_send_to_drafts();
        let ordered = self.exports.presets.ordered_ticked();
        let source = self
            .exports
            .scope
            .photos
            .first()
            .map(|p| p.source.clone())
            .unwrap_or_default();
        let shares = ordered.len() > 1
            && self.exports.presets.shares_folder(
                self.exports.scope.photos.iter().map(|p| p.source.as_path()),
                &self.exports.draft,
            );
        // The footer offered the subfolder choice from its last look at the
        // folders. A symlink changed since can change the answer: show it,
        // and let the user choose again rather than export unasked.
        if ordered.len() > 1
            && self.exports.presets.shown_shares_differ(
                &self.exports.scope.photos,
                &self.exports.draft,
                shares,
            )
        {
            return Err(
                "The checked exports' folders have changed: check the subfolder \
                 choice below, then export again"
                    .to_string(),
            );
        }
        let use_subfolders = shares && self.exports.presets.batch_subfolders;
        let custom_folder = if use_subfolders && ordered.contains(&TabId::Custom) {
            let taken = |candidate: &str| {
                ordered
                    .iter()
                    .any(|t| matches!(t, TabId::Preset(n) if n.eq_ignore_ascii_case(candidate)))
            };
            if !taken("Custom") {
                "Custom".to_string()
            } else if !taken("Custom (Unsaved)") {
                "Custom (Unsaved)".to_string()
            } else {
                (2..)
                    .map(|i| format!("Custom (Unsaved {i})"))
                    .find(|c| !taken(c))
                    .unwrap_or_else(|| "Custom (Unsaved)".to_string())
            }
        } else {
            String::new()
        };
        let watermarks = self.watermarks();
        self.exports.presets.next_group = self.exports.presets.next_group.wrapping_add(1);
        let group = self.exports.presets.next_group;
        let mut later = VecDeque::new();
        for tab in ordered {
            let label = self.exports.presets.tab_label(&tab);
            let settings = self
                .exports
                .presets
                .live_settings(&tab, &self.exports.draft)
                .ok_or_else(|| format!("Export preset “{label}” can't be read"))?;
            if settings
                .target(&source, &Self::user_folders(settings.destination))
                .is_none()
            {
                return Err(format!(
                    "Export preset “{label}” has no folder to export to"
                ));
            }
            settings
                .check_output()
                .map_err(|e| format!("Export preset “{label}”: {e}"))?;
            // Checked here, before any tab starts, as rendering would stop
            // on it only once this tab's turn came.
            if let Some(why) = watermark_problem(&settings, &watermarks) {
                return Err(format!("Export preset “{label}”: {why}"));
            }
            let subfolder = use_subfolders.then(|| match &tab {
                TabId::Custom => custom_folder.clone(),
                TabId::Preset(name) => name.clone(),
            });
            later.push_back(QueuedExport {
                subfolder,
                settings,
                scope: self.exports.scope.clone(),
                group,
                confirmed_filter_gen: None,
            });
        }
        // After any batch still under way.
        self.exports.presets.later.extend(later);
        self.export_later();
        Ok(())
    }

    /// Starts the next checked tab's export once the one before has asked
    /// what it had to (existing files, names waiting for their files, the
    /// dialog reopened when they couldn't be read).
    pub(super) fn export_later(&mut self) {
        while !self.exports.dialog
            && self.exports.pending.is_none()
            && self.exports.waiting.is_none()
        {
            let Some(next) = self.exports.presets.later.pop_front() else {
                return;
            };
            let settings = match next.subfolder {
                Some(name) => {
                    // Export with Previous repeats the preset, not its folder
                    // for this batch.
                    self.exports.save_as = Some(next.settings.clone());
                    in_own_folder(next.settings, &name)
                }
                None => next.settings,
            };
            self.export_scope_with_group(
                next.scope,
                settings,
                Some(next.group),
                next.confirmed_filter_gen,
            );
        }
    }
}
