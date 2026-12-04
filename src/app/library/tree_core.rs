use super::folder_selection::Click;
use crate::catalog::{Folder, FolderId, PhotoId, RootId};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
#[derive(Default)]
pub(super) struct FolderNode {
    pub(super) key: String,
    pub(super) name: String,
    /// [`Self::name`] in lowercase, which Filter Folders matches against.
    pub(super) name_lower: String,
    pub(super) path: PathBuf,
    pub(super) root: Option<RootId>,
    /// The root it is in, and its logical path there ("" for the root).
    pub(super) in_root: RootId,
    pub(super) logical: String,
    pub(super) folder: Option<FolderId>,
    pub(super) own_count: usize,
    pub(super) count: usize,
    pub(super) ids: HashSet<FolderId>,
    pub(super) children: std::collections::BTreeMap<String, FolderNode>,
}
impl FolderNode {
    pub(super) fn root(id: RootId, name: String, path: PathBuf) -> Self {
        Self {
            key: format!("root:{id}"),
            name_lower: name.to_lowercase(),
            name,
            path,
            root: Some(id),
            in_root: id,
            ..Default::default()
        }
    }
    /// Adds folder `f` to this root's tree, with the folders above it.
    /// `located` is where folders of the root are apart from it, by logical
    /// path: a folder above `f` with no catalog folder of its own is there.
    pub(super) fn insert(&mut self, f: &Folder, located: &HashMap<&str, &Path>) {
        let mut node = self;
        for component in f.relative.split('/').filter(|c| !c.is_empty()) {
            let key = format!("{}/{}", node.key, component);
            let in_root = node.in_root;
            let logical = match node.logical.as_str() {
                "" => component.to_string(),
                parent => format!("{parent}/{component}"),
            };
            let path = located
                .get(logical.as_str())
                .map_or_else(|| node.path.join(component), |p| p.to_path_buf());
            node = node
                .children
                .entry(component.into())
                .or_insert_with(|| FolderNode {
                    key,
                    name: component.into(),
                    name_lower: component.to_lowercase(),
                    path,
                    in_root,
                    logical,
                    ..Default::default()
                });
        }
        node.folder = Some(f.id);
        node.own_count += f.count;
        node.path = f.path.clone();
    }
    /// Takes the folder at logical path `logical` below this root out of
    /// its tree, with the folders in it.
    pub(super) fn detach(&mut self, logical: &str) -> Option<FolderNode> {
        let (parent, name) = logical.rsplit_once('/').unwrap_or(("", logical));
        let mut node = self;
        for component in parent.split('/').filter(|c| !c.is_empty()) {
            node = node.children.get_mut(component)?;
        }
        node.children.remove(name)
    }
    /// The photos of this folder and the folders still in its tree.
    pub(super) fn photos_in_tree(&self) -> usize {
        self.own_count
            + self
                .children
                .values()
                .map(Self::photos_in_tree)
                .sum::<usize>()
    }
    pub(super) fn finish(&mut self) {
        self.count = self.own_count;
        if let Some(id) = self.folder {
            self.ids.insert(id);
        }
        for child in self.children.values_mut() {
            child.finish();
            self.count += child.count;
            self.ids.extend(&child.ids);
        }
    }
    /// The keys of this row and the rows unfolded below it, in the order
    /// they are drawn. While the Folders panel is filtered, the rows are those
    /// `filter` shows, whatever is unfolded.
    pub(super) fn shown_rows<'a>(
        &'a self,
        expanded: &HashSet<String>,
        filter: Option<&FolderFilter>,
        rows: &mut Vec<&'a str>,
    ) {
        rows.push(&self.key);
        if FolderFilter::opens(filter, self, expanded) {
            for child in self.children.values() {
                if filter.is_none_or(|f| f.shows(&child.key)) {
                    child.shown_rows(expanded, filter, rows);
                }
            }
        }
    }
    /// Adds this row and those below it to `filter`: the folders whose names
    /// hold `needle` (lowercase), the folders in `selected`, and the rows
    /// above either. Returns whether this row is shown.
    pub(super) fn filter_into<'a>(
        &'a self,
        needle: &str,
        selected: &HashSet<&str>,
        filter: &mut FolderFilter<'a>,
    ) -> bool {
        let matches = self.name_lower.contains(needle);
        // Before the rows below, so the matches are in the order drawn.
        if matches {
            filter.matches.push(&self.key);
        }
        let mut shown = matches || selected.contains(self.key.as_str());
        for child in self.children.values() {
            shown |= child.filter_into(needle, selected, filter);
        }
        if shown {
            filter.shown.insert(&self.key);
        }
        shown
    }
    /// The keys of the rows from this one down to the row with key `key`,
    /// that row excluded; `None` if it isn't below this one.
    pub(super) fn path_to<'a>(&'a self, key: &str) -> Option<Vec<&'a str>> {
        if self.key == key {
            return Some(Vec::new());
        }
        self.children.values().find_map(|child| {
            let mut path = child.path_to(key)?;
            path.insert(0, &self.key);
            Some(path)
        })
    }
}
/// What Filter Folders shows of the Folders panel's trees: the folders whose
/// names hold the text typed, the folders chosen (shown as Lightroom keeps the
/// selection in view), and the rows above them, unfolded.
#[derive(Default)]
pub(super) struct FolderFilter<'a> {
    /// The rows shown.
    shown: HashSet<&'a str>,
    /// The rows whose names hold the text, in the order they are drawn.
    pub(super) matches: Vec<&'a str>,
}
impl FolderFilter<'_> {
    pub(super) fn shows(&self, key: &str) -> bool {
        self.shown.contains(key)
    }
    /// Whether `node`'s rows below it are drawn: while filtering, when one of
    /// them is shown, whatever the user unfolded; otherwise as unfolded.
    pub(super) fn opens(
        filter: Option<&Self>,
        node: &FolderNode,
        expanded: &HashSet<String>,
    ) -> bool {
        match filter {
            Some(filter) => node.children.values().any(|c| filter.shows(&c.key)),
            None => expanded.contains(&node.key),
        }
    }
}
pub(super) enum TreeAction {
    /// The folder's key, and how it was clicked.
    Select(String, Click),
    RelinkRoot(RootId),
    /// Locate this folder…: the folder of `root` at logical path `logical`,
    /// whether or not it has a catalog folder of its own.
    RelinkFolder {
        root: RootId,
        logical: String,
    },
    /// Remove from Catalog: the folder's name, it and its subfolders, and
    /// their photos' count.
    Remove(String, HashSet<FolderId>, usize),
    /// Export Folder as Catalog: the folder's name, it and its subfolders,
    /// and their photos' count.
    ExportCatalog(String, HashSet<FolderId>, usize),
    /// Synchronize Folder: what to synchronize, and its name.
    Synchronize(crate::catalog::folder_sync::SyncScope, String),
    /// New Folder Inside…: the folder's root, logical path, name and
    /// catalog folder, if it has one.
    NewFolder {
        root: RootId,
        parent: String,
        name: String,
        folder: Option<FolderId>,
    },
    /// Rename Folder…: the folder of `root` at logical path `logical`.
    RenameFolder {
        root: RootId,
        logical: String,
    },
    /// Move Folder…: the folder of `root` at logical path `logical`.
    MoveFolder {
        root: RootId,
        logical: String,
    },
    /// Move Folders…: several folders chosen, by root and logical path.
    MoveFolders {
        folders: Vec<(RootId, String)>,
    },
    /// Move to Trash…: the folder of `root` at logical path `logical`.
    TrashFolder {
        root: RootId,
        logical: String,
    },
    /// Remove from Catalog… for a root with nothing left in the catalog:
    /// the root and its name.
    RemoveRoot(RootId, String),
    /// The folder of `root` at logical path `from`, dropped on logical
    /// folder `to` of root `to_root` (its own, or another).
    DropFolder {
        root: RootId,
        from: String,
        to_root: RootId,
        to: String,
    },
    /// Several folders chosen, by root and logical path, dropped on
    /// logical folder `to` of root `to_root`.
    DropFolders {
        folders: Vec<(RootId, String)>,
        to_root: RootId,
        to: String,
    },
    /// Show the folder in the file manager.
    Reveal(std::path::PathBuf),
    /// Photos dropped on the folder of `root` at logical path `to`, named
    /// `name`: a catalog folder, or one with no catalog folder of its own.
    Drop {
        root: RootId,
        to: String,
        name: String,
        photos: Vec<PhotoId>,
    },
    /// Show Photos in Subfolders turned on or off.
    ShowSubfolders(bool),
}
/// The photos a row counts: its own, and its subfolders' while they're shown.
pub(super) fn shown_count(node: &FolderNode, subfolders: bool) -> usize {
    if subfolders {
        node.count
    } else {
        node.own_count
    }
}
