//! Host wake coalescing (`DispatchSourceUserDataOr` on macOS), pending host
//! dialog outbox with shutdown cancellation, monotonic clock adapter, and
//! per-tick dirty-mask tracker.
use crate::snapshot::HostDialogRequestDto;
use crate::{
    RM_DIRTY_CLOSE_GUARD, RM_DIRTY_DEVELOP_PARAMS, RM_DIRTY_DEVELOP_SURFACE, RM_DIRTY_HOST_DIALOGS,
    RM_DIRTY_LIBRARY, RM_DIRTY_LIBRARY_THUMBS, RM_DIRTY_MENUS, RM_DIRTY_STATUS, RM_DIRTY_WORKSPACE,
    RmWakeCallback,
};
use rawmakase_app::app::core::AppCore;
use rawmakase_app::app::shell::host::{DialogRunner, HostDialogResult, Wake};
use rawmakase_app::catalog::{CatalogLocation, PhotoId};
use rawmakase_app::model::params::ParameterId;
use rawmakase_app::session::Module;
use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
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
    selected_photo: Option<PhotoId>,
    thumb_revision: u64,
    develop_photo: Option<PhotoId>,
    develop_is_rendered: bool,
    develop_exposure: u32,
    develop_temp: u32,
    develop_tint: u32,
    develop_contrast: u32,
    develop_hdr_due: bool,
    develop_can_undo: bool,
    develop_can_redo: bool,
    develop_loading: bool,
    surface_revision: u64,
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
                | RM_DIRTY_DEVELOP_PARAMS
                | RM_DIRTY_DEVELOP_SURFACE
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
        let selected_photo = core.library.as_ref().and_then(|l| l.selected());
        let thumb_revision = core.library.as_ref().map_or(0, |l| l.cache.revision());
        let busy = core.activity.is_busy();

        if self.module != Some(core.module) || self.has_library != has_library || self.busy != busy
        {
            mask |= RM_DIRTY_WORKSPACE | RM_DIRTY_MENUS;
        }
        if self.catalog_path != catalog_path
            || self.catalog_generation != catalog_generation
            || self.catalog_name != catalog_name
            || self.visible_count != visible_count
            || self.selected_photo != selected_photo
        {
            mask |= RM_DIRTY_LIBRARY | RM_DIRTY_WORKSPACE | RM_DIRTY_MENUS;
        }
        if thumbs_changed || self.thumb_revision != thumb_revision {
            mask |= RM_DIRTY_LIBRARY_THUMBS;
        }

        let recipe = core.document.edit.recipe();
        let meta = core.document.metadata.as_ref();
        let is_rendered = meta.is_some_and(|m| m.is_rendered());
        let temp_id = ParameterId::Temperature.for_photo(meta);
        let tint_id = ParameterId::Tint.for_photo(meta);
        let exp = ParameterId::Exposure.value(recipe).to_bits();
        let temp = temp_id.value(recipe).to_bits();
        let tint = tint_id.value(recipe).to_bits();
        let contrast = ParameterId::Contrast.value(recipe).to_bits();
        let hdr_due = core.preview.hdr_headroom_due(recipe).is_some();
        let can_undo = core.can_undo_core();
        let can_redo = core.can_redo_core();
        let loading = core.document.loading();
        if self.develop_photo != core.document.catalog_photo
            || self.develop_is_rendered != is_rendered
            || self.develop_exposure != exp
            || self.develop_temp != temp
            || self.develop_tint != tint
            || self.develop_contrast != contrast
            || self.develop_hdr_due != hdr_due
            || self.develop_can_undo != can_undo
            || self.develop_can_redo != can_redo
            || self.develop_loading != loading
        {
            mask |= RM_DIRTY_DEVELOP_PARAMS | RM_DIRTY_MENUS;
        }
        if self.surface_revision != core.preview.surface_revision {
            mask |= RM_DIRTY_DEVELOP_SURFACE;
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
        self.selected_photo = selected_photo;
        self.thumb_revision = thumb_revision;
        self.develop_photo = core.document.catalog_photo;
        self.develop_is_rendered = is_rendered;
        self.develop_exposure = exp;
        self.develop_temp = temp;
        self.develop_tint = tint;
        self.develop_contrast = contrast;
        self.develop_hdr_due = hdr_due;
        self.develop_can_undo = can_undo;
        self.develop_can_redo = can_redo;
        self.develop_loading = loading;
        self.surface_revision = core.preview.surface_revision;
        self.status_line = status_line;
        self.close_asking = asking;
        self.close_confirming = confirming;
        self.close_waiting = waiting;
        self.busy = busy;

        mask
    }
}
