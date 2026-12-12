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
use crate::app::ui::design::{Tone, space};
use crate::app::ui::theme;
use crate::app::ui::widgets::{
    TrackTarget, centred_target_track, segmented, slider_with, switched_section, text_tabs,
};
use crate::develop::targeted::{Target, TargetWeights};
use crate::model::panels::Panel;
use crate::model::recipe::{Recipe, Treatment};
use eframe::egui::{self, Pos2, Rect, Vec2};

/// The mixer tab that shows one color's Hue, Saturation and Luminance, before
/// the four that show channels: [`ViewState::mixer_color`]. Lightroom calls
/// this mode Color.
const BY_COLOR: usize = 4;
/// The side of a channel's targeted adjustment button.
const TARGET: f32 = 22.;

/// The Color mode's row of swatches, one per mixer color, as a
/// [`centred_target_track`], as Color Grading chooses its wheel: the chosen
/// color ringed, and each color whose Hue, Saturation or Luminance is moved
/// marked under its dot.
fn swatches(ui: &mut egui::Ui, selected: &mut usize, hsl: &[[f32; 3]; 8]) {
    let targets: Vec<_> = BANDS
        .iter()
        .enumerate()
        .map(|(i, band)| TrackTarget {
            value: i,
            name: band,
            hover: band,
            edited: hsl[i] != [0.; 3],
        })
        .collect();
    let chosen = centred_target_track(
        ui,
        &targets,
        *selected,
        // At full color, not dimmed as the track's other glyphs are at rest:
        // the color is all that names a swatch, and dimmed ones run together.
        |painter, i, centre, _| {
            painter.circle_filled(centre, 5., band_color(i));
        },
        band_color,
    );
    if let Some(i) = chosen {
        *selected = i;
    }
}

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
    let mut switch = PanelSwitch::new(ui, r, mixer_panel);
    if switched_section(
        ui,
        step,
        mixer_title,
        &mut switch.state,
        switch.edited,
        |ui, step| {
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
                let button = Rect::from_min_size(
                    Pos2::new(heading.right() - 52., heading.top() - 4.),
                    Vec2::new(52., 24.),
                );
                // Greyed out while the mix is Auto's, as the Basic panel's Auto.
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
            // Wider than the gap under the tab line, so the tab line and Point
            // Color's dropper read with what they choose, not with this switch.
            ui.add_space(space::L);
            if view.mixer_tab == MixerTab::PointColor {
                crate::app::develop::panels::point_color_panel::point_color_panel(
                    ui,
                    step,
                    &mut r.point_colors,
                    view,
                );
                return;
            }
            // One line of tabs says what the sliders show: first one color's
            // Hue, Saturation and Luminance (Lightroom's Color mixer), then one
            // of them for every color, or all three.
            // The targeted button Hue, Sat and Lum have at the tab line's end,
            // its ring ending on the column's right edge.
            let button_left = ui.max_rect().right() - TARGET + 4.;
            let mut shown = if view.mixer_color {
                BY_COLOR
            } else {
                view.mixer_adjust
            };
            let line = ui
                .horizontal(|ui| {
                    // Across the column, as the Mixer and Point Color switch
                    // above them is, and clear of the targeted button. The
                    // span is the same in every mode, so the tabs never move
                    // as one is chosen.
                    let span = egui::Rangef::new(
                        ui.max_rect().left(),
                        (button_left - space::M).max(ui.max_rect().left()),
                    );
                    text_tabs(
                        ui,
                        &mut shown,
                        &[
                            (BY_COLOR, "Color"),
                            (0, "Hue"),
                            (1, "Sat"),
                            (2, "Lum"),
                            (3, "All"),
                        ],
                        span,
                    )
                })
                .response
                .rect;
            if shown == BY_COLOR {
                view.mixer_color = true;
            } else {
                view.mixer_color = false;
                view.mixer_adjust = shown;
            }
            if view.mixer_color {
                // Clear of the tab line, so the chosen dot's ring doesn't sit
                // against the chosen tab's bar right above it.
                ui.add_space(space::M);
                swatches(ui, &mut view.selected_band, &r.hsl);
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
                let all = view.mixer_adjust == 3;
                let channel_tip = |c: usize| {
                    let name = ["hue", "saturation", "luminance"][c];
                    format!(
                        "Targeted adjustment: drag up or down on the photo to change its color's {name} · {}",
                        targeted_shortcut(["H", "S", "L"][c])
                    )
                };
                // One channel's targeted button at the tabs' end, its ring
                // ending on the column's right edge; All gives each channel's
                // heading its own.
                if !all {
                    let button = Rect::from_min_size(
                        Pos2::new(button_left, line.center().y - TARGET / 2.),
                        Vec2::splat(TARGET),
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
                let channels = if all {
                    0..3
                } else {
                    view.mixer_adjust..view.mixer_adjust + 1
                };
                for c in channels {
                    let target = hsl_target(c);
                    if all {
                        let heading = subheading(ui, ["Hue", "Saturation", "Luminance"][c]);
                        let button = Rect::from_min_size(
                            Pos2::new(heading.right() - 24., heading.top() - 3.),
                            Vec2::splat(22.),
                        );
                        if target_button(
                            ui,
                            button,
                            view.is(Tool::Targeted(target)),
                            &channel_tip(c),
                        ) {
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
                        highlight_targeted(
                            ui,
                            row.response.rect,
                            moving.map_or(0., |w| w.shares[i]),
                        );
                    }
                }
            }
        },
    ) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;

    /// Lays out the swatch row in a column `width` wide starting at x = 24 and
    /// returns each swatch's bounds.
    fn cells(width: f32) -> Vec<Rect> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut selected = 0;
        let hsl = [[0.; 3]; 8];
        let mut update = None;
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 200.))),
                    ..Default::default()
                },
                |ui| {
                    let column = Rect::from_min_size(Pos2::new(24., 10.), Vec2::new(width, 40.));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                        swatches(ui, &mut selected, &hsl);
                    });
                },
            );
            output.textures_delta.clear();
            update = output.platform_output.accesskit_update;
        }
        let tree = update.expect("accesskit is on");
        BANDS
            .iter()
            .map(|band| {
                let b = tree
                    .nodes
                    .iter()
                    .find(|(_, n)| n.label() == Some(*band) && n.role() == Role::RadioButton)
                    .and_then(|(_, n)| n.bounds())
                    .unwrap_or_else(|| panic!("no {band} swatch"));
                Rect::from_min_max(
                    Pos2::new(b.x0 as f32, b.y0 as f32),
                    Pos2::new(b.x1 as f32, b.y1 as f32),
                )
            })
            .collect()
    }

    /// The swatches are centred in the column, as Color Grading's views are
    /// over their wheels, at the track's own pitch in a wide panel; a narrow
    /// one squeezes them to fit.
    #[test]
    fn the_swatches_are_centred_and_squeeze_to_fit() {
        use crate::app::ui::widgets::{TRACK_INSET, TRACK_TARGET};
        let last = BANDS.len() - 1;
        let wide = cells(400.);
        let middle = (wide[0].left() + wide[last].right()) / 2.;
        assert!((middle - (24. + 200.)).abs() < 0.5, "{middle}");
        for cell in &wide {
            assert!((cell.width() - TRACK_TARGET.x).abs() < 0.5, "{cell:?}");
        }
        let narrow = cells(160.);
        assert!(
            narrow[0].left() - TRACK_INSET >= 24. - 0.5,
            "{:?}",
            narrow[0]
        );
        assert!(
            narrow[last].right() + TRACK_INSET <= 24. + 160. + 0.5,
            "{:?}",
            narrow[last]
        );
    }
}
