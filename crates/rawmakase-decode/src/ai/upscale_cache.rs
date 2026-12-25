//! Disk cache of 2× AI Upscale results, separate from decoded images and AI Denoise.
//!
//! Uses its own namespace (`ai-upscale` / `"RAWmakase AI Upscale"` / `.aiupscale`,
//! 10 GiB default cap) over `decode_cache::Namespace`.
//!
//! Entries store the 2× interleaved RGB pixels at half precision (`f16`) in streaming
//! 256-row pure-Rust `flate2` (level-1 fast deflate) bands so neither store nor load
//! ever allocates a second full-frame `f16` buffer (~580 MB saved on 96 MP).
//!
//! Lookup filenames are keyed on pre-decode facts (`Identity`, decode version, model
//! SHA-256, adapter version, provider, build), allowing Library previews to check for
//! cached results without decoding pixels; the framed header records `(source_width,
//! source_height, is_rendered)` and rejects any mismatch on load.

use crate::ai::cache::BeyondHalfPrecision;
use crate::ai::upscale::check_limits;
use crate::camera_data::CameraImage;
use crate::decode_cache::{
    Dir, EntryScope, GcStats, Inspect, Namespace, classify_build, collect_dir, entry_in, purge,
    read_framed_header, trim,
};
use anyhow::{Result, ensure};
use flate2::{Compression, read::DeflateDecoder, write::DeflateEncoder};
use half::f16;
use rawmakase_cancel::Cancel;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

const MAGIC: &[u8; 8] = b"RMKAIU\0\x01";
/// The payload's format; bump whenever the `.aiupscale` framing or encoding changes.
pub const FORMAT: u32 = 1;
/// Default size cap (10 GiB).
pub const DEFAULT_LIMIT: u64 = 10 << 30;
/// Rows per compressed band in the 2× output image.
pub const BAND_ROWS: usize = 256;
/// Maximum bands processed concurrently per streaming batch to cap temporary memory.
const BANDS_PER_BATCH: usize = 4;

const UPSCALE: Namespace = Namespace {
    default: "ai-upscale",
    chosen: "RAWmakase AI Upscale",
    extension: "aiupscale",
};

#[derive(Serialize, Deserialize, PartialEq)]
struct Header {
    format: u32,
    key: String,
    #[serde(default)]
    build: String,
    source_width: u32,
    source_height: u32,
    is_rendered: bool,
    band_rows: usize,
    band_count: usize,
}

#[derive(Clone, Debug)]
pub struct UpscaleCache(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    dir: RwLock<Dir>,
    default: PathBuf,
    build: String,
    limit: AtomicU64,
    kept: bool,
}

impl UpscaleCache {
    /// AI Upscale results in their subfolder of `cache`, up to `limit` bytes, keyed by `build`.
    pub fn under(cache: &Path, limit: u64, build: &str) -> Self {
        Self::new(cache.join(UPSCALE.default), limit, build)
    }

    /// Results in `dir`, up to `limit` bytes, keyed by `build`.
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

    /// No disk cache: stores still validate finiteness / [`BeyondHalfPrecision`], then discard.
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

    pub fn build(&self) -> &str {
        &self.0.build
    }

    fn location(&self) -> Dir {
        self.0.dir.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn dir(&self) -> PathBuf {
        self.location().path
    }

    pub fn set_folder(&self, folder: Option<&Path>) {
        if !self.0.kept {
            return;
        }
        *self.0.dir.write().unwrap_or_else(|e| e.into_inner()) =
            Dir::of_in(UPSCALE, folder, &self.0.default);
    }

    /// Checks that `folder` (or the default directory for `None`) can be created
    /// and written to without changing this cache's current directory or purging
    /// existing entries.
    pub fn check_relocate(&self, folder: Option<&Path>) -> std::io::Result<()> {
        if !self.0.kept {
            return Ok(());
        }
        let next = Dir::of_in(UPSCALE, folder, &self.0.default);
        next.create()?;
        tempfile::tempfile_in(&next.path)?;
        Ok(())
    }

    pub fn relocate(&self, folder: Option<&Path>) -> std::io::Result<usize> {
        if !self.0.kept {
            return Ok(0);
        }
        let next = Dir::of_in(UPSCALE, folder, &self.0.default);
        next.create()?;
        tempfile::tempfile_in(&next.path)?;
        let previous = self.dir();
        *self.0.dir.write().unwrap_or_else(|e| e.into_inner()) = next;
        if previous == self.dir() {
            return Ok(0);
        }
        Ok(purge(&previous, UPSCALE.extension))
    }

    pub fn purge(&self) -> usize {
        if !self.0.kept {
            return 0;
        }
        purge(&self.dir(), UPSCALE.extension)
    }

    pub fn limit(&self) -> u64 {
        self.0.limit.load(Ordering::Relaxed)
    }

    pub fn set_limit(&self, limit: u64) {
        self.0.limit.store(limit, Ordering::Relaxed);
    }

    fn file(&self, key: &str) -> PathBuf {
        entry_in(&self.dir(), key, UPSCALE.extension)
    }

    /// Pre-decode existence check for `key` (used by Library preview tagging).
    pub fn contains(&self, key: &str) -> bool {
        self.0.kept && self.file(key).is_file()
    }

    /// Loads the cached 2× pixel buffer for `key`, verifying that the entry's header
    /// matches `plain`'s `(width, height, is_rendered)`. Returns `None` on miss,
    /// mismatch, corruption, or non-finite values.
    pub fn load_for(&self, key: &str, plain: &CameraImage) -> Option<Vec<[f32; 3]>> {
        self.load_verified(key, plain.width, plain.height, plain.metadata.is_rendered())
    }

    /// Loads the cached 2× pixel buffer for `key`, verifying `(source_width,
    /// source_height, is_rendered)` against the framed header.
    pub fn load_verified(
        &self,
        key: &str,
        source_width: u32,
        source_height: u32,
        is_rendered: bool,
    ) -> Option<Vec<[f32; 3]>> {
        if !self.0.kept {
            return None;
        }
        let path = self.file(key);
        let pixels = read(&path, key, source_width, source_height, is_rendered).ok()?;
        let _ = fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(SystemTime::now()));
        Some(pixels)
    }

    /// Stores 2× interleaved RGB `pixels` for a photo whose 1× source has
    /// `(source_width, source_height, is_rendered)` in streaming 256-row deflate
    /// `f16` bands, then trims to the cap. Fails with [`BeyondHalfPrecision`] if any
    /// sample overflows or is non-finite in `f16`.
    pub fn store(
        &self,
        key: &str,
        source_width: u32,
        source_height: u32,
        is_rendered: bool,
        pixels: &[[f32; 3]],
    ) -> Result<()> {
        check_limits(source_width, source_height)?;
        let out_w = (source_width as usize) * 2;
        let out_h = (source_height as usize) * 2;
        ensure!(
            pixels.len() == out_w * out_h,
            "AI Upscale result has {} pixels, expected {}",
            pixels.len(),
            out_w * out_h
        );
        // Validate finiteness in half precision before touching disk (also enforced
        // when `!self.0.kept`).
        let all_finite = pixels.par_iter().all(|p| {
            f16::from_f32(p[0]).is_finite()
                && f16::from_f32(p[1]).is_finite()
                && f16::from_f32(p[2]).is_finite()
        });
        if !all_finite {
            return Err(BeyondHalfPrecision.into());
        }
        if !self.0.kept {
            return Ok(());
        }
        let limit = self.limit();
        if limit == 0 {
            let dir = self.location();
            if dir.path.is_dir() {
                let _ = trim(&dir.path, UPSCALE.extension, 0);
            }
            return Ok(());
        }

        let band_count = out_h.div_ceil(BAND_ROWS);
        let header = serde_json::to_vec(&Header {
            format: FORMAT,
            key: key.into(),
            build: self.0.build.clone(),
            source_width,
            source_height,
            is_rendered,
            band_rows: BAND_ROWS,
            band_count,
        })?;

        let dir = self.location();
        dir.create()?;
        let mut file = tempfile::NamedTempFile::new_in(&dir.path)?;
        {
            let mut out = std::io::BufWriter::new(file.as_file_mut());
            out.write_all(MAGIC)?;
            out.write_all(&(header.len() as u32).to_le_bytes())?;
            out.write_all(&header)?;

            let mut band_idx = 0usize;
            while band_idx < band_count {
                let batch_end = (band_idx + BANDS_PER_BATCH).min(band_count);
                let compressed_bands: Vec<Result<Vec<u8>>> = (band_idx..batch_end)
                    .into_par_iter()
                    .map(|b| {
                        let y0 = b * BAND_ROWS;
                        let y1 = (y0 + BAND_ROWS).min(out_h);
                        let slice = &pixels[y0 * out_w..y1 * out_w];
                        encode_band(slice)
                    })
                    .collect();
                for band in compressed_bands {
                    let bytes = band?;
                    let len = u32::try_from(bytes.len())
                        .map_err(|_| anyhow::anyhow!("Compressed band exceeds u32 length"))?;
                    out.write_all(&len.to_le_bytes())?;
                    out.write_all(&bytes)?;
                }
                band_idx = batch_end;
            }
            out.flush()?;
        }
        let path = entry_in(&dir.path, key, UPSCALE.extension);
        file.persist(&path)?;
        if self.location() != dir {
            let _ = fs::remove_file(&path);
            return Ok(());
        }
        trim(&dir.path, UPSCALE.extension, self.limit())
    }

    /// Removes stale, corrupt, and over-cap entries (and orphaned temporary files).
    pub fn collect_garbage(
        &self,
        key_is_current: Option<fn(&str, &str) -> bool>,
        cancel: Cancel<'_>,
    ) -> GcStats {
        self.collect_garbage_at(key_is_current, SystemTime::now(), cancel)
    }

    pub(crate) fn collect_garbage_at(
        &self,
        key_is_current: Option<fn(&str, &str) -> bool>,
        now: SystemTime,
        cancel: Cancel<'_>,
    ) -> GcStats {
        if !self.0.kept {
            return GcStats::default();
        }
        let dir = self.dir();
        let current_build = self.0.build.as_str();
        collect_dir(
            &dir,
            || self.dir() == dir,
            UPSCALE.extension,
            || self.limit(),
            None,
            now,
            cancel,
            |path, _| inspect_upscale_entry(path, key_is_current, current_build),
        )
    }
}

fn encode_band(pixels: &[[f32; 3]]) -> Result<Vec<u8>> {
    let mut raw = Vec::with_capacity(pixels.len() * 6);
    for p in pixels {
        for &c in p {
            raw.extend_from_slice(&f16::from_f32(c).to_bits().to_le_bytes());
        }
    }
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&raw)?;
    Ok(encoder.finish()?)
}

fn decode_band_into(compressed: &[u8], dst: &mut [[f32; 3]]) -> Result<()> {
    let expected_bytes = dst.len() * 6;
    let mut raw = Vec::with_capacity(expected_bytes);
    let mut decoder = DeflateDecoder::new(compressed);
    decoder
        .by_ref()
        .take(expected_bytes as u64 + 1)
        .read_to_end(&mut raw)?;
    ensure!(
        raw.len() == expected_bytes,
        "AI Upscale band has {} bytes, expected {expected_bytes}",
        raw.len()
    );
    let (chunks, rem) = raw.as_chunks::<6>();
    debug_assert!(rem.is_empty());
    for (p, chunk) in dst.iter_mut().zip(chunks) {
        let r = f16::from_bits(u16::from_le_bytes([chunk[0], chunk[1]])).to_f32();
        let g = f16::from_bits(u16::from_le_bytes([chunk[2], chunk[3]])).to_f32();
        let b = f16::from_bits(u16::from_le_bytes([chunk[4], chunk[5]])).to_f32();
        ensure!(
            r.is_finite() && g.is_finite() && b.is_finite(),
            "AI Upscale cache entry has a non-finite value"
        );
        *p = [r, g, b];
    }
    Ok(())
}

fn inspect_upscale_entry(
    path: &Path,
    key_is_current: Option<fn(&str, &str) -> bool>,
    current_build: &str,
) -> Inspect {
    let (header, len, file_size) = match read_framed_header::<Header>(path, MAGIC, 1 << 16) {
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
    if header.format != FORMAT
        || check_limits(header.source_width, header.source_height).is_err()
        || header.band_rows != BAND_ROWS
        || header.band_count != ((header.source_height as usize) * 2).div_ceil(BAND_ROWS)
    {
        return Inspect::Prune;
    }
    let min_size = 12u64
        .saturating_add(len)
        .saturating_add((header.band_count as u64).saturating_mul(4));
    if file_size < min_size {
        return Inspect::Prune;
    }
    if key_is_current.is_some_and(|check| !check(&header.key, &header.build)) {
        return Inspect::Prune;
    }
    Inspect::Keep(EntryScope::Current)
}

fn read(
    path: &Path,
    key: &str,
    source_width: u32,
    source_height: u32,
    is_rendered: bool,
) -> Result<Vec<[f32; 3]>> {
    check_limits(source_width, source_height)?;
    let file = fs::File::open(path)?;
    let mut reader = std::io::BufReader::new(file);
    let mut magic = [0u8; 8];
    reader.read_exact(&mut magic)?;
    ensure!(&magic == MAGIC, "Not an AI Upscale cache entry");
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    ensure!(len < 1 << 16, "Invalid AI Upscale cache header");
    let mut header_bytes = vec![0u8; len];
    reader.read_exact(&mut header_bytes)?;
    let header: Header = serde_json::from_slice(&header_bytes)?;
    ensure!(
        header.format == FORMAT && header.key == key,
        "AI Upscale cache entry of another format or key"
    );
    ensure!(
        header.source_width == source_width
            && header.source_height == source_height
            && header.is_rendered == is_rendered,
        "AI Upscale cache entry does not match photo dimensions or source kind"
    );
    let out_w = (source_width as usize) * 2;
    let out_h = (source_height as usize) * 2;
    ensure!(
        header.band_rows == BAND_ROWS && header.band_count == out_h.div_ceil(BAND_ROWS),
        "Invalid AI Upscale band layout"
    );

    let mut pixels = vec![[0f32; 3]; out_w * out_h];
    let max_compressed_band = header
        .band_rows
        .checked_mul(out_w)
        .and_then(|n| n.checked_mul(6))
        .and_then(|n| n.checked_add(65_536))
        .ok_or_else(|| anyhow::anyhow!("AI Upscale band size overflows usize"))?;

    let mut band_idx = 0usize;
    while band_idx < header.band_count {
        let batch_end = (band_idx + BANDS_PER_BATCH).min(header.band_count);
        let mut compressed_batch = Vec::with_capacity(batch_end - band_idx);
        for _ in band_idx..batch_end {
            let mut blen = [0u8; 4];
            reader.read_exact(&mut blen)?;
            let blen = u32::from_le_bytes(blen) as usize;
            ensure!(
                blen > 0 && blen <= max_compressed_band,
                "Invalid AI Upscale compressed band size"
            );
            let mut buf = vec![0u8; blen];
            reader.read_exact(&mut buf)?;
            compressed_batch.push(buf);
        }

        let start_row = band_idx * header.band_rows;
        let end_row = (batch_end * header.band_rows).min(out_h);
        let batch_slice = &mut pixels[start_row * out_w..end_row * out_w];
        let rows_per_band = header.band_rows;

        batch_slice
            .par_chunks_mut(rows_per_band * out_w)
            .zip(compressed_batch.par_iter())
            .try_for_each(|(dst, compressed)| decode_band_into(compressed, dst))?;

        band_idx = batch_end;
    }

    // Reject trailing garbage.
    let mut trailing = [0u8; 1];
    ensure!(
        reader.read(&mut trailing)? == 0,
        "Unexpected trailing data in AI Upscale cache entry"
    );
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pixels(src_w: u32, src_h: u32) -> Vec<[f32; 3]> {
        let n = (src_w as usize * 2) * (src_h as usize * 2);
        (0..n)
            .map(|i| {
                [
                    ((i * 13) % 1009) as f32 / 1009.0 * 3.0 - 0.01,
                    ((i * 29) % 1013) as f32 / 1013.0 * 2.0,
                    ((i * 47) % 1019) as f32 / 1019.0 * 1.5,
                ]
            })
            .collect()
    }

    #[test]
    fn banded_f16_cache_round_trips_and_verifies_header_dimensions_and_kind() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = UpscaleCache::new(dir.path().join("upscale"), DEFAULT_LIMIT, "test");
        // 300 input rows -> 600 output rows -> 3 bands (256 + 256 + 88).
        let stored = sample_pixels(40, 300);
        cache.store("k1", 40, 300, false, &stored)?;
        assert!(cache.contains("k1"));

        let loaded = cache
            .load_verified("k1", 40, 300, false)
            .expect("matching entry loads");
        assert_eq!(loaded.len(), stored.len());
        for (a, b) in loaded.iter().zip(&stored) {
            for c in 0..3 {
                assert!(
                    (a[c] - b[c]).abs() <= b[c].abs() * 5e-4 + 1e-5,
                    "{} vs {}",
                    a[c],
                    b[c]
                );
            }
        }
        // Header mismatch (dimensions or rendered vs RAW) is rejected as a miss.
        assert!(cache.load_verified("k1", 41, 300, false).is_none());
        assert!(cache.load_verified("k1", 40, 299, false).is_none());
        assert!(cache.load_verified("k1", 40, 300, true).is_none());
        assert!(cache.load_verified("other", 40, 300, false).is_none());
        Ok(())
    }

    #[test]
    fn non_finite_or_beyond_half_precision_is_refused_even_without_cache() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = UpscaleCache::new(dir.path().join("upscale"), DEFAULT_LIMIT, "test");
        let mut overflow = sample_pixels(4, 4);
        overflow[3][1] = 100_000.0;
        assert!(
            cache
                .store("ovf", 4, 4, false, &overflow)
                .unwrap_err()
                .is::<BeyondHalfPrecision>()
        );
        assert!(
            UpscaleCache::none()
                .store("ovf", 4, 4, false, &overflow)
                .unwrap_err()
                .is::<BeyondHalfPrecision>()
        );
        let mut nan = sample_pixels(4, 4);
        nan[1][0] = f32::NAN;
        assert!(cache.store("nan", 4, 4, false, &nan).is_err());
        assert!(!cache.contains("ovf") && !cache.contains("nan"));
        Ok(())
    }

    #[test]
    fn truncation_trailing_bytes_and_gc_behave_cleanly() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = UpscaleCache::new(dir.path().join("upscale"), DEFAULT_LIMIT, "release");
        let stored = sample_pixels(16, 16);
        cache.store("good-release", 16, 16, false, &stored)?;
        cache.store("stale-release", 16, 16, false, &stored)?;
        // Truncate a copy and verify it misses.
        let path = cache.file("stale-release");
        let bytes = fs::read(&path)?;
        fs::write(&path, &bytes[..bytes.len() - 1])?;
        assert!(
            cache
                .load_verified("stale-release", 16, 16, false)
                .is_none()
        );
        // Restore with trailing garbage and verify it misses.
        let mut with_tail = bytes;
        with_tail.push(0xAA);
        fs::write(&path, &with_tail)?;
        assert!(
            cache
                .load_verified("stale-release", 16, 16, false)
                .is_none()
        );
        // GC prunes stale key while keeping current key.
        let is_current: fn(&str, &str) -> bool = |k, b| k == format!("good-{b}");
        let stats = cache.collect_garbage(Some(is_current), Cancel::NEVER);
        assert_eq!(stats.removed, 1);
        assert!(cache.contains("good-release"));
        assert!(!cache.contains("stale-release"));
        Ok(())
    }

    #[test]
    fn zero_limit_skips_disk_writes_but_validates_half_precision() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("upscale-zero");
        let cache = UpscaleCache::new(path.clone(), 0, "release");
        let stored = sample_pixels(8, 8);
        cache.store("zero-key", 8, 8, false, &stored)?;
        assert!(!path.exists(), "limit == 0 must not create or write files");
        assert!(!cache.contains("zero-key"));
        let mut overflow = sample_pixels(4, 4);
        overflow[0][0] = 1e6;
        assert!(
            cache
                .store("ovf", 4, 4, false, &overflow)
                .unwrap_err()
                .is::<BeyondHalfPrecision>()
        );
        Ok(())
    }

    #[test]
    fn corrupt_huge_band_rows_misses_without_overflow_panic() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = UpscaleCache::new(dir.path().join("upscale"), DEFAULT_LIMIT, "release");
        fs::create_dir_all(cache.dir())?;
        let header = serde_json::to_vec(&Header {
            format: FORMAT,
            key: "corrupt".into(),
            build: "release".into(),
            source_width: 1,
            source_height: 1,
            is_rendered: false,
            band_rows: usize::MAX / 2,
            band_count: 1,
        })?;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&header);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.push(0);
        let path = cache.file("corrupt");
        fs::write(&path, &bytes)?;

        assert!(cache.load_verified("corrupt", 1, 1, false).is_none());
        assert_eq!(
            inspect_upscale_entry(&path, None, "release"),
            Inspect::Prune
        );
        Ok(())
    }
}
