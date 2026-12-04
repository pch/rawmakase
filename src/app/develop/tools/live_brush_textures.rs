//! `egui` GPU texture adapter for [`LiveBrush`] strokes.
//!
//! Keeps one [`egui::TextureHandle`] per live or recently finished stroke,
//! keyed by [`LiveBrush::id`] and [`LiveBrush::layout_generation`]. Finished
//! strokes free their CPU buffers ([`LiveBrush::finish`]) while their GPU
//! texture stays alive here until the stroke is dropped and pruned by
//! [`LiveBrushTextures::retain_alive`].
use super::live_brush::LiveBrush;
use eframe::egui;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct LiveBrushTextures {
    textures: HashMap<u64, (u64, egui::TextureHandle)>,
}

impl LiveBrushTextures {
    /// Uploads any dirty pixels from `brush` — full upload when first allocated
    /// or after a layout change, otherwise a partial upload of the dirty rect.
    pub(super) fn sync_upload(
        &mut self,
        ctx: &egui::Context,
        brush: &mut LiveBrush,
    ) -> Option<egui::TextureId> {
        let id = brush.id();
        let generation = brush.layout_generation();
        if let Some([x0, y0, x1, y1]) = brush.take_dirty() {
            let matches_existing = self
                .textures
                .get(&id)
                .is_some_and(|(cached, _)| *cached == generation);
            if matches_existing {
                let (_, texture) = self.textures.get_mut(&id).unwrap();
                let pixels = brush.image().sub_region([x0, y0, x1, y1]);
                let part = egui::ColorImage::from_rgba_unmultiplied([x1 - x0, y1 - y0], &pixels);
                texture.set_partial([x0, y0], part, egui::TextureOptions::LINEAR);
            } else {
                let image = brush.image();
                let color = egui::ColorImage::from_rgba_unmultiplied(image.size(), image.pixels());
                let texture =
                    ctx.load_texture("live-brush-stroke", color, egui::TextureOptions::LINEAR);
                self.textures.insert(id, (generation, texture));
            }
        }
        self.shown_texture(brush)
    }

    /// Returns the GPU texture uploaded for `brush`'s current layout, if any.
    pub(super) fn shown_texture(&self, brush: &LiveBrush) -> Option<egui::TextureId> {
        self.textures
            .get(&brush.id())
            .filter(|(cached, _)| *cached == brush.layout_generation())
            .map(|(_, texture)| texture.id())
    }

    /// Drops every GPU texture whose stroke is no longer live or waiting in
    /// `painted`.
    pub(super) fn retain_alive(&mut self, live: Option<&LiveBrush>, painted: &[LiveBrush]) {
        if self.textures.is_empty() {
            return;
        }
        let alive: HashSet<u64> = live
            .into_iter()
            .chain(painted.iter())
            .map(LiveBrush::id)
            .collect();
        self.textures.retain(|id, _| alive.contains(id));
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.textures.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::image_buffer::Rect2;
    use crate::model::image_frame::LongEdge;
    use crate::model::masks::BrushStroke;

    fn stroke() -> BrushStroke {
        BrushStroke {
            points: vec![[0.2, 0.2], [0.4, 0.4]].into(),
            radius: 0.05,
            feather: 0.5,
            flow: 1.0,
            density: 1.0,
            erase: false,
            auto_mask: false,
        }
    }

    #[test]
    fn finish_keeps_gpu_texture_until_brush_is_pruned() {
        let ctx = egui::Context::default();
        let mut cache = LiveBrushTextures::default();
        let mut brush = LiveBrush::new((0, 0, 0), &stroke(), LongEdge::new(1.0));
        let visible = Rect2::from_min_size([0., 0.], [200., 200.]);
        let to_image = |p: [f32; 2]| [p[0] / 200., p[1] / 200.];
        let to_screen = |p: [f32; 2]| [p[0] * 200., p[1] * 200.];
        let radius = |_: [f32; 2], r: f32| r * 200.;

        assert!(brush.update(1.0, visible, &to_image, &to_screen, &radius, [255, 0, 0]));
        let id = cache
            .sync_upload(&ctx, &mut brush)
            .expect("uploaded live brush texture");
        assert_eq!(cache.len(), 1);

        // Partial update keeps the same texture handle.
        brush.follow(&[[0.2, 0.2], [0.4, 0.4], [0.5, 0.5]]);
        assert!(brush.update(1.0, visible, &to_image, &to_screen, &radius, [255, 0, 0]));
        assert_eq!(cache.sync_upload(&ctx, &mut brush), Some(id));

        // Finishing frees CPU pixels while the GPU texture remains usable.
        brush.finish();
        assert_eq!(brush.size(), [0, 0]);
        assert!(brush.matches_view(visible, &to_image));
        assert_eq!(cache.shown_texture(&brush), Some(id));

        // Once dropped from live & painted, the GPU handle is pruned immediately.
        cache.retain_alive(None, &[]);
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.shown_texture(&brush), None);
    }
}
