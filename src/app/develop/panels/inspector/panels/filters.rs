//! Global and masked Extension Filters UI: Develop's Filters section, the
//! Masking panel's Filters subsection, filter cards, status banners, and
//! host-drawn parameter controls.
use super::super::{PanelSwitch, subheading};
use crate::app::develop::step_name::StepName;
use crate::app::extensions::filters::{
    FilterDescriptor, FilterExtensionState, FilterHost, add_global_filter, add_mask_filter,
    move_global_filter, move_mask_filter, remove_global_filter, remove_mask_filter,
    reset_filter_params,
};
use crate::app::ui::design::{self, Tone, radius, size, space, text};
use crate::app::ui::theme::Palette;
use crate::app::ui::widgets::{self, SliderStyle, switched_section};
use crate::develop::filters::{FilterNotice, FilterNoticeKind};
use crate::model::filters::{FilterInstance, FilterStage};
use crate::model::panels::{Panel, PanelState};
use crate::model::recipe::Recipe;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use rawmakase_extensions::protocol::manifest::{FilterParam, FilterParamControl, FilterScope};
use serde_json::Value;

/// Non-recipe action requested by a filter card button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) enum FilterUiAction {
    EnableExtension(String),
}

/// Draws Develop's right-column **Filters** section (global filters).
/// Hidden when no global filter extensions are enabled and the photo has no
/// saved global filter instances.
pub(in crate::app::develop::panels::inspector) fn show(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    host: &FilterHost,
    notices: &[FilterNotice],
    palette: &Palette,
) -> Option<FilterUiAction> {
    let has_available = host.has_any_enabled_for(FilterScope::Global);
    if !has_available && r.filters.is_empty() {
        return None;
    }

    let mut action = None;
    let mut switch = PanelSwitch::new(r, Panel::ExtensionFilters);
    let reset = switched_section(ui, step, "Filters", &mut switch.state, |ui, step| {
        let available = host.available_for_scope(FilterScope::Global);
        if let Some(desc) =
            add_filter_picker(ui, ui.make_persistent_id("global-add-filter"), &available, palette)
            && add_global_filter(r, &desc).is_ok()
        {
            step.name(format!("Add Filter {}", desc.spec.name), String::new());
        }
        if !r.filters.is_empty() {
            ui.add_space(space::S);
            if let Some(act) = draw_filter_list(
                ui,
                step,
                ListTarget::Global,
                r,
                host,
                notices,
                palette,
            ) {
                action = Some(act);
            }
        }
    });
    if reset && !r.filters.is_empty() {
        r.filters.clear();
        r.panels.set(Panel::ExtensionFilters, PanelState::On);
        step.name("Reset Filters".to_owned(), String::new());
    }
    switch.finish(r);
    if r.filters.is_empty() && r.panels.state(Panel::ExtensionFilters) == PanelState::Off {
        r.panels.set(Panel::ExtensionFilters, PanelState::On);
    }
    action
}

/// Draws the Masking panel's collapsible **Filters** subsection for `mask_index`.
pub(in crate::app) fn show_mask_filters(
    ui: &mut egui::Ui,
    step: &mut StepName,
    mask_index: usize,
    r: &mut Recipe,
    host: &FilterHost,
    notices: &[FilterNotice],
    palette: &Palette,
) -> Option<FilterUiAction> {
    let Some(mask) = r.masks.get(mask_index) else {
        return None;
    };
    let has_available = host.has_any_enabled_for(FilterScope::Mask);
    if !has_available && mask.filters.is_empty() {
        return None;
    }

    let key = "Mask: Filters";
    let mut open = widgets::section_is_open(ui, key);
    let has_filters = !mask.filters.is_empty();
    let header_reset = mask_filters_header(ui, &mut open, has_filters, palette);
    if header_reset && let Some(m) = r.masks.get_mut(mask_index) {
        let mask_name = m.name.clone();
        m.filters.clear();
        step.name(format!("{mask_name}: Reset Filters"), String::new());
    }
    if !open {
        return None;
    }

    let mut action = None;
    ui.add_space(space::XS);
    let available = host.available_for_scope(FilterScope::Mask);
    if let Some(desc) = add_filter_picker(
        ui,
        ui.make_persistent_id(("mask-add-filter", mask_index)),
        &available,
        palette,
    ) && let Some(mask) = r.masks.get_mut(mask_index)
        && add_mask_filter(mask, &desc).is_ok()
    {
        step.name(format!("Add Mask Filter {}", desc.spec.name), String::new());
    }
    if r.masks
        .get(mask_index)
        .is_some_and(|m| !m.filters.is_empty())
    {
        ui.add_space(space::S);
        action = draw_filter_list(
            ui,
            step,
            ListTarget::Mask(mask_index),
            r,
            host,
            notices,
            palette,
        );
    }
    action
}

fn mask_filters_header(
    ui: &mut egui::Ui,
    open: &mut bool,
    has_filters: bool,
    palette: &Palette,
) -> bool {
    let title = "Filters";
    let key = "Mask: Filters";
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), size::CONTROL + 2.),
        Sense::hover(),
    );
    let id = ui.make_persistent_id(("mask-adjust-group", title));
    let reset_rect = has_filters.then(|| {
        Rect::from_center_size(
            Pos2::new(rect.right() - 13., rect.center().y),
            Vec2::splat(22.),
        )
    });
    let toggle_right = reset_rect.map_or(rect.right(), |r| r.left());
    let toggle_rect = Rect::from_min_max(rect.min, Pos2::new(toggle_right, rect.bottom()));
    let toggle = widgets::named(
        ui.interact(toggle_rect, id.with("toggle"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand),
        title,
    );
    let reset = reset_rect.map(|r| {
        let tip = "Reset Filters";
        widgets::named(
            ui.interact(r, id.with("reset"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand),
            tip,
        )
        .on_hover_text(tip)
    });
    if toggle.clicked() && !widgets::context_clicked(&toggle) {
        *open = !*open;
        widgets::set_section_open(ui, key, *open);
    }
    ui.painter().rect_filled(
        rect,
        radius::CONTROL,
        if toggle.hovered() {
            palette.tone(Tone::CARD)
        } else {
            Color32::TRANSPARENT
        },
    );
    let arrow = if *open { "▾" } else { "▸" };
    ui.painter().text(
        Pos2::new(rect.left() + space::XS, rect.center().y),
        egui::Align2::LEFT_CENTER,
        format!("{arrow} {title}"),
        egui::FontId::proportional(text::BODY),
        palette.tone(if has_filters { Tone::TEXT } else { Tone::SOFT }),
    );
    if let (Some(r), Some(resp)) = (reset_rect, &reset) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(r, radius::CONTROL, palette.tone(Tone::OUTLINE));
        }
        crate::app::ui::icons::paint_at(
            ui.painter(),
            crate::app::ui::icons::Icon::Reset,
            r.center(),
            11.,
            palette.tone(if resp.hovered() {
                Tone::STRONG
            } else {
                Tone::SECONDARY
            }),
        );
    }
    reset.is_some_and(|r| r.clicked())
}

fn add_filter_picker(
    ui: &mut egui::Ui,
    popup_id: egui::Id,
    available: &[FilterDescriptor],
    palette: &Palette,
) -> Option<FilterDescriptor> {
    let mut picked = None;
    ui.horizontal(|ui| {
        let btn = ui.add_enabled(
            !available.is_empty(),
            egui::Button::new(
                egui::RichText::new("+ Add Filter").size(text::SMALL),
            )
            .min_size(Vec2::new(0., size::CONTROL)),
        );
        if !available.is_empty() {
            egui::Popup::menu(&btn)
                .id(popup_id)
                .show(|ui| {
                    ui.set_min_width(200.);
                    for desc in available {
                        let stage = match desc.spec.stage {
                            rawmakase_extensions::protocol::manifest::FilterStage::Display => {
                                "Display"
                            }
                            rawmakase_extensions::protocol::manifest::FilterStage::Finish => {
                                "Finish"
                            }
                        };
                        let label = format!("{}  ({stage})", desc.spec.name);
                        let resp = ui.button(&label).on_hover_text(&desc.extension_name);
                        if resp.clicked() {
                            picked = Some(desc.clone());
                            ui.close();
                        }
                    }
                });
        } else {
            ui.label(
                egui::RichText::new("No filter extensions enabled")
                    .size(text::MICRO)
                    .color(palette.tone(Tone::FAINT)),
            );
        }
    });
    picked
}

#[derive(Clone, Copy)]
enum ListTarget {
    Global,
    Mask(usize),
}

enum CardOp {
    MoveUp(usize),
    MoveDown(usize),
    Reset(usize),
    Remove(usize),
    TurnHdrOff,
    EnableExtension(String),
}

fn draw_filter_list(
    ui: &mut egui::Ui,
    step: &mut StepName,
    target: ListTarget,
    r: &mut Recipe,
    host: &FilterHost,
    runtime_notices: &[FilterNotice],
    palette: &Palette,
) -> Option<FilterUiAction> {
    let is_hdr_edit = r.hdr.is_active();
    let count = match target {
        ListTarget::Global => r.filters.len(),
        ListTarget::Mask(mi) => r.masks.get(mi).map_or(0, |m| m.filters.len()),
    };

    let mut op: Option<CardOp> = None;

    for idx in 0..count {
        if idx > 0 {
            ui.add_space(space::S);
        }
        let instance_snapshot = match target {
            ListTarget::Global => r.filters[idx].clone(),
            ListTarget::Mask(mi) => r.masks[mi].filters[idx].clone(),
        };
        let can_move_up = idx > 0 && {
            let prev_stage = match target {
                ListTarget::Global => r.filters[idx - 1].stage,
                ListTarget::Mask(mi) => r.masks[mi].filters[idx - 1].stage,
            };
            prev_stage == instance_snapshot.stage
        };
        let can_move_down = idx + 1 < count && {
            let next_stage = match target {
                ListTarget::Global => r.filters[idx + 1].stage,
                ListTarget::Mask(mi) => r.masks[mi].filters[idx + 1].stage,
            };
            next_stage == instance_snapshot.stage
        };

        let desc = host.descriptor(&instance_snapshot.extension_id, &instance_snapshot.filter_id);
        let title = desc
            .as_ref()
            .map_or(instance_snapshot.filter_id.as_str(), |d| d.spec.name.as_str())
            .to_owned();

        // Highest-priority notice for this instance: runtime/migration fault first,
        // then static status (missing, incompatible, compile error, HDR-unsupported, disabled).
        let notice = runtime_notices
            .iter()
            .find(|n| n.instance_id == instance_snapshot.instance_id)
            .cloned()
            .or_else(|| synthetic_notice(&instance_snapshot, desc.as_ref(), is_hdr_edit));

        let instance_mut = match target {
            ListTarget::Global => &mut r.filters[idx],
            ListTarget::Mask(mi) => &mut r.masks[mi].filters[idx],
        };

        let card_inner_w = (ui.available_width() - 2. * space::S - 2.).max(120.);
        ui.push_id(&instance_snapshot.instance_id, |ui| {
            egui::Frame::NONE
                .fill(palette.tone(Tone::CARD))
                .stroke(Stroke::new(1., palette.tone(Tone::OUTLINE)))
                .corner_radius(radius::SMALL)
                .inner_margin(design::margin_same(space::S))
                .show(ui, |ui| {
                    ui.set_width(card_inner_w);
                    // 1. Header row: switch + truncated title + stage pill + right-aligned actions.
                    let (hdr_rect, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), size::CONTROL),
                        Sense::hover(),
                    );
                    let cy = hdr_rect.center().y;
                    let sw_rect = Rect::from_center_size(
                        Pos2::new(hdr_rect.left() + 13., cy),
                        Vec2::new(26., 20.),
                    );
                    if widgets::switch_in(
                        ui,
                        sw_rect,
                        ui.make_persistent_id("en"),
                        instance_mut.enabled,
                        &format!("Toggle {title}"),
                    )
                    .clicked()
                    {
                        instance_mut.enabled = !instance_mut.enabled;
                        step.name(
                            format!(
                                "{} {title}",
                                if instance_mut.enabled { "Enable" } else { "Disable" }
                            ),
                            String::new(),
                        );
                    }

                    // Right-aligned compact action buttons (all 20x20 centered on cy).
                    let btn_sz = 20.;
                    let gap = 2.;
                    let mut right = hdr_rect.right();
                    let mut icon_btn = |ui: &mut egui::Ui,
                                        id: &str,
                                        glyph: &str,
                                        tip: &str,
                                        enabled: bool|
                     -> bool {
                        let rect = Rect::from_center_size(
                            Pos2::new(right - btn_sz * 0.5, cy),
                            Vec2::splat(btn_sz),
                        );
                        right = rect.left() - gap;
                        let resp = ui
                            .add_enabled_ui(enabled, |ui| {
                                widgets::named(
                                    ui.interact(rect, ui.make_persistent_id(id), Sense::click()),
                                    tip,
                                )
                            })
                            .inner;
                        if enabled && resp.hovered() {
                            ui.painter().rect_filled(
                                rect,
                                radius::SMALL,
                                palette.tone(Tone::OUTLINE),
                            );
                        }
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            glyph,
                            egui::FontId::proportional(text::SMALL),
                            palette.tone(if !enabled {
                                Tone::FAINT
                            } else if resp.hovered() {
                                Tone::STRONG
                            } else {
                                Tone::SECONDARY
                            }),
                        );
                        let resp = resp.on_hover_text(tip);
                        enabled && resp.clicked()
                    };

                    if icon_btn(ui, "rm", "×", &format!("Remove {title}"), true) {
                        op = Some(CardOp::Remove(idx));
                    }
                    if icon_btn(
                        ui,
                        "rst",
                        "↺",
                        &format!("Reset {title}"),
                        desc.is_some(),
                    ) {
                        op = Some(CardOp::Reset(idx));
                    }
                    if icon_btn(
                        ui,
                        "dn",
                        "↓",
                        &format!("Move {title} Down"),
                        can_move_down,
                    ) {
                        op = Some(CardOp::MoveDown(idx));
                    }
                    if icon_btn(ui, "up", "↑", &format!("Move {title} Up"), can_move_up) {
                        op = Some(CardOp::MoveUp(idx));
                    }

                    // Read-only stage pill right before the action buttons.
                    let stage_label = match instance_mut.stage {
                        FilterStage::Display => "Display",
                        FilterStage::Finish => "Finish",
                    };
                    let pill_galley = ui.painter().layout_no_wrap(
                        stage_label.to_owned(),
                        egui::FontId::proportional(text::MICRO),
                        palette.tone(Tone::SOFT),
                    );
                    let pill_w = pill_galley.size().x + space::S;
                    let pill_rect = Rect::from_center_size(
                        Pos2::new(right - space::XS - pill_w * 0.5, cy),
                        Vec2::new(pill_w, 16.),
                    );
                    ui.painter().rect_filled(
                        pill_rect,
                        radius::SMALL,
                        palette.tone(Tone::WELL),
                    );
                    ui.painter().galley(
                        Pos2::new(
                            pill_rect.center().x - pill_galley.size().x * 0.5,
                            pill_rect.center().y - pill_galley.size().y * 0.5,
                        ),
                        pill_galley,
                        palette.tone(Tone::SOFT),
                    );

                    // Title between switch and stage pill, clipped cleanly with ellipsis.
                    let title_left = sw_rect.right() + space::S;
                    let title_right = (pill_rect.left() - space::S).max(title_left + 12.);
                    let title_rect = Rect::from_min_max(
                        Pos2::new(title_left, hdr_rect.top()),
                        Pos2::new(title_right, hdr_rect.bottom()),
                    );
                    let title_color = palette.tone(if instance_mut.enabled {
                        Tone::TEXT
                    } else {
                        Tone::FAINT
                    });
                    ui.scope_builder(egui::UiBuilder::new().max_rect(title_rect), |ui| {
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&title)
                                        .size(text::BODY)
                                        .strong()
                                        .color(title_color),
                                )
                                .truncate(),
                            );
                        });
                    });

                    // 2. Status banner (for disabled, missing, incompatible, HDR-unsupported, failed).
                    if let Some(notice) = &notice {
                        ui.add_space(space::XS);
                        if let Some(banner_op) =
                            draw_status_banner(ui, notice, idx, palette)
                        {
                            op = Some(banner_op);
                        }
                    }

                    // 3. Host-drawn parameter controls.
                    let can_edit_params = desc.as_ref().is_some_and(|d| {
                        d.compile_error.is_none()
                            && !matches!(d.state, FilterExtensionState::Incompatible(_))
                    }) && !matches!(
                        notice.as_ref().map(|n| n.kind),
                        Some(
                            FilterNoticeKind::MissingExtension
                                | FilterNoticeKind::IncompatibleExtension
                                | FilterNoticeKind::MigrationFailed
                        )
                    );
                    if can_edit_params && let Some(d) = &desc && !d.spec.params.is_empty() {
                        ui.add_space(space::XS);
                        ui.add_enabled_ui(instance_mut.enabled, |ui| {
                            draw_filter_params(
                                ui,
                                step,
                                &title,
                                instance_mut,
                                &d.spec.params,
                                palette,
                            );
                        });
                    }
                });
        });
    }

    match op {
        Some(CardOp::MoveUp(idx)) => {
            let id = match target {
                ListTarget::Global => r.filters.get(idx).map(|f| f.instance_id.clone()),
                ListTarget::Mask(mi) => r
                    .masks
                    .get(mi)
                    .and_then(|m| m.filters.get(idx))
                    .map(|f| f.instance_id.clone()),
            };
            let moved = match (target, id.as_deref()) {
                (ListTarget::Global, Some(id)) => move_global_filter(r, id, -1),
                (ListTarget::Mask(mi), Some(id)) => r
                    .masks
                    .get_mut(mi)
                    .is_some_and(|m| move_mask_filter(m, id, -1)),
                _ => false,
            };
            if moved {
                step.name("Reorder Filter".to_owned(), String::new());
            }
        }
        Some(CardOp::MoveDown(idx)) => {
            let id = match target {
                ListTarget::Global => r.filters.get(idx).map(|f| f.instance_id.clone()),
                ListTarget::Mask(mi) => r
                    .masks
                    .get(mi)
                    .and_then(|m| m.filters.get(idx))
                    .map(|f| f.instance_id.clone()),
            };
            let moved = match (target, id.as_deref()) {
                (ListTarget::Global, Some(id)) => move_global_filter(r, id, 1),
                (ListTarget::Mask(mi), Some(id)) => r
                    .masks
                    .get_mut(mi)
                    .is_some_and(|m| move_mask_filter(m, id, 1)),
                _ => false,
            };
            if moved {
                step.name("Reorder Filter".to_owned(), String::new());
            }
        }
        Some(CardOp::Reset(idx)) => {
            let inst = match target {
                ListTarget::Global => r.filters.get_mut(idx),
                ListTarget::Mask(mi) => r.masks.get_mut(mi).and_then(|m| m.filters.get_mut(idx)),
            };
            if let Some(inst) = inst
                && let Some(desc) = host.descriptor(&inst.extension_id, &inst.filter_id)
            {
                reset_filter_params(inst, &desc);
                step.name(format!("Reset {}", desc.spec.name), String::new());
            }
        }
        Some(CardOp::Remove(idx)) => {
            let id = match target {
                ListTarget::Global => r.filters.get(idx).map(|f| f.instance_id.clone()),
                ListTarget::Mask(mi) => r
                    .masks
                    .get(mi)
                    .and_then(|m| m.filters.get(idx))
                    .map(|f| f.instance_id.clone()),
            };
            let removed = match (target, id.as_deref()) {
                (ListTarget::Global, Some(id)) => remove_global_filter(r, id),
                (ListTarget::Mask(mi), Some(id)) => r
                    .masks
                    .get_mut(mi)
                    .is_some_and(|m| remove_mask_filter(m, id)),
                _ => false,
            };
            if removed {
                step.name("Remove Filter".to_owned(), String::new());
            }
        }
        Some(CardOp::TurnHdrOff) => {
            r.hdr.enabled = false;
            step.name("Turn HDR Off".to_owned(), String::new());
        }
        Some(CardOp::EnableExtension(ext_id)) => {
            return Some(FilterUiAction::EnableExtension(ext_id));
        }
        None => {}
    }

    None
}

fn synthetic_notice(
    instance: &FilterInstance,
    desc: Option<&FilterDescriptor>,
    is_hdr_edit: bool,
) -> Option<FilterNotice> {
    let Some(d) = desc else {
        return Some(FilterNotice {
            instance_id: instance.instance_id.clone(),
            extension_id: instance.extension_id.clone(),
            filter_id: instance.filter_id.clone(),
            filter_name: instance.filter_id.clone(),
            mask_group: None,
            kind: FilterNoticeKind::MissingExtension,
            message: format!(
                "Needs {} from {}, which isn't installed",
                instance.filter_id, instance.extension_id
            ),
        });
    };
    if let FilterExtensionState::Incompatible(why) = &d.state {
        return Some(FilterNotice {
            instance_id: instance.instance_id.clone(),
            extension_id: instance.extension_id.clone(),
            filter_id: instance.filter_id.clone(),
            filter_name: d.spec.name.clone(),
            mask_group: None,
            kind: FilterNoticeKind::IncompatibleExtension,
            message: format!(
                "Needs {} from {}, which isn't compatible with this version ({why})",
                d.spec.name, d.extension_name
            ),
        });
    }
    if let Some(err) = &d.compile_error {
        return Some(FilterNotice {
            instance_id: instance.instance_id.clone(),
            extension_id: instance.extension_id.clone(),
            filter_id: instance.filter_id.clone(),
            filter_name: d.spec.name.clone(),
            mask_group: None,
            kind: FilterNoticeKind::IncompatibleExtension,
            message: format!("{} failed to load: {err}", d.spec.name),
        });
    }
    if is_hdr_edit && !d.spec.hdr {
        return Some(FilterNotice {
            instance_id: instance.instance_id.clone(),
            extension_id: instance.extension_id.clone(),
            filter_id: instance.filter_id.clone(),
            filter_name: d.spec.name.clone(),
            mask_group: None,
            kind: FilterNoticeKind::HdrUnsupported,
            message: format!("{} doesn't support HDR", d.spec.name),
        });
    }
    if d.state == FilterExtensionState::Disabled {
        return Some(FilterNotice {
            instance_id: instance.instance_id.clone(),
            extension_id: instance.extension_id.clone(),
            filter_id: instance.filter_id.clone(),
            filter_name: d.spec.name.clone(),
            mask_group: None,
            kind: FilterNoticeKind::DisabledExtension,
            message: format!(
                "Uses {} from {}, which is disabled",
                d.spec.name, d.extension_name
            ),
        });
    }
    None
}

fn draw_status_banner(
    ui: &mut egui::Ui,
    notice: &FilterNotice,
    idx: usize,
    palette: &Palette,
) -> Option<CardOp> {
    let mut op = None;
    let is_info = notice.kind == FilterNoticeKind::DisabledExtension;
    let (bg, border, text_color) = if is_info {
        (
            palette.tone(Tone::WELL),
            palette.tone(Tone::OUTLINE),
            palette.tone(Tone::SOFT),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(180, 120, 35, 34),
            Color32::from_rgb(196, 138, 48),
            palette.tone(Tone::TEXT),
        )
    };
    let banner_inner_w = (ui.available_width() - 2. * space::S - 2.).max(80.);
    egui::Frame::NONE
        .fill(bg)
        .stroke(Stroke::new(1., border))
        .corner_radius(radius::SMALL)
        .inner_margin(design::margin_same(space::S))
        .show(ui, |ui| {
            ui.set_width(banner_inner_w);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&notice.message)
                        .size(text::MICRO)
                        .color(text_color),
                )
                .wrap(),
            );
            ui.add_space(space::XS);
            ui.horizontal(|ui| {
                if notice.kind == FilterNoticeKind::DisabledExtension
                    && ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("Enable extension").size(text::MICRO),
                            )
                            .min_size(Vec2::new(0., size::CONTROL)),
                        )
                        .clicked()
                {
                    op = Some(CardOp::EnableExtension(notice.extension_id.clone()));
                }
                if notice.kind == FilterNoticeKind::HdrUnsupported
                    && ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("Turn HDR off").size(text::MICRO),
                            )
                            .min_size(Vec2::new(0., size::CONTROL)),
                        )
                        .clicked()
                {
                    op = Some(CardOp::TurnHdrOff);
                }
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new("Remove effect").size(text::MICRO),
                        )
                        .min_size(Vec2::new(0., size::CONTROL)),
                    )
                    .clicked()
                {
                    op = Some(CardOp::Remove(idx));
                }
            });
        });
    op
}

fn draw_filter_params(
    ui: &mut egui::Ui,
    step: &mut StepName,
    filter_title: &str,
    instance: &mut FilterInstance,
    params: &[FilterParam],
    palette: &Palette,
) {
    let mut last_section: Option<&str> = None;
    for param in params {
        if let Some(cond) = &param.visible_when {
            let current = instance.params.get(&cond.param);
            let default_ref = params
                .iter()
                .find(|p| p.id == cond.param)
                .map(|p| &p.default);
            let effective = current.or(default_ref);
            let matches = effective.is_some_and(|v| json_eq(v, &cond.equals));
            if !matches {
                continue;
            }
        }
        if let Some(sec) = param.section.as_deref()
            && last_section != Some(sec)
        {
            subheading(ui, sec);
            last_section = Some(sec);
        }

        ui.push_id(&param.id, |ui| match &param.control {
            FilterParamControl::Slider([lo, hi]) => {
                let default = param.default.as_f64().unwrap_or(*lo) as f32;
                let mut val = instance
                    .params
                    .get(&param.id)
                    .and_then(Value::as_f64)
                    .map(|v| v as f32)
                    .unwrap_or(default)
                    .clamp(*lo as f32, *hi as f32);
                let before = val;
                let decimals = if param.step.is_some_and(|s| s >= 1.0)
                    || ((*hi - *lo).abs() >= 20.0 && param.step.is_none())
                {
                    0
                } else {
                    2
                };
                let style = SliderStyle {
                    display: Some((1.0, decimals)),
                    drag_step: param.step.map(|s| s as f32),
                    ..SliderStyle::default()
                };
                widgets::slider_styled(
                    ui,
                    step,
                    &param.name,
                    &mut val,
                    (*lo as f32)..=(*hi as f32),
                    default,
                    style,
                );
                if (val - before).abs() > 1e-6 {
                    instance
                        .params
                        .insert(param.id.clone(), serde_json::json!(f64::from(val)));
                    step.name(format!("{filter_title}: {}", param.name), String::new());
                }
            }
            FilterParamControl::Number([lo, hi]) => {
                let default = param.default.as_f64().unwrap_or(*lo) as f32;
                let mut val = instance
                    .params
                    .get(&param.id)
                    .and_then(Value::as_f64)
                    .map(|v| v as f32)
                    .unwrap_or(default)
                    .clamp(*lo as f32, *hi as f32);
                let before = val;
                widgets::slider_styled(
                    ui,
                    step,
                    &param.name,
                    &mut val,
                    (*lo as f32)..=(*hi as f32),
                    default,
                    SliderStyle {
                        display: Some((1.0, 2)),
                        drag_step: param.step.map(|s| s as f32),
                        ..SliderStyle::default()
                    },
                );
                if (val - before).abs() > 1e-6 {
                    instance
                        .params
                        .insert(param.id.clone(), serde_json::json!(f64::from(val)));
                    step.name(format!("{filter_title}: {}", param.name), String::new());
                }
            }
            FilterParamControl::Angle => {
                let default = param.default.as_f64().unwrap_or(0.0) as f32;
                let mut val = instance
                    .params
                    .get(&param.id)
                    .and_then(Value::as_f64)
                    .map(|v| v as f32)
                    .unwrap_or(default)
                    .clamp(-180.0, 180.0);
                let before = val;
                widgets::slider_styled(
                    ui,
                    step,
                    &param.name,
                    &mut val,
                    -180.0..=180.0,
                    default,
                    SliderStyle {
                        display: Some((1.0, 0)),
                        drag_step: param.step.map(|s| s as f32).or(Some(1.0)),
                        ..SliderStyle::default()
                    },
                );
                if (val - before).abs() > 1e-6 {
                    instance
                        .params
                        .insert(param.id.clone(), serde_json::json!(f64::from(val)));
                    step.name(format!("{filter_title}: {}", param.name), String::new());
                }
            }
            FilterParamControl::Toggle => {
                let default = param.default.as_bool().unwrap_or(false);
                let current = instance
                    .params
                    .get(&param.id)
                    .and_then(Value::as_bool)
                    .unwrap_or(default);
                let lw = param_label_width(ui);
                ui.horizontal(|ui| {
                    ui.set_min_height(size::CONTROL);
                    draw_param_label(ui, lw, &param.name, palette);
                    if widgets::switch(ui, current, &param.name).clicked() {
                        instance
                            .params
                            .insert(param.id.clone(), Value::Bool(!current));
                        step.name(format!("{filter_title}: {}", param.name), String::new());
                    }
                });
            }
            FilterParamControl::Choice(choice) => {
                let default = param
                    .default
                    .as_str()
                    .or_else(|| choice.first().map(String::as_str))
                    .unwrap_or("");
                let current = instance
                    .params
                    .get(&param.id)
                    .and_then(Value::as_str)
                    .unwrap_or(default)
                    .to_owned();
                let lw = param_label_width(ui);
                let combo_w = (ui.available_width() - lw - ui.spacing().item_spacing.x).max(80.);
                ui.horizontal(|ui| {
                    ui.set_min_height(size::CONTROL);
                    draw_param_label(ui, lw, &param.name, palette);
                    let mut chosen = current.clone();
                    widgets::named_menu(
                        widgets::dropdown(ui, (&param.id, "choice"))
                            .width(combo_w)
                            .selected_text(&chosen)
                            .show_ui(ui, |ui| {
                                for opt in choice {
                                    if ui.selectable_label(chosen == *opt, opt).clicked() {
                                        chosen = opt.clone();
                                    }
                                }
                            }),
                        &param.name,
                    );
                    if chosen != current {
                        instance
                            .params
                            .insert(param.id.clone(), Value::String(chosen));
                        step.name(format!("{filter_title}: {}", param.name), String::new());
                    }
                });
            }
            FilterParamControl::Segmented(segmented) => {
                let default = param
                    .default
                    .as_str()
                    .or_else(|| segmented.first().map(String::as_str))
                    .unwrap_or("");
                let current = instance
                    .params
                    .get(&param.id)
                    .and_then(Value::as_str)
                    .unwrap_or(default)
                    .to_owned();
                let lw = param_label_width(ui);
                let gap = ui.spacing().item_spacing.x;
                let seg_total = (ui.available_width() - lw - gap - 2.).max(60.);
                let n = segmented.len().max(1) as f32;
                let seg_w = ((seg_total - gap * (n - 1.0)) / n).max(24.);
                ui.horizontal(|ui| {
                    ui.set_min_height(size::CONTROL);
                    draw_param_label(ui, lw, &param.name, palette);
                    for opt in segmented {
                        let active = current == *opt;
                        let btn = egui::Button::new(
                            egui::RichText::new(opt).size(text::MICRO).color(if active {
                                palette.on_accent_text(Tone::BRIGHT)
                            } else {
                                palette.tone(Tone::TEXT)
                            }),
                        )
                        .fill(if active {
                            palette.accent()
                        } else {
                            palette.tone(Tone::WELL)
                        })
                        .min_size(Vec2::new(seg_w, size::CONTROL));
                        if ui.add(btn).clicked() && !active {
                            instance
                                .params
                                .insert(param.id.clone(), Value::String(opt.clone()));
                            step.name(format!("{filter_title}: {}", param.name), String::new());
                        }
                    }
                });
            }
            FilterParamControl::Color => {
                let default = parse_color(&param.default).unwrap_or([1.0, 1.0, 1.0]);
                let mut rgb = instance
                    .params
                    .get(&param.id)
                    .and_then(parse_color)
                    .unwrap_or(default);
                let before = rgb;
                let lw = param_label_width(ui);
                ui.horizontal(|ui| {
                    ui.set_min_height(size::CONTROL);
                    draw_param_label(ui, lw, &param.name, palette);
                    ui.color_edit_button_rgb(&mut rgb);
                });
                if rgb != before {
                    instance.params.insert(
                        param.id.clone(),
                        serde_json::json!([rgb[0], rgb[1], rgb[2]]),
                    );
                    step.name(format!("{filter_title}: {}", param.name), String::new());
                }
            }
            FilterParamControl::Curve => {
                let default_pts =
                    parse_curve(&param.default).unwrap_or_else(|| vec![[0.0, 0.0], [1.0, 1.0]]);
                let mut pts = instance
                    .params
                    .get(&param.id)
                    .and_then(parse_curve)
                    .unwrap_or_else(|| default_pts.clone());
                let before = pts.clone();
                draw_curve_control(ui, &param.name, &mut pts, &default_pts, palette);
                if pts != before {
                    let arr: Vec<Value> = pts
                        .iter()
                        .map(|[x, y]| serde_json::json!([f64::from(*x), f64::from(*y)]))
                        .collect();
                    instance.params.insert(param.id.clone(), Value::Array(arr));
                    step.name(format!("{filter_title}: {}", param.name), String::new());
                }
            }
        });
    }
}

fn param_label_width(ui: &egui::Ui) -> f32 {
    (ui.available_width() * 0.38).clamp(88., 116.)
}

fn draw_param_label(ui: &mut egui::Ui, width: f32, text_label: &str, palette: &Palette) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, size::CONTROL),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(width);
            ui.set_max_width(width);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(text_label)
                        .size(text::SMALL)
                        .color(palette.tone(Tone::SOFT)),
                )
                .truncate(),
            );
        },
    );
}

fn draw_curve_control(
    ui: &mut egui::Ui,
    label: &str,
    pts: &mut Vec<[f32; 2]>,
    default_pts: &[[f32; 2]],
    palette: &Palette,
) {
    ui.horizontal(|ui| {
        ui.set_min_height(size::CONTROL);
        ui.label(
            egui::RichText::new(label)
                .size(text::SMALL)
                .color(palette.tone(Tone::SOFT)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(
                    egui::Button::new(egui::RichText::new("Reset").size(text::MICRO))
                        .min_size(Vec2::new(0., size::CONTROL - 2.)),
                )
                .clicked()
            {
                *pts = default_pts.to_vec();
            }
        });
    });
    let w = ui.available_width();
    let h = 96.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click_and_drag());
    let painter = ui.painter();
    painter.rect_filled(rect, radius::SMALL, palette.tone(Tone::WELL));
    painter.rect_stroke(
        rect,
        radius::SMALL,
        Stroke::new(1., palette.tone(Tone::OUTLINE)),
        StrokeKind::Inside,
    );
    // Subtle 4x4 grid + diagonal identity reference.
    let grid_stroke = Stroke::new(1., palette.tone(Tone::CARD));
    for i in 1..4 {
        let f = i as f32 / 4.0;
        let x = rect.left() + f * rect.width();
        let y = rect.top() + f * rect.height();
        painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], grid_stroke);
        painter.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], grid_stroke);
    }
    painter.line_segment(
        [rect.left_bottom(), rect.right_top()],
        Stroke::new(1., palette.tone(Tone::OUTLINE)),
    );

    let to_screen = |p: [f32; 2]| {
        Pos2::new(
            rect.left() + p[0].clamp(0., 1.) * rect.width(),
            rect.bottom() - p[1].clamp(0., 1.) * rect.height(),
        )
    };
    let from_screen = |pos: Pos2| {
        [
            ((pos.x - rect.left()) / rect.width().max(1.)).clamp(0., 1.),
            ((rect.bottom() - pos.y) / rect.height().max(1.)).clamp(0., 1.),
        ]
    };

    // Handle drag / click on curve points.
    let drag_id = ui.make_persistent_id("curve-drag-idx");
    if resp.drag_started()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let hit = pts
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                to_screen(**a)
                    .distance(pos)
                    .total_cmp(&to_screen(**b).distance(pos))
            })
            .filter(|(_, p)| to_screen(**p).distance(pos) <= 10.0)
            .map(|(i, _)| i);
        let idx = if let Some(i) = hit {
            i
        } else if pts.len() < 16 {
            let np = from_screen(pos);
            pts.push(np);
            pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
            pts.iter()
                .position(|p| (p[0] - np[0]).abs() < 1e-6 && (p[1] - np[1]).abs() < 1e-6)
                .unwrap_or(0)
        } else {
            0
        };
        ui.data_mut(|d| d.insert_temp(drag_id, idx));
    }
    if resp.dragged()
        && let Some(pos) = resp.interact_pointer_pos()
        && let Some(idx) = ui.data(|d| d.get_temp::<usize>(drag_id))
        && idx < pts.len()
    {
        let np = from_screen(pos);
        let min_x = if idx == 0 {
            0.0
        } else {
            (pts[idx - 1][0] + 0.01).min(1.0)
        };
        let max_x = if idx + 1 == pts.len() {
            1.0
        } else {
            (pts[idx + 1][0] - 0.01).max(0.0)
        };
        pts[idx] = [np[0].clamp(min_x, max_x), np[1]];
    }
    if resp.secondary_clicked()
        && let Some(pos) = resp.interact_pointer_pos()
        && pts.len() > 2
        && let Some((idx, _)) = pts
            .iter()
            .enumerate()
            .filter(|(i, _)| *i > 0 && *i + 1 < pts.len())
            .find(|(_, p)| to_screen(**p).distance(pos) <= 10.0)
    {
        pts.remove(idx);
    }

    // Draw polyline across 64 samples using exact host monotone evaluation.
    let samples = 64;
    let curve_pts: Vec<Pos2> = (0..=samples)
        .map(|i| {
            let x = i as f32 / samples as f32;
            let y = eval_monotone_curve(pts, x);
            to_screen([x, y])
        })
        .collect();
    painter.add(egui::Shape::line(
        curve_pts,
        Stroke::new(1.5, palette.accent()),
    ));
    for p in pts.iter() {
        let c = to_screen(*p);
        painter.circle_filled(c, 3.5, palette.tone(Tone::BRIGHT));
        painter.circle_stroke(c, 3.5, Stroke::new(1., palette.accent()));
    }
}

fn eval_monotone_curve(pts: &[[f32; 2]], x: f32) -> f32 {
    if pts.is_empty() {
        return x;
    }
    if pts.len() == 1 || x <= pts[0][0] {
        return pts[0][1].clamp(0., 1.);
    }
    let last = pts.len() - 1;
    if x >= pts[last][0] {
        return pts[last][1].clamp(0., 1.);
    }
    let mut lo = 0;
    while lo + 1 < last && pts[lo + 1][0] < x {
        lo += 1;
    }
    let dx = (pts[lo + 1][0] - pts[lo][0]).max(1e-6);
    let t = ((x - pts[lo][0]) / dx).clamp(0., 1.);
    (pts[lo][1] * (1. - t) + pts[lo + 1][1] * t).clamp(0., 1.)
}

fn json_eq(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-6,
        _ => a == b,
    }
}

fn parse_color(v: &Value) -> Option<[f32; 3]> {
    let arr = v.as_array()?;
    if arr.len() != 3 {
        return None;
    }
    Some([
        arr[0].as_f64()? as f32,
        arr[1].as_f64()? as f32,
        arr[2].as_f64()? as f32,
    ])
}

fn parse_curve(v: &Value) -> Option<Vec<[f32; 2]>> {
    let arr = v.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for pt in arr {
        let pair = pt.as_array()?;
        if pair.len() != 2 {
            return None;
        }
        out.push([pair[0].as_f64()? as f32, pair[1].as_f64()? as f32]);
    }
    if out.len() >= 2 {
        out.sort_by(|a, b| a[0].total_cmp(&b[0]));
        Some(out)
    } else {
        None
    }
}

#[cfg(test)]
mod editor_tests;
