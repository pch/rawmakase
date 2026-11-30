//! The stitch: the panorama solved ([`crate::solve()`]), each place's photo
//! decoded again at full size into a [`Scratch`] store, the canvas rendered a
//! band at a time ([`crate::render`]) straight into Merge to HDR's DNG writer
//! (`rawmakase_hdr_merge::encoded_bands`), and the DNG written where asked,
//! never over a file.
//!
//! The DNG holds linear camera RGB of half-precision samples, white balance
//! as the place nearest the median exposure was shot, its camera's color,
//! and a transparency mask where no frame reaches. Its samples are the
//! frames' times their places' gains, under [`rawmakase_hdr_merge::WHITE`]
//! for the sensor's white; BaselineExposure adds back what the median place's
//! gain took away, so the panorama renders at that place's brightness.

use crate::linalg::{self, M3};
use crate::render::{Camera, Canvas, band_cpu, regions};
use crate::scratch::{Frame, Scratch};
use crate::{Error, Options, Solution, Stage, proxy};
use rawmakase_cancel::Cancel;
use rawmakase_decode::photo;
use rawmakase_hdr_merge::{
    Band, Deghost, Encoded, FrameInput, MAX_BASELINE, MergeOptions, WHITE, camera_facts,
    encoded_bands, merge_light,
};
use rawmakase_interop::exif::CameraExif;
use rayon::prelude::*;
use std::path::PathBuf;

/// The most pixels a stitch writes: past this, half-precision samples would
/// likely compress past the 4 GiB TIFF's offsets reach.
const MAX_PIXELS: u64 = 1_200_000_000;

/// The longest side a stitch writes, Lightroom's panoramas' limit. It also
/// bounds a band: [`rawmakase_hdr_merge::TILE`] rows of this many pixels, about
/// half a gigabyte while they render on the CPU.
const MAX_EDGE: u64 = 65_000;

/// Whether a canvas of `w` × `h` pixels is within [`MAX_EDGE`] and
/// [`MAX_PIXELS`].
fn fits([w, h]: [u64; 2]) -> bool {
    w <= MAX_EDGE && h <= MAX_EDGE && w.checked_mul(h).is_some_and(|n| n <= MAX_PIXELS)
}

/// Where a stitch is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StitchStage {
    Solve(Stage),
    /// Decoding the `n`th place's photo at full size.
    Decode(usize),
    /// Rendering and encoding, the fraction done.
    Render(f32),
    Write,
}

/// How to stitch, captured with the inputs.
#[derive(Clone, Debug)]
pub struct StitchOptions {
    pub solve: Options,
    /// The DNG's Software tag: the application and its version.
    pub software: String,
    /// Where the decoded frames are kept while the stitch renders.
    pub scratch: PathBuf,
    /// The GPU to render on, opened as these say; without them, or when
    /// the GPU fails, the stitch renders on the CPU.
    pub gpu: Option<rawmakase_engine::develop::gpu::Options>,
}

/// A stitch, encoded but not written: [`Encoded::with`] adds its XMP and
/// preview, and its caller writes it.
#[derive(Debug)]
pub struct Stitched {
    pub solution: Solution,
    pub size: [u32; 2],
    /// What rendered it: the GPU's name, or the CPU and why not the GPU.
    pub renderer: String,
    /// What to tell of it besides.
    pub notes: Vec<String>,
    /// The DNG but for its XMP and preview.
    pub dng: Encoded,
    /// Auto Crop: the largest rectangle the frames cover wholly, as a
    /// recipe's crop (`[left, top, right, bottom]` in 0–1 of the canvas,
    /// which is upright and the DNG's whole image); `None` when they cover
    /// it all.
    pub crop: Option<[f32; 4]>,
    /// The photo the DNG takes its camera facts from: the place nearest the
    /// median gain's reference, which XMP keeps as the preserved file name.
    pub reference: usize,
    /// The DNG's facts, and its image reduced to at most [`SMALL_EDGE`]
    /// pixels on its long edge (box averages of what the frames cover):
    /// a small DNG of the same photo, to work out its starting edit and
    /// render its preview from without opening the whole canvas.
    pub facts: rawmakase_hdr_merge::DngFacts,
    pub small: SmallImage,
}

/// The stitch's image reduced, as [`Stitched::small`] holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct SmallImage {
    pub width: u32,
    pub height: u32,
    /// As the DNG's samples, row by row.
    pub pixels: Vec<[f32; 3]>,
}

/// The long edge of [`Stitched::small`], at most.
pub const SMALL_EDGE: u32 = 2048;

/// Stitches the photos at `paths` into a DNG, encoded but not written. Stops
/// with [`Error::Cancelled`] soon after `cancel` is set.
pub fn stitch(
    paths: &[PathBuf],
    options: &StitchOptions,
    progress: &(dyn Fn(StitchStage) + Sync),
    cancel: Cancel<'_>,
) -> Result<Stitched, Error> {
    let solution = crate::solve(
        paths,
        &options.solve,
        &|s| progress(StitchStage::Solve(s)),
        cancel,
    )?;
    stitch_solved(paths, solution, options, progress, cancel)
}

/// Stitches the photos at `paths` as `solution`, their solve with
/// `options.solve` (perhaps [`Solution::reprojected`]), says: for a caller
/// that showed the solve first. The photos must be the ones solved, in the
/// same order.
pub fn stitch_solved(
    paths: &[PathBuf],
    solution: Solution,
    options: &StitchOptions,
    progress: &(dyn Fn(StitchStage) + Sync),
    cancel: Cancel<'_>,
) -> Result<Stitched, Error> {
    if paths.len() != solution.shots.len() {
        return Err(Error::Unsolved(
            "the photos aren't the ones the panorama was solved with".into(),
        ));
    }
    solution.fits()?;
    let [w, h] = solution.canvas;
    let size = [w as u32, h as u32];
    let scratch_error = |e: std::io::Error| Error::Write {
        path: options.scratch.clone(),
        why: e.to_string(),
    };
    let mut scratch = Scratch::create(&options.scratch).map_err(scratch_error)?;
    let mut metadata = Vec::with_capacity(solution.positions.len());
    let mut turns = Vec::with_capacity(solution.positions.len());
    // Each place's frame, in its reference photo's units, and the most
    // light any of its pixels can hold in them: the sensor's white for one
    // photo, more for a merged bracket.
    let mut peaks = Vec::with_capacity(solution.positions.len());
    // Two single photos decode at a time (about a gigabyte each while
    // demosaicing); a bracket merges alone, holding up to four frames.
    const AT_ONCE: usize = 2;
    let brackets: Vec<Vec<usize>> = solution
        .positions
        .iter()
        .enumerate()
        .map(|(p, place)| {
            let kept: Vec<usize> = place
                .shots
                .iter()
                .copied()
                .filter(|&s| solution.shots[s].kept && solution.shots[s].position == Some(p))
                .collect();
            if options.solve.hdr && kept.len() > 1 {
                kept
            } else {
                vec![place.reference]
            }
        })
        .collect();
    let mut p = 0;
    while p < solution.positions.len() {
        if brackets[p].len() > 1 {
            progress(StitchStage::Decode(p));
            let place = merged(paths, &solution, p, &brackets[p], options, cancel)?;
            scratch
                .add(place.width, place.height, &place.pixels)
                .map_err(scratch_error)?;
            turns.push(proxy::turns(place.metadata.flip));
            metadata.push(place.metadata);
            peaks.push(place.peak);
            p += 1;
            continue;
        }
        let singles: Vec<usize> = (p..solution.positions.len())
            .take_while(|&q| brackets[q].len() == 1)
            .take(AT_ONCE)
            .collect();
        let decoded: Vec<_> = singles
            .par_iter()
            .map(|&q| {
                progress(StitchStage::Decode(q));
                photo::open(
                    &paths[solution.positions[q].reference],
                    &photo::LensProfiles::none(),
                )
                .and_then(|raw| raw.develop_frame(options.solve.demosaic, cancel))
            })
            .collect();
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        for (&q, frame) in singles.iter().zip(decoded) {
            let frame = frame.map_err(|e| Error::Unreadable {
                photo: solution.shots[solution.positions[q].reference].name.clone(),
                why: e.to_string(),
            })?;
            scratch
                .add(frame.width, frame.height, &frame.pixels)
                .map_err(scratch_error)?;
            turns.push(proxy::turns(frame.metadata.flip));
            metadata.push(frame.metadata);
            peaks.push(1.);
        }
        p += singles.len();
    }
    // Room for the brightest light any place holds, after its gain: the
    // samples are scaled down by it, and BaselineExposure raised by as much,
    // within what readers take.
    let gains: Vec<f64> = solution.positions.iter().map(|p| p.gain).collect();
    let baselines: Vec<f64> = metadata
        .iter()
        .map(|m| f64::from(rawmakase_model::camera_profiles::reference::baseline_exposure(m)))
        .collect();
    let plan = exposure(&baselines, &gains, &peaks);
    let mut notes = Vec::new();
    if plan.clipped {
        notes.push(format!(
            "The brightest places' highlights clip {:.1} stops below what they hold, to keep BaselineExposure within ±{MAX_BASELINE}",
            plan.clipped_stops
        ));
    }
    let headroom = plan.headroom;
    let frames: Vec<Frame<'_>> = (0..solution.positions.len())
        .map(|index| Frame {
            scratch: &scratch,
            index,
        })
        .collect();
    let cameras: Vec<Camera<'_>> = solution
        .positions
        .iter()
        .zip(&solution.rotations)
        .zip(&frames)
        .zip(&turns)
        .map(|(((place, r), frame), &turns)| Camera {
            source: frame,
            turns,
            rotation: *r,
            gain: (place.gain / headroom) as f32,
        })
        .collect();
    let canvas = Canvas {
        projection: solution.projection,
        size,
        origin: solution.origin,
        lens: solution.lens,
    };
    // The place `exposure` chose gives the DNG its camera facts and white
    // balance, and its brightness.
    let median = plan.place;
    let r = &metadata[median];
    let exif = photo::camera_exif(&paths[solution.positions[median].reference])
        .unwrap_or_else(|| CameraExif::from_libraw(r));
    let baseline = plan.baseline;
    let mut facts = camera_facts(r, exif, options.software.clone(), baseline)
        .map_err(|e| dng_error(e, [w, h]))?;
    // The canvas is upright and has no default crop of its own.
    facts.orientation = 1;
    facts.default_crop = None;
    let shares = crate::seams::shares(&canvas, &cameras, cancel);
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let white = WHITE as f32;
    let bands = size[1].div_ceil(rawmakase_hdr_merge::TILE).max(1);
    let mut done = 0u32;
    // Auto Crop's grid: the seams' cells, open where any pixel is uncovered.
    let cell = crate::seams::SCALE as usize;
    let (gw, gh) = (
        (size[0] as usize).div_ceil(cell),
        (size[1] as usize).div_ceil(cell),
    );
    let mut open = vec![false; gw * gh];
    // The small image: the canvas averaged over squares of `reduce` pixels.
    let reduce = (size[0].max(size[1])).div_ceil(SMALL_EDGE).max(1) as usize;
    let (sw, sh) = (
        (size[0] as usize).div_ceil(reduce),
        (size[1] as usize).div_ceil(reduce),
    );
    let mut small = vec![[0f32; 4]; sw * sh];
    let mut gpu = match &options.gpu {
        Some(gpu) => crate::gpu::Gpu::new(gpu).map_err(|e| e.to_string()),
        None => Err("asked for the CPU".to_owned()),
    };
    let encoded = encoded_bands(
        size[0],
        size[1],
        true,
        &facts,
        &mut |y, rows| {
            progress(StitchStage::Render(done as f32 / bands as f32));
            done += 1;
            let regions = regions(&canvas, &cameras, y, rows).map_err(|e| {
                rawmakase_hdr_merge::Error::Write {
                    folder: options.scratch.clone(),
                    why: format!("the scratch store can't be read: {e}"),
                }
            })?;
            let rendered = match &gpu {
                Ok(device) => {
                    match device.band(&canvas, &cameras, &shares, &regions, y, rows, cancel) {
                        Ok(rendered) => Some(rendered),
                        Err(e) => {
                            if cancel.is_cancelled() {
                                return Err(rawmakase_hdr_merge::Error::Cancelled);
                            }
                            // The rest of the stitch goes to the CPU.
                            gpu = Err(format!("the GPU failed: {e}"));
                            None
                        }
                    }
                }
                Err(_) => None,
            };
            let (mut pixels, coverage) = rendered
                .unwrap_or_else(|| band_cpu(&canvas, &cameras, &shares, &regions, y, rows, cancel));
            if cancel.is_cancelled() {
                return Err(rawmakase_hdr_merge::Error::Cancelled);
            }
            let width = size[0] as usize;
            for (i, c) in coverage.iter().enumerate() {
                if *c == 0 {
                    let (x, row) = (i % width, y as usize + i / width);
                    open[(row / cell) * gw + x / cell] = true;
                }
            }
            for p in &mut pixels {
                *p = p.map(|v| v * white);
            }
            for (i, (p, c)) in pixels.iter().zip(&coverage).enumerate() {
                if *c != 0 {
                    let (x, row) = (i % width, y as usize + i / width);
                    let s = &mut small[(row / reduce) * sw + x / reduce];
                    for k in 0..3 {
                        s[k] += p[k];
                    }
                    s[3] += 1.;
                }
            }
            Ok(Band {
                pixels,
                coverage: Some(coverage),
            })
        },
        cancel,
    )
    .map_err(|e| dng_error(e, [w, h]))?;
    let renderer = match &gpu {
        Ok(device) => format!("GPU ({})", device.name),
        Err(why) => format!("CPU ({why})"),
    };
    drop(scratch);
    progress(StitchStage::Write);
    let crop = crate::crop::largest(&open, gw, gh)
        .filter(|_| open.contains(&true))
        .map(|[x, y, w, h]| {
            let (cw, ch) = (f64::from(size[0]), f64::from(size[1]));
            let c = cell as f64;
            [
                (x as f64 * c / cw) as f32,
                (y as f64 * c / ch) as f32,
                (((x + w) as f64 * c).min(cw) / cw) as f32,
                (((y + h) as f64 * c).min(ch) / ch) as f32,
            ]
        });
    let reference = solution.positions[median].reference;
    let small = SmallImage {
        width: sw as u32,
        height: sh as u32,
        pixels: small
            .iter()
            .map(|s| {
                if s[3] > 0. {
                    [s[0] / s[3], s[1] / s[3], s[2] / s[3]]
                } else {
                    [0.; 3]
                }
            })
            .collect(),
    };
    Ok(Stitched {
        solution,
        size,
        renderer,
        notes,
        dng: encoded,
        crop,
        reference,
        facts,
        small,
    })
}

impl Solution {
    /// Whether its canvas fits a DNG the stitch can write: an error naming
    /// its size when it is larger, for a caller to say before stitching.
    pub fn fits(&self) -> Result<(), Error> {
        if !fits(self.canvas) {
            return Err(Error::TooLarge(self.canvas));
        }
        Ok(())
    }
}

/// How the stitch's samples are scaled and which place it renders as.
#[derive(Clone, Debug, PartialEq)]
struct Exposure {
    /// The place whose camera facts and brightness the DNG takes.
    place: usize,
    /// What every place's samples are divided by, after their gains.
    headroom: f64,
    baseline: f64,
    /// Whether the headroom had to be less than the brightest light, which
    /// then clips, by `clipped_stops`.
    clipped: bool,
    clipped_stops: f64,
}

/// The stitch's exposure for places of camera BaselineExposure
/// `baselines`, `gains` and `peaks` (the most light a place holds in its
/// units): room for the brightest light after its gain, and the
/// BaselineExposure that renders the place nearest the median gain at its own
/// brightness. Readers drop a BaselineExposure past ±[`MAX_BASELINE`]
/// (`rawmakase_model::dng`), as Merge to HDR keeps within it: another place
/// is taken when the median's would pass it, and when none keeps within it,
/// the headroom is cut and the brightest light clips.
fn exposure(baselines: &[f64], gains: &[f64], peaks: &[f64]) -> Exposure {
    let full = gains
        .iter()
        .zip(peaks)
        .map(|(g, p)| g * p)
        .fold(1f64, f64::max);
    let baseline = |p: usize, headroom: f64| baselines[p] - gains[p].log2() + headroom.log2();
    let mut by_gain: Vec<usize> = (0..gains.len()).collect();
    by_gain.sort_by(|a, b| gains[*a].total_cmp(&gains[*b]));
    let median = by_gain[by_gain.len() / 2];
    // The median, else the place nearest it that keeps within the bound.
    let mut order = by_gain.clone();
    order.sort_by_key(|&p| {
        by_gain
            .iter()
            .position(|q| *q == p)
            .unwrap_or(0)
            .abs_diff(by_gain.len() / 2)
    });
    if let Some(&place) = order
        .iter()
        .find(|&&p| baseline(p, full).abs() <= MAX_BASELINE)
    {
        return Exposure {
            place,
            headroom: full,
            baseline: baseline(place, full),
            clipped: false,
            clipped_stops: 0.,
        };
    }
    // None does: the median's, with the headroom cut to fit.
    let b = baseline(median, full);
    let over = b - b.clamp(-MAX_BASELINE, MAX_BASELINE);
    let headroom = full / over.exp2();
    Exposure {
        place: median,
        headroom,
        baseline: baseline(median, headroom),
        clipped: over > 0.,
        clipped_stops: over.max(0.),
    }
}

/// Merge to HDR's writer's errors as the stitch's: a canvas too large for
/// the DNG (`size`), a file that can't be written, the DNG not made.
fn dng_error(e: rawmakase_hdr_merge::Error, size: [u64; 2]) -> Error {
    use rawmakase_hdr_merge::Error as E;
    match e {
        E::Cancelled => Error::Cancelled,
        E::TooLarge => Error::TooLarge(size),
        E::Write { folder, why } => Error::Write { path: folder, why },
        other => Error::Encode(other.to_string()),
    }
}

/// A place's merged bracket, ready for the scratch store.
struct Merged {
    /// In the place's reference photo's units, as decoded.
    pixels: Vec<[f32; 3]>,
    width: u32,
    height: u32,
    /// The reference photo's.
    metadata: rawmakase_model::camera_data::Metadata,
    /// The most light a pixel can hold, in those units.
    peak: f64,
}

/// Place `p`'s bracket (`shots`, its kept photo of each exposure) merged by
/// Merge to HDR, aligned by the homographies the panorama's matches found
/// between its photos rather than by Auto Align, and without holding the
/// photos to having been taken one after another (the geometry found them
/// taken from one place): its pixels
/// in the place's reference photo's units, its size, the reference's
/// metadata, and the most light a pixel can hold in those units.
fn merged(
    paths: &[PathBuf],
    solution: &Solution,
    p: usize,
    shots: &[usize],
    options: &StitchOptions,
    cancel: Cancel<'_>,
) -> Result<Merged, Error> {
    let place = &solution.positions[p];
    let unreadable = |e: rawmakase_hdr_merge::Error| match e {
        rawmakase_hdr_merge::Error::Cancelled => Error::Cancelled,
        e => Error::Unsolved(format!(
            "the exposures of place {} can't be merged: {e}",
            p + 1
        )),
    };
    let inputs: Vec<FrameInput> = shots
        .iter()
        .map(|&s| FrameInput::read(&paths[s]))
        .collect::<Result<_, _>>()
        .map_err(unreadable)?;
    // The bracket is aligned as the panorama's matches aligned its photos,
    // not by Auto Align, which needs light enough in both frames that a
    // night scene doesn't give it.
    let header = photo::header_metadata(&paths[place.reference], &photo::LensProfiles::none())
        .map_err(|e| Error::Unreadable {
            photo: solution.shots[place.reference].name.clone(),
            why: e.to_string(),
        })?;
    let given: Vec<rawmakase_hdr_merge::Matrix> = shots
        .iter()
        .map(|s| {
            let i = place.shots.iter().position(|t| t == s)?;
            solution.within[p][i]
                .map(|h| on_sensor(&h, proxy::turns(header.flip), [header.width, header.height]))
        })
        .collect::<Option<_>>()
        .ok_or_else(|| {
            Error::Unsolved(format!(
                "place {}'s photos weren't all matched with each other",
                p + 1
            ))
        })?;
    // Each photo's exposure as the solve measured it for every place alike.
    let exposures: Option<Vec<f64>> = solution.exposures[p].as_ref().map(|e| {
        shots
            .iter()
            .filter_map(|s| place.shots.iter().position(|t| t == s).map(|i| e[i]))
            .collect()
    });
    let light = merge_light(
        &inputs,
        &MergeOptions {
            demosaic: options.solve.demosaic,
            align: true,
            deghost: Deghost::None,
            software: options.software.clone(),
        },
        false,
        Some(&rawmakase_hdr_merge::Given {
            alignments: &given,
            exposures: exposures.as_deref(),
        }),
        &|_, _| {},
        cancel,
    )
    .map_err(unreadable)?;
    // The place was solved with the photo the bracket is aligned to; the
    // merged light is in the darkest photo's units, and the reference saw
    // `2^ev` times as much.
    let k = light
        .frames
        .iter()
        .position(|f| inputs[f.input].path == paths[place.reference])
        .filter(|&k| k == light.reference)
        .ok_or_else(|| {
            Error::Unsolved(format!(
                "place {}'s bracket was aligned to another photo than it was solved with",
                p + 1
            ))
        })?;
    let scale = light.frames[k].ev.exp2();
    let m = light.metadata(k).clone();
    let (width, height, peak) = (light.width, light.height, light.white * scale);
    let mut pixels = light.pixels;
    let s = scale as f32;
    pixels.par_iter_mut().for_each(|v| *v = v.map(|c| c * s));
    Ok(Merged {
        pixels,
        width,
        height,
        metadata: m,
        peak,
    })
}

/// The homography `h` between centred upright full-frame positions (as the
/// solve measures them) as one between pixels of the frames as decoded
/// (Merge to HDR's [`rawmakase_hdr_merge::Alignment::matrix`]): `size` the
/// frame as decoded, `turns` clockwise quarter turns from it to upright.
fn on_sensor(h: &M3, turns: u8, size: [u32; 2]) -> M3 {
    // Decoded pixel to upright pixel, a quarter turn at a time: one turn of
    // a frame `ch` high takes (x, y) to (ch − 1 − y, x).
    let (mut to_upright, mut dims) = (linalg::IDENTITY, size.map(f64::from));
    for _ in 0..turns % 4 {
        let turn = [[0., -1., dims[1] - 1.], [1., 0., 0.], [0., 0., 1.]];
        to_upright = linalg::mul(&turn, &to_upright);
        dims = [dims[1], dims[0]];
    }
    // Upright pixel (centres at integers) to centred position.
    let centre = [
        [1., 0., 0.5 - dims[0] / 2.],
        [0., 1., 0.5 - dims[1] / 2.],
        [0., 0., 1.],
    ];
    let forward = linalg::mul(&centre, &to_upright);
    let back = linalg::invert(&forward).unwrap_or(linalg::IDENTITY);
    let m = linalg::mul(&back, &linalg::mul(h, &forward));
    let s = m[2][2];
    m.map(|r| r.map(|v| v / s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_median_place_renders_within_the_bound() {
        // Three single photos, the brightest at gain 1.
        let e = exposure(&[0.5; 3], &[0.25, 0.5, 1.], &[1.; 3]);
        assert_eq!((e.place, e.headroom), (1, 1.));
        assert!((e.baseline - 1.5).abs() < 1e-12);
        assert!(!e.clipped);
    }

    #[test]
    fn another_place_keeps_the_baseline_within_the_bound() {
        // A ±2 EV bracket (16 times the light) at the darkest place: the
        // median's BaselineExposure would be 1 + 2 + 4 = 7.
        let e = exposure(&[1.; 3], &[0.125, 0.25, 1.], &[1., 1., 16.]);
        assert!(e.baseline.abs() <= MAX_BASELINE, "{e:?}");
        assert_eq!(e.headroom, 16.);
        assert!(!e.clipped);
        assert_eq!(e.place, 2);
    }

    #[test]
    fn when_no_place_keeps_within_it_the_brightest_light_clips() {
        // Every place's would be 1 + 2 + log2(0.25 × 64) = 7: the headroom
        // is cut by 2 stops, and says so.
        let e = exposure(&[1.; 2], &[0.25, 0.25], &[64., 64.]);
        assert!((e.baseline - MAX_BASELINE).abs() < 1e-12, "{e:?}");
        assert!(e.clipped && (e.clipped_stops - 2.).abs() < 1e-12, "{e:?}");
    }

    #[test]
    fn a_homography_moves_to_the_decoded_frame() {
        // A portrait frame decoded 6 wide and 4 high, turned once to be 4
        // wide and 6 high, moved half a pixel right and two down upright.
        let h = [[1., 0., 0.5], [0., 1., 2.], [0., 0., 1.]];
        let m = on_sensor(&h, 1, [6, 4]);
        for q in [[0., 0.], [5., 3.], [2.5, 1.25]] {
            // Decoded (x, y) is upright (4 − 1 − y, x), centred less 2, 3.
            let upright = [3. - q[1], q[0]];
            let moved = [upright[0] + 0.5, upright[1] + 2.];
            // Back: upright (x, y) was decoded (y, 4 − 1 − x).
            let expected = [moved[1], 3. - moved[0]];
            let got = [
                m[0][0] * q[0] + m[0][1] * q[1] + m[0][2],
                m[1][0] * q[0] + m[1][1] * q[1] + m[1][2],
            ];
            assert!(
                (got[0] - expected[0]).abs() < 1e-9 && (got[1] - expected[1]).abs() < 1e-9,
                "{q:?}: {got:?} for {expected:?}"
            );
        }
    }

    #[test]
    fn a_canvas_too_long_or_too_large_is_refused() {
        assert!(fits([60_000, 8_000]));
        assert!(!fits([65_001, 2_000]), "one side past the limit");
        assert!(!fits([2_000, 65_001]), "one side past the limit");
        assert!(!fits([40_000, 40_000]), "too many pixels");
        assert!(!fits([u64::MAX, 2]), "would overflow");
    }
}
