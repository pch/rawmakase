//! Which originals are online. Listing every folder can take seconds on a
//! network share, so the Library opens without waiting and treats photos as
//! online until it is known.
use crate::app::shell::host::Wake;
use crate::catalog::Photo;
use rawmakase_cancel::Cancel;
use std::{
    cell::Cell,
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, TryRecvError, channel},
    },
    time::{Duration, Instant},
};

/// Show folder-check progress in the status bar only once a scan has run this
/// long, so fast local catalogs never flash it.
const SHOW_PROGRESS_AFTER: Duration = Duration::from_millis(500);
/// Minimum interval between intermediate UI wakes while a scan streams progress.
const WAKE_INTERVAL: Duration = Duration::from_millis(100);

enum Update {
    Progress { done: usize, total: usize },
    Done(HashSet<PathBuf>),
}

struct ActiveScan {
    rx: Receiver<Update>,
    cancel: Arc<AtomicBool>,
    gate: Arc<super::thumbnails::ScanGate>,
    started: Instant,
    done: usize,
    total: usize,
}

#[derive(Default)]
pub struct Availability {
    /// The check still running, if any.
    checking: Option<ActiveScan>,
    /// Whether non-priority remote folder scans are currently paused so
    /// foreground photo loads and visible thumbnails do not contend over SMB.
    paused: bool,
    available: HashSet<PathBuf>,
    /// True when the latest finished scan disconnected (spawn failure or panic)
    /// and fell back to treating every photo as online for browsing.
    last_check_failed: bool,
    /// How many photos are online, kept from `count` until the answer or the
    /// photos change: the sidebar shows it every frame.
    counted: Cell<Option<usize>>,
}

impl Drop for Availability {
    fn drop(&mut self) {
        self.cancel_active();
    }
}

impl Availability {
    fn cancel_active(&mut self) {
        if let Some(scan) = self.checking.take() {
            scan.cancel.store(true, Ordering::Relaxed);
            scan.gate.cancel();
        }
    }

    /// Pauses or resumes background non-priority directory scans on remote
    /// mounts. Priority folders (currently visible in the Grid) and local
    /// volumes are never blocked.
    pub(crate) fn set_paused(&mut self, paused: bool) {
        if self.paused != paused {
            self.paused = paused;
            if let Some(scan) = &self.checking {
                scan.gate.set_paused(paused);
            }
        }
    }

    /// Finds out which of `photos` are online, in the background. Until the
    /// answer is in, every photo counts as online.
    pub fn start(&mut self, photos: &[Photo], wake: &Wake) {
        self.start_prioritized(photos, &[], wake);
    }

    /// Like [`Self::start`], scanning `priority` directories first so the
    /// folders currently visible in the Grid settle ahead of the rest.
    pub(crate) fn start_prioritized(
        &mut self,
        photos: &[Photo],
        priority: &[PathBuf],
        wake: &Wake,
    ) {
        self.cancel_active();
        let (tx, rx) = channel();
        let photo_count = photos.len();
        let directories = super::thumbnails::group_directories(photos, priority);
        let total = directories.entries.len();
        let cancel = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(super::thumbnails::ScanGate::new(self.paused));
        let started = Instant::now();
        self.last_check_failed = false;
        if total == 0 {
            let _ = tx.send(Update::Done(HashSet::new()));
            wake();
        } else {
            let cancel_worker = cancel.clone();
            let gate_worker = gate.clone();
            let wake_worker = wake.clone();
            // On spawn failure `tx` drops immediately so `poll` falls back to
            // claiming all photos online without panicking the UI thread.
            if std::thread::Builder::new()
                .name("availability-scan".into())
                .spawn(move || {
                    let token = Cancel::new(&cancel_worker);
                    let mut available = HashSet::with_capacity(photo_count);
                    let mut last_wake = Instant::now();
                    super::thumbnails::scan_available_paths(
                        directories,
                        token,
                        Some(&gate_worker),
                        |found, done, total| {
                            available.extend(found);
                            if tx.send(Update::Progress { done, total }).is_err() {
                                cancel_worker.store(true, Ordering::Relaxed);
                                gate_worker.cancel();
                                return;
                            }
                            if last_wake.elapsed() >= WAKE_INTERVAL {
                                last_wake = Instant::now();
                                wake_worker();
                            }
                        },
                    );
                    if !token.is_cancelled() && tx.send(Update::Done(available)).is_ok() {
                        wake_worker();
                    }
                })
                .is_err()
            {
                wake();
            }
        }
        self.checking = Some(ActiveScan {
            rx,
            cancel,
            gate,
            started,
            done: 0,
            total,
        });
        self.forget_count();
    }

    /// Takes updates from the running check (or waits for it to finish).
    /// Returns whether the final answer arrived, so the caller can filter again.
    pub fn poll(&mut self, wait: bool, photos: &[Photo]) -> bool {
        let Some(scan) = &mut self.checking else {
            return false;
        };
        if wait {
            scan.gate.set_paused(false);
        }
        let finished = loop {
            let next = if wait {
                scan.rx.recv().map_err(|_| TryRecvError::Disconnected)
            } else {
                scan.rx.try_recv()
            };
            match next {
                Ok(Update::Progress { done, total }) => {
                    scan.done = done;
                    scan.total = total;
                }
                Ok(Update::Done(available)) => break Some(available),
                Err(TryRecvError::Empty) => return false,
                // The check panicked or failed to start: claim nothing is offline.
                Err(TryRecvError::Disconnected) => break None,
            }
        };
        self.last_check_failed = finished.is_none();
        self.available =
            finished.unwrap_or_else(|| photos.iter().map(|p| p.path.clone()).collect());
        self.checking = None;
        self.forget_count();
        true
    }

    /// Whether the most recently completed scan failed (spawn failure or panic)
    /// and installed the optimistic all-online fallback instead of verified
    /// filesystem results.
    pub(crate) fn last_check_failed(&self) -> bool {
        self.last_check_failed
    }

    pub fn checking(&self) -> bool {
        self.checking.is_some()
    }

    /// `(folders_done, folders_total)` while an availability scan has been
    /// running longer than [`SHOW_PROGRESS_AFTER`], for status-bar progress.
    pub fn checking_progress(&self) -> Option<(usize, usize)> {
        let scan = self.checking.as_ref()?;
        (scan.total > 0 && scan.started.elapsed() >= SHOW_PROGRESS_AFTER)
            .then_some((scan.done, scan.total))
    }

    pub fn is_available(&self, path: &Path) -> bool {
        self.checking.is_some() || self.available.contains(path)
    }

    /// How many of `photos` are online. Kept until `forget_count`, which the
    /// Library calls whenever its photos change.
    pub fn count(&self, photos: &[Photo]) -> usize {
        if let Some(n) = self.counted.get() {
            return n;
        }
        let n = photos.iter().filter(|p| self.is_available(&p.path)).count();
        self.counted.set(Some(n));
        n
    }

    pub fn forget_count(&self) {
        self.counted.set(None);
    }

    /// Installs an availability set already computed off the UI thread.
    pub fn set_available(&mut self, available: HashSet<PathBuf>) {
        self.cancel_active();
        self.last_check_failed = false;
        self.available = available;
        self.forget_count();
    }

    /// Queues `available` as an already-completed background check so the next
    /// non-blocking [`Self::poll`] receives it deterministically.
    #[cfg(any(test, feature = "test-support"))]
    pub fn queue_result_for_tests(&mut self, available: HashSet<PathBuf>) {
        self.cancel_active();
        self.last_check_failed = false;
        let (tx, rx) = channel();
        let _ = tx.send(Update::Progress { done: 1, total: 1 });
        let _ = tx.send(Update::Done(available));
        self.checking = Some(ActiveScan {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            gate: Arc::new(super::thumbnails::ScanGate::new(false)),
            started: Instant::now(),
            done: 0,
            total: 1,
        });
        self.forget_count();
    }

    /// Queues a disconnected background check so the next [`Self::poll`] takes
    /// the optimistic fallback path deterministically.
    #[cfg(any(test, feature = "test-support"))]
    pub fn queue_disconnected_for_tests(&mut self) {
        self.cancel_active();
        self.last_check_failed = false;
        let (tx, rx) = channel();
        drop(tx);
        self.checking = Some(ActiveScan {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            gate: Arc::new(super::thumbnails::ScanGate::new(false)),
            started: Instant::now(),
            done: 0,
            total: 1,
        });
        self.forget_count();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{FolderId, PhotoId};

    fn photo(id: i64, path: PathBuf) -> Photo {
        Photo {
            id: PhotoId(id),
            folder: FolderId(1),
            filename: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path,
            format: "ARW".into(),
            rating: 0,
            flag: 0,
            label: String::new(),
            captured: String::new(),
            keywords: Vec::new(),
            keyword_ids: Vec::new(),
            master: None,
            copy_name: String::new(),
            stack: None,
            has_lightroom_edits: false,
        }
    }

    #[test]
    fn replacing_a_scan_cancels_the_previous_token() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.ARW");
        std::fs::write(&path, b"x").unwrap();
        let photos = vec![photo(1, path)];
        let wake = crate::app::shell::host::noop_wake();
        let mut availability = Availability::default();
        availability.start(&photos, &wake);
        let first_cancel = availability.checking.as_ref().unwrap().cancel.clone();
        assert!(!first_cancel.load(Ordering::Relaxed));
        availability.start(&photos, &wake);
        assert!(
            first_cancel.load(Ordering::Relaxed),
            "starting a new scan must cancel the prior scan"
        );
        assert!(availability.poll(true, &photos));
        assert!(availability.is_available(&photos[0].path));
    }

    #[test]
    fn dropping_availability_cancels_active_scan() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.ARW");
        std::fs::write(&path, b"x").unwrap();
        let photos = vec![photo(1, path)];
        let wake = crate::app::shell::host::noop_wake();
        let mut availability = Availability::default();
        availability.start(&photos, &wake);
        let cancel = availability.checking.as_ref().unwrap().cancel.clone();
        drop(availability);
        assert!(cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn disconnected_scan_falls_back_to_all_online() {
        let photos = vec![photo(1, PathBuf::from("/nonexistent/a.ARW"))];
        let (tx, rx) = channel::<Update>();
        drop(tx);
        let mut availability = Availability::default();
        availability.checking = Some(ActiveScan {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            gate: Arc::new(super::super::thumbnails::ScanGate::new(false)),
            started: Instant::now(),
            done: 0,
            total: 1,
        });
        assert!(availability.poll(false, &photos));
        assert!(!availability.checking());
        assert!(availability.last_check_failed());
        assert!(availability.is_available(&photos[0].path));
    }

    #[test]
    fn checking_progress_waits_for_slow_threshold() {
        let (tx, rx) = channel::<Update>();
        let _ = tx.send(Update::Progress { done: 3, total: 10 });
        let mut availability = Availability::default();
        availability.checking = Some(ActiveScan {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            gate: Arc::new(super::super::thumbnails::ScanGate::new(false)),
            started: Instant::now(),
            done: 0,
            total: 10,
        });
        assert!(!availability.poll(false, &[]));
        assert_eq!(availability.checking_progress(), None);
        availability.checking.as_mut().unwrap().started =
            Instant::now() - SHOW_PROGRESS_AFTER - Duration::from_millis(10);
        assert_eq!(availability.checking_progress(), Some((3, 10)));
        drop(tx);
    }
}
