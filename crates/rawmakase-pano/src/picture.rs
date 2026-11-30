//! A solved panorama's picture for a window, stitched from small copies of
//! its frames (the catalog's thumbnails, say) instead of the RAWs: the same
//! cameras, seams and blending as the stitch (`render`, `seams`), on a canvas
//! a few hundred to a couple of thousand pixels wide, on the CPU.
//!
//! The copies are 8-bit sRGB as a thumbnail is, so the picture looks like
//! the thumbnails do, not like the DNG with its edit. They're blended as
//! linear light, each place's times its gain over the median place's, so a
//! bracket's or a brighter frame's seams don't show.

use crate::Solution;
use crate::render::{Camera, Canvas, InMemory, band_cpu, regions};
use rawmakase_cancel::Cancel;

/// A small upright copy of a frame: 8-bit sRGB, row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 3]>,
}

/// A panorama's picture: 8-bit sRGB, row by row, with alpha 255 where a
/// frame covers it and 0 elsewhere.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 4]>,
}

impl Solution {
    /// The panorama stitched from `frames`, one for each place in
    /// [`Self::positions`]' order (its reference photo's, upright), within
    /// `edge` pixels on its long side. A place without one is left out, so
    /// the picture has a hole there, and so is one whose shape isn't its
    /// frame's (a preview cropped to another aspect, or letterboxed), which
    /// would land in the wrong place. `None` when no place has one, or soon
    /// after `cancel` is set.
    ///
    /// A copy is taken to show the whole frame as the RAW does: a preview
    /// the camera corrected for its lens is drawn through the solve's
    /// distortion all the same, a little out of place at its edges.
    pub fn picture(
        &self,
        frames: &[Option<Thumbnail>],
        edge: u32,
        cancel: Cancel<'_>,
    ) -> Option<Picture> {
        let [cw, ch] = self.canvas.map(|v| v as f64);
        let scale = (f64::from(edge.max(1)) / cw.max(ch)).min(1.);
        let size = [
            ((cw * scale).round() as u32).max(1),
            ((ch * scale).round() as u32).max(1),
        ];
        let mut lens = self.lens;
        lens.focal *= scale;
        lens.radius *= scale;
        // Each frame resampled to the size the scaled lens expects of it.
        let held: Vec<(usize, InMemory)> = frames
            .iter()
            .zip(&self.sizes)
            .enumerate()
            .filter_map(|(place, (frame, full))| {
                let frame = frame
                    .as_ref()
                    .filter(|f| f.width > 0 && f.height > 0 && same_shape(f, *full))?;
                let to = full.map(|v| ((f64::from(v) * scale).round() as u32).max(4));
                (frame.pixels.len() == (frame.width * frame.height) as usize)
                    .then(|| (place, linear(frame, to)))
            })
            .collect();
        if held.is_empty() {
            return None;
        }
        let mut gains: Vec<f64> = held
            .iter()
            .map(|(place, _)| self.positions[*place].gain)
            .collect();
        gains.sort_by(f64::total_cmp);
        let median = gains[gains.len() / 2].max(1e-6);
        let cameras: Vec<Camera<'_>> = held
            .iter()
            .map(|(place, frame)| Camera {
                source: frame,
                turns: 0,
                rotation: self.rotations[*place],
                gain: (self.positions[*place].gain / median) as f32,
            })
            .collect();
        let canvas = Canvas {
            projection: self.projection,
            size,
            origin: self.origin.map(|v| v * scale),
            lens,
        };
        let shares = crate::seams::shares(&canvas, &cameras, cancel);
        let regions = regions(&canvas, &cameras, 0, size[1]).ok()?;
        let (light, coverage) = band_cpu(&canvas, &cameras, &shares, &regions, 0, size[1], cancel);
        if cancel.is_cancelled() {
            return None;
        }
        let pixels = light
            .iter()
            .zip(&coverage)
            .map(|(v, &c)| {
                let [r, g, b] = v.map(encode);
                [r, g, b, c]
            })
            .collect();
        Some(Picture {
            width: size[0],
            height: size[1],
            pixels,
        })
    }
}

/// Pixels each resampled frame is padded with on every side, its edge
/// repeated. Sampling needs a pixel's neighbours, so the stitch leaves out
/// the outermost pixel or two of a frame; on a frame a few hundred pixels
/// wide, stretched near a wide panorama's ends, that would show as a gap.
/// Padding on every side keeps the frame's centre where the lens puts it.
const PAD: u32 = 2;

/// Whether `frame` has the shape of a frame `full` pixels, upright, within
/// [`SHAPE`].
fn same_shape(frame: &Thumbnail, full: [u32; 2]) -> bool {
    let ratio = |w: u32, h: u32| f64::from(w) / f64::from(h.max(1));
    let (a, b) = (ratio(frame.width, frame.height), ratio(full[0], full[1]));
    (a / b - 1.).abs() <= SHAPE
}

/// How far a copy's aspect ratio may be from its frame's: a few pixels of a
/// thumbnail's rounding, not a crop.
const SHAPE: f64 = 0.02;

/// `frame` as linear light, resampled bilinearly to `to`, then padded by
/// [`PAD`].
fn linear(frame: &Thumbnail, to: [u32; 2]) -> InMemory {
    let decode: Vec<f32> = (0..=255u8).map(decode).collect();
    let (sw, sh) = (frame.width as usize, frame.height as usize);
    let at = |x: usize, y: usize| frame.pixels[y * sw + x].map(|v| decode[v as usize]);
    let (fx, fy) = (sw as f64 / f64::from(to[0]), sh as f64 / f64::from(to[1]));
    let [width, height] = to.map(|v| v + 2 * PAD);
    let pad = f64::from(PAD);
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        let v = ((f64::from(y) - pad + 0.5) * fy - 0.5).clamp(0., (sh - 1) as f64);
        let (y0, ty) = (v.floor() as usize, (v - v.floor()) as f32);
        let y1 = (y0 + 1).min(sh - 1);
        for x in 0..width {
            let u = ((f64::from(x) - pad + 0.5) * fx - 0.5).clamp(0., (sw - 1) as f64);
            let (x0, tx) = (u.floor() as usize, (u - u.floor()) as f32);
            let x1 = (x0 + 1).min(sw - 1);
            let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
            pixels.push(std::array::from_fn(|k| {
                let top = a[k] * (1. - tx) + b[k] * tx;
                let bottom = c[k] * (1. - tx) + d[k] * tx;
                top * (1. - ty) + bottom * ty
            }));
        }
    }
    InMemory {
        width,
        height,
        pixels,
    }
}

/// An sRGB code value as linear light, 0–1.
fn decode(v: u8) -> f32 {
    let c = f32::from(v) / 255.;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear light as an sRGB code value, clipped to 0–1 first.
fn encode(v: f32) -> u8 {
    let c = v.clamp(0., 1.);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1. / 2.4) - 0.055
    };
    (s * 255. + 0.5) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::tests::covers;
    use std::sync::atomic::AtomicBool;

    /// Whether every point within `margin` of `p` (its eight neighbours that
    /// far off) is inside one of `outlines`; with `any`, whether one is.
    fn near(outlines: &[Vec<[f64; 2]>], p: [f64; 2], margin: f64, any: bool) -> bool {
        let mut points = (0..8).map(|k| {
            let a = f64::from(k) * std::f64::consts::FRAC_PI_4;
            [p[0] + margin * a.cos(), p[1] + margin * a.sin()]
        });
        let covered = |q: [f64; 2]| outlines.iter().any(|o| covers(o, q));
        if any {
            points.any(covered)
        } else {
            points.all(covered)
        }
    }

    /// A frame of one colour, `w` × `h`.
    fn flat(w: u32, h: u32, colour: [u8; 3]) -> Thumbnail {
        Thumbnail {
            width: w,
            height: h,
            pixels: vec![colour; (w * h) as usize],
        }
    }

    #[test]
    fn srgb_round_trips() {
        for v in 0..=255u8 {
            assert_eq!(encode(decode(v)), v);
        }
    }

    #[test]
    fn a_picture_fits_its_edge_and_covers_where_the_outlines_do() {
        let solution = crate::test_support::row(&["A", "B", "C"], false);
        let frames = vec![Some(flat(120, 80, [200, 100, 50])); 3];
        let picture = solution
            .picture(&frames, 400, Cancel::NEVER)
            .expect("a picture");
        assert_eq!(picture.width.max(picture.height), 400);
        let [cw, ch] = solution.canvas.map(|v| v as f64);
        assert!((f64::from(picture.width) / f64::from(picture.height) - cw / ch).abs() < 0.02);
        let scale = cw / f64::from(picture.width);
        let outlines = solution.outlines();
        let mut checked = 0;
        for y in (0..picture.height).step_by(7) {
            for x in (0..picture.width).step_by(7) {
                let p = [(f64::from(x) + 0.5) * scale, (f64::from(y) + 0.5) * scale];
                let alpha = picture.pixels[(y * picture.width + x) as usize][3];
                // Away from the frames' edges, where the outlines (which
                // leave out the distortion) and the resampled frames agree.
                let inside = near(&outlines, p, 3. * scale, false);
                let outside = !near(&outlines, p, 3. * scale, true);
                if inside {
                    assert_eq!(alpha, 255, "covered at {x}, {y}");
                    let pixel = picture.pixels[(y * picture.width + x) as usize];
                    assert_eq!(&pixel[..3], &[200, 100, 50], "colour at {x}, {y}");
                    checked += 1;
                } else if outside {
                    assert_eq!(alpha, 0, "uncovered at {x}, {y}");
                }
            }
        }
        assert!(checked > 100);
    }

    #[test]
    fn a_place_without_a_frame_is_a_hole_and_none_is_no_picture() {
        let solution = crate::test_support::row(&["A", "B", "C"], false);
        let some = vec![Some(flat(120, 80, [90, 90, 90])), None, None];
        let picture = solution.picture(&some, 300, Cancel::NEVER).unwrap();
        let covered = picture.pixels.iter().filter(|p| p[3] == 255).count();
        let all = vec![Some(flat(120, 80, [90, 90, 90])); 3];
        let whole = solution.picture(&all, 300, Cancel::NEVER).unwrap();
        let covered_all = whole.pixels.iter().filter(|p| p[3] == 255).count();
        // The frames overlap by two thirds: one alone covers over half.
        assert!(covered > 0 && covered < covered_all * 9 / 10);
        assert!(
            solution
                .picture(&[None, None, None], 300, Cancel::NEVER)
                .is_none()
        );
    }

    #[test]
    fn a_brighter_place_is_matched_by_its_gain() {
        let mut solution = crate::test_support::row(&["A", "B"], false);
        // B was exposed a stop brighter: its samples are halved.
        solution.positions[0].gain = 1.;
        solution.positions[1].gain = 0.5;
        let dark = decode(100);
        let bright = encode(2. * dark);
        let frames = vec![
            Some(flat(120, 80, [100; 3])),
            Some(flat(120, 80, [bright; 3])),
        ];
        let picture = solution.picture(&frames, 300, Cancel::NEVER).unwrap();
        // Every covered pixel, the seam included, is one level: the median
        // place's (A's, the second of the two gains sorted), give or take
        // rounding.
        let levels: Vec<u8> = picture
            .pixels
            .iter()
            .filter(|p| p[3] == 255)
            .map(|p| p[0])
            .collect();
        let (lo, hi) = (*levels.iter().min().unwrap(), *levels.iter().max().unwrap());
        assert!(hi - lo <= 2, "levels {lo}–{hi}");
    }

    #[test]
    fn a_copy_of_another_shape_is_left_out() {
        let solution = crate::test_support::row(&["A", "B"], false);
        // 16:9 and turned copies of 3:2 frames, and one a pixel off.
        let frames = vec![Some(flat(160, 90, [90; 3])), Some(flat(80, 120, [90; 3]))];
        assert!(solution.picture(&frames, 300, Cancel::NEVER).is_none());
        let frames = vec![Some(flat(121, 80, [90; 3])), None];
        assert!(solution.picture(&frames, 300, Cancel::NEVER).is_some());
    }

    #[test]
    fn a_frame_lands_where_its_camera_sees_it() {
        // One frame, its left half red and its right half blue, with barrel
        // distortion: each half lands on its own side of where the camera
        // looks, unmirrored, and the picture's middle row crosses from red
        // to blue where the frame's middle column falls.
        let mut solution = crate::test_support::row(&["A"], false);
        solution.lens.k = [-0.05, 0.01];
        let mut copy = flat(240, 160, [220, 30, 30]);
        for y in 0..160 {
            for x in 120..240 {
                copy.pixels[y * 240 + x] = [30, 30, 220];
            }
        }
        let picture = solution
            .picture(&[Some(copy)], 400, Cancel::NEVER)
            .expect("a picture");
        let scale = f64::from(picture.width) / solution.canvas[0] as f64;
        let row = picture.height / 2;
        let at = |x: u32| picture.pixels[(row * picture.width + x) as usize];
        // The camera looks at longitude 0, where the outlines' middle is.
        let outline = &solution.outlines()[0];
        let (lo, hi) = outline.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
            (lo.min(p[0]), hi.max(p[0]))
        });
        let middle = ((lo + hi) / 2. * scale) as u32;
        assert!(
            at(middle - 6)[0] > 150 && at(middle - 6)[2] < 100,
            "red left"
        );
        assert!(
            at(middle + 6)[2] > 150 && at(middle + 6)[0] < 100,
            "blue right"
        );
    }

    #[test]
    fn a_cancelled_picture_is_none() {
        let solution = crate::test_support::row(&["A", "B"], false);
        let frames = vec![Some(flat(120, 80, [90; 3])); 2];
        let cancelled = AtomicBool::new(true);
        assert!(
            solution
                .picture(&frames, 300, Cancel::new(&cancelled))
                .is_none()
        );
    }
}
