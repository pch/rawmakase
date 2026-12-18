//! Window-free worker payload types and notification tracking for the
//! extensions runtime.
use crate::app::library::undo_commands::ProposalOutcome;
use crate::catalog::{CatalogLocation, FilesAdded, PhotoId};
use rawmakase_extensions::protocol::RemoteError;
use rawmakase_extensions::protocol::method::{Refused, Snapshot};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, Ordering};

/// The catalog open in the editor, as sources' scopes know it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenCatalog {
    /// What `extensions.json` records a source as on for: the catalog's file.
    pub key: String,
    /// What `source-started` names it.
    pub name: String,
}

impl OpenCatalog {
    pub fn of(location: &CatalogLocation) -> Self {
        let CatalogLocation::File(path) = location;
        Self {
            key: path.to_string_lossy().into_owned(),
            name: location.name(),
        }
    }
}

/// Whether a report's worker may still write, decided once: closed before
/// the write began, it writes nothing; once begun, closing it changes
/// nothing, and the write's outcome stands.
#[derive(Debug, Default)]
pub struct WriteGate(AtomicU8);

const OPEN: u8 = 0;
const CLOSED: u8 = 1;
const WRITING: u8 = 2;

impl WriteGate {
    /// Closes the gate; false when the write has begun.
    pub fn close(&self) -> bool {
        match self
            .0
            .compare_exchange(OPEN, CLOSED, Ordering::SeqCst, Ordering::SeqCst)
        {
            Ok(_) => true,
            Err(state) => state == CLOSED,
        }
    }
    /// Whether the gate was closed: a worker that sees it closed doesn't
    /// read the files at all.
    pub fn is_closed(&self) -> bool {
        self.0.load(Ordering::SeqCst) == CLOSED
    }
    /// Begins the write; false when the gate was closed first.
    pub fn begin(&self) -> bool {
        self.0
            .compare_exchange(OPEN, WRITING, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
}

/// What a file dialog of Preferences > Extensions chooses for.
#[derive(Clone, Debug, PartialEq)]
pub enum PathTarget {
    /// A `.rmext` package to install.
    Package,
    /// An unpacked extension's folder, in developer mode.
    Folder,
    /// A `file` or `folder` setting.
    Setting {
        extension: String,
        setting: String,
        folder: bool,
    },
    /// A panel's `file` or `folder` control.
    Control {
        extension: String,
        panel: String,
        control: String,
        folder: bool,
        extensions: Vec<String>,
    },
}

/// What a proposal's worker reports, as [`Done::Proposed`].
pub struct Finished {
    pub ticket: u64,
    pub catalog: CatalogLocation,
    pub name: String,
    /// The photos in the proposal's order, for the reply's.
    pub order: Vec<i64>,
    /// Refused before the worker started.
    pub refused: Vec<Refused>,
    /// The ids of the photos the worker had, in the order its outcomes'
    /// indices refer to.
    pub ids: Vec<i64>,
    /// None when the worker panicked or the catalog didn't open: then
    /// nothing was written.
    pub outcome: Result<ProposalOutcome, String>,
}

/// What a read's worker reports, as [`Done::Read`].
pub struct ReadDone {
    pub ticket: u64,
    pub key: (String, u64),
    pub result: Result<Snapshot, RemoteError>,
}

/// What a source report's worker sends back, as [`Done::Reported`].
pub struct ReportDone {
    pub ticket: u64,
    pub title: String,
    /// The catalog the files were added to.
    pub catalog: CatalogLocation,
    pub show: bool,
    /// The film the report says its new photos are negatives of.
    pub negative: Option<rawmakase_extensions::protocol::method::ReportedNegative>,
    pub result: Result<FilesAdded, RemoteError>,
}

/// Background work of Preferences > Extensions, reported as `Event::Extensions`.
pub enum Done {
    /// A file dialog closed, with the path chosen or none.
    Chosen(PathTarget, Option<PathBuf>),
    /// A package was installed, or why not.
    Installed(Result<String, String>),
    /// A repository's newest package was downloaded for the user to review.
    Offered(Result<Box<rawmakase_extensions::github::Offer>, String>),
    /// A package file was read for the user to review.
    Inspected(PathBuf, Result<Box<rawmakase_extensions::Manifest>, String>),
    /// Check for Updates finished.
    Checked(Result<Box<rawmakase_extensions::github::Checked>, String>),
    /// The community (unofficial) extension registry finished loading.
    RegistryLoaded(Result<rawmakase_extensions::registry::Loaded, String>),
    /// A proposal's worker finished, or panicked.
    Proposed(Box<Finished>),
    /// A read's worker finished, or panicked.
    Read(Box<ReadDone>),
    /// A source's report was added to the catalog, or not.
    Reported(Box<ReportDone>),
}

/// What the editor last told programs, to tell them only of changes.
#[derive(Default)]
pub struct Told {
    pub selection: Vec<PhotoId>,
    pub photo: Option<PhotoId>,
    pub catalog: Option<(PathBuf, u64)>,
    pub commands: u64,
}
