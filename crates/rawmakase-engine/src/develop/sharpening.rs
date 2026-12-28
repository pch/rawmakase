//! Detail > Sharpening, following Camera Raw 18.7, fitted to
//! renders of a synthetic chart (slanted edges at three contrasts, sine gratings from
//! 0.04 to 0.3 cycles per pixel, random texture and noisy flats) at Amount 25 to 150,
//! Radius 0.5 to 3, Detail 0 to 100 and Masking 10 to 100.
//!
//! An unsharp mask of the encoded luminance is added to every channel. Camera Raw's
//! holds back halos at strong edges rather than clipping them: the high-pass `d` is shaped as
//! `d / (1 + (|d| / halo)³)`, dark halos at 0.57 of light ones. Detail mostly scales
//! the strength (0.3× at 0, 2.1× at 100 against the default 25) and Masking leaves out
//! the weakest detail. Radius maps to a slightly different blur than its value.
use crate::model::recipe::Recipe;
use crate::rendered::Rendered;
use rayon::prelude::*;

/// Radius: the slider's values, the Gaussian sigma and a strength factor.
const RADIUS: [f32; 6] = [0.5, 0.8, 1., 1.5, 2., 3.];
const RADIUS_SIGMA: [f32; 6] = [0.705, 0.793, 1., 1.101, 1.342, 1.806];
const RADIUS_GAIN: [f32; 6] = [1.115, 1.214, 1., 1.111, 0.906, 0.608];
/// Detail (0–1): strength factor and halo scale.
const DETAIL: [f32; 5] = [0., 0.25, 0.5, 0.75, 1.];
const DETAIL_GAIN: [f32; 5] = [0.3179, 1., 1.538, 1.848, 2.084];
const DETAIL_HALO: [f32; 5] = [1.578, 1., 0.99, 0.986, 0.979];
/// Masking (0–1): the high-pass below which sharpening fades out.
const MASKING_THRESHOLD: [f32; 5] = [0., 0.012, 0.09, 0.138, 0.2];
/// Strength per Amount at Radius 1 and Detail 25 (Amount 1 is Lightroom's 150).
const MEASURED_GAIN: f32 = 4.872;
const MEASURED_HALO: f32 = 0.0863;
const MEASURED_DARK: f32 = 0.574;

fn interpolate(x: f32, xs: &[f32], ys: &[f32]) -> f32 {
    let i = xs.partition_point(|v| *v <= x).clamp(1, xs.len() - 1);
    let t = ((x - xs[i - 1]) / (xs[i] - xs[i - 1])).clamp(0., 1.);
    ys[i - 1] + (ys[i] - ys[i - 1]) * t
}

/// A recipe's sharpening parameters, for the CPU and the GPU shaders.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sharpener {
    /// Gaussian sigma of the blur at full resolution.
    pub(crate) sigma: f32,
    /// Strength per unit of Amount.
    pub(crate) gain: f32,
    /// High-pass below which sharpening fades out (0: none).
    pub(crate) threshold: f32,
    /// The halo shaping's scale.
    pub(crate) halo: f32,
    /// Strength of dark halos relative to light ones.
    pub(crate) dark: f32,
}
/// Encoded luminance bounds `[lo, hi]` over which sharpening tapers from 0 in deep
/// shadows to full strength, matching Camera Raw 19.0.1's shadow noise suppression
/// (measured on synthetic noisy ramps across ISO 500–32,000).
const SHADOW_SRGB: [f32; 2] = [0.005, 0.295];
const SHADOW_ADOBE: [f32; 2] = [0.035, 0.300];
const SHADOW_PROPHOTO: [f32; 2] = [0.015, 0.225];

impl Sharpener {
    pub(crate) fn new(r: &Recipe) -> Self {
        Self {
            sigma: interpolate(r.sharpening_radius, &RADIUS, &RADIUS_SIGMA),
            gain: MEASURED_GAIN
                * interpolate(r.sharpening_radius, &RADIUS, &RADIUS_GAIN)
                * interpolate(r.sharpening_detail, &DETAIL, &DETAIL_GAIN),
            threshold: interpolate(r.sharpening_masking, &DETAIL, &MASKING_THRESHOLD),
            halo: MEASURED_HALO * interpolate(r.sharpening_detail, &DETAIL, &DETAIL_HALO),
            dark: MEASURED_DARK,
        }
    }
    /// Encoded luminance bounds for the shadow taper in `space`.
    pub(crate) fn shadow_bounds(space: crate::color::OutputSpace) -> [f32; 2] {
        match space {
            crate::color::OutputSpace::Srgb => SHADOW_SRGB,
            crate::color::OutputSpace::AdobeRgb => SHADOW_ADOBE,
            crate::color::OutputSpace::ProPhoto => SHADOW_PROPHOTO,
        }
    }
    /// Smooth shadow taper `0..=1` at blurred encoded luminance `blur`.
    pub(crate) fn shadow_taper(blur: f32, [lo, hi]: [f32; 2]) -> f32 {
        let t = ((blur - lo) / (hi - lo)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }
    /// The luminance change for high-pass `d` (luminance minus its blur) at `amount`
    /// (the recipe's Amount plus any mask's Sharpness) without shadow tapering.
    /// Below zero it blurs.
    pub(crate) fn delta(&self, d: f32, amount: f32) -> f32 {
        if amount < 0. {
            return -d * (-amount).min(1.);
        }
        let k = amount * self.gain * self.mask(d);
        let shaped = d / (1. + (d.abs() / self.halo).powi(3));
        k * if shaped < 0. {
            shaped * self.dark
        } else {
            shaped
        }
    }
    /// [`Self::delta`] tapered in deep shadows using the blurred luminance `blur` so
    /// positive sharpening does not amplify high-ISO shadow noise.
    pub(crate) fn delta_at(&self, d: f32, blur: f32, amount: f32, bounds: [f32; 2]) -> f32 {
        let delta = self.delta(d, amount);
        if amount > 0. {
            delta * Self::shadow_taper(blur, bounds)
        } else {
            delta
        }
    }
    /// How much of the sharpening Masking lets through for high-pass `d`: 1 where
    /// it all applies, 0 where Masking holds it back.
    fn mask(&self, d: f32) -> f32 {
        if self.threshold == 0. {
            1.
        } else {
            (d.abs() / self.threshold).clamp(0., 1.)
        }
    }
}

/// Lightroom's grayscale views while a Sharpening slider is dragged with Alt
/// (Option). They show the sharpening alone, so judge them at 100%: at Fit the
/// blur is scaled down with the photo, as the sharpening itself is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharpeningPreview {
    /// The photo's luminance as sharpened.
    Amount,
    /// The edges the sharpening adds, on mid gray, whose width Radius sets.
    Radius,
    /// The same edges, for how much fine detail Detail lets in.
    Detail,
    /// Masking's mask: white where sharpening applies, black where it is held
    /// back.
    Masking,
}
/// Radius and Detail's views show the edges at Amount 150, whatever Amount is,
/// so they stay visible while Amount is low. (Lightroom's own gain for these
/// views has not been measured.)
const EDGE_VIEW_AMOUNT: f32 = 1.;

/// The pixels a view's blur reaches past the region it is drawn for, at the
/// largest Radius, in pixels of an image decoded at `photo_scale`
/// ([`CameraImage::photo_scale`](crate::camera_data::CameraImage::photo_scale)).
/// A region rendered with this margin around it gives the view the whole
/// photo's would have there.
pub fn margin(photo_scale: f32) -> u32 {
    let sigma = RADIUS_SIGMA[RADIUS_SIGMA.len() - 1];
    crate::develop::quality::gaussian(sigma * photo_scale).0 as u32
}

/// Draws `view` of `image`, a render without sharpening, for recipe `r`, at
/// `scale` output pixels per pixel of the photo. Returns 8-bit RGB, gray.
///
/// Masks' Sharpness is not shown: the view is of the Detail panel's sliders.
pub fn preview(image: &Rendered, r: &Recipe, view: SharpeningPreview, scale: f32) -> Vec<u8> {
    let sharpener = Sharpener::new(r);
    let (radius, weights) = crate::develop::quality::gaussian(sharpener.sigma * scale);
    let (w, h) = (image.width as usize, image.height as usize);
    let space = crate::color::OutputSpace::Srgb;
    let lum: Vec<f32> = image
        .pixels
        .par_iter()
        .map(|p| space.luminance(*p))
        .collect();
    let tap = |i: usize, k: usize, n: usize| (i as i32 + k as i32 - radius).clamp(0, n as i32 - 1);
    let mut horizontal = vec![0.; lum.len()];
    horizontal.par_iter_mut().enumerate().for_each(|(i, p)| {
        let (x, y) = (i % w, i / w);
        for (k, weight) in weights.iter().enumerate() {
            *p += lum[y * w + tap(x, k, w) as usize] * weight;
        }
    });
    let value = |i: usize| {
        let (x, y) = (i % w, i / w);
        let blur: f32 = weights
            .iter()
            .enumerate()
            .map(|(k, weight)| horizontal[tap(y, k, h) as usize * w + x] * weight)
            .sum();
        let d = lum[i] - blur;
        let bounds = Sharpener::shadow_bounds(space);
        match view {
            SharpeningPreview::Amount => {
                lum[i] + sharpener.delta_at(d, blur, r.sharpening.max(0.), bounds)
            }
            SharpeningPreview::Radius | SharpeningPreview::Detail => {
                0.5 + sharpener.delta_at(d, blur, EDGE_VIEW_AMOUNT, bounds)
            }
            SharpeningPreview::Masking => sharpener.mask(d),
        }
    };
    (0..lum.len())
        .into_par_iter()
        .flat_map_iter(|i| [crate::rendered::unit_to_u8(value(i)); 3])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(amount: f32) -> Recipe {
        Recipe {
            sharpening: amount / 150.,
            sharpening_radius: 1.,
            sharpening_detail: 0.25,
            sharpening_masking: 0.,
            ..Recipe::default()
        }
    }

    #[test]
    fn strong_edges_get_smaller_halos_and_dark_halos_smaller_still() {
        let s = Sharpener::new(&measured(80.));
        let a = 80. / 150.;
        let small = s.delta(0.01, a) / 0.01;
        let large = s.delta(0.3, a) / 0.3;
        assert!(large < small * 0.1, "{small} {large}");
        assert!((s.delta(-0.01, a) / s.delta(0.01, a) + MEASURED_DARK).abs() < 1e-6);
        // Negative local Sharpness blurs.
        assert_eq!(s.delta(0.1, -0.5), -0.05);
    }

    #[test]
    fn detail_and_masking_shape_the_strength() {
        let detail = |v: f32| {
            Sharpener::new(&Recipe {
                sharpening_detail: v,
                ..measured(80.)
            })
            .gain
        };
        assert!(detail(0.) < detail(0.25) * 0.4 && detail(1.) > detail(0.25) * 2.);
        let masked = Sharpener::new(&Recipe {
            sharpening_masking: 1.,
            ..measured(80.)
        });
        assert_eq!(masked.delta(0., 0.5), 0.);
        assert!(masked.delta(0.02, 0.5) < Sharpener::new(&measured(80.)).delta(0.02, 0.5));
    }

    /// A 32×4 photo, tinted, dark on the left and light from column 16.
    fn edge() -> Rendered {
        let (w, h) = (32, 4);
        Rendered {
            width: w,
            height: h,
            pixels: (0..w * h)
                .map(|i| {
                    if i % w < 16 {
                        [0.4, 0.3, 0.2]
                    } else {
                        [0.7, 0.6, 0.5]
                    }
                })
                .collect(),
        }
    }
    /// One row of a gray preview, by its red channel, after checking it is gray.
    fn row(rgb: &[u8]) -> Vec<u8> {
        let (pixels, _) = rgb.as_chunks::<3>();
        assert!(pixels.iter().all(|[r, g, b]| r == g && g == b));
        pixels[..32].iter().map(|p| p[0]).collect()
    }

    #[test]
    fn amount_shows_the_sharpened_luminance_in_gray() {
        let r = measured(100.);
        let image = edge();
        let shown = row(&preview(&image, &r, SharpeningPreview::Amount, 1.));
        let plain = |x: usize| {
            crate::rendered::unit_to_u8(crate::color::OutputSpace::Srgb.luminance(image.pixels[x]))
        };
        // Flat away from the edge, the luminance as it is; beside it, a dark and a
        // light halo.
        assert_eq!(shown[0], plain(0));
        assert_eq!(shown[31], plain(31));
        assert!(shown[15] < plain(15) && shown[16] > plain(16), "{shown:?}");
    }

    #[test]
    fn radius_shows_the_edges_on_mid_gray_wider_as_it_grows() {
        let halo = |radius: f32| {
            let r = Recipe {
                sharpening_radius: radius,
                ..measured(40.)
            };
            row(&preview(&edge(), &r, SharpeningPreview::Radius, 1.))
        };
        let (narrow, wide) = (halo(0.5), halo(3.));
        assert_eq!((narrow[0], narrow[31]), (128, 128));
        assert!(narrow[15] < 128 && narrow[16] > 128, "{narrow:?}");
        let width = |row: &[u8]| row.iter().filter(|v| **v != 128).count();
        assert!(width(&wide) > width(&narrow), "{narrow:?} {wide:?}");
        // Shown whatever Amount is.
        let none = Recipe {
            sharpening: 0.,
            sharpening_radius: 0.5,
            ..measured(40.)
        };
        assert_eq!(
            row(&preview(&edge(), &none, SharpeningPreview::Radius, 1.)),
            narrow
        );
    }

    #[test]
    fn masking_shows_white_where_sharpening_applies() {
        let at = |masking: f32| {
            let r = Recipe {
                sharpening_masking: masking,
                ..measured(40.)
            };
            row(&preview(&edge(), &r, SharpeningPreview::Masking, 1.))
        };
        assert!(at(0.).iter().all(|v| *v == 255));
        let masked = at(0.5);
        assert_eq!((masked[0], masked[31]), (0, 0));
        assert_eq!((masked[15], masked[16]), (255, 255), "{masked:?}");
    }

    #[test]
    fn shadow_taper_suppresses_positive_sharpening_in_deep_shadows_without_affecting_blur() {
        use crate::color::OutputSpace;
        let s = Sharpener::new(&measured(40.));
        let amount = 40. / 150.;
        for space in [
            OutputSpace::Srgb,
            OutputSpace::AdobeRgb,
            OutputSpace::ProPhoto,
        ] {
            let bounds = Sharpener::shadow_bounds(space);
            let full = s.delta(0.01, amount);
            assert_eq!(s.delta_at(0.01, bounds[0], amount, bounds), 0.);
            assert_eq!(s.delta_at(0.01, 0., amount, bounds), 0.);
            let mid = s.delta_at(0.01, 0.5 * (bounds[0] + bounds[1]), amount, bounds);
            assert!(
                (mid - 0.5 * full).abs() < 1e-6,
                "{space:?}: {mid} vs {full}"
            );
            assert!((s.delta_at(0.01, bounds[1], amount, bounds) - full).abs() < 1e-6);
            assert!((s.delta_at(0.01, 0.6, amount, bounds) - full).abs() < 1e-6);
            // Negative local Sharpness blurs even in deep shadows.
            assert_eq!(s.delta_at(0.05, 0., -0.5, bounds), s.delta(0.05, -0.5));
        }
    }
}
