//! Develop's Favorites tab: the pinned controls ([`Favorite`]) in the user's
//! order, each drawn by its own panel's code, so it behaves there as in its
//! panel; the menus that pin a control from Edit and Crop; and the Customize
//! view that pins, unpins and orders them.
use super::{defringe, orientation_row, panels, setting_control, subheading};
use crate::app::Editor;
use crate::app::develop::favorites::{Favorite, Favorites};
use crate::app::develop::ops::BANDS;
use crate::app::develop::panels::basic_keys;
use crate::app::develop::state::ViewState;
use crate::app::develop::step_name::StepName;
use crate::app::ui::design::{Tone, button, inset, radius, size, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{
    menu_item, menu_separator, menu_width, paint_drag_grip, primary_button, row_context_menu,
    search_field, set_edit_context,
};
use crate::camera_data::Metadata;
use crate::develop::targeted::TargetWeights;
use crate::model::panels::{Panel, PanelState};
use crate::model::params::ParameterId;
use crate::model::recipe::Recipe;
use crate::presets::curves::SavedCurve;
use eframe::egui::{self, Rect, Sense, Vec2};
use panels::{basic, calibration, detail, effects, lens_corrections, mixer, tone_curve, transform};

/// A Develop panel's pinnable controls, in its order.
struct Section {
    title: &'static str,
    /// The panel's switch: a pinned control says when it is off.
    panel: Option<Panel>,
    favorites: Vec<Favorite>,
}

/// Every pinnable control, by panel, in Develop's order.
fn catalog() -> [Section; 10] {
    let sliders = |ids: &[ParameterId]| ids.iter().map(|id| Favorite::Setting(*id)).collect();
    let section = |title, panel, favorites| Section {
        title,
        panel,
        favorites,
    };
    let mut tone_curve: Vec<Favorite> = vec![Favorite::ToneCurve];
    tone_curve.extend(tone_curve::REGIONS.map(Favorite::Setting));
    tone_curve.push(Favorite::Setting(ParameterId::CurveSaturation));
    let hsl = (0..3)
        .flat_map(|channel| (0..BANDS.len()).map(move |band| Favorite::Hsl { band, channel }))
        .collect();
    let mut calibration = vec![ParameterId::ShadowTint];
    calibration.extend(ParameterId::PRIMARIES.into_iter().flatten());
    [
        section("Basic", None, {
            let mut basic: Vec<Favorite> = vec![Favorite::ProfileAmount];
            basic.extend(basic::ORDER.map(Favorite::Setting));
            basic
        }),
        section(
            "Crop",
            None,
            vec![
                Favorite::Orientation,
                Favorite::Setting(ParameterId::Straighten),
            ],
        ),
        section("Tone Curve", Some(Panel::ToneCurve), tone_curve),
        section("Color Mixer", Some(Panel::ColorMixer), hsl),
        section(
            "B&W",
            Some(Panel::BlackWhiteMix),
            (0..BANDS.len()).map(Favorite::Gray).collect(),
        ),
        section("Detail", Some(Panel::Detail), sliders(&detail::SLIDERS)),
        section("Lens Corrections", Some(Panel::LensCorrections), {
            let [distortion, vignetting @ ..] = lens_corrections::SLIDERS;
            let mut lens = vec![Favorite::Setting(distortion)];
            lens.extend([0, 1].map(Favorite::Defringe));
            lens.extend(vignetting.map(Favorite::Setting));
            lens
        }),
        section(
            "Transform",
            Some(Panel::Transform),
            sliders(&transform::SLIDERS),
        ),
        section("Effects", Some(Panel::Effects), sliders(&effects::SLIDERS)),
        section(
            "Calibration",
            Some(Panel::Calibration),
            sliders(&calibration),
        ),
    ]
}

/// The section `favorite` belongs to, `None` for one that can't be pinned.
fn home(favorite: Favorite) -> Option<Section> {
    catalog()
        .into_iter()
        .find(|s| s.favorites.contains(&favorite))
}

/// The name a pinned control goes by, away from its panel: its own where that
/// says which it is ("Exposure"), else with its group's ("Vignette Amount").
fn label(favorite: Favorite) -> String {
    use ParameterId as P;
    let id = match favorite {
        Favorite::Setting(id) => id,
        Favorite::Hsl { band, channel } => {
            return format!(
                "{} {}",
                BANDS[band],
                ["Hue", "Saturation", "Luminance"][channel]
            );
        }
        Favorite::Gray(band) => return format!("B&W {}", BANDS[band]),
        Favorite::ToneCurve => return "Tone Curve".into(),
        Favorite::Orientation => return "Orientation".into(),
        Favorite::ProfileAmount => return "Profile Amount".into(),
        Favorite::Defringe(color) => return ["Defringe Purple", "Defringe Green"][color].into(),
    };
    let own = id.descriptor().label;
    let group = match id {
        P::SharpeningAmount | P::SharpeningRadius | P::SharpeningDetail | P::SharpeningMasking => {
            "Sharpening"
        }
        P::LuminanceNoise => return "Luminance NR".into(),
        P::ColorNoise => return "Color NR".into(),
        P::LuminanceDetail | P::LuminanceContrast => "Luminance",
        P::ColorNoiseDetail | P::ColorNoiseSmoothness => "Color",
        P::ManualDistortion => "Manual",
        P::LensVignetteAmount | P::LensVignetteMidpoint => "Lens Vignette",
        P::TransformRotate | P::TransformAspect => "Transform",
        P::VignetteAmount | P::VignetteMidpoint | P::VignetteFeather => "Vignette",
        P::GrainAmount | P::GrainSize | P::GrainRoughness => "Grain",
        P::ShadowTint => "Shadow",
        P::RedPrimaryHue | P::RedPrimarySaturation => "Red Primary",
        P::GreenPrimaryHue | P::GreenPrimarySaturation => "Green Primary",
        P::BluePrimaryHue | P::BluePrimarySaturation => "Blue Primary",
        P::ParametricHighlights
        | P::ParametricLights
        | P::ParametricDarks
        | P::ParametricShadows => "Curve",
        P::CurveSaturation => "Refine",
        P::Straighten => "Straighten",
        _ => return own.into(),
    };
    format!("{group} {own}")
}

/// Why pinned `favorite` can't be changed on this photo, said above it, where
/// its panel would hide it or disable it.
fn unavailable(favorite: Favorite, r: &Recipe, photo: Option<&Metadata>) -> Option<&'static str> {
    match favorite {
        Favorite::Setting(id) if !basic_keys::enabled(id, photo) => {
            Some("A monochrome photo has no white balance.")
        }
        Favorite::Hsl { .. } if mixer::black_white(r) => {
            Some("Black & white: the B&W mix applies in its place.")
        }
        Favorite::Gray(_) if !mixer::black_white(r) => Some("Applies in black & white only."),
        Favorite::ProfileAmount if !basic::has_profile_amount(r) => {
            Some("This photo's profile has no Amount.")
        }
        _ => None,
    }
}

/// Where the editor keeps this frame's pin menus' state in egui's memory.
fn pins_id() -> egui::Id {
    egui::Id::new("rawmakase-favorite-pins")
}

/// What this frame's pin menus offer, and the control one chose: kept in
/// egui's memory so a panel's controls offer pinning without each taking
/// [`Favorites`].
#[derive(Clone, Default)]
struct Pins {
    pinned: Vec<Favorite>,
    chosen: Option<Favorite>,
}

/// Makes this frame's [`offer`]s offer to pin or unpin, by what `favorites`
/// holds; the editor calls it before drawing Edit or Crop, and
/// [`take_pin`] after.
pub(super) fn offer_pins(ctx: &egui::Context, favorites: &Favorites) {
    let pins = Pins {
        pinned: favorites.pinned(),
        chosen: None,
    };
    ctx.data_mut(|d| d.insert_temp(pins_id(), pins));
}

/// Ends this frame's [`offer`]s: the control a pin menu chose to pin or unpin.
pub(super) fn take_pin(ctx: &egui::Context) -> Option<Favorite> {
    ctx.data_mut(|d| d.remove_temp::<Pins>(pins_id()))
        .and_then(|pins| pins.chosen)
}

/// A right-click on `row`, where control `favorite` is drawn, offers to pin it
/// to Favorites or unpin it; nothing outside [`offer_pins`] and [`take_pin`],
/// so a control drawn in Favorites offers nothing.
pub(super) fn offer(ui: &mut egui::Ui, row: Rect, favorite: Favorite) {
    let Some(pinned) = ui
        .ctx()
        .data(|d| d.get_temp::<Pins>(pins_id()))
        .map(|pins| pins.pinned.contains(&favorite))
    else {
        return;
    };
    row_context_menu(ui, row, ("pin", favorite), |ui| {
        menu_width(ui, 220.);
        let name = label(favorite);
        let item = if pinned {
            format!("Remove {name} from Favorites")
        } else {
            format!("Add {name} to Favorites")
        };
        if menu_item(ui, &item, "", true, false) {
            ui.ctx().data_mut(|d| {
                d.get_temp_mut_or_default::<Pins>(pins_id()).chosen = Some(favorite);
            });
            ui.close();
        }
    });
}

/// What the Favorites tab draws its controls with this frame.
pub(super) struct Shown<'a> {
    pub metadata: Option<&'a Metadata>,
    /// What a Targeted Adjustment drag is moving.
    pub targeted: Option<TargetWeights>,
    pub saved_curves: &'a [SavedCurve],
    pub palette: &'a theme::Palette,
}

/// A choice in a pinned control's menu.
enum Choice {
    /// Move it before this one, or to the end.
    MoveBefore(Option<Favorite>),
    Remove,
    Customize,
}

/// Draws the Favorites tab in Edit's place: the pinned controls in order, each
/// with a menu to move or unpin it, then Customize; `histogram` is the Tone
/// Curve's, asked for only if its curves are pinned.
pub(super) fn show(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    shown: &Shown<'_>,
    histogram: impl FnOnce() -> [[u32; 256]; 3],
) -> Vec<panels::Action> {
    let mut actions = Vec::new();
    let pinned: Vec<Favorite> = view
        .favorites
        .pinned()
        .into_iter()
        .filter(|f| home(*f).is_some())
        .collect();
    let mut histogram = Some(histogram);
    let mut chosen = None;
    let margin = egui::Margin::symmetric(inset::ADJUSTMENT_CONTENT as i8, space::S as i8);
    egui::Frame::new().inner_margin(margin).show(ui, |ui| {
        if pinned.is_empty() {
            ui.add_space(space::L);
            note(ui, "Right-click a control in Edit or Crop to pin it here.");
            ui.add_space(space::M);
            if primary_button(ui, "Customize").clicked() {
                view.favorites.customizing = true;
            }
            return;
        }
        let mut last_panel = None;
        for (i, &favorite) in pinned.iter().enumerate() {
            let Some(section) = home(favorite) else {
                continue;
            };
            // Once above each run of controls from a switched-off panel.
            if section.panel != last_panel
                && let Some(panel) = section.panel
                && r.panels.state(panel) == PanelState::Off
            {
                note(
                    ui,
                    &format!("{} is off: a change turns it on.", section.title),
                );
            }
            last_panel = section.panel;
            let why = unavailable(favorite, r, shown.metadata);
            if let Some(why) = why {
                note(ui, why);
            }
            let row = ui
                .push_id(favorite.key(), |ui| {
                    ui.add_enabled_ui(why.is_none(), |ui| {
                        draw(
                            ui,
                            step,
                            r,
                            view,
                            shown,
                            &mut histogram,
                            favorite,
                            &mut actions,
                        )
                    })
                    .inner
                })
                .inner;
            row_context_menu(ui, row, ("favorite", favorite), |ui| {
                menu_width(ui, 190.);
                if menu_item(ui, "Move Up", "", i > 0, false) {
                    chosen = Some((favorite, Choice::MoveBefore(Some(pinned[i - 1]))));
                }
                if menu_item(ui, "Move Down", "", i + 1 < pinned.len(), false) {
                    let after_next = pinned.get(i + 2).copied();
                    chosen = Some((favorite, Choice::MoveBefore(after_next)));
                }
                menu_separator(ui);
                if menu_item(ui, "Remove from Favorites", "", true, false) {
                    chosen = Some((favorite, Choice::Remove));
                }
                if menu_item(ui, "Customize…", "", true, false) {
                    chosen = Some((favorite, Choice::Customize));
                }
            });
        }
        ui.add_space(space::L);
        let row = Vec2::new(ui.available_width(), size::CONTROL);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(row, layout, |ui| {
            if ui
                .button("Customize")
                .on_hover_text("Pin, unpin and order the controls here")
                .clicked()
            {
                view.favorites.customizing = true;
            }
        });
    });
    match chosen {
        Some((favorite, Choice::MoveBefore(before))) => {
            view.favorites.move_before(favorite, before);
        }
        Some((favorite, Choice::Remove)) => view.favorites.toggle(favorite),
        Some((_, Choice::Customize)) => view.favorites.customizing = true,
        None => {}
    }
    actions
}

/// Draws pinned `favorite` with its panel's own code; returns the part of it a
/// right-click opens its menu on. Its History steps are named by its
/// [`label`], as no panel's heading names them here.
#[expect(clippy::too_many_arguments)]
fn draw(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    shown: &Shown<'_>,
    histogram: &mut Option<impl FnOnce() -> [[u32; 256]; 3]>,
    favorite: Favorite,
    actions: &mut Vec<panels::Action>,
) -> Rect {
    // A context Edit or a mask left would name its steps wrongly.
    set_edit_context(ui, "");
    let name = label(favorite);
    let named = Some(name.as_str());
    let (photo, targeted) = (shown.metadata, shown.targeted);
    let id = match favorite {
        Favorite::Setting(id) => id,
        Favorite::Hsl { band, channel } => {
            let row = ui.scope(|ui| {
                mixer::hsl_slider(ui, step, r, band, channel, &name, targeted, shown.palette)
            });
            return row.response.rect;
        }
        Favorite::Gray(band) => {
            let row = ui
                .scope(|ui| mixer::gray_slider(ui, step, r, band, &name, targeted, shown.palette));
            return row.response.rect;
        }
        // The heading, not the curve: a right-click on a point removes it.
        Favorite::ToneCurve => {
            let heading = subheading(ui, &name);
            if let Some(histogram) = histogram.take() {
                actions.extend(tone_curve::curves(
                    ui,
                    step,
                    r,
                    view,
                    histogram,
                    targeted,
                    shown.saved_curves,
                ));
            }
            return heading;
        }
        Favorite::Orientation => {
            let before = (r.rotation, r.flip_x, r.flip_y);
            let row = orientation_row(ui, r);
            // Named for what it is: History would call a turn or flip a Crop.
            if (r.rotation, r.flip_x, r.flip_y) != before {
                step.name(name, String::new());
            }
            return row;
        }
        Favorite::ProfileAmount => {
            let row = ui.scope(|ui| basic::profile_amount(ui, step, r, &name));
            return row.response.rect;
        }
        // Named as in its panel, under Defringe's heading: its hue range's
        // upper end has no name of its own.
        Favorite::Defringe(color) => {
            set_edit_context(ui, "Defringe");
            return defringe(ui, step, &mut r.effects, color);
        }
    };
    ui.scope(|ui| {
        if basic::ORDER.contains(&id) {
            actions.extend(basic::slider(ui, step, r, view, photo, id, named));
        } else if id == ParameterId::Straighten {
            setting_control(ui, step, r, id, 0., None, named);
        } else if tone_curve::REGIONS.contains(&id) {
            tone_curve::region_slider(ui, step, r, id, targeted, named);
        } else if id == ParameterId::CurveSaturation {
            tone_curve::refine_saturation(ui, step, r, true, named);
        } else if detail::SLIDERS.contains(&id) {
            detail::slider(ui, step, r, view, id, named);
        } else if lens_corrections::SLIDERS.contains(&id) {
            lens_corrections::slider(ui, step, r, photo, id, named);
        } else if transform::SLIDERS.contains(&id) {
            transform::slider(ui, step, r, photo, id, named);
        } else if effects::SLIDERS.contains(&id) {
            effects::slider(ui, step, r, photo, id, named);
        } else {
            calibration::slider(ui, step, r, id, named);
        }
    })
    .response
    .rect
}

/// A muted line of text, wrapped to the panel, nearer the control below it,
/// which it is about, than the one above.
fn note(ui: &mut egui::Ui, text: &str) {
    let palette = theme::palette(ui.ctx());
    ui.add_space(space::M);
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .size(text::SMALL)
                .color(palette.tone(Tone::MUTED)),
        )
        .wrap(),
    );
}

impl Editor {
    /// Favorites' Customize view in the adjustments' place: the filter and
    /// Done above, then the pinned controls to drag into order or unpin, then
    /// every control by panel to pin or unpin, which scroll under them.
    pub(in crate::app) fn customize_favorites(&mut self, ui: &mut egui::Ui) {
        let favorites = &mut self.view.favorites;
        let margin = egui::Margin::symmetric(inset::ADJUSTMENT_CONTENT as i8, space::S as i8);
        egui::Frame::new().inner_margin(margin).show(ui, |ui| {
            ui.horizontal(|ui| {
                let done = 84.;
                ui.allocate_ui(
                    Vec2::new(ui.available_width() - done - space::S, size::FIELD),
                    |ui| search_field(ui, &mut favorites.filter, "Filter controls"),
                );
                if primary_button(ui, "Done").clicked() {
                    favorites.customizing = false;
                    favorites.filter.clear();
                    favorites.dragged = None;
                }
            });
        });
        egui::ScrollArea::vertical()
            .id_salt("customize-favorites")
            .show(ui, |ui| {
                egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                    ui.spacing_mut().button_padding = button::COMPACT;
                    let query = favorites.filter.trim().to_lowercase();
                    if query.is_empty() {
                        order(ui, favorites);
                    }
                    choose(ui, favorites, &query);
                });
            });
        self.save_favorites();
    }
}

/// The pinned controls, a row each: drag a row to move it, × to unpin it.
fn order(ui: &mut egui::Ui, favorites: &mut Favorites) {
    let pinned: Vec<Favorite> = favorites
        .pinned()
        .into_iter()
        .filter(|f| home(*f).is_some())
        .collect();
    if pinned.is_empty() {
        favorites.dragged = None;
        return;
    }
    let palette = theme::palette(ui.ctx());
    heading(ui, "Pinned");
    let mut rows = Vec::with_capacity(pinned.len());
    let mut removed = None;
    for &favorite in &pinned {
        let (row, response) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), size::MENU),
            Sense::click_and_drag(),
        );
        let dragged = favorites.dragged == Some(favorite);
        if dragged || response.hovered() {
            ui.painter()
                .rect_filled(row, radius::CONTROL, palette.tone(Tone::CARD));
        }
        paint_drag_grip(
            ui.painter(),
            row.left_center() + Vec2::new(space::M, 0.),
            palette.tone(Tone::FAINT),
        );
        ui.painter().text(
            row.left_center() + Vec2::new(space::XXL, 0.),
            egui::Align2::LEFT_CENTER,
            label(favorite),
            egui::FontId::proportional(text::LABEL),
            palette.tone(if dragged { Tone::MUTED } else { Tone::TEXT }),
        );
        let unpin = Rect::from_center_size(
            row.right_center() - Vec2::new(size::CONTROL / 2., 0.),
            Vec2::splat(size::CONTROL),
        );
        if ui
            .put(unpin, egui::Button::new("×").frame(false))
            .on_hover_text(format!("Unpin {}", label(favorite)))
            .clicked()
        {
            removed = Some(favorite);
        }
        if response.drag_started() {
            favorites.dragged = Some(favorite);
        }
        rows.push(row);
    }
    if let Some(dragged) = favorites.dragged
        && let Some(y) = ui.input(|i| i.pointer.interact_pos()).map(|p| p.y)
    {
        // Dropped before the first row whose middle is below the pointer.
        let slot = rows
            .iter()
            .position(|row| y < row.center().y)
            .unwrap_or(rows.len());
        let line = rows
            .get(slot)
            .map_or(rows[rows.len() - 1].bottom(), Rect::top);
        ui.painter().hline(
            rows[0].x_range(),
            line,
            egui::Stroke::new(2., palette.tone(Tone::STRONG)),
        );
        if !ui.input(|i| i.pointer.primary_down()) {
            favorites.move_before(dragged, pinned.get(slot).copied());
            favorites.dragged = None;
        }
    } else if !ui.input(|i| i.pointer.primary_down()) {
        favorites.dragged = None;
    }
    if let Some(favorite) = removed {
        favorites.toggle(favorite);
        favorites.dragged = None;
    }
    ui.add_space(space::L);
}

/// Every pinnable control by panel, those matching `query` (lowercase) if it
/// isn't empty, each with a box that pins or unpins it.
fn choose(ui: &mut egui::Ui, favorites: &mut Favorites, query: &str) {
    let mut any = false;
    for section in catalog() {
        let matching: Vec<(Favorite, String)> = section
            .favorites
            .iter()
            .map(|f| (*f, label(*f)))
            .filter(|(_, name)| {
                query.is_empty()
                    || name.to_lowercase().contains(query)
                    || section.title.to_lowercase().contains(query)
            })
            .collect();
        if matching.is_empty() {
            continue;
        }
        any = true;
        heading(ui, section.title);
        for (favorite, name) in matching {
            let mut pinned = favorites.contains(favorite);
            if ui.checkbox(&mut pinned, name).changed() {
                favorites.toggle(favorite);
            }
        }
        ui.add_space(space::M);
    }
    if !any {
        note(ui, "No control matches the filter.");
    }
}

/// A group's heading in Customize.
fn heading(ui: &mut egui::Ui, title: &str) {
    let palette = theme::palette(ui.ctx());
    ui.add_space(space::S);
    ui.label(
        egui::RichText::new(title)
            .size(text::SMALL)
            .strong()
            .color(palette.tone(Tone::MUTED)),
    );
    ui.add_space(space::XXS);
}

#[cfg(test)]
#[path = "favorites_tests.rs"]
mod tests;
