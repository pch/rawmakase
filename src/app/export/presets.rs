//! Export presets, as Lightroom's Export dialog lists them on its left: the
//! dialog's settings saved under a name, one file each in the data folder's
//! `Export Presets`, in the form `export.json` keeps the last export's.
//! Clicking one fills the dialog with it; ticking several exports the photos
//! once with each, in turn, as Lightroom's Batch Export does.
use super::{Editor, Scope};
use crate::app::ui::design::{Tone, radius, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets;
use crate::export_settings::ExportSettings;
use eframe::egui;
use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;

/// The Export dialog's presets.
#[derive(Default)]
pub(super) struct ExportPresets {
    /// The folder their files are in.
    pub(super) dir: PathBuf,
    /// Their names, as listed.
    pub(super) names: Vec<String>,
    /// Those ticked, to export with each.
    pub(super) ticked: BTreeSet<String>,
    /// The one clicked last, which Update and Remove act on.
    pub(super) chosen: Option<String>,
    /// Add's name, while it is typed.
    pub(super) naming: Option<String>,
    /// The ticked presets still to export with, each with the photos it
    /// exports.
    pub(super) later: VecDeque<(String, ExportSettings, Scope)>,
}

/// Where the presets are kept: `Export Presets` in the data folder.
pub(super) fn folder() -> PathBuf {
    crate::environment::data_dir().join("Export Presets")
}

/// `name` trimmed, if a preset's file can be called it.
pub(super) fn valid_name(name: &str) -> Result<&str, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        Err("Type a name for the preset")
    } else if name.starts_with('.') || name.contains(['/', '\\', ':']) {
        Err("A preset's name can't start with . or have / \\ or :")
    } else {
        Ok(name)
    }
}

/// `settings` as a batch exports them: into a folder named after the preset,
/// inside the subfolder it names, so presets that share a folder keep their
/// files apart.
pub(super) fn in_own_folder(mut settings: ExportSettings, name: &str) -> ExportSettings {
    let within = settings.subfolder_name.trim();
    settings.subfolder_name = if settings.subfolder && !within.is_empty() {
        format!("{within}/{name}")
    } else {
        name.to_string()
    };
    settings.subfolder = true;
    settings
}

/// The height of the pane's buttons and name field.
const BUTTON: f32 = 26.;

/// A button filling half the column's width, its label centred.
fn half(ui: &mut egui::Ui, enabled: bool, label: &str, tip: &str) -> bool {
    let size = egui::vec2(ui.available_width(), BUTTON);
    ui.add_enabled_ui(enabled, |ui| {
        ui.add_sized(
            size,
            egui::Button::new(label).wrap_mode(egui::TextWrapMode::Truncate),
        )
    })
    .inner
    .on_hover_text(tip)
    .clicked()
}

impl ExportPresets {
    /// The presets in `dir`, as the dialog opens: none ticked or chosen.
    pub(super) fn open(&mut self, dir: PathBuf) {
        self.dir = dir;
        self.ticked.clear();
        self.chosen = None;
        self.naming = None;
        self.reload();
    }
    fn reload(&mut self) {
        let mut names: Vec<String> = std::fs::read_dir(&self.dir)
            .map(|d| {
                d.flatten()
                    .filter_map(|e| {
                        let path = e.path();
                        let stem = path.file_stem()?.to_str()?;
                        // Only files Add could have named, whatever the
                        // extension's case, so none escapes its folder.
                        (path.extension()?.eq_ignore_ascii_case("json")
                            && valid_name(stem) == Ok(stem))
                        .then(|| stem.to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        names.sort_by_key(|n| n.to_lowercase());
        self.ticked.retain(|n| names.contains(n));
        self.chosen = self.chosen.take().filter(|n| names.contains(n));
        self.names = names;
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.json"))
    }
    /// Preset `name`'s settings; `None` when its file can't be read.
    pub(super) fn load(&self, name: &str) -> Option<ExportSettings> {
        ExportSettings::load_from(&self.path(name))
    }
    /// Saves `settings` as preset `name`, over one of that name.
    pub(super) fn save(&mut self, name: &str, settings: &ExportSettings) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        settings.save_to(&self.path(name))?;
        self.chosen = Some(name.to_string());
        self.reload();
        Ok(())
    }
    /// Deletes preset `name`'s file.
    pub(super) fn remove(&mut self, name: &str) -> anyhow::Result<()> {
        std::fs::remove_file(self.path(name))?;
        self.reload();
        Ok(())
    }
}

impl Editor {
    /// The dialog's left column: the presets, a box to tick each, Add and
    /// Remove below, and Update with Current Settings in a preset's menu.
    pub(super) fn presets_column(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        let pane = ui.max_rect();
        // The buttons at the pane's foot, Add and Remove or Save and Cancel
        // in the same place; the name being typed just above them.
        let buttons = egui::Rect::from_min_max(
            egui::pos2(pane.left(), pane.bottom() - BUTTON),
            pane.right_bottom(),
        );
        let name_field = egui::Rect::from_min_max(
            egui::pos2(pane.left(), buttons.top() - 6. - BUTTON),
            egui::pos2(pane.right(), buttons.top() - 6.),
        );
        super::dialog::section(ui, "Presets");
        ui.add_space(space::S);
        let list_bottom = if self.exports.presets.naming.is_some() {
            name_field.top()
        } else {
            buttons.top()
        };
        let list_height = list_bottom - 8. - ui.cursor().top();
        egui::ScrollArea::vertical()
            .id_salt("export-presets")
            .max_height(list_height)
            .min_scrolled_height(list_height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.exports.presets.names.is_empty() {
                    ui.label(
                        egui::RichText::new("None yet: Add saves the settings shown")
                            .size(text::SMALL)
                            .color(palette.tone(Tone::MUTED)),
                    );
                }
                for name in self.exports.presets.names.clone() {
                    self.preset_row(ui, &name);
                }
            });
        let mut foot = ui.new_child(egui::UiBuilder::new().max_rect(buttons));
        if let Some(mut typed) = self.exports.presets.naming.take() {
            let field = ui.put(
                name_field,
                egui::TextEdit::singleline(&mut typed)
                    .hint_text("Preset name")
                    .vertical_align(egui::Align::Center),
            );
            widgets::named(field.clone(), "Preset name");
            if !field.has_focus() && !field.lost_focus() && typed.is_empty() {
                field.request_focus();
            }
            let mut keep = true;
            foot.columns(2, |c| {
                let enter = field.lost_focus() && c[0].input(|i| i.key_pressed(egui::Key::Enter));
                if half(
                    &mut c[0],
                    true,
                    "Save",
                    "Save the settings shown under this name",
                ) || enter
                {
                    match valid_name(&typed) {
                        Err(why) => self.messages.warn(why),
                        Ok(name)
                            if self
                                .exports
                                .presets
                                .names
                                .iter()
                                .any(|n| n.to_lowercase() == name.to_lowercase()) =>
                        {
                            self.messages.warn(format!(
                                "A preset is named “{name}”: right-click it to update it"
                            ))
                        }
                        Ok(name) => {
                            let name = name.to_string();
                            match self.exports.presets.save(&name, &self.exports.draft) {
                                Ok(()) => keep = false,
                                Err(e) => self
                                    .messages
                                    .fail(format!("Export preset not saved: {e:#}")),
                            }
                        }
                    }
                }
                if half(&mut c[1], true, "Cancel", "Don't add a preset")
                    // Taken, so the dialog doesn't close on it too.
                    || c[1].input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
                {
                    keep = false;
                }
            });
            if keep {
                self.exports.presets.naming = Some(typed);
            }
            return;
        }
        let chosen = self.exports.presets.chosen.clone();
        foot.columns(2, |c| {
            if half(
                &mut c[0],
                true,
                "Add",
                "Save the settings shown as a preset",
            ) {
                self.exports.presets.naming = Some(String::new());
            }
            if half(
                &mut c[1],
                chosen.is_some(),
                "Remove",
                "Delete the preset chosen",
            ) && let Some(name) = &chosen
            {
                self.remove_preset(name);
            }
        });
    }

    fn remove_preset(&mut self, name: &str) {
        if let Err(e) = self.exports.presets.remove(name) {
            self.messages
                .fail(format!("Export preset not removed: {e:#}"));
        }
    }

    /// A preset's row: its box to tick, and its name, which fills the
    /// dialog with it when clicked; lit while it is the one chosen.
    fn preset_row(&mut self, ui: &mut egui::Ui, name: &str) {
        let palette = theme::palette(ui.ctx());
        let (rect, row) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.), egui::Sense::click());
        let chosen = self.exports.presets.chosen.as_deref() == Some(name);
        if chosen || row.hovered() {
            ui.painter().rect_filled(
                rect,
                radius::CONTROL,
                palette.tone(if chosen { Tone::CARD } else { Tone::BAR }),
            );
        }
        let mut ticked = self.exports.presets.ticked.contains(name);
        let tick = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 13., rect.center().y),
            egui::vec2(16., 16.),
        );
        let tick = widgets::named(
            ui.put(tick, egui::Checkbox::without_text(&mut ticked)),
            &format!("Export with {name}"),
        );
        if tick.changed() {
            if ticked {
                self.exports.presets.ticked.insert(name.to_string());
            } else {
                self.exports.presets.ticked.remove(name);
            }
        }
        let text = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 28., rect.top()),
            egui::pos2(rect.right() - 6., rect.bottom()),
        );
        let galley = ui.painter().layout(
            name.to_string(),
            egui::FontId::proportional(text::LABEL),
            palette.tone(if chosen { Tone::STRONG } else { Tone::TEXT }),
            f32::INFINITY,
        );
        ui.painter().with_clip_rect(text).galley(
            egui::pos2(text.left(), text.center().y - galley.size().y / 2.),
            galley,
            palette.tone(Tone::TEXT),
        );
        let row = row.on_hover_text(name);
        row.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
        row.context_menu(|ui| {
            if ui.button("Update with Current Settings").clicked() {
                match self.exports.presets.save(name, &self.exports.draft) {
                    Ok(()) => self
                        .messages
                        .note(format!("Export preset “{name}” updated")),
                    Err(e) => self
                        .messages
                        .fail(format!("Export preset not saved: {e:#}")),
                }
                ui.close();
            }
            if ui.button("Delete").clicked() {
                self.remove_preset(name);
                ui.close();
            }
        });
        if row.clicked() {
            match self.exports.presets.load(name) {
                Some(settings) => {
                    self.exports.draft = settings;
                    self.exports.presets.chosen = Some(name.to_string());
                }
                None => self
                    .messages
                    .fail(format!("Export preset “{name}” can't be read")),
            }
        }
    }

    /// Export with the ticked presets: each read and checked first, so
    /// nothing is exported when one can't be; then exported in turn.
    pub(super) fn export_ticked(&mut self) -> Result<(), String> {
        let presets = &self.exports.presets;
        let source = self
            .exports
            .scope
            .photos
            .first()
            .map(|p| p.source.clone())
            .unwrap_or_default();
        let mut later = VecDeque::new();
        for name in presets.names.iter().filter(|n| presets.ticked.contains(*n)) {
            let name = name.as_str();
            let settings = presets
                .load(name)
                .ok_or_else(|| format!("Export preset “{name}” can't be read"))?;
            if settings
                .target(&source, &Self::user_folders(settings.destination))
                .is_none()
            {
                return Err(format!("Export preset “{name}” has no folder to export to"));
            }
            settings
                .check_output()
                .map_err(|e| format!("Export preset “{name}”: {e}"))?;
            later.push_back((name.to_string(), settings, self.exports.scope.clone()));
        }
        // After any batch still under way.
        self.exports.presets.later.extend(later);
        self.export_later();
        Ok(())
    }

    /// Starts the next ticked preset's export once the one before has asked
    /// what it had to (existing files, names waiting for their files, the
    /// dialog reopened when they couldn't be read).
    pub(super) fn export_later(&mut self) {
        while !self.exports.dialog
            && self.exports.pending.is_none()
            && self.exports.waiting.is_none()
        {
            let Some((name, settings, scope)) = self.exports.presets.later.pop_front() else {
                return;
            };
            // Export with Previous repeats the preset, not its folder for
            // this batch.
            self.exports.save_as = Some(settings.clone());
            self.export_scope_with(scope, in_own_folder(settings, &name));
        }
    }
}
