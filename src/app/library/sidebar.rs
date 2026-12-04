//! The Library's left panel: Catalog, Folders and Collections, and
//! the source they choose.
use super::folder_selection::{Click, FolderSelection};
use super::tree::{FolderFilter, FolderNode, TreeAction, TreeView, folder_tree_row_in};
use super::{Action, Library, collections, volumes};
use crate::app::ui::design::{Tone, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::section;
use crate::catalog::{CollectionKind, FolderId, PhotoId, RootId};
use eframe::egui::{self, Vec2};
use std::collections::{HashMap, HashSet};

/// The sidebar's trees, as the catalog's lists were when they were built.
pub(super) struct Trees {
    /// What the lists were: see [`Library::lists_key`].
    key: ListsKey,
    /// The drive each of [`Library::anchors`] was on.
    drives: Vec<crate::platform::volume::Volume>,
    /// The startup disk first, then other drives by name.
    volumes: Vec<Drive>,
    collections: std::sync::Arc<Vec<collections::CollectionNode>>,
}
/// A drive in the Folders panel: its roots' folder trees and photo count.
struct Drive {
    volume: crate::platform::volume::Volume,
    trees: Vec<FolderNode>,
    photos: usize,
}
/// What the sidebar's trees are built from: the session's structural
/// generation, which every full read changes, and the sizes of the lists the
/// edits made without one change (collection members, a removal whose read
/// failed, the Quick Collection made).
type ListsKey = (u64, usize, usize, usize, usize);

/// Filter Folders' text field.
pub(super) fn folder_filter_id() -> egui::Id {
    egui::Id::new("library-folder-filter")
}
/// Takes an Escape pressed in Filter Folders, which egui lets go of before
/// the frame's keys are read, so that it doesn't also close the Loupe, a
/// Develop tool or the whole-window mode. The text stays, as in Lightroom.
pub(crate) fn take_folder_filter_escape(ctx: &egui::Context) {
    if ctx.memory(|m| m.had_focus_last_frame(folder_filter_id())) {
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    }
}
/// The key in [`Library::expanded`] that says drive `volume` is folded away
/// in the Folders panel. A drive the system gives an id (#891) is told apart
/// from another of the same name by it.
pub(super) fn collapsed_key(volume: &crate::platform::volume::Volume) -> String {
    match &volume.id {
        Some(id) => format!("volume-collapsed:{}:{id}", volume.name),
        None => format!("volume-collapsed:{}", volume.name),
    }
}
impl Trees {
    /// The drives the Folders panel shows, in order.
    #[cfg(test)]
    pub(super) fn drives(&self) -> Vec<crate::platform::volume::Volume> {
        self.volumes.iter().map(|d| d.volume.clone()).collect()
    }
    /// Each drive the Folders panel shows, with its trees.
    #[cfg(test)]
    pub(super) fn drive_trees(&self) -> Vec<(crate::platform::volume::Volume, Vec<&FolderNode>)> {
        self.volumes
            .iter()
            .map(|d| (d.volume.clone(), d.trees.iter().collect()))
            .collect()
    }
    /// The photo count each drive shows.
    #[cfg(test)]
    pub(super) fn drive_photos(&self) -> Vec<usize> {
        self.volumes.iter().map(|d| d.photos).collect()
    }
}
impl Library {
    fn lists_key(&self) -> ListsKey {
        let members = self
            .session
            .collection_photos()
            .values()
            .map(|m| m.len())
            .sum();
        (
            self.session.generation(),
            self.session.folders().len(),
            self.session.roots().len(),
            self.session.collections().len(),
            members,
        )
    }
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
    /// folder beside its root folders where they go ([`volumes::beside_roots`]),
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
                let dir = volumes::beside_roots(&drive, &roots)?;
                Some((drive.name, dir))
            })
            .collect()
    }
    /// Where the folders of root `root` located apart from it are, by
    /// logical path.
    fn located(&self, root: RootId) -> HashMap<&str, &std::path::Path> {
        let overrides = self.session.overrides().get(&root).into_iter().flatten();
        overrides
            .map(|o| (o.relative.as_str(), o.path.as_path()))
            .collect()
    }
    /// The sidebar's trees, built again only when the lists, or the drives
    /// their roots and located folders are on, changed.
    fn sidebar_trees(&mut self) -> std::sync::Arc<Trees> {
        let key = self.lists_key();
        let anchors = self.anchors();
        let drives = self
            .volumes
            .drives(anchors.iter().map(|(.., path)| path.as_path()));
        if let Some(trees) = self
            .sidebar_trees
            .as_ref()
            .filter(|t| t.key == key && t.drives == drives)
        {
            return trees.clone();
        }
        let drive_of: HashMap<(RootId, &str), &crate::platform::volume::Volume> = anchors
            .iter()
            .zip(&drives)
            .map(|((root, logical, _), drive)| ((*root, logical.as_str()), drive))
            .collect();
        let mut volumes: std::collections::BTreeMap<
            crate::platform::volume::Volume,
            Vec<FolderNode>,
        > = Default::default();
        // Folders located on another drive than the folder above them, shown
        // under that drive after its roots, as Lightroom shows them. They
        // stay in their roots' counts and photos, as choosing a root shows.
        let mut apart: Vec<(crate::platform::volume::Volume, FolderNode)> = Vec::new();
        for (root, original, mapped) in self.session.roots() {
            let root_path = mapped.as_deref().unwrap_or(original);
            let name = std::path::Path::new(original)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let located = self.located(*root);
            let mut tree = FolderNode::root(*root, name, root_path.into());
            for f in self.session.folders().iter().filter(|f| f.root == *root) {
                tree.insert(f, &located);
            }
            tree.finish();
            let drive = |logical: &str| drive_of.get(&(*root, logical)).copied();
            // Deepest first, so a folder taken out has none of them in it.
            let mut logicals: Vec<&str> = located.keys().copied().collect();
            logicals.sort_by_key(|l| std::cmp::Reverse(l.split('/').count()));
            for logical in logicals {
                // The drive of the nearest folder above it with a location.
                let above = std::iter::successors(Some(logical), |l| {
                    (!l.is_empty()).then(|| l.rsplit_once('/').map_or("", |(p, _)| p))
                })
                .skip(1)
                .find_map(drive);
                if let (Some(own), Some(above)) = (drive(logical), above)
                    && own != above
                    && let Some(node) = tree.detach(logical)
                {
                    apart.push((own.clone(), node));
                }
            }
            if let Some(drive) = drive("") {
                volumes.entry(drive.clone()).or_default().push(tree);
            }
        }
        apart.sort_by_key(|(_, node)| node.name.to_lowercase());
        for (drive, node) in apart {
            volumes.entry(drive).or_default().push(node);
        }
        let mut volumes: Vec<_> = volumes
            .into_iter()
            .map(|(volume, trees)| Drive {
                photos: trees.iter().map(FolderNode::photos_in_tree).sum(),
                volume,
                trees,
            })
            .collect();
        volumes.sort_by_key(|d: &Drive| (d.volume.mount.is_some(), d.volume.name.to_lowercase()));
        let trees = std::sync::Arc::new(Trees {
            key,
            drives,
            volumes,
            collections: std::sync::Arc::new(collections::tree(
                self.session.collections(),
                self.session.collection_photos(),
                self.smart_counts(),
                self.target(),
            )),
        });
        self.sidebar_trees = Some(trees.clone());
        trees
    }
    /// The Collections panel's tree, for Add to Collection.
    pub(super) fn collection_tree(&mut self) -> std::sync::Arc<Vec<collections::CollectionNode>> {
        self.sidebar_trees().collections.clone()
    }
    /// The left panel's catalog, folders and collections.
    pub(crate) fn sidebar(&mut self, ui: &mut egui::Ui) -> Action {
        let mut action = Action::None;
        // The folder and collection trees built when the lists last changed.
        let trees = self.sidebar_trees();
        ui.spacing_mut().item_spacing.y = 0.;
        egui::ScrollArea::vertical()
            .id_salt("library-sources")
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(crate::app::ui::design::margin(
                        crate::app::ui::design::inset::SIDEBAR_ROWS,
                        0.,
                    ))
                    .show(ui, |ui| {
                        section(ui, "Catalog", |ui| {
                            let offline = self.session.photos().len() - self.available_count();
                            let all = self.filters.folder_scope.is_none()
                                && self.filters.collection.is_none()
                                && !self.filters.only_missing
                                && !self.filters.previous_import;
                            if source_row(ui, "All Photographs", self.session.photos().len(), all)
                                .clicked()
                            {
                                self.filters.folder_scope = None;
                                self.selected_folders.clear();
                                self.filters.collection = None;
                                self.filters.only_missing = false;
                                self.filters.previous_import = false;
                                self.filter()
                            }
                            // `+`: the target collection, B's, as Lightroom marks it.
                            let quick_target = self.target().is_none();
                            let quick = source_row(
                                ui,
                                if quick_target {
                                    "Quick Collection +"
                                } else {
                                    "Quick Collection"
                                },
                                self.quick_count(),
                                self.showing_quick(),
                            )
                            .on_hover_text(if quick_target {
                                "B adds the selected photos · ⌘B shows them"
                            } else {
                                "⌘B shows them · B adds to the target collection, marked +"
                            });
                            if quick.clicked()
                                && !crate::app::ui::widgets::context_clicked(&quick)
                                && let Err(e) = self.show_quick()
                            {
                                self.messages
                                    .warn(format!("Quick Collection unavailable: {e}"));
                            }
                            let mut quick_action = None;
                            crate::app::ui::widgets::context_menu(&quick, |ui| {
                                use crate::app::ui::widgets::menu_item;
                                crate::app::ui::widgets::menu_width(ui, 230.);
                                ui.spacing_mut().item_spacing.y = 0.;
                                for (title, key, choice) in [
                                    ("Set as Target Collection", "", QuickMenu::Target),
                                    ("Save Quick Collection…", "⌘⌥B", QuickMenu::Save),
                                    ("Clear Quick Collection", "⌘⇧B", QuickMenu::Clear),
                                ] {
                                    let checked = choice == QuickMenu::Target && quick_target;
                                    if menu_item(ui, title, key, true, checked) {
                                        quick_action = Some(choice);
                                        ui.close();
                                    }
                                }
                            });
                            match quick_action {
                                Some(QuickMenu::Target) => self.set_target(None),
                                Some(QuickMenu::Save) => self.ask_save_quick(),
                                Some(QuickMenu::Clear) => {
                                    if let Err(e) = self.clear_quick() {
                                        self.messages
                                            .fail(format!("Quick Collection not changed: {e}"));
                                    }
                                }
                                None => {}
                            }
                            let imported = self.session.previous_import().len();
                            if imported > 0
                                && source_row(
                                    ui,
                                    "Previous Import",
                                    imported,
                                    self.filters.previous_import,
                                )
                                .on_hover_text(
                                    "The photos the last Add Photo Folder or Synchronize added",
                                )
                                .clicked()
                            {
                                self.show_previous_import();
                            }
                            if offline > 0
                                && source_row(
                                    ui,
                                    "Offline Photographs",
                                    offline,
                                    self.filters.only_missing,
                                )
                                .clicked()
                            {
                                self.filters.only_missing = !self.filters.only_missing;
                                self.filter()
                            }
                        });
                        section(ui, "Folders", |ui| {
                            // Lightroom-style volume headers with an attached light.
                            let anchors =
                                self.anchors().into_iter().map(|(.., path)| path).collect();
                            self.volumes.check(ui.ctx(), anchors);
                            let online = self.volumes.snapshot().online;
                            self.volumes_checked(&online);
                            let entered =
                                !self.session.roots().is_empty() && self.folder_filter_field(ui);
                            let filter = self.folder_filter(&trees);
                            if entered
                                && let Some(first) = filter.as_ref().and_then(|f| f.matches.first())
                            {
                                self.reveal_folder(&trees, first);
                                self.click_folder(first, Click::Replace, &[first]);
                            }
                            let scroll_to = self.scroll_to_folder.take();
                            let view = TreeView {
                                filter: filter.as_ref(),
                                scroll_to: scroll_to.as_deref(),
                            };
                            // Applied once every row is drawn, for a Shift-click range.
                            let mut clicked = None;
                            let mut drawn = 0;
                            for drive in &trees.volumes {
                                let volume = &drive.volume;
                                // While filtering, only the drives with a row shown.
                                if let Some(filter) = &filter
                                    && !drive.trees.iter().any(|t| filter.shows(&t.key))
                                {
                                    continue;
                                }
                                // Room between drives, so each reads as its own group.
                                if drawn > 0 {
                                    ui.add_space(space::L);
                                }
                                drawn += 1;
                                let state = online.get(volume).copied();
                                let attached = match &volume.mount {
                                    None => Some(true),
                                    Some(_) => state.map(|s| s.0),
                                };
                                let space = state.and_then(|s| s.1);
                                let photos = drive.photos;
                                let key = collapsed_key(volume);
                                // A drive folded away still shows the rows filtering
                                // finds on it, and stays folded once the text is gone.
                                let collapsed = filter.is_none() && self.expanded.contains(&key);
                                // Folders dropped on a drive go beside its root
                                // folders, each a root of its own.
                                let roots: Vec<std::path::PathBuf> = drive
                                    .trees
                                    .iter()
                                    .filter(|t| t.root.is_some())
                                    .map(|t| t.path.clone())
                                    .collect();
                                let beside = (attached == Some(true))
                                    .then(|| volumes::beside_roots(volume, &roots))
                                    .flatten();
                                let takes = |d: &super::DraggedFolder| {
                                    beside.is_some()
                                        && d.folders.iter().all(|(_, from)| !from.is_empty())
                                };
                                let row = volumes::volume_row(
                                    ui, volume, attached, space, photos, !collapsed, &takes,
                                );
                                if let Some(dir) = &beside
                                    && let Some(dragged) =
                                        super::tree::released::<super::DraggedFolder>(&row)
                                    && takes(&dragged)
                                {
                                    self.ask(super::outbox::Request::File(
                                        super::FileRequest::MoveBeside {
                                            folders: dragged.folders.clone(),
                                            dir: dir.clone(),
                                            drive: volume.name.clone(),
                                        },
                                    ));
                                }
                                if row.clicked() && filter.is_none() {
                                    if collapsed {
                                        self.expanded.remove(&key);
                                    } else {
                                        self.expanded.insert(key);
                                    }
                                }
                                if collapsed {
                                    continue;
                                }
                                ui.add_space(space::XXS);
                                for tree in &drive.trees {
                                    if filter.as_ref().is_some_and(|f| !f.shows(&tree.key)) {
                                        continue;
                                    }
                                    match folder_tree_row_in(
                                        ui,
                                        tree,
                                        0,
                                        &mut self.expanded,
                                        &self.selected_folders,
                                        self.subfolders_shown,
                                        &view,
                                    ) {
                                        Some(TreeAction::Select(key, click)) => {
                                            clicked = Some((key, click));
                                        }
                                        Some(TreeAction::RelinkRoot(id)) => {
                                            action = Action::RelinkRoot(id)
                                        }
                                        Some(TreeAction::RelinkFolder { root, logical }) => {
                                            action = Action::RelinkFolder(root, logical)
                                        }
                                        Some(TreeAction::Synchronize(scope, name)) => {
                                            self.ask(super::outbox::Request::Sync(scope, name));
                                        }
                                        Some(TreeAction::NewFolder {
                                            root,
                                            parent,
                                            name,
                                            folder,
                                        }) => self.request_new_folder(root, parent, name, folder),
                                        Some(TreeAction::RenameFolder { root, logical }) => self
                                            .ask(super::outbox::Request::File(
                                                super::FileRequest::RenameFolder { root, logical },
                                            )),
                                        Some(TreeAction::MoveFolder { root, logical }) => {
                                            self.ask(super::outbox::Request::File(
                                                super::FileRequest::ChooseParent {
                                                    root,
                                                    from: logical,
                                                },
                                            ))
                                        }
                                        Some(TreeAction::MoveFolders { folders }) => {
                                            self.ask(super::outbox::Request::File(
                                                super::FileRequest::ChooseParents { folders },
                                            ))
                                        }
                                        Some(TreeAction::DropFolders {
                                            folders,
                                            to_root,
                                            to,
                                        }) => self.ask(super::outbox::Request::File(
                                            super::FileRequest::MoveFolders {
                                                folders,
                                                to_root,
                                                to,
                                            },
                                        )),
                                        Some(TreeAction::TrashFolder { root, logical }) => self
                                            .ask(super::outbox::Request::File(
                                                super::FileRequest::TrashFolder { root, logical },
                                            )),
                                        Some(TreeAction::RemoveRoot(root, name)) => {
                                            self.ask(super::outbox::Request::Removal(
                                                super::FolderRemoval {
                                                    catalog: self
                                                        .session
                                                        .catalog()
                                                        .location()
                                                        .clone(),
                                                    name,
                                                    folders: HashSet::new(),
                                                    photos: 0,
                                                    empty_root: Some(root),
                                                    exported: None,
                                                },
                                            ));
                                        }
                                        Some(TreeAction::DropFolder {
                                            root,
                                            from,
                                            to_root,
                                            to,
                                        }) => self.ask(super::outbox::Request::File(
                                            super::FileRequest::MoveFolder {
                                                root,
                                                from,
                                                to_root,
                                                to,
                                            },
                                        )),
                                        Some(TreeAction::Reveal(path)) => {
                                            if let Err(e) = crate::platform::reveal::reveal(&path) {
                                                self.messages.fail(format!(
                                                    "Could not show {}: {e}",
                                                    path.display()
                                                ));
                                            }
                                        }
                                        Some(TreeAction::Drop {
                                            root,
                                            to,
                                            name,
                                            photos,
                                        }) => self.request_move(photos, root, to, name),
                                        Some(TreeAction::Remove(name, folders, photos)) => self
                                            .ask(super::outbox::Request::Removal(
                                                super::FolderRemoval {
                                                    catalog: self
                                                        .session
                                                        .catalog()
                                                        .location()
                                                        .clone(),
                                                    name,
                                                    folders,
                                                    photos,
                                                    empty_root: None,
                                                    exported: None,
                                                },
                                            )),
                                        Some(TreeAction::ExportCatalog(name, folders, photos)) => {
                                            let mut ids: Vec<_> = folders.iter().copied().collect();
                                            ids.sort();
                                            self.ask(super::outbox::Request::Export(
                                                super::CatalogExportRequest {
                                                    name: name.clone(),
                                                    scope: crate::catalog::ExportScope::Folders(
                                                        ids,
                                                    ),
                                                    removal: Some(super::FolderRemoval {
                                                        catalog: self
                                                            .session
                                                            .catalog()
                                                            .location()
                                                            .clone(),
                                                        name,
                                                        folders,
                                                        photos,
                                                        empty_root: None,
                                                        exported: None,
                                                    }),
                                                },
                                            ))
                                        }
                                        Some(TreeAction::ShowSubfolders(shown)) => {
                                            self.show_subfolders(shown)
                                        }
                                        None => {}
                                    }
                                }
                            }
                            if let Some((key, click)) = clicked {
                                let rows = self.folder_rows(&trees, filter.as_ref());
                                self.click_folder(&key, click, &rows);
                            }
                            if self.session.roots().is_empty() {
                                empty_note(ui, "No folders yet");
                            } else if filter.as_ref().is_some_and(|f| f.matches.is_empty()) {
                                empty_note(ui, "No matching folders");
                            }
                            ui.add_space(space::XL);
                            if add_row(ui, "Add Folder…")
                        .on_hover_text(
                            "Add a folder of photos to this catalog. Photos stay where they are.",
                        )
                        .clicked()
                    {
                        action = Action::AddFolder;
                    }
                            if add_row(ui, "Import Photos…")
                        .on_hover_text(
                            "Copy photos from a card or folder into the library, and add them \
                             to this catalog.",
                        )
                        .clicked()
                    {
                        action = Action::ImportPhotos;
                    }
                        });
                        section(ui, "Collections", |ui| {
                            let tree = &trees.collections;
                            let mut asked = None;
                            for node in tree.iter() {
                                if let Some(row) = collections::collection_row(
                                    ui,
                                    node,
                                    0,
                                    &mut self.expanded,
                                    self.filters.collection,
                                ) {
                                    asked = Some(row);
                                }
                            }
                            if let Some(row) = collections::top_level_drop(ui) {
                                asked = Some(row);
                            }
                            if tree.is_empty() {
                                empty_note(ui, "No collections");
                            }
                            ui.add_space(space::XL);
                            if add_row(ui, "Create Collection…")
                        .on_hover_text(
                            "A collection of the photos you choose; with photos selected, of those",
                        )
                        .clicked()
                    {
                        asked = Some(collections::RowAction::Create {
                            set: false,
                            parent: None,
                        });
                    }
                            ui.add_space(space::S);
                            if add_row(ui, "Create Collection Set…")
                                .on_hover_text("A set holds collections and other sets")
                                .clicked()
                            {
                                asked = Some(collections::RowAction::Create {
                                    set: true,
                                    parent: None,
                                });
                            }
                            ui.add_space(space::S);
                            if add_row(ui, "Create Smart Collection…")
                                .on_hover_text(
                                    "A collection of the photos its rules match, kept up to date",
                                )
                                .clicked()
                            {
                                asked = Some(collections::RowAction::CreateSmart(None));
                            }
                            if let Some(row) = asked {
                                self.collection_row_action(row);
                            }
                        });
                    });
            });
        action
    }
    /// The folder rows the Folders panel shows, in the order it draws them,
    /// filtered by `filter` while Filter Folders holds text: a Shift-click's
    /// range is taken from these.
    pub(super) fn folder_rows<'a>(
        &self,
        trees: &'a Trees,
        filter: Option<&FolderFilter>,
    ) -> Vec<&'a str> {
        let mut rows = Vec::new();
        for drive in &trees.volumes {
            if filter.is_some() || !self.expanded.contains(&collapsed_key(&drive.volume)) {
                for tree in &drive.trees {
                    if filter.is_none_or(|f| f.shows(&tree.key)) {
                        tree.shown_rows(&self.expanded, filter, &mut rows);
                    }
                }
            }
        }
        rows
    }
    /// What Filter Folders shows of `trees`, or `None` while it holds no
    /// text. A folder matches when its name holds the text typed, whatever
    /// the case; unlike Lightroom, the text is one phrase, not words any of
    /// which may match.
    pub(super) fn folder_filter<'a>(&self, trees: &'a Trees) -> Option<FolderFilter<'a>> {
        let needle = self.folder_filter.trim().to_lowercase();
        if needle.is_empty() {
            return None;
        }
        let selected: HashSet<&str> = self
            .selected_folders
            .keys()
            .iter()
            .map(String::as_str)
            .collect();
        let mut filter = FolderFilter::default();
        for drive in &trees.volumes {
            for tree in &drive.trees {
                tree.filter_into(&needle, &selected, &mut filter);
            }
        }
        Some(filter)
    }
    /// Filter Folders' field. Returns whether Enter was pressed in it, which
    /// keeps it focused to refine the text.
    fn folder_filter_field(&mut self, ui: &mut egui::Ui) -> bool {
        let id = folder_filter_id();
        // The single-line field lets go of the keyboard on Enter as it is
        // drawn: it held it at the start of this frame, and Enter was this
        // frame's, not one meant for a field focused since.
        let had = ui.memory(|m| m.had_focus_last_frame(id));
        let field = crate::app::ui::widgets::search_field_with_id(
            ui,
            &mut self.folder_filter,
            "Filter Folders",
            Some(id),
        );
        ui.add_space(space::S);
        let entered = had
            && !field.has_focus()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        if entered {
            field.request_focus();
        }
        entered
    }
    /// Unfolds the rows above folder row `key` and its drive, so it stays in
    /// view once Filter Folders is cleared, and scrolls to it.
    pub(super) fn reveal_folder(&mut self, trees: &Trees, key: &str) {
        for drive in &trees.volumes {
            for tree in &drive.trees {
                if let Some(above) = tree.path_to(key) {
                    self.expanded.extend(above.into_iter().map(str::to_string));
                    self.expanded.remove(&collapsed_key(&drive.volume));
                    self.scroll_to_folder = Some(key.to_string());
                    return;
                }
            }
        }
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
        self.show_grid();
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
/// A section's note that it is empty, inset as its rows' names are.
fn empty_note(ui: &mut egui::Ui, text: &str) {
    let palette = theme::palette(ui.ctx());
    ui.add_space(space::XS);
    ui.horizontal(|ui| {
        ui.add_space(space::L);
        ui.label(
            egui::RichText::new(text)
                .size(text::SMALL)
                .color(palette.tone(Tone::FAINT)),
        );
    });
}
/// A full-width "+ label" button under a panel's list: outlined, so it reads
/// as an action rather than another row.
fn add_row(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.), egui::Sense::click());
    let hovered = response.hovered();
    ui.painter().rect(
        rect,
        6.,
        palette.tone(if hovered { Tone::FIELD } else { Tone::BAR }),
        egui::Stroke::new(
            1.,
            palette.tone(if hovered {
                Tone::PRESSED
            } else {
                Tone::OUTLINE
            }),
        ),
        egui::StrokeKind::Inside,
    );
    let color = palette.tone(if hovered { Tone::STRONG } else { Tone::SOFT });
    let text = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(text::LABEL),
        color,
    );
    // The icon and label centred together.
    let width = 13. + 6. + text.size().x;
    let left = rect.center().x - width / 2.;
    crate::app::ui::icons::paint_at(
        ui.painter(),
        crate::app::ui::icons::Icon::Add,
        egui::pos2(left + 6.5, rect.center().y),
        13.,
        color,
    );
    ui.painter().galley(
        egui::pos2(left + 19., rect.center().y - text.size().y / 2.),
        text,
        color,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
/// A Catalog panel row: name on the left, photo count right-aligned.
fn source_row(ui: &mut egui::Ui, name: &str, count: usize, active: bool) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.), egui::Sense::click());
    if active || response.hovered() {
        ui.painter().rect_filled(
            rect,
            2.,
            if active {
                palette.selected_row()
            } else {
                palette.tone(Tone::RAISED)
            },
        );
    }
    let y = rect.center().y;
    ui.painter().text(
        egui::pos2(rect.left() + 10., y),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(text::LABEL),
        palette.tone(if active { Tone::STRONG } else { Tone::SOFT }),
    );
    ui.painter().text(
        egui::pos2(rect.right() - 10., y),
        egui::Align2::RIGHT_CENTER,
        count.to_string(),
        egui::FontId::proportional(text::SMALL),
        palette.tone(Tone::FAINT),
    );
    response
}
impl Library {
    /// Does what a Collections panel row asked for.
    pub(super) fn collection_row_action(&mut self, row: collections::RowAction) {
        use collections::RowAction;
        let done = match row {
            RowAction::Select(id) => {
                self.select_collection(id);
                Ok(())
            }
            RowAction::AddPhotos(id, photos) => self.add_to_collection(id, photos),
            RowAction::Move(id, parent) => self.move_collection(id, parent),
            RowAction::Create { set, parent } => {
                self.ask_create_collection(set, parent);
                Ok(())
            }
            RowAction::Rename(id) => {
                self.ask_rename_collection(id);
                Ok(())
            }
            RowAction::Delete(id) => {
                self.ask_delete_collection(id);
                Ok(())
            }
            RowAction::EditSmart(id) => {
                self.select_collection(id);
                self.edit_smart_collection(id);
                Ok(())
            }
            RowAction::CreateSmart(parent) => {
                self.new_smart_collection();
                if let Some(editor) = &mut self.smart_editor {
                    editor.parent = parent;
                    editor.inside = parent.is_some();
                }
                Ok(())
            }
            RowAction::SetTarget(id) => {
                self.set_target(id);
                Ok(())
            }
        };
        if let Err(e) = done {
            self.messages
                .fail(format!("Collections not changed: {e:#}"));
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

/// The Quick Collection row's menu.
#[derive(Clone, Copy, PartialEq, Eq)]
enum QuickMenu {
    Target,
    Save,
    Clear,
}
