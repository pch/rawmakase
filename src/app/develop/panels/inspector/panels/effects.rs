//! The Effects panel: Post-Crop Vignetting and Grain.
use super::super::{PanelSwitch, favorites, setting_control, subheading};
use crate::app::develop::favorites::Favorite;
use crate::app::develop::step_name::StepName;
use crate::app::ui::widgets::switched_section;
use crate::camera_data::Metadata;
use crate::model::panels::Panel;
use crate::model::params::ParameterId;
use crate::model::recipe::Recipe;
use eframe::egui;

/// Draws the panel for photo `metadata`.
pub(in crate::app::develop::panels::inspector) fn show(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    metadata: Option<&Metadata>,
) {
    let mut switch = PanelSwitch::new(r, Panel::Effects);
    if switched_section(ui, step, "Effects", &mut switch.state, |ui, step| {
        subheading(ui, "Post-Crop Vignetting");
        for id in &SLIDERS[..3] {
            slider(ui, step, r, metadata, *id, None);
        }
        subheading(ui, "Grain");
        ui.push_id("grain", |ui| {
            for id in &SLIDERS[3..] {
                slider(ui, step, r, metadata, *id, None);
            }
        });
    }) {
        r.effects.reset_post_crop();
    }
    switch.finish(r);
}

/// The panel's sliders in its order: Post-Crop Vignetting's, then Grain's.
pub(in crate::app::develop::panels::inspector) const SLIDERS: [ParameterId; 6] = [
    ParameterId::VignetteAmount,
    ParameterId::VignetteMidpoint,
    ParameterId::VignetteFeather,
    ParameterId::GrainAmount,
    ParameterId::GrainSize,
    ParameterId::GrainRoughness,
];

/// One of the panel's [`SLIDERS`], `label` naming it away from the panel. A
/// right-click on it in the panel offers to pin it.
pub(in crate::app::develop::panels::inspector) fn slider(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    metadata: Option<&Metadata>,
    id: ParameterId,
    label: Option<&str>,
) {
    let default = match id {
        ParameterId::VignetteMidpoint
        | ParameterId::VignetteFeather
        | ParameterId::GrainRoughness => 0.5,
        ParameterId::GrainSize => 0.25,
        _ => 0.,
    };
    let row = setting_control(ui, step, r, id, default, metadata, label);
    favorites::offer(ui, row, Favorite::Setting(id));
}
