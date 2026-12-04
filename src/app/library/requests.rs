//! Window-free Library action and request payloads queued for the editor.
use crate::catalog::{FolderId, PhotoId, RootId};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Action {
    None,
    Develop(PhotoId),
    RelinkRoot(RootId),
    /// The folder of a root at a logical path.
    RelinkFolder(RootId, String),
    AddFolder,
    /// Import Photos…: copies from a card or folder.
    ImportPhotos,
    /// The backdrop chosen from the Loupe's menu, for the editor to keep.
    Backdrop(crate::app::view::backdrop_choice::Backdrop),
}
impl Action {
    /// Combines the actions of panels drawn in turn: a later panel's action
    /// replaces an earlier one, and none keeps it.
    pub(crate) fn then(&mut self, later: Action) {
        if later != Action::None {
            *self = later;
        }
    }
}

/// A folder of the Folders panel, with its subfolders, to remove from the
/// catalog.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FolderRemoval {
    /// The catalog it was chosen in; its folder ids name nothing elsewhere.
    pub(crate) catalog: crate::catalog::CatalogLocation,
    pub(crate) name: String,
    pub(crate) folders: HashSet<FolderId>,
    /// Photos in it and its subfolders, as the panel counts them.
    pub(crate) photos: usize,
    /// A root with no folder left in the catalog, removed on its own.
    pub(crate) empty_root: Option<RootId>,
    /// The folders as Export as Catalog wrote them: removed only while they
    /// are still that.
    pub(crate) exported: Option<crate::catalog::ExportedFolders>,
}

/// Export as Catalog chosen in the Folders panel or a photo's menu, for the
/// editor to run.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CatalogExportRequest {
    /// What to name the new catalog, unless the user names it otherwise.
    pub(crate) name: String,
    pub(crate) scope: crate::catalog::ExportScope,
    /// For a folder, removing it from the catalog, to offer once it is
    /// exported.
    pub(crate) removal: Option<FolderRemoval>,
}

/// Lightroom's virtual copy commands, carried out by the editor so the open
/// edit is saved first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum CopyAction {
    Create(PhotoId),
    SetMaster(PhotoId),
    /// Asks first, as Lightroom does.
    Remove(PhotoId),
}

/// What a delete key does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum DeleteKey {
    /// Move to Trash, or Remove from Catalog.
    Delete,
    /// Remove from Catalog.
    Remove,
    DeleteRejected,
    /// Move to Trash.
    Trash,
}

/// A file operation the Library asked for, for the editor to plan and
/// confirm.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FileRequest {
    /// Remove from Catalog.
    Remove(Vec<PhotoId>),
    /// Delete: Move to Trash, or Remove from Catalog.
    Delete(Vec<PhotoId>),
    /// Move to Trash alone.
    Trash(Vec<PhotoId>),
    /// Delete Rejected Photos, of the source shown.
    DeleteRejected,
    /// Rename Photo… (one) or Rename Photos… (several).
    Rename(Vec<PhotoId>),
    /// Move Folder…: where the folder of `root` at logical path `from`
    /// goes is to be chosen.
    ChooseParent {
        root: crate::catalog::RootId,
        from: String,
    },
    /// Moves the folder of `root` at logical path `from` into logical
    /// folder `to` of `to_root` (a drop).
    MoveFolder {
        root: crate::catalog::RootId,
        from: String,
        to_root: crate::catalog::RootId,
        to: String,
    },
    /// Move Folders…: where several folders, by root and logical path, go
    /// is to be chosen.
    ChooseParents {
        folders: Vec<(crate::catalog::RootId, String)>,
    },
    /// Moves several folders, by root and logical path, into logical
    /// folder `to` of `to_root` (a drop).
    MoveFolders {
        folders: Vec<(crate::catalog::RootId, String)>,
        to_root: crate::catalog::RootId,
        to: String,
    },
    /// Moves folders, by root and logical path, out of their roots into
    /// folder `dir` beside the root folders of drive `drive`, each a root of
    /// its own (dropped on the drive's row).
    MoveBeside {
        folders: Vec<(crate::catalog::RootId, String)>,
        dir: std::path::PathBuf,
        drive: String,
    },
    /// Rename Folder… for the folder of `root` at logical path `logical`.
    RenameFolder {
        root: crate::catalog::RootId,
        logical: String,
    },
    /// Move to Trash… for the folder of `root` at logical path `logical`.
    TrashFolder {
        root: crate::catalog::RootId,
        logical: String,
    },
    /// Move photos into the folder of `root` at logical path `to`, named
    /// `name` (a drop on it).
    Move {
        photos: Vec<PhotoId>,
        root: RootId,
        to: String,
        name: String,
    },
    /// Move to Folder…: photos to move, once a folder is chosen.
    ChooseFolder(Vec<PhotoId>),
    /// New Folder Inside… logical folder `parent` of `root`, named `name`;
    /// the selection, and whether it is all in that folder.
    NewFolder {
        root: crate::catalog::RootId,
        parent: String,
        name: String,
        photos: Vec<PhotoId>,
        inside: bool,
    },
}

/// The thumbnail menu's preview commands, for the photos chosen.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PreviewsRequest {
    Build(Vec<PhotoId>, crate::catalog::preview_cache::PreviewKind),
    Discard(
        Vec<PhotoId>,
        Vec<crate::catalog::preview_cache::PreviewKind>,
    ),
    /// Build Editable Previews.
    BuildEditable(Vec<PhotoId>),
    /// Discard Editable Previews.
    DiscardEditable(Vec<PhotoId>),
}
