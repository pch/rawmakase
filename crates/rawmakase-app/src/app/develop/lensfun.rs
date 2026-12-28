//! Lensfun's lens database in the app: installing it (from Develop's Lens
//! Corrections, or Preferences), checking for and installing a newer one, and removing
//! it (Preferences). The work is `lensfun_install`'s, on a thread of its own, one job
//! at a time; this keeps its progress and outcome for the panels.
use crate::app::shell::host::Wake;
use crate::app::shell::messages_state::Level;
use crate::app::task::lifecycle::Stopping;
use crate::app::worker::Event;
use crate::camera_data::Metadata;
use crate::lens::lensfun::choice::{frame_size, photo_of};
use crate::lens::lensfun::installed::{self, Manifest};
use crate::lens::lensfun::matching;
use crate::lensfun_install::{self as install, Installed, Progress, Source};
use std::sync::{Arc, Weak, atomic::Ordering, mpsc::Sender};
use std::time::{Duration, Instant};

/// Cached Lensfun matching results for one photo against one installed database,
/// so Develop's inspector does not re-scan and sort the database on every `egui`
/// repaint frame while dragging sliders.
#[derive(Clone)]
struct PhotoMatch {
    /// Usable lens indexes into `installed::Installed::db.lenses` (`matching::choices`,
    /// filtered to `lens.refusal().is_none()`).
    choices: Arc<[usize]>,
    /// Result of [`matching::find`] for the same photo and database.
    outcome: matching::Outcome,
    /// Crop factor reported by [`matching::find`].
    crop: Option<f32>,
}

impl PhotoMatch {
    /// Computes both [`matching::choices`] and [`matching::find`] for `m` in `db`.
    fn compute(db: &installed::Installed, m: &Metadata) -> Self {
        let photo = photo_of(m, frame_size(m));
        let choices: Arc<[usize]> = matching::choices(&db.db, &photo)
            .1
            .into_iter()
            .filter(|&i| db.db.lenses[i].refusal().is_none())
            .collect();
        let found = matching::find(&db.db, &photo);
        Self {
            choices,
            outcome: found.outcome,
            crop: found.crop,
        }
    }
}

/// Owned key matching every field [`photo_of`] reads from [`Metadata`].
#[derive(Clone, PartialEq, Eq)]
struct PhotoKey {
    make: String,
    model: String,
    lens: String,
    focal: u32,
    focal_35mm: u32,
    frame: [u32; 2],
    sensor_crop: Option<u32>,
}

impl PhotoKey {
    fn of(m: &Metadata) -> Self {
        let frame = frame_size(m);
        let photo = photo_of(m, frame);
        Self {
            make: photo.make.to_owned(),
            model: photo.model.to_owned(),
            lens: photo.lens.to_owned(),
            focal: photo.focal.to_bits(),
            focal_35mm: photo.focal_35mm.to_bits(),
            frame: frame.map(f32::to_bits),
            sensor_crop: photo.sensor_crop.map(f32::to_bits),
        }
    }
}

struct CachedMatch {
    db: Weak<installed::Installed>,
    key: PhotoKey,
    matched: PhotoMatch,
}

/// What a job does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    /// Download and install the newest database.
    Install,
    /// Ask Lensfun for its newest database's timestamp.
    Check,
    Remove,
}

/// How a job ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Done {
    Installed(Installed),
    /// Lensfun's newest database's timestamp.
    Checked(i64),
    Removed(bool),
}

struct Running {
    job: Job,
    generation: u64,
    progress: Arc<Progress>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// The installed database and the job under way, if any.
#[derive(Default)]
pub struct Lensfun {
    running: Option<Running>,
    generation: u64,
    /// Lensfun's newest database, as last checked.
    latest: Option<i64>,
    /// Why the last job failed, until the next one starts.
    failed: Option<(Job, String)>,
    /// What the folder held when last looked at: the files decide, not this
    /// process's own jobs (another window, or the CLI, may install or remove).
    seen: std::cell::Cell<Option<(Instant, Option<Manifest>)>>,
    /// The database installed in the context's data folder, which the folder
    /// installs go to follows; none until the app gives it.
    installed: Option<installed::Handle>,
    /// A folder a test sets in place of the context's, and where installs come
    /// from (Lensfun's channel, or a test's archive).
    dir: Option<std::path::PathBuf>,
    source: Option<Source>,
    /// Lens Corrections suggests Lensfun profiles (a preference, on by default).
    pub suggest: bool,
    /// Last photo's Lensfun choices and match result for the installed database.
    cached_match: std::cell::RefCell<Option<CachedMatch>>,
}

impl Job {
    /// What the app is doing, while it does.
    pub fn running_text(self) -> &'static str {
        match self {
            Job::Install => "Installing Lensfun profiles…",
            Job::Check => "Checking for Lensfun updates…",
            Job::Remove => "Removing Lensfun profiles…",
        }
    }
}

impl Lensfun {
    /// Lensfun in the folder `installed` follows, suggesting its profiles when
    /// `suggest` is on.
    pub fn suggesting(suggest: bool, installed: installed::Handle) -> Self {
        Self {
            suggest,
            installed: Some(installed),
            ..Default::default()
        }
    }
    /// The folder Lensfun is installed in: a test's, else the context's; none
    /// without a data folder.
    pub fn dir(&self) -> Option<std::path::PathBuf> {
        self.dir
            .clone()
            .or_else(|| self.installed.as_ref()?.dir().map(Into::into))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn in_folder(dir: std::path::PathBuf, archive: std::path::PathBuf) -> Self {
        Self {
            dir: Some(dir),
            source: Some(Source::File(archive)),
            suggest: true,
            ..Default::default()
        }
    }
    /// The version installed, looked at again after a second.
    pub fn installed(&self) -> Option<Manifest> {
        if let Some((at, m)) = self.seen.take()
            && at.elapsed() < Duration::from_secs(1)
        {
            self.seen.set(Some((at, m.clone())));
            return m;
        }
        let m = self.dir().and_then(|dir| install::current(&dir));
        self.seen.set(Some((Instant::now(), m.clone())));
        m
    }
    /// The installed database, read, for matching and choosing lenses.
    pub fn database(&self) -> Option<Arc<installed::Installed>> {
        match &self.dir {
            None => self.installed.as_ref()?.get(),
            Some(dir) => installed::load(dir).ok().map(Arc::new),
        }
    }
    /// Cached Lensfun usable lens choices, [`matching::Outcome`], and crop factor
    /// for photo `m` against `db`.
    pub fn match_for(
        &self,
        db: &Arc<installed::Installed>,
        m: &Metadata,
    ) -> (Arc<[usize]>, matching::Outcome, Option<f32>) {
        let key = PhotoKey::of(m);
        if let Some(cached) = self.cached_match.borrow().as_ref()
            && cached.db.strong_count() > 0
            && std::ptr::eq(cached.db.as_ptr(), Arc::as_ptr(db))
            && cached.key == key
        {
            return (
                Arc::clone(&cached.matched.choices),
                cached.matched.outcome.clone(),
                cached.matched.crop,
            );
        }
        let matched = PhotoMatch::compute(db, m);
        let result = (
            Arc::clone(&matched.choices),
            matched.outcome.clone(),
            matched.crop,
        );
        *self.cached_match.borrow_mut() = Some(CachedMatch {
            db: Arc::downgrade(db),
            key,
            matched,
        });
        result
    }
    pub fn running(&self) -> Option<Job> {
        self.running.as_ref().map(|r| r.job)
    }
    /// Bytes downloaded and the total, when known.
    pub fn progress(&self) -> Option<(u64, u64)> {
        self.running.as_ref().map(|r| {
            (
                r.progress.done.load(Ordering::Relaxed),
                r.progress.total.load(Ordering::Relaxed),
            )
        })
    }
    /// Why the last job failed, if it did and wasn't cancelled.
    pub fn failure(&self, job: Job) -> Option<&str> {
        self.failed
            .as_ref()
            .filter(|(j, _)| *j == job)
            .map(|(_, e)| e.as_str())
    }
    /// Lensfun's newest database, when checked and newer than the one installed.
    pub fn newer(&self) -> Option<i64> {
        let latest = self.latest?;
        self.installed()
            .is_none_or(|m| m.version < latest)
            .then_some(latest)
    }
    /// Whether the last check found the installed version current.
    pub fn up_to_date(&self) -> bool {
        self.latest
            .is_some_and(|l| self.installed().is_some_and(|m| m.version >= l))
    }
    /// Starts `job`; one at a time.
    pub fn start(&mut self, job: Job, tx: Sender<Event>, wake: Wake) {
        if self.running.is_some() {
            return;
        }
        let Some(dir) = self.dir() else {
            self.failed = Some((
                job,
                "there is no data folder to install Lensfun's profiles in".into(),
            ));
            return;
        };
        self.generation += 1;
        let generation = self.generation;
        let progress = Arc::new(Progress::default());
        let source = self.source.clone().unwrap_or(Source::Lensfun);
        self.failed = None;
        let worker = Arc::clone(&progress);
        let spawned = std::thread::Builder::new()
            .name("lensfun".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match job {
                    Job::Install => install::install(&dir, &source, &worker).map(Done::Installed),
                    Job::Check => match &source {
                        Source::Lensfun => install::latest(&worker).map(Done::Checked),
                        Source::File(_) => Ok(Done::Checked(i64::MAX)),
                    },
                    Job::Remove => install::remove(&dir, &worker).map(Done::Removed),
                }))
                .unwrap_or_else(|_| Err(anyhow::anyhow!("it stopped unexpectedly")));
                let result = result.map_err(|e| {
                    if install::is_cancelled(&e) {
                        Failure::Cancelled
                    } else {
                        Failure::Error(format!("{e:#}"))
                    }
                });
                let _ = tx.send(Event::Lensfun {
                    generation,
                    job,
                    result,
                });
                wake();
            });
        match spawned {
            Ok(thread) => {
                self.running = Some(Running {
                    job,
                    generation,
                    progress,
                    thread: Some(thread),
                })
            }
            Err(e) => self.failed = Some((job, format!("could not start: {e}"))),
        }
    }
    pub fn cancel(&self) {
        if let Some(r) = &self.running {
            r.progress.cancel.store(true, Ordering::Relaxed);
        }
    }
    /// A job's event. One from an earlier job (there is only ever one running) is
    /// ignored. Returns what to say.
    pub fn finished(
        &mut self,
        generation: u64,
        job: Job,
        result: Result<Done, Failure>,
    ) -> Option<(Level, String)> {
        if self
            .running
            .as_ref()
            .is_none_or(|r| r.generation != generation)
        {
            return None;
        }
        self.running = None;
        self.seen.set(None);
        *self.cached_match.borrow_mut() = None;
        Some(match result {
            Ok(Done::Installed(Installed::New(m))) => {
                self.latest = Some(self.latest.unwrap_or(m.version).max(m.version));
                (
                    Level::Done,
                    format!("Lensfun profiles installed ({})", m.date()),
                )
            }
            Ok(Done::Installed(Installed::Current(m))) => {
                self.latest = Some(m.version);
                (
                    Level::Done,
                    format!("Lensfun profiles are up to date ({})", m.date()),
                )
            }
            Ok(Done::Checked(latest)) => {
                self.latest = Some(latest);
                (
                    Level::Note,
                    match self.newer() {
                        Some(_) => "A newer Lensfun database is available".into(),
                        None => "Lensfun profiles are up to date".into(),
                    },
                )
            }
            Ok(Done::Removed(_)) => (
                Level::Done,
                "Lensfun profiles removed; edits keep their corrections".into(),
            ),
            Err(Failure::Cancelled) => (Level::Note, "Cancelled".into()),
            Err(Failure::Error(e)) => {
                let said = match job {
                    Job::Install => format!("Lensfun profiles not installed: {e}"),
                    Job::Check => format!("Could not check for Lensfun updates: {e}"),
                    Job::Remove => format!("Lensfun profiles not removed: {e}"),
                };
                self.failed = Some((job, e));
                (Level::Failure, said)
            }
        })
    }
    /// Cancels the job and hands its thread to the shared shutdown deadline.
    pub fn stop(&mut self) -> Vec<Stopping> {
        self.cancel();
        self.running
            .as_mut()
            .map(|r| Stopping::new(r.thread.take()))
            .into_iter()
            .collect()
    }
}

/// Why a job didn't finish.
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    Cancelled,
    Error(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive(name: &str) -> std::path::PathBuf {
        std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("tests/lensfun")
            .join(name)
    }
    /// Runs `job` and hands back its event, as the window would receive it.
    fn run(l: &mut Lensfun, job: Job) -> (u64, Job, Result<Done, Failure>) {
        let (tx, rx) = std::sync::mpsc::channel();
        l.start(job, tx, crate::app::shell::host::noop_wake());
        assert_eq!(l.running(), Some(job));
        match rx.recv_timeout(Duration::from_secs(30)).unwrap() {
            Event::Lensfun {
                generation,
                job,
                result,
            } => (generation, job, result),
            _ => panic!("another event"),
        }
    }

    /// An install, a failed one and a removal each end the job, whatever happened,
    /// and say so; the installed version is what the folder holds.
    #[test]
    fn every_job_ends_and_clears_busy() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = Lensfun::in_folder(dir.path().to_path_buf(), archive("good.tar.bz2"));
        assert!(l.installed().is_none());
        let (g, job, result) = run(&mut l, Job::Install);
        let (level, said) = l.finished(g, job, result).unwrap();
        assert_eq!(level, Level::Done);
        assert!(said.starts_with("Lensfun profiles installed"), "{said}");
        assert_eq!(l.running(), None);
        assert_eq!(l.installed().unwrap().version, 1_793_180_205);
        assert!(l.database().is_some());
        // A bad archive fails and leaves the version installed.
        l.source = Some(Source::File(archive("symlink.tar.bz2")));
        let (g, job, result) = run(&mut l, Job::Install);
        let (level, said) = l.finished(g, job, result).unwrap();
        assert_eq!(level, Level::Failure, "{said}");
        assert!(said.contains("not installed"), "{said}");
        assert_eq!(l.running(), None);
        assert!(l.failure(Job::Install).is_some());
        assert_eq!(l.installed().unwrap().version, 1_793_180_205);
        let (g, job, result) = run(&mut l, Job::Remove);
        assert!(l.finished(g, job, result).unwrap().1.contains("removed"));
        assert!(l.installed().is_none() && l.failure(Job::Install).is_none());
    }

    /// A completion that isn't the running job's (an earlier generation) changes
    /// nothing; a cancelled job ends quietly.
    #[test]
    fn stale_and_cancelled_completions() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = Lensfun::in_folder(dir.path().to_path_buf(), archive("good.tar.bz2"));
        let (g, job, result) = run(&mut l, Job::Install);
        assert_eq!(l.finished(g - 1, job, result.clone()), None);
        assert!(l.running().is_some());
        assert!(l.finished(g, job, Err(Failure::Cancelled)).is_some());
        assert_eq!(l.running(), None);
        assert_eq!(l.failure(Job::Install), None);
        // Nothing runs: a late event is ignored.
        assert_eq!(l.finished(g, job, result), None);
        // Stopping hands over the thread of the one running, cancelled.
        let (tx, _rx) = std::sync::mpsc::channel();
        l.start(Job::Install, tx, crate::app::shell::host::noop_wake());
        let stopping = l.stop();
        assert_eq!(stopping.len(), 1);
    }

    /// Repeated inspector frames reuse the cached Lensfun match without re-sorting
    /// the database, and invalidate when the photo's camera/lens/frame or the
    /// database `Arc` changes.
    #[test]
    fn photo_match_caches_per_database_and_photo_and_invalidates_on_change() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = Lensfun::in_folder(dir.path().to_path_buf(), archive("good.tar.bz2"));
        let (g, job, result) = run(&mut l, Job::Install);
        assert!(l.finished(g, job, result).is_some());
        let db1 = l.database().expect("installed test database");
        let mut m = Metadata {
            make: "Nikon".into(),
            model: "Z f".into(),
            lens_model: "NIKKOR Z 24-70mm f/4 S".into(),
            focal: 50.,
            width: 6000,
            height: 4000,
            ..Default::default()
        };
        let first = l.match_for(&db1, &m);
        let second = l.match_for(&db1, &m);
        assert!(
            Arc::ptr_eq(&first.0, &second.0),
            "identical (db, photo) must reuse cached choices slice"
        );
        let expected = PhotoMatch::compute(&db1, &m);
        assert_eq!(first.0, expected.choices);
        assert_eq!(first.1, expected.outcome);
        assert_eq!(first.2, expected.crop);
        // Changing a matched metadata field invalidates the cache.
        m.focal = 35.;
        let moved = l.match_for(&db1, &m);
        assert!(
            !Arc::ptr_eq(&first.0, &moved.0),
            "changed focal length must recompute"
        );
        // A newly loaded database Arc invalidates the cache too.
        let db2 = l.database().expect("second load of database");
        let reloaded = l.match_for(&db2, &m);
        assert!(
            !Arc::ptr_eq(&moved.0, &reloaded.0),
            "new database Arc must recompute"
        );
    }
}
