//! Lightroom's threshold view of a Basic tone slider held with Alt (Option): which
//! channels clip, shown in place of the photo. Clipping is judged in Melissa RGB
//! (ProPhoto primaries with the sRGB tone curve), as Lightroom judges its histogram,
//! from a render that ends in ProPhoto instead of sRGB. A color the edit leaves
//! saturated beyond sRGB is clipped only by the conversion to sRGB, not by the tone
//! controls, so it shows as unclipped, as it does in Lightroom.
use crate::camera_data::CameraImage;
use crate::color::{OutputSpace, srgb_decode};
use crate::develop::geometry::Geometry;
use crate::model::recipe::Recipe;
use crate::rendered::{ClipSide, HIGHLIGHT_CLIP, Rendered, SHADOW_CLIP};

/// The view of `side` for `prophoto`, a render encoded in ProPhoto (ROMM RGB), as
/// encoded sRGB. The highlights' is black, with each pixel's clipping channels at full
/// strength, so a pixel clipping in red alone is red and one clipping in all three
/// white. The shadows' is white, with each crushed channel taken out, so a pixel
/// crushed in all three is black. Each channel is clipped or not, with no ramp
/// toward the threshold, as Lightroom Classic 15.6 shows it
/// (docs/color-pipeline.md#display). A pixel [`mark_outside`] marked has no photo, so
/// it shows as unclipped: Lightroom leaves those corners out of its view.
pub(crate) fn view(prophoto: Rendered, side: ClipSide) -> Rendered {
    // The Melissa thresholds, [`HIGHLIGHT_CLIP`] and [`SHADOW_CLIP`] in the sRGB
    // curve, as ROMM-encoded values: both curves rise, so comparing them is the same.
    let romm = |melissa: f32| OutputSpace::ProPhoto.encode(srgb_decode(melissa));
    let (high, low) = (romm(HIGHLIGHT_CLIP), romm(SHADOW_CLIP));
    let lit = |on: bool| if on { 1. } else { 0. };
    let mut out = prophoto;
    for p in &mut out.pixels {
        let outside = p.iter().all(|v| v.is_nan());
        *p = p.map(|v| match side {
            ClipSide::Highlights => lit(!outside && v >= high),
            ClipSide::Shadows => lit(outside || v > low),
        });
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
}
