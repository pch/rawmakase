//! The Transform panel: Upright, its Guided tool, Constrain Crop and the
//! manual Transform sliders.
use super::super::{PanelSwitch, control_row, subheading, switch_row};
use super::Action;
use crate::app::develop::state::{Tool, ViewState};
use crate::app::develop::step_name::StepName;
use crate::app::ui::design::Tone;
use crate::app::ui::theme;
use crate::app::ui::widgets::{segmented_grid, setting_slider, switched_section};
use crate::camera_data::Metadata;
use crate::model::panels::Panel;
use crate::model::params::ParameterId;
use crate::model::recipe::Recipe;
use eframe::egui;

/// Upright's modes in Lightroom's order, three to a row, with what each does
/// for its hover text.
const UPRIGHT_MODES: [(crate::model::transform::UprightMode, &str, &str); 6] = {
    use crate::model::transform::UprightMode;
    [
        (UprightMode::Off, "Off", "No Upright correction"),
        (
            UprightMode::Auto,
            "Auto",
            "Level the photo and correct its perspective, balanced to keep it natural",
        ),
        (
            UprightMode::Guided,
            "Guided",
            "Correct the perspective along guides you draw on the photo",
        ),
        (UprightMode::Level, "Level", "Straighten the horizon only"),
        (
            UprightMode::Vertical,
            "Vertical",
            "Level the photo and make converging verticals parallel",
        ),
        (
            UprightMode::Full,
            "Full",
            "Level the photo and correct its vertical and horizontal perspective",
        ),
    ]
};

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
    let mut switch = PanelSwitch::new(ui, r, Panel::Transform);
    if switched_section(
        ui,
        step,
        "Transform",
        &mut switch.state,
        switch.edited,
        |ui, step| {
            use crate::model::transform::UprightMode;
            // Upright is a group like Transform under it. Its six modes are one
            // choice that reshapes the photo (and Guided changes what the
            // canvas does), so they stay in view as one track of two rows,
            // with Update at the caption's end as Tone's Auto is.
            let heading = subheading(ui, "Upright");
            // Guided solves its guides again; without guides it has nothing to go by.
            let analysed = match r.upright.mode {
                UprightMode::Off => false,
                UprightMode::Guided => !r.upright.guides.is_empty(),
                _ => true,
            };
            ui.scope_builder(
                egui::UiBuilder::new()
                    .max_rect(heading)
                    .layout(egui::Layout::right_to_left(egui::Align::Center)),
                |ui| {
                    if ui
                        .add_enabled_ui(upright_ready && analysed, |ui| {
                            crate::app::ui::widgets::text_button(ui, "Update")
                        })
                        .inner
                        .on_hover_text(
                            "Analyse the photo again, e.g. after changing lens corrections",
                        )
                        .clicked()
                    {
                        actions.push(Action::Upright);
                    }
                },
            );
            let u = &mut r.upright;
            let before = u.mode;
            segmented_grid(ui, &mut u.mode, &UPRIGHT_MODES, 3);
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
                        .on_hover_text(
                            "Draw up to four guides along verticals and horizontals · Shift+T",
                        )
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
                    switch_row(
                        ui,
                        &mut view.guided.loupe,
                        "Show Loupe",
                        "Magnify the photo while placing a guide's end",
                    );
                    switch_row(
                        ui,
                        &mut view.guided.grid,
                        "Grid",
                        "Show a grid over the photo while placing guides",
                    );
                }
            } else if view.is(Tool::Guided) {
                view.set_tool(Tool::None);
            }
            switch_row(
                ui,
                &mut r.constrain_crop,
                "Constrain Crop",
                "Shrink the crop, keeping its aspect, to leave out the white areas outside the photo",
            );
            subheading(ui, "Transform");
            // Stored as Camera Raw applies them, before the photo is turned for
            // display; shown, as in Lightroom, along the displayed photo's axes.
            let turns = metadata.map_or(0, |m| {
                crate::model::image_frame::ImageFrame::for_metadata(m).turns
            });
            let axes =
                crate::model::transform::display_axes((turns + r.rotation) % 4, r.flip_x, r.flip_y);
            let mut shown = r.transform.displayed(axes);
            let t = &mut shown;
            setting_slider(
                ui,
                step,
                ParameterId::TransformVertical,
                &mut t.vertical,
                0.,
            );
            setting_slider(
                ui,
                step,
                ParameterId::TransformHorizontal,
                &mut t.horizontal,
                0.,
            );
            setting_slider(ui, step, ParameterId::TransformRotate, &mut t.rotate, 0.);
            setting_slider(ui, step, ParameterId::TransformAspect, &mut t.aspect, 0.);
            setting_slider(ui, step, ParameterId::TransformScale, &mut t.scale, 1.);
            setting_slider(ui, step, ParameterId::TransformOffsetX, &mut t.offset_x, 0.);
            setting_slider(ui, step, ParameterId::TransformOffsetY, &mut t.offset_y, 0.);
            if shown != r.transform.displayed(axes) {
                r.transform = shown.recorded(axes);
            }
        },
    ) {
        r.transform = Default::default();
        r.upright = Default::default();
        r.constrain_crop = false;
    }
    switch.finish(r);
    actions
}
