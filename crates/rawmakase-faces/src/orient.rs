//! A photo's EXIF orientation, for the tests: an image as stored turned upright for
//! the models, which are trained on upright faces, and what they find mapped back to
//! the frame it is stored in. The app's sources are upright already (its embedded
//! previews and decoded files are turned by their orientation as they are read).

use crate::image::RgbImage;

/// EXIF orientation 1 to 8; anything else counts as 1 (as stored).
fn code(orientation: u8) -> u8 {
    if (1..=8).contains(&orientation) {
        orientation
    } else {
        1
    }
}

/// Whether the orientation turns the image a quarter, swapping its sides.
fn quarter(orientation: u8) -> bool {
    code(orientation) >= 5
}

/// The upright image's width and height.
pub(crate) fn upright_size(orientation: u8, width: usize, height: usize) -> (usize, usize) {
    if quarter(orientation) {
        (height, width)
    } else {
        (width, height)
    }
}

/// Where upright point `(u, v)` is in the stored image of `width × height` pixels, in
/// pixel coordinates (pixel `(i, j)` at `(i, j)`).
pub(crate) fn to_stored(
    orientation: u8,
    width: usize,
    height: usize,
    [u, v]: [f32; 2],
) -> [f32; 2] {
    let (w, h) = ((width - 1) as f32, (height - 1) as f32);
    match code(orientation) {
        2 => [w - u, v],
        3 => [w - u, h - v],
        4 => [u, h - v],
        5 => [v, u],
        6 => [v, h - u],
        7 => [w - v, h - u],
        8 => [w - v, u],
        _ => [u, v],
    }
}

/// The image turned upright as `orientation` says, as RGB bytes of
/// [`upright_size`]. `None` when it is upright already.
pub(crate) fn upright(image: &RgbImage<'_>, orientation: u8) -> Option<Vec<u8>> {
    if code(orientation) == 1 {
        return None;
    }
    let (width, height) = (image.width(), image.height());
    let (uw, uh) = upright_size(orientation, width, height);
    let mut out = vec![0u8; uw * uh * 3];
    for v in 0..uh {
        for u in 0..uw {
            let [x, y] = to_stored(orientation, width, height, [u as f32, v as f32]);
            let from = (y as usize * width + x as usize) * 3;
            out[(v * uw + u) * 3..][..3].copy_from_slice(&image.pixels()[from..from + 3]);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 3 × 2 image whose pixels are numbered 0 to 5 in their red byte.
    fn numbered() -> Vec<u8> {
        (0..6u8).flat_map(|n| [n, 0, 0]).collect()
    }

    fn reds(bytes: &[u8]) -> Vec<u8> {
        bytes.chunks(3).map(|p| p[0]).collect()
    }

    #[test]
    fn each_orientation_turns_the_image_upright() {
        let pixels = numbered();
        let image = RgbImage::new(3, 2, &pixels).unwrap();
        // Stored:  0 1 2 / 3 4 5.
        assert!(upright(&image, 1).is_none());
        assert!(upright(&image, 0).is_none());
        assert_eq!(reds(&upright(&image, 2).unwrap()), [2, 1, 0, 5, 4, 3]);
        assert_eq!(reds(&upright(&image, 3).unwrap()), [5, 4, 3, 2, 1, 0]);
        assert_eq!(reds(&upright(&image, 4).unwrap()), [3, 4, 5, 0, 1, 2]);
        // A quarter clockwise (6): the left column, bottom first, becomes the top row.
        assert_eq!(reds(&upright(&image, 6).unwrap()), [3, 0, 4, 1, 5, 2]);
        assert_eq!(reds(&upright(&image, 8).unwrap()), [2, 5, 1, 4, 0, 3]);
        assert_eq!(reds(&upright(&image, 5).unwrap()), [0, 3, 1, 4, 2, 5]);
        assert_eq!(reds(&upright(&image, 7).unwrap()), [5, 2, 4, 1, 3, 0]);
        assert_eq!(upright_size(6, 3, 2), (2, 3));
    }

    #[test]
    fn a_point_found_upright_maps_back_to_its_stored_pixel() {
        let pixels = numbered();
        let image = RgbImage::new(3, 2, &pixels).unwrap();
        for o in 1..=8 {
            let turned = upright(&image, o).unwrap_or_else(|| pixels.clone());
            let (uw, uh) = upright_size(o, 3, 2);
            for v in 0..uh {
                for u in 0..uw {
                    let [x, y] = to_stored(o, 3, 2, [u as f32, v as f32]);
                    let stored = pixels[(y as usize * 3 + x as usize) * 3];
                    assert_eq!(turned[(v * uw + u) * 3], stored, "orientation {o}");
                }
            }
        }
    }
}
