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
use rawmakase_protocol::request::{
    CollectionKind, MAX_PARAMETERS, MAX_PROFILE_AMOUNT, MAX_TICKS, MaskOp as WireMaskOp,
    MaskSource, Module, Press, Until,
};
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
    /// List camera profiles that fit the open photo, as the Develop Profile menu does
    Profiles {
        /// Only the profiles in this group (submenu)
        #[arg(long)]
        group: Option<String>,
    },
    /// Set the open photo's camera profile by name or id (and optionally its
    /// Profile Amount, 0–200%), or adjust the current profile's amount alone
    Profile {
        /// Profile name (or part of it when unique), or its id with --id;
        /// omit with --amount to adjust the current profile's amount
        #[arg(required_unless_present = "amount")]
        name: Option<String>,
        /// Only look in this group (submenu)
        #[arg(long, conflicts_with = "id", requires = "name")]
        group: Option<String>,
        /// `name` is the profile's id, as `profiles` lists it
        #[arg(long, requires = "name")]
        id: bool,
        /// Profile Amount in percent (0–200), for a profile that supports Amount
        #[arg(long, allow_negative_numbers = true)]
        amount: Option<f64>,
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
        /// Long edge in pixels (shorthand for `--fit long-edge --size PX`)
        #[arg(long, conflicts_with_all = ["fit", "width", "height", "size", "unit"])]
        max_edge: Option<u32>,
        /// Resize to Fit mode (never enlarges)
        #[arg(long, value_enum)]
        fit: Option<FitMode>,
        /// Maximum width for --fit width-height or --fit dimensions
        #[arg(long)]
        width: Option<f64>,
        /// Maximum height for --fit width-height or --fit dimensions
        #[arg(long)]
        height: Option<f64>,
        /// Target size for --fit long-edge, short-edge, megapixels or percentage
        #[arg(long)]
        size: Option<f64>,
        /// Length unit for width-height, dimensions, long-edge or short-edge (default: px)
        #[arg(long, value_enum)]
        unit: Option<SizeUnit>,
        /// The color space; sRGB when left out. ProPhoto RGB needs a TIFF path.
        #[arg(long, value_enum)]
        color_space: Option<ColorSpace>,
        /// Quality for JPEG and lossy JPEG XL, 1–100 (default: 92); refused for TIFF and PNG
        #[arg(long, value_parser = clap::value_parser!(u8).range(1..=100))]
        quality: Option<u8>,
        /// Resolution tag in pixels per inch, 1–10000 (default: 240); also scales in/cm fit and print sharpening
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=10_000))]
        ppi: Option<u32>,
        /// Post-resize output sharpening medium
        #[arg(long, value_enum)]
        sharpen: Option<SharpenMedia>,
        /// Output sharpening strength for screen, matte-paper or glossy-paper (default: standard)
        #[arg(long, value_enum)]
        sharpen_amount: Option<SharpenAmount>,
        /// Custom output sharpening amount, 0–300 (requires --sharpen custom; default: 60)
        #[arg(long)]
        sharpen_custom_amount: Option<f32>,
        /// Custom output sharpening radius in pixels, 0.2–3.0 (requires --sharpen custom; default: 0.6)
        #[arg(long)]
        sharpen_radius: Option<f32>,
        /// Custom output sharpening threshold, 0–10 (requires --sharpen custom; default: 2)
        #[arg(long)]
        sharpen_threshold: Option<f32>,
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
    /// Measure tone and color of the captured edit in memory without writing a file
    Measure {
        /// Long edge in pixels to render at (1..=16384); defaults to 1600
        #[arg(long, conflicts_with = "full")]
        max_edge: Option<u32>,
        /// Measure the full-resolution cropped render instead of a preview edge
        #[arg(long)]
        full: bool,
        /// Color space measurements are evaluated in; sRGB when left out
        #[arg(long, value_enum)]
        color_space: Option<MeasureColorSpace>,
        /// Include 256-bin luminance and per-channel histograms
        #[arg(long)]
        histogram: bool,
        /// Normalized rectangle on the cropped photo: `x,y,width,height` or
        /// `label=x,y,width,height` in [0, 1] (repeatable, at most 32)
        #[arg(long = "region", value_name = "[LABEL=]X,Y,W,H")]
        regions: Vec<String>,
        #[arg(long)]
        no_wait: bool,
        #[arg(long, default_value_t = 120)]
        timeout: u64,
    },
    /// Inspect an output job (completed means its file has been published)
    Job { id: u64 },
    /// Create a mask on the open photo (Subject/Sky/Background, the entire
    /// image, luminance or color range, linear or radial gradient)
    CreateMask {
        /// Optional mask name (at most 256 UTF-8 bytes)
        #[arg(long)]
        name: Option<String>,
        /// For AI masks, return as soon as selection starts instead of waiting
        #[arg(long)]
        no_wait: bool,
        /// Seconds to wait for an AI mask selection to complete
        #[arg(long, default_value_t = 60)]
        timeout: u64,
        #[command(subcommand)]
        kind: MaskSourceArgs,
    },
    /// Add, subtract, or intersect a component on the mask named by --mask
    /// (requires --generation and --revision)
    AddMaskComponent {
        #[arg(value_enum)]
        op: CliMaskOp,
        /// For AI masks, return as soon as selection starts instead of waiting
        #[arg(long)]
        no_wait: bool,
        /// Seconds to wait for an AI mask selection to complete
        #[arg(long, default_value_t = 60)]
        timeout: u64,
        #[command(subcommand)]
        kind: MaskSourceArgs,
    },
    /// Invert the mask named by --mask, or one component with --component
    /// (requires --generation and --revision)
    InvertMask {
        /// Optional component index within the mask; omit to invert the whole mask
        #[arg(long)]
        component: Option<usize>,
    },
    /// Delete the mask named by --mask, or one component with --component
    /// (requires --generation and --revision)
    DeleteMask {
        /// Optional component index within the mask; omit to delete the whole mask
        #[arg(long)]
        component: Option<usize>,
    },
    /// Inspect an asynchronous AI mask selection started with --no-wait
    Selection { id: u64 },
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
    /// Set one slider (`set exposure 0.5`) or several together in one undo step
    /// (`set exposure=0.85 contrast=5 highlights=-65 shadows=38`): EV for
    /// exposure, kelvin for temperature, degrees for straighten, pixels for
    /// sharpening_radius, 0..150 for sharpening_amount, else percent
    Set {
        /// Either `<slider> <value>` or one or more `<slider>=<value>` assignments
        #[arg(
            required = true,
            allow_negative_numbers = true,
            value_name = "SLIDER[=VALUE]"
        )]
        args: Vec<String>,
    },
    /// Replace the RGB, red, green or blue point curve with 2–32 normalized
    /// `X,Y` points (strictly increasing inputs)
    Curve {
        #[arg(value_enum)]
        channel: CurveChannel,
        /// Normalized `input,output` pairs, black at 0 and white at 1, e.g.
        /// `0,0 0.25,0.2 0.75,0.8 1,1`. An HDR edit's can go on above white, to 1.96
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
    /// Set, fit to an aspect ratio, or reset the open photo's crop rectangle
    /// (normalized 0..1 coordinates of the straightened frame)
    #[command(group(
        clap::ArgGroup::new("mode")
            .required(true)
            .args(["rect", "aspect", "reset"])
    ))]
    Crop {
        /// Explicit [left, top, right, bottom] rectangle in 0..1
        #[arg(
            long,
            value_delimiter = ',',
            num_args = 1..=4,
            allow_negative_numbers = true,
            value_names = ["LEFT", "TOP", "RIGHT", "BOTTOM"],
            conflicts_with_all = ["aspect", "center", "reset"]
        )]
        rect: Option<Vec<f32>>,
        /// Fit the largest crop of this literal width:height ratio (e.g. 148:100 or 1.48)
        #[arg(long, value_name = "W:H", conflicts_with_all = ["rect", "reset"])]
        aspect: Option<String>,
        /// Center point [x, y] in 0..1 for --aspect (defaults to 0.5 0.5)
        #[arg(
            long,
            value_delimiter = ',',
            num_args = 1..=2,
            allow_negative_numbers = true,
            value_names = ["X", "Y"],
            requires = "aspect"
        )]
        center: Option<Vec<f32>>,
        /// Reset the crop rectangle to [0, 0, 1, 1], keeping straighten and orientation
        #[arg(long, conflicts_with_all = ["rect", "aspect", "center"])]
        reset: bool,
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

/// Parses one `X,Y` curve point: two finite numbers from 0 to
/// [`rawmakase_protocol::curve::MAXIMUM`] separated by a comma.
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
        let max = rawmakase_protocol::curve::MAXIMUM;
        if !value.is_finite() || !(0.0..=max).contains(&value) {
            return Err(format!(
                "\"{s}\" is outside 0–{max:.2} (curve inputs and outputs must be finite numbers, black at 0 and white at 1)"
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

/// Resize to Fit mode for `export`.
#[derive(Clone, Copy, clap::ValueEnum)]
enum FitMode {
    /// Within --width × --height as given
    WidthHeight,
    /// Within --width × --height in either orientation
    Dimensions,
    /// Long edge to --size
    LongEdge,
    /// Short edge to --size
    ShortEdge,
    /// Total pixel count to --size megapixels (0.01–900)
    Megapixels,
    /// Scale to --size percent (1–100)
    Percentage,
}

/// Length unit for `export --fit`.
#[derive(Clone, Copy, clap::ValueEnum)]
enum SizeUnit {
    Px,
    In,
    Cm,
}

/// Output sharpening medium for `export --sharpen`.
#[derive(Clone, Copy, clap::ValueEnum)]
enum SharpenMedia {
    Screen,
    MattePaper,
    GlossyPaper,
    Custom,
}

/// Output sharpening strength for `export --sharpen-amount`.
#[derive(Clone, Copy, clap::ValueEnum)]
enum SharpenAmount {
    Low,
    Standard,
    High,
}

/// The color space `measure` evaluates rendered pixels in.
#[derive(Clone, Copy, clap::ValueEnum)]
enum MeasureColorSpace {
    /// Encoded sRGB
    Srgb,
    /// Melissa RGB (ProPhoto primaries with sRGB curve, Lightroom's histogram/readout space)
    Melissa,
    /// Adobe RGB (1998)
    AdobeRgb,
    /// ProPhoto RGB (ROMM RGB)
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
enum CliMaskOp {
    Add,
    Subtract,
    Intersect,
}

#[derive(Subcommand)]
enum MaskSourceArgs {
    /// Select Subject (via the AI Masks extension)
    Subject,
    /// Select Sky (via the AI Masks extension)
    Sky,
    /// Select Background (via the AI Masks extension)
    Background,
    /// The whole photo
    EntireImage,
    /// Display luminance range (0..=1)
    LuminanceRange {
        #[arg(long)]
        low: f32,
        #[arg(long)]
        high: f32,
        #[arg(long, default_value_t = 0.15)]
        falloff_low: f32,
        #[arg(long, default_value_t = 0.0)]
        falloff_high: f32,
    },
    /// Color range sampled on the developed photo (normalized 0..=1 coordinates)
    ColorRange {
        /// Point sample X Y in 0..=1 developed-photo coordinates (may be repeated, up to 5 total)
        #[arg(long, num_args = 2, value_names = ["X", "Y"], action = clap::ArgAction::Append)]
        point: Vec<f32>,
        /// Box sample X0 Y0 X1 Y1 in 0..=1 developed-photo coordinates (may be repeated, up to 5 total)
        #[arg(long, num_args = 4, value_names = ["X0", "Y0", "X1", "Y1"], action = clap::ArgAction::Append)]
        area: Vec<f32>,
        /// Refine amount in 0..=1
        #[arg(long, default_value_t = 0.5)]
        amount: f32,
    },
    /// Linear gradient in normalized image-space coordinates (-4..=4)
    Linear {
        #[arg(long, required = true, num_args = 2, value_names = ["X", "Y"], action = clap::ArgAction::Set, allow_negative_numbers = true)]
        from: Vec<f32>,
        #[arg(long, required = true, num_args = 2, value_names = ["X", "Y"], action = clap::ArgAction::Set, allow_negative_numbers = true)]
        to: Vec<f32>,
    },
    /// Radial gradient in normalized image-space coordinates (-4..=4)
    Radial {
        #[arg(long, required = true, num_args = 2, value_names = ["X", "Y"], action = clap::ArgAction::Set, allow_negative_numbers = true)]
        center: Vec<f32>,
        #[arg(long, required = true, num_args = 2, value_names = ["RX", "RY"], action = clap::ArgAction::Set)]
        radii: Vec<f32>,
        #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
        angle: f32,
        #[arg(long, default_value_t = 0.5)]
        feather: f32,
    },
}

impl MaskSourceArgs {
    fn to_wire(&self) -> Result<MaskSource, String> {
        use rawmakase_protocol::request::MaskColorSample;
        let pair = |vals: &[f32], flag: &str| -> Result<[f32; 2], String> {
            match vals {
                [a, b] => Ok([*a, *b]),
                _ => Err(format!("{flag} requires exactly 2 numbers")),
            }
        };
        let source = match self {
            Self::Subject => MaskSource::Subject,
            Self::Sky => MaskSource::Sky,
            Self::Background => MaskSource::Background,
            Self::EntireImage => MaskSource::EntireImage,
            Self::LuminanceRange {
                low,
                high,
                falloff_low,
                falloff_high,
            } => MaskSource::LuminanceRange {
                low: *low,
                high: *high,
                falloff: [*falloff_low, *falloff_high],
            },
            Self::ColorRange {
                point,
                area,
                amount,
            } => {
                let (points, point_rem) = point.as_chunks::<2>();
                if !point_rem.is_empty() {
                    return Err("--point requires pairs of X Y coordinates".into());
                }
                let (areas, area_rem) = area.as_chunks::<4>();
                if !area_rem.is_empty() {
                    return Err("--area requires 4 coordinates X0 Y0 X1 Y1".into());
                }
                match (points, areas) {
                    ([p], []) => MaskSource::ColorRange {
                        point: Some(*p),
                        area: None,
                        samples: Vec::new(),
                        amount: *amount,
                    },
                    ([], [a]) => MaskSource::ColorRange {
                        point: None,
                        area: Some(*a),
                        samples: Vec::new(),
                        amount: *amount,
                    },
                    _ => {
                        let mut samples = Vec::with_capacity(points.len() + areas.len());
                        samples.extend(points.iter().copied().map(MaskColorSample::Point));
                        samples.extend(areas.iter().copied().map(MaskColorSample::Area));
                        MaskSource::ColorRange {
                            point: None,
                            area: None,
                            samples,
                            amount: *amount,
                        }
                    }
                }
            }
            Self::Linear { from, to } => MaskSource::Linear {
                from: pair(from, "--from")?,
                to: pair(to, "--to")?,
            },
            Self::Radial {
                center,
                radii,
                angle,
                feather,
            } => MaskSource::Radial {
                center: pair(center, "--center")?,
                radii: pair(radii, "--radii")?,
                angle: *angle,
                feather: *feather,
            },
        };
        source.validate().map_err(str::to_owned)?;
        Ok(source)
    }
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
        Command::Profiles { group } => vec![Request::Profiles {
            group: group.clone(),
        }],
        Command::Profile {
            name,
            group,
            id,
            amount,
        } => {
            if let Some(a) = *amount
                && !(a.is_finite() && (0. ..=MAX_PROFILE_AMOUNT).contains(&a))
            {
                return Err(format!(
                    "amount must be between 0 and {MAX_PROFILE_AMOUNT:.0}"
                ));
            }
            if *id {
                vec![Request::Profile {
                    id: name.clone(),
                    name: None,
                    group: None,
                    amount: *amount,
                }]
            } else {
                vec![Request::Profile {
                    id: None,
                    name: name.clone(),
                    group: group.clone(),
                    amount: *amount,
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
            fit,
            width,
            height,
            size,
            unit,
            color_space,
            quality,
            ppi,
            sharpen,
            sharpen_amount,
            sharpen_custom_amount,
            sharpen_radius,
            sharpen_threshold,
            ..
        } => {
            let fit = build_export_fit(*fit, *width, *height, *size, *unit)?;
            let output_sharpening = build_export_sharpening(
                *sharpen,
                *sharpen_amount,
                *sharpen_custom_amount,
                *sharpen_radius,
                *sharpen_threshold,
            )?;
            vec![Request::Export {
                path: absolute(path)?,
                max_edge: *max_edge,
                fit,
                color_space: color_space.map(|s| match s {
                    ColorSpace::Srgb => rawmakase_protocol::request::ColorSpace::Srgb,
                    ColorSpace::AdobeRgb => rawmakase_protocol::request::ColorSpace::AdobeRgb,
                    ColorSpace::Prophoto => rawmakase_protocol::request::ColorSpace::Prophoto,
                }),
                quality: *quality,
                ppi: *ppi,
                output_sharpening,
            }]
        }
        Command::Preview { path, max_edge, .. } => vec![Request::Preview {
            path: absolute(path)?,
            max_edge: Some(*max_edge),
        }],
        Command::Measure {
            max_edge,
            full,
            color_space,
            histogram,
            regions,
            ..
        } => {
            if let Some(edge) = *max_edge
                && !(1..=rawmakase_protocol::request::MAX_EDGE).contains(&edge)
            {
                return Err(format!(
                    "max_edge must be an integer from 1 to {}",
                    rawmakase_protocol::request::MAX_EDGE
                ));
            }
            if regions.len() > rawmakase_protocol::request::MAX_MEASURE_REGIONS {
                return Err(format!(
                    "at most {} regions may be measured at once",
                    rawmakase_protocol::request::MAX_MEASURE_REGIONS
                ));
            }
            let parsed_regions: Vec<rawmakase_protocol::request::MeasureRegion> = regions
                .iter()
                .map(|s| parse_region(s))
                .collect::<Result<_, _>>()?;
            vec![Request::Measure {
                max_edge: *max_edge,
                full: *full,
                color_space: color_space.map(|s| match s {
                    MeasureColorSpace::Srgb => rawmakase_protocol::request::MeasureColorSpace::Srgb,
                    MeasureColorSpace::Melissa => {
                        rawmakase_protocol::request::MeasureColorSpace::Melissa
                    }
                    MeasureColorSpace::AdobeRgb => {
                        rawmakase_protocol::request::MeasureColorSpace::AdobeRgb
                    }
                    MeasureColorSpace::Prophoto => {
                        rawmakase_protocol::request::MeasureColorSpace::Prophoto
                    }
                }),
                histogram: *histogram,
                regions: parsed_regions,
            }]
        }
        Command::Job { id } => vec![Request::Job { job_id: *id }],
        Command::CreateMask { name, kind, .. } => vec![Request::CreateMask {
            name: name.clone(),
            source: kind.to_wire()?,
        }],
        Command::AddMaskComponent { op, kind, .. } => vec![Request::AddMaskComponent {
            op: match op {
                CliMaskOp::Add => WireMaskOp::Add,
                CliMaskOp::Subtract => WireMaskOp::Subtract,
                CliMaskOp::Intersect => WireMaskOp::Intersect,
            },
            source: kind.to_wire()?,
        }],
        Command::InvertMask { component } => vec![Request::InvertMask {
            component: *component,
        }],
        Command::DeleteMask { component } => vec![Request::DeleteMask {
            component: *component,
        }],
        Command::Selection { id } => vec![Request::Selection { selection_id: *id }],
        Command::State | Command::Get { .. } | Command::Controls => vec![Request::State],
        Command::Set { args } => vec![parse_set_args(args)?],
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
        Command::Crop {
            rect,
            aspect,
            center,
            reset,
        } => {
            let rect = match rect {
                Some(values) => {
                    let [l, t, r, b]: [f32; 4] = values
                        .as_slice()
                        .try_into()
                        .map_err(|_| "--rect requires four numbers: LEFT TOP RIGHT BOTTOM")?;
                    if ![l, t, r, b]
                        .iter()
                        .all(|v| v.is_finite() && (0. ..=1.).contains(v))
                    {
                        return Err("--rect coordinates must be finite numbers in 0..=1".into());
                    }
                    if r - l < rawmakase_protocol::crop::MINIMUM_SIZE
                        || b - t < rawmakase_protocol::crop::MINIMUM_SIZE
                    {
                        return Err("--rect width and height must each be at least 0.01".into());
                    }
                    Some([l, t, r, b])
                }
                None => None,
            };
            let aspect = match aspect {
                Some(text) => Some(rawmakase_protocol::crop::parse_aspect(text)?),
                None => None,
            };
            let center = match center {
                Some(values) => {
                    let [x, y]: [f32; 2] = values
                        .as_slice()
                        .try_into()
                        .map_err(|_| "--center requires two numbers: X Y")?;
                    if ![x, y]
                        .iter()
                        .all(|v| v.is_finite() && (0. ..=1.).contains(v))
                    {
                        return Err("--center coordinates must be finite numbers in 0..=1".into());
                    }
                    Some([x, y])
                }
                None => None,
            };
            vec![Request::Crop {
                rect,
                aspect,
                center,
                reset: *reset,
            }]
        }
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

fn build_export_fit(
    fit: Option<FitMode>,
    width: Option<f64>,
    height: Option<f64>,
    size: Option<f64>,
    unit: Option<SizeUnit>,
) -> Result<Option<rawmakase_protocol::request::ExportFit>, String> {
    use rawmakase_protocol::request::{
        ExportFit, MEGAPIXELS_MAX, MEGAPIXELS_MIN, PERCENT_MAX, PERCENT_MIN,
        SizeUnit as WireSizeUnit,
    };
    let Some(mode) = fit else {
        if width.is_some() {
            return Err("--width requires --fit width-height or --fit dimensions".into());
        }
        if height.is_some() {
            return Err("--height requires --fit width-height or --fit dimensions".into());
        }
        if size.is_some() {
            return Err(
                "--size requires --fit long-edge, short-edge, megapixels or percentage".into(),
            );
        }
        if unit.is_some() {
            return Err("--unit requires --fit".into());
        }
        return Ok(None);
    };
    let positive = |v: Option<f64>, flag: &str| -> Result<f64, String> {
        let v = v.ok_or_else(|| format!("{flag} is required for this --fit mode"))?;
        if !v.is_finite() || v <= 0.0 {
            return Err(format!("{flag} must be a positive finite number"));
        }
        Ok(v)
    };
    let wire_unit = match unit.unwrap_or(SizeUnit::Px) {
        SizeUnit::Px => WireSizeUnit::Px,
        SizeUnit::In => WireSizeUnit::In,
        SizeUnit::Cm => WireSizeUnit::Cm,
    };
    let out = match mode {
        FitMode::WidthHeight | FitMode::Dimensions => {
            if size.is_some() {
                return Err("--size cannot be used with --fit width-height or dimensions; use --width and --height".into());
            }
            let w = positive(width, "--width")?;
            let h = positive(height, "--height")?;
            match mode {
                FitMode::WidthHeight => ExportFit::WidthHeight {
                    width: w,
                    height: h,
                    unit: wire_unit,
                },
                FitMode::Dimensions => ExportFit::Dimensions {
                    width: w,
                    height: h,
                    unit: wire_unit,
                },
                _ => unreachable!(),
            }
        }
        FitMode::LongEdge | FitMode::ShortEdge => {
            if width.is_some() || height.is_some() {
                return Err("--width and --height cannot be used with --fit long-edge or short-edge; use --size".into());
            }
            let v = positive(size, "--size")?;
            match mode {
                FitMode::LongEdge => ExportFit::LongEdge {
                    value: v,
                    unit: wire_unit,
                },
                FitMode::ShortEdge => ExportFit::ShortEdge {
                    value: v,
                    unit: wire_unit,
                },
                _ => unreachable!(),
            }
        }
        FitMode::Megapixels => {
            if width.is_some() || height.is_some() {
                return Err(
                    "--width and --height cannot be used with --fit megapixels; use --size".into(),
                );
            }
            if unit.is_some() {
                return Err("--unit cannot be used with --fit megapixels".into());
            }
            let v = size.ok_or("--size is required for --fit megapixels")?;
            if !v.is_finite() || !(MEGAPIXELS_MIN..=MEGAPIXELS_MAX).contains(&v) {
                return Err(format!(
                    "--size must be between {MEGAPIXELS_MIN} and {MEGAPIXELS_MAX} for --fit megapixels"
                ));
            }
            ExportFit::Megapixels { value: v }
        }
        FitMode::Percentage => {
            if width.is_some() || height.is_some() {
                return Err(
                    "--width and --height cannot be used with --fit percentage; use --size".into(),
                );
            }
            if unit.is_some() {
                return Err("--unit cannot be used with --fit percentage".into());
            }
            let v = size.ok_or("--size is required for --fit percentage")?;
            if !v.is_finite() || !(PERCENT_MIN..=PERCENT_MAX).contains(&v) {
                return Err(format!(
                    "--size must be between {PERCENT_MIN} and {PERCENT_MAX} for --fit percentage"
                ));
            }
            ExportFit::Percentage { value: v }
        }
    };
    Ok(Some(out))
}

fn build_export_sharpening(
    media: Option<SharpenMedia>,
    amount: Option<SharpenAmount>,
    custom_amount: Option<f32>,
    custom_radius: Option<f32>,
    custom_threshold: Option<f32>,
) -> Result<Option<rawmakase_protocol::request::ExportSharpening>, String> {
    use rawmakase_protocol::request::{
        CUSTOM_SHARPEN_AMOUNT_DEFAULT, CUSTOM_SHARPEN_AMOUNT_MAX, CUSTOM_SHARPEN_AMOUNT_MIN,
        CUSTOM_SHARPEN_RADIUS_DEFAULT, CUSTOM_SHARPEN_RADIUS_MAX, CUSTOM_SHARPEN_RADIUS_MIN,
        CUSTOM_SHARPEN_THRESHOLD_DEFAULT, CUSTOM_SHARPEN_THRESHOLD_MAX,
        CUSTOM_SHARPEN_THRESHOLD_MIN, ExportSharpening, SharpenAmount as WireAmount,
    };
    let Some(media) = media else {
        if amount.is_some() {
            return Err("--sharpen-amount requires --sharpen".into());
        }
        if custom_amount.is_some() || custom_radius.is_some() || custom_threshold.is_some() {
            return Err(
                "--sharpen-custom-amount, --sharpen-radius and --sharpen-threshold require --sharpen custom".into(),
            );
        }
        return Ok(None);
    };
    let wire_amount = match amount.unwrap_or(SharpenAmount::Standard) {
        SharpenAmount::Low => WireAmount::Low,
        SharpenAmount::Standard => WireAmount::Standard,
        SharpenAmount::High => WireAmount::High,
    };
    let out = match media {
        SharpenMedia::Screen | SharpenMedia::MattePaper | SharpenMedia::GlossyPaper => {
            if custom_amount.is_some() || custom_radius.is_some() || custom_threshold.is_some() {
                return Err(
                    "--sharpen-custom-amount, --sharpen-radius and --sharpen-threshold require --sharpen custom".into(),
                );
            }
            match media {
                SharpenMedia::Screen => ExportSharpening::Screen {
                    amount: wire_amount,
                },
                SharpenMedia::MattePaper => ExportSharpening::MattePaper {
                    amount: wire_amount,
                },
                SharpenMedia::GlossyPaper => ExportSharpening::GlossyPaper {
                    amount: wire_amount,
                },
                SharpenMedia::Custom => unreachable!(),
            }
        }
        SharpenMedia::Custom => {
            if amount.is_some() {
                return Err(
                    "--sharpen-amount cannot be used with --sharpen custom; use --sharpen-custom-amount".into(),
                );
            }
            let ca = custom_amount.unwrap_or(CUSTOM_SHARPEN_AMOUNT_DEFAULT);
            if !ca.is_finite()
                || !(CUSTOM_SHARPEN_AMOUNT_MIN..=CUSTOM_SHARPEN_AMOUNT_MAX).contains(&ca)
            {
                return Err(format!(
                    "--sharpen-custom-amount must be between {CUSTOM_SHARPEN_AMOUNT_MIN} and {CUSTOM_SHARPEN_AMOUNT_MAX}"
                ));
            }
            let cr = custom_radius.unwrap_or(CUSTOM_SHARPEN_RADIUS_DEFAULT);
            if !cr.is_finite()
                || !(CUSTOM_SHARPEN_RADIUS_MIN..=CUSTOM_SHARPEN_RADIUS_MAX).contains(&cr)
            {
                return Err(format!(
                    "--sharpen-radius must be between {CUSTOM_SHARPEN_RADIUS_MIN} and {CUSTOM_SHARPEN_RADIUS_MAX}"
                ));
            }
            let ct = custom_threshold.unwrap_or(CUSTOM_SHARPEN_THRESHOLD_DEFAULT);
            if !ct.is_finite()
                || !(CUSTOM_SHARPEN_THRESHOLD_MIN..=CUSTOM_SHARPEN_THRESHOLD_MAX).contains(&ct)
            {
                return Err(format!(
                    "--sharpen-threshold must be between {CUSTOM_SHARPEN_THRESHOLD_MIN} and {CUSTOM_SHARPEN_THRESHOLD_MAX}"
                ));
            }
            ExportSharpening::Custom {
                custom_amount: ca,
                custom_radius: cr,
                custom_threshold: ct,
            }
        }
    };
    Ok(Some(out))
}

/// Parses a CLI `--region` argument: `x,y,width,height` or
/// `label=x,y,width,height`.
fn parse_region(spec: &str) -> Result<rawmakase_protocol::request::MeasureRegion, String> {
    let (label, coords) = match spec.split_once('=') {
        Some((label, rest)) => {
            if label.is_empty() {
                return Err("region label must not be empty".into());
            }
            (Some(label.to_owned()), rest)
        }
        None => (None, spec),
    };
    let parts: Vec<&str> = coords.split(',').collect();
    if parts.len() != 4 {
        return Err(format!(
            "invalid region \"{spec}\": expected [label=]x,y,width,height"
        ));
    }
    let parse = |s: &str| {
        s.trim()
            .parse::<f64>()
            .map_err(|_| format!("invalid region coordinate \"{s}\" in \"{spec}\""))
    };
    let region = rawmakase_protocol::request::MeasureRegion {
        label,
        x: parse(parts[0])?,
        y: parse(parts[1])?,
        width: parse(parts[2])?,
        height: parse(parts[3])?,
    };
    region.validate().map_err(str::to_owned)?;
    Ok(region)
}

/// Parses `set` arguments: either `<slider> <value>` (single `set`) or one or
/// more `<slider>=<value>` assignments (`set_parameters` in one undo step).
fn parse_set_args(args: &[String]) -> Result<Request, String> {
    let parse_finite = |name: &str, raw: &str| -> Result<f64, String> {
        let value: f64 = raw
            .parse()
            .map_err(|_| format!("invalid value \"{raw}\" for \"{name}\""))?;
        if !value.is_finite() || !(value as f32).is_finite() {
            return Err(format!("value for \"{name}\" must be a finite float"));
        }
        Ok(value)
    };
    let with_eq = args.iter().filter(|a| a.contains('=')).count();
    if with_eq == 0 {
        return match args {
            [slider, value] => Ok(Request::Set {
                param: slider.clone(),
                value: parse_finite(slider, value)?,
            }),
            [slider] => Err(format!(
                "missing value for \"{slider}\" (use `set SLIDER VALUE` or `set SLIDER=VALUE ...`)"
            )),
            _ => Err("use `set SLIDER=VALUE ...` to set several parameters at once".into()),
        };
    }
    if with_eq != args.len() {
        return Err("use either `set SLIDER VALUE` or `set SLIDER=VALUE ...`".into());
    }
    if args.len() > MAX_PARAMETERS {
        return Err(format!(
            "at most {MAX_PARAMETERS} parameters may be set at once"
        ));
    }
    let mut values = std::collections::BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    for entry in args {
        let (name, raw) = entry
            .split_once('=')
            .expect("all entries contain `=` as checked above");
        if name.is_empty() {
            return Err(format!("missing parameter name in \"{entry}\""));
        }
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(format!("duplicate parameter \"{name}\""));
        }
        values.insert(name.to_owned(), parse_finite(name, raw)?);
    }
    Ok(Request::SetParameters { values })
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
    }
    | Command::Measure {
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
    if let Command::CreateMask {
        no_wait: false,
        timeout,
        ..
    }
    | Command::AddMaskComponent {
        no_wait: false,
        timeout,
        ..
    } = &cli.command
        && state["result"]["status"] == "running"
    {
        let id = state["result"]["selection_id"]
            .as_u64()
            .ok_or("Missing selection ID")?;
        let deadline = Instant::now() + Duration::from_secs(*timeout);
        loop {
            let _ = connection.ask(to_json(&Request::Wait {
                until: Until::Selection { selection_id: id },
                timeout_ms: Some(1000),
            })?);
            state = connection.ask(to_json(&Request::Selection { selection_id: id })?)?;
            match state["result"]["status"].as_str() {
                Some("completed") => {
                    if state["result"]["generation"] != state["generation"]
                        || state["result"]["revision"] != state["revision"]
                    {
                        return Err(
                            "stale_target: The open photo or edit changed after the AI mask selection completed; inspect state before editing"
                                .into(),
                        );
                    }
                    break;
                }
                Some("failed") => {
                    return Err(format!(
                        "{}: {}",
                        state["result"]["code"]
                            .as_str()
                            .unwrap_or("selection_failed"),
                        state["result"]["error"]
                            .as_str()
                            .unwrap_or("Mask selection failed")
                    ));
                }
                _ => {}
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "Mask selection {id} is still running; poll with selection {id}"
                ));
            }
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
        | Command::Profiles { .. }
        | Command::Profile { .. }
        | Command::Job { .. }
        | Command::CreateMask { .. }
        | Command::AddMaskComponent { .. }
        | Command::InvertMask { .. }
        | Command::DeleteMask { .. }
        | Command::Selection { .. }
        | Command::BuildPreviews { .. }
        | Command::Export { .. }
        | Command::Preview { .. }
        | Command::Measure { .. }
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
            if key == "crop" {
                match &state["crop"] {
                    Value::Null => return Err("no photo is open in Develop".into()),
                    value => out!("{value}"),
                }
            } else {
                match state["values"].get(&key) {
                    Some(value) => out!("{value}"),
                    None if state["mode"] != "develop" || state["photo"].is_null() => {
                        return Err("no photo is open in Develop".into());
                    }
                    None => return Err(format!("unknown slider \"{slider}\"")),
                }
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
            (vec!["rawmakase-ctl", "profiles"], "profiles"),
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
    fn profiles_are_listed_and_set_by_name_id_or_amount() {
        let request = |args: &[&str]| {
            let cli = Cli::try_parse_from(args).unwrap();
            requests(&cli.command).unwrap().remove(0)
        };
        assert_eq!(
            request(&["rawmakase-ctl", "profiles", "--group", "Fujifilm"]),
            json!({"cmd":"profiles","group":"Fujifilm"})
        );
        assert_eq!(
            request(&[
                "rawmakase-ctl",
                "profile",
                "Classic Chrome",
                "--group",
                "Fujifilm",
                "--amount",
                "75"
            ]),
            json!({"cmd":"profile","name":"Classic Chrome","group":"Fujifilm","amount":75.0})
        );
        assert_eq!(
            request(&["rawmakase-ctl", "profile", "--id", "camera-matrix"]),
            json!({"cmd":"profile","id":"camera-matrix"})
        );
        assert_eq!(
            request(&["rawmakase-ctl", "profile", "--amount", "125"]),
            json!({"cmd":"profile","amount":125.0})
        );
        assert!(Cli::try_parse_from(["rawmakase-ctl", "profile"]).is_err());
        assert!(
            Cli::try_parse_from(["rawmakase-ctl", "profile", "x", "--id", "--group", "g"]).is_err()
        );
        assert!(
            Cli::try_parse_from(["rawmakase-ctl", "profile", "--group", "g", "--amount", "50"])
                .is_err()
        );
        let bad = Cli::try_parse_from(["rawmakase-ctl", "profile", "--amount", "250"]).unwrap();
        assert!(requests(&bad.command).is_err());
        let neg = Cli::try_parse_from(["rawmakase-ctl", "profile", "--amount", "-5"]).unwrap();
        assert!(requests(&neg.command).is_err());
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
        let cli = Cli::try_parse_from(["rawmakase-ctl", "set", "exposure", "-s"]).unwrap();
        assert!(cli.state);
        assert!(
            requests(&cli.command)
                .unwrap_err()
                .contains("missing value")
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
            vec!["rawmakase-ctl", "curve", "rgb", "0,1.97", "1,1"],
            vec!["rawmakase-ctl", "curve", "rgb", "0,-0.1", "1,1"],
            vec!["rawmakase-ctl", "curve", "rgb", "--", "-0.1,0", "1,1"],
            vec!["rawmakase-ctl", "curve", "rgb", "NaN,0", "1,1"],
            vec!["rawmakase-ctl", "curve", "rgb", "0,inf", "1,1"],
        ] {
            assert!(Cli::try_parse_from(&bad).is_err(), "{bad:?}");
        }

        // Above white, as an HDR edit's.
        let above = ["rawmakase-ctl", "curve", "rgb", "0,0", "1,1.1", "1.96,1.8"];
        assert!(requests(&Cli::try_parse_from(above).unwrap().command).is_ok());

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

    #[test]
    fn export_forwards_fit_sharpening_quality_and_ppi() {
        let path = std::env::temp_dir().join("print.jpg");
        let path = path.to_str().unwrap();
        let cli = Cli::try_parse_from([
            "rawmakase-ctl",
            "export",
            path,
            "--fit",
            "width-height",
            "--width",
            "1748",
            "--height",
            "1181",
            "--color-space",
            "srgb",
            "--sharpen",
            "glossy-paper",
            "--sharpen-amount",
            "standard",
            "--quality",
            "95",
            "--ppi",
            "300",
        ])
        .unwrap();
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({
                "cmd": "export",
                "path": path,
                "fit": {"mode": "width_height", "width": 1748.0, "height": 1181.0},
                "color_space": "srgb",
                "quality": 95,
                "ppi": 300,
                "output_sharpening": {"media": "glossy_paper", "amount": "standard"}
            })]
        );

        let cli = Cli::try_parse_from([
            "rawmakase-ctl",
            "export",
            path,
            "--fit",
            "dimensions",
            "--width",
            "6",
            "--height",
            "4",
            "--unit",
            "in",
            "--sharpen",
            "custom",
            "--sharpen-custom-amount",
            "80",
            "--sharpen-radius",
            "0.8",
            "--sharpen-threshold",
            "1.5",
        ])
        .unwrap();
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({
                "cmd": "export",
                "path": path,
                "fit": {"mode": "dimensions", "width": 6.0, "height": 4.0, "unit": "in"},
                "output_sharpening": {
                    "media": "custom",
                    "custom_amount": 80.0,
                    "custom_radius": 0.8_f32,
                    "custom_threshold": 1.5
                }
            })]
        );

        for (args, expected_fit) in [
            (
                vec![
                    "rawmakase-ctl",
                    "export",
                    path,
                    "--fit",
                    "long-edge",
                    "--size",
                    "2048",
                ],
                json!({"mode": "long_edge", "value": 2048.0}),
            ),
            (
                vec![
                    "rawmakase-ctl",
                    "export",
                    path,
                    "--fit",
                    "short-edge",
                    "--size",
                    "10",
                    "--unit",
                    "cm",
                ],
                json!({"mode": "short_edge", "value": 10.0, "unit": "cm"}),
            ),
            (
                vec![
                    "rawmakase-ctl",
                    "export",
                    path,
                    "--fit",
                    "megapixels",
                    "--size",
                    "12",
                ],
                json!({"mode": "megapixels", "value": 12.0}),
            ),
            (
                vec![
                    "rawmakase-ctl",
                    "export",
                    path,
                    "--fit",
                    "percentage",
                    "--size",
                    "50",
                ],
                json!({"mode": "percentage", "value": 50.0}),
            ),
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert_eq!(
                requests(&cli.command).unwrap(),
                [json!({"cmd": "export", "path": path, "fit": expected_fit})]
            );
        }

        // Clap-level conflicts and range rejections.
        for bad in [
            vec![
                "rawmakase-ctl",
                "export",
                path,
                "--max-edge",
                "1000",
                "--fit",
                "long-edge",
                "--size",
                "1000",
            ],
            vec!["rawmakase-ctl", "export", path, "--quality", "0"],
            vec!["rawmakase-ctl", "export", path, "--quality", "101"],
            vec!["rawmakase-ctl", "export", path, "--ppi", "0"],
            vec!["rawmakase-ctl", "export", path, "--ppi", "10001"],
        ] {
            assert!(Cli::try_parse_from(&bad).is_err(), "{bad:?}");
        }

        // Semantic validation rejections in `requests`.
        for bad in [
            vec!["rawmakase-ctl", "export", path, "--width", "100"],
            vec!["rawmakase-ctl", "export", path, "--size", "100"],
            vec!["rawmakase-ctl", "export", path, "--unit", "in"],
            vec![
                "rawmakase-ctl",
                "export",
                path,
                "--fit",
                "width-height",
                "--width",
                "100",
            ],
            vec![
                "rawmakase-ctl",
                "export",
                path,
                "--fit",
                "width-height",
                "--width",
                "100",
                "--height",
                "100",
                "--size",
                "50",
            ],
            vec![
                "rawmakase-ctl",
                "export",
                path,
                "--fit",
                "long-edge",
                "--width",
                "100",
            ],
            vec![
                "rawmakase-ctl",
                "export",
                path,
                "--fit",
                "megapixels",
                "--size",
                "12",
                "--unit",
                "px",
            ],
            vec![
                "rawmakase-ctl",
                "export",
                path,
                "--fit",
                "percentage",
                "--size",
                "105",
            ],
            vec!["rawmakase-ctl", "export", path, "--sharpen-amount", "high"],
            vec![
                "rawmakase-ctl",
                "export",
                path,
                "--sharpen",
                "screen",
                "--sharpen-radius",
                "0.8",
            ],
            vec![
                "rawmakase-ctl",
                "export",
                path,
                "--sharpen",
                "custom",
                "--sharpen-amount",
                "high",
            ],
            vec![
                "rawmakase-ctl",
                "export",
                path,
                "--sharpen",
                "custom",
                "--sharpen-radius",
                "5",
            ],
        ] {
            let cli = Cli::try_parse_from(&bad).unwrap();
            assert!(requests(&cli.command).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn crop_commands_parse_rect_aspect_center_and_reset() {
        let parse = |args: &[&str]| {
            let mut full = vec!["rawmakase-ctl"];
            full.extend_from_slice(args);
            let cli = Cli::try_parse_from(full).unwrap();
            requests(&cli.command)
        };
        assert_eq!(
            parse(&["crop", "--aspect", "148:100"]).unwrap(),
            [json!({"cmd": "crop", "aspect": 1.48})]
        );
        assert_eq!(
            parse(&["crop", "--aspect", "16:9", "--center", "0.4", "0.6"]).unwrap(),
            [json!({"cmd": "crop", "aspect": 16.0 / 9.0, "center": [0.4_f32, 0.6_f32]})]
        );
        assert_eq!(
            parse(&["crop", "--aspect", "1.5", "--center", "0.25,0.75"]).unwrap(),
            [json!({"cmd": "crop", "aspect": 1.5, "center": [0.25_f32, 0.75_f32]})]
        );
        assert_eq!(
            parse(&["crop", "--rect", "0.1", "0.2", "0.8", "0.9"]).unwrap(),
            [json!({"cmd": "crop", "rect": [0.1_f32, 0.2_f32, 0.8_f32, 0.9_f32]})]
        );
        assert_eq!(
            parse(&["crop", "--rect", "0.1,0.2,0.8,0.9"]).unwrap(),
            [json!({"cmd": "crop", "rect": [0.1_f32, 0.2_f32, 0.8_f32, 0.9_f32]})]
        );
        assert_eq!(
            parse(&["crop", "--reset"]).unwrap(),
            [json!({"cmd": "crop", "reset": true})]
        );
        // Invalid combinations are refused by clap.
        for bad in [
            &["crop"][..],
            &["crop", "--rect", "0,0,1,1", "--aspect", "3:2"][..],
            &["crop", "--aspect", "3:2", "--reset"][..],
            &["crop", "--center", "0.5", "0.5"][..],
            &["crop", "--reset", "--center", "0.5", "0.5"][..],
        ] {
            let mut full = vec!["rawmakase-ctl"];
            full.extend_from_slice(bad);
            assert!(Cli::try_parse_from(full).is_err(), "{bad:?}");
        }
        // Invalid values fail cleanly during request construction.
        for bad in [
            &["crop", "--rect", "0.1", "0.2", "0.8"][..],
            &["crop", "--rect", "-0.1", "0", "1", "1"][..],
            &["crop", "--rect", "0.5", "0", "0.505", "1"][..],
            &["crop", "--aspect", "0:1"][..],
            &["crop", "--aspect", "148:100", "--center", "0.5"][..],
            &["crop", "--aspect", "148:100", "--center", "1.2", "0.5"][..],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn measure_forwards_options_and_validates_regions() {
        let cli = Cli::try_parse_from([
            "rawmakase-ctl",
            "measure",
            "--max-edge",
            "1024",
            "--color-space",
            "melissa",
            "--histogram",
            "--region",
            "shirt=0.4,0.6,0.1,0.1",
            "--region",
            "0.1,0.2,0.3,0.4",
        ])
        .unwrap();
        assert_eq!(
            requests(&cli.command).unwrap(),
            [json!({
                "cmd": "measure",
                "max_edge": 1024,
                "color_space": "melissa",
                "histogram": true,
                "regions": [
                    {"label": "shirt", "x": 0.4, "y": 0.6, "width": 0.1, "height": 0.1},
                    {"x": 0.1, "y": 0.2, "width": 0.3, "height": 0.4}
                ]
            })]
        );
        let full = Cli::try_parse_from(["rawmakase-ctl", "measure", "--full"]).unwrap();
        assert_eq!(
            requests(&full.command).unwrap(),
            [json!({"cmd": "measure", "full": true})]
        );
        assert!(
            Cli::try_parse_from(["rawmakase-ctl", "measure", "--full", "--max-edge", "800"])
                .is_err()
        );
        let bad =
            Cli::try_parse_from(["rawmakase-ctl", "measure", "--region", "0.8,0,0.5,0.2"]).unwrap();
        assert!(requests(&bad.command).is_err());
        let bad_label =
            Cli::try_parse_from(["rawmakase-ctl", "measure", "--region", "=0.1,0.1,0.2,0.2"])
                .unwrap();
        assert!(requests(&bad_label.command).is_err());
    }

    #[test]
    fn set_accepts_multiple_key_value_pairs_as_set_parameters() {
        let cli = Cli::try_parse_from([
            "rawmakase-ctl",
            "--photo-id",
            "17",
            "--generation",
            "2",
            "--revision",
            "3",
            "-s",
            "set",
            "exposure=0.85",
            "contrast=5",
            "highlights=-65",
            "shadows=38",
        ])
        .unwrap();
        assert!(cli.state);
        assert_eq!(cli.photo_id, Some(17));
        assert_eq!(cli.generation, Some(2));
        assert_eq!(cli.revision, Some(3));
        assert_eq!(
            requests(&cli.command).unwrap(),
            vec![json!({
                "cmd": "set_parameters",
                "values": {
                    "contrast": 5.0,
                    "exposure": 0.85,
                    "highlights": -65.0,
                    "shadows": 38.0
                }
            })]
        );

        let single_kv = Cli::try_parse_from(["rawmakase-ctl", "set", "exposure=-0.5"]).unwrap();
        assert_eq!(
            requests(&single_kv.command).unwrap(),
            vec![json!({
                "cmd": "set_parameters",
                "values": {"exposure": -0.5}
            })]
        );

        for bad in [
            vec!["rawmakase-ctl", "set", "exposure=1", "exposure=2"],
            vec!["rawmakase-ctl", "set", "Exposure=1", "exposure=2"],
            vec!["rawmakase-ctl", "set", "exposure=1", "contrast", "5"],
            vec!["rawmakase-ctl", "set", "exposure", "1", "contrast", "5"],
            vec!["rawmakase-ctl", "set", "=1"],
            vec!["rawmakase-ctl", "set", "exposure=bright"],
            vec!["rawmakase-ctl", "set", "exposure=1e100"],
            vec!["rawmakase-ctl", "set", "exposure", "NaN"],
        ] {
            let cli = Cli::try_parse_from(&bad).unwrap();
            assert!(requests(&cli.command).is_err(), "{bad:?}");
        }

        // Invalid `set` arguments report an argument error even when the app is
        // not running (before attempting to read `control.json`).
        let missing_dir = std::env::temp_dir().join("rawmakase-nonexistent-ctl-test");
        let cli = Cli::try_parse_from([
            "rawmakase-ctl",
            "--data-dir",
            missing_dir.to_str().unwrap(),
            "set",
            "exposure",
            "bright",
        ])
        .unwrap();
        let err = run(cli).unwrap_err();
        assert!(err.contains("invalid value"), "{err}");
        assert!(!err.contains("control.json"), "{err}");
    }

    #[test]
    fn mask_commands_become_requests() {
        let parse = |args: &[&str]| {
            let mut all = vec!["rawmakase-ctl"];
            all.extend_from_slice(args);
            requests(&Cli::try_parse_from(all).unwrap().command).unwrap()
        };
        assert_eq!(
            parse(&["create-mask", "background"]),
            [json!({"cmd":"create_mask","kind":"background"})]
        );
        assert_eq!(
            parse(&["create-mask", "entire-image"]),
            [json!({"cmd":"create_mask","kind":"entire_image"})]
        );
        assert_eq!(
            parse(&[
                "create-mask",
                "--name",
                "Window",
                "luminance-range",
                "--low",
                "0.7",
                "--high",
                "1.0"
            ]),
            [
                json!({"cmd":"create_mask","name":"Window","kind":"luminance_range","low":0.7f32,"high":1.0f32,"falloff":[0.15f32,0.0f32]})
            ]
        );
        assert_eq!(
            parse(&[
                "create-mask",
                "color-range",
                "--point",
                "0.25",
                "0.5",
                "--amount",
                "0.4"
            ]),
            [
                json!({"cmd":"create_mask","kind":"color_range","point":[0.25f32,0.5f32],"amount":0.4f32})
            ]
        );
        assert_eq!(
            parse(&[
                "create-mask",
                "linear",
                "--from",
                "-0.2",
                "0.0",
                "--to",
                "0.5",
                "0.8"
            ]),
            [
                json!({"cmd":"create_mask","kind":"linear","from":[-0.2f32,0.0f32],"to":[0.5f32,0.8f32]})
            ]
        );
        assert_eq!(
            parse(&[
                "--generation",
                "2",
                "--revision",
                "5",
                "--mask",
                "0",
                "add-mask-component",
                "subtract",
                "radial",
                "--center",
                "0.5",
                "0.5",
                "--radii",
                "0.25",
                "0.2",
                "--angle",
                "-15",
                "--feather",
                "0.6"
            ]),
            [
                json!({"cmd":"add_mask_component","op":"subtract","kind":"radial","center":[0.5f32,0.5f32],"radii":[0.25f32,0.2f32],"angle":-15.0f32,"feather":0.6f32})
            ]
        );
        assert_eq!(
            parse(&[
                "--generation",
                "2",
                "--revision",
                "5",
                "--mask",
                "0",
                "invert-mask"
            ]),
            [json!({"cmd":"invert_mask"})]
        );
        assert_eq!(
            parse(&[
                "--generation",
                "2",
                "--revision",
                "5",
                "--mask",
                "0",
                "invert-mask",
                "--component",
                "1"
            ]),
            [json!({"cmd":"invert_mask","component":1})]
        );
        assert_eq!(
            parse(&[
                "--generation",
                "2",
                "--revision",
                "5",
                "--mask",
                "0",
                "delete-mask"
            ]),
            [json!({"cmd":"delete_mask"})]
        );
        assert_eq!(
            parse(&["selection", "3"]),
            [json!({"cmd":"selection","selection_id":3})]
        );
        // Validation rejects low > high and empty color-range before sending.
        let bad = Cli::try_parse_from([
            "rawmakase-ctl",
            "create-mask",
            "luminance-range",
            "--low",
            "0.8",
            "--high",
            "0.2",
        ])
        .unwrap();
        assert!(requests(&bad.command).is_err());
        let bad_color =
            Cli::try_parse_from(["rawmakase-ctl", "create-mask", "color-range"]).unwrap();
        assert!(requests(&bad_color.command).is_err());

        // Missing required linear/radial flags are rejected by clap (never panic).
        for args in [
            vec!["rawmakase-ctl", "create-mask", "linear"],
            vec!["rawmakase-ctl", "create-mask", "linear", "--from", "0", "0"],
            vec!["rawmakase-ctl", "create-mask", "radial"],
            vec![
                "rawmakase-ctl",
                "create-mask",
                "radial",
                "--center",
                "0.5",
                "0.5",
            ],
            // Duplicate --from / --center flags are rejected instead of silently dropped.
            vec![
                "rawmakase-ctl",
                "create-mask",
                "linear",
                "--from",
                "0",
                "0",
                "--from",
                "0.2",
                "0.2",
                "--to",
                "1",
                "1",
            ],
            vec![
                "rawmakase-ctl",
                "create-mask",
                "radial",
                "--center",
                "0.5",
                "0.5",
                "--center",
                "0.4",
                "0.4",
                "--radii",
                "0.2",
                "0.2",
            ],
        ] {
            assert!(Cli::try_parse_from(args.clone()).is_err(), "{args:?}");
        }

        // Repeated --point / --area flags forward all samples (and reject > 5).
        assert_eq!(
            parse(&[
                "create-mask",
                "color-range",
                "--point",
                "0.1",
                "0.2",
                "--point",
                "0.8",
                "0.9",
                "--area",
                "0.2",
                "0.3",
                "0.6",
                "0.7"
            ]),
            [json!({
                "cmd": "create_mask",
                "kind": "color_range",
                "samples": [
                    [0.1f32, 0.2f32],
                    [0.8f32, 0.9f32],
                    [0.2f32, 0.3f32, 0.6f32, 0.7f32]
                ],
                "amount": 0.5f32
            })]
        );
        let too_many = Cli::try_parse_from([
            "rawmakase-ctl",
            "create-mask",
            "color-range",
            "--point",
            "0.1",
            "0.1",
            "--point",
            "0.2",
            "0.2",
            "--point",
            "0.3",
            "0.3",
            "--point",
            "0.4",
            "0.4",
            "--point",
            "0.5",
            "0.5",
            "--point",
            "0.6",
            "0.6",
        ])
        .unwrap();
        assert!(requests(&too_many.command).is_err());
    }

    #[test]
    fn create_mask_rejects_stale_ai_selection_completion() {
        use std::net::TcpListener;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        struct TempDir(PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = TempDir(std::env::temp_dir().join(format!(
            "rawmakase-ctl-stale-selection-{}",
            std::process::id()
        )));
        std::fs::create_dir_all(&dir.0).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        std::fs::write(
            dir.0.join("control.json"),
            json!({
                "protocol": 1,
                "port": listener.local_addr().unwrap().port(),
                "token": "test-token",
            })
            .to_string(),
        )
        .unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let end = stop.clone();
        let server = std::thread::spawn(move || {
            while !end.load(Ordering::Relaxed) {
                let (mut stream, _) = match listener.accept() {
                    Ok(pair) => pair,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Err(e) => panic!("{e}"),
                };
                stream.set_nonblocking(false).unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 0 {
                    let req: Value = serde_json::from_str(&line).unwrap();
                    line.clear();
                    let (state, result) = match req["cmd"].as_str().unwrap() {
                        "create_mask" if req["kind"] == "background" => (
                            json!({"generation":3,"revision":7}),
                            json!({"selection_id":1,"status":"running"}),
                        ),
                        "create_mask" if req["kind"] == "subject" => (
                            json!({"generation":3,"revision":7}),
                            json!({"selection_id":2,"status":"running"}),
                        ),
                        "wait" => (
                            json!({"generation":3,"revision":8}),
                            json!({"status":"applied"}),
                        ),
                        "selection" if req["selection_id"] == 1 => (
                            json!({"generation":3,"revision":8}),
                            json!({"selection_id":1,"status":"completed","mask":0,"component":0,"generation":3,"revision":8}),
                        ),
                        "selection" if req["selection_id"] == 2 => (
                            json!({"generation":4,"revision":0}),
                            json!({"selection_id":2,"status":"completed","mask":0,"component":0,"generation":3,"revision":8}),
                        ),
                        other => panic!("unexpected cmd: {other}"),
                    };
                    let reply = json!({
                        "ok": true,
                        "protocol": 1,
                        "request_id": req["request_id"],
                        "state": state,
                        "result": result,
                    });
                    writeln!(stream, "{reply}").unwrap();
                }
            }
        });

        let data_dir = dir.0.to_str().unwrap();
        let ok_cli = Cli::try_parse_from([
            "rawmakase-ctl",
            "--data-dir",
            data_dir,
            "create-mask",
            "background",
        ])
        .unwrap();
        run(ok_cli).unwrap();

        let stale_cli = Cli::try_parse_from([
            "rawmakase-ctl",
            "--data-dir",
            data_dir,
            "create-mask",
            "subject",
        ])
        .unwrap();
        let err = run(stale_cli).unwrap_err();
        assert!(err.contains("stale_target"), "unexpected: {err}");

        stop.store(true, Ordering::Relaxed);
        server.join().unwrap();
    }

    /// Windows executables default to a 1 MiB main-thread stack; building the
    /// derived clap command tree must stay well under that limit so both
    /// `rawmakase-ctl` and `rawmakase` (which embeds `Cli`) start cleanly on
    /// Windows even in dev/test builds.
    #[test]
    fn cli_parser_fits_inside_windows_default_stack() {
        use clap::CommandFactory;
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let cmd = Cli::command();
                assert!(cmd.has_subcommands());
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
