//! What photos are opened, decoded and resolved with, made once from an
//! app's data folders and cache folder: the imported lens profiles, the
//! installed camera profiles and XMP presets, Lensfun's database, Camera
//! Look's fits and the decode and AI Denoise caches.
//!
//! The desktop app makes one at startup and passes it to its jobs; the
//! library's `Context` makes one from the values it is given and keeps it
//! privately. It is here, not in either of them, because this is the lowest
//! crate that can name every handle in it: the caches and Camera Look's fits
//! are decoding's, the presets interop's, and the lens profiles, camera
//! profiles and Lensfun's database the model's.
use crate::ai::cache::{self as ai_cache, AiCache};
use crate::ai::upscale_cache::{self, UpscaleCache};
use crate::camera_look::cache::FitCache;
use crate::decode_cache::{self, DecodeCache};
use crate::photo::LensProfiles;
use rawmakase_interop::presets::PresetLibrary;
use rawmakase_model::camera_profiles::ProfileLibrary;
use rawmakase_model::lens::lensfun::installed;
use std::path::{Path, PathBuf};

/// The imported lens profiles' index in a cache folder
/// ([`rawmakase_model::lens::lcp::Profiles::indexed_at`]).
pub const LENS_PROFILE_INDEX: &str = "lens-profiles-index.json";

/// How much the caches in a cache folder may hold, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheLimits {
    /// Decoded photos.
    pub decoded: u64,
    /// AI Denoise's results.
    pub ai_denoise: u64,
}

impl Default for CacheLimits {
    /// The desktop's defaults: 4 GiB of decoded photos and 10 GiB of AI
    /// Denoise's results.
    fn default() -> Self {
        Self {
            decoded: decode_cache::DEFAULT_LIMIT,
            ai_denoise: ai_cache::DEFAULT_LIMIT,
        }
    }
}

/// The handles made from the data folders and the cache folder. Each is
/// shareable between threads, and a clone shares what its original read;
/// the default has none of them, and keeps nothing.
#[derive(Clone, Debug)]
pub struct Libraries {
    /// The imported lens profiles, which every photo is opened with.
    pub lenses: LensProfiles,
    /// The installed camera profiles, which a photo's profiles are listed
    /// from and its edit resolved among.
    pub profiles: ProfileLibrary,
    /// The installed XMP presets, and their layout file in the first folder.
    pub presets: PresetLibrary,
    /// Lensfun's database in the first data folder, as it is when asked: an
    /// install made while the handle lives is seen.
    pub lensfun: installed::Handle,
    /// Camera Look's fits, which a photo without color data is fitted
    /// through.
    pub fits: FitCache,
    /// Decoded photos. Its folder and limit can be changed while it is in
    /// use, as the desktop's Preferences do.
    pub decoded: DecodeCache,
    /// AI Denoise's results, beside the decoded photos.
    pub ai_denoise: AiCache,
    /// AI Upscale's 2× results, beside decoded photos and AI Denoise.
    pub ai_upscale: UpscaleCache,
    /// The cache folder the caches were made in, if any.
    pub cache_dir: Option<PathBuf>,
}

impl Libraries {
    /// The libraries in `data_dirs`, in order: each folder's
    /// `camera-profiles`, `lens-profiles` and `xmp-presets` are searched, and
    /// Lensfun's database and the presets' layout are kept in the first.
    /// With `cache`, the caches are kept in that folder, within its limits,
    /// keyed by its build id; without one, nothing is kept.
    pub fn new(data_dirs: &[PathBuf], cache: Option<(&Path, CacheLimits, &str)>) -> Self {
        let (fits, decoded, ai_denoise, ai_upscale, cache_dir) = match cache {
            None => (
                FitCache::none(),
                DecodeCache::none(),
                AiCache::none(),
                UpscaleCache::none(),
                None,
            ),
            Some((dir, limits, build)) => (
                FitCache::under(dir, build),
                DecodeCache::under(dir, limits.decoded, build),
                AiCache::under(dir, limits.ai_denoise, build),
                UpscaleCache::under(dir, upscale_cache::DEFAULT_LIMIT, build),
                Some(dir.to_path_buf()),
            ),
        };
        let lenses = LensProfiles::in_data_dirs(data_dirs);
        // The lens profiles' identities are kept in the cache folder, so a run
        // parses only the profiles added or changed since the last.
        let lenses = match cache {
            Some((dir, _, build)) => lenses.indexed_at(dir.join(LENS_PROFILE_INDEX), build),
            None => lenses,
        };
        Self {
            lenses,
            profiles: ProfileLibrary::in_data_dirs(data_dirs),
            presets: PresetLibrary::in_data_dirs(data_dirs),
            lensfun: data_dirs
                .first()
                .map_or_else(installed::Handle::none, |data| {
                    installed::Handle::installed_in(installed::dir_in(data))
                }),
            fits,
            decoded,
            ai_denoise,
            ai_upscale,
            cache_dir,
        }
    }

    /// Runs one startup garbage collection pass across the decoded image, AI
    /// Denoise, AI Upscale and Camera Look caches, stopping promptly when `cancel` is set.
    pub fn collect_cache_garbage(
        &self,
        ai_key_is_current: Option<fn(&str, &str) -> bool>,
        cancel: rawmakase_cancel::Cancel<'_>,
    ) -> decode_cache::GcStats {
        self.collect_cache_garbage_with(ai_key_is_current, None, cancel)
    }

    /// Like [`Self::collect_cache_garbage`], also pruning AI Upscale entries whose keys
    /// are no longer current.
    pub fn collect_cache_garbage_with(
        &self,
        ai_key_is_current: Option<fn(&str, &str) -> bool>,
        upscale_key_is_current: Option<fn(&str, &str) -> bool>,
        cancel: rawmakase_cancel::Cancel<'_>,
    ) -> decode_cache::GcStats {
        let mut stats = self.decoded.collect_garbage(cancel);
        if !cancel.is_cancelled() {
            stats += self.ai_denoise.collect_garbage(ai_key_is_current, cancel);
        }
        if !cancel.is_cancelled() {
            stats += self
                .ai_upscale
                .collect_garbage(upscale_key_is_current, cancel);
        }
        if !cancel.is_cancelled() {
            stats += self.fits.collect_garbage(cancel);
        }
        stats
    }
}

impl Default for Libraries {
    /// None of them: no data folder and no cache.
    fn default() -> Self {
        Self::new(&[], None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_libraries_are_looked_for_in_each_data_folder() {
        let dirs = [PathBuf::from("/data"), PathBuf::from("/older")];
        let libraries = Libraries::new(&dirs, None);
        assert_eq!(
            libraries.lenses.dirs(),
            [
                PathBuf::from("/data/lens-profiles"),
                PathBuf::from("/older/lens-profiles")
            ]
        );
        assert_eq!(
            libraries.profiles.dirs(),
            [
                PathBuf::from("/data/camera-profiles"),
                PathBuf::from("/older/camera-profiles")
            ]
        );
        let none = Libraries::default();
        assert!(none.lenses.dirs().is_empty() && none.profiles.dirs().is_empty());
    }

    #[test]
    fn the_caches_are_made_in_the_folder_with_its_limits() {
        let root = PathBuf::from("/cache");
        let limits = CacheLimits {
            decoded: 7,
            ai_denoise: 9,
        };
        let libraries = Libraries::new(&[], Some((&root, limits, "build-1")));
        assert_eq!(libraries.cache_dir.as_deref(), Some(root.as_path()));
        assert_eq!(libraries.decoded.dir(), root.join("decoded"));
        assert_eq!(libraries.decoded.limit(), 7);
        assert_eq!(libraries.decoded.build(), "build-1");
        assert_eq!(libraries.ai_denoise.dir(), root.join("ai-denoise"));
        assert_eq!(libraries.ai_denoise.limit(), 9);
        assert_eq!(
            libraries.lenses.index(),
            Some(root.join(LENS_PROFILE_INDEX).as_path())
        );
        assert_eq!(
            libraries.fits.dir(),
            Some(root.join("camera-look").as_path())
        );
        // A clone is the same cache: a limit changed through one is the other's.
        let clone = libraries.clone();
        clone.decoded.set_limit(11);
        assert_eq!(libraries.decoded.limit(), 11);
    }

    #[test]
    fn without_a_cache_nothing_is_kept() {
        let libraries = Libraries::default();
        assert!(libraries.cache_dir.is_none() && libraries.fits.dir().is_none());
        assert!(libraries.lenses.index().is_none());
        assert!(!libraries.decoded.contains("any"));
        assert_eq!(libraries.decoded.purge(), 0);
        assert_eq!(
            libraries
                .decoded
                .relocate(Some(Path::new("/nowhere")))
                .unwrap(),
            0
        );
        assert!(!libraries.ai_denoise.contains("any"));
        assert_eq!(
            libraries
                .ai_denoise
                .relocate(Some(Path::new("/nowhere")))
                .unwrap(),
            0
        );
    }

    #[test]
    fn libraries_cross_threads() {
        fn send_sync<T: Send + Sync + 'static>() {}
        send_sync::<Libraries>();
    }
}
