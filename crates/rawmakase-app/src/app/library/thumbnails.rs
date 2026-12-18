use crate::catalog::Photo;
use anyhow::Result;
use rawmakase_cancel::Cancel;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

/// Upper bound on concurrent directory listings for local volumes.
const LOCAL_SCAN_WORKERS: usize = 4;
/// Upper bound on concurrent directory listings for network/non-local volumes:
/// one sequential scanner avoids compounding SMB `readdir` contention against
/// interactive file opens and thumbnail reads.
const NETWORK_SCAN_WORKERS: usize = 1;
/// Brief interruptible pause between remote non-priority directories so
/// interactive SMB metadata requests (`stat`, `open`) do not queue behind a
/// solid wall of background directory listings.
pub(crate) const REMOTE_DIR_YIELD: Duration = Duration::from_millis(25);

/// Pause and cancellation gate for background remote non-priority directory
/// scans. Priority folders and local volumes never block on this gate.
pub(crate) struct ScanGate {
    state: Mutex<ScanGateState>,
    wake: Condvar,
}

#[derive(Default)]
struct ScanGateState {
    paused: bool,
    cancelled: bool,
}

impl ScanGate {
    pub(crate) fn new(paused: bool) -> Self {
        Self {
            state: Mutex::new(ScanGateState {
                paused,
                cancelled: false,
            }),
            wake: Condvar::new(),
        }
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.paused != paused {
            state.paused = paused;
            if !paused {
                self.wake.notify_all();
            }
        }
    }

    pub(crate) fn cancel(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.cancelled = true;
        self.wake.notify_all();
    }

    /// Blocks while paused until unpaused or cancelled. Returns `false` if
    /// cancelled.
    fn wait_while_paused(&self, cancel: Cancel<'_>) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while state.paused && !state.cancelled && !cancel.is_cancelled() {
            state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        !state.cancelled && !cancel.is_cancelled()
    }

    /// Yields for up to `delay` between remote directories (waking immediately
    /// on cancellation), then waits out any active pause. Returns `false` if
    /// cancelled.
    fn yield_between_dirs(&self, delay: Duration, cancel: Cancel<'_>) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !delay.is_zero() && !state.cancelled && !cancel.is_cancelled() {
            let (next, _) = self
                .wake
                .wait_timeout_while(state, delay, |s| !s.cancelled && !cancel.is_cancelled())
                .unwrap_or_else(|e| e.into_inner());
            state = next;
        }
        while state.paused && !state.cancelled && !cancel.is_cancelled() {
            state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        !state.cancelled && !cancel.is_cancelled()
    }
}

/// Photo paths grouped by parent directory, with visible/priority directories
/// stored in the leading `priority_count` slots.
pub(crate) struct GroupedDirectories {
    pub(crate) entries: Vec<(PathBuf, HashSet<PathBuf>)>,
    pub(crate) priority_count: usize,
}

/// Groups `photos` by parent directory, placing any directories in `priority`
/// first and sorting the remainder lexicographically for deterministic server
/// cache locality.
pub(crate) fn group_directories(photos: &[Photo], priority: &[PathBuf]) -> GroupedDirectories {
    let mut directories: HashMap<PathBuf, HashSet<PathBuf>> = HashMap::new();
    for photo in photos {
        if let Some(parent) = photo.path.parent() {
            directories
                .entry(parent.into())
                .or_default()
                .insert(photo.path.clone());
        }
    }
    let mut ordered = Vec::with_capacity(directories.len());
    for dir in priority {
        if let Some((key, wanted)) = directories.remove_entry(dir) {
            ordered.push((key, wanted));
        }
    }
    let priority_count = ordered.len();
    let mut rest: Vec<_> = directories.into_iter().collect();
    rest.sort_by(|(a, _), (b, _)| a.cmp(b));
    ordered.extend(rest);
    GroupedDirectories {
        entries: ordered,
        priority_count,
    }
}

fn scan_dir(directory: &Path, wanted: &HashSet<PathBuf>, cancel: Cancel<'_>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    // GVFS directory listings carry file types; avoid one remote stat per photo.
    let Ok(entries) = std::fs::read_dir(directory) else {
        return found;
    };
    for entry in entries {
        if cancel.is_cancelled() {
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        if wanted.contains(&path)
            && entry
                .file_type()
                .is_ok_and(|t| t.is_file() || (t.is_symlink() && path.is_file()))
        {
            found.push(path);
        }
    }
    found
}

fn scan_partition<F>(
    dirs: &[(PathBuf, HashSet<PathBuf>)],
    max_workers: usize,
    cancel: Cancel<'_>,
    pace: Option<(&ScanGate, Duration)>,
    done: &mut usize,
    total: usize,
    on_dir: &mut F,
) where
    F: FnMut(Vec<PathBuf>, usize, usize),
{
    if dirs.is_empty() || cancel.is_cancelled() {
        return;
    }
    let workers = max_workers.min(dirs.len()).max(1);
    if workers == 1 {
        for (idx, (directory, wanted)) in dirs.iter().enumerate() {
            if let Some((gate, _)) = pace
                && !gate.wait_while_paused(cancel)
            {
                break;
            }
            if cancel.is_cancelled() {
                break;
            }
            let found = scan_dir(directory, wanted, cancel);
            if cancel.is_cancelled() {
                break;
            }
            *done += 1;
            on_dir(found, *done, total);
            if idx + 1 < dirs.len()
                && let Some((gate, delay)) = pace
                && !gate.yield_between_dirs(delay, cancel)
            {
                break;
            }
        }
        return;
    }
    let next = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel::<Vec<PathBuf>>();
    let mut spawned = 0usize;
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let tx = tx.clone();
            let next = &next;
            if std::thread::Builder::new()
                .name("availability-scan".into())
                .spawn_scoped(scope, move || {
                    loop {
                        if cancel.is_cancelled() {
                            break;
                        }
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some((directory, wanted)) = dirs.get(index) else {
                            break;
                        };
                        let found = scan_dir(directory, wanted, cancel);
                        if cancel.is_cancelled() {
                            break;
                        }
                        if tx.send(found).is_err() {
                            break;
                        }
                    }
                })
                .is_ok()
            {
                spawned += 1;
            }
        }
        drop(tx);
        for found in rx {
            if cancel.is_cancelled() {
                break;
            }
            *done += 1;
            on_dir(found, *done, total);
        }
    });
    // If OS thread creation failed for every worker, fall back sequentially on
    // this coordinator thread rather than silently marking the partition offline.
    if spawned == 0 {
        for (directory, wanted) in dirs {
            if cancel.is_cancelled() {
                break;
            }
            let found = scan_dir(directory, wanted, cancel);
            if cancel.is_cancelled() {
                break;
            }
            *done += 1;
            on_dir(found, *done, total);
        }
    }
}

/// Scans `grouped` directories on dedicated bounded threads (never the global
/// Rayon pool), scanning prioritized directories before either remainder while
/// capping network/non-local mounts to [`NETWORK_SCAN_WORKERS`] (and pausing or
/// yielding non-priority remote scans through `gate` so interactive I/O wins)
/// and local mounts to [`LOCAL_SCAN_WORKERS`], checking `cancel` between and
/// within directories, and reporting each directory's matches and
/// `(done, total)` via `on_dir`.
pub(crate) fn scan_available_paths<F>(
    grouped: GroupedDirectories,
    cancel: Cancel<'_>,
    gate: Option<&ScanGate>,
    on_dir: F,
) where
    F: FnMut(Vec<PathBuf>, usize, usize),
{
    let mut locality = crate::platform::volume::LocalityCache::load();
    scan_available_paths_with(
        grouped,
        cancel,
        gate.map(|g| (g, REMOTE_DIR_YIELD)),
        |dir| locality.is_local(dir),
        on_dir,
    );
}

fn scan_available_paths_with<F>(
    mut grouped: GroupedDirectories,
    cancel: Cancel<'_>,
    remote_remainder_pace: Option<(&ScanGate, Duration)>,
    mut is_local: impl FnMut(&Path) -> bool,
    mut on_dir: F,
) where
    F: FnMut(Vec<PathBuf>, usize, usize),
{
    let total = grouped.entries.len();
    if total == 0 || cancel.is_cancelled() {
        return;
    }
    let split = grouped.priority_count.min(total);
    let remainder = grouped.entries.split_off(split);
    let priority = grouped.entries;
    let local_workers =
        std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, LOCAL_SCAN_WORKERS));
    let mut done = 0;
    // Classify and scan the visible priority batch before probing the remainder
    // so a stalled non-priority mount cannot delay priority results or progress.
    for (is_remainder, batch) in [(false, priority), (true, remainder)] {
        if batch.is_empty() || cancel.is_cancelled() {
            continue;
        }
        let mut local = Vec::new();
        let mut remote = Vec::new();
        for entry in batch {
            if cancel.is_cancelled() {
                return;
            }
            if is_local(&entry.0) {
                local.push(entry);
            } else {
                remote.push(entry);
            }
        }
        scan_partition(
            &local,
            local_workers,
            cancel,
            None,
            &mut done,
            total,
            &mut on_dir,
        );
        scan_partition(
            &remote,
            NETWORK_SCAN_WORKERS,
            cancel,
            if is_remainder {
                remote_remainder_pace
            } else {
                None
            },
            &mut done,
            total,
            &mut on_dir,
        );
    }
}

pub fn available_paths(photos: &[Photo]) -> HashSet<PathBuf> {
    let cancel_flag = AtomicBool::new(false);
    let cancel = Cancel::new(&cancel_flag);
    let directories = group_directories(photos, &[]);
    let mut found = HashSet::new();
    scan_available_paths(directories, cancel, None, |batch, _, _| {
        found.extend(batch);
    });
    found
}

/// The Library's thumbnail of `path`, within 640 pixels, from the file's
/// embedded preview or its rendered image ([`crate::thumbnail::within`]).
pub fn thumbnail(path: &std::path::Path) -> Result<image::RgbImage> {
    thumbnail_of(path, 640)
}
pub use crate::thumbnail::downscale;
// Import Photos' thumbnails of a card's photos, which no catalog has yet, are
// made the same way at the size its tiles need, and so are the previews faces
// are found in.
pub use crate::thumbnail::within as thumbnail_of;
pub(crate) use crate::thumbnail::within_upright as upright_thumbnail;

#[cfg(test)]
mod tests {
    use crate::environment::preview_reads::fixture;

    /// A RAW's thumbnail is its embedded preview, read without the rest of the
    /// file on a local volume too. Read whole, each RAW in a folder took its
    /// size in memory for its thumbnail: 60 RAWs put 2 GB into the allocator's
    /// hands as the Library opened.
    #[test]
    fn a_raw_s_thumbnail_is_read_without_its_sensor_data() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = fixture::dng(dir.path());
        let before = crate::raw::whole_file_reads();
        let thumbnail = super::thumbnail(&path)?;
        assert_eq!(crate::raw::whole_file_reads(), before, "read whole");
        // Within 640 pixels, the preview's shape kept.
        assert_eq!(thumbnail.dimensions(), (640, 427));
        Ok(())
    }

    /// A RAW's preview read in pieces is cut to the edge asked for, not to the
    /// Library's 640 pixels: Import Photos asks for 240, and was given 640, so
    /// each of a card's photos took seven times the memory its tile needed.
    #[test]
    fn a_raw_s_preview_is_cut_to_the_edge_asked_for() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = fixture::dng(dir.path());
        // The fixture's preview is 720 × 480.
        assert_eq!(super::thumbnail_of(&path, 240)?.dimensions(), (240, 160));
        assert_eq!(super::thumbnail_of(&path, 700)?.dimensions(), (700, 467));
        Ok(())
    }

    /// A RAW without an embedded preview that can be read in pieces is still
    /// read whole, and fails as before when it has none at all.
    #[test]
    fn a_raw_without_a_preview_in_reach_is_read_whole() {
        let chart = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("tests/corpus/charts/synthetic-d65.dng");
        let before = crate::raw::whole_file_reads();
        assert!(super::thumbnail(&chart).is_err());
        assert_eq!(crate::raw::whole_file_reads(), before + 1);
    }

    /// An 800×400 JPEG whose EXIF says Orientation 6 (turned a quarter
    /// clockwise), red on its left half.
    fn turned_jpeg() -> Vec<u8> {
        use image::ImageEncoder;
        let image = image::RgbImage::from_fn(800, 400, |x, _| {
            if x < 400 {
                image::Rgb([220, 0, 0])
            } else {
                image::Rgb([0, 0, 220])
            }
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
            .write_image(&image, 800, 400, image::ExtendedColorType::Rgb8)
            .unwrap();
        // Big-endian TIFF: one IFD entry, Orientation (0x0112), SHORT, 1, 6.
        let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01".to_vec();
        exif.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0]);
        let mut app1 = vec![0xff, 0xe1];
        app1.extend(((exif.len() + 2) as u16).to_be_bytes());
        app1.extend(exif);
        jpeg.splice(2..2, app1);
        jpeg
    }

    /// A JPEG saved under a RAW's name, as some photo tools save an edit, has
    /// the thumbnail it has when named .jpg, upright by its EXIF. A file under
    /// a RAW's name that is neither still has none, and says why.
    #[test]
    fn a_jpeg_named_as_a_raw_has_its_jpeg_thumbnail() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let jpeg = dir.path().join("IMG_1.jpg");
        std::fs::write(&jpeg, turned_jpeg())?;
        let want = super::thumbnail(&jpeg)?;
        assert_eq!(want.dimensions(), (320, 640));
        // Turned upright: the left half's red is now on top.
        assert!(want.get_pixel(160, 100)[0] > 150);
        for name in ["IMG_1.CR2", "DSC_1.NEF", "IMG_1.DNG"] {
            let path = dir.path().join(name);
            std::fs::write(&path, turned_jpeg())?;
            assert_eq!(super::thumbnail(&path)?, want, "{name}");
            assert_eq!(super::thumbnail_of(&path, 100)?.dimensions(), (50, 100));
        }
        let garbage = dir.path().join("garbage.CR2");
        std::fs::write(&garbage, b"not a photo at all, only some text")?;
        let error = super::thumbnail(&garbage).expect_err("no thumbnail");
        assert!(format!("{error:#}").contains("not RAW"), "{error:#}");
        Ok(())
    }

    fn stub_photo(id: i64, path: std::path::PathBuf) -> crate::catalog::Photo {
        crate::catalog::Photo {
            id: crate::catalog::PhotoId(id),
            folder: crate::catalog::FolderId(1),
            filename: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path,
            format: "ARW".into(),
            rating: 0,
            flag: 0,
            label: String::new(),
            captured: String::new(),
            keywords: Vec::new(),
            keyword_ids: Vec::new(),
            master: None,
            copy_name: String::new(),
            stack: None,
            has_lightroom_edits: false,
        }
    }

    #[test]
    fn group_directories_places_priority_folders_first_then_sorts_remaining() {
        let photos = vec![
            stub_photo(1, std::path::PathBuf::from("/nas/2026/c/1.ARW")),
            stub_photo(2, std::path::PathBuf::from("/nas/2026/a/2.ARW")),
            stub_photo(3, std::path::PathBuf::from("/nas/2026/b/3.ARW")),
        ];
        let ordered = super::group_directories(&photos, &[std::path::PathBuf::from("/nas/2026/b")]);
        assert_eq!(ordered.priority_count, 1);
        let dirs: Vec<_> = ordered.entries.into_iter().map(|(d, _)| d).collect();
        assert_eq!(
            dirs,
            vec![
                std::path::PathBuf::from("/nas/2026/b"),
                std::path::PathBuf::from("/nas/2026/a"),
                std::path::PathBuf::from("/nas/2026/c"),
            ]
        );
    }

    #[test]
    fn prioritized_remote_directory_scans_before_local_remainder() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let remote_dir = dir.path().join("remote_visible");
        let local_dir = dir.path().join("local_rest");
        std::fs::create_dir(&remote_dir)?;
        std::fs::create_dir(&local_dir)?;
        let remote_file = remote_dir.join("r.ARW");
        let local_file = local_dir.join("l.ARW");
        std::fs::write(&remote_file, b"raw")?;
        std::fs::write(&local_file, b"raw")?;
        let photos = vec![
            stub_photo(1, local_file.clone()),
            stub_photo(2, remote_file.clone()),
        ];

        let grouped = super::group_directories(&photos, std::slice::from_ref(&remote_dir));
        let active = std::sync::atomic::AtomicBool::new(false);
        let events = std::cell::RefCell::new(Vec::new());
        super::scan_available_paths_with(
            grouped,
            rawmakase_cancel::Cancel::new(&active),
            None,
            |path| {
                let local = !path.starts_with(&remote_dir);
                events
                    .borrow_mut()
                    .push(if local { "probe:local" } else { "probe:remote" });
                local
            },
            |batch, _, _| {
                for path in batch {
                    events.borrow_mut().push(if path == remote_file {
                        "scan:remote"
                    } else if path == local_file {
                        "scan:local"
                    } else {
                        "scan:other"
                    });
                }
            },
        );
        assert_eq!(
            *events.borrow(),
            vec!["probe:remote", "scan:remote", "probe:local", "scan:local"]
        );
        Ok(())
    }

    #[test]
    fn scan_available_paths_respects_cancel_and_streams_counts() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut photos = Vec::new();
        for i in 0..8 {
            let sub = dir.path().join(format!("d{i}"));
            std::fs::create_dir(&sub)?;
            let file = sub.join("a.ARW");
            std::fs::write(&file, b"raw")?;
            photos.push(stub_photo(i, file));
        }

        // Pre-cancelled scan reports nothing.
        let cancelled = std::sync::atomic::AtomicBool::new(true);
        let mut reported = 0usize;
        super::scan_available_paths(
            super::group_directories(&photos, &[]),
            rawmakase_cancel::Cancel::new(&cancelled),
            None,
            |_, _, _| reported += 1,
        );
        assert_eq!(reported, 0);

        // Uncancelled scan reports every directory and monotonic (done, total).
        let active = std::sync::atomic::AtomicBool::new(false);
        let mut counts = Vec::new();
        let mut found = std::collections::HashSet::new();
        super::scan_available_paths(
            super::group_directories(&photos, &[]),
            rawmakase_cancel::Cancel::new(&active),
            None,
            |batch, done, total| {
                counts.push((done, total));
                found.extend(batch);
            },
        );
        assert_eq!(counts.len(), 8);
        assert_eq!(counts.last(), Some(&(8, 8)));
        assert_eq!(found.len(), 8);
        Ok(())
    }

    #[test]
    fn missing_subfolder_does_not_poison_locality_cache() {
        let mut cache = crate::platform::volume::LocalityCache::load();
        let missing = std::path::Path::new("share-prefix/a/b/missing");
        let sibling = std::path::Path::new("share-prefix/a/b/present");
        // Missing subfolder probe fails -> treated as local without caching.
        assert!(cache.is_local_with(missing, |_| None));
        assert_eq!(
            cache.cached(missing),
            None,
            "failed probes must not poison the locality cache"
        );
        // Existing sibling under the same shared prefix then probes as remote
        // and caches `false` for that prefix.
        assert!(!cache.is_local_with(sibling, |_| Some(false)));
        assert_eq!(cache.cached(sibling), Some(false));
        assert!(!cache.is_local_with(missing, |_| unreachable!(
            "shared prefix must hit the cache"
        )));
    }

    #[test]
    fn remote_availability_scan_uses_a_single_worker() {
        assert_eq!(
            super::NETWORK_SCAN_WORKERS,
            1,
            "network mounts should serialize directory scans to one worker to avoid SMB contention"
        );
    }

    #[test]
    fn remote_remainder_pauses_without_blocking_priority_and_wakes_on_cancel() -> anyhow::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let prio_dir = dir.path().join("priority");
        let rem_a = dir.path().join("rem_a");
        let rem_b = dir.path().join("rem_b");
        for d in [&prio_dir, &rem_a, &rem_b] {
            std::fs::create_dir(d)?;
            std::fs::write(d.join("a.ARW"), b"raw")?;
        }
        let photos = vec![
            stub_photo(1, prio_dir.join("a.ARW")),
            stub_photo(2, rem_a.join("a.ARW")),
            stub_photo(3, rem_b.join("a.ARW")),
        ];
        let grouped = super::group_directories(&photos, std::slice::from_ref(&prio_dir));
        let gate = std::sync::Arc::new(super::ScanGate::new(true));
        let cancel_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (done_tx, done_rx) = std::sync::mpsc::channel();

        let gate_bg = gate.clone();
        let cancel_bg = cancel_flag.clone();
        let handle = std::thread::spawn(move || {
            super::scan_available_paths_with(
                grouped,
                rawmakase_cancel::Cancel::new(&cancel_bg),
                Some((&gate_bg, std::time::Duration::from_secs(60))),
                |_| false,
                |batch, done, total| {
                    let _ = done_tx.send((batch, done, total));
                },
            );
        });

        // Priority remote folder finishes even while paused.
        let (batch, done, total) = done_rx.recv_timeout(std::time::Duration::from_secs(2))?;
        assert_eq!(batch, vec![prio_dir.join("a.ARW")]);
        assert_eq!((done, total), (1, 3));

        // Remote remainder stays paused until unpaused.
        assert!(
            done_rx
                .recv_timeout(std::time::Duration::from_millis(60))
                .is_err()
        );

        // Unpausing scans `rem_a`, then hits the 60s yield before `rem_b`.
        gate.set_paused(false);
        let (batch, done, total) = done_rx.recv_timeout(std::time::Duration::from_secs(2))?;
        assert_eq!(batch, vec![rem_a.join("a.ARW")]);
        assert_eq!((done, total), (2, 3));

        // Cancelling wakes the inter-directory yield immediately rather than waiting 60s.
        cancel_flag.store(true, std::sync::atomic::Ordering::Relaxed);
        gate.cancel();
        let started = std::time::Instant::now();
        handle.join().unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        Ok(())
    }
}
