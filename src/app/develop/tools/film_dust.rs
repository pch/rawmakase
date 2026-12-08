//! AI Film Dust Removal's section of the Remove drawer and its interactive
//! click-to-exclude overlay on the photo. Shown whenever Negative Conversion is
//! enabled (Color or B&W), beside physical Infrared Dust Removal when a scan also
//! carries an infrared plane.
use crate::app::Editor;
use crate::app::develop::panels::inspector::lensfun::{
    accent_button, band, note, progress, title, warning,
};
use crate::app::develop::tools::retouch_tool::{hint, indented};
use crate::app::ui::design::{Tone, space};
use crate::app::ui::theme;
use crate::app::ui::widgets::slider_with;
use crate::camera_data::CameraImage;
use crate::develop::retouch::film_dust::{Found, Refusal, Region};
use crate::model::film_dust::{DEFAULT_SENSITIVITY, FilmDust, MAX_EXCLUDED, SENSITIVITY_MAX};
use crate::model::negative::FilmType;
use eframe::egui::{self, Color32, Pos2, Vec2};
use std::sync::Arc;

/// Active detected dust ring colour (matches Infrared Dust Removal).
const DUST: Color32 = Color32::from_rgb(255, 0, 180);
/// Hovered detected dust ring colour.
const DUST_HOVER: Color32 = Color32::from_rgb(255, 110, 220);
/// Excluded dust ring colour (muted grey with a slash across it).
const DUST_EXCLUDED: Color32 = Color32::from_rgba_premultiplied(141, 141, 141, 195);

impl Editor {
    /// AI Film Dust Removal's section in the Remove drawer, shown whenever Negative
    /// Conversion is active on the open photo (Color or B&W).
    pub(in crate::app) fn film_dust_section(&mut self, ui: &mut egui::Ui) {
        let Some(im) = self.core.document.full().cloned() else {
            return;
        };
        let Some(film_type) = self
            .core
            .document
            .edit
            .recipe()
            .negative
            .as_ref()
            .map(|n| n.film)
        else {
            return;
        };

        crate::app::ui::widgets::set_edit_context(ui, "AI Film Dust");
        let mut draft = self.begin_draft();
        let mut step = crate::app::develop::step_name::StepName::default();
        let mut dust = draft.film_dust.clone();
        crate::app::ui::widgets::take_peeked(ui);

        let installed = self.core.film_dust_model.installed();
        let install_progress = self.core.film_dust_model.progress();
        let install_failure = self.core.film_dust_model.failure().map(str::to_string);
        let detecting = self.core.document.film_dust_detect.is_running();
        let detect_progress = self
            .core
            .document
            .film_dust_progress
            .as_ref()
            .map(|p| p.get());
        let detect_error = self.core.document.film_dust_error.clone();

        let mut want_detect = false;
        let mut want_cancel_detect = false;
        let mut want_install = false;
        let mut want_cancel_install = false;
        let mut want_remove_model = false;

        indented(ui, |ui| {
            let can_toggle = dust.asset.is_some() || installed || dust.enabled;
            ui.add_enabled_ui(can_toggle, |ui| {
                if crate::app::ui::widgets::switch(ui, dust.enabled, "Remove dust (AI)")
                    .on_hover_text(
                        "Detect dust and hairs from visible negative samples using the local AI \
                         model and heal them",
                    )
                    .clicked()
                {
                    dust.enabled = !dust.enabled;
                    step.name(
                        "AI Film Dust Removal".into(),
                        if dust.enabled { "On" } else { "Off" }.into(),
                    );
                    if dust.enabled && dust.asset.is_none() && installed && !detecting {
                        want_detect = true;
                    }
                }
                ui.label("Remove dust (AI)");
            });
        });

        if !installed {
            band(ui, "Model", |ui| {
                title(ui, "film-dust-unet 0.4.0 (r4-mixed)");
                note(ui, rawmakase_dust::pack::ATTRIBUTION);
                if let Some(why) = &install_failure {
                    warning(ui, &format!("The download failed: {why}"));
                }
                if let Some((done, total)) = install_progress {
                    if progress(ui, done, total) {
                        want_cancel_install = true;
                    }
                } else {
                    let label = if install_failure.is_some() {
                        "Retry".to_string()
                    } else {
                        format!(
                            "Accept and download · {} MB",
                            rawmakase_dust::pack::megabytes()
                        )
                    };
                    if accent_button(ui, &label)
                        .on_hover_text("Accept the licence above and download the dust model")
                        .clicked()
                    {
                        want_install = true;
                    }
                }
            });
        }

        if installed {
            ui.add_space(space::XS);
            indented(ui, |ui| {
                let palette = theme::palette(ui.ctx());
                ui.spacing_mut().button_padding = egui::vec2(space::M, space::XXS);
                if detecting {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("Cancel")
                                    .size(crate::app::ui::design::text::SMALL),
                            )
                            .min_size(egui::vec2(0., 22.)),
                        )
                        .on_hover_text("Stop dust detection on this photo")
                        .clicked()
                    {
                        want_cancel_detect = true;
                    }
                } else {
                    let label = if dust.asset.is_some() {
                        "Re-detect"
                    } else {
                        "Detect dust"
                    };
                    let clicked = if dust.asset.is_none() {
                        ui.add(
                            egui::Button::new(
                                egui::RichText::new(label)
                                    .size(crate::app::ui::design::text::SMALL)
                                    .color(palette.on_accent()),
                            )
                            .fill(palette.accent())
                            .min_size(egui::vec2(0., 22.)),
                        )
                        .on_hover_text("Run local AI dust detection on this negative")
                        .clicked()
                    } else {
                        ui.add(
                            egui::Button::new(
                                egui::RichText::new(label)
                                    .size(crate::app::ui::design::text::SMALL),
                            )
                            .min_size(egui::vec2(0., 22.)),
                        )
                        .on_hover_text("Run local AI dust detection again on this negative")
                        .clicked()
                    };
                    if clicked {
                        want_detect = true;
                    }
                }
                if !detecting
                    && !self.core.film_dust_model.busy()
                    && ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("Remove model")
                                    .size(crate::app::ui::design::text::SMALL),
                            )
                            .min_size(egui::vec2(0., 22.)),
                        )
                        .on_hover_text(
                            "Delete the AI dust model from this computer; saved edits keep their \
                             dust maps",
                        )
                        .clicked()
                {
                    want_remove_model = true;
                }
            });
        }

        let has_asset = dust.asset.is_some();
        if installed || has_asset {
            ui.add_enabled_ui(dust.enabled && has_asset, |ui| {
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
                    ui.checkbox(&mut self.view.retouch.show_film_dust, "Show detected dust")
                        .on_hover_text(
                            "Outline detected dust on the photo; click any ring to exclude or \
                             include that repair",
                        );
                });
                if !dust.excluded.is_empty() {
                    indented(ui, |ui| {
                        if ui
                            .small_button("Reset exclusions")
                            .on_hover_text("Include all manually excluded dust detections again")
                            .clicked()
                        {
                            dust.excluded.clear();
                            step.name("AI Film Dust Removal".into(), "Reset Exclusions".into());
                        }
                    });
                }
            });
        }

        let found = self.found_film_dust(&im, &dust);
        if let Some(err) = &detect_error {
            indented(ui, |ui| warning(ui, err));
        }
        if installed || has_asset || detecting {
            hint(
                ui,
                &status(
                    &dust,
                    installed,
                    detecting,
                    detect_progress,
                    found.as_deref(),
                ),
            );
        }
        if dust.enabled
            && let Some(asset) = &dust.asset
            && (!asset.within_contract || film_type == FilmType::Colour)
        {
            hint(
                ui,
                "Validated on monochrome SilverFast linear scans; review detections before \
                 exporting.",
            );
        }

        draft.film_dust = dust;
        if crate::app::ui::widgets::take_peeked(ui) {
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

        if want_install {
            self.core
                .film_dust_model
                .install(None, self.core.tx.clone(), self.core.wake.clone());
        } else if want_cancel_install {
            self.core.film_dust_model.cancel();
        } else if want_remove_model {
            self.core
                .film_dust_model
                .remove(self.core.tx.clone(), self.core.wake.clone());
        }
        if want_cancel_detect {
            self.cancel_film_dust_detection();
        } else if want_detect {
            self.start_film_dust_detection();
        }

        crate::app::ui::widgets::set_edit_context(ui, "Spot");
        ui.add_space(space::M);
        separator(ui);
        ui.add_space(space::M);
    }

    /// Starts off-thread AI film dust detection on the open full-resolution image.
    pub(in crate::app) fn start_film_dust_detection(&mut self) {
        let Some(pack_dir) = self.core.film_dust_model.path() else {
            return;
        };
        let Some(im) = self.core.document.full().cloned() else {
            return;
        };
        let path = self.core.document.path.clone();
        let id = self.core.document.load_id();
        let (generation, cancel) = self.core.document.film_dust_detect.start();
        let progress = Arc::new(crate::app::develop::film_dust::DetectProgress::default());
        self.core.document.film_dust_progress = Some(progress.clone());
        self.core.document.film_dust_error = None;
        let runtimes = crate::environment::onnx_runtime();
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let result = crate::app::develop::film_dust::detect_on_image(
                    path.as_deref(),
                    &im,
                    &pack_dir,
                    &runtimes,
                    rawmakase_cancel::Cancel::new(&cancel),
                    &progress,
                );
                let _ = tx.send(crate::app::worker::Event::FilmDustDetected {
                    id,
                    generation,
                    result,
                });
            },
            move |tx, message| {
                let _ = tx.send(crate::app::worker::Event::FilmDustDetected {
                    id,
                    generation,
                    result: Err(message),
                });
            },
        );
    }

    /// Cancels an in-flight AI film dust detection on the open photo.
    pub(in crate::app) fn cancel_film_dust_detection(&mut self) {
        self.core.document.film_dust_detect.invalidate();
        self.core.document.film_dust_progress = None;
    }

    /// Handles a completed AI film dust detection event from the worker.
    pub(in crate::app) fn film_dust_detected(
        &mut self,
        id: u64,
        generation: u64,
        result: Result<crate::app::develop::film_dust::Detected, String>,
    ) {
        if id != self.core.document.load_id()
            || !self.core.document.film_dust_detect.counts(generation)
        {
            if let Ok(done) = result {
                crate::storage::mask_assets::discard_unsaved(&done.asset.id);
            }
            return;
        }
        self.core.document.film_dust_detect.finish(generation);
        self.core.document.film_dust_progress = None;
        match result {
            Ok(done) => {
                self.core.document.film_dust_error = None;
                let asset = done.asset;
                self.change_edit(
                    Some(crate::app::history::Step::new(
                        "AI Film Dust Removal",
                        "Detected",
                    )),
                    |r| {
                        r.film_dust.enabled = true;
                        r.film_dust.asset = Some(asset);
                    },
                );
                self.view.retouch.show_film_dust = true;
            }
            Err(why) => {
                if !why.to_lowercase().contains("cancelled") {
                    self.core.document.film_dust_error = Some(why);
                }
            }
        }
    }

    /// What AI Film Dust Removal found on `im` for `dust`; starts a background heal
    /// when no render has produced it yet.
    pub(in crate::app) fn found_film_dust(
        &mut self,
        im: &Arc<CameraImage>,
        dust: &FilmDust,
    ) -> Option<Arc<Found>> {
        crate::develop::retouch::film_dust::applies(im, dust)?;
        let found = crate::develop::retouch::film_dust::found(im, dust);
        if found.is_none() && !self.preview.task.is_running() {
            self.heal_film_dust(im, dust);
        }
        found
    }

    /// Heals `im` of its AI-detected dust off the UI thread when no render has made it.
    pub(in crate::app) fn heal_film_dust(&mut self, im: &Arc<CameraImage>, dust: &FilmDust) {
        let key = crate::develop::retouch::film_dust::applies(im, dust);
        let document = &mut self.core.document;
        if document.film_dust_heal.is_running() && document.film_dust_heal_for == key {
            return;
        }
        let (generation, cancel) = document.film_dust_heal.start();
        document.film_dust_heal_for = key;
        let id = document.load_id();
        let im = im.clone();
        let recipe = crate::model::recipe::Recipe {
            film_dust: dust.clone(),
            ..Default::default()
        };
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let _ = crate::develop::quality::prepare_source(
                    &im,
                    &recipe,
                    rawmakase_cancel::Cancel::new(&cancel),
                );
                let _ = tx.send(crate::app::worker::Event::FilmDustHealed { id, generation });
            },
            move |tx, _| {
                let _ = tx.send(crate::app::worker::Event::FilmDustHealed { id, generation });
            },
        );
    }

    /// Toggles exclusion of `region` on the open photo as one Undoable History step.
    pub(in crate::app) fn toggle_film_dust_exclusion(&mut self, region: Region) {
        let Some(im) = self.core.document.full() else {
            return;
        };
        let frame = crate::model::image_frame::ImageFrame::new(im);
        let long = frame.long_edge().max(1.);
        let [cx, cy] = frame.to_source(region.centre);
        let radius_px = (region.radius * long).max(3.);
        if region.excluded {
            self.change_edit(
                Some(crate::app::history::Step::new(
                    "AI Film Dust Removal",
                    "Include Region",
                )),
                |r| {
                    r.film_dust.excluded.retain(|p| {
                        let [ex, ey] = frame.to_source(*p);
                        (ex - cx).hypot(ey - cy) > radius_px + 4.
                    });
                },
            );
        } else {
            self.change_edit(
                Some(crate::app::history::Step::new(
                    "AI Film Dust Removal",
                    "Exclude Region",
                )),
                |r| {
                    if r.film_dust.excluded.len() < MAX_EXCLUDED {
                        let p = [
                            region.centre[0].clamp(0., 1.),
                            region.centre[1].clamp(0., 1.),
                        ];
                        r.film_dust.excluded.push(p);
                    }
                },
            );
        }
    }
}

fn status(
    dust: &FilmDust,
    installed: bool,
    detecting: bool,
    detect_progress: Option<(usize, usize)>,
    found: Option<&Found>,
) -> String {
    use crate::app::formatting::plural;
    if detecting {
        return match detect_progress {
            Some((done, total)) if total > 0 => {
                format!("Detecting dust… {done}/{total} tiles")
            }
            _ => "Detecting dust…".into(),
        };
    }
    if dust.asset.is_none() {
        return if installed {
            "Click Detect dust to find dust and hairs on this negative.".into()
        } else {
            format!(
                "Download the {} MB model to detect dust and hairs on this negative.",
                rawmakase_dust::pack::megabytes()
            )
        };
    }
    if !dust.enabled {
        return "Turn on to heal detected dust.".into();
    }
    let Some(found) = found else {
        return "Healing dust…".into();
    };
    match found.refused {
        Some(Refusal::SizeMismatch) => {
            "Nothing healed: the saved dust map doesn't match this photo's size. Re-detect to \
             update it."
                .into()
        }
        Some(Refusal::TooMuch(percent)) => format!(
            "Nothing healed: {percent:.1}% of the photo looks like dust. Lower the Sensitivity."
        ),
        None if found.healed_regions == 0 && found.excluded_regions == 0 => {
            "No defects detected at this sensitivity.".into()
        }
        None if found.excluded_regions > 0 => format!(
            "{} healed, {} excluded ({} px)",
            plural(found.healed_regions, "region", "regions"),
            found.excluded_regions,
            found.pixels
        ),
        None => format!(
            "{} healed ({} px)",
            plural(found.healed_regions, "region", "regions"),
            found.pixels
        ),
    }
}

fn separator(ui: &mut egui::Ui) {
    let left = ui.min_rect().left();
    let width = ui.available_width();
    let y = ui.cursor().top();
    let stroke = egui::Stroke::new(1., theme::palette(ui.ctx()).tone(Tone::OUTLINE));
    ui.painter().hline(left..=left + width, y, stroke);
}

/// Returns the index of the detected dust ring under `pos`, if any.
pub(in crate::app) fn hit_region(
    found: &Found,
    pos: Pos2,
    to_screen: impl Fn([f32; 2]) -> Pos2,
    radius_on_screen: impl Fn([f32; 2], f32) -> Vec2,
) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for (i, region) in found.regions.iter().enumerate() {
        let c = to_screen(region.centre);
        let r =
            (radius_on_screen(region.centre, region.radius) + Vec2::splat(2.)).max(Vec2::splat(6.));
        let hit_r = r.x.max(r.y).max(8.);
        let d = c.distance(pos);
        if d <= hit_r && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((i, d));
        }
    }
    best.map(|(i, _)| i)
}

/// Draws AI Film Dust Removal's detected regions on the photo: active regions in
/// magenta, excluded regions in muted grey with a diagonal slash, and the hovered
/// ring highlighted.
pub(in crate::app) fn draw_regions(
    painter: &egui::Painter,
    found: &Found,
    hovered: Option<usize>,
    to_screen: impl Fn([f32; 2]) -> Pos2,
    radius_on_screen: impl Fn([f32; 2], f32) -> Vec2,
) {
    for (i, region) in found.regions.iter().enumerate() {
        let r = (radius_on_screen(region.centre, region.radius) + Vec2::splat(2.))
            .max(Vec2::splat(3.5));
        let c = to_screen(region.centre);
        let is_hovered = hovered == Some(i);
        let (color, width) = if region.excluded {
            (DUST_EXCLUDED, if is_hovered { 2.2 } else { 1.3 })
        } else if is_hovered {
            (DUST_HOVER, 2.4)
        } else {
            (DUST, 1.5)
        };
        let stroke = egui::Stroke::new(width, color);
        let points = (0..24)
            .map(|k| {
                let t = k as f32 / 24. * std::f32::consts::TAU;
                c + Vec2::new(t.cos() * r.x, t.sin() * r.y)
            })
            .collect();
        painter.add(egui::Shape::closed_line(points, stroke));
        if region.excluded {
            let d = Vec2::new(r.x * 0.7, r.y * 0.7);
            painter.line_segment([c - d, c + d], stroke);
        }
    }
}

#[cfg(test)]
#[path = "film_dust_editor_tests.rs"]
mod editor_tests;
