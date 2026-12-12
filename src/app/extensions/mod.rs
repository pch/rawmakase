//! Extensions inside the editor: which are loaded, their programs' sessions,
//! the requests the app sends them and what they ask back.
//!
//! The host crate ([`rawmakase_extensions`]) knows packages, `extensions.json`
//! and a program's session; this module decides when a program runs and what
//! its requests mean to the editor:
//!
//! - [`Host`] owns every loaded extension: bundled ones (MCP, MIDI), installed
//!   ones and those loaded from a folder in developer mode, with what this
//!   session knows of each (running, crashed, Failed). It is started only by
//!   `Editor::new`; a test editor's is inert and reads nothing.
//! - `with-app` programs start after the first frame, and again after they
//!   end, until they are Failed; `on-demand` ones start at their first
//!   request, and an `on-demand` program idle for [`IDLE_STOP`] is stopped.
//! - A program's control adapters report their devices (`adapter.device`) to
//!   the [`Devices`] table of its start, applied by the session's reader
//!   thread outside the operation queue; their operations
//!   (`adapter.operate`) run through the editor, each only in its device's
//!   current epoch, as gestures of a source the host issued for that start.
//! - [`Host::poll`] runs every frame: it hands over what programs sent,
//!   enforces deadlines through the session, counts crashes and answers the
//!   programs' requests through the editor (see `editor.rs`). A program the
//!   session hangs up ([`Update::Hung`]: it broke the protocol, or held a
//!   cancelled request's buffers too long) counts as a crash, as an
//!   unexpected exit does, unless all it did was keep the buffers of
//!   requests the app cancelled: a model step can outlast the grace, and
//!   the user's cancels shouldn't add up to a Failed extension.
//! - Each extension keeps one [`Ledger`] for its whole time in the host, given
//!   to every session of its program: the shared-memory budget is the
//!   extension's, so a restarted program can't allocate while its
//!   predecessor still holds buffers.
//!
//! A program's request that changes photos (`propose.settings`) belongs to one
//! of the app's `command.run` requests still in flight. [`Running::requests`]
//! is the one per-request state on the UI thread: a request is in it from
//! when it is sent until its reply, its cancellation or its deadline, and a
//! proposal is admitted only while its `op` is there and the session still
//! admits it, checked immediately before the editor applies it.
//!
//! A proposal that changes photos not open in Develop runs on a worker (see
//! `targets.rs`) and is answered when it finishes. Until then it is a
//! `Deferred` entry in [`host`], holding the work's cancel: the moment its
//! `op` stops being admitted (answered, cancelled, past its deadline, the
//! extension disabled, the program gone, quitting), the cancel is set, and
//! the worker writes nothing it hadn't written. The worker's one write takes
//! the same cancel inside its transaction, so the two race through one state.
//! A program still there is answered `not_admitted` as the cancel is set
//! (or `cancelled` when it cancelled the proposal itself), unless the write
//! had begun: then it is answered with what was written.
//!
//! A `[[source]]` reports files in a scope the host issues
//! ([`Host::set_catalog`], [`Host::sync_sources`]): one per source, while its
//! program is ready, its extension enabled, a catalog open and the source
//! turned on for that catalog (in `extensions.json`). The program hears
//! `source-started` and `source-stopped`; a scope's number is never reused,
//! and a program start gets its scopes again after `hello`. A
//! `source.report` is admitted only in its source's current scope, and is
//! added on a worker (see `sources.rs`) as a `Deferred` entry holding the
//! worker's write gate: the scope ending, the program cancelling it or its
//! session ending closes the gate, and the worker writes nothing unless it
//! has begun.
//!
//! A read of photos not open in Develop opens their files, so it runs on a
//! worker too: a program's read is a `Deferred` entry with no `op`, answered by
//! [`Host::finish_read`] and cancelled with its session or by the program;
//! a command's target is a `TargetRead` of its extension, and the command
//! is sent only once it is read. Until then the command is running (the
//! status line and Stop show it), and Stop, disabling, uninstalling or
//! quitting cancels the read and fails the command; its read's report then
//! finds nothing and is dropped.
//!
//! An `[[export-destination]]` gets an export's files as the export writes
//! them, in a delivery of `export.begin`, `export.file` and `export.end`
//! requests (see `destinations.rs`), kept open between them; Stop on the
//! extension's page ends it, as it does a command, and tells the program
//! (`export-stopped`).
//!
//! Every persisted change (enable, disable, a setting, an uninstall) goes
//! through [`rawmakase_extensions::state::State::update`] first; when that
//! fails the session's state stays as it was and the failure is reported.
//!
//! Quitting follows docs/shutdown.md: requests are cancelled
//! ([`Host::cancel_requests`]), nothing more is admitted or read
//! ([`Host::close_channels`]), each program is stopped by the shared deadline
//! ([`Host::stop`]), and the exit hook ends every unit left
//! ([`Host::kill_remaining`]).
//!
//! [`Ledger`]: rawmakase_extensions::shm::Ledger
//! [`Update::Hung`]: rawmakase_extensions::session::Update::Hung
pub(in crate::app) mod command_input;
pub(in crate::app) use rawmakase_app::app::extensions::destinations;
use rawmakase_app::app::extensions::devices;
mod editor;
pub(in crate::app) use rawmakase_app::app::extensions::filters;
pub(in crate::app) use rawmakase_app::app::extensions::host;
pub(in crate::app) use rawmakase_app::app::extensions::mask_generator;
#[cfg(test)]
mod midi_tests;
mod page;
pub(in crate::app) mod panels;
pub(in crate::app) use rawmakase_app::app::extensions::retouch_generator;
pub(in crate::app) use rawmakase_app::app::extensions::secrets;
mod sources;
#[cfg(test)]
mod sources_tests;
mod targets;
#[cfg(test)]
mod tests;
pub(in crate::app) use rawmakase_app::app::extensions::types;
pub(in crate::app) mod viewer_input;

pub(in crate::app) use destinations::{Destination, option_values};
pub(in crate::app) use devices::Devices;
pub(in crate::app) use host::*;
pub(in crate::app) use page::Page;
pub(in crate::app) use page::Section;
#[cfg(test)]
pub(in crate::app) use page::{AVAILABLE, Offered};
pub(in crate::app) use page::{FormOf, SettingForm, same_value, setting_help, setting_shown};
pub(crate) use types::{Done, PathTarget};
