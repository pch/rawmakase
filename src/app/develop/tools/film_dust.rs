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
        let recipe = self.core.document.edit.recipe();
        let detecting = self.core.document.film_dust_detect.is_running();
        if recipe.negative.is_none()
            && !recipe.film_dust.enabled
            && recipe.film_dust.asset.is_none()
            && !detecting
        {
            return;
        }

        crate::app::ui::widgets::set_edit_context(ui, "AI Film Dust");
        let mut draft = self.begin_draft();
        let mut step = crate::app::develop::step_name::StepName::default();
        let mut dust = draft.film_dust.clone();
        let ir_dust = draft.infrared_dust.clone();
        crate::app::ui::widgets::take_peeked(ui);

        let installed = self.core.film_dust_model.installed();
        let install_progress = self.core.film_dust_model.progress();
        let install_failure = self.core.film_dust_model.failure().map(str::to_string);
        let detect_unavailable = self.film_dust_detect_unavailable(&im);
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
            let can_toggle = !self.core.document.edit.save_state().is_protected()
                && (dust.asset.is_some()
                    || (installed && detect_unavailable.is_none())
                    || dust.enabled);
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
                    if dust.enabled
                        && dust.asset.is_none()
                        && installed
                        && !detecting
                        && detect_unavailable.is_none()
                    {
                        want_detect = true;
                    }
                    // A detection under way turns removal on when it lands
                    // ([`Editor::film_dust_detected`]): switching it off stops it.
                    if !dust.enabled && detecting {
                        want_cancel_detect = true;
                    }
                }
                ui.add(egui::Label::new("Remove dust (AI)").wrap());
            });
        });

        if !installed {
            band(ui, "Model", |ui| {
                title(ui, rawmakase_dust::pack::TITLE);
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

        if installed || detecting {
            ui.add_space(space::XS);
            indented(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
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
                    } else if installed {
                        let label = if dust.asset.is_some() {
                            "Re-detect"
                        } else {
                            "Detect dust"
                        };
                        let clicked = ui
                            .add_enabled_ui(detect_unavailable.is_none(), |ui| {
                                if dust.asset.is_none() {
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
                                    .on_hover_text(
                                        "Run local AI dust detection again on this negative",
                                    )
                                    .clicked()
                                }
                            })
                            .inner;
                        if clicked {
                            want_detect = true;
                        }
                    }
                    if installed
                        && !detecting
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
                                "Delete the AI dust model from this computer; saved edits keep \
                                 their dust maps",
                            )
                            .clicked()
                    {
                        want_remove_model = true;
                    }
                });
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
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                    ui.checkbox(&mut self.view.retouch.show_film_dust, "Show detected dust")
                        .on_hover_text(
                            "Outline detected dust on the photo; click any ring to exclude or \
                             include that repair",
                        );
                });
                if !dust.excluded.is_empty() {
                    indented(ui, |ui| {
                        ui.spacing_mut().button_padding = egui::vec2(space::M, space::XXS);
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("Reset exclusions")
                                        .size(crate::app::ui::design::text::SMALL),
                                )
                                .min_size(egui::vec2(0., 22.)),
                            )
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

        let recipe = self.effective_recipe();
        let dust_im = self
            .effective_image_for(&recipe)
            .unwrap_or_else(|| im.clone());
        let found = self.found_film_dust(&dust_im, &ir_dust, &dust);
        let heal_error = self
            .film_dust_heal_error(&dust_im, &ir_dust, &dust)
            .map(str::to_string);
        if let Some(err) = &detect_error {
            indented(ui, |ui| warning(ui, err));
        } else if let Some(err) = &heal_error {
            indented(ui, |ui| warning(ui, err));
        }
        if installed || has_asset || detecting {
            let line = status(StatusCtx {
                dust: &dust,
                installed,
                detecting,
                detect_progress,
                found: found.as_deref(),
                detect_unavailable,
                heal_failed: heal_error.is_some(),
                opened_from_copy: self.core.document.opened_from_copy(),
                is_fast: im.fast,
            });
            if !line.is_empty() {
                hint(ui, &line);
            }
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

        let waits_for_model = {
            let dust = &self.core.document.edit.recipe().film_dust;
            dust.enabled && dust.asset.is_none()
        };
        if !waits_for_model {
            self.core.document.film_dust_detect_after_install = None;
        }
        if want_install {
            self.core.document.film_dust_detect_after_install =
                waits_for_model.then(|| self.core.document.load_id());
            self.core
                .film_dust_model
                .install(None, self.core.tx.clone(), self.core.wake.clone());
        } else if want_cancel_install {
            self.core.document.film_dust_detect_after_install = None;
            self.core.film_dust_model.cancel();
        } else if want_remove_model {
            self.cancel_film_dust_detection();
            self.core
                .film_dust_model
                .remove(|| {}, self.core.tx.clone(), self.core.wake.clone());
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

    /// Why AI film dust detection cannot run on `im` right now, if any.
    pub(in crate::app) fn film_dust_detect_unavailable(
        &self,
        im: &CameraImage,
    ) -> Option<&'static str> {
        if self.core.document.opened_from_copy() {
            return Some("Connect the original file to detect dust.");
        }
        if self.core.document.edit.save_state().is_protected() {
            return Some("This edit is protected and cannot be changed.");
        }
        if im.fast {
            return Some("Waiting for the full-resolution photo…");
        }
        None
    }

    /// Starts off-thread AI film dust detection on the open full-resolution image.
    pub(in crate::app) fn start_film_dust_detection(&mut self) {
        let Some(pack_dir) = self.core.film_dust_model.path() else {
            return;
        };
        let Some(im) = self.core.document.full().cloned() else {
            return;
        };
        if self.film_dust_detect_unavailable(&im).is_some() {
            return;
        }
        // Exact scanner samples are read from the file only while it is known to be
        // the one the decoded image came from.
        let document = &self.core.document;
        let scan =
            document
                .path
                .clone()
                .zip(document.image_file.clone())
                .map(
                    |(path, decoded_from)| crate::app::develop::film_dust::ScanFile {
                        path,
                        decoded_from,
                    },
                );
        let id = self.core.document.load_id();
        let (generation, cancel) = self.core.document.film_dust_detect.start();
        self.core.document.film_dust_detect_on = self.core.document.edit.recipe().film_dust.enabled;
        self.core.document.film_dust_detect_after_install = None;
        let progress = Arc::new(crate::app::develop::film_dust::DetectProgress::default());
        self.core.document.film_dust_progress = Some(progress.clone());
        self.core.document.film_dust_error = None;
        let runtimes = crate::environment::onnx_runtime();
        let tx = self.core.tx.clone();
        let wake = self.core.wake.clone();
        let spawned = std::thread::Builder::new()
            .name("film-dust-detect".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    crate::app::develop::film_dust::detect_on_image(
                        scan.as_ref(),
                        &im,
                        &pack_dir,
                        &runtimes,
                        rawmakase_cancel::Cancel::new(&cancel),
                        &progress,
                        &wake,
                    )
                }))
                .unwrap_or_else(|_| Err("AI film dust detection stopped unexpectedly".into()));
                let _ = tx.send(crate::app::worker::Event::FilmDustDetected {
                    id,
                    generation,
                    result,
                });
                wake();
            });
        match spawned {
            Ok(handle) => self.core.film_dust_model.track(handle),
            Err(e) => {
                self.core.document.film_dust_detect.finish(generation);
                self.core.document.film_dust_progress = None;
                self.core.document.film_dust_error =
                    Some(format!("Could not start dust detection: {e}"));
            }
        }
    }

    /// Starts a detection requested alongside model download once both the
    /// model and the requesting photo's full-resolution image are ready.
    pub(in crate::app) fn maybe_start_pending_film_dust_detection(&mut self) {
        let Some(asked) = self.core.document.film_dust_detect_after_install else {
            return;
        };
        if asked != self.core.document.load_id()
            || !self.core.document.edit.recipe().film_dust.enabled
            || self.core.document.edit.recipe().film_dust.asset.is_some()
            || self.core.document.film_dust_detect.is_running()
        {
            self.core.document.film_dust_detect_after_install = None;
            return;
        }
        if !self.core.film_dust_model.installed() {
            return;
        }
        let Some(im) = self.core.document.full() else {
            return;
        };
        if im.fast && !self.core.document.opened_from_copy() {
            // Still refining the half-size RAW: keep the request until the
            // full-resolution `Event::Ready` arrives.
            return;
        }
        self.core.document.film_dust_detect_after_install = None;
        self.start_film_dust_detection();
    }

    /// Cancels an in-flight AI film dust detection on the open photo.
    pub(in crate::app) fn cancel_film_dust_detection(&mut self) {
        self.core.document.film_dust_detect.invalidate();
        self.core.document.film_dust_progress = None;
        self.core.document.film_dust_detect_after_install = None;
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
            // A stale result's map was never published, so dropping it here leaves
            // the store as it was, whatever another detection put there.
            return;
        }
        self.core.document.film_dust_detect.finish(generation);
        self.core.document.film_dust_progress = None;
        let current = self.core.document.edit.recipe().film_dust.clone();
        if self.core.document.film_dust_detect_on && !current.enabled {
            // Removal was on when this detection started and is off now: Undo or
            // History turned it off, as the switch would have, which cancels the
            // run. Its result would turn removal on again.
            return;
        }
        match result {
            Ok(done) => {
                self.core.document.film_dust_error = None;
                self.core.document.film_dust_heal_failed = None;
                let asset = done.asset;
                // Detection gives the same map for the same photo. One the edit
                // holds already stays as the store has it: publishing it again
                // would mark it unsaved with no change to the edit to save it by,
                // and keep it in memory for good.
                let held = current.asset.as_ref() == Some(&asset)
                    && crate::storage::mask_assets::resolve_dust_map(&asset.id).is_ok();
                if !held {
                    let published = crate::storage::mask_assets::publish(done.map);
                    debug_assert_eq!(published, asset.id);
                }
                let before = self.core.document.edit.recipe().clone();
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
                if !held && *self.core.document.edit.recipe() == before {
                    // Re-detecting repaired a missing or damaged dust map with
                    // the same content ID: the recipe itself did not change, so
                    // mark the edit dirty for autosave/flush to persist the
                    // republished bitmap and re-render Develop with it.
                    self.core.document.edit.mark_assets_changed();
                    self.schedule_edit();
                }
                self.view.retouch.show_film_dust = true;
            }
            Err(why) => {
                if !why.to_lowercase().contains("cancelled") {
                    self.core.document.film_dust_error = Some(why);
                }
            }
        }
    }

    /// Non-cancelled failure recorded for `(ir_dust, dust)` on `im`, if any.
    pub(in crate::app) fn film_dust_heal_error(
        &self,
        im: &CameraImage,
        ir_dust: &crate::model::infrared_dust::InfraredDust,
        dust: &FilmDust,
    ) -> Option<&str> {
        let key = (
            crate::develop::retouch::infrared::applies(im, ir_dust),
            crate::develop::retouch::film_dust::applies(im, dust)?,
        );
        self.core
            .document
            .film_dust_heal_failed
            .as_ref()
            .filter(|(failed_key, _)| *failed_key == key)
            .map(|(_, why)| why.as_str())
    }

    /// What AI Film Dust Removal found on `im` for `(ir_dust, dust)`; starts a
    /// background heal when no render has produced it yet (unless this key already
    /// failed with an asset error).
    pub(in crate::app) fn found_film_dust(
        &mut self,
        im: &Arc<CameraImage>,
        ir_dust: &crate::model::infrared_dust::InfraredDust,
        dust: &FilmDust,
    ) -> Option<Arc<Found>> {
        let ai_key = crate::develop::retouch::film_dust::applies(im, dust)?;
        let ir_key = crate::develop::retouch::infrared::applies(im, ir_dust);
        let found = crate::develop::retouch::film_dust::found(im, dust, ir_key);
        let failed = self
            .core
            .document
            .film_dust_heal_failed
            .as_ref()
            .is_some_and(|(k, _)| *k == (ir_key, ai_key));
        if found.is_some() && failed {
            // Healed since: the failure recorded for this setting is no longer so.
            self.core.document.film_dust_heal_failed = None;
        } else if found.is_none() && !failed && !self.preview.task.is_running() {
            self.heal_film_dust(im, ir_dust, dust, None);
        }
        found
    }

    /// Heals `im` of its AI-detected dust (over `ir_dust`) off the UI thread when no
    /// render has made it, and `ai`, the AI Denoise source a render would blend,
    /// with it.
    pub(in crate::app) fn heal_film_dust(
        &mut self,
        im: &Arc<CameraImage>,
        ir_dust: &crate::model::infrared_dust::InfraredDust,
        dust: &FilmDust,
        ai: Option<crate::develop::AiSource>,
    ) {
        let Some(ai_key) = crate::develop::retouch::film_dust::applies(im, dust) else {
            return;
        };
        let ir_key = crate::develop::retouch::infrared::applies(im, ir_dust);
        let key = Some((ir_key, ai_key));
        let document = &mut self.core.document;
        if document.film_dust_heal.is_running() && document.film_dust_heal_for == key {
            return;
        }
        let (generation, cancel) = document.film_dust_heal.start();
        document.film_dust_heal_for = key;
        let id = document.load_id();
        let im = im.clone();
        let recipe = crate::model::recipe::Recipe {
            infrared_dust: ir_dust.clone(),
            film_dust: dust.clone(),
            ..Default::default()
        };
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let healing = rawmakase_cancel::Cancel::new(&cancel);
                let healed = crate::develop::quality::prepare_source(&im, &recipe, healing)
                    .and_then(|()| match &ai {
                        Some(ai) => ai.healed(&im, &recipe, healing).map(drop),
                        None => Ok(()),
                    });
                let error = match healed {
                    Ok(()) => None,
                    Err(e) if cancel.load(std::sync::atomic::Ordering::Relaxed) => {
                        let _ = e;
                        None
                    }
                    Err(e) => Some(format!("{e:#}")),
                };
                let _ = tx.send(crate::app::worker::Event::FilmDustHealed {
                    id,
                    generation,
                    error,
                });
            },
            move |tx, message| {
                let _ = tx.send(crate::app::worker::Event::FilmDustHealed {
                    id,
                    generation,
                    error: Some(message),
                });
            },
        );
    }

    /// Toggles exclusion of `region` on the open photo as one Undoable History step.
    pub(in crate::app) fn toggle_film_dust_exclusion(&mut self, region: Region) {
        if self.core.document.full().is_none() {
            return;
        }
        if region.excluded {
            let matched = region.excluded_points;
            self.change_edit(
                Some(crate::app::history::Step::new(
                    "AI Film Dust Removal",
                    "Include Region",
                )),
                |r| {
                    // The points that exclude this region, and no others: a point
                    // near its ring that excludes a neighbour stays the neighbour's.
                    r.film_dust.excluded.retain(|p| {
                        !matched.iter().any(|m| {
                            m[0].to_bits() == p[0].to_bits() && m[1].to_bits() == p[1].to_bits()
                        })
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

struct StatusCtx<'a> {
    dust: &'a FilmDust,
    installed: bool,
    detecting: bool,
    detect_progress: Option<(usize, usize)>,
    found: Option<&'a Found>,
    detect_unavailable: Option<&'a str>,
    heal_failed: bool,
    opened_from_copy: bool,
    is_fast: bool,
}

fn status(ctx: StatusCtx<'_>) -> String {
    let StatusCtx {
        dust,
        installed,
        detecting,
        detect_progress,
        found,
        detect_unavailable,
        heal_failed,
        opened_from_copy,
        is_fast,
    } = ctx;
    use crate::app::formatting::plural;
    if detecting {
        return match detect_progress {
            Some((done, total)) if total > 0 => {
                format!("Detecting dust… {done}/{total} tiles")
            }
            _ => "Detecting dust…".into(),
        };
    }
    if heal_failed {
        return String::new();
    }
    if dust.asset.is_none() {
        if let Some(reason) = detect_unavailable {
            return reason.into();
        }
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
    if is_fast {
        return if opened_from_copy {
            "Dust map kept; reconnect the original file to heal.".into()
        } else {
            "Healing dust once the full photo loads…".into()
        };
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

/// Returns the index of the detected dust ring under `pos`, if any, among those
/// drawn: the regions are of the whole frame, and the photo is drawn in `shown`,
/// so a ring the crop leaves out, or a point beside the photo, hits nothing.
pub(in crate::app) fn hit_region(
    found: &Found,
    pos: Pos2,
    shown: egui::Rect,
    to_screen: impl Fn([f32; 2]) -> Pos2,
    radius_on_screen: impl Fn([f32; 2], f32) -> Vec2,
) -> Option<usize> {
    if !shown.contains(pos) {
        return None;
    }
    let mut best: Option<(usize, f32)> = None;
    for (i, region) in found.regions.iter().enumerate() {
        let c = to_screen(region.centre);
        if !shown.contains(c) {
            continue;
        }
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
    let clip = painter.clip_rect();
    for (i, region) in found.regions.iter().enumerate() {
        let c = to_screen(region.centre);
        // Match `hit_region`: skip rings whose centre lies outside the visible
        // photo rectangle so cropped-out rings are neither drawn as unclickable
        // arcs nor built into 24-point paths on dense maps.
        if !clip.contains(c) {
            continue;
        }
        let r = (radius_on_screen(region.centre, region.radius) + Vec2::splat(2.))
            .max(Vec2::splat(3.5));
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
