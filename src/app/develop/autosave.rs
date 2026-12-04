//! Autosave writes on a thread of its own, with its own catalog connection:
//! a catalog commit waits for the disk (fsync), which on a busy disk took long
//! enough to stall the interface mid-edit. Saves before navigation stay
//! synchronous, after waiting for the one in flight.
use crate::app::shell::host::Wake;
use crate::{
    catalog::{Catalog, CatalogLocation, PhotoId},
    edit_session::{Saving, save_state::SaveTicket},
    export_settings::ExportOptions,
    storage::Identity,
};
use std::{
    panic::{self, AssertUnwindSafe},
    path::PathBuf,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError},
    time::Instant,
};

/// An edit to write, as it was when the save started.
pub(in crate::app) struct Job {
    pub to: Target,
    pub edit: Saving,
    /// The photo's own export options, written in the same transaction.
    pub export: ExportOptions,
}
/// Where an edit is written: the catalog photo it belongs to.
pub(in crate::app) struct Target {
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
pub(in crate::app) enum Completion {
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

/// Writes one job, reusing the catalog connection between jobs.
type Write = fn(&mut Option<Catalog>, &Job) -> anyhow::Result<CatalogLocation>;

/// The saver thread's two ends, held while it runs.
struct Worker {
    jobs: Sender<Job>,
    completions: Receiver<Completion>,
    /// None in tests that stand in for a worker.
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Where the saver thread is. A job is in flight only on a running saver.
#[derive(Default)]
enum Saver {
    /// No thread: none started yet, or the last one was lost or closed. The
    /// next [`Autosave::submit`] starts one.
    #[default]
    Stopped,
    /// Running, with nothing to save.
    Idle(Worker),
    /// Running, writing the job submitted last; its [`Completion`] is still
    /// to be received.
    Saving(Worker),
}

pub(in crate::app) struct Autosave {
    saver: Saver,
    /// The catalog and photo of the last job submitted, until
    /// [`Self::take_written`] takes them.
    written: Option<(CatalogLocation, PhotoId)>,
    /// The ticket of the save submitted last, until [`Self::take_ticket`]
    /// takes it with its completion.
    ticket: Option<SaveTicket>,
    write: Write,
}
impl Default for Autosave {
    fn default() -> Self {
        Self {
            saver: Saver::Stopped,
            written: None,
            ticket: None,
            write: save,
        }
    }
}
impl Autosave {
    /// Starts saving `job`, or hands it back if the saver cannot run.
    pub(crate) fn submit(&mut self, job: Job, wake: &Wake) -> Result<(), Box<Job>> {
        let worker = match std::mem::take(&mut self.saver) {
            Saver::Idle(worker) => worker,
            Saver::Stopped => {
                let (jobs, rx) = mpsc::channel();
                let (tx, completions) = mpsc::channel();
                let wake = wake.clone();
                let write = self.write;
                let spawned = std::thread::Builder::new()
                    .name("autosave".into())
                    .spawn(move || run(rx, tx, wake, write));
                let Ok(thread) = spawned else {
                    return Err(Box::new(job));
                };
                Worker {
                    jobs,
                    completions,
                    thread: Some(thread),
                }
            }
            Saver::Saving(worker) => {
                debug_assert!(false, "a save is already in flight");
                self.saver = Saver::Saving(worker);
                return Err(Box::new(job));
            }
        };
        let written = (job.to.catalog.clone(), job.to.photo);
        let ticket = job.edit.ticket;
        if let Err(mpsc::SendError(job)) = worker.jobs.send(job) {
            // The thread is gone: the saver stays stopped.
            return Err(Box::new(job));
        }
        self.written = Some(written);
        self.ticket = Some(ticket);
        self.saver = Saver::Saving(worker);
        Ok(())
    }
    pub(crate) fn busy(&self) -> bool {
        matches!(self.saver, Saver::Saving(_))
    }
    /// The catalog and photo of the save that finished last, once: a save
    /// that failed or whose worker was lost may have written it too.
    pub(in crate::app) fn take_written(&mut self) -> Option<(CatalogLocation, PhotoId)> {
        self.written.take()
    }
    /// The ticket of the save that finished last, once, for the edit session
    /// to tell whether its result still counts.
    pub(in crate::app) fn take_ticket(&mut self) -> Option<SaveTicket> {
        self.ticket.take()
    }
    /// Drops the saver's channels at exit: it ends once the save in flight, if any,
    /// is written, and is then waited for.
    pub(in crate::app) fn close(&mut self) -> crate::app::task::Stopping {
        let thread = match std::mem::take(&mut self.saver) {
            Saver::Stopped => None,
            Saver::Idle(worker) | Saver::Saving(worker) => worker.thread,
        };
        crate::app::task::Stopping::new(thread)
    }
    /// The finished save, if one finished.
    pub(crate) fn poll(&mut self) -> Option<Completion> {
        self.receive(|completions| match completions.try_recv() {
            Ok(completion) => Some(completion),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Completion::WorkerLost),
        })
    }
    /// The save in flight, once it finishes.
    pub(crate) fn wait(&mut self) -> Option<Completion> {
        self.receive(|completions| Some(completions.recv().unwrap_or(Completion::WorkerLost)))
    }
    /// The save in flight, if it finishes before `until`; still [`busy`](Self::busy)
    /// if it does not.
    pub(crate) fn wait_until(&mut self, until: Instant) -> Option<Completion> {
        self.receive(|completions| {
            match completions.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(completion) => Some(completion),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => Some(Completion::WorkerLost),
            }
        })
    }
    /// The save in flight's completion, as `get` reads it; `None` while it is
    /// still running, or when nothing is in flight. A lost thread leaves the saver
    /// stopped.
    fn receive(
        &mut self,
        get: impl FnOnce(&Receiver<Completion>) -> Option<Completion>,
    ) -> Option<Completion> {
        let Saver::Saving(worker) = &self.saver else {
            return None;
        };
        let completion = get(&worker.completions)?;
        self.saver = match std::mem::take(&mut self.saver) {
            Saver::Saving(worker) if !matches!(completion, Completion::WorkerLost) => {
                Saver::Idle(worker)
            }
            _ => Saver::Stopped,
        };
        Some(completion)
    }
}

fn run(jobs: Receiver<Job>, completions: Sender<Completion>, wake: Wake, write: Write) {
    let mut catalog = None;
    for job in jobs {
        let saved = panic::catch_unwind(AssertUnwindSafe(|| write(&mut catalog, &job)));
        let completion = match saved {
            Ok(Ok(path)) => Completion::Saved(path),
            Ok(Err(e)) => Completion::Failed(e.to_string()),
            Err(_) => {
                // The connection may be mid-transaction; the next job reopens it.
                catalog = None;
                Completion::Failed("Saving stopped unexpectedly".into())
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

#[cfg(test)]
impl Autosave {
    /// An autosave whose saves take a minute, as on a stalled network share.
    pub(in crate::app) fn stalled() -> Self {
        fn stall(_: &mut Option<Catalog>, job: &Job) -> anyhow::Result<CatalogLocation> {
            std::thread::sleep(std::time::Duration::from_secs(60));
            Ok(job.to.catalog.clone())
        }
        Self {
            write: stall,
            ..Self::default()
        }
    }
    /// An autosave whose saver thread is gone without a word: the next submit
    /// is handed back.
    pub(in crate::app) fn gone() -> Self {
        let (jobs, _) = mpsc::channel();
        let (_, completions) = mpsc::channel();
        Self {
            saver: Saver::Idle(Worker {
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
    use std::time::Duration;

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
    fn panics_on_photo_one(_: &mut Option<Catalog>, job: &Job) -> anyhow::Result<CatalogLocation> {
        assert_ne!(job.to.photo, PhotoId(1), "save panicked");
        Ok(job.to.catalog.clone())
    }

    fn finish(autosave: &mut Autosave) -> Completion {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(completion) = autosave.poll() {
                return completion;
            }
            assert!(Instant::now() < deadline, "the save never finished");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_panicking_save_fails_and_the_next_save_runs() {
        let ctx = crate::app::shell::host::noop_wake();
        let mut autosave = Autosave {
            write: panics_on_photo_one,
            ..Autosave::default()
        };
        assert!(autosave.submit(job(PhotoId(1)), &ctx).is_ok());
        let completion = finish(&mut autosave);
        assert!(
            matches!(completion, Completion::Failed(_)),
            "{completion:?}"
        );
        assert!(!autosave.busy());

        assert!(autosave.submit(job(PhotoId(2)), &ctx).is_ok());
        let completion = finish(&mut autosave);
        assert!(matches!(completion, Completion::Saved(_)), "{completion:?}");
    }

    #[test]
    fn a_lost_worker_clears_busy_and_is_replaced() {
        let (jobs, _) = mpsc::channel();
        let (_, completions) = mpsc::channel();
        let mut autosave = Autosave {
            saver: Saver::Saving(Worker {
                jobs,
                completions,
                thread: None,
            }),
            written: None,
            ticket: None,
            write: panics_on_photo_one,
        };
        assert!(matches!(autosave.poll(), Some(Completion::WorkerLost)));
        assert!(!autosave.busy());
        assert!(matches!(autosave.saver, Saver::Stopped));

        let ctx = crate::app::shell::host::noop_wake();
        assert!(autosave.submit(job(PhotoId(2)), &ctx).is_ok());
        assert!(matches!(finish(&mut autosave), Completion::Saved(_)));
    }

    #[test]
    fn waiting_on_a_lost_worker_reports_it() {
        let (jobs, _) = mpsc::channel();
        let (_, completions) = mpsc::channel();
        let mut autosave = Autosave {
            saver: Saver::Saving(Worker {
                jobs,
                completions,
                thread: None,
            }),
            written: None,
            ticket: None,
            write: save,
        };
        assert!(matches!(autosave.wait(), Some(Completion::WorkerLost)));
        assert!(!autosave.busy());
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

#[cfg(test)]
#[path = "autosave_editor_tests.rs"]
mod editor_tests;
