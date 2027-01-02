//! Lightroom's spot removal, red eye corrections and masks (`RetouchAreas`, the legacy
//! `RetouchInfo`, `RedEyeInfo` and the mask correction lists) from XMP or a Lightroom
//! catalog, as retouch operations, red eye corrections and masks.
//!
//! Conventions, checked against Camera Raw 18.6 renders of a landscape photo and of
//! the same photo tagged as portrait: positions are normalised to the camera's default
//! crop in the *unrotated* sensor frame; sizes are fractions of the long edge; a spot's
//! source is the absolute position of its centre (`SourceX`, `OffsetY`), and a brushed
//! spot's source is where its first dab copies from. Gradient, radial and brush masks
//! are assumed to use the same frame and units; their shape details are not verified.
use super::MASK_WHITE_BALANCE_KEY;
use crate::model::image_frame::ImageFrame;
use crate::model::masks::{
    BrushStroke, LocalAdjust, LocalCurves, MAX_GROUPS, MaskComponent, MaskGroup, MaskOp, MaskShape,
    MaskWhiteBalance, add_mask, fit_name,
};
use crate::model::red_eye::{EyeKind, RedEyeOp};
use crate::model::retouch::{RetouchMode, RetouchOp, RetouchShape};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

/// The Lightroom settings this module reads.
pub const KEYS: [&str; 7] = [
    "RetouchAreas",
    "RetouchInfo",
    "RedEyeInfo",
    "MaskGroupBasedCorrections",
    "PaintBasedCorrections",
    "GradientBasedCorrections",
    "CircularGradientBasedCorrections",
];
/// The mask correction lists among [`KEYS`].
const MASK_KEYS: [&str; 4] = [
    "MaskGroupBasedCorrections",
    "PaintBasedCorrections",
    "GradientBasedCorrections",
    "CircularGradientBasedCorrections",
];

/// Marks a luminance range over every tone as RAWmakase's Entire Image
/// component. Camera Raw has no such component: it reads the range, which covers
/// the same pixels, and an application that drops the mark leaves the range.
const ENTIRE_IMAGE: &str = "EntireImage";
/// [`ENTIRE_IMAGE`] as a [`Node::Record`] keeps it, apart from Camera Raw's keys.
const ENTIRE_IMAGE_KEY: &str = "rawmakase:EntireImage";

/// Adobe's nested settings as data: text, lists (`rdf:Seq`, Lua arrays) and records
/// (`rdf:Description`, Lua keyed tables).
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Text(String),
    List(Vec<Node>),
    Record(BTreeMap<String, Node>),
}
impl Node {
    fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Node::Record(r) => r.get(key),
            _ => None,
        }
    }
    pub(super) fn text(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Node::Text(t) => Some(t),
            _ => None,
        }
    }
    fn num(&self, key: &str) -> Option<f32> {
        self.text(key)?
            .trim()
            .parse()
            .ok()
            .filter(|v: &f32| v.is_finite())
    }
    fn flag(&self, key: &str) -> Option<bool> {
        match self.text(key)?.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        }
    }
    fn items(&self) -> &[Node] {
        match self {
            Node::List(items) => items,
            _ => &[],
        }
    }
    pub fn is_empty(&self) -> bool {
        match self {
            Node::Text(t) => t.trim().is_empty(),
            Node::List(l) => l.is_empty(),
            Node::Record(r) => r.is_empty(),
        }
    }
    /// A CRS element's value: a list for `rdf:Seq`/`Bag`/`Alt`, a record for an
    /// `rdf:Description` or an element with CRS attributes, text otherwise. RAWmakase's
    /// own attributes join a record under their prefix.
    pub(crate) fn from_xml(node: roxmltree::Node<'_, '_>) -> Node {
        use crate::xml::ns::{CRS, RDF};
        if let Some(seq) = node.children().find(|n| {
            n.has_tag_name((RDF, "Seq"))
                || n.has_tag_name((RDF, "Bag"))
                || n.has_tag_name((RDF, "Alt"))
        }) {
            return Node::List(
                seq.children()
                    .filter(|n| n.has_tag_name((RDF, "li")))
                    .map(Node::from_xml)
                    .collect(),
            );
        }
        if let Some(d) = node
            .children()
            .find(|n| n.has_tag_name((RDF, "Description")))
        {
            return Node::from_xml(d);
        }
        let attrs: Vec<_> = node
            .attributes()
            .filter(|a| a.namespace() == Some(CRS))
            .collect();
        let children: Vec<_> = node
            .children()
            .filter(|n| n.is_element() && n.tag_name().namespace() == Some(CRS))
            .collect();
        if attrs.is_empty() && children.is_empty() {
            return Node::Text(node.text().unwrap_or("").trim().to_string());
        }
        let mut record: BTreeMap<String, Node> = attrs
            .into_iter()
            .map(|a| (a.name().to_string(), Node::Text(a.value().to_string())))
            .collect();
        for a in node.attributes() {
            if a.namespace() == Some(crate::xml::ns::RAWMAKASE) {
                record.insert(
                    format!("{}{}", super::RAWMAKASE_PREFIX, a.name()),
                    Node::Text(a.value().to_string()),
                );
            }
        }
        for c in children {
            record.insert(c.tag_name().name().to_string(), Node::from_xml(c));
        }
        Node::Record(record)
    }
    /// A Lua table literal as Lightroom serialises develop settings; data only.
    pub fn from_lua(text: &str) -> Result<Node> {
        crate::lua::table(text)
    }
}

/// Lightroom's local edits of one photo, converted.
#[derive(Debug, Default)]
pub struct ConvertedLocal {
    /// `None` when the settings have no spot removal.
    pub retouch: Option<Vec<RetouchOp>>,
    /// `None` when the settings have no red eye corrections.
    pub red_eye: Option<Vec<RedEyeOp>>,
    /// `None` when the settings have no masks.
    pub masks: Option<Vec<MaskGroup>>,
    /// What could not be converted, for the user.
    pub skipped: Vec<String>,
}
/// Converts positions from Lightroom's frame to image space.
struct Frame {
    image: ImageFrame,
    /// Unrotated width and height over the long edge.
    scale: [f32; 2],
}
impl Frame {
    fn new(image: ImageFrame) -> Self {
        let [w, h] = image.size();
        let (w, h) = if image.turns % 2 == 1 { (h, w) } else { (w, h) };
        let long = w.max(h);
        Self {
            image,
            scale: [w / long, h / long],
        }
    }
    fn point(&self, x: f32, y: f32) -> [f32; 2] {
        self.image.from_unrotated([x, y])
    }
}
pub fn convert(local: &BTreeMap<String, Node>, image: ImageFrame) -> ConvertedLocal {
    let frame = Frame::new(image);
    let mut edits = ConvertedLocal::default();
    if let Some(areas) = local.get("RetouchAreas").filter(|n| !n.is_empty()) {
        edits.retouch = Some(retouch_areas(areas, &frame, &mut edits.skipped));
    } else if let Some(info) = local.get("RetouchInfo").filter(|n| !n.is_empty()) {
        edits.retouch = Some(retouch_info(info, &frame, &mut edits.skipped));
    }
    if let Some(info) = local.get("RedEyeInfo").filter(|n| !n.is_empty()) {
        edits.red_eye = Some(red_eye_info(info, &frame, &mut edits.skipped));
    }
    let mut groups = Vec::new();
    let mut any = false;
    for key in &MASK_KEYS {
        if let Some(list) = local.get(*key).filter(|n| !n.is_empty()) {
            any = true;
            for c in list.items() {
                match correction(c, &frame) {
                    Ok(Some(g)) => {
                        let name = g.name.clone();
                        if add_mask(&mut groups, g).is_err() {
                            edits
                                .skipped
                                .push(format!("{name}: more than {MAX_GROUPS} masks"));
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        let name = c.text("CorrectionName").unwrap_or("A mask");
                        edits.skipped.push(format!("{name}: {e:#}"));
                    }
                }
            }
        }
    }
    if any {
        edits.masks = Some(groups);
    }
    edits
}
fn retouch_areas(areas: &Node, frame: &Frame, skipped: &mut Vec<String>) -> Vec<RetouchOp> {
    let mut ops = Vec::new();
    for (i, area) in areas.items().iter().enumerate() {
        match retouch_area(area, frame) {
            Ok(op) => ops.push(op),
            Err(e) => skipped.push(format!("Spot {}: {e:#}", i + 1)),
        }
    }
    ops
}
fn retouch_area(area: &Node, frame: &Frame) -> Result<RetouchOp> {
    let mode = match area.text("SpotType").unwrap_or("heal") {
        "heal" => RetouchMode::Heal,
        "clone" => RetouchMode::Clone,
        other => bail!("{other} spots need AI (not supported)"),
    };
    let source = [
        area.num("SourceX").context("No source")?,
        area.num("OffsetY").context("No source")?,
    ];
    let mask = area
        .get("Masks")
        .and_then(|m| m.items().first())
        .context("No spot shape")?;
    let (shape, anchor) = match mask.text("What") {
        Some("Mask/Ellipse") | Some("Mask/Circle") => {
            let c = [
                mask.num("X").context("No X")?,
                mask.num("Y").context("No Y")?,
            ];
            let radius = mask.num("SizeX").context("No size")?;
            let spot = RetouchShape::Spot {
                center: frame.point(c[0], c[1]),
                radius,
            };
            (spot, c)
        }
        Some("Mask/Paint") => {
            let (strokes, radius) = dabs(mask)?;
            let points: Vec<[f32; 2]> = strokes
                .iter()
                .flatten()
                .map(|p| frame.point(p[0], p[1]))
                .collect();
            let first = strokes[0][0];
            let brush = RetouchShape::Brush {
                points: points.into(),
                radius,
            };
            (brush, first)
        }
        other => bail!("Unsupported spot shape {}", other.unwrap_or("?")),
    };
    let (a, s) = (
        frame.point(anchor[0], anchor[1]),
        frame.point(source[0], source[1]),
    );
    let feather = area.num("Feather").unwrap_or(0.);
    let op = RetouchOp {
        mode,
        shape,
        feather: if feather > 1. {
            feather / 100.
        } else {
            feather
        }
        .clamp(0., 1.),
        opacity: area.num("Opacity").unwrap_or(1.).clamp(0., 1.),
        offset: [s[0] - a[0], s[1] - a[1]],
        patch: None,
    };
    op.validate()?;
    Ok(op)
}
/// Legacy spots: `centerX`, `centerY`, `radius`, `sourceX`, `sourceY`, `spotType`.
fn retouch_info(info: &Node, frame: &Frame, skipped: &mut Vec<String>) -> Vec<RetouchOp> {
    let mut ops = Vec::new();
    for (i, spot) in info.items().iter().enumerate() {
        let op = (|| -> Result<RetouchOp> {
            let c = [
                spot.num("centerX").context("No centre")?,
                spot.num("centerY").context("No centre")?,
            ];
            let s = [
                spot.num("sourceX").context("No source")?,
                spot.num("sourceY").context("No source")?,
            ];
            let (c, s) = (frame.point(c[0], c[1]), frame.point(s[0], s[1]));
            let op = RetouchOp {
                mode: if spot.text("spotType") == Some("clone") {
                    RetouchMode::Clone
                } else {
                    RetouchMode::Heal
                },
                shape: RetouchShape::Spot {
                    center: c,
                    radius: spot.num("radius").context("No radius")?,
                },
                feather: 0.,
                opacity: spot.num("opacity").unwrap_or(1.).clamp(0., 1.),
                offset: [s[0] - c[0], s[1] - c[1]],
                patch: None,
            };
            op.validate()?;
            Ok(op)
        })();
        match op {
            Ok(op) => ops.push(op),
            Err(e) => skipped.push(format!("Spot {}: {e:#}", i + 1)),
        }
    }
    ops
}
/// Red eye corrections. XMP writes each as text (Camera Raw 18.7):
/// `x = 0.52, y = 0.34, width = 0.013, height = 0.019, alpha = 0, density = …,
/// strength = …, redBias = …, pupilSize = 0.5, pupilDarkenAmount = 0.5,
/// adaptivePupilColor = 0, gammaEncodeCorrection = 1, showPetEyeHighlight = 1,
/// highlightX = 0.591, highlightY = 0.424`; a catalog as a table with the ellipse in
/// `pupil.ellipse` (`centerX`, `centerY`, `sizeX`, `sizeY`, `alpha`).
///
/// Measured on Camera Raw renders: the centre is in the unrotated frame like spots;
/// `width` and `height` are semi-axes as fractions of that frame's width and height;
/// `alpha` is the correlation of x and y over the ellipse (|alpha| < 1), which tilts
/// it. `adaptivePupilColor = 1` marks Pet Eye, with a catchlight at `highlightX`,
/// `highlightY` when `showPetEyeHighlight = 1`. `density`, `strength` and `redBias`
/// record Lightroom's detection and did not change the render.
fn red_eye_info(info: &Node, frame: &Frame, skipped: &mut Vec<String>) -> Vec<RedEyeOp> {
    let mut ops = Vec::new();
    for (i, item) in info.items().iter().enumerate() {
        let eye = match item {
            Node::Text(text) => key_values(text),
            Node::Record(_) => {
                let pupil = item.get("pupil");
                let ellipse = pupil.and_then(|p| p.get("ellipse"));
                let mut record = BTreeMap::new();
                for (to, node, from) in [
                    ("x", ellipse, "centerX"),
                    ("y", ellipse, "centerY"),
                    ("width", ellipse, "sizeX"),
                    ("height", ellipse, "sizeY"),
                    ("alpha", ellipse, "alpha"),
                    ("pupilSize", Some(item), "pupilSize"),
                    ("pupilDarkenAmount", Some(item), "pupilDarkenAmount"),
                    ("adaptivePupilColor", Some(item), "adaptivePupilColor"),
                    ("showPetEyeHighlight", Some(item), "showPetEyeHighlight"),
                    ("highlightX", Some(item), "highlightX"),
                    ("highlightY", Some(item), "highlightY"),
                ] {
                    if let Some(v) = node.and_then(|n| n.text(from)) {
                        record.insert(to.to_string(), Node::Text(v.to_string()));
                    }
                }
                Node::Record(record)
            }
            Node::List(_) => Node::Record(BTreeMap::new()),
        };
        match red_eye(&eye, frame) {
            Ok(op) => ops.push(op),
            Err(e) => skipped.push(format!("Red eye {}: {e:#}", i + 1)),
        }
    }
    ops
}
/// `key = value, key = value` as a record.
fn key_values(text: &str) -> Node {
    Node::Record(
        text.split(',')
            .filter_map(|pair| pair.split_once('='))
            .map(|(k, v)| (k.trim().to_string(), Node::Text(v.trim().to_string())))
            .collect(),
    )
}
/// The ellipse's correlation in the unrotated frame.
fn alpha_of(eye: &Node) -> f32 {
    eye.num("alpha").unwrap_or(0.).clamp(
        -crate::model::red_eye::MAX_CORRELATION,
        crate::model::red_eye::MAX_CORRELATION,
    )
}
fn red_eye(eye: &Node, frame: &Frame) -> Result<RedEyeOp> {
    let kind = if eye.flag("adaptivePupilColor") == Some(true) {
        // The catchlight: 0.5 is the centre and 0 or 1 a semi-axis away, in the
        // unrotated frame; Camera Raw leaves out one outside the pupil.
        let catchlight = (eye.flag("showPetEyeHighlight") == Some(true))
            .then(|| {
                [
                    eye.num("highlightX").unwrap_or(0.591),
                    eye.num("highlightY").unwrap_or(0.424),
                ]
            })
            .filter(|h| {
                let offset = h.map(|v| 2. * (v - 0.5));
                crate::model::red_eye::catchlight_inside(offset, alpha_of(eye))
            })
            .map(|h| {
                // Turned with the photo, as positions are.
                let turned = frame.point(h[0], h[1]);
                let center = frame.point(0.5, 0.5);
                [turned[0] - center[0], turned[1] - center[1]].map(|v| 2. * v)
            });
        EyeKind::Pet { catchlight }
    } else {
        EyeKind::Red
    };
    let num = |k: &str| eye.num(k).with_context(|| format!("No {k}"));
    let (x, y) = (num("x")?, num("y")?);
    // Semi-axes as long-edge fractions in the unrotated frame.
    let rx = num("width")? * frame.scale[0];
    let ry = num("height")? * frame.scale[1];
    let alpha = eye.num("alpha").unwrap_or(0.);
    ensure!(alpha.abs() < 1., "Invalid red eye shape");
    // A quarter turn of the camera swaps the axes and mirrors the tilt.
    let (radius, correlation) = if frame.image.turns % 2 == 1 {
        ([ry, rx], -alpha)
    } else {
        ([rx, ry], alpha)
    };
    let op = RedEyeOp {
        kind,
        center: frame.point(x, y),
        radius,
        correlation: frame.image.handed(correlation).clamp(
            -crate::model::red_eye::MAX_CORRELATION,
            crate::model::red_eye::MAX_CORRELATION,
        ),
        pupil_size: eye
            .num("pupilSize")
            .unwrap_or(crate::model::red_eye::DEFAULT_PUPIL_SIZE)
            .clamp(0., 1.),
        darken: eye
            .num("pupilDarkenAmount")
            .unwrap_or(crate::model::red_eye::DEFAULT_DARKEN)
            .clamp(0., 1.),
    };
    op.validate()?;
    Ok(op)
}
/// A paint mask's dabs as strokes of equal radius (Lightroom changes the radius with
/// "r" entries, e.g. for pen pressure), and the largest radius.
fn dabs(mask: &Node) -> Result<(Vec<Vec<[f32; 2]>>, f32)> {
    let mut radius = mask.num("Radius").context("No brush radius")?;
    let mut strokes: Vec<Vec<[f32; 2]>> = vec![Vec::new()];
    let mut radii = vec![radius];
    let mut largest = radius;
    for d in mask.get("Dabs").map_or(&[][..], Node::items) {
        let Node::Text(t) = d else {
            bail!("Invalid dab");
        };
        let parts: Vec<&str> = t.split_whitespace().collect();
        match parts.as_slice() {
            // Older catalogs write "M" for the same dab positions.
            ["d" | "M", x, y] => strokes.last_mut().unwrap().push([x.parse()?, y.parse()?]),
            ["r", r] => {
                let r: f32 = r.parse()?;
                if (r - radius).abs() > radius * 0.1 && !strokes.last().unwrap().is_empty() {
                    let last = *strokes.last().unwrap().last().unwrap();
                    strokes.push(vec![last]);
                    radii.push(r);
                }
                radius = r;
                *radii.last_mut().unwrap() = r;
                largest = largest.max(r);
            }
            _ => bail!("Invalid dab {t}"),
        }
    }
    strokes.retain(|s| !s.is_empty());
    ensure!(!strokes.is_empty(), "Brush without dabs");
    Ok((strokes, largest))
}
/// One of Lightroom's local corrections as a mask, or `None` when it has no effect.
fn correction(c: &Node, frame: &Frame) -> Result<Option<MaskGroup>> {
    let mut group = MaskGroup {
        name: fit_name(c.text("CorrectionName").unwrap_or("")).into(),
        amount: c.num("CorrectionAmount").unwrap_or(1.).clamp(0., 2.),
        hidden: c.flag("CorrectionActive") == Some(false),
        adjust: adjustments(c)?,
        curves: local_curves(c)?,
        point_colors: local_point_colors(c)?,
        ..Default::default()
    };
    for mask in c.get("CorrectionMasks").map_or(&[][..], Node::items) {
        if mask.flag("MaskActive") == Some(false) {
            continue;
        }
        let op = match mask.num("MaskBlendMode").unwrap_or(0.) as i32 {
            0 => MaskOp::Add,
            1 => MaskOp::Subtract,
            2 => MaskOp::Intersect,
            other => bail!("unknown mask blend mode {other}"),
        };
        let (shape, outside) = mask_shape(mask, frame)?;
        let invert = mask.flag("MaskInverted").unwrap_or(false) != outside;
        // Consecutive brush strokes with the same combination form one brush.
        if let (MaskShape::Brush { strokes }, Some(last)) = (&shape, group.components.last_mut())
            && last.op == op
            && last.invert == invert
            && let MaskShape::Brush { strokes: existing } = &mut last.shape
        {
            existing.extend(strokes.iter().cloned());
            continue;
        }
        group.components.push(MaskComponent {
            op: if group.components.is_empty() {
                MaskOp::Add
            } else {
                op
            },
            invert,
            opacity: 1.,
            shape,
            invert_after: false,
        });
    }
    // Lightroom's range mask on a whole correction (before Lightroom Classic 11).
    if let Some(range) = c.get("CorrectionRangeMask") {
        match range.num("Type").unwrap_or(0.) as i32 {
            0 => {}
            2 => {
                let feather = range.num("LumFeather").unwrap_or(0.5).clamp(0., 1.) * 0.2;
                group.components.push(MaskComponent {
                    op: MaskOp::Intersect,
                    ..MaskComponent::new(MaskShape::LuminanceRange {
                        low: range.num("LumMin").unwrap_or(0.).clamp(0., 1.),
                        high: range.num("LumMax").unwrap_or(1.).clamp(0., 1.),
                        falloff: [feather; 2],
                    })
                });
            }
            1 => bail!("Color range masks are not imported"),
            _ => bail!("Depth range masks need AI (not supported)"),
        }
    }
    if group.components.is_empty() {
        return Ok(None);
    }
    group.validate()?;
    Ok(Some(group))
}
/// A mask component's shape, and whether it applies outside that shape (a radial
/// gradient that is not `Flipped`, as Lightroom's Radial Filter does by default).
fn mask_shape(mask: &Node, frame: &Frame) -> Result<(MaskShape, bool)> {
    let pos = |x: &str, y: &str| -> Result<[f32; 2]> {
        Ok(frame.point(
            mask.num(x).with_context(|| format!("No {x}"))?,
            mask.num(y).with_context(|| format!("No {y}"))?,
        ))
    };
    Ok((
        match mask.text("What").unwrap_or("") {
            "Mask/Paint" => {
                let (strokes, _) = dabs(mask)?;
                let value = mask.num("MaskValue").unwrap_or(1.).clamp(0., 1.);
                let feather = (1. - mask.num("CenterWeight").unwrap_or(0.5)).clamp(0., 1.);
                let flow = mask.num("Flow").unwrap_or(1.).clamp(0., 1.);
                let base = mask.num("Radius").context("No brush radius")?;
                MaskShape::Brush {
                    strokes: strokes
                        .into_iter()
                        .map(|points| BrushStroke {
                            points: points.iter().map(|p| frame.point(p[0], p[1])).collect(),
                            radius: base.clamp(1e-4, 0.5),
                            feather,
                            flow,
                            // Lightroom's erase strokes paint a mask value of zero.
                            density: if value > 0. { value } else { 1. },
                            erase: value == 0.,
                            auto_mask: false,
                        })
                        .collect(),
                }
            }
            "Mask/Gradient" => MaskShape::Linear {
                from: pos("FullX", "FullY")?,
                to: pos("ZeroX", "ZeroY")?,
            },
            "Mask/CircularGradient" => {
                let (top, left) = (
                    mask.num("Top").context("No Top")?,
                    mask.num("Left").context("No Left")?,
                );
                let (bottom, right) = (
                    mask.num("Bottom").context("No Bottom")?,
                    mask.num("Right").context("No Right")?,
                );
                if mask.num("Roundness").unwrap_or(0.) != 0.
                    || mask.num("Midpoint").unwrap_or(50.) != 50.
                {
                    bail!(
                        "radial Roundness and Midpoint other than the defaults are not supported"
                    );
                }
                // Radii in long-edge units; Lightroom's angle turns the other way from
                // RAWmakase's, and quarter turns of the camera orientation add to it.
                let radii = [
                    ((right - left) * 0.5 * frame.scale[0])
                        .abs()
                        .clamp(1e-4, 4.),
                    ((bottom - top) * 0.5 * frame.scale[1])
                        .abs()
                        .clamp(1e-4, 4.),
                ];
                let angle = -mask.num("Angle").unwrap_or(0.) + 90. * frame.image.turns as f32;
                let angle = frame.image.handed(angle);
                let flipped = mask.flag("Flipped").unwrap_or(false);
                let shape = MaskShape::Radial {
                    center: frame.point((left + right) * 0.5, (top + bottom) * 0.5),
                    radii,
                    angle: (angle + 180.).rem_euclid(360.) - 180.,
                    feather: (mask.num("Feather").unwrap_or(50.) / 100.).clamp(0., 1.),
                };
                return Ok((shape, !flipped));
            }
            "Mask/RangeMask" => {
                let range = mask.get("CorrectionRangeMask").unwrap_or(mask);
                match range.num("Type").unwrap_or(0.) as i32 {
                    2 => {
                        let (low, high, falloff) = match range.text("LumRange") {
                            Some(r) => {
                                let v: Vec<f32> = r
                                    .split_whitespace()
                                    .filter_map(|s| s.parse().ok())
                                    .collect();
                                ensure!(v.len() == 4, "invalid luminance range");
                                (v[1], v[2], [v[1] - v[0], v[3] - v[2]])
                            }
                            None => {
                                let f = range.num("LumFeather").unwrap_or(0.5).clamp(0., 1.) * 0.2;
                                (
                                    range.num("LumMin").unwrap_or(0.),
                                    range.num("LumMax").unwrap_or(1.),
                                    [f, f],
                                )
                            }
                        };
                        // Only while the range still covers every tone: one
                        // narrowed in Lightroom since is the range it says.
                        if mask.flag(ENTIRE_IMAGE_KEY) == Some(true) && low <= 0. && high >= 1. {
                            MaskShape::EntireImage
                        } else {
                            MaskShape::LuminanceRange {
                                low: low.clamp(0., 1.),
                                high: high.clamp(0., 1.).max(low.clamp(0., 1.)),
                                falloff: falloff.map(|f| f.clamp(0., 1.)),
                            }
                        }
                    }
                    1 => bail!("Color range masks are not imported"),
                    _ => bail!("Depth range masks need AI (not supported)"),
                }
            }
            "Mask/Image" => bail!("{} masks need AI (not supported)", ai_kind(mask)),
            other => bail!("unsupported mask {other}"),
        },
        false,
    ))
}
/// Lightroom's AI mask kinds by `MaskSubType`.
fn ai_kind(mask: &Node) -> &'static str {
    match mask.num("MaskSubType").map(|v| v as i32) {
        Some(1) => "Select Subject",
        Some(2) => "Select Sky",
        Some(3) => "People",
        Some(4) => "Object",
        Some(6) => "Background",
        _ => "AI",
    }
}
/// A correction's sliders (Lightroom's XMP values are the sliders divided by 100,
/// Exposure in EV).
fn adjustments(c: &Node) -> Result<LocalAdjust> {
    let v = |key: &str| c.num(key).unwrap_or(0.);
    let unit = |key: &str| v(key).clamp(-1., 1.);
    let white_balance = mask_white_balance(c);
    // Beside a light of the mask's own, the relative values only stand in for it.
    let relative = |key: &str| {
        if white_balance.is_some() {
            0.
        } else {
            unit(key)
        }
    };
    for key in [
        "LocalMoire",
        "LocalDefringe",
        "LocalExposure",
        "LocalBrightness",
        "LocalContrast",
        "LocalClarity",
    ] {
        if v(key) != 0. {
            bail!("{key} is not supported");
        }
    }
    let grade_hue = |key: &str| (v(key) / 360.).rem_euclid(1.) + 0.;
    let grade_sat = |key: &str| (v(key) / 100.).clamp(0., 1.) + 0.;
    let grade_lum = |key: &str| (v(key) / 100.).clamp(-1., 1.) + 0.;
    let grade = |h: &str, s: &str, l: &str| [grade_hue(h), grade_sat(s), grade_lum(l)];
    Ok(LocalAdjust {
        temperature: relative("LocalTemperature"),
        tint: relative("LocalTint"),
        // Normalised to ±1 for ±4 EV, as Camera Raw renders it.
        exposure: (v("LocalExposure2012") * 4.).clamp(-4., 4.),
        contrast: unit("LocalContrast2012"),
        highlights: unit("LocalHighlights2012"),
        shadows: unit("LocalShadows2012"),
        whites: unit("LocalWhites2012"),
        blacks: unit("LocalBlacks2012"),
        texture: unit("LocalTexture"),
        clarity: unit("LocalClarity2012"),
        dehaze: unit("LocalDehaze"),
        hue: (v("LocalHue") * 180.).clamp(-180., 180.),
        saturation: unit("LocalSaturation"),
        sharpness: unit("LocalSharpness"),
        noise: unit("LocalLuminanceNoise"),
        grain: unit("LocalGrain"),
        color: [
            (v("LocalToningHue") / 360.).rem_euclid(1.),
            v("LocalToningSaturation").clamp(0., 1.),
        ],
        grading: crate::model::color_grading::ColorGrading {
            shadows: grade(
                "LocalColorGradeShadowHue",
                "LocalColorGradeShadowSat",
                "LocalColorGradeShadowLum",
            ),
            midtones: grade(
                "LocalColorGradeMidtoneHue",
                "LocalColorGradeMidtoneSat",
                "LocalColorGradeMidtoneLum",
            ),
            highlights: grade(
                "LocalColorGradeHighlightHue",
                "LocalColorGradeHighlightSat",
                "LocalColorGradeHighlightLum",
            ),
            global: grade(
                "LocalColorGradeGlobalHue",
                "LocalColorGradeGlobalSat",
                "LocalColorGradeGlobalLum",
            ),
            // Camera Raw 19.0.1 defaults omitted LocalColorGradeBlending to 50.
            blending: (c.num("LocalColorGradeBlending").unwrap_or(50.) / 100.).clamp(0., 1.) + 0.,
            balance: (v("LocalColorGradeBalance") / 100.).clamp(-1., 1.) + 0.,
        },
        white_balance,
    })
}
/// A correction's own light ([`MASK_WHITE_BALANCE_KEY`]); `None` without one, for one that
/// can't be read, and when the relative values beside it were changed since.
fn mask_white_balance(c: &Node) -> Option<MaskWhiteBalance> {
    let values: Vec<f32> = c
        .text(MASK_WHITE_BALANCE_KEY)?
        .split_whitespace()
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let [temperature, tint, temp_written, tint_written] = values[..] else {
        return None;
    };
    // Within half a step of Lightroom's sliders, as it may round what it rewrites.
    let kept = |key: &str, written: f32| (c.num(key).unwrap_or(0.) - written).abs() < 0.005;
    let light = MaskWhiteBalance { temperature, tint };
    (kept("LocalTemperature", temp_written)
        && kept("LocalTint", tint_written)
        && light.validate().is_ok())
    .then_some(light)
}
fn normalize_zero(v: f32) -> f32 {
    if v == 0. { 0. } else { v }
}
fn parse_local_curve_raw(node: &Node, key: &str, max_coord: Option<f32>) -> Result<Vec<[f32; 2]>> {
    let Node::List(items) = node else {
        bail!("Invalid {key}");
    };
    let mut values = Vec::new();
    for item in items {
        let Node::Text(text) = item else {
            bail!("Invalid {key}");
        };
        let mut count = 0usize;
        for token in text.split(',') {
            let v: f32 = token
                .trim()
                .parse()
                .with_context(|| format!("Invalid {key} coordinate {token:?}"))?;
            ensure!(
                v.is_finite() && v >= 0. && max_coord.is_none_or(|hi| v <= hi),
                "Invalid {key} coordinate {v}"
            );
            values.push(normalize_zero(v));
            count += 1;
        }
        ensure!((1..=2).contains(&count), "Invalid {key} entry {text:?}");
    }
    ensure!(values.len() % 2 == 0, "Invalid {key}");
    let pair_count = values.len() / 2;
    ensure!(
        (2..=crate::color::curve::MAX_POINTS).contains(&pair_count),
        "Invalid {key}: curve needs 2–{} points",
        crate::color::curve::MAX_POINTS
    );
    Ok(values.as_chunks::<2>().0.to_vec())
}
fn parse_local_curve(node: &Node, key: &str) -> Result<crate::color::curve::ToneCurve> {
    let raw = parse_local_curve_raw(node, key, Some(255.))?;
    let points = raw
        .into_iter()
        .map(|[x, y]| [normalize_zero(x / 255.), normalize_zero(y / 255.)])
        .collect();
    let curve = crate::color::curve::ToneCurve {
        points,
        smooth: true,
        natural: true,
    };
    curve.validate()?;
    Ok(curve)
}
fn parse_local_extended_curve(node: &Node, key: &str) -> Result<crate::color::curve::ToneCurve> {
    let raw = parse_local_curve_raw(node, key, None)?;
    match crate::xmp::parse_extended_curve(&raw)? {
        Some(curve) if !curve.reaches_above_white() => Ok(curve),
        _ => bail!("{key} with points beyond 0–255 is not supported yet"),
    }
}
fn local_curves(c: &Node) -> Result<LocalCurves> {
    let mut curves = LocalCurves::default();
    let read =
        |std_key: &str, ext_key: &str, dst: &mut crate::color::curve::ToneCurve| -> Result<()> {
            if let Some(node) = c.get(std_key) {
                *dst = parse_local_curve(node, std_key)?;
            }
            if let Some(node) = c.get(ext_key) {
                *dst = parse_local_extended_curve(node, ext_key)?;
            }
            Ok(())
        };
    read("MainCurve", "ExtendedMainCurve", &mut curves.master)?;
    read("RedCurve", "ExtendedRedCurve", &mut curves.channels[0])?;
    read("GreenCurve", "ExtendedGreenCurve", &mut curves.channels[1])?;
    read("BlueCurve", "ExtendedBlueCurve", &mut curves.channels[2])?;
    if let Some(node) = c.get("LocalCurveRefineSaturation") {
        let Node::Text(s) = node else {
            bail!("Invalid LocalCurveRefineSaturation");
        };
        let v: f32 = s
            .trim()
            .parse()
            .with_context(|| format!("Invalid LocalCurveRefineSaturation {s:?}"))?;
        ensure!(
            v.is_finite() && (0. ..=200.).contains(&v),
            "LocalCurveRefineSaturation {v} out of range 0..=200"
        );
        curves.refine_saturation = normalize_zero(v / 100.);
    }
    curves.validate()?;
    Ok(curves)
}

/// A correction's own Point Color swatches, in the photo's own form
/// ([`parse_list`](crate::model::point_color::parse_list)).
fn local_point_colors(c: &Node) -> Result<Vec<crate::model::point_color::PointColor>> {
    let list = |key: &str| {
        c.get(key)
            .filter(|n| !n.is_empty())
            .map(|n| point_color_list(key, n).with_context(|| format!("Invalid {key}")))
            .transpose()
    };
    let Some(points) = list("LocalPointColors")? else {
        return Ok(Vec::new());
    };
    crate::model::point_color::parse_list(&points, list("LocalColorVariance")?.as_deref())
}

/// The text form of a list of swatches or of their variances
/// ([`parse_list`](crate::model::point_color::parse_list)), from XMP's rows or a Lightroom
/// catalog's records. Every swatch keeps its place, so that `parse_list` can pair it with
/// its variance and check whether Camera Raw accepts it.
pub(crate) fn point_color_list(key: &str, list: &Node) -> Result<String> {
    use crate::model::point_color::LIST_SEPARATOR;
    let swatches = key.ends_with("PointColors");
    let Node::List(entries) = list else {
        bail!("Expected a list");
    };
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        items.push(match entry {
            Node::Text(text) => text.clone(),
            Node::Record(swatch) if swatches => point_color_swatch(swatch)?,
            _ => bail!("Invalid list entry"),
        });
    }
    // A flat list of numbers has no swatch boundaries, unlike records and XMP strings.
    if swatches && items.iter().all(|i| !i.contains(',')) {
        items = items.chunks(19).map(|c| c.join(", ")).collect();
    }
    Ok(items.join(LIST_SEPARATOR))
}

/// Lightroom Classic stores the same units as XMP, but names the 19 values.
fn point_color_swatch(swatch: &BTreeMap<String, Node>) -> Result<String> {
    fn number<'a>(record: &'a BTreeMap<String, Node>, key: &str) -> Result<&'a str> {
        match record.get(key) {
            Some(Node::Text(v)) if v.trim().parse::<f32>().is_ok() => Ok(v),
            _ => bail!("Expected a number for {key}"),
        }
    }
    let mut values = Vec::with_capacity(19);
    for key in [
        "SrcHue",
        "SrcSat",
        "SrcLum",
        "HueShift",
        "SatScale",
        "LumScale",
        "RangeAmount",
    ] {
        values.push(number(swatch, key)?);
    }
    for key in ["HueRange", "SatRange", "LumRange"] {
        let Some(Node::Record(range)) = swatch.get(key) else {
            bail!("Expected a table for {key}");
        };
        for point in ["LowerNone", "LowerFull", "UpperFull", "UpperNone"] {
            values.push(number(range, point).context(key)?);
        }
    }
    Ok(values.join(", "))
}

/// Formats `v` with six decimals without a negative zero.
fn fmt6(v: f32) -> String {
    let v = if v.abs() < 5e-7 { 0. } else { v };
    format!("{v:.6}")
}

/// Deterministic 32-hex-char SyncID derived from a tag and ordinal indices so
/// repeated writes of an unchanged edit stay byte-identical for diff checks.
fn sync_id(tag: &str, a: usize, b: usize) -> String {
    // Simple deterministic FNV-1a 128-bit hash (two 64-bit lanes).
    let mix = |seed: u64| -> u64 {
        let mut h = seed;
        for &byte in tag
            .as_bytes()
            .iter()
            .chain(&a.to_le_bytes())
            .chain(&b.to_le_bytes())
        {
            h ^= u64::from(byte);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    };
    format!(
        "{:016X}{:016X}",
        mix(0xcbf2_9ce4_8422_2325),
        mix(0x8422_2325_cbf2_9ce4)
    )
}

/// Serializes Heal and Clone spots/brushes as `<crs:RetouchAreas>`, or `None`
/// when `ops` contains none (AI Generate spots have no XMP equivalent).
pub(crate) fn write_retouch_areas(
    ops: &[RetouchOp],
    image: ImageFrame,
    indent: &str,
    crs: &str,
    rdf: &str,
) -> Option<String> {
    use std::fmt::Write as _;
    let mut items = String::new();
    for (i, op) in ops.iter().enumerate() {
        let spot_type = match op.mode {
            RetouchMode::Heal => "heal",
            RetouchMode::Clone => "clone",
            RetouchMode::Generate => continue,
        };
        let (anchor, mask_xml) = match &op.shape {
            RetouchShape::Spot { center, radius } => {
                let c = image.to_unrotated(*center);
                let mut m = String::new();
                let _ = write!(
                    m,
                    "{indent}      <{rdf}:li\n\
                     {indent}       {crs}:What=\"Mask/Ellipse\"\n\
                     {indent}       {crs}:MaskActive=\"true\"\n\
                     {indent}       {crs}:MaskBlendMode=\"0\"\n\
                     {indent}       {crs}:MaskInverted=\"false\"\n\
                     {indent}       {crs}:MaskSyncID=\"{}\"\n\
                     {indent}       {crs}:MaskValue=\"1.000000\"\n\
                     {indent}       {crs}:X=\"{}\"\n\
                     {indent}       {crs}:Y=\"{}\"\n\
                     {indent}       {crs}:SizeX=\"{}\"\n\
                     {indent}       {crs}:SizeY=\"{}\"\n\
                     {indent}       {crs}:Alpha=\"0.000000\"\n\
                     {indent}       {crs}:CenterValue=\"1.000000\"\n\
                     {indent}       {crs}:PerimeterValue=\"0.000000\"/>\n",
                    sync_id("retouch-spot", i, 0),
                    fmt6(c[0]),
                    fmt6(c[1]),
                    fmt6(*radius),
                    fmt6(*radius),
                );
                (*center, m)
            }
            RetouchShape::Brush { points, radius } => {
                let Some(&first) = points.first() else {
                    continue;
                };
                let mut m = String::new();
                let _ = write!(
                    m,
                    "{indent}      <{rdf}:li>\n\
                     {indent}       <{rdf}:Description\n\
                     {indent}        {crs}:What=\"Mask/Paint\"\n\
                     {indent}        {crs}:MaskActive=\"true\"\n\
                     {indent}        {crs}:MaskBlendMode=\"0\"\n\
                     {indent}        {crs}:MaskInverted=\"false\"\n\
                     {indent}        {crs}:MaskSyncID=\"{}\"\n\
                     {indent}        {crs}:MaskValue=\"1.000000\"\n\
                     {indent}        {crs}:Radius=\"{}\"\n\
                     {indent}        {crs}:Flow=\"1.000000\"\n\
                     {indent}        {crs}:CenterWeight=\"0.500000\">\n\
                     {indent}       <{crs}:Dabs>\n\
                     {indent}        <{rdf}:Seq>\n",
                    sync_id("retouch-brush", i, 0),
                    fmt6(*radius),
                );
                for &pt in points.iter() {
                    let u = image.to_unrotated(pt);
                    let _ = writeln!(
                        m,
                        "{indent}         <{rdf}:li>d {} {}</{rdf}:li>",
                        fmt6(u[0]),
                        fmt6(u[1])
                    );
                }
                let _ = write!(
                    m,
                    "{indent}        </{rdf}:Seq>\n\
                     {indent}       </{crs}:Dabs>\n\
                     {indent}       </{rdf}:Description>\n\
                     {indent}      </{rdf}:li>\n"
                );
                (first, m)
            }
            RetouchShape::Strokes { .. } => continue,
        };
        let src = image.to_unrotated([anchor[0] + op.offset[0], anchor[1] + op.offset[1]]);
        let _ = write!(
            items,
            "{indent}  <{rdf}:li>\n\
             {indent}   <{rdf}:Description\n\
             {indent}    {crs}:SpotType=\"{spot_type}\"\n\
             {indent}    {crs}:SourceState=\"sourceSetExplicitly\"\n\
             {indent}    {crs}:Method=\"gaussian\"\n\
             {indent}    {crs}:HealVersion=\"2\"\n\
             {indent}    {crs}:SourceX=\"{}\"\n\
             {indent}    {crs}:OffsetY=\"{}\"\n\
             {indent}    {crs}:Opacity=\"{}\"\n\
             {indent}    {crs}:Feather=\"{}\"\n\
             {indent}    {crs}:Seed=\"2\">\n\
             {indent}   <{crs}:Masks>\n\
             {indent}    <{rdf}:Seq>\n\
             {mask_xml}\
             {indent}    </{rdf}:Seq>\n\
             {indent}   </{crs}:Masks>\n\
             {indent}   </{rdf}:Description>\n\
             {indent}  </{rdf}:li>\n",
            fmt6(src[0]),
            fmt6(src[1]),
            fmt6(op.opacity),
            fmt6(op.feather),
        );
    }
    if items.is_empty() {
        return None;
    }
    Some(format!(
        "{indent}<{crs}:RetouchAreas>\n\
         {indent} <{rdf}:Seq>\n\
         {items}\
         {indent} </{rdf}:Seq>\n\
         {indent}</{crs}:RetouchAreas>\n"
    ))
}

/// Serializes Red Eye and Pet Eye corrections as `<crs:RedEyeInfo>`, or `None`
/// when `ops` is empty.
pub(crate) fn write_red_eye_info(
    ops: &[RedEyeOp],
    image: ImageFrame,
    indent: &str,
    crs: &str,
    rdf: &str,
) -> Option<String> {
    use std::fmt::Write as _;
    if ops.is_empty() {
        return None;
    }
    let frame = Frame::new(image);
    let mut out = format!("{indent}<{crs}:RedEyeInfo>\n{indent} <{rdf}:Seq>\n");
    for op in ops {
        let c = frame.image.to_unrotated(op.center);
        let (rx, ry, alpha) = if frame.image.turns % 2 == 1 {
            (
                op.radius[1],
                op.radius[0],
                -frame.image.handed(op.correlation),
            )
        } else {
            (
                op.radius[0],
                op.radius[1],
                frame.image.handed(op.correlation),
            )
        };
        let width = rx / frame.scale[0];
        let height = ry / frame.scale[1];
        let (adaptive, show_hl, hl) = match op.kind {
            EyeKind::Red => (0, 0, [0.591f32, 0.424f32]),
            EyeKind::Pet { catchlight: None } => (1, 0, [0.591f32, 0.424f32]),
            EyeKind::Pet {
                catchlight: Some(offset),
            } => {
                let mid = frame.image.from_unrotated([0.5, 0.5]);
                let turned = [mid[0] + offset[0] * 0.5, mid[1] + offset[1] * 0.5];
                (1, 1, frame.image.to_unrotated(turned))
            }
        };
        let _ = writeln!(
            out,
            "{indent}  <{rdf}:li>x = {}, y = {}, width = {}, height = {}, alpha = {}, \
             pupilSize = {}, pupilDarkenAmount = {}, adaptivePupilColor = {adaptive}, \
             gammaEncodeCorrection = 1, showPetEyeHighlight = {show_hl}, \
             highlightX = {}, highlightY = {}</{rdf}:li>",
            fmt6(c[0]),
            fmt6(c[1]),
            fmt6(width),
            fmt6(height),
            fmt6(alpha),
            fmt6(op.pupil_size),
            fmt6(op.darken),
            fmt6(hl[0]),
            fmt6(hl[1]),
        );
    }
    let _ = write!(out, "{indent} </{rdf}:Seq>\n{indent}</{crs}:RedEyeInfo>\n");
    Some(out)
}

/// Strips XML 1.0 illegal control characters and escapes attribute text.
fn escape_attr_clean(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .filter(|&c| (c as u32) >= 0x20 || matches!(c, '\t' | '\n' | '\r'))
        .collect();
    crate::xml::escape_attribute(&cleaned)
}

/// Whether `group` can be expressed losslessly in Camera Raw's
/// `MaskGroupBasedCorrections` XMP format, and if so whether De Morgan
/// inversion must be applied to its components.
///
/// Rejects any group containing:
/// - an empty component list or a leading component whose op is not `Add`
///   (the XMP reader always treats the first component as `Add`),
/// - non-XMP components (AI `Bitmap`, `ColorRange`, empty `Brush`, or `Brush`
///   strokes using `auto_mask`, which depends on image colors),
/// - `LuminanceRange` falloffs extending past `[0, 1]` where Camera Raw's
///   clamped `LumRange` endpoints would shorten the falloff,
/// - `invert_after` or partial component `opacity < 1`,
/// - `group.invert == true` on a chain containing `Subtract` (which cannot be
///   rewritten via De Morgan's law without inverting the wrong region), or
/// - adjacent `Brush` components with identical emitted `(op, invert)` that
///   the XMP reader would coalesce into one brush.
fn group_xmp_invert_mode(group: &MaskGroup) -> Option<bool> {
    if group.components.is_empty() || group.components[0].op != MaskOp::Add {
        return None;
    }
    let all_components_exact = group.components.iter().all(|c| {
        !c.invert_after
            && (c.opacity - 1.).abs() <= 1e-6
            && match &c.shape {
                MaskShape::Brush { strokes } => {
                    strokes.iter().any(|s| !s.points.is_empty())
                        && strokes.iter().all(|s| !s.auto_mask)
                }
                MaskShape::EntireImage | MaskShape::Linear { .. } | MaskShape::Radial { .. } => {
                    true
                }
                MaskShape::LuminanceRange { low, high, falloff } => {
                    (*low <= 0. || *low - falloff[0] >= -1e-6)
                        && (*high >= 1. || *high + falloff[1] <= 1. + 1e-6)
                }
                MaskShape::ColorRange { .. }
                | MaskShape::Bitmap(_)
                | MaskShape::DepthRange { .. } => false,
            }
    });
    if !all_components_exact {
        return None;
    }
    let de_morgan_invert = if !group.invert {
        false
    } else {
        // Same exact De Morgan rule as `MaskGroup::absorb_invert` in `model/masks.rs`:
        // full-opacity Add/Intersect chains invert by toggling each component's
        // `invert` and swapping Add <-> Intersect after the first component.
        let can_demorgan = group
            .components
            .iter()
            .all(|c| matches!(c.op, MaskOp::Add | MaskOp::Intersect));
        if !can_demorgan {
            return None;
        }
        true
    };
    // The XMP reader coalesces adjacent `Mask/Paint` entries sharing `(op, invert)`
    // into one brush component, which changes flow/erase accumulation across
    // separate brush components. Skip groups that would be coalesced.
    let emitted_op = |idx: usize, op: MaskOp| {
        if de_morgan_invert && idx > 0 {
            match op {
                MaskOp::Add => MaskOp::Intersect,
                MaskOp::Intersect => MaskOp::Add,
                MaskOp::Subtract => MaskOp::Subtract,
            }
        } else {
            op
        }
    };
    for idx in 1..group.components.len() {
        let prev = &group.components[idx - 1];
        let curr = &group.components[idx];
        if matches!(prev.shape, MaskShape::Brush { .. })
            && matches!(curr.shape, MaskShape::Brush { .. })
            && emitted_op(idx - 1, prev.op) == emitted_op(idx, curr.op)
            && (prev.invert ^ de_morgan_invert) == (curr.invert ^ de_morgan_invert)
        {
            return None;
        }
    }
    Some(de_morgan_invert)
}

/// Serializes procedural masks (Brush, Linear, Radial, Luminance Range, and
/// Entire Image as a luminance range over every tone, [`ENTIRE_IMAGE`]) and
/// their local adjustments, curves, and color grading as
/// `<crs:MaskGroupBasedCorrections>`, or `None` when no group is losslessly
/// representable in Camera Raw's XMP format. `photo_light` is the photo's Temperature and
/// Tint, which a mask with a light of its own is written relative to for Lightroom;
/// `None` for a photo such a light does nothing to.
pub(crate) fn write_mask_group_based_corrections(
    groups: &[MaskGroup],
    photo_light: Option<[f32; 2]>,
    image: ImageFrame,
    indent: &str,
    crs: &str,
    rdf: &str,
) -> Option<String> {
    use std::fmt::Write as _;
    let frame = Frame::new(image);
    let mut items = String::new();

    for (gi, group) in groups.iter().enumerate() {
        let Some(de_morgan_invert) = group_xmp_invert_mode(group) else {
            continue;
        };
        let mut masks_xml = String::new();
        let mut mask_idx = 0usize;
        for (ci, comp) in group.components.iter().enumerate() {
            let effective_op = if de_morgan_invert && ci > 0 {
                match comp.op {
                    MaskOp::Add => MaskOp::Intersect,
                    MaskOp::Intersect => MaskOp::Add,
                    MaskOp::Subtract => unreachable!("checked by group_xmp_invert_mode"),
                }
            } else {
                comp.op
            };
            let blend_mode = match effective_op {
                MaskOp::Add => 0,
                MaskOp::Subtract => 1,
                MaskOp::Intersect => 2,
            };
            let effective_invert = comp.invert ^ de_morgan_invert;
            let inv_str = if effective_invert { "true" } else { "false" };

            match &comp.shape {
                MaskShape::Brush { strokes } => {
                    for stroke in strokes {
                        if stroke.points.is_empty() {
                            continue;
                        }
                        let mask_value = if stroke.erase { 0. } else { stroke.density };
                        let center_weight = (1. - stroke.feather).clamp(0., 1.);
                        let _ = write!(
                            masks_xml,
                            "{indent}      <{rdf}:li>\n\
                             {indent}       <{rdf}:Description\n\
                             {indent}        {crs}:What=\"Mask/Paint\"\n\
                             {indent}        {crs}:MaskActive=\"true\"\n\
                             {indent}        {crs}:MaskBlendMode=\"{blend_mode}\"\n\
                             {indent}        {crs}:MaskInverted=\"{inv_str}\"\n\
                             {indent}        {crs}:MaskSyncID=\"{}\"\n\
                             {indent}        {crs}:MaskValue=\"{}\"\n\
                             {indent}        {crs}:Radius=\"{}\"\n\
                             {indent}        {crs}:Flow=\"{}\"\n\
                             {indent}        {crs}:CenterWeight=\"{}\">\n\
                             {indent}       <{crs}:Dabs>\n\
                             {indent}        <{rdf}:Seq>\n",
                            sync_id("mask-paint", gi, mask_idx),
                            fmt6(mask_value),
                            fmt6(stroke.radius),
                            fmt6(stroke.flow),
                            fmt6(center_weight),
                        );
                        mask_idx += 1;
                        for &pt in stroke.points.iter() {
                            let u = frame.image.to_unrotated(pt);
                            let _ = writeln!(
                                masks_xml,
                                "{indent}         <{rdf}:li>d {} {}</{rdf}:li>",
                                fmt6(u[0]),
                                fmt6(u[1])
                            );
                        }
                        let _ = write!(
                            masks_xml,
                            "{indent}        </{rdf}:Seq>\n\
                             {indent}       </{crs}:Dabs>\n\
                             {indent}       </{rdf}:Description>\n\
                             {indent}      </{rdf}:li>\n"
                        );
                    }
                }
                MaskShape::Linear { from, to } => {
                    let f = frame.image.to_unrotated(*from);
                    let t = frame.image.to_unrotated(*to);
                    let _ = write!(
                        masks_xml,
                        "{indent}      <{rdf}:li\n\
                         {indent}       {crs}:What=\"Mask/Gradient\"\n\
                         {indent}       {crs}:MaskActive=\"true\"\n\
                         {indent}       {crs}:MaskBlendMode=\"{blend_mode}\"\n\
                         {indent}       {crs}:MaskInverted=\"{inv_str}\"\n\
                         {indent}       {crs}:MaskSyncID=\"{}\"\n\
                         {indent}       {crs}:MaskValue=\"1.000000\"\n\
                         {indent}       {crs}:ZeroX=\"{}\"\n\
                         {indent}       {crs}:ZeroY=\"{}\"\n\
                         {indent}       {crs}:FullX=\"{}\"\n\
                         {indent}       {crs}:FullY=\"{}\"/>\n",
                        sync_id("mask-linear", gi, mask_idx),
                        fmt6(t[0]),
                        fmt6(t[1]),
                        fmt6(f[0]),
                        fmt6(f[1]),
                    );
                    mask_idx += 1;
                }
                MaskShape::Radial {
                    center,
                    radii,
                    angle,
                    feather,
                } => {
                    let c = frame.image.to_unrotated(*center);
                    let half_w = radii[0] / frame.scale[0];
                    let half_h = radii[1] / frame.scale[1];
                    let lr_angle = 90. * f32::from(frame.image.turns) - frame.image.handed(*angle);
                    let lr_angle = ((lr_angle + 180.).rem_euclid(360.) - 180.) + 0.;
                    let _ = write!(
                        masks_xml,
                        "{indent}      <{rdf}:li\n\
                         {indent}       {crs}:What=\"Mask/CircularGradient\"\n\
                         {indent}       {crs}:MaskActive=\"true\"\n\
                         {indent}       {crs}:MaskBlendMode=\"{blend_mode}\"\n\
                         {indent}       {crs}:MaskInverted=\"{inv_str}\"\n\
                         {indent}       {crs}:MaskSyncID=\"{}\"\n\
                         {indent}       {crs}:MaskValue=\"1.000000\"\n\
                         {indent}       {crs}:Top=\"{}\"\n\
                         {indent}       {crs}:Left=\"{}\"\n\
                         {indent}       {crs}:Bottom=\"{}\"\n\
                         {indent}       {crs}:Right=\"{}\"\n\
                         {indent}       {crs}:Angle=\"{}\"\n\
                         {indent}       {crs}:Midpoint=\"50\"\n\
                         {indent}       {crs}:Roundness=\"0\"\n\
                         {indent}       {crs}:Feather=\"{}\"\n\
                         {indent}       {crs}:Flipped=\"true\"/>\n",
                        sync_id("mask-radial", gi, mask_idx),
                        fmt6(c[1] - half_h),
                        fmt6(c[0] - half_w),
                        fmt6(c[1] + half_h),
                        fmt6(c[0] + half_w),
                        fmt6(lr_angle),
                        fmt6(*feather * 100.),
                    );
                    mask_idx += 1;
                }
                MaskShape::EntireImage | MaskShape::LuminanceRange { .. } => {
                    let (low, high, falloff, mark) = match &comp.shape {
                        MaskShape::LuminanceRange { low, high, falloff } => {
                            (*low, *high, *falloff, String::new())
                        }
                        // Declared here: a packet merged into may not have the
                        // prefix, or have it for another namespace. When that is
                        // one this element uses, the mark takes another prefix.
                        _ => {
                            // Two prefixes can take at most two of the three.
                            let prefix = ["rawmakase", "rawmakase1", "rawmakase2"]
                                .into_iter()
                                .find(|p| ![crs, rdf].contains(p))
                                .unwrap_or("rawmakase");
                            let mark = format!(
                                "\n{indent}        xmlns:{prefix}=\"{}\"\n\
                                 {indent}        {prefix}:{ENTIRE_IMAGE}=\"true\"",
                                crate::xml::ns::RAWMAKASE
                            );
                            (0., 1., [0.; 2], mark)
                        }
                    };
                    let a = (low - falloff[0]).clamp(0., 1.);
                    let b = low.clamp(0., 1.);
                    let c = high.clamp(b, 1.);
                    let d = (high + falloff[1]).clamp(c, 1.);
                    let _ = write!(
                        masks_xml,
                        "{indent}      <{rdf}:li>\n\
                         {indent}       <{rdf}:Description\n\
                         {indent}        {crs}:What=\"Mask/RangeMask\"\n\
                         {indent}        {crs}:MaskActive=\"true\"\n\
                         {indent}        {crs}:MaskBlendMode=\"{blend_mode}\"\n\
                         {indent}        {crs}:MaskInverted=\"{inv_str}\"\n\
                         {indent}        {crs}:MaskSyncID=\"{}\"\n\
                         {indent}        {crs}:MaskValue=\"1.000000\"{mark}>\n\
                         {indent}       <{crs}:CorrectionRangeMask\n\
                         {indent}        {crs}:Version=\"2\"\n\
                         {indent}        {crs}:Type=\"2\"\n\
                         {indent}        {crs}:LumRange=\"{} {} {} {}\"/>\n\
                         {indent}       </{rdf}:Description>\n\
                         {indent}      </{rdf}:li>\n",
                        sync_id("mask-lum", gi, mask_idx),
                        fmt6(a),
                        fmt6(b),
                        fmt6(c),
                        fmt6(d),
                    );
                    mask_idx += 1;
                }
                MaskShape::ColorRange { .. }
                | MaskShape::Bitmap(_)
                | MaskShape::DepthRange { .. } => {}
            }
        }
        if masks_xml.is_empty() {
            continue;
        }
        let adj = &group.adjust;
        let g = &adj.grading;
        let [temperature, tint] = match (&adj.white_balance, photo_light) {
            // Lightroom applies Amount past 100 to these too, and a light stops at it.
            (Some(light), Some([t, tint])) => {
                light.relative_to(t, tint, group.amount).map(|v| v + 0.)
            }
            (Some(_), None) => [0.; 2],
            (None, _) => [adj.temperature, adj.tint],
        };
        let _ = write!(
            items,
            "{indent}  <{rdf}:li>\n\
             {indent}   <{rdf}:Description\n\
             {indent}    {crs}:What=\"Correction\"\n\
             {indent}    {crs}:CorrectionAmount=\"{}\"\n\
             {indent}    {crs}:CorrectionActive=\"{}\"\n\
             {indent}    {crs}:CorrectionName=\"{}\"\n\
             {indent}    {crs}:CorrectionSyncID=\"{}\"\n\
             {indent}    {crs}:LocalTemperature=\"{}\"\n\
             {indent}    {crs}:LocalTint=\"{}\"\n\
             {indent}    {crs}:LocalExposure2012=\"{}\"\n\
             {indent}    {crs}:LocalContrast2012=\"{}\"\n\
             {indent}    {crs}:LocalHighlights2012=\"{}\"\n\
             {indent}    {crs}:LocalShadows2012=\"{}\"\n\
             {indent}    {crs}:LocalWhites2012=\"{}\"\n\
             {indent}    {crs}:LocalBlacks2012=\"{}\"\n\
             {indent}    {crs}:LocalTexture=\"{}\"\n\
             {indent}    {crs}:LocalClarity2012=\"{}\"\n\
             {indent}    {crs}:LocalDehaze=\"{}\"\n\
             {indent}    {crs}:LocalHue=\"{}\"\n\
             {indent}    {crs}:LocalSaturation=\"{}\"\n\
             {indent}    {crs}:LocalSharpness=\"{}\"\n\
             {indent}    {crs}:LocalLuminanceNoise=\"{}\"\n\
             {indent}    {crs}:LocalToningHue=\"{}\"\n\
             {indent}    {crs}:LocalToningSaturation=\"{}\"",
            fmt6(group.amount),
            if group.hidden { "false" } else { "true" },
            escape_attr_clean(&group.name),
            sync_id("correction", gi, 0),
            fmt6(temperature),
            fmt6(tint),
            fmt6(adj.exposure / 4.),
            fmt6(adj.contrast),
            fmt6(adj.highlights),
            fmt6(adj.shadows),
            fmt6(adj.whites),
            fmt6(adj.blacks),
            fmt6(adj.texture),
            fmt6(adj.clarity),
            fmt6(adj.dehaze),
            fmt6(adj.hue / 180.),
            fmt6(adj.saturation),
            fmt6(adj.sharpness),
            fmt6(adj.noise),
            fmt6(adj.color[0] * 360.),
            fmt6(adj.color[1]),
        );
        if let Some(light) = &adj.white_balance {
            let _ = write!(
                items,
                "\n{indent}    xmlns:rawmakase=\"{}\"\n\
                 {indent}    {MASK_WHITE_BALANCE_KEY}=\"{} {} {} {}\"",
                crate::xml::ns::RAWMAKASE,
                light.temperature,
                light.tint,
                fmt6(temperature),
                fmt6(tint),
            );
        }
        if !g.is_default() {
            let _ = write!(
                items,
                "\n\
                 {indent}    {crs}:LocalColorGradeShadowHue=\"{}\"\n\
                 {indent}    {crs}:LocalColorGradeShadowSat=\"{}\"\n\
                 {indent}    {crs}:LocalColorGradeShadowLum=\"{}\"\n\
                 {indent}    {crs}:LocalColorGradeMidtoneHue=\"{}\"\n\
                 {indent}    {crs}:LocalColorGradeMidtoneSat=\"{}\"\n\
                 {indent}    {crs}:LocalColorGradeMidtoneLum=\"{}\"\n\
                 {indent}    {crs}:LocalColorGradeHighlightHue=\"{}\"\n\
                 {indent}    {crs}:LocalColorGradeHighlightSat=\"{}\"\n\
                 {indent}    {crs}:LocalColorGradeHighlightLum=\"{}\"\n\
                 {indent}    {crs}:LocalColorGradeGlobalHue=\"{}\"\n\
                 {indent}    {crs}:LocalColorGradeGlobalSat=\"{}\"\n\
                 {indent}    {crs}:LocalColorGradeGlobalLum=\"{}\"\n\
                 {indent}    {crs}:LocalColorGradeBlending=\"{}\"\n\
                 {indent}    {crs}:LocalColorGradeBalance=\"{}\"",
                fmt6(g.shadows[0] * 360.),
                fmt6(g.shadows[1] * 100.),
                fmt6(g.shadows[2] * 100.),
                fmt6(g.midtones[0] * 360.),
                fmt6(g.midtones[1] * 100.),
                fmt6(g.midtones[2] * 100.),
                fmt6(g.highlights[0] * 360.),
                fmt6(g.highlights[1] * 100.),
                fmt6(g.highlights[2] * 100.),
                fmt6(g.global[0] * 360.),
                fmt6(g.global[1] * 100.),
                fmt6(g.global[2] * 100.),
                fmt6(g.blending * 100.),
                fmt6(g.balance * 100.),
            );
        }
        if adj.grain != 0. {
            let _ = write!(
                items,
                "\n{indent}    {crs}:LocalGrain=\"{}\"",
                fmt6(adj.grain)
            );
        }
        if !group.curves.is_default() {
            let _ = write!(
                items,
                "\n{indent}    {crs}:LocalCurveRefineSaturation=\"{}\"",
                (group.curves.refine_saturation * 100.).round() as i32
            );
        }
        items.push_str(">\n");
        let write_local_curve =
            |out: &mut String, name: &str, c: &crate::color::curve::ToneCurve| {
                if c.is_identity() {
                    return;
                }
                let _ = write!(out, "{indent}   <{crs}:{name}>\n{indent}    <{rdf}:Seq>\n");
                for [x, y] in super::write::steps(c) {
                    let _ = writeln!(out, "{indent}     <{rdf}:li>{x}, {y}</{rdf}:li>");
                }
                let _ = write!(
                    out,
                    "{indent}    </{rdf}:Seq>\n{indent}   </{crs}:{name}>\n"
                );
            };
        write_local_curve(&mut items, "MainCurve", &group.curves.master);
        for (i, name) in ["RedCurve", "GreenCurve", "BlueCurve"].iter().enumerate() {
            write_local_curve(&mut items, name, &group.curves.channels[i]);
        }
        if !group.point_colors.is_empty() {
            super::write::swatch_lists(
                &mut items,
                &format!("{indent}   "),
                crs,
                rdf,
                ["LocalPointColors", "LocalColorVariance"],
                crate::model::point_color::format_list(&group.point_colors),
            );
        }
        let _ = write!(
            items,
            "{indent}   <{crs}:CorrectionMasks>\n\
             {indent}    <{rdf}:Seq>\n\
             {masks_xml}\
             {indent}    </{rdf}:Seq>\n\
             {indent}   </{crs}:CorrectionMasks>\n\
             {indent}   </{rdf}:Description>\n\
             {indent}  </{rdf}:li>\n"
        );
    }
    if items.is_empty() {
        return None;
    }
    Some(format!(
        "{indent}<{crs}:MaskGroupBasedCorrections>\n\
         {indent} <{rdf}:Seq>\n\
         {items}\
         {indent} </{rdf}:Seq>\n\
         {indent}</{crs}:MaskGroupBasedCorrections>\n"
    ))
}
