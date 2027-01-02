//! Disk cache of developed camera images, so reopening a photo, or opening one that
//! was prefetched, skips decoding. An entry holds the image exactly as `raw::Raw::develop`
//! produced it, plus the pixels highlight recovery changed (3% in the median photo
//! measured, #1173), so the recovered image is restored without recomputing it. A
//! pixel counts as changed when any bit of it is (a zero that changed sign too). The
//! two images are loaded as one buffer and those pixels ([`Pixels::pair_masked`]),
//! not as a buffer each.
//!
//! Entries are keyed by the RAW file's identity (size, modification time and a hash of
//! its first 64 KB), the decode output version ([`crate::raw::developed`] and
//! [`DECODE_VERSION`]), the demosaic setting and the cache's build scope (`"release"` in
//! release builds so entries survive unrelated updates and repackages, `"dev-<exe>"` in
//! debug builds). The directory is capped; the least recently used entries are removed
//! first, and startup garbage collection removes stale, corrupt, expired and orphaned
//! temporary files. Only derived pixels are stored: RAW files, sidecars and catalogs are
//! never touched. The user can move the directory to a folder of their choice, such as
//! another drive.
use crate::camera_data::{
    CameraImage, Coverage, Demosaic, EmbeddedProfileStatus, MatrixSource, Metadata, Pixels, Source,
};
use anyhow::{Context, Result, ensure};
use rawmakase_cancel::Cancel;
use rawmakase_model::optics::LensCorrection;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

const MAGIC: &[u8; 8] = b"RMKDEC\0\x02";
/// Largest JSON header accepted when reading a cache entry (bounded against
/// damaged counts while leaving ample room for DNG gain maps).
const MAX_HEADER: usize = 4 << 20;
/// Largest embedded DCP camera profile stored in a cache entry.
const MAX_EMBEDDED_DCP: u64 = 16 << 20;
/// Largest pixel count accepted in a cache entry or its coverage mask.
const MAX_PIXELS: u64 = 150_000_000;
/// Bumped when highlight recovery or the decode cache payload changes its
/// output. Changes to RAW decoding or demosaicing bump [`crate::raw::developed`],
/// which is also included in [`decode_version`].
pub const DECODE_VERSION: u32 = 3;
/// Cache scope shared by release builds of the desktop app and CLI.
pub const RELEASE_BUILD: &str = "release";
/// Prefix of cache scopes used by debug/development builds, so dev and release
/// caches coexist without wiping each other during garbage collection.
pub const DEV_BUILD_PREFIX: &str = "dev-";
/// Decoded images untouched for longer than this are removed by startup
/// garbage collection.
pub const DEFAULT_MAX_AGE: Duration = Duration::from_secs(30 * 86_400);
/// Development-build entries untouched for longer than this are removed by a
/// release build's startup garbage collection.
pub const DEV_ENTRY_MAX_AGE: Duration = Duration::from_secs(7 * 86_400);
/// Minimum age before an orphaned `.tmp*` staging file left by a crashed write
/// is removed by startup garbage collection.
pub const ORPHAN_TEMP_AGE: Duration = Duration::from_secs(3_600);
/// Pixels written at a time when an entry is stored.
const PIECE: usize = 1 << 18;
/// Changed pixels one task puts back at a time when an entry is loaded.
const TAKE: usize = 1 << 14;
/// Default size cap of the cache directory.
pub const DEFAULT_LIMIT: u64 = 4 << 30;
/// The subfolder of a chosen folder that holds the entries.
pub const CHOSEN_SUBFOLDER: &str = "RAWmakase Cache";

/// The decode output version embedded in every decode cache key and header:
/// [`crate::raw::developed`] combined with [`DECODE_VERSION`].
pub fn decode_version() -> String {
    format!("{}-v{DECODE_VERSION}", crate::raw::developed())
}

/// Summary of files removed by one garbage collection pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GcStats {
    pub removed: usize,
    pub freed_bytes: u64,
}
impl std::ops::AddAssign for GcStats {
    fn add_assign(&mut self, rhs: Self) {
        self.removed += rhs.removed;
        self.freed_bytes += rhs.freed_bytes;
    }
}

/// The key of a result build `build` made from file version `id`: the file's
/// identity ([`Identity::key`](crate::storage::Identity::key)), then `own`, what
/// the cache's result depends on beyond the file (a decode's demosaic, AI
/// Denoise's model, assembly and provider, a Camera Look fit's version), then
/// the build. Each cache keeps its own part and reads the file's identity once,
/// when its job is captured; Library previews keep their cheap stamps instead.
pub fn source_key(
    id: &crate::storage::Identity,
    own: impl std::fmt::Display,
    build: &str,
) -> String {
    format!("{}-{own}-{build}", id.key())
}

#[derive(Clone, Debug)]
pub struct DecodeCache(Arc<Shared>);
/// What a cache and its clones share.
#[derive(Debug)]
struct Shared {
    dir: RwLock<Dir>,
    /// The folder the entries are kept in when no folder was chosen.
    default: PathBuf,
    /// The build whose entries the cache reads and writes.
    build: String,
    limit: AtomicU64,
    /// False for [`DecodeCache::none`], which keeps nothing.
    kept: bool,
}
/// Where one kind of cache entry lives: its subfolder of the default directory and of a
/// chosen folder, and its file extension. Decoded images and AI Denoise results each
/// have their own, so relocating, purging or trimming one never touches the other's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Namespace {
    pub default: &'static str,
    pub chosen: &'static str,
    pub extension: &'static str,
}
/// Decoded images.
pub(crate) const DECODED: Namespace = Namespace {
    default: "decoded",
    chosen: CHOSEN_SUBFOLDER,
    extension: "decoded",
};
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Dir {
    pub path: PathBuf,
    /// The folder the user chose, if any. Its subfolder is created only while
    /// it exists, so an unplugged drive's mount point is never recreated on
    /// the system disk; the default directory is created with its parents.
    pub chosen: Option<PathBuf>,
}
impl Dir {
    /// Entries kept in `namespace`'s subfolder of `folder`, or in `default`
    /// for `None`.
    pub(crate) fn of_in(namespace: Namespace, folder: Option<&Path>, default: &Path) -> Self {
        match folder {
            None => Self {
                path: default.to_path_buf(),
                chosen: None,
            },
            Some(folder) => Self {
                path: folder.join(namespace.chosen),
                chosen: Some(folder.to_path_buf()),
            },
        }
    }
    pub(crate) fn create(&self) -> std::io::Result<()> {
        if self.chosen.is_none() {
            return fs::create_dir_all(&self.path);
        }
        match fs::create_dir(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && self.path.is_dir() => Ok(()),
            result => result,
        }
    }
}
/// Immutable file-derived [`Metadata`] stored in a decode cache header so a
/// cache hit does not have to re-read the whole RAW file to recover its metadata.
///
/// [`from_metadata`](Self::from_metadata) destructures [`Metadata`] exhaustively
/// so adding a field there fails to compile until it is stored or explicitly
/// marked rebuilt on open.
#[derive(Serialize, Deserialize)]
struct CachedMetadata {
    metadata: Metadata,
    exif_make: String,
    exif_model: String,
    sensor_crop: Option<f32>,
    /// Bit pattern of [`Metadata::focus_distance`], preserving `f32::INFINITY`
    /// which JSON cannot encode as a number.
    focus_distance_bits: u32,
    matrix_source: MatrixSource,
    camera_look: Option<String>,
    embedded_profile_status: EmbeddedProfileStatus,
    #[serde(default)]
    lens_model_derived: bool,
    levels: Option<[u32; 3]>,
}
impl CachedMetadata {
    fn from_metadata(m: &Metadata) -> Self {
        let Metadata {
            make: _,
            model: _,
            exif_make,
            exif_model,
            sensor_crop,
            width: _,
            height: _,
            raw_width: _,
            raw_height: _,
            crop_width: _,
            crop_height: _,
            crop_left: _,
            crop_top: _,
            camera_crop: _,
            aspect_marker: _,
            flip: _,
            rendered_orientation: _,
            xtrans: _,
            fuji_dynamic_range: _,
            highlight_tone_priority: _,
            sraw: _,
            monochrome: _,
            fuji_exposure_shift: _,
            iso: _,
            shutter: _,
            aperture: _,
            focal: _,
            focal_35mm: _,
            focus_distance,
            wb: _,
            daylight_wb: _,
            wb_presets: _,
            matrix: _,
            cam_xyz: _,
            matrix_source,
            camera_look,
            embedded_profile_status,
            lens: _,
            lens_stand_in: _,
            lens_model: _,
            lens_model_derived,
            lens_id: _,
            lens_info: _,
            adobe_names: _,
            baseline_exposure: _,
            dng_neutral_calibration: _,
            dng_analog_balance: _,
            dng_matrix_profile_signature: _,
            distortion_correction_already_applied: _,
            source: _,
            hdr_source: _,
            linear_scan: _,
            grey_file: _,
            has_infrared: _,
            levels,
            // Rebuilt on open from the caller's installed lens profiles.
            lens_profiles: _,
            // Measured fresh per decode / cache load.
            lateral_ca: _,
            // Stored as binary sections after `changes`.
            embedded_dcp: _,
            coverage: _,
        } = m;
        Self {
            metadata: m.clone(),
            exif_make: exif_make.clone(),
            exif_model: exif_model.clone(),
            sensor_crop: *sensor_crop,
            focus_distance_bits: focus_distance.to_bits(),
            matrix_source: *matrix_source,
            camera_look: camera_look.clone(),
            embedded_profile_status: *embedded_profile_status,
            lens_model_derived: *lens_model_derived,
            levels: *levels,
        }
    }
    fn into_metadata(
        self,
        embedded_dcp: Option<Arc<[u8]>>,
        coverage: Option<Arc<Coverage>>,
    ) -> Result<Metadata> {
        let mut metadata = self.metadata;
        ensure!(
            metadata.source == Source::Raw,
            "Decode cache metadata must be Source::Raw"
        );
        ensure!(
            metadata.hdr_source.is_none(),
            "Decode cache metadata must not carry HDR file source"
        );
        ensure!(
            metadata
                .lens
                .iter()
                .chain(&metadata.lens_stand_in)
                .all(LensCorrection::validate),
            "Decode cache metadata carries invalid lens correction"
        );
        metadata.exif_make = self.exif_make;
        metadata.exif_model = self.exif_model;
        metadata.sensor_crop = self.sensor_crop;
        metadata.focus_distance = f32::from_bits(self.focus_distance_bits);
        metadata.matrix_source = self.matrix_source;
        metadata.camera_look = self.camera_look;
        metadata.embedded_profile_status = self.embedded_profile_status;
        metadata.lens_model_derived = self.lens_model_derived;
        metadata.levels = self.levels;
        metadata.rendered_orientation = 0;
        metadata.linear_scan = false;
        metadata.grey_file = false;
        metadata.has_infrared = false;
        metadata.lens_profiles = Default::default();
        metadata.lateral_ca = Default::default();
        metadata.embedded_dcp = embedded_dcp;
        metadata.coverage = coverage;
        Ok(metadata)
    }
}
#[derive(Serialize, Deserialize)]
struct Header {
    key: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    build: String,
    width: u32,
    height: u32,
    fast: bool,
    scale_factor: f32,
    scale_clipped: u32,
    /// Pixels changed by highlight recovery, stored after the image.
    recovered: u64,
    /// Bytes of `Metadata::embedded_dcp`, stored after `changes`.
    #[serde(default)]
    embedded_dcp: u64,
    /// Dimensions of `Metadata::coverage`, whose `w * h` bytes follow `embedded_dcp`.
    #[serde(default)]
    coverage: Option<[u32; 2]>,
    /// File-derived metadata stored beside the pixels.
    metadata: CachedMetadata,
}
impl DecodeCache {
    /// Decoded images in their subfolder of the cache folder `cache`, up to
    /// `limit` bytes, made by `build`.
    pub fn under(cache: &Path, limit: u64, build: &str) -> Self {
        Self::new(cache.join(DECODED.default), limit, build)
    }
    /// Entries in `dir`, up to `limit` bytes, keyed by `build`: entries another
    /// build made are never read. `dir` is also where they go back to when a
    /// chosen folder is given up ([`Self::set_folder`] with `None`).
    pub fn new(dir: PathBuf, limit: u64, build: &str) -> Self {
        Self(Arc::new(Shared {
            default: dir.clone(),
            dir: RwLock::new(Dir {
                path: dir,
                chosen: None,
            }),
            build: build.into(),
            limit: AtomicU64::new(limit),
            kept: true,
        }))
    }
    /// No cache: nothing is stored or found, and moving or purging it does
    /// nothing, but an image a cache would refuse to store is still refused.
    /// What a library context without a cache folder has.
    pub fn none() -> Self {
        Self(Arc::new(Shared {
            default: PathBuf::new(),
            dir: RwLock::new(Dir {
                path: PathBuf::new(),
                chosen: None,
            }),
            build: String::new(),
            limit: AtomicU64::new(0),
            kept: false,
        }))
    }
    /// The build whose entries this cache reads and writes.
    pub fn build(&self) -> &str {
        &self.0.build
    }
    fn location(&self) -> Dir {
        self.0.dir.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// The directory holding the entries, shared with clones.
    pub fn dir(&self) -> PathBuf {
        self.location().path
    }
    /// The folder chosen with [`set_folder`](Self::set_folder); `None` for the
    /// default directory.
    pub fn folder(&self) -> Option<PathBuf> {
        self.location().chosen
    }
    /// Keeps entries in [`CHOSEN_SUBFOLDER`] of `folder`, or in the default
    /// directory for `None`, for this cache and its clones. Entries already in
    /// the previous directory stay there.
    pub fn set_folder(&self, folder: Option<&Path>) {
        if !self.0.kept {
            return;
        }
        *self.0.dir.write().unwrap_or_else(|e| e.into_inner()) =
            Dir::of_in(DECODED, folder, &self.0.default);
    }
    /// Checks that `folder` (or the default directory for `None`) can be created
    /// and written to without changing this cache's current directory or purging
    /// existing entries.
    pub fn check_relocate(&self, folder: Option<&Path>) -> std::io::Result<()> {
        if !self.0.kept {
            return Ok(());
        }
        let next = Dir::of_in(DECODED, folder, &self.0.default);
        next.create()?;
        tempfile::tempfile_in(&next.path)?;
        Ok(())
    }
    /// [`set_folder`](Self::set_folder), then removes the previous directory's
    /// entries, which nothing reads any more. Returns how many were removed.
    /// The new directory is created and written to first: if either fails,
    /// the cache and its entries stay where they are.
    pub fn relocate(&self, folder: Option<&Path>) -> std::io::Result<usize> {
        if !self.0.kept {
            return Ok(0);
        }
        let next = Dir::of_in(DECODED, folder, &self.0.default);
        next.create()?;
        tempfile::tempfile_in(&next.path)?;
        let previous = self.dir();
        *self.0.dir.write().unwrap_or_else(|e| e.into_inner()) = next;
        if previous == self.dir() {
            return Ok(0);
        }
        Ok(purge(&previous, DECODED.extension))
    }
    /// Removes every entry, and nothing else in the directory. Returns how
    /// many were removed.
    pub fn purge(&self) -> usize {
        if !self.0.kept {
            return 0;
        }
        purge(&self.dir(), DECODED.extension)
    }
    /// The size cap in bytes, shared with clones used by existing workers.
    pub fn limit(&self) -> u64 {
        self.0.limit.load(Ordering::Relaxed)
    }
    /// Changes the cap for this cache and its clones. The next store trims to
    /// the new cap; changing it performs no disk I/O on the caller's thread.
    pub fn set_limit(&self, limit: u64) {
        self.0.limit.store(limit, Ordering::Relaxed);
    }
    /// The key of `path` as this cache's build develops it at full size with
    /// `demosaic`.
    pub fn key(&self, path: &Path, demosaic: Demosaic) -> Result<String> {
        Ok(self.key_of(&crate::storage::Identity::read(path)?, demosaic))
    }
    /// The key of the file version `id`, as [`key`](Self::key) names it.
    pub fn key_of(&self, id: &crate::storage::Identity, demosaic: Demosaic) -> String {
        source_key(
            id,
            format_args!("{}-{demosaic:?}", decode_version()),
            &self.0.build,
        )
    }
    fn file(&self, key: &str) -> PathBuf {
        file_in(&self.dir(), key)
    }
    pub fn contains(&self, key: &str) -> bool {
        self.0.kept && self.file(key).is_file()
    }
    /// The cached image for `key`, with its recovered image set; `metadata` comes
    /// from opening the RAW. `None` on a miss or an unusable entry.
    pub fn load(&self, key: &str, metadata: &Metadata) -> Option<CameraImage> {
        self.load_inner(key, Some(metadata), None)
    }
    /// The cached image for `key`, with its recovered image and stored file metadata
    /// (refreshed against `lenses`), without opening or reading the RAW file.
    /// `None` on a miss or an unusable entry.
    pub fn load_cached(
        &self,
        key: &str,
        lenses: &crate::photo::LensProfiles,
    ) -> Option<CameraImage> {
        self.load_inner(key, None, Some(lenses))
    }
    fn load_inner(
        &self,
        key: &str,
        metadata: Option<&Metadata>,
        lenses: Option<&crate::photo::LensProfiles>,
    ) -> Option<CameraImage> {
        if !self.0.kept {
            return None;
        }
        let path = self.file(key);
        let image = Self::read(&path, key, metadata, lenses).ok()?;
        // Mark as recently used for eviction.
        let _ = fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(SystemTime::now()));
        Some(image)
    }
    fn read(
        path: &Path,
        key: &str,
        caller_metadata: Option<&Metadata>,
        lenses: Option<&crate::photo::LensProfiles>,
    ) -> Result<CameraImage> {
        let file = fs::File::open(path)?;
        let size = file.metadata()?.len();
        let mut file = std::io::BufReader::new(file);
        let mut magic = [0; 8];
        file.read_exact(&mut magic)?;
        ensure!(&magic == MAGIC, "Not a decode cache entry");
        let mut len = [0; 4];
        file.read_exact(&mut len)?;
        let len = u32::from_le_bytes(len) as usize;
        ensure!(len < MAX_HEADER, "Invalid decode cache header");
        let mut header = vec![0; len];
        file.read_exact(&mut header)?;
        let header: Header = serde_json::from_slice(&header)?;
        ensure!(header.key == key, "Decode cache key collision");
        ensure!(
            header.scale_factor.is_finite(),
            "Invalid decode cache scale factor"
        );
        let n = u64::from(header.width) * u64::from(header.height);
        ensure!(
            n > 0 && n <= MAX_PIXELS && header.recovered <= n,
            "Invalid decode cache size"
        );
        ensure!(
            header.embedded_dcp <= MAX_EMBEDDED_DCP,
            "Invalid decode cache embedded profile size"
        );
        let coverage_bytes = match header.coverage {
            Some([cw, ch]) => {
                let count = u64::from(cw) * u64::from(ch);
                ensure!(
                    count > 0 && count <= MAX_PIXELS,
                    "Invalid decode cache coverage size"
                );
                count
            }
            None => 0,
        };
        let start = 12u64 + len as u64;
        let pixels_bytes = n.checked_mul(12).context("Decode cache size overflow")?;
        let changes_bytes = header
            .recovered
            .checked_mul(16)
            .context("Decode cache changes overflow")?;
        let expected_size = start
            .checked_add(pixels_bytes)
            .and_then(|s| s.checked_add(changes_bytes))
            .and_then(|s| s.checked_add(header.embedded_dcp))
            .and_then(|s| s.checked_add(coverage_bytes))
            .context("Decode cache total size overflow")?;
        ensure!(
            size == expected_size,
            "Decode cache entry has the wrong size"
        );
        let file = file.into_inner();
        let mut pixels = vec![[0f32; 3]; n as usize];
        read_at(&file, start, bytemuck::cast_slice_mut(&mut pixels))?;
        let changes_offset = start + pixels_bytes;
        let mut changes = vec![Change::default(); header.recovered as usize];
        read_at(
            &file,
            changes_offset,
            bytemuck::cast_slice_mut(&mut changes),
        )?;
        let metadata = match caller_metadata {
            // Like a decode of the file, the loaded image measures its own Auto CA
            // rather than sharing one measured on the image `metadata` came from.
            Some(metadata) => Metadata {
                lateral_ca: Default::default(),
                ..metadata.clone()
            },
            None => {
                let dcp_offset = changes_offset + changes_bytes;
                let embedded_dcp = if header.embedded_dcp > 0 {
                    let mut bytes = vec![0u8; header.embedded_dcp as usize];
                    read_at(&file, dcp_offset, &mut bytes)?;
                    Some(Arc::from(bytes))
                } else {
                    None
                };
                let coverage = match header.coverage {
                    Some([cw, ch]) => {
                        let cov_offset = dcp_offset + header.embedded_dcp;
                        let mut values = vec![0u8; coverage_bytes as usize];
                        read_at(&file, cov_offset, &mut values)?;
                        Some(Arc::new(
                            Coverage::new(cw, ch, values).context("Invalid cached coverage")?,
                        ))
                    }
                    None => None,
                };
                let mut metadata = header.metadata.into_metadata(embedded_dcp, coverage)?;
                if let Some(lenses) = lenses {
                    crate::photo::apply_lens_profiles(&mut metadata, lenses);
                }
                metadata
            }
        };
        // The entry's pixels become the recovered image's, and the decode keeps the
        // values the changed ones had: the two images hold one buffer between them.
        let (changed, had) = exchange(&mut pixels, &changes)?;
        drop(changes);
        let (pixels, recovered) =
            Pixels::pair_masked(pixels, changed, had).context("Invalid recovered pixel")?;
        let image = CameraImage {
            recovered: Default::default(),
            width: header.width,
            height: header.height,
            pixels,
            metadata,
            fast: header.fast,
            scale_factor: header.scale_factor,
            scale_clipped: header.scale_clipped,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let recovered = CameraImage {
            recovered: Default::default(),
            pixels: recovered,
            metadata: image.metadata.clone(),
            width: image.width,
            height: image.height,
            fast: image.fast,
            scale_factor: image.scale_factor,
            scale_clipped: image.scale_clipped,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let _ = image.recovered.set(Arc::new(recovered));
        Ok(image)
    }
    /// Stores `image` and its recovered image (which must be set) under `key`, then
    /// trims the directory to the size cap. Written to a temporary file and renamed,
    /// so a concurrent reader never sees a partial entry.
    pub fn store(&self, key: &str, image: &CameraImage) -> Result<()> {
        // RAWs only: a rendered file opens fast enough, and an HDR file's light isn't
        // in the cache's format (docs/records/hdr-stage4-design.md).
        ensure!(
            !image.metadata.is_rendered(),
            "The decode cache keeps RAWs only"
        );
        ensure!(
            !image.metadata.has_infrared,
            "The decode cache skips scans with an infrared plane"
        );
        ensure!(
            image.scale_factor.is_finite(),
            "Non-finite scale factor cannot be decode-cached"
        );
        ensure!(
            image
                .metadata
                .lens
                .iter()
                .chain(&image.metadata.lens_stand_in)
                .all(LensCorrection::validate),
            "Invalid lens correction cannot be decode-cached"
        );
        let recovered = image.recovered.get().context("Image not recovered")?;
        ensure!(
            recovered.pixels.len() == image.pixels.len(),
            "Recovered size mismatch"
        );
        // Refused as a kept one would be, then not kept.
        if !self.0.kept {
            return Ok(());
        }
        let change = |i: usize| Change {
            index: i as u32,
            value: recovered.pixels[i],
        };
        // Images that hold one buffer between them list the pixels that differ;
        // images with a buffer each are compared, bit by bit as recovery in place
        // lists them, so an entry is the same whichever way its image is held.
        let changes: Vec<Change> = if image.pixels.shares_buffer(&recovered.pixels) {
            image.pixels.differing().map(change).collect()
        } else {
            (image.pixels.iter().zip(recovered.pixels.iter()).enumerate())
                .filter(|(_, (a, b))| a.map(f32::to_bits) != b.map(f32::to_bits))
                .map(|(i, _)| change(i))
                .collect()
        };
        let embedded_dcp = image.metadata.embedded_dcp.as_deref().unwrap_or(&[]);
        ensure!(
            embedded_dcp.len() as u64 <= MAX_EMBEDDED_DCP,
            "Embedded camera profile exceeds decode cache limit"
        );
        let coverage = image.metadata.coverage.as_deref();
        if let Some(cov) = coverage {
            let count = u64::from(cov.width) * u64::from(cov.height);
            ensure!(
                count > 0 && count <= MAX_PIXELS && cov.values.len() as u64 == count,
                "Invalid coverage mask cannot be decode-cached"
            );
        }
        let header = serde_json::to_vec(&Header {
            key: key.into(),
            version: decode_version(),
            build: self.0.build.clone(),
            width: image.width,
            height: image.height,
            fast: image.fast,
            scale_factor: image.scale_factor,
            scale_clipped: image.scale_clipped,
            recovered: changes.len() as u64,
            embedded_dcp: embedded_dcp.len() as u64,
            coverage: coverage.map(|c| [c.width, c.height]),
            metadata: CachedMetadata::from_metadata(&image.metadata),
        })?;
        ensure!(
            header.len() < MAX_HEADER,
            "Decode cache header exceeds limit"
        );
        // Reject entries whose metadata contained non-finite floats (which
        // `serde_json` encodes as `null`) rather than writing an unreadable file.
        let _: Header = serde_json::from_slice(&header)
            .context("Decode cache header failed round-trip validation")?;
        let dir = self.location();
        dir.create()?;
        let mut file = tempfile::NamedTempFile::new_in(&dir.path)?;
        {
            let mut out = std::io::BufWriter::new(file.as_file_mut());
            out.write_all(MAGIC)?;
            out.write_all(&(header.len() as u32).to_le_bytes())?;
            out.write_all(&header)?;
            // A piece at a time: a decode kept as its recovered image's buffer
            // is never copied out whole.
            let n = image.pixels.len();
            for start in (0..n).step_by(PIECE) {
                let piece = image.pixels.range(start..(start + PIECE).min(n));
                out.write_all(bytemuck::cast_slice(&piece[..]))?;
            }
            out.write_all(bytemuck::cast_slice(&changes))?;
            if !embedded_dcp.is_empty() {
                out.write_all(embedded_dcp)?;
            }
            if let Some(cov) = coverage {
                out.write_all(&cov.values)?;
            }
            out.flush()?;
        }
        let path = file_in(&dir.path, key);
        file.persist(&path)?;
        // Moved meanwhile: the old directory's entries were removed, or are
        // about to be, and this one goes too, so none outlives the move.
        if self.location() != dir {
            let _ = fs::remove_file(&path);
            return Ok(());
        }
        self.trim(&dir.path)
    }
    /// Removes the least recently used entries until `dir` fits the cap.
    fn trim(&self, dir: &Path) -> Result<()> {
        trim(dir, DECODED.extension, self.limit())
    }
    /// Removes stale, corrupt, expired and over-cap entries (and orphaned
    /// temporary files) from the current cache directory. Intended to run once
    /// at startup in the background.
    pub fn collect_garbage(&self, cancel: Cancel<'_>) -> GcStats {
        self.collect_garbage_at(SystemTime::now(), cancel)
    }
    pub(crate) fn collect_garbage_at(&self, now: SystemTime, cancel: Cancel<'_>) -> GcStats {
        if !self.0.kept {
            return GcStats::default();
        }
        let dir = self.dir();
        let expected_version = decode_version();
        let current_build = self.0.build.as_str();
        collect_dir(
            &dir,
            || self.dir() == dir,
            DECODED.extension,
            || self.limit(),
            Some(DEFAULT_MAX_AGE),
            now,
            cancel,
            |path, _| inspect_decoded_entry(path, &expected_version, current_build),
        )
    }
}
/// How a cache entry's build scope compares to the running cache's scope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EntryScope {
    /// Belongs to this cache's build scope.
    Current,
    /// Belongs to a development build while a release build is running: kept
    /// until [`DEV_ENTRY_MAX_AGE`], evicted before [`Self::Current`] if over cap.
    ForeignDev,
    /// Belongs to a release (or non-dev) build while a development build is
    /// running: left untouched so local dev runs do not wipe installed caches.
    ForeignRelease,
    /// Legacy, superseded, or another build's entry that can be deleted now.
    Prune,
}
/// What inspecting one cache entry's header concluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Inspect {
    Keep(EntryScope),
    Prune,
    Skip,
}
/// Classifies an entry's `build` tag against the running cache's `current`
/// build scope.
pub(crate) fn classify_build(current: &str, entry: &str) -> EntryScope {
    if entry.is_empty() {
        return EntryScope::Prune;
    }
    if entry == current {
        return EntryScope::Current;
    }
    if current == RELEASE_BUILD {
        if entry.starts_with(DEV_BUILD_PREFIX) {
            EntryScope::ForeignDev
        } else {
            EntryScope::Prune
        }
    } else if current.starts_with(DEV_BUILD_PREFIX) {
        if entry.starts_with(DEV_BUILD_PREFIX) {
            EntryScope::Prune
        } else {
            EntryScope::ForeignRelease
        }
    } else {
        EntryScope::Prune
    }
}
/// Reads a magic-prefixed, length-delimited JSON header from `path` without
/// touching the payload. Returns `Err` on transient I/O errors (caller skips),
/// `Ok(None)` on corrupt or truncated framing/JSON (caller prunes), and
/// `Ok(Some((header, header_len, file_size)))` on a valid header, with
/// `file_size` read from the opened file handle to avoid a stat-vs-open race.
pub(crate) fn read_framed_header<T: serde::de::DeserializeOwned>(
    path: &Path,
    expected_magic: &[u8; 8],
    max_header: usize,
) -> std::io::Result<Option<(T, u64, u64)>> {
    let file = fs::File::open(path)?;
    let file_size = file.metadata()?.len();
    let mut reader = std::io::BufReader::new(file);
    let mut magic = [0u8; 8];
    if let Err(e) = reader.read_exact(&mut magic) {
        return if e.kind() == ErrorKind::UnexpectedEof {
            Ok(None)
        } else {
            Err(e)
        };
    }
    if &magic != expected_magic {
        return Ok(None);
    }
    let mut len = [0u8; 4];
    if let Err(e) = reader.read_exact(&mut len) {
        return if e.kind() == ErrorKind::UnexpectedEof {
            Ok(None)
        } else {
            Err(e)
        };
    }
    let len = u32::from_le_bytes(len) as usize;
    if len >= max_header {
        return Ok(None);
    }
    let mut buf = vec![0u8; len];
    if let Err(e) = reader.read_exact(&mut buf) {
        return if e.kind() == ErrorKind::UnexpectedEof {
            Ok(None)
        } else {
            Err(e)
        };
    }
    match serde_json::from_slice(&buf) {
        Ok(header) => Ok(Some((header, len as u64, file_size))),
        Err(_) => Ok(None),
    }
}
/// Subset of [`Header`] fields inspected during startup garbage collection,
/// avoiding full deserialization of [`CachedMetadata`] (and staying compatible
/// with foreign builds whose metadata schema may differ).
#[derive(Deserialize)]
struct GcHeader {
    #[serde(default)]
    version: String,
    #[serde(default)]
    build: String,
    width: u32,
    height: u32,
    scale_factor: f32,
    recovered: u64,
    #[serde(default)]
    embedded_dcp: u64,
    #[serde(default)]
    coverage: Option<[u32; 2]>,
}
fn inspect_decoded_entry(path: &Path, expected_version: &str, current_build: &str) -> Inspect {
    let (header, len, file_size) = match read_framed_header::<GcHeader>(path, MAGIC, MAX_HEADER) {
        Ok(Some(parsed)) => parsed,
        Ok(None) => return Inspect::Prune,
        Err(_) => return Inspect::Skip,
    };
    let scope = classify_build(current_build, &header.build);
    if matches!(scope, EntryScope::ForeignRelease | EntryScope::ForeignDev) {
        return Inspect::Keep(scope);
    }
    if scope == EntryScope::Prune {
        return Inspect::Prune;
    }
    let n = u64::from(header.width).saturating_mul(u64::from(header.height));
    let coverage_bytes = match header.coverage {
        Some([cw, ch]) => {
            let count = u64::from(cw).saturating_mul(u64::from(ch));
            if count == 0 || count > MAX_PIXELS {
                return Inspect::Prune;
            }
            count
        }
        None => 0,
    };
    let expected_size = 12u64
        .checked_add(len)
        .and_then(|s| s.checked_add(n.checked_mul(12)?))
        .and_then(|s| s.checked_add(header.recovered.checked_mul(16)?))
        .and_then(|s| s.checked_add(header.embedded_dcp))
        .and_then(|s| s.checked_add(coverage_bytes));
    if !header.scale_factor.is_finite()
        || n == 0
        || n > MAX_PIXELS
        || header.recovered > n
        || header.embedded_dcp > MAX_EMBEDDED_DCP
        || expected_size != Some(file_size)
        || header.version != expected_version
    {
        return Inspect::Prune;
    }
    Inspect::Keep(EntryScope::Current)
}
fn is_orphan_temp(path: &Path) -> bool {
    path.extension().is_none()
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(".tmp") && n.len() > 4)
}
/// Runs one startup garbage collection pass over `dir`: removes stale or
/// corrupt `extension` entries, expired entries, orphaned `.tmp*` staging
/// files, and trims remaining entries to `limit`. Skips symlinks and
/// directories without following them, and stops promptly on `cancel` or
/// directory relocation.
#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_dir(
    dir: &Path,
    dir_still_current: impl Fn() -> bool,
    extension: &str,
    limit: impl Fn() -> u64,
    max_age: Option<Duration>,
    now: SystemTime,
    cancel: Cancel<'_>,
    inspect: impl Fn(&Path, u64) -> Inspect,
) -> GcStats {
    let mut stats = GcStats::default();
    if cancel.is_cancelled() || !dir_still_current() {
        return stats;
    }
    let Ok(read_dir) = fs::read_dir(dir) else {
        return stats;
    };
    // `(priority, modified, size, path)` where priority 0 (ForeignDev) is
    // evicted before priority 1 (Current) when trimming to `limit`.
    let mut kept: Vec<(u8, SystemTime, u64, PathBuf)> = Vec::new();
    for entry in read_dir {
        if cancel.is_cancelled() || !dir_still_current() {
            return stats;
        }
        let Ok(entry) = entry else { continue };
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_file() {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let size = meta.len();
        let modified = meta.modified().ok();
        if is_orphan_temp(&path) {
            if modified
                .is_some_and(|m| now.duration_since(m).is_ok_and(|age| age > ORPHAN_TEMP_AGE))
                && fs::remove_file(&path).is_ok()
            {
                stats.removed += 1;
                stats.freed_bytes += size;
            }
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some(extension) {
            continue;
        }
        match inspect(&path, size) {
            Inspect::Skip => continue,
            Inspect::Prune => {
                if fs::remove_file(&path).is_ok() {
                    stats.removed += 1;
                    stats.freed_bytes += size;
                }
            }
            Inspect::Keep(EntryScope::ForeignRelease) => {}
            Inspect::Keep(EntryScope::ForeignDev) => {
                if modified.is_some_and(|m| {
                    now.duration_since(m)
                        .is_ok_and(|age| age > DEV_ENTRY_MAX_AGE)
                }) {
                    if fs::remove_file(&path).is_ok() {
                        stats.removed += 1;
                        stats.freed_bytes += size;
                    }
                } else {
                    kept.push((0, modified.unwrap_or(now), size, path));
                }
            }
            Inspect::Keep(EntryScope::Current) => {
                if let Some(ttl) = max_age
                    && modified.is_some_and(|m| now.duration_since(m).is_ok_and(|age| age > ttl))
                {
                    if fs::remove_file(&path).is_ok() {
                        stats.removed += 1;
                        stats.freed_bytes += size;
                    }
                } else {
                    kept.push((1, modified.unwrap_or(now), size, path));
                }
            }
            Inspect::Keep(EntryScope::Prune) => {
                if fs::remove_file(&path).is_ok() {
                    stats.removed += 1;
                    stats.freed_bytes += size;
                }
            }
        }
    }
    if cancel.is_cancelled() || !dir_still_current() {
        return stats;
    }
    let cap = limit();
    let mut total: u64 = kept.iter().map(|e| e.2).sum();
    if total <= cap {
        return stats;
    }
    kept.sort();
    for (_, _, size, path) in kept {
        if total <= cap || cancel.is_cancelled() || !dir_still_current() {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total -= size;
            stats.removed += 1;
            stats.freed_bytes += size;
        }
    }
    stats
}
/// Removes the least recently used `extension` entries of `dir` until they fit `limit`.
pub(crate) fn trim(dir: &Path, extension: &str, limit: u64) -> Result<()> {
    let mut entries: Vec<(SystemTime, u64, PathBuf)> = fs::read_dir(dir)?
        .filter_map(|e| {
            let e = e.ok()?;
            let path = e.path();
            (path.extension()? == extension).then_some(())?;
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), path))
        })
        .collect();
    let mut total: u64 = entries.iter().map(|e| e.1).sum();
    entries.sort();
    for (_, size, path) in entries {
        if total <= limit {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
    Ok(())
}
fn file_in(dir: &Path, key: &str) -> PathBuf {
    entry_in(dir, key, DECODED.extension)
}
/// The file of `key` in `dir`.
pub(crate) fn entry_in(dir: &Path, key: &str, extension: &str) -> PathBuf {
    let hash = crate::storage::fnv1a(crate::storage::FNV_OFFSET, key.as_bytes());
    dir.join(format!("{hash:016x}.{extension}"))
}
/// Removes every `extension` entry of `dir`, and nothing else. Returns how many.
pub(crate) fn purge(dir: &Path, extension: &str) -> usize {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == extension))
        .filter(|e| fs::remove_file(e.path()).is_ok())
        .count()
}
/// Fills `buf` from `offset`, in parallel chunks: one reader leaves most of an SSD's
/// bandwidth unused on a 700 MB image.
pub(crate) fn read_at(file: &fs::File, offset: u64, buf: &mut [u8]) -> Result<()> {
    const CHUNK: usize = 16 << 20;
    buf.par_chunks_mut(CHUNK)
        .enumerate()
        .try_for_each(|(i, chunk)| -> std::io::Result<()> {
            let at = offset + (i * CHUNK) as u64;
            #[cfg(unix)]
            {
                std::os::unix::fs::FileExt::read_exact_at(file, chunk, at)
            }
            #[cfg(windows)]
            {
                let mut done = 0;
                while done < chunk.len() {
                    let n = std::os::windows::fs::FileExt::seek_read(
                        file,
                        &mut chunk[done..],
                        at + done as u64,
                    )?;
                    if n == 0 {
                        return Err(std::io::ErrorKind::UnexpectedEof.into());
                    }
                    done += n;
                }
                Ok(())
            }
            #[cfg(not(any(unix, windows)))]
            {
                let _ = (file, chunk, at);
                Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "Positional file reads are unsupported on this target",
                ))
            }
        })?;
    Ok(())
}
/// Puts each change's recovered value in `pixels`, the image as decoded, which
/// become the recovered image's. Returns which pixels changed, one bit a pixel
/// (64 a word, from the lowest bit), and the values those had, in pixel order:
/// what [`Pixels::pair_masked`] takes. `changes` must be in ascending order of
/// index, each within `pixels`, as [`DecodeCache::store`] writes them.
fn exchange(pixels: &mut [[f32; 3]], changes: &[Change]) -> Result<(Vec<u64>, Vec<[f32; 3]>)> {
    let n = pixels.len();
    ensure!(
        changes.par_windows(2).all(|w| w[0].index < w[1].index)
            && changes.last().is_none_or(|c| (c.index as usize) < n),
        "Invalid recovered pixel"
    );
    let mut changed = vec![0u64; n.div_ceil(64)];
    let mut had = vec![[0f32; 3]; changes.len()];
    // A photo recovery changed much of has millions of changes (17 million in one
    // measured), so they are shared out: each task takes a run of changes and the
    // whole words of the mask they fall in, with those words' pixels, so no two
    // tasks write to the same word, pixel or value.
    let mut tasks = Vec::new();
    let (mut words, mut pixels, mut values) = (&mut changed[..], pixels, &mut had[..]);
    let (mut start, mut first_word) = (0, 0);
    while start < changes.len() {
        let mut end = (start + TAKE).min(changes.len());
        // On to the first change that falls in another word.
        while end < changes.len() && changes[end].index / 64 == changes[end - 1].index / 64 {
            end += 1;
        }
        let next_word = match changes.get(end) {
            Some(change) => change.index as usize / 64,
            None => n.div_ceil(64),
        };
        let count = next_word - first_word;
        let (task_words, rest) = std::mem::take(&mut words).split_at_mut(count);
        words = rest;
        let split = (count * 64).min(pixels.len());
        let (task_pixels, rest) = std::mem::take(&mut pixels).split_at_mut(split);
        pixels = rest;
        let (task_values, rest) = std::mem::take(&mut values).split_at_mut(end - start);
        values = rest;
        let run = &changes[start..end];
        tasks.push((run, task_words, task_pixels, task_values, first_word * 64));
        (start, first_word) = (end, next_word);
    }
    tasks
        .into_par_iter()
        .for_each(|(run, words, pixels, values, first)| {
            for (change, had) in run.iter().zip(values) {
                let i = change.index as usize - first;
                *had = std::mem::replace(&mut pixels[i], change.value);
                words[i / 64] |= 1 << (i % 64);
            }
        });
    Ok((changed, had))
}
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Change {
    index: u32,
    value: [f32; 3],
}
// SAFETY: four 4-byte fields, `repr(C)`, no padding; every bit pattern is valid.
unsafe impl bytemuck::Zeroable for Change {}
unsafe impl bytemuck::Pod for Change {}

#[cfg(test)]
mod tests {
    use super::*;
    /// A decode is filed under the file's identity, the decode output version,
    /// the demosaic and the build scope.
    #[test]
    fn a_decode_key_keeps_its_form() {
        let id = crate::storage::Identity {
            size: 12,
            modified_ns: 34,
            prefix_hash: "ab".into(),
        };
        let cache = DecodeCache::new("/cache".into(), 1, "release");
        assert_eq!(
            cache.key_of(&id, Demosaic::Rawmakase),
            format!("ab-12-34-{}-Rawmakase-release", decode_version())
        );
    }
    /// Two caches in one folder with two builds don't read each other's
    /// entries, and a cache given up for a chosen folder goes back to the one
    /// it was made with, not to the platform's.
    #[test]
    fn a_cache_reads_only_its_builds_entries_and_returns_to_its_own_folder() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let chart =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("../../tests/corpus/charts/synthetic-d65.dng");
        let one = DecodeCache::new(dir.path().join("decoded"), u64::MAX, "build-1");
        let two = DecodeCache::new(dir.path().join("decoded"), u64::MAX, "build-2");
        let (a, b) = (
            one.key(&chart, Demosaic::Rawmakase)?,
            two.key(&chart, Demosaic::Rawmakase)?,
        );
        assert_ne!(a, b);
        one.store(&a, &image(4, 3, 0.2))?;
        assert!(one.contains(&a) && !two.contains(&b));
        let chosen = tempfile::tempdir()?;
        one.set_folder(Some(chosen.path()));
        assert_eq!(one.dir(), chosen.path().join(CHOSEN_SUBFOLDER));
        one.set_folder(None);
        assert_eq!(one.dir(), dir.path().join("decoded"));
        Ok(())
    }
    /// No cache keeps nothing, but refuses what a cache refuses.
    #[test]
    fn no_cache_refuses_an_image_a_cache_would() {
        let mut rendered = image(4, 3, 0.2);
        rendered.metadata.source = rawmakase_model::camera_data::Source::Rendered;
        let none = DecodeCache::none();
        assert!(none.store("r", &rendered).is_err(), "RAWs only");
        none.store("a", &image(4, 3, 0.2)).unwrap();
        assert!(!none.contains("a") && none.load("a", &image(4, 3, 0.2).metadata).is_none());
    }
    #[test]
    fn changed_limit_reaches_existing_workers_and_controls_eviction() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut rendered = image(4, 3, 0.2);
        rendered.metadata.source = rawmakase_model::camera_data::Source::Rendered;
        assert!(
            DecodeCache::new(dir.path().join("rendered"), u64::MAX, "test")
                .store("r", &rendered)
                .is_err(),
            "the decode cache keeps RAWs only"
        );
        let cache = DecodeCache::new(dir.path().to_path_buf(), 1, "test");
        let worker = cache.clone();
        cache.set_limit(1 << 20);
        worker.store("a", &image(40, 30, 0.2))?;
        assert!(cache.contains("a"));
        cache.set_limit(1);
        worker.store("b", &image(40, 30, 0.4))?;
        assert!(!cache.contains("a"));
        assert!(!cache.contains("b"));
        Ok(())
    }

    #[test]
    fn a_chosen_folder_reaches_existing_workers_and_relocating_removes_old_entries() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().join("default"), u64::MAX, "test");
        let worker = cache.clone();
        cache.store("a", &image(40, 30, 0.2))?;
        fs::write(dir.path().join("default/notes.txt"), "kept")?;
        let chosen = dir.path().join("other drive");
        fs::create_dir(&chosen)?;
        assert_eq!(cache.relocate(Some(&chosen))?, 1);
        assert_eq!(worker.dir(), chosen.join(CHOSEN_SUBFOLDER));
        assert_eq!(worker.folder(), Some(chosen.clone()));
        assert!(!worker.contains("a"));
        assert!(dir.path().join("default/notes.txt").is_file());
        worker.store("b", &image(40, 30, 0.4))?;
        assert!(cache.contains("b"));
        assert!(fs::read_dir(chosen.join(CHOSEN_SUBFOLDER))?.count() == 1);
        // Choosing the same folder again removes nothing.
        assert_eq!(cache.relocate(Some(&chosen))?, 0);
        assert!(cache.contains("b"));
        Ok(())
    }

    /// A chosen folder whose cache subfolder cannot be made or written keeps
    /// the cache, and its entries, where they are.
    #[test]
    fn relocating_to_an_unusable_folder_changes_nothing() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().join("default"), u64::MAX, "test");
        cache.store("a", &image(40, 30, 0.2))?;
        let blocked = dir.path().join("blocked");
        fs::create_dir(&blocked)?;
        fs::write(blocked.join(CHOSEN_SUBFOLDER), "a file, not a folder")?;
        for folder in [blocked, dir.path().join("missing")] {
            assert!(cache.relocate(Some(&folder)).is_err());
            assert_eq!(cache.dir(), dir.path().join("default"));
            assert!(cache.contains("a"));
        }
        Ok(())
    }

    /// An unplugged drive's folder is not recreated on the system disk: storing
    /// fails and nothing is written.
    #[test]
    fn a_missing_chosen_folder_is_not_created() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().join("default"), u64::MAX, "test");
        let unplugged = dir.path().join("Volumes/Photos SSD");
        cache.set_folder(Some(&unplugged));
        assert!(cache.store("a", &image(40, 30, 0.2)).is_err());
        assert!(!dir.path().join("Volumes").exists());
        assert!(!cache.contains("a"));
        Ok(())
    }

    fn image(width: u32, height: u32, seed: f32) -> CameraImage {
        let mut im = CameraImage {
            recovered: Default::default(),
            width,
            height,
            pixels: (0..width * height)
                .map(|i| [(i as f32 * 0.1 + seed).sin().abs(), 0.5, seed])
                .collect(),
            metadata: Metadata::default(),
            fast: false,
            scale_factor: 1.5,
            scale_clipped: 7,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let mut recovered = im.clone();
        recovered.pixels[3] = [2., 3., 4.];
        im.recovered = Arc::new(recovered).into();
        im
    }
    /// A loaded entry holds one buffer for the image and its recovered image,
    /// both read as they were stored. Storing it again writes the entry an image
    /// with a buffer each wrote, byte for byte, without copying the image out.
    #[test]
    fn a_loaded_entry_is_one_buffer_and_stores_the_same_entry() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let first = DecodeCache::new(dir.path().join("first"), u64::MAX, "test");
        let second = DecodeCache::new(dir.path().join("second"), u64::MAX, "test");
        let metadata = Metadata::default();
        // Pixels recovery changed at both ends, next to each other and apart.
        let mut a = image(70, 30, 0.2);
        let mut recovered = (**a.recovered.get().unwrap()).clone();
        for i in [0, 1, 63, 64, 1000, 2099] {
            recovered.pixels[i] = [5., 6., i as f32];
        }
        a.recovered = Arc::new(recovered).into();
        let apart = a.recovered.get().unwrap();
        assert!(!a.pixels.shares_buffer(&apart.pixels));
        first.store("a", &a)?;
        let loaded = first.load("a", &metadata).unwrap();
        let one = loaded.recovered.get().unwrap();
        assert!(loaded.pixels.shares_buffer(&one.pixels));
        assert_eq!(loaded.pixels, a.pixels);
        assert_eq!(one.pixels, apart.pixels);
        assert_eq!(
            loaded.pixels.differing().collect::<Vec<_>>(),
            [0, 1, 3, 63, 64, 1000, 2099]
        );
        second.store("a", &loaded)?;
        assert_eq!(fs::read(first.file("a"))?, fs::read(second.file("a"))?);
        assert!(loaded.pixels.shares_buffer(&one.pixels));
        // Read as one slice, the image is copied out and holds a buffer of its own
        // again: it still stores the same entry.
        assert_eq!(loaded.pixels[..].len(), 2100);
        assert!(!loaded.pixels.shares_buffer(&one.pixels));
        let third = DecodeCache::new(dir.path().join("third"), u64::MAX, "test");
        third.store("a", &loaded)?;
        assert_eq!(fs::read(first.file("a"))?, fs::read(third.file("a"))?);
        // An image recovery changed nowhere: no changes stored, one buffer loaded.
        let mut same = image(70, 30, 0.4);
        same.recovered = Arc::new(CameraImage {
            recovered: Default::default(),
            ..same.clone()
        })
        .into();
        first.store("same", &same)?;
        let loaded = first.load("same", &metadata).unwrap();
        let one = loaded.recovered.get().unwrap();
        assert_eq!(loaded.pixels.as_ptr(), one.pixels.as_ptr());
        assert_eq!((&loaded.pixels, &one.pixels), (&same.pixels, &same.pixels));
        Ok(())
    }
    /// A zero recovery gave another sign is a change, and a NaN it left as it was
    /// is none, whether the two images hold one buffer or a buffer each: the
    /// loaded recovered image is the stored one bit for bit.
    #[test]
    fn changes_are_of_bits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "test");
        let mut apart = image(40, 30, 0.2);
        apart.pixels[5] = [-0., 0.5, 0.25];
        apart.pixels[6] = [f32::NAN, 0.5, 0.25];
        let mut recovered = apart.clone();
        recovered.recovered = Default::default();
        recovered.pixels[5] = [0., 0.5, 0.25];
        let bits = |image: &CameraImage| -> Vec<[u32; 3]> {
            let pixels = image.pixels.range(0..image.pixels.len());
            pixels.iter().map(|p| p.map(f32::to_bits)).collect()
        };
        let expected = (bits(&apart), bits(&recovered));
        apart.recovered = Arc::new(recovered).into();
        cache.store("apart", &apart)?;
        let one = cache.load("apart", &Metadata::default()).unwrap();
        assert_eq!(one.pixels.differing().collect::<Vec<_>>(), [5]);
        cache.store("one", &one)?;
        for key in ["apart", "one"] {
            let loaded = cache.load(key, &Metadata::default()).unwrap();
            let got = (bits(&loaded), bits(loaded.recovered.get().unwrap()));
            assert!(got == expected, "{key}");
        }
        Ok(())
    }
    /// An entry with more changed pixels than one task puts back loads as it was
    /// stored. Dense: changes next to each other, across the words of the mask and
    /// across the tasks' shares, and the image's last pixel. Sparse: none in the
    /// first words, and stretches without any, short and long, between changes.
    /// Both: a stretch without any where one task's share ends and the next begins.
    #[test]
    fn many_changes_load_as_they_were_stored() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "test");
        let dense = |i: usize, n: usize| !i.is_multiple_of(3) || i == 3 || i == n - 1;
        let sparse = |i: usize, _: usize| {
            i >= 200
                && i.is_multiple_of(7)
                && !(30_000..31_000).contains(&i)
                && !(100_000..140_000).contains(&i)
        };
        type Changed = fn(usize, usize) -> bool;
        let cases: [(&str, u32, u32, Changed); 2] =
            [("dense", 301, 211, dense), ("sparse", 701, 400, sparse)];
        for (name, width, height, is_changed) in cases {
            let mut a = image(width, height, 0.2);
            let mut recovered = (**a.recovered.get().unwrap()).clone();
            // `image` changed pixel 3; here the case alone says which pixels changed.
            recovered.pixels[3] = a.pixels[3];
            let n = recovered.pixels.len();
            let mut changed: Vec<usize> = (0..n).filter(|i| is_changed(*i, n)).collect();
            // And none in the 3,000 pixels after the last change of the first
            // task's share, so whole words without a change lie between two shares.
            let share = changed[TAKE - 1];
            changed.retain(|i| !(share + 1..=share + 3_000).contains(i));
            assert!(changed[TAKE] / 64 > share / 64 + 40, "{name}");
            assert!(changed.len() > 2 * TAKE && !n.is_multiple_of(64), "{name}");
            for &i in &changed {
                recovered.pixels[i] = [9., i as f32, 0.5];
            }
            a.recovered = Arc::new(recovered).into();
            cache.store(name, &a)?;
            let loaded = cache.load(name, &Metadata::default()).unwrap();
            let one = loaded.recovered.get().unwrap();
            assert!(loaded.pixels.shares_buffer(&one.pixels), "{name}");
            assert!(
                loaded.pixels.differing().eq(changed.iter().copied()),
                "{name}"
            );
            assert!(loaded.pixels == a.pixels, "{name}: the image as decoded");
            assert!(
                one.pixels == a.recovered.get().unwrap().pixels,
                "{name}: the recovered image"
            );
        }
        Ok(())
    }
    /// An entry whose changed pixels are out of order, or outside the image, is a
    /// miss: the photo is decoded again.
    #[test]
    fn an_entry_with_changes_out_of_order_is_a_miss() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "test");
        let mut a = image(40, 30, 0.2);
        let mut recovered = (**a.recovered.get().unwrap()).clone();
        recovered.pixels[700] = [7.; 3];
        a.recovered = Arc::new(recovered).into();
        cache.store("a", &a)?;
        let stored = fs::read(cache.file("a"))?;
        assert!(cache.load("a", &Metadata::default()).is_some());
        // The two changes (pixels 3 and 700) are the entry's last 32 bytes.
        let (rest, changes) = stored.split_at(stored.len() - 32);
        let swapped = [rest, &changes[16..], &changes[..16]].concat();
        fs::write(cache.file("a"), swapped)?;
        assert!(cache.load("a", &Metadata::default()).is_none());
        let repeated = [rest, &changes[..16], &changes[..16]].concat();
        fs::write(cache.file("a"), repeated)?;
        assert!(cache.load("a", &Metadata::default()).is_none());
        let mut outside = stored.clone();
        let at = outside.len() - 16;
        outside[at..at + 4].copy_from_slice(&1200u32.to_le_bytes());
        fs::write(cache.file("a"), outside)?;
        assert!(cache.load("a", &Metadata::default()).is_none());
        fs::write(cache.file("a"), stored)?;
        assert!(cache.load("a", &Metadata::default()).is_some());
        Ok(())
    }
    #[test]
    fn entries_round_trip_and_stay_within_the_cap() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().join("decoded"), u64::MAX, "test");
        let metadata = Metadata {
            make: "Test".into(),
            ..Default::default()
        };
        assert!(cache.load("a", &metadata).is_none());
        let a = image(40, 30, 0.2);
        cache.store("a", &a)?;
        assert!(cache.contains("a"));
        let entry_size = fs::metadata(cache.file("a"))?.len();
        cache.set_limit(2 * entry_size + 64);
        let loaded = cache.load("a", &metadata).unwrap();
        assert_eq!(loaded.pixels, a.pixels);
        assert_eq!(loaded.metadata.make, "Test");
        assert_eq!((loaded.scale_factor, loaded.scale_clipped), (1.5, 7));
        assert_eq!(
            loaded.recovered.get().unwrap().pixels,
            a.recovered.get().unwrap().pixels
        );
        // Another key never reads this entry, even on a file-name collision.
        assert!(DecodeCache::read(&cache.file("a"), "b", Some(&metadata), None).is_err());
        // A truncated entry is a miss.
        let bytes_on_disk = fs::read(cache.file("a"))?;
        fs::write(cache.file("a"), &bytes_on_disk[..bytes_on_disk.len() - 4])?;
        assert!(cache.load("a", &metadata).is_none());
        cache.store("a", &a)?;
        std::thread::sleep(std::time::Duration::from_millis(20));
        cache.store("b", &image(40, 30, 0.4))?;
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(cache.load("a", &metadata).is_some());
        std::thread::sleep(std::time::Duration::from_millis(20));
        // The least recently used entry goes first.
        cache.store("c", &image(40, 30, 0.6))?;
        assert!(cache.contains("a") && cache.contains("c") && !cache.contains("b"));
        Ok(())
    }

    /// `load_cached` restores full file-derived metadata (including skipped fields
    /// such as `focus_distance = INFINITY`, `embedded_dcp`, and `coverage`) without
    /// requiring the caller to reopen the RAW file.
    #[test]
    fn load_cached_round_trips_full_file_metadata() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "test");
        let mut a = image(8, 6, 0.3);
        a.metadata.make = "Sony".into();
        a.metadata.model = "ILCE-7RM3A".into();
        a.metadata.exif_make = "SONY".into();
        a.metadata.exif_model = "ILCE-7RM3A".into();
        a.metadata.sensor_crop = Some(1.5);
        a.metadata.focus_distance = f32::INFINITY;
        a.metadata.matrix_source = MatrixSource::AdobeDng;
        a.metadata.camera_look = Some("Standard".into());
        a.metadata.aspect_marker = Some(2.35);
        a.metadata.embedded_profile_status = EmbeddedProfileStatus::Usable;
        a.metadata.distortion_correction_already_applied = true;
        a.metadata.levels = Some([512, 15360, 16383]);
        a.metadata.embedded_dcp = Some(Arc::from(vec![1u8, 2, 3, 4, 5]));
        a.metadata.coverage = Some(Arc::new(Coverage::new(8, 6, vec![255; 48]).unwrap()));
        cache.store("meta", &a)?;

        let loaded = cache
            .load_cached("meta", &crate::photo::LensProfiles::none())
            .unwrap();
        let m = &loaded.metadata;
        assert_eq!(m.make, "Sony");
        assert_eq!(m.model, "ILCE-7RM3A");
        assert_eq!(m.exif_make, "SONY");
        assert_eq!(m.exif_model, "ILCE-7RM3A");
        assert_eq!(m.sensor_crop, Some(1.5));
        assert!(m.focus_distance.is_infinite() && m.focus_distance.is_sign_positive());
        assert_eq!(m.matrix_source, MatrixSource::AdobeDng);
        assert_eq!(m.camera_look.as_deref(), Some("Standard"));
        assert_eq!(m.aspect_marker, Some(2.35));
        assert_eq!(m.embedded_profile_status, EmbeddedProfileStatus::Usable);
        assert!(m.distortion_correction_already_applied);
        assert_eq!(m.levels, Some([512, 15360, 16383]));
        assert_eq!(m.embedded_dcp.as_deref(), Some(&[1u8, 2, 3, 4, 5][..]));
        let cov = m.coverage.as_ref().expect("coverage restored");
        assert_eq!((cov.width, cov.height, cov.values.len()), (8, 6, 48));
        assert_eq!(
            loaded.recovered.get().unwrap().metadata.exif_make,
            "SONY",
            "recovered twin shares restored metadata"
        );
        Ok(())
    }

    /// Non-finite floats in `Metadata` (other than `focus_distance`, which is
    /// bit-encoded) and infrared scans are refused before writing so `store` never
    /// leaves an unreadable entry on disk; a damaged cache header with an invalid
    /// `LensCorrection` is rejected as a miss on `load_cached`.
    #[test]
    fn store_and_load_cached_validate_metadata_and_reject_corrupt_lens_tables() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "test");

        let mut inf_iso = image(8, 6, 0.2);
        inf_iso.metadata.iso = f32::INFINITY;
        assert!(cache.store("inf-iso", &inf_iso).is_err());
        assert!(!cache.contains("inf-iso"));

        let mut ir = image(8, 6, 0.2);
        ir.metadata.has_infrared = true;
        assert!(cache.store("ir", &ir).is_err());
        assert!(!cache.contains("ir"));

        // Write an entry whose header JSON carries a malformed Radial (empty knots),
        // which parses as JSON but fails `LensCorrection::validate`.
        let mut bad_lens = image(8, 6, 0.2);
        bad_lens.metadata.lens = Some(LensCorrection {
            source: "test".into(),
            default_on: true,
            vignetting: Some(rawmakase_model::optics::Radial {
                knots: vec![],
                values: vec![],
            }),
            vignetting_measured: false,
            distortion: None,
            chromatic: None,
            chromatic_at_source: false,
            gain_map: None,
            centre: LensCorrection::image_centre(),
        });
        // `store` itself refuses the malformed correction.
        assert!(cache.store("bad-lens", &bad_lens).is_err());

        // Also craft a valid entry on disk, then patch its JSON header to inject
        // a malformed `lens` table so `load_cached` must reject it as a miss.
        let good = image(8, 6, 0.2);
        cache.store("crafted", &good)?;
        let raw_bytes = fs::read(cache.file("crafted"))?;
        let header_len = u32::from_le_bytes(raw_bytes[8..12].try_into().unwrap()) as usize;
        let mut header: Header = serde_json::from_slice(&raw_bytes[12..12 + header_len])?;
        header.metadata.metadata.lens = bad_lens.metadata.lens;
        let bad_header = serde_json::to_vec(&header)?;
        let mut crafted = Vec::new();
        crafted.extend_from_slice(MAGIC);
        crafted.extend_from_slice(&(bad_header.len() as u32).to_le_bytes());
        crafted.extend_from_slice(&bad_header);
        crafted.extend_from_slice(&raw_bytes[12 + header_len..]);
        fs::write(cache.file("crafted"), crafted)?;
        assert!(
            cache
                .load_cached("crafted", &crate::photo::LensProfiles::none())
                .is_none()
        );
        Ok(())
    }

    /// `lens_model_derived` distinguishes a synthesized lens name from a file's own
    /// `EXIF:LensModel`: a file's genuine name matching `lens_info_name` is preserved,
    /// while a derived `lens_by_id` or `lens_info` name is cleanly re-evaluated on
    /// `load_cached` when imported lens profiles change.
    #[test]
    fn load_cached_re_evaluates_derived_lens_model_without_clobbering_file_name() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "test");

        // 1. Genuine file `lens_model` equal to `lens_info_name` must not be cleared.
        let info = [18., 55., 3.5, 5.6];
        let info_name = rawmakase_model::lens::lcp::lens_info_name(info);
        let mut genuine = image(8, 6, 0.2);
        genuine.metadata.lens_model = info_name.clone();
        genuine.metadata.lens_info = Some(info);
        genuine.metadata.lens_model_derived = false;
        crate::photo::apply_lens_profiles(
            &mut genuine.metadata,
            &crate::photo::LensProfiles::none(),
        );
        assert_eq!(genuine.metadata.lens_model, info_name);
        assert!(!genuine.metadata.lens_model_derived);

        // 2. Synthesized `lens_by_id` name stored in cache is cleared when the LCP
        //    profile is no longer present on reload.
        let mut derived = image(8, 6, 0.2);
        derived.metadata.lens_model = "Removed LCP Lens".into();
        derived.metadata.lens_id = 154;
        derived.metadata.lens_model_derived = true;
        cache.store("derived", &derived)?;
        let reloaded = cache
            .load_cached("derived", &crate::photo::LensProfiles::none())
            .unwrap();
        assert!(
            reloaded.metadata.lens_model.is_empty(),
            "stale derived lens_by_id name must clear when LCP is absent"
        );
        assert!(!reloaded.metadata.lens_model_derived);
        Ok(())
    }

    fn write_raw_header_entry(
        path: &Path,
        header: &serde_json::Value,
        payload_bytes: usize,
    ) -> Result<()> {
        let header_bytes = serde_json::to_vec(header)?;
        let mut buf = Vec::with_capacity(12 + header_bytes.len() + payload_bytes);
        buf.extend_from_slice(MAGIC);
        buf.extend_from_slice(&(header_bytes.len() as u32).to_le_bytes());
        buf.extend_from_slice(&header_bytes);
        buf.resize(buf.len() + payload_bytes, 0);
        fs::write(path, buf)?;
        Ok(())
    }

    fn set_age(path: &Path, now: SystemTime, age: Duration) -> Result<()> {
        fs::File::options()
            .write(true)
            .open(path)?
            .set_modified(now - age)?;
        Ok(())
    }

    #[test]
    fn gc_prunes_legacy_stale_corrupt_expired_and_orphaned_temps_while_keeping_valid() -> Result<()>
    {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, RELEASE_BUILD);
        let now = SystemTime::now();

        // Current valid entry (fresh, including embedded_dcp and coverage sections): kept.
        let mut fresh_im = image(4, 3, 0.2);
        fresh_im.metadata.embedded_dcp = Some(Arc::from(vec![1u8, 2, 3, 4, 5]));
        fresh_im.metadata.coverage = Some(Arc::new(Coverage::new(4, 3, vec![255; 12]).unwrap()));
        cache.store("fresh", &fresh_im)?;
        // Current valid entry older than 30 days: expired and removed.
        cache.store("expired", &image(4, 3, 0.3))?;
        set_age(
            &cache.file("expired"),
            now,
            DEFAULT_MAX_AGE + Duration::from_secs(60),
        )?;
        // Entry with future mtime (clock skew): kept.
        cache.store("future", &image(4, 3, 0.4))?;
        fs::File::options()
            .write(true)
            .open(cache.file("future"))?
            .set_modified(now + Duration::from_secs(3600))?;
        // Legacy pre-versioned entry (no `version` or `build` fields): pruned.
        let legacy = dir.path().join("0000000000000001.decoded");
        write_raw_header_entry(
            &legacy,
            &serde_json::json!({
                "key": "ab-12-34-Rawmakase-141674713-1797756345",
                "width": 4,
                "height": 3,
                "fast": false,
                "scale_factor": 1.0,
                "scale_clipped": 0,
                "recovered": 0,
            }),
            4 * 3 * 12,
        )?;
        // Older decode version entry: pruned.
        let old_version = dir.path().join("0000000000000002.decoded");
        write_raw_header_entry(
            &old_version,
            &serde_json::json!({
                "key": "ab-12-34-rawmakase-raw 6-v1-Rawmakase-release",
                "version": "rawmakase-raw 6-v1",
                "build": RELEASE_BUILD,
                "width": 4,
                "height": 3,
                "fast": false,
                "scale_factor": 1.0,
                "scale_clipped": 0,
                "recovered": 0,
            }),
            4 * 3 * 12,
        )?;
        // Legacy v1 magic (`RMKDEC\0\x01`) entry from earlier releases: pruned.
        let legacy_v1 = dir.path().join("0000000000000004.decoded");
        fs::write(&legacy_v1, b"RMKDEC\0\x01\x02\0\0\0{}")?;
        // Corrupt / truncated entry: pruned.
        let corrupt = dir.path().join("0000000000000003.decoded");
        fs::write(&corrupt, b"not a valid entry")?;
        // Orphaned temp file (> 1h old): pruned; fresh temp file: kept.
        let old_tmp = dir.path().join(".tmpOldCrash");
        fs::write(&old_tmp, b"partial")?;
        set_age(&old_tmp, now, ORPHAN_TEMP_AGE + Duration::from_secs(60))?;
        let fresh_tmp = dir.path().join(".tmpActive");
        fs::write(&fresh_tmp, b"writing")?;
        // Unrelated user file: kept.
        let notes = dir.path().join("notes.txt");
        fs::write(&notes, b"keep me")?;

        let stats = cache.collect_garbage_at(now, Cancel::NEVER);
        assert_eq!(stats.removed, 6);
        assert!(stats.freed_bytes > 0);
        assert!(cache.contains("fresh"));
        assert!(!cache.contains("expired"));
        assert!(cache.contains("future"));
        assert!(!legacy.exists());
        assert!(!legacy_v1.exists());
        assert!(!old_version.exists());
        assert!(!corrupt.exists());
        assert!(!old_tmp.exists());
        assert!(fresh_tmp.exists());
        assert!(notes.exists());
        Ok(())
    }

    #[test]
    fn gc_keeps_release_and_dev_caches_isolated_and_evicts_dev_before_release() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let now = SystemTime::now();
        let release = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, RELEASE_BUILD);
        let dev1 = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "dev-100-1");
        let dev2 = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "dev-200-2");

        release.store("rel", &image(4, 3, 0.2))?;
        dev1.store("d1", &image(4, 3, 0.3))?;
        dev2.store("d2", &image(4, 3, 0.4))?;

        // Running dev2 prunes older dev1, keeps dev2, and leaves release untouched.
        let stats = dev2.collect_garbage_at(now, Cancel::NEVER);
        assert_eq!(stats.removed, 1);
        assert!(release.contains("rel"));
        assert!(!dev1.contains("d1"));
        assert!(dev2.contains("d2"));

        // Running release keeps fresh dev2, but prunes an aged (>7d) dev entry.
        dev1.store("d1_old", &image(4, 3, 0.5))?;
        set_age(
            &dev1.file("d1_old"),
            now,
            DEV_ENTRY_MAX_AGE + Duration::from_secs(60),
        )?;
        let stats = release.collect_garbage_at(now, Cancel::NEVER);
        assert_eq!(stats.removed, 1);
        assert!(release.contains("rel"));
        assert!(dev2.contains("d2"));
        assert!(!dev1.contains("d1_old"));

        // When release is over its size cap, dev entries are evicted before release
        // entries even if the dev entry has a newer mtime.
        set_age(&release.file("rel"), now, Duration::from_secs(120))?;
        let rel_size = fs::metadata(release.file("rel"))?.len();
        release.set_limit(rel_size);
        let stats = release.collect_garbage_at(now, Cancel::NEVER);
        assert_eq!(stats.removed, 1);
        assert!(release.contains("rel"));
        assert!(!dev2.contains("d2"));
        Ok(())
    }

    #[test]
    fn gc_honors_cancellation_and_never_creates_missing_dir() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let missing = DecodeCache::new(dir.path().join("default"), u64::MAX, RELEASE_BUILD);
        let unplugged = dir.path().join("Volumes/Unplugged");
        missing.set_folder(Some(&unplugged));
        assert_eq!(missing.collect_garbage(Cancel::NEVER), GcStats::default());
        assert!(!dir.path().join("Volumes").exists());

        let populated = DecodeCache::new(dir.path().join("pop"), u64::MAX, RELEASE_BUILD);
        fs::create_dir_all(populated.dir())?;
        let corrupt = populated.dir().join("bad.decoded");
        fs::write(&corrupt, b"corrupt")?;
        let cancelled = std::sync::atomic::AtomicBool::new(true);
        assert_eq!(
            populated.collect_garbage(Cancel::new(&cancelled)),
            GcStats::default()
        );
        assert!(corrupt.exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn gc_skips_symlinks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().join("decoded"), u64::MAX, RELEASE_BUILD);
        fs::create_dir_all(cache.dir())?;
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, b"do not touch")?;
        let link = cache.dir().join("evil.decoded");
        std::os::unix::fs::symlink(&outside, &link)?;
        assert_eq!(cache.collect_garbage(Cancel::NEVER), GcStats::default());
        assert!(link.symlink_metadata().is_ok());
        assert!(outside.exists());
        Ok(())
    }
}
