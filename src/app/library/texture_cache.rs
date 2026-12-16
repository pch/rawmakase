//! `egui` GPU texture adapter for the Library's preview, screen-preview and
//! zoomed-region CPU buffers.
//!
//! Uploads plain [`RgbBuffer`] images on demand with each cache's exact
//! `TextureOptions` (`LINEAR` for previews and screen previews, `NEAREST` for
//! 1:1 Loupe regions, and the magnifier's [`TEXELS`] for its lenses) and drops evicted, forgotten, replaced or cleared GPU
//! handles immediately without requiring an [`egui::Context`].
use super::screen::{Key as ScreenKey, ScreenPreviews};
use super::textures::{PreviewBuffer, PreviewTextures};
use super::zoom::Regions;
use crate::app::image_buffer::RgbBuffer;
use crate::app::view::magnifier::TEXELS;
use crate::catalog::{Photo, PhotoId};
use eframe::egui;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct LibraryTextureCache {
    thumbs: HashMap<PathBuf, (u64, egui::TextureHandle)>,
    edited: HashMap<PhotoId, (u64, egui::TextureHandle)>,
    previews_revision: u64,
    screen: HashMap<ScreenKey, (u64, egui::TextureHandle)>,
    screen_revision: u64,
    zoom_region: Option<(u64, egui::TextureHandle)>,
    /// The Loupe magnifier's 1:1 region.
    lens_region: Option<(u64, egui::TextureHandle)>,
    /// Compare's 1:1 regions, the select's and the candidate's.
    compare_regions: [Option<(u64, egui::TextureHandle)>; 2],
    /// Compare's magnifier regions, the select's and the candidate's.
    compare_lenses: [Option<(u64, egui::TextureHandle)>; 2],
    /// The magnifier's region over a photo in Survey, the grid or the
    /// filmstrip.
    hover_lens: Option<(u64, egui::TextureHandle)>,
}

impl LibraryTextureCache {
    /// Drops any preview GPU texture that was evicted, forgotten, cleared or
    /// replaced in `previews`. Needs no [`egui::Context`].
    pub(super) fn prune_previews(&mut self, previews: &PreviewTextures) {
        if self.previews_revision == previews.revision() {
            return;
        }
        self.thumbs
            .retain(|path, (generation, _)| previews.has_thumb_gen(path, *generation));
        self.edited
            .retain(|id, (generation, _)| previews.has_edited_gen(*id, *generation));
    }

    /// Synchronises preview GPU textures with `previews`, pruning removed or
    /// superseded handles, uploading newly arrived buffers with
    /// `TextureOptions::LINEAR`, and consuming each uploaded buffer's CPU
    /// pixels via [`RgbBuffer::take_pixels`] so grid previews are not held
    /// twice in memory. O(1) when nothing changed.
    pub(super) fn sync_previews(&mut self, ctx: &egui::Context, previews: &mut PreviewTextures) {
        let rev = previews.revision();
        if self.previews_revision == rev {
            return;
        }
        self.thumbs
            .retain(|path, (generation, _)| previews.has_thumb_gen(path, *generation));
        self.edited
            .retain(|id, (generation, _)| previews.has_edited_gen(*id, *generation));
        for (path, buf) in previews.iter_thumbs_mut() {
            let generation = buf.generation();
            if self
                .thumbs
                .get(path)
                .is_none_or(|(cached, _)| *cached != generation)
                && let Some(pixels) = buf.take_pixels()
            {
                let handle = upload_rgb(
                    ctx,
                    path.display().to_string(),
                    buf.usize_size(),
                    &pixels,
                    egui::TextureOptions::LINEAR,
                );
                self.thumbs.insert(path.clone(), (generation, handle));
            }
        }
        for (id, buf) in previews.iter_edited_mut() {
            let generation = buf.generation();
            if self
                .edited
                .get(&id)
                .is_none_or(|(cached, _)| *cached != generation)
                && let Some(pixels) = buf.take_pixels()
            {
                let handle = upload_rgb(
                    ctx,
                    format!("edited-{id}"),
                    buf.usize_size(),
                    &pixels,
                    egui::TextureOptions::LINEAR,
                );
                self.edited.insert(id, (generation, handle));
            }
        }
        self.previews_revision = rev;
    }

    /// The GPU texture currently synced for `photo`: its edited preview once
    /// rendered, else its embedded thumbnail.
    pub(super) fn preview_texture(
        &self,
        photo: &Photo,
        previews: &PreviewTextures,
    ) -> Option<&egui::TextureHandle> {
        match previews.preview(photo)? {
            PreviewBuffer::Edited(id, buf) => self
                .edited
                .get(&id)
                .filter(|(g, _)| *g == buf.generation())
                .map(|(_, t)| t),
            PreviewBuffer::Thumb(path, buf) => self
                .thumbs
                .get(path)
                .filter(|(g, _)| *g == buf.generation())
                .map(|(_, t)| t),
        }
    }

    /// Drops any screen-preview GPU texture evicted, forgotten, cleared or
    /// replaced in `screen`. Needs no [`egui::Context`].
    pub(super) fn prune_screen(&mut self, screen: &ScreenPreviews) {
        let rev = screen.revision();
        if self.screen_revision == rev {
            return;
        }
        self.screen
            .retain(|key, (generation, _)| screen.has_image_gen(key, *generation));
        self.screen_revision = rev;
    }

    /// Returns the GPU texture for screen preview `(key, buf)`, uploading on
    /// demand with `TextureOptions::LINEAR` and consuming `buf`'s CPU pixels
    /// via [`RgbBuffer::take_pixels`]. Returns `None` if `buf`'s pixels were
    /// already consumed by another adapter.
    pub(super) fn screen_texture(
        &mut self,
        ctx: &egui::Context,
        key: &ScreenKey,
        buf: &mut RgbBuffer,
    ) -> Option<&egui::TextureHandle> {
        let generation = buf.generation();
        let needs_upload = self
            .screen
            .get(key)
            .is_none_or(|(cached, _)| *cached != generation);
        if needs_upload {
            let pixels = buf.take_pixels()?;
            let handle = upload_rgb(
                ctx,
                "library-screen-preview".to_owned(),
                buf.usize_size(),
                &pixels,
                egui::TextureOptions::LINEAR,
            );
            self.screen.insert(key.clone(), (generation, handle));
        }
        self.screen.get(key).map(|(_, t)| t)
    }

    /// Drops the Loupe 1:1 region GPU textures, the view's and the lens's,
    /// whenever `regions.region` or `regions.lens` was released, cleared or
    /// replaced. Needs no [`egui::Context`].
    pub(super) fn prune_zoom(&mut self, regions: &Regions) {
        prune_region(&mut self.zoom_region, regions.region.as_ref());
        prune_region(&mut self.lens_region, regions.lens.as_ref());
    }

    /// Returns the GPU texture for the Loupe's 1:1 region buffer, uploading on
    /// demand with `TextureOptions::NEAREST` and consuming `buf`'s CPU pixels
    /// via [`RgbBuffer::take_pixels`]. Returns `None` if `buf`'s pixels were
    /// already consumed by another adapter.
    pub(super) fn zoom_texture(
        &mut self,
        ctx: &egui::Context,
        buf: &mut RgbBuffer,
    ) -> Option<&egui::TextureHandle> {
        region_texture(
            &mut self.zoom_region,
            ctx,
            "library-loupe-region",
            buf,
            egui::TextureOptions::NEAREST,
        )
    }

    /// [`Self::zoom_texture`] for the Loupe magnifier's region, `regions.lens`.
    pub(super) fn lens_texture(
        &mut self,
        ctx: &egui::Context,
        buf: &mut RgbBuffer,
    ) -> Option<&egui::TextureHandle> {
        region_texture(
            &mut self.lens_region,
            ctx,
            "library-loupe-lens",
            buf,
            TEXELS,
        )
    }

    /// [`Self::prune_zoom`] for Compare's photo on `side` (0 the select, 1 the
    /// candidate).
    pub(super) fn prune_compare_zoom(&mut self, side: usize, regions: &Regions) {
        prune_region(&mut self.compare_regions[side], regions.region.as_ref());
        prune_region(&mut self.compare_lenses[side], regions.lens.as_ref());
    }

    /// [`Self::zoom_texture`] for Compare's photo on `side`.
    pub(super) fn compare_zoom_texture(
        &mut self,
        side: usize,
        ctx: &egui::Context,
        buf: &mut RgbBuffer,
    ) -> Option<&egui::TextureHandle> {
        region_texture(
            &mut self.compare_regions[side],
            ctx,
            "library-compare-region",
            buf,
            egui::TextureOptions::NEAREST,
        )
    }

    /// [`Self::lens_texture`] for Compare's photo on `side`.
    pub(super) fn compare_lens_texture(
        &mut self,
        side: usize,
        ctx: &egui::Context,
        buf: &mut RgbBuffer,
    ) -> Option<&egui::TextureHandle> {
        region_texture(
            &mut self.compare_lenses[side],
            ctx,
            "library-compare-lens",
            buf,
            TEXELS,
        )
    }

    /// Drops the texture of the lens over Survey, the grid and the
    /// filmstrip whenever its region, `regions.lens`, was released, cleared
    /// or replaced. Needs no [`egui::Context`].
    pub(super) fn prune_hover_lens(&mut self, regions: &Regions) {
        prune_region(&mut self.hover_lens, regions.lens.as_ref());
    }

    /// [`Self::lens_texture`] for the lens over Survey, the grid and the
    /// filmstrip.
    pub(super) fn hover_lens_texture(
        &mut self,
        ctx: &egui::Context,
        buf: &mut RgbBuffer,
    ) -> Option<&egui::TextureHandle> {
        region_texture(&mut self.hover_lens, ctx, "library-hover-lens", buf, TEXELS)
    }

    #[cfg(test)]
    pub(super) fn preview_counts(&self) -> (usize, usize) {
        (self.thumbs.len(), self.edited.len())
    }
}

/// Drops the texture in `slot` unless it is of the `current` region.
fn prune_region(
    slot: &mut Option<(u64, egui::TextureHandle)>,
    current: Option<&(RgbBuffer, [f32; 4])>,
) {
    let current = current.map(|(buf, _)| buf.generation());
    if slot.as_ref().map(|(g, _)| *g) != current {
        *slot = None;
    }
}

/// The texture in `slot` for the region buffer `buf`, uploaded under `name`
/// with `options` when `buf` is newer. The lens's regions come already
/// shrunk to the GPU's largest texture ([`Regions::request_lens`]); one
/// larger still is shrunk here
/// ([`within_texture_limit`](crate::app::view::magnifier::within_texture_limit))
/// rather than failing to upload.
fn region_texture<'a>(
    slot: &'a mut Option<(u64, egui::TextureHandle)>,
    ctx: &egui::Context,
    name: &str,
    buf: &mut RgbBuffer,
    options: egui::TextureOptions,
) -> Option<&'a egui::TextureHandle> {
    let generation = buf.generation();
    if slot
        .as_ref()
        .is_none_or(|(cached, _)| *cached != generation)
    {
        let pixels = buf.take_pixels()?;
        let image = egui::ColorImage::from_rgb(buf.usize_size(), &pixels);
        let image = crate::app::view::magnifier::within_texture_limit(ctx, image);
        *slot = Some((generation, ctx.load_texture(name, image, options)));
    }
    slot.as_ref().map(|(_, t)| t)
}

fn upload_rgb(
    ctx: &egui::Context,
    name: String,
    size: [usize; 2],
    pixels: &[u8],
    options: egui::TextureOptions,
) -> egui::TextureHandle {
    ctx.load_texture(name, egui::ColorImage::from_rgb(size, pixels), options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::preferences::display_profile::DisplayProfile;
    use std::path::Path;

    #[test]
    fn preview_gpu_cache_prunes_on_forget_eviction_and_display_change() {
        let ctx = egui::Context::default();
        let dir = tempfile::tempdir().unwrap();
        let cache_file = crate::catalog::preview_cache::Previews::new(dir.path().join("p.sqlite3"));
        let mut previews =
            PreviewTextures::with_cache(crate::app::shell::host::noop_wake(), cache_file);
        let mut gpu = LibraryTextureCache::default();
        let im = image::RgbImage::new(4, 4);
        let p1 = Photo {
            id: PhotoId(1),
            path: PathBuf::from("a.RAF"),
            ..Default::default()
        };

        previews.insert_thumb(p1.path.clone(), &im);
        previews.insert_edited(p1.id, &im);
        assert!(previews.thumbs()[&p1.path].has_pixels());
        assert!(previews.edited()[&p1.id].has_pixels());
        gpu.sync_previews(&ctx, &mut previews);
        assert_eq!(gpu.preview_counts(), (1, 1));
        // CPU pixels are consumed immediately upon GPU upload while dimensions
        // and generations stay intact.
        assert!(!previews.thumbs()[&p1.path].has_pixels());
        assert!(!previews.edited()[&p1.id].has_pixels());
        assert_eq!(previews.thumbs()[&p1.path].size(), [4, 4]);
        let first_id = gpu.preview_texture(&p1, &previews).unwrap().id();

        // Unchanged revision reuses the exact TextureHandle without CPU pixels.
        gpu.sync_previews(&ctx, &mut previews);
        assert_eq!(gpu.preview_texture(&p1, &previews).unwrap().id(), first_id);

        // Replacing edited preview drops the old handle on prune and uploads a new one on sync.
        previews.insert_edited(p1.id, &im);
        assert!(previews.edited()[&p1.id].has_pixels());
        gpu.prune_previews(&previews);
        assert_eq!(gpu.preview_counts(), (1, 0));
        gpu.sync_previews(&ctx, &mut previews);
        assert_eq!(gpu.preview_counts(), (1, 1));
        assert!(!previews.edited()[&p1.id].has_pixels());
        assert_ne!(gpu.preview_texture(&p1, &previews).unwrap().id(), first_id);

        // Screen preview and Loupe zoom region consume CPU pixels on upload too,
        // and a second adapter seeing an already-consumed buffer returns None
        // instead of panicking.
        let mut screen_buf = RgbBuffer::from_rgb_image(&im);
        let screen_key = (p1.id, p1.path.clone(), [512, 512], 0);
        let screen_id = gpu
            .screen_texture(&ctx, &screen_key, &mut screen_buf)
            .expect("initial screen upload")
            .id();
        assert!(!screen_buf.has_pixels());
        assert_eq!(
            gpu.screen_texture(&ctx, &screen_key, &mut screen_buf)
                .expect("cached screen texture")
                .id(),
            screen_id
        );
        let mut fresh_gpu = LibraryTextureCache::default();
        assert!(
            fresh_gpu
                .screen_texture(&ctx, &screen_key, &mut screen_buf)
                .is_none()
        );

        let mut zoom_buf = RgbBuffer::from_rgb_image(&im);
        let zoom_id = gpu
            .zoom_texture(&ctx, &mut zoom_buf)
            .expect("initial zoom upload")
            .id();
        assert!(!zoom_buf.has_pixels());
        assert_eq!(
            gpu.zoom_texture(&ctx, &mut zoom_buf)
                .expect("cached zoom texture")
                .id(),
            zoom_id
        );
        assert!(fresh_gpu.zoom_texture(&ctx, &mut zoom_buf).is_none());

        // Forgetting a photo drops its edited GPU handle without needing ctx.
        previews.forget(p1.id);
        gpu.prune_previews(&previews);
        assert_eq!(gpu.preview_counts(), (1, 0));

        // Display profile switch clears both GPU caches immediately on prune.
        let p3 = DisplayProfile::new(Some(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("crates/rawmakase-decode/tests/data/monitor/display-p3-v4.icc"),
        ));
        previews.set_display(p3);
        gpu.prune_previews(&previews);
        assert_eq!(gpu.preview_counts(), (0, 0));
        let _ = previews.close();
    }
}
