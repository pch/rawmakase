//! The commands a client sends, as they travel on the wire.
//!
//! A request is one JSON object: the envelope (`token`, `protocol`,
//! `request_id` and an optional [`Target`](crate::Target)) beside the fields
//! of one [`Request`], named by its `cmd`. [`Request`] reads only its own
//! fields and ignores the rest, as the app always has, so the envelope stays
//! where it is.
//!
//! Values keep their wire types: a parameter or an action is still a name, for
//! the app to resolve. What every client must respect, the ranges and the
//! choices, is checked here, with the messages the app has always given.
use serde::de::{Deserializer, Error, IgnoredAny};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use crate::CurveChannel;

/// The most catalog entries one `photos` request returns.
pub const MAX_PHOTOS: u64 = 500;
/// How many catalog entries `photos` returns when it is not told.
pub const DEFAULT_PHOTOS: u64 = 100;
/// The most parameters one `set_parameters` request may carry.
pub const MAX_PARAMETERS: usize = 128;
/// How far one `turn` moves a parameter at most, either way.
pub const MAX_TICKS: i32 = 1000;
/// The longest edge `export`'s `max_edge` and `preview` accept, in pixels.
pub const MAX_EDGE: u32 = 16384;
/// The smallest JPEG/JPEG XL quality `export` accepts.
pub const MIN_QUALITY: u8 = 1;
/// The largest JPEG/JPEG XL quality `export` accepts.
pub const MAX_QUALITY: u8 = 100;
/// The smallest resolution `export` accepts, in pixels per inch.
pub const MIN_PPI: u32 = 1;
/// The largest resolution `export` accepts, in pixels per inch.
pub const MAX_PPI: u32 = 10_000;
/// The smallest target megapixels `export`'s `fit` accepts.
pub const MEGAPIXELS_MIN: f64 = 0.01;
/// The largest target megapixels `export`'s `fit` accepts.
pub const MEGAPIXELS_MAX: f64 = 900.0;
/// The smallest percentage `export`'s `fit` accepts.
pub const PERCENT_MIN: f64 = 1.0;
/// The largest percentage `export`'s `fit` accepts.
pub const PERCENT_MAX: f64 = 100.0;
/// Minimum custom output sharpening amount (`0` disables sharpening).
pub const CUSTOM_SHARPEN_AMOUNT_MIN: f32 = 0.0;
/// Maximum custom output sharpening amount.
pub const CUSTOM_SHARPEN_AMOUNT_MAX: f32 = 300.0;
/// Default custom output sharpening amount.
pub const CUSTOM_SHARPEN_AMOUNT_DEFAULT: f32 = 60.0;
/// Minimum custom output sharpening radius, in output pixels.
pub const CUSTOM_SHARPEN_RADIUS_MIN: f32 = 0.2;
/// Maximum custom output sharpening radius, in output pixels.
pub const CUSTOM_SHARPEN_RADIUS_MAX: f32 = 3.0;
/// Default custom output sharpening radius, in output pixels.
pub const CUSTOM_SHARPEN_RADIUS_DEFAULT: f32 = 0.6;
/// Minimum custom output sharpening threshold.
pub const CUSTOM_SHARPEN_THRESHOLD_MIN: f32 = 0.0;
/// Maximum custom output sharpening threshold.
pub const CUSTOM_SHARPEN_THRESHOLD_MAX: f32 = 10.0;
/// Default custom output sharpening threshold.
pub const CUSTOM_SHARPEN_THRESHOLD_DEFAULT: f32 = 2.0;
/// The long edge of a `preview` that does not choose one. An `export` that
/// does not is full size.
pub const DEFAULT_PREVIEW_EDGE: u32 = 1600;
/// The long edge of a `measure` that chooses neither `max_edge` nor `full`.
pub const DEFAULT_MEASURE_EDGE: u32 = DEFAULT_PREVIEW_EDGE;
/// The most normalized rectangles one `measure` request may sample.
pub const MAX_MEASURE_REGIONS: usize = 32;
/// The longest optional label a `measure` region accepts, in UTF-8 bytes.
pub const MAX_REGION_LABEL_BYTES: usize = 128;
/// The longest a `wait` waits, in milliseconds: within clients' read timeout.
pub const MAX_WAIT_MS: u64 = 5000;
/// How long a `wait` waits when it is not told, in milliseconds.
pub const DEFAULT_WAIT_MS: u64 = 1000;
/// The largest Profile Amount in displayed percent (`0..=200`).
pub const MAX_PROFILE_AMOUNT: f64 = 200.;
/// Most color-range samples a single color-range component holds.
pub const MAX_COLOR_SAMPLES: usize = 5;
/// Longest custom mask name accepted, in UTF-8 bytes.
pub const MAX_MASK_NAME_BYTES: usize = 256;

/// One command, tagged by `cmd`. Fields marked optional may be left out;
/// those read leniently (`photos`, `presets`, `preset`, `open` and `note`'s
/// `press`) also treat a value of another type as left out, as the app always
/// has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    /// The app's state.
    State,
    /// The protocol version, actions, parameters, ranges and scopes.
    Capabilities,
    /// Catalog photos matching `query`, a page at a time.
    Photos {
        /// Only photos whose file name contains this text, ignoring case; every photo
        /// when left out.
        #[serde(
            default,
            deserialize_with = "lenient",
            skip_serializing_if = "Option::is_none"
        )]
        query: Option<String>,
        /// Entries to skip; none by default.
        #[serde(
            default,
            deserialize_with = "lenient",
            skip_serializing_if = "Option::is_none"
        )]
        offset: Option<u64>,
        /// At most this many entries, from 1 to [`MAX_PHOTOS`] (a value out of
        /// range is brought into it); [`DEFAULT_PHOTOS`] by default.
        #[serde(
            default,
            deserialize_with = "lenient",
            skip_serializing_if = "Option::is_none"
        )]
        limit: Option<u64>,
        /// Only photos captured on this day, month or year: `2026-09-25`,
        /// `2026-09` or `2026`, by the capture time the catalog holds. Every
        /// photo when left out; any other text is refused.
        #[serde(
            default,
            deserialize_with = "captured",
            skip_serializing_if = "Option::is_none"
        )]
        captured: Option<String>,
    },
    /// The collection sets, collections and smart collections, as the
    /// Collections panel shows them.
    Collections,
    /// Makes a collection or a collection set named `name`, at the top or in
    /// set `parent_id`; a collection may be made with `photo_ids` in it.
    CreateCollection {
        /// A collection (the default) or a collection set.
        #[serde(default, deserialize_with = "collection_kind")]
        kind: CollectionKind,
        /// The name, unused among the collections and sets beside it.
        #[serde(deserialize_with = "name")]
        name: String,
        /// The set it goes in, by its id from `collections`; the top when left out.
        #[serde(
            default,
            deserialize_with = "parent_id",
            skip_serializing_if = "Option::is_none"
        )]
        parent_id: Option<i64>,
        /// Catalog photos to put in a new collection; a set takes none.
        #[serde(
            default,
            deserialize_with = "photo_ids",
            skip_serializing_if = "Vec::is_empty"
        )]
        photo_ids: Vec<i64>,
    },
    /// Adds catalog photos to a collection, after its last photo.
    AddToCollection {
        /// The collection's id, from `collections`.
        #[serde(deserialize_with = "collection_id")]
        collection_id: i64,
        /// The photos, by catalog id; at least one.
        #[serde(deserialize_with = "some_photo_ids")]
        photo_ids: Vec<i64>,
    },
    /// Takes photos out of a collection; they stay in the catalog and on disk.
    RemoveFromCollection {
        /// The collection's id, from `collections`.
        #[serde(deserialize_with = "collection_id")]
        collection_id: i64,
        /// The photos, by catalog id; at least one.
        #[serde(deserialize_with = "some_photo_ids")]
        photo_ids: Vec<i64>,
    },
    /// Sets a catalog photo's Title, Caption and Note (kept in the catalog
    /// only, never exported), at least one, as one undoable step. Empty text
    /// clears a field; one left out stays as it is.
    SetPhotoMetadata {
        /// The photo's catalog id, as `photos` lists it.
        #[serde(deserialize_with = "photo_id")]
        photo_id: i64,
        /// The title; empty clears it.
        #[serde(
            default,
            deserialize_with = "title",
            skip_serializing_if = "Option::is_none"
        )]
        title: Option<String>,
        /// The caption; empty clears it.
        #[serde(
            default,
            deserialize_with = "caption",
            skip_serializing_if = "Option::is_none"
        )]
        caption: Option<String>,
        /// The note; empty takes it away.
        #[serde(
            default,
            deserialize_with = "note_text",
            skip_serializing_if = "Option::is_none"
        )]
        note: Option<String>,
    },
    /// The develop presets, of one group or all.
    Presets {
        /// Only the presets of this group, by its name as the Presets panel shows it.
        #[serde(
            default,
            deserialize_with = "lenient",
            skip_serializing_if = "Option::is_none"
        )]
        group: Option<String>,
    },
    /// Applies a develop preset by `id`, or else by `name` within an optional
    /// `group`. One of `id` and `name` is required.
    Preset {
        /// The preset's id, as `presets` lists it.
        #[serde(
            default,
            deserialize_with = "lenient",
            skip_serializing_if = "Option::is_none"
        )]
        id: Option<String>,
        /// The preset's name, when there is no `id`.
        #[serde(
            default,
            deserialize_with = "lenient",
            skip_serializing_if = "Option::is_none"
        )]
        name: Option<String>,
        /// The group `name` is looked for in; every group when left out.
        #[serde(
            default,
            deserialize_with = "lenient",
            skip_serializing_if = "Option::is_none"
        )]
        group: Option<String>,
    },
    /// The camera profiles that fit the open photo in Develop, of one group or all.
    Profiles {
        /// Only the profiles of this group, by its name as the Profile menu shows it.
        #[serde(
            default,
            deserialize_with = "profile_group",
            skip_serializing_if = "Option::is_none"
        )]
        group: Option<String>,
    },
    /// Sets the open photo's camera profile by `id`, or else by `name` within an
    /// optional `group`, as one undo step. Optionally sets Profile Amount
    /// (`0..=200` percent) in the same step for a profile that supports Amount,
    /// or adjusts the current profile's amount when `id` and `name` are left out.
    Profile {
        /// The profile's id, as `profiles` lists it.
        #[serde(
            default,
            deserialize_with = "profile_id",
            skip_serializing_if = "Option::is_none"
        )]
        id: Option<String>,
        /// The profile's name, when there is no `id`.
        #[serde(
            default,
            deserialize_with = "profile_name",
            skip_serializing_if = "Option::is_none"
        )]
        name: Option<String>,
        /// The group `name` is looked for in; every group when left out.
        #[serde(
            default,
            deserialize_with = "profile_group",
            skip_serializing_if = "Option::is_none"
        )]
        group: Option<String>,
        /// Optional Profile Amount in displayed percent (`0..=200`).
        #[serde(
            default,
            deserialize_with = "profile_amount",
            skip_serializing_if = "Option::is_none"
        )]
        amount: Option<f64>,
    },
    /// Sets a tone curve's points.
    Curve {
        /// Which curve: the composite one or a color channel's.
        #[serde(deserialize_with = "channel")]
        channel: CurveChannel,
        /// Normalized `[input, output]` pairs; see [`crate::curve`].
        #[serde(deserialize_with = "points")]
        points: Vec<[f32; 2]>,
    },
    /// Sets, fits to an aspect ratio, or resets the open photo's crop
    /// rectangle in normalized 0–1 coordinates of the straightened frame.
    /// Exactly one of `rect`, `aspect` or `reset: true` must be provided;
    /// `center` is valid only with `aspect`.
    Crop {
        /// Explicit `[left, top, right, bottom]` rectangle in 0–1, with each
        /// side at least [`crate::crop::MINIMUM_SIZE`].
        #[serde(
            default,
            deserialize_with = "crop_rect",
            skip_serializing_if = "Option::is_none"
        )]
        rect: Option<[f32; 4]>,
        /// Literal width-over-height ratio to fit the largest crop in the
        /// frame, accepted as a positive number (`1.48`) or a `W:H` string
        /// (`"148:100"`).
        #[serde(
            default,
            deserialize_with = "crop_aspect",
            skip_serializing_if = "Option::is_none"
        )]
        aspect: Option<f64>,
        /// Optional `[x, y]` center in 0–1 for `aspect`, clamped so the
        /// full-size fitted rectangle stays inside the frame.
        #[serde(
            default,
            deserialize_with = "crop_center",
            skip_serializing_if = "Option::is_none"
        )]
        center: Option<[f32; 2]>,
        /// Reset the crop rectangle to `[0, 0, 1, 1]`, keeping straighten and
        /// orientation unchanged.
        #[serde(
            default,
            deserialize_with = "crop_reset",
            skip_serializing_if = "std::ops::Not::not"
        )]
        reset: bool,
    },
    /// Sets a parameter to a value, finite as an `f32`.
    Set {
        /// A parameter's name, as `capabilities` lists it; a color band needs its
        /// channel (`band3.sat`).
        #[serde(deserialize_with = "param")]
        param: String,
        /// The value in the units the panel shows where it is set, clamped to what
        /// the parameter supports there: Exposure in EV (±8 globally, though the
        /// slider shows ±5; ±4 on a mask), Temperature in kelvin on a RAW's own
        /// edit, but −100…100 on a mask or a rendered photo, as Tint is. See
        /// docs/automation.md.
        #[serde(deserialize_with = "finite")]
        value: f64,
    },
    /// Sets several parameters together in one edit and one undo step. Every
    /// name and value is checked before anything is applied.
    SetParameters {
        /// Parameter names (as for `set`) mapped to finite `f32` values in
        /// displayed units; at least one and at most [`MAX_PARAMETERS`].
        #[serde(deserialize_with = "parameters")]
        values: std::collections::BTreeMap<String, f64>,
    },
    /// Turns a parameter by ticks, as a dial would.
    Turn {
        /// A parameter's name, as for `set`.
        #[serde(deserialize_with = "param")]
        param: String,
        /// Steps of the parameter's own size, up or down, at most [`MAX_TICKS`] either
        /// way.
        #[serde(deserialize_with = "ticks")]
        ticks: i32,
    },
    /// Runs a named action, or a keyboard shortcut such as `cmd+shift+z`.
    Action {
        /// The action's name, as `capabilities` lists it, or a shortcut.
        #[serde(deserialize_with = "action")]
        action: String,
    },
    /// Opens a catalog photo by `id`, or else by `name`. One is required.
    Open {
        /// The photo's catalog id, as `photos` lists it.
        #[serde(
            default,
            deserialize_with = "lenient",
            skip_serializing_if = "Option::is_none"
        )]
        id: Option<i64>,
        /// When there is no `id`: the file name, with or without its extension, or,
        /// with a `/` or `\`, the path. It must match one photo only.
        #[serde(
            default,
            deserialize_with = "lenient",
            skip_serializing_if = "Option::is_none"
        )]
        name: Option<String>,
    },
    /// Searches the Library; empty text clears the search.
    Search {
        /// What to search for, as the Library's search field takes it.
        #[serde(deserialize_with = "text")]
        text: String,
    },
    /// Switches between Develop and the Library.
    Module {
        /// The module to show.
        #[serde(deserialize_with = "module")]
        module: Module,
    },
    /// Goes to the next (1) or previous (-1) photo.
    Photo {
        /// 1 for the next photo, -1 for the previous one.
        #[serde(deserialize_with = "step")]
        step: i32,
    },
    /// Saves the current edit.
    Save,
    /// Renders the edit to a new file at `path`, full size unless `max_edge` or
    /// `fit` says otherwise, in sRGB unless `color_space` says otherwise.
    Export {
        /// The new file; an existing one is refused.
        #[serde(deserialize_with = "path")]
        path: PathBuf,
        /// The output's long edge in pixels, at most [`MAX_EDGE`]. Cannot be
        /// combined with `fit`.
        #[serde(
            default,
            deserialize_with = "max_edge",
            skip_serializing_if = "Option::is_none"
        )]
        max_edge: Option<u32>,
        /// Resize to Fit mode and size; never enlarges. Cannot be combined with
        /// `max_edge`.
        #[serde(
            default,
            deserialize_with = "export_fit",
            skip_serializing_if = "Option::is_none"
        )]
        fit: Option<ExportFit>,
        /// The pixels' color space and the profile embedded; the app refuses one
        /// the file's format can't hold (ProPhoto RGB needs TIFF).
        #[serde(
            default,
            deserialize_with = "color_space",
            skip_serializing_if = "Option::is_none"
        )]
        color_space: Option<ColorSpace>,
        /// Output quality from [`MIN_QUALITY`] to [`MAX_QUALITY`] (default 92)
        /// for JPEG and lossy JPEG XL; refused for TIFF and PNG.
        #[serde(
            default,
            deserialize_with = "quality",
            skip_serializing_if = "Option::is_none"
        )]
        quality: Option<u8>,
        /// Resolution tag in pixels per inch, from [`MIN_PPI`] to [`MAX_PPI`]
        /// (default 240); also converts `in`/`cm` fit sizes and scales print
        /// output sharpening radius.
        #[serde(
            default,
            deserialize_with = "ppi",
            skip_serializing_if = "Option::is_none"
        )]
        ppi: Option<u32>,
        /// Post-resize output sharpening; off when left out.
        #[serde(
            default,
            deserialize_with = "output_sharpening",
            skip_serializing_if = "Option::is_none"
        )]
        output_sharpening: Option<ExportSharpening>,
    },
    /// Renders a reduced preview to a new file at `path`, with a long edge of
    /// [`DEFAULT_PREVIEW_EDGE`] unless `max_edge` says otherwise.
    Preview {
        /// The new file; an existing one is refused.
        #[serde(deserialize_with = "path")]
        path: PathBuf,
        /// The preview's long edge in pixels, at most [`MAX_EDGE`].
        #[serde(
            default,
            deserialize_with = "max_edge",
            skip_serializing_if = "Option::is_none"
        )]
        max_edge: Option<u32>,
    },
    /// Measures the rendered edit in memory without writing a file: clipping
    /// percentages, optional whole-photo histograms, and optional normalized
    /// region colors.
    Measure {
        /// The long edge in pixels to render at, from 1 to [`MAX_EDGE`];
        /// defaults to [`DEFAULT_MEASURE_EDGE`] when `full` is false. Cannot
        /// be combined with `full: true`.
        #[serde(
            default,
            deserialize_with = "max_edge",
            skip_serializing_if = "Option::is_none"
        )]
        max_edge: Option<u32>,
        /// Render at full cropped resolution instead of a preview edge.
        #[serde(
            default,
            deserialize_with = "flag",
            skip_serializing_if = "std::ops::Not::not"
        )]
        full: bool,
        /// The color space measurements are evaluated in; sRGB when left out.
        #[serde(
            default,
            deserialize_with = "measure_color_space",
            skip_serializing_if = "Option::is_none"
        )]
        color_space: Option<MeasureColorSpace>,
        /// Include 256-bin luminance and per-channel histograms of the whole
        /// cropped photo.
        #[serde(
            default,
            deserialize_with = "flag",
            skip_serializing_if = "std::ops::Not::not"
        )]
        histogram: bool,
        /// Normalized rectangles on the cropped photo (`[0, 1]` across and
        /// down) whose mean and median color to measure; at most
        /// [`MAX_MEASURE_REGIONS`].
        #[serde(
            default,
            deserialize_with = "measure_regions",
            skip_serializing_if = "Vec::is_empty"
        )]
        regions: Vec<MeasureRegion>,
    },
    /// Queues previews of the selected photos, built in the background; the
    /// reply says how many were queued, and `state` how far they have got.
    BuildPreviews {
        /// Which previews; Standard by default.
        #[serde(default)]
        kind: PreviewKind,
    },
    /// An output job's status.
    Job {
        /// The job's id, from the reply that started it.
        #[serde(deserialize_with = "job_id")]
        job_id: u64,
    },
    /// Creates a new mask on the open photo. Synchronous shapes apply at once;
    /// AI selections (`subject`, `sky`, `background`) start background work
    /// tracked by `selection_id`.
    CreateMask {
        /// Optional mask name (at most [`MAX_MASK_NAME_BYTES`] UTF-8 bytes);
        /// defaults to the kind's name when omitted.
        #[serde(
            default,
            deserialize_with = "opt_mask_name",
            skip_serializing_if = "Option::is_none"
        )]
        name: Option<String>,
        /// What the new mask selects, tagged by `kind`.
        #[serde(flatten)]
        source: MaskSource,
    },
    /// Adds, subtracts, or intersects a component on an existing mask named by
    /// `target.mask` (requiring `generation` and `revision`).
    AddMaskComponent {
        /// How the new component combines with the components above it.
        #[serde(deserialize_with = "mask_op")]
        op: MaskOp,
        /// What the new component selects, tagged by `kind`.
        #[serde(flatten)]
        source: MaskSource,
    },
    /// Inverts the mask named by `target.mask`, or one component when
    /// `component` is given (requiring `generation` and `revision`).
    InvertMask {
        /// Optional component index within `target.mask`; omit to invert the
        /// whole mask.
        #[serde(
            default,
            deserialize_with = "opt_component",
            skip_serializing_if = "Option::is_none"
        )]
        component: Option<usize>,
    },
    /// Deletes the mask named by `target.mask`, or one component when
    /// `component` is given (deleting the last component deletes the mask;
    /// requires `generation` and `revision`).
    DeleteMask {
        /// Optional component index within `target.mask`; omit to delete the
        /// whole mask.
        #[serde(
            default,
            deserialize_with = "opt_component",
            skip_serializing_if = "Option::is_none"
        )]
        component: Option<usize>,
    },
    /// An asynchronous AI mask selection's status.
    Selection {
        /// The selection's id, from the reply that started it.
        #[serde(deserialize_with = "selection_id")]
        selection_id: u64,
    },
    /// Answers once `until` holds, or after `timeout_ms` ([`DEFAULT_WAIT_MS`]
    /// by default, at most [`MAX_WAIT_MS`]).
    Wait {
        /// The condition, tagged by `until`.
        #[serde(flatten)]
        until: Until,
        /// How long to wait at most, in milliseconds.
        #[serde(
            default,
            deserialize_with = "timeout_ms",
            skip_serializing_if = "Option::is_none"
        )]
        timeout_ms: Option<u64>,
    },
    /// A Loupedeck dial's MIDI control change, through the default mapping.
    /// Refuses a `target`.
    Cc {
        /// The control number, 0 to 127.
        #[serde(deserialize_with = "cc")]
        cc: u8,
        /// The control's value, 0 to 127.
        #[serde(deserialize_with = "cc_value")]
        value: u8,
    },
    /// A Loupedeck button's MIDI note, through the default mapping. Refuses a
    /// `target`.
    Note {
        /// The note number, 0 to 127.
        #[serde(deserialize_with = "note")]
        note: u8,
        /// How the button is pressed; a click by default.
        #[serde(default, deserialize_with = "press")]
        press: Press,
    },
}

/// What a `wait` waits for, tagged by `until`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "until", rename_all = "snake_case")]
pub enum Until {
    /// The photo is loaded, or another replaced it.
    Loaded {
        /// The photo's catalog id.
        #[serde(deserialize_with = "photo_id")]
        photo_id: i64,
    },
    /// The output job has finished, or does not exist.
    Job {
        /// The job's id, from the reply that started it.
        #[serde(deserialize_with = "job_id")]
        job_id: u64,
    },
    /// The asynchronous AI mask selection has finished, or does not exist.
    Selection {
        /// The selection's id, from the reply that started it.
        #[serde(deserialize_with = "selection_id")]
        selection_id: u64,
    },
}

/// How a mask component combines with the components above it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MaskOp {
    /// Union: the larger weight.
    #[default]
    Add,
    /// Difference: the weight so far minus this component, clamped at zero.
    Subtract,
    /// Intersection: the smaller weight.
    Intersect,
}

/// One color-range sample on the developed photo in normalized `[0, 1]²`
/// displayed-photo coordinates (matching `preview_photo`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MaskColorSample {
    /// One point `[x, y]` in `[0, 1]²`, sampled as a 3×3 pixel average.
    Point([f32; 2]),
    /// A rectangle `[x0, y0, x1, y1]` in `[0, 1]²`, sampled as its dominant colors.
    Area([f32; 4]),
}

impl Serialize for MaskColorSample {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Point(p) => p.serialize(serializer),
            Self::Area(a) => a.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for MaskColorSample {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let coords: Vec<f64> = or(
            d,
            "each color sample must be [x, y] or [x0, y0, x1, y1] with values in 0..=1",
        )?;
        let unit = |v: f64| -> Result<f32, D::Error> {
            let f = v as f32;
            if v.is_finite() && f.is_finite() && (0.0..=1.0).contains(&f) {
                Ok(f)
            } else {
                Err(D::Error::custom(
                    "color sample coordinates must be finite numbers in 0..=1",
                ))
            }
        };
        match coords.as_slice() {
            [x, y] => Ok(Self::Point([unit(*x)?, unit(*y)?])),
            [x0, y0, x1, y1] => Ok(Self::Area([unit(*x0)?, unit(*y0)?, unit(*x1)?, unit(*y1)?])),
            _ => Err(D::Error::custom(
                "each color sample must be [x, y] or [x0, y0, x1, y1] with values in 0..=1",
            )),
        }
    }
}

/// What a `create_mask` or `add_mask_component` command builds, tagged by
/// `kind`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MaskSource {
    /// Select Subject (asynchronous, via the bundled AI Masks extension).
    Subject,
    /// Select Sky (asynchronous, via the bundled AI Masks extension).
    Sky,
    /// Select Background (asynchronous, via the bundled AI Masks extension).
    Background,
    /// The whole photo, every pixel at full coverage.
    EntireImage,
    /// Display luminance between `low` and `high` (`0..=1`), fading over
    /// `falloff` (`[low_falloff, high_falloff]`, each `0..=1`, default `[0.15, 0]`).
    LuminanceRange {
        /// Lower luminance bound in `0..=1`.
        #[serde(deserialize_with = "unit_f32")]
        low: f32,
        /// Upper luminance bound in `0..=1` (must be `>= low`).
        #[serde(deserialize_with = "unit_f32")]
        high: f32,
        /// Fade widths `[below_low, above_high]`, each in `0..=1`.
        #[serde(default = "default_luminance_falloff", deserialize_with = "unit_pair")]
        falloff: [f32; 2],
    },
    /// Colors near one or more sampled points/areas on the developed photo
    /// (normalized `[0, 1]²` displayed-photo coordinates), refined by `amount`
    /// (`0..=1`, default `0.5`). Provide `point`, `area`, and/or `samples`
    /// (between 1 and [`MAX_COLOR_SAMPLES`] total).
    ColorRange {
        /// Shorthand single point `[x, y]` in `[0, 1]²`.
        #[serde(
            default,
            deserialize_with = "opt_unit_point",
            skip_serializing_if = "Option::is_none"
        )]
        point: Option<[f32; 2]>,
        /// Shorthand single box `[x0, y0, x1, y1]` in `[0, 1]²`.
        #[serde(
            default,
            deserialize_with = "opt_unit_area",
            skip_serializing_if = "Option::is_none"
        )]
        area: Option<[f32; 4]>,
        /// Additional or multiple point/box samples.
        #[serde(
            default,
            deserialize_with = "color_samples",
            skip_serializing_if = "Vec::is_empty"
        )]
        samples: Vec<MaskColorSample>,
        /// Refine amount in `0..=1` (default `0.5`).
        #[serde(default = "default_color_amount", deserialize_with = "unit_f32")]
        amount: f32,
    },
    /// Linear gradient in normalized image-space coordinates (`[-4, 4]²`, where
    /// `[0, 1]²` is the oriented photo before crop and transform): full effect
    /// at `from`, none at `to`.
    Linear {
        /// Full-effect endpoint `[x, y]` in `[-4, 4]²`.
        #[serde(deserialize_with = "mask_point")]
        from: [f32; 2],
        /// Zero-effect endpoint `[x, y]` in `[-4, 4]²`.
        #[serde(deserialize_with = "mask_point")]
        to: [f32; 2],
    },
    /// Radial gradient in normalized image-space coordinates (`[-4, 4]²`, where
    /// `[0, 1]²` is the oriented photo before crop and transform), with `radii`
    /// as fractions of the long edge (`1e-4..=4`), `angle` in `-360..=360`
    /// degrees (default `0`), and `feather` in `0..=1` (default `0.5`).
    Radial {
        /// Center `[x, y]` in `[-4, 4]²`.
        #[serde(deserialize_with = "mask_point")]
        center: [f32; 2],
        /// Semi-axes `[rx, ry]` as fractions of the long edge (`1e-4..=4`).
        #[serde(deserialize_with = "mask_radii")]
        radii: [f32; 2],
        /// Rotation angle in degrees (`-360..=360`, default `0`).
        #[serde(default, deserialize_with = "mask_angle")]
        angle: f32,
        /// Feather fraction in `0..=1` (default `0.5`).
        #[serde(default = "default_radial_feather", deserialize_with = "unit_f32")]
        feather: f32,
    },
}

impl MaskSource {
    /// Checks cross-field invariants that single-field deserializers cannot
    /// enforce on their own (such as `low <= high` and 1–5 color samples).
    pub fn validate(&self) -> Result<(), &'static str> {
        match self {
            Self::Subject | Self::Sky | Self::Background | Self::EntireImage => Ok(()),
            Self::LuminanceRange { low, high, falloff } => {
                if !is_unit(*low) || !is_unit(*high) || falloff.iter().any(|f| !is_unit(*f)) {
                    return Err("luminance_range low, high and falloff must be in 0..=1");
                }
                if low > high {
                    return Err("luminance_range low must not exceed high");
                }
                Ok(())
            }
            Self::ColorRange {
                point,
                area,
                samples,
                amount,
            } => {
                if !is_unit(*amount) {
                    return Err("color_range amount must be in 0..=1");
                }
                let total =
                    usize::from(point.is_some()) + usize::from(area.is_some()) + samples.len();
                if total == 0 {
                    return Err("color_range requires point, area, or samples");
                }
                if total > MAX_COLOR_SAMPLES {
                    return Err("color_range accepts at most 5 samples");
                }
                let valid_unit = |vals: &[f32]| vals.iter().all(|v| is_unit(*v));
                if point.is_some_and(|p| !valid_unit(&p))
                    || area.is_some_and(|a| !valid_unit(&a))
                    || samples.iter().any(|s| match s {
                        MaskColorSample::Point(p) => !valid_unit(p),
                        MaskColorSample::Area(a) => !valid_unit(a),
                    })
                {
                    return Err("color_range coordinates must be finite numbers in 0..=1");
                }
                Ok(())
            }
            Self::Linear { from, to } => {
                if !is_mask_point(from) || !is_mask_point(to) {
                    return Err("linear gradient from and to must be finite coordinates in -4..=4");
                }
                if (from[0] - to[0]).hypot(from[1] - to[1]) < 1e-6 {
                    return Err("linear gradient from and to must be distinct points");
                }
                Ok(())
            }
            Self::Radial {
                center,
                radii,
                angle,
                feather,
            } => {
                if !is_mask_point(center) {
                    return Err("radial gradient center must be finite coordinates in -4..=4");
                }
                if radii
                    .iter()
                    .any(|r| !r.is_finite() || !(1e-4..=4.0).contains(r))
                {
                    return Err("radial gradient radii must be finite numbers in 0.0001..=4");
                }
                if !angle.is_finite() || angle.abs() > 360.0 {
                    return Err("radial gradient angle must be in -360..=360");
                }
                if !is_unit(*feather) {
                    return Err("radial gradient feather must be in 0..=1");
                }
                Ok(())
            }
        }
    }

    /// Every color sample on a `ColorRange`, in order (`point`, `area`, then
    /// `samples`).
    pub fn color_samples(&self) -> Vec<MaskColorSample> {
        let Self::ColorRange {
            point,
            area,
            samples,
            ..
        } = self
        else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(
            usize::from(point.is_some()) + usize::from(area.is_some()) + samples.len(),
        );
        if let Some(p) = *point {
            out.push(MaskColorSample::Point(p));
        }
        if let Some(a) = *area {
            out.push(MaskColorSample::Area(a));
        }
        out.extend_from_slice(samples);
        out
    }
}

fn is_unit(v: f32) -> bool {
    v.is_finite() && (0.0..=1.0).contains(&v)
}

fn is_mask_point(p: &[f32; 2]) -> bool {
    p.iter().all(|v| v.is_finite() && v.abs() <= 4.0)
}

fn default_luminance_falloff() -> [f32; 2] {
    [0.15, 0.0]
}

fn default_color_amount() -> f32 {
    0.5
}

fn default_radial_feather() -> f32 {
    0.5
}

/// The color space an `export` writes in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ColorSpace {
    /// sRGB, as every export without a choice.
    #[default]
    Srgb,
    /// Adobe RGB (1998).
    AdobeRgb,
    /// ProPhoto RGB, 16-bit TIFF only.
    Prophoto,
}

/// The length unit for [`ExportFit`] sizing modes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeUnit {
    /// Pixels.
    #[default]
    Px,
    /// Inches, converted to pixels using the export's `ppi`.
    In,
    /// Centimeters, converted to pixels using the export's `ppi`.
    Cm,
}

impl SizeUnit {
    fn is_px(&self) -> bool {
        *self == Self::Px
    }
}

/// Resize to Fit specification for an `export` command, matching the desktop
/// Export dialog. Exports never enlarge beyond the photo's cropped dimensions.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExportFit {
    /// Fit within `width` × `height` as given, preserving aspect ratio.
    WidthHeight {
        /// Maximum width in `unit`.
        #[serde(deserialize_with = "positive_width")]
        width: f64,
        /// Maximum height in `unit`.
        #[serde(deserialize_with = "positive_height")]
        height: f64,
        /// Length unit (`px` by default).
        #[serde(
            default,
            deserialize_with = "size_unit",
            skip_serializing_if = "SizeUnit::is_px"
        )]
        unit: SizeUnit,
    },
    /// Fit within a `width` × `height` box in either orientation.
    Dimensions {
        /// Box side length in `unit`.
        #[serde(deserialize_with = "positive_width")]
        width: f64,
        /// Other box side length in `unit`.
        #[serde(deserialize_with = "positive_height")]
        height: f64,
        /// Length unit (`px` by default).
        #[serde(
            default,
            deserialize_with = "size_unit",
            skip_serializing_if = "SizeUnit::is_px"
        )]
        unit: SizeUnit,
    },
    /// Fit the long edge to `value` in `unit`.
    LongEdge {
        /// Target long edge in `unit`.
        #[serde(deserialize_with = "positive_value")]
        value: f64,
        /// Length unit (`px` by default).
        #[serde(
            default,
            deserialize_with = "size_unit",
            skip_serializing_if = "SizeUnit::is_px"
        )]
        unit: SizeUnit,
    },
    /// Fit the short edge to `value` in `unit`.
    ShortEdge {
        /// Target short edge in `unit`.
        #[serde(deserialize_with = "positive_value")]
        value: f64,
        /// Length unit (`px` by default).
        #[serde(
            default,
            deserialize_with = "size_unit",
            skip_serializing_if = "SizeUnit::is_px"
        )]
        unit: SizeUnit,
    },
    /// Fit total pixel count to `value` megapixels ([`MEGAPIXELS_MIN`]..=[`MEGAPIXELS_MAX`]).
    Megapixels {
        /// Target megapixels.
        #[serde(deserialize_with = "megapixels_value")]
        value: f64,
    },
    /// Scale to `value` percent of the photo's dimensions ([`PERCENT_MIN`]..=[`PERCENT_MAX`]).
    Percentage {
        /// Target percentage.
        #[serde(deserialize_with = "percent_value")]
        value: f64,
    },
}

/// Output sharpening preset strength for Screen, Matte Paper, and Glossy Paper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SharpenAmount {
    /// Light output sharpening.
    Low,
    /// Standard output sharpening (default).
    #[default]
    Standard,
    /// Strong output sharpening.
    High,
}

/// Post-resize output sharpening for an `export` command.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "media", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExportSharpening {
    /// Sharpen for screen viewing.
    Screen {
        /// Preset strength (`standard` by default).
        #[serde(default, deserialize_with = "sharpen_amount")]
        amount: SharpenAmount,
    },
    /// Sharpen for matte paper prints (blur radius scales with `ppi`).
    MattePaper {
        /// Preset strength (`standard` by default).
        #[serde(default, deserialize_with = "sharpen_amount")]
        amount: SharpenAmount,
    },
    /// Sharpen for glossy paper prints (blur radius scales with `ppi`).
    GlossyPaper {
        /// Preset strength (`standard` by default).
        #[serde(default, deserialize_with = "sharpen_amount")]
        amount: SharpenAmount,
    },
    /// Custom luminance unsharp mask parameters.
    Custom {
        /// Sharpening strength from [`CUSTOM_SHARPEN_AMOUNT_MIN`] to [`CUSTOM_SHARPEN_AMOUNT_MAX`].
        #[serde(
            default = "default_custom_sharpen_amount",
            deserialize_with = "custom_sharpen_amount"
        )]
        custom_amount: f32,
        /// Gaussian blur radius in pixels from [`CUSTOM_SHARPEN_RADIUS_MIN`] to [`CUSTOM_SHARPEN_RADIUS_MAX`].
        #[serde(
            default = "default_custom_sharpen_radius",
            deserialize_with = "custom_sharpen_radius"
        )]
        custom_radius: f32,
        /// Edge threshold from [`CUSTOM_SHARPEN_THRESHOLD_MIN`] to [`CUSTOM_SHARPEN_THRESHOLD_MAX`].
        #[serde(
            default = "default_custom_sharpen_threshold",
            deserialize_with = "custom_sharpen_threshold"
        )]
        custom_threshold: f32,
    },
}

/// The color space a `measure` command evaluates rendered pixels in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MeasureColorSpace {
    /// Encoded sRGB, matching standard SDR previews and exports.
    #[default]
    Srgb,
    /// Melissa RGB: ProPhoto primaries (D50) with the sRGB transfer curve, as
    /// Lightroom's Develop histogram and RGB readout judge the photo.
    Melissa,
    /// Encoded Adobe RGB (1998).
    AdobeRgb,
    /// Encoded ProPhoto RGB (ROMM RGB).
    Prophoto,
}

/// A normalized rectangle on the cropped photo (`[0, 1]` across and down) for
/// `measure`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MeasureRegion {
    /// Optional caller label echoed back with the measured region.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Left edge as a fraction of the cropped photo width (`0 <= x < 1`).
    pub x: f64,
    /// Top edge as a fraction of the cropped photo height (`0 <= y < 1`).
    pub y: f64,
    /// Width as a fraction of the cropped photo width (`width > 0`, `x + width <= 1`).
    pub width: f64,
    /// Height as a fraction of the cropped photo height (`height > 0`, `y + height <= 1`).
    pub height: f64,
}
impl MeasureRegion {
    /// Checks that coordinates are finite and lie within `[0, 1]` with positive
    /// area, and that any label fits within [`MAX_REGION_LABEL_BYTES`].
    pub fn validate(&self) -> Result<(), &'static str> {
        if !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
        {
            return Err("region coordinates must be finite numbers");
        }
        if self.x < 0. || self.x >= 1. || self.y < 0. || self.y >= 1. {
            return Err("region x and y must be in [0, 1)");
        }
        if self.width <= 0. || self.height <= 0. {
            return Err("region width and height must be positive");
        }
        if self.x + self.width > 1. + 1e-6 || self.y + self.height > 1. + 1e-6 {
            return Err("region must stay within [0, 1]");
        }
        if self
            .label
            .as_ref()
            .is_some_and(|l| l.len() > MAX_REGION_LABEL_BYTES)
        {
            return Err("region label is too long");
        }
        Ok(())
    }
}

/// What a `create_collection` command makes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectionKind {
    /// A collection, which holds photos.
    #[default]
    Collection,
    /// A collection set, which holds collections and other sets.
    Set,
}

/// The previews a `build_previews` command builds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreviewKind {
    /// Lightroom's Standard-Sized Previews, at the app's Standard Preview Size.
    #[default]
    Standard,
    /// Lightroom's 1:1 Previews, at full size.
    OneToOne,
}

/// The module a `module` command switches to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Module {
    /// Develop, editing the open photo.
    Develop,
    /// The Library, browsing the catalog.
    Library,
}

/// How a `note` presses its button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Press {
    /// Down, then up.
    #[default]
    Click,
    /// Down only: held until an `up`.
    Down,
    /// Up only: lets a held button go.
    Up,
}

/// A value of any type, which a lenient field reads as left out unless it is a `T`.
#[derive(Deserialize)]
#[serde(untagged)]
enum Lenient<T> {
    Value(T),
    Other(IgnoredAny),
}

fn lenient<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    Ok(match Lenient::deserialize(d)? {
        Lenient::Value(v) => Some(v),
        Lenient::Other(_) => None,
    })
}

/// A `T`, or the error `message`.
fn or<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D, message: &str) -> Result<T, D::Error> {
    T::deserialize(d).map_err(|_| D::Error::custom(message))
}

fn integer<'de, D: Deserializer<'de>>(
    d: D,
    key: &str,
    min: i64,
    max: i64,
) -> Result<i64, D::Error> {
    i64::deserialize(d)
        .ok()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| D::Error::custom(format!("{key} must be an integer from {min} to {max}")))
}

fn string<'de, D: Deserializer<'de>>(d: D, key: &str) -> Result<String, D::Error> {
    or(d, &format!("{key} must be a string"))
}

fn param<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    string(d, "param")
}
fn action<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    string(d, "action")
}
fn text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    string(d, "text")
}
fn path<'de, D: Deserializer<'de>>(d: D) -> Result<PathBuf, D::Error> {
    string(d, "path").map(Into::into)
}
fn channel<'de, D: Deserializer<'de>>(d: D) -> Result<CurveChannel, D::Error> {
    or(d, "channel must be rgb, red, green or blue")
}
fn points<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<[f32; 2]>, D::Error> {
    or(d, "points must be an array of [input, output] pairs")
}
fn crop_rect<'de, D: Deserializer<'de>>(d: D) -> Result<Option<[f32; 4]>, D::Error> {
    let Some(raw) = Option::<[f64; 4]>::deserialize(d)
        .map_err(|_| D::Error::custom("rect must be [left, top, right, bottom] in 0..=1"))?
    else {
        return Ok(None);
    };
    if !raw.iter().all(|v| v.is_finite() && (0. ..=1.).contains(v)) {
        return Err(D::Error::custom("rect coordinates must be in 0..=1"));
    }
    let rect = raw.map(|v| v as f32);
    if rect[2] - rect[0] < crate::crop::MINIMUM_SIZE
        || rect[3] - rect[1] < crate::crop::MINIMUM_SIZE
    {
        return Err(D::Error::custom(
            "rect width and height must each be at least 0.01",
        ));
    }
    Ok(Some(rect))
}
fn crop_aspect<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Number(f64),
        Text(String),
    }
    let Some(raw) = Option::<Wire>::deserialize(d)
        .map_err(|_| D::Error::custom("aspect must be a positive number or W:H ratio"))?
    else {
        return Ok(None);
    };
    let ratio = match raw {
        Wire::Number(n) => {
            if !n.is_finite() || n <= 0. || !(n as f32).is_finite() || (n as f32) <= 0. {
                return Err(D::Error::custom(
                    "aspect must be a positive number or W:H ratio",
                ));
            }
            n
        }
        Wire::Text(text) => crate::crop::parse_aspect(&text).map_err(D::Error::custom)?,
    };
    Ok(Some(ratio))
}
fn crop_center<'de, D: Deserializer<'de>>(d: D) -> Result<Option<[f32; 2]>, D::Error> {
    let Some(raw) = Option::<[f64; 2]>::deserialize(d)
        .map_err(|_| D::Error::custom("center must be [x, y] in 0..=1"))?
    else {
        return Ok(None);
    };
    if !raw.iter().all(|v| v.is_finite() && (0. ..=1.).contains(v)) {
        return Err(D::Error::custom("center coordinates must be in 0..=1"));
    }
    Ok(Some(raw.map(|v| v as f32)))
}
fn crop_reset<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    or(d, "reset must be a boolean")
}
fn color_space<'de, D: Deserializer<'de>>(d: D) -> Result<Option<ColorSpace>, D::Error> {
    or(d, "color_space must be srgb, adobe-rgb or prophoto").map(Some)
}
fn export_fit<'de, D: Deserializer<'de>>(d: D) -> Result<Option<ExportFit>, D::Error> {
    ExportFit::deserialize(d).map(Some)
}
fn output_sharpening<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<ExportSharpening>, D::Error> {
    ExportSharpening::deserialize(d).map(Some)
}
fn size_unit<'de, D: Deserializer<'de>>(d: D) -> Result<SizeUnit, D::Error> {
    or(d, "unit must be px, in or cm")
}
fn sharpen_amount<'de, D: Deserializer<'de>>(d: D) -> Result<SharpenAmount, D::Error> {
    or(d, "amount must be low, standard or high")
}
fn positive_f64<'de, D: Deserializer<'de>>(d: D, key: &str) -> Result<f64, D::Error> {
    f64::deserialize(d)
        .ok()
        .filter(|n| n.is_finite() && *n > 0.0)
        .ok_or_else(|| D::Error::custom(format!("{key} must be a positive finite number")))
}
fn positive_width<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    positive_f64(d, "width")
}
fn positive_height<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    positive_f64(d, "height")
}
fn positive_value<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    positive_f64(d, "value")
}
fn ranged_f64<'de, D: Deserializer<'de>>(
    d: D,
    key: &str,
    min: f64,
    max: f64,
) -> Result<f64, D::Error> {
    f64::deserialize(d)
        .ok()
        .filter(|n| n.is_finite() && (min..=max).contains(n))
        .ok_or_else(|| D::Error::custom(format!("{key} must be a number from {min} to {max}")))
}
fn megapixels_value<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    ranged_f64(d, "value", MEGAPIXELS_MIN, MEGAPIXELS_MAX)
}
fn percent_value<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    ranged_f64(d, "value", PERCENT_MIN, PERCENT_MAX)
}
fn ranged_f32<'de, D: Deserializer<'de>>(
    d: D,
    key: &str,
    min: f32,
    max: f32,
) -> Result<f32, D::Error> {
    f64::deserialize(d)
        .ok()
        .map(|n| n as f32)
        .filter(|n| n.is_finite() && (min..=max).contains(n))
        .ok_or_else(|| D::Error::custom(format!("{key} must be a number from {min} to {max}")))
}
fn default_custom_sharpen_amount() -> f32 {
    CUSTOM_SHARPEN_AMOUNT_DEFAULT
}
fn default_custom_sharpen_radius() -> f32 {
    CUSTOM_SHARPEN_RADIUS_DEFAULT
}
fn default_custom_sharpen_threshold() -> f32 {
    CUSTOM_SHARPEN_THRESHOLD_DEFAULT
}
fn custom_sharpen_amount<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    ranged_f32(
        d,
        "custom_amount",
        CUSTOM_SHARPEN_AMOUNT_MIN,
        CUSTOM_SHARPEN_AMOUNT_MAX,
    )
}
fn custom_sharpen_radius<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    ranged_f32(
        d,
        "custom_radius",
        CUSTOM_SHARPEN_RADIUS_MIN,
        CUSTOM_SHARPEN_RADIUS_MAX,
    )
}
fn custom_sharpen_threshold<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    ranged_f32(
        d,
        "custom_threshold",
        CUSTOM_SHARPEN_THRESHOLD_MIN,
        CUSTOM_SHARPEN_THRESHOLD_MAX,
    )
}
fn quality<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u8>, D::Error> {
    integer(d, "quality", MIN_QUALITY.into(), MAX_QUALITY.into()).map(|n| Some(n as u8))
}
fn ppi<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    integer(d, "ppi", MIN_PPI.into(), MAX_PPI.into()).map(|n| Some(n as u32))
}
fn measure_color_space<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<MeasureColorSpace>, D::Error> {
    or(
        d,
        "color_space must be srgb, melissa, adobe-rgb or prophoto",
    )
    .map(Some)
}
fn flag<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    or(d, "flag must be a boolean")
}
fn measure_regions<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<MeasureRegion>, D::Error> {
    let regions: Vec<MeasureRegion> = Vec::deserialize(d)?;
    if regions.len() > MAX_MEASURE_REGIONS {
        return Err(D::Error::custom(format!(
            "at most {MAX_MEASURE_REGIONS} regions may be measured at once"
        )));
    }
    for region in &regions {
        region.validate().map_err(D::Error::custom)?;
    }
    Ok(regions)
}
fn module<'de, D: Deserializer<'de>>(d: D) -> Result<Module, D::Error> {
    or(d, "module must be develop or library")
}
fn finite<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
    f64::deserialize(d)
        .ok()
        .filter(|n| n.is_finite() && (*n as f32).is_finite())
        .ok_or_else(|| D::Error::custom("value must be a finite float"))
}
fn parameters<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<std::collections::BTreeMap<String, f64>, D::Error> {
    struct Visitor;
    impl<'de> serde::de::Visitor<'de> for Visitor {
        type Value = std::collections::BTreeMap<String, f64>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an object mapping parameter names to finite floats")
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut access: A,
        ) -> Result<Self::Value, A::Error> {
            let mut map = std::collections::BTreeMap::new();
            while let Some(key) = access.next_key::<String>()? {
                if map.len() >= MAX_PARAMETERS {
                    return Err(A::Error::custom(format!(
                        "values may set at most {MAX_PARAMETERS} parameters"
                    )));
                }
                if map.contains_key(&key) {
                    return Err(A::Error::custom(format!(
                        "duplicate parameter `{key}` in values"
                    )));
                }
                let value = access
                    .next_value::<f64>()
                    .ok()
                    .filter(|n| n.is_finite() && (*n as f32).is_finite())
                    .ok_or_else(|| A::Error::custom("values must be finite floats"))?;
                map.insert(key, value);
            }
            if map.is_empty() {
                return Err(A::Error::custom("values must set at least one parameter"));
            }
            Ok(map)
        }
    }
    d.deserialize_map(Visitor)
}
fn ticks<'de, D: Deserializer<'de>>(d: D) -> Result<i32, D::Error> {
    let max = i64::from(MAX_TICKS);
    integer(d, "ticks", -max, max).map(|n| n as i32)
}
fn step<'de, D: Deserializer<'de>>(d: D) -> Result<i32, D::Error> {
    match integer(d, "step", -1, 1)? {
        0 => Err(D::Error::custom("step must be -1 or 1")),
        n => Ok(n as i32),
    }
}
fn max_edge<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    integer(d, "max_edge", 1, MAX_EDGE.into()).map(|n| Some(n as u32))
}
fn job_id<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    integer(d, "job_id", 1, i64::MAX).map(|n| n as u64)
}
fn selection_id<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    integer(d, "selection_id", 1, i64::MAX).map(|n| n as u64)
}
fn mask_op<'de, D: Deserializer<'de>>(d: D) -> Result<MaskOp, D::Error> {
    or(d, "op must be add, subtract or intersect")
}
fn opt_component<'de, D: Deserializer<'de>>(d: D) -> Result<Option<usize>, D::Error> {
    let max = i64::try_from(usize::MAX).unwrap_or(i64::MAX);
    integer(d, "component", 0, max).map(|n| Some(n as usize))
}
fn opt_mask_name<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let name = string(d, "name")?;
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(D::Error::custom("name must not be empty"));
    }
    if trimmed.len() > MAX_MASK_NAME_BYTES {
        return Err(D::Error::custom("name must be at most 256 UTF-8 bytes"));
    }
    Ok(Some(trimmed.to_owned()))
}
fn unit_f32<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    let v: f64 = or(d, "value must be a finite number in 0..=1")?;
    let f = v as f32;
    if v.is_finite() && is_unit(f) {
        Ok(f)
    } else {
        Err(D::Error::custom("value must be a finite number in 0..=1"))
    }
}
fn unit_pair<'de, D: Deserializer<'de>>(d: D) -> Result<[f32; 2], D::Error> {
    let pair: [f64; 2] = or(d, "falloff must be two numbers in 0..=1")?;
    let a = pair[0] as f32;
    let b = pair[1] as f32;
    if pair[0].is_finite() && pair[1].is_finite() && is_unit(a) && is_unit(b) {
        Ok([a, b])
    } else {
        Err(D::Error::custom("falloff must be two numbers in 0..=1"))
    }
}
fn opt_unit_point<'de, D: Deserializer<'de>>(d: D) -> Result<Option<[f32; 2]>, D::Error> {
    let pair: [f64; 2] = or(d, "point must be [x, y] with values in 0..=1")?;
    let a = pair[0] as f32;
    let b = pair[1] as f32;
    if pair[0].is_finite() && pair[1].is_finite() && is_unit(a) && is_unit(b) {
        Ok(Some([a, b]))
    } else {
        Err(D::Error::custom(
            "point must be [x, y] with values in 0..=1",
        ))
    }
}
fn opt_unit_area<'de, D: Deserializer<'de>>(d: D) -> Result<Option<[f32; 4]>, D::Error> {
    let rect: [f64; 4] = or(d, "area must be [x0, y0, x1, y1] with values in 0..=1")?;
    let out = rect.map(|v| v as f32);
    if rect.iter().all(|v| v.is_finite()) && out.iter().all(|v| is_unit(*v)) {
        Ok(Some(out))
    } else {
        Err(D::Error::custom(
            "area must be [x0, y0, x1, y1] with values in 0..=1",
        ))
    }
}
fn color_samples<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<MaskColorSample>, D::Error> {
    let samples: Vec<MaskColorSample> = Vec::deserialize(d)?;
    if samples.len() > MAX_COLOR_SAMPLES {
        return Err(D::Error::custom("color_range accepts at most 5 samples"));
    }
    Ok(samples)
}
fn mask_point<'de, D: Deserializer<'de>>(d: D) -> Result<[f32; 2], D::Error> {
    let pair: [f64; 2] = or(d, "coordinate must be [x, y] in -4..=4")?;
    let out = [pair[0] as f32, pair[1] as f32];
    if pair.iter().all(|v| v.is_finite()) && is_mask_point(&out) {
        Ok(out)
    } else {
        Err(D::Error::custom("coordinate must be [x, y] in -4..=4"))
    }
}
fn mask_radii<'de, D: Deserializer<'de>>(d: D) -> Result<[f32; 2], D::Error> {
    let pair: [f64; 2] = or(d, "radii must be [rx, ry] in 0.0001..=4")?;
    let out = [pair[0] as f32, pair[1] as f32];
    if pair.iter().all(|v| v.is_finite())
        && out
            .iter()
            .all(|r| r.is_finite() && (1e-4..=4.0).contains(r))
    {
        Ok(out)
    } else {
        Err(D::Error::custom("radii must be [rx, ry] in 0.0001..=4"))
    }
}
fn mask_angle<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    let v: f64 = or(d, "angle must be a finite number in -360..=360")?;
    let f = v as f32;
    if v.is_finite() && f.is_finite() && f.abs() <= 360.0 {
        Ok(f)
    } else {
        Err(D::Error::custom(
            "angle must be a finite number in -360..=360",
        ))
    }
}
fn photo_id<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    integer(d, "photo_id", 1, i64::MAX)
}
fn title<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    string(d, "title").map(Some)
}
fn caption<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    string(d, "caption").map(Some)
}
fn note_text<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    string(d, "note").map(Some)
}
fn optional_string<'de, D: Deserializer<'de>>(d: D, key: &str) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(d)
        .map_err(|_| D::Error::custom(format!("{key} must be a string")))
}
fn profile_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    optional_string(d, "id")
}
fn profile_name<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    optional_string(d, "name")
}
fn profile_group<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    optional_string(d, "group")
}
fn profile_amount<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    match Option::<f64>::deserialize(d) {
        Ok(None) => Ok(None),
        Ok(Some(n)) if n.is_finite() && (0. ..=MAX_PROFILE_AMOUNT).contains(&n) => Ok(Some(n)),
        _ => Err(D::Error::custom(format!(
            "amount must be a number from 0 to {MAX_PROFILE_AMOUNT:.0}"
        ))),
    }
}
fn collection_id<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    integer(d, "collection_id", 1, i64::MAX)
}
fn parent_id<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    integer(d, "parent_id", 1, i64::MAX).map(Some)
}
fn name<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    string(d, "name")
}
fn collection_kind<'de, D: Deserializer<'de>>(d: D) -> Result<CollectionKind, D::Error> {
    or(d, "kind must be collection or set")
}
fn photo_ids<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<i64>, D::Error> {
    let ids: Vec<i64> = or(d, "photo_ids must be an array of catalog photo ids")?;
    if ids.iter().any(|id| *id < 1) {
        return Err(D::Error::custom("photo_ids must be catalog photo ids"));
    }
    Ok(ids)
}
fn some_photo_ids<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<i64>, D::Error> {
    let ids = photo_ids(d)?;
    if ids.is_empty() {
        return Err(D::Error::custom("photo_ids must name at least one photo"));
    }
    Ok(ids)
}
/// A capture day, month or year, `YYYY[-MM[-DD]]`, as the catalog's capture
/// times begin.
fn captured<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let text: String = or(d, "captured must be a date: YYYY-MM-DD, YYYY-MM or YYYY")?;
    let digits =
        |part: &str, len: usize| part.len() == len && part.bytes().all(|b| b.is_ascii_digit());
    let parts: Vec<&str> = text.split('-').collect();
    let valid = match parts[..] {
        [year] => digits(year, 4),
        [year, month] => digits(year, 4) && digits(month, 2) && ("01"..="12").contains(&month),
        [year, month, day] => {
            digits(year, 4)
                && digits(month, 2)
                && ("01"..="12").contains(&month)
                && digits(day, 2)
                && ("01"..="31").contains(&day)
        }
        _ => false,
    };
    if !valid {
        return Err(D::Error::custom(
            "captured must be a date: YYYY-MM-DD, YYYY-MM or YYYY",
        ));
    }
    Ok(Some(text))
}
fn timeout_ms<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    integer(d, "timeout_ms", 1, MAX_WAIT_MS as i64).map(|n| Some(n as u64))
}
fn cc<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    integer(d, "cc", 0, 127).map(|n| n as u8)
}
fn cc_value<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    integer(d, "value", 0, 127).map(|n| n as u8)
}
fn note<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
    integer(d, "note", 0, 127).map(|n| n as u8)
}
/// A press that is not a string clicks; a string must name a press.
fn press<'de, D: Deserializer<'de>>(d: D) -> Result<Press, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Press(Press),
        // Read only to tell a string from other values.
        Text(#[allow(dead_code)] String),
        Other(IgnoredAny),
    }
    match Wire::deserialize(d)? {
        Wire::Press(press) => Ok(press),
        Wire::Text(_) => Err(D::Error::custom("press must be click, down or up")),
        Wire::Other(_) => Ok(Press::Click),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn parse(value: Value) -> Result<Request, String> {
        Request::deserialize(&value).map_err(|e| e.to_string())
    }

    #[test]
    fn representative_requests_parse_beside_the_envelope() {
        let envelope = |mut command: Value| {
            command["token"] = "secret".into();
            command["protocol"] = 1.into();
            command["request_id"] = "edit-42".into();
            command["target"] = json!({"photo_id":17,"generation":8,"revision":23});
            command
        };
        for (value, request) in [
            (json!({"cmd":"state"}), Request::State),
            (json!({"cmd":"capabilities"}), Request::Capabilities),
            (
                json!({"cmd":"set","param":"exposure","value":0.5}),
                Request::Set {
                    param: "exposure".into(),
                    value: 0.5,
                },
            ),
            (
                json!({"cmd":"set","param":"band3.sat","value":-20}),
                Request::Set {
                    param: "band3.sat".into(),
                    value: -20.0,
                },
            ),
            (
                json!({"cmd":"set_parameters","values":{"exposure":0.85,"contrast":5,"highlights":-65,"shadows":38}}),
                Request::SetParameters {
                    values: [
                        ("contrast".into(), 5.0),
                        ("exposure".into(), 0.85),
                        ("highlights".into(), -65.0),
                        ("shadows".into(), 38.0),
                    ]
                    .into_iter()
                    .collect(),
                },
            ),
            (
                json!({"cmd":"turn","param":"contrast","ticks":-1000}),
                Request::Turn {
                    param: "contrast".into(),
                    ticks: -1000,
                },
            ),
            (
                json!({"cmd":"curve","channel":"red","points":[[0,0],[0.5,0.6],[1,1]]}),
                Request::Curve {
                    channel: CurveChannel::Red,
                    points: vec![[0.0, 0.0], [0.5, 0.6], [1.0, 1.0]],
                },
            ),
            (
                json!({"cmd":"open","id":7}),
                Request::Open {
                    id: Some(7),
                    name: None,
                },
            ),
            (
                json!({"cmd":"module","module":"library"}),
                Request::Module {
                    module: Module::Library,
                },
            ),
            (
                json!({"cmd":"photo","step":-1}),
                Request::Photo { step: -1 },
            ),
            (
                json!({"cmd":"preview","path":"/tmp/p.jpg"}),
                Request::Preview {
                    path: "/tmp/p.jpg".into(),
                    max_edge: None,
                },
            ),
            (
                json!({"cmd":"export","path":"/tmp/e.tif","max_edge":16384}),
                Request::Export {
                    path: "/tmp/e.tif".into(),
                    max_edge: Some(16384),
                    fit: None,
                    color_space: None,
                    quality: None,
                    ppi: None,
                    output_sharpening: None,
                },
            ),
            (
                json!({"cmd":"export","path":"/tmp/e.tif","color_space":"prophoto"}),
                Request::Export {
                    path: "/tmp/e.tif".into(),
                    max_edge: None,
                    fit: None,
                    color_space: Some(ColorSpace::Prophoto),
                    quality: None,
                    ppi: None,
                    output_sharpening: None,
                },
            ),
            (
                json!({"cmd":"export","path":"/tmp/e.jpg","color_space":"adobe-rgb"}),
                Request::Export {
                    path: "/tmp/e.jpg".into(),
                    max_edge: None,
                    fit: None,
                    color_space: Some(ColorSpace::AdobeRgb),
                    quality: None,
                    ppi: None,
                    output_sharpening: None,
                },
            ),
            (
                json!({
                    "cmd": "export",
                    "path": "/tmp/print.jpg",
                    "fit": {"mode": "width_height", "width": 1748.0, "height": 1181.0},
                    "color_space": "srgb",
                    "quality": 95,
                    "ppi": 300,
                    "output_sharpening": {"media": "glossy_paper", "amount": "standard"}
                }),
                Request::Export {
                    path: "/tmp/print.jpg".into(),
                    max_edge: None,
                    fit: Some(ExportFit::WidthHeight {
                        width: 1748.0,
                        height: 1181.0,
                        unit: SizeUnit::Px,
                    }),
                    color_space: Some(ColorSpace::Srgb),
                    quality: Some(95),
                    ppi: Some(300),
                    output_sharpening: Some(ExportSharpening::GlossyPaper {
                        amount: SharpenAmount::Standard,
                    }),
                },
            ),
            (
                json!({"cmd":"wait","until":"loaded","photo_id":17}),
                Request::Wait {
                    until: Until::Loaded { photo_id: 17 },
                    timeout_ms: None,
                },
            ),
            (
                json!({"cmd":"wait","until":"job","job_id":3,"timeout_ms":5000}),
                Request::Wait {
                    until: Until::Job { job_id: 3 },
                    timeout_ms: Some(5000),
                },
            ),
            (
                json!({"cmd":"cc","cc":127,"value":0}),
                Request::Cc { cc: 127, value: 0 },
            ),
            (
                json!({"cmd":"note","note":5}),
                Request::Note {
                    note: 5,
                    press: Press::Click,
                },
            ),
        ] {
            assert_eq!(parse(value.clone()).unwrap(), request, "{value}");
            assert_eq!(parse(envelope(value.clone())).unwrap(), request, "{value}");
            let sent = serde_json::to_value(&request).unwrap();
            assert_eq!(parse(sent).unwrap(), request, "{value}");
        }
    }

    /// Optional fields of the wrong type count as left out, as they always have.
    #[test]
    fn lenient_fields_read_a_wrong_type_as_left_out() {
        assert_eq!(
            parse(json!({"cmd":"photos","query":3,"offset":-1,"limit":"5"})).unwrap(),
            Request::Photos {
                query: None,
                offset: None,
                limit: None,
                captured: None,
            }
        );
        assert_eq!(
            parse(json!({"cmd":"photos","limit":2.0})).unwrap(),
            Request::Photos {
                query: None,
                offset: None,
                limit: None,
                captured: None,
            }
        );
        assert_eq!(
            parse(json!({"cmd":"preset","id":null,"name":"Vivid","group":null})).unwrap(),
            Request::Preset {
                id: None,
                name: Some("Vivid".into()),
                group: None
            }
        );
        assert_eq!(
            parse(json!({"cmd":"open","id":"7","name":"DSC_1.NEF"})).unwrap(),
            Request::Open {
                id: None,
                name: Some("DSC_1.NEF".into())
            }
        );
        assert_eq!(
            parse(json!({"cmd":"note","note":1,"press":false})).unwrap(),
            Request::Note {
                note: 1,
                press: Press::Click
            }
        );
    }

    #[test]
    fn requests_out_of_contract_are_refused_with_the_apps_messages() {
        for (value, message) in [
            (json!({"cmd":"rename"}), "unknown variant `rename`"),
            (json!({"command":"state"}), "missing field `cmd`"),
            (json!({"cmd":3}), "invalid type"),
            (
                json!({"cmd":"set","param":"exposure","value":1e100}),
                "value must be a finite float",
            ),
            (
                json!({"cmd":"set_parameters","values":{}}),
                "values must set at least one parameter",
            ),
            (
                json!({"cmd":"set_parameters","values":[]}),
                "an object mapping parameter names to finite floats",
            ),
            (
                json!({"cmd":"set_parameters","values":{"exposure":1e100}}),
                "values must be finite floats",
            ),
            (
                json!({"cmd":"set_parameters","values":{"exposure":"bright"}}),
                "values must be finite floats",
            ),
            (json!({"cmd":"set_parameters"}), "missing field `values`"),
            (
                json!({"cmd":"turn","param":"exposure","ticks":1.5}),
                "ticks must be an integer from -1000 to 1000",
            ),
            (
                json!({"cmd":"turn","param":"exposure","ticks":1001}),
                "ticks must be an integer from -1000 to 1000",
            ),
            (
                json!({"cmd":"turn","param":7,"ticks":1}),
                "param must be a string",
            ),
            (json!({"cmd":"turn","ticks":1}), "missing field `param`"),
            (
                json!({"cmd":"cc","cc":1.5,"value":1}),
                "cc must be an integer from 0 to 127",
            ),
            (json!({"cmd":"photo","step":0}), "step must be -1 or 1"),
            (
                json!({"cmd":"photo","step":2}),
                "step must be an integer from -1 to 1",
            ),
            (
                json!({"cmd":"module","module":"map"}),
                "module must be develop or library",
            ),
            (
                json!({"cmd":"export","path":"/tmp/e.tif","color_space":"display-p3"}),
                "color_space must be srgb, adobe-rgb or prophoto",
            ),
            (
                json!({"cmd":"curve","channel":"luma","points":[[0,0],[1,1]]}),
                "channel must be rgb, red, green or blue",
            ),
            (
                json!({"cmd":"curve","channel":"rgb","points":[0,1]}),
                "points must be an array of [input, output] pairs",
            ),
            (
                json!({"cmd":"preview","path":"/tmp/p.jpg","max_edge":null}),
                "max_edge must be an integer from 1 to 16384",
            ),
            (
                json!({"cmd":"wait","until":"job","job_id":1,"timeout_ms":0}),
                "timeout_ms must be an integer from 1 to 5000",
            ),
            (
                json!({"cmd":"wait","until":"loaded","photo_id":0}),
                "photo_id must be an integer from 1 to 9223372036854775807",
            ),
            (
                json!({"cmd":"wait","until":"render"}),
                "unknown variant `render`",
            ),
            (json!({"cmd":"job","job_id":0}), "job_id must be an integer"),
            (
                json!({"cmd":"note","note":1,"press":"hold"}),
                "press must be click, down or up",
            ),
        ] {
            let error = parse(value.clone()).unwrap_err();
            assert!(error.contains(message), "{value}: {error}");
        }
    }

    /// The fields each command has always had; extra fields are ignored.
    #[test]
    fn requests_serialize_as_the_wire_names_them() {
        let wait = Request::Wait {
            until: Until::Loaded { photo_id: 4 },
            timeout_ms: Some(1000),
        };
        assert_eq!(
            serde_json::to_value(wait).unwrap(),
            json!({"cmd":"wait","until":"loaded","photo_id":4,"timeout_ms":1000})
        );
        let note = Request::Note {
            note: 9,
            press: Press::Down,
        };
        assert_eq!(
            serde_json::to_value(note).unwrap(),
            json!({"cmd":"note","note":9,"press":"down"})
        );
        assert_eq!(
            serde_json::to_value(Request::Presets { group: None }).unwrap(),
            json!({"cmd":"presets"})
        );
        assert_eq!(
            parse(json!({"cmd":"save","verbose":true})).unwrap(),
            Request::Save
        );
        assert_eq!(
            parse(json!({"cmd":"build_previews"})).unwrap(),
            Request::BuildPreviews {
                kind: PreviewKind::Standard
            }
        );
        assert_eq!(
            parse(json!({"cmd":"build_previews","kind":"standard"})).unwrap(),
            Request::BuildPreviews {
                kind: PreviewKind::Standard
            }
        );
        assert_eq!(
            parse(json!({"cmd":"build_previews","kind":"one_to_one"})).unwrap(),
            Request::BuildPreviews {
                kind: PreviewKind::OneToOne
            }
        );
        assert!(parse(json!({"cmd":"build_previews","kind":"huge"})).is_err());
    }

    /// Collections are named by their ids and photos by theirs; a capture
    /// date must be a whole day, month or year.
    #[test]
    fn collection_requests_and_capture_dates_parse_strictly() {
        assert_eq!(
            parse(json!({"cmd":"collections"})).unwrap(),
            Request::Collections
        );
        assert_eq!(
            parse(json!({"cmd":"create_collection","name":"Kansai trip","kind":"set"})).unwrap(),
            Request::CreateCollection {
                kind: CollectionKind::Set,
                name: "Kansai trip".into(),
                parent_id: None,
                photo_ids: Vec::new(),
            }
        );
        assert_eq!(
            parse(
                json!({"cmd":"create_collection","name":"09-25","parent_id":4,"photo_ids":[1,2]})
            )
            .unwrap(),
            Request::CreateCollection {
                kind: CollectionKind::Collection,
                name: "09-25".into(),
                parent_id: Some(4),
                photo_ids: vec![1, 2],
            }
        );
        assert_eq!(
            parse(json!({"cmd":"set_photo_metadata","photo_id":7,"caption":"","note":"Ask"}))
                .unwrap(),
            Request::SetPhotoMetadata {
                photo_id: 7,
                title: None,
                caption: Some(String::new()),
                note: Some("Ask".into()),
            }
        );
        assert_eq!(
            parse(json!({"cmd":"remove_from_collection","collection_id":3,"photo_ids":[9]}))
                .unwrap(),
            Request::RemoveFromCollection {
                collection_id: 3,
                photo_ids: vec![9],
            }
        );
        for (value, message) in [
            (json!({"cmd":"create_collection"}), "missing field `name`"),
            (
                json!({"cmd":"create_collection","name":"a","kind":"smart"}),
                "kind must be collection or set",
            ),
            (
                json!({"cmd":"create_collection","name":"a","parent_id":"4"}),
                "parent_id must be an integer",
            ),
            (
                json!({"cmd":"add_to_collection","collection_id":3,"photo_ids":[]}),
                "at least one photo",
            ),
            (
                json!({"cmd":"add_to_collection","collection_id":3,"photo_ids":[0]}),
                "catalog photo ids",
            ),
            (
                json!({"cmd":"add_to_collection","photo_ids":[1]}),
                "missing field `collection_id`",
            ),
            (
                json!({"cmd":"set_photo_metadata","title":"a"}),
                "missing field `photo_id`",
            ),
            (
                json!({"cmd":"set_photo_metadata","photo_id":0,"title":"a"}),
                "photo_id must be an integer",
            ),
            (
                json!({"cmd":"set_photo_metadata","photo_id":1,"note":5}),
                "note must be a string",
            ),
            (
                json!({"cmd":"photos","captured":"25/09/2026"}),
                "YYYY-MM-DD",
            ),
            (json!({"cmd":"photos","captured":"2026-13"}), "YYYY-MM-DD"),
            (json!({"cmd":"photos","captured":"2026-09-5"}), "YYYY-MM-DD"),
            (json!({"cmd":"photos","captured":20260925}), "YYYY-MM-DD"),
        ] {
            let error = parse(value.clone()).unwrap_err();
            assert!(error.contains(message), "{value}: {error}");
        }
        for date in ["2026", "2026-09", "2026-09-25"] {
            assert_eq!(
                parse(json!({"cmd":"photos","captured":date})).unwrap(),
                Request::Photos {
                    query: None,
                    offset: None,
                    limit: None,
                    captured: Some(date.into()),
                }
            );
        }
    }

    #[test]
    fn export_fit_sharpening_quality_and_ppi_round_trip_and_validate() {
        let base = |extra: Value| {
            let mut obj = json!({"cmd": "export", "path": "/tmp/out.jpg"});
            for (k, v) in extra.as_object().unwrap() {
                obj[k] = v.clone();
            }
            obj
        };
        // Omitted optional fields stay omitted on serialization.
        let bare = Request::Export {
            path: "/tmp/out.jpg".into(),
            max_edge: None,
            fit: None,
            color_space: None,
            quality: None,
            ppi: None,
            output_sharpening: None,
        };
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            json!({"cmd": "export", "path": "/tmp/out.jpg"})
        );
        // All 6 fit modes and units.
        for (fit_json, expected) in [
            (
                json!({"mode": "width_height", "width": 1748.0, "height": 1181.0}),
                ExportFit::WidthHeight {
                    width: 1748.0,
                    height: 1181.0,
                    unit: SizeUnit::Px,
                },
            ),
            (
                json!({"mode": "width_height", "width": 6.0, "height": 4.0, "unit": "in"}),
                ExportFit::WidthHeight {
                    width: 6.0,
                    height: 4.0,
                    unit: SizeUnit::In,
                },
            ),
            (
                json!({"mode": "dimensions", "width": 10.0, "height": 15.0, "unit": "cm"}),
                ExportFit::Dimensions {
                    width: 10.0,
                    height: 15.0,
                    unit: SizeUnit::Cm,
                },
            ),
            (
                json!({"mode": "long_edge", "value": 2048.0}),
                ExportFit::LongEdge {
                    value: 2048.0,
                    unit: SizeUnit::Px,
                },
            ),
            (
                json!({"mode": "short_edge", "value": 1080.0, "unit": "px"}),
                ExportFit::ShortEdge {
                    value: 1080.0,
                    unit: SizeUnit::Px,
                },
            ),
            (
                json!({"mode": "megapixels", "value": 12.5}),
                ExportFit::Megapixels { value: 12.5 },
            ),
            (
                json!({"mode": "percentage", "value": 50.0}),
                ExportFit::Percentage { value: 50.0 },
            ),
        ] {
            let parsed = parse(base(json!({"fit": fit_json}))).unwrap();
            assert_eq!(
                parsed,
                Request::Export {
                    path: "/tmp/out.jpg".into(),
                    max_edge: None,
                    fit: Some(expected),
                    color_space: None,
                    quality: None,
                    ppi: None,
                    output_sharpening: None,
                }
            );
            let serialized = serde_json::to_value(&parsed).unwrap();
            assert_eq!(parse(serialized).unwrap(), parsed);
        }
        // All 4 output sharpening media and defaults.
        for (sharpen_json, expected) in [
            (
                json!({"media": "screen"}),
                ExportSharpening::Screen {
                    amount: SharpenAmount::Standard,
                },
            ),
            (
                json!({"media": "matte_paper", "amount": "low"}),
                ExportSharpening::MattePaper {
                    amount: SharpenAmount::Low,
                },
            ),
            (
                json!({"media": "glossy_paper", "amount": "high"}),
                ExportSharpening::GlossyPaper {
                    amount: SharpenAmount::High,
                },
            ),
            (
                json!({"media": "custom"}),
                ExportSharpening::Custom {
                    custom_amount: CUSTOM_SHARPEN_AMOUNT_DEFAULT,
                    custom_radius: CUSTOM_SHARPEN_RADIUS_DEFAULT,
                    custom_threshold: CUSTOM_SHARPEN_THRESHOLD_DEFAULT,
                },
            ),
            (
                json!({"media": "custom", "custom_amount": 85.0, "custom_radius": 0.9, "custom_threshold": 1.5}),
                ExportSharpening::Custom {
                    custom_amount: 85.0,
                    custom_radius: 0.9,
                    custom_threshold: 1.5,
                },
            ),
        ] {
            let parsed = parse(base(json!({"output_sharpening": sharpen_json}))).unwrap();
            assert_eq!(
                parsed,
                Request::Export {
                    path: "/tmp/out.jpg".into(),
                    max_edge: None,
                    fit: None,
                    color_space: None,
                    quality: None,
                    ppi: None,
                    output_sharpening: Some(expected),
                }
            );
            let serialized = serde_json::to_value(&parsed).unwrap();
            assert_eq!(parse(serialized).unwrap(), parsed);
        }
        // Reject invalid quality, ppi, fit, and output_sharpening inputs.
        for bad in [
            json!({"quality": 0}),
            json!({"quality": 101}),
            json!({"quality": null}),
            json!({"quality": "95"}),
            json!({"ppi": 0}),
            json!({"ppi": 10_001}),
            json!({"ppi": null}),
            json!({"fit": null}),
            json!({"fit": {"mode": "unknown", "value": 10}}),
            json!({"fit": {"mode": "width_height", "width": 0, "height": 100}}),
            json!({"fit": {"mode": "width_height", "width": 100, "height": -1}}),
            json!({"fit": {"mode": "width_height", "width": 100}}),
            json!({"fit": {"mode": "width_height", "width": 100, "height": 100, "unit": "mm"}}),
            json!({"fit": {"mode": "long_edge", "value": 0}}),
            json!({"fit": {"mode": "long_edge", "width": 100}}),
            json!({"fit": {"mode": "megapixels", "value": 0.001}}),
            json!({"fit": {"mode": "megapixels", "value": 901}}),
            json!({"fit": {"mode": "megapixels", "value": 12, "unit": "px"}}),
            json!({"fit": {"mode": "percentage", "value": 0.5}}),
            json!({"fit": {"mode": "percentage", "value": 101}}),
            json!({"fit": {"mode": "percentage", "value": 50, "unit": "in"}}),
            json!({"output_sharpening": null}),
            json!({"output_sharpening": {"media": "canvas"}}),
            json!({"output_sharpening": {"media": "glossy_paper", "amount": "max"}}),
            json!({"output_sharpening": {"media": "glossy_paper", "custom_radius": 1.0}}),
            json!({"output_sharpening": {"media": "custom", "amount": "high"}}),
            json!({"output_sharpening": {"media": "custom", "custom_amount": -1}}),
            json!({"output_sharpening": {"media": "custom", "custom_amount": 301}}),
            json!({"output_sharpening": {"media": "custom", "custom_radius": 0.1}}),
            json!({"output_sharpening": {"media": "custom", "custom_radius": 3.5}}),
            json!({"output_sharpening": {"media": "custom", "custom_threshold": -0.5}}),
            json!({"output_sharpening": {"media": "custom", "custom_threshold": 11}}),
        ] {
            assert!(parse(base(bad.clone())).is_err(), "{bad}");
        }
    }

    #[test]
    fn crop_requests_and_aspect_strings_parse_and_validate() {
        assert_eq!(
            parse(json!({"cmd":"crop","rect":[0.1,0.2,0.8,0.9]})).unwrap(),
            Request::Crop {
                rect: Some([0.1, 0.2, 0.8, 0.9]),
                aspect: None,
                center: None,
                reset: false,
            }
        );
        assert_eq!(
            parse(json!({"cmd":"crop","aspect":"148:100","center":[0.4,0.6]})).unwrap(),
            Request::Crop {
                rect: None,
                aspect: Some(148. / 100.),
                center: Some([0.4, 0.6]),
                reset: false,
            }
        );
        assert_eq!(
            parse(json!({"cmd":"crop","aspect":1.5})).unwrap(),
            Request::Crop {
                rect: None,
                aspect: Some(1.5),
                center: None,
                reset: false,
            }
        );
        assert_eq!(
            parse(json!({"cmd":"crop","reset":true,"rect":null,"aspect":null,"center":null}))
                .unwrap(),
            Request::Crop {
                rect: None,
                aspect: None,
                center: None,
                reset: true,
            }
        );
        for (value, message) in [
            (
                json!({"cmd":"crop","rect":[-0.1,0.0,1.0,1.0]}),
                "rect coordinates must be in 0..=1",
            ),
            (
                json!({"cmd":"crop","rect":[0.5,0.0,0.505,1.0]}),
                "at least 0.01",
            ),
            (
                json!({"cmd":"crop","rect":[0.1,0.2,0.3]}),
                "rect must be [left, top, right, bottom]",
            ),
            (
                json!({"cmd":"crop","aspect":0}),
                "aspect must be a positive number or W:H ratio",
            ),
            (
                json!({"cmd":"crop","aspect":"148:0"}),
                "aspect must be a positive number or W:H ratio",
            ),
            (
                json!({"cmd":"crop","aspect":"3:2:1"}),
                "aspect must be a positive number or W:H ratio",
            ),
            (
                json!({"cmd":"crop","aspect":"-3:2"}),
                "aspect must be a positive number or W:H ratio",
            ),
            (
                json!({"cmd":"crop","aspect":"NaN"}),
                "aspect must be a positive number or W:H ratio",
            ),
            (
                json!({"cmd":"crop","aspect":"1:1","center":[1.2,0.5]}),
                "center coordinates must be in 0..=1",
            ),
            (
                json!({"cmd":"crop","reset":"yes"}),
                "reset must be a boolean",
            ),
        ] {
            let error = parse(value.clone()).unwrap_err();
            assert!(error.contains(message), "{value}: {error}");
        }
    }

    #[test]
    fn profile_requests_parse_and_validate_bounds() {
        assert_eq!(
            parse(json!({"cmd":"profiles"})).unwrap(),
            Request::Profiles { group: None }
        );
        assert_eq!(
            parse(json!({"cmd":"profiles","group":"Fujifilm"})).unwrap(),
            Request::Profiles {
                group: Some("Fujifilm".into())
            }
        );
        assert_eq!(
            parse(json!({"cmd":"profiles","group":null})).unwrap(),
            Request::Profiles { group: None }
        );
        assert_eq!(
            parse(json!({"cmd":"profile","id":"camera-matrix","name":null,"amount":null})).unwrap(),
            Request::Profile {
                id: Some("camera-matrix".into()),
                name: None,
                group: None,
                amount: None,
            }
        );
        assert_eq!(
            parse(json!({"cmd":"profile","name":"Classic Chrome","group":"Fujifilm","amount":75}))
                .unwrap(),
            Request::Profile {
                id: None,
                name: Some("Classic Chrome".into()),
                group: Some("Fujifilm".into()),
                amount: Some(75.),
            }
        );
        assert_eq!(
            parse(json!({"cmd":"profile","amount":0})).unwrap(),
            Request::Profile {
                id: None,
                name: None,
                group: None,
                amount: Some(0.),
            }
        );
        assert_eq!(
            parse(json!({"cmd":"profile","amount":200})).unwrap(),
            Request::Profile {
                id: None,
                name: None,
                group: None,
                amount: Some(200.),
            }
        );
        assert_eq!(
            serde_json::to_value(Request::Profiles { group: None }).unwrap(),
            json!({"cmd":"profiles"})
        );
        assert_eq!(
            serde_json::to_value(Request::Profile {
                id: None,
                name: Some("Classic Chrome".into()),
                group: Some("Fujifilm".into()),
                amount: Some(80.),
            })
            .unwrap(),
            json!({"cmd":"profile","name":"Classic Chrome","group":"Fujifilm","amount":80.0})
        );
        for (value, message) in [
            (
                json!({"cmd":"profiles","group":42}),
                "group must be a string",
            ),
            (json!({"cmd":"profile","id":42}), "id must be a string"),
            (
                json!({"cmd":"profile","name":true}),
                "name must be a string",
            ),
            (
                json!({"cmd":"profile","group":[]}),
                "group must be a string",
            ),
            (
                json!({"cmd":"profile","amount":-1}),
                "amount must be a number from 0 to 200",
            ),
            (
                json!({"cmd":"profile","amount":201}),
                "amount must be a number from 0 to 200",
            ),
            (
                json!({"cmd":"profile","amount":"75"}),
                "amount must be a number from 0 to 200",
            ),
        ] {
            let error = parse(value.clone()).unwrap_err();
            assert!(error.contains(message), "{value}: {error}");
        }
    }

    #[test]
    fn measure_requests_round_trip_and_validate_bounds() {
        let minimal = parse(json!({"cmd": "measure"})).unwrap();
        assert_eq!(
            minimal,
            Request::Measure {
                max_edge: None,
                full: false,
                color_space: None,
                histogram: false,
                regions: vec![],
            }
        );
        let detailed = json!({
            "cmd": "measure",
            "max_edge": 800,
            "color_space": "melissa",
            "histogram": true,
            "regions": [
                {"label": "shirt", "x": 0.4, "y": 0.6, "width": 0.1, "height": 0.1},
                {"x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0}
            ]
        });
        let parsed = parse(detailed).unwrap();
        assert_eq!(
            parse(serde_json::to_value(&parsed).unwrap()).unwrap(),
            parsed
        );
        for (value, message) in [
            (
                json!({"cmd":"measure","color_space":"p3"}),
                "color_space must be srgb, melissa, adobe-rgb or prophoto",
            ),
            (
                json!({"cmd":"measure","max_edge":0}),
                "max_edge must be an integer",
            ),
            (
                json!({"cmd":"measure","histogram":"yes"}),
                "flag must be a boolean",
            ),
            (
                json!({"cmd":"measure","regions":[{"x":-0.1,"y":0.0,"width":0.2,"height":0.2}]}),
                "region x and y must be in [0, 1)",
            ),
            (
                json!({"cmd":"measure","regions":[{"x":0.5,"y":0.0,"width":0.0,"height":0.2}]}),
                "region width and height must be positive",
            ),
            (
                json!({"cmd":"measure","regions":[{"x":0.8,"y":0.0,"width":0.3,"height":0.2}]}),
                "region must stay within [0, 1]",
            ),
            (
                json!({"cmd":"measure","regions":[{"x":0.0,"y":0.0,"width":0.2,"height":0.2,"extra":1}]}),
                "unknown field `extra`",
            ),
            (
                json!({
                    "cmd":"measure",
                    "regions":[{"label":"x".repeat(MAX_REGION_LABEL_BYTES + 1),"x":0.0,"y":0.0,"width":0.2,"height":0.2}]
                }),
                "region label is too long",
            ),
            (
                json!({
                    "cmd":"measure",
                    "regions": vec![json!({"x":0.0,"y":0.0,"width":0.1,"height":0.1}); MAX_MEASURE_REGIONS + 1]
                }),
                "at most 32 regions",
            ),
        ] {
            let error = parse(value.clone()).unwrap_err();
            assert!(error.contains(message), "{value}: {error}");
        }
    }

    #[test]
    fn set_parameters_rejects_duplicate_keys_and_oversized_batches() {
        let dup = serde_json::from_str::<Request>(
            r#"{"cmd":"set_parameters","values":{"exposure":0.5,"exposure":1.0}}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(dup.contains("duplicate parameter"), "{dup}");

        let mut too_many = serde_json::Map::new();
        for i in 0..=MAX_PARAMETERS {
            too_many.insert(format!("p{i}"), json!(1.0));
        }
        let err = parse(json!({"cmd":"set_parameters","values":too_many})).unwrap_err();
        assert!(err.contains(&format!("at most {MAX_PARAMETERS}")), "{err}");
    }

    #[test]
    fn mask_requests_parse_validate_and_round_trip() {
        for (value, expected) in [
            (
                json!({"cmd":"create_mask","kind":"background"}),
                Request::CreateMask {
                    name: None,
                    source: MaskSource::Background,
                },
            ),
            (
                json!({"cmd":"create_mask","name":"Base grade","kind":"entire_image"}),
                Request::CreateMask {
                    name: Some("Base grade".into()),
                    source: MaskSource::EntireImage,
                },
            ),
            (
                json!({"cmd":"create_mask","name":"Window","kind":"luminance_range","low":0.7,"high":1.0}),
                Request::CreateMask {
                    name: Some("Window".into()),
                    source: MaskSource::LuminanceRange {
                        low: 0.7,
                        high: 1.0,
                        falloff: [0.15, 0.0],
                    },
                },
            ),
            (
                json!({"cmd":"create_mask","kind":"color_range","point":[0.25,0.5],"amount":0.4}),
                Request::CreateMask {
                    name: None,
                    source: MaskSource::ColorRange {
                        point: Some([0.25, 0.5]),
                        area: None,
                        samples: Vec::new(),
                        amount: 0.4,
                    },
                },
            ),
            (
                json!({"cmd":"create_mask","kind":"color_range","samples":[[0.1,0.2],[0.3,0.4,0.6,0.7]]}),
                Request::CreateMask {
                    name: None,
                    source: MaskSource::ColorRange {
                        point: None,
                        area: None,
                        samples: vec![
                            MaskColorSample::Point([0.1, 0.2]),
                            MaskColorSample::Area([0.3, 0.4, 0.6, 0.7]),
                        ],
                        amount: 0.5,
                    },
                },
            ),
            (
                json!({"cmd":"add_mask_component","op":"subtract","kind":"linear","from":[0.5,0],"to":[0.5,0.5]}),
                Request::AddMaskComponent {
                    op: MaskOp::Subtract,
                    source: MaskSource::Linear {
                        from: [0.5, 0.0],
                        to: [0.5, 0.5],
                    },
                },
            ),
            (
                json!({"cmd":"add_mask_component","op":"intersect","kind":"radial","center":[0.5,0.5],"radii":[0.25,0.2],"angle":-15,"feather":0.6}),
                Request::AddMaskComponent {
                    op: MaskOp::Intersect,
                    source: MaskSource::Radial {
                        center: [0.5, 0.5],
                        radii: [0.25, 0.2],
                        angle: -15.0,
                        feather: 0.6,
                    },
                },
            ),
            (
                json!({"cmd":"invert_mask"}),
                Request::InvertMask { component: None },
            ),
            (
                json!({"cmd":"invert_mask","component":2}),
                Request::InvertMask { component: Some(2) },
            ),
            (
                json!({"cmd":"delete_mask"}),
                Request::DeleteMask { component: None },
            ),
            (
                json!({"cmd":"delete_mask","component":0}),
                Request::DeleteMask { component: Some(0) },
            ),
            (
                json!({"cmd":"selection","selection_id":4}),
                Request::Selection { selection_id: 4 },
            ),
            (
                json!({"cmd":"wait","until":"selection","selection_id":4,"timeout_ms":1000}),
                Request::Wait {
                    until: Until::Selection { selection_id: 4 },
                    timeout_ms: Some(1000),
                },
            ),
        ] {
            let parsed = parse(value.clone()).unwrap();
            assert_eq!(parsed, expected, "{value}");
            if let Request::CreateMask { source, .. } | Request::AddMaskComponent { source, .. } =
                &parsed
            {
                source.validate().unwrap();
            }
            let sent = serde_json::to_value(&parsed).unwrap();
            assert_eq!(parse(sent).unwrap(), expected, "{value}");
        }

        // Cross-field validation and invalid inputs.
        let low_gt_high =
            parse(json!({"cmd":"create_mask","kind":"luminance_range","low":0.8,"high":0.2}))
                .unwrap();
        let Request::CreateMask { source, .. } = low_gt_high else {
            unreachable!()
        };
        assert!(
            source
                .validate()
                .unwrap_err()
                .contains("low must not exceed high")
        );

        let no_samples = parse(json!({"cmd":"create_mask","kind":"color_range"})).unwrap();
        let Request::CreateMask { source, .. } = no_samples else {
            unreachable!()
        };
        assert!(
            source
                .validate()
                .unwrap_err()
                .contains("requires point, area, or samples")
        );

        let same_pts =
            parse(json!({"cmd":"create_mask","kind":"linear","from":[0.5,0.5],"to":[0.5,0.5]}))
                .unwrap();
        let Request::CreateMask { source, .. } = same_pts else {
            unreachable!()
        };
        assert!(source.validate().unwrap_err().contains("distinct"));

        for value in [
            json!({"cmd":"create_mask","name":"   ","kind":"sky"}),
            json!({"cmd":"create_mask","kind":"luminance_range","low":-0.1,"high":0.5}),
            json!({"cmd":"create_mask","kind":"color_range","point":[1.5,0.5]}),
            json!({"cmd":"create_mask","kind":"linear","from":[5.0,0.0],"to":[0.5,0.5]}),
            json!({"cmd":"create_mask","kind":"radial","center":[0.5,0.5],"radii":[0.0,0.2]}),
            json!({"cmd":"create_mask","kind":"radial","center":[0.5,0.5],"radii":[0.2,0.2],"angle":400.0}),
            json!({"cmd":"add_mask_component","op":"xor","kind":"sky"}),
            json!({"cmd":"invert_mask","component":-1}),
            json!({"cmd":"delete_mask","component":"0"}),
            json!({"cmd":"selection","selection_id":0}),
            json!({"cmd":"wait","until":"selection","selection_id":0}),
        ] {
            assert!(parse(value.clone()).is_err(), "expected error for {value}");
        }
    }
}
