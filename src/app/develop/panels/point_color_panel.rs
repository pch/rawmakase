//! The Color Mixer's Point Color tab: the dropper, up to eight swatches, the selected
//! swatch's shifts, Variance, Range and hue, saturation and luminance ranges, and
//! Visualize Range. Each gesture is one History step. A mask's Point Color section
//! (`tools::mask_point_color`) shows the same panel for its own swatches.
use crate::app::develop::state::{PointColorView, Tool};
use crate::app::develop::step_name::StepName;
use crate::app::ui::design::{Tone, radius, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::{SLIDER_GAP, SLIDER_LABEL, set_edit_context, slider_with};
use crate::model::masks::MaskId;
use crate::model::point_color::{Handle, MAX_SWATCHES, PointColor, Range};
use crate::model::recipe::Recipe;
use crate::{
    app::Module,
    develop::point_color::{PointColors, add_sample},
};
use eframe::egui::{self, Color32, CursorIcon, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use rawmakase_cancel::Cancel;

impl crate::app::Editor {
    /// Whether Point Color's tab is where the photo is edited: Develop (not Before),
    /// Edit sliders showing (not Presets / Looks / History, nor a tool's drawer) on the
    /// Color edit category, a color photo with the current process, and the Color Mixer on
    /// its Point Color tab.
    pub(in crate::app) fn point_color_tab_shown(&self) -> bool {
        let r = self.core.document.edit.recipe();
        self.core.module == Module::Develop
            && !self.view.compare.before_only()
            && !self
                .core
                .panels
                .of(Module::Develop)
                .shown(crate::app::shell::panels::WorkspacePanel::Presets)
            && !crate::app::develop::panels::inspector::has_drawer(self.view.tool())
            && self.core.panels.edit_category == crate::model::panels::EditCategory::Color
            && self.view.mixer_tab == crate::app::develop::state::MixerTab::PointColor
            && r.treatment() == crate::model::recipe::Treatment::Color
    }
    /// Whether the dropper that adds swatches to `mask`, or to the photo's list, is out
    /// where its panel shows.
    fn point_color_dropper_out(&self, mask: Option<MaskId>) -> bool {
        match mask {
            Some(_) => {
                self.point_color_pick_mask().is_some()
                    && self.view.masking.point_color_pick() == mask
            }
            None => self.view.is(Tool::PointColor) && self.point_color_tab_shown(),
        }
    }
    /// Whether the photo's Point Color dropper or a mask's is out.
    pub(in crate::app) fn samples_point_color(&self) -> bool {
        self.point_color_dropper_out(None) || self.point_color_pick_mask().is_some()
    }
    /// The Point Color dropper that is out, at (`u`, `v`) of the shown photo: samples the
    /// color there off the UI thread (the render it needs can take a while on a large
    /// photo), as the photo's next swatch or the mask's sees it; the sample arrives as
    /// [`Event::PointColorSample`]. Ignored while one is running.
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
        let index = self.point_color_pick_mask();
        let mask = index.and(self.view.masking.point_color_pick());
        let sampled = self.core.document.edit.recipe().clone();
        let on_panic = sampled.clone();
        crate::app::task::spawn(
            self.core.tx.clone(),
            self.core.wake.clone(),
            move |tx| {
                use crate::develop::quality::{mask_point_color_pick, point_color_pick};
                let cancel = Cancel::new(&cancel);
                let result = match index {
                    Some(m) => mask_point_color_pick(&im, &sampled, m, u, v, cancel),
                    None => point_color_pick(&im, &sampled, u, v, cancel),
                }
                .map_err(|e| format!("Cannot sample a color: {e:#}"));
                let _ = tx.send(crate::app::worker::Event::PointColorSample {
                    id,
                    generation,
                    mask,
                    sampled: Box::new(sampled),
                    result,
                });
            },
            // A panic still sends a result, so the dropper does not wait for it.
            move |tx, _| {
                let _ = tx.send(crate::app::worker::Event::PointColorSample {
                    id,
                    generation,
                    mask,
                    sampled: Box::new(on_panic),
                    result: Err("Cannot sample a color: sampling failed unexpectedly".to_owned()),
                });
            },
        );
    }

    /// Adds the sampled swatch to `mask`'s list, or the photo's, as one History step,
    /// selects it and puts the dropper away; or says why not. A sample of a photo edited
    /// since is dropped.
    pub(in crate::app) fn point_color_sample_ready(
        &mut self,
        mask: Option<MaskId>,
        sampled: &Recipe,
        result: Result<[f32; 3], String>,
    ) {
        self.core.document.point_color_pick.invalidate();
        // The dropper was put away meanwhile (another tab, mask or module, or clicked
        // off).
        if !self.point_color_dropper_out(mask) {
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
        let recipe = self.core.document.edit.recipe();
        let index = mask.and_then(|id| self.core.document.edit.mask_index(id));
        let (mut swatches, name) = match index {
            Some(m) => (
                recipe.masks[m].point_colors.clone(),
                crate::app::develop::tools::mask_point_color::step_name(
                    &crate::model::masks::display_name(&recipe.masks, m),
                ),
            ),
            None => (recipe.point_colors.clone(), "Point Color".to_owned()),
        };
        match add_sample(&mut swatches, source) {
            Ok(i) => {
                // Selected, with the dropper put away, before the render is
                // scheduled: Visualize Range shows the new swatch.
                let step = crate::app::history::Step::new(name, "Add Swatch");
                match index {
                    // Masking stays open.
                    Some(m) => {
                        self.view.masking.point_color_view.selected = Some(i);
                        self.view.masking.put_eyedropper_away();
                        self.change_edit(Some(step), |r| r.masks[m].point_colors = swatches);
                    }
                    None => {
                        self.view.point_color.selected = Some(i);
                        self.view.set_tool(Tool::None);
                        self.change_edit(Some(step), |r| r.point_colors = swatches);
                    }
                }
            }
            Err(refusal) => self.core.messages.warn(refusal.message()),
        }
    }
}

/// The panel's contents for the swatches in `list`, the photo's or a mask's. `name` is
/// what its History steps start with, and `picking` whether its dropper is out. Returns
/// whether the dropper was clicked.
pub(in crate::app) fn point_color_panel(
    ui: &mut egui::Ui,
    step: &mut StepName,
    list: &mut Vec<PointColor>,
    pc: &mut PointColorView,
    name: &str,
    picking: bool,
) -> bool {
    set_edit_context(ui, name);
    pc.selected = pc.selected.filter(|i| *i < list.len());
    let dropper_clicked = swatch_row(ui, step, list, pc, name, picking);
    let Some(i) = pc.selected else {
        hint(ui, "Click the dropper, then a color in the photo");
        return dropper_clicked;
    };
    let swatch = &mut list[i];
    comparison(ui, swatch);
    ui.push_id(("point-color", i), |ui| {
        for (c, name) in ["Hue Shift", "Sat Shift", "Lum Shift"]
            .into_iter()
            .enumerate()
        {
            slider_with(
                ui,
                step,
                name,
                &mut swatch.shift[c],
                -1. ..=1.,
                0.,
                None,
                None,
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
        disclosure(ui, &mut pc.ranges);
        if pc.ranges {
            ranges(ui, step, swatch, name);
            ui.add_space(space::XS);
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut pc.visualize, "Visualize Range")
                .on_hover_text("Show the colors this swatch selects; everything else turns gray");
        });
    });
    dropper_clicked
}

/// The dropper and the swatches. Returns whether the dropper was clicked.
fn swatch_row(
    ui: &mut egui::Ui,
    step: &mut StepName,
    list: &mut Vec<PointColor>,
    pc: &mut PointColorView,
    name: &str,
    picking: bool,
) -> bool {
    let palette = theme::palette(ui.ctx());
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.), Sense::hover());
    let dropper = Rect::from_center_size(
        Pos2::new(row.left() + 13., row.center().y),
        Vec2::new(26., 20.),
    );
    let response = ui.interact(dropper, ui.id().with("point-color-dropper"), Sense::click());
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
    let swatches_left = row.left() + 32.;
    let pitch = ((row.right() - swatches_left) / MAX_SWATCHES as f32).min(24.);
    let dot = if pitch < 20. { 6.5 } else { 8. };
    let empty_dot = if pitch < 20. { 5.5 } else { 7. };
    let ring = if pitch < 20. { 8.5 } else { 10.5 };
    let mut delete = None;
    for slot in 0..MAX_SWATCHES {
        let center = Pos2::new(swatches_left + pitch * (slot as f32 + 0.5), row.center().y);
        let Some(swatch) = list.get(slot) else {
            ui.painter().circle_stroke(
                center,
                empty_dot,
                Stroke::new(1., palette.tone(Tone::HOVER)),
            );
            continue;
        };
        let rect = Rect::from_center_size(center, Vec2::splat(pitch));
        let response = ui.interact(rect, ui.id().with(("swatch", slot)), Sense::click());
        ui.painter()
            .circle_filled(center, dot, display(swatch.source_prophoto()));
        if pc.selected == Some(slot) {
            ui.painter()
                .circle_stroke(center, ring, Stroke::new(1.5, palette.tone(Tone::TEXT)));
        }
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
            step.name(name.into(), "Delete Swatch".into());
        }
        Some(None) => {
            list.clear();
            pc.selected = None;
            step.name(name.into(), "Delete All Swatches".into());
        }
        None => {}
    }
    toggle
}

/// The sampled color beside the color the swatch turns it into.
fn comparison(ui: &mut egui::Ui, swatch: &PointColor) {
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.), Sense::hover());
    let rect = Rect::from_min_max(
        Pos2::new(row.left(), row.top() + 2.),
        Pos2::new(row.right(), row.bottom() - 2.),
    );
    let source = swatch.source_prophoto();
    let adjusted = PointColors::new(std::slice::from_ref(swatch))
        .map_or(source, |op| op.apply_prophoto(source));
    let (left, right) = rect.split_left_right_at_fraction(0.5);
    ui.painter().rect_filled(left, 0., display(source));
    ui.painter().rect_filled(right, 0., display(adjusted));
    ui.interact(rect, ui.id().with("comparison"), Sense::hover())
        .on_hover_text("The sampled color, and the color the swatch turns it into");
}

/// The Hue, Saturation and Luminance ranges, as four points each.
fn ranges(ui: &mut egui::Ui, step: &mut StepName, swatch: &mut PointColor, name: &str) {
    let [h, s, v] = swatch.source;
    let hue = h / 6. * std::f32::consts::TAU;
    let window = crate::develop::point_color::HUE_WINDOW;
    range_points(ui, step, swatch, name, Range::Hue, &|t| {
        hsv(hue + (t - 0.5) * 2. * window, s.max(0.5), v.max(0.5))
    });
    range_points(ui, step, swatch, name, Range::Saturation, &|t| {
        hsv(hue, t, v.max(0.5))
    });
    range_points(ui, step, swatch, name, Range::Luminance, &|t| {
        hsv(hue, s, crate::color::srgb_decode(t))
    });
}

/// Handle state held while a range bar is being dragged. When several handles
/// share a spot and the drag starts before horizontal movement (`t == at`),
/// resolution waits until the first frame with `t != at` so dragging away from
/// a stacked pair or edge always grabs the movable handle.
#[derive(Clone, Copy)]
enum ActiveHandle {
    Fixed(Handle),
    Tied { fallback: Handle, at: f32 },
}

impl ActiveHandle {
    fn handle(self) -> Handle {
        match self {
            Self::Fixed(h) | Self::Tied { fallback: h, .. } => h,
        }
    }
}

/// One range: a full-width gradient bar with its caption above, an integrated
/// falloff trapezoid over the bar, and outer/inner triangle handles underneath.
/// Dragging moves the nearest handle between its neighbours; double-clicking
/// resets the range to the swatch's defaults.
fn range_points(
    ui: &mut egui::Ui,
    step: &mut StepName,
    swatch: &mut PointColor,
    name: &str,
    range: Range,
    color: &dyn Fn(f32) -> Color32,
) {
    const BAR_HEIGHT: f32 = 14.;
    const HANDLE_GAP: f32 = 1.5;
    const HANDLE_HALF: f32 = 4.;
    const HANDLE_HEIGHT: f32 = 6.5;
    const ROW_HEIGHT: f32 = SLIDER_LABEL + space::XXS + BAR_HEIGHT + HANDLE_GAP + HANDLE_HEIGHT;

    let palette = theme::palette(ui.ctx());
    let before = swatch.range_points(range);
    let label = range.label();
    ui.push_id(label, |ui| {
        ui.add_space(SLIDER_GAP);
        let (row, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_HEIGHT), Sense::hover());
        let label_rect =
            Rect::from_min_max(row.min, Pos2::new(row.right(), row.top() + SLIDER_LABEL));
        let rail = Rect::from_min_max(
            Pos2::new(row.left(), label_rect.bottom() + space::XXS),
            Pos2::new(row.right(), label_rect.bottom() + space::XXS + BAR_HEIGHT),
        );
        let rail_inner = rail.shrink(1.);
        // Extend the hit area by a triangle half-width on each side so outer
        // handles resting at 0% or 100% can be grabbed by any part of the
        // triangle while the gradient bar stays flush with the sliders above.
        let hit_area = Rect::from_min_max(
            Pos2::new(rail.left() - HANDLE_HALF, rail.top()),
            Pos2::new(rail.right() + HANDLE_HALF, row.bottom()),
        );
        let response = ui.interact(hit_area, ui.id().with("rail"), Sense::click_and_drag());
        let active = ui.id().with("active");
        if response.double_clicked() {
            swatch.reset_points(range);
            ui.data_mut(|d| d.remove::<ActiveHandle>(active));
        } else if let Some(p) = response.interact_pointer_pos() {
            let t = egui::remap_clamp(p.x, rail_inner.left()..=rail_inner.right(), 0. ..=1.);
            if response.drag_started() || response.clicked() {
                // Pick the handle where the press began so a fast first drag
                // frame doesn't jump to a neighbouring handle.
                let press_x = ui.input(|i| i.pointer.press_origin()).map_or(p.x, |o| o.x);
                let pick_t =
                    egui::remap_clamp(press_x, rail_inner.left()..=rail_inner.right(), 0. ..=1.);
                // A range whose points aren't in order offers no handle.
                let picked = swatch.nearest_handle(range, pick_t).map(|h| {
                    if !response.drag_started() {
                        return ActiveHandle::Fixed(h);
                    }
                    let pts = swatch.range_points(range);
                    let at = pts[h.index()];
                    let tied = |k: usize| (pts[k] - at).abs() < 1e-4;
                    let has_tie = (0..4).filter(|&k| tied(k)).count() > 1;
                    if !has_tie {
                        ActiveHandle::Fixed(h)
                    } else if t > at {
                        ActiveHandle::Fixed(Handle::ALL[(0..4).rfind(|&k| tied(k)).unwrap()])
                    } else if t < at {
                        ActiveHandle::Fixed(Handle::ALL[(0..4).find(|&k| tied(k)).unwrap()])
                    } else {
                        ActiveHandle::Tied { fallback: h, at }
                    }
                });
                ui.data_mut(|d| match picked {
                    Some(state) => {
                        d.insert_temp(active, state);
                    }
                    None => d.remove::<ActiveHandle>(active),
                });
            }
            if (response.dragged()
                || (response.drag_stopped() && ui.input(crate::app::ui::widgets::drag_released))
                || response.clicked())
                && let Some(state) = ui.data(|d| d.get_temp::<ActiveHandle>(active))
            {
                let handle = match state {
                    ActiveHandle::Fixed(h) => h,
                    ActiveHandle::Tied { fallback, at } => {
                        let pts = swatch.range_points(range);
                        let tied = |k: usize| (pts[k] - at).abs() < 1e-4;
                        let resolved = if t > at {
                            (0..4).rfind(|&k| tied(k)).map(|k| Handle::ALL[k])
                        } else if t < at {
                            (0..4).find(|&k| tied(k)).map(|k| Handle::ALL[k])
                        } else {
                            None
                        };
                        if let Some(h) = resolved {
                            ui.data_mut(|d| d.insert_temp(active, ActiveHandle::Fixed(h)));
                            h
                        } else {
                            fallback
                        }
                    }
                };
                swatch.move_handle(range, handle, t);
            }
        }
        if !ui.is_enabled() || (!response.dragged() && !response.is_pointer_button_down_on()) {
            ui.data_mut(|d| d.remove::<ActiveHandle>(active));
        }

        let points = swatch.range_points(range);
        let valid_points = points.iter().all(|p| (0. ..=1.).contains(p)) && points.is_sorted();
        let active_handle = if !ui.is_enabled() {
            None
        } else {
            let dragged = if response.dragged() || response.is_pointer_button_down_on() {
                ui.data(|d| d.get_temp::<ActiveHandle>(active))
                    .map(ActiveHandle::handle)
            } else {
                None
            };
            dragged.or_else(|| {
                response.hover_pos().and_then(|p| {
                    let t =
                        egui::remap_clamp(p.x, rail_inner.left()..=rail_inner.right(), 0. ..=1.);
                    swatch.nearest_handle(range, t)
                })
            })
        };
        if active_handle.is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }

        // Caption above the bar, aligned with the Develop slider labels above.
        let defaults = PointColor::sampled(swatch.source).range_points(range);
        let modified = points
            .iter()
            .zip(defaults)
            .any(|(a, b)| (a - b).abs() > 1e-4);
        let label_tone = if !ui.is_enabled() {
            Tone::DISABLED
        } else if response.dragged() {
            Tone::STRONG
        } else if modified || response.hovered() {
            Tone::TEXT
        } else {
            Tone::SECONDARY
        };
        let label_color = palette.tone(label_tone);
        let label_galley = ui.painter().layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(text::SMALL),
            label_color,
        );
        let label_width = label_galley.size().x;
        let label_pos = egui::Align2::LEFT_CENTER
            .anchor_size(label_rect.left_center(), label_galley.size())
            .min;
        ui.painter().galley(label_pos, label_galley, label_color);
        if valid_points && ui.is_enabled() && (response.hovered() || response.dragged()) {
            let readout = points.map(|p| format!("{:.0}", p * 100.)).join(" / ");
            let readout_color = palette.tone(Tone::MUTED);
            let readout_galley = ui.painter().layout_no_wrap(
                readout,
                egui::FontId::proportional(text::MICRO),
                readout_color,
            );
            if label_width + space::S + readout_galley.size().x <= label_rect.width() {
                let readout_pos = egui::Align2::RIGHT_CENTER
                    .anchor_size(label_rect.right_center(), readout_galley.size())
                    .min;
                ui.painter()
                    .galley(readout_pos, readout_galley, readout_color);
            }
        }

        // Gradient bar, inset 1 pt inside its subtle frame so corners stay crisp.
        let x = |t: f32| egui::lerp(rail_inner.left()..=rail_inner.right(), t);
        let mut mesh = egui::Mesh::default();
        const STEPS: usize = 32;
        for k in 0..STEPS {
            let (a, b) = (k as f32 / STEPS as f32, (k + 1) as f32 / STEPS as f32);
            let first = mesh.vertices.len() as u32;
            mesh.colored_vertex(Pos2::new(x(a), rail_inner.top()), color(a));
            mesh.colored_vertex(Pos2::new(x(b), rail_inner.top()), color(b));
            mesh.colored_vertex(Pos2::new(x(b), rail_inner.bottom()), color(b));
            mesh.colored_vertex(Pos2::new(x(a), rail_inner.bottom()), color(a));
            mesh.add_triangle(first, first + 1, first + 2);
            mesh.add_triangle(first, first + 2, first + 3);
        }
        ui.painter().add(mesh);

        // Integrated falloff trapezoid: dim excluded and roll-off regions with
        // one seam-free mesh, connect inner handles to the plateau shoulders,
        // and trace the weight envelope with a soft dark halo so it stays
        // legible over white in Luminance Range and on light themes.
        if valid_points {
            let [x0, x1, x2, x3] = points.map(x);
            let env_top = rail_inner.top() + 1.;
            let env_bot = rail_inner.bottom();
            let veil = Color32::from_black_alpha(120);
            let mut veil_mesh = egui::Mesh::default();
            let push_quad = |mesh: &mut egui::Mesh, pts: [Pos2; 4]| {
                let first = mesh.vertices.len() as u32;
                for p in pts {
                    mesh.colored_vertex(p, veil);
                }
                mesh.add_triangle(first, first + 1, first + 2);
                mesh.add_triangle(first, first + 2, first + 3);
            };
            if x0 > rail_inner.left() {
                push_quad(
                    &mut veil_mesh,
                    [
                        rail_inner.min,
                        Pos2::new(x0, rail_inner.top()),
                        Pos2::new(x0, env_bot),
                        Pos2::new(rail_inner.left(), env_bot),
                    ],
                );
            }
            if x1 > x0 {
                push_quad(
                    &mut veil_mesh,
                    [
                        Pos2::new(x0, rail_inner.top()),
                        Pos2::new(x1, rail_inner.top()),
                        Pos2::new(x1, env_top),
                        Pos2::new(x0, env_bot),
                    ],
                );
            }
            if x3 > x2 {
                push_quad(
                    &mut veil_mesh,
                    [
                        Pos2::new(x2, rail_inner.top()),
                        Pos2::new(x3, rail_inner.top()),
                        Pos2::new(x3, env_bot),
                        Pos2::new(x2, env_top),
                    ],
                );
            }
            if x3 < rail_inner.right() {
                push_quad(
                    &mut veil_mesh,
                    [
                        Pos2::new(x3, rail_inner.top()),
                        Pos2::new(rail_inner.right(), rail_inner.top()),
                        rail_inner.max,
                        Pos2::new(x3, env_bot),
                    ],
                );
            }
            if !veil_mesh.indices.is_empty() {
                ui.painter().add(veil_mesh);
            }
            let guide = Stroke::new(1., Color32::from_white_alpha(105));
            for xi in [x1, x2] {
                ui.painter()
                    .line_segment([Pos2::new(xi, env_top), Pos2::new(xi, env_bot)], guide);
            }
            let shape = vec![
                Pos2::new(x0, env_bot),
                Pos2::new(x1, env_top),
                Pos2::new(x2, env_top),
                Pos2::new(x3, env_bot),
            ];
            ui.painter().line(
                shape.clone(),
                Stroke::new(2.5, Color32::from_black_alpha(115)),
            );
            let line_color = if active_handle.is_some() {
                Color32::WHITE
            } else {
                Color32::from_gray(236)
            };
            ui.painter().line(shape, Stroke::new(1.35, line_color));
        }

        ui.painter().rect_stroke(
            rail,
            radius::SMALL,
            Stroke::new(1., palette.tone(Tone::OUTLINE)),
            StrokeKind::Inside,
        );

        let tip_y = rail.bottom() + HANDLE_GAP;
        let paint_handle = |k: usize, t: f32| {
            if !t.is_finite() {
                return;
            }
            let c = Pos2::new(x(t.clamp(0., 1.)), tip_y);
            let triangle = vec![
                c,
                c + Vec2::new(-HANDLE_HALF, HANDLE_HEIGHT),
                c + Vec2::new(HANDLE_HALF, HANDLE_HEIGHT),
            ];
            let inner = k == 1 || k == 2;
            let hi = active_handle.is_some_and(|h| h.index() == k);
            let enabled = ui.is_enabled();
            let stroke_tone = if !enabled {
                Tone::DISABLED
            } else if hi {
                Tone::BRIGHT
            } else {
                Tone::TEXT
            };
            let fill = if inner {
                palette.tone(stroke_tone)
            } else {
                palette.tone(if hi { Tone::HOVER } else { Tone::WINDOW })
            };
            let stroke = Stroke::new(if hi { 1.4 } else { 1.1 }, palette.tone(stroke_tone));
            ui.painter()
                .add(egui::Shape::convex_polygon(triangle, fill, stroke));
        };
        // Draw the hovered or dragged handle last so it stays on top when two
        // points sit at the same position.
        for (k, &t) in points.iter().enumerate() {
            if active_handle.is_none_or(|h| h.index() != k) {
                paint_handle(k, t);
            }
        }
        if let Some(h) = active_handle {
            paint_handle(h.index(), points[h.index()]);
        }

        let summary = if valid_points {
            let shown = points.map(|p| format!("{:.0}", p * 100.)).join(" / ");
            format!("{label}: {shown}")
        } else {
            label.to_owned()
        };
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Other, ui.is_enabled(), summary.clone())
        });
        if !response.is_pointer_button_down_on() && !response.dragged() {
            response.on_hover_text("Drag the outer or inner points · double-click to reset");
        }
    });
    let points = swatch.range_points(range);
    if points != before {
        let named = crate::app::history::point_color_range_step(range, points);
        step.name(named.name.replacen("Point Color", name, 1), named.value);
    }
}

/// A "Ranges" disclosure row.
fn disclosure(ui: &mut egui::Ui, open: &mut bool) {
    ui.horizontal(|ui| {
        let text = if *open { "▾ Ranges" } else { "▸ Ranges" };
        if ui
            .add(
                egui::Label::new(
                    egui::RichText::new(text)
                        .size(text::SMALL)
                        .color(theme::palette(ui.ctx()).tone(Tone::SOFT)),
                )
                .sense(Sense::click()),
            )
            .on_hover_text("Hue, Sat and Lum Range")
            .clicked()
        {
            *open = !*open;
        }
    });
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
