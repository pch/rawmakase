//! Window-free worker payload types for file operations, rename and Import Photos.
use crate::app::image_buffer::RgbBuffer;
use crate::catalog::file_ops::{Duplicate, ImportPlan, ImportSource, Plan};
use std::path::PathBuf;

/// What a worker planned for a file operation's question: the plan asked
/// about, Delete's Move to Trash beside it, and Delete Permanently… for
/// photos on a drive with no Trash.
pub(crate) struct Planned {
    pub(super) plan: Plan,
    pub(super) trash: Option<Plan>,
    pub(super) permanent: Option<Plan>,
}

/// A photo's name now and as renamed, and why it can't be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RenameRow {
    pub(super) old: String,
    pub(super) new: String,
    pub(super) problem: Option<String>,
}

/// A plan of the rename dialog's names, back from its worker.
pub(crate) struct RenamePlanned {
    pub(super) request: u64,
    pub(super) reader: Option<crate::catalog::Catalog>,
    /// The rows and plan; `Err` when the catalog could not be opened or the
    /// worker stopped.
    pub(super) planned: Result<(Vec<RenameRow>, Option<Plan>), String>,
}

#[cfg(test)]
impl RenamePlanned {
    /// The answer of plan `request` when its worker failed with `message`.
    pub(super) fn failed(request: u64, message: &str) -> Self {
        Self {
            request,
            reader: None,
            planned: Err(message.into()),
        }
    }
}

/// An attached drive offered as a source; `card` is its `DCIM` folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Drive {
    pub(crate) name: String,
    pub(crate) mount: PathBuf,
    pub(crate) card: Option<PathBuf>,
}

/// A folder chooser open for the source or the destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Pick {
    Source,
    Destination,
}

/// A plan of Import Photos' choices, back from its worker.
pub(crate) struct ImportPlanned {
    pub(super) dialog: u64,
    pub(super) request: u64,
    pub(super) reader: Option<crate::catalog::Catalog>,
    pub(super) plan: Result<ImportPlan, String>,
}

/// What an Import Photos scan found at one path.
#[derive(Clone, Debug)]
pub(super) enum Found {
    Photo(Box<ImportSource>),
    /// A photo file or folder that can't be read, with why.
    Unreadable {
        path: PathBuf,
        why: String,
    },
}

/// What a scan found next, in path order after what it sent before: the
/// folders it couldn't read first, then its photos as they are read.
pub(crate) struct FoundSome {
    pub(super) generation: u64,
    pub(super) found: Vec<Found>,
}

/// A scan's answer, once every [`FoundSome`] of it was sent.
pub(crate) struct Scanned {
    pub(super) generation: u64,
    /// The suspected duplicate of each photo it sent, in their order; why
    /// it couldn't scan when the source can't be read.
    pub(super) result: Result<Vec<Option<Duplicate>>, String>,
}

/// The thumbnail of the photo file at `path`; `None` when it has none that
/// can be read.
pub(crate) struct Thumbnail {
    pub(super) generation: u64,
    pub(super) path: PathBuf,
    pub(super) image: Option<RgbBuffer>,
}
