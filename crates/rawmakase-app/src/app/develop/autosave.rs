//! Autosave writes on a thread of its own, with its own catalog connection:
//! a catalog commit waits for the disk (fsync) and verifies the photo's file
//! identity, which on a busy disk or network share took long enough to stall
//! the interface mid-edit or when moving between photos. Saves queue in FIFO
//! order so editing and navigation never block on I/O, while failed saves for
//! departed photos stay retained in memory for retry or reopen. Explicit
//! barriers (catalog switch, file operations, export, sync, undo, close) drain
//! every queued save and retry failed ones.
use crate::app::shell::host::Wake;
use crate::{
    catalog::{Catalog, CatalogLocation, PhotoId},
    edit_session::{Saving, save_state::SaveTicket},
    export_settings::ExportOptions,
    storage::Identity,
};
use std::{
    collections::{HashMap, VecDeque},
    panic::{self, AssertUnwindSafe},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    },
    time::{Duration, Instant},
};

/// An edit to write, as it was when the save started.
pub struct Job {
    pub to: Target,
    pub edit: Saving,
    /// The photo's own export options, written in the same transaction.
    pub export: ExportOptions,
}
/// Where an edit is written: the catalog photo it belongs to.
pub struct Target {
    /// The catalog the edit goes to, and the photo in it.
    pub catalog: CatalogLocation,
    pub photo: PhotoId,
    pub raw: PathBuf,
    /// The file as it was when the photo was opened: a file replaced since gets
    /// none of the edit.
    pub source: Identity,
    /// For a photo opened from its editable preview, the original's identity
    /// the catalog recorded for the copy, which stands in for `raw` while
    /// nothing is there ([`crate::edits::Original`]); `None` for every other photo.
    pub recorded: Option<Identity>,
}
/// How a background save ended.
#[derive(Debug)]
pub(crate) enum Completion {
    /// Written to the catalog at this path.
    Saved(CatalogLocation),
    /// The save failed, or panicked; the saver keeps running.
    Failed(String),
    /// The saver thread is gone without reporting. The next save starts a new one.
    WorkerLost,
}
impl Completion {
    /// Where the edit was saved, or the error to show.
    pub(crate) fn into_result(self) -> Result<CatalogLocation, String> {
        match self {
            Self::Saved(path) => Ok(path),
            Self::Failed(error) => Err(error),
            Self::WorkerLost => Err("The autosave thread stopped".into()),
        }
    }
}

/// One finished background save, carrying the job that produced it.
pub(crate) struct Finished {
    pub(crate) job: Arc<Job>,
    pub(crate) completion: Completion,
    pub(crate) attempts: u32,
    pub(crate) abandoned: bool,
    pub(crate) banner: Option<String>,
}

/// A background save for a photo no longer open in Develop that failed and is
/// kept in memory for retry, flush or reopen.
pub(crate) struct FailedSave {
    pub(crate) job: Arc<Job>,
    pub(crate) error: String,
    pub(crate) banner: String,
    pub(crate) retry_after: Instant,
    pub(crate) attempts: u32,
}

/// Custom writer hook used by tests to stall, gate or inject failures.
#[cfg(any(test, feature = "test-support"))]
type WriteHook =
    Arc<dyn Fn(&mut Option<Catalog>, &Job) -> anyhow::Result<CatalogLocation> + Send + Sync>;

/// Writes one job, reusing the catalog connection between jobs.
#[derive(Clone, Default)]
enum Writer {
    #[default]
    Live,
    #[cfg(any(test, feature = "test-support"))]
    Custom(WriteHook),
}
impl Writer {
    fn write(&self, catalog: &mut Option<Catalog>, job: &Job) -> anyhow::Result<CatalogLocation> {
        match self {
            Self::Live => save(catalog, job),
            #[cfg(any(test, feature = "test-support"))]
            Self::Custom(f) => f(catalog, job),
        }
    }
}

struct InFlight {
    job: Arc<Job>,
    attempts: u32,
    abandoned: bool,
    banner: Option<String>,
    /// Shared with the worker thread: set when abandoned/discarded so queued
    /// jobs not yet started are skipped without writing to the catalog.
    cancelled: Arc<AtomicBool>,
}

/// The saver thread's two ends, held while it runs.
struct Worker {
    jobs: Sender<(Arc<Job>, Arc<AtomicBool>)>,
    completions: Receiver<Completion>,
    /// None in tests that stand in for a worker.
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Where the saver thread is.
#[derive(Default)]
enum Saver {
    /// No thread: none started yet, or the last one was lost or closed. The
    /// next [`Autosave::submit`] starts one.
    #[default]
    Stopped,
    /// Running; `in_flight` tracks the jobs sent to it in FIFO order.
    Running(Worker),
}

pub struct Autosave {
    saver: Saver,
    /// Jobs sent to the saver thread whose [`Completion`] has not yet been
    /// received, in strict FIFO order.
    in_flight: VecDeque<InFlight>,
    /// Failed saves for photos no longer open in Develop, keyed by catalog and
    /// photo so edits are never silently dropped and can be retried or restored
    /// when the photo reopens.
    failed: HashMap<(CatalogLocation, PhotoId), FailedSave>,
    write: Writer,
}
impl Default for Autosave {
    fn default() -> Self {
        Self {
            saver: Saver::Stopped,
            in_flight: VecDeque::new(),
            failed: HashMap::new(),
            write: Writer::Live,
        }
    }
}

fn retry_delay(attempts: u32) -> Duration {
    match attempts {
        0 | 1 => Duration::from_secs(2),
        2 => Duration::from_secs(4),
        3 => Duration::from_secs(8),
        4 => Duration::from_secs(16),
        _ => Duration::from_secs(30),
    }
}

impl Autosave {
    /// Queues `job` for background saving in FIFO order, or hands it back if
    /// the saver thread cannot accept it.
    pub(crate) fn submit(&mut self, job: Job, wake: &Wake) -> Result<(), Box<Job>> {
        self.submit_inner(Arc::new(job), 0, None, wake)
            .map_err(|arc| {
                Box::new(
                    Arc::try_unwrap(arc)
                        .ok()
                        .expect("a failed send holds the sole reference to its job"),
                )
            })
    }

    /// Re-queues a previously failed `job` with its prior `attempts` count and
    /// active Save banner text.
    pub(crate) fn submit_retry(
        &mut self,
        job: Arc<Job>,
        attempts: u32,
        banner: String,
        wake: &Wake,
    ) -> Result<(), Arc<Job>> {
        self.submit_inner(job, attempts, Some(banner), wake)
    }

    fn submit_inner(
        &mut self,
        job: Arc<Job>,
        attempts: u32,
        banner: Option<String>,
        wake: &Wake,
    ) -> Result<(), Arc<Job>> {
        if matches!(self.saver, Saver::Stopped) {
            if !self.in_flight.is_empty() {
                // Entries from a lost worker remain; the caller must drain
                // them before a new worker's completions share the FIFO queue.
                return Err(job);
            }
            let (jobs, rx) = mpsc::channel();
            let (tx, completions) = mpsc::channel();
            let wake = wake.clone();
            let write = self.write.clone();
            let spawned = std::thread::Builder::new()
                .name("autosave".into())
                .spawn(move || run(rx, tx, wake, write));
            let Ok(thread) = spawned else {
                return Err(job);
            };
            self.saver = Saver::Running(Worker {
                jobs,
                completions,
                thread: Some(thread),
            });
        }
        let Saver::Running(worker) = &self.saver else {
            unreachable!("started above");
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        if worker
            .jobs
            .send((Arc::clone(&job), Arc::clone(&cancelled)))
            .is_err()
        {
            // If no earlier jobs still need their completions drained, mark the
            // saver stopped right away so a second submit starts a fresh one.
            if self.in_flight.is_empty() {
                self.saver = Saver::Stopped;
            }
            return Err(job);
        }
        let failed_banner = self
            .failed
            .remove(&(job.to.catalog.clone(), job.to.photo))
            .map(|failed| failed.banner);
        let banner = banner.or(failed_banner).or_else(|| {
            self.in_flight
                .iter_mut()
                .rev()
                .find(|entry| {
                    !entry.abandoned
                        && entry.job.to.catalog == job.to.catalog
                        && entry.job.to.photo == job.to.photo
                })
                .and_then(|entry| entry.banner.take())
        });
        self.in_flight.push_back(InFlight {
            job,
            attempts,
            abandoned: false,
            banner,
            cancelled,
        });
        Ok(())
    }

    /// Whether any non-abandoned background save is currently running or queued
    /// on the worker.
    pub fn busy(&self) -> bool {
        self.in_flight.iter().any(|entry| !entry.abandoned)
    }

    /// Whether any departed photo has a failed save retained in memory.
    pub fn has_failed(&self) -> bool {
        !self.failed.is_empty()
    }

    /// Abandons all unsaved background saves (in-flight and failed-retained),
    /// for Close without saving. In-flight jobs remain tracked internally so
    /// channel framing stays aligned until the worker ends, but no longer block
    /// closing or report failures.
    pub fn abandon_unsaved(&mut self) {
        self.failed.clear();
        for entry in &mut self.in_flight {
            entry.abandoned = true;
            entry.cancelled.store(true, Ordering::Release);
        }
    }

    /// Whether `ticket` is still in flight on the autosave worker.
    pub(crate) fn has_in_flight_ticket(&self, ticket: SaveTicket) -> bool {
        self.in_flight
            .iter()
            .any(|entry| !entry.abandoned && entry.job.edit.ticket == ticket)
    }

    /// Whether any save for `(catalog, photo)` is currently queued or running.
    pub(crate) fn has_in_flight_for(&self, catalog: &CatalogLocation, photo: PhotoId) -> bool {
        self.in_flight.iter().any(|entry| {
            !entry.abandoned && entry.job.to.catalog == *catalog && entry.job.to.photo == photo
        })
    }

    /// Whether `(catalog, photo)` has an in-flight, queued or failed-retained save.
    pub(crate) fn has_unsaved_for(&self, catalog: &CatalogLocation, photo: PhotoId) -> bool {
        self.has_in_flight_for(catalog, photo)
            || self.failed.contains_key(&(catalog.clone(), photo))
    }

    /// All photos in `catalog` that currently have a non-abandoned in-flight,
    /// queued, or retained-failed save.
    pub(crate) fn unsaved_photos_for(
        &self,
        catalog: &CatalogLocation,
    ) -> std::collections::HashSet<PhotoId> {
        let mut ids: std::collections::HashSet<PhotoId> = self
            .in_flight
            .iter()
            .filter(|entry| !entry.abandoned && entry.job.to.catalog == *catalog)
            .map(|entry| entry.job.to.photo)
            .collect();
        ids.extend(
            self.failed
                .keys()
                .filter(|(cat, _)| cat == catalog)
                .map(|(_, photo)| *photo),
        );
        ids
    }

    /// The newest unsaved job for `(catalog, photo)` — in-flight/queued first,
    /// else a failed save retained after leaving the photo — alongside its
    /// failure error when retained as failed.
    pub(crate) fn pending_for(
        &self,
        catalog: &CatalogLocation,
        photo: PhotoId,
    ) -> Option<(&Arc<Job>, Option<&str>)> {
        if let Some(entry) = self.in_flight.iter().rev().find(|entry| {
            !entry.abandoned && entry.job.to.catalog == *catalog && entry.job.to.photo == photo
        }) {
            return Some((&entry.job, None));
        }
        self.failed
            .get(&(catalog.clone(), photo))
            .map(|failed| (&failed.job, Some(failed.error.as_str())))
    }

    /// Retains a failed background save for a departed photo so it can be
    /// retried, flushed or restored if the photo reopens.
    pub(crate) fn record_failed(
        &mut self,
        job: Arc<Job>,
        error: String,
        banner: String,
        attempts: u32,
        now: Instant,
    ) {
        let key = (job.to.catalog.clone(), job.to.photo);
        let delay = retry_delay(attempts);
        self.failed.insert(
            key,
            FailedSave {
                job,
                error,
                banner,
                retry_after: now + delay,
                attempts,
            },
        );
    }

    /// Removes any failed save retained for `(catalog, photo)`, returning its
    /// posted Save banner text if one was recorded.
    pub(crate) fn clear_failed(
        &mut self,
        catalog: &CatalogLocation,
        photo: PhotoId,
    ) -> Option<String> {
        self.failed
            .remove(&(catalog.clone(), photo))
            .map(|failed| failed.banner)
    }

    /// Whether any remaining failed save (or non-abandoned retry in flight)
    /// still owns `banner`.
    pub(crate) fn has_failed_banner(&self, banner: &str) -> bool {
        self.failed.values().any(|failed| failed.banner == banner)
            || self
                .in_flight
                .iter()
                .any(|entry| !entry.abandoned && entry.banner.as_deref() == Some(banner))
    }

    /// Abandons any in-flight saves and removes any failed save retained for
    /// `(catalog, photo)`, returning the discarded photo's posted Save banner
    /// text (if any) so callers can retire it cleanly. Abandoned in-flight
    /// entries stay in the queue so channel framing remains aligned, but no
    /// longer block or report results.
    pub(crate) fn discard_for(
        &mut self,
        catalog: &CatalogLocation,
        photo: PhotoId,
    ) -> Option<String> {
        let mut banner = self
            .failed
            .remove(&(catalog.clone(), photo))
            .map(|failed| failed.banner);
        for entry in &mut self.in_flight {
            if entry.job.to.catalog == *catalog && entry.job.to.photo == photo {
                if banner.is_none() {
                    banner = entry.banner.take();
                } else {
                    entry.banner = None;
                }
                entry.abandoned = true;
                entry.cancelled.store(true, Ordering::Release);
            }
        }
        banner
    }

    /// Takes failed saves in `catalog` whose retry delay has elapsed at `now`
    /// and that do not already have a newer save in flight.
    pub(crate) fn take_due_failed(
        &mut self,
        catalog: &CatalogLocation,
        now: Instant,
    ) -> Vec<FailedSave> {
        let mut due_keys: Vec<(CatalogLocation, PhotoId)> = self
            .failed
            .iter()
            .filter(|((cat, photo), failed)| {
                cat == catalog && now >= failed.retry_after && !self.has_in_flight_for(cat, *photo)
            })
            .map(|(key, _)| key.clone())
            .collect();
        due_keys.sort_by_key(|(_, photo)| photo.0);
        due_keys
            .into_iter()
            .filter_map(|key| self.failed.remove(&key))
            .collect()
    }

    /// Takes every failed save retained for `catalog`, sorted by photo id.
    pub(crate) fn take_all_failed(&mut self, catalog: &CatalogLocation) -> Vec<FailedSave> {
        self.take_failed_matching(catalog, |_| true)
    }

    /// Whether `catalog` has any retained failed save matching `include`.
    pub(crate) fn has_failed_matching(
        &self,
        catalog: &CatalogLocation,
        mut include: impl FnMut(PhotoId) -> bool,
    ) -> bool {
        self.failed
            .keys()
            .any(|(cat, photo)| cat == catalog && include(*photo))
    }

    /// Takes the next (lowest `PhotoId`) failed save retained for `catalog`
    /// whose photo matches `include`, leaving all other entries untouched.
    pub(crate) fn take_next_failed_matching(
        &mut self,
        catalog: &CatalogLocation,
        mut include: impl FnMut(PhotoId) -> bool,
    ) -> Option<FailedSave> {
        let key = self
            .failed
            .keys()
            .filter(|(cat, photo)| cat == catalog && include(*photo))
            .min_by_key(|(_, photo)| photo.0)
            .cloned()?;
        self.failed.remove(&key)
    }

    /// Takes failed saves retained for `catalog` whose photo matches `include`,
    /// sorted by photo id.
    pub(crate) fn take_failed_matching(
        &mut self,
        catalog: &CatalogLocation,
        mut include: impl FnMut(PhotoId) -> bool,
    ) -> Vec<FailedSave> {
        let mut keys: Vec<(CatalogLocation, PhotoId)> = self
            .failed
            .keys()
            .filter(|(cat, photo)| cat == catalog && include(*photo))
            .cloned()
            .collect();
        keys.sort_by_key(|(_, photo)| photo.0);
        keys.into_iter()
            .filter_map(|key| self.failed.remove(&key))
            .collect()
    }

    /// How long until the earliest failed save in `catalog` is due to retry at `now`.
    pub(crate) fn next_failed_due_in(
        &self,
        catalog: &CatalogLocation,
        now: Instant,
    ) -> Option<Duration> {
        self.failed
            .iter()
            .filter(|((cat, photo), _)| cat == catalog && !self.has_in_flight_for(cat, *photo))
            .filter_map(|(_, failed)| failed.retry_after.checked_duration_since(now))
            .filter(|left| !left.is_zero())
            .min()
    }

    /// Reconciles failed-retained saves for `catalog` after a catalog reload
    /// (Relink or Folder Sync): drops entries whose photo was removed (returning
    /// their Save banners), and updates `to.raw` (resetting retry backoff to
    /// `now`) for moved photos so they save at their new path immediately.
    pub(crate) fn reconcile_catalog(
        &mut self,
        catalog: &CatalogLocation,
        mut path_of: impl FnMut(PhotoId) -> Option<PathBuf>,
        now: Instant,
    ) -> Vec<String> {
        let keys: Vec<(CatalogLocation, PhotoId)> = self
            .failed
            .keys()
            .filter(|(cat, _)| cat == catalog)
            .cloned()
            .collect();
        let mut removed_banners = Vec::new();
        for key in keys {
            match path_of(key.1) {
                None => {
                    if let Some(failed) = self.failed.remove(&key) {
                        removed_banners.push(failed.banner);
                    }
                }
                Some(new_path) => {
                    if let Some(entry) = self.failed.get_mut(&key)
                        && entry.job.to.raw != new_path
                        && let Some(job) = Arc::get_mut(&mut entry.job)
                    {
                        job.to.raw = new_path;
                        entry.retry_after = now;
                        entry.attempts = 0;
                    }
                }
            }
        }
        removed_banners
    }

    /// Drops failed saves and abandons any still-in-flight saves belonging to
    /// catalogs other than `keep`, returning how many failed saves were dropped.
    pub(crate) fn drop_other_catalogs(&mut self, keep: &CatalogLocation) -> usize {
        let before = self.failed.len();
        self.failed.retain(|(cat, _), _| cat == keep);
        let dropped = before - self.failed.len();
        for entry in &mut self.in_flight {
            if entry.job.to.catalog != *keep {
                entry.abandoned = true;
                entry.cancelled.store(true, Ordering::Release);
            }
        }
        dropped
    }

    /// Drops the saver's channels at exit: it ends once the saves in flight,
    /// if any, are written, and is then waited for.
    pub fn close(&mut self) -> crate::app::task::lifecycle::Stopping {
        let thread = match std::mem::take(&mut self.saver) {
            Saver::Stopped => None,
            Saver::Running(worker) => worker.thread,
        };
        crate::app::task::lifecycle::Stopping::new(thread)
    }

    /// The next finished save, if one finished.
    pub(crate) fn poll(&mut self) -> Option<Finished> {
        self.receive(|completions| match completions.try_recv() {
            Ok(completion) => Some(completion),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Completion::WorkerLost),
        })
    }

    /// The next save in flight, once it finishes.
    pub(crate) fn wait(&mut self) -> Option<Finished> {
        self.receive(|completions| Some(completions.recv().unwrap_or(Completion::WorkerLost)))
    }

    /// The next save in flight, if it finishes before `until`; still
    /// [`busy`](Self::busy) if it does not.
    pub(crate) fn wait_until(&mut self, until: Instant) -> Option<Finished> {
        self.receive(|completions| {
            match completions.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(completion) => Some(completion),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => Some(Completion::WorkerLost),
            }
        })
    }

    /// The oldest in-flight save's completion, as `get` reads it; `None` while
    /// it is still running, or when nothing is in flight. A lost thread marks
    /// the saver stopped and reports `WorkerLost` for each remaining in-flight
    /// job as it is drained.
    fn receive(
        &mut self,
        get: impl FnOnce(&Receiver<Completion>) -> Option<Completion>,
    ) -> Option<Finished> {
        if self.in_flight.is_empty() {
            return None;
        }
        let completion = match &self.saver {
            Saver::Running(worker) => get(&worker.completions)?,
            Saver::Stopped => Completion::WorkerLost,
        };
        let entry = self.in_flight.pop_front().expect("checked non-empty");
        if matches!(completion, Completion::WorkerLost) {
            self.saver = Saver::Stopped;
        }
        Some(Finished {
            job: entry.job,
            completion,
            attempts: entry.attempts,
            abandoned: entry.abandoned,
            banner: entry.banner,
        })
    }
}

fn run(
    jobs: Receiver<(Arc<Job>, Arc<AtomicBool>)>,
    completions: Sender<Completion>,
    wake: Wake,
    write: Writer,
) {
    let mut catalog = None;
    for (job, cancelled) in jobs {
        let completion = if cancelled.load(Ordering::Acquire) {
            drop(job);
            Completion::Failed("cancelled".into())
        } else {
            let saved = panic::catch_unwind(AssertUnwindSafe(|| write.write(&mut catalog, &job)));
            // Release the worker's `Arc<Job>` before notifying the UI thread so
            // `Arc::get_mut` on a retained failed save never races with worker drop.
            drop(job);
            match saved {
                Ok(Ok(path)) => Completion::Saved(path),
                Ok(Err(e)) => Completion::Failed(e.to_string()),
                Err(_) => {
                    // The connection may be mid-transaction; the next job reopens it.
                    catalog = None;
                    Completion::Failed("Saving stopped unexpectedly".into())
                }
            }
        };
        if completions.send(completion).is_err() {
            return;
        }
        wake();
    }
}

/// Keeps the catalog open between saves.
fn save(catalog: &mut Option<Catalog>, job: &Job) -> anyhow::Result<CatalogLocation> {
    let (to, edit) = (&job.to, &job.edit);
    let location = &to.catalog;
    if catalog
        .as_ref()
        .is_none_or(|c: &Catalog| c.location() != location)
    {
        *catalog = None;
        *catalog = Some(crate::catalog_environment::catalogs().open(location)?);
    }
    let c = catalog.as_mut().expect("opened above");
    let original = crate::edits::Original {
        path: &to.raw,
        recorded: to.recorded.as_ref(),
    };
    c.save_edit(
        to.photo,
        original,
        &to.source,
        &edit.recipe,
        &job.export,
        edit.history_update(),
    )?;
    Ok(location.clone())
}

#[cfg(any(test, feature = "test-support"))]
impl Autosave {
    /// An autosave whose saves take a minute, as on a stalled network share.
    pub fn stalled() -> Self {
        Self {
            write: Writer::Custom(Arc::new(|_, job| {
                std::thread::sleep(Duration::from_secs(60));
                Ok(job.to.catalog.clone())
            })),
            ..Self::default()
        }
    }

    /// An autosave that runs a custom writer closure, for unit tests.
    #[cfg(test)]
    pub(crate) fn with_writer(
        f: impl Fn(&mut Option<Catalog>, &Job) -> anyhow::Result<CatalogLocation>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            write: Writer::Custom(Arc::new(f)),
            ..Self::default()
        }
    }

    /// An autosave that waits until `gate` becomes `true` before running the
    /// real catalog save, for deterministic concurrency tests.
    pub fn gated(gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>) -> Self {
        Self {
            write: Writer::Custom(Arc::new(move |catalog, job| {
                let (lock, cvar) = &*gate;
                let mut open = lock.lock().unwrap();
                while !*open {
                    open = cvar.wait(open).unwrap();
                }
                drop(open);
                save(catalog, job)
            })),
            ..Self::default()
        }
    }

    /// An autosave whose saver thread is gone without a word: the next submit
    /// is handed back.
    pub fn gone() -> Self {
        let (jobs, _) = mpsc::channel();
        let (_, completions) = mpsc::channel();
        Self {
            saver: Saver::Running(Worker {
                jobs,
                completions,
                thread: None,
            }),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(photo: PhotoId) -> Job {
        Job {
            to: Target {
                catalog: CatalogLocation::File("test.rawmakase".into()),
                photo,
                raw: PathBuf::from("image.ARW"),
                source: Identity {
                    size: 0,
                    modified_ns: 0,
                    prefix_hash: String::new(),
                },
                recorded: None,
            },
            edit: {
                let mut session = crate::edit_session::EditSession::default();
                session.change(None, |r| r.exposure = 1.);
                session.begin_save().expect("an edit to save")
            },
            export: Default::default(),
        }
    }

    /// Panics on photo 1 and saves every other photo.
    fn panics_on_photo_one() -> Writer {
        Writer::Custom(Arc::new(|_, job| {
            assert_ne!(job.to.photo, PhotoId(1), "save panicked");
            Ok(job.to.catalog.clone())
        }))
    }

    fn finish(autosave: &mut Autosave) -> Finished {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(finished) = autosave.poll() {
                return finished;
            }
            assert!(Instant::now() < deadline, "the save never finished");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_panicking_save_fails_and_the_next_save_runs() {
        let ctx = crate::app::shell::host::noop_wake();
        let mut autosave = Autosave {
            write: panics_on_photo_one(),
            ..Autosave::default()
        };
        assert!(autosave.submit(job(PhotoId(1)), &ctx).is_ok());
        assert!(autosave.submit(job(PhotoId(2)), &ctx).is_ok());
        let first = finish(&mut autosave);
        assert_eq!(first.job.to.photo, PhotoId(1));
        assert!(
            matches!(first.completion, Completion::Failed(_)),
            "{:?}",
            first.completion
        );
        assert!(autosave.busy(), "second queued save is still in flight");

        let second = finish(&mut autosave);
        assert_eq!(second.job.to.photo, PhotoId(2));
        assert!(
            matches!(second.completion, Completion::Saved(_)),
            "{:?}",
            second.completion
        );
        assert!(!autosave.busy());
    }

    #[test]
    fn multiple_queued_saves_finish_in_fifo_order() {
        let ctx = crate::app::shell::host::noop_wake();
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = Arc::clone(&order);
        let mut autosave = Autosave {
            write: Writer::Custom(Arc::new(move |_, job| {
                recorded.lock().unwrap().push(job.to.photo);
                Ok(job.to.catalog.clone())
            })),
            ..Autosave::default()
        };
        for id in [PhotoId(10), PhotoId(20), PhotoId(30)] {
            assert!(autosave.submit(job(id), &ctx).is_ok());
        }
        assert!(autosave.busy());
        let mut finished = Vec::new();
        while autosave.busy() {
            let f = finish(&mut autosave);
            assert!(matches!(f.completion, Completion::Saved(_)));
            finished.push(f.job.to.photo);
        }
        assert_eq!(finished, vec![PhotoId(10), PhotoId(20), PhotoId(30)]);
        assert_eq!(
            *order.lock().unwrap(),
            vec![PhotoId(10), PhotoId(20), PhotoId(30)]
        );
    }

    #[test]
    fn a_lost_worker_reports_every_in_flight_job_clears_busy_and_is_replaced() {
        let (jobs, _) = mpsc::channel();
        let (_, completions) = mpsc::channel();
        let mut autosave = Autosave {
            saver: Saver::Running(Worker {
                jobs,
                completions,
                thread: None,
            }),
            in_flight: VecDeque::from([
                InFlight {
                    job: Arc::new(job(PhotoId(1))),
                    attempts: 0,
                    abandoned: false,
                    banner: None,
                    cancelled: Arc::new(AtomicBool::new(false)),
                },
                InFlight {
                    job: Arc::new(job(PhotoId(2))),
                    attempts: 0,
                    abandoned: false,
                    banner: None,
                    cancelled: Arc::new(AtomicBool::new(false)),
                },
            ]),
            failed: HashMap::new(),
            write: panics_on_photo_one(),
        };
        let first = autosave.poll().expect("first lost job");
        assert_eq!(first.job.to.photo, PhotoId(1));
        assert!(matches!(first.completion, Completion::WorkerLost));
        assert!(matches!(autosave.saver, Saver::Stopped));
        assert!(
            autosave.busy(),
            "second in-flight job still needs reporting"
        );

        let second = autosave.poll().expect("second lost job");
        assert_eq!(second.job.to.photo, PhotoId(2));
        assert!(matches!(second.completion, Completion::WorkerLost));
        assert!(!autosave.busy());

        let ctx = crate::app::shell::host::noop_wake();
        assert!(autosave.submit(job(PhotoId(3)), &ctx).is_ok());
        assert!(matches!(
            finish(&mut autosave).completion,
            Completion::Saved(_)
        ));
    }

    #[test]
    fn waiting_on_a_lost_worker_reports_it() {
        let (jobs, _) = mpsc::channel();
        let (_, completions) = mpsc::channel();
        let mut autosave = Autosave {
            saver: Saver::Running(Worker {
                jobs,
                completions,
                thread: None,
            }),
            in_flight: VecDeque::from([InFlight {
                job: Arc::new(job(PhotoId(1))),
                attempts: 0,
                abandoned: false,
                banner: None,
                cancelled: Arc::new(AtomicBool::new(false)),
            }]),
            failed: HashMap::new(),
            write: Writer::Live,
        };
        assert!(matches!(
            autosave.wait().map(|f| f.completion),
            Some(Completion::WorkerLost)
        ));
        assert!(!autosave.busy());
    }

    #[test]
    fn lost_worker_with_abandoned_tail_drains_before_new_worker_starts() {
        let (jobs, _) = mpsc::channel();
        let (_, completions) = mpsc::channel();
        let mut autosave = Autosave {
            saver: Saver::Running(Worker {
                jobs,
                completions,
                thread: None,
            }),
            in_flight: VecDeque::from([
                InFlight {
                    job: Arc::new(job(PhotoId(1))),
                    attempts: 0,
                    abandoned: false,
                    banner: None,
                    cancelled: Arc::new(AtomicBool::new(false)),
                },
                InFlight {
                    job: Arc::new(job(PhotoId(2))),
                    attempts: 0,
                    abandoned: true,
                    banner: None,
                    cancelled: Arc::new(AtomicBool::new(true)),
                },
            ]),
            failed: HashMap::new(),
            write: panics_on_photo_one(),
        };
        let first = autosave.poll().expect("first lost job");
        assert_eq!(first.job.to.photo, PhotoId(1));
        assert!(matches!(first.completion, Completion::WorkerLost));
        assert!(matches!(autosave.saver, Saver::Stopped));
        assert!(!autosave.busy(), "only the abandoned entry remains");

        // Submitting before draining the abandoned tail must be refused so the
        // new worker's completion cannot be mispaired with the abandoned entry.
        let ctx = crate::app::shell::host::noop_wake();
        let rejected = autosave
            .submit(job(PhotoId(3)), &ctx)
            .expect_err("must drain leftover abandoned entry before spawning replacement worker");

        let second = autosave.poll().expect("abandoned lost job");
        assert_eq!(second.job.to.photo, PhotoId(2));
        assert!(second.abandoned);
        assert!(matches!(second.completion, Completion::WorkerLost));

        // Once drained, submitting starts a fresh worker and returns PhotoId(3)'s completion.
        assert!(autosave.submit(*rejected, &ctx).is_ok());
        let saved = finish(&mut autosave);
        assert_eq!(saved.job.to.photo, PhotoId(3));
        assert!(matches!(saved.completion, Completion::Saved(_)));
    }

    #[test]
    fn abandoned_queued_job_is_skipped_by_worker_without_writing() {
        let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let gate_w = gate.clone();
        let written = Arc::new(std::sync::Mutex::new(Vec::new()));
        let written_w = written.clone();
        let mut autosave = Autosave::with_writer(move |_, job| {
            if job.to.photo == PhotoId(1) {
                let (lock, cvar) = &*gate_w;
                let mut open = lock.lock().unwrap();
                while !*open {
                    open = cvar.wait(open).unwrap();
                }
            }
            written_w.lock().unwrap().push(job.to.photo);
            Ok(job.to.catalog.clone())
        });
        let ctx = crate::app::shell::host::noop_wake();
        assert!(autosave.submit(job(PhotoId(1)), &ctx).is_ok());
        assert!(autosave.submit(job(PhotoId(2)), &ctx).is_ok());
        // Abandon while PhotoId(1) is blocked on the gate and PhotoId(2) is still queued.
        autosave.abandon_unsaved();
        {
            let (lock, cvar) = &*gate;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        let first = finish(&mut autosave);
        assert!(first.abandoned);
        let second = finish(&mut autosave);
        assert!(second.abandoned);
        assert!(
            !written.lock().unwrap().contains(&PhotoId(2)),
            "queued abandoned job must be skipped without writing"
        );
    }

    #[test]
    fn waiting_for_a_stalled_save_gives_up_at_the_deadline() {
        let ctx = crate::app::shell::host::noop_wake();
        let mut autosave = Autosave::stalled();
        assert!(autosave.submit(job(PhotoId(1)), &ctx).is_ok());
        let started = Instant::now();
        let until = started + Duration::from_millis(50);
        assert!(autosave.wait_until(until).is_none());
        assert!(Instant::now() >= until);
        assert!(started.elapsed() < Duration::from_secs(30));
        assert!(autosave.busy(), "the save is still in flight");
    }
}
