//! Compact "Visual Fingerprint" preview card at the foot of Develop's Presets
//! tab: diverging mini spark-bars for the preset's highest-signal scalar edits,
//! a live mini Tone Curve plot evaluated from the preset's actual curves, tiny
//! tags for additional modified modules, and a quick `Edit →` jump back to the
//! sliders.
use crate::app::ui::design::{Tone, inset, radius, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::named;
use crate::color::curve::ToneCurve;
use crate::xmp::Preset;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};

/// Fixed id of the card's `Edit →` button, for tests.
pub(in crate::app) fn edit_button_id() -> egui::Id {
    egui::Id::new("preset-fingerprint-edit")
}

/// Fixed id of the card container, for tests.
pub(in crate::app) fn card_id() -> egui::Id {
    egui::Id::new("preset-fingerprint-card")
}

/// One scalar slider change shown as a diverging or unipolar spark-bar.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct ScalarBar {
    pub(in crate::app) label: &'static str,
    pub(in crate::app) display: String,
    /// Normalized magnitude in `[-1.0, 1.0]` for bipolar sliders or `[0.0, 1.0]`
    /// for unipolar ones.
    pub(in crate::app) norm: f32,
    pub(in crate::app) bipolar: bool,
}

/// The preset's actual Tone Curve(s), plotted in the mini curve box.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct MiniCurve {
    pub(in crate::app) master: Option<ToneCurve>,
    pub(in crate::app) channels: Option<[ToneCurve; 3]>,
    pub(in crate::app) label: &'static str,
}

/// Parsed visual summary of what a preset actually modifies.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) struct PresetFingerprint {
    pub(in crate::app) name: String,
    pub(in crate::app) total_edits: usize,
    pub(in crate::app) bars: Vec<ScalarBar>,
    pub(in crate::app) curve: Option<MiniCurve>,
    pub(in crate::app) extras: Vec<String>,
}

/// Maximum number of scalar spark-bars shown in the card so vertical height
/// stays tight while browsing presets.
const MAX_BARS: usize = 5;

const ROW_HEIGHT: f32 = 16.;
const ROW_GAP: f32 = 4.;
const HEADER_HEIGHT: f32 = 20.;
const CURVE_WIDTH: f32 = 72.;
const CURVE_MIN_HEIGHT: f32 = 68.;
const EXTRA_CHIP_HEIGHT: f32 = 18.;
/// Minimum width for the spark-bars column (`label 56 + gap 6 + track 18 + gap 6 + value 34`).
const BARS_MIN_WIDTH: f32 = 120.;
/// Minimum space left for the scrolling preset list before the card hides on
/// very short windows (e.g. when a tall Vectorscope is open).
pub(in crate::app) const MIN_LIST_HEIGHT: f32 = 96.;

/// Lightroom's sentinel for an unmeasured AutoTone tone slider (`-999999`).
const AUTOTONE_SENTINEL: f32 = -999_999.;

impl PresetFingerprint {
    /// Builds a visual fingerprint from `preset`. Returns `None` when the
    /// preset makes no non-zero edits.
    pub(in crate::app) fn from_preset(preset: &Preset) -> Option<Self> {
        let auto_tone = preset
            .settings
            .get("AutoTone")
            .is_some_and(|v| v.eq_ignore_ascii_case("true"));
        let mut all_bars = Vec::new();
        // PV2012+ keys that `Preset::apply` actually applies (legacy PV2003/2010
        // `Exposure`, `Contrast`, and `Clarity` are ignored under PV2012+),
        // ordered by photographer relevance so the top 5 are the clearest signal.
        let scalar_specs: &[(&str, &'static str, f32, bool, bool)] = &[
            ("Exposure2012", "Exposure", 2.0, true, true),
            ("Contrast2012", "Contrast", 60.0, true, false),
            ("Highlights2012", "Highlights", 75.0, true, false),
            ("Shadows2012", "Shadows", 75.0, true, false),
            ("Whites2012", "Whites", 75.0, true, false),
            ("Blacks2012", "Blacks", 75.0, true, false),
            ("Vibrance", "Vibrance", 60.0, true, false),
            ("Saturation", "Saturation", 60.0, true, false),
            ("Clarity2012", "Clarity", 60.0, true, false),
            ("Dehaze", "Dehaze", 60.0, true, false),
            ("Texture", "Texture", 60.0, true, false),
            ("GrainAmount", "Grain", 65.0, false, false),
            ("PostCropVignetteAmount", "Vignette", 65.0, true, false),
            ("Sharpness", "Sharpen", 100.0, false, false),
        ];

        for &(key, label, scale, bipolar, is_stops) in scalar_specs {
            let Some(raw) = preset
                .settings
                .get(key)
                .and_then(|v| v.trim().parse::<f32>().ok())
            else {
                continue;
            };
            if !raw.is_finite() || (auto_tone && (raw - AUTOTONE_SENTINEL).abs() < 1.) {
                continue;
            }
            let val = if is_stops {
                raw.clamp(-10., 10.)
            } else if bipolar {
                raw.clamp(-200., 200.)
            } else {
                raw.clamp(0., 200.)
            };
            // Filter after display rounding so sub-rounding noise never displays `+0` / `+0.00`.
            if is_stops {
                if (val * 100.).round() == 0. {
                    continue;
                }
            } else if val.round() as i32 == 0 {
                continue;
            }
            let display = if is_stops {
                format_signed_stops(val)
            } else {
                format_signed_int(val, bipolar)
            };
            let norm = if bipolar {
                (val / scale).clamp(-1., 1.)
            } else {
                (val / scale).clamp(0., 1.)
            };
            all_bars.push(ScalarBar {
                label,
                display,
                norm,
                bipolar,
            });
        }

        let curve = extract_curve(preset);
        let mut extras: Vec<String> = Vec::new();
        let mut push_extra = |label: &str| {
            if !extras.iter().any(|e| e == label) {
                extras.push(label.to_owned());
            }
        };

        let parse_num = |key: &str| {
            preset
                .settings
                .get(key)
                .and_then(|v| v.trim().parse::<f32>().ok())
                .filter(|n| n.is_finite())
        };
        let nonzero = |key: &str| parse_num(key).is_some_and(|n| n.abs() > 1e-4);
        let differs =
            |key: &str, default: f32| parse_num(key).is_some_and(|n| (n - default).abs() > 1e-4);
        let enabled_flag = |key: &str| {
            preset
                .settings
                .get(key)
                .is_some_and(|v| matches!(v.trim(), "1" | "true" | "True"))
        };
        let non_default_text = |key: &str, defaults: &[&str]| {
            preset.settings.get(key).is_some_and(|v| {
                let s = v.trim();
                !s.is_empty() && !defaults.iter().any(|d| s.eq_ignore_ascii_case(d))
            })
        };
        let has_nonzero_prefix = |prefix: &str| {
            preset.settings.iter().any(|(k, v)| {
                k.starts_with(prefix)
                    && v.trim()
                        .parse::<f32>()
                        .is_ok_and(|n| n.is_finite() && n.abs() > 1e-4)
            })
        };

        if !preset.look.is_empty()
            || non_default_text("CameraProfile", &["Adobe Standard", "Default", "None"])
        {
            push_extra("Profile");
        }
        if preset
            .settings
            .get("Treatment")
            .is_some_and(|v| v.eq_ignore_ascii_case("Black & White"))
            || enabled_flag("ConvertToGrayscale")
        {
            push_extra("B&W");
        }
        if non_default_text("WhiteBalance", &["As Shot"])
            || nonzero("Temperature")
            || nonzero("Tint")
            || nonzero("IncrementalTemperature")
            || nonzero("IncrementalTint")
        {
            push_extra("White Balance");
        }
        if curve.is_none()
            && [
                "ParametricShadows",
                "ParametricDarks",
                "ParametricLights",
                "ParametricHighlights",
            ]
            .into_iter()
            .any(nonzero)
        {
            push_extra("Tone Curve");
        }
        if has_nonzero_prefix("HueAdjustment")
            || has_nonzero_prefix("SaturationAdjustment")
            || has_nonzero_prefix("LuminanceAdjustment")
            || has_nonzero_prefix("GrayMixer")
            || non_default_text("PointColors", &["None"])
        {
            push_extra("Color Mixer");
        }
        if [
            "SplitToningShadowSaturation",
            "SplitToningHighlightSaturation",
            "SplitToningBalance",
            "ColorGradeShadowLum",
            "ColorGradeMidtoneSat",
            "ColorGradeMidtoneLum",
            "ColorGradeHighlightLum",
            "ColorGradeGlobalSat",
            "ColorGradeGlobalLum",
        ]
        .into_iter()
        .any(nonzero)
            || differs("ColorGradeBlending", 50.)
        {
            push_extra("Color Grading");
        }
        if nonzero("LuminanceSmoothing") || nonzero("ColorNoiseReduction") {
            push_extra("Noise Reduction");
        }
        if enabled_flag("LensProfileEnable")
            || nonzero("LensManualDistortionAmount")
            || nonzero("VignetteAmount")
            || enabled_flag("AutoLateralCA")
            || nonzero("DefringePurpleAmount")
            || nonzero("DefringeGreenAmount")
        {
            push_extra("Lens");
        }
        if [
            "PerspectiveUpright",
            "PerspectiveVertical",
            "PerspectiveHorizontal",
            "PerspectiveRotate",
            "PerspectiveAspect",
            "PerspectiveX",
            "PerspectiveY",
            "CropAngle",
            "CropLeft",
            "CropTop",
        ]
        .into_iter()
        .any(nonzero)
            || differs("PerspectiveScale", 100.)
            || differs("CropRight", 1.)
            || differs("CropBottom", 1.)
        {
            push_extra("Transform");
        }
        if [
            "RedHue",
            "RedSaturation",
            "GreenHue",
            "GreenSaturation",
            "BlueHue",
            "BlueSaturation",
            "ShadowTint",
        ]
        .into_iter()
        .any(nonzero)
        {
            push_extra("Calibration");
        }
        if !preset.local.is_empty() {
            push_extra("Masks");
        }

        let total_edits = all_bars.len() + usize::from(curve.is_some()) + extras.len();
        if total_edits == 0 {
            return None;
        }
        let bar_overflow = all_bars.len().saturating_sub(MAX_BARS);
        let bars: Vec<ScalarBar> = all_bars.into_iter().take(MAX_BARS).collect();
        // Keep the extras strip to at most 4 chips while accurately summing
        // every omitted scalar bar and extra module into a single `+N more`.
        let max_named_extras = if bar_overflow > 0 || extras.len() > 4 {
            3
        } else {
            4
        };
        let extra_overflow = extras.len().saturating_sub(max_named_extras);
        extras.truncate(max_named_extras);
        let hidden_total = bar_overflow + extra_overflow;
        if hidden_total > 0 {
            extras.push(format!("+{hidden_total} more"));
        }

        Some(Self {
            name: crate::presets::display_name(&preset.name),
            total_edits,
            bars,
            curve,
            extras,
        })
    }
}

/// Whether the card's inner width fits the mini Tone Curve beside the
/// spark-bars without squeezing labels or values.
fn curve_beside_bars(card_inner_w: f32) -> bool {
    card_inner_w >= BARS_MIN_WIDTH + space::M + CURVE_WIDTH
}

/// Fixed height of the body region inside the card, determined solely by
/// `card_inner_w` so hovering or switching presets never shifts the preset
/// list above the card.
fn fixed_body_height(card_inner_w: f32) -> f32 {
    let max_bars_h = MAX_BARS as f32 * ROW_HEIGHT + (MAX_BARS - 1) as f32 * ROW_GAP;
    if curve_beside_bars(card_inner_w) {
        max_bars_h.max(CURVE_MIN_HEIGHT)
    } else {
        max_bars_h + space::S + CURVE_MIN_HEIGHT
    }
}

const FIXED_EXTRAS_HEIGHT: f32 = space::S + 1. + space::S + EXTRA_CHIP_HEIGHT;

/// Fixed outer height reserved for the Visual Fingerprint footer slot at a
/// given `panel_width`. Depends only on `panel_width` (never on which preset is
/// hovered or selected) so the scroll viewport above it never oscillates.
pub(in crate::app) fn slot_height(panel_width: f32) -> f32 {
    let card_inner_w = (panel_width - 2. * inset::ADJUSTMENT_CONTENT - 20.).max(0.);
    let inner_v = 18.;
    let outer_v = space::S + space::M;
    outer_v
        + inner_v
        + HEADER_HEIGHT
        + space::M
        + fixed_body_height(card_inner_w)
        + FIXED_EXTRAS_HEIGHT
}

/// Draws the fixed-height Visual Fingerprint card at the foot of the Presets
/// panel (`None` shows a quiet idle prompt while keeping `Edit →` reachable).
/// Returns `true` if the user clicked `Edit →` to jump to the Edit sliders.
pub(in crate::app) fn draw_card(
    ui: &mut egui::Ui,
    fp: Option<&PresetFingerprint>,
    panel_width: f32,
) -> bool {
    let palette = theme::palette(ui.ctx());
    let mut jump_to_edit = false;
    let card_inner_w = (panel_width - 2. * inset::ADJUSTMENT_CONTENT - 20.).max(0.);
    let body_h = fixed_body_height(card_inner_w);
    egui::Frame::new()
        .fill(palette.tone(Tone::WELL))
        .stroke(Stroke::new(space::HAIR, palette.tone(Tone::CARD)))
        .corner_radius(radius::CARD)
        .inner_margin(egui::Margin {
            left: 10,
            right: 10,
            top: 9,
            bottom: 9,
        })
        .outer_margin(egui::Margin {
            left: inset::ADJUSTMENT_CONTENT as i8,
            right: inset::ADJUSTMENT_CONTENT as i8,
            top: space::S as i8,
            bottom: space::M as i8,
        })
        .show(ui, |ui| {
            // Keep vertical spacing zero so the allocated regions match
            // `slot_height(panel_width)` to the exact pixel across every state.
            ui.spacing_mut().item_spacing.y = 0.;
            ui.interact(ui.max_rect(), card_id(), Sense::hover());
            let w = ui.available_width();

            // Header row: preset name + edit count on the left, `Edit →` pill on the right.
            let (hdr, _) = ui.allocate_exact_size(Vec2::new(w, HEADER_HEIGHT), Sense::hover());
            let edit_label = "Edit \u{2192}";
            let edit_font = egui::FontId::proportional(text::SMALL);
            let edit_galley = ui.painter().layout_no_wrap(
                edit_label.to_owned(),
                edit_font.clone(),
                palette.tone(Tone::TEXT),
            );
            let edit_w = edit_galley.size().x + space::M * 2.;
            let edit_rect = Rect::from_min_max(
                Pos2::new((hdr.right() - edit_w).max(hdr.left()), hdr.top()),
                Pos2::new(hdr.right(), hdr.bottom()),
            );
            let edit_resp = named(
                ui.interact(edit_rect, edit_button_id(), Sense::click()),
                "Edit sliders",
            )
            .on_hover_text("Switch to Edit sliders to tweak this preset")
            .on_hover_cursor(egui::CursorIcon::PointingHand);
            let edit_fill = if edit_resp.hovered() {
                palette.accent()
            } else {
                palette.tone(Tone::CARD)
            };
            ui.painter()
                .rect_filled(edit_rect, radius::CONTROL, edit_fill);
            ui.painter().rect_stroke(
                edit_rect,
                radius::CONTROL,
                Stroke::new(
                    space::HAIR,
                    if edit_resp.hovered() {
                        palette.accent()
                    } else {
                        palette.tone(Tone::OUTLINE)
                    },
                ),
                egui::StrokeKind::Inside,
            );
            let edit_text_color = if edit_resp.hovered() {
                palette.on_accent()
            } else {
                palette.tone(Tone::TEXT)
            };
            ui.painter().text(
                edit_rect.center(),
                egui::Align2::CENTER_CENTER,
                edit_label,
                edit_font,
                edit_text_color,
            );
            if edit_resp.clicked() {
                jump_to_edit = true;
            }

            if let Some(fp) = fp {
                // Count badge left of Edit button, and truncated preset name filling the rest.
                let count_text = format!("{}", fp.total_edits);
                let count_font = egui::FontId::proportional(text::MICRO);
                let count_galley =
                    ui.painter()
                        .layout_no_wrap(count_text, count_font, palette.tone(Tone::MUTED));
                let title_max_w =
                    (edit_rect.left() - hdr.left() - space::S - count_galley.size().x - space::S)
                        .max(24.);
                let title_rect =
                    Rect::from_min_max(hdr.min, Pos2::new(hdr.left() + title_max_w, hdr.bottom()));
                let title_resp = ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(title_rect)
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        |ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&fp.name)
                                        .size(text::LABEL)
                                        .color(palette.tone(Tone::TEXT)),
                                )
                                .truncate(),
                            )
                        },
                    )
                    .inner;
                let count_x = (title_resp.rect.right() + space::S)
                    .min(edit_rect.left() - space::S - count_galley.size().x);
                if count_x >= hdr.left() {
                    ui.painter().galley(
                        Pos2::new(count_x, hdr.center().y - count_galley.size().y * 0.5),
                        count_galley,
                        Color32::TRANSPARENT,
                    );
                }
            } else {
                let title_max_w = (edit_rect.left() - hdr.left() - space::S).max(24.);
                let title_rect =
                    Rect::from_min_max(hdr.min, Pos2::new(hdr.left() + title_max_w, hdr.bottom()));
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(title_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new("Preset preview")
                                    .size(text::LABEL)
                                    .color(palette.tone(Tone::SECONDARY)),
                            )
                            .truncate(),
                        )
                    },
                );
            }

            // Fixed body area: spark-bars and mini Tone Curve (side-by-side when
            // wide enough, stacked vertically on narrow panels), or a quiet hint.
            ui.add_space(space::M);
            let (body, _) = ui.allocate_exact_size(Vec2::new(w, body_h), Sense::hover());
            match fp {
                None => {
                    // Center visually across body + reserved extras strip so
                    // the idle hint doesn't sit high inside the fixed card.
                    let idle_center = Pos2::new(
                        body.center().x,
                        (body.top() + body.bottom() + FIXED_EXTRAS_HEIGHT) * 0.5,
                    );
                    ui.painter().text(
                        idle_center,
                        egui::Align2::CENTER_CENTER,
                        "Hover or select a preset\nto inspect its edits",
                        egui::FontId::proportional(text::SMALL),
                        palette.tone(Tone::MUTED),
                    );
                }
                Some(fp) if fp.bars.is_empty() && fp.curve.is_none() => {
                    ui.painter().text(
                        body.center(),
                        egui::Align2::CENTER_CENTER,
                        "No tone sliders changed",
                        egui::FontId::proportional(text::SMALL),
                        palette.tone(Tone::MUTED),
                    );
                }
                Some(fp) => {
                    let bars_h = if fp.bars.is_empty() {
                        0.
                    } else {
                        fp.bars.len() as f32 * ROW_HEIGHT
                            + (fp.bars.len().saturating_sub(1)) as f32 * ROW_GAP
                    };
                    if curve_beside_bars(w) && !fp.bars.is_empty() && fp.curve.is_some() {
                        let ch = bars_h.max(CURVE_MIN_HEIGHT).min(body.height());
                        let curve_top = body.center().y - ch * 0.5;
                        let curve_rect = Rect::from_min_max(
                            Pos2::new(body.right() - CURVE_WIDTH, curve_top),
                            Pos2::new(body.right(), curve_top + ch),
                        );
                        if let Some(curve) = &fp.curve {
                            paint_mini_curve(ui.painter(), curve_rect, curve, &palette);
                        }
                        let start_y = body.center().y - bars_h * 0.5;
                        let bars_rect = Rect::from_min_max(
                            Pos2::new(body.left(), start_y),
                            Pos2::new(
                                (curve_rect.left() - space::M).max(body.left()),
                                start_y + bars_h,
                            ),
                        );
                        paint_spark_bars(ui.painter(), bars_rect, &fp.bars, &palette);
                    } else if !fp.bars.is_empty() && fp.curve.is_none() {
                        let start_y = body.center().y - bars_h * 0.5;
                        let bars_rect = Rect::from_min_max(
                            Pos2::new(body.left(), start_y),
                            Pos2::new(body.right(), start_y + bars_h),
                        );
                        paint_spark_bars(ui.painter(), bars_rect, &fp.bars, &palette);
                    } else if fp.bars.is_empty()
                        && let Some(curve) = &fp.curve
                    {
                        let cw = CURVE_WIDTH.min(w);
                        let ch = CURVE_MIN_HEIGHT.min(body.height());
                        let curve_rect = Rect::from_center_size(body.center(), Vec2::new(cw, ch));
                        paint_mini_curve(ui.painter(), curve_rect, curve, &palette);
                    } else {
                        // Narrow panel with both spark-bars and mini Tone Curve:
                        // stack vertically, centered inside the fixed body rect.
                        let total_h = bars_h + space::S + CURVE_MIN_HEIGHT;
                        let start_y = (body.center().y - total_h * 0.5).max(body.top());
                        let bars_rect = Rect::from_min_max(
                            Pos2::new(body.left(), start_y),
                            Pos2::new(body.right(), start_y + bars_h),
                        );
                        paint_spark_bars(ui.painter(), bars_rect, &fp.bars, &palette);
                        if let Some(curve) = &fp.curve {
                            let cw = CURVE_WIDTH.min(w);
                            let curve_top = start_y + bars_h + space::S;
                            let curve_rect = Rect::from_min_size(
                                Pos2::new(body.center().x - cw * 0.5, curve_top),
                                Vec2::new(cw, CURVE_MIN_HEIGHT),
                            );
                            paint_mini_curve(ui.painter(), curve_rect, curve, &palette);
                        }
                    }
                }
            }

            // Fixed extras strip: hairline + micro-pills when present, reserved
            // cleanly when empty so the card height never jumps.
            let (extras_area, _) =
                ui.allocate_exact_size(Vec2::new(w, FIXED_EXTRAS_HEIGHT), Sense::hover());
            if let Some(fp) = fp
                && !fp.extras.is_empty()
            {
                let line_y = extras_area.top() + space::S + 0.5;
                ui.painter().line_segment(
                    [
                        Pos2::new(extras_area.left(), line_y),
                        Pos2::new(extras_area.right(), line_y),
                    ],
                    Stroke::new(space::HAIR, palette.tone(Tone::CARD)),
                );
                let row = Rect::from_min_size(
                    Pos2::new(
                        extras_area.left(),
                        extras_area.top() + space::S + 1. + space::S,
                    ),
                    Vec2::new(w, EXTRA_CHIP_HEIGHT),
                );
                let font = egui::FontId::proportional(text::MICRO);
                let mut x = row.left();
                for tag in &fp.extras {
                    let galley = ui.painter().layout_no_wrap(
                        tag.clone(),
                        font.clone(),
                        palette.tone(Tone::SECONDARY),
                    );
                    let cw = galley.size().x + space::S * 2.;
                    if x + cw > row.right() + 0.5 {
                        break;
                    }
                    let chip =
                        Rect::from_min_size(Pos2::new(x, row.top()), Vec2::new(cw, row.height()));
                    ui.painter()
                        .rect_filled(chip, radius::SMALL, palette.tone(Tone::CARD));
                    ui.painter().galley(
                        Pos2::new(
                            chip.center().x - galley.size().x * 0.5,
                            chip.center().y - galley.size().y * 0.5,
                        ),
                        galley,
                        Color32::TRANSPARENT,
                    );
                    x += cw + space::XS;
                }
            }
        });
    jump_to_edit
}

fn paint_spark_bars(
    painter: &egui::Painter,
    rect: Rect,
    bars: &[ScalarBar],
    palette: &theme::Palette,
) {
    let label_w = 56.;
    let value_w = 34.;
    let gap = space::S;
    let track_left = rect.left() + label_w + gap;
    let track_right = rect.right() - value_w - gap;
    let show_track = track_right - track_left >= 16.;
    let font = egui::FontId::proportional(text::SMALL);

    // Positive pushes use the theme accent (brightened slightly on dark themes);
    // negative pulls use a calmer secondary tone so polarity reads peripherally
    // in both dark and light palettes.
    let accent = palette.accent();
    let pos_color = if palette.tone(Tone::WINDOW).r() > 128 {
        accent
    } else {
        Color32::from_rgb(
            accent.r().saturating_add(45),
            accent.g().saturating_add(65),
            accent.b().saturating_add(86),
        )
    };
    let neg_color = palette.tone(Tone::SECONDARY);

    for (i, bar) in bars.iter().enumerate() {
        let y0 = rect.top() + i as f32 * (ROW_HEIGHT + ROW_GAP);
        let cy = y0 + ROW_HEIGHT * 0.5;
        painter.text(
            Pos2::new(rect.left(), cy),
            egui::Align2::LEFT_CENTER,
            bar.label,
            font.clone(),
            palette.tone(Tone::SECONDARY),
        );
        if show_track {
            let track = Rect::from_min_max(
                Pos2::new(track_left, cy - 2.),
                Pos2::new(track_right, cy + 2.),
            );
            painter.rect_filled(track, 2., palette.tone(Tone::CARD));
            if bar.bipolar {
                let mid = track.center().x;
                painter.line_segment(
                    [
                        Pos2::new(mid, track.top() - 1.),
                        Pos2::new(mid, track.bottom() + 1.),
                    ],
                    Stroke::new(1., palette.tone(Tone::OUTLINE_STRONG)),
                );
                let half = track.width() * 0.5;
                let len = (bar.norm.abs() * half).max(2.5);
                let (x0, x1, color) = if bar.norm >= 0. {
                    (mid, (mid + len).min(track.right()), pos_color)
                } else {
                    ((mid - len).max(track.left()), mid, neg_color)
                };
                painter.rect_filled(
                    Rect::from_min_max(Pos2::new(x0, track.top()), Pos2::new(x1, track.bottom())),
                    2.,
                    color,
                );
            } else {
                let len = (bar.norm.clamp(0., 1.) * track.width()).max(2.5);
                painter.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(track.left(), track.top()),
                        Pos2::new((track.left() + len).min(track.right()), track.bottom()),
                    ),
                    2.,
                    pos_color,
                );
            }
        }
        painter.text(
            Pos2::new(rect.right(), cy),
            egui::Align2::RIGHT_CENTER,
            &bar.display,
            font.clone(),
            palette.tone(Tone::TEXT),
        );
    }
}

fn paint_mini_curve(
    painter: &egui::Painter,
    rect: Rect,
    curve: &MiniCurve,
    palette: &theme::Palette,
) {
    painter.rect_filled(rect, radius::CONTROL, palette.tone(Tone::WINDOW));
    painter.rect_stroke(
        rect,
        radius::CONTROL,
        Stroke::new(space::HAIR, palette.tone(Tone::CARD)),
        egui::StrokeKind::Inside,
    );
    let label_h = 14.;
    let plot = Rect::from_min_max(
        Pos2::new(rect.left() + 5., rect.top() + 5.),
        Pos2::new(
            rect.right() - 5.,
            (rect.bottom() - label_h).max(rect.top() + 16.),
        ),
    );
    let grid_stroke = Stroke::new(space::HAIR, palette.tone(Tone::BAR));
    for i in 1..4 {
        let f = i as f32 / 4.;
        let gx = plot.left() + f * plot.width();
        let gy = plot.top() + f * plot.height();
        painter.line_segment(
            [Pos2::new(gx, plot.top()), Pos2::new(gx, plot.bottom())],
            grid_stroke,
        );
        painter.line_segment(
            [Pos2::new(plot.left(), gy), Pos2::new(plot.right(), gy)],
            grid_stroke,
        );
    }
    painter.line_segment(
        [
            Pos2::new(plot.left(), plot.bottom()),
            Pos2::new(plot.right(), plot.top()),
        ],
        Stroke::new(space::HAIR, palette.tone(Tone::OUTLINE)),
    );

    let plot_curve = |tc: &ToneCurve, stroke: Stroke| {
        const N: usize = 24;
        let pts: Vec<Pos2> = (0..=N)
            .map(|i| {
                let x = i as f32 / N as f32;
                let y = tc.evaluate(x).clamp(0., 1.);
                Pos2::new(
                    plot.left() + x * plot.width(),
                    plot.bottom() - y * plot.height(),
                )
            })
            .collect();
        painter.add(egui::Shape::line(pts, stroke));
    };

    if let Some(channels) = &curve.channels {
        let colors = [
            Color32::from_rgba_unmultiplied(214, 92, 86, 165),
            Color32::from_rgba_unmultiplied(92, 190, 108, 165),
            Color32::from_rgba_unmultiplied(92, 146, 228, 165),
        ];
        for (tc, color) in channels.iter().zip(colors) {
            if !tc.is_identity() && tc.validate().is_ok() {
                plot_curve(tc, Stroke::new(1.15, color));
            }
        }
    }
    if let Some(master) = &curve.master
        && master.validate().is_ok()
    {
        plot_curve(master, Stroke::new(1.65, palette.tone(Tone::BRIGHT)));
    }
    painter.text(
        Pos2::new(rect.center().x, rect.bottom() - label_h * 0.5 - 1.),
        egui::Align2::CENTER_CENTER,
        curve.label,
        egui::FontId::proportional(text::MICRO),
        palette.tone(Tone::MUTED),
    );
}

fn extract_curve(preset: &Preset) -> Option<MiniCurve> {
    let keys = preset.point_curve_keys();
    // Pick the first *present* prefix (matching `Preset::apply` so an explicit
    // identity PV2012 curve does not fall through to an ignored legacy curve).
    let active_prefix = keys
        .iter()
        .copied()
        .find(|p| preset.curves.contains_key(*p));
    let master = active_prefix
        .and_then(|p| preset.curves.get(p))
        .filter(|c| !c.is_identity() && c.validate().is_ok())
        .cloned();
    let channels = active_prefix.and_then(|prefix| {
        let r = preset.curves.get(&format!("{prefix}Red"))?;
        let g = preset.curves.get(&format!("{prefix}Green"))?;
        let b = preset.curves.get(&format!("{prefix}Blue"))?;
        let valid = r.validate().is_ok() && g.validate().is_ok() && b.validate().is_ok();
        let any = !r.is_identity() || !g.is_identity() || !b.is_identity();
        (valid && any).then(|| [r.clone(), g.clone(), b.clone()])
    });
    if master.is_none() && channels.is_none() {
        return None;
    }
    let label = if let Some(m) = &master {
        let black_lift = m.evaluate(0.0) > 0.04;
        let s_curve = m.evaluate(0.25) < 0.235 && m.evaluate(0.75) > 0.765;
        match (black_lift, s_curve) {
            (true, _) => "Matte",
            (false, true) => "S-Curve",
            _ => "Tone Curve",
        }
    } else {
        "RGB Curves"
    };
    Some(MiniCurve {
        master,
        channels,
        label,
    })
}

fn format_signed_stops(v: f32) -> String {
    if v < 0. {
        format!("\u{2212}{:.2}", v.abs())
    } else {
        format!("+{v:.2}")
    }
}

fn format_signed_int(v: f32, bipolar: bool) -> String {
    let n = v.round() as i32;
    if !bipolar {
        return format!("{n}");
    }
    if n < 0 {
        format!("\u{2212}{}", n.unsigned_abs())
    } else {
        format!("+{n}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn preset_with(settings: &[(&str, &str)], curves: &[(&str, Vec<[f32; 2]>)]) -> Preset {
        let mut s = BTreeMap::new();
        for (k, v) in settings {
            s.insert((*k).into(), (*v).into());
        }
        let mut c = BTreeMap::new();
        for (k, pts) in curves {
            c.insert(
                (*k).into(),
                ToneCurve {
                    points: pts.clone(),
                    smooth: true,
                    natural: true,
                },
            );
        }
        Preset {
            id: "test/p".into(),
            name: "Portra 160 Warm".into(),
            group: "01 Portra 160".into(),
            path: Default::default(),
            settings: s,
            curves: c,
            look: String::new(),
            blockers: Vec::new(),
            notes: Vec::new(),
            photo_settings: false,
            local: Default::default(),
            builtin: false,
        }
    }

    #[test]
    fn empty_or_zero_preset_produces_no_fingerprint() {
        let p = preset_with(
            &[
                ("Exposure2012", "0.00"),
                ("Contrast2012", "0"),
                ("ColorGradeBlending", "50"),
                ("ParametricShadowSplit", "25"),
                ("ColorNoiseReductionDetail", "50"),
                ("PerspectiveScale", "100"),
                ("CropRight", "1.000000"),
                ("CropBottom", "1.000000"),
                ("CropConstrainToUnitSquare", "1"),
            ],
            &[("ToneCurvePV2012", vec![[0., 0.], [1., 1.]])],
        );
        assert!(PresetFingerprint::from_preset(&p).is_none());
    }

    #[test]
    fn invalid_extreme_and_sentinel_numbers_do_not_panic_or_render() {
        let p = preset_with(
            &[
                ("AutoTone", "True"),
                ("Exposure2012", "-999999"),
                ("Contrast2012", "NaN"),
                ("Highlights2012", "-inf"),
                ("Shadows2012", "-3000000000"),
                ("Whites2012", "0.2"),
            ],
            &[],
        );
        // Only Shadows2012 (-3e9 clamped to -200) survives safely; NaN, -inf,
        // AutoTone sentinel, and sub-rounding 0.2 are ignored without panicking.
        let fp = PresetFingerprint::from_preset(&p).expect("clamped shadows survives");
        assert_eq!(fp.bars.len(), 1);
        assert_eq!(fp.bars[0].label, "Shadows");
        assert_eq!(fp.bars[0].display, "\u{2212}200");
    }

    #[test]
    fn fingerprint_extracts_bars_matte_curve_and_extras() {
        let p = preset_with(
            &[
                ("Exposure2012", "+0.25"),
                ("Contrast2012", "-8"),
                ("Highlights2012", "-24"),
                ("Shadows2012", "+32"),
                ("GrainAmount", "18"),
                ("HueAdjustmentRed", "+12"),
            ],
            &[(
                "ToneCurvePV2012",
                vec![[0., 0.08], [0.25, 0.24], [0.75, 0.78], [1., 0.96]],
            )],
        );
        let fp = PresetFingerprint::from_preset(&p).expect("fingerprint");
        assert_eq!(fp.bars.len(), 5);
        assert_eq!(fp.bars[0].label, "Exposure");
        assert_eq!(fp.bars[0].display, "+0.25");
        assert_eq!(fp.bars[1].display, "\u{2212}8");
        assert_eq!(fp.bars[4].label, "Grain");
        assert!(!fp.bars[4].bipolar);
        assert_eq!(fp.curve.as_ref().expect("curve").label, "Matte");
        assert_eq!(fp.extras, vec!["Color Mixer"]);
        assert_eq!(fp.total_edits, 7);
    }

    #[test]
    fn fingerprint_counts_all_hidden_bars_and_extras_in_overflow_chip() {
        let p = preset_with(
            &[
                ("Exposure2012", "+0.50"),
                ("Contrast2012", "+20"),
                ("Highlights2012", "-30"),
                ("Shadows2012", "+25"),
                ("Whites2012", "+15"),
                ("Blacks2012", "-10"),
                ("Vibrance", "+12"),
                ("GrainAmount", "22"),
                ("CameraProfile", "Film"),
                ("WhiteBalance", "Custom"),
                ("HueAdjustmentRed", "+10"),
                ("ColorGradeGlobalSat", "15"),
            ],
            &[],
        );
        // 8 scalar bars (3 hidden) + 4 extra modules (1 hidden) = 4 hidden total.
        let fp = PresetFingerprint::from_preset(&p).expect("fingerprint");
        assert_eq!(fp.bars.len(), MAX_BARS);
        assert_eq!(fp.extras.len(), 4);
        assert_eq!(fp.extras.last().map(String::as_str), Some("+4 more"));
    }

    #[test]
    fn extended_curve_takes_precedence_and_identity_pv2012_blocks_legacy_fallthrough() {
        let p = preset_with(
            &[("ProcessVersion", "15.4")],
            &[
                ("ToneCurvePV2012", vec![[0., 0.], [1., 1.]]),
                ("ToneCurve", vec![[0., 0.15], [1., 0.9]]),
            ],
        );
        assert!(PresetFingerprint::from_preset(&p).is_none());

        let ext = preset_with(
            &[("ProcessVersion", "15.4")],
            &[(
                "ExtendedToneCurvePV2012",
                vec![[0., 0.], [0.25, 0.2], [0.75, 0.8], [1., 1.]],
            )],
        );
        let fp = PresetFingerprint::from_preset(&ext).expect("extended curve");
        assert_eq!(fp.curve.as_ref().expect("curve").label, "S-Curve");
    }

    #[test]
    fn narrow_panel_stacks_curve_below_bars_without_overlap() {
        let wide_h = slot_height(330.);
        let narrow_h = slot_height(224.);
        assert!(
            narrow_h > wide_h,
            "narrow width ({narrow_h}) should stack the curve below bars (wide {wide_h})"
        );
    }

    #[test]
    fn legacy_pv2003_tone_keys_are_ignored_in_fingerprint() {
        let p = preset_with(
            &[
                ("ProcessVersion", "15.4"),
                ("Exposure", "+1.25"),
                ("Contrast", "+25"),
                ("Clarity", "+30"),
            ],
            &[],
        );
        assert!(
            PresetFingerprint::from_preset(&p).is_none(),
            "inert PV2003/2010 Exposure/Contrast/Clarity keys should not produce spark-bars"
        );
    }

    #[test]
    fn concrete_haze_builtin_does_not_report_false_color_grading_chip() {
        let text = include_str!("../../../assets/presets/Creative/Concrete Haze.xmp");
        let preset = crate::xmp::parse(std::path::Path::new("Concrete Haze.xmp"), text).unwrap();
        let fp = PresetFingerprint::from_preset(&preset).expect("Concrete Haze fingerprint");
        assert!(
            !fp.extras.iter().any(|e| e == "Color Grading"),
            "ColorGradeBlending=50 alone is neutral: {:?}",
            fp.extras
        );
    }
}
