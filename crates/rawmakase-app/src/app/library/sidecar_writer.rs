//! Background XMP sidecar writer (`SidecarWriter`) and non-blocking
//! [`PauseGate`] coordination with `file_ops` and Read Metadata from Files.
//!
//! Runs on a dedicated background-priority thread with its own SQLite catalog
//! connection, modeled on [`crate::app::develop::autosave`]: panics are caught
//! per command and reset the connection, and a lost worker clears busy state
//! and respawns on the next request.
use crate::app::formatting::plural;
use crate::app::shell::host::Wake;
use crate::catalog::{
    Catalog, CatalogLocation, PhotoId, SidecarAcquire, SidecarNaming, SidecarWriteOutcome,
    write_sidecar_file,
};
use crate::xmp::sidecar::{DevelopAction, SidecarFields, SidecarMetadata};
use std::collections::{HashMap, HashSet};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Debounce window coalescing rapid metadata edits before an automatic flush.
pub const AUTO_DEBOUNCE: Duration = Duration::from_millis(400);

/// Timeout background `file_ops` and Read Metadata from Files threads wait for
/// at most one in-flight sidecar write + operation lock drop to finish.
pub const PAUSE_WAIT_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
struct PauseState {
    paused: bool,
    in_flight: bool,
}

/// Coordinates pausing [`SidecarWriter`] from the UI thread without blocking it.
///
/// The UI thread calls [`Self::set_paused`] (instant, infallible). Background
/// `file_ops` and Read Metadata from Files workers call [`Self::wait_idle`] off
/// the UI thread before touching files so at most one in-flight atomic write
/// finishes and drops its operation lock before they proceed.
#[derive(Default)]
pub struct PauseGate {
    state: Mutex<PauseState>,
    changed: Condvar,
}

pub struct InFlightGuard {
    gate: Arc<PauseGate>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut s = self.gate.state.lock().unwrap_or_else(|e| e.into_inner());
        s.in_flight = false;
        self.gate.changed.notify_all();
    }
}

impl PauseGate {
    pub fn set_paused(&self, paused: bool) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.paused = paused;
        self.changed.notify_all();
    }

    fn notify_all(&self) {
        let _s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.changed.notify_all();
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn is_paused(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).paused
    }

    /// Atomically checks `!paused` and marks `in_flight = true` under one lock.
    pub fn try_begin_file(self: &Arc<Self>) -> Option<InFlightGuard> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.paused {
            return None;
        }
        s.in_flight = true;
        Some(InFlightGuard {
            gate: Arc::clone(self),
        })
    }

    /// Waits while paused until either unpaused (atomically acquiring the
    /// in-flight guard) or `cancel`/`stop` is raised (returning `None`).
    fn wait_begin_file(
        self: &Arc<Self>,
        cancel: &AtomicBool,
        stop: &AtomicBool,
    ) -> Option<InFlightGuard> {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if cancel.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
                return None;
            }
            if !s.paused {
                s.in_flight = true;
                return Some(InFlightGuard {
                    gate: Arc::clone(self),
                });
            }
            let (guard, _) = self
                .changed
                .wait_timeout(s, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner());
            s = guard;
        }
    }

    /// Waits off the UI thread for any in-flight sidecar write to finish.
    pub fn wait_idle(&self, timeout: Duration) -> Result<(), &'static str> {
        let deadline = Instant::now() + timeout;
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while s.in_flight {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("Waiting for XMP sidecar write timed out");
            }
            let (guard, result) = self
                .changed
                .wait_timeout(s, remaining)
                .unwrap_or_else(|e| e.into_inner());
            s = guard;
            if result.timed_out() && s.in_flight {
                return Err("Waiting for XMP sidecar write timed out");
            }
        }
        Ok(())
    }
}

/// Summary of one manual Save Metadata to Files or automatic flush pass.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SidecarWriteReport {
    pub written: usize,
    pub unchanged: usize,
    pub offline: Vec<PathBuf>,
    pub missing: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
    pub cancelled: bool,
}

impl SidecarWriteReport {
    pub fn has_problems(&self) -> bool {
        !self.offline.is_empty() || !self.missing.is_empty() || !self.failed.is_empty()
    }

    pub fn manual_summary(&self) -> String {
        let mut parts = Vec::new();
        if self.cancelled {
            if self.written > 0 {
                parts.push(format!(
                    "Stopped · Saved metadata to {}",
                    plural(self.written, "file", "files")
                ));
            } else {
                parts.push("Stopped saving metadata".into());
            }
        } else if self.written > 0 {
            parts.push(format!(
                "Saved metadata to {}",
                plural(self.written, "file", "files")
            ));
        } else if !self.has_problems() {
            return "Metadata already up to date".into();
        }
        if !self.offline.is_empty() {
            parts.push(format!("{} offline", self.offline.len()));
        }
        if !self.missing.is_empty() {
            parts.push(format!("{} missing", self.missing.len()));
        }
        if !self.failed.is_empty() {
            parts.push(format!("{} failed", self.failed.len()));
        }
        parts.join(" · ")
    }

    pub fn details(&self) -> String {
        self.offline
            .iter()
            .map(|p| format!("{}: volume offline", p.display()))
            .chain(
                self.missing
                    .iter()
                    .map(|p| format!("{}: photo file is missing", p.display())),
            )
            .chain(
                self.failed
                    .iter()
                    .map(|(p, why)| format!("{}: {why}", p.display())),
            )
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Completed work event delivered from [`SidecarWriter::poll`] to the Library.
#[derive(Clone, Debug)]
pub enum SidecarFinished {
    Manual(SidecarWriteReport),
    AutoFailed(SidecarWriteReport),
    Panicked(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClearDeferred {
    None,
    OfflineOnly,
    All,
}

enum Command {
    AutoFlush {
        debounce: Duration,
        clear_deferred: ClearDeferred,
    },
    ManualSave {
        ids: Vec<PhotoId>,
        cancel: Arc<AtomicBool>,
    },
}

enum WorkerEvent {
    Started {
        manual: bool,
        total: usize,
    },
    Progress {
        manual: bool,
        done: usize,
        total: usize,
    },
    AutoFinished {
        deferred: usize,
        report: SidecarWriteReport,
    },
    ManualFinished {
        deferred: usize,
        report: SidecarWriteReport,
    },
    Panicked(String),
}

type WriteFn = fn(
    &Path,
    bool,
    SidecarNaming,
    &SidecarMetadata,
    SidecarFields,
) -> anyhow::Result<SidecarWriteOutcome>;

struct WorkerHandle {
    tx: Sender<Command>,
    rx: Receiver<WorkerEvent>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Background XMP sidecar writer owned by [`super::core::LibraryCore`].
pub struct SidecarWriter {
    location: CatalogLocation,
    ctx: Wake,
    libraries: crate::libraries::Libraries,
    pause_gate: Arc<PauseGate>,
    stop_flag: Arc<AtomicBool>,
    manual_waiting: Arc<AtomicBool>,
    worker: Option<WorkerHandle>,
    manual_cancel: Option<Arc<AtomicBool>>,
    auto_running: bool,
    progress: Option<(bool, usize, usize)>,
    deferred_count: usize,
    debounce: Duration,
    write_fn: WriteFn,
}

impl SidecarWriter {
    pub fn new(
        location: CatalogLocation,
        ctx: Wake,
        libraries: crate::libraries::Libraries,
    ) -> Self {
        Self {
            location,
            ctx,
            libraries,
            pause_gate: Arc::new(PauseGate::default()),
            stop_flag: Arc::new(AtomicBool::new(false)),
            manual_waiting: Arc::new(AtomicBool::new(false)),
            worker: None,
            manual_cancel: None,
            auto_running: false,
            progress: None,
            deferred_count: 0,
            debounce: AUTO_DEBOUNCE,
            write_fn: write_sidecar_file,
        }
    }

    pub fn pause_gate(&self) -> Arc<PauseGate> {
        Arc::clone(&self.pause_gate)
    }

    pub fn set_paused(&self, paused: bool) {
        self.pause_gate.set_paused(paused);
    }

    /// Requests a debounced automatic flush of `sidecar_pending`.
    pub fn nudge_auto(&mut self) {
        self.send_auto(self.debounce, ClearDeferred::None);
    }

    /// Clears offline deferrals after volume reconnect and flushes immediately.
    pub fn retry_offline(&mut self) {
        self.send_auto(Duration::ZERO, ClearDeferred::OfflineOnly);
    }

    /// Clears all deferrals (Preferences › Retry Now) and flushes immediately.
    pub fn retry_all(&mut self) {
        self.send_auto(Duration::ZERO, ClearDeferred::All);
    }

    fn send_auto(&mut self, debounce: Duration, clear_deferred: ClearDeferred) {
        if self.stop_flag.load(Ordering::Relaxed) {
            return;
        }
        let Some(worker) = self.ensure_worker() else {
            return;
        };
        if worker
            .tx
            .send(Command::AutoFlush {
                debounce,
                clear_deferred,
            })
            .is_err()
        {
            self.worker = None;
            self.manual_cancel = None;
            self.manual_waiting.store(false, Ordering::Release);
            self.auto_running = false;
            self.progress = None;
            if let Some(worker) = self.ensure_worker() {
                let _ = worker.tx.send(Command::AutoFlush {
                    debounce,
                    clear_deferred,
                });
            }
        }
    }

    /// Starts an immediate manual Save Metadata to Files batch for master `ids`.
    pub fn save_manual(&mut self, ids: Vec<PhotoId>) -> Result<(), &'static str> {
        if self.manual_cancel.is_some() {
            return Err("Already saving metadata to files; try again when it finishes");
        }
        if self.stop_flag.load(Ordering::Relaxed) {
            return Err("Sidecar writer is stopping");
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let total = ids.len();
        self.manual_waiting.store(true, Ordering::Release);
        let cmd = Command::ManualSave {
            ids,
            cancel: Arc::clone(&cancel),
        };
        let sent = if let Some(worker) = self.ensure_worker() {
            worker.tx.send(cmd)
        } else {
            self.manual_waiting.store(false, Ordering::Release);
            return Err("Could not start sidecar writer");
        };
        if let Err(mpsc::SendError(cmd)) = sent {
            // Worker died before send: respawn once.
            self.worker = None;
            if let Some(worker) = self.ensure_worker() {
                if worker.tx.send(cmd).is_err() {
                    self.worker = None;
                    self.manual_waiting.store(false, Ordering::Release);
                    return Err("Sidecar writer stopped unexpectedly");
                }
            } else {
                self.manual_waiting.store(false, Ordering::Release);
                return Err("Could not start sidecar writer");
            }
        }
        self.manual_cancel = Some(cancel);
        self.progress = Some((true, 0, total));
        Ok(())
    }

    pub fn cancel_manual(&mut self) {
        if let Some(cancel) = &self.manual_cancel {
            cancel.store(true, Ordering::Release);
            self.pause_gate.notify_all();
        }
    }

    pub fn manual_running(&self) -> bool {
        self.manual_cancel.is_some()
    }

    pub fn busy(&self) -> bool {
        self.manual_cancel.is_some() || self.auto_running
    }

    /// `(manual, done, total)` while actively writing a batch.
    pub fn progress(&self) -> Option<(bool, usize, usize)> {
        self.progress
    }

    pub fn deferred_count(&self) -> usize {
        self.deferred_count
    }

    pub fn clear_deferred(&mut self) {
        self.deferred_count = 0;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_deferred_count_for_tests(&mut self, count: usize) {
        self.deferred_count = count;
    }

    /// Drains worker progress and completion events.
    pub fn poll(&mut self) -> Vec<SidecarFinished> {
        let mut finished = Vec::new();
        let mut lost = false;
        if let Some(worker) = &self.worker {
            loop {
                match worker.rx.try_recv() {
                    Ok(WorkerEvent::Started { manual, total }) => {
                        if !manual {
                            self.auto_running = true;
                        }
                        if manual || self.manual_cancel.is_none() {
                            self.progress = Some((manual, 0, total));
                        }
                    }
                    Ok(WorkerEvent::Progress {
                        manual,
                        done,
                        total,
                    }) => {
                        if !manual {
                            self.auto_running = true;
                        }
                        if manual || self.manual_cancel.is_none() {
                            self.progress = Some((manual, done, total));
                        }
                    }
                    Ok(WorkerEvent::AutoFinished { deferred, report }) => {
                        self.auto_running = false;
                        self.deferred_count = deferred;
                        if self.manual_cancel.is_none() {
                            self.progress = None;
                        }
                        if !report.failed.is_empty() {
                            finished.push(SidecarFinished::AutoFailed(report));
                        }
                    }
                    Ok(WorkerEvent::ManualFinished { deferred, report }) => {
                        self.manual_cancel = None;
                        self.deferred_count = deferred;
                        if !self.auto_running {
                            self.progress = None;
                        }
                        finished.push(SidecarFinished::Manual(report));
                    }
                    Ok(WorkerEvent::Panicked(message)) => {
                        self.manual_cancel = None;
                        self.auto_running = false;
                        self.progress = None;
                        finished.push(SidecarFinished::Panicked(message));
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        lost = true;
                        break;
                    }
                }
            }
        }
        if lost {
            let was_manual = self.manual_cancel.take().is_some();
            self.manual_waiting.store(false, Ordering::Release);
            self.auto_running = false;
            self.progress = None;
            self.worker = None;
            if was_manual {
                finished.push(SidecarFinished::Panicked(
                    "The sidecar writer thread stopped unexpectedly".into(),
                ));
            }
        }
        finished
    }

    /// Stops the worker at exit or catalog switch; returns a
    /// [`crate::app::task::lifecycle::Stopping`] handle for bounded exit joining
    /// without blocking in `Drop`.
    pub fn stop(&mut self) -> crate::app::task::lifecycle::Stopping {
        self.stop_flag.store(true, Ordering::Release);
        self.manual_waiting.store(false, Ordering::Release);
        if let Some(cancel) = &self.manual_cancel {
            cancel.store(true, Ordering::Release);
        }
        self.pause_gate.set_paused(true);
        self.manual_cancel = None;
        self.auto_running = false;
        self.progress = None;
        let thread = self.worker.take().and_then(|w| w.thread);
        crate::app::task::lifecycle::Stopping::new(thread)
    }

    fn ensure_worker(&mut self) -> Option<&WorkerHandle> {
        if self.worker.is_none() {
            let (tx, cmd_rx) = mpsc::channel();
            let (evt_tx, rx) = mpsc::channel();
            let location = self.location.clone();
            let ctx = self.ctx.clone();
            let libraries = self.libraries.clone();
            let pause_gate = Arc::clone(&self.pause_gate);
            let stop_flag = Arc::clone(&self.stop_flag);
            let manual_waiting = Arc::clone(&self.manual_waiting);
            let write_fn = self.write_fn;
            let thread = crate::raw::spawn_background(move || {
                worker_loop(
                    location,
                    cmd_rx,
                    evt_tx,
                    ctx,
                    libraries,
                    pause_gate,
                    stop_flag,
                    manual_waiting,
                    write_fn,
                );
            });
            self.worker = Some(WorkerHandle {
                tx,
                rx,
                thread: Some(thread),
            });
        }
        self.worker.as_ref()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_debounce_for_tests(&mut self, debounce: Duration) {
        self.debounce = debounce;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_write_fn_for_tests(&mut self, write_fn: WriteFn) {
        let _ = self.stop();
        self.stop_flag = Arc::new(AtomicBool::new(false));
        self.pause_gate.set_paused(false);
        self.write_fn = write_fn;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn simulate_lost_worker_for_tests(&mut self) {
        let (tx, _) = mpsc::channel();
        let (_, rx) = mpsc::channel();
        self.manual_cancel = Some(Arc::new(AtomicBool::new(false)));
        self.manual_waiting.store(true, Ordering::Release);
        self.auto_running = true;
        self.progress = Some((true, 0, 1));
        self.worker = Some(WorkerHandle {
            tx,
            rx,
            thread: None,
        });
    }
}

impl Drop for SidecarWriter {
    fn drop(&mut self) {
        // Signal only; never join in Drop (docs/shutdown.md).
        self.stop_flag.store(true, Ordering::Release);
        self.manual_waiting.store(false, Ordering::Release);
        if let Some(cancel) = &self.manual_cancel {
            cancel.store(true, Ordering::Release);
        }
        self.pause_gate.set_paused(true);
        self.worker = None;
    }
}

#[derive(Default)]
struct Deferred {
    /// Offline or missing photos; cleared together when volume availability changes.
    unavailable: HashMap<PhotoId, i64>,
    failed: HashMap<PhotoId, i64>,
}

impl Deferred {
    fn clear(&mut self, which: ClearDeferred) {
        match which {
            ClearDeferred::None => {}
            ClearDeferred::OfflineOnly => self.unavailable.clear(),
            ClearDeferred::All => {
                self.unavailable.clear();
                self.failed.clear();
            }
        }
    }

    fn forget(&mut self, id: PhotoId) {
        self.unavailable.remove(&id);
        self.failed.remove(&id);
    }

    fn is_deferred_at(&self, id: PhotoId, listed_seq: i64) -> bool {
        self.unavailable.get(&id).is_some_and(|&s| listed_seq <= s)
            || self.failed.get(&id).is_some_and(|&s| listed_seq <= s)
    }

    fn prune_against(&mut self, pending: &HashSet<PhotoId>) {
        self.unavailable.retain(|id, _| pending.contains(id));
        self.failed.retain(|id, _| pending.contains(id));
    }

    fn count(&self) -> usize {
        let mut ids: HashSet<PhotoId> = HashSet::new();
        ids.extend(self.unavailable.keys().copied());
        ids.extend(self.failed.keys().copied());
        ids.len()
    }
}

fn record_write_outcome(
    catalog: &mut Catalog,
    deferred: &mut Deferred,
    report: &mut SidecarWriteReport,
    id: PhotoId,
    path: &Path,
    pending_seq: Option<i64>,
    outcome: anyhow::Result<SidecarWriteOutcome>,
) {
    deferred.forget(id);
    match outcome {
        Ok(SidecarWriteOutcome::Written(_)) => {
            if let Some(seq) = pending_seq {
                let _ = catalog.complete_sidecar_write(id, seq);
            }
            report.written += 1;
        }
        Ok(SidecarWriteOutcome::Unchanged(_)) => {
            if let Some(seq) = pending_seq {
                let _ = catalog.complete_sidecar_write(id, seq);
            }
            report.unchanged += 1;
        }
        Ok(SidecarWriteOutcome::Offline(p)) => {
            if let Some(seq) = pending_seq {
                deferred.unavailable.insert(id, seq);
            }
            report.offline.push(p);
        }
        Ok(SidecarWriteOutcome::Missing(p)) => {
            if let Some(seq) = pending_seq {
                deferred.unavailable.insert(id, seq);
            }
            report.missing.push(p);
        }
        Err(e) => {
            if let Some(seq) = pending_seq {
                deferred.failed.insert(id, seq);
            }
            report.failed.push((path.to_path_buf(), format!("{e:#}")));
        }
    }
}

fn ensure_catalog<'a>(
    catalog: &'a mut Option<Catalog>,
    location: &CatalogLocation,
) -> anyhow::Result<&'a mut Catalog> {
    if catalog
        .as_ref()
        .is_none_or(|c: &Catalog| c.location() != location)
    {
        *catalog = None;
        *catalog = Some(crate::catalog_environment::catalogs().open(location)?);
    }
    Ok(catalog.as_mut().expect("opened above"))
}

/// Checks whether a photo's volume/root is online when `photo_path` is not on disk.
fn volume_online_for(photo_path: &Path, roots: &[PathBuf]) -> bool {
    if photo_path.as_os_str().is_empty() {
        return false;
    }
    if photo_path.parent().is_some_and(|p| p.is_dir()) {
        return true;
    }
    roots
        .iter()
        .filter(|r| !r.as_os_str().is_empty() && photo_path.starts_with(r))
        .max_by_key(|r| r.as_os_str().len())
        .is_some_and(|r| r.is_dir())
}

fn resolved_roots(catalog: &Catalog) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(roots) = catalog.roots() {
        for (_, original, mapped) in roots {
            let p = PathBuf::from(mapped.unwrap_or(original));
            if !p.as_os_str().is_empty() {
                out.push(p);
            }
        }
    }
    if let Ok(overrides) = catalog.overrides() {
        for list in overrides.values() {
            for ov in list {
                let p = PathBuf::from(&ov.path);
                if !p.as_os_str().is_empty() {
                    out.push(p);
                }
            }
        }
    }
    out
}

const BUSY_RETRY_DELAY: Duration = Duration::from_secs(3);

enum AutoFlushNext {
    Done,
    YieldedForManual,
    RetryBusy,
}

#[allow(clippy::too_many_arguments)]
fn worker_loop(
    location: CatalogLocation,
    rx: Receiver<Command>,
    tx: Sender<WorkerEvent>,
    ctx: Wake,
    libraries: crate::libraries::Libraries,
    pause_gate: Arc<PauseGate>,
    stop_flag: Arc<AtomicBool>,
    manual_waiting: Arc<AtomicBool>,
    write_fn: WriteFn,
) {
    let mut catalog: Option<Catalog> = None;
    let mut deferred = Deferred::default();
    let mut auto_deadline: Option<Instant> = None;

    loop {
        if stop_flag.load(Ordering::Acquire) {
            return;
        }
        let next = match auto_deadline {
            Some(deadline) => {
                let wait = deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(wait) {
                    Ok(cmd) => Some(cmd),
                    Err(RecvTimeoutError::Timeout) => {
                        auto_deadline = None;
                        None
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            None => match rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => return,
            },
        };

        if stop_flag.load(Ordering::Acquire) {
            return;
        }

        match next {
            Some(Command::AutoFlush {
                debounce,
                clear_deferred,
            }) => {
                deferred.clear(clear_deferred);
                if debounce.is_zero() {
                    auto_deadline = None;
                    let res = panic::catch_unwind(AssertUnwindSafe(|| {
                        run_auto_flush(
                            &mut catalog,
                            &location,
                            &libraries,
                            &mut deferred,
                            &pause_gate,
                            &stop_flag,
                            &manual_waiting,
                            &tx,
                            &ctx,
                            write_fn,
                        )
                    }));
                    apply_auto_next(res, &mut catalog, &mut auto_deadline, &tx, &ctx);
                } else {
                    auto_deadline = Some(Instant::now() + debounce);
                }
            }
            Some(Command::ManualSave { ids, cancel }) => {
                manual_waiting.store(false, Ordering::Release);
                let res = panic::catch_unwind(AssertUnwindSafe(|| {
                    run_manual_save(
                        &mut catalog,
                        &location,
                        &libraries,
                        &ids,
                        &cancel,
                        &mut deferred,
                        &pause_gate,
                        &stop_flag,
                        &tx,
                        &ctx,
                        write_fn,
                    )
                }));
                handle_panic_result(res, &mut catalog, &tx, &ctx);
            }
            None => {
                // Debounce expired: run automatic flush now.
                let res = panic::catch_unwind(AssertUnwindSafe(|| {
                    run_auto_flush(
                        &mut catalog,
                        &location,
                        &libraries,
                        &mut deferred,
                        &pause_gate,
                        &stop_flag,
                        &manual_waiting,
                        &tx,
                        &ctx,
                        write_fn,
                    )
                }));
                apply_auto_next(res, &mut catalog, &mut auto_deadline, &tx, &ctx);
            }
        }
    }
}

fn apply_auto_next(
    res: std::thread::Result<anyhow::Result<AutoFlushNext>>,
    catalog: &mut Option<Catalog>,
    auto_deadline: &mut Option<Instant>,
    tx: &Sender<WorkerEvent>,
    ctx: &Wake,
) {
    match res {
        Ok(Ok(AutoFlushNext::Done)) => {}
        Ok(Ok(AutoFlushNext::YieldedForManual)) => {
            *auto_deadline = Some(Instant::now());
        }
        Ok(Ok(AutoFlushNext::RetryBusy)) => {
            *auto_deadline = Some(Instant::now() + BUSY_RETRY_DELAY);
        }
        Ok(Err(e)) => {
            *catalog = None;
            let _ = tx.send(WorkerEvent::Panicked(format!(
                "Sidecar writer error: {e:#}"
            )));
            ctx();
        }
        Err(_) => {
            *catalog = None;
            let _ = tx.send(WorkerEvent::Panicked(
                "Writing XMP sidecars stopped unexpectedly".into(),
            ));
            ctx();
        }
    }
}

fn handle_panic_result(
    res: std::thread::Result<anyhow::Result<()>>,
    catalog: &mut Option<Catalog>,
    tx: &Sender<WorkerEvent>,
    ctx: &Wake,
) {
    match res {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            *catalog = None;
            let _ = tx.send(WorkerEvent::Panicked(format!(
                "Sidecar writer error: {e:#}"
            )));
            ctx();
        }
        Err(_) => {
            *catalog = None;
            let _ = tx.send(WorkerEvent::Panicked(
                "Writing XMP sidecars stopped unexpectedly".into(),
            ));
            ctx();
        }
    }
}

/// Resolves Camera Raw develop settings for `snap` when Develop sidecar
/// writing is enabled and `fields` requests [`SidecarFields::DEVELOP`].
///
/// Header metadata is read in pieces without decoding pixels when possible,
/// falling back to [`crate::photo::open_source`] only when needed.
#[allow(clippy::too_many_arguments)]
fn resolve_develop(
    path: &Path,
    naming: SidecarNaming,
    edit: &crate::edits::EditRecord,
    fields: SidecarFields,
    write_develop: bool,
    libraries: &crate::libraries::Libraries,
    cancel: rawmakase_cancel::Cancel<'_>,
) -> anyhow::Result<Option<DevelopAction>> {
    if !write_develop || !fields.contains(SidecarFields::DEVELOP) {
        return Ok(None);
    }
    if !path.is_file() {
        return Ok(None);
    }
    let read_metadata = || -> anyhow::Result<crate::camera_data::Metadata> {
        match crate::photo::source_metadata(path, &libraries.lenses) {
            Ok(m) => Ok(m),
            Err(_) => Ok(crate::photo::open_source(path, &libraries.lenses, cancel)?
                .metadata()
                .clone()),
        }
    };
    let raw_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if edit.recipe.is_some() {
        let Some(saved) = edit.saved(path)? else {
            return Ok(None);
        };
        let metadata = read_metadata()?;
        let crop = saved
            .recipe
            .constrain_crop
            .then(|| crate::develop::rendered_crop(&saved.recipe, &metadata));
        return Ok(Some(DevelopAction::Settings(
            crate::xmp::write::sidecar_develop(&saved.recipe, &metadata, raw_name, crop),
        )));
    }
    if fields.contains(SidecarFields::REVERT_DEVELOP) && edit.lightroom().is_none() {
        if crate::catalog::sidecar_has_external_develop(path, naming, None) {
            return Ok(None);
        }
        return Ok(Some(DevelopAction::Cleared {
            orientation: edit
                .orientation
                .map(crate::model::orientation::Orientation::exif),
        }));
    }
    if let Some(lr_text) = edit.lightroom() {
        // Never degrade an existing sidecar's original Lightroom `crs:*` with
        // a re-serialization of `lightroom_develop` while unedited in RAWmakase.
        // Under REVERT_DEVELOP (e.g. Undo of Sync or Set Copy as Master), only
        // overwrite a sidecar whose `crs:*` was written by RAWmakase; if the
        // file still holds Lightroom's untouched external `crs:*` (e.g. Sync
        // never flushed before Undo, or ran with `write_develop` off), preserve
        // it intact.
        let preserve_existing = if fields.contains(SidecarFields::REVERT_DEVELOP) {
            crate::catalog::sidecar_has_external_develop(path, naming, Some(lr_text))
        } else {
            crate::catalog::sidecar_has_develop(path, naming)
        };
        if preserve_existing {
            return Ok(None);
        }
        let metadata = read_metadata()?;
        let (profiles, _) = libraries.profiles.installed(&metadata);
        let profiles = crate::camera_look::with_default(
            path,
            &libraries.lenses,
            &libraries.fits,
            &metadata,
            profiles,
            cancel,
        );
        cancel.check("Sidecar write cancelled")?;
        let (mut recipe, _) = crate::edits::lightroom_edit(lr_text, &metadata, &profiles)?;
        crate::edits::orient(&mut recipe, &metadata, edit.orientation);
        let crop = recipe
            .constrain_crop
            .then(|| crate::develop::rendered_crop(&recipe, &metadata));
        return Ok(Some(DevelopAction::Settings(
            crate::xmp::write::sidecar_develop(&recipe, &metadata, raw_name, crop),
        )));
    }
    Ok(None)
}

fn strip_develop_fields(fields: SidecarFields) -> SidecarFields {
    SidecarFields::from_bits_truncate(
        fields.bits() & !(SidecarFields::DEVELOP.bits() | SidecarFields::REVERT_DEVELOP.bits()),
    )
}

#[allow(clippy::too_many_arguments)]
fn run_auto_flush(
    catalog_slot: &mut Option<Catalog>,
    location: &CatalogLocation,
    libraries: &crate::libraries::Libraries,
    deferred: &mut Deferred,
    pause_gate: &Arc<PauseGate>,
    stop_flag: &AtomicBool,
    manual_waiting: &AtomicBool,
    tx: &Sender<WorkerEvent>,
    ctx: &Wake,
    write_fn: WriteFn,
) -> anyhow::Result<AutoFlushNext> {
    let catalog = ensure_catalog(catalog_slot, location)?;
    let settings = catalog.sidecar_settings()?;
    if !settings.auto_write {
        deferred.clear(ClearDeferred::All);
        let _ = tx.send(WorkerEvent::AutoFinished {
            deferred: 0,
            report: SidecarWriteReport::default(),
        });
        ctx();
        return Ok(AutoFlushNext::Done);
    }

    let pending = catalog.pending_sidecars()?;
    let pending_set: HashSet<PhotoId> = pending.iter().map(|(id, _)| *id).collect();
    deferred.prune_against(&pending_set);

    let candidates: Vec<(PhotoId, i64)> = pending
        .into_iter()
        .filter(|(id, seq)| !deferred.is_deferred_at(*id, *seq))
        .collect();

    if candidates.is_empty() {
        let _ = tx.send(WorkerEvent::AutoFinished {
            deferred: deferred.count(),
            report: SidecarWriteReport::default(),
        });
        ctx();
        return Ok(AutoFlushNext::Done);
    }

    let roots = resolved_roots(catalog);
    let total = candidates.len();
    let _ = tx.send(WorkerEvent::Started {
        manual: false,
        total,
    });
    ctx();

    let mut report = SidecarWriteReport::default();
    let mut next = AutoFlushNext::Done;
    let creator_tool = format!("RAWmakase {}", crate::build_info::VERSION);

    for (index, (id, listed_seq)) in candidates.into_iter().enumerate() {
        if stop_flag.load(Ordering::Acquire) {
            break;
        }
        if manual_waiting.load(Ordering::Acquire) {
            next = AutoFlushNext::YieldedForManual;
            break;
        }
        let Some(_in_flight) = pause_gate.try_begin_file() else {
            break;
        };

        match catalog.acquire_sidecar_write()? {
            SidecarAcquire::Busy => {
                next = AutoFlushNext::RetryBusy;
                break;
            }
            SidecarAcquire::Unresolved => {
                // Defer until recovery completes.
                break;
            }
            SidecarAcquire::Acquired(_guard) => {
                let now = crate::time::now_xmp();
                let snapshot = catalog.sidecar_snapshot(id, &creator_tool, &now)?;
                match snapshot {
                    None => {
                        let _ = catalog.complete_sidecar_write(id, listed_seq);
                        deferred.forget(id);
                    }
                    Some(mut snap) => {
                        let Some((snap_seq, mut snap_fields)) = snap.pending else {
                            deferred.forget(id);
                            continue;
                        };
                        let write_develop = snap.write_develop;
                        if !write_develop {
                            snap_fields = strip_develop_fields(snap_fields);
                        }
                        let online = volume_online_for(&snap.path, &roots);
                        let outcome = if snap_fields.is_empty() {
                            Ok(SidecarWriteOutcome::Unchanged(snap.path.clone()))
                        } else {
                            let cancel = rawmakase_cancel::Cancel::new(stop_flag);
                            match resolve_develop(
                                &snap.path,
                                settings.naming,
                                &snap.edit,
                                snap_fields,
                                write_develop,
                                libraries,
                                cancel,
                            ) {
                                Ok(develop) => {
                                    snap.data.develop = develop;
                                    write_fn(
                                        &snap.path,
                                        online,
                                        settings.naming,
                                        &snap.data,
                                        snap_fields,
                                    )
                                }
                                Err(_) if stop_flag.load(Ordering::Acquire) => break,
                                Err(e) => {
                                    // Still write descriptive metadata fields so a Develop
                                    // resolution failure never blocks ratings/keywords/titles,
                                    // while reporting and deferring the Develop error.
                                    let meta_fields = strip_develop_fields(snap_fields);
                                    if !meta_fields.is_empty() {
                                        let _ = write_fn(
                                            &snap.path,
                                            online,
                                            settings.naming,
                                            &snap.data,
                                            meta_fields,
                                        );
                                    }
                                    Err(e)
                                }
                            }
                        };
                        record_write_outcome(
                            catalog,
                            deferred,
                            &mut report,
                            id,
                            &snap.path,
                            Some(snap_seq),
                            outcome,
                        );
                    }
                }
            }
        }
        // `_guard` and `_in_flight` both dropped here between files.
        let _ = tx.send(WorkerEvent::Progress {
            manual: false,
            done: index + 1,
            total,
        });
        ctx();
    }

    let _ = tx.send(WorkerEvent::AutoFinished {
        deferred: deferred.count(),
        report,
    });
    ctx();
    Ok(next)
}

#[allow(clippy::too_many_arguments)]
fn run_manual_save(
    catalog_slot: &mut Option<Catalog>,
    location: &CatalogLocation,
    libraries: &crate::libraries::Libraries,
    ids: &[PhotoId],
    cancel: &AtomicBool,
    deferred: &mut Deferred,
    pause_gate: &Arc<PauseGate>,
    stop_flag: &AtomicBool,
    tx: &Sender<WorkerEvent>,
    ctx: &Wake,
    write_fn: WriteFn,
) -> anyhow::Result<()> {
    let catalog = ensure_catalog(catalog_slot, location)?;
    let settings = catalog.sidecar_settings()?;
    let roots = resolved_roots(catalog);
    let total = ids.len();
    let _ = tx.send(WorkerEvent::Started {
        manual: true,
        total,
    });
    ctx();

    let mut report = SidecarWriteReport::default();
    let creator_tool = format!("RAWmakase {}", crate::build_info::VERSION);

    for (index, &id) in ids.iter().enumerate() {
        let Some(_in_flight) = pause_gate.wait_begin_file(cancel, stop_flag) else {
            report.cancelled = true;
            break;
        };

        deferred.forget(id);
        match catalog.acquire_sidecar_write()? {
            SidecarAcquire::Busy => {
                report.failed.push((
                    PathBuf::from(format!("Photo #{}", id.0)),
                    "Another file operation is using this catalog".into(),
                ));
                break;
            }
            SidecarAcquire::Unresolved => {
                report.failed.push((
                    PathBuf::from(format!("Photo #{}", id.0)),
                    "Finish unfinished file operations before saving metadata".into(),
                ));
                break;
            }
            SidecarAcquire::Acquired(_guard) => {
                let now = crate::time::now_xmp();
                if let Some(mut snap) = catalog.sidecar_snapshot(id, &creator_tool, &now)? {
                    let online = volume_online_for(&snap.path, &roots);
                    let write_develop = snap.write_develop;
                    let base = if write_develop {
                        SidecarFields::ALL_WITH_DEVELOP | SidecarFields::REVERT_DEVELOP
                    } else {
                        SidecarFields::ALL
                    };
                    let mut fields = base | snap.pending.map_or(SidecarFields::EMPTY, |(_, f)| f);
                    if !write_develop {
                        fields = strip_develop_fields(fields);
                    }
                    let cancel_token = rawmakase_cancel::Cancel::new(cancel);
                    let outcome = match resolve_develop(
                        &snap.path,
                        settings.naming,
                        &snap.edit,
                        fields,
                        write_develop,
                        libraries,
                        cancel_token,
                    ) {
                        Ok(develop) => {
                            snap.data.develop = develop;
                            write_fn(&snap.path, online, settings.naming, &snap.data, fields)
                        }
                        Err(_)
                            if cancel.load(Ordering::Acquire)
                                || stop_flag.load(Ordering::Acquire) =>
                        {
                            report.cancelled = true;
                            break;
                        }
                        Err(e) => {
                            let meta_fields = strip_develop_fields(fields);
                            if !meta_fields.is_empty() {
                                let _ = write_fn(
                                    &snap.path,
                                    online,
                                    settings.naming,
                                    &snap.data,
                                    meta_fields,
                                );
                            }
                            Err(e)
                        }
                    };
                    record_write_outcome(
                        catalog,
                        deferred,
                        &mut report,
                        id,
                        &snap.path,
                        snap.pending.map(|(seq, _)| seq),
                        outcome,
                    );
                }
            }
        }
        let _ = tx.send(WorkerEvent::Progress {
            manual: true,
            done: index + 1,
            total,
        });
        ctx();
    }

    let _ = tx.send(WorkerEvent::ManualFinished {
        deferred: deferred.count(),
        report,
    });
    ctx();
    Ok(())
}
