//! The Negative panel: a scanned film negative turned into a positive before
//! everything else renders (`develop::negative`). The film type, the film base
//! picker and Auto's levels; each is one History step, named "Negative".
use super::super::{control_row, favorites};
use super::Action;
use crate::app::develop::negative::{STEP, refusal_text};
use crate::app::develop::state::{Tool, ViewState};
use crate::app::develop::step_name::StepName;
use crate::app::ui::design::{Tone, radius, size, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::{collapsed_adjustment_section, segmented, toolbar_action_sized};
use crate::app::worker::AutoKind;
use crate::camera_data::Metadata;
use crate::model::negative::{FilmType, UNPICKED_BASE, grey_before};
use crate::model::recipe::Recipe;
use eframe::egui::{self, Sense, Vec2};

/// What the Negative panel shows of the editor this frame.
#[derive(Clone, Copy)]
pub(in crate::app::develop::panels::inspector) struct View {
    /// The photo is decoded, which the picker and Auto read.
    pub decoded: bool,
    /// An Auto estimate is running (any panel's: one runs at a time).
    pub auto_running: bool,
    /// The last Auto found part of the film holder in this crop
    /// (`ViewState::negative_holder`).
    pub holder_in_crop: bool,
}

/// The film type as the panel's switch shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Film {
    Off,
    Colour,
    BlackWhite,
}
impl Film {
    fn of(r: &Recipe) -> Self {
        match r.negative.as_ref().map(|n| n.film) {
            None => Film::Off,
            Some(FilmType::Colour) => Film::Colour,
            Some(FilmType::BlackWhite) => Film::BlackWhite,
        }
    }
    /// As the switch and History name it.
    fn label(self) -> &'static str {
        match self {
            Film::Off => "Off",
            Film::Colour => "Color",
            Film::BlackWhite => "B&W",
        }
    }
}

/// Draws the panel.
pub(in crate::app::develop::panels::inspector) fn show(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    metadata: Option<&Metadata>,
    facts: &View,
    palette: &theme::Palette,
) -> Vec<Action> {
    let mut actions = Vec::new();
    if collapsed_adjustment_section(ui, step, "Negative", |ui, step| {
        ui.add_space(space::XS);
        let film_row = ui.scope(|ui| show_film(ui, step, r, metadata));
        favorites::favorite_menu(
            ui,
            film_row.response.rect,
            &mut view.favorites,
            crate::session::FavoriteControl::NegativeFilm,
        );
        if r.negative.is_none() {
            return;
        }
        let base_row = ui.scope(|ui| show_film_base(ui, step, r, view, metadata, facts, palette));
        favorites::favorite_menu(
            ui,
            base_row.response.rect,
            &mut view.favorites,
            crate::session::FavoriteControl::NegativeFilmBase,
        );
        let levels_row = ui.scope(|ui| show_levels(ui, r, facts, palette, &mut actions));
        favorites::favorite_menu(
            ui,
            levels_row.response.rect,
            &mut view.favorites,
            crate::session::FavoriteControl::NegativeLevels,
        );
        // An HDR master renders no conversion (`model::hdr::check_for`): a raw's
        // converted positive is a print, which renders in SDR, and an HDR file's master
        // applies Exposure to its light before anything reads it. The photo shows its
        // SDR rendition.
        if r.hdr.enabled {
            note(
                ui,
                "The HDR master doesn't render a conversion yet: \
                 the photo shows its SDR rendition",
                palette.warning(),
            );
        }
        // Why the picker and Auto are off, said where they are.
        if !facts.decoded {
            note(
                ui,
                "The picker and Auto work once the photo has loaded",
                palette.tone(Tone::SOFT),
            );
        } else if facts.auto_running {
            note(ui, "Measuring…", palette.tone(Tone::SOFT));
        }
    }) {
        r.negative = None;
    }
    // Turned off, reset or undone, the conversion takes its picker with it
    // (`Editor::reconcile_view` puts it away too, for undo).
    if r.negative.is_none() && view.is(Tool::FilmBase) {
        view.set_tool(Tool::None);
    }
    if r.negative.is_none() {
        view.negative_holder = None;
    }
    actions
}

/// Draws Negative's Film selector row, shared with Favorites.
pub(in crate::app::develop::panels::inspector) fn show_film(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    metadata: Option<&Metadata>,
) {
    let shown = Film::of(r);
    let mut film = shown;
    control_row(ui, "Film", |ui| {
        let options = [Film::Off, Film::Colour, Film::BlackWhite].map(|f| (f, f.label()));
        segmented(ui, &mut film, &options, ui.available_width())
    });
    if film != shown {
        let kind = match film {
            Film::Off => None,
            Film::Colour => Some(FilmType::Colour),
            Film::BlackWhite => Some(FilmType::BlackWhite),
        };
        if let (Some(m), Some(_), Some(n)) = (metadata, kind, r.negative.as_mut()) {
            *n = n.for_photo(m);
        }
        r.set_negative_film(kind);
        step.name(STEP.into(), film.label().into());
    }
}

/// Draws Negative's Film base row and picker, shared with Favorites.
pub(in crate::app::develop::panels::inspector) fn show_film_base(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    metadata: Option<&Metadata>,
    facts: &View,
    palette: &theme::Palette,
) {
    let Some(n) = r.negative.clone() else {
        ui.add_enabled_ui(false, |ui| {
            control_row(ui, "Film base", |ui| {
                ui.label(
                    egui::RichText::new("Enable Film first")
                        .size(text::SMALL)
                        .color(palette.tone(Tone::MUTED)),
                );
            });
        });
        return;
    };
    let soft = |ui: &mut egui::Ui, words: &str, tone: Tone| {
        ui.label(
            egui::RichText::new(words)
                .size(text::SMALL)
                .color(palette.tone(tone)),
        );
    };
    control_row(ui, "Film base", |ui| {
        match (n.base_picked(), n.levels_measured()) {
            (true, _) => {
                soft(ui, "Picked", Tone::TEXT);
                let clear = icon_button(ui, Icon::Close, "Clear film base", true, None)
                    .on_hover_text(
                        "Clear the picked base: the frame's thinnest film is black again",
                    );
                if clear.clicked() {
                    let current = metadata.map_or_else(|| n.clone(), |m| n.for_photo(m));
                    r.negative =
                        Some(current.with_base(UNPICKED_BASE, grey_before(r.camera_exposure)));
                    step.name(STEP.into(), "Film Base".into());
                }
            }
            (false, true) => soft(ui, "From Auto", Tone::TEXT),
            (false, false) => soft(ui, "Not picked", Tone::LABEL),
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let picking = view.is(Tool::FilmBase);
            let picker = icon_button(
                ui,
                Icon::Eyedropper,
                "Film base picker",
                facts.decoded,
                Some(picking),
            );
            if picker
                .on_hover_text("Film base picker: click the clear film edge, beside the frame")
                .clicked()
            {
                view.toggle(Tool::FilmBase);
            }
        });
    });
    if view.is(Tool::FilmBase)
        && let Some(refusal) = view.film_base_refusal
    {
        note(ui, refusal_text(refusal), palette.warning());
    }
}

/// Draws Negative's Levels row and Auto button, shared with Favorites.
pub(in crate::app::develop::panels::inspector) fn show_levels(
    ui: &mut egui::Ui,
    r: &Recipe,
    facts: &View,
    palette: &theme::Palette,
    actions: &mut Vec<Action>,
) {
    let Some(n) = r.negative.as_ref() else {
        ui.add_enabled_ui(false, |ui| {
            control_row(ui, "Levels", |ui| {
                ui.label(
                    egui::RichText::new("Enable Film first")
                        .size(text::SMALL)
                        .color(palette.tone(Tone::MUTED)),
                );
            });
        });
        return;
    };
    let soft = |ui: &mut egui::Ui, words: &str, tone: Tone| {
        ui.label(
            egui::RichText::new(words)
                .size(text::SMALL)
                .color(palette.tone(tone)),
        );
    };
    let (status, tone) = match n.levels_measured() {
        false => ("Not measured", Tone::LABEL),
        true => ("Measured", Tone::TEXT),
    };
    let status_below = control_row(ui, "Levels", |ui| {
        let status_width = ui
            .painter()
            .layout_no_wrap(
                status.to_owned(),
                egui::FontId::proportional(text::SMALL),
                egui::Color32::PLACEHOLDER,
            )
            .size()
            .x;
        let status_below = status_width + ui.spacing().item_spacing.x + 52. > ui.available_width();
        if !status_below {
            soft(ui, status, tone);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let auto = toolbar_action_sized(
                ui,
                "Auto",
                Vec2::new(52., size::CONTROL + 2.),
                false,
                facts.decoded && !facts.auto_running,
                0,
            );
            let auto = crate::app::ui::widgets::named(auto, "Auto levels");
            if auto
                .on_hover_text(
                    "Set the brightness from the frame's midtones inside the crop, \
                     leaving out its border, and the black point from its thinnest film \
                     unless a base is picked",
                )
                .clicked()
            {
                actions.push(Action::Auto(AutoKind::Negative));
            }
        });
        status_below
    });
    if status_below {
        control_row(ui, "", |ui| soft(ui, status, tone));
    }
    if facts.holder_in_crop {
        note(
            ui,
            "The crop holds part of the film holder, which can throw Auto off: \
             crop it out and press Auto again",
            palette.warning(),
        );
    }
}

/// A small icon button, as the film base picker is drawn: `name` to screen readers,
/// off unless `enabled`, and a toggle shown pressed when `pressed` is `Some(true)`.
fn icon_button(
    ui: &mut egui::Ui,
    icon: Icon,
    name: &str,
    enabled: bool,
    pressed: Option<bool>,
) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(26., 20.), sense);
    let down = pressed == Some(true);
    let hovered = enabled && response.hovered();
    if down || hovered {
        let fill = if down { Tone::PRESSED } else { Tone::OUTLINE };
        ui.painter()
            .rect_filled(rect, radius::CONTROL, palette.tone(fill));
    }
    // Dimmed as a disabled button's label is.
    let tone = match (enabled, down || hovered) {
        (false, _) => Tone::OUTLINE_STRONG,
        (true, true) => Tone::STRONG,
        (true, false) => Tone::LABEL,
    };
    icons::paint_at(ui.painter(), icon, rect.center(), 14., palette.tone(tone));
    // A button to screen readers; a toggle says whether it is pressed.
    response.widget_info(|| match pressed {
        Some(down) => egui::WidgetInfo::selected(egui::WidgetType::Button, enabled, down, name),
        None => egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name),
    });
    response
}

/// A line under the rows, at the controls' left edge, wrapped to their width.
fn note(ui: &mut egui::Ui, words: &str, color: egui::Color32) {
    let left = crate::app::ui::widgets::control_left(ui);
    let width = ui.available_width();
    let galley = ui.painter().layout(
        words.to_owned(),
        egui::FontId::proportional(text::SMALL),
        color,
        width - left,
    );
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, galley.size().y), Sense::hover());
    ui.painter()
        .galley(egui::pos2(rect.left() + left, rect.top()), galley, color);
    // Read out as the text it shows.
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, words));
}
