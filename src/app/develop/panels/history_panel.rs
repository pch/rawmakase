//! Develop's History panel: this session's steps over the photo's imported
//! Lightroom steps, drawn under Snapshots in the History tab.
use crate::app::Editor;
use crate::app::ui::design::{Tone, radius, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets::section;
use eframe::egui::{self, Sense, Vec2};

impl Editor {
    /// Lightroom's History panel: this session's steps, newest first, over
    /// the photo's imported Lightroom steps. Clicking a step of this session
    /// goes back (or forward) to it; later steps stay until the next edit.
    pub(in crate::app) fn history_section(&mut self, ui: &mut egui::Ui) {
        if self.core.document.metadata.is_none() {
            return;
        }
        let mut go_to = None;
        let mut to_before = None;
        let mut lightroom = None;
        let history = self.core.document.edit.history();
        let (steps, applied) = history.steps();
        let start = history.start();
        // A click goes to the step's state; its menu copies it to Before, as in
        // Lightroom. The state names the row as drawn, even when a step pushed
        // before the click is acted on (a resize ending) drops the oldest.
        let mut row = |ui: &mut egui::Ui, n: usize, at, name: &str, value: &str| {
            let response = history_row(ui, name, value, n == applied, n > applied);
            if response.clicked() && !crate::app::ui::widgets::context_clicked(&response) {
                go_to = Some(at);
            }
            crate::app::ui::widgets::context_menu(&response, |ui| {
                crate::app::ui::widgets::menu_width(ui, 270.);
                if crate::app::ui::widgets::menu_item(
                    ui,
                    "Copy History Step Settings to Before",
                    "",
                    true,
                    false,
                ) {
                    to_before = Some(at);
                    ui.close();
                }
            });
        };
        section(ui, "History", |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            for (i, step) in steps.iter().enumerate().rev() {
                row(ui, i + 1, step.at(), &step.name, &step.value);
            }
            let opened = if self.core.document.lightroom_history.is_empty() {
                "Opened"
            } else {
                "Opened with Lightroom edit"
            };
            row(ui, 0, start, opened, "");
            if self.core.document.lightroom_history.is_empty() {
                return;
            }
            ui.add_space(space::L);
            ui.label(
                egui::RichText::new("From Lightroom")
                    .size(text::SMALL)
                    .color(theme::palette(ui.ctx()).tone(Tone::FAINT)),
            );
            ui.add_space(space::XS);
            for (i, step) in self
                .core
                .document
                .lightroom_history
                .iter()
                .enumerate()
                .rev()
            {
                let name = if step.name.is_empty() {
                    "Edit"
                } else {
                    step.name.as_str()
                };
                let response = history_row(ui, name, "", false, false);
                let response = match step.created {
                    // Lightroom counts seconds from 2001-01-01 UTC.
                    Some(s) => response
                        .on_hover_text(format!("{} UTC", format_unix(s as i64 + 978_307_200))),
                    None => response,
                };
                if response.clicked() && !crate::app::ui::widgets::context_clicked(&response) {
                    lightroom = Some((i, LightroomStep::Apply));
                }
                crate::app::ui::widgets::context_menu(&response, |ui| {
                    crate::app::ui::widgets::menu_width(ui, 270.);
                    if crate::app::ui::widgets::menu_item(
                        ui,
                        "Copy History Step Settings to Before",
                        "",
                        true,
                        false,
                    ) {
                        lightroom = Some((i, LightroomStep::ToBefore));
                        ui.close();
                    }
                });
            }
        });
        if let Some(at) = to_before {
            self.before_from_history(at);
        }
        if let Some(at) = go_to {
            self.jump_history(at);
        }
        if let Some((i, use_step)) = lightroom
            && let Some(m) = &self.core.document.metadata
        {
            let step = &self.core.document.lightroom_history[i];
            match crate::lr_develop::convert_develop(
                &step.text,
                m,
                &self.core.document.profiles,
                self.core
                    .document
                    .measures()
                    .as_ref()
                    .map(|m| m as &dyn crate::xmp::PhotoMeasures),
            )
            .map(|(mut recipe, skipped)| {
                crate::edits::orient(&mut recipe, m, self.core.document.lightroom_orientation);
                (recipe, skipped)
            }) {
                Ok((recipe, skipped)) if use_step == LightroomStep::ToBefore => {
                    if !skipped.is_empty() {
                        self.core
                            .messages
                            .note(format!("Before · not rendered: {}", skipped.join(", ")));
                    }
                    self.set_before(recipe);
                }
                Ok((recipe, skipped)) => {
                    let name = format!("Lightroom: {}", step.name);
                    if skipped.is_empty() {
                        self.core.messages.note(name.clone());
                    } else {
                        self.core
                            .messages
                            .warn(format!("{name} · not rendered: {}", skipped.join(", ")));
                    }
                    self.replace_edit(recipe, Some(crate::app::history::Step::new(name, "")));
                }
                Err(e) => self
                    .core
                    .messages
                    .fail(format!("History step not applied: {e:#}")),
            }
        }
    }
}
/// What a click on a Lightroom History step asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LightroomStep {
    /// Apply it to the edit, as a step.
    Apply,
    /// Copy History Step Settings to Before.
    ToBefore,
}
/// A History row: the step on the left, its value on the right. The current
/// step is highlighted; steps after it (undone) are dimmed, as in Lightroom.
fn history_row(
    ui: &mut egui::Ui,
    name: &str,
    value: &str,
    current: bool,
    undone: bool,
) -> egui::Response {
    let palette = theme::palette(ui.ctx());
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 24.), Sense::click());
    // Named for a screen reader as it reads: the step, then its value.
    response.widget_info(|| {
        let label = if value.is_empty() {
            name.to_owned()
        } else {
            format!("{name} {value}")
        };
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    if current {
        ui.painter()
            .rect_filled(rect, radius::CONTROL, palette.accent());
    } else if response.hovered() {
        ui.painter()
            .rect_filled(rect, radius::CONTROL, palette.tone(Tone::RAISED));
    }
    let color = if current {
        palette.on_accent_text(Tone::BRIGHT)
    } else {
        palette.tone(if undone { Tone::FAINT } else { Tone::SOFT })
    };
    let value_width = if value.is_empty() {
        0.
    } else {
        let galley = ui.painter().layout_no_wrap(
            value.to_string(),
            egui::FontId::proportional(text::LABEL),
            color,
        );
        let width = galley.size().x;
        ui.painter().galley(
            egui::pos2(
                rect.right() - 8. - width,
                rect.center().y - galley.size().y / 2.,
            ),
            galley,
            color,
        );
        width + 16.
    };
    let clip = egui::Rect::from_min_max(
        rect.min,
        egui::pos2(rect.right() - 8. - value_width, rect.bottom()),
    );
    ui.painter().with_clip_rect(clip).text(
        rect.left_center() + Vec2::new(8., 0.),
        egui::Align2::LEFT_CENTER,
        name,
        egui::FontId::proportional(text::LABEL),
        color,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
/// "2016-07-28 06:14" from Unix seconds.
fn format_unix(seconds: i64) -> String {
    let [year, month, day, hour, minute, _] = crate::time::utc(seconds);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}
#[cfg(test)]
#[test]
fn formats_lightroom_history_dates() {
    assert_eq!(format_unix(1_469_686_444), "2016-07-28 06:14");
}

#[cfg(test)]
mod tests {
    use crate::app::testing::{centre, community_editor, labelled, press_and_release};
    use crate::edit_session::history::Step;
    use eframe::egui;

    /// The History panel alone, in a frame given `events`; its accessibility tree.
    fn frame(
        ctx: &egui::Context,
        editor: &mut crate::app::Editor,
        events: Vec<egui::Event>,
    ) -> egui::accesskit::TreeUpdate {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320., 4000.),
                )),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| editor.history_section(ui));
            },
        );
        output.textures_delta.clear();
        output
            .platform_output
            .accesskit_update
            .expect("accessibility is on")
    }

    /// A History full to its limit, a wheel resize still being grouped, and a
    /// click on a row: the resize becomes a step, dropping the oldest, and the
    /// photo shows the state of the row clicked, not the one after it.
    #[test]
    fn a_row_clicked_during_a_resize_at_the_limit_shows_its_own_state() {
        let ctx = egui::Context::default();
        let mut e = community_editor(&ctx, "X100F", false);
        // One past the limit: the oldest step already dropped as the rows draw.
        for i in 1..=101 {
            e.core
                .document
                .edit
                .change(Some(Step::new(format!("Step {i}"), "")), |r| {
                    r.exposure = i as f32 / 100.;
                });
        }
        e.edit_gesture(
            crate::app::develop::gestures::id::WHEEL,
            crate::app::develop::gestures::HoldKind::Timed {
                deadline: e.now() + std::time::Duration::from_millis(400),
            },
            None,
            |r| r.contrast = 10.,
        );
        let tree = frame(&ctx, &mut e, Vec::new());
        let row = centre(labelled(&tree, "Step 50").expect("row 50 drawn"));
        let [down, up] = press_and_release(row);
        frame(&ctx, &mut e, down);
        frame(&ctx, &mut e, up);
        assert!(!e.core.document.edit.history().in_gesture());
        assert_eq!(e.core.document.edit.recipe().exposure, 0.50);
    }
}
