//! Reading something from many photos' files in the background, a batch at a
//! time, for the catalog: capture times, camera settings. Dropping the
//! reader stops it.
use crate::catalog::PhotoId;
use crate::platform::volume::{DirLocality, LocalityCache};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, TryRecvError, channel},
    },
    time::{Duration, Instant},
};

/// Called after each batch is read, so whoever shows it polls (a window
/// asks for a repaint).
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Photos read between two updates of the catalog.
const BATCH: usize = 32;

/// Brief interruptible pause between consecutive files on a non-local
/// (network/FUSE) mount so interactive SMB requests (`stat`, `open`, thumbnails)
/// do not queue behind a solid wall of background catalog reads.
pub(super) const REMOTE_FILE_YIELD: Duration = Duration::from_millis(25);

/// Shared pause and remote-volume serialization gate for automatic background
/// catalog readers (`capture_times`, `photo_info`, `import_stacks`, and
/// `checksums`). Replaced on [`super::CatalogSession::stop_backfill`] so a
/// detached reader stuck on a stalled mount cannot wedge a newer generation.
pub(super) struct BackfillControl {
    state: Mutex<ControlState>,
    wake: Condvar,
}

#[derive(Default)]
struct ControlState {
    /// Paused while foreground work is active (Develop/Reference loads,
    /// exports, preview builds, or visible Library thumbnails/edited/screen
    /// previews).
    foreground_paused: bool,
    /// Paused explicitly by Preferences › Catalog › Pause checksums (applies
    /// to the checksum reader only).
    checksums_user_paused: bool,
    /// Number of automatic header-backfill readers (`capture_times`,
    /// `photo_info`, `import_stacks`) that have not yet ruled out or finished
    /// remote files. Checksums wait for this to drop to zero before touching
    /// remote mounts so two walkers do not compete over SMB.
    remote_backfill_active: usize,
    /// Serializes remote file reads across concurrent backfill readers so at
    /// most one background reader issues requests to a remote share at a time.
    remote_slot_busy: bool,
}

impl Default for BackfillControl {
    fn default() -> Self {
        Self::new(false, false)
    }
}

/// Keeps `remote_backfill_active` incremented until a backfill worker rules out
/// remote files or finishes (including on cancellation or panic).
pub(super) struct RemoteBackfillGuard(Arc<BackfillControl>);

impl Drop for RemoteBackfillGuard {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.remote_backfill_active = state.remote_backfill_active.saturating_sub(1);
        if state.remote_backfill_active == 0 {
            self.0.wake.notify_all();
        }
    }
}

/// Holds the single remote-volume file-read slot for one file read.
pub(super) struct RemoteSlotGuard(Arc<BackfillControl>);

impl Drop for RemoteSlotGuard {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        state.remote_slot_busy = false;
        self.0.wake.notify_all();
    }
}

/// Result of checking a checksum batcher before blocking in
/// [`BackfillControl::wait_checksums`].
pub(super) enum WaitFlush {
    /// Keep waiting; `Some(d)` wakes once `d` elapses to flush buffered items,
    /// `None` waits without a timer until state changes or cancellation.
    Sleep(Option<Duration>),
    /// The consumer disconnected; stop immediately.
    Stop,
}

impl BackfillControl {
    pub(super) fn new(foreground_paused: bool, checksums_user_paused: bool) -> Self {
        Self {
            state: Mutex::new(ControlState {
                foreground_paused,
                checksums_user_paused,
                remote_backfill_active: 0,
                remote_slot_busy: false,
            }),
            wake: Condvar::new(),
        }
    }

    pub(super) fn pause_flags(&self) -> (bool, bool) {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        (state.foreground_paused, state.checksums_user_paused)
    }

    pub(super) fn set_foreground_paused(&self, paused: bool) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.foreground_paused != paused {
            state.foreground_paused = paused;
            if !paused {
                self.wake.notify_all();
            }
        }
    }

    pub(super) fn set_checksums_user_paused(&self, paused: bool) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.checksums_user_paused != paused {
            state.checksums_user_paused = paused;
            if !paused {
                self.wake.notify_all();
            }
        }
    }

    /// Wakes all waiters after a reader sets its `cancel` flag. Taking the
    /// mutex first prevents lost wakeups between a waiter's cancel check and
    /// its condvar wait.
    pub(super) fn wake_all(&self) {
        let _guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.wake.notify_all();
    }

    pub(super) fn is_foreground_paused(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .foreground_paused
    }

    /// Blocks while `foreground_paused` is set until unpaused or cancelled.
    /// Returns `false` if cancelled.
    pub(super) fn wait_foreground(&self, cancel: &AtomicBool) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while state.foreground_paused && !cancel.load(Ordering::Acquire) {
            state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        !cancel.load(Ordering::Acquire)
    }

    /// Marks an automatic backfill reader as potentially having remote files
    /// until the returned guard is dropped.
    pub(super) fn acquire_remote_backfill(self: &Arc<Self>) -> RemoteBackfillGuard {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.remote_backfill_active += 1;
        RemoteBackfillGuard(Arc::clone(self))
    }

    /// Waits for foreground pause and the remote-volume slot to clear, then
    /// claims the slot until the returned guard is dropped. Returns `None` if
    /// cancelled.
    pub(super) fn acquire_remote_slot(
        self: &Arc<Self>,
        cancel: &AtomicBool,
    ) -> Option<RemoteSlotGuard> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while (state.foreground_paused || state.remote_slot_busy) && !cancel.load(Ordering::Acquire)
        {
            state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        state.remote_slot_busy = true;
        Some(RemoteSlotGuard(Arc::clone(self)))
    }

    /// Sleeps for `delay` (waking immediately on `cancel`), then waits out any
    /// active foreground pause. Returns `false` if cancelled.
    pub(super) fn yield_remote(&self, cancel: &AtomicBool, delay: Duration) -> bool {
        if !self.sleep_interruptible(cancel, delay) {
            return false;
        }
        self.wait_foreground(cancel)
    }

    /// Interruptible sleep for `delay` that wakes immediately if `cancel` is
    /// raised. Returns `false` if cancelled.
    pub(super) fn sleep_interruptible(&self, cancel: &AtomicBool, delay: Duration) -> bool {
        if delay.is_zero() {
            return !cancel.load(Ordering::Acquire);
        }
        let deadline = Instant::now() + delay;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while !cancel.load(Ordering::Acquire) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (next, _) = self
                .wake
                .wait_timeout(state, remaining)
                .unwrap_or_else(|e| e.into_inner());
            state = next;
        }
        !cancel.load(Ordering::Acquire)
    }

    /// Waits while checksum reading is blocked by a foreground pause, the user
    /// pause toggle, or (for remote files) an active remote backfill reader.
    ///
    /// Calls `on_wait` outside the lock before sleeping so buffered checksums
    /// flush on schedule without invoking `wake` under the mutex. When
    /// `on_wait` returns `WaitFlush::Sleep(None)`, sleeps with zero periodic
    /// wakeups until state changes or `cancel` is raised. Returns
    /// `(go_on, waited)` where `waited` is `true` if the caller blocked at
    /// least once.
    pub(super) fn wait_checksums(
        &self,
        cancel: &AtomicBool,
        remote: bool,
        mut on_wait: impl FnMut() -> WaitFlush,
    ) -> (bool, bool) {
        let mut waited = false;
        loop {
            {
                let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if cancel.load(Ordering::Acquire) {
                    return (false, waited);
                }
                let blocked = state.foreground_paused
                    || state.checksums_user_paused
                    || (remote && state.remote_backfill_active > 0);
                if !blocked {
                    return (true, waited);
                }
            }
            waited = true;
            let sleep = match on_wait() {
                WaitFlush::Stop => return (false, waited),
                WaitFlush::Sleep(d) => d,
            };
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if cancel.load(Ordering::Acquire) {
                return (false, waited);
            }
            let blocked = state.foreground_paused
                || state.checksums_user_paused
                || (remote && state.remote_backfill_active > 0);
            if !blocked {
                return (true, waited);
            }
            if let Some(remaining) = sleep {
                let _ = self
                    .wake
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(|e| e.into_inner());
            } else {
                drop(self.wake.wait(state).unwrap_or_else(|e| e.into_inner()));
            }
        }
    }
}

pub struct Reader<T> {
    rx: Receiver<Vec<(PhotoId, T)>>,
    cancel: Arc<AtomicBool>,
    control: Option<Arc<BackfillControl>>,
}
impl<T: Send + 'static> Reader<T> {
    /// Reads `photos` with `read` on a thread of its own.
    pub fn start(
        photos: Vec<(PhotoId, PathBuf)>,
        wake: Wake,
        read: impl Fn(&Path) -> T + Send + 'static,
    ) -> Self {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        crate::raw::spawn_background(move || {
            for batch in photos.chunks(BATCH) {
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                let mut read_batch = Vec::with_capacity(batch.len());
                for (id, path) in batch {
                    if cancelled.load(Ordering::Acquire) {
                        return;
                    }
                    read_batch.push((*id, read(path)));
                }
                if tx.send(read_batch).is_err() {
                    return;
                }
                wake();
            }
        });
        Self {
            rx,
            cancel,
            control: None,
        }
    }
    /// Reads `photos` in the background under `control`: pauses immediately
    /// when foreground work runs, skips unmounted remote shares, processes
    /// local files first without yielding, and serializes/yields between
    /// remote files while holding `remote_backfill_active` so checksums do not
    /// compete over SMB.
    pub(super) fn start_paced(
        photos: Vec<(PhotoId, PathBuf)>,
        wake: Wake,
        control: Arc<BackfillControl>,
        read: impl Fn(&Path) -> T + Send + 'static,
    ) -> Self {
        Self::start_paced_with(
            photos,
            wake,
            control,
            REMOTE_FILE_YIELD,
            || {
                let mut cache = LocalityCache::load();
                move |dir: &Path| cache.classify(dir)
            },
            read,
        )
    }
    pub(super) fn start_paced_with<F, C>(
        photos: Vec<(PhotoId, PathBuf)>,
        wake: Wake,
        control: Arc<BackfillControl>,
        remote_yield: Duration,
        make_locality: F,
        read: impl Fn(&Path) -> T + Send + 'static,
    ) -> Self
    where
        F: FnOnce() -> C + Send + 'static,
        C: FnMut(&Path) -> DirLocality,
    {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        let thread_control = control.clone();
        // Acquire synchronously before spawning so a checksum reader started
        // right afterward observes the active backfill before either thread
        // touches a remote mount.
        let remote_guard = control.acquire_remote_backfill();
        crate::raw::spawn_background(move || {
            let mut remote_guard = Some(remote_guard);
            if !thread_control.wait_foreground(&cancelled) {
                return;
            }
            let mut classify = make_locality();
            let mut local = Vec::new();
            let mut remote = Vec::new();
            for (id, path) in photos {
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                let dir = path.parent().unwrap_or(path.as_path());
                match classify(dir) {
                    DirLocality::Local => local.push((id, path)),
                    DirLocality::MountedRemote => remote.push((id, path)),
                    DirLocality::Unmounted => {}
                }
            }
            if remote.is_empty() {
                // No remote files to read: release checksums' remote wait right away.
                remote_guard.take();
            }
            let flush = |batch: &mut Vec<(PhotoId, T)>| -> bool {
                if batch.is_empty() {
                    return true;
                }
                let out = std::mem::take(batch);
                if tx.send(out).is_err() {
                    return false;
                }
                wake();
                true
            };
            let mut batch = Vec::with_capacity(BATCH);
            for (id, path) in local {
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                if thread_control.is_foreground_paused() && !flush(&mut batch) {
                    return;
                }
                if !thread_control.wait_foreground(&cancelled) {
                    return;
                }
                batch.push((id, read(&path)));
                if batch.len() >= BATCH && !flush(&mut batch) {
                    return;
                }
            }
            if !flush(&mut batch) {
                return;
            }
            let remote_len = remote.len();
            for (idx, (id, path)) in remote.into_iter().enumerate() {
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                if thread_control.is_foreground_paused() && !flush(&mut batch) {
                    return;
                }
                let Some(slot) = thread_control.acquire_remote_slot(&cancelled) else {
                    return;
                };
                let value = read(&path);
                drop(slot);
                batch.push((id, value));
                if batch.len() >= BATCH && !flush(&mut batch) {
                    return;
                }
                if idx + 1 < remote_len {
                    if thread_control.is_foreground_paused() && !flush(&mut batch) {
                        return;
                    }
                    if !thread_control.yield_remote(&cancelled, remote_yield) {
                        return;
                    }
                }
            }
            if !flush(&mut batch) {
                return;
            }
            drop(tx);
            drop(remote_guard);
            if !cancelled.load(Ordering::Acquire) {
                wake();
            }
        });
        Self {
            rx,
            cancel,
            control: Some(control),
        }
    }
    /// [`Self::start`], reading each batch's photos on up to `workers` threads,
    /// for a `read` that is mostly work of its own rather than the disk's. The
    /// photos still arrive in order; one whose read panicked never does. A
    /// dropped reader starts no more reads, and `read` is lent its cancel.
    pub(crate) fn start_parallel(
        photos: Vec<(PhotoId, PathBuf)>,
        wake: Wake,
        workers: usize,
        read: impl Fn(PhotoId, &Path, rawmakase_cancel::Cancel<'_>) -> T + Send + Sync + 'static,
    ) -> Self {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        crate::raw::spawn_background(move || {
            for batch in photos.chunks(BATCH) {
                if cancelled.load(Ordering::Relaxed) {
                    return;
                }
                let slots: Vec<std::sync::Mutex<Option<T>>> =
                    batch.iter().map(|_| std::sync::Mutex::new(None)).collect();
                let next = std::sync::atomic::AtomicUsize::new(0);
                std::thread::scope(|scope| {
                    for _ in 0..workers.clamp(1, batch.len()) {
                        scope.spawn(|| {
                            loop {
                                if cancelled.load(Ordering::Relaxed) {
                                    break;
                                }
                                let i = next.fetch_add(1, Ordering::Relaxed);
                                let Some((id, path)) = batch.get(i) else {
                                    break;
                                };
                                // A read that panics loses its own photo, not
                                // its batch's.
                                let value =
                                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                        read(*id, path, rawmakase_cancel::Cancel::new(&cancelled))
                                    }));
                                *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = value.ok();
                            }
                        });
                    }
                });
                let read = batch
                    .iter()
                    .zip(slots)
                    .filter_map(|((id, _), slot)| {
                        Some((*id, slot.into_inner().unwrap_or_else(|e| e.into_inner())?))
                    })
                    .collect();
                if tx.send(read).is_err() {
                    return;
                }
                wake();
            }
        });
        Self {
            rx,
            cancel,
            control: None,
        }
    }
    /// The batches read since the last call, and whether reading is done.
    pub fn poll(&self) -> (Vec<(PhotoId, T)>, bool) {
        let mut out = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(batch) => out.extend(batch),
                Err(TryRecvError::Empty) => return (out, false),
                Err(TryRecvError::Disconnected) => return (out, true),
            }
        }
    }
}
impl<T> Drop for Reader<T> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(control) = &self.control {
            control.wake_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file whose read panics is the only one missing: the others of its
    /// batch, and the batches after it, still arrive.
    #[test]
    fn a_read_that_panics_loses_only_its_own_photo() {
        let photos: Vec<_> = (0..70)
            .map(|n| (PhotoId(n), PathBuf::from(format!("{n}.nef"))))
            .collect();
        let reader = Reader::start_parallel(photos, Arc::new(|| {}), 4, |_, path, _| {
            assert_ne!(path, Path::new("5.nef"), "unreadable");
            path.to_path_buf()
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut got = Vec::new();
        loop {
            let (batch, done) = reader.poll();
            got.extend(batch.into_iter().map(|(id, _)| id.0));
            if done {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "reading did not end");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let expected: Vec<i64> = (0..70).filter(|n| *n != 5).collect();
        assert_eq!(got, expected);
    }

    /// Dropping the reader stops it at the next photo, not the next batch, and
    /// a read under way is told.
    #[test]
    fn a_dropped_reader_stops_within_its_batch() {
        use std::sync::{Mutex, mpsc};
        let photos: Vec<_> = (0..BATCH as i64)
            .map(|n| (PhotoId(n), PathBuf::from(format!("{n}.nef"))))
            .collect();
        let (started_tx, started) = mpsc::channel();
        let (go, go_rx) = mpsc::channel::<()>();
        let (calls_tx, calls) = mpsc::channel();
        let (started_tx, go_rx, calls_tx) = (
            Mutex::new(started_tx),
            Mutex::new(go_rx),
            Mutex::new(calls_tx),
        );
        let reader = Reader::start_parallel(photos, Arc::new(|| {}), 1, move |_, path, cancel| {
            let _ = started_tx.lock().unwrap().send(());
            let _ = go_rx.lock().unwrap().recv();
            let _ = calls_tx.lock().unwrap().send(cancel.is_cancelled());
            path.to_path_buf()
        });
        started.recv().unwrap();
        drop(reader);
        drop(go);
        // The read closure, and with it the sender, goes when the thread ends.
        let told: Vec<bool> = calls.iter().collect();
        assert_eq!(told, [true]);
    }

    #[test]
    fn paced_reader_pauses_within_a_batch_flushes_partial_work_and_resumes() {
        use std::sync::mpsc;

        let control = Arc::new(BackfillControl::new(false, false));
        let photos: Vec<_> = (0..5)
            .map(|n| (PhotoId(n), PathBuf::from(format!("/local/{n}.dng"))))
            .collect();
        let (first_done_tx, first_done_rx) = mpsc::channel();
        let control_for_read = control.clone();
        let first_done_tx = Mutex::new(Some(first_done_tx));
        let reader = Reader::start_paced_with(
            photos,
            Arc::new(|| {}),
            control.clone(),
            Duration::ZERO,
            || |_| DirLocality::Local,
            move |path| {
                if let Some(tx) = first_done_tx.lock().unwrap().take() {
                    // Pause foreground immediately after reading the first photo
                    // so the reader must flush photo 0 and pause before photo 1.
                    control_for_read.set_foreground_paused(true);
                    let _ = tx.send(());
                }
                path.to_path_buf()
            },
        );

        first_done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("first photo did not read");
        // Wait for the partial batch containing photo 0 to flush while paused.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got = Vec::new();
        while got.is_empty() {
            assert!(Instant::now() < deadline, "partial batch never flushed");
            let (batch, done) = reader.poll();
            assert!(!done);
            got.extend(batch.into_iter().map(|(id, _)| id.0));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(got, [0]);
        std::thread::sleep(Duration::from_millis(100));
        let (while_paused, done) = reader.poll();
        assert!(while_paused.is_empty() && !done);

        // Unpausing completes the remaining photos immediately.
        control.set_foreground_paused(false);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (batch, done) = reader.poll();
            got.extend(batch.into_iter().map(|(id, _)| id.0));
            if done {
                break;
            }
            assert!(Instant::now() < deadline, "reader did not resume");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(got, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn paced_reader_cancels_promptly_while_paused_and_during_remote_yield() {
        use std::sync::mpsc;

        // 1. Cancel while paused before touching locality or any photo.
        let control = Arc::new(BackfillControl::new(true, false));
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let reader = Reader::start_paced_with(
            vec![(PhotoId(1), PathBuf::from("/nas/a.dng"))],
            Arc::new(|| {}),
            control.clone(),
            Duration::from_secs(30),
            || {
                let _tx = done_tx;
                |_| DirLocality::MountedRemote
            },
            |p| p.to_path_buf(),
        );
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        drop(reader);
        // Thread exits promptly, dropping `done_tx` and releasing remote guard.
        assert!(done_rx.recv_timeout(Duration::from_secs(2)).is_err());
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(
            control.state.lock().unwrap().remote_backfill_active,
            0,
            "cancelled reader must release remote_backfill_active"
        );

        // 2. Cancel mid-yield between remote files wakes immediately (long yield).
        let control = Arc::new(BackfillControl::new(false, false));
        let (first_tx, first_rx) = mpsc::channel();
        let first_tx = Mutex::new(Some(first_tx));
        let (exit_tx, exit_rx) = mpsc::channel::<()>();
        let reader = Reader::start_paced_with(
            vec![
                (PhotoId(1), PathBuf::from("/nas/a.dng")),
                (PhotoId(2), PathBuf::from("/nas/b.dng")),
            ],
            Arc::new(|| {}),
            control.clone(),
            Duration::from_secs(30),
            || |_| DirLocality::MountedRemote,
            move |p| {
                let _hold = &exit_tx;
                if let Some(tx) = first_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                p.to_path_buf()
            },
        );
        first_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("first remote read did not start");
        std::thread::sleep(Duration::from_millis(30));
        let started = Instant::now();
        drop(reader);
        assert!(exit_rx.recv_timeout(Duration::from_secs(2)).is_err());
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(control.state.lock().unwrap().remote_backfill_active, 0);
    }

    #[test]
    fn paced_remote_readers_serialize_yield_and_skip_unmounted() {
        use std::sync::atomic::AtomicUsize;

        let control = Arc::new(BackfillControl::new(false, false));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));

        let spawn_reader = |start_id: i64| {
            let photos = vec![
                (
                    PhotoId(start_id),
                    PathBuf::from(format!("/nas/{start_id}_a.dng")),
                ),
                (
                    PhotoId(start_id + 1),
                    PathBuf::from(format!("/offline/{start_id}_gone.dng")),
                ),
                (
                    PhotoId(start_id + 2),
                    PathBuf::from(format!("/nas/{start_id}_b.dng")),
                ),
            ];
            let in_flight = in_flight.clone();
            let max_concurrent = max_concurrent.clone();
            Reader::start_paced_with(
                photos,
                Arc::new(|| {}),
                control.clone(),
                Duration::from_millis(20),
                || {
                    |dir: &Path| {
                        if dir.starts_with("/offline") {
                            DirLocality::Unmounted
                        } else {
                            DirLocality::MountedRemote
                        }
                    }
                },
                move |p| {
                    let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    max_concurrent.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(15));
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                    p.to_path_buf()
                },
            )
        };

        let started = Instant::now();
        let r1 = spawn_reader(10);
        let r2 = spawn_reader(20);
        let mut got1 = Vec::new();
        let mut got2 = Vec::new();
        let mut done1 = false;
        let mut done2 = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done1 || !done2 {
            assert!(Instant::now() < deadline, "remote readers did not finish");
            if !done1 {
                let (b, d) = r1.poll();
                got1.extend(b.into_iter().map(|(id, _)| id.0));
                done1 = d;
            }
            if !done2 {
                let (b, d) = r2.poll();
                got2.extend(b.into_iter().map(|(id, _)| id.0));
                done2 = d;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(got1, [10, 12], "unmounted path must be skipped");
        assert_eq!(got2, [20, 22], "unmounted path must be skipped");
        assert_eq!(
            max_concurrent.load(Ordering::SeqCst),
            1,
            "concurrent remote backfill readers must serialize their SMB reads"
        );
        // Four serialized 15 ms remote reads take at least 60 ms.
        assert!(started.elapsed() >= Duration::from_millis(55));
        assert_eq!(control.state.lock().unwrap().remote_backfill_active, 0);
    }
}
