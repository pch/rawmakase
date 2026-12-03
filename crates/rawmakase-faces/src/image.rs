//! The 8-bit RGB image faces are found in, and the two ways it is sampled: reduced to
//! the detector's input, and read between pixels while a face is aligned.

use rawmakase_inference::InferenceError;

/// An 8-bit RGB image, rows top to bottom, three bytes a pixel, no padding: a photo's
/// embedded preview or thumbnail, as the caller decoded it, unrotated.
#[derive(Debug, Clone, Copy)]
pub struct RgbImage<'a> {
    width: usize,
    height: usize,
    pixels: &'a [u8],
}

impl<'a> RgbImage<'a> {
    /// [`InferenceError::OutputInvalid`] when `pixels` isn't `width × height` pixels or
    /// the image is empty.
    pub fn new(width: usize, height: usize, pixels: &'a [u8]) -> Result<Self, InferenceError> {
        let bytes = width.checked_mul(height).and_then(|n| n.checked_mul(3));
        if width == 0 || height == 0 || Some(pixels.len()) != bytes {
            return Err(InferenceError::OutputInvalid(format!(
                "an image of {width} × {height} pixels can't hold {} bytes",
                pixels.len()
            )));
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// Channel `c` (0 red, 1 green, 2 blue) of pixel `(x, y)`, 0 outside the image, as
    /// OpenCV's constant border reads it.
    fn at(&self, x: isize, y: isize, c: usize) -> f32 {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return 0.0;
        }
        f32::from(self.pixels[(y as usize * self.width + x as usize) * 3 + c])
    }

    /// Channel `c` at `(x, y)` in pixel coordinates (pixel `(i, j)` at `(i, j)`),
    /// interpolated between the four nearest pixels; outside the image they count as
    /// black, and so does a point that isn't finite.
    pub(crate) fn bilinear(&self, x: f32, y: f32, c: usize) -> f32 {
        // Beyond a pixel outside the image all four are outside; this also keeps the
        // cast to `isize` and the `+ 1` below from overflowing.
        let (w, h) = (self.width as f32, self.height as f32);
        if !(x > -1.0 && x < w && y > -1.0 && y < h) {
            return 0.0;
        }
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as isize, y0 as isize);
        let top = self.at(x0, y0, c) * (1.0 - fx) + self.at(x0 + 1, y0, c) * fx;
        let bottom = self.at(x0, y0 + 1, c) * (1.0 - fx) + self.at(x0 + 1, y0 + 1, c) * fx;
        top * (1.0 - fy) + bottom * fy
    }

    /// The image scaled to `width × height` pixels, as three planes in the order
    /// `channels` names: each pixel the mean of the source area it covers when reducing,
    /// interpolated between pixels when enlarging.
    pub(crate) fn resized_planes(
        &self,
        width: usize,
        height: usize,
        channels: [usize; 3],
    ) -> Vec<f32> {
        let columns = weights(self.width, width);
        let rows = weights(self.height, height);
        let mut out = vec![0.0f32; 3 * width * height];
        // One row of the source reduced across, per channel, reused by every output row
        // that reads it.
        let mut across = vec![0.0f32; 3 * width];
        let mut cached: Vec<Option<Vec<f32>>> = vec![None; self.height];
        for (oy, taps) in rows.iter().enumerate() {
            across.iter_mut().for_each(|v| *v = 0.0);
            for &(sy, wy) in taps {
                let row = cached[sy].get_or_insert_with(|| {
                    let line = &self.pixels[sy * self.width * 3..(sy + 1) * self.width * 3];
                    let mut reduced = vec![0.0f32; 3 * width];
                    for (ox, taps) in columns.iter().enumerate() {
                        for &(sx, wx) in taps {
                            for c in 0..3 {
                                reduced[c * width + ox] += wx * f32::from(line[sx * 3 + c]);
                            }
                        }
                    }
                    reduced
                });
                for (a, r) in across.iter_mut().zip(row.iter()) {
                    *a += wy * r;
                }
            }
            for (plane, &c) in channels.iter().enumerate() {
                let to = &mut out[plane * width * height + oy * width..][..width];
                to.copy_from_slice(&across[c * width..(c + 1) * width]);
            }
        }
        out
    }
}

/// For each of `to` output pixels along an axis of `from` source pixels, the source
/// pixels it reads and their weights, which sum to 1: the source area it covers when
/// reducing (a box filter), the two nearest pixels when enlarging (pixel centres
/// aligned, as OpenCV's `INTER_LINEAR`).
fn weights(from: usize, to: usize) -> Vec<Vec<(usize, f32)>> {
    let scale = from as f64 / to as f64;
    (0..to)
        .map(|o| {
            if scale <= 1.0 {
                let centre = ((o as f64 + 0.5) * scale - 0.5).clamp(0.0, (from - 1) as f64);
                let left = centre.floor() as usize;
                let right = (left + 1).min(from - 1);
                let t = (centre - left as f64) as f32;
                if right == left || t == 0.0 {
                    vec![(left, 1.0)]
                } else {
                    vec![(left, 1.0 - t), (right, t)]
                }
            } else {
                let (start, end) = (o as f64 * scale, (o as f64 + 1.0) * scale);
                let mut taps = Vec::new();
                let mut s = start.floor() as usize;
                while (s as f64) < end && s < from {
                    let covered = (end.min(s as f64 + 1.0) - start.max(s as f64)) / scale;
                    if covered > 0.0 {
                        taps.push((s, covered as f32));
                    }
                    s += 1;
                }
                taps
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_must_hold_its_pixels() {
        assert!(RgbImage::new(2, 2, &[0; 12]).is_ok());
        assert!(RgbImage::new(2, 2, &[0; 11]).is_err());
        assert!(RgbImage::new(0, 2, &[]).is_err());
    }

    #[test]
    fn reducing_averages_the_area_each_pixel_covers() {
        // 4 × 2: columns of red 0, 100, 200, 40; both rows alike.
        let mut pixels = Vec::new();
        for _ in 0..2 {
            for r in [0u8, 100, 200, 40] {
                pixels.extend([r, 10, 20]);
            }
        }
        let image = RgbImage::new(4, 2, &pixels).unwrap();
        // BGR order out: blue first.
        let planes = image.resized_planes(2, 1, [2, 1, 0]);
        assert_eq!(planes, [20.0, 20.0, 10.0, 10.0, 50.0, 120.0]);
        // A size it already has is the image itself.
        let same = image.resized_planes(4, 2, [0, 1, 2]);
        assert_eq!(&same[..4], [0.0, 100.0, 200.0, 40.0]);
    }

    #[test]
    fn a_third_of_a_pixel_counts_for_a_third() {
        let image = RgbImage::new(3, 1, &[30, 0, 0, 60, 0, 0, 90, 0, 0]).unwrap();
        let planes = image.resized_planes(2, 1, [0, 1, 2]);
        // 1.5 source pixels each: (30 + 60 / 2) / 1.5 and (60 / 2 + 90) / 1.5.
        assert!((planes[0] - 40.0).abs() < 1e-4, "{planes:?}");
        assert!((planes[1] - 80.0).abs() < 1e-4, "{planes:?}");
    }

    #[test]
    fn bilinear_reads_between_pixels_and_black_beyond_the_edge() {
        let image = RgbImage::new(2, 1, &[0, 0, 0, 100, 0, 0]).unwrap();
        assert_eq!(image.bilinear(0.0, 0.0, 0), 0.0);
        assert_eq!(image.bilinear(0.25, 0.0, 0), 25.0);
        assert_eq!(image.bilinear(1.0, 0.0, 0), 100.0);
        // Half way to the next row, which is outside: half as bright.
        assert_eq!(image.bilinear(1.0, 0.5, 0), 50.0);
        assert_eq!(image.bilinear(-5.0, 0.0, 0), 0.0);
    }

    /// A size whose byte count doesn't fit a `usize` is an error, not an overflow.
    #[test]
    fn a_size_too_large_to_count_is_an_error() {
        assert!(RgbImage::new(1, usize::MAX / 3 + 1, &[0; 3]).is_err());
        assert!(RgbImage::new(usize::MAX, 2, &[0; 3]).is_err());
    }

    /// A point that isn't finite reads black, as anything outside the image does, and
    /// so does one too far out to count in pixels.
    #[test]
    fn bilinear_reads_black_at_a_point_that_is_not_finite() {
        let image = RgbImage::new(2, 1, &[100, 0, 0, 100, 0, 0]).unwrap();
        for (x, y) in [
            (1e30, 0.0),
            (-1e30, 0.0),
            (0.0, 1e30),
            (f32::INFINITY, 0.0),
            (f32::NEG_INFINITY, 0.0),
            (0.0, f32::INFINITY),
            (f32::NAN, 0.0),
            (0.0, f32::NAN),
        ] {
            assert_eq!(image.bilinear(x, y, 0), 0.0, "({x}, {y})");
        }
    }
}
