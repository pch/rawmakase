//! The Tone Curve panel: Parametric and Point curves, Refine Saturation and
//! Levels.
use super::super::{
    PanelSwitch, highlight_targeted, stacked_control, subheading, targeted_shortcut,
};
use super::Action;
use crate::app::develop::panels::curve_menu::{CurveChoice, CurveTarget};
use crate::app::develop::state::{Tool, ViewState};
use crate::app::develop::step_name::StepName;
use crate::app::develop::tools::targeted_tool::CurveGrab;
use crate::app::develop::tools::targeted_tool::target_button;
use crate::app::ui::design::{Tone, size, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::PhotoMarks;
use crate::app::ui::widgets::{
    CURVE_CHANNEL_NAMES, CURVE_CHANNELS_WIDTH, CurveMenu, CurveMenuChoice, curve_channels,
    parametric_curve_ui, segmented, segments_fit, set_edit_context, setting_slider, slider,
    switched_section, tone_curve_ui,
};
use crate::color::curve::ToneCurve;
use crate::develop::targeted::{CurveMode, Target, curve_input_value};
use crate::model::panels::Panel;
use crate::model::params::ParameterId;
use crate::model::recipe::Recipe;
use crate::presets::curves::SavedCurve;
use eframe::egui::{self, Pos2, Sense, Stroke, Vec2};

/// What the Tone Curve panel draws behind its curve: the input histogram and,
/// while the pointer hovers over the photo, the encoded RGB entering the curves
/// there.
pub(in crate::app::develop::panels::inspector) struct CurveBackdrop {
    pub histogram: [[u32; 256]; 3],
    pub hover_rgb: Option<[f32; 3]>,
    /// How far the curves' axes and the histogram's go ([`Recipe::curve_top`]).
    pub top: f32,
}

/// Draws the panel over `backdrop` (the curve input histogram and optional
/// photo-hover pixel), asked for only while the panel is open. `targeted` is
/// the Targeted Adjustment Tool drag under way,
/// `saved_curves` the Point Curve menu's own.
pub(in crate::app::develop::panels::inspector) fn show(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    backdrop: impl FnOnce() -> CurveBackdrop,
    targeted: Option<CurveGrab>,
    saved_curves: &[SavedCurve],
) -> Vec<Action> {
    let mut actions = Vec::new();
    let mut switch = PanelSwitch::new(r, Panel::ToneCurve);
    if switched_section(ui, step, "Tone Curve", &mut switch.state, |ui, step| {
        // One toolbar: the curve's kind, the point curve's channel dots (or on
        // a second row when the panel is too narrow), and the targeted tool
        // anchored at the trailing right edge.
        let mut channels_below = false;
        let tip = if view.parametric_curve {
            format!(
                "Targeted adjustment: drag up or down on the photo to move the region of the tone curve there · {}",
                targeted_shortcut("T")
            )
        } else {
            let channel_name = CURVE_CHANNEL_NAMES[view.selected_curve.min(3)];
            format!(
                "Targeted adjustment: drag up or down on the photo to adjust the {channel_name} curve there · {}",
                targeted_shortcut("T")
            )
        };
        const TARGET_SIZE: f32 = 22.;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            // Reserve the trailing target button first; keep channel dots
            // inline too whenever all three fit on one row.
            let after_target = (ui.available_width() - TARGET_SIZE - space::S).max(0.);
            let inline_channels = !view.parametric_curve && {
                let room_with_dots = (after_target - CURVE_CHANNELS_WIDTH - space::S).max(0.);
                let probe =
                    ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                        ui.cursor().min,
                        Vec2::new(room_with_dots, TARGET_SIZE),
                    )));
                segments_fit(&probe, &["Parametric", "Point"])
            };
            channels_below = !view.parametric_curve && !inline_channels;
            let room = if inline_channels {
                (after_target - CURVE_CHANNELS_WIDTH - space::S).max(0.)
            } else {
                after_target
            };
            ui.allocate_ui(Vec2::new(room, TARGET_SIZE), |ui| {
                segmented(
                    ui,
                    &mut view.parametric_curve,
                    &[(true, "Parametric"), (false, "Point")],
                    room.min(132.),
                );
            });
            let trailing = if inline_channels {
                CURVE_CHANNELS_WIDTH + space::S + TARGET_SIZE
            } else {
                TARGET_SIZE
            };
            ui.add_space((ui.available_width() - trailing).max(0.));
            if inline_channels {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.;
                    curve_channels(ui, &mut view.selected_curve);
                });
            }
            let (button, _) = ui.allocate_exact_size(Vec2::splat(TARGET_SIZE), Sense::hover());
            if target_button(ui, button, view.is(Tool::Targeted(Target::ToneCurve)), &tip) {
                actions.push(Action::Targeted(Target::ToneCurve));
            }
        });
        if channels_below {
            ui.add_space(space::XS);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - CURVE_CHANNELS_WIDTH).max(0.));
                ui.spacing_mut().item_spacing.x = 0.;
                curve_channels(ui, &mut view.selected_curve);
            });
        }
        ui.add_space(space::M);
        let backdrop = backdrop();
        let top = backdrop.top;
        if view.parametric_curve {
            let moving = targeted
                .and_then(|g| g.action.weights().copied())
                .filter(|w| w.target == Target::ToneCurve);
            let hover = backdrop
                .hover_rgb
                .map(|rgb| curve_input_value(rgb, CurveMode::Parametric, r, top));
            let (marks, _) = photo_marks(hover, targeted, CurveMode::Parametric, None);
            parametric_curve_ui(
                ui,
                &mut r.effects,
                &backdrop.histogram,
                moving.and_then(|w| (0..4).find(|i| w.shares[*i] > 0.)),
                marks,
                top,
            );
            subheading(ui, "Region");
            // Lightroom lists them lightest first.
            for (i, id) in ParameterId::PARAMETRIC.into_iter().enumerate().rev() {
                let row = ui.push_id(("parametric", i), |ui| {
                    setting_slider(ui, step, id, id.value_mut(r), 0.)
                });
                highlight_targeted(ui, row.response.rect, moving.map_or(0., |w| w.shares[i]));
            }
        } else {
            let menu = CurveMenu {
                any_changed: point_curves(r).iter().any(|c| **c != ToneCurve::default()),
                copied: view.copied_curve.as_ref().map(|(from, _)| *from),
            };
            let channel = view.selected_curve;
            let mode = CurveMode::Point(channel);
            let hover = backdrop
                .hover_rgb
                .map(|rgb| curve_input_value(rgb, mode, r, top));
            let (marks, active_point) =
                photo_marks(hover, targeted, mode, Some(point_curves(r)[channel]));
            let chosen = ui
                .push_id(channel, |ui| {
                    tone_curve_ui(
                        ui,
                        point_curves(r)[channel],
                        &backdrop.histogram,
                        channel,
                        menu,
                        marks,
                        active_point,
                        top,
                    )
                })
                .inner;
            if let Some(choice) = chosen {
                curve_menu_choice(step, r, view, choice);
            }
            // Lightroom's Point Curve menu: the built-in curves, saved ones, Save….
            use crate::presets::curves::ShownCurve;
            let chosen = ShownCurve::of(r, saved_curves);
            let shown = chosen.name(saved_curves).to_string();
            stacked_control(ui, "Point Curve", |ui| {
                crate::app::ui::widgets::named_menu(
                    crate::app::ui::widgets::dropdown_of_height(
                        ui,
                        "point-curve",
                        crate::app::ui::design::size::MENU,
                    )
                    .width(ui.available_width())
                    .selected_text(&shown)
                    .show_ui(ui, |ui| {
                        use crate::presets::curves::BuiltinCurve;
                        for curve in BuiltinCurve::ALL {
                            if ui
                                .selectable_label(
                                    chosen == ShownCurve::Builtin(curve),
                                    curve.name(),
                                )
                                .clicked()
                            {
                                actions.push(Action::Curve(CurveChoice::Builtin(
                                    CurveTarget::Global,
                                    curve,
                                )));
                            }
                        }
                        if !saved_curves.is_empty() {
                            ui.separator();
                        }
                        for (i, saved) in saved_curves.iter().enumerate() {
                            if ui
                                .selectable_label(chosen == ShownCurve::Saved(i), &saved.name)
                                .clicked()
                            {
                                actions.push(Action::Curve(CurveChoice::Saved(
                                    CurveTarget::Global,
                                    saved.clone(),
                                )));
                            }
                        }
                        ui.separator();
                        if ui
                            .selectable_label(false, "Save…")
                            .on_hover_text("Save the RGB, Red, Green and Blue curves under a name")
                            .clicked()
                        {
                            actions.push(Action::Curve(CurveChoice::Save(CurveTarget::Global)));
                        }
                    }),
                    "Point Curve",
                );
            });
            // Lightroom's Refine Saturation, under the RGB point curve it acts on;
            // the channel curves keep the same height so nothing below moves.
            subheading(ui, "Refine");
            // Camera Raw renders 101–200 as 100: shown there, and kept as imported
            // until the slider is moved.
            let mut shown = r.curve_saturation.min(1.);
            let before = shown;
            ui.add_enabled_ui(view.selected_curve == 0, |ui| {
                setting_slider(ui, step, ParameterId::CurveSaturation, &mut shown, 1.);
            });
            if shown != before {
                r.curve_saturation = shown;
            }
        }
        let levels_modified = r.black_point != 0. || r.white_point != 1. || r.midtone != 1.;
        let levels_open = collapsible_subheading(
            ui,
            "Levels",
            &mut view.levels_open,
            &mut view.levels_was_modified,
            levels_modified,
        );
        if levels_open {
            slider(
                ui,
                step,
                "Black point",
                &mut r.black_point,
                0. ..=r.white_point - 0.01,
                0.,
            );
            slider(
                ui,
                step,
                "White point",
                &mut r.white_point,
                r.black_point + 0.01..=1.,
                1.,
            );
            setting_slider(ui, step, ParameterId::Midtone, &mut r.midtone, 1.);
        }
    }) {
        r.black_point = 0.;
        r.white_point = 1.;
        r.midtone = 1.;
        r.curve = Recipe::default().curve;
        r.effects.channels = std::array::from_fn(|_| Default::default());
        r.curve_saturation = 1.;
        r.effects.parametric = [0.; 4];
    }
    switch.finish(r);
    actions
}

/// The point curves, RGB first, then Red, Green and Blue.
fn point_curves(r: &mut Recipe) -> [&mut ToneCurve; 4] {
    let [red, green, blue] = &mut r.effects.channels;
    [&mut r.curve, red, green, blue]
}

/// A collapsible subheading on the `12 / 10 / 12 pt` rhythm of [`subheading`].
/// Defaults closed per photo unless `modified` is true, auto-opens when an
/// external edit makes `modified` transition from `false` to `true`, and never
/// collapses mid-drag when a slider crosses its default detent.
fn collapsible_subheading(
    ui: &mut egui::Ui,
    title: &str,
    open_slot: &mut Option<bool>,
    was_modified: &mut bool,
    modified: bool,
) -> bool {
    set_edit_context(ui, title);
    let palette = theme::palette(ui.ctx());
    let item_y = ui.spacing().item_spacing.y;
    let above = (space::L - item_y).max(0.);
    if above > 0. {
        ui.add_space(above);
    }
    let (line, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), space::HAIR), Sense::hover());
    ui.painter().line_segment(
        [line.left_center(), line.right_center()],
        Stroke::new(space::HAIR, palette.tone(Tone::CARD)),
    );
    let below = (space::M + space::XXS - item_y).max(0.);
    if below > 0. {
        ui.add_space(below);
    }
    let mut open = match *open_slot {
        None => {
            *open_slot = Some(modified);
            modified
        }
        Some(prev) => {
            if !*was_modified && modified {
                *open_slot = Some(true);
                true
            } else {
                prev
            }
        }
    };
    *was_modified = modified;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), size::ROW), Sense::click());
    let response = crate::app::ui::widgets::named(response, title)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let title_color = palette.tone(if response.hovered() {
        Tone::TEXT
    } else {
        Tone::STRONG
    });
    let galley = ui.painter().layout_no_wrap(
        title.to_owned(),
        egui::FontId::proportional(text::BODY),
        title_color,
    );
    let title_width = galley.size().x;
    ui.painter().galley(
        Pos2::new(rect.left(), rect.center().y - galley.size().y * 0.5),
        galley,
        title_color,
    );
    if modified && !open {
        ui.painter().circle_filled(
            Pos2::new(rect.left() + title_width + space::S, rect.center().y),
            2.25,
            palette.edited_dot(),
        );
    }
    let chevron = if open {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    let chevron_tint = palette.tone(if response.hovered() {
        Tone::SOFT
    } else {
        Tone::DISABLED
    });
    icons::paint_at(
        ui.painter(),
        chevron,
        Pos2::new(rect.right() - 6., rect.center().y),
        12.,
        chevron_tint,
    );
    if response.clicked() {
        open = !open;
        *open_slot = Some(open);
    }
    if open {
        let after = (space::L - item_y - crate::app::ui::widgets::SLIDER_GAP).max(0.);
        if after > 0. {
            ui.add_space(after);
        }
    }
    open
}

/// Carries out a choice from the point curve's right-click menu on the channel
/// shown, as Lightroom's Reset Channel, Reset All Channels and Copy and Paste
/// Channel Settings do. Each change is one "Point Curve" step; copying changes
/// nothing.
fn curve_menu_choice(
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    choice: CurveMenuChoice,
) {
    let channel = view.selected_curve;
    let name = CURVE_CHANNEL_NAMES[channel];
    let value = match choice {
        CurveMenuChoice::Copy => {
            view.copied_curve = Some((channel, point_curves(r)[channel].clone()));
            return;
        }
        CurveMenuChoice::Paste => {
            let Some((from, curve)) = view.copied_curve.clone() else {
                return;
            };
            let curves = point_curves(r);
            if *curves[channel] == curve {
                return;
            }
            *curves[channel] = curve;
            format!("Paste {} into {name}", CURVE_CHANNEL_NAMES[from])
        }
        CurveMenuChoice::ResetChannel => {
            let curves = point_curves(r);
            if *curves[channel] == ToneCurve::default() {
                return;
            }
            *curves[channel] = ToneCurve::default();
            format!("Reset {name} Channel")
        }
        CurveMenuChoice::ResetAll => {
            let mut changed = false;
            for curve in point_curves(r) {
                if *curve != ToneCurve::default() {
                    *curve = ToneCurve::default();
                    changed = true;
                }
            }
            if !changed {
                return;
            }
            "Reset All Channels".into()
        }
    };
    step.name("Point Curve".into(), value);
}

/// Where the photo shows on the open curve (`mode`, whose points are `curve` on
/// a point curve), and which of its points a drag has lit. The guide follows
/// the pixel under the pointer (`hover`) throughout. So does the dot, except
/// during a targeted drag on this curve, when it stays on the tone the drag took
/// hold of. On a point curve, once the drag's point is on the curve, the point
/// itself is lit in place of the dot.
fn photo_marks(
    hover: Option<f32>,
    grab: Option<CurveGrab>,
    mode: CurveMode,
    curve: Option<&ToneCurve>,
) -> (PhotoMarks, Option<usize>) {
    let Some(grab) = grab.filter(|g| g.mode == mode) else {
        return (
            PhotoMarks {
                guide: hover,
                dot: hover,
            },
            None,
        );
    };
    let Some(point) = grab.action.point_curve() else {
        let marks = PhotoMarks {
            guide: hover,
            dot: Some(grab.input),
        };
        return (marks, None);
    };
    // A point the drag adds isn't on the curve until the drag moves it.
    let placed = curve
        .and_then(|c| c.points.get(point.point_index))
        .is_some_and(|p| (p[0] - point.input).abs() < 1e-6);
    let marks = PhotoMarks {
        guide: hover,
        dot: (!placed).then_some(point.input),
    };
    (marks, placed.then_some(point.point_index))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::develop::targeted::{PointCurveDrag, TargetAction, TargetWeights};

    fn region_grab(input: f32) -> CurveGrab {
        CurveGrab {
            mode: CurveMode::Parametric,
            input,
            action: TargetAction::Sliders(TargetWeights {
                target: Target::ToneCurve,
                shares: [0., 0., 1., 0., 0., 0., 0., 0.],
            }),
        }
    }

    fn point_grab(input: f32, point_index: usize, added: bool) -> CurveGrab {
        CurveGrab {
            mode: CurveMode::Point(0),
            input,
            action: TargetAction::PointCurve(PointCurveDrag {
                channel: 0,
                input,
                start_output: input,
                point_index,
                added,
                top: 1.,
            }),
        }
    }

    #[test]
    fn without_a_drag_both_marks_follow_the_pointer() {
        let (marks, lit) = photo_marks(Some(0.3), None, CurveMode::Parametric, None);
        assert_eq!((marks.guide, marks.dot, lit), (Some(0.3), Some(0.3), None));
    }

    #[test]
    fn a_parametric_drags_dot_stays_on_what_it_grabbed() {
        for hover in [Some(0.1), Some(0.9), None] {
            let (marks, lit) =
                photo_marks(hover, Some(region_grab(0.6)), CurveMode::Parametric, None);
            assert_eq!(marks.guide, hover);
            assert_eq!(marks.dot, Some(0.6));
            assert_eq!(lit, None);
        }
    }

    #[test]
    fn a_point_drag_lights_its_point_once_placed_and_marks_the_spot_before() {
        let placed = ToneCurve {
            points: vec![[0., 0.], [0.6, 0.7], [1., 1.]],
            ..Default::default()
        };
        let (marks, lit) = photo_marks(
            Some(0.2),
            Some(point_grab(0.6, 1, true)),
            CurveMode::Point(0),
            Some(&placed),
        );
        assert_eq!((marks.guide, marks.dot, lit), (Some(0.2), None, Some(1)));
        // Not moved yet: the curve has no point there, and index 1 is its white
        // end, which mustn't light.
        let (marks, lit) = photo_marks(
            Some(0.2),
            Some(point_grab(0.6, 1, true)),
            CurveMode::Point(0),
            Some(&ToneCurve::default()),
        );
        assert_eq!((marks.guide, marks.dot, lit), (Some(0.2), Some(0.6), None));
    }

    #[test]
    fn a_drag_on_another_curve_leaves_the_marks_to_the_pointer() {
        let (marks, lit) = photo_marks(
            Some(0.3),
            Some(region_grab(0.6)),
            CurveMode::Point(1),
            Some(&ToneCurve::default()),
        );
        assert_eq!((marks.guide, marks.dot, lit), (Some(0.3), Some(0.3), None));
    }
}
