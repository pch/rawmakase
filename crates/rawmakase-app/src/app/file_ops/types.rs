//! Window-free worker payload types for file operations, rename and Import Photos.
use crate::app::image_buffer::RgbBuffer;
use crate::catalog::file_ops::{Duplicate, ImportPlan, ImportSource, Plan};
use std::path::PathBuf;

/// What a worker planned for a file operation's question: the plan asked
/// about, Delete's Move to Trash beside it, and Delete Permanently… for
/// photos on a drive with no Trash.
pub struct Planned {
    pub plan: Plan,
    pub trash: Option<Plan>,
    pub permanent: Option<Plan>,
}

/// A photo's name now and as renamed, and why it can't be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameRow {
    pub old: String,
    pub new: String,
    pub problem: Option<String>,
}

/// A plan of the rename dialog's names, back from its worker.
pub struct RenamePlanned {
    pub request: u64,
    pub reader: Option<crate::catalog::Catalog>,
    /// The rows and plan; `Err` when the catalog could not be opened or the
    /// worker stopped.
    pub planned: Result<(Vec<RenameRow>, Option<Plan>), String>,
}

#[cfg(any(test, feature = "test-support"))]
impl RenamePlanned {
    /// The answer of plan `request` when its worker failed with `message`.
    pub fn failed(request: u64, message: &str) -> Self {
        Self {
            request,
            reader: None,
            planned: Err(message.into()),
        }
    }
}

/// An attached drive offered as a source; `card` is its `DCIM` folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drive {
    pub name: String,
    pub mount: PathBuf,
    pub card: Option<PathBuf>,
}

/// A folder chooser open for the source or the destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Source,
    Destination,
}

/// A plan of Import Photos' choices, back from its worker.
pub struct ImportPlanned {
    pub dialog: u64,
    pub request: u64,
    pub reader: Option<crate::catalog::Catalog>,
    pub plan: Result<ImportPlan, String>,
}

/// A plan of Import Photos' in-place Add choices, back from its worker.
pub struct AddImportPlanned {
    pub dialog: u64,
    pub request: u64,
    pub reader: Option<crate::catalog::Catalog>,
    pub plan: Result<crate::catalog::AddImportPlan, String>,
}

/// What an Import Photos scan found at one path.
#[derive(Clone, Debug)]
pub enum Found {
    Photo(Box<ImportSource>),
    /// A top-level sibling photo listed by directory read when opening
    /// explicit files in Add mode, without reading its file bytes on disk,
    /// along with any paired non-XMP sidecar paths in the same directory.
    Listed(PathBuf, Vec<PathBuf>),
    /// A photo file or folder that can't be read, with why.
    Unreadable {
        path: PathBuf,
        why: String,
    },
}

/// What a scan found next, in path order after what it sent before: the
/// folders it couldn't read first, then its photos as they are read.
pub struct FoundSome {
    pub generation: u64,
    pub found: Vec<Found>,
}

/// Summary sent once an Import Photos scan finishes.
pub struct ScanSummary {
    /// The suspected duplicate of each `Found::Photo` sent, in their order.
    pub duplicates: Vec<Option<Duplicate>>,
    /// Every scanned or listed path that is already in the catalog at its exact
    /// location on this computer, mapped to its master `PhotoId`.
    pub in_catalog: std::collections::HashMap<PathBuf, crate::catalog::PhotoId>,
    /// True when explicit paths opened for file import turned out off the UI
    /// thread to all be directories (for example a folder named `trip.dng`),
    /// so the caller should route them through Add Photo Folder instead.
    pub all_directories: bool,
}

/// A scan's answer, once every [`FoundSome`] of it was sent.
pub struct Scanned {
    pub generation: u64,
    /// The duplicate flags and exact-path catalog membership; why it couldn't
    /// scan when the source can't be read.
    pub result: Result<ScanSummary, String>,
}

/// The thumbnail of the photo file at `path`; `None` when it has none that
/// can be read.
pub struct Thumbnail {
    pub generation: u64,
    pub path: PathBuf,
    pub image: Option<RgbBuffer>,
}
