//! Host boundary types for driving [`crate::app::core::AppCore`] without coupling to a
//! specific GUI framework (`egui`, `winit`, AppKit, Electron).
//!
//! Host contract:
//! - Call [`crate::app::core::AppCore::tick`] after any batch of `&mut Editor` calls,
//!   whenever a worker invokes the [`Wake`] callback, and when the previously
//!   returned [`TickSchedule::next_deadline`] elapses.
//! - [`TickSchedule::immediate`] means **schedule the next display frame**; a
//!   host must never spin synchronously in a tight loop when `immediate` is
//!   `true`.
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Which catalog folder action a folder dialog or starting-directory lookup is for.
#[derive(Clone)]
pub enum FolderAction {
    Add,
    RelinkRoot(crate::catalog::RootId),
    /// The folder of a root at a logical path, with or without a catalog
    /// folder of its own.
    RelinkFolder(crate::catalog::RootId, String),
}

/// File extension filter passed with a [`HostRequest`] file dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFilter {
    pub name: String,
    pub extensions: Vec<String>,
}

impl FileFilter {
    pub fn new(name: impl Into<String>, extensions: &[impl AsRef<str>]) -> Self {
        Self {
            name: name.into(),
            extensions: extensions
                .iter()
                .map(|ext| ext.as_ref().to_string())
                .collect(),
        }
    }
}

/// Request from the editor core for the host to present a native file dialog.
///
/// Any frontend (`rfd`, `NSOpenPanel`, Win32, Electron IPC) handles these
/// variants identically and delivers a [`HostDialogResult`] back via
/// [`crate::app::worker::Event::HostDialog`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostRequest {
    PickFile {
        title: Option<String>,
        directory: Option<PathBuf>,
        filters: Vec<FileFilter>,
        multiple: bool,
    },
    PickFolder {
        title: Option<String>,
        directory: Option<PathBuf>,
    },
    SaveFile {
        title: Option<String>,
        directory: Option<PathBuf>,
        file_name: Option<String>,
        filters: Vec<FileFilter>,
    },
}

/// Outcome delivered back to the editor core when a [`HostRequest`] finishes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostDialogResult {
    /// User picked one or more paths (`Picked(vec![path])` for single-file,
    /// folder, or save dialogs).
    Picked(Vec<PathBuf>),
    /// User cancelled the dialog or it closed without a selection.
    Cancelled,
}

/// Which top-level window originated a [`HostRequest`] file/folder/save dialog,
/// so frontends with sheet-anchored panels (such as macOS `NSOpenPanel` /
/// `NSSavePanel`) attach the sheet to the requesting window or its topmost
/// attached sheet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DialogOrigin {
    #[default]
    MainWindow,
    PreferencesWindow,
}

/// Correlates an issued [`HostRequest`] with its [`HostDialogResult`] event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DialogId(pub u64);

/// Host adapter that presents a [`HostRequest`] without blocking the caller and
/// invokes the completion callback once the user picks or cancels.
pub type DialogRunner =
    Arc<dyn Fn(HostRequest, DialogOrigin, Box<dyn FnOnce(HostDialogResult) + Send>) + Send + Sync>;

/// Shared worker wake callback, reused from [`crate::catalog_session::Wake`].
pub type Wake = crate::catalog_session::Wake;

/// A no-op [`Wake`] for headless tests or callers that drive [`crate::app::core::AppCore::tick`]
/// directly.
#[cfg(any(test, feature = "test-support"))]
pub fn noop_wake() -> Wake {
    Arc::new(|| {})
}

/// Snapshot of host-owned window and input state passed into each
/// [`crate::app::core::AppCore::tick`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostState {
    /// Monotonic clock reading for this tick; core timers and deadlines use
    /// this instead of calling `Instant::now()` so `tick` is deterministic.
    pub now: Instant,
    /// Whether the window is currently visible/drawn (not occluded or
    /// minimized). Ungated background work always runs; visible-only polls run
    /// only when `visible` is `true`.
    pub visible: bool,
    /// Whether the window currently has keyboard/application focus, reflecting
    /// input already delivered to the editor for this pass. Losing focus ends
    /// pointer and key gesture leases (timed holds still expire on deadline).
    pub focused: bool,
    /// Whether the primary pointer button is still held down with respect to
    /// input already delivered to the editor's widgets. Immediate-mode hosts
    /// that tick before drawing defer reporting pointer-up until after widgets
    /// process the release (and any same-frame Escape or final drag delta),
    /// then tick gestures again at the end of the pass with the actual button
    /// state so stranded pointer leases still close promptly.
    pub pointer_down: bool,
    /// Whether a text-editing control currently has keyboard focus.
    pub text_focused: bool,
    /// Whether the host has requested that the window close on this tick.
    pub closing: bool,
}

impl HostState {
    /// Minimal occluded/headless host state at `now` (`visible: false`).
    pub fn occluded(now: Instant) -> Self {
        Self {
            now,
            visible: false,
            focused: false,
            pointer_down: false,
            text_focused: false,
            closing: false,
        }
    }

    /// Minimal visible, focused host state at `now` (`visible: true`).
    #[cfg(any(test, feature = "test-support"))]
    pub fn visible_at(now: Instant) -> Self {
        Self {
            now,
            visible: true,
            focused: true,
            pointer_down: false,
            text_focused: false,
            closing: false,
        }
    }
}

/// When the host should next call [`crate::app::core::AppCore::tick`].
///
/// `immediate: true` means "schedule the next display frame" (never spin
/// synchronously). When `immediate` is `false` and `next_deadline` is `Some(d)`,
/// the host should schedule a timer wake after `d`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TickSchedule {
    pub immediate: bool,
    pub next_deadline: Option<Duration>,
}

/// Accumulates frame/timer wake requests written by any `&mut Editor` method
/// until [`crate::app::core::AppCore::tick`] drains them into a [`TickSchedule`].
#[derive(Clone, Copy, Debug, Default)]
pub struct ScheduleAccumulator {
    wake_now: bool,
    wake_after: Option<Instant>,
}

impl ScheduleAccumulator {
    /// Ask the host to schedule the next display frame.
    pub fn request_frame(&mut self) {
        self.wake_now = true;
    }

    /// Ask the host to wake no later than `at`.
    pub fn request_at(&mut self, at: Instant) {
        self.wake_after = Some(match self.wake_after {
            Some(existing) => existing.min(at),
            None => at,
        });
    }

    /// Ask the host to wake after `delay` from `now`.
    pub fn request_after(&mut self, now: Instant, delay: Duration) {
        if let Some(at) = now.checked_add(delay) {
            self.request_at(at);
        }
    }

    /// Drain all accumulated requests into a [`TickSchedule`] relative to `now`.
    pub fn drain(&mut self, now: Instant) -> TickSchedule {
        let immediate = std::mem::take(&mut self.wake_now);
        let next_deadline = self
            .wake_after
            .take()
            .map(|at| at.saturating_duration_since(now));
        TickSchedule {
            immediate,
            next_deadline,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_accumulator_keeps_earliest_deadline_and_drains_cleanly() {
        let mut acc = ScheduleAccumulator::default();
        let t0 = Instant::now();
        assert_eq!(acc.drain(t0), TickSchedule::default());

        acc.request_after(t0, Duration::from_millis(500));
        acc.request_after(t0, Duration::from_millis(120));
        acc.request_after(t0, Duration::from_millis(300));
        let first = acc.drain(t0);
        assert!(!first.immediate);
        assert_eq!(first.next_deadline, Some(Duration::from_millis(120)));
        // Drained state is empty on the next tick.
        assert_eq!(acc.drain(t0), TickSchedule::default());
    }

    #[test]
    fn schedule_accumulator_tracks_immediate_and_past_deadlines() {
        let mut acc = ScheduleAccumulator::default();
        let t0 = Instant::now();
        acc.request_frame();
        acc.request_at(t0);
        let later = t0 + Duration::from_millis(50);
        let sched = acc.drain(later);
        assert!(sched.immediate);
        assert_eq!(sched.next_deadline, Some(Duration::ZERO));
    }
}
