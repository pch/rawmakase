//! The Collections panel rows.
pub(in crate::app) use super::collections_core::CollectionNode;
pub(super) use super::collections_core::{RowAction, SmartCount, tree};
use crate::app::ui::design::{Tone, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::catalog::CollectionId;
use eframe::egui::{self, Vec2};
use std::collections::HashSet;

/// The key that marks a set as collapsed in the Library's expanded set.
fn collapsed_key(id: CollectionId) -> String {
    format!("collection-set-collapsed:{id}")
}

/// Draws `node` and, unless it is a collapsed set, its children. Returns
/// what a row asked for.
pub(super) fn collection_row(
    ui: &mut egui::Ui,
    node: &CollectionNode,
    depth: usize,
    expanded: &mut HashSet<String>,
    selected: Option<CollectionId>,
) -> Option<RowAction> {
    let palette = theme::palette(ui.ctx());
    use egui::{Align2, FontId, Pos2, Rect, Sense};
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 22.),
        Sense::click_and_drag(),
    );
    if let Some(dragged) = super::grid::drag_once(&response, || {
        let mut inside = HashSet::new();
        node.subtree(&mut inside);
        super::DraggedCollection {
            id: node.id,
            parent: node.parent,
            inside,
            name: node.name.clone(),
            set: node.set,
        }
    }) {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let icon = if dragged.set {
            Icon::CollectionSet
        } else {
            Icon::Collection
        };
        super::tree::dragged_chip(ui, &dragged.name, icon);
    }
    // Photos go into a collection; a collection or set into a set, but not
    // into itself, one inside it or the set it is in already.
    let takes = |d: &super::DraggedCollection| {
        node.set && !d.inside.contains(&node.id) && d.parent != Some(node.id)
    };
    // A smart collection takes no photos by hand, as in Lightroom.
    let takes_photos = !node.set && node.smart.is_none();
    let dropping = (takes_photos
        && response
            .dnd_hover_payload::<super::DraggedPhotos>()
            .is_some())
        || response
            .dnd_hover_payload::<super::DraggedCollection>()
            .is_some_and(|d| takes(&d));
    let painter = ui.painter();
    let active = selected == Some(node.id);
    let collapsed = expanded.contains(&collapsed_key(node.id));
    if dropping {
        painter.rect_filled(rect, 3., palette.selected_row());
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
    // The same columns as the folder tree.
    let indent = depth.min(12) as f32 * 14.;
    let x = rect.left() + indent + 12.;
    let y = rect.center().y;
    if node.set && !node.children.is_empty() {
        let chevron = if collapsed {
            Icon::ChevronRight
        } else {
            Icon::ChevronDown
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
        if node.set {
            Icon::CollectionSet
        } else if node.smart.is_some() {
            Icon::SmartCollection
        } else {
            Icon::Collection
        },
        Pos2::new(x + 13., y),
        13.,
        palette.tone(Tone::MUTED),
    );
    let label_rect = Rect::from_min_max(
        Pos2::new(x + 26., rect.top()),
        Pos2::new(rect.right() - 40., rect.bottom()),
    );
    let label = if node.target {
        format!("{} +", node.name)
    } else {
        node.name.clone()
    };
    let text = egui::WidgetText::from(label).into_galley(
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
    // Lightroom counts collections, not sets.
    if node.smart == Some(SmartCount::Unknown) {
        icons::paint_at(
            painter,
            Icon::Failed,
            Pos2::new(rect.right() - 14., y),
            11.,
            palette.tone(Tone::SECONDARY),
        );
    } else if node.smart == Some(SmartCount::Pending) {
        painter.text(
            Pos2::new(rect.right() - 10., y),
            Align2::RIGHT_CENTER,
            "…",
            FontId::proportional(text::MICRO),
            palette.tone(Tone::FAINT),
        );
    } else if !node.set {
        painter.text(
            Pos2::new(rect.right() - 10., y),
            Align2::RIGHT_CENTER,
            node.count.to_string(),
            FontId::proportional(text::MICRO),
            palette.tone(Tone::FAINT),
        );
    }
    let mut action = None;
    if takes_photos && let Some(dragged) = super::tree::released::<super::DraggedPhotos>(&response)
    {
        action = Some(RowAction::AddPhotos(node.id, dragged.0.clone()));
    }
    if let Some(dragged) = super::tree::released::<super::DraggedCollection>(&response)
        && takes(&dragged)
    {
        action = Some(RowAction::Move(dragged.id, Some(node.id)));
    }
    if response.clicked() && !crate::app::ui::widgets::context_clicked(&response) {
        let pointer = response.interact_pointer_pos().unwrap_or(rect.center());
        // The chevron folds a set; the rest of the row selects it.
        if node.set && !node.children.is_empty() && pointer.x < x + 6. {
            let key = collapsed_key(node.id);
            if collapsed {
                expanded.remove(&key);
            } else {
                expanded.insert(key);
            }
        } else {
            action = Some(RowAction::Select(node.id));
        }
    }
    if node.smart.is_some() && response.double_clicked() {
        action = Some(RowAction::EditSmart(node.id));
    }
    crate::app::ui::widgets::context_menu(&response, |ui| {
        use crate::app::ui::widgets::{menu_item, menu_separator};
        crate::app::ui::widgets::menu_width(ui, 210.);
        ui.spacing_mut().item_spacing.y = 0.;
        // Made inside a set, or beside a collection.
        let parent = if node.set { Some(node.id) } else { node.parent };
        for (title, set) in [
            ("Create Collection…", false),
            ("Create Collection Set…", true),
        ] {
            if menu_item(ui, title, "", true, false) {
                action = Some(RowAction::Create { set, parent });
                ui.close();
            }
        }
        if menu_item(ui, "Create Smart Collection…", "", true, false) {
            action = Some(RowAction::CreateSmart(parent));
            ui.close();
        }
        menu_separator(ui);
        if node.smart.is_some() && menu_item(ui, "Edit Smart Collection…", "", true, false) {
            action = Some(RowAction::EditSmart(node.id));
            ui.close();
        }
        if !node.set
            && node.smart.is_none()
            && menu_item(ui, "Set as Target Collection", "", true, node.target)
        {
            action = Some(RowAction::SetTarget((!node.target).then_some(node.id)));
            ui.close();
        }
        if menu_item(ui, "Rename…", "", true, false) {
            action = Some(RowAction::Rename(node.id));
            ui.close();
        }
        if menu_item(ui, "Delete…", "", true, false) {
            action = Some(RowAction::Delete(node.id));
            ui.close();
        }
    });
    if node.set && !expanded.contains(&collapsed_key(node.id)) {
        for child in &node.children {
            if let Some(child) = collection_row(ui, child, depth + 1, expanded, selected) {
                action = Some(child);
            }
        }
    }
    action
}

/// Shown while a collection or set inside a set is dragged: dropped here,
/// it goes to the top level.
pub(super) fn top_level_drop(ui: &mut egui::Ui) -> Option<RowAction> {
    let dragged = egui::DragAndDrop::payload::<super::DraggedCollection>(ui.ctx())?;
    dragged.parent?;
    let palette = theme::palette(ui.ctx());
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.), egui::Sense::hover());
    let hovered = response
        .dnd_hover_payload::<super::DraggedCollection>()
        .is_some();
    ui.painter().rect_stroke(
        rect.shrink(0.5),
        3.,
        egui::Stroke::new(
            1.,
            if hovered {
                palette.selected_marker()
            } else {
                palette.tone(Tone::FAINT)
            },
        ),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "Move to the top level",
        egui::FontId::proportional(text::SMALL),
        palette.tone(Tone::MUTED),
    );
    super::tree::released::<super::DraggedCollection>(&response)
        .map(|d| RowAction::Move(d.id, None))
}
