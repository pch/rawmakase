//! Finding the faces in photos, in the background: a thread of its own loads the
//! models once and reads each photo's embedded preview (the Library's thumbnail
//! source, never a demosaic), a batch at a time. Each photo's file is read before
//! and after: one that changed meanwhile, or can't be read now (offline, no
//! permission), keeps nothing and is tried again later.
use crate::catalog::{FaceScan, FoundFace, PhotoId};
use crate::storage::Identity;
use rawmakase_cancel::Cancel;
use rawmakase_faces::{Face, FaceFinder, RgbImage};
use rawmakase_inference::InferenceError;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Photos scanned between two writes of the catalog.
const BATCH: usize = 32;
/// The long edge of the preview faces are found in: the smallest embedded preview
/// reaching it, so a face is aligned from more pixels than the detector sees.
const EDGE: u32 = 1600;

/// The threads the models run on: about half the performance cores of a recent
/// Mac, at most four, so the app stays responsive while photos are scanned.
pub(crate) fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(2, usize::from)
        .div_ceil(3)
        .clamp(1, 4)
}

/// What the thread says.
pub(crate) enum Read {
    /// Photos scanned: what each file showed, with the file as it was read.
    Scanned(Vec<FaceScan>),
    /// Photos that couldn't be read now; tried again when their files may be back.
    Skipped(Vec<PhotoId>),
    /// The models could not be loaded: nothing is scanned.
    Failed(String),
}

/// A scan under way. Dropping it stops the thread after the photo it is on.
pub(crate) struct Scan {
    rx: Receiver<Read>,
    cancel: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Photos to scan, and those done.
    pub(crate) total: usize,
    pub(crate) done: usize,
    /// The session's structural generation it started at: photos moved or removed
    /// since, what it reads may be of other photos.
    pub(crate) generation: u64,
    /// How many times all face data had been deleted when it started, when that could
    /// be read: deleted since (in another window, say), what it found is not kept
    /// ([`crate::catalog::Catalog::save_face_scans_since`]).
    pub(crate) deletions: Option<i64>,
}

impl Scan {
    /// Scans `photos` with `models`, calling `wake` after each batch and once the
    /// leading `flush_after` photos (an import's, placed first) are read.
    pub(crate) fn start(
        photos: Vec<(PhotoId, PathBuf)>,
        flush_after: usize,
        models: PathBuf,
        runtime: Vec<PathBuf>,
        generation: u64,
        deletions: Option<i64>,
        wake: crate::catalog_session::Wake,
    ) -> Self {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let total = photos.len();
        let thread = crate::raw::spawn_background(move || {
            on_thread(tx, wake, |tx, wake| {
                // Before the models load: their threads take this one's.
                utility_thread();
                let load =
                    |provider| FaceFinder::load_with(&models, &load_options(&runtime, provider));
                let Some(loaded) = load_models(preferred_provider(), &stop, load) else {
                    return;
                };
                let mut finder = match loaded {
                    Ok(finder) => finder,
                    Err(e) => {
                        let _ = tx.send(Read::Failed(format!(
                            "the face models could not be loaded: {e}"
                        )));
                        wake();
                        return;
                    }
                };
                let decode =
                    |path: &Path| crate::app::library::thumbnails::upright_thumbnail(path, EDGE);
                let mut find =
                    |image: &RgbImage<'_>, cancel: Cancel<'_>| finder.find(image, cancel);
                run(&mut find, decode, photos, flush_after, stop, tx, wake);
            });
        });
        Self {
            rx,
            cancel,
            thread: Some(thread),
            total,
            done: 0,
            generation,
            deletions,
        }
    }

    /// A scan that has read `reads` and ended, for the tests.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn finished(reads: Vec<Read>, generation: u64, deletions: Option<i64>) -> Self {
        let (tx, rx) = channel();
        for read in reads {
            let _ = tx.send(read);
        }
        Self {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            thread: None,
            total: 1,
            done: 0,
            generation,
            deletions,
        }
    }

    /// A scan still under way that has read `reads` and goes on, for the tests: an
    /// older backlog being scanned.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn running(generation: u64, reads: Vec<Read>) -> Self {
        let (tx, rx) = channel();
        for read in reads {
            let _ = tx.send(read);
        }
        // Kept open, so the scan never reads as ended.
        std::mem::forget(tx);
        Self {
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
            thread: None,
            total: 1,
            done: 0,
            generation,
            deletions: None,
        }
    }

    /// What was read since the last call, and whether the thread is done (finished,
    /// failed, stopped or gone after a panic).
    pub(crate) fn poll(&mut self) -> (Vec<Read>, bool) {
        let mut out = Vec::new();
        loop {
            match self.rx.try_recv() {
                Ok(read) => {
                    match &read {
                        Read::Scanned(s) => self.done += s.len(),
                        Read::Skipped(s) => self.done += s.len(),
                        Read::Failed(_) => {}
                    }
                    out.push(read);
                }
                Err(TryRecvError::Empty) => return (out, false),
                Err(TryRecvError::Disconnected) => return (out, true),
            }
        }
    }

    /// Asks the thread to stop after the photo it is on.
    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Stops it and hands its thread over, to wait for at exit.
    pub(crate) fn stop(mut self) -> Option<std::thread::JoinHandle<()>> {
        self.cancel();
        self.thread.take()
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// The models loaded by `load` on `preferred`, the Neural Engine where there is one,
/// else on the CPU; `None` once `stop` is raised, before either load, as a load takes
/// seconds, or after a load that failed.
fn load_models<F, E>(
    preferred: rawmakase_inference::Provider,
    stop: &AtomicBool,
    load: impl Fn(rawmakase_inference::Provider) -> Result<F, E>,
) -> Option<Result<F, E>> {
    let stopped = || stop.load(Ordering::Relaxed);
    let cpu = rawmakase_inference::Provider::Cpu;
    if stopped() {
        return None;
    }
    let loaded = match load(preferred) {
        Err(_) if preferred != cpu && stopped() => return None,
        Err(_) if preferred != cpu => load(cpu),
        loaded => loaded,
    };
    // A load that failed once Stop was pressed is no failure to report: the scan
    // was stopped either way.
    match loaded {
        Err(_) if stopped() => None,
        loaded => Some(loaded),
    }
}

/// Runs `body`, the scan's thread, with the sending end of its channel and `wake`.
/// However the thread ends (done, stopped, failed or panicking), the channel closes
/// and then the window is woken: without that last wake an idle window would show the
/// scan's progress, and finding people busy, until something else woke it.
fn on_thread(
    tx: std::sync::mpsc::Sender<Read>,
    wake: crate::catalog_session::Wake,
    body: impl FnOnce(&std::sync::mpsc::Sender<Read>, &dyn Fn()),
) {
    let ending = Ending { tx: Some(tx), wake };
    body(ending.tx.as_ref().expect("until dropped"), &*ending.wake);
}

/// The scan thread's end of the channel; dropped, it closes the channel, then wakes
/// the window.
struct Ending {
    tx: Option<std::sync::mpsc::Sender<Read>>,
    wake: crate::catalog_session::Wake,
}

impl Drop for Ending {
    fn drop(&mut self) {
        self.tx = None;
        (self.wake)();
    }
}

/// What the models are asked to run on: on Apple Silicon the Neural Engine, through
/// CoreML limited to the CPU and the Neural Engine, which frees the CPU and uses less
/// power (the embedder stays on the CPU: [`FaceFinder::load_with`]); elsewhere the
/// CPU. Measured on an M4 Pro over 60 CR3 and DNG photos: 17 ms and 36 ms of CPU time
/// a photo, against 25 ms and 70 ms on the CPU alone.
fn preferred_provider() -> rawmakase_inference::Provider {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        rawmakase_inference::Provider::NeuralEngine
    } else {
        rawmakase_inference::Provider::Cpu
    }
}

/// Runs the calling thread, and the threads it starts, at utility quality of service
/// on macOS, so the interface and Develop come first; elsewhere it leaves it as
/// [`crate::raw::spawn_background`] set it.
fn utility_thread() {
    #[cfg(target_os = "macos")]
    // SAFETY: changes only the calling thread's quality of service.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}

/// The first of the ONNX Runtime libraries `runtime` that loads, on [`threads`] of the
/// CPU, asked to run on `provider`.
fn load_options(
    runtime: &[PathBuf],
    provider: rawmakase_inference::Provider,
) -> rawmakase_inference::LoadOptions {
    rawmakase_inference::LoadOptions {
        runtime: runtime.to_vec(),
        threads: Some(threads()),
        provider: Some(provider),
    }
}

/// Model failures in a row that stop a scan: one photo the models fail on is skipped,
/// several in a row are the models' fault.
const FAILURES_IN_A_ROW: usize = 3;

/// What finds the faces in an image: the models, or a stand-in in the tests.
type Find<'f> = dyn FnMut(&RgbImage<'_>, Cancel<'_>) -> Result<Vec<Face>, InferenceError> + 'f;

/// Scans `photos` with `find`, their previews read by
/// `decode`, sending what it read to `tx` a batch at a time and calling `wake` after
/// each, until done or `stop` is raised. The previews are read and decoded on a
/// background thread of their own, [`AHEAD`] photos queued for the models and one
/// more being read at most, so
/// reading one photo overlaps finding the faces in the one before; it ends after the
/// photo it is on once the scan ends or stops. A photo that can't be read, or that the
/// models fail on, is skipped (tried again in a later session or after Try Again);
/// models breaking their contract, or failing on several photos in a row, stop the
/// scan with why, keeping what was read.
fn run(
    find: &mut Find<'_>,
    decode: impl Fn(&Path) -> anyhow::Result<Decoded> + Send + 'static,
    photos: Vec<(PhotoId, PathBuf)>,
    flush_after: usize,
    stop: Arc<AtomicBool>,
    tx: &std::sync::mpsc::Sender<Read>,
    wake: &dyn Fn(),
) {
    let (ready, prepared) = std::sync::mpsc::sync_channel::<(PhotoId, PathBuf, Prepared)>(AHEAD);
    let reading = stop.clone();
    crate::raw::spawn_background(move || {
        utility_thread();
        for (photo, path) in photos {
            if reading.load(Ordering::Relaxed) {
                return;
            }
            let p = prepare(&decode, &path);
            if ready.send((photo, path, p)).is_err() {
                return;
            }
        }
    });
    let mut failing = 0;
    let mut seen = 0;
    let mut scanned = Vec::new();
    let mut skipped = Vec::new();
    for (photo, path, p) in prepared {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let stopped = match finish(find, photo, &path, p, Cancel::new(&stop)) {
            Outcome::Scanned(read) => {
                failing = 0;
                scanned.push(read);
                None
            }
            Outcome::Skipped => {
                skipped.push(photo);
                None
            }
            Outcome::ModelFailed(why) => {
                skipped.push(photo);
                failing += 1;
                (failing >= FAILURES_IN_A_ROW)
                    .then(|| format!("the face models failed on {failing} photos in a row: {why}"))
            }
            Outcome::Broken(why) => Some(format!("the face models don't work: {why}")),
        };
        if let Some(why) = stopped {
            let _ = tx.send(Read::Scanned(scanned));
            let _ = tx.send(Read::Skipped(skipped));
            let _ = tx.send(Read::Failed(why));
            wake();
            return;
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
        seen += 1;
        let at_boundary = flush_after > 0 && seen == flush_after;
        if scanned.len() + skipped.len() >= BATCH || at_boundary {
            if tx
                .send(Read::Scanned(std::mem::take(&mut scanned)))
                .is_err()
                || tx
                    .send(Read::Skipped(std::mem::take(&mut skipped)))
                    .is_err()
            {
                return;
            }
            wake();
        }
    }
    if stop.load(Ordering::Relaxed) {
        return;
    }
    if !scanned.is_empty() || !skipped.is_empty() {
        let _ = tx.send(Read::Scanned(scanned));
        let _ = tx.send(Read::Skipped(skipped));
        wake();
    }
}

/// Photos whose previews wait for the models, read ahead (and one more being read):
/// enough to keep them busy, few enough that the decoded previews (about 8 MB each at
/// 1600 pixels) stay small.
const AHEAD: usize = 2;

/// A photo's preview decoded upright, and the EXIF orientation that turned it, where
/// known ([`crate::app::library::thumbnails::upright_thumbnail`]).
type Decoded = (image::RgbImage, Option<u8>);

/// A photo read for the models: skipped (it can't be read now, or its preview can't be
/// decoded), or its file as it was before its preview was decoded, and the preview.
enum Prepared {
    Skipped,
    Ready {
        before: Identity,
        image: image::RgbImage,
        orientation: Option<u8>,
    },
}

/// Reads the photo at `path` for the models, its preview decoded by `decode`. A file
/// whose preview can't be decoded (an error or a panic) is skipped, not recorded: a
/// read error must not become a photo without faces for good, so it is tried again
/// at the next check of which photos are online or in a later session.
fn prepare(decode: &impl Fn(&Path) -> anyhow::Result<Decoded>, path: &Path) -> Prepared {
    if !crate::file_info::can_read(path) {
        return Prepared::Skipped;
    }
    let Ok(before) = Identity::read(path) else {
        return Prepared::Skipped;
    };
    // Upright, as the Library shows it: faces are kept in that frame.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode(path))) {
        Ok(Ok((image, orientation))) => Prepared::Ready {
            before,
            image,
            orientation,
        },
        Err(_) | Ok(Err(_)) => Prepared::Skipped,
    }
}

/// What became of one photo.
enum Outcome {
    Scanned(FaceScan),
    /// It can't be read now, changed while read, or the scan was stopped.
    Skipped,
    /// The models failed on it (a runtime error, a panic).
    ModelFailed(String),
    /// The models break their contract: no photo can be scanned with them.
    Broken(String),
}

/// What `find` finds in photo `photo`'s file at `path`, read as `prepared`: recorded
/// only if the file is still as it was read.
fn finish(
    find: &mut Find<'_>,
    photo: PhotoId,
    path: &Path,
    prepared: Prepared,
    cancel: Cancel<'_>,
) -> Outcome {
    let Prepared::Ready {
        before,
        image,
        orientation,
    } = prepared
    else {
        return Outcome::Skipped;
    };
    let size = image.dimensions();
    let faces = match RgbImage::new(
        image.width() as usize,
        image.height() as usize,
        image.as_raw(),
    ) {
        Err(_) => Vec::new(),
        Ok(view) => {
            let found =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| find(&view, cancel)));
            match found {
                Ok(Ok(faces)) => faces,
                Ok(Err(InferenceError::Cancelled)) => return Outcome::Skipped,
                Ok(Err(e @ InferenceError::ModelInvalid(_))) => {
                    return Outcome::Broken(e.to_string());
                }
                Ok(Err(e)) => return Outcome::ModelFailed(e.to_string()),
                Err(_) => return Outcome::ModelFailed("they stopped unexpectedly".into()),
            }
        }
    };
    if cancel.is_cancelled() {
        return Outcome::Skipped;
    }
    let Ok(after) = Identity::read(path) else {
        return Outcome::Skipped;
    };
    if after != before {
        return Outcome::Skipped;
    }
    Outcome::Scanned(FaceScan {
        photo,
        model: rawmakase_faces::FACES.key(),
        identity: before,
        size,
        orientation,
        faces: faces
            .into_iter()
            .map(|f| FoundFace {
                bbox: f.bbox,
                score: f.score,
                pixels: f.pixels,
                landmarks: f.landmarks,
                embedding: f.embedding,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Models that break their contract on a photo stop the scan with why, rather
    /// than record the photo as scanned without faces, which would never be scanned
    /// again.
    #[test]
    fn models_breaking_their_contract_say_why_rather_than_find_nobody() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jpg");
        image::RgbImage::from_pixel(64, 48, image::Rgb([120, 90, 60]))
            .save(&path)
            .unwrap();
        let stop = AtomicBool::new(false);
        let decode = |path: &Path| crate::app::library::thumbnails::upright_thumbnail(path, EDGE);
        let mut broken = |_: &RgbImage<'_>, _: Cancel<'_>| {
            Err(InferenceError::ModelInvalid(
                "the embedder answered with shape [1, 3]".into(),
            ))
        };
        let read = finish(
            &mut broken,
            PhotoId(1),
            &path,
            prepare(&decode, &path),
            Cancel::new(&stop),
        );
        assert!(matches!(read, Outcome::Broken(why) if why.contains("[1, 3]")));
    }

    /// Once the scan's thread ends, however it ends (done, after a last batch it
    /// already woke the window for; stopped; or panicking), the window is woken with
    /// the channel closed, so it sees the scan is over rather than show its progress
    /// and stay busy until something else wakes it.
    #[test]
    fn the_window_is_woken_once_the_scan_has_ended() {
        type Body = Box<dyn FnOnce(&std::sync::mpsc::Sender<Read>, &dyn Fn()) + Send>;
        let cases: [(&str, Body); 3] = [
            (
                "done",
                Box::new(|tx, wake| {
                    let _ = tx.send(Read::Skipped(vec![PhotoId(1)]));
                    wake();
                }),
            ),
            ("stopped", Box::new(|_, _| {})),
            ("panicked", Box::new(|_, _| panic!("in the scan"))),
        ];
        for (case, body) in cases {
            let (tx, rx) = channel();
            let rx = std::sync::Mutex::new(rx);
            // Whether the channel was closed at each wake, as the window's next frame
            // would find it.
            let closed = Arc::new(std::sync::Mutex::new(Vec::new()));
            let wake: crate::catalog_session::Wake = Arc::new({
                let closed = closed.clone();
                move || {
                    let rx = rx.lock().unwrap();
                    let done = loop {
                        match rx.try_recv() {
                            Ok(_) => {}
                            Err(TryRecvError::Empty) => break false,
                            Err(TryRecvError::Disconnected) => break true,
                        }
                    };
                    closed.lock().unwrap().push(done);
                }
            });
            let _ = std::thread::spawn(move || on_thread(tx, wake, body)).join();
            assert_eq!(
                closed.lock().unwrap().last(),
                Some(&true),
                "{case}: the window is never woken once the scan ended"
            );
        }
    }

    /// Stop pressed while the models load: they aren't loaded on another device after
    /// the first one failed, which takes seconds for nothing; nor at all once stopped.
    #[test]
    fn stopped_while_the_models_load_nothing_more_is_loaded() {
        use rawmakase_inference::Provider;
        let stop = AtomicBool::new(false);
        let tried = std::cell::RefCell::new(Vec::new());
        let loaded = load_models(Provider::NeuralEngine, &stop, |provider| {
            tried.borrow_mut().push(provider);
            stop.store(true, Ordering::Relaxed);
            Err::<(), _>("no Neural Engine")
        });
        assert!(loaded.is_none(), "loaded after Stop");
        assert_eq!(*tried.borrow(), [Provider::NeuralEngine]);
        tried.borrow_mut().clear();
        let loaded = load_models(Provider::Cpu, &stop, |provider| {
            tried.borrow_mut().push(provider);
            Ok::<_, ()>(())
        });
        assert!(
            loaded.is_none() && tried.borrow().is_empty(),
            "loaded after Stop"
        );
        // Not stopped, the CPU is tried after the Neural Engine failed.
        let going = AtomicBool::new(false);
        let loaded = load_models(Provider::NeuralEngine, &going, |provider| {
            tried.borrow_mut().push(provider);
            if provider == Provider::Cpu {
                Ok(())
            } else {
                Err(())
            }
        });
        assert_eq!(loaded, Some(Ok(())));
        assert_eq!(*tried.borrow(), [Provider::NeuralEngine, Provider::Cpu]);
    }

    /// Stop pressed while the last load runs, and that load fails: the scan was
    /// stopped, so no failure to load the models is reported.
    #[test]
    fn a_load_failing_after_stop_is_no_failure() {
        use rawmakase_inference::Provider;
        for preferred in [Provider::Cpu, Provider::NeuralEngine] {
            let stop = AtomicBool::new(false);
            let loaded = load_models(preferred, &stop, |provider| {
                if provider == Provider::Cpu {
                    stop.store(true, Ordering::Relaxed);
                }
                Err::<(), _>("failed")
            });
            assert!(
                loaded.is_none(),
                "{preferred:?}: a failure reported after Stop"
            );
        }
    }

    /// Runs the scan over files named for what happens to them, synchronously: an
    /// "unreadable" preview panics, a "broken" one is a read error; the models panic on
    /// a "panic" photo and fail on a "fail" one.
    fn run_over(names: &[&str]) -> Vec<Read> {
        let dir = tempfile::tempdir().unwrap();
        let photos: Vec<(PhotoId, PathBuf)> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let path = dir.path().join(format!("{i}-{n}.jpg"));
                std::fs::write(&path, n).unwrap();
                (PhotoId(i as i64 + 1), path)
            })
            .collect();
        // The photo's kind as its preview's width, for the models to tell.
        let decode = |path: &Path| -> anyhow::Result<Decoded> {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            anyhow::ensure!(!name.contains("broken"), "a read error");
            assert!(!name.contains("unreadable"), "in the decoder");
            let width = [("panic", 2), ("fail", 3)]
                .iter()
                .find(|(k, _)| name.contains(k))
                .map_or(8, |(_, w)| *w);
            Ok((image::RgbImage::new(width, 4), Some(6)))
        };
        let mut picky = |image: &RgbImage<'_>, _: Cancel<'_>| match image.width() {
            2 => panic!("in the runtime"),
            3 => Err(InferenceError::Failed("out of memory".into())),
            _ => Ok(Vec::new()),
        };
        let (tx, rx) = channel();
        run(
            &mut picky,
            decode,
            photos,
            0,
            Arc::new(AtomicBool::new(false)),
            &tx,
            &|| {},
        );
        drop(tx);
        rx.into_iter().collect()
    }

    fn of(reads: &[Read], scanned: bool) -> Vec<PhotoId> {
        reads
            .iter()
            .flat_map(|r| match r {
                Read::Scanned(s) if scanned => s.iter().map(|s| s.photo).collect(),
                Read::Skipped(s) if !scanned => s.clone(),
                _ => Vec::new(),
            })
            .collect()
    }

    /// A photo whose preview can't be decoded (a read error, a panic), or that the
    /// models fail on once, is skipped, not recorded, and the others are scanned;
    /// models failing on several photos in a row stop the scan and say why.
    #[test]
    fn one_photo_failing_is_skipped_and_failing_in_a_row_stops() {
        let reads = run_over(&["ok", "broken", "unreadable", "panic", "fail", "ok"]);
        assert_eq!(of(&reads, true), [PhotoId(1), PhotoId(6)]);
        // Recorded with the orientation the decoding turned the preview by, not one
        // read from the file again.
        assert!(reads.iter().all(|r| match r {
            Read::Scanned(s) => s.iter().all(|s| s.orientation == Some(6)),
            _ => true,
        }));
        assert_eq!(of(&reads, false), [2, 3, 4, 5].map(PhotoId));
        assert!(!reads.iter().any(|r| matches!(r, Read::Failed(_))));
        let reads = run_over(&["fail", "panic", "fail", "ok"]);
        assert!(of(&reads, true).is_empty());
        assert!(
            reads
                .iter()
                .any(|r| matches!(r, Read::Failed(why) if why.contains("in a row")))
        );
    }

    /// A small import placed before an older backlog flushes its results as soon as
    /// its own photos are read, without waiting for older photos to fill a 32-photo
    /// batch.
    #[test]
    fn a_small_import_flushes_before_older_backlog_photos_are_scanned() {
        let dir = tempfile::tempdir().unwrap();
        let names = ["ok", "broken", "ok", "ok", "ok", "ok", "ok", "ok"];
        let photos: Vec<(PhotoId, PathBuf)> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let path = dir.path().join(format!("{i}-{n}.jpg"));
                std::fs::write(&path, n).unwrap();
                (PhotoId(i as i64 + 1), path)
            })
            .collect();
        let decode = |path: &Path| -> anyhow::Result<Decoded> {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            anyhow::ensure!(!name.contains("broken"), "a read error");
            Ok((image::RgbImage::new(8, 4), Some(1)))
        };
        let (tx, rx) = channel();
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wakes_seen = wakes.clone();
        let mut called = 0usize;
        let mut flushed_before_backlog = Vec::new();
        let mut wakes_before_backlog = 0usize;
        let mut find = |_image: &RgbImage<'_>, _: Cancel<'_>| {
            called += 1;
            // Photos 1 and 3 are scanned (photo 2 is skipped), so the third call
            // to `find` is photo 4, the first backlog photo.
            if called == 3 {
                wakes_before_backlog = wakes_seen.load(Ordering::SeqCst);
                while let Ok(read) = rx.try_recv() {
                    flushed_before_backlog.push(read);
                }
            }
            Ok(Vec::new())
        };
        let wake = || {
            wakes.fetch_add(1, Ordering::SeqCst);
        };
        run(
            &mut find,
            decode,
            photos,
            3,
            Arc::new(AtomicBool::new(false)),
            &tx,
            &wake,
        );
        assert!(
            wakes_before_backlog >= 1,
            "the import boundary must wake before scanning older photos"
        );
        assert_eq!(of(&flushed_before_backlog, true), [PhotoId(1), PhotoId(3)]);
        assert_eq!(of(&flushed_before_backlog, false), [PhotoId(2)]);

        // An import larger than BATCH (32) flushes the first 32 and then the
        // remaining imported photos at the boundary before older photos run.
        let total = BATCH + 6;
        let boundary = BATCH + 2;
        let big_photos: Vec<(PhotoId, PathBuf)> = (0..total)
            .map(|i| {
                let path = dir.path().join(format!("big-{i}.jpg"));
                std::fs::write(&path, "ok").unwrap();
                (PhotoId(i as i64 + 1), path)
            })
            .collect();
        let (tx, rx) = channel();
        let mut called = 0usize;
        let mut flushed_at_boundary = Vec::new();
        let mut find_big = |_image: &RgbImage<'_>, _: Cancel<'_>| {
            called += 1;
            if called == boundary + 1 {
                while let Ok(read) = rx.try_recv() {
                    flushed_at_boundary.push(read);
                }
            }
            Ok(Vec::new())
        };
        run(
            &mut find_big,
            decode,
            big_photos,
            boundary,
            Arc::new(AtomicBool::new(false)),
            &tx,
            &|| {},
        );
        let expected: Vec<PhotoId> = (1..=boundary as i64).map(PhotoId).collect();
        assert_eq!(of(&flushed_at_boundary, true), expected);
    }
}
