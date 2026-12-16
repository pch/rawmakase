//! Adobe lens profiles (LCP, Adobe Camera Model) as data: their entries, parsed
//! from the file, an imported profile, and the profiles a photo can choose from.
//! Matching them to a photo and evaluating their correction is `lens::lcp`'s.
//!
//! Model: with x, y the offset from the optical centre (ImageXCenter, ImageYCenter:
//! fractions of the image's width and height) in units of FocalLengthX × the
//! long edge (FocalLength × SensorFormatFactor / 36 when not given), r² = x² + y²,
//! distortion maps ideal to observed radius by 1 + k1 r² + k2 r⁴ + k3 r⁶, vignetting
//! darkens by a `VignetteModelPiecewiseParam` lookup table (linear in model radius r,
//! clamped at both ends) when a valid one is present or else 1 + a1 r² + a2 r⁴ + a3 r⁶,
//! and the red/blue chromatic models scale the radius relative to green the same way,
//! times their ScaleFactor.
use super::LensCorrection;
use crate::xml::ns::{RDF, ST_CAMERA};
use anyhow::{Context, Result, ensure};
use std::sync::{Arc, OnceLock};

/// A chromatic model: ScaleFactor and radial parameters.
pub(crate) type Chromatic = (f32, RadialModel);

/// A polynomial and its own focal normalization. Nested models do not inherit
/// PerspectiveModel's FocalLengthX: an omitted value uses the entry's focal length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RadialModel {
    pub focal_x: Option<f32>,
    pub params: [f32; 3],
}

fn radial_model(node: roxmltree::Node, prefix: &str) -> Option<RadialModel> {
    Some(RadialModel {
        focal_x: number(node, "FocalLengthX").filter(|v| *v > 0.),
        params: params(node, prefix)?,
    })
}

/// A vignetting model and its own focal normalization. Like [`RadialModel`],
/// it does not inherit `PerspectiveModel`'s `FocalLengthX`. When a valid
/// `VignetteModelPiecewiseParam` table is present, Camera Raw evaluates it
/// instead of `VignetteModelParam1..3`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct VignetteModel {
    pub focal_x: Option<f32>,
    pub params: Option<[f32; 3]>,
    pub piecewise: Vec<[f32; 2]>,
}

impl VignetteModel {
    /// Evaluates radial attenuation (1 at centre, smaller toward dark corners)
    /// at model radius `r` (in units of `FocalLengthX` × the long edge).
    /// Piecewise tables interpolate linearly between knots and hold their
    /// endpoint values outside the knot range.
    pub(crate) fn eval(&self, r: f32) -> f32 {
        if !self.piecewise.is_empty() {
            let i = self.piecewise.partition_point(|p| p[0] < r);
            if i == 0 {
                return self.piecewise[0][1];
            }
            if i >= self.piecewise.len() {
                return self.piecewise[self.piecewise.len() - 1][1];
            }
            let [r0, v0] = self.piecewise[i - 1];
            let [r1, v1] = self.piecewise[i];
            return v0 + (v1 - v0) * ((r - r0) / (r1 - r0));
        }
        let [k1, k2, k3] = self.params.unwrap_or([0.; 3]);
        let r2 = r * r;
        1. + k1 * r2 + k2 * r2 * r2 + k3 * r2 * r2 * r2
    }
}

/// Parses `<stCamera:VignetteModelPiecewiseParam>` (`<rdf:li>r, v</rdf:li>`).
/// Returns an empty list if absent, malformed, or degenerate (fewer than two
/// knots, non-finite values, negative radius, non-positive attenuation, or
/// non-strictly-increasing radii — Adobe writes duplicate-radius stubs in some
/// profiles).
fn piecewise(node: roxmltree::Node) -> Vec<[f32; 2]> {
    let Some(pw) = node.children().find(|c| {
        c.tag_name().namespace() == Some(ST_CAMERA)
            && c.tag_name().name() == "VignetteModelPiecewiseParam"
    }) else {
        return Vec::new();
    };
    let mut pts = Vec::new();
    for li in pw
        .descendants()
        .filter(|n| n.tag_name().namespace() == Some(RDF) && n.tag_name().name() == "li")
    {
        let Some(text) = li.text() else {
            return Vec::new();
        };
        let Some((r, v)) = text.split_once(',') else {
            return Vec::new();
        };
        let (Ok(r), Ok(v)) = (r.trim().parse::<f32>(), v.trim().parse::<f32>()) else {
            return Vec::new();
        };
        if !r.is_finite() || !v.is_finite() || r < 0. || v <= 0. {
            return Vec::new();
        }
        pts.push([r, v]);
    }
    if pts.len() < 2 || !pts.windows(2).all(|w| w[0][0] < w[1][0]) {
        return Vec::new();
    }
    pts
}

fn vignette_model(node: roxmltree::Node) -> Option<VignetteModel> {
    let params = params(node, "VignetteModelParam");
    let piecewise = piecewise(node);
    if params.is_none() && piecewise.is_empty() {
        return None;
    }
    Some(VignetteModel {
        focal_x: number(node, "FocalLengthX").filter(|v| *v > 0.),
        params,
        piecewise,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub make: String,
    pub lens: Vec<String>,
    /// The maker's numeric lens ID (`stCamera:LensID`): for Nikon the maker note's
    /// `LensIDNumber`, for Pentax its two `LensType` bytes, written "4 252" and held
    /// as the decoder reads them, 4 << 8 | 252. `None` when the profile writes none.
    pub lens_id: Option<u32>,
    /// `stCamera:LensInfo`: the lens's shortest and longest focal length and its
    /// maximum aperture at each, as `Metadata::lens_info`.
    pub lens_info: Option<[f32; 4]>,
    /// The lens's display name (`LensPrettyName`, else `ProfileName`).
    pub name: String,
    /// `ProfileName`, the name Lightroom records as `LensProfileName`.
    pub profile_name: String,
    pub raw: bool,
    /// Lightroom uses the camera's own distortion data instead of the profile's.
    pub prefer_metadata_distortion: bool,
    pub focal: f32,
    /// APEX aperture value; f-number is 2^(av / 2).
    pub aperture: Option<f32>,
    pub distance: Option<f32>,
    pub(crate) sensor_factor: f32,
    pub(crate) distortion: Option<RadialModel>,
    pub(crate) vignette: Option<VignetteModel>,
    pub(crate) red: Option<Chromatic>,
    pub(crate) blue: Option<Chromatic>,
    /// PerspectiveModel's optical centre (ImageXCenter, ImageYCenter), in fractions of
    /// the profiled image's width and height.
    pub(crate) centre: Option<[f32; 2]>,
}

fn attr(node: roxmltree::Node, name: &str) -> Option<String> {
    node.attribute((ST_CAMERA, name))
        .map(str::to_string)
        .or_else(|| {
            node.children()
                .find(|c| {
                    c.tag_name().namespace() == Some(ST_CAMERA) && c.tag_name().name() == name
                })
                .and_then(|c| c.text())
                .map(|t| t.trim().to_string())
        })
}
fn number(node: roxmltree::Node, name: &str) -> Option<f32> {
    attr(node, name)?
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
}
/// The element itself when attributes carry the model, or its rdf:Description child.
fn model<'a>(node: roxmltree::Node<'a, 'a>, name: &str) -> Option<roxmltree::Node<'a, 'a>> {
    let m = node
        .children()
        .find(|c| c.tag_name().namespace() == Some(ST_CAMERA) && c.tag_name().name() == name)?;
    Some(
        m.children()
            .find(|c| c.tag_name().namespace() == Some(RDF) && c.tag_name().name() == "Description")
            .unwrap_or(m),
    )
}
fn params(node: roxmltree::Node, prefix: &str) -> Option<[f32; 3]> {
    Some([
        number(node, &format!("{prefix}1"))?,
        number(node, &format!("{prefix}2")).unwrap_or(0.),
        number(node, &format!("{prefix}3")).unwrap_or(0.),
    ])
}

/// `stCamera:LensID` as one number: Nikon's "138" as it is, Pentax's "4 252" as
/// the decoder combines the two bytes. Other forms (Sony's hexadecimal) are left out.
fn lens_id(v: &str) -> Option<u32> {
    let mut parts = v.split_whitespace();
    let first: u32 = parts.next()?.parse().ok()?;
    match (parts.next(), parts.next()) {
        (None, _) => Some(first),
        (Some(second), None) => {
            let second: u8 = second.parse().ok()?;
            Some((u8::try_from(first).ok()? as u32) << 8 | second as u32)
        }
        _ => None,
    }
}

/// `stCamera:LensInfo`, four rationals ("180/10 550/10 35/10 56/10"); `None` unless
/// all four are there and finite.
fn lens_info(v: &str) -> Option<[f32; 4]> {
    let mut parts = v.split_whitespace().map(|p| {
        let (n, d) = p.split_once('/').unwrap_or((p, "1"));
        let (n, d): (f32, f32) = (n.parse().ok()?, d.parse().ok()?);
        Some(n / d).filter(|v| v.is_finite())
    });
    let info = [
        parts.next()??,
        parts.next()??,
        parts.next()??,
        parts.next()??,
    ];
    parts.next().is_none().then_some(info)
}

pub fn parse(text: &str) -> Result<Vec<Entry>> {
    ensure!(text.len() <= 16_000_000, "Lens profile too large");
    let doc = roxmltree::Document::parse(text).context("Invalid lens profile XML")?;
    let mut out = Vec::new();
    for d in doc.descendants().filter(|n| {
        n.tag_name().namespace() == Some(RDF)
            && matches!(n.tag_name().name(), "Description" | "li")
            && attr(*n, "FocalLength").is_some()
    }) {
        let mut lens: Vec<String> = attr(d, "Lens").into_iter().collect();
        if let Some(alt) = d
            .children()
            .find(|c| c.tag_name().name() == "AlternateLensNames")
        {
            lens.extend(
                alt.descendants()
                    .filter(|n| n.tag_name().name() == "li")
                    .filter_map(|n| n.text().map(|t| t.trim().to_string())),
            );
        }
        let perspective = model(d, "PerspectiveModel");
        let chromatic = |name| {
            let m = perspective.and_then(|p| model(p, name))?;
            Some((
                number(m, "ScaleFactor").unwrap_or(1.),
                radial_model(m, "RadialDistortParam")?,
            ))
        };
        out.push(Entry {
            make: attr(d, "Make").unwrap_or_default(),
            name: attr(d, "LensPrettyName")
                .or_else(|| attr(d, "ProfileName"))
                .unwrap_or_default(),
            profile_name: attr(d, "ProfileName").unwrap_or_default(),
            lens,
            lens_id: attr(d, "LensID").and_then(|v| lens_id(&v)),
            lens_info: attr(d, "LensInfo").and_then(|v| lens_info(&v)),
            raw: attr(d, "CameraRawProfile").is_some_and(|v| v.eq_ignore_ascii_case("true")),
            prefer_metadata_distortion: attr(d, "PreferMetadataDistort")
                .is_some_and(|v| v.eq_ignore_ascii_case("true")),
            focal: number(d, "FocalLength").context("Lens profile without FocalLength")?,
            aperture: number(d, "ApertureValue"),
            distance: number(d, "FocusDistance"),
            sensor_factor: number(d, "SensorFormatFactor").unwrap_or(1.),
            distortion: perspective.and_then(|p| radial_model(p, "RadialDistortParam")),
            vignette: perspective
                .and_then(|p| model(p, "VignetteModel"))
                .and_then(vignette_model),
            red: chromatic("ChromaticRedGreenModel"),
            blue: chromatic("ChromaticBlueGreenModel"),
            centre: perspective
                .and_then(|p| Some([number(p, "ImageXCenter")?, number(p, "ImageYCenter")?]))
                .filter(|c| c.iter().all(|v| (0.25..=0.75).contains(v))),
        });
    }
    ensure!(
        !out.is_empty() && out.iter().all(|e| e.focal > 0. && e.sensor_factor > 0.),
        "No usable lens profile entries"
    );
    Ok(out)
}

/// What matching a profile to a photo reads of one of its entries
/// (`lens::lcp`): who made it, for which lens and sensor, and which
/// corrections it describes, without the corrections themselves. A profile's
/// entries share a few of these (3,024 of Adobe's files held 249,089 entries
/// and 3,688 identities), so the imported profiles are matched from their
/// identities, kept in an index between runs, and an entry's corrections are
/// read only for the profile a photo uses.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Identity {
    pub make: String,
    pub lens: Vec<String>,
    pub lens_id: Option<u32>,
    pub lens_info: Option<[f32; 4]>,
    pub name: String,
    pub profile_name: String,
    pub raw: bool,
    pub prefer_metadata_distortion: bool,
    pub sensor_factor: f32,
    /// Whether the entry has a distortion model.
    pub distortion: bool,
    /// Whether the entry has a vignetting model.
    pub vignette: bool,
    /// Whether the entry has both chromatic models, red and blue.
    pub chromatic: bool,
}
impl Entry {
    pub(crate) fn identity(&self) -> Identity {
        Identity {
            make: self.make.clone(),
            lens: self.lens.clone(),
            lens_id: self.lens_id,
            lens_info: self.lens_info,
            name: self.name.clone(),
            profile_name: self.profile_name.clone(),
            raw: self.raw,
            prefer_metadata_distortion: self.prefer_metadata_distortion,
            sensor_factor: self.sensor_factor,
            distortion: self.distortion.is_some(),
            vignette: self.vignette.is_some(),
            chromatic: self.red.is_some() && self.blue.is_some(),
        }
    }
}
/// The distinct identities of `entries`, each where it first appears.
pub(crate) fn identities(entries: &[Entry]) -> Vec<Identity> {
    let mut out: Vec<Identity> = Vec::new();
    for e in entries {
        let identity = e.identity();
        if !out.contains(&identity) {
            out.push(identity);
        }
    }
    out
}

/// One imported LCP file, an item of Lightroom's Profile menu.
pub struct ImportedProfile {
    /// The file's name as imported, Lightroom's `LensProfileFilename`.
    pub filename: String,
    /// `ProfileName`, Lightroom's `LensProfileName`, e.g. "Adobe (Sony FE 55mm F1.8 ZA)".
    pub name: String,
    /// The lens maker and model, Lightroom's Make and Model menus.
    pub lens_make: String,
    pub lens_model: String,
    /// Its entries' distinct identities, in the order they first appear.
    pub(crate) identities: Vec<Identity>,
    /// The file its entries are read from when they are first wanted; `None`
    /// when they were given.
    source: Option<std::path::PathBuf>,
    entries: OnceLock<Option<Arc<[Entry]>>>,
}
/// What the profile is, not where its file is or whether its entries have
/// been read: `rawmakase fingerprint` and `decode-dump` hash this, and it
/// must read the same whatever folder the profiles are in.
impl std::fmt::Debug for ImportedProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImportedProfile")
            .field("filename", &self.filename)
            .field("name", &self.name)
            .field("lens_make", &self.lens_make)
            .field("lens_model", &self.lens_model)
            .field("identities", &self.identities)
            .finish()
    }
}
impl ImportedProfile {
    /// The profile of a file whose `entries` are parsed.
    pub(crate) fn new(filename: String, entries: Vec<Entry>) -> Self {
        let mut profile = Self::of(filename, identities(&entries), None);
        profile.entries = OnceLock::from(Some(entries.into()));
        profile
    }
    /// The profile of the file at `source`, by its entries' `identities`,
    /// which are read from it when first wanted ([`Self::entries`]).
    pub(crate) fn indexed(
        filename: String,
        identities: Vec<Identity>,
        source: std::path::PathBuf,
    ) -> Self {
        Self::of(filename, identities, Some(source))
    }
    fn of(filename: String, identities: Vec<Identity>, source: Option<std::path::PathBuf>) -> Self {
        // The first non-empty value among the identities is the first among
        // the entries: an entry before it had an empty one, so a different
        // identity.
        let first = |get: fn(&Identity) -> &str| {
            identities
                .iter()
                .map(get)
                .find(|v| !v.is_empty())
                .unwrap_or_default()
                .to_string()
        };
        let lens_model = Some(first(|e| &e.name))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| first(|e| e.lens.first().map_or("", String::as_str)));
        let name = Some(first(|e| &e.profile_name))
            .filter(|v| !v.is_empty())
            .or_else(|| Some(lens_model.clone()).filter(|v| !v.is_empty()))
            .unwrap_or_else(|| filename.trim_end_matches(".lcp").to_string());
        // Adobe's pretty names start with the lens maker ("Sigma 35mm F1.4 DG HSM
        // A013" on a Sony body); the profile's Make is the camera's.
        let lens_make = lens_model
            .split_whitespace()
            .next()
            .map(str::to_string)
            .unwrap_or_else(|| first(|e| &e.make));
        Self {
            filename,
            name,
            lens_make,
            lens_model,
            identities,
            source,
            entries: OnceLock::new(),
        }
    }
    /// The profile's entries, with their corrections: read from its file the
    /// first time they are wanted, when they weren't given. `None` when the
    /// file can no longer be read or parsed, or now describes other lenses
    /// than its identities say (it changed since the library was read; the
    /// next read of the library finds the change).
    pub(crate) fn entries(&self) -> Option<&[Entry]> {
        self.entries
            .get_or_init(|| {
                let text = std::fs::read_to_string(self.source.as_ref()?).ok()?;
                let entries = parse(&text).ok()?;
                (identities(&entries) == self.identities).then(|| entries.into())
            })
            .as_deref()
    }
    /// Materializes this profile's parsed entries in memory with no backing
    /// file path so later reads never touch disk. Returns `None` if the
    /// backing file can no longer be read or parsed.
    pub(crate) fn materialize(&self) -> Option<Self> {
        let entries = self.entries()?;
        Some(Self::new(self.filename.clone(), entries.to_vec()))
    }
    /// Identities for raw files when the profile has them, as a raw photo uses.
    pub(crate) fn usable(&self) -> impl Iterator<Item = &Identity> {
        let raw = self.has_raw();
        self.identities.iter().filter(move |e| e.raw || !raw)
    }
    pub(crate) fn has_raw(&self) -> bool {
        self.identities.iter().any(|e| e.raw)
    }
    /// Whether a recorded profile identity names this file: its file name, else its
    /// profile name when the identity has no file name.
    pub fn is(&self, filename: &str, name: &str) -> bool {
        if filename.is_empty() {
            !name.is_empty() && self.name == name
        } else {
            self.filename.eq_ignore_ascii_case(filename)
        }
    }
}

/// An imported profile as one photo can use it.
#[derive(Debug)]
pub struct Candidate {
    pub profile: Arc<ImportedProfile>,
    /// How well it fits the photo's lens, as `make_rank`; `None` when it profiles
    /// another lens.
    pub lens_rank: Option<u8>,
    /// Its correction for the photo, worked out once (see `lens::lcp`).
    pub(crate) correction: OnceLock<Option<LensCorrection>>,
}
/// The imported profiles that fit one photo's camera; rebuilt when it opens.
#[derive(Clone, Debug, Default)]
pub struct PhotoProfiles {
    /// In the order the files were read, which breaks ties in automatic matching.
    pub(crate) candidates: Arc<[Candidate]>,
    /// `candidates` indices by make, model, profile name and file name.
    pub(crate) menu: Arc<[usize]>,
}
impl PhotoProfiles {
    pub fn all(&self) -> &[Candidate] {
        &self.candidates
    }
    /// The profiles in menu order: by make, model, profile name and file name.
    pub fn in_menu_order(&self) -> impl Iterator<Item = &Candidate> {
        self.menu.iter().map(|&i| &self.candidates[i])
    }
    /// The profile a recorded identity names: by file name when it records one, else
    /// by profile name. A recorded file that isn't imported is not stood in for by
    /// another file of the same name.
    pub fn find(&self, filename: &str, name: &str) -> Option<&Candidate> {
        if filename.is_empty() {
            self.candidates.iter().find(|c| c.profile.is("", name))
        } else {
            self.candidates.iter().find(|c| c.profile.is(filename, ""))
        }
    }
}
