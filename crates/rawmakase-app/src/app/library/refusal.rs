//! Window-free refusal and source types shared by the Library, Develop loader
//! and worker pipeline.
use super::previews::source::PreviewDefaults;
use crate::app::shell::host::Wake;
use crate::catalog::{Photo, PhotoId};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
};

/// Why Develop cannot open a photo: offline, unusable editable preview, or an
/// unsupported raster format.
#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    /// Offline, without an editable preview.
    Offline,
    /// Offline, with an editable preview that can't stand in for it.
    Copy(Unusable),
    /// A JPEG, PNG, TIFF, WebP, AVIF, HEIF or JPEG XL of a kind Develop can't edit: its `format` (e.g. "JPG")
    /// and the `reason` (e.g. "CMYK").
    Unsupported { format: String, reason: String },
}
impl Refusal {
    /// What opening `path` failed with, when it is a refusal rather than an error:
    /// a JPEG, PNG, TIFF, WebP, AVIF, HEIF or JPEG XL of a kind Develop can't edit.
    pub fn opening(path: &std::path::Path, error: &anyhow::Error) -> Option<Self> {
        error
            .downcast_ref::<crate::raster::Unsupported>()
            .map(|unsupported| Self::unsupported(path, unsupported))
    }
    fn unsupported(path: &std::path::Path, unsupported: &crate::raster::Unsupported) -> Self {
        Self::Unsupported {
            format: path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_uppercase())
                .unwrap_or_default(),
            reason: unsupported.0.clone(),
        }
    }
    /// A word or two, shown beside a greyed-out Open in Develop.
    pub fn label(&self) -> String {
        match self {
            Self::Offline | Self::Copy(_) => "Offline".into(),
            Self::Unsupported { format, .. } => format!("{format} file"),
        }
    }
    /// The reason in full, with what to do about it.
    pub fn detail(&self) -> String {
        match self {
            Self::Offline => {
                "The photo is offline. Right-click it and choose Find on Disk… to pick its file, or relink its folder with Locate root folder or Locate this folder."
                    .into()
            }
            Self::Copy(Unusable::OutOfDate) => {
                "The photo is offline, and its editable preview is out of date. Build it again while the original is online, or right-click the photo and choose Find on Disk… to pick its file."
                    .into()
            }
            Self::Copy(Unusable::NotAbsent) => {
                "The photo's file is there but can't be read, so its editable preview can't stand in for it. Check that its drive or folder can be read."
                    .into()
            }
            Self::Copy(Unusable::Unreadable(why)) => format!(
                "The photo is offline, and its editable preview can't be read from the catalog: {why}"
            ),
            Self::Unsupported { reason, .. } => format!("RAWmakase can't edit {reason} images"),
        }
    }
}

/// The file a render of a photo in Develop was decoded from, as read before it
/// was decoded: the photo's original, or its editable preview's file.
#[derive(Clone, Copy, Debug)]
pub enum RenderedFrom<'a> {
    Original(&'a crate::storage::Identity),
    Copy(&'a std::path::Path, &'a crate::storage::Identity),
}

/// Why an offline photo's editable preview can't stand in for its original.
#[derive(Clone, Debug, PartialEq)]
pub enum Unusable {
    /// The catalog marks it out of date (the original came back as another
    /// file), or its file is missing: it is built again while the original is
    /// online.
    OutOfDate,
    /// Something is at the original's path that can't be read (a folder
    /// without permission, a share that stopped answering): a copy stands in
    /// only for a file that is certainly not there.
    NotAbsent,
    /// The catalog's record of it can't be read.
    Unreadable(String),
}

/// A catalog photo's inputs for Develop's Reference View, read from memory and
/// the local catalog without touching the photo's file on disk. File
/// availability, raster format probing, saved-edit identity verification and
/// file-stamp checks run on the reference worker.
#[derive(Clone)]
pub struct DevelopSource {
    pub(crate) path: std::path::PathBuf,
    /// The catalog's stored edit record (`None` if unreadable), verified
    /// against the file's identity on the reference worker.
    pub(crate) record: Option<crate::edits::EditRecord>,
    /// The raw defaults to fall back to when the photo has no saved or
    /// Lightroom edit, or its saved edit is protected.
    pub(crate) defaults: PreviewDefaults,
    /// Identifies the catalog edit state (path, stored record, defaults and
    /// demosaic) without touching the file on disk.
    pub tag: String,
}

/// Why Develop cannot open a photo whose file is `available` or not, by what is
/// known without reading the file.
pub fn availability_refusal(available: bool) -> Option<Refusal> {
    (!available).then_some(Refusal::Offline)
}

/// Why Develop cannot open `photo`, if it cannot, given whether its file is
/// `available`.
pub fn develop_refusal(photo: &Photo, available: bool) -> Option<Refusal> {
    if let Some(refusal) = availability_refusal(available) {
        return Some(refusal);
    }
    if crate::storage::is_raw(&photo.path) {
        return None;
    }
    crate::raster::probe(&photo.path)
        .err()
        .map(|unsupported| Refusal::unsupported(&photo.path, &unsupported))
}

/// Bounded capacity for cached off-UI-thread refusal probe results.
const REFUSAL_CACHE_CAP: usize = 128;

/// Cache key for an off-UI-thread refusal probe: photo identity, path,
/// availability state, and editable-preview revision.
pub(crate) type RefusalKey = (PhotoId, PathBuf, bool, u64);

/// Filesystem probe to execute off the UI thread.
pub(crate) enum ProbeInput {
    /// Probe a non-RAW image header for unsupported formats (CMYK, animated, etc.).
    Raster(PathBuf),
    /// Verify an offline original is genuinely absent and its editable preview file exists.
    OfflineCopy {
        original: PathBuf,
        copy_file: PathBuf,
    },
}

struct ProbeSlot {
    next: Mutex<Option<(u64, RefusalKey, ProbeInput)>>,
    wake: Condvar,
    stopped: AtomicBool,
}

/// Asynchronous, single-slot coalescing worker that probes photo Develop
/// refusals (`raster::probe`, `Original::is_absent`, editable preview file
/// existence) off the UI thread so clicking or right-clicking photos on slow
/// SMB/network shares never blocks drawing.
///
/// The worker thread (`refusal-probe`) is spawned lazily on the first probe
/// that actually requires filesystem I/O, and is never joined in [`Drop`]
/// because a stalled network mount cannot be interrupted.
pub(crate) struct RefusalProbe {
    cache: HashMap<RefusalKey, Option<Refusal>>,
    /// Latest probe ticket and key submitted and not yet received back.
    pending: Option<(u64, RefusalKey)>,
    /// Current editable-preview revision; results from older revisions are dropped.
    revision: u64,
    /// Monotonic ticket assigned to each submitted probe and advanced on
    /// `record`, `invalidate_photo`, and `clear` so stale in-flight results
    /// cannot overwrite fresher entries.
    next_ticket: u64,
    /// Minimum ticket required for any photo after `clear` or table compaction.
    global_min_ticket: u64,
    /// Per-photo ticket floor raised by `record` and `invalidate_photo`.
    min_ticket: HashMap<PhotoId, u64>,
    slot: Option<Arc<ProbeSlot>>,
    result_tx: Sender<(u64, RefusalKey, Option<Refusal>)>,
    result_rx: Receiver<(u64, RefusalKey, Option<Refusal>)>,
    wake: Wake,
}

impl Drop for RefusalProbe {
    fn drop(&mut self) {
        if let Some(slot) = &self.slot {
            let _guard = slot.next.lock().unwrap_or_else(|e| e.into_inner());
            slot.stopped.store(true, Ordering::Relaxed);
            slot.wake.notify_one();
        }
    }
}

impl RefusalProbe {
    pub(crate) fn new(wake: Wake) -> Self {
        let (result_tx, result_rx) = mpsc::channel();
        Self {
            cache: HashMap::new(),
            pending: None,
            revision: 0,
            next_ticket: 0,
            global_min_ticket: 0,
            min_ticket: HashMap::new(),
            slot: None,
            result_tx,
            result_rx,
            wake,
        }
    }

    /// Drains any completed probe answers into the bounded cache, dropping
    /// results from superseded editable-preview revisions or invalidated
    /// per-photo tickets.
    pub(crate) fn drain(&mut self) {
        while let Ok((ticket, key, refusal)) = self.result_rx.try_recv() {
            if self
                .pending
                .as_ref()
                .is_some_and(|(t, k)| *t == ticket && k == &key)
            {
                self.pending = None;
            }
            let fresh_ticket = ticket > self.global_min_ticket
                && self
                    .min_ticket
                    .get(&key.0)
                    .is_none_or(|&floor| ticket > floor);
            if key.3 == self.revision && fresh_ticket {
                self.insert_cached(key, refusal);
            }
        }
    }

    /// Returns a cached answer without mutating or starting a probe.
    pub(crate) fn cached_ref(&self, key: &RefusalKey) -> Option<&Option<Refusal>> {
        self.cache.get(key)
    }

    /// Returns a cached answer after draining completed results, without
    /// starting a new probe.
    #[cfg(test)]
    pub(crate) fn cached(&mut self, key: &RefusalKey) -> Option<Option<Refusal>> {
        self.drain();
        self.cache.get(key).cloned()
    }

    /// Records a known refusal result directly (e.g. from the Develop loader),
    /// rejecting any earlier in-flight probe for the same photo.
    pub(crate) fn record(&mut self, key: RefusalKey, refusal: Option<Refusal>) {
        self.drain();
        self.bump_photo_floor(key.0);
        if self.pending.as_ref().is_some_and(|(_, k)| k.0 == key.0) {
            self.pending = None;
        }
        if key.3 == self.revision {
            self.insert_cached(key, refusal);
        }
    }

    /// Returns the cached refusal for `key`, or queues `input` on the
    /// background `refusal-probe` worker and returns `None` until it finishes.
    pub(crate) fn probe(&mut self, key: RefusalKey, input: ProbeInput) -> Option<Refusal> {
        self.drain();
        if let Some(cached) = self.cache.get(&key) {
            return cached.clone();
        }
        if self.pending.as_ref().is_none_or(|(_, k)| k != &key) {
            self.submit(key, input);
        }
        None
    }

    /// Clears all cached entries for `id` and raises its ticket floor so any
    /// in-flight pre-invalidation probe is dropped and the next lookup re-probes.
    pub(crate) fn invalidate_photo(&mut self, id: PhotoId) {
        self.drain();
        self.bump_photo_floor(id);
        self.cache.retain(|k, _| k.0 != id);
        if self.pending.as_ref().is_some_and(|(_, k)| k.0 == id) {
            self.pending = None;
        }
    }

    /// Clears all cached entries and advances the accepted revision so any
    /// in-flight pre-invalidation probes are discarded when they finish.
    pub(crate) fn clear(&mut self, revision: u64) {
        self.revision = revision;
        self.next_ticket += 1;
        self.global_min_ticket = self.next_ticket;
        self.min_ticket.clear();
        self.cache.clear();
        self.pending = None;
        self.drain();
    }

    fn bump_photo_floor(&mut self, id: PhotoId) {
        self.next_ticket += 1;
        if self.min_ticket.len() >= REFUSAL_CACHE_CAP && !self.min_ticket.contains_key(&id) {
            self.global_min_ticket = self.next_ticket;
            self.min_ticket.clear();
            self.pending = None;
            return;
        }
        self.min_ticket.insert(id, self.next_ticket);
    }

    fn insert_cached(&mut self, key: RefusalKey, refusal: Option<Refusal>) {
        if self.cache.len() >= REFUSAL_CACHE_CAP && !self.cache.contains_key(&key) {
            self.cache.clear();
        }
        self.cache.insert(key, refusal);
    }

    fn submit(&mut self, key: RefusalKey, input: ProbeInput) {
        let Some(slot) = self.ensure_worker().cloned() else {
            return;
        };
        self.next_ticket += 1;
        let ticket = self.next_ticket;
        self.pending = Some((ticket, key.clone()));
        let mut next = slot.next.lock().unwrap_or_else(|e| e.into_inner());
        *next = Some((ticket, key, input));
        drop(next);
        slot.wake.notify_one();
    }

    fn ensure_worker(&mut self) -> Option<&Arc<ProbeSlot>> {
        if self.slot.is_none() {
            let slot = Arc::new(ProbeSlot {
                next: Mutex::new(None),
                wake: Condvar::new(),
                stopped: AtomicBool::new(false),
            });
            let worker_slot = slot.clone();
            let tx = self.result_tx.clone();
            let wake = self.wake.clone();
            if std::thread::Builder::new()
                .name("refusal-probe".into())
                .spawn(move || {
                    loop {
                        let job = {
                            let mut next =
                                worker_slot.next.lock().unwrap_or_else(|e| e.into_inner());
                            while next.is_none() && !worker_slot.stopped.load(Ordering::Relaxed) {
                                next = worker_slot
                                    .wake
                                    .wait(next)
                                    .unwrap_or_else(|e| e.into_inner());
                            }
                            if worker_slot.stopped.load(Ordering::Relaxed) {
                                break;
                            }
                            next.take()
                        };
                        let Some((ticket, key, input)) = job else {
                            continue;
                        };
                        let refusal =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                run_probe(&input)
                            }))
                            .unwrap_or(None);
                        if worker_slot.stopped.load(Ordering::Relaxed) {
                            break;
                        }
                        if tx.send((ticket, key, refusal)).is_err() {
                            break;
                        }
                        wake();
                    }
                })
                .is_err()
            {
                return None;
            }
            self.slot = Some(slot);
        }
        self.slot.as_ref()
    }
}

fn run_probe(input: &ProbeInput) -> Option<Refusal> {
    match input {
        ProbeInput::Raster(path) => crate::raster::probe(path)
            .err()
            .map(|unsupported| Refusal::unsupported(path, &unsupported)),
        ProbeInput::OfflineCopy {
            original,
            copy_file,
        } => probe_offline_copy(original, copy_file),
    }
}

fn probe_offline_copy(original: &Path, copy_file: &Path) -> Option<Refusal> {
    if !crate::edits::Original::is_absent(original) {
        return Some(Refusal::Copy(Unusable::NotAbsent));
    }
    if !copy_file.is_file() {
        return Some(Refusal::Copy(Unusable::OutOfDate));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn probe_runs_off_thread_wakes_and_caches_result() -> anyhow::Result<()> {
        use image::ImageEncoder;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("cmyk.jpg");
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(std::fs::File::create(&path)?);
        encoder.set_icc_profile(crate::app::worker::cmyk_profile())?;
        encoder.write_image(&[10; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8)?;

        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_bg = wakes.clone();
        let wake: Wake = Arc::new(move || {
            wakes_bg.fetch_add(1, Ordering::Relaxed);
        });
        let mut probe = RefusalProbe::new(wake);
        let key = (PhotoId(1), path.clone(), true, 0);

        // First call returns immediately without blocking on raster::probe.
        assert_eq!(probe.probe(key.clone(), ProbeInput::Raster(path)), None);

        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < until {
            if let Some(res) = probe.cached(&key)
                && wakes.load(Ordering::Relaxed) >= 1
            {
                assert_eq!(
                    res,
                    Some(Refusal::Unsupported {
                        format: "JPG".into(),
                        reason: "CMYK".into(),
                    })
                );
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("refusal probe did not finish and wake in time");
    }

    #[test]
    fn record_and_invalidate_reject_stale_in_flight_probe_results() {
        let mut probe = RefusalProbe::new(crate::app::shell::host::noop_wake());
        let key_a = (PhotoId(1), PathBuf::from("/photos/a.jpg"), true, 0);
        let key_b = (PhotoId(2), PathBuf::from("/photos/b.jpg"), true, 0);
        let stale_refusal = Some(Refusal::Unsupported {
            format: "JPG".into(),
            reason: "CMYK".into(),
        });

        // Simulate an in-flight probe ticket 1 for photo A and ticket 2 for photo B.
        probe.next_ticket = 2;
        let stale_a_ticket = 1;
        let current_b_ticket = 2;

        // Fresh open records `None` for photo A, raising A's floor past ticket 1.
        probe.record(key_a.clone(), None);
        // Now the stale CMYK probe (ticket 1) arrives alongside unrelated photo B (ticket 2).
        probe
            .result_tx
            .send((stale_a_ticket, key_a.clone(), stale_refusal.clone()))
            .unwrap();
        probe
            .result_tx
            .send((current_b_ticket, key_b.clone(), stale_refusal.clone()))
            .unwrap();
        assert_eq!(
            probe.cached(&key_a),
            Some(None),
            "stale CMYK probe must not overwrite fresh record(None)"
        );
        assert_eq!(
            probe.cached(&key_b),
            Some(stale_refusal.clone()),
            "unrelated photo's current-generation probe must still be accepted"
        );

        // Now invalidate photo B, arm a fresher pending ticket for B, and
        // deliver the older ticket: the older result must be dropped without
        // clearing the fresher pending ticket.
        probe.invalidate_photo(PhotoId(2));
        probe.next_ticket += 1;
        let fresher_b_ticket = probe.next_ticket;
        probe.pending = Some((fresher_b_ticket, key_b.clone()));
        probe
            .result_tx
            .send((current_b_ticket, key_b.clone(), stale_refusal))
            .unwrap();
        assert_eq!(
            probe.cached(&key_b),
            None,
            "stale probe arriving after invalidate_photo must be dropped"
        );
        assert_eq!(
            probe.pending,
            Some((fresher_b_ticket, key_b)),
            "stale completion must not clear a fresher pending ticket for the same key"
        );
    }

    #[test]
    fn clear_drops_results_from_superseded_revisions() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let missing_original = dir.path().join("gone.ARW");
        let missing_copy = dir.path().join("copy.dng");
        let mut probe = RefusalProbe::new(crate::app::shell::host::noop_wake());
        let old_key = (PhotoId(1), missing_original.clone(), false, 0);
        assert_eq!(
            probe.probe(
                old_key.clone(),
                ProbeInput::OfflineCopy {
                    original: missing_original,
                    copy_file: missing_copy,
                },
            ),
            None
        );
        // Advance revision before the worker's answer is drained.
        probe.clear(1);
        std::thread::sleep(std::time::Duration::from_millis(50));
        probe.drain();
        assert_eq!(probe.cached(&old_key), None);
        Ok(())
    }
}
