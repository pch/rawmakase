//! Adobe lens profiles (LCP) as a photo uses them. Users import them explicitly;
//! they are copied into `lens-profiles` under the data directory and never read
//! from an Adobe installation. The imported profiles that fit a photo's camera are
//! its choices for "Enable Profile Corrections" (`optics::lcp::PhotoProfiles`); the
//! one that fits its lens best is the automatic choice. The profiles' data and the
//! correction model are in `optics::lcp`; matching them to a photo is here.
use crate::camera_data::Metadata;
use crate::optics::lcp::{
    Candidate, Chromatic, Entry, Identity, ImportedProfile, PhotoProfiles, RadialModel, parse,
};
use crate::optics::{LensCorrection, Radial};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};

impl Identity {
    /// Whether the entry describes any correction this reader applies for `m`,
    /// counting distortion it leaves to the camera's own data when the photo has it.
    fn has_model(&self, m: &Metadata) -> bool {
        self.distortion
            || self.vignette
            || self.chromatic
            || (self.prefer_metadata_distortion && camera_distortion(m).is_some())
    }
}

/// The distortion the camera stores, which a profile with PreferMetadataDistort keeps:
/// from its fuller data where the file has some (Sony's, of which Lightroom otherwise
/// applies only the lateral CA).
fn camera_distortion(m: &Metadata) -> Option<&crate::optics::Radial> {
    camera_lens(m)?.distortion.as_ref()
}
/// The centre of the camera's own correction, which its distortion is measured from.
fn camera_centre(m: &Metadata) -> [f32; 2] {
    camera_lens(m).map_or(LensCorrection::image_centre(), |l| l.centre)
}
fn camera_lens(m: &Metadata) -> Option<&LensCorrection> {
    (m.lens_stand_in.as_ref().or(m.lens.as_ref())).filter(|l| l.distortion.is_some())
}
/// The camera's fuller data ([`Metadata::lens_stand_in`], Sony's tables) as it renders
/// in place of the Adobe profile Lightroom would use, when `rendered` is that data and
/// the file's own correction has no distortion (Sony's bodies with interchangeable
/// lenses, and the RX1 series): its distortion continued past the corner, as
/// [`correction_from`] continues it for a profile with PreferMetadataDistort, which
/// keeps this same table. The renderer frames it as it frames that profile
/// ([`LensCorrection::profile_fill_scale`]), so a photo frames alike with and without
/// the profile imported. `None` for any other correction: where the file's own
/// correction carries the distortion (Sony's compacts), the table renders with its own
/// framing, which is the camera's.
pub fn stand_in_as_profile(m: &Metadata, rendered: &LensCorrection) -> Option<LensCorrection> {
    let stand_in = m.lens_stand_in.as_ref().filter(|s| *s == rendered)?;
    if m.lens.as_ref().is_some_and(|l| l.distortion.is_some()) {
        return None;
    }
    let table = stand_in.distortion.as_ref()?;
    let size = [m.width as f32, m.height as f32];
    let end = stand_in.reach(size) * LensCorrection::ADOBE_MAX_FILL;
    Some(LensCorrection {
        distortion: Some(extend_builtin(table, end)),
        ..stand_in.clone()
    })
}

fn key(s: &str) -> String {
    s.to_ascii_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
/// Canon RAWs can spell the mount "EF 24-105mm" or "EF-S 18-55mm" where an LCP
/// says "EF24-105mm" or "EF-S18-55mm": the Canon decoder puts a space after the
/// mount of a maker-note lens name. Only join the mount to a following focal
/// length: keep the rest of the name, including lens-version suffixes, distinct.
fn lens_key(s: &str) -> String {
    let mut name = key(s);
    for mount in ["ef ", "ef-s ", "ef-m "] {
        if name
            .strip_prefix(mount)
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        {
            name.remove(mount.len() - 1);
            break;
        }
    }
    name
}
/// Whether an entry describes the photo's lens: it names the lens the file records,
/// or, for a file recording no lens at all, it carries the maker's lens ID. Nikon
/// bodies that write no lens model (the D600 among them) leave `stCamera:LensID`
/// and the maker note's `LensIDNumber` as the only identity, and they are the same
/// number.
fn lens_matches(e: &Identity, m: &Metadata) -> bool {
    let lens = lens_key(&m.lens_model);
    if !lens.is_empty() {
        return e.lens.iter().any(|l| lens_key(l) == lens);
    }
    lens_id_matches(e, m)
}
/// Whether an entry matches the photo's lens by the maker's lens ID alone, for a
/// file that records no lens name. Adobe's files hold the maker's own numbering
/// there, so another maker's profile never stands in for this camera's ID.
fn lens_id_matches(e: &Identity, m: &Metadata) -> bool {
    m.lens_model.is_empty()
        && m.lens_id != 0
        && e.lens_id == Some(m.lens_id)
        && maker(&e.make) == maker(&m.make)
        && lens_info_agrees(e, m)
}
/// Whether the entry's lens has the photo's focal range and maximum apertures, where
/// both say them: Nikon's lens IDs are not unique, and the lenses sharing one (an
/// 18-55mm f/3.5-5.6, a 17-35mm F4, a 50mm f/1.8) differ there. Adobe writes them to
/// a tenth, as the maker note gives them.
fn lens_info_agrees(e: &Identity, m: &Metadata) -> bool {
    match (e.lens_info, m.lens_info) {
        (Some(a), Some(b)) => a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.05),
        _ => true,
    }
}
/// A lens one profile file describes under one lens ID: its lens names (`lens_key`
/// of `stCamera:Lens` and AlternateLensNames, as one) and the display names its
/// entries give it (`Entry::name`, spacing and case aside; empty ones left out).
#[derive(Clone)]
struct FileLens {
    lens: String,
    display: HashSet<String>,
}
/// How many lenses these are: one file's lenses are as many as their lens names,
/// and two files' lenses of one lens name are one lens when they share a display
/// name.
fn lens_count(lenses: &[FileLens]) -> usize {
    let mut merged: Vec<FileLens> = Vec::new();
    for lens in lenses {
        let (same, other): (Vec<_>, Vec<_>) = merged
            .into_iter()
            .partition(|l| l.lens == lens.lens && !l.display.is_disjoint(&lens.display));
        let lens = same.into_iter().fold(lens.clone(), |mut a, b| {
            a.display.extend(b.display);
            a
        });
        merged = other;
        merged.push(lens);
    }
    merged.len()
}
/// The maker's first word, so Adobe's "NIKON CORPORATION" is the "Nikon" a camera
/// records: lens IDs only compare within one maker. Ricoh makes Pentax cameras and
/// profiles their lenses as "RICOH IMAGING COMPANY, LTD.", with Pentax's numbering.
fn maker(s: &str) -> String {
    match key(s).split(' ').next().unwrap_or("") {
        "ricoh" => "pentax".to_string(),
        first => first.to_string(),
    }
}
/// The photo's crop factor, when its 35mm-equivalent focal length is recorded.
fn crop_factor(m: &Metadata) -> Option<f32> {
    (m.focal > 0. && m.focal_35mm > 0.).then_some(m.focal_35mm / m.focal)
}
/// How well the profile fits the photo's camera: 0 made on the same make, 1 on a
/// make sharing a lens mount, 2 on any other; None when the profile was made on a
/// smaller sensor and does not cover the photo. Adobe profiles
/// third-party lenses on one body per mount (a Sigma L-mount lens on a Sigma fp),
/// and Lightroom applies them to other makes too.
fn make_rank(e: &Identity, m: &Metadata) -> Option<u8> {
    const MOUNTS: [&[&str]; 2] = [
        &["sigma", "panasonic", "leica"],
        &["olympus", "om digital", "panasonic"],
    ];
    let (profile, camera) = (key(&e.make), key(&m.make));
    // Same make or not, a profile made on a smaller sensor does not cover this one
    // (a Micro Four Thirds profile on a full-frame Lumix).
    if crop_factor(m).is_some_and(|c| e.sensor_factor > c * 1.1) {
        return None;
    }
    if profile.is_empty() || profile == camera || camera.contains(&profile) {
        return Some(0);
    }
    Some(
        if MOUNTS.iter().any(|makes| {
            makes.iter().any(|k| profile.contains(k)) && makes.iter().any(|k| camera.contains(k))
        }) {
            1
        } else {
            2
        },
    )
}

/// How [`interpolate`] selects a focus-distance slice among calibration entries.
#[derive(Clone, Copy, Debug)]
enum FocusQuery {
    /// Nearest calibrated focus distance (largest finite `1 / distance`).
    Near,
    /// A specific distance in metres (`f32::INFINITY` selects infinity / farthest).
    Metres(f32),
}

/// Focus distance Camera Raw 19.0 assumes for `PerspectiveModel` (optical centre,
/// distortion, lateral CA) when a photo records none, and the middle candidate in
/// its three-point missing-distance vignetting rule.
const DEFAULT_FOCUS_METRES: f32 = 3.;

/// Parameters interpolated in focal length, focus distance (`FocusQuery`) and,
/// for vignetting, APEX aperture.
fn interpolate<T: Copy>(
    entries: &[&Entry],
    focal: f32,
    aperture: Option<f32>,
    distance: FocusQuery,
    get: impl Fn(&Entry) -> Option<T>,
    mix: impl Fn(T, T, f32) -> T,
) -> Option<(T, f32)> {
    let with: Vec<&&Entry> = entries.iter().filter(|e| get(e).is_some()).collect();
    let mut focals: Vec<f32> = with.iter().map(|e| e.focal).collect();
    focals.sort_by(f32::total_cmp);
    focals.dedup();
    let lo = focals
        .iter()
        .rev()
        .find(|f| **f <= focal)
        .or(focals.first())?;
    let hi = focals.iter().find(|f| **f >= focal).or(focals.last())?;
    let inv = |d: Option<f32>| {
        d.filter(|d| d.is_finite() && *d > 0.)
            .map(|d| 1. / d)
            .filter(|v| v.is_finite())
            .unwrap_or(0.)
    };
    let want = match distance {
        FocusQuery::Near => f32::INFINITY,
        FocusQuery::Metres(d) if d.is_finite() && d > 0. => 1. / d,
        FocusQuery::Metres(_) => 0.,
    };
    let at_focal = |f: f32| -> Option<(T, f32)> {
        let here: Vec<&&&Entry> = with.iter().filter(|e| e.focal == f).collect();
        // Blend the two entries around the requested focus distance in 1/distance,
        // which is 0 at infinity; requests past either end clamp to the nearest entry.
        let mut keys: Vec<f32> = here.iter().map(|e| inv(e.distance)).collect();
        keys.sort_by(f32::total_cmp);
        keys.dedup();
        let (k0, k1) = (
            *keys.iter().rev().find(|k| **k <= want).or(keys.first())?,
            *keys.iter().find(|k| **k >= want).or(keys.last())?,
        );
        let at_distance = |k: f32| {
            let mut here: Vec<&&&Entry> = here
                .iter()
                .filter(|e| inv(e.distance) == k)
                .copied()
                .collect();
            match aperture {
                Some(av) if here.iter().any(|e| e.aperture.is_some()) => {
                    here.sort_by(|a, b| {
                        a.aperture
                            .unwrap_or(0.)
                            .total_cmp(&b.aperture.unwrap_or(0.))
                    });
                    let below = here
                        .iter()
                        .rev()
                        .find(|e| e.aperture.unwrap_or(0.) <= av)
                        .or(here.first())?;
                    let above = here
                        .iter()
                        .find(|e| e.aperture.unwrap_or(0.) >= av)
                        .or(here.last())?;
                    let (a0, a1) = (below.aperture.unwrap_or(av), above.aperture.unwrap_or(av));
                    let t = if a1 > a0 { (av - a0) / (a1 - a0) } else { 0. };
                    Some((mix(get(below)?, get(above)?, t), below.focal))
                }
                _ => here.first().and_then(|e| get(e).map(|v| (v, e.focal))),
            }
        };
        let t = if k1 > k0 { (want - k0) / (k1 - k0) } else { 0. };
        let (a, _) = at_distance(k0)?;
        let (b, _) = at_distance(k1)?;
        Some((mix(a, b, t), f))
    };
    let (a, _) = at_focal(*lo)?;
    let (b, _) = at_focal(*hi)?;
    let t = if hi > lo {
        (focal - lo) / (hi - lo)
    } else {
        0.
    };
    Some((mix(a, b, t), focal))
}
fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Which of a profile's entries describe the photo's lens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LensEntries {
    /// Only entries naming the photo's lens, as automatic matching uses.
    ThisLens,
    /// Every entry: a profile the user chose for another lens (an adapted or manual
    /// lens), as Lightroom's Custom setup allows.
    Any,
}

/// Extends a camera's distortion table past its outermost knot along its final
/// tangent out to `end`, as far as the values stay in [`Radial::VALUES`], so an
/// imported profile with `PreferMetadataDistort` that zooms out past the corner
/// follows the table's slope there instead of holding its corner value flat.
fn extend_builtin(table: &Radial, end: f32) -> Radial {
    let mut c = table.clone();
    if !c.valid() || c.knots.len() >= Radial::MAX_KNOTS || !end.is_finite() {
        return c;
    }
    let n = c.knots.len();
    let (k0, k1) = (c.knots[n - 2], c.knots[n - 1]);
    let (v0, v1) = (c.values[n - 2], c.values[n - 1]);
    if k1 >= end {
        return c;
    }
    let slope = (v1 - v0) / (k1 - k0);
    if !slope.is_finite() || slope == 0. {
        return c;
    }
    let bound = if slope < 0. {
        *Radial::VALUES.start()
    } else {
        *Radial::VALUES.end()
    };
    let at_bound = k1 + (bound - v1) / slope;
    let r_end = end.min(at_bound);
    if r_end <= k1 || !r_end.is_finite() {
        return c;
    }
    let v_end = if r_end == at_bound {
        bound
    } else {
        (v1 + slope * (r_end - k1)).clamp(*Radial::VALUES.start(), *Radial::VALUES.end())
    };
    c.knots.push(r_end);
    c.values.push(v_end);
    c
}

/// The correction for a photo from matching profile entries.
#[cfg(test)]
pub fn correction(entries: &[Entry], m: &Metadata) -> Option<LensCorrection> {
    correction_from(entries, m, LensEntries::ThisLens)
}
fn correction_from(entries: &[Entry], m: &Metadata, which: LensEntries) -> Option<LensCorrection> {
    // Matched by their identities, as the profile was listed for the photo.
    let rank = |e: &Entry| make_rank(&e.identity(), m);
    let mut found: Vec<&Entry> = entries
        .iter()
        .filter(|e| {
            let identity = e.identity();
            identity.has_model(m) && (which == LensEntries::Any || lens_matches(&identity, m))
        })
        .collect();
    match (found.iter().filter_map(|e| rank(e)).min(), which) {
        (Some(best), _) => found.retain(|e| rank(e) == Some(best)),
        (None, LensEntries::ThisLens) => return None,
        (None, LensEntries::Any) => {}
    }
    if found.iter().any(|e| e.raw) {
        found.retain(|e| e.raw);
    }
    let first = *found.first()?;
    let focal = if m.focal > 0. { m.focal } else { first.focal };
    let av = (m.aperture > 0.).then(|| 2. * m.aperture.log2());
    // Convert our radius (1 = the decoded image's half diagonal) to the model's, whose
    // unit is a fraction of the photo's long edge, the camera's default crop.
    let cropped = m.crop_width > 0 && m.crop_height > 0;
    let (w, h) = if cropped {
        (m.crop_width as f32, m.crop_height as f32)
    } else {
        (m.width as f32, m.height as f32)
    };
    let long = w.max(h);
    let size = [m.width as f32, m.height as f32];
    let half = size[0].hypot(size[1]) * 0.5;
    let known_distance = (m.focus_distance > 0.).then_some(m.focus_distance);
    let perspective_focus = FocusQuery::Metres(known_distance.unwrap_or(DEFAULT_FOCUS_METRES));
    // The profile's optical centre is a fraction of the photo; ours of the decoded
    // image. Distortion the camera keeps (PreferMetadataDistort) brings its own.
    let builtin = camera_distortion(m).filter(|_| first.prefer_metadata_distortion);
    let centre = match builtin {
        Some(_) => camera_centre(m),
        None => interpolate(
            &found,
            focal,
            None,
            perspective_focus,
            |e| e.centre,
            |a, b, t| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t),
        )
        .map_or(LensCorrection::image_centre(), |(c, _)| {
            let (left, top) = if cropped {
                (m.crop_left as f32, m.crop_top as f32)
            } else {
                (0., 0.)
            };
            [(left + c[0] * w) / size[0], (top + c[1] * h) / size[1]]
        }),
    };
    // Convert our half-diagonal radius to a calibration entry's model radius.
    // Use the calibration entry's focal length for missing FocalLengthX, including
    // at clamped endpoints, never the requested photo focal length.
    let entry_scale = |e: &Entry, focal_x: Option<f32>| {
        let format = crop_factor(m)
            .map(|c| c / e.sensor_factor)
            .filter(|r| (r.ln()).abs() > 1.1f32.ln())
            .unwrap_or(1.);
        let fx = (focal_x.unwrap_or(e.focal * e.sensor_factor / 36.) * format).max(1e-3);
        half / (fx * long)
    };
    // Put every polynomial in our half-diagonal coordinate before interpolating.
    // Raw coefficients from different focal normalizations are not comparable:
    // k_n * (r * scale)^(2n) becomes (k_n * scale^(2n)) * r^(2n).
    let normalized = |e: &Entry, model: RadialModel| {
        let scale2 = entry_scale(e, model.focal_x).powi(2);
        [
            model.params[0] * scale2,
            model.params[1] * scale2 * scale2,
            model.params[2] * scale2 * scale2 * scale2,
        ]
    };
    let reach = crate::optics::reach(centre, size);
    let knot = |i: usize| i as f32 / 32. * reach;
    let poly = |k: [f32; 3], r: f32| {
        let r2 = r * r;
        1. + k[0] * r2 + k[1] * r2 * r2 + k[2] * r2 * r2 * r2
    };
    // Out to the farthest corner, the radius vignetting is read at.
    let curve = |f: &dyn Fn(f32) -> f32| Radial {
        knots: (0..=32).map(knot).collect(),
        values: (0..=32).map(|i| f(knot(i))).collect(),
    };
    // Distortion and lateral CA are read at the output radius times the fill, which
    // zooms an imported profile out up to [`LensCorrection::ADOBE_MAX_FILL`]: past the
    // corner they follow the polynomial, as far as it stays a valid table value, and
    // hold their last value beyond. A polynomial that leaves that range there has
    // usually folded back before it, where the fill stops
    // ([`LensCorrection::fill_scale`]).
    let past = (32. * LensCorrection::ADOBE_MAX_FILL).ceil() as usize;
    let extended = |f: &dyn Fn(f32) -> f32| {
        let mut c = curve(f);
        for r in (33..=past).map(knot) {
            let v = f(r);
            if !Radial::VALUES.contains(&v) {
                break;
            }
            c.knots.push(r);
            c.values.push(v);
        }
        c
    };
    let distortion = match builtin {
        Some(builtin) => Some(extend_builtin(
            builtin,
            reach * LensCorrection::ADOBE_MAX_FILL,
        )),
        None => interpolate(
            &found,
            focal,
            None,
            perspective_focus,
            |e| e.distortion.map(|p| normalized(e, p)),
            mix3,
        )
        .map(|(k, _)| extended(&|r| poly(k, r))),
    };
    // Sample each entry's attenuation on the common half-diagonal knots before
    // interpolating so polynomial and piecewise entries blend seamlessly. When a
    // photo records no focus distance, Camera Raw 19.0 evaluates {near, 3 m,
    // infinity} at each entry's nominal focal scale and selects the whole curve
    // with the largest corner attenuation (weakest corner brightening) to avoid
    // over-brightening corners on lenses whose vignetting varies with focus.
    let corner_score = |focus: FocusQuery| -> Option<f32> {
        interpolate(
            &found,
            focal,
            av,
            focus,
            |e| {
                let v = e.vignette.as_ref()?;
                Some(v.eval(reach * entry_scale(e, None)))
            },
            |a, b, t| a + (b - a) * t,
        )
        .map(|(atten, _)| atten)
    };
    let vignette_focus = match known_distance {
        Some(d) => FocusQuery::Metres(d),
        None => [
            FocusQuery::Near,
            FocusQuery::Metres(DEFAULT_FOCUS_METRES),
            FocusQuery::Metres(f32::INFINITY),
        ]
        .into_iter()
        .filter_map(|q| {
            corner_score(q)
                .filter(|a| a.is_finite())
                .map(|atten| (q, atten))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(FocusQuery::Metres(f32::INFINITY), |(q, _)| q),
    };
    let vignetting = interpolate(
        &found,
        focal,
        av,
        vignette_focus,
        |e| {
            let v = e.vignette.as_ref()?;
            let scale = entry_scale(e, v.focal_x);
            Some(std::array::from_fn::<f32, 33, _>(|i| {
                v.eval(knot(i) * scale)
            }))
        },
        |a, b, t| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t),
    )
    .map(|(atten, _)| Radial {
        knots: (0..=32).map(knot).collect(),
        values: atten.into_iter().map(|a| 1. / a.max(0.2)).collect(),
    });
    let chroma = |get: fn(&Entry) -> Option<Chromatic>| {
        interpolate(
            &found,
            focal,
            None,
            perspective_focus,
            |e| get(e).map(|(s, p)| (s, normalized(e, p))),
            |a, b, t| (a.0 + (b.0 - a.0) * t, mix3(a.1, b.1, t)),
        )
        .map(|((s, k), _)| extended(&|r| s * poly(k, r)))
    };
    let chromatic = chroma(|e| e.red)
        .zip(chroma(|e| e.blue))
        .map(|(r, b)| [r, b]);
    let c = LensCorrection {
        source: format!("{}: {}", LensCorrection::ADOBE_PROFILE, first.name),
        default_on: false,
        vignetting,
        vignetting_measured: false,
        distortion,
        chromatic,
        chromatic_at_source: false,
        gain_map: None,
        centre,
    };
    (!c.is_empty() && c.validate()).then_some(c)
}

/// The imported lens profiles kept in a set of folders, read once and again
/// when a profile file changes: what opening a photo looks its lens up in. A
/// clone shares the folders and what was read from them, so the profiles are
/// read once for every thread that opens photos.
#[derive(Clone, Debug)]
pub struct Profiles(Arc<ProfilesIn>);
#[derive(Debug)]
struct ProfilesIn {
    dirs: Vec<PathBuf>,
    index: Option<index::IndexAt>,
    cache: LibraryCache,
    /// When `Some`, [`Profiles::current`] returns this immutable in-memory
    /// snapshot without touching the file system.
    fixed: Option<Arc<Library>>,
}
impl Profiles {
    /// The profiles in `dirs`, searched in order.
    pub fn in_dirs(dirs: Vec<PathBuf>) -> Self {
        Self(Arc::new(ProfilesIn {
            dirs,
            index: None,
            cache: LibraryCache::new(),
            fixed: None,
        }))
    }
    /// An immutable handle backed solely by `library`; [`Self::current`] never
    /// reads or stats the file system.
    pub fn fixed(library: Arc<Library>) -> Self {
        Self(Arc::new(ProfilesIn {
            dirs: Vec::new(),
            index: None,
            cache: LibraryCache::new(),
            fixed: Some(library),
        }))
    }
    /// Captures the current profiles into an immutable, fully materialized
    /// in-memory snapshot detached from disk.
    pub fn snapshot(&self) -> Self {
        Self::fixed(Arc::new(self.current().materialize()))
    }
    /// These profiles, their identities kept between runs in the index file
    /// at `path` (in a cache folder), which `build` alone reads: what this
    /// build's parser makes of the files. Without one, every profile file is
    /// parsed each time the library is first read.
    pub fn indexed_at(self, path: PathBuf, build: &str) -> Self {
        Self(Arc::new(ProfilesIn {
            dirs: self.0.dirs.clone(),
            index: Some(index::IndexAt {
                path,
                build: build.to_string(),
            }),
            cache: LibraryCache::new(),
            fixed: self.0.fixed.clone(),
        }))
    }
    /// The profiles in the `lens-profiles` folder of each data folder, where
    /// RAWmakase imports them.
    pub fn in_data_dirs(data_dirs: &[PathBuf]) -> Self {
        Self::in_dirs(data_dirs.iter().map(|d| d.join("lens-profiles")).collect())
    }
    /// No imported profiles at all.
    pub fn none() -> Self {
        Self::fixed(Arc::new(Library::default()))
    }
    /// The folders searched, in order.
    pub fn dirs(&self) -> &[PathBuf] {
        &self.0.dirs
    }
    /// The index file the profiles' identities are kept in, if any.
    pub fn index(&self) -> Option<&Path> {
        self.0.index.as_ref().map(|i| i.path.as_path())
    }
    /// The folder imports write to: the first, if there is one.
    pub fn destination(&self) -> Option<&Path> {
        self.0.dirs.first().map(PathBuf::as_path)
    }
    /// The profiles as the files are now, or the fixed snapshot when created
    /// with [`Self::fixed`] / [`Self::snapshot`].
    pub fn current(&self) -> Arc<Library> {
        if let Some(fixed) = &self.0.fixed {
            return Arc::clone(fixed);
        }
        self.0.cache.current(&self.0.dirs, self.0.index.as_ref())
    }
    /// Forces the next [`Self::current`] call to scan every profile file rather
    /// than trusting cached folder modification times.
    pub fn invalidate(&self) {
        self.0.cache.invalidate();
    }
}
impl Default for Profiles {
    /// [`Profiles::none`].
    fn default() -> Self {
        Self::none()
    }
}

/// Every imported lens profile, read once and again when the folders change.
#[derive(Debug, Default)]
pub struct Library {
    profiles: Vec<Arc<ImportedProfile>>,
}
impl Library {
    /// Profiles from LCP texts, by file name; files that do not parse are skipped.
    pub fn from_texts<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        let mut profiles: Vec<Arc<ImportedProfile>> = Vec::new();
        for (filename, text) in files {
            if profiles
                .iter()
                .any(|p| p.filename.eq_ignore_ascii_case(filename))
            {
                continue;
            }
            if let Ok(entries) = parse(text) {
                profiles.push(Arc::new(ImportedProfile::new(
                    filename.to_string(),
                    entries,
                )));
            }
        }
        Self { profiles }
    }
    /// Materializes every profile's entries in memory so the resulting library
    /// never reads disk lazily during photo opening or rendering.
    pub fn materialize(&self) -> Self {
        let profiles = self
            .profiles
            .iter()
            .filter_map(|p| p.materialize().map(Arc::new))
            .collect();
        Self { profiles }
    }
    /// Deterministic SHA-256 content digest of this library's materialized
    /// profiles and correction entries.
    pub fn content_digest(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"rawmakase-lcp-library-v1\0");
        let mut sorted: Vec<&Arc<ImportedProfile>> = self.profiles.iter().collect();
        sorted.sort_by(|a, b| a.filename.cmp(&b.filename));
        for p in sorted {
            h.update((p.filename.len() as u64).to_le_bytes());
            h.update(p.filename.as_bytes());
            h.update((p.name.len() as u64).to_le_bytes());
            h.update(p.name.as_bytes());
            if let Some(entries) = p.entries() {
                h.update((entries.len() as u64).to_le_bytes());
                for entry in entries {
                    let repr = format!("{entry:?}");
                    h.update((repr.len() as u64).to_le_bytes());
                    h.update(repr.as_bytes());
                }
            } else {
                h.update(0u64.to_le_bytes());
            }
        }
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
    /// The profiles in the files `stamp` lists, by their identities (from
    /// the index at `at` where it has them), with their entries read when a
    /// photo uses one.
    fn load(stamp: &Stamp, at: Option<&index::IndexAt>) -> Self {
        let mut profiles: Vec<Arc<ImportedProfile>> = Vec::new();
        let dirs: Vec<PathBuf> = stamp.dirs.iter().map(|(d, _)| d.clone()).collect();
        let found = index::identities_of(&dirs, &stamp.files, at);
        for (file, identities) in stamp.files.iter().zip(found) {
            let (Some(name), Some(identities)) = (file.path.file_name(), identities) else {
                continue;
            };
            let name = name.to_string_lossy();
            if profiles
                .iter()
                .any(|p| p.filename.eq_ignore_ascii_case(&name))
            {
                continue;
            }
            profiles.push(Arc::new(ImportedProfile::indexed(
                name.into_owned(),
                identities,
                file.path.clone(),
            )));
        }
        Self { profiles }
    }
    /// The lens IDs that cannot say which lens a photo used, because the profiles
    /// carrying them describe more than one lens. Adobe's files hold the maker's own
    /// numbering, and it is not unique: Nikon's 165 is the 105mm f/1.4E, the 35mm
    /// f/1.8G and the 28-300mm f/3.5-5.6 alike, and a photo leaves no way to tell
    /// them apart. Lenses are told apart by their names, as Adobe's files give them
    /// (`stCamera:Lens`); RAW and non-RAW files of one lens name the same lens, so
    /// they stay usable. Those names can be generic ("18.0-200.0 mm f/3.5-5.6") and
    /// two generations' alike (Nikon's 139, the 18-200mm VR and VR II), so two files'
    /// lenses of one name are one lens only when they also share a display name;
    /// within one file they are one lens whatever its entries' display names, which
    /// Adobe spells two ways ("58mm" and "58.0mm"). Lenses whose focal range and
    /// apertures differ from the photo's (`lens_info_agrees`) don't count: they
    /// aren't the photo's lens.
    fn shared_lens_ids(&self, m: &Metadata) -> HashSet<u32> {
        let mut lenses: HashMap<u32, Vec<FileLens>> = HashMap::new();
        for p in &self.profiles {
            let mut file: HashMap<(u32, String), HashSet<String>> = HashMap::new();
            for e in &p.identities {
                let Some(id) = e.lens_id else { continue };
                if maker(&e.make) != maker(&m.make) || !lens_info_agrees(e, m) {
                    continue;
                }
                let lens = e
                    .lens
                    .iter()
                    .map(|l| lens_key(l))
                    .collect::<Vec<_>>()
                    .join("|");
                let display = file.entry((id, lens)).or_default();
                let name = e.name.split_whitespace().collect::<String>().to_lowercase();
                if !name.is_empty() {
                    display.insert(name);
                }
            }
            for ((id, lens), display) in file {
                lenses
                    .entry(id)
                    .or_default()
                    .push(FileLens { lens, display });
            }
        }
        lenses
            .into_iter()
            .filter(|(_, lenses)| lens_count(lenses) > 1)
            .map(|(id, _)| id)
            .collect()
    }
    /// The profiles a photo can use, Lightroom's Profile menus for its camera: those
    /// with an entry covering its sensor, raw profiles in place of non-raw ones for
    /// the same lens.
    pub fn for_photo(&self, m: &Metadata) -> PhotoProfiles {
        // An entry that matches only by the maker's lens ID identifies the lens when
        // that ID picks out one lens among the profiles this maker's files describe.
        let shared = self.shared_lens_ids(m);
        let identifies = |e: &Identity| {
            lens_matches(e, m) && !(shared.contains(&m.lens_id) && lens_id_matches(e, m))
        };
        let fits: Vec<&Arc<ImportedProfile>> = self
            .profiles
            .iter()
            .filter(|p| {
                p.usable()
                    .any(|e| e.has_model(m) && make_rank(e, m).is_some())
            })
            .collect();
        // Collected once: with Adobe's whole library imported, over a thousand
        // profiles can fit one camera, and comparing each pair took seconds.
        let raw_lenses: HashSet<String> = fits
            .iter()
            .filter(|q| q.has_raw())
            .flat_map(|q| q.identities.iter().flat_map(|e| &e.lens))
            .map(|l| lens_key(l))
            .collect();
        let shadowed = |p: &ImportedProfile| {
            !p.has_raw()
                && p.identities
                    .iter()
                    .flat_map(|e| &e.lens)
                    .any(|k| raw_lenses.contains(&lens_key(k)))
        };
        let candidates: Vec<Candidate> = fits
            .iter()
            .filter(|p| !shadowed(p))
            .map(|p| Candidate {
                profile: Arc::clone(p),
                lens_rank: p
                    .usable()
                    // Entries of this lens without a correction model don't make it
                    // a profile of this lens.
                    .filter(|e| e.has_model(m) && identifies(e))
                    .filter_map(|e| make_rank(e, m))
                    .min(),
                correction: OnceLock::new(),
            })
            .collect();
        // Lightroom's menus list makes, models and profiles alphabetically; sorted
        // once here, not on every frame the panel is drawn.
        let mut menu: Vec<usize> = (0..candidates.len()).collect();
        menu.sort_by(|&a, &b| {
            let (a, b) = (&candidates[a].profile, &candidates[b].profile);
            (&a.lens_make, &a.lens_model, &a.name, &a.filename).cmp(&(
                &b.lens_make,
                &b.lens_model,
                &b.name,
                &b.filename,
            ))
        });
        PhotoProfiles {
            candidates: candidates.into(),
            menu: menu.into(),
        }
    }
}

/// What the library was read from: each folder and every LCP file in it, with
/// modification times and sizes, so a file replaced in place is read again.
#[derive(Clone, Debug, Default, PartialEq)]
struct Stamp {
    dirs: Vec<(PathBuf, Option<SystemTime>)>,
    /// The folders' LCP files, folder by folder, each folder's by path.
    files: Vec<FileStamp>,
}
/// One LCP file as found: the file a link names, which is what is read.
#[derive(Clone, Debug, PartialEq)]
struct FileStamp {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
}
/// When `dir` was last changed: a file created, removed or renamed in it,
/// not one written in place.
fn folder_modified(dir: &Path) -> Option<SystemTime> {
    std::fs::metadata(dir).ok().and_then(|m| m.modified().ok())
}
fn stamp(dirs: &[PathBuf]) -> Stamp {
    let mut out = Stamp::default();
    for dir in dirs {
        // Taken before the listing, so a file that lands while it is read
        // changes the folder's time after this and is seen on the next call.
        out.dirs.push((dir.clone(), folder_modified(dir)));
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut files: Vec<FileStamp> = entries
            .flatten()
            .filter(|f| {
                f.path()
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("lcp"))
            })
            .filter_map(|f| {
                // The listing's own facts, which Windows gives without opening
                // each file; a link's are its target's, which is what is read.
                let m = match f.file_type().ok()?.is_symlink() {
                    true => std::fs::metadata(f.path()).ok()?,
                    false => f.metadata().ok()?,
                };
                Some(FileStamp {
                    path: f.path(),
                    modified: m.modified().ok(),
                    len: m.len(),
                })
            })
            .collect();
        files.sort_by(|a, b| a.path.cmp(&b.path));
        out.files.extend(files);
    }
    out
}

/// The imported profiles, read again only when a profile file changes.
///
/// Every photo opened asks for them, and stamping every file takes a stat of
/// each and a sort: about 10 ms for 1,610 profiles, over half of reading a
/// photo's header for photo info. So each call checks only the folders'
/// modification times, which change when a file is created, removed or
/// renamed in them, and stamps every file again at most once per
/// [`Self::RECHECK`], for the changes that leave a folder's time as it was.
///
/// A folder's clock is coarse (Windows' ticks every ~15.6 ms, FAT's every two
/// seconds), so a file added in the tick of the folder's last change leaves
/// its time as it was. As git does with its index, a folder's time is trusted
/// only once it was [`Self::SETTLED`] older than the last full stamp; until
/// then every call stamps every file.
#[derive(Debug, Default)]
struct LibraryCache {
    cached: Mutex<CacheState>,
}
#[derive(Debug, Default)]
struct CacheState {
    entry: Option<Cached>,
    generation: u64,
}
#[derive(Debug)]
struct Cached {
    stamp: Stamp,
    library: Arc<Library>,
    /// When every file was last stamped and found as `stamp` has them.
    stamped: Instant,
    /// Whether every folder's time was [`LibraryCache::SETTLED`] older than
    /// the wall clock then, so a change since must have moved it.
    settled: bool,
    generation: u64,
}
/// Whether every folder `stamp` lists was last changed at least
/// [`LibraryCache::SETTLED`] before `wall`. A folder that is missing has no
/// time to trust, and its creation changes what is read; one dated after
/// `wall` (a clock set back) is not settled.
fn settled(stamp: &Stamp, wall: SystemTime) -> bool {
    stamp.dirs.iter().all(|(_, modified)| {
        modified.is_none_or(|m| {
            wall.duration_since(m)
                .is_ok_and(|age| age >= LibraryCache::SETTLED)
        })
    })
}
impl LibraryCache {
    /// How long a change that leaves the folders' times as they were may go
    /// unseen.
    const RECHECK: Duration = Duration::from_secs(1);
    /// How much older than a full stamp a folder's time must be to be
    /// trusted: longer than the coarsest folder clock's tick (FAT's).
    const SETTLED: Duration = Duration::from_secs(3);
    const fn new() -> Self {
        Self {
            cached: Mutex::new(CacheState {
                entry: None,
                generation: 0,
            }),
        }
    }
    /// Forces the next [`Self::current`] call to re-stamp every file, and
    /// prevents an in-flight load started earlier from marking the cache
    /// settled.
    fn invalidate(&self) {
        let mut state = self.lock();
        state.generation = state.generation.wrapping_add(1);
        if let Some(c) = state.entry.as_mut() {
            c.settled = false;
        }
    }
    /// The profiles in `dirs` as the files are now.
    fn current(&self, dirs: &[PathBuf], at: Option<&index::IndexAt>) -> Arc<Library> {
        if dirs.is_empty() {
            return Arc::new(Library::default());
        }
        self.current_at(dirs, at, Instant::now(), SystemTime::now())
    }
    /// [`Self::current`] at monotonic time `now` and wall-clock time `wall`.
    fn current_at(
        &self,
        dirs: &[PathBuf],
        at: Option<&index::IndexAt>,
        now: Instant,
        wall: SystemTime,
    ) -> Arc<Library> {
        // Stat'ed outside the lock, as a folder on a network share can be slow.
        let folders: Vec<Option<SystemTime>> = dirs.iter().map(|d| folder_modified(d)).collect();
        let generation = {
            let state = self.lock();
            if let Some(c) = state.entry.as_ref()
                && c.settled
                && now.saturating_duration_since(c.stamped) < Self::RECHECK
                && c.stamp
                    .dirs
                    .iter()
                    .map(|(_, modified)| *modified)
                    .eq(folders)
            {
                return Arc::clone(&c.library);
            }
            state.generation
        };
        let stamp = stamp(dirs);
        let settled = settled(&stamp, wall);
        {
            let mut state = self.lock();
            let current_generation = state.generation;
            if let Some(c) = state.entry.as_mut()
                && c.stamp == stamp
            {
                if current_generation == generation {
                    (c.stamped, c.settled, c.generation) = (now, settled, generation);
                }
                return Arc::clone(&c.library);
            }
        }
        // Read without the lock: a low-priority preview thread reading every profile
        // must not hold up Develop's open of a photo, which reads them itself instead.
        let library = Arc::new(Library::load(&stamp, at));
        let mut state = self.lock();
        if state.generation == generation {
            state.entry = Some(Cached {
                stamp,
                library: Arc::clone(&library),
                stamped: now,
                settled,
                generation,
            });
        } else if state
            .entry
            .as_ref()
            .is_none_or(|c| c.generation < generation)
        {
            state.entry = Some(Cached {
                stamp,
                library: Arc::clone(&library),
                stamped: now,
                settled: false,
                generation,
            });
        }
        library
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, CacheState> {
        self.cached.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Candidate {
    /// The profile's correction for `m`, the photo it was listed for.
    pub fn correction(&self, m: &Metadata) -> Option<&LensCorrection> {
        self.correction
            .get_or_init(|| {
                let which = if self.lens_rank.is_some() {
                    LensEntries::ThisLens
                } else {
                    LensEntries::Any
                };
                correction_from(self.profile.entries()?, m, which)
            })
            .as_ref()
    }
}

impl PhotoProfiles {
    /// Lightroom's automatic choice: a profile of the photo's lens, made on the same
    /// camera make, else on a make sharing the mount, else on any make.
    pub fn auto(&self, m: &Metadata) -> Option<&Candidate> {
        let mut matching: Vec<&Candidate> = self
            .candidates
            .iter()
            .filter(|c| c.lens_rank.is_some())
            .collect();
        matching.sort_by_key(|c| c.lens_rank);
        matching.into_iter().find(|c| c.correction(m).is_some())
    }
    /// The lens of a photo that records only the maker's lens ID, as the imported
    /// profile identifying it names it (`stCamera:Lens`, the name Camera Raw records
    /// for the lens); `None` when the file names its lens or no profile identifies
    /// it. Pentax bodies write no lens name, only the ID.
    pub fn lens_by_id(&self, m: &Metadata) -> Option<&str> {
        if !m.lens_model.is_empty() || m.lens_id == 0 {
            return None;
        }
        // A candidate ranks for the lens only when an entry identifies it, which for
        // a file without a lens name means by an ID no other lens carries.
        let mut matching: Vec<&Candidate> = self
            .candidates
            .iter()
            .filter(|c| c.lens_rank.is_some())
            .collect();
        matching.sort_by_key(|c| c.lens_rank);
        matching
            .into_iter()
            .flat_map(|c| c.profile.usable())
            .filter(|e| lens_id_matches(e, m))
            .find_map(|e| e.lens.first())
            .map(String::as_str)
    }
}
/// The name Camera Raw gives a lens that a file describes only by its focal range
/// and maximum apertures (`Metadata::lens_info`), as Adobe's profiles of such lenses
/// hold it in `stCamera:Lens`: "18.0-55.0 mm f/3.5-5.6", "35.0 mm f/1.8".
pub fn lens_info_name(info: [f32; 4]) -> String {
    let [short, long, wide, tele] = info;
    let focal = if short == long {
        format!("{short:.1} mm")
    } else {
        format!("{short:.1}-{long:.1} mm")
    };
    if wide == tele {
        format!("{focal} f/{wide:.1}")
    } else {
        format!("{focal} f/{wide:.1}-{tele:.1}")
    }
}
/// Lens profiles imported one by one, so a file that can't be used doesn't
/// stop the rest.
#[derive(Debug, Default)]
pub struct EachImported {
    pub imported: Vec<PathBuf>,
    /// Files left out, with why.
    pub refused: Vec<(PathBuf, String)>,
}
/// [`import_into`] each lens profile on its own, going on past the ones that
/// can't be imported.
pub fn import_each(paths: &[PathBuf], destination: &Path) -> EachImported {
    let mut out = EachImported::default();
    for path in paths {
        match import_into(std::slice::from_ref(path), destination) {
            Ok(done) => out.imported.extend(done),
            Err(e) => out.refused.push((path.clone(), format!("{e:#}"))),
        }
    }
    out
}
/// Copies the lens profiles `paths` into the lens profile library
/// `destination`, once every one of them has been read and validated. A file
/// already there with the same bytes counts as imported; a different one
/// under its name refuses the batch.
pub fn import_into(paths: &[PathBuf], destination: &Path) -> Result<Vec<PathBuf>> {
    use std::io::Write;
    ensure!(
        !paths.is_empty() && paths.len() <= 4096,
        "Choose 1–4096 lens profiles"
    );
    let mut staged = Vec::new();
    for path in paths {
        ensure!(
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lcp")),
            "Choose LCP lens profiles: {}",
            path.display()
        );
        let bytes = std::fs::read(path)?;
        parse(std::str::from_utf8(&bytes)?).with_context(|| format!("{}", path.display()))?;
        let target = destination.join(path.file_name().context("Missing profile filename")?);
        if target.exists() {
            ensure!(
                std::fs::read(&target)? == bytes,
                "A different lens profile named {} is already imported",
                target.file_name().unwrap().to_string_lossy()
            );
        }
        staged.push((target, bytes));
    }
    std::fs::create_dir_all(destination)?;
    let mut imported = Vec::new();
    for (target, bytes) in staged {
        if !target.exists() {
            crate::storage::write_atomic(&target, crate::storage::Replace::NoClobber, |f| {
                Ok(f.write_all(&bytes)?)
            })?;
        }
        imported.push(target);
    }
    Ok(imported)
}

/// A synthetic raw LCP for one lens at 35mm, f/2: `distortion` and `vignette` are the
/// first radial parameters (k1, a1).
#[cfg(any(test, feature = "test-support"))]
pub fn test_profile(make: &str, lens: &str, name: &str, distortion: f32, vignette: f32) -> String {
    test_profile_with_lens_id(make, lens, name, None, distortion, vignette)
}
/// `test_profile` with the profile's `stCamera:LensID` set, as Adobe writes it:
/// Nikon's `LensIDNumber` ("138") or Pentax's `LensType` bytes ("4 252").
#[cfg(any(test, feature = "test-support"))]
pub fn test_profile_with_lens_id(
    make: &str,
    lens: &str,
    name: &str,
    lens_id: Option<&str>,
    distortion: f32,
    vignette: f32,
) -> String {
    let id = lens_id.map_or_else(String::new, |v| format!(" stCamera:LensID=\"{v}\""));
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" xmlns:stCamera="http://ns.adobe.com/photoshop/1.0/camera-profile">
<photoshop:CameraProfiles><rdf:Seq>
<rdf:li><rdf:Description stCamera:Make="{make}" stCamera:CameraRawProfile="True" stCamera:Lens="{lens}"{id}
 stCamera:LensPrettyName="{make} {lens}" stCamera:ProfileName="{name}" stCamera:SensorFormatFactor="1"
 stCamera:FocalLength="35" stCamera:ApertureValue="2">
 <stCamera:PerspectiveModel><rdf:Description stCamera:RadialDistortParam1="{distortion}">
  <stCamera:VignetteModel stCamera:VignetteModelParam1="{vignette}"/>
 </rdf:Description></stCamera:PerspectiveModel></rdf:Description></rdf:li>
</rdf:Seq></photoshop:CameraProfiles></rdf:Description></rdf:RDF></x:xmpmeta>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lens_key_joins_canon_mounts_to_the_focal_length() {
        assert_eq!(
            lens_key("EF-S 18-55mm f/3.5-5.6 IS"),
            lens_key("EF-S18-55mm f/3.5-5.6 IS")
        );
        assert_eq!(
            lens_key("EF-M 15-45mm f/3.5-6.3 IS STM"),
            lens_key("EF-M15-45mm f/3.5-6.3 IS STM")
        );
        assert_eq!(
            lens_key("EF 24-105mm f/4L IS USM"),
            "ef24-105mm f/4l is usm"
        );
        assert_ne!(
            lens_key("EF-S 55-250mm f/4-5.6 IS"),
            lens_key("EF-S55-250mm f/4-5.6 IS II")
        );
    }
    const SAMPLE: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" xmlns:stCamera="http://ns.adobe.com/photoshop/1.0/camera-profile">
<photoshop:CameraProfiles><rdf:Seq>
<rdf:li><rdf:Description stCamera:Make="SONY" stCamera:CameraRawProfile="True" stCamera:Lens="FE 55mm F1.8 ZA"
 stCamera:LensPrettyName="Sony FE 55mm F1.8 ZA" stCamera:SensorFormatFactor="0.997786" stCamera:FocalLength="55"
 stCamera:FocusDistance="3" stCamera:ApertureValue="1.695994">
 <stCamera:AlternateLensNames><rdf:Seq><rdf:li>55mm F1.8 ZA</rdf:li></rdf:Seq></stCamera:AlternateLensNames>
 <stCamera:PerspectiveModel><rdf:Description stCamera:Version="2" stCamera:ScaleFactor="0.994929"
  stCamera:RadialDistortParam1="0.111952" stCamera:RadialDistortParam2="-0.511344" stCamera:RadialDistortParam3="-1.222533">
  <stCamera:VignetteModel stCamera:VignetteModelParam1="-5.21124" stCamera:VignetteModelParam2="28.665015" stCamera:VignetteModelParam3="-89.161089"/>
 </rdf:Description></stCamera:PerspectiveModel></rdf:Description></rdf:li>
<rdf:li><rdf:Description stCamera:Make="SONY" stCamera:CameraRawProfile="True" stCamera:Lens="FE 55mm F1.8 ZA"
 stCamera:SensorFormatFactor="0.997786" stCamera:FocalLength="55" stCamera:FocusDistance="3" stCamera:ApertureValue="2">
 <stCamera:PerspectiveModel><rdf:Description stCamera:RadialDistortParam1="0.111952" stCamera:RadialDistortParam2="-0.511344" stCamera:RadialDistortParam3="-1.222533">
  <stCamera:VignetteModel stCamera:VignetteModelParam1="-2.871602" stCamera:VignetteModelParam2="-4.473586" stCamera:VignetteModelParam3="33.881413"/>
 </rdf:Description></stCamera:PerspectiveModel></rdf:Description></rdf:li>
</rdf:Seq></photoshop:CameraProfiles></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    /// Two libraries on two sets of folders each read their own, and one sees
    /// a profile imported into its folders while it is in use.
    #[test]
    fn each_library_reads_its_own_folders_and_sees_a_profile_added() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for dir in [a.path(), b.path()] {
            std::fs::create_dir(dir.join("lens-profiles")).unwrap();
        }
        std::fs::write(a.path().join("lens-profiles/sony.lcp"), SAMPLE).unwrap();
        let first = Profiles::in_data_dirs(&[a.path().to_path_buf()]);
        let second = Profiles::in_data_dirs(&[b.path().to_path_buf()]);
        let shared = second.clone();
        assert_eq!(first.current().profiles.len(), 1);
        assert!(second.current().profiles.is_empty());
        std::fs::write(b.path().join("lens-profiles/sony.lcp"), SAMPLE).unwrap();
        // A clone is the same library, and sees the profile too.
        assert_eq!(shared.current().profiles.len(), 1);
        assert!(Profiles::none().current().profiles.is_empty());
    }
    #[test]
    fn one_unusable_file_does_not_stop_the_others() {
        let temp = tempfile::tempdir().unwrap();
        let good = temp.path().join("good.lcp");
        std::fs::write(&good, SAMPLE).unwrap();
        // Parses, but has no usable entry, as some of Adobe's own files.
        let empty = temp.path().join("empty.lcp");
        std::fs::write(
            &empty,
            SAMPLE.replace("FocalLength=\"55\"", "FocalLength=\"0\""),
        )
        .unwrap();
        let destination = temp.path().join("library");
        let paths = vec![empty.clone(), good];
        // Importing them together is all or nothing.
        assert!(import_into(&paths, &destination).is_err());
        let done = import_each(&paths, &destination);
        assert_eq!(done.imported, [destination.join("good.lcp")]);
        assert_eq!(done.refused.len(), 1);
        assert_eq!(done.refused[0].0, empty);
        assert!(
            done.refused[0].1.contains("No usable lens profile entries"),
            "{}",
            done.refused[0].1
        );
    }
    fn a7ii(aperture: f32) -> Metadata {
        Metadata {
            make: "Sony".into(),
            model: "ILCE-7M2".into(),
            lens_model: "FE 55mm F1.8 ZA".into(),
            focal: 55.,
            aperture,
            width: 6000,
            height: 4000,
            ..Default::default()
        }
    }
    /// A profile is tabulated past the farthest corner, as far as a fill that zooms out
    /// reads it, so the corners follow the polynomial there, not its value at the corner.
    #[test]
    fn a_zoomed_out_profile_follows_its_polynomial_past_the_corner() {
        let text = test_profile("Testcam", "35mm F2", "Adobe (Testcam 35mm F2)", -0.1, 0.);
        let entries = parse(&text).unwrap();
        let m = Metadata {
            make: "Testcam".into(),
            model: "X".into(),
            lens_model: "35mm F2".into(),
            focal: 35.,
            aperture: 2.,
            width: 6000,
            height: 4000,
            ..Default::default()
        };
        let c = correction(&entries, &m).unwrap();
        let size = [6000., 4000.];
        let fill = c.fill_scale(1., size, [0., 0., size[0], size[1]]);
        assert!(fill > 1.01, "{fill}");
        // The model's unit is FocalLengthX (here 35 / 36, from the focal length) times
        // the long edge; ours is the half diagonal.
        let k = -0.1 * (size[0].hypot(size[1]) * 0.5 / (35. / 36. * size[0])).powi(2);
        let d = c.distortion.as_ref().unwrap();
        let reach = c.reach(size);
        for r in [reach, reach * fill] {
            let model = 1. + k * r * r;
            assert!(
                (d.eval(r) - model).abs() < 1e-4,
                "{r}: {} {model}",
                d.eval(r)
            );
        }
    }
    /// A polynomial that leaves the table's valid range past the corner keeps its
    /// correction: the table stops short of it, and the fill at the polynomial's fold.
    #[test]
    fn a_profile_invalid_past_the_corner_still_corrects() {
        // 1 − 0.1 r² − 0.07 r⁶ in half diagonals: about 0.83 at the corner, below 0.2
        // well before 1.5 times its radius, and folding back at about 1.05.
        let text = test_profile("Testcam", "35mm F2", "Adobe (Testcam 35mm F2)", -0.1, 0.)
            .replace(
                r#"stCamera:RadialDistortParam1="-0.1""#,
                r#"stCamera:FocalLengthX="0.6009252126" stCamera:RadialDistortParam1="-0.1" stCamera:RadialDistortParam3="-0.07""#,
            );
        let entries = parse(&text).unwrap();
        let m = Metadata {
            make: "Testcam".into(),
            model: "X".into(),
            lens_model: "35mm F2".into(),
            focal: 35.,
            aperture: 2.,
            width: 6000,
            height: 4000,
            ..Default::default()
        };
        let c = correction(&entries, &m).expect("a correction");
        let size = [6000., 4000.];
        let d = c.distortion.as_ref().unwrap();
        let end = *d.knots.last().unwrap();
        assert!(end > c.reach(size) && end < c.reach(size) * LensCorrection::ADOBE_MAX_FILL);
        let fill = c.fill_scale(1., size, [0., 0., size[0], size[1]]);
        assert!(fill > 1. && fill < 1.06, "{fill}");
    }
    /// A profile with `PreferMetadataDistort` zooms out past the corner too, so the
    /// camera's distortion table extends along its end slope instead of clamping at `r = 1`.
    #[test]
    fn prefer_metadata_distortion_extends_past_the_corner_for_zoom_out() {
        let text = test_profile("Testcam", "20mm F4", "Adobe (Testcam 20mm F4)", 0., 0.).replace(
            r#"stCamera:SensorFormatFactor="1""#,
            r#"stCamera:SensorFormatFactor="1" stCamera:PreferMetadataDistort="True""#,
        );
        let entries = parse(&text).unwrap();
        let knots: Vec<f32> = (0..=32).map(|i| i as f32 / 32.).collect();
        let values: Vec<f32> = knots.iter().map(|r| 1. - 0.12 * r * r).collect();
        let slope = (values[32] - values[31]) / (knots[32] - knots[31]);
        let builtin = Radial::new(knots, values.clone()).unwrap();
        let mut m = Metadata {
            make: "Testcam".into(),
            model: "X".into(),
            lens_model: "20mm F4".into(),
            focal: 20.,
            aperture: 4.,
            width: 6000,
            height: 4000,
            ..Default::default()
        };
        m.lens_stand_in = Some(LensCorrection {
            source: LensCorrection::SONY_BUILTIN.into(),
            distortion: Some(builtin),
            ..Default::default()
        });
        let c = correction(&entries, &m).expect("a correction");
        let size = [6000., 4000.];
        let fill = c.fill_scale(1., size, [0., 0., size[0], size[1]]);
        assert!(fill > 1.04, "{fill}");
        let d = c.distortion.as_ref().unwrap();
        let reach = c.reach(size);
        assert!(
            (*d.knots.last().unwrap() - reach * LensCorrection::ADOBE_MAX_FILL).abs() < 1e-5,
            "last knot {:?}",
            d.knots.last()
        );
        assert!((d.eval(1.) - values[32]).abs() < 1e-6);
        let r = reach * fill;
        let expected = values[32] + slope * (r - 1.);
        assert!(
            (d.eval(r) - expected).abs() < 1e-5,
            "{r}: got {}, expected {expected} (clamped would be {})",
            d.eval(r),
            values[32]
        );
    }
    /// Sony's tables standing in for a profile carry the distortion a profile with
    /// `PreferMetadataDistort` keeps, so they render it as that profile does: the same
    /// table about the same centre, continued as far past the corner, and the same
    /// frame at any Distortion amount.
    #[test]
    fn stand_in_as_profile_matches_the_profile_that_keeps_its_distortion() {
        let text = test_profile("Testcam", "20mm F4", "Adobe (Testcam 20mm F4)", 0., 0.).replace(
            r#"stCamera:SensorFormatFactor="1""#,
            r#"stCamera:SensorFormatFactor="1" stCamera:PreferMetadataDistort="True""#,
        );
        let entries = parse(&text).unwrap();
        let knots: Vec<f32> = (0..=32).map(|i| i as f32 / 32.).collect();
        let values: Vec<f32> = knots.iter().map(|r| 1. - 0.12 * r * r).collect();
        let ca = Radial::new(vec![0., 1.], vec![1., 1.0005]).unwrap();
        let stand_in = LensCorrection {
            source: LensCorrection::SONY_BUILTIN.into(),
            default_on: true,
            vignetting: Radial::new(vec![0., 1.], vec![1., 1.6]),
            distortion: Radial::new(knots, values),
            chromatic: Some([ca.clone(), ca]),
            centre: [0.502, 0.497],
            ..Default::default()
        };
        // What Lightroom always applies on an E-mount body: the lateral CA alone.
        let always = LensCorrection {
            vignetting: None,
            distortion: None,
            ..stand_in.clone()
        };
        let mut m = Metadata {
            make: "Testcam".into(),
            model: "X".into(),
            lens_model: "20mm F4".into(),
            focal: 20.,
            aperture: 4.,
            width: 6000,
            height: 4000,
            crop_left: 12,
            crop_top: 8,
            crop_width: 5976,
            crop_height: 3984,
            lens: Some(always.clone()),
            lens_stand_in: Some(stand_in.clone()),
            ..Default::default()
        };
        let profile = correction(&entries, &m).expect("a correction");
        let rendered = stand_in_as_profile(&m, &stand_in).expect("the stand-in");
        assert_eq!(rendered.distortion, profile.distortion);
        assert_ne!(rendered.distortion, stand_in.distortion);
        assert_eq!(rendered.centre, profile.centre);
        // Everything but the distortion's continuation is the stand-in's own.
        assert_eq!(
            LensCorrection {
                distortion: stand_in.distortion.clone(),
                ..rendered.clone()
            },
            stand_in
        );
        let (size, frame) = ([6000., 4000.], [12., 8., 5988., 3992.]);
        for amount in [0.5, 1., 1.107_027, 2.] {
            let fill = rendered.profile_fill_scale(amount, size, frame);
            assert_eq!(fill, profile.fill_scale(amount, size, frame), "{amount}");
            assert!(fill > 1., "{amount}: {fill}");
            // Its own source's rule zooms in only where it has to: never for a barrel.
            assert_eq!(rendered.fill_scale(amount, size, frame), 1., "{amount}");
        }
        // Only the stand-in itself: not the profile in use, nor the file's own CA with
        // Enable Profile Corrections off.
        assert!(stand_in_as_profile(&m, &profile).is_none());
        assert!(stand_in_as_profile(&m, &always).is_none());
        // A compact's own correction carries the distortion, with the camera's framing.
        m.lens = Some(LensCorrection {
            vignetting: None,
            ..stand_in.clone()
        });
        assert!(stand_in_as_profile(&m, &stand_in).is_none());
        // Tables without distortion frame nothing.
        m.lens = Some(always);
        m.lens_stand_in = Some(LensCorrection {
            distortion: None,
            ..stand_in
        });
        assert!(stand_in_as_profile(&m, m.lens_stand_in.as_ref().unwrap()).is_none());
    }
    /// A camera distortion table whose end tangent drops below `Radial::VALUES` before
    /// `ADOBE_MAX_FILL` stops at the valid bound and keeps its correction usable.
    #[test]
    fn prefer_metadata_distortion_extension_stops_at_valid_bounds() {
        let text = test_profile("Testcam", "20mm F4", "Adobe (Testcam 20mm F4)", 0., 0.).replace(
            r#"stCamera:SensorFormatFactor="1""#,
            r#"stCamera:SensorFormatFactor="1" stCamera:PreferMetadataDistort="True""#,
        );
        let entries = parse(&text).unwrap();
        // Drops steeply near the corner: slope = -3.2 hits 0.2 at r = 1.125 < 1.5.
        let builtin = Radial::new(vec![0., 0.9, 1.], vec![1., 0.92, 0.6]).unwrap();
        let mut m = Metadata {
            make: "Testcam".into(),
            model: "X".into(),
            lens_model: "20mm F4".into(),
            focal: 20.,
            aperture: 4.,
            width: 6000,
            height: 4000,
            ..Default::default()
        };
        m.lens_stand_in = Some(LensCorrection {
            source: LensCorrection::SONY_BUILTIN.into(),
            distortion: Some(builtin),
            ..Default::default()
        });
        let c = correction(&entries, &m).expect("a correction");
        let size = [6000., 4000.];
        let d = c.distortion.as_ref().unwrap();
        let end = *d.knots.last().unwrap();
        assert!(
            end > c.reach(size) && end < c.reach(size) * LensCorrection::ADOBE_MAX_FILL,
            "{end}"
        );
        assert!((*d.values.last().unwrap() - *Radial::VALUES.start()).abs() < 1e-6);

        // A table whose corrected radius r * g(r) still grows at the corner but folds
        // back on the extended segment: 0.78 - 0.7 (r - 1) makes r * g(r) peak at
        // r = 1.48 / 1.4. The edges alone would let the profile zoom out to 1 / 0.85
        // (the flat centre), and so would the table held flat past the corner, which
        // never folds; the extension stops the fill at the fold instead.
        m.lens_stand_in = Some(LensCorrection {
            source: LensCorrection::SONY_BUILTIN.into(),
            distortion: Some(Radial::new(vec![0., 0.9, 1.], vec![0.85, 0.85, 0.78]).unwrap()),
            ..Default::default()
        });
        let c_fold = correction(&entries, &m).expect("a correction");
        let frame = [0., 0., size[0], size[1]];
        let fill_1 = c_fold.fill_scale(1., size, frame);
        assert!((fill_1 - 1.48 / 1.4).abs() < 1e-3, "{fill_1}");
        let held = LensCorrection {
            distortion: Some(Radial::new(vec![0., 0.9, 1.], vec![0.85, 0.85, 0.78]).unwrap()),
            ..c_fold.clone()
        };
        assert!(
            held.fill_scale(1., size, frame) > 1.17,
            "held flat, no fold"
        );
        assert!(
            (c_fold.fill_scale(0., size, frame) - 1.).abs() < 1e-6,
            "identity at amount=0"
        );

        // An off-centre camera centre reaches past 1: the extension ends at that
        // reach times the profile's largest zoom out.
        let centre = [0.45, 0.53];
        let reach = crate::optics::reach(centre, size);
        assert!(reach > 1.01, "{reach}");
        let knots: Vec<f32> = (0..=32).map(|i| i as f32 / 32. * reach).collect();
        let values = knots.iter().map(|r| 1. - 0.05 * r * r).collect();
        m.lens_stand_in = Some(LensCorrection {
            source: LensCorrection::SONY_BUILTIN.into(),
            distortion: Some(Radial::new(knots, values).unwrap()),
            centre,
            ..Default::default()
        });
        let c_off = correction(&entries, &m).expect("a correction");
        assert_eq!(c_off.centre, centre);
        let last = *c_off.distortion.as_ref().unwrap().knots.last().unwrap();
        assert!(
            (last - reach * LensCorrection::ADOBE_MAX_FILL).abs() < 1e-5,
            "{last}"
        );

        // Boundary guards: upper bound (5.0), flat slope, MAX_KNOTS, and malformed lengths.
        let rising = Radial::new(vec![0., 0.9, 1.], vec![1., 3.5, 4.5]).unwrap();
        let ext_up = extend_builtin(&rising, 1.5);
        assert!((*ext_up.values.last().unwrap() - *Radial::VALUES.end()).abs() < 1e-6);
        assert!(*ext_up.knots.last().unwrap() < 1.5);

        let flat = Radial::new(vec![0., 1.], vec![0.9, 0.9]).unwrap();
        assert_eq!(extend_builtin(&flat, 1.5), flat);

        let full = Radial::new(
            (0..Radial::MAX_KNOTS)
                .map(|i| i as f32 / (Radial::MAX_KNOTS - 1) as f32)
                .collect(),
            (0..Radial::MAX_KNOTS)
                .map(|i| 1. - 0.1 * i as f32 / (Radial::MAX_KNOTS - 1) as f32)
                .collect(),
        )
        .unwrap();
        assert_eq!(extend_builtin(&full, 1.5).knots.len(), Radial::MAX_KNOTS);

        let malformed = Radial {
            knots: vec![0., 0.5, 1.],
            values: vec![1.],
        };
        assert_eq!(extend_builtin(&malformed, 1.5), malformed);
    }
    #[test]
    fn the_focus_distance_picks_the_entries_around_it() {
        let text = SAMPLE.replace(
            r#"FocusDistance="3" stCamera:ApertureValue="2""#,
            r#"FocusDistance="1" stCamera:ApertureValue="2""#,
        );
        let entries = parse(&text).unwrap();
        let at = |d: f32| {
            let mut m = a7ii(2.);
            m.focus_distance = d;
            let c = correction(&entries, &m).unwrap();
            c.vignetting_gain(1.)
        };
        let (far, near) = (at(f32::INFINITY), at(1.));
        assert!(far > near);
        // Unknown focus distance picks the weaker corner boost (here, near).
        assert_eq!(at(0.), near);
        // Past either end the nearest entry applies; between them the gain blends.
        assert_eq!(at(0.5), near);
        assert!((at(1.5) - far).abs() < (near - far).abs());
    }

    #[test]
    fn parses_and_evaluates_sony_profile() {
        let entries = parse(SAMPLE).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].lens, ["FE 55mm F1.8 ZA", "55mm F1.8 ZA"]);
        let c = correction(&entries, &a7ii(1.8)).unwrap();
        // Corner gain at f/1.8 computed independently from the LCP model: 1 / 0.5497.
        assert!(
            (c.vignetting_gain(1.) - 1.819).abs() < 0.01,
            "{}",
            c.vignetting_gain(1.)
        );
        assert!(c.vignetting_gain(0.) == 1.);
        let d = c.distortion.as_ref().unwrap();
        // The 55mm is almost distortion-free: under 0.1% at the corner.
        assert!((d.eval(1.) - 1.).abs() < 0.001);
        // Wider aperture numbers interpolate toward the f/2 entry.
        let f2 = correction(&entries, &a7ii(2.)).unwrap();
        assert!(f2.vignetting_gain(1.) < c.vignetting_gain(1.));
        let mut other = a7ii(1.8);
        other.lens_model = "FE 85mm F1.8".into();
        assert!(correction(&entries, &other).is_none());
        // A profile made on another camera make still applies, as in Lightroom.
        let mut other_make = a7ii(1.8);
        other_make.make = "Panasonic".into();
        let c2 = correction(&entries, &other_make).unwrap();
        assert_eq!(c2.vignetting_gain(1.), c.vignetting_gain(1.));
        let entry = |make: &str| Entry {
            make: make.into(),
            ..entries[0].clone()
        };
        let mut lumix = a7ii(1.8);
        lumix.make = "Panasonic".into();
        assert_eq!(make_rank(&entry("Panasonic").identity(), &lumix), Some(0));
        assert_eq!(make_rank(&entry("SIGMA").identity(), &lumix), Some(1));
        assert_eq!(make_rank(&entry("SONY").identity(), &lumix), Some(2));
        assert_eq!(make_rank(&entry("SONY").identity(), &a7ii(1.8)), Some(0));
        // A Micro Four Thirds profile does not cover a full-frame Lumix S.
        lumix.focal_35mm = 55.;
        let mft = Entry {
            sensor_factor: 2.,
            ..entry("OLYMPUS")
        };
        assert_eq!(make_rank(&mft.identity(), &lumix), None);
        let panasonic_mft = Entry {
            sensor_factor: 2.,
            ..entry("Panasonic")
        };
        assert_eq!(make_rank(&panasonic_mft.identity(), &lumix), None);
        // A full-frame profile on an APS-C body is scaled to the smaller sensor:
        // the APS-C corner sits at 2/3 of the full-frame radius.
        let mut aps_c = a7ii(1.8);
        aps_c.focal_35mm = 55. * 1.5;
        let crop = correction(&entries, &aps_c).unwrap();
        assert!((crop.vignetting_gain(1.) - c.vignetting_gain(2. / 3.)).abs() < 0.01);
        assert!(parse("<x/>").is_err());
    }
    /// The profile's optical centre is a fraction of the photo, the default crop; the
    /// correction's of the decoded image. Distortion the camera keeps keeps its centre.
    #[test]
    fn a_profiles_optical_centre_is_kept() {
        let text = SAMPLE.replace(
            "stCamera:RadialDistortParam1=\"0.111952\"",
            "stCamera:ImageXCenter=\"0.46\" stCamera:ImageYCenter=\"0.52\" stCamera:RadialDistortParam1=\"0.111952\"",
        );
        let entries = parse(&text).unwrap();
        assert_eq!(entries[0].centre, Some([0.46, 0.52]));
        let mut m = a7ii(1.8);
        m.width = 6048;
        m.height = 4024;
        m.crop_left = 8;
        m.crop_top = 4;
        m.crop_width = 6000;
        m.crop_height = 4000;
        let c = correction(&entries, &m).unwrap();
        let [x, y] = c.centre_in([6048., 4024.]);
        assert!(
            (x - 2768.).abs() < 0.01 && (y - 2084.).abs() < 0.01,
            "{x} {y}"
        );
        // The knots reach the decoded image's corner farthest from it.
        let far = crate::optics::reach(c.centre, [6048., 4024.]);
        assert!(*c.vignetting.as_ref().unwrap().knots.last().unwrap() >= far - 1e-5);
        // Without a centre, the image's.
        assert_eq!(parse(SAMPLE).unwrap()[0].centre, None);
        assert_eq!(
            correction(&parse(SAMPLE).unwrap(), &m).unwrap().centre,
            [0.5, 0.5]
        );
    }
    #[test]
    fn a_lens_id_matches_when_the_file_records_no_lens() {
        // A D600 writes no lens model, leaving the maker note's LensIDNumber, which
        // is also the profile's stCamera:LensID, as the only lens identity.
        let text = test_profile_with_lens_id(
            "NIKON CORPORATION",
            "105.0 mm f/2.8",
            "Adobe (Nikon AF-S VR Micro-Nikkor 105mm f/2.8G IF-ED)",
            Some("138"),
            -0.28,
            -0.5,
        );
        assert_eq!(parse(&text).unwrap()[0].lens_id, Some(138));
        let library = Library::from_texts([("105.lcp", text.as_str())]);
        let d600 = |lens_model: &str, lens_id: u32| {
            let mut m = Metadata {
                make: "Nikon".into(),
                model: "D600".into(),
                lens_model: lens_model.into(),
                lens_id,
                focal: 35.,
                aperture: 2.,
                width: 6034,
                height: 4028,
                ..Default::default()
            };
            m.lens_profiles = library.for_photo(&m);
            m
        };
        let unnamed = d600("", 138);
        assert_eq!(
            unnamed
                .lens_profiles
                .auto(&unnamed)
                .map(|c| c.profile.filename.as_str()),
            Some("105.lcp")
        );
        // Another lens' ID does not stand in for it.
        let other = d600("", 39);
        assert!(other.lens_profiles.auto(&other).is_none());
        // A file that does record a lens still matches by name, not by ID.
        let named = d600("105.0 mm f/2.8", 39);
        assert_eq!(
            named
                .lens_profiles
                .auto(&named)
                .map(|c| c.profile.filename.as_str()),
            Some("105.lcp")
        );
    }
    #[test]
    fn a_shared_lens_id_is_not_matched_automatically() {
        // Adobe's files hold the maker's own lens numbering, and Nikon's is not
        // unique: 165 is the 105mm f/1.4E and the 35mm f/1.8G alike, so an ID on its
        // own cannot say which lens took the photo.
        let nikon = |lens: &str, id: u32| {
            test_profile_with_lens_id(
                "NIKON CORPORATION",
                lens,
                &format!("Adobe (Nikon {lens})"),
                Some(&id.to_string()),
                -0.1,
                -0.5,
            )
        };
        let f14 = nikon("105.0 mm f/1.4", 165);
        let f18 = nikon("35.0 mm f/1.8", 165);
        let micro = nikon("105.0 mm f/2.8", 138);
        // Another maker numbers its own lenses: its 138 says nothing about this camera.
        let canon = test_profile_with_lens_id(
            "Canon",
            "50.0 mm f/1.4",
            "Adobe (Canon 50mm f/1.4)",
            Some("138"),
            -0.1,
            -0.5,
        );
        let library = Library::from_texts([
            ("f14.lcp", f14.as_str()),
            ("f18.lcp", f18.as_str()),
            ("micro.lcp", micro.as_str()),
            ("canon.lcp", canon.as_str()),
        ]);
        let photo = |lens_id: u32| {
            let mut m = Metadata {
                make: "Nikon".into(),
                model: "D600".into(),
                lens_id,
                focal: 35.,
                aperture: 2.,
                width: 6034,
                height: 4028,
                ..Default::default()
            };
            m.lens_profiles = library.for_photo(&m);
            m
        };
        // Two lenses to choose from: neither is taken, but both stay in the menus.
        let shared = photo(165);
        assert_eq!(shared.lens_profiles.all().len(), 4);
        assert!(shared.lens_profiles.auto(&shared).is_none());
        // A lens ID only this maker's one profile carries is the automatic choice.
        let unique = photo(138);
        assert_eq!(
            unique
                .lens_profiles
                .auto(&unique)
                .map(|c| c.profile.filename.as_str()),
            Some("micro.lcp")
        );
    }
    #[test]
    fn a_shared_nikon_lens_id_is_told_apart_by_the_lens_focal_range_and_apertures() {
        // Discussion #731: a D3100 with the AF-S DX VR 18-55mm writes no lens model,
        // only LensIDNumber 154, which Adobe's profiles also give a Tokina 17-35mm F4
        // and a Yongnuo 50mm f/1.8. The maker note's Lens tag (18-55mm f/3.5-5.6) is
        // the profiles' stCamera:LensInfo, and tells them apart.
        let nikon = |file: &str, lens: &str, id: u32, info: &str| {
            let text = test_profile_with_lens_id(
                "NIKON CORPORATION",
                lens,
                &format!("Adobe ({file})"),
                Some(&id.to_string()),
                -0.1,
                -0.5,
            )
            .replace(
                " stCamera:LensPrettyName",
                &format!(" stCamera:LensInfo=\"{info}\" stCamera:LensPrettyName"),
            );
            (format!("{file}.lcp"), text)
        };
        let files = [
            nikon(
                "vr",
                "18.0-55.0 mm f/3.5-5.6",
                154,
                "180/10 550/10 35/10 56/10",
            ),
            nikon(
                "tokina",
                "Tokina atx-i 17-35mm F4 FF",
                154,
                "170/10 350/10 40/10 40/10",
            ),
            nikon("yongnuo", "50.0 mm f/1.8", 154, "500/10 500/10 18/10 18/10"),
            // Another 18-55mm, by another ID.
            nikon(
                "ed-ii",
                "18.0-55.0 mm f/3.5-5.6",
                148,
                "180/10 550/10 35/10 56/10",
            ),
        ];
        assert_eq!(
            parse(&files[0].1).unwrap()[0].lens_info,
            Some([18., 55., 3.5, 5.6])
        );
        let library = Library::from_texts(files.iter().map(|(n, t)| (n.as_str(), t.as_str())));
        let d3100 = |lens_info: Option<[f32; 4]>| {
            let mut m = Metadata {
                make: "Nikon".into(),
                model: "D3100".into(),
                lens_id: 154,
                lens_info,
                focal: 35.,
                aperture: 2.,
                width: 4608,
                height: 3072,
                ..Default::default()
            };
            m.lens_profiles = library.for_photo(&m);
            m
        };
        let auto = |m: &Metadata| m.lens_profiles.auto(m).map(|c| c.profile.filename.clone());
        let kit = d3100(Some([18., 55., 3.5, 5.6]));
        assert_eq!(auto(&kit).as_deref(), Some("vr.lcp"));
        assert_eq!(
            kit.lens_profiles.lens_by_id(&kit),
            Some("18.0-55.0 mm f/3.5-5.6")
        );
        assert_eq!(
            auto(&d3100(Some([50., 50., 1.8, 1.8]))).as_deref(),
            Some("yongnuo.lcp")
        );
        // A lens none of them is, or a file that doesn't say: the ID can't tell.
        assert_eq!(auto(&d3100(Some([24., 70., 2.8, 2.8]))), None);
        assert_eq!(auto(&d3100(None)), None);
    }
    #[test]
    fn lenses_sharing_an_id_and_focal_range_stay_a_manual_choice() {
        // Adobe's two 18-200mm generations are both Nikon's 139, 18-200mm f/3.5-5.6,
        // and "18.0-200.0 mm f/3.5-5.6": only their display names tell them apart.
        // Raw and non-raw files of one lens (its name's case aside) are one lens.
        let nikon = |pretty: &str, raw: bool| {
            test_profile_with_lens_id(
                "NIKON CORPORATION",
                "18.0-200.0 mm f/3.5-5.6",
                &format!("Adobe ({pretty})"),
                Some("139"),
                -0.1,
                -0.5,
            )
            .replace(
                r#"stCamera:LensPrettyName="NIKON CORPORATION 18.0-200.0 mm f/3.5-5.6""#,
                &format!(
                    r#"stCamera:LensInfo="180/10 2000/10 35/10 56/10" stCamera:LensPrettyName="{pretty}""#
                ),
            )
            .replace(
                r#"CameraRawProfile="True""#,
                &format!(r#"CameraRawProfile="{}""#, if raw { "True" } else { "False" }),
            )
        };
        let vr = nikon(
            "Nikon AF-S DX VR Zoom-Nikkor 18-200mm f/3.5-5.6G IF-ED",
            true,
        );
        let vr_jpeg = nikon(
            "Nikon AF-S DX VR Zoom-NIKKOR 18-200mm f/3.5-5.6G IF-ED",
            false,
        );
        let vr_ii = nikon("Nikon AF-S DX NIKKOR 18-200mm f/3.5-5.6G ED VR II", true);
        assert_eq!(
            parse(&vr).unwrap()[0].name,
            "Nikon AF-S DX VR Zoom-Nikkor 18-200mm f/3.5-5.6G IF-ED"
        );
        let photo = |library: &Library| {
            let mut m = Metadata {
                make: "Nikon".into(),
                model: "D90".into(),
                lens_id: 139,
                lens_info: Some([18., 200., 3.5, 5.6]),
                focal: 35.,
                aperture: 2.,
                width: 4288,
                height: 2848,
                ..Default::default()
            };
            m.lens_profiles = library.for_photo(&m);
            m
        };
        let auto = |m: &Metadata| m.lens_profiles.auto(m).map(|c| c.profile.filename.clone());
        let both = Library::from_texts([("vr.lcp", vr.as_str()), ("vr-ii.lcp", vr_ii.as_str())]);
        assert_eq!(auto(&photo(&both)), None);
        // One file's entries may spell the name two ways ("58mm", "58.0mm" in Adobe's
        // 58mm f/1.4G): still one lens.
        let entry = |text: &str| {
            let start = text.find("<rdf:li>").unwrap();
            let end = text.find("</rdf:li>").unwrap() + "</rdf:li>".len();
            text[start..end].to_string()
        };
        let other = nikon(
            "Nikon AF-S DX DX VR Zoom-Nikkor 18-200mm f/3.5-5.6G IF-ED",
            true,
        )
        .replace(r#"FocalLength="35""#, r#"FocalLength="50""#);
        let two = vr.replace(&entry(&vr), &(entry(&vr) + &entry(&other)));
        assert_eq!(parse(&two).unwrap().len(), 2);
        let one_file = Library::from_texts([("vr.lcp", two.as_str())]);
        assert_eq!(auto(&photo(&one_file)).as_deref(), Some("vr.lcp"));
        let one = Library::from_texts([("vr.lcp", vr.as_str()), ("vr-jpeg.lcp", vr_jpeg.as_str())]);
        assert_eq!(auto(&photo(&one)).as_deref(), Some("vr.lcp"));
    }
    #[test]
    fn profiles_without_a_lens_display_name_stay_apart() {
        // Profiles made with Adobe's Lens Profile Creator may name no lens, or give
        // each the same profile name: lenses their names differ in stay two lenses.
        let profile = |lens: &str, pretty: Option<&str>, name: &str| {
            let text =
                test_profile_with_lens_id("NIKON CORPORATION", lens, name, Some("165"), -0.1, -0.5);
            let generated = format!(r#" stCamera:LensPrettyName="NIKON CORPORATION {lens}""#);
            match pretty {
                Some(p) => text.replace(&generated, &format!(r#" stCamera:LensPrettyName="{p}""#)),
                None => text.replace(&generated, ""),
            }
        };
        let photo = |library: &Library| {
            let mut m = Metadata {
                make: "Nikon".into(),
                model: "D600".into(),
                lens_id: 165,
                focal: 35.,
                aperture: 2.,
                width: 6034,
                height: 4028,
                ..Default::default()
            };
            m.lens_profiles = library.for_photo(&m);
            m
        };
        for (a, b) in [
            (
                profile("35.0 mm f/1.8", None, ""),
                profile("105.0 mm f/1.4", None, ""),
            ),
            (
                profile("35.0 mm f/1.8", Some(""), "A"),
                profile("105.0 mm f/1.4", Some(""), "B"),
            ),
            (
                profile("35.0 mm f/1.8", None, "Custom"),
                profile("105.0 mm f/1.4", None, "Custom"),
            ),
        ] {
            let library = Library::from_texts([("a.lcp", a.as_str()), ("b.lcp", b.as_str())]);
            let m = photo(&library);
            assert!(m.lens_profiles.auto(&m).is_none());
            assert_eq!(m.lens_profiles.lens_by_id(&m), None);
        }
        // Two lenses in one file, in either order, are two lenses too.
        let entry = |text: &str| {
            let start = text.find("<rdf:li>").unwrap();
            let end = text.find("</rdf:li>").unwrap() + "</rdf:li>".len();
            text[start..end].to_string()
        };
        let f18 = profile("35.0 mm f/1.8", None, "Custom");
        let f14 = profile("105.0 mm f/1.4", None, "Custom").replace("-0.1", "-0.2");
        for (a, b) in [(&f18, &f14), (&f14, &f18)] {
            let combined = a.replace(&entry(a), &(entry(a) + &entry(b)));
            assert_eq!(parse(&combined).unwrap().len(), 2);
            let library = Library::from_texts([("combined.lcp", combined.as_str())]);
            let m = photo(&library);
            assert!(m.lens_profiles.auto(&m).is_none());
            assert_eq!(m.lens_profiles.lens_by_id(&m), None);
        }
    }
    #[test]
    fn a_lens_described_by_its_focal_range_is_named_as_camera_raw_names_it() {
        assert_eq!(
            lens_info_name([18., 55., 3.5, 5.6]),
            "18.0-55.0 mm f/3.5-5.6"
        );
        assert_eq!(lens_info_name([35., 35., 1.8, 1.8]), "35.0 mm f/1.8");
        assert_eq!(lens_info_name([24., 120., 4., 4.]), "24.0-120.0 mm f/4.0");
    }
    #[test]
    fn a_pentax_lens_type_identifies_and_names_the_lens() {
        // Pentax bodies write no lens model (a K-x DNG among them, issue #501), only
        // the maker note's two-byte LensType, which the decoder reads as one number and
        // Adobe's Pentax profiles write as stCamera:LensID "4 252". Profiles of newer
        // lenses are made by Ricoh, which makes Pentax cameras.
        let pentax = |make: &str, lens: &str, id: &str| {
            test_profile_with_lens_id(make, lens, &format!("Adobe ({lens})"), Some(id), -0.1, -0.5)
        };
        let da = pentax("PENTAX", "smc PENTAX-DA 18-55mm F3.5-5.6 AL", "4 252");
        let hd = pentax(
            "RICOH IMAGING COMPANY, LTD.",
            "HD PENTAX-DA 16-85mm F3.5-5.6 ED DC WR",
            "8 236",
        );
        assert_eq!(parse(&da).unwrap()[0].lens_id, Some(4 << 8 | 252));
        let library = Library::from_texts([("da.lcp", da.as_str()), ("hd.lcp", hd.as_str())]);
        let photo = |lens_id: u32| {
            let mut m = Metadata {
                make: "Pentax".into(),
                model: "K-x".into(),
                lens_id,
                focal: 35.,
                aperture: 2.,
                width: 4288,
                height: 2848,
                ..Default::default()
            };
            m.lens_profiles = library.for_photo(&m);
            m
        };
        let auto = |m: &Metadata| m.lens_profiles.auto(m).map(|c| c.profile.filename.clone());
        let lens = |m: &Metadata| m.lens_profiles.lens_by_id(m).map(str::to_string);
        let k_x = photo(4 << 8 | 252);
        assert_eq!(auto(&k_x).as_deref(), Some("da.lcp"));
        assert_eq!(
            lens(&k_x).as_deref(),
            Some("smc PENTAX-DA 18-55mm F3.5-5.6 AL")
        );
        let k_1 = photo(8 << 8 | 236);
        assert_eq!(auto(&k_1).as_deref(), Some("hd.lcp"));
        // A lens no imported profile carries stays unnamed.
        let sigma = photo(3 << 8 | 255);
        assert_eq!(auto(&sigma), None);
        assert_eq!(lens(&sigma), None);
        // Named so, it matches the same profile, with the same correction, by name.
        let mut named = photo(4 << 8 | 252);
        named.lens_model = lens(&k_x).unwrap();
        named.lens_profiles = library.for_photo(&named);
        assert_eq!(auto(&named).as_deref(), Some("da.lcp"));
        let gain = |m: &Metadata| {
            m.lens_profiles
                .auto(m)?
                .correction(m)
                .map(|c| c.vignetting_gain(1.))
        };
        assert_eq!(gain(&named), gain(&k_x));
        // A file that records its lens keeps the camera's name.
        assert_eq!(lens(&named), None);
    }
    #[test]
    fn reads_entries_written_as_parse_type_resource() {
        let text = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" xmlns:stCamera="http://ns.adobe.com/photoshop/1.0/camera-profile">
<photoshop:CameraProfiles><rdf:Seq>
<rdf:li rdf:parseType="Resource">
<stCamera:Make>NIKON CORPORATION</stCamera:Make>
<stCamera:CameraRawProfile>True</stCamera:CameraRawProfile>
<stCamera:Lens>105.0 mm f/2.8</stCamera:Lens>
<stCamera:LensPrettyName>Nikon AF-S VR Micro-Nikkor 105mm f/2.8G IF-ED</stCamera:LensPrettyName>
<stCamera:ProfileName>Adobe (Nikon AF-S VR Micro-Nikkor 105mm f/2.8G IF-ED)</stCamera:ProfileName>
<stCamera:SensorFormatFactor>1.000000</stCamera:SensorFormatFactor>
<stCamera:FocalLength>105.000000</stCamera:FocalLength>
<stCamera:ApertureValue>2.970854</stCamera:ApertureValue>
<stCamera:PerspectiveModel rdf:parseType="Resource">
<stCamera:FocalLengthX>2.793782</stCamera:FocalLengthX>
<stCamera:RadialDistortParam1>-0.281840</stCamera:RadialDistortParam1>
<stCamera:RadialDistortParam2>2.421015</stCamera:RadialDistortParam2>
<stCamera:ChromaticRedGreenModel rdf:parseType="Resource">
<stCamera:ScaleFactor>0.999994</stCamera:ScaleFactor>
<stCamera:RadialDistortParam1>0.000811</stCamera:RadialDistortParam1>
</stCamera:ChromaticRedGreenModel>
<stCamera:ChromaticBlueGreenModel rdf:parseType="Resource">
<stCamera:ScaleFactor>0.999850</stCamera:ScaleFactor>
<stCamera:RadialDistortParam1>-0.004575</stCamera:RadialDistortParam1>
</stCamera:ChromaticBlueGreenModel>
<stCamera:VignetteModel rdf:parseType="Resource">
<stCamera:VignetteModelParam1>-23.421628</stCamera:VignetteModelParam1>
<stCamera:VignetteModelParam2>513.557706</stCamera:VignetteModelParam2>
<stCamera:VignetteModelParam3>-2930.260133</stCamera:VignetteModelParam3>
</stCamera:VignetteModel>
</stCamera:PerspectiveModel>
</rdf:li>
</rdf:Seq></photoshop:CameraProfiles></rdf:Description></rdf:RDF></x:xmpmeta>"#;
        let entries = parse(text).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].lens, ["105.0 mm f/2.8"]);
        assert_eq!(
            entries[0].name,
            "Nikon AF-S VR Micro-Nikkor 105mm f/2.8G IF-ED"
        );
        assert!(entries[0].raw);
        assert!(entries[0].distortion.is_some());
        assert!(entries[0].vignette.is_some());
        assert!(entries[0].red.is_some() && entries[0].blue.is_some());
    }
    #[test]
    fn import_validates_and_copies() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("a.lcp");
        std::fs::write(&src, SAMPLE).unwrap();
        let dst = d.path().join("lib");
        assert_eq!(
            import_into(std::slice::from_ref(&src), &dst).unwrap().len(),
            1
        );
        assert!(import_into(&[src], &dst).is_ok());
        let bad = d.path().join("b.lcp");
        std::fs::write(&bad, "not xml").unwrap();
        assert!(import_into(&[bad], &dst).is_err());
    }
    /// The lens models of the profiles `profiles` holds at `now`, by file.
    fn lenses_at(profiles: &Profiles, now: std::time::Instant) -> Vec<(String, String)> {
        lenses_at_wall(profiles, now, SystemTime::now())
    }
    /// The lens models of the profiles `profiles` holds at `(now, wall)`, by file.
    fn lenses_at_wall(
        profiles: &Profiles,
        now: std::time::Instant,
        wall: SystemTime,
    ) -> Vec<(String, String)> {
        let library = profiles
            .0
            .cache
            .current_at(&profiles.0.dirs, None, now, wall);
        let mut out: Vec<(String, String)> = library
            .profiles
            .iter()
            .map(|p| (p.filename.clone(), p.lens_model.clone()))
            .collect();
        out.sort();
        out
    }
    fn lens_file(model: &str) -> String {
        test_profile("SONY", model, &format!("Adobe ({model})"), 0.01, -0.1)
    }
    /// A profile added, renamed over another or removed, as imports and
    /// editors' saves land, is seen by the next photo opened, however soon.
    #[test]
    fn a_profile_added_renamed_over_or_removed_is_seen_at_once() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("lens-profiles");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a.lcp"), lens_file("A")).unwrap();
        let profiles = Profiles::in_data_dirs(&[d.path().to_path_buf()]);
        let now = std::time::Instant::now();
        let one = |f: &str, m: &str| (f.to_string(), format!("SONY {m}"));
        assert_eq!(lenses_at(&profiles, now), [one("a.lcp", "A")]);

        let imported = import_each(&[write_source(&d, "b.lcp", "B")], &dir);
        assert_eq!(imported.imported.len(), 1, "{:?}", imported.refused);
        assert_eq!(
            lenses_at(&profiles, now),
            [one("a.lcp", "A"), one("b.lcp", "B")]
        );

        // Saved as a new file renamed over the old one.
        std::fs::write(dir.join("a.lcp.tmp"), lens_file("A2")).unwrap();
        std::fs::rename(dir.join("a.lcp.tmp"), dir.join("a.lcp")).unwrap();
        assert_eq!(
            lenses_at(&profiles, now),
            [one("a.lcp", "A2"), one("b.lcp", "B")]
        );

        std::fs::remove_file(dir.join("b.lcp")).unwrap();
        assert_eq!(lenses_at(&profiles, now), [one("a.lcp", "A2")]);
    }
    /// Sets the modification time of the folder `dir`.
    #[cfg(unix)]
    fn set_folder_modified(dir: &Path, time: SystemTime) {
        std::fs::File::open(dir)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }
    /// A profile added within the tick of the folder's clock its last change
    /// fell in leaves the folder's time as it was: Windows' clock ticks every
    /// ~15.6 ms, FAT's every two seconds. It is still seen at once.
    #[cfg(unix)]
    #[test]
    fn a_profile_added_within_the_folder_clocks_tick_is_seen_at_once() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("lens-profiles");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a.lcp"), lens_file("A")).unwrap();
        let profiles = Profiles::in_data_dirs(&[d.path().to_path_buf()]);
        let now = std::time::Instant::now();
        assert_eq!(lenses_at(&profiles, now).len(), 1);
        let tick = std::fs::metadata(&dir).unwrap().modified().unwrap();
        std::fs::write(dir.join("b.lcp"), lens_file("B")).unwrap();
        set_folder_modified(&dir, tick);
        assert_eq!(lenses_at(&profiles, now).len(), 2);
    }
    /// In a folder whose time has settled (so the fast path is active), a
    /// profile added, renamed over another or removed moves the folder's time
    /// and leaves the fast path at once.
    #[cfg(unix)]
    #[test]
    fn a_settled_folder_sees_a_profile_added_renamed_over_or_removed_at_once() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("lens-profiles");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a.lcp"), lens_file("A")).unwrap();
        let profiles = Profiles::in_data_dirs(&[d.path().to_path_buf()]);
        let now = std::time::Instant::now();
        let one = |f: &str, m: &str| (f.to_string(), format!("SONY {m}"));
        let settle = || {
            set_folder_modified(&dir, SystemTime::now() - Duration::from_secs(10));
        };

        settle();
        assert_eq!(lenses_at(&profiles, now), [one("a.lcp", "A")]);
        assert!(profiles.0.cache.lock().entry.as_ref().unwrap().settled);

        let imported = import_each(&[write_source(&d, "b.lcp", "B")], &dir);
        assert_eq!(imported.imported.len(), 1, "{:?}", imported.refused);
        assert_eq!(
            lenses_at(&profiles, now),
            [one("a.lcp", "A"), one("b.lcp", "B")]
        );

        settle();
        assert_eq!(
            lenses_at(&profiles, now),
            [one("a.lcp", "A"), one("b.lcp", "B")]
        );
        assert!(profiles.0.cache.lock().entry.as_ref().unwrap().settled);
        std::fs::write(dir.join("a.lcp.tmp"), lens_file("A2")).unwrap();
        std::fs::rename(dir.join("a.lcp.tmp"), dir.join("a.lcp")).unwrap();
        assert_eq!(
            lenses_at(&profiles, now),
            [one("a.lcp", "A2"), one("b.lcp", "B")]
        );

        settle();
        assert_eq!(
            lenses_at(&profiles, now),
            [one("a.lcp", "A2"), one("b.lcp", "B")]
        );
        assert!(profiles.0.cache.lock().entry.as_ref().unwrap().settled);
        std::fs::remove_file(dir.join("b.lcp")).unwrap();
        assert_eq!(lenses_at(&profiles, now), [one("a.lcp", "A2")]);
    }
    /// Once a folder's modification time has settled, an unchanged folder time
    /// hits the fast path until [`LibraryCache::RECHECK`], when a profile
    /// rewritten in place is seen.
    #[test]
    fn a_profile_rewritten_in_place_is_seen_after_the_recheck() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("lens-profiles");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a.lcp"), lens_file("A")).unwrap();
        let profiles = Profiles::in_data_dirs(&[d.path().to_path_buf()]);
        let now = std::time::Instant::now();
        let settled_wall = SystemTime::now() + LibraryCache::SETTLED + Duration::from_secs(1);
        assert_eq!(lenses_at_wall(&profiles, now, settled_wall)[0].1, "SONY A");
        std::fs::write(dir.join("a.lcp"), lens_file("A, rewritten")).unwrap();
        // Still inside the recheck window with an unchanged folder time: fast path.
        assert_eq!(lenses_at_wall(&profiles, now, settled_wall)[0].1, "SONY A");
        assert_eq!(
            lenses_at_wall(&profiles, now + LibraryCache::RECHECK, settled_wall)[0].1,
            "SONY A, rewritten"
        );
    }
    /// [`Profiles::invalidate`] forces the next read past a settled folder-time
    /// fast path without waiting for [`LibraryCache::RECHECK`].
    #[test]
    fn invalidate_forces_a_rescan_past_a_settled_cache() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("lens-profiles");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("a.lcp"), lens_file("A")).unwrap();
        let profiles = Profiles::in_data_dirs(&[d.path().to_path_buf()]);
        let now = std::time::Instant::now();
        let settled_wall = SystemTime::now() + LibraryCache::SETTLED + Duration::from_secs(1);
        assert_eq!(lenses_at_wall(&profiles, now, settled_wall)[0].1, "SONY A");
        std::fs::write(dir.join("a.lcp"), lens_file("A, invalidated")).unwrap();
        assert_eq!(lenses_at_wall(&profiles, now, settled_wall)[0].1, "SONY A");
        profiles.invalidate();
        assert_eq!(
            lenses_at_wall(&profiles, now, settled_wall)[0].1,
            "SONY A, invalidated"
        );
    }
    fn write_source(d: &tempfile::TempDir, name: &str, model: &str) -> PathBuf {
        let path = d.path().join(name);
        std::fs::write(&path, lens_file(model)).unwrap();
        path
    }
    #[test]
    fn library_stamp_follows_files_replaced_in_place() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("a.lcp");
        std::fs::write(&file, SAMPLE).unwrap();
        let dirs = [d.path().to_path_buf()];
        let before = stamp(&dirs);
        std::fs::write(&file, format!("{SAMPLE} ")).unwrap();
        assert_ne!(stamp(&dirs), before);
    }
}

#[path = "lcp_index.rs"]
mod index;

#[cfg(test)]
#[path = "lcp_index_tests.rs"]
mod index_tests;

#[cfg(test)]
#[path = "lcp_normalization_tests.rs"]
mod normalization_tests;

#[cfg(test)]
#[path = "lcp_vignette_tests.rs"]
mod vignette_tests;
