//! Zero-copy RGBA8 pixel buffers shared with Swift (`CGDataProvider`) via
//! `Arc<OwnedPixels>` and `Send + Sync` `rm_buffer_release`.
use crate::RmImageBuffer;
use rawmakase_app::app::library::core::LibraryCore;
use rawmakase_app::catalog::PhotoId;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Arc;

/// Heap-owned RGBA8 pixel allocation whose lifetime is pinned by an `Arc`
/// across the C ABI boundary (`CGDataProvider` may release on any background
/// CoreGraphics / CoreAnimation thread).
pub(crate) struct OwnedPixels {
    bytes: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) bytes_per_row: u32,
    pub(crate) generation: u64,
}

impl OwnedPixels {
    pub(crate) fn from_rgba8(
        width: u32,
        height: u32,
        bytes: Vec<u8>,
        generation: u64,
    ) -> Arc<Self> {
        let bytes_per_row = width.saturating_mul(4);
        debug_assert_eq!(bytes.len(), bytes_per_row as usize * height as usize);
        Arc::new(Self {
            bytes,
            width,
            height,
            bytes_per_row,
            generation,
        })
    }

    pub(crate) fn from_rgb8(width: u32, height: u32, rgb: &[u8], generation: u64) -> Arc<Self> {
        let count = width as usize * height as usize;
        let mut rgba = Vec::with_capacity(count * 4);
        for px in rgb.as_chunks::<3>().0.iter().take(count) {
            rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
        rgba.resize(count * 4, 255);
        Self::from_rgba8(width, height, rgba, generation)
    }

    pub(crate) fn into_ffi_buffer(self: Arc<Self>) -> RmImageBuffer {
        let pixels = self.bytes.as_ptr();
        let len = self.bytes.len();
        let width = self.width;
        let height = self.height;
        let bytes_per_row = self.bytes_per_row;
        let generation = self.generation;
        let owner = Arc::into_raw(self) as *mut c_void;
        RmImageBuffer {
            pixels,
            len,
            width,
            height,
            bytes_per_row,
            _pad0: 0,
            generation,
            owner,
        }
    }
}

/// Releases one `Arc<OwnedPixels>` reference handed to Swift / `CGDataProvider`.
/// Safe to invoke from any thread (`OwnedPixels: Send + Sync`).
pub(crate) unsafe fn release_owned_pixels(owner: *mut c_void) {
    if owner.is_null() {
        return;
    }
    // SAFETY: `owner` came from `Arc::into_raw` on `Arc<OwnedPixels>`.
    unsafe {
        let _ = Arc::from_raw(owner as *const OwnedPixels);
    }
}

/// Bounded mirror of `LibraryCore::textures` RGBA8 thumbnails consumed once via
/// `RgbBuffer::take_pixels`, synchronized with `PreviewTextures` evictions.
#[derive(Default)]
pub(crate) struct ThumbnailPixelStore {
    thumbs: HashMap<PathBuf, Arc<OwnedPixels>>,
    edited: HashMap<PhotoId, Arc<OwnedPixels>>,
    last_revision: u64,
}

impl ThumbnailPixelStore {
    pub(crate) fn clear(&mut self) {
        self.thumbs.clear();
        self.edited.clear();
        self.last_revision = 0;
    }

    /// Consumes newly decoded `RgbBuffer` payloads from `library.cache` and
    /// prunes entries evicted by `PreviewTextures`. Returns true if anything changed.
    pub(crate) fn sync_from_library(&mut self, library: &mut LibraryCore) -> bool {
        let rev = library.cache.revision();
        let mut changed = rev != self.last_revision;
        for (path, buf) in library.cache.iter_thumbs_mut() {
            if let Some(rgb) = buf.take_pixels() {
                let [w, h] = buf.usize_size();
                let owned = OwnedPixels::from_rgb8(w as u32, h as u32, &rgb, buf.generation());
                self.thumbs.insert(path.clone(), owned);
                changed = true;
            }
        }
        for (id, buf) in library.cache.iter_edited_mut() {
            if let Some(rgb) = buf.take_pixels() {
                let [w, h] = buf.usize_size();
                let owned = OwnedPixels::from_rgb8(w as u32, h as u32, &rgb, buf.generation());
                self.edited.insert(id, owned);
                changed = true;
            }
        }
        // Mirror PreviewTextures eviction so memory stays bounded.
        self.thumbs.retain(|path, owned| {
            library
                .cache
                .has_thumb_gen(path.as_path(), owned.generation)
        });
        self.edited
            .retain(|id, owned| library.cache.has_edited_gen(*id, owned.generation));
        self.last_revision = rev;
        changed
    }

    pub(crate) fn get_for_photo(
        &self,
        library: &LibraryCore,
        id: PhotoId,
    ) -> Option<Arc<OwnedPixels>> {
        if let Some(edited) = self.edited.get(&id) {
            return Some(Arc::clone(edited));
        }
        let photo = library.photo(id)?;
        self.thumbs.get(&photo.path).map(Arc::clone)
    }
}
