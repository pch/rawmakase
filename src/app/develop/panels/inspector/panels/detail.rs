//! The Detail panel: Sharpening, Noise Reduction and AI Denoise
//! (`inspector::ai_denoise`).
use super::super::{PanelSwitch, ai_denoise, subheading};
use super::Action;
use crate::app::develop::state::ViewState;
use crate::app::develop::step_name::StepName;
use crate::app::ui::design::space;
use crate::app::ui::widgets::{SliderEvent, setting_slider, switched_section};
use crate::develop::sharpening::SharpeningPreview;
use crate::model::operators::SharpeningSliders;
use crate::model::panels::Panel;
use crate::model::params::ParameterId;
use crate::model::recipe::Recipe;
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
    let mut switch = PanelSwitch::new(ui, r, Panel::Detail);
    let sharpening = SharpeningSliders::defaults();
    let mut sharpening_preview = None;
    if switched_section(
        ui,
        step,
        "Detail",
        &mut switch.state,
        switch.edited,
        |ui, step| {
            // Lightroom's Color noise reduction default for raw files.
            let color_default = 0.25;
            let mut control = |ui: &mut egui::Ui, id: ParameterId, default: f32| {
                setting_slider(ui, step, id, id.value_mut(r), default)
            };
            subheading(ui, "Sharpening");
            for (id, default, preview) in [
                (
                    ParameterId::SharpeningAmount,
                    sharpening.amount,
                    SharpeningPreview::Amount,
                ),
                (
                    ParameterId::SharpeningRadius,
                    sharpening.radius,
                    SharpeningPreview::Radius,
                ),
                (
                    ParameterId::SharpeningDetail,
                    sharpening.detail,
                    SharpeningPreview::Detail,
                ),
                (
                    ParameterId::SharpeningMasking,
                    sharpening.masking,
                    SharpeningPreview::Masking,
                ),
            ] {
                if control(ui, id, default) == SliderEvent::AltHeld {
                    sharpening_preview = Some(preview);
                }
            }
            subheading(ui, "Noise Reduction");
            control(ui, ParameterId::LuminanceNoise, 0.);
            ui.push_id("luma-nr", |ui| {
                control(ui, ParameterId::LuminanceDetail, 0.5);
                control(ui, ParameterId::LuminanceContrast, 0.);
            });
            // Luminance and Color each have a Detail slider. A gap parts the two
            // sets, as Lightroom's does, so neither Detail reads as the other's.
            ui.add_space(space::XL);
            control(ui, ParameterId::ColorNoise, color_default);
            ui.push_id("color-nr", |ui| {
                control(ui, ParameterId::ColorNoiseDetail, 0.5);
                control(ui, ParameterId::ColorNoiseSmoothness, 0.5);
            });
            ui.push_id("ai-denoise", |ui| {
                if let Some(action) = ai_denoise::controls(ui, step, r, ai_view) {
                    actions.push(Action::AiDenoise(action));
                }
            });
        },
    ) {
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
