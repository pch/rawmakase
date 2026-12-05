//! Window-free Develop controllers promoted from `src/app/develop/` so `egui`
//! and native frontends share one authoritative owner for Auto, Upright,
//! Treatment/B&W, AI Denoise, Presets, Snapshots, Panel switches, and Reset.
use crate::ai_denoise::{CHANGED_SINCE_OPENED, Request, State, Update, finished};
use crate::app::core::AppCore;
use crate::app::develop::auto_kind::{AutoKind, apply_negative_levels, apply_white_balance};
use crate::app::develop::document::PendingTreatment;
use crate::app::preferences::session::FirstConversion;
use crate::app::presets::data::{AmountSession, AppliedPreset};
use crate::app::worker::Event;
use crate::camera_data::{CameraImage, Metadata};
use crate::catalog::SnapshotSettings;
use crate::develop::black_white::TreatmentChoice;
use crate::develop::{AiSource, AutoMix, AutoTone, ColorSpread, Geometry};
use crate::edit_session::history::{Mark, Step};
use crate::model::ai_denoise::AiDenoise;
use crate::model::negative::{FilmType, NegativeConversion};
use crate::model::panels::{Panel, PanelState};
use crate::model::recipe::{Recipe, Treatment};
use crate::model::transform::{LensInputs, UprightMode};
use crate::model::white_balance::NamedWhiteBalance;
use crate::session::{DevelopTab, Module, PanelChange};
use anyhow::Context as _;
use rawmakase_cancel::Cancel;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Everything an Auto estimate of `kind` was fitted against: `r` without the
/// settings it chooses.
pub fn auto_inputs(kind: AutoKind, r: &Recipe) -> Recipe {
    match kind {
        AutoKind::Settings | AutoKind::Slider(_) => crate::develop::auto_tone_basis(r),
        AutoKind::WhiteBalance => Recipe {
            wb: [1.; 3],
            temperature: 0.,
            tint: 0.,
            incremental_temperature: 0.,
            incremental_tint: 0.,
            auto_white_balance: None,
            ..r.clone()
        },
        AutoKind::Negative => Recipe {
            negative: r.negative.as_ref().map(|n| NegativeConversion {
                dmin: [0.; 3],
                dmax: [0.; 3],
                ..n.clone()
            }),
            ..r.clone()
        },
    }
}

/// What an Upright analysis measures: orientation and rendered lens correction.
pub fn upright_inputs(r: &Recipe) -> (u8, bool, bool, LensInputs) {
    (r.rotation, r.flip_x, r.flip_y, LensInputs::of(r))
}

/// What Auto black & white measures for the open photo: its colors and camera.
pub struct PhotoColors {
    spread: ColorSpread,
    metadata: Metadata,
}

impl PhotoColors {
    pub fn auto_mix(&self) -> AutoMix<'_> {
        AutoMix {
            spread: &self.spread,
            metadata: &self.metadata,
        }
    }
}

impl AppCore {
    // --- Raw defaults & Treatment / B&W ---

    /// The open photo's raw defaults: as last resolved, else resolved now.
    pub fn photo_defaults_core(&self) -> Option<crate::raw_defaults::Resolved> {
        if let Some(defaults) = &self.document.defaults {
            return Some(defaults.clone());
        }
        let m = self.document.metadata.as_ref()?;
        Some(self.raw_defaults().resolve(m, &self.document.profiles))
    }

    /// The open photo's colors, once decoded.
    pub fn photo_colors_core(&self) -> Option<PhotoColors> {
        Some(PhotoColors {
            spread: self.document.color_spread()?,
            metadata: self.document.metadata.clone()?,
        })
    }

    /// The Auto mix a first conversion applies: none while the preference is off.
    pub fn first_conversion_colors_core(&self) -> Option<PhotoColors> {
        match self.session.first_conversion {
            FirstConversion::AutoMix => self.photo_colors_core(),
            FirstConversion::KeepMix => None,
        }
    }

    /// Keeps the Treatment of `recipe` with a newly chosen profile so profile
    /// selection and its treatment transition commit in one History step.
    pub fn apply_profile_treatment_core(
        &self,
        recipe: &mut Recipe,
        old: Option<&crate::camera_profiles::CameraProfile>,
    ) {
        let converts = crate::model::recipe::is_monochrome(recipe.profile.as_deref())
            && !crate::model::recipe::is_monochrome(old)
            && !recipe.effects.monochrome
            && recipe.effects.gray_mix == [0.; 8];
        let colors = converts
            .then(|| self.first_conversion_colors_core())
            .flatten();
        let first = colors.as_ref().map(PhotoColors::auto_mix);
        recipe.follow_profile_treatment(old, first);
    }

    /// Sets Treatment (`Color` or `BlackWhite`) headlessly, deferring until
    /// decoded if a first-conversion Auto mix is needed.
    pub fn set_treatment_headless(&mut self, treatment: Treatment) -> bool {
        self.document.pending_treatment = None;
        if self.document.edit.recipe().treatment() == treatment {
            return false;
        }
        let needs_auto = treatment == Treatment::BlackWhite
            && self.session.first_conversion == FirstConversion::AutoMix
            && self.document.edit.recipe().effects.gray_mix == [0.; 8];
        let colors = needs_auto.then(|| self.photo_colors_core()).flatten();
        if needs_auto && colors.is_none() {
            self.document.pending_treatment = Some(PendingTreatment {
                treatment,
                recipe: self.document.edit.recipe().clone(),
            });
            self.messages
                .note("Converting to Black & White once the photo is decoded");
            return false;
        }
        let first = colors.as_ref().map(PhotoColors::auto_mix);
        let color_profile = self.photo_defaults_core().and_then(|d| d.recipe.profile);
        let metadata = self.document.metadata.clone();
        let profiles = self.document.profiles.clone();
        let name = match treatment {
            Treatment::Color => "Convert to Color",
            Treatment::BlackWhite => "Convert to Black & White",
        };
        let (changed, _) =
            self.change_edit_core(Some(Step::new(name, "")), |recipe| match &metadata {
                Some(m) => {
                    recipe.choose_treatment(treatment, first, color_profile, &profiles, m);
                }
                None => recipe.set_treatment(treatment, first),
            });
        if changed {
            self.sync_undo_core();
            self.schedule_headless(true);
        }
        changed
    }

    /// Switches between Color and Black & White headlessly (`V`).
    pub fn toggle_treatment_headless(&mut self) -> bool {
        let shown = self
            .document
            .pending_treatment
            .take()
            .map_or_else(|| self.document.edit.recipe().treatment(), |p| p.treatment);
        self.set_treatment_headless(match shown {
            Treatment::Color => Treatment::BlackWhite,
            Treatment::BlackWhite => Treatment::Color,
        })
    }

    /// Completes a deferred Black & White conversion once the photo decodes.
    pub fn finish_pending_treatment_headless(&mut self) -> bool {
        if self.document.full().is_none() {
            return false;
        }
        let Some(pending) = self.document.pending_treatment.as_ref() else {
            return false;
        };
        if pending.recipe != *self.document.edit.recipe() {
            self.document.pending_treatment = None;
            return false;
        }
        let treatment = pending.treatment;
        if self.document.edit.recipe().treatment() == treatment {
            self.document.pending_treatment = None;
            return false;
        }
        let needs_auto = treatment == Treatment::BlackWhite
            && self.session.first_conversion == FirstConversion::AutoMix
            && self.document.edit.recipe().effects.gray_mix == [0.; 8];
        let colors = needs_auto.then(|| self.photo_colors_core()).flatten();
        if needs_auto && colors.is_none() {
            return false;
        }
        self.document.pending_treatment = None;
        let color_profile = self.photo_defaults_core().and_then(|d| d.recipe.profile);
        let metadata = self.document.metadata.clone();
        let profiles = self.document.profiles.clone();
        let name = match treatment {
            Treatment::Color => "Convert to Color",
            Treatment::BlackWhite => "Convert to Black & White",
        };
        let (changed, _) = self.change_edit_core(Some(Step::new(name, "")), |recipe| {
            let first = colors.as_ref().map(PhotoColors::auto_mix);
            match &metadata {
                Some(m) => {
                    recipe.choose_treatment(treatment, first, color_profile, &profiles, m);
                }
                None => recipe.set_treatment(treatment, first),
            }
        });
        if changed {
            self.sync_undo_core();
            self.schedule_headless(true);
        }
        changed
    }

    /// Sets the Black & White mix from the photo's colors as one History step.
    pub fn auto_black_white_mix_headless(&mut self) -> bool {
        let Some(colors) = self.photo_colors_core() else {
            return false;
        };
        let mix = colors.auto_mix().for_recipe(self.document.edit.recipe());
        if self.document.edit.recipe().effects.gray_mix == mix {
            return false;
        }
        let (changed, _) =
            self.change_edit_core(Some(Step::new("Black & White Mix", "Auto")), |r| {
                r.effects.gray_mix = mix;
            });
        if changed {
            self.sync_undo_core();
            self.schedule_headless(true);
        }
        changed
    }

    // --- Auto Tone / Auto WB / Auto Negative ---

    /// Whether the tone sliders, Vibrance and Saturation match the last Auto
    /// Tone run and nothing Auto measures has changed since.
    pub fn auto_in_effect_core(&self) -> bool {
        let r = self.document.edit.recipe();
        if let Some((seen, in_effect)) = &*self.document.auto_effect.borrow()
            && seen == r
        {
            return *in_effect;
        }
        let in_effect = self.document.auto_applied.as_ref().is_some_and(|a| {
            AutoTone::of(a) == AutoTone::of(r)
                && auto_inputs(AutoKind::Settings, a) == auto_inputs(AutoKind::Settings, r)
        });
        *self.document.auto_effect.borrow_mut() = Some((r.clone(), in_effect));
        in_effect
    }

    /// Starts an off-thread Auto estimate; arrives as [`Event::Auto`].
    pub fn start_auto_core(&mut self, kind: AutoKind) {
        let Some(im) = self.document.full().cloned() else {
            return;
        };
        if self.document.auto.is_running() {
            return;
        }
        if kind == AutoKind::Negative && self.document.edit.recipe().negative.is_none() {
            return;
        }
        let (_, cancel) = self.document.auto.start();
        let id = self.document.load_id();
        let base = self.document.edit.recipe().clone();
        let input = auto_inputs(kind, &base);
        let cached = match (kind, &self.document.auto_tone_cache) {
            (AutoKind::Settings | AutoKind::Slider(_), Some((basis, tone))) if *basis == input => {
                Some(*tone)
            }
            _ => None,
        };
        self.document.auto_input = Some(input);
        self.document.auto_started_image = Some(self.document.image_generation);
        crate::app::task::spawn(
            self.tx.clone(),
            self.wake.clone(),
            move |tx| {
                let mut holder_in_crop = false;
                let result = match kind {
                    AutoKind::Settings | AutoKind::Slider(_) => match cached {
                        Some(tone) => {
                            let mut auto = base.clone();
                            tone.apply(&mut auto);
                            Ok(auto)
                        }
                        None => crate::develop::auto_tone(&im, &base, Cancel::new(&cancel)),
                    },
                    AutoKind::WhiteBalance => {
                        crate::develop::auto_white_balance(&im, &base, Cancel::new(&cancel))
                    }
                    AutoKind::Negative => {
                        crate::develop::auto_negative(&im, &base, Cancel::new(&cancel)).map(
                            |levels| {
                                holder_in_crop = levels.holder_in_crop;
                                Recipe {
                                    negative: Some(levels.conversion),
                                    ..base.clone()
                                }
                            },
                        )
                    }
                }
                .map(Box::new)
                .map_err(|e| format!("Auto: {e:#}"));
                let _ = tx.send(Event::Auto {
                    id,
                    kind,
                    result,
                    holder_in_crop,
                });
            },
            move |tx, _| {
                let result = Err("Auto: the estimate failed unexpectedly".to_owned());
                let _ = tx.send(Event::Auto {
                    id,
                    kind,
                    result,
                    holder_in_crop: false,
                });
            },
        );
    }

    /// Applies an [`Event::Auto`] reply headlessly as one History step.
    pub fn apply_auto_ready_headless(
        &mut self,
        kind: AutoKind,
        result: Result<Box<Recipe>, String>,
    ) {
        self.document.auto.invalidate();
        let started_image = self.document.auto_started_image.take();
        let fitted = self
            .document
            .auto_input
            .take()
            .or_else(|| result.as_deref().ok().map(|r| auto_inputs(kind, r)));
        let current_inputs = auto_inputs(kind, self.document.edit.recipe());
        if fitted.is_some_and(|f| f != current_inputs) {
            self.start_auto_core(kind);
            return;
        }
        let auto = match result {
            Ok(auto) => auto,
            Err(e) => {
                self.messages.fail(e);
                return;
            }
        };
        if matches!(kind, AutoKind::Settings | AutoKind::Slider(_))
            && started_image == Some(self.document.image_generation)
        {
            self.document.auto_tone_cache = Some((current_inputs, AutoTone::of(&auto)));
        }
        if self.document.edit.history().in_gesture() {
            self.finish_gesture_core();
        }
        let step = match kind {
            AutoKind::Settings => Step::new("Auto Settings", ""),
            AutoKind::WhiteBalance => Step::new("White Balance", "Auto"),
            AutoKind::Negative => Step::new("Negative", "Auto"),
            AutoKind::Slider(slider) => slider.step(&auto),
        };
        let mut applied = self.document.edit.recipe().clone();
        match kind {
            AutoKind::Settings => {
                AutoTone::of(&auto).apply(&mut applied);
                self.document.auto_applied = Some(applied.clone());
                self.document.auto_effect.take();
            }
            AutoKind::Slider(slider) => slider.apply(&auto, &mut applied),
            AutoKind::WhiteBalance => apply_white_balance(&auto, &mut applied),
            AutoKind::Negative => apply_negative_levels(&auto, &mut applied),
        }
        let (changed, _) = self.change_edit_core(Some(step), |r| *r = applied);
        if changed {
            self.sync_undo_core();
            self.schedule_headless(true);
        }
    }

    // --- Upright ---

    /// Starts off-thread Upright analysis on the full-size image; arrives as
    /// [`Event::Upright`].
    pub fn start_upright_core(&mut self) {
        let Some(im) = self.document.largest().cloned() else {
            return;
        };
        let (generation, _) = self.document.upright.start();
        let id = self.document.load_id();
        let base = self.document.edit.recipe().clone();
        let analysed = base.clone();
        crate::app::task::spawn(
            self.tx.clone(),
            self.wake.clone(),
            move |tx| {
                let result = Ok(crate::develop::upright::analyse(&im, &base));
                let _ = tx.send(Event::Upright {
                    id,
                    generation,
                    analysed: Box::new(base),
                    result,
                });
            },
            move |tx, _| {
                let _ = tx.send(Event::Upright {
                    id,
                    generation,
                    analysed: Box::new(analysed),
                    result: Err("Upright: the analysis failed unexpectedly".to_owned()),
                });
            },
        );
    }

    /// Starts Upright analysis when the active mode needs corrections that are
    /// not yet computed.
    pub fn ensure_upright_core(&mut self) {
        let u = &self.document.edit.recipe().upright;
        if !u.needs_analysis() || self.document.upright.is_running() {
            return;
        }
        if u.mode == UprightMode::Guided && u.corrections.len() == UprightMode::Guided.code() {
            if let Some(im) = self.document.full().cloned() {
                let mut issue = None;
                self.document.edit.store_analysis(|r, shown| {
                    if shown {
                        issue = crate::develop::guided::store(r, &im.metadata);
                    }
                    shown
                });
                if let Some(issue) = issue {
                    self.messages.warn(issue.message());
                }
            }
            return;
        }
        self.start_upright_core();
    }

    /// Stores finished Upright analysis corrections across matching History
    /// states and `document.before`. Returns `true` when the caller should
    /// schedule a re-render.
    pub fn apply_upright_ready_core(
        &mut self,
        generation: u64,
        analysed: &Recipe,
        result: Result<Vec<[f32; 9]>, String>,
    ) -> bool {
        if generation != self.document.upright.id() {
            return false;
        }
        self.document.upright.finish(generation);
        if self.document.edit.recipe().upright.corrections != analysed.upright.corrections {
            self.ensure_upright_core();
            return false;
        }
        if upright_inputs(analysed) != upright_inputs(self.document.edit.recipe()) {
            self.start_upright_core();
            return false;
        }
        let corrections = match result {
            Ok(c) => c,
            Err(e) => {
                self.messages.fail(e);
                return false;
            }
        };
        let fits = |r: &Recipe| {
            upright_inputs(r) == upright_inputs(analysed)
                && r.upright.corrections == analysed.upright.corrections
        };
        let metadata = self.document.full().map(|im| im.metadata.clone());
        let mut issue = None;
        let mut store = |r: &mut Recipe, shown: bool| {
            if !fits(r) {
                return false;
            }
            let solved = crate::develop::upright::store(r, &corrections, metadata.as_ref());
            if shown {
                issue = solved;
            }
            true
        };
        self.document.edit.store_analysis(&mut store);
        if let Some(before) = &mut self.document.before {
            store(before, false);
        }
        if let Some(issue) = issue {
            self.messages.warn(issue.message());
        }
        true
    }

    /// Sets the Transform panel's Upright mode headlessly, triggering analysis
    /// if needed.
    pub fn set_upright_mode_headless(&mut self, mode: UprightMode) -> bool {
        if self.document.edit.recipe().upright.mode == mode {
            return false;
        }
        let label = format!("{mode:?}");
        let (changed, _) = self.change_edit_core(Some(Step::new("Upright", label)), |r| {
            r.upright.mode = mode;
            if mode != UprightMode::Off {
                r.panels.set(Panel::Transform, PanelState::On);
            }
        });
        if changed {
            self.ensure_upright_core();
            self.sync_undo_core();
            self.schedule_headless(true);
        }
        changed
    }

    // --- AI Denoise ---

    /// Requests AI Denoise for the open photo when enabled, or releases any
    /// outstanding request when disabled.
    pub fn request_ai_denoise_core(
        &mut self,
        image: &Arc<CameraImage>,
        geometry: &Geometry,
        region: Option<[u32; 4]>,
    ) {
        let renders = self.document.edit.recipe().ai_denoise.renders();
        if !renders || self.document.opened_from_copy() {
            self.document.ai.release();
            return;
        }
        if !self.document.ai.needs_request(image) {
            return;
        }
        let Some(path) = self.document.path.clone() else {
            return;
        };
        let Some(file) = self.document.image_file.clone() else {
            self.document.ai.status = Some(State::Failed(CHANGED_SINCE_OPENED.into()));
            return;
        };
        if self.module == Module::Library {
            self.load_finished_ai_core(image, &file);
            return;
        }
        let model = self.ai_denoise_model.path();
        if model.is_none() {
            self.document.ai.status = Some(State::Failed(
                "Install the AI Denoise model to use it.".into(),
            ));
            return;
        }
        self.ai_denoise().set_model(model);
        let source_region = region.map(|[x, y, w, h]| {
            let (gw, gh) = (geometry.width.max(1) as f32, geometry.height.max(1) as f32);
            let corners = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)]
                .map(|(u, v)| geometry.source(u as f32 / gw, v as f32 / gh));
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for [cx, cy] in corners {
                (x0, y0, x1, y1) = (x0.min(cx), y0.min(cy), x1.max(cx), y1.max(cy));
            }
            let clamp = |v: f32, max: u32| v.clamp(0., max as f32) as u32;
            let (x0, y0) = (clamp(x0, image.width), clamp(y0, image.height));
            let (x1, y1) = (clamp(x1, image.width), clamp(y1, image.height));
            [x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)]
        });
        let wanted = Arc::new(AtomicBool::new(true));
        self.document.ai.requested = Some((Arc::downgrade(image), wanted.clone()));
        self.document.ai.status = Some(State::Queued);
        let (tx, wake) = (Mutex::new(self.tx.clone()), self.wake.clone());
        self.ai_denoise().request(Request {
            path,
            file,
            plain: image.clone(),
            region: source_region,
            wanted,
            sink: Arc::new(move |update| {
                let _ = tx
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .send(Event::AiDenoise(Box::new(update)));
                wake();
            }),
        });
    }

    fn load_finished_ai_core(&mut self, image: &Arc<CameraImage>, file: &crate::storage::Identity) {
        let looked = self.document.ai.looked_up.as_ref();
        if looked.is_some_and(|w| std::ptr::eq(w.as_ptr(), Arc::as_ptr(image))) {
            return;
        }
        self.document.ai.looked_up = Some(Arc::downgrade(image));
        let cache = self.ai_denoise().cache().clone();
        let Some(key) = finished(&cache, file) else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        if let Some(earlier) = self.document.ai.loading.replace(cancel.clone()) {
            earlier.store(true, Ordering::Relaxed);
        }
        self.ai_loupe
            .submit(crate::app::develop::ai_denoise_state::CachedLoad {
                cache,
                key,
                plain: image.clone(),
                cancel,
            });
    }

    /// Notes that a finished AI Denoise result was stored on disk for `path`.
    /// Returns `true` when the caller should re-render the current photo.
    pub fn ai_result_stored_core(&mut self, path: &Path) -> bool {
        if let Some(library) = &mut self.library {
            library.ai_result_stored(path);
        }
        if self.module == Module::Library
            && self.document.path.as_deref() == Some(path)
            && !self.document.ai.complete
        {
            self.document.ai.looked_up = None;
            return true;
        }
        false
    }

    /// The AI Denoise source a render of `image` with `setting` shows.
    pub fn shown_ai_source_core(
        &self,
        image: &Arc<CameraImage>,
        setting: &AiDenoise,
    ) -> Option<AiSource> {
        self.document
            .ai_source(image, setting)
            .filter(|_| self.module != Module::Library || self.document.ai.complete)
    }

    /// Applies an AI Denoise progress/result update. Returns `true` when the
    /// caller should schedule a re-render.
    pub fn ai_denoise_update_core(&mut self, update: Update) -> bool {
        let current = self
            .document
            .full()
            .is_some_and(|image| std::ptr::eq(update.plain.as_ptr(), Arc::as_ptr(image)));
        if !current {
            return false;
        }
        if self.document.ai.requested.is_none() && self.document.ai.loading.is_none() {
            return false;
        }
        if self.document.ai.complete && !matches!(update.state, State::Ready(_)) {
            return false;
        }
        let shown = matches!(update.state, State::Partial(_) | State::Ready(_));
        if let State::Partial(source) | State::Ready(source) = &update.state {
            self.document.ai.source = Some(source.clone());
        }
        match &update.state {
            State::Ready(_) => {
                self.document.ai.complete = true;
                self.document.ai.failed = false;
                self.document.ai.requested = None;
                if let Some(cancel) = self.document.ai.loading.take() {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            State::Failed(_) => {
                self.document.ai.failed = true;
                self.document.ai.requested = None;
            }
            _ => {}
        }
        let dropped = matches!(update.state, State::Failed(_))
            && !self.document.ai.complete
            && self.document.ai.source.take().is_some();
        self.document.ai.status = Some(update.state);
        (shown || dropped) && self.document.edit.recipe().ai_denoise.renders()
    }

    // --- Presets, Profiles, White Balance ---

    /// Scans the preset library on a worker thread (`Event::XmpLibrary`).
    pub fn reload_presets_core(&mut self) {
        let tx = self.tx.clone();
        let scan = self.presets.next_scan();
        let presets = self.libraries.presets.clone();
        crate::app::task::spawn(
            tx,
            self.wake.clone(),
            move |tx| {
                let library = Arc::new(presets.load());
                let _ = tx.send(Event::XmpLibrary { scan, library });
            },
            move |tx, error| {
                let _ = tx.send(Event::PresetScanFailed { scan, error });
            },
        );
    }

    /// Recomputes per-preset compatibility issues and profile substitutes for
    /// the open photo.
    pub fn refresh_preset_support_core(&mut self) -> bool {
        let had_preview = self.presets.preview.take().is_some();
        self.presets.hover = None;
        self.looks.hover = None;
        self.looks.menu_hover = None;
        let Some(m) = &self.document.metadata else {
            self.presets.clear_support();
            return had_preview;
        };
        let base = Recipe::with_profiles(m, &self.document.profiles);
        let issues = self
            .presets
            .library
            .presets
            .iter()
            .map(|p| {
                p.apply(
                    &base,
                    m,
                    &self.document.profiles,
                    None,
                    &self.libraries.lensfun,
                )
                .err()
                .map(|e| format!("{e:#}"))
            })
            .collect();
        let substitutes = self
            .presets
            .library
            .presets
            .iter()
            .map(|p| p.profile_substitute(m, &self.document.profiles))
            .collect();
        self.presets.set_support(issues, substitutes);
        had_preview
    }

    /// Applies preset `preset_id` to the open photo as one History step.
    pub fn apply_preset_headless(&mut self, preset_id: &str) -> anyhow::Result<AppliedPreset> {
        let Some(i) = self
            .presets
            .library
            .presets
            .iter()
            .position(|p| p.id == preset_id)
        else {
            anyhow::bail!("Unknown preset");
        };
        self.presets.preview = None;
        self.presets.hover = None;
        self.presets.amount = None;
        let library = self.presets.library.clone();
        let preset = &library.presets[i];
        let m = self
            .document
            .metadata
            .as_ref()
            .context("Open a photo in Develop first")?;
        let crate::presets::Applied {
            recipe,
            skipped,
            substitute,
        } = crate::presets::apply_to_photo(
            preset,
            self.document.edit.recipe(),
            m,
            &self.document.profiles,
            self.document
                .measures()
                .as_ref()
                .map(|m| m as &dyn crate::xmp::PhotoMeasures),
            &self.libraries.lensfun,
        )?;
        let before = self.document.edit.recipe().clone();
        let display_name = crate::presets::display_name(&preset.name);
        if self.replace_edit_core(recipe, Some(Step::new("Preset", display_name.clone()))) {
            self.sync_undo_core();
            self.schedule_headless(true);
        }
        let full = self.document.edit.recipe().clone();
        self.presets.amount = Some(AmountSession {
            name: display_name.clone(),
            amount: 1.,
            scale: crate::presets::amount::PresetAmount::new(preset, before, full.clone()).ok(),
            shown: full,
        });
        self.presets.selected = preset.id.clone();
        let applied = AppliedPreset {
            name: display_name,
            substitute,
            skipped,
        };
        self.messages.note(applied.to_string());
        Ok(applied)
    }

    /// Chooses a camera/look profile (`None` = Default camera matrix) as one
    /// History step, preserving Treatment transitions.
    pub fn set_profile_headless(&mut self, profile_index: Option<usize>) -> bool {
        let next = match profile_index {
            Some(idx) => match self.document.profiles.get(idx).cloned() {
                Some(p) => Some(p),
                None => return false,
            },
            None => None,
        };
        let label = next
            .as_ref()
            .map_or_else(|| "Default (camera matrix)".to_string(), |p| p.name.clone());
        let old = self.document.edit.recipe().profile.clone();
        let mut draft = self.document.edit.recipe().clone();
        draft.profile = next;
        self.apply_profile_treatment_core(&mut draft, old.as_deref());
        let (changed, _) = self.change_edit_core(Some(Step::new("Profile", label)), |r| *r = draft);
        if changed {
            self.sync_undo_core();
            self.schedule_headless(true);
        }
        changed
    }

    /// Applies a White Balance preset (`As Shot`, `Auto`, or one of
    /// [`NamedWhiteBalance`]) headlessly.
    pub fn set_white_balance_preset_headless(&mut self, preset: &str) -> bool {
        if preset.eq_ignore_ascii_case("auto") {
            self.start_auto_core(AutoKind::WhiteBalance);
            return true;
        }
        let Some(metadata) = self.document.metadata.clone() else {
            return false;
        };
        if preset.eq_ignore_ascii_case("as_shot") || preset.eq_ignore_ascii_case("As Shot") {
            let (changed, _) =
                self.change_edit_core(Some(Step::new("White Balance", "As Shot")), |r| {
                    r.reset_white_balance(&metadata);
                });
            if changed {
                self.sync_undo_core();
                self.schedule_headless(true);
            }
            return changed;
        }
        if metadata.is_rendered() {
            return false;
        }
        let Some(named) = NamedWhiteBalance::ALL
            .into_iter()
            .find(|w| w.name().eq_ignore_ascii_case(preset))
        else {
            return false;
        };
        let (changed, _) =
            self.change_edit_core(Some(Step::new("White Balance", named.name())), |r| {
                let values = named.values();
                r.temperature = values.temperature;
                r.tint = values.tint;
                r.update_wb(&metadata);
                r.auto_white_balance = None;
            });
        if changed {
            self.sync_undo_core();
            self.schedule_headless(true);
        }
        changed
    }

    // --- Reset, Panel switches, and Workspace panel visibility ---

    /// Resets the open photo to its resolved raw defaults as one History step.
    pub fn reset_all_headless(&mut self) -> bool {
        let Some(defaults) = self.photo_defaults_core() else {
            return false;
        };
        if self.replace_edit_core(defaults.recipe, Some(Step::new("Reset", ""))) {
            self.sync_undo_core();
            self.schedule_headless(true);
            true
        } else {
            false
        }
    }

    /// Resets a single Develop panel's settings to defaults as one History step.
    pub fn reset_panel_headless(&mut self, panel: Panel) -> bool {
        let defaults = Recipe::default();
        let label = format!("Reset {panel:?}");
        let (changed, _) = self.change_edit_core(Some(Step::new(label, "")), |r| {
            let mut copy = r.clone();
            copy.panels.set(panel, PanelState::Off);
            let bypassed = copy.as_rendered().into_owned();
            // Keep all other panels and switches intact; reset only `panel`'s fields.
            let saved_panels = r.panels.clone();
            *r = bypassed;
            r.panels = saved_panels;
            if panel == Panel::Effects {
                r.effects.reset_post_crop();
            } else if panel == Panel::Detail {
                r.sharpening = defaults.sharpening;
            }
        });
        if changed {
            self.sync_undo_core();
            self.schedule_headless(true);
        }
        changed
    }

    /// Switches a Develop panel on or off (`recipe.panels`) as one History step.
    pub fn set_panel_enabled_headless(&mut self, panel: Panel, enabled: bool) -> bool {
        let target = if enabled {
            PanelState::On
        } else {
            PanelState::Off
        };
        if self.document.edit.recipe().panels.state(panel) == target {
            return false;
        }
        let state_label = if enabled { "On" } else { "Off" };
        let (changed, _) =
            self.change_edit_core(Some(Step::new(format!("{panel:?}"), state_label)), |r| {
                r.panels.set(panel, target);
            });
        if changed {
            self.sync_undo_core();
            self.schedule_headless(true);
        }
        changed
    }

    /// Applies a workspace panel collapse/expand change (`Tab`, `Shift+Tab`,
    /// `F6`–`F8`) and persists the panel layout to `session.json`.
    pub fn change_panels_headless(&mut self, change: PanelChange) -> bool {
        if self.chrome.hidden(self.module) {
            let _ = self.chrome.show();
            return true;
        }
        let layout = self.panels.of(self.module);
        let last = self
            .tabbed
            .filter(|(m, _)| *m == self.module)
            .map(|(_, tabbed)| tabbed);
        let (next, tabbed) = layout.changed_from(change, last, self.module);
        self.panels.set(self.module, next);
        self.tabbed = tabbed.map(|tabbed| (self.module, tabbed));
        if let Err(e) = self.save_session_core() {
            self.messages.warn(format!("Panel layout not saved: {e:#}"));
        }
        true
    }

    /// Switches the Develop side tab (`Presets`, `Looks`, `History`).
    pub fn set_develop_tab_headless(&mut self, tab: DevelopTab) {
        if self.panels.develop_tab == tab {
            return;
        }
        self.clear_hover_preview();
        self.panels.develop_tab = tab;
        let _ = self.save_session_core();
    }

    // --- Snapshots & History ---

    /// Creates a new snapshot of the open catalog photo and reloads the list.
    pub fn create_snapshot_headless(&mut self, name: Option<String>) -> Option<i64> {
        let (Some(library), Some(photo)) = (&mut self.library, self.document.catalog_photo) else {
            return None;
        };
        let label = name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Snapshot {}", self.document.snapshots.list.len() + 1));
        let recipe = self.document.edit.recipe();
        match library.session.add_snapshot(photo, &label, recipe) {
            Ok(id) => {
                self.document.snapshots.list = library
                    .session
                    .catalog()
                    .snapshots(photo)
                    .unwrap_or_default();
                Some(id)
            }
            Err(e) => {
                self.messages.fail(format!("Snapshot not saved: {e:#}"));
                None
            }
        }
    }

    /// Applies snapshot `id` to the open photo as one History step.
    pub fn apply_snapshot_headless(&mut self, id: i64) -> bool {
        let Some(snapshot) = self
            .document
            .snapshots
            .list
            .iter()
            .find(|s| s.id == id)
            .cloned()
        else {
            return false;
        };
        let recipe = match snapshot.settings {
            SnapshotSettings::Recipe(recipe) => *recipe,
            SnapshotSettings::Lightroom(text) => {
                let Some(m) = self.document.metadata.as_ref() else {
                    return false;
                };
                match crate::lr_develop::convert_develop(
                    &text,
                    m,
                    &self.document.profiles,
                    self.document
                        .measures()
                        .as_ref()
                        .map(|m| m as &dyn crate::xmp::PhotoMeasures),
                ) {
                    Ok((recipe, skipped)) => {
                        if !skipped.is_empty() {
                            self.messages
                                .warn(format!("Snapshot · not rendered: {}", skipped.join(", ")));
                        }
                        recipe
                    }
                    Err(e) => {
                        self.messages.fail(format!("Snapshot not applied: {e:#}"));
                        return false;
                    }
                }
            }
        };
        let changed = self.replace_edit_core(
            recipe,
            Some(Step::new(format!("Snapshot: {}", snapshot.name), "")),
        );
        if changed {
            self.sync_undo_core();
            self.schedule_headless(true);
        }
        changed
    }

    /// Renames snapshot `id` in the open catalog.
    pub fn rename_snapshot_headless(&mut self, id: i64, name: &str) -> bool {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return false;
        }
        let (Some(library), Some(photo)) = (&mut self.library, self.document.catalog_photo) else {
            return false;
        };
        match library.session.rename_snapshot(id, trimmed) {
            Ok(()) => {
                self.document.snapshots.list = library
                    .session
                    .catalog()
                    .snapshots(photo)
                    .unwrap_or_default();
                true
            }
            Err(e) => {
                self.messages.fail(format!("Snapshot not renamed: {e:#}"));
                false
            }
        }
    }

    /// Deletes snapshot `id` from the open catalog.
    pub fn delete_snapshot_headless(&mut self, id: i64) -> bool {
        let (Some(library), Some(photo)) = (&mut self.library, self.document.catalog_photo) else {
            return false;
        };
        match library.session.delete_snapshot(id) {
            Ok(()) => {
                self.document.snapshots.list = library
                    .session
                    .catalog()
                    .snapshots(photo)
                    .unwrap_or_default();
                true
            }
            Err(e) => {
                self.messages.fail(format!("Snapshot not deleted: {e:#}"));
                false
            }
        }
    }

    /// Jumps Develop's History to `mark` headlessly and schedules a re-render.
    pub fn jump_history_headless(&mut self, mark: Mark) -> bool {
        if self.jump_history_core(mark) {
            self.sync_undo_core();
            self.schedule_headless(false);
            true
        } else {
            false
        }
    }

    /// Toggles film negative conversion on/off headlessly.
    pub fn set_negative_enabled_headless(&mut self, enabled: bool, film: FilmType) -> bool {
        let (changed, _) = self.change_edit_core(
            Some(Step::new("Negative", if enabled { "On" } else { "Off" })),
            |r| {
                if enabled {
                    let conv = r.negative.get_or_insert(NegativeConversion {
                        film,
                        base: crate::model::negative::UNPICKED_BASE,
                        dmin: [0.; 3],
                        dmax: [1.5; 3],
                    });
                    conv.film = film;
                } else {
                    r.negative = None;
                }
            },
        );
        if changed {
            self.sync_undo_core();
            self.schedule_headless(true);
        }
        changed
    }
}
