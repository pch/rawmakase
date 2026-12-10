//! The Color Mixer panel (HSL, Color and Point Color), or the B&W panel in its
//! place whenever the photo renders black & white, by its Treatment or by a
//! black & white profile.
use super::super::{
    BANDS, PanelSwitch, band_color, control_row, favorites, highlight_targeted, hsl_gradient,
    stacked_control, subheading, targeted_shortcut,
};
use super::Action;
use crate::app::develop::state::{MixerTab, PhotoColorSource, Tool, ViewState};
use crate::app::develop::step_name::StepName;
use crate::app::develop::tools::targeted_tool::{hsl_target, target_button};
use crate::app::ui::design::{Tone, space};
use crate::app::ui::theme;
use crate::app::ui::widgets::{
    control_left, segmented, segments_fit, slider_with, switched_section,
};
use crate::develop::targeted::{Target, TargetWeights};
use crate::model::panels::Panel;
use crate::model::recipe::{Recipe, Treatment};
use eframe::egui::{self, Pos2, Rect, Sense, Stroke, Vec2};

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
        show_body(ui, step, r, view, photo, targeted, palette, &mut actions);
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

/// Draws the Color Mixer or Black & White Mix body, shared with Favorites.
#[allow(clippy::too_many_arguments)]
pub(in crate::app::develop::panels::inspector) fn show_body(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    photo: &PhotoColorSource,
    targeted: Option<TargetWeights>,
    palette: &theme::Palette,
    actions: &mut Vec<Action>,
) {
    let black_white = r.treatment() == Treatment::BlackWhite;
    if black_white {
        show_bw_mix(ui, step, r, view, photo, targeted, palette, actions);
        return;
    }
    // Lightroom's tabs: the HSL and Color mixer, and Point Color.
    let tabs_row = ui.horizontal(|ui| {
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
    favorites::favorite_menu(
        ui,
        tabs_row.response.rect,
        &mut view.favorites,
        if view.mixer_tab == MixerTab::PointColor {
            crate::session::FavoriteControl::PointColor
        } else {
            crate::session::FavoriteControl::ColorMixer
        },
    );
    if view.mixer_tab == MixerTab::PointColor {
        crate::app::develop::panels::point_color_panel::point_color_panel(
            ui,
            step,
            &mut r.point_colors,
            view,
        );
        return;
    }
    let mixer_row = ui.scope(|ui| {
        control_row(ui, "Mixer", |ui| {
            let w = ui.available_width();
            segmented(
                ui,
                &mut view.mixer_color,
                &[(false, "HSL"), (true, "Color")],
                w,
            );
        });
    });
    favorites::favorite_menu(
        ui,
        mixer_row.response.rect,
        &mut view.favorites,
        crate::session::FavoriteControl::ColorMixer,
    );
    if view.mixer_color {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            let cell = (ui.available_width() / BANDS.len() as f32).min(27.);
            let dot = if cell < 24. { 6.5 } else { 7. };
            let ring = if cell < 24. { 9. } else { 10. };
            for (i, band) in BANDS.iter().enumerate() {
                let (rect, response) = ui.allocate_exact_size(Vec2::new(cell, 27.), Sense::click());
                ui.painter()
                    .circle_filled(rect.center(), dot, band_color(i));
                if view.selected_band == i {
                    ui.painter().circle_stroke(
                        rect.center(),
                        ring,
                        Stroke::new(1.5, palette.tone(Tone::TEXT)),
                    );
                }
                if response.on_hover_text(*band).clicked() {
                    view.selected_band = i;
                }
            }
        });
        let i = view.selected_band;
        ui.push_id(("hsl", i), |ui| {
            for (c, name) in ["Hue", "Saturation", "Luminance"].into_iter().enumerate() {
                let row = ui.scope(|ui| {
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
                favorites::favorite_menu(
                    ui,
                    row.response.rect,
                    &mut view.favorites,
                    favorites::hsl_band_favorite(c, i),
                );
            }
        });
    } else {
        let all = view.mixer_adjust == 3;
        let channel_tip = |c: usize| {
            let name = ["hue", "saturation", "luminance"][c];
            format!(
                "Targeted adjustment: drag up or down on the photo to change its color's {name} · {}",
                targeted_shortcut(["H", "S", "L"][c])
            )
        };
        const ADJUST: [(usize, &str); 4] = [(0, "Hue"), (1, "Sat"), (2, "Lum"), (3, "All")];
        let inline = {
            let room = ui.available_width() - control_left(ui) - 22. - space::S;
            let probe = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(
                ui.cursor().min,
                Vec2::new(room.max(0.), 22.),
            )));
            segments_fit(&probe, &ADJUST.map(|(_, label)| label))
        };
        let adjust = |ui: &mut egui::Ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            if !all {
                let (button, _) = ui.allocate_exact_size(Vec2::new(22., 22.), Sense::hover());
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
            let w = ui.available_width();
            segmented(ui, &mut view.mixer_adjust, &ADJUST, w);
        };
        let adjust_row = ui.scope(|ui| {
            if inline {
                control_row(ui, "Adjust", adjust);
            } else {
                stacked_control(ui, "Adjust", adjust);
            }
        });
        let tab_fav = match view.mixer_adjust {
            0 => crate::session::FavoriteControl::HslHue,
            1 => crate::session::FavoriteControl::HslSaturation,
            2 => crate::session::FavoriteControl::HslLuminance,
            _ => crate::session::FavoriteControl::ColorMixer,
        };
        favorites::favorite_menu(ui, adjust_row.response.rect, &mut view.favorites, tab_fav);
        // Again after the tabs, which may have just changed.
        let all = view.mixer_adjust == 3;
        let channels = if all {
            0..3
        } else {
            view.mixer_adjust..view.mixer_adjust + 1
        };
        const CHANNEL_FAVS: [crate::session::FavoriteControl; 3] = [
            crate::session::FavoriteControl::HslHue,
            crate::session::FavoriteControl::HslSaturation,
            crate::session::FavoriteControl::HslLuminance,
        ];
        for c in channels {
            let target = hsl_target(c);
            if all {
                let heading = subheading(ui, ["Hue", "Saturation", "Luminance"][c]);
                favorites::favorite_menu(ui, heading, &mut view.favorites, CHANNEL_FAVS[c]);
                let button = Rect::from_min_size(
                    Pos2::new(heading.right() - 24., heading.top() - 3.),
                    Vec2::splat(22.),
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
                favorites::favorite_menu(
                    ui,
                    row.response.rect,
                    &mut view.favorites,
                    favorites::hsl_band_favorite(c, i),
                );
            }
        }
    }
}

/// Draws the Black & White Mix controls, shared with Favorites.
#[allow(clippy::too_many_arguments)]
pub(in crate::app::develop::panels::inspector) fn show_bw_mix(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    photo: &PhotoColorSource,
    targeted: Option<TargetWeights>,
    palette: &theme::Palette,
    actions: &mut Vec<Action>,
) {
    let heading = subheading(ui, "Black & White Mix");
    favorites::favorite_menu(
        ui,
        heading,
        &mut view.favorites,
        crate::session::FavoriteControl::BlackWhiteMix,
    );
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
    let button = Rect::from_min_size(
        Pos2::new(heading.right() - 52., heading.top() - 4.),
        Vec2::new(52., 24.),
    );
    let enabled = auto_mix.is_some_and(|mix| mix != r.effects.gray_mix);
    let auto = ui
        .scope_builder(egui::UiBuilder::new().max_rect(button), |ui| {
            ui.add_enabled(enabled, egui::Button::new("Auto").small())
        })
        .inner;
    if auto
        .on_hover_text("Set the mix from the photo's colors")
        .on_disabled_hover_text("The Auto mix is applied")
        .clicked()
    {
        actions.push(Action::AutoMix);
    }
    let target = Rect::from_min_size(
        Pos2::new(button.left() - 28., button.top() + 1.),
        Vec2::splat(22.),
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
        favorites::favorite_menu(
            ui,
            row.response.rect,
            &mut view.favorites,
            favorites::bw_band_favorite(i),
        );
    }
}

/// Draws all 8 sliders for one HSL channel (`0`=Hue, `1`=Sat, `2`=Lum), for Favorites.
pub(in crate::app::develop::panels::inspector) fn show_hsl_channel(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    channel: usize,
    targeted: Option<TargetWeights>,
    palette: &theme::Palette,
) {
    let title = ["HSL Hue", "HSL Saturation", "HSL Luminance"][channel];
    subheading(ui, title);
    let target = hsl_target(channel);
    let moving = targeted.filter(|w| w.target == target);
    for (i, name) in BANDS.iter().enumerate() {
        let row = ui.push_id(("hsl-fav-chan", channel, i), |ui| {
            slider_with(
                ui,
                step,
                name,
                &mut r.hsl[i][channel],
                -1. ..=1.,
                0.,
                None,
                Some(hsl_gradient(palette, i, channel)),
            );
        });
        highlight_targeted(ui, row.response.rect, moving.map_or(0., |w| w.shares[i]));
    }
}

/// Draws a single HSL color band slider with a disambiguated label, for Favorites.
#[allow(clippy::too_many_arguments)]
pub(in crate::app::develop::panels::inspector) fn show_hsl_band(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    channel: usize,
    band: usize,
    label: &str,
    targeted: Option<TargetWeights>,
    palette: &theme::Palette,
) {
    let target = hsl_target(channel);
    let moving = targeted.filter(|w| w.target == target);
    let row = ui.push_id(("hsl-fav-band", channel, band), |ui| {
        slider_with(
            ui,
            step,
            label,
            &mut r.hsl[band][channel],
            -1. ..=1.,
            0.,
            None,
            Some(hsl_gradient(palette, band, channel)),
        );
    });
    highlight_targeted(ui, row.response.rect, moving.map_or(0., |w| w.shares[band]));
}

/// Draws a single Black & White Mix band slider with a disambiguated label, for Favorites.
pub(in crate::app::develop::panels::inspector) fn show_bw_band(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    band: usize,
    label: &str,
    targeted: Option<TargetWeights>,
    palette: &theme::Palette,
) {
    let moving = targeted.filter(|w| w.target == Target::BlackWhite);
    let row = ui.push_id(("bw-fav-band", band), |ui| {
        slider_with(
            ui,
            step,
            label,
            &mut r.effects.gray_mix[band],
            -1. ..=1.,
            0.,
            None,
            Some((palette.tone(Tone::FIELD), band_color(band))),
        );
    });
    highlight_targeted(ui, row.response.rect, moving.map_or(0., |w| w.shares[band]));
}
