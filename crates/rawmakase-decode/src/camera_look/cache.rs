//! The fit cache: what fitting a photo's default look gave (the profile, or why
//! none), so a photo without color data is fitted once per file and fit version
//! rather than on every open, preview and export. Beside the decode cache, in
//! `camera-look/`; an entry is small (a carried profile, about 100 KB) and only
//! such photos have one.
use super::FIT_VERSION;
use crate::decode_cache::{EntryScope, GcStats, Inspect, classify_build, collect_dir};
use rawmakase_cancel::Cancel;
use rawmakase_model::{
    camera_data::Metadata,
    camera_profiles::{CameraProfile, fitted},
};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Default size cap enforced by startup garbage collection for `camera-look/`.
pub const DEFAULT_LIMIT: u64 = 256 << 20;
/// Maximum JSON size read during startup garbage collection before treating an
/// entry as corrupt.
const MAX_ENTRY_BYTES: u64 = 16 << 20;

/// What a fit's result is filed under, captured once before the fit: the file's
/// identity (size, modification time, a hash of its first 64 KB), the fit's
/// version and the build scope. A changed or replaced file, a new fit version
/// or another build scope finds nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FitKey {
    key: String,
    build: String,
}
impl FitKey {
    /// The key of the file at `path` as the build `build` fits it.
    fn of(path: &Path, build: &str) -> anyhow::Result<Self> {
        let id = crate::storage::Identity::read(path)?;
        Ok(Self {
            key: crate::decode_cache::source_key(&id, format_args!("v{FIT_VERSION}"), build),
            build: build.into(),
        })
    }
    fn file(&self, dir: &Path) -> PathBuf {
        use sha2::Digest;
        let name: String = sha2::Sha256::digest(self.key.as_bytes())
            .iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect();
        dir.join(format!("{name}.json"))
    }
}

#[derive(Serialize, Deserialize)]
struct Entry {
    key: String,
    #[serde(default)]
    version: u32,
    #[serde(default)]
    build: String,
    /// The carried profile (`fitted::carried`), or why there is none.
    profile: Option<String>,
    refusal: Option<String>,
}

/// Where fits are kept, and the build they are filed under: `camera-look` in
/// the cache folder the context gives, keyed by its build id. Without a folder
/// nothing is kept, and each photo is fitted each time it is opened.
#[derive(Clone, Debug)]
pub struct FitCache {
    dir: Option<PathBuf>,
    build: String,
}
impl FitCache {
    /// Fits in `camera-look` of the cache folder `cache`, made by `build`.
    pub fn under(cache: &Path, build: &str) -> Self {
        Self {
            dir: Some(cache.join("camera-look")),
            build: build.into(),
        }
    }
    /// No cache: nothing is kept.
    pub fn none() -> Self {
        Self {
            dir: None,
            build: String::new(),
        }
    }
    /// The folder fits are kept in, if any.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }
    /// The build scope whose fits this cache reads and writes.
    pub fn build(&self) -> &str {
        &self.build
    }
    /// The key of the file at `path` as this cache files its fit.
    pub fn key(&self, path: &Path) -> anyhow::Result<FitKey> {
        FitKey::of(path, &self.build)
    }
    /// Removes stale, corrupt, and over-cap fit entries (and orphaned
    /// temporary files) from `camera-look/`. Intended to run once at startup
    /// in the background.
    pub fn collect_garbage(&self, cancel: Cancel<'_>) -> GcStats {
        self.collect_garbage_with(DEFAULT_LIMIT, SystemTime::now(), cancel)
    }
    pub(crate) fn collect_garbage_with(
        &self,
        limit: u64,
        now: SystemTime,
        cancel: Cancel<'_>,
    ) -> GcStats {
        let Some(dir) = self.dir.as_deref() else {
            return GcStats::default();
        };
        let current_build = self.build.as_str();
        collect_dir(
            dir,
            || true,
            "json",
            || limit,
            None,
            now,
            cancel,
            |path, size| inspect_fit_entry(path, size, current_build),
        )
    }
}

/// Whether `path` has the 32-lowercase-hex-character stem written by
/// [`FitKey::file`], so unrelated `.json` files in a cache folder are never
/// inspected or removed.
fn is_fit_entry_name(path: &Path) -> bool {
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|stem| {
            stem.len() == 32
                && stem
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

fn inspect_fit_entry(path: &Path, size: u64, current_build: &str) -> Inspect {
    if !is_fit_entry_name(path) {
        return Inspect::Skip;
    }
    if size > MAX_ENTRY_BYTES {
        return Inspect::Prune;
    }
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(_) => return Inspect::Skip,
    };
    let mut bytes = Vec::with_capacity(size.min(65_536) as usize);
    if file
        .by_ref()
        .take(MAX_ENTRY_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return Inspect::Skip;
    }
    if bytes.len() as u64 > MAX_ENTRY_BYTES {
        return Inspect::Prune;
    }
    let Ok(entry) = serde_json::from_slice::<Entry>(&bytes) else {
        return Inspect::Prune;
    };
    if entry.profile.is_none() && entry.refusal.is_none() {
        return Inspect::Prune;
    }
    match classify_build(current_build, &entry.build) {
        EntryScope::Prune => Inspect::Prune,
        EntryScope::Current if entry.version != FIT_VERSION => Inspect::Prune,
        scope => Inspect::Keep(scope),
    }
}
impl Default for FitCache {
    /// [`FitCache::none`].
    fn default() -> Self {
        Self::none()
    }
}

/// The result stored under `key` in `dir`, checked as a carried profile is: none
/// when there is no entry or it no longer reads.
pub(super) fn load(
    dir: &Path,
    key: &FitKey,
    m: &Metadata,
) -> Option<Result<CameraProfile, String>> {
    let path = key.file(dir);
    let bytes = std::fs::read(&path).ok()?;
    let entry: Entry = serde_json::from_slice(&bytes).ok()?;
    if entry.key != key.key {
        return None;
    }
    let result = match (entry.profile, entry.refusal) {
        (Some(text), _) => fitted::from_carried(&text, m).ok().map(Ok),
        (None, Some(why)) => Some(Err(why)),
        (None, None) => None,
    }?;
    // Mark as recently used for LRU trimming during startup GC.
    let _ = std::fs::File::options()
        .write(true)
        .open(&path)
        .and_then(|f| f.set_modified(SystemTime::now()));
    Some(result)
}

/// Stores `result` under `key` in `dir`, whole or not at all (written aside,
/// then renamed).
pub(super) fn store(
    dir: &Path,
    key: &FitKey,
    result: &Result<CameraProfile, String>,
) -> anyhow::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let entry = Entry {
        key: key.key.clone(),
        version: FIT_VERSION,
        build: key.build.clone(),
        profile: result.as_ref().ok().map(fitted::carried),
        refusal: result.as_ref().err().cloned(),
    };
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(&serde_json::to_vec(&entry)?)?;
    file.persist(key.file(dir))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fit is filed under the file's identity, the fit's version and the build, in
    /// the form the fits already on disk have.
    #[test]
    fn a_fit_key_keeps_its_form() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("a.raw");
        std::fs::write(&photo, b"one").unwrap();
        let id = crate::storage::Identity::read(&photo).unwrap();
        assert_eq!(
            FitKey::of(&photo, "1234-5678").unwrap().key,
            format!(
                "{}-{}-{}-v{FIT_VERSION}-{}",
                id.prefix_hash, id.size, id.modified_ns, "1234-5678"
            )
        );
    }

    #[test]
    fn a_stored_fit_is_found_only_under_its_key() {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("a.raw");
        std::fs::write(&photo, b"one").unwrap();
        let m = Metadata {
            make: "Test".into(),
            model: "Camera".into(),
            cam_xyz: [[0.8, -0.2, -0.1], [-0.3, 1.1, 0.2], [-0.05, 0.15, 0.6]],
            ..Default::default()
        };
        let p = fitted::with_look(
            &fitted::standard_base(&m).unwrap(),
            &fitted::FittedLook::identity(),
        )
        .unwrap();
        let cache = dir.path().join("cache");
        let key = FitKey::of(&photo, "test").unwrap();
        assert!(load(&cache, &key, &m).is_none());
        store(&cache, &key, &Ok(p.clone())).unwrap();
        assert_eq!(load(&cache, &key, &m), Some(Ok(p)));
        // A refusal is kept too, so it isn't fitted again.
        let other = dir.path().join("b.raw");
        std::fs::write(&other, b"two").unwrap();
        let refused = FitKey::of(&other, "test").unwrap();
        store(&cache, &refused, &Err("No embedded preview".into())).unwrap();
        assert_eq!(
            load(&cache, &refused, &m),
            Some(Err("No embedded preview".into()))
        );
        // The file replaced: another key, nothing found.
        std::fs::write(&photo, b"changed contents").unwrap();
        assert!(load(&cache, &FitKey::of(&photo, "test").unwrap(), &m).is_none());
        // A cache that can't be written to leaves the result unstored.
        let blocked = dir.path().join("file");
        std::fs::write(&blocked, b"").unwrap();
        assert!(store(&blocked, &key, &Err("x".into())).is_err());
    }

    #[test]
    fn gc_prunes_old_version_legacy_corrupt_and_trims_to_cap() {
        use crate::decode_cache::RELEASE_BUILD;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let fits = FitCache::under(dir.path(), RELEASE_BUILD);
        let cache = fits.dir().unwrap();
        let photo_a = dir.path().join("a.raw");
        let photo_b = dir.path().join("b.raw");
        std::fs::write(&photo_a, b"photo a").unwrap();
        std::fs::write(&photo_b, b"photo b").unwrap();
        let key_a = fits.key(&photo_a).unwrap();
        let key_b = fits.key(&photo_b).unwrap();
        store(cache, &key_a, &Err("No preview A".into())).unwrap();
        store(cache, &key_b, &Err("No preview B".into())).unwrap();
        let now = SystemTime::now();
        std::fs::File::options()
            .write(true)
            .open(key_a.file(cache))
            .unwrap()
            .set_modified(now - Duration::from_secs(60))
            .unwrap();

        // Legacy entry without version/build, older FIT_VERSION entry, corrupt
        // JSON with a fit-entry hash name, and an unrelated `.json` file.
        let legacy = cache.join("00000000000000000000000000000001.json");
        std::fs::write(
            &legacy,
            r#"{"key":"ab-1-2-v9-111-222","profile":null,"refusal":"old"}"#,
        )
        .unwrap();
        let old_ver = cache.join("00000000000000000000000000000002.json");
        std::fs::write(
            &old_ver,
            format!(
                r#"{{"key":"ab-1-2-v1-release","version":{},"build":"release","profile":null,"refusal":"old"}}"#,
                FIT_VERSION - 1
            ),
        )
        .unwrap();
        let corrupt = cache.join("00000000000000000000000000000003.json");
        std::fs::write(&corrupt, b"{not json").unwrap();
        let unrelated = cache.join("notes.json");
        std::fs::write(&unrelated, b"{not a cache entry").unwrap();

        let size_b = std::fs::metadata(key_b.file(cache)).unwrap().len();
        let stats = fits.collect_garbage_with(size_b, now, Cancel::NEVER);
        // Removed: legacy, old_ver, corrupt, and older key_a to fit within size_b cap.
        assert_eq!(stats.removed, 4);
        assert!(!legacy.exists());
        assert!(!old_ver.exists());
        assert!(!corrupt.exists());
        assert!(unrelated.exists());
        assert!(!key_a.file(cache).exists());
        assert!(key_b.file(cache).exists());
    }
}
