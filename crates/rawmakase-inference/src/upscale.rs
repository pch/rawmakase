//! Domain-free tiled 2× upscaling over `[0, 1]` RGB pixels (`SPAN_X2`).
//!
//! This module owns only the static square tile grid, mirror-padded NCHW tile
//! extraction, per-tile cancellation and non-finite checks, and disjoint hard-crop
//! interior streaming (`tile = 512`, `overlap = 24`, `core = 464 → 928`). All
//! domain transforms (white balance, HDR companding, rendered pseudo-scene
//! conversion, 2× `CameraImage` assembly) live in `rawmakase-decode`.

use rawmakase_cancel::Cancel;

use crate::error::InferenceError;
use crate::manifest::{SPAN_X2, UpscaleSpec};

/// The kept interior of one tile in input pixel coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

/// How an input image of `width × height` pixels is partitioned into disjoint cores
/// of `tile − 2 × overlap` pixels, each fed with `overlap` pixels of mirrored or real
/// context on every side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub width: usize,
    pub height: usize,
    pub tile: usize,
    pub overlap: usize,
    pub scale: usize,
}

impl Grid {
    /// The grid of [`SPAN_X2`] for an image of `width × height` pixels.
    pub fn new(width: usize, height: usize) -> Self {
        Self::with(&SPAN_X2, width, height)
    }

    pub fn with(spec: &UpscaleSpec, width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            tile: spec.tile,
            overlap: spec.overlap,
            scale: spec.scale,
        }
    }

    /// Core step along each axis (`tile − 2 × overlap`).
    pub fn step(&self) -> usize {
        self.tile - 2 * self.overlap
    }

    /// Output image dimensions (`width × scale`, `height × scale`).
    pub fn output_size(&self) -> (usize, usize) {
        (self.width * self.scale, self.height * self.scale)
    }

    /// Every disjoint tile core, row by row.
    pub fn tiles(&self) -> Vec<Tile> {
        if self.width == 0 || self.height == 0 {
            return Vec::new();
        }
        let step = self.step();
        let mut tiles = Vec::new();
        let mut y = 0;
        while y < self.height {
            let height = step.min(self.height - y);
            let mut x = 0;
            while x < self.width {
                let width = step.min(self.width - x);
                tiles.push(Tile {
                    x,
                    y,
                    width,
                    height,
                });
                x += step;
            }
            y += step;
        }
        tiles
    }
}

/// Runs one static square RGB tile: `[1, 3, tile, tile]` in,
/// `[1, 3, scale × tile, scale × tile]` out.
pub trait TileModel {
    fn run(&mut self, input: &[f32], cancel: Cancel<'_>) -> Result<Vec<f32>, InferenceError>;
}

/// A borrowed view over one tile's kept output interior (`tile.width * scale` by
/// `tile.height * scale`), indexed relative to the tile's core origin.
pub struct TileCore<'a> {
    data: &'a [f32],
    side: usize,
    sx: usize,
    sy: usize,
    out_x: usize,
    out_y: usize,
    out_width: usize,
    out_height: usize,
}

impl<'a> TileCore<'a> {
    /// Destination X coordinate in the full upscaled image.
    pub fn out_x(&self) -> usize {
        self.out_x
    }
    /// Destination Y coordinate in the full upscaled image.
    pub fn out_y(&self) -> usize {
        self.out_y
    }
    /// Width of the kept core in output pixels.
    pub fn out_width(&self) -> usize {
        self.out_width
    }
    /// Height of the kept core in output pixels.
    pub fn out_height(&self) -> usize {
        self.out_height
    }
    /// Output RGB value at core-local `(dx, dy)`.
    #[inline]
    pub fn pixel(&self, dx: usize, dy: usize) -> [f32; 3] {
        let plane = self.side * self.side;
        let idx = (self.sy + dy) * self.side + (self.sx + dx);
        [
            self.data[idx],
            self.data[plane + idx],
            self.data[2 * plane + idx],
        ]
    }
}

/// Index `i` of a dimension of `n` samples mirrored at both ends without repeating
/// the edge sample (NumPy's `reflect`), folding as often as needed.
fn mirror(i: isize, n: usize) -> usize {
    if n == 1 {
        return 0;
    }
    let period = 2 * (n as isize - 1);
    let i = i.rem_euclid(period);
    (if i >= n as isize { period - i } else { i }) as usize
}

/// Builds the NCHW `[1, 3, tile, tile]` input buffer for `tile` from interleaved
/// RGB `pixels` (`grid.width × grid.height`), mirror-padding beyond image edges.
pub fn tile_input(pixels: &[[f32; 3]], grid: &Grid, tile: Tile, dst: &mut [f32]) {
    let side = grid.tile;
    let plane = side * side;
    debug_assert_eq!(dst.len(), 3 * plane);
    let x0 = tile.x as isize - grid.overlap as isize;
    let y0 = tile.y as isize - grid.overlap as isize;
    let cols: Vec<usize> = (0..side)
        .map(|i| mirror(x0 + i as isize, grid.width))
        .collect();
    let (r_plane, rest) = dst.split_at_mut(plane);
    let (g_plane, b_plane) = rest.split_at_mut(plane);
    for row in 0..side {
        let y = mirror(y0 + row as isize, grid.height);
        let src_row = &pixels[y * grid.width..(y + 1) * grid.width];
        let off = row * side;
        let r_dst = &mut r_plane[off..off + side];
        let g_dst = &mut g_plane[off..off + side];
        let b_dst = &mut b_plane[off..off + side];
        for (i, &x) in cols.iter().enumerate() {
            let p = src_row[x];
            r_dst[i] = p[0];
            g_dst[i] = p[1];
            b_dst[i] = p[2];
        }
    }
}

/// Streams every tile in `grid` through `model`, passing each tile's verified finite
/// interior core to `on_tile(done, total, core)`.
///
/// Checks `cancel` before and inside each tile. Any non-finite output value or shape
/// mismatch fails immediately with [`InferenceError::OutputInvalid`] so the caller
/// can discard the attempt or fall back to CPU.
pub fn run_tiles(
    pixels: &[[f32; 3]],
    grid: &Grid,
    model: &mut dyn TileModel,
    cancel: Cancel<'_>,
    mut on_tile: impl FnMut(usize, usize, &TileCore<'_>),
) -> Result<(), InferenceError> {
    if grid.width == 0
        || grid.height == 0
        || grid.scale == 0
        || grid.tile <= 2 * grid.overlap
        || pixels.len() != grid.width * grid.height
    {
        return Err(InferenceError::OutputInvalid(
            "the upscale input does not match its grid dimensions".into(),
        ));
    }
    let tiles = grid.tiles();
    let total = tiles.len();
    let side = grid.tile;
    let out_side = grid.scale * side;
    let expected_len = 3 * out_side * out_side;
    let mut input_buf = vec![0f32; 3 * side * side];

    for (index, &tile) in tiles.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(InferenceError::Cancelled);
        }
        tile_input(pixels, grid, tile, &mut input_buf);
        let result = model.run(&input_buf, cancel)?;
        if result.len() != expected_len {
            return Err(InferenceError::OutputInvalid(format!(
                "the upscaler answered with {} values, expected {expected_len}",
                result.len()
            )));
        }
        if result.iter().any(|v| !v.is_finite()) {
            return Err(InferenceError::OutputInvalid(
                "the upscaler produced a value that is not finite".into(),
            ));
        }
        let core = TileCore {
            data: &result,
            side: out_side,
            sx: grid.overlap * grid.scale,
            sy: grid.overlap * grid.scale,
            out_x: tile.x * grid.scale,
            out_y: tile.y * grid.scale,
            out_width: tile.width * grid.scale,
            out_height: tile.height * grid.scale,
        };
        on_tile(index + 1, total, &core);
    }
    Ok(())
}

/// Convenience helper for domain-free callers/tests: upscales `[0, 1]` interleaved
/// RGB pixels directly into an interleaved `Vec<[f32; 3]>`.
pub fn upscale_rgb(
    pixels: &[[f32; 3]],
    grid: &Grid,
    model: &mut dyn TileModel,
    cancel: Cancel<'_>,
    mut progress: impl FnMut(usize, usize),
) -> Result<Vec<[f32; 3]>, InferenceError> {
    let (out_w, out_h) = grid.output_size();
    let mut out = vec![[0f32; 3]; out_w * out_h];
    run_tiles(pixels, grid, model, cancel, |done, total, core| {
        for dy in 0..core.out_height() {
            let row = (core.out_y() + dy) * out_w + core.out_x();
            for dx in 0..core.out_width() {
                out[row + dx] = core.pixel(dx, dy);
            }
        }
        progress(done, total);
    })?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Deterministic nearest-neighbor 2× mock model: each pixel repeats into 2×2.
    struct Nearest2x {
        side: usize,
        runs: usize,
        poison_after: Option<usize>,
    }

    impl TileModel for Nearest2x {
        fn run(&mut self, input: &[f32], cancel: Cancel<'_>) -> Result<Vec<f32>, InferenceError> {
            if cancel.is_cancelled() {
                return Err(InferenceError::Cancelled);
            }
            self.runs += 1;
            let s = self.side;
            let o = 2 * s;
            let mut out = vec![0f32; 3 * o * o];
            for c in 0..3 {
                for y in 0..s {
                    for x in 0..s {
                        let v = input[(c * s + y) * s + x];
                        for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                            out[(c * o + 2 * y + dy) * o + 2 * x + dx] = v;
                        }
                    }
                }
            }
            if self.poison_after.is_some_and(|n| self.runs > n) {
                out[5] = f32::NAN;
            }
            Ok(out)
        }
    }

    fn pattern(w: usize, h: usize) -> Vec<[f32; 3]> {
        (0..w * h)
            .map(|i| {
                [
                    ((i * 17) % 251) as f32 / 251.,
                    ((i * 53) % 257) as f32 / 257.,
                    ((i * 97) % 263) as f32 / 263.,
                ]
            })
            .collect()
    }

    #[test]
    fn hard_crop_tiling_reproduces_exact_2x_across_sizes_with_zero_seams() {
        for (w, h) in [(1, 1), (7, 5), (16, 16), (33, 25), (41, 19)] {
            let pixels = pattern(w, h);
            let grid = Grid {
                width: w,
                height: h,
                tile: 16,
                overlap: 4,
                scale: 2,
            };
            let mut model = Nearest2x {
                side: 16,
                runs: 0,
                poison_after: None,
            };
            let mut last_progress = (0, 0);
            let out = upscale_rgb(&pixels, &grid, &mut model, Cancel::NEVER, |done, total| {
                last_progress = (done, total);
            })
            .unwrap();
            assert_eq!(out.len(), 4 * w * h);
            assert_eq!(last_progress.0, last_progress.1);
            assert_eq!(last_progress.1, grid.tiles().len());
            for y in 0..h {
                for x in 0..w {
                    let expected = pixels[y * w + x];
                    for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                        let got = out[(2 * y + dy) * (2 * w) + (2 * x + dx)];
                        assert_eq!(got, expected, "{w}x{h} at ({x},{y})+({dx},{dy})");
                    }
                }
            }
        }
    }

    #[test]
    fn cancel_and_non_finite_tile_fail_cleanly() {
        let pixels = pattern(30, 20);
        let grid = Grid {
            width: 30,
            height: 20,
            tile: 16,
            overlap: 4,
            scale: 2,
        };
        let cancel = AtomicBool::new(false);
        let mut model = Nearest2x {
            side: 16,
            runs: 0,
            poison_after: None,
        };
        let err = upscale_rgb(
            &pixels,
            &grid,
            &mut model,
            Cancel::new(&cancel),
            |done, _| {
                if done == 2 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
        )
        .unwrap_err();
        assert_eq!(err, InferenceError::Cancelled);
        assert_eq!(model.runs, 2);

        let mut poisoned = Nearest2x {
            side: 16,
            runs: 0,
            poison_after: Some(1),
        };
        let err = upscale_rgb(&pixels, &grid, &mut poisoned, Cancel::NEVER, |_, _| {}).unwrap_err();
        assert!(matches!(err, InferenceError::OutputInvalid(_)));
        assert_eq!(poisoned.runs, 2);
    }

    #[test]
    fn span_x2_grid_core_is_464_input_and_928_output() {
        let grid = Grid::new(6000, 4000);
        assert_eq!(grid.tile, 512);
        assert_eq!(grid.overlap, 24);
        assert_eq!(grid.step(), 464);
        assert_eq!(grid.output_size(), (12000, 8000));
        // 6000 / 464 = 13 cols, 4000 / 464 = 9 rows => 117 tiles.
        assert_eq!(grid.tiles().len(), 13 * 9);
    }
}
