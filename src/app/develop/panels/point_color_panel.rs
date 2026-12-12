//! The Color Mixer's Point Color tab: the dropper and up to eight swatches; then
//! the selected swatch's Range, its hue, saturation and luminance ranges and
//! Visualize Range, which choose the colors it takes; then under Adjust its
//! shifts and Variance. Each gesture is one History step.
use crate::app::develop::panels::inspector::{subheading, subheading_tool_rect, switch_row};
use crate::app::develop::state::{PointColorView, Tool, ViewState};
use crate::app::develop::step_name::StepName;
use crate::app::ui::design::{Tone, radius, role, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{
    TRACK_HEIGHT, TRACK_INSET, TRACK_TARGET, control_radius, set_edit_context, slider_with,
    target_track_width,
};
use crate::model::point_color::{Handle, MAX_SWATCHES, PointColor, Range};
use crate::model::recipe::Recipe;
use crate::{
    app::Module,
    develop::point_color::{PointColors, add_sample},
};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use rawmakase_cancel::Cancel;

impl crate::app::Editor {
    /// Whether Point Color's tab is where the photo is edited: Develop (not Before), a
    /// color photo with the current process, and the Color Mixer on its Point Color
    /// tab.
    pub(in crate::app) fn point_color_tab_shown(&self) -> bool {
        let r = self.core.document.edit.recipe();
        self.core.module == Module::Develop
            && !self.view.compare.before_only()
            && self.view.mixer_tab == crate::app::develop::state::MixerTab::PointColor
            && r.treatment() == crate::model::recipe::Treatment::Color
    }
    /// Point Color's dropper at (`u`, `v`) of the shown photo: samples the color there
    /// off the UI thread (the render it needs can take a while on a large photo); the
    /// sample arrives as [`Event::PointColorSample`]. Ignored while one is running.
    ///
    /// [`Event::PointColorSample`]: crate::app::worker::Event::PointColorSample
    pub(in crate::app) fn start_point_color_sample(&mut self, u: f32, v: f32) {
        let Some(im) = self.core.document.full().cloned() else {
            return;
        };
        if self.core.document.point_color_pick.is_running() {
            return;
        }
        let (generation, cancel) = self.core.document.point_color_pick.start();
        let id = self.core.document.load_id();
        let sampled = self.core.document.edit.recipe().clone();
        let on_panic = sampled.clone();
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                let result = crate::develop::quality::point_color_pick(
                    &im,
                    &sampled,
                    u,
                    v,
                    Cancel::new(&cancel),
                )
                .map_err(|e| format!("Cannot sample a color: {e:#}"));
                let _ = tx.send(crate::app::worker::Event::PointColorSample {
                    id,
                    generation,
                    sampled: Box::new(sampled),
                    result,
                });
            },
            // A panic still sends a result, so the dropper does not wait for it.
            move |tx, _| {
                let _ = tx.send(crate::app::worker::Event::PointColorSample {
                    id,
                    generation,
                    sampled: Box::new(on_panic),
                    result: Err("Cannot sample a color: sampling failed unexpectedly".to_owned()),
                });
            },
        );
    }

    /// Adds the sampled swatch as one History step, selects it and puts the dropper
    /// away; or says why not. A sample of a photo edited since is dropped.
    pub(in crate::app) fn point_color_sample_ready(
        &mut self,
        sampled: &Recipe,
        result: Result<[f32; 3], String>,
    ) {
        self.core.document.point_color_pick.invalidate();
        // The dropper was put away meanwhile (another tab or module, or clicked off).
        if !self.view.is(Tool::PointColor) || !self.point_color_tab_shown() {
            return;
        }
        if *sampled != *self.core.document.edit.recipe() {
            self.core
                .messages
                .warn("The photo changed while sampling; pick the color again");
            return;
        }
        let source = match result {
            Ok(source) => source,
            Err(e) => {
                self.core.messages.fail(e);
                return;
            }
        };
        // A drag still under way is recorded first, so undoing it keeps the swatch.
        if self.core.document.edit.history().in_gesture() {
            self.finish_gesture();
        }
        let mut swatches = self.core.document.edit.recipe().point_colors.clone();
        match add_sample(&mut swatches, source) {
            Ok(i) => {
                // Selected, with the dropper put away, before the render is
                // scheduled: Visualize Range shows the new swatch.
                self.view.point_color.selected = Some(i);
                self.view.set_tool(Tool::None);
                let step = crate::app::history::Step::new("Point Color", "Add Swatch");
                self.change_edit(Some(step), |r| r.point_colors = swatches);
            }
            Err(refusal) => self.core.messages.warn(refusal.message()),
        }
    }
}

/// The tab's contents. `list` is the photo's swatches.
pub(in crate::app) fn point_color_panel(
    ui: &mut egui::Ui,
    step: &mut StepName,
    list: &mut Vec<PointColor>,
    view: &mut ViewState,
) {
    set_edit_context(ui, "Point Color");
    let pc = &mut view.point_color;
    pc.selected = pc.selected.filter(|i| *i < list.len());
    let picking = view.tool() == Tool::PointColor;
    if swatch_row(ui, step, list, &mut view.point_color, picking) {
        view.toggle(Tool::PointColor);
    }
    let pc = &mut view.point_color;
    let Some(i) = pc.selected else {
        hint(ui, "Click the dropper, then a color in the photo");
        return;
    };
    let swatch = &mut list[i];
    ui.push_id(("point-color", i), |ui| {
        // Choosing which colors the swatch takes comes first, beside the
        // swatches it refines; what it does to them comes under Adjust.
        slider_with(
            ui,
            step,
            "Range",
            &mut swatch.range,
            0. ..=1.,
            0.5,
            None,
            None,
        );
        disclosure(ui, &mut pc.ranges, swatch);
        if pc.ranges {
            ranges(ui, step, swatch);
        }
        switch_row(
            ui,
            &mut pc.visualize,
            "Visualize Range",
            "Show the colors this swatch selects; everything else turns gray",
        );
        let heading = subheading(ui, "Adjust");
        comparison(ui, subheading_tool_rect(heading), swatch);
        for (c, name) in ["Hue Shift", "Sat Shift", "Lum Shift"]
            .into_iter()
            .enumerate()
        {
            let rail = shift_rail(swatch, c);
            slider_with(
                ui,
                step,
                name,
                &mut swatch.shift[c],
                -1. ..=1.,
                0.,
                None,
                Some(rail),
            );
        }
        slider_with(
            ui,
            step,
            "Variance",
            &mut swatch.variance,
            -1. ..=1.,
            0.,
            None,
            None,
        );
    });
}

/// The rail of shift `c` (hue, saturation, luminance): the sampled color as
/// the swatch turns it at either end of the slider with no other shift, so the
/// rail shows what that slider alone does and its middle is the sampled color.
fn shift_rail(swatch: &PointColor, c: usize) -> (Color32, Color32) {
    let source = swatch.source_prophoto();
    [-1., 1.]
        .map(|end| {
            let mut moved = *swatch;
            moved.shift[c] = end;
            display(
                PointColors::new(std::slice::from_ref(&moved))
                    .map_or(source, |op| op.apply_prophoto(source)),
            )
        })
        .into()
}

/// The dropper and the swatches. The swatches sit on a track centred on the
/// column, as the Color Mixer's colors and the Tone Curve's curves do, and the
/// dropper sits just before the track, as the Tone Curve's targeted tool does.
/// Returns whether the dropper was clicked.
fn swatch_row(
    ui: &mut egui::Ui,
    step: &mut StepName,
    list: &mut Vec<PointColor>,
    pc: &mut PointColorView,
    picking: bool,
) -> bool {
    /// The dropper's side, as the Tone Curve's targeted tool's.
    const BUTTON: f32 = 22.;
    let palette = theme::palette(ui.ctx());
    let (row, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), TRACK_HEIGHT),
        Sense::hover(),
    );
    // The dots' middle line, not the track's, which also has room for marks
    // under them.
    let middle = row.top() + TRACK_INSET + TRACK_TARGET.x / 2.;
    // Centred on the column; where the panel is narrow the track moves right to
    // leave the dropper room on the column's left edge, and narrows its cells
    // if it still doesn't fit.
    let full = target_track_width(MAX_SWATCHES);
    let track_left = (row.center().x - full / 2.).max(row.left() + BUTTON + space::S);
    let track = Rect::from_min_size(
        Pos2::new(track_left, row.top()),
        Vec2::new(full.min(row.right() - track_left), TRACK_HEIGHT),
    );
    let pitch = (track.width() - 2. * TRACK_INSET) / MAX_SWATCHES as f32;
    ui.painter().rect_filled(
        track,
        control_radius(track.height()),
        palette.tone(Tone::CARD),
    );
    let dropper = Rect::from_center_size(
        Pos2::new(track.left() - space::S - BUTTON / 2., middle),
        Vec2::splat(BUTTON),
    );
    let response = ui.interact(dropper, ui.id().with("point-color-dropper"), Sense::click());
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            enabled,
            picking,
            "Point Color dropper",
        )
    });
    if picking || response.hovered() {
        ui.painter().rect_filled(
            dropper,
            radius::CONTROL,
            palette.tone(if picking {
                Tone::PRESSED
            } else {
                Tone::OUTLINE
            }),
        );
    }
    let strong = picking || response.hovered();
    crate::app::ui::icons::paint_at(
        ui.painter(),
        crate::app::ui::icons::Icon::Eyedropper,
        dropper.center(),
        14.,
        palette.tone(if strong { Tone::STRONG } else { Tone::LABEL }),
    );
    let toggle = response
        .on_hover_text("Point Color dropper: click a color in the photo to add a swatch")
        .clicked();
    let mut delete = None;
    for slot in 0..MAX_SWATCHES {
        let center = Pos2::new(
            track.left() + TRACK_INSET + pitch * (slot as f32 + 0.5),
            middle,
        );
        // The Color Mixer's sizes: a 5 pt dot, ringed at 8.5 pt when chosen.
        let Some(swatch) = list.get(slot) else {
            ui.painter()
                .circle_stroke(center, 4.5, Stroke::new(1., palette.tone(Tone::HOVER)));
            continue;
        };
        let rect = Rect::from_center_size(center, Vec2::new(pitch, TRACK_TARGET.y));
        let response = ui.interact(rect, ui.id().with(("swatch", slot)), Sense::click());
        let is_selected = pc.selected == Some(slot);
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::RadioButton,
                enabled,
                is_selected,
                format!("Swatch {}", slot + 1),
            )
        });
        let color = display(swatch.source_prophoto());
        ui.painter().circle_filled(center, 5., color);
        if is_selected {
            ui.painter()
                .circle_stroke(center, 8.5, Stroke::new(1.5, color.gamma_multiply(0.7)));
        }
        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            pc.selected = Some(slot);
        }
        response.context_menu(|ui| {
            if ui.button("Delete Swatch").clicked() {
                delete = Some(Some(slot));
                ui.close();
            }
            if ui.button("Delete All Swatches").clicked() {
                delete = Some(None);
                ui.close();
            }
        });
    }
    match delete {
        Some(Some(slot)) => {
            list.remove(slot);
            pc.selected = (!list.is_empty()).then(|| slot.min(list.len() - 1));
            step.name("Point Color".into(), "Delete Swatch".into());
        }
        Some(None) => {
            list.clear();
            pc.selected = None;
            step.name("Point Color".into(), "Delete All Swatches".into());
        }
        None => {}
    }
    toggle
}

/// The sampled color beside the color the swatch turns it into, as a small
/// chip centred in `slot`, the end of the Adjust caption's row.
fn comparison(ui: &mut egui::Ui, slot: Rect, swatch: &PointColor) {
    let rect = Rect::from_min_max(
        Pos2::new(slot.right() - 36., slot.center().y - 6.),
        Pos2::new(slot.right(), slot.center().y + 6.),
    );
    let source = swatch.source_prophoto();
    let adjusted = PointColors::new(std::slice::from_ref(swatch))
        .map_or(source, |op| op.apply_prophoto(source));
    let (left, right) = rect.split_left_right_at_fraction(0.5);
    let r = radius::SMALL as u8;
    ui.painter().rect_filled(
        left,
        egui::CornerRadius {
            nw: r,
            sw: r,
            ne: 0,
            se: 0,
        },
        display(source),
    );
    ui.painter().rect_filled(
        right,
        egui::CornerRadius {
            nw: 0,
            sw: 0,
            ne: r,
            se: r,
        },
        display(adjusted),
    );
    ui.interact(rect, ui.id().with("comparison"), Sense::hover())
        .on_hover_text("The sampled color, and the color the swatch turns it into");
}

/// The Hue, Saturation and Luminance ranges, as four points each.
fn ranges(ui: &mut egui::Ui, step: &mut StepName, swatch: &mut PointColor) {
    let [h, s, v] = swatch.source;
    let hue = h / 6. * std::f32::consts::TAU;
    let window = crate::develop::point_color::HUE_WINDOW;
    range_points(ui, step, swatch, Range::Hue, &|t| {
        hsv(hue + (t - 0.5) * 2. * window, s.max(0.5), v.max(0.5))
    });
    range_points(ui, step, swatch, Range::Saturation, &|t| {
        hsv(hue, t, v.max(0.5))
    });
    range_points(ui, step, swatch, Range::Luminance, &|t| {
        hsv(hue, s, crate::color::srgb_decode(t))
    });
}

/// One range: a gradient rail with the outer and inner points as handles. Dragging
/// moves the nearest handle between its neighbours; double-clicking resets it.
fn range_points(
    ui: &mut egui::Ui,
    step: &mut StepName,
    swatch: &mut PointColor,
    range: Range,
    color: &dyn Fn(f32) -> Color32,
) {
    let palette = theme::palette(ui.ctx());
    let before = swatch.range_points(range);
    let label = range.label();
    ui.push_id(label, |ui| {
        // On the label column: the caption ends short of it and the rail
        // starts past it, as a control row's control does.
        let column = crate::app::ui::widgets::label_column(ui);
        let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.), Sense::hover());
        ui.painter().text(
            Pos2::new(
                row.left() + column - crate::app::ui::widgets::LABEL_GAP,
                row.center().y,
            ),
            egui::Align2::RIGHT_CENTER,
            label,
            egui::FontId::proportional(text::SMALL),
            palette.tone(Tone::SOFT),
        );
        let area = Rect::from_min_max(
            Pos2::new(
                row.left() + crate::app::ui::widgets::control_left(ui),
                row.top(),
            ),
            row.max,
        );
        let rail = Rect::from_min_max(
            Pos2::new(area.left() + 5., area.center().y - 3.),
            Pos2::new(area.right() - 9., area.center().y + 3.),
        );
        let x = |t: f32| egui::lerp(rail.left()..=rail.right(), t);
        let mut mesh = egui::Mesh::default();
        const STEPS: usize = 32;
        for k in 0..STEPS {
            let (a, b) = (k as f32 / STEPS as f32, (k + 1) as f32 / STEPS as f32);
            let first = mesh.vertices.len() as u32;
            mesh.colored_vertex(Pos2::new(x(a), rail.top()), color(a));
            mesh.colored_vertex(Pos2::new(x(b), rail.top()), color(b));
            mesh.colored_vertex(Pos2::new(x(b), rail.bottom()), color(b));
            mesh.colored_vertex(Pos2::new(x(a), rail.bottom()), color(a));
            mesh.add_triangle(first, first + 1, first + 2);
            mesh.add_triangle(first, first + 2, first + 3);
        }
        ui.painter().add(mesh);
        let response = ui.interact(area, ui.id().with("rail"), Sense::click_and_drag());
        let active = ui.id().with("active");
        if response.double_clicked() {
            swatch.reset_points(range);
        } else if let Some(p) = response.interact_pointer_pos() {
            let t = egui::remap_clamp(p.x, rail.left()..=rail.right(), 0. ..=1.);
            if response.drag_started() || response.clicked() {
                // A range whose points aren't in order offers no handle.
                let handle = swatch.nearest_handle(range, t);
                ui.data_mut(|d| match handle {
                    Some(handle) => {
                        d.insert_temp(active, handle);
                    }
                    None => d.remove::<Handle>(active),
                });
            }
            if (response.dragged() || response.clicked())
                && let Some(handle) = ui.data(|d| d.get_temp::<Handle>(active))
            {
                swatch.move_handle(range, handle, t);
            }
        }
        let points = swatch.range_points(range);
        let shape = [
            Pos2::new(x(points[0]), rail.bottom() + 5.),
            Pos2::new(x(points[1]), rail.top() - 5.),
            Pos2::new(x(points[2]), rail.top() - 5.),
            Pos2::new(x(points[3]), rail.bottom() + 5.),
        ];
        ui.painter()
            .line(shape.to_vec(), Stroke::new(1., palette.tone(Tone::TEXT)));
        for (k, t) in points.iter().enumerate() {
            let c = Pos2::new(x(*t), rail.bottom() + 6.);
            let triangle = vec![c, c + Vec2::new(-4., 6.), c + Vec2::new(4., 6.)];
            let inner = k == 1 || k == 2;
            ui.painter().add(egui::Shape::convex_polygon(
                triangle,
                if inner {
                    palette.tone(Tone::TEXT)
                } else {
                    palette.tone(Tone::FIELD)
                },
                Stroke::new(1., palette.tone(Tone::TEXT)),
            ));
        }
        response.on_hover_text("Drag the outer or inner points · double-click to reset");
    });
    let points = swatch.range_points(range);
    if points != before {
        let named = crate::app::history::point_color_range_step(range, points);
        step.name(named.name, named.value);
    }
}

/// The row that opens and closes the Hue, Sat and Lum ranges: "Ranges" where a
/// control's label sits, a chevron at the row's end that says whether they're
/// open, and the whole row a click target. The ranges start folded, as fine
/// tuning of Range, but a swatch whose ranges differ from a new sample's has
/// the panels' edited dot after the caption, so folding them hides no edit.
fn disclosure(ui: &mut egui::Ui, open: &mut bool, swatch: &PointColor) {
    let palette = theme::palette(ui.ctx());
    let (row, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.), Sense::click());
    let response = response
        .on_hover_text("Hue, Sat and Lum Range: the colors this swatch takes, in detail")
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hovered = response.hovered();
    let caption = ui.painter().layout_no_wrap(
        "Ranges".to_owned(),
        role::CONTROL_LABEL.font(),
        palette.tone(if hovered {
            Tone::TEXT
        } else {
            role::CONTROL_LABEL.tone
        }),
    );
    let caption_rect = Rect::from_min_size(
        Pos2::new(row.left(), row.center().y - caption.size().y / 2.),
        caption.size(),
    );
    ui.painter()
        .galley(caption_rect.min, caption, palette.tone(Tone::TEXT));
    let fresh = PointColor::sampled(swatch.source);
    let edited = [Range::Hue, Range::Saturation, Range::Luminance]
        .into_iter()
        .any(|r| swatch.range_points(r) != fresh.range_points(r));
    if edited {
        let dot = Pos2::new(caption_rect.right() + space::S + 3., row.center().y);
        ui.painter().circle_filled(dot, 3., palette.accent());
    }
    // On the column's right edge, as the section headers' chevrons are.
    crate::app::ui::icons::paint_at(
        ui.painter(),
        if *open {
            crate::app::ui::icons::Icon::ChevronDown
        } else {
            crate::app::ui::icons::Icon::ChevronRight
        },
        Pos2::new(row.right() - 6., row.center().y),
        12.,
        palette.tone(if hovered { Tone::TEXT } else { Tone::SOFT }),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, *open, "Ranges")
    });
    if response.clicked() {
        *open = !*open;
    }
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .size(text::SMALL)
                .color(theme::palette(ui.ctx()).tone(Tone::SECONDARY)),
        )
        .wrap(),
    );
}

/// HSV of linear ProPhoto RGB (hue in radians) as a display color.
fn hsv(h: f32, s: f32, v: f32) -> Color32 {
    display(crate::color::hsv::hsv_to_rgb(h, s, v))
}

/// Linear ProPhoto RGB as an sRGB display color.
fn display(p: [f32; 3]) -> Color32 {
    let rgb = crate::develop::mul(crate::camera_profiles::PRO_TO_RGB, p)
        .map(|v| (crate::develop::srgb_encode(v.clamp(0., 1.)) * 255.).round() as u8);
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

#[cfg(test)]
#[path = "point_color_panel_editor_tests.rs"]
mod editor_tests;
