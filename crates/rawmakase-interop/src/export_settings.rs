//! The choices of Lightroom's Export dialog: where the file goes, its name, format,
//! size and metadata. Saved as `export.json` in the data folder, so the next
//! export (and Export with Previous) starts from them.
use crate::color::OutputSpace;
use crate::storage::RasterFormat;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod rename;
mod saved;
mod tokens;
pub use rawmakase_model::model::output_sharpening::{
    CUSTOM_AMOUNT_MAX, CUSTOM_AMOUNT_MIN, CUSTOM_RADIUS_MAX, CUSTOM_RADIUS_MIN,
    CUSTOM_THRESHOLD_MAX, CUSTOM_THRESHOLD_MIN, OutputSharpenParams, OutputSharpening,
    SharpenAmount, SharpenMedia,
};
pub use rename::RenameSettings;
pub use saved::{SavedTemplate, SavedTemplates};
pub use tokens::{
    BUILTIN, Builtin, DatePart, Def, DisplayError, Field, IMPORT_BUILTIN, Menu, Needs, Part, Span,
    TOKENS, Token, TokenTemplate, builtin, by_label, import_menu, menu,
};

/// The Export dialog's choice that takes its text from the photo's
/// copyright, as Lightroom's Simple Copyright Watermark does.
pub const SIMPLE_COPYRIGHT: &str = "<simple-copyright>";

/// The largest Limit File Size To, in K.
pub const SIZE_LIMIT_MAX: u32 = 1_000_000;

/// A photo's own export choices, saved with its edit.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExportOptions {
    pub quality: u8,
    pub max_edge: u32,
    /// A JPEG XL export is lossy at `quality` rather than lossless: the Export
    /// dialog's choice ([`ExportSettings::jxl_lossy`]). Never saved with an edit, so
    /// the catalog's records are unchanged; lossless otherwise.
    #[serde(skip)]
    pub jxl_lossy: bool,
    /// The largest a JPEG export may be, in bytes, metadata included: the Export
    /// dialog's Limit File Size To ([`ExportSettings::limit_size`]), which picks the
    /// highest quality that fits in place of `quality`. Never saved with an edit,
    /// as [`Self::jxl_lossy`] isn't.
    #[serde(skip)]
    pub max_bytes: Option<u64>,
    /// Resolved post-resize output sharpening parameters for SDR exports.
    /// Never saved with an edit or written to XMP.
    #[serde(skip)]
    pub output_sharpening: Option<OutputSharpenParams>,
    /// How an HDR edit renders SDR outputs (plain SDR exports and gain-map bases).
    /// Never saved with an edit or written to XMP.
    #[serde(skip)]
    pub sdr_rendition: rawmakase_model::model::hdr::SdrRenditionMode,
}
impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            quality: 92,
            max_edge: 0,
            jxl_lossy: false,
            max_bytes: None,
            output_sharpening: None,
            sdr_rendition: rawmakase_model::model::hdr::SdrRenditionMode::HdrOff,
        }
    }
}
/// Refuses settings that can't be exported, as
/// [`rawmakase_model::error::Invalid`] saying the formatted message.
macro_rules! refuse {
    ($($message:tt)*) => {
        return Err(rawmakase_model::error::Invalid::new(format!($($message)*)).into())
    };
}
/// [`refuse!`] unless `condition` holds.
macro_rules! require {
    ($condition:expr, $($message:tt)*) => {
        if !$condition {
            refuse!($($message)*);
        }
    };
}

// After the macros, which it uses.
mod fit;
pub use fit::{
    Fit, FitMode, LaterFit, MAX_EDGE, MEGAPIXELS_MAX, MEGAPIXELS_MIN, PERCENT_MAX, PERCENT_MIN,
    ResolutionUnit, SizeUnit,
};

impl ExportOptions {
    /// Whether the options are in range. A failure is
    /// [`rawmakase_model::error::Invalid`].
    pub fn validate(&self) -> Result<()> {
        require!(
            (1..=100).contains(&self.quality),
            "JPEG quality must be 1–100"
        );
        require!(
            self.max_edge <= 30_000,
            "Export edge must not exceed 30000 pixels"
        );
        require!(
            self.max_bytes != Some(0),
            "A file size limit must be above 0 K"
        );
        if let Some(sharpening) = &self.output_sharpening {
            sharpening.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Destination {
    SameFolder,
    /// The default: an export never lands among the originals, where a name can
    /// match another photo's file, unless chosen.
    #[default]
    Desktop,
    Pictures,
    Folder,
}
/// The user's own Desktop and Pictures folders, which those destinations
/// export to, as the caller finds them; without one, that destination has
/// no folder, as a Folder destination has none until one is chosen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserFolders {
    pub desktop: Option<PathBuf>,
    pub pictures: Option<PathBuf>,
}

impl Destination {
    pub const ALL: [Self; 4] = [
        Self::SameFolder,
        Self::Desktop,
        Self::Pictures,
        Self::Folder,
    ];
}
/// What to do when the exported file already exists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Existing {
    #[default]
    Ask,
    Unique,
    Overwrite,
    Skip,
}
impl Existing {
    pub const ALL: [Self; 4] = [Self::Ask, Self::Unique, Self::Overwrite, Self::Skip];
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Format {
    #[default]
    Jpeg,
    Tiff,
    Png,
    /// JPEG XL, lossy or lossless ([`ExportSettings::jxl_lossy`]): 8-bit sRGB, or
    /// an HDR export's 16-bit PQ or HLG.
    Jxl,
}
impl Format {
    /// The formats an export can be written in.
    pub const ALL: [Self; 4] = [Self::Jpeg, Self::Tiff, Self::Png, Self::Jxl];

    pub fn raster(self) -> RasterFormat {
        match self {
            Format::Jpeg => RasterFormat::Jpeg,
            Format::Tiff => RasterFormat::Tiff,
            Format::Png => RasterFormat::Png,
            Format::Jxl => RasterFormat::Jxl,
        }
    }
    /// The extension an export is named with.
    pub fn extension(self) -> &'static str {
        self.raster().extension()
    }
    pub fn mime_type(self) -> &'static str {
        self.raster().mime_type()
    }
    /// The format `path`'s extension names, in any case: .jpg, .jpeg, .jpe,
    /// .tif, .tiff, .png or .jxl.
    pub fn from_path(path: &Path) -> Option<Format> {
        let raster = RasterFormat::of(path)?;
        Self::ALL.into_iter().find(|f| f.raster() == raster)
    }
    /// Whether an export in this format can be in `space`: ProPhoto RGB is written
    /// only as 16-bit TIFF, as 8 bits band in so wide a gamut.
    pub fn supports(self, space: OutputSpace) -> Result<()> {
        if self == Format::Jxl && space != OutputSpace::Srgb {
            refuse!("JPEG XL exports are sRGB, or HDR; choose sRGB, HDR export or another format");
        }
        if space.needs_sixteen_bits() && self != Format::Tiff {
            refuse!(
                "{} exports only as 16-bit TIFF; choose TIFF or another color space",
                space.label()
            );
        }
        Ok(())
    }
    /// Whether an HDR export can be written in this format: TIFF and JPEG XL hold
    /// HDR pixels, and JPEG and JPEG XL a gain map.
    pub fn holds_hdr(self) -> bool {
        matches!(self, Format::Tiff | Format::Jxl | Format::Jpeg)
    }
    /// Refuses an HDR export of `output` that `format` can't hold: a gain map in
    /// anything but JPEG or JPEG XL (or in a gamut other than Rec. 709, its sRGB
    /// base's), HDR pixels in anything but TIFF and JPEG XL, and linear light in
    /// anything but TIFF.
    pub fn check_hdr(format: Format, output: crate::color::hdr_output::HdrOutput) -> Result<()> {
        use crate::color::hdr_output::HdrGamut;
        if output.gain_map {
            require!(
                matches!(format, Format::Jpeg | Format::Jxl),
                "Gain maps are written as JPEG or JPEG XL; choose one, or HDR pixels in TIFF"
            );
            require!(
                output.gamut == HdrGamut::Rec709,
                "A gain map's base is sRGB: choose the Rec. 709 gamut"
            );
            return Ok(());
        }
        require!(
            matches!(format, Format::Tiff | Format::Jxl),
            "HDR pixels are written as TIFF or JPEG XL; choose one, or a gain map for JPEG"
        );
        require!(
            format == Format::Tiff
                || output.transfer != crate::color::hdr_output::HdrTransfer::Linear,
            "Linear HDR is written as 32-bit float TIFF only; choose TIFF, PQ or HLG"
        );
        Ok(())
    }
    /// Every extension an export can have, as a sentence lists them:
    /// ".jpg, .jpeg, .jpe, .tif, .tiff, .png or .jxl".
    pub fn extensions_listed() -> String {
        let extensions: Vec<String> = Self::ALL
            .into_iter()
            .flat_map(|f| f.raster().extensions())
            .map(|e| format!(".{e}"))
            .collect();
        match extensions.split_last() {
            Some((last, [])) => last.clone(),
            Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
            None => String::new(),
        }
    }
}

/// Lightroom's Rename To templates that RAWmakase can fill, and the
/// "Filename - text" renaming of earlier releases.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Naming {
    #[default]
    Filename,
    /// "DSC0001-text": earlier releases' Rename To, kept for settings saved
    /// with it.
    FilenameText,
    FilenameSequence,
    CustomName,
    CustomNameSequence,
    /// "Text (1 of 3)".
    CustomNameOf,
    /// "20260504-DSC0001", from the capture date.
    DateFilename,
}
impl Naming {
    pub const ALL: [Self; 7] = [
        Self::Filename,
        Self::FilenameSequence,
        Self::FilenameText,
        Self::CustomName,
        Self::CustomNameSequence,
        Self::CustomNameOf,
        Self::DateFilename,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Filename => "Filename",
            Self::FilenameText => "Filename - Custom Text",
            Self::FilenameSequence => "Filename - Sequence",
            Self::CustomName => "Custom Name",
            Self::CustomNameSequence => "Custom Name - Sequence",
            Self::CustomNameOf => "Custom Name (x of y)",
            Self::DateFilename => "Date - Filename",
        }
    }
    pub fn uses_text(self) -> bool {
        matches!(
            self,
            Self::FilenameText | Self::CustomName | Self::CustomNameSequence | Self::CustomNameOf
        )
    }
    pub fn uses_sequence(self) -> bool {
        matches!(
            self,
            Self::FilenameSequence | Self::CustomNameSequence | Self::CustomNameOf
        )
    }
    /// The template as Lightroom's tokens, which the Filename Template
    /// Editor starts from.
    pub fn tokens(self) -> &'static str {
        match self {
            Self::Filename => "{{image_name}}",
            Self::FilenameText => "{{image_name}}-{{custom_token}}",
            Self::FilenameSequence => "{{image_name}}-{{naming_sequenceNumber_1Digit}}",
            Self::CustomName => "{{custom_token}}",
            Self::CustomNameSequence => "{{custom_token}}-{{naming_sequenceNumber_1Digit}}",
            Self::CustomNameOf => {
                "{{custom_token}} ({{naming_sequenceNumber_1Digit}} of {{naming_sequenceTotal_1Digit}})"
            }
            Self::DateFilename => "{{date_YYYYMMDD}}-{{image_name}}",
        }
    }
    /// The preset whose tokens `tokens` are, if any.
    pub fn from_tokens(tokens: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|n| n.tokens() == tokens)
    }
}

/// A camera's make and model for file names, once read from its file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CameraNames {
    /// Not read (yet, or the reading failed).
    #[default]
    NotRead,
    /// Read: the maker as RAWmakase spells it, and the model as the file
    /// writes it; `None` when the file has none.
    Read {
        make: Option<String>,
        model: Option<String>,
    },
}

/// What a photo's name can be made from, taken once for each export: the
/// Example and the files named all come from one reading. Text left empty
/// is unknown or unset.
///
/// Title, caption, copyright and creator are `None` while the catalog has
/// none of its own for the photo: the file's own then names it, once read
/// (`Some("")` is one cleared, or set empty, which the file never fills).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NameFields {
    /// Its capture time as the catalog keeps it ("2026-05-04 10:21:33.000")
    /// or EXIF writes it.
    pub captured: Option<String>,
    /// A virtual copy's name.
    pub copy_name: String,
    /// The name its file had when it entered the catalog (its master's for
    /// a virtual copy), with its extension; `None` when the catalog doesn't
    /// know it, and the Original filename token then gives the current name.
    pub original_name: Option<String>,
    /// The number of the Import Photos run naming it (Lightroom's Import #),
    /// which only that run gives.
    pub import_number: Option<u32>,
    /// The Shoot Name typed in Import Photos, which only that run gives.
    pub shoot_name: Option<String>,
    /// Lens, exposure, focal length, ISO and dimensions; its camera is not
    /// used, see `camera`.
    pub info: crate::metadata::PhotoInfo,
    pub title: Option<String>,
    pub caption: Option<String>,
    pub copyright: Option<String>,
    /// Its creators, ", " between them, as Lightroom names them.
    pub creator: Option<String>,
    /// Its first creator (Lightroom's Artist), kept as `creator` is.
    pub artist: Option<String>,
    /// Its keywords' names, by name, ", " between them, as Lightroom names
    /// them.
    pub keywords: String,
    /// `keywords` without those people are named by, as the catalog knows them,
    /// which Remove Person Info names files by as it leaves them out of the file;
    /// `None` where no catalog says (all are kept).
    pub keywords_without_people: Option<String>,
    pub rating: i32,
    pub label: String,
    pub camera: CameraNames,
    /// The system's decimal separator, where Lightroom writes it.
    pub decimal: Decimal,
    /// What only its file says, once read.
    pub facts: FileFacts,
}

/// What file names take from a photo's file alone, the catalog keeping none
/// of it; each `None` when the file doesn't say (or wasn't read).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileFacts {
    /// The software that wrote it (EXIF Software).
    pub software: Option<String>,
    /// Its focal length in 35 mm film (EXIF FocalLengthIn35mmFilm).
    pub focal_35mm: Option<u32>,
    /// Its IPTC headline and place names (XMP).
    pub headline: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub country: Option<String>,
    pub sublocation: Option<String>,
}

/// The decimal separator of the user's region, which Lightroom writes in an
/// Exposure's aperture ("f - 5,0" in Poland); other numbers in names keep
/// `.`, as Lightroom's do. Taken once with a scope's fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decimal(pub char);
impl Default for Decimal {
    fn default() -> Self {
        Decimal('.')
    }
}
impl NameFields {
    /// Nothing known.
    pub const NONE: NameFields = NameFields {
        captured: None,
        copy_name: String::new(),
        original_name: None,
        import_number: None,
        shoot_name: None,
        info: crate::metadata::PhotoInfo {
            camera: None,
            lens: None,
            focal: None,
            aperture: None,
            exposure: None,
            iso: None,
            dimensions: None,
        },
        title: None,
        caption: None,
        copyright: None,
        creator: None,
        artist: None,
        keywords: String::new(),
        keywords_without_people: None,
        rating: 0,
        label: String::new(),
        camera: CameraNames::NotRead,
        decimal: Decimal('.'),
        facts: FileFacts {
            software: None,
            focal_35mm: None,
            headline: None,
            city: None,
            state: None,
            country: None,
            sublocation: None,
        },
    };
    /// Whether a title, caption, copyright or creator is the file's own,
    /// which the catalog doesn't have.
    pub fn lacks_descriptive(&self) -> bool {
        [&self.title, &self.caption, &self.copyright, &self.creator]
            .iter()
            .any(|t| t.is_none())
    }
    /// Only its capture time known.
    pub fn captured(captured: Option<String>) -> Self {
        Self {
            captured,
            ..Self::default()
        }
    }
}
static NO_FIELDS: NameFields = NameFields::NONE;

/// Where a photo stands in its export, for the names that number or date it.
#[derive(Clone, Copy, Debug)]
pub struct NameContext<'a> {
    /// Its place in the export, from 0, in the order the photos were chosen.
    pub index: usize,
    pub total: usize,
    /// What its name can be made from.
    pub fields: &'a NameFields,
}
impl NameContext<'_> {
    /// One photo exported on its own, nothing known about it.
    pub const ONE: NameContext<'static> = NameContext {
        index: 0,
        total: 1,
        fields: &NO_FIELDS,
    };
}

/// A Lightroom naming template, filled: what names a file, before its
/// extension, wherever a file is named (an export, a rename).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NameTemplate {
    pub naming: Naming,
    /// The custom text.
    pub text: String,
    /// Where Sequence starts.
    pub start: u32,
    /// How many digits Sequence has at least, zeros in front ("007").
    pub padding: usize,
    /// A template made in the Filename Template Editor, which names files in
    /// place of `naming`.
    pub tokens: Option<TokenTemplate>,
}
impl NameTemplate {
    /// `source`'s new name without its extension, for its place `at`, and
    /// what it lacks of what the template needs (a capture date…).
    pub fn stem(&self, source: &Path, at: &NameContext) -> (String, Vec<String>) {
        if let Some(tokens) = &self.tokens {
            return tokens.stem(source, at, &self.text, self.start);
        }
        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let text = name_part(&self.text);
        let text = text.as_str();
        // A custom name left empty is the file's own.
        let custom = if text.is_empty() { &*stem } else { text };
        let sequence = format!(
            "{:0width$}",
            self.start as usize + at.index,
            width = self.padding
        );
        let mut note = Vec::new();
        let name = match self.naming {
            Naming::Filename => stem.to_string(),
            Naming::FilenameText if text.is_empty() => stem.to_string(),
            Naming::FilenameText => format!("{stem}-{text}"),
            Naming::FilenameSequence => format!("{stem}-{sequence}"),
            Naming::CustomName => custom.to_string(),
            Naming::CustomNameSequence => format!("{custom}-{sequence}"),
            Naming::CustomNameOf => format!("{custom} ({sequence} of {})", at.total),
            Naming::DateFilename => match at.fields.captured.as_deref().and_then(date) {
                Some(date) => format!("{date}-{stem}"),
                // Never a file's modified date, which would look like a real
                // capture date.
                None => {
                    note.push("no capture date: named undated".into());
                    format!("undated-{stem}")
                }
            },
        };
        // Windows' device names can't be file names, whatever follows a dot.
        let head = name.split('.').next().unwrap_or_default();
        let name = if reserved(head) {
            format!("{head}_{}", &name[head.len()..])
        } else {
            name
        };
        (name, note)
    }
    /// What it needs that a photo's file may have to give.
    pub fn needs(&self) -> Needs {
        match &self.tokens {
            Some(tokens) => tokens.needs(),
            None => Needs {
                captured: self.naming == Naming::DateFilename,
                ..Needs::default()
            },
        }
    }
    /// Whether it has the Custom Text.
    pub fn uses_text(&self) -> bool {
        self.tokens
            .as_ref()
            .map_or(self.naming.uses_text(), TokenTemplate::uses_text)
    }
    /// Whether it numbers photos from Start Number.
    pub fn uses_sequence(&self) -> bool {
        self.tokens
            .as_ref()
            .map_or(self.naming.uses_sequence(), TokenTemplate::uses_sequence)
    }
    /// Whether it takes Import Photos' Shoot Name: none of Lightroom's
    /// presets does.
    pub fn uses_shoot(&self) -> bool {
        self.tokens.as_ref().is_some_and(TokenTemplate::uses_shoot)
    }
}

/// Lightroom's Post-Processing: what happens once an export is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AfterExport {
    #[default]
    Nothing,
    /// The exported files, in the system's file manager.
    Show,
}
impl AfterExport {
    pub const ALL: [Self; 2] = [Self::Nothing, Self::Show];
    pub fn label(self) -> &'static str {
        match self {
            Self::Nothing => "Do Nothing",
            Self::Show if cfg!(target_os = "macos") => "Show in Finder",
            Self::Show if cfg!(windows) => "Show in Explorer",
            Self::Show => "Show in File Manager",
        }
    }
}

/// Lightroom's Metadata "Include" choice, or Custom: the four switches
/// earlier releases had, which settings saved by them become.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Include {
    CopyrightOnly,
    CopyrightAndContact,
    AllExceptCameraAndCameraRaw,
    AllExceptCameraRaw,
    All,
    #[default]
    Custom,
}
impl Include {
    pub const ALL: [Self; 6] = [
        Self::CopyrightOnly,
        Self::CopyrightAndContact,
        Self::AllExceptCameraRaw,
        Self::AllExceptCameraAndCameraRaw,
        Self::All,
        Self::Custom,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::CopyrightOnly => "Copyright Only",
            Self::CopyrightAndContact => "Copyright & Contact Info Only",
            Self::AllExceptCameraAndCameraRaw => "All Except Camera & Camera Raw Info",
            Self::AllExceptCameraRaw => "All Except Camera Raw Info",
            Self::All => "All Metadata",
            Self::Custom => "Custom",
        }
    }
    /// Lightroom always leaves the location out of these.
    pub fn removes_location(self) -> bool {
        matches!(self, Self::CopyrightOnly | Self::CopyrightAndContact)
    }
}

/// What Export's dialog chose. Read and written through serde, it keeps what a
/// later release chose that this one doesn't know ([`ExportSettings::from_value`]),
/// so settings kept in an app's own document survive this release saving them
/// as `export.json` does. The serde form is JSON's: it goes through a
/// [`serde_json::Value`], and a format that refuses a unit for `None` can't
/// hold it.
///
/// `ExportSettings::serialize` and `ExportSettings::deserialize` called by
/// path are the derive's reading and writing of the fields, which the serde
/// traits are built on: they keep a later release's fields but not its
/// format, color space, Rename To or HDR encoding, and a later color space
/// read through them exports as sRGB. Use the traits
/// (`serde_json::from_value`, `serde_json::to_value`) or
/// [`ExportSettings::from_value`] and [`ExportSettings::to_value`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
// The derive describes the fields; the traits below go through the value form,
// which keeps a later release's choices.
#[serde(default, remote = "Self")]
pub struct ExportSettings {
    pub destination: Destination,
    pub folder: Option<PathBuf>,
    pub subfolder: bool,
    pub subfolder_name: String,
    pub existing: Existing,
    /// Settings saved before the naming templates: "Filename - text" when on.
    pub rename: bool,
    pub custom_text: String,
    /// The Rename To template; `None` in settings saved before there was a
    /// choice, which follow `rename`, and for one only a later release knows
    /// (see [`LaterNaming`]).
    #[serde(deserialize_with = "known_or_default")]
    pub naming: Option<Naming>,
    #[serde(skip)]
    pub later_naming: LaterNaming,
    /// The template made in the Filename Template Editor (or one of
    /// RAWmakase's own), which names files while Rename To is still the
    /// preset it was made over; see [`CustomNaming`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_template: Option<CustomNaming>,
    /// Where Sequence starts.
    pub start_number: u32,
    pub uppercase: bool,
    /// JPEG when the saved format is one only a later release knows; see
    /// [`LaterFormat`].
    #[serde(deserialize_with = "known_or_default")]
    pub format: Format,
    #[serde(skip)]
    pub later_format: LaterFormat,
    /// The color space of the pixels and the embedded profile; sRGB in settings
    /// saved before there was a choice, and standing in for one only a later
    /// release knows (see [`LaterColorSpace`]), which is refused rather than
    /// exported as sRGB.
    #[serde(deserialize_with = "known_or_default")]
    pub color_space: OutputSpace,
    #[serde(skip)]
    pub later_color_space: LaterColorSpace,
    /// An HDR export's encoding (docs/hdr.md#hdr-export): the edit's HDR master in
    /// place of its SDR rendition, written as a TIFF. `None`, the default, exports
    /// SDR in `color_space`. Omitted when `None`, so releases that predate it read the
    /// settings. One only a later release knows reads as `None` here and is kept
    /// (see [`LaterHdr`]), refused rather than exported as SDR.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_or_default"
    )]
    pub hdr: Option<crate::color::hdr_output::HdrOutput>,
    #[serde(skip)]
    pub later_hdr: LaterHdr,
    /// How an HDR edit renders SDR outputs (plain SDR exports and gain-map bases).
    /// `None` (default, omitted when saved) follows the application preference
    /// ([`SdrRenditionMode::HdrOff`](rawmakase_model::model::hdr::SdrRenditionMode::HdrOff)
    /// when no preference is applied); `Some(mode)` overrides it for this export or
    /// preset. One only a later release knows reads as `None` here and is kept in
    /// [`LaterSdrRendition`], refused rather than silently exported as HDR-off.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known_or_default"
    )]
    pub sdr_rendition: Option<rawmakase_model::model::hdr::SdrRenditionMode>,
    #[serde(skip)]
    pub later_sdr_rendition: LaterSdrRendition,
    pub quality: u8,
    /// A JPEG XL export is lossy, at `quality`, rather than lossless. New settings
    /// start lossy; settings saved before JPEG XL could be lossy lack it and read as
    /// lossless, as they exported then (the field's own default, not the struct's).
    #[serde(default)]
    pub jxl_lossy: bool,
    /// Lightroom's Limit File Size To, for JPEG: the highest quality whose file,
    /// metadata included, is at most `size_limit` K, in place of `quality`. When even
    /// the lowest quality is larger, the smallest file is exported, with a note, as
    /// Lightroom does. Off in settings saved before there was a choice.
    pub limit_size: bool,
    /// The limit in K of 1000 bytes, so a file never exceeds a limit an upload form
    /// states in either kind of kilobyte.
    pub size_limit: u32,
    /// Image Sizing's Resize to Fit: on, the photo is fit to `fit`.
    pub resize: bool,
    /// Resize to Fit's mode and sizes. Saved as `long_edge`, which every
    /// release reads, and a `fit` object for the rest; see
    /// [`ExportSettings::from_value`].
    #[serde(skip)]
    pub fit: Fit,
    #[serde(skip)]
    pub later_fit: LaterFit,
    /// Resolution, always in pixels per inch, whichever unit it is shown in.
    pub ppi: u32,
    /// The unit Resolution is shown in: per inch by default and in settings
    /// saved before there was a choice, and omitted then.
    #[serde(
        default,
        skip_serializing_if = "is_per_inch",
        deserialize_with = "known_or_default"
    )]
    pub resolution_unit: ResolutionUnit,
    /// Post-resize output sharpening: off by default and in settings saved before
    /// it existed. Omitted when at its default so older releases do not see it;
    /// a choice only a later release knows is kept in [`LaterOutputSharpening`].
    #[serde(
        default,
        skip_serializing_if = "OutputSharpening::is_default",
        deserialize_with = "known_or_default"
    )]
    pub output_sharpening: OutputSharpening,
    #[serde(skip)]
    pub later_output_sharpening: LaterOutputSharpening,
    /// Camera, capture settings, lens and dates (EXIF).
    pub capture: bool,
    pub location: bool,
    /// The edit as Camera Raw settings (XMP).
    pub develop: bool,
    /// Rating, color label, keywords, and the title, caption, creator and
    /// copyright set in RAWmakase (XMP, and EXIF with `capture`).
    pub descriptive: bool,
    /// Which metadata goes in; the four switches above apply to Custom.
    pub include: Include,
    /// Lightroom's Remove Location Info, for the modes other than Custom.
    pub remove_location: bool,
    /// Remove Person Info, named as Lightroom names its option: people's keywords are
    /// left out, in every mode. On by default and in settings saved before there was
    /// a choice: RAWmakase's choice, for privacy.
    pub remove_person: bool,
    /// Lightroom's Watermarking: whether to, and which: a preset's name or
    /// the Simple Copyright Watermark.
    pub watermark: bool,
    pub watermark_name: String,
    /// Lightroom's After Export.
    pub after_export: AfterExport,
    /// Send To: the export destination an extension contributes that the
    /// files are sent to once written, as `<extension>/<destination>`; none
    /// sends them nowhere. Omitted when none, as releases before it saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_to: Option<String>,
    /// The options chosen for each export destination, by
    /// `<extension>/<destination>`, then by option id: only those changed
    /// from their default. Kept for destinations not chosen now, so choosing
    /// one again finds its options.
    #[serde(skip_serializing_if = "SendToOptions::is_empty")]
    pub send_to_options: SendToOptions,
    /// Settings a later release added; see [`LaterFields`].
    #[serde(flatten)]
    pub later_fields: LaterFields,
}
impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            destination: Destination::default(),
            folder: None,
            subfolder: false,
            subfolder_name: "Exported".into(),
            existing: Existing::Ask,
            rename: false,
            custom_text: "edited".into(),
            naming: None,
            later_naming: LaterNaming::default(),
            name_template: None,
            start_number: 1,
            uppercase: false,
            format: Format::Jpeg,
            later_format: LaterFormat::default(),
            color_space: OutputSpace::Srgb,
            later_color_space: LaterColorSpace::default(),
            hdr: None,
            later_hdr: LaterHdr::default(),
            sdr_rendition: None,
            later_sdr_rendition: LaterSdrRendition::default(),
            quality: 92,
            jxl_lossy: true,
            limit_size: false,
            size_limit: 500,
            resize: false,
            fit: Fit::default(),
            later_fit: LaterFit::default(),
            ppi: 240,
            resolution_unit: ResolutionUnit::PerInch,
            output_sharpening: OutputSharpening::default(),
            later_output_sharpening: LaterOutputSharpening::default(),
            capture: true,
            location: true,
            develop: true,
            descriptive: true,
            include: Include::Custom,
            remove_location: false,
            remove_person: true,
            watermark: false,
            watermark_name: SIMPLE_COPYRIGHT.into(),
            after_export: AfterExport::Nothing,
            send_to: None,
            send_to_options: SendToOptions::new(),
            later_fields: LaterFields::default(),
        }
    }
}

impl Serialize for ExportSettings {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_value()
            .map_err(serde::ser::Error::custom)?
            .serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for ExportSettings {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_value(serde_json::Value::deserialize(deserializer)?)
            .map_err(serde::de::Error::custom)
    }
}

/// The saved format when only a later release knows it. JPEG stands in for
/// it here, and it is saved back until a format is chosen, so that release
/// still finds its choice after this one saves the settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaterFormat(Option<serde_json::Value>);

/// The saved color space when only a later release knows it. Kept and saved
/// back until a space is chosen, as [`LaterFormat`] is, but never exported as
/// another: [`ExportSettings::output_space`] refuses it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaterColorSpace(Option<serde_json::Value>);

/// The saved HDR export when only a later release knows its encoding. Kept and
/// saved back until HDR export is chosen here, as [`LaterColorSpace`] is, and never
/// exported as SDR: [`ExportSettings::hdr_output`] refuses it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaterHdr(Option<serde_json::Value>);

/// The saved HDR-to-SDR rendition mode when only a later release knows it. Kept and
/// saved back until a mode is chosen here, and refused by
/// [`ExportSettings::sdr_rendition_mode`] rather than silently exported as HDR-off.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaterSdrRendition(Option<serde_json::Value>);

/// The saved Rename To when only a later release knows it, as
/// [`LaterFormat`] is for the format.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaterNaming(Option<serde_json::Value>);

/// The saved output sharpening when only a later release knows its media,
/// strength, or extra nested fields. Kept and saved back so a later release's
/// choices survive round-trips through this release.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LaterOutputSharpening {
    whole: Option<serde_json::Value>,
    extra: serde_json::Map<String, serde_json::Value>,
}

fn is_per_inch(unit: &ResolutionUnit) -> bool {
    *unit == ResolutionUnit::PerInch
}

/// A custom template in `export.json`: `{"tokens": "{{image_name}}…",
/// "over": "Filename", …}`. Earlier releases don't know it, keep it among
/// their [`LaterFields`] and name files by `naming`, which is never a value
/// they can't read. It names files only while `naming` is still `over`, the
/// preset it was made over: an earlier release that chose another preset
/// has the files named by that. Kept as read, so fields a later release adds
/// inside it are saved back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CustomNaming(serde_json::Value);
impl CustomNaming {
    /// Its tokens, in Lightroom's form.
    pub fn tokens(&self) -> Option<&str> {
        self.0.get("tokens")?.as_str()
    }
    fn over(&self) -> Option<&serde_json::Value> {
        self.0.get("over")
    }
}

/// [`ExportSettings::send_to_options`]: option values by option id, by
/// export destination.
pub type SendToOptions =
    std::collections::BTreeMap<String, std::collections::BTreeMap<String, serde_json::Value>>;

/// The saved settings only a later release knows, as they were read. They
/// mean nothing here and are saved back untouched, so that release still finds
/// them after this one saves the settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LaterFields(serde_json::Map<String, serde_json::Value>);

/// A choice a later release added reads as the default, so an older one
/// keeps the rest of the settings.
fn known_or_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Read<T> {
        Known(T),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Read::deserialize(d)? {
        Read::Known(value) => value,
        Read::Other(_) => T::default(),
    })
}

impl ExportSettings {
    /// The format the user picks, which replaces one from a later release.
    pub fn choose_format(&mut self, format: Format) {
        self.format = format;
        self.later_format = LaterFormat::default();
    }
    /// The HDR export the user picks (`None` for SDR), which replaces one from a
    /// later release.
    pub fn choose_hdr(&mut self, hdr: Option<crate::color::hdr_output::HdrOutput>) {
        self.hdr = hdr;
        self.later_hdr = LaterHdr::default();
    }
    /// The HDR-to-SDR rendition override the user picks (`None` to follow the
    /// application preference), which replaces one from a later release.
    pub fn choose_sdr_rendition(
        &mut self,
        mode: Option<rawmakase_model::model::hdr::SdrRenditionMode>,
    ) {
        self.sdr_rendition = mode;
        self.later_sdr_rendition = LaterSdrRendition::default();
    }
    /// The saved SDR rendition mode only a later release knows, as saved.
    pub fn later_sdr_rendition(&self) -> Option<&serde_json::Value> {
        self.later_sdr_rendition.0.as_ref()
    }
    /// The HDR-to-SDR rendition mode these settings export with (`HdrOff` when
    /// `sdr_rendition` is `None`). Refuses a choice from a later release.
    pub fn sdr_rendition_mode(&self) -> Result<rawmakase_model::model::hdr::SdrRenditionMode> {
        if let LaterSdrRendition(Some(later)) = &self.later_sdr_rendition {
            refuse!(
                "The SDR rendition mode {later} is from a later version of RAWmakase; choose another in the Export dialog"
            );
        }
        Ok(self.sdr_rendition.unwrap_or_default())
    }
    /// Clears any preserved future-release output sharpening value once the user
    /// edits output sharpening in this release, while keeping any unknown nested
    /// fields intact.
    pub fn clear_later_output_sharpening(&mut self) {
        self.later_output_sharpening.whole = None;
    }
    /// The color space the user picks, which replaces one from a later release.
    pub fn choose_color_space(&mut self, space: OutputSpace) {
        self.color_space = space;
        self.later_color_space = LaterColorSpace::default();
    }
    /// The saved color space only a later release knows, as saved.
    pub fn later_color_space(&self) -> Option<&serde_json::Value> {
        self.later_color_space.0.as_ref()
    }
    /// The color space to export in, checked with the format before anything
    /// renders: refused when only a later release knows it, and for ProPhoto RGB in
    /// a format other than TIFF. Every export checks its settings with this.
    pub fn output_space(&self) -> Result<OutputSpace> {
        if let Some(later) = self.later_color_space() {
            refuse!(
                "The color space {later} is from a later version of RAWmakase; choose another in the Export dialog"
            );
        }
        self.format.supports(self.color_space)?;
        Ok(self.color_space)
    }
    /// The Rename To preset the user picks, which replaces a custom template
    /// and a choice from a later release.
    pub fn choose_naming(&mut self, naming: Naming) {
        self.naming = Some(naming);
        self.later_naming = LaterNaming::default();
        self.name_template = None;
    }
    /// The template the user makes or picks, in Lightroom's form: a preset's
    /// own tokens choose that preset, any other names files over the preset
    /// chosen now. What a later release added to the template it replaces is
    /// kept.
    pub fn choose_tokens(&mut self, tokens: &str) {
        if let Some(naming) = Naming::from_tokens(tokens) {
            return self.choose_naming(naming);
        }
        let naming = self.naming();
        self.naming = Some(naming);
        self.later_naming = LaterNaming::default();
        let mut template = match self.name_template.take() {
            Some(CustomNaming(serde_json::Value::Object(map))) => map,
            _ => serde_json::Map::new(),
        };
        template.insert("tokens".into(), tokens.into());
        template.insert(
            "over".into(),
            serde_json::to_value(naming).unwrap_or_default(),
        );
        self.name_template = Some(CustomNaming(template.into()));
    }
    /// The custom template that names files, in Lightroom's form: `None`
    /// when Rename To's preset does.
    pub fn custom_tokens(&self) -> Option<&str> {
        let template = self.name_template.as_ref()?;
        let over = serde_json::to_value(self.naming()).ok()?;
        (self.later_naming.0.is_none() && template.over() == Some(&over))
            .then(|| template.tokens())
            .flatten()
    }
    /// The settings saved at `path` (the desktop's last export's choices are
    /// its data folder's `export.json`), or `None` when there are none to
    /// read: [`ExportSettings::from_value`] of the file.
    pub fn load_from(path: &Path) -> Option<Self> {
        Self::from_value(serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?).ok()
    }
    /// Saves the settings at `path`, atomically: [`ExportSettings::to_value`].
    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        crate::storage::atomic_json(path, &self.to_value()?)
    }
    /// Settings as saved (`export.json`'s, or a preset's kept in an app's own
    /// document). A choice only a later release knows (a format, a color space,
    /// a Rename To, an HDR encoding, or a field) is kept as it was read, to be
    /// written back by [`ExportSettings::to_value`] until one is chosen here.
    /// Serde reads an `ExportSettings` this way.
    pub fn from_value(saved: serde_json::Value) -> serde_json::Result<Self> {
        let later_format = saved
            .get("format")
            .filter(|format| Format::deserialize(*format).is_err())
            .cloned();
        let later_color_space = saved
            .get("color_space")
            .filter(|space| OutputSpace::deserialize(*space).is_err())
            .cloned();
        let later_naming = saved
            .get("naming")
            .filter(|naming| Option::<Naming>::deserialize(*naming).is_err())
            .cloned();
        let later_hdr = saved
            .get("hdr")
            .filter(|hdr| Option::<crate::color::hdr_output::HdrOutput>::deserialize(*hdr).is_err())
            .cloned();
        let later_sdr_rendition = saved
            .get("sdr_rendition")
            .filter(|mode| {
                Option::<rawmakase_model::model::hdr::SdrRenditionMode>::deserialize(*mode).is_err()
            })
            .cloned();
        let later_output_sharpening = match saved.get("output_sharpening") {
            Some(v) => {
                const KNOWN: [&str; 6] = [
                    "enabled",
                    "media",
                    "amount",
                    "custom_amount",
                    "custom_radius",
                    "custom_threshold",
                ];
                let extra = v
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(k, _)| !KNOWN.contains(&k.as_str()))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                let whole = OutputSharpening::deserialize(v).is_err().then(|| v.clone());
                LaterOutputSharpening { whole, extra }
            }
            None => LaterOutputSharpening::default(),
        };
        let mut saved = saved;
        let (fit, later_fit) = fit::read(&mut saved);
        // The derive's reading of the fields (`remote = "Self"`), not the trait's.
        let mut settings = Self::deserialize(saved)?;
        settings.fit = fit;
        settings.later_fit = later_fit;
        settings.later_hdr = LaterHdr(later_hdr);
        settings.later_sdr_rendition = LaterSdrRendition(later_sdr_rendition);
        settings.later_format = LaterFormat(later_format);
        settings.later_color_space = LaterColorSpace(later_color_space);
        settings.later_naming = LaterNaming(later_naming);
        settings.later_output_sharpening = later_output_sharpening;
        Ok(settings)
    }
    /// The settings as they are saved, a later release's choices written back
    /// where these still stand in for them. Serde writes an `ExportSettings`
    /// this way.
    pub fn to_value(&self) -> serde_json::Result<serde_json::Value> {
        // The derive's writing of the fields (`remote = "Self"`), not the trait's.
        let mut saved = Self::serialize(self, serde_json::value::Serializer)?;
        fit::write(&mut saved, &self.fit, &self.later_fit, self.ppi)?;
        // Still the stand-ins they were read as: the later release's choices.
        if let LaterFormat(Some(later)) = &self.later_format
            && self.format == Format::default()
        {
            saved["format"] = later.clone();
        }
        if let LaterColorSpace(Some(later)) = &self.later_color_space
            && self.color_space == OutputSpace::default()
        {
            saved["color_space"] = later.clone();
        }
        if let LaterNaming(Some(later)) = &self.later_naming
            && self.naming.is_none()
        {
            saved["naming"] = later.clone();
        }
        if let LaterHdr(Some(later)) = &self.later_hdr
            && self.hdr.is_none()
        {
            saved["hdr"] = later.clone();
        }
        if let LaterSdrRendition(Some(later)) = &self.later_sdr_rendition
            && self.sdr_rendition.is_none()
        {
            saved["sdr_rendition"] = later.clone();
        }
        if let Some(later) = &self.later_output_sharpening.whole
            && self.output_sharpening.is_default()
        {
            saved["output_sharpening"] = later.clone();
        } else if !self.later_output_sharpening.extra.is_empty() {
            let mut obj = match saved
                .as_object_mut()
                .and_then(|m| m.remove("output_sharpening"))
            {
                Some(serde_json::Value::Object(map)) => map,
                _ => match serde_json::to_value(self.output_sharpening)? {
                    serde_json::Value::Object(map) => map,
                    _ => serde_json::Map::new(),
                },
            };
            for (k, v) in &self.later_output_sharpening.extra {
                obj.entry(k.clone()).or_insert_with(|| v.clone());
            }
            saved["output_sharpening"] = serde_json::Value::Object(obj);
        }
        Ok(saved)
    }
    /// The chosen folder, before any subfolder; `None` until a specific
    /// folder is picked, or for the Desktop or Pictures without that folder
    /// in `places`.
    pub fn base_folder(&self, source: &Path, places: &UserFolders) -> Option<PathBuf> {
        match self.destination {
            Destination::SameFolder => source.parent().map(Path::to_path_buf),
            Destination::Desktop => places.desktop.clone(),
            Destination::Pictures => places.pictures.clone(),
            Destination::Folder => self.folder.clone(),
        }
    }
    /// The Rename To template: the one chosen, or what earlier releases'
    /// checkbox meant.
    pub fn naming(&self) -> Naming {
        self.naming.unwrap_or(if self.rename {
            Naming::FilenameText
        } else {
            Naming::Filename
        })
    }
    #[cfg(test)]
    pub fn file_name(&self, source: &Path) -> String {
        self.file_name_for(source, &NameContext::ONE).0
    }
    /// The Rename To template as these settings fill it.
    pub fn name_template(&self) -> NameTemplate {
        NameTemplate {
            naming: self.naming(),
            text: self.custom_text.clone(),
            start: self.start_number,
            padding: 0,
            tokens: self.custom_tokens().map(TokenTemplate::parse),
        }
    }
    /// `source`'s exported name, as the template makes it for its place in the
    /// export, and what it lacks of what the template needs (a capture date…).
    pub fn file_name_for(&self, source: &Path, at: &NameContext) -> (String, Vec<String>) {
        // Remove Person Info: people's keywords are left out of the name too.
        let without_people;
        let at = match &at.fields.keywords_without_people {
            Some(kept) if self.remove_person => {
                without_people = NameFields {
                    keywords: kept.clone(),
                    ..at.fields.clone()
                };
                &NameContext {
                    index: at.index,
                    total: at.total,
                    fields: &without_people,
                }
            }
            _ => at,
        };
        let (name, note) = self.name_template().stem(source, at);
        let extension = self.format.extension();
        let name = if self.uppercase {
            format!("{name}.{}", extension.to_uppercase())
        } else {
            format!("{name}.{extension}")
        };
        (name, note)
    }
    /// Where `source` exports to, with the user's folders `places`.
    pub fn target(&self, source: &Path, places: &UserFolders) -> Option<PathBuf> {
        self.target_for(source, &NameContext::ONE, places)
            .map(|(path, _)| path)
    }
    /// Where `source` exports to at its place in the export, and what its name
    /// has to say.
    pub fn target_for(
        &self,
        source: &Path,
        at: &NameContext,
        places: &UserFolders,
    ) -> Option<(PathBuf, Vec<String>)> {
        let folder = self.folder_for(source, places)?;
        let (file, note) = self.file_name_for(source, at);
        Some((folder.join(file), note))
    }
    /// The one folder the files of `sources` export to, its subfolder
    /// included; `None` when they go to several (beside originals in
    /// several folders), with no source, and until a specific folder is
    /// picked.
    pub fn export_folder<'a>(
        &self,
        sources: impl IntoIterator<Item = &'a Path>,
        places: &UserFolders,
    ) -> Option<PathBuf> {
        let mut folders = sources.into_iter().map(|s| self.folder_for(s, places));
        let first = folders.next()??;
        folders.all(|f| f.as_ref() == Some(&first)).then_some(first)
    }
    /// Where `source` exports to, its subfolder included.
    fn folder_for(&self, source: &Path, places: &UserFolders) -> Option<PathBuf> {
        let mut folder = self.base_folder(source, places)?;
        let name = self.subfolder_name.trim();
        if self.subfolder && !name.is_empty() {
            folder.push(name);
        }
        Some(folder)
    }
    /// The HDR encoding these settings export, if any. It is refused in a format that
    /// can't hold it ([`Format::check_hdr`]).
    pub fn hdr_output(&self) -> Result<Option<crate::color::hdr_output::HdrOutput>> {
        if let LaterHdr(Some(later)) = &self.later_hdr {
            refuse!(
                "The HDR export {later} is from a later version of RAWmakase; choose another in the Export dialog"
            );
        }
        if let Some(output) = self.hdr {
            Format::check_hdr(self.format, output)?;
            return Ok(Some(output));
        }
        Ok(None)
    }
    /// What every export checks before anything renders: its encoding
    /// ([`Self::check_encoding`]) and its size ([`Self::check_size`]). A failure,
    /// here and in the checks it makes, is [`rawmakase_model::error::Invalid`].
    pub fn check_output(&self) -> Result<()> {
        self.check_encoding()?;
        self.check_size()
    }
    /// An HDR export's encoding in its format, else the SDR color space in its
    /// format ([`Self::output_space`]). An HDR export never uses the SDR color
    /// space, so that is not checked then.
    pub fn check_encoding(&self) -> Result<()> {
        let hdr = self.hdr_output()?;
        if hdr.is_none() {
            self.output_space()?;
        }
        if hdr.is_none_or(|h| h.gain_map) {
            self.sdr_rendition_mode()?;
        }
        Ok(())
    }
    /// The long edge, in pixels, a photo whose render is `width` × `height`
    /// (cropped, at full size) is exported at, or 0 for its own size: what the
    /// engine's export renders take.
    pub fn max_edge_for(&self, width: u32, height: u32) -> u32 {
        if self.resize {
            self.fit.max_edge(width, height, self.ppi)
        } else {
            0
        }
    }
    /// Like [`Self::max_edge_for`], refusing a derived resize edge above
    /// [`MAX_EDGE`] (such as Short Edge or Percentage on an oversized
    /// panorama) while keeping `0` for original-size output. A failure is
    /// [`rawmakase_model::error::Invalid`].
    pub fn checked_max_edge_for(&self, width: u32, height: u32) -> Result<u32> {
        let edge = self.max_edge_for(width, height);
        require!(
            edge <= MAX_EDGE,
            "Export edge ({edge} pixels) must not exceed {MAX_EDGE} pixels"
        );
        Ok(edge)
    }
    /// The size such a photo is exported at.
    pub fn size_for(&self, width: u32, height: u32) -> (u32, u32) {
        if self.resize {
            self.fit.size(width, height, self.ppi)
        } else {
            (width, height)
        }
    }
    /// Whether Resize to Fit can be exported: its size in range, and a mode
    /// or unit only a later release knows refused rather than exported at a
    /// size that release didn't mean. A failure is
    /// [`rawmakase_model::error::Invalid`].
    pub fn check_size(&self) -> Result<()> {
        if !self.resize {
            return Ok(());
        }
        if self.later_fit.is_later() {
            refuse!(
                "This Resize to Fit is from a later version of RAWmakase; choose another size in the Export dialog"
            );
        }
        self.fit.validate(self.ppi)
    }
    /// Resize to Fit as the user changes it, which replaces one from a later
    /// release.
    pub fn clear_later_fit(&mut self) {
        self.later_fit.whole = None;
    }
    /// The options a render takes. `max_edge` is Long Edge's, the photo's
    /// record as releases before the other modes kept it: an export is sized
    /// by [`Self::max_edge_for`].
    pub fn options(&self) -> ExportOptions {
        ExportOptions {
            quality: self.quality.clamp(1, 100),
            max_edge: if self.resize && self.fit.mode == FitMode::LongEdge {
                self.fit.long_edge_pixels(self.ppi)
            } else {
                0
            },
            jxl_lossy: self.jxl_lossy,
            max_bytes: (self.limit_size && self.format == Format::Jpeg)
                .then(|| u64::from(self.size_limit.clamp(1, SIZE_LIMIT_MAX)) * 1000),
            output_sharpening: if self.hdr.is_some() {
                None
            } else {
                self.output_sharpening.resolve(self.ppi)
            },
            sdr_rendition: self.sdr_rendition.unwrap_or_default(),
        }
    }
    pub fn mime_type(&self) -> &'static str {
        self.format.mime_type()
    }
}

/// `text` as part of one file name, on any system: no folder separators or
/// characters Windows refuses, and no leading dots, so it can't name another
/// folder or a hidden file.
fn name_part(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_control() => '-',
            c => c,
        })
        .collect();
    cleaned
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' '])
        .trim()
        .to_string()
}

/// Whether `name` is one of Windows' device names (CON, NUL, COM1…), in any case.
pub fn reserved(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    matches!(name.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|device| {
            // A digit, or the superscript ¹ ² ³ Windows reserves too.
            name.strip_prefix(device).is_some_and(|n| {
                let mut chars = n.chars();
                matches!(
                    (chars.next(), chars.next()),
                    (Some('0'..='9' | '¹' | '²' | '³'), None)
                )
            })
        })
}

/// "20260504" from a capture time as the catalog keeps it ("2026-05-04
/// 10:21:33") or EXIF writes it ("2026:05:04 10:21:33"); `None` without a whole
/// date.
fn date(captured: &str) -> Option<String> {
    let day = captured.get(..10)?.as_bytes();
    let separated = [4, 7].iter().all(|&i| matches!(day[i], b'-' | b':'));
    let digits: String = [&day[..4], &day[5..7], &day[8..10]]
        .concat()
        .iter()
        .map(|&b| b as char)
        .collect();
    (separated && digits.chars().all(|c| c.is_ascii_digit()) && digits != "00000000")
        .then_some(digits)
}

/// "DSC0001-2.jpg", "DSC0001-3.jpg"… for the first name not taken.
#[cfg(test)]
pub fn unique(path: &Path) -> PathBuf {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    (2..)
        .map(|n| path.with_file_name(format!("{stem}-{n}.{extension}")))
        .find(|p| !p.exists())
        .unwrap_or_else(|| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_desktop_and_pictures_are_the_folders_given() {
        let source = Path::new("/photos/DSC0001.ARW");
        let places = UserFolders {
            desktop: Some("/home/reader/Pulpit".into()),
            pictures: Some("/srv/photos".into()),
        };
        let mut s = ExportSettings::default();
        assert_eq!(
            s.target(source, &places),
            Some(PathBuf::from("/home/reader/Pulpit/DSC0001.jpg"))
        );
        s.destination = Destination::Pictures;
        assert_eq!(
            s.base_folder(source, &places),
            Some(PathBuf::from("/srv/photos"))
        );
        // Without the folder, no folder: never the working one.
        assert_eq!(s.target(source, &UserFolders::default()), None);
        s.destination = Destination::Desktop;
        assert_eq!(s.export_folder([source], &UserFolders::default()), None);
    }
    #[test]
    fn a_first_export_goes_to_the_desktop_and_a_saved_choice_stays() {
        assert_eq!(ExportSettings::default().destination, Destination::Desktop);
        let saved = r#"{"destination":"SameFolder"}"#;
        let read: ExportSettings = serde_json::from_str(saved).unwrap();
        assert_eq!(read.destination, Destination::SameFolder);
    }
    #[test]
    fn target_follows_destination_subfolder_and_naming() {
        let none = UserFolders::default();
        let source = Path::new("/photos/2026/DSC0001.ARW");
        let mut s = ExportSettings {
            destination: Destination::SameFolder,
            ..Default::default()
        };
        assert_eq!(
            s.target(source, &none),
            Some(PathBuf::from("/photos/2026/DSC0001.jpg"))
        );
        s.subfolder = true;
        s.rename = true;
        s.custom_text = "web".into();
        s.format = Format::Tiff;
        s.uppercase = true;
        assert_eq!(
            s.target(source, &none),
            Some(PathBuf::from("/photos/2026/Exported/DSC0001-web.TIF"))
        );
        // Beside originals in one folder, that folder's subfolder; in two,
        // no one folder.
        let other = Path::new("/photos/2025/DSC0002.ARW");
        assert_eq!(
            s.export_folder([source, source], &none),
            Some(PathBuf::from("/photos/2026/Exported"))
        );
        assert_eq!(s.export_folder([source, other], &none), None);
        assert_eq!(s.export_folder([], &none), None);
        s.destination = Destination::Folder;
        assert_eq!(s.target(source, &none), None);
        assert_eq!(s.export_folder([source], &none), None);
        s.folder = Some("/exports".into());
        assert_eq!(
            s.export_folder([source, other], &none),
            Some(PathBuf::from("/exports/Exported"))
        );
    }
    #[test]
    fn a_format_from_a_later_release_keeps_the_other_settings() {
        let saved = r#"{"destination":"Folder","folder":"/exports","format":"Webp","quality":80}"#;
        let read: ExportSettings = serde_json::from_str(saved).unwrap();
        assert_eq!(read.format, Format::Jpeg);
        assert_eq!(read.folder, Some(PathBuf::from("/exports")));
        assert_eq!(read.quality, 80);
        let read: ExportSettings = serde_json::from_str(r#"{"format":"Png"}"#).unwrap();
        assert_eq!(read.format, Format::Png);
    }
    #[test]
    fn a_format_from_a_later_release_is_saved_back_until_another_is_chosen() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("export.json");
        let saved_format = |file: &Path| -> anyhow::Result<serde_json::Value> {
            let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file)?)?;
            Ok(saved["format"].clone())
        };
        std::fs::write(&file, r#"{"format":"Webp","folder":"/x"}"#)?;
        // Exported as JPEG here, and saved again by Export with Previous or a
        // watermark's rename: the later release still finds its choice.
        let mut read = ExportSettings::load_from(&file).unwrap();
        assert_eq!(read.format, Format::Jpeg);
        read.quality = 70;
        read.save_to(&file)?;
        assert_eq!(saved_format(&file)?, "Webp");
        let read = ExportSettings::load_from(&file).unwrap();
        assert_eq!((read.format, read.quality), (Format::Jpeg, 70));
        assert_eq!(read.folder, Some(PathBuf::from("/x")));
        // A format chosen here replaces it, JPEG too.
        let mut png = read;
        png.format = Format::Png;
        png.save_to(&file)?;
        assert_eq!(saved_format(&file)?, "Png");
        std::fs::write(&file, r#"{"format":"Webp"}"#)?;
        let mut jpeg = ExportSettings::load_from(&file).unwrap();
        jpeg.choose_format(Format::Jpeg);
        jpeg.save_to(&file)?;
        assert_eq!(saved_format(&file)?, "Jpeg");
        // The formats known here are saved as they were read.
        for format in Format::ALL {
            let name = serde_json::to_value(format)?;
            std::fs::write(&file, format!(r#"{{"format":{name}}}"#))?;
            ExportSettings::load_from(&file).unwrap().save_to(&file)?;
            assert_eq!(saved_format(&file)?, name);
        }
        Ok(())
    }
    /// JPEG XL exports were lossless before they could be lossy, so settings saved
    /// then still export lossless; new settings start lossy, at the JPEG quality.
    #[test]
    fn jpeg_xl_settings_saved_before_lossy_ones_stay_lossless() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("export.json");
        std::fs::write(&file, r#"{"format":"Jxl","quality":80,"newer_flag":1}"#)?;
        let mut read = ExportSettings::load_from(&file).unwrap();
        assert!(!read.jxl_lossy);
        assert!(!read.options().jxl_lossy);
        assert_eq!(read.options().quality, 80);
        read.save_to(&file)?;
        let written: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
        assert_eq!(written["jxl_lossy"], false);
        assert_eq!(written["newer_flag"], 1);
        read.jxl_lossy = true;
        read.save_to(&file)?;
        let lossy = ExportSettings::load_from(&file).unwrap();
        assert!(lossy.jxl_lossy && lossy.options().jxl_lossy);
        let fresh = ExportSettings::default();
        assert!(fresh.jxl_lossy && fresh.options().jxl_lossy);
        // An edit's own export options (saved in the catalog) never carry it, and read
        // as lossless, as the command line exports.
        let options: ExportOptions = serde_json::from_str(r#"{"quality":80,"max_edge":0}"#)?;
        assert!(!options.jxl_lossy);
        assert_eq!(
            serde_json::to_value(&options)?,
            serde_json::json!({"quality": 80, "max_edge": 0})
        );
        Ok(())
    }
    /// Settings kept inside an app's own document (an iPad app's list of export
    /// presets), read and written through serde as part of it, keep what a later
    /// release chose (its format, color space, Rename To, HDR encoding and fields)
    /// exactly as `export.json` does, and the value form says the same.
    #[test]
    fn settings_in_a_larger_document_keep_a_later_releases_choices() -> anyhow::Result<()> {
        #[derive(Serialize, Deserialize)]
        struct Preset {
            name: String,
            settings: ExportSettings,
        }
        let later = serde_json::json!({
            "format": "Webp",
            "color_space": "FutureSpace",
            "naming": {"Future": 1},
            "hdr": {"Future": 2},
            "sharpen": {"amount": 2},
            "quality": 80,
        });
        let document = serde_json::json!([{"name": "Web", "settings": later}]);
        let presets: Vec<Preset> = serde_json::from_value(document)?;
        let settings = &presets[0].settings;
        assert_eq!((settings.format, settings.quality), (Format::Jpeg, 80));
        assert!(settings.output_space().is_err(), "a later space is refused");
        let written = serde_json::to_value(&presets)?;
        for key in [
            "format",
            "color_space",
            "naming",
            "hdr",
            "sharpen",
            "quality",
        ] {
            assert_eq!(written[0]["settings"][key], later[key], "{key}");
        }
        // The value form is the same rule.
        let read = ExportSettings::from_value(later.clone())?;
        assert_eq!(read, *settings);
        let value = read.to_value()?;
        for key in [
            "format",
            "color_space",
            "naming",
            "hdr",
            "sharpen",
            "quality",
        ] {
            assert_eq!(value[key], later[key], "{key}");
        }
        // The derive's functions, called by path, are the fields alone, as the
        // type's docs warn.
        let bare = ExportSettings::deserialize(later)?;
        assert_eq!(bare.output_space()?, OutputSpace::Srgb);
        assert!(
            <ExportSettings as Deserialize>::deserialize(value)?
                .output_space()
                .is_err()
        );
        Ok(())
    }
    #[test]
    fn settings_a_later_release_added_are_saved_back() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("export.json");
        let saved = |file: &Path| -> anyhow::Result<serde_json::Value> {
            Ok(serde_json::from_str(&std::fs::read_to_string(file)?)?)
        };
        std::fs::write(
            &file,
            r#"{"folder":"/x","quality":80,"sharpen":{"amount":2},"newer_flag":true}"#,
        )?;
        let mut read = ExportSettings::load_from(&file).unwrap();
        assert_eq!(read.folder, Some(PathBuf::from("/x")));
        assert_eq!(read.quality, 80);
        // Saved again by an export here: the later release still finds its
        // settings, and what was changed here is saved.
        read.quality = 70;
        read.save_to(&file)?;
        let written = saved(&file)?;
        assert_eq!(written["sharpen"], serde_json::json!({"amount": 2}));
        assert_eq!(written["newer_flag"], true);
        assert_eq!(written["folder"], "/x");
        assert_eq!(written["quality"], 70);
        assert_eq!(ExportSettings::load_from(&file).unwrap(), read);
        // With a format only that release knows, both are saved back.
        std::fs::write(&file, r#"{"format":"Webp","newer_flag":true}"#)?;
        ExportSettings::load_from(&file).unwrap().save_to(&file)?;
        let written = saved(&file)?;
        assert_eq!(written["format"], "Webp");
        assert_eq!(written["newer_flag"], true);
        Ok(())
    }
    /// Settings saved before the choice export sRGB; each space reads back as saved.
    #[test]
    fn the_color_space_is_srgb_unless_chosen_and_reads_back() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("export.json");
        std::fs::write(&file, r#"{"format":"Tiff","folder":"/x"}"#)?;
        let read = ExportSettings::load_from(&file).unwrap();
        assert_eq!(read.color_space, OutputSpace::Srgb);
        assert_eq!(read.output_space()?, OutputSpace::Srgb);
        for space in OutputSpace::ALL {
            let mut settings = read.clone();
            settings.choose_color_space(space);
            settings.save_to(&file)?;
            let back = ExportSettings::load_from(&file).unwrap();
            assert_eq!(back.output_space()?, space);
            assert_eq!(back, settings);
        }
        Ok(())
    }
    /// ProPhoto RGB is written only as 16-bit TIFF: with JPEG or PNG it is refused,
    /// before anything renders. A JPEG XL is sRGB.
    #[test]
    fn prophoto_needs_tiff_and_the_others_take_any_format() {
        for format in Format::ALL {
            for space in OutputSpace::ALL {
                let mut s = ExportSettings::default();
                s.choose_format(format);
                s.choose_color_space(space);
                let allowed = if format == Format::Jxl {
                    space == OutputSpace::Srgb
                } else {
                    space != OutputSpace::ProPhoto || format == Format::Tiff
                };
                assert_eq!(s.output_space().is_ok(), allowed, "{format:?} {space:?}");
                assert_eq!(format.supports(space).is_ok(), allowed);
            }
        }
        let mut s = ExportSettings::default();
        s.choose_color_space(OutputSpace::ProPhoto);
        let error = s.output_space().unwrap_err().to_string();
        assert!(
            error.contains("ProPhoto RGB") && error.contains("TIFF"),
            "{error}"
        );
    }
    /// An HDR export only a later release knows, or one with a field only it knows,
    /// is kept and saved back and refused, never exported as SDR, until HDR export
    /// is chosen here.
    #[test]
    fn an_hdr_export_from_a_later_release_is_kept_and_refused() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("export.json");
        let saved = |file: &Path| -> anyhow::Result<serde_json::Value> {
            Ok(serde_json::from_str(&std::fs::read_to_string(file)?)?)
        };
        for later in [
            r#"{"gamut":"rec2020","transfer":"future"}"#,
            r#"{"gamut":"rec2020","transfer":"pq","peak":1000}"#,
        ] {
            std::fs::write(&file, format!(r#"{{"format":"Tiff","hdr":{later}}}"#))?;
            let mut read = ExportSettings::load_from(&file).unwrap();
            assert!(read.hdr.is_none());
            let error = read.hdr_output().unwrap_err().to_string();
            assert!(error.contains("later version"), "{error}");
            read.quality = 70;
            read.save_to(&file)?;
            let back: serde_json::Value = serde_json::from_str(later)?;
            assert_eq!(saved(&file)?["hdr"], back);
            read.choose_hdr(None);
            assert!(read.hdr_output()?.is_none());
            read.save_to(&file)?;
            assert!(saved(&file)?.get("hdr").is_none());
        }
        // A null HDR export is none, not a later one.
        std::fs::write(&file, r#"{"format":"Jpeg","hdr":null}"#)?;
        let read = ExportSettings::load_from(&file).unwrap();
        assert_eq!(read.hdr_output()?, None);
        // A gain map only in JPEG, over an sRGB (Rec. 709) base; HDR pixels never in
        // JPEG.
        use crate::color::hdr_output::{HdrGamut, HdrOutput};
        let gain = HdrOutput {
            gamut: HdrGamut::Rec709,
            gain_map: true,
            ..Default::default()
        };
        assert!(Format::check_hdr(Format::Jpeg, gain).is_ok());
        assert!(Format::check_hdr(Format::Tiff, gain).is_err());
        assert!(Format::check_hdr(Format::Jxl, gain).is_ok());
        assert!(
            Format::check_hdr(
                Format::Jpeg,
                HdrOutput {
                    gamut: HdrGamut::Rec2020,
                    ..gain
                }
            )
            .is_err()
        );
        assert!(Format::check_hdr(Format::Jpeg, HdrOutput::default()).is_err());
        // One this release knows round-trips.
        let mut known = ExportSettings::default();
        known.choose_format(Format::Tiff);
        known.choose_hdr(Some(Default::default()));
        known.save_to(&file)?;
        let read = ExportSettings::load_from(&file).unwrap();
        assert_eq!(read.hdr_output()?, Some(Default::default()));
        Ok(())
    }
    /// A space only a later release knows is kept and saved back, as a later
    /// format is, but never exported as another: an export refuses it until a space
    /// is chosen here.
    #[test]
    fn a_color_space_from_a_later_release_is_kept_and_refused() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("export.json");
        let saved = |file: &Path| -> anyhow::Result<serde_json::Value> {
            Ok(serde_json::from_str(&std::fs::read_to_string(file)?)?)
        };
        std::fs::write(&file, r#"{"color_space":"DisplayP3","quality":80}"#)?;
        let mut read = ExportSettings::load_from(&file).unwrap();
        assert_eq!(read.quality, 80);
        assert!(read.later_color_space().is_some());
        let error = read.output_space().unwrap_err().to_string();
        assert!(
            error.contains("DisplayP3") && error.contains("color space"),
            "{error}"
        );
        read.quality = 70;
        read.save_to(&file)?;
        assert_eq!(saved(&file)?["color_space"], "DisplayP3");
        assert_eq!(saved(&file)?["quality"], 70);
        let mut read = ExportSettings::load_from(&file).unwrap();
        assert!(read.output_space().is_err());
        read.choose_color_space(OutputSpace::AdobeRgb);
        assert_eq!(read.output_space()?, OutputSpace::AdobeRgb);
        read.save_to(&file)?;
        assert_eq!(saved(&file)?["color_space"], "AdobeRgb");
        Ok(())
    }
    /// Settings saved before Remove Person Info leave people's keywords out:
    /// RAWmakase's choice, for privacy.
    #[test]
    fn settings_saved_before_remove_person_info() -> anyhow::Result<()> {
        let old: ExportSettings = serde_json::from_str(r#"{"remove_location": true}"#)?;
        assert!(old.remove_person && old.remove_location);
        let off: ExportSettings = serde_json::from_str(r#"{"remove_person": false}"#)?;
        assert!(!off.remove_person);
        Ok(())
    }

    #[test]
    fn settings_this_release_knows_are_saved_as_they_were() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("export.json");
        let mut known = vec![
            "destination",
            "folder",
            "subfolder",
            "subfolder_name",
            "existing",
            "rename",
            "custom_text",
            "naming",
            "start_number",
            "uppercase",
            "format",
            "color_space",
            "quality",
            "jxl_lossy",
            "limit_size",
            "size_limit",
            "resize",
            "long_edge",
            "ppi",
            "capture",
            "location",
            "develop",
            "descriptive",
            "include",
            "remove_location",
            "remove_person",
            "watermark",
            "watermark_name",
            "after_export",
        ];
        known.sort_unstable();
        let keys = |value: &serde_json::Value| -> Vec<String> {
            let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
            keys.sort_unstable();
            keys
        };
        assert_eq!(
            keys(&serde_json::to_value(ExportSettings::default())?),
            known
        );
        std::fs::write(&file, r#"{"quality":80,"folder":"/x"}"#)?;
        ExportSettings::load_from(&file).unwrap().save_to(&file)?;
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
        assert_eq!(keys(&saved), known);
        assert_eq!(
            (saved["quality"].clone(), saved["folder"].clone()),
            (80.into(), "/x".into())
        );
        Ok(())
    }
    #[test]
    fn send_to_is_saved_only_when_chosen_and_read_back() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("export.json");
        let mut settings = ExportSettings::default();
        settings.save_to(&file)?;
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
        assert!(saved.get("send_to").is_none());
        assert!(saved.get("send_to_options").is_none());
        settings.send_to = Some("dev.jane.gallery/web".into());
        settings
            .send_to_options
            .entry("dev.jane.gallery/web".into())
            .or_default()
            .insert("title".into(), "Wedding".into());
        settings.save_to(&file)?;
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file)?)?;
        assert_eq!(
            saved["send_to_options"]["dev.jane.gallery/web"]["title"],
            "Wedding"
        );
        let read = ExportSettings::load_from(&file).unwrap();
        assert_eq!(read.send_to.as_deref(), Some("dev.jane.gallery/web"));
        assert_eq!(read.send_to_options, settings.send_to_options);
        assert!(read.later_fields.0.is_empty());
        Ok(())
    }
    #[test]
    fn every_export_extension_and_mime_type_is_what_it_was() {
        for (name, format) in [
            ("a.jpeg", Format::Jpeg),
            ("a.JPEG", Format::Jpeg),
            ("a.tiff", Format::Tiff),
            ("a.Tiff", Format::Tiff),
            ("a.png", Format::Png),
            ("a.JXL", Format::Jxl),
        ] {
            assert_eq!(Format::from_path(Path::new(name)), Some(format), "{name}");
        }
        // Each format is read back from the extension it is named by.
        for format in Format::ALL {
            let path = PathBuf::from(format!("a.{}", format.extension().to_uppercase()));
            assert_eq!(Format::from_path(&path), Some(format), "{path:?}");
        }
        assert_eq!(Format::from_path(Path::new("a.webp")), None);
        assert_eq!(
            Format::ALL.map(Format::mime_type),
            ["image/jpeg", "image/tiff", "image/png", "image/jxl"]
        );
        assert_eq!(
            Format::extensions_listed(),
            ".jpg, .jpeg, .jpe, .tif, .tiff, .png or .jxl"
        );
    }
    #[test]
    fn rename_templates_name_each_photo_as_lightrooms_do() {
        let source = Path::new("/photos/DSC0001.ARW");
        let mut s = ExportSettings {
            custom_text: "Concert".into(),
            start_number: 7,
            ..Default::default()
        };
        let fields = NameFields::captured(Some("2026-05-04 10:21:33.000".into()));
        let at = NameContext {
            index: 2,
            total: 30,
            fields: &fields,
        };
        let name = |s: &ExportSettings, naming| {
            let s = ExportSettings {
                naming: Some(naming),
                ..s.clone()
            };
            s.file_name_for(source, &at).0
        };
        assert_eq!(name(&s, Naming::Filename), "DSC0001.jpg");
        assert_eq!(name(&s, Naming::FilenameText), "DSC0001-Concert.jpg");
        assert_eq!(name(&s, Naming::FilenameSequence), "DSC0001-9.jpg");
        assert_eq!(name(&s, Naming::CustomName), "Concert.jpg");
        assert_eq!(name(&s, Naming::CustomNameSequence), "Concert-9.jpg");
        assert_eq!(name(&s, Naming::CustomNameOf), "Concert (9 of 30).jpg");
        assert_eq!(name(&s, Naming::DateFilename), "20260504-DSC0001.jpg");
        // EXIF's form of the date too.
        let exif_fields = NameFields::captured(Some("2026:05:04 10:21:33".into()));
        let exif = NameContext {
            fields: &exif_fields,
            ..at
        };
        s.naming = Some(Naming::DateFilename);
        assert_eq!(s.file_name_for(source, &exif).0, "20260504-DSC0001.jpg");
        // No capture date: "undated", said, never the file's modified date.
        let (name, note) = s.file_name_for(source, &NameContext::ONE);
        assert_eq!(name, "undated-DSC0001.jpg");
        assert_eq!(note.len(), 1);
        // Custom text names one file, never another folder.
        s.naming = Some(Naming::CustomName);
        for text in ["/tmp/final", "../final", "a\\b:c"] {
            s.custom_text = text.into();
            let name = s.file_name_for(source, &at).0;
            assert!(
                !name.contains(['/', '\\', ':']) && !name.starts_with('.'),
                "{name}"
            );
        }
        // Windows' device names are not left as they are.
        s.custom_text = "con".into();
        assert_eq!(s.file_name_for(source, &at).0, "con_.jpg");
        s.custom_text = "CON.txt".into();
        assert_eq!(s.file_name_for(source, &at).0, "CON_.txt.jpg");
        s.custom_text = "lpt².txt".into();
        assert_eq!(s.file_name_for(source, &at).0, "lpt²_.txt.jpg");
        // An empty custom name is the file's own.
        s.custom_text = " ".into();
        s.naming = Some(Naming::CustomName);
        assert_eq!(s.file_name_for(source, &at).0, "DSC0001.jpg");
    }
    #[test]
    fn a_template_numbers_from_its_start_with_zeros_in_front() {
        let source = Path::new("/photos/DSC0001.ARW");
        let template = |padding| NameTemplate {
            naming: Naming::CustomNameSequence,
            text: "Concert".into(),
            start: 7,
            padding,
            tokens: None,
        };
        let at = |index| NameContext {
            index,
            total: 200,
            ..NameContext::ONE
        };
        assert_eq!(template(3).stem(source, &at(2)).0, "Concert-009");
        assert_eq!(template(0).stem(source, &at(2)).0, "Concert-9");
        assert_eq!(template(1).stem(source, &at(2)).0, "Concert-9");
        assert_eq!(template(2).stem(source, &at(193)).0, "Concert-200");
        let of = NameTemplate {
            naming: Naming::CustomNameOf,
            ..template(3)
        };
        assert_eq!(of.stem(source, &at(0)).0, "Concert (007 of 200)");
        // An export names its files as before, with no zeros added.
        let s = ExportSettings {
            naming: Some(Naming::CustomNameSequence),
            custom_text: "Concert".into(),
            start_number: 7,
            ..Default::default()
        };
        assert_eq!(s.name_template(), template(0));
    }
    #[test]
    fn settings_saved_before_the_templates_keep_their_names() {
        let renamed: ExportSettings =
            serde_json::from_str(r#"{"rename": true, "custom_text": "web"}"#).unwrap();
        assert_eq!(renamed.naming(), Naming::FilenameText);
        assert_eq!(
            renamed.file_name(Path::new("/p/DSC0001.ARW")),
            "DSC0001-web.jpg"
        );
        let plain: ExportSettings = serde_json::from_str(r#"{"custom_text": "web"}"#).unwrap();
        assert_eq!(plain.naming(), Naming::Filename);
        assert_eq!(plain.start_number, 1);
    }
    #[test]
    fn older_settings_files_keep_the_other_defaults() {
        let old: ExportSettings = serde_json::from_str("{\"quality\": 80}").unwrap();
        assert_eq!(old.quality, 80);
        assert!(old.capture && old.develop);
        // Settings saved before the Include popup keep their switches.
        assert_eq!(old.include, Include::Custom);
    }
    #[test]
    fn unique_names_count_up_from_two() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("a.jpg");
        std::fs::write(&path, b"")?;
        std::fs::write(dir.path().join("a-2.jpg"), b"")?;
        assert_eq!(unique(&path), dir.path().join("a-3.jpg"));
        Ok(())
    }
    #[test]
    fn output_sharpening_defaults_omitted_and_roundtrips() -> anyhow::Result<()> {
        let default = ExportSettings::default();
        let val = default.to_value()?;
        assert!(val.get("output_sharpening").is_none());

        let old: ExportSettings = serde_json::from_str(r#"{"quality": 85}"#)?;
        assert!(!old.output_sharpening.enabled);
        assert_eq!(old.options().output_sharpening, None);

        let custom = ExportSettings {
            output_sharpening: OutputSharpening {
                enabled: true,
                media: SharpenMedia::MattePaper,
                amount: SharpenAmount::High,
                custom_amount: 85.0,
                custom_radius: 0.9,
                custom_threshold: 3.0,
            },
            ..Default::default()
        };
        let encoded = custom.to_value()?;
        let decoded = ExportSettings::from_value(encoded)?;
        assert_eq!(decoded.output_sharpening, custom.output_sharpening);
        assert!(decoded.options().output_sharpening.is_some());
        Ok(())
    }
    #[test]
    fn output_sharpening_disabled_for_hdr_and_never_serialized_in_options() -> anyhow::Result<()> {
        let mut s = ExportSettings::default();
        s.output_sharpening.enabled = true;
        assert!(s.options().output_sharpening.is_some());

        // ExportOptions must never serialize output_sharpening into edit recipes.
        let opts_json = serde_json::to_value(s.options())?;
        assert!(opts_json.get("output_sharpening").is_none());

        // Disabled for both HDR pixels and gain-map exports.
        s.format = Format::Tiff;
        s.hdr = Some(crate::color::hdr_output::HdrOutput::default());
        assert_eq!(s.options().output_sharpening, None);

        s.format = Format::Jpeg;
        s.hdr = Some(crate::color::hdr_output::HdrOutput {
            gain_map: true,
            ..Default::default()
        });
        assert_eq!(s.options().output_sharpening, None);
        Ok(())
    }
    #[test]
    fn later_output_sharpening_is_preserved_until_edited() -> anyhow::Result<()> {
        let future = serde_json::json!({
            "quality": 90,
            "output_sharpening": { "enabled": true, "media": "HolographicPaper", "amount": "Ultra" }
        });
        let mut loaded = ExportSettings::from_value(future.clone())?;
        assert!(loaded.output_sharpening.is_default());
        let saved = loaded.to_value()?;
        assert_eq!(saved["output_sharpening"], future["output_sharpening"]);

        loaded.output_sharpening.enabled = true;
        loaded.clear_later_output_sharpening();
        let saved_after = loaded.to_value()?;
        assert_eq!(saved_after["output_sharpening"]["media"], "Screen");

        // Unknown nested fields inside a recognized output_sharpening object survive round-trips.
        let nested = serde_json::json!({
            "quality": 90,
            "output_sharpening": {
                "enabled": true,
                "media": "Screen",
                "amount": "Standard",
                "future_parameter": 42
            }
        });
        let loaded_nested = ExportSettings::from_value(nested)?;
        assert!(loaded_nested.output_sharpening.enabled);
        let saved_nested = loaded_nested.to_value()?;
        assert_eq!(saved_nested["output_sharpening"]["future_parameter"], 42);
        // Unknown nested fields inside an unrecognized output_sharpening object
        // survive even after the user replaces the unknown medium.
        let future_with_extra = serde_json::json!({
            "quality": 90,
            "output_sharpening": {
                "enabled": true,
                "media": "HolographicPaper",
                "amount": "Ultra",
                "future_parameter": 42
            }
        });
        let mut loaded_future = ExportSettings::from_value(future_with_extra)?;
        loaded_future.output_sharpening.enabled = true;
        loaded_future.clear_later_output_sharpening();
        let saved_future = loaded_future.to_value()?;
        assert_eq!(saved_future["output_sharpening"]["media"], "Screen");
        assert_eq!(saved_future["output_sharpening"]["future_parameter"], 42);
        Ok(())
    }

    #[test]
    fn sdr_rendition_defaults_roundtrips_and_preserves_later() -> anyhow::Result<()> {
        use rawmakase_model::model::hdr::SdrRenditionMode;

        let default = ExportSettings::default();
        assert_eq!(default.sdr_rendition, None);
        assert_eq!(default.sdr_rendition_mode()?, SdrRenditionMode::HdrOff);
        assert!(default.to_value()?.get("sdr_rendition").is_none());

        // ExportOptions must never serialize sdr_rendition into edit recipes.
        let mut custom = ExportSettings::default();
        custom.choose_sdr_rendition(Some(SdrRenditionMode::CameraRaw));
        assert_eq!(custom.options().sdr_rendition, SdrRenditionMode::CameraRaw);
        assert!(
            serde_json::to_value(custom.options())?
                .get("sdr_rendition")
                .is_none()
        );

        let encoded = custom.to_value()?;
        assert_eq!(encoded["sdr_rendition"], "CameraRaw");
        let decoded = ExportSettings::from_value(encoded)?;
        assert_eq!(decoded.sdr_rendition, Some(SdrRenditionMode::CameraRaw));
        assert_eq!(decoded.sdr_rendition_mode()?, SdrRenditionMode::CameraRaw);

        // An unknown future value is preserved on round-trip and refused until replaced.
        let future = serde_json::json!({
            "quality": 90,
            "sdr_rendition": "future-tonemap"
        });
        let mut loaded = ExportSettings::from_value(future.clone())?;
        assert_eq!(loaded.sdr_rendition, None);
        assert_eq!(
            loaded.later_sdr_rendition(),
            Some(&serde_json::json!("future-tonemap"))
        );
        assert!(loaded.sdr_rendition_mode().is_err());
        assert!(loaded.check_output().is_err());
        assert_eq!(loaded.to_value()?["sdr_rendition"], future["sdr_rendition"]);

        // Once the user picks a known option (or Use Preference), the future value clears.
        loaded.choose_sdr_rendition(None);
        assert!(loaded.later_sdr_rendition().is_none());
        assert_eq!(loaded.sdr_rendition_mode()?, SdrRenditionMode::HdrOff);
        assert!(loaded.to_value()?.get("sdr_rendition").is_none());
        Ok(())
    }
}
