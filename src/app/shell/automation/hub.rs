//! Window-free automation hub: bounded local command queue, photo dial detent
//! state, control socket lifecycle and device operation parsing.
use super::config::Settings;
use super::legacy::Legacy;
use super::mapping::{parse_action, resolve, supported_action};
use super::socket;
use crate::app::shell::commands::reply::Reply;
use crate::app::shell::commands::types::{self as commands, Command, Param};
use crate::app::shell::host::Wake;
use crate::app::task::lifecycle::Stopping;
use rawmakase_extensions::protocol::method::Operation;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, SyncSender as Sender},
};
use std::time::{Duration, Instant};

/// Whether the control socket admits local programs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) enum LocalAccess {
    Off,
    /// On, and listening.
    Ready,
    /// On, but the socket couldn't start.
    Failed,
    /// `automation.json` couldn't be read, so it stays as it was.
    Unreadable,
}

/// A photo dial turn that pauses this long starts afresh: its first tick
/// moves at once.
pub(super) const PHOTO_IDLE: Duration = Duration::from_millis(600);

/// Raw device input is translated here, never in the application command layer.
pub(super) enum Msg {
    /// The control socket's legacy `cc` and `note` commands.
    Legacy(Input),
    Command(Command),
    Request(socket::Request),
}

/// A control change or a note, as a legacy socket command sends it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Input {
    Cc(u8, u8),
    Note(u8, bool),
}

/// What a device's control does, once its adapter has translated it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum DeviceOp {
    /// Turns a parameter by ticks, already scaled by the device's turn speed.
    Adjust(Param, i32),
    /// Sets a parameter from an absolute control's 0–127 position.
    Value(Param, u8),
    /// The photo dial turned by relative ticks; `detent` ticks move one photo.
    Photo { ticks: i32, detent: i32 },
    /// An action in [`parse_action`]'s notation, its held modifiers merged in.
    /// `advance` moves to the next photo after a metadata action.
    Action { spec: String, advance: bool },
}
impl DeviceOp {
    /// An extension adapter's operation, its parameter read by name.
    pub(super) fn from_protocol(op: Operation) -> commands::Result<Self> {
        let param = |name: &str| {
            Param::parse(name).ok_or_else(|| {
                commands::Error::new("unknown_parameter", format!("No slider is named {name}"))
            })
        };
        Ok(match op {
            Operation::Adjust { param: name, ticks } => Self::Adjust(param(&name)?, ticks),
            Operation::Value { param: name, value } => Self::Value(param(&name)?, value.min(127)),
            Operation::Photo { ticks, detent } => Self::Photo {
                ticks,
                detent: i32::try_from(detent).unwrap_or(i32::MAX),
            },
            Operation::Action { spec, advance } => Self::Action { spec, advance },
        })
    }
}

/// The photo dial's detent state for one device source. A new source (another
/// device, or a new connection epoch) starts from a whole detent.
pub(super) struct PhotoDial {
    source: commands::Source,
    ticks: i32,
    dir: i32,
    last: Instant,
}

/// A `wait` request, answered once its condition holds or its time is up.
pub(super) struct Waiting {
    pub(super) until: commands::Until,
    /// The control adapter that sent it, checked again when it is answered.
    pub(super) adapter: Option<String>,
    /// The socket handle's stop flag, set when Local Access is turned off.
    pub(super) stop: Arc<AtomicBool>,
    pub(super) reply: mpsc::SyncSender<commands::Result<Reply>>,
    pub(super) deadline: Instant,
}

pub(in crate::app) struct Hub {
    pub(super) rx: Receiver<Msg>,
    pub(super) settings: Settings,
    // Raw CC/note requests keep the legacy mapping, with modifiers of their
    // own, whatever devices an extension runs.
    pub(super) legacy: Legacy,
    pub(super) photo_dials: Vec<PhotoDial>,
    link: Option<(Sender<Msg>, Wake)>,
    pub(super) socket: Option<socket::Handle>,
    pub(super) load_error: Option<String>,
    /// Control requests waiting for a photo to load or an output to finish.
    pub(super) waits: Vec<Waiting>,
}

impl Hub {
    pub(crate) fn inactive() -> Self {
        let (_, rx) = mpsc::sync_channel(256);
        Self::new(Settings::default(), rx)
    }
    pub(super) fn new(settings: Settings, rx: Receiver<Msg>) -> Self {
        Self {
            rx,
            settings,
            legacy: Legacy::default(),
            photo_dials: Vec::new(),
            link: None,
            socket: None,
            load_error: None,
            waits: Vec::new(),
        }
    }
    pub(crate) fn start(wake: Wake) -> Self {
        let (tx, rx) = mpsc::sync_channel(256);
        let (settings, error) = match Settings::load() {
            Ok(s) => (s, None),
            Err(e) => (
                Settings::default(),
                Some(format!("Could not read automation settings: {e:#}")),
            ),
        };
        let mut hub = Self::new(settings, rx);
        hub.load_error = error;
        hub.link = Some((tx, wake));
        hub.set_socket(hub.settings.socket);
        hub
    }
    /// Whether local scripts and MCP clients can reach the editor now.
    pub(in crate::app) fn local_access(&self) -> LocalAccess {
        if self.load_error.is_some() {
            LocalAccess::Unreadable
        } else if self.socket.is_some() {
            LocalAccess::Ready
        } else if self.settings.socket {
            LocalAccess::Failed
        } else {
            LocalAccess::Off
        }
    }
    /// Drops the control request queue at exit: requests in it, or waiting for a
    /// photo or an output, and any sent later are answered at once, so no connection
    /// waits for the interface.
    pub(in crate::app) fn close_requests(&mut self) {
        self.rx = mpsc::sync_channel(0).1;
        self.waits.clear();
        self.link = None;
    }
    /// Stops the control socket, to wait for at exit.
    pub(in crate::app) fn stop(&mut self) -> Vec<Stopping> {
        self.socket
            .as_mut()
            .map(socket::Handle::stop)
            .into_iter()
            .collect()
    }
    fn set_socket(&mut self, on: bool) {
        self.socket = None;
        self.waits.retain(|wait| {
            if wait.stop.load(Ordering::SeqCst) {
                let _ = wait.reply.send(Err(commands::Error::new(
                    "disabled",
                    "External control is disabled",
                )));
                false
            } else {
                true
            }
        });
        if on && let Some((tx, wake)) = &self.link {
            self.socket = socket::start(tx.clone(), wake.clone());
        }
    }
    pub(super) fn apply(&mut self, settings: Settings) {
        let socket_changed = self.socket.is_some() != settings.socket;
        self.settings = settings;
        if socket_changed {
            self.set_socket(self.settings.socket);
        }
    }
    /// The photos `ticks` of the photo dial move by, at most one either way:
    /// one per `detent` ticks in a row, the first tick of a fresh turn or a
    /// change of direction moving at once.
    pub(super) fn photo_turn(
        &mut self,
        source: commands::Source,
        ticks: i32,
        detent: i32,
        now: Instant,
    ) -> i32 {
        if ticks == 0 {
            return 0;
        }
        let detent = detent.max(1);
        // A dial idle this long would start afresh anyway; dropping it keeps
        // the sources of ended connections from piling up.
        self.photo_dials
            .retain(|d| d.source == source || now.saturating_duration_since(d.last) <= PHOTO_IDLE);
        let index = match self.photo_dials.iter().position(|d| d.source == source) {
            Some(index) => index,
            None => {
                self.photo_dials.push(PhotoDial {
                    source,
                    ticks: 0,
                    dir: 0,
                    last: now,
                });
                self.photo_dials.len() - 1
            }
        };
        let dial = &mut self.photo_dials[index];
        let fresh = dial.dir == 0 || now.saturating_duration_since(dial.last) > PHOTO_IDLE;
        if fresh || ticks.signum() != dial.dir {
            dial.ticks = ticks.signum() * detent;
        } else {
            dial.ticks += ticks;
        }
        dial.dir = ticks.signum();
        dial.last = now;
        let step = dial.ticks / detent;
        dial.ticks %= detent;
        step.signum()
    }
}

/// Whether a device's button may be bound to `spec`: an action the app runs,
/// a shortcut that stands for one, or a held modifier. Answers an
/// extension's `read.action`.
pub(in crate::app) fn action_supported(spec: &str) -> bool {
    supported_action(spec).is_some()
}

/// The command an action in [`parse_action`]'s notation names. A metadata
/// action moves on afterward when `advance` is set.
pub(super) fn action_operation(spec: &str, advance: bool) -> commands::Result<commands::Operation> {
    let action = parse_action(spec).and_then(resolve).ok_or_else(|| {
        commands::Error::new(
            "unsupported_action",
            "This shortcut has no application action",
        )
    })?;
    Ok(match action.metadata() {
        Some(edit) => commands::Operation::Metadata { edit, advance },
        None => commands::Operation::Action(action),
    })
}
