//! What a camera captured, as values: a RAW's metadata as RAWmakase keeps it,
//! the demosaic and decode choices, and the decoded camera-space image. Reading
//! them from a file is the RAW decoders'; nothing here needs native code.
use serde::{Deserialize, Serialize};

mod infrared;
mod pixels;
pub use infrared::{InfraredPlane, InfraredSlot};
pub use pixels::Pixels;

/// A DNG's illuminant-independent diagonal camera calibration. The signature
/// must match the selected profile before these gains may be used.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NeutralCalibration {
    pub gains: [f32; 3],
    pub signature: String,
}

/// What kind of file a photo's pixels come from: a camera RAW, or a
/// rendered JPEG, PNG or TIFF decoded through its color profile. A rendered file's
/// develop [`CameraImage`] holds its pseudo-scene: linear ProPhoto values whose
/// Camera Raw default rendering is the file (see `develop::rendered`), not the
/// file's own values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    #[default]
    Raw,
    Rendered,
}

impl Source {
    pub fn is_raw(&self) -> bool {
        *self == Source::Raw
    }
}

/// Where a RAW's color matrix (`Metadata::cam_xyz`) comes from. A fact of the
/// file and the build's camera table, read again on open and never saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MatrixSource {
    /// None: no camera table row, and no matrix in the file or its maker notes.
    #[default]
    Absent,
    /// The camera table's matrix from Adobe DNG Converter's output.
    AdobeDng,
    /// The camera table's matrix from RAWmakase's earlier decoder, for a camera
    /// Adobe has none for.
    CompatObserved,
    /// The DNG's own ColorMatrix tags.
    File,
    /// The DNG's own ColorMatrix, of a tungsten calibration alone.
    FileTungstenOnly,
    /// The camera's maker notes (Olympus), with its D65 levels.
    MakerNote,
    /// A monochrome DNG's neutral color, by definition.
    Neutral,
}

/// What a DNG's embedded camera profile is to its photo: whether it has one, and
/// whether RAWmakase can use it. Read again on open, never saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EmbeddedProfileStatus {
    /// No embedded profile (every RAW but a DNG, and DNGs without one).
    #[default]
    None,
    /// Profile tags that do not parse as a camera profile, nor as color matrices.
    Unreadable,
    /// Color matrices without a forward matrix: matrix data, not a profile.
    MatrixOnly,
    /// A profile made for another camera than the photo's.
    OtherCamera,
    /// A profile for this camera (`Metadata::embedded_dcp`).
    Usable,
}

/// A white-balance preset a camera stores for itself, as R, G, B multipliers.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WhiteBalancePreset {
    Daylight,
    Shade,
    D65,
    /// Olympus's 5300 K entry, which LibRaw names Fine Weather.
    #[serde(rename = "fine-weather")]
    FineWeather,
}

/// The presets of a native RAW that individual-unit calibration uses: Sony and
/// most Canon bodies record theirs as Daylight, some Canon bodies as Shade,
/// Fujifilm as the D65 entry of its standard-illuminant table, and Olympus and
/// OM System as the 5300 K entry (Fine Weather). Each is `None` when the RAW has
/// none or it is not positive and finite.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct WhiteBalancePresets {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daylight: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shade: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub d65: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fine_weather: Option<[f32; 3]>,
}
impl WhiteBalancePresets {
    pub fn get(&self, preset: WhiteBalancePreset) -> Option<[f32; 3]> {
        match preset {
            WhiteBalancePreset::Daylight => self.daylight,
            WhiteBalancePreset::Shade => self.shade,
            WhiteBalancePreset::D65 => self.d65,
            WhiteBalancePreset::FineWeather => self.fine_weather,
        }
    }
    /// Keeps a preset only when every multiplier is positive and finite.
    pub fn valid(v: [f32; 3]) -> Option<[f32; 3]> {
        v.iter().all(|v| v.is_finite() && *v > 0.).then_some(v)
    }
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Metadata {
    pub make: String,
    pub model: String,
    /// The make and model as the file itself writes them (EXIF Make and Model, e.g.
    /// "NIKON CORPORATION", "NIKON D6"), for matching Lensfun's camera entries, which
    /// use them; `make` and `model` are RAWmakase's names. Read again on open, not
    /// saved; empty when not read.
    #[serde(skip)]
    pub exif_make: String,
    #[serde(skip)]
    pub exif_model: String,
    /// The frame's crop factor over the sensor's when the camera recorded only part
    /// of it in a crop mode (Canon's APS-C mode: 1.6); read again on open, not saved.
    #[serde(skip)]
    pub sensor_crop: Option<f32>,
    pub width: u32,
    pub height: u32,
    pub raw_width: u32,
    pub raw_height: u32,
    /// The camera's default crop (Adobe's DNG DefaultCrop) in decoded pixels: the
    /// frame image space, Lightroom's crop and its positions are relative to.
    pub crop_width: u32,
    pub crop_height: u32,
    pub crop_left: u32,
    pub crop_top: u32,
    /// The aspect ratio chosen in the camera (1:1, 4:3, 16:9…), as `[left, top,
    /// right, bottom]` fractions of the default crop. Like Camera Raw's default user
    /// crop, it is the crop a photo's settings start from, not part of the frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_crop: Option<[f32; 4]>,
    /// The viewfinder aspect-ratio framing guide recorded by the camera (Sony
    /// MakerNote tag `0x2049`, Aspect Marker), as width over height in sensor
    /// orientation (for example `2.35` for 2.35:1, `1.0` for 1:1). Unlike
    /// [`camera_crop`](Self::camera_crop), this is a composition guide rather
    /// than an in-camera crop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aspect_marker: Option<f32>,
    pub flip: i32,
    /// EXIF orientation already applied to a rendered file's pixels. Unlike
    /// a RAW's `flip`, this must not turn the pixels again.
    #[serde(skip)]
    pub rendered_orientation: u8,
    pub xtrans: bool,
    #[serde(default)]
    pub fuji_dynamic_range: u32,
    /// Canon Highlight Tone Priority, from the maker notes; `Off` for other makes.
    #[serde(default)]
    pub highlight_tone_priority: HighlightTonePriority,
    /// A Canon sRAW or mRAW (or Nikon sRAW): stored as YCbCr, which the decoder
    /// converts to camera RGB on a scale of its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sraw: bool,
    /// A monochrome DNG (monochrome sensors, film scanners): developed as grey,
    /// R = G = B, through a neutral camera matrix. It has no white balance, so
    /// Temp and Tint do not apply (`Recipe::update_wb`), as in Lightroom.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub monochrome: bool,
    /// Fujifilm's exposure midpoint shift in EV (maker note ExpoMidPointShift): about
    /// −0.7 at DR100, a stop lower for each DR step up, a stop higher at extended
    /// low ISO. `None` when the raw has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fuji_exposure_shift: Option<f32>,
    pub iso: f32,
    pub shutter: f32,
    pub aperture: f32,
    pub focal: f32,
    /// Focal length in 35mm equivalent (EXIF FocalLengthIn35mmFilm); 0 when unknown.
    #[serde(default)]
    pub focal_35mm: f32,
    /// Focus distance in metres from the maker notes: 0 when unknown, infinity at
    /// infinity; read again on open, not saved.
    #[serde(skip)]
    pub focus_distance: f32,
    pub wb: [f32; 3],
    pub daylight_wb: [f32; 3],
    /// White-balance presets the camera stored in a native RAW's maker notes.
    /// Unlike `daylight_wb`, these are not calculated from a color matrix.
    #[serde(default, skip_serializing_if = "WhiteBalancePresets::is_empty")]
    pub wb_presets: WhiteBalancePresets,
    pub matrix: [[f32; 3]; 3],
    /// The decoder's XYZ(D65)-to-camera matrix, equivalent to a DNG ColorMatrix. Zero when unknown.
    #[serde(default)]
    pub cam_xyz: [[f32; 3]; 3],
    /// Where `cam_xyz` comes from; read again on open, not saved.
    #[serde(skip)]
    pub matrix_source: MatrixSource,
    /// The look the camera's JPEGs were made with, by the maker's name for it
    /// (a stable persisted key matched by picture-style raw defaults); read
    /// again on open, not saved.
    #[serde(skip)]
    pub camera_look: Option<String>,
    /// What the DNG's embedded camera profile is to this photo; read again on open,
    /// not saved.
    #[serde(skip)]
    pub embedded_profile_status: EmbeddedProfileStatus,
    /// Built-in lens correction stored by the camera, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens: Option<crate::optics::LensCorrection>,
    /// The camera's fuller lens data, used in place of an Adobe lens profile when
    /// Enable Profile Corrections is on and none is imported (Sony's tables; see
    /// `rawmakase_decode`'s `raw::lens::Builtin`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens_stand_in: Option<crate::optics::LensCorrection>,
    /// Lens model as recorded by the camera, e.g. "FE 55mm F1.8 ZA". A file that
    /// records only `lens_id` takes the name of the imported lens profile that
    /// identifies it (see `rawmakase_decode::photo::open`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lens_model: String,
    /// Whether [`lens_model`](Self::lens_model) was synthesized by
    /// `rawmakase_decode::photo::apply_lens_profiles` from `lens_id` or `lens_info`
    /// because the file recorded no lens name; rebuilt on open, not saved.
    #[serde(skip)]
    pub lens_model_derived: bool,
    /// The maker's numeric lens ID from the maker notes (Nikon's `LensIDNumber`,
    /// Pentax's two `LensType` bytes as 4 << 8 | 252, as the lens profiles'
    /// `stCamera:LensID` holds them too); 0 when the file records none. Cameras that
    /// write no lens model leave the ID as the only lens identity.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub lens_id: u32,
    /// The lens's focal range and maximum apertures (shortest and longest focal
    /// length, maximum aperture at each) as the maker notes give them, Nikon's
    /// `Lens` tag: what Adobe's lens profiles hold as `stCamera:LensInfo`. It tells
    /// apart the lenses that share a `lens_id`, and names a lens the file doesn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens_info: Option<[f32; 4]>,
    /// Other names, as "Make Model", that Adobe's camera profiles may use for this
    /// camera: the decoder's canonical name for a body sold under several names, and
    /// `crate::cameras::adobe_names`' table. See `CameraProfile::ensure_camera`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adobe_names: Vec<String>,
    /// DNG BaselineExposure (0 when the DNG has none); `None` for other formats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_exposure: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dng_neutral_calibration: Option<NeutralCalibration>,
    /// AnalogBalance relative to green for pre-balanced non-mosaic RAWs (a
    /// linear raw DNG's AnalogBalance, or Sony YCbCr's baked gains from SubIFD
    /// tag `0x7039`), when not 1: gains applied to the samples before `wb`. A
    /// white set by temperature is the profile's camera neutral times these
    /// gains.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dng_analog_balance: Option<[f32; 3]>,
    /// Signature of a DNG's matrix-only profile, retained when no forward profile parses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dng_matrix_profile_signature: Option<String>,
    /// Whether the file's XMP declares `aux:DistortionCorrectionAlreadyApplied="True"`,
    /// as merged panorama DNGs do when the stitch has already undone lens distortion.
    /// Profile distortion is skipped when set; manual Distortion still applies.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub distortion_correction_already_applied: bool,
    /// Raw unless the photo is a JPEG, PNG or TIFF. Raw is not written, so RAW
    /// metadata keeps its saved form; metadata from earlier releases reads as Raw.
    #[serde(default, skip_serializing_if = "Source::is_raw")]
    pub source: Source,
    /// For an HDR file (a rendered PQ, HLG or linear-light file), its transfer and
    /// the peak of its light; `None` for every other photo, and in metadata saved
    /// before HDR files opened. The light itself is [`CameraImage::hdr`]: this fact
    /// alone renders nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hdr_source: Option<HdrSource>,
    /// A rendered file whose samples its scanner software declares linear light, with
    /// no profile to say so (SilverFast's HDR scans, by `raster`'s rule), decoded as
    /// linear light in sRGB's primaries. Earlier releases decoded such a scan through
    /// sRGB's curve, and a negative conversion saved then is in those values
    /// ([`crate::model::negative::ScanDecode`]). Read again on open, not saved.
    #[serde(skip)]
    pub linear_scan: bool,
    /// A rendered file that stores grey alone, one sample a pixel (with or without
    /// transparency), as a scanner writes black & white film. A grey picture stored
    /// as RGB is not one, nor is an AVIF or HEIF, whose decoders give RGB. Read again on open and by the header-only metadata, not
    /// saved. A one-sample DNG is [`Self::monochrome`].
    #[serde(skip)]
    pub grey_file: bool,
    /// The file carries a scanner's infrared scan of the film beside its colour
    /// image, which [`CameraImage::infrared`] holds once decoded: Infrared Dust
    /// Removal is offered. Read again on open, and from the page's tags by the
    /// header-only metadata Library Sync reads; not saved.
    #[serde(skip)]
    pub has_infrared: bool,
    /// The sensor data's mean black, white and maximum (the samples' bit depth's)
    /// where the decoder knows them on opening (Canon's mosaics, whose white
    /// Adobe takes by ISO speed): the camera exposure follows the white as
    /// Adobe's BaselineExposure does (`camera_profiles::reference`). Read again
    /// on open, not saved.
    #[serde(skip)]
    pub levels: Option<[u32; 3]>,
    /// Imported Adobe lens profiles that fit this camera, Enable Profile Corrections'
    /// choices; rebuilt on open.
    #[serde(skip)]
    pub lens_profiles: crate::optics::lcp::PhotoProfiles,
    /// Lateral chromatic aberration measured from the decoded image, shared by every
    /// image made from it (see [`crate::lens::auto_ca::prime`]). Each decode has its
    /// own: an open, a decode-cache load. It is primed from the decoded image
    /// before any reduced or recovered copy of it is rendered.
    #[serde(skip)]
    pub lateral_ca: std::sync::Arc<std::sync::OnceLock<Option<[crate::optics::Radial; 2]>>>,
    /// The camera profile a DNG embeds, in DCP form, when it reads and fits this
    /// camera (`camera_profiles::builtin` reads it); rebuilt from the file on open.
    #[serde(skip)]
    pub embedded_dcp: Option<std::sync::Arc<[u8]>>,
    /// Where the file's image is empty, from a DNG's transparency mask
    /// (Lightroom's panoramas: the corners their stitch leaves); rendering
    /// shows white there, as Lightroom does. Read again on open, not saved.
    #[serde(skip)]
    pub coverage: Option<std::sync::Arc<Coverage>>,
}

/// How much of each decoded pixel the file's image covers, 0 (none) to 255,
/// row by row over the decoded image's grid (the visible area, not
/// oriented), from a DNG's transparency mask.
pub struct Coverage {
    pub width: u32,
    pub height: u32,
    pub values: Vec<u8>,
}

impl std::fmt::Debug for Coverage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Coverage({} × {})", self.width, self.height)
    }
}

impl Coverage {
    /// `values` over `width` × `height` pixels; `None` when they don't fill it.
    pub fn new(width: u32, height: u32, values: Vec<u8>) -> Option<Self> {
        (width > 0 && height > 0 && values.len() == width as usize * height as usize).then_some(
            Self {
                width,
                height,
                values,
            },
        )
    }
    /// Whether position (`x`, `y`) of an image of `width` × `height` pixels
    /// decoded from the file (pixel centres at whole numbers: a reduced copy's
    /// positions scale to the mask's) lies where the file has no image: the
    /// nearest pixel of the mask less than half covered.
    pub fn empty(&self, x: f32, y: f32, width: u32, height: u32) -> bool {
        let at = |v: f32, size: u32, own: u32| {
            (((v + 0.5) / size.max(1) as f32 * own as f32).floor() as i64).clamp(0, own as i64 - 1)
                as usize
        };
        let (cx, cy) = (at(x, width, self.width), at(y, height, self.height));
        self.values[cy * self.width as usize + cx] < 128
    }
}
impl Metadata {
    pub fn is_rendered(&self) -> bool {
        self.source == Source::Rendered
    }

    /// Returns a copy of this metadata for a 2× upscaled image: image and crop
    /// pixel dimensions are doubled, while [`lateral_ca`](Self::lateral_ca) is
    /// shared via `Arc::clone` so auto-CA measured on 1× is reused directly, and
    /// normalized lens/coverage fields stay intact.
    pub fn scaled_2x(&self) -> Self {
        let mut m = self.clone();
        m.width = m.width.saturating_mul(2);
        m.height = m.height.saturating_mul(2);
        m.raw_width = m.raw_width.saturating_mul(2);
        m.raw_height = m.raw_height.saturating_mul(2);
        m.crop_left = m.crop_left.saturating_mul(2);
        m.crop_top = m.crop_top.saturating_mul(2);
        m.crop_width = m.crop_width.saturating_mul(2);
        m.crop_height = m.crop_height.saturating_mul(2);
        m.lateral_ca = std::sync::Arc::clone(&self.lateral_ca);
        m
    }

    /// Adobe's default crop (DNG DefaultCrop, or the RAF header's crop, which is
    /// 2 px larger per side than LibRaw's), as `[left, top, width, height]`;
    /// ignored unless it fits the image.
    pub fn apply_default_crop(&mut self, [left, top, width, height]: [u32; 4]) {
        if left.checked_add(width).is_some_and(|r| r <= self.width)
            && top.checked_add(height).is_some_and(|b| b <= self.height)
        {
            self.crop_left = left;
            self.crop_top = top;
            self.crop_width = width;
            self.crop_height = height;
        }
    }

    /// The centred crop rectangle `[left, top, right, bottom]` matching
    /// [`aspect_marker`](Self::aspect_marker) in the camera-oriented displayed
    /// frame (before user `Recipe::rotation`), or `None` when no marker is
    /// recorded, the marker already matches the sensor's native ratio, or the
    /// resulting crop would be narrower than [`Recipe::MIN_CROP_SIZE`].
    ///
    /// [`Recipe::MIN_CROP_SIZE`]: crate::model::recipe::Recipe::MIN_CROP_SIZE
    pub fn aspect_marker_crop(&self) -> Option<[f32; 4]> {
        let ratio = f64::from(self.aspect_marker?);
        if !ratio.is_finite() || ratio <= 0.0 {
            return None;
        }
        let w = if self.crop_width > 0 {
            self.crop_width
        } else {
            self.width
        };
        let h = if self.crop_height > 0 {
            self.crop_height
        } else {
            self.height
        };
        if w == 0 || h == 0 {
            return None;
        }
        let long = f64::from(w.max(h));
        let short = f64::from(w.min(h));
        let sensor_aspect = long / short;
        if (ratio - sensor_aspect).abs() < 0.01 {
            return None;
        }
        let landscape = if ratio > sensor_aspect {
            let margin = ((1.0 - sensor_aspect / ratio) / 2.0) as f32;
            [0.0, margin, 1.0, 1.0 - margin]
        } else {
            let margin = ((1.0 - ratio / sensor_aspect) / 2.0) as f32;
            [margin, 0.0, 1.0 - margin, 1.0]
        };
        if landscape[2] - landscape[0] < crate::model::recipe::Recipe::MIN_CROP_SIZE
            || landscape[3] - landscape[1] < crate::model::recipe::Recipe::MIN_CROP_SIZE
        {
            return None;
        }
        let quarter_turned = self.is_rendered()
            && w == h
            && crate::model::orientation::Orientation::from_exif(self.rendered_orientation).turns
                % 2
                == 1;
        let stored = if w < h || quarter_turned {
            [landscape[1], landscape[0], landscape[3], landscape[2]]
        } else {
            landscape
        };
        Some(if self.is_rendered() {
            stored
        } else {
            crate::model::image_frame::ImageFrame::for_metadata(self).rect_from_unrotated(stored)
        })
    }

    /// A readable label for [`aspect_marker`](Self::aspect_marker), such as
    /// `"2.35:1"`, `"16:9"`, `"4:5"`, or `"1:1"`.
    pub fn aspect_marker_label(&self) -> Option<String> {
        let ratio = self.aspect_marker?;
        if !ratio.is_finite() || ratio <= 0.0 {
            return None;
        }
        const KNOWN: &[(f32, &str)] = &[
            (1.0, "1:1"),
            (5.0 / 4.0, "5:4"),
            (4.0 / 5.0, "4:5"),
            (4.0 / 3.0, "4:3"),
            (3.0 / 4.0, "3:4"),
            (3.0 / 2.0, "3:2"),
            (2.0 / 3.0, "2:3"),
            (16.0 / 9.0, "16:9"),
            (9.0 / 16.0, "9:16"),
            (1.91, "1.91:1"),
            (1.0 / 1.91, "1:1.91"),
            (2.35, "2.35:1"),
            (1.0 / 2.35, "1:2.35"),
        ];
        if let Some(&(_, label)) = KNOWN
            .iter()
            .find(|&&(r, _)| ((ratio / r) - 1.0).abs() < 0.005)
        {
            return Some(label.to_owned());
        }
        if ratio < 1.0 {
            let inv = 1.0 / ratio;
            let s = format!("{inv:.2}");
            let trimmed = s.trim_end_matches('0').trim_end_matches('.');
            return Some(format!("1:{trimmed}"));
        }
        let s = format!("{ratio:.2}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        Some(format!("{trimmed}:1"))
    }
}
fn is_zero(v: &u32) -> bool {
    *v == 0
}
/// Canon Highlight Tone Priority: the camera exposes a stop darker to keep
/// highlights, and Camera Raw brightens the photo by that stop again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HighlightTonePriority {
    #[default]
    Off,
    On,
    /// "Enhanced" (D+2) on recent bodies. No sample has been measured yet.
    Enhanced,
}
impl HighlightTonePriority {
    /// From the decoder's Canon maker note value: 0 off, 1 on, 2 enhanced (LibRaw's
    /// `makernotes.canon.HighlightTonePriority` convention).
    pub fn from_libraw(v: i32) -> Self {
        match v {
            1 => Self::On,
            2 => Self::Enhanced,
            _ => Self::Off,
        }
    }
}
/// Which demosaic full-size development uses, passed to each job that decodes.
/// RAWmakase's own is the only one; the preference RAWmakase once offered
/// (LibRaw's AHD and Markesteijn, saved as `"Libraw"`) reads as it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Demosaic {
    /// RAWmakase's own demosaic of the unpacked sensor data (`rawmakase_decode`'s `demosaic`).
    #[default]
    #[serde(alias = "Libraw")]
    Rawmakase,
}
/// What `rawmakase_decode`'s `Raw::develop` makes of the sensor data. A job captures it when it is
/// created and keys its decode-cache entry with the same value, so a preference
/// changed while the job runs can never file one demosaic under another's key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decode {
    /// A half-size draft: each pixel a 2 × 2 block of the mosaic.
    Half,
    /// Every pixel, demosaiced this way.
    Full(Demosaic),
}
impl Decode {
    /// Full size, with `preferred`.
    pub fn full(preferred: Demosaic) -> Self {
        Self::Full(preferred)
    }
}
impl crate::metadata::PhotoInfo {
    /// From a RAW's metadata, as the decoder reads it.
    pub fn from_metadata(m: &Metadata) -> Self {
        let positive = |v: f32| (v > 0.).then_some(v as f64);
        let text = |t: &str| (!t.trim().is_empty()).then(|| t.trim().to_string());
        // The camera's default crop is the frame shown, when it has one.
        let (w, h) = if m.crop_width > 0 && m.crop_height > 0 {
            (m.crop_width, m.crop_height)
        } else {
            (m.width, m.height)
        };
        // LibRaw's flip 5 and 6 are quarter turns.
        let (w, h) = if matches!(m.flip, 5 | 6) {
            (h, w)
        } else {
            (w, h)
        };
        Self {
            camera: text(&m.model).or_else(|| text(&m.make)),
            lens: text(&m.lens_model),
            focal: positive(m.focal),
            aperture: positive(m.aperture),
            exposure: positive(m.shutter),
            iso: positive(m.iso),
            dimensions: (w > 0 && h > 0).then_some((w, h)),
        }
    }
}
/// A decoded photo for developing. For a RAW, camera-space values; for a rendered
/// file ([`Source::Rendered`]), its pseudo-scene: linear ProPhoto values whose Camera
/// Raw default rendering is the file (see `develop::rendered`).
#[derive(Clone)]
pub struct CameraImage {
    pub width: u32,
    pub height: u32,
    pub recovered: std::sync::OnceLock<std::sync::Arc<CameraImage>>,
    pub pixels: Pixels,
    pub metadata: Metadata,
    pub fast: bool,
    pub scale_factor: f32,
    pub scale_clipped: u32,
    /// An HDR file's own light beside its SDR pseudo-scene
    /// (docs/records/hdr-stage4-design.md); empty for every other image.
    pub hdr: HdrSlot,
    /// A film scan's infrared plane, sample for sample with `pixels`, and what the
    /// engine derived from it; empty for every other image, and for a reduced copy.
    pub infrared: InfraredSlot,
}

/// What an HDR file is, as its metadata records it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HdrSource {
    /// The transfer its samples are encoded with; `Linear` for a gain map, whose
    /// light is reconstructed as linear light.
    pub transfer: crate::color::hdr_output::HdrTransfer,
    /// The light was reconstructed from an ISO 21496-1 gain map over the file's SDR
    /// base image, which stays its SDR rendition (docs/hdr.md#gain-map-files).
    /// Omitted when false, so the facts of other HDR files read as before.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gain_map: bool,
    /// The largest channel of the full-resolution light, 1 = graphics white.
    pub peak: f32,
}

/// An HDR file's light: linear ProPhoto RGB, 1 = graphics white (203 cd/m²), finite
/// and signed, oriented as its paired SDR image. Built by the decoder
/// ([`HdrLight::new`]) and, for previews, reduced from one ([`HdrLight::reduced`]);
/// immutable after.
#[derive(Debug)]
pub struct HdrLight {
    width: u32,
    height: u32,
    pixels: std::sync::Arc<[[f32; 3]]>,
    source: HdrSource,
}
impl HdrLight {
    /// `pixels` of a `width` × `height` file whose transfer is `transfer`; `None`
    /// when the count doesn't match. Non-finite values become 0.
    pub fn new(
        width: u32,
        height: u32,
        pixels: Vec<[f32; 3]>,
        transfer: crate::color::hdr_output::HdrTransfer,
    ) -> Option<Self> {
        Self::checked(width, height, pixels, transfer, false)
    }
    /// The light a gain map reconstructs over a `width` × `height` base image; as
    /// [`HdrLight::new`], with the gain map recorded in its [`HdrSource`].
    pub fn from_gain_map(width: u32, height: u32, pixels: Vec<[f32; 3]>) -> Option<Self> {
        use crate::color::hdr_output::HdrTransfer;
        Self::checked(width, height, pixels, HdrTransfer::Linear, true)
    }
    fn checked(
        width: u32,
        height: u32,
        mut pixels: Vec<[f32; 3]>,
        transfer: crate::color::hdr_output::HdrTransfer,
        gain_map: bool,
    ) -> Option<Self> {
        if pixels.len() != width as usize * height as usize {
            return None;
        }
        let mut peak = 0f32;
        for p in &mut pixels {
            for v in p.iter_mut() {
                if !v.is_finite() {
                    *v = 0.;
                }
                peak = peak.max(*v);
            }
        }
        Some(Self {
            width,
            height,
            pixels: pixels.into(),
            source: HdrSource {
                transfer,
                gain_map,
                peak,
            },
        })
    }
    /// This light reduced to `width` × `height` by `reduce`, which averages it as the
    /// paired SDR image is reduced; the full-resolution peak is kept, so defaults
    /// don't depend on a reduction. `None` when `reduce` returns the wrong count.
    pub fn reduced(
        &self,
        width: u32,
        height: u32,
        reduce: impl FnOnce(&[[f32; 3]]) -> Vec<[f32; 3]>,
    ) -> Option<Self> {
        let pixels = reduce(&self.pixels);
        (pixels.len() == width as usize * height as usize).then(|| Self {
            width,
            height,
            pixels: pixels.into(),
            source: self.source,
        })
    }
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn pixels(&self) -> &[[f32; 3]] {
        &self.pixels
    }
    pub fn source(&self) -> HdrSource {
        self.source
    }
}

/// Where a decoded HDR file keeps its light. Empty by default, and a clone is
/// empty: a copy of an image is an SDR working image unless it is made through the
/// operations that keep the light ([`CameraImage::with_hdr`],
/// [`CameraImage::shares_hdr`]).
#[derive(Default)]
pub struct HdrSlot(Option<std::sync::Arc<HdrLight>>);
impl Clone for HdrSlot {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl CameraImage {
    /// This image's pixels per pixel of the photo it develops: below 1 for a
    /// reduced decode ([`fast`](Self::fast)), whose [`Metadata`] keeps the photo's
    /// size, and 1 for any other image. Effects sized in the photo's pixels
    /// (sharpening, grain) are scaled by it, so a reduced decode renders as its
    /// photo resized. Only a reduced decode is scaled: a full decode's metadata may
    /// give another size (margins, a turned sensor) without its pixels being smaller.
    pub fn photo_scale(&self) -> f32 {
        let photo = self.metadata.width.max(self.metadata.height);
        let own = self.width.max(self.height);
        if self.fast && photo > own && own > 0 {
            own as f32 / photo as f32
        } else {
            1.
        }
    }
    /// Whether position (`x`, `y`) of this image's pixels lies where the
    /// file has no image (its [`Metadata::coverage`]): rendering shows white
    /// there, as for an area a transform leaves uncovered.
    pub fn empty_at(&self, x: f32, y: f32) -> bool {
        self.metadata
            .coverage
            .as_ref()
            .is_some_and(|c| c.empty(x, y, self.width, self.height))
    }
    /// `self` paired with `light`, its HDR light, which records the source fact in
    /// the metadata; refused when their sizes differ.
    pub fn with_hdr(mut self, light: std::sync::Arc<HdrLight>) -> Option<Self> {
        if (light.width, light.height) != (self.width, self.height) {
            return None;
        }
        self.metadata.hdr_source = Some(light.source);
        self.hdr = HdrSlot(Some(light));
        Some(self)
    }
    /// `self` with the light `other` holds, shared: for an image that is `other`
    /// at its size (a preview that needed no reduction).
    pub fn shares_hdr(self, other: &CameraImage) -> Self {
        match other.hdr.0.clone() {
            Some(light) => self
                .with_hdr(light)
                .unwrap_or_else(|| unreachable!("an image sharing light is the same size")),
            None => self,
        }
    }
    /// The HDR file's light, while it still matches this image's size; `None` for
    /// every other image. A mismatch can only come from code that changed the
    /// image's size in place.
    pub fn hdr(&self) -> Option<&std::sync::Arc<HdrLight>> {
        let light = self.hdr.0.as_ref()?;
        let matches = (light.width, light.height) == (self.width, self.height);
        debug_assert!(matches, "an HDR light no longer the size of its image");
        matches.then_some(light)
    }
}

#[cfg(test)]
mod hdr_tests {
    use super::*;
    use crate::color::hdr_output::HdrTransfer;
    use std::sync::Arc;

    fn image(width: u32, height: u32) -> CameraImage {
        CameraImage {
            width,
            height,
            recovered: Default::default(),
            pixels: vec![[0.5; 3]; (width * height) as usize].into(),
            metadata: Metadata {
                source: Source::Rendered,
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }
    }

    /// The light pairs only with an image its size, records the source fact, and
    /// isn't copied into a clone, which is an SDR working image.
    #[test]
    // The clone is what is tested: it must drop the light.
    #[allow(clippy::redundant_clone)]
    fn hdr_light_pairs_by_size_and_clones_drop_it() {
        let light = HdrLight::new(
            2,
            1,
            vec![[4., 1., f32::NAN], [-0.5, 0.2, 0.1]],
            HdrTransfer::Pq,
        )
        .unwrap();
        assert_eq!(light.source().peak, 4.);
        assert_eq!(light.pixels()[0][2], 0., "non-finite becomes 0");
        assert_eq!(light.pixels()[1][0], -0.5, "signed values stay");
        assert!(HdrLight::new(2, 2, vec![[0.; 3]], HdrTransfer::Pq).is_none());
        let light = Arc::new(light);
        assert!(image(3, 1).with_hdr(light.clone()).is_none());
        let paired = image(2, 1).with_hdr(light.clone()).unwrap();
        assert!(paired.hdr().is_some());
        assert_eq!(paired.metadata.hdr_source, Some(light.source()));
        assert!(paired.clone().hdr().is_none());
        let shared = paired.clone().shares_hdr(&paired);
        assert!(Arc::ptr_eq(shared.hdr().unwrap(), &light));
    }

    /// A reduced light keeps the full-resolution peak and must have the size asked.
    #[test]
    fn a_reduced_light_keeps_the_full_peak() {
        let light = HdrLight::new(2, 1, vec![[8.; 3], [0.; 3]], HdrTransfer::Linear).unwrap();
        let half = light
            .reduced(1, 1, |p| vec![[(p[0][0] + p[1][0]) / 2.; 3]])
            .unwrap();
        assert_eq!(half.pixels(), &[[4.; 3]]);
        assert_eq!(half.source().peak, 8.);
        assert!(light.reduced(2, 2, |p| p.to_vec()).is_none());
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;
    #[test]
    fn metadata_saved_before_sources_reads_as_raw() {
        // A Metadata serialised by an earlier release has no `source`.
        let mut v = serde_json::to_value(Metadata::default()).unwrap();
        v.as_object_mut().unwrap().remove("source");
        let m: Metadata = serde_json::from_value(v).unwrap();
        assert_eq!(m.source, Source::Raw);
        assert!(!m.is_rendered());
        let r = Metadata {
            source: Source::Rendered,
            ..Default::default()
        };
        let back: Metadata = serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        assert!(back.is_rendered());
    }

    #[test]
    fn metadata_scaled_2x_doubles_dimensions_and_shares_lateral_ca() {
        let m = Metadata {
            width: 3000,
            height: 2000,
            raw_width: 3040,
            raw_height: 2020,
            crop_left: 10,
            crop_top: 20,
            crop_width: 2980,
            crop_height: 1960,
            ..Default::default()
        };
        let s = m.scaled_2x();
        assert_eq!(
            (s.width, s.height, s.raw_width, s.raw_height),
            (6000, 4000, 6080, 4040)
        );
        assert_eq!(
            (s.crop_left, s.crop_top, s.crop_width, s.crop_height),
            (20, 40, 5960, 3920)
        );
        assert!(std::sync::Arc::ptr_eq(&m.lateral_ca, &s.lateral_ca));
    }

    #[test]
    fn aspect_marker_crop_and_label_cover_landscape_portrait_and_rendered() {
        let landscape_raw = Metadata {
            width: 7040,
            height: 4688,
            crop_width: 7008,
            crop_height: 4672,
            flip: 0,
            aspect_marker: Some(2.35),
            ..Default::default()
        };
        let crop = landscape_raw.aspect_marker_crop().unwrap();
        let m = (1.0 - 1.5 / 2.35) / 2.0;
        assert!((crop[0] - 0.0).abs() < 1e-6);
        assert!((crop[1] - m as f32).abs() < 1e-6);
        assert!((crop[2] - 1.0).abs() < 1e-6);
        assert!((crop[3] - (1.0 - m) as f32).abs() < 1e-6);
        assert_eq!(
            landscape_raw.aspect_marker_label().as_deref(),
            Some("2.35:1")
        );

        // Portrait RAW (90° CW): crop rotates with camera orientation.
        let portrait_raw = Metadata {
            flip: 6,
            ..landscape_raw.clone()
        };
        let pcrop = portrait_raw.aspect_marker_crop().unwrap();
        assert!((pcrop[0] - m as f32).abs() < 1e-6);
        assert!((pcrop[1] - 0.0).abs() < 1e-6);
        assert!((pcrop[2] - (1.0 - m) as f32).abs() < 1e-6);
        assert!((pcrop[3] - 1.0).abs() < 1e-6);

        // Portrait rendered JPEG (already upright: width < height, flip = 0).
        let portrait_jpeg = Metadata {
            width: 4672,
            height: 7008,
            source: Source::Rendered,
            aspect_marker: Some(2.35),
            ..Default::default()
        };
        let jcrop = portrait_jpeg.aspect_marker_crop().unwrap();
        assert!((jcrop[0] - m as f32).abs() < 1e-6);
        assert!((jcrop[1] - 0.0).abs() < 1e-6);
        assert!((jcrop[2] - (1.0 - m) as f32).abs() < 1e-6);
        assert!((jcrop[3] - 1.0).abs() < 1e-6);

        // Square rendered JPEG with EXIF orientation 6 (90° CW): dimensions are
        // equal, so `rendered_orientation` selects the vertical crop axis.
        let sq_margin = (1.0 - 1.0 / 2.35) / 2.0;
        let square_portrait_jpeg = Metadata {
            width: 4000,
            height: 4000,
            source: Source::Rendered,
            rendered_orientation: 6,
            aspect_marker: Some(2.35),
            ..Default::default()
        };
        let sq_crop = square_portrait_jpeg.aspect_marker_crop().unwrap();
        assert!((sq_crop[0] - sq_margin as f32).abs() < 1e-6, "{sq_crop:?}");
        assert!((sq_crop[1] - 0.0).abs() < 1e-6, "{sq_crop:?}");
        assert!((sq_crop[2] - (1.0 - sq_margin) as f32).abs() < 1e-6);
        assert!((sq_crop[3] - 1.0).abs() < 1e-6);

        // Portrait/reciprocal ratio labels format naturally instead of `0.8:1`.
        let label_of = |r: f32| {
            Metadata {
                aspect_marker: Some(r),
                ..Default::default()
            }
            .aspect_marker_label()
        };
        assert_eq!(label_of(4.0 / 5.0).as_deref(), Some("4:5"));
        assert_eq!(label_of(5.0 / 4.0).as_deref(), Some("5:4"));
        assert_eq!(label_of(9.0 / 16.0).as_deref(), Some("9:16"));
        assert_eq!(label_of(1.0 / 2.35).as_deref(), Some("1:2.35"));
        assert_eq!(label_of(1.0 / 2.39).as_deref(), Some("1:2.39"));

        // Narrower marker (1:1 on 3:2) trims left and right on landscape.
        let square = Metadata {
            aspect_marker: Some(1.0),
            ..landscape_raw.clone()
        };
        let scrop = square.aspect_marker_crop().unwrap();
        assert!((scrop[0] - 1.0 / 6.0).abs() < 1e-5);
        assert!((scrop[1] - 0.0).abs() < 1e-6);
        assert!((scrop[2] - 5.0 / 6.0).abs() < 1e-5);
        assert!((scrop[3] - 1.0).abs() < 1e-6);
        assert_eq!(square.aspect_marker_label().as_deref(), Some("1:1"));

        // Native 3:2 or absent marker produces no crop.
        let native = Metadata {
            aspect_marker: Some(1.5),
            ..landscape_raw
        };
        assert_eq!(native.aspect_marker_crop(), None);
        assert_eq!(Metadata::default().aspect_marker_crop(), None);
    }
}
