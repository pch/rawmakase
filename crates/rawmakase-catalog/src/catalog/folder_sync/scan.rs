//! The filesystem side of a synchronization: lists each catalog folder in
//! scope where it is on this computer, finds the files no catalog photo
//! names, and matches them with the checksums on record. It reads files and
//! the inputs captured from the catalog, and writes nothing.
use super::{
    Addition, Choice, FileState, Missing, Move, NotChecked, SyncInputs, SyncPlan, Target, state_of,
};
use crate::catalog::ingest::{Matched, Place};
use crate::catalog::{FolderId, PhotoId, RootId};
use crate::storage::{ChecksumRead, FileChecksum, Identity};
use anyhow::Result;
use rawmakase_cancel::{Cancel, Cancelled};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// What listing one directory gave.
pub(super) enum Listing {
    /// The names of the photo files in it, and its subdirectories.
    Listed {
        files: HashSet<OsString>,
        directories: Vec<PathBuf>,
    },
    /// It isn't there.
    Absent,
    Failed(String),
}

pub(super) fn list(directory: &Path) -> Listing {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Listing::Absent,
        Err(e) => return Listing::Failed(format!("{e}")),
    };
    let mut files = HashSet::new();
    let mut directories = Vec::new();
    for entry in entries {
        let entry = match entry.and_then(|e| e.file_type().map(|t| (e, t))) {
            Ok(entry) => entry,
            Err(e) => return Listing::Failed(format!("{e}")),
        };
        let (entry, kind) = entry;
        let path = entry.path();
        if kind.is_symlink() || crate::storage::is_hidden(&path) {
            continue;
        }
        if kind.is_dir() {
            directories.push(path);
        } else if crate::storage::is_photo(&path) {
            files.insert(entry.file_name());
        }
    }
    Listing::Listed { files, directories }
}

#[cfg(test)]
thread_local! {
    /// Every present photo [`Matching::hash_present_of_size`] tried to read
    /// on this thread, so a test can count the reads a scan made.
    static PRESENT_READS: std::cell::RefCell<Vec<PhotoId>> = const {
        std::cell::RefCell::new(Vec::new())
    };
}

/// Takes the present photos this thread's scans have tried to read so far.
#[cfg(test)]
pub(in crate::catalog) fn take_present_reads() -> Vec<PhotoId> {
    PRESENT_READS.with(|reads| std::mem::take(&mut *reads.borrow_mut()))
}

/// What one unknown file matched.
enum Found {
    New,
    Copy(Vec<PhotoId>),
    /// Missing masters it may be, each verified or not.
    Moved(Vec<(PhotoId, bool)>),
    /// Missing masters it may be, while it is also a copy of a photo that
    /// is there: always the user's choice.
    Contested(Vec<(PhotoId, bool)>),
}

/// A scan its caller stopped: cancelled, not failed.
fn stopped() -> anyhow::Error {
    Cancelled::new("Synchronization stopped").into()
}

/// Scans what `inputs` covers. `online` says whether the volume of a
/// location is mounted (the app's volume checks; always true where it has
/// none); `cancel` stops the scan between files and hash chunks, and
/// `progress` is told how many files were looked at.
pub fn scan(
    inputs: &SyncInputs,
    online: &dyn Fn(&Path) -> bool,
    cancel: Cancel<'_>,
    progress: &dyn Fn(usize),
) -> Result<SyncPlan> {
    let cancelled = || cancel.is_cancelled();
    let mut plan = SyncPlan::default();
    // Every master's file, so a file a photo names is never unknown.
    let known: HashSet<PathBuf> = inputs
        .masters
        .keys()
        .filter_map(|id| inputs.path_of(*id))
        .collect();
    // Each scope folder's directory, listed once however many folders share it.
    let mut listings: HashMap<PathBuf, Listing> = HashMap::new();
    let mut scope_paths: HashSet<PathBuf> = HashSet::new();
    for id in &inputs.scope {
        let folder = &inputs.folders[id];
        match &folder.path {
            Some(path) => {
                scope_paths.insert(path.clone());
                listings.entry(path.clone()).or_insert_with(|| list(path));
            }
            None => plan.not_checked.push(NotChecked {
                path: PathBuf::from(&folder.logical),
                reason: "not on this computer".into(),
            }),
        }
    }
    let all_paths: HashSet<&PathBuf> = inputs
        .folders
        .values()
        .filter_map(|f| f.path.as_ref())
        .collect();
    // Where each scope photo is.
    let mut states: HashMap<PhotoId, FileState> = HashMap::new();
    // A photo's file listed under another spelling of its name (a case or
    // Unicode form a case-insensitive volume equates): by directory and
    // folded name.
    let mut aliases: HashSet<(PathBuf, String)> = HashSet::new();
    let in_scope: HashSet<FolderId> = inputs.scope.iter().copied().collect();
    for master in inputs.masters.values() {
        if !in_scope.contains(&master.folder) {
            continue;
        }
        let folder = &inputs.folders[&master.folder];
        let state = match folder.path.as_ref().and_then(|p| listings.get(p)) {
            None => FileState::Unavailable,
            Some(Listing::Listed { files, .. }) => {
                let name = std::ffi::OsStr::new(&master.filename);
                let path = folder.path.as_ref().map(|p| p.join(name));
                if files.contains(name) {
                    FileState::Present
                } else if path
                    .as_ref()
                    .is_some_and(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
                {
                    // Not listed by this name, yet there by it: an alias.
                    if let Some(dir) = &folder.path {
                        aliases.insert((dir.clone(), super::folded(name)));
                    }
                    FileState::Present
                } else if folder.anchor.as_deref().is_some_and(online) {
                    FileState::Missing
                } else {
                    FileState::Unavailable
                }
            }
            Some(Listing::Absent) | Some(Listing::Failed(_)) => state_of(
                inputs.path_of(master.id).as_deref(),
                folder.anchor.as_deref(),
                online,
            ),
        };
        states.insert(master.id, state);
    }
    // Folders in scope that could not be looked at, so none of their
    // photos is missing.
    for id in &inputs.scope {
        let folder = &inputs.folders[id];
        let (Some(path), Some(anchor)) = (&folder.path, &folder.anchor) else {
            continue;
        };
        let reachable = super::list_all(anchor).is_ok() && online(anchor);
        let reason = match listings.get(path) {
            Some(Listing::Absent) if !reachable => "not found; its location is offline",
            Some(Listing::Listed { .. }) if !online(anchor) => "its volume is offline",
            _ => continue,
        };
        plan.not_checked.push(NotChecked {
            path: path.clone(),
            reason: reason.into(),
        });
    }
    for (path, listing) in &listings {
        if let Listing::Failed(why) = listing {
            plan.not_checked.push(NotChecked {
                path: path.clone(),
                reason: why.clone(),
            });
        }
    }
    // Files no photo names: in the folders listed, and in directories below
    // them that no catalog folder is.
    let mut unknown: Vec<(PathBuf, (RootId, String))> = Vec::new();
    let mut new_directories: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    // The place of each directory listed: its scope folder's.
    let places: HashMap<&PathBuf, (RootId, String)> = inputs
        .scope
        .iter()
        .filter_map(|id| {
            let f = &inputs.folders[id];
            Some((f.path.as_ref()?, (f.root, f.logical.clone())))
        })
        .collect();
    // A catalog folder listed under another spelling of its name, as a
    // photo's file may be (macOS's FAT and exFAT list every name
    // decomposed): by parent directory and folded name.
    let folder_aliases: HashSet<(PathBuf, String)> = all_paths
        .iter()
        .filter_map(|p| {
            let (parent, name) = (p.parent()?, p.file_name()?);
            let Some(Listing::Listed { directories, .. }) = listings.get(parent) else {
                return None;
            };
            let aliased =
                !directories.contains(*p) && std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
            aliased.then(|| (parent.to_path_buf(), super::folded(name)))
        })
        .collect();
    let mut pending: Vec<PathBuf> = Vec::new();
    for (path, listing) in &listings {
        let Listing::Listed { files, directories } = listing else {
            continue;
        };
        unknown.extend(
            files
                .iter()
                .filter(|name| !aliases.contains(&(path.clone(), super::folded(name))))
                .map(|name| path.join(name))
                .filter(|file| !known.contains(file))
                .map(|file| (file, places[path].clone())),
        );
        pending.extend(
            directories
                .iter()
                .filter(|d| !all_paths.contains(d))
                .filter(|d| {
                    let name = super::folded(d.file_name().unwrap_or_default());
                    !folder_aliases.contains(&(path.clone(), name))
                })
                .cloned(),
        );
    }
    // Locations no scope folder is, walked as new directories are.
    pending.extend(
        inputs
            .walk
            .iter()
            .filter(|path| !listings.contains_key(*path))
            .cloned(),
    );
    while let Some(directory) = pending.pop() {
        if cancelled() {
            return Err(stopped());
        }
        match list(&directory) {
            Listing::Listed { files, directories } => {
                let files: Vec<PathBuf> = files
                    .iter()
                    .map(|name| directory.join(name))
                    .filter(|file| !known.contains(file))
                    .collect();
                if !files.is_empty() {
                    new_directories.insert(directory.clone(), files);
                }
                pending.extend(directories.into_iter().filter(|d| !all_paths.contains(d)));
            }
            Listing::Absent => {}
            Listing::Failed(reason) => plan.not_checked.push(NotChecked {
                path: directory,
                reason,
            }),
        }
    }
    for (directory, files) in new_directories {
        match inputs.matcher.place(&directory, &directory, &[]) {
            Matched::Place(Place::Folder(root, logical)) => {
                unknown.extend(files.into_iter().map(|f| (f, (root, logical.clone()))));
            }
            // Below no location: never the case below a catalog folder.
            Matched::Place(Place::New(_)) => plan.not_checked.push(NotChecked {
                path: directory,
                reason: "not in a catalog folder".into(),
            }),
            Matched::Conflict(conflict) => plan.conflicts.push(conflict),
            Matched::Ambiguous(_) => plan.ambiguous.push(directory),
        }
    }
    unknown.sort();
    // Each unknown file matched with the checksums on record.
    // Present photos without a current checksum are grouped by the size
    // their file has now, and a group is read only when an unknown file of
    // that size turns up, so a copy of one is still known as a copy.
    let mut unhashed_present_by_size: HashMap<u64, Vec<PhotoId>> = HashMap::new();
    // The size each present photo without a current checksum has now.
    let mut observed_size: HashMap<PhotoId, u64> = HashMap::new();
    if !unknown.is_empty() {
        for (id, state) in &states {
            if *state != FileState::Present {
                continue;
            }
            if cancelled() {
                return Err(stopped());
            }
            let Some(path) = inputs.path_of(*id) else {
                continue;
            };
            let Ok(now) = crate::storage::Stamp::read(&path) else {
                continue;
            };
            let current = inputs.checksums.get(id).is_some_and(|c| {
                now.size == c.identity.size && now.modified_ns == c.identity.modified_ns
            });
            if !current {
                observed_size.insert(*id, now.size);
                unhashed_present_by_size
                    .entry(now.size)
                    .or_default()
                    .push(*id);
            }
        }
    }
    let mut matcher = Matching {
        inputs,
        online,
        cancel,
        states,
        unhashed_present_by_size,
        observed_size,
        read_checksums: HashMap::new(),
        read_by_quick: HashMap::new(),
    };
    let mut found: Vec<(PathBuf, (RootId, String), Identity, Found)> = Vec::new();
    for (n, (file, place)) in unknown.into_iter().enumerate() {
        if cancelled() {
            return Err(stopped());
        }
        progress(n + 1);
        match matcher.find(&file) {
            Ok(Some((identity, what))) => found.push((file, place, identity, what)),
            Ok(None) => {}
            Err(_) if cancelled() => return Err(stopped()),
            Err(e) => plan.not_checked.push(NotChecked {
                path: file,
                reason: format!("{e:#}"),
            }),
        }
    }
    if cancelled() {
        return Err(stopped());
    }
    // A missing photo two files claim, or a file two photos claim, is the
    // user's to settle.
    let mut claims: HashMap<PhotoId, usize> = HashMap::new();
    for (_, _, _, what) in &found {
        if let Found::Moved(photos) | Found::Contested(photos) = what {
            for (photo, _) in photos {
                *claims.entry(*photo).or_default() += 1;
            }
        }
    }
    let mut choices: Vec<Vec<Move>> = Vec::new();
    let mut claimed: HashSet<PhotoId> = HashSet::new();
    for (file, place, identity, what) in found {
        let contested = matches!(what, Found::Contested(_));
        match what {
            Found::New => plan.additions.push(Addition {
                file,
                identity,
                copy_of: Vec::new(),
            }),
            Found::Copy(of) => plan.additions.push(Addition {
                file,
                identity,
                copy_of: of,
            }),
            Found::Moved(photos) | Found::Contested(photos) => {
                let moves: Vec<Move> = photos
                    .iter()
                    .filter_map(|(photo, verified)| {
                        Some(Move {
                            photo: *photo,
                            from: inputs.path_of(*photo)?,
                            to: file.clone(),
                            identity: identity.clone(),
                            verified: *verified,
                            by_name: false,
                            offline: false,
                            target: Target::Folder(place.0, place.1.clone()),
                        })
                    })
                    .collect();
                claimed.extend(moves.iter().map(|m| m.photo));
                if !contested && moves.len() == 1 && claims[&moves[0].photo] == 1 {
                    plan.moves.extend(moves);
                } else {
                    choices.push(moves);
                }
            }
        }
    }
    plan.choices = merge_choices(choices);
    plan.moves.sort_by_key(|m| (!m.verified, m.to.clone()));
    // A mount gone during the scan is no evidence of anything missing.
    for (id, state) in matcher.states.iter_mut() {
        if *state == FileState::Missing {
            let anchor = inputs.folders[&inputs.masters[id].folder].anchor.as_deref();
            if !anchor.is_some_and(online) {
                *state = FileState::Error("its volume went offline during the scan".into());
            }
        }
    }
    let mut missing: Vec<Missing> = Vec::new();
    for (id, state) in &matcher.states {
        let in_scope = in_scope.contains(&inputs.masters[id].folder);
        match state {
            FileState::Missing if in_scope && !claimed.contains(id) => {
                if let Some(path) = inputs.path_of(*id) {
                    missing.push(Missing { photo: *id, path });
                }
            }
            FileState::Error(reason) if in_scope => plan.not_checked.push(NotChecked {
                path: inputs.path_of(*id).unwrap_or_default(),
                reason: reason.clone(),
            }),
            _ => {}
        }
    }
    // A move or choice whose photo turned out not to be missing is dropped.
    let still_missing = |id: &PhotoId| matcher.states.get(id) == Some(&FileState::Missing);
    plan.moves.retain(|m| still_missing(&m.photo));
    for choice in &mut plan.choices {
        choice.options.retain(|m| still_missing(&m.photo));
    }
    plan.choices.retain(|c| !c.options.is_empty());
    missing.sort_by(|a, b| a.path.cmp(&b.path));
    plan.missing = missing;
    // Folders whose directory is gone from a location that is there.
    plan.gone_folders = inputs
        .scope
        .iter()
        .filter(|id| {
            let folder = &inputs.folders[id];
            folder
                .path
                .as_ref()
                .is_some_and(|p| matches!(listings.get(p), Some(Listing::Absent)))
                && folder.anchor.as_deref().is_some_and(|anchor| {
                    folder.path.as_deref() != Some(anchor)
                        && std::fs::read_dir(anchor).is_ok()
                        && online(anchor)
                })
        })
        .copied()
        .collect();
    // Deepest first, so a parent left empty by its child goes too.
    plan.gone_folders
        .sort_by_key(|id| std::cmp::Reverse(super::depth(&inputs.folders[id].logical)));
    // Each family acted on, as the snapshot had it.
    let acted = plan
        .moves
        .iter()
        .map(|m| m.photo)
        .chain(
            plan.choices
                .iter()
                .flat_map(|c| c.options.iter().map(|m| m.photo)),
        )
        .chain(plan.missing.iter().map(|m| m.photo));
    for id in acted {
        if let (Some(master), Some(digest)) = (inputs.masters.get(&id), inputs.digests.get(&id)) {
            plan.scanned.insert(id, (master.clone(), *digest));
        }
    }
    Ok(plan)
}

/// `choices`, those sharing a photo made one.
pub(super) fn merge_choices(choices: Vec<Vec<Move>>) -> Vec<Choice> {
    let mut merged: Vec<Vec<Move>> = Vec::new();
    for options in choices {
        let photos: BTreeSet<PhotoId> = options.iter().map(|m| m.photo).collect();
        let (mut joined, rest): (Vec<_>, Vec<_>) = merged
            .into_iter()
            .partition(|c: &Vec<Move>| c.iter().any(|m| photos.contains(&m.photo)));
        let mut group: Vec<Move> = joined.drain(..).flatten().collect();
        group.extend(options);
        merged = rest;
        merged.push(group);
    }
    merged
        .into_iter()
        .map(|options| Choice { options })
        .collect()
}

/// Matching unknown files, keeping each photo's state once worked out.
struct Matching<'a> {
    inputs: &'a SyncInputs,
    online: &'a dyn Fn(&Path) -> bool,
    cancel: Cancel<'a>,
    states: HashMap<PhotoId, FileState>,
    /// Present photos without a current checksum, by the size their file
    /// had when the scan stamped it, not read yet.
    unhashed_present_by_size: HashMap<u64, Vec<PhotoId>>,
    /// The size each present photo without a current checksum had when the
    /// scan stamped it. A photo whose size differs from an unknown file's
    /// cannot hold the same bytes, whatever its stale checksum on record says.
    observed_size: HashMap<PhotoId, u64>,
    /// Checksums of present photos read during this scan, which take the
    /// place of the ones on record.
    read_checksums: HashMap<PhotoId, FileChecksum>,
    read_by_quick: HashMap<(u64, String), Vec<PhotoId>>,
}

impl Matching<'_> {
    /// Reads the present photos of `size` without a current checksum, once
    /// per scan. A photo that changes while being read, or cannot be read,
    /// is not tried again here. When its stale checksum on record matches an
    /// unknown file of the same size, [`Matching::find`] reads it whole, so a
    /// read that fails leaves that file not checked rather than taken for a
    /// new photo or a move.
    fn hash_present_of_size(&mut self, size: u64) -> Result<()> {
        let Some(ids) = self.unhashed_present_by_size.remove(&size) else {
            return Ok(());
        };
        for id in ids {
            if !self.go_on() {
                return Err(stopped());
            }
            let Some(path) = self.inputs.path_of(id) else {
                continue;
            };
            #[cfg(test)]
            PRESENT_READS.with(|reads| reads.borrow_mut().push(id));
            match FileChecksum::read_quick(&path, |_| self.go_on()) {
                Ok(ChecksumRead::Done(quick)) => {
                    self.read_by_quick
                        .entry((quick.size, quick.quick.clone()))
                        .or_default()
                        .push(id);
                    self.read_checksums.insert(id, quick);
                }
                Ok(ChecksumRead::Changed) | Err(_) => {}
                Ok(ChecksumRead::Cancelled) => return Err(stopped()),
            }
        }
        Ok(())
    }
    /// Where master `id`'s file stands; one outside the scope is checked
    /// on its own, by the same rules.
    fn state(&mut self, id: PhotoId) -> FileState {
        if let Some(state) = self.states.get(&id) {
            return state.clone();
        }
        let anchor = self
            .inputs
            .masters
            .get(&id)
            .and_then(|m| self.inputs.folders.get(&m.folder))
            .and_then(|f| f.anchor.clone());
        let state = state_of(
            self.inputs.path_of(id).as_deref(),
            anchor.as_deref(),
            self.online,
        );
        self.states.insert(id, state.clone());
        state
    }
    fn go_on(&self) -> bool {
        !self.cancel.is_cancelled()
    }
    /// The full SHA-256 of `path`, if it can be read whole and unchanged.
    fn full(&self, path: &Path) -> Result<Option<String>> {
        Ok(match FileChecksum::read_full(path, |_| self.go_on())? {
            ChecksumRead::Done(c) => c.full,
            ChecksumRead::Changed => None,
            ChecksumRead::Cancelled => return Err(stopped()),
        })
    }
    /// What `file` is: new, a copy, or a photo moved. `None` when it changed
    /// while being read.
    fn find(&mut self, file: &Path) -> Result<Option<(Identity, Found)>> {
        let quick = match FileChecksum::read_quick(file, |_| self.go_on())? {
            ChecksumRead::Done(quick) => quick,
            ChecksumRead::Changed => return Ok(None),
            ChecksumRead::Cancelled => return Err(stopped()),
        };
        let identity = quick.identity.clone();
        self.hash_present_of_size(quick.size)?;
        let quick_key = (quick.size, quick.quick.clone());
        let mut hits: BTreeSet<PhotoId> = BTreeSet::new();
        for by_quick in [&self.inputs.by_quick, &self.read_by_quick] {
            if let Some(ids) = by_quick.get(&quick_key) {
                hits.extend(ids);
            }
        }
        if let Some(ids) = self
            .inputs
            .by_edit
            .get(&(identity.size, identity.prefix_hash.clone()))
        {
            hits.extend(ids);
        }
        let mut full: Option<Option<String>> = None;
        let mut missing: Vec<(PhotoId, bool)> = Vec::new();
        let mut present: Vec<PhotoId> = Vec::new();
        for id in hits {
            let stored = match self.read_checksums.get(&id) {
                Some(read) => Some(read.clone()),
                None if self
                    .observed_size
                    .get(&id)
                    .is_some_and(|&size| size != quick.size) =>
                {
                    continue;
                }
                None => self.inputs.checksums.get(&id).cloned(),
            };
            let stored = stored.as_ref();
            // A quick hash on record that differs rules it out.
            if stored.is_some_and(|c| c.size != quick.size || c.quick != quick.quick) {
                continue;
            }
            let stored_full = stored.and_then(|c| c.full.clone());
            match self.state(id) {
                FileState::Missing => match stored_full {
                    Some(theirs) => {
                        let ours = match &full {
                            Some(f) => f.clone(),
                            None => full.insert(self.full(file)?).clone(),
                        };
                        if ours.as_deref() == Some(theirs.as_str()) {
                            missing.push((id, true));
                        }
                    }
                    None => missing.push((id, false)),
                },
                FileState::Present => {
                    let path = self.inputs.path_of(id);
                    // Only a checksum of the file as it is now counts.
                    let current = stored.zip(path.as_deref()).is_some_and(|(c, p)| {
                        crate::storage::Stamp::read(p).is_ok_and(|now| {
                            now.size == c.identity.size && now.modified_ns == c.identity.modified_ns
                        })
                    });
                    let theirs = match (stored_full.filter(|_| current), &path) {
                        (Some(theirs), _) => Some(theirs),
                        (None, Some(path)) => self.full(path)?,
                        (None, None) => None,
                    };
                    let ours = match &full {
                        Some(f) => f.clone(),
                        None => full.insert(self.full(file)?).clone(),
                    };
                    if theirs.is_some() && ours == theirs {
                        present.push(id);
                    }
                }
                // A photo that may still be where it was is never moved.
                FileState::Unavailable | FileState::Error(_) => {}
            }
        }
        let found = match (missing.is_empty(), present.is_empty()) {
            (true, true) => Found::New,
            (true, false) => Found::Copy(present),
            (false, true) => Found::Moved(missing),
            // A present match competes: the user decides, never the scan.
            (false, false) => Found::Contested(missing),
        };
        Ok(Some((identity, found)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn add_folder_and_synchronize_folder_take_the_same_photos() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let photos = [
            "A.NEF", "b.dng", "C.jpg", "D.JPG", "E.jpeg", "F.JPEG", "G.png", "H.PNG", "I.tif",
            "J.TIF", "K.tiff", "L.Tiff", "M.heic", "N.webp", "O.avif", "P.jxl", "Q2.WEBP",
            "R2.Avif", "S2.JXL", "T2.HEIC", "U2.heif", "V2.HIF",
        ];
        let others = [
            "A.NEF.xmp",
            "C.xmp",
            "M.heic.xmp",
            "Q.gif",
            "R.psd",
            "S.mov",
            "T.txt",
            "noextension",
            ".U.jpg",
            "._A.NEF",
            "._C.jpg",
        ];
        for name in photos.iter().chain(&others) {
            std::fs::write(dir.path().join(name), b"synthetic")?;
        }
        std::fs::create_dir(dir.path().join("sub.jpg"))?;
        std::fs::write(dir.path().join("sub.jpg").join("V.png"), b"synthetic")?;
        std::fs::create_dir(dir.path().join(".hidden"))?;
        std::fs::write(dir.path().join(".hidden").join("W.jpg"), b"synthetic")?;

        let expected: HashSet<OsString> = photos.iter().map(OsString::from).collect();
        let Listing::Listed { files, directories } = list(dir.path()) else {
            panic!("the folder is there");
        };
        assert_eq!(files, expected);
        assert_eq!(directories, [dir.path().join("sub.jpg")]);

        let mut walked: Vec<_> = crate::catalog::ingest::walk(dir.path())?
            .into_iter()
            .map(|p| p.strip_prefix(dir.path()).unwrap().to_path_buf())
            .collect();
        walked.sort();
        let mut expected: Vec<_> = photos.iter().map(PathBuf::from).collect();
        expected.push(PathBuf::from("sub.jpg").join("V.png"));
        expected.sort();
        assert_eq!(walked, expected);
        Ok(())
    }
}
