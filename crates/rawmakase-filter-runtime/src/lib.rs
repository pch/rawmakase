//! Filter compilation cache, WGSL hardening, and engine [`ResolvedFilters`] resolution.
//!
//! This crate is the sole translation boundary between `rawmakase-extension-protocol`
//! / `rawmakase-filter-kernel` / `naga` and `rawmakase-engine`'s filter interfaces.
pub mod wgsl;

use anyhow::{Context, Result, ensure};
use rawmakase_cancel::Cancel;
use rawmakase_engine::develop::filters::{
    CpuApplyArgs, CpuFilterKernel, FilterFault, FilterNotice, FilterNoticeKind, FilterPassKind,
    GpuDisabler, GpuFilterProgram, MaskBlend, ResolvedFilter, ResolvedFilters, ResolvedPass,
};
use rawmakase_extension_protocol::manifest::{
    Filter, FilterPassKind as ProtoPassKind, FilterScope, FilterStage as ProtoStage,
    MAX_FILTER_WASM_BYTES, MAX_FILTER_WGSL_BYTES, MaskBlend as ProtoMaskBlend,
};
use rawmakase_filter_kernel::{
    DEFAULT_TILE_SIZE, KernelFault, KernelPass, TiledApplyArgs, WasmFilterKernel,
    compute_content_digest, pack_params, validate_migrated_params,
};
use rawmakase_model::model::filters::{FilterInstance, FilterStage};
use rawmakase_model::model::panels::{Panel, PanelState};
use rawmakase_model::model::recipe::Recipe;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread;
use std::time::Duration;

/// Installation / compatibility status of an extension owning a filter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionStatus {
    /// Extension is installed, compatible, and enabled.
    Enabled { extension_name: String },
    /// Extension is installed and compatible, but disabled (kernels still render as pure data).
    Disabled { extension_name: String },
    /// Extension is not installed.
    Missing,
    /// Extension is installed but incompatible (`rawmakase` range mismatch, bad manifest, or invalid kernel).
    Incompatible {
        extension_name: String,
        reason: String,
    },
}

/// One compiled, validated filter kernel loaded from an installed or developer extension folder.
#[derive(Clone)]
pub struct CompiledFilter {
    pub extension_id: String,
    pub extension_name: String,
    pub manifest: Filter,
    pub content_digest: [u8; 32],
    pub passes: Vec<ResolvedPass>,
    pub wasm: Arc<WasmFilterKernel>,
    pub cpu_adapter: Arc<dyn CpuFilterKernel>,
    pub gpu: Arc<GpuFilterProgram>,
}

impl CompiledFilter {
    /// Loads, validates, hardens, and compiles a filter from its extension root directory.
    pub fn load_from_dir(
        extension_id: &str,
        extension_name: &str,
        filter: &Filter,
        root_dir: &Path,
    ) -> Result<Self> {
        let wasm_path = root_dir.join(&filter.cpu);
        let wgsl_path = root_dir.join(&filter.gpu);
        let wasm_meta = std::fs::metadata(&wasm_path)
            .with_context(|| format!("reading WASM filter kernel {}", wasm_path.display()))?;
        ensure!(
            wasm_meta.len() <= MAX_FILTER_WASM_BYTES,
            "WASM kernel {} exceeds {} bytes",
            filter.cpu,
            MAX_FILTER_WASM_BYTES
        );
        let wgsl_meta = std::fs::metadata(&wgsl_path)
            .with_context(|| format!("reading WGSL filter kernel {}", wgsl_path.display()))?;
        ensure!(
            wgsl_meta.len() <= MAX_FILTER_WGSL_BYTES,
            "WGSL kernel {} exceeds {} bytes",
            filter.gpu,
            MAX_FILTER_WGSL_BYTES
        );
        let wasm_bytes = std::fs::read(&wasm_path)
            .with_context(|| format!("reading {}", wasm_path.display()))?;
        let wgsl_bytes = std::fs::read(&wgsl_path)
            .with_context(|| format!("reading {}", wgsl_path.display()))?;
        let wgsl_source = std::str::from_utf8(&wgsl_bytes)
            .with_context(|| format!("WGSL {} is not valid UTF-8", filter.gpu))?;

        Self::compile_from_bytes(
            extension_id,
            extension_name,
            filter,
            &wasm_bytes,
            wgsl_source,
        )
    }

    /// Compiles and validates a filter directly from raw `.wasm` bytes and `.wgsl` text.
    pub fn compile_from_bytes(
        extension_id: &str,
        extension_name: &str,
        filter: &Filter,
        wasm_bytes: &[u8],
        wgsl_source: &str,
    ) -> Result<Self> {
        ensure!(
            wasm_bytes.len() as u64 <= MAX_FILTER_WASM_BYTES,
            "WASM kernel exceeds {MAX_FILTER_WASM_BYTES} bytes"
        );
        ensure!(
            wgsl_source.len() as u64 <= MAX_FILTER_WGSL_BYTES,
            "WGSL kernel exceeds {MAX_FILTER_WGSL_BYTES} bytes"
        );
        let content_digest =
            compute_content_digest(extension_id, filter, wasm_bytes, wgsl_source.as_bytes());
        // Reject manifests whose default parameter map cannot be persisted in a recipe
        // (for example, exceeding `MAX_PARAMS_JSON_BYTES`), rather than accepting them
        // and failing later on catalog save.
        let default_instance = FilterInstance {
            instance_id: "default-check".into(),
            extension_id: extension_id.to_string(),
            filter_id: filter.id.clone(),
            enabled: true,
            stage: map_stage(filter.stage),
            params_version: filter.params_version,
            seed: 0,
            params: filter
                .params
                .iter()
                .map(|p| (p.id.clone(), p.default.clone()))
                .collect(),
        };
        default_instance
            .validate()
            .context("filter default parameters exceed persistence limits")?;
        let wasm = Arc::new(WasmFilterKernel::compile(wasm_bytes)?);
        let gpu = Arc::new(wgsl::compile_filter_wgsl(filter, wgsl_source)?);
        let passes = build_resolved_passes(filter);
        let cpu_adapter: Arc<dyn CpuFilterKernel> =
            Arc::new(WasmEngineAdapter { wasm: wasm.clone() });

        Ok(Self {
            extension_id: extension_id.to_string(),
            extension_name: extension_name.to_string(),
            manifest: filter.clone(),
            content_digest,
            passes,
            wasm,
            cpu_adapter,
            gpu,
        })
    }

    /// Default [`FilterInstance`] ready to append to a recipe or mask group.
    pub fn new_instance(&self) -> FilterInstance {
        let mut params = BTreeMap::new();
        for p in &self.manifest.params {
            params.insert(p.id.clone(), p.default.clone());
        }
        FilterInstance {
            instance_id: FilterInstance::new_instance_id(),
            extension_id: self.extension_id.clone(),
            filter_id: self.manifest.id.clone(),
            enabled: true,
            stage: map_stage(self.manifest.stage),
            params_version: self.manifest.params_version,
            seed: FilterInstance::new_seed(),
            params,
        }
    }
}

/// Thread-safe catalog of compiled filters and per-digest GPU session disables.
#[derive(Clone, Default)]
pub struct FilterRegistry {
    /// Compiled filters keyed by `(extension_id, filter_id)`.
    compiled: Arc<RwLock<HashMap<(String, String), CompiledFilter>>>,
    /// Load/compile failures keyed by `(extension_id, filter_id)`.
    load_errors: Arc<RwLock<HashMap<(String, String), String>>>,
    /// Per-digest GPU disables recorded when a filter faults on GPU during this session.
    gpu_disabled: Arc<RwLock<HashMap<[u8; 32], String>>>,
}

impl FilterRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts a compiled filter into the registry (replaces any prior version).
    pub fn insert(&self, filter: CompiledFilter) {
        let key = (filter.extension_id.clone(), filter.manifest.id.clone());
        self.load_errors
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        self.compiled
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, filter);
    }

    /// Records a filter load/compile error (invalid kernel, bad WGSL/WASM, etc.).
    pub fn record_load_error(&self, extension_id: &str, filter_id: &str, error: String) {
        let key = (extension_id.to_string(), filter_id.to_string());
        self.compiled
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        self.load_errors
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, error);
    }

    /// Removes all compiled filters and errors belonging to `extension_id`.
    pub fn remove_extension(&self, extension_id: &str) {
        self.compiled
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(ext, _), _| ext != extension_id);
        self.load_errors
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(ext, _), _| ext != extension_id);
    }

    /// Clears all loaded filters (preserving nothing across full reload).
    pub fn clear(&self) {
        self.compiled
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.load_errors
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Looks up a compiled filter by `(extension_id, filter_id)`.
    pub fn get(&self, extension_id: &str, filter_id: &str) -> Option<CompiledFilter> {
        self.compiled
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(extension_id.to_string(), filter_id.to_string()))
            .cloned()
    }

    /// Creates an isolated snapshot of the currently loaded filters and errors
    /// (sharing only the per-session GPU disable map so mid-batch GPU faults stay
    /// recorded while subsequent extension installs/reloads cannot mutate the snapshot).
    pub fn snapshot(&self) -> Self {
        let compiled = self
            .compiled
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let load_errors = self
            .load_errors
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        Self {
            compiled: Arc::new(RwLock::new(compiled)),
            load_errors: Arc::new(RwLock::new(load_errors)),
            gpu_disabled: self.gpu_disabled.clone(),
        }
    }

    /// Lists all compiled filters matching `scope_matches`.
    pub fn list(&self) -> Vec<CompiledFilter> {
        let mut out: Vec<_> = self
            .compiled
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            a.extension_name
                .cmp(&b.extension_name)
                .then_with(|| a.manifest.name.cmp(&b.manifest.name))
        });
        out
    }

    /// Marks `digest` as disabled on GPU for the rest of this session.
    pub fn disable_gpu_digest(&self, digest: [u8; 32], reason: String) {
        self.gpu_disabled
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(digest, reason);
    }

    /// Whether `digest` has been disabled on GPU in this session.
    pub fn is_gpu_disabled(&self, digest: &[u8; 32]) -> bool {
        self.gpu_disabled
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(digest)
    }

    /// Returns a [`GpuDisabler`] callback wired to this registry.
    pub fn gpu_disabler(&self) -> GpuDisabler {
        let disabled = self.gpu_disabled.clone();
        Arc::new(move |digest, reason| {
            disabled
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(digest, reason);
        })
    }

    /// Resolves all global and masked extension filters in `recipe` into an
    /// immutable [`ResolvedFilters`] plan captured once for rendering or export.
    ///
    /// - Captures `is_hdr_edit = recipe.hdr.is_active()` up front: any filter with
    ///   `hdr = false` is skipped identically for both the HDR master and the SDR
    ///   rendition (preserving gain-map consistency).
    /// - Installed-but-disabled extensions STILL render (kernels are pure data; no
    ///   program starts) while emitting a [`FilterNoticeKind::DisabledExtension`] notice.
    /// - Missing, incompatible, failed-migration, and HDR-unsupported filters are
    ///   omitted non-destructively with structured [`FilterNotice`] entries.
    pub fn resolve_filters(
        &self,
        recipe: &Recipe,
        status_of: &dyn Fn(&str) -> ExtensionStatus,
    ) -> ResolvedFilters {
        let is_hdr_edit = recipe.hdr.is_active();
        if !recipe.has_filters() {
            return ResolvedFilters {
                is_hdr_edit,
                gpu_disabler: Some(self.gpu_disabler()),
                ..ResolvedFilters::default()
            };
        }

        let compiled_guard = self.compiled.read().unwrap_or_else(|e| e.into_inner());
        let errors_guard = self.load_errors.read().unwrap_or_else(|e| e.into_inner());
        let disabled_gpu: HashSet<[u8; 32]> = self
            .gpu_disabled
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .copied()
            .collect();

        let mut display = Vec::new();
        let mut finish = Vec::new();
        let mut notices = Vec::new();
        let mut hasher = Sha256::new();
        hasher.update(b"rawmakase-resolved-filters-v1\0");
        hasher.update([u8::from(is_hdr_edit)]);

        let masks_on = recipe.panels.state(Panel::Masks) == PanelState::On;
        let global_on = recipe.panels.state(Panel::ExtensionFilters) == PanelState::On;

        // 1. Masked filters first (in MaskGroup order, then MaskGroup::filters order).
        if masks_on {
            for (group_idx, group) in recipe.masks.iter().enumerate() {
                if group.hidden || group.components.is_empty() || group.amount <= 0.0 {
                    continue;
                }
                for inst in &group.filters {
                    if !inst.enabled {
                        continue;
                    }
                    resolve_one(
                        inst,
                        Some((group_idx, group.amount)),
                        is_hdr_edit,
                        &compiled_guard,
                        &errors_guard,
                        &disabled_gpu,
                        status_of,
                        &mut display,
                        &mut finish,
                        &mut notices,
                        &mut hasher,
                    );
                }
            }
        }

        // 2. Global filters next (in Recipe::filters order).
        if global_on {
            for inst in &recipe.filters {
                if !inst.enabled {
                    continue;
                }
                resolve_one(
                    inst,
                    None,
                    is_hdr_edit,
                    &compiled_guard,
                    &errors_guard,
                    &disabled_gpu,
                    status_of,
                    &mut display,
                    &mut finish,
                    &mut notices,
                    &mut hasher,
                );
            }
        }

        ResolvedFilters {
            is_hdr_edit,
            display,
            finish,
            notices,
            cache_key: hasher.finalize().into(),
            gpu_disabler: Some(self.gpu_disabler()),
        }
    }

    /// Resolves effective parameters for UI display (running atomic `migrate_params`
    /// in memory when `inst.params_version < compiled.manifest.params_version`).
    /// Never mutates the saved [`FilterInstance`] directly.
    pub fn resolve_effective_params(
        &self,
        inst: &FilterInstance,
    ) -> Result<BTreeMap<String, Value>> {
        let compiled = self
            .get(&inst.extension_id, &inst.filter_id)
            .ok_or_else(|| anyhow::anyhow!("filter not loaded"))?;
        ensure!(
            inst.params_version <= compiled.manifest.params_version,
            "{} needs a newer version of {}",
            compiled.manifest.name,
            compiled.extension_name
        );
        let effective = migrate_and_resolve_params(&compiled, inst)?;
        pack_params(&compiled.manifest, &effective)?;
        Ok(effective)
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_one(
    inst: &FilterInstance,
    mask_info: Option<(usize, f32)>,
    is_hdr_edit: bool,
    compiled_map: &HashMap<(String, String), CompiledFilter>,
    errors_map: &HashMap<(String, String), String>,
    disabled_gpu: &HashSet<[u8; 32]>,
    status_of: &dyn Fn(&str) -> ExtensionStatus,
    display: &mut Vec<ResolvedFilter>,
    finish: &mut Vec<ResolvedFilter>,
    notices: &mut Vec<FilterNotice>,
    hasher: &mut Sha256,
) {
    let key = (inst.extension_id.clone(), inst.filter_id.clone());
    let mask_group = mask_info.map(|(g, _)| g);
    let ext_status = status_of(&inst.extension_id);

    match &ext_status {
        ExtensionStatus::Missing => {
            notices.push(FilterNotice {
                instance_id: inst.instance_id.clone(),
                extension_id: inst.extension_id.clone(),
                filter_id: inst.filter_id.clone(),
                filter_name: inst.filter_id.clone(),
                mask_group,
                kind: FilterNoticeKind::MissingExtension,
                message: format!(
                    "Needs {} from {}, which isn't installed",
                    inst.filter_id, inst.extension_id
                ),
            });
            hasher.update(b"missing:");
            hasher.update(inst.instance_id.as_bytes());
            return;
        }
        ExtensionStatus::Incompatible {
            extension_name,
            reason,
        } => {
            notices.push(FilterNotice {
                instance_id: inst.instance_id.clone(),
                extension_id: inst.extension_id.clone(),
                filter_id: inst.filter_id.clone(),
                filter_name: inst.filter_id.clone(),
                mask_group,
                kind: FilterNoticeKind::IncompatibleExtension,
                message: format!(
                    "Needs {} from {extension_name}, which isn't compatible with this version ({reason})",
                    inst.filter_id
                ),
            });
            hasher.update(b"incompat:");
            hasher.update(inst.instance_id.as_bytes());
            return;
        }
        ExtensionStatus::Enabled { .. } => {
            hasher.update(b"enabled:");
        }
        ExtensionStatus::Disabled { .. } => {
            hasher.update(b"disabled:");
        }
    }

    if let Some(err) = errors_map.get(&key) {
        notices.push(FilterNotice {
            instance_id: inst.instance_id.clone(),
            extension_id: inst.extension_id.clone(),
            filter_id: inst.filter_id.clone(),
            filter_name: inst.filter_id.clone(),
            mask_group,
            kind: FilterNoticeKind::IncompatibleExtension,
            message: format!("{} failed to load: {err}", inst.filter_id),
        });
        hasher.update(b"loaderr:");
        hasher.update(inst.instance_id.as_bytes());
        return;
    }

    let Some(compiled) = compiled_map.get(&key) else {
        let ext_name = match &ext_status {
            ExtensionStatus::Enabled { extension_name }
            | ExtensionStatus::Disabled { extension_name } => extension_name.as_str(),
            _ => inst.extension_id.as_str(),
        };
        notices.push(FilterNotice {
            instance_id: inst.instance_id.clone(),
            extension_id: inst.extension_id.clone(),
            filter_id: inst.filter_id.clone(),
            filter_name: inst.filter_id.clone(),
            mask_group,
            kind: FilterNoticeKind::MissingExtension,
            message: format!("{ext_name} no longer provides filter {}", inst.filter_id),
        });
        hasher.update(b"missing_f:");
        hasher.update(inst.instance_id.as_bytes());
        return;
    };

    // Scope check (e.g., global-only filter saved in mask or vice versa).
    let scope_ok = matches!(
        (mask_group.is_some(), compiled.manifest.scope),
        (false, FilterScope::Global | FilterScope::Both)
            | (true, FilterScope::Mask | FilterScope::Both)
    );
    if !scope_ok {
        notices.push(FilterNotice {
            instance_id: inst.instance_id.clone(),
            extension_id: inst.extension_id.clone(),
            filter_id: inst.filter_id.clone(),
            filter_name: compiled.manifest.name.clone(),
            mask_group,
            kind: FilterNoticeKind::IncompatibleExtension,
            message: format!("{} cannot be used in this scope", compiled.manifest.name),
        });
        hasher.update(b"scope_err:");
        hasher.update(mask_group.map_or(u32::MAX, |g| g as u32).to_le_bytes());
        hasher.update(inst.instance_id.as_bytes());
        return;
    }

    // HDR check: if source edit has HDR active and filter declares `hdr = false`,
    // skip in BOTH HDR master and SDR rendition.
    if is_hdr_edit && !compiled.manifest.hdr {
        notices.push(FilterNotice {
            instance_id: inst.instance_id.clone(),
            extension_id: inst.extension_id.clone(),
            filter_id: inst.filter_id.clone(),
            filter_name: compiled.manifest.name.clone(),
            mask_group,
            kind: FilterNoticeKind::HdrUnsupported,
            message: format!("{} doesn't support HDR", compiled.manifest.name),
        });
        hasher.update(b"hdr_skip:");
        hasher.update(mask_group.map_or(u32::MAX, |g| g as u32).to_le_bytes());
        hasher.update(inst.instance_id.as_bytes());
        return;
    }

    // Parameter version & atomic migration check.
    if inst.params_version > compiled.manifest.params_version {
        notices.push(FilterNotice {
            instance_id: inst.instance_id.clone(),
            extension_id: inst.extension_id.clone(),
            filter_id: inst.filter_id.clone(),
            filter_name: compiled.manifest.name.clone(),
            mask_group,
            kind: FilterNoticeKind::IncompatibleExtension,
            message: format!(
                "{} needs a newer version of {}",
                compiled.manifest.name, compiled.extension_name
            ),
        });
        hasher.update(b"ver_err:");
        hasher.update(mask_group.map_or(u32::MAX, |g| g as u32).to_le_bytes());
        hasher.update(inst.instance_id.as_bytes());
        return;
    }

    let effective_params = match migrate_and_resolve_params(compiled, inst) {
        Ok(p) => p,
        Err(_) => {
            notices.push(FilterNotice {
                instance_id: inst.instance_id.clone(),
                extension_id: inst.extension_id.clone(),
                filter_id: inst.filter_id.clone(),
                filter_name: compiled.manifest.name.clone(),
                mask_group,
                kind: FilterNoticeKind::MigrationFailed,
                message: format!("{} failed: can't read its settings", compiled.manifest.name),
            });
            hasher.update(b"mig_err:");
            hasher.update(mask_group.map_or(u32::MAX, |g| g as u32).to_le_bytes());
            hasher.update(inst.instance_id.as_bytes());
            return;
        }
    };

    let packed = match pack_params(&compiled.manifest, &effective_params) {
        Ok(p) => p,
        Err(_) => {
            notices.push(FilterNotice {
                instance_id: inst.instance_id.clone(),
                extension_id: inst.extension_id.clone(),
                filter_id: inst.filter_id.clone(),
                filter_name: compiled.manifest.name.clone(),
                mask_group,
                kind: FilterNoticeKind::MigrationFailed,
                message: format!("{} failed: can't read its settings", compiled.manifest.name),
            });
            hasher.update(b"pack_err:");
            hasher.update(mask_group.map_or(u32::MAX, |g| g as u32).to_le_bytes());
            hasher.update(inst.instance_id.as_bytes());
            return;
        }
    };

    // Info notice for installed-but-disabled extension (still renders!), emitted only after
    // blocking checks pass so it never shadows HDR/version/migration errors.
    if let ExtensionStatus::Disabled { extension_name } = &ext_status {
        notices.push(FilterNotice {
            instance_id: inst.instance_id.clone(),
            extension_id: inst.extension_id.clone(),
            filter_id: inst.filter_id.clone(),
            filter_name: compiled.manifest.name.clone(),
            mask_group,
            kind: FilterNoticeKind::DisabledExtension,
            message: format!(
                "Uses {} from {extension_name}, which is disabled",
                compiled.manifest.name
            ),
        });
    }

    let gpu_disabled = disabled_gpu.contains(&compiled.content_digest);
    let stage = map_stage(compiled.manifest.stage);
    let mask_amount = mask_info.map_or(1.0, |(_, a)| a);
    let mask_blend = match compiled.manifest.effective_mask_blend() {
        ProtoMaskBlend::Auto => MaskBlend::Auto,
        ProtoMaskBlend::Kernel => MaskBlend::Kernel,
    };

    // Fold every rendering input AND GPU-disabled state into `cache_key`.
    hasher.update(compiled.content_digest);
    hasher.update([u8::from(gpu_disabled)]);
    hasher.update(inst.seed.to_le_bytes());
    hasher.update(mask_group.map_or(u32::MAX, |g| g as u32).to_le_bytes());
    hasher.update(mask_amount.to_bits().to_le_bytes());
    hasher.update((packed.bytes.len() as u64).to_le_bytes());
    hasher.update(&packed.bytes);

    let resolved = ResolvedFilter {
        instance_id: inst.instance_id.clone(),
        extension_id: inst.extension_id.clone(),
        filter_id: inst.filter_id.clone(),
        filter_name: compiled.manifest.name.clone(),
        stage,
        mask_group,
        mask_amount,
        mask_blend,
        seed: inst.seed,
        hdr: compiled.manifest.hdr,
        content_digest: compiled.content_digest,
        num_buffers: compiled.manifest.buffers.len(),
        passes: compiled.passes.clone(),
        params_bytes: Arc::from(packed.bytes),
        cpu: compiled.cpu_adapter.clone(),
        gpu: compiled.gpu.clone(),
        gpu_disabled,
    };

    match stage {
        FilterStage::Display => display.push(resolved),
        FilterStage::Finish => finish.push(resolved),
    }
}

fn migrate_and_resolve_params(
    compiled: &CompiledFilter,
    inst: &FilterInstance,
) -> Result<BTreeMap<String, Value>> {
    if inst.params_version < compiled.manifest.params_version && compiled.wasm.has_migrate_params()
    {
        let migrated = compiled
            .wasm
            .run_migrate_params(inst.params_version, &inst.params)?;
        validate_migrated_params(&compiled.manifest, &migrated)?;
        Ok(migrated)
    } else {
        Ok(inst.params.clone())
    }
}

fn map_stage(s: ProtoStage) -> FilterStage {
    match s {
        ProtoStage::Display => FilterStage::Display,
        ProtoStage::Finish => FilterStage::Finish,
    }
}

fn build_resolved_passes(filter: &Filter) -> Vec<ResolvedPass> {
    let mut buf_indices: HashMap<&str, usize> = HashMap::from([("src", 0)]);
    for (idx, name) in filter.buffers.iter().enumerate() {
        buf_indices.insert(name.as_str(), idx + 1);
    }
    filter
        .effective_passes()
        .into_iter()
        .map(|p| {
            let kind = match p.kind {
                ProtoPassKind::Point => FilterPassKind::Point,
                ProtoPassKind::Horizontal => FilterPassKind::Horizontal,
                ProtoPassKind::Vertical => FilterPassKind::Vertical,
                ProtoPassKind::Neighbourhood => FilterPassKind::Neighbourhood,
            };
            let inputs = p
                .inputs
                .iter()
                .map(|name| *buf_indices.get(name.as_str()).unwrap_or(&0))
                .collect();
            let output = if p.output == "dst" {
                usize::MAX
            } else {
                *buf_indices.get(p.output.as_str()).unwrap_or(&usize::MAX)
            };
            ResolvedPass {
                kind,
                reach: p.reach,
                scale_div: p.scale_div,
                inputs,
                output,
            }
        })
        .collect()
}

struct WasmEngineAdapter {
    wasm: Arc<WasmFilterKernel>,
}

impl CpuFilterKernel for WasmEngineAdapter {
    fn apply_tiled(
        &self,
        args: CpuApplyArgs<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Vec<f32>, FilterFault> {
        if cancel.is_cancelled() {
            return Err(FilterFault::Cancelled);
        }
        // Bridge `rawmakase_cancel::Cancel` to the plain `Arc<AtomicBool>` expected by
        // `rawmakase-filter-kernel` (which deliberately never depends on `rawmakase-cancel`).
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));

        let kernel_passes: Vec<KernelPass> = args
            .passes
            .iter()
            .map(|p| KernelPass {
                kind: match p.kind {
                    FilterPassKind::Point => ProtoPassKind::Point,
                    FilterPassKind::Horizontal => ProtoPassKind::Horizontal,
                    FilterPassKind::Vertical => ProtoPassKind::Vertical,
                    FilterPassKind::Neighbourhood => ProtoPassKind::Neighbourhood,
                },
                reach: p.reach,
                scale_div: p.scale_div,
                inputs: p.inputs.clone(),
                output: p.output,
            })
            .collect();

        let mask_blend = match args.mask_blend {
            MaskBlend::Auto => ProtoMaskBlend::Auto,
            MaskBlend::Kernel => ProtoMaskBlend::Kernel,
        };

        let result = thread::scope(|scope| {
            struct DoneGuard<'a>(&'a AtomicBool);
            impl Drop for DoneGuard<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release);
                }
            }
            let cf = cancel_flag.clone();
            let dn = done.clone();
            scope.spawn(move || {
                while !dn.load(Ordering::Acquire) {
                    if cancel.is_cancelled() {
                        cf.store(true, Ordering::Relaxed);
                        break;
                    }
                    thread::sleep(Duration::from_millis(1));
                }
            });
            let _done_guard = DoneGuard(&done);

            self.wasm.apply_tiled(TiledApplyArgs {
                passes: &kernel_passes,
                num_buffers: args.num_buffers,
                params_bytes: args.params_bytes,
                src: args.src,
                mask: args.mask,
                width: args.width,
                height: args.height,
                origin: args.origin,
                full_size: args.full_size,
                photo_size: args.photo_size,
                render_scale: args.render_scale,
                seed: args.seed,
                is_hdr: args.is_hdr,
                mask_amount: args.mask_amount,
                mask_blend,
                filter_index: args.filter_index,
                tile_size: DEFAULT_TILE_SIZE,
                cancel: cancel_flag,
            })
        });

        if cancel.is_cancelled() {
            return Err(FilterFault::Cancelled);
        }

        result.map_err(|f| match f {
            KernelFault::Cancelled => FilterFault::Cancelled,
            KernelFault::TrapOrFuel(msg) => FilterFault::TrapOrFuel(msg),
            KernelFault::NonFinite => FilterFault::NonFinite,
        })
    }
}
