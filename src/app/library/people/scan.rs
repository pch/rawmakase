//! Finding the faces in photos, in the background: a thread of its own loads the
//! models once and reads each photo's embedded preview (the Library's thumbnail
//! source, never a demosaic), a batch at a time. Each photo's file is read before
//! and after: one that changed meanwhile, or can't be read now (offline, no
//! permission), keeps nothing and is tried again later.
use crate::catalog::{FaceScan, FoundFace, PhotoId};
use crate::storage::Identity;
use rawmakase_cancel::Cancel;
use rawmakase_faces::{FaceFinder, RgbImage};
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
pub(super) fn threads() -> usize {
    std::thread::available_parallelism()
        .map_or(2, usize::from)
        .div_ceil(3)
        .clamp(1, 4)
}

/// What the thread says.
pub(super) enum Read {
    /// Photos scanned: what each file showed, with the file as it was read.
    Scanned(Vec<FaceScan>),
    /// Photos that couldn't be read now; tried again when their files may be back.
    Skipped(Vec<PhotoId>),
    /// The models could not be loaded: nothing is scanned.
    Failed(String),
}

/// A scan under way. Dropping it stops the thread after the photo it is on.
pub(super) struct Scan {
    rx: Receiver<Read>,
    cancel: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Photos to scan, and those done.
    pub(super) total: usize,
    pub(super) done: usize,
    /// The session's structural generation it started at: photos moved or removed
    /// since, what it reads may be of other photos.
    pub(super) generation: u64,
}

impl Scan {
    /// Scans `photos` with `models`, calling `wake` after each batch.
    pub(super) fn start(
        photos: Vec<(PhotoId, PathBuf)>,
        models: super::Models,
        generation: u64,
        wake: crate::catalog_session::Wake,
    ) -> Self {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let total = photos.len();
        let thread = crate::raw::spawn_background(move || {
            // Before the models load: their threads take this one's.
            utility_thread();
            let model = models.key();
            let load = |provider| {
                let options = load_options(provider);
                match &models {
                    super::Models::Pack(dir) => FaceFinder::load_with(dir, &options),
                    super::Models::Custom(files) => FaceFinder::load_files(files, &options),
                }
            };
            // The Neural Engine where there is one, else the CPU.
            let loaded = match preferred_provider() {
                rawmakase_inference::Provider::Cpu => load(rawmakase_inference::Provider::Cpu),
                provider => load(provider).or_else(|_| load(rawmakase_inference::Provider::Cpu)),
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
            let decode = |path: &Path| crate::app::library::thumbnail_of(path, EDGE);
            run(&mut finder, decode, &model, photos, stop, &tx, &*wake);
        });
        Self {
            rx,
            cancel,
            thread: Some(thread),
            total,
            done: 0,
            generation,
        }
    }

    /// A scan that has read `reads` and ended, for the tests.
    #[cfg(test)]
    pub(super) fn finished(reads: Vec<Read>, generation: u64) -> Self {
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
        }
    }

    /// What was read since the last call, and whether the thread is done (finished,
    /// failed, stopped or gone after a panic).
    pub(super) fn poll(&mut self) -> (Vec<Read>, bool) {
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
    pub(super) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Stops it and hands its thread over, to wait for at exit.
    pub(super) fn stop(mut self) -> Option<std::thread::JoinHandle<()>> {
        self.cancel();
        self.thread.take()
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// What the models are asked to run on: on Apple Silicon the Neural Engine, through
/// CoreML limited to the CPU and the Neural Engine, which frees the CPU and uses less
/// power (the embedder stays on the CPU: [`FaceFinder::load_with`]); elsewhere the
/// CPU. Measured on an M4 Pro over 60 CR3 and DNG photos: 17 ms and 36 ms of CPU time
/// a photo, against 25 ms and 70 ms on the CPU alone.
fn preferred_provider() -> rawmakase_inference::Provider {
    // The CPU alone, to measure against.
    #[cfg(test)]
    if std::env::var("RAWMAKASE_FACE_PROVIDER").as_deref() == Ok("CPU") {
        return rawmakase_inference::Provider::Cpu;
    }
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

/// The runtime the app bundles, or the one installed beside the models, on
/// [`threads`] of the CPU, asked to run on `provider`.
fn load_options(provider: rawmakase_inference::Provider) -> rawmakase_inference::LoadOptions {
    let runtime = rawmakase_model_install::runtime_dir();
    rawmakase_inference::LoadOptions {
        runtime_library: rawmakase_inference::runtime::runtime_file_names()
            .iter()
            .map(|name| runtime.join(name))
            .find(|path| path.is_file()),
        threads: Some(threads()),
        provider: Some(provider),
        ..Default::default()
    }
}

/// Model failures in a row that stop a scan: one photo the models fail on is skipped,
/// several in a row are the models' fault.
const FAILURES_IN_A_ROW: usize = 3;

/// Scans `photos` with `finder` (the models keyed `model`), their previews read by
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
    finder: &mut impl Finds,
    decode: impl Fn(&Path) -> anyhow::Result<image::RgbImage> + Send + 'static,
    model: &str,
    photos: Vec<(PhotoId, PathBuf)>,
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
    let mut scanned = Vec::new();
    let mut skipped = Vec::new();
    for (photo, path, p) in prepared {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let stopped = match finish(finder, model, photo, &path, p, Cancel::new(&stop)) {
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
        if scanned.len() + skipped.len() >= BATCH {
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

/// A photo read for the models: skipped (it can't be read now, or its preview can't be
/// decoded), or its file as it was before its preview was decoded, and the preview.
enum Prepared {
    Skipped,
    Ready {
        before: Identity,
        image: image::RgbImage,
    },
}

/// Reads the photo at `path` for the models, its preview decoded by `decode`. A file
/// whose preview can't be decoded (an error or a panic) is skipped, not recorded: a
/// read error must not become a photo without faces for good, so it is tried again
/// at the next check of which photos are online or in a later session.
fn prepare(decode: &impl Fn(&Path) -> anyhow::Result<image::RgbImage>, path: &Path) -> Prepared {
    if !crate::catalog_session::background::can_read(path) {
        return Prepared::Skipped;
    }
    let Ok(before) = Identity::read(path) else {
        return Prepared::Skipped;
    };
    // Upright, as the Library shows it: faces are kept in that frame.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode(path))) {
        Ok(Ok(image)) => Prepared::Ready { before, image },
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

/// What finds the faces in an image: the models, or a stand-in in the tests.
trait Finds {
    fn find(
        &mut self,
        image: &RgbImage<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Vec<rawmakase_faces::Face>, rawmakase_inference::InferenceError>;
}

impl Finds for FaceFinder {
    fn find(
        &mut self,
        image: &RgbImage<'_>,
        cancel: Cancel<'_>,
    ) -> Result<Vec<rawmakase_faces::Face>, rawmakase_inference::InferenceError> {
        FaceFinder::find(self, image, cancel)
    }
}

/// What `finder`, the models keyed `model`, finds in photo `photo`'s file at `path`,
/// read as `prepared`: recorded only if the file is still as it was read.
fn finish(
    finder: &mut impl Finds,
    model: &str,
    photo: PhotoId,
    path: &Path,
    prepared: Prepared,
    cancel: Cancel<'_>,
) -> Outcome {
    let Prepared::Ready { before, image } = prepared else {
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
            let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                finder.find(&view, cancel)
            }));
            match found {
                Ok(Ok(faces)) => faces,
                Ok(Err(rawmakase_inference::InferenceError::Cancelled)) => {
                    return Outcome::Skipped;
                }
                Ok(Err(e @ rawmakase_inference::InferenceError::ModelInvalid(_))) => {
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
        model: model.to_string(),
        identity: before,
        size,
        orientation: crate::exif::orientation(path).unwrap_or(1),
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
pub(super) mod tests {
    use super::*;

    /// One photo read and scanned on this thread.
    fn scan(
        finder: &mut impl Finds,
        decode: &impl Fn(&Path) -> anyhow::Result<image::RgbImage>,
        model: &str,
        photo: PhotoId,
        path: &Path,
        cancel: Cancel<'_>,
    ) -> Outcome {
        finish(finder, model, photo, path, prepare(decode, path), cancel)
    }

    /// Models that answer with something they shouldn't, as one's own files may.
    struct Broken;
    impl Finds for Broken {
        fn find(
            &mut self,
            _: &RgbImage<'_>,
            _: Cancel<'_>,
        ) -> Result<Vec<rawmakase_faces::Face>, rawmakase_inference::InferenceError> {
            Err(rawmakase_inference::InferenceError::ModelInvalid(
                "the embedder answered with shape [1, 3]".into(),
            ))
        }
    }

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
        let decode = |path: &Path| crate::app::library::thumbnail_of(path, EDGE);
        let read = scan(
            &mut Broken,
            &decode,
            "m",
            PhotoId(1),
            &path,
            Cancel::new(&stop),
        );
        assert!(matches!(read, Outcome::Broken(why) if why.contains("[1, 3]")));
    }

    /// Models that fail on some photos: by the file's name.
    struct Picky;
    impl Finds for Picky {
        fn find(
            &mut self,
            image: &RgbImage<'_>,
            _: Cancel<'_>,
        ) -> Result<Vec<rawmakase_faces::Face>, rawmakase_inference::InferenceError> {
            // The stand-in decoder makes "panic" photos 2 pixels wide, "fail" ones 3.
            match image.width() {
                2 => panic!("in the runtime"),
                3 => Err(rawmakase_inference::InferenceError::Failed(
                    "out of memory".into(),
                )),
                _ => Ok(Vec::new()),
            }
        }
    }

    /// Runs the scan over files named for what happens to them, synchronously.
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
        let decode = |path: &Path| -> anyhow::Result<image::RgbImage> {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name.contains("unreadable") {
                panic!("in the decoder");
            }
            if name.contains("broken") {
                anyhow::bail!("a read error");
            }
            let width = if name.contains("panic") {
                2
            } else if name.contains("fail") {
                3
            } else {
                8
            };
            Ok(image::RgbImage::new(width, 4))
        };
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        run(&mut Picky, decode, "m", photos, stop, &tx, &|| {});
        drop(tx);
        rx.into_iter().collect()
    }

    fn scanned(reads: &[Read]) -> Vec<PhotoId> {
        reads
            .iter()
            .flat_map(|r| match r {
                Read::Scanned(s) => s.iter().map(|s| s.photo).collect(),
                _ => Vec::new(),
            })
            .collect()
    }

    /// A preview that fails to decode (a read error, say) skips its photo: it is tried
    /// again later rather than recorded as a photo without faces.
    #[test]
    fn a_preview_that_fails_to_decode_skips_its_photo() {
        let reads = run_over(&["ok", "broken"]);
        assert_eq!(scanned(&reads), [PhotoId(1)]);
        let skipped: Vec<PhotoId> = reads
            .iter()
            .flat_map(|r| match r {
                Read::Skipped(s) => s.clone(),
                _ => Vec::new(),
            })
            .collect();
        assert_eq!(skipped, [PhotoId(2)]);
    }

    /// A photo whose preview can't be decoded, or that the models fail on once, is
    /// skipped and the others are scanned; models failing on several photos in a row
    /// stop the scan and say why.
    #[test]
    fn one_photo_failing_is_skipped_and_failing_in_a_row_stops() {
        let reads = run_over(&["ok", "unreadable", "panic", "fail", "ok"]);
        assert_eq!(scanned(&reads), [PhotoId(1), PhotoId(5)]);
        assert!(!reads.iter().any(|r| matches!(r, Read::Failed(_))));
        let reads = run_over(&["fail", "panic", "fail", "ok"]);
        assert!(scanned(&reads).is_empty());
        assert!(
            reads
                .iter()
                .any(|r| matches!(r, Read::Failed(why) if why.contains("in a row")))
        );
    }

    /// How long reading the previews of the files `RAWMAKASE_FACE_IMAGES` names takes,
    /// and what each preview is: a measurement. Run with `--release --ignored
    /// --nocapture`.
    #[test]
    #[ignore = "needs photos; a measurement"]
    fn time_reading_previews() {
        let paths = std::env::var_os("RAWMAKASE_FACE_IMAGES").expect("RAWMAKASE_FACE_IMAGES");
        let mut total = std::time::Duration::ZERO;
        let mut n = 0;
        for path in std::env::split_paths(&paths) {
            let start = std::time::Instant::now();
            let image = crate::app::library::thumbnail_of(&path, EDGE);
            let took = start.elapsed();
            total += took;
            n += 1;
            let ext = path
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let raw = crate::raw::thumbnail_reaching_from_file(&path, EDGE).map(|i| i.dimensions());
            eprintln!(
                "{ext} {:?} from {:?} in {took:.1?}",
                image.map(|i| i.dimensions()).ok(),
                raw.ok()
            );
        }
        eprintln!(
            "{n} previews in {total:.2?}: {:.1} per second",
            n as f64 / total.as_secs_f64()
        );
    }

    fn view(i: &image::RgbImage) -> RgbImage<'_> {
        RgbImage::new(i.width() as usize, i.height() as usize, i.as_raw()).unwrap()
    }

    /// The process's CPU time so far, user and system, for the measurements.
    #[cfg(unix)]
    pub(in crate::app::library::people) fn cpu_time() -> std::time::Duration {
        // SAFETY: getrusage fills the struct it is given and reads nothing else.
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        let t = |v: libc::timeval| {
            std::time::Duration::from_secs(v.tv_sec as u64)
                + std::time::Duration::from_micros(v.tv_usec as u64)
        };
        t(usage.ru_utime) + t(usage.ru_stime)
    }

    /// Not read here: zero.
    #[cfg(not(unix))]
    pub(in crate::app::library::people) fn cpu_time() -> std::time::Duration {
        std::time::Duration::ZERO
    }

    /// The models on the CPU and on the Neural Engine (CoreML, CPU and Neural Engine
    /// only) over the previews of the files `RAWMAKASE_FACE_IMAGES` names: time and the
    /// process's CPU time per photo, faces found, and how alike the two embeddings of
    /// each face found by both are. A measurement: `--release --ignored --nocapture`,
    /// with `RAWMAKASE_FACE_MODELS` and `RAWMAKASE_ORT_LIB`.
    #[test]
    #[ignore = "needs the face models, an ONNX Runtime and photos; a measurement"]
    fn compare_cpu_and_neural_engine() {
        let dir = PathBuf::from(std::env::var("RAWMAKASE_FACE_MODELS").unwrap());
        let paths = std::env::var_os("RAWMAKASE_FACE_IMAGES").unwrap();
        let images: Vec<image::RgbImage> = std::env::split_paths(&paths)
            .filter_map(|p| crate::app::library::thumbnail_of(&p, EDGE).ok())
            .collect();
        let stop = AtomicBool::new(false);
        let mut found = Vec::new();
        for provider in [
            rawmakase_inference::Provider::Cpu,
            rawmakase_inference::Provider::NeuralEngine,
        ] {
            let options = rawmakase_inference::LoadOptions {
                provider: Some(provider),
                threads: Some(threads()),
                ..Default::default()
            };
            let load = std::time::Instant::now();
            let mut finder = FaceFinder::load_with(&dir, &options).unwrap();
            let loaded = load.elapsed();
            // Once to warm up, then measured.

            finder.find(&view(&images[0]), Cancel::new(&stop)).unwrap();
            let (start, cpu) = (std::time::Instant::now(), cpu_time());
            let faces: Vec<Vec<rawmakase_faces::Face>> = images
                .iter()
                .map(|i| finder.find(&view(i), Cancel::new(&stop)).unwrap())
                .collect();
            let (took, cpu) = (start.elapsed(), cpu_time() - cpu);
            let n = images.len() as f64;
            eprintln!(
                "{}: loaded in {loaded:.2?}; {:.1} ms a photo, CPU {:.1} ms a photo ({:.0}% of a core); {} faces",
                provider.name(),
                took.as_secs_f64() * 1000. / n,
                cpu.as_secs_f64() * 1000. / n,
                100. * cpu.as_secs_f64() / took.as_secs_f64(),
                faces.iter().map(Vec::len).sum::<usize>()
            );
            found.push(faces);
        }
        let mut similarities = Vec::new();
        let mut unmatched = 0;
        for (cpu, ne) in found[0].iter().zip(&found[1]) {
            for a in cpu {
                let twin = ne.iter().find(|b| {
                    let d = (0..4)
                        .map(|k| (a.bbox[k] - b.bbox[k]).abs())
                        .fold(0., f32::max);
                    d < 0.01
                });
                match twin {
                    Some(b) => similarities.push(
                        1. - rawmakase_faces::embed::cosine_distance(&a.embedding, &b.embedding),
                    ),
                    None => unmatched += 1,
                }
            }
        }
        similarities.sort_by(f32::total_cmp);
        let mean = similarities.iter().sum::<f32>() / similarities.len().max(1) as f32;
        let at = |q: f32| {
            similarities
                .get(((similarities.len() as f32 - 1.) * q) as usize)
                .copied()
                .unwrap_or(f32::NAN)
        };
        eprintln!(
            "embeddings of {} faces found by both: similarity min {:.4}, 5th percentile {:.4}, median {:.4}, mean {:.4}; {} below 0.98; {unmatched} found on the CPU only",
            similarities.len(),
            at(0.),
            at(0.05),
            at(0.5),
            mean,
            similarities.iter().filter(|s| **s < 0.98).count()
        );
    }
}
