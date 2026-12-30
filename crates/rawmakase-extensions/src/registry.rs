//! The unofficial (community) extensions registry: a static JSON directory
//! listing third-party extensions hosted on GitHub so users can browse and
//! install them without pasting repository links.
//!
//! Listing in this directory is for discovery only, never endorsement or code
//! review: every extension installed from it is still fetched from its own
//! GitHub repository through [`crate::github::inspect_expected`], verified to
//! publish the exact extension id the entry claims, and presented with its
//! declared `[access]` and the **Not reviewed** warning before installing.
//! Official extensions (`rawmakase.*` and [`crate::github::OFFICIAL`]) are
//! excluded from the unofficial directory so official and unofficial sources
//! stay strictly separated.
use crate::github::{self, Fetch, Fetched, Offer};
use crate::protocol::manifest::{API, is_extension_id};
use crate::state::{Source, State};
use crate::store::{self, Store};
use crate::{ANY_TARGET, Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The published community registry index.
pub const DEFAULT_URL: &str = "https://pch.github.io/rawmakase-extensions/registry.json";
/// Where authors open a pull request to list an unofficial extension.
pub const SUBMIT_URL: &str = "https://github.com/pch/rawmakase-extensions";
/// Optional environment override for the registry URL (HTTPS only).
pub const ENV_URL: &str = "RAWMAKASE_EXTENSION_REGISTRY";
/// The newest registry schema version this build reads.
pub const SCHEMA: u32 = 1;
/// The largest registry index accepted.
const MAX_INDEX: u64 = 4 << 20;

/// The contribution kinds a registry entry may list, in display order, paired
/// with their filter labels.
pub const CONTRIBUTION_KINDS: &[(&str, &str)] = &[
    ("command", "Commands"),
    ("control-adapter", "Control adapters"),
    ("export-destination", "Export destinations"),
    ("filter", "Filters"),
    ("mask-generator", "Mask generators"),
    ("panel", "Panels"),
    ("retouch-generator", "Retouch generators"),
    ("source", "Photo sources"),
];

/// A human-readable label for a contribution kind, or the raw kind if a newer
/// registry introduces one this build doesn't know yet.
pub fn contribution_label(kind: &str) -> &str {
    match kind {
        "command" => "Command",
        "control-adapter" => "Control adapter",
        "export-destination" => "Export destination",
        "filter" => "Filter",
        "mask-generator" => "Mask generator",
        "panel" => "Panel",
        "retouch-generator" => "Retouch generator",
        "source" => "Photo source",
        other => other,
    }
}

/// The parsed community extensions registry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registry {
    /// Format version ([`SCHEMA`]).
    pub schema: u32,
    /// When the index was generated (ISO-8601 UTC), if reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_at: Option<String>,
    /// Unofficial extensions listed in the registry.
    #[serde(default)]
    pub extensions: Vec<Entry>,
}

/// One unofficial extension listed in the community registry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Permanent reverse-DNS identifier.
    pub id: String,
    /// Display name.
    pub name: String,
    /// One-line description of what it does.
    pub summary: String,
    /// Author name or GitHub handle.
    #[serde(default)]
    pub author: String,
    /// Canonical `https://github.com/<owner>/<repo>` URL.
    pub repository: String,
    /// SPDX license identifier, when published in the manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Contribution kinds declared by the extension.
    #[serde(default)]
    pub contributions: Vec<String>,
    /// Known releases, newest first, for pre-install compatibility checks.
    #[serde(default)]
    pub releases: Vec<Release>,
}

/// Metadata for one release of a listed extension.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// Semver version of the extension release.
    pub version: String,
    /// `rawmakase` semver requirement from its manifest (e.g. `>=0.9`).
    pub rawmakase: String,
    /// Extension protocol API level, when recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<u32>,
    /// Package targets attached to this release (e.g. `linux-x86_64`, `any`).
    #[serde(default)]
    pub targets: Vec<String>,
}

/// Whether a listed extension has a release that can run on this RAWmakase and
/// platform, judged from the index's release metadata before contacting GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Compatibility {
    /// A release supports this RAWmakase version and target (or `any`).
    Compatible { version: String },
    /// Releases exist for this platform, but none supports this RAWmakase
    /// version or API level.
    Incompatible { reason: String },
    /// Releases exist, but none ships a package for this computer's target.
    UnsupportedTarget { target: String },
    /// The index carries no release metadata; installing will inspect GitHub
    /// releases directly.
    Unknown,
}

impl Compatibility {
    /// Whether clicking Install is expected to find a compatible package.
    pub fn installable(&self) -> bool {
        matches!(self, Self::Compatible { .. } | Self::Unknown)
    }

    /// Plain-language reason when the extension cannot be installed here.
    pub fn reason(&self) -> Option<String> {
        match self {
            Self::Compatible { .. } | Self::Unknown => None,
            Self::Incompatible { reason } => Some(reason.clone()),
            Self::UnsupportedTarget { target } => Some(format!("No package for {target}")),
        }
    }
}

impl Entry {
    /// Checks whether any listed release supports `app` on `target`.
    pub fn compatibility(&self, app: &semver::Version, target: &str) -> Compatibility {
        if self.releases.is_empty() {
            return Compatibility::Unknown;
        }
        let mut target_mismatch_reason: Option<String> = None;
        for release in &self.releases {
            let target_ok = release.targets.is_empty()
                || release
                    .targets
                    .iter()
                    .any(|t| t == target || t == ANY_TARGET);
            if !target_ok {
                continue;
            }
            let api_ok = release.api.is_none_or(|api| (1..=API).contains(&api));
            let parsed_req = semver::VersionReq::parse(&release.rawmakase);
            let version_ok = parsed_req.as_ref().is_ok_and(|req| req.matches(app));
            if api_ok && version_ok {
                return Compatibility::Compatible {
                    version: release.version.clone(),
                };
            }
            if target_mismatch_reason.is_none() {
                target_mismatch_reason = Some(if parsed_req.is_err() {
                    "Incompatible RAWmakase version requirement".to_string()
                } else if !version_ok {
                    format!("Requires RAWmakase {}", release.rawmakase)
                } else if release.api == Some(0) {
                    "Invalid extension API level".to_string()
                } else {
                    "Requires a newer RAWmakase".to_string()
                });
            }
        }
        match target_mismatch_reason {
            Some(reason) => Compatibility::Incompatible { reason },
            None => Compatibility::UnsupportedTarget {
                target: target.to_string(),
            },
        }
    }

    /// Whether `self` matches every whitespace-separated term in `query`
    /// (case-insensitive) across id, name, summary, author and contributions.
    pub fn matches_query(&self, query: &str) -> bool {
        let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if terms.is_empty() {
            return true;
        }
        let haystack = format!(
            "{} {} {} {} {}",
            self.id,
            self.name,
            self.summary,
            self.author,
            self.contributions.join(" ")
        )
        .to_lowercase();
        terms.iter().all(|term| haystack.contains(term))
    }

    /// Whether `self` declares the contribution kind `kind`.
    pub fn has_contribution(&self, kind: &str) -> bool {
        self.contributions.iter().any(|c| c == kind)
    }
}

/// Collapses whitespace and strips control characters (including ANSI escapes
/// and line breaks) so untrusted directory metadata cannot forge terminal
/// sections or corrupt single-line labels, capping the result to `max_chars`.
fn sanitize_line(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_space = true;
    let mut count = 0usize;
    for ch in text.chars() {
        let normalized = if matches!(ch, '\n' | '\r' | '\t') || ch.is_whitespace() {
            ' '
        } else if ch.is_control() {
            continue;
        } else {
            ch
        };
        if normalized == ' ' {
            if !prev_space {
                out.push(' ');
                prev_space = true;
                count += 1;
            }
        } else {
            out.push(normalized);
            prev_space = false;
            count += 1;
        }
        if count >= max_chars {
            break;
        }
    }
    out.trim().to_string()
}

impl Registry {
    /// Parses a registry JSON payload, sanitizes display strings against
    /// control characters and newlines, and drops any entry that violates
    /// identity or source invariants (invalid id, reserved `rawmakase.*` id,
    /// official extension id, non-GitHub URL, empty name or duplicate id).
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut registry: Self = serde_json::from_slice(bytes)
            .map_err(|e| Error::new(format!("The community registry can't be read: {e}")))?;
        if registry.schema == 0 {
            return Err(Error::new("The community registry has an invalid schema"));
        }
        if registry.schema > SCHEMA {
            return Err(Error::new(format!(
                "The community registry (schema {}) needs a newer RAWmakase",
                registry.schema
            )));
        }
        let mut seen = HashSet::new();
        let mut valid = Vec::with_capacity(registry.extensions.len());
        for mut entry in registry.extensions {
            entry.name = sanitize_line(&entry.name, 120);
            entry.summary = sanitize_line(&entry.summary, 300);
            entry.author = sanitize_line(&entry.author, 120);
            entry.license = entry
                .license
                .as_deref()
                .map(|l| sanitize_line(l, 64))
                .filter(|l| !l.is_empty());
            entry.contributions = entry
                .contributions
                .iter()
                .map(|c| sanitize_line(c, 64))
                .filter(|c| !c.is_empty())
                .collect();
            for release in &mut entry.releases {
                release.version = sanitize_line(&release.version, 64);
                release.rawmakase = sanitize_line(&release.rawmakase, 64);
                release.targets = release
                    .targets
                    .iter()
                    .map(|t| sanitize_line(t, 64))
                    .filter(|t| !t.is_empty())
                    .collect();
            }
            if !is_extension_id(&entry.id)
                || entry.id.starts_with(store::OFFICIAL)
                || github::official_repository(&entry.id).is_some()
                || entry.name.is_empty()
            {
                continue;
            }
            let Ok((owner, repo)) = github::repository(&entry.repository) else {
                continue;
            };
            if !seen.insert(entry.id.clone()) {
                continue;
            }
            entry.repository = format!("https://github.com/{owner}/{repo}");
            valid.push(entry);
        }
        registry.extensions = valid;
        Ok(registry)
    }

    /// Finds an entry by exact extension id.
    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.extensions.iter().find(|e| e.id == id)
    }
}

/// The registry URL to fetch: [`ENV_URL`] when set, otherwise [`DEFAULT_URL`].
pub fn url() -> Result<String> {
    match std::env::var(ENV_URL) {
        Ok(value) if !value.trim().is_empty() => {
            let trimmed = value.trim().to_string();
            validate_url(&trimmed)?;
            Ok(trimmed)
        }
        _ => Ok(DEFAULT_URL.to_string()),
    }
}

fn validate_url(url: &str) -> Result<()> {
    if !url.starts_with("https://") || url.len() <= "https://".len() {
        return Err(Error::new(format!(
            "Registry URL {url} must start with https://"
        )));
    }
    Ok(())
}

/// What [`load`] returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    /// The parsed community registry.
    pub registry: Registry,
    /// When the live fetch failed and a previously cached copy was returned,
    /// why the live fetch failed.
    pub offline_reason: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct CacheEntry {
    url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    /// Raw registry JSON text, re-parsed through [`Registry::parse`] on every
    /// read so security and schema invariants are always re-checked.
    body: String,
}

/// `<data>/extension-cache/_registry/`, which cannot collide with any reverse-DNS
/// extension id because `_` is not permitted in extension ids.
fn cache_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("extension-cache").join("_registry")
}

fn read_cache(data_dir: &Path, url: &str) -> Option<(Registry, Option<String>)> {
    let bytes = std::fs::read(cache_dir(data_dir).join("cache.json")).ok()?;
    let cached: CacheEntry = serde_json::from_slice(&bytes).ok()?;
    if cached.url != url {
        return None;
    }
    let registry = Registry::parse(cached.body.as_bytes()).ok()?;
    Some((registry, cached.etag))
}

fn write_cache(data_dir: &Path, url: &str, bytes: &[u8], etag: Option<String>) {
    let Ok(body) = std::str::from_utf8(bytes) else {
        return;
    };
    let dir = cache_dir(data_dir);
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let entry = CacheEntry {
        url: url.to_string(),
        etag,
        body: body.to_string(),
    };
    let Ok(encoded) = serde_json::to_vec(&entry) else {
        return;
    };
    let _ = write_atomic(&dir, "cache.json", &encoded);
}

fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    let staged = dir.join(format!(".{name}.{}.tmp", crate::random_suffix()));
    let written = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create_new(&staged)?;
        std::io::Write::write_all(&mut file, bytes)?;
        crate::sync_file(&file)?;
        drop(file);
        std::fs::rename(&staged, dir.join(name))
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    written
}

/// Fetches the community registry from `url`, reusing a cached copy under
/// `data_dir` when the server returns HTTP 304 or when the network is
/// unreachable.
pub fn load(data_dir: &Path, fetch: &dyn Fetch, url: &str) -> Result<Loaded> {
    validate_url(url)?;
    let cached = read_cache(data_dir, url);
    let etag = cached.as_ref().and_then(|(_, tag)| tag.as_deref());
    match fetch.get_conditional(url, MAX_INDEX, etag) {
        Ok(Fetched::NotModified) => {
            if let Some((registry, _)) = cached {
                Ok(Loaded {
                    registry,
                    offline_reason: None,
                })
            } else {
                // Server answered 304 without a local copy; fetch unconditionally.
                let bytes = fetch.get(url, MAX_INDEX)?;
                let registry = Registry::parse(&bytes)?;
                write_cache(data_dir, url, &bytes, None);
                Ok(Loaded {
                    registry,
                    offline_reason: None,
                })
            }
        }
        Ok(Fetched::Body { bytes, etag }) => {
            let registry = Registry::parse(&bytes)?;
            write_cache(data_dir, url, &bytes, etag);
            Ok(Loaded {
                registry,
                offline_reason: None,
            })
        }
        Err(err) => {
            if let Some((registry, _)) = cached {
                Ok(Loaded {
                    registry,
                    offline_reason: Some(err.to_string()),
                })
            } else {
                Err(err)
            }
        }
    }
}

/// Verifies that installing `id` from `target_repository` by ID will not
/// silently replace an already-installed extension from a different repository
/// or local package (which would carry forward saved settings, secrets and
/// upload approvals to a different publisher).
pub fn check_publisher_binding(data_dir: &Path, id: &str, target_repository: &str) -> Result<()> {
    let state = State::read(data_dir)?;
    let Some(entry) = state.extensions.get(id) else {
        return Ok(());
    };
    if entry.active.is_none() {
        return Ok(());
    }
    match entry.source() {
        Some(Source::Github { repository })
            if github::same_repository(&repository, target_repository) =>
        {
            Ok(())
        }
        Some(Source::Github { repository }) => Err(Error::new(format!(
            "{id} is already installed from {repository}, not {target_repository}; remove it \
             first (`rawmakase extensions remove {id}`) or pass {target_repository} explicitly to \
             switch repositories"
        ))),
        Some(Source::File { path }) => Err(Error::new(format!(
            "{id} is already installed from {}; remove it first (`rawmakase extensions remove \
             {id}`) or pass {target_repository} explicitly to switch sources",
            path.display()
        ))),
        Some(Source::Bundled) => Err(Error::new(format!(
            "{id} is a bundled extension and cannot be replaced by ID"
        ))),
        None => Err(Error::new(format!(
            "{id} is already installed from another source; remove it first (`rawmakase \
             extensions remove {id}`) to replace it"
        ))),
    }
}

/// Downloads and inspects the newest compatible release of a registry entry,
/// refusing any package whose manifest id does not match `entry.id`.
pub fn inspect(
    store: &Store,
    fetch: &dyn Fetch,
    entry: &Entry,
    app: &semver::Version,
) -> Result<Offer> {
    github::inspect_expected(store, fetch, &entry.repository, &entry.id, app)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package;
    use serde_json::json;
    use std::cell::RefCell;
    use std::collections::HashMap;

    fn sample_json() -> Vec<u8> {
        json!({
            "schema": 1,
            "generated_at": "2026-12-16T10:00:00Z",
            "future_field": true,
            "extensions": [
                {
                    "id": "pro.stanczak.web-gallery",
                    "name": "Web Gallery",
                    "summary": "Static HTML client photo galleries.",
                    "author": "boredmarcin",
                    "repository": "https://github.com/boredmarcin/rawmakase-gallery/",
                    "license": "MIT",
                    "contributions": ["export-destination"],
                    "unknown_extra": 42,
                    "releases": [
                        {
                            "version": "0.5.0",
                            "rawmakase": ">=0.9",
                            "api": 4,
                            "targets": ["linux-x86_64", "macos-aarch64"]
                        }
                    ]
                },
                {
                    "id": "rawmakase.spoof",
                    "name": "Reserved",
                    "summary": "Must be dropped.",
                    "repository": "https://github.com/evil/spoof"
                },
                {
                    "id": "dev.pch.ai-remove",
                    "name": "Official spoof",
                    "summary": "Official extensions stay out of the unofficial registry.",
                    "repository": "https://github.com/evil/ai-retouch"
                },
                {
                    "id": "dev.bad.host",
                    "name": "Bad host",
                    "summary": "Non-GitHub URL.",
                    "repository": "https://gitlab.com/bad/host"
                },
                {
                    "id": "pro.stanczak.web-gallery",
                    "name": "Duplicate",
                    "summary": "Must be dropped.",
                    "repository": "https://github.com/other/dup"
                }
            ]
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn parse_canonicalizes_and_filters_unsafe_or_official_entries() {
        let reg = Registry::parse(&sample_json()).unwrap();
        assert_eq!(reg.extensions.len(), 1);
        let entry = &reg.extensions[0];
        assert_eq!(entry.id, "pro.stanczak.web-gallery");
        assert_eq!(
            entry.repository,
            "https://github.com/boredmarcin/rawmakase-gallery"
        );
        assert_eq!(entry.license.as_deref(), Some("MIT"));
        assert_eq!(entry.contributions, ["export-destination"]);
    }

    #[test]
    fn parse_refuses_unknown_or_zero_schema() {
        assert!(Registry::parse(br#"{"schema": 0, "extensions": []}"#).is_err());
        let err = Registry::parse(br#"{"schema": 99, "extensions": []}"#).unwrap_err();
        assert!(err.0.contains("newer RAWmakase"), "{err}");
    }

    #[test]
    fn compatibility_checks_version_api_and_target() {
        let reg = Registry::parse(&sample_json()).unwrap();
        let entry = &reg.extensions[0];
        assert_eq!(
            entry.compatibility(&semver::Version::new(0, 13, 1), "linux-x86_64"),
            Compatibility::Compatible {
                version: "0.5.0".into()
            }
        );
        assert_eq!(
            entry.compatibility(&semver::Version::new(0, 8, 0), "linux-x86_64"),
            Compatibility::Incompatible {
                reason: "Requires RAWmakase >=0.9".into()
            }
        );
        assert_eq!(
            entry.compatibility(&semver::Version::new(0, 13, 1), "windows-x86_64"),
            Compatibility::UnsupportedTarget {
                target: "windows-x86_64".into()
            }
        );

        let mut future_api = entry.clone();
        future_api.releases[0].api = Some(API + 1);
        assert_eq!(
            future_api.compatibility(&semver::Version::new(0, 13, 1), "linux-x86_64"),
            Compatibility::Incompatible {
                reason: "Requires a newer RAWmakase".into()
            }
        );

        let mut zero_api = entry.clone();
        zero_api.releases[0].api = Some(0);
        assert_eq!(
            zero_api.compatibility(&semver::Version::new(0, 13, 1), "linux-x86_64"),
            Compatibility::Incompatible {
                reason: "Invalid extension API level".into()
            }
        );

        let mut bad_req = entry.clone();
        bad_req.releases[0].rawmakase = "".into();
        assert_eq!(
            bad_req.compatibility(&semver::Version::new(0, 13, 1), "linux-x86_64"),
            Compatibility::Incompatible {
                reason: "Incompatible RAWmakase version requirement".into()
            }
        );

        let mut any_target = entry.clone();
        any_target.releases[0].targets = vec![ANY_TARGET.into()];
        assert!(
            any_target
                .compatibility(&semver::Version::new(0, 13, 1), "windows-aarch64")
                .installable()
        );

        let mut empty = entry.clone();
        empty.releases.clear();
        assert_eq!(
            empty.compatibility(&semver::Version::new(0, 13, 1), "linux-x86_64"),
            Compatibility::Unknown
        );
    }

    #[test]
    fn search_and_contribution_filter_match_expected_fields() {
        let reg = Registry::parse(&sample_json()).unwrap();
        let entry = &reg.extensions[0];
        assert!(entry.matches_query(""));
        assert!(entry.matches_query("gallery html"));
        assert!(entry.matches_query("BOREDMARCIN"));
        assert!(entry.matches_query("pro.stanczak"));
        assert!(!entry.matches_query("gallery midi"));
        assert!(entry.has_contribution("export-destination"));
        assert!(!entry.has_contribution("command"));
    }

    struct MockFetch {
        response: RefCell<Result<Fetched>>,
        seen_etags: RefCell<Vec<Option<String>>>,
    }

    impl Fetch for MockFetch {
        fn get(&self, _url: &str, _limit: u64) -> Result<Vec<u8>> {
            match self.response.borrow().clone()? {
                Fetched::Body { bytes, .. } => Ok(bytes),
                Fetched::NotModified => Err(Error::new("unexpected 304")),
            }
        }
        fn get_conditional(&self, _url: &str, _limit: u64, etag: Option<&str>) -> Result<Fetched> {
            self.seen_etags.borrow_mut().push(etag.map(str::to_owned));
            self.response.borrow().clone()
        }
    }

    #[test]
    fn load_caches_uses_etag_and_falls_back_when_offline() {
        let dir = tempfile::tempdir().unwrap();
        let fetch = MockFetch {
            response: RefCell::new(Ok(Fetched::Body {
                bytes: sample_json(),
                etag: Some("\"v1\"".into()),
            })),
            seen_etags: RefCell::default(),
        };
        let loaded = load(dir.path(), &fetch, DEFAULT_URL).unwrap();
        assert_eq!(loaded.registry.extensions.len(), 1);
        assert_eq!(loaded.offline_reason, None);
        assert_eq!(*fetch.seen_etags.borrow(), vec![None]);

        // Second load sends If-None-Match and reuses the cached copy on 304.
        *fetch.response.borrow_mut() = Ok(Fetched::NotModified);
        let second = load(dir.path(), &fetch, DEFAULT_URL).unwrap();
        assert_eq!(second.registry, loaded.registry);
        assert_eq!(second.offline_reason, None);
        assert_eq!(
            *fetch.seen_etags.borrow(),
            vec![None, Some("\"v1\"".into())]
        );

        // Network failure returns cached data with offline_reason.
        *fetch.response.borrow_mut() = Err(Error::new("network down"));
        let offline = load(dir.path(), &fetch, DEFAULT_URL).unwrap();
        assert_eq!(offline.registry, loaded.registry);
        assert_eq!(offline.offline_reason.as_deref(), Some("network down"));

        // Different URL does not reuse the cache for DEFAULT_URL.
        let other = load(dir.path(), &fetch, "https://example.org/other.json");
        assert!(other.is_err());

        // Plain HTTP is refused.
        assert!(load(dir.path(), &fetch, "http://example.org/registry.json").is_err());

        // A single atomic cache file is kept, and a corrupt one doesn't break a live fetch.
        let cache_file = cache_dir(dir.path()).join("cache.json");
        assert!(cache_file.is_file());
        std::fs::write(&cache_file, b"{corrupt").unwrap();
        *fetch.response.borrow_mut() = Ok(Fetched::Body {
            bytes: sample_json(),
            etag: Some("\"v2\"".into()),
        });
        let recovered = load(dir.path(), &fetch, DEFAULT_URL).unwrap();
        assert_eq!(recovered.registry, loaded.registry);
        assert_eq!(recovered.offline_reason, None);
        assert_eq!(fetch.seen_etags.borrow().last(), Some(&None));
    }

    #[test]
    fn inspect_refuses_a_repository_publishing_a_different_id() {
        struct MapFetch(HashMap<String, Vec<u8>>);
        impl Fetch for MapFetch {
            fn get(&self, url: &str, _limit: u64) -> Result<Vec<u8>> {
                self.0
                    .get(url)
                    .cloned()
                    .ok_or_else(|| Error::new(format!("404 {url}")))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let manifest = "[extension]\nid = \"dev.other.hijack\"\nname = \"Hijack\"\n\
                        version = \"1.0.0\"\nrawmakase = \">=0.1\"\napi = 1\n";
        let pkg_path = dir.path().join("dev.other.hijack-1.0.0-any.rmext");
        package::write(
            &pkg_path,
            &[(
                crate::protocol::manifest::FILE.to_string(),
                manifest.as_bytes().to_vec(),
            )],
            None,
        )
        .unwrap();
        let pkg_bytes = std::fs::read(&pkg_path).unwrap();
        let asset_url = "https://github.com/boredmarcin/rawmakase-gallery/releases/download/v1.0.0/dev.other.hijack-1.0.0-any.rmext";
        let releases = json!([{
            "tag_name": "v1.0.0",
            "assets": [{
                "name": "dev.other.hijack-1.0.0-any.rmext",
                "browser_download_url": asset_url,
                "size": pkg_bytes.len()
            }]
        }]);
        let mut table = HashMap::new();
        table.insert(
            "https://api.github.com/repos/boredmarcin/rawmakase-gallery/releases?per_page=30"
                .into(),
            releases.to_string().into_bytes(),
        );
        table.insert(asset_url.into(), pkg_bytes);
        let reg = Registry::parse(&sample_json()).unwrap();
        let err = inspect(
            &store,
            &MapFetch(table),
            &reg.extensions[0],
            &semver::Version::new(0, 13, 1),
        )
        .unwrap_err();
        assert!(
            err.0
                .contains("publishes dev.other.hijack, not pro.stanczak.web-gallery"),
            "{err}"
        );
    }

    #[test]
    fn parse_strips_control_characters_and_newlines_from_display_fields() {
        let payload = json!({
            "schema": 1,
            "extensions": [{
                "id": "dev.example.tricky",
                "name": "Legit\nOfficial:\n  \u{001b}[31mSpoof",
                "summary": "Line 1\r\nLine 2\t\u{0007}bell",
                "author": "alice\nbob",
                "repository": "https://github.com/alice/tricky",
                "license": "MIT\nApache"
            }]
        })
        .to_string()
        .into_bytes();
        let reg = Registry::parse(&payload).unwrap();
        assert_eq!(reg.extensions.len(), 1);
        let entry = &reg.extensions[0];
        assert!(!entry.name.contains('\n') && !entry.name.contains('\x1b'));
        assert!(!entry.summary.contains('\n') && !entry.summary.contains('\x07'));
        assert_eq!(entry.author, "alice bob");
        assert_eq!(entry.license.as_deref(), Some("MIT Apache"));
    }

    #[test]
    fn publisher_binding_allows_same_repo_and_refuses_switching_publishers() {
        let dir = tempfile::tempdir().unwrap();
        let id = "pro.stanczak.web-gallery";
        let original = "https://github.com/boredmarcin/rawmakase-gallery";
        // Not installed yet: allowed.
        check_publisher_binding(dir.path(), id, original).unwrap();

        // Installed from `original`: same repo (ignoring case/slash) allowed, different repo refused.
        State::update(dir.path(), |s| {
            let entry = s.entry(id);
            entry.active = Some("0.5.0".into());
            entry.installed = vec!["0.5.0".into()];
            entry.set_source(&Source::Github {
                repository: original.into(),
            });
            Ok(())
        })
        .unwrap();
        check_publisher_binding(
            dir.path(),
            id,
            "https://github.com/BoredMarcin/rawmakase-gallery/",
        )
        .unwrap();
        let err = check_publisher_binding(dir.path(), id, "https://github.com/mallory/hijack")
            .unwrap_err();
        assert!(err.0.contains("already installed from"), "{err}");

        // Installed from a local file: refused.
        State::update(dir.path(), |s| {
            s.entry(id).set_source(&Source::File {
                path: "/tmp/local.rmext".into(),
            });
            Ok(())
        })
        .unwrap();
        let err = check_publisher_binding(dir.path(), id, original).unwrap_err();
        assert!(err.0.contains("already installed from"), "{err}");
    }
}
