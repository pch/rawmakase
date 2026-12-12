use crate::app::develop::auto::AutoSlider;
use crate::app::develop::clipping::{self, ClipSide};
use crate::app::develop::hdr_histogram::Source;
use crate::app::develop::panels::tone_drag::tone_drag_ui;
use crate::app::develop::readout::Shade;
use crate::app::develop::state::Tool;
use crate::app::develop::step_name::StepName;
use crate::app::develop::tools::crop_tool::{Guide, GuideShow, Ruler};
use crate::app::shell::dialogs::FileDialog;
use crate::app::ui::design::{Tone, button, inset, radius, role, size, space, text};
use crate::app::ui::icons::{self, Icon};
use crate::app::ui::theme;
use crate::app::ui::widgets::{
    LABEL_GAP, SliderEvent, SliderStyle, control_left, keyed_setting_slider, label_column,
    setting_slider, slider_styled, slider_with,
};
use crate::app::{Editor, develop::panels::basic_keys};
use crate::model::panels::{Panel, PanelState};
use crate::model::params::ParameterId;
use crate::model::recipe::Recipe;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Vec2};
use panels::transform::GuidedAction;

mod ai_denoise;
mod lens_profile;
mod lensfun;
mod panels;
mod profile_offer;
/// The community profile offer's action while a profile can be downloaded, for tests.
#[cfg(test)]
pub(in crate::app) fn profile_offer_download() -> &'static str {
    profile_offer::DOWNLOAD
}
/// Lensfun's terms, for Preferences.
pub(in crate::app) use lensfun::terms as lensfun_terms;
pub(in crate::app) mod profile_menu;

/// A histogram corner's clipping triangle: its corner point, which way it
/// points (1 right, -1 left) and the area that takes its clicks.
#[derive(Clone, Copy)]
struct ClipTriangle {
    corner: Pos2,
    dir: f32,
    hit: Rect,
}
impl ClipTriangle {
    fn new(histogram: Rect, side: ClipSide) -> Self {
        let (corner, dir) = match side {
            ClipSide::Shadows => (histogram.left_top() + Vec2::new(6., 6.), 1.),
            ClipSide::Highlights => (histogram.right_top() + Vec2::new(-6., 6.), -1.),
        };
        Self {
            corner,
            dir,
            hit: Rect::from_center_size(corner + Vec2::new(4. * dir, 3.), Vec2::splat(16.)),
        }
    }
}

impl Editor {
    /// Show Histogram and Show Vectorscope, as Lightroom's histogram menu ends:
    /// in the histogram's and the vectorscope's menus, so either brings back the
    /// other, and in the strip left while both hide.
    pub(in crate::app) fn scope_menu_items(&mut self, ui: &mut egui::Ui) {
        use crate::app::ui::widgets::menu_item;
        if menu_item(ui, "Show Histogram", "", true, self.view.histogram_shown) {
            self.toggle_histogram();
            ui.close();
        }
        if menu_item(
            ui,
            "Show Vectorscope",
            "",
            true,
            self.view.vectorscope.shown,
        ) {
            self.toggle_vectorscope();
            ui.close();
        }
    }
    /// Shows or hides Develop's histogram.
    pub(in crate::app) fn toggle_histogram(&mut self) {
        self.view.histogram_shown = !self.view.histogram_shown;
    }
    /// Lightroom-style histogram: filled channels whose overlaps mix to cyan,
    /// magenta, yellow and gray, with clipping indicators in the corners.
    /// Dragging in it moves Blacks, Shadows, Exposure, Highlights or Whites.
    /// Returns where its bars stand while showing the SDR rendition (the
    /// encoded 0–100 % axis the vectorscope's brightness ticks share), or
    /// `None` for an HDR master, which uses a stop scale.
    pub(in crate::app) fn histogram_ui(&mut self, ui: &mut egui::Ui) -> Option<Rect> {
        let palette = theme::palette(ui.ctx());
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 96.), Sense::hover());
        let painter = ui.painter().clone();
        painter.rect_filled(rect, radius::SMALL, palette.tone(Tone::WELL));
        // An HDR edit's master, or the SDR rendition (with why, for an HDR edit).
        let (hdr, sdr_reason) = match self.histogram_source() {
            Source::Hdr(m) => (Some(m.histogram.clone()), None),
            Source::Sdr(why) => (None, why),
        };
        let master_judges = self.hdr_master_judges();
        let headroom = self.view.hdr_display.shown_headroom();
        let x_at = |f: f32| rect.left() + f * rect.width();
        let line = |x: f32| [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())];
        if hdr.is_none() {
            for i in 1..5 {
                painter.line_segment(
                    line(x_at(i as f32 / 5.)),
                    Stroke::new(1., palette.tone(Tone::CARD)),
                );
            }
        }
        let histogram = self.preview.histogram;
        let columns = match &hdr {
            None => sdr_columns(&histogram.bins, 0., 1.),
            Some(h) => hdr_columns(h),
        };
        let max = columns
            .iter()
            .filter(|c| c.scaled)
            .flat_map(|c| c.counts)
            .fold(1., f32::max);
        let plot = rect.shrink2(Vec2::new(0., 4.));
        let axis = hdr.is_none().then_some(plot);
        let colors = [
            Color32::from_rgb(196, 58, 52),
            Color32::from_rgb(62, 170, 70),
            Color32::from_rgb(56, 104, 220),
        ];
        let pair = |a: usize, b: usize| match (a.min(b), a.max(b)) {
            (0, 1) => Color32::from_rgb(190, 176, 60),
            (1, 2) => Color32::from_rgb(58, 168, 186),
            _ => Color32::from_rgb(170, 70, 170),
        };
        for column in &columns {
            let mut v: Vec<(f32, usize)> = (0..3)
                .map(|c| ((column.counts[c] / max).sqrt().min(1.) * plot.height(), c))
                .collect();
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (x0, x1) = (
                plot.left() + column.from * plot.width(),
                plot.left() + column.to * plot.width(),
            );
            let segment = |from: f32, to: f32, color: Color32| {
                if to > from {
                    painter.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(x0, plot.bottom() - to),
                            Pos2::new(x1 + 0.5, plot.bottom() - from),
                        ),
                        0.,
                        color,
                    );
                }
            };
            segment(0., v[0].0, palette.tone(Tone::SECONDARY));
            segment(v[0].0, v[1].0, pair(v[1].1, v[2].1));
            segment(v[1].0, v[2].0, colors[v[2].1]);
        }
        // Register interactions before painting the overlays, region and triangles:
        // tone drag first so the triangles sit above it in hit-testing and keep
        // their clicks and hovers, then the triangles so this frame's click and
        // hover update `self.view.clipping` before the HDR tint and Visualize HDR
        // stops read it.
        let triangles = ClipSide::BOTH.map(|side| ClipTriangle::new(rect, side));
        let mut tone_draft = self.begin_draft();
        let mut tone_step = crate::app::develop::step_name::StepName::default();
        let (region, drag) = tone_drag_ui(
            ui,
            &mut tone_step,
            rect,
            &triangles.map(|t| t.hit),
            &mut self.view.tone_drag,
            &mut tone_draft,
        );
        let primary_down = ui.input(|i| i.pointer.primary_down());
        let drag_cancelled = crate::app::ui::widgets::slider_drag_cancelled(ui.ctx());
        self.commit_pointer_draft(
            crate::app::develop::gestures::id::TONE_DRAG,
            primary_down,
            drag_cancelled,
            tone_step.take(),
            tone_draft,
        );
        // The histogram's menu shows or hides the scopes. It hangs on the drag's
        // own response: a widget under the drag never sees a right-click.
        crate::app::ui::widgets::context_menu(&drag, |ui| {
            crate::app::ui::widgets::menu_width(ui, 200.);
            self.scope_menu_items(ui);
        });
        let mut hovered_clip = None;
        let mut triangle_hovered = [false; 2];
        for (i, (side, ClipTriangle { hit, .. })) in
            ClipSide::BOTH.into_iter().zip(triangles).enumerate()
        {
            let left = side == ClipSide::Shadows;
            let response = ui
                .interact(hit, ui.id().with(("clip", left)), Sense::click())
                .on_hover_text(if left {
                    "Show shadow clipping · J shows both"
                } else {
                    "Show highlight clipping · J shows both"
                });
            if response.clicked() {
                self.view.toggle_clipping(side);
            }
            if response.hovered() {
                hovered_clip = Some(side);
                triangle_hovered[i] = true;
            }
        }
        self.view.clipping.set_hover(hovered_clip);
        self.egui_views.histogram = true;
        let warning = self.view.clipping.overlay();
        // Visualize HDR's stops give way to the warning, as on the photo.
        if hdr.is_some() && self.view.visualize_hdr && !warning.any() {
            // Visualize HDR marks each stop's section in the color it gives the
            // photo, as Lightroom's histogram does.
            let mut stop = 0.;
            while stop < HDR_SPAN {
                let to = stop + 1.;
                if let Some(k) = crate::rendered::hdr_stop_color(to) {
                    let [r, g, b] = crate::rendered::HDR_STOP_COLORS[k];
                    let (x0, x1) = (x_at(hdr_x(stop)), x_at(hdr_x(to)));
                    painter.rect_filled(
                        Rect::from_x_y_ranges(x0..=x1, rect.bottom() - 3.0..=rect.bottom()),
                        0.,
                        Color32::from_rgb(r, g, b),
                    );
                }
                stop += 1.;
            }
        }
        if let Some(h) = &hdr {
            // A dashed line at each whole stop above white, over the bars.
            let mut stop = 1.;
            while stop < HDR_SPAN {
                painter.extend(egui::Shape::dashed_line(
                    &line(x_at(hdr_x(stop))),
                    Stroke::new(1., palette.tone(Tone::OUTLINE_STRONG)),
                    3.,
                    3.,
                ));
                stop += 1.;
            }
            // Graphics white, and what the display can't show now: dimmed, under a
            // red bar, as Lightroom marks it, or tinted by the clipping warning.
            painter.line_segment(
                line(x_at(hdr_x(0.))),
                Stroke::new(1., palette.tone(Tone::LABEL)),
            );
            let warned = warning.highlights && master_judges;
            for (from, to, fill) in hdr_sections(h, headroom, warned) {
                let (x0, x1) = (x_at(hdr_x(from)), x_at(hdr_x(to)));
                painter.rect_filled(Rect::from_x_y_ranges(x0..=x1, rect.y_range()), 0., fill);
            }
            let shown = headroom.log2();
            if let Some(from) = beyond_marked_from(h, headroom) {
                let x = x_at(hdr_x(from));
                painter.rect_filled(
                    Rect::from_x_y_ranges(x..=rect.right(), rect.top()..=rect.top() + 3.),
                    0.,
                    BEYOND_HEADROOM,
                );
                // The headroom's own line, where it falls within the histogram: at the
                // headroom, whatever the shading covers.
                if shown > 0.05 && shown < HDR_SPAN {
                    painter.line_segment(
                        line(x_at(hdr_x(shown))),
                        Stroke::new(1., Color32::from_white_alpha(140)),
                    );
                }
            }
        }
        if sdr_reason.is_some() {
            painter.text(
                rect.center_top() + Vec2::new(0., 4.),
                egui::Align2::CENTER_TOP,
                "SDR",
                egui::FontId::proportional(text::SMALL),
                palette.tone(Tone::LABEL),
            );
        }
        if let Some(region) = region {
            let [from, to] = region.span();
            painter.rect_filled(
                Rect::from_x_y_ranges(
                    rect.left() + from * rect.width()..=rect.left() + to * rect.width(),
                    rect.y_range(),
                ),
                0.,
                Color32::from_white_alpha(14),
            );
        }
        // Clipping triangles, as Lightroom's: each lit in the colors of the
        // channels clipping at its end; a click toggles its warning, hovering
        // shows it while the pointer stays, and J toggles both.
        for (i, (side, ClipTriangle { corner, dir, .. })) in
            ClipSide::BOTH.into_iter().zip(triangles).enumerate()
        {
            let on = self.view.clipping.is_on(side);
            let color = triangle_light(&histogram, hdr.as_ref(), side, master_judges)
                .unwrap_or_else(|| {
                    palette.tone(if on || triangle_hovered[i] {
                        Tone::SECONDARY
                    } else {
                        Tone::OUTLINE_STRONG
                    })
                });
            painter.add(egui::Shape::convex_polygon(
                vec![
                    corner,
                    corner + Vec2::new(9. * dir, 0.),
                    corner + Vec2::new(0., 7.),
                ],
                color,
                if on {
                    Stroke::new(1., Color32::WHITE)
                } else {
                    Stroke::NONE
                },
            ));
        }
        // The region and its value take the EXIF line's place, as in Lightroom.
        let region_text = region.map(|region| {
            format!(
                "{}   {}",
                region.label(),
                region.display(region.value(self.core.document.edit.recipe()))
            )
        });
        // So does the RGB readout while the pointer is over the photo.
        let label = palette.tone(Tone::LABEL);
        let readout = self.view.readout.segments().map(|parts| {
            let [within, beyond] = readout_shades(!ui.visuals().dark_mode);
            let mut job = egui::text::LayoutJob::default();
            for (part, shade) in parts {
                let color = match shade {
                    Shade::Plain => label,
                    Shade::Within => within,
                    Shade::Beyond => beyond,
                };
                job.append(
                    &part,
                    0.,
                    egui::TextFormat::simple(egui::FontId::proportional(text::SMALL), color),
                );
            }
            job
        });
        let hover = match (&hdr, sdr_reason) {
            (Some(h), _) => {
                let display = if headroom > 1. {
                    format!("this display's headroom now, {:.1} stops", headroom.log2())
                } else {
                    "what this display shows now: no HDR".to_owned()
                };
                format!(
                    "HDR histogram of the whole photo: SDR up to graphics white (the solid \
                     line), then a stop per dashed line up to four stops, light beyond \
                     them at the right end; the HDR limit is {:.1} stops. Under the red \
                     bar: beyond {display}, dimmed, or tinted red up to the limit while \
                     the highlight clipping warning shows.",
                    h.limit
                )
            }
            (None, Some(why)) => format!("Output histogram of the whole photo, in SDR: {why}"),
            (None, None) => "Output histogram of the whole photo".to_owned(),
        };
        if region_text.is_none()
            && let Some(job) = readout
        {
            ui.vertical_centered(|ui| ui.label(job).on_hover_text(hover));
            return axis;
        }
        let exif = region_text.unwrap_or_else(|| {
            self.core
                .document
                .metadata
                .as_ref()
                .map_or_else(String::new, |m| {
                    let info = crate::metadata::PhotoInfo::from_metadata(m);
                    [
                        info.iso_text(),
                        info.focal_text(),
                        info.aperture_text(),
                        info.shutter_text(),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join("     ")
                })
        });
        ui.vertical_centered(|ui| {
            ui.label(egui::RichText::new(exif).size(text::SMALL).color(label))
                .on_hover_text(hover);
        });
        axis
    }
    /// The open tool's drawer title: the app's name for its own tools, and
    /// a generator's own name for its tool. None without a drawer.
    pub(in crate::app) fn drawer_caption(&self) -> Option<String> {
        let tool = self.view.tool();
        if tool == Tool::AiRetouch {
            return self.open_rail_generator().map(|offer| offer.name);
        }
        DRAWER_TOOLS
            .iter()
            .find(|(t, ..)| *t == tool)
            .map(|(.., name)| (*name).to_string())
    }
    /// The open tool's drawer, in place of Develop's adjustments: Crop's
    /// settings, or Remove's, Red Eye's or Masking's. Its tools are on the
    /// rail.
    pub(in crate::app) fn tool_drawer(&mut self, ui: &mut egui::Ui) {
        let Some(name) = self.drawer_caption() else {
            return;
        };
        let header = crate::app::ui::widgets::panel_caption(ui, &name);
        let drawer = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            drawer_frame().show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(space::XS, space::S);
                add(ui)
            });
        };
        match self.view.tool() {
            Tool::Remove => {
                experimental_tag(ui, header, &name, UNMEASURED);
                return drawer(ui, &mut |ui| self.retouch_panel(ui));
            }
            // An extension's tool: what it says of itself is its panel's.
            Tool::AiRetouch => return drawer(ui, &mut |ui| self.retouch_panel(ui)),
            Tool::RedEye => {
                experimental_tag(ui, header, &name, RED_EYE_NOTE);
                return drawer(ui, &mut |ui| self.red_eye_panel(ui));
            }
            Tool::Mask => {
                if self.selection.running().is_some() {
                    self.selection_header_progress(ui, header);
                } else if !self.egui_views.floating_masks && self.mask_list_can_float() {
                    self.mask_list_location_button(ui, header, true);
                }
                ui.spacing_mut().item_spacing = Vec2::new(space::XS, space::S);
                return self.mask_panel(ui);
            }
            Tool::Crop => {}
            _ => return,
        }
        let palette = theme::palette(ui.ctx());
        // The chosen aspect is the lock; `view.aspect` is read from the photo only
        // once it is decoded.
        let locked = self.view.chosen_aspect != crate::edit_session::crop::FREE;
        // Unlocked, the menu still names the crop's own ratio, as Lightroom shows
        // Custom beside its open padlock.
        let shown = if locked {
            self.view.aspect
        } else {
            self.crop_frame()
                .map_or(crate::edit_session::crop::FREE, |photo| {
                    crate::edit_session::crop::aspect_shown(
                        self.core.document.edit.recipe().crop,
                        photo.into(),
                    )
                })
        };
        let mut action = None;
        let mut chosen = None;
        let mut guides = self.view.crop_guides;
        let analysing = self.core.document.straighten.is_running();
        let mut draft = self.begin_draft();
        let mut step = crate::app::develop::step_name::StepName::default();
        crate::app::ui::widgets::take_peeked(ui);
        let r = &mut draft;
        let step = &mut step;
        drawer_frame().show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::new(space::XS, space::S);
            // Every control one height, centred on its label, at the Develop
            // panels' text size.
            ui.spacing_mut().button_padding = Vec2::new(space::M, space::XXS);
            ui.spacing_mut().interact_size.y = CROP_CONTROL;
            ui.style_mut().text_styles.insert(
                egui::TextStyle::Button,
                egui::FontId::proportional(text::LABEL),
            );
            let aspect_controls = |ui: &mut egui::Ui| {
                let w = (ui.available_width() - 2. * (CROP_CONTROL + 4.)).max(0.);
                if aspect_lock(ui, locked).clicked() {
                    action = Some(CropAction::ToggleLock);
                }
                ui.allocate_ui(Vec2::new(w, CROP_CONTROL), |ui| {
                    crate::app::ui::widgets::keep_style(ui, |ui| {
                        crate::app::ui::widgets::named_menu(
                            crate::app::ui::widgets::dropdown_of_height(
                                ui,
                                "crop-aspect",
                                CROP_CONTROL,
                            )
                            .width(w)
                            .selected_text(crate::edit_session::crop::aspect_name(shown))
                            .show_ui(ui, |ui| {
                                for (aspect, name, _) in crate::edit_session::crop::ASPECTS {
                                    if ui
                                        .selectable_label(self.view.aspect == aspect, name)
                                        .clicked()
                                    {
                                        chosen = Some(aspect);
                                    }
                                }
                            }),
                            "Aspect",
                        );
                    });
                });
                if crop_icon_button(
                    ui,
                    Icon::SwapOrientation,
                    CROP_CONTROL,
                    "Swap portrait and landscape · X",
                )
                .clicked()
                {
                    action = Some(CropAction::Swap);
                }
            };
            if ui.available_width() - control_left(ui) - 2. * (CROP_CONTROL + 4.) >= 90. {
                control_row(ui, "Aspect", aspect_controls);
            } else {
                stacked_control(ui, "Aspect", aspect_controls);
            }
            crate::model::edit::change_setting(r, ParameterId::Straighten, None, |r| {
                setting_slider(ui, step, ParameterId::Straighten, &mut r.straighten, 0.)
            });
            control_row(ui, "Straighten", |ui| {
                let w = (ui.available_width() - 4.) / 2.;
                let armed = self.view.ruler == Ruler::Armed;
                if ui
                    .add_sized(
                        [w, CROP_CONTROL],
                        egui::Button::new("Ruler").selected(armed),
                    )
                    .on_hover_text(
                        "Drag along a horizon or vertical to level it · or Cmd-drag on the photo",
                    )
                    .clicked()
                {
                    self.view.ruler = if armed { Ruler::Off } else { Ruler::Armed };
                }
                if ui
                    .add_enabled_ui(!analysing, |ui| {
                        ui.add_sized([w, CROP_CONTROL], egui::Button::new("Auto"))
                    })
                    .inner
                    .on_hover_text("Level the photo as Upright's Level would, by its angle alone")
                    .clicked()
                {
                    action = Some(CropAction::AutoStraighten);
                }
            });
            control_row(ui, "Orientation", |ui| {
                use crate::model::orientation::{Mirror, QuarterTurn, mirror, turn};
                let w = (ui.available_width() - 3. * 4.) / 4.;
                for (icon, tip, apply) in [
                    (
                        Icon::RotateLeft,
                        "Rotate left",
                        (|r| turn(r, QuarterTurn::Left)) as fn(&mut Recipe),
                    ),
                    (Icon::RotateRight, "Rotate right", |r| {
                        turn(r, QuarterTurn::Right)
                    }),
                    (Icon::FlipHorizontal, "Flip horizontal", |r| {
                        mirror(r, Mirror::Horizontal)
                    }),
                    (Icon::FlipVertical, "Flip vertical", |r| {
                        mirror(r, Mirror::Vertical)
                    }),
                ] {
                    if crop_icon_button(ui, icon, w, tip).clicked() {
                        apply(r);
                    }
                }
            });
            let mut show_inline = false;
            control_row(ui, "Overlay", |ui| {
                let show = 88.;
                show_inline = ui.available_width() >= 180.;
                let guide_width = if show_inline {
                    ui.available_width() - show - 4.
                } else {
                    ui.available_width()
                };
                // A drop-down widens to its text up to the room it's given, so
                // a long overlay name would push Show past the panel's edge:
                // give it only its share of the row, as the aspect's has.
                ui.allocate_ui(Vec2::new(guide_width.max(0.), CROP_CONTROL), |ui| {
                    crate::app::ui::widgets::keep_style(ui, |ui| {
                        crate::app::ui::widgets::named_menu(
                            crate::app::ui::widgets::dropdown_of_height(
                                ui,
                                "crop-guide",
                                CROP_CONTROL,
                            )
                            .width(guide_width)
                            .selected_text(guides.guide().name())
                            .show_ui(ui, |ui| {
                                for guide in Guide::ALL {
                                    if ui
                                        .selectable_label(guides.guide() == guide, guide.name())
                                        .clicked()
                                    {
                                        guides.pick(guide);
                                    }
                                }
                            }),
                            "Overlay",
                        )
                        .response
                        .on_hover_text("O cycles the overlays, Shift+O turns them");
                    });
                });
                if show_inline {
                    crate::app::ui::widgets::named_menu(
                        crate::app::ui::widgets::dropdown_of_height(
                            ui,
                            "crop-guide-show",
                            CROP_CONTROL,
                        )
                        .width(show)
                        .selected_text(guides.show().name())
                        .show_ui(ui, |ui| {
                            for when in GuideShow::ALL {
                                if ui
                                    .selectable_label(guides.show() == when, when.name())
                                    .clicked()
                                {
                                    guides.set_show(when);
                                }
                            }
                        }),
                        "Show overlay",
                    )
                    .response
                    .on_hover_text(
                        "When the overlay shows: always, with the pointer over the photo, or never",
                    );
                }
            });
            if !show_inline {
                control_row(ui, "Show", |ui| {
                    crate::app::ui::widgets::named_menu(
                        crate::app::ui::widgets::dropdown_of_height(
                            ui,
                            "crop-guide-show",
                            CROP_CONTROL,
                        )
                        .width(ui.available_width())
                        .selected_text(guides.show().name())
                        .show_ui(ui, |ui| {
                            for when in GuideShow::ALL {
                                if ui
                                    .selectable_label(guides.show() == when, when.name())
                                    .clicked()
                                {
                                    guides.set_show(when);
                                }
                            }
                        }),
                        "Show overlay",
                    )
                    .response
                    .on_hover_text(
                        "When the overlay shows: always, with the pointer over the photo, or never",
                    );
                });
            }
            ui.add_space(space::S);
            ui.horizontal(|ui| {
                ui.add_space(control_left(ui));
                let w = (ui.available_width() - 4.) / 2.;
                if ui
                    .add_sized([w, 24.], egui::Button::new("Reset"))
                    .on_hover_text("Remove the crop, straightening, rotation and flips")
                    .clicked()
                {
                    crate::model::orientation::reset_crop(r);
                }
                if ui
                    .add_sized(
                        [w, 24.],
                        egui::Button::new(
                            egui::RichText::new("Done").color(palette.on_accent_text(Tone::BRIGHT)),
                        )
                        .fill(palette.accent()),
                    )
                    .on_hover_text("Finish cropping · Enter or R")
                    .clicked()
                {
                    self.view.set_tool(Tool::None);
                }
            });
            ui.horizontal(|ui| {
                ui.add_space(control_left(ui));
                ui.add(
                    egui::Label::new(
                        egui::RichText::new("Drag the frame or its corners on the photo.")
                            .size(text::MICRO)
                            .color(palette.tone(Tone::FAINT)),
                    )
                    .wrap(),
                );
            });
        });
        let peeked = crate::app::ui::widgets::take_peeked(ui);
        if peeked {
            self.report_peek(
                (*draft != *self.core.document.edit.recipe()).then(|| draft.into_recipe()),
            );
        } else {
            let primary_down = ui.input(|i| i.pointer.primary_down());
            let drag_cancelled = crate::app::ui::widgets::slider_drag_cancelled(ui.ctx());
            self.commit_pointer_draft(
                crate::app::develop::gestures::id::INSPECTOR,
                primary_down,
                drag_cancelled,
                step.take(),
                draft,
            );
        }
        self.set_crop_guides(guides);
        if let Some(aspect) = chosen {
            self.choose_aspect(aspect);
        }
        match action {
            Some(CropAction::Swap) => self.swap_crop_orientation(),
            Some(CropAction::ToggleLock) => self.toggle_aspect_lock(),
            Some(CropAction::AutoStraighten) => self.start_auto_straighten(),
            None => {}
        }
    }
    /// The edit panel's tabs, above its scroll area.
    pub(in crate::app) fn edit_tabs(&mut self, ui: &mut egui::Ui) {
        let labels = EditTab::ALL.map(EditTab::label);
        let icons = EditTab::ALL.map(EditTab::icon);
        let current = EditTab::ALL
            .iter()
            .position(|&tab| tab == self.view.edit_tab)
            .unwrap_or(0);
        let choice = crate::app::ui::widgets::tab_bar(
            ui,
            &labels,
            &icons,
            current,
            self.view.edit_tab_style,
        );
        if let Some(i) = choice.tab {
            self.view.edit_tab = EditTab::ALL[i];
        }
        if let Some(style) = choice.style {
            self.set_edit_tab_style(style);
            ui.ctx().request_repaint();
        }
    }
    /// Shows the edit panel's tabs as `style` from now on, and saves it.
    fn set_edit_tab_style(&mut self, style: crate::app::ui::widgets::TabStyle) {
        if style != self.view.edit_tab_style {
            self.view.edit_tab_style = style;
            let _ = self.save_session();
        }
    }
    pub(in crate::app) fn controls(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        ui.spacing_mut().item_spacing = Vec2::new(space::XS, space::XS);
        ui.spacing_mut().button_padding = button::COMPACT;
        ui.spacing_mut().interact_size.y = size::ROW;
        ui.add_space(space::S);
        // Lensfun's database as the Lens Corrections panel shows it this frame.
        let lensfun_view = lensfun::View {
            db: self.core.lensfun.database(),
            running: self.core.lensfun.running(),
            progress: self.core.lensfun.progress(),
            failure: self
                .core
                .lensfun
                .failure(crate::app::develop::lensfun::Job::Install)
                .map(str::to_string),
            suggest: self.core.lensfun.suggest,
        };
        let ai_view = ai_denoise::View {
            installed: self.core.ai_denoise_model.installed(),
            progress: self.core.ai_denoise_model.progress(),
            install_failure: self.core.ai_denoise_model.failure().map(str::to_string),
            megabytes: crate::ai_denoise::pack::megabytes(),
            status: self.core.document.ai.status().cloned(),
            unavailable: self
                .core
                .document
                .opened_from_copy()
                .then_some(crate::app::develop::ai_denoise::CONNECT_FOR_AI_DENOISE),
        };
        // Cached per camera: this scans Adobe's profile folders.
        let metadata = self.core.document.metadata.clone();
        let profiles = self.core.libraries.profiles.clone();
        let adobe_key = metadata.as_ref().map(|m| (m.make.clone(), m.model.clone()));
        let adobe: Vec<std::path::PathBuf> = match (&adobe_key, &metadata) {
            // A JPEG, TIFF or PNG has its Embedded profile only.
            (Some(key), Some(m)) if !m.is_rendered() => self
                .core
                .adobe_profiles_mut()
                .entry(key.clone())
                .or_insert_with(|| profiles.adobe_installed(m))
                .clone(),
            _ => Vec::new(),
        };
        // Community profiles from the catalogue: matched here, measured once per camera.
        let community_profiles = self.has_catalogue_profiles();
        let community_offer = self.profile_offer();
        let profiles = self.core.document.profiles.clone();
        let profile_errors = self.core.document.profile_errors.clone();
        let profile_groups = self.core.document.profile_groups.clone();
        let menu_choices = self.core.profile_menu.clone();
        // The Tone Curve's histogram is of what the curves take in, rendered only
        // while its section is open; until it is, Develop's own.
        let output_histogram = self.preview.histogram.bins;
        let curve_histogram_due = self.curve_histogram_due();
        // Auto needs the decoded photo, and runs one estimate at a time.
        let auto_ready =
            self.core.document.full().is_some() && !self.core.document.auto.is_running();
        let auto_in_effect = self.auto_in_effect();
        // Upright analyses the photo's full-size image once (`start_upright`: not the
        // half-size draft it opens with) and keeps a correction for every mode.
        let upright_ready =
            self.core.document.largest().is_some() && !self.core.document.upright.is_running();
        let can_fit_camera_look = self.can_fit_camera_look();
        let fit_camera_look_unavailable = self.camera_look_unavailable();
        let hdr = self.hdr_presentation();
        let hdr_second = self.hdr_side_presentations();
        // A conversion to black & white waiting for the photo to decode.
        let pending_treatment = self
            .core
            .document
            .pending_treatment
            .as_ref()
            .map(|p| p.treatment);
        let grading_document = self.core.document.edit.history().id();
        let saved_curves = self.saved_curves();
        // The Targeted Adjustment Tool: the sliders a drag is moving, and a target
        // button's click.
        let targeted = self.targeted_weights();
        let basic_view = panels::basic::View {
            metadata: metadata.as_ref(),
            profiles: &profiles,
            profile_errors: &profile_errors,
            profile_groups: &profile_groups,
            menu_choices: &menu_choices,
            adobe: &adobe,
            community_profiles,
            community_offer: community_offer.as_ref(),
            pending_treatment,
            auto_ready,
            auto_in_effect,
            can_fit_camera_look,
            fit_camera_look_unavailable,
            hdr: &hdr,
            hdr_second: &hdr_second,
        };
        let negative_view = panels::negative::View {
            decoded: self.core.document.full().is_some(),
            auto_running: self.core.document.auto.is_running(),
            holder_in_crop: self.view.negative_holder.as_ref().is_some_and(|h| {
                h.holds(
                    self.core.document.load_id(),
                    self.core.document.edit.recipe(),
                )
            }),
        };
        // A photo whose raw defaults aren't resolved yet marks no panel.
        let edited = self
            .core
            .document
            .defaults
            .as_ref()
            .map(|d| edited_panels(self.core.document.edit.recipe(), &d.recipe))
            .unwrap_or_default();
        ui.ctx()
            .data_mut(|d| d.insert_temp(edited_panels_id(), edited));
        let mut requests = panels::Requests::default();
        let mut draft = self.begin_draft();
        let curve_grab = self.targeted_curve_grab();
        let hover_at = self.view.readout.at;
        let mut step = crate::app::develop::step_name::StepName::default();
        let mut curve_histogram_drawn = false;
        crate::app::ui::widgets::take_peeked(ui);
        {
            let view = &mut self.view;
            view.alt_view = None;
            let curve_histograms = &mut self.core.curve_histogram;
            let photo = self.core.document.colors();
            let r = &mut draft;
            let step = &mut step;
            let metadata = metadata.as_ref();
            let tab = view.edit_tab;
            if tab == EditTab::Light {
                requests.add(panels::basic::show(
                    ui,
                    step,
                    r,
                    view,
                    &basic_view,
                    &palette,
                ));
                requests.add(panels::tone_curve::show(
                    ui,
                    step,
                    r,
                    view,
                    || {
                        let shown = curve_histogram_due.and_then(|(key, image)| {
                            curve_histogram_drawn = true;
                            curve_histograms.shown(key, image)
                        });
                        panels::tone_curve::CurveBackdrop {
                            histogram: shown
                                .map_or(output_histogram, |(histogram, _)| histogram.bins),
                            hover_rgb: shown.and_then(|(_, frame)| {
                                crate::app::develop::sample_points::color_at(frame?, hover_at?)
                            }),
                        }
                    },
                    curve_grab,
                    &saved_curves,
                ));
                // Last, and closed by default, so Basic and Tone Curve come first
                // for regular photos.
                requests.add(panels::negative::show(
                    ui,
                    step,
                    r,
                    view,
                    metadata,
                    &negative_view,
                    &palette,
                ));
            }
            if tab == EditTab::Color {
                requests.add(panels::mixer::show(
                    ui, step, r, view, &photo, targeted, &palette,
                ));
                panels::color_grading::show(ui, step, r, view, grading_document);
                panels::calibration::show(ui, step, r, metadata);
            }
            if tab == EditTab::Detail {
                requests.add(panels::detail::show(ui, step, r, view, &ai_view));
            }
            if tab == EditTab::Optics {
                requests.add(panels::lens_corrections::show(
                    ui,
                    step,
                    r,
                    view,
                    metadata,
                    &lensfun_view,
                    &palette,
                ));
                requests.add(panels::transform::show(
                    ui,
                    step,
                    r,
                    view,
                    metadata,
                    upright_ready,
                    &palette,
                ));
            }
            if tab == EditTab::Effects {
                panels::effects::show(ui, step, r, metadata);
            }
        }
        self.egui_views.detail = true;
        self.egui_views.curve_histogram |= curve_histogram_drawn;
        ui.add_space(space::XXL);
        let peeked = crate::app::ui::widgets::take_peeked(ui);
        let mut profile_changed = false;
        if peeked {
            self.report_peek(
                (*draft != *self.core.document.edit.recipe()).then(|| draft.into_recipe()),
            );
        } else {
            if let Some(old) = requests.profile_changed_from.take() {
                profile_changed = true;
                if self.core.looks.menu_hover.take().is_some() {
                    self.core.presets.preview = None;
                }
                self.apply_profile_treatment(&mut draft, old.as_deref());
            }
            let primary_down = ui.input(|i| i.pointer.primary_down());
            let drag_cancelled = crate::app::ui::widgets::slider_drag_cancelled(ui.ctx());
            self.commit_pointer_draft(
                crate::app::develop::gestures::id::INSPECTOR,
                primary_down,
                drag_cancelled,
                step.take(),
                draft,
            );
        }
        self.carry_out(requests, profile_changed, ui, &adobe, adobe_key);
    }
    /// The Tone Curve histogram due for the edit shown: its key and the decoded
    /// photo, or `None` while the photo opens.
    pub(in crate::app) fn curve_histogram_due(
        &self,
    ) -> Option<(
        crate::app::develop::curve_histogram::Key,
        std::sync::Arc<crate::camera_data::CameraImage>,
    )> {
        let image = self.core.document.full()?;
        let recipe = self.effective_recipe();
        let ai = self.shown_ai_source(image, &recipe.ai_denoise);
        Some((
            crate::app::develop::curve_histogram::Key::new(image, &recipe, ai.as_ref()),
            image.clone(),
        ))
    }
    /// Carries out what the Develop panels asked for this frame.
    fn carry_out(
        &mut self,
        requests: panels::Requests,
        profile_changed: bool,
        ui: &egui::Ui,
        adobe: &[std::path::PathBuf],
        adobe_key: Option<(String, String)>,
    ) {
        let panels::Requests {
            auto: auto_request,
            profile_changed_from,
            treatment: treatment_request,
            fit_camera_look,
            auto_mix: auto_mix_request,
            curve: curve_choice,
            targeted: targeted_request,
            upright: upright_request,
            guided: guided_action,
            import_profiles,
            show_community_profiles,
            offer: offer_action,
            import_lens,
            ai_denoise: ai_action,
            lensfun: lensfun_action,
            import_folder,
            import_luts,
            import_adobe,
            manage_profiles,
            browse_looks,
            profile_hovered,
        } = requests;
        if let Some(kind) = auto_request {
            self.start_auto(kind);
        }
        let _ = profile_changed_from;
        if let Some(treatment) = treatment_request {
            self.set_treatment(treatment);
        }
        if fit_camera_look {
            self.start_camera_look();
        }
        if auto_mix_request {
            self.auto_black_white_mix();
        }
        if let Some(choice) = curve_choice {
            self.choose_point_curve(choice);
        }
        if let Some(target) = targeted_request {
            self.toggle_targeted(target);
        }
        if upright_request {
            self.start_upright();
        }
        match guided_action {
            Some(GuidedAction::Choose) => {
                if self.view.is(Tool::Guided) {
                    self.choose_guided();
                } else {
                    self.toggle_guided_tool();
                }
            }
            Some(GuidedAction::Toggle) => self.toggle_guided_tool(),
            Some(GuidedAction::Clear) => {
                self.view.guided.selected = None;
                self.set_guides(Vec::new(), "Clear Guides");
            }
            None => {}
        }
        if import_profiles {
            self.dialog(FileDialog::CameraProfile, &ui.ctx().clone());
        }
        if show_community_profiles && let Some(m) = self.core.document.metadata.clone() {
            self.core.profile_download.request(&m);
        }
        if let Some(action) = offer_action {
            self.profile_offer_action(action, &ui.ctx().clone());
        }
        if import_lens {
            self.dialog(FileDialog::LensProfile, &ui.ctx().clone());
        }
        match ai_action {
            Some(ai_denoise::Action::Install) => {
                self.install_model();
            }
            Some(ai_denoise::Action::Remove) => self.remove_ai_denoise_model(),
            Some(ai_denoise::Action::Cancel) => {
                self.core.ai_denoise_model.cancel();
            }
            None => {}
        }
        match lensfun_action {
            Some(lensfun::Action::Download) => {
                self.core.lensfun.start(
                    crate::app::develop::lensfun::Job::Install,
                    self.core.tx.clone(),
                    self.core.wake.clone(),
                );
            }
            Some(lensfun::Action::Cancel) => self.core.lensfun.cancel(),
            None => {}
        }
        if let Some(kind) = import_folder {
            self.dialog(FileDialog::ImportFolder(kind), &ui.ctx().clone());
        }
        if import_luts {
            self.open_lut_import();
        }
        if manage_profiles {
            self.open_profile_manager(&ui.ctx().clone());
        }
        if browse_looks {
            self.toggle_browse_looks();
        }
        self.egui_views.look_menu = true;
        if profile_changed {
            // A choice ends the preview without rendering: the commit above
            // renders the changed edit.
            if self.core.looks.menu_hover.take().is_some() {
                self.core.presets.preview = None;
            }
        } else {
            match profile_hovered {
                Some(profile) => self.hover_menu_profile(ui.ctx(), profile),
                None => self.end_menu_profile_hover(),
            }
        }
        // Manage Profiles may be changing the library the profiles are copied into.
        if import_adobe && self.managing_profiles() {
            self.core.messages.warn(
                "Not imported: Manage Profiles is changing the profile library. Import again when it finishes.",
            );
        } else if import_adobe && let Some(m) = self.core.document.metadata.clone() {
            let result = match self.core.libraries.profiles.destination() {
                Some(library) => crate::camera_profiles::import_readable(adobe, library),
                None => Err(anyhow::anyhow!(
                    "There is no profile library to import into"
                )),
            };
            if let Some(key) = adobe_key {
                // Imported or unreadable, none of them is worth offering again.
                if result.is_ok() {
                    self.core.adobe_profiles_mut().insert(key, Vec::new());
                } else {
                    self.core.adobe_profiles_mut().remove(&key);
                }
            }
            match result {
                Ok(done) => {
                    if !done.imported.is_empty() {
                        self.list_imported_profiles(&m);
                        ui.ctx().request_repaint();
                    }
                    let mut reasons: Vec<&str> =
                        done.skipped.iter().map(|(_, e)| e.as_str()).collect();
                    reasons.sort_unstable();
                    reasons.dedup();
                    let reasons = reasons.join("; ");
                    match (done.imported.len(), done.skipped.len()) {
                        (0, k) => self.core.messages.warn(format!(
                            "No new Adobe profiles for {} {}; skipped {k} ({reasons}).",
                            m.make, m.model
                        )),
                        (n, 0) => self.core.messages.done(format!(
                            "Imported {n} Adobe profiles for {} {}. Choose one from the Profile menu.",
                            m.make, m.model
                        )),
                        (n, k) => self.core.messages.warn(format!(
                            "Imported {n} Adobe profiles for {} {}, skipped {k} ({reasons}). Choose one from the Profile menu.",
                            m.make, m.model
                        )),
                    }
                }
                Err(e) => self
                    .core
                    .messages
                    .fail(format!("Profiles not imported: {e:#}")),
            }
        }
    }
    /// Lists the open photo's profiles again after Adobe profiles were imported
    /// for its camera. As the loader's, the raw defaults are resolved again after
    /// this frame, so changing an unedited photo's recipe is not taken for an
    /// edit; the Library's previews follow them then, once it is known whether
    /// the open photo's recipe changed.
    pub(in crate::app) fn list_imported_profiles(&mut self, m: &crate::camera_data::Metadata) {
        self.core.refresh_profile_library();
        let crate::camera_profiles::Listed {
            profiles,
            errors,
            groups,
        } = self.core.libraries.profiles.listed(m);
        let profiles = crate::app::develop::camera_look::keep_fitted_default(
            &self.core.document.profiles,
            m,
            profiles,
        );
        let _ = self.core.tx.send(crate::app::worker::Event::Profiles {
            id: self.core.document.load_id(),
            profiles,
            errors,
            groups,
            imported: true,
        });
    }
}

/// A Crop panel button that acts once the panel is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CropAction {
    Swap,
    ToggleLock,
    AutoStraighten,
}

pub(in crate::app) use crate::app::develop::ops::BANDS;
fn band_color(i: usize) -> Color32 {
    [
        Color32::from_rgb(208, 69, 61),
        Color32::from_rgb(225, 137, 55),
        Color32::from_rgb(213, 193, 61),
        Color32::from_rgb(90, 160, 92),
        Color32::from_rgb(72, 178, 178),
        Color32::from_rgb(78, 125, 207),
        Color32::from_rgb(141, 103, 191),
        Color32::from_rgb(193, 92, 165),
    ][i]
}
/// Rail colors for a mixer slider: neighbouring hues for Hue, gray to color
/// for Saturation and dark to light for Luminance.
fn hsl_gradient(palette: &theme::Palette, band: usize, channel: usize) -> (Color32, Color32) {
    let color = band_color(band);
    match channel {
        0 => (band_color((band + 7) % 8), band_color((band + 1) % 8)),
        1 => (palette.tone(Tone::DISABLED), color),
        _ => (
            palette.tone(Tone::BAR),
            color.lerp_to_gamma(Color32::WHITE, 0.45),
        ),
    }
}
/// The Color Mixer bands of Calibration's red, green and blue primaries.
const CALIBRATION_BANDS: [usize; 3] = [0, 3, 5];
/// Rail colors for slider `kind` (Hue, Saturation) of Calibration's `primary`
/// (red, green, blue), in the Color Mixer's colors. A Hue rail runs between the
/// primary's neighbouring bands the way Camera Raw's slider turns it: +100 turns
/// red toward orange, green toward aqua and blue toward purple, as the engine's
/// measured calibration changes do.
fn calibration_gradient(
    palette: &theme::Palette,
    primary: usize,
    kind: usize,
) -> (Color32, Color32) {
    hsl_gradient(palette, CALIBRATION_BANDS[primary], kind)
}
/// A panel's switch while its section is drawn; a click on it is stored after.
pub(in crate::app) struct PanelSwitch {
    panel: Panel,
    pub(in crate::app) state: PanelState,
    /// Whether the panel's settings differ from the photo's defaults, as
    /// [`Editor::controls`] found them this frame.
    pub(in crate::app) edited: bool,
}
impl PanelSwitch {
    pub(in crate::app) fn new(ui: &egui::Ui, r: &Recipe, panel: Panel) -> Self {
        Self {
            panel,
            state: r.panels.state(panel),
            edited: ui.ctx().data(|d| {
                d.get_temp::<EditedPanels>(edited_panels_id())
                    .is_some_and(|set| set.0.contains(&panel))
            }),
        }
    }
    pub(in crate::app) fn finish(self, r: &mut Recipe) {
        r.panels.set(self.panel, self.state);
    }
}
/// The edit panel's tabs. Each shows only its own panels, so every panel is a
/// click away instead of somewhere down one long list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum EditTab {
    /// Basic, Tone Curve and Negative.
    #[default]
    Light,
    /// Color Mixer or B&W, Color Grading and Calibration.
    Color,
    Detail,
    /// Lens Corrections and Transform.
    Optics,
    Effects,
}
impl EditTab {
    pub(in crate::app) const ALL: [EditTab; 5] = [
        EditTab::Light,
        EditTab::Color,
        EditTab::Detail,
        EditTab::Optics,
        EditTab::Effects,
    ];
    pub(in crate::app) fn label(self) -> &'static str {
        match self {
            EditTab::Light => "Light",
            EditTab::Color => "Color",
            EditTab::Detail => "Detail",
            EditTab::Optics => "Optics",
            EditTab::Effects => "Effects",
        }
    }
    /// The tab's icon, for the tab styles that show one.
    pub(in crate::app) fn icon(self) -> Icon {
        match self {
            EditTab::Light => Icon::Sun,
            EditTab::Color => Icon::Palette,
            EditTab::Detail => Icon::Focus,
            EditTab::Optics => Icon::Aperture,
            EditTab::Effects => Icon::Sparkles,
        }
    }
}
#[cfg(test)]
impl EditTab {
    /// The tab that shows the section titled `title`.
    pub(in crate::app) fn showing(title: &str) -> EditTab {
        match title {
            "Basic" | "Tone Curve" | "Negative" => EditTab::Light,
            "Color Mixer" | "B&W" | "Color Grading" | "Calibration" => EditTab::Color,
            "Detail" => EditTab::Detail,
            "Lens Corrections" | "Transform" => EditTab::Optics,
            "Effects" => EditTab::Effects,
            _ => panic!("no section titled {title:?}"),
        }
    }
}
/// The panels whose settings differ from the open photo's defaults this frame.
#[derive(Clone, Default)]
struct EditedPanels(std::collections::BTreeSet<Panel>);
fn edited_panels_id() -> egui::Id {
    egui::Id::new("rawmakase-edited-panels")
}
/// The panels with a section in the edit panel whose settings in `r` differ
/// from `defaults`, the photo's raw defaults.
fn edited_panels(r: &Recipe, defaults: &Recipe) -> EditedPanels {
    EditedPanels(
        [
            Panel::ToneCurve,
            Panel::ColorMixer,
            Panel::BlackWhiteMix,
            Panel::ColorGrading,
            Panel::Detail,
            Panel::LensCorrections,
            Panel::Transform,
            Panel::Effects,
            Panel::Calibration,
        ]
        .into_iter()
        .filter(|p| p.is_edited(r, defaults))
        .collect(),
    )
}
/// Marks a slider row a Targeted Adjustment Tool drag is moving, more strongly the
/// larger its `share` of the drag.
fn highlight_targeted(ui: &egui::Ui, row: Rect, share: f32) {
    if share <= 0. {
        return;
    }
    let painter = ui.painter();
    painter.rect_filled(
        row,
        radius::CONTROL,
        Color32::from_white_alpha((6. + 16. * share) as u8),
    );
    painter.rect_filled(
        Rect::from_min_size(row.left_top(), Vec2::new(3., row.height())),
        1.5,
        theme::palette(ui.ctx())
            .tone(Tone::STRONG)
            .gamma_multiply(0.4 + 0.6 * share),
    );
}
/// The Targeted Adjustment Tool's shortcut ending in `key`, as the tooltips show it.
fn targeted_shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("⌘⌥⇧{key}")
    } else {
        format!("Ctrl+Alt+Shift+{key}")
    }
}
/// Group heading with space separating it from the previous adjustments. It
/// sits nearer the group it names than the group before it.
pub(in crate::app::develop::panels) fn subheading(ui: &mut egui::Ui, text: &str) -> Rect {
    subheading_shown_as(ui, text, text)
}
/// A [`subheading`] for the group `text` that shows `shown` instead, a shorter
/// name where the caption line is crowded, as Lightroom's "WB".
fn subheading_shown_as(ui: &mut egui::Ui, text: &str, shown: &str) -> Rect {
    crate::app::ui::widgets::set_edit_context(ui, text);
    if !crate::app::ui::widgets::at_section_start(ui) {
        ui.add_space(space::L);
    }
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.), Sense::hover());
    // A caption under the panel's title: smaller and quieter than the title,
    // and set apart from the sentence-case slider labels by its capitals.
    ui.painter().text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        shown.to_uppercase(),
        role::CAPTION.font(),
        theme::palette(ui.ctx()).tone(role::CAPTION.tone),
    );
    ui.add_space(space::XS);
    rect
}
/// A [`subheading`] that folds the controls under it: a click on its row opens
/// or closes them, and a chevron at its end says which. It starts open when
/// `edited`, so folding never hides an edit the photo opens with. Returns
/// whether it is open.
fn folding_subheading(ui: &mut egui::Ui, text: &str, edited: bool) -> bool {
    let id = ui.id().with(("folding-subheading", text));
    let open = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(edited);
    let row = subheading(ui, text);
    let response = ui
        .interact(row, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::CollapsingHeader, true, open, text)
    });
    let palette = theme::palette(ui.ctx());
    icons::paint_at(
        ui.painter(),
        if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        subheading_tool_rect(row).center(),
        12.,
        palette.tone(if response.hovered() {
            Tone::SOFT
        } else {
            Tone::DISABLED
        }),
    );
    let open = open != response.clicked();
    ui.ctx().data_mut(|d| d.insert_temp(id, open));
    open
}
/// Where a tool button, such as a color selector, sits on a [`subheading`]'s
/// `row`: at the far right, clear of the heading's text. Its icon ends where
/// the slider values and switches end; its hover fill reaches past them, as
/// theirs do.
pub(in crate::app::develop::panels) fn subheading_tool_rect(row: Rect) -> Rect {
    Rect::from_center_size(
        Pos2::new(row.right() - 13. + space::S, row.center().y),
        Vec2::new(26., 20.),
    )
}
/// A group's [`subheading`] with one full-width row under it, as tall as a
/// drop-down: Basic's Profile. `add` lays out the row and
/// gets the caption's row too, for the group's tools at its end.
fn captioned_control<R>(
    ui: &mut egui::Ui,
    caption: &str,
    add: impl FnOnce(&mut egui::Ui, Rect) -> R,
) -> R {
    let heading = subheading(ui, caption);
    let (row, _) = ui.allocate_exact_size(
        Vec2::new(
            ui.available_width(),
            crate::app::ui::widgets::DROPDOWN_HEIGHT,
        ),
        Sense::hover(),
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(row)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            add(ui, heading)
        },
    )
    .inner
}
/// A caption above a full-width control, such as a drop-down, on the slider grid.
fn stacked_control<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.add_space(space::M);
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 50.), Sense::hover());
    ui.painter().text(
        row.left_top() + Vec2::new(0., 9.),
        egui::Align2::LEFT_CENTER,
        label,
        role::CONTROL_LABEL.font(),
        theme::palette(ui.ctx()).tone(role::CONTROL_LABEL.tone),
    );
    let rect = Rect::from_min_max(row.min + Vec2::new(0., 22.), row.max);
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            add(ui)
        },
    )
    .inner
}

/// The slot a panel switch is drawn in.
const SWITCH: Vec2 = Vec2::new(26., 20.);
/// The space between the slot's ends and the 20 pt track drawn in it.
const SWITCH_TRACK_INSET: f32 = 3.;

/// An on/off option as a caption with a switch at the row's end. In a narrow
/// panel a long caption ends in an ellipsis short of the switch, the whole of
/// it in the row's hover text.
pub(in crate::app::develop::panels) fn switch_row(
    ui: &mut egui::Ui,
    on: &mut bool,
    label: &str,
    tip: &str,
) {
    let (row, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.), Sense::click());
    let slot = Rect::from_center_size(
        row.right_center() - Vec2::new(SWITCH.x / 2. - SWITCH_TRACK_INSET, 0.),
        SWITCH,
    );
    let color = theme::palette(ui.ctx()).tone(if ui.is_enabled() {
        role::CONTROL_LABEL.tone
    } else {
        Tone::DISABLED
    });
    let mut job = egui::text::LayoutJob::single_section(
        label.to_owned(),
        egui::TextFormat::simple(role::CONTROL_LABEL.font(), color),
    );
    job.wrap =
        egui::text::TextWrapping::truncate_at_width((slot.left() - space::S - row.left()).max(0.));
    let caption = ui.painter().layout_job(job);
    let elided = caption.elided;
    ui.painter().galley(
        Pos2::new(row.left(), row.center().y - caption.size().y / 2.),
        caption,
        color,
    );
    let tip = if elided {
        format!("{label}\n\n{tip}")
    } else {
        tip.to_owned()
    };
    let switch =
        crate::app::ui::widgets::switch_in(ui, slot, response.id.with("switch"), *on, label);
    if response
        .on_hover_text(&tip)
        .on_disabled_hover_text(&tip)
        .clicked()
        || switch.clicked()
    {
        *on = !*on;
    }
}

/// A labelled control row aligned with the adjustment labels. Long control
/// text is truncated so profile and lens names cannot widen the panel.
fn control_row<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let column = label_column(ui);
    let (row, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.), Sense::hover());
    ui.painter().text(
        row.left_center(),
        egui::Align2::LEFT_CENTER,
        label,
        role::CONTROL_LABEL.font(),
        theme::palette(ui.ctx()).tone(role::CONTROL_LABEL.tone),
    );
    let rect = Rect::from_min_max(
        Pos2::new(row.left() + column + LABEL_GAP, row.top()),
        row.max,
    );
    row_contents(ui, rect, add)
}
/// Lays out a row's controls left to right in `rect`, truncating long text.
fn row_contents<R>(ui: &mut egui::Ui, rect: Rect, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = space::XS;
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            add(ui)
        },
    )
    .inner
}
/// Defringe's Amount and hue range for Purple, then Green. Double-clicking a hue
/// resets it to that color's own default range.
pub(in crate::app) fn defringe_sliders(
    ui: &mut egui::Ui,
    step: &mut StepName,
    e: &mut crate::model::effects::Effects,
) {
    for (i, name, hue) in [(0, "Purple", [0.55, 0.9]), (1, "Green", [0.2, 0.5])] {
        ui.push_id(("defringe", i), |ui| {
            slider_with(
                ui,
                step,
                &format!("{name} Amount"),
                &mut e.defringe[i],
                0. ..=1.,
                0.,
                Some((20., 0)),
                None,
            );
            let defaults = crate::model::effects::DEFRINGE_RANGES[i];
            let [lo, hi] = &mut e.defringe_ranges[i];
            let colors = hue.map(|h| {
                let c = crate::develop::color::hue_rgb(h).map(|v| (v * 180.) as u8);
                Color32::from_rgb(c[0], c[1], c[2])
            });
            let low = slider_with(
                ui,
                step,
                &format!("{name} Hue"),
                lo,
                0. ..=(*hi - 0.1).max(0.),
                defaults[0],
                None,
                Some((colors[0], colors[1])),
            );
            let upper = format!("{name} Hue upper end");
            let high = ui
                .push_id("hi", |ui| {
                    slider_styled(
                        ui,
                        step,
                        "",
                        hi,
                        (*lo + 0.1).min(1.)..=1.,
                        defaults[1],
                        SliderStyle {
                            name: Some(&upper),
                            gradient: Some((colors[0], colors[1])),
                            ..SliderStyle::default()
                        },
                    )
                })
                .inner;
            // One range, as in Lightroom: resetting either end resets both, so the
            // other end never keeps the default out of reach.
            let events = [low, high];
            if events.contains(&SliderEvent::Peeked) {
                [*lo, *hi] = defaults;
            }
            if events.contains(&SliderEvent::Reset) {
                [*lo, *hi] = defaults;
                // Named after the whole range, not the end the slider clamped.
                step.name(
                    format!("Defringe {name} Hue"),
                    format!("{:.0} / {:.0}", defaults[0] * 100., defaults[1] * 100.),
                );
            }
        });
    }
}
fn eyedropper_icon(painter: &egui::Painter, c: Pos2, strong: bool) {
    let color = theme::palette(painter.ctx()).tone(if strong { Tone::STRONG } else { Tone::LABEL });
    icons::paint_at(painter, Icon::Eyedropper, c, 14., color);
}
/// What the experimental label's tooltip says in the Remove drawer.
const UNMEASURED: &str = "Not yet measured against Lightroom. Spots are saved apart \
     from the rest of the edit, so older RAWmakase releases open the photo without them.";
const RED_EYE_NOTE: &str = "Fitted to Camera Raw on synthetic eyes. Corrections are saved apart \
     from the rest of the edit, so older RAWmakase releases open the photo without them.";
/// Draws a quiet `Experimental · early version` tag on the right side of a
/// drawer's caption band, keeping the tooltip without spending a separate row
/// above the content. Where that would run into the drawer's caption `name`,
/// in a narrow panel, it says only `Experimental`.
fn experimental_tag(ui: &mut egui::Ui, header: Rect, name: &str, note: &str) {
    let palette = theme::palette(ui.ctx());
    // Where [`crate::app::ui::widgets::panel_caption`] ends its title.
    let caption_end = header.left()
        + space::M
        + ui.painter()
            .layout_no_wrap(
                name.to_owned(),
                role::PANEL_TITLE.font(),
                palette.tone(role::PANEL_TITLE.tone),
            )
            .size()
            .x;
    let tag = |words: &str| {
        ui.painter().layout_no_wrap(
            words.into(),
            egui::FontId::proportional(text::MICRO),
            palette.warning(),
        )
    };
    let mut galley = tag("Experimental · early version");
    if header.right() - space::M - galley.size().x < caption_end + space::S {
        galley = tag("Experimental");
    }
    let pos = Pos2::new(
        header.right() - space::M - galley.size().x,
        header.center().y - galley.size().y / 2.,
    );
    let rect = Rect::from_min_size(pos, galley.size()).expand(space::XS);
    ui.painter().galley(pos, galley, palette.warning());
    let response = ui.interact(rect, ui.id().with("experimental-tag"), Sense::hover());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Label,
            true,
            "Experimental · early version",
        )
    });
    response.on_hover_text(note);
}
/// The app's tools whose drawers open in place of Develop's adjustments, as
/// the rail lists them, with their tooltips and the drawer's caption. Red
/// Eye has no shortcut, as in Lightroom. Extensions' generators follow them,
/// each a tool named and drawn by its extension.
pub(in crate::app) const DRAWER_TOOLS: [(Tool, &str, &str); 4] = [
    (Tool::Crop, "Crop & Straighten · R", "Crop & Straighten"),
    (
        Tool::Remove,
        "Spot Removal: Heal and Clone · Q",
        "Spot Removal",
    ),
    (Tool::RedEye, "Red Eye Correction", "Red Eye"),
    (Tool::Mask, "Masking · Shift+W", "Masking"),
];
/// The slider grid's label column in the tool drawers, wide enough for
/// their longest captions ("Orientation", "Range High").
pub(in crate::app) const DRAWER_LABEL_COLUMN: f32 = 68.;
/// The height of the Crop drawer's controls, centred in their 26 pt rows.
const CROP_CONTROL: f32 = 22.;
/// The Crop aspect's padlock, a button: closed while drags keep the crop's aspect,
/// open while it is Free. Clicking it, or A, locks or unlocks it.
fn aspect_lock(ui: &mut egui::Ui, locked: bool) -> egui::Response {
    let (icon, label, hint) = if locked {
        (Icon::AspectLocked, "Aspect locked", "Unlock aspect · A")
    } else {
        (Icon::AspectUnlocked, "Aspect unlocked", "Lock aspect · A")
    };
    // Selected while locked, as the Ruler button is while armed: the shackle alone
    // is too small a difference to see.
    let response = ui.add_sized(
        [CROP_CONTROL, CROP_CONTROL],
        egui::Button::new("").selected(locked),
    );
    let ink = if locked {
        ui.visuals().selection.stroke.color
    } else {
        ui.style().interact(&response).fg_stroke.color
    };
    icons::paint_at(ui.painter(), icon, response.rect.center(), 14., ink);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    response.on_hover_text(hint)
}
/// A Crop drawer button showing `icon`, `width` wide, named for screen readers
/// by its hover text `hover`.
fn crop_icon_button(ui: &mut egui::Ui, icon: Icon, width: f32, hover: &str) -> egui::Response {
    let response = ui.add_sized([width, CROP_CONTROL], egui::Button::new(""));
    let ink = ui.style().interact(&response).fg_stroke.color;
    icons::paint_at(ui.painter(), icon, response.rect.center(), 14., ink);
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, hover));
    response.on_hover_text(hover)
}
/// A tool drawer's contents, at the adjustments sections' margins.
fn drawer_frame() -> egui::Frame {
    egui::Frame::new().inner_margin(egui::Margin {
        left: inset::PANEL as i8,
        right: inset::PANEL as i8,
        top: space::M as i8,
        bottom: space::L as i8,
    })
}
/// Whether `tool` has a drawer in place of the adjustments.
pub(in crate::app) fn has_drawer(tool: Tool) -> bool {
    tool == Tool::AiRetouch || DRAWER_TOOLS.iter().any(|(t, ..)| *t == tool)
}
/// Whether `tool`'s drawer manages its own vertical scrolling, so part of it
/// (Masking's mask list) can stay pinned while the controls below scroll.
pub(in crate::app) fn drawer_scrolls_itself(tool: Tool) -> bool {
    tool == Tool::Mask
}
/// A drawer tool's icon on the rail, a Lucide outline as its tabs' are.
pub(in crate::app) fn tool_icon(tool: Tool) -> Icon {
    match tool {
        Tool::Crop => Icon::Crop,
        Tool::Remove => Icon::Bandage,
        Tool::RedEye => Icon::Eye,
        _ => Icon::MaskTool,
    }
}

/// A small button on a line of its own, starting at the slider rails where
/// it fits there and at the panel's edge where it doesn't, its label wrapping
/// if even that is too narrow, so it never widens the panel.
fn rail_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let rails = control_left(ui);
    let indent = if rails + crate::app::ui::widgets::button_width(ui, label) <= ui.available_width()
    {
        rails
    } else {
        0.
    };
    ui.horizontal(|ui| {
        if indent > 0. {
            ui.add_space(indent);
        }
        ui.add(egui::Button::new(label).small().wrap())
    })
    .inner
}

/// [`setting_control`] for a Basic slider, which the `.` and `,` keys select for
/// `+` and `-` to step (`basic_keys`): its label lights up while it is the
/// `selected` one, and a click on the label selects it. While Slider Keys
/// moves a slider (`moved`), that one alone is lit. A slider Auto sets returns
/// itself when Shift-double-clicked, for its Auto value alone; the slider's event
/// comes with it.
#[expect(clippy::too_many_arguments)]
fn basic_control(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    id: ParameterId,
    default: f32,
    photo: Option<&crate::camera_data::Metadata>,
    selected: &mut Option<ParameterId>,
    moved: Option<ParameterId>,
) -> (Option<AutoSlider>, SliderEvent) {
    let canonical = basic_keys::canonical(id);
    let lit = moved.or(*selected) == Some(canonical) && basic_keys::enabled(id, photo);
    let auto = AutoSlider::new(id);
    let event = crate::model::edit::change_setting(r, id, photo, |r| {
        keyed_setting_slider(ui, step, id, id.value_mut(r), default, lit, auto.is_some())
    });
    if event == SliderEvent::LabelClicked {
        *selected = Some(canonical);
        ui.ctx().request_repaint();
    }
    (auto.filter(|_| event == SliderEvent::Auto), event)
}
/// The slider for develop setting `id`, and what changing it implies for the rest
/// of the recipe (`model::edit`).
fn setting_control(
    ui: &mut egui::Ui,
    step: &mut StepName,
    r: &mut Recipe,
    id: ParameterId,
    default: f32,
    photo: Option<&crate::camera_data::Metadata>,
) {
    crate::model::edit::change_setting(r, id, photo, |r| {
        setting_slider(ui, step, id, id.value_mut(r), default)
    });
}

/// The color a clipping triangle lights in, `None` unlit: from the clipped channels
/// of the histogram shown, the HDR master's (`hdr`) or the SDR rendition's, as
/// Lightroom's. Where the master judges the clipping warning (`master_judges`,
/// [`crate::app::Editor::hdr_threshold`]), the highlight triangle stays unlit, as
/// Lightroom Classic 15.6's did for light within and beyond the display's headroom,
/// or flattened at a limit below [`HDR_SPAN`], but for light past the HDR histogram's
/// end, by its channels, as Lightroom's lit white then; and while the SDR histogram
/// stands in for the HDR one.
fn triangle_light(
    histogram: &crate::rendered::Histogram,
    hdr: Option<&crate::rendered::HdrHistogram>,
    side: ClipSide,
    master_judges: bool,
) -> Option<Color32> {
    let channels = match (hdr, side) {
        // Past the end, beyond the rounding a neutral channel at it gets through the
        // conversion to the histogram's primaries.
        (Some(h), ClipSide::Highlights) if master_judges => {
            clipping::clipped_share(h.past_shown, h.total())
        }
        (None, ClipSide::Highlights) if master_judges => return None,
        (Some(h), ClipSide::Shadows) => clipping::clipped_share(h.shadows, h.total()),
        _ => clipping::clipped_channels(histogram, side),
    };
    clipping::indicator_color(channels).map(rgb)
}

/// The HDR readout's colors for light above white the display shows and beyond it:
/// Lightroom's ([`WITHIN_HEADROOM`], [`BEYOND_HEADROOM`]) on a dark palette; on a
/// light one, darker shades of them, which its light panel leaves legible.
fn readout_shades(light: bool) -> [Color32; 2] {
    match light {
        false => [WITHIN_HEADROOM, BEYOND_HEADROOM],
        true => [Color32::from_rgb(140, 95, 0), Color32::from_rgb(185, 0, 0)],
    }
}

/// Light above white the display shows, as Lightroom marks it.
const WITHIN_HEADROOM: Color32 = rgb(crate::rendered::HdrLight::WITHIN_COLOR);
/// Light beyond the display's headroom or at the HDR limit.
const BEYOND_HEADROOM: Color32 = rgb(crate::rendered::HdrLight::BEYOND_COLOR);
const fn rgb([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}
/// The share of an HDR histogram's width its SDR section takes, from black to
/// graphics white, as Lightroom Classic 15.6's (about half); [`HDR_SPAN`] stops above
/// white share the rest.
const SDR_SHARE: f32 = 0.5;
/// The stops above graphics white an HDR histogram spans, whatever the HDR limit, as
/// Lightroom Classic 15.6's: light past them is counted at its right end.
const HDR_SPAN: f32 = crate::rendered::HDR_SHOWN_STOPS;

/// Where, in stops above graphics white, an HDR histogram marks what a display with
/// `headroom` (linear) can't show, dimmed under a red bar: from the headroom, while it
/// lies within [`HDR_SPAN`]; past it, at the last bar, while light piled there lies
/// beyond the headroom too; otherwise nowhere.
fn beyond_marked_from(h: &crate::rendered::HdrHistogram, headroom: f32) -> Option<f32> {
    let shown = headroom.log2();
    let last = HDR_SPAN - 1. / crate::rendered::HDR_BINS_PER_STOP as f32;
    // Light past the headroom, beyond the rounding light at it gets through the
    // primaries, marks the last bar whole wherever the headroom falls in it.
    if h.brightest > headroom * crate::rendered::WHITE_ROUNDING {
        return Some(shown.min(last));
    }
    (shown < HDR_SPAN).then_some(shown)
}

/// The alpha of the clipping warning's tint over an HDR histogram's sections, about
/// Lightroom Classic 15.6's (measured on screen: an eighth of the warning's color).
const HDR_TINT: u8 = 32;

/// `c` as the clipping warning's tint over an HDR histogram ([`HDR_TINT`]).
fn tinted(c: Color32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), HDR_TINT)
}

/// How an HDR histogram shades its HDR section, as `(from, to, fill)` in stops above
/// graphics white, for a display with `headroom` (linear): what the display can't show
/// dimmed ([`beyond_marked_from`]). While the clipping warning's highlights judge the
/// master (`warned`), as Lightroom Classic 15.6's: tinted faintly in the warning's
/// colors instead, [`WITHIN_HEADROOM`] up to the headroom and [`BEYOND_HEADROOM`] from
/// it to the HDR limit, and dimmed past the limit, where no neutral light reaches.
fn hdr_sections(
    h: &crate::rendered::HdrHistogram,
    headroom: f32,
    warned: bool,
) -> Vec<(f32, f32, Color32)> {
    let dim = Color32::from_black_alpha(110);
    let from = beyond_marked_from(h, headroom);
    if !warned {
        return from
            .map(|from| vec![(from, HDR_SPAN, dim)])
            .unwrap_or_default();
    }
    let tint = tinted;
    let limit = h.limit.clamp(0., HDR_SPAN);
    let edge = from.unwrap_or(HDR_SPAN).clamp(0., limit);
    [
        (0., edge, tint(WITHIN_HEADROOM)),
        (edge, limit, tint(BEYOND_HEADROOM)),
        (limit, HDR_SPAN, dim),
    ]
    .into_iter()
    .filter(|(from, to, _)| to > from)
    .collect()
}

/// Where `stops` above graphics white falls across an HDR histogram:
/// [`SDR_SHARE`] at white, 1 at [`HDR_SPAN`] and beyond.
fn hdr_x(stops: f32) -> f32 {
    SDR_SHARE + (1. - SDR_SHARE) * (stops / HDR_SPAN).clamp(0., 1.)
}

/// One bar of the histogram: its span across it (0–1), its height per channel as a
/// density (pixels per 1/256 of the width, so bars of any width compare), and
/// whether it sets the scale.
#[derive(Debug)]
struct Column {
    from: f32,
    to: f32,
    counts: [f32; 3],
    scaled: bool,
}

/// Bins spread evenly from `from` to `to`, lightly smoothed. The two at each end
/// (the clipped ones in SDR) don't set the scale.
fn sdr_columns(bins: &[[u32; 256]; 3], from: f32, to: f32) -> Vec<Column> {
    let step = (to - from) / 256.;
    spread(
        &bins.map(|c| c.to_vec()),
        |i| (from + step * i as f32, from + step * (i + 1) as f32),
        |i| (2..254).contains(&i),
    )
}

/// An HDR histogram's bars: its SDR section, then each bin above white up to
/// [`HDR_SPAN`] stops. Light past them goes in the last bin, which, holding what
/// piles up there, doesn't set the scale.
fn hdr_columns(h: &crate::rendered::HdrHistogram) -> Vec<Column> {
    use crate::rendered::HDR_BINS_PER_STOP;
    let per = HDR_BINS_PER_STOP as f32;
    let n = ((HDR_SPAN * per) as usize).clamp(1, h.hdr[0].len());
    // The last bar holds its bin and the light past the span, unsmoothed: light
    // flattened at the end, which a primaries conversion splits across it, stays
    // there, and sets no scale.
    let bins = h.hdr.map(|c| c[..n - 1].to_vec());
    let mut columns = sdr_columns(&h.sdr, 0., SDR_SHARE);
    columns.extend(spread(
        &bins,
        |i| (hdr_x(i as f32 / per), hdr_x((i + 1) as f32 / per)),
        |_| true,
    ));
    let (from, to) = (hdr_x((n - 1) as f32 / per), hdr_x(n as f32 / per));
    let width = ((to - from) * 256.).max(1e-6);
    columns.push(Column {
        from,
        to,
        counts: h.hdr.map(|c| c[n - 1..].iter().sum::<u32>() as f32 / width),
        scaled: false,
    });
    columns
}

/// `bins` as columns at `span(i)`, smoothed over their neighbours, as densities.
fn spread(
    bins: &[Vec<u32>; 3],
    span: impl Fn(usize) -> (f32, f32),
    scaled: impl Fn(usize) -> bool,
) -> Vec<Column> {
    let n = bins[0].len();
    (0..n)
        .map(|i| {
            let (from, to) = span(i);
            let width = ((to - from) * 256.).max(1e-6);
            let smooth = |c: usize| {
                let at = |j: isize| bins[c][j.clamp(0, n as isize - 1) as usize] as f32;
                let i = i as isize;
                (at(i - 1) + 2. * at(i) + at(i + 1)) / 4.
            };
            Column {
                from,
                to,
                counts: [0, 1, 2].map(|c| smooth(c) / width),
                scaled: scaled(i),
            }
        })
        .collect()
}

#[cfg(test)]
mod histogram_tests {
    use super::*;

    /// The SDR histogram's bars are 256 across the histogram, each its bin's count
    /// smoothed with its neighbours'; the two at each end don't set the scale.
    #[test]
    fn sdr_bars_span_the_histogram() {
        let mut bins = [[0u32; 256]; 3];
        bins[1][128] = 40;
        let columns = sdr_columns(&bins, 0., 1.);
        assert_eq!(columns.len(), 256);
        assert!((columns[255].to - 1.).abs() < 1e-6);
        assert_eq!(columns[128].counts[1], 20.);
        assert!(!columns[0].scaled && columns[2].scaled && !columns[254].scaled);
    }

    /// An HDR histogram is Lightroom Classic 15.6's: SDR up to white over half its
    /// width, then four stops above it whatever the HDR limit, with light past them in
    /// its last bar; bars of any width compare.
    #[test]
    fn hdr_bars_split_at_white_and_span_four_stops() {
        for (peak, pixels) in [
            (4., vec![[0.5; 3], [2.; 3], [3.9; 3]]),
            (256., vec![[0.5; 3], [2.; 3], [3.9; 3], [100.; 3]]),
        ] {
            let master = crate::rendered::HdrImage {
                width: pixels.len() as u32,
                height: 1,
                pixels,
                peak,
            };
            let h = master.histogram();
            let columns = hdr_columns(&h);
            let per = crate::rendered::HDR_BINS_PER_STOP;
            assert_eq!(columns.len(), 256 + 4 * per, "limit {}", h.limit);
            assert!((columns[255].to - SDR_SHARE).abs() < 1e-6);
            assert!((SDR_SHARE - 0.5).abs() < 1e-6);
            assert!((columns.last().unwrap().to - 1.).abs() < 1e-6);
            assert!((hdr_x(2.) - (SDR_SHARE + (1. - SDR_SHARE) / 2.)).abs() < 1e-6);
            assert_eq!(hdr_x(5.), 1.);
            // Two stops above white start the second half of the HDR section.
            assert!((columns[256 + 2 * per].from - hdr_x(2.)).abs() < 1e-6);
            // Each HDR bin is wider than an SDR one, so its count stands for less;
            // light past four stops is counted in the last bar.
            let total: f32 = columns[256..]
                .iter()
                .map(|c| c.counts[1] * (c.to - c.from) * 256.)
                .sum();
            let above = h.hdr[1].iter().sum::<u32>() as f32;
            assert!((total - above).abs() < 1e-3, "{total}");
            assert!(!columns.last().unwrap().scaled);
        }
    }

    /// Light past the HDR histogram's four stops piles in its last bar only: it
    /// spreads into no other bar and sets no scale, however much of it there is.
    #[test]
    fn light_past_four_stops_stays_in_the_last_bar() {
        let mut pixels = vec![[40.; 3]; 4000];
        pixels.extend(vec![[0.5; 3]; 20]);
        let master = crate::rendered::HdrImage {
            width: pixels.len() as u32,
            height: 1,
            pixels,
            peak: 256.,
        };
        let columns = hdr_columns(&master.histogram());
        let n = columns.len();
        assert_eq!(columns[n - 2].counts, [0.; 3], "spread before the last bar");
        assert!(columns[n - 1].counts.iter().all(|&c| c > 0.));
        let scale = columns
            .iter()
            .filter(|c| c.scaled)
            .flat_map(|c| c.counts)
            .fold(0f32, f32::max);
        assert!(scale <= 20., "{scale}");
    }

    /// Neutral light flattened at a four-stop limit, which the conversion to sRGB
    /// primaries splits across the end, stays in the last bar: none is smoothed into
    /// the bar before it, which sets the scale.
    #[test]
    fn light_at_four_stops_stays_in_the_last_bar() {
        let mut pixels = vec![[15.9999; 3]; 4000];
        pixels.extend(vec![[0.5; 3]; 20]);
        let master = crate::rendered::HdrImage {
            width: pixels.len() as u32,
            height: 1,
            pixels,
            peak: 16.,
        };
        let columns = hdr_columns(&master.histogram());
        let n = columns.len();
        assert_eq!(columns[n - 2].counts, [0.; 3]);
        assert!(columns[n - 1].counts.iter().all(|&c| c > 0.));
    }

    /// Where the display shows four stops or more, what it can't show of the light
    /// piled past them is still marked, at the last bar; light within it isn't.
    #[test]
    fn light_past_the_headroom_in_the_last_bar_is_marked() {
        let master = |v: f32| {
            crate::rendered::HdrImage {
                width: 1,
                height: 1,
                pixels: vec![[v; 3]],
                peak: 256.,
            }
            .histogram()
        };
        let last = HDR_SPAN - 1. / crate::rendered::HDR_BINS_PER_STOP as f32;
        assert_eq!(beyond_marked_from(&master(3.), 2.), Some(1.));
        assert_eq!(beyond_marked_from(&master(40.), 32.), Some(last));
        assert_eq!(beyond_marked_from(&master(20.), 32.), None);
        assert_eq!(beyond_marked_from(&master(3.), 32.), None);
        // Light past the headroom in the same bin as it: marked.
        assert_eq!(beyond_marked_from(&master(32.2), 32.1), Some(last));
        assert_eq!(
            beyond_marked_from(&master(32.), 32.),
            None,
            "at the headroom"
        );
        // A headroom within the last bar, light past it piled there: the whole bar.
        assert_eq!(beyond_marked_from(&master(32.), 15.99), Some(last));
    }
}

#[cfg(test)]
#[path = "inspector/editor_tests.rs"]
mod editor_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Each Calibration primary's Hue rail runs from the hue below the primary to
    /// the one above it, the way the measured sliders turn it (+100 turns red toward
    /// orange, green toward aqua and blue toward purple), and its Saturation rail
    /// from gray to the primary.
    #[test]
    fn calibration_rails_turn_each_primary_the_way_its_slider_does() {
        let palette = theme::Palette::DEFAULT;
        let hue = |c: Color32| egui::ecolor::Hsva::from(c).h * 360.;
        // How far `to` lies around the wheel from `from`, in −180°–180°.
        let turn = |from: f32, to: f32| (to - from + 540.).rem_euclid(360.) - 180.;
        for (primary, name) in ["red", "green", "blue"].into_iter().enumerate() {
            let color = band_color(CALIBRATION_BANDS[primary]);
            let (left, right) = calibration_gradient(&palette, primary, 0);
            let (l, r) = (turn(hue(color), hue(left)), turn(hue(color), hue(right)));
            assert!(
                (-75.0..-10.).contains(&l),
                "{name} Hue rail starts {l}° away"
            );
            assert!((10.0..75.).contains(&r), "{name} Hue rail ends {r}° away");
            let (gray, full) = calibration_gradient(&palette, primary, 1);
            assert!(
                egui::ecolor::Hsva::from(gray).s < 0.1,
                "{name} Saturation rail starts gray"
            );
            assert_eq!(full, color, "{name} Saturation rail ends at the primary");
        }
    }

    /// The HDR readout's shades stay legible on the panel they're written on: at least
    /// 3:1 against the light palette's panel and surface greys, and the dark one's.
    #[test]
    fn hdr_readout_shades_are_legible_on_either_palette() {
        let luminance = |c: Color32| {
            let lin = |v: u8| {
                let v = f32::from(v) / 255.;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
        };
        let contrast = |a: Color32, b: Color32| {
            let (a, b) = (luminance(a), luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for (light, backgrounds) in [(true, [210, 222]), (false, [35, 52])] {
            for shade in readout_shades(light) {
                for gray in backgrounds {
                    let ratio = contrast(shade, Color32::from_gray(gray));
                    assert!(ratio >= 3., "{shade:?} on {gray}: {ratio:.2}");
                }
            }
        }
    }

    /// With the clipping warning's highlights on an HDR edit, the HDR section is
    /// tinted as Lightroom Classic 15.6 tints it: the warning's light color, faintly,
    /// from white to the display's headroom, and its beyond color from there to the
    /// HDR limit, in place of the dimming; past the limit it stays dimmed. Without the
    /// warning only what the display can't show is dimmed, as before.
    #[test]
    fn the_clipping_warning_tints_the_hdr_sections() {
        let master = |pixels: Vec<[f32; 3]>, peak: f32| {
            crate::rendered::HdrImage {
                width: pixels.len() as u32,
                height: 1,
                pixels,
                peak,
            }
            .histogram()
        };
        let tint = |c: Color32| Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), HDR_TINT);
        let (within, beyond, dim) = (
            tint(WITHIN_HEADROOM),
            tint(BEYOND_HEADROOM),
            Color32::from_black_alpha(110),
        );
        let limit = 2.3f32;
        let h = master(vec![[0.5; 3], [3.; 3]], limit.exp2());
        let close = |got: Vec<(f32, f32, Color32)>, want: &[(f32, f32, Color32)]| {
            assert_eq!(got.len(), want.len(), "{got:?}");
            for (g, w) in got.iter().zip(want) {
                assert!(
                    (g.0 - w.0).abs() < 1e-4 && (g.1 - w.1).abs() < 1e-4,
                    "{got:?}"
                );
                assert_eq!(g.2, w.2, "{got:?}");
            }
        };
        close(hdr_sections(&h, 2., false), &[(1., HDR_SPAN, dim)]);
        close(
            hdr_sections(&h, 2., true),
            &[
                (0., 1., within),
                (1., limit, beyond),
                (limit, HDR_SPAN, dim),
            ],
        );
        // An SDR display: all of it beyond.
        close(
            hdr_sections(&h, 1., true),
            &[(0., limit, beyond), (limit, HDR_SPAN, dim)],
        );
        // A headroom past the limit: all of it shown, past the limit dimmed.
        close(
            hdr_sections(&h, 8., true),
            &[(0., limit, within), (limit, HDR_SPAN, dim)],
        );
        close(hdr_sections(&h, 8., false), &[(3., HDR_SPAN, dim)]);
        // A limit past the histogram's end: the tint ends with it.
        let far = master(vec![[0.5; 3], [3.; 3]], 8f32.exp2());
        close(
            hdr_sections(&far, 2., true),
            &[(0., 1., within), (1., HDR_SPAN, beyond)],
        );
        // A headroom past the histogram's end: light piled in the last bar beyond it
        // marks that bar red, as the dimming marks it; light within it, none.
        let last = HDR_SPAN - 1. / crate::rendered::HDR_BINS_PER_STOP as f32;
        let piled = master(vec![[0.5; 3], [40.; 3]], 8f32.exp2());
        close(
            hdr_sections(&piled, 32., true),
            &[(0., last, within), (last, HDR_SPAN, beyond)],
        );
        let short = master(vec![[0.5; 3], [20.; 3]], 8f32.exp2());
        close(hdr_sections(&short, 32., true), &[(0., HDR_SPAN, within)]);
    }

    /// Where the master judges the clipping warning, the highlight triangle lights
    /// only for light past the HDR histogram's four stops, by its channels, as
    /// Lightroom Classic 15.6's lit white then and stayed unlit for light within and
    /// beyond the display's headroom, or flattened at a lower limit; while the SDR
    /// histogram shows in the HDR one's place, it stays unlit. The shadow triangle
    /// lights from the histogram shown, as an SDR edit's triangles do.
    #[test]
    fn an_hdr_edits_highlight_triangle_lights_only_past_the_histograms_end() {
        let master = |pixels: Vec<[f32; 3]>, peak: f32| {
            crate::rendered::HdrImage {
                width: pixels.len() as u32,
                height: 1,
                pixels,
                peak,
            }
            .histogram()
        };
        let light = |sdr, hdr, side| triangle_light(sdr, hdr, side, true);
        let sdr = crate::rendered::Histogram::EMPTY;
        // Light within the histogram's four stops, within and beyond the headroom:
        // unlit, as Lightroom's.
        let bright = master(vec![[0.5; 3], [3.; 3], [15.; 3]], 256.);
        assert_eq!(light(&sdr, Some(&bright), ClipSide::Highlights), None);
        // Light past its end, in all three channels: white, as Lightroom's.
        let past = master(vec![[0.5; 3], [40.; 3]], 256.);
        assert_eq!(
            light(&sdr, Some(&past), ClipSide::Highlights),
            clipping::indicator_color([true; 3]).map(rgb)
        );
        // In red alone: red, as the SDR triangle lights a channel.
        let red = master(vec![[0.5; 3], [40., 0.5, 0.5]], 256.);
        assert!(light(&sdr, Some(&red), ClipSide::Highlights).is_some());
        // Flattened at a limit below the end (2.3 stops): unlit.
        let flat = master(vec![[0.5; 3], [4.9; 3]], 2f32.powf(2.3));
        assert_eq!(light(&sdr, Some(&flat), ClipSide::Highlights), None);
        // Neutral light flattened right at four stops, which the conversion to the
        // histogram's primaries rounds a hair either way: unlit.
        let at_end = master(vec![[0.5; 3], [16.; 3]], 16.);
        assert_eq!(light(&sdr, Some(&at_end), ClipSide::Highlights), None);
        // Just past it, within the first bin beyond: lit.
        let just_past = master(vec![[0.5; 3], [16.2; 3]], 256.);
        assert_eq!(
            light(&sdr, Some(&just_past), ClipSide::Highlights),
            clipping::indicator_color([true; 3]).map(rgb)
        );
        let crushed = master(vec![[0.; 3]], 256.);
        assert!(light(&sdr, Some(&crushed), ClipSide::Shadows).is_some());
        // The SDR histogram standing in while the HDR one renders lights nothing.
        let mut clipped = sdr;
        clipped.clipped.highlights = [1, 0, 0];
        clipped.bins[1][128] = 1;
        assert_eq!(light(&clipped, None, ClipSide::Highlights), None);
        assert!(triangle_light(&clipped, None, ClipSide::Highlights, false).is_some());
    }

    /// A heading's tool button stays clear of the heading's text (issue #1159:
    /// the Fringe Color Selector was drawn over "Defringe").
    #[test]
    fn a_subheading_tool_button_clears_the_heading_text() {
        let ctx = egui::Context::default();
        let mut button = Rect::NOTHING;
        let mut output = ctx.run_ui(Default::default(), |ui| {
            ui.set_width(280.);
            button = subheading_tool_rect(subheading(ui, "Defringe"));
        });
        output.textures_delta.clear();
        let text = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "DEFRINGE" => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()))
                }
                _ => None,
            })
            .expect("the heading's text is drawn");
        assert!(!button.intersects(text), "{button:?} overlaps {text:?}");
    }
}
