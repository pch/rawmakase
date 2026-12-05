//! Host wake coalescing (`DispatchSourceUserDataOr` on macOS), pending host
//! dialog outbox with shutdown cancellation, monotonic clock adapter, and
//! per-tick dirty-mask tracker.
use crate::snapshot::HostDialogRequestDto;
use crate::{
    RM_DIRTY_CLOSE_GUARD, RM_DIRTY_DEVELOP_PANELS, RM_DIRTY_DEVELOP_PARAMS,
    RM_DIRTY_DEVELOP_SURFACE, RM_DIRTY_HOST_DIALOGS, RM_DIRTY_LIBRARY, RM_DIRTY_LIBRARY_SIDEBAR,
    RM_DIRTY_LIBRARY_THUMBS, RM_DIRTY_MENUS, RM_DIRTY_SCOPES, RM_DIRTY_STATUS, RM_DIRTY_WORKSPACE,
    RmWakeCallback,
};
use rawmakase_app::app::core::AppCore;
use rawmakase_app::app::library::core::View as LibraryView;
use rawmakase_app::app::shell::host::{DialogRunner, HostDialogResult, Wake};
use rawmakase_app::catalog::{CatalogLocation, PhotoId};
use rawmakase_app::model::recipe::Recipe;
use rawmakase_app::session::{DevelopTab, Module, WorkspacePanel};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use dispatch2::{
    _dispatch_source_type_data_or, DispatchObject, DispatchQueue, DispatchRetained, DispatchSource,
};

#[cfg(target_os = "macos")]
struct WakePayload {
    cb: RmWakeCallback,
    ctx: usize,
    disabled: Arc<AtomicBool>,
}

#[cfg(target_os = "macos")]
extern "C" fn wake_event_handler(raw: *mut c_void) {
    if raw.is_null() {
        return;
    }
    // SAFETY: `raw` is a `WakePayload` alive until `wake_cancel_handler` runs.
    let payload = unsafe { &*(raw as *const WakePayload) };
    if payload.disabled.load(Ordering::Acquire) {
        return;
    }
    (payload.cb)(payload.ctx as *mut c_void);
}

#[cfg(target_os = "macos")]
extern "C" fn wake_cancel_handler(raw: *mut c_void) {
    if raw.is_null() {
        return;
    }
    // SAFETY: GCD invokes the cancel handler exactly once after all event
    // handlers have finished, so reclaiming the boxed payload is race-free.
    unsafe {
        let _ = Box::from_raw(raw as *mut WakePayload);
    }
}

struct WakeInner {
    cb: Option<RmWakeCallback>,
    ctx: usize,
    #[cfg(target_os = "macos")]
    source: Option<DispatchRetained<DispatchSource>>,
}

// SAFETY: `ctx` is an opaque Swift pointer synchronized with `AppRuntime`
// lifetime; `disable()` cancels and clears the source before `AppRuntime`
// drops. `DispatchSource` is thread-safe for `merge_data` / `cancel`.
unsafe impl Send for WakeInner {}

/// Coalesces background worker wakes onto the main thread (`DispatchSourceUserDataOr`
/// on macOS) and disarms cleanly during teardown or emergency panic cleanup.
#[derive(Clone)]
pub(crate) struct WakeBridge {
    inner: Arc<Mutex<WakeInner>>,
    disabled: Arc<AtomicBool>,
}

impl WakeBridge {
    #[cfg(target_os = "macos")]
    pub(crate) fn new(cb: Option<RmWakeCallback>, ctx: *mut c_void) -> Self {
        let disabled = Arc::new(AtomicBool::new(false));
        let source = cb.map(|callback| {
            let main_q = DispatchQueue::main();
            // SAFETY: `DATA_OR` source takes handle 0, mask 0, and targets the main queue.
            let src = unsafe {
                DispatchSource::new(
                    std::ptr::addr_of!(_dispatch_source_type_data_or) as *mut _,
                    0,
                    0,
                    Some(main_q),
                )
            };
            let payload = Box::into_raw(Box::new(WakePayload {
                cb: callback,
                ctx: ctx as usize,
                disabled: Arc::clone(&disabled),
            })) as *mut c_void;
            // SAFETY: `payload` stays alive until `wake_cancel_handler` frees it.
            unsafe {
                src.set_context(payload);
            }
            src.set_event_handler_f(wake_event_handler);
            src.set_cancel_handler_f(wake_cancel_handler);
            src.activate();
            src
        });
        Self {
            inner: Arc::new(Mutex::new(WakeInner {
                cb,
                ctx: ctx as usize,
                source,
            })),
            disabled,
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub(crate) fn new(cb: Option<RmWakeCallback>, ctx: *mut c_void) -> Self {
        Self {
            inner: Arc::new(Mutex::new(WakeInner {
                cb,
                ctx: ctx as usize,
            })),
            disabled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn wake(&self) -> Wake {
        let bridge = self.clone();
        Arc::new(move || bridge.signal())
    }

    pub(crate) fn signal(&self) {
        if self.disabled.load(Ordering::Acquire) {
            return;
        }
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if self.disabled.load(Ordering::Acquire) {
            return;
        }
        #[cfg(target_os = "macos")]
        if let Some(src) = &guard.source {
            src.merge_data(1);
            return;
        }
        if let Some(cb) = guard.cb {
            cb(guard.ctx as *mut c_void);
        }
    }

    pub(crate) fn disable(&self) {
        self.disabled.store(true, Ordering::Release);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.cb = None;
        guard.ctx = 0;
        #[cfg(target_os = "macos")]
        if let Some(src) = guard.source.take() {
            src.cancel();
        }
    }
}

/// Shared outbox capturing [`DialogRunner`] requests initiated by `AppCore::run_dialog` and pairing them with their completion
/// callbacks so Swift can present sheet-anchored `NSOpenPanel`/`NSSavePanel`
/// dialogs asynchronously.
pub(crate) struct DialogOutbox {
    next_id: u64,
    queued: VecDeque<HostDialogRequestDto>,
    completions: HashMap<u64, Box<dyn FnOnce(HostDialogResult) + Send>>,
    closed: bool,
}

impl Default for DialogOutbox {
    fn default() -> Self {
        Self {
            next_id: 1,
            queued: VecDeque::new(),
            completions: HashMap::new(),
            closed: false,
        }
    }
}

impl DialogOutbox {
    pub(crate) fn new_shared() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self::default()))
    }

    pub(crate) fn make_runner(outbox: Arc<Mutex<Self>>, wake: Wake) -> DialogRunner {
        Arc::new(move |request, origin, done| {
            let mut guard = outbox.lock().unwrap_or_else(|e| e.into_inner());
            if guard.closed {
                drop(guard);
                done(HostDialogResult::Cancelled);
                return;
            }
            let id = guard.next_id;
            guard.next_id = guard.next_id.wrapping_add(1).max(1);
            guard
                .queued
                .push_back(HostDialogRequestDto::from_request(id, origin, &request));
            guard.completions.insert(id, done);
            drop(guard);
            wake();
        })
    }

    pub(crate) fn has_queued(&self) -> bool {
        !self.queued.is_empty()
    }

    pub(crate) fn take_queued(&mut self) -> Vec<HostDialogRequestDto> {
        self.queued.drain(..).collect()
    }

    pub(crate) fn complete(&mut self, id: u64, result: HostDialogResult) -> bool {
        if let Some(done) = self.completions.remove(&id) {
            done(result);
            true
        } else {
            false
        }
    }

    /// Cancels every queued/in-flight host dialog BEFORE channels close in
    /// `rm_app_exit` so no worker or activity waits forever for an orphaned panel.
    pub(crate) fn cancel_all(&mut self) {
        self.closed = true;
        self.queued.clear();
        let pending: Vec<_> = self.completions.drain().map(|(_, cb)| cb).collect();
        for cb in pending {
            cb(HostDialogResult::Cancelled);
        }
    }
}

/// Maps monotonic `uint64_t` nanoseconds from Swift (`DispatchTime.now().uptimeNanoseconds`
/// or deterministic test timestamps) onto Rust [`Instant`] cleanly.
pub(crate) struct MonotonicClock {
    /// Captured together on the first non-zero timestamp so mapped instants
    /// never lag behind wall-clock monotonic time by startup duration.
    origin: Option<(u64, Instant)>,
    last_ns: u64,
}

impl MonotonicClock {
    pub(crate) fn new() -> Self {
        Self {
            origin: None,
            last_ns: 0,
        }
    }

    pub(crate) fn instant_from_ns(&mut self, now_ns: u64) -> Instant {
        if now_ns == 0 {
            return Instant::now();
        }
        let (origin_ns, origin_instant) =
            *self.origin.get_or_insert_with(|| (now_ns, Instant::now()));
        let clamped = now_ns.max(self.last_ns).max(origin_ns);
        self.last_ns = clamped;
        origin_instant + Duration::from_nanos(clamped - origin_ns)
    }

    pub(crate) fn ns_for_deadline(&self, now_ns: u64, delta: Duration) -> u64 {
        let base = if now_ns == 0 { self.last_ns } else { now_ns };
        base.saturating_add(delta.as_nanos().min(u64::MAX as u128) as u64)
    }
}

/// Tracks observable core state across ticks to emit a precise `u32` dirty mask.
#[derive(Default)]
pub(crate) struct CoreChangeTracker {
    initialized: bool,
    module: Option<Module>,
    has_library: bool,
    catalog_path: Option<PathBuf>,
    catalog_generation: u64,
    catalog_name: String,
    visible_count: usize,
    shown_version: u64,
    selected_photo: Option<PhotoId>,
    selected_count: usize,
    library_view: Option<LibraryView>,
    cell_style: u8,
    compare_pair: (Option<PhotoId>, Option<PhotoId>, bool),
    selected_ids_hash: u64,
    expanded_folders_hash: u64,
    selected_folders_hash: u64,
    selected_collection: Option<i64>,
    filter_hash: u64,
    thumb_revision: u64,
    screen_revision: u64,
    panels: (bool, bool, bool, bool, bool),
    session_flags: (bool, bool, bool, bool),
    develop_tab: Option<DevelopTab>,
    develop_view_flags: (bool, bool),
    develop_photo: Option<PhotoId>,
    develop_is_rendered: bool,
    develop_recipe: Option<Box<Recipe>>,
    develop_edit_fingerprint: (u64, u64, usize, u64, bool),
    develop_hdr_enabled: bool,
    develop_sdr_preview: bool,
    develop_hdr_due: bool,
    develop_can_undo: bool,
    develop_can_redo: bool,
    develop_loading: bool,
    develop_zoom: (bool, u32, u32, u32),
    develop_ai_status: (bool, u32),
    presets_hash: u64,
    surface_revision: u64,
    histogram_revision: u64,
    vectorscope_revision: u64,
    status_line: String,
    close_asking: bool,
    close_confirming: bool,
    close_waiting: bool,
    busy: bool,
}

impl CoreChangeTracker {
    pub(crate) fn compute_dirty(
        &mut self,
        core: &AppCore,
        thumbs_changed: bool,
        has_host_dialogs: bool,
    ) -> u32 {
        let mut mask = if !self.initialized {
            self.initialized = true;
            RM_DIRTY_WORKSPACE
                | RM_DIRTY_LIBRARY
                | RM_DIRTY_LIBRARY_THUMBS
                | RM_DIRTY_LIBRARY_SIDEBAR
                | RM_DIRTY_DEVELOP_PARAMS
                | RM_DIRTY_DEVELOP_SURFACE
                | RM_DIRTY_DEVELOP_PANELS
                | RM_DIRTY_SCOPES
                | RM_DIRTY_STATUS
                | RM_DIRTY_CLOSE_GUARD
                | RM_DIRTY_MENUS
        } else {
            0
        };

        let has_library = core.library.is_some();
        let catalog_path = core.library.as_ref().map(|l| {
            let CatalogLocation::File(path) = l.session.catalog().location();
            path.clone()
        });
        let catalog_generation = core.library.as_ref().map_or(0, |l| l.session.generation());
        let catalog_name = core
            .library
            .as_ref()
            .map(|l| l.session.catalog().location().name())
            .unwrap_or_default();
        let visible_count = core.library.as_ref().map_or(0, |l| l.shown_count());
        let shown_version = core.library.as_ref().map_or(0, |l| l.shown_version);
        let selected_photo = core.library.as_ref().and_then(|l| l.selected());
        let selected_ids_vec = core
            .library
            .as_ref()
            .map(|l| l.selected_ids())
            .unwrap_or_default();
        let selected_count = selected_ids_vec.len();
        let selected_ids_hash = {
            let mut h = DefaultHasher::new();
            for id in &selected_ids_vec {
                id.0.hash(&mut h);
            }
            h.finish()
        };
        let library_view = core.library.as_ref().map(|l| l.view);
        let cell_style = core.library.as_ref().map_or(0, |l| l.cell_style);
        let compare_pair = core.library.as_ref().map_or((None, None, false), |l| {
            (
                l.compare_select,
                l.compare_candidate,
                l.compare_active_candidate,
            )
        });
        let expanded_folders_hash = core.library.as_ref().map_or(0, |l| {
            let mut keys: Vec<&str> = l.expanded.iter().map(String::as_str).collect();
            keys.sort_unstable();
            let mut h = DefaultHasher::new();
            keys.hash(&mut h);
            h.finish()
        });
        let selected_folders_hash = core.library.as_ref().map_or(0, |l| {
            let mut keys: Vec<&str> = l
                .selected_folders
                .keys()
                .iter()
                .map(String::as_str)
                .collect();
            keys.sort_unstable();
            let mut h = DefaultHasher::new();
            keys.hash(&mut h);
            h.finish()
        });
        let selected_collection = core
            .library
            .as_ref()
            .and_then(|l| l.filters.collection.map(|id| id.0));
        let filter_hash = core.library.as_ref().map_or(0, |l| {
            let mut h = DefaultHasher::new();
            l.filters.enabled.hash(&mut h);
            l.filters.members.len().hash(&mut h);
            l.filters.previous_import.hash(&mut h);
            let mut flags: Vec<i32> = l.filters.flags.iter().copied().collect();
            flags.sort_unstable();
            flags.hash(&mut h);
            l.filters.rating.hash(&mut h);
            l.filters.query.hash(&mut h);
            let mut labels: Vec<String> = l
                .filters
                .labels
                .iter()
                .map(|lbl| format!("{lbl:?}"))
                .collect();
            labels.sort_unstable();
            labels.hash(&mut h);
            let mut meta_entries: Vec<(String, Vec<Option<&str>>)> = l
                .filters
                .metadata
                .iter()
                .map(|(attr, vals)| {
                    let mut v: Vec<Option<&str>> = vals.iter().map(|s| s.as_deref()).collect();
                    v.sort_unstable();
                    (format!("{attr:?}"), v)
                })
                .collect();
            meta_entries.sort_unstable();
            meta_entries.hash(&mut h);
            format!("{:?}", l.filters.sort).hash(&mut h);
            l.filters.reverse.hash(&mut h);
            h.finish()
        });
        let thumb_revision = core.library.as_ref().map_or(0, |l| l.cache.revision());
        let screen_revision = core.library.as_ref().map_or(0, |l| l.screen.revision());
        let panels = (
            core.panel_shown_core(WorkspacePanel::Left),
            core.panel_shown_core(WorkspacePanel::Right),
            core.panel_shown_core(WorkspacePanel::Filmstrip),
            core.panel_shown_core(WorkspacePanel::Presets),
            core.panel_shown_core(WorkspacePanel::Adjustments),
        );
        let session_flags = (
            core.session.auto_advance,
            core.session.auto_sync,
            core.clipboard.is_some(),
            core.previous_settings.is_some(),
        );
        let develop_tab = Some(core.panels.develop_tab);
        let develop_view_flags = (core.preview.clipping.any(), core.preview.before_only);
        let busy = core.activity.is_busy();

        if self.module != Some(core.module)
            || self.has_library != has_library
            || self.busy != busy
            || self.panels != panels
            || self.session_flags != session_flags
            || self.develop_tab != develop_tab
            || self.develop_view_flags != develop_view_flags
            || self.library_view != library_view
            || self.cell_style != cell_style
        {
            mask |= RM_DIRTY_WORKSPACE | RM_DIRTY_MENUS | RM_DIRTY_DEVELOP_PANELS;
        }
        if self.catalog_path != catalog_path
            || self.catalog_generation != catalog_generation
            || self.catalog_name != catalog_name
            || self.visible_count != visible_count
            || self.shown_version != shown_version
            || self.selected_photo != selected_photo
            || self.selected_count != selected_count
            || self.selected_ids_hash != selected_ids_hash
            || self.compare_pair != compare_pair
            || self.cell_style != cell_style
        {
            mask |=
                RM_DIRTY_LIBRARY | RM_DIRTY_LIBRARY_SIDEBAR | RM_DIRTY_WORKSPACE | RM_DIRTY_MENUS;
        }
        if self.expanded_folders_hash != expanded_folders_hash
            || self.selected_folders_hash != selected_folders_hash
            || self.selected_collection != selected_collection
            || self.filter_hash != filter_hash
        {
            mask |= RM_DIRTY_LIBRARY_SIDEBAR | RM_DIRTY_LIBRARY;
        }
        if thumbs_changed
            || self.thumb_revision != thumb_revision
            || self.screen_revision != screen_revision
        {
            mask |= RM_DIRTY_LIBRARY_THUMBS;
        }

        let recipe = core.document.edit.recipe();
        let meta = core.document.metadata.as_ref();
        let is_rendered = meta.is_some_and(|m| m.is_rendered());
        let recipe_changed = self.develop_recipe.as_deref() != Some(recipe);
        let hdr_enabled = recipe.hdr.enabled;
        let sdr_preview = core.preview.sdr_preview;
        let hdr_due = core.preview.hdr_headroom_due(recipe).is_some();
        let can_undo = core.can_undo_core();
        let can_redo = core.can_redo_core();
        let loading = core.document.loading();
        let (history_rows, history_idx) = core.document.edit.history().steps();
        let snapshots_hash = {
            let mut h = DefaultHasher::new();
            for s in &core.document.snapshots.list {
                s.id.hash(&mut h);
                s.name.hash(&mut h);
            }
            h.finish()
        };
        let develop_edit_fingerprint = (
            core.automation.revision,
            history_idx as u64,
            history_rows.len(),
            snapshots_hash,
            core.document.edit.save_state().needs_save(),
        );
        let develop_zoom = (
            core.preview.zoom.on,
            core.preview.zoom.level.to_bits(),
            core.preview.zoom.pan[0].to_bits(),
            core.preview.zoom.pan[1].to_bits(),
        );
        let develop_ai_status = match core.document.ai.status() {
            Some(rawmakase_app::ai_denoise::State::Queued) => (true, 0u32),
            Some(rawmakase_app::ai_denoise::State::Running(p)) => (true, p.to_bits()),
            Some(rawmakase_app::ai_denoise::State::Partial(_)) => (true, 1u32),
            Some(rawmakase_app::ai_denoise::State::Ready(_)) => (false, 2u32),
            Some(rawmakase_app::ai_denoise::State::Failed(_)) => (false, 3u32),
            None => (false, 0u32),
        };
        let presets_hash = {
            let mut h = DefaultHasher::new();
            core.presets.library.presets.len().hash(&mut h);
            core.presets.filter.hash(&mut h);
            core.looks.filter.hash(&mut h);
            core.presets.scanned.hash(&mut h);
            let mut favs: Vec<&str> = core
                .presets
                .favorites()
                .iter()
                .map(String::as_str)
                .collect();
            favs.sort_unstable();
            favs.hash(&mut h);
            h.finish()
        };

        if self.develop_photo != core.document.catalog_photo
            || self.develop_is_rendered != is_rendered
            || recipe_changed
            || self.develop_edit_fingerprint != develop_edit_fingerprint
            || self.develop_hdr_enabled != hdr_enabled
            || self.develop_sdr_preview != sdr_preview
            || self.develop_hdr_due != hdr_due
            || self.develop_can_undo != can_undo
            || self.develop_can_redo != can_redo
            || self.develop_loading != loading
            || self.develop_ai_status != develop_ai_status
        {
            mask |= RM_DIRTY_DEVELOP_PARAMS | RM_DIRTY_DEVELOP_PANELS | RM_DIRTY_MENUS;
        }
        if self.presets_hash != presets_hash || self.develop_zoom != develop_zoom {
            mask |= RM_DIRTY_DEVELOP_PANELS | RM_DIRTY_WORKSPACE;
        }
        if self.surface_revision != core.preview.surface_revision
            || self.develop_zoom != develop_zoom
        {
            mask |= RM_DIRTY_DEVELOP_SURFACE;
        }
        if self.histogram_revision != core.preview.histogram_revision
            || self.vectorscope_revision != core.preview.vectorscope_revision
            || self.surface_revision != core.preview.surface_revision
            || self.develop_hdr_enabled != hdr_enabled
            || self.develop_sdr_preview != sdr_preview
        {
            mask |= RM_DIRTY_SCOPES;
        }

        let status_line = core.messages.line().to_string();
        if self.status_line != status_line {
            mask |= RM_DIRTY_STATUS;
        }

        let asking = core.close.is_asking_to_quit();
        let confirming = core.close.is_confirming_work();
        let waiting = core.close.is_waiting_for_work();
        if self.close_asking != asking
            || self.close_confirming != confirming
            || self.close_waiting != waiting
        {
            mask |= RM_DIRTY_CLOSE_GUARD | RM_DIRTY_MENUS;
        }
        if has_host_dialogs {
            mask |= RM_DIRTY_HOST_DIALOGS;
        }

        self.module = Some(core.module);
        self.has_library = has_library;
        self.catalog_path = catalog_path;
        self.catalog_generation = catalog_generation;
        self.catalog_name = catalog_name;
        self.visible_count = visible_count;
        self.shown_version = shown_version;
        self.selected_photo = selected_photo;
        self.selected_count = selected_count;
        self.selected_ids_hash = selected_ids_hash;
        self.library_view = library_view;
        self.cell_style = cell_style;
        self.compare_pair = compare_pair;
        self.expanded_folders_hash = expanded_folders_hash;
        self.selected_folders_hash = selected_folders_hash;
        self.selected_collection = selected_collection;
        self.filter_hash = filter_hash;
        self.thumb_revision = thumb_revision;
        self.screen_revision = screen_revision;
        self.panels = panels;
        self.session_flags = session_flags;
        self.develop_tab = develop_tab;
        self.develop_view_flags = develop_view_flags;
        self.develop_photo = core.document.catalog_photo;
        self.develop_is_rendered = is_rendered;
        if recipe_changed {
            self.develop_recipe = Some(Box::new(recipe.clone()));
        }
        self.develop_edit_fingerprint = develop_edit_fingerprint;
        self.develop_hdr_enabled = hdr_enabled;
        self.develop_sdr_preview = sdr_preview;
        self.develop_hdr_due = hdr_due;
        self.develop_can_undo = can_undo;
        self.develop_can_redo = can_redo;
        self.develop_loading = loading;
        self.develop_zoom = develop_zoom;
        self.develop_ai_status = develop_ai_status;
        self.presets_hash = presets_hash;
        self.surface_revision = core.preview.surface_revision;
        self.histogram_revision = core.preview.histogram_revision;
        self.vectorscope_revision = core.preview.vectorscope_revision;
        self.status_line = status_line;
        self.close_asking = asking;
        self.close_confirming = confirming;
        self.close_waiting = waiting;
        self.busy = busy;

        mask
    }
}
