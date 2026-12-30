//! Preferences > Raw Defaults (see `crate::raw_defaults`): choosing them, and keeping
//! the open photo and the Library's previews in step when they change.
use crate::app::Editor;
use crate::app::develop::state::EditOrigin;
use crate::app::preferences::{gap, group, hint};
use crate::app::task::Task;
use crate::app::ui::design::{Tone, radius, size, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{self, DROPDOWN_HEIGHT, dropdown_row, dropdown_text_edit, form_row};
use crate::app::worker::Event;
use crate::camera_data::{Metadata, Source};
use crate::camera_profiles::{CameraProfile, ProfileLibrary};
use crate::photo::LensProfiles;
use crate::raw_defaults::{
    DefaultChoice, DevelopDefaults, RawDefaults, Resolved, camera_name, same_camera, same_name,
};
use crate::xmp::Preset;
use eframe::egui;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Shown inline when no online RAW file can be inspected for the selected camera.
const NO_ONLINE_RAW_HINT: &str =
    "Open or connect a RAW photo from this camera to choose one of its profiles.";

pub(crate) use super::raw_defaults_data::ListedCameraProfiles;
pub(in crate::app) use super::raw_defaults_data::{CameraProfiles, ProfileSlotKind};

#[derive(Clone, Default)]
enum ProfileState {
    #[default]
    Idle,
    Loading,
    Ready(Option<CameraProfiles>),
}

/// Async profile listing state for one camera selector in Raw Defaults.
#[derive(Default)]
struct ProfileSlot {
    task: Task,
    camera: String,
    fingerprint: String,
    open_path: Option<PathBuf>,
    state: ProfileState,
}

impl ProfileSlot {
    fn cancel(&mut self) {
        self.task.invalidate();
        if matches!(
            self.state,
            ProfileState::Loading | ProfileState::Ready(None)
        ) {
            self.state = ProfileState::Idle;
        }
    }

    /// Clears a cached "no online RAW" outcome so reopening Preferences re-checks
    /// after the user connects a drive or imports RAWs; keeps `Ready(Some(_))`.
    fn reset_missing(&mut self) {
        if matches!(self.state, ProfileState::Ready(None)) {
            self.state = ProfileState::Idle;
        }
    }

    fn loaded_for(&self, camera: &str) -> Option<&CameraProfiles> {
        if !same_name(&self.camera, camera) {
            return None;
        }
        match &self.state {
            ProfileState::Ready(Some(profiles)) => Some(profiles),
            _ => None,
        }
    }
}

/// The camera and picture-style rows of the Raw Defaults block, as chosen and not yet created.
#[derive(Default)]
pub(in crate::app) struct Form {
    /// Cameras to choose from: the catalog's, the open photo's, and saved rules'.
    cameras: Vec<String>,
    camera: String,
    choice: DefaultChoice,
    style_camera: String,
    style: String,
    style_choice: DefaultChoice,
    camera_profiles: ProfileSlot,
    style_profiles: ProfileSlot,
}

impl Form {
    /// Cancels any in-flight camera profile listings when Preferences closes.
    pub(in crate::app) fn cancel_profile_loads(&mut self) {
        self.camera_profiles.cancel();
        self.style_profiles.cancel();
    }

    fn slot(&self, kind: ProfileSlotKind) -> &ProfileSlot {
        match kind {
            ProfileSlotKind::CameraOverride => &self.camera_profiles,
            ProfileSlotKind::PictureStyle => &self.style_profiles,
        }
    }

    fn slot_mut(&mut self, kind: ProfileSlotKind) -> &mut ProfileSlot {
        match kind {
            ProfileSlotKind::CameraOverride => &mut self.camera_profiles,
            ProfileSlotKind::PictureStyle => &mut self.style_profiles,
        }
    }

    /// Loaded camera profiles matching `camera` from either slot, when already ready.
    fn loaded_profiles_for(&self, camera: &str) -> Option<&CameraProfiles> {
        self.camera_profiles
            .loaded_for(camera)
            .or_else(|| self.style_profiles.loaded_for(camera))
    }
}

impl Editor {
    /// The open photo's raw defaults: as last resolved, else resolved now.
    pub(in crate::app) fn photo_defaults(&self) -> Option<Resolved> {
        if let Some(defaults) = &self.core.document.defaults {
            return Some(defaults.clone());
        }
        self.resolve_photo_defaults()
    }
    fn resolve_photo_defaults(&self) -> Option<Resolved> {
        let m = self.core.document.metadata.as_ref()?;
        let mut resolved = self
            .core
            .raw_defaults()
            .resolve(m, &self.core.document.profiles);
        crate::edits::orient(
            &mut resolved.recipe,
            m,
            self.core.document.lightroom_orientation,
        );
        Some(resolved)
    }
    /// Resolves the open photo's raw defaults again (its profiles arrived, or
    /// the defaults changed). A photo without an edit follows them; an edit,
    /// saved, converted from Lightroom or begun since it opened, is kept.
    pub(in crate::app) fn refresh_photo_defaults(&mut self) {
        let Some(resolved) = self.resolve_photo_defaults() else {
            self.core.document.defaults = None;
            return;
        };
        let before_changed =
            self.core.document.defaults.as_ref().map(|d| &d.recipe) != Some(&resolved.recipe);
        let mut changed = before_changed && self.view.compare.shows_before();
        if self.follows_defaults() {
            if let Some(note) = &resolved.note {
                self.core.messages.note(note.clone());
            }
            if *self.core.document.edit.recipe() != resolved.recipe {
                // The photo's starting point moved: no change of the user's.
                self.core
                    .document
                    .edit
                    .settle_start(resolved.recipe.clone());
                changed = true;
            }
        }
        // Stored first, so Before renders the new defaults.
        self.core.document.defaults = Some(resolved);
        if changed {
            self.schedule();
        }
    }
    /// Whether the open photo has no edit, so it shows the raw defaults: none
    /// when it opened, none begun since, and none saved (export options alone
    /// make a saved edit too).
    fn follows_defaults(&self) -> bool {
        let saved = match (&self.core.library, self.core.document.catalog_photo) {
            (Some(l), Some(id)) => l
                .session
                .catalog()
                .edit_record(id)
                .map_or(true, |record| record.recipe.is_some()),
            _ => false,
        };
        self.core.document.origin == EditOrigin::Defaults
            && self.core.document.edit.history().steps().0.is_empty()
            && !self.core.document.edit.save_state().needs_save()
            && !self.core.document.edit.save_state().is_protected()
            && !saved
    }
    /// Why the open photo shows Adobe Default instead of the raw default chosen
    /// for it, while it has no edit.
    pub(in crate::app) fn defaults_note(&self) -> Option<String> {
        let note = self.core.document.defaults.as_ref()?.note.clone()?;
        self.follows_defaults().then_some(note)
    }
    /// Makes `settings` the raw defaults, saved with the session, and shows
    /// photos without an edit with them. They apply even when the session
    /// cannot be saved, which is returned.
    pub(in crate::app) fn set_raw_defaults(&mut self, settings: RawDefaults) -> anyhow::Result<()> {
        let defaults =
            DevelopDefaults::load(settings).with_lensfun(self.core.libraries.lensfun.clone());
        if defaults == **self.core.raw_defaults() {
            return Ok(());
        }
        self.core.set_raw_defaults(Arc::new(defaults));
        let saved = self.save_session();
        self.refresh_library_defaults();
        self.refresh_photo_defaults();
        saved
    }
    /// What the Library previews photos without an edit with: the raw defaults,
    /// and the profile library as last read.
    pub(in crate::app) fn preview_defaults(&self) -> crate::app::library::PreviewDefaults {
        crate::app::library::PreviewDefaults {
            develop: self.core.raw_defaults().clone(),
            profiles: self.core.profile_library().into(),
            sdr_rendition: self.core.session.sdr_rendition,
        }
    }
    /// Renders the Library's previews of photos without an edit again, e.g. as
    /// imported camera profiles change what the defaults resolve to.
    pub(in crate::app) fn refresh_library_defaults(&mut self) {
        self.refresh_library_defaults_preserving(None);
    }

    pub(in crate::app) fn refresh_library_defaults_preserving(
        &mut self,
        current: Option<crate::catalog::PhotoId>,
    ) {
        let defaults = self.preview_defaults();
        if let Some(library) = &mut self.core.library {
            library.set_defaults_preserving(defaults, current);
        }
        // An unedited reference photo follows them too, profiles imported included.
        self.reload_reference();
    }
    /// The open photo whose Library thumbnail an import of profiles leaves
    /// valid: its Develop recipe is still `before`, so no render replaces the
    /// thumbnail, and it is still the catalog's photo at the open path.
    pub(in crate::app) fn unchanged_current_photo(
        &self,
        before: &crate::model::recipe::Recipe,
    ) -> Option<crate::catalog::PhotoId> {
        if self.core.document.metadata.is_none() || self.core.document.edit.recipe() != before {
            return None;
        }
        self.core.document.catalog_photo.filter(|id| {
            self.core.library.as_ref().is_some_and(|library| {
                library
                    .photo(*id)
                    .is_some_and(|photo| Some(&photo.path) == self.core.document.path.as_ref())
            })
        })
    }
    /// Accepts a worker result from [`Self::ensure_camera_profiles`], dropping
    /// stale generations or results for a superseded camera or library state.
    pub(in crate::app) fn raw_default_profiles_ready(&mut self, listed: ListedCameraProfiles) {
        let slot = self.preferences.raw_defaults.slot_mut(listed.slot);
        if !slot.task.is_running()
            || slot.task.id() != listed.generation
            || !same_name(&slot.camera, &listed.camera)
            || slot.fingerprint != listed.fingerprint
        {
            return;
        }
        slot.task.finish(listed.generation);
        slot.state = ProfileState::Ready(listed.result);
    }
    /// Starts an off-UI-thread camera profile listing for `kind` when the
    /// selected camera, open RAW photo or profile library fingerprint has changed.
    fn ensure_camera_profiles(&mut self, kind: ProfileSlotKind, _ctx: &egui::Context) {
        let camera = match kind {
            ProfileSlotKind::CameraOverride => self.preferences.raw_defaults.camera.clone(),
            ProfileSlotKind::PictureStyle => self.preferences.raw_defaults.style_camera.clone(),
        };
        if camera.is_empty() {
            let slot = self.preferences.raw_defaults.slot_mut(kind);
            slot.task.invalidate();
            slot.camera.clear();
            slot.open_path = None;
            slot.state = ProfileState::Idle;
            return;
        }
        let fingerprint = self.core.profile_library().to_owned();
        // Open-photo shortcut: only when the open photo is a real, non-rendered
        // RAW matching this camera; keep embedded_dcp intact so converted DNGs
        // list their embedded profiles and Adobe looks accurately.
        let open_raw: Option<(PathBuf, Metadata)> = self
            .core
            .document
            .metadata
            .as_ref()
            .filter(|m| !m.is_rendered() && same_camera(&camera, m))
            .map(|m| {
                (
                    self.core.document.path.clone().unwrap_or_default(),
                    m.clone(),
                )
            });
        let open_path = open_raw.as_ref().map(|(p, _)| p.clone());

        {
            let slot = self.preferences.raw_defaults.slot(kind);
            if same_name(&slot.camera, &camera)
                && slot.fingerprint == fingerprint
                && slot.open_path == open_path
                && !matches!(slot.state, ProfileState::Idle)
            {
                return;
            }
        }
        // Reuse the other slot's finished result when both pickers target the same camera.
        let other_kind = match kind {
            ProfileSlotKind::CameraOverride => ProfileSlotKind::PictureStyle,
            ProfileSlotKind::PictureStyle => ProfileSlotKind::CameraOverride,
        };
        let reused = {
            let other = self.preferences.raw_defaults.slot(other_kind);
            if same_name(&other.camera, &camera)
                && other.fingerprint == fingerprint
                && other.open_path == open_path
                && let ProfileState::Ready(result) = &other.state
            {
                Some(result.clone())
            } else {
                None
            }
        };
        if let Some(result) = reused {
            let slot = self.preferences.raw_defaults.slot_mut(kind);
            slot.task.invalidate();
            slot.camera = camera;
            slot.fingerprint = fingerprint;
            slot.open_path = open_path;
            slot.state = ProfileState::Ready(result);
            return;
        }

        let catalog_info = if open_raw.is_none() {
            self.core.library.as_ref().map(|l| {
                let catalog = l.session.catalog();
                (catalog.location().clone(), catalog.opener().clone())
            })
        } else {
            None
        };
        let (generation, cancel) = {
            let slot = self.preferences.raw_defaults.slot_mut(kind);
            slot.camera = camera.clone();
            slot.fingerprint = fingerprint.clone();
            slot.open_path = open_path;
            slot.state = ProfileState::Loading;
            slot.task.start()
        };
        let profiles_lib = self.core.libraries.profiles.clone();
        let lenses = self.core.libraries.lenses.clone();
        let open_meta = open_raw.map(|(_, m)| m);
        let cam_fail = camera.clone();
        let fp_fail = fingerprint.clone();
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |events| {
                let candidates = if open_meta.is_none() && !cancel.load(Ordering::Relaxed) {
                    catalog_info
                        .and_then(|(location, opener)| {
                            opener
                                .open(location)
                                .and_then(|catalog| catalog.raw_paths_for_camera(&camera))
                                .ok()
                        })
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let result = load_camera_profiles(
                    &camera,
                    open_meta,
                    &candidates,
                    &profiles_lib,
                    &lenses,
                    &cancel,
                );
                if !cancel.load(Ordering::Relaxed) {
                    let _ =
                        events.send(Event::RawDefaultProfiles(Box::new(ListedCameraProfiles {
                            slot: kind,
                            generation,
                            camera,
                            fingerprint,
                            result,
                        })));
                }
            },
            move |events, _| {
                let _ = events.send(Event::RawDefaultProfiles(Box::new(ListedCameraProfiles {
                    slot: kind,
                    generation,
                    camera: cam_fail,
                    fingerprint: fp_fail,
                    result: None,
                })));
            },
        );
    }
    /// Lists the cameras to choose from, when Preferences opens.
    pub(in crate::app) fn measure_raw_defaults(&mut self) {
        let mut cameras = self
            .core
            .library
            .as_ref()
            .and_then(|l| l.session.catalog().cameras().ok())
            .unwrap_or_default();
        if let Some(m) = &self.core.document.metadata
            && !m.model.trim().is_empty()
            && !cameras.iter().any(|c| same_camera(c, m))
        {
            cameras.push(camera_name(m));
        }
        let settings = self.core.raw_defaults().settings();
        for c in &settings.cameras {
            if !cameras.iter().any(|n| same_name(n, &c.camera)) {
                cameras.push(c.camera.clone());
            }
        }
        for s in &settings.styles {
            if !cameras.iter().any(|n| same_name(n, &s.camera)) {
                cameras.push(s.camera.clone());
            }
        }
        cameras.sort_by_key(|c| c.to_lowercase());
        let form = &mut self.preferences.raw_defaults;
        // Re-check any previously offline/missing camera on each Preferences open.
        form.camera_profiles.reset_missing();
        form.style_profiles.reset_missing();
        let before_camera = form.camera.clone();
        let before_style_camera = form.style_camera.clone();
        // The open photo's camera first, as Lightroom does.
        let open = self
            .core
            .document
            .metadata
            .as_ref()
            .and_then(|m| cameras.iter().find(|c| same_camera(c, m)));
        if !cameras.contains(&form.camera) {
            form.camera = open.or(cameras.first()).cloned().unwrap_or_default();
        }
        // Shows the camera's own choice, ready to update; clears a previous
        // camera's profile choice when switching to another camera.
        if form.camera != before_camera {
            choice_for_camera(&mut form.choice, settings.camera_choice(&form.camera));
        } else if let Some(own) = settings.camera_choice(&form.camera) {
            form.choice = own.clone();
        }
        // Pre-select the open photo's camera and detected picture style when available.
        if let Some(cam) = open {
            form.style_camera = cam.clone();
            if let Some(look) = self
                .core
                .document
                .metadata
                .as_ref()
                .and_then(|m| m.camera_look.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                form.style = look.to_string();
            }
        } else if !cameras.contains(&form.style_camera) {
            form.style_camera = cameras.first().cloned().unwrap_or_default();
        }
        if form.style_camera != before_style_camera {
            choice_for_camera(
                &mut form.style_choice,
                settings.style_choice(&form.style_camera, &form.style),
            );
        } else if let Some(own) = settings.style_choice(&form.style_camera, &form.style) {
            form.style_choice = own.clone();
        }
        form.cameras = cameras;
    }
    /// The Raw Defaults and Picture Style blocks of Preferences' Profiles & Presets page.
    pub(in crate::app) fn raw_defaults_block(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut settings = self.core.raw_defaults().settings().clone();
        let presets = self.core.presets.library.clone();
        let presets = &presets.presets;

        if settings.camera_overrides {
            self.ensure_camera_profiles(ProfileSlotKind::CameraOverride, &ctx);
        }
        self.ensure_camera_profiles(ProfileSlotKind::PictureStyle, &ctx);

        let open_meta = self.core.document.metadata.clone();
        let form = &mut self.preferences.raw_defaults;
        let palette = theme::palette(ui.ctx());
        let field_w = (ui.available_width() - LABEL_COL_W - space::M).max(120.);
        let primary_w = (field_w - ACTION_BTN_W - space::M).max(120.);

        group(ui, "Raw Defaults");
        form_row(ui, "Master", |ui| {
            dropdown_row(ui, |ui| {
                choice_combo(
                    ui,
                    "raw-default-master",
                    "Master",
                    primary_w,
                    &mut settings.master,
                    presets,
                    None,
                );
            });
        });
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = space::XS;
            form_row(ui, "Lens corrections", |ui| {
                ui.checkbox(
                    &mut settings.lens_profile_corrections,
                    "Enable Profile Corrections",
                )
                .on_hover_text(
                    "Enable profile distortion and vignetting corrections by default, using an imported Adobe lens profile or the camera’s optional stored lens data.",
                );
            });
            form_row(ui, "", |ui| {
                ui.checkbox(
                    &mut settings.remove_chromatic_aberration,
                    "Remove Chromatic Aberration",
                )
                .on_hover_text(
                    "Measure and remove lateral chromatic aberration automatically from each RAW photo by default.",
                );
            });
        });
        form_row(ui, "Aspect marker", |ui| {
            ui.checkbox(
                &mut settings.apply_aspect_marker,
                "Apply camera aspect marker crop",
            )
            .on_hover_text(
                "Apply the camera’s recorded viewfinder Aspect Marker (for example Sony’s 2.35:1 framing guide) as the starting crop on unedited RAW photos that have no in-camera aspect-ratio crop.",
            );
        });
        let (sep_rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), space::XS),
            egui::Sense::hover(),
        );
        ui.painter().hline(
            sep_rect.x_range(),
            sep_rect.center().y,
            egui::Stroke::new(1., palette.tone(Tone::RAISED)),
        );
        form_row(ui, "", |ui| {
            ui.checkbox(
                &mut settings.camera_overrides,
                "Override global setting for specific camera",
            );
        });
        let on = settings.camera_overrides;
        let existing = settings.camera_choice(&form.camera).cloned();
        form_row(ui, "Camera", |ui| {
            ui.add_enabled_ui(on && !form.cameras.is_empty(), |ui| {
                let shown = if form.camera.is_empty() {
                    "No cameras in this catalog".to_string()
                } else {
                    form.camera.clone()
                };
                let before = form.camera.clone();
                dropdown_row(ui, |ui| {
                    fixed_width_slot(ui, primary_w, |ui| {
                        widgets::keep_style(ui, |ui| {
                            widgets::named_menu(
                                widgets::dropdown(ui, "raw-default-camera")
                                    .width(primary_w)
                                    .truncate()
                                    .selected_text(shown)
                                    .show_ui(ui, |ui| {
                                        for c in &form.cameras {
                                            ui.selectable_value(&mut form.camera, c.clone(), c);
                                        }
                                    }),
                                "Camera",
                            );
                        });
                    });
                });
                if form.camera != before {
                    choice_for_camera(&mut form.choice, settings.camera_choice(&form.camera));
                }
            });
        });
        let camera_profiles = form.camera_profiles.loaded_for(&form.camera).cloned();
        let mut create = false;
        let show_camera_status = on
            && !form.camera.is_empty()
            && matches!(
                form.camera_profiles.state,
                ProfileState::Loading | ProfileState::Ready(None)
            );
        ui.scope(|ui| {
            if show_camera_status {
                ui.spacing_mut().item_spacing.y = space::XS;
            }
            form_row(ui, "Default", |ui| {
                ui.add_enabled_ui(on && !form.camera.is_empty(), |ui| {
                    dropdown_row(ui, |ui| {
                        choice_combo(
                            ui,
                            "raw-default-camera-choice",
                            "Default",
                            primary_w,
                            &mut form.choice,
                            presets,
                            camera_profiles.as_ref(),
                        );
                        let label = if existing.is_some() {
                            "Update Override"
                        } else {
                            "Add Override"
                        };
                        let ready = choice_ready(&form.choice, camera_profiles.as_ref());
                        let enabled = ready
                            && existing
                                .as_ref()
                                .is_none_or(|e| !same_choice(e, &form.choice));
                        let btn = ui.add_enabled(
                            enabled,
                            egui::Button::new(label)
                                .min_size(egui::vec2(ACTION_BTN_W, DROPDOWN_HEIGHT)),
                        );
                        create = btn.clicked();
                        if on && !form.camera.is_empty() && !enabled && ready && existing.is_some()
                        {
                            btn.on_disabled_hover_text(
                                "Choose a different default to update this camera’s override.",
                            );
                        }
                    });
                });
            });
            if show_camera_status {
                match &form.camera_profiles.state {
                    ProfileState::Loading => {
                        loading_caption_row(ui, field_w, "Loading camera profiles…");
                    }
                    ProfileState::Ready(None) => {
                        caption_row(ui, field_w, NO_ONLINE_RAW_HINT);
                    }
                    _ => {}
                }
            }
        });
        if create {
            settings.set_camera(&form.camera, form.choice.clone());
        }
        if !settings.cameras.is_empty() {
            let entries: Vec<RuleEntry> = settings
                .cameras
                .iter()
                .map(|c| {
                    let loaded = form.loaded_profiles_for(&c.camera);
                    let (target, missing) = choice_display(&c.choice, presets, loaded);
                    RuleEntry {
                        primary: c.camera.clone(),
                        secondary: None,
                        target,
                        missing,
                    }
                })
                .collect();
            if let Some(idx) = saved_rule_list(
                ui,
                "Overrides",
                "camera-override",
                field_w,
                &entries,
                on,
                "Remove this camera override",
            ) {
                settings.cameras.remove(idx);
            }
        }
        caption_row(
            ui,
            field_w,
            "Photos without an edit start from these, and Reset returns to them; saved edits and Lightroom edits are kept. Lens corrections apply after camera and Picture Style rules without changing the color profile, using an imported lens profile or optional camera-stored data.",
        );

        gap(ui);
        group(ui, "Picture Style");
        let style_existing = settings
            .style_choice(&form.style_camera, &form.style)
            .cloned();
        form_row(ui, "Camera", |ui| {
            ui.add_enabled_ui(!form.cameras.is_empty(), |ui| {
                let shown = if form.style_camera.is_empty() {
                    "No cameras in this catalog".to_string()
                } else {
                    form.style_camera.clone()
                };
                let before = form.style_camera.clone();
                dropdown_row(ui, |ui| {
                    fixed_width_slot(ui, primary_w, |ui| {
                        widgets::keep_style(ui, |ui| {
                            widgets::named_menu(
                                widgets::dropdown(ui, "raw-default-style-camera")
                                    .width(primary_w)
                                    .truncate()
                                    .selected_text(shown)
                                    .show_ui(ui, |ui| {
                                        for c in &form.cameras {
                                            ui.selectable_value(
                                                &mut form.style_camera,
                                                c.clone(),
                                                c,
                                            );
                                        }
                                    }),
                                "Picture Style Camera",
                            );
                        });
                    });
                });
                if form.style_camera != before {
                    choice_for_camera(
                        &mut form.style_choice,
                        settings.style_choice(&form.style_camera, &form.style),
                    );
                }
            });
        });

        let style_profiles = form.style_profiles.loaded_for(&form.style_camera).cloned();
        let suggestions = style_suggestions(
            &form.style_camera,
            style_profiles.as_ref(),
            open_meta.as_ref(),
        );
        let open_look_hint = open_meta.as_ref().and_then(|m| {
            m.camera_look
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|look| format!("Open photo: {} · {look}", camera_name(m)))
        });
        ui.scope(|ui| {
            if open_look_hint.is_some() {
                ui.spacing_mut().item_spacing.y = space::XS;
            }
            form_row(ui, "Picture Style", |ui| {
                ui.add_enabled_ui(!form.style_camera.is_empty(), |ui| {
                    let before = form.style.clone();
                    dropdown_row(ui, |ui| {
                        widgets::named(
                            ui.add(
                                dropdown_text_edit(&mut form.style)
                                    .desired_width(primary_w)
                                    .hint_text("e.g. Monochrome"),
                            ),
                            "Picture Style",
                        );
                        ui.add_enabled_ui(!suggestions.is_empty(), |ui| {
                            widgets::keep_style(ui, |ui| {
                                let response = widgets::named_menu(
                                    widgets::dropdown(ui, "raw-default-style-suggestions")
                                        .width(ACTION_BTN_W)
                                        .height(320.)
                                        .selected_text("Styles")
                                        .show_ui(ui, |ui| {
                                            for (value, label) in &suggestions {
                                                let selected =
                                                    form.style.trim().eq_ignore_ascii_case(value);
                                                if ui.selectable_label(selected, label).clicked() {
                                                    form.style = value.clone();
                                                }
                                            }
                                        }),
                                    "Known Picture Styles",
                                );
                                if !form.style_camera.is_empty() && suggestions.is_empty() {
                                    response.response.on_disabled_hover_text(
                                        "No known picture styles for this camera; type the style name as your camera reports it.",
                                    );
                                }
                            });
                        });
                    });
                    if form.style != before
                        && let Some(own) = settings.style_choice(&form.style_camera, &form.style)
                    {
                        form.style_choice = own.clone();
                    }
                });
            });
            if let Some(ref line) = open_look_hint {
                caption_row(ui, field_w, line);
            }
        });
        let mut create_style = false;
        let can_create_style = !form.style_camera.is_empty() && !form.style.trim().is_empty();
        let show_style_status = !form.style_camera.is_empty()
            && matches!(
                form.style_profiles.state,
                ProfileState::Loading | ProfileState::Ready(None)
            );
        ui.scope(|ui| {
            if show_style_status {
                ui.spacing_mut().item_spacing.y = space::XS;
            }
            form_row(ui, "Default", |ui| {
                ui.add_enabled_ui(!form.style_camera.is_empty(), |ui| {
                    dropdown_row(ui, |ui| {
                        choice_combo(
                            ui,
                            "raw-default-style-choice",
                            "Picture Style Default",
                            primary_w,
                            &mut form.style_choice,
                            presets,
                            style_profiles.as_ref(),
                        );
                        let label = if style_existing.is_some() {
                            "Update Rule"
                        } else {
                            "Add Rule"
                        };
                        let ready = choice_ready(&form.style_choice, style_profiles.as_ref());
                        let enabled = can_create_style
                            && ready
                            && style_existing
                                .as_ref()
                                .is_none_or(|e| !same_choice(e, &form.style_choice));
                        let btn = ui.add_enabled(
                            enabled,
                            egui::Button::new(label)
                                .min_size(egui::vec2(ACTION_BTN_W, DROPDOWN_HEIGHT)),
                        );
                        create_style = btn.clicked();
                        if !form.style_camera.is_empty() && !enabled {
                            if form.style.trim().is_empty() {
                                btn.on_disabled_hover_text(
                                    "Enter or pick a picture style name to add a rule.",
                                );
                            } else if ready && style_existing.is_some() {
                                btn.on_disabled_hover_text(
                                    "Choose a different default to update this rule.",
                                );
                            }
                        }
                    });
                });
            });
            if show_style_status {
                match &form.style_profiles.state {
                    ProfileState::Loading => {
                        loading_caption_row(ui, field_w, "Loading camera profiles…");
                    }
                    ProfileState::Ready(None) => {
                        caption_row(ui, field_w, NO_ONLINE_RAW_HINT);
                    }
                    _ => {}
                }
            }
        });
        if create_style {
            settings.set_style(&form.style_camera, &form.style, form.style_choice.clone());
        }
        if !settings.styles.is_empty() {
            let entries: Vec<RuleEntry> = settings
                .styles
                .iter()
                .map(|s| {
                    let loaded = form.loaded_profiles_for(&s.camera);
                    let (target, missing) = choice_display(&s.choice, presets, loaded);
                    RuleEntry {
                        primary: s.camera.clone(),
                        secondary: Some(s.style.clone()),
                        target,
                        missing,
                    }
                })
                .collect();
            if let Some(idx) = saved_rule_list(
                ui,
                "Rules",
                "style-rule",
                field_w,
                &entries,
                true,
                "Remove this picture style rule",
            ) {
                settings.styles.remove(idx);
            }
        }
        caption_row(
            ui,
            field_w,
            "Applied before camera and master defaults when a RAW photo’s in-camera picture style matches.",
        );

        if settings != *self.core.raw_defaults().settings() {
            // Replaces any earlier choice's note.
            match self.set_raw_defaults(settings) {
                Err(e) => self
                    .core
                    .messages
                    .fail(format!("Raw defaults not saved: {e:#}")),
                Ok(()) => match self.photo_defaults().and_then(|d| d.note) {
                    Some(note) => self.core.messages.warn(note),
                    None => self.core.messages.done("Raw defaults saved"),
                },
            }
        }
    }
}

/// Lists compatible camera profiles for `camera` off the UI thread using a real,
/// non-rendered RAW `Metadata`: either the open photo's metadata (`open_meta`,
/// keeping its `embedded_dcp`) or the first online matching RAW in `candidates`.
fn load_camera_profiles(
    camera: &str,
    open_meta: Option<Metadata>,
    candidates: &[PathBuf],
    profiles_lib: &ProfileLibrary,
    lenses: &LensProfiles,
    cancel: &AtomicBool,
) -> Option<CameraProfiles> {
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let metadata = match open_meta.filter(|m| !m.is_rendered() && same_camera(camera, m)) {
        Some(m) => m,
        None => {
            let mut found = None;
            for path in candidates {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                if !path.is_file() || crate::photo::source(path) != Source::Raw {
                    continue;
                }
                let meta = crate::photo::header_metadata(path, lenses)
                    .or_else(|_| crate::photo::open(path, lenses).map(|raw| raw.metadata));
                if let Ok(m) = meta
                    && !m.is_rendered()
                    && same_camera(camera, &m)
                {
                    found = Some(m);
                    break;
                }
            }
            found?
        }
    };
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    let listed = profiles_lib.listed(&metadata);
    let profiles = dedup_default_profiles(listed.profiles);
    Some(CameraProfiles {
        make: metadata.make,
        profiles,
        groups: listed.groups,
    })
}

/// Drops `Camera Look (fitted)` and deduplicates profiles that would resolve to
/// the same [`DefaultChoice::Profile`] (first wins, matching runtime resolution).
fn dedup_default_profiles(profiles: Vec<Arc<CameraProfile>>) -> Vec<Arc<CameraProfile>> {
    let mut seen_uuids: HashSet<String> = HashSet::new();
    let mut seen_dcps: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(profiles.len());
    for p in profiles {
        let Some(DefaultChoice::Profile { name, uuid }) = DefaultChoice::profile(&p) else {
            continue;
        };
        let keep = match uuid.filter(|u| !u.is_empty()) {
            Some(u) => seen_uuids.insert(u.to_ascii_lowercase()),
            None => seen_dcps.insert(name.to_ascii_lowercase()),
        };
        if keep {
            out.push(p);
        }
    }
    out
}

/// Curated picture style suggestions `(value, label)` for `camera`: the open
/// photo's detected `camera_look` first (when matching), then the vendor table
/// from [`crate::raw::known_camera_looks`].
fn style_suggestions(
    camera: &str,
    loaded: Option<&CameraProfiles>,
    open_meta: Option<&Metadata>,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(m) = open_meta
        && same_camera(camera, m)
        && let Some(look) = m
            .camera_look
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        && seen.insert(look.to_ascii_lowercase())
    {
        out.push((look.to_string(), format!("{look} (current photo)")));
    }
    let make = loaded
        .map(|cp| cp.make.as_str())
        .filter(|m| !m.is_empty())
        .or_else(|| {
            open_meta
                .filter(|m| same_camera(camera, m))
                .map(|m| m.make.as_str())
                .filter(|m| !m.is_empty())
        })
        .or_else(|| camera.split_whitespace().next())
        .unwrap_or("");
    for &known in crate::raw::known_camera_looks(make) {
        if seen.insert(known.to_ascii_lowercase()) {
            out.push((known.to_string(), known.to_string()));
        }
    }
    out
}

/// Updates a form's choice after switching cameras: loads the new camera's
/// existing choice if any, otherwise resets any camera-specific `Profile`
/// choice back to Adobe Default so another body's profile can never be saved.
fn choice_for_camera(current: &mut DefaultChoice, existing: Option<&DefaultChoice>) {
    match existing {
        Some(own) => *current = own.clone(),
        None if matches!(current, DefaultChoice::Profile { .. }) => {
            *current = DefaultChoice::Adobe;
        }
        None => {}
    }
}

/// Whether `choice` can currently be saved for the selected camera: fixed
/// choices and presets always can, whereas a camera-specific `Profile` must be
/// confirmed in the camera's loaded profile list.
fn choice_ready(choice: &DefaultChoice, loaded: Option<&CameraProfiles>) -> bool {
    match choice {
        DefaultChoice::Profile { name, uuid } => {
            loaded.is_some_and(|cp| find_loaded_profile(name, uuid.as_deref(), cp).is_some())
        }
        _ => true,
    }
}

/// Whether two [`DefaultChoice`] values pick the same target, matching enhanced
/// looks by UUID even if renamed since the rule was saved.
fn same_choice(a: &DefaultChoice, b: &DefaultChoice) -> bool {
    match (a, b) {
        (
            DefaultChoice::Profile { uuid: Some(ua), .. },
            DefaultChoice::Profile { uuid: Some(ub), .. },
        ) if !ua.is_empty() && !ub.is_empty() => ua.eq_ignore_ascii_case(ub),
        (
            DefaultChoice::Profile {
                name: na,
                uuid: None,
            },
            DefaultChoice::Profile {
                name: nb,
                uuid: None,
            },
        ) => na.eq_ignore_ascii_case(nb),
        _ => a == b,
    }
}

/// Resolves a stored [`DefaultChoice::Profile`] against `loaded` (matching
/// enhanced looks by UUID so renamed looks show their live name).
fn find_loaded_profile<'a>(
    name: &str,
    uuid: Option<&str>,
    loaded: &'a CameraProfiles,
) -> Option<&'a Arc<CameraProfile>> {
    match uuid.filter(|u| !u.is_empty()) {
        Some(u) => loaded.profiles.iter().find(|p| {
            p.enhanced
                .as_ref()
                .is_some_and(|e| e.uuid.eq_ignore_ascii_case(u))
        }),
        None => loaded
            .profiles
            .iter()
            .find(|p| p.enhanced.is_none() && p.name.eq_ignore_ascii_case(name)),
    }
}

/// A choice's display name and whether it is confirmed missing, resolving
/// renamed looks against `loaded` while keeping unresolved offline profiles
/// distinct from missing ones.
fn choice_display(
    choice: &DefaultChoice,
    presets: &[Preset],
    loaded: Option<&CameraProfiles>,
) -> (String, bool) {
    match choice {
        DefaultChoice::Preset { id, .. } => {
            // Until the preset library has loaded, nothing is known to be missing.
            let missing = !presets.is_empty() && !presets.iter().any(|p| p.id == *id);
            if missing {
                (format!("{} (missing)", choice.label()), true)
            } else {
                (choice.label(), false)
            }
        }
        DefaultChoice::Profile { name, uuid } => match loaded {
            Some(cp) => match find_loaded_profile(name, uuid.as_deref(), cp) {
                Some(p) => (cp.groups.entry(p).title, false),
                None => (format!("{name} (missing)"), true),
            },
            None => (name.clone(), false),
        },
        _ => (choice.label(), false),
    }
}

/// A choice's display name, resolving renamed looks against `loaded` and
/// marking profiles or presets known to be missing.
fn choice_text(
    choice: &DefaultChoice,
    presets: &[Preset],
    loaded: Option<&CameraProfiles>,
) -> String {
    choice_display(choice, presets, loaded).0
}

/// Matches [`form_row`]'s fixed left label column.
const LABEL_COL_W: f32 = 150.;
/// Fixed width of trailing action buttons and the Styles picker so their right edges line up
/// (sized with cross-platform headroom for "Update Override").
const ACTION_BTN_W: f32 = 136.;
/// Fixed width of the `Remove` button inside saved rule rows.
const REMOVE_BTN_W: f32 = 72.;
/// Height of one two-line item inside [`saved_rule_list`].
const RULE_ROW_H: f32 = 46.;

struct RuleEntry {
    primary: String,
    secondary: Option<String>,
    target: String,
    missing: bool,
}

/// A subtle wrapped caption aligned to the controls column without `form_row`'s 28 pt vertical padding.
fn caption_row(ui: &mut egui::Ui, width: f32, line: &str) {
    ui.horizontal_top(|ui| {
        ui.allocate_exact_size(egui::vec2(LABEL_COL_W, 0.), egui::Sense::hover());
        ui.allocate_ui_with_layout(
            egui::vec2(width, 0.),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| hint(ui, line),
        );
    });
}

/// A compact inline spinner + caption aligned to the controls column.
fn loading_caption_row(ui: &mut egui::Ui, width: f32, line: &str) {
    ui.horizontal(|ui| {
        ui.allocate_exact_size(egui::vec2(LABEL_COL_W, size::ROW), egui::Sense::hover());
        ui.allocate_ui_with_layout(
            egui::vec2(width, size::ROW),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                widgets::spinner(ui, 13.);
                hint(ui, line);
            },
        );
    });
}

/// One framed, hairline-divided list of saved camera overrides or picture-style rules,
/// aligned left and right with the form controls above it. Returns the removed entry index.
fn saved_rule_list(
    ui: &mut egui::Ui,
    label: &str,
    id: &str,
    width: f32,
    entries: &[RuleEntry],
    enabled: bool,
    remove_tip: &str,
) -> Option<usize> {
    let palette = theme::palette(ui.ctx());
    let mut removed = None;
    ui.horizontal_top(|ui| {
        let (label_rect, _) =
            ui.allocate_exact_size(egui::vec2(LABEL_COL_W, RULE_ROW_H), egui::Sense::hover());
        ui.painter().text(
            label_rect.right_center() - egui::vec2(12., 0.),
            egui::Align2::RIGHT_CENTER,
            label,
            egui::FontId::proportional(text::BODY),
            palette.tone(Tone::SECONDARY),
        );
        let border = palette.tone(if enabled { Tone::OUTLINE } else { Tone::RAISED });
        let inner_w = (width - 2.).max(0.);
        egui::Frame::new()
            .fill(palette.tone(Tone::BAR))
            .stroke(egui::Stroke::new(1., border))
            .corner_radius(radius::CONTROL)
            .inner_margin(egui::Margin::ZERO)
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(inner_w);
                    ui.spacing_mut().item_spacing.y = 0.;
                    let text_w = (inner_w - space::L - space::M - REMOVE_BTN_W - space::M).max(0.);
                    for (i, entry) in entries.iter().enumerate() {
                        if i > 0 {
                            let (div_rect, _) = ui.allocate_exact_size(
                                egui::vec2(inner_w, space::HAIR),
                                egui::Sense::hover(),
                            );
                            ui.painter().hline(
                                div_rect.x_range(),
                                div_rect.center().y,
                                egui::Stroke::new(1., palette.tone(Tone::RAISED)),
                            );
                        }
                        ui.push_id((id, i), |ui| {
                            egui::Frame::new()
                                .inner_margin(egui::Margin {
                                    left: space::L as i8,
                                    right: space::M as i8,
                                    top: space::M as i8,
                                    bottom: space::M as i8,
                                })
                                .show(ui, |ui| {
                                    ui.horizontal_top(|ui| {
                                        ui.spacing_mut().item_spacing.x = space::M;
                                        let full_tip = match &entry.secondary {
                                            Some(style) => format!(
                                                "{} · {} → {}",
                                                entry.primary, style, entry.target
                                            ),
                                            None => {
                                                format!("{} → {}", entry.primary, entry.target)
                                            }
                                        };
                                        let left = ui.allocate_ui_with_layout(
                                            egui::vec2(text_w, 0.),
                                            egui::Layout::top_down(egui::Align::LEFT),
                                            |ui| {
                                                ui.set_width(text_w);
                                                ui.spacing_mut().item_spacing.y = space::XXS;
                                                let mut head = egui::text::LayoutJob::default();
                                                let head_font =
                                                    egui::FontId::proportional(text::LABEL);
                                                let head_color = palette.tone(if enabled {
                                                    Tone::TEXT
                                                } else {
                                                    Tone::MUTED
                                                });
                                                head.append(
                                                    &entry.primary,
                                                    0.,
                                                    egui::TextFormat::simple(
                                                        head_font.clone(),
                                                        head_color,
                                                    ),
                                                );
                                                if let Some(style) = &entry.secondary {
                                                    head.append(
                                                        "  ·  ",
                                                        0.,
                                                        egui::TextFormat::simple(
                                                            head_font.clone(),
                                                            palette.tone(Tone::FAINT),
                                                        ),
                                                    );
                                                    head.append(
                                                        style,
                                                        0.,
                                                        egui::TextFormat::simple(
                                                            head_font, head_color,
                                                        ),
                                                    );
                                                }
                                                ui.add(
                                                    egui::Label::new(head)
                                                        .truncate()
                                                        .show_tooltip_when_elided(false),
                                                )
                                                .on_hover_text(&full_tip);

                                                let target_color = if !enabled {
                                                    palette.tone(Tone::DISABLED)
                                                } else if entry.missing {
                                                    palette.warning()
                                                } else {
                                                    palette.tone(Tone::SECONDARY)
                                                };
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(&entry.target)
                                                            .size(text::SMALL)
                                                            .color(target_color),
                                                    )
                                                    .truncate()
                                                    .show_tooltip_when_elided(false),
                                                )
                                                .on_hover_text(&full_tip);
                                            },
                                        );
                                        let row_h = left.response.rect.height().max(size::CONTROL);
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(REMOVE_BTN_W, row_h),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.spacing_mut().button_padding =
                                                    egui::vec2(space::M, space::XXS);
                                                if ui
                                                    .add_enabled(
                                                        enabled,
                                                        egui::Button::new("Remove").min_size(
                                                            egui::vec2(REMOVE_BTN_W, size::CONTROL),
                                                        ),
                                                    )
                                                    .on_hover_text(remove_tip)
                                                    .clicked()
                                                {
                                                    removed = Some(i);
                                                }
                                            },
                                        );
                                    });
                                });
                        });
                    }
                });
            });
    });
    removed
}

/// Allocates a fixed-width slot inside a horizontal row so a truncating
/// [`widgets::dropdown`] never expands past `width` and pushes trailing buttons
/// off the card.
fn fixed_width_slot(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, DROPDOWN_HEIGHT),
        egui::Layout::left_to_right(egui::Align::Center),
        add,
    );
}

/// Adobe Default, Camera Settings, RAWmakase Default, optional compatible
/// camera profiles (never for Master), and Develop presets by group.
/// `name` names the control for screen readers.
fn choice_combo(
    ui: &mut egui::Ui,
    id: &str,
    name: &str,
    width: f32,
    choice: &mut DefaultChoice,
    presets: &[Preset],
    profiles: Option<&CameraProfiles>,
) {
    let selected_label = choice_text(choice, presets, profiles);
    fixed_width_slot(ui, width, |ui| {
        widgets::keep_style(ui, |ui| {
            widgets::named_menu(
                widgets::dropdown(ui, id)
                    .width(width)
                    .truncate()
                    .height(360.)
                    .selected_text(selected_label)
                    .show_ui(ui, |ui| {
                        ui.spacing_mut().interact_size.y = DROPDOWN_HEIGHT - space::XS;
                        for fixed in [
                            DefaultChoice::Adobe,
                            DefaultChoice::CameraSettings,
                            DefaultChoice::Rawmakase,
                        ] {
                            let label = fixed.label();
                            ui.selectable_value(choice, fixed, label);
                        }
                        let caption = theme::palette(ui.ctx()).tone(Tone::FAINT);
                        if let Some(cp) = profiles
                            && !cp.profiles.is_empty()
                        {
                            let mut top: Vec<(String, DefaultChoice)> = Vec::new();
                            let mut groups: Vec<(String, Vec<(String, DefaultChoice)>)> =
                                Vec::new();
                            let mut entries: Vec<_> = cp
                                .profiles
                                .iter()
                                .map(|p| (cp.groups.entry(p), p))
                                .collect();
                            entries.sort_by_key(|(entry, _)| entry.rank);
                            for (entry, p) in entries {
                                let Some(value) = DefaultChoice::profile(p) else {
                                    continue;
                                };
                                match entry.group {
                                    None => top.push((entry.title, value)),
                                    Some(g) => match groups.iter_mut().find(|(n, _)| *n == g) {
                                        Some((_, items)) => items.push((entry.title, value)),
                                        None => groups.push((g, vec![(entry.title, value)])),
                                    },
                                }
                            }
                            groups.sort_by_key(|(g, _)| (g.to_lowercase(), g.clone()));
                            if !top.is_empty() || !groups.is_empty() {
                                ui.separator();
                                ui.label(
                                    egui::RichText::new("Camera Profiles")
                                        .size(text::SMALL)
                                        .color(caption),
                                );
                                for (title, value) in top {
                                    let selected = same_choice(choice, &value);
                                    if ui.selectable_label(selected, title).clicked() {
                                        *choice = value;
                                    }
                                }
                                for (group_name, items) in groups {
                                    let holds_selected =
                                        items.iter().any(|(_, v)| same_choice(choice, v));
                                    let mut label = egui::RichText::new(group_name);
                                    if holds_selected {
                                        label = label.strong();
                                    }
                                    ui.menu_button(label, |ui| {
                                        for (title, value) in items {
                                            let selected = same_choice(choice, &value);
                                            if ui.selectable_label(selected, title).clicked() {
                                                *choice = value;
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                            }
                        }
                        let mut last_group = None;
                        for p in presets {
                            if last_group != Some(&p.group) {
                                ui.separator();
                                let title = if p.group.is_empty() {
                                    "User Presets"
                                } else {
                                    &p.group
                                };
                                ui.label(
                                    egui::RichText::new(title).size(text::SMALL).color(caption),
                                );
                                last_group = Some(&p.group);
                            }
                            let value = DefaultChoice::preset(p);
                            let label = crate::presets::display_name(&p.name);
                            ui.selectable_value(choice, value, label);
                        }
                    }),
                name,
            );
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::worker::{Event, LoadedHeader};
    use crate::camera_data::Metadata;
    use crate::camera_profiles::{CameraProfile, open};
    use crate::model::recipe::Recipe;

    #[allow(clippy::approx_constant)] // Exact camera matrix coefficients, not mathematical constants.
    fn x100f() -> Metadata {
        Metadata {
            make: "Fujifilm".into(),
            model: "X100F".into(),
            wb: [2.0198677, 1., 1.8874172],
            cam_xyz: [
                [1.1434, -0.4948, -0.121],
                [-0.3746, 1.2042, 0.1903],
                [-0.0666, 0.1479, 0.5235],
            ],
            ..Default::default()
        }
    }
    fn profiles(m: &Metadata) -> Vec<Arc<CameraProfile>> {
        [open::standard(m), open::color(m)]
            .into_iter()
            .flatten()
            .map(Arc::new)
            .collect()
    }
    /// A built-in preset as the master raw default.
    fn lighten() -> RawDefaults {
        let (presets, _) = crate::presets::builtin::presets();
        let preset = presets
            .iter()
            .find(|p| p.group == "Curve" && p.name == "Lighten")
            .unwrap();
        RawDefaults {
            master: DefaultChoice::preset(preset),
            ..Default::default()
        }
    }

    #[test]
    fn reset_returns_to_the_raw_defaults() {
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
        let m = x100f();
        editor.core.document.profiles = profiles(&m);
        editor.core.document.metadata = Some(m.clone());
        editor
            .core
            .set_raw_defaults(Arc::new(crate::raw_defaults::brighter_defaults()));
        editor.core.document.edit.setup_mut().exposure = -1.;
        editor.reset_settings();
        assert_eq!(editor.core.document.edit.recipe().exposure, 0.7);
        assert_eq!(
            *editor.core.document.edit.recipe(),
            editor.core.raw_defaults().resolve(&m, &profiles(&m)).recipe
        );
    }

    #[test]
    fn photos_without_an_edit_follow_the_raw_defaults_and_saved_edits_are_kept()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let raw = dir.path().join("photo.ARW");
        std::fs::write(&raw, b"identity fixture")?;
        let path = dir.path().join("photos.rawmakase");
        let mut catalog = crate::catalog::Catalog::create(&path)?;
        catalog.add_folder(dir.path())?;
        let id = catalog.photos()?[0].id;
        drop(catalog);
        let ctx = egui::Context::default();
        let m = x100f();
        let adobe = Recipe::with_profiles(&m, &profiles(&m));
        let open = |editor: &mut Editor| {
            editor.core.document.reset(Some(id));
            let (generation, _) = editor.core.document.start_load();
            for event in [
                Event::Header(Box::new(LoadedHeader {
                    from: Default::default(),
                    id: generation,
                    file: crate::storage::Identity::read(&raw.clone()).ok(),
                    path: raw.clone(),
                    metadata: m.clone(),
                    recipe: adobe.clone(),
                    export: Default::default(),
                    status: "Original".into(),
                })),
                Event::Profiles {
                    id: generation,
                    profiles: profiles(&m),
                    errors: Vec::new(),
                    groups: Default::default(),
                    imported: false,
                },
            ] {
                editor.core.tx.send(event).unwrap();
            }
            editor.events(&ctx);
        };
        let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
        editor.set_library(crate::app::library::Library::load(&path, ctx.clone())?);
        open(&mut editor);
        assert_eq!(*editor.core.document.edit.recipe(), adobe);
        // Changing the defaults changes the photo without an edit, and saves nothing.
        editor.set_raw_defaults(lighten()).unwrap();
        let lightened = editor.core.raw_defaults().resolve(&m, &profiles(&m)).recipe;
        assert_ne!(lightened, adobe);
        assert_eq!(*editor.core.document.edit.recipe(), lightened);
        assert!(!editor.core.document.edit.save_state().needs_save());
        // Opened again, it starts from them.
        open(&mut editor);
        assert_eq!(*editor.core.document.edit.recipe(), lightened);
        // Once edited and saved, the edit stays as it is.
        let before = editor.core.document.edit.recipe().clone();
        editor.core.document.edit.setup_mut().exposure = 0.5;
        editor.commit_edit(before, None);
        assert!(editor.flush());
        let edited = editor.core.document.edit.recipe().clone();
        editor.set_raw_defaults(RawDefaults::default()).unwrap();
        assert_eq!(*editor.core.document.edit.recipe(), edited);
        open(&mut editor);
        assert_eq!(*editor.core.document.edit.recipe(), edited);
        editor.set_raw_defaults(lighten()).unwrap();
        assert_eq!(*editor.core.document.edit.recipe(), edited);
        let library = editor.core.library.as_ref().unwrap();
        assert_eq!(
            library
                .session
                .catalog()
                .load_edit(id, &raw)?
                .unwrap()
                .recipe,
            edited
        );
        Ok(())
    }

    #[test]
    fn a_saved_edit_equal_to_the_defaults_is_left_alone_by_them() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let raw = dir.path().join("photo.ARW");
        std::fs::write(&raw, b"identity fixture")?;
        let path = dir.path().join("photos.rawmakase");
        let mut catalog = crate::catalog::Catalog::create(&path)?;
        catalog.add_folder(dir.path())?;
        let id = catalog.photos()?[0].id;
        drop(catalog);
        let ctx = egui::Context::default();
        let m = x100f();
        let adobe = Recipe::with_profiles(&m, &profiles(&m));
        let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
        editor.set_library(crate::app::library::Library::load(&path, ctx.clone())?);
        editor.core.document.reset(Some(id));
        let (generation, _) = editor.core.document.start_load();
        editor
            .core
            .tx
            .send(Event::Header(Box::new(LoadedHeader {
                from: Default::default(),
                id: generation,
                file: crate::storage::Identity::read(&raw).ok(),
                path: raw,
                metadata: m,
                recipe: adobe.clone(),
                export: Default::default(),
                status: "Original".into(),
            })))
            .unwrap();
        editor.events(&ctx);
        editor.core.document.edit.save_state_mut().mark_changed();
        assert!(editor.flush());
        editor.set_raw_defaults(lighten()).unwrap();
        assert_eq!(*editor.core.document.edit.recipe(), adobe);
        Ok(())
    }

    #[test]
    fn a_lightroom_edit_that_cannot_be_read_leaves_adobe_default() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let raw = dir.path().join("photo.ARW");
        std::fs::write(&raw, b"identity fixture")?;
        let path = dir.path().join("photos.rawmakase");
        let mut catalog = crate::catalog::Catalog::create(&path)?;
        catalog.add_folder(dir.path())?;
        let id = catalog.photos()?[0].id;
        drop(catalog);
        rusqlite::Connection::open(&path)?.execute(
            "UPDATE photos SET lightroom_develop='s = { Exposure2012 = ' WHERE id=?",
            [id.0],
        )?;
        let ctx = egui::Context::default();
        let m = x100f();
        let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
        editor.set_library(crate::app::library::Library::load(&path, ctx.clone())?);
        editor
            .core
            .set_raw_defaults(Arc::new(crate::raw_defaults::brighter_defaults()));
        editor.core.document.reset(Some(id));
        let (generation, _) = editor.core.document.start_load();
        for event in [
            Event::Header(Box::new(LoadedHeader {
                from: Default::default(),
                id: generation,
                file: crate::storage::Identity::read(&raw).ok(),
                path: raw,
                metadata: m.clone(),
                // As the loader resolves it.
                recipe: editor.core.raw_defaults().resolve(&m, &profiles(&m)).recipe,
                export: Default::default(),
                status: "Original".into(),
            })),
            Event::Profiles {
                id: generation,
                profiles: profiles(&m),
                errors: Vec::new(),
                groups: Default::default(),
                imported: false,
            },
        ] {
            editor.core.tx.send(event).unwrap();
        }
        editor.events(&ctx);
        assert!(
            editor
                .core
                .document
                .lightroom_notice
                .contains("not applied")
        );
        assert_eq!(
            *editor.core.document.edit.recipe(),
            Recipe::with_profiles(&m, &profiles(&m))
        );
        Ok(())
    }

    #[test]
    fn raw_defaults_that_cannot_be_saved_say_so() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("file");
        std::fs::write(&blocker, b"").unwrap();
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(
            &ctx,
            None,
            Default::default(),
            Some(blocker.join("session.json")),
        );
        assert!(editor.set_raw_defaults(lighten()).is_err());
        // Still in use until the app quits.
        assert_eq!(*editor.core.raw_defaults().settings(), lighten());
    }

    #[test]
    fn before_shows_new_defaults_at_once() {
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
        let m = x100f();
        editor.core.document.profiles = profiles(&m);
        editor.core.document.metadata = Some(m.clone());
        editor.core.document.origin = EditOrigin::Saved;
        editor.refresh_photo_defaults();
        editor.view.compare = crate::app::develop::before_after::Compare::BeforeOnly;
        editor.set_raw_defaults(lighten()).unwrap();
        let lightened = editor.core.raw_defaults().resolve(&m, &profiles(&m)).recipe;
        assert_eq!(editor.effective_recipe().curve, lightened.curve);
    }

    #[test]
    fn a_fallback_note_outlasts_the_decode_status() {
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
        let m = x100f();
        editor.core.document.profiles = profiles(&m);
        editor.core.document.metadata = Some(m);
        editor
            .core
            .set_raw_defaults(Arc::new(DevelopDefaults::with_presets(
                RawDefaults {
                    master: DefaultChoice::Preset {
                        id: "gone".into(),
                        name: "Gone".into(),
                    },
                    ..Default::default()
                },
                |_| None,
            )));
        editor.refresh_photo_defaults();
        let (generation, _) = editor.core.document.start_load();
        editor
            .core
            .tx
            .send(Event::Ready {
                id: generation,
                file: None,
                full: Arc::new(crate::camera_data::CameraImage {
                    recovered: Default::default(),
                    width: 12,
                    height: 8,
                    pixels: vec![[0.1; 3]; 96].into(),
                    metadata: Metadata {
                        width: 12,
                        height: 8,
                        ..x100f()
                    },
                    fast: false,
                    scale_factor: 1.,
                    scale_clipped: 0,
                    hdr: Default::default(),
                    infrared: Default::default(),
                }),
                status: "Developed in 0.20s".into(),
            })
            .unwrap();
        editor.events(&ctx);
        assert!(
            editor
                .core
                .messages
                .line()
                .starts_with("Developed in 0.20s · ")
        );
        assert!(
            editor.core.messages.line().contains("‘Gone’ is missing"),
            "{}",
            editor.core.messages.line()
        );
    }

    #[test]
    fn the_loader_opens_a_photo_with_the_raw_defaults() {
        let chart =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("tests/corpus/charts/synthetic-d65.dng");
        let (tx, rx) = std::sync::mpsc::channel();
        let loader = crate::app::worker::Loader::new(
            tx,
            crate::app::shell::host::noop_wake(),
            crate::decode_cache::DecodeCache::none(),
            crate::libraries::Libraries {
                profiles: crate::camera_profiles::ProfileLibrary::none(),
                ..Default::default()
            },
        );
        let defaults = Arc::new(crate::raw_defaults::brighter_defaults());
        loader.submit(crate::app::worker::LoadJob {
            id: 1,
            preview_orientation: None,
            path: chart,
            from: Default::default(),
            fallback: Default::default(),
            copies: crate::app::worker::editable_preview::decoder(Default::default()),
            cancel: Default::default(),
            defaults: defaults.clone(),
            demosaic: crate::camera_data::Demosaic::default(),
        });
        let header = loop {
            match rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap() {
                Event::Header(header) => break header,
                Event::Failed { error, .. } => panic!("{error}"),
                _ => {}
            }
        };
        let (profiles, _) =
            crate::camera_profiles::ProfileLibrary::none().installed(&header.metadata);
        assert_eq!(header.recipe.exposure, 0.7);
        assert_eq!(
            header.recipe,
            defaults.resolve(&header.metadata, &profiles).recipe
        );
    }

    #[test]
    fn picture_style_rule_updates_live_preserves_saved_edits_and_resets_to_style()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let raw = dir.path().join("photo.RAF");
        std::fs::write(&raw, b"identity fixture")?;
        let path = dir.path().join("photos.rawmakase");
        let mut catalog = crate::catalog::Catalog::create(&path)?;
        catalog.add_folder(dir.path())?;
        let id = catalog.photos()?[0].id;
        drop(catalog);

        let ctx = egui::Context::default();
        let mut m = x100f();
        m.camera_look = Some("Classic Chrome".into());
        let ps = profiles(&m);
        let standard = ps
            .iter()
            .find(|p| p.name == open::STANDARD)
            .cloned()
            .unwrap();
        let adobe = Recipe::with_profiles(&m, &ps);

        let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
        editor.set_library(crate::app::library::Library::load(&path, ctx.clone())?);
        editor.core.document.reset(Some(id));
        let (generation, _) = editor.core.document.start_load();
        for event in [
            Event::Header(Box::new(LoadedHeader {
                from: Default::default(),
                id: generation,
                file: crate::storage::Identity::read(&raw).ok(),
                path: raw.clone(),
                metadata: m.clone(),
                recipe: adobe.clone(),
                export: Default::default(),
                status: "Original".into(),
            })),
            Event::Profiles {
                id: generation,
                profiles: ps.clone(),
                errors: Vec::new(),
                groups: Default::default(),
                imported: false,
            },
        ] {
            editor.core.tx.send(event).unwrap();
        }
        editor.events(&ctx);
        assert_eq!(*editor.core.document.edit.recipe(), adobe);

        // Library preview defaults fingerprint changes when a style rule is added.
        let before_preview = format!("{:?}", editor.preview_defaults().develop);
        let mut settings = RawDefaults::default();
        settings.set_style(
            "Fujifilm X100F",
            "Classic Chrome",
            DefaultChoice::profile(&standard).unwrap(),
        );
        editor.set_raw_defaults(settings).unwrap();
        let after_preview = format!("{:?}", editor.preview_defaults().develop);
        assert_ne!(before_preview, after_preview);

        // Unedited photo updates live to the style rule's profile, even with camera_overrides off.
        assert_eq!(
            editor
                .core
                .document
                .edit
                .recipe()
                .profile
                .as_ref()
                .map(|p| p.name.as_str()),
            Some(open::STANDARD)
        );
        assert!(!editor.core.document.edit.save_state().needs_save());

        // User edits and saves: changing raw defaults leaves the saved edit untouched.
        let before = editor.core.document.edit.recipe().clone();
        editor.core.document.edit.setup_mut().exposure = 0.4;
        editor.commit_edit(before, None);
        assert!(editor.flush());
        let saved_recipe = editor.core.document.edit.recipe().clone();

        let mut other = RawDefaults::default();
        other.set_style("Fujifilm X100F", "Classic Chrome", DefaultChoice::Rawmakase);
        editor.set_raw_defaults(other).unwrap();
        assert_eq!(*editor.core.document.edit.recipe(), saved_recipe);

        // Reset returns to the current picture style default.
        editor.reset_settings();
        assert_eq!(
            *editor.core.document.edit.recipe(),
            editor.core.raw_defaults().resolve(&m, &ps).recipe
        );
        Ok(())
    }

    #[test]
    fn jpeg_open_for_same_camera_skips_rendered_shortcut_and_uses_catalog_raw() -> anyhow::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let chart_src =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
                .join("tests/corpus/charts/synthetic-d65.dng");
        let dng_path = dir.path().join("chart.dng");
        std::fs::copy(&chart_src, &dng_path)?;
        let raw_meta = crate::photo::open(&dng_path, &Default::default())?.metadata;
        let cam = camera_name(&raw_meta);

        // Open photo is a JPEG from the exact same camera (`source == Source::Rendered`).
        let mut jpeg_meta = raw_meta.clone();
        jpeg_meta.source = Source::Rendered;
        assert!(jpeg_meta.is_rendered());

        // `load_camera_profiles` must ignore the rendered open photo and probe the catalog RAW.
        let cancel = AtomicBool::new(false);
        let listed = load_camera_profiles(
            &cam,
            Some(jpeg_meta.clone()),
            std::slice::from_ref(&dng_path),
            &ProfileLibrary::none(),
            &Default::default(),
            &cancel,
        )
        .expect("should fall back to catalog RAW when open photo is rendered");
        assert_eq!(listed.make, raw_meta.make);
        assert!(
            listed
                .profiles
                .iter()
                .any(|p| p.name == open::STANDARD || p.name == open::COLOR)
        );
        assert!(
            !listed
                .profiles
                .iter()
                .any(|p| crate::camera_profiles::fitted::is_fitted(p))
        );

        // Without any catalog RAW, a rendered open photo alone yields None (no fake profiles).
        let none = load_camera_profiles(
            &cam,
            Some(jpeg_meta),
            &[],
            &ProfileLibrary::none(),
            &Default::default(),
            &cancel,
        );
        assert!(none.is_none());
        Ok(())
    }

    /// Builds a minimal valid DCP byte blob for `camera` named `name`.
    fn synthetic_dcp(camera: &str, name: &str) -> Arc<[u8]> {
        let mut cam = camera.as_bytes().to_vec();
        cam.push(0);
        let mut pname = name.as_bytes().to_vec();
        pname.push(0);
        let matrix: Vec<u8> = [10000i32, 0, 0, 0, 10000, 0, 0, 0, 10000]
            .into_iter()
            .flat_map(|n| [n.to_le_bytes(), 10000i32.to_le_bytes()].concat())
            .collect();
        let entries: Vec<(u16, u16, u32, Vec<u8>)> = vec![
            (50708, 2, cam.len() as u32, cam),
            (50721, 10, 9, matrix.clone()),
            (50778, 3, 1, 21u16.to_le_bytes().to_vec()),
            (50936, 2, pname.len() as u32, pname),
            (50964, 10, 9, matrix),
        ];
        let ifd_at = 8u32;
        let mut values_at = ifd_at + 2 + 12 * entries.len() as u32 + 4;
        let mut out = b"II\x52\x43".to_vec();
        out.extend(ifd_at.to_le_bytes());
        out.extend((entries.len() as u16).to_le_bytes());
        let mut values: Vec<u8> = Vec::new();
        for (tag, kind, count, v) in entries {
            out.extend(tag.to_le_bytes());
            out.extend(kind.to_le_bytes());
            out.extend(count.to_le_bytes());
            if v.len() <= 4 {
                out.extend(v.iter().copied().chain([0; 4]).take(4));
            } else {
                out.extend(values_at.to_le_bytes());
                values.extend(&v);
                values_at += v.len() as u32;
            }
        }
        out.extend(0u32.to_le_bytes());
        out.extend(values);
        Arc::from(out)
    }

    #[test]
    fn converted_dng_with_embedded_adobe_standard_lists_and_resolves_profiles() {
        let mut m = x100f();
        m.embedded_dcp = Some(synthetic_dcp("Fujifilm X100F", "Adobe Standard"));
        let cancel = AtomicBool::new(false);
        let listed = load_camera_profiles(
            "Fujifilm X100F",
            Some(m.clone()),
            &[],
            &ProfileLibrary::none(),
            &Default::default(),
            &cancel,
        )
        .expect("open non-rendered DNG shortcut succeeds");
        // Embedded Adobe Standard is preserved (not stripped) and deduplicated.
        let std_count = listed
            .profiles
            .iter()
            .filter(|p| p.name == "Adobe Standard")
            .count();
        assert_eq!(std_count, 1);

        // Resolving a DefaultChoice::Profile targeting that embedded profile works.
        let choice = DefaultChoice::Profile {
            name: "Adobe Standard".into(),
            uuid: None,
        };
        let mut settings = RawDefaults::default();
        settings.set_style("Fujifilm X100F", "Classic Chrome", choice);
        let mut photo_meta = m;
        photo_meta.camera_look = Some("Classic Chrome".into());
        let resolved = DevelopDefaults::load(settings).resolve(&photo_meta, &listed.profiles);
        assert_eq!(resolved.note, None);
        assert_eq!(
            resolved.recipe.profile.as_ref().map(|p| p.name.as_str()),
            Some("Adobe Standard")
        );
    }

    #[test]
    fn stale_and_cancelled_camera_profile_results_are_dropped() {
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
        let fp = editor.core.profile_library().to_owned();

        // Start a task on PictureStyle slot.
        let (gen1, _) = {
            let slot = editor
                .preferences
                .raw_defaults
                .slot_mut(ProfileSlotKind::PictureStyle);
            slot.camera = "Nikon Z f".into();
            slot.fingerprint = fp.clone();
            slot.state = ProfileState::Loading;
            slot.task.start()
        };
        // Supersede with gen2.
        let (gen2, _) = editor
            .preferences
            .raw_defaults
            .slot_mut(ProfileSlotKind::PictureStyle)
            .task
            .start();

        let dummy = || {
            Some(CameraProfiles {
                make: "Nikon".into(),
                profiles: Vec::new(),
                groups: Default::default(),
            })
        };
        // Stale generation is dropped and slot stays Loading.
        editor.raw_default_profiles_ready(ListedCameraProfiles {
            slot: ProfileSlotKind::PictureStyle,
            generation: gen1,
            camera: "Nikon Z f".into(),
            fingerprint: fp.clone(),
            result: dummy(),
        });
        assert!(matches!(
            editor.preferences.raw_defaults.style_profiles.state,
            ProfileState::Loading
        ));

        // Wrong camera is dropped even on current generation.
        editor.raw_default_profiles_ready(ListedCameraProfiles {
            slot: ProfileSlotKind::PictureStyle,
            generation: gen2,
            camera: "Sony ILCE-7M4".into(),
            fingerprint: fp.clone(),
            result: dummy(),
        });
        assert!(matches!(
            editor.preferences.raw_defaults.style_profiles.state,
            ProfileState::Loading
        ));

        // Closing Preferences cancels in-flight loads and clears busy state.
        editor.preferences.raw_defaults.cancel_profile_loads();
        assert!(
            !editor
                .preferences
                .raw_defaults
                .style_profiles
                .task
                .is_running()
        );
        assert!(matches!(
            editor.preferences.raw_defaults.style_profiles.state,
            ProfileState::Idle
        ));
        // Late arrival after cancel is dropped.
        editor.raw_default_profiles_ready(ListedCameraProfiles {
            slot: ProfileSlotKind::PictureStyle,
            generation: gen2,
            camera: "Nikon Z f".into(),
            fingerprint: fp,
            result: dummy(),
        });
        assert!(matches!(
            editor.preferences.raw_defaults.style_profiles.state,
            ProfileState::Idle
        ));
    }

    #[test]
    fn renamed_look_displays_live_name_by_uuid_without_mutating_defaults() {
        let mut look = open::color(&x100f()).unwrap();
        look.name = "My New Name".into();
        look.enhanced.as_mut().unwrap().uuid = "UUID-RENAME-1".into();
        let loaded = CameraProfiles {
            make: "Nikon".into(),
            profiles: vec![Arc::new(look)],
            groups: Default::default(),
        };
        let stored = DefaultChoice::Profile {
            name: "Old Look Name".into(),
            uuid: Some("UUID-RENAME-1".into()),
        };
        assert_eq!(choice_text(&stored, &[], Some(&loaded)), "My New Name");
        assert!(same_choice(
            &stored,
            &DefaultChoice::Profile {
                name: "My New Name".into(),
                uuid: Some("uuid-rename-1".into()),
            }
        ));
        let gone = DefaultChoice::Profile {
            name: "Deleted Look".into(),
            uuid: Some("UUID-GONE".into()),
        };
        assert_eq!(
            choice_display(&gone, &[], Some(&loaded)),
            ("Deleted Look (missing)".into(), true)
        );
        // Offline (unloaded) profiles are unresolved, not confirmed missing.
        assert_eq!(
            choice_display(&gone, &[], None),
            ("Deleted Look".into(), false)
        );
        // A valid preset whose name literally ends in "(missing)" is not flagged missing.
        let mut preset = crate::presets::builtin::presets()
            .0
            .into_iter()
            .next()
            .unwrap();
        preset.id = "user:studio".into();
        preset.name = "Studio (missing)".into();
        let valid_preset = DefaultChoice::preset(&preset);
        assert_eq!(
            choice_display(&valid_preset, &[preset], None),
            ("Studio (missing)".into(), false)
        );
    }

    #[test]
    fn offline_cache_resets_on_reopen_and_camera_switch_clears_foreign_profile() {
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(&ctx, None, Default::default(), None);

        // 1. A cached "no online RAW" (`Ready(None)`) resets to `Idle` on close and reopen,
        //    whereas `Ready(Some(_))` remains cached.
        editor.preferences.raw_defaults.camera_profiles.state = ProfileState::Ready(None);
        editor.preferences.raw_defaults.style_profiles.state =
            ProfileState::Ready(Some(CameraProfiles {
                make: "Fujifilm".into(),
                profiles: Vec::new(),
                groups: Default::default(),
            }));
        editor.preferences.raw_defaults.cancel_profile_loads();
        assert!(matches!(
            editor.preferences.raw_defaults.camera_profiles.state,
            ProfileState::Idle
        ));
        assert!(matches!(
            editor.preferences.raw_defaults.style_profiles.state,
            ProfileState::Ready(Some(_))
        ));

        editor.preferences.raw_defaults.style_profiles.state = ProfileState::Ready(None);
        editor.measure_raw_defaults();
        assert!(matches!(
            editor.preferences.raw_defaults.style_profiles.state,
            ProfileState::Idle
        ));

        // 2. Switching to another camera with no saved rule clears a camera-specific Profile
        //    choice back to Adobe Default, while keeping fixed choices and presets.
        let mut profile_choice = DefaultChoice::Profile {
            name: "Camera Classic Chrome".into(),
            uuid: None,
        };
        choice_for_camera(&mut profile_choice, None);
        assert_eq!(profile_choice, DefaultChoice::Adobe);

        let mut preset_choice = DefaultChoice::Preset {
            id: "builtin:1".into(),
            name: "Lighten".into(),
        };
        choice_for_camera(&mut preset_choice, None);
        assert!(matches!(preset_choice, DefaultChoice::Preset { .. }));

        // 3. `choice_ready` refuses a Profile choice when no profiles are loaded or when
        //    the profile is missing from the selected camera's loaded list.
        let fuji_only = DefaultChoice::Profile {
            name: "Camera Classic Chrome".into(),
            uuid: None,
        };
        assert!(!choice_ready(&fuji_only, None));
        let empty_loaded = CameraProfiles {
            make: "Sony".into(),
            profiles: Vec::new(),
            groups: Default::default(),
        };
        assert!(!choice_ready(&fuji_only, Some(&empty_loaded)));
        assert!(choice_ready(&DefaultChoice::Adobe, None));
    }

    #[test]
    fn raw_defaults_controls_align_and_master_never_lists_camera_profiles() {
        use crate::app::testing::centre;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.all_styles_mut(|s| s.animation_time = 0.);
        let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
        let mut m = x100f();
        m.camera_look = Some("Classic Chrome".into());
        let ps = profiles(&m);
        editor.core.document.metadata = Some(m);
        editor.core.document.profiles = ps.clone();
        editor
            .core
            .set_raw_defaults(Arc::new(DevelopDefaults::with_presets(
                RawDefaults {
                    camera_overrides: true,
                    ..Default::default()
                },
                |_| None,
            )));
        editor.measure_raw_defaults();
        // Pre-seed ready profiles on both slots so no worker runs during layout check.
        let ready = ProfileState::Ready(Some(CameraProfiles {
            make: "Fujifilm".into(),
            profiles: ps,
            groups: Default::default(),
        }));
        let fp = editor.core.profile_library().to_owned();
        for kind in [
            ProfileSlotKind::CameraOverride,
            ProfileSlotKind::PictureStyle,
        ] {
            let slot = editor.preferences.raw_defaults.slot_mut(kind);
            slot.camera = "Fujifilm X100F".into();
            slot.fingerprint = fp.clone();
            slot.open_path = Some(PathBuf::new());
            slot.state = ready.clone();
        }
        editor.preferences.open = true;
        editor.preferences.tab = crate::app::preferences::Tab::Profiles;

        let mut run_frame = || {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000., 800.),
                    )),
                    ..Default::default()
                },
                |ui| editor.preferences_window(ui.ctx()),
            );
            out.textures_delta.clear();
            out.platform_output.accesskit_update.expect("accesskit on")
        };
        let _ = run_frame();
        let tree = run_frame();

        let node = |name: &str| {
            tree.nodes
                .iter()
                .map(|(_, n)| n)
                .find(|n| n.label() == Some(name))
                .cloned()
                .unwrap_or_else(|| panic!("no AccessKit node labeled {name:?}"))
        };
        let bounds = |n: &egui::accesskit::Node| n.bounds().expect("node bounds");
        let style_cam = node("Picture Style Camera");
        let style_input = node("Picture Style");
        let style_suggestions = node("Known Picture Styles");
        let style_default = node("Picture Style Default");

        // Left edges of the three stacked Picture Style controls line up.
        assert!(
            (bounds(&style_cam).x0 - bounds(&style_input).x0).abs() < 1.,
            "camera x0={} vs style x0={}",
            bounds(&style_cam).x0,
            bounds(&style_input).x0
        );
        assert!(
            (bounds(&style_input).x0 - bounds(&style_default).x0).abs() < 1.,
            "style x0={} vs default x0={}",
            bounds(&style_input).x0,
            bounds(&style_default).x0
        );
        // Picture Style text field and Known Picture Styles dropdown share vertical middle and height.
        let h = |n: &egui::accesskit::Node| bounds(n).y1 - bounds(n).y0;
        assert!(
            (centre(&style_input).y - centre(&style_suggestions).y).abs() < 1.,
            "text y={} vs styles dropdown y={}",
            centre(&style_input).y,
            centre(&style_suggestions).y
        );
        assert!(
            (h(&style_input) - h(&style_suggestions)).abs() < 1.,
            "text height={} vs styles dropdown height={}",
            h(&style_input),
            h(&style_suggestions)
        );
        // Trailing controls (Styles dropdown and Add/Update buttons) share right edges
        // and sit on the middle of their row's control.
        let mut create_btns: Vec<_> = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .filter(|n| {
                matches!(
                    n.label(),
                    Some("Add Override" | "Update Override" | "Add Rule" | "Update Rule")
                )
            })
            .cloned()
            .collect();
        create_btns.sort_by(|a, b| centre(a).y.total_cmp(&centre(b).y));
        assert_eq!(create_btns.len(), 2, "Camera + Picture Style buttons");
        let style_create_btn = &create_btns[1];
        assert!(
            (bounds(&style_suggestions).x1 - bounds(style_create_btn).x1).abs() < 1.,
            "styles x1={} vs create button x1={}",
            bounds(&style_suggestions).x1,
            bounds(style_create_btn).x1
        );
        assert!(
            (centre(&style_default).y - centre(style_create_btn).y).abs() < 1.,
            "default dropdown y={} vs create button y={}",
            centre(&style_default).y,
            centre(style_create_btn).y
        );
        // Primary dropdowns and text inputs share one consistent width and stay
        // bounded to the primary column so trailing buttons stay aligned.
        let primary_w = bounds(&style_cam).x1 - bounds(&style_cam).x0;
        assert!(
            ((bounds(&style_default).x1 - bounds(&style_default).x0) - primary_w).abs() < 1.,
            "default width={} vs camera width={}",
            bounds(&style_default).x1 - bounds(&style_default).x0,
            primary_w
        );
        assert!(
            (bounds(&create_btns[0]).x1 - bounds(style_create_btn).x1).abs() < 1.,
            "override button x1={} vs rule button x1={}",
            bounds(&create_btns[0]).x1,
            bounds(style_create_btn).x1
        );
        // Optical default checkboxes exist and left-align with the form controls column.
        let lens_profile_cb = node("Enable Profile Corrections");
        let lens_ca_cb = node("Remove Chromatic Aberration");
        assert!(
            (bounds(&lens_profile_cb).x0 - bounds(&style_cam).x0).abs() < 2.,
            "profile corrections checkbox x0={} vs camera x0={}",
            bounds(&lens_profile_cb).x0,
            bounds(&style_cam).x0
        );
        assert!(
            (bounds(&lens_ca_cb).x0 - bounds(&lens_profile_cb).x0).abs() < 1.,
            "CA checkbox x0={} vs profile corrections checkbox x0={}",
            bounds(&lens_ca_cb).x0,
            bounds(&lens_profile_cb).x0
        );
        assert!(
            bounds(&lens_ca_cb).y0 > bounds(&lens_profile_cb).y0,
            "Remove Chromatic Aberration sits below Enable Profile Corrections"
        );
    }

    #[test]
    fn optical_defaults_update_unedited_photo_reset_and_keep_saved_edits() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let raw = dir.path().join("photo.ARW");
        std::fs::write(&raw, b"sony-optical-defaults-fixture")?;
        let path = dir.path().join("photos.rawmakase");
        let mut catalog = crate::catalog::Catalog::create(&path)?;
        catalog.add_folder(dir.path())?;
        let id = catalog.photos()?[0].id;
        drop(catalog);

        let ctx = egui::Context::default();
        let mut m = Metadata {
            make: "Sony".into(),
            model: "ILCE-7M5".into(),
            camera_look: Some("FL".into()),
            lens_stand_in: Some(crate::optics::LensCorrection {
                source: "Sony built-in".into(),
                default_on: false,
                distortion: crate::optics::Radial::new(vec![0., 1.], vec![1., 1.03]),
                ..Default::default()
            }),
            ..x100f()
        };
        m.lens = None;
        let ps = profiles(&m);
        let adobe = Recipe::with_profiles(&m, &ps);

        let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
        editor.set_library(crate::app::library::Library::load(&path, ctx.clone())?);
        editor.core.document.reset(Some(id));
        let (generation, _) = editor.core.document.start_load();
        for event in [
            Event::Header(Box::new(LoadedHeader {
                from: Default::default(),
                id: generation,
                file: crate::storage::Identity::read(&raw).ok(),
                path: raw.clone(),
                metadata: m.clone(),
                recipe: adobe,
                export: Default::default(),
                status: "Original".into(),
            })),
            Event::Profiles {
                id: generation,
                profiles: ps,
                errors: Vec::new(),
                groups: Default::default(),
                imported: false,
            },
        ] {
            editor.core.tx.send(event).unwrap();
        }
        editor.events(&ctx);

        // Configure a Picture Style rule + both optical defaults.
        let mut settings = RawDefaults {
            lens_profile_corrections: true,
            remove_chromatic_aberration: true,
            ..Default::default()
        };
        settings.set_style(
            "Sony ILCE-7M5",
            "FL",
            DefaultChoice::Profile {
                name: open::STANDARD.into(),
                uuid: None,
            },
        );
        editor.set_raw_defaults(settings.clone()).unwrap();

        // Unedited photo updates live without saving or adding History, keeping the Picture Style profile.
        let live = editor.core.document.edit.recipe();
        assert_eq!(live.profile.as_ref().unwrap().name, open::STANDARD);
        assert!(live.lens_profile);
        assert!(live.lens_ca);
        assert_eq!(
            live.builtin_correction(&m).map(|l| l.source.as_str()),
            Some("Sony built-in")
        );
        assert!(!editor.core.document.edit.save_state().needs_save());
        assert!(editor.core.document.edit.history().steps().0.is_empty());

        // Per-photo controls still work: turn off both switches and save.
        let before = editor.core.document.edit.recipe().clone();
        editor
            .core
            .document
            .edit
            .setup_mut()
            .set_profile_corrections(&m, crate::model::recipe::ProfileCorrections::Off);
        editor.core.document.edit.setup_mut().lens_ca = false;
        editor.commit_edit(before, None);
        assert!(editor.flush());
        assert!(!editor.core.document.edit.recipe().lens_profile);
        assert!(!editor.core.document.edit.recipe().lens_ca);

        // Changing optical defaults leaves the saved edit untouched.
        let saved_recipe = editor.core.document.edit.recipe().clone();
        editor
            .set_raw_defaults(RawDefaults {
                lens_profile_corrections: false,
                remove_chromatic_aberration: false,
                ..settings.clone()
            })
            .unwrap();
        assert_eq!(*editor.core.document.edit.recipe(), saved_recipe);
        editor.set_raw_defaults(settings).unwrap();
        assert_eq!(*editor.core.document.edit.recipe(), saved_recipe);

        // Reset restores the Picture Style profile AND both optical defaults.
        editor.reset_settings();
        let after_reset = editor.core.document.edit.recipe();
        assert_eq!(after_reset.profile.as_ref().unwrap().name, open::STANDARD);
        assert!(after_reset.lens_profile);
        assert!(after_reset.lens_ca);
        assert_eq!(
            after_reset
                .builtin_correction(&m)
                .map(|l| l.source.as_str()),
            Some("Sony built-in")
        );
        Ok(())
    }

    #[test]
    fn saved_rule_rows_delete_on_remove() {
        use crate::app::testing::centre;
        use crate::raw_defaults::{CameraDefault, StyleDefault};

        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.all_styles_mut(|s| s.animation_time = 0.);
        let mut editor = Editor::with_context(&ctx, None, Default::default(), None);
        let mut m = x100f();
        m.camera_look = Some("Classic Chrome".into());
        let ps = profiles(&m);
        editor.core.document.metadata = Some(m);
        editor.core.document.profiles = ps.clone();
        editor
            .core
            .set_raw_defaults(Arc::new(DevelopDefaults::with_presets(
                RawDefaults {
                    camera_overrides: true,
                    cameras: vec![CameraDefault {
                        camera: "Fujifilm X100F".into(),
                        choice: DefaultChoice::Rawmakase,
                    }],
                    styles: vec![
                        StyleDefault {
                            camera: "Fujifilm X100F".into(),
                            style: "Classic Chrome".into(),
                            choice: DefaultChoice::Rawmakase,
                        },
                        StyleDefault {
                            camera: "NIKON Z f".into(),
                            style: "Monochrome".into(),
                            choice: DefaultChoice::CameraSettings,
                        },
                    ],
                    ..Default::default()
                },
                |_| None,
            )));
        editor.measure_raw_defaults();
        let fp = editor.core.profile_library().to_owned();
        for kind in [
            ProfileSlotKind::CameraOverride,
            ProfileSlotKind::PictureStyle,
        ] {
            let slot = editor.preferences.raw_defaults.slot_mut(kind);
            slot.camera = "Fujifilm X100F".into();
            slot.fingerprint = fp.clone();
            slot.open_path = Some(PathBuf::new());
            slot.state = ProfileState::Ready(Some(CameraProfiles {
                make: "Fujifilm".into(),
                profiles: ps.clone(),
                groups: Default::default(),
            }));
        }

        let run_panel = |editor: &mut Editor, events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(660., 940.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        crate::app::preferences::cards(ui, |ui| editor.raw_defaults_block(ui));
                    });
                },
            );
            out.textures_delta.clear();
            out.platform_output.accesskit_update.expect("accesskit on")
        };
        let click_at = |editor: &mut Editor, pos: egui::Pos2| {
            let press = vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ];
            let release = vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ];
            let _ = run_panel(editor, press);
            run_panel(editor, release)
        };

        let _ = run_panel(&mut editor, vec![]);
        let tree = run_panel(&mut editor, vec![]);
        let bounds = |n: &egui::accesskit::Node| n.bounds().expect("node bounds");
        let update_override = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.label() == Some("Update Override"))
            .expect("Update Override button");
        let update_rule = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.label() == Some("Update Rule"))
            .expect("Update Rule button");
        assert!(
            (bounds(update_override).x1 - bounds(update_rule).x1).abs() < 1.,
            "Update Override x1={} vs Update Rule x1={}",
            bounds(update_override).x1,
            bounds(update_rule).x1
        );

        let mut remove_btns: Vec<_> = tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .filter(|n| n.label() == Some("Remove"))
            .cloned()
            .collect();
        remove_btns.sort_by(|a, b| centre(a).y.total_cmp(&centre(b).y));
        assert_eq!(remove_btns.len(), 3, "1 camera override + 2 style rules");
        for btn in &remove_btns[1..] {
            assert!(
                (bounds(&remove_btns[0]).x1 - bounds(btn).x1).abs() < 1.,
                "Remove buttons should share right edge"
            );
        }
        // Clicking the third Remove button deletes the NIKON Z f picture style rule.
        let _ = click_at(&mut editor, centre(&remove_btns[2]));
        let styles = &editor.core.raw_defaults().settings().styles;
        assert_eq!(styles.len(), 1);
        assert_eq!(styles[0].camera, "Fujifilm X100F");

        // Clicking the first Remove button deletes the Fujifilm X100F camera override.
        let _ = click_at(&mut editor, centre(&remove_btns[0]));
        assert!(editor.core.raw_defaults().settings().cameras.is_empty());

        // Even at the narrowest 150%-scaled Preferences viewport (600×433 logical pt),
        // saved-rule Remove buttons remain inside the page clip (`viewport.x - 28.`).
        editor
            .core
            .set_raw_defaults(Arc::new(DevelopDefaults::with_presets(
                RawDefaults {
                    camera_overrides: true,
                    cameras: vec![CameraDefault {
                        camera: "Fujifilm X100F".into(),
                        choice: DefaultChoice::Rawmakase,
                    }],
                    ..Default::default()
                },
                |_| None,
            )));
        editor.onboarding.visible = false;
        editor.preferences.open = true;
        editor.preferences.tab = crate::app::preferences::Tab::Profiles;
        let viewport = egui::vec2(600., 433.);
        let mut narrow_tree = None;
        for _ in 0..3 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, viewport)),
                    ..Default::default()
                },
                |ui| editor.preferences_window(ui.ctx()),
            );
            out.textures_delta.clear();
            narrow_tree = out.platform_output.accesskit_update;
        }
        let narrow_tree = narrow_tree.expect("accesskit on");
        let page_clip_right = f64::from(viewport.x) - 28.;
        let remove = narrow_tree
            .nodes
            .iter()
            .map(|(_, n)| n)
            .find(|n| n.label() == Some("Remove"))
            .expect("Remove button in narrow viewport");
        let b = bounds(remove);
        assert!(
            b.x0 >= 0. && b.x1 <= page_clip_right,
            "Remove button {b:?} clipped horizontally past {page_clip_right} in {viewport:?}"
        );
    }

    /// Raw Defaults & Picture Style Preferences states, for `RAWMAKASE_UI_SHOTS`
    /// ([`crate::app::ui::shots`]).
    #[test]
    fn shots_of_picture_style_raw_defaults() {
        use crate::raw_defaults::{CameraDefault, StyleDefault};
        let seed_profiles = |e: &mut Editor, camera: &str, result: Option<CameraProfiles>| {
            let fp = e.core.profile_library().to_owned();
            let open_path = e
                .core
                .document
                .metadata
                .as_ref()
                .filter(|m| !m.is_rendered() && same_camera(camera, m))
                .map(|_| e.core.document.path.clone().unwrap_or_default());
            for kind in [
                ProfileSlotKind::CameraOverride,
                ProfileSlotKind::PictureStyle,
            ] {
                let slot = e.preferences.raw_defaults.slot_mut(kind);
                slot.camera = camera.into();
                slot.fingerprint = fp.clone();
                slot.open_path = open_path.clone();
                slot.state = ProfileState::Ready(result.clone());
            }
        };

        // 1. Empty state (no catalog cameras, no rules, disabled controls).
        crate::app::ui::shots::shot(
            "raw-defaults-empty",
            egui::vec2(1000., 760.),
            |e, _| {
                e.onboarding.visible = false;
                e.preferences.open = true;
                e.preferences.tab = crate::app::preferences::Tab::Profiles;
                e.measure_raw_defaults();
            },
            |e, ctx| e.preferences_window(ctx),
        );

        // 2. Populated state: camera overrides on, picture style rules, open photo detected style hint.
        crate::app::ui::shots::shot(
            "raw-defaults-populated",
            egui::vec2(1000., 760.),
            move |e, _| {
                let mut m = x100f();
                m.camera_look = Some("Classic Chrome".into());
                let ps = profiles(&m);
                e.core.document.metadata = Some(m);
                e.core.document.profiles = ps.clone();
                e.core
                    .set_raw_defaults(Arc::new(DevelopDefaults::with_presets(
                        RawDefaults {
                            master: DefaultChoice::Adobe,
                            camera_overrides: true,
                            cameras: vec![CameraDefault {
                                camera: "Fujifilm X100F".into(),
                                choice: DefaultChoice::Profile {
                                    name: open::STANDARD.into(),
                                    uuid: None,
                                },
                            }],
                            styles: vec![
                                StyleDefault {
                                    camera: "Fujifilm X100F".into(),
                                    style: "Classic Chrome".into(),
                                    choice: DefaultChoice::Rawmakase,
                                },
                                StyleDefault {
                                    camera: "NIKON Z f".into(),
                                    style: "Monochrome".into(),
                                    choice: DefaultChoice::Profile {
                                        name: "My Nikon B&W".into(),
                                        uuid: Some("UUID-NIKON-BW".into()),
                                    },
                                },
                            ],
                            lens_profile_corrections: true,
                            remove_chromatic_aberration: true,
                            ..Default::default()
                        },
                        |_| None,
                    )));
                e.onboarding.visible = false;
                e.preferences.open = true;
                e.preferences.tab = crate::app::preferences::Tab::Profiles;
                e.measure_raw_defaults();
                seed_profiles(
                    e,
                    "Fujifilm X100F",
                    Some(CameraProfiles {
                        make: "Fujifilm".into(),
                        profiles: ps,
                        groups: Default::default(),
                    }),
                );
            },
            |e, ctx| e.preferences_window(ctx),
        );

        // 3. Long names + missing profile + no online RAW message.
        crate::app::ui::shots::shot(
            "raw-defaults-missing-and-offline",
            egui::vec2(1000., 760.),
            move |e, _| {
                e.core
                    .set_raw_defaults(Arc::new(DevelopDefaults::with_presets(
                        RawDefaults {
                            master: DefaultChoice::Adobe,
                            camera_overrides: true,
                            cameras: vec![CameraDefault {
                                camera: "OM Digital Solutions OM-1 Mark II".into(),
                                choice: DefaultChoice::Profile {
                                    name: "Custom Studio Portrait Warm Film Emulation Profile v3"
                                        .into(),
                                    uuid: Some("UUID-MISSING-1".into()),
                                },
                            }],
                            styles: vec![StyleDefault {
                                camera: "OM Digital Solutions OM-1 Mark II".into(),
                                style: "Monochrome (Color Filter Red / High Contrast)".into(),
                                choice: DefaultChoice::Profile {
                                    name: "Custom Studio Monochrome Tri-X 400 Film Profile".into(),
                                    uuid: Some("UUID-MISSING-2".into()),
                                },
                            }],
                            ..Default::default()
                        },
                        |_| None,
                    )));
                e.onboarding.visible = false;
                e.preferences.open = true;
                e.preferences.tab = crate::app::preferences::Tab::Profiles;
                e.measure_raw_defaults();
                seed_profiles(e, "OM Digital Solutions OM-1 Mark II", None);
            },
            |e, ctx| e.preferences_window(ctx),
        );

        // 4. Camera overrides OFF while Picture Style rules stay active + missing profile marker.
        crate::app::ui::shots::shot(
            "raw-defaults-overrides-off-and-missing",
            egui::vec2(1000., 760.),
            move |e, _| {
                let m = x100f();
                let ps = profiles(&m);
                e.core.document.metadata = Some(m);
                e.core.document.profiles = ps.clone();
                e.core
                    .set_raw_defaults(Arc::new(DevelopDefaults::with_presets(
                        RawDefaults {
                            master: DefaultChoice::Adobe,
                            camera_overrides: false,
                            cameras: vec![CameraDefault {
                                camera: "Fujifilm X100F".into(),
                                choice: DefaultChoice::Rawmakase,
                            }],
                            styles: vec![StyleDefault {
                                camera: "Fujifilm X100F".into(),
                                style: "Acros".into(),
                                choice: DefaultChoice::Profile {
                                    name: "Deleted B&W Look".into(),
                                    uuid: Some("UUID-GONE".into()),
                                },
                            }],
                            ..Default::default()
                        },
                        |_| None,
                    )));
                e.onboarding.visible = false;
                e.preferences.open = true;
                e.preferences.tab = crate::app::preferences::Tab::Profiles;
                e.measure_raw_defaults();
                seed_profiles(
                    e,
                    "Fujifilm X100F",
                    Some(CameraProfiles {
                        make: "Fujifilm".into(),
                        profiles: ps,
                        groups: Default::default(),
                    }),
                );
            },
            |e, ctx| e.preferences_window(ctx),
        );

        // 5. Full unclipped panel shot of both Raw Defaults and Picture Style cards.
        crate::app::ui::shots::shot(
            "raw-defaults-full-cards",
            egui::vec2(660., 940.),
            move |e, _| {
                let mut m = x100f();
                m.camera_look = Some("Classic Chrome".into());
                let ps = profiles(&m);
                e.core.document.metadata = Some(m);
                e.core.document.profiles = ps.clone();
                e.core
                    .set_raw_defaults(Arc::new(DevelopDefaults::with_presets(
                        RawDefaults {
                            master: DefaultChoice::Adobe,
                            camera_overrides: true,
                            cameras: vec![CameraDefault {
                                camera: "Fujifilm X100F".into(),
                                choice: DefaultChoice::Profile {
                                    name: open::STANDARD.into(),
                                    uuid: None,
                                },
                            }],
                            styles: vec![
                                StyleDefault {
                                    camera: "Fujifilm X100F".into(),
                                    style: "Classic Chrome".into(),
                                    choice: DefaultChoice::Rawmakase,
                                },
                                StyleDefault {
                                    camera: "Fujifilm X100F".into(),
                                    style: "Acros".into(),
                                    choice: DefaultChoice::Profile {
                                        name: "Deleted B&W Look".into(),
                                        uuid: Some("UUID-GONE".into()),
                                    },
                                },
                                StyleDefault {
                                    camera: "NIKON Z f".into(),
                                    style: "Monochrome".into(),
                                    choice: DefaultChoice::Profile {
                                        name: "My Nikon B&W".into(),
                                        uuid: Some("UUID-NIKON-BW".into()),
                                    },
                                },
                            ],
                            lens_profile_corrections: true,
                            remove_chromatic_aberration: true,
                            ..Default::default()
                        },
                        |_| None,
                    )));
                e.measure_raw_defaults();
                seed_profiles(
                    e,
                    "Fujifilm X100F",
                    Some(CameraProfiles {
                        make: "Fujifilm".into(),
                        profiles: ps,
                        groups: Default::default(),
                    }),
                );
            },
            |e, ctx| {
                crate::app::ui::shots::panel(ctx, 640., |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(space::M, space::L);
                    ui.spacing_mut().button_padding = egui::vec2(space::L, space::S);
                    ui.spacing_mut().interact_size.y = crate::app::ui::design::size::FIELD;
                    egui::Frame::new()
                        .inner_margin(egui::Margin {
                            left: 16,
                            right: 16,
                            top: 16,
                            bottom: 16,
                        })
                        .show(ui, |ui| {
                            crate::app::preferences::cards(ui, |ui| e.raw_defaults_block(ui));
                        });
                });
            },
        );
    }
}
