//! The editor's side of extensions: polling the host each frame and
//! answering the programs' reads and proposals, running commands, telling
//! programs what changed, and the file dialogs and background work of
//! Preferences > Extensions.
pub(crate) use super::types::{Done, PathTarget};
use super::{Answer, Call, Host, Outcome, RunBy};
use crate::app::Editor;
use crate::app::worker::Event;
use crate::catalog::PhotoId;
use rawmakase_extensions::protocol::manifest::{AppliesTo, Input};
use rawmakase_extensions::protocol::method::{
    ActionSupport, AppEvent, Empty, Level, PhotoOpened, ProgramRequest,
};
use rawmakase_extensions::protocol::viewer::ViewerInput;
use rawmakase_extensions::protocol::{ErrorCode, RemoteError};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// A reply's value.
fn value<T: serde::Serialize>(v: Result<T, RemoteError>) -> Result<Value, RemoteError> {
    v.map(|v| serde_json::to_value(v).expect("a reply is JSON"))
}

impl Editor {
    /// Starts the extension host on the user's data folder, with the key map
    /// taking up the enabled extensions' commands. Only `Editor::new` calls
    /// it: a test editor's host stays inert.
    pub(in crate::app) fn start_extensions(&mut self, _ctx: &eframe::egui::Context) {
        self.core.extensions = Host::start(&crate::environment::data_dir(), self.core.wake.clone());
        self.sync_extension_commands();
        for error in self.core.extensions.take_errors() {
            self.core.messages.warn(format!("Extensions: {error}"));
        }
    }

    /// Makes the key map's extension commands the enabled extensions'.
    pub(in crate::app) fn sync_extension_commands(&mut self) {
        if self.core.extensions_told.commands != self.core.extensions.revision() {
            self.core.extensions_told.commands = self.core.extensions.revision();
            self.core
                .keymap
                .set_dynamic(self.core.extensions.commands());
        }
    }

    /// One frame's work of the extension host: what programs sent, their
    /// requests answered, and the editor's changes told to them.
    #[allow(dead_code)]
    pub(in crate::app) fn extensions_frame(&mut self, _ctx: &eframe::egui::Context) {
        self.extensions_frame_at(Instant::now());
    }

    /// [`Self::extensions_frame`] evaluated at `now`, recording any next poll
    /// deadline into the editor's schedule accumulator.
    pub(in crate::app) fn extensions_frame_at(&mut self, now: Instant) {
        if let Some(batch_masks) = &mut self.batch_masks {
            batch_masks.poll(&mut self.core.extensions);
        }
        let lost = self.core.extensions.take_lost_deliveries();
        self.extension_outcomes(lost);
        if !self.core.extensions.active() {
            return;
        }
        let (outcomes, next) = self.extensions_poll(now);
        self.extension_outcomes(outcomes);
        if let Some(next) = next {
            self.schedule_at(next);
        }
    }

    /// The host's poll as of `now`, with the editor answering its programs'
    /// requests; what came of it, and when to poll next.
    pub(in crate::app) fn extensions_poll(
        &mut self,
        now: Instant,
    ) -> (Vec<Outcome>, Option<Instant>) {
        self.tell_extensions();
        for (extension, ticket) in self.selection.take_withdrawn() {
            self.core.extensions.cancel_mask(&extension, ticket);
        }
        for (extension, ticket) in self.ai_remove.take_withdrawn() {
            self.core.extensions.cancel_retouch(&extension, ticket);
        }
        // The host answers through the editor, which then can't reach it: it
        // is taken out for the poll, and an inert one stands in. Keep the shared
        // filter host handle attached so any synchronous query during `poll`
        // (such as automation exports or preview scheduling) still sees compiled
        // filters.
        let mut host = std::mem::take(&mut self.core.extensions);
        self.core.extensions.filters = host.filters.clone();
        let mut outcomes = Vec::new();
        let next = host.poll(now, &mut |call| self.answer_extension(call), &mut outcomes);
        // Deliveries a program's end cut off during the poll end in it too,
        // not on a later frame that may not come soon.
        outcomes.extend(host.take_lost_deliveries());
        self.core.extensions = host;
        self.sync_extension_commands();
        self.end_device_gesture();
        (outcomes, next)
    }

    /// Ends the gesture in progress when the device that sent it is gone:
    /// disconnected, removed, its program ended or its extension disabled.
    /// Its next input, from a new connection or start, is a gesture of its
    /// own anyway; this keeps nothing joining the old one meanwhile.
    fn end_device_gesture(&mut self) {
        if let Some(crate::app::shell::commands::Source::Device {
            session,
            device,
            epoch,
        }) = self.core.automation.turn_source()
            && !self.core.extensions.device_current(session, device, epoch)
        {
            self.end_command_turn();
            self.finish_gesture();
        }
    }

    /// Says what came of commands, and the programs' notifications.
    pub(in crate::app) fn extension_outcomes(&mut self, outcomes: Vec<Outcome>) {
        for outcome in outcomes {
            match outcome {
                Outcome::Message { level, text } => match level {
                    Level::Info => self.core.messages.note(text),
                    Level::Warning => self.core.messages.warn(text),
                    Level::Error => self.core.messages.fail(text),
                },
                Outcome::Command { title, result, .. } => match result {
                    Ok(_) => self.core.messages.note(format!("{title}: done")),
                    Err(e) if e.code == ErrorCode::Cancelled || e.code == ErrorCode::Disabled => {
                        self.core.messages.note(format!("{title}: stopped"));
                    }
                    Err(e) => self.core.messages.fail(format!("{title}: {e}")),
                },
                Outcome::Mask {
                    extension,
                    ticket,
                    result,
                    buffers,
                } => {
                    let unhandled = match &mut self.batch_masks {
                        Some(batch) => batch.answer(&extension, ticket, result, buffers),
                        None => Some((result, buffers)),
                    };
                    if let Some((result, buffers)) = unhandled {
                        self.mask_answered(&extension, ticket, result, buffers);
                    }
                }
                Outcome::MaskSetup {
                    extension,
                    generator,
                    result,
                } => self.mask_setup_done(&extension, &generator, result),
                Outcome::Retouch {
                    extension,
                    ticket,
                    result,
                    buffers,
                } => self.retouch_answered(&extension, ticket, result, buffers),
                Outcome::Delivery {
                    delivery,
                    step,
                    result,
                } => self.delivery_answered(&delivery, step, result),
            }
        }
        self.check_mask_requests();
        self.check_ai_remove();
    }

    /// Tells programs what changed since the last frame: the selection, the
    /// photo open in Develop, the catalog closing or being read again, and
    /// sources' scopes following the catalog open.
    fn tell_extensions(&mut self) {
        let catalog = self.core.library.as_ref().map(|l| {
            let crate::catalog::CatalogLocation::File(path) = l.session.catalog().location();
            (path.clone(), l.session.generation())
        });
        if catalog != self.core.extensions_told.catalog {
            if self.core.extensions_told.catalog.is_some() {
                self.core
                    .extensions
                    .broadcast(&AppEvent::CatalogClosed(Empty {}));
            }
            self.core.extensions_told.catalog = catalog;
        }
        // After `catalog-closed`, so a program hears the catalog close before
        // its sources' scopes of it stop.
        let open = self
            .core
            .library
            .as_ref()
            .map(|l| super::sources::OpenCatalog::of(l.session.catalog().location()));
        self.core.extensions.set_catalog(open);
        let selection = self
            .core
            .library
            .as_ref()
            .map(|l| l.selected_photos())
            .unwrap_or_default();
        if selection != self.core.extensions_told.selection {
            self.core.extensions_told.selection = selection;
            self.core
                .extensions
                .broadcast(&AppEvent::SelectionChanged(Empty {}));
        }
        let photo = self.core.document.catalog_photo;
        if photo != self.core.extensions_told.photo {
            self.core.extensions_told.photo = photo;
            self.core
                .extensions
                .broadcast(&AppEvent::PhotoOpened(PhotoOpened {
                    photo: photo.map(|p| p.0),
                }));
        }
    }

    /// Answers a program's read or admitted proposal; a proposal for photos
    /// not open is answered when its worker finishes.
    fn answer_extension(&mut self, call: Call) -> Answer {
        // A read of photos not open opens their files: on a worker, answered
        // when it finishes.
        if let Some(ids) = self.read_ids(&call.request) {
            return match self.begin_read(&ids) {
                Err(err) => Answer::Now(Err(err)),
                Ok(reading) if !reading.needs_worker() => {
                    Answer::Now(value(reading.finish(None, &AtomicBool::new(false))))
                }
                Ok(reading) => {
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.start_read(call.ticket, reading, cancel.clone());
                    Answer::Reading(cancel)
                }
            };
        }
        let Call {
            request,
            title,
            ticket,
            deadline,
            devices,
        } = call;
        match request {
            ProgramRequest::ProposeSettings(proposal) => {
                match self.propose(proposal, &title, ticket, deadline) {
                    Ok(super::targets::Proposing::Done(proposed)) => {
                        Answer::Now(Ok(serde_json::to_value(proposed).expect("a reply is JSON")))
                    }
                    Ok(super::targets::Proposing::Started(cancel)) => Answer::Later(cancel),
                    Err(err) => Answer::Now(Err(err)),
                }
            }
            ProgramRequest::SourceReport(report) => self.add_reported(report, title, ticket),
            ProgramRequest::AdapterOperate(operate) => Answer::Now(match devices {
                None => Err(RemoteError::new(
                    ErrorCode::InvalidRequest,
                    "no devices for this request",
                )),
                Some((session, devices)) => self
                    .device_operations(&devices, session, operate, &title)
                    .map(|v| serde_json::to_value(v).expect("a reply is JSON")),
            }),
            request => Answer::Now(self.answer_read(request)),
        }
    }

    /// The photos a read of them asks for, in order; none for any other
    /// request.
    fn read_ids(&self, request: &ProgramRequest) -> Option<Vec<PhotoId>> {
        match request {
            ProgramRequest::ReadSelection(_) => Some(self.selection_ids()),
            ProgramRequest::ReadOpenPhoto(_) => {
                Some(self.core.document.catalog_photo.into_iter().collect())
            }
            ProgramRequest::ReadPhotos(read) => {
                Some(read.ids.iter().copied().map(PhotoId).collect())
            }
            _ => None,
        }
    }

    /// Answers a program's request for the control layer's capabilities, or
    /// whether it runs an action.
    fn answer_read(&mut self, request: ProgramRequest) -> Result<Value, RemoteError> {
        match request {
            ProgramRequest::ReadCapabilities(_) => {
                let command = crate::app::shell::commands::Command::new(
                    crate::app::shell::commands::Operation::Capabilities,
                );
                let ctx = self.context.clone();
                self.execute_command_from(
                    command,
                    crate::app::shell::commands::Source::Socket,
                    &ctx,
                )
                .map(|outcome| serde_json::to_value(outcome).expect("capabilities are JSON"))
                .map_err(|e| RemoteError::new(ErrorCode::Other(e.code.into()), e.message))
            }
            ProgramRequest::ReadAction(read) => value(Ok(ActionSupport {
                supported: crate::app::shell::automation::action_supported(&read.spec),
            })),
            _ => Err(RemoteError::new(
                ErrorCode::UnknownMethod,
                "the host answers this request itself",
            )),
        }
    }

    /// Runs `id`, an enabled extension's command (`<extension>/<command>`).
    /// One that takes no viewer input is sent at once
    /// ([`Editor::send_extension_command`]); one that does first collects it
    /// on the photo open in Develop ([`Editor::begin_command_input`]), and is
    /// sent from there. What it applies to must be there either way.
    pub(in crate::app) fn run_extension_command(
        &mut self,
        id: &str,
        by: RunBy,
    ) -> crate::app::shell::commands::Result<()> {
        use crate::app::shell::commands::Error;
        let unknown = || Error::new("unknown_action", format!("No enabled extension has {id}"));
        if self.core.keymap.effective().command(id).is_none() {
            return Err(unknown());
        }
        let (extension, command) = id.split_once('/').ok_or_else(unknown)?;
        let (applies, input) = self.command_needs(extension, command).ok_or_else(unknown)?;
        if let Some(why) = super::command_input::unsupported(input) {
            return Err(Error::new("unsupported", why));
        }
        if input == Input::None {
            return self.send_extension_command(extension, command, None, by);
        }
        self.core
            .extensions
            .ready(extension)
            .map_err(|why| Error::new("extension", why))?;
        self.target_ids(applies)?;
        self.begin_command_input(extension, command, input, by)
    }

    /// What command `command` of extension `extension` applies to, and the
    /// viewer input it takes.
    fn command_needs(&self, extension: &str, command: &str) -> Option<(AppliesTo, Input)> {
        self.core
            .extensions
            .get(extension)
            .and_then(|e| e.manifest.commands.iter().find(|c| c.id == command))
            .map(|c| (c.applies_to, c.input))
    }

    /// The photos a command that applies to `applies` acts on now: none for
    /// `none`, or why they aren't there.
    fn target_ids(
        &self,
        applies: AppliesTo,
    ) -> crate::app::shell::commands::Result<Option<Vec<PhotoId>>> {
        use crate::app::shell::commands::Error;
        Ok(match applies {
            AppliesTo::None => None,
            AppliesTo::Photo => {
                if self.core.document.catalog_photo.is_none() {
                    return Err(Error::new("no_document", "Open a photo in Develop first"));
                }
                Some(self.core.document.catalog_photo.into_iter().collect())
            }
            AppliesTo::Selection => {
                let ids = self.selection_ids();
                if ids.is_empty() {
                    return Err(Error::new("no_selection", "Select photos first"));
                }
                Some(ids)
            }
        })
    }

    /// Sends command `command` of extension `extension` with `input`, on
    /// what its manifest says it applies to, read now: the target and the
    /// input are one job's inputs, captured together. Photos not open are
    /// read on a worker, and the command is sent once they are
    /// ([`Host::finish_read`]); until then it is running, and Stop or
    /// disabling the extension cancels it.
    pub(in crate::app) fn send_extension_command(
        &mut self,
        extension: &str,
        command: &str,
        input: Option<ViewerInput>,
        by: RunBy,
    ) -> crate::app::shell::commands::Result<()> {
        use crate::app::shell::commands::Error;
        let fail = |e: RemoteError| Error::new("not_ready", e.message);
        let (applies, _) = self.command_needs(extension, command).ok_or_else(|| {
            Error::new(
                "unknown_action",
                format!("No enabled extension has {extension}/{command}"),
            )
        })?;
        let target = match self.target_ids(applies)? {
            None => None,
            Some(ids) => {
                let reading = self.begin_read(&ids).map_err(fail)?;
                if reading.needs_worker() {
                    let cancel = self
                        .core
                        .extensions
                        .read_for_command(extension, command, input, by)
                        .map_err(|why| Error::new("extension", why))?;
                    self.start_read(cancel.0, reading, cancel.1);
                    return Ok(());
                }
                Some(
                    reading
                        .finish(None, &AtomicBool::new(false))
                        .map_err(fail)?,
                )
            }
        };
        self.core
            .extensions
            .run_command(extension, command, target, input, by)
            .map_err(|why| Error::new("extension", why))
    }

    /// Runs the extensions' commands whose keys were pressed this frame.
    pub(in crate::app) fn extension_keys(&mut self, ctx: &eframe::egui::Context) {
        let map = self.core.keymap.effective();
        let keys = crate::app::shell::frame_keys::FrameKeys::of(ctx);
        for dynamic in map.dynamic() {
            if keys.take(&dynamic.binding).is_some()
                && let Err(e) = self.run_extension_command(dynamic.command.id, RunBy::Key)
            {
                self.core
                    .messages
                    .fail(format!("{}: {}", dynamic.command.title, e.message));
            }
        }
    }

    /// Opens a file dialog for `target`, off the UI thread.
    pub(in crate::app) fn extension_dialog(&mut self, target: PathTarget) {
        if !self.core.activity.begin_dialog() {
            return;
        }
        use crate::app::shell::host::{FileFilter, HostRequest};
        let request = match &target {
            PathTarget::Package => HostRequest::PickFile {
                title: None,
                directory: None,
                filters: vec![FileFilter::new("RAWmakase extension", &["rmext"])],
                multiple: false,
            },
            PathTarget::Folder
            | PathTarget::Setting { folder: true, .. }
            | PathTarget::Control { folder: true, .. } => HostRequest::PickFolder {
                title: None,
                directory: None,
            },
            PathTarget::Control { extensions, .. } if !extensions.is_empty() => {
                HostRequest::PickFile {
                    title: None,
                    directory: None,
                    filters: vec![FileFilter::new("Files", extensions)],
                    multiple: false,
                }
            }
            PathTarget::Setting { .. } | PathTarget::Control { .. } => HostRequest::PickFile {
                title: None,
                directory: None,
                filters: Vec::new(),
                multiple: false,
            },
        };
        self.request_file_dialog(
            request,
            crate::app::shell::dialogs::DialogPurpose::Extension(target),
        );
    }

    /// Runs `work` for Preferences > Extensions on a thread of its own; a
    /// panic reports as a failure, so the page never stays busy.
    pub(in crate::app) fn extension_work(
        &mut self,
        work: impl FnOnce() -> Done + Send + 'static,
        failed: impl FnOnce(String) -> Done + Send + 'static,
    ) {
        self.extension_page.busy = true;
        self.spawn_extension_task(work, failed);
    }

    /// Runs `work` on a background thread reporting [`Event::Extensions`]
    /// without marking install/update actions busy.
    pub(in crate::app) fn spawn_extension_task(
        &mut self,
        work: impl FnOnce() -> Done + Send + 'static,
        failed: impl FnOnce(String) -> Done + Send + 'static,
    ) {
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let _ = tx.send(Event::Extensions(Box::new(work())));
            },
            move |tx, why| {
                let _ = tx.send(Event::Extensions(Box::new(failed(why))));
            },
        );
    }

    /// What a dialog or background work of Preferences > Extensions reported.
    pub(in crate::app) fn extension_done(&mut self, done: Done) {
        match done {
            Done::Chosen(target, path) => {
                self.core.activity.finish_dialog();
                if let Some(path) = path {
                    self.extension_path_chosen(target, path);
                }
            }
            Done::Installed(result) => {
                self.extension_page.busy = false;
                match result {
                    Ok(name) => self.core.messages.done(format!("Installed {name}")),
                    Err(why) => self.core.messages.fail(format!("Not installed: {why}")),
                }
                self.extension_page.offer = None;
                self.reload_extensions();
            }
            Done::Offered(result) => {
                self.extension_page.busy = false;
                match result {
                    Ok(offer) => {
                        self.extension_page.offer = Some(super::page::Offered::Github(offer))
                    }
                    Err(why) => self.core.messages.fail(format!("Not installed: {why}")),
                }
            }
            Done::Inspected(path, result) => {
                self.extension_page.busy = false;
                match result {
                    Ok(manifest) => {
                        self.extension_page.offer =
                            Some(super::page::Offered::File { path, manifest });
                    }
                    Err(why) => self.core.messages.fail(format!("Not installed: {why}")),
                }
            }
            Done::Proposed(finished) => self.proposal_finished(*finished),
            Done::Read(done) => self.read_finished(*done),
            Done::Reported(done) => self.report_finished(*done),
            Done::Checked(result) => {
                self.extension_page.busy = false;
                match result {
                    Ok(checked) => {
                        for (id, e) in &checked.failed {
                            self.core
                                .messages
                                .warn(format!("{id}: updates not checked: {e}"));
                        }
                        if checked.updates.is_empty() {
                            self.core.messages.note("Every extension is up to date");
                        }
                        self.extension_page.updates = checked.updates;
                    }
                    Err(why) => self
                        .core
                        .messages
                        .fail(format!("Updates not checked: {why}")),
                }
            }
            Done::RegistryLoaded(result) => {
                self.extension_page.registry_busy = false;
                match result {
                    Ok(loaded) => {
                        self.extension_page.registry = super::page::RegistryState::Loaded(loaded);
                    }
                    Err(why) => {
                        self.extension_page.registry = super::page::RegistryState::Failed(why);
                    }
                }
            }
        }
    }

    fn extension_path_chosen(&mut self, target: PathTarget, path: PathBuf) {
        match target {
            // Read first and shown for review, as a package from GitHub is;
            // installed once the user confirms.
            PathTarget::Package => {
                let Some(store) = self.core.extensions.store().cloned() else {
                    return;
                };
                let app = self.core.extensions.app_version().clone();
                let failed = path.clone();
                self.extension_work(
                    move || {
                        let manifest = store
                            .inspect(&path, &app)
                            .map(|i| Box::new(i.manifest))
                            .map_err(|e| e.to_string());
                        Done::Inspected(path, manifest)
                    },
                    move |why| Done::Inspected(failed, Err(why)),
                );
            }
            PathTarget::Folder => match self.core.extensions.load_folder(&path) {
                Ok(name) => {
                    self.core
                        .messages
                        .done(format!("Loaded {name} from its folder"));
                    self.sync_extension_commands();
                }
                Err(why) => self.core.messages.fail(format!("Not loaded: {why}")),
            },
            PathTarget::Setting {
                extension, setting, ..
            } => {
                let value = Value::String(path.display().to_string());
                if let Err(why) = self
                    .core
                    .extensions
                    .set_setting(&extension, &setting, value)
                {
                    self.core.messages.fail(why);
                }
            }
            PathTarget::Control {
                extension,
                panel,
                control,
                ..
            } => {
                let value = Value::String(path.display().to_string());
                if let Err(why) = self
                    .core
                    .extensions
                    .panel_changed(&extension, &panel, &control, value)
                {
                    self.core.messages.fail(why);
                }
            }
        }
    }

    /// Reads `extensions.json` and the installed extensions again.
    pub(in crate::app) fn reload_extensions(&mut self) {
        self.core.extensions.reload();
        self.sync_extension_commands();
        for error in self.core.extensions.take_errors() {
            self.core.messages.warn(format!("Extensions: {error}"));
        }
    }

    /// Turns an extension on or off.
    pub(in crate::app) fn set_extension_enabled(&mut self, id: &str, enabled: bool) {
        match self.core.extensions.set_enabled(id, enabled) {
            Ok(outcomes) => self.extension_outcomes(outcomes),
            Err(why) => self.core.messages.fail(why),
        }
        self.sync_extension_commands();
    }

    /// Uninstalls an extension.
    pub(in crate::app) fn uninstall_extension(&mut self, id: &str) {
        match self.core.extensions.uninstall(id) {
            Ok(outcomes) => {
                self.extension_outcomes(outcomes);
                self.core.messages.done("Extension uninstalled");
            }
            Err(why) => self.core.messages.fail(why),
        }
        self.sync_extension_commands();
    }
}
