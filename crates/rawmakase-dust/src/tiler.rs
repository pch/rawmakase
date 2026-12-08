//! A frame cut into overlapping square tiles, each answered by the model, and the
//! answers blended into one full-resolution map with a row-bounded accumulator.
use crate::InferenceError;
use crate::contract::Tiling;
use crate::model::TileModel;
use rawmakase_cancel::Cancel;

/// The starting positions of tiles along an axis of `n` pixels.
pub fn positions(n: usize, tile: usize, overlap: usize) -> Result<Vec<usize>, InferenceError> {
    if tile == 0 || overlap >= tile {
        return Err(InferenceError::Failed(format!(
            "tiles of {tile} pixels can't overlap by {overlap}"
        )));
    }
    if n <= tile {
        return Ok(vec![0]);
    }
    let stride = tile - overlap;
    let mut out = Vec::new();
    let mut x = 0;
    while x + tile < n {
        out.push(x);
        x += stride;
    }
    out.push(n - tile);
    out.dedup();
    Ok(out)
}

/// Mirror index about edge pixels without repeating the edge pixel.
pub fn mirror(i: usize, n: usize) -> usize {
    if n <= 1 {
        return 0;
    }
    let period = 2 * (n - 1);
    let m = i % period;
    if m >= n { period - m } else { m }
}

fn weight(t: usize, tile: usize, index: usize, count: usize, overlap: usize) -> f32 {
    let ramp = |d: usize| ((d + 1) as f32 / (overlap + 1) as f32).min(1.);
    let mut w = 1f32;
    if index > 0 {
        w = w.min(ramp(t));
    }
    if index + 1 < count {
        w = w.min(ramp(tile - 1 - t));
    }
    w
}

/// Extracts a `tile` × `tile` square at `(x0, y0)` from `image`, mirrored past edges.
pub fn tile_input(
    image: &[f32],
    width: usize,
    height: usize,
    x0: usize,
    y0: usize,
    tile: usize,
) -> Vec<f32> {
    let columns: Vec<usize> = (0..tile).map(|t| mirror(x0 + t, width)).collect();
    let mut out = Vec::with_capacity(tile * tile);
    for ty in 0..tile {
        let row = mirror(y0 + ty, height) * width;
        out.extend(columns.iter().map(|x| image[row + x]));
    }
    out
}

/// Progress through a frame: tiles answered and total tiles.
pub type Progress<'a> = &'a mut dyn FnMut(usize, usize);

/// A frame of linear intensity, `width` × `height` row by row.
#[derive(Clone, Copy)]
pub struct Frame<'a> {
    pub values: &'a [f32],
    pub width: usize,
    pub height: usize,
}

/// Runs `model` over `frame` tile by tile and hands each finished row to `row`.
pub fn run(
    model: &mut dyn TileModel,
    frame: Frame<'_>,
    tiling: Tiling,
    cancel: Cancel<'_>,
    progress: Progress<'_>,
    mut row: impl FnMut(usize, &[f32]),
) -> Result<(), InferenceError> {
    let Tiling { tile, overlap } = tiling;
    if tile == 0 || overlap * 2 >= tile {
        return Err(InferenceError::Failed(format!(
            "tiles of {tile} pixels overlapping by {overlap}: the overlap must be under half a tile"
        )));
    }
    let tile_len = tile
        .checked_mul(tile)
        .ok_or_else(|| InferenceError::Failed(format!("a tile of {tile} × {tile} overflows")))?;
    let Frame {
        values: image,
        width,
        height,
    } = frame;
    if width == 0 || height == 0 || width.checked_mul(height) != Some(image.len()) {
        return Err(InferenceError::Failed(format!(
            "an image of {} values is not {width} × {height}",
            image.len()
        )));
    }
    let xs = positions(width, tile, overlap)?;
    let ys = positions(height, tile, overlap)?;
    let total = xs.len() * ys.len();
    let wx: Vec<Vec<f32>> = (0..xs.len())
        .map(|i| {
            (0..tile)
                .map(|t| weight(t, tile, i, xs.len(), overlap))
                .collect()
        })
        .collect();
    let mut low = 0usize;
    let mut sum: Vec<f32> = Vec::new();
    let mut weights: Vec<f32> = Vec::new();
    let mut done = 0;
    let flush = |until: usize,
                 low: &mut usize,
                 sum: &mut Vec<f32>,
                 weights: &mut Vec<f32>,
                 row: &mut dyn FnMut(usize, &[f32])| {
        let rows = until.saturating_sub(*low).min(sum.len() / width);
        for r in 0..rows {
            let s = &sum[r * width..(r + 1) * width];
            let w = &weights[r * width..(r + 1) * width];
            let values: Vec<f32> = s.iter().zip(w).map(|(s, w)| s / w).collect();
            row(*low + r, &values);
        }
        sum.drain(..rows * width);
        weights.drain(..rows * width);
        *low += rows;
    };
    for (yi, y0) in ys.iter().copied().enumerate() {
        flush(y0, &mut low, &mut sum, &mut weights, &mut row);
        let reach = (y0 + tile).min(height);
        let need = (reach - low) * width;
        if sum.len() < need {
            sum.resize(need, 0.);
            weights.resize(need, 0.);
        }
        let wy: Vec<f32> = (0..tile)
            .map(|t| weight(t, tile, yi, ys.len(), overlap))
            .collect();
        for (xi, x0) in xs.iter().copied().enumerate() {
            rawmakase_inference::runtime::cancelled(cancel)?;
            let input = tile_input(image, width, height, x0, y0, tile);
            let output = model.run(&input, tile, cancel)?;
            if output.len() != tile_len {
                return Err(InferenceError::OutputInvalid(format!(
                    "a tile answered {} values, expected {tile_len}",
                    output.len()
                )));
            }
            if let Some(bad) = output.iter().find(|v| !(0. ..=1.).contains(*v)) {
                return Err(InferenceError::OutputInvalid(format!(
                    "a tile answered {bad}, outside 0 to 1"
                )));
            }
            let columns = tile.min(width - x0);
            for ty in 0..(reach - y0) {
                let base = (y0 + ty - low) * width + x0;
                let out_row = &output[ty * tile..ty * tile + columns];
                for (tx, v) in out_row.iter().enumerate() {
                    let w = wy[ty] * wx[xi][tx];
                    sum[base + tx] += w * v;
                    weights[base + tx] += w;
                }
            }
            done += 1;
            progress(done, total);
        }
    }
    flush(height, &mut low, &mut sum, &mut weights, &mut row);
    debug_assert_eq!(low, height);
    Ok(())
}

/// [`run`] into a full-frame confidence map of `width` × `height` values.
pub fn run_frame(
    model: &mut dyn TileModel,
    image: &[f32],
    width: usize,
    height: usize,
    tiling: Tiling,
    cancel: Cancel<'_>,
    progress: Progress<'_>,
) -> Result<Vec<f32>, InferenceError> {
    let size = width
        .checked_mul(height)
        .filter(|n| *n == image.len() && *n > 0)
        .ok_or_else(|| {
            InferenceError::Failed(format!(
                "an image of {} values is not {width} × {height}",
                image.len()
            ))
        })?;
    let mut out = vec![0f32; size];
    let frame = Frame {
        values: image,
        width,
        height,
    };
    run(model, frame, tiling, cancel, progress, |y, values| {
        out[y * width..(y + 1) * width].copy_from_slice(values)
    })?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Identity;
    impl TileModel for Identity {
        fn run(
            &mut self,
            input: &[f32],
            _side: usize,
            _cancel: Cancel<'_>,
        ) -> Result<Vec<f32>, InferenceError> {
            Ok(input.to_vec())
        }
    }

    fn image(w: usize, h: usize) -> Vec<f32> {
        (0..w * h)
            .map(|i| ((i % w) as f32 * 0.37 + (i / w) as f32 * 0.11).sin() * 0.5 + 0.5)
            .collect()
    }

    const TILING: Tiling = Tiling {
        tile: 64,
        overlap: 16,
    };

    #[test]
    fn identical_answers_blend_and_invalid_sizes_fail() {
        let img = image(131, 97);
        let out = run_frame(
            &mut Identity,
            &img,
            131,
            97,
            TILING,
            Cancel::NEVER,
            &mut |_, _| {},
        )
        .unwrap();
        assert!(out.iter().zip(&img).all(|(a, b)| (a - b).abs() < 1e-6));
        assert!(
            run_frame(
                &mut Identity,
                &img,
                usize::MAX,
                2,
                TILING,
                Cancel::NEVER,
                &mut |_, _| {}
            )
            .is_err()
        );
        assert!(positions(100, 16, 16).is_err());
    }
}
