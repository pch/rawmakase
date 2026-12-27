//! A photo's full-size image, made the one way every caller makes it: the decode
//! cache's copy when it has one, else a decode of the RAW, with highlights
//! recovered and stored for next time when the caller keeps it. Develop, the
//! prefetch of a neighbour, Reference View and export differ only in the
//! [`DecodePolicy`] they pass.
use crate::{
    camera_data::{CameraImage, Decode, Demosaic, Metadata},
    decode_cache::DecodeCache,
    raw::Raw,
};
use anyhow::Result;
use rawmakase_cancel::Cancel;
use std::path::Path;

/// What a full-size decode does beyond decoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodePolicy {
    /// A photo shown in Develop or Reference View: highlights recovered (so the
    /// first render does not wait for them) and the result stored.
    Show,
    /// A neighbour decoded ahead of time: as [`Show`](Self::Show), and nothing at
    /// all when the cache already has it.
    Prefetch,
    /// An export: the cache's copy is used, but a decode is not stored, so a
    /// batch of photos never fills the cache.
    Export,
}

/// One photo's full-size image with one demosaic, and its decode cache entry.
pub struct FullSize {
    demosaic: Demosaic,
    cache: DecodeCache,
    /// `None` when the file's identity cannot be read: nothing is cached then.
    key: Option<String>,
}

impl FullSize {
    /// The photo at `path`, with `demosaic`, cached in `cache`.
    pub fn with_cache(path: &Path, demosaic: Demosaic, cache: DecodeCache) -> Self {
        Self {
            demosaic,
            key: cache.key(path, demosaic).ok(),
            cache,
        }
    }
    /// The photo whose file is the version `file` names, read by the caller
    /// before opening it, with `demosaic`, cached in `cache`. The caller checks
    /// that what it decodes is still that version; nothing is cached without one.
    pub fn of_version(
        file: Option<&crate::storage::Identity>,
        demosaic: Demosaic,
        cache: DecodeCache,
    ) -> Self {
        Self {
            demosaic,
            key: file.map(|file| cache.key_of(file, demosaic)),
            cache,
        }
    }
    /// The cache's copy, with its recovered highlights; `metadata` is the opened
    /// photo's.
    ///
    /// A scan with an infrared plane has none: an entry holds the pixels alone, and
    /// its copy would open without the plane.
    pub fn cached(&self, metadata: &Metadata) -> Option<CameraImage> {
        if metadata.has_infrared {
            return None;
        }
        self.key
            .as_ref()
            .and_then(|key| self.cache.load(key, metadata))
    }
    /// The cache's copy, with its recovered highlights and stored file metadata
    /// refreshed against `lenses`, without opening or reading the RAW file.
    /// `None` on a miss or an unusable entry.
    pub fn load_cached(&self, lenses: &crate::photo::LensProfiles) -> Option<CameraImage> {
        self.key
            .as_ref()
            .and_then(|key| self.cache.load_cached(key, lenses))
    }
    /// Whether the cache has this photo, without reading it.
    pub fn is_cached(&self) -> bool {
        self.key
            .as_ref()
            .is_some_and(|key| self.cache.contains(key))
    }
    /// Decodes `raw` (this photo, opened). Highlights are recovered, so the first
    /// render does not wait for them and the cache holds them, unless `policy` is
    /// [`Export`](DecodePolicy::Export), whose caller recovers them when it
    /// renders. They are recovered in the decode's own buffer, which the image and
    /// its recovered image then hold between them (`develop::quality::with_recovered`),
    /// as the cache's copy does.
    pub fn decode(
        &self,
        raw: Raw,
        policy: DecodePolicy,
        cancel: Cancel<'_>,
    ) -> Result<CameraImage> {
        let image = raw.develop(Decode::Full(self.demosaic), cancel)?;
        match policy {
            DecodePolicy::Export => Ok(image),
            DecodePolicy::Show | DecodePolicy::Prefetch => {
                crate::develop::quality::with_recovered(image, cancel)
            }
        }
    }
    /// Keeps `image`, decoded by [`decode`](Self::decode), for next time. Develop
    /// stores after showing the image, so writing it never delays the photo; a
    /// cancelled decode, a scan with an infrared plane ([`cached`](Self::cached)),
    /// or a cache that cannot be written, stores nothing.
    pub fn store(&self, image: &CameraImage, cancel: Cancel<'_>) {
        if !cancel.is_cancelled()
            && !image.metadata.has_infrared
            && let Some(key) = &self.key
        {
            let _ = self.cache.store(key, image);
        }
    }
    /// The image as a render takes it, with its highlights recovered: the
    /// cache's copy, else `raw` (this photo, opened) decoded and recovered,
    /// and kept for next time when `store`. An export doesn't store, so a
    /// batch never fills the cache; Develop, its library and an editable
    /// preview's source decode through here alike.
    pub fn recovered(&self, raw: Raw, store: bool, cancel: Cancel<'_>) -> Result<CameraImage> {
        if let Some(image) = self.cached(&raw.metadata) {
            return Ok(image);
        }
        let image = self.decode(raw, DecodePolicy::Show, cancel)?;
        if store {
            self.store(&image, cancel);
        }
        Ok(image)
    }
    /// The image as `policy` gets it in one step: the cache's copy, else opened
    /// with `open`, decoded and, unless exporting, stored. `None` for a prefetch the
    /// cache already has.
    pub fn get(
        &self,
        open: impl FnOnce() -> Result<Raw>,
        policy: DecodePolicy,
        cancel: Cancel<'_>,
    ) -> Result<Option<CameraImage>> {
        if policy == DecodePolicy::Prefetch && self.is_cached() {
            return Ok(None);
        }
        let raw = open()?;
        // Nothing keeps a scan with an infrared plane, so decoding it ahead of
        // time would be thrown away.
        if policy == DecodePolicy::Prefetch && raw.metadata.has_infrared {
            return Ok(None);
        }
        if policy != DecodePolicy::Prefetch
            && let Some(image) = self.cached(&raw.metadata)
        {
            return Ok(Some(image));
        }
        let image = self.decode(raw, policy, cancel)?;
        if policy != DecodePolicy::Export {
            self.store(&image, cancel);
        }
        Ok(Some(image))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    fn chart() -> std::path::PathBuf {
        Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
            .join("../../tests/corpus/charts/synthetic-d65.dng")
    }

    #[test]
    fn showing_stores_exporting_reads_and_prefetching_skips_what_is_there() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "test");
        let full = FullSize::with_cache(&chart(), Demosaic::default(), cache);
        let open = || crate::photo::open(&chart(), &crate::photo::LensProfiles::none());
        let go = AtomicBool::new(false);
        // An export decodes but leaves the cache as it was.
        assert!(
            full.get(open, DecodePolicy::Export, Cancel::new(&go))?
                .is_some()
        );
        assert!(!full.is_cached());
        // A cancelled decode stores nothing.
        let decoded = full.decode(open()?, DecodePolicy::Show, Cancel::new(&go))?;
        full.store(&decoded, Cancel::new(&AtomicBool::new(true)));
        assert!(!full.is_cached());
        // Showing a photo keeps it, recovered, for next time.
        let shown = full
            .get(open, DecodePolicy::Show, Cancel::new(&go))?
            .unwrap();
        assert!(full.is_cached());
        let again = full.cached(&open()?.metadata).unwrap();
        assert_eq!(again.pixels, shown.pixels);
        // Self-contained cache load reads neither the RAW file nor its header.
        let reads_before = crate::raw::whole_file_reads();
        let self_loaded = full
            .load_cached(&crate::photo::LensProfiles::none())
            .expect("cached entry loads without opening RAW");
        assert_eq!(crate::raw::whole_file_reads(), reads_before);
        assert_eq!(self_loaded.pixels, shown.pixels);
        assert_eq!(self_loaded.metadata.make, shown.metadata.make);
        assert_eq!(self_loaded.metadata.model, shown.metadata.model);
        assert_eq!(self_loaded.metadata.wb, shown.metadata.wb);
        assert_eq!(self_loaded.metadata.cam_xyz, shown.metadata.cam_xyz);
        // Then a prefetch has nothing to do, and an export uses the cache's copy.
        assert!(
            full.get(open, DecodePolicy::Prefetch, Cancel::new(&go))?
                .is_none()
        );
        let exported = full
            .get(open, DecodePolicy::Export, Cancel::new(&go))?
            .unwrap();
        assert_eq!(exported.pixels, shown.pixels);
        Ok(())
    }

    /// A photo shown, and the cache's copy of it, hold one buffer for the decode and
    /// its recovered image, each the pixels a decode recovered into a second buffer
    /// has; a decode for export is left for its caller to recover.
    #[test]
    fn a_shown_photo_and_its_recovered_image_hold_one_buffer() -> Result<()> {
        use crate::develop::quality::{recover_highlights, recovered};
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "test");
        let full = FullSize::with_cache(&chart(), Demosaic::default(), cache);
        let open = || crate::photo::open(&chart(), &crate::photo::LensProfiles::none());
        let decoded = open()?.develop(Decode::Full(Demosaic::default()), Cancel::NEVER)?;
        let apart = recover_highlights(&decoded, Cancel::NEVER)?;
        assert_ne!(apart.pixels, decoded.pixels, "the chart has highlights");
        let bits = |image: &CameraImage| -> Vec<[u32; 3]> {
            let pixels = image.pixels.range(0..image.pixels.len());
            pixels.iter().map(|p| p.map(f32::to_bits)).collect()
        };
        let shown = full.get(open, DecodePolicy::Show, Cancel::NEVER)?.unwrap();
        let cached = full.cached(&open()?.metadata).unwrap();
        for image in [&shown, &cached] {
            let made = image.recovered.get().expect("recovered when decoded");
            assert!(image.pixels.shares_buffer(&made.pixels));
            assert_eq!(bits(image), bits(&decoded));
            assert_eq!(bits(made), bits(&apart));
            assert!(std::sync::Arc::ptr_eq(
                &recovered(image, Cancel::NEVER)?,
                made
            ));
        }
        let export = full.decode(open()?, DecodePolicy::Export, Cancel::NEVER)?;
        assert!(export.recovered.get().is_none());
        assert_eq!(bits(&export), bits(&decoded));
        Ok(())
    }

    /// A render's full-size image is recovered whether it is kept or not, and
    /// is the same image either way; only one that is kept is stored.
    #[test]
    fn a_recovered_image_is_stored_only_when_kept() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let cache = DecodeCache::new(dir.path().to_path_buf(), u64::MAX, "test");
        let full = FullSize::with_cache(&chart(), Demosaic::default(), cache);
        let open = || crate::photo::open(&chart(), &crate::photo::LensProfiles::none());
        let exported = full.recovered(open()?, false, Cancel::NEVER)?;
        assert!(exported.recovered.get().is_some());
        assert!(!full.is_cached());
        let shown = full.recovered(open()?, true, Cancel::NEVER)?;
        assert!(full.is_cached());
        assert_eq!(shown.pixels, exported.pixels);
        let cached = full.recovered(open()?, false, Cancel::NEVER)?;
        assert_eq!(cached.pixels, shown.pixels);
        Ok(())
    }
}
