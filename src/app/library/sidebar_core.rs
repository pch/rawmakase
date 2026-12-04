//! Headless folder and collection source selection for the Library.
use super::core::LibraryCore;
use super::folder_selection::{Click, FolderSelection};
use super::tree_core::FolderNode;
use crate::catalog::{CollectionKind, FolderId, PhotoId, RootId};
use std::collections::{HashMap, HashSet};

impl LibraryCore {
    /// Where the Folders panel's trees start on this computer: each root
    /// (logical path ""), then each folder located apart from its root.
    pub(super) fn anchors(&self) -> Vec<(RootId, String, std::path::PathBuf)> {
        let roots = self.session.roots().iter().map(|(id, original, mapped)| {
            let path = mapped.as_deref().unwrap_or(original);
            (*id, String::new(), path.into())
        });
        let folders = self.session.roots().iter().flat_map(|(id, ..)| {
            let overrides = self.session.overrides().get(id).into_iter().flatten();
            overrides.map(|o| (*id, o.relative.clone(), o.path.clone()))
        });
        roots.chain(folders).collect()
    }
    /// The attached drives folders can be moved onto, each by name with the
    /// folder beside its root folders where they go ([`super::volumes_core::beside_roots`]),
    /// as the Folders panel shows the drives.
    pub(in crate::app) fn drives_beside(&self) -> Vec<(String, std::path::PathBuf)> {
        let roots: Vec<std::path::PathBuf> = self
            .anchors()
            .into_iter()
            .filter(|(_, logical, _)| logical.is_empty())
            .map(|(.., path)| path)
            .collect();
        let drives = self.volumes.drives(roots.iter().map(|p| p.as_path()));
        let online = self.volumes.snapshot().online;
        let mut by_drive: Vec<(crate::platform::volume::Volume, Vec<std::path::PathBuf>)> =
            Vec::new();
        for (drive, root) in drives.into_iter().zip(roots) {
            match by_drive.iter_mut().find(|(d, _)| *d == drive) {
                Some((_, roots)) => roots.push(root),
                None => by_drive.push((drive, vec![root])),
            }
        }
        by_drive
            .into_iter()
            .filter(|(drive, _)| drive.mount.is_none() || online.get(drive).is_some_and(|s| s.0))
            .filter_map(|(drive, roots)| {
                let dir = super::volumes_core::beside_roots(&drive, &roots)?;
                Some((drive.name, dir))
            })
            .collect()
    }
    /// Shows Previous Import: the photos the last import added.
    pub(in crate::app) fn show_previous_import(&mut self) {
        self.filters.previous_import = true;
        self.filters.members = self.session.previous_import().clone();
        self.filters.collection = None;
        self.filters.folder_scope = None;
        self.filters.only_missing = false;
        self.selected_folders.clear();
        self.offer_previous_import = false;
        self.filter();
    }
    /// Shows collection `id`'s photos, or for a set the photos of every
    /// collection in it; the filter bar still applies.
    pub(in crate::app) fn select_collection(&mut self, id: crate::catalog::CollectionId) {
        self.collection_sort(id);
        self.filters.previous_import = false;
        self.filters.collection = Some(id);
        self.filters.members = self.source_members(id);
        self.filters.folder_scope = None;
        self.filters.only_missing = false;
        self.selected_folders.clear();
        self.filter();
    }
    /// A plain click on the folder with tree key `key`, as the Folders
    /// panel gives it.
    #[cfg(test)]
    pub(in crate::app) fn click_folder_for_tests(&mut self, key: &str) {
        self.click_folder(key, Click::Replace, &[key]);
    }
    /// Shows the folders chosen by clicking `key` in the Folders panel;
    /// `rows` are the folder rows shown, in order.
    pub(super) fn click_folder(&mut self, key: &str, click: Click, rows: &[&str]) {
        self.selected_folders.click(key, click, rows);
        self.filters.folder_scope = self.folders_scope(&self.selected_folders);
        self.filters.collection = None;
        self.filters.previous_import = false;
        self.filter();
    }

    /// Focus the import's resolved source after restoring the Library layout.
    pub(in crate::app) fn show_added_folders(&mut self, keys: &[String]) {
        if keys.is_empty() {
            return;
        }
        self.selected_folders.clear();
        for key in keys {
            self.selected_folders.click(key, Click::Toggle, &[]);
            let mut parent = key.as_str();
            while let Some((above, _)) = parent.rsplit_once('/') {
                self.expanded.insert(above.to_owned());
                parent = above;
            }
        }
        self.filters.clear_bar();
        self.filters.only_missing = false;
        self.filters.collection = None;
        self.filters.previous_import = false;
        self.filters.folder_scope = self.folders_scope(&self.selected_folders);
        self.filter();
        self.show_grid_view();
    }

    /// The source shown: a folder tree key ("" is All Photographs) or
    /// `collection:<id>`. Of several folders, the one the others were chosen
    /// from: the session keeps one.
    pub(in crate::app) fn source_key(&self) -> String {
        match self.filters.collection {
            Some(id) => format!("collection:{id}"),
            None => self.selected_folders.anchor().to_string(),
        }
    }
    /// Whether a folder shows the photos in its subfolders too (Show Photos
    /// in Subfolders), as it does unless turned off.
    #[cfg(test)]
    pub(in crate::app) fn subfolders_shown(&self) -> bool {
        self.subfolders_shown
    }
    /// Turns Show Photos in Subfolders on or off; the folders shown follow.
    pub(in crate::app) fn show_subfolders(&mut self, shown: bool) {
        if shown == self.subfolders_shown {
            return;
        }
        self.subfolders_shown = shown;
        if !self.selected_folders.is_empty() {
            self.filters.folder_scope = self.folders_scope(&self.selected_folders);
            self.filter();
        }
    }
    /// The folders a folder key covers now: the folder, and its subfolders
    /// while they're shown. None for a key that names no folder in the
    /// catalog, Some of none for a folder of folders shown alone.
    pub(super) fn folder_scope(&self, key: &str) -> Option<HashSet<FolderId>> {
        self.folder_ids(key, self.subfolders_shown)
    }
    /// [`Self::folder_scope`], with `subfolders` or without.
    pub(super) fn folder_ids(&self, key: &str, subfolders: bool) -> Option<HashSet<FolderId>> {
        let rest = key.strip_prefix("root:")?;
        let (root, relative) = rest.split_once('/').unwrap_or((rest, ""));
        let root = root.parse::<i64>().ok().map(RootId)?;
        let below = format!("{relative}/");
        let within: Vec<(FolderId, bool)> = self
            .session
            .folders()
            .iter()
            .filter(|f| f.root == root)
            .filter_map(|f| {
                let path = f.relative.trim_end_matches('/');
                let own = path == relative;
                (own || relative.is_empty() || path.starts_with(&below)).then_some((f.id, own))
            })
            .collect();
        (!within.is_empty()).then(|| {
            within
                .into_iter()
                .filter(|(_, own)| subfolders || *own)
                .map(|(id, _)| id)
                .collect()
        })
    }
    /// The folders several folder keys cover now; none for none chosen (All
    /// Photographs). A chosen folder no longer in the catalog adds none.
    pub(super) fn folders_scope(&self, folders: &FolderSelection) -> Option<HashSet<FolderId>> {
        (!folders.is_empty()).then(|| {
            folders
                .keys()
                .iter()
                .filter_map(|key| self.folder_scope(key))
                .flatten()
                .collect()
        })
    }
    /// The folders `folders` cover now, if any of them is still in the
    /// catalog; what was shown stays shown while none is.
    pub(super) fn current_scope(&self, folders: &FolderSelection) -> Option<HashSet<FolderId>> {
        let mut named = false;
        let mut ids = HashSet::new();
        for key in folders.keys() {
            if let Some(scope) = self.folder_scope(key) {
                named = true;
                ids.extend(scope);
            }
        }
        named.then_some(ids)
    }
    /// Shows the folder or collection saved with [`Self::source_key`] again,
    /// as they are shown when chosen, and selects `photo` if it is in it.
    pub(in crate::app) fn restore_source(&mut self, key: &str, photo: Option<PhotoId>) {
        if let Some(id) = key
            .strip_prefix("collection:")
            .and_then(|id| id.parse::<i64>().ok())
            .map(crate::catalog::CollectionId)
            && self.session.collections().iter().any(|c| {
                c.id == id
                    && (matches!(
                        c.kind,
                        CollectionKind::Collection | CollectionKind::Smart | CollectionKind::Set
                    ) || self.quick() == Some(id))
            })
        {
            self.select_collection(id);
        }
        if let Some(rest) = key.strip_prefix("root:") {
            let (root, relative) = rest.split_once('/').unwrap_or((rest, ""));
            if let Some(root) = root.parse::<i64>().ok().map(RootId)
                && let Some(ids) = self.folder_scope(key)
            {
                self.selected_folders = FolderSelection::one(key);
                self.filters.folder_scope = Some(ids);
                self.filters.collection = None;
                // Unfold the path down to the folder.
                let mut open = format!("root:{root}");
                self.expanded.insert(open.clone());
                for part in relative.split('/').filter(|p| !p.is_empty()) {
                    open = format!("{open}/{part}");
                    self.expanded.insert(open.clone());
                }
            }
        }
        self.filter();
        if let Some(id) = photo
            && self
                .visible
                .iter()
                .any(|i| self.session.photos()[*i].id == id)
        {
            self.select(Some(id));
        }
    }
    /// The selected source's name, as Lightroom shows it above the filmstrip.
    pub(in crate::app) fn source_name(&self) -> String {
        if self.filters.previous_import {
            return "Previous Import".into();
        }
        if let Some(id) = self.filters.collection {
            return self
                .session
                .collections()
                .iter()
                .find(|c| c.id == id)
                .map_or_else(
                    || "Collection".into(),
                    |c| {
                        if c.name == crate::catalog::QUICK_COLLECTION {
                            "Quick Collection".into()
                        } else {
                            c.name.clone()
                        }
                    },
                );
        }
        let selected = match self.selected_folders.keys() {
            [] => return "All Photographs".into(),
            [key] => key,
            keys => return format!("{} folders", keys.len()),
        };
        match selected.rsplit_once('/') {
            Some((_, name)) => name.into(),
            None => self
                .session
                .roots()
                .iter()
                .find(|(id, _, _)| format!("root:{id}") == *selected)
                .and_then(|(_, original, _)| {
                    std::path::Path::new(original)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                })
                .unwrap_or_default(),
        }
    }
}

/// Resolve imported source rows on the import worker, where filesystem
/// access (including mapped symlinks and network volumes) may block.
pub(in crate::app) fn added_folder_keys_of(
    session: &crate::catalog_session::CatalogSession,
    paths: &[std::path::PathBuf],
) -> Vec<String> {
    fn collect(node: &FolderNode, paths: &[std::path::PathBuf], keys: &mut Vec<String>) {
        let location = node
            .path
            .canonicalize()
            .unwrap_or_else(|_| node.path.clone());
        if paths.iter().any(|path| location.starts_with(path)) {
            keys.push(node.key.clone());
            // The chosen tree row already includes all its logical descendants.
            return;
        }
        for child in node.children.values() {
            collect(child, paths, keys);
        }
    }
    let mut keys = Vec::new();
    for (root, original, mapped) in session.roots() {
        let path = std::path::PathBuf::from(mapped.as_deref().unwrap_or(original));
        let mut node = FolderNode::root(*root, String::new(), path);
        let located: HashMap<&str, &std::path::Path> = session
            .overrides()
            .get(root)
            .into_iter()
            .flatten()
            .map(|o| (o.relative.as_str(), o.path.as_path()))
            .collect();
        for folder in session.folders().iter().filter(|f| f.root == *root) {
            node.insert(folder, &located);
        }
        // Actual tree locations respect folder overrides; physical path depth
        // cannot tell us the logical parent of a relocated folder.
        collect(&node, paths, &mut keys);
    }
    keys.sort();
    keys.dedup();
    keys
}
