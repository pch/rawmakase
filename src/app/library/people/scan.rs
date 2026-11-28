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
            let options = load_options();
            let model = models.key();
            let loaded = match &models {
                super::Models::Pack(dir) => FaceFinder::load_with(dir, &options),
                super::Models::Custom(files) => FaceFinder::load_files(files, &options),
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
            run(&mut finder, decode, &model, &photos, &stop, &tx, &*wake);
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

/// The runtime the app bundles, or the one installed beside the models, on
/// [`threads`] of the CPU.
fn load_options() -> rawmakase_inference::LoadOptions {
    let runtime = rawmakase_model_install::runtime_dir();
    rawmakase_inference::LoadOptions {
        runtime_library: rawmakase_inference::runtime::runtime_file_names()
            .iter()
            .map(|name| runtime.join(name))
            .find(|path| path.is_file()),
        threads: Some(threads()),
        provider: Some(rawmakase_inference::Provider::Cpu),
        ..Default::default()
    }
}

/// Model failures in a row that stop a scan: one photo the models fail on is skipped,
/// several in a row are the models' fault.
const FAILURES_IN_A_ROW: usize = 3;

/// Scans `photos` with `finder` (the models keyed `model`), their previews read by
/// `decode`, sending what it read to `tx` a batch at a time and calling `wake` after
/// each, until done or `stop` is raised. A photo that can't be read, or that the
/// models fail on, is skipped (tried again in a later session or after Try Again);
/// models breaking their contract, or failing on several photos in a row, stop the
/// scan with why, keeping what was read.
fn run(
    finder: &mut impl Finds,
    decode: impl Fn(&Path) -> anyhow::Result<image::RgbImage>,
    model: &str,
    photos: &[(PhotoId, PathBuf)],
    stop: &AtomicBool,
    tx: &std::sync::mpsc::Sender<Read>,
    wake: &dyn Fn(),
) {
    let mut failing = 0;
    for batch in photos.chunks(BATCH) {
        let mut scanned = Vec::new();
        let mut skipped = Vec::new();
        for (photo, path) in batch {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let stopped = match scan(finder, &decode, model, *photo, path, Cancel::new(stop)) {
                Outcome::Scanned(read) => {
                    failing = 0;
                    scanned.push(read);
                    None
                }
                Outcome::Skipped => {
                    skipped.push(*photo);
                    None
                }
                Outcome::ModelFailed(why) => {
                    skipped.push(*photo);
                    failing += 1;
                    (failing >= FAILURES_IN_A_ROW).then(|| {
                        format!("the face models failed on {failing} photos in a row: {why}")
                    })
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
        }
        if tx.send(Read::Scanned(scanned)).is_err() || tx.send(Read::Skipped(skipped)).is_err() {
            return;
        }
        wake();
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

/// What `finder`, the models keyed `model`, finds in the file at `path`, its preview
/// read by `decode`. A file whose preview can't be decoded (an error or a panic) is
/// skipped, not recorded: a read error must not become a photo without faces for good,
/// so it is tried again at the next check of which photos are online or in a later
/// session.
fn scan(
    finder: &mut impl Finds,
    decode: &impl Fn(&Path) -> anyhow::Result<image::RgbImage>,
    model: &str,
    photo: PhotoId,
    path: &Path,
    cancel: Cancel<'_>,
) -> Outcome {
    if !crate::catalog_session::background::can_read(path) {
        return Outcome::Skipped;
    }
    let Ok(before) = Identity::read(path) else {
        return Outcome::Skipped;
    };
    // Upright, as the Library shows it: faces are kept in that frame.
    let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode(path)));
    let (faces, size) = match decoded {
        Err(_) | Ok(Err(_)) => return Outcome::Skipped,
        Ok(Ok(image)) => {
            let size = image.dimensions();
            match RgbImage::new(
                image.width() as usize,
                image.height() as usize,
                image.as_raw(),
            ) {
                Err(_) => (Vec::new(), size),
                Ok(view) => {
                    let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        finder.find(&view, cancel)
                    }));
                    match found {
                        Ok(Ok(faces)) => (faces, size),
                        Ok(Err(rawmakase_inference::InferenceError::Cancelled)) => {
                            return Outcome::Skipped;
                        }
                        Ok(Err(e @ rawmakase_inference::InferenceError::ModelInvalid(_))) => {
                            return Outcome::Broken(e.to_string());
                        }
                        Ok(Err(e)) => return Outcome::ModelFailed(e.to_string()),
                        Err(_) => {
                            return Outcome::ModelFailed("they stopped unexpectedly".into());
                        }
                    }
                }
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
mod tests {
    use super::*;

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
        let stop = AtomicBool::new(false);
        run(&mut Picky, decode, "m", &photos, &stop, &tx, &|| {});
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
}
