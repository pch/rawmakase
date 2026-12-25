//! Independent, versioned SQLite catalogs. Lightroom sources are never opened writable.
//!
//! `Catalog` owns the connection; `schema.sql` owns every table. The catalog's
//! operations are grouped by what they change: browsing queries and relinking
//! here, collections in `collections`, edits in `edits`, virtual copies in
//! `copies`, adding folders in `ingest`, and everything Lightroom-specific
//! under `lightroom`.
use anyhow::{Result, ensure};
use db::{Db, Reads, Write, sql};
use std::path::Path;
use value::row;

pub struct Catalog {
    location: CatalogLocation,
    db: Db,
    /// What it was opened with: the computer whose folder locations apply,
    /// the folders file operations protect and the readers recovery uses.
    opener: std::sync::Arc<Opener>,
    /// The file object the catalog was when it opened, if that could be
    /// told; file operations check it is still the one at its path.
    file: Option<crate::fsops::FileId>,
    /// Where values read from it resolve their stored profiles and calibrations.
    assets: crate::storage::recipe_assets::SharedSource,
    /// What upgrading it as it opened did.
    upgraded: Option<format_upgrade::Upgraded>,
}

mod checksums;
mod collections;
mod copies;
mod db;
mod defaults;
mod descriptive;
mod develop_history;
mod edit_records;
mod edit_rows;
mod editable_previews;
mod edits;
mod export_catalog;
pub mod file_ops;
mod fingerprint;
pub mod folder_sync;
mod format_upgrade;
mod import_catalog;
mod info;
mod ingest;
mod keywords;
pub mod legacy_sidecar;
pub mod lightroom;
mod lightroom_archive;
mod location;
pub mod locations;
mod mask_assets;
mod models;
mod naming;
mod opener;
pub mod paired_sidecars;
mod people;
mod photo_ids;
mod photo_uuids;
mod recipe_assets;
mod rule_inputs;
mod sequences;
#[cfg(any(test, feature = "test-support"))]
pub mod upgrade_fixtures;
// XMP metadata sidecars; `legacy_sidecar` is the old `*.rawmakase.json` edits.
mod sidecar;
mod snapshots;
pub mod sort;
mod stacks;
mod value;
pub use crate::ids::{CollectionId, FolderId, PhotoId, PhotoUuid, RootId, StackId};
#[doc(hidden)]
pub use checksums::{ReadChecksum, SavedChecksums};
pub use collections::{
    CollectionOptions, Member, MembershipChange, Position, RemovedCollections, SmartRules,
};
pub use db::{ReadInterrupt, assert_shape as assert_sql_shape};
pub use defaults::{CameraExifReader, ImportOptions, MetadataDefaults, NewPhotoDefaults};
pub use descriptive::MetadataSnapshot;
pub use develop_history::{
    HistoryNotRead, HistoryUpdate, SavedHistory, SavedStep, StoredHistory, decode_history,
};
pub use edit_records::{ExportRead, PeopleInExport};
pub use edit_rows::{EditRowSnapshot, PreparedEdit};
pub use editable_previews::{
    EditablePreview, RAWMAKASE_DNG, file_name as editable_preview_file_name,
    folder as editable_previews_folder,
};
pub use edits::PreviewEdit;
pub use edits::{EditChange, EditToClear, EditToSave};
pub use export_catalog::{CatalogExport, ExportScope, ExportedFolders};
pub use fingerprint::Conditional;
pub use format_upgrade::{OpeningProgress, Upgraded};
pub use import_catalog::CatalogImport;
pub use ingest::{
    AddImportFile, AddImportOutcome, AddImportPlan, AddImportRequest, Ambiguity, Choice, Conflict,
    FileRefusal, FilesAdded, FolderCatalogSidecars, IMPORT_BURST_SECONDS, PendingBurstStacks,
    PlannedAddPhoto,
};
pub use keywords::{
    KeywordChange, KeywordRows, ListedKeyword, find_typed_keyword, keyword_labels, labels_of,
};
pub use lightroom::HistoryStep;
pub use location::CatalogLocation;
pub use locations::{Override, Overrides, RootLocations};
pub use models::{Collection, CollectionKind, Folder, Photo, QUICK_COLLECTION};
pub use opener::{FileReaders, Opener};
pub use people::{
    FaceDataDeleted, FaceId, FaceReader, FaceScan, FaceState, FacesChanged, FoundFace,
    GroupingInput, NamedFaces, PEOPLE_KEYWORD, PeopleChange, PeopleRows, Person, PersonId,
    Restored, SavedScans, StoredFace,
};
pub use rule_inputs::{KeywordNode, RulePhoto, RuleTexts};
pub use sequences::SavedSequence;
pub use sidecar::{FileMetadata, FilesWritten, names_a_face};
pub use sidecar::{
    RawXmpReader, SidecarAcquire, SidecarGuard, SidecarNaming, SidecarReport, SidecarSettings,
    SidecarSnapshot, WriteOutcome as SidecarWriteOutcome, WriteTarget as SidecarWriteTarget,
    existing_has_develop as sidecar_has_develop,
    existing_has_external_develop as sidecar_has_external_develop, read_file as read_file_metadata,
    reread_file as reread_file_metadata, sidecars, write_file as write_sidecar_file,
    write_target as sidecar_write_target,
};
pub use snapshots::{Snapshot, SnapshotSettings};
pub use stacks::{
    BurstCandidate, SavedStack, StackChange, StackPlace, StackState, StacksChanged, auto_stacks,
    auto_stacks_with_bursts,
};
impl Catalog {
    /// [`Opener::create`].
    fn create_with(path: &Path, opener: std::sync::Arc<Opener>) -> Result<Self> {
        if path.exists() {
            return Err(rawmakase_model::error::Exists::new(format!(
                "Catalog already exists: {}",
                path.display()
            ))
            .into());
        }
        let parent = crate::storage::parent_dir(path);
        std::fs::create_dir_all(parent)?;
        let file = crate::storage::staging_file(parent)?;
        Db::create(file.path())?;
        crate::storage::persist_noclobber(file, path)?;
        Self::open_with(path.into(), opener, &mut |_| {})
    }
    /// [`Opener::open_reporting`].
    fn open_with(
        location: CatalogLocation,
        opener: std::sync::Arc<Opener>,
        progress: &mut dyn FnMut(OpeningProgress),
    ) -> Result<Self> {
        let (db, file) = file_ops::opening(&location, || Db::open(&location));
        let mut catalog = Self {
            db: db?,
            assets: recipe_assets::shared_source(&location),
            location,
            opener,
            file,
            upgraded: None,
        };
        catalog.upgrade_on_open(progress)?;
        catalog.prepare()?;
        Ok(catalog)
    }
    /// [`Opener::open_read_only`].
    fn open_read_only_with(
        location: CatalogLocation,
        opener: std::sync::Arc<Opener>,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<(Self, ReadInterrupt)> {
        let (db, interrupt) = Db::open_read_only_cancellable(&location, cancel)?;
        let catalog = Self {
            db,
            assets: recipe_assets::shared_source(&location),
            location,
            opener,
            file: None,
            upgraded: None,
        };
        Ok((catalog, interrupt))
    }
    /// A new catalog at `path`, opened as tests open one
    /// ([`Opener::for_tests`]).
    #[cfg(any(test, feature = "test-support"))]
    pub fn create(path: &Path) -> Result<Self> {
        Opener::for_tests().create(path)
    }
    /// A new catalog at `path`, opened as tests open one with `readers` of
    /// the photos it adds.
    #[cfg(any(test, feature = "test-support"))]
    pub fn create_reading(path: &Path, readers: FileReaders) -> Result<Self> {
        Opener {
            readers: Some(readers),
            ..Opener::for_tests()
        }
        .create(path)
    }
    /// The catalog at `location`, opened as tests open one
    /// ([`Opener::for_tests`]).
    #[cfg(any(test, feature = "test-support"))]
    pub fn open(location: impl Into<CatalogLocation>) -> Result<Self> {
        Opener::for_tests().open(location)
    }
    /// The catalog at `location`, opened on `computer` and otherwise as
    /// tests open one.
    #[cfg(any(test, feature = "test-support"))]
    pub fn open_as(
        location: impl Into<CatalogLocation>,
        computer: &locations::Computer,
    ) -> Result<Self> {
        Opener::new(computer.clone()).open(location)
    }
    /// What the catalog was opened with, which the catalogs it makes are
    /// opened with too.
    pub fn opener(&self) -> &Opener {
        &self.opener
    }
    /// Where the catalog is, to name it and open it again.
    pub fn location(&self) -> &CatalogLocation {
        &self.location
    }
    /// Readies an open catalog for this computer and gives photos older
    /// releases added their UUIDs. Usually there is nothing to do, and
    /// nothing is written.
    fn prepare(&mut self) -> Result<()> {
        // The schema is idempotent: a catalog from an earlier release gains the
        // tables added since.
        self.db.apply_schema()?;
        locations::prepare(&mut self.db, &self.opener.computer)?;
        photo_uuids::prepare(&mut self.db)
    }
    /// Every photo, in capture order.
    pub fn photos(&self) -> Result<Vec<Photo>> {
        self.photos_among(None)
    }
    /// Those of `ids` the catalog has, each once, as [`Self::photos`] gives
    /// them, in no particular order: for a few photos just added, where reading every
    /// photo of a large catalog again would hold up whoever shows it.
    pub fn photos_of(&self, ids: &[PhotoId]) -> Result<Vec<Photo>> {
        let mut asked = std::collections::HashSet::new();
        let ids: Vec<PhotoId> = (ids.iter().copied())
            .filter(|id| asked.insert(*id))
            .collect();
        self.photos_among(Some(&ids))
    }
    fn photos_among(&self, ids: Option<&[PhotoId]>) -> Result<Vec<Photo>> {
        row! {
            struct PhotoRow {
                id: PhotoId,
                folder: FolderId,
                filename: String,
                captured: String,
                rating: i32,
                flag: i32,
                label: String,
                format: String,
                copy_name: String,
                master: Option<PhotoId>,
                orientation: Option<String>,
                has_lightroom_edits: bool,
                edited: bool,
            }
        }
        row! {
            struct KeywordRow {
                photo: PhotoId,
                keyword: i64,
            }
        }
        row! {
            struct SidecarRow {
                photo: PhotoId,
                extension: String,
            }
        }
        let rows: Vec<PhotoRow> = match ids {
            None => self.db.read(
                sql!(
                    "SELECT p.id,p.folder,p.filename,p.captured,p.rating,p.flag,p.label,p.format,p.copy_name,p.master_id,CASE WHEN p.recipe IS NULL THEN p.orientation END,length(COALESCE(p.lightroom_develop,''))>0,
                            p.recipe IS NOT NULL OR length(COALESCE(p.lightroom_develop,''))>0
                     FROM photos p
                     ORDER BY p.captured,p.filename,p.id"
                ),
                &[],
            )?,
            Some(ids) => {
                let mut rows = Vec::with_capacity(ids.len());
                for id in ids {
                    rows.extend(self.db.read_optional::<PhotoRow>(
                        sql!(
                            "SELECT p.id,p.folder,p.filename,p.captured,p.rating,p.flag,p.label,p.format,p.copy_name,p.master_id,CASE WHEN p.recipe IS NULL THEN p.orientation END,length(COALESCE(p.lightroom_develop,''))>0,
                                    p.recipe IS NOT NULL OR length(COALESCE(p.lightroom_develop,''))>0
                             FROM photos p WHERE p.id=?"
                        ),
                        &[id],
                    )?);
                }
                rows
            }
        };
        // Read after the photos: an import adds photos, with their folders, on
        // its own connection meanwhile, and one listed here has its folder
        // there by now.
        let mappings = self.folders()?;
        let stacks = self.stack_places()?;
        let paths: std::collections::HashMap<_, _> =
            mappings.into_iter().map(|f| (f.id, f.path)).collect();
        let mut keywords: std::collections::HashMap<PhotoId, Vec<i64>> =
            std::collections::HashMap::new();
        let tags: Vec<KeywordRow> = match ids {
            None => self.db.read(
                sql!(
                    "SELECT pk.photo, pk.keyword FROM photo_keywords pk JOIN keywords k ON k.id=pk.keyword
                     WHERE k.name<>'' ORDER BY pk.photo, k.id"
                ),
                &[],
            )?,
            Some(ids) => {
                let mut tags = Vec::new();
                for id in ids {
                    tags.extend(self.db.read::<KeywordRow>(
                        sql!(
                            "SELECT pk.photo, pk.keyword FROM photo_keywords pk JOIN keywords k ON k.id=pk.keyword
                             WHERE k.name<>'' AND pk.photo=? ORDER BY k.id"
                        ),
                        &[id],
                    )?);
                }
                tags
            }
        };
        for k in tags {
            keywords.entry(k.photo).or_default().push(k.keyword);
        }
        let mut sidecars_by_photo: std::collections::HashMap<PhotoId, Vec<String>> =
            std::collections::HashMap::new();
        let sidecar_rows: Vec<SidecarRow> = match ids {
            None => self.db.read(
                sql!(
                    "SELECT p.id, s.extension
                     FROM photos p
                     JOIN photo_sidecars s ON s.photo = COALESCE(p.master_id, p.id)
                     ORDER BY p.id, LOWER(s.extension), s.extension"
                ),
                &[],
            )?,
            Some(ids) => {
                let mut out = Vec::new();
                for id in ids {
                    out.extend(self.db.read::<SidecarRow>(
                        sql!(
                            "SELECT p.id, s.extension
                             FROM photos p
                             JOIN photo_sidecars s ON s.photo = COALESCE(p.master_id, p.id)
                             WHERE p.id=?
                             ORDER BY LOWER(s.extension), s.extension"
                        ),
                        &[id],
                    )?);
                }
                out
            }
        };
        for s in sidecar_rows {
            sidecars_by_photo
                .entry(s.photo)
                .or_default()
                .push(s.extension);
        }
        let labels = keywords::keyword_labels(&keywords::keyword_list(&self.db)?);
        Ok(rows
            .into_iter()
            .map(|r| {
                let sidecars = sidecars_by_photo
                    .remove(&r.id)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|ext| paired_sidecars::is_valid_ext(&r.filename, ext))
                    .collect();
                Photo {
                    id: r.id,
                    folder: r.folder,
                    // No path where its folder can't be on this computer.
                    path: paths
                        .get(&r.folder)
                        .filter(|path| !path.as_os_str().is_empty())
                        .map(|path| path.join(&r.filename))
                        .unwrap_or_default(),
                    filename: r.filename,
                    captured: r.captured,
                    rating: r.rating,
                    flag: r.flag,
                    label: r.label,
                    format: r.format,
                    copy_name: r.copy_name,
                    master: r.master,
                    stack: stacks.get(&r.id).copied(),
                    keywords: keywords::labels_of(
                        keywords.get(&r.id).map_or(&[][..], Vec::as_slice),
                        &labels,
                    ),
                    keyword_ids: keywords.remove(&r.id).unwrap_or_default(),
                    orientation: r
                        .orientation
                        .as_deref()
                        .and_then(crate::lr_develop::orientation),
                    has_lightroom_edits: r.has_lightroom_edits,
                    edited: r.edited,
                    sidecars,
                }
            })
            .collect())
    }
    /// Every folder where it is on this computer (see `locations`); an
    /// empty path where it can't be here.
    pub fn folders(&self) -> Result<Vec<Folder>> {
        row! {
            struct FolderRow {
                id: FolderId,
                root: RootId,
                original: String,
                relative: String,
                logical: Option<String>,
                count: i64,
            }
        }
        let rows = self.location_rows()?;
        let folders: Vec<FolderRow> = self.db.read(
            sql!(
                "SELECT f.id,f.root,r.original_path,f.relative_path,p.path,(SELECT count(*)
                 FROM photos p WHERE p.folder=f.id)
                 FROM folders f JOIN roots r ON r.id=f.root LEFT JOIN folder_paths p ON p.folder=f.id
                 ORDER BY r.original_path,COALESCE(p.path,f.relative_path)"
            ),
            &[],
        )?;
        Ok(folders
            .into_iter()
            .map(|f| {
                // An older release may have added it since this catalog opened.
                let relative = f
                    .logical
                    .unwrap_or_else(|| locations::logical_from_legacy(&f.original, &f.relative));
                let own = rows.get(&f.root).map_or(&[][..], |r| &r[..]);
                let path = locations::resolve_in(&f.original, own, &relative, cfg!(windows))
                    .unwrap_or_default();
                Folder {
                    relative,
                    id: f.id,
                    root: f.root,
                    path,
                    count: f.count as usize,
                }
            })
            .collect())
    }
    /// Each folder's resolved path on this computer, without photo counts or
    /// sorting, for smart-collection evaluation.
    pub fn folder_paths(&self) -> Result<std::collections::HashMap<FolderId, std::path::PathBuf>> {
        row! {
            struct FolderPathRow {
                id: FolderId,
                root: RootId,
                original: String,
                relative: String,
                logical: Option<String>,
            }
        }
        let rows = self.location_rows()?;
        let folders: Vec<FolderPathRow> = self.db.read(
            sql!(
                "SELECT f.id, f.root, r.original_path, f.relative_path, p.path
                 FROM folders f JOIN roots r ON r.id = f.root LEFT JOIN folder_paths p ON p.folder = f.id"
            ),
            &[],
        )?;
        Ok(folders
            .into_iter()
            .map(|f| {
                let relative = f
                    .logical
                    .unwrap_or_else(|| locations::logical_from_legacy(&f.original, &f.relative));
                let own = rows.get(&f.root).map_or(&[][..], |r| &r[..]);
                let path = locations::resolve_in(&f.original, own, &relative, cfg!(windows))
                    .unwrap_or_default();
                (f.id, path)
            })
            .collect())
    }
    /// Resolved path of `folder` on this computer, or `None` if unknown or
    /// unavailable here.
    pub fn folder_path(&self, folder: FolderId) -> Result<Option<std::path::PathBuf>> {
        locations::folder_path(&self.db, &self.opener.computer.id, folder)
    }
    /// Every root: where it was added and this computer's location of it.
    pub fn roots(&self) -> Result<Vec<(RootId, String, Option<String>)>> {
        row! {
            struct RootRow {
                id: RootId,
                original: String,
                location: Option<String>,
            }
        }
        let rows: Vec<RootRow> = self.db.read(
            sql!(
                "SELECT r.id,r.original_path,l.path FROM roots r LEFT JOIN folder_locations l
                 ON l.root=r.id AND l.relative_path='' AND l.computer=? ORDER BY r.id"
            ),
            &[&self.opener.computer.id],
        )?;
        Ok(rows
            .into_iter()
            .map(|r| (r.id, r.original, r.location))
            .collect())
    }
    /// A fact about the catalog itself, from the `meta` table.
    fn meta(&self, key: &str) -> Result<Option<String>> {
        self.db
            .read_optional(sql!("SELECT value FROM meta WHERE key=?"), &[&key])
    }
    fn set_meta(&mut self, key: &str, value: &str) -> Result<()> {
        self.db.write(|w| set_meta(w, key, value))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_metadata(&mut self, id: PhotoId, rating: i32, flag: i32, label: &str) -> Result<()> {
        self.set_metadata_of(&[(id, rating, flag, label.into())])
    }
    /// Sets rating, flag and label of several photos in one transaction:
    /// all of them are saved, or none.
    pub fn set_metadata_of(&mut self, changes: &[Ratings]) -> Result<()> {
        self.db.write(|w| set_metadata_in(w, changes))
    }
}

/// A photo's rating, flag and label.
pub type Ratings = (PhotoId, i32, i32, String);

row! {
    struct CurrentRatings {
        rating: i32,
        flag: i32,
        label: String,
    }
}

/// Rating, flag and label of photo `id` as `w` has them.
pub(in crate::catalog) fn ratings_in(w: &Write<'_>, id: PhotoId) -> Result<Ratings> {
    let current: Option<CurrentRatings> = w.read_optional(
        sql!("SELECT rating, flag, label FROM photos WHERE id=?"),
        &[&id],
    )?;
    let c = current.ok_or_else(|| anyhow::anyhow!("Unknown photo"))?;
    Ok((id, c.rating, c.flag, c.label))
}

/// [`Catalog::set_metadata_of`] within `w`.
pub(in crate::catalog) fn set_metadata_in(w: &mut Write<'_>, changes: &[Ratings]) -> Result<()> {
    for (id, rating, flag, label) in changes {
        ensure!((0..=5).contains(rating), "Rating must be between 0 and 5");
        ensure!((-1..=1).contains(flag), "Invalid pick/reject flag");
        let (_, now_rating, now_flag, now_label) = ratings_in(w, *id)?;
        let mut mask = crate::xmp::sidecar::SidecarFields::EMPTY;
        if now_rating != *rating {
            mask |= crate::xmp::sidecar::SidecarFields::RATING;
        }
        if now_flag != *flag {
            mask |= crate::xmp::sidecar::SidecarFields::FLAG;
        }
        if now_label != *label {
            mask |= crate::xmp::sidecar::SidecarFields::LABEL;
        }
        w.execute(
            sql!("UPDATE photos SET rating=?,flag=?,label=? WHERE id=?"),
            &[rating, flag, label, id],
        )?;
        sidecar::enqueue_if_auto(w, &[*id], mask)?;
    }
    Ok(())
}

/// Records a fact about the catalog in its `meta` table.
fn set_meta(w: &mut Write<'_>, key: &str, value: &str) -> Result<()> {
    w.execute(
        sql!(
            "INSERT INTO meta(key, value) VALUES (?, ?)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value"
        ),
        &[&key, &value],
    )?;
    Ok(())
}

pub use sidecar::Merge;
#[cfg(test)]
mod boundary_tests;
#[cfg(test)]
mod checksums_tests;
#[cfg(test)]
mod collections_tests;
#[cfg(test)]
mod descriptive_tests;
#[cfg(test)]
mod edit_rows_tests;
#[cfg(test)]
mod editable_previews_tests;
#[cfg(test)]
mod export_catalog_tests;
#[cfg(test)]
mod fingerprint_tests;
#[cfg(test)]
mod format_upgrade_tests;
#[cfg(test)]
mod import_bursts_tests;
#[cfg(test)]
mod import_catalog_tests;
#[cfg(test)]
mod ingest_tests;
#[cfg(test)]
mod keywords_tests;
#[cfg(test)]
mod lightroom_archive_tests;
#[cfg(test)]
mod locations_tests;
#[cfg(test)]
mod mask_assets_tests;
#[cfg(test)]
mod open_tests;
#[cfg(test)]
mod people_tests;
#[cfg(test)]
mod photo_ids_tests;
#[cfg(test)]
mod photo_uuids_tests;
#[cfg(test)]
mod portability_tests;
#[cfg(test)]
mod portable_sql_tests;
pub mod preview_cache;
#[cfg(test)]
mod private_tests;
#[cfg(test)]
mod sequences_tests;
#[cfg(test)]
mod smart_rules_tests;
#[cfg(test)]
mod sql_scan;
#[cfg(test)]
mod stacks_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transactional_prechecks_tests;
