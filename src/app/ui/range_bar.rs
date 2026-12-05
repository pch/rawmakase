//! A reusable tonal/scalar range control with independent falloff on each side:
//! a recessed well showing the linear falloff trapezoid over an optional
//! background distribution, a bottom tone ramp, spatially separated range grips
//! and falloff pins, and a compact scrubbable readout row.
//!
//! Used by Luminance Range masks today and designed to be reused by future
//! scalar range masks such as Depth.
use crate::app::develop::step_name::StepName;
use crate::app::ui::design::{Tone, radius, size, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{
    check_escape_drag, clear_escape_drag, edit_context, register_escape_drag,
};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, DragValue, FontId, Key, Mesh, Pos2, Rect, Sense, Shape,
    Stroke, StrokeKind, Vec2,
};

/// A selected range `[low, high]` in `0..=1` with linear falloff widths on each
/// side, matching [`crate::model::masks::MaskShape::LuminanceRange`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) struct RangeValues {
    pub low: f32,
    pub high: f32,
    pub falloff: [f32; 2],
}

impl RangeValues {
    /// Mask weight at `t` in `0..=1`: `1` inside `[low, high]`, decaying
    /// linearly over `falloff[0]` below `low` and `falloff[1]` above `high`.
    pub(in crate::app) fn weight(self, t: f32) -> f32 {
        let t = t.clamp(0., 1.);
        if t < self.low {
            if self.falloff[0] <= 0. {
                0.
            } else {
                (1. - (self.low - t) / self.falloff[0]).max(0.)
            }
        } else if t > self.high {
            if self.falloff[1] <= 0. {
                0.
            } else {
                (1. - (t - self.high) / self.falloff[1]).max(0.)
            }
        } else {
            1.
        }
    }

    /// Position where the lower falloff meets zero, clamped to `[0, low]`.
    pub(in crate::app) fn outer_low(self) -> f32 {
        (self.low - self.falloff[0]).clamp(0., self.low)
    }

    /// Position where the upper falloff meets zero, clamped to `[high, 1]`.
    pub(in crate::app) fn outer_high(self) -> f32 {
        (self.high + self.falloff[1]).clamp(self.high, 1.)
    }
}

/// Configuration for [`range_bar`].
pub(in crate::app) struct RangeBar<'a> {
    /// Name recorded in History steps and exposed to screen readers.
    pub label: &'a str,
    /// Color of the bottom ramp at `t` in `0..=1`.
    pub ramp: &'a dyn Fn(f32) -> Color32,
    /// Optional normalized (`0..=1`) distribution bins drawn quietly behind the
    /// falloff trapezoid (for example, the photo's luminance histogram).
    pub histogram: Option<&'a [f32]>,
    /// Optional live sample position in `0..=1` (for example, the luminance
    /// under the pointer on the photo).
    pub probe: Option<f32>,
    /// Optional labels at the left and right ends of the ramp (for example,
    /// `("Near", "Far")` for a depth mask).
    pub end_labels: Option<(&'a str, &'a str)>,
    /// Values restored when double-clicking the plateau or well.
    pub defaults: RangeValues,
}

/// Which interactive handle of the range bar is hovered or dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Low,
    High,
    Window,
    FalloffLow,
    FalloffHigh,
}

#[derive(Clone, Copy, Debug)]
struct DragState {
    part: Part,
    anchor_x: f32,
    start: RangeValues,
    last_shift: bool,
    last_alt: bool,
}

/// Horizontal inset so outer falloff pins at `0` and `1` stay inside the frame.
const PAD_X: f32 = 6.;
const PLOT_HEIGHT: f32 = 44.;
const RAMP_HEIGHT: f32 = 8.;
const WELL_HEIGHT: f32 = PLOT_HEIGHT + RAMP_HEIGHT;
const RAIL_GAP: f32 = 2.;
const RAIL_HEIGHT: f32 = 11.;
const HANDLE_REACH: f32 = 10.;
const PIN_REACH: f32 = 14.;
const FINE_SCALE: f32 = 0.25;

/// Temp-data key holding the `(Id, pass)` of a [`range_bar`] graph that
/// currently has keyboard focus.
const FOCUSED_ID_KEY: &str = "rawmakase_focused_range_bar";

/// Whether a [`range_bar`] graph currently holds keyboard focus, so Develop
/// photo navigation (`Left`/`Right`) and mask deletion (`Delete`/`Backspace`)
/// defer to the graph's own nudging and reset keys.
pub(in crate::app) fn has_focus(ctx: &egui::Context) -> bool {
    let Some(focused) = ctx.memory(|m| m.focused()) else {
        return false;
    };
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<(egui::Id, u64)>(egui::Id::new(FOCUSED_ID_KEY)))
        .is_some_and(|(id, shown)| id == focused && shown + 1 >= pass)
}

/// Draws a tonal/scalar range bar with its falloff pins and compact numeric
/// readout. Returns `true` when `values` changed.
pub(in crate::app) fn range_bar(
    ui: &mut egui::Ui,
    step: &mut StepName,
    values: &mut RangeValues,
    cfg: &RangeBar<'_>,
) -> bool {
    let before = *values;
    let palette = theme::palette(ui.ctx());
    let id = ui.id().with(("range-bar", cfg.label));
    let drag_id = id.with("drag");
    let origin_id = id.with("origin");
    let width = ui.available_width();

    let (just_cancelled, suppress) = check_escape_drag(ui.ctx(), id);
    if just_cancelled {
        if let Some(origin) = ui.data_mut(|d| d.remove_temp::<RangeValues>(origin_id)) {
            *values = origin;
        }
        ui.data_mut(|d| d.remove::<DragState>(drag_id));
    }

    let total_height = WELL_HEIGHT + RAIL_GAP + RAIL_HEIGHT;
    let (outer, response) =
        ui.allocate_exact_size(Vec2::new(width, total_height), Sense::click_and_drag());

    let well = Rect::from_min_max(
        Pos2::new(outer.left() + PAD_X, outer.top()),
        Pos2::new(
            (outer.right() - PAD_X).max(outer.left() + PAD_X + 1.),
            outer.top() + WELL_HEIGHT,
        ),
    );
    let plot = Rect::from_min_max(well.min, Pos2::new(well.right(), well.top() + PLOT_HEIGHT));
    let ramp = Rect::from_min_max(Pos2::new(well.left(), plot.bottom()), well.max);
    let rail = Rect::from_min_max(
        Pos2::new(well.left(), well.bottom() + RAIL_GAP),
        Pos2::new(well.right(), outer.bottom()),
    );

    let x_of = |t: f32| egui::lerp(well.left()..=well.right(), t.clamp(0., 1.));
    let track_w = well.width().max(1.);

    let (alt, shift) = ui.input(|i| (i.modifiers.alt, i.modifiers.shift));
    let hovered_part = response
        .hover_pos()
        .and_then(|pos| hit_test(pos, well, ramp, rail, *values, &x_of));

    // Handle pointer interaction on the graph and falloff rail.
    if !suppress {
        if response.double_clicked() {
            let hit = response
                .interact_pointer_pos()
                .and_then(|pos| hit_test(pos, well, ramp, rail, *values, &x_of));
            match hit {
                Some(Part::FalloffLow) => values.falloff[0] = 0.,
                Some(Part::FalloffHigh) => values.falloff[1] = 0.,
                _ => *values = cfg.defaults,
            }
            ui.data_mut(|d| {
                d.remove::<DragState>(drag_id);
                d.remove::<RangeValues>(origin_id);
            });
            clear_escape_drag(ui.ctx(), id);
        } else if response.drag_started() {
            let origin = ui
                .input(|i| i.pointer.press_origin())
                .or_else(|| response.interact_pointer_pos());
            if let Some(pos) = origin
                && let Some(part) = hit_test(pos, well, ramp, rail, *values, &x_of)
            {
                ui.data_mut(|d| {
                    d.insert_temp(
                        drag_id,
                        DragState {
                            part,
                            anchor_x: pos.x,
                            start: *values,
                            last_shift: shift,
                            last_alt: alt,
                        },
                    );
                    d.insert_temp(origin_id, *values);
                });
                register_escape_drag(ui.ctx(), id);
            } else {
                ui.data_mut(|d| {
                    d.remove::<DragState>(drag_id);
                    d.remove::<RangeValues>(origin_id);
                });
                clear_escape_drag(ui.ctx(), id);
            }
        }

        if response.dragged()
            && let Some(pos) = response.interact_pointer_pos()
            && let Some(mut drag) = ui.data(|d| d.get_temp::<DragState>(drag_id))
        {
            if shift != drag.last_shift || alt != drag.last_alt {
                drag.anchor_x = pos.x;
                drag.start = *values;
                drag.last_shift = shift;
                drag.last_alt = alt;
                ui.data_mut(|d| d.insert_temp(drag_id, drag));
            }
            let scale = if shift { FINE_SCALE } else { 1. };
            let delta = ((pos.x - drag.anchor_x) / track_w) * scale;
            apply_drag(values, drag.start, drag.part, delta, alt);
            register_escape_drag(ui.ctx(), id);
        }

        if response.drag_stopped() {
            ui.data_mut(|d| {
                d.remove::<DragState>(drag_id);
                d.remove::<RangeValues>(origin_id);
            });
            clear_escape_drag(ui.ctx(), id);
        }
    }

    let active_part = if !suppress && response.dragged() {
        ui.data(|d| d.get_temp::<DragState>(drag_id))
            .map(|d| d.part)
    } else {
        None
    };

    // Keyboard nudging when the range bar itself has focus.
    if response.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    horizontal_arrows: true,
                    ..Default::default()
                },
            );
        });
        let pass = ui.ctx().cumulative_pass_nr();
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(FOCUSED_ID_KEY), (response.id, pass)));
        let step_size: f32 = if shift { 0.05 } else { 0.01 };
        let arrow_mods = if shift {
            egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::NONE
        };
        let (left, right, reset) = ui.input_mut(|i| {
            let reset = i.consume_key(egui::Modifiers::NONE, Key::Backspace)
                || i.consume_key(egui::Modifiers::NONE, Key::Delete);
            let left = i.consume_key(arrow_mods, Key::ArrowLeft);
            let right = i.consume_key(arrow_mods, Key::ArrowRight);
            (left, right, reset)
        });
        if reset {
            *values = cfg.defaults;
        } else if left || right {
            let dir = if right { step_size } else { -step_size };
            let d = dir.clamp(-values.low, 1. - values.high);
            values.low += d;
            values.high += d;
        }
    }

    // Cursor feedback.
    let shown_part = active_part.or(hovered_part);
    if let Some(part) = shown_part {
        let cursor = match part {
            Part::Window => {
                if active_part == Some(Part::Window) {
                    CursorIcon::Grabbing
                } else {
                    CursorIcon::Grab
                }
            }
            Part::Low | Part::High | Part::FalloffLow | Part::FalloffHigh => {
                CursorIcon::ResizeHorizontal
            }
        };
        ui.ctx().set_cursor_icon(cursor);
    }

    // Paint the well, histogram silhouette, trapezoid, ramp, probe, and handles.
    let painter = ui.painter();
    paint_well(
        painter,
        well,
        plot,
        ramp,
        *values,
        cfg,
        &palette,
        &x_of,
        shown_part,
        response.has_focus(),
    );
    paint_falloff_rail(painter, ramp, rail, *values, &palette, &x_of, shown_part);

    // Accessibility + hover tooltip for the graph itself.
    let summary = format!(
        "{}: {}–{}, falloff {} and {}",
        cfg.label,
        pct(values.low),
        pct(values.high),
        pct(values.falloff[0]),
        pct(values.falloff[1]),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Other, ui.is_enabled(), summary.clone())
    });
    response.on_hover_text(
        "Drag handles to set range, middle to slide, bottom pins to feather · \
         Shift for fine · Alt for symmetric · double-click to reset",
    );

    if let Some((left_label, right_label)) = cfg.end_labels {
        ui.add_space(space::XXS);
        let (row, _) = ui.allocate_exact_size(Vec2::new(width, 12.), Sense::hover());
        let font = FontId::proportional(text::MICRO);
        let color = palette.tone(Tone::FAINT);
        ui.painter().text(
            Pos2::new(well.left(), row.center().y),
            Align2::LEFT_CENTER,
            left_label,
            font.clone(),
            color,
        );
        ui.painter().text(
            Pos2::new(well.right(), row.center().y),
            Align2::RIGHT_CENTER,
            right_label,
            font,
            color,
        );
    }

    // Compact numeric readout row: scrubbable or click-to-type for exact values.
    ui.add_space(space::XS);
    let scrub = readout_row(ui, outer, values, shown_part, &palette, suppress);
    if !suppress {
        if scrub.started {
            ui.data_mut(|d| d.insert_temp(origin_id, before));
            register_escape_drag(ui.ctx(), id);
        } else if scrub.active {
            register_escape_drag(ui.ctx(), id);
        } else if scrub.stopped {
            ui.data_mut(|d| d.remove::<RangeValues>(origin_id));
            clear_escape_drag(ui.ctx(), id);
        }
    }

    let changed = *values != before;
    if changed && !just_cancelled {
        let context = edit_context(ui);
        let name = if context.is_empty() {
            cfg.label.to_owned()
        } else {
            format!("{context} {}", cfg.label)
        };
        let shown = format!("{}–{}", pct(values.low), pct(values.high));
        step.name(name, shown);
    }
    changed || just_cancelled
}

/// Perceptual black-to-white ramp for Luminance Range masks.
pub(in crate::app) fn luminance_ramp(t: f32) -> Color32 {
    let v = (t.clamp(0., 1.) * 255.).round() as u8;
    Color32::from_gray(v)
}

fn hit_test(
    pos: Pos2,
    well: Rect,
    ramp: Rect,
    rail: Rect,
    v: RangeValues,
    x_of: &impl Fn(f32) -> f32,
) -> Option<Part> {
    if pos.x < well.left() - PIN_REACH || pos.x > well.right() + PIN_REACH {
        return None;
    }
    // Vertical separation: lower rail exclusively targets falloff pins so they
    // never fight with the range grips when falloff is zero.
    if pos.y >= ramp.bottom() - 2. && pos.y <= rail.bottom() + 4. {
        let xl = x_of(v.outer_low());
        let xh = x_of(v.outer_high());
        let dl = (pos.x - xl).abs();
        let dh = (pos.x - xh).abs();
        if dl <= PIN_REACH && dh <= PIN_REACH {
            if (dl - dh).abs() < 0.5 {
                let mid = (xl + xh) * 0.5;
                return Some(if pos.x <= mid {
                    Part::FalloffLow
                } else {
                    Part::FalloffHigh
                });
            }
            return Some(if dl <= dh {
                Part::FalloffLow
            } else {
                Part::FalloffHigh
            });
        }
        if dl <= PIN_REACH {
            return Some(Part::FalloffLow);
        }
        if dh <= PIN_REACH {
            return Some(Part::FalloffHigh);
        }
        return None;
    }

    if pos.y >= well.top() - 2. && pos.y < ramp.bottom() - 2. {
        let xl = x_of(v.low);
        let xh = x_of(v.high);
        let dl = (pos.x - xl).abs();
        let dh = (pos.x - xh).abs();
        if dl <= HANDLE_REACH && dh <= HANDLE_REACH {
            if (dl - dh).abs() < 0.5 {
                let mid = (xl + xh) * 0.5;
                return Some(if pos.x <= mid { Part::Low } else { Part::High });
            }
            return Some(if dl <= dh { Part::Low } else { Part::High });
        }
        if dl <= HANDLE_REACH {
            return Some(Part::Low);
        }
        if dh <= HANDLE_REACH {
            return Some(Part::High);
        }
        if pos.x > xl && pos.x < xh {
            return Some(Part::Window);
        }
    }
    None
}

fn apply_drag(values: &mut RangeValues, start: RangeValues, part: Part, delta: f32, alt: bool) {
    match part {
        Part::Low => {
            if alt {
                let mid = (start.low + start.high) * 0.5;
                let max_half = mid.min(1. - mid);
                let half = ((start.high - start.low) * 0.5 - delta).clamp(0., max_half);
                values.low = mid - half;
                values.high = mid + half;
            } else {
                values.low = (start.low + delta).clamp(0., start.high);
            }
        }
        Part::High => {
            if alt {
                let mid = (start.low + start.high) * 0.5;
                let max_half = mid.min(1. - mid);
                let half = ((start.high - start.low) * 0.5 + delta).clamp(0., max_half);
                values.low = mid - half;
                values.high = mid + half;
            } else {
                values.high = (start.high + delta).clamp(start.low, 1.);
            }
        }
        Part::Window => {
            let d = delta.clamp(-start.low, 1. - start.high);
            values.low = start.low + d;
            values.high = start.high + d;
        }
        Part::FalloffLow => {
            let f = (start.falloff[0] - delta).clamp(0., 1.);
            values.falloff[0] = f;
            if alt {
                values.falloff[1] = f;
            }
        }
        Part::FalloffHigh => {
            let f = (start.falloff[1] + delta).clamp(0., 1.);
            values.falloff[1] = f;
            if alt {
                values.falloff[0] = f;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_well(
    painter: &egui::Painter,
    well: Rect,
    plot: Rect,
    ramp: Rect,
    v: RangeValues,
    cfg: &RangeBar<'_>,
    palette: &theme::Palette,
    x_of: &impl Fn(f32) -> f32,
    active: Option<Part>,
    focused: bool,
) {
    // 1. Recessed well background (matching histogram's crisp small radius).
    painter.rect_filled(well, radius::SMALL, palette.tone(Tone::WELL));

    // 2. Subtle quarter gridlines inside the plot area.
    let grid = Stroke::new(1., palette.tone(Tone::CARD));
    for i in 1..4 {
        let gx = x_of(i as f32 / 4.);
        painter.line_segment(
            [Pos2::new(gx, plot.top() + 1.), Pos2::new(gx, plot.bottom())],
            grid,
        );
    }

    // 3. Optional quiet histogram silhouette behind the trapezoid.
    if let Some(bins) = cfg.histogram
        && bins.len() >= 2
    {
        let fill = palette.tone(Tone::FIELD);
        let inset = plot.shrink2(Vec2::new(1., 1.));
        let last = (bins.len() - 1) as f32;
        let mut mesh = Mesh::default();
        for (i, &h) in bins.iter().enumerate() {
            let x = egui::lerp(inset.left()..=inset.right(), i as f32 / last);
            let y = inset.bottom() - h.clamp(0., 1.) * inset.height() * 0.85;
            let base = mesh.vertices.len() as u32;
            mesh.colored_vertex(Pos2::new(x, inset.bottom()), fill);
            mesh.colored_vertex(Pos2::new(x, y), fill);
            if i > 0 {
                mesh.add_triangle(base - 2, base - 1, base);
                mesh.add_triangle(base - 1, base, base + 1);
            }
        }
        painter.add(mesh);
    }

    // 4. Falloff trapezoid (exact linear weight curve).
    let top_y = plot.top() + 5.;
    let bot_y = plot.bottom();
    let y_of_w = |w: f32| egui::lerp(bot_y..=top_y, w.clamp(0., 1.));

    let x_ol = x_of(v.outer_low());
    let x_l = x_of(v.low);
    let x_h = x_of(v.high);
    let x_oh = x_of(v.outer_high());

    let y_ol = y_of_w(v.weight(v.outer_low()));
    let y_oh = y_of_w(v.weight(v.outer_high()));

    let text_color = palette.tone(Tone::TEXT);
    let plateau_alpha = if active == Some(Part::Window) { 56 } else { 38 };
    let ramp_top_alpha = if matches!(active, Some(Part::FalloffLow | Part::FalloffHigh)) {
        44
    } else {
        30
    };
    let plateau_fill = Color32::from_rgba_unmultiplied(
        text_color.r(),
        text_color.g(),
        text_color.b(),
        plateau_alpha,
    );
    let ramp_fill_top = Color32::from_rgba_unmultiplied(
        text_color.r(),
        text_color.g(),
        text_color.b(),
        ramp_top_alpha,
    );
    let ramp_fill_bot =
        Color32::from_rgba_unmultiplied(text_color.r(), text_color.g(), text_color.b(), 6);

    // Dim excluded regions slightly so the active tonal band stands out.
    let dim = Color32::from_black_alpha(52);
    if x_ol > plot.left() + 1. {
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(plot.left() + 1., plot.top() + 1.),
                Pos2::new(x_ol, bot_y),
            ),
            0.,
            dim,
        );
    }
    if x_oh < plot.right() - 1. {
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(x_oh, plot.top() + 1.),
                Pos2::new(plot.right() - 1., bot_y),
            ),
            0.,
            dim,
        );
    }

    // Left falloff fill.
    if x_l > x_ol {
        let mut mesh = Mesh::default();
        mesh.colored_vertex(Pos2::new(x_ol, bot_y), ramp_fill_bot);
        mesh.colored_vertex(Pos2::new(x_ol, y_ol), ramp_fill_bot);
        mesh.colored_vertex(Pos2::new(x_l, top_y), ramp_fill_top);
        mesh.colored_vertex(Pos2::new(x_l, bot_y), ramp_fill_top);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(mesh);
    }
    // Plateau fill.
    if x_h > x_l {
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(x_l, top_y), Pos2::new(x_h, bot_y)),
            0.,
            plateau_fill,
        );
    }
    // Right falloff fill.
    if x_oh > x_h {
        let mut mesh = Mesh::default();
        mesh.colored_vertex(Pos2::new(x_h, bot_y), ramp_fill_top);
        mesh.colored_vertex(Pos2::new(x_h, top_y), ramp_fill_top);
        mesh.colored_vertex(Pos2::new(x_oh, y_oh), ramp_fill_bot);
        mesh.colored_vertex(Pos2::new(x_oh, bot_y), ramp_fill_bot);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(mesh);
    }

    // Crisp trapezoid top polyline, including vertical drops when falloff is 0.
    let line_color = if active.is_some() {
        palette.tone(Tone::BRIGHT)
    } else {
        palette.tone(Tone::TEXT)
    };
    let mut poly = Vec::with_capacity(6);
    if x_l > x_ol {
        poly.push(Pos2::new(x_ol, y_ol));
    } else if v.low > 0. {
        poly.push(Pos2::new(x_l, bot_y));
    }
    poly.push(Pos2::new(x_l, top_y));
    if x_h > x_l {
        poly.push(Pos2::new(x_h, top_y));
    }
    if x_oh > x_h {
        poly.push(Pos2::new(x_oh, y_oh));
    } else if v.high < 1. {
        poly.push(Pos2::new(x_h, bot_y));
    }
    if poly.len() >= 2 {
        painter.line(poly, Stroke::new(1.5, line_color));
    }

    // 5. Bottom tonal ramp gradient strip, inset cleanly inside the border.
    let ramp_inner = Rect::from_min_max(
        Pos2::new(ramp.left() + 1., ramp.top()),
        Pos2::new(ramp.right() - 1., ramp.bottom() - 1.),
    );
    let mut mesh = Mesh::default();
    const STEPS: usize = 48;
    for k in 0..STEPS {
        let (a, b) = (k as f32 / STEPS as f32, (k + 1) as f32 / STEPS as f32);
        let xa = egui::lerp(ramp_inner.left()..=ramp_inner.right(), a);
        let xb = egui::lerp(ramp_inner.left()..=ramp_inner.right(), b);
        let ca = (cfg.ramp)(a);
        let cb = (cfg.ramp)(b);
        let first = mesh.vertices.len() as u32;
        mesh.colored_vertex(Pos2::new(xa, ramp_inner.top()), ca);
        mesh.colored_vertex(Pos2::new(xb, ramp_inner.top()), cb);
        mesh.colored_vertex(Pos2::new(xb, ramp_inner.bottom()), cb);
        mesh.colored_vertex(Pos2::new(xa, ramp_inner.bottom()), ca);
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first, first + 2, first + 3);
    }
    painter.add(mesh);

    // Hairline separating plot and ramp, plus outer well border.
    painter.line_segment(
        [
            Pos2::new(well.left() + 1., ramp.top()),
            Pos2::new(well.right() - 1., ramp.top()),
        ],
        Stroke::new(1., palette.tone(Tone::OUTLINE)),
    );
    painter.rect_stroke(
        well,
        radius::SMALL,
        Stroke::new(
            1.,
            palette.tone(if focused {
                Tone::OUTLINE_STRONG
            } else {
                Tone::OUTLINE
            }),
        ),
        StrokeKind::Inside,
    );

    // 6. Optional live tone probe needle from the photo.
    if let Some(probe) = cfg.probe {
        let px = x_of(probe);
        painter.line_segment(
            [
                Pos2::new(px, plot.top() + 2.),
                Pos2::new(px, ramp.bottom() - 1.),
            ],
            Stroke::new(1.25, palette.warning()),
        );
    }

    // 7. Upper range edge pill grips (`low` and `high`).
    paint_range_grip(
        painter,
        x_l,
        plot,
        palette,
        active == Some(Part::Low) || active == Some(Part::Window),
    );
    paint_range_grip(
        painter,
        x_h,
        plot,
        palette,
        active == Some(Part::High) || active == Some(Part::Window),
    );
}

fn paint_range_grip(
    painter: &egui::Painter,
    x: f32,
    plot: Rect,
    palette: &theme::Palette,
    lit: bool,
) {
    let center = Pos2::new(x, plot.center().y + 2.);
    let pill = Rect::from_center_size(center, Vec2::new(5., 20.));
    let fill = palette.tone(if lit { Tone::BRIGHT } else { Tone::TEXT });
    painter.rect_filled(pill.expand(1.), 3., palette.tone(Tone::DEEP));
    painter.rect_filled(pill, 2.5, fill);
    // Subtle center notch for tactile grip clarity.
    painter.line_segment(
        [
            Pos2::new(center.x, center.y - 4.),
            Pos2::new(center.x, center.y + 4.),
        ],
        Stroke::new(1., palette.tone(Tone::WELL)),
    );
}

fn paint_falloff_rail(
    painter: &egui::Painter,
    ramp: Rect,
    rail: Rect,
    v: RangeValues,
    palette: &theme::Palette,
    x_of: &impl Fn(f32) -> f32,
    active: Option<Part>,
) {
    paint_falloff_pin(
        painter,
        x_of(v.outer_low()),
        ramp.bottom(),
        rail,
        palette,
        active == Some(Part::FalloffLow),
    );
    paint_falloff_pin(
        painter,
        x_of(v.outer_high()),
        ramp.bottom(),
        rail,
        palette,
        active == Some(Part::FalloffHigh),
    );
}

fn paint_falloff_pin(
    painter: &egui::Painter,
    x: f32,
    ramp_bottom: f32,
    rail: Rect,
    palette: &theme::Palette,
    lit: bool,
) {
    let stroke_color = palette.tone(if lit { Tone::BRIGHT } else { Tone::TEXT });
    let fill_color = palette.tone(if lit { Tone::HOVER } else { Tone::FIELD });
    let tip = Pos2::new(x, rail.top());
    // Tiny connector tick up to the bottom of the ramp.
    painter.line_segment(
        [Pos2::new(x, ramp_bottom), tip],
        Stroke::new(1., stroke_color),
    );
    let bottom = (rail.top() + 9.).min(rail.bottom());
    let shoulder = rail.top() + 4.5;
    let half_w = 4.5;
    let pin = vec![
        tip,
        Pos2::new(x + half_w, shoulder),
        Pos2::new(x + half_w, bottom),
        Pos2::new(x - half_w, bottom),
        Pos2::new(x - half_w, shoulder),
    ];
    painter.add(Shape::convex_polygon(
        pin,
        fill_color,
        Stroke::new(1., stroke_color),
    ));
}

#[derive(Clone, Copy, Debug, Default)]
struct ScrubState {
    started: bool,
    active: bool,
    stopped: bool,
}

impl ScrubState {
    fn observe(&mut self, response: &egui::Response) {
        self.started |= response.drag_started();
        self.active |= response.dragged();
        self.stopped |= response.drag_stopped();
    }
}

fn readout_row(
    ui: &mut egui::Ui,
    well: Rect,
    values: &mut RangeValues,
    active: Option<Part>,
    palette: &theme::Palette,
    suppress: bool,
) -> ScrubState {
    let mut scrub = ScrubState::default();
    let row_rect = Rect::from_min_size(
        Pos2::new(well.left(), ui.cursor().top()),
        Vec2::new(well.width(), size::ROW),
    );
    ui.allocate_rect(row_rect, Sense::hover());

    let mut row_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(row_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row_ui.spacing_mut().item_spacing.x = space::XS;

    // Left group: Range [low] – [high]
    row_ui.label(
        egui::RichText::new("Range")
            .size(text::SMALL)
            .color(palette.tone(Tone::SECONDARY)),
    );
    let mut low_pct = pct(values.low);
    let low_resp = inline_number(
        &mut row_ui,
        "Range Low",
        &mut low_pct,
        0..=pct(values.high),
        active == Some(Part::Low) || active == Some(Part::Window),
        palette,
    );
    scrub.observe(&low_resp);
    if !suppress && low_resp.changed() {
        values.low = (low_pct as f32 / 100.).clamp(0., values.high);
    }
    row_ui.label(
        egui::RichText::new("–")
            .size(text::SMALL)
            .color(palette.tone(Tone::FAINT)),
    );
    let mut high_pct = pct(values.high);
    let high_resp = inline_number(
        &mut row_ui,
        "Range High",
        &mut high_pct,
        pct(values.low)..=100,
        active == Some(Part::High) || active == Some(Part::Window),
        palette,
    );
    scrub.observe(&high_resp);
    if !suppress && high_resp.changed() {
        values.high = (high_pct as f32 / 100.).clamp(values.low, 1.);
    }

    // Right group: Falloff [low] · [high]
    row_ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = space::XS;
        let mut fh_pct = pct(values.falloff[1]);
        let fh_resp = inline_number(
            ui,
            "Falloff High",
            &mut fh_pct,
            0..=100,
            active == Some(Part::FalloffHigh),
            palette,
        );
        scrub.observe(&fh_resp);
        if !suppress && fh_resp.changed() {
            values.falloff[1] = (fh_pct as f32 / 100.).clamp(0., 1.);
        }
        ui.label(
            egui::RichText::new("·")
                .size(text::SMALL)
                .color(palette.tone(Tone::FAINT)),
        );
        let mut fl_pct = pct(values.falloff[0]);
        let fl_resp = inline_number(
            ui,
            "Falloff Low",
            &mut fl_pct,
            0..=100,
            active == Some(Part::FalloffLow),
            palette,
        );
        scrub.observe(&fl_resp);
        if !suppress && fl_resp.changed() {
            values.falloff[0] = (fl_pct as f32 / 100.).clamp(0., 1.);
        }
        ui.label(
            egui::RichText::new("Falloff")
                .size(text::SMALL)
                .color(palette.tone(Tone::SECONDARY)),
        );
    });
    scrub
}

fn inline_number(
    ui: &mut egui::Ui,
    accessible_name: &str,
    value: &mut i32,
    range: std::ops::RangeInclusive<i32>,
    lit: bool,
    palette: &theme::Palette,
) -> egui::Response {
    ui.scope(|ui| {
        ui.style_mut().override_font_id = Some(FontId::proportional(text::SMALL));
        ui.spacing_mut().button_padding = Vec2::new(space::XXS, 0.);
        ui.spacing_mut().interact_size.y = size::ROW - 4.;
        let visuals = ui.visuals_mut();
        let fg = palette.tone(if lit { Tone::STRONG } else { Tone::SOFT });
        visuals.widgets.inactive.fg_stroke.color = fg;
        visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        visuals.widgets.inactive.bg_fill = Color32::TRANSPARENT;
        visuals.widgets.inactive.bg_stroke = Stroke::NONE;
        visuals.widgets.hovered.fg_stroke.color = palette.tone(Tone::STRONG);
        visuals.widgets.hovered.weak_bg_fill = palette.tone(Tone::RAISED);
        visuals.widgets.hovered.bg_stroke = Stroke::NONE;
        visuals.widgets.active.fg_stroke.color = palette.tone(Tone::BRIGHT);
        visuals.widgets.active.weak_bg_fill = palette.tone(Tone::FIELD);
        visuals.widgets.active.bg_stroke = Stroke::new(1., palette.tone(Tone::OUTLINE_STRONG));

        let response = ui.add_sized(
            Vec2::new(22., size::ROW - 4.),
            DragValue::new(value).range(range).speed(1.0),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::DragValue,
                ui.is_enabled(),
                accessible_name,
            )
        });
        response
    })
    .inner
}

fn pct(v: f32) -> i32 {
    (v.clamp(0., 1.) * 100.).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weight_matches_linear_trapezoid() {
        let v = RangeValues {
            low: 0.4,
            high: 0.8,
            falloff: [0.2, 0.1],
        };
        assert!(v.weight(0.2).abs() < 1e-6);
        assert!((v.weight(0.3) - 0.5).abs() < 1e-6);
        assert_eq!(v.weight(0.4), 1.);
        assert_eq!(v.weight(0.6), 1.);
        assert_eq!(v.weight(0.8), 1.);
        assert!((v.weight(0.85) - 0.5).abs() < 1e-6);
        assert!(v.weight(0.9).abs() < 1e-6);
    }

    #[test]
    fn drag_window_slides_without_squashing_width() {
        let start = RangeValues {
            low: 0.4,
            high: 0.7,
            falloff: [0.15, 0.1],
        };
        let mut v = start;
        apply_drag(&mut v, start, Part::Window, 0.5, false);
        assert!((v.high - 1.).abs() < 1e-6);
        assert!((v.low - 0.7).abs() < 1e-6);
        assert_eq!(v.falloff, start.falloff);
    }

    #[test]
    fn alt_drag_adjusts_range_and_falloff_symmetrically() {
        let start = RangeValues {
            low: 0.4,
            high: 0.6,
            falloff: [0.1, 0.0],
        };
        let mut v = start;
        apply_drag(&mut v, start, Part::High, 0.1, true);
        assert!((v.low - 0.3).abs() < 1e-6);
        assert!((v.high - 0.7).abs() < 1e-6);

        let mut f = start;
        apply_drag(&mut f, start, Part::FalloffLow, -0.05, true);
        assert!((f.falloff[0] - 0.15).abs() < 1e-6);
        assert!((f.falloff[1] - 0.15).abs() < 1e-6);
    }

    #[test]
    fn falloff_pins_do_not_collide_with_range_grips_at_zero_falloff() {
        let well = Rect::from_min_max(Pos2::new(10., 0.), Pos2::new(210., WELL_HEIGHT));
        let ramp = Rect::from_min_max(Pos2::new(10., PLOT_HEIGHT), Pos2::new(210., WELL_HEIGHT));
        let rail = Rect::from_min_max(
            Pos2::new(10., WELL_HEIGHT + RAIL_GAP),
            Pos2::new(210., WELL_HEIGHT + RAIL_GAP + RAIL_HEIGHT),
        );
        let x_of = |t: f32| egui::lerp(well.left()..=well.right(), t);
        let v = RangeValues {
            low: 0.5,
            high: 1.,
            falloff: [0., 0.],
        };
        let x_low = x_of(0.5);
        assert_eq!(
            hit_test(
                Pos2::new(x_low, PLOT_HEIGHT * 0.5),
                well,
                ramp,
                rail,
                v,
                &x_of
            ),
            Some(Part::Low)
        );
        assert_eq!(
            hit_test(
                Pos2::new(x_low, rail.center().y),
                well,
                ramp,
                rail,
                v,
                &x_of
            ),
            Some(Part::FalloffLow)
        );
    }

    #[test]
    fn readout_labels_and_numbers_share_a_vertical_middle() {
        use egui_kittest::kittest::Queryable;
        let values = RangeValues {
            low: 0.35,
            high: 0.72,
            falloff: [0.15, 0.12],
        };
        let step = StepName::default();
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, (values, step): &mut (RangeValues, StepName)| {
                ui.set_width(280.);
                let cfg = RangeBar {
                    label: "Luminance Range",
                    ramp: &luminance_ramp,
                    histogram: None,
                    probe: None,
                    end_labels: None,
                    defaults: RangeValues {
                        low: 0.5,
                        high: 1.,
                        falloff: [0.15, 0.],
                    },
                };
                range_bar(ui, step, values, &cfg);
            },
            (values, step),
        );
        h.run();
        let mid = |label: &str| h.get_by_label(label).rect().center().y;
        let range_y = mid("Range");
        let falloff_y = mid("Falloff");
        for name in ["Range Low", "Range High", "Falloff Low", "Falloff High"] {
            let y = mid(name);
            assert!(
                (y - range_y).abs() <= 1.5,
                "{name} center y={y} should align with Range y={range_y}"
            );
        }
        assert!(
            (falloff_y - range_y).abs() <= 1.0,
            "Falloff y={falloff_y} should align with Range y={range_y}"
        );
        assert_eq!(h.state().0.low, 0.35);
        assert!(h.state_mut().1.take().is_none());
    }

    #[test]
    fn dragging_clipped_falloff_pin_preserves_full_width() {
        let start = RangeValues {
            low: 0.2,
            high: 0.8,
            falloff: [0.8, 0.7],
        };
        let mut v = start;
        apply_drag(&mut v, start, Part::FalloffLow, 0.001, false);
        assert!((v.falloff[0] - 0.799).abs() < 1e-6);

        let mut u = start;
        apply_drag(&mut u, start, Part::FalloffHigh, -0.001, false);
        assert!((u.falloff[1] - 0.699).abs() < 1e-6);
    }

    #[test]
    fn escape_cancels_graph_drag_and_restores_values() {
        use egui_kittest::kittest::Queryable;
        let initial = RangeValues {
            low: 0.4,
            high: 0.8,
            falloff: [0.15, 0.],
        };
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, (values, step, cancelled): &mut (RangeValues, StepName, bool)| {
                crate::app::ui::widgets::take_slider_escape(ui.ctx());
                ui.set_width(212.);
                let cfg = RangeBar {
                    label: "Luminance Range",
                    ramp: &luminance_ramp,
                    histogram: None,
                    probe: None,
                    end_labels: None,
                    defaults: initial,
                };
                range_bar(ui, step, values, &cfg);
                *cancelled = crate::app::ui::widgets::slider_drag_cancelled(ui.ctx());
            },
            (initial, StepName::default(), false),
        );
        h.run();
        // Track spans PAD_X..=(212 - PAD_X) => 6..=206 (width 200), so low=0.4 is at x=86.
        let origin = h.get_by_label_contains("Luminance Range").rect().min;
        let low_pos = Pos2::new(origin.x + PAD_X + 0.4 * 200., origin.y + PLOT_HEIGHT * 0.5);
        h.input_mut()
            .events
            .push(egui::Event::PointerMoved(low_pos));
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: low_pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        let moved = Pos2::new(low_pos.x + 40., low_pos.y);
        h.input_mut().events.push(egui::Event::PointerMoved(moved));
        h.step();
        assert!(h.state().0.low > 0.55, "drag moved low");

        // Press Escape before releasing primary button.
        h.input_mut().events.push(egui::Event::Key {
            key: Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        assert_eq!(h.state().0, initial, "Escape restored starting range");
        assert!(h.state().2, "slider_drag_cancelled signalled edit session");
    }

    #[test]
    fn shift_and_alt_changes_mid_drag_do_not_jump_or_invert() {
        use egui_kittest::kittest::Queryable;
        let initial = RangeValues {
            low: 0.4,
            high: 0.6,
            falloff: [0.1, 0.],
        };
        let mut h = egui_kittest::Harness::new_ui_state(
            |ui, (values, step): &mut (RangeValues, StepName)| {
                ui.set_width(212.);
                let cfg = RangeBar {
                    label: "Luminance Range",
                    ramp: &luminance_ramp,
                    histogram: None,
                    probe: None,
                    end_labels: None,
                    defaults: initial,
                };
                range_bar(ui, step, values, &cfg);
            },
            (initial, StepName::default()),
        );
        h.run();
        let origin = h.get_by_label_contains("Luminance Range").rect().min;
        // Track width = 200; low=0.4 is at x = origin.x + 6 + 80.
        let start_pos = Pos2::new(origin.x + PAD_X + 0.4 * 200., origin.y + PLOT_HEIGHT * 0.5);
        h.input_mut()
            .events
            .push(egui::Event::ModifiersChanged(egui::Modifiers::ALT));
        h.input_mut()
            .events
            .push(egui::Event::PointerMoved(start_pos));
        h.input_mut().events.push(egui::Event::PointerButton {
            pos: start_pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::ALT,
        });
        h.step();

        // Alt-drag Low right by 0.1 (20 px) -> collapses [0.4, 0.6] to [0.5, 0.5].
        let collapsed = Pos2::new(start_pos.x + 20., start_pos.y);
        h.input_mut()
            .events
            .push(egui::Event::PointerMoved(collapsed));
        h.step();
        assert!((h.state().0.low - 0.5).abs() < 1e-3);
        assert!((h.state().0.high - 0.5).abs() < 1e-3);

        // Release Alt and drag further right by 10 px -> must stay clamped at [0.5, 0.5], never invert.
        h.input_mut()
            .events
            .push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        let past = Pos2::new(collapsed.x + 10., start_pos.y);
        h.input_mut().events.push(egui::Event::PointerMoved(past));
        h.step();
        assert!(h.state().0.low <= h.state().0.high);
        assert!((h.state().0.low - 0.5).abs() < 1e-3);
        assert!((h.state().0.high - 0.5).abs() < 1e-3);

        // Drag left by 20 px -> low moves to 0.4; pressing Shift without moving must not jump.
        let left = Pos2::new(past.x - 20., start_pos.y);
        h.input_mut().events.push(egui::Event::PointerMoved(left));
        h.step();
        let before_shift = h.state().0.low;
        h.input_mut()
            .events
            .push(egui::Event::ModifiersChanged(egui::Modifiers::SHIFT));
        h.step();
        assert!(
            (h.state().0.low - before_shift).abs() < 1e-6,
            "pressing Shift mid-drag must not jump"
        );
    }

    #[test]
    fn numeric_readout_steps_from_even_values_with_keyboard_and_accesskit() {
        use egui_kittest::kittest::Queryable;
        let initial = RangeValues {
            low: 0.50,
            high: 0.80,
            falloff: [0.10, 0.10],
        };
        let mut h = egui_kittest::Harness::builder()
            .with_size(Vec2::new(260., 120.))
            .build_ui_state(
                move |ui, (values, step): &mut (RangeValues, StepName)| {
                    ui.set_width(200. + 2. * PAD_X);
                    let cfg = RangeBar {
                        label: "Luminance Range",
                        ramp: &luminance_ramp,
                        histogram: None,
                        probe: None,
                        end_labels: None,
                        defaults: initial,
                    };
                    range_bar(ui, step, values, &cfg);
                },
                (initial, StepName::default()),
            );
        h.run();

        // Click the Range Low DragValue (at even value 50) to enter keyboard
        // editing, then press Up and Down.
        h.get_by_label("Range Low").click();
        h.run_steps(2);
        h.key_press(Key::ArrowUp);
        h.run_steps(2);
        assert!(
            (h.state().0.low - 0.51).abs() < 1e-4,
            "ArrowUp from even value 50 should step to 51, got {}",
            h.state().0.low
        );
        h.key_press(Key::ArrowDown);
        h.run_steps(2);
        h.key_press(Key::ArrowDown);
        h.run_steps(2);
        assert!(
            (h.state().0.low - 0.49).abs() < 1e-4,
            "ArrowDown from 51 twice should step to 49, got {}",
            h.state().0.low
        );
    }

    #[test]
    fn arrow_keys_keep_focus_on_range_bar_beside_another_focusable_widget() {
        use egui_kittest::kittest::Queryable;
        let initial = RangeValues {
            low: 0.40,
            high: 0.70,
            falloff: [0.10, 0.10],
        };
        let mut h = egui_kittest::Harness::builder()
            .with_size(Vec2::new(500., 120.))
            .build_ui_state(
                move |ui, (values, step): &mut (RangeValues, StepName)| {
                    ui.horizontal(|ui| {
                        // A focusable neighbour to the left, like Develop's photo
                        // viewport beside the Masking drawer.
                        let (_, vp) =
                            ui.allocate_exact_size(Vec2::new(200., 100.), Sense::click_and_drag());
                        vp.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::Other,
                                true,
                                "Photo viewport",
                            )
                        });
                        ui.vertical(|ui| {
                            ui.set_width(200. + 2. * PAD_X);
                            let cfg = RangeBar {
                                label: "Luminance Range",
                                ramp: &luminance_ramp,
                                histogram: None,
                                probe: None,
                                end_labels: None,
                                defaults: initial,
                            };
                            range_bar(ui, step, values, &cfg);
                        });
                    });
                },
                (initial, StepName::default()),
            );
        h.run();

        h.get_by_label_contains("Luminance Range:").focus();
        h.run_steps(2);
        assert!(has_focus(&h.ctx));

        h.key_press(Key::ArrowLeft);
        h.run_steps(2);
        assert!(
            has_focus(&h.ctx),
            "ArrowLeft must keep keyboard focus on RangeBar instead of moving it to the neighbour"
        );
        h.key_press(Key::ArrowLeft);
        h.run_steps(2);
        assert!(has_focus(&h.ctx));
        assert!(
            (h.state().0.low - 0.38).abs() < 1e-4 && (h.state().0.high - 0.68).abs() < 1e-4,
            "two ArrowLeft presses should nudge twice, got ({}, {})",
            h.state().0.low,
            h.state().0.high
        );
    }
}
