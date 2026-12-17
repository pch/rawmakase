//! The thumbnail workers: each photo's embedded preview, made by several workers side
//! by side, with the disk cache.
use crate::app::preferences::display_profile::DisplayProfile;
use crate::app::shell::host::Wake;
use crate::catalog::preview_cache::{PreviewCache, Previews, Stamp};
use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread::JoinHandle,
};

/// A file's embedded preview, as asked for: converted to `display`, which
/// the result carries back.
pub struct ThumbJob {
    pub path: PathBuf,
    pub display: DisplayProfile,
}
#[cfg(any(test, feature = "test-support"))]
impl From<PathBuf> for ThumbJob {
    /// Shown as sRGB.
    fn from(path: PathBuf) -> Self {
        Self {
            path,
            display: DisplayProfile::default(),
        }
    }
}

pub struct PreviewResult {
    pub path: PathBuf,
    /// Converted to [`Self::display`]; the cache keeps it as sRGB.
    pub image: Option<image::RgbImage>,
    pub display: DisplayProfile,
    pub cache_error: Option<String>,
    /// No longer shown when a worker came to it: not made, and asked for again
    /// once it is shown.
    pub skipped: bool,
}

/// The files the views showed in the last frame, which the thumbnail workers
/// make; `None` until the views have said, when every one asked for is made.
pub type ShownFiles = Arc<Mutex<Option<HashSet<PathBuf>>>>;

/// Whether a worker makes the thumbnail of `path`: shown in the last frame,
/// or nothing said yet.
fn wanted(shown: &ShownFiles, path: &Path) -> bool {
    shown
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_none_or(|shown| shown.contains(path))
}

/// A preview worker: where its jobs go, where its results come back, and its thread.
pub type Worker<J, R> = (J, Receiver<R>, JoinHandle<()>);

/// The thumbnail workers, which end once their requests or their results
/// are dropped: a few side by side (see [`thumbnail_threads`]), so one slow
/// file or disk doesn't hold up the rest. They run at normal priority, so the
/// grid fills before edited previews are rendered.
pub fn spawn(
    previews: Previews,
    wake: Wake,
    shown: ShownFiles,
) -> Worker<SyncSender<ThumbJob>, PreviewResult> {
    spawn_with(
        previews,
        wake,
        crate::app::library::thumbnails::thumbnail,
        shown,
    )
}
/// Thumbnails made side by side: enough to keep a disk and a few cores busy,
/// leaving the rest to the edited previews and Develop.
fn thumbnail_threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(2, 4))
}
pub fn spawn_with(
    previews: Previews,
    wake: Wake,
    thumbnail: fn(&Path) -> anyhow::Result<image::RgbImage>,
    shown: ShownFiles,
) -> Worker<SyncSender<ThumbJob>, PreviewResult> {
    let (tx, rx) = mpsc::sync_channel::<ThumbJob>(24);
    let (result_tx, result_rx) = mpsc::sync_channel(24);
    let thread = std::thread::Builder::new()
        .name("thumbnail-dispatch".into())
        .spawn(move || {
            struct Queue {
                jobs: VecDeque<ThumbJob>,
                closed: bool,
            }

            let threads = thumbnail_threads();
            let open = || match previews.open() {
                Ok(cache) => (Some(cache), None),
                Err(error) => (None, Some(error.to_string())),
            };
            // A connection each. The first is opened here and makes the
            // database; the others on their first request, so a worker that is
            // never asked opens nothing and ends at once.
            let first = Mutex::new(Some(open()));
            let queue = Mutex::new(Queue {
                jobs: VecDeque::with_capacity(threads),
                closed: false,
            });
            let not_empty = Condvar::new();
            let not_full = Condvar::new();
            let process = |ThumbJob { path, display }: ThumbJob,
                           opened: &mut Option<(Option<PreviewCache>, Option<String>)>|
             -> bool {
                // Asked for in a folder the grid has left: not made, so the
                // one shown now isn't kept waiting behind it.
                if !wanted(&shown, &path) {
                    let skipped = PreviewResult {
                        path,
                        image: None,
                        display,
                        cache_error: None,
                        skipped: true,
                    };
                    if result_tx.send(skipped).is_err() {
                        return false;
                    }
                    // The UI clears it from what is pending and asks again
                    // once it is shown, which takes a frame.
                    wake();
                    return true;
                }
                let (cache, open_error) = opened.get_or_insert_with(open);
                let prepared = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut cache_error = open_error.clone();
                    let cached = cache.as_ref().and_then(|cache| match cache.load(&path) {
                        Ok(image) => image,
                        Err(error) => {
                            cache_error = Some(error.to_string());
                            None
                        }
                    });
                    let image = cached.or_else(|| {
                        let stamp = Stamp::read(&path).ok()?;
                        let image = thumbnail(&path).ok()?;
                        if let Some(cache) = cache.as_mut()
                            && let Err(error) = cache.store(&path, &stamp, &image)
                        {
                            cache_error = Some(error.to_string());
                        }
                        Some(image)
                    });
                    (image, cache_error)
                }));
                // After a panic the preview is unavailable, and the cache, which it may
                // have left mid-write, is opened again for the next one.
                let (mut image, cache_error) = prepared.unwrap_or_else(|_| {
                    *opened = Some(open());
                    (None, None)
                });
                if let Some(image) = &mut image {
                    display.convert(image);
                }
                if result_tx
                    .send(PreviewResult {
                        path,
                        image,
                        display,
                        cache_error,
                        skipped: false,
                    })
                    .is_err()
                {
                    return false;
                }
                wake();
                true
            };
            let process = &process;
            let first = &first;
            let queue = &queue;
            let not_empty = &not_empty;
            let not_full = &not_full;
            // Dedicated worker threads sleep on the condvar rather than holding
            // a mutex across `mpsc::Receiver::recv`. Returns once every worker
            // has ended.
            std::thread::scope(|scope| {
                let mut spawned = 0usize;
                for _ in 0..threads {
                    if std::thread::Builder::new()
                        .name("thumbnail".into())
                        .spawn_scoped(scope, move || {
                            let mut opened = first
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .take();
                            loop {
                                let job = {
                                    let mut q = queue
                                        .lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                                    while q.jobs.is_empty() && !q.closed {
                                        q = not_empty
                                            .wait(q)
                                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                                    }
                                    match q.jobs.pop_front() {
                                        Some(job) => {
                                            not_full.notify_one();
                                            job
                                        }
                                        None => break,
                                    }
                                };
                                if !process(job, &mut opened) {
                                    let mut q = queue
                                        .lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                                    q.closed = true;
                                    q.jobs.clear();
                                    not_empty.notify_all();
                                    not_full.notify_all();
                                    break;
                                }
                            }
                        })
                        .is_ok()
                    {
                        spawned += 1;
                    }
                }
                if spawned == 0 {
                    // If OS thread creation failed for every worker, process
                    // jobs sequentially on this coordinator thread instead.
                    let mut opened = first
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .take();
                    while let Ok(job) = rx.recv() {
                        if !process(job, &mut opened) {
                            break;
                        }
                    }
                } else {
                    loop {
                        let Ok(job) = rx.recv() else {
                            let mut q = queue
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            q.closed = true;
                            not_empty.notify_all();
                            break;
                        };
                        let mut q = queue
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        while !q.closed && q.jobs.len() >= threads {
                            q = not_full
                                .wait(q)
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                        }
                        if q.closed {
                            break;
                        }
                        q.jobs.push_back(job);
                        not_empty.notify_one();
                    }
                }
            });
        })
        .expect("spawn thumbnail dispatcher");
    (tx, result_rx, thread)
}
