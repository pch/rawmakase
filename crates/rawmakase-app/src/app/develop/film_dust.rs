//! Headless desktop orchestration for AI Film Dust Removal:
//! - [`model_dir`]: where the pinned `gradusnikov/film-dust` `v0.7.0` model pack
//!   (`r26-dual-v7`, 3-channel RGB + monochrome) is installed; the install and the
//!   removal are [`crate::app::develop::model_installer`]'s.
//! - [`detect_on_image`]: prepares linear transmission RGB from exact SilverFast
//!   16-bit scanner samples when within contract, else
//!   camera-gain RAW or linear rendered RGB, runs `rawmakase-dust` tile by tile through
//!   `rawmakase-inference`'s shared runtime, computes mask-aware local grain contrast on
//!   candidates, and prepares the sparse [`DustMap`] for `mask_assets`, where the editor
//!   publishes it once it accepts the result, so saved edits render without the model installed.
use crate::app::shell::host::Wake;
use crate::camera_data::CameraImage;
use crate::model::film_dust::FilmDustAsset;
use crate::storage::dust_maps::{self, DustCandidate, DustMap};
use crate::storage::mask_assets;
use rawmakase_cancel::Cancel;
use rawmakase_dust::{DustModel, Pack, intensity, operating, pack, tiler};
use rawmakase_inference::runtime::{LoadOptions, Provider};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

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

/// AI Film Dust Removal's pack folder under this computer's local data folder.
pub fn model_dir() -> PathBuf {
    pack::dir(&crate::environment::local_data_dir())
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
    } = prepare_inputs(scan, image, cancel)?;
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
    let confidence = tiler::run_frame(
        &mut model,
        &model_input,
        rawmakase_dust::contract::INPUT_CHANNELS,
        w,
        h,
        tiling,
        cancel,
        &mut on_progress,
    )
    .map_err(|e| e.to_string())?;
    drop(model_input);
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
    intensity: Vec<f32>,
    /// Whether these are a SilverFast scan's exact samples, the model's contract.
    within_contract: bool,
}

/// Prepares the model's input, planar `[3, H, W]` linear RGB, and the 1-channel
/// `[H, W]` intensity the contrast filter reads, for `detect_on_image`.
///
/// Scanner samples are read from `scan`'s file again, so they count only while
/// that file is still the one `image` was decoded from: a scan of the same size
/// written over it meanwhile would put another frame's dust on this photo. The
/// file is opened once and its identity read from that handle, before the samples
/// and after them. A file that changed, or that can't be opened or identified,
/// falls back to `image`'s pixels.
fn prepare_inputs(
    scan: Option<&ScanFile>,
    image: &CameraImage,
    cancel: Cancel<'_>,
) -> Result<PreparedInputs, String> {
    // The file is opened once and everything is read through that handle, its
    // identity among it: what is moved onto its path meanwhile is never read.
    let opened = scan.and_then(|file| Some((file, std::fs::File::open(&file.path).ok()?)));
    if let Some((file, mut handle)) = opened {
        let unchanged = |handle: &mut std::fs::File| {
            crate::storage::Identity::from_file(handle).is_ok_and(|now| now == file.decoded_from)
        };
        let samples = match unchanged(&mut handle) {
            true => crate::raster::scanner::read_contract(&handle, cancel),
            false => Ok(None),
        };
        match samples {
            Err(_) if cancel.is_cancelled() => return Err("Detection cancelled".into()),
            // Asked again once the samples are read: they are the decoded file's
            // only if it was that file before the read and after it, and wasn't
            // written to in between.
            _ if !unchanged(&mut handle) => {}
            Ok(Some(scan)) if (scan.width, scan.height) == (image.width, image.height) => {
                if let (Some(model_input), Some(intensity)) = (
                    intensity::rgb_from_samples(&scan.samples, scan.channels),
                    intensity::from_samples(&scan.samples, scan.channels),
                ) {
                    return Ok(PreparedInputs {
                        model_input,
                        intensity,
                        within_contract: true,
                    });
                }
            }
            Ok(_) | Err(_) => {}
        }
    }
    // The decoded pixels are read a range at a time: a RAW's are kept as its
    // recovered image's buffer and the pixels recovery changed, and borrowing
    // them as one slice would make, and leave with the open photo, a second copy
    // of the whole frame.
    let n = image.pixels.len();
    let parts = || {
        (0..n)
            .step_by(PART)
            .map(|from| image.pixels.range(from..(from + PART).min(n)))
    };
    if !image.metadata.is_rendered() {
        let (model_input, intensity, _) =
            intensity::rgb_from_camera_parts(parts, image.metadata.wb);
        return Ok(PreparedInputs {
            model_input,
            intensity,
            within_contract: false,
        });
    }
    // Rendered non-SilverFast scans carry pseudo-scene values in `CameraImage::pixels`:
    // each is turned back to the file's linear value and written to its planes as
    // it is read, with no copy of the frame in between.
    let linear = parts().flat_map(|part| {
        part.iter()
            .map(|p| crate::develop::rendered::rendered_from_scene(*p))
            .collect::<Vec<_>>()
    });
    let (model_input, intensity) = intensity::planes_from_linear(linear, n);
    Ok(PreparedInputs {
        model_input,
        intensity,
        within_contract: false,
    })
}

/// Pixels read at a time from the decoded image while inputs are prepared.
const PART: usize = 1 << 16;

#[cfg(test)]
mod tests {
    use super::*;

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
            let inputs = prepare_inputs(scan, &image, Cancel::NEVER).unwrap();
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

    /// A RAW's decoded pixels are kept beside its recovered image as the pixels
    /// recovery changed. Preparing inputs reads them without making the whole
    /// frame a second time, and reads the decoded values, not the recovered ones.
    #[test]
    fn a_raws_decoded_pixels_are_read_without_a_second_copy() {
        use crate::camera_data::{Metadata, Pixels, Source};
        let (w, h) = (300u32, 250u32);
        let n = (w * h) as usize;
        let decoded: Vec<[f32; 3]> = (0..n)
            .map(|i| {
                [
                    0.2 + (i % 7) as f32 * 0.01,
                    0.3,
                    0.1 + (i % 5) as f32 * 0.02,
                ]
            })
            .collect();
        // "Recovery" changed two pixels; the decode keeps what they were.
        let mut recovered = decoded.clone();
        let changed = [5usize, 70_000];
        let had: Vec<[f32; 3]> = changed.iter().map(|&i| decoded[i]).collect();
        let mut differs = vec![0u64; n.div_ceil(64)];
        for &i in &changed {
            recovered[i] = [9.; 3];
            differs[i / 64] |= 1 << (i % 64);
        }
        let (own, recovered) = Pixels::pair_masked(recovered, differs, had).unwrap();
        let image = CameraImage {
            recovered: Default::default(),
            width: w,
            height: h,
            pixels: own,
            metadata: Metadata {
                width: w,
                height: h,
                source: Source::Raw,
                wb: [2., 1., 1.5],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        assert!(image.pixels.shares_buffer(&recovered), "kept as a patch");
        let inputs = prepare_inputs(None, &image, Cancel::NEVER).unwrap();
        let (rgb, values, _) = intensity::rgb_from_camera_rgb(&decoded, image.metadata.wb);
        assert_eq!(inputs.model_input, rgb);
        assert_eq!(inputs.intensity, values);
        assert!(!inputs.within_contract);
        assert!(
            image.pixels.shares_buffer(&recovered),
            "no whole-frame copy was made"
        );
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
            weights: Vec::new().into(),
        };
        assert!(pinned(&opened(pack::MANIFEST_FILE.sha256)).is_ok());
        // The same manifest with one value changed at the same length.
        let why = pinned(&opened(&"a".repeat(64))).unwrap_err();
        assert!(why.contains("download it again"), "{why}");
    }
}
