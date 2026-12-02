//! Resolution pyramid of the highlight-recovered camera image, for Fit and zoomed-out
//! previews. Level 0 is the recovered image; each further level halves both sides with
//! a 2×2 box average in linear camera space. Levels are built on first use and kept
//! for the photo, so zooming and slider edits reuse them.
use super::stage_cache::{Keyed as _, Same};
use crate::camera_data::CameraImage;
use rayon::prelude::*;
use std::sync::Arc;

/// No level is made smaller than this long edge.
const MIN_EDGE: u32 = 64;

pub(crate) struct Pyramid {
    /// Identity of level 0, held weakly so the pyramid never keeps the full-resolution
    /// decode alive once the caller drops it.
    source: Same<CameraImage>,
    width: u32,
    height: u32,
    /// Reduced levels `1..` (`levels[k - 1]` is level `k`), built on demand.
    levels: Vec<Option<Arc<CameraImage>>>,
}
impl Pyramid {
    pub(crate) fn new(source: &Arc<CameraImage>) -> Self {
        Self {
            source: Same::of(source),
            width: source.width,
            height: source.height,
            levels: Vec::new(),
        }
    }
    pub(crate) fn source(&self) -> &Same<CameraImage> {
        &self.source
    }
    pub(crate) fn source_gone(&self) -> bool {
        self.source.gone()
    }
    /// Level index whose long edge still covers `needed` source pixels (0 for full size).
    pub(crate) fn level_index(width: u32, height: u32, needed: f32) -> usize {
        let full = width.max(height);
        let mut k = 0;
        while full.div_ceil(2 << k) >= MIN_EDGE && full.div_ceil(2 << k) as f32 >= needed {
            k += 1;
        }
        k
    }
    /// Replaces level 0 with `source`, which differs from it only in `rects` (level-0
    /// pixels), recomputing just those areas of the levels built so far.
    pub(crate) fn update(&mut self, source: &Arc<CameraImage>, rects: &[[i32; 4]]) {
        let mut rects: Vec<[i32; 4]> = rects.to_vec();
        self.source = Same::of(source);
        self.width = source.width;
        self.height = source.height;
        let mut above = source.clone();
        for slot in &mut self.levels {
            // A level pixel averages a 2×2 block of the level above.
            rects = rects
                .iter()
                .map(|r| [r[0] / 2, r[1] / 2, (r[2] + 1) / 2, (r[3] + 1) / 2])
                .collect();
            let next = match slot {
                Some(existing) => {
                    let mut level = CameraImage::clone(existing);
                    for r in &rects {
                        halve_into(&above, &mut level, *r);
                    }
                    Arc::new(level)
                }
                None => Arc::new(halve(&above)),
            };
            *slot = Some(next.clone());
            above = next;
        }
    }
    /// The smallest level whose long edge, scaled by `needed / full long edge`, still
    /// covers `needed`: that is, the level with at least one pixel per output pixel.
    pub(crate) fn level_for(&mut self, level0: &Arc<CameraImage>, needed: f32) -> Arc<CameraImage> {
        let k = Self::level_index(self.width, self.height, needed);
        if k == 0 {
            return level0.clone();
        }
        if self.levels.len() < k {
            self.levels.resize(k, None);
        }
        if let Some(level) = &self.levels[k - 1] {
            return level.clone();
        }
        // Start from the closest already-built finer level, or level 0 when none exists.
        let mut start = k - 1;
        while start > 0 && self.levels[start - 1].is_none() {
            start -= 1;
        }
        let mut cur = match start {
            0 => level0.clone(),
            i => self.levels[i - 1].as_ref().unwrap().clone(),
        };
        for slot in &mut self.levels[start..k] {
            cur = Arc::new(halve(&cur));
            *slot = Some(cur.clone());
        }
        cur
    }
}
/// Recomputes `rect` of `level` from the level above it.
fn halve_into(above: &CameraImage, level: &mut CameraImage, rect: [i32; 4]) {
    let (w, h) = (level.width as i32, level.height as i32);
    for y in rect[1].max(0)..rect[3].min(h) {
        let y0 = 2 * y as u32;
        let y1 = (y0 + 1).min(above.height - 1);
        for x in rect[0].max(0)..rect[2].min(w) {
            let x0 = 2 * x as u32;
            let x1 = (x0 + 1).min(above.width - 1);
            // Clip signed below-black noise before averaging so zoomed-out pyramid
            // views keep the same shadow brightness as 100% and export without
            // introducing a magenta cast.
            let at = |x: u32, y: u32| {
                crate::develop::color_noise::clip_at_black(
                    above.pixels[(y * above.width + x) as usize],
                )
            };
            let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
            level.pixels[(y * w + x) as usize] =
                std::array::from_fn(|i| (a[i] + b[i] + c[i] + d[i]) * 0.25);
        }
    }
}
/// 2×2 box average; an odd last row or column averages with itself.
fn halve(im: &CameraImage) -> CameraImage {
    let (w, h) = (im.width.div_ceil(2), im.height.div_ceil(2));
    let mut pixels = vec![[0.; 3]; w as usize * h as usize];
    pixels
        .par_chunks_mut(w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            let y0 = 2 * y as u32;
            let y1 = (y0 + 1).min(im.height - 1);
            for (x, out) in row.iter_mut().enumerate() {
                let x0 = 2 * x as u32;
                let x1 = (x0 + 1).min(im.width - 1);
                let at = |x: u32, y: u32| {
                    crate::develop::color_noise::clip_at_black(
                        im.pixels[(y * im.width + x) as usize],
                    )
                };
                let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
                *out = std::array::from_fn(|i| (a[i] + b[i] + c[i] + d[i]) * 0.25);
            }
        });
    CameraImage {
        recovered: Default::default(),
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata: im.metadata.clone(),
        fast: im.fast,
        scale_factor: im.scale_factor,
        scale_clipped: im.scale_clipped,
        hdr: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn image(width: u32, height: u32) -> CameraImage {
        CameraImage {
            recovered: Default::default(),
            width,
            height,
            pixels: (0..width * height)
                .map(|i| [(i % width) as f32, (i / width) as f32, 1.])
                .collect(),
            metadata: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
        }
    }
    #[test]
    fn levels_halve_and_stop_at_the_needed_size() {
        let im = Arc::new(image(1001, 600));
        let mut p = Pyramid::new(&im);
        assert_eq!(p.level_for(&im, 2000.).width, 1001);
        assert_eq!(p.level_for(&im, 1001.).width, 1001);
        let half = p.level_for(&im, 400.);
        assert_eq!((half.width, half.height), (501, 300));
        // Averages keep the mean position and the odd edge column.
        assert_eq!(half.pixels[0], [0.5, 0.5, 1.]);
        assert_eq!(half.pixels[500], [1000., 0.5, 1.]);
        assert_eq!(p.level_for(&im, 250.).width, 251);
        assert_eq!(p.level_for(&im, 1.).width, 126);
        assert_eq!(p.levels.len(), 3);
        // Updating a rectangle of level 0 gives the pyramid of the new image.
        let mut changed = image(1001, 600);
        for y in 100..140 {
            for x in 700..760 {
                changed.pixels[y * 1001 + x] = [5., 6., 7.];
            }
        }
        let changed = Arc::new(changed);
        p.update(&changed, &[[700, 100, 760, 140]]);
        let mut fresh = Pyramid::new(&changed);
        fresh.level_for(&changed, 1.);
        for k in 0..3 {
            assert_eq!(
                p.levels[k].as_ref().unwrap().pixels,
                fresh.levels[k].as_ref().unwrap().pixels,
                "level {}",
                k + 1
            );
        }
    }

    #[test]
    fn halve_keeps_clipped_shadow_brightness_without_negative_cancellation() {
        let mut im = image(128, 128);
        im.pixels = (0..128 * 128)
            .map(|i| {
                if i % 2 == 0 {
                    [0.02, 0.01, 0.015]
                } else {
                    [-0.018, -0.008, -0.013]
                }
            })
            .collect();
        let im_arc = Arc::new(im.clone());
        let mut p = Pyramid::new(&im_arc);
        let reduced = p.level_for(&im_arc, 64.);
        // Signed averaging would collapse near 0.001; clipping before averaging
        // preserves the channel-clipped brightness of the full-resolution pixels.
        let luma = |q: [f32; 3]| (q[0] + 2. * q[1] + q[2]) * 0.25;
        let expected_luma = 0.5
            * (luma(crate::develop::color_noise::clip_at_black([
                0.02, 0.01, 0.015,
            ])) + luma(crate::develop::color_noise::clip_at_black([
                -0.018, -0.008, -0.013,
            ])));
        assert!(reduced.pixels.iter().flatten().all(|v| *v >= 0.));
        assert!((luma(reduced.pixels[0]) - expected_luma).abs() < 1e-6);

        // Incremental `update` (`halve_into`) matches a fresh pyramid on signed pixels.
        im.pixels[0] = [-0.04, 0.01, 0.02];
        let updated = Arc::new(im);
        p.update(&updated, &[[0, 0, 2, 2]]);
        let mut fresh = Pyramid::new(&updated);
        fresh.level_for(&updated, 64.);
        assert_eq!(
            p.levels[0].as_ref().unwrap().pixels,
            fresh.levels[0].as_ref().unwrap().pixels
        );
    }
}
