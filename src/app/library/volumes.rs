//! Lightroom's volume header row in the Folders panel.
#[cfg(not(test))]
pub(super) use super::volumes_core::beside_roots;
#[cfg(test)]
pub(super) use super::volumes_core::*;
use crate::app::ui::design::{Tone, radius, text};
use crate::app::ui::theme;
use crate::platform::volume::Volume;
use eframe::egui::{self, Color32, Vec2};

/// A volume's header in the folder tree: a dot lit green when the drive is
/// attached, its name, its free space (or Offline) and a disclosure chevron
/// on the right. Clicking it folds its folders away. While folders are
/// dragged over it that can go beside its root folders (`takes`), it is lit
/// as a folder row is.
pub(super) fn volume_row(
    ui: &mut egui::Ui,
    volume: &Volume,
    attached: Option<bool>,
    space: Option<(u64, u64)>,
    photos: usize,
    open: bool,
    takes: &dyn Fn(&super::DraggedFolder) -> bool,
) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.), egui::Sense::click());
    let painter = ui.painter();
    let hovered = response.hovered();
    let dropping = response
        .dnd_hover_payload::<super::DraggedFolder>()
        .is_some_and(|d| takes(&d));
    if dropping {
        painter.rect_filled(rect, radius::CONTROL, palette.selected_row());
        painter.rect_stroke(
            rect.shrink(0.5),
            3.,
            egui::Stroke::new(1., palette.selected_marker()),
            egui::StrokeKind::Inside,
        );
    } else if hovered {
        painter.rect_filled(rect, radius::CONTROL, palette.tone(Tone::CARD));
    }
    let y = rect.center().y;
    // The dot over the folder tree's chevrons, the name over its folder
    // icons; the chevron ends where the folders' counts do.
    let dot = egui::pos2(rect.left() + 13.5, y);
    if attached == Some(true) {
        painter.circle_filled(dot, 3.5, Color32::from_rgb(110, 200, 90));
    } else {
        let ring = palette.tone(if attached == Some(false) {
            Tone::SECONDARY
        } else {
            Tone::OUTLINE_STRONG
        });
        painter.circle_stroke(dot, 3., egui::Stroke::new(1., ring));
    }
    let chevron = if open {
        crate::app::ui::icons::Icon::ChevronDown
    } else {
        crate::app::ui::icons::Icon::ChevronRight
    };
    crate::app::ui::icons::paint_at(
        painter,
        chevron,
        egui::pos2(rect.right() - 15.5, y),
        11.,
        palette.tone(if hovered { Tone::SOFT } else { Tone::DISABLED }),
    );
    let gb = |bytes: u64| bytes as f64 / 1e9;
    let detail = match (attached, space) {
        (Some(false), _) => "Offline".to_string(),
        (_, Some((free, _))) => format!("{:.0} GB free", gb(free)),
        _ => String::new(),
    };
    // The free space turns to the warning color once the drive is over 90% full.
    let full = attached != Some(false)
        && space.is_some_and(|(free, total)| total > 0 && (free as f64) < total as f64 * 0.1);
    let detail_color = if full {
        palette.warning()
    } else {
        palette.tone(Tone::FAINT)
    };
    let detail = painter.layout_no_wrap(
        detail,
        egui::FontId::proportional(text::SMALL),
        detail_color,
    );
    let detail_left = rect.right() - 27. - detail.size().x;
    painter.galley(
        egui::pos2(detail_left, y - detail.size().y / 2.),
        detail,
        detail_color,
    );
    let name_left = rect.left() + 22.;
    let name = painter.layout_no_wrap(
        volume.name.clone(),
        egui::FontId::proportional(text::LABEL),
        palette.tone(if hovered { Tone::STRONG } else { Tone::TEXT }),
    );
    painter
        .with_clip_rect(rect.with_min_x(name_left).with_max_x(detail_left - 8.))
        .galley(
            egui::pos2(name_left, y - name.size().y / 2.),
            name,
            palette.tone(Tone::TEXT),
        );
    let space_text = space
        .map(|(free, total)| format!(" · {:.0} of {:.0} GB free", gb(free), gb(total)))
        .unwrap_or_default();
    // No tip while something is dragged over it: it would cover the
    // folders below.
    if egui::DragAndDrop::has_any_payload(ui.ctx()) {
        return response;
    }
    response.on_hover_text(match (&volume.mount, attached) {
        (None, _) => format!("Startup disk · {photos} photos{space_text}"),
        (Some(mount), Some(false)) => format!("{} is not attached", mount.display()),
        (Some(mount), _) => format!("{} · {photos} photos{space_text}", mount.display()),
    })
}
