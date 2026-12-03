//! Lightroom's threshold view of a Basic tone slider held with Alt (Option): which
//! channels clip, shown in place of the photo. Clipping is judged in Melissa RGB
//! (ProPhoto primaries with the sRGB tone curve), as Lightroom judges its histogram,
//! from a render that ends in ProPhoto instead of sRGB. A color the edit leaves
//! saturated beyond sRGB is clipped only by the conversion to sRGB, not by the tone
//! controls, so it shows as unclipped, as it does in Lightroom.
use crate::color::{OutputSpace, srgb_decode};
use crate::rendered::{ClipSide, HIGHLIGHT_CLIP, Rendered, SHADOW_CLIP};

/// The view of `side` for `prophoto`, a render encoded in ProPhoto (ROMM RGB), as
/// encoded sRGB. The highlights' is black, with each pixel's clipping channels at full
/// strength, so a pixel clipping in red alone is red and one clipping in all three
/// white. The shadows' is white, with each crushed channel taken out, so a pixel
/// crushed in all three is black. Each channel is clipped or not, with no ramp
/// toward the threshold, as Lightroom Classic 15.6 shows it
/// (docs/color-pipeline.md#display). A pixel `outside` the photo (one flag per pixel,
/// [`crate::develop::pipeline::outside_photo`]) renders white but is not part of the
/// photo, so it shows as unclipped: Lightroom leaves those corners out of the view.
pub(crate) fn view(prophoto: Rendered, side: ClipSide, outside: &[bool]) -> Rendered {
    // The Melissa thresholds, [`HIGHLIGHT_CLIP`] and [`SHADOW_CLIP`] in the sRGB
    // curve, as ROMM-encoded values: both curves rise, so comparing them is the same.
    let romm = |melissa: f32| OutputSpace::ProPhoto.encode(srgb_decode(melissa));
    let (high, low) = (romm(HIGHLIGHT_CLIP), romm(SHADOW_CLIP));
    let lit = |on: bool| if on { 1. } else { 0. };
    let mut out = prophoto;
    assert_eq!(out.pixels.len(), outside.len(), "One flag per pixel");
    for (p, &outside) in out.pixels.iter_mut().zip(outside) {
        *p = p.map(|v| match side {
            ClipSide::Highlights => lit(!outside && v >= high),
            ClipSide::Shadows => lit(outside || v > low),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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
            view(rendered(&pixels), ClipSide::Highlights, &[false; 4]).pixels,
            [[0.; 3], [1., 0., 0.], [1.; 3], [0.; 3]]
        );
        assert_eq!(
            view(rendered(&pixels), ClipSide::Shadows, &[false; 4]).pixels,
            [[1.; 3], [1., 1., 0.], [1.; 3], [0.; 3]]
        );
    }

    /// A pixel outside the photo renders white but shows unclipped in both views.
    #[test]
    fn a_pixel_outside_the_photo_is_not_clipped() {
        let pixels = [[1.; 3], [1.; 3], [0.; 3]];
        let outside = [true, false, false];
        assert_eq!(
            view(rendered(&pixels), ClipSide::Highlights, &outside).pixels,
            [[0.; 3], [1.; 3], [0.; 3]]
        );
        assert_eq!(
            view(rendered(&pixels), ClipSide::Shadows, &outside).pixels,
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
            view(rendered(&pixels), ClipSide::Shadows, &[false; 3]).pixels,
            [[1.; 3], [1.; 3], [0.; 3]]
        );
        assert_eq!(
            view(rendered(&pixels), ClipSide::Highlights, &[false; 3]).pixels,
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
            view(rendered(&pixels), ClipSide::Highlights, &[false; 4]).pixels,
            [[1.; 3], [0.; 3], [0.; 3], [0.; 3]]
        );
        assert_eq!(
            view(rendered(&pixels), ClipSide::Shadows, &[false; 4]).pixels,
            [[1.; 3], [1.; 3], [0.; 3], [1.; 3]]
        );
    }
}
