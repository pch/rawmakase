//! The Transform panel: Upright, its Guided tool, Constrain Crop and the
//! manual Transform sliders.
use super::super::{PanelSwitch, checkbox_row, control_row, favorites, subheading};
use super::Action;
use crate::app::develop::state::{Tool, ViewState};
use crate::app::develop::step_name::StepName;
use crate::app::ui::design::Tone;
use crate::app::ui::theme;
use crate::app::ui::widgets::{
    labeled_setting_slider, segmented, setting_slider, switched_section,
};
use crate::camera_data::Metadata;
use crate::model::panels::Panel;
use crate::model::params::ParameterId;
use crate::model::recipe::Recipe;
use crate::session::FavoriteControl;
use eframe::egui;

/// What the Transform panel asks of the Guided Upright tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::develop::panels::inspector) enum GuidedAction {
    /// Guided was chosen among the modes.
    Choose,
    /// Draw: open or close the tool.
    Toggle,
    Clear,
}

/// Draws the panel for photo `metadata`. `upright_ready` is whether Upright can
/// analyse the photo now: decoded, and no analysis running.
pub(in crate::app::develop::panels::inspector) fn show(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    metadata: Option<&Metadata>,
    upright_ready: bool,
    palette: &theme::Palette,
) -> Vec<Action> {
    let mut actions = Vec::new();
    let mut switch = PanelSwitch::new(r, Panel::Transform);
    if switched_section(ui, step, "Transform", &mut switch.state, |ui, step| {
        let upright_scope = ui.scope(|ui| {
            show_upright_block(ui, r, view, upright_ready, palette, &mut actions);
        });
        favorites::favorite_menu(
            ui,
            upright_scope.response.rect,
            &mut view.favorites,
            FavoriteControl::Upright,
        );
        let constrain = ui.scope(|ui| {
            checkbox_row(ui, |ui| {
                ui.checkbox(&mut r.constrain_crop, "Constrain Crop")
                    .on_hover_text("Shrink the crop, keeping its aspect, to leave out the white areas outside the photo");
            });
        });
        favorites::favorite_menu(
            ui,
            constrain.response.rect,
            &mut view.favorites,
            FavoriteControl::ConstrainCrop,
        );
        let heading = subheading(ui, "Transform");
        favorites::favorite_group_menu(
            ui,
            heading,
            &mut view.favorites,
            "Transform",
            &[
                FavoriteControl::TransformVertical,
                FavoriteControl::TransformHorizontal,
                FavoriteControl::TransformRotate,
                FavoriteControl::TransformAspect,
                FavoriteControl::TransformScale,
                FavoriteControl::TransformOffsetX,
                FavoriteControl::TransformOffsetY,
            ],
        );
        // Stored as Camera Raw applies them, before the photo is turned for
        // display; shown, as in Lightroom, along the displayed photo's axes.
        let turns = metadata.map_or(0, |m| {
            crate::model::image_frame::ImageFrame::for_metadata(m).turns
        });
        let axes =
            crate::model::transform::display_axes((turns + r.rotation) % 4, r.flip_x, r.flip_y);
        let mut shown = r.transform.displayed(axes);
        let t = &mut shown;
        for (id, val, default, fav) in [
            (
                ParameterId::TransformVertical,
                &mut t.vertical,
                0.,
                FavoriteControl::TransformVertical,
            ),
            (
                ParameterId::TransformHorizontal,
                &mut t.horizontal,
                0.,
                FavoriteControl::TransformHorizontal,
            ),
            (
                ParameterId::TransformRotate,
                &mut t.rotate,
                0.,
                FavoriteControl::TransformRotate,
            ),
            (
                ParameterId::TransformAspect,
                &mut t.aspect,
                0.,
                FavoriteControl::TransformAspect,
            ),
            (
                ParameterId::TransformScale,
                &mut t.scale,
                1.,
                FavoriteControl::TransformScale,
            ),
            (
                ParameterId::TransformOffsetX,
                &mut t.offset_x,
                0.,
                FavoriteControl::TransformOffsetX,
            ),
            (
                ParameterId::TransformOffsetY,
                &mut t.offset_y,
                0.,
                FavoriteControl::TransformOffsetY,
            ),
        ] {
            let row = ui.scope(|ui| setting_slider(ui, step, id, val, default));
            favorites::favorite_menu(ui, row.response.rect, &mut view.favorites, fav);
        }
        if shown != r.transform.displayed(axes) {
            r.transform = shown.recorded(axes);
        }
    }) {
        r.transform = Default::default();
        r.upright = Default::default();
        r.constrain_crop = false;
    }
    switch.finish(r);
    actions
}

/// Draws the Upright modes and Guided controls, shared with Favorites.
pub(in crate::app::develop::panels::inspector) fn show_upright_block(
    ui: &mut egui::Ui,
    r: &mut Recipe,
    view: &mut ViewState,
    upright_ready: bool,
    palette: &theme::Palette,
    actions: &mut Vec<Action>,
) {
    use crate::model::transform::UprightMode;
    // As Lightroom: Update beside the heading, then the modes in two rows.
    control_row(ui, "Upright", |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // Guided solves its guides again; without guides it has nothing to go by.
            let analysed = match r.upright.mode {
                UprightMode::Off => false,
                UprightMode::Guided => !r.upright.guides.is_empty(),
                _ => true,
            };
            if ui
                .add_enabled(upright_ready && analysed, egui::Button::new("Update"))
                .on_hover_text("Analyse the photo again, e.g. after changing lens corrections")
                .clicked()
            {
                actions.push(Action::Upright);
            }
        });
    });
    let u = &mut r.upright;
    let before = u.mode;
    for row in [
        [
            (UprightMode::Off, "Off"),
            (UprightMode::Auto, "Auto"),
            (UprightMode::Guided, "Guided"),
        ],
        [
            (UprightMode::Level, "Level"),
            (UprightMode::Vertical, "Vertical"),
            (UprightMode::Full, "Full"),
        ],
    ] {
        let w = ui.available_width();
        segmented(ui, &mut u.mode, &row, w);
    }
    if u.mode != before {
        if u.mode == UprightMode::Guided {
            // As in Lightroom, choosing Guided picks up its tool.
            actions.push(Action::Guided(GuidedAction::Choose));
        } else if u.mode != UprightMode::Off && u.corrections.len() <= u.mode.code() {
            actions.push(Action::Upright);
        }
    }
    if u.mode == UprightMode::Guided {
        let count = u.guides.len();
        let counted = egui::RichText::new(format!(
            "{count} of {}",
            crate::model::transform::MAX_GUIDES
        ))
        .color(palette.tone(Tone::LABEL));
        // Draw, the count and Clear on one row where they fit, and in a
        // narrow panel the count on a line of its own under them.
        let count_below = control_row(ui, "Guides", |ui| {
            let count_width = ui
                .painter()
                .layout_no_wrap(
                    counted.text().to_owned(),
                    egui::TextStyle::Body.resolve(ui.style()),
                    egui::Color32::PLACEHOLDER,
                )
                .size()
                .x;
            let row_width = crate::app::ui::widgets::button_width(ui, "Draw")
                + count_width
                + crate::app::ui::widgets::button_width(ui, "Clear")
                + 2. * ui.spacing().item_spacing.x;
            let count_below = row_width > ui.available_width();
            let drawing = view.is(Tool::Guided);
            if ui
                .selectable_label(drawing, "Draw")
                .on_hover_text("Draw up to four guides along verticals and horizontals · Shift+T")
                .clicked()
            {
                actions.push(Action::Guided(GuidedAction::Toggle));
            }
            if !count_below {
                ui.label(counted.clone());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(count > 0, egui::Button::new("Clear"))
                    .on_hover_text("Remove every guide")
                    .clicked()
                {
                    actions.push(Action::Guided(GuidedAction::Clear));
                }
            });
            count_below
        });
        if count_below {
            control_row(ui, "", |ui| ui.label(counted));
        }
        if view.is(Tool::Guided) {
            checkbox_row(ui, |ui| {
                ui.checkbox(&mut view.guided.loupe, "Show Loupe")
                    .on_hover_text("Magnify the photo while placing a guide's end");
                ui.checkbox(&mut view.guided.grid, "Grid");
            });
        }
    } else if view.is(Tool::Guided) {
        view.set_tool(Tool::None);
    }
}

/// Draws a single Transform slider along the displayed photo's axes, for Favorites.
pub(in crate::app::develop::panels::inspector) fn show_slider(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    metadata: Option<&Metadata>,
    id: ParameterId,
    label: &str,
) {
    let turns = metadata.map_or(0, |m| {
        crate::model::image_frame::ImageFrame::for_metadata(m).turns
    });
    let axes = crate::model::transform::display_axes((turns + r.rotation) % 4, r.flip_x, r.flip_y);
    let mut shown = r.transform.displayed(axes);
    let (val, default) = match id {
        ParameterId::TransformVertical => (&mut shown.vertical, 0.),
        ParameterId::TransformHorizontal => (&mut shown.horizontal, 0.),
        ParameterId::TransformRotate => (&mut shown.rotate, 0.),
        ParameterId::TransformAspect => (&mut shown.aspect, 0.),
        ParameterId::TransformScale => (&mut shown.scale, 1.),
        ParameterId::TransformOffsetX => (&mut shown.offset_x, 0.),
        ParameterId::TransformOffsetY => (&mut shown.offset_y, 0.),
        _ => return,
    };
    labeled_setting_slider(ui, step, id, label, val, default);
    if shown != r.transform.displayed(axes) {
        r.transform = shown.recorded(axes);
    }
}
