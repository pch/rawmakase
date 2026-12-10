//! The Effects panel: Post-Crop Vignetting and Grain.
use super::super::{PanelSwitch, favorites, setting_control, subheading};
use crate::app::develop::state::ViewState;
use crate::app::develop::step_name::StepName;
use crate::app::ui::widgets::switched_section;
use crate::camera_data::Metadata;
use crate::model::panels::Panel;
use crate::model::params::ParameterId;
use crate::model::recipe::Recipe;
use crate::session::FavoriteControl;
use eframe::egui;

/// Draws the panel for photo `metadata`.
pub(in crate::app::develop::panels::inspector) fn show(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    metadata: Option<&Metadata>,
) {
    let mut switch = PanelSwitch::new(r, Panel::Effects);
    if switched_section(ui, step, "Effects", &mut switch.state, |ui, step| {
        let photo = metadata;
        let vig_heading = subheading(ui, "Post-Crop Vignetting");
        favorites::favorite_group_menu(
            ui,
            vig_heading,
            &mut view.favorites,
            "Post-Crop Vignetting",
            &[
                FavoriteControl::VignetteAmount,
                FavoriteControl::VignetteMidpoint,
                FavoriteControl::VignetteFeather,
            ],
        );
        for (id, default, fav) in [
            (
                ParameterId::VignetteAmount,
                0.,
                FavoriteControl::VignetteAmount,
            ),
            (
                ParameterId::VignetteMidpoint,
                0.5,
                FavoriteControl::VignetteMidpoint,
            ),
            (
                ParameterId::VignetteFeather,
                0.5,
                FavoriteControl::VignetteFeather,
            ),
        ] {
            let row = ui.scope(|ui| setting_control(ui, step, r, id, default, photo));
            favorites::favorite_menu(ui, row.response.rect, &mut view.favorites, fav);
        }
        let grain_heading = subheading(ui, "Grain");
        favorites::favorite_group_menu(
            ui,
            grain_heading,
            &mut view.favorites,
            "Grain",
            &[
                FavoriteControl::GrainAmount,
                FavoriteControl::GrainSize,
                FavoriteControl::GrainRoughness,
            ],
        );
        ui.push_id("grain", |ui| {
            for (id, default, fav) in [
                (ParameterId::GrainAmount, 0., FavoriteControl::GrainAmount),
                (ParameterId::GrainSize, 0.25, FavoriteControl::GrainSize),
                (
                    ParameterId::GrainRoughness,
                    0.5,
                    FavoriteControl::GrainRoughness,
                ),
            ] {
                let row = ui.scope(|ui| setting_control(ui, step, r, id, default, photo));
                favorites::favorite_menu(ui, row.response.rect, &mut view.favorites, fav);
            }
        });
    }) {
        r.effects.reset_post_crop();
    }
    switch.finish(r);
}
