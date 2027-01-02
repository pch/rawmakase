//! Application operations shared by UI, MIDI and the authenticated local API.
//! Adapters translate input; only the Editor executes commands and owns history.
mod collection;
mod mask;
use rawmakase_app::app::shell::commands::parameter;
mod photo_text;
use crate::app::Module;
use rawmakase_app::app::shell::commands::preset;
use rawmakase_app::app::shell::commands::profile;
pub(in crate::app) use rawmakase_app::app::shell::commands::registry;
pub(in crate::app) use rawmakase_app::app::shell::commands::reply;
pub(in crate::app) use rawmakase_app::app::shell::commands::types;
use reply::{
    Capabilities, CropCapabilities, CurveCapabilities, PhotoIdentity, PhotoSummary, State,
};
pub(in crate::app) use reply::{Outcome, Reply};
pub(in crate::app) use types::{
    Action, Command, CropCommand, Error, Operation, PROTOCOL, Param, PhotoTarget, Result, Source,
    Target, Until,
};
#[cfg(test)]
use types::{CurveChannel, PresetTarget, ProfileTarget};
use types::{TURN_PAUSE, TurnScope};

use crate::app::{Editor, develop::state::Tool};
use crate::catalog::{Photo, PhotoId};
use eframe::egui;

impl Editor {
    /// Reconcile at command/frame boundaries as worker results and undo can edit
    /// the recipe outside an interactive gesture. Revisions identify observed recipe states.
    pub(in crate::app) fn sync_command_revision(&mut self) {
        self.core.sync_command_revision();
    }
    pub(in crate::app) fn command_state(&mut self) -> State {
        let develop = self.core.module == Module::Develop && self.core.document.metadata.is_some();
        let output_waits = develop
            .then(|| self.open_photo_unready())
            .flatten()
            .filter(|_| !self.core.document.edit.save_state().is_protected());
        let view = crate::app::shell::commands_core::ViewCommandState {
            mixer_adjust: self.view.mixer_adjust,
            modal: self.command_modal(),
            selected_mask: self.selected_mask(),
            exporting: self.exporting(),
            selection_running: self.selection.running().is_some(),
            output_waits,
        };
        self.core.command_state_core(view)
    }
    /// The photo Develop shows as one it could not open.
    pub(in crate::app) fn open_failed(&self) -> Option<crate::catalog::PhotoId> {
        self.core.open_failed_core()
    }
    pub(in crate::app) fn command_modal(&self) -> bool {
        self.preferences.open
            || self.export_modal()
            || self.modal.is_some()
            || self.view.shortcuts
            || self.report_issue.is_open()
            || self.onboarding.visible
            || self.curve_save_open()
            || self.lut_import_open()
            || self.profile_manager_open()
            || self.folder_sync.is_reviewing()
            || self.file_ops.dialog_open()
            || self.auto_stack_open()
            || self.capture_time_open()
            || self.keyword_dialog_open()
            || self.smart_editor_open()
            || self.collection_dialog_open()
    }
    fn require_presets(&self) -> Result<()> {
        self.core.require_presets_core()
    }
    pub(in crate::app) fn require_develop(&self) -> Result<()> {
        self.core.require_develop_core()
    }
    /// Each command is a complete edit transaction. The reply is built only
    /// afterward, including history and rendering invalidation, on the UI thread.
    #[cfg(test)]
    pub(in crate::app) fn execute_command(
        &mut self,
        command: Command,
        ctx: &egui::Context,
    ) -> Result<Outcome> {
        self.execute_command_from(command, Source::Socket, ctx)
    }
    pub(in crate::app) fn execute_command_from(
        &mut self,
        command: Command,
        source: Source,
        ctx: &egui::Context,
    ) -> Result<Outcome> {
        self.sync_command_revision();
        let Command { operation, target } = command;
        match operation {
            // A wait sent by a device answers at once; the control socket keeps it.
            Operation::State | Operation::Wait(..) => return Ok(Outcome::Empty),
            Operation::Job(id) => {
                return self.core.automation.output_state(id).map(Outcome::Output);
            }
            Operation::Selection(id) => {
                return self.selection.job_state(id).map(Outcome::Selection);
            }
            Operation::Extension(id) => {
                return self
                    .run_extension_command(&id, crate::app::extensions::RunBy::Control)
                    .map(|()| Outcome::Empty);
            }
            Operation::Capabilities => {
                return Ok(Outcome::Capabilities(Capabilities {
                    protocol: PROTOCOL,
                    actions: Action::names()
                        .into_iter()
                        .chain(
                            self.core
                                .keymap
                                .effective()
                                .dynamic()
                                .iter()
                                .map(|d| d.command.id),
                        )
                        .collect(),
                    parameters: parameter::capabilities(),
                    commands: &[
                        "state",
                        "capabilities",
                        "photos",
                        "collections",
                        "create_collection",
                        "add_to_collection",
                        "remove_from_collection",
                        "set_photo_metadata",
                        "presets",
                        "preset",
                        "profiles",
                        "profile",
                        "curve",
                        "crop",
                        "set",
                        "set_parameters",
                        "turn",
                        "action",
                        "open",
                        "search",
                        "module",
                        "photo",
                        "save",
                        "export",
                        "preview",
                        "measure",
                        "job",
                        "create_mask",
                        "add_mask_component",
                        "invert_mask",
                        "delete_mask",
                        "selection",
                        "wait",
                        "build_previews",
                    ],
                    tone_curve: CurveCapabilities {
                        channels: ["rgb", "red", "green", "blue"],
                        point_count: rawmakase_protocol::curve::POINT_COUNT,
                        coordinate_range: [0, 1],
                        maximum: rawmakase_protocol::curve::MAXIMUM,
                        minimum_input_spacing: rawmakase_protocol::curve::MINIMUM_INPUT_SPACING,
                        interpolation: "natural_cubic",
                    },
                    crop: CropCapabilities {
                        format: "[left, top, right, bottom]",
                        coordinate_range: [0, 1],
                        minimum_size: rawmakase_protocol::crop::MINIMUM_SIZE,
                        modes: ["rect", "aspect", "reset"],
                    },
                    target_fields: &["photo_id", "generation", "revision", "mask"],
                    completion: "applied; loaded/exporting/save_state describe asynchronous work",
                    headless: false,
                }));
            }

            Operation::Photos {
                query,
                captured,
                offset,
                limit,
            } => {
                let library = self
                    .core
                    .library
                    .as_ref()
                    .ok_or_else(|| Error::new("no_catalog", "No catalog is open"))?;
                let query = query.to_lowercase();
                let all: Vec<_> = library
                    .session
                    .photos()
                    .iter()
                    .filter(|p| lists_photo(p, &query, captured.as_deref()))
                    .collect();
                let photos = all
                    .iter()
                    .skip(offset)
                    .take(limit)
                    .map(|p| PhotoSummary::from(*p))
                    .collect();
                return Ok(Outcome::Photos {
                    total: all.len(),
                    offset,
                    photos,
                });
            }
            Operation::Collections => {
                let library = self
                    .core
                    .library
                    .as_ref()
                    .ok_or_else(|| Error::new("no_catalog", "No catalog is open"))?;
                return Ok(Outcome::Collections {
                    collections: library.listed_collections(),
                });
            }
            Operation::CreateCollection {
                set,
                name,
                parent,
                photos,
            } => return self.command_create_collection(set, &name, parent, photos),
            Operation::ChangeCollection {
                collection,
                photos,
                add,
            } => return self.command_change_collection(collection, photos, add),
            Operation::PhotoText {
                photo,
                title,
                caption,
                note,
            } => return self.command_photo_text(photo, title, caption, note),
            Operation::BuildPreviews(kind) => {
                if self.core.activity.is_busy() || self.command_modal() {
                    return Err(Error::new(
                        "busy",
                        "Close the dialog or wait for the current operation",
                    ));
                }
                let ids = self.preview_command_scope();
                if ids.is_empty() {
                    return Err(Error::new(
                        "no_selection",
                        "Select photos to build previews of",
                    ));
                }
                let queued = self
                    .build_previews(&ids, kind)
                    .map_err(|e| Error::new("not_queued", e))?;
                self.core
                    .messages
                    .note(crate::app::library::preview_build::queued_message(queued));
                return Ok(Outcome::Previews {
                    queued: queued.queued,
                    skipped: queued.skipped,
                });
            }
            Operation::Presets { group } => {
                self.require_presets()?;
                // The issues are the open photo's, and the Library has none open.
                let develop =
                    self.core.module == Module::Develop && self.core.document.metadata.is_some();
                let issues = if develop {
                    self.core.presets.issues()
                } else {
                    &[]
                };
                return Ok(Outcome::Presets {
                    presets: preset::summaries(
                        &self.core.presets.library.presets,
                        issues,
                        group.as_deref(),
                    ),
                });
            }
            Operation::Profiles { group } => {
                self.require_develop()?;
                let include_matrix = !self
                    .core
                    .document
                    .metadata
                    .as_ref()
                    .is_some_and(crate::camera_data::Metadata::is_rendered);
                let candidates = profile::candidates(
                    &self.core.document.profiles,
                    &self.core.document.profile_groups,
                    include_matrix,
                );
                return Ok(Outcome::Profiles {
                    profiles: profile::summaries(
                        &candidates,
                        self.core.document.edit.recipe().profile.as_ref(),
                        group.as_deref(),
                    ),
                });
            }
            Operation::Measure(options) => {
                let op = Operation::Measure(options);
                self.core.check_command_target_core(&op, &target)?;
                if target.mask.is_some() {
                    return Err(Error::new(
                        "unsupported_scope",
                        "This command does not operate on a mask",
                    ));
                }
                let Operation::Measure(options) = op else {
                    unreachable!()
                };
                self.require_develop()?;
                if self.core.document.edit.save_state().is_protected() {
                    let why = self
                        .core
                        .document
                        .edit
                        .save_state()
                        .message()
                        .unwrap_or("it can't be saved here");
                    return Err(Error::new(
                        "protected",
                        format!("The photo's edit is protected: {why}"),
                    ));
                }
                if let Some(why) = self.open_photo_unready() {
                    return Err(Error::new(
                        "not_ready",
                        format!("The photo is not ready to measure: {why}"),
                    ));
                }
                let opened_from_copy = self.core.document.opened_from_copy();
                if options.full && opened_from_copy {
                    return Err(Error::new(
                        "not_editable",
                        "Full-resolution measurement requires the original photo file; this photo is open from its editable preview",
                    ));
                }
                let photo = self
                    .measure_photo()
                    .ok_or_else(|| Error::new("not_ready", "The photo is not ready to measure"))?;
                let revision = self.core.automation.revision;
                let wake = self.core.wake.clone();
                return self
                    .core
                    .automation
                    .outputs_mut()
                    .start_measure(
                        photo,
                        options,
                        !opened_from_copy,
                        self.core.session.sdr_rendition,
                        self.core.document.load_id(),
                        revision,
                        wake,
                    )
                    .map(Outcome::Output);
            }
            _ => {}
        }
        self.core.check_command_target_core(&operation, &target)?;
        if self.core.activity.is_busy() || self.command_modal() {
            return Err(Error::new(
                "busy",
                "Close the dialog or wait for the current operation",
            ));
        }
        if target.mask.is_some()
            && !matches!(
                operation,
                Operation::Set(..)
                    | Operation::SetParameters(..)
                    | Operation::Adjust(..)
                    | Operation::ControlValue(..)
                    | Operation::AddMaskComponent { .. }
                    | Operation::InvertMask { .. }
                    | Operation::DeleteMask { .. }
            )
        {
            return Err(Error::new(
                "unsupported_scope",
                "This command does not operate on a mask",
            ));
        }
        if let Operation::SetParameters(ref params) = operation {
            self.preflight_parameters(params, &target)?;
        }
        if target.mask.is_none()
            && matches!(
                operation,
                Operation::AddMaskComponent { .. }
                    | Operation::InvertMask { .. }
                    | Operation::DeleteMask { .. }
            )
        {
            return Err(Error::new(
                "target_required",
                "This mask command requires target.mask with generation and revision from state",
            ));
        }
        // Only after read-only commands and target/busy refusals have returned:
        // a remembered crop aspect is an edit of its own before the command runs.
        // An explicit crop command replaces the crop itself, so validate it
        // first before finalizing any active gesture or touching aspect_read.
        let resolved_crop = match operation {
            Operation::Crop(cmd) => Some(self.resolve_crop(cmd)?),
            Operation::CreateMask { .. }
            | Operation::AddMaskComponent { .. }
            | Operation::InvertMask { .. }
            | Operation::DeleteMask { .. } => {
                // Mask commands run their own refusal checks before mutating
                // and call `ensure_aspect_read` only once they commit.
                None
            }
            _ => {
                self.ensure_aspect_read();
                None
            }
        };
        let turn = match operation {
            Operation::Adjust(param, _) | Operation::ControlValue(param, _) => Some(TurnScope(
                source,
                param,
                target.mask,
                self.core.document.load_id(),
                self.view.mixer_adjust.min(2),
            )),
            _ => None,
        };
        let now = self.now();
        let turn_gesture = match turn {
            Some(scope) => {
                if let Some(id) = self.core.automation.continue_turn(now, scope) {
                    Some(id)
                } else {
                    self.end_command_turn();
                    self.finish_gesture();
                    let id = crate::edit_session::GestureId::next();
                    self.core.automation.begin_turn(now, scope, id);
                    Some(id)
                }
            }
            None => {
                self.end_command_turn();
                self.finish_gesture();
                None
            }
        };
        let save = matches!(operation, Operation::Save);
        let result = self.apply_command(operation, &target, turn_gesture, resolved_crop, ctx);
        // If a turn command failed before registering its timed lease, clear
        // the turn state so it never stays stranded without a lease.
        if let Some(id) = turn_gesture
            && !self.core.gestures.contains(id)
        {
            self.core.automation.end_turn();
        }
        self.reconcile_view();
        self.sync_undo();
        if save && result.is_ok() {
            if !self.flush()
                || self.core.document.edit.save_state().needs_save()
                || self.core.document.edit.save_state().is_protected()
            {
                return Err(Error::new("save_failed", "The edit could not be saved"));
            }
            return Ok(Outcome::Saved { saved: true });
        }
        result
    }
    fn resolve_crop(&self, cmd: CropCommand) -> Result<[f32; 4]> {
        self.require_develop()?;
        match cmd {
            CropCommand::Rect(rect) => crate::edit_session::crop::validate_rect(rect)
                .map_err(|e| Error::new("invalid_crop", e)),
            CropCommand::Aspect { aspect, center } => {
                let frame = self
                    .crop_frame()
                    .ok_or_else(|| Error::new("not_ready", "The photo is still loading"))?;
                crate::edit_session::crop::fit_aspect_in_frame(aspect, frame.into(), center)
                    .map_err(|e| Error::new("invalid_crop", e))
            }
            CropCommand::Reset => Ok([0., 0., 1., 1.]),
        }
    }
    fn apply_command(
        &mut self,
        operation: Operation,
        target: &Target,
        turn_gesture: Option<crate::edit_session::GestureId>,
        resolved_crop: Option<[f32; 4]>,
        _ctx: &egui::Context,
    ) -> Result<Outcome> {
        match operation {
            Operation::Set(param, value) => {
                let param = self.for_photo(param, target);
                self.command_parameter(param, Some(value), 0, target, None)?
            }
            Operation::SetParameters(params) => self.command_parameters(&params, target)?,
            Operation::Preset(target) => {
                self.require_develop()?;
                self.require_presets()?;
                let i = preset::find(&self.core.presets.library.presets, &target)?;
                let applied = self
                    .apply_preset(i)
                    .map_err(|e| Error::new("not_applied", format!("{e:#}")))?;
                return Ok(Outcome::Preset { applied });
            }
            Operation::Profile { target, amount } => {
                self.require_develop()?;
                let include_matrix = !self
                    .core
                    .document
                    .metadata
                    .as_ref()
                    .is_some_and(crate::camera_data::Metadata::is_rendered);
                let candidates = profile::candidates(
                    &self.core.document.profiles,
                    &self.core.document.profile_groups,
                    include_matrix,
                );
                let chosen = match target {
                    types::ProfileTarget::Current => {
                        self.core.document.edit.recipe().profile.clone()
                    }
                    other => profile::find(&candidates, &other)?,
                };
                let changed = self
                    .apply_look_with_amount(chosen, amount)
                    .map_err(|msg| Error::new("unsupported_amount", msg))?;
                return Ok(Outcome::Profile {
                    profile: profile::applied(
                        self.core.document.edit.recipe(),
                        self.core.document.metadata.as_ref(),
                        &self.core.document.profile_groups,
                        &candidates,
                        changed,
                    ),
                });
            }
            Operation::Curve(channel, points) => {
                self.require_develop()?;
                let curve = crate::color::curve::ToneCurve {
                    points,
                    ..Default::default()
                };
                curve
                    .validate_extended()
                    .map_err(|e| Error::new("invalid_curve", e.to_string()))?;
                let mut draft = self.core.document.edit.recipe().clone();
                if let Some(step) =
                    crate::app::develop::ops::apply_curve(&mut draft, channel, curve)
                {
                    self.change_edit(Some(step), |r| *r = draft);
                }
            }
            Operation::Crop(_) => {
                let next = resolved_crop.unwrap_or([0., 0., 1., 1.]);
                // A held drag or turn would overwrite the crop from where it started.
                self.view.crop_drag = None;
                self.view.crop_turn = None;
                let crop_tool = self.view.is(Tool::Crop);
                if crop_tool {
                    // Prevent `change_edit`'s `ensure_aspect_read` from pushing an extra
                    // remembered-aspect step ahead of this explicit crop.
                    self.view.aspect_read = true;
                }
                self.change_edit(None, |r| r.crop = next);
                if crop_tool && let Some(frame) = self.crop_frame() {
                    self.view.aspect = if self.view.chosen_aspect == crate::edit_session::crop::FREE
                    {
                        crate::edit_session::crop::FREE
                    } else {
                        crate::edit_session::crop::aspect_shown(next, frame.into())
                    };
                }
            }
            Operation::ControlValue(param, value) => {
                let param = self.for_photo(param, target);
                // A mask with a light of its own takes Temp and Tint over the photo's range.
                let mask_range = target.mask.is_some_and(|m| {
                    let masks = &self.core.document.edit.recipe().masks;
                    !masks
                        .get(m)
                        .is_some_and(|m| param.in_photo_units(&m.adjust))
                });
                self.command_parameter(
                    param,
                    Some(param.control_value(value, mask_range)),
                    0,
                    target,
                    turn_gesture,
                )?;
            }
            Operation::Adjust(param, ticks) => {
                let param = self.for_photo(param, target);
                self.command_parameter(param, None, ticks, target, turn_gesture)?;
            }
            Operation::Action(action) => return self.execute_action(action, target.photo_id),
            Operation::Metadata { edit, advance } => {
                self.command_metadata(edit, target.photo_id, advance)?
            }
            Operation::Open(photo) => return self.command_open(photo),
            Operation::Search(text) => {
                let outcome = self.core.command_search_core(text)?;
                let _ = self.library_host();
                return Ok(outcome);
            }
            Operation::Module(develop) => return self.command_module(develop),
            Operation::Navigate(step) => return self.command_navigate(step),
            Operation::DeviceNavigate(step) => {
                if self.core.module == Module::Develop
                    || self.core.library.as_ref().is_some_and(|l| l.loupe_open())
                {
                    return self.command_navigate(step);
                }
            }
            Operation::Output {
                path,
                fit,
                space,
                quality,
                ppi,
                output_sharpening,
            } => {
                self.require_develop()?;
                // A protected edit isn't what Develop shows, and waiting
                // doesn't clear it.
                if self.core.document.edit.save_state().is_protected() {
                    let why = self
                        .core
                        .document
                        .edit
                        .save_state()
                        .message()
                        .unwrap_or("it can't be saved here");
                    return Err(Error::new(
                        "protected",
                        format!("The photo's edit is protected: {why}"),
                    ));
                }
                // What Export waits for: an edit not final yet would be
                // written as it stands and reported completed.
                if let Some(why) = self.open_photo_unready() {
                    return Err(Error::new(
                        "not_ready",
                        format!("The photo is not ready to export: {why}"),
                    ));
                }
                let photo = self
                    .export_photo()
                    .ok_or_else(|| Error::new("not_ready", "The photo is not ready to export"))?;
                let revision = self.core.automation.revision;
                let wake = self.core.wake.clone();
                let sdr_rendition = self.core.session.sdr_rendition;
                return self
                    .core
                    .automation
                    .outputs_mut()
                    .start(
                        photo,
                        path,
                        fit,
                        space,
                        sdr_rendition,
                        quality,
                        ppi,
                        output_sharpening,
                        self.exports.in_flight(),
                        self.core.document.load_id(),
                        revision,
                        wake,
                    )
                    .map(Outcome::Output);
            }
            Operation::CreateMask { name, source } => {
                return self.command_create_mask(name, source);
            }
            Operation::AddMaskComponent { op, source } => {
                let mask_index = target.mask.ok_or_else(|| {
                    Error::new(
                        "target_required",
                        "add_mask_component requires target.mask with generation and revision",
                    )
                })?;
                return self.command_add_mask_component(mask_index, op, source);
            }
            Operation::InvertMask { component } => {
                let mask_index = target.mask.ok_or_else(|| {
                    Error::new(
                        "target_required",
                        "invert_mask requires target.mask with generation and revision",
                    )
                })?;
                return self.command_invert_mask(mask_index, component);
            }
            Operation::DeleteMask { component } => {
                let mask_index = target.mask.ok_or_else(|| {
                    Error::new(
                        "target_required",
                        "delete_mask requires target.mask with generation and revision",
                    )
                })?;
                return self.command_delete_mask(mask_index, component);
            }
            Operation::Save => {
                self.require_develop()?;
                if self.core.document.edit.save_state().is_protected() {
                    return Err(Error::new(
                        "protected",
                        "This edit is protected from saving",
                    ));
                }
                if self.core.library.is_none()
                    || self.core.document.catalog_photo.is_none()
                    || self.core.document.path.is_none()
                {
                    return Err(Error::new(
                        "no_catalog",
                        "The photo must belong to an open catalog",
                    ));
                }
                // Flush after the transaction has finalized pending recipe changes.
            }
            Operation::State
            | Operation::Capabilities
            | Operation::Photos { .. }
            | Operation::Collections
            | Operation::CreateCollection { .. }
            | Operation::ChangeCollection { .. }
            | Operation::PhotoText { .. }
            | Operation::Presets { .. }
            | Operation::Profiles { .. }
            | Operation::Measure(_)
            | Operation::Job(_)
            | Operation::Selection(_)
            | Operation::Extension(_)
            | Operation::BuildPreviews(_)
            | Operation::Wait(..) => unreachable!(),
        }
        Ok(Outcome::Empty)
    }
    /// `param` as the open photo holds it (see `ParameterId::for_photo`): a JPEG,
    /// PNG or TIFF's Temp and Tint are relative. A mask's are its own.
    fn for_photo(&self, param: Param, target: &Target) -> Param {
        match param {
            Param::Setting(id) if target.mask.is_none() => {
                Param::Setting(id.for_photo(self.core.document.metadata.as_ref()))
            }
            other => other,
        }
    }
    fn command_parameter(
        &mut self,
        param: Param,
        value: Option<f32>,
        ticks: i32,
        target: &Target,
        turn_gesture: Option<crate::edit_session::GestureId>,
    ) -> Result<()> {
        self.require_develop()?;
        let channel = self.view.mixer_adjust.min(2);
        let photo = self.core.document.metadata.clone();
        let mut draft = self.core.document.edit.recipe().clone();
        let step = crate::app::develop::ops::apply_param(
            &mut draft,
            param,
            value,
            ticks,
            target.mask,
            channel,
            photo.as_ref(),
        )
        .map_err(|e| Error::new(e.code(), e.message()))?;
        if let Some(step) = step {
            if let Some(id) = turn_gesture {
                let deadline = self.now() + TURN_PAUSE;
                self.edit_gesture(
                    id,
                    crate::app::develop::gestures::HoldKind::Timed { deadline },
                    Some(step),
                    |r| *r = draft,
                );
            } else {
                self.change_edit(Some(step), |r| *r = draft);
            }
        } else if let Some(id) = turn_gesture {
            // Even when clamped at the slider's end, keep the turn's timed
            // lease alive while the dial continues turning.
            let deadline = self.now() + TURN_PAUSE;
            self.core.hold_timed_gesture(id, deadline);
        }
        Ok(())
    }
    fn preflight_parameters(&self, params: &[(Param, f32)], target: &Target) -> Result<()> {
        self.require_develop()?;
        for &(_, value) in params {
            if !value.is_finite() {
                let err = crate::app::develop::ops::ParamError::InvalidValue;
                return Err(Error::new(err.code(), err.message()));
            }
        }
        if let Some(index) = target.mask {
            if index >= self.core.document.edit.recipe().masks.len() {
                let err = crate::app::develop::ops::ParamError::UnknownMask;
                return Err(Error::new(err.code(), err.message()));
            }
            let default_adjust = crate::model::masks::LocalAdjust::default();
            for &(param, _) in params {
                if param.local_shown(&default_adjust).is_none() {
                    let err = crate::app::develop::ops::ParamError::UnsupportedMaskParameter;
                    return Err(Error::new(err.code(), err.message()));
                }
            }
        }
        Ok(())
    }
    fn command_parameters(&mut self, params: &[(Param, f32)], target: &Target) -> Result<()> {
        if let &[(param, value)] = params {
            let param = self.for_photo(param, target);
            return self.command_parameter(param, Some(value), 0, target, None);
        }
        self.require_develop()?;
        let channel = self.view.mixer_adjust.min(2);
        let photo = self.core.document.metadata.clone();
        let mut draft = self.core.document.edit.recipe().clone();
        let step = crate::app::develop::ops::apply_param_batch(
            &mut draft,
            params,
            target.mask,
            channel,
            "Set Parameters",
            photo.as_ref(),
        )
        .map_err(|e| Error::new(e.code(), e.message()))?;
        if let Some(step) = step {
            self.change_edit(Some(step), |r| *r = draft);
        }
        Ok(())
    }
    /// Sets several of the open photo's settings in one edit and one History
    /// step named `name`, as `set` sets each: an extension's proposal. The
    /// caller has checked the photo is the one the proposal was computed for;
    /// this makes the checks every command makes of the editor.
    pub(in crate::app) fn apply_open_settings(
        &mut self,
        settings: &[(Param, f32)],
        name: &str,
    ) -> Result<()> {
        if self.core.document.metadata.is_none() {
            return Err(Error::new("no_document", "No photo is open"));
        }
        if self.core.activity.is_busy() || self.command_modal() {
            return Err(Error::new(
                "busy",
                "Close the dialog or wait for the current operation",
            ));
        }
        self.end_command_turn();
        self.finish_gesture();
        self.ensure_aspect_read();
        let photo = self.core.document.metadata.clone();
        let mut draft = self.core.document.edit.recipe().clone();
        if let Some(step) = crate::app::develop::ops::apply_param_batch(
            &mut draft,
            settings,
            None,
            0,
            name,
            photo.as_ref(),
        )
        .map_err(|e| Error::new(e.code(), e.message()))?
        {
            self.change_edit(Some(step), |r| *r = draft);
        }
        self.sync_undo();
        Ok(())
    }

    pub(in crate::app) fn execute_action(
        &mut self,
        action: Action,
        photo: Option<PhotoId>,
    ) -> Result<Outcome> {
        use Action::*;
        if let Some(edit) = action.metadata() {
            if self.core.module == Module::Library && photo.is_none() {
                return Err(Error::new(
                    "target_required",
                    "Library metadata actions require an explicit photo_id; use photos to find it",
                ));
            }
            self.command_metadata(edit, photo, false)?;
            return Ok(Outcome::Empty);
        }
        match action {
            Undo | Redo => {
                if !self.command_history(action == Redo) {
                    return Err(Error::new(
                        "history_unavailable",
                        "No history step could be applied",
                    ));
                }
            }
            Library => return self.command_module(false),
            Develop => return self.command_module(true),
            Next => return self.command_navigate(1),
            Previous => return self.command_navigate(-1),
            Panels(change) => {
                if !self.request_panels(change) {
                    return Err(Error::new(
                        "save_failed",
                        self.core.messages.line().to_string(),
                    ));
                }
            }
            Chrome => {
                if !self.toggle_chrome() {
                    return Err(Error::new(
                        "save_failed",
                        self.core.messages.line().to_string(),
                    ));
                }
            }
            Loupe => {
                self.command_module(false)?;
                if let Some(mut library) = self.library_host() {
                    library.open_loupe();
                }
            }
            _ => {
                self.require_develop()?;
                match action {
                    Copy => self
                        .open_copy_dialog(crate::app::develop::settings_transfer::Transfer::Copy),
                    Paste => {
                        if self.core.clipboard.is_none() {
                            return Err(Error::new(
                                "empty_clipboard",
                                "No settings have been copied",
                            ));
                        }
                        self.paste_settings();
                    }
                    PastePrevious => {
                        if self.core.previous_settings.is_none() {
                            return Err(Error::new(
                                "no_previous",
                                "No previous photo settings are available",
                            ));
                        }
                        self.paste_previous();
                    }
                    Sync => {
                        if self.sync_targets().is_empty() {
                            return Err(Error::new(
                                "no_selection",
                                "Select destination photos to synchronize",
                            ));
                        }
                        self.open_sync_scope();
                    }
                    Reset => self.reset_settings(),
                    AutoTone | AutoWhiteBalance => {
                        if self.core.document.auto.is_running() {
                            return Err(Error::new(
                                "busy",
                                "An automatic adjustment is already running",
                            ));
                        }
                        let kind = if action == AutoTone {
                            crate::app::worker::AutoKind::Settings
                        } else {
                            crate::app::worker::AutoKind::WhiteBalance
                        };
                        self.start_auto(kind);
                    }
                    CurveLinear | CurveMedium | CurveStrong => {
                        use crate::presets::curves::BuiltinCurve;
                        let curve = match action {
                            CurveLinear => BuiltinCurve::Linear,
                            CurveMedium => BuiltinCurve::MediumContrast,
                            _ => BuiltinCurve::StrongContrast,
                        };
                        self.choose_point_curve(
                            crate::app::develop::panels::curve_menu::CurveChoice::Builtin(
                                crate::app::develop::panels::curve_menu::CurveTarget::Global,
                                curve,
                            ),
                        );
                    }
                    ExportDialog => self.open_export_dialog(),
                    ExportPrevious => self.export_with_previous(),
                    ToggleMono => self.toggle_treatment(),
                    Treatment(bw) => self.set_treatment(if bw {
                        crate::model::recipe::Treatment::BlackWhite
                    } else {
                        crate::model::recipe::Treatment::Color
                    }),
                    Compare => self.set_compare(
                        self.view
                            .compare
                            .toggled(crate::app::develop::before_after::Compare::BeforeOnly),
                    ),
                    CameraThumbnail => self.toggle_camera_thumbnail(),
                    Clipping => self.view.toggle_clipping_both(),
                    Zoom => self.toggle_zoom(),
                    Fit => self.set_zoom(0.),
                    Crop => self.view.toggle(Tool::Crop),
                    Remove => self.view.toggle(Tool::Remove),
                    WhiteBalance => self.view.toggle(Tool::WhiteBalance),
                    Mask => self.toggle_masking(),
                    Mixer(c) => {
                        self.view.mixer_adjust = c;
                        self.view.mixer_color = false;
                    }
                    _ => unreachable!(),
                }
            }
        }
        Ok(Outcome::Empty)
    }
    pub(in crate::app) fn command_metadata(
        &mut self,
        edit: crate::app::library::photo_metadata::Edit,
        photo: Option<PhotoId>,
        advance: bool,
    ) -> Result<()> {
        let (id, next) = match self
            .core
            .command_metadata_core(edit.clone(), photo, advance)?
        {
            crate::app::shell::commands_core::CoreMetadataOutcome::Applied { target, next } => {
                let _ = self.library_host();
                (target, next)
            }
            crate::app::shell::commands_core::CoreMetadataOutcome::NeedsFrontend => {
                let mut messages = {
                    let mut library = self
                        .library_host()
                        .ok_or_else(|| Error::new("no_catalog", "No catalog is open"))?;
                    library
                        .edit_shown(edit, advance)
                        .map_err(|e| Error::new("save_failed", e.to_string()))?;
                    std::mem::take(&mut library.messages)
                };
                self.core.messages.absorb(&mut messages);
                (None, None)
            }
        };
        self.sync_undo();
        // The Library shows the photo made active itself; Develop follows it
        // when the edit advanced or the filter hid the photo open.
        let next = next.filter(|_| advance || self.core.module == Module::Develop);
        if let Some(next) = next {
            self.develop_catalog_photo(next);
            if self.core.document.catalog_photo != Some(next)
                && let (Some(library), Some(id)) = (&mut self.core.library, id)
            {
                library.make_active(id);
            }
        }
        Ok(())
    }
    fn command_module(&mut self, develop: bool) -> Result<Outcome> {
        if develop {
            if self.core.module == Module::Develop {
                return Ok(Outcome::Empty);
            }
            let id = self
                .core
                .library
                .as_mut()
                .and_then(|l| l.selected_or_first())
                .ok_or_else(|| Error::new("no_document", "Select a photo first"))?;
            self.command_open(PhotoTarget::Id(id))
        } else {
            if self.core.library.is_none() {
                return Err(Error::new("no_catalog", "No catalog is open"));
            }
            if !self.flush_for_navigation() {
                return Err(Error::new("save_failed", "The edit could not be saved"));
            }
            self.core.module = Module::Library;
            if let Some(mut library) = self.library_host() {
                library.show_grid();
            }
            Ok(Outcome::Empty)
        }
    }
    fn command_navigate(&mut self, step: i32) -> Result<Outcome> {
        if self.core.module == Module::Library {
            return self.core.command_navigate_library_core(step);
        }
        if self.core.library.is_none() {
            return Err(Error::new("no_catalog", "No catalog is open"));
        }
        let next = self
            .core
            .document
            .catalog_photo
            .and_then(|id| self.command_develop_step(id, step))
            .ok_or_else(|| Error::new("end_of_list", "No next photo in this direction"))?;
        self.command_open(PhotoTarget::Id(next))
    }
    /// Synchronous variant of [`Self::develop_step`] for the control-protocol
    /// RPC, matching [`Self::command_open`]'s synchronous refusal check.
    fn command_develop_step(&self, id: PhotoId, step: i32) -> Option<PhotoId> {
        let library = self.core.library.as_ref()?;
        let first = library.navigate(id, step)?;
        let mut at = first;
        loop {
            let photo = library.photo(at)?;
            let online = photo.path.is_file();
            if at == id
                || ((online || library.editable_preview(at).is_some())
                    && library.develop_from(photo, online).is_ok())
            {
                return Some(at);
            }
            match library.navigate(at, step) {
                Some(next) if next != at => at = next,
                _ => return Some(first),
            }
        }
    }
    fn command_open(&mut self, target: PhotoTarget) -> Result<Outcome> {
        let id = self.core.resolve_photo_target(target)?;
        let library = self
            .core
            .library
            .as_ref()
            .ok_or_else(|| Error::new("no_catalog", "No catalog is open"))?;
        let photo = library
            .photo(id)
            .cloned()
            .ok_or_else(|| Error::new("not_found", "No photo has this ID"))?;
        let exists = photo.path.is_file();
        if let Some(refusal) = crate::app::library::develop_refusal(&photo, exists) {
            return Err(Error::new("not_editable", refusal.detail()));
        }
        if let Some(library) = &mut self.core.library {
            if exists {
                library.found(&photo.path);
            }
            library.record_refusal(&photo, true, None);
        }
        if !self.flush_for_navigation() {
            return Err(Error::new("save_failed", "The edit could not be saved"));
        }
        self.develop_catalog_photo(id);
        if self.core.module == Module::Library || self.core.document.catalog_photo != Some(id) {
            return Err(Error::new(
                "open_failed",
                "The requested photo could not be opened",
            ));
        }
        // `command_open` already passed its synchronous preflight check and
        // told the automation client that `id` is opening in Develop: if the
        // file vanishes before decode finishes, keep the refusal on `document.failed`
        // rather than rolling back away from `id`.
        self.open_rollback = None;
        self.pending_step = None;
        if let Some(library) = &mut self.core.library {
            library.reveal(id);
        }
        Ok(Outcome::Opened {
            opened: PhotoIdentity::from(&photo),
        })
    }
}

/// Whether `photos` lists `p`: its file name holds `query` (in lower case)
/// and its capture time begins with `captured`, a day, month or year
/// (`2026-09-25`). A photo with no capture time matches no date.
fn lists_photo(p: &Photo, query: &str, captured: Option<&str>) -> bool {
    (query.is_empty() || p.filename.to_lowercase().contains(query))
        && captured.is_none_or(|day| p.captured.starts_with(day))
}

#[cfg(test)]
mod tests;
