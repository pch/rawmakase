//! Lightroom's threshold view of a Basic tone slider held with Alt (Option): which
//! channels clip, shown in place of the photo. Clipping is judged in Melissa RGB
//! (ProPhoto primaries with the sRGB tone curve), as Lightroom judges its histogram,
//! from a render that ends in ProPhoto instead of sRGB. A color the edit leaves
//! saturated beyond sRGB is clipped only by the conversion to sRGB, not by the tone
//! controls, so it shows as unclipped, as it does in Lightroom.
use crate::camera_data::CameraImage;
use crate::develop::geometry::Geometry;
use crate::model::recipe::Recipe;
use crate::rendered::{ClipSide, Rendered, hdr_highlight};

/// How the threshold view of an edit with HDR on judges its HDR master's highlights,
/// as Lightroom Classic 15.6 does while its SDR preview is off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HdrThreshold {
    /// The display's headroom now (linear, 1 = none): light above graphics white up
    /// to it shows in one color, light beyond it in another.
    pub headroom: f32,
    /// Color light above white by its stop, as Visualize HDR does, instead.
    pub visualize: bool,
}

/// What the clipping warning (J) and Visualize HDR mark over an edit's HDR master
/// presented for the window, drawn into it on the GPU as
/// [`crate::rendered::hdr_clipping_mark`] marks each pixel
/// ([`super::PreviewRenderer::set_hdr_marks`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HdrMarks {
    /// The warning's light above white, and its crushed shadows.
    pub highlights: bool,
    pub shadows: bool,
    /// Light above white by its stop, as Visualize HDR colors it.
    pub visualize: bool,
    /// The display headroom the warning's light is judged by (linear, 1 = none).
    pub headroom: f32,
}

/// The view of `side` for `prophoto`, a render encoded in ProPhoto (ROMM RGB), as
/// encoded sRGB. The highlights' is black, with each pixel's clipping channels at full
/// strength, so a pixel clipping in red alone is red and one clipping in all three
/// white. The shadows' is white, with each crushed channel taken out, so a pixel
/// crushed in all three is black. Each channel is clipped or not, with no ramp
/// toward the threshold, as Lightroom Classic 15.6 shows it
/// (docs/color-pipeline.md#display). Each channel is judged in Melissa RGB, by
/// [`ClipSide::clips_romm`] on its ROMM value. A pixel [`mark_outside`] marked has no photo, so
/// it shows as unclipped: Lightroom leaves those corners out of its view.
pub(crate) fn view(prophoto: Rendered, side: ClipSide) -> Rendered {
    let lit = |on: bool| if on { 1. } else { 0. };
    let cutoff = side.romm_cutoff();
    let mut out = prophoto;
    for p in &mut out.pixels {
        let outside = p.iter().all(|v| v.is_nan());
        *p = p.map(|v| match side {
            ClipSide::Highlights => lit(!outside && side.clips_romm(v, cutoff)),
            ClipSide::Shadows => lit(outside || !side.clips_romm(v, cutoff)),
        });
    }
    out
}

/// The view of `side` for `master`, an HDR master's pixels (linear ProPhoto, 1 =
/// graphics white, after the limit's `peak`), as encoded sRGB. The highlights' is
/// black, with each pixel whose brightest channel is above white in its
/// [`hdr_highlight`] color for the display's `judge.headroom`, or with Visualize
/// HDR's color of its stop: Lightroom marks light above white this way, not each
/// channel at SDR white, and judges the channels in ProPhoto primaries. The shadows' is
/// [`view`]'s, on the master's channels in Melissa RGB ([`ClipSide::clips`]). A
/// pixel [`mark_outside`] marked has no photo and shows unclipped in both.
pub(crate) fn view_hdr(
    master: Rendered,
    side: ClipSide,
    judge: HdrThreshold,
    peak: f32,
) -> Rendered {
    let color = |rgb: [u8; 3]| rgb.map(|c| f32::from(c) / 255.);
    let mut out = master;
    for p in &mut out.pixels {
        let outside = p.iter().all(|v| v.is_nan());
        *p = match side {
            // NaN is no channel: an outside pixel's brightest is 0.
            ClipSide::Highlights => {
                hdr_highlight(*p, judge.headroom, peak, judge.visualize).map_or([0.; 3], color)
            }
            ClipSide::Shadows if outside => [1.; 3],
            ClipSide::Shadows => p.map(|v| {
                let melissa = crate::color::srgb_encode(v.max(0.));
                if ClipSide::Shadows.clips(melissa) {
                    0.
                } else {
                    1.
                }
            }),
        };
    }
    out
}

/// What a threshold view's render holds where there is no photo: NaN, which a finished
/// render never holds. Its other values run from 0 to 1, and a corner rendered white,
/// then vignetted and grained with the photo, can't be told from the photo by value.
const OUTSIDE: [f32; 3] = [f32::NAN; 3];

/// Marks the pixels of `rendered`, the finished render of `region` of `g`'s output
/// sampled from `im`, that lie outside the photo
/// ([`crate::develop::pipeline::outside_photo`]). They render white, which [`view`]
/// would take for clipped in every channel. Marking the finished render, on the grid
/// it sampled, keeps sharpening and the effects from spreading the mark.
pub(crate) fn mark_outside(
    rendered: &mut Rendered,
    im: &CameraImage,
    r: &Recipe,
    g: &Geometry,
    region: [u32; 4],
) {
    let outside = crate::develop::pipeline::outside_photo(im, r, g, region);
    debug_assert_eq!(outside.len(), rendered.pixels.len(), "One flag per pixel");
    for (p, outside) in rendered.pixels.iter_mut().zip(outside) {
        if outside {
            *p = OUTSIDE;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{OutputSpace, srgb_decode};
    use crate::rendered::{HDR_STOP_COLORS, HdrLight};
    use crate::rendered::{HIGHLIGHT_CLIP, SHADOW_CLIP};

    fn rendered(pixels: &[[f32; 3]]) -> Rendered {
        Rendered {
            width: pixels.len() as u32,
            height: 1,
            pixels: pixels.to_vec(),
        }
    }
    /// ProPhoto (ROMM-encoded) values of linear sRGB `rgb`, unclipped in sRGB.
    fn romm(rgb: [f32; 3]) -> [f32; 3] {
        OutputSpace::ProPhoto.from_srgb_linear(rgb)
    }

    /// The highlights' view lights each clipping channel on black, the shadows' takes
    /// each crushed one out of white.
    #[test]
    fn each_clipping_channel_shows_in_its_own_color() {
        let pixels = [[0.5, 0.5, 0.5], [1.0, 0.5, 0.0], [1.0, 1.0, 1.0], [0.0; 3]];
        assert_eq!(
            view(rendered(&pixels), ClipSide::Highlights).pixels,
            [[0.; 3], [1., 0., 0.], [1.; 3], [0.; 3]]
        );
        assert_eq!(
            view(rendered(&pixels), ClipSide::Shadows).pixels,
            [[1.; 3], [1., 1., 0.], [1.; 3], [0.; 3]]
        );
    }

    /// A pixel outside the photo shows unclipped in both views.
    #[test]
    fn a_pixel_outside_the_photo_is_not_clipped() {
        let pixels = [OUTSIDE, [1.; 3], [0.; 3]];
        assert_eq!(
            view(rendered(&pixels), ClipSide::Highlights).pixels,
            [[0.; 3], [1.; 3], [0.; 3]]
        );
        assert_eq!(
            view(rendered(&pixels), ClipSide::Shadows).pixels,
            [[1.; 3], [1.; 3], [0.; 3]]
        );
    }

    /// Clipping is judged in Melissa RGB: a saturated green beyond sRGB (a negative
    /// red in linear sRGB) is crushed in sRGB but not in ProPhoto, and shows as
    /// unclipped, while white and black clip in both.
    #[test]
    fn a_color_beyond_srgb_is_not_clipped() {
        let green = romm([-0.05, 0.4, 0.05]);
        assert!(green.iter().all(|v| *v > 0.05), "{green:?}");
        let pixels = [green, romm([1.; 3]), romm([0.; 3])];
        assert_eq!(
            view(rendered(&pixels), ClipSide::Shadows).pixels,
            [[1.; 3], [1.; 3], [0.; 3]]
        );
        assert_eq!(
            view(rendered(&pixels), ClipSide::Highlights).pixels,
            [[0.; 3], [1.; 3], [0.; 3]]
        );
    }

    /// The thresholds are the warnings', in Melissa RGB's sRGB curve: just under
    /// them a channel is not clipped.
    #[test]
    fn the_thresholds_are_the_warnings_in_the_srgb_curve() {
        let melissa = |v: f32| OutputSpace::ProPhoto.encode(srgb_decode(v));
        let pixels = [
            [melissa(HIGHLIGHT_CLIP); 3],
            [melissa(0.995); 3],
            [melissa(SHADOW_CLIP); 3],
            [melissa(0.004); 3],
        ];
        assert_eq!(
            view(rendered(&pixels), ClipSide::Highlights).pixels,
            [[1.; 3], [0.; 3], [0.; 3], [0.; 3]]
        );
        assert_eq!(
            view(rendered(&pixels), ClipSide::Shadows).pixels,
            [[1.; 3], [1.; 3], [0.; 3], [1.; 3]]
        );
    }

    /// `rgb` as the view's encoded sRGB color.
    fn shade(rgb: [u8; 3]) -> [f32; 3] {
        rgb.map(|c| f32::from(c) / 255.)
    }
    const NO_HDR: HdrThreshold = HdrThreshold {
        headroom: 2.,
        visualize: false,
    };

    /// An HDR edit's highlights view, as Lightroom Classic 15.6 shows it: black, and
    /// each pixel whose brightest channel is above graphics white in the display's
    /// headroom color or, beyond the headroom or at the HDR limit, the other one.
    #[test]
    fn an_hdr_master_shows_its_light_above_white_by_the_headroom() {
        let pixels = [
            [0.9, 0.5, 0.2],
            [1.5, 0.2, 0.1],
            [0.3, 3.0, 0.2],
            [3.9, 3.9, 3.9],
        ];
        let view = view_hdr(rendered(&pixels), ClipSide::Highlights, NO_HDR, 4.).pixels;
        assert_eq!(
            view,
            [
                [0.; 3],
                shade(HdrLight::WITHIN_COLOR),
                shade(HdrLight::BEYOND_COLOR),
                shade(HdrLight::BEYOND_COLOR),
            ]
        );
    }

    /// The brightest channel is the master's, in ProPhoto primaries, as Lightroom
    /// judges it: an sRGB red whose linear sRGB red is far above white but whose
    /// ProPhoto red isn't stays black (measured in Lightroom on a synthetic red).
    #[test]
    fn an_hdr_master_is_judged_in_prophoto() {
        let red = crate::color::mul(OutputSpace::ProPhoto.from_linear_srgb(), [1.7, 0., 0.]);
        assert!(red[0] < 1., "{red:?}");
        let view = view_hdr(rendered(&[red]), ClipSide::Highlights, NO_HDR, 4.).pixels;
        assert_eq!(view, [[0.; 3]]);
    }

    /// With Visualize HDR on, the light above white takes its stop's color, as
    /// Lightroom's view does then.
    #[test]
    fn visualize_hdr_colors_the_view_by_stop() {
        let visualize = HdrThreshold {
            visualize: true,
            ..NO_HDR
        };
        // Just above white too: it is marked without Visualize HDR.
        let pixels = [
            [0.5; 3],
            [1.5, 0., 0.],
            [3., 0., 0.],
            [12., 0., 0.],
            [1.0004; 3],
        ];
        let view = view_hdr(rendered(&pixels), ClipSide::Highlights, visualize, 16.).pixels;
        let stop = |k: usize| shade(HDR_STOP_COLORS[k]);
        assert_eq!(view, [[0.; 3], stop(0), stop(1), stop(3), stop(0)]);
    }

    /// The shadows' view of an HDR master is the SDR one: white, with each channel
    /// at or below the Melissa threshold taken out.
    #[test]
    fn an_hdr_master_shows_its_shadows_per_channel() {
        let low = srgb_decode(SHADOW_CLIP);
        let pixels = [[2., 0.5, 0.2], [0.5, 0.5, low], [low; 3]];
        let view = view_hdr(rendered(&pixels), ClipSide::Shadows, NO_HDR, 4.).pixels;
        assert_eq!(view, [[1.; 3], [1., 1., 0.], [0.; 3]]);
    }
}
