//! Transport-neutral automation owner. Local clients feed a bounded
//! application-command queue; control devices reach the editor through their
//! extension's control adapter (the bundled MIDI extension's), whose
//! translation of a device's controls is the extension's own.
//!
//! A device's adapter sends named [`DeviceOp`]s, and
//! [`Editor::device_operate`] applies them with the semantics every control
//! surface shares: adjustments follow the active mask, the photo dial does
//! nothing in the Library grid, metadata actions follow Auto Advance and
//! absolute values span the parameter's range. The control socket's legacy
//! `cc` and `note` commands are such an adapter too, kept in the core
//! (`rawmakase_app::app::shell::automation::legacy`).
#[cfg(test)]
use rawmakase_app::app::shell::automation::config;
pub(in crate::app) use rawmakase_app::app::shell::automation::hub;
#[cfg(test)]
use rawmakase_app::app::shell::automation::legacy;
#[cfg(test)]
use rawmakase_app::app::shell::automation::mapping;
mod settings;
use crate::app::Editor;
use crate::app::Module;
use crate::app::shell::commands::{self, Command};
use eframe::egui;
use hub::{DeviceOp, Msg, Waiting, action_operation};
pub(in crate::app) use hub::{Hub, LocalAccess, action_supported};
#[cfg(test)]
use rawmakase_app::app::shell::automation::socket;
use rawmakase_extensions::protocol::method::{AdapterOperate, Operated};
use rawmakase_extensions::protocol::{ErrorCode, RemoteError};
use std::sync::atomic::Ordering;
use std::time::Instant;

#[cfg(test)]
use crate::app::shell::commands::Param;
#[cfg(test)]
use crate::app::shell::keymap::{KeyCode as Key, Mods};
#[cfg(test)]
use config::Settings;
#[cfg(test)]
use hub::{Input, PHOTO_IDLE};
#[cfg(test)]
use legacy::Legacy;
#[cfg(test)]
use mapping::*;
#[cfg(test)]
use rawmakase_extensions::protocol::method::Operation;
#[cfg(test)]
use std::sync::mpsc;

impl Editor {
    #[cfg(test)]
    pub(in crate::app) fn control_commands(&mut self, ctx: &egui::Context) {
        self.control_commands_at(Instant::now(), ctx);
    }
    pub(in crate::app) fn control_commands_at(&mut self, now: Instant, ctx: &egui::Context) {
        let messages: Vec<_> = self.core.controls.rx.try_iter().take(128).collect();
        let full = messages.len() == 128;
        for message in messages {
            match message {
                Msg::Request(request) => {
                    if !request.begin() {
                        continue;
                    }
                    if let Some(refused) = self.adapter_refused(request.adapter.as_deref()) {
                        let _ = request.reply.send(Err(refused));
                        continue;
                    }
                    if let [
                        Msg::Command(Command {
                            operation: commands::Operation::Wait(until, time),
                            ..
                        }),
                    ] = request.messages[..]
                    {
                        self.core.controls.waits.push(Waiting {
                            until,
                            adapter: request.adapter,
                            stop: request.stop,
                            reply: request.reply,
                            deadline: now + time,
                        });
                        continue;
                    }
                    let result = self.control_messages(request.messages, ctx);
                    let state = self.command_state();
                    let _ = request.reply.send(result.map(|result| commands::Reply {
                        state,
                        result,
                        status: "applied",
                    }));
                }
                message => {
                    if let Err(error) = self.control_messages(vec![message], ctx) {
                        self.core
                            .messages
                            .warn(format!("Control surface: {}", error.message));
                    }
                }
            }
        }
        if full {
            self.schedule_frame();
        }
        self.answer_waits_at(now);
    }
    /// Answers each waiting request whose condition now holds, or whose time is up
    /// ("timed_out", with the state as it is). Loading a photo and finishing an
    /// output both wake the interface, so a wait is answered in the frame it holds.
    fn answer_waits_at(&mut self, now: Instant) {
        let mut waiting = Vec::new();
        for wait in std::mem::take(&mut self.core.controls.waits) {
            // Local Access turned off while it waited: refuse immediately rather
            // than returning editor state once the condition holds.
            if wait.stop.load(Ordering::SeqCst) {
                let _ = wait.reply.send(Err(commands::Error::new(
                    "disabled",
                    "External control is disabled",
                )));
                continue;
            }
            // Its adapter disabled while it waited: refused now, not when it holds.
            if let Some(refused) = self.adapter_refused(wait.adapter.as_deref()) {
                let _ = wait.reply.send(Err(refused));
                continue;
            }
            let holds = self.holds(wait.until);
            if holds || now >= wait.deadline {
                let state = self.command_state();
                let _ = wait.reply.send(Ok(commands::Reply {
                    state,
                    result: commands::Outcome::Empty,
                    status: if holds { "applied" } else { "timed_out" },
                }));
            } else {
                waiting.push(wait);
            }
        }
        if let Some(next) = waiting.iter().map(|w| w.deadline).min() {
            self.schedule_at(next);
        }
        self.core.controls.waits = waiting;
    }
    /// Why a control request from `adapter` may not run: the adapter it names
    /// isn't an enabled control adapter of an enabled extension (D8). A
    /// request naming no adapter always may.
    fn adapter_refused(&self, adapter: Option<&str>) -> Option<commands::Error> {
        let adapter = adapter?;
        (!self.core.extensions.adapter_enabled(adapter)).then(|| {
            commands::Error::new(
                "adapter_disabled",
                format!(
                    "{adapter} is not an enabled control adapter; enable its extension in Preferences > Extensions"
                ),
            )
        })
    }
    fn holds(&self, until: commands::Until) -> bool {
        match until {
            commands::Until::Loaded(id) => {
                let develop =
                    self.core.module == Module::Develop && self.core.document.metadata.is_some();
                let photo = develop
                    .then_some(self.core.document.catalog_photo)
                    .flatten();
                let loaded =
                    develop && self.core.document.full().is_some() && !self.core.document.loading();
                // So does its opening failing: it won't load, and the state
                // says it isn't loaded.
                let failed = self.open_failed() == Some(id);
                // Another photo replacing it ends the wait too: the client reads
                // the state and sees it is stale.
                photo.is_some_and(|p| p != id) || (loaded && photo == Some(id)) || failed
            }
            commands::Until::Job(id) => self.core.automation.job_finished(id),
            commands::Until::Selection(id) => self.selection.job_finished(id),
        }
    }
    fn control_messages(
        &mut self,
        messages: Vec<Msg>,
        ctx: &egui::Context,
    ) -> commands::Result<commands::Outcome> {
        let mut result = commands::Outcome::Empty;
        for msg in messages {
            self.sync_command_revision();
            let (source, op) = match msg {
                Msg::Command(command) => {
                    result = self.execute_command_from(command, commands::Source::Socket, ctx)?;
                    continue;
                }
                Msg::Request(_) => {
                    return Err(commands::Error::new("invalid_request", "Nested request"));
                }
                Msg::Legacy(input) => (
                    commands::Source::Socket,
                    self.core.controls.legacy.translate(input)?,
                ),
            };
            if let Some(op) = op {
                result = self.device_operate(source, op, ctx)?;
            }
        }
        Ok(result)
    }
    /// Whether the photo dial does nothing now: in the Library's grid.
    fn photo_dial_ignored(&self) -> bool {
        self.core.module == Module::Library
            && !self.core.library.as_ref().is_some_and(|l| l.loupe_open())
    }
    /// Runs a device's operations from an extension's control adapter, in
    /// order, as its gestures: `session` is the program start the host
    /// issued, so a restarted program's devices never continue an old
    /// gesture. Each runs only while `devices` says its connection is the
    /// device's current one, read just before it runs: operations queued
    /// before a disconnection never run, however many wait. An operation that
    /// fails is said in the top bar, as `who`'s, and the rest still run.
    /// Answers with how many ran; refused with `stale_target` when the
    /// connection had ended before the first.
    pub(in crate::app) fn device_operations(
        &mut self,
        devices: &crate::app::extensions::Devices,
        session: u64,
        operate: AdapterOperate,
        who: &str,
    ) -> Result<Operated, RemoteError> {
        let ctx = self.context.clone();
        let mut applied = 0;
        for op in operate.ops {
            let Some(device) = devices.current(&operate.adapter, &operate.device, operate.epoch)
            else {
                if applied == 0 {
                    return Err(RemoteError::new(
                        ErrorCode::StaleTarget,
                        format!("{} isn't connected in that epoch", operate.device),
                    ));
                }
                break;
            };
            let source = commands::Source::Device {
                session,
                device,
                epoch: operate.epoch,
            };
            match DeviceOp::from_protocol(op).and_then(|op| self.device_operate(source, op, &ctx)) {
                Ok(_) => applied += 1,
                Err(error) => self.core.messages.warn(format!("{who}: {}", error.message)),
            }
        }
        Ok(Operated { applied })
    }
    /// Runs one operation a control device's adapter produced, with device
    /// semantics, as `source`'s gesture. Its caller has checked that the
    /// device's connection is current.
    fn device_operate(
        &mut self,
        source: commands::Source,
        op: DeviceOp,
        ctx: &egui::Context,
    ) -> commands::Result<commands::Outcome> {
        use commands::Operation as O;
        let mut command = Command::new(match op {
            DeviceOp::Adjust(param, ticks) => O::Adjust(param, ticks),
            DeviceOp::Value(param, value) => O::ControlValue(param, value),
            DeviceOp::Photo { ticks, detent } => {
                // Ignored before it counts toward a detent, so the first tick
                // in the Loupe after turning in the grid still moves.
                if self.photo_dial_ignored() {
                    return Ok(commands::Outcome::Empty);
                }
                let now = self.now();
                match self.core.controls.photo_turn(source, ticks, detent, now) {
                    0 => return Ok(commands::Outcome::Empty),
                    step => O::DeviceNavigate(step),
                }
            }
            DeviceOp::Action { spec, advance } => {
                action_operation(&spec, advance || self.core.session.auto_advance)?
            }
        });
        // Device adjustments follow the active mask; scripts use explicit
        // scope. Unsupported mask parameters fail rather than edit globally.
        if matches!(command.operation, O::Adjust(..) | O::ControlValue(..))
            && self.view.is(crate::app::develop::state::Tool::Mask)
        {
            let index = self
                .selected_mask()
                .ok_or_else(|| commands::Error::new("no_mask", "Select a mask first"))?;
            command.target = commands::Target {
                mask: Some(index),
                generation: Some(self.core.document.load_id()),
                revision: Some(self.core.automation.revision),
                ..Default::default()
            };
        }
        self.execute_command_from(command, source, ctx)
    }
}

#[cfg(test)]
mod collection_tests;
#[cfg(test)]
mod mcp_tests;
#[cfg(test)]
mod photo_text_tests;
#[cfg(test)]
mod socket_editor_tests;
#[cfg(test)]
mod tests;
