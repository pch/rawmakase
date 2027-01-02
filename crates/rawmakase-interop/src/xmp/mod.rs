//! Namespace-aware Adobe settings parsing and application to a develop recipe.
mod apply;
mod crop;
pub(crate) use apply::{
    AUTO_TONE_KEYS, UNMEASURED, boolean, is_metadata_key, look_named, profile_named,
};
pub mod descriptive;
mod filter_list;
pub(crate) use filter_list::read_lua as read_lua_filters;
pub mod local;
pub(crate) mod look;
mod parse;
pub mod preset_write;
pub mod regions;
pub mod sidecar;
pub mod write;
use crate::color::curve::ToneCurve;
pub use parse::{
    DevelopXmp, extract_develop_xmp, is_sidecar_for_photo, parse, parse_photo_settings,
};
/// RAWmakase's own settings (`xml::ns::RAWMAKASE`) are read and written under this
/// prefix among the Camera Raw settings.
pub(crate) const RAWMAKASE_PREFIX: &str = "rawmakase:";
/// The Lensfun lens an edit chose, by its identity: maker and model as Lensfun
/// identifies them, its mounts (`;`-separated), the crop factor and aspect ratio it was
/// calibrated at, the name shown and the database's timestamp. Never its calibration.
pub(crate) const LENSFUN_KEYS: [&str; 7] = [
    "rawmakase:LensfunMaker",
    "rawmakase:LensfunModel",
    "rawmakase:LensfunMounts",
    "rawmakase:LensfunCrop",
    "rawmakase:LensfunAspect",
    "rawmakase:LensfunName",
    "rawmakase:LensfunDatabase",
];
/// Whether the edit applies the lens correction the file always carries
/// ([`Recipe::lens_file_correction`](crate::model::recipe::Recipe::lens_file_correction)):
/// "1" or "0", written only as "0" outside presets. RAWmakase's own: no key of
/// the `crs:` namespace means it, and none is reused for it.
pub(crate) const FILE_LENS_CORRECTION_KEY: &str = "rawmakase:FileLensCorrection";
/// A fitted camera look carried whole (`camera_profiles::fitted::carried`): no
/// other application can rebuild it from its name.
pub(crate) const FITTED_PROFILE_KEY: &str = "rawmakase:FittedProfile";
/// A mask's own light, on its correction beside the `crs:LocalTemperature` and
/// `crs:LocalTint` written for Lightroom, which has only relative ones: its temperature
/// (kelvin) and tint, then those two values as written. Another application that changes
/// them leaves the two different, and its change is then what counts.
pub(crate) const MASK_WHITE_BALANCE_KEY: &str = "rawmakase:LocalWhiteBalance";
/// A settings key as XMP writes it: Camera Raw's under `crs:`, RAWmakase's own as
/// they are.
pub(crate) fn qualified(key: &str) -> String {
    if key.starts_with(RAWMAKASE_PREFIX) {
        key.to_string()
    } else {
        format!("crs:{key}")
    }
}
/// The namespace declaration RAWmakase's own settings need, when `keys` have any.
pub(crate) fn rawmakase_namespace<'a>(mut keys: impl Iterator<Item = &'a str>) -> String {
    if keys.any(|k| k.starts_with(RAWMAKASE_PREFIX)) {
        format!("\n    xmlns:rawmakase=\"{}\"", crate::xml::ns::RAWMAKASE)
    } else {
        String::new()
    }
}

/// What applying settings that ask for Auto measures on the decoded photo; the
/// parameter type of this module's application functions.
pub use crate::model::measures::PhotoMeasures;
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub group: String,
    pub path: PathBuf,
    pub settings: BTreeMap<String, String>,
    pub curves: BTreeMap<String, ToneCurve>,
    pub look: String,
    pub blockers: Vec<String>,
    pub notes: Vec<String>,
    pub photo_settings: bool,
    /// Spot removal and masks (see `local`), as nested data.
    pub local: BTreeMap<String, local::Node>,
    /// Shipped with RAWmakase (see `presets::builtin`). Like a photo's own edit, a
    /// built-in preset's Adobe profile falls back to RAWmakase's own profile when it
    /// isn't imported.
    pub builtin: bool,
}
/// The process version RAWmakase renders with, written into every Camera Raw
/// settings packet, preset and curve file so Camera Raw renders them the same way.
/// Camera Raw renders the same settings differently under an earlier version: under
/// 11.0, Profile Amounts above 100% (#1188).
pub(crate) const PROCESS_VERSION: &str = "15.4";
/// Whether a `ProcessVersion` value is from before process version 2012 (6.7), whose
/// controls and point curve Lightroom keeps apart from the 2012 ones.
pub(crate) fn before_process_2012(version: &str) -> bool {
    version
        .parse::<f32>()
        .is_ok_and(|v| v.is_finite() && v < 6.7)
}
/// Whether a `ProcessVersion` value is explicitly process version 2012 (6.7) or later.
pub(crate) fn is_process_2012_or_later(version: &str) -> bool {
    version
        .parse::<f32>()
        .is_ok_and(|v| v.is_finite() && v >= 6.7)
}
/// Process version 2003/2010 basic tone controls that Lightroom leaves alongside
/// their 2012 counterparts on upgraded photos and ignores under PV2012+.
pub(crate) const LEGACY_TONE_KEYS: [&str; 7] = [
    "Exposure",
    "Contrast",
    "Brightness",
    "Shadows",
    "Clarity",
    "FillLight",
    "HighlightRecovery",
];
/// Camera Raw's extended point-curve element names (master and RGB channels).
pub(crate) const EXTENDED_CURVE_KEYS: [&str; 4] = [
    "ExtendedToneCurvePV2012",
    "ExtendedToneCurvePV2012Red",
    "ExtendedToneCurvePV2012Green",
    "ExtendedToneCurvePV2012Blue",
];
/// Interprets an `ExtendedToneCurvePV2012*` point list in Camera Raw's units: 255 is
/// white, and 500 ([`crate::color::curve::TOP`]) four stops above it.
///
/// - It is a regular [`ToneCurve`], whose points can lie above white, and overrides
///   `ToneCurvePV2012*`, which Camera Raw writes beside it cut at white, with HDR on or
///   off (Camera Raw 19.1).
/// - Any curve with a coordinate beyond `500`, a straight diagonal too, returns
///   `Ok(None)` so strict callers refuse it and lenient/catalog callers warn and do as
///   Camera Raw 19.1: with such a master curve they fall back to `ToneCurvePV2012*`, and
///   with one such channel curve beside a valid master they use none of the channels'.
/// - A strictly linear identity curve (`y == x` at every point, starting at
///   `(0, 0)` and reaching at least `255`) reduces to [`ToneCurve::default`]
///   (Camera Raw 19.0.1 renders zero pixel difference).
/// - Malformed point lists (wrong count, non-finite, negative, or
///   non-increasing inputs) return `Err`.
pub(crate) fn parse_extended_curve(raw: &[[f32; 2]]) -> anyhow::Result<Option<ToneCurve>> {
    use anyhow::ensure;
    ensure!(
        (2..=crate::color::curve::MAX_POINTS).contains(&raw.len()),
        "Curve needs 2–32 points"
    );
    ensure!(
        raw.iter().flatten().all(|v| v.is_finite() && *v >= 0.),
        "Invalid curve point"
    );
    ensure!(
        raw.windows(2)
            .all(|p| (p[1][0] - p[0][0]) / 255. >= crate::color::curve::MIN_INPUT_SPACING),
        "Curve points must have distinct increasing inputs"
    );
    if raw.iter().flatten().any(|&v| v > 500.) {
        return Ok(None);
    }
    let above_white = raw.iter().flatten().any(|&v| v > 255.);
    let identity = raw[0] == [0., 0.]
        && raw.last().is_some_and(|p| p[0] >= 255.)
        && raw.iter().all(|&[x, y]| x == y);
    if above_white && identity {
        return Ok(Some(ToneCurve::default()));
    }
    let curve = ToneCurve {
        points: raw.iter().map(|&[x, y]| [x / 255., y / 255.]).collect(),
        smooth: true,
        natural: true,
    };
    curve.validate_extended()?;
    Ok(Some(curve))
}
impl Preset {
    /// AI Denoise Amount (`0..=100`) requested by an Enhance filter in this
    /// preset, when present and valid.
    pub fn ai_denoise_amount(&self) -> Option<f32> {
        self.settings
            .get(filter_list::AI_DENOISE)
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|a| a.is_finite() && (0. ..=100.).contains(a))
    }

    /// Whether an Enhance filter in this preset requests 2× Super Resolution
    /// (AI Upscale).
    pub fn ai_upscale(&self) -> bool {
        self.settings
            .get(filter_list::AI_UPSCALE)
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true"))
    }

    /// The point-curve key prefixes these settings render, first choice first.
    /// In Camera Raw 19.0.1, `ExtendedToneCurvePV2012` overrides
    /// `ToneCurvePV2012` whenever present. Before process version 2012,
    /// Lightroom renders the `ToneCurve` set and ignores the `ToneCurvePV2012`
    /// set that Lightroom 5 stores beside it (#1079).
    pub fn point_curve_keys(&self) -> [&'static str; 3] {
        let legacy = self
            .settings
            .get("ProcessVersion")
            .is_some_and(|v| before_process_2012(v));
        if legacy {
            ["ToneCurve", "ExtendedToneCurvePV2012", "ToneCurvePV2012"]
        } else {
            ["ExtendedToneCurvePV2012", "ToneCurvePV2012", "ToneCurve"]
        }
    }
    /// The prefixes to look for a set with Red, Green and Blue curves under, in order: the
    /// extended one alone where its master curve is the one used, since Camera Raw then
    /// ignores the ordinary channel curves too.
    pub fn channel_curve_keys(&self) -> Vec<&'static str> {
        let keys = self.point_curve_keys();
        match keys.iter().find(|k| self.curves.contains_key(**k)) {
            Some(k) if k.starts_with("Extended") => vec![k],
            _ => keys.to_vec(),
        }
    }
}
#[cfg(test)]
mod key_table_tests;
#[cfg(test)]
mod tests;
