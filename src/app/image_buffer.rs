//! Plain CPU image buffers and axis-aligned rectangles shared between
//! window-free desktop-core state and UI texture/geometry adapters.
use std::sync::atomic::{AtomicU64, Ordering};

/// Process-wide monotonic identifier for [`RgbBuffer`] instances so UI texture
/// adapters never collide on generations even if a core cache is rebuilt or
/// replaced.
static NEXT_RGB_BUFFER_ID: AtomicU64 = AtomicU64::new(1);

fn next_rgb_buffer_id() -> u64 {
    NEXT_RGB_BUFFER_ID.fetch_add(1, Ordering::Relaxed)
}

/// A plain 8-bit RGB image buffer (3 bytes per pixel), tagged with a
/// process-wide monotonic generation so UI texture adapters can upload on
/// demand, consume the CPU pixel payload once via [`Self::take_pixels`], and
/// drop stale GPU handles cleanly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RgbBuffer {
    size: [u32; 2],
    pixels: Vec<u8>,
    generation: u64,
}

impl RgbBuffer {
    /// Creates an RGB buffer of `size` (`[width, height]`) and `pixels`
    /// (`width * height * 3` bytes) with a fresh process-wide generation.
    pub(in crate::app) fn new(size: [u32; 2], pixels: Vec<u8>) -> Self {
        debug_assert_eq!(
            pixels.len(),
            size[0] as usize * size[1] as usize * 3,
            "RGB buffer byte length must match dimensions"
        );
        Self {
            size,
            pixels,
            generation: next_rgb_buffer_id(),
        }
    }

    /// Clones an [`image::RgbImage`] into a plain buffer with a fresh
    /// process-wide generation.
    pub(in crate::app) fn from_rgb_image(image: &image::RgbImage) -> Self {
        Self::new([image.width(), image.height()], image.as_raw().to_vec())
    }

    /// Takes ownership of an [`image::RgbImage`]'s bytes without copying, with
    /// a fresh process-wide generation.
    pub(in crate::app) fn from_owned_rgb_image(image: image::RgbImage) -> Self {
        let size = [image.width(), image.height()];
        Self::new(size, image.into_raw())
    }

    #[cfg(test)]
    pub(in crate::app) fn size(&self) -> [u32; 2] {
        self.size
    }

    pub(in crate::app) fn usize_size(&self) -> [usize; 2] {
        [self.size[0] as usize, self.size[1] as usize]
    }

    #[cfg(test)]
    pub(in crate::app) fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    #[cfg(test)]
    pub(in crate::app) fn has_pixels(&self) -> bool {
        !self.pixels.is_empty()
    }

    /// Consumes and returns the CPU pixel bytes for a single GPU upload,
    /// keeping `size` and `generation` so layout, cache budgets and eviction
    /// stay accurate without holding a duplicate CPU copy. Returns `None` if
    /// the pixels were already taken (or the buffer is empty).
    pub(in crate::app) fn take_pixels(&mut self) -> Option<Vec<u8>> {
        if self.pixels.is_empty() {
            return None;
        }
        Some(std::mem::take(&mut self.pixels))
    }

    pub(in crate::app) fn generation(&self) -> u64 {
        self.generation
    }

    /// The GPU RGBA8 footprint of this buffer, in bytes, for cache budgets.
    pub(in crate::app) fn rgba_bytes(&self) -> usize {
        self.size[0] as usize * self.size[1] as usize * 4
    }
}

/// A plain 8-bit unmultiplied RGBA image buffer (4 bytes per pixel).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct RgbaBuffer {
    size: [usize; 2],
    pixels: Vec<u8>,
}

impl RgbaBuffer {
    pub(in crate::app) fn empty() -> Self {
        Self {
            size: [0, 0],
            pixels: Vec::new(),
        }
    }

    pub(in crate::app) fn transparent(size: [usize; 2]) -> Self {
        Self {
            size,
            pixels: vec![0; size[0] * size[1] * 4],
        }
    }

    pub(in crate::app) fn from_rgba(size: [usize; 2], pixels: Vec<u8>) -> Self {
        debug_assert_eq!(
            pixels.len(),
            size[0] * size[1] * 4,
            "RGBA buffer byte length must match dimensions"
        );
        Self { size, pixels }
    }

    pub(in crate::app) fn size(&self) -> [usize; 2] {
        self.size
    }

    pub(in crate::app) fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub(in crate::app) fn set_pixel(&mut self, index: usize, rgba: [u8; 4]) {
        let at = index * 4;
        self.pixels[at..at + 4].copy_from_slice(&rgba);
    }

    /// Copies the unmultiplied RGBA bytes inside `[x0, y0, x1, y1]`.
    pub(in crate::app) fn sub_region(&self, [x0, y0, x1, y1]: [usize; 4]) -> Vec<u8> {
        let w = self.size[0];
        let row_bytes = (x1 - x0) * 4;
        let mut out = Vec::with_capacity((y1 - y0) * row_bytes);
        for y in y0..y1 {
            let start = (y * w + x0) * 4;
            out.extend_from_slice(&self.pixels[start..start + row_bytes]);
        }
        out
    }
}

/// A 4-byte-aligned 8-bit premultiplied RGBA image buffer (`[r, g, b, a]`
/// packed as `u32::from_ne_bytes`).
///
/// Storing pixels in a `Vec<u32>` (size 4, alignment 4) matches `egui::Color32`
/// (`#[repr(C, align(4))]`), so UI adapters can convert into
/// `Vec<egui::Color32>` in place with `into_iter().map(...).collect()` without
/// allocating on the UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PackedRgba {
    size: [usize; 2],
    pixels: Vec<u32>,
}

impl PackedRgba {
    /// Expands packed 8-bit RGB bytes (`width * height * 3`) into an opaque
    /// 4-byte-aligned RGBA buffer off the UI thread.
    pub(in crate::app) fn from_rgb(size: [u32; 2], rgb: &[u8]) -> Self {
        let count = size[0] as usize * size[1] as usize;
        debug_assert_eq!(
            rgb.len(),
            count * 3,
            "RGB input byte length must match dimensions"
        );
        let pixels = rgb
            .as_chunks::<3>()
            .0
            .iter()
            .map(|&[r, g, b]| u32::from_ne_bytes([r, g, b, 255]))
            .collect();
        Self {
            size: [size[0] as usize, size[1] as usize],
            pixels,
        }
    }

    #[cfg(test)]
    pub(in crate::app) fn as_ptr(&self) -> *const u32 {
        self.pixels.as_ptr()
    }

    pub(in crate::app) fn into_parts(self) -> ([usize; 2], Vec<u32>) {
        (self.size, self.pixels)
    }
}

/// Plain axis-aligned rectangle in screen or layout coordinates (`min` = top-left,
/// `max` = bottom-right).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct Rect2 {
    pub(in crate::app) min: [f32; 2],
    pub(in crate::app) max: [f32; 2],
}

impl Rect2 {
    pub(in crate::app) fn from_min_max(min: [f32; 2], max: [f32; 2]) -> Self {
        Self { min, max }
    }

    pub(in crate::app) fn from_min_size(min: [f32; 2], size: [f32; 2]) -> Self {
        Self {
            min,
            max: [min[0] + size[0], min[1] + size[1]],
        }
    }

    pub(in crate::app) fn from_center_size(center: [f32; 2], size: [f32; 2]) -> Self {
        let half = [size[0] * 0.5, size[1] * 0.5];
        Self {
            min: [center[0] - half[0], center[1] - half[1]],
            max: [center[0] + half[0], center[1] + half[1]],
        }
    }

    pub(in crate::app) fn from_two_pos(a: [f32; 2], b: [f32; 2]) -> Self {
        Self {
            min: [a[0].min(b[0]), a[1].min(b[1])],
            max: [a[0].max(b[0]), a[1].max(b[1])],
        }
    }

    pub(in crate::app) fn expand(self, delta: f32) -> Self {
        Self {
            min: [self.min[0] - delta, self.min[1] - delta],
            max: [self.max[0] + delta, self.max[1] + delta],
        }
    }

    pub(in crate::app) fn left(self) -> f32 {
        self.min[0]
    }

    pub(in crate::app) fn right(self) -> f32 {
        self.max[0]
    }

    pub(in crate::app) fn top(self) -> f32 {
        self.min[1]
    }

    pub(in crate::app) fn bottom(self) -> f32 {
        self.max[1]
    }

    pub(in crate::app) fn width(self) -> f32 {
        self.max[0] - self.min[0]
    }

    pub(in crate::app) fn height(self) -> f32 {
        self.max[1] - self.min[1]
    }

    pub(in crate::app) fn size(self) -> [f32; 2] {
        [self.width(), self.height()]
    }

    pub(in crate::app) fn center(self) -> [f32; 2] {
        [
            (self.min[0] + self.max[0]) * 0.5,
            (self.min[1] + self.max[1]) * 0.5,
        ]
    }

    pub(in crate::app) fn left_top(self) -> [f32; 2] {
        self.min
    }

    pub(in crate::app) fn right_top(self) -> [f32; 2] {
        [self.max[0], self.min[1]]
    }

    pub(in crate::app) fn left_bottom(self) -> [f32; 2] {
        [self.min[0], self.max[1]]
    }
}
