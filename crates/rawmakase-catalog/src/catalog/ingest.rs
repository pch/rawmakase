//! Adding a folder of photos to the catalog, with the edits they got from
//! releases that saved them beside the photo.
use super::db::{Reads, Write, is_storage_error, sql};
use super::locations::{FolderLocation, join, logical_from_os, resolve_in};
use super::value::row;
use super::{Catalog, FolderId, PhotoId, RootId};
use crate::model::recipe::Recipe;
use anyhow::{Context, Result, ensure};
use rawmakase_cancel::Cancel;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Existing catalog master filenames and already-paired sidecars
/// (`caseless(expected_name) -> (master_filename, expected_name)`) for one
/// directory.
pub type FolderCatalogSidecars = (Vec<String>, HashMap<String, (String, String)>);

/// What adding a folder did.
#[derive(Debug, Default)]
pub struct Added {
    /// Photos added.
    pub added: usize,
    /// Sidecars that could not be read.
    pub report: super::SidecarReport,
    /// Folders not added: a location on this computer says their photos are
    /// elsewhere.
    pub conflicts: Vec<Conflict>,
    /// Folders that equally specific locations claim. Nothing is added
    /// until one of the options is chosen for each.
    pub ambiguous: Vec<Ambiguity>,
    /// Files left out because Import Photos is copying them there and
    /// hasn't added them yet.
    pub importing: Vec<PathBuf>,
}
/// A folder on disk not added because its catalog folder is elsewhere on
/// this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub directory: PathBuf,
    pub root: RootId,
    /// The catalog folder it would have been, by logical path.
    pub relative: String,
    /// Where that folder is on this computer.
    pub located: PathBuf,
}
impl Conflict {
    pub fn message(&self) -> String {
        format!(
            "{} is linked to {} on this computer; {} was not added",
            if self.relative.is_empty() {
                "Its root folder"
            } else {
                &self.relative
            },
            self.located.display(),
            self.directory.display()
        )
    }
}
/// Folders on disk that more than one location on this computer contains
/// equally closely.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ambiguity {
    pub directories: Vec<PathBuf>,
    pub options: Vec<FolderLocation>,
}
/// The answer to an `Ambiguity`: which of its options the folders are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub options: Vec<FolderLocation>,
    pub chosen: FolderLocation,
}
/// What adding files a source reported did ([`Catalog::import_files`]).
#[derive(Debug, Default)]
pub struct FilesAdded {
    /// The files added, as resolved; the other files placed were in the
    /// catalog already.
    pub added: Vec<PathBuf>,
    /// Paired JPEG sidecars attached to existing catalog RAW masters without
    /// inserting new `photos` rows.
    pub sidecars_attached: Vec<PathBuf>,
    /// Sidecars that could not be read.
    pub report: super::SidecarReport,
    /// The files the catalog has now, added or already there, as reported,
    /// beside the file each resolved to (for a paired JPEG sidecar, its master
    /// RAW's path).
    pub placed: Vec<(PathBuf, PathBuf)>,
    /// The files not added, as reported, with why.
    pub refused: Vec<(PathBuf, FileRefusal)>,
}
/// What [`Catalog::insert`] did.
#[derive(Debug, Default)]
pub(in crate::catalog) struct Inserted {
    /// The files added.
    pub added: Vec<PathBuf>,
    /// Paired JPEG sidecars attached to existing catalog RAW masters.
    pub sidecars_attached: Vec<PathBuf>,
    /// Maps each paired JPEG path to its master RAW's path (new or existing).
    pub paired_to_master: HashMap<PathBuf, PathBuf>,
    /// Sidecars that could not be read.
    pub report: super::SidecarReport,
    /// Files left out because an unresolved Import Photos will publish them.
    pub importing: Vec<PathBuf>,
    /// Split additions skipped because their master changed or was busy.
    pub skipped: Vec<(PathBuf, String)>,
}
/// One photo file requested for an in-place Import Photos ("Add") run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddImportFile {
    pub path: PathBuf,
    /// Capture time already read by the scan, if any.
    pub captured: Option<String>,
    /// File size already read by the scan, if any.
    pub size: Option<u64>,
    /// File identity read by the scan, when available: validated against the
    /// live file before reusing cached `captured` / `size`.
    pub identity: Option<crate::storage::Identity>,
    /// Paired non-XMP sidecar extensions discovered beside this RAW during scan
    /// (for example `["JPG"]`), validated and attached atomically when added.
    pub paired_sidecars: Vec<String>,
}
/// Everything an in-place Import Photos ("Add") plan or run needs, captured
/// once when requested.
#[derive(Clone, Debug)]
pub struct AddImportRequest {
    /// The checked photo files to add in place, in their original locations.
    pub files: Vec<AddImportFile>,
    /// Optional chosen source folder when browsing a folder (with or without
    /// subfolders): unplaced directories below it share this folder as one new
    /// root. When `None` (for example, files opened from multiple folders),
    /// each unplaced parent directory becomes its own root.
    pub root_folder: Option<PathBuf>,
    /// Answers to ambiguous catalog folder locations on this computer.
    pub choices: Vec<Choice>,
    /// Preferences' metadata defaults and Stack Camera Bursts.
    pub defaults: super::NewPhotoDefaults,
    /// Apply During Import metadata (Creator, Copyright, Keywords).
    pub apply: super::file_ops::ImportMetadata,
    /// Don't Import Suspected Duplicates.
    pub skip_duplicates: bool,
}
/// One photo in an [`AddImportPlan`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedAddPhoto {
    pub source: PathBuf,
    /// Whether this photo will be added in place.
    pub will_add: bool,
    /// Already in the catalog at this exact path.
    pub already_in_catalog: bool,
    /// Suspected duplicate (when checked against catalog signatures or earlier
    /// files in the same import).
    pub duplicate: Option<super::file_ops::Duplicate>,
    /// Why this photo will not be added, if skipped.
    pub skipped: Option<String>,
}
/// What an in-place Import Photos ("Add") run will do, for the dialog preview.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddImportPlan {
    pub photos: Vec<PlannedAddPhoto>,
    /// Why nothing can be added (for example, invalid keywords).
    pub refused: Option<String>,
    /// First unresolved catalog-location ambiguity, if any.
    pub ambiguous: Option<Ambiguity>,
    /// New root folders that will be added to the catalog.
    pub new_roots: Vec<PathBuf>,
}
impl AddImportPlan {
    /// Whether this plan can run: nothing refused or ambiguous, and at least
    /// one photo to add.
    pub fn can_run(&self) -> bool {
        self.refused.is_none() && self.ambiguous.is_none() && self.photos.iter().any(|p| p.will_add)
    }
    /// How many photos this plan will add.
    pub fn add_count(&self) -> usize {
        self.photos.iter().filter(|p| p.will_add).count()
    }
}
/// What an in-place Import Photos ("Add") run did.
#[derive(Debug, Default)]
pub struct AddImportOutcome {
    /// The catalog ids of the photos added, in insertion order.
    pub added: Vec<PhotoId>,
    /// The canonical paths of the photos added, matching [`Self::added`].
    pub added_paths: Vec<PathBuf>,
    /// Paired JPEG paths attached as `photo_sidecars` onto existing catalog RAW
    /// masters without inserting new `photos` rows.
    pub sidecars_attached: Vec<PathBuf>,
    /// Files skipped with the reason why.
    pub skipped: Vec<(PathBuf, String)>,
    /// Sidecars that could not be read or were ignored.
    pub report: super::SidecarReport,
    /// Whether the run was cancelled before writing to the catalog.
    pub stopped: bool,
}
/// Why [`Catalog::import_files`] didn't add a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileRefusal {
    /// It isn't there, or isn't a file.
    NotFound,
    /// It isn't a file the catalog reads as a photo, or it is hidden.
    NotAPhoto,
    /// It isn't inside the folder given.
    OutsideFolder,
    /// Its folder's catalog folder is elsewhere on this computer.
    LinkedElsewhere,
    /// More than one location claims its folder.
    Ambiguous,
}
/// What added a batch of photos.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::catalog) enum ImportKind {
    Add,
    Sync,
    /// Import Photos' copies.
    Copy,
    /// Import from Another Catalog's photos: added from that catalog, not
    /// from their files.
    Catalog,
}
impl ImportKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Sync => "sync",
            Self::Copy => "copy",
            Self::Catalog => "catalog",
        }
    }
}
/// Starts a batch of photos added by `kind`, in `w`'s transaction: Previous
/// Import from now on.
pub(in crate::catalog) fn new_batch(w: &mut Write<'_>, kind: ImportKind) -> Result<i64> {
    w.insert_returning_id(
        sql!("INSERT INTO import_batches(kind) VALUES(?) RETURNING id"),
        &[&kind.as_str()],
    )
}
/// The longest gap between two frames of a burst whose camera didn't number
/// them (Canon's and Nikon's continuous drive), for Stack Camera Bursts when
/// adding photos: kept with the batch, the input its stacking takes.
pub const IMPORT_BURST_SECONDS: f64 = 2.;

/// A batch added with Stack Camera Bursts whose bursts aren't stacked yet.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingBurstStacks {
    pub batch: i64,
    /// The longest gap between frames a camera didn't number.
    pub seconds: f64,
    /// The batch's photos still in the catalog.
    pub photos: Vec<PhotoId>,
}

impl Catalog {
    /// The batches added with Stack Camera Bursts whose bursts are still to
    /// be stacked, oldest first: kept until stacked, across restarts.
    pub fn pending_burst_stacks(&self) -> Result<Vec<PendingBurstStacks>> {
        row! {
            struct Pending {
                batch: i64,
                seconds: f64,
            }
        }
        row! {
            struct Member {
                batch: i64,
                photo: PhotoId,
            }
        }
        self.db.snapshot(|s| {
            let pending: Vec<Pending> = s.read(
                sql!("SELECT batch, seconds FROM import_burst_stacks ORDER BY batch"),
                &[],
            )?;
            let members: Vec<Member> = s.read(
                sql!(
                    "SELECT i.batch, i.photo FROM photo_imports i
                     JOIN import_burst_stacks b ON b.batch = i.batch
                     ORDER BY i.photo"
                ),
                &[],
            )?;
            let mut photos: HashMap<i64, Vec<PhotoId>> = HashMap::new();
            for m in members {
                photos.entry(m.batch).or_default().push(m.photo);
            }
            Ok(pending
                .into_iter()
                .map(|p| PendingBurstStacks {
                    batch: p.batch,
                    seconds: p.seconds,
                    photos: photos.remove(&p.batch).unwrap_or_default(),
                })
                .collect())
        })
    }
    /// Lightroom's Previous Import: the photos the last Add Photo Folder or
    /// Synchronize added that are still in the catalog.
    pub fn previous_import(&self) -> Result<Vec<PhotoId>> {
        self.db.read(
            sql!(
                "SELECT photo FROM photo_imports
                 WHERE batch = (SELECT max(id) FROM import_batches)"
            ),
            &[],
        )
    }
}
/// Where the directories of files found on disk go in the catalog.
#[derive(Default)]
pub(in crate::catalog) struct Placed {
    pub(in crate::catalog) places: HashMap<PathBuf, Place>,
    /// Directories not placed: their catalog folder is elsewhere here.
    pub(in crate::catalog) conflicts: Vec<Conflict>,
    /// Directories not placed until one of their options is chosen.
    pub(in crate::catalog) ambiguous: Vec<Ambiguity>,
}
/// Where a folder on disk goes in the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::catalog) enum Place {
    /// A folder of an existing root, by logical path.
    Folder(RootId, String),
    /// A folder of the root the added folder becomes, by logical path.
    New(String),
}
/// Where one file in an in-place Add import goes in the catalog.
#[derive(Clone, Debug, PartialEq, Eq)]
enum AddPlace {
    Folder(RootId, String),
    NewRoot(PathBuf, String),
}
/// One file ready to be added by [`Catalog::execute_add_import`].
type PreparedAddItem = (
    PathBuf,
    AddPlace,
    Option<String>,
    Option<crate::storage::Identity>,
    Vec<String>,
);

/// Read-only preparation for [`Catalog::plan_add_import`] and
/// [`Catalog::execute_add_import`].
struct PreparedAddImport {
    plan: AddImportPlan,
    to_add: Vec<PreparedAddItem>,
}

impl Catalog {
    #[cfg(any(test, feature = "test-support"))]
    pub fn add_folder(&mut self, folder: &Path) -> Result<usize> {
        Ok(self.add_folder_with(folder, &Default::default())?.0)
    }
    /// Lightroom's Remove for a folder: `folders` leave the catalog with
    /// their photos (and those photos' virtual copies), edits and metadata,
    /// and a root left without folders goes too. Nothing on disk is touched.
    /// Returns the photos removed; their ids are never given to new photos.
    pub fn remove_folders(&mut self, folders: &[FolderId]) -> Result<Vec<PhotoId>> {
        self.db.write_immediate(|w| remove_folders(w, folders))
    }
    /// Removes root `root` from the catalog when it has no folder left (a
    /// folder put in the Trash or moved to another root took its last one);
    /// nothing on disk is touched. Returns whether it was removed.
    pub fn remove_empty_root(&mut self, root: RootId) -> Result<bool> {
        self.db.write_immediate(|w| {
            let left: Option<FolderId> =
                w.read_optional(sql!("SELECT id FROM folders WHERE root=?"), &[&root])?;
            if left.is_some() {
                return Ok(false);
            }
            w.execute(sql!("DELETE FROM folder_locations WHERE root=?"), &[&root])?;
            Ok(w.execute(sql!("DELETE FROM roots WHERE id=?"), &[&root])? == 1)
        })
    }
    /// `import_folder` for callers that can't ask which location a folder
    /// belongs to: they get an error instead.
    pub fn add_folder_with(
        &mut self,
        folder: &Path,
        defaults: &super::NewPhotoDefaults,
    ) -> Result<(usize, super::SidecarReport)> {
        let added = self.import_folder(folder, defaults, &[])?;
        ensure!(
            added.ambiguous.is_empty(),
            "Choose which folder of the catalog {} is",
            added.ambiguous[0].directories[0].display()
        );
        Ok((added.added, added.report))
    }
    /// Adds a folder's new photos with the metadata of their XMP sidecars and
    /// of the XMP inside their files, then the default Creator and
    /// Copyright where neither the file nor its sidecar has one. Photos
    /// already in the catalog are left alone; Read Metadata from Files reads
    /// theirs.
    ///
    /// Each folder found on disk, the one chosen and every one below it, is
    /// matched with this computer's locations (see `locations`): it joins the
    /// catalog folder of the most specific location containing it, if that
    /// folder is found there; a folder no location contains goes under a new
    /// root, the folder chosen. `choices` settle the ambiguous ones of an
    /// earlier call.
    pub fn import_folder(
        &mut self,
        folder: &Path,
        defaults: &super::NewPhotoDefaults,
        choices: &[Choice],
    ) -> Result<Added> {
        let folder = folder.canonicalize()?;
        let files = walk(&folder)?;
        let placed = self.place(&files, &folder, choices)?;
        let mut result = Added {
            conflicts: placed.conflicts,
            ..Default::default()
        };
        if !placed.ambiguous.is_empty() {
            result.ambiguous = placed.ambiguous;
            return Ok(result);
        }
        if let Some(Inserted {
            added,
            report,
            importing,
            ..
        }) = self.insert(
            &folder,
            files,
            &placed.places,
            defaults,
            ImportKind::Add,
            || true,
        )? {
            (result.added, result.report, result.importing) = (added.len(), report, importing);
        }
        Ok(result)
    }
    /// Adds `files`, found complete in or below `folder` (a watched folder, a
    /// tethered camera's), as `import_folder` adds that folder's new photos:
    /// each file's folder placed by this computer's locations, a folder no
    /// location contains going under a new root, `folder`, and the photos
    /// added in one transaction, as one import batch, with what their files
    /// hold. Files already in the catalog are left alone and listed as
    /// placed, so a file reported twice is added once. A file whose folder
    /// is ambiguous or linked elsewhere is refused, not asked about: Add
    /// Folder… asks.
    ///
    /// `begin` is asked once, after the files are read and before anything
    /// is written: when it says no (the report was withdrawn while the files
    /// were read), nothing is written and `None` is returned. It is asked
    /// even when every file is in the catalog already.
    pub fn import_files(
        &mut self,
        folder: &Path,
        files: &[PathBuf],
        defaults: &super::NewPhotoDefaults,
        begin: impl FnOnce() -> bool,
    ) -> Result<Option<FilesAdded>> {
        self.import_files_with(folder, files, &[], defaults, begin)
    }
    /// [`Self::import_files`], each file of `starting` that it adds getting
    /// that recipe as its catalog edit, in the same transaction: Merge to
    /// HDR's starting edit. A file the catalog has already keeps its edit. A
    /// starting edit that can't be stored fails the import, with nothing
    /// written.
    pub fn import_files_with(
        &mut self,
        folder: &Path,
        files: &[PathBuf],
        starting: &[(PathBuf, Recipe)],
        defaults: &super::NewPhotoDefaults,
        begin: impl FnOnce() -> bool,
    ) -> Result<Option<FilesAdded>> {
        let folder = folder.canonicalize()?;
        let mut result = FilesAdded::default();
        // Each file as reported, and the file it is.
        let mut found: Vec<(PathBuf, PathBuf)> = Vec::new();
        for reported in files {
            let refusal = match reported.canonicalize() {
                Err(_) => Some(FileRefusal::NotFound),
                Ok(file) if !file.is_file() => Some(FileRefusal::NotFound),
                Ok(file) if !file.starts_with(&folder) => Some(FileRefusal::OutsideFolder),
                Ok(file)
                    if !crate::storage::is_photo(&file)
                        || file.strip_prefix(&folder).is_ok_and(|inside| {
                            inside
                                .iter()
                                .any(|part| crate::storage::is_hidden(Path::new(part)))
                        }) =>
                {
                    Some(FileRefusal::NotAPhoto)
                }
                Ok(file) => {
                    if !found.iter().any(|(_, f)| *f == file) {
                        found.push((reported.clone(), file));
                    }
                    None
                }
            };
            if let Some(refusal) = refusal {
                result.refused.push((reported.clone(), refusal));
            }
        }
        let resolved: Vec<PathBuf> = found.iter().map(|(_, file)| file.clone()).collect();
        let placed = self.place(&resolved, &folder, &[])?;
        let unplaced = |file: &Path| -> Option<FileRefusal> {
            let directory = file.parent()?;
            if placed.conflicts.iter().any(|c| c.directory == directory) {
                Some(FileRefusal::LinkedElsewhere)
            } else if placed
                .ambiguous
                .iter()
                .any(|a| a.directories.iter().any(|d| d == directory))
            {
                Some(FileRefusal::Ambiguous)
            } else {
                None
            }
        };
        for (reported, file) in found {
            match unplaced(&file) {
                Some(refusal) => result.refused.push((reported, refusal)),
                None if file.parent().is_some_and(|d| placed.places.contains_key(d)) => {
                    result.placed.push((reported, file));
                }
                // Every directory is placed, in conflict or ambiguous.
                None => result.refused.push((reported, FileRefusal::NotFound)),
            }
        }
        let to_add: Vec<PathBuf> = result.placed.iter().map(|(_, file)| file.clone()).collect();
        // A report of files the catalog has already (including paired sidecars
        // already recorded on a master) starts no batch, which would empty
        // Previous Import. Also resolve any already-paired JPEG sidecars in
        // `result.placed` to their master RAW's path.
        let (any_new, existing_sidecar_masters) = self.db.snapshot(|s| {
            let mut any_new = false;
            let mut masters: HashMap<PathBuf, PathBuf> = HashMap::new();
            for file in &to_add {
                let place = file.parent().and_then(|d| placed.places.get(d));
                match place {
                    Some(Place::Folder(root, logical)) => {
                        if known_in_photos(s, *root, logical, file)? {
                            continue;
                        }
                        let parent = crate::storage::parent_dir(file);
                        if let Some(master_id) =
                            known_photo_id_on_disk(s, *root, logical, parent, file)?
                        {
                            let master_name: Option<String> = s.read_optional(
                                sql!("SELECT filename FROM photos WHERE id=?"),
                                &[&master_id],
                            )?;
                            if let Some(master_name) = master_name
                                && let Some(dir) = file.parent()
                            {
                                masters.insert(file.clone(), dir.join(master_name));
                            }
                            continue;
                        }
                        if known_in_photos_or_sidecars(s, *root, logical, file, &[])? {
                            continue;
                        }
                        any_new = true;
                    }
                    Some(_) => any_new = true,
                    None => {}
                }
            }
            Ok((any_new, masters))
        })?;
        for (_, file) in &mut result.placed {
            if let Some(master) = existing_sidecar_masters.get(file) {
                *file = master.clone();
            }
        }
        if !any_new {
            return Ok(begin().then_some(result));
        }
        // A file an unresolved Import Photos will publish isn't added half
        // imported; the activity lock keeps a running import out, so this is
        // one a stopped or failed import left to recover.
        let computer = self.opener.computer.id.clone();
        // Only a file that would be added: one the catalog has is left alone.
        let new_reserved = self.db.snapshot(|s| {
            let reserved = super::file_ops::reserved_for_import(s, &computer)?;
            for file in &to_add {
                if !reserved.contains(&super::sidecar::caseless(file.as_os_str())) {
                    continue;
                }
                match file.parent().and_then(|d| placed.places.get(d)) {
                    Some(Place::Folder(root, logical))
                        if known_in_photos_or_sidecars(s, *root, logical, file, &[])? => {}
                    _ => return Ok(Some(file.clone())),
                }
            }
            Ok(None)
        })?;
        if let Some(file) = new_reserved {
            anyhow::bail!(
                "{} is being imported by Import Photos; finish or recover that import first",
                file.display()
            );
        }
        // Each starting edit by the file it resolves to.
        let starting: HashMap<PathBuf, &Recipe> = starting
            .iter()
            .filter_map(|(file, recipe)| Some((file.canonicalize().ok()?, recipe)))
            .collect();
        let Some(Inserted {
            added,
            sidecars_attached,
            paired_to_master,
            report,
            ..
        }) = self.insert_with_options(
            &folder,
            to_add,
            &placed.places,
            &starting,
            defaults,
            ImportKind::Add,
            false,
            &HashMap::new(),
            &HashMap::new(),
            &HashSet::new(),
            &HashSet::new(),
            begin,
        )?
        else {
            return Ok(None);
        };
        for (_, file) in &mut result.placed {
            if let Some(master) = paired_to_master.get(file) {
                *file = master.clone();
            }
        }
        (result.added, result.sidecars_attached, result.report) =
            (added, sidecars_attached, report);
        Ok(Some(result))
    }
    /// Which of `paths` are already in this catalog at their exact location on
    /// this computer, returning each matching master [`PhotoId`] (or `None`
    /// when not in the catalog). Canonicalizes each unique parent directory at
    /// most once and reads the catalog in a single snapshot.
    pub fn known_paths(&self, paths: &[PathBuf]) -> Result<Vec<Option<PhotoId>>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let matcher = Matcher::new(self)?;
        let mut canon_dirs: HashMap<PathBuf, PathBuf> = HashMap::new();
        let mut placed_dirs: HashMap<PathBuf, Vec<(RootId, String)>> = HashMap::new();
        for path in paths {
            let parent = crate::storage::parent_dir(path);
            let canon_dir = canon_dirs
                .entry(parent.to_path_buf())
                .or_insert_with(|| {
                    parent
                        .canonicalize()
                        .unwrap_or_else(|_| parent.to_path_buf())
                })
                .clone();
            placed_dirs.entry(canon_dir.clone()).or_insert_with(|| {
                match matcher.place(&canon_dir, &canon_dir, &[]) {
                    Matched::Place(Place::Folder(root, logical)) => vec![(root, logical)],
                    Matched::Ambiguous(options) => {
                        let mut targets = Vec::new();
                        for opt in &options {
                            if let Matched::Place(Place::Folder(root, logical)) = matcher.place(
                                &canon_dir,
                                &canon_dir,
                                &[Choice {
                                    options: options.clone(),
                                    chosen: opt.clone(),
                                }],
                            ) {
                                targets.push((root, logical));
                            }
                        }
                        targets
                    }
                    Matched::Place(Place::New(_)) | Matched::Conflict(_) => Vec::new(),
                }
            });
        }
        self.db.snapshot(|s| {
            let mut result = Vec::with_capacity(paths.len());
            for path in paths {
                let parent = crate::storage::parent_dir(path);
                let canon_dir = canon_dirs.get(parent);
                let id = match canon_dir.and_then(|dir| placed_dirs.get(dir)) {
                    Some(targets) => {
                        let mut found = None;
                        for (root, logical) in targets {
                            if let Some(id) = known_photo_id_on_disk(
                                s,
                                *root,
                                logical,
                                canon_dir.map(PathBuf::as_path).unwrap_or(parent),
                                path,
                            )? {
                                found = Some(id);
                                break;
                            }
                        }
                        found
                    }
                    None => None,
                };
                result.push(id);
            }
            Ok(result)
        })
    }
    /// Whether `path`'s filename is already claimed in its placed catalog
    /// folder(s) by any `photos` row or any master's `photo_sidecars` row
    /// (matching by `sidecar::caseless`, purely in the catalog, without
    /// requiring `path` to exist on disk). Used before publishing a new
    /// derivative file such as **Edit In › Edit a Copy**.
    pub fn has_claimed_name(&self, path: &Path) -> Result<bool> {
        let Some(target_name) = path.file_name() else {
            return Ok(false);
        };
        let parent = crate::storage::parent_dir(path);
        let canon_dir = parent
            .canonicalize()
            .unwrap_or_else(|_| parent.to_path_buf());
        let matcher = Matcher::new(self)?;
        let targets = match matcher.place(&canon_dir, &canon_dir, &[]) {
            Matched::Place(Place::Folder(root, logical)) => vec![(root, logical)],
            Matched::Ambiguous(options) => {
                let mut targets = Vec::new();
                for opt in &options {
                    if let Matched::Place(Place::Folder(root, logical)) = matcher.place(
                        &canon_dir,
                        &canon_dir,
                        &[Choice {
                            options: options.clone(),
                            chosen: opt.clone(),
                        }],
                    ) {
                        targets.push((root, logical));
                    }
                }
                targets
            }
            Matched::Place(Place::New(_)) | Matched::Conflict(_) => return Ok(false),
        };
        let want = super::sidecar::caseless(target_name);
        row! {
            struct SidecarRow {
                filename: String,
                extension: String,
            }
        }
        self.db.snapshot(|s| {
            for (root, logical) in targets {
                let filenames: Vec<String> = s.read(
                    sql!(
                        "SELECT filename FROM photos WHERE folder IN
                         (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
                          WHERE f.root=? AND p.path=?)"
                    ),
                    &[&root, &logical],
                )?;
                if filenames
                    .iter()
                    .any(|name| super::sidecar::caseless(std::ffi::OsStr::new(name)) == want)
                {
                    return Ok(true);
                }
                let sidecars: Vec<SidecarRow> = s.read(
                    sql!(
                        "SELECT p.filename, s.extension
                         FROM photos p
                         JOIN photo_sidecars s ON s.photo = p.id
                         WHERE p.master_id IS NULL AND p.folder IN
                         (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
                          WHERE f.root=? AND p.path=?)"
                    ),
                    &[&root, &logical],
                )?;
                if sidecars.iter().any(|row| {
                    super::paired_sidecars::sidecar_filename(&row.filename, &row.extension)
                        .is_some_and(|name| {
                            super::sidecar::caseless(std::ffi::OsStr::new(&name)) == want
                        })
                }) {
                    return Ok(true);
                }
            }
            Ok(false)
        })
    }
    /// For each directory in `dirs` that maps to an existing catalog folder on
    /// this computer, returns `(master_filenames, existing_sidecars)` where
    /// `existing_sidecars` maps `caseless(expected_sidecar_name)` to
    /// `(master_filename, expected_sidecar_name)`. Uncataloged directories are
    /// omitted with zero database queries.
    pub fn folder_masters_and_sidecars(
        &self,
        dirs: &[PathBuf],
    ) -> Result<HashMap<PathBuf, FolderCatalogSidecars>> {
        if dirs.is_empty() {
            return Ok(HashMap::new());
        }
        let matcher = Matcher::new(self)?;
        let mut dir_targets: Vec<(PathBuf, Vec<(RootId, String)>)> = Vec::new();
        let mut seen: HashSet<PathBuf> = HashSet::new();
        for dir in dirs {
            if !seen.insert(dir.clone()) {
                continue;
            }
            let canon = dir.canonicalize().unwrap_or_else(|_| dir.clone());
            let targets = match matcher.place(&canon, &canon, &[]) {
                Matched::Place(Place::Folder(root, logical)) => vec![(root, logical)],
                Matched::Ambiguous(options) => {
                    let mut targets = Vec::new();
                    for opt in &options {
                        if let Matched::Place(Place::Folder(root, logical)) = matcher.place(
                            &canon,
                            &canon,
                            &[Choice {
                                options: options.clone(),
                                chosen: opt.clone(),
                            }],
                        ) {
                            targets.push((root, logical));
                        }
                    }
                    targets
                }
                Matched::Place(Place::New(_)) | Matched::Conflict(_) => Vec::new(),
            };
            if !targets.is_empty() {
                dir_targets.push((dir.clone(), targets));
            }
        }
        if dir_targets.is_empty() {
            return Ok(HashMap::new());
        }
        row! {
            struct SidecarInfo {
                filename: String,
                extension: String,
            }
        }
        self.db.snapshot(|s| {
            let mut out = HashMap::new();
            for (dir, targets) in dir_targets {
                let mut masters: Vec<String> = Vec::new();
                let mut sidecars: HashMap<String, (String, String)> = HashMap::new();
                for (root, logical) in targets {
                    let rows: Vec<String> = s.read(
                        sql!(
                            "SELECT filename FROM photos WHERE master_id IS NULL AND folder IN
                             (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
                              WHERE f.root=? AND p.path=?)"
                        ),
                        &[&root, &logical],
                    )?;
                    masters.extend(rows);
                    let sc_rows: Vec<SidecarInfo> = s.read(
                        sql!(
                            "SELECT p.filename, s.extension
                             FROM photos p
                             JOIN photo_sidecars s ON s.photo = p.id
                             WHERE p.master_id IS NULL AND p.folder IN
                             (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
                              WHERE f.root=? AND p.path=?)
                             ORDER BY p.id"
                        ),
                        &[&root, &logical],
                    )?;
                    for sc in sc_rows {
                        if let Some(name) =
                            super::paired_sidecars::sidecar_filename(&sc.filename, &sc.extension)
                        {
                            let folded = super::sidecar::caseless(std::ffi::OsStr::new(&name));
                            sidecars.entry(folded).or_insert((sc.filename, name));
                        }
                    }
                }
                out.insert(dir, (masters, sidecars));
            }
            Ok(out)
        })
    }
    /// Plans an in-place Import Photos ("Add") run without modifying the
    /// catalog or touching any subfolders on disk.
    pub fn plan_add_import(&self, request: &AddImportRequest) -> Result<AddImportPlan> {
        let prepared = self.prepare_add_import(request)?;
        Ok(prepared.plan)
    }
    /// Executes an in-place Import Photos ("Add") run: adds only the requested
    /// files in their original locations, applying [`AddImportRequest::apply`]
    /// metadata and [`AddImportRequest::defaults`] in one transaction and one
    /// import batch. Never walks subfolders or copies/renames files.
    pub fn execute_add_import(
        &mut self,
        request: &AddImportRequest,
        cancel: Cancel<'_>,
    ) -> Result<AddImportOutcome> {
        if cancel.is_cancelled() {
            return Ok(AddImportOutcome {
                stopped: true,
                ..Default::default()
            });
        }
        let prepared = self.prepare_add_import(request)?;
        if let Some(refused) = prepared.plan.refused {
            anyhow::bail!("{refused}");
        }
        if let Some(ambiguous) = prepared.plan.ambiguous {
            anyhow::bail!(
                "Choose which folder of the catalog {} is",
                ambiguous.directories[0].display()
            );
        }
        let mut outcome = AddImportOutcome::default();
        for photo in &prepared.plan.photos {
            if !photo.will_add {
                let why = photo
                    .skipped
                    .clone()
                    .unwrap_or_else(|| "Not imported.".into());
                outcome.skipped.push((photo.source.clone(), why));
            }
        }
        if prepared.to_add.is_empty() {
            return Ok(outcome);
        }
        if cancel.is_cancelled() {
            outcome.stopped = true;
            return Ok(outcome);
        }
        struct PlannedAddMeta {
            place: AddPlace,
            captured: Option<String>,
            identity: Option<crate::storage::Identity>,
            paired_sidecars: Vec<String>,
        }
        let files_with_meta: Vec<(PathBuf, PlannedAddMeta)> = prepared
            .to_add
            .into_iter()
            .map(|(canon, place, captured, identity, paired_sidecars)| {
                (
                    canon,
                    PlannedAddMeta {
                        place,
                        captured,
                        identity,
                        paired_sidecars,
                    },
                )
            })
            .collect();
        let mut photos =
            self.read_new_photos_cancelling(files_with_meta, &request.defaults, cancel);
        if cancel.is_cancelled() {
            outcome.stopped = true;
            return Ok(outcome);
        }
        for photo in &mut photos {
            // Re-validate the scanned file identity against the live file
            // before trusting cached scan capture facts: if the file was
            // replaced while Import Photos was open, drop the stale capture
            // time so the background reader fills the replacement's real EXIF.
            let identity_valid = match &photo.place.identity {
                Some(expected) => {
                    crate::storage::Identity::read(&photo.file).ok().as_ref() == Some(expected)
                }
                None => true,
            };
            if !identity_valid {
                photo.place.captured = None;
            }
            if let Some(captured) = &photo.place.captured {
                photo.facts.exif_captured = Some(Some(captured.clone()));
                photo.facts.read_again = true;
            }
        }
        let computer = self.opener.computer.id.clone();
        let apply = &request.apply;
        let stack_bursts = request.defaults.stack_bursts();
        let treat_jpeg_separate = request.defaults.treat_jpeg_separate();
        let written = self.write_new_photos(|w, writer| {
            let reserved = super::file_ops::reserved_for_import(w, &computer)?;
            let mut batch: Option<i64> = None;
            let mut new_roots: HashMap<PathBuf, RootId> = HashMap::new();
            let mut folders: HashMap<(RootId, String), FolderId> = HashMap::new();
            let mut dir_cache: HashMap<(RootId, String, PathBuf), DirPairingCache> = HashMap::new();
            let mut added = Vec::new();
            let mut added_paths = Vec::new();
            let mut sidecars_attached = Vec::new();
            let mut skipped = Vec::new();
            let mut report = super::SidecarReport::default();
            for photo in photos {
                let is_reserved =
                    reserved.contains(&super::sidecar::caseless(photo.file.as_os_str()));
                if is_reserved {
                    skipped.push((
                        photo.file,
                        "Being imported by Import Photos; finish or recover that import first."
                            .into(),
                    ));
                    continue;
                }
                let (root, logical) = match &photo.place.place {
                    AddPlace::Folder(root, logical) => (*root, logical.clone()),
                    AddPlace::NewRoot(root_path, logical) => {
                        let root = match new_roots.get(root_path) {
                            Some(id) => *id,
                            None => {
                                let id: RootId = w.insert_returning_id(
                                    sql!("INSERT INTO roots(original_path) VALUES(?) RETURNING id"),
                                    &[&root_path.to_string_lossy()],
                                )?;
                                new_roots.insert(root_path.clone(), id);
                                id
                            }
                        };
                        (root, logical.clone())
                    }
                };
                let parent = crate::storage::parent_dir(&photo.file);
                if known_photo_id_on_disk(w, root, &logical, parent, &photo.file)?.is_some() {
                    skipped.push((photo.file, "Already in catalog".into()));
                    continue;
                }
                if known_in_photos_or_sidecars(w, root, &logical, &photo.file, &[])? {
                    skipped.push((
                        photo.file,
                        "Conflicts with a paired sidecar name in this folder.".into(),
                    ));
                    continue;
                }
                // When pairing is enabled and an incoming JPEG sits beside an
                // existing catalog RAW master in this folder, attach it as a
                // sidecar on that RAW instead of creating a separate photo row.
                if !treat_jpeg_separate
                    && matches!(photo.place.place, AddPlace::Folder(..))
                    && let Some(jpeg_name) = photo.file.file_name().and_then(|n| n.to_str())
                    && let Some((_, jpeg_ext)) = super::paired_sidecars::stem_and_ext(jpeg_name)
                    && super::paired_sidecars::is_jpeg_ext(jpeg_ext)
                {
                    let dir = crate::storage::parent_dir(&photo.file);
                    let ctx = load_dir_pairing_cache(w, &mut dir_cache, root, &logical, dir)?;
                    let pairing = super::paired_sidecars::pair_directory(
                        &ctx.normalized_existing,
                        &ctx.disk_photos,
                        &[jpeg_name.to_string()],
                        false,
                    );
                    if let Some((existing_raw, _)) = pairing
                        .existing_raw_jpegs
                        .iter()
                        .find(|(_, j)| j == jpeg_name)
                    {
                        let catalog_raw = ctx
                            .catalog_by_normalized
                            .get(existing_raw)
                            .unwrap_or(existing_raw);
                        let master_id: Option<PhotoId> = w.read_optional(
                            sql!(
                                "SELECT id FROM photos WHERE master_id IS NULL AND filename=? AND folder IN
                                 (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
                                  WHERE f.root=? AND p.path=?)
                                 ORDER BY id LIMIT 1"
                            ),
                            &[catalog_raw, &root, &logical],
                        )?;
                        if let Some(master_id) = master_id
                            && super::paired_sidecars::attach_ext(
                                w,
                                master_id,
                                catalog_raw,
                                jpeg_ext,
                            )?
                        {
                            sidecars_attached.push(photo.file);
                            continue;
                        }
                    }
                }
                let batch_id = match batch {
                    Some(id) => id,
                    None => *batch.insert(new_batch(w, ImportKind::Add)?),
                };
                let key = (root, logical.clone());
                let fid = match folders.get(&key) {
                    Some(id) => *id,
                    None => {
                        let id = folder_id(w, key.0, &key.1)?;
                        folders.insert(key, id);
                        id
                    }
                };
                let captured = photo.place.captured.clone();
                let paired_sidecars = photo.place.paired_sidecars.clone();
                let file = photo.file.clone();
                let (id, read) = writer.insert(w, photo, fid, batch_id)?;
                if let Some(inserted_name) = file.file_name().and_then(|n| n.to_str()) {
                    let dir_key = (
                        root,
                        logical.clone(),
                        crate::storage::parent_dir(&file).to_path_buf(),
                    );
                    if let Some(ctx) = dir_cache.get_mut(&dir_key) {
                        ctx.record_master(inserted_name);
                    }
                }
                if !treat_jpeg_separate
                    && !paired_sidecars.is_empty()
                    && crate::storage::is_raw(&file)
                {
                    attach_add_import_sidecars(
                        w,
                        id,
                        root,
                        &logical,
                        &file,
                        &paired_sidecars,
                        &reserved,
                        &mut dir_cache,
                    )?;
                }
                if let Some(captured) = captured {
                    fill_capture_times(w, &[(id, captured)])?;
                }
                super::descriptive::apply_import(
                    w,
                    id,
                    &apply.creator,
                    &apply.copyright,
                    &apply.keywords,
                )?;
                report.add(read);
                added.push(id);
                added_paths.push(file);
            }
            if stack_bursts
                && !added.is_empty()
                && let Some(batch_id) = batch
            {
                w.execute(
                    sql!("INSERT INTO import_burst_stacks(batch, seconds) VALUES(?, ?)"),
                    &[&batch_id, &IMPORT_BURST_SECONDS],
                )?;
            }
            Ok((added, added_paths, sidecars_attached, skipped, report))
        })?;
        outcome.added = written.0;
        outcome.added_paths = written.1;
        outcome.sidecars_attached = written.2;
        outcome.skipped.extend(written.3);
        outcome.report = written.4;
        Ok(outcome)
    }
    /// Shared read-only planning logic for [`Self::plan_add_import`] and
    /// [`Self::execute_add_import`].
    fn prepare_add_import(&self, request: &AddImportRequest) -> Result<PreparedAddImport> {
        let mut plan = AddImportPlan::default();
        if let Some(why) = super::file_ops::keyword_problem(&request.apply.keywords) {
            plan.refused = Some(why);
            plan.photos = request
                .files
                .iter()
                .map(|f| PlannedAddPhoto {
                    source: f.path.clone(),
                    will_add: false,
                    already_in_catalog: false,
                    duplicate: None,
                    skipped: None,
                })
                .collect();
            return Ok(PreparedAddImport {
                plan,
                to_add: Vec::new(),
            });
        }
        let canon_root = request
            .root_folder
            .as_deref()
            .map(|r| r.canonicalize().unwrap_or_else(|_| r.to_path_buf()));
        let matcher = Matcher::new(self)?;
        let mut ambiguous: BTreeMap<Vec<FolderLocation>, Vec<PathBuf>> = BTreeMap::new();
        let mut seen_canon: BTreeSet<PathBuf> = BTreeSet::new();
        // Candidate photo ready for catalog checks in `plan.photos[index]`.
        struct AddCandidate {
            index: usize,
            canon: PathBuf,
            place: AddPlace,
            captured: Option<String>,
            size: Option<u64>,
            identity: Option<crate::storage::Identity>,
            paired_sidecars: Vec<String>,
        }
        let mut candidates: Vec<AddCandidate> = Vec::new();
        for f in &request.files {
            let canon = match f.path.canonicalize() {
                Ok(c) if c.is_file() => c,
                _ => {
                    plan.photos.push(PlannedAddPhoto {
                        source: f.path.clone(),
                        will_add: false,
                        already_in_catalog: false,
                        duplicate: None,
                        skipped: Some("The file isn't there any more.".into()),
                    });
                    continue;
                }
            };
            if !crate::storage::is_photo(&canon) {
                plan.photos.push(PlannedAddPhoto {
                    source: f.path.clone(),
                    will_add: false,
                    already_in_catalog: false,
                    duplicate: None,
                    skipped: Some("Not a supported photo file.".into()),
                });
                continue;
            }
            let Some(parent) = canon.parent() else {
                plan.photos.push(PlannedAddPhoto {
                    source: f.path.clone(),
                    will_add: false,
                    already_in_catalog: false,
                    duplicate: None,
                    skipped: Some("The file isn't in a folder.".into()),
                });
                continue;
            };
            let chosen = match &canon_root {
                Some(root) if canon.starts_with(root) => root.as_path(),
                _ => parent,
            };
            let hidden = crate::storage::is_hidden(&canon)
                || canon.strip_prefix(chosen).is_ok_and(|inside| {
                    inside
                        .iter()
                        .any(|part| crate::storage::is_hidden(Path::new(part)))
                });
            if hidden {
                plan.photos.push(PlannedAddPhoto {
                    source: f.path.clone(),
                    will_add: false,
                    already_in_catalog: false,
                    duplicate: None,
                    skipped: Some("Hidden files are not imported.".into()),
                });
                continue;
            }
            if !seen_canon.insert(canon.clone()) {
                plan.photos.push(PlannedAddPhoto {
                    source: f.path.clone(),
                    will_add: false,
                    already_in_catalog: false,
                    duplicate: None,
                    skipped: Some("Already listed in this import.".into()),
                });
                continue;
            }
            // Validate scanned identity before reusing cached capture time / size.
            let (captured, size, verified_identity) = match &f.identity {
                Some(expected) => {
                    if crate::storage::Identity::read(&canon).ok().as_ref() == Some(expected) {
                        (
                            f.captured.clone(),
                            f.size
                                .or_else(|| std::fs::metadata(&canon).ok().map(|m| m.len())),
                            Some(expected.clone()),
                        )
                    } else {
                        (None, std::fs::metadata(&canon).ok().map(|m| m.len()), None)
                    }
                }
                None => (
                    f.captured.clone(),
                    f.size
                        .or_else(|| std::fs::metadata(&canon).ok().map(|m| m.len())),
                    None,
                ),
            };
            match matcher.place(parent, chosen, &request.choices) {
                Matched::Place(Place::Folder(root, logical)) => {
                    let idx = plan.photos.len();
                    plan.photos.push(PlannedAddPhoto {
                        source: f.path.clone(),
                        will_add: true,
                        already_in_catalog: false,
                        duplicate: None,
                        skipped: None,
                    });
                    candidates.push(AddCandidate {
                        index: idx,
                        canon,
                        place: AddPlace::Folder(root, logical),
                        captured,
                        size,
                        identity: verified_identity,
                        paired_sidecars: f.paired_sidecars.clone(),
                    });
                }
                Matched::Place(Place::New(logical)) => {
                    if matcher.holds_below(parent) {
                        plan.photos.push(PlannedAddPhoto {
                            source: f.path.clone(),
                            will_add: false,
                            already_in_catalog: false,
                            duplicate: None,
                            skipped: Some(format!(
                                "{} holds folders of the catalog, so it can't be added as a folder of its own.",
                                parent.display()
                            )),
                        });
                        continue;
                    }
                    // When an enclosing `root_folder` holds an existing catalog
                    // root below it, pick the shallowest free ancestor below
                    // `chosen` so we never create a nested enclosing root.
                    let (chosen_root, logical) = if chosen != parent && matcher.holds_below(chosen)
                    {
                        let mut best = parent;
                        for ancestor in parent.ancestors().skip(1) {
                            if ancestor == chosen
                                || !ancestor.starts_with(chosen)
                                || matcher.holds_below(ancestor)
                            {
                                break;
                            }
                            best = ancestor;
                        }
                        let rest = parent.strip_prefix(best).unwrap_or(Path::new(""));
                        (best.to_path_buf(), logical_from_os(rest))
                    } else {
                        (chosen.to_path_buf(), logical)
                    };
                    let idx = plan.photos.len();
                    plan.photos.push(PlannedAddPhoto {
                        source: f.path.clone(),
                        will_add: true,
                        already_in_catalog: false,
                        duplicate: None,
                        skipped: None,
                    });
                    candidates.push(AddCandidate {
                        index: idx,
                        canon,
                        place: AddPlace::NewRoot(chosen_root, logical),
                        captured,
                        size,
                        identity: verified_identity,
                        paired_sidecars: f.paired_sidecars.clone(),
                    });
                }
                Matched::Conflict(conflict) => {
                    plan.photos.push(PlannedAddPhoto {
                        source: f.path.clone(),
                        will_add: false,
                        already_in_catalog: false,
                        duplicate: None,
                        skipped: Some(conflict.message()),
                    });
                }
                Matched::Ambiguous(options) => {
                    let entry = ambiguous.entry(options).or_default();
                    let dir = parent.to_path_buf();
                    if !entry.contains(&dir) {
                        entry.push(dir);
                    }
                    plan.photos.push(PlannedAddPhoto {
                        source: f.path.clone(),
                        will_add: false,
                        already_in_catalog: false,
                        duplicate: None,
                        skipped: Some("Choose which folder of the catalog this belongs to.".into()),
                    });
                }
            }
        }
        if let Some((options, directories)) = ambiguous.into_iter().next() {
            plan.ambiguous = Some(Ambiguity {
                directories,
                options,
            });
            return Ok(PreparedAddImport {
                plan,
                to_add: Vec::new(),
            });
        }
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum CatalogPresence {
            Free,
            InCatalog,
            SidecarNameConflict,
        }
        let computer = self.opener.computer.id.clone();
        let (presence_flags, reserved, dups) = self.db.snapshot(|s| {
            let reserved = super::file_ops::reserved_for_import(s, &computer)?;
            let mut presence_flags = Vec::with_capacity(candidates.len());
            let mut eligible_indices = Vec::new();
            let mut dup_check_files = Vec::new();
            for (i, c) in candidates.iter().enumerate() {
                let presence = match &c.place {
                    AddPlace::Folder(root, logical) => {
                        let parent = crate::storage::parent_dir(&c.canon);
                        if known_photo_id_on_disk(s, *root, logical, parent, &c.canon)?.is_some() {
                            CatalogPresence::InCatalog
                        } else if known_in_photos_or_sidecars(s, *root, logical, &c.canon, &[])? {
                            CatalogPresence::SidecarNameConflict
                        } else {
                            CatalogPresence::Free
                        }
                    }
                    AddPlace::NewRoot(..) => CatalogPresence::Free,
                };
                presence_flags.push(presence);
                let is_reserved = reserved.contains(&super::sidecar::caseless(c.canon.as_os_str()));
                if presence == CatalogPresence::Free && !is_reserved {
                    eligible_indices.push(i);
                    dup_check_files.push((c.canon.clone(), c.captured.clone(), c.size));
                }
            }
            let mut dups = vec![None; candidates.len()];
            if request.skip_duplicates && !dup_check_files.is_empty() {
                let found = super::file_ops::suspected_duplicates_for_files(s, &dup_check_files)?;
                for (idx, dup) in eligible_indices.into_iter().zip(found) {
                    dups[idx] = dup;
                }
            }
            Ok((presence_flags, reserved, dups))
        })?;
        let mut to_add = Vec::new();
        for ((c, presence), dup) in candidates.into_iter().zip(presence_flags).zip(dups) {
            let AddCandidate {
                index: idx,
                canon,
                place,
                captured,
                identity,
                paired_sidecars,
                ..
            } = c;
            match presence {
                CatalogPresence::InCatalog => {
                    let row = &mut plan.photos[idx];
                    row.will_add = false;
                    row.already_in_catalog = true;
                    row.skipped = Some("Already in catalog".into());
                    continue;
                }
                CatalogPresence::SidecarNameConflict => {
                    let row = &mut plan.photos[idx];
                    row.will_add = false;
                    row.already_in_catalog = false;
                    row.skipped =
                        Some("Conflicts with a paired sidecar name in this folder.".into());
                    continue;
                }
                CatalogPresence::Free => {}
            }
            if reserved.contains(&super::sidecar::caseless(canon.as_os_str())) {
                let row = &mut plan.photos[idx];
                row.will_add = false;
                row.skipped = Some(
                    "Being imported by Import Photos; finish or recover that import first.".into(),
                );
                continue;
            }
            if let Some(dup) = dup {
                let row = &mut plan.photos[idx];
                row.will_add = false;
                row.duplicate = Some(dup);
                row.skipped = Some(match dup {
                    super::file_ops::Duplicate::InImport => {
                        "Suspected duplicate (twice here)".into()
                    }
                    _ => "Suspected duplicate".into(),
                });
                continue;
            }
            to_add.push((canon, place, captured, identity, paired_sidecars));
        }
        // Collapse any surviving planned new root that sits strictly beneath
        // another surviving planned new root in this batch into a logical
        // subfolder, avoiding nested roots without letting skipped candidates
        // pull surviving descendants into an unneeded ancestor root.
        let mut planned_roots: Vec<PathBuf> = to_add
            .iter()
            .filter_map(|(_, place, _, _, _)| match place {
                AddPlace::NewRoot(root, _) => Some(root.clone()),
                AddPlace::Folder(..) => None,
            })
            .collect();
        planned_roots.sort_by_key(|p| (p.components().count(), p.clone()));
        planned_roots.dedup();
        let mut collapsed_roots: Vec<PathBuf> = Vec::new();
        for root in planned_roots {
            if !collapsed_roots
                .iter()
                .any(|shallow| root != *shallow && root.starts_with(shallow))
            {
                collapsed_roots.push(root);
            }
        }
        let mut new_roots = BTreeSet::new();
        for (_, place, _, _, _) in &mut to_add {
            if let AddPlace::NewRoot(root_path, logical) = place {
                if let Some(shallow) = collapsed_roots
                    .iter()
                    .find(|s| *root_path != **s && root_path.starts_with(s))
                {
                    let prefix = root_path.strip_prefix(shallow).unwrap_or(Path::new(""));
                    let prefix_logical = logical_from_os(prefix);
                    let combined = if prefix_logical.is_empty() {
                        logical.clone()
                    } else if logical.is_empty() {
                        prefix_logical
                    } else {
                        format!("{prefix_logical}/{logical}")
                    };
                    *root_path = shallow.clone();
                    *logical = combined;
                }
                new_roots.insert(root_path.clone());
            }
        }
        plan.new_roots = new_roots.into_iter().collect();
        Ok(PreparedAddImport { plan, to_add })
    }
    /// Where the directories of `files`, found below the `chosen` folder, go
    /// in the catalog (see `import_folder`).
    pub(in crate::catalog) fn place(
        &self,
        files: &[PathBuf],
        chosen: &Path,
        choices: &[Choice],
    ) -> Result<Placed> {
        let mut placed = Placed::default();
        let mut ambiguous: BTreeMap<Vec<FolderLocation>, Vec<PathBuf>> = BTreeMap::new();
        let matcher = Matcher::new(self)?;
        let directories: BTreeSet<_> = files.iter().filter_map(|f| f.parent()).collect();
        for directory in directories {
            match matcher.place(directory, chosen, choices) {
                Matched::Place(place) => {
                    placed.places.insert(directory.to_path_buf(), place);
                }
                Matched::Conflict(conflict) => placed.conflicts.push(conflict),
                Matched::Ambiguous(options) => ambiguous
                    .entry(options)
                    .or_default()
                    .push(directory.to_path_buf()),
            }
        }
        placed.ambiguous = ambiguous
            .into_iter()
            .map(|(options, directories)| Ambiguity {
                directories,
                options,
            })
            .collect();
        Ok(placed)
    }
    /// Adds the photos of `files` the catalog doesn't have, each with what
    /// its files hold, in one transaction, their folders where `places` says
    /// (a new root being the `chosen` folder). Files in a directory `places`
    /// has no place for are left out, and so are those an unfinished Import
    /// Photos of this computer is copying (read in the same transaction).
    /// Returns the files added, what reading their sidecars found and the
    /// files being imported; `None`, with nothing written, when `begin`,
    /// asked once the files are read and before the transaction, says no.
    pub(in crate::catalog) fn insert(
        &mut self,
        chosen: &Path,
        files: Vec<PathBuf>,
        places: &HashMap<PathBuf, Place>,
        defaults: &super::NewPhotoDefaults,
        kind: ImportKind,
        begin: impl FnOnce() -> bool,
    ) -> Result<Option<Inserted>> {
        self.insert_with_options(
            chosen,
            files,
            places,
            &HashMap::new(),
            defaults,
            kind,
            true,
            &HashMap::new(),
            &HashMap::new(),
            &HashSet::new(),
            &HashSet::new(),
            begin,
        )
    }
    /// [`Self::insert`] for Synchronize Folder's Phase 2 additions, supporting
    /// retroactive split of paired JPEG sidecars with master digest checks and
    /// protecting `non_pairable` paths (planned moves, choices, and duplicate
    /// copies) from being hijacked into `photo_sidecars`.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::catalog) fn insert_for_sync(
        &mut self,
        files: Vec<PathBuf>,
        places: &HashMap<PathBuf, Place>,
        defaults: &super::NewPhotoDefaults,
        splits: &HashMap<PathBuf, (PhotoId, String)>,
        expected_digests: &HashMap<PhotoId, super::folder_sync::FamilyDigest>,
        non_pairable: &HashSet<(PathBuf, String)>,
        phase1_settled: &HashSet<PhotoId>,
    ) -> Result<Inserted> {
        Ok(self
            .insert_with_options(
                Path::new(""),
                files,
                places,
                &HashMap::new(),
                defaults,
                ImportKind::Sync,
                true,
                splits,
                expected_digests,
                non_pairable,
                phase1_settled,
                || true,
            )?
            .unwrap_or_default())
    }
    /// [`Self::insert`], with optional starting edits, lazy batch creation
    /// (`batch_when_empty`), RAW+JPEG pairing, and optional Synchronize Folder
    /// split detachments.
    #[allow(clippy::too_many_arguments)]
    fn insert_with_options(
        &mut self,
        chosen: &Path,
        files: Vec<PathBuf>,
        places: &HashMap<PathBuf, Place>,
        starting: &HashMap<PathBuf, &Recipe>,
        defaults: &super::NewPhotoDefaults,
        kind: ImportKind,
        batch_when_empty: bool,
        splits: &HashMap<PathBuf, (PhotoId, String)>,
        expected_digests: &HashMap<PhotoId, super::folder_sync::FamilyDigest>,
        non_pairable: &HashSet<(PathBuf, String)>,
        phase1_settled: &HashSet<PhotoId>,
        begin: impl FnOnce() -> bool,
    ) -> Result<Option<Inserted>> {
        // Group placed files by directory so RAW+JPEG pairing sees the whole
        // directory (existing catalog masters + disk photos + incoming files).
        struct ExistingAttachment {
            root: RootId,
            logical: String,
            master_filename: String,
            jpeg_path: PathBuf,
            ext: String,
        }
        let mut by_dir: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
        for file in files {
            let Some(dir) = file.parent() else {
                continue;
            };
            if places.contains_key(dir) {
                by_dir.entry(dir.to_path_buf()).or_default().push(file);
            }
        }
        let mut existing_attachments: Vec<ExistingAttachment> = Vec::new();
        let mut pre_skipped: Vec<(PathBuf, String)> = Vec::new();
        type PlacedNewFile<'a> = (PathBuf, (&'a Place, Option<(PathBuf, String)>));
        let (new_files,): (Vec<PlacedNewFile<'_>>,) = self.db.snapshot(|s| {
            let mut new_files = Vec::new();
            for (dir, dir_files) in by_dir {
                let place = &places[&dir];
                let existing_masters: Vec<String> = match place {
                    Place::Folder(root, logical) => s.read(
                        sql!(
                            "SELECT filename FROM photos WHERE master_id IS NULL AND folder IN
                                 (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
                                  WHERE f.root=? AND p.path=?)"
                        ),
                        &[root, logical],
                    )?,
                    Place::New(_) => Vec::new(),
                };
                let mut incoming: Vec<PathBuf> = Vec::new();
                for file in dir_files {
                    if let Place::Folder(root, logical) = place {
                        let already = if let Some((raw_master, _)) = splits.get(&file) {
                            known_in_photos_or_sidecars(s, *root, logical, &file, &[*raw_master])?
                        } else {
                            known_in_photos_or_sidecars(s, *root, logical, &file, &[])?
                        };
                        if already {
                            if kind == ImportKind::Sync && !splits.contains_key(&file) {
                                let dir_canon = dir.canonicalize().unwrap_or_else(|_| dir.clone());
                                if known_photo_id_on_disk(s, *root, logical, &dir_canon, &file)?
                                    .is_none()
                                {
                                    pre_skipped.push((
                                        file,
                                        "its name conflicts with a paired sidecar in the catalog"
                                            .into(),
                                    ));
                                }
                            }
                            continue;
                        }
                    }
                    incoming.push(file);
                }
                let incoming_names: Vec<String> = incoming
                    .iter()
                    .filter_map(|f| f.file_name().and_then(|n| n.to_str()).map(str::to_string))
                    .collect();
                let disk_photos = if defaults.treat_jpeg_separate() {
                    Vec::new()
                } else {
                    disk_photo_filenames(&dir)
                };
                let (normalized_existing, catalog_by_normalized) =
                    super::paired_sidecars::normalize_existing_for_dir(
                        &dir,
                        &disk_photos,
                        &existing_masters,
                    );
                let pairing = super::paired_sidecars::pair_directory(
                    &normalized_existing,
                    &disk_photos,
                    &incoming_names,
                    defaults.treat_jpeg_separate(),
                );
                let canon_dir = dir.canonicalize().ok();
                let is_non_pairable = |name: &str| -> bool {
                    if splits.contains_key(&dir.join(name)) {
                        return true;
                    }
                    if non_pairable.is_empty() {
                        return false;
                    }
                    let folded = super::sidecar::caseless(std::ffi::OsStr::new(name));
                    non_pairable.contains(&(dir.clone(), folded.clone()))
                        || canon_dir
                            .as_ref()
                            .is_some_and(|c| non_pairable.contains(&(c.clone(), folded)))
                };
                let mut suppressed_jpegs: HashSet<String> = HashSet::new();
                if let Place::Folder(root, logical) = place {
                    for (existing_raw, jpeg_name) in pairing.existing_raw_jpegs {
                        if is_non_pairable(&jpeg_name) {
                            suppressed_jpegs.insert(jpeg_name);
                            continue;
                        }
                        if let Some((_, ext)) = super::paired_sidecars::stem_and_ext(&jpeg_name) {
                            let catalog_raw = catalog_by_normalized
                                .get(&existing_raw)
                                .cloned()
                                .unwrap_or(existing_raw);
                            let jpeg_path = dir.join(&jpeg_name);
                            existing_attachments.push(ExistingAttachment {
                                root: *root,
                                logical: logical.clone(),
                                master_filename: catalog_raw,
                                jpeg_path,
                                ext: ext.to_string(),
                            });
                        }
                    }
                }
                for file in incoming {
                    let name = file.file_name().and_then(|n| n.to_str());
                    if let Some(name) = name {
                        if pairing.paired_jpegs.contains(name)
                            && !suppressed_jpegs.contains(name)
                            && !is_non_pairable(name)
                        {
                            continue;
                        }
                        if let Some(jpeg_name) = pairing.incoming_raw_jpegs.get(name)
                            && !is_non_pairable(jpeg_name)
                            && let Some((_, ext)) = super::paired_sidecars::stem_and_ext(jpeg_name)
                        {
                            let jpeg_path = dir.join(jpeg_name);
                            new_files.push((file, (place, Some((jpeg_path, ext.to_string())))));
                            continue;
                        }
                    }
                    new_files.push((file, (place, None)));
                }
            }
            Ok((new_files,))
        })?;
        // Everything each photo brings is read before the transaction, so
        // that it is written with the photo or not at all.
        let mut photos = self.read_new_photos(new_files, defaults);
        for photo in &mut photos {
            if let Some(recipe) = starting.get(&photo.file) {
                let identity = crate::storage::Identity::read(&photo.file)?;
                let checked = self
                    .check_new_edit(&identity, recipe, &Default::default())
                    .with_context(|| {
                        format!("{} can't get its starting edit", photo.file.display())
                    })?;
                photo.edit = Some(NewEdit {
                    bitmaps: Vec::new(),
                    checked,
                    required: true,
                });
            }
        }
        if !begin() {
            return Ok(None);
        }
        // Canonical disk paths read outside the write transaction so
        // Synchronize Folder's uncanonicalized paths match `import::reserved`
        // across any alias of the same directory without falsely reserving an
        // unrelated file after a symlink is retargeted.
        let canonical: Vec<Option<PathBuf>> = photos
            .iter()
            .map(|photo| photo.file.canonicalize().ok())
            .collect();
        let computer = self.opener.computer.id.clone();
        self.write_new_photos(|w, writer| {
            let reserved = super::file_ops::reserved_for_import(w, &computer)?;
            let busy_photos = if splits.is_empty() {
                std::collections::HashSet::new()
            } else {
                super::file_ops::unresolved_photos(w)?
            };
            let mut verified_split_masters: std::collections::HashSet<PhotoId> =
                std::collections::HashSet::new();
            let mut failed_split_masters: std::collections::HashSet<PhotoId> =
                std::collections::HashSet::new();
            let mut importing = Vec::new();
            let mut skipped = pre_skipped;
            let mut batch: Option<i64> = if batch_when_empty {
                Some(new_batch(w, kind)?)
            } else {
                None
            };
            let mut new_root = None;
            let mut folders: HashMap<(RootId, String), FolderId> = HashMap::new();
            let mut dir_cache: HashMap<(RootId, String, PathBuf), DirPairingCache> = HashMap::new();
            let mut added = Vec::new();
            let mut sidecars_attached = Vec::new();
            let mut paired_to_master: HashMap<PathBuf, PathBuf> = HashMap::new();
            let mut report = super::SidecarReport::default();
            for (photo, canon) in photos.into_iter().zip(canonical) {
                let is_reserved = reserved
                    .contains(&super::sidecar::caseless(photo.file.as_os_str()))
                    || canon.as_deref().is_some_and(|c| {
                        reserved.contains(&super::sidecar::caseless(c.as_os_str()))
                    });
                if is_reserved {
                    importing.push(photo.file);
                    continue;
                }
                let (place, ref paired_jpeg) = photo.place;
                let paired_jpeg = paired_jpeg.clone();
                let (root, logical) = match place {
                    Place::Folder(root, logical) => (*root, logical.clone()),
                    Place::New(logical) => {
                        let root = match new_root {
                            Some(root) => root,
                            None => *new_root.insert(w.insert_returning_id(
                                sql!("INSERT INTO roots(original_path) VALUES(?) RETURNING id"),
                                &[&chosen.to_string_lossy()],
                            )?),
                        };
                        (root, logical.clone())
                    }
                };
                if let Some((raw_master, recorded_ext)) = splits.get(&photo.file) {
                    if phase1_settled.contains(raw_master) {
                        // Phase 1 already verified and either removed
                        // `raw_master` or moved/renamed it (refreshing its
                        // sidecars for its new filename). Do not touch
                        // `raw_master` here; just verify `&photo.file` is free.
                        if known_in_photos_or_sidecars(w, root, &logical, &photo.file, &[])? {
                            continue;
                        }
                    } else {
                        let master_still_in_folder: Option<PhotoId> = w.read_optional(
                            sql!(
                                "SELECT id FROM photos WHERE id=? AND master_id IS NULL AND folder IN
                                 (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
                                  WHERE f.root=? AND p.path=?)"
                            ),
                            &[raw_master, &root, &logical],
                        )?;
                        if master_still_in_folder.is_none() {
                            skipped
                                .push((photo.file, "changed in the catalog since the scan".into()));
                            continue;
                        }
                        if known_in_photos_or_sidecars(
                            w,
                            root,
                            &logical,
                            &photo.file,
                            &[*raw_master],
                        )? {
                            continue;
                        }
                        if failed_split_masters.contains(raw_master) {
                            skipped
                                .push((photo.file, "changed in the catalog since the scan".into()));
                            continue;
                        }
                        if verified_split_masters.insert(*raw_master) {
                            let family: Vec<PhotoId> = w.read(
                                sql!("SELECT id FROM photos WHERE id=? OR master_id=?"),
                                &[raw_master, raw_master],
                            )?;
                            let is_busy = family.iter().any(|p| busy_photos.contains(p));
                            let expected = expected_digests.get(raw_master);
                            let current = super::folder_sync::digest::family(w, *raw_master)?;
                            if is_busy || expected.is_none() || current.as_ref() != expected {
                                failed_split_masters.insert(*raw_master);
                                let reason = if is_busy {
                                    "an unfinished file operation involves it"
                                } else {
                                    "changed in the catalog since the scan"
                                };
                                skipped.push((photo.file, reason.into()));
                                continue;
                            }
                        }
                        super::paired_sidecars::detach_ext_caseless(w, *raw_master, recorded_ext)?;
                    }
                } else if known_in_photos_or_sidecars(w, root, &logical, &photo.file, &[])? {
                    if kind == ImportKind::Sync {
                        let dir_path = crate::storage::parent_dir(&photo.file);
                        let dir_canon = dir_path
                            .canonicalize()
                            .unwrap_or_else(|_| dir_path.to_path_buf());
                        if known_photo_id_on_disk(w, root, &logical, &dir_canon, &photo.file)?
                            .is_none()
                        {
                            skipped.push((
                                photo.file,
                                "its name conflicts with a paired sidecar in the catalog".into(),
                            ));
                        }
                    }
                    continue;
                }
                let batch_id = match batch {
                    Some(id) => id,
                    None => *batch.insert(new_batch(w, kind)?),
                };
                let key = (root, logical.clone());
                let fid = match folders.get(&key) {
                    Some(id) => *id,
                    None => {
                        let id = folder_id(w, key.0, &key.1)?;
                        folders.insert(key, id);
                        id
                    }
                };
                let file = photo.file.clone();
                let (id, read) = writer.insert(w, photo, fid, batch_id)?;
                if let Some(inserted_name) = file.file_name().and_then(|n| n.to_str()) {
                    let dir_key = (
                        root,
                        logical.clone(),
                        crate::storage::parent_dir(&file).to_path_buf(),
                    );
                    if let Some(ctx) = dir_cache.get_mut(&dir_key) {
                        ctx.record_master(inserted_name);
                    }
                }
                if let Some((jpeg_path, ext)) = paired_jpeg
                    && !defaults.treat_jpeg_separate()
                {
                    let jpeg_reserved = reserved
                        .contains(&super::sidecar::caseless(jpeg_path.as_os_str()))
                        || jpeg_path.canonicalize().ok().is_some_and(|c| {
                            reserved.contains(&super::sidecar::caseless(c.as_os_str()))
                        });
                    let on_disk = std::fs::symlink_metadata(&jpeg_path)
                        .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink());
                    if !jpeg_reserved
                        && on_disk
                        && !known_in_photos_or_sidecars(w, root, &logical, &jpeg_path, &[id])?
                        && let Some(master_name) = file.file_name().and_then(|n| n.to_str())
                        && let Some(jpeg_name) = jpeg_path.file_name().and_then(|n| n.to_str())
                    {
                        let dir = crate::storage::parent_dir(&file);
                        let ctx = load_dir_pairing_cache(w, &mut dir_cache, root, &logical, dir)?;
                        let pairing = super::paired_sidecars::pair_directory(
                            &ctx.normalized_existing,
                            &ctx.disk_photos,
                            &[jpeg_name.to_string()],
                            false,
                        );
                        if pairing.existing_raw_jpegs.iter().any(|(raw, jpeg)| {
                            super::paired_sidecars::same_name_caseless(raw, master_name)
                                && super::paired_sidecars::same_name_caseless(jpeg, jpeg_name)
                        }) && super::paired_sidecars::attach_ext(w, id, master_name, &ext)?
                        {
                            paired_to_master.insert(jpeg_path, file.clone());
                        }
                    }
                }
                report.add(read);
                added.push(file);
            }
            // Attach newly arrived paired JPEGs to existing catalog RAW masters
            // without creating a new import batch, revalidating live disk state
            // and stem uniqueness inside the write transaction.
            for att in existing_attachments {
                let jpeg_reserved = reserved
                    .contains(&super::sidecar::caseless(att.jpeg_path.as_os_str()))
                    || att.jpeg_path.canonicalize().ok().is_some_and(|c| {
                        reserved.contains(&super::sidecar::caseless(c.as_os_str()))
                    });
                if jpeg_reserved {
                    importing.push(att.jpeg_path);
                    continue;
                }
                let on_disk = std::fs::symlink_metadata(&att.jpeg_path)
                    .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink());
                if !on_disk {
                    continue;
                }
                if known_in_photos_or_sidecars(w, att.root, &att.logical, &att.jpeg_path, &[])? {
                    continue;
                }
                let Some(jpeg_name) = att.jpeg_path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let dir = crate::storage::parent_dir(&att.jpeg_path);
                let ctx = load_dir_pairing_cache(w, &mut dir_cache, att.root, &att.logical, dir)?;
                let pairing = super::paired_sidecars::pair_directory(
                    &ctx.normalized_existing,
                    &ctx.disk_photos,
                    &[jpeg_name.to_string()],
                    false,
                );
                if !pairing.existing_raw_jpegs.iter().any(|(raw, jpeg)| {
                    super::paired_sidecars::same_name_caseless(raw, &att.master_filename)
                        && super::paired_sidecars::same_name_caseless(jpeg, jpeg_name)
                }) {
                    continue;
                }
                let master_id: Option<PhotoId> = w.read_optional(
                    sql!(
                        "SELECT id FROM photos WHERE master_id IS NULL AND filename=? AND folder IN
                         (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
                          WHERE f.root=? AND p.path=?)
                         ORDER BY id LIMIT 1"
                    ),
                    &[&att.master_filename, &att.root, &att.logical],
                )?;
                if let Some(master_id) = master_id
                    && super::paired_sidecars::attach_ext(
                        w,
                        master_id,
                        &att.master_filename,
                        &att.ext,
                    )?
                {
                    let dir = crate::storage::parent_dir(&att.jpeg_path);
                    paired_to_master.insert(att.jpeg_path.clone(), dir.join(&att.master_filename));
                    sidecars_attached.push(att.jpeg_path);
                }
            }
            // Its bursts are stacked once their files are read; asked with
            // the batch, so it is there with the photos or not at all.
            if defaults.stack_bursts()
                && !added.is_empty()
                && let Some(batch_id) = batch
            {
                w.execute(
                    sql!("INSERT INTO import_burst_stacks(batch, seconds) VALUES(?, ?)"),
                    &[&batch_id, &IMPORT_BURST_SECONDS],
                )?;
            }
            Ok(Some(Inserted {
                added,
                sidecars_attached,
                paired_to_master,
                report,
                importing,
                skipped,
            }))
        })
    }
    /// What each of `files` brings (see [`NewPhoto`]), read from its files,
    /// with its legacy edit checked for the catalog. The files are read side
    /// by side, as one after another leaves a slow disk or a network share
    /// waiting on each; the checks against the catalog follow in order.
    /// `place` travels with each photo for its caller.
    ///
    /// Each folder's names are read once, by the first reader to come to one
    /// of its photos, so that whether a sidecar exists beside each photo needn't
    /// be asked of the file system name by name (`sidecar::Listing`).
    pub(in crate::catalog) fn read_new_photos<P: Send>(
        &self,
        files: Vec<(PathBuf, P)>,
        defaults: &super::NewPhotoDefaults,
    ) -> Vec<NewPhoto<P>> {
        self.read_new_photos_cancelling(files, defaults, Cancel::NEVER)
    }
    /// Reads `files` side by side like [`Self::read_new_photos`], stopping
    /// before starting remaining reads once `cancel` is triggered.
    pub(in crate::catalog) fn read_new_photos_cancelling<P: Send>(
        &self,
        files: Vec<(PathBuf, P)>,
        defaults: &super::NewPhotoDefaults,
        cancel: Cancel<'_>,
    ) -> Vec<NewPhoto<P>> {
        let readers = readers(files.first().and_then(|(file, _)| file.parent()));
        let legacy_edits = self.opener.legacy_edits.as_deref();
        let files_read = self.opener.readers;
        let listings: HashMap<PathBuf, OnceLock<Option<super::sidecar::Listing>>> = files
            .iter()
            .filter_map(|(file, _)| file.parent())
            .map(|folder| (folder.to_path_buf(), OnceLock::new()))
            .collect();
        side_by_side(files, readers, cancel, |(file, place)| {
            let listing = file.parent().and_then(|folder| {
                listings
                    .get(folder)?
                    .get_or_init(|| super::sidecar::Listing::read(folder))
                    .as_ref()
            });
            read_new_photo(file, place, defaults, files_read, legacy_edits, listing)
        })
        .into_iter()
        .map(|read| self.new_photo(read))
        .collect()
    }
    /// Runs `write` in one transaction, with a [`PhotoWriter`] for the
    /// photos it inserts, then tells the edits it stored that they were
    /// committed.
    pub(in crate::catalog) fn write_new_photos<R>(
        &mut self,
        write: impl FnOnce(&mut Write<'_>, &mut PhotoWriter) -> Result<R>,
    ) -> Result<R> {
        let mut writer = PhotoWriter {
            edited_at: rawmakase_model::time::now_text(),
            edits: Vec::new(),
        };
        let written = self.db.write_immediate(|w| write(w, &mut writer))?;
        writer.edits.iter().for_each(|change| change.committed());
        Ok(written)
    }
    /// Records capture times read from the photos' files, in one transaction.
    /// Only empty dates are filled, never one Lightroom or the user set, and a
    /// photo's virtual copies get its date too.
    pub fn fill_capture_times(&mut self, times: &[(PhotoId, String)]) -> Result<()> {
        self.db.write(|w| fill_capture_times(w, times))
    }
    /// The master photos whose import facts still want the capture time
    /// their file's EXIF gives, whatever date the photo has (one from XMP or
    /// the user doesn't count).
    pub fn photos_to_read_exif_capture(&self) -> Result<Vec<PhotoId>> {
        self.db.read(
            sql!(
                "SELECT f.photo FROM photo_import_facts f JOIN photos p ON p.id = f.photo
                 WHERE f.exif_read = 0 AND p.master_id IS NULL ORDER BY f.photo"
            ),
            &[],
        )
    }
    /// The import facts of `photo`: its original name, EXIF capture time,
    /// size and whether its EXIF was read; `None` without a row.
    #[cfg(any(test, feature = "test-support"))]
    pub fn import_facts(&self, photo: PhotoId) -> Result<Option<StoredFacts>> {
        row! {
            struct Facts {
                original_name: String,
                exif_captured: Option<String>,
                size: Option<i64>,
                exif_read: i64,
            }
        }
        let facts: Option<Facts> = self.db.read_optional(
            sql!(
                "SELECT original_name, exif_captured, size, exif_read
                 FROM photo_import_facts WHERE photo=?"
            ),
            &[&photo],
        )?;
        Ok(facts.map(|f| (f.original_name, f.exif_captured, f.size, f.exif_read != 0)))
    }
    /// Records what reading photos' files for their capture times found, in
    /// one transaction: each date fills the photo's empty date as
    /// [`Self::fill_capture_times`] does, and every read (`None`: the file
    /// has no date) completes import facts not read yet. Only the facts
    /// row's EXIF capture time is written for a photo that has a date. The
    /// same read's `locations`, from the cameras' EXIF GPS, go to the photos
    /// added from files (Add Photo Folder, Synchronize, Import Photos, not
    /// Import from Another Catalog, whose photos may have come from Lightroom
    /// into that catalog and keep its location) and
    /// their virtual copies that the catalog has no location for, never over
    /// one given or removed. A photo imported from a Lightroom catalog has
    /// the location Lightroom kept, which it read from the file itself: it
    /// gets none. Returns the photos given a location.
    pub fn record_capture_reads(
        &mut self,
        reads: &[(PhotoId, Option<String>)],
        locations: &[(PhotoId, crate::metadata::Location)],
    ) -> Result<Vec<PhotoId>> {
        let dated: Vec<(PhotoId, String)> = reads
            .iter()
            .filter_map(|(id, time)| Some((*id, time.clone()?)))
            .collect();
        self.db.write(|w| {
            fill_capture_times(w, &dated)?;
            for (id, time) in reads {
                w.execute(
                    sql!(
                        "UPDATE photo_import_facts SET exif_captured=?1, exif_read=1
                         WHERE photo=?2 AND exif_read=0"
                    ),
                    &[time, id],
                )?;
            }
            let mut located = Vec::new();
            for (id, location) in locations {
                // Of the family: Set Copy as Master leaves the photo's
                // import row on the master it was. Photos Import from Another
                // Catalog brought may have come from Lightroom there.
                let from_files: bool = w.read_one(
                    sql!(
                        "SELECT EXISTS(SELECT 1 FROM photo_imports i JOIN photos p ON p.id=i.photo
                         JOIN import_batches b ON b.id=i.batch
                         WHERE (p.id=?1 OR p.master_id=?1) AND b.kind <> 'catalog')"
                    ),
                    &[id],
                )?;
                if !from_files {
                    continue;
                }
                let copies: Vec<PhotoId> =
                    w.read(sql!("SELECT id FROM photos WHERE master_id=?"), &[id])?;
                for photo in std::iter::once(*id).chain(copies) {
                    if super::descriptive::fill_location(w, photo, location)? {
                        located.push(photo);
                    }
                }
            }
            Ok(located)
        })
    }
    /// What a new photo brings, its legacy edit checked for the catalog.
    fn new_photo<P>(&self, read: FilesRead<P>) -> NewPhoto<P> {
        let edit = read.legacy.and_then(|legacy| {
            legacy
                .and_then(|legacy| self.check_legacy_edit(legacy))
                // A sidecar that no longer matches its photo stays unused on disk.
                .ok()
                .flatten()
        });
        NewPhoto {
            file: read.file,
            place: read.place,
            facts: read.facts,
            edit,
            metadata: read.metadata,
            report: read.report,
            defaults: read.defaults,
        }
    }
    /// The edit a photo got outside any catalog, in its photo.rawmakase.json
    /// sidecar, checked for the catalog. The sidecar stays on disk.
    fn check_legacy_edit(&self, legacy: Option<Legacy>) -> Result<Option<NewEdit>> {
        let Some((sidecar, bitmaps)) = legacy else {
            return Ok(None);
        };
        // The identity the sidecar was checked against as it was read, beside
        // its photo: a RAW replaced since then doesn't get this edit.
        let checked = self.check_new_edit(&sidecar.source, &sidecar.recipe, &sidecar.export)?;
        Ok(Some(NewEdit {
            bitmaps,
            checked,
            required: false,
        }))
    }
}

/// What a new photo's files hold: the edit an older release saved beside it
/// (a RAW's only), its sidecar's and its own XMP metadata, and the defaults
/// where neither has a value, with what of them `readers` read. Nothing of the
/// catalog is read; the older release's edit is looked for in `legacy_edits`
/// too.
fn read_new_photo<P>(
    file: PathBuf,
    place: P,
    defaults: &super::NewPhotoDefaults,
    readers: Option<super::FileReaders>,
    legacy_edits: Option<&Path>,
    listing: Option<&super::sidecar::Listing>,
) -> FilesRead<P> {
    // Its masks compressed as they are read, so a folder of them is never
    // held decompressed at once.
    let legacy = crate::storage::is_raw(&file).then(|| {
        let Some((sidecar, bitmaps)) = super::legacy_sidecar::import(&file, legacy_edits, listing)?
        else {
            return Ok(None);
        };
        let bitmaps = bitmaps
            .iter()
            .map(|bitmap| Ok((bitmap.hash(), bitmap.compress()?)))
            .collect::<Result<_>>()?;
        Ok(Some((sidecar, bitmaps)))
    });
    let raw_xmp: super::RawXmpReader = readers.map_or(|_| None, |r| r.raw_xmp);
    let (metadata, report) = super::sidecar::read_file_listed(&file, raw_xmp, listing);
    let defaults = defaults.for_file(
        &file,
        metadata.as_ref().map(|m| &m.descriptive),
        readers.map(|r| r.camera_exif),
    );
    let facts = ImportFacts::of_file(&file);
    FilesRead {
        file,
        place,
        facts,
        legacy,
        metadata,
        report,
        defaults,
    }
}
/// An older release's edit beside a photo, with its spots' and masks' bitmaps
/// (hash, compressed).
type Legacy = (super::legacy_sidecar::Sidecar, Vec<(String, Vec<u8>)>);
/// [`read_new_photo`]'s.
struct FilesRead<P> {
    file: PathBuf,
    place: P,
    facts: ImportFacts,
    legacy: Option<Result<Option<Legacy>>>,
    metadata: Option<super::FileMetadata>,
    report: super::SidecarReport,
    defaults: super::defaults::Fill,
}

/// Threads that read files side by side.
const READERS: usize = 4;
/// Threads that read files side by side on a network volume, where each
/// read mostly waits on round trips to the server rather than on the disk
/// or the processor.
const NETWORK_READERS: usize = 16;
/// How many threads read new photos' files from `folder`, the first's: on a
/// network volume [`NETWORK_READERS`], else one a core, up to [`READERS`].
/// Asking the volume can wait on a stalled mount, so this runs off the UI
/// thread, as reading the files does.
fn readers(folder: Option<&Path>) -> usize {
    let local = folder
        .is_none_or(|folder| rawmakase_fs::volume_facts(folder).map_or(true, |facts| facts.local));
    if local {
        local_readers()
    } else {
        NETWORK_READERS
    }
}
fn local_readers() -> usize {
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .clamp(1, READERS)
}
/// `read` of each of `items`, in their order, on up to `readers` threads
/// side by side. A panic in one stops the others before their next item and
/// is the caller's, as it would be read in turn; items no thread could be
/// started for are read on the caller's.
fn side_by_side<T: Send, R: Send>(
    items: Vec<T>,
    readers: usize,
    cancel: Cancel<'_>,
    read: impl Fn(T) -> R + Sync,
) -> Vec<R> {
    let threads = readers.max(1).min(items.len());
    if threads <= 1 {
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            if cancel.is_cancelled() {
                break;
            }
            out.push(read(item));
        }
        return out;
    }
    let items = std::sync::Mutex::new(items.into_iter().enumerate());
    let stopped = std::sync::atomic::AtomicBool::new(false);
    let next = || {
        if stopped.load(std::sync::atomic::Ordering::Relaxed) || cancel.is_cancelled() {
            return None;
        }
        items
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .next()
    };
    /// Stops the readers as one unwinds.
    struct Stop<'a>(&'a std::sync::atomic::AtomicBool);
    impl Drop for Stop<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                self.0.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
    let mut done: Vec<(usize, R)> = std::thread::scope(|scope| {
        let readers: Vec<_> = (0..threads)
            .filter_map(|_| {
                std::thread::Builder::new()
                    .spawn_scoped(scope, || {
                        let _stop = Stop(&stopped);
                        let mut done = Vec::new();
                        while let Some((index, item)) = next() {
                            done.push((index, read(item)));
                        }
                        done
                    })
                    .ok()
            })
            .collect();
        let mut done: Vec<_> = readers
            .into_iter()
            .flat_map(|reader| {
                reader
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect();
        // Left when no reader could be started.
        while let Some((index, item)) = next() {
            done.push((index, read(item)));
        }
        done
    });
    done.sort_unstable_by_key(|(index, _)| *index);
    done.into_iter().map(|(_, read)| read).collect()
}

/// [`Catalog::fill_capture_times`] in `w`'s transaction.
pub(in crate::catalog) fn fill_capture_times(
    w: &mut Write<'_>,
    times: &[(PhotoId, String)],
) -> Result<()> {
    // Two statements, each on an index, rather than one OR that scans.
    for (id, captured) in times {
        w.execute(
            sql!("UPDATE photos SET captured=?1 WHERE id=?2 AND captured=''"),
            &[captured, id],
        )?;
        w.execute(
            sql!("UPDATE photos SET captured=?1 WHERE master_id=?2 AND captured=''"),
            &[captured, id],
        )?;
    }
    Ok(())
}

/// The catalog folder at `logical` in `root`, made if there is none, in
/// `w`'s transaction.
pub(in crate::catalog) fn folder_id(
    w: &mut Write<'_>,
    root: RootId,
    logical: &str,
) -> Result<FolderId> {
    let existing: Option<FolderId> = w.read_one(
        sql!(
            "SELECT min(f.id) FROM folders f JOIN folder_paths p ON p.folder=f.id
             WHERE f.root=? AND p.path=?"
        ),
        &[&root, &logical],
    )?;
    if let Some(id) = existing {
        return Ok(id);
    }
    // Older releases read the folder in this system's form.
    let native: PathBuf = super::locations::names(logical).collect();
    let id: FolderId = w.insert_returning_id(
        sql!("INSERT INTO folders(root,relative_path) VALUES(?,?) RETURNING id"),
        &[&root, &native.to_string_lossy()],
    )?;
    w.execute(
        sql!("INSERT INTO folder_paths(folder,path) VALUES(?,?)"),
        &[&id, &logical],
    )?;
    Ok(id)
}

/// Non-hidden regular photo filenames in `dir`, for RAW+JPEG stem-ambiguity
/// checks.
fn disk_photo_filenames(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let kind = e.file_type().ok()?;
            let path = e.path();
            if kind.is_symlink()
                || !kind.is_file()
                || crate::storage::is_hidden(&path)
                || !crate::storage::is_photo(&path)
            {
                return None;
            }
            e.file_name().into_string().ok()
        })
        .collect()
}

/// Cached per-directory catalog master and disk-photo listings reused across
/// a single write transaction to avoid O(N²) directory enumerations and queries.
struct DirPairingCache {
    normalized_existing: Vec<String>,
    catalog_by_normalized: HashMap<String, String>,
    disk_photos: Vec<String>,
}

impl DirPairingCache {
    fn record_master(&mut self, name: &str) {
        if !self.normalized_existing.iter().any(|n| n == name) {
            self.normalized_existing.push(name.to_string());
        }
    }
}

fn load_dir_pairing_cache<'a>(
    w: &mut Write<'_>,
    cache: &'a mut HashMap<(RootId, String, PathBuf), DirPairingCache>,
    root: RootId,
    logical: &str,
    dir: &Path,
) -> Result<&'a DirPairingCache> {
    let key = (root, logical.to_string(), dir.to_path_buf());
    if !cache.contains_key(&key) {
        let existing_masters: Vec<String> = w.read(
            sql!(
                "SELECT filename FROM photos WHERE master_id IS NULL AND folder IN
                 (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
                  WHERE f.root=? AND p.path=?)"
            ),
            &[&root, &logical],
        )?;
        let disk_photos = disk_photo_filenames(dir);
        let (normalized_existing, catalog_by_normalized) =
            super::paired_sidecars::normalize_existing_for_dir(
                dir,
                &disk_photos,
                &existing_masters,
            );
        cache.insert(
            key.clone(),
            DirPairingCache {
                normalized_existing,
                catalog_by_normalized,
                disk_photos,
            },
        );
    }
    Ok(cache.get(&key).expect("just inserted"))
}

/// Transaction-time non-aliasing and stem-ambiguity guard for attaching paired
/// JPEG sidecars during `execute_add_import`.
#[allow(clippy::too_many_arguments)]
fn attach_add_import_sidecars(
    w: &mut Write<'_>,
    master_id: PhotoId,
    root: RootId,
    logical: &str,
    master_path: &Path,
    exts: &[String],
    reserved: &std::collections::HashSet<String>,
    dir_cache: &mut HashMap<(RootId, String, PathBuf), DirPairingCache>,
) -> Result<()> {
    let Some(master_name) = master_path.file_name().and_then(|n| n.to_str()) else {
        return Ok(());
    };
    let dir = crate::storage::parent_dir(master_path);
    let ctx = load_dir_pairing_cache(w, dir_cache, root, logical, dir)?;
    for ext in exts {
        if !super::paired_sidecars::is_jpeg_ext(ext) {
            continue;
        }
        let Some(expected) = super::paired_sidecars::sidecar_filename(master_name, ext) else {
            continue;
        };
        // Resolve the actual on-disk filename so case-sensitive volumes with
        // differing stem case (e.g. `img_0001.CR3` + `IMG_0001.JPG`) still
        // locate the unique paired JPEG without conflating multiple siblings.
        let disk_name = if let Some(exact) = ctx.disk_photos.iter().find(|n| *n == &expected) {
            exact.clone()
        } else {
            let mut matches = ctx
                .disk_photos
                .iter()
                .filter(|n| super::paired_sidecars::same_name_caseless(n, &expected));
            match (matches.next(), matches.next()) {
                (Some(only), None) => only.clone(),
                _ => continue,
            }
        };
        let Some((_, disk_ext)) = super::paired_sidecars::stem_and_ext(&disk_name) else {
            continue;
        };
        let sidecar_path = dir.join(&disk_name);
        let on_disk = std::fs::symlink_metadata(&sidecar_path)
            .is_ok_and(|m| m.is_file() && !m.file_type().is_symlink());
        if !on_disk {
            continue;
        }
        let is_reserved = reserved.contains(&super::sidecar::caseless(sidecar_path.as_os_str()))
            || sidecar_path
                .canonicalize()
                .ok()
                .is_some_and(|c| reserved.contains(&super::sidecar::caseless(c.as_os_str())));
        if is_reserved {
            continue;
        }
        if known_in_photos_or_sidecars(w, root, logical, &sidecar_path, &[master_id])? {
            continue;
        }
        let pairing = super::paired_sidecars::pair_directory(
            &ctx.normalized_existing,
            &ctx.disk_photos,
            std::slice::from_ref(&disk_name),
            false,
        );
        if pairing.existing_raw_jpegs.iter().any(|(raw, jpeg)| {
            super::paired_sidecars::same_name_caseless(raw, master_name)
                && super::paired_sidecars::same_name_caseless(jpeg, &disk_name)
        }) {
            super::paired_sidecars::attach_ext(w, master_id, master_name, disk_ext)?;
        }
    }
    Ok(())
}

/// The photo files below `folder` ([`crate::storage::is_photo`]), not hidden
/// and not through a symbolic link.
pub(in crate::catalog) fn walk(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    walk_into(folder, &mut files)?;
    Ok(files)
}
fn walk_into(p: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(p)? {
        let e = entry?;
        let t = e.file_type()?;
        if t.is_symlink() || crate::storage::is_hidden(&e.path()) {
            continue;
        }
        if t.is_dir() {
            walk_into(&e.path(), files)?
        } else if crate::storage::is_photo(&e.path()) {
            files.push(e.path());
        }
    }
    Ok(())
}

/// Whether the catalog has a `photos` row at `file` in the folder at `logical`
/// of `root` (matching `photos.filename` only, never `photo_sidecars`).
pub(in crate::catalog) fn known_in_photos(
    r: &impl Reads,
    root: RootId,
    logical: &str,
    file: &Path,
) -> Result<bool> {
    Ok(known_photo_id_in_photos(r, root, logical, file, &[])?.is_some())
}

/// Alias for [`known_in_photos`] during migration of callers.
pub(in crate::catalog) fn known(
    r: &impl Reads,
    root: RootId,
    logical: &str,
    file: &Path,
) -> Result<bool> {
    known_in_photos(r, root, logical, file)
}

/// Whether `file` in `(root, logical)` is already claimed by any `photos` row
/// or any master's `photo_sidecars` row (matching sidecars by
/// `sidecar::caseless`), excluding rows in `exclude_photos`.
pub(in crate::catalog) fn known_in_photos_or_sidecars(
    r: &impl Reads,
    root: RootId,
    logical: &str,
    file: &Path,
    exclude_photos: &[PhotoId],
) -> Result<bool> {
    Ok(known_in_photos_or_sidecars_id(r, root, logical, file, exclude_photos)?.is_some())
}

/// The master photo id claiming `file` in `(root, logical)` via `photos` or
/// `photo_sidecars` (matching sidecars by `sidecar::caseless`), excluding
/// `exclude_photos`.
pub(in crate::catalog) fn known_in_photos_or_sidecars_id(
    r: &impl Reads,
    root: RootId,
    logical: &str,
    file: &Path,
    exclude_photos: &[PhotoId],
) -> Result<Option<PhotoId>> {
    if let Some(id) = known_photo_id_in_photos(r, root, logical, file, exclude_photos)? {
        return Ok(Some(id));
    }
    let Some(target) = file.file_name() else {
        return Ok(None);
    };
    let want = super::sidecar::caseless(target);
    row! {
        struct SidecarRow {
            id: PhotoId,
            filename: String,
            extension: String,
        }
    }
    let rows: Vec<SidecarRow> = r.read(
        sql!(
            "SELECT p.id, p.filename, s.extension
             FROM photos p
             JOIN photo_sidecars s ON s.photo = p.id
             WHERE p.master_id IS NULL AND p.folder IN
             (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
              WHERE f.root=? AND p.path=?)
             ORDER BY p.id"
        ),
        &[&root, &logical],
    )?;
    Ok(rows
        .into_iter()
        .find(|row| {
            !exclude_photos.contains(&row.id)
                && super::paired_sidecars::sidecar_filename(&row.filename, &row.extension)
                    .is_some_and(|name| {
                        super::sidecar::caseless(std::ffi::OsStr::new(&name)) == want
                    })
        })
        .map(|row| row.id))
}

/// The master photo id (or virtual copy if no master exists) in `photos` at
/// `file` in the folder at `logical` of `root`, excluding `exclude_photos`.
fn known_photo_id_in_photos(
    r: &impl Reads,
    root: RootId,
    logical: &str,
    file: &Path,
    exclude_photos: &[PhotoId],
) -> Result<Option<PhotoId>> {
    let filename = file.file_name().unwrap_or_default().to_string_lossy();
    let ids: Vec<PhotoId> = r.read(
        sql!(
            "SELECT id FROM photos WHERE filename=? AND folder IN
             (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
              WHERE f.root=? AND p.path=?)
             ORDER BY master_id IS NOT NULL, id"
        ),
        &[&filename, &root, &logical],
    )?;
    Ok(ids.into_iter().find(|id| !exclude_photos.contains(id)))
}

/// The master photo id (or virtual copy if no master exists) at `file` in the
/// folder at `logical` of `root`, checking both `photos` and `photo_sidecars`.
/// When a `photo_sidecars` entry differs in spelling from `file`'s filename,
/// verifies on disk (via [`rawmakase_fs::entry`] file identity, or unique
/// caseless match when the exact expected filename is absent) so distinct
/// case-only siblings on case-sensitive volumes are never conflated.
fn known_photo_id_on_disk(
    r: &impl Reads,
    root: RootId,
    logical: &str,
    canon_dir: &Path,
    file: &Path,
) -> Result<Option<PhotoId>> {
    if let Some(id) = known_photo_id_in_photos(r, root, logical, file, &[])? {
        return Ok(Some(id));
    }
    let Some(target) = file.file_name().and_then(|n| n.to_str()) else {
        return Ok(None);
    };
    let want = super::sidecar::caseless(std::ffi::OsStr::new(target));
    row! {
        struct SidecarRow {
            id: PhotoId,
            filename: String,
            extension: String,
        }
    }
    let rows: Vec<SidecarRow> = r.read(
        sql!(
            "SELECT p.id, p.filename, s.extension
             FROM photos p
             JOIN photo_sidecars s ON s.photo = p.id
             WHERE p.master_id IS NULL AND p.folder IN
             (SELECT f.id FROM folders f JOIN folder_paths p ON p.folder=f.id
              WHERE f.root=? AND p.path=?)
             ORDER BY p.id"
        ),
        &[&root, &logical],
    )?;
    for row in rows {
        let Some(sidecar_name) =
            super::paired_sidecars::sidecar_filename(&row.filename, &row.extension)
        else {
            continue;
        };
        if sidecar_name == target {
            return Ok(Some(row.id));
        }
        if super::sidecar::caseless(std::ffi::OsStr::new(&sidecar_name)) != want {
            continue;
        }
        let exact_path = canon_dir.join(&sidecar_name);
        match (rawmakase_fs::entry(&exact_path), rawmakase_fs::entry(file)) {
            (Ok(a), Ok(b)) => {
                if a.id == b.id {
                    return Ok(Some(row.id));
                }
            }
            (Err(rawmakase_fs::FsError::NotFound), Ok(b))
                if b.kind == rawmakase_fs::EntryKind::File =>
            {
                // Exact expected spelling is absent on disk (e.g. `img_0001.CR3`
                // paired with `IMG_0001.JPG` on a case-sensitive volume): match
                // only when `file` is the sole caseless-matching file in `canon_dir`.
                let mut matches = std::fs::read_dir(canon_dir)
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|e| {
                        e.file_type().is_ok_and(|t| t.is_file() && !t.is_symlink())
                            && super::sidecar::caseless(&e.file_name()) == want
                    });
                if let (Some(only), None) = (matches.next(), matches.next())
                    && only.file_name() == std::ffi::OsStr::new(target)
                {
                    return Ok(Some(row.id));
                }
            }
            _ => {}
        }
    }
    Ok(None)
}

/// `result`, unless the database failed: what one photo's files hold that
/// can't be stored leaves the photo without it, but a failing database
/// keeps nothing.
fn refused<T>(result: Result<T>) -> Result<Result<T>> {
    match result {
        Err(e) if is_storage_error(&e) => Err(e),
        other => Ok(other),
    }
}

/// A photo to add and what its files hold, read before it is written, with
/// its caller's `place` for it.
pub(in crate::catalog) struct NewPhoto<P> {
    pub(in crate::catalog) file: PathBuf,
    pub(in crate::catalog) place: P,
    /// What it is as it enters the catalog (see [`ImportFacts`]).
    pub(in crate::catalog) facts: ImportFacts,
    edit: Option<NewEdit>,
    metadata: Option<super::FileMetadata>,
    /// Its sidecars that could not be read, or were ignored.
    report: super::SidecarReport,
    defaults: super::defaults::Fill,
}

/// A photo's `photo_import_facts` row as stored: its original name, EXIF
/// capture time, size and whether its EXIF was read.
#[cfg(any(test, feature = "test-support"))]
pub(in crate::catalog) type StoredFacts = (String, Option<String>, Option<i64>, bool);

/// What a photo is as it enters the catalog, kept in `photo_import_facts`:
/// its file's name then, its size, and the capture time its file's EXIF
/// gives, once read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::catalog) struct ImportFacts {
    pub(in crate::catalog) original_name: String,
    /// `None` when the file's size could not be read.
    pub(in crate::catalog) size: Option<u64>,
    /// The EXIF capture time once read (`Some(None)`: the file has none);
    /// `None` leaves it to the background read of capture times.
    pub(in crate::catalog) exif_captured: Option<Option<String>>,
    /// The file is still to be read in the background, though its capture
    /// time is known: for the camera's GPS, which that read gives too.
    pub(in crate::catalog) read_again: bool,
}
impl ImportFacts {
    /// Those Add Folder and Synchronize know of the file at `file`: its
    /// name and size; its EXIF is read later, in the background.
    fn of_file(file: &Path) -> Self {
        Self {
            original_name: file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            size: std::fs::metadata(file).ok().map(|m| m.len()),
            exif_captured: None,
            read_again: false,
        }
    }
    /// Records them for new photo `photo`, in `w`'s transaction.
    pub(in crate::catalog) fn insert(&self, w: &mut Write<'_>, photo: PhotoId) -> Result<()> {
        let size = self.size.map(|s| s as i64);
        let (read, captured) = match &self.exif_captured {
            Some(captured) => (i64::from(!self.read_again), captured.as_deref()),
            None => (0, None),
        };
        w.execute(
            sql!(
                "INSERT INTO photo_import_facts(photo, original_name, exif_captured, size, exif_read)
                 VALUES(?, ?, ?, ?, ?)"
            ),
            &[&photo, &self.original_name, &captured, &size, &read],
        )?;
        Ok(())
    }
}

/// Inserts photos read by [`Catalog::read_new_photos`] in the transaction of
/// [`Catalog::write_new_photos`], keeping the edits it stores to be told of
/// the commit.
pub(in crate::catalog) struct PhotoWriter {
    edited_at: String,
    edits: Vec<super::edit_rows::CheckedChange>,
}
impl PhotoWriter {
    /// Inserts `photo` into catalog folder `folder` as one of import batch
    /// `batch`, with its legacy edit, its files' metadata and, where those
    /// were all read, the defaults where they have no value. The caller
    /// checked that the folder has no photo of that name. Returns the new
    /// photo and what reading its sidecars found, including metadata that
    /// could not be stored.
    pub(in crate::catalog) fn insert<P>(
        &mut self,
        w: &mut Write<'_>,
        photo: NewPhoto<P>,
        folder: FolderId,
        batch: i64,
    ) -> Result<(PhotoId, super::SidecarReport)> {
        let file = photo.file;
        let filename = file.file_name().unwrap().to_string_lossy();
        let format = file
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_uppercase();
        let id = super::photo_ids::allocate(w)?;
        w.execute(
            sql!("INSERT INTO photos(id,folder,filename,original_path,format) VALUES(?,?,?,?,?)"),
            &[&id, &folder, &filename, &file.to_string_lossy(), &format],
        )?;
        super::photo_uuids::give(w, id)?;
        w.execute(
            sql!("INSERT INTO photo_imports(photo, batch) VALUES(?, ?)"),
            &[&id, &batch],
        )?;
        photo.facts.insert(w, id)?;
        if let Some(edit) = photo.edit {
            // An edit an older release saved that can't be kept stays
            // unused on disk; a starting edit fails the import.
            let required = edit.required;
            let written = w.savepoint(|w| {
                for (hash, data) in &edit.bitmaps {
                    super::edits::insert_bitmap(w, hash, data)?;
                }
                let change = edit.checked.change(id);
                super::edit_rows::write_edit(w, &change, &self.edited_at)?;
                Ok(change)
            });
            let written = refused(written)?;
            if required {
                self.edits.push(written?);
            } else {
                self.edits.extend(written.ok());
            }
        }
        let mut report = photo.report;
        let mut readable = report.unreadable.is_empty();
        if let Some(read) = &photo.metadata
            && let Err(e) =
                refused(w.savepoint(|w| {
                    super::sidecar::apply(w, id, read, super::Merge::FillEmpty, true)
                }))?
        {
            report.unreadable.push((file.clone(), format!("{e:#}")));
            readable = false;
        }
        // A photo whose metadata couldn't be read may have its own: no
        // default goes in its place.
        if readable {
            super::defaults::fill(w, id, &photo.defaults)?;
        }
        Ok((id, report))
    }
}

/// The edit a new photo comes with: one saved beside it by a release before
/// the catalog, with the bitmaps (hash, compressed) its spots and masks refer
/// to, or the starting edit its importer gives ([`Catalog::import_files_with`]),
/// which is `required`.
struct NewEdit {
    bitmaps: Vec<(String, Vec<u8>)>,
    checked: super::edit_rows::CheckedNew,
    required: bool,
}

/// This computer's locations, for matching folders found on disk.
pub(in crate::catalog) struct Matcher {
    /// Every location: where each root was added, its own and every
    /// folder's on this computer; with its path as the disk has it.
    locations: Vec<(FolderLocation, PathBuf)>,
    roots: HashMap<RootId, Root>,
}
/// Where a root was added and its rows on this computer, as stored and as
/// the disk has them.
struct Root {
    original: String,
    rows: Vec<(String, PathBuf)>,
    original_on_disk: String,
    rows_on_disk: Vec<(String, PathBuf)>,
}
row! {
    struct LocationRow {
        root: RootId,
        relative: String,
        path: String,
    }
}
row! {
    struct RootRow {
        id: RootId,
        original: String,
    }
}
/// What a folder found on disk is in the catalog.
pub(in crate::catalog) enum Matched {
    Place(Place),
    Conflict(Conflict),
    Ambiguous(Vec<FolderLocation>),
}
/// Raw catalog rows a [`Matcher`] is resolved from, read inside a SQLite
/// snapshot so filesystem canonicalization can run after the snapshot closes.
pub(in crate::catalog) struct MatcherRows {
    rows: HashMap<RootId, Vec<(String, PathBuf)>>,
    roots: Vec<(RootId, String)>,
}

impl Matcher {
    pub(in crate::catalog) fn new(catalog: &Catalog) -> Result<Self> {
        Self::read(&catalog.db, &catalog.opener.computer.id)
    }
    /// Reads the catalog rows `computer`'s matcher needs, without touching
    /// the filesystem.
    pub(in crate::catalog) fn read_rows(db: &impl Reads, computer: &str) -> Result<MatcherRows> {
        let mut rows: HashMap<RootId, Vec<(String, PathBuf)>> = HashMap::new();
        let located: Vec<(RootId, String, String)> = db
            .read::<LocationRow>(
                sql!(
                    "SELECT root, relative_path, path FROM folder_locations WHERE computer=?
                     ORDER BY root, relative_path"
                ),
                &[&computer],
            )?
            .into_iter()
            .map(|l| (l.root, l.relative, l.path))
            .collect();
        for (root, relative, path) in located {
            rows.entry(root)
                .or_default()
                .push((relative, PathBuf::from(path)));
        }
        let roots: Vec<(RootId, String)> = db
            .read::<RootRow>(sql!("SELECT id, original_path FROM roots ORDER BY id"), &[])?
            .into_iter()
            .map(|r| (r.id, r.original))
            .collect();
        Ok(MatcherRows { rows, roots })
    }
    /// Resolves `raw` against the disk (`canonicalize`), checking `cancel`
    /// between locations so a stopped scan does not keep probing locations.
    pub(in crate::catalog) fn resolve(
        mut raw: MatcherRows,
        cancel: Cancel<'_>,
        stopped: impl Fn() -> anyhow::Error,
    ) -> Result<Self> {
        // Paths are compared as the disk has them (no symlinks, no trailing
        // separators); one that isn't there stays as it is.
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let mut locations = Vec::new();
        let mut roots = HashMap::new();
        for (root, original) in raw.roots {
            if cancel.is_cancelled() {
                return Err(stopped());
            }
            let own = raw.rows.remove(&root).unwrap_or_default();
            // Where it was added counts even when it is located elsewhere
            // here: what is left there is then a stale copy, reported by the
            // forward check, never a second root.
            let path = PathBuf::from(&original);
            let original_real = real(&path);
            let original_on_disk = original_real.to_string_lossy().into_owned();
            locations.push((
                FolderLocation {
                    root,
                    relative: String::new(),
                    path,
                },
                original_real,
            ));
            let mut rows_on_disk = Vec::with_capacity(own.len());
            for (relative, path) in &own {
                if cancel.is_cancelled() {
                    return Err(stopped());
                }
                let on_disk = real(path);
                locations.push((
                    FolderLocation {
                        root,
                        relative: relative.clone(),
                        path: path.clone(),
                    },
                    on_disk.clone(),
                ));
                rows_on_disk.push((relative.clone(), on_disk));
            }
            roots.insert(
                root,
                Root {
                    original,
                    rows: own,
                    original_on_disk,
                    rows_on_disk,
                },
            );
        }
        Ok(Self { locations, roots })
    }
    /// The locations of `computer`, read in `db`'s transaction.
    pub(in crate::catalog) fn read(db: &impl Reads, computer: &str) -> Result<Self> {
        let raw = Self::read_rows(db, computer)?;
        Self::resolve(raw, Cancel::NEVER, || anyhow::anyhow!("cancelled"))
    }
    /// Whether a root or folder location is at `directory` or below it, as
    /// the disk has them: then it can't become a root of its own.
    pub(in crate::catalog) fn holds_below(&self, directory: &Path) -> bool {
        self.locations
            .iter()
            .any(|(_, on_disk)| on_disk.starts_with(directory))
    }
    /// Where `directory`, found below the `chosen` folder, goes.
    pub(in crate::catalog) fn place(
        &self,
        directory: &Path,
        chosen: &Path,
        choices: &[Choice],
    ) -> Matched {
        // The directory as the disk spells it, as the locations are compared.
        let on_disk_dir = directory
            .canonicalize()
            .unwrap_or_else(|_| directory.to_path_buf());
        // (specificity, location, logical path, whether it resolves back here)
        let mut candidates = Vec::new();
        for (location, on_disk) in &self.locations {
            let root = &self.roots[&location.root];
            // A directory is below a location as the disk spells both (Add
            // Folder's, canonicalized), or as the catalog stores the location
            // (Synchronize's and Find on Disk's, built from it). The two
            // differ on Windows, where only the disk's has the `\\?\` prefix,
            // and through symbolic links (issue #941). The names below the
            // location stay as the caller has them where they can, as they
            // are the catalog folder's; a location only the disk's spelling
            // of the directory is below still counts, so the most specific
            // one wins.
            let (rest, original, rows, here) = if let Ok(rest) = directory.strip_prefix(on_disk) {
                (rest, &root.original_on_disk, &root.rows_on_disk, directory)
            } else if let Ok(rest) = directory.strip_prefix(&location.path) {
                (rest, &root.original, &root.rows, directory)
            } else if let Ok(rest) = on_disk_dir.strip_prefix(on_disk) {
                (
                    rest,
                    &root.original_on_disk,
                    &root.rows_on_disk,
                    on_disk_dir.as_path(),
                )
            } else {
                continue;
            };
            let logical = join(&location.relative, &logical_from_os(rest));
            // The folder it would be must be found right here, not hidden by a
            // more specific location elsewhere.
            let found =
                resolve_in(original, rows, &logical, cfg!(windows)).as_deref() == Some(here);
            candidates.push((on_disk.components().count(), location, logical, found));
        }
        if candidates.is_empty() {
            let rest = directory.strip_prefix(chosen).unwrap_or(Path::new(""));
            return Matched::Place(Place::New(logical_from_os(rest)));
        }
        let valid: Vec<_> = candidates.iter().filter(|c| c.3).collect();
        let Some(best) = valid.iter().map(|c| c.0).max() else {
            let (_, location, logical, _) = candidates.iter().max_by_key(|c| c.0).unwrap();
            let root = &self.roots[&location.root];
            return Matched::Conflict(Conflict {
                directory: directory.to_path_buf(),
                root: location.root,
                relative: logical.clone(),
                located: resolve_in(&root.original, &root.rows, logical, cfg!(windows))
                    .unwrap_or_default(),
            });
        };
        let mut closest: Vec<_> = valid.into_iter().filter(|c| c.0 == best).collect();
        closest.dedup_by(|a, b| a.1.root == b.1.root && a.2 == b.2);
        let distinct: BTreeSet<_> = closest.iter().map(|c| (c.1.root, &c.2)).collect();
        if distinct.len() == 1 {
            let (_, location, logical, _) = closest[0];
            return Matched::Place(Place::Folder(location.root, logical.clone()));
        }
        let mut options: Vec<FolderLocation> = closest.iter().map(|c| c.1.clone()).collect();
        options.sort();
        options.dedup();
        // Only the answer to this very question settles it.
        let answer = choices
            .iter()
            .find(|c| c.options == options)
            .and_then(|choice| {
                closest.iter().find(|c| {
                    c.1.root == choice.chosen.root && c.1.relative == choice.chosen.relative
                })
            });
        if let Some((_, location, logical, _)) = answer {
            return Matched::Place(Place::Folder(location.root, logical.clone()));
        }
        Matched::Ambiguous(options)
    }
}

/// [`Catalog::remove_folders`] in `w`'s transaction.
pub(in crate::catalog) fn remove_folders(
    w: &mut Write<'_>,
    folders: &[FolderId],
) -> Result<Vec<PhotoId>> {
    let mut roots = BTreeSet::new();
    for folder in folders {
        let root: Option<RootId> =
            w.read_optional(sql!("SELECT root FROM folders WHERE id=?"), &[folder])?;
        roots.extend(root);
    }
    let photos = remove_folder_rows(w, folders)?;
    for root in &roots {
        let left: Option<FolderId> =
            w.read_optional(sql!("SELECT id FROM folders WHERE root=?"), &[root])?;
        if left.is_none() {
            w.execute(sql!("DELETE FROM folder_locations WHERE root=?"), &[root])?;
            w.execute(sql!("DELETE FROM roots WHERE id=?"), &[root])?;
        }
    }
    Ok(photos)
}
/// Removes catalog folders `folders` in `w`'s transaction, with their
/// photos and those photos' virtual copies (wherever they are), edits and
/// metadata; their roots stay, even with no folder left. Nothing on disk
/// is touched. Returns the photos removed, sorted. Ungated: its callers
/// decide that the rows may go (Remove Folder from Catalog, or a folder
/// proven in the Trash).
pub(in crate::catalog) fn remove_folder_rows(
    w: &mut Write<'_>,
    folders: &[FolderId],
) -> Result<Vec<PhotoId>> {
    let photos = folder_rows(w, folders)?;
    for photo in &photos {
        super::copies::delete_photo(w, *photo)?;
    }
    for folder in folders {
        super::locations::forget_folder_locations(w, *folder)?;
        w.execute(
            sql!("DELETE FROM folder_mappings WHERE folder=?"),
            &[folder],
        )?;
        w.execute(sql!("DELETE FROM folder_paths WHERE folder=?"), &[folder])?;
        w.execute(sql!("DELETE FROM folders WHERE id=?"), &[folder])?;
    }
    Ok(photos)
}

/// The photos [`remove_folder_rows`] removes with `folders`, sorted: those
/// in them and those photos' virtual copies, wherever they are.
pub(in crate::catalog) fn folder_rows(
    db: &impl Reads,
    folders: &[FolderId],
) -> Result<Vec<PhotoId>> {
    let mut photos = BTreeSet::new();
    for folder in folders {
        let ids: Vec<PhotoId> = db.read(sql!("SELECT id FROM photos WHERE folder=?"), &[folder])?;
        photos.extend(ids);
    }
    // A copy is kept with its master's folder; one found elsewhere
    // still can't outlive its master.
    for master in photos.clone() {
        let copies: Vec<PhotoId> =
            db.read(sql!("SELECT id FROM photos WHERE master_id=?"), &[&master])?;
        photos.extend(copies);
    }
    Ok(photos.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use crate::catalog::db::Reads;
    use crate::catalog::sql;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    #[test]
    fn new_photos_files_are_read_side_by_side_and_kept_in_order() {
        for readers in [super::local_readers(), super::NETWORK_READERS] {
            reads_side_by_side(readers);
        }
        assert!(
            super::side_by_side(Vec::<u32>::new(), 4, rawmakase_cancel::Cancel::NEVER, |n| n)
                .is_empty()
        );
    }

    fn reads_side_by_side(readers: usize) {
        let running = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        let read = super::side_by_side(
            (0..40).collect(),
            readers,
            rawmakase_cancel::Cancel::NEVER,
            |n: u32| {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(now, Ordering::SeqCst);
                // Waits a little for the others, as a slow disk would.
                let started = Instant::now();
                while running.load(Ordering::SeqCst) < readers
                    && started.elapsed() < Duration::from_millis(200)
                {
                    std::thread::yield_now();
                }
                running.fetch_sub(1, Ordering::SeqCst);
                n * 2
            },
        );
        assert_eq!(read, (0..40).map(|n| n * 2).collect::<Vec<_>>());
        assert_eq!(most.load(Ordering::SeqCst), readers);
    }

    #[test]
    fn a_panicking_read_stops_the_others() {
        let reads = AtomicUsize::new(0);
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            super::side_by_side(
                (0..1000).collect(),
                super::local_readers(),
                rawmakase_cancel::Cancel::NEVER,
                |n: u32| {
                    reads.fetch_add(1, Ordering::SeqCst);
                    assert_ne!(n, 3, "unreadable");
                    std::thread::sleep(Duration::from_millis(10));
                },
            )
        }));
        assert!(panicked.is_err());
        // The others stop once it unwinds, after the panic hook (a backtrace
        // can take a while), long before the 2.5 s the rest would take.
        assert!(reads.load(Ordering::SeqCst) < 1000, "{reads:?}");
    }

    #[test]
    fn add_import_adds_only_selected_file_without_scanning_siblings_or_subfolders()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let archive = dir.path().join("archive");
        let nested = archive.join("2025/trip");
        std::fs::create_dir_all(&nested)?;
        let selected = archive.join("root_a.ARW");
        let sibling = archive.join("root_b.ARW");
        let deep = nested.join("deep.ARW");
        std::fs::write(&selected, b"selected raw")?;
        std::fs::write(&sibling, b"sibling raw")?;
        std::fs::write(&deep, b"deep raw")?;

        let catalog_path = dir.path().join("test.rawmakase");
        let mut catalog = super::Catalog::create(&catalog_path)?;
        let req = super::AddImportRequest {
            files: vec![super::AddImportFile {
                path: selected.clone(),
                captured: Some("2026-05-01T12:00:00.000".into()),
                size: Some(12),
                identity: None,
                paired_sidecars: Vec::new(),
            }],
            root_folder: Some(archive.clone()),
            choices: Vec::new(),
            defaults: Default::default(),
            apply: super::super::file_ops::ImportMetadata {
                creator: "Ada".into(),
                copyright: "© Ada".into(),
                keywords: vec![vec!["Archive".into()], vec!["Places".into(), "Lab".into()]],
            },
            skip_duplicates: true,
        };
        let plan = catalog.plan_add_import(&req)?;
        assert!(plan.can_run());
        assert_eq!(plan.add_count(), 1);
        assert_eq!(plan.new_roots, vec![archive.canonicalize()?]);

        let outcome = catalog.execute_add_import(&req, super::Cancel::NEVER)?;
        assert!(!outcome.stopped);
        assert_eq!(outcome.added.len(), 1);
        assert!(outcome.skipped.is_empty());

        let photos = catalog.photos()?;
        assert_eq!(photos.len(), 1);
        assert_eq!(photos[0].filename, "root_a.ARW");
        assert_eq!(photos[0].captured, "2026-05-01T12:00:00.000");
        let meta = catalog.descriptive(outcome.added[0])?;
        assert_eq!(
            meta.creator,
            Some(crate::metadata::Value::Set(vec!["Ada".into()]))
        );
        assert_eq!(
            match meta.copyright {
                Some(crate::metadata::Value::Set(langs)) =>
                    langs.default_text().map(str::to_string),
                _ => None,
            },
            Some("© Ada".into())
        );
        let kws: Vec<String> = catalog
            .keywords(outcome.added[0])?
            .into_iter()
            .map(|k| k.name)
            .collect();
        assert!(kws.contains(&"Archive".to_string()), "{kws:?}");
        assert!(kws.contains(&"Lab".to_string()), "{kws:?}");
        assert_eq!(catalog.folders()?.len(), 1);
        assert_eq!(catalog.previous_import()?, outcome.added);

        // Exact-path check finds only the added photo, not siblings or nested.
        let known = catalog.known_paths(&[selected, sibling, deep])?;
        assert_eq!(known, vec![Some(outcome.added[0]), None, None]);

        // Planning the same file again marks it already_in_catalog even with
        // skip_duplicates turned off.
        let mut req_again = req.clone();
        req_again.skip_duplicates = false;
        let plan_again = catalog.plan_add_import(&req_again)?;
        assert!(!plan_again.can_run());
        assert!(plan_again.photos[0].already_in_catalog);
        assert_eq!(
            plan_again.photos[0].skipped.as_deref(),
            Some("Already in catalog")
        );
        Ok(())
    }

    #[test]
    fn add_import_across_multiple_folders_adds_all_in_one_batch() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let f1 = dir.path().join("trip1");
        let f2 = dir.path().join("trip2");
        std::fs::create_dir_all(f1.join("sub"))?;
        std::fs::create_dir_all(f2.join("sub"))?;
        let a = f1.join("a.ARW");
        let b = f2.join("b.ARW");
        std::fs::write(&a, b"raw a")?;
        std::fs::write(f1.join("sib1.ARW"), b"sib1")?;
        std::fs::write(f1.join("sub/nested1.ARW"), b"n1")?;
        std::fs::write(&b, b"raw b")?;
        std::fs::write(f2.join("sib2.ARW"), b"sib2")?;
        std::fs::write(f2.join("sub/nested2.ARW"), b"n2")?;

        let catalog_path = dir.path().join("test.rawmakase");
        let mut catalog = super::Catalog::create(&catalog_path)?;
        let req = super::AddImportRequest {
            files: vec![
                super::AddImportFile {
                    path: a,
                    captured: None,
                    size: None,
                    identity: None,
                    paired_sidecars: Vec::new(),
                },
                super::AddImportFile {
                    path: b,
                    captured: None,
                    size: None,
                    identity: None,
                    paired_sidecars: Vec::new(),
                },
            ],
            root_folder: None,
            choices: Vec::new(),
            defaults: Default::default(),
            apply: Default::default(),
            skip_duplicates: true,
        };
        let plan = catalog.plan_add_import(&req)?;
        assert!(plan.can_run());
        assert_eq!(plan.add_count(), 2);
        assert_eq!(plan.new_roots.len(), 2);

        let outcome = catalog.execute_add_import(&req, super::Cancel::NEVER)?;
        assert_eq!(outcome.added.len(), 2);
        assert_eq!(catalog.photos()?.len(), 2);
        assert_eq!(catalog.previous_import()?.len(), 2);
        Ok(())
    }

    #[test]
    fn add_import_respects_cancel_and_never_writes() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("photos");
        std::fs::create_dir(&folder)?;
        let raw = folder.join("a.ARW");
        std::fs::write(&raw, b"raw")?;
        let catalog_path = dir.path().join("test.rawmakase");
        let mut catalog = super::Catalog::create(&catalog_path)?;
        let cancel = std::sync::atomic::AtomicBool::new(true);
        let req = super::AddImportRequest {
            files: vec![super::AddImportFile {
                path: raw,
                captured: None,
                size: None,
                identity: None,
                paired_sidecars: Vec::new(),
            }],
            root_folder: Some(folder),
            choices: Vec::new(),
            defaults: Default::default(),
            apply: Default::default(),
            skip_duplicates: true,
        };
        let outcome = catalog.execute_add_import(&req, super::Cancel::new(&cancel))?;
        assert!(outcome.stopped);
        assert!(outcome.added.is_empty());
        assert!(catalog.photos()?.is_empty());
        Ok(())
    }

    #[test]
    fn side_by_side_stops_early_when_cancelled() {
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let reads = AtomicUsize::new(0);
        let out = super::side_by_side(
            (0..1000).collect(),
            super::local_readers(),
            rawmakase_cancel::Cancel::new(&cancel),
            |n: u32| {
                reads.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    cancel.store(true, Ordering::SeqCst);
                }
                std::thread::sleep(Duration::from_millis(5));
                n
            },
        );
        assert!(reads.load(Ordering::SeqCst) < 1000, "{reads:?}");
        assert!(out.len() < 1000);
    }

    #[test]
    fn known_paths_resolves_subfolder_under_ambiguous_locations() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let archive = dir.path().join("archive");
        let sub = archive.join("2026/trip");
        std::fs::create_dir_all(&sub)?;
        let root_b = archive.join("b.ARW");
        let sub_a = sub.join("a.ARW");
        let sub_b = sub.join("b.ARW");
        std::fs::write(&root_b, b"root b")?;
        std::fs::write(&sub_a, b"sub a")?;
        std::fs::write(&sub_b, b"sub b")?;

        let catalog_path = dir.path().join("test.rawmakase");
        let mut catalog = super::Catalog::create(&catalog_path)?;
        let added = catalog
            .import_files(
                &archive,
                &[root_b, sub_a.clone()],
                &Default::default(),
                || true,
            )?
            .unwrap();
        assert_eq!(added.added.len(), 2);
        let sub_a_id = catalog
            .photos()?
            .into_iter()
            .find(|p| p.filename == "a.ARW")
            .unwrap()
            .id;

        // Add a second root pointing to the same `archive` path on this
        // computer so `Matcher::place` reports `Matched::Ambiguous` for
        // directories under `archive`.
        let canon_archive = archive.canonicalize()?;
        let computer = catalog.opener.computer.id.clone();
        catalog.db.write_immediate(|w| {
            let root2: super::RootId = w.insert_returning_id(
                sql!("INSERT INTO roots(original_path) VALUES(?) RETURNING id"),
                &[&canon_archive.to_string_lossy()],
            )?;
            w.execute(
                sql!(
                    "INSERT INTO folder_locations(root, relative_path, computer, path)
                     VALUES(?1, '', ?2, ?3)"
                ),
                &[&root2, &computer, &canon_archive.to_string_lossy()],
            )?;
            Ok(())
        })?;

        let known = catalog.known_paths(&[sub_a, sub_b])?;
        assert_eq!(
            known,
            vec![Some(sub_a_id), None],
            "subfolder photo must match its own logical folder and must not falsely match root/b.ARW"
        );
        Ok(())
    }

    #[test]
    fn add_import_avoids_nested_roots_across_folders_and_existing_roots() -> anyhow::Result<()> {
        // Case 1: existing root `/archive/2025/trip`; Add with `root_folder: Some("/archive")`
        // for `/archive/2024/photo.ARW` picks `/archive/2024` instead of enclosing `/archive`.
        let dir = tempfile::tempdir()?;
        let archive = dir.path().join("archive");
        let trip2025 = archive.join("2025/trip");
        let dir2024 = archive.join("2024");
        std::fs::create_dir_all(&trip2025)?;
        std::fs::create_dir_all(&dir2024)?;
        let existing = trip2025.join("old.ARW");
        let new_photo = dir2024.join("new.ARW");
        std::fs::write(&existing, b"old")?;
        std::fs::write(&new_photo, b"new")?;

        let catalog_path = dir.path().join("case1.rawmakase");
        let mut catalog = super::Catalog::create(&catalog_path)?;
        catalog.import_files(&trip2025, &[existing], &Default::default(), || true)?;

        let req = super::AddImportRequest {
            files: vec![super::AddImportFile {
                path: new_photo,
                captured: None,
                size: None,
                identity: None,
                paired_sidecars: Vec::new(),
            }],
            root_folder: Some(archive.clone()),
            choices: Vec::new(),
            defaults: Default::default(),
            apply: Default::default(),
            skip_duplicates: true,
        };
        let plan = catalog.plan_add_import(&req)?;
        assert_eq!(plan.new_roots, vec![dir2024.canonicalize()?]);

        // Case 1b: a file directly in `/archive` (whose own parent holds existing
        // root `/archive/2025/trip`) is refused rather than creating an enclosing root.
        let top_in_archive = archive.join("top.ARW");
        std::fs::write(&top_in_archive, b"top in archive")?;
        let req_enclosing = super::AddImportRequest {
            files: vec![super::AddImportFile {
                path: top_in_archive,
                captured: None,
                size: None,
                identity: None,
                paired_sidecars: Vec::new(),
            }],
            root_folder: None,
            choices: Vec::new(),
            defaults: Default::default(),
            apply: Default::default(),
            skip_duplicates: true,
        };
        let plan_enclosing = catalog.plan_add_import(&req_enclosing)?;
        assert!(!plan_enclosing.photos[0].will_add);
        assert!(
            plan_enclosing.photos[0]
                .skipped
                .as_deref()
                .is_some_and(|s| s.contains("holds folders of the catalog")),
            "{:?}",
            plan_enclosing.photos[0]
        );
        assert!(plan_enclosing.new_roots.is_empty());

        // Case 2: multi-folder Add (`root_folder: None`) with ancestor + descendant
        // folders creates a single root `/multi`, folding `/multi/2026` as a subfolder.
        let multi = dir.path().join("multi");
        let multi_sub = multi.join("2026");
        std::fs::create_dir_all(&multi_sub)?;
        let top = multi.join("a.ARW");
        let nested = multi_sub.join("b.ARW");
        std::fs::write(&top, b"top")?;
        std::fs::write(&nested, b"nested")?;

        let catalog2_path = dir.path().join("case2.rawmakase");
        let mut catalog2 = super::Catalog::create(&catalog2_path)?;
        let req2 = super::AddImportRequest {
            files: vec![
                super::AddImportFile {
                    path: top,
                    captured: None,
                    size: None,
                    identity: None,
                    paired_sidecars: Vec::new(),
                },
                super::AddImportFile {
                    path: nested,
                    captured: None,
                    size: None,
                    identity: None,
                    paired_sidecars: Vec::new(),
                },
            ],
            root_folder: None,
            choices: Vec::new(),
            defaults: Default::default(),
            apply: Default::default(),
            skip_duplicates: true,
        };
        let plan2 = catalog2.plan_add_import(&req2)?;
        assert_eq!(plan2.new_roots, vec![multi.canonicalize()?]);
        let outcome2 = catalog2.execute_add_import(&req2, super::Cancel::NEVER)?;
        assert_eq!(outcome2.added.len(), 2);
        let root_count: i64 = catalog2
            .db
            .snapshot(|s| s.read_one(sql!("SELECT COUNT(*) FROM roots"), &[]))?;
        assert_eq!(root_count, 1);

        // Case 3: a skipped shallower candidate (reserved by an unresolved
        // import) does not drag a surviving descendant into the ancestor root.
        let skip_top = dir.path().join("skip_root");
        let skip_sub = skip_top.join("2026");
        std::fs::create_dir_all(&skip_sub)?;
        let reserved_top = skip_top.join("dup.ARW");
        let valid_sub = skip_sub.join("keep.ARW");
        std::fs::write(&reserved_top, b"dup")?;
        std::fs::write(&valid_sub, b"keep")?;
        let canon_reserved_top = reserved_top.canonicalize()?;

        let catalog3_path = dir.path().join("case3.rawmakase");
        let mut catalog3 = super::Catalog::create(&catalog3_path)?;
        let computer = catalog3.opener.computer.id.clone();
        catalog3.db.write_immediate(|w| {
            let op_id: i64 = w.insert_returning_id(
                sql!(
                    "INSERT INTO file_operations(batch, computer, kind, state, preconditions, created_at, error)
                     VALUES('b2', ?1, 'import_copy', 'planned',
                            '{\"number\":1,\"role\":{\"finish\":{\"batch\":null,\"root\":null}},\"proofs\":{},\"metadata\":{},\"options\":{}}',
                            '2026-01-01T00:00:00Z', NULL)
                     RETURNING id"
                ),
                &[&computer],
            )?;
            w.execute(
                sql!(
                    "INSERT INTO file_operation_members(operation, ordinal, source, destination, state)
                     VALUES(?1, 0, ?2, ?3, 'planned')"
                ),
                &[&op_id, &"/card/dup.ARW", &canon_reserved_top.to_string_lossy()],
            )?;
            Ok(())
        })?;
        let req3 = super::AddImportRequest {
            files: vec![
                super::AddImportFile {
                    path: reserved_top,
                    captured: None,
                    size: None,
                    identity: None,
                    paired_sidecars: Vec::new(),
                },
                super::AddImportFile {
                    path: valid_sub,
                    captured: None,
                    size: None,
                    identity: None,
                    paired_sidecars: Vec::new(),
                },
            ],
            root_folder: None,
            choices: Vec::new(),
            defaults: Default::default(),
            apply: Default::default(),
            skip_duplicates: true,
        };
        let plan3 = catalog3.plan_add_import(&req3)?;
        assert!(!plan3.photos[0].will_add);
        assert!(plan3.photos[1].will_add);
        assert_eq!(plan3.new_roots, vec![skip_sub.canonicalize()?]);
        Ok(())
    }

    #[test]
    fn prepare_add_import_reserved_candidate_does_not_poison_later_valid_photo()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let a_dir = dir.path().join("a");
        let b_dir = dir.path().join("b");
        std::fs::create_dir_all(&a_dir)?;
        std::fs::create_dir_all(&b_dir)?;
        let a_file = a_dir.join("IMG_0001.ARW");
        let b_file = b_dir.join("IMG_0001.ARW");
        std::fs::write(&a_file, b"identical bytes")?;
        std::fs::write(&b_file, b"identical bytes")?;
        let canon_a = a_file.canonicalize()?;

        let catalog_path = dir.path().join("test.rawmakase");
        let mut catalog = super::Catalog::create(&catalog_path)?;
        let computer = catalog.opener.computer.id.clone();
        catalog.db.write_immediate(|w| {
            let op_id: i64 = w.insert_returning_id(
                sql!(
                    "INSERT INTO file_operations(batch, computer, kind, state, preconditions, created_at, error)
                     VALUES('b1', ?1, 'import_copy', 'planned',
                            '{\"number\":1,\"role\":{\"finish\":{\"batch\":null,\"root\":null}},\"proofs\":{},\"metadata\":{},\"options\":{}}',
                            '2026-01-01T00:00:00Z', NULL)
                     RETURNING id"
                ),
                &[&computer],
            )?;
            w.execute(
                sql!(
                    "INSERT INTO file_operation_members(operation, ordinal, source, destination, state)
                     VALUES(?1, 0, ?2, ?3, 'planned')"
                ),
                &[&op_id, &"/card/IMG_0001.ARW", &canon_a.to_string_lossy()],
            )?;
            Ok(())
        })?;

        let req = super::AddImportRequest {
            files: vec![
                super::AddImportFile {
                    path: a_file,
                    captured: Some("2026:05:01 10:00:00".into()),
                    size: Some(15),
                    identity: None,
                    paired_sidecars: Vec::new(),
                },
                super::AddImportFile {
                    path: b_file,
                    captured: Some("2026:05:01 10:00:00".into()),
                    size: Some(15),
                    identity: None,
                    paired_sidecars: Vec::new(),
                },
            ],
            root_folder: None,
            choices: Vec::new(),
            defaults: Default::default(),
            apply: Default::default(),
            skip_duplicates: true,
        };
        let plan = catalog.plan_add_import(&req)?;
        assert!(!plan.photos[0].will_add, "reserved photo must be skipped");
        assert!(
            plan.photos[1].will_add && plan.photos[1].duplicate.is_none(),
            "later valid photo must not be falsely marked as Duplicate::InImport: {:?}",
            plan.photos[1]
        );
        Ok(())
    }

    #[test]
    fn add_import_discards_stale_capture_time_when_file_changes() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().join("shoot");
        std::fs::create_dir(&folder)?;
        let raw = folder.join("shot.ARW");
        std::fs::write(&raw, b"original payload v1")?;
        let scanned_id = crate::storage::Identity::read(&raw)?;

        // Replace the file on disk after scanning while Import Photos is open.
        std::fs::write(&raw, b"replaced payload with different bytes and length v2")?;

        let catalog_path = dir.path().join("test.rawmakase");
        let mut catalog = super::Catalog::create(&catalog_path)?;
        let req = super::AddImportRequest {
            files: vec![super::AddImportFile {
                path: raw,
                captured: Some("2020-01-01T00:00:00.000".into()),
                size: Some(scanned_id.size),
                identity: Some(scanned_id),
                paired_sidecars: Vec::new(),
            }],
            root_folder: Some(folder),
            choices: Vec::new(),
            defaults: Default::default(),
            apply: Default::default(),
            skip_duplicates: true,
        };
        let outcome = catalog.execute_add_import(&req, super::Cancel::NEVER)?;
        assert_eq!(outcome.added.len(), 1);
        let photos = catalog.photos()?;
        assert_eq!(photos.len(), 1);
        assert!(
            photos[0].captured.is_empty(),
            "replaced file must not inherit stale scanned capture time: {:?}",
            photos[0].captured
        );
        Ok(())
    }

    #[test]
    fn add_import_handles_differing_stem_case_existing_raw_attachment_and_case_only_known_paths()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let shoot = dir.path().join("shoot");
        std::fs::create_dir(&shoot)?;
        // 1. Differing stem case (`img_0001.CR3` + `IMG_0001.JPG`) attaches in Add mode.
        let raw = shoot.join("img_0001.CR3");
        let jpg = shoot.join("IMG_0001.JPG");
        std::fs::write(&raw, b"raw-bytes")?;
        std::fs::write(&jpg, b"jpg-bytes")?;

        let catalog_path = dir.path().join("test.rawmakase");
        let mut catalog = super::Catalog::create(&catalog_path)?;
        let req = super::AddImportRequest {
            files: vec![super::AddImportFile {
                path: raw,
                captured: None,
                size: None,
                identity: None,
                paired_sidecars: vec!["JPG".into()],
            }],
            root_folder: Some(shoot.clone()),
            choices: Vec::new(),
            defaults: Default::default(),
            apply: Default::default(),
            skip_duplicates: true,
        };
        let outcome = catalog.execute_add_import(&req, super::Cancel::NEVER)?;
        assert_eq!(outcome.added.len(), 1);
        let raw_id = outcome.added[0];
        assert_eq!(catalog.photos_of(&[raw_id])?[0].sidecars, ["JPG"]);

        // 2. Newly arrived JPEG next to an existing catalog RAW without a JPEG
        // sidecar attaches onto that RAW via `sidecars_attached` without adding
        // a separate photo row or wiping Previous Import.
        let solo_raw = shoot.join("SOLO.CR3");
        std::fs::write(&solo_raw, b"solo-raw")?;
        catalog.import_files(
            &shoot,
            std::slice::from_ref(&solo_raw),
            &Default::default(),
            || true,
        )?;
        let prev_before = catalog.previous_import()?;
        let solo_jpg = shoot.join("SOLO.JPG");
        std::fs::write(&solo_jpg, b"solo-jpg")?;
        let req2 = super::AddImportRequest {
            files: vec![super::AddImportFile {
                path: solo_jpg.clone(),
                captured: None,
                size: None,
                identity: None,
                paired_sidecars: Vec::new(),
            }],
            root_folder: Some(shoot.clone()),
            choices: Vec::new(),
            defaults: Default::default(),
            apply: Default::default(),
            skip_duplicates: true,
        };
        let outcome2 = catalog.execute_add_import(&req2, super::Cancel::NEVER)?;
        assert!(outcome2.added.is_empty());
        assert_eq!(outcome2.sidecars_attached.len(), 1);
        assert_eq!(catalog.previous_import()?, prev_before);
        let solo_photo = catalog
            .photos()?
            .into_iter()
            .find(|p| p.filename == "SOLO.CR3")
            .unwrap();
        assert_eq!(solo_photo.sidecars, ["JPG"]);

        // 3. On case-sensitive volumes, `known_paths` does not conflate a
        // distinct lowercase sibling `SOLO.jpg` with paired `SOLO.JPG`.
        let solo_lower = shoot.join("SOLO.jpg");
        std::fs::write(&solo_lower, b"distinct-lowercase-jpg")?;
        let is_case_sensitive =
            rawmakase_fs::entry(&solo_jpg)?.id != rawmakase_fs::entry(&solo_lower)?.id;
        if is_case_sensitive {
            let known = catalog.known_paths(&[solo_jpg, solo_lower])?;
            assert_eq!(known[0], Some(solo_photo.id));
            assert_eq!(known[1], None);
        }
        Ok(())
    }
}
