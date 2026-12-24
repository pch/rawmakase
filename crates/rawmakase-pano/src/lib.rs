//! Photo Merge › Panorama (docs/panorama.md): the geometry of a set of
//! overlapping RAWs taken by turning the camera. Each frame is reduced to a
//! proxy (`proxy`), its features are found (`sift`) and matched with the
//! other frames' (`matching`), and each pair's matches are checked against
//! one homography (`ransac`). Frames taken from one place (a burst, or the
//! exposures of a bracket) become one camera position, which keeps its
//! sharpest frame of each exposure. One rotation per position and the focal
//! length are solved from all pairs at once (`solve`); then the horizon is
//! straightened and the panorama's projection and canvas chosen
//! (`projection`).
//!
//! A window shows a solve before it is stitched (`preview`, `picture`): the
//! frames' outlines, Auto Crop as near as they tell, and a picture stitched
//! from small copies of the frames.
//!
//! It never depends on the catalog, export, the app, the GUI or inference
//! (`scripts/deps-crates.txt`).
#![forbid(unsafe_code)]

mod crop;
mod gpu;
mod linalg;
mod matching;
mod picture;
mod preview;
mod projection;
mod proxy;
mod random;
mod ransac;
mod render;
mod scratch;
mod seams;
mod sift;
mod solve;
mod stitch;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

pub use picture::{Picture, Thumbnail};
pub use projection::Projection;
pub use stitch::{
    SMALL_EDGE, SmallImage, StitchOptions, StitchStage, Stitched, stitch, stitch_solved,
};

use linalg::M3;
use proxy::Proxy;
use rawmakase_cancel::Cancel;
use rawmakase_decode::photo;
use rawmakase_model::camera_data::{Demosaic, Metadata};
use rayon::prelude::*;
use std::path::{Path, PathBuf};

/// The most features kept per frame.
const FEATURES: usize = 2000;
/// Frames this many apart in the order given, or fewer, are matched to find
/// which were taken from one place: a burst and the other exposures of a
/// bracket follow one another.
const NEIGHBOURS: usize = 6;
/// Two frames whose homography moves no corner further than this fraction
/// of the frame's shorter side were taken from one place. A bracket shot by
/// hand is re-aimed by a degree or so between its exposures (about 3% of a
/// 40 mm portrait frame's width on the Seoul set); neighbouring places of a
/// panorama are a fifth of a frame or more apart.
const SAME_PLACE: f64 = 0.1;
/// RANSAC's inlier threshold and the adjustment's Huber threshold, in proxy
/// pixels.
const THRESHOLD: f64 = 3.;
const HUBER: f64 = 2.;
/// The solve is refused when half the matches stay further than this from
/// where the cameras put them, in proxy pixels.
const MAX_MEDIAN: f64 = 1.5;

/// How to solve, captured with the inputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub demosaic: Demosaic,
    /// The projection asked for; `None` chooses one by the field of view.
    pub projection: Option<Projection>,
    /// An HDR panorama: each place's exposures are merged by Merge to HDR
    /// before they are stitched, so a place is solved with the frame its
    /// bracket is aligned to.
    pub hdr: bool,
}

/// Where a solve is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Decoding the `n`th photo and finding its features.
    Decode(usize),
    /// Matching pairs of photos.
    Match,
    /// Solving the cameras.
    Solve,
}

/// What the solve found of one photo.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    pub name: String,
    /// log2(t · ISO / N²): higher is brighter.
    pub ev: f64,
    /// Its camera position, `None` when it overlaps none of the others.
    pub position: Option<usize>,
    /// Whether it is the frame its position keeps for its exposure: the
    /// sharpest of a burst.
    pub kept: bool,
    pub features: usize,
}

/// One place the camera was turned to.
#[derive(Clone, Debug, PartialEq)]
pub struct Position {
    /// The photos taken there, in the order given.
    pub shots: Vec<usize>,
    /// The photo its rotation was solved with.
    pub reference: usize,
    /// Where it points in the straightened panorama, and its roll, in
    /// degrees: longitude (right positive), latitude (down positive), roll.
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
    /// What its reference photo's samples are multiplied by to match the
    /// others' exposure, measured on the overlaps; the largest is 1 (the
    /// place exposed least), so no sample grows.
    pub gain: f64,
}

/// The geometry of a panorama.
#[derive(Clone, Debug, PartialEq)]
pub struct Solution {
    pub shots: Vec<Shot>,
    pub positions: Vec<Position>,
    /// The focal length, in the full frames' pixels, and whether the EXIF's
    /// started it (and held it as a prior) rather than the matches.
    pub focal: f64,
    pub focal_from_exif: bool,
    /// The radial distortion solved for the frames, k₀ and k₁ over half the
    /// frame's diagonal (`docs/panorama.md`): the frames aren't
    /// lens-corrected yet.
    pub distortion: [f64; 2],
    /// The matches' root-mean-square and median distance from where the
    /// solved cameras put them, in the full frames' pixels.
    pub rms: f64,
    pub median: f64,
    /// The pair whose matches the cameras fit worst: its median distance and
    /// the two photos.
    pub worst: Option<(f64, String, String)>,
    pub projection: Projection,
    /// Longitudes and latitudes the frames cover, in degrees.
    pub extent: [[f64; 2]; 2],
    /// The canvas at full resolution, in pixels.
    pub canvas: [u64; 2],
    /// Each place's straightened rotation, the lens and where the canvas's
    /// top left corner falls in the projection: what the stitch needs.
    pub(crate) rotations: Vec<M3>,
    pub(crate) lens: solve::Lens,
    pub(crate) origin: [f64; 2],
    /// Each place's frame size, upright, in full-frame pixels.
    pub(crate) sizes: Vec<[u32; 2]>,
    /// For each place, the homography from its reference photo's positions
    /// to each of its photos' (as [`Position::shots`] lists them; centred
    /// upright full-frame pixels), from the matches between photos taken
    /// there: how an HDR place's bracket is aligned. `None` for a photo no
    /// match reaches.
    pub(crate) within: Vec<Vec<Option<M3>>>,
    /// For each place of an HDR solve, each of its photos' exposure in
    /// stops over its reference photo, as [`Position::shots`] lists them:
    /// the step each photo's EXIF step was measured at, the median over
    /// every place's photos that share that EXIF step (`exposures`), so a
    /// bracket taken at every place merges alike at every place. `None`
    /// without HDR, or for a place with one exposure.
    pub(crate) exposures: Vec<Option<Vec<f64>>>,
}

/// Why a solve failed.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    Cancelled,
    /// Fewer than two photos.
    TooFew,
    /// A photo could not be read or decoded.
    Unreadable {
        photo: String,
        why: String,
    },
    /// A photo is given twice, or differs from the first in its camera, size,
    /// lens or focal length.
    Mismatched {
        photo: String,
        why: &'static str,
    },
    /// These photos overlap none of the others: nothing is solved.
    NoOverlap(Vec<String>),
    /// The matches don't agree with any one set of cameras turning about a
    /// point.
    Unsolved(String),
    /// The canvas, in pixels, is longer than a panorama's side may be, or
    /// larger than a DNG of half-precision samples can hold.
    TooLarge([u64; 2]),
    /// A file couldn't be written: the DNG, or the scratch store.
    Write {
        path: PathBuf,
        why: String,
    },
    /// The stitch's DNG couldn't be made of what it rendered.
    Encode(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Merge to Panorama was cancelled"),
            Self::TooFew => f.write_str("A panorama needs two photos or more"),
            Self::Unreadable { photo, why } => write!(f, "{photo} can't be read: {why}"),
            Self::Mismatched { photo, why } => write!(f, "{photo} {why}"),
            Self::NoOverlap(photos) => write!(
                f,
                "{} {} overlap the other photos",
                photos.join(", "),
                if photos.len() == 1 {
                    "doesn't"
                } else {
                    "don't"
                }
            ),
            Self::Unsolved(why) => write!(f, "The photos can't be stitched: {why}"),
            Self::TooLarge([w, h]) => write!(
                f,
                "The panorama would be {w} × {h} pixels, too large to write"
            ),
            Self::Write { path, why } => write!(f, "{} couldn't be written: {why}", path.display()),
            Self::Encode(why) => write!(f, "The panorama's DNG couldn't be made: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// How far a photo's EXIF focal length may be from the first photo's, as a
/// fraction of it: the one lens the solve fits can't serve both.
const MAX_FOCAL_OFF: f64 = 0.02;

/// A photo ready for the solve: its proxy, features and what its EXIF says.
struct Input {
    name: String,
    proxy: Proxy,
    features: sift::Features,
    ev: f64,
    sharpness: f64,
    /// The EXIF focal length, in millimetres and in 35 mm terms (0 unknown).
    focal_mm: f64,
    focal_35mm: f64,
    /// The EXIF focal length in pixels, by the focal plane's resolution.
    focal_px: Option<f64>,
}

/// Solves the panorama of the photos at `paths`, reporting each [`Stage`]
/// to `progress`. Decodes four photos at a time, at half size.
pub fn solve(
    paths: &[PathBuf],
    options: &Options,
    progress: &(dyn Fn(Stage) + Sync),
    cancel: Cancel<'_>,
) -> Result<Solution, Error> {
    if paths.len() < 2 {
        return Err(Error::TooFew);
    }
    // The same photo twice would be stitched as a burst of itself.
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        if !seen.insert(std::fs::canonicalize(path).unwrap_or_else(|_| path.clone())) {
            return Err(Error::Mismatched {
                photo: name(path),
                why: "is given twice",
            });
        }
    }
    // Half-size frames are small: four decode at a time.
    const AT_ONCE: usize = 4;
    let mut read_in = Vec::with_capacity(paths.len());
    for (chunk, group) in paths.chunks(AT_ONCE).enumerate() {
        let results: Vec<Result<(Input, Metadata), Error>> = group
            .par_iter()
            .enumerate()
            .map(|(k, path)| {
                progress(Stage::Decode(chunk * AT_ONCE + k));
                read(path, options.demosaic, cancel)
            })
            .collect();
        for r in results {
            read_in.push(r?);
        }
    }
    let mut inputs = Vec::with_capacity(paths.len());
    let mut first: Option<Camera> = None;
    for (input, m) in read_in {
        let camera = Camera {
            make: m.make,
            model: m.model,
            size: input.proxy.full,
            lens: m.lens_model,
            focal_mm: input.focal_mm,
        };
        match &first {
            None => first = Some(camera),
            Some(first) => {
                if let Some(why) = first.unlike(&camera) {
                    return Err(Error::Mismatched {
                        photo: input.name,
                        why,
                    });
                }
            }
        }
        inputs.push(input);
    }
    solve_inputs(inputs, options.projection, options.hdr, progress, cancel)
}

/// What a panorama's photos must share, as their files say: the solve fits one
/// camera and one lens to them all.
struct Camera {
    make: String,
    model: String,
    size: [u32; 2],
    lens: String,
    /// In millimetres, 0 unknown.
    focal_mm: f64,
}

impl Camera {
    /// How `other` differs from this camera, said of its photo; `None` when it
    /// doesn't. An unknown lens or focal length differs from none.
    fn unlike(&self, other: &Camera) -> Option<&'static str> {
        if (&self.make, &self.model) != (&other.make, &other.model) {
            return Some("is from another camera");
        }
        if other.size != self.size && other.size != [self.size[1], self.size[0]] {
            return Some("is of another size");
        }
        if !self.lens.is_empty() && !other.lens.is_empty() && self.lens != other.lens {
            return Some("was taken with another lens");
        }
        if self.focal_mm > 0.
            && other.focal_mm > 0.
            && (other.focal_mm / self.focal_mm - 1.).abs() > MAX_FOCAL_OFF
        {
            return Some("was taken at another focal length");
        }
        None
    }
}

/// The photo at `path` decoded at half size (all the proxy needs, at a
/// fraction of the demosaic's cost), reduced to its proxy and its features
/// found.
fn read(path: &Path, demosaic: Demosaic, cancel: Cancel<'_>) -> Result<(Input, Metadata), Error> {
    // A half-size frame has no demosaic to choose; the stitch decodes the
    // frames it keeps again with `demosaic`.
    let Demosaic::Rawmakase = demosaic;
    let name = name(path);
    let frame = photo::open(path, &photo::LensProfiles::none())
        .and_then(|raw| raw.develop_frame_half(cancel));
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let frame = frame.map_err(|e| Error::Unreadable {
        photo: name.clone(),
        why: e.to_string(),
    })?;
    let m = &frame.metadata;
    // The full-size frame is the half one's blocks, a side one shorter where
    // it was odd: the decoded size when that is what it says.
    let full = [(frame.width, m.width), (frame.height, m.height)].map(|(half, decoded)| {
        if decoded == 2 * half || decoded + 1 == 2 * half {
            decoded
        } else {
            2 * half
        }
    });
    let proxy = Proxy::new(
        frame.width as usize,
        frame.height as usize,
        &frame.pixels,
        &frame.clipped,
        proxy::turns(m.flip),
        full,
    );
    let ev = exposure(m);
    let (focal_mm, focal_35mm) = (f64::from(m.focal), f64::from(m.focal_35mm));
    let focal_px = photo::camera_exif(path)
        .and_then(|exif| pixels_per_mm(&exif))
        .filter(|_| focal_mm > 0.)
        .map(|per_mm| focal_mm * per_mm);
    let metadata = frame.metadata;
    let log = proxy.log();
    let features = sift::detect(&log, proxy.width, proxy.height, FEATURES);
    let sharpness = sharpness(&log, &proxy);
    Ok((
        Input {
            name,
            proxy,
            features,
            ev,
            sharpness,
            focal_mm,
            focal_35mm,
            focal_px,
        },
        metadata,
    ))
}

/// The sensor's pixels per millimetre across, from EXIF's
/// FocalPlaneXResolution and its unit (inches unless it says centimetres or
/// millimetres). Cameras state it for the full image width, as the R5's
/// 5773 per inch (4.40 µm pixels) is.
fn pixels_per_mm(exif: &rawmakase_interop::exif::CameraExif) -> Option<f64> {
    const RESOLUTION: u16 = 0xa20e;
    const UNIT: u16 = 0xa210;
    let resolution = exif.get(RESOLUTION)?.number()?;
    let mm = match exif.get(UNIT).and_then(|f| f.number()) {
        Some(3.) => 10.,
        Some(4.) => 1.,
        _ => 25.4,
    };
    (resolution > 0. && resolution.is_finite()).then_some(resolution / mm)
}

/// log2(t · ISO / N²), from what the EXIF records (0 for what it doesn't).
fn exposure(m: &Metadata) -> f64 {
    let t = f64::from(m.shutter);
    let iso = f64::from(m.iso);
    let n = f64::from(m.aperture);
    let mut ev = 0.;
    if t > 0. {
        ev += t.log2();
    }
    if iso > 0. {
        ev += iso.log2();
    }
    if n > 0. {
        ev -= 2. * n.log2();
    }
    ev
}

/// How sharp a frame is: the mean square of the Laplacian of its log proxy,
/// halved first so noise counts less than detail, over what isn't clipped.
fn sharpness(log: &[f32], p: &Proxy) -> f64 {
    let (w, h) = (p.width / 2, p.height / 2);
    if w < 3 || h < 3 {
        return 0.;
    }
    let at = |x: usize, y: usize| {
        let (x, y) = (2 * x, 2 * y);
        let i = y * p.width + x;
        (log[i] + log[i + 1] + log[i + p.width] + log[i + p.width + 1]) / 4.
    };
    let clipped = |x: usize, y: usize| p.clipped[2 * y * p.width + 2 * x];
    let mut sum = 0f64;
    let mut n = 0usize;
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            if clipped(x, y) {
                continue;
            }
            let l = at(x - 1, y) + at(x + 1, y) + at(x, y - 1) + at(x, y + 1) - 4. * at(x, y);
            sum += f64::from(l * l);
            n += 1;
        }
    }
    if n == 0 { 0. } else { sum / n as f64 }
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// The verified pair of photos `a` and `b`, if they overlap.
fn pair(inputs: &[Input], a: usize, b: usize) -> Option<solve::Link> {
    let (fa, fb) = (&inputs[a].features, &inputs[b].features);
    let matches = matching::matches(fa, fb);
    let (pa, pb) = (&inputs[a].proxy, &inputs[b].proxy);
    let ua: Vec<[f64; 2]> = matches
        .iter()
        .map(|m| {
            let k = fa.points[m.0];
            pa.centred(f64::from(k.x) + 0.5, f64::from(k.y) + 0.5)
        })
        .collect();
    let ub: Vec<[f64; 2]> = matches
        .iter()
        .map(|m| {
            let k = fb.points[m.1];
            pb.centred(f64::from(k.x) + 0.5, f64::from(k.y) + 0.5)
        })
        .collect();
    let threshold = THRESHOLD * pa.scale.max(pb.scale);
    let fit = ransac::fit(&ua, &ub, threshold, (a * 7919 + b) as u64)?;
    Some(solve::Link {
        a,
        b,
        h: fit.h,
        matches: fit.inliers.iter().map(|&i| (ua[i], ub[i])).collect(),
    })
}

/// Whether the link's homography leaves the frame where it was: the photos
/// were taken from one place.
fn same_place(link: &solve::Link, size: [u32; 2]) -> bool {
    let (w, h) = (f64::from(size[0]) / 2., f64::from(size[1]) / 2.);
    let short = 2. * w.min(h);
    [[-w, -h], [w, -h], [w, h], [-w, h]].iter().all(|c| {
        ransac::map(&link.h, *c).is_some_and(|m| {
            ((m[0] - c[0]).powi(2) + (m[1] - c[1]).powi(2)).sqrt() < SAME_PLACE * short
        })
    })
}

/// A union–find of photos taken from one place.
fn find(parent: &mut [usize], i: usize) -> usize {
    let mut r = i;
    while parent[r] != r {
        r = parent[r];
    }
    let mut i = i;
    while parent[i] != r {
        let next = parent[i];
        parent[i] = r;
        i = next;
    }
    r
}

fn solve_inputs(
    inputs: Vec<Input>,
    projection: Option<Projection>,
    hdr: bool,
    progress: &(dyn Fn(Stage) + Sync),
    cancel: Cancel<'_>,
) -> Result<Solution, Error> {
    let n = inputs.len();
    progress(Stage::Match);
    // Neighbours in the order given: which photos were taken from one place.
    let near: Vec<(usize, usize)> = (0..n)
        .flat_map(|a| (a + 1..n.min(a + 1 + NEIGHBOURS)).map(move |b| (a, b)))
        .collect();
    let near_links: Vec<Option<solve::Link>> = near
        .par_iter()
        .map(|&(a, b)| {
            if cancel.is_cancelled() {
                None
            } else {
                pair(&inputs, a, b)
            }
        })
        .collect();
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let mut parent: Vec<usize> = (0..n).collect();
    for l in near_links.iter().flatten() {
        if same_place(l, inputs[l.a].proxy.full) {
            let (ra, rb) = (find(&mut parent, l.a), find(&mut parent, l.b));
            parent[ra.max(rb)] = ra.min(rb);
        }
    }
    let mut places: Vec<Vec<usize>> = Vec::new();
    let mut place_of = vec![usize::MAX; n];
    for i in 0..n {
        let root = find(&mut parent, i);
        if place_of[root] == usize::MAX {
            place_of[root] = places.len();
            places.push(Vec::new());
        }
        place_of[i] = place_of[root];
        places[place_of[i]].push(i);
    }
    // Each place keeps its sharpest photo of each exposure; the kept photo
    // with the most features stands for the place in the solve.
    let mut kept = vec![false; n];
    let mut reference = Vec::with_capacity(places.len());
    for shots in &places {
        let mut exposures: Vec<(f64, usize)> = Vec::new();
        for &s in shots {
            match exposures
                .iter_mut()
                .find(|(ev, _)| (ev - inputs[s].ev).abs() < 0.1)
            {
                Some(e) => {
                    if inputs[s].sharpness > inputs[e.1].sharpness {
                        e.1 = s;
                    }
                }
                None => exposures.push((inputs[s].ev, s)),
            }
        }
        for (_, s) in &exposures {
            kept[*s] = true;
        }
        let best = if hdr && exposures.len() > 1 {
            // The frame Merge to HDR aligns the place's bracket to, so the
            // merged frame has the rotation solved for it.
            exposures.sort_by(|a, b| a.0.total_cmp(&b.0));
            let evs: Vec<f64> = exposures.iter().map(|(ev, _)| *ev).collect();
            exposures[rawmakase_hdr_merge::bracket::reference(&evs)].1
        } else {
            exposures
                .iter()
                .map(|(_, s)| *s)
                .max_by_key(|s| inputs[*s].features.points.len())
                .unwrap_or(shots[0])
        };
        reference.push(best);
    }
    // The places' references matched with each other, reusing the pairs
    // already matched.
    let m = places.len();
    let known: std::collections::HashMap<(usize, usize), Option<solve::Link>> =
        near.iter().copied().zip(near_links).collect();
    let within: Vec<Vec<Option<M3>>> = places
        .iter()
        .zip(&reference)
        .map(|(shots, &r)| within_place(shots, r, &known))
        .collect();
    let exposures = if hdr {
        exposures(&inputs, &places, &reference, &kept, &known)
    } else {
        vec![None; places.len()]
    };
    let wanted: Vec<(usize, usize)> = (0..m)
        .flat_map(|a| (a + 1..m).map(move |b| (a, b)))
        .collect();
    let links: Vec<solve::Link> = wanted
        .par_iter()
        .filter_map(|&(a, b)| {
            if cancel.is_cancelled() {
                return None;
            }
            let (ra, rb) = (reference[a], reference[b]);
            let key = (ra.min(rb), ra.max(rb));
            let link = match known.get(&key) {
                Some(l) => l.clone(),
                None => pair(&inputs, key.0, key.1),
            }?;
            // In places' terms, `a` first.
            let link = if link.a == ra {
                solve::Link { a, b, ..link }
            } else {
                let h = linalg::invert(&link.h)?;
                solve::Link {
                    a,
                    b,
                    h,
                    matches: link.matches.iter().map(|(p, q)| (*q, *p)).collect(),
                }
            };
            Some(link)
        })
        .collect();
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    progress(Stage::Solve);
    // The largest set of places the links join.
    let mut group: Vec<usize> = (0..m).collect();
    for l in &links {
        let (ga, gb) = (find(&mut group, l.a), find(&mut group, l.b));
        group[ga.max(gb)] = ga.min(gb);
    }
    let mut sizes = vec![0usize; m];
    for p in 0..m {
        sizes[find(&mut group, p)] += 1;
    }
    let main = (0..m).max_by_key(|&p| sizes[p]).unwrap_or(0);
    let in_main: Vec<bool> = (0..m).map(|p| find(&mut group, p) == main).collect();
    if in_main.iter().filter(|b| **b).count() < 2 {
        return Err(Error::NoOverlap(
            inputs.iter().map(|i| i.name.clone()).collect(),
        ));
    }
    let left_out: Vec<String> = (0..m)
        .filter(|p| !in_main[*p])
        .flat_map(|p| places[p].iter().map(|&s| inputs[s].name.clone()))
        .collect();
    if !left_out.is_empty() {
        return Err(Error::NoOverlap(left_out));
    }
    let scale = inputs.iter().map(|i| i.proxy.scale).fold(1., f64::max);
    // The focal length: the EXIF's in pixels where the camera states its
    // focal plane, also as the adjustment's prior; else the median of what
    // the links' homographies imply; else the EXIF's in 35 mm terms.
    let prior = inputs[reference[0]].focal_px;
    let mut estimates: Vec<f64> = links
        .iter()
        .filter(|l| !same_place(l, inputs[reference[l.a]].proxy.full))
        .flat_map(|l| ransac::focals(&l.h))
        .collect();
    estimates.sort_by(f64::total_cmp);
    let (focal, from_exif) = match prior {
        Some(f) => (f, true),
        None if !estimates.is_empty() => (estimates[estimates.len() / 2], false),
        None => (
            exif_focal(&inputs[reference[0]]).ok_or_else(|| {
                Error::Unsolved("the focal length is unknown and can't be measured".into())
            })?,
            true,
        ),
    };
    let start = solve::initial(m, &links, focal)
        .ok_or_else(|| Error::Unsolved("the overlaps don't join every photo".into()))?;
    let fixed = (0..m)
        .find(|&i| solve::angle(&start[i], &linalg::IDENTITY) < 1e-12)
        .unwrap_or(0);
    let [w, h] = inputs[reference[0]].proxy.full.map(f64::from);
    let lens = solve::Lens {
        focal,
        k: [0.; 2],
        radius: (w * w + h * h).sqrt() / 2.,
    };
    let cameras = solve::adjust(start, lens, prior, &links, fixed, HUBER * scale);
    if cameras.median > MAX_MEDIAN * scale {
        return Err(Error::Unsolved(format!(
            "the photos disagree by {:.1} pixels after the solve",
            cameras.median
        )));
    }
    let worst = solve::link_errors(&cameras, &links)
        .into_iter()
        .zip(&links)
        .map(|(e, l)| {
            (
                e,
                inputs[reference[l.a]].name.clone(),
                inputs[reference[l.b]].name.clone(),
            )
        })
        .max_by(|a, b| a.0.total_cmp(&b.0));
    let g = projection::straighten(&cameras.rotations);
    let rotations = projection::straightened(&cameras.rotations, &g);
    let sizes: Vec<[u32; 2]> = reference.iter().map(|&r| inputs[r].proxy.full).collect();
    let gains = gains(&inputs, &reference, &links, fixed);
    let layout = lay_out(projection, &rotations, cameras.lens.focal, &sizes)?;
    let positions = places
        .iter()
        .zip(&reference)
        .zip(&rotations)
        .zip(&gains)
        .map(|(((shots, &reference), r), &gain)| {
            let [yaw, pitch, roll] = angles(r);
            Position {
                shots: shots.clone(),
                reference,
                yaw,
                pitch,
                roll,
                gain,
            }
        })
        .collect();
    let shots = inputs
        .iter()
        .enumerate()
        .map(|(i, input)| Shot {
            name: input.name.clone(),
            ev: input.ev,
            position: Some(place_of[i]),
            kept: kept[i],
            features: input.features.points.len(),
        })
        .collect();
    Ok(Solution {
        shots,
        positions,
        focal: cameras.lens.focal,
        focal_from_exif: from_exif,
        distortion: cameras.lens.k,
        rms: cameras.rms,
        median: cameras.median,
        worst,
        projection: layout.projection,
        extent: layout.extent,
        canvas: layout.canvas,
        rotations,
        lens: cameras.lens,
        origin: layout.origin,
        sizes,
        within,
        exposures,
    })
}

/// Where straightened frames fall in a projection: the one asked for, or
/// the one chosen by their field of view.
pub(crate) struct Layout {
    pub(crate) projection: Projection,
    /// In degrees, as [`Solution::extent`].
    pub(crate) extent: [[f64; 2]; 2],
    pub(crate) canvas: [u64; 2],
    pub(crate) origin: [f64; 2],
}

/// The layout of frames turned by `rotations`, `sizes` pixels at focal
/// length `f`, in `projection` (`None` chooses one); an error when they span
/// too wide a field for it.
pub(crate) fn lay_out(
    projection: Option<Projection>,
    rotations: &[M3],
    f: f64,
    sizes: &[[u32; 2]],
) -> Result<Layout, Error> {
    let extent = projection::extent(rotations, f, sizes);
    let projection = projection.unwrap_or_else(|| projection::choose(extent));
    let (canvas, origin) =
        projection::canvas(projection, rotations, f, sizes).ok_or_else(|| {
            Error::Unsolved(format!(
                "the photos span too wide a field for the {} projection",
                projection.name()
            ))
        })?;
    Ok(Layout {
        projection,
        extent: extent.map(|r| r.map(f64::to_degrees)),
        canvas,
        origin,
    })
}

/// Each of `shots`' homography from `reference`'s positions to its own, by
/// the matched pairs among them in `known`, chained from the reference
/// outwards (breadth first) where two weren't matched directly.
fn within_place(
    shots: &[usize],
    reference: usize,
    known: &std::collections::HashMap<(usize, usize), Option<solve::Link>>,
) -> Vec<Option<M3>> {
    let mut found: std::collections::HashMap<usize, M3> = std::collections::HashMap::new();
    found.insert(reference, linalg::IDENTITY);
    let mut queue = std::collections::VecDeque::from([reference]);
    while let Some(a) = queue.pop_front() {
        let from_reference = found[&a];
        for &b in shots {
            if found.contains_key(&b) {
                continue;
            }
            let key = (a.min(b), a.max(b));
            let Some(Some(link)) = known.get(&key) else {
                continue;
            };
            // The link maps its first photo's positions to its second's.
            let step = if link.a == a {
                Some(link.h)
            } else {
                linalg::invert(&link.h)
            };
            if let Some(step) = step {
                found.insert(b, linalg::mul(&step, &from_reference));
                queue.push_back(b);
            }
        }
    }
    shots.iter().map(|s| found.get(s).copied()).collect()
}

/// Each place's gain: what its reference photo's linear samples are
/// multiplied by so that every overlap agrees (Brown & Lowe 2007, §6, in
/// logarithms, which makes it exact for exposures that differ by a factor):
/// each link's median log ratio of the two proxies' light at its matches
/// (both unclipped and above the noise), solved by least squares weighted by
/// their count, then scaled so the largest gain is 1 and no sample grows.
fn gains(inputs: &[Input], reference: &[usize], links: &[solve::Link], fixed: usize) -> Vec<f64> {
    let m = reference.len();
    // Unknowns: log gain of every place but `fixed`.
    let index = |p: usize| (p != fixed).then(|| if p < fixed { p } else { p - 1 });
    let n = m.saturating_sub(1);
    if n == 0 {
        return vec![1.; m];
    }
    let mut ata = vec![0f64; n * n];
    let mut atb = vec![0f64; n];
    for l in links {
        let (a, b) = (&inputs[reference[l.a]], &inputs[reference[l.b]]);
        let Some((d, w)) = log_ratio(a, b, l) else {
            continue;
        };
        // log g_a − log g_b = log(v_b / v_a).
        let row: Vec<(usize, f64)> = [(l.a, 1.), (l.b, -1.)]
            .into_iter()
            .filter_map(|(p, s)| index(p).map(|i| (i, s)))
            .collect();
        for &(i, si) in &row {
            atb[i] += w * si * d;
            for &(j, sj) in &row {
                ata[i * n + j] += w * si * sj;
            }
        }
    }
    // A place no measured link reaches, alone or with others, takes the gain
    // its EXIF exposure gives against the fixed place's: a photo exposed a
    // stop more holds twice the light, so its gain is half. The pull is too
    // weak to move a place that measured links reach.
    for p in (0..m).filter(|&p| p != fixed) {
        let i = index(p).expect("every place but the fixed one is unknown");
        let exif =
            -(inputs[reference[p]].ev - inputs[reference[fixed]].ev) * std::f64::consts::LN_2;
        ata[i * n + i] += 1e-6;
        atb[i] += 1e-6 * exif;
    }
    let logs = linalg::cholesky_solve(&ata, &atb, n).unwrap_or_else(|| vec![0.; n]);
    let g: Vec<f64> = (0..m)
        .map(|p| index(p).map_or(1., |i| logs[i].exp()))
        .collect();
    let top = g.iter().copied().fold(f64::MIN_POSITIVE, f64::max);
    g.into_iter().map(|v| v / top).collect()
}

/// Light below this, relative to white, is too noisy to compare.
const DARK: f32 = 0.002;

/// How far a bracket's measured step may be from its EXIF's, in stops:
/// Merge to HDR's own bound.
const MAX_STEP_OFF: f64 = 0.5;

/// The proxy's light at upright centred full-frame position `u`, `None`
/// outside it, clipped or too dark to compare.
fn light(input: &Input, u: [f64; 2]) -> Option<f32> {
    let p = &input.proxy;
    let x = (u[0] + f64::from(p.full[0]) / 2. - p.origin[0]) / p.scale;
    let y = (u[1] + f64::from(p.full[1]) / 2. - p.origin[1]) / p.scale;
    let (x, y) = (x.floor(), y.floor());
    if x < 0. || y < 0. || x >= p.width as f64 || y >= p.height as f64 {
        return None;
    }
    let i = y as usize * p.width + x as usize;
    (!p.clipped[i] && p.linear[i] > DARK).then_some(p.linear[i])
}

/// The median natural log of `b`'s light over `a`'s at `link`'s matches
/// (`a` its first photo), and how many matches it was taken over: `None`
/// for fewer than 8.
fn log_ratio(a: &Input, b: &Input, link: &solve::Link) -> Option<(f64, f64)> {
    let mut ratios: Vec<f64> = link
        .matches
        .iter()
        .filter_map(|(ua, ub)| {
            let (va, vb) = (light(a, *ua)?, light(b, *ub)?);
            Some(f64::from(vb / va).ln())
        })
        .collect();
    if ratios.len() < 8 {
        return None;
    }
    ratios.sort_by(f64::total_cmp);
    Some((ratios[ratios.len() / 2], ratios.len() as f64))
}

/// Each HDR place's photos' exposures in stops over its reference photo
/// ([`Solution::exposures`]). Each kept photo matched directly with its
/// reference is measured as [`gains`] measures places, by its proxy's light
/// over the reference's at their matches; every photo then takes the median
/// of the measured photos whose EXIF step is its own (within a tenth of a
/// stop), or its EXIF step when none was measured. A measurement more than
/// [`MAX_STEP_OFF`] from its EXIF step is left out. One place's measurement
/// alone can be off by half a stop in a dark scene, and its merged shadows,
/// which come from its brighter photo, would be that far from its
/// neighbours' at the seams; the same bracket at every place has the same
/// step.
fn exposures(
    inputs: &[Input],
    places: &[Vec<usize>],
    reference: &[usize],
    kept: &[bool],
    known: &std::collections::HashMap<(usize, usize), Option<solve::Link>>,
) -> Vec<Option<Vec<f64>>> {
    let step = |s: usize, r: usize| inputs[s].ev - inputs[r].ev;
    let mut measured: Vec<(f64, f64)> = Vec::new();
    for (shots, &r) in places.iter().zip(reference) {
        for &s in shots.iter().filter(|&&s| kept[s] && s != r) {
            let Some(Some(link)) = known.get(&(r.min(s), r.max(s))) else {
                continue;
            };
            let Some((d, _)) = log_ratio(&inputs[link.a], &inputs[link.b], link) else {
                continue;
            };
            // `d` is the link's second photo's over its first's.
            let stops = d / std::f64::consts::LN_2;
            let stops = if link.a == r { stops } else { -stops };
            // Merge to HDR refuses a step this far from the EXIF's; one
            // place's alone doesn't speak for the others.
            if (stops - step(s, r)).abs() <= MAX_STEP_OFF {
                measured.push((step(s, r), stops));
            }
        }
    }
    places
        .iter()
        .zip(reference)
        .map(|(shots, &r)| {
            if !shots.iter().any(|&s| kept[s] && step(s, r).abs() >= 0.1) {
                return None;
            }
            Some(
                shots
                    .iter()
                    .map(|&s| {
                        let nominal = step(s, r);
                        if nominal.abs() < 0.1 {
                            return 0.;
                        }
                        let mut alike: Vec<f64> = measured
                            .iter()
                            .filter(|(n, _)| (n - nominal).abs() < 0.1)
                            .map(|(_, m)| *m)
                            .collect();
                        alike.sort_by(f64::total_cmp);
                        alike.get(alike.len() / 2).copied().unwrap_or(nominal)
                    })
                    .collect(),
            )
        })
        .collect()
}

/// The focal length in pixels from the EXIF: by the 35 mm equivalent over
/// the frame's diagonal, else taking the sensor for full frame.
fn exif_focal(input: &Input) -> Option<f64> {
    let [w, h] = input.proxy.full.map(f64::from);
    let diagonal = (w * w + h * h).sqrt();
    let full_frame_diagonal = (36f64 * 36. + 24. * 24.).sqrt();
    let mm = if input.focal_35mm > 0. {
        input.focal_35mm
    } else {
        input.focal_mm
    };
    (mm > 0.).then_some(mm / full_frame_diagonal * diagonal)
}

/// A straightened camera's direction (longitude and latitude of its optical
/// axis) and roll, in degrees.
fn angles(r: &M3) -> [f64; 3] {
    let [x, y, z] = r[2];
    let yaw = x.atan2(z).to_degrees();
    let pitch = y.atan2((x * x + z * z).sqrt()).to_degrees();
    // The roll: how far the camera's x axis dips below the horizontal
    // through its optical axis, clockwise positive.
    let level = linalg::normalized([z, 0., -x]);
    let roll = r[0][1].atan2(linalg::dot(r[0], level)).to_degrees();
    [yaw, pitch, roll]
}

#[cfg(test)]
mod tests;
