//! The open catalog and what was read from it, apart from the window that
//! shows it: opening needs no UI, and reading it again keeps the lists in step.
mod backfill;
pub mod background;
mod checksums;
mod collections;
mod descriptive;
mod entries;
mod import_stacks;
mod people;
pub mod smart;
mod stacks;

use crate::catalog::{
    Catalog, CatalogLocation, Collection, CollectionId, Folder, FolderId, Photo, PhotoId, RootId,
};
use anyhow::Result;
/// A file's sequence as the catalog reads it for photos added from folders;
/// export names read a photo's without a catalog the same way.
pub use backfill::read_sequence as file_sequence;
pub use import_stacks::{BurstRead, BurstsRead};

/// What photos added from folders get where their files and their camera
/// have none: the Preferences' Creator and Copyright, with their other
/// choices for photos added (Stack Camera Bursts), read once, when adding
/// starts. The camera's EXIF and a CR3's own XMP are read by the catalog's
/// opener's readers ([`catalog_environment::catalogs`](crate::catalog_environment::catalogs)).
pub fn new_photo_defaults() -> crate::catalog::NewPhotoDefaults {
    let data = crate::environment::data_dir();
    crate::catalog::NewPhotoDefaults::new(crate::catalog::MetadataDefaults::load_in(&data))
        .with_options(crate::catalog::ImportOptions::load_in(&data))
}
/// Read Metadata from Files' read of one photo: its sidecar and its own
/// XMP, a CR3's found by the RAW decoders, as adding it reads them.
pub fn read_file_metadata(
    path: &Path,
) -> (
    Option<crate::catalog::FileMetadata>,
    crate::catalog::SidecarReport,
) {
    crate::catalog::read_file_metadata(path, crate::photo::raw_xmp)
}
/// [`read_file_metadata`] as Read Metadata from Files reads it
/// ([`crate::catalog::reread_file_metadata`]): a file that opens with no XMP at all
/// reads as an empty packet, so the face regions read from it before go.
pub(crate) fn reread_file_metadata(
    path: &Path,
) -> (
    Option<crate::catalog::FileMetadata>,
    crate::catalog::SidecarReport,
) {
    crate::catalog::reread_file_metadata(path, crate::photo::raw_xmp)
}
/// Where the camera's EXIF of the photo at `path` says it was taken
/// ([`crate::exif::CameraExif::location`]), a CR3's, MRW's or X3F's found by
/// the RAW decoders.
pub fn exif_location(path: &Path) -> Option<crate::metadata::Location> {
    crate::photo::camera_exif(path)?.location()
}
/// The location `camera` reads from a photo's EXIF, for a photo whose XMP,
/// as [`read_file_metadata`] read it (`xmp`, with what reading it
/// `found`), gives none: not when its sidecar or own XMP couldn't be read,
/// as it may hold one. The one rule of
/// when a camera's GPS counts, for the background read after adding and for
/// Read Metadata from Files; the catalog then gives it only to a photo it
/// has no location for.
pub fn camera_location(
    xmp: Option<&crate::catalog::FileMetadata>,
    found: &crate::catalog::SidecarReport,
    camera: impl FnOnce() -> Option<crate::metadata::Location>,
) -> Option<crate::metadata::Location> {
    (found.unreadable.is_empty() && xmp.is_none_or(|r| r.descriptive.location.is_none()))
        .then(camera)
        .flatten()
}
pub use background::Wake;
pub use descriptive::{Committed, DescriptiveChange, DescriptiveEdit, KeywordListEdit};
pub use entries::entry;
pub use people::PeopleEdit;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Its lists are read only from outside: they change only as the session reads
/// the catalog again, or through its methods that keep them in step with the
/// catalog and each other (and start a new generation when photos may have
/// changed place, name, master or id). Writes through the session's catalog
/// that leave the lists as they are (edits, History, snapshots, camera
/// sequences, the computer's name) have methods of their own; nothing outside
/// gets the catalog to change. Workflows that change the catalog through a
/// connection of their own (adding folders, relinking, Synchronize, file
/// operations) open it again or read it again after, as before.
pub struct CatalogSession {
    catalog: Catalog,
    /// The catalog's photos, without macOS "._" metadata files.
    photos: Vec<Photo>,
    /// Lazy `PhotoId -> index` lookup into `photos`, cleared whenever `photos`
    /// changes length or order.
    photo_index: std::cell::RefCell<Option<HashMap<PhotoId, usize>>>,
    /// Folders, each counting the photos in `photos` it holds.
    folders: Vec<Folder>,
    collections: Vec<Collection>,
    /// Cached Lightroom target collection (`None` for the Quick Collection),
    /// kept in step with the catalog so UI frames never query SQLite for it.
    target_collection: Option<CollectionId>,
    /// Target collection id last known to be persisted in `meta` before it was
    /// removed, so restoring it recovers the cached target even if a post-commit
    /// read fails.
    deleted_target: Option<CollectionId>,
    /// Each collection's photos, limited to the ones in `photos`.
    collection_photos: HashMap<CollectionId, HashSet<PhotoId>>,
    roots: Vec<(RootId, String, Option<String>)>,
    /// The folders located apart from their roots on this computer, by root.
    overrides: HashMap<RootId, Vec<crate::catalog::Override>>,
    /// Previous Import: the photos the last Add Photo Folder or Synchronize
    /// added.
    previous_import: HashSet<PhotoId>,
    /// Photos whose edits may have changed since `photos` said whether they
    /// are edited, read by [`Self::refresh_edited`].
    edits_unread: HashSet<PhotoId>,
    /// Every keyword of the catalog with its photo count, read again with the
    /// photos' keywords.
    keywords: Vec<crate::catalog::ListedKeyword>,
    /// Recent Keywords, latest first, read with [`Self::keywords`].
    recent_keywords: Vec<i64>,
    /// The name the Library gives each keyword ([`crate::catalog::keyword_labels`]).
    keyword_labels: HashMap<i64, String>,
    /// Each name a keyword had while this catalog is open, to that keyword:
    /// a filter chose keywords by name, and the place Undo returns to keeps
    /// the name it had then.
    relabeled: HashMap<String, i64>,
    backfill: backfill::Backfill,
    /// The imported lens profiles photo info is read with: a lens a photo
    /// names only by its id is named by the profile that fits it. None until
    /// the app gives them ([`Self::set_lens_profiles`]).
    lenses: crate::photo::LensProfiles,
    wake: Wake,
    /// Changes whenever photos may have changed place, name or master (see
    /// [`Self::reload`]), so a background result read before is dropped.
    generation: u64,
    /// See [`Self::query_revision`].
    query_revision: u64,
    /// See [`Self::keywords_revision`].
    keywords_revision: u64,
    /// Smart collections' members and the job working them out.
    smart: smart::Smart,
    /// Each smart collection's rules, by collection.
    smart_rules: HashMap<CollectionId, crate::catalog::SmartRules>,
    /// Per-catalog XMP sidecar writing preferences cached from `meta`.
    sidecar_settings: crate::catalog::SidecarSettings,
    /// Set whenever a metadata mutation ran while automatic XMP sidecar writing
    /// is enabled so [`crate::app::library::core::LibraryCore`] nudges its writer.
    sidecar_dirty: bool,
}

/// The last structural generation given out, by any session: unique across
/// catalogs, and across one catalog opened again.
static GENERATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A catalog just opened, with what opening it could not finish.
pub struct Opened {
    pub session: CatalogSession,
    /// Why the catalog could not be made smaller as it opened (removing its
    /// archived Lightroom catalog or the rasters nothing names, or compacting
    /// it after); tried again on the next open.
    pub not_compacted: Option<String>,
    /// What upgrading the catalog as it opened did, when it was of an earlier format.
    pub upgraded: Option<crate::catalog::Upgraded>,
}

impl CatalogSession {
    /// The catalog, to read. No method of [`Catalog`] that takes `&self` writes
    /// it (`export_catalog` writes another catalog), except the test-support
    /// ones (`db_for_tests`, `fail_metadata_writes`).
    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }
    /// The catalog for a UI-thread write: cancels and interrupts any in-flight
    /// background smart-collection read first so SQLite's write lock does not
    /// wait on its shared read lock.
    pub(super) fn catalog_for_write(&mut self) -> &mut Catalog {
        self.smart.cancel_running();
        &mut self.catalog
    }
    /// The catalog's photos, without macOS "._" metadata files.
    pub fn photos(&self) -> &[Photo] {
        &self.photos
    }
    /// Photo `id`, indexed on first lookup and invalidated whenever [`Self::photos`]
    /// changes length or order.
    pub(crate) fn photo(&self, id: PhotoId) -> Option<&Photo> {
        let mut index = self.photo_index.borrow_mut();
        let map = index.get_or_insert_with(|| {
            self.photos
                .iter()
                .enumerate()
                .map(|(i, p)| (p.id, i))
                .collect()
        });
        let &pos = map.get(&id)?;
        self.photos.get(pos)
    }
    /// Mutable lookup of photo `id` through [`Self::photo_index`], preserving
    /// the index when updating fields in place without changing length or order.
    fn photo_mut(&mut self, id: PhotoId) -> Option<&mut Photo> {
        let index = self.photo_index.get_mut();
        let map = index.get_or_insert_with(|| {
            self.photos
                .iter()
                .enumerate()
                .map(|(i, p)| (p.id, i))
                .collect()
        });
        let &pos = map.get(&id)?;
        self.photos.get_mut(pos)
    }
    /// Clears the cached `PhotoId -> index` table after `self.photos` changes
    /// length or order.
    pub(super) fn invalidate_photo_index(&mut self) {
        *self.photo_index.get_mut() = None;
    }
    /// Every keyword of the catalog, Lightroom's hidden root left out.
    pub fn keywords(&self) -> &[crate::catalog::ListedKeyword] {
        &self.keywords
    }
    /// Lightroom's Recent Keywords: the keywords latest given to a photo.
    pub fn recent_keywords(&self) -> &[i64] {
        &self.recent_keywords
    }
    /// The name the Library gives each keyword, by id.
    pub fn keyword_labels(&self) -> &HashMap<i64, String> {
        &self.keyword_labels
    }
    /// The name the keyword named `name` has now: `name` while a keyword
    /// has it, else the name the keyword that had it was given since; none
    /// when that keyword is gone.
    pub fn current_keyword_label<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        if self.keyword_labels.values().any(|l| l == name) {
            return Some(name);
        }
        let id = self.relabeled.get(name)?;
        self.keyword_labels.get(id).map(String::as_str)
    }
    /// Keeps `keywords` and `recent_keywords` as the catalog's, with their
    /// names, noting the names that changed and advancing [`Self::keywords_revision`].
    fn set_keywords(
        &mut self,
        keywords: Vec<crate::catalog::ListedKeyword>,
        recent_keywords: Vec<i64>,
    ) {
        let labels = crate::catalog::keyword_labels(&keywords);
        for (id, new) in &labels {
            if let Some(old) = self.keyword_labels.get(id)
                && old != new
            {
                self.relabeled.insert(old.clone(), *id);
            }
        }
        self.keywords = keywords;
        self.recent_keywords = recent_keywords;
        self.keyword_labels = labels;
        self.keywords_revision += 1;
    }
    /// Folders, each counting the photos in [`Self::photos`] it holds.
    pub fn folders(&self) -> &[Folder] {
        &self.folders
    }
    pub fn collections(&self) -> &[Collection] {
        &self.collections
    }
    /// The target collection B adds photos to, cached from the catalog
    /// (`None` for the Quick Collection).
    pub(crate) fn target_collection(&self) -> Option<CollectionId> {
        self.target_collection
    }
    /// Each collection's photos, limited to the ones in [`Self::photos`].
    pub fn collection_photos(&self) -> &HashMap<CollectionId, HashSet<PhotoId>> {
        &self.collection_photos
    }
    /// Each root: its id, the path it was added under and where it is found on
    /// this computer, when elsewhere.
    pub fn roots(&self) -> &[(RootId, String, Option<String>)] {
        &self.roots
    }
    /// The folders located apart from their roots on this computer, by root.
    pub fn overrides(&self) -> &HashMap<RootId, Vec<crate::catalog::Override>> {
        &self.overrides
    }
    /// Previous Import: the photos the last Add Photo Folder or Synchronize
    /// added.
    pub fn previous_import(&self) -> &HashSet<PhotoId> {
        &self.previous_import
    }
    /// Saves photo `id`'s edit ([`Catalog::save_edit`]). Changes no list.
    pub fn save_edit<'a>(
        &mut self,
        id: PhotoId,
        original: impl Into<crate::edits::Original<'a>>,
        source: &crate::storage::Identity,
        recipe: &crate::model::recipe::Recipe,
        export: &crate::export_settings::ExportOptions,
        history: crate::catalog::HistoryUpdate<'_>,
    ) -> Result<()> {
        self.changed();
        self.catalog
            .save_edit(id, original, source, recipe, export, history)?;
        self.note_develop_sidecar_dirty();
        Ok(())
    }
    /// Saves and clears edits in one transaction ([`Catalog::change_edits`]).
    /// Changes no list.
    pub fn change_edits(&mut self, changes: &[crate::catalog::EditChange<'_, '_>]) -> Result<()> {
        self.changed();
        self.catalog.change_edits(changes)?;
        self.note_develop_sidecar_dirty();
        Ok(())
    }
    /// Binds every photo in `ids` sharing a file rewritten by another program
    /// from the version `was` names to `now` in a single write transaction
    /// ([`Catalog::follow_rewritten_files`]). Changes no list.
    pub fn follow_rewritten_files(
        &mut self,
        ids: &[PhotoId],
        was: &crate::storage::Identity,
        now: &crate::storage::Identity,
    ) -> Result<bool> {
        self.changed();
        self.catalog.follow_rewritten_files(ids, was, now)
    }
    /// Notes photo `id`'s original as the file `now` names, marking its
    /// editable preview out of date when that is another photo
    /// ([`Catalog::note_original`]). Changes no list.
    pub fn note_original(
        &mut self,
        id: PhotoId,
        now: &crate::storage::Identity,
    ) -> Result<Option<crate::catalog::EditablePreview>> {
        self.catalog_for_write().note_original(id, now)
    }
    /// Records master photo `id`'s editable preview of the file `original`
    /// names ([`Catalog::record_editable_preview`]), returning the file it
    /// replaced. Changes no list.
    pub fn record_editable_preview(
        &mut self,
        id: PhotoId,
        original: &crate::storage::Identity,
    ) -> Result<Option<String>> {
        self.catalog_for_write()
            .record_editable_preview(id, original)
    }
    /// Forgets the editable previews of `ids` ([`Catalog::discard_editable_previews`]),
    /// returning their files. Changes no list.
    pub fn discard_editable_previews(&mut self, ids: &[PhotoId]) -> Result<Vec<String>> {
        self.catalog_for_write().discard_editable_previews(ids)
    }
    /// Adds a snapshot of `photo` ([`Catalog::add_snapshot`]). Changes no list.
    pub fn add_snapshot(
        &mut self,
        photo: PhotoId,
        name: &str,
        recipe: &crate::model::recipe::Recipe,
    ) -> Result<i64> {
        self.catalog_for_write().add_snapshot(photo, name, recipe)
    }
    /// Changes no list.
    pub fn update_snapshot(
        &mut self,
        id: i64,
        recipe: &crate::model::recipe::Recipe,
    ) -> Result<()> {
        self.catalog_for_write().update_snapshot(id, recipe)
    }
    /// Changes no list.
    pub fn rename_snapshot(&mut self, id: i64, name: &str) -> Result<()> {
        self.catalog_for_write().rename_snapshot(id, name)
    }
    /// Changes no list.
    pub fn delete_snapshot(&mut self, id: i64) -> Result<()> {
        self.catalog_for_write().delete_snapshot(id)
    }
    /// Saves camera sequences read from the files ([`Catalog::save_sequences`]).
    /// Changes no list.
    pub fn save_sequences(
        &mut self,
        read: &[(PhotoId, crate::catalog::SavedSequence)],
    ) -> Result<()> {
        self.catalog_for_write().save_sequences(read)
    }
    /// Renames this computer for the folder locations
    /// ([`Catalog::rename_computer`]). Changes no list.
    pub fn rename_computer(&mut self, name: &str) -> Result<()> {
        self.catalog_for_write().rename_computer(name)
    }
    /// Orders the photos by capture time, then file name and id, as the
    /// catalog lists them, after capture times were filled in or read again.
    pub fn sort_photos_by_capture_time(&mut self) {
        self.photos.sort_by(crate::catalog::sort::capture_order);
        self.invalidate_photo_index();
    }
    /// Forgets the photos, folders, roots, collection members and Previous
    /// Import when the catalog could not be read again after a change made
    /// through another connection: a folder removed may have given its id to a
    /// new one, so none is offered to be changed. The collections and overrides
    /// stay as listed; the failed read started a new generation already.
    pub fn forget_lists(&mut self) {
        self.changed();
        self.photos.clear();
        self.invalidate_photo_index();
        self.folders.clear();
        self.roots.clear();
        self.collection_photos.clear();
        self.previous_import.clear();
    }
    /// The catalog, for a test to change before reading it again.
    #[cfg(any(test, feature = "test-support"))]
    pub fn catalog_mut_for_tests(&mut self) -> &mut Catalog {
        &mut self.catalog
    }
    /// The photos as listed, for a test to set up flags or capture times.
    #[cfg(any(test, feature = "test-support"))]
    pub fn photos_mut_for_tests(&mut self) -> &mut Vec<Photo> {
        self.changed();
        self.invalidate_photo_index();
        &mut self.photos
    }
    pub fn open(location: &CatalogLocation) -> Result<Opened> {
        Self::open_reporting(location, &mut |_| {})
    }
    /// [`Self::open`], telling `progress` how far upgrading a catalog of an earlier
    /// format has got.
    pub fn open_reporting(
        location: &CatalogLocation,
        progress: &mut dyn FnMut(crate::catalog::OpeningProgress),
    ) -> Result<Opened> {
        crate::platform::network::prepare_filesystem_bridge();
        let mut catalog =
            crate::catalog_environment::catalogs().open_reporting(location.clone(), progress)?;
        let upgraded = catalog.upgraded().cloned();
        // Masks made from a selection are read back from this catalog wherever they
        // are rendered: Develop, the Library's thumbnails, previews and exports.
        crate::storage::mask_assets::add_loader(catalog.mask_asset_loader());
        let not_compacted = catalog.remove_unused_data(progress);
        // PNGs whose info earlier releases stored without their EXIF; read by
        // the photo info backfill.
        let _ = catalog.reread_png_info_once();
        let mut session = Self {
            catalog,
            photos: Vec::new(),
            photo_index: std::cell::RefCell::new(None),
            folders: Vec::new(),
            collections: Vec::new(),
            target_collection: None,
            deleted_target: None,
            collection_photos: HashMap::new(),
            roots: Vec::new(),
            overrides: HashMap::new(),
            previous_import: HashSet::new(),
            edits_unread: HashSet::new(),
            keywords: Vec::new(),
            recent_keywords: Vec::new(),
            keyword_labels: HashMap::new(),
            relabeled: HashMap::new(),
            backfill: Default::default(),
            lenses: Default::default(),
            wake: std::sync::Arc::new(|| {}),
            generation: 0,
            query_revision: 0,
            keywords_revision: 0,
            smart: Default::default(),
            smart_rules: HashMap::new(),
            sidecar_settings: Default::default(),
            sidecar_dirty: false,
        };
        session.reload()?;
        Ok(Opened {
            session,
            not_compacted,
            upgraded,
        })
    }
    /// The structural generation (see [`Self::reload`]): a plan scanned
    /// under another applies to nothing.
    pub fn generation(&self) -> u64 {
        self.generation
    }
    /// Starts a new structural generation without reading the catalog
    /// again: what background readers read before is dropped when it comes
    /// back, as before a change that may free photos' ids.
    /// Nothing changed yet: smart collections' members stay, and are checked
    /// again by photo as photos change.
    pub fn bump_generation(&mut self) {
        self.smart.cancel_running();
        self.generation = GENERATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    }
    /// Changes whenever what a smart collection's rules see may have changed:
    /// every write through the session (metadata, keywords, collections,
    /// edits, copies, stacks, photo info and capture times read in the
    /// background, reading the catalog again) and every edit written on
    /// another connection that [`Self::note_external_change`] is told of.
    /// Membership worked out for an older revision is stale. Writes by other
    /// processes are seen only once the catalog is read again.
    pub fn query_revision(&self) -> u64 {
        self.query_revision
    }
    /// Changes whenever [`Self::keywords`] or [`Self::recent_keywords`] is
    /// read again from the catalog (keyword edits, metadata reads, reloads).
    pub fn keywords_revision(&self) -> u64 {
        self.keywords_revision
    }
    /// Edits of `ids` were written on another connection (autosave, Sync and
    /// its Undo, batch presets and Auto, extension proposals), whether or not
    /// they all were: what rules see may have changed.
    pub fn note_external_change(&mut self, ids: impl IntoIterator<Item = PhotoId>) {
        if ids.into_iter().next().is_some() {
            self.changed();
        }
    }
    fn changed(&mut self) {
        self.query_revision += 1;
        self.smart.invalidate_full();
    }
    fn ratings_changed(&mut self, values: &[(PhotoId, i32, i32, String)]) {
        self.query_revision += 1;
        self.smart
            .note_ratings_changed(values.iter().map(|(id, ..)| *id));
    }
    /// Calls `wake` whenever a background read has something to save, for
    /// whoever shows the catalog to poll it.
    pub fn wake_with(&mut self, wake: Wake) {
        self.wake = wake;
    }
    /// Per-catalog XMP sidecar writing settings.
    pub fn sidecar_settings(&self) -> crate::catalog::SidecarSettings {
        self.sidecar_settings
    }
    /// Updates per-catalog XMP sidecar writing settings in the catalog and cache.
    pub fn set_sidecar_settings(
        &mut self,
        settings: crate::catalog::SidecarSettings,
    ) -> Result<()> {
        self.catalog_for_write().set_sidecar_settings(settings)?;
        self.sidecar_settings = settings;
        if !settings.auto_write {
            self.sidecar_dirty = false;
        }
        Ok(())
    }
    /// Number of master photos queued in `sidecar_pending`.
    pub fn pending_sidecar_count(&self) -> Result<usize> {
        self.catalog.pending_sidecar_count()
    }
    /// Returns and clears whether a metadata mutation ran while automatic
    /// sidecar writing is enabled.
    pub fn take_sidecar_dirty(&mut self) -> bool {
        std::mem::take(&mut self.sidecar_dirty)
    }
    pub(super) fn note_sidecar_dirty(&mut self) {
        if self.sidecar_settings.auto_write {
            self.sidecar_dirty = true;
        }
    }
    pub(crate) fn note_develop_sidecar_dirty(&mut self) {
        if self.sidecar_settings.auto_write && self.sidecar_settings.write_develop {
            self.sidecar_dirty = true;
        }
    }
    /// Sets rating, flag and label in the catalog, in one transaction, then
    /// in `photos`.
    pub fn set_ratings(&mut self, values: &[(PhotoId, i32, i32, String)]) -> Result<()> {
        self.ratings_changed(values);
        self.catalog.set_metadata_of(values)?;
        self.note_sidecar_dirty();
        for (id, rating, flag, label) in values {
            if let Some(p) = self.photo_mut(*id) {
                p.rating = *rating;
                p.flag = *flag;
                p.label = label.clone();
            }
        }
        Ok(())
    }
    /// Reads rating, flag, label, capture time and keywords of `ids` again
    /// from the catalog into `photos`, after the catalog changed them. The
    /// photos keep their order; whether each is edited is read later, by
    /// [`Self::refresh_edited`].
    pub fn refresh_photos(&mut self, ids: &[PhotoId]) -> Result<()> {
        self.changed();
        let wanted: HashSet<PhotoId> = ids.iter().copied().collect();
        self.edits_unread.extend(ids);
        let fresh: HashMap<PhotoId, Photo> = self
            .catalog
            .photos()?
            .into_iter()
            .filter(|p| wanted.contains(&p.id))
            .map(|p| (p.id, p))
            .collect();
        for p in &mut self.photos {
            if let Some(f) = fresh.get(&p.id) {
                p.rating = f.rating;
                p.flag = f.flag;
                p.label = f.label.clone();
                p.captured = f.captured.clone();
                p.has_lightroom_edits = f.has_lightroom_edits;
                p.orientation = f.orientation;
            }
        }
        self.refresh_keywords(ids)
    }
    /// Edits of `ids` were saved: [`Self::refresh_edited`] reads whether
    /// each is edited.
    pub(crate) fn note_edited(&mut self, ids: &[PhotoId]) {
        self.edits_unread.extend(ids);
    }
    /// Reads whether the photos noted since are edited; whether any changed.
    /// The photos stay noted when the read fails.
    pub(crate) fn refresh_edited(&mut self) -> Result<bool> {
        if self.edits_unread.is_empty() {
            return Ok(false);
        }
        let ids: Vec<PhotoId> = self.edits_unread.iter().copied().collect();
        let now: HashMap<_, _> = ids
            .iter()
            .copied()
            .zip(self.catalog.preview_states(&ids)?)
            .collect();
        self.edits_unread.clear();
        let mut changed = false;
        for p in &mut self.photos {
            if let Some(&(edited, orientation)) = now.get(&p.id) {
                changed |= p.edited != edited || p.orientation != orientation;
                p.edited = edited;
                p.orientation = orientation;
            }
        }
        Ok(changed)
    }
    /// Reads the keywords of `ids` again from the catalog into `photos`.
    pub fn refresh_keywords(&mut self, ids: &[PhotoId]) -> Result<()> {
        self.changed();
        let mut tagged = HashMap::new();
        for id in ids {
            let keywords: Vec<i64> = self
                .catalog
                .keywords(*id)?
                .into_iter()
                .filter(|k| !k.name.is_empty())
                .map(|k| k.id)
                .collect();
            tagged.insert(*id, keywords);
        }
        let keywords = self.catalog.keyword_list()?;
        let recent_keywords = self.catalog.recent_keywords()?;
        self.set_keywords(keywords, recent_keywords);
        // Every photo's names, not only these photos': a keyword made,
        // renamed or deleted can change how another of its name is named.
        for p in &mut self.photos {
            if let Some(ids) = tagged.remove(&p.id) {
                p.keyword_ids = ids;
            }
            p.keywords = crate::catalog::labels_of(&p.keyword_ids, &self.keyword_labels);
        }
        Ok(())
    }
    /// Lightroom's Quick Collection, once there is one.
    pub fn quick_collection(&self) -> Option<CollectionId> {
        use crate::catalog::{CollectionKind, QUICK_COLLECTION};
        self.collections
            .iter()
            .find(|c| {
                c.kind == CollectionKind::System && c.name == QUICK_COLLECTION && c.parent.is_none()
            })
            .map(|c| c.id)
    }
    /// The Quick Collection, made if there is none yet.
    pub fn ensure_quick_collection(&mut self) -> Result<CollectionId> {
        self.changed();
        if let Some(id) = self.quick_collection() {
            return Ok(id);
        }
        let id = self.catalog.quick_collection()?;
        self.collections = self.catalog.collections()?;
        self.collection_photos.entry(id).or_default();
        Ok(id)
    }
    /// Lists `added`, photos another connection just added, with the folders,
    /// roots and keywords that came with them; those listed already stay as
    /// they are. Nothing listed before is moved, renamed or removed, so the
    /// structural generation stays, and reading every photo again, as
    /// [`Self::reload`] does, isn't needed.
    pub(crate) fn add_photos(&mut self, added: &[PhotoId]) -> Result<()> {
        // Before the reads below, which a smart collections' read would hold up.
        self.smart.cancel_running();
        let listed: HashSet<PhotoId> = self.photos.iter().map(|p| p.id).collect();
        let new: Vec<PhotoId> = (added.iter().copied())
            .filter(|id| !listed.contains(id))
            .collect();
        let mut new = self.catalog.photos_of(&new)?;
        new.retain(|p| !crate::storage::is_hidden(Path::new(&p.filename)));
        let mut folders = self.catalog.folders()?;
        let roots = self.catalog.roots()?;
        let overrides = self.catalog.overrides()?;
        let mut previous_import: HashSet<PhotoId> =
            self.catalog.previous_import()?.into_iter().collect();
        let keywords = match new.iter().all(|p| p.keyword_ids.is_empty()) {
            true => None,
            false => Some((
                self.catalog.keyword_list()?,
                self.catalog.recent_keywords()?,
            )),
        };
        // Nothing listed changes: the new photos alone are matched against the
        // smart collections.
        self.query_revision += 1;
        (self.smart).note_ratings_changed(new.iter().map(|p| p.id));
        if let Some((keywords, recent)) = keywords {
            self.set_keywords(keywords, recent);
            // A keyword made for a new photo can change how one of the same
            // name is told apart on the others.
            for p in self.photos.iter_mut().chain(&mut new) {
                p.keywords = crate::catalog::labels_of(&p.keyword_ids, &self.keyword_labels);
            }
        }
        self.photos.extend(new);
        self.sort_photos_by_capture_time();
        let mut counts: HashMap<FolderId, usize> = HashMap::new();
        for photo in &self.photos {
            *counts.entry(photo.folder).or_default() += 1;
        }
        for folder in &mut folders {
            folder.count = counts.get(&folder.id).copied().unwrap_or(0);
        }
        self.folders = folders;
        self.roots = roots;
        self.overrides = overrides;
        // Those added since `added` was told of are listed with the next.
        let listed: HashSet<PhotoId> = self.photos.iter().map(|p| p.id).collect();
        previous_import.retain(|id| listed.contains(id));
        self.previous_import = previous_import;
        self.count_checksums();
        Ok(())
    }
    /// Reads the photos, folders, collections and roots again. All or nothing:
    /// when a read fails, the lists stay as they were, still matching each other.
    pub fn reload(&mut self) -> Result<()> {
        self.changed();
        // Read again after a change that may move, rename, promote or remove
        // photos: what was read before no longer applies, even if this read fails.
        self.generation = GENERATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        // Earlier imports could pick up macOS "._" metadata files; never show them.
        let mut photos = self.catalog.photos()?;
        photos.retain(|p| !crate::storage::is_hidden(Path::new(&p.filename)));
        let mut folders = self.catalog.folders()?;
        // One pass over the photos: a large catalog has thousands of folders.
        let mut counts: HashMap<FolderId, usize> = HashMap::new();
        for photo in &photos {
            *counts.entry(photo.folder).or_default() += 1;
        }
        for folder in &mut folders {
            folder.count = counts.get(&folder.id).copied().unwrap_or(0);
        }
        let collections = self.catalog.collections()?;
        let target_collection = self.catalog.target_collection()?;
        let ids: HashSet<PhotoId> = photos.iter().map(|p| p.id).collect();
        let mut collection_photos = self.catalog.collection_photos()?;
        for members in collection_photos.values_mut() {
            members.retain(|id| ids.contains(id));
        }
        let roots = self.catalog.roots()?;
        let overrides = self.catalog.overrides()?;
        let previous_import = (self.catalog.previous_import()?.into_iter())
            .filter(|id| ids.contains(id))
            .collect();
        let keywords = self.catalog.keyword_list()?;
        let recent_keywords = self.catalog.recent_keywords()?;
        let smart_rules = self.catalog.smart_rules()?;
        let sidecar_settings = self.catalog.sidecar_settings()?;
        self.photos = photos;
        self.invalidate_photo_index();
        self.set_keywords(keywords, recent_keywords);
        self.previous_import = previous_import;
        self.folders = folders;
        self.collections = collections;
        self.target_collection = target_collection;
        if target_collection.is_some() {
            self.deleted_target = None;
        }
        self.collection_photos = collection_photos;
        self.roots = roots;
        self.overrides = overrides;
        self.smart_rules = smart_rules;
        if !self
            .collections
            .iter()
            .any(|c| c.kind == crate::catalog::CollectionKind::Smart)
        {
            self.smart.clear();
        }
        self.sidecar_settings = sidecar_settings;
        self.count_checksums();
        Ok(())
    }
}

#[cfg(test)]
mod revision_tests;
#[cfg(any(test, feature = "test-support"))]
pub mod upgrade_tests;
#[cfg(test)]
mod tests {
    use super::*;

    /// A catalog of two JPEGs, `a` with a virtual copy in a collection, and a session
    /// whose next read of the catalog fails (its collections are gone).
    fn session_that_cannot_read_again() -> Result<(tempfile::TempDir, CatalogSession, PhotoId)> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        image::RgbImage::new(8, 8).save(folder.join("a.jpg"))?;
        image::RgbImage::new(8, 8).save(folder.join("b.jpg"))?;
        let path = directory.path().join("library.rawmakase");
        let mut catalog = Catalog::create(&path)?;
        catalog.add_folder(&folder)?;
        let a = catalog.photos()?[0].id;
        let copy = catalog.create_virtual_copy(a)?;
        let collection = catalog.quick_collection()?;
        catalog.change_collection(collection, &[copy], &[])?;
        drop(catalog);
        let Opened { session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        session
            .catalog
            .db_for_tests()
            .execute_batch("ALTER TABLE collections RENAME TO collections_gone")?;
        Ok((directory, session, copy))
    }

    /// A catalog an earlier release imported from Lightroom, with its `.lrcat`
    /// archived inside, opens without the archive and reports nothing failed.
    #[test]
    fn opening_removes_an_archived_lightroom_catalog() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("library.rawmakase");
        Catalog::create(&path)?.db_for_tests().execute(
            "INSERT INTO sources(path, original_size, original_catalog)
             VALUES ('Lightroom.lrcat', 1000000, randomblob(1000000))",
            [],
        )?;
        let mut steps = Vec::new();
        let Opened {
            session,
            not_compacted,
            ..
        } = CatalogSession::open_reporting(&CatalogLocation::from(&path), &mut |p| {
            steps.push(p.to_string())
        })?;
        assert_eq!(not_compacted, None);
        assert_eq!(steps, ["Making the catalog smaller…"]);
        let archive: i64 = session.catalog.db_for_tests().query_row(
            "SELECT length(original_catalog) FROM sources",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(archive, 0);
        drop(session);
        assert!(std::fs::metadata(&path)?.len() < 500_000);
        Ok(())
    }

    /// Issue 808 (M3, A2): a removed copy's id may be given to the next new photo, so
    /// once it is removed the lists drop it and what background readers read before
    /// is dropped, even when the catalog cannot be read again.
    #[test]
    fn a_removed_copy_leaves_the_lists_and_the_generation_when_reading_again_fails() -> Result<()> {
        let (_directory, mut session, copy) = session_that_cannot_read_again()?;
        let generation = session.generation();
        let removed = session.remove_virtual_copy(copy)?;
        assert!(removed.listed.is_err());
        assert!(session.photos.iter().all(|p| p.id != copy));
        assert!(
            session
                .collection_photos
                .values()
                .all(|m| !m.contains(&copy))
        );
        assert_eq!(session.folders[0].count, 2);
        assert_ne!(session.generation(), generation);
        Ok(())
    }

    /// Issue 808 (M3, review): a read of photo info or capture times under way when a
    /// copy is removed, or a copy made the master, may hold an id given to another
    /// photo next (or a master's file a copy now names): it stops, and is started
    /// again by whoever shows the catalog, as when folders are removed.
    #[test]
    fn background_reads_stop_when_a_copy_is_removed_or_made_the_master() -> Result<()> {
        for change in ["remove", "promote"] {
            let directory = tempfile::tempdir()?;
            let folder = directory.path().join("photos");
            std::fs::create_dir(&folder)?;
            image::RgbImage::new(8, 8).save(folder.join("a.jpg"))?;
            let path = directory.path().join("library.rawmakase");
            let mut catalog = Catalog::create(&path)?;
            catalog.add_folder(&folder)?;
            let a = catalog.photos()?[0].id;
            let copy = catalog.create_virtual_copy(a)?;
            drop(catalog);
            let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
            session.start_photo_info(|_| true);
            session.start_capture_times(|_| true);
            assert!(session.reading_photo_info(), "{change}");
            match change {
                "remove" => session.remove_virtual_copy(copy)?.listed?,
                _ => session.set_copy_as_master(copy)?.listed?,
            }
            assert!(!session.reading_photo_info(), "{change}");
            assert!(!session.reading_capture_times(), "{change}");
        }
        Ok(())
    }

    /// Removing folders, whose photos' ids may be reused, starts a new generation
    /// even when the catalog cannot be read again.
    #[test]
    fn removed_folders_start_a_new_generation_when_reading_again_fails() -> Result<()> {
        let (_directory, mut session, _) = session_that_cannot_read_again()?;
        let generation = session.generation();
        let folder = session.folders[0].id;
        let removed = session.remove_folders(&[folder], None)?;
        assert!(removed.listed.is_err());
        assert!(session.photos.is_empty());
        assert_ne!(session.generation(), generation);
        Ok(())
    }

    #[test]
    fn opening_reads_the_catalog_with_no_window() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        image::RgbImage::new(8, 8).save(folder.join("a.jpg"))?;
        image::RgbImage::new(8, 8).save(folder.join("b.jpg"))?;
        let path = directory.path().join("library.rawmakase");
        let mut catalog = Catalog::create(&path)?;
        catalog.add_folder(&folder)?;
        let collection = catalog.quick_collection()?;
        let a = catalog.photos()?[0].id;
        catalog.change_collection(collection, &[a], &[])?;
        drop(catalog);

        let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        assert_eq!(session.photos.len(), 2);
        assert_eq!(session.folders.len(), 1);
        assert_eq!(session.folders[0].count, 2);
        assert_eq!(session.collections.len(), 1);
        assert_eq!(session.collection_photos[&collection], HashSet::from([a]));

        // Changes made through the catalog show once it is read again.
        // The copy joins the Quick Collection its photo is in, as Lightroom's does.
        let copy = session.catalog.create_virtual_copy(a)?;
        session.catalog.change_collection(collection, &[], &[a])?;
        session.reload()?;
        assert_eq!(session.photos.len(), 3);
        assert_eq!(session.folders[0].count, 3);
        assert_eq!(
            session.collection_photos[&collection],
            HashSet::from([copy])
        );
        Ok(())
    }

    /// A photo added from a folder gets the location its camera's EXIF GPS
    /// gives once its file is read in the background with its capture time,
    /// not while it is added; its XMP's location, one removed meanwhile, or
    /// an unreadable sidecar (which may hold one) keep it from it.
    #[test]
    fn the_cameras_gps_is_read_in_the_background_with_the_capture_time() -> Result<()> {
        use crate::metadata::Location;
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        let tiff = crate::exif::gps_fixture::tiff(&crate::exif::gps_fixture::coordinates(
            "N",
            [(40, 1), (42, 1), (5363, 100)],
            "W",
            [(73, 1), (59, 1), (5480, 100)],
        ));
        for name in ["a.tif", "xmp.tif", "removed.tif", "unread.tif"] {
            std::fs::write(folder.join(name), &tiff)?;
        }
        std::fs::write(
            folder.join("xmp.tif.xmp"),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description rdf:about="" xmlns:exif="http://ns.adobe.com/exif/1.0/"
              exif:GPSLatitude="50,3.7302N" exif:GPSLongitude="19,56.2140E"/></rdf:RDF></x:xmpmeta>"#,
        )?;
        std::fs::write(folder.join("unread.tif.xmp"), b"<x:xmpmeta><rdf:RDF>")?;
        let path = directory.path().join("library.rawmakase");
        crate::catalog_environment::catalogs()
            .create(&path)?
            .add_folder_with(&folder, &Default::default())?;
        let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        let id = |session: &CatalogSession, name: &str| {
            session
                .photos
                .iter()
                .find(|p| p.filename == name)
                .unwrap()
                .id
        };
        let location = |session: &CatalogSession, name: &str| {
            session
                .catalog
                .descriptive(id(session, name))
                .unwrap()
                .location
        };
        // Adding read no camera's GPS.
        assert_eq!(location(&session, "a.tif"), None);
        let removed = id(&session, "removed.tif");
        session.catalog.clear_location(&[removed])?;
        session.start_capture_times(|_| true);
        let mut located = Vec::new();
        let started = std::time::Instant::now();
        while session.reading_capture_times() {
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
            let capture = session.poll_capture_times();
            assert!(capture.error.is_none());
            located.extend(capture.saved.located);
            std::thread::yield_now();
        }
        located.extend(session.poll_capture_times().saved.located);
        assert!(
            matches!(location(&session, "a.tif"), Some(Location::At { lat, lon, .. })
                if (lat - 40.7148972).abs() < 1e-6 && (lon + 73.9985556).abs() < 1e-6)
        );
        assert_eq!(located, [id(&session, "a.tif")]);
        assert!(
            matches!(location(&session, "xmp.tif"), Some(Location::At { lat, .. }) if lat > 50.)
        );
        assert_eq!(location(&session, "removed.tif"), Some(Location::Cleared));
        assert_eq!(location(&session, "unread.tif"), None);
        Ok(())
    }

    /// A DNG whose own XMP ends with a NUL (a Leica's, an iPhone's) beside
    /// a sidecar of exported Lightroom edits, as photos added from such a
    /// folder are: its camera's GPS is read in the background and by Read
    /// Metadata from Files.
    #[test]
    fn a_dng_with_its_own_xmp_and_an_exported_sidecar_gets_its_cameras_gps() -> Result<()> {
        use crate::metadata::Location;
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        let dng = crate::exif::gps_fixture::tiff_with_xmp(
            &crate::exif::gps_fixture::coordinates(
                "N",
                [(40, 1), (42, 1), (873, 100)],
                "W",
                [(73, 1), (59, 1), (3525, 100)],
            ),
            Some(b"<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"Leica Camera AG\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"><xmp:Rating>0</xmp:Rating></rdf:Description></rdf:RDF></x:xmpmeta>\0"),
        );
        let sidecar = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
          <rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
            crs:Version="18.5" crs:ProcessVersion="15.4" crs:Exposure2012="+0.35" crs:HasSettings="True"/>
          <rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/"
            xmlns:digiKam="http://www.digikam.org/ns/1.0/" xmp:Rating="3" digiKam:PickLabel="1"/>
          </rdf:RDF></x:xmpmeta>"#;
        for name in ["a", "b"] {
            std::fs::write(folder.join(format!("{name}.DNG")), &dng)?;
            std::fs::write(folder.join(format!("{name}.xmp")), sidecar)?;
        }
        let path = directory.path().join("library.rawmakase");
        Catalog::create(&path)?.add_folder(&folder)?;
        let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        let id = |session: &CatalogSession, name: &str| {
            session
                .photos
                .iter()
                .find(|p| p.filename == name)
                .unwrap()
                .id
        };
        let (a, b) = (id(&session, "a.DNG"), id(&session, "b.DNG"));
        // b's file was read before: as photos added by an earlier release.
        session
            .catalog
            .record_capture_reads(&[(b, Some("2026-03-24T04:03:02.000".into()))], &[])?;
        session.reload()?;
        session.start_capture_times(|_| true);
        let started = std::time::Instant::now();
        while session.reading_capture_times() {
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
            assert!(session.poll_capture_times().error.is_none());
            std::thread::yield_now();
        }
        let near = |l: Option<Location>| {
            matches!(l, Some(Location::At { lat, lon, .. })
                if (lat - 40.702425).abs() < 1e-6 && (lon + 73.993125).abs() < 1e-6)
        };
        assert!(near(session.catalog.descriptive(a)?.location));
        assert_eq!(session.catalog.descriptive(b)?.location, None);
        // Read Metadata from Files' read of b gives the camera's.
        let file = folder.canonicalize()?.join("b.DNG");
        let (xmp, found) = read_file_metadata(&file);
        assert_eq!(found, Default::default());
        assert!(near(camera_location(xmp.as_ref(), &found, || {
            exif_location(&file)
        })));
        Ok(())
    }

    #[test]
    fn capture_times_and_photo_info_are_read_saved_and_listed_with_no_window() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        std::fs::write(
            folder.join("a.jpg"),
            crate::export::exif::dated_file(true, "2024:03:02 10:00:01", ""),
        )?;
        // A file with a size to read, and no date.
        image::RgbImage::new(6, 4).save(folder.join("b.png"))?;
        let path = directory.path().join("library.rawmakase");
        Catalog::create(&path)?.add_folder(&folder)?;
        let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        let id = |session: &CatalogSession, name: &str| {
            session
                .photos
                .iter()
                .find(|p| p.filename == name)
                .unwrap()
                .id
        };
        let (a, b) = (id(&session, "a.jpg"), id(&session, "b.png"));
        let copy = session.catalog.create_virtual_copy(a)?;
        session.reload()?;
        let woken = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = woken.clone();
        session.wake_with(std::sync::Arc::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }));

        session.start_capture_times(|_| true);
        session.start_photo_info(|_| true);
        let (mut dated, mut infos) = (Vec::new(), 0);
        let started = std::time::Instant::now();
        while session.reading_capture_times() || session.reading_photo_info() {
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
            let capture = session.poll_capture_times();
            assert!(capture.error.is_none());
            dated.extend(capture.saved.times);
            let info = session.poll_photo_info();
            assert!(info.error.is_none());
            infos += info.saved;
            std::thread::yield_now();
        }
        assert_eq!(dated, [(a, "2024-03-02T10:00:01.000".to_string())]);
        assert!(infos > 0);
        assert!(woken.load(std::sync::atomic::Ordering::Relaxed) > 0);
        // The copy shows its master's time, as the catalog reads it again.
        for id in [a, copy] {
            let photo = session.photos.iter().find(|p| p.id == id).unwrap();
            assert_eq!(photo.captured, "2024-03-02T10:00:01.000");
        }
        let info = session.catalog.photo_info(b)?.expect("read from the file");
        assert_eq!(info.dimensions, Some((6, 4)));
        // Its sequence is read in the same pass, so Auto-Stack opens no
        // file of it: it says nothing. a's info is left for later (no image
        // to size), and so is its sequence.
        let sequences = session.catalog.sequences()?;
        assert_eq!(sequences.keys().collect::<Vec<_>>(), [&b]);
        assert_eq!(sequences[&b].sequence, None);
        session.reload()?;
        let captured = |id| {
            session
                .photos
                .iter()
                .find(|p| p.id == id)
                .unwrap()
                .captured
                .clone()
        };
        assert_eq!(captured(copy), "2024-03-02T10:00:01.000");
        // Tried once: not read again until asked to retry.
        session.start_capture_times(|_| true);
        assert!(!session.reading_capture_times());
        Ok(())
    }

    #[test]
    fn import_facts_get_the_exif_date_whatever_date_the_photo_has() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        let dated = crate::export::exif::dated_file(true, "2024:03:02 10:00:01", "");
        let size = dated.len() as i64;
        std::fs::write(folder.join("a.jpg"), dated)?;
        image::RgbImage::new(6, 4).save(folder.join("b.png"))?;
        let path = directory.path().join("library.rawmakase");
        Catalog::create(&path)?.add_folder(&folder)?;
        let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        let id = |session: &CatalogSession, name: &str| {
            session
                .photos
                .iter()
                .find(|p| p.filename == name)
                .unwrap()
                .id
        };
        let (a, b) = (id(&session, "a.jpg"), id(&session, "b.png"));
        // Added from a folder: its name and size, its EXIF still to read.
        assert_eq!(
            session.catalog.import_facts(a)?,
            Some(("a.jpg".into(), None, Some(size), false))
        );
        // A date from elsewhere (XMP, the user) is not the file's EXIF.
        session
            .catalog
            .fill_capture_times(&[(a, "2020-01-01T00:00:00.000".into())])?;
        session.reload()?;
        session.start_capture_times(|_| true);
        let mut saved = Vec::new();
        let started = std::time::Instant::now();
        while session.reading_capture_times() {
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
            let capture = session.poll_capture_times();
            assert!(capture.error.is_none());
            saved.extend(capture.saved.times);
            std::thread::yield_now();
        }
        assert!(saved.is_empty(), "{saved:?}");
        let photo = session.photos.iter().find(|p| p.id == a).unwrap();
        assert_eq!(photo.captured, "2020-01-01T00:00:00.000");
        assert_eq!(
            session.catalog.import_facts(a)?,
            Some((
                "a.jpg".into(),
                Some("2024-03-02T10:00:01.000".into()),
                Some(size),
                true
            ))
        );
        // A file with no date is read once: it has none.
        let (_, captured, _, read) = session.catalog.import_facts(b)?.unwrap();
        assert_eq!((captured, read), (None, true));
        assert!(session.catalog.photos_to_read_exif_capture()?.is_empty());
        Ok(())
    }

    #[test]
    fn an_undated_copy_of_a_dated_master_shows_the_date_its_file_gives() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        std::fs::write(
            folder.join("a.jpg"),
            crate::export::exif::dated_file(true, "2024:03:02 10:00:01", ""),
        )?;
        let path = directory.path().join("library.rawmakase");
        Catalog::create(&path)?.add_folder(&folder)?;
        let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        let a = session.photos[0].id;
        let copy = session.catalog.create_virtual_copy(a)?;
        // The master dated since (by its XMP), its copy not.
        session.catalog_mut_for_tests().db_for_tests().execute(
            "UPDATE photos SET captured='2020-01-01T00:00:00.000' WHERE id=?",
            [a.0],
        )?;
        session.reload()?;
        session.start_capture_times(|_| true);
        let mut saved = Vec::new();
        let started = std::time::Instant::now();
        while session.reading_capture_times() {
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
            saved.extend(session.poll_capture_times().saved.times);
            std::thread::yield_now();
        }
        let captured = |session: &CatalogSession, id| {
            session
                .photos
                .iter()
                .find(|p| p.id == id)
                .unwrap()
                .captured
                .clone()
        };
        // As the catalog has them, so the Library sorts them again.
        assert_eq!(captured(&session, a), "2020-01-01T00:00:00.000");
        assert_eq!(captured(&session, copy), "2024-03-02T10:00:01.000");
        assert!(!saved.is_empty());
        session.reload()?;
        assert_eq!(captured(&session, copy), "2024-03-02T10:00:01.000");
        Ok(())
    }

    /// A little-endian TIFF of one directory of ASCII tags, values of up to
    /// four bytes in their entries.
    fn ascii_tiff(tags: &[(u16, &str)]) -> Vec<u8> {
        let end = 8 + 2 + 12 * tags.len() + 4;
        let mut out = b"II*\0".to_vec();
        out.extend(8u32.to_le_bytes());
        out.extend((tags.len() as u16).to_le_bytes());
        let mut values = Vec::new();
        for (tag, text) in tags {
            let mut v = text.as_bytes().to_vec();
            v.push(0);
            out.extend(tag.to_le_bytes());
            out.extend(2u16.to_le_bytes());
            out.extend((v.len() as u32).to_le_bytes());
            if v.len() <= 4 {
                v.resize(4, 0);
                out.extend(v);
            } else {
                out.extend(((end + values.len()) as u32).to_le_bytes());
                values.extend(v);
            }
        }
        out.extend(0u32.to_le_bytes());
        out.extend(values);
        out
    }

    /// A CR3 of its metadata alone: IFD0 (`CMT1`) and the EXIF directory
    /// (`CMT2`) in Canon's box in `moov`.
    fn dated_cr3(original: &str, subseconds: &str) -> Vec<u8> {
        let bx = |kind: &[u8], body: &[u8]| {
            let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
            v.extend(kind);
            v.extend(body);
            v
        };
        let canon = [
            0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b,
            0x6a, 0x48,
        ];
        let cmt1 = ascii_tiff(&[(271, "Canon"), (306, "2030:01:01 00:00:00")]);
        let cmt2 = ascii_tiff(&[(36867, original), (37521, subseconds)]);
        let uuid = [canon.to_vec(), bx(b"CMT1", &cmt1), bx(b"CMT2", &cmt2)].concat();
        [
            bx(b"ftyp", b"crx \0\0\0\x01crx isom"),
            bx(b"moov", &bx(b"uuid", &uuid)),
        ]
        .concat()
    }

    /// A CRW whose heap holds ImageProps with its TimeStamp record alone:
    /// seconds since 1970 in the camera's time.
    fn dated_crw(seconds: u32) -> Vec<u8> {
        // A heap block: the records' values, the directory, its offset.
        let block = |records: &[(u16, Vec<u8>)]| {
            let mut data = Vec::new();
            let mut entries = Vec::new();
            for (tag, value) in records {
                entries.extend(tag.to_le_bytes());
                entries.extend((value.len() as u32).to_le_bytes());
                entries.extend((data.len() as u32).to_le_bytes());
                data.extend(value);
            }
            let dir = data.len() as u32;
            data.extend((records.len() as u16).to_le_bytes());
            data.extend(entries);
            data.extend(dir.to_le_bytes());
            data
        };
        let stamp = [seconds, 0, 0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let props = block(&[(0x180e, stamp)]);
        let mut file = b"II".to_vec();
        file.extend(26u32.to_le_bytes());
        file.extend(b"HEAPCCDR");
        file.extend([0; 12]);
        file.extend(block(&[(0x300a, props)]));
        file
    }

    #[test]
    fn canon_raws_added_from_a_folder_are_dated_from_their_own_records() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        std::fs::write(folder.join("a.CR3"), dated_cr3("2024:03:02 10:00:01", "12"))?;
        // 2004-05-01 10:43:58.
        std::fs::write(folder.join("b.CRW"), dated_crw(1_083_408_238))?;
        let path = directory.path().join("library.rawmakase");
        Catalog::create(&path)?.add_folder(&folder)?;
        // Catalogued without a date, as releases that could not read these
        // files left them: the next start reads them.
        let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        assert!(session.photos.iter().all(|p| p.captured.is_empty()));
        session.start_capture_times(|_| true);
        let started = std::time::Instant::now();
        while session.reading_capture_times() {
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
            assert!(session.poll_capture_times().error.is_none());
            std::thread::yield_now();
        }
        session.reload()?;
        let mut dated: Vec<_> = session
            .photos
            .iter()
            .map(|p| (p.filename.as_str(), p.captured.as_str()))
            .collect();
        dated.sort();
        assert_eq!(
            dated,
            [
                ("a.CR3", "2024-03-02T10:00:01.120"),
                ("b.CRW", "2004-05-01T10:43:58.000"),
            ]
        );
        // Dated photos are not read again, even once retried.
        session.retry_capture_times();
        session.start_capture_times(|_| true);
        assert!(!session.reading_capture_times());
        Ok(())
    }

    /// Export names of a photo opened without a catalog read its capture
    /// time by the same rule.
    #[test]
    fn a_file_alone_is_dated_as_the_catalog_dates_it() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let (cr3, crw) = (
            directory.path().join("a.CR3"),
            directory.path().join("b.CRW"),
        );
        std::fs::write(&cr3, dated_cr3("2024:03:02 10:00:01", "12"))?;
        std::fs::write(&crw, dated_crw(1_083_408_238))?;
        assert_eq!(
            crate::file_info::capture_time(&cr3).as_deref(),
            Some("2024-03-02T10:00:01.120")
        );
        assert_eq!(
            crate::file_info::capture_time(&crw).as_deref(),
            Some("2004-05-01T10:43:58.000")
        );
        Ok(())
    }

    /// The Preferences' Creator and Copyright give way to a CR3's own,
    /// which the catalog reads through the app's reader (#671).
    #[test]
    fn a_cr3s_own_creator_and_copyright_keep_the_defaults_out() -> Result<()> {
        use crate::exif::{CameraExif, Field, tag};
        use crate::export::exif::{Container, camera_raw};
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        let camera = |main: Vec<Field>| CameraExif {
            main,
            ..Default::default()
        };
        let own = camera(vec![
            Field::ascii(tag::MAKE, "Canon"),
            Field::ascii(tag::ARTIST, "Ann Example"),
            Field::ascii(tag::COPYRIGHT, "Ann Example 2024"),
        ]);
        std::fs::write(folder.join("own.CR3"), camera_raw(Container::Cr3, own))?;
        let none = camera(vec![Field::ascii(tag::MAKE, "Canon")]);
        std::fs::write(folder.join("none.CR3"), camera_raw(Container::Cr3, none))?;
        let mut catalog = crate::catalog_environment::catalogs()
            .create(&directory.path().join("Photos.rawmakase"))?;
        let defaults = crate::catalog::NewPhotoDefaults::new(crate::catalog::MetadataDefaults {
            creator: "Default Creator".into(),
            copyright: "© Default".into(),
        });
        catalog.add_folder_with(&folder, &defaults)?;
        let creator = |name: &str| -> Result<_> {
            let photo = catalog.photos()?.into_iter().find(|p| p.filename == name);
            Ok(catalog.descriptive(photo.expect(name).id)?.creator)
        };
        assert_eq!(creator("own.CR3")?, None);
        assert_eq!(
            creator("none.CR3")?,
            Some(crate::metadata::Value::Set(vec!["Default Creator".into()]))
        );
        Ok(())
    }

    /// The XMP a camera embeds in a CR3 (its box after `moov`) gives a new
    /// photo its in-camera rating and title, and Read Metadata from Files
    /// reads it the same way (#680).
    #[test]
    fn a_cr3s_own_xmp_gives_its_rating_and_title() -> Result<()> {
        use crate::export::exif::{Container, camera_raw};
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        let packet = r#"<?xpacket begin='' id='W5M0MpCehiHzreSzNTczkc9d'?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmp:Rating="3"><dc:title><rdf:Alt><rdf:li xml:lang="x-default">Rated in camera</rdf:li></rdf:Alt></dc:title></rdf:Description></rdf:RDF></x:xmpmeta>
    <?xpacket end='w'?>"#;
        let mut cr3 = camera_raw(Container::Cr3, Default::default());
        let mut body = vec![
            0xbe, 0x7a, 0xcf, 0xcb, 0x97, 0xa9, 0x42, 0xe8, 0x9c, 0x71, 0x99, 0x94, 0x91, 0xe3,
            0xaf, 0xac,
        ];
        body.extend(packet.as_bytes());
        cr3.extend(((body.len() + 8) as u32).to_be_bytes());
        cr3.extend(b"uuid");
        cr3.extend(body);
        let file = folder.join("rated.CR3");
        std::fs::write(&file, cr3)?;
        let mut catalog = crate::catalog_environment::catalogs()
            .create(&directory.path().join("Photos.rawmakase"))?;
        catalog.add_folder_with(&folder, &Default::default())?;
        let photo = catalog.photos()?.into_iter().next().expect("added");
        assert_eq!(photo.rating, 3);
        let title = crate::metadata::Value::Set(crate::metadata::LangAlt::new("Rated in camera"));
        assert_eq!(catalog.descriptive(photo.id)?.title, Some(title));
        let (read, report) = read_file_metadata(&file);
        assert_eq!(report, Default::default());
        assert_eq!(read.and_then(|r| r.descriptive.rating), Some(3));
        Ok(())
    }

    /// Reads photo info until the reader is done.
    fn read_photo_info(session: &mut CatalogSession) {
        let started = std::time::Instant::now();
        while session.reading_photo_info() {
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
            assert!(session.poll_photo_info().error.is_none());
            std::thread::yield_now();
        }
    }

    #[test]
    fn pngs_stored_with_their_size_alone_get_their_camera_once() -> Result<()> {
        use crate::metadata::PhotoInfo;
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        std::fs::write(
            folder.join("a.png"),
            crate::export::exif::camera_png(6, 4, ("SONY", "ILCE-7M4"), "Test lens"),
        )?;
        image::RgbImage::new(8, 2).save(folder.join("b.png"))?;
        image::RgbImage::new(2, 2).save(folder.join("c.jpg"))?;
        let path = directory.path().join("library.rawmakase");
        let mut catalog = Catalog::create(&path)?;
        catalog.add_folder(&folder)?;
        let id = |name: &str, catalog: &Catalog| -> Result<PhotoId> {
            Ok(catalog
                .photos()?
                .iter()
                .find(|p| p.filename == name)
                .unwrap()
                .id)
        };
        let (a, b, c) = (
            id("a.png", &catalog)?,
            id("b.png", &catalog)?,
            id("c.jpg", &catalog)?,
        );
        // What releases that read no EXIF from PNGs stored: the size alone.
        let size = |dimensions| PhotoInfo {
            dimensions: Some(dimensions),
            ..PhotoInfo::default()
        };
        catalog.fill_photo_info(&[
            (a, Some(size((6, 4)))),
            (b, Some(size((8, 2)))),
            (c, Some(size((2, 2)))),
        ])?;
        drop(catalog);
        let open = || -> Result<CatalogSession> {
            Ok(CatalogSession::open(&CatalogLocation::from(&path))?.session)
        };

        // Offline, nothing is read, and they wait for the next open.
        let mut session = open()?;
        // JPEGs' EXIF always was read: only the PNGs are read again.
        let mut listed = session.catalog.photos_to_read_info()?;
        let mut pngs = [a, b];
        listed.sort();
        pngs.sort();
        assert_eq!(listed, pngs);
        session.start_photo_info(|_| false);
        assert!(!session.reading_photo_info());
        drop(session);
        let mut session = open()?;
        session.start_photo_info(|_| true);
        assert!(session.reading_photo_info());
        read_photo_info(&mut session);
        let info = session.catalog.photo_info(a)?.unwrap();
        assert_eq!(info.camera.as_deref(), Some("SONY ILCE-7M4"));
        assert_eq!(info.lens.as_deref(), Some("Test lens"));
        assert_eq!(info.dimensions, Some((6, 4)));
        assert_eq!(session.catalog.photo_info(b)?, Some(size((8, 2))));
        // Read once: neither is read again, after reopening either.
        session.start_photo_info(|_| true);
        assert!(!session.reading_photo_info());
        drop(session);
        let mut session = open()?;
        session.start_photo_info(|_| true);
        assert!(!session.reading_photo_info());
        Ok(())
    }

    #[test]
    fn ratings_and_the_quick_collection_change_the_catalog_and_the_lists() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        image::RgbImage::new(8, 8).save(folder.join("a.jpg"))?;
        let path = directory.path().join("library.rawmakase");
        Catalog::create(&path)?.add_folder(&folder)?;
        let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        let a = session.photos[0].id;

        session.set_ratings(&[(a, 4, 1, "Red".into())])?;
        let listed = &session.photos[0];
        assert_eq!(
            (listed.rating, listed.flag, listed.label.as_str()),
            (4, 1, "Red")
        );
        let stored = &session.catalog.photos()?[0];
        assert_eq!(
            (stored.rating, stored.flag, stored.label.as_str()),
            (4, 1, "Red")
        );

        assert_eq!(session.quick_collection(), None);
        let quick = session.ensure_quick_collection()?;
        assert_eq!(session.quick_collection(), Some(quick));
        assert_eq!(session.ensure_quick_collection()?, quick);
        assert!(session.collection_photos[&quick].is_empty());
        let members = session.change_collection(quick, &[a], &[])?;
        assert_eq!(members.added.len(), 1);
        assert!(session.collection_photos[&quick].contains(&a));
        assert!(session.catalog.collection_photos()?[&quick].contains(&a));
        session.change_collection(quick, &[], &[a])?;
        assert!(session.collection_photos[&quick].is_empty());

        let copy = session.create_virtual_copy(a, None)?.value;
        session.rename_copy(copy, " B&W ")?;
        let named = |photos: &[Photo]| {
            photos
                .iter()
                .find(|p| p.id == copy)
                .unwrap()
                .copy_name
                .clone()
        };
        assert_eq!(named(&session.photos), "B&W");
        assert_eq!(named(&session.catalog.photos()?), "B&W");
        Ok(())
    }

    #[test]
    fn descriptive_edits_and_copies_change_the_catalog_and_the_lists() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        image::RgbImage::new(8, 8).save(folder.join("a.jpg"))?;
        let path = directory.path().join("library.rawmakase");
        Catalog::create(&path)?.add_folder(&folder)?;
        let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        let a = session.photos[0].id;

        let change = session.edit_descriptive(
            &[a],
            DescriptiveEdit::AddKeywords(vec![vec!["Places".into(), "Kraków".into()]]),
        )?;
        assert!(change.listed.is_ok());
        assert_ne!(change.before, change.after);
        assert_eq!(session.photos[0].keywords, ["Kraków < Places"]);
        // Undone: the lists follow the catalog back.
        session.restore_descriptive(&change.before, &change.after, &[(a, 3, -1, "Blue".into())])?;
        assert!(session.photos[0].keywords.is_empty());
        assert_eq!(session.photos[0].rating, 3);
        assert_eq!(session.catalog.photos()?[0].label, "Blue");
        assert_eq!(session.catalog.metadata_snapshot(&[a])?, change.before);

        let copy = session.create_virtual_copy(a, None)?.value;
        assert!(session.photos.iter().any(|p| p.id == copy));
        session.set_copy_as_master(copy)?;
        assert_eq!(
            session.photos.iter().find(|p| p.id == a).unwrap().master,
            Some(copy)
        );
        session.remove_virtual_copy(a)?;
        assert_eq!(session.photos.len(), 1);
        assert_eq!(session.folders[0].count, 1);
        Ok(())
    }

    #[test]
    fn photo_index_stays_consistent_across_reorders_and_removals() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        for name in ["a.jpg", "b.jpg", "c.jpg"] {
            image::RgbImage::new(8, 8).save(folder.join(name))?;
        }
        let path = directory.path().join("library.rawmakase");
        Catalog::create(&path)?.add_folder(&folder)?;
        let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        let ids: Vec<PhotoId> = session.photos().iter().map(|p| p.id).collect();
        for &id in &ids {
            assert_eq!(session.photo(id).map(|p| p.id), Some(id));
        }
        assert!(session.photo(PhotoId(999_999)).is_none());

        // Capture-time re-sort changes indices in `photos`; populate the index
        // immediately before sorting so stale entries would be caught.
        session.photos_mut_for_tests()[0].captured = "2026-01-03T00:00:00".into();
        session.photos_mut_for_tests()[1].captured = "2026-01-01T00:00:00".into();
        session.photos_mut_for_tests()[2].captured = "2026-01-02T00:00:00".into();
        assert_eq!(session.photo(ids[0]).map(|p| p.id), Some(ids[0]));
        session.sort_photos_by_capture_time();
        assert_eq!(session.photos()[0].id, ids[1]);
        for &id in &ids {
            assert_eq!(session.photo(id).map(|p| p.id), Some(id));
        }

        // Virtual copy creation + removal invalidates and keeps lookups accurate.
        let copy = session.create_virtual_copy(ids[0], None)?.value;
        assert_eq!(session.photo(copy).map(|p| p.id), Some(copy));
        session.remove_virtual_copy(copy)?;
        assert!(session.photo(copy).is_none());
        for &id in &ids {
            assert_eq!(session.photo(id).map(|p| p.id), Some(id));
        }

        // `forget_lists` clears the index too.
        session.forget_lists();
        assert!(session.photo(ids[0]).is_none());
        Ok(())
    }

    #[test]
    fn photos_an_import_adds_are_found_by_their_id() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let (first, second) = (directory.path().join("b"), directory.path().join("a"));
        for (folder, name) in [(&first, "late.jpg"), (&second, "early.jpg")] {
            std::fs::create_dir(folder)?;
            image::RgbImage::new(8, 8).save(folder.join(name))?;
        }
        let path = directory.path().join("library.rawmakase");
        Catalog::create(&path)?.add_folder(&first)?;
        let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        let shown = session.photos()[0].id;
        assert!(session.photo(shown).is_some());

        let mut importing = Catalog::open(&path)?;
        importing.add_folder(&second)?;
        let added: Vec<PhotoId> = (importing.photos()?.iter().map(|p| p.id))
            .filter(|id| *id != shown)
            .collect();
        assert_eq!(added.len(), 1);
        session.add_photos(&added)?;
        for id in [shown, added[0]] {
            assert_eq!(session.photo(id).map(|p| p.id), Some(id));
        }
        Ok(())
    }

    #[test]
    fn a_reload_that_fails_partway_keeps_the_lists_as_they_were() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder)?;
        image::RgbImage::new(8, 8).save(folder.join("a.jpg"))?;
        let path = directory.path().join("library.rawmakase");
        Catalog::create(&path)?.add_folder(&folder)?;
        let Opened { mut session, .. } = CatalogSession::open(&CatalogLocation::from(&path))?;
        let a = session.photos[0].id;

        // The photos read again would include the copy; a later read fails.
        session.catalog.create_virtual_copy(a)?;
        rusqlite::Connection::open(&path)?
            .execute_batch("ALTER TABLE collection_photos RENAME TO collection_photos_gone")?;
        assert!(session.reload().is_err());
        assert_eq!(session.photos.len(), 1);
        assert_eq!(session.folders[0].count, 1);
        Ok(())
    }
}
