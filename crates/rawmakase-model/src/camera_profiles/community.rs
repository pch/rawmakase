//! Standard and Color for a community camera profile from the catalogue
//! ([`super::catalogue`]), beside the downloaded file itself, which the Profile menu
//! lists as Flat (docs/lightroom-profiles.md#community-camera-profiles).
//!
//! RawTherapee's and ART's profiles measure colour and leave contrast to a later
//! step of their own, so their tone curve is a straight line and they look flat and
//! dark on their own. For such a file, Standard is the same profile with the DNG
//! default tone curve, the one RAWmakase Standard has; and Color
//! is an all-rounder look over that Standard with deeper, film-like shadows, slightly
//! calmer colour, most of all in skin, and a few small hue shifts. The base
//! curve replaces the file's in the profile itself rather than coming as a look's
//! curve: a look's curve applies after the profile's tone, channel by channel, and
//! would render differently.
//!
//! Both are built only for a library file that holds a catalogue profile's exact
//! bytes, so a name always means the same rendering. Standard is a camera profile
//! that XMP, presets and raw defaults name ("NIKON Z F Standard"), as they name
//! RAWmakase Standard; Color is a look over it with a UUID made from the pinned
//! SHA-256 of the file, so a preset or sidecar that names it finds it again. No
//! imported profile may take either name ([`reserved`]).
use super::{
    CameraProfile,
    catalogue::Entry,
    enhanced::{AmountRange, Enhanced},
    library::MenuEntry,
    open::{self, Band},
};
use crate::color::curve::{CurveLut, ToneCurve};

/// The menu titles of the downloaded file and the two built over it.
pub const FLAT: &str = "Flat";
pub const STANDARD: &str = "Standard";
pub const COLOR: &str = "Color";

/// Identifies a variation's UUID scheme; changing it gives every variation a new
/// UUID, so presets naming the old ones no longer find them.
const UUID_SCHEME: &str = "rawmakase-community-look-v1";

/// Saturation of every colour in the Color look, before [`COLOR_BANDS`]: it offsets
/// the saturation the look's curve adds, evenly, so no hue is left stronger than its
/// neighbours.
const COLOR_SATURATION: f32 = 0.92;
/// Hue bands of the Color look, in degrees of linear ProPhoto RGB. The shifts are
/// small: these profiles measure colour well, and the look should not undo that.
const COLOR_BANDS: &[Band] = &[
    // Reds a little toward orange, so lips and flushed skin don't turn magenta.
    Band {
        hue: 8.,
        width: 18.,
        shift: 1.5,
        saturation: 0.99,
        value: 0.98,
    },
    // Skin calmer: over some of these profiles, fair skin comes out flushed without it.
    // It is wide, so calming fades evenly from red to orange, and it moves no hue.
    Band {
        hue: 24.,
        width: 24.,
        shift: 0.,
        saturation: 0.9,
        value: 1.,
    },
    // Evenly lit skin keeps close to the hue the profile measured, a little softer.
    Band {
        hue: 31.,
        width: 20.,
        shift: 0.,
        saturation: 0.98,
        value: 1.,
    },
    // Skin in shade or under foliage turns yellow-green; bring it back toward orange.
    // Every community profile shares the look, so the shift stays small rather than
    // correcting for any one camera.
    Band {
        hue: 40.,
        width: 14.,
        shift: -2.5,
        saturation: 1.,
        value: 1.,
    },
    // Yellows warmer.
    Band {
        hue: 58.,
        width: 20.,
        shift: -2.5,
        saturation: 0.99,
        value: 0.99,
    },
    // Foliage toward yellow, quieter and slightly deeper, so greens don't turn neon.
    Band {
        hue: 95.,
        width: 34.,
        shift: -3.,
        saturation: 0.95,
        value: 0.97,
    },
    // Sky away from violet and a little deeper. A larger shift, or one in aqua that
    // adds to it, turns denim and deep skies teal.
    Band {
        hue: 238.,
        width: 30.,
        shift: -1.8,
        saturation: 0.98,
        value: 0.965,
    },
    // Purples calmer, so fringes and LED light stay restrained.
    Band {
        hue: 290.,
        width: 28.,
        shift: -2.,
        saturation: 0.96,
        value: 0.98,
    },
];
/// Encoded-sRGB highlight saturation roll-off `(start, strength)` for the Color
/// look: bright colours ease toward white instead of clipping to a flat hue.
const COLOR_HIGHLIGHT_ROLLOFF: (f32, f32) = (0.76, 0.2);
/// Encoded-sRGB shadow saturation roll-off `(end, strength)` for the Color look,
/// keeping deep shadows clean without draining warmth from shaded skin.
const COLOR_SHADOW_ROLLOFF: (f32, f32) = (0.18, 0.05);
/// Encoded-sRGB points of the Color look's curve: film-like depth in the shadows and
/// lower mid-tones over a soft toe, and little lift above mid grey, so lit skin keeps
/// its detail. The toe never gets flat enough to block up shadow detail. Part of
/// the depth makes up for these profiles, which with the default curve render
/// shadows lighter than the plain camera matrix does.
const COLOR_CURVE: &[[f32; 2]] = &[
    [0., 0.],
    [0.1, 0.066],
    [0.2, 0.157],
    [0.33, 0.304],
    [0.5, 0.498],
    [0.75, 0.764],
    [0.9, 0.911],
    [1., 1.],
];

/// Standard and Color over `file`, the catalogue profile `entry` read from a file
/// that holds its exact bytes, in that order; neither when the file has a tone curve
/// of its own.
pub fn variations(file: &CameraProfile, entry: &Entry) -> Vec<CameraProfile> {
    let Some(standard) = standard(file) else {
        return Vec::new();
    };
    let mut color = standard.clone();
    color.name = format!("{} {COLOR}", file.name);
    color.enhanced = Some(color_look(file.name.clone(), uuid(COLOR, entry)));

    if standard.validate().is_err() || color.validate().is_err() {
        return Vec::new();
    }
    vec![standard, color]
}

fn color_look(base_name: String, uuid: String) -> Enhanced {
    Enhanced {
        camera_look: None,
        uuid,
        base_name,
        highlights: 0.,
        shadows: 0.,
        clarity: 0.,
        contrast: 0.,
        blacks: 0.,
        monochrome: false,
        amount: Some(AmountRange {
            table_min: 0.,
            table_max: 2.,
        }),
        table: Some(open::hsv_table(
            COLOR_SATURATION,
            COLOR_BANDS,
            COLOR_HIGHLIGHT_ROLLOFF,
            COLOR_SHADOW_ROLLOFF,
        )),
        rgb: None,
        settings: Default::default(),
        channels: None,
        curve: Box::new(CurveLut::new(&ToneCurve {
            points: COLOR_CURVE.to_vec(),
            ..Default::default()
        })),
    }
}

/// What Download & Apply and Apply use for `file`: its Color, as RAWmakase's own
/// default is a Color look, else the file itself when it already has a tone curve.
pub fn preferred(file: CameraProfile, entry: &Entry) -> CameraProfile {
    variations(&file, entry)
        .into_iter()
        .find(|p| p.name == format!("{} {COLOR}", file.name))
        .unwrap_or(file)
}

/// The file with the DNG default tone curve: a camera profile, not a look, so it
/// renders exactly as the file would with that curve (a look's table would clip
/// colours above white before Vibrance, which a camera profile's doesn't).
fn standard(file: &CameraProfile) -> Option<CameraProfile> {
    if file.enhanced.is_some() || has_own_curve(file) {
        return None;
    }
    let mut p = file.clone();
    p.name = format!("{} {STANDARD}", file.name);
    p.tone = super::default_tone();
    Some(p)
}

/// Whether `file` has a tone curve of its own rather than a straight line, so no
/// Standard or Color is built over it.
pub fn has_own_curve(file: &CameraProfile) -> bool {
    !is_linear(&file.tone)
}

/// Whether every point of a profile tone curve lies on the identity.
fn is_linear(tone: &[[f32; 2]]) -> bool {
    tone.len() >= 2 && tone.iter().all(|[x, y]| (x - y).abs() <= 1e-6)
}

fn uuid(kind: &str, entry: &Entry) -> String {
    use md5::Digest;
    let mut h = md5::Md5::new();
    for part in [UUID_SCHEME, kind, entry.profile.sha256.as_str()] {
        h.update(part.as_bytes());
        h.update([0]);
    }
    h.finalize().iter().map(|b| format!("{b:02X}")).collect()
}

/// `file`, the catalogue profile `entry`'s exact file, and its [`variations`], each
/// with where the Profile menu lists it: in a submenu of its own named after the
/// profile and its source ("NIKON Z F (RawTherapee)"), beside RAWmakase's own groups
/// rather than under one for all community profiles, as Color, Standard and Flat
/// there, and elsewhere (the closed menu, Favorites) under a title that names the
/// profile and source too. A file with a curve of its own has no variations and is
/// listed at the top level by that title alone.
pub(super) fn listed(file: &CameraProfile, entry: &Entry) -> Vec<(CameraProfile, MenuEntry)> {
    let named = format!("{} ({})", file.name, entry.source.name);
    let variations = variations(file, entry);
    if variations.is_empty() {
        let top = MenuEntry {
            group: None,
            section: None,
            title: named,
            short: None,
            rank: 0,
        };
        return vec![(file.clone(), top)];
    }
    let at = |kind: &str, rank: u8| MenuEntry {
        group: Some(named.clone()),
        section: None,
        title: format!("{} {kind} ({})", file.name, entry.source.name),
        short: Some(kind.into()),
        rank,
    };
    // Ranked with the one Apply uses first and the raw material last.
    let mut listed = vec![(file.clone(), at(FLAT, 2))];
    for (p, (kind, rank)) in variations.into_iter().zip([(STANDARD, 1), (COLOR, 0)]) {
        listed.push((p, at(kind, rank)));
    }
    listed
}

/// Why a profile file under a [`reserved`] name is refused and left unlisted.
pub const RESERVED: &str =
    "its name is a community profile's Standard or Color, which RAWmakase builds itself";

/// Whether `name` is a variation's name for some shipped catalogue profile, which
/// no imported profile may take.
pub fn reserved(name: &str) -> bool {
    reserved_in(super::catalogue::catalogue(), name)
}

/// [`reserved`] for the profiles of `catalogue`.
pub(super) fn reserved_in(catalogue: &super::catalogue::Catalogue, name: &str) -> bool {
    catalogue
        .entries()
        .iter()
        .any(|e| variation_names(&e.profile.name).any(|n| n == name))
}

/// The names the variations of a profile named `name` take.
pub(super) fn variation_names(name: &str) -> impl Iterator<Item = String> + '_ {
    [STANDARD, COLOR]
        .into_iter()
        .map(move |kind| format!("{name} {kind}"))
}
