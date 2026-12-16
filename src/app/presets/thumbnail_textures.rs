//! `egui` GPU texture adapter for [`Thumbnails`].
//!
//! Uploads plain [`RgbBuffer`] tiles on demand with `TextureOptions::LINEAR`
//! and drops stale or evicted GPU handles whenever [`Thumbnails`] replaces,
//! trims or clears its entries.
use super::thumbnails::{Kind, Thumbnails};
use crate::app::image_buffer::RgbBuffer;
use eframe::egui;
use std::collections::HashMap;

pub(in crate::app) struct ThumbnailTextures {
    kind: Kind,
    textures: HashMap<String, (u64, egui::TextureHandle)>,
    revision: u64,
}

impl ThumbnailTextures {
    pub(in crate::app) fn new(kind: Kind) -> Self {
        Self {
            kind,
            textures: HashMap::new(),
            revision: 0,
        }
    }

    /// Drops any GPU texture whose tile was removed, evicted, cleared or
    /// superseded in `thumbnails`. Needs no [`egui::Context`].
    pub(in crate::app) fn prune(&mut self, thumbnails: &Thumbnails) {
        let rev = thumbnails.revision();
        if self.revision == rev {
            return;
        }
        self.textures
            .retain(|id, (generation, _)| thumbnails.has_picture(id, *generation));
        self.revision = rev;
    }

    /// Returns the cached GPU texture for tile `id` / `buffer`, uploading it
    /// with `TextureOptions::LINEAR` when absent or superseded and consuming
    /// `buffer`'s CPU pixels via [`RgbBuffer::take_pixels`]. Returns `None` if
    /// `buffer`'s pixels were already consumed by another adapter.
    pub(in crate::app) fn texture(
        &mut self,
        ctx: &egui::Context,
        id: &str,
        buffer: &mut RgbBuffer,
    ) -> Option<&egui::TextureHandle> {
        let generation = buffer.generation();
        let needs_upload = self
            .textures
            .get(id)
            .is_none_or(|(cached, _)| *cached != generation);
        if needs_upload {
            let pixels = buffer.take_pixels()?;
            let color = egui::ColorImage::from_rgb(buffer.usize_size(), &pixels);
            let texture = ctx.load_texture(
                format!("{}-{}", self.kind.texture_prefix(), id),
                color,
                egui::TextureOptions::LINEAR,
            );
            self.textures.insert(id.to_owned(), (generation, texture));
        }
        self.textures.get(id).map(|(_, t)| t)
    }

    #[cfg(test)]
    pub(in crate::app) fn len(&self) -> usize {
        self.textures.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::presets::thumbnails::{Inputs, Tile};

    fn inputs<'a>(
        image: &'a std::sync::Arc<crate::camera_data::CameraImage>,
        recipe: &'a crate::model::recipe::Recipe,
        lensfun: &'a crate::lens::lensfun::installed::Handle,
        photo: (Option<std::path::PathBuf>, Option<crate::catalog::PhotoId>),
    ) -> Inputs<'a> {
        Inputs {
            image,
            recipe,
            metadata: &image.metadata,
            profiles: &[],
            lensfun,
            monitor: None,
            library: None,
            filter_host: None,
            photo,
        }
    }

    #[test]
    fn prune_drops_replaced_and_cleared_textures_and_reuses_unchanged_ones() {
        let ctx = egui::Context::default();
        let image = crate::app::testing::blue_image();
        let recipe = crate::model::recipe::Recipe::default();
        let lensfun = crate::lens::lensfun::installed::Handle::none();
        let mut thumbs = Thumbnails::new(crate::app::shell::host::noop_wake(), Kind::Preset);
        let mut gpu = ThumbnailTextures::new(Kind::Preset);

        let a = inputs(&image, &recipe, &lensfun, (Some("a.ARW".into()), None));
        thumbs.show_for_test(
            &a,
            16,
            vec![(
                "p1".into(),
                Ok(RgbBuffer::new([16, 16], vec![128; 16 * 16 * 3])),
            )],
        );
        let first_id = match thumbs.tile("p1") {
            Tile::Picture(buf) => {
                assert!(buf.has_pixels());
                let id = gpu.texture(&ctx, "p1", buf).expect("initial upload").id();
                // CPU pixels are consumed right after GPU upload while budget
                // size and generation remain intact.
                assert!(!buf.has_pixels());
                assert_eq!(buf.rgba_bytes(), 16 * 16 * 4);
                id
            }
            _ => panic!("expected picture"),
        };
        assert_eq!(gpu.len(), 1);
        // Same generation reuses the exact TextureHandle without CPU pixels,
        // and a fresh adapter seeing an already-consumed tile returns None
        // instead of panicking.
        let mut fresh_gpu = ThumbnailTextures::new(Kind::Preset);
        let same_id = match thumbs.tile("p1") {
            Tile::Picture(buf) => {
                assert!(!buf.has_pixels());
                assert!(fresh_gpu.texture(&ctx, "p1", buf).is_none());
                gpu.texture(&ctx, "p1", buf).expect("cached texture").id()
            }
            _ => panic!("expected picture"),
        };
        assert_eq!(same_id, first_id);

        // Replacing the tile with a newer buffer drops the old GPU handle on prune.
        thumbs.show_for_test(
            &a,
            16,
            vec![(
                "p1".into(),
                Ok(RgbBuffer::new([16, 16], vec![64; 16 * 16 * 3])),
            )],
        );
        gpu.prune(&thumbs);
        assert_eq!(gpu.len(), 0);
        let second_id = match thumbs.tile("p1") {
            Tile::Picture(buf) => gpu
                .texture(&ctx, "p1", buf)
                .expect("replacement upload")
                .id(),
            _ => panic!("expected picture"),
        };
        assert_ne!(second_id, first_id);

        // Switching to another photo clears entries and prune drops GPU handles.
        let b = inputs(&image, &recipe, &lensfun, (Some("b.ARW".into()), None));
        thumbs.begin(1.0, 16, Some(&b));
        gpu.prune(&thumbs);
        assert_eq!(gpu.len(), 0);
        let _ = thumbs.stop();
    }
}
