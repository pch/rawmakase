//! Headless desktop orchestration for AI Film Dust Removal:
//! - [`Installer`]: downloads, verifies and removes the pinned `gradusnikov/film-dust`
//!   `v0.2.0` model pack (`r8-rgb-syn`, 3-channel RGB + monochrome) on its own thread
//!   via `rawmakase-install`.
//! - [`detect_on_image`]: prepares linear transmission RGB (or 1-channel intensity for
//!   v1 packs) from exact SilverFast 16-bit scanner samples when within contract, else
//!   camera-gain RAW or linear rendered RGB, runs `rawmakase-dust` tile by tile through
//!   `rawmakase-inference`'s shared runtime, computes SciPy-exact contrast on candidates,
//!   and prepares the sparse [`DustMap`] for `mask_assets`, where the editor publishes
//!   it once it accepts the result, so saved edits render without the model installed.
use crate::app::shell::host::Wake;
use crate::app::task::lifecycle::Stopping;
use crate::app::worker::Event;
use crate::camera_data::CameraImage;
use crate::model::film_dust::FilmDustAsset;
use crate::model_install::{InstallError, Progress};
use crate::storage::dust_maps::{self, DustCandidate, DustMap};
use crate::storage::mask_assets;
use rawmakase_cancel::Cancel;
use rawmakase_dust::{DustModel, Pack, intensity, operating, pack, tiler};
use rawmakase_inference::runtime::{LoadOptions, Provider};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc::Sender};
use std::time::Duration;

/// Output of a completed off-thread AI film dust detection run.
#[derive(Clone, Debug)]
pub struct Detected {
    /// What the edit keeps; its `id` is `map`'s.
    pub asset: FilmDustAsset,
    pub candidates: usize,
    /// The encoded dust map, not in `mask_assets` yet: whoever accepts the result
    /// publishes it ([`mask_assets::publish`]). A stale result is dropped with its
    /// map, which leaves nothing in the store for it to take from a later run
    /// that found the same map.
    pub map: mask_assets::Prepared,
}

/// Lock-free tile progress `(done, total)` updated while detection runs.
#[derive(Default)]
pub struct DetectProgress {
    done: AtomicUsize,
    total: AtomicUsize,
}

impl DetectProgress {
    pub fn set(&self, done: usize, total: usize) {
        self.total.store(total, Ordering::Relaxed);
        self.done.store(done, Ordering::Relaxed);
    }
    pub fn get(&self) -> (usize, usize) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }
}

/// The AI Film Dust model pack on disk and any install/removal or detection in progress.
pub struct Installer {
    dir: PathBuf,
    seen: std::cell::Cell<Option<(std::time::Instant, bool)>>,
    progress: Option<Arc<Progress>>,
    /// The install's thread, or the removal's: one or the other, never both
    /// ([`Installer::busy`]). The exit sequence waits for it.
    thread: Option<std::thread::JoinHandle<()>>,
    /// Active or recently cancelled ONNX detection threads, joined before model
    /// removal and under the shared exit deadline so ONNX Runtime never tears down
    /// underneath a running call.
    detect_threads: Vec<std::thread::JoinHandle<()>>,
    removing: bool,
    failed: Option<String>,
}

impl Installer {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            seen: Default::default(),
            progress: None,
            thread: None,
            detect_threads: Vec::new(),
            removing: false,
            failed: None,
        }
    }
    /// Tracks an ONNX detection thread so shutdown and model removal wait for it.
    pub fn track_detect(&mut self, handle: std::thread::JoinHandle<()>) {
        self.detect_threads.retain(|h| !h.is_finished());
        self.detect_threads.push(handle);
    }
    /// Default pack directory under this computer's local data folder.
    pub fn default_dir() -> PathBuf {
        pack::dir(&crate::environment::local_data_dir())
    }
    pub fn installed(&self) -> bool {
        if self.removing {
            return false;
        }
        match self.seen.get() {
            Some((at, installed)) if at.elapsed() < Duration::from_secs(1) => installed,
            _ => {
                let installed = pack::is_installed_in(&self.dir);
                self.seen.set(Some((std::time::Instant::now(), installed)));
                installed
            }
        }
    }
    fn forget(&self) {
        self.seen.set(None);
    }
    pub fn path(&self) -> Option<PathBuf> {
        self.installed().then(|| self.dir.clone())
    }
    pub fn busy(&self) -> bool {
        self.progress.is_some() || self.removing
    }
    pub fn progress(&self) -> Option<(u64, u64)> {
        self.progress.as_ref().map(|p| (p.fetched(), pack::bytes()))
    }
    pub fn cancel(&mut self) {
        if let Some(p) = &self.progress {
            p.cancel();
        }
    }
    pub fn failure(&self) -> Option<&str> {
        self.failed.as_deref()
    }
    pub fn finished(&mut self, result: &Result<(), InstallError>) {
        self.progress = None;
        self.thread = None;
        self.failed = match result {
            Ok(()) | Err(InstallError::Cancelled) => None,
            Err(e) => Some(e.to_string()),
        };
        self.forget();
    }
    /// Starts downloading (or importing from `import`) the pinned model pack.
    pub fn install(&mut self, import: Option<PathBuf>, tx: Sender<Event>, wake: Wake) {
        if self.busy() || self.installed() {
            return;
        }
        let progress = Arc::new(Progress::default());
        self.progress = Some(progress.clone());
        self.failed = None;
        let dir = self.dir.clone();
        let spawned = std::thread::Builder::new()
            .name("film-dust-model-install".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    crate::model_install::install(
                        &dir,
                        &pack::files(),
                        import.as_deref(),
                        &progress,
                    )
                }))
                .unwrap_or_else(|_| {
                    Err(InstallError::Failed(
                        "the install stopped unexpectedly".into(),
                    ))
                });
                let _ = tx.send(Event::FilmDustModelInstalled(result));
                wake();
            });
        match spawned {
            Ok(handle) => self.thread = Some(handle),
            Err(e) => {
                // Progress is cleared so the drawer offers Retry beside the reason.
                self.progress = None;
                self.failed = Some(format!("could not start the install: {e}"));
            }
        }
    }
    pub fn stop(&mut self) -> Vec<Stopping> {
        self.cancel();
        let mut stopping = vec![Stopping::new(self.thread.take())];
        stopping.extend(
            self.detect_threads
                .drain(..)
                .map(|h| Stopping::new(Some(h))),
        );
        stopping
    }
    pub fn remove(&mut self, tx: Sender<Event>, wake: Wake) {
        if self.busy() || !self.installed() {
            return;
        }
        self.removing = true;
        let dir = self.dir.clone();
        let pending = std::mem::take(&mut self.detect_threads);
        // Kept for [`Installer::stop`]: the removal's thread now holds the detection
        // threads' handles, so the exit sequence waits for them through it.
        self.thread = Some(crate::app::task::spawn_joinable(
            tx,
            wake,
            move |tx| {
                // Wait for any cancelled detection thread to drop its ONNX session
                // before deleting the model files from disk.
                for handle in pending {
                    let _ = handle.join();
                }
                let result = std::fs::remove_dir_all(&dir)
                    .or_else(|e| {
                        if e.kind() == std::io::ErrorKind::NotFound {
                            Ok(())
                        } else {
                            Err(e)
                        }
                    })
                    .map_err(|e| e.to_string());
                let _ = tx.send(Event::FilmDustModelRemoved(result));
            },
            |tx, message| {
                let _ = tx.send(Event::FilmDustModelRemoved(Err(message)));
            },
        ));
    }
    pub fn removed(&mut self) {
        self.removing = false;
        self.thread = None;
        self.forget();
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_test_progress(&mut self, fetched: u64) {
        let p = Arc::new(Progress::default());
        p.report(fetched);
        self.progress = Some(p);
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_test_failure(&mut self, why: impl Into<String>) {
        self.failed = Some(why.into());
    }
}

/// The file a detection reads exact scanner samples from: the photo's path, and
/// the file as it was when `image` was decoded from it (`Document::image_file`).
#[derive(Clone, Debug)]
pub struct ScanFile {
    pub path: PathBuf,
    pub decoded_from: crate::storage::Identity,
}

/// Whether the pack opened from the app's model folder is the release this build
/// pins. [`Pack::open`] checks the weights against the manifest beside them, and
/// the install receipt checks sizes, so a manifest edited without changing its
/// length passes both: its tiling would then drive detection.
fn pinned(opened: &Pack) -> Result<(), String> {
    if opened.digest == pack::MANIFEST_FILE.sha256 {
        return Ok(());
    }
    Err(
        "the installed dust model is not the release this version uses; remove the model and \
         download it again"
            .into(),
    )
}

/// Runs AI dust detection on `image` (and `scan`, its file, when known, for exact
/// SilverFast scanner samples), computes SciPy-exact local grain contrast on all
/// candidate pixels ≥ `CANDIDATE_FLOOR`, and prepares the resulting sparse
/// [`DustMap`] for `mask_assets` ([`Detected::map`]).
pub fn detect_on_image(
    scan: Option<&ScanFile>,
    image: &CameraImage,
    pack_dir: &Path,
    runtime_candidates: &[PathBuf],
    cancel: Cancel<'_>,
    progress: &Arc<DetectProgress>,
    wake: &Wake,
) -> Result<Detected, String> {
    let opened = Pack::open(pack_dir).map_err(|e| e.to_string())?;
    pinned(&opened)?;
    detect_with_pack(
        opened,
        scan,
        image,
        runtime_candidates,
        cancel,
        progress,
        wake,
    )
}

/// [`detect_on_image`] with a pack already opened, whichever release it is.
fn detect_with_pack(
    pack: Pack,
    scan: Option<&ScanFile>,
    image: &CameraImage,
    runtime_candidates: &[PathBuf],
    cancel: Cancel<'_>,
    progress: &Arc<DetectProgress>,
    wake: &Wake,
) -> Result<Detected, String> {
    let manifest_sha256 = pack.digest.clone();
    let tiling = pack.contract.tiling;
    let input_channels = pack.contract.input.channels;
    let (w, h) = (image.width as usize, image.height as usize);
    if w == 0 || h == 0 || image.pixels.len() != w * h {
        return Err("the photo has no full-resolution pixels yet".into());
    }
    // A frame the dust map can't be kept for is refused here, before the model
    // runs over all of it.
    dust_maps::frame_pixels(image.width, image.height)
        .map_err(|_| "this photo is too large for AI dust detection".to_string())?;
    let PreparedInputs {
        model_input,
        intensity,
        within_contract,
    } = prepare_inputs(scan, image, input_channels, cancel)?;
    cancel
        .check("Detection cancelled")
        .map_err(|e| e.to_string())?;

    let options = LoadOptions {
        runtime: runtime_candidates.to_vec(),
        provider: Some(Provider::Cpu),
        threads: None,
    };
    let mut model = DustModel::load(pack, &options).map_err(|e| e.to_string())?;
    let mut on_progress = |done: usize, total: usize| {
        progress.set(done, total);
        wake();
    };
    let confidence = tiler::run_frame_channels(
        &mut model,
        &model_input,
        input_channels,
        w,
        h,
        tiling,
        cancel,
        &mut on_progress,
    )
    .map_err(|e| e.to_string())?;
    let intensity = intensity.unwrap_or(model_input);
    cancel
        .check("Detection cancelled")
        .map_err(|e| e.to_string())?;

    let raw_cands = operating::extract_candidates(
        &confidence,
        &intensity,
        w,
        h,
        operating::CANDIDATE_FLOOR,
        dust_maps::MAX_CANDIDATES,
        cancel,
    )
    .map_err(|e| e.to_string())?;
    let candidates: Vec<DustCandidate> = raw_cands
        .into_iter()
        .map(|c| DustCandidate {
            index: c.index,
            confidence: c.confidence,
            contrast: c.contrast,
        })
        .collect();
    let count = candidates.len();
    let map = DustMap {
        width: image.width,
        height: image.height,
        candidates,
    };
    let bitmap = dust_maps::encode(&map).map_err(|e| format!("{e:#}"))?;
    let map = mask_assets::prepare(bitmap).map_err(|e| format!("{e:#}"))?;
    cancel
        .check("Detection cancelled")
        .map_err(|e| e.to_string())?;
    Ok(Detected {
        asset: FilmDustAsset {
            id: map.id().to_string(),
            width: image.width,
            height: image.height,
            manifest_sha256,
            within_contract,
            unknown: Default::default(),
        },
        candidates: count,
        map,
    })
}

/// What [`prepare_inputs`] hands the model and the contrast filter.
struct PreparedInputs {
    model_input: Vec<f32>,
    intensity: Option<Vec<f32>>,
    /// Whether these are a SilverFast scan's exact samples, the model's contract.
    within_contract: bool,
}

/// Prepares model input and contrast-filter intensity for `detect_on_image`.
/// When `input_channels == 3`, `model_input` is planar `[3, H, W]` linear RGB and
/// `intensity` holds the 1-channel `[H, W]` intensity used by the contrast filter.
/// When `input_channels == 1`, `model_input` is already the 1-channel intensity and
/// `intensity` is `None`.
///
/// Scanner samples are read from `scan`'s file again, so they count only while
/// that file is still the one `image` was decoded from: a scan of the same size
/// written over it meanwhile would put another frame's dust on this photo. A file
/// that changed, or whose identity can't be read, falls back to `image`'s pixels.
fn prepare_inputs(
    scan: Option<&ScanFile>,
    image: &CameraImage,
    input_channels: usize,
    cancel: Cancel<'_>,
) -> Result<PreparedInputs, String> {
    let unchanged = |file: &ScanFile| {
        crate::storage::Identity::read(&file.path).is_ok_and(|now| now == file.decoded_from)
    };
    if let Some(file) = scan.filter(|file| unchanged(file)) {
        match crate::raster::scanner::read_contract(&file.path, cancel) {
            Err(_) if cancel.is_cancelled() => return Err("Detection cancelled".into()),
            // Asked again once the samples are read: they are the decoded file's
            // only if it was that file before the read and after it.
            _ if !unchanged(file) => {}
            Ok(Some(scan)) if (scan.width, scan.height) == (image.width, image.height) => {
                if input_channels == 3
                    && let (Some(rgb), Some(values)) = (
                        intensity::rgb_from_samples(&scan.samples, scan.channels),
                        intensity::from_samples(&scan.samples, scan.channels),
                    )
                {
                    return Ok(PreparedInputs {
                        model_input: rgb,
                        intensity: Some(values),
                        within_contract: true,
                    });
                }
                if input_channels == 1
                    && let Some(values) = intensity::from_samples(&scan.samples, scan.channels)
                {
                    return Ok(PreparedInputs {
                        model_input: values,
                        intensity: None,
                        within_contract: true,
                    });
                }
            }
            Ok(_) | Err(_) => {}
        }
    }
    if !image.metadata.is_rendered() {
        if input_channels == 3 {
            let (rgb, values, _) = intensity::rgb_from_camera_rgb(&image.pixels, image.metadata.wb);
            return Ok(PreparedInputs {
                model_input: rgb,
                intensity: Some(values),
                within_contract: false,
            });
        }
        let (values, _) = intensity::from_camera_rgb(&image.pixels, image.metadata.wb);
        return Ok(PreparedInputs {
            model_input: values,
            intensity: None,
            within_contract: false,
        });
    }
    // Rendered non-SilverFast scans carry pseudo-scene values in `CameraImage::pixels`;
    // invert back to linear file values before computing transmission samples.
    let linear: Vec<[f32; 3]> = image
        .pixels
        .iter()
        .map(|p| crate::develop::rendered::rendered_from_scene(*p))
        .collect();
    if input_channels == 3 {
        return Ok(PreparedInputs {
            model_input: intensity::rgb_from_linear_rgb(&linear),
            intensity: Some(intensity::from_linear_rgb(&linear)),
            within_contract: false,
        });
    }
    Ok(PreparedInputs {
        model_input: intensity::from_linear_rgb(&linear),
        intensity: None,
        within_contract: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::task::wait_for;

    fn installed_pack() -> (tempfile::TempDir, Installer) {
        let dir = tempfile::tempdir().unwrap();
        let files = pack::files();
        for file in &files {
            std::fs::File::create(dir.path().join(file.name))
                .unwrap()
                .set_len(file.size_bytes)
                .unwrap();
        }
        std::fs::write(
            dir.path().join(rawmakase_pack::RECEIPT),
            rawmakase_pack::receipt(&files),
        )
        .unwrap();
        let installer = Installer::new(dir.path().to_path_buf());
        assert!(installer.installed());
        (dir, installer)
    }

    /// Removing the model hands the detection threads to the removal's thread, so
    /// the exit sequence must be given that thread to wait for.
    #[test]
    fn a_removal_waiting_for_detection_is_waited_for_at_exit() {
        let (dir, mut installer) = installed_pack();
        let (release, held) = std::sync::mpsc::channel::<()>();
        installer.track_detect(std::thread::spawn(move || {
            let _ = held.recv();
        }));
        let (tx, rx) = std::sync::mpsc::channel();
        installer.remove(tx, crate::app::shell::host::noop_wake());
        assert!(installer.busy());

        let waited = wait_for(installer.stop(), Duration::from_millis(100));
        assert_eq!(waited.detached, 1, "the removal is still joining detection");
        assert!(dir.path().exists(), "the pack stays while detection runs");

        release.send(()).unwrap();
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Event::FilmDustModelRemoved(Ok(()))) => {}
            _ => panic!("the removal did not report"),
        }
        installer.removed();
        assert!(!installer.busy() && !installer.installed());
    }

    /// A 96 × 64 scan SilverFast declares a linear negative, every sample `value`.
    fn silverfast_scan(path: &Path, value: u16) {
        use tiff::encoder::{TiffEncoder, colortype};
        use tiff::tags::Tag;
        let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:Silverfast="LSI/" Silverfast:HDRScan="Yes" Silverfast:Gamma="1" Silverfast:GammaMakernotes="1" Silverfast:Negative="Yes"/></rdf:RDF></x:xmpmeta>"#;
        let mut tiff = TiffEncoder::new(std::fs::File::create(path).unwrap()).unwrap();
        let mut image = tiff.new_image::<colortype::RGB16>(96, 64).unwrap();
        image
            .encoder()
            .write_tag(Tag::Software, "SilverFast 9.2.9")
            .unwrap();
        image
            .encoder()
            .write_tag(Tag::Unknown(700), xmp.as_bytes())
            .unwrap();
        image.write_data(&vec![value; 96 * 64 * 3]).unwrap();
    }

    /// Scanner samples are read from the file again, so they are the photo's only
    /// while the file is the one the photo was decoded from.
    #[test]
    fn scanner_samples_count_only_from_the_file_the_photo_was_decoded_from() {
        use crate::camera_data::{Metadata, Source};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scan.tif");
        silverfast_scan(&path, 40_000);
        let scan = ScanFile {
            decoded_from: crate::storage::Identity::read(&path).unwrap(),
            path: path.clone(),
        };
        let image = CameraImage {
            recovered: Default::default(),
            width: 96,
            height: 64,
            pixels: vec![[0.35; 3]; 96 * 64].into(),
            metadata: Metadata {
                width: 96,
                height: 64,
                source: Source::Rendered,
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let prepare = |scan: Option<&ScanFile>| {
            let inputs = prepare_inputs(scan, &image, 3, Cancel::NEVER).unwrap();
            (inputs.within_contract, inputs.model_input[0])
        };
        let exact = 40_000. / 65535.;
        assert_eq!(prepare(Some(&scan)), (true, exact));
        // The file's identity not known: the decoded pixels, outside the contract.
        let (within, value) = prepare(None);
        assert!(!within && value != exact);

        // Another scan of the same size written over it since the photo decoded.
        silverfast_scan(&path, 20_000);
        assert_ne!(
            crate::storage::Identity::read(&path).unwrap(),
            scan.decoded_from
        );
        let (within, value) = prepare(Some(&scan));
        assert!(!within, "another frame's samples are not this photo's");
        assert_eq!(value, prepare(None).1);
    }

    #[test]
    fn only_the_pinned_release_runs_detection() {
        use rawmakase_dust::contract::{Contract, ModelFile, Preprocessing, Tensor, Tiling};
        let contract = Contract {
            format: rawmakase_dust::contract::FORMAT.into(),
            format_version: rawmakase_dust::contract::FORMAT_VERSION,
            id: "test".into(),
            version: "0".into(),
            model: ModelFile {
                file: "model.onnx".into(),
                size_bytes: 1,
                sha256: "0".repeat(64),
            },
            input: Tensor {
                name: "rgb".into(),
                channels: 3,
            },
            output: Tensor {
                name: "confidence".into(),
                channels: 1,
            },
            preprocessing: Preprocessing {
                name: rawmakase_dust::contract::PREPROCESSING_RGB.into(),
                version: rawmakase_dust::contract::PREPROCESSING_RGB_VERSION,
            },
            tiling: Tiling {
                tile: 512,
                overlap: 64,
            },
            opset: 17,
            training: Default::default(),
        };
        let opened = |digest: &str| Pack {
            dir: PathBuf::new(),
            contract: contract.clone(),
            digest: digest.into(),
        };
        assert!(pinned(&opened(pack::MANIFEST_FILE.sha256)).is_ok());
        // The same manifest with one value changed at the same length.
        let why = pinned(&opened(&"a".repeat(64))).unwrap_err();
        assert!(why.contains("download it again"), "{why}");
    }
}
