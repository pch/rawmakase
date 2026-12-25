//! Healing the defects a mask covers, one region at a time, from the image as it was
//! captured: each region takes the texture of a nearby clean patch of film (its donor)
//! and Heal's membrane makes the donor meet the region's surroundings
//! ([`super::super::heal::heal`]). A region too small to show texture, or with no
//! clean donor near it, is filled by the membrane alone (diffusion).
//!
//! A region whose window would be large (a long diagonal hair or scratch, whose
//! bounding box may be most of the photo) is healed in pieces, each with the film
//! around it: memory and the time between cancellation checks stay those of a
//! piece, however long the region. A piece's window reaches clean film on every
//! side, as a whole region's does, so the membrane always has a boundary to meet.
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
/// The most pixels a region's padded window may hold to be healed whole; a larger
/// region is healed in pieces [`PIECE`] samples square.
const MAX_WINDOW: usize = 256 * 256;
const PIECE: usize = 128;
/// The film a piece is healed with on each side: the region goes on past it, so its
/// cut is kept this far from the pixels the piece writes (the membrane takes the
/// window's edge as mirrored). Where the region is solid (a dense cluster of
/// scratches dilated into one), it grows by as much again until clean film is in
/// reach on every side, up to [`MAX_MARGIN`].
const MARGIN: usize = 16;
const MAX_MARGIN: usize = 256;

/// A region's healed pixels, as (index, value), and whether a donor gave their
/// texture.
type Patch = (Vec<(usize, [f32; 3])>, bool);

/// How the values to heal relate to the image's.
#[derive(Clone, Copy)]
pub(in crate::develop::retouch) enum Space {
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

/// What healing did, for the overlay and the timings: how many regions took a
/// donor's texture (in any of their pieces) and how many the membrane alone filled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::develop::retouch) struct Counts {
    pub(in crate::develop::retouch) donor: usize,
    pub(in crate::develop::retouch) diffused: usize,
    /// Pixels left as scanned: those of a piece whose window found no clean film
    /// within [`MAX_MARGIN`], which the membrane would fill with nothing to meet.
    pub(in crate::develop::retouch) unhealed: usize,
    /// The most pixels one window held, which bounds what a heal holds at once
    /// with the number of threads healing.
    #[cfg(test)]
    pub(super) largest_window: usize,
}

/// A part of a region healed in one window: its pixels, their bounds `[x0, y0, x1,
/// y1)`, and the film around them the window holds on each side.
struct Piece<'a> {
    region: usize,
    pixels: std::borrow::Cow<'a, [usize]>,
    bounds: [usize; 4],
    pad: usize,
}

impl Piece<'_> {
    /// The window `[x0, y0, w, h]` this piece is healed in, within the image.
    fn window(&self, width: usize, height: usize) -> [usize; 4] {
        let [bx0, by0, bx1, by1] = self.bounds;
        let (x0, y0) = (bx0.saturating_sub(self.pad), by0.saturating_sub(self.pad));
        let (x1, y1) = ((bx1 + self.pad).min(width), (by1 + self.pad).min(height));
        [x0, y0, x1 - x0, y1 - y0]
    }
}

/// `regions` (of `mask`, `width` × `height`) as the pieces they are healed in:
/// whole when its window is at most [`MAX_WINDOW`], else the cells of a
/// [`PIECE`]-square grid over its bounds that hold any of it, each with the film
/// [`margin`] finds around it. A cell with no clean film within reach is left out,
/// and its pixels counted as the second value.
fn pieces<'a>(
    regions: &'a [Component],
    mask: &[bool],
    width: usize,
    height: usize,
    scale: usize,
) -> (Vec<Piece<'a>>, usize) {
    let pad = PAD * scale;
    let piece_step = PIECE * scale;
    let max_window = MAX_WINDOW * scale * scale;
    let mut out = Vec::new();
    let mut unhealed = 0;
    for (index, region) in regions.iter().enumerate() {
        let whole = Piece {
            region: index,
            pixels: region.pixels.as_slice().into(),
            bounds: region.bounds,
            pad,
        };
        let [_, _, w, h] = whole.window(width, height);
        if w * h <= max_window {
            out.push(whole);
            continue;
        }
        let [bx0, by0, _, _] = region.bounds;
        let mut cells: std::collections::BTreeMap<(usize, usize), Vec<usize>> = Default::default();
        for i in &region.pixels {
            let cell = (
                (i / width - by0) / piece_step,
                (i % width - bx0) / piece_step,
            );
            cells.entry(cell).or_default().push(*i);
        }
        for pixels in cells.into_values() {
            let mut bounds = [usize::MAX, usize::MAX, 0, 0];
            for i in &pixels {
                let (x, y) = (i % width, i / width);
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x + 1),
                    bounds[3].max(y + 1),
                ];
            }
            match margin(bounds, mask, width, height, scale) {
                Some(pad) => out.push(Piece {
                    region: index,
                    pixels: pixels.into(),
                    bounds,
                    pad,
                }),
                None => unhealed += pixels.len(),
            }
        }
    }
    (out, unhealed)
}

/// The film a piece with `bounds` is healed with on each side: [`MARGIN`] × `scale`,
/// grown by as much again until each side of its window holds clean film (or the image
/// ends there), up to [`MAX_MARGIN`] × `scale`, where clean film on some side will do.
/// `None` when the window then holds no clean film at all: the membrane would fill it
/// from nothing.
fn margin(
    bounds: [usize; 4],
    mask: &[bool],
    width: usize,
    height: usize,
    scale: usize,
) -> Option<usize> {
    let [bx0, by0, bx1, by1] = bounds;
    let step = MARGIN * scale;
    let max_margin = MAX_MARGIN * scale;
    let mut pad = step;
    loop {
        let (x0, y0) = (bx0.saturating_sub(pad), by0.saturating_sub(pad));
        let (x1, y1) = ((bx1 + pad).min(width), (by1 + pad).min(height));
        // Each side's strip of the window beyond the piece: `None` where the image
        // ends, else whether it holds clean film.
        let clean = |xs: std::ops::Range<usize>, ys: std::ops::Range<usize>| {
            (!xs.is_empty() && !ys.is_empty())
                .then(|| ys.clone().any(|y| xs.clone().any(|x| !mask[y * width + x])))
        };
        let sides = [
            clean(x0..bx0, y0..y1),
            clean(bx1..x1, y0..y1),
            clean(x0..x1, y0..by0),
            clean(x0..x1, by1..y1),
        ];
        if sides.iter().all(|s| *s != Some(false)) {
            return Some(pad);
        }
        if pad >= max_margin {
            return sides.contains(&Some(true)).then_some(pad);
        }
        pad += step;
    }
}

/// `pixels` (`width` wide) with every one of `regions` healed: only pixels of the
/// regions change. `film` marks where a donor may come from, `mask` every defect,
/// which no donor may cover. `scale` is `1` for native resolution or `2` for 2× AI
/// Upscale, scaling `PAD`, `MARGIN`, `MAX_MARGIN` by `scale` and `TINY` by `scale²`.
/// Each piece ([`pieces`]) checks `cancel` before it is healed.
#[allow(clippy::too_many_arguments)]
pub(in crate::develop::retouch) fn heal(
    pixels: &mut [[f32; 3]],
    width: usize,
    mask: &[bool],
    film: &[bool],
    regions: &[Component],
    space: Space,
    scale: usize,
    cancel: Cancel<'_>,
) -> Result<Counts> {
    let scale = scale.max(1);
    let max_window = MAX_WINDOW * scale * scale;
    let height = pixels.len() / width.max(1);
    let source: &[[f32; 3]] = pixels;
    let (pieces, unhealed) = pieces(regions, mask, width, height, scale);
    let heal_one = |piece: &Piece| -> Result<Patch> {
        cancel.check("Render superseded")?;
        Ok(heal_piece(
            source, width, height, mask, film, piece, space, scale,
        ))
    };
    // Pieces whose margin grew are healed one at a time, so only one window that
    // large is held at once; the others, as many as there are threads.
    let large = |piece: &&Piece| {
        let [_, _, w, h] = piece.window(width, height);
        w * h > max_window
    };
    let small: Vec<Result<Patch>> = pieces
        .par_iter()
        .filter(|p| !large(p))
        .map(heal_one)
        .collect();
    let mut large_patches = Vec::new();
    for piece in pieces.iter().filter(large) {
        large_patches.push(heal_one(piece)?);
    }
    let mut donors = vec![false; regions.len()];
    let mut writes = Vec::with_capacity(pieces.len());
    let ordered = pieces
        .iter()
        .filter(|p| !large(p))
        .chain(pieces.iter().filter(large));
    let patches = small.into_iter().chain(large_patches.into_iter().map(Ok));
    for (piece, patch) in ordered.zip(patches) {
        let (values, donor) = patch?;
        donors[piece.region] |= donor;
        writes.push(values);
    }
    let donor = donors.iter().filter(|d| **d).count();
    let counts = Counts {
        donor,
        diffused: regions.len() - donor,
        unhealed,
        #[cfg(test)]
        largest_window: pieces
            .iter()
            .map(|p| {
                let [_, _, w, h] = p.window(width, height);
                w * h
            })
            .max()
            .unwrap_or(0),
    };
    for values in writes {
        for (i, v) in values {
            pixels[i] = v;
        }
    }
    Ok(counts)
}

/// The healed values of `piece`'s pixels, and whether a donor gave their texture.
#[allow(clippy::too_many_arguments)]
fn heal_piece(
    pixels: &[[f32; 3]],
    width: usize,
    height: usize,
    mask: &[bool],
    film: &[bool],
    piece: &Piece,
    space: Space,
    scale: usize,
) -> Patch {
    let [x0, y0, w, h] = piece.window(width, height);
    let at = |x: usize, y: usize| (y0 + y) * width + x0 + x;
    // Every defect in the window is solved for, so none is the membrane's boundary;
    // only this region's pixels are written.
    let inside: Vec<bool> = (0..w * h).map(|k| mask[at(k % w, k / w)]).collect();
    let dest: Vec<[f32; 3]> = (0..w * h)
        .map(|k| space.to_healing(pixels[at(k % w, k / w)]))
        .collect();
    let donor = if piece.pixels.len() < TINY * scale * scale {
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
    let values = piece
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
