//! Which originals are online. Listing every folder can take seconds on a
//! network share, so the Library opens without waiting and treats unchecked
//! folders as online until verified.
//!
//! Local folders are checked eagerly on launch; on mounted network volumes,
//! automatic scans check only visible/priority folders and lazily verify other
//! folders when visited. Explicit "Find Missing Photos" and folder relinks run
//! a full check across every catalog folder.
use super::thumbnails::ScanMode;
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

/// Result of a completed availability worker run.
struct ScanOutcome {
    found: HashSet<PathBuf>,
    checked_dirs: HashSet<PathBuf>,
    skipped_remote_dirs: usize,
}

enum Update {
    Progress { done: usize, total: usize },
    Done(ScanOutcome),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScanKind {
    /// Replaces prior availability on completion (startup, reload, relink,
    /// volume attach/detach, `found()`, or explicit Find Missing Photos).
    Replace {
        mode: ScanMode,
        /// Whether photos optimistically read as online while this scan runs
        /// (true for catalog refresh / `found()`, false for an explicit Find
        /// Missing Photos so already-known offline badges do not flicker).
        optimistic_while_running: bool,
    },
    /// Scans a subset of newly visible (or restored) directories and merges
    /// their results without resetting previously verified folders.
    Incremental {
        /// True when triggered by `LibraryCore::found` after an offline photo
        /// returned on disk, so background metadata/checksum/people readers
        /// retry the restored directory on completion.
        restored: bool,
    },
}

/// Kind of scan that most recently completed in [`Availability::poll`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FinishedKind {
    Replace(ScanMode),
    Incremental { restored: bool },
}

struct ActiveScan {
    rx: Receiver<Update>,
    cancel: Arc<AtomicBool>,
    gate: Arc<super::thumbnails::ScanGate>,
    kind: ScanKind,
    /// Directories targeted by an [`ScanKind::Incremental`] scan.
    targets: HashSet<PathBuf>,
    started: Instant,
    done: usize,
    total: usize,
}

impl ActiveScan {
    fn optimistic_while_running(&self) -> bool {
        matches!(
            self.kind,
            ScanKind::Replace {
                optimistic_while_running: true,
                ..
            }
        )
    }
}

/// Which catalog directories have verified membership in `available`.
enum Checked {
    /// Every catalog directory was verified (full scan, local-only scan, or
    /// [`Availability::set_available`]). Any path absent from `available` is
    /// offline.
    All,
    /// Only these parent directories have verified membership in `available`.
    /// Paths in any other directory (such as unvisited folders on a mounted
    /// network share, or before the first scan completes) are assumed online.
    Dirs(HashSet<PathBuf>),
}

impl Default for Checked {
    fn default() -> Self {
        Self::Dirs(HashSet::new())
    }
}

#[derive(Default)]
pub struct Availability {
    /// The check still running, if any.
    checking: Option<ActiveScan>,
    /// Whether remote folder scans are currently paused so foreground photo
    /// loads and visible thumbnails do not contend over SMB.
    paused: bool,
    available: HashSet<PathBuf>,
    checked: Checked,
    /// True when the latest finished scan disconnected (spawn failure or panic)
    /// and fell back to treating affected photos as online for browsing.
    last_check_failed: bool,
    /// Kind of the scan that most recently completed in [`Self::poll`], cleared
    /// by [`Self::take_finished_kind`].
    last_finished: Option<FinishedKind>,
    /// Added while the check runs, which doesn't know of them: online again
    /// whatever it answers.
    arrived: Vec<PathBuf>,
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
        // What arrived is in `available`, where a check begun now finds it.
        self.arrived.clear();
        if let Some(scan) = self.checking.take() {
            scan.cancel.store(true, Ordering::Relaxed);
            scan.gate.cancel();
        }
    }

    /// Pauses or resumes background directory scans on remote mounts. Local
    /// volumes are never blocked.
    pub(crate) fn set_paused(&mut self, paused: bool) {
        if self.paused != paused {
            self.paused = paused;
            if let Some(scan) = &self.checking {
                scan.gate.set_paused(paused);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn is_paused(&self) -> bool {
        self.paused
    }

    /// Finds out which of `photos` are online, in the background, like
    /// [`Self::start_prioritized`] with no priority directories.
    #[cfg(test)]
    fn start(&mut self, photos: &[Photo], wake: &Wake) {
        self.start_prioritized(photos, &[], wake);
    }

    /// Finds out which of `photos` are online, in the background, scanning
    /// `priority` directories first (local or remote) while deferring unvisited
    /// remote directories until visited or checked by [`Self::start_full`].
    pub(crate) fn start_prioritized(
        &mut self,
        photos: &[Photo],
        priority: &[PathBuf],
        wake: &Wake,
    ) {
        self.spawn_scan(
            photos,
            priority,
            ScanKind::Replace {
                mode: ScanMode::Lazy,
                optimistic_while_running: true,
            },
            HashSet::new(),
            wake,
        );
    }

    /// Scans every directory in `photos` (local and remote), prioritizing
    /// `priority` folders first. Used by Find Missing Photos and folder relink.
    pub(crate) fn start_full(
        &mut self,
        photos: &[Photo],
        priority: &[PathBuf],
        optimistic_while_running: bool,
        wake: &Wake,
    ) {
        self.spawn_scan(
            photos,
            priority,
            ScanKind::Replace {
                mode: ScanMode::Full,
                optimistic_while_running,
            },
            HashSet::new(),
            wake,
        );
    }

    /// Incrementally scans only the catalog photos inside `dirs`, merging the
    /// verified directories into the existing availability state without
    /// resetting previously verified folders. If another incremental scan is
    /// already in flight, its unfinished target directories and `restored` flag
    /// are carried into the replacement scan so they are not dropped.
    pub(crate) fn start_incremental(
        &mut self,
        photos: &[Photo],
        dirs: &[PathBuf],
        restored: bool,
        wake: &Wake,
    ) {
        let mut targets: HashSet<PathBuf> = dirs.iter().cloned().collect();
        let mut priority: Vec<PathBuf> = dirs.to_vec();
        let mut restored = restored;
        if let Some(active) = &self.checking
            && let ScanKind::Incremental {
                restored: prev_restored,
            } = active.kind
        {
            restored |= prev_restored;
            for dir in &active.targets {
                if targets.insert(dir.clone()) {
                    priority.push(dir.clone());
                }
            }
        }
        if targets.is_empty() {
            return;
        }
        let subset: Vec<Photo> = photos
            .iter()
            .filter(|p| p.path.parent().is_some_and(|dir| targets.contains(dir)))
            .cloned()
            .collect();
        if subset.is_empty() {
            return;
        }
        self.spawn_scan(
            &subset,
            &priority,
            ScanKind::Incremental { restored },
            targets,
            wake,
        );
    }

    fn spawn_scan(
        &mut self,
        photos: &[Photo],
        priority: &[PathBuf],
        kind: ScanKind,
        targets: HashSet<PathBuf>,
        wake: &Wake,
    ) {
        self.cancel_active();
        let (tx, rx) = channel();
        let photo_count = photos.len();
        let directories = super::thumbnails::group_directories(photos, priority);
        let total = directories.entries.len();
        let mode = match kind {
            ScanKind::Replace { mode, .. } => mode,
            ScanKind::Incremental { .. } => ScanMode::Full,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(super::thumbnails::ScanGate::new(self.paused));
        let started = Instant::now();
        self.last_check_failed = false;
        if total == 0 {
            let _ = tx.send(Update::Done(ScanOutcome {
                found: HashSet::new(),
                checked_dirs: HashSet::new(),
                skipped_remote_dirs: 0,
            }));
            wake();
        } else {
            let cancel_worker = cancel.clone();
            let gate_worker = gate.clone();
            let wake_worker = wake.clone();
            // On spawn failure `tx` drops immediately so `poll` falls back to
            // claiming affected photos online without panicking the UI thread.
            if std::thread::Builder::new()
                .name("availability-scan".into())
                .spawn(move || {
                    let token = Cancel::new(&cancel_worker);
                    let mut found = HashSet::with_capacity(photo_count);
                    let mut checked_dirs = HashSet::with_capacity(total);
                    let mut last_wake = Instant::now();
                    let skipped_remote_dirs = super::thumbnails::scan_available_paths(
                        directories,
                        mode,
                        token,
                        Some(&gate_worker),
                        |scanned, done, total| {
                            checked_dirs.insert(scanned.directory);
                            found.extend(scanned.found);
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
                    if !token.is_cancelled()
                        && tx
                            .send(Update::Done(ScanOutcome {
                                found,
                                checked_dirs,
                                skipped_remote_dirs,
                            }))
                            .is_ok()
                    {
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
            kind,
            targets,
            started,
            done: 0,
            total,
        });
        self.forget_count();
    }

    /// Takes updates from the running check (or waits for it to finish).
    /// Returns whether the final answer arrived, so the caller can filter again.
    pub(crate) fn poll(&mut self, wait: bool, photos: &[Photo]) -> bool {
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
                Ok(Update::Done(outcome)) => break Some(outcome),
                Err(TryRecvError::Empty) => return false,
                // The check panicked or failed to start: fall back to online.
                Err(TryRecvError::Disconnected) => break None,
            }
        };
        let completed = self.checking.take().expect("checked above");
        self.last_check_failed = finished.is_none();
        self.last_finished = Some(match completed.kind {
            ScanKind::Replace { mode, .. } => FinishedKind::Replace(mode),
            ScanKind::Incremental { restored } => FinishedKind::Incremental { restored },
        });
        match (completed.kind, finished) {
            (ScanKind::Replace { .. }, Some(outcome)) => {
                self.available = outcome.found;
                self.checked = if outcome.skipped_remote_dirs == 0 {
                    Checked::All
                } else {
                    Checked::Dirs(outcome.checked_dirs)
                };
            }
            (
                ScanKind::Replace {
                    optimistic_while_running: true,
                    ..
                },
                None,
            ) => {
                self.available = photos.iter().map(|p| p.path.clone()).collect();
                self.checked = Checked::All;
            }
            (
                ScanKind::Replace {
                    optimistic_while_running: false,
                    ..
                },
                None,
            ) => {
                // Keep previously verified availability when an explicit
                // non-optimistic full recheck fails so Offline Photographs does
                // not lose confirmed offline entries.
            }
            (ScanKind::Incremental { .. }, Some(outcome)) => {
                self.available.retain(|p| {
                    p.parent()
                        .is_none_or(|dir| !outcome.checked_dirs.contains(dir))
                });
                self.available.extend(outcome.found);
                if let Checked::Dirs(dirs) = &mut self.checked {
                    dirs.extend(outcome.checked_dirs);
                }
            }
            (ScanKind::Incremental { .. }, None) => {
                // Mark failed incremental targets optimistically online and
                // recorded as visited so the demand pass does not spin retrying
                // a broken thread spawn every frame.
                for photo in photos {
                    if photo
                        .path
                        .parent()
                        .is_some_and(|dir| completed.targets.contains(dir))
                    {
                        self.available.insert(photo.path.clone());
                    }
                }
                if let Checked::Dirs(dirs) = &mut self.checked {
                    dirs.extend(completed.targets);
                }
            }
        }
        self.available.extend(self.arrived.drain(..));
        self.forget_count();
        true
    }

    /// Returns and clears the kind of scan that most recently completed in
    /// [`Self::poll`].
    pub(crate) fn take_finished_kind(&mut self) -> Option<FinishedKind> {
        self.last_finished.take()
    }

    /// Whether the most recently completed scan failed (spawn failure or panic)
    /// and installed the optimistic online fallback instead of verified
    /// filesystem results.
    pub(crate) fn last_check_failed(&self) -> bool {
        self.last_check_failed
    }

    pub fn checking(&self) -> bool {
        self.checking.is_some()
    }

    /// Whether an explicit full-catalog availability scan (such as Find Missing
    /// Photos or a relink verification) is currently running.
    pub fn is_full_check_running(&self) -> bool {
        matches!(
            self.checking.as_ref().map(|s| s.kind),
            Some(ScanKind::Replace {
                mode: ScanMode::Full,
                ..
            })
        )
    }

    pub(crate) fn is_replace_running(&self) -> bool {
        matches!(
            self.checking.as_ref().map(|s| s.kind),
            Some(ScanKind::Replace { .. })
        )
    }

    pub(crate) fn is_all_checked(&self) -> bool {
        matches!(self.checked, Checked::All)
    }

    /// Directories from `dirs` whose availability has not yet been verified.
    pub(crate) fn unchecked_dirs(&self, dirs: &[PathBuf]) -> Vec<PathBuf> {
        let Checked::Dirs(checked) = &self.checked else {
            return Vec::new();
        };
        dirs.iter()
            .filter(|dir| !checked.contains(*dir))
            .cloned()
            .collect()
    }

    /// Marks `path` as available immediately in memory (e.g. when opening an
    /// offline photo discovers its original back on disk), without discarding
    /// verified availability for other directories.
    pub(crate) fn mark_available(&mut self, path: &Path) {
        if self.available.insert(path.to_path_buf()) {
            self.forget_count();
        }
    }

    /// `(folders_done, folders_total)` while an availability scan has been
    /// running longer than [`SHOW_PROGRESS_AFTER`], for status-bar progress.
    pub fn checking_progress(&self) -> Option<(usize, usize)> {
        let scan = self.checking.as_ref()?;
        (scan.total > 0 && scan.started.elapsed() >= SHOW_PROGRESS_AFTER)
            .then_some((scan.done, scan.total))
    }

    pub fn is_available(&self, path: &Path) -> bool {
        if self
            .checking
            .as_ref()
            .is_some_and(ActiveScan::optimistic_while_running)
        {
            return true;
        }
        match &self.checked {
            Checked::All => self.available.contains(path),
            Checked::Dirs(dirs) => match path.parent() {
                Some(parent) if dirs.contains(parent) => self.available.contains(path),
                _ => true,
            },
        }
    }

    /// `paths` were just added, and are online at once, whatever a check under
    /// way answers when it ends.
    pub(crate) fn added(&mut self, paths: Vec<PathBuf>) {
        if self.checking.is_some() {
            self.arrived.extend(paths.iter().cloned());
        }
        self.available.extend(paths);
        self.forget_count();
    }

    /// How many of `photos` are online. Kept until `forget_count`, which the
    /// Library calls whenever its photos change.
    pub(crate) fn count(&self, photos: &[Photo]) -> usize {
        if let Some(n) = self.counted.get() {
            return n;
        }
        let n = photos.iter().filter(|p| self.is_available(&p.path)).count();
        self.counted.set(Some(n));
        n
    }

    pub(crate) fn forget_count(&self) {
        self.counted.set(None);
    }

    /// Installs an availability set already computed off the UI thread.
    pub fn set_available(&mut self, available: HashSet<PathBuf>) {
        self.cancel_active();
        self.last_check_failed = false;
        self.last_finished = None;
        self.available = available;
        self.checked = Checked::All;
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
        let _ = tx.send(Update::Done(ScanOutcome {
            found: available,
            checked_dirs: HashSet::new(),
            skipped_remote_dirs: 0,
        }));
        self.checking = Some(ActiveScan {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            gate: Arc::new(super::thumbnails::ScanGate::new(false)),
            kind: ScanKind::Replace {
                mode: ScanMode::Full,
                optimistic_while_running: true,
            },
            targets: HashSet::new(),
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
            kind: ScanKind::Replace {
                mode: ScanMode::Full,
                optimistic_while_running: true,
            },
            targets: HashSet::new(),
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
            orientation: None,
            has_lightroom_edits: false,
            edited: false,
            sidecars: Vec::new(),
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
            kind: ScanKind::Replace {
                mode: ScanMode::Lazy,
                optimistic_while_running: true,
            },
            targets: HashSet::new(),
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
    fn photos_added_during_a_check_stay_online_when_it_ends() {
        let (before, during) = (PathBuf::from("/card/a.ARW"), PathBuf::from("/card/b.ARW"));
        let mut availability = Availability::default();
        availability.queue_result_for_tests(HashSet::from([before.clone()]));
        availability.added(vec![during.clone()]);
        assert!(availability.poll(true, &[]));
        assert!(availability.is_available(&before) && availability.is_available(&during));
    }

    /// A photo added during a check, then found missing by a check of its folder
    /// begun after, is offline: the first check's list of what arrived goes
    /// with it.
    #[test]
    fn a_photo_added_then_found_missing_is_offline() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("photos");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("a.ARW"), b"x").unwrap();
        let (a, gone) = (folder.join("a.ARW"), folder.join("gone.ARW"));
        let mut photos = vec![photo(1, a.clone())];
        let mut availability = Availability::default();
        availability.set_available(HashSet::from([a.clone()]));
        let wake = crate::app::shell::host::noop_wake();
        availability.start_incremental(&photos, std::slice::from_ref(&folder), false, &wake);
        availability.added(vec![gone.clone()]);
        photos.push(photo(2, gone.clone()));
        availability.start_incremental(&photos, std::slice::from_ref(&folder), true, &wake);
        assert!(availability.poll(true, &photos));
        assert!(availability.is_available(&a));
        assert!(!availability.is_available(&gone), "brought back online");
    }

    /// Photos just added are online at once, while a check of a few folders
    /// runs and after it, wherever it looks.
    #[test]
    fn photos_added_during_a_check_of_a_few_folders_are_online_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let (seen, imported) = (dir.path().join("seen"), dir.path().join("imported"));
        std::fs::create_dir(&seen).unwrap();
        std::fs::write(seen.join("a.ARW"), b"x").unwrap();
        let photos = vec![photo(1, seen.join("a.ARW"))];
        let mut availability = Availability::default();
        availability.set_available(HashSet::from([seen.join("a.ARW")]));
        let wake = crate::app::shell::host::noop_wake();
        availability.start_incremental(&photos, std::slice::from_ref(&seen), false, &wake);
        assert!(availability.checking());
        let new = imported.join("b.ARW");
        availability.added(vec![new.clone()]);
        assert!(
            availability.is_available(&new),
            "offline while the check runs"
        );
        assert!(availability.poll(true, &photos));
        assert!(availability.is_available(&new));
        // Another check of a few folders, begun after, keeps it.
        availability.start_incremental(&photos, &[seen], false, &wake);
        assert!(availability.poll(true, &photos));
        assert!(availability.is_available(&new));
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
            kind: ScanKind::Replace {
                mode: ScanMode::Lazy,
                optimistic_while_running: true,
            },
            targets: HashSet::new(),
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

    #[test]
    fn partial_lazy_result_keeps_unchecked_dirs_online_and_merges_incremental_without_flicker() {
        let dir = tempfile::tempdir().unwrap();
        let dir_a = dir.path().join("a");
        let dir_b = dir.path().join("b");
        std::fs::create_dir(&dir_a).unwrap();
        std::fs::create_dir(&dir_b).unwrap();
        let a_ok = dir_a.join("ok.ARW");
        let a_miss = dir_a.join("missing.ARW");
        let b_ok = dir_b.join("ok.ARW");
        let b_miss = dir_b.join("missing.ARW");
        std::fs::write(&a_ok, b"x").unwrap();
        std::fs::write(&b_ok, b"x").unwrap();
        let photos = vec![
            photo(1, a_ok.clone()),
            photo(2, a_miss.clone()),
            photo(3, b_ok.clone()),
            photo(4, b_miss.clone()),
        ];

        // Simulate a lazy scan that verified `dir_a` and skipped remote `dir_b`.
        let (tx, rx) = channel::<Update>();
        let _ = tx.send(Update::Done(ScanOutcome {
            found: HashSet::from([a_ok.clone()]),
            checked_dirs: HashSet::from([dir_a.clone()]),
            skipped_remote_dirs: 1,
        }));
        let mut availability = Availability::default();
        availability.checking = Some(ActiveScan {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            gate: Arc::new(super::super::thumbnails::ScanGate::new(false)),
            kind: ScanKind::Replace {
                mode: ScanMode::Lazy,
                optimistic_while_running: true,
            },
            targets: HashSet::new(),
            started: Instant::now(),
            done: 0,
            total: 1,
        });
        assert!(availability.poll(false, &photos));
        assert_eq!(
            availability.take_finished_kind(),
            Some(FinishedKind::Replace(ScanMode::Lazy))
        );
        assert!(!availability.is_all_checked());
        assert!(availability.is_available(&a_ok));
        assert!(!availability.is_available(&a_miss));
        // Unchecked remote directory `dir_b` stays optimistically online.
        assert!(availability.is_available(&b_ok));
        assert!(availability.is_available(&b_miss));
        assert_eq!(
            availability.unchecked_dirs(&[dir_a.clone(), dir_b.clone()]),
            vec![dir_b.clone()]
        );

        // Start an incremental scan for `dir_b`: `a_miss` must remain offline
        // while `dir_b` is scanning (no flicker).
        let wake = crate::app::shell::host::noop_wake();
        availability.start_incremental(&photos, std::slice::from_ref(&dir_b), false, &wake);
        assert!(availability.checking());
        assert!(!availability.is_replace_running());
        assert!(!availability.is_available(&a_miss));
        assert!(availability.is_available(&b_miss));

        assert!(availability.poll(true, &photos));
        assert_eq!(
            availability.take_finished_kind(),
            Some(FinishedKind::Incremental { restored: false })
        );
        assert!(availability.is_available(&a_ok));
        assert!(!availability.is_available(&a_miss));
        assert!(availability.is_available(&b_ok));
        assert!(!availability.is_available(&b_miss));
        assert!(
            availability
                .unchecked_dirs(&[dir_a.clone(), dir_b])
                .is_empty()
        );

        // Incremental scan triggered by `found()` sets `restored: true` so
        // background metadata/checksum readers retry the restored folder.
        availability.start_incremental(&photos, &[dir_a], true, &wake);
        assert!(availability.poll(true, &photos));
        assert_eq!(
            availability.take_finished_kind(),
            Some(FinishedKind::Incremental { restored: true })
        );
    }

    #[test]
    fn disconnected_incremental_scan_marks_targets_checked_optimistic_without_retrying() {
        let dir_a = PathBuf::from("/share/a");
        let dir_b = PathBuf::from("/share/b");
        let a_miss = dir_a.join("missing.ARW");
        let b_photo = dir_b.join("photo.ARW");
        let photos = vec![photo(1, a_miss.clone()), photo(2, b_photo.clone())];

        let mut availability = Availability::default();
        availability.checked = Checked::Dirs(HashSet::from([dir_a]));
        let (tx, rx) = channel::<Update>();
        drop(tx);
        availability.checking = Some(ActiveScan {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            gate: Arc::new(super::super::thumbnails::ScanGate::new(false)),
            kind: ScanKind::Incremental { restored: false },
            targets: HashSet::from([dir_b.clone()]),
            started: Instant::now(),
            done: 0,
            total: 1,
        });

        assert!(availability.poll(false, &photos));
        assert!(availability.last_check_failed());
        assert!(!availability.is_available(&a_miss));
        assert!(availability.is_available(&b_photo));
        assert!(
            availability.unchecked_dirs(&[dir_b]).is_empty(),
            "failed incremental targets must be marked visited to prevent retry loops"
        );
    }

    #[test]
    fn full_scan_preserves_known_offline_status_until_completion() {
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("ok.ARW");
        let missing = dir.path().join("missing.ARW");
        std::fs::write(&present, b"x").unwrap();
        let photos = vec![photo(1, present.clone()), photo(2, missing.clone())];

        let mut availability = Availability::default();
        availability.set_available(HashSet::from([present.clone()]));
        assert!(!availability.is_available(&missing));

        let (tx, rx) = channel::<Update>();
        availability.checking = Some(ActiveScan {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            gate: Arc::new(super::super::thumbnails::ScanGate::new(false)),
            kind: ScanKind::Replace {
                mode: ScanMode::Full,
                optimistic_while_running: false,
            },
            targets: HashSet::new(),
            started: Instant::now(),
            done: 0,
            total: 1,
        });
        assert!(availability.is_full_check_running());
        assert!(
            !availability.is_available(&missing),
            "explicit full check must not flicker already-offline photos back online while running"
        );

        let _ = tx.send(Update::Done(ScanOutcome {
            found: HashSet::from([present]),
            checked_dirs: HashSet::from([dir.path().to_path_buf()]),
            skipped_remote_dirs: 0,
        }));
        assert!(availability.poll(false, &photos));
        assert!(!availability.is_full_check_running());
        assert!(availability.is_all_checked());
        assert!(!availability.is_available(&missing));

        // If a non-optimistic full check disconnects, previously verified
        // offline status must be preserved rather than overwritten to online.
        let (tx, rx) = channel::<Update>();
        drop(tx);
        availability.checking = Some(ActiveScan {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            gate: Arc::new(super::super::thumbnails::ScanGate::new(false)),
            kind: ScanKind::Replace {
                mode: ScanMode::Full,
                optimistic_while_running: false,
            },
            targets: HashSet::new(),
            started: Instant::now(),
            done: 0,
            total: 1,
        });
        assert!(availability.poll(false, &photos));
        assert!(availability.last_check_failed());
        assert!(
            !availability.is_available(&missing),
            "failed manual full recheck must preserve prior verified offline status"
        );
    }

    #[test]
    fn replacing_incremental_scan_carries_unfinished_targets_and_restored_flag() {
        let dir = tempfile::tempdir().unwrap();
        let dir_a = dir.path().join("a");
        let dir_b = dir.path().join("b");
        std::fs::create_dir(&dir_a).unwrap();
        std::fs::create_dir(&dir_b).unwrap();
        let a_ok = dir_a.join("a.ARW");
        let a_miss = dir_a.join("a_miss.ARW");
        let b_ok = dir_b.join("b.ARW");
        let b_miss = dir_b.join("b_miss.ARW");
        std::fs::write(&a_ok, b"x").unwrap();
        std::fs::write(&b_ok, b"x").unwrap();
        let photos = vec![
            photo(1, a_ok.clone()),
            photo(2, a_miss.clone()),
            photo(3, b_ok.clone()),
            photo(4, b_miss.clone()),
        ];

        let mut availability = Availability::default();
        availability.set_paused(true);
        let wake = crate::app::shell::host::noop_wake();
        availability.start_incremental(&photos, std::slice::from_ref(&dir_a), true, &wake);
        // Second incremental scan (e.g. from another folder) must carry `dir_a`
        // and preserve `restored: true`.
        availability.start_incremental(&photos, std::slice::from_ref(&dir_b), false, &wake);
        assert!(availability.poll(true, &photos));
        assert_eq!(
            availability.take_finished_kind(),
            Some(FinishedKind::Incremental { restored: true })
        );
        assert!(availability.is_available(&a_ok));
        assert!(!availability.is_available(&a_miss));
        assert!(availability.is_available(&b_ok));
        assert!(!availability.is_available(&b_miss));
        assert!(availability.unchecked_dirs(&[dir_a, dir_b]).is_empty());
    }
}
