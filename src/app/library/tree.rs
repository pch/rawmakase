use super::folder_selection::{Click, FolderSelection};
pub(super) use super::tree_core::{FolderFilter, FolderNode, TreeAction, shown_count};
use crate::app::ui::design::{Tone, radius, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::catalog::RootId;
use eframe::egui::{self, Vec2};
use std::collections::HashSet;

/// What of type `P` was dropped on `response` this frame. egui's own
/// `dnd_release_payload` takes whatever is dragged, of any type, so a row
/// asking for photos would lose a folder dropped on it.
pub(super) fn released<P: std::any::Any + Send + Sync>(
    response: &egui::Response,
) -> Option<std::sync::Arc<P>> {
    egui::DragAndDrop::has_payload_of_type::<P>(&response.ctx)
        .then(|| response.dnd_release_payload::<P>())
        .flatten()
}
/// A dragged folder's or collection's icon and name, following the pointer.
pub(super) fn dragged_chip(ui: &egui::Ui, name: &str, icon: Icon) {
    let Some(pos) = ui.ctx().pointer_latest_pos() else {
        return;
    };
    let palette = theme::palette(ui.ctx());
    let layer = egui::LayerId::new(egui::Order::Tooltip, ui.id().with("dragged-folder"));
    let painter = ui.ctx().layer_painter(layer);
    let text = painter.layout_no_wrap(
        name.to_string(),
        egui::FontId::proportional(text::LABEL),
        palette.tone(Tone::STRONG),
    );
    let chip =
        egui::Rect::from_min_size(pos + Vec2::splat(10.), Vec2::new(text.size().x + 34., 22.));
    painter.rect_filled(chip, radius::CONTROL, palette.selected_row());
    painter.rect_stroke(
        chip.shrink(0.5),
        4.,
        egui::Stroke::new(1., palette.selected_marker()),
        egui::StrokeKind::Inside,
    );
    icons::paint_at(
        &painter,
        icon,
        egui::pos2(chip.left() + 14., chip.center().y),
        13.,
        palette.tone(Tone::SOFT),
    );
    painter.galley(
        egui::pos2(chip.left() + 26., chip.center().y - text.size().y / 2.),
        text,
        palette.tone(Tone::STRONG),
    );
}
/// The folders a drag of `node`'s row, or Move Folder… in its menu, takes:
/// every folder chosen when it is one of several, sorted by root and
/// logical path; else its own.
fn chosen_with(node: &FolderNode, selected: &FolderSelection) -> Vec<(RootId, String)> {
    if selected.keys().len() < 2 || !selected.contains(&node.key) {
        return vec![(node.in_root, node.logical.clone())];
    }
    let mut folders: Vec<(RootId, String)> = selected
        .keys()
        .iter()
        .filter_map(|key| super::folder_selection::parse_key(key))
        .collect();
    folders.sort();
    folders
}
/// [`folder_tree_row_in`] unfiltered, with nothing to scroll to.
#[cfg(test)]
pub(super) fn folder_tree_row(
    ui: &mut egui::Ui,
    node: &FolderNode,
    depth: usize,
    expanded: &mut HashSet<String>,
    selected: &FolderSelection,
    subfolders: bool,
) -> Option<TreeAction> {
    let view = TreeView::default();
    folder_tree_row_in(ui, node, depth, expanded, selected, subfolders, &view)
}
/// How the Folders panel draws its rows beyond what is unfolded.
#[derive(Default)]
pub(super) struct TreeView<'a> {
    /// Filter Folders' rows, while it holds text.
    pub(super) filter: Option<&'a FolderFilter<'a>>,
    /// The row to scroll into view, by key.
    pub(super) scroll_to: Option<&'a str>,
}
/// One row of the Folders panel and those unfolded below it, filtered and
/// scrolled as `view` says, with its menu and drops; returns what was asked
/// of it.
pub(super) fn folder_tree_row_in(
    ui: &mut egui::Ui,
    node: &FolderNode,
    depth: usize,
    expanded: &mut HashSet<String>,
    selected: &FolderSelection,
    subfolders: bool,
    view: &TreeView,
) -> Option<TreeAction> {
    let palette = theme::palette(ui.ctx());
    use egui::{Align2, FontId, Pos2, Rect, Sense};
    // Any folder but a root can be renamed, put in the Trash or dragged
    // onto another folder of its root, one with no catalog folder of its
    // own (only folders below) too; a root, only dragged onto a folder of
    // another root, or that root (#586).
    let movable = node.root.is_none();
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 22.),
        Sense::click_and_drag(),
    );
    // A row among several chosen drags and moves them all, as in
    // Lightroom; any other row, its folder alone.
    let group = chosen_with(node, selected);
    // Named from what is dragged: a row's id is its place in the panel.
    if let Some(dragged) = super::grid::drag_once(&response, || super::DraggedFolder {
        name: match group.len() {
            1 => node.name.clone(),
            n => format!("{n} folders"),
        },
        folders: group.clone(),
    }) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        dragged_chip(ui, &dragged.name, Icon::Folder);
    }
    let painter = ui.painter();
    if view.scroll_to == Some(node.key.as_str()) {
        response.scroll_to_me(Some(egui::Align::Center));
    }
    let active = selected.contains(&node.key);
    let open = FolderFilter::opens(view.filter, node, expanded);
    // While filtering, the rows shown are unfolded whatever the user
    // unfolded, which a click on a chevron leaves as it was.
    let folds = view.filter.is_none() && !node.children.is_empty();
    // Not where one is already, nor one itself or a folder in one; any
    // folder of another root (whose drive the plan checks). A root, only
    // those.
    let takes = |d: &super::DraggedFolder| {
        d.folders.iter().all(|(root, from)| {
            *root != node.in_root
                || (!from.is_empty()
                    && node.logical != *from
                    && !node.logical.starts_with(&format!("{from}/"))
                    && node.logical != from.rsplit_once('/').map_or("", |(p, _)| p))
        })
    };
    // Photos dragged over any folder can be dropped on it, and a folder
    // over any folder that takes it.
    let dropping = response
        .dnd_hover_payload::<super::DraggedPhotos>()
        .is_some()
        || response
            .dnd_hover_payload::<super::DraggedFolder>()
            .is_some_and(|d| takes(&d));
    if dropping {
        painter.rect_filled(rect, radius::CONTROL, palette.selected_row());
        painter.rect_stroke(
            rect.shrink(0.5),
            3.,
            egui::Stroke::new(1., palette.selected_marker()),
            egui::StrokeKind::Inside,
        );
    } else if active || response.hovered() {
        painter.rect_filled(
            rect,
            3.,
            if active {
                palette.selected_row()
            } else {
                palette.tone(Tone::RAISED)
            },
        );
    }
    if active {
        painter.rect_filled(
            Rect::from_min_size(rect.min, Vec2::new(2., rect.height())),
            0.,
            palette.selected_marker(),
        );
    }
    let indent = depth.min(12) as f32 * 14.;
    // The chevron in the gutter, starting at the Catalog rows' 10 px inset
    // under a drive's dot; the folder icon under the drive's name.
    let x = rect.left() + indent + 12.;
    let y = rect.center().y;
    if folds || open {
        let chevron = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        icons::paint_at(
            painter,
            chevron,
            Pos2::new(x, y),
            11.,
            palette.tone(Tone::SECONDARY),
        );
    }
    icons::paint_at(
        painter,
        Icon::Folder,
        Pos2::new(x + 13., y),
        13.,
        palette.tone(Tone::MUTED),
    );
    let label_rect = Rect::from_min_max(
        Pos2::new(x + 26., rect.top()),
        Pos2::new(rect.right() - 44., rect.bottom()),
    );
    let text = egui::WidgetText::from(node.name.clone()).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        label_rect.width().max(1.),
        FontId::proportional(text::LABEL),
    );
    painter.galley(
        Pos2::new(label_rect.left(), y - text.size().y / 2.),
        text,
        palette.tone(if active { Tone::STRONG } else { Tone::SOFT }),
    );
    painter.text(
        Pos2::new(rect.right() - 10., y),
        Align2::RIGHT_CENTER,
        shown_count(node, subfolders).to_string(),
        FontId::proportional(text::MICRO),
        palette.tone(Tone::FAINT),
    );
    let relink = || {
        node.root
            .map(TreeAction::RelinkRoot)
            .unwrap_or_else(|| TreeAction::RelinkFolder {
                root: node.in_root,
                logical: node.logical.clone(),
            })
    };
    let mut action = None;
    // Photos are dragged only once the pointer went far enough (see
    // `grid::drag_payload`).
    if let Some(dragged) = released::<super::DraggedPhotos>(&response) {
        action = Some(TreeAction::Drop {
            root: node.in_root,
            to: node.logical.clone(),
            name: node.name.clone(),
            photos: dragged.0.clone(),
        });
    }
    if let Some(dragged) = released::<super::DraggedFolder>(&response)
        && takes(&dragged)
    {
        action = Some(match dragged.folders.as_slice() {
            [(root, from)] => TreeAction::DropFolder {
                root: *root,
                from: from.clone(),
                to_root: node.in_root,
                to: node.logical.clone(),
            },
            folders => TreeAction::DropFolders {
                folders: folders.to_vec(),
                to_root: node.in_root,
                to: node.logical.clone(),
            },
        });
    }
    if response.clicked() && !crate::app::ui::widgets::context_clicked(&response) {
        let pointer = response.interact_pointer_pos().unwrap_or(rect.center());
        if folds && pointer.x < x + 6. {
            if open {
                expanded.remove(&node.key);
            } else {
                expanded.insert(node.key.clone());
            }
        } else {
            let click = Click::of(crate::app::shell::frame_keys::mods_from_egui(
                ui.input(|i| i.modifiers),
            ));
            action = Some(TreeAction::Select(node.key.clone(), click));
        }
    }
    crate::app::ui::widgets::context_menu(&response, |ui| {
        use crate::app::ui::widgets::{menu_item, menu_separator};
        crate::app::ui::widgets::menu_width(ui, 210.);
        ui.spacing_mut().item_spacing.y = 0.;
        if menu_item(
            ui,
            if node.root.is_some() {
                "Locate root folder…"
            } else {
                "Locate this folder…"
            },
            "",
            true,
            false,
        ) {
            action = Some(relink());
            ui.close();
        }
        let scope = match (node.root, node.folder) {
            (Some(root), _) => Some(crate::catalog::folder_sync::SyncScope::Root(root)),
            (None, Some(folder)) => Some(crate::catalog::folder_sync::SyncScope::Folder(folder)),
            _ => None,
        };
        if let Some(scope) = scope
            && menu_item(ui, "Synchronize Folder…", "", true, false)
        {
            action = Some(TreeAction::Synchronize(scope, node.name.clone()));
            ui.close();
        }
        menu_separator(ui);
        if menu_item(ui, "New Folder Inside…", "", true, false) {
            action = Some(TreeAction::NewFolder {
                root: node.in_root,
                parent: node.logical.clone(),
                name: node.name.clone(),
                folder: node.folder,
            });
            ui.close();
        }
        // A root is renamed in Finder, then located again.
        if movable && menu_item(ui, "Rename Folder…", "", true, false) {
            action = Some(TreeAction::RenameFolder {
                root: node.in_root,
                logical: node.logical.clone(),
            });
            ui.close();
        }
        // A root, into a folder of another root (#586).
        if group.len() == 1 && menu_item(ui, "Move Folder…", "", true, false) {
            action = Some(TreeAction::MoveFolder {
                root: node.in_root,
                logical: node.logical.clone(),
            });
            ui.close();
        }
        if group.len() > 1
            && menu_item(
                ui,
                &format!("Move {} Folders…", group.len()),
                "",
                true,
                false,
            )
        {
            action = Some(TreeAction::MoveFolders {
                folders: group.clone(),
            });
            ui.close();
        }
        if menu_item(ui, crate::platform::reveal::LABEL, "", true, false) {
            action = Some(TreeAction::Reveal(node.path.clone()));
            ui.close();
        }
        menu_separator(ui);
        if menu_item(ui, "Show Photos in Subfolders", "", true, subfolders) {
            action = Some(TreeAction::ShowSubfolders(!subfolders));
            ui.close();
        }
        if movable || !node.ids.is_empty() || node.root.is_some() {
            menu_separator(ui);
        }
        if !node.ids.is_empty() && menu_item(ui, "Export Folder as Catalog…", "", true, false) {
            action = Some(TreeAction::ExportCatalog(
                node.name.clone(),
                node.ids.clone(),
                node.count,
            ));
            ui.close();
        }
        if !node.ids.is_empty() && menu_item(ui, "Remove from Catalog…", "", true, false) {
            action = Some(TreeAction::Remove(
                node.name.clone(),
                node.ids.clone(),
                node.count,
            ));
            ui.close();
        }
        // A root its last folder left (a folder put in the Trash, or moved
        // to another root), as Lightroom keeps a parent folder.
        if let (Some(root), true) = (node.root, node.ids.is_empty())
            && menu_item(ui, "Remove from Catalog…", "", true, false)
        {
            action = Some(TreeAction::RemoveRoot(root, node.name.clone()));
            ui.close();
        }
        // A root is put in the Trash in Finder, once removed here.
        if movable && menu_item(ui, "Move to Trash…", "", true, false) {
            action = Some(TreeAction::TrashFolder {
                root: node.in_root,
                logical: node.logical.clone(),
            });
            ui.close();
        }
    });
    if open {
        for child in node.children.values() {
            if view.filter.is_some_and(|f| !f.shows(&child.key)) {
                continue;
            }
            if let Some(a) =
                folder_tree_row_in(ui, child, depth + 1, expanded, selected, subfolders, view)
            {
                action = Some(a)
            }
        }
    }
    action
}
