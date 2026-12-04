//! Application operations shared by UI, MIDI and the authenticated local API.
//! Adapters translate input; only the Editor executes commands and owns history.
mod collection;
use rawmakase_app::app::shell::commands::parameter;
mod photo_text;
use crate::app::Module;
use rawmakase_app::app::shell::commands::preset;
pub(in crate::app) use rawmakase_app::app::shell::commands::registry;
pub(in crate::app) use rawmakase_app::app::shell::commands::reply;
pub(in crate::app) use rawmakase_app::app::shell::commands::types;
use reply::{Capabilities, CurveCapabilities, PhotoIdentity, PhotoSummary, State};
pub(in crate::app) use reply::{Outcome, Reply};
pub(in crate::app) use types::{
    Action, Command, Error, Operation, PROTOCOL, Param, PhotoTarget, Result, Source, Target, Until,
};
#[cfg(test)]
use types::{CurveChannel, PresetTarget};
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
    fn check_target(&self, target: &Target) -> Result<()> {
        self.core.check_target_core(target)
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
                        "curve",
                        "set",
                        "turn",
                        "action",
                        "open",
                        "search",
                        "module",
                        "photo",
                        "save",
                        "export",
                        "preview",
                        "job",
                        "wait",
                        "build_previews",
                    ],
                    tone_curve: CurveCapabilities {
                        channels: ["rgb", "red", "green", "blue"],
                        point_count: rawmakase_protocol::curve::POINT_COUNT,
                        coordinate_range: [0, 1],
                        minimum_input_spacing: rawmakase_protocol::curve::MINIMUM_INPUT_SPACING,
                        interpolation: "natural_cubic",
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
            _ => {}
        }
        let library_metadata = self.core.module == Module::Library
            && matches!(operation, Operation::Action(a) if a.metadata().is_some());
        let mut checked = target.clone();
        if library_metadata && let Some(id) = target.photo_id {
            if !self
                .core
                .library
                .as_ref()
                .is_some_and(|l| l.photo(id).is_some())
            {
                return Err(Error::new("not_found", "No catalog photo has this ID"));
            }
            checked.photo_id = None;
        }
        self.check_target(&checked)?;
        if self.core.activity.is_busy() || self.command_modal() {
            return Err(Error::new(
                "busy",
                "Close the dialog or wait for the current operation",
            ));
        }
        if target.mask.is_some()
            && !matches!(
                operation,
                Operation::Set(..) | Operation::Adjust(..) | Operation::ControlValue(..)
            )
        {
            return Err(Error::new(
                "unsupported_scope",
                "This command does not operate on a mask",
            ));
        }
        // Only after read-only commands and target/busy refusals have returned:
        // a remembered crop aspect is an edit of its own before the command runs.
        self.ensure_aspect_read();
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
        let result = self.apply_command(operation, &target, turn_gesture, ctx);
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
    fn apply_command(
        &mut self,
        operation: Operation,
        target: &Target,
        turn_gesture: Option<crate::edit_session::GestureId>,
        _ctx: &egui::Context,
    ) -> Result<Outcome> {
        match operation {
            Operation::Set(param, value) => {
                let param = self.for_photo(param, target);
                self.command_parameter(param, Some(value), 0, target, None)?
            }
            Operation::Preset(target) => {
                self.require_develop()?;
                self.require_presets()?;
                let i = preset::find(&self.core.presets.library.presets, &target)?;
                let applied = self
                    .apply_preset(i)
                    .map_err(|e| Error::new("not_applied", format!("{e:#}")))?;
                return Ok(Outcome::Preset { applied });
            }
            Operation::Curve(channel, points) => {
                self.require_develop()?;
                let curve = crate::color::curve::ToneCurve {
                    points,
                    ..Default::default()
                };
                curve
                    .validate()
                    .map_err(|e| Error::new("invalid_curve", e.to_string()))?;
                let mut draft = self.core.document.edit.recipe().clone();
                if let Some(step) =
                    crate::app::develop::ops::apply_curve(&mut draft, channel, curve)
                {
                    self.change_edit(Some(step), |r| *r = draft);
                }
            }
            Operation::ControlValue(param, value) => {
                let param = self.for_photo(param, target);
                self.command_parameter(
                    param,
                    Some(param.control_value(value, target.mask.is_some())),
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
                let mut library = self
                    .library_host()
                    .ok_or_else(|| Error::new("no_catalog", "No catalog is open"))?;
                let mut layout = library.layout();
                layout.query = text.clone();
                layout.filters_off = false;
                library.apply_layout(&layout);
                return Ok(Outcome::Search { query: text });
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
                max_edge,
                space,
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
                return self
                    .core
                    .automation
                    .outputs_mut()
                    .start(
                        photo,
                        path,
                        max_edge,
                        space,
                        self.exports.in_flight(),
                        self.core.document.load_id(),
                        revision,
                        wake,
                    )
                    .map(Outcome::Output);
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
            | Operation::Job(_)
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
        if let Some(step) =
            crate::app::develop::ops::apply_param_batch(&mut draft, settings, name, photo.as_ref())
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
                        self.open_copy_dialog(
                            crate::app::develop::settings_transfer::Transfer::Sync,
                        );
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
                            crate::app::develop::panels::curve_menu::CurveChoice::Builtin(curve),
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
                    Clipping => self.view.clipping.toggle_both(),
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
        let is_library = self.core.module == Module::Library;
        let id = photo.or(if is_library {
            None
        } else {
            self.core.document.catalog_photo
        });
        let (next, mut messages) = {
            let mut library = self
                .library_host()
                .ok_or_else(|| Error::new("no_catalog", "No catalog is open"))?;
            let next = if let Some(id) = id {
                library.edit_metadata(id, edit, advance)
            } else if is_library {
                library.edit_shown(edit, advance).map(|_| None)
            } else {
                return Err(Error::new("no_document", "No catalog photo is open"));
            };
            let next = next.map_err(|e| Error::new("save_failed", e.to_string()))?;
            (next, std::mem::take(&mut library.messages))
        };
        self.core.messages.absorb(&mut messages);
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
            if !self.flush() {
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
        let library = self
            .core
            .library
            .as_ref()
            .ok_or_else(|| Error::new("no_catalog", "No catalog is open"))?;
        let current = if self.core.module == Module::Library {
            library.selected()
        } else {
            self.core.document.catalog_photo
        };
        let next = current
            .and_then(|id| {
                if self.core.module == Module::Library {
                    library.navigate(id, step)
                } else {
                    self.develop_step(id, step)
                }
            })
            .ok_or_else(|| Error::new("end_of_list", "No next photo in this direction"))?;
        if self.core.module == Module::Library {
            self.core
                .library
                .as_mut()
                .expect("checked above")
                .make_active(next);
            return Ok(Outcome::Empty);
        }
        self.command_open(PhotoTarget::Id(next))
    }
    fn command_open(&mut self, target: PhotoTarget) -> Result<Outcome> {
        let library = self
            .core
            .library
            .as_ref()
            .ok_or_else(|| Error::new("no_catalog", "No catalog is open"))?;
        let id = match target {
            PhotoTarget::Id(id) => id,
            PhotoTarget::Name(name) => match find_photos(library.session.photos(), &name)[..] {
                [] => return Err(Error::new("not_found", "No photo matches this name")),
                [photo] => photo.id,
                ref many => {
                    return Err(Error::new(
                        "ambiguous",
                        format!("{} photos match; use a catalog ID", many.len()),
                    ));
                }
            },
        };
        let photo = library
            .photo(id)
            .cloned()
            .ok_or_else(|| Error::new("not_found", "No photo has this ID"))?;
        if let Some(refusal) = crate::app::library::develop_refusal(&photo, photo.path.is_file()) {
            return Err(Error::new("not_editable", refusal.detail()));
        }
        if !self.flush() {
            return Err(Error::new("save_failed", "The edit could not be saved"));
        }
        self.develop_catalog_photo(id);
        if self.core.module == Module::Library || self.core.document.catalog_photo != Some(id) {
            return Err(Error::new(
                "open_failed",
                "The requested photo could not be opened",
            ));
        }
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

/// The photos a name stands for: the filename or the path, in any case, with or
/// without the extension; else the ones whose name contains it. A master wins
/// over its virtual copies, which share its filename.
fn find_photos<'a>(photos: &'a [Photo], name: &str) -> Vec<&'a Photo> {
    let wanted = name.trim().to_lowercase();
    let by_path = wanted.contains(['/', '\\']);
    let text = |p: &Photo| {
        if by_path {
            p.path.to_string_lossy().to_lowercase()
        } else {
            p.filename.to_lowercase()
        }
    };
    let stem = |p: &Photo| {
        std::path::Path::new(&text(p))
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
    };
    let pick = |matching: &dyn Fn(&Photo) -> bool| -> Vec<&'a Photo> {
        let all: Vec<&Photo> = photos.iter().filter(|p| matching(p)).collect();
        let masters: Vec<&Photo> = all.iter().copied().filter(|p| p.master.is_none()).collect();
        if masters.is_empty() { all } else { masters }
    };
    if wanted.is_empty() {
        return Vec::new();
    }
    let exact = pick(&|p| text(p) == wanted || (!by_path && stem(p).as_deref() == Some(&wanted)));
    if exact.is_empty() {
        pick(&|p| text(p).contains(&wanted))
    } else {
        exact
    }
}

#[cfg(test)]
mod tests;
