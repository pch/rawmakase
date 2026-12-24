//! `rawmakase-extension.toml`: what an extension is and what it contributes.
//!
//! Unknown keys are an error everywhere in the manifest, tables included, so a
//! typo can't silently disable a feature and a contribution table this version
//! doesn't know (`[[filter]]`, `[[importer]]`, …) is refused rather than
//! ignored. [`Manifest::parse`] reads and validates; the JSON Schema
//! ([`schema`]) is committed as `docs/extensions/manifest.schema.json`.
use crate::controls::Choice;
pub use crate::filter_manifest::{
    Filter, FilterParam, FilterParamCondition, FilterParamControl, FilterPass, FilterPassKind,
    FilterScope, FilterStage, MAX_CURVE_POINTS, MAX_EFFECTIVE_REACH, MAX_FILTER_BUFFERS,
    MAX_FILTER_CURVES, MAX_FILTER_OPTIONS, MAX_FILTER_PARAMS, MAX_FILTER_PASSES,
    MAX_FILTER_WASM_BYTES, MAX_FILTER_WGSL_BYTES, MAX_PASS_INPUTS, MAX_REACH_1D, MAX_REACH_2D,
    MIN_CURVE_POINTS, MaskBlend, parse_curve_points,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The manifest's file name, at the root of a package or an extension's folder.
pub const FILE: &str = "rawmakase-extension.toml";

/// The manifest format this version reads, the `api` key. A manifest with a
/// later one was written for a later RAWmakase, which knows tables this one
/// doesn't.
pub const API: u32 = 7;

/// The first `api` that reads `[[mask-generator]]`.
pub const MASK_GENERATOR_API: u32 = 2;

/// The first `api` that reads `[[source]]`.
pub const SOURCE_API: u32 = 3;
/// The first `api` that reads `[[retouch-generator]]` and the `secret`
/// setting control. Its framing and handle rules are API 2's.
pub const RETOUCH_GENERATOR_API: u32 = 3;
/// The first `api` that reads `[[export-destination]]`. Its framing and
/// handle rules are API 2's.
pub const EXPORT_DESTINATION_API: u32 = 4;
/// The first `api` that reads `[[filter]]`.
pub const FILTER_API: u32 = 5;
/// The first `api` that reads an export destination's `name-setting`.
pub const NAME_SETTING_API: u32 = 6;
/// The first `api` that reads `[[raw-converter]]`. Its framing and handle
/// rules are API 2's.
pub const RAW_CONVERTER_API: u32 = 7;

/// The bundled extension that may claim the provenance Select Subject and
/// Select Sky saved before extensions existed.
pub const AI_MASKS: &str = "rawmakase.ai-masks";

/// The provenance values saved masks already carry, which only [`AI_MASKS`]
/// may claim.
pub const LEGACY_PROVENANCE: [&str; 2] = ["subject", "sky"];

/// A parsed manifest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "rawmakase-extension.toml")]
pub struct Manifest {
    /// What the extension is.
    pub extension: Extension,
    /// What it reaches beyond the app, shown before installing.
    #[serde(default)]
    pub access: Access,
    /// The program behind its commands, panels and control adapters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<Program>,
    /// Settings, shown on the extension's page in Preferences.
    #[serde(default, rename = "setting", skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<Setting>,
    /// Commands, saved as `<extension>/<command>` in the command registry.
    #[serde(default, rename = "command", skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<Command>,
    /// Panels of host-drawn controls the program fills.
    #[serde(default, rename = "panel", skip_serializing_if = "Vec::is_empty")]
    pub panels: Vec<Panel>,
    /// Adapters translating a device or a protocol into commands.
    #[serde(
        default,
        rename = "control-adapter",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub control_adapters: Vec<ControlAdapter>,
    /// Generators of raster masks, from `api = 2`.
    #[serde(
        default,
        rename = "mask-generator",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub mask_generators: Vec<MaskGenerator>,
    /// Sources of new photos (a watched folder, a tethered camera), from
    /// `api = 3`.
    #[serde(default, rename = "source", skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<Source>,
    /// Generators of retouch patches (object removal), from `api = 3`.
    #[serde(
        default,
        rename = "retouch-generator",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub retouch_generators: Vec<RetouchGenerator>,
    /// Destinations an export's files are sent to (a web gallery, an
    /// upload), from `api = 4`.
    #[serde(
        default,
        rename = "export-destination",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub export_destinations: Vec<ExportDestination>,
    /// Pixel-processing filters (GPU WGSL + CPU WASM), from `api = 5`.
    #[serde(default, rename = "filter", skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<Filter>,
    /// RAW converters: the program turns a camera file's sensor data into
    /// the demosaiced linear camera image the renderer starts from, from
    /// `api = 7`.
    #[serde(
        default,
        rename = "raw-converter",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub raw_converters: Vec<RawConverter>,
}

/// The `[extension]` table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Extension {
    /// Reverse-DNS (`dev.jane.analog`), permanent: edits and settings store it.
    /// Official extensions use `rawmakase.*`.
    #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9-]*(\.[a-z0-9][a-z0-9-]*)+$"))]
    pub id: String,
    /// The name shown in Preferences.
    pub name: String,
    /// The extension's version, semver.
    #[schemars(with = "String")]
    pub version: semver::Version,
    /// The RAWmakase versions it supports, as a semver range (`>=0.6, <0.7`);
    /// refused outside them.
    #[schemars(with = "String")]
    pub rawmakase: semver::VersionReq,
    /// The manifest format it was written for; this version reads [`API`].
    #[schemars(range(min = 1))]
    pub api: u32,
    /// Who wrote it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    /// Its license, an SPDX expression.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Its source repository, `https://github.com/<owner>/<repo>` for updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// One or two sentences for its page in Preferences.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// A PNG in the package, relative to its root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// The `[access]` table: what the extension declares it reaches. Shown before
/// installing and when an update asks for more; not enforced, since an
/// extension runs with the user's permissions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Access {
    /// Whether it uses the network.
    #[serde(default)]
    pub network: bool,
    /// Which files it reads and writes.
    #[serde(default)]
    pub files: Files,
    /// Kinds of devices it talks to, for example `midi`, `usb`, `camera`.
    #[serde(default)]
    pub devices: Vec<String>,
}
impl Access {
    /// What `self` asks for that `before` didn't: an update that asks for more
    /// says so before it is installed.
    pub fn more_than(&self, before: &Access) -> Vec<String> {
        let mut more = Vec::new();
        if self.network && !before.network {
            more.push("the network".to_string());
        }
        if self.files == Files::Any && before.files != Files::Any {
            more.push("any file".to_string());
        }
        for device in &self.devices {
            if !before.devices.contains(device) {
                more.push(format!("{device} devices"));
            }
        }
        more
    }
}

/// Which files an extension declares it reaches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Files {
    /// The photos the app hands it.
    #[default]
    Photos,
    /// Any file the user can read.
    Any,
}

/// The `[program]` table.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Program {
    /// The executable, relative to the package's root, with `/` between
    /// folders. On Windows `.exe` is added when the path has no extension.
    pub path: String,
    /// When it starts.
    #[serde(default)]
    pub start: Start,
}

/// When a program starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Start {
    /// At its first request, and stopped after a while with nothing to do.
    #[default]
    OnDemand,
    /// With the app, running until it quits.
    WithApp,
}

/// A `[[setting]]`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    /// Unique among the extension's settings.
    #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9-]*$"))]
    pub id: String,
    /// The label shown beside it; the id without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A line of help under it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    /// How it is edited.
    pub control: SettingControl,
    /// Its value until the user changes it, of the control's type.
    pub default: Value,
    /// A slider's step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    /// A slider's or a number's unit, for example `%`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Shown only while another setting has a value, for example a key only
    /// while the service it is for is chosen. Hidden, it keeps its value.
    #[serde(
        default,
        rename = "visible-when",
        skip_serializing_if = "Option::is_none"
    )]
    pub visible_when: Option<SettingCondition>,
}

/// A `[[setting]]`'s `visible-when`: another of the extension's settings
/// (not a secret, whose value the app never shows) and the value it must
/// have.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SettingCondition {
    /// The other setting's id.
    pub setting: String,
    /// The value it must have, of its control's type.
    pub equals: Value,
}

/// How a setting is edited: a host-drawn control
/// ([`crate::controls::ControlKind`]) without its value, which is the
/// setting's. Written `control = "toggle"` or `control = { slider = [0, 100] }`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum SettingControl {
    /// A number in `[min, max]`.
    Slider([f64; 2]),
    /// A number typed in, in `[min, max]`.
    Number([f64; 2]),
    /// An angle in degrees.
    Angle,
    /// On or off.
    Toggle,
    /// One of a list, as a drop-down.
    Choice(Vec<String>),
    /// One of a short list, as buttons.
    Segmented(Vec<String>),
    /// Text.
    Text,
    /// An sRGB color, `[r, g, b]`, 0 to 1.
    Color,
    /// A file chosen in the system's dialog.
    File,
    /// A folder chosen in the system's dialog.
    Folder,
    /// Text kept secret, such as an API key, from `api = 3`. The app keeps
    /// its value in the system's credential store, never in
    /// `extensions.json`, and never shows it again; the program receives it
    /// as a string, `""` while none is set. Its default is `""`.
    Secret,
}
impl SettingControl {
    /// Whether `value` is one this control holds.
    pub fn accepts(&self, value: &Value) -> bool {
        let in_range = |[min, max]: [f64; 2]| value.as_f64().is_some_and(|v| min <= v && v <= max);
        match self {
            Self::Slider(range) | Self::Number(range) => in_range(*range),
            Self::Angle => value.as_f64().is_some(),
            Self::Toggle => value.is_boolean(),
            Self::Choice(options) | Self::Segmented(options) => value
                .as_str()
                .is_some_and(|v| options.iter().any(|o| o == v)),
            Self::Text | Self::File | Self::Folder | Self::Secret => value.is_string(),
            Self::Color => value.as_array().is_some_and(|c| {
                c.len() == 3
                    && c.iter()
                        .all(|c| c.as_f64().is_some_and(|c| (0.0..=1.0).contains(&c)))
            }),
        }
    }
    /// The options of a choice, as the host-drawn control lists them.
    pub fn choices(&self) -> Vec<Choice> {
        match self {
            Self::Choice(options) | Self::Segmented(options) => options
                .iter()
                .map(|o| Choice {
                    id: o.clone(),
                    title: o.clone(),
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// A `[[command]]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Command {
    /// Unique among the extension's commands; registered as
    /// `<extension>/<id>`.
    #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9-]*$"))]
    pub id: String,
    /// The title in menus, the command palette and Preferences > Shortcuts.
    pub title: String,
    /// The fixed slots it is shown in.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<Place>,
    /// Its default key, in the key map's notation (`Ctrl+Alt+F`); the user's
    /// key map overrides it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// What it acts on; the app refuses it when that isn't there.
    #[serde(default)]
    pub applies_to: AppliesTo,
    /// Viewer input it collects before running.
    #[serde(default)]
    pub input: Input,
}

/// A fixed slot of the app's interface a command may be placed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Place {
    /// The Library's photo menu.
    #[serde(rename = "library.photo-menu")]
    LibraryPhotoMenu,
    /// The Library's toolbar.
    #[serde(rename = "library.toolbar")]
    LibraryToolbar,
    /// The Library's Auto menu.
    #[serde(rename = "library.auto")]
    LibraryAuto,
    /// Develop's Auto menu.
    #[serde(rename = "develop.auto")]
    DevelopAuto,
    /// Develop's tool strip.
    #[serde(rename = "develop.tool-strip")]
    DevelopToolStrip,
    /// File > Import.
    #[serde(rename = "file.import")]
    FileImport,
    /// File > Export.
    #[serde(rename = "file.export")]
    FileExport,
    /// The extension's own menu under Extensions.
    #[serde(rename = "extensions.menu")]
    ExtensionsMenu,
}

/// What a command acts on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AppliesTo {
    /// Nothing in particular.
    #[default]
    None,
    /// The photo open in Develop.
    Photo,
    /// The Library's selection.
    Selection,
}

/// Viewer input a command collects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Input {
    /// None.
    #[default]
    None,
    /// One click.
    Point,
    /// Positive and negative clicks.
    Points,
    /// One dragged box.
    Box,
    /// Clicks and an optional box, refined together.
    Prompt,
    /// A brushed coverage raster.
    Brush,
}

/// A `[[panel]]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    /// Unique among the extension's panels.
    #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9-]*$"))]
    pub id: String,
    /// The panel's title.
    pub title: String,
    /// Where it is shown.
    pub place: PanelPlace,
}

/// Where a panel is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PanelPlace {
    /// Develop's right column.
    Develop,
    /// The Library's right column.
    Library,
    /// A window of the extension's own.
    Window,
    /// The extension's page in Preferences > Extensions.
    Preferences,
    /// The drawer of the tool of the `[[retouch-generator]]` that names it.
    Generator,
}

/// A `[[control-adapter]]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ControlAdapter {
    /// Unique among the extension's adapters; control requests name it as
    /// `<extension>/<id>`.
    #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9-]*$"))]
    pub id: String,
    /// The name shown in Preferences; the id without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Who starts its program.
    #[serde(default)]
    pub launch: Launch,
}

/// Who starts a control adapter's program.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Launch {
    /// The app, as the extension's program (MIDI).
    #[default]
    App,
    /// Something else, such as an AI agent starting an MCP server: the
    /// program isn't supervised by the app and reaches it through the control
    /// socket.
    External,
}

/// A `[[mask-generator]]`: the program turns the photo, and the user's viewer
/// input, into a raster mask's coverage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct MaskGenerator {
    /// Unique among the extension's mask generators.
    #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9-]*$"))]
    pub id: String,
    /// The viewer input it takes, each kind once: `none` (automatic) and
    /// `prompt` (picking in parts with clicks and a box). Other kinds are
    /// refused until a version that collects them for mask generators.
    pub input: Vec<Input>,
    /// What saved masks record as their source, so a mask finds its generator
    /// again to be refined or regenerated: `<extension>/<id>` unless stated.
    /// Only `rawmakase.ai-masks` may state anything else, and only `subject`
    /// or `sky`, the values saved before extensions existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<String>,
    /// The line shown while the user aims with `prompt`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_hint: Option<String>,
    /// What the mask drawer offers to make a new mask with this generator.
    #[serde(default, rename = "tile", skip_serializing_if = "Vec::is_empty")]
    pub tiles: Vec<Tile>,
}
impl MaskGenerator {
    /// The provenance saved masks record: the stated one, or
    /// `<extension>/<id>`.
    pub fn provenance(&self, extension: &str) -> String {
        self.provenance
            .clone()
            .unwrap_or_else(|| format!("{extension}/{}", self.id))
    }
}

/// A `[[retouch-generator]]`: the program turns a region of the photo and
/// the area the user painted in it into new pixels for that area, such as
/// the area with an object removed. The app keeps the result as a retouch
/// patch, which renders without the extension.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct RetouchGenerator {
    /// Unique among the extension's retouch generators; saved patches record
    /// `<extension>/<id>`.
    #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9-]*$"))]
    pub id: String,
    /// Its mode's name in the AI Retouch tool, for example `AI Remove`.
    pub name: String,
    /// Whether it sends the pixels it is given off this computer (to a
    /// hosted model). The app asks the user once before the first request.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub uploads: bool,
    /// The `[[panel]]` (`place = "generator"`) its tool's drawer shows, for
    /// what the program needs to know beyond the area: a mode, a prompt. The
    /// program keeps its values (`panel.changed`); the app commits any still
    /// being typed before it sends a request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel: Option<String>,
    /// Its tool's icon on Develop's rail: an SVG in the package, relative to
    /// its root. Drawn as RAWmakase's own icons are: a 24-unit square outline
    /// in white (or `currentColor`), tinted by the app, which has none of its
    /// own for it.
    pub icon: String,
    /// One line of what it is, which its tool's drawer shows below the tabs
    /// while its tab is chosen, when the extension has more than one
    /// generator: for example that it runs on this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl RetouchGenerator {
    /// What saved patches record as the generator that made them.
    pub fn provenance(&self, extension: &str) -> String {
        format!("{extension}/{}", self.id)
    }
}

/// A `[[mask-generator.tile]]`: a shortcut in the mask drawer that asks its
/// generator for a new mask component.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tile {
    /// The tile's name, for example `Background`.
    pub name: String,
    /// Whether the new component is inverted: Background is an inverted
    /// Subject.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub invert: bool,
}

/// A `[[source]]`: the program reports files as they arrive (a watched
/// folder, a tethered camera), and the app adds them to the open catalog, for
/// each catalog the user turned the source on for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// Unique among the extension's sources.
    #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9-]*$"))]
    pub id: String,
    /// The name shown on the extension's page, for example `Tethered camera`;
    /// the id without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}
impl Source {
    /// The name shown: the stated one, or the id.
    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

/// A `[[raw-converter]]`: the program turns a camera file's sensor data
/// into the demosaiced linear camera image the renderer starts from, in
/// place of the app's own demosaic, for the file extensions it claims
/// (`raw.open` and `raw.strip` in the protocol). The app falls back to its
/// own decode when the converter refuses a file or fails.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct RawConverter {
    /// Unique among the extension's raw converters.
    #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9-]*$"))]
    pub id: String,
    /// The name shown on the extension's page; the id without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The file extensions it takes, lowercase, without the dot
    /// (`["3fr", "fff"]`). A photo whose extension none of an enabled
    /// extension's converters claim decodes as always.
    pub extensions: Vec<String>,
}
impl RawConverter {
    /// The name shown: the stated one, or the id.
    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

/// An `[[export-destination]]`: as an export writes its files, the app
/// sends them to the program (`export.begin`, `export.file`, `export.end`),
/// which sends them on: an upload, a web gallery, a printer. The Export
/// dialog offers it under Send To.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportDestination {
    /// Unique among the extension's export destinations.
    #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9-]*$"))]
    pub id: String,
    /// The name Send To lists and the status line says, for example
    /// `Web Gallery`.
    pub name: String,
    /// The `text` setting that holds the user's own name for it, from
    /// `api = 6`: Send To lists it by that name, and only while there is
    /// one. For a destination the user sets up several times, such as the
    /// accounts of one service; `name` then says which one it is.
    #[serde(
        default,
        rename = "name-setting",
        skip_serializing_if = "Option::is_none"
    )]
    pub name_setting: Option<String>,
    /// What the user chooses for each export, drawn under Send To in the
    /// Export dialog and sent with the files: a `[[setting]]`'s shape, with
    /// the controls `text`, `toggle`, `number`, `choice` and `segmented`.
    #[serde(default, rename = "option", skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Setting>,
}

/// Why a manifest was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid(pub String);
impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Invalid {}

impl Manifest {
    /// Reads and validates a manifest's text.
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        let manifest: Self = toml::from_str(text).map_err(|e| Invalid(e.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// The contributions it declares, as `<table>/<id>`, which `hello` sends.
    pub fn contributions(&self) -> Vec<String> {
        let commands = self.commands.iter().map(|c| format!("command/{}", c.id));
        let panels = self.panels.iter().map(|p| format!("panel/{}", p.id));
        let adapters = self
            .control_adapters
            .iter()
            .map(|a| format!("control-adapter/{}", a.id));
        let generators = self
            .mask_generators
            .iter()
            .map(|g| format!("mask-generator/{}", g.id));
        let sources = self.sources.iter().map(|s| format!("source/{}", s.id));
        let retouch = self
            .retouch_generators
            .iter()
            .map(|g| format!("retouch-generator/{}", g.id));
        let destinations = self
            .export_destinations
            .iter()
            .map(|d| format!("export-destination/{}", d.id));
        let converters = self
            .raw_converters
            .iter()
            .map(|c| format!("raw-converter/{}", c.id));
        commands
            .chain(panels)
            .chain(adapters)
            .chain(generators)
            .chain(sources)
            .chain(retouch)
            .chain(destinations)
            .chain(converters)
            .collect()
    }

    /// Human-readable list of every contribution declared by this manifest, including
    /// in-process `[[filter]]` entries (unlike [`Self::contributions`], which lists only
    /// contributions served by `[program]` over `Hello`).
    pub fn display_contributions(&self) -> Vec<String> {
        let mut list = self.contributions();
        for f in &self.filters {
            let scope = match f.scope {
                FilterScope::Global => "global",
                FilterScope::Mask => "mask",
                FilterScope::Both => "global, mask",
            };
            list.push(format!("filter/{} ({scope})", f.id));
        }
        list
    }

    /// Whether the app's program supervision starts it: a program serving
    /// anything other than externally launched adapters.
    pub fn runs_in_app(&self) -> bool {
        self.program.is_some()
            && (!self.commands.is_empty()
                || !self.panels.is_empty()
                || !self.mask_generators.is_empty()
                || !self.sources.is_empty()
                || !self.retouch_generators.is_empty()
                || !self.export_destinations.is_empty()
                || self
                    .control_adapters
                    .iter()
                    .any(|a| a.launch == Launch::App))
    }

    /// The checks the types can't make: id syntax, unique ids, defaults that
    /// fit their controls, a program for every contribution that needs one,
    /// paths inside the package.
    pub fn validate(&self) -> Result<(), Invalid> {
        let e = &self.extension;
        let fail = |why: String| Err(Invalid(why));
        if !is_extension_id(&e.id) {
            return fail(format!(
                "extension.id {:?} must be reverse-DNS: lowercase letters, digits and hyphens, \
                 in two or more parts separated by dots",
                e.id
            ));
        }
        if e.api > API {
            return fail(format!(
                "extension.api is {}, for a newer RAWmakase (this one reads {API})",
                e.api
            ));
        }
        if e.api == 0 {
            return fail("extension.api starts at 1".into());
        }
        if e.name.trim().is_empty() {
            return fail("extension.name is empty".into());
        }
        if let Some(icon) = &e.icon {
            check_path("extension.icon", icon)?;
        }
        if let Some(program) = &self.program {
            check_path("program.path", &program.path)?;
        }
        let tables = [
            (
                "setting",
                self.settings.iter().map(|s| &s.id).collect::<Vec<_>>(),
            ),
            ("command", self.commands.iter().map(|c| &c.id).collect()),
            ("panel", self.panels.iter().map(|p| &p.id).collect()),
            (
                "control-adapter",
                self.control_adapters.iter().map(|a| &a.id).collect(),
            ),
            (
                "mask-generator",
                self.mask_generators.iter().map(|g| &g.id).collect(),
            ),
            ("source", self.sources.iter().map(|s| &s.id).collect()),
            (
                "retouch-generator",
                self.retouch_generators.iter().map(|g| &g.id).collect(),
            ),
            (
                "export-destination",
                self.export_destinations.iter().map(|d| &d.id).collect(),
            ),
            ("filter", self.filters.iter().map(|f| &f.id).collect()),
            (
                "raw-converter",
                self.raw_converters.iter().map(|c| &c.id).collect(),
            ),
        ];
        for (table, ids) in tables {
            let mut seen = std::collections::BTreeSet::new();
            for id in ids {
                if !is_local_id(id) {
                    return fail(format!(
                        "{table} id {id:?} must be lowercase letters, digits and hyphens"
                    ));
                }
                if !seen.insert(id) {
                    return fail(format!("{table} id {id:?} is used twice"));
                }
            }
        }
        check_settings("", "setting", &self.settings, e.api)?;
        for command in &self.commands {
            if command.title.trim().is_empty() {
                return fail(format!("command {}: its title is empty", command.id));
            }
            if command.key.as_ref().is_some_and(|k| k.trim().is_empty()) {
                return fail(format!("command {}: its key is empty", command.id));
            }
        }
        self.validate_mask_generators()?;
        self.validate_retouch_generators()?;
        let needs_program = !self.commands.is_empty()
            || !self.panels.is_empty()
            || !self.control_adapters.is_empty()
            || !self.mask_generators.is_empty()
            || !self.sources.is_empty()
            || !self.retouch_generators.is_empty()
            || !self.export_destinations.is_empty()
            || !self.raw_converters.is_empty();
        if needs_program && self.program.is_none() {
            return fail(
                "commands, panels, control adapters, mask and retouch generators, sources, export destinations and raw converters need a [program] to run them"
                    .into(),
            );
        }
        self.validate_sources()?;
        self.validate_export_destinations()?;
        self.validate_raw_converters()?;
        crate::filter_manifest::validate_filters(&self.filters, e.api)
    }

    /// The `[[raw-converter]]` rules: the `api` that reads them and the
    /// file extensions they claim, lowercase without the dot, each claimed
    /// once across the extension.
    fn validate_raw_converters(&self) -> Result<(), Invalid> {
        if self.raw_converters.is_empty() {
            return Ok(());
        }
        let api = self.extension.api;
        if api < RAW_CONVERTER_API {
            return Err(Invalid(format!(
                "[[raw-converter]] needs extension.api = {RAW_CONVERTER_API} or later (this one says {api})"
            )));
        }
        let mut claimed = std::collections::BTreeSet::new();
        for converter in &self.raw_converters {
            let fail = |why: String| Err(Invalid(format!("raw-converter {}: {why}", converter.id)));
            if converter.name.as_ref().is_some_and(|n| n.trim().is_empty()) {
                return fail("its name is empty".into());
            }
            if converter.extensions.is_empty() {
                return fail("it claims no file extensions".into());
            }
            for ext in &converter.extensions {
                if ext.is_empty()
                    || !ext
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                {
                    return fail(format!(
                        "extension {ext:?} must be lowercase letters and digits, without the dot"
                    ));
                }
                if !claimed.insert(ext.clone()) {
                    return fail(format!("extension {ext:?} is claimed twice"));
                }
            }
        }
        Ok(())
    }

    /// The `[[export-destination]]` rules: the `api` that reads them and a
    /// name to show. Its program may start on demand, with the app or both.
    fn validate_export_destinations(&self) -> Result<(), Invalid> {
        if self.export_destinations.is_empty() {
            return Ok(());
        }
        let api = self.extension.api;
        if api < EXPORT_DESTINATION_API {
            return Err(Invalid(format!(
                "[[export-destination]] needs extension.api = {EXPORT_DESTINATION_API} or later (this one says {api})"
            )));
        }
        for destination in &self.export_destinations {
            let fail = |why: String| {
                Err(Invalid(format!(
                    "export-destination {}: {why}",
                    destination.id
                )))
            };
            let name = &destination.name;
            if name.trim().is_empty() || name.chars().any(char::is_control) {
                return fail("its name is empty or not one line".into());
            }
            if let Some(id) = &destination.name_setting {
                if api < NAME_SETTING_API {
                    return fail(format!(
                        "name-setting needs extension.api = {NAME_SETTING_API} or later (this one says {api})"
                    ));
                }
                let text = |s: &Setting| s.id == *id && s.control == SettingControl::Text;
                if !self.settings.iter().any(text) {
                    return fail(format!("name-setting {id:?} is no text setting"));
                }
            }
            let mut seen = std::collections::BTreeSet::new();
            for option in &destination.options {
                let id = &option.id;
                if !is_local_id(id) {
                    return fail(format!(
                        "option id {id:?} must be lowercase letters, digits and hyphens"
                    ));
                }
                if !seen.insert(id) {
                    return fail(format!("option id {id:?} is used twice"));
                }
                if !matches!(
                    option.control,
                    SettingControl::Text
                        | SettingControl::Toggle
                        | SettingControl::Number(_)
                        | SettingControl::Choice(_)
                        | SettingControl::Segmented(_)
                ) {
                    return fail(format!(
                        "option {id}: an option's control is text, toggle, number, choice or segmented"
                    ));
                }
            }
            check_settings(
                &format!("export-destination {}: ", destination.id),
                "option",
                &destination.options,
                api,
            )?;
        }
        Ok(())
    }

    /// The `[[source]]` rules: the `api` that reads them, and a program that
    /// starts with the app, since a source watches for files whether or not
    /// anything else asks the program for something.
    fn validate_sources(&self) -> Result<(), Invalid> {
        if self.sources.is_empty() {
            return Ok(());
        }
        let api = self.extension.api;
        if api < SOURCE_API {
            return Err(Invalid(format!(
                "[[source]] needs extension.api = {SOURCE_API} or later (this one says {api})"
            )));
        }
        if self
            .program
            .as_ref()
            .is_some_and(|p| p.start != Start::WithApp)
        {
            return Err(Invalid(
                "a [[source]] needs program.start = \"with-app\": it watches while the app runs"
                    .into(),
            ));
        }
        for source in &self.sources {
            if source.name.as_ref().is_some_and(|n| n.trim().is_empty()) {
                return Err(Invalid(format!("source {}: its name is empty", source.id)));
            }
        }
        Ok(())
    }

    /// The `[[retouch-generator]]` rules: the `api` that reads them, a name
    /// to show, and a panel of place `generator`, which only a generator
    /// shows.
    fn validate_retouch_generators(&self) -> Result<(), Invalid> {
        let e = &self.extension;
        if self.retouch_generators.is_empty() {
            return Ok(());
        }
        if e.api < RETOUCH_GENERATOR_API {
            return Err(Invalid(format!(
                "[[retouch-generator]] needs extension.api = {RETOUCH_GENERATOR_API} or later (this one says {})",
                e.api
            )));
        }
        for generator in &self.retouch_generators {
            let fail = |why: &str| {
                Err(Invalid(format!(
                    "retouch-generator {}: {why}",
                    generator.id
                )))
            };
            if generator.name.trim().is_empty() {
                return fail("its name is empty");
            }
            check_path("retouch-generator.icon", &generator.icon)?;
            if !generator.icon.ends_with(".svg") {
                return fail(&format!("icon {:?} isn't an .svg file", generator.icon));
            }
            if let Some(panel) = &generator.panel {
                let place = self.panels.iter().find(|p| &p.id == panel).map(|p| p.place);
                if place != Some(PanelPlace::Generator) {
                    return fail(&format!(
                        "panel {panel:?} isn't a [[panel]] with place = \"generator\""
                    ));
                }
            }
        }
        for panel in self
            .panels
            .iter()
            .filter(|p| p.place == PanelPlace::Generator)
        {
            if !self
                .retouch_generators
                .iter()
                .any(|g| g.panel.as_deref() == Some(&panel.id))
            {
                return Err(Invalid(format!(
                    "panel {}: place \"generator\" needs a [[retouch-generator]] that names it",
                    panel.id
                )));
            }
        }
        Ok(())
    }

    /// The `[[mask-generator]]` rules: the `api` that reads them, the input
    /// kinds built so far, and one generator per provenance, so a saved mask
    /// finds exactly one generator.
    fn validate_mask_generators(&self) -> Result<(), Invalid> {
        let e = &self.extension;
        let fail = |why: String| Err(Invalid(why));
        if self.mask_generators.is_empty() {
            return Ok(());
        }
        if e.api < MASK_GENERATOR_API {
            return fail(format!(
                "[[mask-generator]] needs extension.api = {MASK_GENERATOR_API} or later (this one says {})",
                e.api
            ));
        }
        let mut provenances = std::collections::BTreeSet::new();
        for generator in &self.mask_generators {
            let id = &generator.id;
            if generator.input.is_empty() {
                return fail(format!("mask-generator {id}: its input is empty"));
            }
            for (i, input) in generator.input.iter().enumerate() {
                if !matches!(input, Input::None | Input::Prompt) {
                    return fail(format!(
                        "mask-generator {id}: input {input:?} isn't supported yet; use none or prompt"
                    ));
                }
                if generator.input[..i].contains(input) {
                    return fail(format!(
                        "mask-generator {id}: input {input:?} is listed twice"
                    ));
                }
            }
            let own = format!("{}/{id}", e.id);
            let provenance = generator.provenance(&e.id);
            let legacy = LEGACY_PROVENANCE.contains(&provenance.as_str()) && e.id == AI_MASKS;
            if provenance != own && !legacy {
                return fail(format!(
                    "mask-generator {id}: its provenance {provenance:?} must be {own:?}"
                ));
            }
            if !provenances.insert(provenance.clone()) {
                return fail(format!(
                    "mask-generator {id}: provenance {provenance:?} is used twice"
                ));
            }
            if generator
                .prompt_hint
                .as_ref()
                .is_some_and(|h| h.trim().is_empty())
            {
                return fail(format!("mask-generator {id}: its prompt-hint is empty"));
            }
            for tile in &generator.tiles {
                if tile.name.trim().is_empty() {
                    return fail(format!("mask-generator {id}: a tile's name is empty"));
                }
            }
        }
        Ok(())
    }
}

/// The checks of `[[setting]]`s, and of an export destination's options,
/// which take their shape: ranges, options, defaults that fit their controls,
/// steps and `visible-when`. Errors start with `prefix`, then `noun` and the
/// id.
fn check_settings(prefix: &str, noun: &str, settings: &[Setting], api: u32) -> Result<(), Invalid> {
    let fail = |why: String| Err(Invalid(why));
    for setting in settings {
        let id = &setting.id;
        match &setting.control {
            SettingControl::Slider([min, max]) | SettingControl::Number([min, max])
                if !(min.is_finite() && max.is_finite() && min < max) =>
            {
                return fail(format!("{prefix}{noun} {id}: its range is empty"));
            }
            SettingControl::Choice(options) | SettingControl::Segmented(options)
                if options.is_empty() =>
            {
                return fail(format!("{prefix}{noun} {id}: it has no options"));
            }
            SettingControl::Secret if api < RETOUCH_GENERATOR_API => {
                return fail(format!(
                    "{prefix}{noun} {id}: control \"secret\" needs extension.api = {RETOUCH_GENERATOR_API} or later"
                ));
            }
            SettingControl::Secret if setting.default != Value::String(String::new()) => {
                return fail(format!("{prefix}{noun} {id}: a secret's default is \"\""));
            }
            _ => {}
        }
        if !setting.control.accepts(&setting.default) {
            return fail(format!(
                "{prefix}{noun} {id}: its default {} doesn't fit its control",
                setting.default
            ));
        }
        if setting.step.is_some_and(|s| !(s.is_finite() && s > 0.0)) {
            return fail(format!("{prefix}{noun} {id}: its step is not positive"));
        }
        if let Some(when) = &setting.visible_when {
            let other = settings
                .iter()
                .find(|s| s.id == when.setting && s.id != *id);
            match other {
                None => {
                    return fail(format!(
                        "{prefix}{noun} {id}: visible-when names no other {noun} {:?}",
                        when.setting
                    ));
                }
                Some(other) if other.control == SettingControl::Secret => {
                    return fail(format!(
                        "{prefix}{noun} {id}: visible-when can't read secret {:?}",
                        when.setting
                    ));
                }
                Some(other) if !other.control.accepts(&when.equals) => {
                    return fail(format!(
                        "{prefix}{noun} {id}: {} doesn't fit {noun} {:?}",
                        when.equals, when.setting
                    ));
                }
                Some(_) => {}
            }
        }
    }
    Ok(())
}

/// `dev.jane.analog`: two or more parts of lowercase letters, digits and
/// hyphens, each starting with a letter or a digit.
pub fn is_extension_id(id: &str) -> bool {
    id.len() <= 128 && id.split('.').count() >= 2 && id.split('.').all(is_local_id)
}

/// A contribution's id within its extension: lowercase letters, digits and
/// hyphens, starting with a letter or a digit.
pub fn is_local_id(id: &str) -> bool {
    let mut chars = id.chars();
    id.len() <= 64
        && chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A path inside the package: relative, `/` between plain names, no `..`.
fn check_path(key: &str, path: &str) -> Result<(), Invalid> {
    if is_package_path(path) {
        Ok(())
    } else {
        Err(Invalid(format!(
            "{key} {path:?} must be a relative path inside the package, with / between plain names"
        )))
    }
}

/// Whether `path` names a file inside a package: relative, `/` between names,
/// none empty, `.` or `..`, and no backslash, colon or control character, so it
/// means the same on every platform.
///
/// Names Windows would read as something else are refused on every platform,
/// since a package built on Linux installs on Windows too: Win32 strips trailing
/// dots and spaces from a name (`readme.` is `readme`, `.. ` is `..`), and opens
/// a DOS device for a name whose stem is one (`NUL.txt`, `COM1`), whatever the
/// folder.
pub fn is_package_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 512
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.ends_with(['.', ' '])
                && !is_dos_device(part)
                && !part
                    .chars()
                    .any(|c| c == '\\' || c == ':' || c.is_control())
        })
}

/// Whether Windows opens a device for this name: its stem, before the first dot
/// and with trailing spaces removed, is a reserved device name in any case. The
/// digits of `COM` and `LPT` include the superscripts ¹ ² ³, which Windows
/// counts as digits there.
fn is_dos_device(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).trim_end_matches(' ');
    let upper = stem.to_uppercase();
    match upper.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        _ => ["COM", "LPT"].iter().any(|prefix| {
            upper.strip_prefix(prefix).is_some_and(|rest| {
                let mut chars = rest.chars();
                matches!(
                    (chars.next(), chars.next()),
                    (Some('1'..='9' | '¹' | '²' | '³'), None)
                )
            })
        }),
    }
}

/// The manifest's JSON Schema, as committed in
/// `docs/extensions/manifest.schema.json`.
pub fn schema() -> Value {
    serde_json::to_value(schemars::schema_for!(Manifest)).expect("a schema is JSON")
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"
[extension]
id = "dev.jane.analog"
name = "Analog Toolkit"
version = "1.2.0"
rawmakase = ">=0.6, <0.7"
api = 1
authors = ["Jane Doe"]
license = "MIT"
repository = "https://github.com/jane/rawmakase-analog"
description = "Film-stock Auto looks."

[access]
network = false
files = "photos"
devices = []

[program]
path = "bin/analog"
start = "on-demand"

[[setting]]
id = "default-stock"
control = { choice = ["Tri-X", "HP5", "Portra 400"] }
default = "Tri-X"

[[setting]]
id = "strength"
control = { slider = [0, 100] }
default = 50
unit = "%"

[[setting]]
id = "keep"
control = "toggle"
default = true

[[command]]
id = "auto-film-look"
title = "Auto Film Look"
places = ["library.photo-menu", "library.auto", "develop.auto"]
key = "Ctrl+Alt+F"
applies-to = "selection"
input = "none"

[[panel]]
id = "looks"
title = "Film Looks"
place = "develop"

[[control-adapter]]
id = "mcp"
launch = "external"
"#;

    #[test]
    fn the_example_reads_and_round_trips() {
        let manifest = Manifest::parse(EXAMPLE).unwrap();
        assert_eq!(manifest.extension.version, semver::Version::new(1, 2, 0));
        assert!(
            manifest
                .extension
                .rawmakase
                .matches(&semver::Version::new(0, 6, 3))
        );
        assert_eq!(manifest.commands[0].applies_to, AppliesTo::Selection);
        assert_eq!(manifest.control_adapters[0].launch, Launch::External);
        assert_eq!(
            manifest.contributions(),
            [
                "command/auto-film-look",
                "panel/looks",
                "control-adapter/mcp"
            ]
        );
        let written = toml::to_string(&manifest).unwrap();
        assert_eq!(Manifest::parse(&written).unwrap(), manifest);
    }

    fn with(replace: &str, by: &str) -> Result<Manifest, Invalid> {
        assert!(EXAMPLE.contains(replace), "{replace}");
        Manifest::parse(&EXAMPLE.replacen(replace, by, 1))
    }

    #[test]
    fn unknown_keys_and_tables_are_refused() {
        assert!(with("license = \"MIT\"", "licence = \"MIT\"").is_err());
        assert!(with("network = false", "network = false\nusb = true").is_err());
        assert!(with("input = \"none\"", "input = \"none\"\nmenu = \"x\"").is_err());
        // Contributions this version doesn't build yet.
        for table in [
            "[[filter]]\nid = \"grain\"",
            "[[importer]]\nid = \"c1\"",
            "[[presets]]\npath = \"p/\"",
        ] {
            let text = format!("{EXAMPLE}\n{table}\n");
            assert!(Manifest::parse(&text).is_err(), "{table}");
        }
    }

    #[test]
    fn names_ranges_and_defaults_are_checked() {
        let refused = [
            ("id = \"dev.jane.analog\"", "id = \"analog\""),
            ("id = \"dev.jane.analog\"", "id = \"Dev.Jane.Analog\""),
            ("version = \"1.2.0\"", "version = \"1.2\""),
            ("rawmakase = \">=0.6, <0.7\"", "rawmakase = \"sometime\""),
            ("api = 1", "api = 8"),
            ("api = 1", "api = 0"),
            ("path = \"bin/analog\"", "path = \"../analog\""),
            ("path = \"bin/analog\"", "path = \"/usr/bin/analog\""),
            ("path = \"bin/analog\"", "path = \"bin\\\\analog\""),
            ("path = \"bin/analog\"", "path = \"C:analog\""),
            ("default = \"Tri-X\"", "default = \"Velvia\""),
            ("default = 50", "default = 150"),
            ("default = true", "default = 1"),
            (
                "control = { slider = [0, 100] }",
                "control = { slider = [100, 0] }",
            ),
            ("id = \"strength\"", "id = \"default-stock\""),
            ("id = \"auto-film-look\"", "id = \"Auto\""),
            ("\"develop.auto\"]", "\"develop.sidebar\"]"),
            ("place = \"develop\"", "place = \"toolbar\""),
            ("launch = \"external\"", "launch = \"daemon\""),
            ("start = \"on-demand\"", "start = \"always\""),
            ("files = \"photos\"", "files = \"some\""),
            ("title = \"Auto Film Look\"", "title = \" \""),
        ];
        for (replace, by) in refused {
            assert!(with(replace, by).is_err(), "{by}");
        }
        let without_program = EXAMPLE.replace(
            "[program]\npath = \"bin/analog\"\nstart = \"on-demand\"",
            "",
        );
        assert!(Manifest::parse(&without_program).is_err());
    }

    const GENERATORS: &str = r#"
[extension]
id = "rawmakase.ai-masks"
name = "AI Masks"
version = "1.0.0"
rawmakase = ">=0.6"
api = 2

[program]
path = "bin/ai-masks"

[[mask-generator]]
id = "subject"
input = ["none", "prompt"]
provenance = "subject"
prompt-hint = "Click the subject on the photo, or drag a box around it"
[[mask-generator.tile]]
name = "Subject"
[[mask-generator.tile]]
name = "Background"
invert = true

[[mask-generator]]
id = "sky"
input = ["none"]
provenance = "sky"
[[mask-generator.tile]]
name = "Sky"

[[mask-generator]]
id = "people"
input = ["prompt"]
"#;

    fn generators(replace: &str, by: &str) -> Result<Manifest, Invalid> {
        assert!(GENERATORS.contains(replace), "{replace}");
        Manifest::parse(&GENERATORS.replacen(replace, by, 1))
    }

    #[test]
    fn mask_generators_read_with_their_tiles_and_provenance() {
        let manifest = Manifest::parse(GENERATORS).unwrap();
        let [subject, sky, people] = &manifest.mask_generators[..] else {
            panic!("three generators");
        };
        assert_eq!(subject.input, [Input::None, Input::Prompt]);
        assert_eq!(
            subject.tiles,
            [
                Tile {
                    name: "Subject".into(),
                    invert: false
                },
                Tile {
                    name: "Background".into(),
                    invert: true
                }
            ]
        );
        assert_eq!(subject.provenance(AI_MASKS), "subject");
        assert_eq!(sky.provenance(AI_MASKS), "sky");
        assert_eq!(people.provenance(AI_MASKS), "rawmakase.ai-masks/people");
        assert_eq!(
            manifest.contributions(),
            [
                "mask-generator/subject",
                "mask-generator/sky",
                "mask-generator/people"
            ]
        );
        assert!(manifest.runs_in_app());
        let written = toml::to_string(&manifest).unwrap();
        assert_eq!(Manifest::parse(&written).unwrap(), manifest);
    }

    #[test]
    fn mask_generators_need_api_2_and_a_program() {
        let error = generators("api = 2", "api = 1").unwrap_err();
        assert!(error.0.contains("api = 2"), "{error}");
        let without_program = GENERATORS.replace("[program]\npath = \"bin/ai-masks\"", "");
        assert!(Manifest::parse(&without_program).is_err());
    }

    const REMOVER: &str = r#"
[extension]
id = "dev.pch.ai-remove"
name = "AI Remove"
version = "0.1.0"
rawmakase = ">=0.5"
api = 3

[access]
network = true

[program]
path = "bin/ai-remove"

[[setting]]
id = "fal-key"
name = "fal.ai API key"
control = "secret"
default = ""

[[retouch-generator]]
id = "remove"
name = "AI Remove"
icon = "icons/remove.svg"
uploads = true
"#;

    fn remover(replace: &str, by: &str) -> Result<Manifest, Invalid> {
        assert!(REMOVER.contains(replace), "{replace}");
        Manifest::parse(&REMOVER.replacen(replace, by, 1))
    }

    #[test]
    fn retouch_generators_and_secrets_read_from_api_3() {
        let manifest = Manifest::parse(REMOVER).unwrap();
        let [generator] = &manifest.retouch_generators[..] else {
            panic!("one generator");
        };
        assert_eq!(generator.name, "AI Remove");
        assert!(generator.uploads);
        assert_eq!(
            generator.provenance(&manifest.extension.id),
            "dev.pch.ai-remove/remove"
        );
        assert_eq!(manifest.settings[0].control, SettingControl::Secret);
        assert_eq!(manifest.contributions(), ["retouch-generator/remove"]);
        assert!(manifest.runs_in_app());
        let written = toml::to_string(&manifest).unwrap();
        assert_eq!(Manifest::parse(&written).unwrap(), manifest);
        // `uploads` is false unless stated.
        let local = remover("uploads = true\n", "").unwrap();
        assert!(!local.retouch_generators[0].uploads);

        // Both need api = 3, a generator a program and a name, and a secret
        // starts empty.
        let error = remover("api = 3", "api = 2").unwrap_err();
        assert!(error.0.contains("api = 3"), "{error}");
        let only_secret = REMOVER.replace("api = 3", "api = 2").replace(
            "[[retouch-generator]]\nid = \"remove\"\nname = \"AI Remove\"\nicon = \"icons/remove.svg\"\nuploads = true\n",
            "",
        );
        let error = Manifest::parse(&only_secret).unwrap_err();
        assert!(error.0.contains("secret"), "{error}");
        assert!(remover("[program]\npath = \"bin/ai-remove\"", "").is_err());
        assert!(remover("name = \"AI Remove\"\nicon", "name = \" \"\nicon").is_err());
        assert!(remover("default = \"\"", "default = \"sk-123\"").is_err());
        assert!(remover("default = \"\"", "default = 1").is_err());
        assert!(remover("uploads = true", "uploads = true\nmodel = \"x\"").is_err());
        assert!(SettingControl::Secret.accepts(&Value::String("k".into())));
        assert!(!SettingControl::Secret.accepts(&Value::Null));
    }

    #[test]
    fn a_setting_may_show_only_while_another_has_a_value() {
        let provider = "[[setting]]\nid = \"provider\"\ncontrol = { segmented = [\"fal.ai\", \"Replicate\"] }\ndefault = \"fal.ai\"\n\n[[setting]]\nid = \"fal-key\"";
        let shown = |when: &str| {
            remover(
                "[[setting]]\nid = \"fal-key\"",
                &provider.replace(
                    "id = \"fal-key\"",
                    &format!("id = \"fal-key\"\nvisible-when = {when}"),
                ),
            )
        };
        let manifest = shown("{ setting = \"provider\", equals = \"fal.ai\" }").unwrap();
        let key = &manifest.settings[1];
        assert_eq!(
            key.visible_when,
            Some(SettingCondition {
                setting: "provider".into(),
                equals: Value::String("fal.ai".into()),
            })
        );
        assert_eq!(manifest.settings[0].visible_when, None);
        let written = toml::to_string(&manifest).unwrap();
        assert_eq!(Manifest::parse(&written).unwrap(), manifest);
        // Another setting of this extension, never itself or a secret, with a
        // value it can hold.
        for broken in [
            "{ setting = \"nope\", equals = \"fal.ai\" }",
            "{ setting = \"fal-key\", equals = \"\" }",
            "{ setting = \"provider\", equals = \"Elsewhere\" }",
            "{ setting = \"provider\", equals = 1 }",
            "{ control = \"provider\", equals = \"fal.ai\" }",
        ] {
            assert!(shown(broken).is_err(), "{broken}");
        }
        let on_a_secret = REMOVER.replace(
            "[retouch-generator]]",
            "[setting]]\nid = \"other\"\ncontrol = \"text\"\ndefault = \"\"\nvisible-when = { setting = \"fal-key\", equals = \"\" }\n\n[[retouch-generator]]",
        );
        assert!(Manifest::parse(&on_a_secret).is_err());
    }

    #[test]
    fn a_retouch_generator_needs_its_own_icon() {
        let manifest = Manifest::parse(REMOVER).unwrap();
        assert_eq!(manifest.retouch_generators[0].icon, "icons/remove.svg");
        let written = toml::to_string(&manifest).unwrap();
        assert_eq!(Manifest::parse(&written).unwrap(), manifest);
        // The app draws none of its own: without one the manifest is refused.
        assert!(remover("icon = \"icons/remove.svg\"\n", "").is_err());
        // An SVG inside the package.
        for broken in [
            "../wand.svg",
            "/wand.svg",
            "icons/wand.png",
            "icons\\wand.svg",
            "",
        ] {
            let icon = format!("icon = {broken:?}\n");
            assert!(
                remover("icon = \"icons/remove.svg\"\n", &icon).is_err(),
                "{broken}"
            );
        }
    }

    #[test]
    fn a_retouch_generator_may_describe_itself_under_its_tab() {
        let manifest = Manifest::parse(REMOVER).unwrap();
        assert_eq!(manifest.retouch_generators[0].description, None);
        let described = remover(
            "icon = \"icons/remove.svg\"\n",
            "icon = \"icons/remove.svg\"\ndescription = \"Runs here; nothing is uploaded.\"\n",
        )
        .unwrap();
        assert_eq!(
            described.retouch_generators[0].description.as_deref(),
            Some("Runs here; nothing is uploaded.")
        );
        let written = toml::to_string(&described).unwrap();
        assert_eq!(Manifest::parse(&written).unwrap(), described);
    }

    #[test]
    fn a_retouch_generator_may_show_a_panel_in_its_drawer() {
        let with_panel = |generator_panel: &str, place: &str| {
            remover(
                "uploads = true\n",
                &format!(
                    "uploads = true\n{generator_panel}\n[[panel]]\nid = \"ask\"\ntitle = \"Ask\"\nplace = \"{place}\"\n"
                ),
            )
        };
        let manifest = with_panel("panel = \"ask\"", "generator").unwrap();
        assert_eq!(manifest.retouch_generators[0].panel.as_deref(), Some("ask"));
        assert_eq!(manifest.panels[0].place, PanelPlace::Generator);
        let written = toml::to_string(&manifest).unwrap();
        assert_eq!(Manifest::parse(&written).unwrap(), manifest);
        assert_eq!(
            Manifest::parse(REMOVER).unwrap().retouch_generators[0].panel,
            None
        );
        // Its panel's place is the drawer, and a drawer's panel has a generator.
        assert!(with_panel("panel = \"ask\"", "preferences").is_err());
        assert!(with_panel("panel = \"other\"", "generator").is_err());
        assert!(with_panel("", "generator").is_err());
        // What came before panels is gone.
        assert!(
            remover(
                "uploads = true\n",
                "uploads = true\nprompt = \"optional\"\n"
            )
            .is_err()
        );
    }

    #[test]
    fn a_mask_generator_claims_only_its_own_provenance() {
        // A third party gets <extension>/<id>, stated or not.
        let third = |provenance: &str| {
            let text = GENERATORS
                .replace("id = \"rawmakase.ai-masks\"", "id = \"dev.jane.masks\"")
                .replacen("provenance = \"subject\"\n", "", 1)
                .replacen("provenance = \"sky\"\n", provenance, 1);
            Manifest::parse(&text)
        };
        third("").unwrap();
        third("provenance = \"dev.jane.masks/sky\"\n").unwrap();
        assert!(third("provenance = \"sky\"\n").is_err());
        assert!(third("provenance = \"subject\"\n").is_err());
        assert!(third("provenance = \"dev.jane.masks/other\"\n").is_err());
        // The bundled extension may claim the saved values, and only those.
        assert!(generators("provenance = \"sky\"", "provenance = \"clouds\"").is_err());
        // One generator per provenance.
        let twice = generators("provenance = \"sky\"", "provenance = \"subject\"").unwrap_err();
        assert!(twice.0.contains("used twice"), "{twice}");
        let stated = generators(
            "input = [\"prompt\"]",
            "input = [\"prompt\"]\nprovenance = \"rawmakase.ai-masks/people\"",
        );
        stated.unwrap();
    }

    #[test]
    fn mask_generator_fields_are_checked() {
        let refused = [
            ("input = [\"none\"]", "input = []"),
            ("input = [\"none\"]", "input = [\"box\"]"),
            ("input = [\"none\"]", "input = [\"brush\"]"),
            ("input = [\"none\"]", "input = [\"point\"]"),
            ("input = [\"none\"]", "input = [\"points\"]"),
            ("input = [\"none\"]", "input = [\"none\", \"none\"]"),
            ("input = [\"none\"]", "input = [\"lasso\"]"),
            ("id = \"people\"", "id = \"sky\""),
            ("id = \"people\"", "id = \"People\""),
            ("name = \"Sky\"", "name = \" \""),
            ("name = \"Sky\"", "name = \"Sky\"\ncolor = \"blue\""),
            ("invert = true", "invert = \"yes\""),
            (
                "prompt-hint = \"Click the subject on the photo, or drag a box around it\"",
                "prompt-hint = \" \"",
            ),
            (
                "input = [\"prompt\"]",
                "input = [\"prompt\"]\nmodel = \"sam\"",
            ),
        ];
        for (replace, by) in refused {
            assert!(generators(replace, by).is_err(), "{by}");
        }
        assert!(generators("input = [\"prompt\"]", "").is_err());
    }

    const SOURCES: &str = r#"
[extension]
id = "dev.jane.tether"
name = "Tether"
version = "1.0.0"
rawmakase = ">=0.6"
api = 3

[program]
path = "bin/tether"
start = "with-app"

[[source]]
id = "camera"
name = "Tethered camera"

[[source]]
id = "folder"
"#;

    fn sources(replace: &str, by: &str) -> Result<Manifest, Invalid> {
        assert!(SOURCES.contains(replace), "{replace}");
        Manifest::parse(&SOURCES.replacen(replace, by, 1))
    }

    #[test]
    fn sources_read_and_round_trip() {
        let manifest = Manifest::parse(SOURCES).unwrap();
        let [camera, folder] = &manifest.sources[..] else {
            panic!("two sources");
        };
        assert_eq!(camera.name(), "Tethered camera");
        assert_eq!(folder.name(), "folder");
        assert_eq!(manifest.contributions(), ["source/camera", "source/folder"]);
        assert!(manifest.runs_in_app());
        let written = toml::to_string(&manifest).unwrap();
        assert_eq!(Manifest::parse(&written).unwrap(), manifest);
    }

    #[test]
    fn sources_need_api_3_and_a_program_that_starts_with_the_app() {
        let error = sources("api = 3", "api = 2").unwrap_err();
        assert!(error.0.contains("api = 3"), "{error}");
        let error = sources("start = \"with-app\"", "start = \"on-demand\"").unwrap_err();
        assert!(error.0.contains("with-app"), "{error}");
        // Without `start`, a program starts on demand.
        assert!(sources("start = \"with-app\"", "").is_err());
        let without_program =
            SOURCES.replace("[program]\npath = \"bin/tether\"\nstart = \"with-app\"", "");
        assert!(Manifest::parse(&without_program).is_err());
        for (replace, by) in [
            ("id = \"folder\"", "id = \"camera\""),
            ("id = \"folder\"", "id = \"Folder\""),
            ("name = \"Tethered camera\"", "name = \" \""),
            ("id = \"folder\"", "id = \"folder\"\nwatch = \"/tmp\""),
        ] {
            assert!(sources(replace, by).is_err(), "{by}");
        }
    }

    const DESTINATIONS: &str = r#"
[extension]
id = "dev.jane.gallery"
name = "Gallery"
version = "1.0.0"
rawmakase = ">=0.6"
api = 4

[program]
path = "bin/gallery"
start = "on-demand"

[[export-destination]]
id = "web"
name = "Web Gallery"

[[export-destination.option]]
id = "title"
name = "Title"
help = "Empty: the folder's name"
control = "text"
default = ""

[[export-destination.option]]
id = "layout"
name = "Layout"
control = { segmented = ["Grid", "Rows"] }
default = "Grid"

[[export-destination.option]]
id = "columns"
name = "Columns"
control = { number = [1, 6] }
default = 3
visible-when = { setting = "layout", equals = "Grid" }

[[export-destination]]
id = "print"
name = "Print Lab"
"#;

    fn destinations(replace: &str, by: &str) -> Result<Manifest, Invalid> {
        assert!(DESTINATIONS.contains(replace), "{replace}");
        Manifest::parse(&DESTINATIONS.replacen(replace, by, 1))
    }

    #[test]
    fn export_destinations_read_and_round_trip() {
        let manifest = Manifest::parse(DESTINATIONS).unwrap();
        let [web, print] = &manifest.export_destinations[..] else {
            panic!("two destinations");
        };
        assert_eq!(
            (web.name.as_str(), print.id.as_str()),
            ("Web Gallery", "print")
        );
        let ids: Vec<&str> = web.options.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids, ["title", "layout", "columns"]);
        assert!(print.options.is_empty());
        assert_eq!(
            manifest.contributions(),
            ["export-destination/web", "export-destination/print"]
        );
        assert!(manifest.runs_in_app());
        let written = toml::to_string(&manifest).unwrap();
        assert_eq!(Manifest::parse(&written).unwrap(), manifest);
        // A program that starts with the app serves one too.
        assert!(destinations("start = \"on-demand\"", "start = \"with-app\"").is_ok());
    }

    #[test]
    fn export_destinations_need_api_4_a_program_and_a_name() {
        let error = destinations("api = 4", "api = 3").unwrap_err();
        assert!(error.0.contains("api = 4"), "{error}");
        let without_program = DESTINATIONS.replace(
            "[program]\npath = \"bin/gallery\"\nstart = \"on-demand\"",
            "",
        );
        assert!(Manifest::parse(&without_program).is_err());
        for (replace, by) in [
            ("id = \"print\"", "id = \"web\""),
            ("id = \"print\"", "id = \"Print\""),
            ("name = \"Print Lab\"", "name = \" \""),
            ("name = \"Print Lab\"", "name = \"Print\\nLab\""),
            ("name = \"Print Lab\"\n", ""),
            ("id = \"print\"", "id = \"print\"\nurl = \"https://x\""),
        ] {
            assert!(destinations(replace, by).is_err(), "{by}");
        }
    }

    #[test]
    fn a_name_setting_needs_api_6_and_a_text_setting() {
        let named = |api: &str, control: &str, id: &str| {
            let setting = format!(
                "[[setting]]\nid = \"shop\"\ncontrol = {control}\n\n[[export-destination]]\nid = \"print\""
            );
            let text = DESTINATIONS
                .replace("api = 4", api)
                .replace("[[export-destination]]\nid = \"print\"", &setting)
                .replace(
                    "name = \"Print Lab\"",
                    &format!("name = \"Print Lab\"\nname-setting = \"{id}\""),
                );
            Manifest::parse(&text)
        };
        let text = "\"text\"\ndefault = \"\"";
        let manifest = named("api = 6", text, "shop").unwrap();
        let print = &manifest.export_destinations[1];
        assert_eq!(print.name_setting.as_deref(), Some("shop"));
        let written = toml::to_string(&manifest).unwrap();
        assert_eq!(Manifest::parse(&written).unwrap(), manifest);
        for (api, control, id, why) in [
            ("api = 5", text, "shop", "api = 6"),
            ("api = 6", text, "other", "no text setting"),
            ("api = 6", "\"toggle\"\ndefault = true", "shop", "no text"),
        ] {
            let error = named(api, control, id).unwrap_err();
            assert!(error.0.contains(why), "{error}");
        }
    }

    #[test]
    fn export_destination_options_are_checked_as_settings_are() {
        for (replace, by, why) in [
            ("id = \"layout\"", "id = \"title\"", "used twice"),
            ("id = \"layout\"", "id = \"Layout\"", "lowercase"),
            (
                "control = \"text\"",
                "control = \"secret\"",
                "an option's control",
            ),
            (
                "control = \"text\"",
                "control = \"folder\"",
                "an option's control",
            ),
            (
                "control = \"text\"",
                "control = \"color\"",
                "an option's control",
            ),
            (
                "control = \"text\"",
                "control = \"angle\"",
                "an option's control",
            ),
            (
                "control = { number = [1, 6] }",
                "control = { slider = [1, 6] }",
                "an option's control",
            ),
            ("default = \"Grid\"", "default = \"Masonry\"", "doesn't fit"),
            (
                "control = { number = [1, 6] }",
                "control = { number = [6, 1] }",
                "range",
            ),
            ("equals = \"Grid\"", "equals = \"Wall\"", "doesn't fit"),
            (
                "setting = \"layout\"",
                "setting = \"theme\"",
                "names no other option",
            ),
            (
                "name = \"Title\"",
                "name = \"Title\"\nwidth = 3",
                "unknown field",
            ),
        ] {
            let error = destinations(replace, by).unwrap_err();
            assert!(error.0.contains(why), "{by}: {error}");
        }
        let error = destinations("id = \"layout\"", "id = \"Layout\"").unwrap_err();
        assert!(error.0.starts_with("export-destination web: "), "{error}");
    }

    #[test]
    fn every_place_the_design_names_is_accepted() {
        for place in [
            "library.photo-menu",
            "library.toolbar",
            "library.auto",
            "develop.auto",
            "develop.tool-strip",
            "file.import",
            "file.export",
            "extensions.menu",
        ] {
            let manifest = with("\"develop.auto\"]", &format!("\"{place}\"]")).unwrap();
            assert_eq!(manifest.commands[0].places.len(), 3, "{place}");
        }
    }

    #[test]
    fn more_access_is_listed() {
        let before = Access::default();
        let after = Access {
            network: true,
            files: Files::Any,
            devices: vec!["midi".into()],
        };
        assert_eq!(
            after.more_than(&before),
            ["the network", "any file", "midi devices"]
        );
        assert!(before.more_than(&after).is_empty());
    }

    /// The committed schema is what this crate generates: change the types,
    /// then write it again with `RAWMAKASE_WRITE_SCHEMA=1 cargo test -p
    /// rawmakase-extension-protocol`.
    #[test]
    fn the_committed_schema_is_the_generated_one() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/extensions/manifest.schema.json");
        let generated = serde_json::to_string_pretty(&schema()).unwrap() + "\n";
        if std::env::var_os("RAWMAKASE_WRITE_SCHEMA").is_some() {
            std::fs::write(&path, &generated).unwrap();
        }
        // Compared as JSON, not as text: key order follows serde_json's
        // features, which another crate of the build may change.
        let committed = std::fs::read_to_string(&path).unwrap_or_default();
        let committed: Option<Value> = serde_json::from_str(&committed).ok();
        assert!(
            committed.as_ref() == Some(&schema()),
            "{} is out of date: run RAWMAKASE_WRITE_SCHEMA=1 cargo test -p rawmakase-extension-protocol",
            path.display()
        );
    }

    #[test]
    fn the_schema_refuses_unknown_keys() {
        let schema = schema();
        assert_eq!(schema["additionalProperties"], Value::Bool(false));
        assert!(schema["properties"]["control-adapter"].is_object());
        assert!(schema["properties"]["mask-generator"].is_object());
        assert!(schema["properties"]["source"].is_object());
        assert!(schema["properties"]["retouch-generator"].is_object());
        assert!(schema["properties"]["export-destination"].is_object());
        assert!(schema["properties"]["filter"].is_object());
        assert!(schema["properties"]["raw-converter"].is_object());
    }

    #[test]
    fn filter_manifest_validates_shorthand_multipass_and_limits() {
        let valid_multi = r#"
[extension]
id = "dev.jane.portrait-optics"
name = "Portrait & Optics"
version = "1.0.0"
rawmakase = ">=0.13, <0.14"
api = 5

[[filter]]
id = "film-grain"
name = "Analog Grain"
stage = "finish"
scope = "both"
mask-blend = "auto"
hdr = true
kind = "point"
gpu = "filters/grain.wgsl"
cpu = "filters/grain.wasm"

[[filter.param]]
id = "amount"
name = "Amount"
control = { slider = [0.0, 100.0] }
default = 25.0
step = 1.0
unit = "%"

[[filter.param]]
id = "tone-curve"
name = "Curve"
control = "curve"
default = [[0.0, 0.0], [0.5, 0.6], [1.0, 1.0]]

[[filter]]
id = "even-tone"
name = "Skin Even Tone"
stage = "display"
scope = "mask"
mask-blend = "kernel"
hdr = true
gpu = "filters/even_tone.wgsl"
cpu = "filters/even_tone.wasm"
buffers = ["lab", "blur_h", "blur_v"]

[[filter.pass]]
entry = "to_premul_lab"
kind = "point"
inputs = ["src"]
output = "lab"

[[filter.pass]]
entry = "blur_h"
kind = "horizontal"
reach = 24
scale-div = 2
inputs = ["lab"]
output = "blur_h"

[[filter.pass]]
entry = "blur_v"
kind = "vertical"
reach = 24
scale-div = 2
inputs = ["blur_h"]
output = "blur_v"

[[filter.pass]]
entry = "composite"
kind = "point"
inputs = ["src", "blur_v"]
output = "dst"
"#;
        let m = Manifest::parse(valid_multi).unwrap();
        assert!(m.program.is_none());
        assert_eq!(m.filters.len(), 2);
        assert_eq!(m.filters[0].effective_reach(), (0, 0));
        assert_eq!(m.filters[1].effective_reach(), (50, 50));
        // `contributions()` stays scoped to `[program]` contributions for Hello;
        // `display_contributions()` appends filters for install/update prompts.
        assert!(m.contributions().is_empty());
        assert_eq!(
            m.display_contributions(),
            vec![
                "filter/film-grain (global, mask)".to_string(),
                "filter/even-tone (mask)".to_string(),
            ]
        );

        // api < 5 refused
        assert!(Manifest::parse(&valid_multi.replace("api = 5", "api = 4")).is_err());
        // spatial masked without mask-blend refused
        assert!(Manifest::parse(&valid_multi.replace("mask-blend = \"kernel\"\n", "")).is_err());
        // global with explicit mask-blend refused
        assert!(
            Manifest::parse(&valid_multi.replace("scope = \"both\"", "scope = \"global\""))
                .is_err()
        );
        // effective reach > 280 refused (scale-div=16, reach=17 => 17*16 + 23 = 295 > 280)
        let over_reach = r#"
[extension]
id = "dev.jane.big"
name = "Big"
version = "1.0.0"
rawmakase = ">=0.13"
api = 5

[[filter]]
id = "huge"
name = "Huge"
stage = "display"
gpu = "a.wgsl"
cpu = "a.wasm"
buffers = ["b"]

[[filter.pass]]
entry = "p1"
kind = "horizontal"
reach = 17
scale-div = 16
inputs = ["src"]
output = "b"

[[filter.pass]]
entry = "p2"
kind = "point"
scale-div = 1
inputs = ["b"]
output = "dst"
"#;
        let err = Manifest::parse(over_reach).unwrap_err().to_string();
        assert!(err.contains("upsample margin"), "unexpected error: {err}");
        // scale-div=16, reach=16 => 16*16 + (16 + 8 - 1) = 279 <= 280 (allowed)
        assert!(Manifest::parse(&over_reach.replace("reach = 17", "reach = 16")).is_ok());
    }

    /// The `[[raw-converter]]` rules: the api that reads it, a program to
    /// run it, claimed file extensions in shape and claimed once.
    #[test]
    fn raw_converters_validate() {
        let manifest = |api: &str, body: &str| {
            Manifest::parse(&format!(
                "[extension]\nid = \"dev.jane.engine\"\nname = \"Engine\"\nversion = \"1.0.0\"\nrawmakase = \">=0.15\"\n{api}\nauthors = [\"Jane\"]\nlicense = \"MIT\"\ndescription = \"Converts raws\"\n\n[program]\npath = \"engine\"\n\n{body}"
            ))
        };
        let converter = "[[raw-converter]]\nid = \"engine\"\nextensions = [\"3fr\", \"fff\"]\n";
        let parsed = manifest("api = 7", converter).expect("a valid raw converter parses");
        assert_eq!(parsed.raw_converters.len(), 1);
        assert_eq!(parsed.raw_converters[0].name(), "engine");
        assert!(
            parsed
                .contributions()
                .contains(&"raw-converter/engine".to_string())
        );
        for (api, body, why) in [
            ("api = 6", converter, "api = 7"),
            (
                "api = 7",
                "[[raw-converter]]\nid = \"engine\"\nextensions = []\n",
                "no file extensions",
            ),
            (
                "api = 7",
                "[[raw-converter]]\nid = \"engine\"\nextensions = [\"3FR\"]\n",
                "lowercase",
            ),
            (
                "api = 7",
                "[[raw-converter]]\nid = \"engine\"\nextensions = [\".3fr\"]\n",
                "lowercase",
            ),
            (
                "api = 7",
                "[[raw-converter]]\nid = \"a\"\nextensions = [\"3fr\"]\n\n[[raw-converter]]\nid = \"b\"\nextensions = [\"3fr\"]\n",
                "claimed twice",
            ),
        ] {
            let err = manifest(api, body).expect_err(why);
            assert!(err.to_string().contains(why), "{err} ≠ {why}");
        }
        // A raw converter needs a program.
        let err = Manifest::parse(
            "[extension]\nid = \"dev.jane.engine\"\nname = \"Engine\"\nversion = \"1.0.0\"\nrawmakase = \">=0.15\"\napi = 7\nauthors = [\"Jane\"]\nlicense = \"MIT\"\ndescription = \"Converts raws\"\n\n[[raw-converter]]\nid = \"engine\"\nextensions = [\"3fr\"]\n",
        )
        .expect_err("a converter without a program");
        assert!(err.to_string().contains("need a [program]"), "{err}");
    }
}
