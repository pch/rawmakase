//! Develop's Favorites tab: a user-ordered list of pinned controls from Edit
//! and Crop, right-click pinning helpers for the source panels, and a
//! Customize view for bulk adding, removing and reordering.
use super::{ai_denoise, defringe_pair, lensfun, orientation_row, panels, straighten_controls};
use crate::app::develop::clipping;
use crate::app::develop::state::{AltView, FavoritesView, PhotoColorSource, ViewState};
use crate::app::develop::step_name::StepName;
use crate::app::ui::design::{Tone, button, inset, radius, size, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::{
    SliderEvent, context_menu_in_rect, labeled_setting_slider, menu_item, menu_separator,
    menu_width, primary_button,
};
use crate::camera_data::Metadata;
use crate::develop::sharpening::SharpeningPreview;
use crate::develop::targeted::TargetWeights;
use crate::model::operators::SharpeningSliders;
use crate::model::panels::{Panel, PanelState};
use crate::model::params::ParameterId;
use crate::model::recipe::Recipe;
use crate::presets::curves::SavedCurve;
use crate::session::{FavoriteControl, FavoriteItem};
use eframe::egui::{self, Rect, Sense, Vec2};

/// Static metadata for a pinnable control: its disambiguated label in
/// Favorites, the source section it belongs to (for Customize grouping and
/// search), and its parent `Panel` switch, if any.
#[derive(Clone, Copy, Debug)]
pub(in crate::app::develop::panels::inspector) struct ControlInfo {
    pub id: FavoriteControl,
    pub label: &'static str,
    pub section: &'static str,
    pub panel: Option<Panel>,
}

/// Every section shown in Customize mode, in Develop order.
const SECTIONS: &[&str] = &[
    "Basic",
    "Crop",
    "Tone Curve",
    "Color Mixer",
    "Color Grading",
    "Detail",
    "Lens Corrections",
    "Transform",
    "Effects",
    "Calibration",
    "Negative",
];

/// Every pinnable control, in catalog order.
pub(in crate::app::develop::panels::inspector) const CATALOG: &[ControlInfo] = &[
    // Basic
    info(
        FavoriteControl::Treatment,
        "Treatment (B&W / HDR)",
        "Basic",
        None,
    ),
    info(FavoriteControl::Profile, "Profile", "Basic", None),
    info(
        FavoriteControl::WhiteBalance,
        "White Balance",
        "Basic",
        None,
    ),
    info(FavoriteControl::Temp, "Temp", "Basic", None),
    info(FavoriteControl::Tint, "Tint", "Basic", None),
    info(FavoriteControl::AutoTone, "Auto Tone", "Basic", None),
    info(FavoriteControl::Exposure, "Exposure", "Basic", None),
    info(FavoriteControl::Contrast, "Contrast", "Basic", None),
    info(FavoriteControl::Highlights, "Highlights", "Basic", None),
    info(FavoriteControl::Shadows, "Shadows", "Basic", None),
    info(FavoriteControl::Whites, "Whites", "Basic", None),
    info(FavoriteControl::Blacks, "Blacks", "Basic", None),
    info(FavoriteControl::Texture, "Texture", "Basic", None),
    info(FavoriteControl::Clarity, "Clarity", "Basic", None),
    info(FavoriteControl::Dehaze, "Dehaze", "Basic", None),
    info(FavoriteControl::Vibrance, "Vibrance", "Basic", None),
    info(FavoriteControl::Saturation, "Saturation", "Basic", None),
    // Crop
    info(FavoriteControl::Orientation, "Orientation", "Crop", None),
    info(FavoriteControl::Straighten, "Straighten", "Crop", None),
    // Tone Curve
    info(
        FavoriteControl::ToneCurve,
        "Tone Curve",
        "Tone Curve",
        Some(Panel::ToneCurve),
    ),
    info(
        FavoriteControl::ParametricHighlights,
        "Curve Highlights",
        "Tone Curve",
        Some(Panel::ToneCurve),
    ),
    info(
        FavoriteControl::ParametricLights,
        "Curve Lights",
        "Tone Curve",
        Some(Panel::ToneCurve),
    ),
    info(
        FavoriteControl::ParametricDarks,
        "Curve Darks",
        "Tone Curve",
        Some(Panel::ToneCurve),
    ),
    info(
        FavoriteControl::ParametricShadows,
        "Curve Shadows",
        "Tone Curve",
        Some(Panel::ToneCurve),
    ),
    info(
        FavoriteControl::CurveSaturation,
        "Refine Saturation",
        "Tone Curve",
        Some(Panel::ToneCurve),
    ),
    info(
        FavoriteControl::Levels,
        "Levels",
        "Tone Curve",
        Some(Panel::ToneCurve),
    ),
    // Color Mixer / Black & White Mix
    info(
        FavoriteControl::ColorMixer,
        "Color Mixer",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslHue,
        "HSL Hue",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslSaturation,
        "HSL Saturation",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslLuminance,
        "HSL Luminance",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::PointColor,
        "Point Color",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::BlackWhiteMix,
        "Black & White Mix",
        "Color Mixer",
        Some(Panel::BlackWhiteMix),
    ),
    info(
        FavoriteControl::HslRedHue,
        "Red Hue",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslOrangeHue,
        "Orange Hue",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslYellowHue,
        "Yellow Hue",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslGreenHue,
        "Green Hue",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslAquaHue,
        "Aqua Hue",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslBlueHue,
        "Blue Hue",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslPurpleHue,
        "Purple Hue",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslMagentaHue,
        "Magenta Hue",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslRedSaturation,
        "Red Saturation",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslOrangeSaturation,
        "Orange Saturation",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslYellowSaturation,
        "Yellow Saturation",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslGreenSaturation,
        "Green Saturation",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslAquaSaturation,
        "Aqua Saturation",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslBlueSaturation,
        "Blue Saturation",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslPurpleSaturation,
        "Purple Saturation",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslMagentaSaturation,
        "Magenta Saturation",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslRedLuminance,
        "Red Luminance",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslOrangeLuminance,
        "Orange Luminance",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslYellowLuminance,
        "Yellow Luminance",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslGreenLuminance,
        "Green Luminance",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslAquaLuminance,
        "Aqua Luminance",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslBlueLuminance,
        "Blue Luminance",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslPurpleLuminance,
        "Purple Luminance",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::HslMagentaLuminance,
        "Magenta Luminance",
        "Color Mixer",
        Some(Panel::ColorMixer),
    ),
    info(
        FavoriteControl::BwRed,
        "B&W Red",
        "Color Mixer",
        Some(Panel::BlackWhiteMix),
    ),
    info(
        FavoriteControl::BwOrange,
        "B&W Orange",
        "Color Mixer",
        Some(Panel::BlackWhiteMix),
    ),
    info(
        FavoriteControl::BwYellow,
        "B&W Yellow",
        "Color Mixer",
        Some(Panel::BlackWhiteMix),
    ),
    info(
        FavoriteControl::BwGreen,
        "B&W Green",
        "Color Mixer",
        Some(Panel::BlackWhiteMix),
    ),
    info(
        FavoriteControl::BwAqua,
        "B&W Aqua",
        "Color Mixer",
        Some(Panel::BlackWhiteMix),
    ),
    info(
        FavoriteControl::BwBlue,
        "B&W Blue",
        "Color Mixer",
        Some(Panel::BlackWhiteMix),
    ),
    info(
        FavoriteControl::BwPurple,
        "B&W Purple",
        "Color Mixer",
        Some(Panel::BlackWhiteMix),
    ),
    info(
        FavoriteControl::BwMagenta,
        "B&W Magenta",
        "Color Mixer",
        Some(Panel::BlackWhiteMix),
    ),
    // Color Grading
    info(
        FavoriteControl::ColorGrading,
        "Color Grading",
        "Color Grading",
        Some(Panel::ColorGrading),
    ),
    info(
        FavoriteControl::GradingBlending,
        "Grading Blending",
        "Color Grading",
        Some(Panel::ColorGrading),
    ),
    info(
        FavoriteControl::GradingBalance,
        "Grading Balance",
        "Color Grading",
        Some(Panel::ColorGrading),
    ),
    // Detail
    info(
        FavoriteControl::SharpeningAmount,
        "Sharpening Amount",
        "Detail",
        Some(Panel::Detail),
    ),
    info(
        FavoriteControl::SharpeningRadius,
        "Sharpening Radius",
        "Detail",
        Some(Panel::Detail),
    ),
    info(
        FavoriteControl::SharpeningDetail,
        "Sharpening Detail",
        "Detail",
        Some(Panel::Detail),
    ),
    info(
        FavoriteControl::SharpeningMasking,
        "Sharpening Masking",
        "Detail",
        Some(Panel::Detail),
    ),
    info(
        FavoriteControl::LuminanceNoise,
        "Luminance NR",
        "Detail",
        Some(Panel::Detail),
    ),
    info(
        FavoriteControl::LuminanceDetail,
        "Luminance Detail",
        "Detail",
        Some(Panel::Detail),
    ),
    info(
        FavoriteControl::LuminanceContrast,
        "Luminance Contrast",
        "Detail",
        Some(Panel::Detail),
    ),
    info(
        FavoriteControl::ColorNoise,
        "Color NR",
        "Detail",
        Some(Panel::Detail),
    ),
    info(
        FavoriteControl::ColorNoiseDetail,
        "Color Detail",
        "Detail",
        Some(Panel::Detail),
    ),
    info(
        FavoriteControl::ColorNoiseSmoothness,
        "Color Smoothness",
        "Detail",
        Some(Panel::Detail),
    ),
    info(
        FavoriteControl::AiDenoise,
        "AI Denoise",
        "Detail",
        Some(Panel::Detail),
    ),
    // Lens Corrections
    info(
        FavoriteControl::LensProfile,
        "Lens Profile Corrections",
        "Lens Corrections",
        Some(Panel::LensCorrections),
    ),
    info(
        FavoriteControl::RemoveChromaticAberration,
        "Remove Chromatic Aberration",
        "Lens Corrections",
        Some(Panel::LensCorrections),
    ),
    info(
        FavoriteControl::ManualDistortion,
        "Manual Distortion",
        "Lens Corrections",
        Some(Panel::LensCorrections),
    ),
    info(
        FavoriteControl::DefringePurple,
        "Defringe Purple",
        "Lens Corrections",
        Some(Panel::LensCorrections),
    ),
    info(
        FavoriteControl::DefringeGreen,
        "Defringe Green",
        "Lens Corrections",
        Some(Panel::LensCorrections),
    ),
    info(
        FavoriteControl::LensVignetteAmount,
        "Lens Vignetting",
        "Lens Corrections",
        Some(Panel::LensCorrections),
    ),
    info(
        FavoriteControl::LensVignetteMidpoint,
        "Lens Vignette Midpoint",
        "Lens Corrections",
        Some(Panel::LensCorrections),
    ),
    // Transform
    info(
        FavoriteControl::Upright,
        "Upright",
        "Transform",
        Some(Panel::Transform),
    ),
    info(
        FavoriteControl::TransformVertical,
        "Vertical",
        "Transform",
        Some(Panel::Transform),
    ),
    info(
        FavoriteControl::TransformHorizontal,
        "Horizontal",
        "Transform",
        Some(Panel::Transform),
    ),
    info(
        FavoriteControl::TransformRotate,
        "Transform Rotate",
        "Transform",
        Some(Panel::Transform),
    ),
    info(
        FavoriteControl::TransformAspect,
        "Transform Aspect",
        "Transform",
        Some(Panel::Transform),
    ),
    info(
        FavoriteControl::TransformScale,
        "Scale",
        "Transform",
        Some(Panel::Transform),
    ),
    info(
        FavoriteControl::TransformOffsetX,
        "X Offset",
        "Transform",
        Some(Panel::Transform),
    ),
    info(
        FavoriteControl::TransformOffsetY,
        "Y Offset",
        "Transform",
        Some(Panel::Transform),
    ),
    info(
        FavoriteControl::ConstrainCrop,
        "Constrain Crop",
        "Transform",
        Some(Panel::Transform),
    ),
    // Effects
    info(
        FavoriteControl::VignetteAmount,
        "Vignette Amount",
        "Effects",
        Some(Panel::Effects),
    ),
    info(
        FavoriteControl::VignetteMidpoint,
        "Vignette Midpoint",
        "Effects",
        Some(Panel::Effects),
    ),
    info(
        FavoriteControl::VignetteFeather,
        "Vignette Feather",
        "Effects",
        Some(Panel::Effects),
    ),
    info(
        FavoriteControl::GrainAmount,
        "Grain Amount",
        "Effects",
        Some(Panel::Effects),
    ),
    info(
        FavoriteControl::GrainSize,
        "Grain Size",
        "Effects",
        Some(Panel::Effects),
    ),
    info(
        FavoriteControl::GrainRoughness,
        "Grain Roughness",
        "Effects",
        Some(Panel::Effects),
    ),
    // Calibration
    info(
        FavoriteControl::ShadowTint,
        "Shadow Tint",
        "Calibration",
        Some(Panel::Calibration),
    ),
    info(
        FavoriteControl::RedPrimaryHue,
        "Red Primary Hue",
        "Calibration",
        Some(Panel::Calibration),
    ),
    info(
        FavoriteControl::RedPrimarySaturation,
        "Red Primary Saturation",
        "Calibration",
        Some(Panel::Calibration),
    ),
    info(
        FavoriteControl::GreenPrimaryHue,
        "Green Primary Hue",
        "Calibration",
        Some(Panel::Calibration),
    ),
    info(
        FavoriteControl::GreenPrimarySaturation,
        "Green Primary Saturation",
        "Calibration",
        Some(Panel::Calibration),
    ),
    info(
        FavoriteControl::BluePrimaryHue,
        "Blue Primary Hue",
        "Calibration",
        Some(Panel::Calibration),
    ),
    info(
        FavoriteControl::BluePrimarySaturation,
        "Blue Primary Saturation",
        "Calibration",
        Some(Panel::Calibration),
    ),
    // Negative
    info(
        FavoriteControl::NegativeFilm,
        "Negative Film",
        "Negative",
        None,
    ),
    info(
        FavoriteControl::NegativeFilmBase,
        "Negative Film Base",
        "Negative",
        None,
    ),
    info(
        FavoriteControl::NegativeLevels,
        "Negative Levels",
        "Negative",
        None,
    ),
];

const fn info(
    id: FavoriteControl,
    label: &'static str,
    section: &'static str,
    panel: Option<Panel>,
) -> ControlInfo {
    ControlInfo {
        id,
        label,
        section,
        panel,
    }
}

pub(in crate::app::develop::panels::inspector) fn control_info(
    control: FavoriteControl,
) -> &'static ControlInfo {
    CATALOG
        .iter()
        .find(|entry| entry.id == control)
        .expect("every FavoriteControl is listed in CATALOG")
}

/// Maps a Basic `ParameterId` to its logical `FavoriteControl`.
pub(in crate::app::develop::panels::inspector) fn basic_favorite(
    id: ParameterId,
) -> Option<FavoriteControl> {
    Some(match id {
        ParameterId::Temperature | ParameterId::IncrementalTemperature => FavoriteControl::Temp,
        ParameterId::Tint | ParameterId::IncrementalTint => FavoriteControl::Tint,
        ParameterId::Exposure => FavoriteControl::Exposure,
        ParameterId::Contrast => FavoriteControl::Contrast,
        ParameterId::Highlights => FavoriteControl::Highlights,
        ParameterId::Shadows => FavoriteControl::Shadows,
        ParameterId::Whites => FavoriteControl::Whites,
        ParameterId::Blacks => FavoriteControl::Blacks,
        ParameterId::Texture => FavoriteControl::Texture,
        ParameterId::Clarity => FavoriteControl::Clarity,
        ParameterId::Dehaze => FavoriteControl::Dehaze,
        ParameterId::Vibrance => FavoriteControl::Vibrance,
        ParameterId::Saturation => FavoriteControl::Saturation,
        _ => return None,
    })
}

/// Maps an HSL `(channel, band)` index to its individual `FavoriteControl`.
pub(in crate::app::develop::panels::inspector) fn hsl_band_favorite(
    channel: usize,
    band: usize,
) -> FavoriteControl {
    const TABLE: [[FavoriteControl; 8]; 3] = [
        [
            FavoriteControl::HslRedHue,
            FavoriteControl::HslOrangeHue,
            FavoriteControl::HslYellowHue,
            FavoriteControl::HslGreenHue,
            FavoriteControl::HslAquaHue,
            FavoriteControl::HslBlueHue,
            FavoriteControl::HslPurpleHue,
            FavoriteControl::HslMagentaHue,
        ],
        [
            FavoriteControl::HslRedSaturation,
            FavoriteControl::HslOrangeSaturation,
            FavoriteControl::HslYellowSaturation,
            FavoriteControl::HslGreenSaturation,
            FavoriteControl::HslAquaSaturation,
            FavoriteControl::HslBlueSaturation,
            FavoriteControl::HslPurpleSaturation,
            FavoriteControl::HslMagentaSaturation,
        ],
        [
            FavoriteControl::HslRedLuminance,
            FavoriteControl::HslOrangeLuminance,
            FavoriteControl::HslYellowLuminance,
            FavoriteControl::HslGreenLuminance,
            FavoriteControl::HslAquaLuminance,
            FavoriteControl::HslBlueLuminance,
            FavoriteControl::HslPurpleLuminance,
            FavoriteControl::HslMagentaLuminance,
        ],
    ];
    TABLE[channel][band]
}

/// Maps a Black & White Mix `band` index to its individual `FavoriteControl`.
pub(in crate::app::develop::panels::inspector) fn bw_band_favorite(band: usize) -> FavoriteControl {
    const TABLE: [FavoriteControl; 8] = [
        FavoriteControl::BwRed,
        FavoriteControl::BwOrange,
        FavoriteControl::BwYellow,
        FavoriteControl::BwGreen,
        FavoriteControl::BwAqua,
        FavoriteControl::BwBlue,
        FavoriteControl::BwPurple,
        FavoriteControl::BwMagenta,
    ];
    TABLE[band]
}

/// Attaches a right-click context menu ("Add to Favorites" / "Remove from
/// Favorites") to the area covered by `rect` in an Edit panel or tool drawer.
pub(in crate::app::develop::panels::inspector) fn favorite_menu(
    ui: &mut egui::Ui,
    rect: Rect,
    favorites: &mut FavoritesView,
    control: FavoriteControl,
) {
    let entry = control_info(control);
    let pinned = favorites.contains(control);
    context_menu_in_rect(ui, rect, ("fav-ctrl", control), |ui| {
        menu_width(ui, 210.);
        let text = if pinned {
            format!("Remove {} from Favorites", entry.label)
        } else {
            format!("Add {} to Favorites", entry.label)
        };
        if menu_item(ui, &text, "", true, pinned) {
            favorites.toggle(control);
            ui.close();
        }
    });
}

/// Attaches a right-click context menu to a subheading or group header so the
/// user can pin or unpin every control in that group at once.
pub(in crate::app::develop::panels::inspector) fn favorite_group_menu(
    ui: &mut egui::Ui,
    rect: Rect,
    favorites: &mut FavoritesView,
    group_name: &str,
    controls: &[FavoriteControl],
) {
    let all_pinned = controls.iter().all(|c| favorites.contains(*c));
    context_menu_in_rect(ui, rect, ("fav-group", group_name), |ui| {
        menu_width(ui, 220.);
        let label = if all_pinned {
            format!("Remove all in {group_name} from Favorites")
        } else {
            format!("Add all in {group_name} to Favorites")
        };
        if menu_item(ui, &label, "", true, all_pinned) {
            if all_pinned {
                for &c in controls {
                    favorites.remove(c);
                }
            } else {
                for &c in controls {
                    favorites.add(c);
                }
            }
            ui.close();
        }
    });
}

/// Everything the Favorites panel needs to render any favorited control with
/// the same state and side effects as its source panel.
pub(in crate::app::develop::panels::inspector) struct Context<'a> {
    pub metadata: Option<&'a Metadata>,
    pub basic_view: &'a panels::basic::View<'a>,
    pub negative_view: &'a panels::negative::View,
    pub lensfun_view: &'a lensfun::View,
    pub ai_view: &'a ai_denoise::View,
    pub photo: &'a PhotoColorSource<'a>,
    pub targeted: Option<TargetWeights>,
    pub saved_curves: &'a [SavedCurve],
    pub grading_document: u64,
    pub upright_ready: bool,
    pub straighten_analysing: bool,
    pub palette: &'a theme::Palette,
}

/// Draws the Favorites tab in place of Edit's 10 sections.
#[allow(clippy::too_many_arguments)]
pub(in crate::app::develop::panels::inspector) fn show_panel(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    ctx: &Context<'_>,
    mut curve_histogram: impl FnMut() -> [[u32; 256]; 3],
) -> Vec<panels::Action> {
    let mut actions = Vec::new();
    let palette = ctx.palette;

    let body_frame = egui::Frame::new().inner_margin(egui::Margin {
        left: inset::ADJUSTMENT_CONTENT as i8,
        right: inset::ADJUSTMENT_CONTENT as i8,
        top: space::XS as i8,
        bottom: space::L as i8,
    });

    if view.favorites.customizing {
        body_frame.show(ui, |ui| {
            show_customize(ui, &mut view.favorites, palette);
        });
        return actions;
    }

    if view.favorites.items.is_empty() {
        body_frame.show(ui, |ui| {
            show_empty(ui, &mut view.favorites, palette);
        });
        return actions;
    }

    // Snapshot the ordered list so right-click remove/reorder inside the loop
    // mutates `view.favorites` cleanly without borrow conflicts.
    let items: Vec<FavoriteItem> = view.favorites.items.clone();
    let count = items.len();
    let mut pending_move: Option<(usize, usize)> = None;
    let mut pending_remove: Option<FavoriteControl> = None;
    let mut open_customize = false;

    body_frame.show(ui, |ui| {
        ui.spacing_mut().item_spacing = Vec2::new(space::XS, space::S);
        ui.spacing_mut().button_padding = button::COMPACT;
        ui.spacing_mut().interact_size.y = size::ROW;

        for (index, item) in items.iter().enumerate() {
            let FavoriteItem::Control { id: control } = *item;
            let entry = control_info(control);
            if index > 0 && is_composite(control) {
                ui.add_space(space::S);
            }
            let panel_bypassed = entry
                .panel
                .is_some_and(|panel| panel_has_bypassed_edits(r, panel));

            let row = ui.push_id(("favorite-item", index, control), |ui| {
                if panel_bypassed {
                    let note = format!(
                        "{} is turned off — adjusting will turn it on",
                        entry.section
                    );
                    ui.label(
                        egui::RichText::new(format!("{} (off)", entry.section))
                            .size(text::MICRO)
                            .color(palette.tone(Tone::MUTED)),
                    )
                    .on_hover_text(note);
                }
                render_control(
                    ui,
                    step,
                    r,
                    view,
                    ctx,
                    control,
                    &mut curve_histogram,
                    &mut actions,
                );
            });

            // Right-click menu on each favorited item: Move Up / Move Down / Remove / Customize.
            context_menu_in_rect(
                ui,
                row.response.rect,
                ("fav-item-menu", index, control),
                |ui| {
                    menu_width(ui, 190.);
                    if menu_item(ui, "Move Up", "", index > 0, false) {
                        pending_move = Some((index, index - 1));
                        ui.close();
                    }
                    if menu_item(ui, "Move Down", "", index + 1 < count, false) {
                        pending_move = Some((index, index + 1));
                        ui.close();
                    }
                    menu_separator(ui);
                    if menu_item(ui, "Remove from Favorites", "", true, false) {
                        pending_remove = Some(control);
                        ui.close();
                    }
                    menu_separator(ui);
                    if menu_item(ui, "Customize…", "", true, false) {
                        open_customize = true;
                        ui.close();
                    }
                },
            );
        }

        ui.add_space(space::L);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new("Customize")
                                .size(text::SMALL)
                                .color(palette.tone(Tone::MUTED)),
                        )
                        .frame(false),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Add, remove or reorder your favorited controls")
                    .clicked()
                {
                    open_customize = true;
                }
            });
        });
    });

    if let Some((from, to)) = pending_move {
        view.favorites.move_item(from, to);
    }
    if let Some(control) = pending_remove {
        view.favorites.remove(control);
    }
    if open_customize {
        view.favorites.customizing = true;
    }

    actions
}

fn show_empty(ui: &mut egui::Ui, favorites: &mut FavoritesView, palette: &theme::Palette) {
    ui.add_space(space::L);
    ui.vertical_centered(|ui| {
        ui.add(
            egui::Label::new(
                egui::RichText::new("Right-click any control to pin it here.")
                    .size(text::SMALL)
                    .color(palette.tone(Tone::MUTED)),
            )
            .wrap(),
        );
        ui.add_space(space::M);
        if primary_button(ui, "Customize").clicked() {
            favorites.customizing = true;
        }
    });
}

fn show_customize(ui: &mut egui::Ui, favorites: &mut FavoritesView, palette: &theme::Palette) {
    // Single top row: search filter + Done button, always reachable without scrolling.
    ui.horizontal(|ui| {
        let done_w = 56.;
        let search_w = (ui.available_width() - done_w - space::S).max(0.);
        ui.allocate_ui(Vec2::new(search_w, size::CONTROL), |ui| {
            egui::Frame::new()
                .fill(palette.tone(Tone::WELL))
                .stroke(egui::Stroke::new(1., palette.tone(Tone::OUTLINE)))
                .corner_radius(radius::CONTROL)
                .inner_margin(egui::Margin::symmetric(space::S as i8, space::XXS as i8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (icon_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(14.), Sense::hover());
                        icons::paint_at(
                            ui.painter(),
                            Icon::Search,
                            icon_rect.center(),
                            13.,
                            palette.tone(Tone::MUTED),
                        );
                        ui.add(
                            egui::TextEdit::singleline(&mut favorites.search)
                                .frame(egui::Frame::NONE)
                                .hint_text("Filter controls…")
                                .desired_width(ui.available_width()),
                        );
                    });
                });
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_sized(
                    Vec2::new(done_w, size::CONTROL),
                    egui::Button::new(
                        egui::RichText::new("Done")
                            .size(text::SMALL)
                            .color(palette.on_accent_text(Tone::BRIGHT)),
                    )
                    .fill(palette.accent()),
                )
                .on_hover_text("Return to your favorited controls")
                .clicked()
            {
                favorites.customizing = false;
                favorites.search.clear();
                favorites.drag_from = None;
            }
        });
    });
    ui.add_space(space::M);

    // Pinned items: drag to reorder, × to remove (hidden while filtering so matches sit at top).
    let query = favorites.search.trim().to_ascii_lowercase();
    if query.is_empty() && !favorites.items.is_empty() {
        let count = favorites.items.len();
        if favorites.drag_from.is_some_and(|i| i >= count) {
            favorites.drag_from = None;
        }
        let dragging = favorites.drag_from;
        let mut row_rects: Vec<Rect> = Vec::with_capacity(count);
        let mut remove_control: Option<FavoriteControl> = None;

        for (i, item) in favorites.items.iter().enumerate() {
            let FavoriteItem::Control { id: control } = *item;
            let entry = control_info(control);
            let is_source = dragging == Some(i);
            let card = ui.push_id(("cust-order", i, control), |ui| {
                egui::Frame::new()
                    .fill(palette.tone(if is_source { Tone::WELL } else { Tone::CARD }))
                    .stroke(if is_source {
                        egui::Stroke::new(1., palette.tone(Tone::OUTLINE))
                    } else {
                        egui::Stroke::NONE
                    })
                    .corner_radius(radius::CONTROL)
                    .inner_margin(egui::Margin::symmetric(space::S as i8, space::XS as i8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let drag_width = (ui.available_width() - 24.).max(0.);
                            let (drag_rect, drag_resp) = ui.allocate_exact_size(
                                Vec2::new(drag_width, 20.),
                                Sense::click_and_drag(),
                            );
                            let drag_resp = drag_resp.on_hover_cursor(if dragging.is_some() {
                                egui::CursorIcon::Grabbing
                            } else {
                                egui::CursorIcon::Grab
                            });
                            if drag_resp.drag_started() {
                                favorites.drag_from = Some(i);
                            }
                            let grip_color = palette.tone(if drag_resp.hovered() || is_source {
                                Tone::SOFT
                            } else {
                                Tone::MUTED
                            });
                            paint_drag_grip(ui.painter(), drag_rect.left_center(), grip_color);
                            ui.painter().text(
                                drag_rect.left_center() + Vec2::new(14., 0.),
                                egui::Align2::LEFT_CENTER,
                                entry.label,
                                egui::FontId::proportional(text::SMALL),
                                palette.tone(if is_source { Tone::MUTED } else { Tone::TEXT }),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let rm = ui
                                        .add_sized(
                                            Vec2::splat(20.),
                                            egui::Button::new("×").frame(false),
                                        )
                                        .on_hover_text("Remove from Favorites");
                                    if rm.clicked() {
                                        remove_control = Some(control);
                                    }
                                },
                            );
                        });
                    })
                    .response
                    .rect
            });
            row_rects.push(card.inner);
            ui.add_space(space::XXS);
        }

        if let Some(from) = favorites.drag_from {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            let pointer_y = ui.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));
            if let Some(pos) = pointer_y {
                let target = drop_slot(&row_rects, pos.y);
                let line_y = if target == 0 {
                    row_rects[0].top() - space::XXS * 0.5
                } else if target >= count {
                    row_rects[count - 1].bottom() + space::XXS * 0.5
                } else {
                    (row_rects[target - 1].bottom() + row_rects[target].top()) * 0.5
                };
                let left = row_rects[0].left();
                let right = row_rects[0].right();
                ui.painter().rect_filled(
                    Rect::from_min_max(
                        egui::Pos2::new(left, line_y - 1.),
                        egui::Pos2::new(right, line_y + 1.),
                    ),
                    1.,
                    palette.accent(),
                );
                if let Some(FavoriteItem::Control { id }) = favorites.items.get(from) {
                    let entry = control_info(*id);
                    egui::Area::new(egui::Id::new("favorites-drag-ghost"))
                        .order(egui::Order::Tooltip)
                        .interactable(false)
                        .fixed_pos(pos + Vec2::new(10., -12.))
                        .show(ui.ctx(), |ui| {
                            egui::Frame::new()
                                .fill(palette.tone(Tone::RAISED))
                                .stroke(egui::Stroke::new(1., palette.accent()))
                                .corner_radius(radius::CONTROL)
                                .inner_margin(egui::Margin::symmetric(
                                    space::S as i8,
                                    space::XXS as i8,
                                ))
                                .show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new(entry.label)
                                            .size(text::SMALL)
                                            .color(palette.tone(Tone::BRIGHT)),
                                    );
                                });
                        });
                }
                if !ui.input(|i| i.pointer.primary_down()) {
                    let to = drop_target_index(from, target);
                    favorites.move_item(from, to);
                    favorites.drag_from = None;
                }
            } else if !ui.input(|i| i.pointer.primary_down()) {
                favorites.drag_from = None;
            }
        }

        if let Some(control) = remove_control {
            favorites.remove(control);
            favorites.drag_from = None;
        }

        ui.add_space(space::S);
        let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.), Sense::hover());
        ui.painter()
            .rect_filled(line, 0., palette.tone(Tone::OUTLINE));
        ui.add_space(space::XS);
    } else {
        favorites.drag_from = None;
    }

    let mut any_matched = false;
    for &section in SECTIONS {
        let matches: Vec<&ControlInfo> = CATALOG
            .iter()
            .filter(|entry| {
                entry.section == section
                    && (query.is_empty()
                        || entry.label.to_ascii_lowercase().contains(&query)
                        || entry.section.to_ascii_lowercase().contains(&query))
            })
            .collect();
        if matches.is_empty() {
            continue;
        }
        any_matched = true;
        ui.add_space(space::S);
        ui.label(
            egui::RichText::new(section)
                .size(text::SMALL)
                .strong()
                .color(palette.tone(Tone::MUTED)),
        );
        ui.add_space(space::XXS);
        for entry in matches {
            let mut checked = favorites.contains(entry.id);
            let before = checked;
            ui.checkbox(&mut checked, entry.label);
            if checked != before {
                favorites.toggle(entry.id);
            }
        }
    }
    if !any_matched {
        ui.label(
            egui::RichText::new("No matching controls.")
                .size(text::SMALL)
                .color(palette.tone(Tone::MUTED)),
        );
    }
}

/// Paints a 2×3 dot drag handle centered vertically at `left_center`.
fn paint_drag_grip(painter: &egui::Painter, left_center: egui::Pos2, color: egui::Color32) {
    for row in [-1.0_f32, 0.0, 1.0] {
        for col in [0.0_f32, 1.0] {
            let p = left_center + Vec2::new(2. + col * 4., row * 4.);
            painter.circle_filled(p, 1.1, color);
        }
    }
}

/// Returns the insertion boundary (`0..=row_rects.len()`) for a pointer at `y`.
fn drop_slot(row_rects: &[Rect], y: f32) -> usize {
    for (i, rect) in row_rects.iter().enumerate() {
        if y < rect.center().y {
            return i;
        }
    }
    row_rects.len()
}

/// Converts a drag source index and insertion slot into the destination index
/// passed to [`FavoritesView::move_item`].
fn drop_target_index(from: usize, slot: usize) -> usize {
    if slot > from { slot - 1 } else { slot }
}

fn is_composite(control: FavoriteControl) -> bool {
    matches!(
        control,
        FavoriteControl::ToneCurve
            | FavoriteControl::ColorMixer
            | FavoriteControl::ColorGrading
            | FavoriteControl::PointColor
            | FavoriteControl::BlackWhiteMix
            | FavoriteControl::HslHue
            | FavoriteControl::HslSaturation
            | FavoriteControl::HslLuminance
            | FavoriteControl::Upright
            | FavoriteControl::LensProfile
    )
}

/// Returns true when `panel` is switched off and actually bypassing non-default
/// edits in `r`.
fn panel_has_bypassed_edits(r: &Recipe, panel: Panel) -> bool {
    if r.panels.state(panel) != PanelState::Off {
        return false;
    }
    let mut turned_on = r.clone();
    turned_on.panels.set(panel, PanelState::On);
    turned_on.as_rendered() != r.as_rendered()
}

/// Renders one `FavoriteControl` using the exact same helpers and side effects
/// as its home panel.
#[allow(clippy::too_many_arguments)]
fn render_control(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    ctx: &Context<'_>,
    control: FavoriteControl,
    curve_histogram: &mut impl FnMut() -> [[u32; 256]; 3],
    actions: &mut Vec<panels::Action>,
) {
    let label = control_info(control).label;
    let photo = ctx.metadata;
    let rendered = photo.is_some_and(|m| m.is_rendered());

    match control {
        // Basic
        FavoriteControl::Treatment => {
            panels::basic::show_treatment(ui, r, view, ctx.basic_view, actions);
        }
        FavoriteControl::Profile => {
            panels::basic::show_profile(ui, step, r, ctx.basic_view, actions);
        }
        FavoriteControl::WhiteBalance => {
            panels::basic::show_white_balance_picker(
                ui,
                r,
                view,
                ctx.basic_view,
                ctx.palette,
                actions,
            );
        }
        FavoriteControl::Temp => {
            let (id, default) = if rendered {
                (ParameterId::IncrementalTemperature, 0.)
            } else {
                (ParameterId::Temperature, 6500.)
            };
            panels::basic::show_basic_slider(ui, step, r, view, id, default, photo, actions);
        }
        FavoriteControl::Tint => {
            let id = if rendered {
                ParameterId::IncrementalTint
            } else {
                ParameterId::Tint
            };
            panels::basic::show_basic_slider(ui, step, r, view, id, 0., photo, actions);
        }
        FavoriteControl::AutoTone => {
            panels::basic::show_auto_tone_row(ui, ctx.basic_view, actions);
        }
        FavoriteControl::Exposure => {
            show_basic_tone_slider(ui, step, r, view, ParameterId::Exposure, photo, actions);
        }
        FavoriteControl::Contrast => {
            show_basic_tone_slider(ui, step, r, view, ParameterId::Contrast, photo, actions);
        }
        FavoriteControl::Highlights => {
            show_basic_tone_slider(ui, step, r, view, ParameterId::Highlights, photo, actions);
        }
        FavoriteControl::Shadows => {
            show_basic_tone_slider(ui, step, r, view, ParameterId::Shadows, photo, actions);
        }
        FavoriteControl::Whites => {
            show_basic_tone_slider(ui, step, r, view, ParameterId::Whites, photo, actions);
        }
        FavoriteControl::Blacks => {
            show_basic_tone_slider(ui, step, r, view, ParameterId::Blacks, photo, actions);
        }
        FavoriteControl::Texture => {
            panels::basic::show_basic_slider(
                ui,
                step,
                r,
                view,
                ParameterId::Texture,
                0.,
                photo,
                actions,
            );
        }
        FavoriteControl::Clarity => {
            panels::basic::show_basic_slider(
                ui,
                step,
                r,
                view,
                ParameterId::Clarity,
                0.,
                photo,
                actions,
            );
        }
        FavoriteControl::Dehaze => {
            panels::basic::show_basic_slider(
                ui,
                step,
                r,
                view,
                ParameterId::Dehaze,
                0.,
                photo,
                actions,
            );
        }
        FavoriteControl::Vibrance => {
            panels::basic::show_basic_slider(
                ui,
                step,
                r,
                view,
                ParameterId::Vibrance,
                0.,
                photo,
                actions,
            );
        }
        FavoriteControl::Saturation => {
            panels::basic::show_basic_slider(
                ui,
                step,
                r,
                view,
                ParameterId::Saturation,
                0.,
                photo,
                actions,
            );
        }

        // Crop
        FavoriteControl::Orientation => {
            orientation_row(ui, r);
        }
        FavoriteControl::Straighten => {
            if straighten_controls(ui, step, r, view, ctx.straighten_analysing) {
                actions.push(panels::Action::AutoStraighten);
            }
        }

        // Tone Curve
        FavoriteControl::ToneCurve => {
            panels::tone_curve::show_curve(
                ui,
                step,
                r,
                view,
                curve_histogram,
                ctx.targeted,
                ctx.saved_curves,
                actions,
            );
        }
        FavoriteControl::ParametricHighlights => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::ParametricHighlights,
                label,
                ParameterId::ParametricHighlights.value_mut(r),
                0.,
            );
        }
        FavoriteControl::ParametricLights => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::ParametricLights,
                label,
                ParameterId::ParametricLights.value_mut(r),
                0.,
            );
        }
        FavoriteControl::ParametricDarks => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::ParametricDarks,
                label,
                ParameterId::ParametricDarks.value_mut(r),
                0.,
            );
        }
        FavoriteControl::ParametricShadows => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::ParametricShadows,
                label,
                ParameterId::ParametricShadows.value_mut(r),
                0.,
            );
        }
        FavoriteControl::CurveSaturation => {
            let mut shown = r.curve_saturation.min(1.);
            let before = shown;
            labeled_setting_slider(
                ui,
                step,
                ParameterId::CurveSaturation,
                label,
                &mut shown,
                1.,
            );
            if shown != before {
                r.curve_saturation = shown;
            }
        }
        FavoriteControl::Levels => {
            panels::tone_curve::show_levels(ui, step, r);
        }

        // Color Mixer / Black & White Mix
        FavoriteControl::ColorMixer => {
            panels::mixer::show_body(
                ui,
                step,
                r,
                view,
                ctx.photo,
                ctx.targeted,
                ctx.palette,
                actions,
            );
        }
        FavoriteControl::HslHue => {
            panels::mixer::show_hsl_channel(ui, step, r, 0, ctx.targeted, ctx.palette);
        }
        FavoriteControl::HslSaturation => {
            panels::mixer::show_hsl_channel(ui, step, r, 1, ctx.targeted, ctx.palette);
        }
        FavoriteControl::HslLuminance => {
            panels::mixer::show_hsl_channel(ui, step, r, 2, ctx.targeted, ctx.palette);
        }
        FavoriteControl::PointColor => {
            crate::app::develop::panels::point_color_panel::point_color_panel(
                ui,
                step,
                &mut r.point_colors,
                view,
            );
        }
        FavoriteControl::BlackWhiteMix => {
            panels::mixer::show_bw_mix(
                ui,
                step,
                r,
                view,
                ctx.photo,
                ctx.targeted,
                ctx.palette,
                actions,
            );
        }
        FavoriteControl::HslRedHue
        | FavoriteControl::HslOrangeHue
        | FavoriteControl::HslYellowHue
        | FavoriteControl::HslGreenHue
        | FavoriteControl::HslAquaHue
        | FavoriteControl::HslBlueHue
        | FavoriteControl::HslPurpleHue
        | FavoriteControl::HslMagentaHue => {
            let band = hsl_band_index(control);
            panels::mixer::show_hsl_band(ui, step, r, 0, band, label, ctx.targeted, ctx.palette);
        }
        FavoriteControl::HslRedSaturation
        | FavoriteControl::HslOrangeSaturation
        | FavoriteControl::HslYellowSaturation
        | FavoriteControl::HslGreenSaturation
        | FavoriteControl::HslAquaSaturation
        | FavoriteControl::HslBlueSaturation
        | FavoriteControl::HslPurpleSaturation
        | FavoriteControl::HslMagentaSaturation => {
            let band = hsl_band_index(control);
            panels::mixer::show_hsl_band(ui, step, r, 1, band, label, ctx.targeted, ctx.palette);
        }
        FavoriteControl::HslRedLuminance
        | FavoriteControl::HslOrangeLuminance
        | FavoriteControl::HslYellowLuminance
        | FavoriteControl::HslGreenLuminance
        | FavoriteControl::HslAquaLuminance
        | FavoriteControl::HslBlueLuminance
        | FavoriteControl::HslPurpleLuminance
        | FavoriteControl::HslMagentaLuminance => {
            let band = hsl_band_index(control);
            panels::mixer::show_hsl_band(ui, step, r, 2, band, label, ctx.targeted, ctx.palette);
        }
        FavoriteControl::BwRed
        | FavoriteControl::BwOrange
        | FavoriteControl::BwYellow
        | FavoriteControl::BwGreen
        | FavoriteControl::BwAqua
        | FavoriteControl::BwBlue
        | FavoriteControl::BwPurple
        | FavoriteControl::BwMagenta => {
            let band = bw_band_index(control);
            panels::mixer::show_bw_band(ui, step, r, band, label, ctx.targeted, ctx.palette);
        }

        // Color Grading
        FavoriteControl::ColorGrading => {
            ui.push_id(ctx.grading_document, |ui| {
                crate::app::develop::panels::color_grading::color_grading_ui(
                    ui,
                    step,
                    r,
                    &mut view.grading,
                );
            });
        }
        FavoriteControl::GradingBlending => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::GradingBlending,
                label,
                ParameterId::GradingBlending.value_mut(r),
                0.5,
            );
        }
        FavoriteControl::GradingBalance => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::GradingBalance,
                label,
                ParameterId::GradingBalance.value_mut(r),
                0.,
            );
        }

        // Detail
        FavoriteControl::SharpeningAmount => {
            let d = SharpeningSliders::defaults().amount;
            if labeled_setting_slider(
                ui,
                step,
                ParameterId::SharpeningAmount,
                label,
                ParameterId::SharpeningAmount.value_mut(r),
                d,
            ) == SliderEvent::AltHeld
            {
                view.alt_view = Some(AltView::Sharpening(SharpeningPreview::Amount));
            }
        }
        FavoriteControl::SharpeningRadius => {
            let d = SharpeningSliders::defaults().radius;
            if labeled_setting_slider(
                ui,
                step,
                ParameterId::SharpeningRadius,
                label,
                ParameterId::SharpeningRadius.value_mut(r),
                d,
            ) == SliderEvent::AltHeld
            {
                view.alt_view = Some(AltView::Sharpening(SharpeningPreview::Radius));
            }
        }
        FavoriteControl::SharpeningDetail => {
            let d = SharpeningSliders::defaults().detail;
            if labeled_setting_slider(
                ui,
                step,
                ParameterId::SharpeningDetail,
                label,
                ParameterId::SharpeningDetail.value_mut(r),
                d,
            ) == SliderEvent::AltHeld
            {
                view.alt_view = Some(AltView::Sharpening(SharpeningPreview::Detail));
            }
        }
        FavoriteControl::SharpeningMasking => {
            let d = SharpeningSliders::defaults().masking;
            if labeled_setting_slider(
                ui,
                step,
                ParameterId::SharpeningMasking,
                label,
                ParameterId::SharpeningMasking.value_mut(r),
                d,
            ) == SliderEvent::AltHeld
            {
                view.alt_view = Some(AltView::Sharpening(SharpeningPreview::Masking));
            }
        }
        FavoriteControl::LuminanceNoise => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::LuminanceNoise,
                label,
                ParameterId::LuminanceNoise.value_mut(r),
                0.,
            );
        }
        FavoriteControl::LuminanceDetail => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::LuminanceDetail,
                label,
                ParameterId::LuminanceDetail.value_mut(r),
                0.5,
            );
        }
        FavoriteControl::LuminanceContrast => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::LuminanceContrast,
                label,
                ParameterId::LuminanceContrast.value_mut(r),
                0.,
            );
        }
        FavoriteControl::ColorNoise => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::ColorNoise,
                label,
                ParameterId::ColorNoise.value_mut(r),
                0.25,
            );
        }
        FavoriteControl::ColorNoiseDetail => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::ColorNoiseDetail,
                label,
                ParameterId::ColorNoiseDetail.value_mut(r),
                0.5,
            );
        }
        FavoriteControl::ColorNoiseSmoothness => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::ColorNoiseSmoothness,
                label,
                ParameterId::ColorNoiseSmoothness.value_mut(r),
                0.5,
            );
        }
        FavoriteControl::AiDenoise => {
            ui.push_id("ai-denoise", |ui| {
                if let Some(action) = ai_denoise::controls(ui, step, r, ctx.ai_view) {
                    actions.push(panels::Action::AiDenoise(action));
                }
            });
        }

        // Lens Corrections
        FavoriteControl::LensProfile => {
            panels::lens_corrections::show_profile_block(
                ui,
                step,
                r,
                photo,
                ctx.lensfun_view,
                ctx.palette,
                actions,
            );
        }
        FavoriteControl::RemoveChromaticAberration => {
            super::checkbox_row(ui, |ui| {
                ui.checkbox(&mut r.lens_ca, "Remove Chromatic Aberration")
                    .on_hover_text("Remove red/cyan and blue/yellow fringes toward the edges of the frame, measured from the photo itself.");
            });
        }
        FavoriteControl::ManualDistortion => {
            crate::model::edit::change_setting(r, ParameterId::ManualDistortion, photo, |r| {
                labeled_setting_slider(
                    ui,
                    step,
                    ParameterId::ManualDistortion,
                    label,
                    ParameterId::ManualDistortion.value_mut(r),
                    0.,
                );
            });
        }
        FavoriteControl::DefringePurple => {
            defringe_pair(ui, step, &mut r.effects, 0);
        }
        FavoriteControl::DefringeGreen => {
            defringe_pair(ui, step, &mut r.effects, 1);
        }
        FavoriteControl::LensVignetteAmount => {
            crate::model::edit::change_setting(r, ParameterId::LensVignetteAmount, photo, |r| {
                labeled_setting_slider(
                    ui,
                    step,
                    ParameterId::LensVignetteAmount,
                    label,
                    ParameterId::LensVignetteAmount.value_mut(r),
                    0.,
                );
            });
        }
        FavoriteControl::LensVignetteMidpoint => {
            crate::model::edit::change_setting(r, ParameterId::LensVignetteMidpoint, photo, |r| {
                labeled_setting_slider(
                    ui,
                    step,
                    ParameterId::LensVignetteMidpoint,
                    label,
                    ParameterId::LensVignetteMidpoint.value_mut(r),
                    0.5,
                );
            });
        }

        // Transform
        FavoriteControl::Upright => {
            panels::transform::show_upright_block(
                ui,
                r,
                view,
                ctx.upright_ready,
                ctx.palette,
                actions,
            );
        }
        FavoriteControl::TransformVertical => {
            panels::transform::show_slider(
                ui,
                step,
                r,
                photo,
                ParameterId::TransformVertical,
                label,
            );
        }
        FavoriteControl::TransformHorizontal => {
            panels::transform::show_slider(
                ui,
                step,
                r,
                photo,
                ParameterId::TransformHorizontal,
                label,
            );
        }
        FavoriteControl::TransformRotate => {
            panels::transform::show_slider(ui, step, r, photo, ParameterId::TransformRotate, label);
        }
        FavoriteControl::TransformAspect => {
            panels::transform::show_slider(ui, step, r, photo, ParameterId::TransformAspect, label);
        }
        FavoriteControl::TransformScale => {
            panels::transform::show_slider(ui, step, r, photo, ParameterId::TransformScale, label);
        }
        FavoriteControl::TransformOffsetX => {
            panels::transform::show_slider(
                ui,
                step,
                r,
                photo,
                ParameterId::TransformOffsetX,
                label,
            );
        }
        FavoriteControl::TransformOffsetY => {
            panels::transform::show_slider(
                ui,
                step,
                r,
                photo,
                ParameterId::TransformOffsetY,
                label,
            );
        }
        FavoriteControl::ConstrainCrop => {
            super::checkbox_row(ui, |ui| {
                ui.checkbox(&mut r.constrain_crop, "Constrain Crop")
                    .on_hover_text("Shrink the crop, keeping its aspect, to leave out the white areas outside the photo");
            });
        }

        // Effects
        FavoriteControl::VignetteAmount => {
            crate::model::edit::change_setting(r, ParameterId::VignetteAmount, photo, |r| {
                labeled_setting_slider(
                    ui,
                    step,
                    ParameterId::VignetteAmount,
                    label,
                    ParameterId::VignetteAmount.value_mut(r),
                    0.,
                );
            });
        }
        FavoriteControl::VignetteMidpoint => {
            crate::model::edit::change_setting(r, ParameterId::VignetteMidpoint, photo, |r| {
                labeled_setting_slider(
                    ui,
                    step,
                    ParameterId::VignetteMidpoint,
                    label,
                    ParameterId::VignetteMidpoint.value_mut(r),
                    0.5,
                );
            });
        }
        FavoriteControl::VignetteFeather => {
            crate::model::edit::change_setting(r, ParameterId::VignetteFeather, photo, |r| {
                labeled_setting_slider(
                    ui,
                    step,
                    ParameterId::VignetteFeather,
                    label,
                    ParameterId::VignetteFeather.value_mut(r),
                    0.5,
                );
            });
        }
        FavoriteControl::GrainAmount => {
            crate::model::edit::change_setting(r, ParameterId::GrainAmount, photo, |r| {
                labeled_setting_slider(
                    ui,
                    step,
                    ParameterId::GrainAmount,
                    label,
                    ParameterId::GrainAmount.value_mut(r),
                    0.,
                );
            });
        }
        FavoriteControl::GrainSize => {
            crate::model::edit::change_setting(r, ParameterId::GrainSize, photo, |r| {
                labeled_setting_slider(
                    ui,
                    step,
                    ParameterId::GrainSize,
                    label,
                    ParameterId::GrainSize.value_mut(r),
                    0.25,
                );
            });
        }
        FavoriteControl::GrainRoughness => {
            crate::model::edit::change_setting(r, ParameterId::GrainRoughness, photo, |r| {
                labeled_setting_slider(
                    ui,
                    step,
                    ParameterId::GrainRoughness,
                    label,
                    ParameterId::GrainRoughness.value_mut(r),
                    0.5,
                );
            });
        }

        // Calibration
        FavoriteControl::ShadowTint => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::ShadowTint,
                label,
                &mut r.effects.shadow_tint,
                0.,
            );
        }
        FavoriteControl::RedPrimaryHue => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::RedPrimaryHue,
                label,
                ParameterId::RedPrimaryHue.value_mut(r),
                0.,
            );
        }
        FavoriteControl::RedPrimarySaturation => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::RedPrimarySaturation,
                label,
                ParameterId::RedPrimarySaturation.value_mut(r),
                0.,
            );
        }
        FavoriteControl::GreenPrimaryHue => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::GreenPrimaryHue,
                label,
                ParameterId::GreenPrimaryHue.value_mut(r),
                0.,
            );
        }
        FavoriteControl::GreenPrimarySaturation => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::GreenPrimarySaturation,
                label,
                ParameterId::GreenPrimarySaturation.value_mut(r),
                0.,
            );
        }
        FavoriteControl::BluePrimaryHue => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::BluePrimaryHue,
                label,
                ParameterId::BluePrimaryHue.value_mut(r),
                0.,
            );
        }
        FavoriteControl::BluePrimarySaturation => {
            labeled_setting_slider(
                ui,
                step,
                ParameterId::BluePrimarySaturation,
                label,
                ParameterId::BluePrimarySaturation.value_mut(r),
                0.,
            );
        }

        // Negative
        FavoriteControl::NegativeFilm => {
            panels::negative::show_film(ui, step, r, photo);
        }
        FavoriteControl::NegativeFilmBase => {
            panels::negative::show_film_base(
                ui,
                step,
                r,
                view,
                photo,
                ctx.negative_view,
                ctx.palette,
            );
        }
        FavoriteControl::NegativeLevels => {
            panels::negative::show_levels(ui, r, ctx.negative_view, ctx.palette, actions);
        }
    }
}

fn show_basic_tone_slider(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    view: &mut ViewState,
    id: ParameterId,
    photo: Option<&Metadata>,
    actions: &mut Vec<panels::Action>,
) {
    let event = panels::basic::show_basic_slider(ui, step, r, view, id, 0., photo, actions);
    if event == SliderEvent::AltHeld
        && let Some(side) = clipping::threshold_side(id)
    {
        view.alt_view = Some(AltView::Threshold(side));
    }
}

fn hsl_band_index(control: FavoriteControl) -> usize {
    match control {
        FavoriteControl::HslRedHue
        | FavoriteControl::HslRedSaturation
        | FavoriteControl::HslRedLuminance => 0,
        FavoriteControl::HslOrangeHue
        | FavoriteControl::HslOrangeSaturation
        | FavoriteControl::HslOrangeLuminance => 1,
        FavoriteControl::HslYellowHue
        | FavoriteControl::HslYellowSaturation
        | FavoriteControl::HslYellowLuminance => 2,
        FavoriteControl::HslGreenHue
        | FavoriteControl::HslGreenSaturation
        | FavoriteControl::HslGreenLuminance => 3,
        FavoriteControl::HslAquaHue
        | FavoriteControl::HslAquaSaturation
        | FavoriteControl::HslAquaLuminance => 4,
        FavoriteControl::HslBlueHue
        | FavoriteControl::HslBlueSaturation
        | FavoriteControl::HslBlueLuminance => 5,
        FavoriteControl::HslPurpleHue
        | FavoriteControl::HslPurpleSaturation
        | FavoriteControl::HslPurpleLuminance => 6,
        FavoriteControl::HslMagentaHue
        | FavoriteControl::HslMagentaSaturation
        | FavoriteControl::HslMagentaLuminance => 7,
        _ => unreachable!(),
    }
}

fn bw_band_index(control: FavoriteControl) -> usize {
    match control {
        FavoriteControl::BwRed => 0,
        FavoriteControl::BwOrange => 1,
        FavoriteControl::BwYellow => 2,
        FavoriteControl::BwGreen => 3,
        FavoriteControl::BwAqua => 4,
        FavoriteControl::BwBlue => 5,
        FavoriteControl::BwPurple => 6,
        FavoriteControl::BwMagenta => 7,
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Editor;
    use crate::app::develop::state::Tool;
    use crate::app::preferences::session::Session;
    use crate::app::ui::shots;
    use std::collections::HashSet;

    #[test]
    fn catalog_has_no_duplicates_and_covers_sections() {
        let mut seen = HashSet::new();
        for entry in CATALOG {
            assert!(
                seen.insert(entry.id),
                "duplicate FavoriteControl in CATALOG: {:?}",
                entry.id
            );
            assert!(
                SECTIONS.contains(&entry.section),
                "section {:?} not listed in SECTIONS",
                entry.section
            );
            assert_eq!(control_info(entry.id).id, entry.id);
        }
    }

    #[test]
    fn favorites_view_add_remove_and_reorder() {
        let mut favs = FavoritesView::default();
        assert!(!favs.dirty);
        favs.add(FavoriteControl::Orientation);
        favs.add(FavoriteControl::Exposure);
        favs.add(FavoriteControl::Orientation); // duplicate ignored
        assert!(favs.dirty);
        assert_eq!(
            favs.items,
            vec![
                FavoriteItem::Control {
                    id: FavoriteControl::Orientation
                },
                FavoriteItem::Control {
                    id: FavoriteControl::Exposure
                },
            ]
        );
        favs.move_item(1, 0);
        assert_eq!(
            favs.items,
            vec![
                FavoriteItem::Control {
                    id: FavoriteControl::Exposure
                },
                FavoriteItem::Control {
                    id: FavoriteControl::Orientation
                },
            ]
        );
        favs.remove(FavoriteControl::Exposure);
        assert!(!favs.contains(FavoriteControl::Exposure));
        assert!(favs.contains(FavoriteControl::Orientation));
    }

    #[test]
    fn drag_drop_slot_and_target_index() {
        let rects = [
            Rect::from_min_size(egui::Pos2::new(0., 0.), Vec2::new(200., 28.)),
            Rect::from_min_size(egui::Pos2::new(0., 30.), Vec2::new(200., 28.)),
            Rect::from_min_size(egui::Pos2::new(0., 60.), Vec2::new(200., 28.)),
        ];
        // Above first midpoint -> slot 0; between 0 and 1 -> slot 1; below last -> slot 3.
        assert_eq!(drop_slot(&rects, 5.), 0);
        assert_eq!(drop_slot(&rects, 25.), 1);
        assert_eq!(drop_slot(&rects, 55.), 2);
        assert_eq!(drop_slot(&rects, 85.), 3);

        // Dragging item 0 to slot 3 (after last) lands at index 2.
        assert_eq!(drop_target_index(0, 3), 2);
        // Dragging item 2 to slot 0 (before first) lands at index 0.
        assert_eq!(drop_target_index(2, 0), 0);
        // Dropping in place (slot == from or slot == from + 1) keeps index unchanged.
        assert_eq!(drop_target_index(1, 1), 1);
        assert_eq!(drop_target_index(1, 2), 1);
    }

    fn attach_test_image(e: &mut Editor) {
        let metadata = Metadata {
            width: 300,
            height: 200,
            ..Default::default()
        };
        e.core.document.metadata = Some(metadata.clone());
        e.core
            .document
            .set_image(std::sync::Arc::new(crate::camera_data::CameraImage {
                recovered: Default::default(),
                width: 300,
                height: 200,
                pixels: vec![[0.1; 3]; 60_000].into(),
                metadata,
                fast: false,
                scale_factor: 1.,
                scale_clipped: 0,
                hdr: Default::default(),
                infrared: Default::default(),
            }));
    }

    #[test]
    fn favorites_rail_switches_between_favorites_edit_and_crop() {
        let ctx = egui::Context::default();
        let mut editor = Editor::with_context(&ctx, None, Session::default(), None);
        attach_test_image(&mut editor);

        assert!(!editor.view.favorites.active);
        // Activate Favorites and verify it renders without panicking.
        editor.view.favorites.active = true;
        editor.view.favorites.add(FavoriteControl::Orientation);
        editor.view.favorites.add(FavoriteControl::Exposure);
        editor.view.favorites.add(FavoriteControl::ToneCurve);
        editor.view.favorites.add(FavoriteControl::VignetteAmount);

        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            editor.develop_rail_edge(ui);
            editor.develop_right_panel(ui);
        });
        output.textures_delta.clear();
        assert!(editor.view.favorites.active);

        // Switching to Crop tool opens Crop drawer; closing Crop returns to Favorites.
        editor.view.toggle(Tool::Crop);
        assert!(editor.view.is(Tool::Crop));
        editor.view.toggle(Tool::Crop);
        assert!(!editor.view.is(Tool::Crop));
        assert!(editor.view.favorites.active);
    }

    #[test]
    fn favorites_editing_orientation_and_switched_off_panel_updates_recipe() {
        use crate::model::panels::{Panel, PanelState};
        use egui_kittest::kittest::Queryable;

        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::Vec2::new(340., 640.))
            .build_ui_state(
                |ui, editor: &mut Option<Editor>| {
                    let editor = editor.get_or_insert_with(|| {
                        let mut e = Editor::with_context(ui.ctx(), None, Session::default(), None);
                        attach_test_image(&mut e);
                        e.view.favorites.active = true;
                        e.view.favorites.add(FavoriteControl::Orientation);
                        e.view.favorites.add(FavoriteControl::VignetteAmount);
                        e.core
                            .document
                            .edit
                            .setup_mut()
                            .panels
                            .set(Panel::Effects, PanelState::Off);
                        e
                    });
                    editor.develop_right_panel(ui);
                },
                None::<Editor>,
            );
        harness.run_steps(2);

        let before_rot = harness
            .state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .rotation;
        harness.get_by_label("Rotate right").click();
        harness.run_steps(2);
        let after_rot = harness
            .state()
            .as_ref()
            .unwrap()
            .core
            .document
            .edit
            .recipe()
            .rotation;
        assert_eq!(after_rot, (before_rot + 1) % 4);
    }

    fn draw_favorites_shot(name: &str, height: f32, setup: impl FnOnce(&mut Editor)) {
        shots::shot(
            name,
            egui::Vec2::new(356., height),
            |e, _| {
                attach_test_image(e);
                e.view.histogram_shown = false;
                e.view.favorites.active = true;
                setup(e);
            },
            |e, ctx| {
                egui::Panel::right("shot-rail-wrap")
                    .resizable(false)
                    .exact_size(356.)
                    .frame(egui::Frame::new())
                    .show(
                        &mut egui::Ui::new(
                            ctx.clone(),
                            egui::Id::new("shot-root"),
                            egui::UiBuilder::new().max_rect(ctx.content_rect()),
                        ),
                        |ui| {
                            e.develop_rail_edge(ui);
                            e.develop_right_panel(ui);
                        },
                    );
            },
        );
    }

    #[test]
    fn shots_favorites_empty() {
        draw_favorites_shot("favorites_empty", 480., |_| {});
    }

    #[test]
    fn shots_favorites_populated() {
        draw_favorites_shot("favorites_populated", 840., |e| {
            for control in [
                FavoriteControl::Orientation,
                FavoriteControl::Exposure,
                FavoriteControl::Highlights,
                FavoriteControl::Shadows,
                FavoriteControl::ToneCurve,
                FavoriteControl::VignetteAmount,
                FavoriteControl::HslOrangeLuminance,
            ] {
                e.view.favorites.add(control);
            }
            let r = e.core.document.edit.setup_mut();
            r.exposure = 0.65;
            r.highlights = -0.35;
            r.effects.vignette = -0.25;
            r.panels.set(Panel::Effects, PanelState::Off);
        });
    }

    #[test]
    fn shots_favorites_customize() {
        draw_favorites_shot("favorites_customize", 640., |e| {
            for control in [
                FavoriteControl::Orientation,
                FavoriteControl::Exposure,
                FavoriteControl::ToneCurve,
                FavoriteControl::VignetteAmount,
            ] {
                e.view.favorites.add(control);
            }
            e.view.favorites.customizing = true;
        });
    }

    #[test]
    fn shots_favorites_context_menu() {
        use egui_kittest::kittest::Queryable;
        shots::shot_after(
            "favorites_context_menu",
            egui::Vec2::new(356., 680.),
            |e, _| {
                attach_test_image(e);
                e.view.histogram_shown = false;
                e.view.favorites.active = false;
            },
            |e, ctx| {
                egui::Panel::right("shot-rail-wrap")
                    .resizable(false)
                    .exact_size(356.)
                    .frame(egui::Frame::new())
                    .show(
                        &mut egui::Ui::new(
                            ctx.clone(),
                            egui::Id::new("shot-root"),
                            egui::UiBuilder::new().max_rect(ctx.content_rect()),
                        ),
                        |ui| {
                            e.develop_rail_edge(ui);
                            e.develop_right_panel(ui);
                        },
                    );
            },
            |harness| {
                let exposure = harness.get_by_label("Exposure");
                let rect = exposure.rect();
                let pos = egui::Pos2::new(72., rect.center().y);
                harness
                    .input_mut()
                    .events
                    .push(egui::Event::PointerMoved(pos));
                harness.input_mut().events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                });
                harness.run_steps(1);
                harness
                    .input_mut()
                    .events
                    .push(egui::Event::PointerMoved(pos));
                harness.input_mut().events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Secondary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                });
                harness.run_steps(2);
            },
        );
    }
}
