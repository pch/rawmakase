//! The Color Mixer panel (HSL, Color and Point Color), or the B&W panel in its
//! place whenever the photo renders black & white, by its Treatment or by a
//! black & white profile.
use super::super::{
    BANDS, PanelSwitch, band_color, highlight_targeted, hsl_gradient, subheading, targeted_shortcut,
};
use super::Action;
use crate::app::develop::state::{MixerTab, PhotoColorSource, Tool, ViewState};
use crate::app::develop::step_name::StepName;
use crate::app::develop::tools::targeted_tool::{hsl_target, target_button};
use crate::app::ui::design::{Tone, radius, size, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{segmented, slider_with, switched_section};
use crate::develop::targeted::{Target, TargetWeights};
use crate::model::panels::Panel;
use crate::model::recipe::{Recipe, Treatment};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// Draws the panel. `photo` measures the Auto black & white mix; `targeted` is
/// what a Targeted Adjustment Tool drag is moving.
pub(in crate::app::develop::panels::inspector) fn show(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    photo: &PhotoColorSource<'_>,
    targeted: Option<TargetWeights>,
    palette: &theme::Palette,
) -> Vec<Action> {
    let mut actions = Vec::new();
    // The B&W panel replaces the Color Mixer whenever the photo renders black &
    // white, by its Treatment or by a black & white profile.
    let black_white = r.treatment() == Treatment::BlackWhite;
    let (mixer_title, mixer_panel) = if black_white {
        ("B&W", Panel::BlackWhiteMix)
    } else {
        ("Color Mixer", Panel::ColorMixer)
    };
    let mut switch = PanelSwitch::new(r, mixer_panel);
    if switched_section(ui, step, mixer_title, &mut switch.state, |ui, step| {
        if black_white {
            let heading = subheading(ui, "Black & White Mix");
            // Measured (once) only while this panel is open.
            let auto_mix = photo
                .spread(r)
                .zip(photo.metadata)
                .map(|(spread, metadata)| {
                    crate::develop::AutoMix {
                        spread: &spread,
                        metadata,
                    }
                    .for_recipe(r)
                });
            let button = Rect::from_center_size(
                Pos2::new(heading.right() - 26., heading.center().y),
                Vec2::new(52., size::ROW),
            );
            // Greyed out while the mix is Auto's, as the Basic panel's Auto.
            let enabled = auto_mix.is_some_and(|mix| mix != r.effects.gray_mix);
            let mut auto_ui = ui.new_child(egui::UiBuilder::new().max_rect(button));
            let auto = auto_ui.add_enabled(enabled, egui::Button::new("Auto").small());
            if auto
                .on_hover_text("Set the mix from the photo's colors")
                .on_disabled_hover_text("The Auto mix is applied")
                .clicked()
            {
                actions.push(Action::AutoMix);
            }
            let target = Rect::from_center_size(
                Pos2::new(
                    button.left() - space::S - size::ROW / 2.,
                    heading.center().y,
                ),
                Vec2::splat(size::ROW),
            );
            if target_button(
                ui,
                target,
                view.is(Tool::Targeted(Target::BlackWhite)),
                &format!(
                    "Targeted adjustment: drag up or down on the photo to brighten or darken its color · {}",
                    targeted_shortcut("G")
                ),
            ) {
                actions.push(Action::Targeted(Target::BlackWhite));
            }
            let moving = targeted.filter(|w| w.target == Target::BlackWhite);
            for (i, name) in BANDS.iter().enumerate() {
                let row = ui.push_id(("bw", i), |ui| {
                    slider_with(
                        ui,
                        step,
                        name,
                        &mut r.effects.gray_mix[i],
                        -1. ..=1.,
                        0.,
                        None,
                        Some((palette.tone(Tone::FIELD), band_color(i))),
                    )
                });
                highlight_targeted(ui, row.response.rect, moving.map_or(0., |w| w.shares[i]));
            }
            return;
        }
        // Lightroom's tabs: the HSL and Color mixer, and Point Color.
        ui.horizontal(|ui| {
            let w = ui.available_width();
            segmented(
                ui,
                &mut view.mixer_tab,
                &[
                    (MixerTab::Mixer, "Mixer"),
                    (MixerTab::PointColor, "Point Color"),
                ],
                w,
            );
        });
        if view.mixer_tab == MixerTab::PointColor {
            let picking = view.is(Tool::PointColor);
            if crate::app::develop::panels::point_color_panel::point_color_panel(
                ui,
                step,
                &mut r.point_colors,
                &mut view.point_color,
                "Point Color",
                picking,
            ) {
                view.toggle(Tool::PointColor);
            }
            return;
        }
        ui.add_space(space::XS);
        if view.mixer_color {
            let (row, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), size::MENU), Sense::hover());
            let band_name = BANDS[view.selected_band];
            ui.painter().text(
                Pos2::new(row.left(), row.center().y),
                egui::Align2::LEFT_CENTER,
                band_name,
                egui::FontId::proportional(text::LABEL),
                palette.tone(Tone::SECONDARY),
            );
            let mut right_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(row)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
            );
            mixer_view_toggle(&mut right_ui, &mut view.mixer_color, palette);
            ui.add_space(space::XS);
            let width = ui.available_width();
            let (strip, _) = ui.allocate_exact_size(Vec2::new(width, 28.), Sense::hover());
            let cell = width / BANDS.len() as f32;
            let dot = if cell < 24. { 6.5 } else { 7. };
            let ring = if cell < 24. { 9. } else { 10. };
            let circle_y = strip.top() + 11.;
            let mod_y = strip.bottom() - 2.;
            for (i, band) in BANDS.iter().enumerate() {
                let x0 = strip.left() + cell * i as f32;
                let rect = Rect::from_min_max(
                    Pos2::new(x0, strip.top()),
                    Pos2::new(x0 + cell, strip.bottom()),
                );
                let response = ui.interact(rect, ui.id().with(("swatch", i)), Sense::click());
                let center = Pos2::new(rect.center().x, circle_y);
                ui.painter().circle_filled(center, dot, band_color(i));
                if view.selected_band == i {
                    ui.painter().circle_stroke(
                        center,
                        ring,
                        Stroke::new(1.5, palette.tone(Tone::TEXT)),
                    );
                } else if response.hovered() {
                    ui.painter().circle_stroke(
                        center,
                        ring,
                        Stroke::new(1., palette.tone(Tone::OUTLINE_STRONG)),
                    );
                }
                if r.hsl[i].iter().any(|&v| v.abs() > 1e-4) {
                    ui.painter().circle_filled(
                        Pos2::new(center.x, mod_y),
                        1.5,
                        palette.tone(Tone::LABEL),
                    );
                }
                let enabled = ui.is_enabled();
                let selected = view.selected_band == i;
                response.widget_info(move || {
                    egui::WidgetInfo::selected(
                        egui::WidgetType::RadioButton,
                        enabled,
                        selected,
                        *band,
                    )
                });
                if response.on_hover_text(*band).clicked() {
                    view.selected_band = i;
                }
            }
            let i = view.selected_band;
            ui.push_id(("hsl", i), |ui| {
                for (c, name) in ["Hue", "Saturation", "Luminance"].into_iter().enumerate() {
                    slider_with(
                        ui,
                        step,
                        name,
                        &mut r.hsl[i][c],
                        -1. ..=1.,
                        0.,
                        None,
                        Some(hsl_gradient(palette, i, c)),
                    );
                }
            });
        } else {
            let channel_tip = |c: usize| {
                let name = ["hue", "saturation", "luminance"][c];
                format!(
                    "Targeted adjustment: drag up or down on the photo to change its color's {name} · {}",
                    targeted_shortcut(["H", "S", "L"][c])
                )
            };
            const ADJUST: [(usize, &str); 4] = [(0, "Hue"), (1, "Sat"), (2, "Lum"), (3, "All")];
            // Keep channel tabs, view toggle and trailing TAT on one calm row
            // at default panel widths; stack onto two rows when very narrow.
            let single_row = ui.available_width() >= 230.;
            if single_row {
                let (row, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), size::MENU),
                    Sense::hover(),
                );
                let mut left_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(row)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                mixer_channel_tabs(&mut left_ui, &mut view.mixer_adjust, &ADJUST, palette);
                let mut right_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(row)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                // Keep `Color | HSL` flush with the right edge in both views
                // and on `All`, placing the targeted tool just to its left.
                mixer_view_toggle(&mut right_ui, &mut view.mixer_color, palette);
                if view.mixer_adjust < 3 {
                    right_ui.add_space(space::S);
                    let (button, _) =
                        right_ui.allocate_exact_size(Vec2::splat(size::ROW), Sense::hover());
                    let target = hsl_target(view.mixer_adjust);
                    if target_button(
                        &mut right_ui,
                        button,
                        view.is(Tool::Targeted(target)),
                        &channel_tip(view.mixer_adjust),
                    ) {
                        actions.push(Action::Targeted(target));
                    }
                }
            } else {
                let (top_row, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), size::ROW),
                    Sense::hover(),
                );
                let mut right_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(top_row)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                );
                mixer_view_toggle(&mut right_ui, &mut view.mixer_color, palette);
                let (tab_row, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), size::MENU),
                    Sense::hover(),
                );
                let mut left_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(tab_row)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                mixer_channel_tabs(&mut left_ui, &mut view.mixer_adjust, &ADJUST, palette);
                if view.mixer_adjust < 3 {
                    let button = Rect::from_center_size(
                        Pos2::new(tab_row.right() - size::ROW / 2., tab_row.center().y),
                        Vec2::splat(size::ROW),
                    );
                    let target = hsl_target(view.mixer_adjust);
                    if target_button(
                        ui,
                        button,
                        view.is(Tool::Targeted(target)),
                        &channel_tip(view.mixer_adjust),
                    ) {
                        actions.push(Action::Targeted(target));
                    }
                }
            }
            let all = view.mixer_adjust == 3;
            let channels = if all {
                0..3
            } else {
                view.mixer_adjust..view.mixer_adjust + 1
            };
            for c in channels {
                let target = hsl_target(c);
                if all {
                    let heading = subheading(ui, ["Hue", "Saturation", "Luminance"][c]);
                    let button = Rect::from_center_size(
                        Pos2::new(heading.right() - size::ROW / 2., heading.center().y),
                        Vec2::splat(size::ROW),
                    );
                    if target_button(ui, button, view.is(Tool::Targeted(target)), &channel_tip(c)) {
                        actions.push(Action::Targeted(target));
                    }
                }
                let moving = targeted.filter(|w| w.target == target);
                for (i, name) in BANDS.iter().enumerate() {
                    let row = ui.push_id(("hsl-all", c, i), |ui| {
                        slider_with(
                            ui,
                            step,
                            name,
                            &mut r.hsl[i][c],
                            -1. ..=1.,
                            0.,
                            None,
                            Some(hsl_gradient(palette, i, c)),
                        );
                    });
                    highlight_targeted(ui, row.response.rect, moving.map_or(0., |w| w.shares[i]));
                }
            }
        }
    }) {
        if black_white {
            r.effects.gray_mix = [0.; 8];
        } else {
            // Both tabs: the mixer and Point Color.
            r.hsl = [[0.; 3]; 8];
            r.point_colors.clear();
        }
    }
    switch.finish(r);
    actions
}

/// Quiet borderless view switch between `Color` (swatches) and `HSL` (channels),
/// visually subordinate to the top-level `[Mixer | Point Color]` segmented bar.
fn mixer_view_toggle(ui: &mut egui::Ui, mixer_color: &mut bool, palette: &theme::Palette) {
    ui.spacing_mut().item_spacing.x = space::XXS;
    // Right-to-left caller places HSL at the right edge and Color to its left.
    for (is_color, label) in [(false, "HSL"), (true, "Color")] {
        let active = *mixer_color == is_color;
        let font = egui::FontId::proportional(text::SMALL);
        let galley = ui
            .painter()
            .layout_no_wrap(label.into(), font, palette.tone(Tone::TEXT));
        let width = (galley.size().x + space::M * 2.).ceil();
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, size::ROW), Sense::click());
        let fill = if active {
            palette.tone(Tone::FIELD)
        } else if response.hovered() {
            palette.tone(Tone::CARD)
        } else {
            Color32::TRANSPARENT
        };
        let ink = palette.tone(if active {
            Tone::BRIGHT
        } else if response.hovered() {
            Tone::TEXT
        } else {
            Tone::SECONDARY
        });
        if fill != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, radius::CONTROL, fill);
        }
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(text::SMALL),
            ink,
        );
        let enabled = ui.is_enabled();
        response.widget_info(move || {
            egui::WidgetInfo::selected(egui::WidgetType::RadioButton, enabled, active, label)
        });
        if response.clicked() {
            *mixer_color = is_color;
        }
    }
}

/// Quiet borderless text tabs (`Hue  Sat  Lum  All`) for the Color Mixer's HSL
/// view, marking the active tab with bright ink and a crisp underline.
fn mixer_channel_tabs(
    ui: &mut egui::Ui,
    selected: &mut usize,
    tabs: &[(usize, &str)],
    palette: &theme::Palette,
) {
    ui.spacing_mut().item_spacing.x = space::M;
    for &(index, label) in tabs {
        let active = *selected == index;
        let font = egui::FontId::proportional(text::LABEL);
        let galley =
            ui.painter()
                .layout_no_wrap(label.into(), font.clone(), palette.tone(Tone::TEXT));
        let text_w = galley.size().x;
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(text_w.ceil(), size::MENU), Sense::click());
        let ink = palette.tone(if active {
            Tone::BRIGHT
        } else if response.hovered() {
            Tone::TEXT
        } else {
            Tone::SECONDARY
        });
        ui.painter()
            .text(rect.center(), egui::Align2::CENTER_CENTER, label, font, ink);
        if active {
            let y = rect.bottom() - 2.;
            ui.painter().hline(
                rect.left()..=rect.right(),
                y,
                Stroke::new(1.5, palette.tone(Tone::TEXT)),
            );
        }
        let enabled = ui.is_enabled();
        response.widget_info(move || {
            egui::WidgetInfo::selected(egui::WidgetType::RadioButton, enabled, active, label)
        });
        if response.clicked() {
            *selected = index;
        }
    }
}
