//! Moving a folder (planned in #556, into another root in #572, a root
//! into another in #586): dragged onto another folder in the Folders
//! panel, or Move Folder… in its menu, which lists where it can go. Either
//! is confirmed as moving photos is, Cancel focused; the catalog's folder
//! stays the same folder, its photos follow. Several folders chosen in the
//! panel are dragged or moved (Move Folders…) together, in one run.
use super::{State, Verb};
use crate::app::ui::design::{self, Tone, button, inset, space, text};
use crate::app::ui::widgets::vertical_scroll;
use crate::app::{Editor, ui::widgets};
use crate::catalog::file_ops::FileOp;
use crate::catalog::{CatalogLocation, RootId};
use eframe::egui;

/// Move Folder…, while where it goes is chosen (or where several go, for
/// Move Folders…). Holds nothing.
pub(super) struct ChoosingParent {
    catalog: CatalogLocation,
    /// Each folder's root and logical path ("" for a root itself).
    folders: Vec<(RootId, String)>,
    /// The window's title.
    title: String,
    filter: String,
    /// Where they go, as chosen.
    chosen: Option<Spot>,
}

/// Where Move Folder… may put folders: a folder of a root by its root and
/// logical path ("" for the root itself), or a drive's top, beside its root
/// folders, by the folder there and the drive's name.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Spot {
    Folder(RootId, String),
    Beside(std::path::PathBuf, String),
}

/// The last name of logical path `path`.
fn last(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

/// Root `root`'s name, as the Folders panel shows it: its folder's.
fn root_name(roots: &[(RootId, String, Option<String>)], root: RootId) -> String {
    roots
        .iter()
        .find(|r| r.0 == root)
        .and_then(|r| std::path::Path::new(&r.1).file_name())
        .map_or_else(
            || "Folder".to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
}

/// Root `root`'s folder's name where it is on this computer (its location,
/// else where it was added): the name a root moved into another takes
/// there, as the plan gives it.
fn located_name(roots: &[(RootId, String, Option<String>)], root: RootId) -> String {
    roots
        .iter()
        .find(|r| r.0 == root)
        .and_then(|r| std::path::Path::new(r.2.as_deref().unwrap_or(&r.1)).file_name())
        .map_or_else(
            || "Folder".to_string(),
            |n| n.to_string_lossy().into_owned(),
        )
}

/// Where Move Folder… may put `c`'s folders, as roots and logical paths
/// ("" for a root itself) with labels and where each is on this computer
/// (which tells apart two roots of one name): every root, and every folder
/// of each the Folders panel shows (those with no catalog folder of their
/// own too, such as `2025` above `2025/day2`), but where one of them is,
/// one itself and the folders in one; for a root, every other root and its
/// folders alone. Whether another root is on its drive the plan checks.
fn parent_rows(
    library: &crate::app::library::LibraryCore,
    c: &ChoosingParent,
) -> Vec<(Spot, String, std::path::PathBuf)> {
    // Whether folder `l` of root `root` can take every one of them.
    let takes = |root: RootId, l: &str| {
        c.folders.iter().all(|(from_root, from)| {
            let parent = from.rsplit_once('/').map_or("", |(p, _)| p);
            *from_root != root
                || (!from.is_empty()
                    && l != parent
                    && l != from
                    && !l.starts_with(&format!("{from}/")))
        })
    };
    let mut rows = Vec::new();
    for (root, original, location) in library.session.roots() {
        let name = root_name(library.session.roots(), *root);
        let top = std::path::PathBuf::from(location.as_deref().unwrap_or(original));
        let mut logical: Vec<String> = vec![String::new()];
        for f in library.session.folders().iter().filter(|f| f.root == *root) {
            let mut at = String::new();
            for name in f.relative.split('/').filter(|n| !n.is_empty()) {
                at = join(&at, name);
                logical.push(at.clone());
            }
        }
        logical.sort();
        logical.dedup();
        // Where each is, as the Folders panel shows it: a catalog folder
        // where it resolves (located on its own, perhaps), any other below
        // the one above it. Sorted, a folder comes after the one above it.
        let mut paths: std::collections::HashMap<String, std::path::PathBuf> = library
            .session
            .folders()
            .iter()
            .filter(|f| f.root == *root)
            .map(|f| (f.relative.clone(), f.path.clone()))
            .collect();
        paths.entry(String::new()).or_insert(top);
        for l in &logical {
            if !paths.contains_key(l) {
                let (up, name) = l.rsplit_once('/').unwrap_or(("", l));
                let path = paths.get(up).map(|p| p.join(name)).unwrap_or_default();
                paths.insert(l.clone(), path);
            }
        }
        rows.extend(logical.into_iter().filter(|l| takes(*root, l)).map(|l| {
            let label = if l.is_empty() {
                name.clone()
            } else {
                format!("{name} / {}", l.replace('/', " / "))
            };
            let path = paths.get(l.as_str()).cloned().unwrap_or_default();
            (Spot::Folder(*root, l), label, path)
        }));
    }
    rows.sort_by_key(|(_, label, _)| label.to_lowercase());
    // Each drive's top, beside its root folders, where a folder becomes a
    // root of its own: first, as the Folders panel shows drives above their
    // folders. Not for root folders, which are there already.
    if c.folders.iter().all(|(_, from)| !from.is_empty()) {
        let mut drives: Vec<(Spot, String, std::path::PathBuf)> = library
            .drives_beside()
            .into_iter()
            .map(|(drive, dir)| {
                let label = format!("{drive} (beside its root folders)");
                (Spot::Beside(dir.clone(), drive), label, dir)
            })
            .collect();
        drives.sort_by_key(|(_, label, _)| label.to_lowercase());
        drives.extend(rows);
        return drives;
    }
    rows
}

/// Logical path `parent`, then `name`.
pub(super) fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}

impl Editor {
    /// What Move Folder… offers, as roots and logical paths.
    #[cfg(test)]
    pub(super) fn parent_choices(&self) -> Vec<(RootId, String)> {
        match (&self.file_ops.state, &self.core.library) {
            (State::ChoosingParent(c), Some(library)) => parent_rows(library, c)
                .into_iter()
                .filter_map(|(at, ..)| match at {
                    Spot::Folder(root, logical) => Some((root, logical)),
                    Spot::Beside(..) => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
    /// The drives Move Folder… offers to put the folders on, beside their
    /// root folders, by name with where they go.
    #[cfg(test)]
    pub(super) fn beside_choices(&self) -> Vec<(String, std::path::PathBuf, String)> {
        match (&self.file_ops.state, &self.core.library) {
            (State::ChoosingParent(c), Some(library)) => parent_rows(library, c)
                .into_iter()
                .filter_map(|(at, label, _)| match at {
                    Spot::Beside(dir, drive) => Some((drive, dir, label)),
                    Spot::Folder(..) => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }
    /// Chooses the drive named `drive` in Move Folder… and moves the
    /// folders there, as its Move… does.
    #[cfg(test)]
    pub(super) fn choose_beside_for_tests(&mut self, drive: &str) {
        let Some((_, dir, _)) = self.beside_choices().into_iter().find(|(d, ..)| d == drive) else {
            panic!("{drive} not offered");
        };
        let State::ChoosingParent(c) = std::mem::take(&mut self.file_ops.state) else {
            return;
        };
        self.request_folders_beside(c.folders, dir, drive.to_string());
    }
    /// Where Move Folder… says its row for `root`'s logical path `at` is.
    #[cfg(test)]
    pub(super) fn parent_path(&self, root: RootId, at: &str) -> Option<std::path::PathBuf> {
        match (&self.file_ops.state, &self.core.library) {
            (State::ChoosingParent(c), Some(library)) => parent_rows(library, c)
                .into_iter()
                .find(|(spot, ..)| *spot == Spot::Folder(root, at.to_string()))
                .map(|(.., path)| path),
            _ => None,
        }
    }
    /// Move Folder…'s title, while it is open.
    #[cfg(test)]
    pub(super) fn parent_title(&self) -> Option<String> {
        match &self.file_ops.state {
            State::ChoosingParent(c) => Some(c.title.clone()),
            _ => None,
        }
    }
    /// Moves `folders`, each by its root and logical path, into logical
    /// folder `to` of `to_root` ("" for that root itself), once confirmed:
    /// one as [`Self::request_folder_move`] moves it, several in one run
    /// (a folder given twice once).
    pub(in crate::app) fn request_folders_move(
        &mut self,
        folders: Vec<(RootId, String)>,
        to_root: RootId,
        to: String,
    ) {
        let mut chosen: Vec<(RootId, String)> = Vec::new();
        for folder in folders {
            if !chosen.contains(&folder) {
                chosen.push(folder);
            }
        }
        if let [(root, from)] = chosen.as_slice() {
            return self.request_folder_move(*root, from.clone(), to_root, to);
        }
        let roots = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.roots())
            .unwrap_or_default();
        let into = match last(&to) {
            "" => root_name(roots, to_root),
            name => name.to_string(),
        };
        let op = FileOp::MoveFolders {
            folders: chosen.clone(),
            to_root,
            parent: to.clone(),
        };
        let verb = Verb::MoveFolders {
            folders: chosen,
            to_root,
            to,
            into,
            stays: Vec::new(),
            merged: Default::default(),
        };
        self.request_file_op(op, None, verb);
    }

    /// Moves `folders`, each by its root and logical path, out of their
    /// roots into folder `dir` beside the root folders of drive `drive`,
    /// each becoming a root of its own, once confirmed (a folder given twice
    /// once).
    pub(in crate::app) fn request_folders_beside(
        &mut self,
        folders: Vec<(RootId, String)>,
        dir: std::path::PathBuf,
        drive: String,
    ) {
        let mut chosen: Vec<(RootId, String)> = Vec::new();
        for folder in folders {
            if !chosen.contains(&folder) {
                chosen.push(folder);
            }
        }
        let op = FileOp::MoveFoldersBeside {
            folders: chosen.clone(),
            dir: dir.clone(),
        };
        let verb = Verb::MoveBeside {
            folders: chosen,
            dir,
            drive,
            stays: Vec::new(),
            merged: Default::default(),
        };
        self.request_file_op(op, None, verb);
    }

    /// Moves the folder of `root` at logical path `from` into logical
    /// folder `to` of `to_root` ("" for that root itself), once confirmed.
    pub(in crate::app) fn request_folder_move(
        &mut self,
        root: RootId,
        from: String,
        to_root: RootId,
        to: String,
    ) {
        let roots = self
            .core
            .library
            .as_ref()
            .map(|l| l.session.roots())
            .unwrap_or_default();
        let into = match last(&to) {
            "" => root_name(roots, to_root),
            name => name.to_string(),
        };
        // A root, named as its folder is here, joins the other root (#586).
        let (op, name, joins) = match from.as_str() {
            "" => (
                FileOp::MoveRoot {
                    root,
                    to_root,
                    parent: to.clone(),
                },
                located_name(roots, root),
                Some(root_name(roots, to_root)),
            ),
            from => (
                FileOp::MoveFolder {
                    root,
                    folder: from.to_string(),
                    to_root,
                    parent: to.clone(),
                },
                last(from).to_string(),
                None,
            ),
        };
        let verb = Verb::MoveFolder {
            root,
            to_root,
            to: join(&to, &name),
            from,
            name,
            into,
            joins,
            merged: Default::default(),
        };
        self.request_file_op(op, None, verb);
    }

    /// Move Folder… for the folder of `root` at logical path `from`: asks
    /// where it goes.
    pub(in crate::app) fn choose_parent_for(&mut self, root: RootId, from: String) {
        self.choose_parents_for(vec![(root, from)]);
    }

    /// Move Folder… for `folders`, each by its root and logical path (Move
    /// Folders… for several): asks where they go.
    pub(in crate::app) fn choose_parents_for(&mut self, folders: Vec<(RootId, String)>) {
        if self.core.activity.is_busy() || !matches!(self.file_ops.state, State::Idle) {
            self.core.messages.warn("Finish what is running first");
            return;
        }
        let Some((catalog, title)) = self.core.library.as_ref().map(|l| {
            let title = match folders.as_slice() {
                [(root, from)] => {
                    let name = match last(from) {
                        "" => located_name(l.session.roots(), *root),
                        name => name.to_string(),
                    };
                    format!("Move Folder “{name}”")
                }
                several => format!("Move {} Folders", several.len()),
            };
            (l.session.catalog().location().clone(), title)
        }) else {
            return;
        };
        if folders.is_empty() {
            return;
        }
        self.file_ops.state = State::ChoosingParent(Box::new(ChoosingParent {
            catalog,
            folders,
            title,
            filter: String::new(),
            chosen: None,
        }));
    }

    /// Move Folder…'s window: the roots and their folders it can go into,
    /// filtered by name.
    pub(super) fn choose_parent_window(&mut self, ctx: &egui::Context) {
        let (State::ChoosingParent(c), Some(library)) =
            (&mut self.file_ops.state, &self.core.library)
        else {
            self.file_ops.state = State::Idle;
            return;
        };
        if library.session.catalog().location() != &c.catalog {
            self.file_ops.state = State::Idle;
            return;
        }
        let palette = crate::app::ui::theme::palette(ctx);
        let mut rows = parent_rows(library, c);
        let filter = c.filter.to_lowercase();
        rows.retain(|(_, label, _)| label.to_lowercase().contains(&filter));
        let mut go = None;
        let mut cancel = false;
        let response = egui::Modal::new(egui::Id::new("move-folder"))
            .frame(widgets::modal_frame(&palette).inner_margin(design::margin_same(inset::DIALOG)))
            .show(ctx, |ui| {
                ui.set_width(460.);
                crate::app::ui::widgets::name_dialog(ui, &c.title);
                ui.label(
                    egui::RichText::new(&c.title)
                        .size(text::TITLE)
                        .color(palette.tone(Tone::STRONG)),
                );
                ui.add_space(space::M);
                ui.add(
                    egui::TextEdit::singleline(&mut c.filter)
                        .hint_text("Filter folders")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(space::S);
                vertical_scroll()
                    .max_height(320.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (at, label, path) in &rows {
                            let row = ui
                                .selectable_label(c.chosen.as_ref() == Some(at), label)
                                .on_hover_text(path.display().to_string());
                            if row.clicked() {
                                c.chosen = Some(at.clone());
                            }
                            if row.double_clicked() {
                                go = Some(at.clone());
                            }
                        }
                        if rows.is_empty() {
                            ui.label(
                                egui::RichText::new("No folder is named so.")
                                    .size(text::LABEL)
                                    .color(palette.tone(Tone::MUTED)),
                            );
                        }
                    });
                ui.add_space(space::XS);
                ui.label(
                    egui::RichText::new(
                        match c.folders.len() {
                            1 => "To another drive, a folder is copied, checked, and then put in the Trash.",
                            _ => "To another drive, each folder is copied, checked, and then put in the Trash.",
                        },
                    )
                    .size(text::LABEL)
                    .color(palette.tone(Tone::MUTED)),
                );
                ui.add_space(space::XL);
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = button::DIALOG;
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    let chosen = c
                        .chosen
                        .clone()
                        .filter(|chosen| rows.iter().any(|(r, ..)| r == chosen));
                    let clicked = ui
                        .add_enabled_ui(chosen.is_some(), |ui| widgets::primary_button(ui, "Move…"))
                        .inner
                        .clicked();
                    if clicked {
                        go = chosen;
                    }
                });
            });
        if cancel || response.should_close() {
            self.file_ops.state = State::Idle;
            return;
        }
        if let Some(spot) = go {
            let State::ChoosingParent(c) = std::mem::take(&mut self.file_ops.state) else {
                return;
            };
            match spot {
                Spot::Folder(to_root, to) => self.request_folders_move(c.folders, to_root, to),
                Spot::Beside(dir, drive) => self.request_folders_beside(c.folders, dir, drive),
            }
        }
    }
}
