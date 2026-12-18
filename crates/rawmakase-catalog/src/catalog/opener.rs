//! What a program opens catalogs with: the computer it runs on, the folders no
//! file operation may touch, where an older release kept photos' edits, and the
//! readers of a photo's files the catalog can't read itself. The program
//! makes one from its own configuration (the desktop's and the command line's
//! is `catalog_environment::catalogs`); nothing here is looked up.
use super::locations::Computer;
use super::{
    CameraExifReader, Catalog, CatalogLocation, OpeningProgress, RawXmpReader, ReadInterrupt,
};
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::{Arc, atomic::AtomicBool};

/// How a program opens catalogs, as values. Every catalog it opens keeps it:
/// file operations, recovery and the catalogs a catalog makes (Export as
/// Catalog, a Lightroom import) use the same.
#[derive(Clone, Debug)]
pub struct Opener {
    /// The computer whose folder locations apply.
    pub computer: Computer,
    /// The program's own folders (its data folders): no file operation
    /// moves a photo into or out of them, or renames or moves a folder in
    /// them or holding them. Compared as the disk spells them when a plan
    /// is made, so a folder made later counts.
    pub own: Vec<PathBuf>,
    /// The system's Trash folders that aren't named as one (the
    /// freedesktop Trash in the data home), which no file operation moves a
    /// photo or folder into or out of, as it never does with a folder named
    /// as a Trash (`.Trash`, `$RECYCLE.BIN`…).
    pub trash: Vec<PathBuf>,
    /// The folder whose `sidecars` an older release kept photos' edits in
    /// when it couldn't write beside them (the data folder); `None` reads
    /// only the edits beside the photos.
    pub legacy_edits: Option<PathBuf>,
    /// What reads a photo's camera EXIF and a RAW's own XMP for every photo
    /// the catalog adds, an interrupted Import Photos run's included when
    /// recovery finishes it; `None` reads neither.
    pub readers: Option<FileReaders>,
}

/// The program's readers of what a catalog can't read from every photo
/// itself (a CR3's, MRW's or X3F's EXIF, a CR3's XMP): RAWmakase's RAW
/// decoders find them.
#[derive(Clone, Copy, Debug)]
pub struct FileReaders {
    pub camera_exif: CameraExifReader,
    pub raw_xmp: RawXmpReader,
}

impl Opener {
    /// A catalog opener on `computer`, protecting nothing but folders named
    /// as a Trash, with no store of older edits and no readers.
    pub fn new(computer: Computer) -> Self {
        Self {
            computer,
            own: Vec::new(),
            trash: Vec::new(),
            legacy_edits: None,
            readers: None,
        }
    }

    /// The opener tests use: a computer named for tests, never this one, so
    /// a test writes nothing to the data folder of the computer it runs on.
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_tests() -> Self {
        Self::new(Computer {
            id: "test".into(),
            name: "Test".into(),
        })
    }

    /// Opens the catalog at `location`; see [`Opener::open_reporting`].
    pub fn open(&self, location: impl Into<CatalogLocation>) -> Result<Catalog> {
        self.open_reporting(location, &mut |_| {})
    }

    /// Opens the catalog at `location` on this opener's computer, telling
    /// `progress` how far an upgrade has got.
    ///
    /// The format is checked before anything is written, and a catalog this
    /// release can't read is left as it was. A catalog of an earlier format is
    /// upgraded first, after a verified backup beside it
    /// ([`Catalog::upgraded`]); when that fails, it is left unchanged and not
    /// opened. An open writes only what is missing: this computer's folder
    /// locations, and the UUIDs of photos an older release added (see
    /// [`Catalog::photo_uuid`]). A catalog that can't be readied isn't opened.
    pub fn open_reporting(
        &self,
        location: impl Into<CatalogLocation>,
        progress: &mut dyn FnMut(OpeningProgress),
    ) -> Result<Catalog> {
        Catalog::open_with(location.into(), Arc::new(self.clone()), progress)
    }

    /// Opens an already-ready catalog at `location` read-only for a background
    /// reader, skipping format upgrades and computer registration. Cancelling
    /// through the returned [`ReadInterrupt`] interrupts any in-flight SQLite
    /// query and stops subsequent reads with
    /// [`rawmakase_cancel::Cancelled`].
    pub fn open_read_only(
        &self,
        location: impl Into<CatalogLocation>,
        cancel: Arc<AtomicBool>,
    ) -> Result<(Catalog, ReadInterrupt)> {
        Catalog::open_read_only_with(location.into(), Arc::new(self.clone()), cancel)
    }

    /// Creates an empty catalog at `path` and opens it, refusing a path
    /// that exists.
    pub fn create(&self, path: &Path) -> Result<Catalog> {
        Catalog::create_with(path, Arc::new(self.clone()))
    }
}
