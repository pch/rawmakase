//! Photo info hover text and Loupe overlay.
use super::{LibraryCore, LibraryHost, LibraryUi};
use crate::app::ui::design::Tone;
use crate::app::ui::theme;
use crate::metadata::PhotoInfo;
use eframe::egui;
use std::ops::DerefMut;

impl<C: DerefMut<Target = LibraryCore>, U: DerefMut<Target = LibraryUi>> LibraryHost<C, U> {
    /// A grid cell's hover, as Lightroom's: file name, capture time and
    /// dimensions. The info is read from the catalog once per hovered photo.
    pub(super) fn hover_text(&mut self, photo: &crate::catalog::Photo) -> String {
        if self
            .hover_info
            .as_ref()
            .is_none_or(|(id, _)| *id != photo.id)
        {
            let info = self.session.catalog().photo_info(photo.id).ok().flatten();
            self.hover_info = Some((photo.id, info));
        }
        let info = self.hover_info.as_ref().and_then(|(_, info)| info.as_ref());
        [
            Some(format!(
                "{}{}",
                photo.display_name(),
                super::cell::copy_suffix(photo)
            )),
            Some(photo.capture_text()).filter(|t| !t.is_empty()),
            info.and_then(PhotoInfo::dimensions_text),
            self.editable_preview(photo.id)
                .map(|copy| super::cell::CopyState::of(copy).text().to_string()),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
    }
}

/// What the Loupe's Info overlay (I) shows, as Lightroom's Info 1 and 2.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Overlay {
    #[default]
    Off,
    /// File name, capture time and dimensions.
    Info1,
    /// File name, exposure, camera and lens.
    Info2,
}
impl Overlay {
    pub(super) fn next(self) -> Self {
        match self {
            Self::Off => Self::Info1,
            Self::Info1 => Self::Info2,
            Self::Info2 => Self::Off,
        }
    }
}

impl<C: DerefMut<Target = LibraryCore>, U: DerefMut<Target = LibraryUi>> LibraryHost<C, U> {
    /// I: the Loupe's Info overlay goes to Info 1, Info 2, then off. Develop shows
    /// the same one over the photo being edited.
    pub(in crate::app) fn cycle_loupe_info(&mut self) {
        self.ui.loupe_info = self.ui.loupe_info.next();
    }
    /// Draws the Loupe's Info overlay in the top left of `rect`.
    pub(in crate::app) fn loupe_overlay(&mut self, painter: &egui::Painter, rect: egui::Rect) {
        if self.ui.loupe_info == Overlay::Off {
            return;
        }
        let Some(photo) = self.selection.active.and_then(|id| self.photo(id)).cloned() else {
            return;
        };
        let info = self.active_info().unwrap_or_default();
        let name = format!(
            "{}{}",
            photo.display_name(),
            super::cell::copy_suffix(&photo)
        );
        let lines: Vec<String> = match self.ui.loupe_info {
            Overlay::Info1 => vec![
                Some(name),
                Some(photo.capture_text()).filter(|t| !t.is_empty()),
                info.dimensions_text(),
            ],
            _ => vec![
                Some(name),
                Some(
                    [info.exposure_text(), info.focal_text(), info.iso_text()]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(", "),
                )
                .filter(|s| !s.is_empty()),
                Some(
                    [info.camera.clone(), info.lens]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join(" · "),
                )
                .filter(|s| !s.is_empty()),
            ],
        }
        .into_iter()
        .flatten()
        .collect();
        let text = theme::palette(painter.ctx()).tone(Tone::STRONG);
        let mut y = rect.top() + 12.;
        for (i, line) in lines.iter().enumerate() {
            let size = if i == 0 { 15. } else { 12. };
            let font = egui::FontId::proportional(size);
            let at = egui::pos2(rect.left() + 14., y);
            // A shadow keeps the text readable on any photo.
            painter.text(
                at + egui::vec2(1., 1.),
                egui::Align2::LEFT_TOP,
                line,
                font.clone(),
                egui::Color32::from_black_alpha(200),
            );
            painter.text(at, egui::Align2::LEFT_TOP, line, font, text);
            y += size + 5.;
        }
    }
}

impl<C: std::ops::Deref<Target = super::LibraryCore>, U: std::ops::Deref<Target = super::LibraryUi>>
    super::LibraryHost<C, U>
{
    /// Which Info overlay shows, by name.
    #[cfg(test)]
    pub(in crate::app) fn loupe_info(&self) -> String {
        format!("{:?}", self.ui.loupe_info)
    }
}
