//! DCP forward-matrix profiles. Unsupported matrix-only and triple-illuminant profiles
//! are rejected explicitly. Copyright and rendering data travel with the recipe.
use crate::{
    camera_data::Metadata,
    color::{mul, srgb_encode},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
type Matrix = [[f32; 3]; 3];
pub(crate) const XYZ_TO_PRO: Matrix = [
    [1.345943, -0.255608, -0.051111],
    [-0.544599, 1.508167, 0.020535],
    [0., 0., 1.211813],
];
/// Stops above scene value 1 over which an ordinary profile's linear look table's hue
/// shift fades out in HDR ([`Table::apply_hdr`]).
pub const HDR_TABLE_FADE: f32 = 2.;
/// Through that fade, the least share of the held result each channel keeps: with a fade
/// of [`HDR_TABLE_FADE`] stops no channel then falls as the light brightens (the margin
/// is 0.063 at its narrowest; 0.4 would let one fall).
pub const HDR_TABLE_FLOOR: f32 = 0.45;
pub const PRO_TO_RGB: Matrix = [
    [2.034075, -0.727334, -0.306742],
    [-0.228813, 1.231731, -0.002918],
    [-0.00857, -0.153286, 1.161856],
];
pub const RGB_TO_PRO: Matrix = [
    [0.529345, 0.330072, 0.140583],
    [0.098374, 0.873462, 0.028164],
    [0.016883, 0.117673, 0.865444],
];
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Table {
    dims: [usize; 3],
    data: Vec<[f32; 3]>,
    srgb: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraProfile {
    pub name: String,
    pub camera: String,
    pub copyright: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enhanced: Option<enhanced::Enhanced>,
    #[serde(default)]
    color1: Option<Matrix>,
    #[serde(default)]
    calibration_signature: String,
    /// A matrix-only DNG fallback's signature. Separate from the original field
    /// so saved Original white balance retains the old unsigned fallback behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    matrix_calibration_signature: Option<String>,
    #[serde(default)]
    color2: Option<Matrix>,
    forward1: Matrix,
    forward2: Matrix,
    kelvin1: f32,
    kelvin2: f32,
    hue1: Option<Table>,
    hue2: Option<Table>,
    look: Option<Table>,
    tone: Vec<[f32; 2]>,
    exposure: f32,
    #[serde(default, skip_serializing_if = "BlackRender::is_auto")]
    black_render: BlackRender,
    /// DNG 1.7's `ProfileDynamicRange`. An HDR profile's tables and tone curve take
    /// [`overrange`]-encoded values. Saved only for HDR profiles, which releases that
    /// predate them refuse (`saved_format::HDR_SCHEMA`).
    #[serde(default, skip_serializing_if = "DynamicRange::is_standard")]
    dynamic_range: DynamicRange,
}
impl PartialEq for CameraProfile {
    fn eq(&self, other: &Self) -> bool {
        // An unchanged `Arc<CameraProfile>` compares equal in O(1) without
        // scanning a 3D LUT table on every frame (`CameraProfile` holds `f32`
        // fields, so `Arc`'s `Eq` fast path does not apply).
        if std::ptr::eq(self, other) {
            return true;
        }
        let Self {
            name,
            camera,
            copyright,
            enhanced,
            color1,
            calibration_signature,
            matrix_calibration_signature,
            color2,
            forward1,
            forward2,
            kelvin1,
            kelvin2,
            hue1,
            hue2,
            look,
            tone,
            exposure,
            black_render,
            dynamic_range,
        } = self;
        *name == other.name
            && *camera == other.camera
            && *copyright == other.copyright
            && *enhanced == other.enhanced
            && *color1 == other.color1
            && *calibration_signature == other.calibration_signature
            && *matrix_calibration_signature == other.matrix_calibration_signature
            && *color2 == other.color2
            && *forward1 == other.forward1
            && *forward2 == other.forward2
            && *kelvin1 == other.kelvin1
            && *kelvin2 == other.kelvin2
            && *hue1 == other.hue1
            && *hue2 == other.hue2
            && *look == other.look
            && *tone == other.tone
            && *exposure == other.exposure
            && *black_render == other.black_render
            && *dynamic_range == other.dynamic_range
    }
}
/// A profile made for another camera than the photo's. Expected in a shared
/// library, so callers listing profiles skip it rather than report it.
#[derive(Debug)]
pub struct OtherCamera {
    pub profile: String,
    pub photo: String,
}
impl std::fmt::Display for OtherCamera {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Profile belongs to {}, not {}", self.profile, self.photo)
    }
}
impl std::error::Error for OtherCamera {}

/// One camera of a phone that Adobe profiles per module, named after the phone,
/// e.g. `Google Pixel 7 Pro Telephoto Camera` or `Samsung Galaxy S23 Rear Wide Camera`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PhoneModule {
    Front,
    Ultrawide,
    Wide,
    Telephoto,
    SuperTelephoto,
}
/// Whether a profile made for `camera` (its UniqueCameraModel) fits the photo:
/// the camera's make and model, the model alone, or one of the names Adobe uses
/// for it (`Metadata::adobe_names`), compared without case, spaces or underscores
/// (the decoder's Nikon "Z 6_2" is Adobe's "Z 6 2"); for a phone, also such a name
/// followed by the module that took the photo.
pub(crate) fn camera_fits(camera: &str, m: &Metadata) -> bool {
    let key = |s: &str| {
        let k: String = s
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '_')
            .flat_map(char::to_lowercase)
            .collect();
        // The RAW decoder strips Fujifilm's "FinePix" series prefix (just as LibRaw
        // does), while Adobe's DCP UniqueCameraModel keeps it (e.g. "Fujifilm FinePix
        // HS30EXR" vs make "Fujifilm" + model "HS30EXR").
        match k.strip_prefix("fujifilmfinepix") {
            Some(rest) if !rest.is_empty() => format!("fujifilm{rest}"),
            _ => k,
        }
    };
    let names: Vec<String> = [format!("{} {}", m.make, m.model), m.model.clone()]
        .into_iter()
        .chain(m.adobe_names.iter().cloned())
        .map(|n| key(&n))
        .collect();
    let camera_lower = camera.to_ascii_lowercase();
    names.contains(&key(camera))
        // "<camera> <module>": every split at a space, the module after it.
        || camera_lower.match_indices(' ').any(|(i, _)| {
            names.contains(&key(&camera_lower[..i]))
                && PhoneModule::named(&camera_lower[..i], &camera_lower[i + 1..])
                    .is_some_and(|module| Some(module) == PhoneModule::of(m))
        })
}

impl PhoneModule {
    /// The module a lowercase profile camera-name suffix names on the phone the
    /// rest of the name (`camera`) names: Huawei calls its main module "Rear Main"
    /// and its ultrawide "Rear Wide", where Google's "Wide" is the main module.
    fn named(camera: &str, suffix: &str) -> Option<Self> {
        match Self::parse(suffix)? {
            Self::Wide
                if camera.starts_with("huawei")
                    && suffix.trim_start_matches("rear ") == "wide camera" =>
            {
                Some(Self::Ultrawide)
            }
            module => Some(module),
        }
    }
    /// The module a lowercase profile camera-name suffix names, if it names one.
    fn parse(suffix: &str) -> Option<Self> {
        let role = suffix.strip_suffix(" camera")?;
        let role = role.strip_prefix("rear ").unwrap_or(role);
        Some(match role {
            "front" => Self::Front,
            "ultrawide" => Self::Ultrawide,
            "wide" | "main" => Self::Wide,
            "telephoto" => Self::Telephoto,
            "super telephoto" => Self::SuperTelephoto,
            _ => return None,
        })
    }
    /// The module that took the photo. Phone DNGs don't name it, so as Camera
    /// Raw does (checked against its profile digests for raw.pixls.us Pixel 4 XL,
    /// 4a, 6 Pro, 7 Pro and 8 Pro DNGs) go by the 35 mm equivalent focal length.
    /// The front camera only when the lens model says so. Unknown without a
    /// focal length; from 150 mm only a super telephoto module fits, so a phone
    /// without one has no profile there rather than a guessed one.
    fn of(m: &Metadata) -> Option<Self> {
        let lens = m.lens_model.to_ascii_lowercase();
        if lens.contains("front") {
            return Some(Self::Front);
        }
        let f = m.focal_35mm;
        Some(match f {
            f if !f.is_finite() || f <= 0. => return None,
            f if f < 20. => Self::Ultrawide,
            f if f < 35. => Self::Wide,
            f if f < 150. => Self::Telephoto,
            _ => Self::SuperTelephoto,
        })
    }
}

/// An imported look whose base camera profile was not imported with it.
#[derive(Debug)]
pub struct MissingBase {
    /// The look's file name.
    pub file: String,
    /// The base profile it names.
    pub name: String,
}
impl std::fmt::Display for MissingBase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: Missing base camera profile {}. Import its matching base DCP together with the XMP profile",
            self.file, self.name
        )
    }
}
impl std::error::Error for MissingBase {}

/// The DNG `DefaultBlackRender` tag: whether the raw converter subtracts its
/// default black (the exposure ramp at Shadows 5) under this profile. Adobe's
/// camera-matching profiles say `None`, which keeps the camera's lifted shadows.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum BlackRender {
    #[default]
    Auto,
    None,
}
impl BlackRender {
    fn is_auto(&self) -> bool {
        *self == Self::Auto
    }
}
/// A camera profile's dynamic range (DNG 1.7 `ProfileDynamicRange`).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DynamicRange {
    #[default]
    Standard,
    High,
}
impl DynamicRange {
    fn is_standard(&self) -> bool {
        *self == Self::Standard
    }
}
/// How far `t` sits from the first calibration illuminant towards the second,
/// interpolated in inverse temperature as the DNG specification does.
fn weight(t: f32, kelvin1: f32, kelvin2: f32) -> f32 {
    let d = 1. / kelvin2 - 1. / kelvin1;
    if d.abs() < 1e-8 {
        0.
    } else {
        ((1. / t - 1. / kelvin1) / d).clamp(0., 1.)
    }
}
impl Table {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.dims[0] > 0
                && self.dims[1] >= 2
                && self.dims[2] > 0
                && self.dims.iter().all(|d| *d <= 256),
            "Invalid profile table dimensions"
        );
        ensure!(
            self.data.len() == self.dims.iter().product::<usize>() && self.data.len() <= 1_000_000,
            "Invalid profile table length"
        );
        ensure!(
            self.data.iter().all(|p| p.iter().all(|v| v.is_finite())
                && p[0].abs() <= 360.
                && (0. ..=10.).contains(&p[1])
                && (0. ..=10.).contains(&p[2])),
            "Invalid profile table value"
        );
        Ok(())
    }
    /// The table's hue shifts and saturation and value scales at `strength` of
    /// their effect (1 unchanged, 0 none).
    fn scaled(&self, strength: f32) -> Self {
        Self {
            data: self
                .data
                .iter()
                .map(|[h, s, v]| {
                    [
                        h * strength,
                        (1. + (s - 1.) * strength).max(0.),
                        (1. + (v - 1.) * strength).max(0.),
                    ]
                })
                .collect(),
            ..self.clone()
        }
    }
    fn lookup(&self, h: f32, s: f32, v: f32) -> [f32; 3] {
        let [nh, ns, nv] = self.dims;
        let coords = [
            h.rem_euclid(1.) * nh as f32,
            s.clamp(0., 1.) * (ns - 1) as f32,
            v.clamp(0., 1.) * (nv - 1) as f32,
        ];
        let base = coords.map(|v| v.floor() as usize);
        let f = std::array::from_fn::<_, 3, _>(|c| coords[c] - base[c] as f32);
        let mut out = [0.; 3];
        for z in 0..2 {
            for y in 0..2 {
                for x in 0..2 {
                    let ix = (base[0] + x) % nh;
                    let iy = (base[1] + y).min(ns - 1);
                    let iz = (base[2] + z).min(nv - 1);
                    let weight = [x, y, z]
                        .into_iter()
                        .enumerate()
                        .map(|(c, n)| if n == 0 { 1. - f[c] } else { f[c] })
                        .product::<f32>();
                    let p = self.data[(iz * nh + ix) * ns + iy];
                    for c in 0..3 {
                        out[c] += p[c] * weight;
                    }
                }
            }
        }
        out
    }
    /// [`Self::apply`] as the DNG SDK applies an HDR profile's table: a 3D table looks
    /// up and returns [`overrange`]-encoded values; a 2.5D table works on linear ones.
    fn apply_overrange(&self, rgb: [f32; 3], other: Option<&Table>, weight: f32) -> [f32; 3] {
        if self.dims[2] > 1 {
            self.apply(rgb.map(|v| overrange::encode(v.max(0.))), other, weight)
                .map(overrange::decode)
        } else {
            self.apply(rgb.map(|v| v.max(0.)), other, weight)
        }
    }
    fn apply(&self, rgb: [f32; 3], other: Option<&Table>, weight: f32) -> [f32; 3] {
        self.apply_faded(rgb, other, weight, false)
    }
    /// [`Self::apply`] as an ordinary profile's table renders in HDR. Above scene value
    /// 1, past a linear table's last value slice, its hue shift fades out over
    /// [`HDR_TABLE_FADE`] stops in place of holding the top slice's: held, it moved
    /// bright warm light toward yellow, up to 4° of ICtCp hue where Camera Raw 19.0.1
    /// keeps it (docs/records/hdr-stage1-results.md#hue-above-white). Channel by channel
    /// the result goes from the held one to the hue-unshifted one (the saturation and
    /// value scales kept, so a table that takes the color out keeps it out), each
    /// channel at least [`HDR_TABLE_FLOOR`] of the held one, so no channel falls as the
    /// light brightens and the brightness order survives any per-channel curve after.
    /// An sRGB-encoded table (a camera-matching profile's) holds its top slice, as
    /// measured (docs/records/hdr-stage1-results.md#srgb-encoded-tables).
    fn apply_hdr(&self, rgb: [f32; 3]) -> [f32; 3] {
        self.apply_faded(rgb, None, 0., true)
    }
    fn apply_faded(
        &self,
        rgb: [f32; 3],
        other: Option<&Table>,
        weight: f32,
        fade: bool,
    ) -> [f32; 3] {
        let rgb = rgb.map(|v| v.max(0.));
        let max = rgb.into_iter().fold(0f32, f32::max);
        let min = rgb.into_iter().fold(f32::INFINITY, f32::min);
        let d = max - min;
        let h = if d < (max * 1e-5).max(1e-9) {
            0.
        } else if max == rgb[0] {
            ((rgb[1] - rgb[2]) / d).rem_euclid(6.) / 6.
        } else if max == rgb[1] {
            ((rgb[2] - rgb[0]) / d + 2.) / 6.
        } else {
            ((rgb[0] - rgb[1]) / d + 4.) / 6.
        };
        let sat = if max > 0. { d / max } else { 0. };
        let encoded = self.srgb && self.dims[2] > 1;
        let v = if encoded { srgb_encode(max) } else { max };
        let mut delta = self.lookup(h, sat, v);
        if let Some(other) = other {
            let b = other.lookup(h, sat, v);
            for c in 0..3 {
                delta[c] = delta[c] * (1. - weight) + b[c] * weight;
            }
        }
        let held = Self::shifted(h, sat, v, delta, encoded);
        let w = if fade && !self.srgb {
            hdr_tone::smoothstep(0., HDR_TABLE_FADE, max.max(1e-12).log2())
        } else {
            0.
        };
        if w <= 0. {
            return held;
        }
        // Per channel, not by hue in HSV: a fading hue moved a color's luminance at a
        // given value, and keeping its luminance could multiply a near-blue's blue many
        // times over.
        let unshifted = Self::shifted(h, sat, v, [0., delta[1], delta[2]], encoded);
        std::array::from_fn(|c| {
            held[c] + w * (unshifted[c].max(HDR_TABLE_FLOOR * held[c]) - held[c])
        })
    }
    /// HSV `h`, `sat`, `v` (in the table's value encoding) through `delta`: its hue
    /// shift in degrees and its saturation and value scales.
    fn shifted(h: f32, sat: f32, v: f32, delta: [f32; 3], encoded: bool) -> [f32; 3] {
        let h = (h + delta[0] / 360.).rem_euclid(1.) * 6.;
        let s = (sat * delta[1]).clamp(0., 1.);
        // Preserve scene headroom beyond the SDR table domain instead of truncating highlights.
        let v = if encoded {
            crate::color::srgb_decode(v * delta[2])
        } else {
            v * delta[2]
        };
        let c = v * s;
        let x = c * (1. - (h % 2. - 1.).abs());
        let rgb = match h as usize {
            0 => [c, x, 0.],
            1 => [x, c, 0.],
            2 => [0., c, x],
            3 => [0., x, c],
            4 => [x, 0., c],
            _ => [c, 0., x],
        };
        rgb.map(|q| q + v - c)
    }
}
impl CameraProfile {
    /// This profile with its look at a Profile Amount (see `Enhanced::at_amount`).
    pub fn at_amount(&self, amount: f32) -> Self {
        Self {
            enhanced: self.enhanced.as_ref().map(|look| look.at_amount(amount)),
            ..self.clone()
        }
    }
    /// Whether this is an HDR camera profile (DNG 1.7 `ProfileDynamicRange` 1).
    pub fn is_hdr(&self) -> bool {
        self.dynamic_range == DynamicRange::High
    }
    /// Whether this is a look with Lightroom's Profile Amount.
    pub fn supports_amount(&self) -> bool {
        self.enhanced.as_ref().is_some_and(|e| e.amount.is_some())
    }
    pub fn validate(&self) -> Result<()> {
        if let Some(look) = &self.enhanced {
            look.validate()?;
        }
        ensure!(
            !self.name.is_empty()
                && !self.camera.is_empty()
                && self.name.len() < 1024
                && self.camera.len() < 1024,
            "Invalid profile identity"
        );
        ensure!(
            [self.kelvin1, self.kelvin2]
                .iter()
                .all(|v| (1500. ..=25000.).contains(v)),
            "Unsupported profile illuminant"
        );
        ensure!(
            self.color1
                .iter()
                .chain(self.color2.iter())
                .flatten()
                .flatten()
                .chain(self.forward1.iter().flatten())
                .chain(self.forward2.iter().flatten())
                .all(|v| v.is_finite() && v.abs() < 10.),
            "Invalid profile matrix"
        );
        ensure!(
            self.color2.is_none() || self.color1.is_some(),
            "Second color matrix requires the first"
        );
        for matrix in self.color1.iter().chain(self.color2.iter()) {
            let [a, b, c] = *matrix;
            let determinant = a[0] * (b[1] * c[2] - b[2] * c[1])
                - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0]);
            ensure!(determinant.abs() > 1e-8, "Singular profile color matrix");
        }
        ensure!(
            self.exposure.is_finite() && self.exposure.abs() <= 5.,
            "Invalid profile exposure"
        );
        for t in [&self.hue1, &self.hue2, &self.look].into_iter().flatten() {
            t.validate()?;
        }
        if let (Some(a), Some(b)) = (&self.hue1, &self.hue2) {
            ensure!(
                a.dims == b.dims && a.srgb == b.srgb,
                "Inconsistent profile tables"
            );
        }
        ensure!(
            self.tone.len() >= 2
                && self.tone.len() <= 65536
                && self
                    .tone
                    .iter()
                    .flatten()
                    .all(|v| v.is_finite() && (0. ..=1.).contains(v))
                && self
                    .tone
                    .windows(2)
                    .all(|p| p[0][0] < p[1][0] && p[0][1] <= p[1][1]),
            "Invalid profile tone curve"
        );
        Ok(())
    }
    pub fn ensure_camera(&self, m: &Metadata) -> Result<()> {
        if camera_fits(&self.camera, m) {
            return Ok(());
        }
        Err(OtherCamera {
            profile: self.camera.clone(),
            photo: format!("{} {}", m.make, m.model),
        }
        .into())
    }
    /// The per-channel gains from the profile's camera neutral to the
    /// samples': the DNG's diagonal CameraCalibration when it is the
    /// profile's, Adobe's reference calibration, and a linear raw DNG's
    /// AnalogBalance, whatever the profile.
    fn neutral_calibration(&self, m: &Metadata) -> [f32; 3] {
        let analog = m.dng_analog_balance.unwrap_or([1.; 3]);
        let calibration = self.camera_calibration(m);
        std::array::from_fn(|c| calibration[c] * analog[c])
    }
    fn camera_calibration(&self, m: &Metadata) -> [f32; 3] {
        if m.baseline_exposure.is_some() {
            m.dng_neutral_calibration
                .as_ref()
                .filter(|c| {
                    c.signature
                        == self
                            .matrix_calibration_signature
                            .as_deref()
                            .unwrap_or(&self.calibration_signature)
                })
                .map_or([1.; 3], |c| c.gains)
        } else if self.calibration_signature == "com.adobe" {
            crate::camera_profiles::reference::neutral_calibration(m)
        } else {
            [1.; 3]
        }
    }
    fn color_matrix(&self, temperature: f32) -> Option<Matrix> {
        let a = self.color1?;
        let b = self.color2.unwrap_or(a);
        let w = self.weight(temperature);
        Some(std::array::from_fn(|i| {
            std::array::from_fn(|j| a[i][j] * (1. - w) + b[i][j] * w)
        }))
    }
    pub fn white_balance(&self, temperature: f32, tint: f32, m: &Metadata) -> Option<[f32; 3]> {
        self.white_balance_calibrated(temperature, tint, m, self.neutral_calibration(m))
    }
    fn white_balance_calibrated(
        &self,
        temperature: f32,
        tint: f32,
        m: &Metadata,
        calibration: [f32; 3],
    ) -> Option<[f32; 3]> {
        let [x, y] = crate::camera_profiles::temperature::xy(temperature, tint);
        let neutral = mul(
            self.color_matrix(temperature)?,
            [x / y, 1., (1. - x - y) / y],
        );
        if neutral.iter().any(|v| !v.is_finite() || *v <= 0.) {
            return None;
        }
        let gains: [f32; 3] =
            std::array::from_fn(|c| 1. / (calibration[c] * neutral[c] * m.wb[c].max(1e-6)));
        // The DNG SDK scales the camera white to a largest channel of 1, so no raw channel is
        // darkened. That is green for most whites, and the scale stays as it was there.
        let least = (0..3)
            .map(|c| gains[c] * m.wb[c].max(1e-6))
            .fold(f32::MAX, f32::min);
        Some(gains.map(|v| (v / least).clamp(0.01, 100.)))
    }
    pub fn as_shot_white_balance(&self, m: &Metadata) -> Option<[f32; 2]> {
        self.as_shot_calibrated(m, self.neutral_calibration(m))
    }
    fn as_shot_calibrated(&self, m: &Metadata, calibration: [f32; 3]) -> Option<[f32; 2]> {
        let neutral = std::array::from_fn(|c| 1. / (m.wb[c].max(1e-6) * calibration[c]));
        let mut xy = [0.3457, 0.3585];
        for pass in 0..30 {
            let temperature = crate::camera_profiles::temperature::from_xy(xy)[0];
            let xyz = mul(
                crate::color::inverse(self.color_matrix(temperature)?),
                neutral,
            );
            let sum: f32 = xyz.iter().sum();
            if sum <= 0. || !sum.is_finite() {
                return None;
            }
            let next = [xyz[0] / sum, xyz[1] / sum];
            let change = (next[0] - xy[0]).abs() + (next[1] - xy[1]).abs();
            xy = if pass == 29 {
                [(xy[0] + next[0]) * 0.5, (xy[1] + next[1]) * 0.5]
            } else {
                next
            };
            if change < 1e-7 {
                break;
            }
        }
        Some(crate::camera_profiles::temperature::from_xy(xy))
    }
    /// How far between its two illuminants' tables the profile is at `t` kelvin.
    pub fn weight(&self, t: f32) -> f32 {
        weight(t, self.kelvin1, self.kelvin2)
    }
    /// [`Self::camera_matrix`] at the white `temperature` and `tint`. A profile without
    /// forward matrices of its own adapts that white to D50 by Bradford, as the DNG SDK
    /// does for such a profile, rather than adapting D65 for every white. These are the
    /// profiles whose forward matrix [`Self::camera_matrix_default`] derived from the
    /// ColorMatrix at D65: the ColorMatrix fallback, RAWmakase Standard and Color, and
    /// every look composed or fitted on them, perhaps with a fitted look's grey tint
    /// ([`fitted::with_grey_gains`]), which the adaptation keeps. They are recognised by
    /// their matrices, not their names, so a look's own name or a profile stored in a
    /// saved edit takes the same rule. Any other profile keeps its forward matrices.
    pub fn camera_matrix_at(&self, temperature: f32, tint: f32) -> Matrix {
        let Some(tint_matrix) = self.color_matrix_tint() else {
            return self.camera_matrix(temperature);
        };
        let Some(cm) = self.color1 else {
            return self.camera_matrix(temperature);
        };
        let xyz = |[x, y]: [f32; 2]| [x / y, 1., (1. - x - y) / y];
        let white = xyz(crate::camera_profiles::temperature::xy(temperature, tint));
        let Some(scaled) = color_matrix_scaled(cm, white) else {
            return self.camera_matrix(temperature);
        };
        let adapt = crate::model::white_balance::map_white(white, xyz([0.3457, 0.3585]));
        matmul(XYZ_TO_PRO, matmul(tint_matrix, matmul(adapt, scaled)))
    }
    /// For a profile whose forward matrix is its ColorMatrix's at D65
    /// ([`Self::camera_matrix_default`]), the XYZ matrix in front of that derivation:
    /// the identity, or a fitted look's grey tint, diagonal on linear ProPhoto. `None`
    /// for a profile with forward matrices of its own. A fitted matrix base
    /// ([`fitted::matrix_base`]) derives its ColorMatrix from its forward matrix, so
    /// the two agree at D65 there too; it is told apart by its identity
    /// ([`fitted::is_uncalibrated_base`]), which its looks keep as their base's name.
    fn color_matrix_tint(&self) -> Option<Matrix> {
        if fitted::is_uncalibrated_base(self) {
            return None;
        }
        let cm = self.color1?;
        if self.color2.is_some() || self.forward1 != self.forward2 {
            return None;
        }
        let derived = matmul(D65_TO_D50, color_matrix_scaled(cm, D65)?);
        let tint = matmul(self.forward1, crate::color::inverse(derived));
        // A grey tint is diagonal on linear ProPhoto; a forward matrix of its own is not.
        let pro = matmul(XYZ_TO_PRO, matmul(tint, crate::color::inverse(XYZ_TO_PRO)));
        let diagonal = (0..3).all(|i| {
            (0..3).all(|j| i == j || pro[i][j].abs() <= 1e-4 * pro[i][i].abs())
                && pro[i][i].is_finite()
                && pro[i][i] > 0.
        });
        diagonal.then_some(tint)
    }

    pub fn camera_matrix(&self, t: f32) -> Matrix {
        let w = self.weight(t);
        matmul(
            XYZ_TO_PRO,
            std::array::from_fn(|i| {
                std::array::from_fn(|j| self.forward1[i][j] * (1. - w) + self.forward2[i][j] * w)
            }),
        )
    }
    /// The stops [`Self::camera_color`] raises its color by after the matrix and
    /// tables (the profile's baseline exposure offset).
    pub fn exposure(&self) -> f32 {
        self.exposure
    }
    /// Whether this profile is RAWmakase's own matrix-only base
    /// ([`open::STANDARD`]) or a look layered on it (such as [`open::COLOR`] or a
    /// creative/LUT look), without measured forward matrices or a HueSatMap, where
    /// inverting the 3×3 ColorMatrix can drive narrowband LED colors negative in
    /// linear ProPhoto RGB.
    ///
    /// Fuji-ish film looks ([`film_looks::base`]) are excluded on purpose: they
    /// keep both illuminants' `color2` set so [`Self::color_matrix_tint`] returns
    /// `None`, preserving their measured patch fits.
    pub fn uses_open_gamut_clamp(&self) -> bool {
        self.hue1.is_none()
            && (self.name == open::STANDARD
                || self
                    .enhanced
                    .as_ref()
                    .is_some_and(|e| e.base_name == open::STANDARD))
            && self.color_matrix_tint().is_some()
    }
    pub fn camera_color(&self, p: [f32; 3], matrix: Matrix, t: f32) -> [f32; 3] {
        self.camera_color_with_clamp(p, matrix, t, self.uses_open_gamut_clamp())
    }
    /// [`Self::camera_color`] with [`Self::uses_open_gamut_clamp`] precomputed by
    /// the caller so hot pixel loops do not re-evaluate the profile's matrices per
    /// pixel.
    pub fn camera_color_with_clamp(
        &self,
        p: [f32; 3],
        matrix: Matrix,
        t: f32,
        open_gamut_clamp: bool,
    ) -> [f32; 3] {
        self.table_color(mul(matrix, p), self.weight(t), open_gamut_clamp)
    }
    /// The rest of [`Self::camera_color_with_clamp`] once the camera matrix is applied:
    /// linear ProPhoto RGB in, the HueSatMaps blended by `weight` ([`Self::weight`]).
    pub fn table_color(&self, mut rgb: [f32; 3], weight: f32, open_gamut_clamp: bool) -> [f32; 3] {
        if open_gamut_clamp {
            rgb = clamp_gamut_hue_preserving(rgb);
        }
        if let Some(table) = &self.hue1 {
            rgb = if self.is_hdr() {
                table.apply_overrange(rgb, self.hue2.as_ref(), weight)
            } else {
                table.apply(rgb, self.hue2.as_ref(), weight)
            };
        }
        mul(PRO_TO_RGB, rgb).map(|v| v * 2f32.powf(self.exposure))
    }
    /// The profile's look and tone curve: linear ProPhoto RGB from the scene tone stage
    /// in, linear sRGB-primaries display RGB out.
    pub fn finish(&self, pro: [f32; 3]) -> [f32; 3] {
        self.finish_with(pro, |p| p)
    }
    /// [`Self::finish`], applying `between_look_and_tone` to linear ProPhoto RGB after
    /// the profile's look tables and before its tone curve (where Camera Raw 18.7
    /// applies Vibrance).
    pub fn finish_with(
        &self,
        pro: [f32; 3],
        between_look_and_tone: impl FnOnce([f32; 3]) -> [f32; 3],
    ) -> [f32; 3] {
        let mut p = pro;
        if let Some(table) = &self.look {
            p = table.apply(p, None, 0.);
        }
        if let Some(look) = &self.enhanced {
            p = look.apply_table(p);
        }
        p = between_look_and_tone(p);
        let evaluate = |v: f32| evaluate_tone(&self.tone, v);
        // Map the darkest and brightest channels; preserve the middle channel's
        // relative position. This preserves hue without flattening saturation.
        p = p.map(|v| v.clamp(0., 1.));
        let low = p.into_iter().fold(f32::INFINITY, f32::min);
        let high = p.into_iter().fold(0., f32::max);
        let a = evaluate(low);
        let b = evaluate(high);
        p = if high - low > 1e-8 {
            p.map(|v| a + (b - a) * (v - low) / (high - low))
        } else {
            [a; 3]
        };
        if let Some(look) = &self.enhanced {
            p = look.apply_curve(p);
        }
        mul(PRO_TO_RGB, p)
    }
    /// [`Self::finish_with`] without the profile's tone curve: its look tables,
    /// `between_look_and_tone`, then each channel clipped to 0–1 and the look's curve.
    /// The profile's colour stays as it is; its tone curve, a rendition of a scene for
    /// display, is left out (a scanned negative converted to a print, which is one
    /// already).
    pub fn finish_without_tone(
        &self,
        pro: [f32; 3],
        between_look_and_tone: impl FnOnce([f32; 3]) -> [f32; 3],
    ) -> [f32; 3] {
        let mut p = pro;
        if let Some(table) = &self.look {
            p = table.apply(p, None, 0.);
        }
        if let Some(look) = &self.enhanced {
            p = look.apply_table(p);
        }
        p = between_look_and_tone(p).map(|v| v.clamp(0., 1.));
        if let Some(look) = &self.enhanced {
            p = look.apply_curve(p);
        }
        mul(PRO_TO_RGB, p)
    }
    /// [`Self::finish`] for an SDR rendered file: applies `&self.tone` with Camera Raw's
    /// PV2012 hue-ratio-preserving operator ([`pv2012_tone`]) instead of PV2010 DNG
    /// RGBTone, matching Camera Raw 18.7's `ProcessVersion = 15.4` rendering of SDR
    /// rendered files while leaving RAW rendering untouched.
    pub fn finish_rendered(&self, pro: [f32; 3]) -> [f32; 3] {
        self.finish_rendered_with(pro, |p| p)
    }
    /// [`Self::finish_rendered`], applying `between_look_and_tone` to linear ProPhoto RGB
    /// after the profile's look tables and before its tone curve (where Camera Raw applies
    /// Color Priority post-crop vignette).
    pub fn finish_rendered_with(
        &self,
        pro: [f32; 3],
        between_look_and_tone: impl FnOnce([f32; 3]) -> [f32; 3],
    ) -> [f32; 3] {
        let mut p = pro;
        if let Some(table) = &self.look {
            p = table.apply(p, None, 0.);
        }
        if let Some(look) = &self.enhanced {
            p = look.apply_table(p);
        }
        p = between_look_and_tone(p);
        p = pv2012_tone(p, |v| evaluate_tone(&self.tone, v));
        if let Some(look) = &self.enhanced {
            p = look.apply_curve(p);
        }
        mul(PRO_TO_RGB, p)
    }
}
impl CameraProfile {
    /// How this profile's tone curve renders in HDR, or why it cannot yet. A look's
    /// tables, curve and split toning render in HDR (`super::hdr_look`, and color
    /// grading's HDR domain for its split toning); its sliders are checked as the
    /// user's (`model::hdr::check_recipe`).
    pub fn hdr_tone(&self) -> Result<hdr_tone::HdrTone> {
        // An sRGB-encoded table looks up its value in its own encoding: an ordinary
        // profile's as in SDR, the encoding extended above white, and an HDR profile's
        // on the overrange-encoded value, as Camera Raw 18.7 renders both
        // (docs/records/hdr-stage1-results.md#srgb-encoded-tables).
        if self.is_hdr() {
            Ok(hdr_tone::HdrTone::Overrange)
        } else {
            hdr_tone::HdrTone::ordinary(&self.tone)
        }
    }
    /// [`Self::finish`] for an HDR render with `tone` (from [`Self::hdr_tone`]): nothing
    /// is clipped at white. An HDR profile's look table works on overrange-encoded
    /// values and its curve maps them, as the DNG SDK renders it; an ordinary
    /// profile's table keeps the values above white it scales, a linear one's hue shift
    /// fading out above scene value 1 ([`Table::apply_hdr`]), and its curve is the
    /// measured extension. An HDR profile's curve applies DNG RGBTone fashion; an
    /// ordinary one's so below white and channel by channel above it
    /// ([`hdr_tone::channels_above_white`]).
    ///
    /// A look's table applies after the profile's, on overrange-encoded values, and
    /// its curve after the profile's, by `look` (from [`Self::hdr_look`]).
    pub fn finish_hdr(
        &self,
        pro: [f32; 3],
        tone: &hdr_tone::HdrTone,
        look: Option<&hdr_look::LookTone>,
    ) -> [f32; 3] {
        self.finish_hdr_with(pro, tone, look, |p| p)
    }
    /// [`Self::finish_hdr`], applying `between_look_and_tone` to linear ProPhoto RGB
    /// after the profile's and look's 3D tables and before the profile's HDR tone curve
    /// (where Color Priority darkening vignette runs).
    pub fn finish_hdr_with(
        &self,
        pro: [f32; 3],
        tone: &hdr_tone::HdrTone,
        look: Option<&hdr_look::LookTone>,
        between_look_and_tone: impl FnOnce([f32; 3]) -> [f32; 3],
    ) -> [f32; 3] {
        let mut p = pro.map(|v| v.max(0.));
        if let Some(table) = &self.look {
            p = if self.is_hdr() {
                table.apply_overrange(p, None, 0.)
            } else {
                table.apply_hdr(p)
            };
        }
        if let Some(enhanced) = &self.enhanced {
            p = enhanced.apply_table_hdr(p);
        }
        p = between_look_and_tone(p);
        let p = match tone {
            hdr_tone::HdrTone::Overrange => {
                // RGBTone on the encoded values, as the SDK does, then decoded.
                let e = p.map(|v| overrange::encode(v.max(0.)));
                rgb_tone(e, |x| self.overrange_curve(x)).map(overrange::decode)
            }
            tone => {
                let p = p.map(|v| v.max(0.));
                let curve = |x: f32| tone.evaluate(&self.tone, x);
                hdr_tone::channels_above_white(p, rgb_tone(p, curve), curve)
            }
        };
        let p = match (&self.enhanced, look) {
            (Some(enhanced), Some(look)) => look.apply(enhanced.curve(), p),
            _ => p,
        };
        mul(PRO_TO_RGB, p)
    }
    /// An HDR profile's curve on overrange-encoded values, along its slope above 1.
    fn overrange_curve(&self, x: f32) -> f32 {
        if x <= 1. {
            evaluate_tone(&self.tone, x)
        } else {
            let top = evaluate_tone(&self.tone, 1.);
            top + (x - 1.) * (top - evaluate_tone(&self.tone, 0.999)) / 0.001
        }
    }
    /// How this profile's look curve renders in HDR; `None` without a look, or when its
    /// curve is the identity. Camera Raw 18.7 renders a look whose curve is the
    /// identity (a `.cube` look's) unchanged up to 32 times white, not held at
    /// [`hdr_look::PEAK`] as a curve that ends at white is.
    pub fn hdr_look(&self) -> Option<hdr_look::LookTone> {
        let curve = self.enhanced.as_ref()?.curve();
        (!curve.is_identity()).then(|| hdr_look::LookTone::of(curve))
    }
}
/// Projects linear ProPhoto RGB colors with a negative channel back along the ray
/// toward achromatic (`max(R, G, B)`) until the smallest channel reaches 0.
/// In-gamut colors (`min >= 0`) are returned unchanged, and out-of-gamut colors
/// keep their ProPhoto hue angle and exposure linearity instead of rotating
/// toward cyan/blue when clamped per channel.
fn clamp_gamut_hue_preserving(rgb: [f32; 3]) -> [f32; 3] {
    let ach = rgb[0].max(rgb[1]).max(rgb[2]);
    let mn = rgb[0].min(rgb[1]).min(rgb[2]);
    if mn < 0. && ach > 0. {
        let denom = ach - mn;
        if denom > 0. && denom.is_finite() {
            let scale = ach / denom;
            return rgb.map(|c| (ach - (ach - c) * scale).max(0.));
        }
    }
    rgb
}
/// DNG RGBTone: `curve` maps the brightest and darkest channel; the middle one keeps
/// its relative place between them.
fn rgb_tone(p: [f32; 3], curve: impl Fn(f32) -> f32) -> [f32; 3] {
    let low = p.into_iter().fold(f32::INFINITY, f32::min);
    let high = p.into_iter().fold(f32::NEG_INFINITY, f32::max);
    let (a, b) = (curve(low), curve(high));
    if high - low > 1e-8 {
        p.map(|v| a + (b - a) * (v - low) / (high - low))
    } else {
        [b; 3]
    }
}
/// A profile's tables as the GPU develop stage reads them (see `develop::gpu`).
pub struct GpuTables<'a> {
    /// HueSatMap for this temperature: the first table, the second and its weight.
    pub hue: Option<(&'a Table, Option<&'a Table>, f32)>,
    pub look: Option<&'a Table>,
    pub enhanced: Option<&'a Table>,
    pub enhanced_curve: Option<&'a crate::color::curve::CurveLut>,
    pub tone: &'a [[f32; 2]],
    pub exposure_scale: f32,
}
impl Table {
    pub fn dims(&self) -> [usize; 3] {
        self.dims
    }
    pub fn data(&self) -> &[[f32; 3]] {
        &self.data
    }
    pub fn srgb(&self) -> bool {
        self.srgb
    }
}
impl CameraProfile {
    pub fn black_render(&self) -> BlackRender {
        self.black_render
    }
    pub fn gpu_tables(&self, temperature: f32) -> GpuTables<'_> {
        GpuTables {
            hue: self
                .hue1
                .as_ref()
                .map(|t| (t, self.hue2.as_ref(), self.weight(temperature))),
            look: self.look.as_ref(),
            enhanced: self.enhanced.as_ref().and_then(|e| e.table.as_ref()),
            enhanced_curve: self.enhanced.as_ref().map(|e| e.curve.as_ref()),
            tone: &self.tone,
            exposure_scale: 2f32.powf(self.exposure),
        }
    }
    /// RAWmakase Color as a creative look with Lightroom's Profile Amount, named
    /// "Test Creative", for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn creative_for_test(m: &Metadata) -> Self {
        let mut p = open::color(m).unwrap();
        p.name = "Test Creative".into();
        p.enhanced.as_mut().unwrap().amount = Some(enhanced::AmountRange {
            table_min: 0.,
            table_max: 2.,
        });
        p
    }
    /// This profile with each kind of RGB table (see `rgb_table::tests::variety`) in
    /// its look, at amounts below, at and above the table's own.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_test_rgb_tables(self) -> Vec<Self> {
        let tables = rgb_table::tests::variety();
        let amounts = [0.7, 1., 1.5, 2., 1.25, 1.1, 1.6];
        assert_eq!(tables.len(), amounts.len(), "an amount for each table");
        tables
            .into_iter()
            .zip(amounts)
            .map(|(table, amount)| {
                let mut p = self.clone();
                let look = p.enhanced.as_mut().expect("a profile with a look");
                look.rgb = Some(enhanced::RgbLook::for_test(table, amount));
                p
            })
            .collect()
    }
    /// `self` with the look a `.cube` imports as over it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_cube_for_test(&self, cube: &str) -> Result<Self> {
        let converted = cube_look::convert(cube.as_bytes(), LutSpace::Srgb)?;
        enhanced::LookFile::parse(&cube_look::look_xmp(&converted, "Cube", ""))?.compose(self)
    }
    /// This profile with a look of an HSV table that scales value by `scale` of the
    /// value's place (0–1) over `values` divisions, linearly encoded, and the curve
    /// through `points` (sRGB-encoded, 0–1), for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_test_look(
        mut self,
        values: usize,
        scale: impl Fn(f32) -> f32,
        points: &[[f32; 2]],
    ) -> Self {
        let table = Table {
            dims: [4, 2, values],
            data: (0..values)
                .flat_map(|v| {
                    let place = v as f32 / (values - 1).max(1) as f32;
                    [[0., 1., scale(place)]; 8]
                })
                .collect(),
            srgb: false,
        };
        let mut look = enhanced::Enhanced::for_test(table);
        look.curve = Box::new(crate::color::curve::CurveLut::new(
            &crate::color::curve::ToneCurve {
                points: points.to_vec(),
                ..Default::default()
            },
        ));
        self.enhanced = Some(look);
        self
    }
    /// This profile's look with Red, Green and Blue curves through `points`
    /// (sRGB-encoded, 0–1), for tests. The profile must have a look.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_test_look_channels(mut self, points: [&[[f32; 2]]; 3]) -> Self {
        let look = self.enhanced.as_mut().expect("a look");
        look.channels = Some(Box::new(points.map(|points| {
            crate::color::curve::CurveLut::new(&crate::color::curve::ToneCurve {
                points: points.to_vec(),
                ..Default::default()
            })
        })));
        self
    }
    /// This profile marked HDR (`ProfileDynamicRange` 1), for tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn as_hdr_for_test(mut self) -> Self {
        self.dynamic_range = DynamicRange::High;
        self
    }
    /// A profile whose look table is 3D and sRGB-encoded, as camera-matching
    /// profiles' are, changing nothing at no saturation, for GPU tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_test_srgb_look(mut self) -> Self {
        let dims = [36, 8, 16];
        self.look = Some(Table {
            dims,
            data: (0..dims.iter().product::<usize>())
                .map(|i| {
                    let f = i as f32 * 0.29 + 0.5;
                    let s = (i % dims[1]) as f32 / (dims[1] - 1) as f32;
                    let v = (i / (dims[0] * dims[1])) as f32 / (dims[2] - 1) as f32;
                    [
                        f.sin() * 6. * s,
                        1. + 0.12 * f.cos() * s,
                        1. + 0.1 * s * (1. - v),
                    ]
                })
                .collect(),
            srgb: true,
        });
        self
    }
    /// [`Self::with_test_srgb_look`] with its look table linearly encoded, as Adobe
    /// Standard's are, for GPU tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_test_linear_look(self) -> Self {
        let mut profile = self.with_test_srgb_look();
        if let Some(look) = &mut profile.look {
            look.srgb = false;
        }
        profile
    }
    /// This profile with linearly encoded 3D hue/saturation tables and a 3D look table,
    /// which an HDR profile looks up on overrange-encoded values, for GPU tests. As in
    /// real profiles, the tables change nothing at no saturation, where a near-neutral
    /// color's hue is undefined.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_test_hdr_tables(mut self) -> Self {
        let table = |dims: [usize; 3], seed: f32| Table {
            dims,
            data: (0..dims.iter().product::<usize>())
                .map(|i| {
                    let f = i as f32 * 0.37 + seed;
                    // The saturation division, 0 to 1 (`Table::lookup`'s layout).
                    let s = (i % dims[1]) as f32 / (dims[1] - 1) as f32;
                    [
                        f.sin() * 8. * s,
                        1. + 0.15 * f.cos() * s,
                        1. + 0.08 * (f * 1.7).sin() * s,
                    ]
                })
                .collect(),
            srgb: false,
        };
        self.hue1 = Some(table([90, 30, 8], 0.));
        self.hue2 = Some(table([90, 30, 8], 1.));
        self.kelvin1 = 2856.;
        self.kelvin2 = 6504.;
        self.look = Some(table([36, 8, 16], 2.));
        self
    }
    /// A profile with hue/saturation, look and enhanced-look tables for GPU tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_test_tables(mut self) -> Self {
        let table = |dims: [usize; 3], srgb: bool, seed: f32| Table {
            dims,
            data: (0..dims.iter().product::<usize>())
                .map(|i| {
                    let f = i as f32 * 0.37 + seed;
                    [
                        f.sin() * 12.,
                        1. + 0.2 * f.cos(),
                        1. + 0.1 * (f * 1.7).sin(),
                    ]
                })
                .collect(),
            srgb,
        };
        self.hue1 = Some(table([90, 30, 1], false, 0.));
        self.hue2 = Some(table([90, 30, 1], false, 1.));
        self.kelvin1 = 2856.;
        self.kelvin2 = 6504.;
        self.look = Some(table([36, 8, 16], true, 2.));
        self.exposure = 0.2;
        self.enhanced = Some(enhanced::Enhanced::for_test(table([24, 6, 8], true, 3.)));
        self
    }
    /// [`Self::with_test_tables`] with each table's cells at zero saturation the
    /// identity at every hue, as a real profile's neutral column is: a neutral then
    /// looks up the same cells whatever hue its float noise gives it.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_neutral_test_tables(self) -> Self {
        let mut p = self.with_test_tables();
        let enhanced = p.enhanced.as_mut().and_then(|e| e.table.as_mut());
        for t in [p.hue1.as_mut(), p.hue2.as_mut(), p.look.as_mut(), enhanced]
            .into_iter()
            .flatten()
        {
            let [nh, ns, nv] = t.dims;
            for iz in 0..nv {
                for ix in 0..nh {
                    t.data[(iz * nh + ix) * ns] = [0., 1., 1.];
                }
            }
        }
        p
    }
}
/// Bradford adaptation from D65 to the D50 profile connection space.
const D65_TO_D50: Matrix = [
    [1.0478112, 0.0228866, -0.0501270],
    [0.0295424, 0.9904844, -0.0170491],
    [-0.0092345, 0.0150436, 0.7521316],
];
const D65: [f32; 3] = [0.95047, 1., 1.08883];
/// Lightroom's profile for rendered files.
pub const EMBEDDED: &str = "Embedded";
impl CameraProfile {
    /// Lightroom's "Embedded" profile for rendered files: it renders a rendered file's
    /// pseudo-scene (`develop::rendered`) with Camera Raw's default tone curve; its
    /// color is linear ProPhoto as it is (no matrix or tables).
    pub fn embedded(m: &Metadata) -> Self {
        // camera RGB is linear ProPhoto D50, so XYZ_TO_PRO · forward = identity.
        let forward = crate::color::inverse(XYZ_TO_PRO);
        Self {
            name: EMBEDDED.into(),
            camera: format!("{} {}", m.make, m.model),
            copyright: String::new(),
            enhanced: None,
            color1: None,
            calibration_signature: String::new(),
            matrix_calibration_signature: None,
            color2: None,
            forward1: forward,
            forward2: forward,
            kelvin1: 6504.,
            kelvin2: 6504.,
            hue1: None,
            hue2: None,
            look: None,
            tone: default_tone(),
            exposure: 0.,
            black_render: BlackRender::None,
            dynamic_range: DynamicRange::Standard,
        }
    }
    /// Re-hosts this profile's creative look (`enhanced`, plus any SDR DCP `look`
    /// table and `ProfileToneCurve`) over a rendered file's [`Self::embedded`] base
    /// profile, dropping camera-specific RAW matrices, baseline exposure, and HDR
    /// overrange-encoded DCP tables/curves so the look can be baked into an sRGB 3D LUT.
    pub fn over_embedded(&self, m: &Metadata) -> Self {
        let mut p = Self::embedded(m);
        p.name = self.name.clone();
        p.enhanced = self.enhanced.clone();
        if !self.is_hdr() {
            p.look = self.look.clone();
            p.tone = self.tone.clone();
        }
        p
    }
    /// This profile as an HDR file's master renders it: with a linear tone curve, which
    /// renders in HDR as the identity ([`hdr_tone::HdrTone::Identity`]), so the file's
    /// light is its scene. Camera Raw 18.7 renders an HDR PQ file at its own settings
    /// as its light, and its Exposure and Temp as gains of the light at every level
    /// (docs/records/hdr-stage1-results.md#hdr-files), as a linear curve renders a
    /// scene. A look keeps its own table and curve.
    pub fn for_hdr_light(&self) -> Self {
        let mut p = self.clone();
        p.tone = vec![[0., 0.], [1., 1.]];
        p
    }
    pub fn is_embedded(&self) -> bool {
        self.name == EMBEDDED && self.color1.is_none() && self.look.is_none()
    }
    /// The profile as loaded from a saved edit: the Embedded profile takes Camera
    /// Raw's default tone curve, whatever curve it was saved with (the profile is a
    /// definition, not something the photo carries). Any other profile is unchanged.
    pub(crate) fn loaded(mut self) -> Self {
        if self.is_embedded() {
            self.tone = default_tone();
        }
        self
    }
    /// The DNG rendering of a file that carries only a ColorMatrix: the decoder's
    /// XYZ-to-camera matrix, no hue/look tables, and the published ACR 3 default tone curve. This is the
    /// neutral starting point when the user has imported no camera profile.
    pub fn camera_matrix_default(m: &Metadata) -> Option<Self> {
        let cm = m.cam_xyz;
        let [a, b, c] = cm;
        let det = a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
            + a[2] * (b[0] * c[1] - b[1] * c[0]);
        if !det.is_finite() || det.abs() < 1e-8 {
            return None;
        }
        // White-balanced camera values of 1 are the illuminant's neutral, mapped to D50 white.
        let forward = matmul(D65_TO_D50, color_matrix_scaled(cm, D65)?);
        let p = Self {
            name: "Camera Matrix".into(),
            camera: format!("{} {}", m.make, m.model),
            copyright: String::new(),
            enhanced: None,
            color1: Some(cm),
            calibration_signature: String::new(),
            matrix_calibration_signature: m.dng_matrix_profile_signature.clone(),
            color2: None,
            forward1: forward,
            forward2: forward,
            kelvin1: 6504.,
            kelvin2: 6504.,
            hue1: None,
            hue2: None,
            look: None,
            tone: default_tone(),
            exposure: 0.,
            black_render: BlackRender::Auto,
            dynamic_range: DynamicRange::Standard,
        };
        p.validate().ok()?;
        Some(p)
    }
}
/// The color matrix `cm` (XYZ to camera) inverted and scaled so that white-balanced
/// camera values of 1 are `white` (XYZ); `None` when `cm` makes `white` no positive
/// camera neutral.
fn color_matrix_scaled(cm: Matrix, white: [f32; 3]) -> Option<Matrix> {
    let neutral = mul(cm, white);
    if neutral.iter().any(|v| !v.is_finite() || *v <= 0.) {
        return None;
    }
    let inv = crate::color::inverse(cm);
    Some(std::array::from_fn(|i| {
        std::array::from_fn(|j| inv[i][j] * neutral[j])
    }))
}
/// A profile tone curve's `points` at `x` (clamped to 0…1), linearly between points.
fn evaluate_tone(points: &[[f32; 2]], x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    let i = points
        .partition_point(|p| p[0] <= x)
        .saturating_sub(1)
        .min(points.len() - 2);
    let a = points[i];
    let b = points[i + 1];
    let t = ((x - a[0]) / (b[0] - a[0])).clamp(0., 1.);
    a[1] * (1. - t) + b[1] * t
}

/// The DNG SDK's default tone curve (ACR3) as profile tone points.
pub fn default_tone() -> Vec<[f32; 2]> {
    dng_tone::DEFAULT_TONE
        .iter()
        .enumerate()
        .map(|(i, y)| [i as f32 / 1024., *y])
        .collect()
}

/// [`default_tone`] at `x`, as [`CameraProfile::finish`] evaluates a tone curve.
pub fn default_tone_at(x: f32) -> f32 {
    static POINTS: std::sync::OnceLock<Vec<[f32; 2]>> = std::sync::OnceLock::new();
    evaluate_tone(POINTS.get_or_init(default_tone), x)
}

/// Exact piecewise-linear inverse of [`default_tone_at`] on `[0, 1]`.
pub fn default_tone_inv_at(y: f32) -> f32 {
    if !y.is_finite() || y <= 0. {
        return 0.;
    }
    if y >= 1. {
        return 1.;
    }
    let table = &dng_tone::DEFAULT_TONE;
    let k = table.partition_point(|&v| v < y);
    if k == 0 {
        return 0.;
    }
    if k >= table.len() {
        return 1.;
    }
    let (y0, y1) = (table[k - 1], table[k]);
    let t = if y1 > y0 { (y - y0) / (y1 - y0) } else { 0. };
    ((k - 1) as f32 + t) / (table.len() - 1) as f32
}

/// Camera Raw's PV2012 profile tone curve operator on a linear ProPhoto RGB pixel `p`.
///
/// Measured on Camera Raw 18.7 (`ProcessVersion = 15.4`) across multiple tone curves and
/// all six channel permutations: instead of evaluating `curve` directly at the darkest
/// and brightest channels `(lo, hi)` like DNG `RGBTone`, PV2012 conjugates `curve` by a
/// channel-permutation-symmetric 2×2 mixing matrix parameterized by the linear hue ratio
/// `r = (mid - lo) / (hi - lo)`, with `alpha = 0.5 * r^2 * (1 - r)` and
/// `beta = 0.5 * r * (1 - r)^2`. The unmixed endpoints are clamped to `[0, 1]` before
/// reconstructing the middle channel at the same linear ratio `r`.
///
/// Because the mixing matrix has determinant `1 - 0.5 * r * (1 - r) >= 0.875` and leaves
/// `r` invariant, the exact inverse of `pv2012_tone(p, f)` on unclipped colors is
/// `pv2012_tone(p, f⁻¹)`.
pub fn pv2012_tone(p: [f32; 3], curve: impl Fn(f32) -> f32) -> [f32; 3] {
    let p = p.map(|v| if v.is_finite() { v.clamp(0., 1.) } else { 0. });
    let lo = p[0].min(p[1]).min(p[2]);
    let hi = p[0].max(p[1]).max(p[2]);
    let span = hi - lo;
    if span <= 1e-8 {
        return [curve(hi).clamp(0., 1.); 3];
    }
    // 3-element median avoids losing precision when `mid` is orders of magnitude smaller than `hi`.
    let mid = p[0].min(p[1]).max(p[0].max(p[1]).min(p[2]));
    let r = ((mid - lo) / span).clamp(0., 1.);
    let one_minus_r = 1. - r;
    let alpha = 0.5 * r * r * one_minus_r;
    let beta = 0.5 * r * one_minus_r * one_minus_r;
    let x_hi = (1. - alpha) * hi + alpha * lo;
    let x_lo = beta * hi + (1. - beta) * lo;
    let y_hi = curve(x_hi);
    let y_lo = curve(x_lo);
    let denom = 1. - alpha - beta;
    let o_hi = (((1. - beta) * y_hi - alpha * y_lo) / denom).clamp(0., 1.);
    let o_lo = ((-beta * y_hi + (1. - alpha) * y_lo) / denom).clamp(0., 1.);
    p.map(|v| o_lo + (o_hi - o_lo) * ((v - lo) / span))
}

fn matmul(a: Matrix, b: Matrix) -> Matrix {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

pub mod asset;
pub mod catalogue;
pub mod community;
mod cube;
mod cube_look;
mod dcp;
mod enhanced;
pub mod film_looks;
pub mod fitted;
mod hald;
pub mod hdr_look;
pub mod hdr_tone;
mod library;
mod look_settings;
pub mod look_source;
pub mod manage;
pub mod open;
pub mod overrange;
mod rgb_table;
pub use cube_look::{Fidelity, LutSpace};
pub use dcp::{d65_color_matrix, from_bytes};
pub use enhanced::RgbLook;
/// A `Table_<md5>` attribute's bytes, in the encoding Adobe shares between look
/// tables, RGB tables and Lightroom's filter settings (`xmp::filter_list` in interop).
pub fn table_bytes(text: &str) -> Result<Vec<u8>> {
    enhanced::expand(text)
}
pub use library::{
    CubeImport, Groups, Imported, ImportedProfile, Listed, MenuEntry, ProfileLibrary,
    ProfileSnapshot, adobe_folder, adobe_folders, builtin, compose_look, found_hald,
    import_into_dir, import_readable, read_lut,
};
#[cfg(any(test, feature = "test-support"))]
pub use library::{listed_from, listed_from_with};
pub use look_settings::{LookSettings, Toning};
pub use rgb_table::{Dimensions, Gamma, Gamut, Primaries};
#[cfg(test)]
mod tests;

pub(crate) mod dng_tone;
pub(crate) mod temperature;

pub mod reference;
