//! Window-free worker payload types for catalog opening, folder sync, folder
//! locations, catalog export and onboarding scans.
use crate::app::library::requests::FolderRemoval;
use crate::app::shell::messages_state::Messages;
use crate::catalog::folder_sync::{Applied, SyncPlan};
use crate::catalog::{
    Ambiguity, CatalogExport, CatalogLocation, Choice, Override, PhotoId, RootId,
};
use crate::catalog_session::Opened;
use std::collections::BTreeSet;
use std::path::PathBuf;

/// A catalog opened on a worker thread, together with any worker-produced
/// status messages and flags to apply once installed on the editor thread.
pub struct ReadyCatalog {
    pub opened: Opened,
    pub messages: Messages,
    pub note_unsupported_smart: bool,
    pub offer_previous_import: bool,
    /// A folder location was just relinked or cleared: report how many photos
    /// are available once the asynchronous availability check finishes instead
    /// of blocking catalog open on a synchronous directory scan.
    pub relinked: bool,
}

impl ReadyCatalog {
    pub fn new(opened: Opened) -> Self {
        Self {
            opened,
            messages: Messages::default(),
            note_unsupported_smart: false,
            offer_previous_import: false,
            relinked: false,
        }
    }
}

/// A question only the user can answer before a folder change is made.
pub enum FolderQuestion {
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
pub struct Exported {
    pub export: CatalogExport,
    /// For a folder, removing it from the catalog it was exported from, only
    /// while it is still what was exported.
    pub removal: Option<FolderRemoval>,
}

/// What a Synchronize Folder scan thread sends back.
pub struct Scanned {
    pub id: u64,
    pub result: Result<SyncPlan, String>,
}

/// What applying a folder synchronization sends back: the catalog opened again,
/// and what changed.
pub struct Synced {
    /// The catalog opened again, or why it could not be.
    pub catalog: Result<Box<ReadyCatalog>, String>,
    pub applied: Applied,
    /// The photo open in Develop, still in the catalog, and its new file
    /// when it was found moved and verified: the open document stays,
    /// following it.
    pub relink: Option<(PhotoId, Option<PathBuf>)>,
}

/// What the setup view found on disk, refreshed when it opens.
#[derive(Default)]
pub struct OnboardingFound {
    /// Adobe's folders for all users, the one its camera profiles are taken from
    /// first.
    pub adobe_folders: Vec<PathBuf>,
    /// The catalog's cameras as Adobe names them ("Sony ILCE-7CR").
    pub cameras: BTreeSet<String>,
    /// Adobe base and Camera Matching profiles for those cameras, then looks.
    pub adobe_profiles: Vec<PathBuf>,
    /// Your profiles named for those cameras ("Sony ILCE-7M2 Portra 400 SO.dcp"),
    /// or all of them when no camera is known yet.
    pub user_profiles: Vec<PathBuf>,
    /// Adobe lens profiles for the catalog's camera makers and common
    /// third-party lens brands, plus your own lens profiles.
    pub lens_profiles: Vec<PathBuf>,
    /// The cameras by the models the catalog records, to match your own profiles
    /// by where Adobe names the camera otherwise or has no profiles for it.
    pub models: Vec<String>,
    /// Makers of the catalog's cameras, e.g. "Sony".
    pub makers: BTreeSet<String>,
    /// The folders presets are imported from: Camera Raw's, where Lightroom
    /// Classic keeps them, then each Adobe account's in Lightroom's library.
    pub preset_folders: Vec<PathBuf>,
    pub user_presets: Vec<PathBuf>,
    /// Lightroom catalogs where Lightroom keeps them, the latest used first.
    pub catalogs: Vec<PathBuf>,
}
