//! Lightroom's Edit Capture Time: moves the capture time of the selected
//! photos, in the catalog only, by what the active photo's time is corrected
//! to, or by whole hours, as one undoable change. Two cameras whose clocks
//! differ are brought together by selecting one camera's photos (Library
//! Filter > Metadata > Camera) and typing, for the active one, the time the
//! other camera shows for the same moment.
use super::Library;
use crate::app::ui::design::{self, Tone, button, inset, space, text};
use crate::app::ui::widgets::{self, plural};
use crate::catalog::PhotoId;
use crate::catalog_session::DescriptiveEdit;
use crate::time::{local_seconds, local_text};
use eframe::egui;

/// Edit Capture Time's window, while it is open.
pub(super) struct CaptureTimeEdit {
    /// The photos it moves.
    pub(super) ids: Vec<PhotoId>,
    /// The photo whose time is corrected: the active one.
    pub(super) lead: PhotoId,
    /// Shift by set number of hours rather than adjust to a typed time.
    pub(super) by_hours: bool,
    /// The corrected time as typed, "YYYY-MM-DD HH:MM:SS".
    pub(super) typed: String,
    pub(super) hours: i64,
}
impl CaptureTimeEdit {
    /// How far it moves the photos, from the lead photo's time as it is now,
    /// `original`; `None` while the typed time isn't one.
    pub(super) fn seconds(&self, original: Option<i64>) -> Option<i64> {
        if self.by_hours {
            Some(self.hours * 3600)
        } else {
            Some(local_seconds(self.typed.trim())? - original?)
        }
    }
}

/// The time Lightroom's Edit Capture Time shows: "2024-05-01 12:30:15".
fn shown(seconds: i64) -> String {
    local_text(seconds).replacen('T', " ", 1)
}

/// A move as the window says it: "+0:04:12", "-1:00:00".
fn signed(seconds: i64) -> String {
    let sign = if seconds < 0 { '-' } else { '+' };
    let s = seconds.unsigned_abs();
    format!("{sign}{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
}

impl Library {
    /// Opens Edit Capture Time for `ids`, the active photo's time to correct
    /// when it is one of them, else the first's.
    pub(in crate::app) fn edit_capture_time(&mut self, ids: Vec<PhotoId>) {
        let Some(&first) = ids.first() else {
            return;
        };
        let lead = self
            .selection
            .active
            .filter(|a| ids.contains(a))
            .unwrap_or(first);
        let original = self.capture_seconds(lead);
        self.capture_time = Some(CaptureTimeEdit {
            ids,
            lead,
            by_hours: original.is_none(),
            typed: original.map(shown).unwrap_or_default(),
            hours: 0,
        });
    }
    /// Photo `id`'s capture time as the catalog has it now: read in the
    /// background or by Read Metadata from Files while the window is open.
    fn capture_seconds(&self, id: PhotoId) -> Option<i64> {
        self.photo(id).and_then(|p| local_seconds(&p.captured))
    }
    /// Whether Edit Capture Time's window is open.
    pub(in crate::app) fn capture_time_open(&self) -> bool {
        self.capture_time.is_some()
    }
    /// Edit Capture Time's Change: moves the photos as one command.
    pub(super) fn change_capture_time(&mut self, dialog: &CaptureTimeEdit) -> anyhow::Result<()> {
        match dialog.seconds(self.capture_seconds(dialog.lead)) {
            Some(0) | None => Ok(()),
            Some(seconds) => {
                self.edit_descriptive(&dialog.ids, DescriptiveEdit::ShiftCapture(seconds))
            }
        }
    }
    pub(in crate::app) fn capture_time_window(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.capture_time.take() else {
            return;
        };
        let palette = crate::app::ui::theme::palette(ctx);
        let original = self.capture_seconds(dialog.lead);
        if original.is_none() {
            dialog.by_hours = true;
        }
        let without = dialog
            .ids
            .iter()
            .filter(|id| {
                self.photo(**id)
                    .is_none_or(|p| local_seconds(&p.captured).is_none())
            })
            .count();
        let mut change = false;
        let mut cancel = false;
        let response = egui::Modal::new(egui::Id::new("edit-capture-time"))
            .frame(widgets::modal_frame(&palette).inner_margin(design::margin_same(inset::DIALOG)))
            .show(ctx, |ui| {
                widgets::name_dialog(ui, "Edit Capture Time");
                ui.set_width(380.);
                ui.label(
                    egui::RichText::new("Edit Capture Time")
                        .size(text::TITLE)
                        .color(palette.tone(Tone::STRONG)),
                );
                ui.add_space(space::M);
                ui.label(
                    egui::RichText::new(
                        "Changes the capture time in the catalog, not in the files. Every \
                         photo moves by the same amount, so photos from one camera keep their \
                         order; exports carry the new time.",
                    )
                    .size(text::LABEL)
                    .color(palette.tone(Tone::MUTED)),
                );
                ui.add_space(space::M);
                ui.add_enabled_ui(original.is_some(), |ui| {
                    ui.radio_value(
                        &mut dialog.by_hours,
                        false,
                        "Adjust to a specified date and time",
                    );
                });
                ui.radio_value(
                    &mut dialog.by_hours,
                    true,
                    "Shift by set number of hours (time zone adjust)",
                );
                ui.add_space(space::S);
                if let Some(original) = original {
                    ui.label(format!("Original time: {}", shown(original)));
                }
                if dialog.by_hours {
                    ui.horizontal(|ui| {
                        ui.label("Hours");
                        widgets::named(
                            ui.add(egui::DragValue::new(&mut dialog.hours).range(-23..=23)),
                            "Hours",
                        );
                    });
                } else {
                    ui.horizontal(|ui| {
                        ui.label("Corrected time");
                        widgets::named(
                            ui.text_edit_singleline(&mut dialog.typed),
                            "Corrected time",
                        );
                    });
                }
                ui.add_space(space::S);
                let moved = dialog.ids.len() - without;
                let summary = match dialog.seconds(original) {
                    None => "Type the time as 2024-05-01 12:30:15".to_string(),
                    Some(0) => "No change".to_string(),
                    Some(seconds) => format!(
                        "Moves {} by {}",
                        plural(moved, "photo", "photos"),
                        signed(seconds)
                    ),
                };
                ui.label(egui::RichText::new(summary).size(text::LABEL));
                if without > 0 {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} without a capture time {} left as {}.",
                            plural(without, "photo", "photos"),
                            if without == 1 { "is" } else { "are" },
                            if without == 1 { "it is" } else { "they are" },
                        ))
                        .size(text::LABEL)
                        .color(palette.tone(Tone::MUTED)),
                    );
                }
                ui.add_space(space::XL);
                ui.horizontal(|ui| {
                    ui.spacing_mut().button_padding = button::DIALOG;
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    let ready = moved > 0 && dialog.seconds(original).is_some_and(|s| s != 0);
                    let label = if dialog.ids.len() == 1 {
                        "Change"
                    } else {
                        "Change All"
                    };
                    change = ui
                        .add_enabled_ui(ready, |ui| widgets::primary_button(ui, label))
                        .inner
                        .clicked();
                });
            });
        if cancel || response.should_close() {
            return;
        }
        if !change {
            self.capture_time = Some(dialog);
            return;
        }
        if let Err(e) = self.change_capture_time(&dialog) {
            self.messages
                .fail(format!("Capture time not changed: {e:#}"));
        }
    }
}
