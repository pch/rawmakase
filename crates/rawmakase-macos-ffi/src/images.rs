//! Zero-copy RGBA8 pixel buffers shared with Swift (`CGDataProvider`) via
//! `Arc<OwnedPixels>` and `Send + Sync` `rm_buffer_release`.
use crate::RmImageBuffer;
use rawmakase_app::app::library::core::{LibraryCore, edit_source};
use rawmakase_app::app::library::previews::source::EditSource;
use rawmakase_app::app::library::screen::{self, ScreenSlot, Shown};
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
    screen: HashMap<screen::Key, Arc<OwnedPixels>>,
    last_revision: u64,
    last_screen_revision: u64,
}

impl ThumbnailPixelStore {
    pub(crate) fn clear(&mut self) {
        self.thumbs.clear();
        self.edited.clear();
        self.screen.clear();
        self.last_revision = 0;
        self.last_screen_revision = 0;
    }

    /// Consumes newly decoded `RgbBuffer` payloads from `library.cache` and
    /// prunes entries evicted by `PreviewTextures` / `ScreenPreviews`. Returns
    /// true if anything changed.
    pub(crate) fn sync_from_library(&mut self, library: &mut LibraryCore) -> bool {
        let rev = library.cache.revision();
        let screen_rev = library.screen.revision();
        let mut changed = rev != self.last_revision || screen_rev != self.last_screen_revision;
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
        // Mirror PreviewTextures & ScreenPreviews eviction so memory stays bounded.
        self.thumbs.retain(|path, owned| {
            library
                .cache
                .has_thumb_gen(path.as_path(), owned.generation)
        });
        self.edited
            .retain(|id, owned| library.cache.has_edited_gen(*id, owned.generation));
        self.screen
            .retain(|key, owned| library.screen.has_image_gen(key, owned.generation));
        self.last_revision = rev;
        self.last_screen_revision = screen_rev;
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

    /// Replaces the bounded `ScreenPreviews` demand for `slot` (`Compare` or
    /// `Survey`) using `begin_slot` / `get_in` / `commit_slot` (or `clear_slot`
    /// when `photo_ids` is empty), so unused Compare/Survey previews are evicted
    /// immediately instead of accumulating unboundedly in memory.
    pub(crate) fn set_screen_demand(
        &mut self,
        library: &mut LibraryCore,
        slot: ScreenSlot,
        photo_ids: &[PhotoId],
        edge_px: u32,
    ) {
        if photo_ids.is_empty() {
            library.clear_screen_slot(slot);
            self.screen
                .retain(|key, owned| library.screen.has_image_gen(key, owned.generation));
            return;
        }
        let edge = edge_px.clamp(256, 4096);
        library.screen.begin_slot(slot);
        for &id in photo_ids {
            let Some(photo) = library.photo(id).cloned() else {
                continue;
            };
            let stamp = library.session.catalog().edit_stamp(id).unwrap_or(0);
            let (catalog, defaults) = (library.session.catalog(), &library.defaults);
            let edit = || {
                edit_source(catalog, id).or_else(|| Some(EditSource::Defaults(defaults.clone())))
            };
            if let Shown::Ready(key, buf) = library.screen.get_in(slot, &photo, edge, stamp, edit)
                && let Some(rgb) = buf.take_pixels()
            {
                let [w, h] = buf.usize_size();
                let owned = OwnedPixels::from_rgb8(w as u32, h as u32, &rgb, buf.generation());
                self.screen.insert(key, owned);
            }
        }
        library.screen.commit_slot(slot);
        library.poll_previews();
        self.screen
            .retain(|key, owned| library.screen.has_image_gen(key, owned.generation));
    }

    /// Clears all Compare and Survey screen-preview slots and evicts their
    /// RGBA8 copies immediately.
    pub(crate) fn clear_all_screen_slots(&mut self, library: &mut LibraryCore) {
        library.clear_screen_slot(ScreenSlot::Compare);
        library.clear_screen_slot(ScreenSlot::Survey);
        self.screen
            .retain(|key, owned| library.screen.has_image_gen(key, owned.generation));
    }

    #[cfg(any(test, feature = "test-probes"))]
    pub(crate) fn screen_cache_len(&self) -> usize {
        self.screen.len()
    }

    /// Retrieves a full screen-resolution preview for Compare / Survey from
    /// the bounded `slot` demand, falling back to the cached grid thumbnail
    /// while the worker renders. Never pins keys outside a `set_screen_demand`
    /// (`begin_slot` / `commit_slot`) pass.
    pub(crate) fn get_screen_for_photo(
        &mut self,
        library: &mut LibraryCore,
        _slot: ScreenSlot,
        id: PhotoId,
        edge_px: u32,
    ) -> Option<Arc<OwnedPixels>> {
        let photo = library.photo(id)?.clone();
        let stamp = library.session.catalog().edit_stamp(id).unwrap_or(0);
        let edge = edge_px.clamp(256, 4096);
        let key = rawmakase_app::app::library::screen::ScreenPreviews::key_for(&photo, edge, stamp);
        if let Some(cached) = self.screen.get(&key) {
            return Some(Arc::clone(cached));
        }
        if let Some((k, buf)) = library.screen.get_ready(&photo, edge, stamp)
            && let Some(rgb) = buf.take_pixels()
        {
            let [w, h] = buf.usize_size();
            let owned = OwnedPixels::from_rgb8(w as u32, h as u32, &rgb, buf.generation());
            self.screen.insert(k, Arc::clone(&owned));
            return Some(owned);
        }
        self.get_for_photo(library, id)
    }
}
