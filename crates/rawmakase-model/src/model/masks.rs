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
    /// Hidden masks are kept but not rendered (the eye icon in Lightroom's mask list).
    pub hidden: bool,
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
            hidden,
        } = self;
        *name == other.name
            && *components == other.components
            && *invert == other.invert
            && *amount == other.amount
            && *adjust == other.adjust
            && *hidden == other.hidden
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
            hidden: false,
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
    /// Add to the selection as it appeared with the whole mask inverted.
    AddToInverse,
    /// Subtract from the selection as it appeared with the whole mask inverted.
    SubtractFromInverse,
    /// Intersect with the selection as it appeared with the whole mask inverted.
    IntersectWithInverse,
}
impl MaskOp {
    pub(super) fn is_on_inverse(self) -> bool {
        matches!(
            self,
            Self::AddToInverse | Self::SubtractFromInverse | Self::IntersectWithInverse
        )
    }
    fn on_inverse(self) -> Self {
        match self {
            Self::Add | Self::AddToInverse => Self::AddToInverse,
            Self::Subtract | Self::SubtractFromInverse => Self::SubtractFromInverse,
            Self::Intersect | Self::IntersectWithInverse => Self::IntersectWithInverse,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MaskComponent {
    pub op: MaskOp,
    pub invert: bool,
    /// 0–1.
    pub opacity: f32,
    pub shape: MaskShape,
}
impl MaskComponent {
    pub fn new(shape: MaskShape) -> Self {
        Self {
            op: MaskOp::Add,
            invert: false,
            opacity: 1.,
            shape,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum MaskShape {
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
    // Later: Depth { low, high, falloff } from a depth map.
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
    /// `subject` or `sky`.
    pub feature: String,
    /// The model's id and the digest of its file.
    pub model: String,
    /// A hash of everything the model was given, for telling whether a regeneration
    /// would differ.
    pub input: String,
}
pub const FEATURE_SUBJECT: &str = "subject";
pub const FEATURE_SKY: &str = "sky";
impl MaskShape {
    pub fn kind(&self) -> &'static str {
        match self {
            MaskShape::Brush { .. } => "Brush",
            MaskShape::Linear { .. } => "Linear Gradient",
            MaskShape::Radial { .. } => "Radial Gradient",
            MaskShape::ColorRange { .. } => "Color Range",
            MaskShape::LuminanceRange { .. } => "Luminance Range",
            MaskShape::Bitmap(b) => match b.source.as_ref().map(|s| s.feature.as_str()) {
                Some(FEATURE_SUBJECT) => "Subject",
                Some(FEATURE_SKY) => "Sky",
                _ => "Bitmap",
            },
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
}
impl LocalAdjust {
    pub fn is_neutral(&self) -> bool {
        let mut a = *self;
        if a.color[1] == 0. {
            a.color = [0.; 2];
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
        self.adjust.validate()
    }
    /// Whether the mask renders at all: visible, with components and an adjustment.
    pub fn is_active(&self) -> bool {
        !self.hidden && !self.components.is_empty() && self.amount > 0. && !self.adjust.is_neutral()
    }
    /// The name the mask list and History show for the mask at `index`
    /// (counting from 0): the name the user gave it, or "Mask 2" for the
    /// second mask when it has none.
    pub fn display_name(&self, index: usize) -> String {
        if self.name.is_empty() {
            format!("Mask {}", index + 1)
        } else {
            self.name.clone()
        }
    }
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
    /// Adds a new `component` to the visible selection and returns its index.
    /// The operation records the mask's current inversion so later toggles
    /// invert the entire result. Refuses if the mask is full.
    pub fn add_component(&mut self, mut component: MaskComponent) -> Result<usize, ComponentsFull> {
        self.room_for_another()?;
        if self.invert {
            component.op = component.op.on_inverse();
        }
        self.components.push(component);
        Ok(self.components.len() - 1)
    }
}
/// Puts a copy of mask `index` right after it and returns the copy's index,
/// or refuses, changing nothing, when `groups` has no room for another mask
/// ([`room_for_another`]). A named mask's copy is named with " copy"
/// appended, the name cut short first where the two would pass
/// [`MAX_NAME_BYTES`]; an unnamed mask's copy stays unnamed, so it shows by
/// its place ([`MaskGroup::display_name`]).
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
    // Another mask: the edit session gives it an identity of its own.
    copy.id = None;
    if !copy.name.is_empty() {
        const SUFFIX: &str = " copy";
        copy.name
            .truncate(cut(&copy.name, MAX_NAME_BYTES - SUFFIX.len()).len());
        copy.name.push_str(SUFFIX);
    }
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
/// The content IDs of the rasters `groups` refer to, in order, with repeats.
pub fn bitmap_ids(groups: &[MaskGroup]) -> impl Iterator<Item = &str> {
    groups
        .iter()
        .flat_map(|g| &g.components)
        .filter_map(|c| match &c.shape {
            MaskShape::Bitmap(b) => Some(b.id.as_str()),
            _ => None,
        })
}
impl MaskGroup {
    /// Whether any component is a raster, which belongs to the photo it was made
    /// from and cannot travel in a preset or to another photo.
    pub fn has_raster(&self) -> bool {
        self.components
            .iter()
            .any(|c| matches!(c.shape, MaskShape::Bitmap(_)))
    }
}
/// The rasters `groups` refer to, as they describe them: content ID, width, height.
pub fn bitmap_refs(groups: &[MaskGroup]) -> impl Iterator<Item = (&str, u32, u32)> {
    groups
        .iter()
        .flat_map(|g| &g.components)
        .filter_map(|c| match &c.shape {
            MaskShape::Bitmap(b) => Some((b.id.as_str(), b.width, b.height)),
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

    fn named(name: &str) -> MaskGroup {
        MaskGroup {
            name: name.into(),
            ..Default::default()
        }
    }
    fn names(groups: &[MaskGroup]) -> Vec<String> {
        groups
            .iter()
            .enumerate()
            .map(|(i, g)| g.display_name(i))
            .collect()
    }

    #[test]
    fn an_unnamed_mask_shows_by_its_place() {
        assert_eq!(named("").display_name(1), "Mask 2");
        assert_eq!(named("Sky").display_name(1), "Sky");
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
        assert_eq!(names(&groups), ["A", "A copy", "Mask 3", "C"]);
        // An unnamed copy keeps no name, and shows by its own place.
        assert_eq!(duplicate(&mut groups, 2), Ok(3));
        assert_eq!(names(&groups), ["A", "A copy", "Mask 3", "Mask 4", "C"]);
        assert_eq!(groups[3].name, "");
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
}
