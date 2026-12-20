//! Image space: positions normalised to the oriented photo before lens correction,
//! Transform, crop and straightening, where masks, spots and red eye corrections are
//! kept, so they stay on the photo whatever those settings do. Sizes are fractions
//! of the long edge.
use crate::camera_data::CameraImage;

/// Image space of one decoded image (or pyramid level) of a photo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageFrame {
    width: u32,
    height: u32,
    /// The camera's default crop, as fractions of the decoded image: left, top, width,
    /// height.
    pub inset: [f32; 4],
    /// Quarter turns of the camera orientation.
    pub turns: u8,
    /// A horizontal reflection after the camera turn.
    pub mirrored: bool,
}
impl ImageFrame {
    pub fn new(im: &CameraImage) -> Self {
        Self::with_size(&im.metadata, im.width, im.height)
    }
    /// The frame from metadata alone, as when a Lightroom edit is converted before the
    /// photo is decoded.
    pub fn for_metadata(m: &crate::camera_data::Metadata) -> Self {
        Self::with_size(m, m.width.max(1), m.height.max(1))
    }
    fn with_size(m: &crate::camera_data::Metadata, width: u32, height: u32) -> Self {
        let cw = if m.crop_width > 0 && m.crop_width <= m.width {
            m.crop_width as f32 / m.width as f32
        } else {
            1.
        };
        let ch = if m.crop_height > 0 && m.crop_height <= m.height {
            m.crop_height as f32 / m.height as f32
        } else {
            1.
        };
        let orientation = super::orientation::Orientation::from_flip(m.flip);
        Self {
            width,
            height,
            inset: [
                if m.width > 0 && m.crop_left.saturating_add(m.crop_width) <= m.width {
                    m.crop_left as f32 / m.width as f32
                } else {
                    (1. - cw) / 2.
                },
                if m.height > 0 && m.crop_top.saturating_add(m.crop_height) <= m.height {
                    m.crop_top as f32 / m.height as f32
                } else {
                    (1. - ch) / 2.
                },
                cw,
                ch,
            ],
            turns: orientation.turns,
            mirrored: orientation.mirrored,
        }
    }
    /// Lightroom positions refer to the recorded pixels even for rendered files,
    /// whose decoder has already turned the pixels and dimensions upright.
    pub fn for_lightroom(m: &crate::camera_data::Metadata) -> Self {
        let mut frame = Self::for_metadata(m);
        if m.is_rendered() {
            let source = super::orientation::Orientation::source(m);
            frame.turns = source.turns;
            frame.mirrored = source.mirrored;
            if frame.turns % 2 == 1 {
                std::mem::swap(&mut frame.width, &mut frame.height);
            }
        }
        frame
    }
    /// The turns and flips from recorded pixels to the displayed photo. Moving
    /// the recipe's turn past a camera reflection reverses the turn.
    pub fn displayed(&self, r: &super::recipe::Recipe) -> (u8, bool, bool) {
        let rotation = if self.mirrored {
            4 - r.rotation % 4
        } else {
            r.rotation
        };
        (
            (self.turns + rotation) % 4,
            self.mirrored != r.flip_x,
            r.flip_y,
        )
    }
    /// Oriented size in decoded pixels.
    pub fn size(&self) -> [f32; 2] {
        let w = self.width as f32 * self.inset[2];
        let h = self.height as f32 * self.inset[3];
        if self.turns % 2 == 1 { [h, w] } else { [w, h] }
    }
    /// Width over height of the oriented photo.
    pub fn aspect(&self) -> f32 {
        let [w, h] = self.size();
        w / h
    }
    /// The long-edge units of this frame, in which masks' and spots' sizes
    /// and distances are measured.
    pub fn long_edges(&self) -> LongEdge {
        LongEdge::new(self.aspect())
    }
    /// Long edge in decoded pixels, the unit of image-space sizes.
    pub fn long_edge(&self) -> f32 {
        let [w, h] = self.size();
        w.max(h)
    }
    /// Image-space position of decoded sample coordinates (pixel `i` centred at `i`).
    pub fn to_image(&self, sx: f32, sy: f32) -> [f32; 2] {
        let x = ((sx + 0.5) / self.width as f32 - self.inset[0]) / self.inset[2];
        let y = ((sy + 0.5) / self.height as f32 - self.inset[1]) / self.inset[3];
        self.from_unrotated([x, y])
    }
    /// Image-space position of a point in the unrotated frame (normalised to the
    /// default crop, before the camera orientation), where Lightroom keeps positions.
    pub fn from_unrotated(&self, p: [f32; 2]) -> [f32; 2] {
        let [x, y] = turn((4 - self.turns) % 4, p[0], p[1]);
        [if self.mirrored { 1. - x } else { x }, y]
    }
    /// The inverse of [`Self::from_unrotated`].
    pub fn to_unrotated(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        turn(self.turns, if self.mirrored { 1. - x } else { x }, y)
    }
    /// A reflection reverses the sign of an angle or an ellipse's tilt.
    pub fn handed(&self, v: f32) -> f32 {
        if self.mirrored { -v } else { v }
    }
    /// Image-space `[left, top, right, bottom]` of a rectangle in the unrotated frame,
    /// such as the camera's aspect-ratio crop.
    pub fn rect_from_unrotated(&self, [l, t, r, b]: [f32; 4]) -> [f32; 4] {
        let [x0, y0] = self.from_unrotated([l, t]);
        let [x1, y1] = self.from_unrotated([r, b]);
        [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
    }
    /// The unrotated frame's `[left, top, right, bottom]` of an image-space rectangle,
    /// as Lightroom records crops; the inverse of [`Self::rect_from_unrotated`].
    pub fn rect_to_unrotated(&self, [l, t, r, b]: [f32; 4]) -> [f32; 4] {
        let [x0, y0] = self.to_unrotated([l, t]);
        let [x1, y1] = self.to_unrotated([r, b]);
        [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
    }
    /// Decoded sample coordinates of an image-space position.
    pub fn to_source(&self, p: [f32; 2]) -> [f32; 2] {
        let [x, y] = self.to_unrotated(p);
        [
            (self.inset[0] + x * self.inset[2]) * self.width as f32 - 0.5,
            (self.inset[1] + y * self.inset[3]) * self.height as f32 - 0.5,
        ]
    }
}
/// Image-space positions scaled to long-edge units. Both axes then share one unit, so a
/// distance measures the same along x and y and a brush's circle stays round on a photo
/// of any aspect.
#[derive(Clone, Copy, Debug)]
pub struct LongEdge {
    aspect: f32,
    scale: [f32; 2],
}
impl LongEdge {
    /// The long-edge units of a photo `aspect` wide for each unit of height,
    /// the image frame's as [`ImageFrame::aspect`] gives it
    /// ([`ImageFrame::long_edges`]), never a cropped view's.
    pub fn new(aspect: f32) -> Self {
        Self {
            aspect,
            scale: if aspect >= 1. {
                [1., 1. / aspect]
            } else {
                [aspect, 1.]
            },
        }
    }
    /// Long-edge units of image-space position `p`.
    pub fn to(&self, p: [f32; 2]) -> [f32; 2] {
        [p[0] * self.scale[0], p[1] * self.scale[1]]
    }
    /// The image-space position of `p` in long-edge units; the inverse of [`Self::to`].
    pub fn from(&self, p: [f32; 2]) -> [f32; 2] {
        [p[0] / self.scale[0], p[1] / self.scale[1]]
    }
    /// The factors [`Self::to`] multiplies x and y by.
    pub fn scale(&self) -> [f32; 2] {
        self.scale
    }
    /// A length of `r` long edges as image-space radii along x and y: a
    /// circle's, as a spot, a red eye correction or a Generate region
    /// measures it. Its own arithmetic, not [`Self::from`]'s: the two differ
    /// in the last bit, and what is stored and found through it stays as it
    /// was.
    pub fn radii(&self, r: f32) -> (f32, f32) {
        if self.aspect >= 1. {
            (r, r * self.aspect)
        } else {
            (r / self.aspect, r)
        }
    }
}
/// How much Straighten enlarges a `width` by `height` photo turned by `degrees`, so
/// that the photo fills its own frame with no white corners: the photo behind a crop
/// of 0–1 is `width / zoom` by `height / zoom` of the turned photo. Only the ratio of
/// `width` to `height` matters, and swapping them gives the same zoom.
pub fn straighten_zoom(degrees: f32, [width, height]: [f32; 2]) -> f32 {
    let (s, c) = degrees.to_radians().sin_cos();
    let (s, c) = (s.abs(), c.abs());
    (c + s * height / width).max(c + s * width / height)
}
/// The crop as rendered on a `size` photo Straighten turns by `degrees`: `crop` (0–1
/// of the turned photo, enlarged by [`straighten_zoom`]) where it lies on the photo, else
/// its part inside 0–1, which always does, or the whole frame when less than 1% of a
/// side is left there.
///
/// A crop read from Lightroom keeps its place where it reaches past 0–1 on the photo
/// (`xmp/crop.rs`). Once Straighten changes, or the crop is pasted onto a photo of
/// another aspect, part of it can lie past the photo, which has no pixel there.
/// Lightroom refits its crop then; RAWmakase keeps the stored crop, so turning back
/// brings it back, and renders and writes this one. Upright, the Transform sliders and
/// manual Distortion come after and render white where they leave no pixel.
pub fn crop_as_rendered(crop: [f32; 4], degrees: f32, size: [f32; 2]) -> [f32; 4] {
    if crop.iter().all(|v| (0. ..=1.).contains(v)) || on_photo(crop, degrees, size) {
        return crop;
    }
    let inside = crop.map(|v| v.clamp(0., 1.));
    if inside[2] - inside[0] >= 0.01 && inside[3] - inside[1] >= 0.01 {
        inside
    } else {
        [0., 0., 1., 1.]
    }
}
/// Whether `crop` lies on the photo, to 1e-4 of a side for the six decimals Lightroom
/// writes. The photo and the crop are both convex, so checking the corners is enough.
fn on_photo([left, top, right, bottom]: [f32; 4], degrees: f32, [w, h]: [f32; 2]) -> bool {
    let zoom = straighten_zoom(degrees, [w, h]);
    let (s, c) = degrees.to_radians().sin_cos();
    let inside = |v: f32| (-1e-4..=1. + 1e-4).contains(&v);
    [[left, top], [right, top], [left, bottom], [right, bottom]]
        .into_iter()
        .all(|[x, y]| {
            let x = (x - 0.5) * w / zoom;
            let y = (y - 0.5) * h / zoom;
            inside((c * x + s * y) / w + 0.5) && inside((-s * x + c * y) / h + 0.5)
        })
}
/// `turns` quarter turns of normalised coordinates, as `Geometry::source` applies them.
pub fn turn(turns: u8, x: f32, y: f32) -> [f32; 2] {
    match turns % 4 {
        1 => [y, 1. - x],
        2 => [1. - x, 1. - y],
        3 => [1. - y, x],
        _ => [x, y],
    }
}

#[cfg(test)]
mod tests {
    use super::LongEdge;

    /// Long-edge units as brush strokes, gradients and spots have always
    /// measured them, bit for bit: masks' rasters are cached by `scale`, and
    /// spots, red eye corrections and Generate regions by `radii`.
    #[test]
    fn long_edges_keep_their_arithmetic() {
        for aspect in [1.5f32, 1., 2. / 3., 1.3333334, 0.75] {
            let units = LongEdge::new(aspect);
            let scale = if aspect >= 1. {
                [1., 1. / aspect]
            } else {
                [aspect, 1.]
            };
            assert_eq!(units.scale().map(f32::to_bits), scale.map(f32::to_bits));
            let p = [0.3f32, 0.7];
            let to = units.to(p);
            assert_eq!(to, [p[0] * scale[0], p[1] * scale[1]]);
            assert_eq!(units.from(to), [to[0] / scale[0], to[1] / scale[1]]);
            let r = 0.05f32;
            let radii = if aspect >= 1. {
                (r, r * aspect)
            } else {
                (r / aspect, r)
            };
            let got = units.radii(r);
            assert_eq!(
                (got.0.to_bits(), got.1.to_bits()),
                (radii.0.to_bits(), radii.1.to_bits())
            );
        }
    }

    use super::*;
    fn image(flip: i32) -> CameraImage {
        CameraImage {
            width: 300,
            height: 200,
            pixels: vec![[0.2; 3]; 300 * 200].into(),
            metadata: crate::camera_data::Metadata {
                width: 300,
                height: 200,
                crop_left: 10,
                crop_top: 6,
                crop_width: 280,
                crop_height: 190,
                flip,
                wb: [1.; 3],
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
            recovered: Default::default(),
        }
    }
    #[test]
    fn image_frame_round_trips_every_orientation() {
        for flip in 0..8 {
            let f = ImageFrame::new(&image(flip));
            for p in [[0.1, 0.2], [0.5, 0.5], [0.93, 0.07]] {
                let [x, y] = f.to_source(p);
                let q = f.to_image(x, y);
                assert!((p[0] - q[0]).abs() < 1e-5 && (p[1] - q[1]).abs() < 1e-5);
            }
            let size = f.size();
            let turned = flip >= 4;
            assert_eq!(size, if turned { [190., 280.] } else { [280., 190.] });
        }
    }
    /// The camera's aspect-ratio crop is a crop of the unrotated frame; a photo held
    /// upright starts from the same area of the sensor, turned with it.
    #[test]
    fn camera_crop_turns_with_the_photo() {
        let square = [1. / 6., 0., 5. / 6., 1.];
        for (flip, want) in [
            (0, square),
            (3, square),
            (6, [0., 1. / 6., 1., 5. / 6.]),
            (5, [0., 1. / 6., 1., 5. / 6.]),
        ] {
            let mut m = image(flip).metadata;
            m.camera_crop = Some([1. / 6., 0., 5. / 6., 1.]);
            let crop = crate::model::recipe::Recipe::for_metadata(&m).crop;
            for (got, want) in crop.iter().zip(want) {
                assert!((got - want).abs() < 1e-6, "flip {flip}: {crop:?}");
            }
        }
        // An off-centre crop keeps its place on the sensor.
        let mut m = image(6).metadata;
        m.camera_crop = Some([0., 0., 0.5, 1.]);
        let [x, y] = ImageFrame::for_metadata(&m).from_unrotated([0.25, 0.5]);
        let crop = crate::model::recipe::Recipe::for_metadata(&m).crop;
        assert!(
            crop[0] <= x && x <= crop[2] && crop[1] <= y && y <= crop[3],
            "{crop:?}"
        );
    }
}
