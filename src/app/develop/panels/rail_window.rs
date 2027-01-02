//! Customize Rail, opened by Cmd-clicking Develop's right rail: its buttons and
//! separators in their order, dragged to reorder; separators added and removed.
//! Each change is on the rail at once.
use super::side_tabs::{RailItem, SEPARATOR, cancel_drag, moved, released};
use crate::app::ui::design::{self, Tone, button, inset, radius, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::{modal_frame, name_dialog, paint_drag_grip, primary_button};
use crate::app::{Editor, Modal};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Vec2};

const ROW: f32 = 28.;

/// A row being dragged, by its id: its place changes when an extension
/// finishes installing.
struct DraggedRow(egui::Id);

/// The row of the `nth` entry with this `key` in the rail's order; only
/// separators have more than one.
pub(in crate::app) fn row_id(key: &str, nth: usize) -> egui::Id {
    egui::Id::new(("customize-rail-row", key, nth))
}
/// The button removing the separator in this `row`.
pub(in crate::app) fn remove_id(row: egui::Id) -> egui::Id {
    row.with("remove")
}

impl Editor {
    /// The Customize Rail window, while it is open.
    pub(in crate::app) fn customize_rail_window(&mut self, ctx: &egui::Context) {
        if !matches!(self.modal, Some(Modal::CustomizeRail)) {
            return;
        }
        let palette = theme::palette(ctx);
        let (items, order) = self.rail_items();
        let mut changed = None;
        let mut done = false;
        let response = egui::Modal::new(egui::Id::new("customize-rail"))
            .backdrop_color(Color32::from_black_alpha(140))
            .frame(modal_frame(&palette).inner_margin(design::margin_same(inset::DIALOG)))
            .show(ctx, |ui| {
                name_dialog(ui, "Customize Rail");
                ui.set_width(400.);
                ui.label(
                    egui::RichText::new("Customize Rail")
                        .size(text::TITLE)
                        .color(palette.tone(Tone::STRONG)),
                );
                ui.add_space(space::XS);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(
                            "Drag icons and separators into the order you work in.",
                        )
                        .size(text::SMALL)
                        .color(palette.tone(Tone::SECONDARY)),
                    )
                    .wrap(),
                );
                ui.add_space(space::L);
                egui::Frame::new()
                    .fill(palette.tone(Tone::WELL))
                    .corner_radius(radius::CARD)
                    .inner_margin(design::margin_same(space::XS))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height((ctx.content_rect().height() - 260.).clamp(160., 460.))
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 0.;
                                changed = self.rail_rows(ui, &items, &order);
                            });
                    });
                ui.add_space(space::XL);
                let size = Vec2::new(0., 30.);
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = button::DIALOG;
                    if ui
                        .add(egui::Button::new("Add Separator").min_size(size))
                        .clicked()
                    {
                        let mut order = order.clone();
                        order.push(SEPARATOR.to_owned());
                        changed = Some(order);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        done = primary_button(ui, "Done").clicked();
                        let custom = !self.view.rail_order.is_empty();
                        if ui
                            .add_enabled(custom, egui::Button::new("Reset").min_size(size))
                            .clicked()
                        {
                            changed = Some(Vec::new());
                        }
                    });
                });
            });
        if let Some(order) = changed {
            self.set_rail_order(order);
        }
        if done || response.should_close() {
            self.modal = None;
        }
    }
    /// A row for each of `items`; returns the order a drop or a removal makes.
    fn rail_rows(
        &mut self,
        ui: &mut egui::Ui,
        items: &[(usize, RailItem)],
        order: &[String],
    ) -> Option<Vec<String>> {
        let palette = theme::palette(ui.ctx());
        let shown: Vec<usize> = items.iter().map(|(at, _)| *at).collect();
        let mut changed = None;
        let mut drop_line = None;
        // Only a press that has moved drags; a click leaves rows as they are.
        cancel_drag::<DraggedRow>(ui.ctx());
        let dragging = ui.input(|i| i.pointer.is_decidedly_dragging());
        let mut separators = 0;
        let ids: Vec<egui::Id> = items
            .iter()
            .map(|(_, item)| {
                let nth = separators;
                if matches!(item, RailItem::Separator) {
                    separators += 1;
                    row_id(SEPARATOR, nth)
                } else {
                    row_id(&item.key(), 0)
                }
            })
            .collect();
        let release = released(ui.ctx());
        let at_pointer = release
            .map(|(at, _)| at)
            .or(ui.ctx().pointer_interact_pos())
            .filter(|at| ui.clip_rect().contains(*at));
        let dragged = egui::DragAndDrop::payload::<DraggedRow>(ui.ctx())
            .filter(|_| dragging)
            .and_then(|row| ids.iter().position(|id| *id == row.0));
        for (i, (at, item)) in items.iter().enumerate() {
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW), Sense::hover());
            let row = ui
                .interact(rect, ids[i], Sense::DRAG)
                .on_hover_cursor(egui::CursorIcon::Grab);
            row.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, true, item.name())
            });
            // Not `dnd_set_drag_payload`: it would set a canceled drag again.
            if row.drag_started() {
                egui::DragAndDrop::set_payload(ui.ctx(), DraggedRow(ids[i]));
            }
            if dragged == Some(i) {
                ui.painter()
                    .rect_filled(rect, radius::CONTROL, palette.tone(Tone::RAISED));
                let moved = ui.input(|i| {
                    let from = i.pointer.press_origin()?;
                    Some(i.pointer.interact_pos()?.y - from.y)
                });
                let held = rect.translate(Vec2::new(0., moved.unwrap_or(0.)));
                let layer = egui::LayerId::new(egui::Order::Tooltip, row.id);
                let painter = ui.ctx().layer_painter(layer);
                painter.rect(
                    held,
                    radius::CONTROL,
                    palette.tone(Tone::RAISED),
                    egui::Stroke::new(1., palette.tone(Tone::OUTLINE)),
                    egui::StrokeKind::Inside,
                );
                self.paint_rail_row(&painter, held, item);
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else {
                if row.hovered() {
                    ui.painter()
                        .rect_filled(rect, radius::CONTROL, palette.tone(Tone::CARD));
                }
                self.paint_rail_row(&ui.painter().clone(), rect, item);
            }
            // Dropped on this row: before it in its upper half, after it in
            // its lower.
            if let Some(from) = dragged
                && let Some(pointer) = at_pointer.filter(|at| rect.contains(*at))
            {
                let below = pointer.y > rect.center().y;
                if let Some(order) = moved(order, &shown, from, i + usize::from(below)) {
                    drop_line = Some((rect, if below { rect.bottom() } else { rect.top() }));
                    if release.is_some() {
                        changed = Some(order);
                    }
                }
            }
            if matches!(item, RailItem::Separator) {
                let r = Rect::from_center_size(
                    Pos2::new(rect.right() - 16., rect.center().y),
                    Vec2::splat(22.),
                );
                let remove = ui
                    .interact(r, remove_id(ids[i]), Sense::click())
                    .on_hover_text("Remove Separator");
                let number = items[..=i]
                    .iter()
                    .filter(|(_, item)| matches!(item, RailItem::Separator))
                    .count();
                let name = format!("Remove Separator {number}");
                remove.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name)
                });
                let tone = if remove.hovered() || remove.has_focus() {
                    Tone::STRONG
                } else {
                    Tone::MUTED
                };
                icons::paint_at(
                    ui.painter(),
                    Icon::Close,
                    r.center(),
                    13.,
                    palette.tone(tone),
                );
                if remove.clicked() {
                    let mut order = order.to_vec();
                    order.remove(*at);
                    changed = Some(order);
                }
            }
        }
        if let Some((rect, y)) = drop_line {
            ui.painter().hline(
                rect.x_range().shrink(6.),
                y,
                egui::Stroke::new(2., palette.tone(Tone::STRONG)),
            );
        }
        changed
    }
    /// `item`'s grip, icon and name in `rect`, or a separator's line.
    fn paint_rail_row(&mut self, painter: &egui::Painter, rect: Rect, item: &RailItem) {
        let palette = theme::palette(painter.ctx());
        let y = rect.center().y;
        paint_drag_grip(
            painter,
            Pos2::new(rect.left() + 12., y),
            palette.tone(Tone::FAINT),
        );
        if matches!(item, RailItem::Separator) {
            painter.hline(
                rect.left() + 26.0..=rect.right() - 34.,
                y,
                egui::Stroke::new(1., palette.tone(Tone::OUTLINE_STRONG)),
            );
            return;
        }
        let at = Pos2::new(rect.left() + 36., y);
        let ink = palette.tone(Tone::SOFT);
        let uri = match item {
            RailItem::Generator(offer) if !self.generator_icon_broken(offer, 16.) => {
                self.generator_icon(offer)
            }
            _ => None,
        };
        match (item.icon(), uri) {
            (Some(icon), _) => icons::paint_at(painter, icon, at, 16., ink),
            (None, Some(uri)) => icons::paint_uri_at(painter, &uri, at, 16., ink),
            (None, None) => icons::paint_at(painter, Icon::Failed, at, 16., palette.warning()),
        }
        painter.text(
            Pos2::new(rect.left() + 54., y),
            egui::Align2::LEFT_CENTER,
            item.name(),
            egui::FontId::proportional(text::LABEL),
            ink,
        );
    }
}
