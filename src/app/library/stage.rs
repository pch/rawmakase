//! Photos shown large, side by side, as Compare and Survey show them: each
//! fitted to its place with its edit at the size shown (see `screen`), the
//! grid's preview standing in until it is ready, and a caption below.
use super::hover_lens::Drawn;
use super::previews::EditSource;
use super::screen::Shown;
use crate::app::library::photo_metadata::{flag_icon, label_color};
use crate::app::ui::design::{Tone, inset, radius, text};
use crate::app::ui::theme;
use crate::catalog::{Photo, PhotoId};
use eframe::egui::{self, Color32, Rect, Vec2};
use std::collections::HashMap;

/// The strip under each photo: its role, name, rating, flag and label.
const CAPTION: f32 = 26.;
/// Space between the photos and around them.
pub(super) const MARGIN: f32 = inset::STAGE;
/// Below this many pixels the grid's preview of a JPEG, TIFF or PNG is
/// sharp enough, and no screen preview is made.
const GRID_EDGE: u32 = 640;
/// Seconds an edit stamp is trusted before it is read again.
const STAMP_AGE: f64 = 0.5;

/// Edit stamps by photo, with when each was read.
#[derive(Debug, Default)]
pub(super) struct Stamps(HashMap<PhotoId, (u64, f64)>);

impl Stamps {
    /// Drops the cached edit stamp of photo `id`, so the next read queries the
    /// catalog at once.
    pub(super) fn forget(&mut self, id: PhotoId) {
        self.0.remove(&id);
    }
}

impl<
    C: std::ops::DerefMut<Target = super::LibraryCore>,
    U: std::ops::DerefMut<Target = super::LibraryUi>,
> super::LibraryHost<C, U>
{
    /// Draws `photo` fitted to `rect`, or enlarged to `zoomed` and cut to
    /// its place, outlined when `active`, with its caption below (led by
    /// `role`, e.g. "Select"), and with `show_note` a note on what is shown
    /// (offline, loading). Returns where the photo is drawn, the texture
    /// drawn there and what it shows.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn stage_photo(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        photo: &Photo,
        role: Option<&str>,
        active: bool,
        preview_slot: super::PreviewSlot,
        screen_slot: super::ScreenSlot,
        zoomed: Option<Rect>,
        show_note: bool,
    ) -> Option<(Rect, egui::TextureId, Drawn)> {
        let palette = theme::palette(ui.ctx());
        let captioned = captioned(rect);
        let image_area = image_area(rect);
        let (texture, note) =
            self.stage_preview(ui.ctx(), photo, image_area, preview_slot, screen_slot);
        let ppp = ui.ctx().pixels_per_point();
        let shown = texture.map(|(texture, drawn)| {
            let at = zoomed.unwrap_or_else(|| fitted_rect(image_area, texture.size_vec2(), ppp));
            let uv = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.));
            ui.painter()
                .with_clip_rect(image_area)
                .image(texture.id(), at, uv, Color32::WHITE);
            if active {
                ui.painter().rect_stroke(
                    at.intersect(image_area).expand(3.),
                    1.,
                    egui::Stroke::new(1.5, palette.tone(Tone::TEXT)),
                    egui::StrokeKind::Outside,
                );
            }
            (at, texture.id(), drawn)
        });
        if let Some(note) = note.filter(|_| show_note) {
            ui.painter().text(
                image_area.center_bottom() - Vec2::new(0., 8.),
                egui::Align2::CENTER_BOTTOM,
                note,
                egui::FontId::proportional(text::SMALL),
                palette.tone(Tone::LABEL),
            );
        }
        if captioned {
            let caption = Rect::from_min_max(rect.left_bottom() - Vec2::new(0., CAPTION), rect.max);
            let painter = ui.painter().with_clip_rect(caption);
            caption_strip(&painter, caption, role, photo, active);
        }
        shown
    }
    /// The photo's screen preview, or the grid's until it is ready, with
    /// what it shows, and a note on what is shown.
    fn stage_preview(
        &mut self,
        ctx: &egui::Context,
        photo: &Photo,
        area: Rect,
        preview_slot: super::PreviewSlot,
        screen_slot: super::ScreenSlot,
    ) -> (Option<(egui::TextureHandle, Drawn)>, Option<String>) {
        self.request_previews_in(preview_slot, photo);
        self.sync_textures(ctx);
        let stand_in = self
            .drawn_texture(photo)
            .map(|(texture, drawn)| (texture.clone(), drawn));
        if !self.is_available(&photo.path) {
            let note = match stand_in {
                Some(_) => "Offline: showing the cached preview",
                None => "Offline, and there is no cached preview",
            };
            return (stand_in, Some(note.into()));
        }
        let ppp = ctx.pixels_per_point();
        if self.core.reads_suspended {
            return (stand_in, None);
        }
        let view = [(area.width() * ppp) as u32, (area.height() * ppp) as u32];
        // A JPEG, TIFF or PNG without an edit looks as its file does: the grid's
        // preview of it will do. A photo developed is rendered, so its current
        // edit always shows.
        if view[0].max(view[1]) <= GRID_EDGE && stand_in.is_some() && !self.develops(photo) {
            return (stand_in, None);
        }
        let stamp = self.edit_stamp(ctx, photo.id);
        let core = &mut *self.core;
        let ui = &mut *self.ui;
        let (catalog, defaults, extension_filters, sdr_rendition) = (
            core.session.catalog(),
            &core.defaults,
            &core.extension_filters,
            core.sdr_rendition(),
        );
        let edit = || {
            super::core::edit_source_with_filters(catalog, photo.id, Some(extension_filters))
                .map(|s| s.with_sdr_rendition(sdr_rendition))
                .or_else(|| Some(EditSource::Defaults(defaults.clone(), photo.orientation)))
        };
        match core.screen.get_in(screen_slot, photo, view, stamp, edit) {
            Shown::Ready(key, buffer) => {
                let texture = ui
                    .gpu
                    .screen_texture(ctx, &key, buffer)
                    .map(|texture| (texture.clone(), Drawn::Edit))
                    .or(stand_in);
                (texture, None)
            }
            Shown::Loading => (stand_in, Some("Loading…".into())),
            // Said in the top bar (`poll_previews`); the grid's preview stays.
            Shown::Failed => (stand_in, None),
        }
    }
    /// The photo's edit stamp (see `Catalog::edit_stamp`), read again at
    /// most every `STAMP_AGE` seconds, so an edit saved elsewhere shows soon
    /// without reading the edit every frame.
    pub(super) fn edit_stamp(&mut self, ctx: &egui::Context, id: PhotoId) -> u64 {
        let now = ctx.input(|i| i.time);
        let stamps = &mut self.ui.stamps.0;
        match stamps.get(&id) {
            Some((stamp, read)) if now - read < STAMP_AGE => *stamp,
            _ => {
                let stamp = self
                    .core
                    .session
                    .catalog()
                    .edit_stamp(id)
                    .unwrap_or_default();
                stamps.retain(|_, (_, read)| now - *read < STAMP_AGE);
                stamps.insert(id, (stamp, now));
                stamp
            }
        }
    }
}

/// Where a preview `size` texels big is drawn, fitted in `area` at `ppp`
/// pixels per point.
///
/// A preview that fits `area`, filling it to within a pixel on one side, is the
/// one made for it: it is drawn one texel to one screen pixel, on whole pixels,
/// as a fraction of a pixel off in size or place, linear filtering would soften
/// it. Each side is measured on its own; the view's fraction of a pixel on its
/// short side is no reason to scale. A stand-in of another size (the grid's
/// preview, or one from before the window was resized) is scaled to fit.
pub(super) fn fitted_rect(area: Rect, size: Vec2, ppp: f32) -> Rect {
    let view = area.size() * ppp;
    let fits = size.x <= view.x + 1. && size.y <= view.y + 1.;
    let fills = size.x >= view.x - 1. || size.y >= view.y - 1.;
    let scale = if fits && fills {
        1. / ppp
    } else {
        (area.width() / size.x).min(area.height() / size.y)
    };
    let fit = Rect::from_center_size(area.center(), size * scale);
    let snap = |v: f32| (v * ppp).round() / ppp;
    fit.translate(egui::pos2(snap(fit.min.x), snap(fit.min.y)) - fit.min)
}
/// Whether a tile `rect` big has room for a caption; one too small shows the
/// photo alone.
fn captioned(rect: Rect) -> bool {
    rect.height() > CAPTION * 3.
}
/// Where the photo of a tile `rect` big goes: above its caption.
pub(super) fn image_area(rect: Rect) -> Rect {
    if captioned(rect) {
        Rect::from_min_max(rect.min, rect.max - Vec2::new(0., CAPTION))
    } else {
        rect
    }
}
/// "SELECT  DSCF0001.RAF  ★★★  ⚑  ■" under a photo.
fn caption_strip(
    painter: &egui::Painter,
    rect: Rect,
    role: Option<&str>,
    photo: &Photo,
    active: bool,
) {
    let palette = theme::palette(painter.ctx());
    let y = rect.center().y;
    let mut x = rect.left();
    if let Some(role) = role {
        let shown = painter.text(
            egui::pos2(x, y),
            egui::Align2::LEFT_CENTER,
            role.to_uppercase(),
            egui::FontId::proportional(text::SMALL),
            palette.tone(if active { Tone::SOFT } else { Tone::FAINT }),
        );
        x = shown.right() + 10.;
    }
    let name = painter.text(
        egui::pos2(x, y),
        egui::Align2::LEFT_CENTER,
        format!(
            "{}{}",
            photo.display_name(),
            super::cell::copy_suffix(photo)
        ),
        egui::FontId::proportional(text::LABEL),
        palette.tone(if active { Tone::STRONG } else { Tone::LABEL }),
    );
    let mut x = name.right() + 12.;
    if photo.rating > 0 {
        let stars = painter.text(
            egui::pos2(x, y),
            egui::Align2::LEFT_CENTER,
            "★".repeat(photo.rating.clamp(0, 5) as usize),
            egui::FontId::proportional(text::SMALL),
            palette.tone(Tone::SOFT),
        );
        x = stars.right() + 10.;
    }
    if photo.flag != 0 {
        flag_icon(painter, &palette, egui::pos2(x + 6., y), photo.flag, true);
        x += 20.;
    }
    if let Some(color) = label_color(&palette, &photo.label) {
        let chip = Rect::from_center_size(egui::pos2(x + 5., y), Vec2::splat(10.));
        painter.rect_filled(chip, radius::SMALL, color);
    }
}
