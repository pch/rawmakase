//! Disk cache of AI Denoise results, apart from decoded images
//! (docs/rendering-quality.md#ai-denoise): its own subfolder of the default directory
//! and of a chosen folder, its own
//! file extension and its own size cap, so decodes never evict results that took a
//! minute, and relocating or purging one kind leaves the other alone. The size cap,
//! eviction, purge and relocation are the decode cache's code.
//!
//! An entry holds the model's output with its gain applied, in unbalanced camera RGB
//! (sensor white at 1), at half precision, with the packed layout and the clipped-sample
//! flags assembly needs. The model's raw output cannot be stored in half precision: its
//! scale is arbitrary (medians reach 10⁵, beyond half precision's 65,504). Every value is
//! checked finite when stored and when loaded. Saved edits never need the cache.
use crate::ai::denoise::Layout;
use crate::decode_cache::{
    Dir, EntryScope, GcStats, Inspect, Namespace, classify_build, collect_dir, entry_in, purge,
    read_at, read_framed_header, trim,
};
use anyhow::{Result, ensure};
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

const MAGIC: &[u8; 8] = b"RMKAID\0\x01";
/// The payload's format; part of every entry's header.
const FORMAT: u32 = 1;
/// Default size cap: results take a minute each to compute.
pub const DEFAULT_LIMIT: u64 = 10 << 30;
/// AI Denoise results.
const AI: Namespace = Namespace {
    default: "ai-denoise",
    chosen: "RAWmakase AI Denoise",
    extension: "aidenoise",
};

/// One photo's AI Denoise result.
#[derive(Clone, Debug, PartialEq)]
pub struct AiEntry {
    pub layout: Layout,
    /// The gain applied, kept for reference.
    pub gain: f32,
    /// Red, green and blue planes of `2 × packed_width` by `2 × packed_height`, the gain
    /// applied (`crate::ai::denoise::ModelOutput::rgb`).
    pub rgb: Vec<f32>,
    /// `crate::ai::denoise::PackedBayer::clipped`.
    pub clipped: Vec<bool>,
}

#[derive(Serialize, Deserialize, PartialEq)]
struct Header {
    format: u32,
    key: String,
    #[serde(default)]
    build: String,
    width: usize,
    height: usize,
    pad: [usize; 2],
    gain: f32,
}

/// A result with values a half-precision float cannot hold: it is not a result, and
/// the job that made it fails rather than renders or caches it.
#[derive(Debug)]
pub struct BeyondHalfPrecision;
impl std::fmt::Display for BeyondHalfPrecision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The AI Denoise result has values beyond half precision")
    }
}
impl std::error::Error for BeyondHalfPrecision {}

#[derive(Clone, Debug)]
pub struct AiCache(Arc<Shared>);
/// What a cache and its clones share.
#[derive(Debug)]
struct Shared {
    dir: RwLock<Dir>,
    /// The folder the entries are kept in when no folder was chosen.
    default: PathBuf,
    /// The build whose entries the cache reads and writes.
    build: String,
    limit: AtomicU64,
    /// False for [`AiCache::none`], which keeps nothing.
    kept: bool,
}
impl AiCache {
    /// AI Denoise's results in their subfolder of the cache folder `cache`, up
    /// to `limit` bytes, made by `build`.
    pub fn under(cache: &Path, limit: u64, build: &str) -> Self {
        Self::new(cache.join(AI.default), limit, build)
    }
    /// Results in `dir`, up to `limit` bytes, keyed by `build`, as
    /// [`crate::decode_cache::DecodeCache::new`].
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
    /// No cache, as [`crate::decode_cache::DecodeCache::none`]: a result a
    /// cache would refuse to store is still refused.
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
    /// The build whose results this cache reads and writes.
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
    /// Keeps entries in this cache's subfolder of `folder` (the decode cache's chosen
    /// folder), or in the default directory for `None`.
    pub fn set_folder(&self, folder: Option<&Path>) {
        if !self.0.kept {
            return;
        }
        *self.0.dir.write().unwrap_or_else(|e| e.into_inner()) =
            Dir::of_in(AI, folder, &self.0.default);
    }
    /// Checks that `folder` (or the default directory for `None`) can be created
    /// and written to without changing this cache's current directory or purging
    /// existing entries.
    pub fn check_relocate(&self, folder: Option<&Path>) -> std::io::Result<()> {
        if !self.0.kept {
            return Ok(());
        }
        let next = Dir::of_in(AI, folder, &self.0.default);
        next.create()?;
        tempfile::tempfile_in(&next.path)?;
        Ok(())
    }
    /// [`set_folder`](Self::set_folder), then removes the previous directory's entries,
    /// as [`crate::decode_cache::DecodeCache::relocate`] does.
    pub fn relocate(&self, folder: Option<&Path>) -> std::io::Result<usize> {
        if !self.0.kept {
            return Ok(0);
        }
        let next = Dir::of_in(AI, folder, &self.0.default);
        next.create()?;
        tempfile::tempfile_in(&next.path)?;
        let previous = self.dir();
        *self.0.dir.write().unwrap_or_else(|e| e.into_inner()) = next;
        if previous == self.dir() {
            return Ok(0);
        }
        Ok(purge(&previous, AI.extension))
    }
    /// Removes every entry, and nothing else. Returns how many.
    pub fn purge(&self) -> usize {
        if !self.0.kept {
            return 0;
        }
        purge(&self.dir(), AI.extension)
    }
    pub fn limit(&self) -> u64 {
        self.0.limit.load(Ordering::Relaxed)
    }
    pub fn set_limit(&self, limit: u64) {
        self.0.limit.store(limit, Ordering::Relaxed);
    }
    fn file(&self, key: &str) -> PathBuf {
        entry_in(&self.dir(), key, AI.extension)
    }
    pub fn contains(&self, key: &str) -> bool {
        self.0.kept && self.file(key).is_file()
    }
    /// The entry for `key`; `None` on a miss or an unusable entry (truncated, another
    /// key, a value that is not finite).
    pub fn load(&self, key: &str) -> Option<AiEntry> {
        if !self.0.kept {
            return None;
        }
        let path = self.file(key);
        let entry = read(&path, key).ok()?;
        let _ = fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(SystemTime::now()));
        Some(entry)
    }
    /// Stores `entry` under `key` at half precision, then trims to the cap. A value that
    /// is not finite at half precision fails the store (and the job that made it).
    pub fn store(&self, key: &str, entry: &AiEntry) -> Result<()> {
        let layout = entry.layout;
        let pixels = layout.output_pixels();
        ensure!(
            entry.rgb.len() == 3 * pixels
                && entry.clipped.len() == layout.packed_width * layout.packed_height,
            "AI Denoise result of the wrong size"
        );
        let half: Vec<u16> = entry
            .rgb
            .par_iter()
            .map(|v| f16::from_f32(*v).to_bits())
            .collect();
        if !half.par_iter().all(|b| f16::from_bits(*b).is_finite()) {
            return Err(BeyondHalfPrecision.into());
        }
        // Refused as a kept one would be, then not kept.
        if !self.0.kept {
            return Ok(());
        }
        let header = serde_json::to_vec(&Header {
            format: FORMAT,
            key: key.into(),
            build: self.0.build.clone(),
            width: layout.width,
            height: layout.height,
            pad: layout.pad,
            gain: entry.gain,
        })?;
        let dir = self.location();
        dir.create()?;
        let mut file = tempfile::NamedTempFile::new_in(&dir.path)?;
        {
            let mut out = std::io::BufWriter::new(file.as_file_mut());
            out.write_all(MAGIC)?;
            out.write_all(&(header.len() as u32).to_le_bytes())?;
            out.write_all(&header)?;
            for b in &half {
                out.write_all(&b.to_le_bytes())?;
            }
            let flags: Vec<u8> = entry.clipped.iter().map(|c| u8::from(*c)).collect();
            out.write_all(&flags)?;
            out.flush()?;
        }
        let path = entry_in(&dir.path, key, AI.extension);
        file.persist(&path)?;
        if self.location() != dir {
            let _ = fs::remove_file(&path);
            return Ok(());
        }
        trim(&dir.path, AI.extension, self.limit())
    }
    /// Removes stale, corrupt, and over-cap entries (and orphaned temporary
    /// files) from the current AI Denoise cache directory. When `key_is_current`
    /// is supplied, current-scope entries for which `key_is_current(key, build)`
    /// returns `false` (older models, assembly versions or converted Neural
    /// Engine tags) are also removed. Intended to run once at startup in the
    /// background.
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
            AI.extension,
            || self.limit(),
            None,
            now,
            cancel,
            |path, _| inspect_ai_entry(path, key_is_current, current_build),
        )
    }
}

fn inspect_ai_entry(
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
    // Preserve foreign-scope entries before applying this build's FORMAT or
    // payload-size checks so a development build testing a newer FORMAT never
    // deletes the installed release cache (and vice versa).
    if matches!(scope, EntryScope::ForeignRelease | EntryScope::ForeignDev) {
        return Inspect::Keep(scope);
    }
    if scope == EntryScope::Prune {
        return Inspect::Prune;
    }
    if header.format != FORMAT
        || header
            .width
            .checked_mul(header.height)
            .is_none_or(|n| n == 0 || n > 400_000_000)
        || !header.pad.iter().all(|p| *p <= 1)
        || !header.gain.is_finite()
        || header.gain <= 0.
    {
        return Inspect::Prune;
    }
    let layout = Layout::new(header.width, header.height, header.pad);
    let pixels = layout.output_pixels() as u64;
    let packed = (layout.packed_width as u64).saturating_mul(layout.packed_height as u64);
    let expected_size = 12u64
        .checked_add(len)
        .and_then(|s| s.checked_add(pixels.checked_mul(6)?))
        .and_then(|s| s.checked_add(packed));
    if expected_size != Some(file_size) {
        return Inspect::Prune;
    }
    if key_is_current.is_some_and(|check| !check(&header.key, &header.build)) {
        return Inspect::Prune;
    }
    Inspect::Keep(EntryScope::Current)
}

fn read(path: &Path, key: &str) -> Result<AiEntry> {
    let file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    let mut reader = std::io::BufReader::new(file);
    let mut magic = [0; 8];
    reader.read_exact(&mut magic)?;
    ensure!(&magic == MAGIC, "Not an AI Denoise cache entry");
    let mut len = [0; 4];
    reader.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    ensure!(len < 1 << 16, "Invalid AI Denoise cache header");
    let mut header = vec![0; len];
    reader.read_exact(&mut header)?;
    let header: Header = serde_json::from_slice(&header)?;
    ensure!(
        header.format == FORMAT && header.key == key,
        "AI Denoise cache entry of another format or key"
    );
    ensure!(
        header
            .width
            .checked_mul(header.height)
            .is_some_and(|n| n > 0 && n <= 400_000_000)
            && header.pad.iter().all(|p| *p <= 1)
            && header.gain.is_finite()
            && header.gain > 0.,
        "Invalid AI Denoise cache entry"
    );
    let layout = Layout::new(header.width, header.height, header.pad);
    let pixels = layout.output_pixels() as u64;
    let packed = (layout.packed_width * layout.packed_height) as u64;
    let start = 12 + len as u64;
    ensure!(
        size == start + 3 * pixels * 2 + packed,
        "AI Denoise cache entry has the wrong size"
    );
    let file = reader.into_inner();
    let mut bytes = vec![0u8; (3 * pixels * 2) as usize];
    read_at(&file, start, &mut bytes)?;
    let rgb: Vec<f32> = bytes
        .par_chunks_exact(2)
        .map(|b| f16::from_bits(u16::from_le_bytes([b[0], b[1]])).to_f32())
        .collect();
    ensure!(
        rgb.par_iter().all(|v| v.is_finite()),
        "AI Denoise cache entry has a value that is not finite"
    );
    let mut flags = vec![0u8; packed as usize];
    read_at(&file, start + 3 * pixels * 2, &mut flags)?;
    ensure!(
        flags.iter().all(|f| *f <= 1),
        "Invalid AI Denoise cache flags"
    );
    Ok(AiEntry {
        layout,
        gain: header.gain,
        rgb,
        clipped: flags.into_iter().map(|f| f == 1).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_cache::DecodeCache;

    fn entry(width: usize, height: usize, pad: [usize; 2], scale: f32) -> AiEntry {
        let layout = Layout::new(width, height, pad);
        let n = 3 * layout.output_pixels();
        AiEntry {
            layout,
            gain: 9.9e-7,
            // The measured ranges: gain-applied values up to about 1.2 (white at 1, with
            // some overshoot), and tiny shadows.
            rgb: (0..n)
                .map(|i| scale * ((i * 7919) % 10007) as f32 / 10007. * 1.2 + 1e-5)
                .collect(),
            clipped: (0..layout.packed_width * layout.packed_height)
                .map(|i| i % 11 == 0)
                .collect(),
        }
    }

    #[test]
    fn entries_round_trip_within_half_precision() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = AiCache::new(dir.path().join("ai"), DEFAULT_LIMIT, "test");
        let stored = entry(33, 21, [1, 0], 1.);
        cache.store("k", &stored)?;
        let loaded = cache.load("k").expect("entry");
        assert_eq!(loaded.layout, stored.layout);
        assert_eq!(loaded.clipped, stored.clipped);
        assert_eq!(loaded.gain, stored.gain);
        for (a, b) in loaded.rgb.iter().zip(&stored.rgb) {
            // Half precision: 11 significant bits, relative error at most 2⁻¹¹.
            assert!((a - b).abs() <= b.abs() * 4.9e-4 + 6e-8, "{a} {b}");
        }
        assert!(cache.load("other").is_none());
        Ok(())
    }

    /// No cache keeps nothing, but refuses what a cache refuses: the service
    /// fails a job on a result beyond half precision either way.
    #[test]
    fn no_cache_refuses_a_result_a_cache_would() {
        let raw = entry(8, 8, [0, 0], 1.3e5);
        let error = AiCache::none().store("raw", &raw).unwrap_err();
        assert!(error.is::<BeyondHalfPrecision>());
        let fine = entry(8, 8, [0, 0], 1.);
        AiCache::none().store("fine", &fine).unwrap();
        assert!(!AiCache::none().contains("fine"));
    }

    #[test]
    fn values_beyond_half_precision_fail_the_store_and_damaged_entries_are_misses() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = AiCache::new(dir.path().join("ai"), DEFAULT_LIMIT, "test");
        // The model's raw scale (medians of 10⁵) cannot be stored: the gain goes first.
        let raw = entry(8, 8, [0, 0], 1.3e5);
        let error = cache.store("raw", &raw).unwrap_err();
        // Typed, for the service that fails the job on it, and worded as before.
        assert!(error.is::<BeyondHalfPrecision>());
        assert_eq!(
            error.to_string(),
            "The AI Denoise result has values beyond half precision"
        );
        let mut nan = entry(8, 8, [0, 0], 1.);
        nan.rgb[3] = f32::NAN;
        assert!(cache.store("nan", &nan).is_err());
        assert!(!cache.contains("raw") && !cache.contains("nan"));
        // Truncated.
        cache.store("k", &entry(8, 8, [0, 0], 1.))?;
        let path = cache.file("k");
        let bytes = fs::read(&path)?;
        fs::write(&path, &bytes[..bytes.len() - 1])?;
        assert!(cache.load("k").is_none());
        // A value made infinite on disk.
        let mut bytes = bytes;
        let header = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        let at = 12 + header + 10;
        bytes[at..at + 2].copy_from_slice(&f16::INFINITY.to_bits().to_le_bytes());
        fs::write(&path, &bytes)?;
        assert!(cache.load("k").is_none());
        Ok(())
    }

    #[test]
    fn relocation_keeps_namespaces_apart_and_decodes_never_evict_results() -> Result<()> {
        let root = tempfile::tempdir()?;
        let chosen = root.path().join("drive");
        fs::create_dir(&chosen)?;
        let decoded = DecodeCache::new(root.path().join("decoded"), 1, "test");
        let ai = AiCache::new(root.path().join("ai"), DEFAULT_LIMIT, "test");
        decoded.relocate(Some(&chosen))?;
        ai.relocate(Some(&chosen))?;
        assert_ne!(decoded.dir(), ai.dir());
        assert!(ai.dir().starts_with(&chosen) && decoded.dir().starts_with(&chosen));
        ai.store("k", &entry(8, 8, [0, 0], 1.))?;
        // A decode store trims its own directory to a one-byte cap: the result stays.
        let image = crate::camera_data::CameraImage {
            recovered: Default::default(),
            width: 2,
            height: 2,
            pixels: vec![[0.5; 3]; 4].into(),
            metadata: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        };
        let recovered = image.clone();
        let _ = image.recovered.set(Arc::new(recovered));
        decoded.store("d", &image)?;
        assert!(ai.contains("k"));
        // Purging decodes leaves results; purging results leaves decodes' folder alone.
        decoded.purge();
        assert!(ai.contains("k"));
        assert_eq!(ai.purge(), 1);
        // Relocating results back removes them from the chosen folder only.
        ai.store("k", &entry(8, 8, [0, 0], 1.))?;
        assert_eq!(ai.relocate(None)?, 1);
        Ok(())
    }

    #[test]
    fn results_are_trimmed_to_their_own_cap() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let one = {
            let probe = AiCache::new(dir.path().join("probe"), DEFAULT_LIMIT, "test");
            probe.store("p", &entry(8, 8, [0, 0], 1.))?;
            fs::metadata(probe.file("p"))?.len()
        };
        let cache = AiCache::new(dir.path().join("ai"), 2 * one, "test");
        for key in ["a", "b", "c"] {
            cache.store(key, &entry(8, 8, [0, 0], 1.))?;
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!cache.contains("a") && cache.contains("b") && cache.contains("c"));
        Ok(())
    }

    #[test]
    fn gc_prunes_stale_model_legacy_and_corrupt_entries_without_ttl_expiry() -> Result<()> {
        use crate::decode_cache::{ORPHAN_TEMP_AGE, RELEASE_BUILD};
        use std::time::Duration;

        let dir = tempfile::tempdir()?;
        let now = SystemTime::now();
        let cache = AiCache::new(dir.path().join("ai"), DEFAULT_LIMIT, RELEASE_BUILD);
        let dev = AiCache::new(dir.path().join("ai"), DEFAULT_LIMIT, "dev-1-1");
        let sample = entry(8, 8, [0, 0], 1.);

        let good_key = "id-shaNEW-a2-Cpu-release";
        let old_model_key = "id-shaOLD-a1-Cpu-release";
        cache.store(good_key, &sample)?;
        cache.store(old_model_key, &sample)?;
        // Aged 60 days: AI Denoise has no short TTL so valid entries survive.
        fs::File::options()
            .write(true)
            .open(cache.file(good_key))?
            .set_modified(now - Duration::from_secs(60 * 86_400))?;
        // Legacy entry without `build` field: pruned.
        let legacy = cache.dir().join("0000000000000001.aidenoise");
        let legacy_header = serde_json::to_vec(&serde_json::json!({
            "format": FORMAT,
            "key": "id-shaNEW-a2-Cpu-111-222",
            "width": 8,
            "height": 8,
            "pad": [0, 0],
            "gain": 1.0,
        }))?;
        let mut legacy_bytes = Vec::new();
        legacy_bytes.extend_from_slice(MAGIC);
        legacy_bytes.extend_from_slice(&(legacy_header.len() as u32).to_le_bytes());
        legacy_bytes.extend_from_slice(&legacy_header);
        legacy_bytes.resize(
            legacy_bytes.len() + 3 * sample.layout.output_pixels() * 2 + sample.clipped.len(),
            0,
        );
        fs::write(&legacy, legacy_bytes)?;
        // Corrupt file + stale temp file.
        let corrupt = cache.dir().join("0000000000000002.aidenoise");
        fs::write(&corrupt, b"broken")?;
        let old_tmp = cache.dir().join(".tmpCrash");
        fs::write(&old_tmp, b"partial")?;
        fs::File::options()
            .write(true)
            .open(&old_tmp)?
            .set_modified(now - ORPHAN_TEMP_AGE - Duration::from_secs(60))?;
        // Release entry with a different FORMAT (e.g. dev build testing a new
        // payload format): preserved by dev GC, pruned by release GC.
        let other_format = cache.dir().join("0000000000000003.aidenoise");
        let other_format_header = serde_json::to_vec(&serde_json::json!({
            "format": FORMAT + 1,
            "key": good_key,
            "build": RELEASE_BUILD,
            "width": 8,
            "height": 8,
            "pad": [0, 0],
            "gain": 1.0,
        }))?;
        let mut other_format_bytes = Vec::new();
        other_format_bytes.extend_from_slice(MAGIC);
        other_format_bytes.extend_from_slice(&(other_format_header.len() as u32).to_le_bytes());
        other_format_bytes.extend_from_slice(&other_format_header);
        fs::write(&other_format, other_format_bytes)?;
        // Dev GC leaves release entries (even older models or other FORMATs)
        // untouched, while pruning legacy, corrupt and orphaned temp files.
        let is_current: fn(&str, &str) -> bool =
            |key, build| key.ends_with(&format!("-shaNEW-a2-Cpu-{build}"));
        dev.store("id-shaNEW-a2-Cpu-dev-1-1", &sample)?;
        assert_eq!(
            dev.collect_garbage_at(Some(is_current), now, Cancel::NEVER)
                .removed,
            3
        );
        assert!(cache.contains(good_key));
        assert!(cache.contains(old_model_key));
        assert!(other_format.exists());
        assert!(dev.contains("id-shaNEW-a2-Cpu-dev-1-1"));
        assert!(!legacy.exists());
        assert!(!corrupt.exists());
        assert!(!old_tmp.exists());

        // Release GC prunes the outdated release model and mismatched FORMAT
        // entries, keeps the aged valid release entry (no short TTL) and keeps
        // the fresh dev entry.
        assert_eq!(
            cache
                .collect_garbage_at(Some(is_current), now, Cancel::NEVER)
                .removed,
            2
        );
        assert!(cache.contains(good_key));
        assert!(!cache.contains(old_model_key));
        assert!(!other_format.exists());
        assert!(dev.contains("id-shaNEW-a2-Cpu-dev-1-1"));
        Ok(())
    }
}
