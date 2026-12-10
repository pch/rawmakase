//! The Detail panel: Sharpening, Noise Reduction and AI Denoise
//! (`inspector::ai_denoise`).
use super::super::{PanelSwitch, ai_denoise, favorites, subheading};
use super::Action;
use crate::app::develop::state::ViewState;
use crate::app::develop::step_name::StepName;
use crate::app::ui::widgets::{SliderEvent, setting_slider, switched_section};
use crate::develop::sharpening::SharpeningPreview;
use crate::model::operators::SharpeningSliders;
use crate::model::panels::Panel;
use crate::model::params::ParameterId;
use crate::model::recipe::Recipe;
use crate::session::FavoriteControl;
use eframe::egui;

/// Draws the panel; `ai_view` is what AI Denoise's controls show. A Sharpening
/// slider held with Alt shows its grayscale view while it stays held.
pub(in crate::app::develop::panels::inspector) fn show(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    ai_view: &ai_denoise::View,
) -> Vec<Action> {
    let mut actions = Vec::new();
    let mut switch = PanelSwitch::new(r, Panel::Detail);
    let sharpening = SharpeningSliders::defaults();
    let mut sharpening_preview = None;
    if switched_section(ui, step, "Detail", &mut switch.state, |ui, step| {
        // Lightroom's Color noise reduction default for raw files.
        let color_default = 0.25;
        let sharp_heading = subheading(ui, "Sharpening");
        favorites::favorite_group_menu(
            ui,
            sharp_heading,
            &mut view.favorites,
            "Sharpening",
            &[
                FavoriteControl::SharpeningAmount,
                FavoriteControl::SharpeningRadius,
                FavoriteControl::SharpeningDetail,
                FavoriteControl::SharpeningMasking,
            ],
        );
        for (id, default, preview, fav) in [
            (
                ParameterId::SharpeningAmount,
                sharpening.amount,
                SharpeningPreview::Amount,
                FavoriteControl::SharpeningAmount,
            ),
            (
                ParameterId::SharpeningRadius,
                sharpening.radius,
                SharpeningPreview::Radius,
                FavoriteControl::SharpeningRadius,
            ),
            (
                ParameterId::SharpeningDetail,
                sharpening.detail,
                SharpeningPreview::Detail,
                FavoriteControl::SharpeningDetail,
            ),
            (
                ParameterId::SharpeningMasking,
                sharpening.masking,
                SharpeningPreview::Masking,
                FavoriteControl::SharpeningMasking,
            ),
        ] {
            let row = ui.scope(|ui| setting_slider(ui, step, id, id.value_mut(r), default));
            if row.inner == SliderEvent::AltHeld {
                sharpening_preview = Some(preview);
            }
            favorites::favorite_menu(ui, row.response.rect, &mut view.favorites, fav);
        }
        let nr_heading = subheading(ui, "Noise Reduction");
        favorites::favorite_group_menu(
            ui,
            nr_heading,
            &mut view.favorites,
            "Noise Reduction",
            &[
                FavoriteControl::LuminanceNoise,
                FavoriteControl::LuminanceDetail,
                FavoriteControl::LuminanceContrast,
                FavoriteControl::ColorNoise,
                FavoriteControl::ColorNoiseDetail,
                FavoriteControl::ColorNoiseSmoothness,
            ],
        );
        let row = ui.scope(|ui| {
            setting_slider(
                ui,
                step,
                ParameterId::LuminanceNoise,
                ParameterId::LuminanceNoise.value_mut(r),
                0.,
            )
        });
        favorites::favorite_menu(
            ui,
            row.response.rect,
            &mut view.favorites,
            FavoriteControl::LuminanceNoise,
        );
        ui.push_id("luma-nr", |ui| {
            for (id, default, fav) in [
                (
                    ParameterId::LuminanceDetail,
                    0.5,
                    FavoriteControl::LuminanceDetail,
                ),
                (
                    ParameterId::LuminanceContrast,
                    0.,
                    FavoriteControl::LuminanceContrast,
                ),
            ] {
                let row = ui.scope(|ui| setting_slider(ui, step, id, id.value_mut(r), default));
                favorites::favorite_menu(ui, row.response.rect, &mut view.favorites, fav);
            }
        });
        let row = ui.scope(|ui| {
            setting_slider(
                ui,
                step,
                ParameterId::ColorNoise,
                ParameterId::ColorNoise.value_mut(r),
                color_default,
            )
        });
        favorites::favorite_menu(
            ui,
            row.response.rect,
            &mut view.favorites,
            FavoriteControl::ColorNoise,
        );
        ui.push_id("color-nr", |ui| {
            for (id, default, fav) in [
                (
                    ParameterId::ColorNoiseDetail,
                    0.5,
                    FavoriteControl::ColorNoiseDetail,
                ),
                (
                    ParameterId::ColorNoiseSmoothness,
                    0.5,
                    FavoriteControl::ColorNoiseSmoothness,
                ),
            ] {
                let row = ui.scope(|ui| setting_slider(ui, step, id, id.value_mut(r), default));
                favorites::favorite_menu(ui, row.response.rect, &mut view.favorites, fav);
            }
        });
        let ai_row = ui.push_id("ai-denoise", |ui| {
            if let Some(action) = ai_denoise::controls(ui, step, r, ai_view) {
                actions.push(Action::AiDenoise(action));
            }
        });
        favorites::favorite_menu(
            ui,
            ai_row.response.rect,
            &mut view.favorites,
            FavoriteControl::AiDenoise,
        );
    }) {
        r.ai_denoise = Default::default();
        let d = Recipe::default().effects;
        r.noise_luma = 0.;
        r.effects.luma_detail = d.luma_detail;
        r.effects.luma_contrast = d.luma_contrast;
        r.set_color_noise_defaults();
        r.set_sharpening_defaults();
    }
    if let Some(preview) = sharpening_preview {
        view.alt_view = Some(crate::app::develop::state::AltView::Sharpening(preview));
    }
    switch.finish(r);
    actions
}

#[cfg(test)]
#[path = "detail_editor_tests.rs"]
pub(super) mod editor_tests;
