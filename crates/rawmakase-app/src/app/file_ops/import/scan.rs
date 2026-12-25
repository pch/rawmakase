//! Import Photos' reads of its source, each on a worker of its own and
//! cancelled with the dialog or a newer read: the attached drives offered as
//! sources, the scan of a source, and the thumbnails of what it found.
//!
//! The scan walks the source as Add Folder walks a folder (photo files only,
//! no hidden files, no symbolic links) and reads each photo once
//! ([`ImportSource`]): its file object and identity, what names take from
//! it (with its capture time, which also files it By Date), then its
//! identity again. A file that changed meanwhile is read once more; one
//! that changes again, or can't be read, is listed with why and not
//! imported. Its companions are read as they are. Then the photos are
//! matched against the catalog's for suspected duplicates.
//!
//! The photos are read side by side ([`readers`]), as Add Folder reads new
//! photos, and sent to the dialog in their paths' order as soon as each is
//! read and every one before it ([`FoundSome`]), so the dialog shows them
//! while the rest of the card is read; until then it lists them by name
//! ([`Progress::listed`]). Their thumbnails are read from the moment the
//! files are listed, side by side too, and matched to the photos by path. Suspected duplicates follow once every photo is
//! read ([`Scanned`]): a photo is a duplicate of an earlier one of the same
//! import by the order the import names them in, which only the whole card
//! gives.
//!
//! Each scan has a generation, and every result carries it: one of an
//! older scan (the source changed, or the dialog closed) is dropped.
//! Thumbnails are the photos' embedded previews, as the Library makes them,
//! carried with the scan's generation too. These workers only read files,
//! so at exit they are left to end with the process.
use crate::app::file_ops::types::{Drive, Found, FoundSome, ScanSummary, Scanned, Thumbnail};
use crate::app::image_buffer::RgbBuffer;
use crate::app::worker::Event;
use crate::catalog::file_ops::{self, ImportSource, ScannedFile};
use crate::catalog::{CatalogLocation, PhotoId};
use crate::export_settings::NameFields;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, mpsc::Sender};

/// Reads what names take from a photo file no catalog has yet, its capture
/// time included; why not when it can't be read.
pub type FileReader = Arc<dyn Fn(&Path) -> Result<NameFields, String> + Send + Sync>;

/// The real reader (`naming::read`'s), reading a photo's info with `lenses`.
pub fn file_reader(lenses: crate::photo::LensProfiles) -> FileReader {
    Arc::new(move |path| crate::app::export::naming::read::read_new_photo(path, &lenses))
}

/// How far a scan is.
#[derive(Clone, Default)]
pub struct Progress {
    /// The photo files found, in path order, once the source was walked and
    /// before any of them is read: what the dialog lists by name meanwhile.
    pub listed: Arc<OnceLock<Vec<PathBuf>>>,
    pub read: Arc<AtomicUsize>,
}

/// Lists the drives `attached` gives on a worker, each with its `DCIM`
/// folder when it has one (a camera's card), for dialog `dialog`.
pub fn list_volumes(
    dialog: u64,
    attached: fn() -> Vec<crate::platform::volume::Volume>,
    events: Sender<Event>,
    wake: crate::app::shell::host::Wake,
) {
    crate::app::task::spawn(
        events,
        wake,
        move |events| {
            let volumes = attached()
                .into_iter()
                .filter_map(|v| {
                    let mount = v.mount?;
                    let dcim = mount.join("DCIM");
                    let card = dcim.is_dir().then_some(dcim);
                    Some(Drive {
                        name: v.name,
                        mount,
                        card,
                    })
                })
                .collect();
            let _ = events.send(Event::ImportVolumes(dialog, volumes));
        },
        move |events, _| {
            let _ = events.send(Event::ImportVolumes(dialog, Vec::new()));
        },
    );
}

/// What a scan reads from.
pub struct Source {
    pub generation: u64,
    /// Folders to list (one when browsing a folder or card; several when
    /// files from multiple folders were opened or dropped together).
    pub folders: Vec<PathBuf>,
    pub subfolders: bool,
    /// Whether JPEG files beside same-stem RAW files stay separate photos
    /// rather than pairing as RAW sidecars.
    pub treat_jpeg_separate: bool,
    /// When set (files opened from the file manager or dropped onto the
    /// window), only these files are read on disk and thumbnailed; top-level
    /// siblings in [`Self::folders`] are listed from `read_dir` as
    /// [`Found::Listed`] without reading their file bytes (avoiding stalls on
    /// network shares).
    pub selected_only: Option<Vec<PathBuf>>,
    /// The catalog suspected duplicates and exact paths are looked for in.
    pub catalog: CatalogLocation,
    pub reader: FileReader,
    pub cancel: Arc<AtomicBool>,
    /// Stops its thumbnails being read.
    pub thumbnails: Arc<AtomicBool>,
    pub progress: Progress,
}

/// Scans `source` on a worker, which sends [`Event::ImportFound`] as it
/// reads the photos, starts reading their thumbnails once it has listed
/// them, and ends with [`Event::ImportScanned`].
pub fn start(source: Source, events: Sender<Event>, wake: crate::app::shell::host::Wake) {
    let generation = source.generation;
    let repaint = wake.clone();
    crate::app::task::spawn(
        events,
        wake,
        move |events| {
            let listed = |files: &[PathBuf]| {
                if files.is_empty() {
                    return;
                }
                let photos = files.to_vec();
                let cancel = source.thumbnails.clone();
                thumbnails(generation, photos, cancel, events.clone(), repaint.clone());
            };
            let sent = |found: Vec<Found>| {
                let found = FoundSome { generation, found };
                let _ = events.send(Event::ImportFound(Box::new(found)));
                repaint();
            };
            let Some(result) = scan(&source, listed, sent) else {
                // Nobody waits for it any more.
                return;
            };
            let _ = events.send(Event::ImportScanned(Box::new(Scanned {
                generation,
                result,
            })));
        },
        move |events, message| {
            let failed = Scanned {
                generation,
                result: Err(message),
            };
            let _ = events.send(Event::ImportScanned(Box::new(failed)));
        },
    );
}

/// The scan itself: `listed` is given the photo files to thumbnail, in path
/// order, before any is read; `sent` is given what was found, in that
/// order, as it is read. `None` once cancelled.
fn scan(
    source: &Source,
    listed: impl FnOnce(&[PathBuf]),
    mut sent: impl FnMut(Vec<Found>),
) -> Option<Result<ScanSummary, String>> {
    let cancelled = || source.cancel.load(Ordering::Relaxed);
    if let Some(selected) = &source.selected_only
        && !selected.is_empty()
        && selected.iter().all(|p| p.is_dir())
    {
        return Some(Ok(ScanSummary {
            duplicates: Vec::new(),
            in_catalog: HashMap::new(),
            all_directories: true,
        }));
    }
    let mut files = Vec::new();
    let mut folders = Vec::new();
    if source.folders.len() == 1
        && source.selected_only.is_none()
        && let Err(e) = std::fs::read_dir(&source.folders[0])
    {
        return Some(Err(format!(
            "{} can't be read: {e}",
            source.folders[0].display()
        )));
    }
    let mut seen_canon_folders: HashSet<PathBuf> = HashSet::new();
    let mut canon_folders: HashMap<PathBuf, PathBuf> = HashMap::new();
    for folder in &source.folders {
        if cancelled() {
            return None;
        }
        let dir = if folder.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            folder.clone()
        };
        let canon = canon_folders
            .entry(dir.clone())
            .or_insert_with(|| dir.canonicalize().unwrap_or_else(|_| dir.clone()))
            .clone();
        if !seen_canon_folders.insert(canon) {
            continue;
        }
        walk(
            &dir,
            source.subfolders,
            &cancelled,
            &mut files,
            &mut folders,
        );
    }
    if cancelled() {
        return None;
    }
    if let Some(selected) = &source.selected_only {
        return scan_selected_only(
            source,
            selected,
            canon_folders,
            files,
            folders,
            listed,
            sent,
        );
    }
    files.sort();
    files.dedup();
    let catalog_folders =
        match load_catalog_folders(&source.catalog, &files, source.treat_jpeg_separate) {
            Ok(state) => state,
            Err(why) => return Some(Err(why)),
        };
    let (files, sidecars_by_raw) =
        pair_folder_files(files, source.treat_jpeg_separate, &catalog_folders);
    folders.sort_by(|a, b| path_of(a).cmp(path_of(b)));
    let _ = source.progress.listed.set(files.clone());
    listed(&files);
    if !folders.is_empty() {
        sent(folders);
    }
    let mut sources: Vec<ImportSource> = Vec::new();
    let mut give = |found: Vec<Found>| {
        source
            .progress
            .read
            .fetch_add(found.len(), Ordering::Relaxed);
        sources.extend(found.iter().filter_map(|f| match f {
            Found::Photo(s) => Some((**s).clone()),
            Found::Listed(..) | Found::Unreadable { .. } => None,
        }));
        sent(found);
    };
    let read = |path: &PathBuf| {
        let paired = sidecars_by_raw.get(path).map_or(&[][..], Vec::as_slice);
        read_photo(path, paired, &source.reader)
    };
    // The first photo alone: its read loads what every read then shares
    // (the imported lens profiles, read once and kept), which readers
    // starting together would each load at once. With 1,610 profiles
    // that put the first photo on screen after 2.6 s instead of 0.6 s.
    let Some((first, rest)) = files.split_first() else {
        return Some(Ok(ScanSummary {
            duplicates: Vec::new(),
            in_catalog: HashMap::new(),
            all_directories: false,
        }));
    };
    if cancelled() {
        return None;
    }
    give(vec![read(first)]);
    if cancelled() {
        return None;
    }
    // Asking the volume can wait on a stalled mount: not for nothing.
    let readers = match rest.is_empty() {
        true => 1,
        false => source.folders.first().map_or(1, |f| readers(f)),
    };
    let all_read = in_order(rest, readers, &cancelled, read, give);
    if !all_read || cancelled() {
        return None;
    }
    let all_paths: Vec<PathBuf> = sources.iter().map(|s| s.file.path.clone()).collect();
    let summary = summarize_catalog(&source.catalog, &sources, &all_paths, &[], &[]);
    Some(summary)
}

/// Fast path when explicit files were opened from the file manager or dropped
/// onto the window: reads only the explicitly selected files on disk while
/// listing top-level siblings from `read_dir` as [`Found::Listed`] and
/// checking all paths against the catalog in one SQLite snapshot.
fn scan_selected_only(
    source: &Source,
    selected: &[PathBuf],
    canon_folders: HashMap<PathBuf, PathBuf>,
    mut files: Vec<PathBuf>,
    mut folders: Vec<Found>,
    listed: impl FnOnce(&[PathBuf]),
    mut sent: impl FnMut(Vec<Found>),
) -> Option<Result<ScanSummary, String>> {
    let cancelled = || source.cancel.load(Ordering::Relaxed);
    // Reuse the per-folder canonical map built in `scan()` so we can match
    // symlinked ancestor paths against walked siblings purely in memory with
    // zero per-sibling syscalls (preserving the read_dir-only SMB guarantee).
    let canon_sibling = |p: &Path| -> Option<PathBuf> {
        let parent = rawmakase_model::storage::parent_dir(p);
        let name = p.file_name()?;
        canon_folders.get(parent).map(|cd| cd.join(name))
    };
    let mut selected_exact: HashSet<PathBuf> = HashSet::new();
    let mut selected_canon: HashSet<PathBuf> = HashSet::new();
    let mut alias_pairs: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut resolved_selected: Vec<(PathBuf, PathBuf, bool)> = Vec::with_capacity(selected.len());
    for path in selected {
        selected_exact.insert(path.clone());
        let is_file_symlink = path
            .symlink_metadata()
            .ok()
            .is_some_and(|m| m.file_type().is_symlink());
        let canon = path.canonicalize().unwrap_or_else(|_| path.clone());
        if canon != *path {
            alias_pairs.push((path.clone(), canon.clone()));
        }
        selected_canon.insert(canon.clone());
        resolved_selected.push((path.clone(), canon, is_file_symlink));
    }
    // Deduplicate listed files by path, and ensure any explicitly selected file
    // is represented even if its parent directory couldn't be listed or it was a
    // direct file symlink skipped by `walk`.
    files.sort();
    files.dedup();
    let listed_set: HashSet<PathBuf> = files.iter().cloned().collect();
    let listed_canon_set: HashSet<PathBuf> = if alias_pairs.is_empty() {
        HashSet::new()
    } else {
        files.iter().filter_map(|p| canon_sibling(p)).collect()
    };
    for (orig, canon, is_file_symlink) in &resolved_selected {
        if !listed_set.contains(orig)
            && !listed_set.contains(canon)
            && !listed_canon_set.contains(canon)
        {
            // `file_ops::scan_file` rejects direct file symlinks (`lstat`), so
            // read and display the canonical target file when it exists.
            if *is_file_symlink && canon.is_file() {
                files.push(canon.clone());
            } else {
                files.push(orig.clone());
            }
        }
    }
    files.sort();
    files.dedup();
    let catalog_folders =
        match load_catalog_folders(&source.catalog, &files, source.treat_jpeg_separate) {
            Ok(state) => state,
            Err(why) => return Some(Err(why)),
        };
    let (files, mut sidecars_by_raw) =
        pair_folder_files(files, source.treat_jpeg_separate, &catalog_folders);
    folders.sort_by(|a, b| path_of(a).cmp(path_of(b)));
    let matches_selected = |p: &PathBuf| {
        selected_exact.contains(p)
            || selected_canon.contains(p)
            || (!alias_pairs.is_empty()
                && canon_sibling(p).is_some_and(|c| selected_canon.contains(&c)))
    };
    let is_selected = |p: &PathBuf| {
        matches_selected(p)
            || sidecars_by_raw
                .get(p)
                .is_some_and(|sidecars| sidecars.iter().any(matches_selected))
    };
    let to_read: Vec<PathBuf> = files.iter().filter(|p| is_selected(p)).cloned().collect();
    let _ = source.progress.listed.set(to_read.clone());
    listed(&to_read);
    if !folders.is_empty() {
        sent(folders);
    }
    if cancelled() {
        return None;
    }
    // Read only the selected files on disk; siblings stay lightweight `Found::Listed`.
    let mut read_results: HashMap<PathBuf, Found> = HashMap::new();
    let mut sources: Vec<ImportSource> = Vec::new();
    if let Some((first, rest)) = to_read.split_first() {
        let paired = sidecars_by_raw.get(first).map_or(&[][..], Vec::as_slice);
        let r = read_photo(first, paired, &source.reader);
        source.progress.read.fetch_add(1, Ordering::Relaxed);
        read_results.insert(first.clone(), r);
        if cancelled() {
            return None;
        }
        if !rest.is_empty() {
            let n_readers = first.parent().map_or(1, readers);
            let read = |path: &PathBuf| {
                let paired = sidecars_by_raw.get(path).map_or(&[][..], Vec::as_slice);
                (path.clone(), read_photo(path, paired, &source.reader))
            };
            let all_read = in_order(rest, n_readers, &cancelled, read, |batch| {
                source
                    .progress
                    .read
                    .fetch_add(batch.len(), Ordering::Relaxed);
                for (p, f) in batch {
                    read_results.insert(p, f);
                }
            });
            if !all_read || cancelled() {
                return None;
            }
        }
    }
    let mut ordered_found = Vec::with_capacity(files.len());
    let mut all_row_paths = Vec::with_capacity(files.len());
    for path in files {
        if let Some(found) = read_results.remove(&path) {
            if let Found::Photo(ref s) = found {
                sources.push((**s).clone());
                all_row_paths.push(s.file.path.clone());
            }
            ordered_found.push(found);
        } else {
            all_row_paths.push(path.clone());
            let sidecars = sidecars_by_raw.remove(&path).unwrap_or_default();
            ordered_found.push(Found::Listed(path, sidecars));
        }
    }
    if !ordered_found.is_empty() {
        sent(ordered_found);
    }
    if cancelled() {
        return None;
    }
    // Always check every explicitly selected path (and its canonical target)
    // against the catalog, even when it collapsed as a paired JPEG sidecar of
    // its RAW master, so opening a paired JPEG still jumps straight to Develop.
    let mut extra_query_paths: Vec<PathBuf> = Vec::with_capacity(resolved_selected.len() * 2);
    for (orig, canon, _) in &resolved_selected {
        extra_query_paths.push(orig.clone());
        if canon != orig {
            extra_query_paths.push(canon.clone());
        }
    }
    let summary = summarize_catalog(
        &source.catalog,
        &sources,
        &all_row_paths,
        &extra_query_paths,
        &alias_pairs,
    );
    Some(summary)
}

/// Opens the catalog once to check suspected duplicates for `sources` and
/// exact-path catalog membership for `all_paths` plus `extra_query_paths`
/// (also recording any original symlink `alias_pairs` whose canonical target
/// is known).
fn summarize_catalog(
    location: &CatalogLocation,
    sources: &[ImportSource],
    all_paths: &[PathBuf],
    extra_query_paths: &[PathBuf],
    alias_pairs: &[(PathBuf, PathBuf)],
) -> Result<ScanSummary, String> {
    let catalog = crate::catalog_environment::catalogs()
        .open(location)
        .map_err(|e| format!("The catalog could not be checked for duplicates: {e:#}"))?;
    let duplicates = file_ops::suspected_duplicates(&catalog, sources)
        .map_err(|e| format!("The catalog could not be checked for duplicates: {e:#}"))?;
    let mut query_paths: Vec<PathBuf> = all_paths.to_vec();
    let mut present: HashSet<PathBuf> = all_paths.iter().cloned().collect();
    for extra in extra_query_paths {
        if present.insert(extra.clone()) {
            query_paths.push(extra.clone());
        }
    }
    for (_, canon) in alias_pairs {
        if present.insert(canon.clone()) {
            query_paths.push(canon.clone());
        }
    }
    let known = catalog
        .known_paths(&query_paths)
        .map_err(|e| format!("The catalog could not be checked for existing photos: {e:#}"))?;
    let mut in_catalog: HashMap<PathBuf, PhotoId> = HashMap::new();
    for (path, id) in query_paths.into_iter().zip(known) {
        if let Some(id) = id {
            in_catalog.insert(path, id);
        }
    }
    for (orig, canon) in alias_pairs {
        if let Some(&id) = in_catalog.get(canon) {
            in_catalog.insert(orig.clone(), id);
        } else if let Some(&id) = in_catalog.get(orig) {
            in_catalog.insert(canon.clone(), id);
        }
    }
    Ok(ScanSummary {
        duplicates,
        in_catalog,
        all_directories: false,
    })
}

/// Threads that read the card's photos side by side. Most of a photo's
/// read is work on the processor (its header parsed, its lens looked up
/// among the imported profiles), which a card's reader doesn't hold up:
/// four at once read a Leica Q2's DNGs from an SD card about three times as
/// fast as one (98–124 photos a second, against 33–35).
const READERS: usize = 4;
/// Threads that read side by side from a network volume, where each read
/// mostly waits on round trips to the server, as Add Folder reads there.
const NETWORK_READERS: usize = 16;

/// How many threads read the photos below `folder`: [`NETWORK_READERS`] on
/// a network volume, else one a core up to [`READERS`]. Asks the volume,
/// which can wait on a stalled mount, so it runs on the scan's worker.
fn readers(folder: &Path) -> usize {
    match rawmakase_fs::volume_facts(folder).map_or(true, |facts| facts.local) {
        true => std::thread::available_parallelism().map_or(1, |n| n.get().clamp(1, READERS)),
        false => NETWORK_READERS,
    }
}

/// `read` of each of `items` on up to `readers` threads side by side, given
/// to `done` in the items' order as soon as each one and every one before
/// it is read: a slow item holds back only those after it. Each thread
/// takes the next item until `cancelled`; whether every item was read. A
/// panic in one stops the others before their next item and is the
/// caller's, as it would be read in turn.
fn in_order<T: Sync, R: Send>(
    items: &[T],
    readers: usize,
    cancelled: &(dyn Fn() -> bool + Sync),
    read: impl Fn(&T) -> R + Sync,
    mut done: impl FnMut(Vec<R>),
) -> bool {
    let threads = readers.clamp(1, items.len().max(1));
    let next = AtomicUsize::new(0);
    let stopped = AtomicBool::new(false);
    /// Stops the other readers as one unwinds.
    struct Stop<'a>(&'a AtomicBool);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                self.0.store(true, Ordering::Relaxed);
            }
        }
    }
    let take = || {
        if cancelled() || stopped.load(Ordering::Relaxed) {
            return None;
        }
        let index = next.fetch_add(1, Ordering::Relaxed);
        (index < items.len()).then_some(index)
    };
    let mut given = 0;
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel::<(usize, R)>();
        let mut readers = Vec::new();
        for _ in 0..threads {
            let tx = tx.clone();
            let (take, read, stopped) = (&take, &read, &stopped);
            let reader = move || {
                let _stop = Stop(stopped);
                while let Some(index) = take() {
                    if tx.send((index, read(&items[index]))).is_err() {
                        return;
                    }
                }
            };
            match std::thread::Builder::new().spawn_scoped(scope, reader) {
                Ok(reader) => readers.push(reader),
                Err(_) => break,
            }
        }
        // Read here when no reader could be started.
        if readers.is_empty() {
            let _stop = Stop(&stopped);
            while let Some(index) = take() {
                let _ = tx.send((index, read(&items[index])));
            }
        }
        drop(tx);
        let mut waiting: std::collections::BTreeMap<usize, R> = Default::default();
        for (index, result) in rx {
            waiting.insert(index, result);
            let mut run = Vec::new();
            while let Some(result) = waiting.remove(&given) {
                run.push(result);
                given += 1;
            }
            if !run.is_empty() {
                done(run);
            }
        }
        // A reader's panic as it was, not the scope's own "a scoped thread
        // panicked": the dialog says why the scan stopped.
        for reader in readers {
            if let Err(panic) = reader.join() {
                std::panic::resume_unwind(panic);
            }
        }
    });
    given == items.len()
}

pub fn path_of(found: &Found) -> &Path {
    match found {
        Found::Photo(s) => &s.file.path,
        Found::Listed(path, _) => path,
        Found::Unreadable { path, .. } => path,
    }
}

type CatalogFolderState = HashMap<PathBuf, (Vec<String>, HashMap<String, (String, String)>)>;

/// Looks up existing catalog masters and already-paired sidecars for any
/// scanned directories that belong to `location` when RAW+JPEG pairing is
/// active. Uncataloged directories (e.g. SD cards) return empty with zero DB
/// reads. Catalog open or query errors are propagated so pairing decisions are
/// never made without the required catalog state.
fn load_catalog_folders(
    location: &CatalogLocation,
    files: &[PathBuf],
    treat_jpeg_separate: bool,
) -> Result<CatalogFolderState, String> {
    if treat_jpeg_separate || files.is_empty() {
        return Ok(HashMap::new());
    }
    let mut dirs: Vec<PathBuf> = files
        .iter()
        .map(|p| rawmakase_model::storage::parent_dir(p).to_path_buf())
        .collect();
    dirs.sort();
    dirs.dedup();
    let catalog = crate::catalog_environment::catalogs()
        .open(location)
        .map_err(|e| format!("The catalog could not be checked for existing photos: {e:#}"))?;
    catalog
        .folder_masters_and_sidecars(&dirs)
        .map_err(|e| format!("The catalog could not be checked for existing photos: {e:#}"))
}

/// Groups `files` by parent directory and pairs eligible RAW+JPEG siblings via
/// [`crate::catalog::paired_sidecars::pair_directory`] when
/// `!treat_jpeg_separate`.
///
/// Honors existing catalog state in `catalog_folders`:
/// - an already-cataloged independent JPEG is never paired onto a new RAW;
/// - a JPEG already recorded in `photo_sidecars` collapses onto its catalog
///   master RAW tile (unless another exact-case sibling owns that spelling on a
///   case-sensitive volume);
/// - a newly arrived unpaired JPEG beside an existing catalog RAW stays as an
///   importable tile so Copy mode can copy it and Add mode can attach it onto
///   that RAW master.
fn pair_folder_files(
    files: Vec<PathBuf>,
    treat_jpeg_separate: bool,
    catalog_folders: &CatalogFolderState,
) -> (Vec<PathBuf>, HashMap<PathBuf, Vec<PathBuf>>) {
    if treat_jpeg_separate {
        return (files, HashMap::new());
    }
    let mut by_dir: std::collections::BTreeMap<PathBuf, Vec<PathBuf>> =
        std::collections::BTreeMap::new();
    for path in files {
        let dir = rawmakase_model::storage::parent_dir(&path).to_path_buf();
        by_dir.entry(dir).or_default().push(path);
    }
    let mut primary = Vec::new();
    let mut sidecars_by_raw: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
    for (dir, dir_files) in by_dir {
        let names: Vec<String> = dir_files
            .iter()
            .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string))
            .collect();
        let (existing_masters, existing_sidecars) = catalog_folders
            .get(&dir)
            .map(|(m, s)| (m.as_slice(), Some(s)))
            .unwrap_or((&[], None));
        let (normalized_existing, _) = crate::catalog::paired_sidecars::normalize_existing_for_dir(
            &dir,
            &names,
            existing_masters,
        );
        let pairing = crate::catalog::paired_sidecars::pair_directory(
            &normalized_existing,
            &names,
            &names,
            false,
        );
        let mut collapsed_jpegs: HashSet<String> = HashSet::new();
        let mut raw_to_sidecars: HashMap<String, Vec<PathBuf>> = HashMap::new();
        for (raw, jpeg) in &pairing.incoming_raw_jpegs {
            collapsed_jpegs.insert(jpeg.clone());
            raw_to_sidecars
                .entry(raw.clone())
                .or_default()
                .push(dir.join(jpeg));
        }
        if let Some(sidecar_map) = existing_sidecars
            && !sidecar_map.is_empty()
        {
            let existing_folded: HashSet<String> = normalized_existing
                .iter()
                .map(|m| crate::catalog::paired_sidecars::caseless_name(m))
                .collect();
            let mut disk_by_caseless: HashMap<String, Vec<&str>> = HashMap::new();
            for n in &names {
                disk_by_caseless
                    .entry(crate::catalog::paired_sidecars::caseless_name(n))
                    .or_default()
                    .push(n.as_str());
            }
            for path in &dir_files {
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let folded = crate::catalog::paired_sidecars::caseless_name(name);
                if existing_folded.contains(&folded) {
                    continue;
                }
                let Some((master_name, expected_sidecar)) = sidecar_map.get(&folded) else {
                    continue;
                };
                let master_folded = crate::catalog::paired_sidecars::caseless_name(master_name);
                let Some(owner_disk) = disk_by_caseless.get(&master_folded).and_then(|v| {
                    v.iter()
                        .find(|n| **n == master_name.as_str())
                        .copied()
                        .or_else(|| (v.len() == 1).then_some(v[0]))
                }) else {
                    continue;
                };
                // On case-sensitive volumes, do not collapse a distinct
                // case-only sibling when another entry owns the expected
                // recorded spelling (or >1 caseless siblings exist).
                let ambiguous_case_sibling = name != expected_sidecar
                    && disk_by_caseless.get(&folded).is_some_and(|v| v.len() > 1);
                if ambiguous_case_sibling {
                    continue;
                }
                collapsed_jpegs.insert(name.to_string());
                raw_to_sidecars
                    .entry(owner_disk.to_string())
                    .or_default()
                    .push(path.clone());
            }
        }
        for path in dir_files {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if collapsed_jpegs.contains(name) {
                    continue;
                }
                if let Some(sidecars) = raw_to_sidecars.remove(name) {
                    sidecars_by_raw.insert(path.clone(), sidecars);
                }
            }
            primary.push(path);
        }
    }
    primary.sort();
    (primary, sidecars_by_raw)
}

/// The photo files below `folder` (in it alone without `subfolders`), as
/// Add Folder walks; a subfolder that can't be read is in `found`.
fn walk(
    folder: &Path,
    subfolders: bool,
    cancelled: &dyn Fn() -> bool,
    files: &mut Vec<PathBuf>,
    found: &mut Vec<Found>,
) {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) => {
            found.push(Found::Unreadable {
                path: folder.to_path_buf(),
                why: format!("This folder can't be read: {e}"),
            });
            return;
        }
    };
    for entry in entries {
        if cancelled() {
            return;
        }
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() || crate::storage::is_hidden(&path) {
            continue;
        }
        if kind.is_dir() {
            if subfolders {
                walk(&path, true, cancelled, files, found);
            }
        } else if crate::storage::is_photo(&path) {
            files.push(path);
        }
    }
}

/// Reads the photo file at `path` for the import: its identity, its XMP
/// companions', and its paired `sidecar_paths`' before and after what `reader`
/// reads (its sidecar's title or rating among it), read again once if any of
/// them changed meanwhile.
fn read_photo(path: &Path, sidecar_paths: &[PathBuf], reader: &FileReader) -> Found {
    let unreadable = |why: String| Found::Unreadable {
        path: path.to_path_buf(),
        why,
    };
    let scanned = |path: &Path| file_ops::scan_file(path).map_err(|e| format!("{e:#}"));
    // The photo, then each companion and paired sidecar it carries, as they are now.
    let stamp = || -> Result<(ScannedFile, Vec<ScannedFile>, Vec<ScannedFile>), String> {
        let file = scanned(path)?;
        let companions = file_ops::import_companions(path)
            .map_err(|e| format!("A sidecar file can't be read: {e:#}"))?
            .iter()
            .map(|c| scanned(c).map_err(|why| format!("A sidecar file can't be read: {why}")))
            .collect::<Result<Vec<ScannedFile>, String>>()?;
        let sidecars = sidecar_paths
            .iter()
            .map(|s| scanned(s).map_err(|why| format!("A sidecar file can't be read: {why}")))
            .collect::<Result<Vec<ScannedFile>, String>>()?;
        Ok((file, companions, sidecars))
    };
    let mut before = match stamp() {
        Ok(stamped) => stamped,
        Err(why) => return unreadable(why),
    };
    for _ in 0..2 {
        let fields = match reader(path) {
            Ok(fields) => fields,
            Err(why) => return unreadable(why),
        };
        let after = match stamp() {
            Ok(stamped) => stamped,
            Err(why) => return unreadable(why),
        };
        if after != before {
            before = after;
            continue;
        }
        let (file, companions, sidecars) = after;
        return Found::Photo(Box::new(ImportSource {
            modified: modified_time(&file.path),
            file,
            companions,
            sidecars,
            captured: fields.captured.clone(),
            fields,
        }));
    }
    unreadable("It changed while it was read; try again once the card is idle.".into())
}

/// The local time the file at `path` was last modified, as the catalog
/// keeps a time ("2026-06-06T12:00:00.000"): what Lightroom dates a photo
/// by when it has no capture time.
fn modified_time(path: &Path) -> Option<String> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let seconds = match modified.duration_since(std::time::UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_secs()).ok()?,
        Err(before) => -i64::try_from(before.duration().as_secs()).ok()?,
    };
    let [y, m, d, h, mi, s] = crate::platform::clock::local_time(seconds)?;
    Some(format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.000"))
}

/// Reads the thumbnails of the photo files `photos` on a worker, up to
/// [`READERS`] side by side, one [`Event::ImportThumbnail`] each as it is read,
/// until `cancel` is set. No more on a network volume, as the scan has there: a
/// TIFF or PNG is decoded whole for its thumbnail, hundreds of megabytes for a
/// large one.
pub fn thumbnails(
    generation: u64,
    photos: Vec<PathBuf>,
    cancel: Arc<AtomicBool>,
    events: Sender<Event>,
    wake: crate::app::shell::host::Wake,
) {
    let repaint = wake.clone();
    crate::app::task::spawn(
        events,
        wake,
        move |events| {
            let cancelled = || cancel.load(Ordering::Relaxed);
            let readers = photos.first().and_then(|p| p.parent()).map_or(1, readers);
            let readers = readers.min(READERS);
            let read = |path: &PathBuf| {
                let image = crate::app::library::thumbnails::thumbnail_of(path, EDGE)
                    .ok()
                    .map(RgbBuffer::from_owned_rgb_image);
                let thumbnail = Thumbnail {
                    generation,
                    path: path.clone(),
                    image,
                };
                if events
                    .send(Event::ImportThumbnail(Box::new(thumbnail)))
                    .is_err()
                {
                    // Nobody is left to show the others.
                    cancel.store(true, Ordering::Relaxed);
                }
                repaint();
            };
            in_order(&photos, readers, &cancelled, read, |_| {});
        },
        // A thumbnail that can't be read is left blank.
        |_, _| {},
    );
}

/// Reads metadata ([`ImportSource`]) for newly checked top-level siblings that
/// were initially listed via `read_dir` without opening their bytes on disk.
/// Sends [`Event::ImportFound`] batches for `generation` until `cancel` is set.
pub fn read_listed(
    generation: u64,
    photos: Vec<(PathBuf, Vec<PathBuf>)>,
    reader: FileReader,
    cancel: Arc<AtomicBool>,
    events: Sender<Event>,
    wake: crate::app::shell::host::Wake,
) {
    let remaining: Arc<std::sync::Mutex<Vec<PathBuf>>> = Arc::new(std::sync::Mutex::new(
        photos.iter().map(|(p, _)| p.clone()).collect(),
    ));
    let remaining_ok = remaining.clone();
    let repaint = wake.clone();
    let failed_wake = wake.clone();
    crate::app::task::spawn(
        events,
        wake,
        move |events| {
            let cancelled = || cancel.load(Ordering::Relaxed);
            let n_readers = photos
                .first()
                .and_then(|(p, _)| p.parent())
                .map_or(1, readers);
            let read =
                |(path, sidecars): &(PathBuf, Vec<PathBuf>)| read_photo(path, sidecars, &reader);
            in_order(&photos, n_readers, &cancelled, read, |found| {
                {
                    let mut left = remaining_ok
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    let sent_paths: HashSet<&Path> = found.iter().map(path_of).collect();
                    left.retain(|p| !sent_paths.contains(p.as_path()));
                }
                if events
                    .send(Event::ImportFound(Box::new(FoundSome {
                        generation,
                        found,
                    })))
                    .is_err()
                {
                    cancel.store(true, Ordering::Relaxed);
                }
                repaint();
            });
        },
        move |events, message| {
            let left = std::mem::take(
                &mut *remaining
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
            if !left.is_empty() {
                let found = left
                    .into_iter()
                    .map(|path| Found::Unreadable {
                        path,
                        why: message.clone(),
                    })
                    .collect();
                let _ = events.send(Event::ImportFound(Box::new(FoundSome {
                    generation,
                    found,
                })));
                failed_wake();
            }
        },
    );
}

/// The thumbnails' edge, in pixels: twice what the grid shows, for
/// high-density screens.
const EDGE: u32 = 240;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sidecar_changed_while_its_photo_is_read_is_read_again() -> anyhow::Result<()> {
        let d = tempfile::tempdir()?;
        let photo = d.path().join("A.NEF");
        let sidecar = d.path().join("A.xmp");
        std::fs::write(&photo, b"a raw")?;
        std::fs::write(&sidecar, b"<x:xmpmeta>old</x:xmpmeta>")?;
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = reads.clone();
        let edited = sidecar.clone();
        // Another program saves the sidecar as its title is read, once.
        let reader: FileReader = Arc::new(move |_: &Path| {
            if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                std::fs::write(&edited, b"<x:xmpmeta>a newer one</x:xmpmeta>").ok();
            }
            Ok(NameFields::default())
        });
        let Found::Photo(source) = read_photo(&photo, &[], &reader) else {
            panic!("not read");
        };
        assert_eq!(reads.load(Ordering::SeqCst), 2);
        assert_eq!(source.companions[0], file_ops::scan_file(&sidecar)?);
        Ok(())
    }

    /// Whatever order the readers finish in, each item is given once, in
    /// order, in runs that start where the last one ended.
    #[test]
    fn items_read_side_by_side_are_given_in_order() {
        let items: Vec<u64> = (0..200).collect();
        let mut given = Vec::new();
        let mut runs = 0;
        let all = in_order(
            &items,
            READERS,
            &|| false,
            |n| {
                // Later items tend to finish first.
                std::thread::sleep(std::time::Duration::from_micros((200 - n) * 20));
                *n
            },
            |run| {
                runs += 1;
                given.extend(run);
            },
        );
        assert!(all);
        assert_eq!(given, items);
        assert!(runs > 1, "given all at once, not as read");
    }

    /// A stop is noticed before the next item, and says not all were read.
    #[test]
    fn a_stop_ends_the_reads_before_the_next_item() {
        let items: Vec<u32> = (0..100).collect();
        let stop = AtomicBool::new(false);
        let read = AtomicUsize::new(0);
        let all = in_order(
            &items,
            READERS,
            &|| stop.load(Ordering::SeqCst),
            |_| {
                if read.fetch_add(1, Ordering::SeqCst) == 9 {
                    stop.store(true, Ordering::SeqCst);
                }
            },
            |_| {},
        );
        assert!(!all);
        assert!(read.load(Ordering::SeqCst) < 10 + READERS);
    }

    /// A read that panics is the caller's panic, with its own message, as
    /// one read in turn would be: the scan's worker then says why the scan
    /// stopped.
    #[test]
    fn a_read_that_panics_is_the_callers_panic() {
        let items: Vec<u32> = (0..20).collect();
        let panicked = std::panic::catch_unwind(|| {
            in_order(
                &items,
                READERS,
                &|| false,
                |n| assert!(*n != 5, "photo 5 broke"),
                |_| {},
            )
        });
        let panic = panicked.expect_err("not the caller's");
        assert_eq!(panic.downcast_ref::<&str>(), Some(&"photo 5 broke"));
    }

    #[test]
    fn scan_selected_only_pairs_jpeg_selection_to_raw_tile() -> anyhow::Result<()> {
        let d = tempfile::tempdir()?;
        let photos_dir = d.path().join("card");
        std::fs::create_dir(&photos_dir)?;
        let raw = photos_dir.join("IMG_0001.CR3");
        let jpg = photos_dir.join("IMG_0001.JPG");
        let other = photos_dir.join("IMG_0002.JPG");
        std::fs::write(&raw, b"raw-bytes")?;
        std::fs::write(&jpg, b"jpeg-bytes-123")?;
        std::fs::write(&other, b"standalone")?;
        let cat_path = d.path().join("test.rawmakase");
        crate::catalog::Catalog::create(&cat_path)?;

        let reader: FileReader = Arc::new(|_| Ok(NameFields::default()));
        let source = Source {
            generation: 1,
            folders: vec![photos_dir],
            subfolders: false,
            treat_jpeg_separate: false,
            selected_only: Some(vec![jpg.clone()]),
            catalog: CatalogLocation::File(cat_path),
            reader,
            cancel: Arc::new(AtomicBool::new(false)),
            thumbnails: Arc::new(AtomicBool::new(false)),
            progress: Progress::default(),
        };
        let mut found = Vec::new();
        let _ = scan(&source, |_| {}, |batch| found.extend(batch));
        let photo = found
            .iter()
            .find_map(|f| match f {
                Found::Photo(p) => Some(p),
                _ => None,
            })
            .expect("paired RAW read");
        assert_eq!(photo.file.path.canonicalize()?, raw.canonicalize()?);
        assert_eq!(photo.sidecars.len(), 1);
        assert_eq!(photo.sidecars[0].path.canonicalize()?, jpg.canonicalize()?);
        assert!(photo.has_jpeg_sidecar());
        assert_eq!(photo.bytes(), 9 + 14);
        let jpg_canon = jpg.canonicalize()?;
        assert!(
            !found
                .iter()
                .any(|f| path_of(f).canonicalize().ok().as_deref() == Some(jpg_canon.as_path())),
            "paired JPEG must not appear as a separate tile"
        );
        Ok(())
    }

    #[test]
    fn scan_respects_existing_catalog_jpegs_unpaired_raws_and_symlinked_paired_jpeg()
    -> anyhow::Result<()> {
        let d = tempfile::tempdir()?;
        let real_dir = d.path().join("photos");
        std::fs::create_dir(&real_dir)?;
        let exist_jpg = real_dir.join("EXIST.JPG");
        let exist_raw = real_dir.join("EXIST.CR3");
        let solo_raw = real_dir.join("SOLO.CR3");
        let solo_jpg = real_dir.join("SOLO.JPG");
        let pair_raw = real_dir.join("PAIR.CR3");
        let pair_jpg = real_dir.join("PAIR.JPG");
        std::fs::write(&exist_jpg, b"existing-independent-jpg")?;
        std::fs::write(&solo_raw, b"existing-solo-raw")?;
        std::fs::write(&pair_raw, b"existing-paired-raw")?;
        std::fs::write(&pair_jpg, b"existing-paired-jpg")?;

        let cat_path = d.path().join("test.rawmakase");
        let mut cat = crate::catalog::Catalog::create(&cat_path)?;
        cat.add_folder(&real_dir)?;
        let pair_id = cat
            .photos()?
            .into_iter()
            .find(|p| p.filename == "PAIR.CR3")
            .unwrap()
            .id;

        // Drop new RAW beside existing independent JPEG, and new JPEG beside
        // existing unpaired RAW.
        std::fs::write(&exist_raw, b"new-raw-beside-existing-jpg")?;
        std::fs::write(&solo_jpg, b"new-jpg-beside-existing-raw")?;

        let source = Source {
            generation: 1,
            folders: vec![real_dir.clone()],
            subfolders: false,
            treat_jpeg_separate: false,
            selected_only: None,
            catalog: CatalogLocation::File(d.path().join("test.rawmakase")),
            reader: Arc::new(|_| Ok(NameFields::default())),
            cancel: Arc::new(AtomicBool::new(false)),
            thumbnails: Arc::new(AtomicBool::new(false)),
            progress: Progress::default(),
        };
        let mut found = Vec::new();
        let summary = scan(&source, |_| {}, |batch| found.extend(batch))
            .expect("not cancelled")
            .expect("ok");

        let by_name = |name: &str| {
            found.iter().find_map(|f| match f {
                Found::Photo(p)
                    if p.file.path.file_name().and_then(|n| n.to_str()) == Some(name) =>
                {
                    Some(p)
                }
                _ => None,
            })
        };
        assert!(
            by_name("EXIST.CR3").unwrap().sidecars.is_empty(),
            "new RAW must not pair already-cataloged independent EXIST.JPG"
        );
        assert!(
            by_name("EXIST.JPG").is_some(),
            "already-cataloged independent EXIST.JPG stays its own tile"
        );
        assert!(
            by_name("SOLO.JPG").is_some(),
            "newly arrived SOLO.JPG beside existing unpaired SOLO.CR3 stays importable"
        );
        let solo_jpg_canon = solo_jpg.canonicalize()?;
        assert!(
            !summary
                .in_catalog
                .keys()
                .any(|k| k.canonicalize().ok().as_deref() == Some(solo_jpg_canon.as_path())),
            "unpaired SOLO.JPG is not yet in catalog"
        );
        let pair_raw_canon = pair_raw.canonicalize()?;
        assert_eq!(
            summary.in_catalog.iter().find_map(|(k, v)| {
                (k.canonicalize().ok().as_deref() == Some(pair_raw_canon.as_path())).then_some(*v)
            }),
            Some(pair_id)
        );
        assert!(
            by_name("PAIR.CR3").unwrap().has_jpeg_sidecar() && by_name("PAIR.JPG").is_none(),
            "already-paired PAIR.JPG collapses onto PAIR.CR3"
        );

        // Opening paired PAIR.JPG via a symlinked folder resolves in_catalog
        // to PAIR.CR3's master PhotoId so the app jumps straight to Develop.
        #[cfg(unix)]
        {
            let link_dir = d.path().join("link_photos");
            std::os::unix::fs::symlink(&real_dir, &link_dir)?;
            let opened = link_dir.join("PAIR.JPG");
            let sel_source = Source {
                generation: 2,
                folders: vec![link_dir],
                subfolders: false,
                treat_jpeg_separate: false,
                selected_only: Some(vec![opened.clone()]),
                catalog: CatalogLocation::File(cat_path),
                reader: Arc::new(|_| Ok(NameFields::default())),
                cancel: Arc::new(AtomicBool::new(false)),
                thumbnails: Arc::new(AtomicBool::new(false)),
                progress: Progress::default(),
            };
            let sel_summary = scan(&sel_source, |_| {}, |_| {})
                .expect("not cancelled")
                .expect("ok");
            assert_eq!(sel_summary.in_catalog.get(&opened), Some(&pair_id));
        }

        // A catalog that cannot be opened fails the scan before publishing
        // pairing decisions instead of silently treating the folder as
        // uncataloged.
        let bad_source = Source {
            generation: 3,
            folders: vec![real_dir],
            subfolders: false,
            treat_jpeg_separate: false,
            selected_only: None,
            catalog: CatalogLocation::File(d.path().join("missing.rawmakase")),
            reader: Arc::new(|_| Ok(NameFields::default())),
            cancel: Arc::new(AtomicBool::new(false)),
            thumbnails: Arc::new(AtomicBool::new(false)),
            progress: Progress::default(),
        };
        let mut bad_found = Vec::new();
        let bad_result =
            scan(&bad_source, |_| {}, |batch| bad_found.extend(batch)).expect("not cancelled");
        assert!(bad_result.is_err(), "unopenable catalog must fail the scan");
        assert!(
            bad_found.is_empty(),
            "must not publish pairing decisions when catalog lookup fails"
        );
        Ok(())
    }
}
