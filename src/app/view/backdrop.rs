//! The backdrop behind the photo in Develop and the Library's Loupe: the
//! theme's own color, or one of Lightroom's six shades from white to black
//! for judging a high- or low-key photo against another surround. It is
//! chosen from the menu a right click on the backdrop opens, or in
//! Preferences, and kept in the session. The toolbars under the photo,
//! Compare, Survey and the grid keep the theme's color.
use crate::app::ui::design::Tone;
use crate::app::ui::theme::Palette;
use crate::app::ui::widgets::{
    context_clicked, menu_at_pointer, menu_item, menu_separator, menu_width,
};
use eframe::egui::{self, Color32, Rect, Sense};

pub(crate) use super::backdrop_choice::Backdrop;

/// The color drawn behind the photo with `palette`, sRGB-encoded.
pub(in crate::app) fn fill(backdrop: Backdrop, palette: &Palette) -> Color32 {
    backdrop
        .gray_fill()
        .map_or_else(|| palette.photo_backdrop(), Color32::from_gray)
}

/// Text drawn straight on the backdrop, such as "Loading…": the theme's
/// `tone` on its own color, else a grey that reads on the shade whatever
/// the theme, dark on the lighter shades and light on the darker ones.
pub(in crate::app) fn text(backdrop: Backdrop, palette: &Palette, tone: Tone) -> Color32 {
    backdrop
        .gray_text()
        .map_or_else(|| palette.tone(tone), Color32::from_gray)
}

/// Opens the Background Color menu on a right click (or Control-click on
/// macOS) on `response`, with `current` checked; returns the color chosen.
pub(in crate::app) fn menu(response: &egui::Response, current: Backdrop) -> Option<Backdrop> {
    menu_if(response, current, true)
}

/// Like [`menu`], but opens only when `allow_open` is true; any other click on
/// `response` still closes an already-open menu.
pub(in crate::app) fn menu_if(
    response: &egui::Response,
    current: Backdrop,
    allow_open: bool,
) -> Option<Backdrop> {
    let mut chosen = None;
    menu_at_pointer(response, allow_open && context_clicked(response), |ui| {
        menu_width(ui, 180.);
        ui.spacing_mut().item_spacing.y = 0.;
        // A heading, greyed out as Lightroom's is.
        menu_item(ui, "Background Color", "", false, false);
        for backdrop in Backdrop::ALL {
            if menu_item(ui, backdrop.label(), "", true, backdrop == current) {
                chosen = Some(backdrop);
                ui.close();
            }
            if backdrop == Backdrop::Default {
                menu_separator(ui);
            }
        }
    });
    chosen.filter(|c| *c != current)
}

impl crate::app::Editor {
    /// Fills `outer`, a photo view's whole area, with the backdrop, and opens
    /// the backdrop's menu on a right click anywhere in it that the photo's own
    /// view, drawn over it later, doesn't take. Returns the area inside the
    /// photo's margin, where the photo goes.
    pub(in crate::app) fn backdrop_stage(&mut self, ui: &mut egui::Ui, outer: Rect) -> Rect {
        let palette = crate::app::ui::theme::palette(ui.ctx());
        ui.painter()
            .rect_filled(outer, 0., fill(self.view.backdrop, &palette));
        // Sensed before the photo's view so that, drawn over it, the view keeps
        // its own clicks.
        let stage = ui.interact(outer, ui.id().with("backdrop-stage"), Sense::click());
        self.backdrop_menu(&stage);
        outer.shrink(crate::app::shell::workspace::PHOTO_MARGIN)
    }
    /// Opens the backdrop's menu from `response` and keeps the color chosen.
    pub(in crate::app) fn backdrop_menu(&mut self, response: &egui::Response) {
        self.backdrop_menu_if(response, true);
    }
    /// Opens the backdrop's menu from `response` when `allow_open` is true, and
    /// closes an open menu on any other click on `response`.
    pub(in crate::app) fn backdrop_menu_if(&mut self, response: &egui::Response, allow_open: bool) {
        if let Some(chosen) = menu_if(response, self.view.backdrop, allow_open) {
            self.set_backdrop(chosen);
            response.ctx.request_repaint();
        }
    }
    /// Shows `backdrop` behind the photo from now on, and saves it.
    pub(in crate::app) fn set_backdrop(&mut self, backdrop: Backdrop) {
        if backdrop != self.view.backdrop {
            self.view.backdrop = backdrop;
            let _ = self.save_session();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_read_back_and_unknown_names_read_as_the_default() {
        for backdrop in Backdrop::ALL {
            assert_eq!(Backdrop::from_key(backdrop.key()), backdrop);
        }
        assert_eq!(Backdrop::from_key(Some("mauve")), Backdrop::Default);
        assert_eq!(Backdrop::from_key(Some("")), Backdrop::Default);
        assert_eq!(Backdrop::from_key(None), Backdrop::Default);
    }

    #[test]
    fn the_default_follows_the_palette() {
        let palette = Palette::DEFAULT;
        assert_eq!(fill(Backdrop::Default, &palette), palette.photo_backdrop());
        assert_eq!(
            fill(Backdrop::MediumGray, &palette),
            Color32::from_gray(128)
        );
    }

    #[test]
    fn text_on_a_shade_reads_on_it() {
        let palette = Palette::DEFAULT;
        for backdrop in Backdrop::ALL.into_iter().skip(1) {
            let [text, fill] = [
                text(backdrop, &palette, Tone::FAINT),
                fill(backdrop, &palette),
            ]
            .map(|c| i32::from(c.r()));
            assert!((text - fill).abs() >= 80, "{backdrop:?}");
        }
    }
}

#[cfg(test)]
#[path = "backdrop_editor_tests.rs"]
mod editor_tests;
