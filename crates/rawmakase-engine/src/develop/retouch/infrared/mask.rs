//! Finding defects in an infrared plane: the film's area, each sample's local level,
//! and where the infrared falls below a fraction of that level. The level is a
//! median 31 samples wide, taken along rows and then along columns (an
//! approximation of a 31 × 31 median): narrow enough to follow the faint ghost of the
//! picture some dyes leave in the infrared, wide enough not to follow a speck. A
//! one-step opening drops lone noisy samples, and a two-step dilation covers the
//! defect's soft edge and the plane's registration, taken as exact (zero offset).
//!
//! The film's area is found with rules measured on one scan, so a plane they don't
//! fit is refused rather than healed ([`Refusal`]): too little film, a holder inside
//! what looks like film, or a mask covering more of the film than dust does.
use super::Refusal;
use anyhow::Result;
use rawmakase_cancel::Cancel;
use rawmakase_model::camera_data::InfraredPlane;
use rayon::prelude::*;

/// Samples across the local level's median, along each axis.
const MEDIAN: usize = 31;
/// How far inside the film's edge defects are looked for, in samples: the holder's
/// edge darkens the infrared as dust does. At least the median's half width, so no
/// level is taken across the holder's edge.
const FILM_INSET: u32 = 24;
const _: () = assert!(FILM_INSET as usize > MEDIAN / 2);
/// Steps of the cross-shaped dilation around each defect.
const DILATION: u32 = 2;
/// The least share of the plane the film must cover: a scan is mostly film, and a
/// smaller bright region is a gap between frames or the holder's light.
const MIN_FILM: f32 = 0.25;
/// The most of the film that may be dark enclosed regions (the holder's darkness, or
/// a frame line, enclosed by the film's light): dust's darkest cores are far fewer.
const MAX_ENCLOSED_DARK: f32 = 0.01;
/// The most of the film a mask may cover: the one scan measured has 0.16% at the
/// middle sensitivity. More is the picture's ghost or a film that blocks infrared,
/// which healing would smear.
pub(in crate::develop::retouch) const MAX_MASK: f32 = 0.02;

/// What the mask is found from whatever the sensitivity: worked out once a plane.
pub(super) struct Analysis {
    pub(super) width: usize,
    pub(super) height: usize,
    /// Inside the film, away from its edge; or why the film can't be trusted.
    pub(super) film: Result<Film, Refusal>,
}

/// The film's area and each sample's local level.
pub(super) struct Film {
    pub(super) inside: Vec<bool>,
    /// How many samples are inside.
    pub(super) area: usize,
    pub(super) level: Vec<u16>,
}

/// The film's area and the local level of `plane`. Stops with an error once `cancel`
/// is set.
pub(super) fn analyse(plane: &InfraredPlane, cancel: Cancel<'_>) -> Result<Analysis> {
    let (width, height) = (plane.width() as usize, plane.height() as usize);
    let samples = plane.samples();
    let film = match film(samples, width, height) {
        Ok(inside) => inside,
        Err(refusal) => {
            return Ok(Analysis {
                width,
                height,
                film: Err(refusal),
            });
        }
    };
    cancel.check("Render superseded")?;
    let rows = median_rows(samples, width, cancel)?;
    let turned = transpose(&rows, width, height);
    drop(rows);
    let columns = median_rows(&turned, height, cancel)?;
    drop(turned);
    let level = transpose(&columns, height, width);
    cancel.check("Render superseded")?;
    let area = film.iter().filter(|f| **f).count();
    Ok(Analysis {
        width,
        height,
        film: Ok(Film {
            inside: film,
            area,
            level,
        }),
    })
}

/// The defects at `threshold`: inside the film where the infrared is below
/// `threshold` times its local level, opened, then dilated within the film.
pub(super) fn mask(
    film: &Film,
    plane: &InfraredPlane,
    width: usize,
    height: usize,
    threshold: f32,
) -> Vec<bool> {
    let below: Vec<bool> = plane
        .samples()
        .par_iter()
        .zip(&film.level)
        .zip(&film.inside)
        .map(|((ir, level), film)| *film && (*ir as f32) < threshold * (*level).max(1) as f32)
        .collect();
    let opened = dilate(&erode(&below, width, height), width, height);
    let mut grown = opened;
    for _ in 0..DILATION {
        grown = dilate(&grown, width, height);
    }
    grown
        .par_iter_mut()
        .zip(&film.inside)
        .for_each(|(m, film)| *m &= *film);
    grown
}

/// The film's area: samples brighter than half the plane's 99th percentile (the
/// holder and the gaps between frames pass no infrared), holes filled, the largest
/// such region, eroded by [`FILM_INSET`]. Refused when it is less than [`MIN_FILM`]
/// of the plane or holds more than [`MAX_ENCLOSED_DARK`] of dark samples.
fn film(samples: &[u16], width: usize, height: usize) -> Result<Vec<bool>, Refusal> {
    let mut histogram = vec![0usize; 65536];
    for s in samples {
        histogram[*s as usize] += 1;
    }
    // In 64 bits: on a 32-bit target (WebAssembly), a plane past 43 million samples
    // would overflow `usize`.
    let target = (samples.len() as u64 * 99 / 100) as usize;
    let mut seen = 0;
    let mut p99 = 65535usize;
    for (v, n) in histogram.iter().enumerate() {
        seen += n;
        if seen > target {
            p99 = v;
            break;
        }
    }
    let level = (p99 / 2) as u16;
    let bright: Vec<bool> = samples.par_iter().map(|s| *s > level).collect();
    // Holes: the dark regions not reached from the border.
    let outside = flood(width, height, |i| !bright[i], border(width, height));
    let filled: Vec<bool> = outside.iter().map(|o| !o).collect();
    let largest = largest_region(&filled, width, height);
    let distance = city_block_distance(&largest, width, height);
    let inside: Vec<bool> = distance.par_iter().map(|d| *d > FILM_INSET).collect();
    let area = inside.iter().filter(|i| **i).count();
    if (area as f32) < MIN_FILM * samples.len() as f32 {
        return Err(Refusal::NoFilm);
    }
    let dark = inside
        .iter()
        .zip(&bright)
        .filter(|(inside, bright)| **inside && !**bright)
        .count();
    if dark as f32 > MAX_ENCLOSED_DARK * area as f32 {
        return Err(Refusal::Holder);
    }
    Ok(inside)
}

/// Every index on the border of a `width` × `height` grid.
fn border(width: usize, height: usize) -> Vec<usize> {
    let mut out = Vec::with_capacity(2 * (width + height));
    for x in 0..width {
        out.push(x);
        out.push((height - 1) * width + x);
    }
    for y in 0..height {
        out.push(y * width);
        out.push(y * width + width - 1);
    }
    out
}

/// The 4-connected region of samples where `inside` holds, reached from `seeds`.
fn flood(
    width: usize,
    height: usize,
    inside: impl Fn(usize) -> bool,
    seeds: Vec<usize>,
) -> Vec<bool> {
    let mut reached = vec![false; width * height];
    let mut stack: Vec<usize> = seeds.into_iter().filter(|i| inside(*i)).collect();
    for i in &stack {
        reached[*i] = true;
    }
    while let Some(i) = stack.pop() {
        let (x, y) = (i % width, i / width);
        let mut visit = |j: usize| {
            if !reached[j] && inside(j) {
                reached[j] = true;
                stack.push(j);
            }
        };
        if x > 0 {
            visit(i - 1);
        }
        if x + 1 < width {
            visit(i + 1);
        }
        if y > 0 {
            visit(i - width);
        }
        if y + 1 < height {
            visit(i + width);
        }
    }
    reached
}

/// The largest 4-connected region of `set`. Each region is flooded once to count
/// it, without keeping its samples (the film is most of the plane), and the
/// largest once more to mark it.
fn largest_region(set: &[bool], width: usize, height: usize) -> Vec<bool> {
    let mut seen = vec![false; set.len()];
    let mut largest: Option<(usize, usize)> = None;
    for start in 0..set.len() {
        if !set[start] || seen[start] {
            continue;
        }
        let size = flood_into(&mut seen, width, height, |i| set[i], start);
        if largest.is_none_or(|(_, n)| size > n) {
            largest = Some((start, size));
        }
    }
    let mut out = vec![false; set.len()];
    if let Some((start, _)) = largest {
        flood_into(&mut out, width, height, |i| set[i], start);
    }
    out
}

/// Marks in `reached` the 4-connected region where `inside` holds around `start`
/// (which must hold), and how many samples it has.
fn flood_into(
    reached: &mut [bool],
    width: usize,
    height: usize,
    inside: impl Fn(usize) -> bool,
    start: usize,
) -> usize {
    let mut stack = vec![start];
    reached[start] = true;
    let mut count = 0;
    while let Some(i) = stack.pop() {
        count += 1;
        let (x, y) = (i % width, i / width);
        let mut visit = |j: usize| {
            if !reached[j] && inside(j) {
                reached[j] = true;
                stack.push(j);
            }
        };
        if x > 0 {
            visit(i - 1);
        }
        if x + 1 < width {
            visit(i + 1);
        }
        if y > 0 {
            visit(i - width);
        }
        if y + 1 < height {
            visit(i + width);
        }
    }
    count
}

/// A 4-connected region of a mask: its samples and bounds `[x0, y0, x1, y1)`.
pub(in crate::develop::retouch) struct Component {
    pub(in crate::develop::retouch) pixels: Vec<usize>,
    pub(in crate::develop::retouch) bounds: [usize; 4],
}

/// The 4-connected regions of `set`, in the order their first sample comes row by row.
pub(in crate::develop::retouch) fn components(
    set: &[bool],
    width: usize,
    height: usize,
) -> Vec<Component> {
    let mut seen = vec![false; set.len()];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..set.len() {
        if !set[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let mut pixels = Vec::new();
        let mut bounds = [usize::MAX, usize::MAX, 0, 0];
        while let Some(i) = stack.pop() {
            pixels.push(i);
            let (x, y) = (i % width, i / width);
            bounds = [
                bounds[0].min(x),
                bounds[1].min(y),
                bounds[2].max(x + 1),
                bounds[3].max(y + 1),
            ];
            let mut visit = |j: usize| {
                if set[j] && !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            };
            if x > 0 {
                visit(i - 1);
            }
            if x + 1 < width {
                visit(i + 1);
            }
            if y > 0 {
                visit(i - width);
            }
            if y + 1 < height {
                visit(i + width);
            }
        }
        out.push(Component { pixels, bounds });
    }
    out
}

/// Each sample's city-block distance to the nearest sample outside `set`, the grid's
/// border counting as outside: the two-pass chamfer transform.
fn city_block_distance(set: &[bool], width: usize, height: usize) -> Vec<u32> {
    let far = (width + height) as u32;
    let mut d: Vec<u32> = set.iter().map(|s| if *s { far } else { 0 }).collect();
    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            if d[i] == 0 {
                continue;
            }
            let up = if y > 0 { d[i - width] } else { 0 };
            let left = if x > 0 { d[i - 1] } else { 0 };
            d[i] = d[i].min(up + 1).min(left + 1);
        }
    }
    for y in (0..height).rev() {
        for x in (0..width).rev() {
            let i = y * width + x;
            if d[i] == 0 {
                continue;
            }
            let down = if y + 1 < height { d[i + width] } else { 0 };
            let right = if x + 1 < width { d[i + 1] } else { 0 };
            d[i] = d[i].min(down + 1).min(right + 1);
        }
    }
    d
}

/// `set` eroded by a 3 × 3 cross; beyond the grid counts as outside.
fn erode(set: &[bool], width: usize, height: usize) -> Vec<bool> {
    (0..set.len())
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % width, i / width);
            set[i]
                && x > 0
                && set[i - 1]
                && x + 1 < width
                && set[i + 1]
                && y > 0
                && set[i - width]
                && y + 1 < height
                && set[i + width]
        })
        .collect()
}

/// `set` dilated by a 3 × 3 cross.
pub(in crate::develop::retouch) fn dilate_once(
    set: &[bool],
    width: usize,
    height: usize,
) -> Vec<bool> {
    dilate(set, width, height)
}

fn dilate(set: &[bool], width: usize, height: usize) -> Vec<bool> {
    (0..set.len())
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % width, i / width);
            set[i]
                || (x > 0 && set[i - 1])
                || (x + 1 < width && set[i + 1])
                || (y > 0 && set[i - width])
                || (y + 1 < height && set[i + width])
        })
        .collect()
}

/// Each row's running median of [`MEDIAN`] samples, mirrored at the row's ends.
/// Stops with an error once `cancel` is set.
fn median_rows(samples: &[u16], width: usize, cancel: Cancel<'_>) -> Result<Vec<u16>> {
    let mut out = vec![0u16; samples.len()];
    let half = MEDIAN / 2;
    // Mirror without repeating the edge sample's neighbours twice: d c b a | a b c d.
    let at = |row: &[u16], i: isize| {
        let n = width as isize;
        let mut i = i;
        if i < 0 {
            i = -i - 1;
        }
        if i >= n {
            i = 2 * n - i - 1;
        }
        row[i.clamp(0, n - 1) as usize]
    };
    out.par_chunks_mut(width)
        .zip(samples.par_chunks(width))
        .try_for_each(|(out, row)| {
            cancel.check("Render superseded")?;
            let mut window: Vec<u16> = (0..MEDIAN)
                .map(|k| at(row, k as isize - half as isize))
                .collect();
            window.sort_unstable();
            for (x, out) in out.iter_mut().enumerate() {
                *out = window[half];
                if x + 1 == width {
                    break;
                }
                let leaving = at(row, x as isize - half as isize);
                let entering = at(row, x as isize + half as isize + 1);
                if let Ok(k) = window.binary_search(&leaving) {
                    window.remove(k);
                }
                let k = window.partition_point(|v| *v < entering);
                window.insert(k, entering);
            }
            Ok::<_, rawmakase_cancel::Cancelled>(())
        })?;
    Ok(out)
}

/// A `width` × `height` grid turned on its diagonal.
fn transpose(samples: &[u16], width: usize, height: usize) -> Vec<u16> {
    const BLOCK: usize = 64;
    let mut out = vec![0u16; samples.len()];
    out.par_chunks_mut(height * BLOCK.min(width).max(1))
        .enumerate()
        .for_each(|(b, chunk)| {
            let x0 = b * BLOCK.min(width).max(1);
            for (k, column) in chunk.chunks_mut(height).enumerate() {
                let x = x0 + k;
                for (y, v) in column.iter_mut().enumerate() {
                    *v = samples[y * width + x];
                }
            }
        });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_running_median_is_the_windows_median() {
        let width = 50;
        let row: Vec<u16> = (0..width).map(|i| ((i * 37) % 101) as u16).collect();
        let got = median_rows(&row, width, Cancel::NEVER).unwrap();
        for (x, got) in got.iter().enumerate() {
            let mut window: Vec<u16> = (x as isize - 15..=x as isize + 15)
                .map(|i| {
                    let i = if i < 0 { -i - 1 } else { i };
                    let i = if i >= width as isize {
                        2 * width as isize - i - 1
                    } else {
                        i
                    };
                    row[i as usize]
                })
                .collect();
            window.sort_unstable();
            assert_eq!(*got, window[15], "at {x}");
        }
    }

    #[test]
    fn transposing_twice_gives_the_grid_back() {
        let (w, h) = (130, 7);
        let grid: Vec<u16> = (0..w * h).map(|i| i as u16).collect();
        let once = transpose(&grid, w, h);
        assert_eq!(once[1], grid[w]);
        assert_eq!(transpose(&once, h, w), grid);
    }
}
