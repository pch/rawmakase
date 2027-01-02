//! Masks as a recipe stores them (Lightroom's Masking panel): named groups of brush,
//! gradient and range components, each group with its own local adjustment, and
//! their limits. Positions are in image space; sizes are fractions of the long edge.
//! Rendering their weights is `develop::masks`'s.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Most masks per photo; the GPU carries one weight byte per mask and pixel.
pub const MAX_GROUPS: usize = 16;
pub const MAX_COMPONENTS: usize = 32;
/// The longest mask name a recipe holds, in bytes of UTF-8.
pub const MAX_NAME_BYTES: usize = 256;
pub const MAX_STROKES: usize = 2000;
pub const MAX_POINTS: usize = 4096;

/// A mask's identity while its photo is edited, given by the edit session
/// (`rawmakase_editing::EditSession`). It stays with the mask through Undo,
/// Redo, History, a rename and edits to its components, as the states History
/// keeps are copies of the settings, masks and identities alike. It is never
/// saved: XMP, the catalog, presets and saved History leave it out, so a mask
/// read back has none until a session gives it one, and it means nothing
/// outside the session that gave it, which it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MaskId {
    session: u64,
    n: std::num::NonZeroU64,
}
impl MaskId {
    /// The identity numbered `n` given by edit session `session`, for the
    /// edit session, which gives each mask one of its own.
    pub fn new(session: u64, n: std::num::NonZeroU64) -> Self {
        Self { session, n }
    }
    /// The edit session that gave it.
    pub fn session(self) -> u64 {
        self.session
    }
}

/// A mask's point curves (`crs:MainCurve`, `crs:RedCurve`, `crs:GreenCurve`,
/// `crs:BlueCurve`) and Refine Saturation (`crs:LocalCurveRefineSaturation` / 100).
///
/// [`LocalCurves::is_identity`] checks whether the curves themselves change
/// pixels (ignoring `refine_saturation`), while [`LocalCurves::is_default`]
/// checks whether every field is at its default (for serialization, schema
/// selection, and UI modified state).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LocalCurves {
    pub master: crate::color::curve::ToneCurve,
    pub channels: [crate::color::curve::ToneCurve; 3],
    /// Lightroom's local Refine Saturation (`crs:LocalCurveRefineSaturation` / 100):
    /// 1 is the default; valid range `0..=2` (values above 1 render as 1).
    #[serde(default = "default_refine_saturation")]
    pub refine_saturation: f32,
}
fn default_refine_saturation() -> f32 {
    1.
}
impl Default for LocalCurves {
    fn default() -> Self {
        Self {
            master: crate::color::curve::ToneCurve::default(),
            channels: std::array::from_fn(|_| crate::color::curve::ToneCurve::default()),
            refine_saturation: 1.,
        }
    }
}
impl LocalCurves {
    /// Whether all four curves are identity, regardless of `refine_saturation`.
    pub fn is_identity(&self) -> bool {
        self.master.is_identity()
            && self
                .channels
                .iter()
                .all(crate::color::curve::ToneCurve::is_identity)
    }
    /// Whether every field, including `refine_saturation`, is at its default.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        self.master.validate()?;
        for c in &self.channels {
            c.validate()?;
        }
        ensure!(
            self.refine_saturation.is_finite() && (0. ..=2.).contains(&self.refine_saturation),
            "Invalid mask Refine Saturation"
        );
        Ok(())
    }
}

/// A named mask with its adjustment.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MaskGroup {
    /// Its identity while the photo is edited ([`MaskId`]), or `None` until
    /// the edit session gives it one. Not part of what the mask is: masks
    /// alike but for it are equal, and it is never saved.
    #[serde(skip)]
    pub id: Option<MaskId>,
    pub name: String,
    pub components: Vec<MaskComponent>,
    pub invert: bool,
    /// Lightroom's mask Amount: scales every slider, 0–2 (1 = 100).
    pub amount: f32,
    pub adjust: LocalAdjust,
    /// Mask point curves and Refine Saturation. Omitted at default so earlier
    /// schemas serialize identically.
    #[serde(default, skip_serializing_if = "LocalCurves::is_default")]
    pub curves: LocalCurves,
    /// The mask's own Point Color swatches, at most
    /// [`MAX_SWATCHES`](crate::model::point_color::MAX_SWATCHES). Omitted when
    /// there are none so other masks keep their earlier stored form.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "crate::model::point_color::read_list"
    )]
    pub point_colors: Vec<crate::model::point_color::PointColor>,
    /// Hidden masks are kept but not rendered (the eye icon in Lightroom's mask list).
    pub hidden: bool,
    /// Ordered extension filter instances attached to this mask group.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<crate::model::filters::FilterInstance>,
}
impl PartialEq for MaskGroup {
    /// Equal in everything saved, whatever their identities ([`MaskId`]).
    fn eq(&self, other: &Self) -> bool {
        let Self {
            id: _,
            name,
            components,
            invert,
            amount,
            adjust,
            curves,
            point_colors,
            hidden,
            filters,
        } = self;
        *name == other.name
            && *components == other.components
            && *invert == other.invert
            && *amount == other.amount
            && *adjust == other.adjust
            && *curves == other.curves
            && *point_colors == other.point_colors
            && *hidden == other.hidden
            && *filters == other.filters
    }
}
impl Default for MaskGroup {
    fn default() -> Self {
        Self {
            id: None,
            name: String::new(),
            components: Vec::new(),
            invert: false,
            amount: 1.,
            adjust: LocalAdjust::default(),
            curves: LocalCurves::default(),
            point_colors: Vec::new(),
            hidden: false,
            filters: Vec::new(),
        }
    }
}
/// How a component combines with the components above it.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum MaskOp {
    /// Union: the larger weight.
    #[default]
    Add,
    /// The weight so far minus this one, not below zero.
    Subtract,
    /// The smaller weight.
    Intersect,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MaskComponent {
    pub op: MaskOp,
    pub invert: bool,
    /// 0–1.
    pub opacity: f32,
    pub shape: MaskShape,
    /// Invert the mask's combined weight right after this component is applied
    /// (`m = 1 - m`), before later components combine with it. Used when an
    /// inverted mask with a Subtract or partial-opacity part gains another part,
    /// so later parts act on the visible inverted mask.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub invert_after: bool,
}
impl MaskComponent {
    pub fn new(shape: MaskShape) -> Self {
        Self {
            op: MaskOp::Add,
            invert: false,
            opacity: 1.,
            shape,
            invert_after: false,
        }
    }
    /// Whether inverting this component alone gives the same weights as
    /// inverting the mask's weight right after it. It does at full opacity,
    /// except for a raster: outside its frame (where lens corrections can
    /// sample beyond the crop) a raster adds nothing, inverted or not, while
    /// an inverted mask is fully on there.
    fn inverts_in_place(&self) -> bool {
        (self.opacity - 1.).abs() < 1e-6
            && !matches!(
                self.shape,
                MaskShape::Bitmap(_) | MaskShape::DepthRange { .. }
            )
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum MaskShape {
    /// Full coverage everywhere, at every position: an adjustment of the whole
    /// photo kept apart from the global sliders, or the start of a mask that
    /// Subtract takes parts from. Releases before it can't read it, so an edit
    /// with one is saved as [`crate::model::saved_format::ENTIRE_IMAGE_SCHEMA`].
    EntireImage,
    Brush {
        strokes: Vec<BrushStroke>,
    },
    /// Full effect at `from`, none at `to`, with a smooth transition between.
    Linear {
        from: [f32; 2],
        to: [f32; 2],
    },
    /// An ellipse with radii as fractions of the long edge, rotated by `angle`
    /// degrees. `feather` (0–1) is the share of the radius that fades out.
    Radial {
        center: [f32; 2],
        radii: [f32; 2],
        angle: f32,
        feather: f32,
    },
    /// Colors near the sampled ones (Oklab of the developed display color): a
    /// click's color, or an area's (Lightroom's dragged box), up to five.
    /// `amount` (0–1) is Lightroom's Refine: lower selects fewer colors.
    ColorRange {
        samples: Vec<ColorSample>,
        amount: f32,
    },
    /// Display luminance between `low` and `high` (0–1), fading over `falloff`
    /// below and above.
    LuminanceRange {
        low: f32,
        high: f32,
        falloff: [f32; 2],
    },
    /// Coverage painted by a model or imported, stored once in the bitmap store and
    /// named by its content ID (see [`crate::storage::mask_assets`]).
    Bitmap(BitmapMask),
    /// Depth range `[low, high]` (`0` = Near, `1` = Far) fading linearly over
    /// `falloff` below and above, evaluated against a 16-bit normalized depth
    /// map stored in [`crate::storage::mask_assets`].
    DepthRange {
        low: f32,
        high: f32,
        falloff: [f32; 2],
        depth: BitmapMask,
    },
}
/// One Color Range sample: the Oklab color a click picked, or the main colors of
/// an area (Lightroom's dragged box), each of which selects as a click on it
/// would.
///
/// A click's sample is stored as a bare `[L, a, b]`, as every release has stored
/// it; an area's as `{"area": [[L, a, b], ...]}`, which releases before area
/// samples can't read, so they refuse the edit rather than drop the area
/// ([`MaskShape::has_area_samples`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredSample", into = "StoredSample")]
pub enum ColorSample {
    Point([f32; 3]),
    /// Up to [`MAX_AREA_COLORS`] colors, the most common first.
    Area(Vec<[f32; 3]>),
}
impl ColorSample {
    /// A click's sample.
    pub fn point(color: [f32; 3]) -> Self {
        Self::Point(color)
    }
    pub fn is_area(&self) -> bool {
        matches!(self, Self::Area(_))
    }
    /// The colors it selects near.
    pub fn colors(&self) -> &[[f32; 3]] {
        match self {
            Self::Point(c) => std::slice::from_ref(c),
            Self::Area(c) => c,
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum StoredSample {
    Point([f32; 3]),
    Area { area: Vec<[f32; 3]> },
}
impl From<StoredSample> for ColorSample {
    fn from(s: StoredSample) -> Self {
        match s {
            StoredSample::Point(color) => Self::Point(color),
            StoredSample::Area { area } => Self::Area(area),
        }
    }
}
impl From<ColorSample> for StoredSample {
    fn from(s: ColorSample) -> Self {
        match s {
            ColorSample::Point(color) => StoredSample::Point(color),
            ColorSample::Area(area) => StoredSample::Area { area },
        }
    }
}
/// Most colors an area sample keeps.
pub const MAX_AREA_COLORS: usize = 4;
/// Most samples a Color Range holds, as in Lightroom.
pub const MAX_COLOR_SAMPLES: usize = 5;
/// The sampling contract of a [`BitmapMask`]: its raster covers exactly the
/// camera-oriented default-crop image frame, normalised to `[0,1]²` before lens
/// correction, Transform, crop, straightening and flips; coverage is bilinear at
/// pixel centres, clamped at the raster's edge and zero outside the frame.
pub const BITMAP_SAMPLING: u32 = 1;
/// Raster coverage as a mask component.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct BitmapMask {
    /// Content ID of the 8-bit coverage raster.
    pub id: String,
    pub width: u32,
    pub height: u32,
    /// [`BITMAP_SAMPLING`] when it was made.
    pub sampling: u32,
    /// What made it, when a model did; not needed to render it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<BitmapSource>,
}
/// Which feature generated a raster, and from which inputs.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct BitmapSource {
    /// What made it: [`FEATURE_SUBJECT`] or [`FEATURE_SKY`], which masks saved
    /// before extensions record, or `<extension>/<generator>`, such as
    /// [`FEATURE_OBJECT`].
    pub feature: String,
    /// The model's id and the digest of its file.
    pub model: String,
    /// A hash of everything the model was given, for telling whether a regeneration
    /// would differ.
    pub input: String,
}
pub const FEATURE_SUBJECT: &str = "subject";
pub const FEATURE_SKY: &str = "sky";
pub const FEATURE_DEPTH: &str = "depth";
/// What the bundled AI masks extension's Object generator records: anything
/// picked on the photo with clicks and boxes. Named here so a saved Object
/// mask reads as one without the extension.
pub const FEATURE_OBJECT: &str = "rawmakase.ai-masks/object";
impl MaskShape {
    pub fn kind(&self) -> &'static str {
        match self {
            MaskShape::EntireImage => "Entire Image",
            MaskShape::Brush { .. } => "Brush",
            MaskShape::Linear { .. } => "Linear Gradient",
            MaskShape::Radial { .. } => "Radial Gradient",
            MaskShape::ColorRange { .. } => "Color Range",
            MaskShape::LuminanceRange { .. } => "Luminance Range",
            MaskShape::Bitmap(b) => match b.source.as_ref().map(|s| s.feature.as_str()) {
                Some(FEATURE_SUBJECT) => "Subject",
                Some(FEATURE_SKY) => "Sky",
                Some(FEATURE_OBJECT) => "Object",
                _ => "Bitmap",
            },
            MaskShape::DepthRange { .. } => "Depth Range",
        }
    }
    /// Whether it is a Color Range with an area sample, which releases before area
    /// samples can't read (`saved_format::schema_for`).
    pub fn has_area_samples(&self) -> bool {
        matches!(self, MaskShape::ColorRange { samples, .. } if samples.iter().any(ColorSample::is_area))
    }
    /// Whether the weight depends on the developed photo, not only on the position.
    pub fn is_range(&self) -> bool {
        matches!(
            self,
            MaskShape::ColorRange { .. } | MaskShape::LuminanceRange { .. }
        )
    }
}
/// One brush stroke: dabs along a path.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BrushStroke {
    pub points: Arc<[[f32; 2]]>,
    /// Fraction of the long edge.
    pub radius: f32,
    /// Share of the radius that fades out, 0–1.
    pub feather: f32,
    /// How much each dab adds, 0–1; overlapping dabs build up to `density`.
    pub flow: f32,
    /// Most weight the stroke reaches, 0–1.
    pub density: f32,
    /// Removes weight instead of adding it (Lightroom's Erase brush).
    pub erase: bool,
    /// Limits dabs to areas similar to the color under the brush centre (Auto Mask).
    pub auto_mask: bool,
}
/// How far a mask's relative Temp at ±1 (Lightroom's ±100) moves the photo's white
/// balance, in reciprocal kelvin.
pub const LOCAL_TEMP_RECIPROCAL: f32 = 50e-6;
/// The reciprocal temperature a mask's relative Temp at +1 warms a photo at `temperature`
/// kelvin to. It stops at the hottest white balance a recipe holds, so in a very cool
/// light each step of Temp is smaller than [`LOCAL_TEMP_RECIPROCAL`].
pub fn warmest_local_reciprocal(temperature: f32) -> f32 {
    (1. / temperature - LOCAL_TEMP_RECIPROCAL).max(1. / super::recipe::TEMPERATURE_MAX)
}
/// How far relative Temp at ±1 moves a photo at `temperature` kelvin, in reciprocal kelvin.
fn local_temp_step(temperature: f32) -> f32 {
    (1. / temperature - warmest_local_reciprocal(temperature)).max(0.)
}
/// How far a mask's relative Tint at ±1 moves the photo's, in tint units.
pub const LOCAL_TINT_UNITS: f32 = 50.;
/// The light in a mask, as a RAW photo's own Temperature (kelvin) and Tint name one:
/// the masked area renders with this white balance whatever the photo's is. Lightroom
/// has no such setting; its mask Temp and Tint are relative to the photo's.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MaskWhiteBalance {
    pub temperature: f32,
    pub tint: f32,
}
impl MaskWhiteBalance {
    pub fn validate(&self) -> Result<()> {
        use super::recipe::{TEMPERATURE_MAX, TEMPERATURE_MIN, TINT_LIMIT};
        // `contains` and `<=` are false for NaN.
        ensure!(
            (TEMPERATURE_MIN..=TEMPERATURE_MAX).contains(&self.temperature)
                && self.tint.abs() <= TINT_LIMIT,
            "Invalid mask white balance"
        );
        Ok(())
    }
    /// The relative Temp and Tint (±1) nearest to this light in a photo whose own white
    /// balance is `temperature` and `tint`, for Lightroom, which has only those. They are
    /// for a mask at `amount`: over 1 it multiplies relative sliders, but takes a light no
    /// further. A light further away than the sliders reach is held at their ends.
    pub fn relative_to(&self, temperature: f32, tint: f32, amount: f32) -> [f32; 2] {
        let over = amount.max(1.);
        let apart = 1. / temperature - 1. / self.temperature;
        [
            // At the hottest white balance a step is nothing, and so may `apart` be.
            if apart == 0. {
                0.
            } else {
                apart / local_temp_step(temperature)
            },
            (self.tint - tint) / LOCAL_TINT_UNITS,
        ]
        .map(|v| (v / over).clamp(-1., 1.))
    }
    /// The light relative Temp and Tint (±1, or beyond with an Amount over 100) make of a
    /// photo whose own white balance is `temperature` and `tint`, held to what a recipe
    /// may hold: the inverse of [`Self::relative_to`].
    pub fn from_relative(relative: [f32; 2], temperature: f32, tint: f32) -> Self {
        use super::recipe::{TEMPERATURE_MAX, TEMPERATURE_MIN, TINT_LIMIT};
        let reciprocal = (1. / temperature - relative[0] * local_temp_step(temperature))
            .clamp(1. / TEMPERATURE_MAX, 1. / TEMPERATURE_MIN);
        Self {
            temperature: (1. / reciprocal).clamp(TEMPERATURE_MIN, TEMPERATURE_MAX),
            tint: (tint + relative[1] * LOCAL_TINT_UNITS).clamp(-TINT_LIMIT, TINT_LIMIT),
        }
    }
}
/// A mask's adjustment. Sliders are Lightroom's divided by 100, except Exposure (EV),
/// Hue (degrees) and Temp/Tint (Lightroom's local ±100 as ±1).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct LocalAdjust {
    pub temperature: f32,
    pub tint: f32,
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub texture: f32,
    pub clarity: f32,
    pub dehaze: f32,
    pub hue: f32,
    pub saturation: f32,
    pub sharpness: f32,
    pub noise: f32,
    /// Lightroom's Color swatch: hue (0–1) and saturation (0–1).
    pub color: [f32; 2],
    /// Lightroom's mask Color Grading (Shadows, Midtones, Highlights, Global,
    /// Blending and Balance). Omitted at its default so masks without grading
    /// keep their earlier stored form.
    #[serde(
        default,
        skip_serializing_if = "crate::model::color_grading::ColorGrading::is_default"
    )]
    pub grading: crate::model::color_grading::ColorGrading,
    /// The mask's own light. While it is set, `temperature` and `tint` do nothing.
    /// RAW photos only: a rendered file has no kelvin scale and a monochrome one no
    /// white balance, so it changes nothing there. Omitted when unset so other masks
    /// keep their earlier stored form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub white_balance: Option<MaskWhiteBalance>,
    /// Lightroom's mask Grain, −1 to 1: added to the photo's own Grain Amount, whose
    /// Size and Roughness it shares. Omitted at 0 so other masks keep their earlier
    /// stored form.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub grain: f32,
}
fn is_zero(v: &f32) -> bool {
    *v == 0.
}
impl LocalAdjust {
    pub fn is_neutral(&self) -> bool {
        let mut a = *self;
        if a.color[1] == 0. {
            a.color = [0.; 2];
        }
        if a.grading.is_neutral() {
            a.grading = crate::model::color_grading::ColorGrading::default();
        }
        a == Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        let unit = |v: f32| v.is_finite() && v.abs() <= 1.;
        ensure!(
            [
                self.temperature,
                self.tint,
                self.contrast,
                self.highlights,
                self.shadows,
                self.whites,
                self.blacks,
                self.texture,
                self.clarity,
                self.dehaze,
                self.saturation,
                self.sharpness,
                self.noise,
                self.grain,
            ]
            .into_iter()
            .all(unit)
                && self.exposure.is_finite()
                && self.exposure.abs() <= 4.
                && self.hue.is_finite()
                && self.hue.abs() <= 180.
                && self
                    .color
                    .iter()
                    .all(|v| v.is_finite() && (0. ..=1.).contains(v)),
            "Invalid mask adjustment"
        );
        self.grading.validate()?;
        if let Some(light) = &self.white_balance {
            light.validate()?;
        }
        Ok(())
    }
}
fn position(p: &[f32; 2]) -> bool {
    p.iter().all(|v| v.is_finite() && v.abs() <= 4.)
}
fn unit(v: f32) -> bool {
    v.is_finite() && (0. ..=1.).contains(&v)
}
impl BrushStroke {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.points.is_empty()
                && self.points.len() <= MAX_POINTS
                && self.points.iter().all(position)
                && self.radius.is_finite()
                && (1e-4..=0.5).contains(&self.radius)
                && unit(self.feather)
                && unit(self.flow)
                && unit(self.density),
            "Invalid brush stroke"
        );
        Ok(())
    }
}
impl MaskShape {
    fn validate(&self) -> Result<()> {
        match self {
            MaskShape::EntireImage => {}
            MaskShape::Brush { strokes } => {
                ensure!(strokes.len() <= MAX_STROKES, "Too many brush strokes");
                strokes.iter().try_for_each(BrushStroke::validate)?;
            }
            MaskShape::Linear { from, to } => {
                ensure!(position(from) && position(to), "Invalid linear gradient")
            }
            MaskShape::Radial {
                center,
                radii,
                angle,
                feather,
            } => ensure!(
                position(center)
                    && radii
                        .iter()
                        .all(|r| r.is_finite() && (1e-4..=4.).contains(r))
                    && angle.is_finite()
                    && angle.abs() <= 360.
                    && unit(*feather),
                "Invalid radial gradient"
            ),
            MaskShape::ColorRange { samples, amount } => ensure!(
                !samples.is_empty()
                    && samples.len() <= MAX_COLOR_SAMPLES
                    && samples
                        .iter()
                        .all(|s| (1..=MAX_AREA_COLORS).contains(&s.colors().len())
                            && s.colors()
                                .iter()
                                .flatten()
                                .all(|v| v.is_finite() && v.abs() <= 2.))
                    && unit(*amount),
                "Invalid color range"
            ),
            MaskShape::LuminanceRange { low, high, falloff } => ensure!(
                unit(*low) && unit(*high) && low <= high && falloff.iter().all(|f| unit(*f)),
                "Invalid luminance range"
            ),
            MaskShape::Bitmap(b) => ensure!(
                crate::storage::bitmaps::Bitmap::is_valid_id(&b.id)
                    && (1..=crate::storage::mask_assets::MAX_SIDE).contains(&b.width)
                    && (1..=crate::storage::mask_assets::MAX_SIDE).contains(&b.height)
                    && b.sampling == BITMAP_SAMPLING,
                "Invalid bitmap mask"
            ),
            MaskShape::DepthRange {
                low,
                high,
                falloff,
                depth,
            } => ensure!(
                unit(*low)
                    && unit(*high)
                    && low <= high
                    && falloff.iter().all(|f| unit(*f))
                    && crate::storage::bitmaps::Bitmap::is_valid_id(&depth.id)
                    && (1..=crate::storage::mask_assets::MAX_SIDE).contains(&depth.width)
                    && (1..=crate::storage::mask_assets::MAX_SIDE).contains(&depth.height)
                    && depth.sampling == BITMAP_SAMPLING,
                "Invalid depth range"
            ),
        }
        Ok(())
    }
}
impl MaskGroup {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.components.len() <= MAX_COMPONENTS,
            "Too many mask components"
        );
        ensure!(
            self.amount.is_finite() && (0. ..=2.).contains(&self.amount),
            "Invalid mask amount"
        );
        ensure!(self.name.len() <= MAX_NAME_BYTES, "Mask name too long");
        for c in &self.components {
            ensure!(unit(c.opacity), "Invalid mask opacity");
            c.shape.validate()?;
        }
        crate::model::filters::validate_list(
            &self.filters,
            crate::model::filters::MAX_MASK_FILTERS,
        )?;
        self.curves.validate()?;
        ensure!(
            self.point_colors.len() <= crate::model::point_color::MAX_SWATCHES,
            "More than 8 Point Color swatches in a mask"
        );
        ensure!(
            self.point_colors
                .iter()
                .all(crate::model::point_color::PointColor::is_valid),
            "Invalid Point Color swatch in a mask"
        );
        self.adjust.validate()
    }
    /// Whether the mask renders built-in adjustments or curves at all: visible,
    /// with components, positive amount, and a non-neutral built-in adjustment,
    /// a non-identity curve or a Point Color swatch that changes the picture.
    ///
    /// Extension filters attached to this mask are resolved separately by the
    /// engine's single active-mask selector so missing or skipped filters never
    /// allocate mask slots or shift built-in mask indices.
    pub fn is_active(&self) -> bool {
        !self.hidden
            && !self.components.is_empty()
            && self.amount > 0.
            && (!self.adjust.is_neutral()
                || !self.curves.is_identity()
                || self.point_colors.iter().any(|p| p.renders()))
    }
    /// Whether this mask group stores any extension filter instances (enabled or disabled).
    pub fn has_saved_filters(&self) -> bool {
        !self.filters.is_empty()
    }
    /// Whether this mask group has at least one enabled extension filter instance.
    pub fn has_enabled_filters(&self) -> bool {
        self.filters.iter().any(|f| f.enabled)
    }
    /// What the mask is made of, as the Masking panel names its first part:
    /// "Radial Gradient", "Subject". An unnamed mask goes by it
    /// ([`display_names`]), and a new one is named by it ([`new_name`]).
    pub fn kind(&self) -> &'static str {
        self.components.first().map_or("Mask", |c| c.shape.kind())
    }
}
/// The names the mask list, History and Sync show for `groups`, in order:
/// each mask's own name, or for a mask saved without one (by a release before
/// masks were named when made), its kind, numbered after the masks before it
/// that go by the same name: "Radial Gradient", "Radial Gradient 2". A worked
/// out name never takes a name a mask holds, so two masks never show alike
/// unless the user named them so.
///
/// Only an unnamed mask's name can change by itself, when an earlier unnamed
/// mask of its kind is deleted; Sync saves the name a copy matched by
/// ([`crate::model::settings_groups::transfer`]).
pub fn display_names(groups: &[MaskGroup]) -> Vec<String> {
    let taken: Vec<&str> = groups
        .iter()
        .filter(|g| !g.name.is_empty())
        .map(|g| g.name.as_str())
        .collect();
    let mut worked_out: Vec<String> = Vec::new();
    groups
        .iter()
        .map(|g| {
            if !g.name.is_empty() {
                return g.name.clone();
            }
            let name = numbered(g.kind(), |n| {
                taken.contains(&n) || worked_out.iter().any(|w| w == n)
            });
            worked_out.push(name.clone());
            name
        })
        .collect()
}
/// The name of the mask at `index` of `groups`, as [`display_names`] gives it.
///
/// # Panics
///
/// When `index` is not a mask of `groups`.
pub fn display_name(groups: &[MaskGroup], index: usize) -> String {
    display_names(groups).swap_remove(index)
}
/// The name a new mask made of `kind` ([`MaskShape::kind`]) is saved with
/// among `groups`: the kind, numbered when a mask of `groups` goes by it
/// already ("Brush", "Brush 2"). Saved as a name the user typed, it never
/// changes by itself, so a later Sync finds the mask by it.
pub fn new_name(groups: &[MaskGroup], kind: &str) -> String {
    let shown = display_names(groups);
    numbered(kind, |n| shown.iter().any(|s| s == n))
}
/// `base`, or `base` numbered from 2, whichever comes first that is not `taken`.
fn numbered(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|name| !taken(name))
        .expect("an unused number")
}
/// Why a photo takes no more masks: it holds [`MAX_GROUPS`] already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MasksFull;

impl MasksFull {
    /// The sentence to show the user.
    pub fn message(self) -> String {
        format!("A photo holds up to {MAX_GROUPS} masks")
    }
}

impl std::fmt::Display for MasksFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for MasksFull {}

/// Whether `groups` has room for another mask, made new or as a copy. It
/// answers ahead, for a control's state or an early refusal: what adds a
/// mask is [`add_mask`] or [`duplicate`], which refuse by it themselves.
pub fn room_for_another(groups: &[MaskGroup]) -> Result<(), MasksFull> {
    if groups.len() < MAX_GROUPS {
        Ok(())
    } else {
        Err(MasksFull)
    }
}
/// Puts `group` after the masks of `groups` and returns its index, or
/// refuses, changing nothing, when `groups` has no room for another mask
/// ([`room_for_another`]).
pub fn add_mask(groups: &mut Vec<MaskGroup>, group: MaskGroup) -> Result<usize, MasksFull> {
    room_for_another(groups)?;
    groups.push(group);
    Ok(groups.len() - 1)
}
/// Why a mask takes no more components: it holds [`MAX_COMPONENTS`] already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComponentsFull;

impl ComponentsFull {
    /// The sentence to show the user.
    pub fn message(self) -> String {
        format!("A mask holds up to {MAX_COMPONENTS} components")
    }
}

impl std::fmt::Display for ComponentsFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for ComponentsFull {}

impl MaskGroup {
    /// Gives the mask the light its relative Temp and Tint make of a photo at
    /// `temperature` and `tint`, so the photo looks the same. Amount multiplies relative
    /// sliders but takes a light no further than itself, so an Amount over 100 goes into
    /// the light. A mask with a light keeps it.
    pub fn use_kelvin(&mut self, temperature: f32, tint: f32) {
        if self.adjust.white_balance.is_some() {
            return;
        }
        let over = self.amount.max(1.);
        let relative = [self.adjust.temperature, self.adjust.tint].map(|v| v * over);
        self.set_light(MaskWhiteBalance::from_relative(relative, temperature, tint));
    }
    /// Gives the mask `light`, which takes the place of its relative Temp and Tint.
    pub fn set_light(&mut self, light: MaskWhiteBalance) {
        self.adjust.temperature = 0.;
        self.adjust.tint = 0.;
        self.adjust.white_balance = Some(light);
    }
    /// Gives a mask with a light the nearest relative Temp and Tint in its place, for a
    /// photo at `temperature` and `tint`.
    pub fn use_relative(&mut self, temperature: f32, tint: f32) {
        if let Some(light) = self.adjust.white_balance.take() {
            [self.adjust.temperature, self.adjust.tint] =
                light.relative_to(temperature, tint, self.amount);
        }
    }
    /// Whether the mask has room for another component. It answers ahead,
    /// for a control's state or an early refusal: what adds a component is
    /// [`MaskGroup::add_component`], which refuses by it itself.
    pub fn room_for_another(&self) -> Result<(), ComponentsFull> {
        if self.components.len() < MAX_COMPONENTS {
            Ok(())
        } else {
            Err(ComponentsFull)
        }
    }
    /// This mask with only its component at `index`, as that component covers
    /// the photo by itself: with its own inversion and opacity, but not
    /// subtracted from or intersected with the others, nor inverted with them.
    pub fn only_component(&self, index: usize) -> Option<Self> {
        let component = MaskComponent {
            op: MaskOp::Add,
            invert_after: false,
            ..self.components.get(index)?.clone()
        };
        Some(Self {
            components: vec![component],
            invert: false,
            ..self.clone()
        })
    }
    /// Puts `component` after the mask's components and returns its index,
    /// or refuses, changing nothing, when the mask has no room for another
    /// ([`MaskGroup::room_for_another`]). When the mask is inverted, the
    /// inversion is folded into the existing components first so `component`
    /// acts on the visible inverted mask rather than before the inversion.
    pub fn add_component(&mut self, component: MaskComponent) -> Result<usize, ComponentsFull> {
        self.room_for_another()?;
        self.absorb_invert();
        self.components.push(component);
        Ok(self.components.len() - 1)
    }
    /// Removes the component at `index`, keeping any inversion boundary that
    /// followed it on the remaining components before it (or on the mask itself
    /// when it becomes the end).
    pub fn remove_component(&mut self, index: usize) -> Option<MaskComponent> {
        if index >= self.components.len() {
            return None;
        }
        let removed = self.components.remove(index);
        if removed.invert_after && index > 0 {
            self.components[index - 1].invert_after ^= true;
        }
        // An Intersect left first would take its coverage from nothing and
        // select nothing. Folding an inversion turns later Adds into
        // Intersects (De Morgan), so removing the first part must leave the
        // next one adding what it shows.
        if index == 0
            && let Some(first) = self.components.first_mut()
            && first.op == MaskOp::Intersect
        {
            first.op = MaskOp::Add;
        }
        self.normalize_inverts();
        Some(removed)
    }
    /// Folds a mask-level `invert` into the existing components so a component
    /// appended after them acts on the visible inverted mask.
    fn absorb_invert(&mut self) {
        if !self.invert || self.components.is_empty() {
            return;
        }
        self.invert = false;
        // A single full-opacity Add component inverts directly onto itself,
        // matching Background and avoiding an extra inversion boundary.
        if self.components.len() == 1
            && self.components[0].op == MaskOp::Add
            && self.components[0].inverts_in_place()
            && !self.components[0].invert_after
        {
            self.components[0].invert ^= true;
            return;
        }
        // Full-opacity Add/Intersect chains invert exactly by De Morgan's law
        // (1 - max(a, b) = min(1 - a, 1 - b) and vice versa), keeping every
        // component row self-explanatory without needing `invert_after`.
        let can_demorgan = self.components[0].op == MaskOp::Add
            && self.components.iter().all(|c| {
                !c.invert_after
                    && c.inverts_in_place()
                    && matches!(c.op, MaskOp::Add | MaskOp::Intersect)
            });
        if can_demorgan {
            for (i, c) in self.components.iter_mut().enumerate() {
                c.invert ^= true;
                if i > 0 {
                    c.op = match c.op {
                        MaskOp::Add => MaskOp::Intersect,
                        MaskOp::Intersect => MaskOp::Add,
                        MaskOp::Subtract => unreachable!(),
                    };
                }
            }
            return;
        }
        // Otherwise (Subtract or partial opacity), invert the accumulated
        // weight right after the last existing component.
        if let Some(last) = self.components.last_mut() {
            last.invert_after ^= true;
        }
    }
    /// Simplifies `invert_after` when it sits on the first full-opacity Add
    /// component or on the last component (where it is equivalent to
    /// `self.invert`).
    fn normalize_inverts(&mut self) {
        if self.components.is_empty() {
            self.invert = false;
            return;
        }
        if let Some(first) = self.components.first_mut()
            && first.invert_after
            && first.op == MaskOp::Add
            && first.inverts_in_place()
        {
            first.invert ^= true;
            first.invert_after = false;
        }
        if let Some(last) = self.components.last_mut()
            && last.invert_after
        {
            last.invert_after = false;
            self.invert ^= true;
        }
    }
}
/// Puts a copy of mask `index` right after it and returns the copy's index,
/// or refuses, changing nothing, when `groups` has no room for another mask
/// ([`room_for_another`]). The copy is named as the mask shows
/// ([`display_names`]), with " copy" appended, numbered from 2 when a mask
/// goes by that already ("A copy 2"), so Sync tells the copies apart. The
/// name is cut short first where it would pass [`MAX_NAME_BYTES`].
///
/// # Panics
///
/// When `index` is not a mask of `groups`, whether or not it has room.
pub fn duplicate(groups: &mut Vec<MaskGroup>, index: usize) -> Result<usize, MasksFull> {
    assert!(
        index < groups.len(),
        "no mask {index} among {}",
        groups.len()
    );
    room_for_another(groups)?;
    let mut copy = groups[index].clone();
    // Another mask: the edit session gives it an identity of its own, and any
    // attached extension filters receive fresh instance IDs while keeping seeds.
    copy.id = None;
    copy.filters = crate::model::filters::clone_with_fresh_ids(&copy.filters);
    const SUFFIX: &str = " copy";
    let shown = display_names(groups);
    let taken = |n: &str| shown.iter().any(|s| s == n);
    // Cut short to leave room for " copy", and for its number where one is
    // needed: fewer than 100 masks, so " 99" at most.
    let copy_of = |room: usize| {
        let name = &shown[index];
        format!(
            "{}{SUFFIX}",
            cut(name, MAX_NAME_BYTES - SUFFIX.len() - room)
        )
    };
    copy.name = match copy_of(0) {
        free if !taken(&free) => free,
        _ => numbered(&copy_of(" 99".len()), taken),
    };
    groups.insert(index + 1, copy);
    Ok(index + 1)
}
/// `name` as a mask holds it: cut to [`MAX_NAME_BYTES`] at a character's
/// start, with no white space left at the end of a cut. Rename, the XMP
/// import and the mask generators keep a longer name this way rather than
/// refuse it. A name that fits is kept as it is: one saved by an earlier
/// release fits already, as those stopped at 64 characters, at most 256
/// bytes.
pub fn fit_name(name: &str) -> &str {
    let fit = cut(name, MAX_NAME_BYTES);
    if fit.len() < name.len() {
        fit.trim_end()
    } else {
        fit
    }
}
/// `name` cut to at most `bytes` bytes, at a character's start.
fn cut(name: &str, bytes: usize) -> &str {
    &name[..name.floor_char_boundary(bytes)]
}
/// The content IDs of the rasters `groups` refer to (both coverage bitmaps and
/// depth maps), in order, with repeats.
pub fn bitmap_ids(groups: &[MaskGroup]) -> impl Iterator<Item = &str> {
    groups
        .iter()
        .flat_map(|g| &g.components)
        .filter_map(|c| match &c.shape {
            MaskShape::Bitmap(b) => Some(b.id.as_str()),
            MaskShape::DepthRange { depth, .. } => Some(depth.id.as_str()),
            _ => None,
        })
}
impl MaskGroup {
    /// Whether any component is a raster (coverage bitmap or depth map), which
    /// belongs to the photo it was made from and cannot travel in a preset or
    /// to another photo.
    pub fn has_raster(&self) -> bool {
        self.components
            .iter()
            .any(|c| matches!(c.shape, MaskShape::Bitmap(_) | MaskShape::DepthRange { .. }))
    }
}
/// The 8-bit coverage rasters `groups` refer to, as they describe them: content ID, width, height.
pub fn bitmap_refs(groups: &[MaskGroup]) -> impl Iterator<Item = (&str, u32, u32)> {
    groups
        .iter()
        .flat_map(|g| &g.components)
        .filter_map(|c| match &c.shape {
            MaskShape::Bitmap(b) => Some((b.id.as_str(), b.width, b.height)),
            _ => None,
        })
}
/// The 16-bit depth maps `groups` refer to, as they describe them: content ID, width, height.
pub fn depth_refs(groups: &[MaskGroup]) -> impl Iterator<Item = (&str, u32, u32)> {
    groups
        .iter()
        .flat_map(|g| &g.components)
        .filter_map(|c| match &c.shape {
            MaskShape::DepthRange { depth, .. } => {
                Some((depth.id.as_str(), depth.width, depth.height))
            }
            _ => None,
        })
}
pub fn validate(groups: &[MaskGroup]) -> Result<()> {
    ensure!(groups.len() <= MAX_GROUPS, "Too many masks");
    groups.iter().try_for_each(MaskGroup::validate)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A raster is named by what made it, whether or not that is installed:
    /// Subject, Sky and Object by their provenance, any other as a raster.
    #[test]
    fn a_rasters_kind_is_named_by_its_provenance() {
        let raster = |feature: Option<&str>| {
            MaskShape::Bitmap(BitmapMask {
                id: "r".into(),
                width: 1,
                height: 1,
                sampling: BITMAP_SAMPLING,
                source: feature.map(|feature| BitmapSource {
                    feature: feature.into(),
                    model: String::new(),
                    input: String::new(),
                }),
            })
            .kind()
        };
        assert_eq!(raster(Some(FEATURE_SUBJECT)), "Subject");
        assert_eq!(raster(Some(FEATURE_SKY)), "Sky");
        assert_eq!(raster(Some(FEATURE_OBJECT)), "Object");
        assert_eq!(raster(Some("dev.example/blob")), "Bitmap");
        assert_eq!(raster(None), "Bitmap");
    }

    fn named(name: &str) -> MaskGroup {
        MaskGroup {
            name: name.into(),
            ..Default::default()
        }
    }
    fn names(groups: &[MaskGroup]) -> Vec<String> {
        display_names(groups)
    }
    fn of(name: &str, shape: MaskShape) -> MaskGroup {
        MaskGroup {
            name: name.into(),
            components: vec![MaskComponent::new(shape)],
            ..Default::default()
        }
    }
    fn radial() -> MaskShape {
        MaskShape::Radial {
            center: [0.5; 2],
            radii: [0.3; 2],
            angle: 0.,
            feather: 0.5,
        }
    }
    fn brush() -> MaskShape {
        MaskShape::Brush { strokes: vec![] }
    }

    /// A mask saved without a name, by a release before masks were named
    /// when made, goes by its kind, numbered among those before it, and
    /// never by a name another mask holds.
    #[test]
    fn an_unnamed_mask_shows_by_its_kind() {
        let groups = [
            of("", radial()),
            of("Sky", brush()),
            of("", brush()),
            of("", radial()),
            of("Brush 2", brush()),
            of("", brush()),
            named(""),
        ];
        assert_eq!(
            names(&groups),
            [
                "Radial Gradient",
                "Sky",
                "Brush",
                "Radial Gradient 2",
                "Brush 2",
                "Brush 3",
                "Mask"
            ]
        );
        assert_eq!(display_name(&groups, 3), "Radial Gradient 2");
    }
    /// A new mask is named by its kind, numbered past every name the photo's
    /// masks show, whether saved or worked out.
    #[test]
    fn a_new_mask_is_named_by_its_kind() {
        assert_eq!(new_name(&[], "Radial Gradient"), "Radial Gradient");
        let groups = [of("Radial Gradient", radial()), of("", radial())];
        assert_eq!(new_name(&groups, "Radial Gradient"), "Radial Gradient 3");
        assert_eq!(new_name(&groups, "Brush"), "Brush");
    }
    /// A name is cut only past [`MAX_NAME_BYTES`], at a character's start.
    /// The longest name an earlier release saved, 64 characters of four
    /// bytes, still validates and is left whole.
    #[test]
    fn a_name_is_cut_only_past_the_longest_a_mask_holds() {
        let ascii = "a".repeat(MAX_NAME_BYTES);
        assert_eq!(fit_name(&ascii), ascii);
        assert_eq!(fit_name(&format!("{ascii}b")), ascii);
        let across = format!("{}é", "a".repeat(MAX_NAME_BYTES - 1));
        assert_eq!(fit_name(&across), &across[..MAX_NAME_BYTES - 1]);
        let saved = named(&"😀".repeat(64));
        assert_eq!(saved.name.len(), MAX_NAME_BYTES);
        assert!(saved.validate().is_ok());
        assert_eq!(fit_name(&saved.name), saved.name);
    }
    /// A cut that ends on white space leaves none at the end; a name that
    /// fits keeps its own.
    #[test]
    fn a_cut_ending_on_a_space_leaves_none_at_the_end() {
        let spaced = format!("{} b", "a".repeat(MAX_NAME_BYTES - 1));
        assert_eq!(fit_name(&spaced), "a".repeat(MAX_NAME_BYTES - 1));
        assert_eq!(fit_name("Sky "), "Sky ");
    }
    #[test]
    fn a_duplicate_goes_after_its_mask_named_as_a_copy() {
        let mut groups = vec![named("A"), named(""), named("C")];
        groups[0].adjust.exposure = 0.5;
        assert_eq!(duplicate(&mut groups, 0), Ok(1));
        assert_eq!(groups[1].adjust.exposure, 0.5);
        assert_eq!(names(&groups), ["A", "A copy", "Mask", "C"]);
        // An unnamed mask's copy is named as the mask shows.
        assert_eq!(duplicate(&mut groups, 2), Ok(3));
        assert_eq!(names(&groups), ["A", "A copy", "Mask", "Mask copy", "C"]);
        assert_eq!(groups[3].name, "Mask copy");
    }
    #[test]
    fn a_duplicate_never_passes_the_mask_limit() {
        let mut groups = vec![named("A"); MAX_GROUPS - 1];
        assert_eq!(duplicate(&mut groups, 0), Ok(1));
        let full = groups.clone();
        assert_eq!(room_for_another(&groups), Err(MasksFull));
        assert_eq!(duplicate(&mut groups, 0), Err(MasksFull));
        assert_eq!(groups, full, "nothing changed");
        assert_eq!(MasksFull.to_string(), "A photo holds up to 16 masks");
        validate(&groups).unwrap();
    }
    /// A mask's identity in the edit session is never saved, and masks
    /// alike but for it are equal; a copy is another mask, with none.
    #[test]
    fn a_masks_identity_is_neither_saved_nor_compared() {
        let mut a = named("A");
        a.id = Some(MaskId::new(1, std::num::NonZeroU64::new(7).unwrap()));
        assert_eq!(a, named("A"));
        let saved = serde_json::to_value(&a).unwrap();
        assert_eq!(saved, serde_json::to_value(named("A")).unwrap());
        assert_eq!(serde_json::from_value::<MaskGroup>(saved).unwrap().id, None);
        let mut groups = vec![a.clone()];
        duplicate(&mut groups, 0).unwrap();
        assert_eq!((groups[0].id, groups[1].id), (a.id, None));
    }
    #[test]
    fn a_mask_is_added_last_up_to_the_limit() {
        let mut groups = vec![named("A"); MAX_GROUPS - 2];
        assert_eq!(add_mask(&mut groups, named("B")), Ok(MAX_GROUPS - 2));
        assert_eq!(add_mask(&mut groups, named("C")), Ok(MAX_GROUPS - 1));
        assert_eq!(names(&groups)[MAX_GROUPS - 2..], ["B", "C"]);
        let full = groups.clone();
        assert_eq!(add_mask(&mut groups, named("D")), Err(MasksFull));
        assert_eq!(groups, full, "nothing changed");
        validate(&groups).unwrap();
    }
    #[test]
    fn a_component_is_added_last_up_to_the_limit() {
        let radial = |angle| {
            MaskComponent::new(MaskShape::Radial {
                center: [0.5; 2],
                radii: [0.2; 2],
                angle,
                feather: 0.5,
            })
        };
        let mut group = named("A");
        for k in 0..MAX_COMPONENTS {
            assert_eq!(group.add_component(radial(k as f32)), Ok(k));
        }
        assert_eq!(group.components[1], radial(1.));
        let full = group.clone();
        assert_eq!(group.add_component(radial(0.)), Err(ComponentsFull));
        assert_eq!(group, full, "nothing changed");
        group.validate().unwrap();
    }
    #[test]
    fn a_mask_has_room_for_components_up_to_the_limit() {
        let mut group = named("A");
        group.components = vec![
            MaskComponent::new(MaskShape::Linear {
                from: [0.; 2],
                to: [1.; 2],
            });
            MAX_COMPONENTS - 1
        ];
        assert_eq!(group.room_for_another(), Ok(()));
        group.components.push(group.components[0].clone());
        assert_eq!(group.room_for_another(), Err(ComponentsFull));
        assert_eq!(
            ComponentsFull.to_string(),
            "A mask holds up to 32 components"
        );
    }
    /// A stale index is a caller's mistake whether or not the photo is full.
    #[test]
    #[should_panic]
    fn a_duplicate_of_a_mask_not_there_panics_on_a_full_photo_too() {
        let mut groups = vec![named("A"); MAX_GROUPS];
        let _ = duplicate(&mut groups, MAX_GROUPS);
    }

    /// A name at the limit, as renaming keeps 64 four-byte characters,
    /// still leaves a valid copy.
    #[test]
    fn a_duplicate_of_a_name_at_the_limit_stays_valid() {
        let mut groups = vec![named(&"😀".repeat(64))];
        assert_eq!(groups[0].name.len(), 256);
        validate(&groups).unwrap();
        duplicate(&mut groups, 0).unwrap();
        validate(&groups).unwrap();
        assert_eq!(groups[1].name, format!("{} copy", "😀".repeat(62)));
    }

    /// Copies of one mask are numbered, so no two share a name.
    #[test]
    fn copies_of_one_mask_are_numbered() {
        let mut groups = vec![named("A")];
        duplicate(&mut groups, 0).unwrap();
        duplicate(&mut groups, 0).unwrap();
        duplicate(&mut groups, 2).unwrap();
        assert_eq!(
            display_names(&groups),
            ["A", "A copy 2", "A copy", "A copy copy"]
        );
        let mut full = vec![named(&"😀".repeat(64))];
        duplicate(&mut full, 0).unwrap();
        duplicate(&mut full, 0).unwrap();
        validate(&full).unwrap();
        assert_eq!(full[1].name, format!("{} copy 2", "😀".repeat(62)));
    }

    #[test]
    fn masks_keep_their_stored_form() {
        let stroke = BrushStroke {
            points: vec![[0.1, 0.2]].into(),
            radius: 0.05,
            feather: 0.5,
            flow: 1.,
            density: 1.,
            erase: false,
            auto_mask: true,
        };
        let mut group = MaskGroup {
            name: "Sky".into(),
            components: [
                MaskShape::Brush {
                    strokes: vec![stroke],
                },
                MaskShape::Linear {
                    from: [0., 0.],
                    to: [0., 0.5],
                },
                MaskShape::Radial {
                    center: [0.5, 0.5],
                    radii: [0.25, 0.5],
                    angle: 0.,
                    feather: 0.5,
                },
                MaskShape::ColorRange {
                    samples: vec![
                        ColorSample::point([0.5, 0., 0.]),
                        ColorSample::Area(vec![[0.5, 0.25, 0.], [0.25, 0., 0.125]]),
                    ],
                    amount: 0.5,
                },
                MaskShape::LuminanceRange {
                    low: 0.,
                    high: 0.5,
                    falloff: [0., 0.25],
                },
                MaskShape::EntireImage,
            ]
            .map(MaskComponent::new)
            .into(),
            ..Default::default()
        };
        group.components[1].op = MaskOp::Subtract;
        group.adjust.exposure = 0.5;
        let json = serde_json::to_value(&group).unwrap();
        let component = |op: &str, shape: serde_json::Value| serde_json::json!({"op": op, "invert": false, "opacity": 1.0, "shape": shape});
        let adjust = serde_json::json!({
            "temperature": 0.0, "tint": 0.0, "exposure": 0.5, "contrast": 0.0,
            "highlights": 0.0, "shadows": 0.0, "whites": 0.0, "blacks": 0.0,
            "texture": 0.0, "clarity": 0.0, "dehaze": 0.0, "hue": 0.0,
            "saturation": 0.0, "sharpness": 0.0, "noise": 0.0, "color": [0.0, 0.0],
        });
        let expected = serde_json::json!({
            "name": "Sky",
            "components": [
                component("Add", serde_json::json!({"Brush": {"strokes": [{
                    "points": [[0.1_f32, 0.2_f32]], "radius": 0.05_f32, "feather": 0.5,
                    "flow": 1.0, "density": 1.0, "erase": false, "auto_mask": true,
                }]}})),
                component("Subtract", serde_json::json!({"Linear": {"from": [0.0, 0.0], "to": [0.0, 0.5]}})),
                component("Add", serde_json::json!({"Radial": {
                    "center": [0.5, 0.5], "radii": [0.25, 0.5], "angle": 0.0, "feather": 0.5,
                }})),
                component("Add", serde_json::json!({"ColorRange": {"samples": [
                    [0.5, 0.0, 0.0],
                    {"area": [[0.5, 0.25, 0.0], [0.25, 0.0, 0.125]]},
                ], "amount": 0.5}})),
                component("Add", serde_json::json!({"LuminanceRange": {
                    "low": 0.0, "high": 0.5, "falloff": [0.0, 0.25],
                }})),
                component("Add", serde_json::json!("EntireImage")),
            ],
            "invert": false,
            "amount": 1.0,
            "adjust": adjust,
            "hidden": false,
        });
        assert_eq!(json, expected);
        assert_eq!(serde_json::from_value::<MaskGroup>(json).unwrap(), group);
        assert!(validate(&[group]).is_ok());
        // A group saved with only some settings takes the defaults; unknown ones fail.
        let stored: MaskGroup = serde_json::from_str(r#"{"name": "Old"}"#).unwrap();
        assert_eq!(
            (stored.amount, stored.hidden, stored.adjust),
            (1., false, LocalAdjust::default())
        );
        assert!(serde_json::from_str::<MaskGroup>(r#"{"unknown": 1}"#).is_err());
        assert!(serde_json::from_str::<LocalAdjust>(r#"{"unknown": 1}"#).is_err());
    }

    #[test]
    fn local_adjust_grading_omits_default_and_ignores_dormant_values_for_neutrality() {
        use crate::model::color_grading::ColorGrading;
        let mut a = LocalAdjust::default();
        assert!(a.is_neutral());
        assert!(serde_json::to_value(a).unwrap().get("grading").is_none());

        // Dormant hue, blending and balance stay neutral so a mask isn't falsely
        // activated, yet they still serialize so the user's wheel position persists.
        a.grading.shadows[0] = 0.5;
        a.grading.blending = 0.75;
        a.grading.balance = -0.25;
        assert!(a.is_neutral());
        let json = serde_json::to_value(a).unwrap();
        assert!(json.get("grading").is_some());
        assert_eq!(serde_json::from_value::<LocalAdjust>(json).unwrap(), a);

        // Non-zero saturation or luminance makes it active.
        a.grading.shadows[1] = 0.2;
        assert!(!a.is_neutral());
        a.validate().unwrap();

        a.grading = ColorGrading {
            blending: 1.5,
            ..Default::default()
        };
        assert!(a.validate().is_err());
    }

    #[test]
    fn a_mask_light_is_omitted_when_unset_and_validated() {
        let mut a = LocalAdjust::default();
        assert!(
            serde_json::to_value(a)
                .unwrap()
                .get("white_balance")
                .is_none()
        );
        let light = |temperature, tint| Some(MaskWhiteBalance { temperature, tint });
        a.white_balance = light(3200., 8.);
        assert!(!a.is_neutral());
        a.validate().unwrap();
        let json = serde_json::to_value(a).unwrap();
        assert_eq!(serde_json::from_value::<LocalAdjust>(json).unwrap(), a);
        for bad in [
            light(1000., 0.),
            light(60000., 0.),
            light(f32::NAN, 0.),
            light(5000., 151.),
            light(5000., f32::NAN),
        ] {
            a.white_balance = bad;
            assert!(a.validate().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_mask_light_has_a_nearest_relative_setting() {
        let light = MaskWhiteBalance {
            temperature: 5000.,
            tint: 10.,
        };
        assert_eq!(light.relative_to(5000., 10., 1.), [0.; 2]);
        let [temp, tint] = light.relative_to(5500., -15., 1.);
        assert!((temp + 0.3636).abs() < 1e-3, "{temp}");
        assert!((tint - 0.5).abs() < 1e-6, "{tint}");
        // Past the sliders' reach: tungsten in a daylight photo.
        let tungsten = MaskWhiteBalance {
            temperature: 2800.,
            tint: 0.,
        };
        assert_eq!(tungsten.relative_to(6500., 0., 1.), [-1., 0.]);
    }

    /// Switching a mask between relative and kelvin keeps its light.
    #[test]
    fn a_mask_switches_between_relative_and_kelvin() {
        for amount in [0.5, 1., 1.6] {
            let mut mask = MaskGroup {
                amount,
                ..Default::default()
            };
            mask.adjust.temperature = 0.4;
            mask.adjust.tint = -0.2;
            let relative = mask.clone();
            mask.use_kelvin(5000., 10.);
            let light = mask.adjust.white_balance.expect("a light");
            assert!(light.temperature > 5000. && light.tint < 10., "{light:?}");
            assert_eq!([mask.adjust.temperature, mask.adjust.tint], [0.; 2]);
            mask.use_kelvin(3000., 0.);
            assert_eq!(mask.adjust.white_balance, Some(light), "kept");
            mask.use_relative(5000., 10.);
            assert_eq!(mask.adjust.white_balance, None);
            assert!((mask.adjust.temperature - 0.4).abs() < 1e-3);
            assert!((mask.adjust.tint + 0.2).abs() < 1e-5);
            mask.adjust = relative.adjust;
            assert_eq!(mask, relative);
        }
        // An Amount over 100 reaches past the sliders' ends; the way back keeps them.
        let mut strong = MaskGroup {
            amount: 2.,
            ..Default::default()
        };
        strong.adjust.temperature = -0.8;
        strong.adjust.tint = 0.8;
        strong.use_kelvin(5000., 0.);
        strong.use_relative(5000., 0.);
        assert!((strong.adjust.temperature + 0.8).abs() < 1e-3);
        assert!((strong.adjust.tint - 0.8).abs() < 1e-3);
        // In a very cool photo relative Temp reaches less far, and none at the hottest.
        for (at, relative) in [(20000., 0.6), (20000., -0.6), (50000., 0.)] {
            let mut mask = MaskGroup::default();
            mask.adjust.temperature = relative;
            mask.use_kelvin(at, 0.);
            mask.use_relative(at, 0.);
            let back = mask.adjust.temperature;
            assert!((back - relative).abs() < 1e-3, "{at} K: {back}");
        }
        let mut hottest = MaskGroup::default();
        hottest.adjust.temperature = -0.5;
        hottest.use_kelvin(50000., 0.);
        assert_eq!(hottest.adjust.white_balance.unwrap().temperature, 50000.);
        // Past the hottest and coldest light a recipe holds.
        for (relative, at) in [(1., 40000.), (-1., 2000.)] {
            let light = MaskWhiteBalance::from_relative([relative; 2], at, 140. * relative);
            light.validate().unwrap();
        }
    }

    #[test]
    fn mask_point_color_and_grain_are_omitted_when_unset_and_validated() {
        use crate::model::point_color::{MAX_SWATCHES, PointColor, visualize_range};
        let mut mask = MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.; 2],
                to: [1.; 2],
            })],
            ..Default::default()
        };
        let stored = serde_json::to_value(&mask).unwrap();
        assert!(stored.get("point_colors").is_none() && stored["adjust"].get("grain").is_none());

        // A swatch that moves nothing renders nothing until it shows its selection.
        let still = PointColor::sampled([1.5, 0.6, 0.3]);
        mask.point_colors = vec![still];
        assert!(!mask.is_active());
        mask.point_colors = visualize_range(&[still], 0).unwrap();
        assert!(mask.is_active());
        mask.point_colors = vec![PointColor {
            variance: 0.2,
            ..still
        }];
        assert!(mask.is_active());
        let json = serde_json::to_value(&mask).unwrap();
        assert_eq!(serde_json::from_value::<MaskGroup>(json).unwrap(), mask);
        mask.validate().unwrap();
        mask.point_colors = vec![still; MAX_SWATCHES + 1];
        assert!(mask.validate().is_err());
        mask.point_colors = vec![PointColor { range: 2., ..still }];
        assert!(mask.validate().is_err());

        mask.point_colors.clear();
        mask.adjust.grain = -0.3;
        assert!(mask.is_active());
        mask.validate().unwrap();
        mask.adjust.grain = 1.5;
        assert!(mask.validate().is_err());
    }

    #[test]
    fn validation_keeps_its_limits() {
        let line = || {
            MaskComponent::new(MaskShape::Linear {
                from: [0.; 2],
                to: [1.; 2],
            })
        };
        let mut group = MaskGroup {
            components: vec![line(); 32],
            ..Default::default()
        };
        assert!(group.validate().is_ok());
        group.components.push(line());
        assert!(group.validate().is_err());
        assert!(validate(&vec![MaskGroup::default(); 16]).is_ok());
        assert!(validate(&vec![MaskGroup::default(); 17]).is_err());
        let brush = |strokes: usize, points: usize| MaskShape::Brush {
            strokes: vec![
                BrushStroke {
                    points: vec![[0.5; 2]; points].into(),
                    radius: 0.1,
                    feather: 0.,
                    flow: 1.,
                    density: 1.,
                    erase: false,
                    auto_mask: false,
                };
                strokes
            ],
        };
        assert!(brush(2000, 4096).validate().is_ok());
        assert!(brush(2001, 1).validate().is_err());
        assert!(brush(1, 4097).validate().is_err());
    }

    #[test]
    fn add_and_remove_component_preserve_mask_invert() {
        let line = || {
            MaskComponent::new(MaskShape::Linear {
                from: [0.; 2],
                to: [1.; 2],
            })
        };
        // Single component: mask invert folds into the component itself.
        let mut g = MaskGroup {
            components: vec![line()],
            invert: true,
            ..Default::default()
        };
        g.add_component(line()).unwrap();
        assert!(!g.invert);
        assert!(g.components[0].invert && !g.components[0].invert_after);
        assert!(!g.components[1].invert && !g.components[1].invert_after);

        // Multi-component Add/Intersect: De Morgan's law flips ops and inverts.
        let mut g = MaskGroup {
            components: vec![line(), line()],
            invert: true,
            ..Default::default()
        };
        g.add_component(line()).unwrap();
        assert!(!g.invert);
        assert_eq!(g.components[0].op, MaskOp::Add);
        assert!(g.components[0].invert);
        assert_eq!(g.components[1].op, MaskOp::Intersect);
        assert!(g.components[1].invert && !g.components[1].invert_after);

        // Multi-component with Subtract: sets `invert_after` on the Subtract part,
        // and removing the appended part normalizes it back into `g.invert`.
        let mut g = MaskGroup {
            components: vec![
                line(),
                MaskComponent {
                    op: MaskOp::Subtract,
                    ..line()
                },
            ],
            invert: true,
            ..Default::default()
        };
        g.add_component(line()).unwrap();
        assert!(!g.invert);
        assert!(g.components[1].invert_after);
        // Serializes `invert_after` only when true.
        let json = serde_json::to_value(&g).unwrap();
        assert!(json["components"][0].get("invert_after").is_none());
        assert_eq!(json["components"][1]["invert_after"], true);
        let back: MaskGroup = serde_json::from_value(json).unwrap();
        assert_eq!(back, g);

        // Removing the appended component restores `g.invert = true`.
        g.remove_component(2);
        assert!(g.invert);
        assert!(!g.components[1].invert_after);

        // Removing the Subtract component carries the boundary onto the first
        // component and simplifies it to `components[0].invert = true`.
        g.add_component(line()).unwrap();
        g.remove_component(1);
        assert!(!g.invert);
        assert!(g.components[0].invert && !g.components[0].invert_after);
    }

    /// A raster adds nothing outside its frame, inverted or not, so an
    /// inverted mask of rasters keeps its inversion as a boundary rather
    /// than inverting the rasters themselves.
    #[test]
    fn an_inverted_raster_mask_keeps_its_inversion_as_a_boundary() {
        let raster = || {
            MaskComponent::new(MaskShape::Bitmap(BitmapMask {
                id: "r".into(),
                width: 1,
                height: 1,
                sampling: Default::default(),
                source: None,
            }))
        };
        let line = || {
            MaskComponent::new(MaskShape::Linear {
                from: [0.; 2],
                to: [1.; 2],
            })
        };
        for components in [
            vec![raster()],
            vec![raster(), raster()],
            vec![line(), raster()],
        ] {
            let mut g = MaskGroup {
                components,
                invert: true,
                ..Default::default()
            };
            let n = g.components.len();
            g.add_component(line()).unwrap();
            assert!(!g.invert);
            assert!(g.components[..n].iter().all(|c| !c.invert));
            assert!(g.components[n - 1].invert_after);
            // Taking the new part away again leaves the mask as it was.
            g.remove_component(n);
            assert!(g.invert);
            assert!(g.components.iter().all(|c| !c.invert && !c.invert_after));
        }
    }

    /// Folding an inversion by De Morgan turns later Adds into Intersects;
    /// removing the first part must not leave an Intersect first, which
    /// would select nothing.
    #[test]
    fn removing_the_first_part_leaves_no_intersect_first() {
        let line = || {
            MaskComponent::new(MaskShape::Linear {
                from: [0.; 2],
                to: [1.; 2],
            })
        };
        let mut g = MaskGroup {
            components: vec![line(), line()],
            invert: true,
            ..Default::default()
        };
        g.add_component(line()).unwrap();
        assert_eq!(g.components[1].op, MaskOp::Intersect);
        g.remove_component(0);
        assert_eq!(g.components[0].op, MaskOp::Add);
        assert!(g.components[0].invert);
    }

    #[test]
    fn local_curves_identity_vs_default_and_validation() {
        let mut curves = LocalCurves::default();
        assert!(curves.is_identity());
        assert!(curves.is_default());
        assert!(curves.validate().is_ok());

        // Non-default refine_saturation alone is not default, but still identity.
        curves.refine_saturation = 0.5;
        assert!(curves.is_identity());
        assert!(!curves.is_default());
        assert!(curves.validate().is_ok());

        // A mask with only refine_saturation changed is NOT active.
        let mut g = of("Sky", radial());
        g.curves = curves;
        assert!(!g.is_active());

        // A non-identity channel curve activates the mask even without a master curve.
        g.curves.channels[0].points = vec![[0., 0.], [0.5, 0.7], [1., 1.]];
        assert!(!g.curves.is_identity());
        assert!(g.is_active());

        // Invalid refine_saturation fails validation.
        for bad in [-0.01, 2.01, f32::NAN, f32::INFINITY] {
            let c = LocalCurves {
                refine_saturation: bad,
                ..Default::default()
            };
            assert!(c.validate().is_err(), "{bad}");
        }
        let valid_high = LocalCurves {
            refine_saturation: 2.0,
            ..Default::default()
        };
        assert!(valid_high.validate().is_ok());

        // Serde omits default curves and round-trips non-default curves.
        let default_json = serde_json::to_value(of("Plain", radial())).unwrap();
        assert!(default_json.get("curves").is_none());
        let saved = serde_json::to_value(&g).unwrap();
        assert!(saved.get("curves").is_some());
        assert_eq!(serde_json::from_value::<MaskGroup>(saved).unwrap(), g);
        assert!(serde_json::from_str::<LocalCurves>(r#"{"unknown": 1}"#).is_err());
    }
}
