//! Healing the defects a mask covers, one region at a time, from the image as it was
//! captured: each region takes the texture of a nearby clean patch of film (its donor)
//! and Heal's membrane makes the donor meet the region's surroundings
//! ([`super::super::heal::heal`]). A region too small to show texture, or with no
//! clean donor near it, is filled by the membrane alone (diffusion).
//!
//! Every value is healed in `space`'s terms: a rendered file's pseudo-scene goes back
//! to the file's linear values first, where a log-domain repair means what it does
//! for a scan, and only the healed pixels come back.
use super::mask::Component;
use anyhow::Result;
use rawmakase_cancel::Cancel;
use rayon::prelude::*;

/// Pixels a region is padded by on each side, so the membrane has a boundary.
const PAD: usize = 4;
/// Donor distances, in half the padded region's long side, and angles tried at each.
const DISTANCES: [f32; 7] = [1.5, 2., 2.5, 3., 4., 5., 6.];
const ANGLES: usize = 24;
/// Regions smaller than this many pixels are filled by diffusion alone: there is no
/// visible grain to carry at that size, and no search to pay for.
const TINY: usize = 30;

/// A region's healed pixels, as (index, value), and whether a donor gave their
/// texture.
type Patch = (Vec<(usize, [f32; 3])>, bool);

/// How the values to heal relate to the image's.
#[derive(Clone, Copy)]
pub(super) enum Space {
    /// The image's own values (a RAW's camera RGB).
    Own,
    /// A rendered file's pseudo-scene, healed as the file's linear values.
    Rendered,
}

impl Space {
    fn to_healing(self, p: [f32; 3]) -> [f32; 3] {
        match self {
            Space::Own => p,
            Space::Rendered => crate::develop::rendered::rendered_from_scene(p),
        }
    }
    fn back_from_healing(self, p: [f32; 3]) -> [f32; 3] {
        match self {
            Space::Own => p,
            Space::Rendered => crate::develop::rendered::scene_from_rendered(p),
        }
    }
}

/// What healing did, for the overlay and the timings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    pub(super) donor: usize,
    pub(super) diffused: usize,
}

/// `pixels` (`width` wide) with every one of `regions` healed: only pixels of the
/// regions change. `film` marks where a donor may come from, `mask` every defect,
/// which no donor may cover.
pub(super) fn heal(
    pixels: &mut [[f32; 3]],
    width: usize,
    mask: &[bool],
    film: &[bool],
    regions: &[Component],
    space: Space,
    cancel: Cancel<'_>,
) -> Result<Counts> {
    let height = pixels.len() / width.max(1);
    let source: &[[f32; 3]] = pixels;
    let patches: Vec<Result<Patch>> = regions
        .par_iter()
        .map(|region| {
            cancel.check("Render superseded")?;
            Ok(heal_region(
                source, width, height, mask, film, region, space,
            ))
        })
        .collect();
    let mut counts = Counts::default();
    let mut writes = Vec::with_capacity(patches.len());
    for patch in patches {
        let (values, donor) = patch?;
        if donor {
            counts.donor += 1;
        } else {
            counts.diffused += 1;
        }
        writes.push(values);
    }
    for values in writes {
        for (i, v) in values {
            pixels[i] = v;
        }
    }
    Ok(counts)
}

/// The healed values of `region`'s pixels, and whether a donor gave their texture.
fn heal_region(
    pixels: &[[f32; 3]],
    width: usize,
    height: usize,
    mask: &[bool],
    film: &[bool],
    region: &Component,
    space: Space,
) -> Patch {
    let [bx0, by0, bx1, by1] = region.bounds;
    let (x0, y0) = (bx0.saturating_sub(PAD), by0.saturating_sub(PAD));
    let (x1, y1) = ((bx1 + PAD).min(width), (by1 + PAD).min(height));
    let (w, h) = (x1 - x0, y1 - y0);
    let at = |x: usize, y: usize| (y0 + y) * width + x0 + x;
    // Every defect in the window is solved for, so none is the membrane's boundary;
    // only this region's pixels are written.
    let inside: Vec<bool> = (0..w * h).map(|k| mask[at(k % w, k / w)]).collect();
    let dest: Vec<[f32; 3]> = (0..w * h)
        .map(|k| space.to_healing(pixels[at(k % w, k / w)]))
        .collect();
    let donor = if region.pixels.len() < TINY {
        None
    } else {
        find_donor(
            pixels,
            width,
            height,
            mask,
            film,
            [x0, y0, w, h],
            &inside,
            &dest,
            space,
        )
    };
    let found = donor.is_some();
    // Without a donor, a constant source: the membrane then fills the region from its
    // boundary alone.
    let source = donor.unwrap_or_else(|| vec![[0.; 3]; w * h]);
    let alpha: Vec<f32> = inside.iter().map(|i| f32::from(u8::from(*i))).collect();
    let healed = crate::develop::retouch::heal::heal(&dest, &source, &alpha, w, h);
    let values = region
        .pixels
        .iter()
        .map(|i| {
            let (x, y) = (i % width - x0, i / width - y0);
            (*i, space.back_from_healing(healed[y * w + x]))
        })
        .collect();
    (values, found)
}

/// The window of clean film near `[x0, y0, w, h]` whose ring around the defects
/// matches the destination's best (least squared log difference), in healing values;
/// `None` when no window nearby is clear of defects and inside the film.
#[allow(clippy::too_many_arguments)]
fn find_donor(
    pixels: &[[f32; 3]],
    width: usize,
    height: usize,
    mask: &[bool],
    film: &[bool],
    [x0, y0, w, h]: [usize; 4],
    inside: &[bool],
    dest: &[[f32; 3]],
    space: Space,
) -> Option<Vec<[f32; 3]>> {
    // The ring: two steps around the defects, where the membrane's boundary lies.
    let grown = grow(&grow(inside, w, h), w, h);
    let ring: Vec<usize> = (0..w * h).filter(|k| grown[*k] && !inside[*k]).collect();
    let covered: Vec<usize> = (0..w * h).filter(|k| grown[*k]).collect();
    if ring.is_empty() {
        return None;
    }
    let log = |v: f32| (v.max(0.) + 1e-3).ln();
    let dest_ring: Vec<[f32; 3]> = ring.iter().map(|k| dest[*k].map(log)).collect();
    let extent = w.max(h) as f32 / 2.;
    let mut best: Option<(f32, usize, usize)> = None;
    for distance in DISTANCES {
        for a in 0..ANGLES {
            let angle = a as f32 / ANGLES as f32 * std::f32::consts::TAU;
            let dx = (distance * extent * angle.cos()).round() as isize;
            let dy = (distance * extent * angle.sin()).round() as isize;
            let (sx, sy) = (x0 as isize + dx, y0 as isize + dy);
            if sx < 0 || sy < 0 || sx as usize + w > width || sy as usize + h > height {
                continue;
            }
            let (sx, sy) = (sx as usize, sy as usize);
            let at = |k: usize| (sy + k / w) * width + sx + k % w;
            if covered.iter().any(|k| mask[at(*k)] || !film[at(*k)]) {
                continue;
            }
            let mut error = 0.;
            for (k, d) in ring.iter().zip(&dest_ring) {
                let s = space.to_healing(pixels[at(*k)]).map(log);
                error += (0..3).map(|c| (s[c] - d[c]).powi(2)).sum::<f32>();
            }
            if best.is_none_or(|(e, _, _)| error < e) {
                best = Some((error, sx, sy));
            }
        }
    }
    let (_, sx, sy) = best?;
    Some(
        (0..w * h)
            .map(|k| space.to_healing(pixels[(sy + k / w) * width + sx + k % w]))
            .collect(),
    )
}

/// `set` (`w` × `h`) dilated by a 3 × 3 cross.
fn grow(set: &[bool], w: usize, h: usize) -> Vec<bool> {
    (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            set[i]
                || (x > 0 && set[i - 1])
                || (x + 1 < w && set[i + 1])
                || (y > 0 && set[i - w])
                || (y + 1 < h && set[i + w])
        })
        .collect()
}
