//! Read-only access to the headless subset of `session.json` Preferences:
//! raw defaults and the decoded-image cache folder and size limit.
//!
//! Kept apart from the desktop app's panel and layout session schema so
//! `rawmakase-cli` honors the same Preferences as `rawmakase` without pulling
//! in desktop UI state.
use crate::environment::data_dir;
use rawmakase_decode::libraries::{CacheLimits, Libraries};
use rawmakase_interop::raw_defaults::{DevelopDefaults, RawDefaults, lenient_settings};
use rawmakase_model::storage::read_json_or_default;
use serde::Deserialize;
use std::path::PathBuf;

/// Valid decoded-image cache sizes in GiB.
pub const DECODED_CACHE_SIZE_RANGE: std::ops::RangeInclusive<u32> = 1..=1_048_576;

/// Reads a JSON field, or its default when the value does not read.
fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    Ok(T::deserialize(serde_json::Value::deserialize(d)?).unwrap_or_default())
}

/// The subset of `session.json` fields that headless CLI commands read.
#[derive(Default, Deserialize)]
struct HeadlessPreferences {
    #[serde(default, deserialize_with = "lenient_settings")]
    raw_defaults: RawDefaults,
    #[serde(default, deserialize_with = "lenient")]
    decoded_cache_size_gib: Option<u32>,
    #[serde(default, deserialize_with = "lenient")]
    decoded_cache_folder: Option<PathBuf>,
}

/// The decoded-image cache size in GiB, clamped to [`DECODED_CACHE_SIZE_RANGE`]
/// or the default when unset or out of range.
pub fn decoded_cache_size_gib(saved: Option<u32>) -> u32 {
    saved
        .filter(|size| DECODED_CACHE_SIZE_RANGE.contains(size))
        .unwrap_or((rawmakase_decode::decode_cache::DEFAULT_LIMIT >> 30) as u32)
}

/// Where Preferences keep decoded photos and AI Denoise's results, and their
/// limits, read from `path` (normally `<data_dir>/session.json`), so the
/// command line never trims the desktop's cache below what the user chose.
pub fn user_caches_in(path: &std::path::Path) -> (Option<PathBuf>, CacheLimits) {
    let prefs: HeadlessPreferences = read_json_or_default(path);
    let limits = CacheLimits {
        decoded: u64::from(decoded_cache_size_gib(prefs.decoded_cache_size_gib)) << 30,
        ..Default::default()
    };
    (prefs.decoded_cache_folder, limits)
}

/// Where Preferences keep decoded photos and AI Denoise's results, and their
/// limits, so the command line never trims the desktop's cache below what the
/// user chose.
pub fn user_caches() -> (Option<PathBuf>, CacheLimits) {
    user_caches_in(&data_dir().join("session.json"))
}

/// The raw defaults chosen in Preferences, read from `path` (normally
/// `<data_dir>/session.json`).
pub fn user_raw_default_choices_in(path: &std::path::Path) -> RawDefaults {
    read_json_or_default::<HeadlessPreferences>(path).raw_defaults
}

/// The raw defaults chosen in Preferences, as choices for the library.
pub fn user_raw_default_choices() -> RawDefaults {
    user_raw_default_choices_in(&data_dir().join("session.json"))
}

/// The raw defaults chosen in Preferences, resolving Lensfun lenses in
/// `libraries`.
pub fn user_raw_defaults(libraries: &Libraries) -> DevelopDefaults {
    DevelopDefaults::load(user_raw_default_choices()).with_lensfun(libraries.lensfun.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoded_cache_size_defaults_when_unset_or_out_of_range() {
        assert_eq!(decoded_cache_size_gib(None), 4);
        assert_eq!(decoded_cache_size_gib(Some(0)), 4);
        assert_eq!(decoded_cache_size_gib(Some(1_048_577)), 4);
        assert_eq!(decoded_cache_size_gib(Some(16)), 16);
    }

    #[test]
    fn headless_preferences_ignore_unknown_and_malformed_fields() {
        let defaults = RawDefaults {
            master: rawmakase_interop::raw_defaults::DefaultChoice::Rawmakase,
            ..Default::default()
        };
        let json = serde_json::json!({
            "decoded_cache_size_gib": 32,
            "decoded_cache_folder": "/srv/cache",
            "raw_defaults": defaults,
            "auto_advance": true,
            "panels": {"develop": {"left": "hidden"}},
        });
        let prefs: HeadlessPreferences = serde_json::from_value(json).unwrap();
        assert_eq!(prefs.decoded_cache_size_gib, Some(32));
        assert_eq!(
            prefs.decoded_cache_folder.as_deref(),
            Some(std::path::Path::new("/srv/cache"))
        );
        assert_eq!(
            prefs.raw_defaults.master,
            rawmakase_interop::raw_defaults::DefaultChoice::Rawmakase
        );

        let malformed: HeadlessPreferences = serde_json::from_str(
            r#"{"decoded_cache_size_gib": "big", "decoded_cache_folder": 7, "raw_defaults": 42}"#,
        )
        .unwrap();
        assert_eq!(malformed.decoded_cache_size_gib, None);
        assert_eq!(malformed.decoded_cache_folder, None);
        assert_eq!(malformed.raw_defaults, RawDefaults::default());
    }
}
