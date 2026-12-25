//! `rawmakase-ctl`: does from a script what the Loupedeck does by hand.
//!
//! RAWmakase listens on a loopback socket and announces it in `control.json` in
//! its data folder (see `rawmakase_protocol::Endpoint`, and
//! src/app/shell/automation/socket.rs for the app's side). Each command here is one
//! request; the app answers once a frame has handled it. The app's own
//! `rawmakase control` and MCP server use this crate too.
#![forbid(unsafe_code)]
// Every public item says what it is for: this crate is a contract other crates
// and clients build on.
#![warn(missing_docs)]
use clap::{Parser, Subcommand};
use rawmakase_protocol::request::{CollectionKind, MAX_TICKS, Module, Press};
use rawmakase_protocol::{Endpoint, PROTOCOL, Request, Target};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpStream},
    path::PathBuf,
    time::{Duration, Instant},
};

/// `println!` that ends quietly when the reader has gone, as with `| head`.
macro_rules! out {
    ($($arg:tt)*) => {
        if writeln!(std::io::stdout(), $($arg)*).is_err() {
            std::process::exit(0);
        }
    };
}

/// The device's dials and buttons, as mapped with probe.py.
const CONTROLS: &str = include_str!("../../loupedeck/controls.json");

/// The command line: the app's data folder, what to print, and one command.
#[derive(Parser)]
#[command(version, about, long_about = None)]
pub struct Cli {
    /// RAWmakase's data folder, where it leaves control.json
    /// [default: $RAWMAKASE_DATA_DIR, else the app's own default]
    #[arg(long, global = true, value_name = "DIR")]
    data_dir: Option<PathBuf>,
    /// Print the app's state after the command, as JSON
    #[arg(long, short, global = true)]
    state: bool,
    /// Refuse to act if a different catalog photo is open
    #[arg(long, global = true)]
    photo_id: Option<i64>,
    /// Document generation returned by state
    #[arg(long, global = true)]
    generation: Option<u64>,
    /// Edit revision returned by state
    #[arg(long, global = true)]
    revision: Option<u64>,
    /// Mask index returned by state (requires generation and revision)
    #[arg(long, global = true, requires_all = ["generation", "revision"])]
    mask: Option<usize>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Print the app's state: the mode, the open photo and every slider
    State,
    /// Discover protocol version, commands, actions, parameter units and scopes
    Capabilities,
    /// Query catalog photos and their stable IDs
    Photos {
        #[arg(default_value = "")]
        query: String,
        #[arg(long, default_value_t = 0)]
        offset: usize,
        #[arg(long, default_value_t = 100)]
        limit: usize,
        /// Only photos captured on this day, month or year: 2026-09-25,
        /// 2026-09 or 2026
        #[arg(long, value_name = "DATE")]
        captured: Option<String>,
    },
    /// List collection sets, collections and smart collections with their
    /// ids, parents and photo counts
    Collections,
    /// Make a collection, with the photos given in it, or with --set a
    /// collection set; one undoable step. Prints the new collection and its id.
    CreateCollection {
        name: String,
        /// Catalog photo ids to put in the collection, as `photos` lists them
        #[arg(conflicts_with = "set")]
        photo_ids: Vec<i64>,
        /// The collection set to make it in, by id; the top level otherwise
        #[arg(long, value_name = "SET_ID")]
        parent: Option<i64>,
        /// Make a collection set, which holds collections, not photos
        #[arg(long)]
        set: bool,
    },
    /// Add catalog photos to a collection; files on disk are not touched
    AddToCollection {
        collection_id: i64,
        #[arg(required = true)]
        photo_ids: Vec<i64>,
    },
    /// Take photos out of a collection; they stay in the catalog and on disk
    RemoveFromCollection {
        collection_id: i64,
        #[arg(required = true)]
        photo_ids: Vec<i64>,
    },
    /// List develop presets with their ids, groups and fit for the open photo
    Presets {
        /// Only the presets in this group (folder)
        #[arg(long)]
        group: Option<String>,
    },
    /// Apply a develop preset by name, as the Presets panel shows it, or by part
    /// of the name if only one preset has it
    Preset {
        name: String,
        /// Only look in this group (folder)
        #[arg(long, conflicts_with = "id")]
        group: Option<String>,
        /// `name` is the preset's id, as `presets` lists it
        #[arg(long)]
        id: bool,
    },
    /// Run a named application action (see capabilities)
    Action { name: String },
    /// Save the current edit and report any failure
    Save,
    /// Build previews of the selected photos in the background; reports how
    /// many were queued (see state's building_previews)
    BuildPreviews {
        #[arg(long, value_enum, default_value_t = PreviewSize::Standard)]
        kind: PreviewSize,
    },
    /// Render the captured edit to a new JPEG, TIFF or PNG, without overwriting files
    Export {
        path: PathBuf,
        #[arg(long)]
        max_edge: Option<u32>,
        /// The color space; sRGB when left out. ProPhoto RGB needs a TIFF path.
        #[arg(long, value_enum)]
        color_space: Option<ColorSpace>,
        #[arg(long)]
        no_wait: bool,
        #[arg(long, default_value_t = 120)]
        timeout: u64,
    },
    /// Render a reduced preview of the captured edit to a new image file
    Preview {
        path: PathBuf,
        #[arg(long, default_value_t = 1600)]
        max_edge: u32,
        #[arg(long)]
        no_wait: bool,
        #[arg(long, default_value_t = 120)]
        timeout: u64,
    },
    /// Inspect an output job (completed means its file has been published)
    Job { id: u64 },
    /// Print one slider's value
    Get {
        /// exposure, temperature, tint, contrast, highlights, shadows, whites,
        /// blacks, texture, clarity, dehaze, vibrance, saturation, straighten,
        /// sharpening_amount, sharpening_radius, sharpening_detail,
        /// sharpening_masking, luminance_noise, luminance_detail,
        /// luminance_contrast, color_noise, color_noise_detail,
        /// color_noise_smoothness, or band1..band8 with .hue .sat .lum .gray
        slider: String,
    },
    /// Set a slider: EV for exposure, kelvin for temperature, degrees for
    /// straighten, pixels for sharpening_radius, 0..150 for sharpening_amount,
    /// else percent
    Set {
        slider: String,
        #[arg(allow_negative_numbers = true)]
        value: f64,
    },
    /// Replace the RGB, red, green or blue point curve with 2–32 normalized
    /// 0–1 `X,Y` points (strictly increasing inputs)
    Curve {
        #[arg(value_enum)]
        channel: CurveChannel,
        /// Normalized `input,output` pairs in 0–1, e.g. `0,0 0.25,0.2 0.75,0.8 1,1`
        #[arg(
            required = true,
            num_args = 2..=32,
            value_name = "X,Y",
            value_parser = parse_curve_point,
        )]
        points: Vec<[f32; 2]>,
    },
    /// Turn a slider by ticks (clockwise is positive), as a dial would
    Turn {
        slider: String,
        #[arg(allow_negative_numbers = true)]
        ticks: i32,
    },
    /// Turn a Loupedeck dial by name (Exposure, "Fader P3", control_dial) or CC number
    Dial {
        control: String,
        #[arg(allow_negative_numbers = true)]
        ticks: i32,
    },
    /// Press a Loupedeck button by name (P7, Undo, shift) or note number
    Press {
        button: String,
        /// Only press it, as to hold a modifier
        #[arg(long, conflicts_with = "up")]
        down: bool,
        /// Only release it
        #[arg(long)]
        up: bool,
    },
    /// Press a key as the keyboard would: "cmd+shift+z", "3", "p", "left"
    Key { combo: String },
    /// Show Hue, Sat or Lum in the Color Mixer, which the band faders then turn
    Mixer { channel: String },
    /// Turn Black & White on or off
    Bw,
    /// Go to the next or previous photo in Develop and the Loupe
    Photo { direction: Direction },
    /// Open a photo in Develop by filename (with or without extension), by
    /// path, or by part of the name if only one photo has it
    Open {
        name: String,
        /// `name` is the photo's catalog id, as an ambiguous match lists them
        #[arg(long)]
        id: bool,
        /// Return as soon as the photo is opening, not when it has loaded
        #[arg(long)]
        no_wait: bool,
        /// Seconds to wait for the photo to load
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
    /// Search the Library (filename, keyword, date or label); no text clears it
    Search { text: Option<String> },
    /// Switch to the Library grid
    Library,
    /// Switch to Develop, on the selected photo or the first one shown
    Develop,
    /// List the Loupedeck's dial and button names
    Controls,
}

/// Which tone curve `curve` replaces.
#[derive(Clone, Copy, clap::ValueEnum)]
enum CurveChannel {
    Rgb,
    Red,
    Green,
    Blue,
}

impl From<CurveChannel> for rawmakase_protocol::CurveChannel {
    fn from(channel: CurveChannel) -> Self {
        match channel {
            CurveChannel::Rgb => Self::Rgb,
            CurveChannel::Red => Self::Red,
            CurveChannel::Green => Self::Green,
            CurveChannel::Blue => Self::Blue,
        }
    }
}

/// Parses one `X,Y` curve point: two finite numbers in 0..=1 separated by a comma.
fn parse_curve_point(s: &str) -> Result<[f32; 2], String> {
    let Some((x, y)) = s.split_once(',') else {
        return Err(format!(
            "\"{s}\" is not a curve point (expected X,Y, for example 0.25,0.2)"
        ));
    };
    let parse_coord = |part: &str| -> Result<f32, String> {
        let value: f32 = part
            .parse()
            .map_err(|_| format!("\"{s}\" is not a valid X,Y curve point"))?;
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(format!(
                "\"{s}\" is outside 0–1 (curve inputs and outputs must be finite numbers in 0..=1)"
            ));
        }
        Ok(if value == 0.0 { 0.0 } else { value })
    };
    Ok([parse_coord(x)?, parse_coord(y)?])
}

/// The color space `export` writes in.
#[derive(Clone, Copy, clap::ValueEnum)]
enum ColorSpace {
    Srgb,
    /// Adobe RGB (1998)
    AdobeRgb,
    /// ProPhoto RGB, 16-bit TIFF only
    Prophoto,
}

/// Which previews `build-previews` builds.
#[derive(Clone, Copy, clap::ValueEnum)]
enum PreviewSize {
    /// Standard-Sized Previews
    Standard,
    /// 1:1 Previews
    OneToOne,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Direction {
    Next,
    Prev,
}

#[derive(Debug, PartialEq)]
struct Control {
    id: String,
    label: String,
    number: u8,
}

/// The dials (`cc`) or buttons (`note`) in controls.json.
fn controls(section: &str, key: &str) -> Vec<Control> {
    let all: Value = serde_json::from_str(CONTROLS).expect("controls.json is valid");
    all[section]["controls"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            Some(Control {
                id: c["id"].as_str()?.into(),
                label: c["label"].as_str()?.into(),
                number: u8::try_from(c[key].as_u64()?).ok()?,
            })
        })
        .collect()
}

/// "Fader P3", "fader_p3" and "FADER-P3" are one name.
fn squash(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// A control by number, id or label.
fn find(list: &[Control], name: &str) -> Result<u8, String> {
    if let Ok(number) = name.parse::<u8>() {
        return (number < 128)
            .then_some(number)
            .ok_or_else(|| format!("{number} is not a MIDI number (0 to 127)"));
    }
    let wanted = squash(name);
    list.iter()
        .find(|c| squash(&c.id) == wanted || squash(&c.label) == wanted)
        .map(|c| c.number)
        .ok_or_else(|| format!("no control called \"{name}\" (see `rawmakase-ctl controls`)"))
}

/// The CC values for a dial turned by `ticks`: 1..=63 clockwise, 128 - n counter-clockwise.
fn dial_values(ticks: i32) -> Vec<u8> {
    let mut left = ticks;
    let mut values = Vec::new();
    while left != 0 {
        let n = left.clamp(-63, 63);
        values.push(if n > 0 { n as u8 } else { (128 + n) as u8 });
        left -= n;
    }
    values
}

/// Where RAWmakase keeps its data.
pub fn default_data_dir() -> PathBuf {
    rawmakase_protocol::paths::data_dir()
}

/// The running app's socket, as its `control.json` announces it.
pub struct Connection {
    port: u16,
    token: String,
    adapter: Option<String>,
}
impl Connection {
    /// The app's endpoint, read from `control.json` in its data folder `dir`; an
    /// error saying how to start it when there is none.
    pub fn read(dir: &std::path::Path) -> Result<Self, String> {
        let path = Endpoint::path(dir);
        let text = std::fs::read_to_string(&path).map_err(|e| {
            format!(
                "cannot read {}: {e}\nIs RAWmakase running, with the control socket on? Its data folder \
                 is set by RAWMAKASE_DATA_DIR or --data-dir.",
                path.display()
            )
        })?;
        let endpoint: Endpoint =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self {
            port: endpoint.port,
            token: endpoint.token,
            adapter: None,
        })
    }
    /// Names the control adapter sending every request, as
    /// `<extension>/<adapter>` (`rawmakase.mcp/mcp`). The app then refuses
    /// them with `adapter_disabled` while that adapter's extension is
    /// disabled. It identifies the sender cooperatively; the token still
    /// decides who may control the app.
    pub fn with_adapter(mut self, adapter: impl Into<String>) -> Self {
        self.adapter = Some(adapter.into());
        self
    }
    /// Sends a request and returns the app's state after it.
    pub fn request(&self, mut request: Value) -> Result<Value, String> {
        request["token"] = self.token.clone().into();
        request["protocol"] = PROTOCOL.into();
        if let Some(adapter) = &self.adapter {
            request["adapter"] = adapter.clone().into();
        }
        static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = format!(
            "{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        request["request_id"] = id.clone().into();
        let mut stream = TcpStream::connect_timeout(
            &(Ipv4Addr::LOCALHOST, self.port).into(),
            Duration::from_secs(2),
        )
        .map_err(|e| {
            format!(
                "cannot reach RAWmakase on port {}: {e} (control.json may be stale)",
                self.port
            )
        })?;
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .map_err(|e| e.to_string())?;
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|e| e.to_string())?;
        writeln!(stream, "{request}").map_err(|e| e.to_string())?;
        let mut line = String::new();
        BufReader::new(stream.take(16 * 1024 * 1024))
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if !line.ends_with('\n') {
            return Err(
                "incomplete or oversized control reply; inspect state before retrying a mutation"
                    .into(),
            );
        }
        let reply: Value = serde_json::from_str(&line).map_err(|e| format!("bad reply: {e}"))?;
        if reply["protocol"] != PROTOCOL || reply["request_id"] != id {
            return Err("incompatible or mismatched control reply".into());
        }
        Ok(reply)
    }
    /// CLI view of a validated reply. MCP retains the structured error and state.
    fn ask(&self, request: Value) -> Result<Value, String> {
        let reply = self.request(request)?;
        if reply["ok"] == true {
            let mut state = reply["state"].clone();
            state["result"] = reply["result"].clone();
            Ok(state)
        } else {
            Err(format!(
                "{}: {}",
                reply["code"].as_str().unwrap_or("error"),
                reply["error"].as_str().unwrap_or("refused")
            ))
        }
    }
}

/// What the command asks of the app: its requests, in order, as JSON.
fn requests(command: &Command) -> Result<Vec<Value>, String> {
    commands(command)?.iter().map(to_json).collect()
}

/// A request as it travels; only a path that is not UTF-8 cannot.
fn to_json(request: &Request) -> Result<Value, String> {
    serde_json::to_value(request).map_err(|e| e.to_string())
}

/// What the command asks of the app: its requests, in order.
fn commands(command: &Command) -> Result<Vec<Request>, String> {
    let absolute = |path: &PathBuf| std::path::absolute(path).map_err(|e| e.to_string());
    let action = |name: &str| Request::Action {
        action: name.into(),
    };
    Ok(match command {
        Command::Capabilities => vec![Request::Capabilities],
        Command::Photos {
            query,
            offset,
            limit,
            captured,
        } => vec![Request::Photos {
            query: Some(query.clone()),
            offset: Some(*offset as u64),
            limit: Some(*limit as u64),
            captured: captured.clone(),
        }],
        Command::Collections => vec![Request::Collections],
        Command::CreateCollection {
            name,
            photo_ids,
            parent,
            set,
        } => vec![Request::CreateCollection {
            kind: if *set {
                CollectionKind::Set
            } else {
                CollectionKind::Collection
            },
            name: name.clone(),
            parent_id: *parent,
            photo_ids: photo_ids.clone(),
        }],
        Command::AddToCollection {
            collection_id,
            photo_ids,
        } => vec![Request::AddToCollection {
            collection_id: *collection_id,
            photo_ids: photo_ids.clone(),
        }],
        Command::RemoveFromCollection {
            collection_id,
            photo_ids,
        } => vec![Request::RemoveFromCollection {
            collection_id: *collection_id,
            photo_ids: photo_ids.clone(),
        }],
        Command::Presets { group } => vec![Request::Presets {
            group: group.clone(),
        }],
        Command::Preset { name, group, id } => {
            if *id {
                vec![Request::Preset {
                    id: Some(name.clone()),
                    name: None,
                    group: None,
                }]
            } else {
                vec![Request::Preset {
                    id: None,
                    name: Some(name.clone()),
                    group: group.clone(),
                }]
            }
        }
        Command::Action { name } => vec![action(name)],
        Command::Save => vec![Request::Save],
        Command::BuildPreviews { kind } => vec![Request::BuildPreviews {
            kind: match kind {
                PreviewSize::Standard => rawmakase_protocol::request::PreviewKind::Standard,
                PreviewSize::OneToOne => rawmakase_protocol::request::PreviewKind::OneToOne,
            },
        }],
        Command::Export {
            path,
            max_edge,
            color_space,
            ..
        } => vec![Request::Export {
            path: absolute(path)?,
            max_edge: *max_edge,
            color_space: color_space.map(|s| match s {
                ColorSpace::Srgb => rawmakase_protocol::request::ColorSpace::Srgb,
                ColorSpace::AdobeRgb => rawmakase_protocol::request::ColorSpace::AdobeRgb,
                ColorSpace::Prophoto => rawmakase_protocol::request::ColorSpace::Prophoto,
            }),
        }],
        Command::Preview { path, max_edge, .. } => vec![Request::Preview {
            path: absolute(path)?,
            max_edge: Some(*max_edge),
        }],
        Command::Job { id } => vec![Request::Job { job_id: *id }],
        Command::State | Command::Get { .. } | Command::Controls => vec![Request::State],
        Command::Set { slider, value } => vec![Request::Set {
            param: slider.clone(),
            value: *value,
        }],
        Command::Curve { channel, points } => {
            let [min, max] = rawmakase_protocol::curve::POINT_COUNT;
            if !(min..=max).contains(&points.len()) {
                return Err(format!("curve needs {min}–{max} points"));
            }
            if !points
                .windows(2)
                .all(|w| w[1][0] - w[0][0] >= rawmakase_protocol::curve::MINIMUM_INPUT_SPACING)
            {
                return Err(format!(
                    "curve inputs must increase by at least {}",
                    rawmakase_protocol::curve::MINIMUM_INPUT_SPACING
                ));
            }
            vec![Request::Curve {
                channel: (*channel).into(),
                points: points.clone(),
            }]
        }
        Command::Turn { slider, ticks } => vec![Request::Turn {
            param: slider.clone(),
            ticks: *ticks,
        }],
        Command::Dial { control, ticks } => {
            if ticks.unsigned_abs() > MAX_TICKS.unsigned_abs() {
                return Err(format!("ticks must be within {MAX_TICKS}"));
            }
            let cc = find(&controls("dials", "cc"), control)?;
            dial_values(*ticks)
                .into_iter()
                .map(|value| Request::Cc { cc, value })
                .collect()
        }
        Command::Press { button, down, up } => {
            let note = find(&controls("buttons", "note"), button)?;
            let press = if *down {
                Press::Down
            } else if *up {
                Press::Up
            } else {
                Press::Click
            };
            vec![Request::Note { note, press }]
        }
        Command::Key { combo } => vec![action(combo)],
        Command::Mixer { channel } => vec![action(&format!("mixer:{channel}"))],
        Command::Bw => vec![action("toggle:bw")],
        Command::Open { name, id, .. } => {
            if *id {
                let id: i64 = name
                    .parse()
                    .map_err(|_| format!("\"{name}\" is not an id"))?;
                vec![Request::Open {
                    id: Some(id),
                    name: None,
                }]
            } else {
                vec![Request::Open {
                    id: None,
                    name: Some(name.clone()),
                }]
            }
        }
        Command::Search { text } => vec![Request::Search {
            text: text.clone().unwrap_or_default(),
        }],
        Command::Library => vec![Request::Module {
            module: Module::Library,
        }],
        Command::Develop => vec![Request::Module {
            module: Module::Develop,
        }],
        Command::Photo { direction } => vec![Request::Photo {
            step: match direction {
                Direction::Next => 1,
                Direction::Prev => -1,
            },
        }],
    })
}

/// Whether `state` has photo `id` (any photo, without one) loaded in Develop;
/// an error once it could not be opened.
fn opened(state: &Value, id: Option<i64>) -> Result<bool, String> {
    let failed = state["open_failed"].as_i64();
    if failed.is_some() && (id.is_none() || failed == id) {
        return Err(format!(
            "the photo could not be opened: {}",
            state["open_error"].as_str().unwrap_or_default()
        ));
    }
    Ok(state["loaded"] == true && (id.is_none() || state["photo_id"].as_i64() == id))
}

/// Waits until photo `id` is loaded in Develop, ready for edits, or could not
/// be opened.
fn wait_loaded(connection: &Connection, id: Option<i64>, seconds: u64) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        let state = connection.ask(to_json(&Request::State)?)?;
        if opened(&state, id)? {
            return Ok(state);
        }
        if Instant::now() > deadline {
            return Err(format!("the photo had not loaded after {seconds} s"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Runs `cli`'s command against the running app and prints the answer; `controls`
/// prints the device's mapping without asking the app.
pub fn run(cli: Cli) -> Result<(), String> {
    if let Command::Controls = cli.command {
        for (title, section, key) in [
            ("Dials (CC)", "dials", "cc"),
            ("Buttons (note)", "buttons", "note"),
        ] {
            out!("{title}");
            for c in controls(section, key) {
                out!("  {:>3}  {:<14} {}", c.number, c.id, c.label);
            }
        }
        return Ok(());
    }
    let pending = requests(&cli.command)?;
    let connection = Connection::read(&cli.data_dir.clone().unwrap_or_else(default_data_dir))?;
    let mut state = Value::Null;
    for mut request in pending {
        if cli.photo_id.is_some()
            || cli.generation.is_some()
            || cli.revision.is_some()
            || cli.mask.is_some()
        {
            request["target"] = json!(Target {
                photo_id: cli.photo_id,
                generation: cli.generation,
                revision: cli.revision,
                mask: cli.mask,
            });
        }
        state = connection.ask(request)?;
        // A Library command that the app could not carry out.
        if state["result"]["ok"] == false {
            return Err(state["result"]["error"]
                .as_str()
                .unwrap_or("refused")
                .into());
        }
    }
    if let Command::Open {
        no_wait: false,
        timeout,
        ..
    } = &cli.command
    {
        state = wait_loaded(
            &connection,
            state["result"]["opened"]["id"].as_i64(),
            *timeout,
        )?;
    }
    if let Command::Export {
        no_wait: false,
        timeout,
        ..
    }
    | Command::Preview {
        no_wait: false,
        timeout,
        ..
    } = &cli.command
    {
        let id = state["result"]["job_id"]
            .as_u64()
            .ok_or("Missing output job ID")?;
        let deadline = Instant::now() + Duration::from_secs(*timeout);
        loop {
            state = connection.ask(to_json(&Request::Job { job_id: id })?)?;
            match state["result"]["status"].as_str() {
                Some("completed") => break,
                Some("failed") => {
                    return Err(state["result"]["error"]
                        .as_str()
                        .unwrap_or("Output failed")
                        .into());
                }
                _ => {}
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "Output job {id} is still running; poll with job {id}"
                ));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    match &cli.command {
        Command::Capabilities
        | Command::Photos { .. }
        | Command::Collections
        | Command::CreateCollection { .. }
        | Command::AddToCollection { .. }
        | Command::RemoveFromCollection { .. }
        | Command::Presets { .. }
        | Command::Preset { .. }
        | Command::Job { .. }
        | Command::BuildPreviews { .. }
        | Command::Export { .. }
        | Command::Preview { .. }
            if !cli.state =>
        {
            out!(
                "{}",
                serde_json::to_string_pretty(&state["result"]).unwrap()
            )
        }
        Command::State => out!("{}", serde_json::to_string_pretty(&state).unwrap()),
        Command::Get { slider } => {
            let key = match slider.to_ascii_lowercase().as_str() {
                "temp" => "temperature".into(),
                "angle" => "straighten".into(),
                name => name.to_owned(),
            };
            match state["values"].get(&key) {
                Some(value) => out!("{value}"),
                None if state["mode"] != "develop" || state["photo"].is_null() => {
                    return Err("no photo is open in Develop".into());
                }
                None => return Err(format!("unknown slider \"{slider}\"")),
            }
        }
        _ if cli.state => out!("{}", serde_json::to_string_pretty(&state).unwrap()),
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantic_commands_and_mask_guards_are_available() {
        let cli = Cli::try_parse_from([
            "rawmakase-ctl",
            "--photo-id",
            "17",
            "--generation",
            "2",
            "--revision",
            "3",
            "--mask",
            "0",
            "set",
            "temperature",
            "35",
        ])
        .unwrap();
        assert_eq!(cli.photo_id, Some(17));
        assert_eq!(cli.mask, Some(0));
        assert_eq!(
            requests(&cli.command).unwrap(),
            vec![json!({"cmd":"set","param":"temperature","value":35.})]
        );
        let detail_set =
            Cli::try_parse_from(["rawmakase-ctl", "set", "luminance_noise", "20"]).unwrap();
        assert_eq!(
            requests(&detail_set.command).unwrap(),
            vec![json!({"cmd":"set","param":"luminance_noise","value":20.})]
        );
        let detail_turn =
            Cli::try_parse_from(["rawmakase-ctl", "turn", "sharpening_radius", "2"]).unwrap();
        assert_eq!(
            requests(&detail_turn.command).unwrap(),
            vec![json!({"cmd":"turn","param":"sharpening_radius","ticks":2})]
        );
        let detail_get =
            Cli::try_parse_from(["rawmakase-ctl", "get", "sharpening_masking"]).unwrap();
        assert_eq!(
            requests(&detail_get.command).unwrap(),
            vec![json!({"cmd":"state"})]
        );
        assert!(
            Cli::try_parse_from(["rawmakase-ctl", "--mask", "0", "set", "exposure", "1"]).is_err()
        );
        for (args, cmd) in [
            (vec!["rawmakase-ctl", "capabilities"], "capabilities"),
            (vec!["rawmakase-ctl", "action", "undo"], "action"),
            (vec!["rawmakase-ctl", "photos", "example"], "photos"),
            (vec!["rawmakase-ctl", "job", "1"], "job"),
            (vec!["rawmakase-ctl", "presets"], "presets"),
            (vec!["rawmakase-ctl", "build-previews"], "build_previews"),
            (vec!["rawmakase-ctl", "collections"], "collections"),
            (
                vec!["rawmakase-ctl", "build-previews", "--kind", "one-to-one"],
                "build_previews",
            ),
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert_eq!(requests(&cli.command).unwrap()[0]["cmd"], cmd);
        }
    }

    #[test]
    fn waiting_ends_when_the_photo_loads_or_fails_to_open() {
        let loaded = json!({"loaded": true, "photo_id": 4});
        assert_eq!(opened(&loaded, Some(4)), Ok(true));
        assert_eq!(opened(&loaded, None), Ok(true));
        assert_eq!(
            opened(&json!({"loaded": false, "photo_id": 4}), Some(4)),
            Ok(false)
        );
        let failed = json!({"loaded": false, "photo_id": null, "open_failed": 4,
            "message": "Previews built", "open_error": "Could not read the AVIF file"});
        assert_eq!(
            opened(&failed, Some(4)),
            Err("the photo could not be opened: Could not read the AVIF file".into())
        );
        assert!(opened(&failed, None).is_err());
        // Another photo's failure is not this one's.
        assert_eq!(opened(&failed, Some(5)), Ok(false));
    }

    #[test]
    fn presets_are_applied_by_name_and_group_or_by_id() {
        let request = |args: &[&str]| {
            let cli = Cli::try_parse_from(args).unwrap();
            requests(&cli.command).unwrap().remove(0)
        };
        assert_eq!(
            request(&["rawmakase-ctl", "preset", "Ett B&W New", "--group", "Mine"]),
            json!({"cmd":"preset","name":"Ett B&W New","group":"Mine"})
        );
        assert_eq!(
            request(&["rawmakase-ctl", "preset", "--id", "builtin:1234"]),
            json!({"cmd":"preset","id":"builtin:1234"})
        );
        assert!(
            Cli::try_parse_from(["rawmakase-ctl", "preset", "x", "--id", "--group", "g"]).is_err()
        );
    }

    #[test]
    fn controls_are_found_by_id_label_or_number() {
        let dials = controls("dials", "cc");
        assert_eq!(dials.len(), 22);
        assert_eq!(find(&dials, "Exposure"), Ok(33));
        assert_eq!(find(&dials, "Fader P3"), Ok(19));
        assert_eq!(find(&dials, "fader_p3"), Ok(19));
        assert_eq!(find(&dials, "control-dial"), Ok(48));
        assert_eq!(find(&dials, "7"), Ok(7));
        assert!(find(&dials, "200").is_err());
        assert!(find(&dials, "nonsense").unwrap_err().contains("no control"));
        let buttons = controls("buttons", "note");
        assert_eq!(buttons.len(), 40);
        assert_eq!(find(&buttons, "P7"), Ok(86));
        assert_eq!(find(&buttons, "Undo"), Ok(95));
    }

    #[test]
    fn library_commands_become_requests() {
        let parse = |args: &[&str]| {
            let mut all = vec!["rawmakase-ctl"];
            all.extend_from_slice(args);
            requests(&Cli::try_parse_from(all).unwrap().command).unwrap()
        };
        assert_eq!(
            parse(&["open", "IMG_5636"]),
            [json!({"cmd": "open", "name": "IMG_5636"})]
        );
        assert_eq!(
            parse(&["open", "--id", "42"]),
            [json!({"cmd": "open", "id": 42})]
        );
        assert_eq!(parse(&["search"]), [json!({"cmd": "search", "text": ""})]);
        assert_eq!(
            parse(&["search", "raf"]),
            [json!({"cmd": "search", "text": "raf"})]
        );
        assert_eq!(
            parse(&["develop"]),
            [json!({"cmd": "module", "module": "develop"})]
        );
        assert_eq!(
            parse(&["library"]),
            [json!({"cmd": "module", "module": "library"})]
        );
        let bad = Cli::try_parse_from(["rawmakase-ctl", "open", "--id", "x"]).unwrap();
        assert!(requests(&bad.command).is_err());
    }

    #[test]
    fn collection_commands_become_requests() {
        let parse = |args: &[&str]| {
            let mut all = vec!["rawmakase-ctl"];
            all.extend_from_slice(args);
            requests(&Cli::try_parse_from(all).unwrap().command).unwrap()
        };
        assert_eq!(
            parse(&["photos", "--captured", "2026-09-25"]),
            [
                json!({"cmd": "photos", "query": "", "offset": 0, "limit": 100, "captured": "2026-09-25"})
            ]
        );
        assert_eq!(
            parse(&["create-collection", "--set", "Kansai trip"]),
            [json!({"cmd": "create_collection", "kind": "set", "name": "Kansai trip"})]
        );
        assert_eq!(
            parse(&["create-collection", "09-25", "--parent", "4", "7", "8"]),
            [
                json!({"cmd": "create_collection", "kind": "collection", "name": "09-25",
                    "parent_id": 4, "photo_ids": [7, 8]})
            ]
        );
        assert_eq!(
            parse(&["add-to-collection", "5", "7", "8"]),
            [json!({"cmd": "add_to_collection", "collection_id": 5, "photo_ids": [7, 8]})]
        );
        assert_eq!(
            parse(&["remove-from-collection", "5", "8"]),
            [json!({"cmd": "remove_from_collection", "collection_id": 5, "photo_ids": [8]})]
        );
        // A set takes no photos, and a change names at least one.
        assert!(
            Cli::try_parse_from(["rawmakase-ctl", "create-collection", "--set", "a", "7"]).is_err()
        );
        assert!(Cli::try_parse_from(["rawmakase-ctl", "add-to-collection", "5"]).is_err());
    }

    #[test]
    fn dial_turns_are_relative_cc_values() {
        assert_eq!(dial_values(1), [1]);
        assert_eq!(dial_values(-1), [127]);
        assert_eq!(dial_values(-5), [123]);
        assert_eq!(dial_values(70), [63, 7]);
        assert_eq!(dial_values(-64), [65, 127]);
        assert!(dial_values(0).is_empty());
    }

    #[test]
    fn commands_become_requests() {
        let cli = Cli::try_parse_from(["rawmakase-ctl", "dial", "exposure", "--", "-70"]).unwrap();
        let sent = requests(&cli.command).unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0], json!({"cmd": "cc", "cc": 33, "value": 65}));
        let cli = Cli::try_parse_from(["rawmakase-ctl", "press", "shift", "--down"]).unwrap();
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({"cmd": "note", "note": 66, "press": "down"})]
        );
        let cli = Cli::try_parse_from(["rawmakase-ctl", "set", "exposure", "0.5"]).unwrap();
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({"cmd": "set", "param": "exposure", "value": 0.5})]
        );
    }

    #[test]
    fn negative_values_parse_without_double_dash() {
        let cli = Cli::try_parse_from(["rawmakase-ctl", "set", "exposure", "-0.5"]).unwrap();
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({"cmd": "set", "param": "exposure", "value": -0.5})]
        );
        let cli = Cli::try_parse_from(["rawmakase-ctl", "set", "straighten", "-1.5"]).unwrap();
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({"cmd": "set", "param": "straighten", "value": -1.5})]
        );
        let cli = Cli::try_parse_from(["rawmakase-ctl", "-s", "set", "contrast", "-25"]).unwrap();
        assert!(cli.state);
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({"cmd": "set", "param": "contrast", "value": -25.0})]
        );
        let cli = Cli::try_parse_from(["rawmakase-ctl", "set", "contrast", "-25", "-s"]).unwrap();
        assert!(cli.state);
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({"cmd": "set", "param": "contrast", "value": -25.0})]
        );
        let cli = Cli::try_parse_from(["rawmakase-ctl", "turn", "exposure", "-3"]).unwrap();
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({"cmd": "turn", "param": "exposure", "ticks": -3})]
        );
        let cli = Cli::try_parse_from(["rawmakase-ctl", "dial", "Exposure", "-2"]).unwrap();
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({"cmd": "cc", "cc": 33, "value": 126})]
        );
        let cli = Cli::try_parse_from(["rawmakase-ctl", "dial", "exposure", "-70"]).unwrap();
        assert_eq!(
            requests(&cli.command).unwrap(),
            [
                json!({"cmd": "cc", "cc": 33, "value": 65}),
                json!({"cmd": "cc", "cc": 33, "value": 121}),
            ]
        );
        // Existing `--` form keeps working, and non-numeric flags are still parsed as flags.
        let cli = Cli::try_parse_from(["rawmakase-ctl", "set", "exposure", "--", "-0.5"]).unwrap();
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({"cmd": "set", "param": "exposure", "value": -0.5})]
        );
        let cli = Cli::try_parse_from(["rawmakase-ctl", "turn", "exposure", "--", "-3"]).unwrap();
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({"cmd": "turn", "param": "exposure", "ticks": -3})]
        );
        assert_eq!(
            Cli::try_parse_from(["rawmakase-ctl", "set", "exposure", "--help"])
                .err()
                .map(|e| e.kind()),
            Some(clap::error::ErrorKind::DisplayHelp)
        );
        assert_eq!(
            Cli::try_parse_from(["rawmakase-ctl", "set", "exposure", "-s"])
                .err()
                .map(|e| e.kind()),
            Some(clap::error::ErrorKind::MissingRequiredArgument)
        );
        for args in [
            ["rawmakase-ctl", "set", "exposure", "-x"],
            ["rawmakase-ctl", "turn", "exposure", "-x"],
            ["rawmakase-ctl", "dial", "exposure", "-x"],
        ] {
            assert_eq!(
                Cli::try_parse_from(args).err().map(|e| e.kind()),
                Some(clap::error::ErrorKind::UnknownArgument),
                "{args:?}"
            );
        }
    }

    /// `export --color-space` is forwarded to the socket by its names; without it
    /// the request leaves the space out, which means sRGB.
    #[test]
    fn export_forwards_its_color_space() {
        let path = std::env::temp_dir().join("e.tif");
        let path = path.to_str().unwrap();
        let cli = Cli::try_parse_from(["rawmakase-ctl", "export", path]).unwrap();
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({"cmd": "export", "path": path})]
        );
        for name in ["srgb", "adobe-rgb", "prophoto"] {
            let cli = Cli::try_parse_from(["rawmakase-ctl", "export", path, "--color-space", name])
                .unwrap();
            assert_eq!(
                requests(&cli.command).unwrap(),
                [json!({"cmd": "export", "path": path, "color_space": name})]
            );
        }
        assert!(
            Cli::try_parse_from(["rawmakase-ctl", "export", path, "--color-space", "p3"]).is_err()
        );
    }

    #[test]
    fn curve_command_becomes_request_and_enforces_limits() {
        let parse = |args: &[&str]| {
            let mut all = vec!["rawmakase-ctl"];
            all.extend_from_slice(args);
            let cli = Cli::try_parse_from(all).unwrap();
            let sent = requests(&cli.command).unwrap();
            assert_eq!(sent.len(), 1);
            serde_json::from_value::<Request>(sent[0].clone()).unwrap()
        };

        assert_eq!(
            parse(&["curve", "rgb", "0,0", "0.25,0.2", "0.75,0.8", "1,1"]),
            Request::Curve {
                channel: rawmakase_protocol::CurveChannel::Rgb,
                points: vec![[0.0, 0.0], [0.25, 0.2], [0.75, 0.8], [1.0, 1.0]],
            }
        );
        for (name, channel) in [
            ("rgb", rawmakase_protocol::CurveChannel::Rgb),
            ("red", rawmakase_protocol::CurveChannel::Red),
            ("green", rawmakase_protocol::CurveChannel::Green),
            ("blue", rawmakase_protocol::CurveChannel::Blue),
        ] {
            assert_eq!(
                parse(&["curve", name, "0.1,0", "0.9,1"]),
                Request::Curve {
                    channel,
                    points: vec![[0.1, 0.0], [0.9, 1.0]],
                }
            );
        }

        // Global target guards and --state work before or after `curve`.
        let cli = Cli::try_parse_from([
            "rawmakase-ctl",
            "--photo-id",
            "17",
            "--generation",
            "8",
            "--revision",
            "23",
            "curve",
            "rgb",
            "0,0",
            "1,1",
            "--state",
        ])
        .unwrap();
        assert_eq!(cli.photo_id, Some(17));
        assert_eq!(cli.generation, Some(8));
        assert_eq!(cli.revision, Some(23));
        assert!(cli.state);
        assert_eq!(requests(&cli.command).unwrap()[0]["cmd"], "curve");

        // Invalid channel, point count, syntax, or out-of-range coordinates are rejected.
        for bad in [
            vec!["rawmakase-ctl", "curve", "luma", "0,0", "1,1"],
            vec!["rawmakase-ctl", "curve", "rgb"],
            vec!["rawmakase-ctl", "curve", "rgb", "0,0"],
            vec!["rawmakase-ctl", "curve", "rgb", "0.5", "1,1"],
            vec!["rawmakase-ctl", "curve", "rgb", "0,0,0", "1,1"],
            vec!["rawmakase-ctl", "curve", "rgb", "0,1.1", "1,1"],
            vec!["rawmakase-ctl", "curve", "rgb", "0,-0.1", "1,1"],
            vec!["rawmakase-ctl", "curve", "rgb", "--", "-0.1,0", "1,1"],
            vec!["rawmakase-ctl", "curve", "rgb", "NaN,0", "1,1"],
            vec!["rawmakase-ctl", "curve", "rgb", "0,inf", "1,1"],
        ] {
            assert!(Cli::try_parse_from(&bad).is_err(), "{bad:?}");
        }

        // 32 points succeed; 33 points are rejected.
        let mut max_args = vec!["rawmakase-ctl".to_owned(), "curve".into(), "rgb".into()];
        for i in 0..32 {
            let x = i as f32 / 31.0;
            max_args.push(format!("{x:.6},{x:.6}"));
        }
        let cli = Cli::try_parse_from(&max_args).unwrap();
        assert!(requests(&cli.command).is_ok());
        max_args.push("1,1".into());
        assert!(Cli::try_parse_from(&max_args).is_err());

        // Non-increasing or too-close inputs fail validation before sending.
        for bad in [
            vec!["rawmakase-ctl", "curve", "rgb", "0.5,0", "0.5,1"],
            vec!["rawmakase-ctl", "curve", "rgb", "0.8,0.8", "0.2,0.2"],
            vec!["rawmakase-ctl", "curve", "rgb", "0.5,0", "0.5004,1"],
        ] {
            let cli = Cli::try_parse_from(&bad).unwrap();
            assert!(requests(&cli.command).is_err(), "{bad:?}");
        }

        // Validation errors surface before attempting to connect to the app.
        let bad_run = Cli::try_parse_from([
            "rawmakase-ctl",
            "--data-dir",
            "/nonexistent-rawmakase-ctl-test-dir",
            "curve",
            "rgb",
            "0.5,0",
            "0.5,1",
        ])
        .unwrap();
        let err = run(bad_run).unwrap_err();
        assert!(err.contains("increase by at least"), "unexpected: {err}");
    }
}
