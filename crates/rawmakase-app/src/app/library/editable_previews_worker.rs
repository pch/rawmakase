//! Build Editable Previews and Discard Editable Previews
//! (docs/editable-previews.md): a reduced copy of each chosen RAW, built while
//! its original is online, so that Develop can edit the photo while the original
//! is offline (`Library::develop_from`). Copies are not a cache: once the
//! original is offline one can't be built again, so the catalog keeps a row for
//! each (`catalog::editable_previews`). They are RAWmakase's own files, which
//! this module deletes outright when their row goes.
//!
//! A request captures each item once: the master photo (a virtual copy asks for
//! its master's), its path, the demosaic, the copies folder and the copy the
//! catalog recorded then. The worker reads the original's [`Identity`] before
//! anything else reads the file, builds the copy through the app's one seam to
//! a copy's file
//! ([`CopyFiles::build`](crate::app::worker::editable_preview::CopyFiles::build))
//! under the name the catalog gives that identity, and reads the file again at
//! the end: a build of a file that changed meanwhile is dropped.
//!
//! The worker only writes files. Its result is recorded on the interface's
//! connection, where it is checked first against what the Library holds now: a
//! result is dropped, and its file deleted unless a row names it, when the
//! catalog was switched, the photo was removed, relinked or is no longer a
//! master, or its copy was built again or discarded since the item was
//! captured. So a build never records a row for a photo or catalog it is no
//! longer for, whatever happened while it ran.
//!
//! One photo is built at a time, at the edited previews' [`Pace`], which the
//! workspace sets ([`EditableBuilds::set_pace`]): on every core but one while
//! the Library is in front and nothing else renders, else on two. Both pools
//! are `raw::background_pool`s. A photo is built on the pool of the pace it
//! starts at, so one under way when the pace drops finishes there. Measured
//! on an idle 18-core Mac, the wider pool builds about 4.4 times as fast, and
//! peaks about 1 GB higher beside the grid's renders (#1351). The build never
//! makes the editor busy. It stops between photos and, when the
//! seam allows, inside one when cancelled, and quitting cancels it and waits
//! within the shutdown deadline (docs/shutdown.md): nothing is lost, as the
//! original it was built from is still there to build from again.
//!
//! This is a worker of its own rather than Build Standard-Sized Previews'
//! ([`preview_build_worker`](super::preview_build_worker)), whose thread holds the preview
//! cache and runs its upkeep between builds, and whose queue is keyed by
//! preview kind; it shares that build's [`Progress`] and progress bar.
use super::preview_build_worker::Progress;
use super::previews::edits::{Pace, full_threads};
use crate::app::shell::host::Wake;
use crate::app::worker::editable_preview::{BuildInput, Copies};
use crate::camera_data::Demosaic;
use crate::catalog::{CatalogLocation, EditablePreview, PhotoId};
use crate::storage::Identity;
use anyhow::Context;
use rawmakase_cancel::Cancel;
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
};

/// One photo to build, with what the build reads captured when it was asked for.
#[derive(Clone, Debug)]
pub struct Item {
    pub catalog: CatalogLocation,
    /// The master photo: a virtual copy's request is its master's.
    pub photo: PhotoId,
    /// As the progress report names it.
    pub name: String,
    /// The original's path as the catalog had it: the file read, and the path
    /// the result must still be the photo's for it to be recorded.
    pub path: PathBuf,
    pub demosaic: Demosaic,
    pub decode_cache: crate::decode_cache::DecodeCache,
    /// The catalog's copies folder, where the copy is written.
    pub folder: PathBuf,
    /// The copy the catalog recorded for the photo when it was asked for: a
    /// result is recorded only while it still does, so a copy built or
    /// discarded meanwhile is never replaced by an older request's.
    pub recorded: Option<EditablePreview>,
    /// The discards counted when it was asked for.
    pub discards: u64,
}

/// How building one photo ended.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Written to the copies folder under `file`, of the original as
    /// `original` names it; not recorded yet.
    Built {
        file: String,
        original: Identity,
    },
    /// The copy recorded is of this original already.
    Unchanged,
    Failed(String),
    /// Cancelled: nothing written.
    Cancelled,
}

pub struct Finished {
    pub item: Item,
    pub outcome: Outcome,
}

/// Builds `item`'s copy through `copies`, unless the recorded one is of this
/// original already and opens: a damaged copy, or one whose record this
/// release doesn't know, is built again. A file written and then not wanted (cancelled, or the
/// original changed meanwhile) is deleted, unless the recorded copy names it.
fn build_one(item: &Item, copies: &Copies, cancel: Cancel<'_>) -> Outcome {
    let identity = match Identity::read(&item.path)
        .with_context(|| format!("{} can't be read", item.path.display()))
    {
        Ok(identity) => identity,
        Err(e) => return Outcome::Failed(format!("{e:#}")),
    };
    if let Some(recorded) = &item.recorded
        && !recorded.out_of_date
        && recorded.original.same_photo(&identity)
        && recorded.path_in(&item.folder).is_some_and(|path| {
            copies
                .open(&path, cancel)
                .is_ok_and(|copy| copy.current_version)
        })
    {
        return Outcome::Unchanged;
    }
    let file = crate::catalog::editable_preview_file_name(item.photo, &identity);
    let dest = item.folder.join(&file);
    let unwanted = || {
        if item.recorded.as_ref().is_none_or(|r| r.file != file) {
            let _ = std::fs::remove_file(&dest);
        }
    };
    let input = BuildInput {
        path: &item.path,
        identity: &identity,
        demosaic: item.demosaic,
        decode_cache: &item.decode_cache,
    };
    let built = std::fs::create_dir_all(&item.folder)
        .with_context(|| format!("{} can't be made", item.folder.display()))
        .and_then(|()| copies.build(&input, &dest, cancel));
    if cancel.is_cancelled() {
        if built.is_ok() {
            unwanted();
        }
        return Outcome::Cancelled;
    }
    if let Err(e) = built {
        return Outcome::Failed(format!("{e:#}"));
    }
    // Read again: a build of a file replaced while it ran is of neither.
    if Identity::read(&item.path).ok().as_ref() != Some(&identity) {
        unwanted();
        return Outcome::Failed("its file changed while its editable preview was built".into());
    }
    Outcome::Built {
        file,
        original: identity,
    }
}

#[derive(Default)]
struct State {
    waiting: VecDeque<Item>,
    running: Option<PhotoId>,
    /// The flag the running build stops on; replaced when it is set.
    cancel: Arc<AtomicBool>,
    closed: bool,
    progress: Progress,
    /// Builds finished with a file written that the UI hasn't taken yet, so
    /// not recorded: their files are not orphans.
    unrecorded: usize,
    /// The pace the next photo starts at.
    pace: Pace,
}

impl State {
    /// Queues `items`, each in the place of a waiting request for its photo;
    /// returns how many were added.
    fn enqueue(&mut self, items: Vec<Item>) -> usize {
        if !self.progress.running() {
            self.progress = Progress::default();
        }
        let mut added = 0;
        for item in items {
            match self.waiting.iter_mut().find(|w| w.photo == item.photo) {
                Some(waiting) => *waiting = item,
                None => {
                    self.waiting.push_back(item);
                    added += 1;
                }
            }
        }
        self.progress.total += added;
        added
    }
    /// Stops the build under way and drops those waiting, of `photos` (all of
    /// them when `None`).
    fn drop_builds(&mut self, photos: Option<&[PhotoId]>) {
        let wanted = |photo: &PhotoId| photos.is_none_or(|p| p.contains(photo));
        let before = self.waiting.len();
        self.waiting.retain(|item| !wanted(&item.photo));
        self.progress.total -= before - self.waiting.len();
        if self.running.as_ref().is_some_and(wanted) {
            self.cancel.store(true, Ordering::Relaxed);
            self.cancel = Arc::default();
        }
    }
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// The next photo to build, its cancel flag and the pace it is built at;
    /// `None` once closed.
    fn next(&self) -> Option<(Item, Arc<AtomicBool>, Pace)> {
        let mut state = self.lock();
        loop {
            if state.closed {
                return None;
            }
            if let Some(item) = state.waiting.pop_front() {
                state.running = Some(item.photo);
                return Some((item, state.cancel.clone(), state.pace));
            }
            state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
    fn finish(&self, finished: &Finished) {
        let mut state = self.lock();
        state.running = None;
        state.progress.done += 1;
        if matches!(finished.outcome, Outcome::Built { .. }) {
            state.unrecorded += 1;
        }
        if let Outcome::Failed(why) = &finished.outcome {
            state
                .progress
                .failed
                .push((finished.item.name.clone(), why.clone()));
        }
    }
    fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        state.waiting.clear();
        state.cancel.store(true, Ordering::Relaxed);
        drop(state);
        self.wake.notify_all();
    }
}

/// The build queue and the thread that works through it.
pub struct Builder {
    shared: Arc<Shared>,
    results: Receiver<Finished>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Builder {
    /// Starts the worker, building through `copies` at `pace` until it is set
    /// again; `changed` is called after each photo.
    fn start(copies: Copies, pace: Pace, changed: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                pace,
                ..State::default()
            }),
            wake: Condvar::new(),
        });
        let (tx, results) = mpsc::channel();
        let worker = shared.clone();
        let thread = crate::raw::spawn_background(move || {
            // Both are made once: a pool's threads sleep while it has nothing
            // to do, and end when it is dropped, after the loop.
            let background = crate::raw::background_pool(2, "editable-previews").ok();
            let full = crate::raw::background_pool(full_threads(), "editable-previews-full").ok();
            while let Some((item, cancel, pace)) = worker.next() {
                let pool = match pace {
                    Pace::Full => full.as_ref().or(background.as_ref()),
                    Pace::Background => background.as_ref(),
                };
                let build = || build_one(&item, &copies, Cancel::new(&cancel));
                let caught =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match pool {
                        Some(pool) => pool.install(build),
                        None => build(),
                    }));
                let outcome = caught.unwrap_or_else(|panic| {
                    let message = crate::app::worker::panic_message(&*panic);
                    Outcome::Failed(format!("stopped unexpectedly: {message}"))
                });
                let finished = Finished { item, outcome };
                worker.finish(&finished);
                if tx.send(finished).is_err() {
                    break;
                }
                changed();
            }
        });
        Self {
            shared,
            results,
            thread: Some(thread),
        }
    }
    pub fn submit(&self, items: Vec<Item>) -> usize {
        let added = self.shared.lock().enqueue(items);
        self.shared.wake.notify_one();
        added
    }
    /// Cancel: nothing waiting starts, and the photo being built stops; what
    /// it wrote is dropped.
    pub fn cancel(&self) {
        self.shared.lock().drop_builds(None);
    }
    fn progress(&self) -> Progress {
        self.shared.lock().progress.clone()
    }
    /// A finished report is put away; a running one stays.
    pub fn drop_builds(&self, photos: Option<&[PhotoId]>) {
        self.shared.lock().drop_builds(photos);
    }
    pub fn try_recv(&self) -> Result<Finished, TryRecvError> {
        self.results.try_recv()
    }
    pub fn mark_recorded(&self, count: usize) {
        let mut state = self.shared.lock();
        state.unrecorded = state.unrecorded.saturating_sub(count);
    }
    pub fn dismiss(&self) {
        let mut state = self.shared.lock();
        if !state.progress.running() {
            state.progress = Progress::default();
        }
    }
}

impl Drop for Builder {
    /// Signals the worker; joining is the exit hook's to decide.
    fn drop(&mut self) {
        self.shared.close();
    }
}

/// The editor's editable preview builds.
#[derive(Default)]
pub struct EditableBuilds {
    pub builder: Option<Builder>,
    /// The catalog the queued builds are for; another one cancels them.
    pub catalog: Option<CatalogLocation>,
    /// Discards counted, and the count at each master photo's last one: a
    /// result for a photo discarded after it was asked for is dropped.
    pub discards: u64,
    pub discarded: HashMap<PhotoId, u64>,
    /// The catalog session's generation whose files no row names were last
    /// deleted (`Editor::sweep_editable_previews`).
    ///
    pub swept: Option<u64>,
    /// The pace photos start at, which a worker started later starts at too.
    pace: Pace,
}

impl EditableBuilds {
    pub fn builder(&mut self, copies: &Copies, wake: &Wake) -> &Builder {
        let (copies, wake, pace) = (copies.clone(), wake.clone(), self.pace);
        self.builder
            .get_or_insert_with(|| Builder::start(copies, pace, move || wake()))
    }
    /// The pace photos start at from now on: the edited previews'
    /// ([`AppCore::core_preview_pace`](crate::app::core::AppCore::core_preview_pace)).
    /// The photo under way finishes at its own.
    pub fn set_pace(&mut self, pace: Pace) {
        if self.pace == pace {
            return;
        }
        self.pace = pace;
        if let Some(builder) = &self.builder {
            builder.shared.lock().pace = pace;
        }
    }
    pub fn progress(&self) -> Option<Progress> {
        self.builder
            .as_ref()
            .map(Builder::progress)
            .filter(|p| p.total > 0 || !p.failed.is_empty())
    }
    /// Whether a build is waiting or under way.
    pub fn running(&self) -> bool {
        self.progress().is_some_and(|p| p.running())
    }
    /// Whether no file a build wrote can still be recorded: nothing waiting or
    /// under way, and every finished build's file taken and recorded. Only
    /// then are files no row names orphans. The worker counts a finished
    /// build in the same step that ends it, so there is no moment between.
    pub fn settled(&self) -> bool {
        self.builder.as_ref().is_none_or(|b| {
            let state = b.shared.lock();
            state.running.is_none() && state.waiting.is_empty() && state.unrecorded == 0
        })
    }
    /// Stops the worker at exit: the photo being built is cancelled and nothing
    /// else starts. Returns the thread, to wait for.
    pub fn close(&mut self) -> Option<std::thread::JoinHandle<()>> {
        let builder = self.builder.as_mut()?;
        builder.shared.close();
        builder.thread.take()
    }
    /// Whether `item`'s photo was discarded after it was asked for.
    pub fn discarded_since(&self, item: &Item) -> bool {
        self.discarded
            .get(&item.photo)
            .is_some_and(|at| *at > item.discards)
    }
}

/// What a Build Editable Previews request did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Queued {
    pub queued: usize,
    /// Offline photos and files that aren't RAWs.
    pub skipped: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A build that has finished, its file written, is counted in the step that
    /// ends it, before its result is sent: until the UI takes it, Build's and
    /// Discard's cleanup waits, so the file isn't deleted as an orphan in the
    /// moment between the worker finishing and the result arriving.
    #[test]
    fn a_finished_build_not_yet_taken_keeps_cleanup_waiting() {
        let (tx, results) = mpsc::channel();
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
        });
        let builds = EditableBuilds {
            builder: Some(Builder {
                shared: shared.clone(),
                results,
                thread: None,
            }),
            catalog: None,
            discards: 0,
            discarded: HashMap::new(),
            swept: None,
            pace: Pace::Background,
        };
        assert!(builds.settled());
        let item = Item {
            catalog: CatalogLocation::File(PathBuf::from("a.rawmakase")),
            photo: PhotoId(1),
            name: "a.ARW".into(),
            path: PathBuf::from("a.ARW"),
            demosaic: Demosaic::default(),
            decode_cache: crate::decode_cache::DecodeCache::none(),
            folder: PathBuf::from("copies"),
            recorded: None,
            discards: 0,
        };
        shared.lock().enqueue(vec![item]);
        let (item, _cancel, _pace) = shared.next().unwrap();
        assert!(!builds.settled(), "under way");
        let finished = Finished {
            item,
            outcome: Outcome::Built {
                file: "1-a.dng".into(),
                original: Identity {
                    size: 1,
                    modified_ns: 0,
                    prefix_hash: String::new(),
                },
            },
        };
        shared.finish(&finished);
        // Ended, and not sent yet: the worker is between the two.
        assert!(!builds.running(), "no longer running");
        assert!(!builds.settled(), "its file is not an orphan yet");
        tx.send(finished).unwrap();
        assert!(!builds.settled(), "sent, not taken");
    }

    #[test]
    fn build_one_rebuilds_readable_legacy_record_versions() {
        use crate::app::worker::editable_preview::{CopyFiles, OpenedCopy};
        use crate::camera_data::{CameraImage, Metadata};
        use std::path::Path;

        struct VersionedCopies {
            current: AtomicBool,
            rebuilt: AtomicBool,
        }
        impl CopyFiles for VersionedCopies {
            fn open(&self, _path: &Path, _cancel: Cancel<'_>) -> anyhow::Result<OpenedCopy> {
                Ok(OpenedCopy {
                    image: CameraImage {
                        recovered: Default::default(),
                        width: 4,
                        height: 4,
                        pixels: vec![[0.2; 3]; 16].into(),
                        metadata: Metadata {
                            width: 4,
                            height: 4,
                            ..Default::default()
                        },
                        fast: true,
                        scale_factor: 1.,
                        scale_clipped: 0,
                        hdr: Default::default(),
                        infrared: Default::default(),
                    },
                    default_look: None,
                    current_version: self.current.load(Ordering::Relaxed),
                })
            }
            fn build(
                &self,
                _input: &BuildInput<'_>,
                dest: &Path,
                _cancel: Cancel<'_>,
            ) -> anyhow::Result<()> {
                self.rebuilt.store(true, Ordering::Relaxed);
                std::fs::write(dest, b"v3")?;
                Ok(())
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("photo.ARW");
        std::fs::write(&original, b"raw-bytes").unwrap();
        let identity = Identity::read(&original).unwrap();
        let folder = dir.path().join("copies");
        std::fs::create_dir_all(&folder).unwrap();
        let file = crate::catalog::editable_preview_file_name(PhotoId(1), &identity);
        std::fs::write(folder.join(&file), b"v2").unwrap();

        let item = Item {
            catalog: CatalogLocation::File(dir.path().join("cat.rawmakase")),
            photo: PhotoId(1),
            name: "photo.ARW".into(),
            path: original,
            demosaic: Demosaic::default(),
            decode_cache: crate::decode_cache::DecodeCache::none(),
            folder,
            recorded: Some(EditablePreview {
                master: PhotoId(1),
                file: file.clone(),
                format: "rawmakase-dng-1".into(),
                original: identity.clone(),
                out_of_date: false,
                built_at: "2026-12-30 00:00:00".into(),
            }),
            discards: 0,
        };

        // Older record version still opens, yet Build Editable Previews rebuilds it.
        let legacy = Arc::new(VersionedCopies {
            current: AtomicBool::new(false),
            rebuilt: AtomicBool::new(false),
        });
        let legacy_copies: Copies = legacy.clone();
        let outcome = build_one(&item, &legacy_copies, Cancel::NEVER);
        assert_eq!(
            outcome,
            Outcome::Built {
                file,
                original: identity,
            }
        );
        assert!(legacy.rebuilt.load(Ordering::Relaxed));

        // Current record version is left unchanged without rebuilding.
        let fresh = Arc::new(VersionedCopies {
            current: AtomicBool::new(true),
            rebuilt: AtomicBool::new(false),
        });
        let fresh_copies: Copies = fresh.clone();
        assert_eq!(
            build_one(&item, &fresh_copies, Cancel::NEVER),
            Outcome::Unchanged
        );
        assert!(!fresh.rebuilt.load(Ordering::Relaxed));
    }
}
