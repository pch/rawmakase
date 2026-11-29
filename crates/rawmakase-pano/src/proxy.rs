//! A frame's proxy: a small grey copy of it, turned upright, that features
//! are found on and the solve works with. Positions on it convert to the full
//! frame's upright pixels by [`Proxy::scale`].

/// The most pixels a proxy has: about 2 MP, where a 45 MP frame's features
/// are still plentiful and a pair matches in a fraction of a second.
pub(crate) const MAX_PIXELS: usize = 2_000_000;

/// The level, relative to the sensor's white, below which the log proxy is
/// flat: deep shadow carries noise, not features.
const FLOOR: f32 = 1e-4;

#[derive(Clone, Debug)]
pub(crate) struct Proxy {
    pub(crate) width: usize,
    pub(crate) height: usize,
    /// Green, linear, 1 = the sensor's white level, row by row.
    pub(crate) linear: Vec<f32>,
    /// Whether any sensor sample under the pixel clipped.
    pub(crate) clipped: Vec<bool>,
    /// Full-frame pixels per proxy pixel, on both axes.
    pub(crate) scale: f64,
    /// Where the proxy's top left corner is in the full upright frame, in
    /// pixels from its top left corner: what the averaging left out at the
    /// right and bottom as decoded is at the left or top once turned.
    pub(crate) origin: [f64; 2],
    /// The full frame's upright size, in pixels.
    pub(crate) full: [u32; 2],
}

impl Proxy {
    /// The proxy of a decoded frame `width` × `height` (camera RGB, one
    /// clipped mark per pixel), averaged down by a whole factor to at most
    /// [`MAX_PIXELS`] and turned `turns` quarter turns clockwise. `full` is
    /// the frame's size as decoded at full size, unturned: `width` × `height`
    /// when the frame is, twice that for a half-size one.
    pub(crate) fn new(
        width: usize,
        height: usize,
        pixels: &[[f32; 3]],
        clipped: &[bool],
        turns: u8,
        full: [u32; 2],
    ) -> Self {
        let factor = ((width * height) as f64 / MAX_PIXELS as f64)
            .sqrt()
            .ceil()
            .max(1.) as usize;
        let (w, h) = (width / factor, height / factor);
        let mut linear = vec![0f32; w * h];
        let mut marks = vec![false; w * h];
        let area = (factor * factor) as f32;
        for y in 0..h {
            for x in 0..w {
                let mut sum = 0f32;
                let mut any = false;
                for yy in y * factor..(y + 1) * factor {
                    let row = yy * width;
                    for xx in x * factor..(x + 1) * factor {
                        sum += pixels[row + xx][1];
                        any |= clipped[row + xx];
                    }
                }
                linear[y * w + x] = sum / area;
                marks[y * w + x] = any;
            }
        }
        // A half-size frame is exactly half: its last block reaches back
        // over an odd side.
        let reduced = (f64::from(full[0]) / width as f64).round().max(1.);
        let scale = factor as f64 * reduced;
        // The part of the decoded frame the proxy covers, as edges.
        let mut covered = [
            0.,
            0.,
            (w as f64 * scale).min(f64::from(full[0])),
            (h as f64 * scale).min(f64::from(full[1])),
        ];
        let [mut fw, mut fh] = full;
        let (mut w, mut h) = (w, h);
        for _ in 0..turns % 4 {
            linear = turn(&linear, w, h);
            marks = turn(&marks, w, h);
            std::mem::swap(&mut w, &mut h);
            // A quarter turn clockwise of a frame `fh` high takes the edges
            // x0..x1, y0..y1 to fh − y1..fh − y0, x0..x1.
            let [x0, y0, x1, y1] = covered;
            let height = f64::from(fh);
            covered = [height - y1, x0, height - y0, x1];
            std::mem::swap(&mut fw, &mut fh);
        }
        Self {
            width: w,
            height: h,
            linear,
            clipped: marks,
            scale,
            origin: [covered[0], covered[1]],
            full: [fw, fh],
        }
    }

    /// The natural log of [`Self::linear`], flat below [`FLOOR`]: what
    /// features are found on, so they don't depend on exposure.
    pub(crate) fn log(&self) -> Vec<f32> {
        self.linear.iter().map(|v| v.max(FLOOR).ln()).collect()
    }

    /// A proxy pixel's position (centres at `i + 0.5`) in the full upright
    /// frame, relative to its centre.
    pub(crate) fn centred(&self, x: f64, y: f64) -> [f64; 2] {
        [
            self.origin[0] + x * self.scale - f64::from(self.full[0]) / 2.,
            self.origin[1] + y * self.scale - f64::from(self.full[1]) / 2.,
        ]
    }
}

/// `values` (`w` × `h`) turned a quarter turn clockwise: `h` wide, `w` high.
fn turn<T: Copy>(values: &[T], w: usize, h: usize) -> Vec<T> {
    let mut out = Vec::with_capacity(values.len());
    for y in 0..w {
        for x in 0..h {
            out.push(values[(h - 1 - x) * w + y]);
        }
    }
    out
}

/// Clockwise quarter turns for a decoder's `flip`, as
/// `rawmakase_model::model::image_frame` reads it; mirrored orientations are
/// taken as unturned, as there.
pub(crate) fn turns(flip: i32) -> u8 {
    match flip {
        3 => 2,
        5 => 3,
        6 => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quarter_turn_clockwise() {
        // 1 2 3        4 1
        // 4 5 6   →    5 2
        //              6 3
        assert_eq!(turn(&[1, 2, 3, 4, 5, 6], 3, 2), vec![4, 1, 5, 2, 6, 3]);
    }

    /// A proxy of a frame its factor doesn't divide, turned, still says
    /// where its pixels are in the full frame: what it leaves out at the
    /// right and bottom as decoded is at the left (and top) once turned.
    #[test]
    fn a_turned_proxy_of_an_uneven_frame_places_its_pixels() {
        // 2000 × 1001 decoded, so factor 2 leaves out one row at the bottom;
        // turned clockwise, that row is the full frame's left column.
        let (w, h) = (2000usize, 1001usize);
        let pixels = vec![[0., 0.5, 0.]; w * h];
        let clipped = vec![false; w * h];
        let p = Proxy::new(w, h, &pixels, &clipped, 1, [w as u32, h as u32]);
        assert_eq!(p.scale, 2.);
        assert_eq!(p.full, [1001, 2000]);
        // The proxy's first column is decoded rows 998 and 999 (row 1000 is
        // left out), which turned are upright columns 2 and 1: centred at
        // the edge between them, x = 2 − 500.5.
        let [x, _] = p.centred(0.5, 0.5);
        assert!((x - (2. - 500.5)).abs() < 1e-9, "{x}");
    }

    #[test]
    fn a_proxy_averages_and_turns() {
        let (w, h) = (4, 2);
        let pixels: Vec<[f32; 3]> = (0..w * h).map(|i| [0., i as f32, 0.]).collect();
        let clipped = vec![false; w * h];
        let p = Proxy::new(w, h, &pixels, &clipped, 1, [4, 2]);
        assert_eq!((p.width, p.height), (2, 4));
        assert_eq!(p.full, [2, 4]);
        assert_eq!(p.linear, vec![4., 0., 5., 1., 6., 2., 7., 3.]);
        assert_eq!(p.scale, 1.);
        // The same pixels standing for a frame twice their size.
        let half = Proxy::new(w, h, &pixels, &clipped, 1, [8, 4]);
        assert_eq!(half.full, [4, 8]);
        assert_eq!(half.scale, 2.);
    }
}
