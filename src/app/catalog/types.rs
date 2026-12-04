//! Window-free worker payload types for catalog opening, folder sync, folder
//! locations, catalog export and onboarding scans.
use crate::app::library::requests::FolderRemoval;
use crate::app::shell::messages_state::Messages;
use crate::catalog::folder_sync::{Applied, SyncPlan};
use crate::catalog::{
    Ambiguity, CatalogExport, CatalogLocation, Choice, Override, PhotoId, RootId,
};
use crate::catalog_session::Opened;
use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;

/// A catalog opened on a worker thread, together with any worker-produced
/// status messages and flags to apply once installed on the editor thread.
pub(crate) struct ReadyCatalog {
    pub(crate) opened: Opened,
    pub(in crate::app) messages: Messages,
    pub(crate) note_unsupported_smart: bool,
    pub(crate) offer_previous_import: bool,
    /// Online photo paths already checked on the worker thread (e.g. after a
    /// folder relink), so installing the catalog doesn't re-check on the UI
    /// thread.
    pub(crate) prechecked_availability: Option<HashSet<PathBuf>>,
}

impl ReadyCatalog {
    pub(crate) fn new(opened: Opened) -> Self {
        Self {
            opened,
            messages: Messages::default(),
            note_unsupported_smart: false,
            offer_previous_import: false,
            prechecked_availability: None,
        }
    }
}

/// A question only the user can answer before a folder change is made.
pub(crate) enum FolderQuestion {
    /// A root, or its folder at logical path `relative`, moves while folders
    /// below it have their own locations here.
    Overrides {
        catalog: CatalogLocation,
        root: RootId,
        relative: String,
        path: PathBuf,
        overrides: Vec<Override>,
    },
    /// Folders found on disk that equally close locations claim; asked one
    /// at a time, then added with every choice.
    Ambiguous {
        catalog: CatalogLocation,
        folder: PathBuf,
        open: Vec<Ambiguity>,
        chosen: Vec<Choice>,
    },
}

/// What Export as Catalog wrote.
#[derive(Debug)]
pub(crate) struct Exported {
    pub(crate) export: CatalogExport,
    /// For a folder, removing it from the catalog it was exported from, only
    /// while it is still what was exported.
    pub(crate) removal: Option<FolderRemoval>,
}

/// What a Synchronize Folder scan thread sends back.
pub(crate) struct Scanned {
    pub(super) id: u64,
    pub(super) result: Result<SyncPlan, String>,
}

/// What applying a folder synchronization sends back: the catalog opened again,
/// and what changed.
pub(crate) struct Synced {
    /// The catalog opened again, or why it could not be.
    pub(super) catalog: Result<Box<ReadyCatalog>, String>,
    pub(super) applied: Applied,
    /// The photo open in Develop, still in the catalog, and its new file
    /// when it was found moved and verified: the open document stays,
    /// following it.
    pub(super) relink: Option<(PhotoId, Option<PathBuf>)>,
}

/// What the setup view found on disk, refreshed when it opens.
#[derive(Default)]
pub(crate) struct OnboardingFound {
    /// The catalog's cameras as Adobe names them ("Sony ILCE-7CR").
    pub(super) cameras: BTreeSet<String>,
    /// Adobe base and Camera Matching profiles for those cameras, then looks.
    pub(super) adobe_profiles: Vec<PathBuf>,
    /// Your profiles named for those cameras ("Sony ILCE-7M2 Portra 400 SO.dcp"),
    /// or all of them when no camera is known yet.
    pub(super) user_profiles: Vec<PathBuf>,
    /// Adobe lens profiles for the catalog's camera makers and common
    /// third-party lens brands, plus your own lens profiles.
    pub(super) lens_profiles: Vec<PathBuf>,
    /// Models the catalog records that Adobe has no profiles for, to match
    /// your own profiles by.
    pub(super) models: Vec<String>,
    /// Makers of the catalog's cameras, e.g. "Sony".
    pub(super) makers: BTreeSet<String>,
    /// The folders presets are imported from: Camera Raw's, where Lightroom
    /// Classic keeps them, then each Adobe account's in Lightroom's library.
    pub(super) preset_folders: Vec<PathBuf>,
    pub(super) user_presets: Vec<PathBuf>,
    /// Lightroom catalogs where Lightroom keeps them, the latest used first.
    pub(super) catalogs: Vec<PathBuf>,
}
