//! The Detail panel: Sharpening, Noise Reduction and AI Denoise
//! (`inspector::ai_denoise`).
use super::super::{PanelSwitch, ai_denoise, favorites, subheading};
use super::Action;
use crate::app::develop::favorites::Favorite;
use crate::app::develop::state::{AltView, ViewState};
use crate::app::develop::step_name::StepName;
use crate::app::ui::widgets::{SliderEvent, keyed_setting_slider, switched_section};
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
    let mut switch = PanelSwitch::new(r, Panel::Detail);
    if switched_section(ui, step, "Detail", &mut switch.state, |ui, step| {
        subheading(ui, "Sharpening");
        for id in &SLIDERS[..4] {
            slider(ui, step, r, view, *id, None);
        }
        subheading(ui, "Noise Reduction");
        // Luminance and its Detail and Contrast, then Color and its Detail and
        // Smoothness.
        for (amount, id_salt) in [(4, "luma-nr"), (7, "color-nr")] {
            slider(ui, step, r, view, SLIDERS[amount], None);
            ui.push_id(id_salt, |ui| {
                for id in &SLIDERS[amount + 1..amount + 3] {
                    slider(ui, step, r, view, *id, None);
                }
            });
        }
        ui.push_id("ai-denoise", |ui| {
            if let Some(action) = ai_denoise::controls(ui, step, r, ai_view) {
                actions.push(Action::AiDenoise(action));
            }
        });
    }) {
        r.ai_denoise = Default::default();
        let d = Recipe::default().effects;
        r.noise_luma = 0.;
        r.effects.luma_detail = d.luma_detail;
        r.effects.luma_contrast = d.luma_contrast;
        r.set_color_noise_defaults();
        r.set_sharpening_defaults();
    }
    switch.finish(r);
    actions
}

/// The panel's sliders in its order: Sharpening's, then Noise Reduction's.
pub(in crate::app::develop::panels::inspector) const SLIDERS: [ParameterId; 10] = [
    ParameterId::SharpeningAmount,
    ParameterId::SharpeningRadius,
    ParameterId::SharpeningDetail,
    ParameterId::SharpeningMasking,
    ParameterId::LuminanceNoise,
    ParameterId::LuminanceDetail,
    ParameterId::LuminanceContrast,
    ParameterId::ColorNoise,
    ParameterId::ColorNoiseDetail,
    ParameterId::ColorNoiseSmoothness,
];

/// One of the panel's [`SLIDERS`], `label` naming it away from the panel. A
/// Sharpening slider held with Alt shows its grayscale view while it stays
/// held. A right-click on it in the panel offers to pin it.
pub(in crate::app::develop::panels::inspector) fn slider(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    id: ParameterId,
    label: Option<&str>,
) {
    let sharpening = SharpeningSliders::defaults();
    let (default, preview) = match id {
        ParameterId::SharpeningAmount => (sharpening.amount, Some(SharpeningPreview::Amount)),
        ParameterId::SharpeningRadius => (sharpening.radius, Some(SharpeningPreview::Radius)),
        ParameterId::SharpeningDetail => (sharpening.detail, Some(SharpeningPreview::Detail)),
        ParameterId::SharpeningMasking => (sharpening.masking, Some(SharpeningPreview::Masking)),
        // Lightroom's Color noise reduction default for raw files.
        ParameterId::ColorNoise => (0.25, None),
        ParameterId::LuminanceDetail
        | ParameterId::ColorNoiseDetail
        | ParameterId::ColorNoiseSmoothness => (0.5, None),
        _ => (0., None),
    };
    let row = ui.scope(|ui| {
        keyed_setting_slider(ui, step, id, id.value_mut(r), default, false, false, label)
    });
    if row.inner == SliderEvent::AltHeld
        && let Some(preview) = preview
    {
        view.alt_view = Some(AltView::Sharpening(preview));
    }
    favorites::offer(ui, row.response.rect, Favorite::Setting(id));
}

#[cfg(test)]
#[path = "detail_editor_tests.rs"]
pub(super) mod editor_tests;
