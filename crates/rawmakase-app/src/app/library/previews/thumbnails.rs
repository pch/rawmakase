//! The thumbnail workers: each photo's embedded preview, made by several workers side
//! by side, with the disk cache.
use crate::app::library::zoom::Turn;
use crate::app::preferences::display_profile::DisplayProfile;
use crate::app::shell::host::Wake;
use crate::catalog::preview_cache::{PreviewCache, Previews, Stamp};
use std::{
    collections::{HashMap, HashSet, VecDeque},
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
    pub(crate) target: Option<crate::model::orientation::Orientation>,
    pub display: DisplayProfile,
    /// The file was rewritten since its cached thumbnail was made: bypass the
    /// cache and regenerate from disk.
    pub(crate) renew: bool,
}
#[cfg(any(test, feature = "test-support"))]
impl ThumbJob {
    pub fn new(path: PathBuf, display: DisplayProfile) -> Self {
        Self {
            path,
            display,
            target: None,
            renew: false,
        }
    }
}
#[cfg(any(test, feature = "test-support"))]
impl From<PathBuf> for ThumbJob {
    /// Shown as sRGB.
    fn from(path: PathBuf) -> Self {
        Self::new(path, DisplayProfile::default())
    }
}

#[cfg_attr(any(test, feature = "test-support"), derive(Default))]
pub struct PreviewResult {
    pub path: PathBuf,
    pub(crate) target: Option<crate::model::orientation::Orientation>,
    pub(crate) turn: Option<Turn>,
    /// Converted to [`Self::display`]; the cache keeps it as sRGB.
    pub image: Option<image::RgbImage>,
    pub display: DisplayProfile,
    pub cache_error: Option<String>,
    /// No longer shown when a worker came to it: not made, and asked for again
    /// once it is shown.
    pub skipped: bool,
}

#[cfg(any(test, feature = "test-support"))]
impl PreviewResult {
    pub fn new(path: PathBuf, image: Option<image::RgbImage>) -> Self {
        Self {
            path,
            image,
            ..Default::default()
        }
    }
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

/// Per-path invalidation generations shared between
/// [`crate::app::library::textures::PreviewTextures`] and the thumbnail
/// workers. Empty until a file is renewed or invalidated; a worker whose file's
/// generation advanced while decoding skips writing the stale pre-rewrite
/// thumbnail back to SQLite.
#[derive(Clone, Default)]
pub(crate) struct ThumbEpochs(Arc<Mutex<HashMap<PathBuf, u64>>>);

impl ThumbEpochs {
    pub(crate) fn current(&self, path: &Path) -> u64 {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(path)
            .copied()
            .unwrap_or(0)
    }

    pub(crate) fn bump(&self, path: &Path) {
        let mut map = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = map.entry(path.to_path_buf()).or_default();
        *entry = entry.wrapping_add(1);
    }
}

/// A preview worker: where its jobs go, where its results come back, and its thread.
pub type Worker<J, R> = (J, Receiver<R>, JoinHandle<()>);

/// The thumbnail workers, which end once their requests or their results
/// are dropped: a few side by side (see [`thumbnail_threads`]), so one slow
/// file or disk doesn't hold up the rest. They run at normal priority, so the
/// grid fills before edited previews are rendered.
#[cfg(any(test, feature = "test-support"))]
pub fn spawn(
    previews: Previews,
    wake: Wake,
    shown: ShownFiles,
) -> Worker<SyncSender<ThumbJob>, PreviewResult> {
    spawn_with_default_thumbnail(previews, wake, shown, ThumbEpochs::default())
}
pub(crate) fn spawn_with_default_thumbnail(
    previews: Previews,
    wake: Wake,
    shown: ShownFiles,
    epochs: ThumbEpochs,
) -> Worker<SyncSender<ThumbJob>, PreviewResult> {
    spawn_with_epochs(
        previews,
        wake,
        |path| crate::thumbnail::within_upright(path, 640),
        shown,
        epochs,
    )
}
/// Thumbnails made side by side: enough to keep a disk and a few cores busy,
/// leaving the rest to the edited previews and Develop.
fn thumbnail_threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(2, 4))
}
#[cfg(any(test, feature = "test-support"))]
pub fn spawn_with(
    previews: Previews,
    wake: Wake,
    thumbnail: fn(&Path) -> anyhow::Result<image::RgbImage>,
    shown: ShownFiles,
) -> Worker<SyncSender<ThumbJob>, PreviewResult> {
    spawn_with_epochs(
        previews,
        wake,
        move |p| thumbnail(p).map(|im| (im, None)),
        shown,
        ThumbEpochs::default(),
    )
}
pub(crate) fn spawn_with_epochs(
    previews: Previews,
    wake: Wake,
    thumbnail: impl Fn(&Path) -> anyhow::Result<(image::RgbImage, Option<u8>)> + Send + Sync + 'static,
    shown: ShownFiles,
    epochs: ThumbEpochs,
) -> Worker<SyncSender<ThumbJob>, PreviewResult> {
    let (tx, rx) = mpsc::sync_channel::<ThumbJob>(24);
    let (result_tx, result_rx) = mpsc::sync_channel(24);
    let thread = std::thread::Builder::new()
        .name("thumbnail-dispatch".into())
        .spawn(move || {
            struct Queue {
                jobs: VecDeque<ThumbJob>,
                closed: bool,
                live_workers: usize,
                spawning: bool,
            }
            struct WorkerExit<'a> {
                queue: &'a Mutex<Queue>,
                not_empty: &'a Condvar,
                not_full: &'a Condvar,
            }
            impl Drop for WorkerExit<'_> {
                fn drop(&mut self) {
                    let mut q = self
                        .queue
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    q.live_workers = q.live_workers.saturating_sub(1);
                    if !q.spawning && q.live_workers == 0 {
                        q.closed = true;
                        q.jobs.clear();
                        self.not_empty.notify_all();
                        self.not_full.notify_all();
                    }
                }
            }

            let threads = thumbnail_threads();
            let open = || match previews.open_writer() {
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
                live_workers: 0,
                spawning: true,
            });
            let not_empty = Condvar::new();
            let not_full = Condvar::new();
            let process = |ThumbJob {
                               path,
                               target,
                               display,
                               renew,
                           }: ThumbJob,
                           opened: &mut Option<(Option<PreviewCache>, Option<String>)>,
                           result_tx: &mpsc::SyncSender<PreviewResult>|
             -> bool {
                // Asked for in a folder the grid has left: not made, so the
                // one shown now isn't kept waiting behind it.
                if !wanted(&shown, &path) {
                    let skipped = PreviewResult {
                        path,
                        target,
                        turn: None,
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
                    let cached = if renew {
                        None
                    } else {
                        cache
                            .as_ref()
                            .and_then(|cache| match cache.load_upright(&path) {
                                Ok(image) => image,
                                Err(error) => {
                                    cache_error = Some(error.to_string());
                                    None
                                }
                            })
                    };
                    // The RAW header can't tell us how the embedded JPEG was turned.
                    // Keep an old unmarked row only as an offline fallback.
                    let mut decode = || {
                        let epoch = epochs.current(&path);
                        let stamp = Stamp::read(&path).ok()?;
                        let (image, source) = thumbnail(&path).ok()?;
                        if epochs.current(&path) == epoch
                            && let Some(cache) = cache.as_mut()
                            && let Err(error) = cache.store_upright(&path, &stamp, &image, source)
                        {
                            cache_error = Some(error.to_string());
                        }
                        Some((image, source))
                    };
                    let upright = match &cached {
                        Some((_, None)) if target.is_some() => decode().or(cached),
                        _ => cached.or_else(decode),
                    };
                    let Some((image, source)) = upright else {
                        return (None, None, cache_error);
                    };
                    let turn = source.zip(target).map(|(s, t)| Turn::between(s, t));
                    let mut image = turn.unwrap_or_default().apply(image);
                    display.convert(&mut image);
                    (Some(image), turn, cache_error)
                }));
                // After a panic the preview is unavailable, and the cache, which it may
                // have left mid-write, is opened again for the next one.
                let (image, turn, cache_error) = prepared.unwrap_or_else(|_| {
                    *opened = Some(open());
                    (None, None, None)
                });
                if result_tx
                    .send(PreviewResult {
                        path,
                        target,
                        turn,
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
                    queue
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .live_workers += 1;
                    let worker_guard = WorkerExit {
                        queue,
                        not_empty,
                        not_full,
                    };
                    let worker_tx = result_tx.clone();
                    if std::thread::Builder::new()
                        .name("thumbnail".into())
                        .spawn_scoped(scope, move || {
                            let _guard = worker_guard;
                            let mut opened = first
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .take();
                            loop {
                                let job = {
                                    let mut q = queue
                                        .lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                                    if q.jobs.is_empty() && !q.closed {
                                        drop(q);
                                        if let Some((Some(cache), _)) = opened.as_ref() {
                                            cache.flush_touches();
                                        }
                                        q = queue
                                            .lock()
                                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                                    }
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
                                if !process(job, &mut opened, &worker_tx) {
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
                        if !process(job, &mut opened, &result_tx) {
                            break;
                        }
                    }
                } else {
                    // Drop the dispatcher's own result sender so if every
                    // worker exits or unwinds, the consumer sees a disconnect
                    // immediately.
                    drop(result_tx);
                    {
                        let mut q = queue
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        q.spawning = false;
                        if q.live_workers == 0 {
                            q.closed = true;
                            q.jobs.clear();
                        }
                    }
                    loop {
                        if queue
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .closed
                        {
                            break;
                        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn dispatcher_exits_and_disconnects_when_all_workers_unwind_with_full_queue() {
        let dir = tempfile::tempdir().unwrap();
        let previews = Previews::new(dir.path().join("previews.sqlite3"));
        let wake: Wake = Arc::new(|| panic!("simulated worker panic in wake"));
        let (tx, result_rx, thread) = spawn_with(
            previews,
            wake,
            |_| Ok(image::RgbImage::new(2, 2)),
            ShownFiles::default(),
        );
        // Send enough jobs to keep all workers busy and overflow the internal
        // dispatcher queue so the dispatcher enters `not_full.wait`.
        for i in 0..20 {
            let _ = tx.try_send(ThumbJob {
                target: None,
                path: dir.path().join(format!("{i}.png")),
                display: DisplayProfile::default(),
                renew: false,
            });
        }
        // Drain delivered results until every worker has unwound and the
        // result channel disconnects.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match result_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    panic!("result channel did not disconnect after all workers exited");
                }
            }
        }
        drop(tx);
        // Dropping `tx` after total worker exit must let the dispatcher thread
        // finish immediately rather than hanging in `not_full.wait`.
        let (done_tx, done_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = thread.join();
            let _ = done_tx.send(());
        });
        done_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("thumbnail dispatcher hung after all workers unwound");
    }

    #[test]
    fn copies_share_the_camera_thumbnail_but_not_the_catalog_turn() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("photo.ARW");
        std::fs::write(&path, b"synthetic")?;
        let previews = Previews::new(dir.path().join("previews.sqlite3"));
        // A pre-upgrade JPEG doesn't tell us how the embedded preview was turned.
        previews
            .open()?
            .store(&path, &Stamp::read(&path)?, &image::RgbImage::new(16, 32))?;
        let (tx, rx, thread) = spawn_with_epochs(
            previews.clone(),
            crate::app::shell::host::noop_wake(),
            |_| {
                Ok((
                    image::RgbImage::from_fn(16, 32, |_, y| {
                        image::Rgb([if y < 16 { 220 } else { 20 }; 3])
                    }),
                    Some(6),
                ))
            },
            ShownFiles::default(),
            ThumbEpochs::default(),
        );
        let read = |code| -> anyhow::Result<image::RgbImage> {
            let target = crate::lr_develop::orientation(code);
            tx.send(ThumbJob {
                target,
                ..path.clone().into()
            })?;
            let result = rx.recv_timeout(Duration::from_secs(5))?;
            assert_eq!(result.target, target);
            assert!(result.cache_error.is_none());
            Ok(result.image.unwrap())
        };
        let turned = read("BA")?;
        assert_eq!(turned.dimensions(), (32, 16));
        assert_eq!(turned.get_pixel(0, 0)[0], 20);
        std::fs::remove_file(&path)?;
        let same = read("BC")?;
        assert_eq!(same.dimensions(), (16, 32));
        assert!(same.get_pixel(0, 0)[0] > 200);
        let landscape = read("AB")?;
        assert_eq!(landscape.dimensions(), (32, 16));
        assert!(landscape.get_pixel(0, 0)[0] > 200);
        let mut cache = previews.open()?;
        assert_eq!(cache.load_upright(&path)?.unwrap().1, Some(6));
        cache.invalidate_file(&path)?;
        assert!(cache.load_upright(&path)?.is_none());
        drop(tx);
        thread.join().unwrap();
        Ok(())
    }

    #[test]
    fn warm_cache_hit_and_uncached_store_do_not_stat_original_again() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let previews = Previews::new(dir.path().join("previews.sqlite3"));
        let cached_path = dir.path().join("cached.ARW");
        std::fs::write(&cached_path, b"original raw")?;
        {
            let mut cache = previews.open()?;
            let im = image::RgbImage::from_pixel(12, 8, image::Rgb([10, 20, 30]));
            cache.store(&cached_path, &Stamp::read(&cached_path)?, &im)?;
        }
        // Rewrite the original on disk: a warm cache hit that skips `stat` must
        // serve the cached image without noticing the rewrite or invoking the
        // thumbnail decoder.
        std::fs::write(&cached_path, b"rewritten raw with different size")?;
        let uncached_path = dir.path().join("uncached.ARW");
        std::fs::write(&uncached_path, b"initial raw")?;
        fn make_thumb(path: &Path) -> anyhow::Result<image::RgbImage> {
            assert!(
                !path.ends_with("cached.ARW"),
                "warm cache hit must not stat-invalidate and re-decode the original"
            );
            // Mutate the file mid-decode: if `store` performs a second
            // `Stamp::read` on the uncached path, it fails with a cache error.
            std::fs::write(path, b"mutated mid-decode to detect second stat")?;
            Ok(image::RgbImage::from_pixel(
                16,
                10,
                image::Rgb([40, 50, 60]),
            ))
        }
        let (tx, rx, thread) = spawn_with(
            previews,
            crate::app::shell::host::noop_wake(),
            make_thumb,
            ShownFiles::default(),
        );
        tx.send(cached_path.clone().into())?;
        let hit = rx.recv_timeout(Duration::from_secs(5))?;
        assert_eq!(hit.path, cached_path);
        assert_eq!(hit.image.expect("cached image").dimensions(), (12, 8));
        assert!(hit.cache_error.is_none());

        tx.send(uncached_path.clone().into())?;
        let miss = rx.recv_timeout(Duration::from_secs(5))?;
        assert_eq!(miss.path, uncached_path);
        assert_eq!(miss.image.expect("uncached image").dimensions(), (16, 10));
        assert!(
            miss.cache_error.is_none(),
            "uncached thumbnail store should not re-stat the source: {:?}",
            miss.cache_error
        );
        drop(tx);
        drop(rx);
        thread.join().unwrap();
        Ok(())
    }

    #[test]
    fn renew_job_bypasses_cache_and_preserves_other_previews_when_offline_or_failed()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let previews = Previews::new(dir.path().join("previews.sqlite3"));
        let path = dir.path().join("photo.ARW");
        std::fs::write(&path, b"v1")?;
        {
            let mut cache = previews.open()?;
            let stamp = Stamp::read(&path)?;
            let old = image::RgbImage::from_pixel(10, 8, image::Rgb([10, 20, 30]));
            cache.store(&path, &stamp, &old)?;
            cache.store_tagged(&path, "edit-1", "edit-1", &stamp, &old)?;
            cache.store_sized(
                &path,
                "edit-1",
                crate::catalog::preview_cache::PreviewKind::OneToOne,
                &stamp,
                0,
                &old,
            )?;
        }
        std::fs::write(&path, b"v2-updated")?;
        fn decode(p: &Path) -> anyhow::Result<image::RgbImage> {
            let bytes = std::fs::read(p)?;
            anyhow::ensure!(bytes == b"v2-updated", "unreadable embedded preview");
            Ok(image::RgbImage::from_pixel(
                20,
                14,
                image::Rgb([90, 80, 70]),
            ))
        }
        let (tx, rx, thread) = spawn_with(
            previews.clone(),
            crate::app::shell::host::noop_wake(),
            decode,
            ShownFiles::default(),
        );
        // Renewing bypasses the cached 10x8 thumbnail and stores the new 20x14 one.
        tx.send(ThumbJob {
            target: None,
            path: path.clone(),
            display: DisplayProfile::default(),
            renew: true,
        })?;
        let renewed = rx.recv_timeout(Duration::from_secs(5))?;
        assert_eq!(renewed.image.expect("renewed image").dimensions(), (20, 14));
        assert!(renewed.cache_error.is_none());

        // Subsequent non-renew lookup sees the newly stored 20x14 row.
        tx.send(path.clone().into())?;
        let cached = rx.recv_timeout(Duration::from_secs(5))?;
        assert_eq!(cached.image.expect("cached image").dimensions(), (20, 14));

        // If renewing fails online (e.g. a file without a decodable embedded
        // preview) or once the file goes offline, existing edited and 1:1
        // previews must remain intact.
        std::fs::write(&path, b"no embedded preview")?;
        tx.send(ThumbJob {
            target: None,
            path: path.clone(),
            display: DisplayProfile::default(),
            renew: true,
        })?;
        let failed = rx.recv_timeout(Duration::from_secs(5))?;
        assert!(failed.image.is_none());
        {
            let cache = previews.open()?;
            assert!(cache.load_tagged_cached(&path, "edit-1")?.is_some());
            assert!(
                cache
                    .load_sized_cached(
                        &path,
                        "edit-1",
                        crate::catalog::preview_cache::PreviewKind::OneToOne,
                    )?
                    .is_some()
            );
        }

        std::fs::remove_file(&path)?;
        tx.send(ThumbJob {
            target: None,
            path: path.clone(),
            display: DisplayProfile::default(),
            renew: true,
        })?;
        let offline = rx.recv_timeout(Duration::from_secs(5))?;
        assert!(offline.image.is_none());
        {
            let cache = previews.open()?;
            assert!(cache.load_tagged_cached(&path, "edit-1")?.is_some());
            assert!(
                cache
                    .load_sized_cached(
                        &path,
                        "edit-1",
                        crate::catalog::preview_cache::PreviewKind::OneToOne,
                    )?
                    .is_some()
            );
        }

        drop(tx);
        drop(rx);
        thread.join().unwrap();
        Ok(())
    }

    #[test]
    fn bumped_epoch_mid_decode_skips_writing_stale_thumbnail_to_cache() -> anyhow::Result<()> {
        use std::sync::OnceLock;
        static EPOCHS: OnceLock<ThumbEpochs> = OnceLock::new();
        let epochs = EPOCHS.get_or_init(ThumbEpochs::default).clone();

        let dir = tempfile::tempdir()?;
        let previews = Previews::new(dir.path().join("previews.sqlite3"));
        let path = dir.path().join("in-flight.ARW");
        std::fs::write(&path, b"old bytes")?;

        fn decode_and_bump(p: &Path) -> anyhow::Result<image::RgbImage> {
            // Simulate a rewrite/purge happening while this thumbnail was decoding.
            EPOCHS.get().unwrap().bump(p);
            Ok(image::RgbImage::from_pixel(12, 8, image::Rgb([1, 2, 3])))
        }
        let (tx, rx, thread) = spawn_with_epochs(
            previews.clone(),
            crate::app::shell::host::noop_wake(),
            |p| decode_and_bump(p).map(|im| (im, None)),
            ShownFiles::default(),
            epochs,
        );
        tx.send(path.clone().into())?;
        let res = rx.recv_timeout(Duration::from_secs(5))?;
        assert!(res.image.is_some());
        assert!(
            previews.open()?.load_cached(&path)?.is_none(),
            "stale pre-rewrite thumbnail must not be written back after epoch bump"
        );
        drop(tx);
        drop(rx);
        thread.join().unwrap();
        Ok(())
    }
}
