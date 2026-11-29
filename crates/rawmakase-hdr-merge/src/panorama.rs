//! Geometry for a single row of overlapping RAW exposures.
mod align;
mod stitch;

pub use stitch::{MAX_FRAMES, StitchOptions, StitchStage, Stitched, stitch};

use rawmakase_cancel::{Cancel, Cancelled};

/// The shape on which the frames are stitched. Coordinates are in radians
/// horizontally and either radians or cylinder heights vertically.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Projection {
    #[default]
    Cylindrical,
    Spherical,
}

impl Projection {
    /// Projects a nonzero direction in camera coordinates (right, down, forward).
    pub fn project(self, [x, y, z]: [f32; 3]) -> [f32; 2] {
        let radius = x.hypot(z);
        [
            x.atan2(z),
            match self {
                Self::Cylindrical => y / radius,
                Self::Spherical => y.atan2(radius),
            },
        ]
    }

    /// Gets the direction from projected coordinates, up to scale.
    pub fn direction(self, [x, y]: [f32; 2]) -> [f32; 3] {
        let (sin, cos) = x.sin_cos();
        match self {
            Self::Cylindrical => [sin, y, cos],
            Self::Spherical => {
                let (sy, cy) = y.sin_cos();
                [sin * cy, sy, cos * cy]
            }
        }
    }
}

/// Image dimensions and focal length, in pixels. Coordinates name pixel
/// centres (the centre of the top-left pixel is [0, 0]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    size: [usize; 2],
    focal: f32,
}

impl Camera {
    /// Constructs a pinhole camera with a centred optical axis.
    pub fn new(size: [usize; 2], focal: f32) -> Option<Self> {
        (size[0] > 0 && size[1] > 0 && focal.is_finite() && focal > 0.)
            .then_some(Self { size, focal })
    }

    fn centre(self) -> [f32; 2] {
        self.size.map(|n| (n - 1) as f32 * 0.5)
    }

    fn ray(self, [x, y]: [f32; 2]) -> Vec3 {
        let [cx, cy] = self.centre();
        unit([(x - cx) / self.focal, (y - cy) / self.focal, 1.])
    }

    fn pixel(self, [x, y, z]: Vec3) -> Option<[f32; 2]> {
        let [cx, cy] = self.centre();
        (z > 0.).then(|| [cx + self.focal * x / z, cy + self.focal * y / z])
    }
}

/// The small grayscale image used to align a frame.
pub struct Proxy<'a> {
    camera: Camera,
    light: &'a [f32],
}

impl<'a> Proxy<'a> {
    /// Borrows row-major pixels with dimensions and focal length in proxy pixels.
    pub fn new(camera: Camera, light: &'a [f32]) -> Option<Self> {
        (camera.size[0].checked_mul(camera.size[1]) == Some(light.len()))
            .then_some(Self { camera, light })
    }
}

/// An alignment failure. Pair indices start at the first supplied photo.
#[derive(Debug, PartialEq, Eq)]
pub enum AlignError {
    TooFew,
    NoOverlap(usize),
    Cancelled(Cancelled),
}

impl std::fmt::Display for AlignError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooFew => f.write_str("Choose two or more overlapping RAWs"),
            Self::NoOverlap(i) => write!(f, "Could not align photos {} and {}", i + 1, i + 2),
            Self::Cancelled(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for AlignError {}

impl From<Cancelled> for AlignError {
    fn from(cancelled: Cancelled) -> Self {
        Self::Cancelled(cancelled)
    }
}

/// Directions for one frame, in a common space centred on the middle photo.
#[derive(Clone, Copy, Debug)]
pub struct Pose(Rotation);

impl Pose {
    /// Maps an image point into the panorama's coordinate system.
    pub fn direction(self, camera: Camera, point: [f32; 2]) -> [f32; 3] {
        self.0.apply(camera.ray(point))
    }

    /// Finds the image point that sees a panorama direction, if it faces it.
    /// The returned point can lie outside the image.
    pub fn pixel(self, camera: Camera, direction: [f32; 3]) -> Option<[f32; 2]> {
        camera.pixel(self.0.transpose().apply(direction))
    }
}

/// Aligns neighbouring proxies in capture order using rotation about the
/// camera's optical centre. Ambiguous or insufficient overlap is refused.
pub fn align_row(images: &[Proxy<'_>], cancel: Cancel<'_>) -> Result<Vec<Pose>, AlignError> {
    if images.len() < 2 {
        return Err(AlignError::TooFew);
    }
    let mut fits = vec![Rotation::IDENTITY];
    let mut left = align::features(&images[0], cancel)?;
    for (i, pair) in images.windows(2).enumerate() {
        let right = align::features(&pair[1], cancel)?;
        let matches = align::matches(&left, &right, cancel)?;
        let focal = pair[0].camera.focal.min(pair[1].camera.focal);
        let rotation = align::fit(&matches, focal, cancel)?.ok_or(AlignError::NoOverlap(i))?;
        fits.push(fits[i].compose(rotation));
        left = right;
    }
    let centre = fits[fits.len() / 2].transpose();
    Ok(fits.into_iter().map(|r| Pose(centre.compose(r))).collect())
}

type Vec3 = [f32; 3];

#[derive(Clone, Copy, Debug)]
struct Rotation([Vec3; 3]);

impl Rotation {
    const IDENTITY: Self = Self([[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]);

    fn apply(self, ray: Vec3) -> Vec3 {
        self.0.map(|row| dot(row, ray))
    }

    fn transpose(self) -> Self {
        Self(std::array::from_fn(|r| self.0.map(|row| row[r])))
    }

    fn compose(self, next: Self) -> Self {
        let cols = next.transpose().0;
        Self(self.0.map(|row| cols.map(|col| dot(row, col))))
    }
}

fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn unit(v: Vec3) -> Vec3 {
    let norm = dot(v, v).sqrt();
    v.map(|x| x / norm)
}

#[cfg(test)]
mod tests;
