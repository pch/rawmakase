//! Versioned, bounded local control transport. Every request carries its own
//! reply channel; a timed-out request still in the queue is cancelled atomically.
use super::hub::{Input, Msg};
use super::mapping::{parse_action, resolve};
use crate::app::shell::commands::reply::Reply;
use crate::app::shell::commands::types::{
    self as commands, Command, CropCommand, Error, Operation, Param, PhotoTarget, PresetTarget,
    ProfileTarget, Target, Until,
};
use crate::app::shell::host::Wake;
use crate::app::task::lifecycle::Stopping;
use crate::catalog::{CollectionId, PhotoId};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
        mpsc::{self, SyncSender as Sender},
    },
    time::{Duration, Instant},
};

const ANSWER: Duration = Duration::from_secs(3);
const MAX_REQUEST: u64 = 64 * 1024;
const MAX_CLIENTS: usize = 16;

pub struct Request {
    pub messages: Vec<Msg>,
    /// The control adapter that sent it (`<extension>/<adapter>`), from the
    /// request's optional `adapter` field. It identifies, cooperatively; the
    /// token authorizes. Dispatch refuses it while that adapter isn't enabled.
    pub adapter: Option<String>,
    pub reply: mpsc::SyncSender<commands::Result<Reply>>,
    phase: Arc<AtomicU8>, // pending, executing, cancelled
    deadline: Instant,
    pub stop: Arc<AtomicBool>,
}
impl Request {
    pub fn begin(&self) -> bool {
        if self.stop.load(Ordering::SeqCst) || Instant::now() >= self.deadline {
            let _ = self
                .phase
                .compare_exchange(0, 2, Ordering::SeqCst, Ordering::SeqCst);
            return false;
        }
        self.phase
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
}
fn invalid(message: impl Into<String>) -> Error {
    Error::new("invalid_request", message)
}

/// A request's envelope, read: what it asks, and the adapter that sent it.
struct Parsed {
    messages: Vec<Msg>,
    adapter: Option<String>,
}

fn command_from(request: &Value, raw: Option<&str>) -> commands::Result<Parsed> {
    let adapter = match request.get("adapter") {
        None | Some(Value::Null) => None,
        Some(Value::String(name)) => Some(name.clone()),
        Some(_) => {
            return Err(invalid(
                "adapter must name a control adapter as <extension>/<adapter>",
            ));
        }
    };
    let messages = messages_from(request, raw)?;
    Ok(Parsed { messages, adapter })
}

#[cfg(test)]
fn command(request: &Value) -> commands::Result<Parsed> {
    command_from(request, None)
}

#[cfg(test)]
fn messages(request: &Value) -> commands::Result<Vec<Msg>> {
    messages_from(request, None)
}

/// The messages a request's command asks for.
fn messages_from(request: &Value, raw: Option<&str>) -> commands::Result<Vec<Msg>> {
    use crate::color::OutputSpace;
    use rawmakase_protocol::request::{self as wire, Press, Request, Until as WireUntil};
    if request
        .get("protocol")
        .is_some_and(|v| v.as_u64() != Some(u64::from(commands::PROTOCOL)))
    {
        return Err(Error::new(
            "unsupported_protocol",
            "Supported protocol version is 1",
        ));
    }
    let target: Target = match request.get("target") {
        Some(v) => serde_json::from_value::<rawmakase_protocol::Target>(v.clone())
            .map_err(|e| invalid(e.to_string()))?
            .into(),
        None => Target::default(),
    };
    // The envelope's fields sit beside the command's, which ignores them.
    // Deserialize directly from the raw JSON line when available so duplicate
    // keys (and invalid earlier values overwritten by later duplicates) inside
    // maps like `set_parameters.values` are not collapsed by `serde_json::Value`.
    let parsed = match raw {
        Some(line) => serde_json::from_str::<Request>(line),
        None => Request::deserialize(request),
    }
    .map_err(|e| invalid(e.to_string()))?;
    // A parameter for set or turn: one value, never a whole band.
    let param = |name: &str| match Param::parse(name) {
        None => Err(invalid("Unknown parameter")),
        Some(Param::Band(_)) => Err(invalid("Use an explicit band channel, such as band3.sat")),
        Some(p) => Ok(p),
    };
    let operation = match parsed {
        Request::State => Operation::State,
        Request::Capabilities => Operation::Capabilities,
        Request::Photos {
            query,
            offset,
            limit,
            captured,
        } => Operation::Photos {
            query: query.unwrap_or_default(),
            captured,
            offset: offset.unwrap_or(0).min(usize::MAX as u64) as usize,
            limit: limit
                .unwrap_or(wire::DEFAULT_PHOTOS)
                .clamp(1, wire::MAX_PHOTOS) as usize,
        },
        Request::Collections => Operation::Collections,
        Request::CreateCollection {
            kind,
            name,
            parent_id,
            photo_ids,
        } => Operation::CreateCollection {
            set: kind == wire::CollectionKind::Set,
            name,
            parent: parent_id.map(CollectionId),
            photos: photo_ids.into_iter().map(PhotoId).collect(),
        },
        Request::AddToCollection {
            collection_id,
            photo_ids,
        } => Operation::ChangeCollection {
            collection: CollectionId(collection_id),
            photos: photo_ids.into_iter().map(PhotoId).collect(),
            add: true,
        },
        Request::RemoveFromCollection {
            collection_id,
            photo_ids,
        } => Operation::ChangeCollection {
            collection: CollectionId(collection_id),
            photos: photo_ids.into_iter().map(PhotoId).collect(),
            add: false,
        },
        Request::SetPhotoMetadata {
            photo_id,
            title,
            caption,
            note,
        } => {
            if title.is_none() && caption.is_none() && note.is_none() {
                return Err(invalid(
                    "set_photo_metadata requires title, caption or note",
                ));
            }
            Operation::PhotoText {
                photo: PhotoId(photo_id),
                title,
                caption,
                note,
            }
        }
        Request::Presets { group } => Operation::Presets { group },
        Request::Preset { id, name, group } => Operation::Preset(match (id, name) {
            (Some(id), _) => PresetTarget::Id(id),
            (None, Some(name)) => PresetTarget::Name { name, group },
            _ => return Err(invalid("preset requires id or name")),
        }),
        Request::Profiles { group } => Operation::Profiles { group },
        Request::Profile {
            id,
            name,
            group,
            amount,
        } => {
            let amount = amount.map(|a| (a / 100.).clamp(0., 2.) as f32);
            let target = match (id, name, group, amount) {
                (Some(id), _, _, _) => ProfileTarget::Id(id),
                (None, Some(name), group, _) => ProfileTarget::Name { name, group },
                (None, None, Some(_), _) => return Err(invalid("group requires name")),
                (None, None, None, Some(_)) => ProfileTarget::Current,
                (None, None, None, None) => {
                    return Err(invalid("profile requires id, name or amount"));
                }
            };
            Operation::Profile { target, amount }
        }
        Request::Curve { channel, points } => Operation::Curve(channel, points),
        Request::Crop {
            rect,
            aspect,
            center,
            reset,
        } => {
            let modes = u8::from(rect.is_some()) + u8::from(aspect.is_some()) + u8::from(reset);
            if modes != 1 {
                return Err(invalid(
                    "crop requires exactly one of rect, aspect or reset: true",
                ));
            }
            if center.is_some() && aspect.is_none() {
                return Err(invalid("center is only valid with aspect"));
            }
            Operation::Crop(if let Some(rect) = rect {
                CropCommand::Rect(rect)
            } else if let Some(aspect) = aspect {
                CropCommand::Aspect { aspect, center }
            } else {
                CropCommand::Reset
            })
        }
        Request::Set { param: name, value } => Operation::Set(param(&name)?, value as f32),
        Request::SetParameters { values } => {
            let mut entries = Vec::with_capacity(values.len());
            for (name, value) in values {
                let p = param(&name)?;
                if entries.iter().any(|(existing, _)| *existing == p) {
                    return Err(invalid(format!("Duplicate parameter: {}", p.spec())));
                }
                entries.push((p, value as f32));
            }
            Operation::SetParameters(entries)
        }
        Request::Turn { param: name, ticks } => Operation::Adjust(param(&name)?, ticks),
        // An extension's command: `<extension>/<command>`, which no built-in
        // action's name contains.
        Request::Action { action: name } if name.contains('/') => Operation::Extension(name),
        Request::Action { action: name } => {
            let action = commands::Action::parse(&name)
                .or_else(|| resolve(parse_action(&name)?))
                .ok_or_else(|| {
                    invalid("Unknown action; use capabilities to list supported actions")
                })?;
            Operation::Action(action)
        }
        Request::Open { id, name } => Operation::Open(match (id, name) {
            (Some(id), _) => PhotoTarget::Id(PhotoId(id)),
            (None, Some(name)) => PhotoTarget::Name(name),
            _ => return Err(invalid("open requires id or name")),
        }),
        Request::Search { text } => Operation::Search(text),
        Request::Module { module } => Operation::Module(module == wire::Module::Develop),
        Request::Photo { step } => Operation::Navigate(step),
        Request::Save => Operation::Save,
        Request::Export {
            path,
            max_edge,
            fit,
            color_space,
            quality,
            ppi,
            output_sharpening,
        } => {
            if max_edge.is_some() && fit.is_some() {
                return Err(invalid("export cannot specify both max_edge and fit"));
            }
            let fit = match (max_edge, fit) {
                (Some(edge), None) => Some(crate::export_settings::Fit::long_edge(edge)),
                (None, Some(fit)) => Some(convert_fit(fit)),
                (None, None) => None,
                (Some(_), Some(_)) => unreachable!(),
            };
            Operation::Output {
                path,
                fit,
                space: match color_space.unwrap_or_default() {
                    wire::ColorSpace::Srgb => OutputSpace::Srgb,
                    wire::ColorSpace::AdobeRgb => OutputSpace::AdobeRgb,
                    wire::ColorSpace::Prophoto => OutputSpace::ProPhoto,
                },
                quality,
                ppi,
                output_sharpening: output_sharpening.map(convert_sharpening),
            }
        }
        Request::Preview { path, max_edge } => Operation::Output {
            path,
            fit: Some(crate::export_settings::Fit::long_edge(
                max_edge.unwrap_or(wire::DEFAULT_PREVIEW_EDGE),
            )),
            space: OutputSpace::Srgb,
            quality: None,
            ppi: None,
            output_sharpening: None,
        },
        Request::Measure {
            max_edge,
            full,
            color_space,
            histogram,
            regions,
        } => {
            if full && max_edge.is_some() {
                return Err(invalid("cannot set both full and max_edge"));
            }
            Operation::Measure(crate::rendered::MeasureOptions {
                max_edge: max_edge.unwrap_or(wire::DEFAULT_MEASURE_EDGE),
                full,
                space: match color_space.unwrap_or_default() {
                    wire::MeasureColorSpace::Srgb => crate::rendered::MeasureSpace::Srgb,
                    wire::MeasureColorSpace::Melissa => crate::rendered::MeasureSpace::Melissa,
                    wire::MeasureColorSpace::AdobeRgb => crate::rendered::MeasureSpace::AdobeRgb,
                    wire::MeasureColorSpace::Prophoto => crate::rendered::MeasureSpace::Prophoto,
                },
                histogram,
                regions: regions
                    .into_iter()
                    .map(|r| crate::rendered::MeasureRect {
                        label: r.label,
                        x: r.x,
                        y: r.y,
                        width: r.width,
                        height: r.height,
                    })
                    .collect(),
            })
        }
        Request::BuildPreviews { kind } => Operation::BuildPreviews(match kind {
            wire::PreviewKind::Standard => crate::catalog::preview_cache::PreviewKind::Standard,
            wire::PreviewKind::OneToOne => crate::catalog::preview_cache::PreviewKind::OneToOne,
        }),
        Request::Job { job_id } => Operation::Job(job_id),
        Request::CreateMask { name, source } => {
            source.validate().map_err(invalid)?;
            Operation::CreateMask { name, source }
        }
        Request::AddMaskComponent { op, source } => {
            source.validate().map_err(invalid)?;
            Operation::AddMaskComponent { op, source }
        }
        Request::InvertMask { component } => Operation::InvertMask { component },
        Request::DeleteMask { component } => Operation::DeleteMask { component },
        Request::Selection { selection_id } => Operation::Selection(selection_id),
        // Answered once the photo is loaded, the job finished, or the selection
        // finished, or after timeout_ms, within clients' read timeout.
        Request::Wait { until, timeout_ms } => Operation::Wait(
            match until {
                WireUntil::Loaded { photo_id } => Until::Loaded(PhotoId(photo_id)),
                WireUntil::Job { job_id } => Until::Job(job_id),
                WireUntil::Selection { selection_id } => Until::Selection(selection_id),
            },
            Duration::from_millis(timeout_ms.unwrap_or(wire::DEFAULT_WAIT_MS)),
        ),
        // Legacy device-level commands remain an adapter. Explicit targets
        // belong to semantic commands, never to mutable device mappings.
        Request::Cc { .. } | Request::Note { .. } if request.get("target").is_some() => {
            return Err(invalid("Use set/turn/action for explicit targets"));
        }
        Request::Cc { cc, value } => return Ok(vec![Msg::Legacy(Input::Cc(cc, value))]),
        Request::Note { note, press } => {
            let note = |down| Msg::Legacy(Input::Note(note, down));
            return Ok(match press {
                Press::Click => vec![note(true), note(false)],
                Press::Down => vec![note(true)],
                Press::Up => vec![note(false)],
            });
        }
    };
    Ok(vec![Msg::Command(Command { operation, target })])
}

fn convert_fit(fit: rawmakase_protocol::request::ExportFit) -> crate::export_settings::Fit {
    use crate::export_settings::{Fit, FitMode, SizeUnit};
    use rawmakase_protocol::request as wire;
    let unit = |u: wire::SizeUnit| match u {
        wire::SizeUnit::Px => SizeUnit::Pixels,
        wire::SizeUnit::In => SizeUnit::Inches,
        wire::SizeUnit::Cm => SizeUnit::Centimeters,
    };
    let mut out = Fit::default();
    match fit {
        wire::ExportFit::WidthHeight {
            width,
            height,
            unit: u,
        } => {
            out.mode = FitMode::WidthHeight;
            out.unit = unit(u);
            out.width = width;
            out.height = height;
        }
        wire::ExportFit::Dimensions {
            width,
            height,
            unit: u,
        } => {
            out.mode = FitMode::Dimensions;
            out.unit = unit(u);
            out.width = width;
            out.height = height;
        }
        wire::ExportFit::LongEdge { value, unit: u } => {
            out.mode = FitMode::LongEdge;
            out.unit = unit(u);
            out.long_edge = value;
        }
        wire::ExportFit::ShortEdge { value, unit: u } => {
            out.mode = FitMode::ShortEdge;
            out.unit = unit(u);
            out.short_edge = value;
        }
        wire::ExportFit::Megapixels { value } => {
            out.mode = FitMode::Megapixels;
            out.megapixels = value;
        }
        wire::ExportFit::Percentage { value } => {
            out.mode = FitMode::Percentage;
            out.percent = value;
        }
    }
    out
}

fn convert_sharpening(
    sharpen: rawmakase_protocol::request::ExportSharpening,
) -> crate::export_settings::OutputSharpening {
    use crate::export_settings::{OutputSharpening, SharpenAmount, SharpenMedia};
    use rawmakase_protocol::request as wire;
    let amount = |a: wire::SharpenAmount| match a {
        wire::SharpenAmount::Low => SharpenAmount::Low,
        wire::SharpenAmount::Standard => SharpenAmount::Standard,
        wire::SharpenAmount::High => SharpenAmount::High,
    };
    match sharpen {
        wire::ExportSharpening::Screen { amount: a } => OutputSharpening {
            enabled: true,
            media: SharpenMedia::Screen,
            amount: amount(a),
            ..Default::default()
        },
        wire::ExportSharpening::MattePaper { amount: a } => OutputSharpening {
            enabled: true,
            media: SharpenMedia::MattePaper,
            amount: amount(a),
            ..Default::default()
        },
        wire::ExportSharpening::GlossyPaper { amount: a } => OutputSharpening {
            enabled: true,
            media: SharpenMedia::GlossyPaper,
            amount: amount(a),
            ..Default::default()
        },
        wire::ExportSharpening::Custom {
            custom_amount,
            custom_radius,
            custom_threshold,
        } => OutputSharpening {
            enabled: true,
            media: SharpenMedia::Custom,
            custom_amount,
            custom_radius,
            custom_threshold,
            ..Default::default()
        },
    }
}

pub fn handle(
    line: &str,
    token: &str,
    tx: &Sender<Msg>,
    wake: &Wake,
    stop: &Arc<AtomicBool>,
    timeout: Duration,
) -> commands::Result<Value> {
    let request: Value = serde_json::from_str(line).map_err(|e| invalid(e.to_string()))?;
    if request["token"].as_str() != Some(token) {
        return Err(Error::new("unauthorized", "Wrong token; read control.json"));
    }
    if stop.load(Ordering::SeqCst) {
        return Err(Error::new("disabled", "External control is disabled"));
    }
    let Parsed { messages, adapter } = command_from(&request, Some(line))?;
    // A wait is answered by its own time, not the usual answer's.
    let timeout = match messages[..] {
        [
            Msg::Command(Command {
                operation: Operation::Wait(_, wait),
                ..
            }),
        ] => timeout + wait,
        _ => timeout,
    };
    let (reply, rx) = mpsc::sync_channel(1);
    let phase = Arc::new(AtomicU8::new(0));
    let queued = Request {
        messages,
        adapter,
        reply,
        phase: phase.clone(),
        deadline: Instant::now() + timeout,
        stop: stop.clone(),
    };
    tx.try_send(Msg::Request(queued)).map_err(|e| match e {
        mpsc::TrySendError::Full(_) => Error::new("busy", "The command queue is full"),
        mpsc::TrySendError::Disconnected(_) => Error::new("closed", "RAWmakase is closing"),
    })?;
    wake();
    match rx.recv_timeout(timeout) {
        Ok(result) => {
            result.map(|reply| serde_json::to_value(reply).expect("serializable command reply"))
        }
        Err(_) => {
            if phase
                .compare_exchange(0, 2, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
                || phase.load(Ordering::SeqCst) == 2
            {
                Err(Error::new(
                    "cancelled",
                    "The command did not start in time and was cancelled",
                ))
            } else {
                Err(Error::new(
                    "outcome_unknown",
                    "Execution started but the reply timed out; inspect state before retrying",
                ))
            }
        }
    }
}
fn serve(
    mut stream: TcpStream,
    token: &str,
    tx: &Sender<Msg>,
    wake: &Wake,
    stop: &Arc<AtomicBool>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut line = String::new();
    let read = stream
        .try_clone()
        .and_then(|s| BufReader::new(s.take(MAX_REQUEST + 1)).read_line(&mut line));
    let result = match read {
        Ok(0) => return,
        Ok(_) if line.len() as u64 > MAX_REQUEST || !line.ends_with('\n') => Err(invalid(
            "Request must be a newline-terminated JSON object of at most 64 KiB",
        )),
        Ok(_) => handle(&line, token, tx, wake, stop, ANSWER),
        Err(e) => Err(invalid(e.to_string())),
    };
    let id = serde_json::from_str::<Value>(&line)
        .ok()
        .and_then(|v| v.get("request_id").cloned());
    let mut reply = match result {
        Ok(mut body) => {
            body["ok"] = true.into();
            body
        }
        Err(error) => json!({"ok":false,"error":error.message,"code":error.code}),
    };
    reply["protocol"] = commands::PROTOCOL.into();
    reply["request_id"] = id.into();
    let _ = writeln!(stream, "{reply}");
}
struct ClientSlot(Arc<AtomicUsize>);
impl ClientSlot {
    fn acquire(clients: &Arc<AtomicUsize>) -> Option<Self> {
        if clients.fetch_add(1, Ordering::SeqCst) >= MAX_CLIENTS {
            clients.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Self(clients.clone()))
    }
}
impl Drop for ClientSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn spawn(
    listener: TcpListener,
    token: String,
    tx: Sender<Msg>,
    wake: Wake,
    stop: Arc<AtomicBool>,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    let clients = Arc::new(AtomicUsize::new(0));
    let serve_stop = stop.clone();
    spawn_with(listener, stop, clients, move |stream| {
        serve(stream, &token, &tx, &wake, &serve_stop);
    })
}
fn spawn_with(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    clients: Arc<AtomicUsize>,
    serve_fn: impl Fn(TcpStream) + Send + Sync + 'static,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    let serve_fn = Arc::new(serve_fn);
    std::thread::Builder::new()
        .name("control-socket".into())
        .spawn(move || {
            let mut connections = Vec::new();
            for stream in listener.incoming().flatten() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                connections.retain(|c: &std::thread::JoinHandle<()>| !c.is_finished());
                let Some(slot) = ClientSlot::acquire(&clients) else {
                    continue;
                };
                let serve_fn = serve_fn.clone();
                let spawned = std::thread::Builder::new()
                    .name("control-request".into())
                    .spawn(move || {
                        let _slot = slot;
                        serve_fn(stream);
                    });
                if let Ok(connection) = spawned {
                    connections.push(connection);
                }
            }
            // Bounded once stopped: each connection's reply comes at once from the
            // closed request queue, and its reads and writes time out.
            for connection in connections {
                let _ = connection.join();
            }
        })
}
fn new_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn write_connection(path: &std::path::Path, port: u16, token: &str) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("Missing data directory"))?;
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    let endpoint = rawmakase_protocol::Endpoint {
        protocol: commands::PROTOCOL,
        port,
        token: token.into(),
        pid: Some(std::process::id()),
    };
    serde_json::to_writer(&mut file, &endpoint)?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}
pub struct Handle {
    stop: Arc<AtomicBool>,
    port: u16,
    token: String,
    path: std::path::PathBuf,
    /// The listener, which ends after the connections it accepted.
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Handle {
    /// Stops accepting connections, to wait for at exit. The listener sees the stop
    /// on the wake-up connection made here; should that fail, it is never woken,
    /// and is left to end with the process.
    pub fn stop(&mut self) -> Stopping {
        self.signal_stop();
        Stopping::new(self.thread.take())
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn port(&self) -> u16 {
        self.port
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn token(&self) -> &str {
        &self.token
    }
    fn signal_stop(&self) {
        if !self.stop.swap(true, Ordering::SeqCst) {
            let _ = TcpStream::connect_timeout(
                &(Ipv4Addr::LOCALHOST, self.port).into(),
                Duration::from_millis(100),
            );
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        self.signal_stop();
        let ours = std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .is_some_and(|v| v["token"].as_str() == Some(&self.token));
        if ours {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}
pub fn start(tx: Sender<Msg>, wake: Wake) -> Option<Handle> {
    start_at(
        tx,
        wake,
        rawmakase_protocol::Endpoint::path(&crate::environment::data_dir()),
    )
    .map_err(|e| eprintln!("Control socket: {e}"))
    .ok()
}
pub fn start_at(tx: Sender<Msg>, wake: Wake, path: std::path::PathBuf) -> std::io::Result<Handle> {
    let token = new_token()?;
    let stop = Arc::new(AtomicBool::new(false));
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    write_connection(&path, port, &token)?;
    // Made first, so that a listener that cannot start removes the connection file.
    let mut handle = Handle {
        stop: stop.clone(),
        port,
        token: token.clone(),
        path,
        thread: None,
    };
    handle.thread = Some(spawn(listener, token, tx, wake, stop)?);
    Ok(handle)
}

#[cfg(any(test, feature = "test-support"))]
pub fn test_request(messages: Vec<Msg>) -> (Request, mpsc::Receiver<commands::Result<Reply>>) {
    test_request_from(messages, None)
}
/// A request naming the control adapter `adapter` as its sender.
#[cfg(any(test, feature = "test-support"))]
pub fn test_request_from(
    messages: Vec<Msg>,
    adapter: Option<&str>,
) -> (Request, mpsc::Receiver<commands::Result<Reply>>) {
    let (reply, rx) = mpsc::sync_channel(1);
    (
        Request {
            messages,
            adapter: adapter.map(Into::into),
            reply,
            phase: Arc::default(),
            deadline: Instant::now() + Duration::from_secs(30),
            stop: Arc::default(),
        },
        rx,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell::host::noop_wake;
    #[test]
    fn rejects_invalid_numbers_scopes_and_versions() {
        for value in [
            json!({"cmd":"set","param":"exposure","value":1e100}),
            json!({"cmd":"turn","param":"exposure","ticks":1.5}),
            json!({"cmd":"cc","cc":1.5,"value":1}),
            json!({"cmd":"state","protocol":2}),
            json!({"cmd":"set","param":"band1","value":1}),
            json!({"cmd":"state","target":{"typo":1}}),
        ] {
            assert!(command(&value).is_err(), "{value}");
        }
    }
    #[test]
    fn typed_requests_keep_their_defaults_and_codes() {
        let operation = |value: Value| match command(&value).unwrap().messages.remove(0) {
            Msg::Command(Command { operation, .. }) => operation,
            _ => panic!("{value}"),
        };
        assert!(matches!(
            operation(json!({"token":"t","cmd":"wait","until":"job","job_id":2})),
            Operation::Wait(Until::Job(2), wait) if wait == Duration::from_millis(1000)
        ));
        assert!(matches!(
            operation(json!({"cmd":"photos","limit":9000})),
            Operation::Photos {
                offset: 0,
                limit: 500,
                ..
            }
        ));
        assert!(matches!(
            operation(json!({"cmd":"preview","path":"/tmp/p.jpg"})),
            Operation::Output { fit, space, .. }
                if fit == Some(crate::export_settings::Fit::long_edge(1600))
                    && space == crate::color::OutputSpace::Srgb
        ));
        assert!(matches!(
            operation(json!({"cmd":"export","path":"/tmp/p.jpg"})),
            Operation::Output {
                fit: None,
                space: crate::color::OutputSpace::Srgb,
                quality: None,
                ppi: None,
                output_sharpening: None,
                ..
            }
        ));
        for (name, space) in [
            ("srgb", crate::color::OutputSpace::Srgb),
            ("adobe-rgb", crate::color::OutputSpace::AdobeRgb),
            ("prophoto", crate::color::OutputSpace::ProPhoto),
        ] {
            let op = operation(json!({"cmd":"export","path":"/tmp/p.tif","color_space":name}));
            assert!(
                matches!(op, Operation::Output { space: s, .. } if s == space),
                "{name}"
            );
        }
        let op = operation(json!({
            "cmd": "export",
            "path": "/tmp/print.jpg",
            "fit": {"mode": "width_height", "width": 1748, "height": 1181},
            "color_space": "srgb",
            "quality": 95,
            "ppi": 300,
            "output_sharpening": {"media": "glossy_paper", "amount": "standard"}
        }));
        match op {
            Operation::Output {
                fit,
                quality,
                ppi,
                output_sharpening,
                ..
            } => {
                let fit = fit.unwrap();
                assert_eq!(fit.mode, crate::export_settings::FitMode::WidthHeight);
                assert_eq!(fit.unit, crate::export_settings::SizeUnit::Pixels);
                assert_eq!(fit.width, 1748.0);
                assert_eq!(fit.height, 1181.0);
                assert_eq!(quality, Some(95));
                assert_eq!(ppi, Some(300));
                let sharpen = output_sharpening.unwrap();
                assert!(sharpen.enabled);
                assert_eq!(
                    sharpen.media,
                    crate::export_settings::SharpenMedia::GlossyPaper
                );
                assert_eq!(
                    sharpen.amount,
                    crate::export_settings::SharpenAmount::Standard
                );
            }
            other => panic!("unexpected operation: {other:?}"),
        }
        for value in [
            json!({"cmd":"rename"}),
            json!({"cmd":"cc","cc":1,"value":1,"target":{}}),
            json!({"cmd":"turn","param":"band2","ticks":1}),
            json!({"cmd":"turn","param":"nonsense","ticks":1}),
            json!({"cmd":"set_parameters","values":{}}),
            json!({"cmd":"set_parameters","values":{"exposure":0.5,"nonsense":1}}),
            json!({"cmd":"set_parameters","values":{"exposure":0.5,"band2":1}}),
            json!({"cmd":"set_parameters","values":{"temp":5000,"temperature":6000}}),
            json!({"cmd":"set_parameters","values":{"Exposure":0.5,"exposure":1.0}}),
            json!({"cmd":"set_parameters","values":{"angle":1.0,"straighten":2.0}}),
            json!({"cmd":"set_parameters","values":{"band3.sat":10,"band3.saturation":20}}),
            json!({"cmd":"set_parameters","values":{"band3.gray":10,"band3.grey":20}}),
            json!({"cmd":"open"}),
            json!({"cmd":"export","path":"/tmp/p.tif","color_space":"display-p3"}),
            json!({"cmd":"export","path":"/tmp/p.jpg","max_edge":1000,"fit":{"mode":"long_edge","value":1000}}),
        ] {
            assert_eq!(
                command(&value).err().map(|e| e.code),
                Some("invalid_request"),
                "{value}"
            );
        }
        let batch = operation(json!({
            "cmd": "set_parameters",
            "values": {"exposure": 0.85, "contrast": 5, "highlights": -65, "shadows": 38}
        }));
        assert!(matches!(batch, Operation::SetParameters(ref params) if params.len() == 4));
    }
    #[test]
    fn raw_socket_rejects_exact_duplicate_and_invalid_earlier_values_in_set_parameters() {
        let (tx, rx) = mpsc::sync_channel(4);
        for line in [
            r#"{"token":"t","protocol":1,"cmd":"set_parameters","values":{"exposure":0.5,"exposure":1.0}}"#,
            r#"{"token":"t","protocol":1,"cmd":"set_parameters","values":{"exposure":"bright","exposure":1.0}}"#,
            r#"{"token":"t","protocol":1,"cmd":"set_parameters","values":{"exposure":1e100,"exposure":1.0}}"#,
        ] {
            let err = handle(
                line,
                "t",
                &tx,
                &noop_wake(),
                &Arc::default(),
                Duration::from_millis(50),
            )
            .unwrap_err();
            assert_eq!(err.code, "invalid_request", "{line}: {err:?}");
        }
        assert!(
            rx.try_recv().is_err(),
            "rejected raw requests must never be queued"
        );
    }
    /// `adapter` is optional, beside any command; when present it is a name.
    #[test]
    fn the_adapter_field_is_read_beside_any_command() {
        let adapter = |value: Value| command(&value).map(|p| p.adapter);
        assert_eq!(adapter(json!({"cmd":"state"})).unwrap(), None);
        assert_eq!(
            adapter(json!({"cmd":"state","adapter":"rawmakase.mcp/mcp"})).unwrap(),
            Some("rawmakase.mcp/mcp".into())
        );
        assert_eq!(
            adapter(json!({"cmd":"cc","cc":1,"value":1,"adapter":"x/y"})).unwrap(),
            Some("x/y".into())
        );
        for value in [
            json!({"cmd":"state","adapter":1}),
            json!({"cmd":"state","adapter":{}}),
        ] {
            assert_eq!(adapter(value).unwrap_err().code, "invalid_request");
        }
    }
    #[test]
    fn timeout_cancels_queued_commands() {
        let (tx, rx) = mpsc::sync_channel(2);
        let result = handle(
            r#"{"token":"t","cmd":"set","param":"exposure","value":1}"#,
            "t",
            &tx,
            &noop_wake(),
            &Arc::default(),
            Duration::from_millis(5),
        );
        assert_eq!(result.unwrap_err().code, "cancelled");
        let Msg::Request(request) = rx.recv().unwrap() else {
            panic!()
        };
        assert!(!request.begin());
    }
    #[test]
    fn disable_and_backpressure_prevent_execution() {
        let (request, _) = test_request(vec![]);
        request.stop.store(true, Ordering::SeqCst);
        assert!(!request.begin());
        let (tx, _rx) = mpsc::sync_channel(1);
        tx.try_send(Msg::Command(Command::new(Operation::State)))
            .unwrap();
        let result = handle(
            r#"{"token":"t","cmd":"state"}"#,
            "t",
            &tx,
            &noop_wake(),
            &Arc::default(),
            Duration::from_millis(5),
        );
        assert_eq!(result.unwrap_err().code, "busy");
    }

    #[test]
    fn token_disable_and_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("control.json");
        let (tx, rx) = mpsc::sync_channel(2);
        let handle = start_at(tx.clone(), noop_wake(), path.clone()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let denied = super::handle(
            r#"{"token":"wrong","cmd":"state"}"#,
            &handle.token,
            &tx,
            &noop_wake(),
            &handle.stop,
            Duration::from_millis(5),
        );
        assert_eq!(denied.unwrap_err().code, "unauthorized");
        assert!(rx.try_recv().is_err());
        let stop = handle.stop.clone();
        drop(handle);
        assert!(!path.exists());
        assert!(stop.load(Ordering::SeqCst));
    }

    #[test]
    fn a_stopped_listener_ends_after_the_connection_it_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::sync_channel(2);
        let mut handle = start_at(tx, noop_wake(), dir.path().join("control.json")).unwrap();
        // A client whose request waits in the queue for the interface's reply.
        let port = handle.port;
        let token = handle.token.clone();
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            writeln!(stream, r#"{{"token":"{token}","cmd":"state"}}"#).unwrap();
            let mut reply = String::new();
            let _ = BufReader::new(stream).read_line(&mut reply);
            reply
        });
        let queued = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let stopping = handle.stop();
        // Closing the queue answers the request at once.
        drop(queued);
        drop(rx);
        let waited = crate::app::task::lifecycle::wait_for(vec![stopping], Duration::from_secs(10));
        assert_eq!(waited.detached, 0);
        let reply: Value = serde_json::from_str(&client.join().unwrap()).unwrap();
        assert_eq!(reply["ok"], false);
    }

    #[test]
    fn panicking_client_handler_releases_client_slot() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let clients = Arc::new(AtomicUsize::new(0));
        let handled = Arc::new(AtomicUsize::new(0));
        let handled_in = handled.clone();
        let thread = spawn_with(listener, stop.clone(), clients.clone(), move |_stream| {
            let n = handled_in.fetch_add(1, Ordering::SeqCst);
            if n < MAX_CLIENTS {
                panic!("simulated handler panic");
            }
        })
        .unwrap();

        for i in 0..=MAX_CLIENTS {
            let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while (handled.load(Ordering::SeqCst) <= i || clients.load(Ordering::SeqCst) > 0)
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect((Ipv4Addr::LOCALHOST, port));
        let _ = thread.join();
        assert_eq!(
            clients.load(Ordering::SeqCst),
            0,
            "panicking client handlers must release their client slot"
        );
        assert_eq!(
            handled.load(Ordering::SeqCst),
            MAX_CLIENTS + 1,
            "connections after panicking handlers must not be starved by leaked slots"
        );
    }

    #[test]
    fn crop_messages_validate_modes_and_center() {
        let parse = |body: Value| super::messages(&body);
        let rect = parse(json!({"cmd": "crop", "rect": [0.1, 0.2, 0.8, 0.9]})).unwrap();
        assert!(matches!(
            rect.as_slice(),
            [Msg::Command(Command { operation: Operation::Crop(CropCommand::Rect(r)), .. })]
                if *r == [0.1, 0.2, 0.8, 0.9]
        ));
        let aspect =
            parse(json!({"cmd": "crop", "aspect": "148:100", "center": [0.4, 0.6]})).unwrap();
        assert!(matches!(
            aspect.as_slice(),
            [Msg::Command(Command {
                operation: Operation::Crop(CropCommand::Aspect { aspect, center: Some(c) }),
                ..
            })] if (*aspect - 1.48).abs() < 1e-9 && *c == [0.4, 0.6]
        ));
        let reset = parse(json!({"cmd": "crop", "reset": true})).unwrap();
        assert!(matches!(
            reset.as_slice(),
            [Msg::Command(Command {
                operation: Operation::Crop(CropCommand::Reset),
                ..
            })]
        ));
        for bad in [
            json!({"cmd": "crop"}),
            json!({"cmd": "crop", "reset": false}),
            json!({"cmd": "crop", "rect": [0.1, 0.1, 0.9, 0.9], "aspect": "3:2"}),
            json!({"cmd": "crop", "aspect": "3:2", "reset": true}),
            json!({"cmd": "crop", "rect": [0.1, 0.1, 0.9, 0.9], "center": [0.5, 0.5]}),
            json!({"cmd": "crop", "reset": true, "center": [0.5, 0.5]}),
        ] {
            let Err(err) = parse(bad.clone()) else {
                panic!("expected invalid_request: {bad}");
            };
            assert_eq!(err.code, "invalid_request", "{bad}");
        }
    }

    #[test]
    fn profile_socket_requests_validate_combinations_and_scale_amount() {
        let ok = command(&json!({"cmd":"profiles","group":"Fujifilm"})).unwrap();
        assert!(matches!(
            ok.messages.as_slice(),
            [Msg::Command(Command {
                operation: Operation::Profiles { group: Some(g) },
                ..
            })] if g == "Fujifilm"
        ));

        let by_name = command(&json!({
            "cmd": "profile",
            "name": "Classic Chrome",
            "group": "Fujifilm",
            "amount": 75
        }))
        .unwrap();
        assert!(matches!(
            by_name.messages.as_slice(),
            [Msg::Command(Command {
                operation: Operation::Profile {
                    target: ProfileTarget::Name { name, group: Some(g) },
                    amount: Some(a),
                },
                ..
            })] if name == "Classic Chrome" && g == "Fujifilm" && (*a - 0.75).abs() < 1e-6
        ));

        let amount_only = command(&json!({"cmd":"profile","amount":125})).unwrap();
        assert!(matches!(
            amount_only.messages.as_slice(),
            [Msg::Command(Command {
                operation: Operation::Profile {
                    target: ProfileTarget::Current,
                    amount: Some(a),
                },
                ..
            })] if (*a - 1.25).abs() < 1e-6
        ));

        assert_eq!(
            command(&json!({"cmd":"profile"}))
                .err()
                .expect("empty profile request must fail")
                .code,
            "invalid_request"
        );
        assert_eq!(
            command(&json!({"cmd":"profile","group":"Fujifilm","amount":50}))
                .err()
                .expect("group without name must fail")
                .code,
            "invalid_request"
        );
    }

    #[test]
    fn measure_request_translates_options_and_rejects_full_with_max_edge() {
        let parsed = command(&json!({
            "protocol": 1,
            "cmd": "measure",
            "max_edge": 800,
            "color_space": "melissa",
            "histogram": true,
            "regions": [{"label": "shirt", "x": 0.4, "y": 0.6, "width": 0.1, "height": 0.1}]
        }))
        .unwrap();
        match &parsed.messages[0] {
            Msg::Command(Command {
                operation: Operation::Measure(opts),
                ..
            }) => {
                assert_eq!(opts.max_edge, 800);
                assert!(!opts.full);
                assert_eq!(opts.space, crate::rendered::MeasureSpace::Melissa);
                assert!(opts.histogram);
                assert_eq!(opts.regions.len(), 1);
                assert_eq!(opts.regions[0].label.as_deref(), Some("shirt"));
            }
            _ => panic!("expected Operation::Measure"),
        }
        let err = command(&json!({
            "protocol": 1,
            "cmd": "measure",
            "full": true,
            "max_edge": 800
        }))
        .err()
        .expect("full + max_edge must be refused");
        assert_eq!(err.code, "invalid_request");
        assert!(err.message.contains("full"), "{}", err.message);
    }
}
