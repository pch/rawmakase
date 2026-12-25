//! Infrared Dust Removal's section of the Remove drawer and its overlay on the
//! photo (docs/retouching.md#infrared-dust-removal). Shown only for a photo whose
//! file carries an infrared plane; the switch and Sensitivity are the photo's
//! settings, Show Detected Dust the view's.
use crate::app::Editor;
use crate::app::develop::tools::retouch_tool::{hint, indented};
use crate::app::ui::design::{Tone, space};
use crate::app::ui::theme;
use crate::app::ui::widgets::slider_with;
use crate::camera_data::CameraImage;
use crate::develop::retouch::infrared::{Found, Refusal};
use crate::model::infrared_dust::{DEFAULT_SENSITIVITY, InfraredDust, SENSITIVITY_MAX};
use eframe::egui::{self, Color32, Pos2, Vec2};
use std::sync::Arc;

/// The colour Show Detected Dust outlines the regions in.
const DUST: Color32 = Color32::from_rgb(255, 0, 180);

impl Editor {
    /// Infrared Dust Removal's controls, at the top of Spot Removal's drawer, for a
    /// photo with an infrared plane: the switch, its Sensitivity and Show Detected
    /// Dust, with what the last render found, set apart from the spot controls
    /// below. Each change is one History step; a Sensitivity drag is one.
    pub(in crate::app) fn infrared_dust_section(&mut self, ui: &mut egui::Ui) {
        let Some(im) = self.core.document.full().cloned() else {
            return;
        };
        if !im.metadata.has_infrared {
            return;
        }
        crate::app::ui::widgets::set_edit_context(ui, "Infrared Dust");
        let mut draft = self.begin_draft();
        let mut step = crate::app::develop::step_name::StepName::default();
        let mut dust = draft.infrared_dust.clone();
        // A held Sensitivity label shows its default without editing anything.
        crate::app::ui::widgets::take_peeked(ui);
        indented(ui, |ui| {
            if crate::app::ui::widgets::switch(ui, dust.enabled, "Remove dust using infrared")
                .on_hover_text(
                    "Find dust, hairs and scratches in the scan's infrared channel and heal them",
                )
                .clicked()
            {
                dust.enabled = !dust.enabled;
                step.name(
                    "Infrared Dust Removal".into(),
                    if dust.enabled { "On" } else { "Off" }.into(),
                );
            }
            // Wrapping beside its switch, so a narrow panel doesn't widen
            // the drawer.
            ui.add(egui::Label::new("Remove dust using infrared").wrap());
        });
        ui.add_enabled_ui(dust.enabled, |ui| {
            slider_with(
                ui,
                &mut step,
                "Sensitivity",
                &mut dust.sensitivity,
                0. ..=SENSITIVITY_MAX,
                DEFAULT_SENSITIVITY,
                Some((1., 0)),
                None,
            );
            indented(ui, |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                ui.checkbox(&mut self.view.retouch.show_dust, "Show detected dust")
                    .on_hover_text("Outline the regions found in the infrared channel");
            });
        });
        let recipe = self.effective_recipe();
        let dust_im = self
            .effective_image_for(&recipe)
            .unwrap_or_else(|| im.clone());
        let found = self.found_dust(&dust_im, &dust);
        hint(ui, &status(&dust, found.as_deref()));
        draft.infrared_dust = dust;
        if crate::app::ui::widgets::take_peeked(ui) {
            // Shown while held, as the spot sliders' peeks are; never committed.
            self.report_peek(
                (*draft != *self.core.document.edit.recipe()).then(|| draft.into_recipe()),
            );
        } else {
            let primary_down = ui.input(|i| i.pointer.primary_down());
            let drag_cancelled = crate::app::ui::widgets::slider_drag_cancelled(ui.ctx());
            self.commit_pointer_draft(
                crate::app::develop::gestures::id::RETOUCH_DRAG,
                primary_down,
                drag_cancelled,
                step.take(),
                draft,
            );
        }
        crate::app::ui::widgets::set_edit_context(ui, "Spot");
        // The spot controls below are another tool's: a rule keeps the section's
        // Sensitivity from reading as their setting.
        ui.add_space(space::M);
        separator(ui);
        ui.add_space(space::M);
    }
    /// What was found of the dust in `im`, the decoded photo, at `dust`'s
    /// sensitivity, by the last render or heal; `None` while it is being found, and
    /// when the removal doesn't apply (off, or a photo without a plane). When it
    /// applies and nothing found it at this sensitivity, nor will (Before rendered
    /// another one and After's frame came from its cache), the scan is healed in the
    /// background: its end, as a render's, asks for the frame that shows it, so
    /// nothing waits on a timer.
    pub(in crate::app) fn found_dust(
        &mut self,
        im: &Arc<CameraImage>,
        dust: &InfraredDust,
    ) -> Option<Arc<Found>> {
        crate::develop::retouch::infrared::applies(im, dust)?;
        let found = crate::develop::retouch::infrared::found(im, dust);
        if found.is_none() && !self.preview.task.is_running() {
            self.heal_infrared_dust(im, dust);
        }
        found
    }
    /// Heals `im` of its dust as `dust` asks, off the UI thread, unless that is
    /// already under way: what a range sample, the section's status and Show
    /// Detected Dust wait for when no render has made it, such as after Before
    /// rendered another sensitivity and After's frame came from its cache.
    /// [`Event::InfraredHealed`] says when it is done. Only a cancel stops a heal
    /// short (a newer one, or another photo), so it is never started again for
    /// one that failed.
    ///
    /// [`Event::InfraredHealed`]: crate::app::worker::Event::InfraredHealed
    pub(in crate::app) fn heal_infrared_dust(
        &mut self,
        im: &Arc<CameraImage>,
        dust: &InfraredDust,
    ) {
        let key = crate::develop::retouch::infrared::applies(im, dust);
        #[cfg(test)]
        if HEAL_AT_ONCE.get() {
            // The heal finishing before the sample that asked for it is handled.
            let recipe = crate::model::recipe::Recipe {
                infrared_dust: dust.clone(),
                ..Default::default()
            };
            let _ = crate::develop::quality::prepare_source(
                im,
                &recipe,
                rawmakase_cancel::Cancel::NEVER,
            );
        }
        let document = &mut self.core.document;
        if document.infrared_heal.is_running() && document.infrared_heal_for == key {
            return;
        }
        let (generation, cancel) = document.infrared_heal.start();
        document.infrared_heal_for = key;
        let id = document.load_id();
        let im = im.clone();
        let recipe = crate::model::recipe::Recipe {
            infrared_dust: dust.clone(),
            ..Default::default()
        };
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                // Its result is kept with the photo; a failure or a cancel only
                // leaves the next sample waiting again.
                let _ = crate::develop::quality::prepare_source(
                    &im,
                    &recipe,
                    rawmakase_cancel::Cancel::new(&cancel),
                );
                let _ = tx.send(crate::app::worker::Event::InfraredHealed { id, generation });
            },
            move |tx, _| {
                let _ = tx.send(crate::app::worker::Event::InfraredHealed { id, generation });
            },
        );
    }
}

#[cfg(test)]
thread_local! {
    /// Tests set it to have the heal [`Editor::heal_infrared_dust`] starts finish at
    /// once, before what asked for it is handled, as a fast worker or a render may.
    pub(in crate::app) static HEAL_AT_ONCE: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// What the section says under its controls: what the last render found at the
/// shown sensitivity, why it healed nothing, or that it is still finding it.
fn status(dust: &InfraredDust, found: Option<&Found>) -> String {
    use crate::app::formatting::plural;
    if !dust.enabled {
        return "Turn on to remove dust using the infrared scan.".into();
    }
    let Some(found) = found else {
        return "Finding dust…".into();
    };
    match found.refused {
        Some(Refusal::NoFilm) => "Nothing healed: the infrared scan shows too little film.".into(),
        Some(Refusal::Holder) => {
            "Nothing healed: the film can't be told from its holder in the infrared scan.".into()
        }
        Some(Refusal::TooMuch(percent)) => format!(
            "Nothing healed: {percent:.1}% of the film looks like dust. \
             Lower the Sensitivity; some films block infrared."
        ),
        None if found.regions.is_empty() => "No defects detected at this sensitivity.".into(),
        None => format!(
            "{} healed ({} px)",
            plural(found.regions.len(), "region", "regions"),
            found.pixels
        ),
    }
}

/// A hairline across the drawer's width, under the section.
fn separator(ui: &mut egui::Ui) {
    let left = ui.min_rect().left();
    let width = ui.available_width();
    let y = ui.cursor().top();
    let stroke = egui::Stroke::new(1., theme::palette(ui.ctx()).tone(Tone::OUTLINE));
    ui.painter().hline(left..=left + width, y, stroke);
}

/// Draws the regions `found` outlines on the photo with `painter`, each a ring around
/// its region, `to_screen` placing an image point and `radius_on_screen` sizing a
/// radius there.
pub(in crate::app) fn draw_regions(
    painter: &egui::Painter,
    found: &Found,
    to_screen: impl Fn([f32; 2]) -> Pos2,
    radius_on_screen: impl Fn([f32; 2], f32) -> Vec2,
) {
    let stroke = egui::Stroke::new(1.5, DUST);
    for (centre, radius) in &found.regions {
        let r = (radius_on_screen(*centre, *radius) + Vec2::splat(2.)).max(Vec2::splat(3.));
        let c = to_screen(*centre);
        let points = (0..24)
            .map(|i| {
                let t = i as f32 / 24. * std::f32::consts::TAU;
                c + Vec2::new(t.cos() * r.x, t.sin() * r.y)
            })
            .collect();
        painter.add(egui::Shape::closed_line(points, stroke));
    }
}

#[cfg(test)]
#[path = "infrared_dust_editor_tests.rs"]
mod editor_tests;
