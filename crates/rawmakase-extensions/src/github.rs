//! Installing and updating from a GitHub repository's releases.
//!
//! [`inspect`] reads the repository's releases, newest first, and downloads
//! the first package for this target (or `any`) whose manifest's `rawmakase`
//! range includes this version. It returns an [`Offer`] holding the
//! downloaded, inspected package, so the app can show the manifest and the
//! "Not reviewed" trust warning before [`Store::install_offer`] installs it.
//! [`check_updates`] does the same for every extension installed from GitHub,
//! downloading only packages whose asset name states a newer version than
//! the installed one, and says when an update asks for more access.
use crate::package::{self, EXTENSION};
use crate::state::{Source, State};
use crate::store::{Installed, Store};
use crate::{Error, Manifest, Result};
use serde::Deserialize;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

/// The largest download, a package or the releases list.
pub const MAX_DOWNLOAD: u64 = package::MAX_UNPACKED;
/// The most releases looked at, and packages downloaded, for one inspect.
const MAX_CANDIDATES: usize = 10;
/// The largest releases list read.
const MAX_LISTING: u64 = 8 << 20;

/// What a conditional GET ([`Fetch::get_conditional`]) answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fetched {
    /// HTTP 304 Not Modified: the caller's cached body is still current.
    NotModified,
    /// A response body, with its `ETag` header when the server sent one.
    Body {
        bytes: Vec<u8>,
        etag: Option<String>,
    },
}

/// Reads a URL; [`Https`] in the app, a table of answers in tests.
pub trait Fetch {
    /// The body at `url`, at most `limit` bytes, failing past it.
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>>;
    /// Like [`Fetch::get`], sending `If-None-Match` when `etag` is given.
    fn get_conditional(&self, url: &str, limit: u64, _etag: Option<&str>) -> Result<Fetched> {
        self.get(url, limit)
            .map(|bytes| Fetched::Body { bytes, etag: None })
    }
}

/// HTTPS only, through ureq with rustls and bundled roots.
pub struct Https;
impl Https {
    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(Duration::from_secs(120)))
            .https_only(true)
            .user_agent("RAWmakase")
            .build()
            .new_agent()
    }
    fn read_body(
        url: &str,
        limit: u64,
        mut response: ureq::http::Response<ureq::Body>,
    ) -> Result<Vec<u8>> {
        if response
            .body()
            .content_length()
            .is_some_and(|len| len > limit)
        {
            return Err(Error::new(format!("{url} is larger than expected")));
        }
        let mut out = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(limit + 1)
            .read_to_end(&mut out)
            .map_err(|e| Error::new(format!("Downloading {url}: {e}")))?;
        if out.len() as u64 > limit {
            return Err(Error::new(format!("{url} is larger than expected")));
        }
        Ok(out)
    }
}
impl Fetch for Https {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>> {
        let response = Self::agent()
            .get(url)
            .header(
                "Accept",
                "application/vnd.github+json, application/octet-stream",
            )
            .call()
            .map_err(|e| Error::new(format!("Could not reach {url}: {e}")))?;
        Self::read_body(url, limit, response)
    }
    fn get_conditional(&self, url: &str, limit: u64, etag: Option<&str>) -> Result<Fetched> {
        let agent = Self::agent();
        let mut request = agent.get(url).header("Accept", "application/json");
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let response = request
            .call()
            .map_err(|e| Error::new(format!("Could not reach {url}: {e}")))?;
        if response.status().as_u16() == 304 {
            return Ok(Fetched::NotModified);
        }
        let etag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let bytes = Self::read_body(url, limit, response)?;
        Ok(Fetched::Body { bytes, etag })
    }
}

/// `https://github.com/<owner>/<repo>` (with or without `.git` or a trailing
/// slash) as `(owner, repo)`.
pub fn repository(url: &str) -> Result<(String, String)> {
    let bad = || {
        Error::new(format!(
            "{url} is not a GitHub repository; paste one like https://github.com/owner/repository"
        ))
    };
    let rest = url
        .trim()
        .strip_prefix("https://github.com/")
        .ok_or_else(bad)?;
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let (owner, repo) = rest.split_once('/').ok_or_else(bad)?;
    let plain = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if plain(owner) && plain(repo) {
        Ok((owner.to_string(), repo.to_string()))
    } else {
        Err(bad())
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

/// A downloaded package, inspected and ready to install. Its download is
/// removed when the offer is dropped, installed or not.
#[derive(Debug)]
pub struct Offer {
    /// The package's manifest.
    pub manifest: Manifest,
    /// The repository, `https://github.com/<owner>/<repo>`.
    pub repository: String,
    /// The release's tag.
    pub release: String,
    /// The asset's name.
    pub asset: String,
    file: PathBuf,
}
impl Drop for Offer {
    fn drop(&mut self) {
        if let Some(folder) = self.file.parent() {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// Finds and downloads the newest package of `url`'s releases that runs here.
pub fn inspect(
    store: &Store,
    fetch: &dyn Fetch,
    url: &str,
    app: &semver::Version,
) -> Result<Offer> {
    search(store, fetch, url, app, None, None)?.into_offer(app)
}

/// Finds and downloads the newest package of `url`'s releases that runs here
/// and declares extension id `expected_id`. When a release attaches packages
/// for multiple extensions, assets named for `expected_id` are selected first;
/// any package whose manifest declares another id is refused.
pub fn inspect_expected(
    store: &Store,
    fetch: &dyn Fetch,
    url: &str,
    expected_id: &str,
    app: &semver::Version,
) -> Result<Offer> {
    search(store, fetch, url, app, None, Some(expected_id))?.into_offer(app)
}

/// The extensions RAWmakase vouches for without bundling them: each id with
/// the one GitHub repository whose releases are its official ones.
pub const OFFICIAL: &[(&str, &str)] = &[(
    "dev.pch.ai-remove",
    "https://github.com/pch/rawmakase-ai-retouch",
)];

/// The listed GitHub repository for an [`OFFICIAL`] extension id, if any.
pub fn official_repository(id: &str) -> Option<&'static str> {
    OFFICIAL
        .iter()
        .find_map(|(listed, repo)| (*listed == id).then_some(*repo))
}

/// Whether `a` and `b` name the same GitHub repository (ignoring case,
/// trailing slashes and `.git`).
pub fn same_repository(a: &str, b: &str) -> bool {
    let key = |url: &str| {
        repository(url)
            .ok()
            .map(|(o, r)| (o.to_lowercase(), r.to_lowercase()))
    };
    matches!((key(a), key(b)), (Some(ka), Some(kb)) if ka == kb)
}

/// Whether extension `id`, installed from `from`'s releases, is one of
/// the [`OFFICIAL`] extensions. The id alone proves nothing, since any
/// package can claim it; the repository it came from must be the listed one.
pub fn official(id: &str, from: &str) -> bool {
    OFFICIAL
        .iter()
        .any(|(listed, at)| *listed == id && same_repository(at, from))
}

/// What [`search`] found.
struct Found {
    repository: String,
    offer: Option<Offer>,
    /// Why each package downloaded was refused, by release.
    refusals: Vec<String>,
}

impl Found {
    fn into_offer(self, app: &semver::Version) -> Result<Offer> {
        self.offer.ok_or_else(|| {
            let mut message = format!(
                "No release of {} has a package for {} that supports RAWmakase {app}",
                self.repository,
                crate::current_target()
            );
            if !self.refusals.is_empty() {
                message += &format!(" ({})", self.refusals.join("; "));
            }
            Error::new(message)
        })
    }
}

/// [`inspect`], skipping without a download each package of `id` whose
/// asset name states a version no newer than `newer_than`. An install
/// requires the name to state the manifest's version, so such a package is
/// never an update; one whose name states no version of `id` is still
/// inspected, so a repository that now publishes another id says so.
fn search(
    store: &Store,
    fetch: &dyn Fetch,
    url: &str,
    app: &semver::Version,
    newer_than: Option<(&str, &semver::Version)>,
    expected_id: Option<&str>,
) -> Result<Found> {
    let (owner, repo) = repository(url)?;
    let repository = format!("https://github.com/{owner}/{repo}");
    let listing = fetch.get(
        &format!("https://api.github.com/repos/{owner}/{repo}/releases?per_page=30"),
        MAX_LISTING,
    )?;
    let releases: Vec<Release> = serde_json::from_slice(&listing)
        .map_err(|e| Error::new(format!("GitHub's list of releases can't be read: {e}")))?;
    let target = crate::current_target();
    let mut refusals = Vec::new();
    let preferred_id = expected_id.or(newer_than.map(|(id, _)| id));
    let has_matching_asset = preferred_id.is_some_and(|id| {
        releases
            .iter()
            .filter(|r| !r.draft && !r.prerelease)
            .any(|r| {
                r.assets.iter().any(|a| {
                    asset_version(&a.name, id, &target).is_some()
                        || asset_version(&a.name, id, crate::ANY_TARGET).is_some()
                })
            })
    });
    let candidates = releases
        .iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| {
            // Prefer assets named for `preferred_id` (this target, then `any`).
            // Only fall back to another package when no release in the listing
            // carries `preferred_id`, so a renamed/hijacked repo reports what
            // it now publishes while monorepo sibling releases are skipped.
            let pick = |id_filter: Option<&str>| {
                let find_suffix = |suffix: &str| match id_filter {
                    Some(id) => r
                        .assets
                        .iter()
                        .find(|a| asset_version(&a.name, id, suffix).is_some()),
                    None => {
                        let tail = format!("-{suffix}.{EXTENSION}");
                        r.assets.iter().find(|a| a.name.ends_with(&tail))
                    }
                };
                find_suffix(&target)
                    .map(|a| (a, target.as_str()))
                    .or_else(|| find_suffix(crate::ANY_TARGET).map(|a| (a, crate::ANY_TARGET)))
            };
            let matched = preferred_id.and_then(|id| pick(Some(id)));
            if matched.is_some() || has_matching_asset {
                matched.map(|a| (r, a))
            } else {
                pick(None).map(|a| (r, a))
            }
        })
        .filter(|(_, (asset, suffix))| {
            newer_than.is_none_or(|(id, installed)| {
                asset_version(&asset.name, id, suffix).is_none_or(|v| v > *installed)
            })
        })
        .take(MAX_CANDIDATES);
    for (release, (asset, _)) in candidates {
        match download(store, fetch, asset).and_then(|file| offer(store, file, app)) {
            Ok((manifest, file)) => {
                if let Some(expected) = expected_id
                    && manifest.extension.id != expected
                {
                    if let Some(folder) = file.parent() {
                        let _ = std::fs::remove_dir_all(folder);
                    }
                    refusals.push(format!(
                        "{}: publishes {}, not {expected}",
                        release.tag_name, manifest.extension.id
                    ));
                    continue;
                }
                let offer = Offer {
                    manifest,
                    repository: repository.clone(),
                    release: release.tag_name.clone(),
                    asset: asset.name.clone(),
                    file,
                };
                return Ok(Found {
                    repository,
                    offer: Some(offer),
                    refusals,
                });
            }
            Err(e) => refusals.push(format!("{}: {e}", release.tag_name)),
        }
    }
    Ok(Found {
        repository,
        offer: None,
        refusals,
    })
}

/// The version an asset named `<id>-<version>-<suffix>.rmext` states.
fn asset_version(name: &str, id: &str, suffix: &str) -> Option<semver::Version> {
    let version = name
        .strip_suffix(&format!("-{suffix}.{EXTENSION}"))?
        .strip_prefix(&format!("{id}-"))?;
    semver::Version::parse(version).ok()
}

fn download(store: &Store, fetch: &dyn Fetch, asset: &Asset) -> Result<PathBuf> {
    if !asset
        .browser_download_url
        .starts_with("https://github.com/")
    {
        return Err(Error::new(format!(
            "{} is not downloaded from github.com",
            asset.name
        )));
    }
    if asset.size > MAX_DOWNLOAD {
        return Err(Error::new(format!("{} is too large", asset.name)));
    }
    if !crate::protocol::manifest::is_package_path(&asset.name) || asset.name.contains('/') {
        return Err(Error::new(format!(
            "{} is not a package's name",
            asset.name
        )));
    }
    let bytes = fetch.get(&asset.browser_download_url, MAX_DOWNLOAD)?;
    // The asset's own name, which states its target, in a folder of its own.
    let folder = store.download_dir()?;
    let file = folder.join(&asset.name);
    if let Err(e) = std::fs::write(&file, bytes) {
        let _ = std::fs::remove_dir_all(&folder);
        return Err(e.into());
    }
    Ok(file)
}

/// Inspects a downloaded package; a refused one is removed.
fn offer(store: &Store, file: PathBuf, app: &semver::Version) -> Result<(Manifest, PathBuf)> {
    match store.inspect(&file, app) {
        Ok(inspected) => Ok((inspected.manifest, file)),
        Err(e) => {
            if let Some(folder) = file.parent() {
                let _ = std::fs::remove_dir_all(folder);
            }
            Err(e)
        }
    }
}

impl Offer {
    /// The downloaded package.
    pub fn file(&self) -> &std::path::Path {
        &self.file
    }
}

impl Store {
    /// Installs an offer the user accepted.
    pub fn install_offer(&self, offer: Offer, app: &semver::Version) -> Result<Installed> {
        let source = Source::Github {
            repository: offer.repository.clone(),
        };
        self.install(&offer.file, &source, app)
    }
}

/// A newer compatible version of an installed extension.
#[derive(Debug)]
pub struct Update {
    /// The extension's id.
    pub id: String,
    /// The version installed and active.
    pub installed: semver::Version,
    /// The newer version, downloaded and inspected.
    pub offer: Offer,
    /// What the newer version asks for that the installed one didn't
    /// ([`Access::more_than`](crate::protocol::manifest::Access::more_than)).
    pub more_access: Vec<String>,
}

/// What [`check_updates`] found.
#[derive(Debug, Default)]
pub struct Checked {
    /// The updates found.
    pub updates: Vec<Update>,
    /// The extensions that couldn't be checked, by id, with why.
    pub failed: Vec<(String, Error)>,
}

/// Reads the releases of every extension installed from GitHub.
pub fn check_updates(store: &Store, fetch: &dyn Fetch, app: &semver::Version) -> Result<Checked> {
    let state = State::read(store.data_dir())?;
    let mut updates = Vec::new();
    let mut failed = Vec::new();
    for (id, entry) in &state.extensions {
        let (Some(Source::Github { repository }), Some(active)) = (entry.source(), &entry.active)
        else {
            continue;
        };
        let checked = (|| -> Result<Option<Update>> {
            let current = crate::read_manifest(&store.version_dir(id, active))?;
            // Only packages that may be newer are downloaded; none of them
            // running here means there is no update for this RAWmakase.
            let newer_than = Some((id.as_str(), &current.extension.version));
            let found = search(store, fetch, &repository, app, newer_than, None)?;
            let Some(offer) = found.offer else {
                return Ok(None);
            };
            if offer.manifest.extension.id != *id {
                return Err(Error::new(format!(
                    "{repository} now publishes {}, not {id}",
                    offer.manifest.extension.id
                )));
            }
            if offer.manifest.extension.version <= current.extension.version {
                return Ok(None);
            }
            let more_access = match (current.program.is_some(), offer.manifest.program.is_some()) {
                (true, true) => offer.manifest.access.more_than(&current.access),
                (false, true) => {
                    // A filter-only extension had no executable `[program]`, so any
                    // `[access]` flags declared in v1 were inert and never shown to the
                    // user. Diff against `Access::default()` so every newly-active
                    // program permission is flagged alongside the new program itself.
                    let mut added = offer
                        .manifest
                        .access
                        .more_than(&rawmakase_extension_protocol::manifest::Access::default());
                    added.insert(0, "an external program (runs with your permissions)".into());
                    added
                }
                (_, false) => Vec::new(),
            };
            Ok(Some(Update {
                id: id.clone(),
                installed: current.extension.version.clone(),
                more_access,
                offer,
            }))
        })();
        match checked {
            Ok(Some(update)) => updates.push(update),
            Ok(None) => {}
            Err(e) => failed.push((id.clone(), e)),
        }
    }
    Ok(Checked { updates, failed })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::tests::files;
    use serde_json::json;
    use std::collections::HashMap;

    /// Answers from a table; counts what it was asked.
    struct Table(HashMap<String, Vec<u8>>, std::cell::RefCell<Vec<String>>);
    impl Fetch for Table {
        fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>> {
            self.1.borrow_mut().push(url.to_string());
            let body = self
                .0
                .get(url)
                .cloned()
                .ok_or_else(|| Error::new(format!("404 {url}")))?;
            assert!(body.len() as u64 <= limit);
            Ok(body)
        }
    }

    #[test]
    fn only_a_listed_extension_from_its_own_repository_is_official() {
        let (id, repository) = OFFICIAL[0];
        assert!(official(id, repository));
        // However the repository's address is written: GitHub's names
        // ignore case.
        assert!(official(id, &format!("{repository}/")));
        assert!(official(id, &format!("{repository}.git")));
        assert!(official(
            id,
            &repository
                .to_uppercase()
                .replace("HTTPS://GITHUB.COM", "https://github.com")
        ));
        // Its id from another repository, a fork included, is not.
        assert!(!official(
            id,
            "https://github.com/someone/rawmakase-ai-retouch"
        ));
        assert!(!official(
            id,
            "https://example.com/pch/rawmakase-ai-retouch"
        ));
        assert!(!official(id, ""));
        // Nor is another id from its repository.
        assert!(!official("dev.someone.other", repository));
    }

    fn package_bytes(dir: &std::path::Path, version: &str, range: &str, network: bool) -> Vec<u8> {
        let mut files = files(version);
        let mut manifest = String::from_utf8(files[0].1.clone())
            .unwrap()
            .replace(">=0.1", range);
        if network {
            manifest = manifest.replace("[program]", "[access]\nnetwork = true\n[program]");
        }
        files[0].1 = manifest.into_bytes();
        let path = dir.join(format!("p-{version}.rmext"));
        package::write(&path, &files, None).unwrap();
        std::fs::read(path).unwrap()
    }

    fn releases(dir: &std::path::Path) -> Table {
        let target = crate::current_target();
        let base = "https://github.com/jane/tool/releases/download";
        let asset = |v: &str, t: &str| {
            json!({"name": format!("dev.test.tool-{v}-{t}.rmext"),
                   "browser_download_url": format!("{base}/v{v}/dev.test.tool-{v}-{t}.rmext"),
                   "size": 100})
        };
        let listing = json!([
            {"tag_name": "v3.0.0-beta", "prerelease": true, "assets": [asset("3.0.0", &target)]},
            {"tag_name": "v2.0.0", "assets": [asset("2.0.0", &target), asset("2.0.0", "plan9-mips")]},
            {"tag_name": "v1.1.0", "assets": [asset("1.1.0", &target)]},
            {"tag_name": "v1.0.0", "assets": [asset("1.0.0", &target)]},
        ]);
        let mut table = HashMap::new();
        table.insert(
            "https://api.github.com/repos/jane/tool/releases?per_page=30".to_string(),
            listing.to_string().into_bytes(),
        );
        for (v, range, network) in [
            ("2.0.0", ">=9.0", false),
            ("1.1.0", ">=0.1", true),
            ("1.0.0", ">=0.1", false),
        ] {
            table.insert(
                format!("{base}/v{v}/dev.test.tool-{v}-{target}.rmext"),
                package_bytes(dir, v, range, network),
            );
        }
        Table(table, Default::default())
    }

    #[test]
    fn repository_urls_are_read_strictly() {
        let ok = ("jane".to_string(), "tool".to_string());
        for url in [
            "https://github.com/jane/tool",
            "https://github.com/jane/tool/",
            "https://github.com/jane/tool.git",
        ] {
            assert_eq!(repository(url).unwrap(), ok, "{url}");
        }
        for url in [
            "http://github.com/jane/tool",
            "https://gitlab.com/jane/tool",
            "https://github.com/jane",
            "https://github.com/jane/tool/releases",
            "https://github.com/../tool",
        ] {
            assert!(repository(url).is_err(), "{url}");
        }
    }

    #[test]
    fn the_newest_compatible_release_is_offered_then_installed() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::new(data.path());
        let fetch = releases(data.path());
        let app = semver::Version::new(0, 4, 0);
        // The beta is skipped, 2.0.0 needs RAWmakase 9, so 1.1.0 is offered.
        let offer = inspect(&store, &fetch, "https://github.com/jane/tool", &app).unwrap();
        assert_eq!(offer.release, "v1.1.0");
        assert_eq!(offer.manifest.extension.version.to_string(), "1.1.0");
        assert!(offer.file().is_file());
        let asked = fetch.1.borrow().clone();
        assert_eq!(asked.len(), 3, "the listing, 2.0.0 and 1.1.0: {asked:?}");
        let installed = store.install_offer(offer, &app).unwrap();
        assert_eq!(installed.manifest.extension.version.to_string(), "1.1.0");
        let entry = &store.list().unwrap()[0].entry;
        assert_eq!(
            entry.source(),
            Some(Source::Github {
                repository: "https://github.com/jane/tool".into()
            })
        );
        // Nothing downloaded is left behind.
        let left: Vec<_> = std::fs::read_dir(store.root())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left, ["dev.test.tool"]);
    }

    #[test]
    fn an_offer_not_accepted_leaves_nothing() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::new(data.path());
        let fetch = releases(data.path());
        let app = semver::Version::new(0, 4, 0);
        let offer = inspect(&store, &fetch, "https://github.com/jane/tool", &app).unwrap();
        let file = offer.file().to_path_buf();
        drop(offer);
        assert!(!file.exists());
        assert!(State::read(data.path()).unwrap().extensions.is_empty());
        let none = inspect(&store, &fetch, "https://github.com/jane/other", &app);
        assert!(none.is_err());
        let too_old = inspect(
            &store,
            &fetch,
            "https://github.com/jane/tool",
            &semver::Version::new(0, 0, 1),
        );
        assert!(too_old.unwrap_err().0.contains("No release"));
    }

    #[test]
    fn an_update_says_when_it_asks_for_more_access() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::new(data.path());
        let fetch = releases(data.path());
        let app = semver::Version::new(0, 4, 0);
        // 1.0.0 installed from the repository.
        let path = data.path().join(format!(
            "dev.test.tool-1.0.0-{}.rmext",
            crate::current_target()
        ));
        std::fs::write(&path, package_bytes(data.path(), "1.0.0", ">=0.1", false)).unwrap();
        let source = Source::Github {
            repository: "https://github.com/jane/tool".into(),
        };
        store.install(&path, &source, &app).unwrap();
        let Checked { updates, failed } = check_updates(&store, &fetch, &app).unwrap();
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(updates.len(), 1);
        let update = &updates[0];
        assert_eq!(update.installed.to_string(), "1.0.0");
        assert_eq!(update.offer.manifest.extension.version.to_string(), "1.1.0");
        assert_eq!(update.more_access, ["the network"]);
        let update = updates.into_iter().next().unwrap();
        store.install_offer(update.offer, &app).unwrap();
        fetch.1.borrow_mut().clear();
        let checked = check_updates(&store, &fetch, &app).unwrap();
        assert!(checked.updates.is_empty() && checked.failed.is_empty());
        // Only 2.0.0 may be newer than 1.1.0 by its name, so only it is
        // downloaded (and refused: it needs RAWmakase 9).
        let asked = fetch.1.borrow().clone();
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert!(asked[1].contains("/v2.0.0/"), "{asked:?}");
    }

    #[test]
    fn updating_a_filter_only_extension_to_add_a_program_flags_more_access() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::new(data.path());
        let app = semver::Version::new(0, 4, 0);
        let target = crate::current_target();

        // Install v1.0.0 as a filter-only extension (no `[program]`), even with
        // pre-declared `[access]` flags that were inert while no program existed.
        let filter_only_manifest = r#"[extension]
id = "dev.test.tool"
name = "Tool"
version = "1.0.0"
rawmakase = ">=0.1"
api = 5

[access]
network = true

[[filter]]
id = "gain"
name = "Gain"
stage = "display"
kind = "point"
gpu = "filters/gain.wgsl"
cpu = "filters/gain.wasm"
"#;
        let v1_path = data
            .path()
            .join(format!("dev.test.tool-1.0.0-{target}.rmext"));
        package::write(
            &v1_path,
            &[
                (
                    "rawmakase-extension.toml".to_string(),
                    filter_only_manifest.as_bytes().to_vec(),
                ),
                ("filters/gain.wgsl".to_string(), b"// wgsl\n".to_vec()),
                ("filters/gain.wasm".to_string(), b"\0asm\x01\0\0\0".to_vec()),
            ],
            None,
        )
        .unwrap();
        let source = Source::Github {
            repository: "https://github.com/jane/tool".into(),
        };
        store.install(&v1_path, &source, &app).unwrap();

        // v1.1.0 adds a `[program]` with `[access] network = true`: BOTH the new
        // program and the newly-active network access must be flagged.
        let base = "https://github.com/jane/tool/releases/download";
        let listing = json!([
            {
                "tag_name": "v1.1.0",
                "assets": [{
                    "name": format!("dev.test.tool-1.1.0-{target}.rmext"),
                    "browser_download_url": format!("{base}/v1.1.0/dev.test.tool-1.1.0-{target}.rmext"),
                    "size": 100
                }]
            }
        ]);
        let mut table = HashMap::new();
        table.insert(
            "https://api.github.com/repos/jane/tool/releases?per_page=30".to_string(),
            listing.to_string().into_bytes(),
        );
        table.insert(
            format!("{base}/v1.1.0/dev.test.tool-1.1.0-{target}.rmext"),
            package_bytes(data.path(), "1.1.0", ">=0.1", true),
        );
        let fetch = Table(table, Default::default());

        let Checked { updates, failed } = check_updates(&store, &fetch, &app).unwrap();
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(updates.len(), 1);
        assert_eq!(
            updates[0].more_access,
            [
                "an external program (runs with your permissions)",
                "the network"
            ]
        );
    }

    #[test]
    fn an_asset_name_states_its_version() {
        let v = |name: &str| asset_version(name, "dev.test.tool", "linux-x86_64");
        assert_eq!(
            v("dev.test.tool-1.2.0-linux-x86_64.rmext"),
            Some(semver::Version::new(1, 2, 0))
        );
        assert_eq!(
            v("dev.test.tool-1.2.0-rc.1-linux-x86_64.rmext").map(|v| v.to_string()),
            Some("1.2.0-rc.1".into())
        );
        for name in [
            "dev.other.tool-1.2.0-linux-x86_64.rmext",
            "dev.test.tool-latest-linux-x86_64.rmext",
            "dev.test.tool-1.2.0-any.rmext",
        ] {
            assert_eq!(v(name), None, "{name}");
        }
    }

    #[test]
    fn inspect_expected_selects_the_requested_id_from_a_multi_extension_release() {
        let data = tempfile::tempdir().unwrap();
        let store = Store::new(data.path());
        let app = semver::Version::new(0, 13, 1);
        let make_pkg = |id: &str, name: &str, version: &str| {
            let manifest = format!(
                "[extension]\nid = \"{id}\"\nname = \"{name}\"\nversion = \"{version}\"\n\
                 rawmakase = \">=0.1\"\napi = 1\n"
            );
            let path = data.path().join(format!("{id}-{version}-any.rmext"));
            package::write(
                &path,
                &[(
                    crate::protocol::manifest::FILE.to_string(),
                    manifest.into_bytes(),
                )],
                None,
            )
            .unwrap();
            std::fs::read(path).unwrap()
        };
        let pkg_a = make_pkg("dev.acme.alpha", "Alpha", "1.0.0");
        let pkg_b = make_pkg("dev.acme.beta", "Beta", "1.0.0");
        let base = "https://github.com/acme/suite/releases/download/v1.0.0";
        let listing = json!([{
            "tag_name": "v1.0.0",
            "assets": [
                {
                    "name": "dev.acme.alpha-1.0.0-any.rmext",
                    "browser_download_url": format!("{base}/dev.acme.alpha-1.0.0-any.rmext"),
                    "size": pkg_a.len()
                },
                {
                    "name": "dev.acme.beta-1.0.0-any.rmext",
                    "browser_download_url": format!("{base}/dev.acme.beta-1.0.0-any.rmext"),
                    "size": pkg_b.len()
                }
            ]
        }]);
        let mut table = HashMap::new();
        table.insert(
            "https://api.github.com/repos/acme/suite/releases?per_page=30".to_string(),
            listing.to_string().into_bytes(),
        );
        table.insert(format!("{base}/dev.acme.alpha-1.0.0-any.rmext"), pkg_a);
        table.insert(format!("{base}/dev.acme.beta-1.0.0-any.rmext"), pkg_b);
        let fetch = Table(table, Default::default());
        let offer = inspect_expected(
            &store,
            &fetch,
            "https://github.com/acme/suite",
            "dev.acme.beta",
            &app,
        )
        .unwrap();
        assert_eq!(offer.manifest.extension.id, "dev.acme.beta");
        assert_eq!(offer.manifest.extension.name, "Beta");

        // Installing beta and running check_updates skips v1.0.0 with zero package downloads
        // and picks beta (not alpha) when v1.1.0 arrives.
        store.install_offer(offer, &app).unwrap();
        fetch.1.borrow_mut().clear();
        let checked = check_updates(&store, &fetch, &app).unwrap();
        assert!(checked.updates.is_empty() && checked.failed.is_empty());
        assert_eq!(
            fetch.1.borrow().len(),
            1,
            "only the releases listing is fetched when beta is up to date"
        );

        let pkg_a_next = make_pkg("dev.acme.alpha", "Alpha", "1.1.0");
        let pkg_b_next = make_pkg("dev.acme.beta", "Beta", "1.1.0");
        let base_next = "https://github.com/acme/suite/releases/download/v1.1.0";
        let listing_next = json!([
            {
                "tag_name": "v1.1.0",
                "assets": [
                    {
                        "name": "dev.acme.alpha-1.1.0-any.rmext",
                        "browser_download_url": format!("{base_next}/dev.acme.alpha-1.1.0-any.rmext"),
                        "size": pkg_a_next.len()
                    },
                    {
                        "name": "dev.acme.beta-1.1.0-any.rmext",
                        "browser_download_url": format!("{base_next}/dev.acme.beta-1.1.0-any.rmext"),
                        "size": pkg_b_next.len()
                    }
                ]
            }
        ]);
        let mut table_next = HashMap::new();
        table_next.insert(
            "https://api.github.com/repos/acme/suite/releases?per_page=30".to_string(),
            listing_next.to_string().into_bytes(),
        );
        table_next.insert(
            format!("{base_next}/dev.acme.alpha-1.1.0-any.rmext"),
            pkg_a_next,
        );
        table_next.insert(
            format!("{base_next}/dev.acme.beta-1.1.0-any.rmext"),
            pkg_b_next,
        );
        let fetch_next = Table(table_next, Default::default());
        let checked = check_updates(&store, &fetch_next, &app).unwrap();
        assert!(checked.failed.is_empty(), "{:?}", checked.failed);
        assert_eq!(checked.updates.len(), 1);
        assert_eq!(checked.updates[0].id, "dev.acme.beta");
        assert_eq!(
            checked.updates[0]
                .offer
                .manifest
                .extension
                .version
                .to_string(),
            "1.1.0"
        );
    }
}
