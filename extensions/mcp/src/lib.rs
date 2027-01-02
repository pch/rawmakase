//! MCP is a protocol adapter: all editing stays in the running Editor.
#![forbid(unsafe_code)]
use base64::{Engine, engine::general_purpose::STANDARD};
use rawmakase_ctl::{Connection, default_data_dir};
use rawmakase_protocol::{
    Request,
    request::{CollectionKind, MAX_PROFILE_AMOUNT, MaskOp, MaskSource, Until},
};
use rmcp::{
    RoleServer, ServerHandler, ServiceExt,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    schemars,
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

/// This program's control adapter, as the app's bundled manifest
/// (`rawmakase-extension.toml`) declares it. Every request names it, so the
/// app refuses them while the extension is disabled.
pub const ADAPTER: &str = "rawmakase.mcp/mcp";

#[derive(clap::Args)]
pub struct Cli {
    /// Data folder of the running app; defaults to RAWMAKASE_DATA_DIR or the platform default.
    #[arg(long)]
    data_dir: Option<PathBuf>,
}

/// The protocol's [`rawmakase_protocol::Target`], with the guards an MCP client
/// must always send.
///
/// Parameter types are inlined rather than referenced through `$defs`: some
/// clients, Claude among them, don't resolve `$ref` and send the object as a
/// JSON string instead (issue 881).
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(
    inline,
    description = "The open photo and the guards from the latest state."
)]
struct McpTarget {
    /// Catalog photo ID from get_state (omit only for an uncataloged photo).
    photo_id: Option<i64>,
    /// Document generation from the latest state.
    generation: u64,
    /// Recipe revision from the latest state; refresh after every edit.
    revision: u64,
    /// Optional mask index from state. Omit for global edits.
    mask: Option<usize>,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct PhotoQuery {
    /// Filename substring; omit to list the catalog.
    query: Option<String>,
    /// Only photos captured on this day, month or year: 2026-09-25, 2026-09 or 2026.
    captured: Option<String>,
    offset: Option<usize>,
    /// At most 500 photos; defaults to 100.
    limit: Option<usize>,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct NewCollectionSet {
    /// Name, unused among the collections and sets beside it.
    name: String,
    /// Collection set to make it in, by id from list_collections; omit for the top level.
    parent_id: Option<i64>,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct NewCollection {
    /// Name, unused among the collections and sets beside it.
    name: String,
    /// Collection set to make it in, by id from list_collections; omit for the top level.
    parent_id: Option<i64>,
    /// Catalog photo ids from find_photos to put in it; omit for an empty collection.
    photo_ids: Option<Vec<i64>>,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct CollectionPhotos {
    /// Collection id from list_collections.
    collection_id: i64,
    /// Catalog photo ids from find_photos; at least one.
    photo_ids: Vec<i64>,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct PhotoText {
    /// Catalog photo id from find_photos.
    photo_id: i64,
    /// Title; empty clears it, omit to leave it.
    title: Option<String>,
    /// Caption, written to exported files; empty clears it, omit to leave it.
    caption: Option<String>,
    /// Private note, kept in the catalog and never exported; empty removes it, omit to leave it.
    note: Option<String>,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct OpenPhoto {
    id: i64,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Parameter {
    /// Parameter name from get_capabilities, e.g. exposure or band3.sat.
    param: String,
    /// Absolute value in the parameter's displayed units.
    value: f32,
    target: McpTarget,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ParameterBatch {
    /// Map of parameter names from get_capabilities (e.g. exposure, contrast, band3.sat) to absolute values in displayed units. At least one parameter is required.
    values: std::collections::BTreeMap<String, f32>,
    target: McpTarget,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Action {
    /// Named action from get_capabilities, e.g. undo, redo, treatment:bw or rating:3.
    action: String,
    target: McpTarget,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Guarded {
    target: McpTarget,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Preview {
    target: McpTarget,
    /// Long edge in pixels (16 through 2048); defaults to 1600.
    max_edge: Option<u32>,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(inline)]
enum McpMeasureColorSpace {
    Srgb,
    Melissa,
    AdobeRgb,
    Prophoto,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(
    inline,
    description = "Normalized rectangle on the cropped photo ([0, 1] across and down)."
)]
struct McpMeasureRegion {
    /// Optional caller label echoed back with the measured region.
    label: Option<String>,
    /// Left edge as a fraction of the cropped photo width (0 <= x < 1).
    x: f64,
    /// Top edge as a fraction of the cropped photo height (0 <= y < 1).
    y: f64,
    /// Width as a fraction of the cropped photo width (width > 0, x + width <= 1).
    width: f64,
    /// Height as a fraction of the cropped photo height (height > 0, y + height <= 1).
    height: f64,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Measure {
    target: McpTarget,
    /// Long edge in pixels (1 through 16384); defaults to 1600 when full is false. Cannot be combined with full: true.
    max_edge: Option<u32>,
    /// Set true to render and measure at full cropped resolution instead of a preview size.
    full: Option<bool>,
    /// Color space measurements are evaluated in: srgb (default), melissa, adobe-rgb or prophoto.
    color_space: Option<McpMeasureColorSpace>,
    /// Set true to include 256-bin luminance and R/G/B histograms for the whole cropped photo.
    histogram: Option<bool>,
    /// Optional list of up to 32 normalized rectangles on the cropped photo whose mean and median color to measure.
    regions: Option<Vec<McpMeasureRegion>>,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Export {
    /// Absolute path for a new JPEG, TIFF or PNG. Existing files are never replaced.
    path: String,
    target: McpTarget,
    /// Optional maximum long edge in pixels (1–16384); omit for full size. Cannot be combined with fit.
    max_edge: Option<u32>,
    /// Optional Resize to Fit settings (never enlarges). Cannot be combined with max_edge.
    fit: Option<McpExportFit>,
    /// Optional color space; omit for sRGB. ProPhoto RGB needs a .tif path.
    color_space: Option<McpColorSpace>,
    /// Optional quality for JPEG or lossy JPEG XL (1–100, default 92). Refused for TIFF and PNG.
    quality: Option<u8>,
    /// Optional resolution in pixels per inch (1–10000, default 240). Written to file metadata and used for in/cm sizing and print sharpening.
    ppi: Option<u32>,
    /// Optional post-resize output sharpening; omit to disable.
    output_sharpening: Option<McpExportSharpening>,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(inline)]
enum McpColorSpace {
    Srgb,
    AdobeRgb,
    Prophoto,
}
#[derive(Clone, Copy, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum McpFitMode {
    WidthHeight,
    Dimensions,
    LongEdge,
    ShortEdge,
    Megapixels,
    Percentage,
}
#[derive(Clone, Copy, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum McpSizeUnit {
    Px,
    In,
    Cm,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(inline)]
struct McpExportFit {
    /// Resize to Fit mode: width_height, dimensions, long_edge, short_edge, megapixels, or percentage.
    mode: McpFitMode,
    /// Maximum width for width_height or dimensions.
    width: Option<f64>,
    /// Maximum height for width_height or dimensions.
    height: Option<f64>,
    /// Target value for long_edge, short_edge, megapixels (0.01–900), or percentage (1–100).
    value: Option<f64>,
    /// Length unit for width_height, dimensions, long_edge, or short_edge (px by default). Not valid for megapixels or percentage.
    unit: Option<McpSizeUnit>,
}
#[derive(Clone, Copy, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum McpSharpenMedia {
    Screen,
    MattePaper,
    GlossyPaper,
    Custom,
}
#[derive(Clone, Copy, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum McpSharpenAmount {
    Low,
    Standard,
    High,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(inline)]
struct McpExportSharpening {
    /// Target medium: screen, matte_paper, glossy_paper, or custom.
    media: McpSharpenMedia,
    /// Preset strength for screen, matte_paper, or glossy_paper (standard by default). Not valid for custom.
    amount: Option<McpSharpenAmount>,
    /// Custom sharpening amount (0–300, default 60). Valid only when media is custom.
    custom_amount: Option<f32>,
    /// Custom Gaussian blur radius in output pixels (0.2–3.0, default 0.6). Valid only when media is custom.
    custom_radius: Option<f32>,
    /// Custom edge threshold (0–10, default 2.0). Valid only when media is custom.
    custom_threshold: Option<f32>,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct BuildPreviews {
    /// "standard" (the default) for Standard-Sized Previews, "one_to_one" for
    /// full-size 1:1 previews.
    kind: Option<String>,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Job {
    job_id: u64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline, description = "Kind of mask or component to create.")]
enum McpMaskKind {
    Subject,
    Sky,
    Background,
    EntireImage,
    LuminanceRange,
    ColorRange,
    Linear,
    Radial,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(
    inline,
    description = "How the new component combines with existing components."
)]
enum McpMaskOp {
    Add,
    Subtract,
    Intersect,
}

impl From<McpMaskOp> for MaskOp {
    fn from(op: McpMaskOp) -> Self {
        match op {
            McpMaskOp::Add => Self::Add,
            McpMaskOp::Subtract => Self::Subtract,
            McpMaskOp::Intersect => Self::Intersect,
        }
    }
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct CreateMask {
    kind: McpMaskKind,
    /// Optional mask name (at most 256 UTF-8 bytes); defaults to the kind's name.
    name: Option<String>,
    /// Luminance range lower bound (0–1); required for luminance_range.
    low: Option<f32>,
    /// Luminance range upper bound (0–1, >= low); required for luminance_range.
    high: Option<f32>,
    /// Luminance range [low_falloff, high_falloff] (each 0–1, default [0.15, 0]).
    falloff: Option<[f32; 2]>,
    /// Color range point [x, y] in normalized 0–1 developed-photo coordinates (matching preview_photo).
    point: Option<[f32; 2]>,
    /// Color range box [x0, y0, x1, y1] in normalized 0–1 developed-photo coordinates (matching preview_photo).
    area: Option<[f32; 4]>,
    /// Color range refine amount (0–1, default 0.5).
    amount: Option<f32>,
    /// Linear gradient full-effect endpoint [x, y] in normalized image coordinates (-4..=4; 0..=1 is the frame).
    from: Option<[f32; 2]>,
    /// Linear gradient zero-effect endpoint [x, y] in normalized image coordinates (-4..=4; 0..=1 is the frame).
    to: Option<[f32; 2]>,
    /// Radial gradient center [x, y] in normalized image coordinates (-4..=4; 0..=1 is the frame).
    center: Option<[f32; 2]>,
    /// Radial gradient semi-axes [rx, ry] as fractions of the long edge (0.0001..=4).
    radii: Option<[f32; 2]>,
    /// Radial gradient rotation angle in degrees (-360..=360, default 0).
    angle: Option<f32>,
    /// Radial gradient feather (0–1, default 0.5).
    feather: Option<f32>,
    target: McpTarget,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct AddMaskComponent {
    op: McpMaskOp,
    kind: McpMaskKind,
    /// Luminance range lower bound (0–1); required for luminance_range.
    low: Option<f32>,
    /// Luminance range upper bound (0–1, >= low); required for luminance_range.
    high: Option<f32>,
    /// Luminance range [low_falloff, high_falloff] (each 0–1, default [0.15, 0]).
    falloff: Option<[f32; 2]>,
    /// Color range point [x, y] in normalized 0–1 developed-photo coordinates (matching preview_photo).
    point: Option<[f32; 2]>,
    /// Color range box [x0, y0, x1, y1] in normalized 0–1 developed-photo coordinates (matching preview_photo).
    area: Option<[f32; 4]>,
    /// Color range refine amount (0–1, default 0.5).
    amount: Option<f32>,
    /// Linear gradient full-effect endpoint [x, y] in normalized image coordinates (-4..=4; 0..=1 is the frame).
    from: Option<[f32; 2]>,
    /// Linear gradient zero-effect endpoint [x, y] in normalized image coordinates (-4..=4; 0..=1 is the frame).
    to: Option<[f32; 2]>,
    /// Radial gradient center [x, y] in normalized image coordinates (-4..=4; 0..=1 is the frame).
    center: Option<[f32; 2]>,
    /// Radial gradient semi-axes [rx, ry] as fractions of the long edge (0.0001..=4).
    radii: Option<[f32; 2]>,
    /// Radial gradient rotation angle in degrees (-360..=360, default 0).
    angle: Option<f32>,
    /// Radial gradient feather (0–1, default 0.5).
    feather: Option<f32>,
    target: McpTarget,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct MaskOpTarget {
    /// Optional component index within target.mask; omit to act on the whole mask.
    component: Option<usize>,
    target: McpTarget,
}

struct MaskShapeInputs {
    low: Option<f32>,
    high: Option<f32>,
    falloff: Option<[f32; 2]>,
    point: Option<[f32; 2]>,
    area: Option<[f32; 4]>,
    amount: Option<f32>,
    from: Option<[f32; 2]>,
    to: Option<[f32; 2]>,
    center: Option<[f32; 2]>,
    radii: Option<[f32; 2]>,
    angle: Option<f32>,
    feather: Option<f32>,
}

fn build_mask_source(kind: McpMaskKind, i: MaskShapeInputs) -> Result<MaskSource, CallToolResult> {
    let extra = |msg: &str| Err(error("invalid_request", msg));
    let has_lum = i.low.is_some() || i.high.is_some() || i.falloff.is_some();
    let has_color = i.point.is_some() || i.area.is_some() || i.amount.is_some();
    let has_linear = i.from.is_some() || i.to.is_some();
    let has_radial =
        i.center.is_some() || i.radii.is_some() || i.angle.is_some() || i.feather.is_some();
    let source = match kind {
        McpMaskKind::Subject | McpMaskKind::Sky | McpMaskKind::Background => {
            if has_lum || has_color || has_linear || has_radial {
                return extra("AI mask kinds do not accept range or gradient parameters");
            }
            match kind {
                McpMaskKind::Subject => MaskSource::Subject,
                McpMaskKind::Sky => MaskSource::Sky,
                McpMaskKind::Background => MaskSource::Background,
                _ => unreachable!(),
            }
        }
        McpMaskKind::EntireImage => {
            if has_lum || has_color || has_linear || has_radial {
                return extra("entire_image accepts no range or gradient parameters");
            }
            MaskSource::EntireImage
        }
        McpMaskKind::LuminanceRange => {
            if has_color || has_linear || has_radial {
                return extra("luminance_range accepts only low, high and falloff");
            }
            let (Some(low), Some(high)) = (i.low, i.high) else {
                return extra("luminance_range requires low and high");
            };
            MaskSource::LuminanceRange {
                low,
                high,
                falloff: i.falloff.unwrap_or([0.15, 0.0]),
            }
        }
        McpMaskKind::ColorRange => {
            if has_lum || has_linear || has_radial {
                return extra("color_range accepts only point, area and amount");
            }
            MaskSource::ColorRange {
                point: i.point,
                area: i.area,
                samples: Vec::new(),
                amount: i.amount.unwrap_or(0.5),
            }
        }
        McpMaskKind::Linear => {
            if has_lum || has_color || has_radial {
                return extra("linear accepts only from and to");
            }
            let (Some(from), Some(to)) = (i.from, i.to) else {
                return extra("linear requires from and to");
            };
            MaskSource::Linear { from, to }
        }
        McpMaskKind::Radial => {
            if has_lum || has_color || has_linear {
                return extra("radial accepts only center, radii, angle and feather");
            }
            let (Some(center), Some(radii)) = (i.center, i.radii) else {
                return extra("radial requires center and radii");
            };
            MaskSource::Radial {
                center,
                radii,
                angle: i.angle.unwrap_or(0.0),
                feather: i.feather.unwrap_or(0.5),
            }
        }
    };
    source.validate().map_err(|e| error("invalid_request", e))?;
    Ok(source)
}

impl From<McpTarget> for rawmakase_protocol::Target {
    fn from(t: McpTarget) -> Self {
        Self {
            photo_id: t.photo_id,
            generation: Some(t.generation),
            revision: Some(t.revision),
            mask: t.mask,
        }
    }
}
/// The protocol's [`rawmakase_protocol::CurveChannel`], described for MCP clients.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline, description = "Tone curve channel to replace.")]
enum CurveChannel {
    Rgb,
    Red,
    Green,
    Blue,
}
impl From<CurveChannel> for rawmakase_protocol::CurveChannel {
    fn from(c: CurveChannel) -> Self {
        match c {
            CurveChannel::Rgb => Self::Rgb,
            CurveChannel::Red => Self::Red,
            CurveChannel::Green => Self::Green,
            CurveChannel::Blue => Self::Blue,
        }
    }
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ToneCurve {
    channel: CurveChannel,
    // The doc comment is the schema's description, which MCP clients read as
    // written: its JSON example stays unescaped.
    #[allow(rustdoc::broken_intra_doc_links)]
    /// 2–32 [input, output] points, black at 0 and white at 1, with strictly increasing inputs at least 0.00049 apart. Example gentle S: [[0,0],[0.25,0.2],[0.75,0.8],[1,1]]. In an HDR edit they can go on above white, up to 1.9607843 (four stops).
    points: Vec<[f32; 2]>,
    target: McpTarget,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
#[schemars(
    inline,
    description = "Literal width/height aspect ratio as a positive number (1.48) or W:H string (\"148:100\")."
)]
enum McpAspect {
    Number(f64),
    Text(String),
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Crop {
    /// Explicit normalized [left, top, right, bottom] rectangle in 0–1 (each side at least 0.01). Provide either rect or aspect, not both.
    rect: Option<[f32; 4]>,
    /// Literal width/height aspect ratio to fit the largest crop in the frame, as a positive number (1.48) or W:H string ("148:100"). Provide either rect or aspect, not both.
    aspect: Option<McpAspect>,
    /// Optional normalized [x, y] center in 0–1 for aspect fitting (defaults to [0.5, 0.5]); clamped so the full-size fitted rectangle stays inside the frame.
    center: Option<[f32; 2]>,
    target: McpTarget,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(inline)]
enum CurvePreset {
    Linear,
    MediumContrast,
    StrongContrast,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Preset {
    preset: CurvePreset,
    target: McpTarget,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct PresetQuery {
    /// Only the presets in this group (folder); omit to list all.
    group: Option<String>,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct DevelopPreset {
    /// Preset id from list_presets. Takes precedence over name.
    id: Option<String>,
    /// Preset name as list_presets shows it, in any case, or part of it when only one preset has it.
    name: Option<String>,
    /// Only look for name in this group.
    group: Option<String>,
    target: McpTarget,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct ProfileQuery {
    /// Only the profiles in this group (submenu); omit to list all.
    group: Option<String>,
}
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct CameraProfile {
    /// Profile id from list_profiles. Takes precedence over name.
    id: Option<String>,
    /// Profile name as list_profiles shows it, in any case, or part of it when only one fitting profile has it.
    name: Option<String>,
    /// Only look for name in this group.
    group: Option<String>,
    /// Optional Profile Amount in percent (0–200), for profiles with supports_amount. Omit id and name to adjust only the current profile's amount.
    amount: Option<f64>,
    target: McpTarget,
}

#[derive(Clone)]
struct Server {
    data_dir: PathBuf,
    workers: Arc<tokio::sync::Semaphore>,
}

fn error(code: &str, message: impl Into<String>) -> CallToolResult {
    CallToolResult::structured_error(json!({"ok":false,"code":code,"error":message.into()}))
}
fn result(reply: Value) -> CallToolResult {
    if reply["ok"] == true {
        CallToolResult::structured(reply)
    } else {
        CallToolResult::structured_error(reply)
    }
}
/// Returns once the app reports `until` (see the `wait` command), or after a
/// second, so a cancelled call is still noticed. An app too old to wait gets a
/// short pause instead; the caller reads the state either way.
fn wait_for(connection: &Connection, until: Until) {
    let request = Request::Wait {
        until,
        timeout_ms: Some(1000),
    };
    if ask(connection, &request, None).is_err() {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Sends `request`, guarded by `target` when there is one.
fn ask(
    connection: &Connection,
    request: &Request,
    target: Option<McpTarget>,
) -> Result<Value, CallToolResult> {
    let mut request =
        serde_json::to_value(request).map_err(|e| error("invalid_request", e.to_string()))?;
    if let Some(target) = target {
        request["target"] = json!(rawmakase_protocol::Target::from(target));
    }
    let reply = connection
        .request(request)
        .map_err(|e| error("connection_error", e))?;
    if reply["ok"] == true {
        Ok(reply)
    } else {
        Err(result(reply))
    }
}

impl Server {
    async fn work(
        &self,
        task: impl FnOnce(Connection) -> CallToolResult + Send + 'static,
    ) -> CallToolResult {
        let Ok(permit) = self.workers.clone().try_acquire_owned() else {
            return error(
                "busy",
                "Four tool calls are already running; wait for one to finish",
            );
        };
        let dir = self.data_dir.clone();
        // Blocking socket I/O never blocks MCP's reader or cancellation handling.
        // Keep the permit in the worker even if the client cancels its wait.
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match Connection::read(&dir) {
                Ok(connection) => task(connection.with_adapter(ADAPTER)),
                Err(e) => error("app_unavailable", e),
            }
        })
        .await
        .unwrap_or_else(|e| error("adapter_error", e.to_string()))
    }
    async fn send(&self, request: Request, target: Option<McpTarget>) -> CallToolResult {
        self.work(move |connection| match ask(&connection, &request, target) {
            Ok(reply) => result(reply),
            Err(e) => e,
        })
        .await
    }
}

#[tool_router]
impl Server {
    fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            workers: Arc::new(tokio::sync::Semaphore::new(4)),
        }
    }
    #[tool(
        description = "Read the app state, current photo, camera profile and amount, recipe revision, parameters, crop rectangle, masks and loading/saving state.",
        annotations(read_only_hint = true)
    )]
    async fn get_state(&self) -> CallToolResult {
        self.send(Request::State, None).await
    }
    #[tool(
        description = "Discover supported actions, parameter names, units, ranges, crop/curve limits and mask support. On a mask whose white_balance in get_state is kelvin, a parameter's kelvin_mask range replaces its mask range.",
        annotations(read_only_hint = true)
    )]
    async fn get_capabilities(&self) -> CallToolResult {
        self.send(Request::Capabilities, None).await
    }
    #[tool(
        description = "Find catalog photos by filename and/or capture date, and return their IDs (for open_photo and the collection tools) and capture times.",
        annotations(read_only_hint = true)
    )]
    async fn find_photos(&self, Parameters(p): Parameters<PhotoQuery>) -> CallToolResult {
        let request = Request::Photos {
            query: Some(p.query.unwrap_or_default()),
            offset: Some(p.offset.unwrap_or(0) as u64),
            limit: Some(p.limit.unwrap_or(100) as u64),
            captured: p.captured,
        };
        self.send(request, None).await
    }
    #[tool(
        description = "List the catalog's collection sets, collections and smart collections, as the Collections panel shows them: id, name, kind (set, collection or smart), parent_id, photo count and whether photos can be added (takes_photos). A set counts every photo in it once; a smart collection's count is null while it is worked out (smart: pending) or when its rules can't be evaluated (smart: unsupported).",
        annotations(read_only_hint = true)
    )]
    async fn list_collections(&self) -> CallToolResult {
        self.send(Request::Collections, None).await
    }
    #[tool(
        description = "Create a collection set, at the top level or inside another set, as one undoable step. Returns it with its id. A name already used beside it fails with already_exists, naming that set's id."
    )]
    async fn create_collection_set(
        &self,
        Parameters(p): Parameters<NewCollectionSet>,
    ) -> CallToolResult {
        let request = Request::CreateCollection {
            kind: CollectionKind::Set,
            name: p.name,
            parent_id: p.parent_id,
            photo_ids: Vec::new(),
        };
        self.send(request, None).await
    }
    #[tool(
        description = "Create a collection, at the top level or inside a collection set, optionally with photos in it, as one undoable step (like Create Collection with Include selected photos). Files on disk are not touched. Returns it with its id and photo count. A name already used beside it fails with already_exists, naming that collection's id."
    )]
    async fn create_collection(&self, Parameters(p): Parameters<NewCollection>) -> CallToolResult {
        let request = Request::CreateCollection {
            kind: CollectionKind::Collection,
            name: p.name,
            parent_id: p.parent_id,
            photo_ids: p.photo_ids.unwrap_or_default(),
        };
        self.send(request, None).await
    }
    #[tool(
        description = "Add catalog photos to a collection, after its last photo, as one undoable step. Photos already in it are left as they are; files on disk are not touched. Returns the collection and how many were added."
    )]
    async fn add_to_collection(
        &self,
        Parameters(p): Parameters<CollectionPhotos>,
    ) -> CallToolResult {
        let request = Request::AddToCollection {
            collection_id: p.collection_id,
            photo_ids: p.photo_ids,
        };
        self.send(request, None).await
    }
    #[tool(
        description = "Take photos out of a collection as one undoable step. They stay in the catalog, in other collections and on disk. Returns the collection and how many were removed."
    )]
    async fn remove_from_collection(
        &self,
        Parameters(p): Parameters<CollectionPhotos>,
    ) -> CallToolResult {
        let request = Request::RemoveFromCollection {
            collection_id: p.collection_id,
            photo_ids: p.photo_ids,
        };
        self.send(request, None).await
    }
    #[tool(
        description = "Set a catalog photo's title, caption or note (at least one) as one undoable step. The note stays in the catalog and is never written to exported files. Acts on the photo named only, never the selection. Returns the fields it set, as they are now."
    )]
    async fn set_photo_metadata(&self, Parameters(p): Parameters<PhotoText>) -> CallToolResult {
        let request = Request::SetPhotoMetadata {
            photo_id: p.photo_id,
            title: p.title,
            caption: p.caption,
            note: p.note,
        };
        self.send(request, None).await
    }
    #[tool(
        description = "Open a catalog photo in Develop and wait up to 30 seconds for decoding. Fails if another photo replaces it or it can't be opened. Opening may save the previous edit."
    )]
    async fn open_photo(
        &self,
        Parameters(p): Parameters<OpenPhoto>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        self.work(move |c| {
            if context.ct.is_cancelled() { return error("cancelled", "Tool call was cancelled"); }
            let opened = match ask(&c, &Request::Open { id: Some(p.id), name: None }, None) { Ok(r) => r, Err(e) => return e };
            let generation = opened["state"]["generation"].clone();
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                if context.ct.is_cancelled() { return error("cancelled", "Stopped waiting; opening may already have applied"); }
                wait_for(&c, Until::Loaded { photo_id: p.id });
                let reply = match ask(&c, &Request::State, None) { Ok(r) => r, Err(e) => return e };
                let state = &reply["state"];
                if state["photo_id"].as_i64().is_some_and(|id| id != p.id) || state["generation"] != generation || state["mode"] != "develop" {
                    return error("stale_target", "Another document replaced the requested photo; read state");
                }
                if state["loaded"] == true && state["photo_id"].as_i64() == Some(p.id) { return result(reply); }
                if state["open_failed"].as_i64() == Some(p.id) {
                    return error("open_failed", state["open_error"].as_str().unwrap_or("The photo could not be opened"));
                }
                if Instant::now() >= deadline { return error("not_ready", "Opening started but decoding has not completed; inspect state before editing"); }
            }
        }).await
    }
    #[tool(
        description = "Set one parameter in displayed units. Requires current generation/revision; mask scope is optional. Returns updated state and guards. Values are clamped to supported ranges."
    )]
    async fn set_parameter(&self, Parameters(p): Parameters<Parameter>) -> CallToolResult {
        let request = Request::Set {
            param: p.param,
            value: p.value.into(),
        };
        self.send(request, Some(p.target)).await
    }
    #[tool(
        description = "Set several parameters in displayed units in one guarded edit (one undo step and one revision when the recipe changes). All names and values are validated before anything changes; nothing is applied if any parameter is invalid or the target is stale. Requires current generation/revision; mask scope is optional (all parameters must support masks). Returns updated state and guards. Values are clamped to supported ranges."
    )]
    async fn set_parameters(&self, Parameters(p): Parameters<ParameterBatch>) -> CallToolResult {
        if p.values.is_empty() {
            return error("invalid_request", "values must set at least one parameter");
        }
        if p.values.len() > rawmakase_protocol::request::MAX_PARAMETERS {
            return error(
                "invalid_request",
                format!(
                    "values may set at most {} parameters",
                    rawmakase_protocol::request::MAX_PARAMETERS
                ),
            );
        }
        if p.values.values().any(|v| !v.is_finite()) {
            return error("invalid_request", "values must be finite floats");
        }
        let request = Request::SetParameters {
            values: p
                .values
                .into_iter()
                .map(|(k, v)| (k, f64::from(v)))
                .collect(),
        };
        self.send(request, Some(p.target)).await
    }
    #[tool(
        description = "Run a named application action, including undo/redo, treatment, rating, reset, or hiding and showing panels (panels:sides, panels:all, panels:left, panels:right, panels:filmstrip, panels:presets; get_state reports panels). Requires fresh target guards. Some actions open dialogs; prefer export_photo for unattended export. Never blindly retry toggle/relative actions."
    )]
    async fn run_action(&self, Parameters(p): Parameters<Action>) -> CallToolResult {
        let request = Request::Action { action: p.action };
        self.send(request, Some(p.target)).await
    }
    #[tool(
        description = "Replace the RGB, red, green or blue point curve with a natural cubic curve. Coordinates are normalized, 0 black and 1 white; an HDR edit's can go on above white. Changes one channel as one undo step, preserving all other curves. Read get_state tone_curve before editing."
    )]
    async fn set_tone_curve(&self, Parameters(p): Parameters<ToneCurve>) -> CallToolResult {
        let request = Request::Curve {
            channel: p.channel.into(),
            points: p.points,
        };
        self.send(request, Some(p.target)).await
    }
    #[tool(
        description = "Set the open photo's crop rectangle explicitly (rect) or fit the largest crop of a literal width/height aspect ratio (aspect, with optional center) in normalized 0–1 coordinates of the straightened frame, as one undo step. Read get_state crop before editing."
    )]
    async fn set_crop(&self, Parameters(p): Parameters<Crop>) -> CallToolResult {
        if p.rect.is_some() == p.aspect.is_some() {
            return error(
                "invalid_request",
                "set_crop requires either rect or aspect, not both",
            );
        }
        if p.center.is_some() && p.aspect.is_none() {
            return error("invalid_request", "center is only valid with aspect");
        }
        if let Some(rect) = p.rect
            && !rect.iter().all(|v| v.is_finite())
        {
            return error("invalid_request", "rect coordinates must be finite numbers");
        }
        if let Some(center) = p.center
            && !center.iter().all(|v| v.is_finite())
        {
            return error(
                "invalid_request",
                "center coordinates must be finite numbers",
            );
        }
        let aspect = match p.aspect {
            Some(McpAspect::Number(n)) => {
                if !n.is_finite() || n <= 0. || !(n as f32).is_finite() || (n as f32) <= 0. {
                    return error(
                        "invalid_request",
                        "aspect must be a positive number or W:H ratio",
                    );
                }
                Some(n)
            }
            Some(McpAspect::Text(text)) => match rawmakase_protocol::crop::parse_aspect(&text) {
                Ok(ratio) => Some(ratio),
                Err(e) => return error("invalid_request", e),
            },
            None => None,
        };
        let request = Request::Crop {
            rect: p.rect,
            aspect,
            center: p.center,
            reset: false,
        };
        self.send(request, Some(p.target)).await
    }
    #[tool(
        description = "Reset the open photo's crop rectangle to [0, 0, 1, 1] as one undo step, leaving straighten and orientation unchanged."
    )]
    async fn reset_crop(&self, Parameters(p): Parameters<Guarded>) -> CallToolResult {
        let request = Request::Crop {
            rect: None,
            aspect: None,
            center: None,
            reset: true,
        };
        self.send(request, Some(p.target)).await
    }
    #[tool(
        description = "Apply a built-in RGB tone curve: linear, medium_contrast or strong_contrast. Preserves individual red, green and blue curves."
    )]
    async fn apply_curve_preset(&self, Parameters(p): Parameters<Preset>) -> CallToolResult {
        let action = match p.preset {
            CurvePreset::Linear => "curve:linear",
            CurvePreset::MediumContrast => "curve:medium_contrast",
            CurvePreset::StrongContrast => "curve:strong_contrast",
        };
        let request = Request::Action {
            action: action.into(),
        };
        self.send(request, Some(p.target)).await
    }
    #[tool(
        description = "List develop presets (built-in and imported) with ids, names, groups and, for the open photo, any issue: settings that do not fit it and would be skipped.",
        annotations(read_only_hint = true)
    )]
    async fn list_presets(&self, Parameters(p): Parameters<PresetQuery>) -> CallToolResult {
        self.send(Request::Presets { group: p.group }, None).await
    }
    #[tool(
        description = "Apply a develop preset to the open photo as one undo step, as clicking it in the Presets panel does. Name it by id, or by name with an optional group. Returns the settings skipped as not fitting this photo and any substituted profile."
    )]
    async fn apply_preset(&self, Parameters(p): Parameters<DevelopPreset>) -> CallToolResult {
        let request = Request::Preset {
            id: p.id,
            name: p.name,
            group: p.group,
        };
        self.send(request, Some(p.target)).await
    }
    #[tool(
        description = "List the camera profiles and looks that fit the open photo in Develop, with ids, names, groups, whether each supports Profile Amount, whether it is monochrome, and which one is active.",
        annotations(read_only_hint = true)
    )]
    async fn list_profiles(&self, Parameters(p): Parameters<ProfileQuery>) -> CallToolResult {
        self.send(Request::Profiles { group: p.group }, None).await
    }
    #[tool(
        description = "Set the open photo's camera profile by id or name (with an optional group) as one undo step, and optionally set Profile Amount (0–200%) for profiles that support Amount. Omit id and name with amount to adjust only the current profile's amount. Returns an error when no matching profile fits the open photo or when amount is unsupported."
    )]
    async fn set_profile(&self, Parameters(p): Parameters<CameraProfile>) -> CallToolResult {
        if let Some(amount) = p.amount
            && !(amount.is_finite() && (0. ..=MAX_PROFILE_AMOUNT).contains(&amount))
        {
            return error(
                "invalid_request",
                format!("amount must be between 0 and {MAX_PROFILE_AMOUNT:.0}"),
            );
        }
        let request = Request::Profile {
            id: p.id,
            name: p.name,
            group: p.group,
            amount: p.amount,
        };
        self.send(request, Some(p.target)).await
    }
    #[tool(
        description = "Start automatic tone adjustment for the current photo. Poll get_state until auto_running is false, then inspect the values and preview the result. This reply confirms starting, not successful completion."
    )]
    async fn auto_tone(&self, Parameters(p): Parameters<Guarded>) -> CallToolResult {
        let request = Request::Action {
            action: "auto_tone".into(),
        };
        self.send(request, Some(p.target)).await
    }
    #[tool(
        description = "Start automatic white balance. Poll get_state until auto_running is false, then inspect temperature/tint and preview. This reply confirms starting, not successful completion."
    )]
    async fn auto_white_balance(&self, Parameters(p): Parameters<Guarded>) -> CallToolResult {
        let request = Request::Action {
            action: "auto_white_balance".into(),
        };
        self.send(request, Some(p.target)).await
    }
    #[tool(
        description = "Build previews of the selected photos (the Library selection, or in Develop the Filmstrip's) in the background: Standard-Sized Previews, which Develop shows while each photo opens, or 1:1 previews, which let an offline photo be zoomed to 100% in the Loupe. Returns how many were queued and skipped (offline, not editable, or an unedited JPEG, PNG, TIFF, WebP, AVIF, HEIF or JPEG XL, which is its own preview); queueing is not completion: get_state's building_previews shows progress."
    )]
    async fn build_previews(&self, Parameters(p): Parameters<BuildPreviews>) -> CallToolResult {
        use rawmakase_protocol::request::PreviewKind;
        let kind = match p.kind.as_deref() {
            None | Some("standard") => PreviewKind::Standard,
            Some("one_to_one") => PreviewKind::OneToOne,
            Some(other) => {
                return error(
                    "invalid_request",
                    format!("Unknown kind {other}; use standard or one_to_one"),
                );
            }
        };
        self.send(Request::BuildPreviews { kind }, None).await
    }
    #[tool(
        description = "Save the current Develop edit to its catalog. Success confirms persistence; protected edits return an error."
    )]
    async fn save_photo(&self, Parameters(p): Parameters<Guarded>) -> CallToolResult {
        self.send(Request::Save, Some(p.target)).await
    }
    #[tool(
        description = "Render the guarded edit and return a JPEG image for visual inspection, plus its captured revision. Waits up to 120 seconds. Uses a temporary file, with no user output path."
    )]
    async fn preview_photo(
        &self,
        Parameters(p): Parameters<Preview>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let edge = p.max_edge.unwrap_or(1600);
        if !(16..=2048).contains(&edge) {
            return error("invalid_request", "max_edge must be between 16 and 2048");
        }
        self.work(move |c| preview(&c, p.target, edge, || context.ct.is_cancelled()))
            .await
    }
    #[tool(
        description = "Measure tone and color of the guarded edit's SDR rendition in memory without writing an output file: shadow/highlight clipping percentages (judged in the requested color_space; use melissa to match Develop's SDR histogram and clipping overlay), optional 256-bin luminance and R/G/B histograms, and optional mean/median colors of normalized rectangles in a stated color space (srgb by default, or melissa, adobe-rgb, prophoto). Reports whether it measured a preview size or the full render, plus the captured generation and revision. Waits up to 120 seconds.",
        annotations(read_only_hint = true)
    )]
    async fn measure_photo(
        &self,
        Parameters(p): Parameters<Measure>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        use rawmakase_protocol::request::{
            MAX_EDGE, MAX_MEASURE_REGIONS, MeasureColorSpace, MeasureRegion,
        };
        let full = p.full.unwrap_or(false);
        if full && p.max_edge.is_some() {
            return error("invalid_request", "cannot set both full and max_edge");
        }
        if let Some(edge) = p.max_edge
            && !(1..=MAX_EDGE).contains(&edge)
        {
            return error(
                "invalid_request",
                format!("max_edge must be between 1 and {MAX_EDGE}"),
            );
        }
        let regions = p.regions.unwrap_or_default();
        if regions.len() > MAX_MEASURE_REGIONS {
            return error(
                "invalid_request",
                format!("at most {MAX_MEASURE_REGIONS} regions may be measured at once"),
            );
        }
        let mut wire_regions = Vec::with_capacity(regions.len());
        for r in regions {
            let wire = MeasureRegion {
                label: r.label,
                x: r.x,
                y: r.y,
                width: r.width,
                height: r.height,
            };
            if let Err(msg) = wire.validate() {
                return error("invalid_request", msg);
            }
            wire_regions.push(wire);
        }
        let request = Request::Measure {
            max_edge: p.max_edge,
            full,
            color_space: p.color_space.map(|s| match s {
                McpMeasureColorSpace::Srgb => MeasureColorSpace::Srgb,
                McpMeasureColorSpace::Melissa => MeasureColorSpace::Melissa,
                McpMeasureColorSpace::AdobeRgb => MeasureColorSpace::AdobeRgb,
                McpMeasureColorSpace::Prophoto => MeasureColorSpace::Prophoto,
            }),
            histogram: p.histogram.unwrap_or(false),
            regions: wire_regions,
        };
        self.work(move |c| measure(&c, p.target, request, || context.ct.is_cancelled()))
            .await
    }
    #[tool(
        description = "Start exporting the guarded edit to a new JPEG, TIFF or PNG file, in sRGB unless color_space is adobe-rgb or prophoto (TIFF only). Supports Resize to Fit (fit or max_edge, never enlarging), post-resize output_sharpening (screen, matte_paper, glossy_paper or custom), JPEG quality (1–100, refused for TIFF/PNG), and resolution ppi (1–10000, default 240). Returns a job ID; call get_job until status is completed before claiming the file exists. Does not overwrite files."
    )]
    async fn export_photo(&self, Parameters(p): Parameters<Export>) -> CallToolResult {
        match build_export_request(p) {
            Ok((request, target)) => self.send(request, Some(target)).await,
            Err(message) => error("invalid_request", message),
        }
    }
    #[tool(
        description = "Read an export job's progress and captured revision. Only completed confirms file publication; failed includes an error. Job IDs belong to the running app session.",
        annotations(read_only_hint = true)
    )]
    async fn get_job(&self, Parameters(p): Parameters<Job>) -> CallToolResult {
        self.send(Request::Job { job_id: p.job_id }, None).await
    }
    #[tool(
        description = "Create a new mask on the open photo as one undo step: subject, sky or background (via the AI Masks extension; waits up to 60 seconds until ready), entire_image (the whole photo), luminance_range (low, high, optional falloff in 0–1), color_range (point [x, y] or area [x0, y0, x1, y1] in normalized 0–1 developed-photo coordinates matching preview_photo, plus optional amount), linear (from, to in normalized image coordinates -4..=4), or radial (center, radii, optional angle and feather). Returns the new mask index and fresh generation/revision in state."
    )]
    async fn create_mask(
        &self,
        Parameters(p): Parameters<CreateMask>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        if p.target.mask.is_some() {
            return error(
                "unsupported_scope",
                "create_mask creates a new mask; omit target.mask or use add_mask_component",
            );
        }
        let source = match build_mask_source(
            p.kind,
            MaskShapeInputs {
                low: p.low,
                high: p.high,
                falloff: p.falloff,
                point: p.point,
                area: p.area,
                amount: p.amount,
                from: p.from,
                to: p.to,
                center: p.center,
                radii: p.radii,
                angle: p.angle,
                feather: p.feather,
            },
        ) {
            Ok(source) => source,
            Err(e) => return e,
        };
        let request = Request::CreateMask {
            name: p.name,
            source,
        };
        self.work(move |c| run_mask_command(&c, request, p.target, || context.ct.is_cancelled()))
            .await
    }
    #[tool(
        description = "Add, subtract or intersect a component (subject, sky, background, entire_image, luminance_range, color_range, linear or radial) on an existing mask named by target.mask (requires fresh generation and revision). For AI masks, waits up to 60 seconds until ready. Returns the mask and component indices and fresh state."
    )]
    async fn add_mask_component(
        &self,
        Parameters(p): Parameters<AddMaskComponent>,
        context: RequestContext<RoleServer>,
    ) -> CallToolResult {
        if p.target.mask.is_none() {
            return error(
                "target_required",
                "add_mask_component requires target.mask with generation and revision",
            );
        }
        let source = match build_mask_source(
            p.kind,
            MaskShapeInputs {
                low: p.low,
                high: p.high,
                falloff: p.falloff,
                point: p.point,
                area: p.area,
                amount: p.amount,
                from: p.from,
                to: p.to,
                center: p.center,
                radii: p.radii,
                angle: p.angle,
                feather: p.feather,
            },
        ) {
            Ok(source) => source,
            Err(e) => return e,
        };
        let request = Request::AddMaskComponent {
            op: p.op.into(),
            source,
        };
        self.work(move |c| run_mask_command(&c, request, p.target, || context.ct.is_cancelled()))
            .await
    }
    #[tool(
        description = "Invert the mask named by target.mask (or a specific component when component is given) as one undo step. Requires target.mask, generation and revision. Returns updated state."
    )]
    async fn invert_mask(&self, Parameters(p): Parameters<MaskOpTarget>) -> CallToolResult {
        if p.target.mask.is_none() {
            return error(
                "target_required",
                "invert_mask requires target.mask with generation and revision",
            );
        }
        self.send(
            Request::InvertMask {
                component: p.component,
            },
            Some(p.target),
        )
        .await
    }
    #[tool(
        description = "Delete the mask named by target.mask (or a specific component when component is given; deleting the last component deletes the mask) as one undo step. Requires target.mask, generation and revision. Returns updated state."
    )]
    async fn delete_mask(&self, Parameters(p): Parameters<MaskOpTarget>) -> CallToolResult {
        if p.target.mask.is_none() {
            return error(
                "target_required",
                "delete_mask requires target.mask with generation and revision",
            );
        }
        self.send(
            Request::DeleteMask {
                component: p.component,
            },
            Some(p.target),
        )
        .await
    }
}

fn run_mask_command(
    c: &Connection,
    request: Request,
    target: McpTarget,
    cancelled: impl Fn() -> bool,
) -> CallToolResult {
    if cancelled() {
        return error("cancelled", "Tool call was cancelled");
    }
    let started = match ask(c, &request, Some(target)) {
        Ok(r) => r,
        Err(e) => return e,
    };
    if started["result"]["status"] != "running" {
        return result(started);
    }
    let Some(id) = started["result"]["selection_id"].as_u64() else {
        return error("invalid_reply", "Mask selection returned no selection ID");
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if cancelled() {
            return CallToolResult::structured_error(json!({
                "ok": false,
                "code": "cancelled",
                "error": "Stopped waiting; the AI mask selection may still finish in the app",
                "selection_id": id,
            }));
        }
        wait_for(c, Until::Selection { selection_id: id });
        let reply = match ask(c, &Request::Selection { selection_id: id }, None) {
            Ok(r) => r,
            Err(e) => return e,
        };
        match reply["result"]["status"].as_str() {
            Some("completed") => {
                if reply["result"]["generation"] != reply["state"]["generation"]
                    || reply["result"]["revision"] != reply["state"]["revision"]
                {
                    return CallToolResult::structured_error(json!({
                        "ok": false,
                        "code": "stale_target",
                        "error": "The open photo or edit changed after the AI mask selection completed; inspect get_state before editing",
                        "state": reply["state"],
                        "result": reply["result"],
                    }));
                }
                return result(reply);
            }
            Some("failed") => {
                let code = reply["result"]["code"]
                    .as_str()
                    .unwrap_or("selection_failed");
                let message = reply["result"]["error"]
                    .as_str()
                    .unwrap_or("Mask selection failed");
                return CallToolResult::structured_error(json!({
                    "ok": false,
                    "code": code,
                    "error": message,
                    "state": reply["state"],
                    "result": reply["result"],
                }));
            }
            Some("running") => {}
            _ => return error("invalid_reply", "Unknown mask selection status"),
        }
        if Instant::now() >= deadline {
            return CallToolResult::structured_error(json!({
                "ok": false,
                "code": "timeout",
                "error": "Mask selection has not completed; inspect get_state before editing",
                "selection_id": id,
            }));
        }
    }
}

fn build_export_request(p: Export) -> Result<(Request, McpTarget), String> {
    use rawmakase_protocol::request::{
        CUSTOM_SHARPEN_AMOUNT_DEFAULT, CUSTOM_SHARPEN_AMOUNT_MAX, CUSTOM_SHARPEN_AMOUNT_MIN,
        CUSTOM_SHARPEN_RADIUS_DEFAULT, CUSTOM_SHARPEN_RADIUS_MAX, CUSTOM_SHARPEN_RADIUS_MIN,
        CUSTOM_SHARPEN_THRESHOLD_DEFAULT, CUSTOM_SHARPEN_THRESHOLD_MAX,
        CUSTOM_SHARPEN_THRESHOLD_MIN, ColorSpace, ExportFit, ExportSharpening, MAX_EDGE, MAX_PPI,
        MAX_QUALITY, MEGAPIXELS_MAX, MEGAPIXELS_MIN, MIN_PPI, MIN_QUALITY, PERCENT_MAX,
        PERCENT_MIN, SharpenAmount, SizeUnit,
    };
    if p.max_edge.is_some() && p.fit.is_some() {
        return Err("max_edge and fit cannot both be set".into());
    }
    if let Some(edge) = p.max_edge
        && !(1..=MAX_EDGE).contains(&edge)
    {
        return Err(format!("max_edge must be an integer from 1 to {MAX_EDGE}"));
    }
    if let Some(q) = p.quality
        && !(MIN_QUALITY..=MAX_QUALITY).contains(&q)
    {
        return Err(format!(
            "quality must be an integer from {MIN_QUALITY} to {MAX_QUALITY}"
        ));
    }
    if let Some(ppi) = p.ppi
        && !(MIN_PPI..=MAX_PPI).contains(&ppi)
    {
        return Err(format!(
            "ppi must be an integer from {MIN_PPI} to {MAX_PPI}"
        ));
    }
    let fit = match p.fit {
        None => None,
        Some(f) => {
            let positive = |v: Option<f64>, field: &str| -> Result<f64, String> {
                let v = v.ok_or_else(|| format!("fit.{field} is required for this mode"))?;
                if !v.is_finite() || v <= 0.0 {
                    return Err(format!("fit.{field} must be a positive finite number"));
                }
                Ok(v)
            };
            let unit = match f.unit.unwrap_or(McpSizeUnit::Px) {
                McpSizeUnit::Px => SizeUnit::Px,
                McpSizeUnit::In => SizeUnit::In,
                McpSizeUnit::Cm => SizeUnit::Cm,
            };
            let converted = match f.mode {
                McpFitMode::WidthHeight | McpFitMode::Dimensions => {
                    if f.value.is_some() {
                        return Err(
                            "fit.value is not used with width_height or dimensions; use width and height".into(),
                        );
                    }
                    let width = positive(f.width, "width")?;
                    let height = positive(f.height, "height")?;
                    match f.mode {
                        McpFitMode::WidthHeight => ExportFit::WidthHeight {
                            width,
                            height,
                            unit,
                        },
                        McpFitMode::Dimensions => ExportFit::Dimensions {
                            width,
                            height,
                            unit,
                        },
                        _ => unreachable!(),
                    }
                }
                McpFitMode::LongEdge | McpFitMode::ShortEdge => {
                    if f.width.is_some() || f.height.is_some() {
                        return Err(
                            "fit.width and fit.height are not used with long_edge or short_edge; use value".into(),
                        );
                    }
                    let value = positive(f.value, "value")?;
                    match f.mode {
                        McpFitMode::LongEdge => ExportFit::LongEdge { value, unit },
                        McpFitMode::ShortEdge => ExportFit::ShortEdge { value, unit },
                        _ => unreachable!(),
                    }
                }
                McpFitMode::Megapixels => {
                    if f.width.is_some() || f.height.is_some() {
                        return Err(
                            "fit.width and fit.height are not used with megapixels; use value"
                                .into(),
                        );
                    }
                    if f.unit.is_some() {
                        return Err("fit.unit is not valid for megapixels".into());
                    }
                    let value = f.value.ok_or("fit.value is required for megapixels")?;
                    if !value.is_finite() || !(MEGAPIXELS_MIN..=MEGAPIXELS_MAX).contains(&value) {
                        return Err(format!(
                            "fit.value must be a number from {MEGAPIXELS_MIN} to {MEGAPIXELS_MAX}"
                        ));
                    }
                    ExportFit::Megapixels { value }
                }
                McpFitMode::Percentage => {
                    if f.width.is_some() || f.height.is_some() {
                        return Err(
                            "fit.width and fit.height are not used with percentage; use value"
                                .into(),
                        );
                    }
                    if f.unit.is_some() {
                        return Err("fit.unit is not valid for percentage".into());
                    }
                    let value = f.value.ok_or("fit.value is required for percentage")?;
                    if !value.is_finite() || !(PERCENT_MIN..=PERCENT_MAX).contains(&value) {
                        return Err(format!(
                            "fit.value must be a number from {PERCENT_MIN} to {PERCENT_MAX}"
                        ));
                    }
                    ExportFit::Percentage { value }
                }
            };
            Some(converted)
        }
    };
    let output_sharpening = match p.output_sharpening {
        None => None,
        Some(s) => {
            let amount = match s.amount.unwrap_or(McpSharpenAmount::Standard) {
                McpSharpenAmount::Low => SharpenAmount::Low,
                McpSharpenAmount::Standard => SharpenAmount::Standard,
                McpSharpenAmount::High => SharpenAmount::High,
            };
            let converted = match s.media {
                McpSharpenMedia::Screen
                | McpSharpenMedia::MattePaper
                | McpSharpenMedia::GlossyPaper => {
                    if s.custom_amount.is_some()
                        || s.custom_radius.is_some()
                        || s.custom_threshold.is_some()
                    {
                        return Err(
                            "output_sharpening custom_amount, custom_radius and custom_threshold are only valid when media is custom".into(),
                        );
                    }
                    match s.media {
                        McpSharpenMedia::Screen => ExportSharpening::Screen { amount },
                        McpSharpenMedia::MattePaper => ExportSharpening::MattePaper { amount },
                        McpSharpenMedia::GlossyPaper => ExportSharpening::GlossyPaper { amount },
                        McpSharpenMedia::Custom => unreachable!(),
                    }
                }
                McpSharpenMedia::Custom => {
                    if s.amount.is_some() {
                        return Err(
                            "output_sharpening.amount is not valid when media is custom; use custom_amount".into(),
                        );
                    }
                    let ca = s.custom_amount.unwrap_or(CUSTOM_SHARPEN_AMOUNT_DEFAULT);
                    if !ca.is_finite()
                        || !(CUSTOM_SHARPEN_AMOUNT_MIN..=CUSTOM_SHARPEN_AMOUNT_MAX).contains(&ca)
                    {
                        return Err(format!(
                            "output_sharpening.custom_amount must be a number from {CUSTOM_SHARPEN_AMOUNT_MIN} to {CUSTOM_SHARPEN_AMOUNT_MAX}"
                        ));
                    }
                    let cr = s.custom_radius.unwrap_or(CUSTOM_SHARPEN_RADIUS_DEFAULT);
                    if !cr.is_finite()
                        || !(CUSTOM_SHARPEN_RADIUS_MIN..=CUSTOM_SHARPEN_RADIUS_MAX).contains(&cr)
                    {
                        return Err(format!(
                            "output_sharpening.custom_radius must be a number from {CUSTOM_SHARPEN_RADIUS_MIN} to {CUSTOM_SHARPEN_RADIUS_MAX}"
                        ));
                    }
                    let ct = s
                        .custom_threshold
                        .unwrap_or(CUSTOM_SHARPEN_THRESHOLD_DEFAULT);
                    if !ct.is_finite()
                        || !(CUSTOM_SHARPEN_THRESHOLD_MIN..=CUSTOM_SHARPEN_THRESHOLD_MAX)
                            .contains(&ct)
                    {
                        return Err(format!(
                            "output_sharpening.custom_threshold must be a number from {CUSTOM_SHARPEN_THRESHOLD_MIN} to {CUSTOM_SHARPEN_THRESHOLD_MAX}"
                        ));
                    }
                    ExportSharpening::Custom {
                        custom_amount: ca,
                        custom_radius: cr,
                        custom_threshold: ct,
                    }
                }
            };
            Some(converted)
        }
    };
    let request = Request::Export {
        path: p.path.into(),
        max_edge: p.max_edge,
        fit,
        color_space: p.color_space.map(|s| match s {
            McpColorSpace::Srgb => ColorSpace::Srgb,
            McpColorSpace::AdobeRgb => ColorSpace::AdobeRgb,
            McpColorSpace::Prophoto => ColorSpace::Prophoto,
        }),
        quality: p.quality,
        ppi: p.ppi,
        output_sharpening,
    };
    Ok((request, p.target))
}

fn preview(
    c: &Connection,
    target: McpTarget,
    edge: u32,
    cancelled: impl Fn() -> bool,
) -> CallToolResult {
    if cancelled() {
        return error("cancelled", "Tool call was cancelled");
    }
    let dir = match tempfile::tempdir() {
        Ok(d) => d,
        Err(e) => return error("preview_failed", e.to_string()),
    };
    let path = dir.path().join("preview.jpg");
    let request = Request::Preview {
        path: path.clone(),
        max_edge: Some(edge),
    };
    let started = match ask(c, &request, Some(target)) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let Some(id) = started["result"]["job_id"].as_u64() else {
        return error("invalid_reply", "Preview returned no job ID");
    };
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if cancelled() {
            return error(
                "cancelled",
                "Stopped waiting; temporary preview output will be discarded",
            );
        }
        wait_for(c, Until::Job { job_id: id });
        let reply = match ask(c, &Request::Job { job_id: id }, None) {
            Ok(r) => r,
            Err(e) => return e,
        };
        match reply["result"]["status"].as_str() {
            Some("completed") => {
                let bytes = match std::fs::read(&path) {
                    Ok(b) if b.len() <= 8 * 1024 * 1024 => b,
                    Ok(_) => return error("preview_too_large", "Preview exceeds 8 MiB"),
                    Err(e) => return error("preview_failed", e.to_string()),
                };
                let mut output = result(reply);
                output
                    .content
                    .push(ContentBlock::image(STANDARD.encode(bytes), "image/jpeg"));
                return output;
            }
            Some("failed") => return CallToolResult::structured_error(reply),
            Some("running") => {}
            _ => return error("invalid_reply", "Unknown preview job status"),
        }
        if Instant::now() >= deadline {
            return error(
                "timeout",
                "Preview has not completed; its temporary output will be discarded",
            );
        }
    }
}

fn measure(
    c: &Connection,
    target: McpTarget,
    request: Request,
    cancelled: impl Fn() -> bool,
) -> CallToolResult {
    if cancelled() {
        return error("cancelled", "Tool call was cancelled");
    }
    let started = match ask(c, &request, Some(target)) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let Some(id) = started["result"]["job_id"].as_u64() else {
        return error("invalid_reply", "Measure returned no job ID");
    };
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if cancelled() {
            return error("cancelled", "Stopped waiting for measurement");
        }
        wait_for(c, Until::Job { job_id: id });
        let reply = match ask(c, &Request::Job { job_id: id }, None) {
            Ok(r) => r,
            Err(e) => return e,
        };
        match reply["result"]["status"].as_str() {
            Some("completed") => return result(reply),
            Some("failed") => return CallToolResult::structured_error(reply),
            Some("running") => {}
            _ => return error("invalid_reply", "Unknown measurement job status"),
        }
        if Instant::now() >= deadline {
            return error("timeout", "Measurement has not completed");
        }
    }
}

#[tool_handler]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("rawmakase", env!("CARGO_PKG_VERSION")))
            .with_instructions("Controls the running RAWmakase desktop app. Enable local access on the MCP extension's Settings tab in Preferences > Extensions. Read capabilities and state first. Use fresh generation/revision guards for each edit. Preview images to assess changes. Tool success confirms application, not save/export completion unless explicitly stated. Do not retry mutations after connection errors or outcome_unknown: inspect state. The desktop must remain responsive; this is not a headless service.")
    }
}

pub fn run(cli: Cli) -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let server = Server::new(cli.data_dir.unwrap_or_else(default_data_dir));
        let service = server.serve(rmcp::transport::stdio()).await?;
        service.waiting().await?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Some MCP clients, Claude among them, don't resolve `$ref`. They send a
    /// referenced object as a JSON string, which the adapter then rejects
    /// (issue 881), so every tool schema must be self-contained.
    #[test]
    fn tool_schemas_inline_every_parameter_type() {
        let tools = Server::tool_router().list_all();
        assert!(!tools.is_empty());
        for tool in tools {
            let schema = Value::Object((*tool.input_schema).clone());
            let text = schema.to_string();
            assert!(
                !text.contains("$ref") && !text.contains("$defs"),
                "{} references a shared definition: {text}",
                tool.name
            );
            if let Some(target) = schema["properties"].get("target") {
                assert_eq!(target["type"], "object", "{}: {target}", tool.name);
            }
        }
    }

    /// The bundled manifest names this program, its adapter and its version,
    /// which the app's version sets.
    #[test]
    fn the_manifest_declares_this_program_and_adapter() {
        let manifest = include_str!("../rawmakase-extension.toml");
        let (extension, adapter) = ADAPTER.split_once('/').unwrap();
        for line in [
            format!("id = \"{extension}\""),
            format!("id = \"{adapter}\""),
            format!("version = \"{}\"", env!("CARGO_PKG_VERSION")),
            format!("path = \"{}\"", env!("CARGO_PKG_NAME")),
            "launch = \"external\"".to_string(),
        ] {
            assert!(manifest.lines().any(|l| l == line), "{line}");
        }
    }

    /// export_photo's color space takes the socket's names and is optional.
    #[test]
    fn export_photo_takes_an_optional_color_space() {
        let read = |value: Value| serde_json::from_value::<Export>(value);
        let target = json!({"photo_id": 1, "generation": 2, "revision": 3});
        let export = read(json!({"path": "/tmp/a.tif", "target": target})).unwrap();
        assert!(export.color_space.is_none());
        for name in ["srgb", "adobe-rgb", "prophoto"] {
            let export =
                read(json!({"path": "/tmp/a.tif", "target": target, "color_space": name})).unwrap();
            assert!(export.color_space.is_some(), "{name}");
        }
        assert!(
            read(json!({"path": "/tmp/a.tif", "target": target, "color_space": "p3"})).is_err()
        );
        let tools = Server::tool_router().list_all();
        let tool = tools.iter().find(|t| t.name == "export_photo").unwrap();
        let schema = Value::Object((*tool.input_schema).clone()).to_string();
        assert!(
            schema.contains("adobe-rgb") && schema.contains("prophoto"),
            "{schema}"
        );
        for field in [
            "fit",
            "output_sharpening",
            "quality",
            "ppi",
            "glossy_paper",
            "width_height",
        ] {
            assert!(schema.contains(field), "missing {field} in {schema}");
        }
    }

    #[test]
    fn export_photo_builds_and_validates_fit_sharpening_quality_and_ppi() {
        let target = json!({"photo_id": 1, "generation": 2, "revision": 3});
        let build = |value: Value| {
            let parsed: Export = serde_json::from_value(value).unwrap();
            build_export_request(parsed)
        };
        let (req, _) = build(json!({
            "path": "/tmp/print.jpg",
            "target": target,
            "fit": {"mode": "width_height", "width": 1748, "height": 1181},
            "color_space": "srgb",
            "quality": 95,
            "ppi": 300,
            "output_sharpening": {"media": "glossy_paper", "amount": "standard"}
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            json!({
                "cmd": "export",
                "path": "/tmp/print.jpg",
                "fit": {"mode": "width_height", "width": 1748.0, "height": 1181.0},
                "color_space": "srgb",
                "quality": 95,
                "ppi": 300,
                "output_sharpening": {"media": "glossy_paper", "amount": "standard"}
            })
        );

        let (req, _) = build(json!({
            "path": "/tmp/custom.jpg",
            "target": target,
            "fit": {"mode": "short_edge", "value": 4.0, "unit": "in"},
            "output_sharpening": {"media": "custom", "custom_amount": 90.0}
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            json!({
                "cmd": "export",
                "path": "/tmp/custom.jpg",
                "fit": {"mode": "short_edge", "value": 4.0, "unit": "in"},
                "output_sharpening": {
                    "media": "custom",
                    "custom_amount": 90.0,
                    "custom_radius": 0.6_f32,
                    "custom_threshold": 2.0
                }
            })
        );

        for bad in [
            json!({"path": "/tmp/a.jpg", "target": target, "max_edge": 1000, "fit": {"mode": "long_edge", "value": 1000}}),
            json!({"path": "/tmp/a.jpg", "target": target, "quality": 0}),
            json!({"path": "/tmp/a.jpg", "target": target, "quality": 101}),
            json!({"path": "/tmp/a.jpg", "target": target, "ppi": 0}),
            json!({"path": "/tmp/a.jpg", "target": target, "ppi": 10001}),
            json!({"path": "/tmp/a.jpg", "target": target, "fit": {"mode": "width_height", "width": 100}}),
            json!({"path": "/tmp/a.jpg", "target": target, "fit": {"mode": "long_edge", "width": 100, "value": 100}}),
            json!({"path": "/tmp/a.jpg", "target": target, "fit": {"mode": "megapixels", "value": 12, "unit": "px"}}),
            json!({"path": "/tmp/a.jpg", "target": target, "fit": {"mode": "percentage", "value": 120}}),
            json!({"path": "/tmp/a.jpg", "target": target, "output_sharpening": {"media": "screen", "custom_radius": 1.0}}),
            json!({"path": "/tmp/a.jpg", "target": target, "output_sharpening": {"media": "custom", "amount": "high"}}),
            json!({"path": "/tmp/a.jpg", "target": target, "output_sharpening": {"media": "custom", "custom_radius": 5.0}}),
        ] {
            assert!(build(bad.clone()).is_err(), "{bad}");
        }
    }

    /// set_crop accepts rect, numeric aspect, or W:H ratio string with optional center,
    /// and both set_crop and reset_crop are exposed as tools.
    #[test]
    fn crop_tools_parse_rect_and_aspect_inputs() {
        let target = json!({"photo_id": 1, "generation": 2, "revision": 3});
        let rect: Crop = serde_json::from_value(json!({
            "rect": [0.1, 0.2, 0.8, 0.9],
            "target": target
        }))
        .unwrap();
        assert_eq!(rect.rect, Some([0.1, 0.2, 0.8, 0.9]));
        assert!(rect.aspect.is_none());

        let ratio_str: Crop = serde_json::from_value(json!({
            "aspect": "148:100",
            "center": [0.4, 0.6],
            "target": target
        }))
        .unwrap();
        assert!(matches!(ratio_str.aspect, Some(McpAspect::Text(ref s)) if s == "148:100"));
        assert_eq!(ratio_str.center, Some([0.4, 0.6]));

        let ratio_num: Crop = serde_json::from_value(json!({
            "aspect": 1.48,
            "target": target
        }))
        .unwrap();
        assert!(matches!(ratio_num.aspect, Some(McpAspect::Number(n)) if (n - 1.48).abs() < 1e-9));

        assert!(
            serde_json::from_value::<Crop>(json!({
                "aspect": "148:100",
                "unknown": true,
                "target": target
            }))
            .is_err()
        );

        let tools = Server::tool_router().list_all();
        assert!(tools.iter().any(|t| t.name == "set_crop"));
        assert!(tools.iter().any(|t| t.name == "reset_crop"));
    }

    /// measure_photo accepts all supported color spaces and normalized regions,
    /// with every schema parameter inlined.
    #[test]
    fn measure_photo_parses_color_spaces_and_regions() {
        let read = |value: Value| serde_json::from_value::<Measure>(value);
        let target = json!({"photo_id": 1, "generation": 2, "revision": 3});
        let minimal = read(json!({"target": target})).unwrap();
        assert!(minimal.color_space.is_none());
        assert!(minimal.regions.is_none());
        for space in ["srgb", "melissa", "adobe-rgb", "prophoto"] {
            let parsed = read(json!({
                "target": target,
                "color_space": space,
                "histogram": true,
                "regions": [{"label": "shirt", "x": 0.4, "y": 0.6, "width": 0.1, "height": 0.1}]
            }))
            .unwrap();
            assert!(parsed.color_space.is_some(), "{space}");
            assert_eq!(parsed.regions.unwrap().len(), 1);
        }
        assert!(read(json!({"target": target, "color_space": "p3"})).is_err());
        let tools = Server::tool_router().list_all();
        let tool = tools.iter().find(|t| t.name == "measure_photo").unwrap();
        let schema = Value::Object((*tool.input_schema).clone()).to_string();
        assert!(
            schema.contains("melissa") && schema.contains("regions"),
            "{schema}"
        );
    }

    #[test]
    fn set_parameters_schema_is_inlined_and_reads_a_map() {
        let target = json!({"photo_id": 1, "generation": 2, "revision": 3});
        let batch: ParameterBatch = serde_json::from_value(json!({
            "values": {"exposure": 0.85, "contrast": 5, "highlights": -65, "shadows": 38},
            "target": target,
        }))
        .unwrap();
        assert_eq!(batch.values.len(), 4);
        assert_eq!(batch.values["exposure"], 0.85);
        assert_eq!(batch.values["highlights"], -65.0);
        let tools = Server::tool_router().list_all();
        let tool = tools.iter().find(|t| t.name == "set_parameters").unwrap();
        let schema = Value::Object((*tool.input_schema).clone());
        assert_eq!(schema["properties"]["values"]["type"], "object");
        assert_eq!(schema["properties"]["target"]["type"], "object");
        assert!(
            schema["required"]
                .as_array()
                .unwrap()
                .contains(&json!("values"))
        );
    }
}
