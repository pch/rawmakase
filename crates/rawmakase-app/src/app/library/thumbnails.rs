use crate::catalog::Photo;
use anyhow::Result;
use rawmakase_cancel::Cancel;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
};

/// Upper bound on concurrent directory listings for local volumes.
const LOCAL_SCAN_WORKERS: usize = 4;
/// Upper bound on concurrent directory listings for network/non-local volumes,
/// keeping SMB `readdir` contention low while preview workers run alongside.
const NETWORK_SCAN_WORKERS: usize = 2;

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

/// Cache key for probing volume locality at most once per mount or root prefix,
/// avoiding a per-subfolder `statfs` storm over SMB.
fn locality_key(
    dir: &Path,
    mounts: &crate::platform::volume::MountHints,
) -> (PathBuf, Option<PathBuf>) {
    if let Some(mount) = mounts.mount_of(dir) {
        return (mount.clone(), Some(mount));
    }
    // Separate top-level folders under `/Users/<user>/...` or `/home/<user>/...`
    // (4 components) so a share mounted inside a home directory does not share
    // a prefix key with local folders like `Pictures`.
    let mut parts = dir.components();
    let depth = match (parts.next(), parts.next()) {
        (Some(std::path::Component::RootDir), Some(std::path::Component::Normal(top)))
            if top == "Users" || top == "home" =>
        {
            4
        }
        _ => 3,
    };
    let prefix: PathBuf = dir.components().take(depth).collect();
    (prefix, None)
}

/// Classifies `dir` as local (`true`) or network/FUSE (`false`), probing
/// `probe` at most once per mount or prefix. Failed probes (e.g. a missing
/// subfolder) are never cached under a shared prefix key.
fn is_local_dir_with(
    dir: &Path,
    mounts: &crate::platform::volume::MountHints,
    cache: &mut HashMap<PathBuf, bool>,
    probe: impl Fn(&Path) -> Option<bool>,
) -> bool {
    let (key, mount) = locality_key(dir, mounts);
    if let Some(&local) = cache.get(&key) {
        return local;
    }
    let probed = probe(dir).or_else(|| mount.as_deref().and_then(&probe));
    match probed {
        Some(local) => {
            cache.insert(key, local);
            local
        }
        None => true,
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
/// capping network/non-local mounts to [`NETWORK_SCAN_WORKERS`] and local
/// mounts to [`LOCAL_SCAN_WORKERS`], checking `cancel` between and within
/// directories, and reporting each directory's matches and `(done, total)` via
/// `on_dir`.
pub(crate) fn scan_available_paths<F>(grouped: GroupedDirectories, cancel: Cancel<'_>, on_dir: F)
where
    F: FnMut(Vec<PathBuf>, usize, usize),
{
    let mounts = crate::platform::volume::MountHints::load();
    let mut locality = HashMap::new();
    scan_available_paths_with(
        grouped,
        cancel,
        |dir| {
            is_local_dir_with(dir, &mounts, &mut locality, |path| {
                rawmakase_fs::volume_facts(path).ok().map(|f| f.local)
            })
        },
        on_dir,
    );
}

fn scan_available_paths_with<F>(
    mut grouped: GroupedDirectories,
    cancel: Cancel<'_>,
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
    for batch in [priority, remainder] {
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
        scan_partition(&local, local_workers, cancel, &mut done, total, &mut on_dir);
        scan_partition(
            &remote,
            NETWORK_SCAN_WORKERS,
            cancel,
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
    scan_available_paths(directories, cancel, |batch, _, _| {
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
        let mounts = crate::platform::volume::MountHints::load();
        let mut cache = std::collections::HashMap::new();
        let missing = std::path::Path::new("share-prefix/a/b/missing");
        let sibling = std::path::Path::new("share-prefix/a/b/present");
        assert_eq!(
            super::locality_key(missing, &mounts).0,
            super::locality_key(sibling, &mounts).0
        );
        // Missing subfolder probe fails -> treated as local without caching.
        assert!(super::is_local_dir_with(
            missing,
            &mounts,
            &mut cache,
            |_| None
        ));
        assert!(
            cache.is_empty(),
            "failed probes must not poison the locality cache: {cache:?}"
        );
        // Existing sibling under the same shared prefix then probes as remote
        // and caches `false` for that prefix.
        assert!(!super::is_local_dir_with(
            sibling,
            &mounts,
            &mut cache,
            |_| Some(false)
        ));
        assert_eq!(cache.len(), 1);
        assert!(!super::is_local_dir_with(
            missing,
            &mounts,
            &mut cache,
            |_| unreachable!("shared prefix must hit the cache")
        ));
    }
}
