//! Each master photo's file checksum, read in the background and kept in the
//! catalog, so that a photo moved or renamed outside RAWmakase can be found
//! again. The quick hashes of every photo come first, so candidates exist
//! within seconds, then the full ones: one file at a time, in 1 MiB chunks,
//! at most [`RATE`] bytes a second, and not at all while paused (as while an
//! export runs). Dropping the reader stops it between chunks.
use super::CatalogSession;
use super::background::{BackfillControl, REMOTE_FILE_YIELD, WaitFlush, Wake};
use crate::catalog::{FolderId, PhotoId, ReadChecksum};
use crate::platform::volume::{DirLocality, LocalityCache};
use crate::storage::{ChecksumRead, FileChecksum, Stamp};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

/// How fast files are read, in bytes a second.
pub(super) const RATE: u64 = 64_000_000;
/// How far reading can fall behind [`RATE`], as while a file is opened or
/// its metadata read, and catch up at full speed afterwards.
const MAX_CREDIT: Duration = Duration::from_secs(1);
/// Checksums buffered before waking the UI thread to commit them in one
/// transaction.
const BATCH: usize = 128;
/// Longest time buffered checksums wait before waking the UI thread.
const FLUSH_INTERVAL: Duration = Duration::from_secs(2);

/// The reader under way and what it was started for.
#[derive(Default)]
pub(super) struct Checksums {
    reader: Option<Reader>,
    /// Starting was asked for while a reader was under way: start again
    /// once it is done, for photos that came online meanwhile.
    again: bool,
    /// Masters with a full checksum, and masters, in the catalog.
    pub(super) count: (usize, usize),
    /// Set when a recount failed so the next checksum save repairs `count`
    /// instead of applying deltas to a stale baseline.
    count_stale: bool,
    /// Number of full-catalog recounts executed, for regression tests.
    #[cfg(test)]
    recounts: usize,
}
impl Checksums {
    /// These without their reader, which stops; still paused if they were.
    pub(super) fn stopped(self) -> Self {
        Self {
            reader: None,
            again: false,
            ..self
        }
    }
}

/// A master photo whose checksum may be missing or out of date.
struct Wanted {
    photo: PhotoId,
    folder: FolderId,
    filename: String,
    path: PathBuf,
    stored: Option<FileChecksum>,
}

struct Reader {
    rx: Receiver<Vec<ReadChecksum>>,
    cancel: Arc<AtomicBool>,
    control: Arc<BackfillControl>,
    /// The session's structural generation it was started under; what it
    /// reads under another is dropped.
    generation: u64,
}
impl Drop for Reader {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.control.wake_all();
    }
}

impl CatalogSession {
    /// Reads the checksums missing or out of date of the masters `available`
    /// says are online, unless a reader is under way.
    pub(crate) fn start_checksums(&mut self, available: impl Fn(&Path) -> bool) {
        self.start_checksums_with(
            available,
            || {
                let mut cache = LocalityCache::load();
                move |dir: &Path| cache.classify_for_background(dir)
            },
            REMOTE_FILE_YIELD,
        );
    }
    fn start_checksums_with<F, C>(
        &mut self,
        available: impl Fn(&Path) -> bool,
        make_locality: F,
        remote_yield: Duration,
    ) where
        F: FnOnce() -> C + Send + 'static,
        C: FnMut(&Path) -> DirLocality,
    {
        if self.backfill.checksums.reader.is_some() {
            self.backfill.checksums.again = true;
            return;
        }
        let Ok(mut stored) = self.catalog.checksums() else {
            return;
        };
        let wanted: Vec<Wanted> = self
            .photos
            .iter()
            .filter(|p| p.master.is_none() && !p.path.as_os_str().is_empty() && available(&p.path))
            .map(|p| Wanted {
                photo: p.id,
                folder: p.folder,
                filename: p.filename.clone(),
                path: p.path.clone(),
                stored: stored.remove(&p.id),
            })
            .collect();
        if wanted.is_empty() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let control = self.backfill.control.clone();
        let (tx, rx) = channel();
        let (thread_cancel, thread_control, wake) =
            (cancel.clone(), control.clone(), self.wake.clone());
        crate::raw::spawn_background(move || {
            read_with(
                wanted,
                &thread_cancel,
                &thread_control,
                tx,
                &wake,
                make_locality,
                remote_yield,
            );
        });
        self.backfill.checksums.reader = Some(Reader {
            rx,
            cancel,
            control,
            generation: self.generation,
        });
    }
    /// Pauses reading checksums (the user toggle), or lets it go on.
    #[cfg(test)]
    pub(crate) fn pause_checksums(&mut self, paused: bool) {
        self.backfill.control.set_checksums_user_paused(paused);
    }
    /// Whether checksums are being read.
    #[cfg(any(test, feature = "test-support"))]
    pub fn reading_checksums(&self) -> bool {
        self.backfill.checksums.reader.is_some()
    }
    /// Masters with a full checksum, of how many.
    pub fn checksum_count(&self) -> (usize, usize) {
        self.backfill.checksums.count
    }
    /// Saves the checksums read so far, and says whose. One read before the
    /// catalog changed structurally is dropped, with its reader, and reading
    /// starts again.
    pub(crate) fn poll_checksums(&mut self) -> super::backfill::Saved<Vec<PhotoId>> {
        let mut out = super::backfill::Saved::default();
        let Some(reader) = &self.backfill.checksums.reader else {
            return out;
        };
        if reader.generation != self.generation {
            self.backfill.checksums.reader = None;
            out.start_again = true;
            return out;
        }
        // Defer background checksum commits while a smart-collection scan is
        // running so housekeeping neither starves smart evaluation nor contends
        // on SQLite's lock on the UI thread; the smart worker calls `wake()`
        // when it finishes, flushing buffered checksums in one transaction.
        if self.smart.is_running() {
            return out;
        }
        let mut read = Vec::new();
        let done = loop {
            match reader.rx.try_recv() {
                Ok(batch) => read.extend(batch),
                Err(TryRecvError::Empty) => break false,
                Err(TryRecvError::Disconnected) => break true,
            }
        };
        if done {
            self.backfill.checksums.reader = None;
            out.start_again = std::mem::take(&mut self.backfill.checksums.again);
        }
        if !read.is_empty() {
            match self.catalog_for_write().save_checksums(&read) {
                Ok(saved) => {
                    out.saved = saved.saved;
                    if self.backfill.checksums.count_stale {
                        self.count_checksums();
                    } else {
                        let (full, masters) = self.backfill.checksums.count;
                        let full = full.saturating_add_signed(saved.full_delta).min(masters);
                        self.backfill.checksums.count = (full, masters);
                    }
                }
                Err(e) => out.error = Some(e),
            }
        }
        out
    }
    /// Counts the checksums on record again.
    pub(super) fn count_checksums(&mut self) {
        #[cfg(test)]
        {
            self.backfill.checksums.recounts += 1;
        }
        match self.catalog.checksum_count() {
            Ok(count) => {
                self.backfill.checksums.count = count;
                self.backfill.checksums.count_stale = false;
            }
            Err(_) => {
                self.backfill.checksums.count_stale = true;
            }
        }
    }
}

/// Whether `stored` was read from the file as it is now: the same size and
/// modification time.
fn current(stored: &FileChecksum, path: &Path) -> bool {
    Stamp::read(path).is_ok_and(|now| {
        now.size == stored.identity.size && now.modified_ns == stored.identity.modified_ns
    })
}

/// Buffers checksums read on the background thread so the UI thread commits
/// them in batches rather than waking and running a write transaction per file.
struct Batcher<'a> {
    tx: &'a Sender<Vec<ReadChecksum>>,
    wake: &'a Wake,
    buf: Vec<ReadChecksum>,
    last_flush: Instant,
}
impl<'a> Batcher<'a> {
    fn new(tx: &'a Sender<Vec<ReadChecksum>>, wake: &'a Wake) -> Self {
        Self {
            tx,
            wake,
            buf: Vec::new(),
            last_flush: Instant::now(),
        }
    }
    fn push(&mut self, read: ReadChecksum) -> bool {
        self.buf.push(read);
        if self.buf.len() >= BATCH || self.last_flush.elapsed() >= FLUSH_INTERVAL {
            self.flush()
        } else {
            true
        }
    }
    /// Flushes buffered checksums once [`FLUSH_INTERVAL`] has elapsed since
    /// the last flush, so buffered work is persisted during long reads,
    /// failing reads, or pauses without waking on every file.
    fn flush_if_due(&mut self) -> bool {
        if !self.buf.is_empty() && self.last_flush.elapsed() >= FLUSH_INTERVAL {
            self.flush()
        } else {
            true
        }
    }
    fn wait_flush(&mut self) -> WaitFlush {
        if !self.flush_if_due() {
            return WaitFlush::Stop;
        }
        let sleep = (!self.buf.is_empty())
            .then(|| FLUSH_INTERVAL.saturating_sub(self.last_flush.elapsed()));
        WaitFlush::Sleep(sleep)
    }
    fn flush(&mut self) -> bool {
        if self.buf.is_empty() {
            return true;
        }
        let batch = std::mem::take(&mut self.buf);
        self.last_flush = Instant::now();
        let sent = self.tx.send(batch).is_ok();
        if sent {
            (self.wake)();
        }
        sent
    }
}

/// The reader's thread: local files first (re-checking stored stamps, then
/// quick hashes, then full hashes), then mounted remote files (skipping the
/// startup `stat` re-check on already-checksummed masters, waiting while
/// remote header backfill runs, and yielding between files). Unmounted remote
/// shares are skipped without I/O. A file that can't be read now is left for
/// the next start.
fn read_with<F, C>(
    wanted: Vec<Wanted>,
    cancel: &AtomicBool,
    control: &BackfillControl,
    tx: Sender<Vec<ReadChecksum>>,
    wake: &Wake,
    make_locality: F,
    remote_yield: Duration,
) where
    F: FnOnce() -> C,
    C: FnMut(&Path) -> DirLocality,
{
    let mut pace = Pace::new(cancel, control);
    if !pace.go_on(0, false, None) {
        return;
    }
    let mut classify = make_locality();
    let mut dir_cache: std::collections::HashMap<PathBuf, DirLocality> =
        std::collections::HashMap::new();
    let mut local = Vec::new();
    let mut remote = Vec::new();
    for w in wanted {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let dir = w.path.parent().unwrap_or(w.path.as_path());
        let locality = if let Some(&cached) = dir_cache.get(dir) {
            cached
        } else {
            if !pace.go_on(0, false, None) {
                return;
            }
            let got = classify(dir);
            dir_cache.insert(dir.to_path_buf(), got);
            got
        };
        match locality {
            DirLocality::Local => local.push(w),
            DirLocality::MountedRemote => remote.push(w),
            DirLocality::Unmounted => {}
        }
    }
    // Local volumes: re-verify stored stamps so externally modified files are
    // re-hashed (and re-scanned by People). Remote volumes skip this startup
    // `stat` pass to avoid walking tens of thousands of already-hashed masters
    // over SMB on every launch; quick-only remote masters still refresh both
    // hashes when `read_full` runs below.
    for w in &mut local {
        if !pace.go_on(0, false, None) {
            return;
        }
        if w.stored.as_ref().is_some_and(|s| !current(s, &w.path)) {
            w.stored = None;
        }
    }
    local.retain(|w| w.stored.as_ref().is_none_or(|s| s.full.is_none()));
    remote.retain(|w| w.stored.as_ref().is_none_or(|s| s.full.is_none()));

    let final_batch = {
        let mut batcher = Batcher::new(&tx, wake);
        if !read_group(&mut local, false, Duration::ZERO, &mut pace, &mut batcher) {
            return;
        }
        if !batcher.flush() {
            return;
        }
        if !read_group(&mut remote, true, remote_yield, &mut pace, &mut batcher) {
            return;
        }
        std::mem::take(&mut batcher.buf)
    };
    if !final_batch.is_empty() && tx.send(final_batch).is_err() {
        return;
    }
    // Drop `tx` before waking so the next poll observes `Disconnected` with
    // the final batch and clears the finished reader in one pass.
    drop(tx);
    if !cancel.load(Ordering::Acquire) {
        wake();
    }
}

fn read_group(
    group: &mut [Wanted],
    remote: bool,
    remote_yield: Duration,
    pace: &mut Pace<'_>,
    batcher: &mut Batcher<'_>,
) -> bool {
    let make = |w: &Wanted, checksum: FileChecksum| ReadChecksum {
        photo: w.photo,
        folder: w.folder,
        filename: w.filename.clone(),
        path: w.path.clone(),
        checksum,
    };
    let quick_count = group.iter().filter(|w| w.stored.is_none()).count();
    for (idx, w) in group.iter_mut().filter(|w| w.stored.is_none()).enumerate() {
        if !pace.go_on(0, remote, Some(batcher)) {
            return false;
        }
        match FileChecksum::read_quick(&w.path, |n| pace.go_on(n, remote, Some(batcher))) {
            Ok(ChecksumRead::Done(quick)) => {
                if !batcher.push(make(w, quick.clone())) {
                    return false;
                }
                w.stored = Some(quick);
            }
            Ok(ChecksumRead::Cancelled) => return false,
            Ok(ChecksumRead::Changed) | Err(_) => {}
        }
        if remote && idx + 1 < quick_count && !pace.yield_remote(remote_yield, batcher) {
            return false;
        }
    }
    if !batcher.flush() {
        return false;
    }
    let full_count = group.iter().filter(|w| w.stored.is_some()).count();
    for (idx, w) in group.iter().filter(|w| w.stored.is_some()).enumerate() {
        if !pace.go_on(0, remote, Some(batcher)) {
            return false;
        }
        match FileChecksum::read_full(&w.path, |n| pace.go_on(n, remote, Some(batcher))) {
            Ok(ChecksumRead::Done(full)) => {
                if !batcher.push(make(w, full)) {
                    return false;
                }
            }
            Ok(ChecksumRead::Cancelled) => return false,
            // Changed while read, or not readable now: next time.
            Ok(ChecksumRead::Changed) | Err(_) => {}
        }
        if remote && idx + 1 < full_count && !pace.yield_remote(remote_yield, batcher) {
            return false;
        }
    }
    true
}

/// Keeps reading under [`RATE`] and waits while paused or waiting for remote
/// backfill.
struct Pace<'a> {
    cancel: &'a AtomicBool,
    control: &'a BackfillControl,
    since: Instant,
    bytes: u64,
}
impl<'a> Pace<'a> {
    fn new(cancel: &'a AtomicBool, control: &'a BackfillControl) -> Self {
        Self {
            cancel,
            control,
            since: Instant::now(),
            bytes: 0,
        }
    }
    /// After `bytes` were read: waits as long as the rate or a pause asks,
    /// flushing `batcher` on schedule while waiting, and says whether to go on.
    fn go_on(&mut self, bytes: usize, remote: bool, mut batcher: Option<&mut Batcher<'_>>) -> bool {
        if self.cancel.load(Ordering::Acquire) {
            return false;
        }
        if let Some(b) = batcher.as_deref_mut()
            && !b.flush_if_due()
        {
            return false;
        }
        self.bytes += bytes as u64;
        let due = Duration::from_secs_f64(self.bytes as f64 / RATE as f64);
        let elapsed = self.since.elapsed();
        if let Some(wait) = due.checked_sub(elapsed) {
            if !self.control.sleep_interruptible(self.cancel, wait) {
                return false;
            }
        } else if elapsed > due + MAX_CREDIT {
            // Time spent not reading is no licence to read faster later.
            self.since = Instant::now();
            self.bytes = 0;
        }
        let (ok, waited) = self.control.wait_checksums(self.cancel, remote, || {
            batcher
                .as_deref_mut()
                .map_or(WaitFlush::Sleep(None), Batcher::wait_flush)
        });
        if !ok {
            return false;
        }
        if waited {
            // Not made up for after the pause.
            self.since = Instant::now();
            self.bytes = 0;
        }
        !self.cancel.load(Ordering::Acquire)
    }
    /// Interruptible yield between consecutive remote files so interactive SMB
    /// requests can interleave.
    fn yield_remote(&mut self, delay: Duration, batcher: &mut Batcher<'_>) -> bool {
        if !delay.is_zero() && !self.control.sleep_interruptible(self.cancel, delay) {
            return false;
        }
        self.go_on(0, true, Some(batcher))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Catalog, CatalogLocation};
    use anyhow::Result;

    /// A session of a catalog with two photos, one with a virtual copy.
    fn session() -> Result<(tempfile::TempDir, CatalogSession)> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("photos");
        std::fs::create_dir(&folder)?;
        std::fs::write(folder.join("a.dng"), vec![1u8; 3 * 1024 * 1024])?;
        std::fs::write(folder.join("b.dng"), b"synthetic raw b")?;
        let path = dir.path().join("library.rawmakase");
        let mut catalog = Catalog::create(&path)?;
        catalog.add_folder(&folder)?;
        let a = catalog
            .photos()?
            .into_iter()
            .find(|p| p.filename == "a.dng")
            .unwrap();
        catalog.create_virtual_copy(a.id)?;
        let session = CatalogSession::open(&CatalogLocation::from(&path))?.session;
        Ok((dir, session))
    }
    /// Polls until the reader is done; the photos saved.
    fn read_all(session: &mut CatalogSession) -> usize {
        let started = Instant::now();
        let mut saved = 0;
        while session.reading_checksums() {
            assert!(started.elapsed() < Duration::from_secs(10));
            let polled = session.poll_checksums();
            assert!(polled.error.is_none());
            saved += polled.saved.len();
            std::thread::sleep(Duration::from_millis(5));
        }
        saved
    }

    #[test]
    fn every_master_gets_a_quick_then_a_full_checksum_once() -> Result<()> {
        let (_dir, mut session) = session()?;
        assert_eq!(session.checksum_count(), (0, 2));
        session.start_checksums(|_| true);
        // Two quick, then two full.
        assert_eq!(read_all(&mut session), 4);
        assert_eq!(session.checksum_count(), (2, 2));
        let stored = session.catalog.checksums()?;
        assert_eq!(stored.len(), 2);
        assert!(stored.values().all(|c| c.full.is_some()));
        // Current: read again only once a file changes.
        session.start_checksums(|_| true);
        assert_eq!(read_all(&mut session), 0);
        let b = session
            .photos
            .iter()
            .find(|p| p.filename == "b.dng")
            .unwrap();
        std::fs::write(&b.path, b"synthetic raw b, changed")?;
        session.start_checksums(|_| true);
        assert_eq!(read_all(&mut session), 2);
        Ok(())
    }

    #[test]
    fn a_start_asked_for_while_reading_starts_again_once_done() -> Result<()> {
        let (_dir, mut session) = session()?;
        session.start_checksums(|path| path.ends_with("b.dng"));
        // a.dng came online meanwhile.
        session.start_checksums(|_| true);
        let started = Instant::now();
        let mut again = false;
        while session.reading_checksums() {
            assert!(started.elapsed() < Duration::from_secs(10));
            again |= session.poll_checksums().start_again;
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(again);
        session.start_checksums(|_| true);
        read_all(&mut session);
        assert_eq!(session.checksum_count(), (2, 2));
        Ok(())
    }

    #[test]
    fn offline_photos_are_left_for_later() -> Result<()> {
        let (_dir, mut session) = session()?;
        session.start_checksums(|path| path.ends_with("b.dng"));
        assert_eq!(read_all(&mut session), 2);
        assert_eq!(session.checksum_count(), (1, 2));
        Ok(())
    }

    #[test]
    fn what_was_read_before_a_structural_change_is_dropped_and_read_again() -> Result<()> {
        let (_dir, mut session) = session()?;
        session.pause_checksums(true);
        session.start_checksums(|_| true);
        // Read under the old generation, saved under none.
        session.pause_checksums(false);
        std::thread::sleep(Duration::from_millis(200));
        session.reload()?;
        let polled = session.poll_checksums();
        assert!(polled.saved.is_empty());
        assert!(polled.start_again && !session.reading_checksums());
        assert_eq!(session.checksum_count(), (0, 2));
        session.start_checksums(|_| true);
        assert_eq!(read_all(&mut session), 4);
        Ok(())
    }

    #[test]
    fn a_paused_reader_reads_nothing_until_it_goes_on() -> Result<()> {
        let (_dir, mut session) = session()?;
        session.pause_checksums(true);
        session.start_checksums(|_| true);
        std::thread::sleep(Duration::from_millis(300));
        assert!(session.poll_checksums().saved.is_empty());
        assert!(session.reading_checksums());
        // Stopping keeps the pause for the next reader.
        session.stop_backfill();
        session.start_checksums(|_| true);
        std::thread::sleep(Duration::from_millis(300));
        assert!(session.poll_checksums().saved.is_empty());
        session.pause_checksums(false);
        assert_eq!(read_all(&mut session), 4);
        Ok(())
    }

    #[test]
    fn pace_keeps_under_the_rate_and_stops_when_cancelled_while_paused() {
        let cancel = AtomicBool::new(false);
        let control = BackfillControl::new(false, false);
        let mut pace = Pace::new(&cancel, &control);
        let started = Instant::now();
        assert!(pace.go_on((RATE / 10) as usize, false, None));
        assert!(started.elapsed() >= Duration::from_millis(95));
        // Idle time beyond a second is not banked.
        pace.since -= Duration::from_secs(10);
        pace.go_on(0, false, None);
        let started = Instant::now();
        assert!(pace.go_on((RATE / 10) as usize, false, None));
        assert!(started.elapsed() >= Duration::from_millis(95));
        control.set_checksums_user_paused(true);
        cancel.store(true, Ordering::Release);
        assert!(!pace.go_on(0, false, None));
    }

    #[test]
    fn poll_checksums_updates_count_without_recounting_the_catalog() -> Result<()> {
        let (_dir, mut session) = session()?;
        let recounts_before = session.backfill.checksums.recounts;
        session.start_checksums(|_| true);
        let started = Instant::now();
        while session.reading_checksums() {
            assert!(started.elapsed() < Duration::from_secs(10));
            let polled = session.poll_checksums();
            assert!(polled.error.is_none());
            assert_eq!(session.checksum_count(), session.catalog.checksum_count()?);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(session.checksum_count(), (2, 2));
        assert_eq!(
            session.backfill.checksums.recounts, recounts_before,
            "poll_checksums must not run full-catalog recounts"
        );
        // Modifying a file overwrites its full checksum with a quick one, then
        // restores the full checksum; the count tracks both transitions without
        // recounting.
        let b = session
            .photos
            .iter()
            .find(|p| p.filename == "b.dng")
            .unwrap();
        std::fs::write(&b.path, b"synthetic raw b, changed")?;
        session.start_checksums(|_| true);
        let started = Instant::now();
        while session.reading_checksums() {
            assert!(started.elapsed() < Duration::from_secs(10));
            let polled = session.poll_checksums();
            assert!(polled.error.is_none());
            assert_eq!(session.checksum_count(), session.catalog.checksum_count()?);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(session.checksum_count(), (2, 2));
        assert_eq!(session.backfill.checksums.recounts, recounts_before);
        Ok(())
    }

    #[test]
    fn reader_batches_files_instead_of_waking_for_each_one() -> Result<()> {
        use std::sync::atomic::AtomicUsize;

        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("photos");
        std::fs::create_dir(&folder)?;
        for i in 0..16 {
            std::fs::write(
                folder.join(format!("p{i:02}.dng")),
                format!("synthetic raw {i}"),
            )?;
        }
        let path = dir.path().join("library.rawmakase");
        let mut catalog = Catalog::create(&path)?;
        catalog.add_folder(&folder)?;
        let mut session = CatalogSession::open(&CatalogLocation::from(&path))?.session;
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_counter = Arc::clone(&wakes);
        session.wake_with(Arc::new(move || {
            wakes_counter.fetch_add(1, Ordering::Relaxed);
        }));

        session.start_checksums(|_| true);
        assert_eq!(read_all(&mut session), 32);
        assert_eq!(session.checksum_count(), (16, 16));
        assert!(
            wakes.load(Ordering::Relaxed) <= 3,
            "expected batched wakes for 16 quick + 16 full reads, got {}",
            wakes.load(Ordering::Relaxed)
        );
        Ok(())
    }

    #[test]
    fn batcher_flushes_at_batch_limit_interval_and_pause() -> Result<()> {
        use std::sync::atomic::AtomicUsize;

        let dir = tempfile::tempdir()?;
        let file = dir.path().join("a.dng");
        std::fs::write(&file, b"synthetic raw a")?;
        let ChecksumRead::Done(quick) = FileChecksum::read_quick(&file, |_| true)? else {
            panic!("not read");
        };
        let sample = |id: i64| ReadChecksum {
            photo: PhotoId(id),
            folder: FolderId(1),
            filename: "a.dng".into(),
            path: file.clone(),
            checksum: quick.clone(),
        };

        let (tx, rx) = channel();
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_counter = Arc::clone(&wakes);
        let wake: Wake = Arc::new(move || {
            wakes_counter.fetch_add(1, Ordering::Relaxed);
        });
        let mut batcher = Batcher::new(&tx, &wake);

        // Empty flushes do not send or wake.
        assert!(batcher.flush());
        assert!(batcher.flush_if_due());
        assert_eq!(wakes.load(Ordering::Relaxed), 0);
        assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));

        // Buffers up to BATCH - 1 without waking, then flushes on BATCH.
        for i in 0..(BATCH - 1) {
            assert!(batcher.push(sample(i as i64)));
        }
        assert_eq!(wakes.load(Ordering::Relaxed), 0);
        assert!(batcher.push(sample((BATCH - 1) as i64)));
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        assert_eq!(rx.try_recv()?.len(), BATCH);

        // Interval flush on push once FLUSH_INTERVAL has elapsed.
        batcher.last_flush -= FLUSH_INTERVAL;
        assert!(batcher.push(sample(1000)));
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
        assert_eq!(rx.try_recv()?.len(), 1);

        // While paused or between reads/chunks, buffered items flush once
        // FLUSH_INTERVAL has elapsed.
        let cancel = AtomicBool::new(false);
        let control = BackfillControl::new(false, false);
        let mut pace = Pace::new(&cancel, &control);
        assert!(batcher.push(sample(1001)));
        assert!(pace.go_on(0, false, Some(&mut batcher)));
        assert_eq!(wakes.load(Ordering::Relaxed), 2);
        batcher.last_flush -= FLUSH_INTERVAL;
        assert!(pace.go_on(0, false, Some(&mut batcher)));
        assert_eq!(wakes.load(Ordering::Relaxed), 3);
        assert_eq!(rx.try_recv()?.len(), 1);

        // Dropped receiver returns false without waking.
        drop(rx);
        assert!(batcher.push(sample(1002)));
        assert!(!batcher.flush());
        assert_eq!(wakes.load(Ordering::Relaxed), 3);
        Ok(())
    }

    #[test]
    fn remove_folders_updates_checksum_count_when_reload_fails() -> Result<()> {
        let (_dir, mut session) = session()?;
        session.start_checksums(|_| true);
        assert_eq!(read_all(&mut session), 4);
        assert_eq!(session.checksum_count(), (2, 2));

        let folder = session.folders[0].id;
        session
            .catalog
            .db_for_tests()
            .execute_batch("ALTER TABLE collections RENAME TO collections_gone")?;
        let removed = session.remove_folders(&[folder], None)?;
        assert!(removed.listed.is_err());
        assert_eq!(session.checksum_count(), (0, 0));
        Ok(())
    }

    #[test]
    fn poll_checksums_recovers_after_a_failed_recount() -> Result<()> {
        let (_dir, mut session) = session()?;
        let a = session
            .photos
            .iter()
            .find(|p| p.filename == "a.dng")
            .unwrap()
            .clone();
        let b = session
            .photos
            .iter()
            .find(|p| p.filename == "b.dng")
            .unwrap()
            .clone();
        let make = |photo: &crate::catalog::Photo| -> Result<ReadChecksum> {
            let ChecksumRead::Done(checksum) = FileChecksum::read_full(&photo.path, |_| true)?
            else {
                panic!("not read");
            };
            Ok(ReadChecksum {
                photo: photo.id,
                folder: photo.folder,
                filename: photo.filename.clone(),
                path: photo.path.clone(),
                checksum,
            })
        };

        // Simulate a failed initial recount leaving the cache at (0, 0).
        session.backfill.checksums.count = (0, 0);
        session
            .catalog
            .db_for_tests()
            .execute_batch("ALTER TABLE photo_checksums RENAME TO photo_checksums_gone")?;
        session.count_checksums();
        assert_eq!(session.checksum_count(), (0, 0));
        assert!(session.backfill.checksums.count_stale);
        session
            .catalog
            .db_for_tests()
            .execute_batch("ALTER TABLE photo_checksums_gone RENAME TO photo_checksums")?;

        let (tx, rx) = channel();
        session.backfill.checksums.reader = Some(Reader {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            control: session.backfill.control.clone(),
            generation: session.generation,
        });

        // First successful save recounts once to repair the stale baseline.
        let recounts_before = session.backfill.checksums.recounts;
        tx.send(vec![make(&a)?])?;
        let polled = session.poll_checksums();
        assert!(polled.error.is_none());
        assert_eq!(session.checksum_count(), (1, 2));
        assert!(!session.backfill.checksums.count_stale);
        assert_eq!(session.backfill.checksums.recounts, recounts_before + 1);

        // Subsequent saves return to incremental delta updates with no recount.
        tx.send(vec![make(&b)?])?;
        drop(tx);
        let polled = session.poll_checksums();
        assert!(polled.error.is_none());
        assert_eq!(session.checksum_count(), (2, 2));
        assert_eq!(session.backfill.checksums.recounts, recounts_before + 1);
        Ok(())
    }

    #[test]
    fn poll_checksums_tracks_full_drop_and_save_failure_without_recounting() -> Result<()> {
        let (_dir, mut session) = session()?;
        session.start_checksums(|_| true);
        assert_eq!(read_all(&mut session), 4);
        assert_eq!(session.checksum_count(), (2, 2));

        let b = session
            .photos
            .iter()
            .find(|p| p.filename == "b.dng")
            .unwrap()
            .clone();
        std::fs::write(&b.path, b"synthetic raw b, changed")?;
        let ChecksumRead::Done(quick) = FileChecksum::read_quick(&b.path, |_| true)? else {
            panic!("not read");
        };
        let ChecksumRead::Done(full) = FileChecksum::read_full(&b.path, |_| true)? else {
            panic!("not read");
        };
        let make = |checksum| ReadChecksum {
            photo: b.id,
            folder: b.folder,
            filename: b.filename.clone(),
            path: b.path.clone(),
            checksum,
        };

        let recounts_before = session.backfill.checksums.recounts;
        let (tx, rx) = channel();
        session.backfill.checksums.reader = Some(Reader {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            control: session.backfill.control.clone(),
            generation: session.generation,
        });

        // Quick pass overwrites the stale full checksum: count drops to (1, 2).
        tx.send(vec![make(quick)])?;
        let polled = session.poll_checksums();
        assert!(polled.error.is_none());
        assert_eq!(polled.saved, [b.id]);
        assert_eq!(session.checksum_count(), (1, 2));
        assert_eq!(session.checksum_count(), session.catalog.checksum_count()?);
        assert_eq!(session.backfill.checksums.recounts, recounts_before);

        // Save failure leaves the cached count unchanged.
        session.catalog.db_for_tests().execute_batch(
            "CREATE TEMP TRIGGER fail_checksum_write
             BEFORE UPDATE ON photo_checksums
             BEGIN SELECT RAISE(ABORT, 'injected checksum write failure'); END;",
        )?;
        tx.send(vec![make(full.clone())])?;
        let failed = session.poll_checksums();
        assert!(failed.error.is_some());
        assert!(failed.saved.is_empty());
        assert_eq!(session.checksum_count(), (1, 2));
        assert_eq!(session.checksum_count(), session.catalog.checksum_count()?);
        session
            .catalog
            .db_for_tests()
            .execute_batch("DROP TRIGGER fail_checksum_write;")?;

        // Full pass succeeds: count returns to (2, 2), still without recounting.
        tx.send(vec![make(full)])?;
        drop(tx);
        let polled = session.poll_checksums();
        assert!(polled.error.is_none());
        assert_eq!(polled.saved, [b.id]);
        assert!(!session.reading_checksums());
        assert_eq!(session.checksum_count(), (2, 2));
        assert_eq!(session.checksum_count(), session.catalog.checksum_count()?);
        assert_eq!(session.backfill.checksums.recounts, recounts_before);
        Ok(())
    }

    #[test]
    fn remote_checksums_skip_startup_current_stat_and_unmounted_paths() -> Result<()> {
        let (_dir, mut session) = session()?;
        // First pass: hash both masters as mounted remote files.
        session.start_checksums_with(|_| true, || |_| DirLocality::MountedRemote, Duration::ZERO);
        assert_eq!(read_all(&mut session), 4);
        assert_eq!(session.checksum_count(), (2, 2));

        // Modify b.dng and delete a.dng on disk. On a mounted remote volume,
        // startup must NOT re-stat already-checksummed masters, so neither
        // file is re-read or fails on the next start.
        let a = session
            .photos
            .iter()
            .find(|p| p.filename == "a.dng")
            .unwrap()
            .path
            .clone();
        let b = session
            .photos
            .iter()
            .find(|p| p.filename == "b.dng")
            .unwrap()
            .path
            .clone();
        std::fs::remove_file(&a)?;
        std::fs::write(&b, b"synthetic raw b, modified on NAS")?;
        session.start_checksums_with(|_| true, || |_| DirLocality::MountedRemote, Duration::ZERO);
        assert_eq!(
            read_all(&mut session),
            0,
            "remote masters with stored full checksums must skip startup stat re-check"
        );
        assert_eq!(session.checksum_count(), (2, 2));

        // Unmounted remote shares must be skipped without reading anything.
        let (_dir2, mut session2) = self::session()?;
        session2.start_checksums_with(|_| true, || |_| DirLocality::Unmounted, Duration::ZERO);
        assert_eq!(read_all(&mut session2), 0);
        assert_eq!(session2.checksum_count(), (0, 2));
        Ok(())
    }

    #[test]
    fn remote_checksums_wait_for_remote_backfill_while_local_runs_immediately() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let local_dir = dir.path().join("local");
        let remote_dir = dir.path().join("remote");
        std::fs::create_dir(&local_dir)?;
        std::fs::create_dir(&remote_dir)?;
        std::fs::write(local_dir.join("l.dng"), b"local raw")?;
        std::fs::write(remote_dir.join("r.dng"), b"remote raw")?;
        let path = dir.path().join("library.rawmakase");
        let mut catalog = Catalog::create(&path)?;
        catalog.add_folder(&local_dir)?;
        catalog.add_folder(&remote_dir)?;
        let mut session = CatalogSession::open(&CatalogLocation::from(&path))?.session;

        let local_prefix = local_dir.canonicalize().unwrap_or(local_dir);
        let guard = session.backfill.control.acquire_remote_backfill();
        session.start_checksums_with(
            |_| true,
            move || {
                move |dir: &Path| {
                    if dir.starts_with(&local_prefix) {
                        DirLocality::Local
                    } else {
                        DirLocality::MountedRemote
                    }
                }
            },
            Duration::from_millis(15),
        );

        // Local master finishes and flushes even while remote backfill is active.
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.checksum_count().0 < 1 {
            assert!(Instant::now() < deadline, "local master did not finish");
            session.poll_checksums();
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(100));
        session.poll_checksums();
        assert_eq!(
            session.checksum_count(),
            (1, 2),
            "remote master must wait while remote backfill is active"
        );
        assert!(session.reading_checksums());

        // Releasing the backfill guard wakes remote checksums immediately.
        drop(guard);
        read_all(&mut session);
        assert_eq!(session.checksum_count(), (2, 2));
        Ok(())
    }

    #[test]
    fn foreground_pause_and_user_pause_control_checksums_independently() -> Result<()> {
        let (_dir, mut session) = session()?;
        // Foreground pause alone pauses checksums even when user toggle is off.
        session.pause_background_reads(true);
        session.pause_checksums(false);
        session.start_checksums(|_| true);
        std::thread::sleep(Duration::from_millis(120));
        assert!(session.poll_checksums().saved.is_empty());

        // Turning user pause on and clearing foreground pause keeps checksums paused.
        session.pause_checksums(true);
        session.pause_background_reads(false);
        std::thread::sleep(Duration::from_millis(120));
        assert!(session.poll_checksums().saved.is_empty());

        // Clearing user pause resumes reading.
        session.pause_checksums(false);
        assert_eq!(read_all(&mut session), 4);
        Ok(())
    }

    #[test]
    fn stop_backfill_replaces_control_so_detached_remote_guard_cannot_wedge_next_reader()
    -> Result<()> {
        let (_dir, mut session) = session()?;
        // Simulate a detached pre-stop worker stuck holding a remote guard.
        let _leaked_guard = session.backfill.control.acquire_remote_backfill();
        session.stop_backfill();

        session.start_checksums_with(|_| true, || |_| DirLocality::MountedRemote, Duration::ZERO);
        assert_eq!(read_all(&mut session), 4);
        assert_eq!(session.checksum_count(), (2, 2));
        Ok(())
    }
}
