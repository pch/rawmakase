//! Which drive each root folder is on, whether each drive is attached and
//! its free space, checked off the UI thread so a hung network mount can't
//! stall drawing.
use crate::platform::volume::Volume;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// Attached, and free/total bytes when known.
pub type VolumeState = (bool, Option<(u64, u64)>);

/// The drive each root folder was last found on, by its location here.
pub type Seen = HashMap<PathBuf, Volume>;

/// What a check found.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Checked {
    /// Each root's drive, as last found: kept while the root can't be found,
    /// so a detached drive's folders stay under its name.
    pub seen: Seen,
    /// Per drive: a disk at another's drive letter doesn't make that one
    /// attached (#891).
    pub online: HashMap<Volume, VolumeState>,
}

/// Where [`Volumes`] keep the drives they found, across launches: set once
/// by the app, never in tests, which keep them in memory only.
static DRIVES_FILE: OnceLock<PathBuf> = OnceLock::new();

/// Keeps the drives each root folder was found on in `file`, so a drive
/// detached while RAWmakase was closed still holds its folders.
pub fn remember_drives_in(file: PathBuf) {
    // Set once, at launch; a second app in this process keeps the first file.
    let _ = DRIVES_FILE.set(file);
}

/// `drives.json`: each root folder's location and the drive it was on.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct DrivesFile {
    #[serde(default)]
    roots: std::collections::BTreeMap<String, SeenDrive>,
}
#[derive(serde::Serialize, serde::Deserialize)]
struct SeenDrive {
    name: String,
    /// Where it was mounted; none for the startup disk.
    #[serde(default)]
    mount: Option<PathBuf>,
    /// [`Volume::id`]: none in a file an earlier release wrote, which reads
    /// this one's without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
}
fn load(file: &Path) -> Seen {
    let drives: DrivesFile = crate::storage::read_json_or_default(file);
    drives
        .roots
        .into_iter()
        .map(|(root, d)| {
            // Kept by 0.4.6 or earlier, perhaps as \\?\D:, which a root
            // offline now would keep beside D: for a folder found there.
            let volume = Volume {
                name: d.name,
                mount: d.mount,
                id: d.id,
            }
            .plain();
            (PathBuf::from(root), volume)
        })
        .collect()
}
fn save(file: &Path, seen: &Seen) -> anyhow::Result<()> {
    let roots = seen
        .iter()
        // A location JSON can't spell is found again next launch instead.
        .filter_map(|(root, v)| {
            let drive = SeenDrive {
                name: v.name.clone(),
                mount: v.mount.clone(),
                id: v.id.clone(),
            };
            Some((root.to_str()?.to_owned(), drive))
        })
        .collect();
    crate::storage::atomic_json(file, &DrivesFile { roots })
}

/// Poll interval for local and removable drives (catches USB/SD attach and
/// drive-letter swaps promptly).
const LOCAL_POLL_INTERVAL: Duration = Duration::from_secs(3);
/// Poll interval for known network/non-local mounts, avoiding frequent
/// `statfs` and volume-name queries over SMB.
const REMOTE_POLL_INTERVAL: Duration = Duration::from_secs(30);
/// Free-space (`df -Pk`) poll interval for known network/non-local mounts
/// while they stay online; an offline-to-online transition refreshes at once.
const REMOTE_SPACE_INTERVAL: Duration = Duration::from_secs(300);

/// Cached polling cadence state for one volume.
#[derive(Clone, Copy, Debug)]
struct VolumeProbe {
    local: bool,
    last_checked: Instant,
    last_space: Option<Instant>,
}

/// Cached polling cadence state across volumes and previously probed roots.
#[derive(Clone, Default, Debug)]
struct ProbeCache {
    volumes: HashMap<Volume, VolumeProbe>,
    /// Roots already probed at least once so a missing unseen root on a known
    /// remote mount inherits its volume's 30 s cadence while brand-new roots
    /// added by the user still probe promptly.
    probed_roots: HashSet<PathBuf>,
}

pub struct Volumes {
    checked: Arc<Mutex<Checked>>,
    probes: Arc<Mutex<ProbeCache>>,
    last: Option<Instant>,
    /// A check is still running, perhaps stuck on a stalled mount: start no other.
    busy: Arc<AtomicBool>,
    file: Option<PathBuf>,
}
impl Default for Volumes {
    fn default() -> Self {
        let file = DRIVES_FILE.get().cloned();
        let seen = file.as_deref().map(load).unwrap_or_default();
        Self {
            checked: Arc::new(Mutex::new(Checked {
                seen,
                online: HashMap::new(),
            })),
            probes: Arc::new(Mutex::new(ProbeCache::default())),
            last: None,
            busy: Default::default(),
            file,
        }
    }
}
impl Volumes {
    /// Re-checks on a background thread which drive each of `roots` is on and
    /// whether it is attached, and wakes the host when the answer changes.
    /// Local and removable drives are polled every 3 s; known network mounts
    /// are polled every 30 s with free space refreshed every 5 min (or at once
    /// on reconnect). Returns a delay when the caller should schedule a
    /// follow-up wake (re-armed on every frame while roots exist, since
    /// `eframe` clears pending repaint timers on any earlier redraw).
    pub fn check(
        &mut self,
        wake: &crate::app::shell::host::Wake,
        roots: Vec<PathBuf>,
    ) -> Option<Duration> {
        let now = Instant::now();
        let prev = self.checked.lock().unwrap().clone();
        let probes = self.probes.lock().unwrap().clone();
        match plan_check(&roots, &prev, &probes, self.last, now) {
            CheckPlan::Idle => None,
            CheckPlan::WaitUntil(wake_at) => Some(wake_at.saturating_duration_since(now)),
            CheckPlan::Run { next_interval } => {
                self.last = Some(now);
                let wake = wake.clone();
                let wake_on_locality = wake.clone();
                let checked_shared = self.checked.clone();
                let probes_shared = self.probes.clone();
                let file = self.file.clone();
                spawn_volume_check(
                    &self.checked,
                    &self.busy,
                    move || wake(),
                    move || {
                        // Re-read the latest committed state once `busy` grants
                        // exclusive writer access so a check that just finished
                        // cannot be overwritten by a stale pre-swap snapshot.
                        let prev = checked_shared.lock().unwrap().clone();
                        let mut probes = probes_shared.lock().unwrap().clone();
                        let prev_ahead = ahead_locality_of(&prev, &probes);
                        let checked = survey_with_cache(
                            &roots,
                            &prev,
                            &mut probes,
                            Instant::now,
                            crate::platform::volume::locate,
                            crate::platform::volume::is_mounted,
                            crate::platform::volume::space,
                            crate::platform::volume::is_local,
                        );
                        if checked.seen != prev.seen
                            && let Some(file) = file
                            && let Err(e) = save(&file, &checked.seen)
                        {
                            log::warn!(
                                "Could not keep the folders' drives in {}: {e}",
                                file.display()
                            );
                        }
                        let next_ahead = ahead_locality_of(&checked, &probes);
                        *probes_shared.lock().unwrap() = probes;
                        // When only locality changed (`checked == prev`),
                        // `spawn_volume_check` will not invoke `changed`, so
                        // wake here after both `checked` and `probes` match.
                        if checked == prev && next_ahead != prev_ahead {
                            wake_on_locality();
                        }
                        checked
                    },
                );
                Some(next_interval)
            }
        }
    }
    /// The last check's result.
    pub fn snapshot(&self) -> Checked {
        self.checked.lock().unwrap().clone()
    }
    /// The drive each of `roots` is on: as last found, else as its path says.
    pub fn drives<'a>(&self, roots: impl Iterator<Item = &'a Path>) -> Vec<Volume> {
        let checked = self.checked.lock().unwrap();
        roots.map(|root| drive_of(&checked.seen, root)).collect()
    }
    /// Cached mount and root locality snapshot for ahead pre-rendering, built
    /// from cached background probe results alone (never touches the
    /// filesystem).
    pub(crate) fn ahead_locality(&self) -> AheadLocality {
        let checked = self.checked.lock().unwrap();
        let probes = self.probes.lock().unwrap();
        ahead_locality_of(&checked, &probes)
    }
    /// Waits for a running check to finish.
    #[cfg(any(test, feature = "test-support"))]
    pub fn wait(&self) {
        let started = Instant::now();
        while self.busy.load(Ordering::Acquire) {
            assert!(started.elapsed() < Duration::from_secs(10), "a stuck check");
            std::thread::yield_now();
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_seen(&self, seen: Seen) {
        self.checked.lock().unwrap().seen = seen;
    }
}
/// Builds an [`AheadLocality`] snapshot from already-locked `checked` and
/// `probes` without touching the filesystem.
fn ahead_locality_of(checked: &Checked, probes: &ProbeCache) -> AheadLocality {
    let mut roots: Vec<(PathBuf, bool)> = checked
        .seen
        .iter()
        .filter_map(|(root, volume)| {
            checked.online.contains_key(volume).then(|| {
                probes
                    .volumes
                    .get(volume)
                    .map(|probe| (crate::platform::volume::plain(root), probe.local))
            })?
        })
        .collect();
    roots.sort();
    roots.dedup();
    let mut attached_mounts: Vec<(PathBuf, bool)> = probes
        .volumes
        .iter()
        .filter_map(|(volume, probe)| {
            let on = checked.online.get(volume).is_some_and(|(on, _)| *on);
            let mount = volume.mount.as_ref()?;
            on.then(|| (crate::platform::volume::plain(mount), probe.local))
        })
        .collect();
    attached_mounts.sort();
    attached_mounts.dedup();
    AheadLocality {
        roots,
        attached_mounts,
    }
}

/// Cached root and attached-mount locality snapshot used by `request_ahead` to
/// skip off-screen pre-rendering on known non-local mounts without touching
/// the filesystem.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct AheadLocality {
    /// Active catalog roots with cached volume locality (`(plain_root, local)`),
    /// kept sorted and deduplicated for deterministic equality.
    roots: Vec<(PathBuf, bool)>,
    /// Currently attached mounts with cached locality (`(plain_mount, local)`),
    /// kept sorted and deduplicated. Detached mounts are omitted so a stale
    /// remote prefix cannot suppress a new local folder created at the same
    /// path, while photos on a detached non-local root remain excluded via
    /// `roots`.
    attached_mounts: Vec<(PathBuf, bool)>,
}

impl AheadLocality {
    /// Whether `path` may be pre-rendered ahead of scrolling.
    ///
    /// Uses the longest matching path across active roots and currently
    /// attached mounts (breaking equal-depth ties in favor of a known root), so
    /// a nested local mount under an SMB share stays eligible for ahead
    /// rendering while photos on a detached non-local root stay excluded. Paths
    /// whose locality is unknown return `true` so the edit worker classifies
    /// them on demand.
    pub(crate) fn allows_ahead(&self, path: &Path) -> bool {
        if self.roots.is_empty() && self.attached_mounts.is_empty() {
            return true;
        }
        let plain = crate::platform::volume::plain(path);
        let best_root = self
            .roots
            .iter()
            .filter(|(root, _)| plain.starts_with(root))
            .max_by_key(|(root, _)| root.components().count())
            .map(|(root, local)| (root.components().count(), true, *local));
        let best_mount = self
            .attached_mounts
            .iter()
            .filter(|(mount, _)| plain.starts_with(mount))
            .max_by_key(|(mount, _)| mount.components().count())
            .map(|(mount, local)| (mount.components().count(), false, *local));
        match (best_root, best_mount) {
            (Some(r), Some(m)) => {
                if (r.0, r.1) >= (m.0, m.1) {
                    r.2
                } else {
                    m.2
                }
            }
            (Some(r), None) => r.2,
            (None, Some(m)) => m.2,
            (None, None) => true,
        }
    }
}

/// Decision returned by [`plan_check`] for [`Volumes::check`].
#[derive(Debug, PartialEq, Eq)]
enum CheckPlan {
    Idle,
    WaitUntil(Instant),
    Run { next_interval: Duration },
}

/// The cached volume associated with `root` for polling cadence: its recorded
/// [`Checked::seen`] drive, or—if `root` was already probed and missing—the
/// path-inferred drive when that mount is already tracked.
fn tracked_volume(prev: &Checked, probes: &ProbeCache, root: &Path) -> Option<Volume> {
    if let Some(vol) = prev.seen.get(root) {
        return Some(vol.clone());
    }
    if probes.probed_roots.contains(root) {
        let by_path = crate::platform::volume::volume_of(root);
        if by_path.mount.is_some() && prev.online.contains_key(&by_path) {
            return Some(by_path);
        }
    }
    None
}

/// Decides whether [`Volumes::check`] should start a background survey now,
/// arm a follow-up wake for the next due check, or stay idle (empty roots).
fn plan_check(
    roots: &[PathBuf],
    prev: &Checked,
    probes: &ProbeCache,
    last: Option<Instant>,
    now: Instant,
) -> CheckPlan {
    if roots.is_empty() {
        if last.is_none() || !prev.online.is_empty() {
            return CheckPlan::Run {
                next_interval: LOCAL_POLL_INTERVAL,
            };
        }
        return CheckPlan::Idle;
    }
    let mut earliest_due: Option<Instant> = None;
    let mut all_known_remote = true;
    for root in roots {
        let due_at = match tracked_volume(prev, probes, root)
            .filter(|vol| prev.online.contains_key(vol))
            .and_then(|vol| probes.volumes.get(&vol))
        {
            Some(probe) => {
                if probe.local {
                    all_known_remote = false;
                    probe.last_checked + LOCAL_POLL_INTERVAL
                } else {
                    probe.last_checked + REMOTE_POLL_INTERVAL
                }
            }
            None => {
                all_known_remote = false;
                now
            }
        };
        earliest_due = Some(match earliest_due {
            Some(current) => current.min(due_at),
            None => due_at,
        });
    }
    let due_at = earliest_due.unwrap_or(now);
    let floor = last.map(|t| t + LOCAL_POLL_INTERVAL);
    if let Some(floor) = floor
        && now < floor
    {
        return CheckPlan::WaitUntil(due_at.max(floor));
    }
    if now >= due_at {
        CheckPlan::Run {
            next_interval: if all_known_remote {
                REMOTE_POLL_INTERVAL
            } else {
                LOCAL_POLL_INTERVAL
            },
        }
    } else {
        CheckPlan::WaitUntil(due_at)
    }
}

/// `root`'s drive: as last found, else as its path says.
fn drive_of(seen: &Seen, root: &Path) -> Volume {
    seen.get(root)
        .cloned()
        .unwrap_or_else(|| crate::platform::volume::volume_of(root))
}
/// Finds which drive each of `roots` is on (`locate`, `None` for one not
/// there) and whether each drive is attached (`mounted`) with its free
/// space, given the drives they were on before (`seen`). A root not found
/// keeps the drive it was on; so does one found where its drive, detached,
/// was mounted, as the empty folder left there is not the disk. A drive
/// known by its [`Volume::id`] is attached only while that disk is the one
/// at its mount, not another given its drive letter (#891).
pub fn survey(
    roots: &[PathBuf],
    seen: &Seen,
    locate: impl Fn(&Path) -> Option<Volume>,
    mounted: impl Fn(&Path) -> bool,
    space: impl Fn(&Path) -> Option<(u64, u64)>,
) -> Checked {
    let prev = Checked {
        seen: seen.clone(),
        online: HashMap::new(),
    };
    let mut probes = ProbeCache::default();
    let now = Instant::now();
    survey_with_cache(
        roots,
        &prev,
        &mut probes,
        || now,
        locate,
        mounted,
        space,
        |_| Some(true),
    )
}

/// Like [`survey`], reusing cached state for known network/non-local volumes
/// between [`REMOTE_POLL_INTERVAL`] checks and throttling their free-space
/// queries to [`REMOTE_SPACE_INTERVAL`] while they stay online.
#[allow(clippy::too_many_arguments)]
fn survey_with_cache(
    roots: &[PathBuf],
    prev: &Checked,
    probes: &mut ProbeCache,
    now: impl Fn() -> Instant,
    locate: impl Fn(&Path) -> Option<Volume>,
    mounted: impl Fn(&Path) -> bool,
    space: impl Fn(&Path) -> Option<(u64, u64)>,
    is_local: impl Fn(&Path) -> Option<bool>,
) -> Checked {
    let started = now();
    let is_fresh_remote = |probes: &ProbeCache, volume: &Volume| -> bool {
        prev.online.contains_key(volume)
            && probes.volumes.get(volume).is_some_and(|p| {
                !p.local && started.saturating_duration_since(p.last_checked) < REMOTE_POLL_INTERVAL
            })
    };

    let mut attached: HashMap<PathBuf, bool> = HashMap::new();
    let is_attached = |attached: &mut HashMap<PathBuf, bool>, mount: &Path| {
        *attached
            .entry(mount.to_path_buf())
            .or_insert_with(|| mounted(mount))
    };
    let mut seen = prev.seen.clone();
    // The drives found this time, by the roots found on them.
    let mut located: Vec<Volume> = Vec::new();
    for root in roots {
        if tracked_volume(prev, probes, root).is_some_and(|v| is_fresh_remote(probes, &v)) {
            continue;
        }
        probes.probed_roots.insert(root.clone());
        let Some(found) = locate(root) else {
            continue;
        };
        located.push(found.clone());
        // A root was just found on it: attached, though its folder may be
        // on its parent's device (a GVFS share, a bind mount).
        if let Some(mount) = &found.mount {
            attached.insert(mount.clone(), true);
        }
        // The folder a detached drive was mounted at is on the drive the
        // root is found on now: the root is that folder or inside it. (By
        // the drive rather than the path, which may name it through a link,
        // as /tmp is /private/tmp on macOS.)
        let left_behind = seen
            .get(root)
            .and_then(|v| v.mount.clone())
            .is_some_and(|m| {
                found.mount.as_ref() != Some(&m)
                    && !is_attached(&mut attached, &m)
                    && locate(&m).as_ref() == Some(&found)
            });
        if !left_behind {
            seen.insert(root.clone(), found);
        }
    }
    // A disk known by its id is as it is found now for every root kept on
    // it, those not found too: renamed, it stays one drive.
    for kept in seen.values_mut() {
        if let Some(now) = located
            .iter()
            .find(|f| f.id.is_some() && f.id == kept.id && f.mount == kept.mount)
        {
            kept.clone_from(now);
        }
    }
    // The disk at each mount, for the drives known by theirs.
    let mut there: HashMap<PathBuf, Option<String>> = HashMap::new();
    let mut online = HashMap::new();
    for root in roots {
        let volume = drive_of(&seen, root);
        if online.contains_key(&volume) {
            continue;
        }
        // Skip carry-forward if a newly added root just located this volume in
        // this pass (e.g. a freshly reconnected share), so it flips online now.
        if !located.contains(&volume)
            && is_fresh_remote(probes, &volume)
            && let Some(&cached) = prev.online.get(&volume)
        {
            online.insert(volume, cached);
            continue;
        }
        let on = match &volume.mount {
            None => true,
            Some(mount) => {
                is_attached(&mut attached, mount)
                    && (volume.id.is_none()
                        || *there
                            .entry(mount.clone())
                            .or_insert_with(|| locate(mount).and_then(|v| v.id))
                            == volume.id)
            }
        };
        let prev_state = prev.online.get(&volume).copied();
        let was_online = prev_state.is_some_and(|(was_on, _)| was_on);
        let prev_probe = probes.volumes.get(&volume).copied();
        let local = match &volume.mount {
            None => true,
            Some(mount) if on => {
                is_local(mount).unwrap_or_else(|| prev_probe.is_none_or(|p| p.local))
            }
            Some(_) => prev_probe.is_none_or(|p| p.local),
        };
        let mount = volume.mount.as_deref().unwrap_or(Path::new("/"));
        let (free, last_space) = if !on {
            (None, None)
        } else if !local
            && was_online
            && prev_probe.is_some_and(|p| !p.local)
            && let Some(prev_space_at) = prev_probe.and_then(|p| p.last_space)
            && started.saturating_duration_since(prev_space_at) < REMOTE_SPACE_INTERVAL
        {
            (prev_state.and_then(|(_, free)| free), Some(prev_space_at))
        } else {
            let measured = space(mount);
            (measured, Some(now()))
        };
        probes.volumes.insert(
            volume.clone(),
            VolumeProbe {
                local,
                last_checked: now(),
                last_space,
            },
        );
        online.insert(volume, (on, free));
    }
    probes
        .volumes
        .retain(|v, _| online.contains_key(v) || seen.values().any(|s| s == v));
    probes.probed_roots.retain(|r| roots.contains(r));
    Checked { seen, online }
}
/// Runs `job` on a background thread into `shared`, calling `changed` when the
/// result differs, unless the previous check is still running: probing a stalled
/// mount can hang, and new threads would pile up behind it. Returns whether a check
/// started.
pub fn spawn_volume_check<T: PartialEq + Send + 'static>(
    shared: &Arc<Mutex<T>>,
    busy: &Arc<AtomicBool>,
    changed: impl FnOnce() + Send + 'static,
    job: impl FnOnce() -> T + Send + 'static,
) -> bool {
    if busy.swap(true, Ordering::Acquire) {
        return false;
    }
    /// Clears the flag however the check ends.
    struct Done(Arc<AtomicBool>);
    impl Drop for Done {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }
    let done = Done(busy.clone());
    let shared = shared.clone();
    std::thread::Builder::new()
        .name("volume-probe".into())
        .spawn(move || {
            let _done = done;
            let state = job();
            let mut shared = shared.lock().unwrap();
            if *shared != state {
                *shared = state;
                changed();
            }
        })
        .is_ok()
}
/// Where folders moved onto drive `volume`'s row go, beside its root
/// folders, given where those roots are (`roots`): the folder they are all
/// in, or, where they are in several, the deepest folder holding them all;
/// never above the drive's top (a root at the top of the drive is the whole
/// drive, and nothing goes beside it), nor the top of the startup disk or
/// of Windows' system drive, nor a folder right in that top, such as
/// `Users`.
/// `None` when there is no such folder.
pub fn beside_roots(volume: &Volume, roots: &[PathBuf]) -> Option<PathBuf> {
    // Windows keeps a root folder canonical (`\\?\D:\Photos`) but names its
    // drive without that prefix (`D:\`), so both are compared in the plain
    // form.
    let roots: Vec<PathBuf> = roots
        .iter()
        .map(|r| crate::platform::volume::plain(r))
        .collect();
    let mut parents = roots.iter().filter_map(|r| r.parent());
    let first = parents.next()?.to_path_buf();
    let common = parents.try_fold(first, |common, p| {
        let mut c = common.as_path();
        while !p.starts_with(c) {
            c = c.parent()?;
        }
        Some(c.to_path_buf())
    })?;
    let system = crate::platform::volume::system_drive();
    let fits = fits_on(volume.mount.as_deref(), &common, system.as_deref());
    // A root that is that folder, or holds it, would have it inside.
    let inside_a_root = roots.iter().any(|r| common.starts_with(r));
    (fits && !inside_a_root).then_some(common)
}

/// Whether folder `common` can take folders beside root folders on the
/// drive mounted at `mount` (`None` for the startup disk), where `system`
/// names Windows' system drive (`C:`).
fn fits_on(mount: Option<&Path>, common: &Path, system: Option<&str>) -> bool {
    // A drive letter is one drive in either case, with or without its `\`.
    let plain = |p: &str| p.trim_end_matches(['\\', '/']).to_ascii_lowercase();
    let is_system = |mount: &Path| {
        system.is_some_and(|system| plain(&mount.to_string_lossy()) == plain(system))
    };
    match mount {
        // The startup disk's top holds the system, not photos, and so does
        // Windows' system drive's: two folders down at least, as
        // `/Users/me` or `C:\Users\me`.
        Some(mount) if is_system(mount) => common
            .strip_prefix(mount)
            .is_ok_and(|below| below.components().count() >= 2),
        Some(mount) => common.starts_with(mount),
        None => common.parent().is_some_and(|up| up.parent().is_some()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drive(name: &str, mount: &str) -> Volume {
        Volume {
            name: name.into(),
            mount: Some(mount.into()),
            id: None,
        }
    }
    /// A disk known by its serial number, as a local Windows drive is.
    fn disk(name: &str, mount: &str, id: &str) -> Volume {
        Volume {
            id: Some(id.into()),
            ..drive(name, mount)
        }
    }
    fn startup() -> Volume {
        Volume {
            name: "Macintosh HD".into(),
            mount: None,
            id: None,
        }
    }
    /// The free space each mount reports, for a check that reads it.
    fn space(mount: &Path) -> Option<(u64, u64)> {
        match mount.to_str()? {
            "/" => Some((87, 1000)),
            "/tmp/rmk590-mnt" => Some((40, 50)),
            _ => None,
        }
    }

    /// Roots in no folder together have nowhere beside them to go: not the
    /// top of the first one's drive.
    #[test]
    fn roots_with_nothing_holding_them_all_have_no_folder_beside_them() {
        let p = PathBuf::from;
        // A relative path shares no folder with an absolute one anywhere.
        assert_eq!(
            beside_roots(&drive("Top", "/"), &[p("/a/x"), p("b/y")]),
            None
        );
        #[cfg(windows)]
        assert_eq!(
            beside_roots(
                &drive("Images (D:)", r"D:\"),
                &[p(r"D:\Photos\2023"), p(r"E:\Photos\2024")]
            ),
            None
        );
    }

    /// Windows' system drive is the startup disk there: what goes beside
    /// root folders on it goes two folders down at least, never into its
    /// top or `Users`.
    #[test]
    fn the_system_drive_takes_folders_only_two_folders_down() {
        let fits = |mount: &str, common: &str| {
            fits_on(Some(Path::new(mount)), Path::new(common), Some("/C"))
        };
        assert!(!fits("/C", "/C"));
        assert!(!fits("/C", "/C/Users"));
        assert!(fits("/C", "/C/Users/me"));
        assert!(fits("/C/", "/C/Users/me/Pictures"));
        // Another drive takes them anywhere on it.
        assert!(fits("/D", "/D"));
        assert!(fits("/D", "/D/Photos"));
        assert!(!fits("/D", "/C/Users/me"));
        // The letter is the same drive in either case.
        assert!(!fits_on(
            Some(Path::new("/c")),
            Path::new("/c/Photos"),
            Some("/C")
        ));
    }

    /// A drive mounted outside /Volumes holds its folders, with its own free
    /// space; a folder of the startup disk stays there.
    #[test]
    fn a_root_is_on_the_drive_it_is_found_on() {
        let card = PathBuf::from("/tmp/rmk590-mnt/card");
        let pictures = PathBuf::from("/Users/me/Pictures");
        let checked = survey(
            &[card.clone(), pictures.clone()],
            &Seen::new(),
            |root| {
                Some(if root == card {
                    drive("RMK590", "/tmp/rmk590-mnt")
                } else {
                    startup()
                })
            },
            |_| true,
            space,
        );
        assert_eq!(checked.seen[&card], drive("RMK590", "/tmp/rmk590-mnt"));
        assert_eq!(checked.seen[&pictures], startup());
        assert_eq!(
            checked.online,
            HashMap::from([
                (drive("RMK590", "/tmp/rmk590-mnt"), (true, Some((40, 50)))),
                (startup(), (true, Some((87, 1000)))),
            ])
        );
    }

    /// A drive a root was just found on is attached, though its folder is
    /// on its parent's device: a GVFS share inside the one FUSE mount, a
    /// bind mount.
    #[test]
    fn a_drive_a_root_is_found_on_is_attached() {
        let share = PathBuf::from("/run/user/1000/gvfs/smb-share:server=nas,share=photos");
        let root = share.join("2024");
        let photos = drive("photos", share.to_str().unwrap());
        let checked = survey(
            std::slice::from_ref(&root),
            &Seen::new(),
            |_| Some(photos.clone()),
            |_| false,
            |_| Some((1, 2)),
        );
        assert_eq!(checked.online[&photos], (true, Some((1, 2))));
    }

    /// A root that can't be found stays on the drive it was last seen on,
    /// offline; one never seen goes by its path, as before.
    #[test]
    fn an_offline_root_keeps_its_drive() {
        let card = PathBuf::from("/tmp/rmk590-mnt/card");
        let usb = PathBuf::from("/Volumes/USB/photos");
        let seen = Seen::from([(card.clone(), drive("RMK590", "/tmp/rmk590-mnt"))]);
        let checked = survey(&[card, usb.clone()], &seen, |_| None, |_| false, space);
        assert_eq!(checked.seen, seen);
        assert_eq!(
            checked.online[&drive("RMK590", "/tmp/rmk590-mnt")],
            (false, None)
        );
        assert!(!checked.seen.contains_key(&usb));
        let by_path = crate::platform::volume::volume_of(&usb);
        let expected = if by_path.mount.is_some() {
            (false, None)
        } else {
            (true, space(Path::new("/")))
        };
        assert_eq!(checked.online[&by_path], expected);
    }

    /// The empty folder a detached drive leaves where it was mounted is not
    /// the drive: a root found there on the startup disk keeps its drive
    /// until a drive is mounted there again; a root moved elsewhere follows.
    #[test]
    fn a_left_mount_point_is_not_the_drive() {
        let card = PathBuf::from("/tmp/rmk590-mnt");
        let seen = Seen::from([(card.clone(), drive("RMK590", "/tmp/rmk590-mnt"))]);
        let detached = survey(
            std::slice::from_ref(&card),
            &seen,
            |_| Some(startup()),
            |_| false,
            space,
        );
        assert_eq!(detached.seen, seen);
        assert_eq!(
            detached.online[&drive("RMK590", "/tmp/rmk590-mnt")],
            (false, None)
        );
        // Named through a link, as /tmp is /private/tmp.
        let linked = Seen::from([(card.clone(), drive("RMK590", "/private/tmp/rmk590-mnt"))]);
        let detached = survey(
            std::slice::from_ref(&card),
            &linked,
            |_| Some(startup()),
            |_| false,
            space,
        );
        assert_eq!(detached.seen, linked);
        // Another drive mounted there is that drive.
        let other = drive("OTHER", "/tmp/rmk590-mnt");
        let replaced = survey(
            std::slice::from_ref(&card),
            &seen,
            |_| Some(other.clone()),
            |_| true,
            space,
        );
        assert_eq!(replaced.seen[&card], other);
        // A root whose drive's mount point is gone follows what it's on.
        let mut moved = seen;
        moved.insert(card.clone(), drive("RMK590", "/elsewhere"));
        let locate = |p: &Path| (p == card).then(startup);
        let followed = survey(
            std::slice::from_ref(&card),
            &moved,
            locate,
            |_| false,
            space,
        );
        assert_eq!(followed.seen[&card], startup());
    }

    /// The drives found are kept across launches, and a file from a release
    /// that kept none, or that doesn't read, keeps none.
    #[test]
    fn the_drives_found_survive_a_restart() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("drives.json");
        assert!(load(&file).is_empty());
        let seen = Seen::from([
            (
                PathBuf::from("/tmp/rmk590-mnt/card"),
                drive("RMK590", "/tmp/rmk590-mnt"),
            ),
            (PathBuf::from("/Users/me/Pictures"), startup()),
        ]);
        save(&file, &seen)?;
        assert_eq!(load(&file), seen);
        std::fs::write(&file, b"{\"roots\": 7}")?;
        assert!(load(&file).is_empty());
        Ok(())
    }
    /// Two disks given one drive letter are two drives (#891): a root of
    /// the disk detached stays on it, offline, while the other disk's roots
    /// are on that one, attached; and it is attached again only once it is
    /// the disk at that letter, which the other's leaving doesn't make it.
    #[test]
    fn a_disk_at_another_disks_drive_letter_is_another_drive() {
        let (first, second) = (PathBuf::from("F:/Holiday"), PathBuf::from("F:/Wedding"));
        let a = disk("Holiday (F:)", "F:/", "1111-1111");
        let b = disk("Wedding (F:)", "F:/", "2222-2222");
        let roots = [first.clone(), second.clone()];
        let at = |disk: &Volume, folders: &[&PathBuf]| {
            let (disk, folders) = (
                disk.clone(),
                folders.iter().map(|f| (*f).clone()).collect::<Vec<_>>(),
            );
            move |p: &Path| {
                (p == Path::new("F:/") || folders.iter().any(|f| f == p)).then(|| disk.clone())
            }
        };
        let seen = Seen::from([(first.clone(), a.clone())]);
        let swapped = survey(
            &roots,
            &seen,
            at(&b, &[&second]),
            |_| true,
            |_| Some((1, 2)),
        );
        assert_eq!(swapped.seen[&first], a);
        assert_eq!(swapped.seen[&second], b);
        assert_eq!(swapped.online[&a], (false, None));
        assert_eq!(swapped.online[&b], (true, Some((1, 2))));
        // Back again, it is attached and the other offline.
        let back = survey(&roots, &swapped.seen, at(&a, &[&first]), |_| true, |_| None);
        assert_eq!(back.seen, swapped.seen);
        assert_eq!(back.online[&a], (true, None));
        assert_eq!(back.online[&b], (false, None));
        // Neither at the letter: both offline, still apart.
        let gone = survey(&roots, &back.seen, |_| None, |_| false, |_| None);
        assert_eq!(gone.seen, swapped.seen);
        assert_eq!(
            gone.online,
            HashMap::from([(a, (false, None)), (b, (false, None))])
        );
    }
    /// A disk renamed is one drive: a root of it that can't be found (its
    /// folder renamed meanwhile) takes the name the disk is found by now,
    /// beside the roots found on it, rather than show as a drive of its own.
    #[test]
    fn a_disk_renamed_is_one_drive() {
        let (found, missing) = (PathBuf::from("F:/Holiday"), PathBuf::from("F:/Gone"));
        let old = disk("Old (F:)", "F:/", "1111-1111");
        let new = disk("New (F:)", "F:/", "1111-1111");
        let seen = Seen::from([(found.clone(), old.clone()), (missing.clone(), old)]);
        let locate = |p: &Path| (p != missing).then(|| new.clone());
        let checked = survey(
            &[found.clone(), missing.clone()],
            &seen,
            locate,
            |_| true,
            |_| None,
        );
        assert_eq!(checked.seen[&found], new);
        assert_eq!(checked.seen[&missing], new);
        assert_eq!(checked.online, HashMap::from([(new.clone(), (true, None))]));
    }
    /// A drive an earlier release kept has no id, and is known by its mount
    /// as it was: attached while any disk is mounted there. Once a root is
    /// found on it, it is the disk found, and is kept as that one.
    #[test]
    fn a_drive_kept_without_its_id_is_known_by_its_mount() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("drives.json");
        let (root, other) = (PathBuf::from("F:/Holiday"), PathBuf::from("F:/Wedding"));
        // As 0.4.11 and earlier wrote it.
        std::fs::write(
            &file,
            br#"{"roots": {"F:/Holiday": {"name": "F:", "mount": "F:/"}}}"#,
        )?;
        let kept = load(&file);
        assert_eq!(kept[&root], drive("F:", "F:/"));
        let b = disk("Wedding (F:)", "F:/", "2222-2222");
        let locate = |p: &Path| (p != root).then(|| b.clone());
        let checked = survey(&[root.clone(), other], &kept, locate, |_| true, |_| None);
        assert_eq!(checked.online[&drive("F:", "F:/")], (true, None));
        assert_eq!(checked.online[&b], (true, None));
        // Found on its disk, the root is kept with that disk's id, which a
        // release that knows none reads past.
        let a = disk("Holiday (F:)", "F:/", "1111-1111");
        let found = survey(
            std::slice::from_ref(&root),
            &kept,
            |_| Some(a.clone()),
            |_| true,
            |_| None,
        );
        save(&file, &found.seen)?;
        assert_eq!(load(&file)[&root], a);
        assert!(std::fs::read_to_string(&file)?.contains(r#""id": "1111-1111""#));
        Ok(())
    }
    /// Two real disks swapped at one drive letter (#891): each a disk image
    /// holding one folder, attached in turn at the same letter by the
    /// Storage module's cmdlets (as an administrator). Each is found as its
    /// own drive, and only the one attached is online.
    #[test]
    #[cfg(windows)]
    #[ignore = "needs RAWMAKASE_TEST_VHDS: two .vhdx files, each a volume with a folder named as its label, and RAWMAKASE_TEST_LETTER"]
    fn two_disks_swapped_at_one_letter_are_two_drives() -> anyhow::Result<()> {
        let (Some(vhds), Some(letter)) = (
            std::env::var_os("RAWMAKASE_TEST_VHDS"),
            std::env::var("RAWMAKASE_TEST_LETTER").ok(),
        ) else {
            return Ok(());
        };
        let vhds: Vec<PathBuf> = std::env::split_paths(&vhds).collect();
        let powershell = |script: String| -> anyhow::Result<String> {
            let out = std::process::Command::new("powershell")
                .args(["-NoProfile", "-Command", &script])
                .output()?;
            anyhow::ensure!(out.status.success(), "{script}: {out:?}");
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        };
        let detach = |vhd: &Path| {
            powershell(format!(
                "Dismount-DiskImage -ImagePath '{}' | Out-Null",
                vhd.display()
            ))
        };
        let attach = |vhd: &Path| -> anyhow::Result<PathBuf> {
            let label = powershell(format!(
                "$d = Mount-DiskImage -ImagePath '{}' -NoDriveLetter -PassThru | Get-Disk; \
                 $p = $d | Get-Partition | Where-Object Type -ne Reserved | Select-Object -First 1; \
                 $p | Set-Partition -NewDriveLetter {letter}; \
                 Start-Sleep -Seconds 2; (Get-Volume -DriveLetter {letter}).FileSystemLabel",
                vhd.display()
            ))?;
            Ok(PathBuf::from(format!(r"{letter}:\{label}")))
        };
        for vhd in &vhds {
            let _ = detach(vhd);
        }
        let locate = crate::platform::volume::locate;
        let mounted = crate::platform::volume::is_mounted;
        let first = attach(&vhds[0])?;
        let a = locate(&first).expect("the first disk");
        let seen = survey(
            std::slice::from_ref(&first),
            &Seen::new(),
            locate,
            mounted,
            |_| None,
        )
        .seen;
        detach(&vhds[0])?;
        let second = attach(&vhds[1])?;
        let roots = [first.clone(), second.clone()];
        let swapped = survey(&roots, &seen, locate, mounted, |_| None);
        let b = swapped.seen[&second].clone();
        detach(&vhds[1])?;
        eprintln!("{a:?}\n{b:?}");
        assert_ne!(a.id, None);
        assert_ne!(a.id, b.id);
        assert_ne!(a.name, b.name);
        assert_eq!(a.mount, b.mount);
        assert_eq!(swapped.seen[&first], a);
        assert!(!swapped.online[&a].0);
        assert!(swapped.online[&b].0);
        let back = attach(&vhds[0])?;
        assert_eq!(back, first);
        let returned = survey(&roots, &swapped.seen, locate, mounted, |_| None);
        detach(&vhds[0])?;
        assert!(returned.online[&a].0);
        assert!(!returned.online[&b].0);
        Ok(())
    }
    /// A Windows drive an earlier release kept as `\\?\D:` is `D:`, as
    /// it is found now: a root offline keeps it, and another folder found
    /// on that drive is on the same drive (#678).
    #[test]
    #[cfg(windows)]
    fn a_windows_drive_kept_with_its_prefix_is_found_as_one() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("drives.json");
        let (offline, found) = (
            PathBuf::from(r"\\?\D:\Card"),
            PathBuf::from(r"D:\Elsewhere\Party"),
        );
        let old = Volume {
            name: r"\\?\D:".into(),
            mount: Some(r"\\?\D:\".into()),
            id: None,
        };
        save(&file, &Seen::from([(offline.clone(), old)]))?;
        let d = crate::platform::volume::volume_of(&found);
        let checked = survey(
            &[offline.clone(), found.clone()],
            &load(&file),
            |p| (p == found.as_path()).then(|| d.clone()),
            |_| true,
            |_| None,
        );
        assert_eq!(drive_of(&checked.seen, &offline), d);
        assert_eq!(drive_of(&checked.seen, &found), d);
        assert_eq!(checked.online.len(), 1);
        Ok(())
    }

    /// Local and removable drives keep their 3 s poll cadence so disk swaps
    /// (#891) and free-space updates stay prompt.
    #[test]
    fn local_and_removable_drives_poll_every_3_seconds_and_refresh_space() {
        use std::cell::Cell;

        let card = PathBuf::from("/Volumes/SDCard/DCIM");
        let vol = drive("SDCard", "/Volumes/SDCard");
        let t0 = Instant::now();
        let mut probes = ProbeCache::default();
        let locate_calls = Cell::new(0usize);
        let space_calls = Cell::new(0usize);

        let first = survey_with_cache(
            std::slice::from_ref(&card),
            &Checked::default(),
            &mut probes,
            || t0,
            |_| {
                locate_calls.set(locate_calls.get() + 1);
                Some(vol.clone())
            },
            |_| true,
            |_| {
                space_calls.set(space_calls.get() + 1);
                Some((50, 100))
            },
            |_| Some(true),
        );
        assert_eq!(locate_calls.get(), 1);
        assert_eq!(space_calls.get(), 1);
        assert_eq!(first.online[&vol], (true, Some((50, 100))));

        let second = survey_with_cache(
            std::slice::from_ref(&card),
            &first,
            &mut probes,
            || t0 + LOCAL_POLL_INTERVAL,
            |_| {
                locate_calls.set(locate_calls.get() + 1);
                Some(vol.clone())
            },
            |_| true,
            |_| {
                space_calls.set(space_calls.get() + 1);
                Some((45, 100))
            },
            |_| Some(true),
        );
        assert_eq!(locate_calls.get(), 2);
        assert_eq!(space_calls.get(), 2);
        assert_eq!(second.online[&vol], (true, Some((45, 100))));
    }

    /// Known network mounts skip locate/mounted/space probes between 30 s
    /// checks while local mounts in the same catalog still poll at 3 s, and
    /// remote free-space (`df -Pk`) refreshes only every 5 min while online.
    #[test]
    fn remote_mount_skips_probes_between_30s_ticks_and_throttles_space_to_5_minutes() {
        use std::cell::Cell;

        let local_root = PathBuf::from("/Users/me/Pictures");
        let nas_root = PathBuf::from("/Volumes/Synology/Photos");
        let roots = [local_root, nas_root.clone()];
        let nas = drive("Synology", "/Volumes/Synology");
        let t0 = Instant::now();
        let mut probes = ProbeCache::default();

        let nas_locate = Cell::new(0usize);
        let nas_mounted = Cell::new(0usize);
        let nas_space = Cell::new(0usize);
        let nas_locality = Cell::new(0usize);
        let local_locate = Cell::new(0usize);
        let nas_free = Cell::new((500u64, 1000u64));

        let run = |at: Instant, prev: &Checked, probes: &mut ProbeCache| {
            survey_with_cache(
                &roots,
                prev,
                probes,
                || at,
                |p| {
                    if p == nas_root {
                        nas_locate.set(nas_locate.get() + 1);
                        Some(nas.clone())
                    } else {
                        local_locate.set(local_locate.get() + 1);
                        Some(startup())
                    }
                },
                |m| {
                    if m == Path::new("/Volumes/Synology") {
                        nas_mounted.set(nas_mounted.get() + 1);
                    }
                    true
                },
                |m| {
                    if m == Path::new("/Volumes/Synology") {
                        nas_space.set(nas_space.get() + 1);
                        Some(nas_free.get())
                    } else {
                        Some((80, 1000))
                    }
                },
                |m| {
                    if m == Path::new("/Volumes/Synology") {
                        nas_locality.set(nas_locality.get() + 1);
                        Some(false)
                    } else {
                        Some(true)
                    }
                },
            )
        };

        // Initial survey at t = 0 probes both volumes once.
        let s0 = run(t0, &Checked::default(), &mut probes);
        assert_eq!(nas_locate.get(), 1);
        assert_eq!(nas_space.get(), 1);
        assert_eq!(nas_locality.get(), 1);
        assert_eq!(local_locate.get(), 1);
        assert_eq!(s0.online[&nas], (true, Some((500, 1000))));

        // At t = 3 s and t = 15 s: local polls again, remote is untouched.
        let s1 = run(t0 + Duration::from_secs(3), &s0, &mut probes);
        let s2 = run(t0 + Duration::from_secs(15), &s1, &mut probes);
        assert_eq!(local_locate.get(), 3);
        assert_eq!(nas_locate.get(), 1);
        assert_eq!(nas_mounted.get(), 0);
        assert_eq!(nas_space.get(), 1);
        assert_eq!(nas_locality.get(), 1);
        assert_eq!(s2.online[&nas], (true, Some((500, 1000))));

        // At t = 30 s: remote mount status and locality are re-checked, while
        // free space (`df -Pk`) stays cached.
        nas_free.set((420, 1000));
        let s3 = run(t0 + REMOTE_POLL_INTERVAL, &s2, &mut probes);
        assert_eq!(nas_locate.get(), 2);
        assert_eq!(nas_space.get(), 1);
        assert_eq!(nas_locality.get(), 2);
        assert_eq!(s3.online[&nas], (true, Some((500, 1000))));

        // At t = 300 s (5 min): remote free space refreshes.
        let s4 = run(t0 + REMOTE_SPACE_INTERVAL, &s3, &mut probes);
        assert_eq!(nas_locate.get(), 3);
        assert_eq!(nas_space.get(), 2);
        assert_eq!(s4.online[&nas], (true, Some((420, 1000))));
    }

    /// If a mount point switches between remote and local between due checks
    /// (e.g. an SMB share replaced by a removable drive at the same mount path),
    /// locality revalidates and free space refreshes immediately.
    #[test]
    fn replacement_mount_changing_locality_invalidates_space_cache() {
        use std::cell::Cell;

        let root = PathBuf::from("/Volumes/Photos/2026");
        let vol = drive("Photos", "/Volumes/Photos");
        let t0 = Instant::now();
        let mut probes = ProbeCache::default();
        let local_now = Cell::new(Some(false));
        let free_now = Cell::new((500u64, 1000u64));
        let space_calls = Cell::new(0usize);

        let run = |at: Instant, prev: &Checked, probes: &mut ProbeCache| {
            survey_with_cache(
                std::slice::from_ref(&root),
                prev,
                probes,
                || at,
                |_| Some(vol.clone()),
                |_| true,
                |_| {
                    space_calls.set(space_calls.get() + 1);
                    Some(free_now.get())
                },
                |_| local_now.get(),
            )
        };

        let s0 = run(t0, &Checked::default(), &mut probes);
        assert_eq!(s0.online[&vol], (true, Some((500, 1000))));
        assert_eq!(space_calls.get(), 1);

        // Transient locality probe error at t = 30 s preserves remote status
        // and does not bypass the 5-minute space throttle.
        local_now.set(None);
        let s_err = run(t0 + REMOTE_POLL_INTERVAL, &s0, &mut probes);
        assert_eq!(s_err.online[&vol], (true, Some((500, 1000))));
        assert_eq!(space_calls.get(), 1);
        assert!(!probes.volumes[&vol].local);

        // Replaced by a local removable drive at the same mount path by t = 60 s.
        local_now.set(Some(true));
        free_now.set((120, 256));
        let s1 = run(t0 + REMOTE_POLL_INTERVAL * 2, &s_err, &mut probes);
        assert_eq!(s1.online[&vol], (true, Some((120, 256))));
        assert_eq!(space_calls.get(), 2);
        assert!(probes.volumes[&vol].local);

        // Replaced back by a remote share by t = 63 s: invalidates local space cache too.
        local_now.set(Some(false));
        free_now.set((480, 1000));
        let s2 = run(
            t0 + REMOTE_POLL_INTERVAL * 2 + LOCAL_POLL_INTERVAL,
            &s1,
            &mut probes,
        );
        assert_eq!(s2.online[&vol], (true, Some((480, 1000))));
        assert_eq!(space_calls.get(), 3);
        assert!(!probes.volumes[&vol].local);
    }

    /// A remote mount that detaches stays on the 30 s cadence while offline
    /// (avoiding a 3 s storm against a flaky share) and refreshes free space
    /// immediately upon reattaching.
    #[test]
    fn remote_mount_detach_and_reattach_refreshes_space_immediately() {
        use std::cell::Cell;

        let nas_root = PathBuf::from("/Volumes/Synology/Photos");
        let nas = drive("Synology", "/Volumes/Synology");
        let t0 = Instant::now();
        let mut probes = ProbeCache::default();
        let attached = Cell::new(true);
        let locate_calls = Cell::new(0usize);
        let space_calls = Cell::new(0usize);
        let locality_calls = Cell::new(0usize);
        let free_bytes = Cell::new((500u64, 1000u64));

        let run = |at: Instant, prev: &Checked, probes: &mut ProbeCache| {
            survey_with_cache(
                std::slice::from_ref(&nas_root),
                prev,
                probes,
                || at,
                |_| {
                    locate_calls.set(locate_calls.get() + 1);
                    attached.get().then(|| nas.clone())
                },
                |_| attached.get(),
                |_| {
                    space_calls.set(space_calls.get() + 1);
                    Some(free_bytes.get())
                },
                |_| {
                    locality_calls.set(locality_calls.get() + 1);
                    Some(false)
                },
            )
        };

        let s0 = run(t0, &Checked::default(), &mut probes);
        assert_eq!(s0.online[&nas], (true, Some((500, 1000))));
        assert_eq!(space_calls.get(), 1);
        assert_eq!(locality_calls.get(), 1);

        // Detach: detected at t = 30 s.
        attached.set(false);
        let s1 = run(t0 + REMOTE_POLL_INTERVAL, &s0, &mut probes);
        assert_eq!(s1.online[&nas], (false, None));
        assert_eq!(locate_calls.get(), 2);
        assert_eq!(space_calls.get(), 1);

        // Still offline at t = 33 s: skipped because it stays on the 30 s cadence.
        let s2 = run(
            t0 + REMOTE_POLL_INTERVAL + LOCAL_POLL_INTERVAL,
            &s1,
            &mut probes,
        );
        assert_eq!(locate_calls.get(), 2);
        assert_eq!(s2.online[&nas], (false, None));

        // Reattach: detected at t = 60 s and space refreshes immediately (< 5 min).
        attached.set(true);
        free_bytes.set((480, 1000));
        let s3 = run(t0 + REMOTE_POLL_INTERVAL * 2, &s2, &mut probes);
        assert_eq!(locate_calls.get(), 3);
        assert_eq!(space_calls.get(), 2);
        assert_eq!(locality_calls.get(), 2);
        assert_eq!(s3.online[&nas], (true, Some((480, 1000))));
    }

    /// `plan_check` spaces remote-only wakes out to 30 s, re-arms the deadline
    /// on every frame while roots exist (since `eframe` clears timers on any
    /// earlier redraw), and wakes early or runs immediately when a new root is
    /// added.
    #[test]
    fn plan_check_schedules_30s_for_remote_only_and_wakes_early_for_new_root() {
        let nas_root = PathBuf::from("/Volumes/Synology/Photos");
        let local_root = PathBuf::from("/Users/me/Pictures");
        let nas = drive("Synology", "/Volumes/Synology");
        let t0 = Instant::now();

        // First call with cold state runs immediately with 3 s initial wake.
        assert_eq!(
            plan_check(
                std::slice::from_ref(&nas_root),
                &Checked::default(),
                &ProbeCache::default(),
                None,
                t0,
            ),
            CheckPlan::Run {
                next_interval: LOCAL_POLL_INTERVAL
            }
        );

        let checked = Checked {
            seen: Seen::from([(nas_root.clone(), nas.clone())]),
            online: HashMap::from([(nas.clone(), (true, Some((500, 1000))))]),
        };
        let probes = ProbeCache {
            volumes: HashMap::from([(
                nas,
                VolumeProbe {
                    local: false,
                    last_checked: t0,
                    last_space: Some(t0),
                },
            )]),
            probed_roots: HashSet::from([nas_root.clone()]),
        };

        // At t = 0.05 s (right after `wake()` redraw): still re-arms the 30 s
        // deadline so periodic polling never stalls after an early redraw.
        assert_eq!(
            plan_check(
                std::slice::from_ref(&nas_root),
                &checked,
                &probes,
                Some(t0),
                t0 + Duration::from_millis(50),
            ),
            CheckPlan::WaitUntil(t0 + REMOTE_POLL_INTERVAL)
        );

        // At t = 5 s (user interaction): still re-arms the 30 s deadline.
        assert_eq!(
            plan_check(
                std::slice::from_ref(&nas_root),
                &checked,
                &probes,
                Some(t0),
                t0 + Duration::from_secs(5),
            ),
            CheckPlan::WaitUntil(t0 + REMOTE_POLL_INTERVAL)
        );

        // At t = 30 s: due -> runs and schedules next check 30 s later.
        assert_eq!(
            plan_check(
                std::slice::from_ref(&nas_root),
                &checked,
                &probes,
                Some(t0),
                t0 + REMOTE_POLL_INTERVAL,
            ),
            CheckPlan::Run {
                next_interval: REMOTE_POLL_INTERVAL
            }
        );

        // New root added at t = 31 s (inside the 3 s floor after t = 30 s):
        // tightens the deadline down to t = 33 s.
        assert_eq!(
            plan_check(
                &[nas_root.clone(), local_root.clone()],
                &checked,
                &probes,
                Some(t0 + REMOTE_POLL_INTERVAL),
                t0 + REMOTE_POLL_INTERVAL + Duration::from_secs(1),
            ),
            CheckPlan::WaitUntil(t0 + REMOTE_POLL_INTERVAL + LOCAL_POLL_INTERVAL)
        );

        // New root added at t = 35 s (past the 3 s floor): runs immediately.
        assert_eq!(
            plan_check(
                &[nas_root, local_root],
                &checked,
                &probes,
                Some(t0 + REMOTE_POLL_INTERVAL),
                t0 + REMOTE_POLL_INTERVAL + Duration::from_secs(5),
            ),
            CheckPlan::Run {
                next_interval: LOCAL_POLL_INTERVAL
            }
        );

        // Empty catalog with no online volumes stays idle after initial check.
        assert_eq!(
            plan_check(
                &[],
                &Checked::default(),
                &ProbeCache::default(),
                Some(t0),
                t0 + LOCAL_POLL_INTERVAL,
            ),
            CheckPlan::Idle
        );
    }

    /// Adding a new root on a freshly reconnected remote mount immediately
    /// flips that volume online and refreshes free space instead of carrying
    /// forward the cached offline state until the 30 s timer expires.
    #[test]
    fn adding_root_on_reconnected_remote_mount_flips_online_immediately() {
        use std::cell::Cell;

        let existing = PathBuf::from("/mnt/nas/Photos");
        let added = PathBuf::from("/mnt/nas/NewShoot");
        let nas = drive("nas", "/mnt/nas");
        let t0 = Instant::now();
        let mut probes = ProbeCache::default();
        let attached = Cell::new(true);
        let space_calls = Cell::new(0usize);

        let s0 = survey_with_cache(
            std::slice::from_ref(&existing),
            &Checked::default(),
            &mut probes,
            || t0,
            |_| Some(nas.clone()),
            |_| true,
            |_| {
                space_calls.set(space_calls.get() + 1);
                Some((500, 1000))
            },
            |_| Some(false),
        );
        assert_eq!(s0.online[&nas], (true, Some((500, 1000))));

        // Goes offline at t = 30 s.
        attached.set(false);
        let s1 = survey_with_cache(
            std::slice::from_ref(&existing),
            &s0,
            &mut probes,
            || t0 + REMOTE_POLL_INTERVAL,
            |_| None,
            |_| false,
            |_| unreachable!("offline mount must not query space"),
            |_| Some(false),
        );
        assert_eq!(s1.online[&nas], (false, None));

        // Mount reconnects at t = 35 s and user adds `NewShoot` (within the 30 s
        // remote window): `NewShoot` locates `nas`, so `nas` flips online at once.
        attached.set(true);
        let s2 = survey_with_cache(
            &[existing, added.clone()],
            &s1,
            &mut probes,
            || t0 + REMOTE_POLL_INTERVAL + Duration::from_secs(5),
            |p| (p == added).then(|| nas.clone()),
            |_| attached.get(),
            |_| {
                space_calls.set(space_calls.get() + 1);
                Some((470, 1000))
            },
            |_| Some(false),
        );
        assert_eq!(s2.seen[&added], nas);
        assert_eq!(s2.online[&nas], (true, Some((470, 1000))));
        assert_eq!(space_calls.get(), 2);
    }

    /// A missing unseen root on an already-mounted remote volume inherits that
    /// volume's 30 s cadence after its initial probe instead of calling
    /// `locate` over SMB every 3 s forever.
    #[test]
    fn missing_unseen_root_on_remote_mount_inherits_30s_throttle() {
        use std::cell::Cell;

        let missing = PathBuf::from("/mnt/nas/MissingFolder");
        let nas = crate::platform::volume::volume_of(&missing);
        assert!(nas.mount.is_some());
        let t0 = Instant::now();
        let mut probes = ProbeCache::default();
        let locate_calls = Cell::new(0usize);

        let s0 = survey_with_cache(
            std::slice::from_ref(&missing),
            &Checked::default(),
            &mut probes,
            || t0,
            |_| {
                locate_calls.set(locate_calls.get() + 1);
                None
            },
            |_| true,
            |_| Some((500, 1000)),
            |_| Some(false),
        );
        assert!(!s0.seen.contains_key(&missing));
        assert_eq!(s0.online[&nas], (true, Some((500, 1000))));
        assert_eq!(locate_calls.get(), 1);

        // At t = 3 s: `plan_check` waits until t = 30 s, and a survey run
        // triggered by another local root skips `locate(missing)`.
        assert_eq!(
            plan_check(
                std::slice::from_ref(&missing),
                &s0,
                &probes,
                Some(t0),
                t0 + LOCAL_POLL_INTERVAL,
            ),
            CheckPlan::WaitUntil(t0 + REMOTE_POLL_INTERVAL)
        );
        let s1 = survey_with_cache(
            std::slice::from_ref(&missing),
            &s0,
            &mut probes,
            || t0 + LOCAL_POLL_INTERVAL,
            |_| {
                locate_calls.set(locate_calls.get() + 1);
                None
            },
            |_| true,
            |_| Some((500, 1000)),
            |_| Some(false),
        );
        assert_eq!(locate_calls.get(), 1);
        assert_eq!(s1.online[&nas], (true, Some((500, 1000))));

        // At t = 30 s: due again, so restored folders are picked up.
        assert_eq!(
            plan_check(
                std::slice::from_ref(&missing),
                &s1,
                &probes,
                Some(t0),
                t0 + REMOTE_POLL_INTERVAL,
            ),
            CheckPlan::Run {
                next_interval: REMOTE_POLL_INTERVAL
            }
        );
    }

    #[test]
    fn ahead_locality_uses_most_specific_mount_and_handles_offline_remote_shares() {
        let volumes = Volumes::default();
        let now = Instant::now();
        let nas = drive("NAS", "/mnt/nas");
        let nested_local = drive("LocalNested", "/mnt/nas/local");
        let detached_smb = drive("OldNAS", "/mnt/old_nas");
        let ssd = drive("SSD", "/Volumes/SSD");
        {
            let mut checked = volumes.checked.lock().unwrap();
            checked
                .seen
                .insert(PathBuf::from("/mnt/nas/shoot"), nas.clone());
            checked
                .seen
                .insert(PathBuf::from("/mnt/nas/local/edits"), nested_local.clone());
            checked
                .seen
                .insert(PathBuf::from("/mnt/old_nas/archive"), detached_smb.clone());
            checked
                .seen
                .insert(PathBuf::from("/Volumes/SSD/photos"), ssd.clone());
            checked.online.insert(nas.clone(), (true, None));
            checked.online.insert(nested_local.clone(), (true, None));
            checked.online.insert(detached_smb.clone(), (false, None));
            checked.online.insert(ssd.clone(), (true, None));

            let mut probes = volumes.probes.lock().unwrap();
            probes.volumes.insert(
                nas,
                VolumeProbe {
                    local: false,
                    last_checked: now,
                    last_space: Some(now),
                },
            );
            probes.volumes.insert(
                nested_local,
                VolumeProbe {
                    local: true,
                    last_checked: now,
                    last_space: Some(now),
                },
            );
            probes.volumes.insert(
                detached_smb,
                VolumeProbe {
                    local: false,
                    last_checked: now,
                    last_space: None,
                },
            );
            probes.volumes.insert(
                ssd,
                VolumeProbe {
                    local: true,
                    last_checked: now,
                    last_space: Some(now),
                },
            );
        }

        let locality = volumes.ahead_locality();
        // Attached SMB mount is skipped; local mount nested beneath it wins by
        // longest matching path.
        assert!(!locality.allows_ahead(Path::new("/mnt/nas/shoot/a.ARW")));
        assert!(!locality.allows_ahead(Path::new("/mnt/nas/other/b.ARW")));
        assert!(locality.allows_ahead(Path::new("/mnt/nas/local/edits/c.ARW")));
        assert!(locality.allows_ahead(Path::new("/mnt/nas/local/other/d.ARW")));
        // Detached non-local share still skips photos on its known root, while
        // a new local folder under the stale mount prefix is not suppressed.
        assert!(!locality.allows_ahead(Path::new("/mnt/old_nas/archive/e.ARW")));
        assert!(locality.allows_ahead(Path::new("/mnt/old_nas/new_local/f.ARW")));
        // Known local mount and unknown mounts stay allowed for the worker.
        assert!(locality.allows_ahead(Path::new("/Volumes/SSD/photos/g.ARW")));
        assert!(locality.allows_ahead(Path::new("/tmp/unknown/h.ARW")));
    }
}
