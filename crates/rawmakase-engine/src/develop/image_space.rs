//! Image space, where retouching and masks keep their positions, and its mapping to
//! and from the rendered view.
//!
//! Image space is the photo as the camera oriented it, within the camera's default
//! crop, normalised to 0–1 on both axes, before lens correction, Transform, crop,
//! straightening and the user's rotation and flips. A spot stays on the dust particle
//! whatever those settings do.
use super::Geometry;
use crate::camera_data::{CameraImage, Metadata};
use crate::develop::recipe::RenderedRecipe;
use crate::model::image_frame::ImageFrame;
use crate::model::recipe::Recipe;

/// Lens distortion as a map of positions: from a corrected position (what
/// `Geometry::source` returns) to where it samples the decoded image, for green.
#[derive(Clone)]
pub(crate) struct LensMap<'a> {
    /// The photo's own correction, or one made for this edit (a Lensfun lens's).
    pub(crate) lens: std::borrow::Cow<'a, crate::optics::LensCorrection>,
    /// Measured lateral chromatic aberration replacing the lens data's own.
    pub(crate) chromatic: Option<&'a [crate::optics::Radial; 2]>,
    pub(crate) center: [f32; 2],
    pub(crate) half: f32,
    pub(crate) fill: f32,
    /// Lightroom's profile Distortion amount (1 = 100%).
    pub(crate) amount: f32,
}
impl<'a> LensMap<'a> {
    pub(crate) fn new(im: &'a CameraImage, r: &Recipe) -> Option<Self> {
        let chromatic = crate::lens::auto_ca::measured(im).filter(|_| r.lens_ca);
        Self::with(&im.metadata, [im.width, im.height], r, chromatic)
    }
    /// As [`Self::new`], ignoring any measured Auto CA on `im` so callers that run on
    /// the UI thread before Auto CA is primed can inspect profile-driven CA without
    /// pixel work or priming races.
    pub(crate) fn without_auto_ca(im: &'a CameraImage, r: &Recipe) -> Option<Self> {
        Self::with(&im.metadata, [im.width, im.height], r, None)
    }
    /// The map of positions for a photo of metadata `m` that isn't decoded, at its
    /// full size. Without the lateral chromatic aberration measured on its pixels,
    /// which moves only red and blue, so green's positions are the decoded photo's.
    fn for_metadata(m: &'a Metadata, r: &Recipe) -> Option<Self> {
        Self::with(m, [m.width.max(1), m.height.max(1)], r, None)
    }
    /// For a photo of metadata `m` decoded at `size` pixels.
    fn with(
        m: &'a Metadata,
        size: [u32; 2],
        r: &Recipe,
        chromatic: Option<&'a [crate::optics::Radial; 2]>,
    ) -> Option<Self> {
        let lens = match r.lens_correction(m) {
            Some(lens) => lens,
            // Measured chromatic aberration and manual Vignetting are applied while
            // sampling, as lens corrections are, also without lens data.
            None => {
                if chromatic.is_none() && r.manual_vignette().is_none() {
                    return None;
                }
                std::borrow::Cow::Borrowed(&crate::optics::NO_CORRECTION)
            }
        };
        // Camera data standing in for an Adobe profile's distortion renders, and is
        // framed, as that profile is.
        let stand_in = crate::lens::lcp::stand_in_as_profile(m, &lens);
        let as_profile = stand_in.is_some();
        let lens = stand_in.map_or(lens, std::borrow::Cow::Owned);
        let (w, h) = (size[0] as f32, size[1] as f32);
        let amount = r.lens_amounts(m)[0];
        let [cx, cy] = Self::centre_of(m, r);
        Some(Self {
            chromatic,
            center: [cx * w, cy * h],
            half: (w * w + h * h).sqrt() * 0.5,
            fill: Self::fill(m, size, &lens, amount, as_profile),
            lens,
            amount,
        })
    }
    /// The optical centre, in fractions of the decoded image: the applied correction's,
    /// else the one Remove Chromatic Aberration measured about (the camera's, also when
    /// an edit leaves its correction off). Vignetting shares it (`VignetteField`).
    pub(crate) fn centre(im: &CameraImage, r: &Recipe) -> [f32; 2] {
        Self::centre_of(&im.metadata, r)
    }
    /// [`Self::centre`] for a photo of metadata `m`.
    fn centre_of(m: &Metadata, r: &Recipe) -> [f32; 2] {
        r.lens_correction(m)
            .map_or_else(|| crate::lens::auto_ca::centre(m), |l| l.centre)
    }
    /// The camera's built-in lens distortion at 100%, when the file ships one on by
    /// default. Used by `measurement_source` to clamp optical black corners that the
    /// built-in correction crops away.
    pub(crate) fn builtin_default(im: &'a CameraImage) -> Option<Self> {
        let lens = im
            .metadata
            .lens
            .as_ref()
            .filter(|l| l.default_on && l.distortion.is_some())?;
        let (w, h) = (im.width as f32, im.height as f32);
        Some(Self {
            chromatic: None,
            center: [lens.centre[0] * w, lens.centre[1] * h],
            half: (w * w + h * h).sqrt() * 0.5,
            fill: Self::fill(&im.metadata, [im.width, im.height], lens, 1., false),
            lens: std::borrow::Cow::Borrowed(lens),
            amount: 1.,
        })
    }
    /// The scale that keeps green's samples for the photo's edge inside the decoded
    /// image: the camera's default crop. Sony's built-in correction is the camera's
    /// own, whose JPEG is its aspect-ratio crop of the sensor (the ZV-1's 16:9 of 3:2),
    /// so only that crop's edge has to stay inside. Camera data standing in for an
    /// Adobe profile (`as_profile`) is framed as that profile is instead: by the
    /// default crop's edge, zooming out too.
    fn fill(
        m: &Metadata,
        size: [u32; 2],
        lens: &crate::optics::LensCorrection,
        amount: f32,
        as_profile: bool,
    ) -> f32 {
        let sony = !as_profile
            && lens.source == crate::optics::LensCorrection::SONY_BUILTIN
            && m.make.eq_ignore_ascii_case("sony");
        let inset = ImageFrame::for_metadata(m).inset;
        let [l, t, rt, b] = m.camera_crop.filter(|_| sony).unwrap_or([0., 0., 1., 1.]);
        let (w, h) = (size[0] as f32, size[1] as f32);
        let x = |v: f32| (inset[0] + v * inset[2]) * w;
        let y = |v: f32| (inset[1] + v * inset[3]) * h;
        let frame = [x(l), y(t), x(rt), y(b)];
        if as_profile {
            lens.profile_fill_scale(amount, [w, h], frame)
        } else {
            lens.fill_scale(amount, [w, h], frame)
        }
    }
    /// Offset from the optical centre, scaled by the fill, and the per-channel radial
    /// scale.
    pub(crate) fn scales(&self, x: f32, y: f32) -> ([f32; 2], [f32; 3]) {
        let dx = (x + 0.5 - self.center[0]) * self.fill;
        let dy = (y + 0.5 - self.center[1]) * self.fill;
        let r = (dx * dx + dy * dy).sqrt() / self.half;
        let scale = self.lens.radial_scale_ca(r, self.amount, self.chromatic);
        ([dx, dy], scale)
    }
    pub(crate) fn forward(&self, x: f32, y: f32) -> [f32; 2] {
        let ([dx, dy], scale) = self.scales(x, y);
        [
            self.center[0] + dx * scale[1] - 0.5,
            self.center[1] + dy * scale[1] - 0.5,
        ]
    }
    /// The corrected position that samples decoded position (`x`, `y`): the radius is
    /// found with a few Newton steps, the direction is kept.
    pub(crate) fn inverse(&self, x: f32, y: f32) -> [f32; 2] {
        let qx = x + 0.5 - self.center[0];
        let qy = y + 0.5 - self.center[1];
        let target = (qx * qx + qy * qy).sqrt();
        if target < 1e-6 {
            return [x, y];
        }
        let f = |rho: f32| rho * self.lens.radial_scale_with(rho / self.half, self.amount)[1];
        let mut rho = target;
        for _ in 0..8 {
            let h = self.half * 1e-3;
            let slope = (f(rho + h) - f(rho - h)) / (2. * h);
            if slope.abs() < 1e-6 {
                break;
            }
            let step = (f(rho) - target) / slope;
            rho = (rho - step).max(0.);
            if step.abs() < 1e-4 {
                break;
            }
        }
        let k = rho / target / self.fill;
        [self.center[0] + qx * k - 0.5, self.center[1] + qy * k - 0.5]
    }
}

/// The mapping between rendered output coordinates (0–1 over the cropped view) and
/// image space, for one image and recipe.
pub struct ViewMapping<'a> {
    pub geometry: Geometry,
    frame: ImageFrame,
    lens: Option<LensMap<'a>>,
}
impl<'a> ViewMapping<'a> {
    pub fn new(im: &'a CameraImage, r: &Recipe) -> Self {
        Self {
            geometry: Geometry::new(im, r, 0),
            frame: ImageFrame::new(im),
            lens: LensMap::new(im, r),
        }
    }
    /// The mapping for a photo of metadata `m` that isn't decoded, such as one
    /// the Library shows a stored render of: where its points are as `r`
    /// renders it. Its positions are the decoded photo's; what needs the
    /// photo's pixels measured (Upright's and Straighten's Auto, before they
    /// are) is the recipe's to have.
    pub fn for_metadata(m: &'a Metadata, r: &Recipe) -> Self {
        Self {
            geometry: Geometry::for_metadata(m, r),
            frame: ImageFrame::for_metadata(m),
            lens: LensMap::for_metadata(m, r),
        }
    }
    pub fn frame(&self) -> &ImageFrame {
        &self.frame
    }
    /// Image-space position shown at view position (`u`, `v`).
    pub fn to_image(&self, u: f32, v: f32) -> [f32; 2] {
        let [x, y] = self.geometry.source(u, v);
        let [x, y] = self.lens.as_ref().map_or([x, y], |l| l.forward(x, y));
        self.frame.to_image(x, y)
    }
    /// View position where image-space position `p` is shown.
    pub fn to_view(&self, p: [f32; 2]) -> [f32; 2] {
        let [x, y] = self.frame.to_source(p);
        let [x, y] = self.lens.as_ref().map_or([x, y], |l| l.inverse(x, y));
        self.geometry.view(x, y)
    }
    /// [`ViewMapping::to_view`], or `None` when Upright's perspective puts `p` behind
    /// the camera ([`Geometry::view_in_front`]).
    pub fn to_view_in_front(&self, p: [f32; 2]) -> Option<[f32; 2]> {
        let [x, y] = self.frame.to_source(p);
        let [x, y] = self.lens.as_ref().map_or([x, y], |l| l.inverse(x, y));
        self.geometry.view_in_front(x, y)
    }
    /// View-space length of an image-space long-edge fraction `r` near `p`, as
    /// fractions of the view width and height.
    pub fn view_radius(&self, p: [f32; 2], r: f32) -> [f32; 2] {
        let (rx, ry) = self.frame.long_edges().radii(r);
        let c = self.to_view(p);
        let a = self.to_view([p[0] + rx, p[1]]);
        let b = self.to_view([p[0], p[1] + ry]);
        let d = |q: [f32; 2]| [q[0] - c[0], q[1] - c[1]];
        let (a, b) = (d(a), d(b));
        // The longer of the two mapped axes on each view axis, so rotation keeps size.
        [a[0].hypot(b[0]), a[1].hypot(b[1])]
    }
}

#[cfg(test)]
mod tests {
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
    fn view_mapping_round_trips_with_crop_rotation_and_transform() {
        let im = image(6);
        let mut r = Recipe {
            crop: [0.1, 0.05, 0.8, 0.9],
            straighten: 7.,
            rotation: 1,
            flip_x: true,
            ..Default::default()
        };
        r.transform.vertical = 0.3;
        r.transform.rotate = 2.;
        r.upright.mode = crate::model::transform::UprightMode::Vertical;
        r.upright.corrections = vec![[1., 0., 0., 0., 1., 0., 0., 0., 1.]; 5];
        r.upright.corrections[4] = [1.1, 0.02, -0.05, 0.03, 1.05, -0.02, 0.2, 0.01, 1.];
        let map = ViewMapping::new(&im, &r);
        for p in [[0.3, 0.4], [0.5, 0.5], [0.7, 0.2]] {
            let view = map.to_view(p);
            let back = map.to_image(view[0], view[1]);
            assert!(
                (p[0] - back[0]).abs() < 1e-4 && (p[1] - back[1]).abs() < 1e-4,
                "{p:?} {view:?} {back:?}"
            );
        }
    }
    /// From metadata alone, as for a photo not decoded, the mapping places
    /// points where it does from the decoded photo, through the crop,
    /// straightening, turn, Upright and the camera's lens distortion, and from
    /// a half-size draft as from the full-size photo.
    #[test]
    fn view_mapping_from_metadata_places_points_as_the_decoded_photo_does() {
        let mut im = image(6);
        im.metadata.lens = Some(crate::optics::LensCorrection {
            source: "Nikon built-in".into(),
            default_on: true,
            distortion: Some(crate::optics::Radial {
                knots: vec![0., 0.6, 1.2],
                values: vec![1., 1.02, 1.08],
            }),
            centre: [0.4, 0.55],
            ..Default::default()
        });
        let mut r = Recipe {
            crop: [0.1, 0.05, 0.8, 0.9],
            straighten: 7.,
            rotation: 1,
            flip_x: true,
            ..Default::default()
        };
        r.transform.vertical = 0.3;
        r.upright.mode = crate::model::transform::UprightMode::Vertical;
        r.upright.corrections = vec![[1., 0., 0., 0., 1., 0., 0., 0., 1.]; 5];
        r.upright.corrections[4] = [1.1, 0.02, -0.05, 0.03, 1.05, -0.02, 0.2, 0.01, 1.];
        let decoded = ViewMapping::new(&im, &r);
        assert!(decoded.lens.is_some(), "the lens is corrected");
        let mut draft = im.clone();
        draft.width = 150;
        draft.height = 100;
        let draft = ViewMapping::new(&draft, &r);
        let metadata = ViewMapping::for_metadata(&im.metadata, &r);
        assert_eq!(metadata.frame().aspect(), decoded.frame().aspect());
        for p in [[0.3, 0.4], [0.5, 0.5], [0.7, 0.2], [0.95, 0.9]] {
            let want = decoded.to_view_in_front(p).unwrap();
            for got in [&metadata, &draft].map(|m| m.to_view_in_front(p).unwrap()) {
                assert!(
                    (want[0] - got[0]).abs() < 1e-4 && (want[1] - got[1]).abs() < 1e-4,
                    "{p:?}: {want:?} {got:?}"
                );
            }
        }
    }
    #[test]
    fn upright_applies_in_the_recorded_frame() {
        // A photo the camera turned to portrait: Lightroom's Upright correction is in
        // the frame the camera recorded, so a shift along its x samples 10% further
        // along the decoded image's width.
        let im = image(6);
        let plain = Recipe::default();
        let mut r = plain.clone();
        r.upright.mode = crate::model::transform::UprightMode::Auto;
        r.upright.corrections = vec![[1., 0., 0., 0., 1., 0., 0., 0., 1.]; 2];
        r.upright.corrections[1] = [1., 0., 0.1, 0., 1., 0., 0., 0., 1.];
        let (a, b) = (Geometry::new(&im, &plain, 0), Geometry::new(&im, &r, 0));
        for [u, v] in [[0.3, 0.4], [0.8, 0.1]] {
            let [ax, ay] = a.source(u, v);
            let [bx, by] = b.source(u, v);
            assert!(
                (ax - bx - 28.).abs() < 1e-3 && (ay - by).abs() < 1e-3,
                "{u} {v}"
            );
        }
        // The camera's default crop starts 10 pixels in: the margin shows white.
        assert!(b.outside(5., 100.) && !b.outside(15., 100.));
    }
    #[test]
    fn lens_inverse_undoes_forward() {
        let lens = crate::optics::LensCorrection {
            distortion: Some(crate::optics::Radial {
                knots: vec![0., 0.5, 1.],
                values: vec![1., 1.02, 1.08],
            }),
            ..Default::default()
        };
        let map = LensMap {
            lens: std::borrow::Cow::Borrowed(&lens),
            chromatic: None,
            center: [150., 100.],
            half: 180.,
            fill: 0.95,
            amount: 1.,
        };
        for (x, y) in [(10., 20.), (150., 100.), (290., 190.), (40., 170.)] {
            let [fx, fy] = map.forward(x, y);
            let [bx, by] = map.inverse(fx, fy);
            assert!((bx - x).abs() < 1e-2 && (by - y).abs() < 1e-2, "{x} {y}");
        }
    }
    /// A correction centred off the image centre: the optical centre samples itself,
    /// the map inverts there too, and the far corner sets the fill.
    #[test]
    fn lens_map_is_centred_on_the_optical_centre() {
        let mut im = image(0);
        im.metadata.lens = Some(crate::optics::LensCorrection {
            source: "Nikon built-in".into(),
            default_on: true,
            distortion: Some(crate::optics::Radial {
                knots: vec![0., 0.6, 1.2],
                values: vec![1., 1.02, 1.08],
            }),
            centre: [0.4, 0.55],
            ..Default::default()
        });
        let map = LensMap::new(&im, &Recipe::default()).unwrap();
        assert_eq!(map.center, [120., 110.]);
        // Pixel 119.5 is centred on the axis: it samples itself.
        let [x, y] = map.forward(119.5, 109.5);
        assert!(
            (x - 119.5).abs() < 1e-4 && (y - 109.5).abs() < 1e-4,
            "{x} {y}"
        );
        // Points the same distance either side of the axis move by the same amount.
        let [a, _] = map.forward(119.5 - 60., 109.5);
        let [b, _] = map.forward(119.5 + 60., 109.5);
        assert!(((119.5 - a) - (b - 119.5)).abs() < 1e-3, "{a} {b}");
        for (x, y) in [(10., 20.), (290., 190.), (40., 170.), (119.5, 109.5)] {
            let [fx, fy] = map.forward(x, y);
            let [bx, by] = map.inverse(fx, fy);
            assert!((bx - x).abs() < 1e-2 && (by - y).abs() < 1e-2, "{x} {y}");
        }
        // The photo's corners sample inside the decoded image, the binding one at its
        // edge.
        let corners = [(10., 6.), (290., 6.), (10., 196.), (290., 196.)].map(|(x, y)| {
            let [sx, sy] = map.forward(x - 0.5, y - 0.5);
            (sx + 0.5, sy + 0.5)
        });
        for (x, y) in corners {
            assert!(
                (-0.01..=300.01).contains(&x) && (-0.01..=200.01).contains(&y),
                "{x} {y}"
            );
        }
        let margin = |(x, y): (f32, f32)| x.min(300. - x).min(y).min(200. - y);
        assert!(corners.iter().any(|c| margin(*c) < 0.05), "{corners:?}");
    }
    /// Remove Chromatic Aberration measures about the camera's optical centre, also when
    /// the edit leaves the camera's correction off: the map is centred there.
    #[test]
    fn measured_aberration_alone_keeps_the_cameras_centre() {
        let mut im = image(0);
        im.metadata.lens = Some(crate::optics::LensCorrection {
            source: "Nikon built-in".into(),
            distortion: Some(crate::optics::Radial {
                knots: vec![0., 1.4],
                values: vec![1., 1.05],
            }),
            centre: [0.3, 0.5],
            ..Default::default()
        });
        let ca = crate::optics::Radial {
            knots: vec![0., 1.],
            values: vec![1., 1.001],
        };
        let _ = im.metadata.lateral_ca.set(Some([ca.clone(), ca]));
        let mut r = Recipe {
            lens_ca: true,
            lens_builtin: false,
            ..Default::default()
        };
        r.effects.lens_vignette = 0.4;
        assert!(r.lens_correction(&im.metadata).is_none());
        let map = LensMap::new(&im, &r).unwrap();
        assert!((map.center[0] - 90.).abs() < 1e-3 && (map.center[1] - 100.).abs() < 1e-3);
        // The optical centre's pixel samples itself in every channel.
        let ([dx, dy], _) = map.scales(89.5, 99.5);
        assert!(dx.abs() < 1e-4 && dy.abs() < 1e-4);
        let (_, scale) = map.scales(280., 190.);
        assert!(scale[0] > scale[1]);
    }
    #[test]
    fn sony_builtin_fill_follows_the_cameras_crop_of_a_wider_sensor() {
        // A 16:9 camera crop of a 3:2 frame: the built-in correction may sample the
        // sensor beyond the crop, so it zooms less than for the whole frame.
        let correction = crate::optics::LensCorrection {
            source: crate::optics::LensCorrection::SONY_BUILTIN.into(),
            distortion: Some(crate::optics::Radial {
                knots: vec![0., 1.],
                values: vec![1., 1.08],
            }),
            ..Default::default()
        };
        let mut im = image(0);
        im.metadata.crop_left = 0;
        im.metadata.crop_top = 0;
        im.metadata.crop_width = 300;
        im.metadata.crop_height = 200;
        im.metadata.make = "SONY".into();
        im.metadata.lens = Some(correction.clone());
        let r = Recipe::default();
        let whole = correction.fill_scale(1., [300., 200.], [0., 0., 300., 200.]);
        let uncropped = LensMap::new(&im, &r).unwrap().fill;
        assert_eq!(uncropped, whole);
        im.metadata.camera_crop = Some([0., 0.0625, 1., 0.9375]);
        let cropped = LensMap::new(&im, &r).unwrap().fill;
        assert!(cropped > uncropped + 0.001, "{uncropped} {cropped}");
        // Not Sony's, or a Sony DNG's opcodes: the whole frame's corners.
        im.metadata.make = "FUJIFILM".into();
        assert_eq!(LensMap::new(&im, &r).unwrap().fill, whole);
        im.metadata.make = "SONY".into();
        im.metadata.lens = Some(crate::optics::LensCorrection {
            source: "DNG opcodes".into(),
            ..correction
        });
        assert_eq!(LensMap::new(&im, &r).unwrap().fill, whole);
    }
    /// Sony's tables standing in for an Adobe profile on a body whose own correction is
    /// lateral CA alone are framed as that profile is: zoomed out until the default
    /// crop's edge touches, with the distortion continued past the corner. A profile
    /// that keeps the camera's distortion (PreferMetadataDistort) renders this same
    /// table, so the photo frames alike with and without it.
    #[test]
    fn sony_stand_in_is_framed_as_the_profile_it_stands_in_for() {
        use crate::optics::{LensCorrection, Radial};
        let knots: Vec<f32> = (0..=32).map(|i| i as f32 / 32.).collect();
        let values: Vec<f32> = knots.iter().map(|r| 1. - 0.12 * r * r).collect();
        let slope = (values[32] - values[31]) / (knots[32] - knots[31]);
        let ca = Radial {
            knots: vec![0., 1.],
            values: vec![1., 1.0005],
        };
        let stand_in = LensCorrection {
            source: LensCorrection::SONY_BUILTIN.into(),
            default_on: true,
            vignetting: Some(Radial {
                knots: vec![0., 1.],
                values: vec![1., 1.6],
            }),
            distortion: Some(Radial {
                knots,
                values: values.clone(),
            }),
            chromatic: Some([ca.clone(), ca]),
            ..Default::default()
        };
        // What Lightroom always applies on an E-mount body: the lateral CA alone.
        let always = LensCorrection {
            vignetting: None,
            distortion: None,
            ..stand_in.clone()
        };
        let mut im = image(0);
        im.metadata.make = "SONY".into();
        im.metadata.lens = Some(always);
        im.metadata.lens_stand_in = Some(stand_in.clone());
        let on = Recipe {
            lens_profile: true,
            ..Default::default()
        };
        let (size, crop) = ([300., 200.], [10., 6., 290., 196.]);
        let map = LensMap::new(&im, &on).unwrap();
        // The rendered correction, read as an imported profile's is.
        let as_profile = |map: &LensMap| LensCorrection {
            source: format!("{}: a lens", LensCorrection::ADOBE_PROFILE),
            ..map.lens.clone().into_owned()
        };
        let framed = as_profile(&map).fill_scale(1., size, crop);
        assert!(framed > 1.03, "{framed}");
        assert_eq!(map.fill, framed);
        assert_eq!(map.lens.source, LensCorrection::SONY_BUILTIN);
        // Past the corner the table follows its end slope out to the largest zoom out.
        let d = map.lens.distortion.as_ref().unwrap();
        let reach = stand_in.reach(size);
        assert!(
            (*d.knots.last().unwrap() - reach * LensCorrection::ADOBE_MAX_FILL).abs() < 1e-5,
            "last knot {:?}",
            d.knots.last()
        );
        let r = reach * map.fill;
        assert!((d.eval(r) - (values[32] + slope * (r - 1.))).abs() < 1e-5);
        // The profile's Distortion amount scales it, and the frame follows.
        let more = Recipe {
            lens_distortion: 1.5,
            ..on.clone()
        };
        let stronger = LensMap::new(&im, &more).unwrap();
        assert_eq!(
            stronger.fill,
            as_profile(&stronger).fill_scale(1.5, size, crop)
        );
        assert!(stronger.fill > framed + 0.01, "{framed} {}", stronger.fill);
        // A profile is framed by the default crop, not the camera's aspect-ratio crop.
        im.metadata.camera_crop = Some([0., 0.0625, 1., 0.9375]);
        assert_eq!(LensMap::new(&im, &on).unwrap().fill, framed);
        im.metadata.camera_crop = None;
        // Profile corrections off: the lateral CA alone, which frames nothing.
        assert_eq!(LensMap::new(&im, &Recipe::default()).unwrap().fill, 1.);
        // A compact, whose own correction carries the distortion: the table's framing.
        im.metadata.lens = Some(LensCorrection {
            vignetting: None,
            ..stand_in.clone()
        });
        let compact = LensMap::new(&im, &on).unwrap();
        assert_eq!(compact.fill, 1.);
        assert_eq!(compact.lens.distortion, stand_in.distortion);
    }
    /// A correction the camera always applies renders in full whatever profile Distortion
    /// amount an edit has, with profile corrections off or on (Camera Raw 18.7).
    #[test]
    fn profile_amount_scales_only_a_profile() {
        let mut im = image(0);
        im.metadata.lens = Some(crate::optics::LensCorrection {
            source: "Olympus built-in".into(),
            default_on: true,
            distortion: Some(crate::optics::Radial {
                knots: vec![0., 1.],
                values: vec![1., 0.92],
            }),
            ..Default::default()
        });
        let mut r = Recipe {
            lens_distortion: 0.,
            ..Recipe::default()
        };
        assert_eq!(LensMap::new(&im, &r).unwrap().amount, 1.);
        r.lens_profile = true;
        assert_eq!(LensMap::new(&im, &r).unwrap().amount, 1.);
        // Data that stands in for a profile, only with the switch on, takes them.
        im.metadata.lens.as_mut().unwrap().default_on = false;
        assert_eq!(LensMap::new(&im, &r).unwrap().amount, 0.);
    }

    /// When a DNG declares `aux:DistortionCorrectionAlreadyApplied="True"`,
    /// `LensMap` leaves green's geometry untouched (`fill == 1`, identity
    /// mapping) while still applying the profile's vignetting and leaving
    /// manual Distortion active (#1391).
    #[test]
    fn distortion_already_applied_keeps_geometry_identity_and_manual_distortion_active() {
        let mut im = image(0);
        im.metadata.make = "SONY".into();
        im.metadata.lens_model = "FE 55mm F1.8 ZA".into();
        im.metadata.focal = 35.;
        im.metadata.aperture = 2.;
        im.metadata.distortion_correction_already_applied = true;
        let lcp = crate::lens::lcp::test_profile(
            "SONY",
            "FE 55mm F1.8 ZA",
            "Adobe (Sony FE 55mm F1.8 ZA)",
            -0.08,
            -0.6,
        );
        im.metadata.lens_profiles =
            crate::lens::lcp::Library::from_texts([("sony.lcp", lcp.as_str())])
                .for_photo(&im.metadata);

        let mut r = Recipe::for_metadata(&im.metadata);
        r.set_profile_corrections(&im.metadata, crate::model::recipe::ProfileCorrections::On);
        r.lens_distortion = 1.5;
        let map = LensMap::new(&im, &r).expect("vignetting keeps LensMap present");
        assert_eq!(map.fill, 1.);
        assert!(map.lens.distortion.is_none());
        assert!(map.lens.vignetting.is_some());
        let corner = map.forward(20., 15.);
        assert!((corner[0] - 20.).abs() < 1e-5 && (corner[1] - 15.).abs() < 1e-5);

        // Manual Distortion still warps the frame independently of profile distortion.
        let baseline = Geometry::new(&im, &r, im.width.max(im.height)).source(0.2, 0.3);
        r.lens_manual_distortion = 0.5;
        let manual = Geometry::new(&im, &r, im.width.max(im.height)).source(0.2, 0.3);
        assert!(
            (manual[0] - baseline[0]).abs() > 0.5 || (manual[1] - baseline[1]).abs() > 0.5,
            "manual distortion must remain active: baseline={baseline:?}, manual={manual:?}"
        );
    }
}
