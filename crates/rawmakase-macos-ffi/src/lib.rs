//! C ABI bridge and Metal/HDR viewport presenter for the native macOS
//! RAWmakase frontend (`macos/`).
//!
//! Every `rm_app_*` entry point enforces:
//! - Main-thread / owner-thread affinity (`RM_STATUS_WRONG_THREAD` otherwise).
//! - Non-reentrant exclusive mutable access via [`EntryGuard`] (`debug_assert!`
//!   in debug builds; `RM_STATUS_REENTRANT` in release, or when probed by
//!   `rm_test_trigger_reentrancy`).
//! - `std::panic::catch_unwind` across the C ABI boundary: on panic the handle
//!   is marked poisoned (`RM_STATUS_POISONED` on every subsequent call) and
//!   [`rm_app_emergency_cleanup`] runs without ever flushing dirty edits or
//!   marking a clean exit in `session.lock`.
#![allow(clippy::missing_safety_doc)]

mod commands;
mod host;
mod images;
mod snapshot;
mod viewport;

use crate::commands::{
    MacosCommand, apply_named_param, dispatch_command, dispatch_key_event, set_filmstrip_demand,
};
use crate::host::{CoreChangeTracker, DialogOutbox, MonotonicClock, WakeBridge};
use crate::images::{ThumbnailPixelStore, release_owned_pixels};
use crate::snapshot::{
    HostDialogCompletionDto, LibraryPhotoRowDto, LibraryRangeDto, MenuItemStateDto, action_name,
    build_curve_histogram_data, build_develop_inspector_snapshot, build_develop_sidebar_snapshot,
    build_histogram_data, build_library_sidebar_snapshot, build_workspace_snapshot,
    parse_action_name, render_vectorscope_rgba8,
};
use crate::viewport::ViewportPresenter;
use rawmakase_app::app::core::{AppCore, BootstrapConfig};
use rawmakase_app::app::develop::gestures::HoldKind;
use rawmakase_app::app::driver::{self, HeadlessHost};
use rawmakase_app::app::library::screen::ScreenSlot;
use rawmakase_app::app::library::textures::{PreviewSlot, SlotDemand};
use rawmakase_app::app::preferences::session::Session;
use rawmakase_app::app::shell::close::{PendingModal, QuitDecision};
use rawmakase_app::app::shell::commands::types::Param;
use rawmakase_app::app::shell::host::{DialogOrigin, HostState};
use rawmakase_app::app::shell::menu_core::MenuContext;
use rawmakase_app::app::work_core::DEADLINE;
use rawmakase_app::catalog::PhotoId;
use rawmakase_app::edit_session::GestureId;
use rawmakase_app::edit_session::history::Step;
use rawmakase_app::model::params::ParameterId;
use rawmakase_app::platform::menu::Action as MenuAction;
use rawmakase_app::session::{Module, PanelChange, WorkspacePanel};
use rawmakase_desktop_cli::{DispatchOutcome, GuiLaunch, try_run};
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

static PENDING_LAUNCH: Mutex<Option<GuiLaunch>> = Mutex::new(None);

pub const RM_ABI_VERSION: u32 = 2;

pub const RM_STATUS_OK: i32 = 0;
pub const RM_STATUS_NULL_ARG: i32 = 1;
pub const RM_STATUS_WRONG_THREAD: i32 = 2;
pub const RM_STATUS_REENTRANT: i32 = 3;
pub const RM_STATUS_PANIC: i32 = 4;
pub const RM_STATUS_POISONED: i32 = 5;
pub const RM_STATUS_ERROR: i32 = 6;
pub const RM_STATUS_UNSUPPORTED: i32 = 7;

pub const RM_QUIT_NONE: u32 = 0;
pub const RM_QUIT_ALLOW: u32 = 1;
pub const RM_QUIT_EXIT_NOW: u32 = 2;
pub const RM_QUIT_DEFER_CONFIRM_QUIT: u32 = 3;
pub const RM_QUIT_DEFER_PENDING_WORK: u32 = 4;

pub const RM_DIRTY_WORKSPACE: u32 = 1 << 0;
pub const RM_DIRTY_LIBRARY: u32 = 1 << 1;
pub const RM_DIRTY_LIBRARY_THUMBS: u32 = 1 << 2;
pub const RM_DIRTY_DEVELOP_PARAMS: u32 = 1 << 3;
pub const RM_DIRTY_DEVELOP_SURFACE: u32 = 1 << 4;
pub const RM_DIRTY_STATUS: u32 = 1 << 5;
pub const RM_DIRTY_CLOSE_GUARD: u32 = 1 << 6;
pub const RM_DIRTY_HOST_DIALOGS: u32 = 1 << 7;
pub const RM_DIRTY_MENUS: u32 = 1 << 8;
pub const RM_DIRTY_SCOPES: u32 = 1 << 9;
pub const RM_DIRTY_LIBRARY_SIDEBAR: u32 = 1 << 10;
pub const RM_DIRTY_DEVELOP_PANELS: u32 = 1 << 11;

pub const RM_SCREEN_SLOT_COMPARE: u32 = 0;
pub const RM_SCREEN_SLOT_SURVEY: u32 = 1;

pub const RM_DIALOG_ORIGIN_MAIN_WINDOW: u32 = 0;
pub const RM_DIALOG_ORIGIN_PREFERENCES_WINDOW: u32 = 1;

pub const RM_PARAM_EXPOSURE: u32 = 0;
pub const RM_PARAM_TEMPERATURE: u32 = 1;
pub const RM_PARAM_TINT: u32 = 2;
pub const RM_PARAM_CONTRAST: u32 = 3;

pub type RmWakeCallback = extern "C" fn(*mut c_void);
pub type RmTestReentryCallback = extern "C" fn(*mut c_void);

#[repr(C)]
pub struct RmAbiLayoutInfo {
    pub abi_version: u32,
    pub host_state_size: u32,
    pub host_state_align: u32,
    pub host_state_off_visible: u32,
    pub host_state_off_display_hdr_current: u32,
    pub tick_outcome_size: u32,
    pub tick_outcome_align: u32,
    pub tick_outcome_off_quit_decision: u32,
    pub tick_outcome_off_next_deadline_ns: u32,
    pub bytes_size: u32,
    pub bytes_align: u32,
    pub image_buffer_size: u32,
    pub image_buffer_align: u32,
    pub image_buffer_off_generation: u32,
    pub image_buffer_off_owner: u32,
    pub viewport_config_size: u32,
    pub viewport_config_align: u32,
    pub histogram_data_size: u32,
    pub histogram_data_align: u32,
    pub histogram_data_off_hdr_bins: u32,
    pub histogram_data_off_revision: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RmHostState {
    pub now_ns: u64,
    pub visible: bool,
    pub focused: bool,
    pub pointer_down: bool,
    pub text_focused: bool,
    pub fullscreen: bool,
    pub _pad0: [u8; 3],
    pub display_hdr_current: f32,
    pub display_hdr_potential: f32,
    pub backing_scale: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RmTickOutcome {
    pub dirty_mask: u32,
    pub quit_decision: u32,
    pub schedule_immediate: bool,
    pub has_next_deadline: bool,
    pub has_pending_quit_work: bool,
    pub _pad0: u8,
    pub next_deadline_ns: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RmBytes {
    pub ptr: *mut u8,
    pub len: usize,
    pub cap: usize,
}

impl RmBytes {
    fn from_vec(mut bytes: Vec<u8>) -> Self {
        let ptr = bytes.as_mut_ptr();
        let len = bytes.len();
        let cap = bytes.capacity();
        std::mem::forget(bytes);
        Self { ptr, len, cap }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RmImageBuffer {
    pub pixels: *const u8,
    pub len: usize,
    pub width: u32,
    pub height: u32,
    pub bytes_per_row: u32,
    pub _pad0: u32,
    pub generation: u64,
    pub owner: *mut c_void,
}

impl Default for RmImageBuffer {
    fn default() -> Self {
        Self {
            pixels: std::ptr::null(),
            len: 0,
            width: 0,
            height: 0,
            bytes_per_row: 0,
            _pad0: 0,
            generation: 0,
            owner: std::ptr::null_mut(),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RmViewportConfig {
    pub width_px: u32,
    pub height_px: u32,
    pub backing_scale: f32,
    pub hdr_current: f32,
    pub hdr_potential: f32,
    pub in_live_resize: bool,
    pub _pad0: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RmHistogramData {
    pub r: [u32; 256],
    pub g: [u32; 256],
    pub b: [u32; 256],
    pub luma: [u32; 256],
    pub hdr_r: [u32; 256],
    pub hdr_g: [u32; 256],
    pub hdr_b: [u32; 256],
    pub hdr_luma: [u32; 256],
    pub hdr_bins: u32,
    pub hdr_stops: f32,
    pub hdr_headroom_stops: f32,
    pub hdr_active: bool,
    pub shadow_clip: bool,
    pub highlight_clip: bool,
    pub _pad0: u8,
    pub revision: u64,
}

impl Default for RmHistogramData {
    fn default() -> Self {
        Self {
            r: [0; 256],
            g: [0; 256],
            b: [0; 256],
            luma: [0; 256],
            hdr_r: [0; 256],
            hdr_g: [0; 256],
            hdr_b: [0; 256],
            hdr_luma: [0; 256],
            hdr_bins: 0,
            hdr_stops: 0.0,
            hdr_headroom_stops: 0.0,
            hdr_active: false,
            shadow_clip: false,
            highlight_clip: false,
            _pad0: 0,
            revision: 0,
        }
    }
}

/// Opaque main-thread-affine application handle owned by Swift's `@MainActor AppRuntime`.
pub struct RmApp {
    owner_thread: ThreadId,
    entered: AtomicBool,
    poisoned: AtomicBool,
    exited: bool,
    last_error: Mutex<Option<String>>,
    active_gestures: HashMap<u64, GestureId>,
    wake: WakeBridge,
    dialogs: Arc<Mutex<DialogOutbox>>,
    clock: MonotonicClock,
    tracker: CoreChangeTracker,
    thumbs: ThumbnailPixelStore,
    presenter: ViewportPresenter,
    core: Box<AppCore>,
}

/// Releases `RmApp::entered` on scope exit via raw pointer so no shared
/// reference aliases the `&mut RmApp` created inside [`with_app`].
struct EntryGuard(*const AtomicBool);

impl Drop for EntryGuard {
    fn drop(&mut self) {
        // SAFETY: `RmApp` outlives `EntryGuard` (never destroyed during an active
        // call) and the `&mut RmApp` borrow has already ended before `Drop` runs.
        unsafe { (*self.0).store(false, Ordering::Release) };
    }
}

fn format_panic_payload(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "internal panic".to_string()
    }
}

impl RmApp {
    fn check_owner_thread(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            // Enforce owner thread match; in production Swift runs on `@MainActor`.
            std::thread::current().id() == self.owner_thread
        }
        #[cfg(not(target_os = "macos"))]
        {
            std::thread::current().id() == self.owner_thread
        }
    }

    fn emergency_cleanup_inner(&mut self) {
        // NEVER flush dirty edits or call `session.mark_clean_exit()` here!
        // `session.lock` intentionally stays dirty so next launch triggers
        // LaunchGuard crash recovery.
        self.wake.disable();
        self.dialogs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel_all();
        self.core.cancel_core_jobs();
        self.core.preview.task.invalidate();
        self.core.close_core_channels();
        self.core.extensions.kill_remaining();
        self.core.preview.clear_document();
        self.thumbs.clear();
        self.presenter.detach_layer();
    }
}

fn with_app<F>(app: *mut RmApp, allow_exited: bool, f: F) -> i32
where
    F: FnOnce(&mut RmApp) -> i32,
{
    if app.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    // SAFETY: Caller passes a valid non-null `RmApp` pointer until `rm_app_destroy`.
    let entered_ptr = unsafe { std::ptr::addr_of!((*app).entered) };
    {
        let app_ref = unsafe { &*app };
        if !app_ref.check_owner_thread() {
            return RM_STATUS_WRONG_THREAD;
        }
        if app_ref.poisoned.load(Ordering::Acquire) {
            return RM_STATUS_POISONED;
        }
        if app_ref
            .entered
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return RM_STATUS_REENTRANT;
        }
    }
    let _guard = EntryGuard(entered_ptr);
    // SAFETY: Exclusivity is guaranteed by owner-thread check + `EntryGuard`,
    // and the shared `app_ref` borrow above has ended.
    let app_mut = unsafe { &mut *app };
    if app_mut.exited && !allow_exited {
        return RM_STATUS_ERROR;
    }
    match catch_unwind(AssertUnwindSafe(|| f(app_mut))) {
        Ok(status) => status,
        Err(payload) => {
            let msg = format_panic_payload(payload);
            eprintln!("RAWmakase FFI panic: {msg}");
            *app_mut.last_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg);
            app_mut.poisoned.store(true, Ordering::Release);
            let _ = catch_unwind(AssertUnwindSafe(|| {
                app_mut.emergency_cleanup_inner();
            }));
            RM_STATUS_PANIC
        }
    }
}

fn quit_decision_to_u32(decision: Option<QuitDecision>) -> u32 {
    match decision {
        None => RM_QUIT_NONE,
        Some(QuitDecision::Allow) => RM_QUIT_ALLOW,
        Some(QuitDecision::ExitNow) => RM_QUIT_EXIT_NOW,
        Some(QuitDecision::Defer(PendingModal::ConfirmQuit)) => RM_QUIT_DEFER_CONFIRM_QUIT,
        Some(QuitDecision::Defer(PendingModal::PendingWork)) => RM_QUIT_DEFER_PENDING_WORK,
    }
}

fn decode_origin(origin: u32) -> DialogOrigin {
    match origin {
        RM_DIALOG_ORIGIN_PREFERENCES_WINDOW => DialogOrigin::PreferencesWindow,
        _ => DialogOrigin::MainWindow,
    }
}

fn decode_param(param: u32) -> Option<(Param, &'static str)> {
    match param {
        RM_PARAM_EXPOSURE => Some((Param::Setting(ParameterId::Exposure), "Exposure")),
        RM_PARAM_TEMPERATURE => Some((Param::Setting(ParameterId::Temperature), "Temperature")),
        RM_PARAM_TINT => Some((Param::Setting(ParameterId::Tint), "Tint")),
        RM_PARAM_CONTRAST => Some((Param::Setting(ParameterId::Contrast), "Contrast")),
        _ => None,
    }
}

fn write_json_out<T: serde::Serialize>(val: &T, out: *mut RmBytes) -> i32 {
    if out.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    match serde_json::to_vec(val) {
        Ok(bytes) => {
            unsafe {
                *out = RmBytes::from_vec(bytes);
            }
            RM_STATUS_OK
        }
        Err(_) => RM_STATUS_ERROR,
    }
}

unsafe fn cstr_to_string(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_abi_layout_info(out: *mut RmAbiLayoutInfo) {
    if out.is_null() {
        return;
    }
    unsafe {
        *out = RmAbiLayoutInfo {
            abi_version: RM_ABI_VERSION,
            host_state_size: std::mem::size_of::<RmHostState>() as u32,
            host_state_align: std::mem::align_of::<RmHostState>() as u32,
            host_state_off_visible: std::mem::offset_of!(RmHostState, visible) as u32,
            host_state_off_display_hdr_current: std::mem::offset_of!(
                RmHostState,
                display_hdr_current
            ) as u32,
            tick_outcome_size: std::mem::size_of::<RmTickOutcome>() as u32,
            tick_outcome_align: std::mem::align_of::<RmTickOutcome>() as u32,
            tick_outcome_off_quit_decision: std::mem::offset_of!(RmTickOutcome, quit_decision)
                as u32,
            tick_outcome_off_next_deadline_ns: std::mem::offset_of!(RmTickOutcome, next_deadline_ns)
                as u32,
            bytes_size: std::mem::size_of::<RmBytes>() as u32,
            bytes_align: std::mem::align_of::<RmBytes>() as u32,
            image_buffer_size: std::mem::size_of::<RmImageBuffer>() as u32,
            image_buffer_align: std::mem::align_of::<RmImageBuffer>() as u32,
            image_buffer_off_generation: std::mem::offset_of!(RmImageBuffer, generation) as u32,
            image_buffer_off_owner: std::mem::offset_of!(RmImageBuffer, owner) as u32,
            viewport_config_size: std::mem::size_of::<RmViewportConfig>() as u32,
            viewport_config_align: std::mem::align_of::<RmViewportConfig>() as u32,
            histogram_data_size: std::mem::size_of::<RmHistogramData>() as u32,
            histogram_data_align: std::mem::align_of::<RmHistogramData>() as u32,
            histogram_data_off_hdr_bins: std::mem::offset_of!(RmHistogramData, hdr_bins) as u32,
            histogram_data_off_revision: std::mem::offset_of!(RmHistogramData, revision) as u32,
        };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_cli_try_run(
    _argc: i32,
    _argv: *const *const c_char,
    out_exit_code: *mut i32,
) -> i32 {
    let result = catch_unwind(AssertUnwindSafe(|| match try_run(None) {
        Ok(DispatchOutcome::Handled) => (1, 0),
        Ok(DispatchOutcome::Exited(code)) => (1, code),
        Ok(DispatchOutcome::LaunchGui(gui)) => {
            rawmakase_app::app::shell::crash_log::install();
            *PENDING_LAUNCH.lock().unwrap_or_else(|e| e.into_inner()) = Some(*gui);
            (0, 0)
        }
        Err(e) => {
            eprintln!("error: {e:#}");
            (1, 1)
        }
    }));
    match result {
        Ok((handled, code)) => {
            if !out_exit_code.is_null() {
                unsafe {
                    *out_exit_code = code;
                }
            }
            handled
        }
        Err(_) => {
            if !out_exit_code.is_null() {
                unsafe {
                    *out_exit_code = 1;
                }
            }
            1
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_app_create(
    wake_cb: Option<RmWakeCallback>,
    wake_ctx: *mut c_void,
    session_file_utf8: *const c_char,
    isolated_test: bool,
    out_app: *mut *mut RmApp,
) -> i32 {
    if out_app.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let now = Instant::now();
        let wake = WakeBridge::new(wake_cb, wake_ctx);
        let wake_fn = wake.wake();
        let dialogs = DialogOutbox::new_shared();
        let dialog_runner = DialogOutbox::make_runner(Arc::clone(&dialogs), wake_fn.clone());

        let (session, session_file, libraries, launch, launch_path) = if isolated_test {
            let explicit_session = unsafe { cstr_to_string(session_file_utf8) }.map(PathBuf::from);
            (
                Session::default(),
                explicit_session,
                rawmakase_app::libraries::Libraries::default(),
                None,
                None,
            )
        } else {
            let file = unsafe { cstr_to_string(session_file_utf8) }
                .map(PathBuf::from)
                .unwrap_or_else(|| rawmakase_app::environment::data_dir().join("session.json"));
            let session = std::fs::read_to_string(&file)
                .ok()
                .and_then(|s| serde_json::from_str::<Session>(&s).ok())
                .unwrap_or_default();
            if let Some(gui) = PENDING_LAUNCH
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                (
                    session,
                    Some(file),
                    gui.libraries,
                    Some(gui.launch),
                    gui.path,
                )
            } else {
                let libraries = rawmakase_app::environment::libraries();
                (
                    session,
                    Some(file),
                    libraries,
                    Some(rawmakase_app::updates::Launch {
                        arguments: Vec::new(),
                        receipt: None,
                        error: None,
                        failure: None,
                    }),
                    None,
                )
            }
        };

        let onboarding_shown = !session.onboarding_done;

        let (presenter, backend) = ViewportPresenter::create_with_backend(isolated_test);
        let mut boot = AppCore::bootstrap(BootstrapConfig {
            wake: wake_fn,
            now,
            dialog_runner,
            session,
            session_file,
            backend,
            libraries,
            launch,
            onboarding_shown,
        });
        boot.core.module = Module::Library;
        if !isolated_test {
            boot.core.reload_presets_core();
        }

        // Open CLI path argument, last catalog, or default catalog on first launch.
        if !isolated_test {
            let initial = launch_path.or_else(|| boot.last.clone());
            if let Some(path) = initial {
                if path.extension().is_some_and(|e| e == "rawmakase") {
                    boot.core.open_catalog_headless(path, false);
                } else {
                    boot.core.load_raw_headless(path, None);
                    boot.core.module = Module::Develop;
                }
            } else if boot.first_catalog {
                let default_path = boot.core.default_catalog();
                boot.core.open_catalog_headless(default_path, true);
            }
        }

        Box::new(RmApp {
            owner_thread: std::thread::current().id(),
            entered: AtomicBool::new(false),
            poisoned: AtomicBool::new(false),
            exited: false,
            last_error: Mutex::new(None),
            active_gestures: HashMap::new(),
            wake,
            dialogs,
            clock: MonotonicClock::new(),
            tracker: CoreChangeTracker::default(),
            thumbs: ThumbnailPixelStore::default(),
            presenter,
            core: boot.core,
        })
    }));
    match result {
        Ok(boxed) => {
            unsafe {
                *out_app = Box::into_raw(boxed);
            }
            RM_STATUS_OK
        }
        Err(_) => RM_STATUS_PANIC,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_app_emergency_cleanup(app: *mut RmApp) {
    if app.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let entered_ptr = unsafe { std::ptr::addr_of!((*app).entered) };
        let acquired = {
            let app_ref = unsafe { &*app };
            if !app_ref.check_owner_thread() {
                return;
            }
            app_ref.poisoned.store(true, Ordering::Release);
            let ok = app_ref
                .entered
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok();
            if !ok {
                app_ref.wake.disable();
                app_ref
                    .dialogs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .cancel_all();
            }
            ok
        };
        if acquired {
            let _guard = EntryGuard(entered_ptr);
            let app_mut = unsafe { &mut *app };
            app_mut.emergency_cleanup_inner();
        }
    }));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_app_last_error(app: *mut RmApp, out_utf8: *mut RmBytes) -> i32 {
    if app.is_null() || out_utf8.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let app_ref = unsafe { &*app };
        if !app_ref.check_owner_thread() {
            return RM_STATUS_WRONG_THREAD;
        }
        let text = app_ref
            .last_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .unwrap_or_default();
        unsafe {
            *out_utf8 = RmBytes::from_vec(text.into_bytes());
        }
        RM_STATUS_OK
    }));
    result.unwrap_or(RM_STATUS_PANIC)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_app_destroy(app: *mut RmApp) {
    if app.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Swift calls `rm_app_destroy` once on `@MainActor` after
        // `rm_app_exit` or `rm_app_emergency_cleanup` and never touches the handle again.
        let mut boxed = unsafe { Box::from_raw(app) };
        debug_assert!(
            boxed.check_owner_thread(),
            "rm_app_destroy must be called on the owner thread"
        );
        boxed.wake.disable();
        boxed
            .dialogs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel_all();
        if !boxed.exited && !boxed.poisoned.load(Ordering::Acquire) {
            boxed.emergency_cleanup_inner();
        } else {
            boxed.presenter.detach_layer();
        }
        drop(boxed);
    }));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_app_tick(
    app: *mut RmApp,
    host_in: *const RmHostState,
    out_outcome: *mut RmTickOutcome,
) -> i32 {
    if host_in.is_null() || out_outcome.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    let host_c = unsafe { *host_in };
    with_app(app, false, |app| {
        let now = app.clock.instant_from_ns(host_c.now_ns);
        app.core
            .set_hdr_display_headless(host_c.display_hdr_current, host_c.display_hdr_potential);
        if host_c.visible
            && let Some(receipt) = app.core.updates.receipt.take()
        {
            std::thread::spawn(move || {
                let _ = receipt.acknowledge();
            });
        }
        let state = HostState {
            now,
            visible: host_c.visible,
            focused: host_c.focused,
            pointer_down: host_c.pointer_down,
            text_focused: host_c.text_focused,
            closing: false,
        };
        let schedule = {
            let mut host = HeadlessHost(&mut app.core);
            driver::tick(&mut host, state)
        };
        app.core.poll_headless_scopes();
        app.active_gestures
            .retain(|_, id| app.core.gestures.contains(*id));
        app.presenter.poll_completed();
        let thumbs_changed = app
            .core
            .library
            .as_mut()
            .is_some_and(|lib| app.thumbs.sync_from_library(lib));
        let quit_decision = {
            let mut host = HeadlessHost(&mut app.core);
            driver::poll_quit_decision(&mut host)
        };
        let has_pending_quit_work = {
            let host = HeadlessHost(&mut app.core);
            driver::quitting_would_cut_off_work(&host) || app.core.close.confirm_quit()
        };
        let has_dialogs = app
            .dialogs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .has_queued();
        let dirty_mask = app
            .tracker
            .compute_dirty(&app.core, thumbs_changed, has_dialogs);

        let (has_next_deadline, next_deadline_ns) = match schedule.next_deadline {
            Some(delta) => (true, app.clock.ns_for_deadline(host_c.now_ns, delta)),
            None => (false, 0),
        };
        unsafe {
            *out_outcome = RmTickOutcome {
                dirty_mask,
                quit_decision: quit_decision_to_u32(quit_decision),
                schedule_immediate: schedule.immediate,
                has_next_deadline,
                has_pending_quit_work,
                _pad0: 0,
                next_deadline_ns,
            };
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_app_snapshot_json(app: *mut RmApp, out_json: *mut RmBytes) -> i32 {
    with_app(app, false, |app| {
        let dto = build_workspace_snapshot(&app.core);
        write_json_out(&dto, out_json)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_bytes_free(bytes: RmBytes) {
    if bytes.ptr.is_null() || bytes.cap == 0 {
        return;
    }
    // SAFETY: `bytes` originated from `RmBytes::from_vec`.
    unsafe {
        let _ = Vec::from_raw_parts(bytes.ptr, bytes.len, bytes.cap);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_buffer_release(owner: *mut c_void) {
    unsafe { release_owned_pixels(owner) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_library_visible_count(app: *mut RmApp, out_count: *mut u64) -> i32 {
    if out_count.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        let count = app
            .core
            .library
            .as_ref()
            .map_or(0, |l| l.shown_count() as u64);
        unsafe {
            *out_count = count;
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_library_fetch_range_json(
    app: *mut RmApp,
    offset: u64,
    limit: u64,
    out_json: *mut RmBytes,
) -> i32 {
    with_app(app, false, |app| {
        let Some(library) = &app.core.library else {
            return write_json_out(
                &LibraryRangeDto {
                    total: 0,
                    offset,
                    items: Vec::new(),
                },
                out_json,
            );
        };
        let photos = library.session.photos();
        let total = library.visible.len() as u64;
        let start = (offset as usize).min(library.visible.len());
        let end = start
            .saturating_add(limit as usize)
            .min(library.visible.len());
        let mut items = Vec::with_capacity(end.saturating_sub(start));
        let active_id = library.selected();
        for &idx in &library.visible[start..end] {
            if let Some(photo) = photos.get(idx) {
                let id = photo.id;
                let file_name = photo
                    .path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let stack_count = photo.stack.as_ref().map_or(0, |s| s.count as u32);
                let stack_collapsed = photo.stack.as_ref().is_some_and(|s| s.collapsed);
                let cell_details = if let Some(Some(info)) = library.cell_info.get(&id) {
                    let mut parts = Vec::new();
                    if let Some(dim) = info.dimensions_text() {
                        parts.push(dim);
                    }
                    if let Some(exp) = info.exposure_text() {
                        parts.push(exp);
                    }
                    parts.join(" · ")
                } else {
                    let mut parts = Vec::new();
                    if !photo.format.is_empty() {
                        parts.push(photo.format.to_ascii_uppercase());
                    }
                    if !photo.captured.is_empty() {
                        parts.push(photo.capture_text());
                    }
                    parts.join(" · ")
                };
                items.push(LibraryPhotoRowDto {
                    id: id.0,
                    file_name,
                    rating: photo.rating.clamp(0, 5) as u8,
                    flag: photo.flag.clamp(-1, 1) as i8,
                    label: photo.label.clone(),
                    copy_name: photo.copy_name.clone(),
                    selected: library.is_selected(id),
                    active: active_id == Some(id),
                    has_edits: library.cache.has_edited(id) || photo.has_lightroom_edits,
                    missing: !library.is_available(&photo.path),
                    stack_count,
                    stack_collapsed,
                    is_virtual_copy: photo.master.is_some(),
                    cell_details,
                });
            }
        }
        write_json_out(
            &LibraryRangeDto {
                total,
                offset,
                items,
            },
            out_json,
        )
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_library_set_grid_demand(
    app: *mut RmApp,
    photo_ids: *const i64,
    count: usize,
    _target_edge_px: u32,
) -> i32 {
    with_app(app, false, |app| {
        let Some(library) = &mut app.core.library else {
            return RM_STATUS_OK;
        };
        if count == 0 || photo_ids.is_null() {
            library.clear_preview_slot(PreviewSlot::Grid);
            return RM_STATUS_OK;
        }
        let ids = unsafe { std::slice::from_raw_parts(photo_ids, count) };
        let mut files = HashSet::with_capacity(ids.len());
        let mut photos = HashSet::with_capacity(ids.len());
        let mut photo_clones = Vec::with_capacity(ids.len());
        for &raw_id in ids {
            let pid = PhotoId(raw_id);
            if let Some(photo) = library.photo(pid) {
                files.insert(photo.path.clone());
                photos.insert(pid);
                photo_clones.push(photo.clone());
            }
        }
        library.set_preview_demand(
            PreviewSlot::Grid,
            SlotDemand {
                files,
                photos,
                shown_at_once: ids.len(),
            },
        );
        for photo in &photo_clones {
            library.request_previews_in(PreviewSlot::Grid, photo);
        }
        library.poll_previews();
        let _ = app.thumbs.sync_from_library(library);
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_library_set_filmstrip_demand(
    app: *mut RmApp,
    photo_ids: *const i64,
    count: usize,
    _target_edge_px: u32,
) -> i32 {
    with_app(app, false, |app| {
        let ids = if count == 0 || photo_ids.is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(photo_ids, count) }
        };
        set_filmstrip_demand(&mut app.core, &mut app.thumbs, ids);
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_library_select_photo(app: *mut RmApp, photo_id: i64) -> i32 {
    with_app(app, false, |app| {
        let mut loupe_target = None;
        if let Some(library) = &mut app.core.library {
            let target = if photo_id > 0 {
                Some(PhotoId(photo_id))
            } else {
                None
            };
            library.select(target);
            if library.loupe_open()
                && let Some(id) = library.selected()
                && let Some(photo) = library.photo(id)
            {
                loupe_target = Some((id, photo.path.clone()));
            }
        }
        if let Some((id, path)) = loupe_target
            && app.core.document.catalog_photo != Some(id)
        {
            let _ = app.core.load_raw_headless(path, Some(id));
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_library_thumbnail_rgba8(
    app: *mut RmApp,
    photo_id: i64,
    out_buf: *mut RmImageBuffer,
) -> i32 {
    if out_buf.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        unsafe {
            *out_buf = RmImageBuffer::default();
        }
        let Some(library) = &app.core.library else {
            return RM_STATUS_OK;
        };
        if let Some(owned) = app.thumbs.get_for_photo(library, PhotoId(photo_id)) {
            unsafe {
                *out_buf = owned.into_ffi_buffer();
            }
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_library_set_screen_demand(
    app: *mut RmApp,
    slot: u32,
    photo_ids: *const i64,
    count: usize,
    edge_px: u32,
) -> i32 {
    if count > 0 && photo_ids.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    let screen_slot = match slot {
        RM_SCREEN_SLOT_SURVEY => ScreenSlot::Survey,
        _ => ScreenSlot::Compare,
    };
    let ids: Vec<PhotoId> = if count == 0 {
        Vec::new()
    } else {
        let slice = unsafe { std::slice::from_raw_parts(photo_ids, count.min(256)) };
        slice.iter().copied().map(PhotoId).collect()
    };
    with_app(app, false, |app| {
        if let Some(library) = &mut app.core.library {
            app.thumbs
                .set_screen_demand(library, screen_slot, &ids, edge_px);
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_library_screen_rgba8(
    app: *mut RmApp,
    slot: u32,
    photo_id: i64,
    edge_px: u32,
    out_buf: *mut RmImageBuffer,
) -> i32 {
    if out_buf.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    let screen_slot = match slot {
        RM_SCREEN_SLOT_SURVEY => ScreenSlot::Survey,
        _ => ScreenSlot::Compare,
    };
    with_app(app, false, |app| {
        unsafe {
            *out_buf = RmImageBuffer::default();
        }
        let Some(library) = &mut app.core.library else {
            return RM_STATUS_OK;
        };
        if let Some(owned) =
            app.thumbs
                .get_screen_for_photo(library, screen_slot, PhotoId(photo_id), edge_px)
        {
            unsafe {
                *out_buf = owned.into_ffi_buffer();
            }
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_library_sidebar_json(app: *mut RmApp, out_json: *mut RmBytes) -> i32 {
    with_app(app, false, |app| {
        let dto = build_library_sidebar_snapshot(&mut app.core);
        write_json_out(&dto, out_json)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_catalog_prompt_open(app: *mut RmApp, origin: u32) -> i32 {
    with_app(app, false, |app| {
        app.core.prompt_open_catalog(decode_origin(origin));
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_catalog_prompt_create(app: *mut RmApp, origin: u32) -> i32 {
    with_app(app, false, |app| {
        app.core.prompt_create_catalog(decode_origin(origin));
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_catalog_prompt_add_folder(app: *mut RmApp, origin: u32) -> i32 {
    with_app(app, false, |app| {
        app.core.prompt_add_folder(decode_origin(origin));
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_catalog_open_path(
    app: *mut RmApp,
    path_utf8: *const c_char,
    create: bool,
) -> i32 {
    let Some(path) = (unsafe { cstr_to_string(path_utf8) }) else {
        return RM_STATUS_NULL_ARG;
    };
    with_app(app, false, |app| {
        app.core.open_catalog_headless(PathBuf::from(path), create);
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_catalog_add_folder_path(
    app: *mut RmApp,
    path_utf8: *const c_char,
) -> i32 {
    let Some(path) = (unsafe { cstr_to_string(path_utf8) }) else {
        return RM_STATUS_NULL_ARG;
    };
    with_app(app, false, |app| {
        app.core.add_folder_headless(PathBuf::from(path));
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_take_host_dialogs_json(app: *mut RmApp, out_json: *mut RmBytes) -> i32 {
    with_app(app, false, |app| {
        let queued = app
            .dialogs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take_queued();
        write_json_out(&queued, out_json)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_complete_host_dialog_json(
    app: *mut RmApp,
    dialog_id: u64,
    result_json_utf8: *const c_char,
) -> i32 {
    let Some(json) = (unsafe { cstr_to_string(result_json_utf8) }) else {
        return RM_STATUS_NULL_ARG;
    };
    with_app(app, false, |app| {
        let Ok(dto) = serde_json::from_str::<HostDialogCompletionDto>(&json) else {
            return RM_STATUS_ERROR;
        };
        let completed = app
            .dialogs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .complete(dialog_id, dto.into_result());
        if completed {
            RM_STATUS_OK
        } else {
            RM_STATUS_ERROR
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_open_photo(app: *mut RmApp, photo_id: i64) -> i32 {
    with_app(app, false, |app| {
        if app.core.open_catalog_photo_headless(PhotoId(photo_id)) {
            if let Some(lib) = &mut app.core.library {
                app.thumbs.clear_all_screen_slots(lib);
            }
            RM_STATUS_OK
        } else {
            RM_STATUS_ERROR
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_back_to_library(app: *mut RmApp) -> i32 {
    with_app(app, false, |app| {
        if app.core.flush_headless() {
            app.core.module = Module::Library;
            RM_STATUS_OK
        } else {
            RM_STATUS_ERROR
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_set_param(app: *mut RmApp, param: u32, value: f32) -> i32 {
    let Some((p, label)) = decode_param(param) else {
        return RM_STATUS_ERROR;
    };
    with_app(app, false, |app| {
        app.core.set_develop_param_headless(
            p,
            value,
            Some(Step::new(label, format!("{value:.2}"))),
        );
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_gesture_update(
    app: *mut RmApp,
    gesture_id: u64,
    param: u32,
    value: f32,
) -> i32 {
    let Some((p, label)) = decode_param(param) else {
        return RM_STATUS_ERROR;
    };
    with_app(app, false, |app| {
        let id = *app
            .active_gestures
            .entry(gesture_id)
            .or_insert_with(GestureId::next);
        app.core.update_develop_gesture_headless(
            id,
            HoldKind::Pointer,
            p,
            value,
            Some(Step::new(label, format!("{value:.2}"))),
        );
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_gesture_end(app: *mut RmApp, gesture_id: u64) -> i32 {
    with_app(app, false, |app| {
        if let Some(id) = app.active_gestures.remove(&gesture_id) {
            app.core.gestures.release(id);
            app.core.document.edit.finish_gesture_if(id);
            app.core.sync_undo_core();
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_gesture_cancel(app: *mut RmApp, gesture_id: u64) -> i32 {
    with_app(app, false, |app| {
        if let Some(id) = app.active_gestures.remove(&gesture_id) {
            app.core.cancel_gesture_id_core(id);
            if app.core.document.full().is_some() {
                app.core.schedule_headless(false);
            }
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_undo(app: *mut RmApp) -> i32 {
    with_app(app, false, |app| {
        app.core.undo_or_redo_headless(false);
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_redo(app: *mut RmApp) -> i32 {
    with_app(app, false, |app| {
        app.core.undo_or_redo_headless(true);
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_set_param_by_name(
    app: *mut RmApp,
    name_utf8: *const c_char,
    value: f32,
) -> i32 {
    let Some(name) = (unsafe { cstr_to_string(name_utf8) }) else {
        return RM_STATUS_NULL_ARG;
    };
    if crate::commands::parse_param_name(&name).is_none() || !value.is_finite() {
        return RM_STATUS_ERROR;
    }
    with_app(app, false, |app| {
        let _ = apply_named_param(&mut app.core, &mut app.active_gestures, &name, value, None);
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_gesture_update_by_name(
    app: *mut RmApp,
    gesture_id: u64,
    name_utf8: *const c_char,
    value: f32,
) -> i32 {
    let Some(name) = (unsafe { cstr_to_string(name_utf8) }) else {
        return RM_STATUS_NULL_ARG;
    };
    if crate::commands::parse_param_name(&name).is_none() || !value.is_finite() {
        return RM_STATUS_ERROR;
    }
    with_app(app, false, |app| {
        let _ = apply_named_param(
            &mut app.core,
            &mut app.active_gestures,
            &name,
            value,
            Some(gesture_id),
        );
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_set_sdr_preview(app: *mut RmApp, enabled: bool) -> i32 {
    with_app(app, false, |app| {
        if app.core.preview.sdr_preview != enabled {
            app.core.preview.sdr_preview = enabled;
            if app.core.module == Module::Develop && app.core.document.full().is_some() {
                app.core.schedule_headless(false);
            }
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_inspector_json(app: *mut RmApp, out_json: *mut RmBytes) -> i32 {
    with_app(app, false, |app| {
        let dto = build_develop_inspector_snapshot(&app.core);
        write_json_out(&dto, out_json)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_sidebar_json(app: *mut RmApp, out_json: *mut RmBytes) -> i32 {
    with_app(app, false, |app| {
        let dto = build_develop_sidebar_snapshot(&app.core);
        write_json_out(&dto, out_json)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_histogram(
    app: *mut RmApp,
    out_data: *mut RmHistogramData,
) -> i32 {
    if out_data.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        let data = build_histogram_data(&mut app.core);
        unsafe {
            *out_data = data;
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_curve_histogram(
    app: *mut RmApp,
    out_data: *mut RmHistogramData,
) -> i32 {
    if out_data.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        let data = build_curve_histogram_data(&mut app.core);
        unsafe {
            *out_data = data;
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_develop_vectorscope_rgba8(
    app: *mut RmApp,
    out_buf: *mut RmImageBuffer,
) -> i32 {
    if out_buf.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        unsafe {
            *out_buf = RmImageBuffer::default();
        }
        if let Some(owned) = render_vectorscope_rgba8(&mut app.core) {
            unsafe {
                *out_buf = owned.into_ffi_buffer();
            }
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_dispatch_json(
    app: *mut RmApp,
    command_json_utf8: *const c_char,
) -> i32 {
    let Some(json) = (unsafe { cstr_to_string(command_json_utf8) }) else {
        return RM_STATUS_NULL_ARG;
    };
    with_app(app, false, |app| {
        let Ok(cmd) = serde_json::from_str::<MacosCommand>(&json) else {
            *app.last_error.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(format!("invalid command json: {json}"));
            return RM_STATUS_ERROR;
        };
        match dispatch_command(
            &mut app.core,
            &mut app.thumbs,
            &mut app.active_gestures,
            cmd,
        ) {
            Ok(_) => RM_STATUS_OK,
            Err(err) => {
                *app.last_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
                RM_STATUS_ERROR
            }
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_dispatch_key_event(
    app: *mut RmApp,
    key_name_utf8: *const c_char,
    physical_utf8: *const c_char,
    cmd: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    is_repeat: bool,
    text_focused: bool,
    out_handled: *mut bool,
) -> i32 {
    if out_handled.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    let key_name = unsafe { cstr_to_string(key_name_utf8) }.unwrap_or_default();
    let physical = unsafe { cstr_to_string(physical_utf8) };
    if key_name.is_empty() && physical.is_none() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        let handled = dispatch_key_event(
            &mut app.core,
            &mut app.thumbs,
            &key_name,
            physical.as_deref(),
            shift,
            cmd,
            alt,
            ctrl,
            is_repeat,
            text_focused,
        );
        unsafe {
            *out_handled = handled;
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_viewport_attach_layer(
    app: *mut RmApp,
    ca_metal_layer: *mut c_void,
) -> i32 {
    if ca_metal_layer.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        match unsafe { app.presenter.attach_layer(ca_metal_layer) } {
            Ok(()) => RM_STATUS_OK,
            Err(err) => {
                let msg = format!("RAWmakase viewport attach failed: {err:#}");
                eprintln!("{msg}");
                *app.last_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg);
                RM_STATUS_ERROR
            }
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_viewport_detach_layer(app: *mut RmApp) -> i32 {
    with_app(app, true, |app| {
        app.presenter.detach_layer();
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_viewport_configure_and_present(
    app: *mut RmApp,
    cfg: *const RmViewportConfig,
) -> i32 {
    if cfg.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    let cfg = unsafe { *cfg };
    with_app(app, false, |app| {
        app.core
            .set_viewport_size_headless(cfg.width_px as f32, cfg.height_px as f32);
        app.core
            .set_hdr_display_headless(cfg.hdr_current, cfg.hdr_potential);
        let hdr_enabled = app.core.document.edit.recipe().hdr.enabled;
        match app
            .presenter
            .configure_and_present(&cfg, &app.core.preview, hdr_enabled)
        {
            Ok(()) => RM_STATUS_OK,
            Err(err) => {
                let msg = format!("RAWmakase viewport present failed: {err:#}");
                eprintln!("{msg}");
                *app.last_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg);
                RM_STATUS_ERROR
            }
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_viewport_snapshot_rgba8(
    app: *mut RmApp,
    width_px: u32,
    height_px: u32,
    out_buf: *mut RmImageBuffer,
) -> i32 {
    if out_buf.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        match app
            .presenter
            .snapshot_rgba8(width_px, height_px, &app.core.preview)
        {
            Ok(owned) => {
                unsafe {
                    *out_buf = owned.into_ffi_buffer();
                }
                RM_STATUS_OK
            }
            Err(_) => RM_STATUS_ERROR,
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_menu_state_json(
    app: *mut RmApp,
    text_focused: bool,
    workspace_modal: bool,
    fullscreen: bool,
    out_json: *mut RmBytes,
) -> i32 {
    with_app(app, false, |app| {
        let menu_ctx = MenuContext {
            text_focused,
            workspace_modal,
            onboarding_visible: false,
            can_undo_extra: false,
            can_redo_extra: false,
            histogram_shown: app.core.module == Module::Develop,
            vectorscope_shown: app.core.preview.vectorscope_shown,
            fullscreen,
        };
        let keyed = app.core.menu_keys_core();
        let items: Vec<MenuItemStateDto> = MenuAction::ALL
            .into_iter()
            .map(|action| {
                let (enabled, checked) = app.core.menu_state_core(action, menu_ctx, None);
                let key = if action.fixed_key() {
                    action.fixed_key_equivalent()
                } else {
                    keyed
                        .iter()
                        .find(|(a, _)| *a == action)
                        .and_then(|(_, k)| k.clone())
                };
                MenuItemStateDto {
                    action: action_name(action),
                    enabled,
                    checked,
                    key: key.map(Into::into),
                }
            })
            .collect();
        write_json_out(&items, out_json)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_menu_invoke(app: *mut RmApp, action_name_utf8: *const c_char) -> i32 {
    let Some(name) = (unsafe { cstr_to_string(action_name_utf8) }) else {
        return RM_STATUS_NULL_ARG;
    };
    let Some(action) = parse_action_name(&name) else {
        return RM_STATUS_ERROR;
    };
    with_app(app, false, |app| {
        match action {
            MenuAction::NewCatalog => app.core.prompt_create_catalog(DialogOrigin::MainWindow),
            MenuAction::OpenCatalog => app.core.prompt_open_catalog(DialogOrigin::MainWindow),
            MenuAction::AddFolder => app.core.prompt_add_folder(DialogOrigin::MainWindow),
            MenuAction::Undo => {
                app.core.undo_or_redo_headless(false);
            }
            MenuAction::Redo => {
                app.core.undo_or_redo_headless(true);
            }
            MenuAction::Library => {
                if app.core.flush_headless() {
                    app.core.module = Module::Library;
                }
            }
            MenuAction::Develop => {
                if let Some(id) = app
                    .core
                    .library
                    .as_mut()
                    .and_then(|l| l.selected_or_first())
                {
                    app.core.open_catalog_photo_headless(id);
                }
            }
            MenuAction::Sidebar => {
                app.core
                    .change_panels_headless(PanelChange::Toggle(WorkspacePanel::Left));
            }
            MenuAction::Inspector => {
                app.core
                    .change_panels_headless(PanelChange::Toggle(WorkspacePanel::Right));
            }
            MenuAction::Filmstrip => {
                app.core
                    .change_panels_headless(PanelChange::Toggle(WorkspacePanel::Filmstrip));
            }
            MenuAction::Vectorscope => {
                let shown = !app.core.preview.vectorscope_shown;
                app.core.set_vectorscope_shown_headless(shown);
            }
            MenuAction::Close => {
                app.core.close.request_host_close();
            }
            _ => return RM_STATUS_UNSUPPORTED,
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_app_has_pending_quit_work(
    app: *mut RmApp,
    out_pending: *mut bool,
) -> i32 {
    if out_pending.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        let pending = {
            let host = HeadlessHost(&mut app.core);
            driver::quitting_would_cut_off_work(&host) || app.core.close.confirm_quit()
        };
        unsafe {
            *out_pending = pending;
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_app_request_close(
    app: *mut RmApp,
    now_ns: u64,
    out_decision: *mut u32,
) -> i32 {
    if out_decision.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        let now = app.clock.instant_from_ns(now_ns);
        let decision = {
            let mut host = HeadlessHost(&mut app.core);
            driver::on_close_requested(&mut host, now)
        };
        unsafe {
            *out_decision = quit_decision_to_u32(Some(decision));
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_app_answer_quit(
    app: *mut RmApp,
    quit: bool,
    out_decision: *mut u32,
) -> i32 {
    if out_decision.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        let decision = {
            let mut host = HeadlessHost(&mut app.core);
            driver::answer_quit_prompt(&mut host, quit)
        };
        unsafe {
            *out_decision = quit_decision_to_u32(decision);
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_app_close_anyway(app: *mut RmApp, out_decision: *mut u32) -> i32 {
    if out_decision.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        let decision = {
            let mut host = HeadlessHost(&mut app.core);
            driver::close_anyway_from_pending_work(&mut host)
        };
        unsafe {
            *out_decision = quit_decision_to_u32(Some(decision));
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_app_close_without_saving(
    app: *mut RmApp,
    out_decision: *mut u32,
) -> i32 {
    if out_decision.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        let decision = {
            let mut host = HeadlessHost(&mut app.core);
            driver::close_without_saving_from_pending_work(&mut host)
        };
        unsafe {
            *out_decision = quit_decision_to_u32(Some(decision));
        }
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_app_keep_editing(app: *mut RmApp) -> i32 {
    with_app(app, false, |app| {
        app.core.close.keep_editing();
        RM_STATUS_OK
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_app_exit(app: *mut RmApp, deadline_ms: u64) -> i32 {
    with_app(app, true, |app| {
        if app.exited {
            return RM_STATUS_OK;
        }
        // Cancel pending host dialogs BEFORE channels close inside `driver::exit_by`.
        app.dialogs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel_all();
        app.wake.disable();

        let until = app.core.close.take_deadline().unwrap_or_else(|| {
            let d = if deadline_ms == 0 {
                DEADLINE
            } else {
                Duration::from_millis(deadline_ms)
            };
            Instant::now() + d
        });
        {
            let mut host = HeadlessHost(&mut app.core);
            let _ = driver::exit_by(&mut host, until);
        }
        // Tear down Metal viewport presenter AFTER `Kind::Renderer` has joined.
        app.core.preview.clear_document();
        app.thumbs.clear();
        app.presenter.detach_layer();
        app.exited = true;
        RM_STATUS_OK
    })
}

// --- Deterministic test probes for RuntimeLifecycleTests & ScreenshotTests ---

#[cfg(any(test, feature = "test-probes"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_test_trigger_panic(app: *mut RmApp) -> i32 {
    with_app(app, false, |_app| {
        panic!("intentional FFI panic probe");
    })
}

#[cfg(any(test, feature = "test-probes"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_test_trigger_reentrancy(
    app: *mut RmApp,
    callback: Option<RmTestReentryCallback>,
    ctx: *mut c_void,
) -> i32 {
    let Some(cb) = callback else {
        return RM_STATUS_NULL_ARG;
    };
    with_app(app, false, |_app| {
        cb(ctx);
        RM_STATUS_OK
    })
}

#[cfg(any(test, feature = "test-probes"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_test_seed_synthetic_catalog(
    app: *mut RmApp,
    dir_utf8: *const c_char,
    photo_count: u32,
) -> i32 {
    let Some(dir_str) = (unsafe { cstr_to_string(dir_utf8) }) else {
        return RM_STATUS_NULL_ARG;
    };
    with_app(app, false, |app| {
        let dir = PathBuf::from(dir_str);
        let photos_dir = dir.join("photos");
        if std::fs::create_dir_all(&photos_dir).is_err() {
            return RM_STATUS_ERROR;
        }
        let count = photo_count.clamp(1, 10_000);
        let names = [
            "ALPINE_001.png",
            "COASTLINE_002.png",
            "DUSK_RIDGE_003.png",
            "FOREST_MIST_004.png",
            "GOLDEN_HOUR_005.png",
            "HARBOR_006.png",
            "HIGHLANDS_007.png",
            "LAGOON_008.png",
            "MONOLITH_009.png",
            "NIGHTFALL_010.png",
            "ORCHARD_011.png",
            "PASSAGE_012.png",
        ];
        let mut generated = Vec::new();
        if count <= 24 {
            generated.reserve(count as usize);
            for i in 0..count {
                let name = names
                    .get(i as usize)
                    .copied()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("STUDIO_{:05}.png", i + 1));
                let path = photos_dir.join(&name);
                let img = render_synthetic_scene(i, 480, 320);
                if img.save(&path).is_err() {
                    return RM_STATUS_ERROR;
                }
                generated.push((path, img));
            }
        } else {
            let tiny = render_synthetic_scene(0, 16, 12);
            let mut png_bytes = std::io::Cursor::new(Vec::new());
            if tiny
                .write_to(&mut png_bytes, image::ImageFormat::Png)
                .is_err()
            {
                return RM_STATUS_ERROR;
            }
            let png_bytes = png_bytes.into_inner();
            for i in 0..count {
                let path = photos_dir.join(format!("STUDIO_{:05}.png", i + 1));
                if std::fs::write(&path, &png_bytes).is_err() {
                    return RM_STATUS_ERROR;
                }
            }
        }

        let catalog_path = dir.join("Studio.rawmakase");
        let Ok(mut catalog) = rawmakase_app::catalog_environment::catalogs().create(&catalog_path)
        else {
            return RM_STATUS_ERROR;
        };
        let _ = catalog.add_default_smart_collections();
        if catalog
            .import_folder(
                &photos_dir,
                &rawmakase_app::catalog_session::new_photo_defaults(),
                &[],
            )
            .is_err()
        {
            return RM_STATUS_ERROR;
        }
        let photos = catalog.photos().unwrap_or_default();
        let changes: Vec<_> = photos
            .iter()
            .enumerate()
            .map(|(idx, p)| {
                let rating = match idx % 5 {
                    0 => 5,
                    1 => 4,
                    2 => 3,
                    3 => 0,
                    _ => 2,
                };
                let flag = if idx % 3 == 0 { 1 } else { 0 };
                (p.id, rating, flag, String::new())
            })
            .collect();
        let _ = catalog.set_metadata_of(&changes);
        drop(catalog);

        let location = rawmakase_app::catalog::CatalogLocation::File(catalog_path);
        let Ok(session) = rawmakase_app::catalog_session::CatalogSession::open(&location) else {
            return RM_STATUS_ERROR;
        };
        let ready = rawmakase_app::app::catalog::types::ReadyCatalog::new(session);
        let mut library = app.core.install_ready_catalog(ready);
        let by_name: std::collections::HashMap<String, &image::RgbImage> = generated
            .iter()
            .filter_map(|(path, img)| {
                let name = path.file_name()?.to_string_lossy().into_owned();
                Some((name, img))
            })
            .collect();
        let photo_paths: Vec<PathBuf> = library
            .session
            .photos()
            .iter()
            .map(|p| p.path.clone())
            .collect();
        for photo_path in photo_paths {
            if let Some(name) = photo_path.file_name().map(|s| s.to_string_lossy())
                && let Some(img) = by_name.get(name.as_ref())
            {
                library.cache.insert_thumb(photo_path, img);
            }
        }
        if let Some(first) = library
            .visible
            .first()
            .and_then(|&idx| library.session.photos().get(idx))
            .map(|p| p.id)
        {
            library.select(Some(first));
        }
        let _ = app.thumbs.sync_from_library(&mut library);
        app.core.replace_library_core(library);
        app.core.module = Module::Library;
        app.core.messages.note(format!("{count} photos"));
        RM_STATUS_OK
    })
}

/// Seeds a rich catalog with nested folders (Alpine, Coastline, Studio Portraits),
/// long filenames, color labels, ratings, flags, collections, a stack, and an
/// optional copied synthetic DNG for full Library + Develop + HDR verification.
#[cfg(any(test, feature = "test-probes"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_test_seed_rich_catalog(
    app: *mut RmApp,
    dir_utf8: *const c_char,
    dng_source_utf8: *const c_char,
) -> i32 {
    let Some(dir_str) = (unsafe { cstr_to_string(dir_utf8) }) else {
        return RM_STATUS_NULL_ARG;
    };
    let dng_source = unsafe { cstr_to_string(dng_source_utf8) }.filter(|s| !s.is_empty());
    with_app(app, false, |app| {
        let dir = PathBuf::from(dir_str);
        let root = dir.join("Archive");
        let alpine = root.join("2026-Alpine-Expedition");
        let coast = root.join("2026-Pacific-Coastline");
        let portraits = root.join("Studio-Portraits");
        for p in [&alpine, &coast, &portraits] {
            if std::fs::create_dir_all(p).is_err() {
                return RM_STATUS_ERROR;
            }
        }

        let specs: &[(&PathBuf, &str, u32, i32, i32, &str)] = &[
            (
                &alpine,
                "ALPINE_SUNRISE_PANORAMA_HIGH_DYNAMIC_RANGE_MASTER_001.png",
                0,
                5,
                1,
                "Red",
            ),
            (
                &alpine,
                "GLACIER_RIDGE_MORNING_ALPENGLOW_EXPOSURE_BRACKET_002.png",
                1,
                4,
                1,
                "Yellow",
            ),
            (
                &alpine,
                "DOLOMITES_VALLEY_MIST_LONG_EXPOSURE_SERIES_003.png",
                2,
                5,
                1,
                "Green",
            ),
            (&alpine, "SUMMIT_TRAIL_004.png", 3, 3, 0, "Blue"),
            (
                &coast,
                "BIG_SUR_CLIFFS_GOLDEN_HOUR_TELEPHOTO_FRAME_005.png",
                4,
                5,
                1,
                "Purple",
            ),
            (&coast, "PACIFIC_TIDEPOOL_006.png", 5, 4, 0, "Green"),
            (&coast, "SEA_STACK_DUSK_007.png", 0, 2, -1, ""),
            (&coast, "HARBOR_FOG_008.png", 1, 3, 0, "Blue"),
            (
                &portraits,
                "STUDIO_PORTRAIT_KEYLIGHT_MEDIUM_FORMAT_TEST_009.png",
                2,
                5,
                1,
                "Red",
            ),
            (&portraits, "STUDIO_RIMLIGHT_010.png", 3, 4, 0, "Yellow"),
            (&portraits, "MONOCHROME_STUDY_011.png", 4, 4, 1, ""),
            (&portraits, "COLOR_CHECKER_012.png", 5, 3, 0, ""),
        ];

        let mut generated = Vec::with_capacity(specs.len());
        for (folder, name, seed, _, _, _) in specs {
            let path = folder.join(name);
            let img = render_synthetic_scene(*seed, 640, 420);
            if img.save(&path).is_err() {
                return RM_STATUS_ERROR;
            }
            generated.push((path, img));
        }

        if let Some(src) = dng_source {
            let src_path = PathBuf::from(src);
            if src_path.is_file() {
                let dst = alpine.join("SYNTHETIC_D65_RAW_000.dng");
                let _ = std::fs::copy(src_path, dst);
            }
        }

        let catalog_path = dir.join("Editorial.rawmakase");
        let Ok(mut catalog) = rawmakase_app::catalog_environment::catalogs().create(&catalog_path)
        else {
            return RM_STATUS_ERROR;
        };
        let _ = catalog.add_default_smart_collections();
        if catalog
            .import_folder(
                &root,
                &rawmakase_app::catalog_session::new_photo_defaults(),
                &[],
            )
            .is_err()
        {
            return RM_STATUS_ERROR;
        }
        let photos = catalog.photos().unwrap_or_default();
        let mut meta_changes = Vec::new();
        let mut picks_ids = Vec::new();
        for photo in &photos {
            let fname = photo
                .path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if let Some((_, _, _, rating, flag, label)) =
                specs.iter().find(|(_, name, _, _, _, _)| *name == fname)
            {
                meta_changes.push((photo.id, *rating, *flag, (*label).to_string()));
                if *rating >= 5 {
                    picks_ids.push(photo.id);
                }
            } else {
                meta_changes.push((photo.id, 5, 1, "Red".to_string()));
                picks_ids.push(photo.id);
            }
        }
        let _ = catalog.set_metadata_of(&meta_changes);
        let _ = catalog.create_collection_of("Portfolio Selects", None, &picks_ids);
        let _ = catalog.create_collection(
            rawmakase_app::catalog::CollectionKind::Collection,
            "Print Queue",
            None,
        );
        drop(catalog);

        let location = rawmakase_app::catalog::CatalogLocation::File(catalog_path);
        let Ok(session) = rawmakase_app::catalog_session::CatalogSession::open(&location) else {
            return RM_STATUS_ERROR;
        };
        let ready = rawmakase_app::app::catalog::types::ReadyCatalog::new(session);
        let mut library = app.core.install_ready_catalog(ready);
        let by_name: std::collections::HashMap<String, &image::RgbImage> = generated
            .iter()
            .filter_map(|(path, img)| {
                let name = path.file_name()?.to_string_lossy().into_owned();
                Some((name, img))
            })
            .collect();
        let photo_paths: Vec<PathBuf> = library
            .session
            .photos()
            .iter()
            .map(|p| p.path.clone())
            .collect();
        for photo_path in photo_paths {
            if let Some(name) = photo_path.file_name().map(|s| s.to_string_lossy())
                && let Some(img) = by_name.get(name.as_ref())
            {
                library.cache.insert_thumb(photo_path, img);
            }
        }
        // Expand root folder so subfolders appear in the sidebar immediately.
        if let Some(root_folder) = library.session.folders().first() {
            library
                .expanded
                .insert(root_folder.path.to_string_lossy().into_owned());
        }
        if let Some(first) = library
            .visible
            .first()
            .and_then(|&idx| library.session.photos().get(idx))
            .map(|p| p.id)
        {
            library.select(Some(first));
        }
        let _ = app.thumbs.sync_from_library(&mut library);
        app.core.replace_library_core(library);
        app.core.module = Module::Library;
        app.core.messages.note(format!("{} photos", photos.len()));
        RM_STATUS_OK
    })
}

#[cfg(any(test, feature = "test-probes"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_test_begin_blocking_folder_change(app: *mut RmApp) -> i32 {
    with_app(app, false, |app| {
        if app.core.activity.begin_folder_change() {
            RM_STATUS_OK
        } else {
            RM_STATUS_ERROR
        }
    })
}

#[cfg(any(test, feature = "test-probes"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_test_finish_blocking_work(app: *mut RmApp) -> i32 {
    with_app(app, false, |app| {
        app.core.activity.finish_dialog();
        RM_STATUS_OK
    })
}

#[cfg(any(test, feature = "test-probes"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_test_mark_dirty_edit(app: *mut RmApp, exposure: f32) -> i32 {
    with_app(app, false, |app| {
        let Some((first_id, path)) = app.core.library.as_ref().and_then(|l| {
            let &idx = l.visible.first()?;
            let p = l.session.photos().get(idx)?;
            Some((p.id, p.path.clone()))
        }) else {
            return RM_STATUS_ERROR;
        };
        app.core.module = Module::Develop;
        app.core.document.catalog_photo = Some(first_id);
        app.core.document.path = Some(path);
        let _ = app
            .core
            .change_edit_core(Some(Step::new("Exposure", format!("{exposure:.2}"))), |r| {
                r.exposure = exposure
            });
        RM_STATUS_OK
    })
}

#[cfg(any(test, feature = "test-probes"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_test_set_confirm_quit(app: *mut RmApp, enabled: bool) -> i32 {
    with_app(app, false, |app| {
        app.core.close.set_confirm_quit(enabled);
        RM_STATUS_OK
    })
}

#[cfg(any(test, feature = "test-probes"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rm_test_screen_cache_count(app: *mut RmApp, out_count: *mut usize) -> i32 {
    if out_count.is_null() {
        return RM_STATUS_NULL_ARG;
    }
    with_app(app, false, |app| {
        let count = app.thumbs.screen_cache_len();
        unsafe {
            *out_count = count;
        }
        RM_STATUS_OK
    })
}

/// Generates a rich synthetic photographic gradient/landscape scene (sky, horizon,
/// mountain silhouettes, sun glow) so visual screenshot tests never depend on
/// private RAW files while clearly exercising thumbnails and Develop rendering.
#[cfg(any(test, feature = "test-probes"))]
fn render_synthetic_scene(seed: u32, w: u32, h: u32) -> image::RgbImage {
    type ScenePalette = ([f32; 3], [f32; 3], [f32; 3], [f32; 3]);
    let palettes: &[ScenePalette] = &[
        (
            [24., 46., 82.],
            [218., 138., 84.],
            [38., 52., 68.],
            [20., 28., 38.],
        ),
        (
            [18., 62., 88.],
            [130., 186., 196.],
            [36., 74., 66.],
            [22., 44., 42.],
        ),
        (
            [54., 32., 76.],
            [232., 122., 96.],
            [56., 38., 58.],
            [28., 22., 34.],
        ),
        (
            [34., 54., 48.],
            [166., 188., 176.],
            [48., 68., 54.],
            [24., 38., 30.],
        ),
        (
            [76., 44., 26.],
            [242., 182., 94.],
            [78., 52., 34.],
            [36., 24., 18.],
        ),
        (
            [26., 42., 66.],
            [118., 154., 192.],
            [42., 58., 74.],
            [18., 26., 36.],
        ),
    ];
    let (sky_top, sky_bot, mtn1, mtn2) = palettes[(seed as usize) % palettes.len()];
    let sun_x = 0.22 + ((seed % 5) as f32) * 0.14;
    let sun_y = 0.34 + ((seed % 3) as f32) * 0.08;
    let phase = (seed as f32) * 1.17;
    image::RgbImage::from_fn(w, h, |x, y| {
        let u = x as f32 / w as f32;
        let v = y as f32 / h as f32;
        let h1 = 0.56 + 0.08 * (u * 5.2 + phase).sin() + 0.04 * (u * 13.0 - phase).cos();
        let h2 = 0.70 + 0.06 * (u * 7.5 + phase * 1.7).cos() + 0.03 * (u * 17.0).sin();
        let rgb = if v > h2 {
            let t = ((v - h2) / (1.0 - h2).max(0.01)).clamp(0.0, 1.0);
            [
                mtn2[0] * (1.0 - 0.35 * t),
                mtn2[1] * (1.0 - 0.35 * t),
                mtn2[2] * (1.0 - 0.35 * t),
            ]
        } else if v > h1 {
            let t = ((v - h1) / (h2 - h1).max(0.01)).clamp(0.0, 1.0);
            [
                mtn1[0] * (1.0 - 0.2 * t),
                mtn1[1] * (1.0 - 0.2 * t),
                mtn1[2] * (1.0 - 0.2 * t),
            ]
        } else {
            let t = (v / h1.max(0.01)).clamp(0.0, 1.0);
            let mut c = [
                sky_top[0] + (sky_bot[0] - sky_top[0]) * t,
                sky_top[1] + (sky_bot[1] - sky_top[1]) * t,
                sky_top[2] + (sky_bot[2] - sky_top[2]) * t,
            ];
            let dx = (u - sun_x) * 1.5;
            let dy = v - sun_y;
            let dist = (dx * dx + dy * dy).sqrt();
            let glow = (-dist * 5.0).exp();
            c[0] = (c[0] + 120.0 * glow).min(255.0);
            c[1] = (c[1] + 95.0 * glow).min(255.0);
            c[2] = (c[2] + 65.0 * glow).min(255.0);
            c
        };
        image::Rgb([rgb[0] as u8, rgb[1] as u8, rgb[2] as u8])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn abi_layout_info_matches_rust_structs() {
        let mut info = std::mem::MaybeUninit::<RmAbiLayoutInfo>::uninit();
        unsafe { rm_abi_layout_info(info.as_mut_ptr()) };
        let info = unsafe { info.assume_init() };
        assert_eq!(info.abi_version, RM_ABI_VERSION);
        assert_eq!(
            info.host_state_size as usize,
            std::mem::size_of::<RmHostState>()
        );
        assert_eq!(
            info.tick_outcome_size as usize,
            std::mem::size_of::<RmTickOutcome>()
        );
        assert_eq!(
            info.image_buffer_size as usize,
            std::mem::size_of::<RmImageBuffer>()
        );
    }

    #[test]
    fn panic_poisons_handle_and_preserves_dirty_session_lock() {
        let dir = tempfile::tempdir().unwrap();
        let session_path = dir.path().join("session.json");
        let lock_path = dir.path().join("session.lock");
        let session_c = CString::new(session_path.to_string_lossy().as_ref()).unwrap();
        let dir_c = CString::new(dir.path().to_string_lossy().as_ref()).unwrap();

        let mut app: *mut RmApp = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                rm_app_create(
                    None,
                    std::ptr::null_mut(),
                    session_c.as_ptr(),
                    true,
                    &mut app,
                )
            },
            RM_STATUS_OK
        );
        assert!(lock_path.exists(), "LaunchGuard must create session.lock");
        assert_eq!(
            unsafe { rm_test_seed_synthetic_catalog(app, dir_c.as_ptr(), 2) },
            RM_STATUS_OK
        );
        assert_eq!(unsafe { rm_test_mark_dirty_edit(app, 1.25) }, RM_STATUS_OK);

        // Trigger panic across C ABI boundary: must return RM_STATUS_PANIC,
        // poison handle, NOT clear session.lock, and NOT flush the dirty edit.
        assert_eq!(unsafe { rm_test_trigger_panic(app) }, RM_STATUS_PANIC);
        let mut pending = false;
        assert_eq!(
            unsafe { rm_app_has_pending_quit_work(app, &mut pending) },
            RM_STATUS_POISONED
        );
        assert_eq!(
            std::fs::read_to_string(&lock_path).unwrap_or_default(),
            "running\n",
            "emergency cleanup must NOT mark clean exit in session.lock"
        );
        unsafe { rm_app_destroy(app) };
        assert_eq!(
            std::fs::read_to_string(&lock_path).unwrap_or_default(),
            "running\n",
            "destroying a poisoned handle must NOT mark clean exit in session.lock"
        );
    }

    extern "C" fn reentrant_probe(ctx: *mut c_void) {
        let app = ctx as *mut RmApp;
        let mut pending = false;
        let status = unsafe { rm_app_has_pending_quit_work(app, &mut pending) };
        assert_eq!(status, RM_STATUS_REENTRANT);
    }

    #[test]
    fn reentrant_call_returns_rm_status_reentrant() {
        let mut app: *mut RmApp = std::ptr::null_mut();
        assert_eq!(
            unsafe { rm_app_create(None, std::ptr::null_mut(), std::ptr::null(), true, &mut app) },
            RM_STATUS_OK
        );
        assert_eq!(
            unsafe { rm_test_trigger_reentrancy(app, Some(reentrant_probe), app as *mut c_void) },
            RM_STATUS_OK
        );
        assert_eq!(unsafe { rm_app_exit(app, 1000) }, RM_STATUS_OK);
        unsafe { rm_app_destroy(app) };
    }

    #[test]
    fn slider_drag_coalesces_across_ticks_and_rendered_wb_uses_relative_units() {
        let dir = tempfile::tempdir().unwrap();
        let dir_c = CString::new(dir.path().to_string_lossy().as_ref()).unwrap();
        let mut app: *mut RmApp = std::ptr::null_mut();
        assert_eq!(
            unsafe { rm_app_create(None, std::ptr::null_mut(), std::ptr::null(), true, &mut app) },
            RM_STATUS_OK
        );
        assert_eq!(
            unsafe { rm_test_seed_synthetic_catalog(app, dir_c.as_ptr(), 1) },
            RM_STATUS_OK
        );
        assert_eq!(unsafe { rm_develop_open_photo(app, 1) }, RM_STATUS_OK);

        let mut tick_out = RmTickOutcome::default();
        let mut now_ns = 1_000_000_000u64;
        // Wait for synthetic PNG header + decode to arrive.
        let mut loaded_rendered = false;
        for _ in 0..80 {
            let host = RmHostState {
                now_ns,
                visible: true,
                focused: true,
                pointer_down: false,
                text_focused: false,
                fullscreen: false,
                _pad0: [0; 3],
                display_hdr_current: 1.0,
                display_hdr_potential: 1.0,
                backing_scale: 2.0,
            };
            assert_eq!(
                unsafe { rm_app_tick(app, &host, &mut tick_out) },
                RM_STATUS_OK
            );
            let mut snap_bytes = RmBytes {
                ptr: std::ptr::null_mut(),
                len: 0,
                cap: 0,
            };
            assert_eq!(
                unsafe { rm_app_snapshot_json(app, &mut snap_bytes) },
                RM_STATUS_OK
            );
            let json = unsafe {
                std::str::from_utf8(std::slice::from_raw_parts(snap_bytes.ptr, snap_bytes.len))
                    .unwrap()
                    .to_owned()
            };
            unsafe { rm_bytes_free(snap_bytes) };
            let v: serde_json::Value = serde_json::from_str(&json).unwrap();
            if v["develop"]["is_rendered"] == true && v["develop"]["has_image"] == true {
                assert_eq!(v["develop"]["temperature_slider"]["min"], -100.0);
                assert_eq!(v["develop"]["temperature_slider"]["max"], 100.0);
                assert_eq!(v["develop"]["temperature_slider"]["unit"], "");
                loaded_rendered = true;
                break;
            }
            now_ns += 25_000_000;
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(
            loaded_rendered,
            "synthetic PNG should finish decoding as a rendered image"
        );

        // Scrub Exposure across multiple ticks while pointer_down + focused stay true.
        let gesture_id = 42_000u64;
        assert_eq!(
            unsafe { rm_develop_gesture_update(app, gesture_id, RM_PARAM_EXPOSURE, 0.25) },
            RM_STATUS_OK
        );
        for val in [0.50f32, 0.75, 1.00] {
            now_ns += 16_000_000;
            let host = RmHostState {
                now_ns,
                visible: true,
                focused: true,
                pointer_down: true,
                text_focused: false,
                fullscreen: false,
                _pad0: [0; 3],
                display_hdr_current: 1.0,
                display_hdr_potential: 1.0,
                backing_scale: 2.0,
            };
            assert_eq!(
                unsafe { rm_app_tick(app, &host, &mut tick_out) },
                RM_STATUS_OK
            );
            assert_eq!(
                unsafe { rm_develop_gesture_update(app, gesture_id, RM_PARAM_EXPOSURE, val) },
                RM_STATUS_OK
            );
        }
        assert_eq!(
            unsafe { rm_develop_gesture_end(app, gesture_id) },
            RM_STATUS_OK
        );
        // One single Undo must revert the entire scrub back to 0.0!
        assert_eq!(unsafe { rm_develop_undo(app) }, RM_STATUS_OK);
        let mut snap_bytes = RmBytes {
            ptr: std::ptr::null_mut(),
            len: 0,
            cap: 0,
        };
        assert_eq!(
            unsafe { rm_app_snapshot_json(app, &mut snap_bytes) },
            RM_STATUS_OK
        );
        let json = unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(snap_bytes.ptr, snap_bytes.len))
                .unwrap()
                .to_owned()
        };
        unsafe { rm_bytes_free(snap_bytes) };
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["develop"]["exposure"], 0.0);

        // Scrub relative Temperature on the rendered PNG to +24 and verify exact value survives.
        assert_eq!(
            unsafe { rm_develop_set_param(app, RM_PARAM_TEMPERATURE, 24.0) },
            RM_STATUS_OK
        );
        let mut snap_bytes = RmBytes {
            ptr: std::ptr::null_mut(),
            len: 0,
            cap: 0,
        };
        assert_eq!(
            unsafe { rm_app_snapshot_json(app, &mut snap_bytes) },
            RM_STATUS_OK
        );
        let json = unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(snap_bytes.ptr, snap_bytes.len))
                .unwrap()
                .to_owned()
        };
        unsafe { rm_bytes_free(snap_bytes) };
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["develop"]["temperature"], 24.0);

        assert_eq!(unsafe { rm_app_exit(app, 1000) }, RM_STATUS_OK);
        unsafe { rm_app_destroy(app) };
    }
}
