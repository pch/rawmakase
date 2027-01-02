//! Writes a recipe back out as Camera Raw settings (`crs:`), the XMP Lightroom
//! embeds in its exports. The keys and scales mirror `apply`, so reading the
//! packet back reproduces the edit.
use crate::camera_profiles::look_source;
use crate::model::camera_raw as crs;
use crate::model::color_grading::Region;
use crate::xml::{
    self, escape_text,
    ns::{AUX, CRS, DC, LR, PHOTOSHOP, XMP, XMP_MM},
};
use crate::{
    camera_data::Metadata, color::curve::ToneCurve, model::image_frame::ImageFrame,
    model::recipe::Recipe,
};
use std::fmt::Write;

/// A keyword's path, top first, and which of its names an export writes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeywordPath {
    pub path: Vec<String>,
    pub exported: Vec<bool>,
}
impl KeywordPath {
    /// A path whose names all export.
    #[cfg(any(test, feature = "test-support"))]
    pub fn all(path: Vec<String>) -> Self {
        Self {
            exported: vec![true; path.len()],
            path,
        }
    }
}

/// Facts about the photo that go in the packet beside its settings.
#[derive(Clone, Debug, Default)]
pub struct Photo {
    /// The software writing the packet (xmp:CreatorTool), e.g. "RAWmakase 0.2.0";
    /// left out when empty.
    pub creator_tool: String,
    /// The RAW's file name, e.g. "DSC07924.ARW".
    pub raw_name: String,
    /// Capture time as EXIF writes it, "2018:08:26 10:39:33".
    pub captured: Option<String>,
    /// Capture time as XMP writes it, with subseconds and offset when known;
    /// wins over `captured`.
    pub created: Option<String>,
    /// Export time in UTC, "2026-09-27T06:12:22Z".
    pub now: String,
    pub rating: i32,
    pub label: String,
    pub keywords: Vec<KeywordPath>,
    /// Face regions of the image written, which is upright (orientation 1), and its
    /// width and height in pixels.
    pub regions: Vec<super::regions::Region>,
    pub size: (u32, u32),
    /// Languages of each, as (language, text), `x-default` first.
    pub title: Vec<(String, String)>,
    pub caption: Vec<(String, String)>,
    pub rights: Vec<(String, String)>,
    /// In order.
    pub creators: Vec<String>,
    /// The lens name (aux:Lens), part of the camera info.
    pub lens: bool,
    /// Include the develop settings, not only the descriptive metadata.
    pub settings: bool,
    /// The export's MIME type: "image/jpeg", "image/tiff" or "image/png".
    pub format: String,
    /// The crop as rendered, `[left, top, right, bottom]`: with Constrain Crop, the
    /// crop constrained to the photo (`develop::rendered_crop`). `None` writes the
    /// recipe's own crop.
    pub crop: Option<[f32; 4]>,
}

/// "2018:08:26 10:39:33" as XMP's "2018-08-26T10:39:33".
fn xmp_date(exif: &str) -> Option<String> {
    let (date, time) = exif.trim().split_once(' ')?;
    (date.len() == 10).then(|| format!("{}T{time}", date.replace(':', "-")))
}

/// Lightroom's number style: integers for ×100 sliders, a sign on signed ones.
fn number(value: f32, decimals: usize, signed: bool) -> String {
    let text = format!("{value:.decimals$}");
    let zero = text.trim_start_matches(['-', '0', '.']).is_empty();
    if zero {
        format!("{:.decimals$}", 0.)
    } else if signed && value > 0. {
        format!("+{text}")
    } else {
        text
    }
}

pub(super) struct Settings(pub(super) Vec<(String, String)>);
impl Settings {
    /// `slider` at `value` (in recipe units) in Lightroom's units, with `decimals`
    /// decimals and, when `signed`, a `+` on positive values.
    fn put(&mut self, slider: crs::Slider, value: f32, decimals: usize, signed: bool) {
        self.0.push((
            slider.key.into(),
            number(value / slider.scale(), decimals, signed),
        ));
    }
    fn text(&mut self, key: &str, value: impl Into<String>) {
        self.0.push((key.into(), value.into()));
    }
}

/// High Dynamic Range's mode, limit and SDR rendition, formatted as Camera Raw 18.7
/// writes them (`HDRMaxValue="+4.00"`, `SDRBrightness="+50"`).
pub(super) fn hdr_settings(r: &Recipe) -> Settings {
    let mut s = Settings(Vec::new());
    s.text("HDREditMode", if r.hdr.enabled { "1" } else { "0" });
    s.put(crs::HDR_MAX_VALUE, r.hdr.limit, 2, true);
    for (slider, value) in crs::SDR_RENDITION.into_iter().zip(r.hdr.sdr.values()) {
        s.put(slider, value, 0, true);
    }
    s
}

/// An enhanced profile (Adobe Color, a creative look) as Lightroom writes it: a `Look`
/// over its base profile, which `CameraProfile` names. Indented for a settings
/// description.
///
/// With the look's settings known ([`look_source::find`]) it is written as Lightroom
/// Classic writes it, with them in `Parameters`, which Camera Raw and Lightroom need
/// to render it; their `ConvertToGrayscale` is the edit's Treatment, which Camera Raw
/// takes from the look over the photo's (#666). Without them (a fitted camera look,
/// or an edit whose look file is gone or has changed) only the look's name and UUID
/// are written, as before, which Camera Raw renders without the look.
pub(super) fn look_element(r: &Recipe) -> Option<String> {
    look_element_with(r, "   ", "crs", "rdf")
}

fn look_element_with(r: &Recipe, indent: &str, crs: &str, rdf: &str) -> Option<String> {
    let profile = r.profile.as_ref()?;
    let look = profile.enhanced.as_ref()?;
    let amount = if look.amount.is_some() {
        r.profile_amount
    } else {
        1.
    };
    let amount = (amount * 100.).round() / 100.;
    let Some(source) = look_source::find(profile) else {
        return Some(format!(
            "{indent}<{crs}:Look>\n\
             {indent} <{rdf}:Description\n\
             {indent}  {crs}:Name=\"{}\"\n\
             {indent}  {crs}:Amount=\"{}\"\n\
             {indent}  {crs}:UUID=\"{}\"\n\
             {indent}  {crs}:SupportsAmount=\"{}\"/>\n\
             {indent}</{crs}:Look>\n",
            escape_text(&profile.name),
            amount,
            escape_text(&look.uuid),
            look.amount.is_some(),
        ));
    };
    let mut out = format!(
        "{indent}<{crs}:Look>\n\
         {indent} <{rdf}:Description\n\
         {indent}  {crs}:Name=\"{}\"\n\
         {indent}  {crs}:Amount=\"{amount}\"\n\
         {indent}  {crs}:UUID=\"{}\"",
        escape_text(&profile.name),
        escape_text(&look.uuid),
    );
    for (key, value) in &source.supports {
        let _ = write!(
            out,
            "\n{indent}  {crs}:{key}=\"{}\"",
            escape_text(&value.to_ascii_lowercase())
        );
    }
    let _ = write!(
        out,
        ">\n{indent} <{crs}:Parameters>\n{indent}  <{rdf}:Description"
    );
    let black_white = r.treatment() == crate::model::recipe::Treatment::BlackWhite;
    let grayscale = (
        "ConvertToGrayscale",
        if black_white { "True" } else { "False" },
    );
    let parameters = source
        .parameters
        .iter()
        .filter(|(key, _)| key != grayscale.0)
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .chain([grayscale]);
    for (key, value) in parameters {
        let _ = write!(out, "\n{indent}   {crs}:{key}=\"{}\"", escape_text(value));
    }
    out.push_str(">\n");
    for (name, points) in &source.curves {
        let _ = write!(out, "{indent}  <{crs}:{name}>\n{indent}   <{rdf}:Seq>\n");
        for point in points {
            let _ = writeln!(
                out,
                "{indent}    <{rdf}:li>{}</{rdf}:li>",
                escape_text(point)
            );
        }
        let _ = write!(out, "{indent}   </{rdf}:Seq>\n{indent}  </{crs}:{name}>\n");
    }
    let _ = write!(
        out,
        "{indent}  </{rdf}:Description>\n\
         {indent} </{crs}:Parameters>\n\
         {indent} </{rdf}:Description>\n\
         {indent}</{crs}:Look>\n"
    );
    Some(out)
}

/// The tables of the edit's look, as the `Table_<md5>` attributes Lightroom writes
/// beside a photo's settings (none for Adobe's looks; see [`look_element`]).
pub(super) fn look_tables(r: &Recipe) -> Vec<(String, String)> {
    r.profile
        .as_ref()
        .and_then(look_source::find)
        .map(|source| source.tables.clone())
        .unwrap_or_default()
}

/// Lightroom's lens profile Setup and the profile the edit uses: the one rendering
/// when the photo is known, else the one the edit names.
fn lens_profile(s: &mut Settings, r: &Recipe, m: Option<&Metadata>) {
    let choice = &r.lens_profile_choice;
    // A Lensfun lens: Lightroom gets Auto, its own profile for the lens if it has
    // one, and RAWmakase the lens's identity (never its calibration).
    if let Some(lensfun) = choice.lensfun() {
        s.text(
            "LensProfileSetup",
            crate::lens::choice::LensProfileSetup::Auto.xmp(),
        );
        let l = &lensfun.lens;
        s.text("rawmakase:LensfunMaker", l.maker.clone());
        s.text("rawmakase:LensfunModel", l.model.clone());
        if !l.mounts.is_empty() {
            s.text("rawmakase:LensfunMounts", l.mounts.join(";"));
        }
        s.text("rawmakase:LensfunCrop", l.crop.to_string());
        s.text("rawmakase:LensfunAspect", l.aspect.to_string());
        if !lensfun.label.is_empty() {
            s.text("rawmakase:LensfunName", lensfun.label.clone());
        }
        if lensfun.provenance.database > 0 {
            s.text(
                "rawmakase:LensfunDatabase",
                lensfun.provenance.database.to_string(),
            );
        }
        return;
    }
    s.text("LensProfileSetup", choice.setup.xmp());
    let resolved = m.map(|m| r.lens_profile_in_use(m));
    let in_use = resolved.as_ref().and_then(|r| r.used);
    let missing = resolved.as_ref().is_some_and(|r| r.missing.is_some());
    let id = match (in_use, choice.adobe()) {
        // A profile the edit names that isn't imported stays named, so the edit
        // finds it again once it is; the digest the edit recorded still describes
        // the same file.
        (Some(c), Some(id))
            if missing
                || (c.profile.is(&id.filename, &id.name)
                    && (id.name.is_empty() || id.name == c.profile.name)) =>
        {
            id.clone()
        }
        (Some(c), _) => crate::lens::choice::LensProfileId::of(&c.profile),
        (None, Some(id)) => id.clone(),
        (None, None) => return,
    };
    if !id.name.is_empty() {
        s.text("LensProfileName", id.name);
    }
    if !id.filename.is_empty() {
        s.text("LensProfileFilename", id.filename);
    }
    if !id.digest.is_empty() {
        s.text("LensProfileDigest", id.digest);
    }
    if id.embedded {
        s.text("LensProfileIsEmbedded", "True");
    }
}

/// The photo a packet's settings are written for.
#[derive(Clone, Copy)]
pub(super) struct Frame<'a> {
    pub(super) metadata: &'a Metadata,
    /// The crop as rendered (see [`Photo::crop`]).
    pub(super) crop: Option<[f32; 4]>,
}

/// `r`'s settings as Camera Raw writes them, edited on the photo `shown`, whose camera
/// orientation turns the crop back to the unrotated frame Lightroom records it on.
pub(super) fn settings(r: &Recipe, shown: &Metadata, photo: Option<Frame<'_>>) -> Settings {
    settings_with_frame(r, ImageFrame::for_lightroom(shown), photo)
}

fn settings_with_frame(r: &Recipe, frame: ImageFrame, photo: Option<Frame<'_>>) -> Settings {
    let m = photo.map(|p| p.metadata);
    let mut s = Settings(Vec::new());
    s.text("ProcessVersion", super::PROCESS_VERSION);
    if let Some(profile) = &r.profile {
        let name = match &profile.enhanced {
            Some(look) => &look.base_name,
            None => &profile.name,
        };
        s.text("CameraProfile", name.clone());
        if crate::camera_profiles::fitted::is_fitted(profile) {
            s.text(
                super::FITTED_PROFILE_KEY,
                crate::camera_profiles::fitted::carried(profile),
            );
        }
    }
    // A rendered file's white balance is Lightroom's relative Temp and Tint; only
    // its recipes carry the Embedded profile, so this holds without the photo.
    if r.profile.as_ref().is_some_and(|p| p.is_embedded()) {
        // As written, in whole steps.
        let as_shot = r.incremental_temperature.round() == 0. && r.incremental_tint.round() == 0.;
        s.text("WhiteBalance", if as_shot { "As Shot" } else { "Custom" });
        s.put(
            crs::INCREMENTAL_TEMPERATURE,
            r.incremental_temperature,
            0,
            true,
        );
        s.put(crs::INCREMENTAL_TINT, r.incremental_tint, 0, true);
    } else {
        s.text("WhiteBalance", "Custom");
        s.put(crs::TEMPERATURE, r.temperature, 0, false);
        s.put(crs::TINT, r.tint, 0, true);
    }
    s.put(crs::EXPOSURE, r.exposure, 2, true);
    for (slider, value) in [
        (crs::CONTRAST, r.contrast),
        (crs::HIGHLIGHTS, r.highlights),
        (crs::SHADOWS, r.shadows),
        (crs::WHITES, r.whites),
        (crs::BLACKS, r.blacks),
        (crs::TEXTURE, r.effects.texture),
        (crs::CLARITY, r.effects.clarity),
        (crs::DEHAZE, r.effects.dehaze),
        (crs::VIBRANCE, r.vibrance),
        (crs::SATURATION, r.saturation),
    ] {
        s.put(slider, value, 0, true);
    }
    // As Camera Raw 18.7 writes them: only while HDR is on or a value was set.
    if !r.hdr.is_default() {
        s.0.extend(hdr_settings(r).0);
    }
    for (slider, value) in crs::PARAMETRIC.iter().zip(r.effects.parametric) {
        s.put(*slider, value, 0, true);
    }
    s.put(crs::CURVE_REFINE_SATURATION, r.curve_saturation, 0, false);
    for (slider, value) in crs::PARAMETRIC_SPLITS.iter().zip(r.effects.splits) {
        s.put(*slider, value, 0, false);
    }
    s.put(crs::SHARPNESS, r.sharpening, 0, false);
    s.put(crs::SHARPEN_RADIUS, r.sharpening_radius, 1, true);
    s.put(crs::SHARPEN_DETAIL, r.sharpening_detail, 0, false);
    s.put(crs::SHARPEN_EDGE_MASKING, r.sharpening_masking, 0, false);
    s.put(crs::LUMINANCE_SMOOTHING, r.noise_luma, 0, false);
    s.put(
        crs::LUMINANCE_NOISE_REDUCTION_DETAIL,
        r.effects.luma_detail,
        0,
        false,
    );
    s.put(
        crs::LUMINANCE_NOISE_REDUCTION_CONTRAST,
        r.effects.luma_contrast,
        0,
        false,
    );
    s.put(crs::COLOR_NOISE_REDUCTION, r.noise_chroma, 0, false);
    s.put(
        crs::COLOR_NOISE_REDUCTION_DETAIL,
        r.effects.chroma_detail,
        0,
        false,
    );
    s.put(
        crs::COLOR_NOISE_REDUCTION_SMOOTHNESS,
        r.effects.chroma_smoothness,
        0,
        false,
    );
    // Hue of every band, then Saturation, then Luminance, as Lightroom orders them.
    let by_property = (0..3).flat_map(|j| {
        (crs::HSL.iter().zip(&r.hsl)).map(move |(sliders, band)| (sliders[j], band[j]))
    });
    for (slider, value) in by_property {
        s.put(slider, value, 0, true);
    }
    // Black & white by Treatment or by a black & white profile, as Lightroom writes it.
    let black_white = r.treatment() == crate::model::recipe::Treatment::BlackWhite;
    s.text(
        "ConvertToGrayscale",
        if black_white { "True" } else { "False" },
    );
    if black_white {
        for (slider, value) in crs::GRAY_MIXER.iter().zip(r.effects.gray_mix) {
            s.put(*slider, value, 0, true);
        }
    }
    for (n, region) in [Region::Shadows, Region::Highlights]
        .into_iter()
        .enumerate()
    {
        let [hue, saturation, luminance] = *region.grade(r);
        s.put(crs::SPLIT_TONING_HUE[n], hue, 0, false);
        s.put(crs::SPLIT_TONING_SATURATION[n], saturation, 0, false);
        s.put(crs::COLOR_GRADE_LUM[n], luminance, 0, true);
    }
    s.put(crs::SPLIT_TONING_BALANCE, r.effects.balance, 0, true);
    let [hue, saturation, luminance] = *Region::Midtones.grade(r);
    s.put(crs::COLOR_GRADE_MIDTONE_HUE, hue, 0, false);
    s.put(crs::COLOR_GRADE_MIDTONE_SAT, saturation, 0, false);
    s.put(crs::COLOR_GRADE_MIDTONE_LUM, luminance, 0, true);
    s.put(crs::COLOR_GRADE_BLENDING, r.effects.blending, 0, false);
    let [hue, saturation, luminance] = *Region::Global.grade(r);
    s.put(crs::COLOR_GRADE_GLOBAL[0], hue, 0, false);
    s.put(crs::COLOR_GRADE_GLOBAL[1], saturation, 0, false);
    s.put(crs::COLOR_GRADE_GLOBAL[2], luminance, 0, true);
    for (sliders, primary) in crs::CALIBRATION.iter().zip(r.effects.calibration) {
        s.put(sliders[0], primary[0], 0, true);
        s.put(sliders[1], primary[1], 0, true);
    }
    s.put(crs::SHADOW_TINT, r.effects.shadow_tint, 0, true);
    s.put(crs::GRAIN_AMOUNT, r.effects.grain, 0, false);
    // A mask's Grain takes the photo's Size, Roughness and seed, whatever its Amount.
    if r.effects.grain > 0. || r.masks.iter().any(|m| m.adjust.grain != 0.) {
        s.put(crs::GRAIN_SIZE, r.effects.grain_size, 0, false);
        s.put(crs::GRAIN_FREQUENCY, r.effects.grain_roughness, 0, false);
        s.text("GrainSeed", r.effects.grain_seed.to_string());
    }
    s.put(crs::POST_CROP_VIGNETTE_AMOUNT, r.effects.vignette, 0, true);
    if r.effects.vignette != 0. {
        s.put(
            crs::POST_CROP_VIGNETTE_MIDPOINT,
            r.effects.vignette_midpoint,
            0,
            false,
        );
        s.put(
            crs::POST_CROP_VIGNETTE_ROUNDNESS,
            r.effects.vignette_roundness,
            0,
            true,
        );
        s.put(
            crs::POST_CROP_VIGNETTE_FEATHER,
            r.effects.vignette_feather,
            0,
            false,
        );
        s.put(
            crs::POST_CROP_VIGNETTE_HIGHLIGHT_CONTRAST,
            r.effects.vignette_highlights,
            0,
            false,
        );
        s.text(
            "PostCropVignetteStyle",
            r.effects.vignette_style.code().to_string(),
        );
    }
    s.put(crs::VIGNETTE_AMOUNT, r.effects.lens_vignette, 0, true);
    s.put(
        crs::VIGNETTE_MIDPOINT,
        r.effects.lens_vignette_midpoint,
        0,
        false,
    );
    for i in 0..2 {
        s.put(crs::DEFRINGE_AMOUNT[i], r.effects.defringe[i], 0, false);
        s.put(
            crs::DEFRINGE_HUE_LO[i],
            r.effects.defringe_ranges[i][0],
            0,
            false,
        );
        s.put(
            crs::DEFRINGE_HUE_HI[i],
            r.effects.defringe_ranges[i][1],
            0,
            false,
        );
    }
    s.text("LensProfileEnable", if r.lens_profile { "1" } else { "0" });
    // Written only off, so the settings of every edit that keeps it on read as
    // before; a preset carries it either way (`preset_write::preset`).
    if !r.lens_file_correction {
        s.text(super::FILE_LENS_CORRECTION_KEY, "0");
    }
    lens_profile(&mut s, r, m);
    s.text("AutoLateralCA", if r.lens_ca { "1" } else { "0" });
    s.put(
        crs::LENS_PROFILE_DISTORTION_SCALE,
        r.lens_distortion,
        0,
        false,
    );
    s.put(
        crs::LENS_PROFILE_VIGNETTING_SCALE,
        r.lens_vignetting,
        0,
        false,
    );
    s.put(
        crs::LENS_MANUAL_DISTORTION_AMOUNT,
        r.lens_manual_distortion,
        0,
        true,
    );
    // Lightroom's panel switches, written only for panels switched off.
    for panel in r.panels.switched_off() {
        for key in panel.lightroom_keys() {
            s.text(key, "False");
        }
    }
    let t = &r.transform;
    s.put(crs::PERSPECTIVE_VERTICAL, t.vertical, 0, true);
    s.put(crs::PERSPECTIVE_HORIZONTAL, t.horizontal, 0, true);
    s.put(crs::PERSPECTIVE_ROTATE, t.rotate, 1, true);
    s.put(crs::PERSPECTIVE_ASPECT, t.aspect, 0, true);
    s.put(crs::PERSPECTIVE_SCALE, t.scale, 0, false);
    s.put(crs::PERSPECTIVE_X, t.offset_x, 2, true);
    s.put(crs::PERSPECTIVE_Y, t.offset_y, 2, true);
    let u = &r.upright;
    s.text("PerspectiveUpright", u.mode.code().to_string());
    if !u.corrections.is_empty() {
        s.text("UprightTransformCount", u.corrections.len().to_string());
    }
    for (i, m) in u.corrections.iter().enumerate() {
        let m: Vec<String> = m.iter().map(|x| format!("{x:.9}")).collect();
        s.text(&format!("UprightTransform_{i}"), m.join(","));
    }
    // Guided's guides as Camera Raw writes them: "x1,y1,x2,y2" with nine decimals.
    if !u.guides.is_empty() {
        s.text("UprightFourSegmentsCount", u.guides.len().to_string());
    }
    for (i, g) in u.guides.iter().enumerate() {
        // The shortest decimal that reads back as the same number, so 0.7 is written
        // 0.700000000 rather than its nearest single-precision value.
        let fixed = |v: f32| format!("{:.9}", v.to_string().parse::<f64>().unwrap_or(0.));
        let ends = [g.a[0], g.a[1], g.b[0], g.b[1]].map(fixed);
        s.text(&format!("UprightFourSegments_{i}"), ends.join(","));
    }
    for (key, value) in &u.lightroom {
        s.text(key, value.clone());
    }
    // With Constrain Crop, the crop as rendered: Camera Raw renders the stored crop as it
    // is, and Lightroom stores the crop it constrained. Without the photo (a preset),
    // the crop as drawn, which the photo it is applied to constrains again.
    // Lightroom's crop is turned with the photo, and its angle turns the other way
    // (`crop.rs`). The corners are found for the angle as written, to 0.01°, so that
    // reading them back gives this crop.
    let [w, h] = frame.size();
    let size = if frame.turns % 2 == 1 { [h, w] } else { [w, h] };
    let straighten = (frame.handed(r.straighten) * 100.).round() / 100.;
    let (crop, angle) = super::crop::to_lightroom(
        frame.rect_to_unrotated(photo.and_then(|p| p.crop).unwrap_or(r.crop)),
        straighten,
        size,
    );
    for (edge, value) in crs::CROP.into_iter().zip(crop) {
        s.put(edge, value, 6, false);
    }
    // Not −0.00.
    s.put(crs::CROP_ANGLE, angle + 0., 2, true);
    s.text(
        "CropConstrainToWarp",
        if r.constrain_crop { "1" } else { "0" },
    );
    let cropped = crop != [0., 0., 1., 1.] || angle != 0.;
    s.text("HasCrop", if cropped { "True" } else { "False" });
    s.text("HasSettings", "True");
    s
}

/// The master point curve and the Red, Green and Blue ones, as Camera Raw writes them.
pub(super) fn curves(out: &mut String, rgb: &ToneCurve, channels: &[ToneCurve; 3]) {
    curves_with(out, "   ", "crs", "rdf", rgb, channels);
}

fn curves_with(
    out: &mut String,
    indent: &str,
    crs: &str,
    rdf: &str,
    rgb: &ToneCurve,
    channels: &[ToneCurve; 3],
) {
    let all = [rgb, &channels[0], &channels[1], &channels[2]];
    let names = ["", "Red", "Green", "Blue"];
    // Curves that go on above white are written whole and once more cut at white, for
    // programs that don't read those. All four, as Camera Raw reads either the one set
    // or the other.
    if all.iter().any(|c| c.reaches_above_white()) {
        for (c, name) in all.iter().zip(names) {
            let name = format!("ExtendedToneCurvePV2012{name}");
            curve_with(out, indent, crs, rdf, &name, c);
        }
    }
    for (c, name) in all.iter().zip(names) {
        let name = format!("ToneCurvePV2012{name}");
        curve_with(out, indent, crs, rdf, &name, &c.cut_at_white());
    }
}

/// `c`'s points on the file's scale of whole steps, 255 at white. Points closer than a step
/// move apart, as a file with two on the same input can't be read.
pub(super) fn steps(c: &ToneCurve) -> Vec<[i32; 2]> {
    let step = |p: &[f32; 2]| p.map(|v| (v * 255.).round() as i32);
    let mut points: Vec<[i32; 2]> = c.points.iter().map(step).collect();
    let last = points.last().map_or(0, |p| p[0]);
    for i in 1..points.len() {
        points[i][0] = points[i][0].max(points[i - 1][0] + 1);
    }
    // The last one stays where it was, and those before it make room.
    let mut most = last.max(points.len() as i32 - 1);
    for p in points.iter_mut().rev() {
        p[0] = p[0].min(most);
        most = p[0] - 1;
    }
    points
}

fn curve_with(out: &mut String, indent: &str, crs: &str, rdf: &str, name: &str, c: &ToneCurve) {
    let _ = write!(out, "{indent}<{crs}:{name}>\n{indent} <{rdf}:Seq>\n");
    for [x, y] in steps(c) {
        let _ = writeln!(out, "{indent}  <{rdf}:li>{x}, {y}</{rdf}:li>");
    }
    let _ = write!(out, "{indent} </{rdf}:Seq>\n{indent}</{crs}:{name}>\n");
}

/// What to write for a recipe without Point Color swatches.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NoPointColors {
    /// Nothing: a photo's settings without swatches.
    Omit,
    /// Lightroom's empty selection, so that applying a preset clears swatches.
    EmptySelection,
}

/// `crs:PointColors` and `crs:ColorVariance`, one item per swatch.
pub(super) fn point_colors(out: &mut String, r: &Recipe, empty: NoPointColors) {
    point_colors_with(out, "   ", "crs", "rdf", r, empty);
}

fn point_colors_with(
    out: &mut String,
    indent: &str,
    crs: &str,
    rdf: &str,
    r: &Recipe,
    empty: NoPointColors,
) {
    use crate::model::point_color::{ListText, format_list};
    let text = if r.point_colors.is_empty() {
        if empty == NoPointColors::Omit {
            return;
        }
        ListText {
            points: vec![["-1.000000"; 19].join(", ")],
            variances: vec!["-50.000000".into()],
        }
    } else {
        format_list(&r.point_colors)
    };
    swatch_lists(
        out,
        indent,
        crs,
        rdf,
        ["PointColors", "ColorVariance"],
        text,
    );
}

/// Point Color swatches and their variances as two `crs` lists with these names.
pub(super) fn swatch_lists(
    out: &mut String,
    indent: &str,
    crs: &str,
    rdf: &str,
    [points, variances]: [&str; 2],
    text: crate::model::point_color::ListText,
) {
    for (name, items) in [(points, text.points), (variances, text.variances)] {
        let _ = write!(out, "{indent}<{crs}:{name}>\n{indent} <{rdf}:Seq>\n");
        for item in items {
            let _ = writeln!(out, "{indent}  <{rdf}:li>{item}</{rdf}:li>");
        }
        let _ = write!(out, "{indent} </{rdf}:Seq>\n{indent}</{crs}:{name}>\n");
    }
}

/// Resolved Camera Raw develop settings ready to merge into an XMP sidecar.
#[derive(Clone, Debug, PartialEq)]
pub struct SidecarDevelop {
    /// Scalar attributes `(namespace_uri, local_name, value)` in `CRS` and
    /// `RAWMAKASE` namespaces (`crs:AlreadyApplied="False"`, `crs:HasSettings="True"`,
    /// `crs:RawFileName`, sliders, look tables, Lensfun / fitted profile keys).
    pub(crate) attrs: Vec<(&'static str, String, String)>,
    /// Final displayed EXIF orientation (`1..=8`) written to `tiff:Orientation`.
    pub(crate) orientation: u8,
    /// Structured `crs:*` child elements (`Look`, tone curves, `PointColors`,
    /// `ColorVariance`, `RetouchAreas`, `RedEyeInfo`, `MaskGroupBasedCorrections`)
    /// kept as `(local_name, generator_inputs)` — pre-rendered with canonical
    /// `crs`/`rdf` prefixes and re-prefixed on merge when an existing sidecar
    /// binds custom prefixes.
    pub(crate) recipe: Box<Recipe>,
    pub(crate) image_frame: ImageFrame,
    /// The photo's Temperature and Tint, where a mask's own light can be told apart
    /// from them; `None` for a rendered or monochrome photo.
    pub(crate) photo_light: Option<[f32; 2]>,
}

impl SidecarDevelop {
    /// Final displayed EXIF orientation (`1..=8`) written to `tiff:Orientation`.
    pub fn orientation(&self) -> u8 {
        self.orientation
    }
}

/// Builds the full [`SidecarDevelop`] payload (global settings, look, curves,
/// point color, `tiff:Orientation`, and local edits) for `r` on photo `m`.
///
/// Crop and straighten are inverted through the photo's final displayed
/// orientation (`Orientation::source(m).with_recipe(r)`) into Lightroom's
/// unrotated sensor frame so reading the sidecar back with `tiff:Orientation`
/// reproduces the exact crop, angle, turns, and flips. Local edits stay in
/// camera-oriented image space and use `ImageFrame::for_lightroom(m)`.
pub fn sidecar_develop(
    r: &Recipe,
    m: &Metadata,
    raw_name: &str,
    rendered_crop: Option<[f32; 4]>,
) -> SidecarDevelop {
    let base_frame = ImageFrame::for_lightroom(m);
    let final_orientation = crate::model::orientation::Orientation::source(m).with_recipe(r);
    let mut crop_frame = base_frame;
    crop_frame.turns = final_orientation.turns;
    crop_frame.mirrored = final_orientation.mirrored;

    let mut attrs: Vec<(&'static str, String, String)> = Vec::new();
    if !raw_name.is_empty() {
        attrs.push((CRS, "RawFileName".into(), raw_name.to_string()));
    }
    let split = |key: String, value: String| -> (&'static str, String, String) {
        if let Some(local) = key.strip_prefix(super::RAWMAKASE_PREFIX) {
            (crate::xml::ns::RAWMAKASE, local.to_string(), value)
        } else {
            (CRS, key, value)
        }
    };
    for (k, v) in settings_with_frame(
        r,
        crop_frame,
        Some(Frame {
            metadata: m,
            crop: rendered_crop,
        }),
    )
    .0
    {
        attrs.push(split(k, v));
    }
    for (k, v) in look_tables(r) {
        attrs.push(split(k, v));
    }
    attrs.push((CRS, "AlreadyApplied".into(), "False".into()));

    SidecarDevelop {
        attrs,
        orientation: final_orientation.exif(),
        recipe: Box::new(r.clone()),
        image_frame: base_frame,
        photo_light: (!m.is_rendered() && !m.monochrome).then_some([r.temperature, r.tint]),
    }
}

impl SidecarDevelop {
    /// Emits all structured `crs:*` child elements (`Look`, curves, point
    /// color, `RetouchAreas`, `RedEyeInfo`, `MaskGroupBasedCorrections`) using
    /// the active namespace prefixes `crs` and `rdf`.
    pub(crate) fn write_elements(&self, out: &mut String, indent: &str, crs: &str, rdf: &str) {
        if let Some(look) = look_element_with(&self.recipe, indent, crs, rdf) {
            out.push_str(&look);
        }
        let r = &self.recipe;
        curves_with(out, indent, crs, rdf, &r.curve, &r.effects.channels);
        point_colors_with(out, indent, crs, rdf, &self.recipe, NoPointColors::Omit);
        if let Some(xml) = super::local::write_retouch_areas(
            &self.recipe.retouch,
            self.image_frame,
            indent,
            crs,
            rdf,
        ) {
            out.push_str(&xml);
        }
        if let Some(xml) = super::local::write_red_eye_info(
            self.recipe.red_eye.as_slice(),
            self.image_frame,
            indent,
            crs,
            rdf,
        ) {
            out.push_str(&xml);
        }
        if let Some(xml) = super::local::write_mask_group_based_corrections(
            &self.recipe.masks,
            self.photo_light,
            self.image_frame,
            indent,
            crs,
            rdf,
        ) {
            out.push_str(&xml);
        }
    }
}

/// A language alternative (dc:title, dc:description, dc:rights); nothing
/// when it has no text.
fn lang_alt(out: &mut String, name: &str, langs: &[(String, String)]) {
    if langs.is_empty() {
        return;
    }
    let _ = write!(out, "   <{name}>\n    <rdf:Alt>\n");
    for (lang, text) in langs {
        let _ = writeln!(
            out,
            "     <rdf:li xml:lang=\"{}\">{}</rdf:li>",
            escape_text(lang),
            escape_text(text)
        );
    }
    let _ = write!(out, "    </rdf:Alt>\n   </{name}>\n");
}
/// An unordered (Bag) or ordered (Seq) list; nothing when empty.
fn list(out: &mut String, name: &str, kind: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    let _ = write!(out, "   <{name}>\n    <rdf:{kind}>\n");
    for item in items {
        let _ = writeln!(out, "     <rdf:li>{}</rdf:li>", escape_text(item));
    }
    let _ = write!(out, "    </rdf:{kind}>\n   </{name}>\n");
}
/// dc:subject, every keyword and its ancestors once, and
/// lr:hierarchicalSubject, each keyword's path joined with "|" (a top-level
/// keyword as a one-name path, as Lightroom writes it). Names Lightroom's
/// keyword options leave out of exports are left out of both: a keyword
/// whose parents do not all export goes in the hierarchy alone. "|" always
/// separates there, so a path with a name containing it is left out of it.
pub fn keyword_lists(keywords: &[KeywordPath]) -> (Vec<String>, Vec<String>) {
    let mut subject: Vec<String> = Vec::new();
    let mut hierarchical: Vec<String> = Vec::new();
    for keyword in keywords {
        let names: Vec<(&str, bool)> = keyword
            .path
            .iter()
            .zip(keyword.exported.iter().chain(std::iter::repeat(&true)))
            .map(|(n, e)| (n.trim(), *e))
            .filter(|(n, _)| !n.is_empty())
            .collect();
        if !names.last().is_some_and(|(_, e)| *e) {
            continue;
        }
        for (name, exported) in &names {
            if *exported && !subject.iter().any(|s| s == name) {
                subject.push(name.to_string());
            }
        }
        let path: Vec<&str> = if names.iter().all(|(_, e)| *e) {
            names.iter().map(|(n, _)| *n).collect()
        } else {
            names.last().map(|(n, _)| *n).into_iter().collect()
        };
        if !path.is_empty() && path.iter().all(|n| !n.contains('|')) {
            let joined = path.join("|");
            if !hierarchical.contains(&joined) {
                hierarchical.push(joined);
            }
        }
    }
    (subject, hierarchical)
}

/// The XMP packet for an exported photo.
pub fn packet(r: &Recipe, m: &Metadata, photo: &Photo) -> String {
    packet_for(r, m, photo, None)
}

/// What a merged DNG (Merge to HDR's or a panorama's stitch) says of itself
/// in its XMP.
#[derive(Clone, Debug, Default)]
pub struct MergedDng {
    /// What merged it.
    pub kind: MergeKind,
    /// As [`Photo::creator_tool`].
    pub creator_tool: String,
    /// The DNG's file name (`crs:RawFileName`).
    pub name: String,
    /// The reference frame's file name, which Lightroom's merges keep as
    /// `xmpMM:PreservedFileName`.
    pub reference: String,
    /// As [`Photo::captured`]: the DNG's EXIF's.
    pub captured: Option<String>,
    /// As [`Photo::now`].
    pub now: String,
}

/// What a merged DNG was merged by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MergeKind {
    /// Merge to HDR: `aux:IsMergedHDR`.
    #[default]
    Hdr,
    /// Photo Merge › Panorama: `aux:IsMergedPanorama`, and
    /// `aux:DistortionCorrectionAlreadyApplied`, as Lightroom's panoramas
    /// say, since the stitch undid the lens's distortion. Its vignetting and
    /// chromatic aberration are left, and not claimed corrected.
    Panorama,
}

/// The XMP packet a DNG Merge to HDR or a panorama's stitch wrote holds, as
/// Lightroom Classic's merges hold one: `r`, its starting settings, still to
/// be applied (`crs:AlreadyApplied` False), and what merged it
/// ([`MergeKind`]). `m` is the DNG's.
pub fn merged_dng_packet(r: &Recipe, m: &Metadata, merged: &MergedDng) -> String {
    let photo = Photo {
        creator_tool: merged.creator_tool.clone(),
        raw_name: merged.name.clone(),
        captured: merged.captured.clone(),
        now: merged.now.clone(),
        settings: true,
        format: "image/dng".into(),
        ..Default::default()
    };
    packet_for(r, m, &photo, Some(merged))
}

/// [`packet`], or with `merged` [`merged_dng_packet`].
fn packet_for(r: &Recipe, m: &Metadata, photo: &Photo, merged: Option<&MergedDng>) -> String {
    let mut attributes: Vec<(String, String)> = Vec::new();
    if !photo.creator_tool.is_empty() {
        attributes.push(("xmp:CreatorTool".into(), photo.creator_tool.clone()));
    }
    attributes.push(("xmp:ModifyDate".into(), photo.now.clone()));
    attributes.push(("xmp:MetadataDate".into(), photo.now.clone()));
    let created = photo
        .created
        .clone()
        .or_else(|| photo.captured.as_deref().and_then(xmp_date));
    if let Some(date) = created {
        attributes.push(("xmp:CreateDate".into(), date.clone()));
        attributes.push(("photoshop:DateCreated".into(), date));
    }
    if photo.rating != 0 {
        attributes.push(("xmp:Rating".into(), photo.rating.to_string()));
    }
    if !photo.label.is_empty() {
        attributes.push(("xmp:Label".into(), photo.label.clone()));
    }
    if photo.lens && !m.lens_model.is_empty() {
        attributes.push(("aux:Lens".into(), m.lens_model.clone()));
    }
    match merged.map(|m| m.kind) {
        Some(MergeKind::Hdr) => attributes.push(("aux:IsMergedHDR".into(), "True".into())),
        Some(MergeKind::Panorama) => {
            attributes.push(("aux:IsMergedPanorama".into(), "True".into()));
            attributes.push((
                "aux:DistortionCorrectionAlreadyApplied".into(),
                "True".into(),
            ));
        }
        None => {}
    }
    let preserved = merged.map_or(&photo.raw_name, |m| &m.reference);
    if !preserved.is_empty() {
        attributes.push(("xmpMM:PreservedFileName".into(), preserved.clone()));
    }
    attributes.push(("dc:format".into(), photo.format.clone()));
    if photo.settings {
        if !photo.raw_name.is_empty() {
            attributes.push(("crs:RawFileName".into(), photo.raw_name.clone()));
        }
        attributes.extend(
            settings(
                r,
                m,
                Some(Frame {
                    metadata: m,
                    crop: photo.crop,
                }),
            )
            .0
            .into_iter()
            .map(|(k, v)| (super::qualified(&k), v)),
        );
        attributes.extend(
            look_tables(r)
                .into_iter()
                .map(|(k, v)| (super::qualified(&k), v)),
        );
        // Lightroom's merges say HDR is off even where Camera Raw would leave
        // the default out, so that no default of the reader's turns it on.
        if merged.is_some() && r.hdr.is_default() {
            attributes.push(("crs:HDREditMode".into(), "0".into()));
        }
        let applied = if merged.is_some() { "False" } else { "True" };
        attributes.push(("crs:AlreadyApplied".into(), applied.into()));
    }
    let mut out = format!(
        "  <rdf:Description rdf:about=\"\"\n    \
         xmlns:xmp=\"{XMP}\"\n    \
         xmlns:aux=\"{AUX}\"\n    \
         xmlns:photoshop=\"{PHOTOSHOP}\"\n    \
         xmlns:xmpMM=\"{XMP_MM}\"\n    \
         xmlns:dc=\"{DC}\"\n    \
         xmlns:lr=\"{LR}\"\n    \
         xmlns:crs=\"{CRS}\"{}{}",
        super::rawmakase_namespace(attributes.iter().map(|(k, _)| k.as_str())),
        if photo.regions.is_empty() {
            String::new()
        } else {
            super::regions::NAMESPACES
                .iter()
                .map(|(prefix, uri)| format!("\n    xmlns:{prefix}=\"{uri}\""))
                .collect()
        }
    );
    for (key, value) in &attributes {
        let _ = write!(out, "\n   {key}=\"{}\"", escape_text(value));
    }
    out.push_str(">\n");
    lang_alt(&mut out, "dc:title", &photo.title);
    lang_alt(&mut out, "dc:description", &photo.caption);
    lang_alt(&mut out, "dc:rights", &photo.rights);
    list(&mut out, "dc:creator", "Seq", &photo.creators);
    let (subject, hierarchical) = keyword_lists(&photo.keywords);
    list(&mut out, "dc:subject", "Bag", &subject);
    list(&mut out, "lr:hierarchicalSubject", "Bag", &hierarchical);
    out.push_str(&super::regions::element(
        &photo.regions,
        photo.size.0,
        photo.size.1,
    ));
    if photo.settings {
        out.extend(look_element(r));
        curves(&mut out, &r.curve, &r.effects.channels);
        point_colors(&mut out, r, NoPointColors::Omit);
    }
    out.push_str("  </rdf:Description>\n");
    xml::packet(&out)
}
