//! The requests and events of protocol version 1, with their parameters.
//!
//! `mask.generate` and `mask.setup` serve `[[mask-generator]]`, which manifests
//! declare from `api = 2`; `source-started`, `source-stopped` and
//! `source.report` serve `[[source]]`, and `retouch.generate` serves
//! `[[retouch-generator]]`, from `api = 3`; `export.begin`, `export.file` and
//! `export.end` serve `[[export-destination]]`, from `api = 4`.
//!
//! [`AppRequest`] and [`AppEvent`] go from the app to the program,
//! [`ProgramRequest`] and [`ProgramEvent`] the other way. Each reads from a
//! [`Message::Req`](crate::Message::Req)'s method and parameters with `parse`,
//! which tells a method this version doesn't know
//! ([`ErrorCode::UnknownMethod`]) from parameters that don't fit it
//! ([`ErrorCode::InvalidRequest`]). Parameters ignore fields they don't know.
use crate::buffer::{
    Access, Alpha, Buffer, MAX_REQUEST_BYTES, Meaning, Primaries, Region, Sample, Space, Transfer,
    White,
};
use crate::controls::Control;
use crate::message::{ErrorCode, RemoteError};
use crate::viewer::ViewerInput;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::PathBuf;

/// Requests the app sends a program.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "m", content = "p")]
pub enum AppRequest {
    /// The handshake, the first message of a session. Answered with
    /// [`HelloReply`].
    #[serde(rename = "hello")]
    Hello(Hello),
    /// Runs a command. Answered with whatever the command returns (`null` for
    /// nothing); its edits arrive meanwhile as `propose.settings`.
    #[serde(rename = "command.run")]
    CommandRun(CommandRun),
    /// A panel is shown. Answered with [`Controls`].
    #[serde(rename = "panel.open")]
    PanelOpen(PanelOpen),
    /// The user committed a control's new value. Answered with [`Controls`].
    #[serde(rename = "panel.changed")]
    PanelChanged(PanelChanged),
    /// The user clicked a button. Answered with [`Controls`].
    #[serde(rename = "panel.clicked")]
    PanelClicked(PanelClicked),
    /// Generates a mask's coverage. Answered with [`MaskGenerated`].
    #[serde(rename = "mask.generate")]
    MaskGenerate(MaskGenerate),
    /// Installs what a mask generator needs, such as its model, after it
    /// answered `needs_setup` and the user agreed. Answered with `null`.
    #[serde(rename = "mask.setup")]
    MaskSetup(MaskSetup),
    /// Generates new pixels for a painted area of a region of the photo (an
    /// object removed). Answered with [`RetouchGenerated`]. Sent only to a
    /// program serving `api = 3` or later.
    #[serde(rename = "retouch.generate")]
    RetouchGenerate(RetouchGenerate),
    /// A delivery to an export destination starts: an export with it under
    /// Send To was queued. Answered with nothing once the destination takes
    /// it. Sent only to a program serving `api = 4` or later, as are
    /// `export.file` and `export.end`.
    #[serde(rename = "export.begin")]
    ExportBegin(ExportBegin),
    /// One file of a delivery, as soon as the export has written it.
    /// Answered with nothing once received; how it went is in
    /// [`ExportEnded`].
    #[serde(rename = "export.file")]
    ExportFile(ExportFile),
    /// A delivery's last request, after its export ended (also when it was
    /// cancelled). Answered with [`ExportEnded`] once the files are sent.
    #[serde(rename = "export.end")]
    ExportEnd(ExportEnd),
    /// Asks a raw converter whether it takes a camera file, and for the
    /// image's facts. Answered with [`RawOpened`]. Sent only to a program
    /// serving `api = 7` or later, as is `raw.strip`.
    #[serde(rename = "raw.open")]
    RawOpen(RawOpen),
    /// Asks for one strip of the converted image's rows. Answered with
    /// `null` once the strip's buffer is written.
    #[serde(rename = "raw.strip")]
    RawStrip(RawStrip),
}

/// Requests a program sends the app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "m", content = "p")]
pub enum ProgramRequest {
    /// What the app's control layer can do: its parameters and actions, as
    /// `rawmakase control capabilities` prints them.
    #[serde(rename = "read.capabilities")]
    ReadCapabilities(Empty),
    /// Whether the app runs an action written in the control layer's
    /// notation (an action name, `cmd+shift+z`, `hold:shift`), so a program
    /// can check one a user typed. Answered with [`ActionSupport`].
    #[serde(rename = "read.action")]
    ReadAction(ReadAction),
    /// The Library's selection. Answered with [`Snapshot`].
    #[serde(rename = "read.selection")]
    ReadSelection(Empty),
    /// The photo open in Develop. Answered with [`Snapshot`] (no photo when
    /// none is open).
    #[serde(rename = "read.open-photo")]
    ReadOpenPhoto(Empty),
    /// Photos by id. Answered with [`Snapshot`].
    #[serde(rename = "read.photos")]
    ReadPhotos(ReadPhotos),
    /// Settings changes for the photos of a snapshot. Answered with
    /// [`Proposed`].
    #[serde(rename = "propose.settings")]
    ProposeSettings(ProposeSettings),
    /// A device of a control adapter connected, disconnected or went away.
    /// Answered with `null`.
    #[serde(rename = "adapter.device")]
    AdapterDevice(AdapterDevice),
    /// Operations from a device. Answered with [`Operated`].
    #[serde(rename = "adapter.operate")]
    AdapterOperate(AdapterOperate),
    /// A notification for the user. Answered with `null`.
    #[serde(rename = "notify")]
    Notify(Notify),
    /// The extension's entry in the status line, or none. Answered with `null`.
    #[serde(rename = "status")]
    Status(Status),
    /// Files a source found complete, for the app to add to the catalog of
    /// the source's scope. Answered with [`Reported`] once they are added.
    #[serde(rename = "source.report")]
    SourceReport(SourceReport),
}

/// Events the app sends a program.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "e", content = "p")]
pub enum AppEvent {
    /// One of the extension's settings changed.
    #[serde(rename = "setting-changed")]
    SettingChanged(SettingChanged),
    /// The Library's selection changed; read it with `read.selection`.
    #[serde(rename = "selection-changed")]
    SelectionChanged(Empty),
    /// Another photo opened in Develop, or none.
    #[serde(rename = "photo-opened")]
    PhotoOpened(PhotoOpened),
    /// The catalog closed: tokens from it are refused from now on.
    #[serde(rename = "catalog-closed")]
    CatalogClosed(Empty),
    /// A source may report files now, in a scope of its own: the catalog open
    /// now, for which the user turned the source on.
    #[serde(rename = "source-started")]
    SourceStarted(SourceStarted),
    /// A source's scope ended: its catalog closed, or the user turned the
    /// source off for it. Reports in it are refused from now on.
    #[serde(rename = "source-stopped")]
    SourceStopped(SourceStopped),
    /// A delivery stopped before its `export.end` was answered (Stop, or a
    /// request of it that failed): nothing more of it comes, and what it
    /// still sends in the background should stop.
    #[serde(rename = "export-stopped")]
    ExportStopped(ExportStopped),
    /// The app is quitting: the channel closes next, and the program is ended
    /// if it hasn't exited by the quit deadline.
    #[serde(rename = "quitting")]
    Quitting(Empty),
}

/// Events a program sends the app.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "e", content = "p")]
pub enum ProgramEvent {
    /// New controls for an open panel.
    #[serde(rename = "panel-update")]
    PanelUpdate(PanelUpdate),
}

/// Reads a request or an event from its name and parameters.
macro_rules! parse_tagged {
    ($type:ty, $tag:literal, $content:literal) => {
        impl $type {
            /// Reads it from its name and parameters (`null` for none).
            pub fn parse(name: &str, params: Value) -> Result<Self, RemoteError> {
                parse_tagged::<Self>(Self::NAMES, $tag, $content, name, params)
            }
            /// Its name and parameters.
            pub fn into_parts(self) -> (String, Value) {
                into_parts(self, $tag, $content)
            }
        }
    };
}
parse_tagged!(AppRequest, "m", "p");
parse_tagged!(ProgramRequest, "m", "p");
parse_tagged!(AppEvent, "e", "p");
parse_tagged!(ProgramEvent, "e", "p");

impl AppRequest {
    /// Every method name.
    pub const NAMES: &[&str] = &[
        "hello",
        "command.run",
        "panel.open",
        "panel.changed",
        "panel.clicked",
        "mask.generate",
        "mask.setup",
        "retouch.generate",
        "export.begin",
        "export.file",
        "export.end",
        "raw.open",
        "raw.strip",
    ];
}
impl ProgramRequest {
    /// Every method name.
    pub const NAMES: &[&str] = &[
        "read.capabilities",
        "read.action",
        "read.selection",
        "read.open-photo",
        "read.photos",
        "propose.settings",
        "adapter.device",
        "adapter.operate",
        "notify",
        "status",
        "source.report",
    ];
    /// Whether the request reports a lifecycle change the host applies on its
    /// reader thread, outside the queue of operations, so it is never held up
    /// behind them (a device's disconnection behind a burst of its input).
    pub fn is_lifecycle(method: &str) -> bool {
        method == "adapter.device"
    }
}
impl AppEvent {
    /// Every event name.
    pub const NAMES: &[&str] = &[
        "setting-changed",
        "selection-changed",
        "photo-opened",
        "catalog-closed",
        "source-started",
        "source-stopped",
        "export-stopped",
        "quitting",
    ];
}
impl ProgramEvent {
    /// Every event name.
    pub const NAMES: &[&str] = &["panel-update"];
}

fn parse_tagged<T: DeserializeOwned>(
    names: &[&str],
    tag: &str,
    content: &str,
    name: &str,
    params: Value,
) -> Result<T, RemoteError> {
    if !names.contains(&name) {
        return Err(RemoteError::new(
            ErrorCode::UnknownMethod,
            format!("{name} is not part of protocol {}", crate::PROTOCOL),
        ));
    }
    // A method without parameters may be sent without them.
    let params = if params.is_null() {
        Value::Object(Map::new())
    } else {
        params
    };
    let mut tagged = Map::new();
    tagged.insert(tag.into(), Value::String(name.into()));
    tagged.insert(content.into(), params);
    serde_json::from_value(Value::Object(tagged))
        .map_err(|e| RemoteError::new(ErrorCode::InvalidRequest, format!("{name}: {e}")))
}

fn into_parts<T: Serialize>(value: T, tag: &str, content: &str) -> (String, Value) {
    let Ok(Value::Object(mut tagged)) = serde_json::to_value(value) else {
        unreachable!("an adjacently tagged enum serializes as an object");
    };
    let name = match tagged.remove(tag) {
        Some(Value::String(name)) => name,
        _ => unreachable!("the tag is a string"),
    };
    (name, tagged.remove(content).unwrap_or(Value::Null))
}

/// No parameters. Reads from `{}` and ignores any fields.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Empty {}

/// `hello`'s parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    /// The app's [`crate::PROTOCOL`].
    pub protocol: u32,
    /// The app's version, for example `0.5.0`.
    pub app_version: String,
    /// The extension's id, as its manifest states it.
    pub extension: String,
    /// The extension's settings, by id, with their defaults filled in.
    #[serde(default)]
    pub settings: Map<String, Value>,
    /// The contributions its manifest declares, as `<table>/<id>` (for example
    /// `command/auto-film-look`, `control-adapter/midi`).
    #[serde(default)]
    pub contributions: Vec<String>,
    /// The extension's private data folder, kept across versions.
    pub data_dir: PathBuf,
    /// The extension's cache folder, which the app may empty.
    pub cache_dir: PathBuf,
    /// This program start's number, issued by the app, so that a restarted
    /// program's devices are never taken for the previous run's.
    pub session: u64,
}

/// What a program answers `hello` with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloReply {
    /// The program's [`crate::PROTOCOL`].
    pub protocol: u32,
    /// The declared contributions it implements, as `<table>/<id>`.
    #[serde(default)]
    pub implements: Vec<String>,
}

/// `command.run`'s parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandRun {
    /// The command's id within its extension.
    pub command: String,
    /// What the command applies to (its manifest's `applies-to`), read when it
    /// was run: none for `none`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Snapshot>,
    /// Viewer input (its manifest's `input`), a [`ViewerInput`] written as
    /// JSON; `null` for none. Read it with [`CommandRun::viewer_input`].
    #[serde(default)]
    pub input: Value,
}

impl CommandRun {
    /// [`CommandRun::input`] read and checked ([`ViewerInput::validate`]):
    /// `None` for `null`. Input that doesn't read as a [`ViewerInput`] or
    /// doesn't validate is an [`ErrorCode::InvalidRequest`].
    pub fn viewer_input(&self) -> Result<Option<ViewerInput>, RemoteError> {
        if self.input.is_null() {
            return Ok(None);
        }
        let input = ViewerInput::deserialize(&self.input).map_err(|e| {
            RemoteError::new(
                ErrorCode::InvalidRequest,
                format!("the viewer input doesn't read: {e}"),
            )
        })?;
        input.validate()?;
        Ok(Some(input))
    }
}

/// The longest [`MaskGenerated::model`] and [`MaskGenerated::model_key`], in
/// bytes.
pub const MAX_MODEL_LEN: usize = 128;

/// How a mask generator refines a mask's boundary against the photo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MaskEdgeMode {
    /// Crisp edge snapped to photo colors with contrast narrowing.
    Crisp,
    /// Soft edge (default): widens the boundary band and uses local color-line
    /// matting so hair, fur, feathers, foliage and soft transitions keep
    /// fractional coverage.
    #[default]
    Soft,
}

/// Optional edge refinement controls for [`MaskGenerate`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MaskEdge {
    /// How the boundary is refined against the photo.
    #[serde(default)]
    pub mode: MaskEdgeMode,
    /// Shift the edge inward (`-1.0..0.0`) or outward (`0.0..1.0`) before
    /// snapping to the photo's edges.
    #[serde(default)]
    pub shift: f32,
    /// Soften the refined edge (`0.0..=1.0`).
    #[serde(default)]
    pub feather: f32,
}

impl MaskEdge {
    /// Whether all controls are at their defaults.
    pub fn is_default(self) -> bool {
        self.mode == MaskEdgeMode::default()
            && self.shift.abs() <= 1e-4
            && (0.0..=1e-4).contains(&self.feather)
    }
}

/// `mask.generate`'s parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaskGenerate {
    /// The mask generator's id within its extension.
    pub generator: String,
    /// The viewer input, or none for an automatic mask.
    #[serde(default)]
    pub input: Option<ViewerInput>,
    /// The photo as the model sees it: the whole image frame in 8-bit sRGB,
    /// three channels, read ([`MaskGenerate::IMAGE`]).
    pub image: Buffer,
    /// Where the program writes the coverage: 8-bit, one channel, the image's
    /// size and region, written.
    pub coverage: Buffer,
    /// The app's digest of the image's size, pixels and how it was rendered,
    /// so the program can keep its analysis of a photo without hashing.
    pub image_key: String,
    /// Which candidate mask to return when the generator offers several scopes
    /// for one prompt (ordered smallest to largest). `None` asks for the
    /// generator's default choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<u8>,
    /// Optional edge refinement settings. `None` uses the generator's defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<MaskEdge>,
}
/// `raw.open`'s parameters: whether the converter takes this file, and the
/// image facts the app allocates strip buffers from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RawOpen {
    /// The raw converter's id within its extension.
    pub converter: String,
    /// The camera file, absolute.
    pub path: PathBuf,
    /// The app's identity of the file (size and content digest), so a
    /// converter's own cache can tell a changed file from its path alone.
    pub identity: String,
    /// The visible area's width the app's own decode reports, which the
    /// converted image must match.
    pub width: u32,
    /// The visible area's height, as [`RawOpen::width`].
    pub height: u32,
}

/// What `raw.open` answers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RawOpened {
    /// Whether the converter takes this file. `false` is not an error: the
    /// app decodes the file as always, without retrying this converter for
    /// it in the session.
    pub supported: bool,
    /// Whether the converted image's clipped highlights are already
    /// reconstructed: the app then skips its own highlight recovery, whose
    /// per-pixel rule would pull the reconstruction toward neutral.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recovered: bool,
}

/// `raw.strip`'s parameters: one horizontal strip of the converted image.
/// The strip's buffer is 3-channel `f32` linear camera RGB on the decode's
/// normalized scale (black 0, the sensor's white 1), white balance not
/// applied, values above 1 kept (reconstructed highlights).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RawStrip {
    /// The raw converter's id within its extension.
    pub converter: String,
    /// The camera file, absolute, as `raw.open` was asked.
    pub path: PathBuf,
    /// The file's identity, as `raw.open` was asked.
    pub identity: String,
    /// The strip's first row in the converted image.
    pub y0: u32,
    /// One past the strip's last row.
    pub y1: u32,
    /// Where the program writes the strip: 3-channel `f32`,
    /// [`RawStrip::PIXELS`], the image's width by `y1 − y0` rows, written.
    pub buffer: Buffer,
}

impl RawOpen {
    /// Checks the request's shape.
    pub fn validate(&self) -> Result<(), RemoteError> {
        let fail = |why: &str| Err(RemoteError::new(ErrorCode::InvalidRequest, why));
        if self.converter.is_empty() {
            return fail("raw.open names no converter");
        }
        if self.identity.is_empty() {
            return fail("raw.open carries no identity");
        }
        if self.width == 0 || self.height == 0 {
            return fail("raw.open names an empty image");
        }
        Ok(())
    }
}

impl RawStrip {
    /// What a strip's pixels are: linear camera RGB, unassociated.
    pub const PIXELS: Meaning = Meaning::Color {
        primaries: Primaries::Camera,
        white: White::Camera,
        transfer: Transfer::Linear,
        alpha: Alpha::None,
    };

    /// Checks the buffer ([`Buffer::validate`]) and the strip contract's
    /// shape: 3-channel `f32` [`RawStrip::PIXELS`] for writing, `y1 − y0`
    /// rows in the camera space, one handle within [`MAX_REQUEST_BYTES`].
    pub fn validate(&self) -> Result<(), RemoteError> {
        let fail = |why: &str| Err(RemoteError::new(ErrorCode::InvalidRequest, why));
        if self.converter.is_empty() {
            return fail("raw.strip names no converter");
        }
        if self.identity.is_empty() {
            return fail("raw.strip carries no identity");
        }
        if self.y1 <= self.y0 {
            return fail("raw.strip rows are empty or inverted");
        }
        self.buffer.validate()?;
        let b = &self.buffer;
        if b.channels != 3 || b.sample != Sample::F32 || b.meaning != Self::PIXELS {
            return fail("the strip is 3-channel f32 linear camera RGB");
        }
        if b.access != Access::Write {
            return fail("the strip's buffer is written by the program");
        }
        if b.height != self.y1 - self.y0 {
            return fail("the strip's buffer height is y1 − y0");
        }
        if b.region.space != Space::Camera || b.region.overlap != 0 {
            return fail("the strip lies in the camera space without overlap");
        }
        if b.handle != 0 {
            return fail("the strip's buffer is the request's one handle");
        }
        if b.bytes > MAX_REQUEST_BYTES {
            return fail("the strip is over the request's budget");
        }
        Ok(())
    }
}

impl MaskGenerate {
    /// What a mask request's image is: 8-bit sRGB, as the selection models
    /// take it.
    pub const IMAGE: Meaning = Meaning::Color {
        primaries: Primaries::Srgb,
        white: White::D65,
        transfer: Transfer::Srgb,
        alpha: Alpha::None,
    };

    /// Checks the input and both buffers ([`ViewerInput::validate`],
    /// [`Buffer::validate`]), and that they have the mask contract's shape,
    /// which is narrower than what a [`Buffer`] can describe:
    ///
    /// - the image is 3-channel `u8` [`MaskGenerate::IMAGE`] for reading, over
    ///   the whole image frame (`[0, 0, 1, 1]`, no overlap);
    /// - the coverage is 1-channel `u8` [`Meaning::Coverage`] for writing,
    ///   with the image's width, height and region;
    /// - they are in two handles, together within [`MAX_REQUEST_BYTES`].
    pub fn validate(&self) -> Result<(), RemoteError> {
        let fail = |why: &str| Err(RemoteError::new(ErrorCode::InvalidRequest, why));
        if let Some(input) = &self.input {
            input.validate()?;
        }
        if let Some(edge) = self.edge {
            if !edge.shift.is_finite() || !(-1.0..=1.0).contains(&edge.shift) {
                return fail("edge.shift must be finite and within -1.0..=1.0");
            }
            if !edge.feather.is_finite() || !(0.0..=1.0).contains(&edge.feather) {
                return fail("edge.feather must be finite and within 0.0..=1.0");
            }
        }
        self.image.validate()?;
        self.coverage.validate()?;
        let (image, coverage) = (&self.image, &self.coverage);
        let whole = |region: &Region| {
            region.space == Space::ImageFrame
                && region.rect == [0.0, 0.0, 1.0, 1.0]
                && region.overlap == 0
        };
        if image.channels != 3
            || image.sample != Sample::U8
            || image.meaning != Self::IMAGE
            || image.access != Access::Read
        {
            return fail("the image must be 3-channel 8-bit sRGB, for reading");
        }
        if !whole(&image.region) {
            return fail("the image must cover the whole image frame, without overlap");
        }
        if coverage.channels != 1
            || coverage.sample != Sample::U8
            || coverage.meaning != Meaning::Coverage
            || coverage.access != Access::Write
        {
            return fail("the coverage must be 1-channel 8-bit coverage, for writing");
        }
        if (image.width, image.height) != (coverage.width, coverage.height)
            || image.region != coverage.region
        {
            return fail("the coverage must match the image's size and region");
        }
        if image.handle == coverage.handle {
            return fail("the image and the coverage share a handle");
        }
        if image.bytes.saturating_add(coverage.bytes) > MAX_REQUEST_BYTES {
            return fail("the buffers are over the request's budget");
        }
        Ok(())
    }
}

/// Maximum number of candidate scopes a mask generator may report for one prompt.
pub const MAX_CANDIDATES: u8 = 16;

/// What a program answers `mask.generate` with, once it has written the
/// coverage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaskGenerated {
    /// The model that made the mask, saved with it as its provenance, for
    /// example `sam2.1-hiera-small@<16 hex digits>`. At most
    /// [`MAX_MODEL_LEN`] bytes.
    pub model: String,
    /// Everything besides the pixels that the coverage depends on: the
    /// model's identity and weights, and the versions of its contract and
    /// processing. Saved in the mask's input identity, so a change here names
    /// a change in results. At most [`MAX_MODEL_LEN`] bytes.
    pub model_key: String,
    /// Set when nothing was found; the coverage is then not used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub empty: Option<EmptyMask>,
    /// Index of the returned candidate (`0..candidates`) when the generator
    /// offers more than one scope for the prompt (ordered smallest to largest).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<u8>,
    /// Number of distinct candidate scopes the generator has for this prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidates: Option<u8>,
}
impl MaskGenerated {
    /// Checks that `model` and `model_key` are not empty and at most
    /// [`MAX_MODEL_LEN`] bytes, and that any candidate index is in range.
    pub fn validate(&self) -> Result<(), RemoteError> {
        for (name, value) in [("model", &self.model), ("model_key", &self.model_key)] {
            if value.is_empty() || value.len() > MAX_MODEL_LEN {
                return Err(RemoteError::new(
                    ErrorCode::InvalidRequest,
                    format!("{name} is {} bytes, not 1 to {MAX_MODEL_LEN}", value.len()),
                ));
            }
        }
        match (self.candidate, self.candidates) {
            (None, None) => {}
            (Some(c), Some(n)) if (1..=MAX_CANDIDATES).contains(&n) && c < n => {}
            (Some(c), Some(n)) => {
                return Err(RemoteError::new(
                    ErrorCode::InvalidRequest,
                    format!(
                        "candidate {c} / {n} is out of range (expected 1..={MAX_CANDIDATES} and candidate < candidates)"
                    ),
                ));
            }
            _ => {
                return Err(RemoteError::new(
                    ErrorCode::InvalidRequest,
                    "candidate and candidates must either both be set or both be omitted",
                ));
            }
        }
        Ok(())
    }
}

/// The longest side of a `retouch.generate` request's buffers, in pixels.
pub const MAX_RETOUCH_SIDE: u32 = 2048;

/// `retouch.generate`'s parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RetouchGenerate {
    /// The retouch generator's id within its extension.
    pub generator: String,
    /// The region of the photo around the painted area, upright, as 8-bit
    /// sRGB ([`RetouchGenerate::IMAGE`]), for reading. Its region names
    /// where it lies in the image frame and its scale.
    pub image: Buffer,
    /// How much of each pixel the user painted, 0 to 255, for reading: the
    /// image's size and region.
    pub coverage: Buffer,
    /// Where the program writes the region with the painted area
    /// regenerated: the image's size, region and meaning, for writing.
    /// Outside the painted area the app keeps its own pixels.
    pub result: Buffer,
    /// The app's digest of the image's and the coverage's sizes, pixels and
    /// how they were rendered.
    pub image_key: String,
}

impl RetouchGenerate {
    /// What a retouch request's image and result are: 8-bit sRGB.
    pub const IMAGE: Meaning = MaskGenerate::IMAGE;

    /// Checks the three buffers ([`Buffer::validate`]) and that they have the
    /// retouch contract's shape:
    ///
    /// - the image is 3-channel `u8` [`RetouchGenerate::IMAGE`] for reading,
    ///   in the image frame without overlap, at most [`MAX_RETOUCH_SIDE`]
    ///   along either side;
    /// - the coverage is 1-channel `u8` [`Meaning::Coverage`] for reading,
    ///   and the result 3-channel `u8` [`RetouchGenerate::IMAGE`] for
    ///   writing, both with the image's width, height and region;
    /// - they are in three handles, together within [`MAX_REQUEST_BYTES`].
    pub fn validate(&self) -> Result<(), RemoteError> {
        let fail = |why: &str| Err(RemoteError::new(ErrorCode::InvalidRequest, why));
        self.image.validate()?;
        self.coverage.validate()?;
        self.result.validate()?;
        let (image, coverage, result) = (&self.image, &self.coverage, &self.result);
        let colour = |b: &Buffer, access: Access| {
            b.channels == 3
                && b.sample == Sample::U8
                && b.meaning == Self::IMAGE
                && b.access == access
        };
        if !colour(image, Access::Read) {
            return fail("the image must be 3-channel 8-bit sRGB, for reading");
        }
        if image.region.space != Space::ImageFrame || image.region.overlap != 0 {
            return fail("the image must lie in the image frame, without overlap");
        }
        if image.width > MAX_RETOUCH_SIDE || image.height > MAX_RETOUCH_SIDE {
            return fail("the image is larger than a retouch request may be");
        }
        if coverage.channels != 1
            || coverage.sample != Sample::U8
            || coverage.meaning != Meaning::Coverage
            || coverage.access != Access::Read
        {
            return fail("the coverage must be 1-channel 8-bit coverage, for reading");
        }
        if !colour(result, Access::Write) {
            return fail("the result must be 3-channel 8-bit sRGB, for writing");
        }
        for other in [coverage, result] {
            if (image.width, image.height) != (other.width, other.height)
                || image.region != other.region
            {
                return fail("the coverage and the result must match the image's size and region");
            }
        }
        let handles = [image.handle, coverage.handle, result.handle];
        if handles[0] == handles[1] || handles[0] == handles[2] || handles[1] == handles[2] {
            return fail("the buffers share a handle");
        }
        let total = image
            .bytes
            .saturating_add(coverage.bytes)
            .saturating_add(result.bytes);
        if total > MAX_REQUEST_BYTES {
            return fail("the buffers are over the request's budget");
        }
        Ok(())
    }
}

/// What a program answers `retouch.generate` with, once it has written the
/// result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetouchGenerated {
    /// The model that made the pixels, saved with the patch as its
    /// provenance, for example `bria/fibo-edit-1.5/eraser`. At most
    /// [`MAX_MODEL_LEN`] bytes.
    pub model: String,
    /// Everything besides the pixels that the result depends on (the
    /// service, the model and its options). At most [`MAX_MODEL_LEN`] bytes.
    pub model_key: String,
    /// What it did, in the user's words, for the spot to show: the prompt it
    /// was given, say. One line, 1 to [`MAX_SUMMARY_LEN`] bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// The longest summary a retouch answer carries, in bytes.
pub const MAX_SUMMARY_LEN: usize = 256;
impl RetouchGenerated {
    /// Checks that `model` and `model_key` are 1 to [`MAX_MODEL_LEN`] bytes,
    /// without control characters, as a saved patch keeps them.
    pub fn validate(&self) -> Result<(), RemoteError> {
        MaskGenerated {
            model: self.model.clone(),
            model_key: self.model_key.clone(),
            empty: None,
            candidate: None,
            candidates: None,
        }
        .validate()?;
        for (name, value) in [("model", &self.model), ("model_key", &self.model_key)] {
            if value.chars().any(char::is_control) {
                return Err(RemoteError::new(
                    ErrorCode::InvalidRequest,
                    format!("{name} holds a control character"),
                ));
            }
        }
        if let Some(summary) = &self.summary
            && (summary.is_empty()
                || summary.trim() != summary
                || summary.len() > MAX_SUMMARY_LEN
                || summary.chars().any(char::is_control))
        {
            return Err(RemoteError::new(
                ErrorCode::InvalidRequest,
                format!(
                    "the summary must be trimmed, on one line and 1 to {MAX_SUMMARY_LEN} bytes"
                ),
            ));
        }
        Ok(())
    }
}

/// Why a mask generator found nothing, for the message the app shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmptyMask {
    /// No subject stands out.
    NoSubject,
    /// No sky is in the photo.
    NoSky,
    /// Nothing is where the user pointed.
    NothingThere,
}

/// `mask.setup`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaskSetup {
    /// The mask generator's id within its extension.
    pub generator: String,
}

/// `panel.open`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelOpen {
    /// The panel's id within its extension.
    pub panel: String,
}

/// `panel.changed`'s parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelChanged {
    /// The panel's id.
    pub panel: String,
    /// The control's id.
    pub control: String,
    /// The control's new value, of its kind's type.
    pub value: Value,
}

/// `panel.clicked`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelClicked {
    /// The panel's id.
    pub panel: String,
    /// The button's id.
    pub control: String,
}

/// What a program answers a `panel.*` request with, and `panel-update`'s
/// contents.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Controls {
    /// The panel's controls, whole.
    pub controls: Vec<Control>,
}

/// `panel-update`'s parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelUpdate {
    /// The panel's id.
    pub panel: String,
    /// Its controls, whole.
    pub controls: Vec<Control>,
}

/// `setting-changed`'s parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SettingChanged {
    /// The setting's id.
    pub id: String,
    /// Its new value.
    pub value: Value,
}

/// `photo-opened`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhotoOpened {
    /// The catalog id of the photo now open, or none.
    #[serde(default)]
    pub photo: Option<i64>,
}

/// `read.action`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadAction {
    /// The action, as an [`Operation::Action`] would carry it.
    pub spec: String,
}

/// What `read.action` answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionSupport {
    /// Whether a device's button may be bound to it: an action the app runs,
    /// a shortcut that stands for one, or a held modifier.
    pub supported: bool,
}

/// `read.photos`' parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadPhotos {
    /// The photos' catalog ids.
    pub ids: Vec<i64>,
}

/// What a read returns: photos as they were when read, and the token that
/// names that state for a later proposal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Opaque to the program; sent back unchanged with a proposal, which the
    /// app refuses photo by photo where the state it names moved on.
    pub token: String,
    /// The photos read.
    pub photos: Vec<Photo>,
}

/// One photo of a [`Snapshot`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Photo {
    /// The catalog id.
    pub id: i64,
    /// The file's path on this computer.
    pub path: PathBuf,
    /// The photo's develop settings, in the control layer's names and units.
    #[serde(default)]
    pub settings: Map<String, Value>,
    /// Why its settings couldn't be read (an edit that can't be read, a file
    /// that can't be opened): `settings` is then empty, and a proposal for
    /// the photo is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `propose.settings`' parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProposeSettings {
    /// The id of the app's `command.run` request this proposal belongs to,
    /// which must still be in flight: a proposal after that request was
    /// answered, cancelled or timed out is refused with
    /// [`ErrorCode::NotAdmitted`] and changes nothing.
    pub op: u64,
    /// The token of the snapshot the changes were computed from.
    pub token: String,
    /// The changes, per photo.
    pub changes: Vec<SettingsChange>,
}

/// One photo's changes in a proposal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SettingsChange {
    /// The catalog id, one of the snapshot's photos.
    pub photo: i64,
    /// The settings to set, in the control layer's names and units.
    pub settings: Map<String, Value>,
}

/// What `propose.settings` answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposed {
    /// The photos changed, each as one History step.
    pub applied: Vec<i64>,
    /// The photos refused, with why.
    pub refused: Vec<Refused>,
}

/// A photo a proposal didn't change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    /// The catalog id.
    pub photo: i64,
    /// Why: [`ErrorCode::StaleTarget`], or the control layer's code.
    pub code: ErrorCode,
}

/// `adapter.device`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterDevice {
    /// The control adapter's id within its extension.
    pub adapter: String,
    /// The device's id, stable while it stays connected.
    pub device: String,
    /// What happened to it.
    pub state: DeviceState,
    /// Counts up each time the device connects, so operations from before a
    /// disconnection are told apart from those after it.
    pub epoch: u64,
}

/// A device's lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceState {
    /// The device is there and its operations are admitted.
    Connected,
    /// The device is gone for now; operations of its epoch are refused.
    Disconnected,
    /// The device is gone for good.
    Removed,
}

/// `adapter.operate`'s parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdapterOperate {
    /// The control adapter's id.
    pub adapter: String,
    /// The device the operations come from.
    pub device: String,
    /// The device's epoch they were made in; refused unless it is current.
    pub epoch: u64,
    /// The operations, applied in order with the app's device semantics.
    pub ops: Vec<Operation>,
}

/// What a device does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Operation {
    /// A relative turn of a parameter's dial, in ticks.
    Adjust {
        /// The control layer's parameter name.
        param: String,
        /// Signed ticks.
        ticks: i32,
    },
    /// An absolute position of a parameter's fader, mapped onto its range.
    Value {
        /// The control layer's parameter name.
        param: String,
        /// 0 to 127.
        value: u8,
    },
    /// A turn of the photo dial: the app accumulates `detent` ticks for one
    /// photo, and drops ticks where the dial does nothing (the Library grid).
    Photo {
        /// Signed ticks.
        ticks: i32,
        /// Ticks per photo.
        detent: u32,
    },
    /// An action in the control layer's notation (for example
    /// `undo`, `cmd+shift+z`).
    Action {
        /// The action.
        spec: String,
        /// Move to the next photo afterwards, as Shift does.
        #[serde(default)]
        advance: bool,
    },
}

/// What `adapter.operate` answers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operated {
    /// How many operations ran.
    pub applied: u32,
}

/// `notify`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notify {
    /// How it is shown.
    pub level: Level,
    /// The text.
    pub text: String,
}

/// A notification's weight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Something done.
    Info,
    /// Something the user should look at.
    Warning,
    /// Something that failed.
    Error,
}

/// `status`' parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// The text the status line shows while the program works; none removes
    /// it.
    pub text: Option<String>,
}

/// `source-started`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceStarted {
    /// The source's id within its extension.
    pub source: String,
    /// The scope's number, issued by the app and never reused: a report
    /// names it, and is refused once the scope has stopped.
    pub scope: u64,
    /// The name of the catalog the scope adds to, for the program to show.
    pub catalog: String,
}

/// `source-stopped`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceStopped {
    /// The source's id within its extension.
    pub source: String,
    /// The scope that ended.
    pub scope: u64,
}

/// The most files one [`SourceReport`] names, so its reply stays well inside
/// a protocol line and adding them stays bounded.
pub const MAX_REPORTED_FILES: usize = 200;

/// `source.report`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceReport {
    /// The source's id within its extension.
    pub source: String,
    /// The scope the files were found in, from `source-started`.
    pub scope: u64,
    /// The folder the source puts its files in, absolute: each file is in it
    /// or below it. Placed as Add Folder places a folder it is given: where
    /// no catalog folder holds it, it becomes a new root.
    pub folder: PathBuf,
    /// The files, absolute, each complete: written whole and closed.
    pub files: Vec<PathBuf>,
    /// Show the last file this report added, in the order reported: it
    /// becomes the Library's selected photo, and opens in Develop when
    /// Develop is open, as a tethered capture does. A file the catalog had
    /// already is never shown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub show: bool,
    /// Convert the photos this report adds as film negatives
    /// ([`ReportedNegative`]); `None`, the default, adds them as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub negative: Option<ReportedNegative>,
}

/// The film a [`SourceReport`]'s new photos are negatives of: each gets the
/// Negative panel's Film choice and then its Auto, as an edit of the photo. A
/// photo the catalog had already, one that came with an edit (a sidecar's
/// settings) and one whose starting edit already converts a negative are
/// left as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportedNegative {
    /// B&W for a file that says it is monochrome (a monochrome DNG), Color
    /// for any other. Nothing is guessed from the picture.
    Auto,
    /// A colour negative.
    Color,
    /// A black & white negative.
    Bw,
}
impl SourceReport {
    /// Checks the shape the app relies on before it looks at a file: one
    /// to [`MAX_REPORTED_FILES`] files, every path absolute.
    pub fn validate(&self) -> Result<(), RemoteError> {
        let fail = |why: String| Err(RemoteError::new(ErrorCode::InvalidRequest, why));
        if self.files.is_empty() || self.files.len() > MAX_REPORTED_FILES {
            return fail(format!(
                "a report names {} files, not 1 to {MAX_REPORTED_FILES}",
                self.files.len()
            ));
        }
        if !self.folder.is_absolute() {
            return fail(format!("{} is not an absolute path", self.folder.display()));
        }
        if let Some(file) = self.files.iter().find(|f| !f.is_absolute()) {
            return fail(format!("{} is not an absolute path", file.display()));
        }
        Ok(())
    }
}

/// What `source.report` answers, once the files are added.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reported {
    /// How many photos the report added; the others were there already.
    pub added: u32,
    /// The files now in the catalog, added or already there, in the order
    /// reported.
    pub photos: Vec<ReportedPhoto>,
    /// The files not added, with why.
    pub refused: Vec<RefusedFile>,
    /// How many photos the conversion the report asked for
    /// ([`SourceReport::negative`]) was started on: the photos added, or 0
    /// when it couldn't start. Present, 0 too, whenever the report asked. A
    /// photo the conversion then leaves as it is (one that came with an
    /// edit) is counted. An app that predates the field never sends it, so
    /// its absence after asking says nothing was converted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub converting: Option<u32>,
}

/// A reported file that is in the catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportedPhoto {
    /// The file as reported.
    pub path: PathBuf,
    /// Its photo's catalog id.
    pub photo: i64,
}

/// A reported file the app didn't add.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedFile {
    /// The file as reported.
    pub path: PathBuf,
    /// Why.
    pub reason: FileRefusal,
}

/// Why a reported file wasn't added.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileRefusal {
    /// It isn't there.
    NotFound,
    /// It isn't a file RAWmakase reads as a photo, or it is hidden.
    NotAPhoto,
    /// It isn't in the report's folder.
    OutsideFolder,
    /// Its folder belongs to a catalog folder that is elsewhere on this
    /// computer.
    LinkedElsewhere,
    /// More than one catalog folder could be its folder: the user adds it
    /// with Add Folder…, which asks which.
    Ambiguous,
}

/// The longest text a delivery's requests and answers carry in one field
/// (a delivery id, a UUID, a message, a location, a remote id, a URL), in
/// bytes.
pub const MAX_DELIVERY_TEXT: usize = 1024;

/// The longest text one [`FileResult`] carries in one field (its message,
/// remote id or URL), in bytes: thousands of results then fit the one
/// protocol line `export.end`'s answer is.
pub const MAX_FILE_TEXT: usize = 256;

/// `export.begin`'s parameters: a delivery that starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportBegin {
    /// The delivery's id, which its `export.file` and `export.end` repeat:
    /// unique among the app's deliveries while it runs.
    pub delivery: String,
    /// The export destination's id within its extension.
    pub destination: String,
    /// The one folder the files go to, absolute (its subfolder, when it has
    /// one): the folder the export settings chose, or the originals' folder
    /// when they are all in one. `None` when the files go beside originals
    /// in several folders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    /// How many photos the export is to write. Fewer files may come: a
    /// photo can be skipped, fail, or be cancelled.
    pub count: u32,
    /// The destination's options as the user chose them for this export, by
    /// id: every option its manifest declares, a default where nothing was
    /// chosen, each of its control's type.
    #[serde(default)]
    pub options: Map<String, Value>,
}

impl ExportBegin {
    /// Option `id`'s text: a `text`, `choice` or `segmented` option.
    pub fn option_str(&self, id: &str) -> Option<&str> {
        self.options.get(id)?.as_str()
    }
    /// Option `id`'s state: a `toggle` option.
    pub fn option_bool(&self, id: &str) -> Option<bool> {
        self.options.get(id)?.as_bool()
    }
    /// Option `id`'s number: a `number` option.
    pub fn option_f64(&self, id: &str) -> Option<f64> {
        self.options.get(id)?.as_f64()
    }
    /// Checks that the delivery id is one line within [`MAX_DELIVERY_TEXT`]
    /// bytes and not empty, and that the folder is absolute.
    pub fn validate(&self) -> Result<(), RemoteError> {
        delivery_id(&self.delivery)?;
        match &self.folder {
            Some(folder) if !folder.is_absolute() => {
                invalid(format!("{} is not an absolute path", folder.display()))
            }
            _ => Ok(()),
        }
    }
}

/// `export.file`'s parameters: one file an export wrote, in place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportFile {
    /// The delivery it belongs to, as [`ExportBegin::delivery`] named it.
    pub delivery: String,
    /// The export destination's id within its extension.
    pub destination: String,
    /// The photo's place in the export, from 0 to [`ExportBegin::count`]
    /// less one. Photos are written side by side, so files can come out of
    /// order; [`FileResult::index`] names the file by it.
    pub index: u32,
    /// The file, absolute.
    pub path: PathBuf,
    /// Its file name, the last part of `path`.
    pub name: String,
    /// Its width in pixels, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    /// Its height in pixels, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// When the photo was taken, as the camera's clock said, without a time
    /// zone: `YYYY-MM-DDTHH:MM:SS`. None when the catalog doesn't know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured: Option<String>,
    /// The photo's UUID in the catalog, the id to keep and to match a
    /// photo by in a later export: a string to store and compare, never to
    /// parse. A virtual copy has its own. None for a photo outside the
    /// catalog, and for one that has none yet (added by an older release
    /// while this one had the catalog open).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo_uuid: Option<String>,
    /// What the catalog says of the photo; none for a photo outside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<CatalogFacts>,
}

/// What the catalog says of an exported photo.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogFacts {
    /// Its title, when it has one and the export's Metadata includes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Its caption, when it has one and the export's Metadata includes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
    /// The keywords the export writes, when its Metadata includes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    /// Its color label, one of [`LABELS`]; none without one, or with a
    /// label of another name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Its star rating, 0 (none) to 5.
    #[serde(default)]
    pub rating: u8,
}

/// The color labels [`CatalogFacts`] names, as the key map's
/// `toggle_label:<name>` actions name them.
pub const LABELS: [&str; 5] = ["red", "yellow", "green", "blue", "purple"];

impl ExportFile {
    /// Checks the shape a destination relies on: the delivery id as
    /// [`ExportBegin::validate`] does, an absolute path whose file name is
    /// `name`, a UUID of one line within [`MAX_DELIVERY_TEXT`] bytes, a
    /// label in [`LABELS`] and a rating of 0 to 5.
    pub fn validate(&self) -> Result<(), RemoteError> {
        delivery_id(&self.delivery)?;
        if !self.path.is_absolute() {
            return invalid(format!("{} is not an absolute path", self.path.display()));
        }
        if self.path.file_name() != Some(std::ffi::OsStr::new(&self.name)) {
            return invalid(format!(
                "{} is not the file name of {}",
                self.name,
                self.path.display()
            ));
        }
        if self
            .photo_uuid
            .as_deref()
            .is_some_and(|u| u.is_empty() || !one_line(u))
        {
            return invalid(format!("{}: its photo_uuid isn't one line", self.name));
        }
        if let Some(c) = &self.catalog
            && (c.label.as_deref().is_some_and(|l| !LABELS.contains(&l)) || c.rating > 5)
        {
            return invalid(format!(
                "{}: its label or rating isn't one a delivery names",
                self.name
            ));
        }
        Ok(())
    }
}

/// `export-stopped`'s parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportStopped {
    /// The delivery, as [`ExportBegin::delivery`] named it.
    pub delivery: String,
    /// The export destination's id within its extension.
    pub destination: String,
}

/// `export.end`'s parameters: the export is over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportEnd {
    /// The delivery, as [`ExportBegin::delivery`] named it.
    pub delivery: String,
    /// The export destination's id within its extension.
    pub destination: String,
    /// How many `export.file` requests the delivery sent.
    pub files: u32,
    /// Whether the export was cancelled before every photo was written.
    #[serde(default)]
    pub cancelled: bool,
}

/// What a program answers `export.end` with: how the files went. It is one
/// protocol line, at most [`MAX_LINE`](crate::MAX_LINE) bytes in all.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportEnded {
    /// Results for the files that weren't sent, or that have something to
    /// show (a remote id, a URL, a message), by index. A file left out was
    /// sent.
    #[serde(default)]
    pub files: Vec<FileResult>,
    /// What it did, in the user's words, for the status line: one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Where the result is, for the user to open: a path or a URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
}

/// How one file of a delivery went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileResult {
    /// The file, by [`ExportFile::index`].
    pub index: u32,
    /// Whether it went.
    pub result: Sent,
    /// Why it wasn't sent, or what to say of it: one line of at most
    /// [`MAX_FILE_TEXT`] bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The id the destination gave it (an upload's id), which the app shows
    /// and keeps no record of: at most [`MAX_FILE_TEXT`] bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_id: Option<String>,
    /// Where it can be seen, which the app shows: at most
    /// [`MAX_FILE_TEXT`] bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Whether a file of a delivery went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sent {
    /// Sent.
    Sent,
    /// Not sent, on purpose (already there, say).
    Skipped,
    /// Not sent, though it should have been.
    Failed,
}

impl ExportEnded {
    /// Checks that its message and location are one line within
    /// [`MAX_DELIVERY_TEXT`] bytes, each file's texts one line within
    /// [`MAX_FILE_TEXT`], and that no file has two results.
    pub fn validate(&self) -> Result<(), RemoteError> {
        let whole = [("message", &self.message), ("location", &self.location)]
            .into_iter()
            .map(|(n, v)| (n, v, MAX_DELIVERY_TEXT));
        let files = self.files.iter().flat_map(|f| {
            [
                ("message", &f.message, MAX_FILE_TEXT),
                ("remote_id", &f.remote_id, MAX_FILE_TEXT),
                ("url", &f.url, MAX_FILE_TEXT),
            ]
        });
        for (name, value, most) in whole.chain(files) {
            if value
                .as_deref()
                .is_some_and(|v| v.len() > most || !one_line(v))
            {
                return invalid(format!(
                    "the {name} must be one line of at most {most} bytes"
                ));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        if let Some(twice) = self.files.iter().find(|f| !seen.insert(f.index)) {
            return invalid(format!("file {} has two results", twice.index));
        }
        Ok(())
    }
}

fn invalid(why: String) -> Result<(), RemoteError> {
    Err(RemoteError::new(ErrorCode::InvalidRequest, why))
}

/// Checks a delivery id: one line, not empty.
fn delivery_id(id: &str) -> Result<(), RemoteError> {
    if id.is_empty() || !one_line(id) {
        return invalid(format!(
            "the delivery id must be one line of 1 to {MAX_DELIVERY_TEXT} bytes"
        ));
    }
    Ok(())
}

/// Whether `text` is one line of at most [`MAX_DELIVERY_TEXT`] bytes.
fn one_line(text: &str) -> bool {
    text.len() <= MAX_DELIVERY_TEXT && !text.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requests_read_from_their_method_and_parameters_and_back() {
        let request = AppRequest::parse(
            "panel.changed",
            json!({"panel": "midi", "control": "port", "value": "a", "later": 1}),
        )
        .unwrap();
        assert_eq!(
            request,
            AppRequest::PanelChanged(PanelChanged {
                panel: "midi".into(),
                control: "port".into(),
                value: json!("a"),
            })
        );
        let (name, params) = request.into_parts();
        assert_eq!(name, "panel.changed");
        assert_eq!(
            params,
            json!({"panel": "midi", "control": "port", "value": "a"})
        );
        assert_eq!(
            ProgramRequest::parse("read.selection", Value::Null).unwrap(),
            ProgramRequest::ReadSelection(Empty {})
        );
        assert_eq!(
            AppEvent::parse("quitting", Value::Null).unwrap(),
            AppEvent::Quitting(Empty {})
        );
    }

    #[test]
    fn an_unknown_method_is_told_from_parameters_that_do_not_fit() {
        let unknown = ProgramRequest::parse("read.everything", json!({})).unwrap_err();
        assert_eq!(unknown.code, ErrorCode::UnknownMethod);
        let invalid =
            ProgramRequest::parse("adapter.operate", json!({"adapter": "midi"})).unwrap_err();
        assert_eq!(invalid.code, ErrorCode::InvalidRequest);
        let range = ProgramRequest::parse(
            "adapter.operate",
            json!({"adapter": "midi", "device": "d", "epoch": 1,
                   "ops": [{"op": "value", "param": "exposure", "value": 300}]}),
        )
        .unwrap_err();
        assert_eq!(range.code, ErrorCode::InvalidRequest);
    }

    #[test]
    fn a_commands_viewer_input_reads_as_its_kind_and_is_checked() {
        let run = |input: Value| {
            let AppRequest::CommandRun(run) =
                AppRequest::parse("command.run", json!({"command": "c", "input": input})).unwrap()
            else {
                panic!("a command");
            };
            run
        };
        assert_eq!(run(Value::Null).viewer_input().unwrap(), None);
        // Absent reads as `null`, as the app sent before it collected input.
        let AppRequest::CommandRun(absent) =
            AppRequest::parse("command.run", json!({"command": "c"})).unwrap()
        else {
            panic!("a command");
        };
        assert_eq!(absent.viewer_input().unwrap(), None);
        let boxed = run(json!({"kind": "box", "x0": 0.25, "y0": 0.25, "x1": 0.75, "y1": 0.5}))
            .viewer_input()
            .unwrap()
            .unwrap();
        assert_eq!(
            boxed,
            ViewerInput::Box {
                x0: 0.25,
                y0: 0.25,
                x1: 0.75,
                y1: 0.5
            }
        );
        assert_eq!(boxed.kind(), crate::manifest::Input::Box);
        for bad in [
            json!(5),
            json!({"kind": "brush"}),
            json!({"kind": "point", "x": 1.5, "y": 0.5}),
            json!({"kind": "box", "x0": 0.5, "y0": 0.1, "x1": 0.5, "y1": 0.9}),
        ] {
            let error = run(bad.clone()).viewer_input().unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidRequest, "{bad}");
        }
    }

    fn mask_request() -> Value {
        let buffer = |handle: u32, channels: u32, meaning: Value, access: &str| {
            json!({
                "handle": handle, "bytes": 64 * 48 * channels, "width": 64, "height": 48,
                "stride": 64 * channels, "channels": channels, "sample": "u8",
                "meaning": meaning,
                "region": {"space": "image_frame", "rect": [0, 0, 1, 1], "scale": 0.05,
                           "overlap": 0},
                "access": access
            })
        };
        let color = json!({"color": {"primaries": "srgb", "white": "d65",
                                     "transfer": "srgb", "alpha": "none"}});
        json!({
            "generator": "subject",
            "input": {"kind": "prompt", "clicks": [{"x": 0.5, "y": 0.5, "positive": true}]},
            "image": buffer(0, 3, color, "read"),
            "coverage": buffer(1, 1, json!("coverage"), "write"),
            "image_key": "0123456789abcdef"
        })
    }

    #[test]
    fn a_mask_request_reads_and_is_checked_whole() {
        let AppRequest::MaskGenerate(request) =
            AppRequest::parse("mask.generate", mask_request()).unwrap()
        else {
            panic!("a mask request");
        };
        request.validate().unwrap();
        let automatic = {
            let mut params = mask_request();
            params.as_object_mut().unwrap().remove("input");
            let AppRequest::MaskGenerate(request) =
                AppRequest::parse("mask.generate", params).unwrap()
            else {
                panic!("a mask request");
            };
            request
        };
        assert_eq!(automatic.input, None);
        automatic.validate().unwrap();
        let broken = |change: &dyn Fn(&mut MaskGenerate)| {
            let mut request = request.clone();
            change(&mut request);
            let error = request.validate().unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidRequest);
        };
        broken(&|r| r.input = Some(ViewerInput::Point { x: 2.0, y: 0.5 }));
        broken(&|r| r.image.stride = 1);
        broken(&|r| r.coverage.handle = 0);
        broken(&|r| r.coverage.width = 32);
        broken(&|r| r.coverage.region.rect = [0.0, 0.0, 0.5, 1.0]);
        broken(&|r| r.coverage.access = Access::Read);
        broken(&|r| r.image.access = Access::Write);
        broken(&|r| std::mem::swap(&mut r.image.meaning, &mut r.coverage.meaning));
        broken(&|r| {
            r.image.bytes = MAX_REQUEST_BYTES;
            r.coverage.bytes = MAX_REQUEST_BYTES;
        });
        let setup = AppRequest::parse("mask.setup", json!({"generator": "subject"})).unwrap();
        assert_eq!(
            setup,
            AppRequest::MaskSetup(MaskSetup {
                generator: "subject".into()
            })
        );
    }

    #[test]
    fn a_mask_result_names_its_model_in_bounded_strings() {
        let result: MaskGenerated = serde_json::from_value(
            json!({"model": "sam2.1-hiera-small@0123456789abcdef", "model_key": "k",
                   "empty": "no_subject"}),
        )
        .unwrap();
        assert_eq!(result.empty, Some(EmptyMask::NoSubject));
        result.validate().unwrap();
        let found: MaskGenerated =
            serde_json::from_value(json!({"model": "m", "model_key": "k"})).unwrap();
        assert_eq!(found.empty, None);
        assert_eq!(
            serde_json::to_value(&found).unwrap(),
            json!({"model": "m", "model_key": "k"})
        );
        let at_most = "x".repeat(MAX_MODEL_LEN);
        let long = MaskGenerated {
            model: at_most.clone(),
            model_key: at_most.clone(),
            empty: Some(EmptyMask::NothingThere),
            candidate: None,
            candidates: None,
        };
        long.validate().unwrap();
        let over = format!("{at_most}x");
        for result in [
            MaskGenerated {
                model: over.clone(),
                ..long.clone()
            },
            MaskGenerated {
                model_key: over,
                ..long.clone()
            },
            MaskGenerated {
                model: String::new(),
                ..long.clone()
            },
            MaskGenerated {
                model_key: String::new(),
                ..long
            },
        ] {
            assert_eq!(
                result.validate().unwrap_err().code,
                ErrorCode::InvalidRequest
            );
        }
        let unknown = serde_json::from_value::<MaskGenerated>(
            json!({"model": "m", "model_key": "k", "empty": "no_cat"}),
        );
        assert!(unknown.is_err());

        // Candidate validation: both-or-neither, 1..=MAX_CANDIDATES, and candidate < candidates.
        for valid in [
            (None, None),
            (Some(0), Some(1)),
            (Some(MAX_CANDIDATES - 1), Some(MAX_CANDIDATES)),
        ] {
            let ok = MaskGenerated {
                candidate: valid.0,
                candidates: valid.1,
                ..found.clone()
            };
            ok.validate().unwrap();
        }
        for invalid in [
            (Some(0), None),
            (None, Some(1)),
            (None, Some(0)),
            (Some(0), Some(0)),
            (Some(2), Some(2)),
            (Some(0), Some(MAX_CANDIDATES + 1)),
            (Some(0), Some(255)),
        ] {
            let bad = MaskGenerated {
                candidate: invalid.0,
                candidates: invalid.1,
                ..found.clone()
            };
            assert_eq!(
                bad.validate().unwrap_err().code,
                ErrorCode::InvalidRequest,
                "expected invalid for {invalid:?}"
            );
        }

        // Negative feather must not be treated as default (so validate() can reject it).
        let neg_feather = MaskEdge {
            mode: MaskEdgeMode::Soft,
            shift: 0.0,
            feather: -0.5,
        };
        assert!(!neg_feather.is_default());
    }

    fn retouch_request() -> Value {
        let buffer = |handle: u32, channels: u32, meaning: Value, access: &str| {
            json!({
                "handle": handle, "bytes": 64 * 48 * channels, "width": 64, "height": 48,
                "stride": 64 * channels, "channels": channels, "sample": "u8",
                "meaning": meaning,
                "region": {"space": "image_frame", "rect": [0.25, 0.5, 0.375, 0.6875],
                           "scale": 0.05, "overlap": 0},
                "access": access
            })
        };
        let color = json!({"color": {"primaries": "srgb", "white": "d65",
                                     "transfer": "srgb", "alpha": "none"}});
        json!({
            "generator": "remove",
            "image": buffer(0, 3, color.clone(), "read"),
            "coverage": buffer(1, 1, json!("coverage"), "read"),
            "result": buffer(2, 3, color, "write"),
            "image_key": "0123456789abcdef"
        })
    }

    #[test]
    fn a_retouch_request_reads_and_is_checked_whole() {
        let AppRequest::RetouchGenerate(request) =
            AppRequest::parse("retouch.generate", retouch_request()).unwrap()
        else {
            panic!("a retouch request");
        };
        request.validate().unwrap();
        let (name, params) = AppRequest::RetouchGenerate(request.clone()).into_parts();
        assert_eq!(name, "retouch.generate");
        assert_eq!(
            AppRequest::parse(&name, params).unwrap(),
            AppRequest::RetouchGenerate(request.clone())
        );
        let broken = |change: &dyn Fn(&mut RetouchGenerate)| {
            let mut request = request.clone();
            change(&mut request);
            let error = request.validate().unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidRequest);
        };
        broken(&|r| r.image.stride = 1);
        broken(&|r| r.coverage.handle = 0);
        broken(&|r| r.result.handle = 1);
        broken(&|r| r.coverage.width = 32);
        broken(&|r| r.result.height = 32);
        broken(&|r| r.result.region.rect = [0.0, 0.0, 0.5, 1.0]);
        broken(&|r| r.coverage.access = Access::Write);
        broken(&|r| r.result.access = Access::Read);
        broken(&|r| r.image.access = Access::Write);
        broken(&|r| r.image.region.overlap = 1);
        broken(&|r| r.image.region.space = Space::Developed);
        broken(&|r| std::mem::swap(&mut r.image.meaning, &mut r.coverage.meaning));
        broken(&|r| {
            for b in [&mut r.image, &mut r.coverage, &mut r.result] {
                b.width = MAX_RETOUCH_SIDE + 1;
                b.stride = b.width * u32::from(b.channels);
                b.bytes = u64::from(b.stride) * u64::from(b.height);
            }
        });
        broken(&|r| {
            r.image.bytes = MAX_REQUEST_BYTES;
            r.result.bytes = MAX_REQUEST_BYTES;
        });
        let answer: RetouchGenerated =
            serde_json::from_value(json!({"model": "bria/eraser", "model_key": "fal|1"})).unwrap();
        answer.validate().unwrap();
        assert_eq!(answer.summary, None);
        // A summary is on one line, and short.
        let said = |summary: &str| RetouchGenerated {
            summary: Some(summary.into()),
            ..answer.clone()
        };
        said("remove the dogs, keep the people").validate().unwrap();
        for bad in ["", " a", "a\nb", &"x".repeat(MAX_SUMMARY_LEN + 1)] {
            assert!(said(bad).validate().is_err(), "{bad:?}");
        }
        let empty = RetouchGenerated {
            model: String::new(),
            ..answer
        };
        assert_eq!(
            empty.validate().unwrap_err().code,
            ErrorCode::InvalidRequest
        );
        let two_lines = RetouchGenerated {
            model: "model\nversion".into(),
            model_key: "k".into(),
            summary: None,
        };
        assert_eq!(
            two_lines.validate().unwrap_err().code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(ErrorCode::parse("refused"), ErrorCode::Refused);
        assert_eq!(ErrorCode::Refused.as_str(), "refused");
    }

    #[test]
    fn every_listed_name_is_a_variant() {
        for name in AppRequest::NAMES {
            let e = AppRequest::parse(name, json!({})).err();
            assert_ne!(e.map(|e| e.code), Some(ErrorCode::UnknownMethod), "{name}");
        }
        let operate = ProgramRequest::AdapterOperate(AdapterOperate {
            adapter: "midi".into(),
            device: "loupedeck".into(),
            epoch: 2,
            ops: vec![
                Operation::Adjust {
                    param: "exposure".into(),
                    ticks: -3,
                },
                Operation::Photo {
                    ticks: 1,
                    detent: 2,
                },
                Operation::Action {
                    spec: "history.undo".into(),
                    advance: false,
                },
            ],
        });
        let (name, params) = operate.clone().into_parts();
        assert!(ProgramRequest::NAMES.contains(&name.as_str()));
        assert_eq!(ProgramRequest::parse(&name, params).unwrap(), operate);
        assert!(ProgramRequest::is_lifecycle("adapter.device"));
        assert!(!ProgramRequest::is_lifecycle("adapter.operate"));
    }

    #[test]
    fn a_sources_events_and_report_read_and_are_checked() {
        let started = AppEvent::parse(
            "source-started",
            json!({"source": "camera", "scope": 4, "catalog": "Photos"}),
        )
        .unwrap();
        assert_eq!(
            started,
            AppEvent::SourceStarted(SourceStarted {
                source: "camera".into(),
                scope: 4,
                catalog: "Photos".into(),
            })
        );
        let (name, params) = AppEvent::SourceStopped(SourceStopped {
            source: "camera".into(),
            scope: 4,
        })
        .into_parts();
        assert_eq!(name, "source-stopped");
        assert_eq!(params, json!({"source": "camera", "scope": 4}));
        let root = if cfg!(windows) { "C:\\shoot" } else { "/shoot" };
        let file = format!("{root}/a.cr3");
        let ProgramRequest::SourceReport(report) = ProgramRequest::parse(
            "source.report",
            json!({"source": "camera", "scope": 4, "folder": root, "files": [file]}),
        )
        .unwrap() else {
            panic!("a report");
        };
        assert!(!report.show);
        assert_eq!(report.negative, None);
        report.validate().unwrap();
        // A report as it was before `negative` is written as it was.
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            json!({"source": "camera", "scope": 4, "folder": root, "files": [file]})
        );
        for (word, film) in [
            ("auto", ReportedNegative::Auto),
            ("color", ReportedNegative::Color),
            ("bw", ReportedNegative::Bw),
        ] {
            let params = json!({"source": "camera", "scope": 4, "folder": root,
                "files": [file], "negative": word});
            let ProgramRequest::SourceReport(asked) =
                ProgramRequest::parse("source.report", params.clone()).unwrap()
            else {
                panic!("a report");
            };
            assert_eq!(asked.negative, Some(film));
            assert_eq!(serde_json::to_value(&asked).unwrap(), params);
        }
        // A film this version doesn't know is refused, not added unconverted.
        assert!(
            ProgramRequest::parse(
                "source.report",
                json!({"source": "camera", "scope": 4, "folder": root,
                    "files": [file], "negative": "slide"}),
            )
            .is_err()
        );
        let broken = |change: &dyn Fn(&mut SourceReport)| {
            let mut report = report.clone();
            change(&mut report);
            assert_eq!(
                report.validate().unwrap_err().code,
                ErrorCode::InvalidRequest
            );
        };
        broken(&|r| r.files.clear());
        broken(&|r| r.files = vec![r.files[0].clone(); MAX_REPORTED_FILES + 1]);
        broken(&|r| r.folder = "shoot".into());
        broken(&|r| r.files.push("a.cr3".into()));
        let reported: Reported = serde_json::from_value(json!({
            "added": 1, "photos": [{"path": file, "photo": 9}],
            "refused": [{"path": "/x.txt", "reason": "not_a_photo"}]
        }))
        .unwrap();
        assert_eq!(reported.refused[0].reason, FileRefusal::NotAPhoto);
        assert_eq!(reported.converting, None);
        assert!(
            serde_json::to_value(&reported)
                .unwrap()
                .get("converting")
                .is_none()
        );
        let converting = Reported {
            converting: Some(0),
            ..reported
        };
        assert_eq!(serde_json::to_value(&converting).unwrap()["converting"], 0);
    }

    #[test]
    fn a_delivery_reads_and_is_checked() {
        let root = if cfg!(windows) { "C:\\out" } else { "/out" };
        let file = std::path::Path::new(root).join("a.jpg");
        let AppRequest::ExportBegin(begin) = AppRequest::parse(
            "export.begin",
            json!({
                "delivery": "3", "destination": "web", "folder": root, "count": 2,
                "options": {"title": "Wedding", "captions": true, "columns": 3},
            }),
        )
        .unwrap() else {
            panic!("a beginning");
        };
        assert_eq!(begin.option_str("title"), Some("Wedding"));
        assert_eq!(begin.option_bool("captions"), Some(true));
        assert_eq!(begin.option_f64("columns"), Some(3.));
        assert_eq!(begin.option_str("columns"), None);
        assert_eq!(begin.option_str("layout"), None);
        begin.validate().unwrap();
        // Beside the originals there is no one folder.
        let beside: ExportBegin =
            serde_json::from_value(json!({"delivery": "3", "destination": "web", "count": 1}))
                .unwrap();
        assert_eq!(beside.folder, None);
        assert!(
            ExportBegin {
                folder: Some("out".into()),
                ..begin.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            ExportBegin {
                delivery: String::new(),
                ..begin
            }
            .validate()
            .is_err()
        );

        let AppRequest::ExportFile(sent) = AppRequest::parse(
            "export.file",
            json!({"delivery": "3", "destination": "web", "index": 1, "path": file,
                   "name": "a.jpg", "width": 2048, "height": 1365,
                   "captured": "2026-05-04T10:21:33",
                   "photo_uuid": "0b7c3f9e-5d1a-4c2b-9f00-1a2b3c4d5e6f",
                   "catalog": {"title": "Vows", "keywords": ["wedding"],
                               "label": "yellow", "rating": 4}}),
        )
        .unwrap() else {
            panic!("a file");
        };
        sent.validate().unwrap();
        let catalog = sent.catalog.clone().unwrap();
        assert_eq!(
            (catalog.label.as_deref(), catalog.rating, catalog.caption),
            (Some("yellow"), 4, None)
        );
        let (name, params) = AppRequest::ExportFile(sent.clone()).into_parts();
        assert_eq!(name, "export.file");
        assert_eq!(params["photo_uuid"], "0b7c3f9e-5d1a-4c2b-9f00-1a2b3c4d5e6f");
        // A photo without a UUID, or outside the catalog, has neither field.
        let bare = ExportFile {
            photo_uuid: None,
            catalog: None,
            ..sent.clone()
        };
        let (_, params) = AppRequest::ExportFile(bare.clone()).into_parts();
        assert!(params.get("photo_uuid").is_none() && params.get("catalog").is_none());
        bare.validate().unwrap();
        let broken = |change: &dyn Fn(&mut ExportFile)| {
            let mut file = sent.clone();
            change(&mut file);
            assert_eq!(file.validate().unwrap_err().code, ErrorCode::InvalidRequest);
        };
        broken(&|f| f.path = "a.jpg".into());
        broken(&|f| f.name = "b.jpg".into());
        broken(&|f| f.photo_uuid = Some(String::new()));
        broken(&|f| f.photo_uuid = Some("two\nlines".into()));
        broken(&|f| f.catalog.as_mut().unwrap().label = Some("Yellow".into()));
        broken(&|f| f.catalog.as_mut().unwrap().rating = 6);

        let AppRequest::ExportEnd(end) = AppRequest::parse(
            "export.end",
            json!({"delivery": "3", "destination": "web", "files": 1}),
        )
        .unwrap() else {
            panic!("an end");
        };
        assert!(!end.cancelled);
        let ended: ExportEnded = serde_json::from_value(json!({
            "files": [{"index": 1, "result": "sent", "remote_id": "p9",
                       "url": "https://example.com/p9"}],
            "location": "https://example.com"
        }))
        .unwrap();
        assert_eq!(ended.files[0].result, Sent::Sent);
        ended.validate().unwrap();
        let mut twice = ended.clone();
        twice.files.push(twice.files[0].clone());
        assert!(twice.validate().is_err());
        let mut long = ended;
        long.files[0].url = Some("x".repeat(MAX_FILE_TEXT + 1));
        assert!(long.validate().is_err());
    }

    #[test]
    fn mask_generate_edge_roundtrips_and_validates() {
        let region = Region {
            space: Space::ImageFrame,
            rect: [0.0, 0.0, 1.0, 1.0],
            scale: 1.0,
            overlap: 0,
        };
        let image = Buffer {
            handle: 0,
            bytes: 12,
            width: 2,
            height: 2,
            stride: 6,
            channels: 3,
            sample: Sample::U8,
            meaning: MaskGenerate::IMAGE,
            region,
            access: Access::Read,
        };
        let coverage = Buffer {
            handle: 1,
            bytes: 4,
            stride: 2,
            channels: 1,
            meaning: Meaning::Coverage,
            access: Access::Write,
            ..image
        };
        let mut req = MaskGenerate {
            generator: "object".into(),
            input: None,
            image,
            coverage,
            image_key: "abc".into(),
            candidate: None,
            edge: Some(MaskEdge {
                mode: MaskEdgeMode::Soft,
                shift: -0.25,
                feather: 0.5,
            }),
        };
        assert_eq!(MaskEdge::default().mode, MaskEdgeMode::Soft);
        assert!(MaskEdge::default().is_default());
        assert!(
            !MaskEdge {
                mode: MaskEdgeMode::Crisp,
                ..MaskEdge::default()
            }
            .is_default()
        );
        req.validate().unwrap();
        let json = serde_json::to_value(&req).unwrap();
        assert_eq!(json["edge"]["mode"], "soft");
        let parsed: MaskGenerate = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, req);

        for bad in [
            MaskEdge {
                mode: MaskEdgeMode::Crisp,
                shift: 1.5,
                feather: 0.0,
            },
            MaskEdge {
                mode: MaskEdgeMode::Crisp,
                shift: f32::NAN,
                feather: 0.0,
            },
            MaskEdge {
                mode: MaskEdgeMode::Soft,
                shift: 0.0,
                feather: -0.1,
            },
            MaskEdge {
                mode: MaskEdgeMode::Soft,
                shift: 0.0,
                feather: 1.1,
            },
        ] {
            req.edge = Some(bad);
            assert_eq!(req.validate().unwrap_err().code, ErrorCode::InvalidRequest);
        }
    }
}
