//! Default Creator and Copyright from Preferences, written for photos added
//! from folders where neither the file nor its sidecar has one: below an
//! edit or an imported value, above the file's EXIF, and never at export;
//! and Preferences' other choices for photos added (Stack Camera Bursts).
use super::PhotoId;
use super::db::Write;
use crate::metadata::{LangAlt, Value};
use crate::xmp::descriptive::Read;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MetadataDefaults {
    pub creator: String,
    pub copyright: String,
}
impl MetadataDefaults {
    fn path(dir: &Path) -> PathBuf {
        dir.join("metadata-defaults.json")
    }
    /// The defaults saved in `dir` (the data folder), or none.
    pub fn load_in(dir: &Path) -> Self {
        crate::storage::read_json_or_default(&Self::path(dir))
    }
    /// Saves these defaults in `dir`, where [`MetadataDefaults::load_in`]
    /// reads them.
    pub fn save_in(&self, dir: &Path) -> Result<()> {
        crate::storage::atomic_json(&Self::path(dir), self)
    }
    pub fn is_empty(&self) -> bool {
        self.creator.trim().is_empty() && self.copyright.trim().is_empty()
    }
}

/// What Preferences says to do with photos added from folders (Add Folder,
/// and Synchronize's new files), beside the metadata defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportOptions {
    /// Stack the bursts their cameras numbered or shot in continuous drive,
    /// once their files are read (see `Catalog::pending_burst_stacks`).
    pub stack_bursts: bool,
    /// Import JPEG files beside same-stem RAW files as separate catalog photos
    /// instead of pairing them as sidecars of the RAW master.
    pub treat_jpeg_next_to_raw_as_separate: bool,
    /// Choices a later release added, saved back untouched.
    #[serde(flatten)]
    pub later_fields: rawmakase_interop::export_settings::LaterFields,
}
impl ImportOptions {
    fn path(dir: &Path) -> PathBuf {
        dir.join("import-options.json")
    }
    /// The options saved in `dir` (the data folder), or the defaults; the
    /// choices a later release added are kept to be saved back.
    pub fn load_in(dir: &Path) -> Self {
        crate::storage::read_json_or_default(&Self::path(dir))
    }
    /// Saves these options in `dir`, where [`ImportOptions::load_in`]
    /// reads them.
    pub fn save_in(&self, dir: &Path) -> Result<()> {
        crate::storage::atomic_json(&Self::path(dir), self)
    }
}

/// Reads the camera's EXIF of a photo's file. The catalog can't read it
/// from every RAW itself (a CR3's, MRW's or X3F's is found by RAWmakase's
/// RAW decoders), so the app passes its reader in: `photo::camera_exif`.
pub type CameraExifReader = fn(&Path) -> Option<crate::exif::CameraExif>;

/// What Preferences give photos added from folders, taken once when adding
/// starts: the Creator and Copyright, where neither the photo's files nor
/// its camera's EXIF (read by the catalog's
/// [`FileReaders`](super::FileReaders)) has one, and the choices for what is
/// done with the photos added. The default is none of either.
#[derive(Clone, Debug, Default)]
pub struct NewPhotoDefaults {
    metadata: MetadataDefaults,
    options: ImportOptions,
}
impl NewPhotoDefaults {
    /// `metadata` where a photo and its camera have none. Whether the camera
    /// has one is read by the catalog's [`FileReaders`](super::FileReaders):
    /// a catalog opened without them writes no defaults, rather than put the
    /// Preferences' Creator or Copyright over a camera's own it can't read.
    pub fn new(metadata: MetadataDefaults) -> Self {
        Self {
            metadata,
            options: ImportOptions::default(),
        }
    }
    /// These defaults, with `options` for what is done with the photos added.
    pub fn with_options(self, options: ImportOptions) -> Self {
        Self { options, ..self }
    }
    /// What Preferences said, as an import journals it.
    pub(super) fn snapshot(&self) -> (MetadataDefaults, ImportOptions) {
        (self.metadata.clone(), self.options.clone())
    }
    /// The Preferences an import journalled.
    pub(super) fn from_snapshot(metadata: MetadataDefaults, options: ImportOptions) -> Self {
        Self { metadata, options }
    }
    /// Whether the bursts of the photos added are to be stacked.
    pub(super) fn stack_bursts(&self) -> bool {
        self.options.stack_bursts
    }
    /// Whether JPEG files beside same-stem RAW files are imported as separate
    /// photos rather than paired as RAW sidecars.
    pub fn treat_jpeg_separate(&self) -> bool {
        self.options.treat_jpeg_next_to_raw_as_separate
    }
    /// These defaults with `treat_jpeg_next_to_raw_as_separate` overridden.
    pub fn with_treat_jpeg_separate(mut self, separate: bool) -> Self {
        self.options.treat_jpeg_next_to_raw_as_separate = separate;
        self
    }
    /// What of the defaults a photo added from `file` gets: each one the
    /// metadata read from its files (`read`) and its camera's EXIF, read by
    /// `camera_exif`, both lack.
    pub(super) fn for_file(
        &self,
        file: &Path,
        read: Option<&Read>,
        camera_exif: Option<CameraExifReader>,
    ) -> Fill {
        let defaults = &self.metadata;
        let (creator, copyright) = (defaults.creator.trim(), defaults.copyright.trim());
        let creator = !creator.is_empty() && read.is_none_or(|r| r.creator.is_none());
        let copyright = !copyright.is_empty() && read.is_none_or(|r| r.copyright.is_none());
        let Some(camera_exif) = camera_exif.filter(|_| creator || copyright) else {
            return Fill::default();
        };
        // Read once for both.
        let exif = camera_exif(file);
        let has = |tag| {
            exif.as_ref()
                .and_then(|e| e.get(tag).and_then(crate::exif::Field::text))
                .is_some_and(|t| !t.is_empty())
        };
        Fill {
            creator: (creator && !has(crate::exif::tag::ARTIST))
                .then(|| Value::Set(vec![defaults.creator.trim().to_string()])),
            copyright: (copyright && !has(crate::exif::tag::COPYRIGHT))
                .then(|| Value::Set(LangAlt::new(defaults.copyright.trim()))),
        }
    }
}

/// The defaults one added photo gets, worked out before it is written.
#[derive(Debug, Default)]
pub(super) struct Fill {
    creator: Option<Value<Vec<String>>>,
    copyright: Option<Value<LangAlt>>,
}

/// Writes `fill` for photo `id`, in `w`'s transaction, where it has no
/// value of its own.
pub(super) fn fill(w: &mut Write<'_>, id: PhotoId, fill: &Fill) -> Result<()> {
    if fill.creator.is_none() && fill.copyright.is_none() {
        return Ok(());
    }
    let mut d = super::descriptive::read(w, id)?;
    if d.creator.is_none() {
        d.creator.clone_from(&fill.creator);
    }
    if d.copyright.is_none() {
        d.copyright.clone_from(&fill.copyright);
    }
    super::descriptive::write(w, id, &d)
}
