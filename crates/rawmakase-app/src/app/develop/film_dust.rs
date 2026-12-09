//! Headless desktop orchestration for AI Film Dust Removal:
//! - [`Installer`]: downloads, verifies and removes the pinned `gradusnikov/film-dust`
//!   `v0.2.0` model pack (`r8-rgb-syn`, 3-channel RGB + monochrome) on its own thread
//!   via `rawmakase-install`.
//! - [`detect_on_image`]: prepares linear transmission RGB (or 1-channel intensity for
//!   v1 packs) from exact SilverFast 16-bit scanner samples when within contract, else
//!   camera-gain RAW or linear rendered RGB, runs `rawmakase-dust` tile by tile through
//!   `rawmakase-inference`'s shared runtime, computes SciPy-exact contrast on candidates,
//!   and registers the sparse [`DustMap`] in `mask_assets` so saved edits render without
//!   the model installed.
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detected {
    pub asset: FilmDustAsset,
    pub candidates: usize,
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
                self.progress = None;
                eprintln!("Could not start the film dust model install: {e}");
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
        crate::app::task::spawn(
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
        );
    }
    pub fn removed(&mut self) {
        self.removing = false;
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

/// Runs AI dust detection on `image` (and original `path` when available for exact
/// SilverFast scanner samples), computes SciPy-exact local grain contrast on all
/// candidate pixels ≥ `CANDIDATE_FLOOR`, and registers the resulting sparse
/// [`DustMap`] in `mask_assets`.
pub fn detect_on_image(
    path: Option<&Path>,
    image: &CameraImage,
    pack_dir: &Path,
    runtime_candidates: &[PathBuf],
    cancel: Cancel<'_>,
    progress: &Arc<DetectProgress>,
    wake: &Wake,
) -> Result<Detected, String> {
    let pack = Pack::open(pack_dir).map_err(|e| e.to_string())?;
    let manifest_sha256 = pack.digest.clone();
    let tiling = pack.contract.tiling;
    let input_channels = pack.contract.input.channels;
    let (w, h) = (image.width as usize, image.height as usize);
    if w == 0 || h == 0 || image.pixels.len() != w * h {
        return Err("the photo has no full-resolution pixels yet".into());
    }
    let PreparedInputs {
        model_input,
        intensity,
        within_contract,
    } = prepare_inputs(path, image, input_channels, cancel)?;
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

    let raw_cands =
        operating::extract_candidates(&confidence, &intensity, w, h, operating::CANDIDATE_FLOOR)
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
    cancel
        .check("Detection cancelled")
        .map_err(|e| e.to_string())?;
    let id = mask_assets::register(bitmap).map_err(|e| format!("{e:#}"))?;
    Ok(Detected {
        asset: FilmDustAsset {
            id,
            width: image.width,
            height: image.height,
            manifest_sha256,
            within_contract,
            unknown: Default::default(),
        },
        candidates: count,
    })
}

struct PreparedInputs {
    model_input: Vec<f32>,
    intensity: Option<Vec<f32>>,
    within_contract: bool,
}

/// Prepares model input and contrast-filter intensity for `detect_on_image`.
/// When `input_channels == 3`, `model_input` is planar `[3, H, W]` linear RGB and
/// `intensity` holds the 1-channel `[H, W]` intensity used by the contrast filter.
/// When `input_channels == 1`, `model_input` is already the 1-channel intensity and
/// `intensity` is `None`.
fn prepare_inputs(
    path: Option<&Path>,
    image: &CameraImage,
    input_channels: usize,
    cancel: Cancel<'_>,
) -> Result<PreparedInputs, String> {
    if let Some(p) = path {
        match crate::raster::scanner::read_contract(p, cancel) {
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
            Err(_) if cancel.is_cancelled() => return Err("Detection cancelled".into()),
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
