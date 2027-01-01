//! A mask's White Balance row: whether its Temp and Tint are relative to the photo's or
//! name a light of their own in kelvin, and the eyedropper that picks that light from
//! something neutral in the photo while Masking stays open.
use crate::app::Editor;
use crate::app::develop::state::Tool;
use crate::app::develop::step_name::StepName;
use crate::app::ui::design::{Tone, radius, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::{theme, widgets};
use crate::camera_data::Metadata;
use crate::model::masks::{MaskGroup, MaskId, MaskWhiteBalance};
use crate::model::params::ParameterId;
use crate::model::recipe::Recipe;
use eframe::egui::{self, Align2, Pos2, Rect, Sense, Vec2};

/// What the photo's masks can do with a light of their own, and the photo's white
/// balance, which relative Temp and Tint move.
#[derive(Clone, Copy)]
pub(super) struct PhotoLight {
    temperature: f32,
    tint: f32,
    /// The photo renders a mask's light: it is a RAW file in color.
    renders: bool,
    /// Kelvin means the light's temperature here, so the choice is offered. A fitted
    /// matrix base reads As Shot as D65 whatever the light is.
    calibrated: bool,
}
impl PhotoLight {
    pub(super) fn of(recipe: &Recipe, metadata: Option<&Metadata>) -> Self {
        let renders = metadata.is_some_and(|m| !m.is_rendered() && !m.monochrome);
        let uncalibrated = recipe
            .profile
            .as_ref()
            .is_some_and(|p| crate::camera_profiles::fitted::is_uncalibrated_base(p));
        Self {
            temperature: recipe.temperature,
            tint: recipe.tint,
            renders,
            calibrated: renders && !uncalibrated,
        }
    }
    /// Whether `mask` shows the row. A mask that already has a light, as one pasted from
    /// another photo, always does, so it can be made relative again.
    fn shows_row(self, mask: &MaskGroup) -> bool {
        self.calibrated || mask.adjust.white_balance.is_some()
    }
}

/// What screen readers call the Relative or Kelvin choice.
const NAME: &str = "Mask white balance";
/// The row's height, little more than a slider's label line.
const ROW: f32 = 18.;
/// The eyedropper's and the choice's chevron's size.
const ICON: f32 = 14.;
const CHEVRON: f32 = 10.;

/// Draws the row above a mask's Temp and Tint; returns whether its eyedropper was
/// clicked. `picking` lights the eyedropper.
pub(super) fn row(
    ui: &mut egui::Ui,
    step: &mut StepName,
    mask: &mut MaskGroup,
    mask_name: &str,
    photo: PhotoLight,
    picking: bool,
) -> bool {
    if !photo.shows_row(mask) {
        return false;
    }
    let kelvin = mask.adjust.white_balance.is_some();
    let palette = theme::palette(ui.ctx());
    let font = egui::FontId::proportional(text::SMALL);
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW), Sense::hover());
    ui.painter().text(
        row.left_center(),
        Align2::LEFT_CENTER,
        "White Balance",
        font.clone(),
        palette.tone(Tone::SOFT),
    );
    // No box round either control: the row is as quiet as the sliders under it, its
    // choice where their values are.
    let tone = |response: &egui::Response, on: bool| {
        palette.tone(if on || response.hovered() || response.has_focus() {
            Tone::STRONG
        } else {
            Tone::SECONDARY
        })
    };

    let pick_rect =
        Rect::from_min_max(Pos2::new(row.right() - ICON - space::S, row.top()), row.max);
    let sense = if photo.renders {
        Sense::click()
    } else {
        Sense::hover()
    };
    let pick = ui.interact(pick_rect, ui.id().with("mask-light-pick"), sense);
    let pick = widgets::named(pick, "Mask white balance selector")
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Click a neutral area of the photo to set this mask's white balance");
    let pick_tint = if !photo.renders {
        palette.tone(Tone::DISABLED)
    } else {
        tone(&pick, picking)
    };
    let icon_at = Pos2::new(row.right() - ICON / 2., row.center().y);
    if picking {
        let lit = Rect::from_center_size(icon_at, Vec2::splat(ROW + space::XXS));
        ui.painter()
            .rect_filled(lit, radius::CONTROL, palette.tone(Tone::PRESSED));
    }
    icons::paint_at(ui.painter(), Icon::Eyedropper, icon_at, ICON, pick_tint);

    let shown = if kelvin { "Kelvin" } else { "Relative" };
    let width = ui
        .painter()
        .layout_no_wrap(shown.into(), font.clone(), egui::Color32::PLACEHOLDER)
        .size()
        .x;
    let choice_rect = Rect::from_min_max(
        Pos2::new(
            pick_rect.left() - width - CHEVRON - 2. * space::S,
            row.top(),
        ),
        Pos2::new(pick_rect.left(), row.bottom()),
    );
    let choice = ui
        .interact(
            choice_rect,
            ui.id().with("mask-white-balance"),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(
            "Relative: Temp and Tint shift the photo's white balance.\n\
             Kelvin: the mask has a white balance of its own, whatever the photo's is.",
        );
    choice.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, NAME);
        info.current_text_value = Some(shown.into());
        info
    });
    let menu_open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&choice));
    let choice_tint = tone(&choice, menu_open);
    let text_right = choice_rect.right() - space::S - CHEVRON;
    ui.painter().text(
        Pos2::new(text_right, row.center().y),
        Align2::RIGHT_CENTER,
        shown,
        font,
        choice_tint,
    );
    icons::paint_at(
        ui.painter(),
        Icon::ChevronDown,
        Pos2::new(
            choice_rect.right() - space::S - CHEVRON / 2. + 1.,
            row.center().y,
        ),
        CHEVRON,
        choice_tint,
    );
    egui::Popup::menu(&choice).show(|ui| {
        widgets::menu_width(ui, 120.);
        if widgets::menu_item(ui, "Relative", "", true, !kelvin) && kelvin {
            if photo.renders {
                mask.use_relative(photo.temperature, photo.tint);
            } else {
                // The light shows nothing here, so neither may this.
                mask.adjust.white_balance = None;
            }
            step.name(format!("{mask_name}: White Balance"), "Relative".into());
        }
        if widgets::menu_item(ui, "Kelvin", "", photo.renders, kelvin) && !kelvin {
            mask.use_kelvin(photo.temperature, photo.tint);
            step.name(format!("{mask_name}: White Balance"), "Kelvin".into());
        }
    });
    if !photo.renders && mask.adjust.white_balance.is_some() {
        super::mask_tool::note(ui, "Kelvin works on color RAW photos only.");
    }
    pick.clicked()
}

/// The Temp (`id` Temperature) or Tint slider of a mask's `light`, in the photo's units.
/// A double-click on its label gives it the photo's own value, which changes nothing.
pub(super) fn light_slider(
    ui: &mut egui::Ui,
    step: &mut StepName,
    id: ParameterId,
    light: &mut MaskWhiteBalance,
    photo: PhotoLight,
    selected: bool,
) {
    let (value, default) = match id {
        ParameterId::Temperature => (&mut light.temperature, photo.temperature),
        _ => (&mut light.tint, photo.tint),
    };
    ui.add_enabled_ui(photo.renders, |ui| {
        widgets::keyed_setting_slider(ui, step, id, value, default, selected, false);
    });
}

impl Editor {
    /// The mask whose light the eyedropper is out for.
    pub(in crate::app) fn light_pick_mask(&self) -> Option<usize> {
        let id = self
            .view
            .masking
            .light_pick()
            .filter(|_| self.view.is(Tool::Mask))?;
        self.core.document.edit.mask_index(id)
    }
    /// Takes up the eyedropper for `mask`'s light, or puts it away.
    pub(super) fn toggle_light_pick(&mut self, mask: MaskId) {
        let pick = (self.view.masking.light_pick() != Some(mask)).then_some(mask);
        self.view.masking.drop_waiting(&self.context);
        self.view.masking.end_drag();
        self.view.masking.set_light_pick(pick);
    }
    /// Gives the mask the eyedropper is out for the light that makes the photo neutral at
    /// (`u`, `v`) of the rendered frame, and puts the eyedropper away. Masking stays open.
    pub(in crate::app) fn pick_mask_light(&mut self, u: f32, v: f32) {
        let mask = self.light_pick_mask();
        self.view.masking.set_light_pick(None);
        let (Some(m), Some(im)) = (mask, self.core.document.full().cloned()) else {
            return;
        };
        let recipe = self.core.document.edit.recipe();
        let mut picked = recipe.clone();
        picked.pick_white_balance(
            crate::develop::neutral_pick(&im, recipe, u, v),
            &im.metadata,
        );
        let light = MaskWhiteBalance {
            temperature: picked.temperature,
            tint: picked.tint,
        };
        let name = crate::model::masks::display_name(&recipe.masks, m);
        let step = crate::app::history::Step::new(
            format!("{name}: White Balance"),
            format!(
                "{} K, {}",
                ParameterId::Temperature.text(light.temperature),
                ParameterId::Tint.text(light.tint)
            ),
        );
        self.change_edit(Some(step), |r| r.masks[m].set_light(light));
    }
}
