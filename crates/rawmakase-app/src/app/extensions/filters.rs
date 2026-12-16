//! Host extension filter registry, live compilation cache, export preflight, and
//! `FilterInstance` editing helpers shared by Develop, Masking, Library previews,
//! Presets thumbnails, and Export.
use super::host::Extension;
use crate::develop::filters::{FilterNotice, FilterNoticeKind, ResolvedFilters};
use crate::model::filters::{FilterInstance, FilterStage, MAX_GLOBAL_FILTERS, MAX_MASK_FILTERS};
use crate::model::masks::MaskGroup;
use crate::model::panels::{Panel, PanelState};
use crate::model::recipe::Recipe;
use rawmakase_extensions::protocol::manifest::{
    Filter as ManifestFilter, FilterScope, FilterStage as ManifestStage,
};
use rawmakase_filter_runtime::{CompiledFilter, ExtensionStatus, FilterRegistry};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::SystemTime;

/// Status of an extension's filter contribution as shown in Develop / Masking / Preferences.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilterExtensionState {
    Enabled,
    Disabled,
    Incompatible(String),
}

/// Metadata for one installed filter (used for picker entries and inspector UI).
#[derive(Clone, Debug)]
pub struct FilterDescriptor {
    pub extension_id: String,
    pub extension_name: String,
    pub spec: ManifestFilter,
    pub state: FilterExtensionState,
    pub compile_error: Option<String>,
}

impl FilterDescriptor {
    pub fn stage(&self) -> FilterStage {
        match self.spec.stage {
            ManifestStage::Display => FilterStage::Display,
            ManifestStage::Finish => FilterStage::Finish,
        }
    }
}

/// Summary of missing/incompatible/HDR-skipped/failed active filters across a batch
/// of photos queued for export, shown in the Export preflight warning dialog.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportFilterPreflight {
    pub affected_photos: usize,
    pub issues: Vec<String>,
    pub missing_extensions: Vec<String>,
}

impl ExportFilterPreflight {
    pub fn is_empty(&self) -> bool {
        self.affected_photos == 0
    }
}

type CacheKey = (String, String);

#[derive(Clone)]
struct CachedEntry {
    mtimes: (Option<SystemTime>, Option<SystemTime>),
    dir_str: String,
    extension_name: String,
    spec: ManifestFilter,
    compiled: Result<CompiledFilter, String>,
}

type ExtensionSignature = (
    String,
    bool,
    Option<String>,
    String,
    Vec<Option<SystemTime>>,
);

struct Inner {
    registry: FilterRegistry,
    statuses: HashMap<String, ExtensionStatus>,
    descriptors: BTreeMap<(String, String), FilterDescriptor>,
    cache: HashMap<CacheKey, CachedEntry>,
    /// Last synced snapshot fingerprint so redundant reloads don't bump `generation`.
    last_signature: Vec<ExtensionSignature>,
}

/// Thread-safe host owner of compiled extension filters, shared across Develop,
/// Library previews, Presets thumbnails, HDR workers, and Export.
#[derive(Clone)]
pub struct FilterHost {
    inner: Arc<RwLock<Inner>>,
    generation: Arc<AtomicU64>,
}

impl Default for FilterHost {
    fn default() -> Self {
        Self::new()
    }
}

impl FilterHost {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(RwLock::new(Inner {
                registry: FilterRegistry::new(),
                statuses: HashMap::new(),
                descriptors: BTreeMap::new(),
                cache: HashMap::new(),
                last_signature: Vec::new(),
            })),
            generation: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Monotonic counter incremented whenever installed/enabled/dev-reloaded filters or
    /// GPU-disabled digests change.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Synchronizes the compiled filter registry from `extensions`.
    ///
    /// Loads pure-data kernels from both enabled and disabled extensions (never starting
    /// any extension program), reuses unchanged compiled modules across reloads, and
    /// clears GPU-disable state automatically whenever a filter's `content_digest` changes.
    pub(crate) fn sync_from_extensions(&self, extensions: &[Extension]) -> bool {
        let mut sig = Vec::new();
        for ext in extensions {
            let mut times = Vec::with_capacity(ext.manifest.filters.len() * 2 + 1);
            times.push(file_mtime(
                &ext.dir.join(rawmakase_extensions::protocol::manifest::FILE),
            ));
            for f in &ext.manifest.filters {
                times.push(file_mtime(&ext.dir.join(&f.gpu)));
                times.push(file_mtime(&ext.dir.join(&f.cpu)));
            }
            sig.push((
                ext.id().to_owned(),
                ext.enabled(),
                ext.problem.clone(),
                ext.dir.to_string_lossy().into_owned(),
                times,
            ));
        }

        let mut guard = self.inner.write().unwrap_or_else(PoisonError::into_inner);
        let sig_changed = guard.last_signature != sig;
        let has_cached_error = guard.cache.values().any(|c| c.compiled.is_err());
        if !sig_changed && !has_cached_error {
            return false;
        }
        guard.last_signature = sig;
        let mut retried_changed = false;

        // `FilterRegistry::clear` keeps `gpu_disabled` keyed by content_digest, so unchanged
        // digests keep their GPU-disabled state while modified kernels get a new digest and
        // re-enable automatically!
        guard.registry.clear();
        guard.statuses.clear();
        let mut next_descriptors = BTreeMap::new();
        let mut live_keys = BTreeSet::new();

        for ext in extensions {
            let ext_id = ext.id().to_owned();
            let ext_name = ext.manifest.extension.name.clone();
            let dir_str = ext.dir.to_string_lossy().into_owned();
            let (rt_status, ui_state) = if let Some(ref prob) = ext.problem {
                (
                    ExtensionStatus::Incompatible {
                        extension_name: ext_name.clone(),
                        reason: prob.clone(),
                    },
                    FilterExtensionState::Incompatible(prob.clone()),
                )
            } else if ext.enabled() {
                (
                    ExtensionStatus::Enabled {
                        extension_name: ext_name.clone(),
                    },
                    FilterExtensionState::Enabled,
                )
            } else {
                (
                    ExtensionStatus::Disabled {
                        extension_name: ext_name.clone(),
                    },
                    FilterExtensionState::Disabled,
                )
            };
            guard.statuses.insert(ext_id.clone(), rt_status.clone());
            if ext.manifest.filters.is_empty() && ext.problem.is_none() {
                continue;
            }

            for spec in &ext.manifest.filters {
                let key = (ext_id.clone(), spec.id.clone());
                live_keys.insert(key.clone());
                let gpu_path = ext.dir.join(&spec.gpu);
                let cpu_path = ext.dir.join(&spec.cpu);
                let mt = (file_mtime(&gpu_path), file_mtime(&cpu_path));

                let compiled = if matches!(rt_status, ExtensionStatus::Incompatible { .. }) {
                    Err(ext.problem.clone().unwrap_or_default())
                } else {
                    let cached = guard
                        .cache
                        .get(&key)
                        .filter(|c| {
                            c.compiled.is_ok()
                                && c.dir_str == dir_str
                                && c.mtimes == mt
                                && c.extension_name == ext_name
                                && c.spec == *spec
                        })
                        .map(|c| c.compiled.clone());
                    match cached {
                        Some(res) => res,
                        None => {
                            let prev_err = guard
                                .cache
                                .get(&key)
                                .and_then(|c| c.compiled.as_ref().err())
                                .cloned();
                            let res =
                                CompiledFilter::load_from_dir(&ext_id, &ext_name, spec, &ext.dir)
                                    .map_err(|e| e.to_string());
                            if res.is_ok() || res.as_ref().err() != prev_err.as_ref() {
                                retried_changed = true;
                            }
                            guard.cache.insert(
                                key.clone(),
                                CachedEntry {
                                    mtimes: mt,
                                    dir_str: dir_str.clone(),
                                    extension_name: ext_name.clone(),
                                    spec: spec.clone(),
                                    compiled: res.clone(),
                                },
                            );
                            res
                        }
                    }
                };

                let compile_error = match compiled {
                    Ok(cf) => {
                        guard.registry.insert(cf);
                        None
                    }
                    Err(err) => {
                        guard
                            .registry
                            .record_load_error(&ext_id, &spec.id, err.clone());
                        Some(err)
                    }
                };

                next_descriptors.insert(
                    key,
                    FilterDescriptor {
                        extension_id: ext_id.clone(),
                        extension_name: ext_name.clone(),
                        spec: spec.clone(),
                        state: ui_state.clone(),
                        compile_error,
                    },
                );
            }
        }

        guard.cache.retain(|k, _| live_keys.contains(k));
        guard.descriptors = next_descriptors;
        let changed = sig_changed || retried_changed;
        if changed {
            self.generation.fetch_add(1, Ordering::AcqRel);
        }
        changed
    }

    /// Captures a detached immutable snapshot of the currently loaded filter registry and
    /// extension statuses (used by queued batch exports so extension reloads mid-batch never
    /// alter already-queued jobs).
    pub fn snapshot(&self) -> Self {
        let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
        Self {
            inner: Arc::new(RwLock::new(Inner {
                registry: guard.registry.snapshot(),
                statuses: guard.statuses.clone(),
                descriptors: guard.descriptors.clone(),
                cache: guard.cache.clone(),
                last_signature: guard.last_signature.clone(),
            })),
            generation: Arc::new(AtomicU64::new(self.generation.load(Ordering::Acquire))),
        }
    }

    /// Returns the validated effective parameter map for `inst` (running `migrate_params`
    /// in the sandbox when `inst.params_version < manifest.params_version`, without mutating
    /// `inst`).
    pub fn effective_params(
        &self,
        inst: &FilterInstance,
    ) -> Result<BTreeMap<String, serde_json::Value>, String> {
        let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
        guard
            .registry
            .resolve_effective_params(inst)
            .map_err(|e| e.to_string())
    }

    /// Resolves `recipe`'s global and masked filters into an immutable render plan.
    ///
    /// Filterless recipes return [`ResolvedFilters::none`] immediately without locking.
    pub fn resolve(&self, recipe: &Recipe) -> Arc<ResolvedFilters> {
        if !recipe.has_filters() {
            return Arc::new(ResolvedFilters::none());
        }
        let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
        let mut resolved = guard.registry.resolve_filters(recipe, &|ext_id| {
            guard
                .statuses
                .get(ext_id)
                .cloned()
                .unwrap_or(ExtensionStatus::Missing)
        });
        drop(guard);
        let inner = self.inner.clone();
        let generation = self.generation.clone();
        resolved.gpu_disabler = Some(Arc::new(move |digest, reason| {
            let g = inner.read().unwrap_or_else(PoisonError::into_inner);
            let was = g.registry.is_gpu_disabled(&digest);
            g.registry.disable_gpu_digest(digest, reason);
            if !was {
                generation.fetch_add(1, Ordering::AcqRel);
            }
        }));
        Arc::new(resolved)
    }

    /// Lists installed, enabled, valid filters available to add for `scope`.
    pub fn available_for_scope(&self, scope: FilterScope) -> Vec<FilterDescriptor> {
        let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
        let mut out: Vec<_> = guard
            .descriptors
            .values()
            .filter(|d| {
                d.state == FilterExtensionState::Enabled
                    && d.compile_error.is_none()
                    && match scope {
                        FilterScope::Global => {
                            matches!(d.spec.scope, FilterScope::Global | FilterScope::Both)
                        }
                        FilterScope::Mask => {
                            matches!(d.spec.scope, FilterScope::Mask | FilterScope::Both)
                        }
                        FilterScope::Both => true,
                    }
            })
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            a.extension_name
                .cmp(&b.extension_name)
                .then_with(|| a.spec.name.cmp(&b.spec.name))
        });
        out
    }

    /// Whether at least one enabled filter exists for `scope` (used to decide whether
    /// Develop's Filters section is shown prominently).
    pub fn has_any_enabled_for(&self, scope: FilterScope) -> bool {
        let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
        guard.descriptors.values().any(|d| {
            d.state == FilterExtensionState::Enabled
                && d.compile_error.is_none()
                && match scope {
                    FilterScope::Global => {
                        matches!(d.spec.scope, FilterScope::Global | FilterScope::Both)
                    }
                    FilterScope::Mask => {
                        matches!(d.spec.scope, FilterScope::Mask | FilterScope::Both)
                    }
                    FilterScope::Both => true,
                }
        })
    }

    /// Looks up the descriptor for `(extension_id, filter_id)` regardless of enabled state.
    pub fn descriptor(&self, extension_id: &str, filter_id: &str) -> Option<FilterDescriptor> {
        let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
        guard
            .descriptors
            .get(&(extension_id.to_owned(), filter_id.to_owned()))
            .cloned()
    }

    /// Lists all filters declared by `extension_id` (for Preferences > Extensions).
    pub fn filters_of_extension(&self, extension_id: &str) -> Vec<FilterDescriptor> {
        let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
        guard
            .descriptors
            .values()
            .filter(|d| d.extension_id == extension_id)
            .cloned()
            .collect()
    }

    /// Scans `recipes` prior to queueing an export and summarizes any missing,
    /// incompatible, failed-migration, or HDR-skipped active filters.
    pub fn preflight_export(&self, recipes: &[&Recipe]) -> ExportFilterPreflight {
        let mut affected = 0usize;
        let mut issues = BTreeSet::new();
        let mut missing_exts = BTreeSet::new();
        for recipe in recipes {
            if !recipe.has_filters() {
                continue;
            }
            let resolved = self.resolve(recipe);
            let mut photo_affected = false;
            for n in &resolved.notices {
                if n.kind == FilterNoticeKind::DisabledExtension {
                    // Disabled extensions still render pure-data kernels; not an export omission.
                    continue;
                }
                photo_affected = true;
                issues.insert(n.message.clone());
                if n.kind == FilterNoticeKind::MissingExtension {
                    let guard = self.inner.read().unwrap_or_else(PoisonError::into_inner);
                    let ext_missing = matches!(
                        guard.statuses.get(&n.extension_id),
                        None | Some(ExtensionStatus::Missing)
                    );
                    if ext_missing {
                        missing_exts.insert(n.extension_id.clone());
                    }
                }
            }
            if photo_affected {
                affected += 1;
            }
        }
        ExportFilterPreflight {
            affected_photos: affected,
            issues: issues.into_iter().collect(),
            missing_extensions: missing_exts.into_iter().collect(),
        }
    }

    /// Summarizes the highest-severity notice for a photo's recipe (for Library grid &
    /// filmstrip badges). Returns `None` when all active filters are healthy & enabled.
    pub(crate) fn badge_for_recipe(&self, recipe: &Recipe) -> Option<FilterNotice> {
        if !recipe.has_filters() {
            return None;
        }
        let resolved = self.resolve(recipe);
        resolved
            .notices
            .iter()
            .find(|n| n.kind != FilterNoticeKind::DisabledExtension)
            .or_else(|| resolved.notices.first())
            .cloned()
    }

    /// Test helper: directly inserts an in-memory descriptor and compiled filter (for UI
    /// `shots_` and lifecycle tests without writing `.wasm`/`.wgsl` files to a real store).
    #[cfg(any(test, feature = "test-support"))]
    pub fn register_for_test(&self, desc: FilterDescriptor, compiled: Option<CompiledFilter>) {
        let mut guard = self.inner.write().unwrap_or_else(PoisonError::into_inner);
        let rt_status = match &desc.state {
            FilterExtensionState::Enabled => ExtensionStatus::Enabled {
                extension_name: desc.extension_name.clone(),
            },
            FilterExtensionState::Disabled => ExtensionStatus::Disabled {
                extension_name: desc.extension_name.clone(),
            },
            FilterExtensionState::Incompatible(reason) => ExtensionStatus::Incompatible {
                extension_name: desc.extension_name.clone(),
                reason: reason.clone(),
            },
        };
        guard.statuses.insert(desc.extension_id.clone(), rt_status);
        if let Some(cf) = compiled {
            guard.registry.insert(cf);
        } else if let Some(ref err) = desc.compile_error {
            guard
                .registry
                .record_load_error(&desc.extension_id, &desc.spec.id, err.clone());
        }
        guard
            .descriptors
            .insert((desc.extension_id.clone(), desc.spec.id.clone()), desc);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Generates a unique `instance_id` and deterministic non-zero `seed` for a new filter instance.
pub(crate) fn new_filter_instance(desc: &FilterDescriptor) -> FilterInstance {
    let mut params = BTreeMap::new();
    for p in &desc.spec.params {
        params.insert(p.id.clone(), p.default.clone());
    }
    FilterInstance {
        instance_id: FilterInstance::new_instance_id(),
        extension_id: desc.extension_id.clone(),
        filter_id: desc.spec.id.clone(),
        enabled: true,
        stage: desc.stage(),
        params_version: desc.spec.params_version,
        seed: FilterInstance::new_seed(),
        params,
    }
}

/// Appends a new global filter instance to `recipe.filters`, respecting `MAX_GLOBAL_FILTERS`
/// and keeping `Display` filters grouped before `Finish` filters while preserving order within each stage.
pub fn add_global_filter(recipe: &mut Recipe, desc: &FilterDescriptor) -> Result<String, String> {
    if recipe.filters.len() >= MAX_GLOBAL_FILTERS {
        return Err(format!(
            "A photo can have at most {MAX_GLOBAL_FILTERS} global filters."
        ));
    }
    let inst = new_filter_instance(desc);
    let id = inst.instance_id.clone();
    let insert_at = match inst.stage {
        FilterStage::Display => recipe
            .filters
            .iter()
            .position(|f| f.stage == FilterStage::Finish)
            .unwrap_or(recipe.filters.len()),
        FilterStage::Finish => recipe.filters.len(),
    };
    recipe.filters.insert(insert_at, inst);
    Ok(id)
}

/// Removes a global filter instance by `instance_id`. Resets `Panel::ExtensionFilters` to
/// `PanelState::On` when the last global filter is removed so filterless recipes stay on
/// schema 17.
pub fn remove_global_filter(recipe: &mut Recipe, instance_id: &str) -> bool {
    let Some(pos) = recipe
        .filters
        .iter()
        .position(|f| f.instance_id == instance_id)
    else {
        return false;
    };
    recipe.filters.remove(pos);
    if recipe.filters.is_empty() {
        recipe.panels.set(Panel::ExtensionFilters, PanelState::On);
    }
    true
}

/// Moves a global filter instance up (`delta < 0`) or down (`delta > 0`) within its own stage.
/// Stage boundaries (`Display` vs `Finish`) never move.
pub fn move_global_filter(recipe: &mut Recipe, instance_id: &str, delta: isize) -> bool {
    move_in_vec(&mut recipe.filters, instance_id, delta)
}

/// Appends a new masked filter instance to `mask.filters`, respecting `MAX_MASK_FILTERS`.
pub fn add_mask_filter(mask: &mut MaskGroup, desc: &FilterDescriptor) -> Result<String, String> {
    if mask.filters.len() >= MAX_MASK_FILTERS {
        return Err(format!(
            "A mask can have at most {MAX_MASK_FILTERS} filters."
        ));
    }
    let inst = new_filter_instance(desc);
    let id = inst.instance_id.clone();
    let insert_at = match inst.stage {
        FilterStage::Display => mask
            .filters
            .iter()
            .position(|f| f.stage == FilterStage::Finish)
            .unwrap_or(mask.filters.len()),
        FilterStage::Finish => mask.filters.len(),
    };
    mask.filters.insert(insert_at, inst);
    Ok(id)
}

/// Removes a filter instance from `mask.filters`.
pub fn remove_mask_filter(mask: &mut MaskGroup, instance_id: &str) -> bool {
    let Some(pos) = mask
        .filters
        .iter()
        .position(|f| f.instance_id == instance_id)
    else {
        return false;
    };
    mask.filters.remove(pos);
    true
}

/// Reorders a filter instance within its stage inside `mask.filters`.
pub fn move_mask_filter(mask: &mut MaskGroup, instance_id: &str, delta: isize) -> bool {
    move_in_vec(&mut mask.filters, instance_id, delta)
}

/// Resets `inst.params` to the manifest defaults (keeping `instance_id`, `seed`, and `enabled`).
pub fn reset_filter_params(inst: &mut FilterInstance, desc: &FilterDescriptor) {
    inst.params.clear();
    for p in &desc.spec.params {
        inst.params.insert(p.id.clone(), p.default.clone());
    }
    inst.params_version = desc.spec.params_version;
}

fn move_in_vec(list: &mut [FilterInstance], instance_id: &str, delta: isize) -> bool {
    let Some(pos) = list.iter().position(|f| f.instance_id == instance_id) else {
        return false;
    };
    let stage = list[pos].stage;
    let target = if delta < 0 {
        pos.checked_sub(1)
    } else if delta > 0 && pos + 1 < list.len() {
        Some(pos + 1)
    } else {
        None
    };
    let Some(other) = target else {
        return false;
    };
    if list[other].stage != stage {
        return false;
    }
    list.swap(pos, other);
    true
}

/// Loads all installed and developer filter extensions directly from `data_dir` into a
/// standalone [`FilterHost`] (used by headless desktop CLI `rawmakase render` / `render-batch`).
pub fn load_host_from_data_dir(data_dir: &Path) -> FilterHost {
    let host = FilterHost::new();
    let app_ver = super::host::app_version();
    let store = rawmakase_extensions::store::Store::new(data_dir.to_path_buf());
    let Ok(state) = rawmakase_extensions::state::State::read(data_dir) else {
        return host;
    };
    let mut guard = host.inner.write().unwrap_or_else(PoisonError::into_inner);
    for (id, entry) in &state.extensions {
        let Some(version) = &entry.active else {
            continue;
        };
        let dir = store.version_dir(id, version);
        let manifest = match rawmakase_extensions::read_manifest(&dir) {
            Ok(m) => m,
            Err(e) => {
                guard.statuses.insert(
                    id.clone(),
                    ExtensionStatus::Incompatible {
                        extension_name: id.clone(),
                        reason: e.to_string(),
                    },
                );
                continue;
            }
        };
        let ext_name = manifest.extension.name.clone();
        let status = match rawmakase_extensions::check_compatible(&manifest, &app_ver) {
            Err(e) => ExtensionStatus::Incompatible {
                extension_name: ext_name.clone(),
                reason: e.to_string(),
            },
            Ok(()) if entry.enabled => ExtensionStatus::Enabled {
                extension_name: ext_name.clone(),
            },
            Ok(()) => ExtensionStatus::Disabled {
                extension_name: ext_name.clone(),
            },
        };
        guard.statuses.insert(id.clone(), status.clone());
        if manifest.filters.is_empty() && !matches!(status, ExtensionStatus::Incompatible { .. }) {
            continue;
        }
        if !matches!(status, ExtensionStatus::Incompatible { .. }) {
            for spec in &manifest.filters {
                match CompiledFilter::load_from_dir(id, &ext_name, spec, &dir) {
                    Ok(cf) => guard.registry.insert(cf),
                    Err(err) => {
                        guard
                            .registry
                            .record_load_error(id, &spec.id, err.to_string());
                    }
                }
            }
        }
    }
    for (id, dev) in &state.developer {
        guard.registry.remove_extension(id);
        let manifest = match rawmakase_extensions::read_manifest(&dev.path) {
            Ok(m) => m,
            Err(e) => {
                guard.statuses.insert(
                    id.clone(),
                    ExtensionStatus::Incompatible {
                        extension_name: id.clone(),
                        reason: e.to_string(),
                    },
                );
                continue;
            }
        };
        if manifest.extension.id != *id {
            guard.statuses.insert(
                id.clone(),
                ExtensionStatus::Incompatible {
                    extension_name: manifest.extension.name.clone(),
                    reason: format!(
                        "Developer manifest id {:?} does not match {:?}",
                        manifest.extension.id, id
                    ),
                },
            );
            continue;
        }
        let ext_name = manifest.extension.name.clone();
        let status = match developer_extension_problem(&manifest, &dev.path, false) {
            Some(reason) => ExtensionStatus::Incompatible {
                extension_name: ext_name.clone(),
                reason,
            },
            None if dev.enabled => ExtensionStatus::Enabled {
                extension_name: ext_name.clone(),
            },
            None => ExtensionStatus::Disabled {
                extension_name: ext_name.clone(),
            },
        };
        guard.statuses.insert(id.clone(), status.clone());
        if manifest.filters.is_empty() && !matches!(status, ExtensionStatus::Incompatible { .. }) {
            continue;
        }
        if !matches!(status, ExtensionStatus::Incompatible { .. }) {
            for spec in &manifest.filters {
                match CompiledFilter::load_from_dir(id, &ext_name, spec, &dev.path) {
                    Ok(cf) => guard.registry.insert(cf),
                    Err(err) => {
                        guard
                            .registry
                            .record_load_error(id, &spec.id, err.to_string());
                    }
                }
            }
        }
    }
    drop(guard);
    host
}

/// Shared compatibility/readiness check for developer-mode extensions used by
/// both desktop [`super::host::Host::reload`] and CLI [`load_host_from_data_dir`]
/// so both agree identically on whether a developer extension's filters run.
pub(crate) fn developer_extension_problem(
    manifest: &rawmakase_extensions::protocol::manifest::Manifest,
    dir: &Path,
    overridden: bool,
) -> Option<String> {
    manifest
        .program
        .as_ref()
        .map(|p| rawmakase_extensions::program_file(dir, p))
        .filter(|p| !p.is_file() && !overridden)
        .map(|p| format!("{} isn't built yet", p.display()))
}
