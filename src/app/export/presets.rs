//! Export presets, as Lightroom's Export dialog lists them on its left: the
//! dialog's settings saved under a name, one file each in the data folder's
//! `Export Presets`, in the form `export.json` keeps the last export's.
//! Clicking one fills the dialog with it; ticking several exports the photos
//! once with each, in turn, as Lightroom's Batch Export does.
use super::{Editor, Scope};
use crate::app::ui::design::{Tone, radius, size, space, text};
use crate::app::ui::theme;
use crate::app::ui::widgets;
use crate::app::ui::widgets::vertical_scroll;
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
    /// Each name's file, whatever case its extension has.
    paths: std::collections::HashMap<String, PathBuf>,
    /// Those ticked, to export with each.
    pub(super) ticked: BTreeSet<String>,
    /// The one clicked last, which Update and Remove act on.
    pub(super) chosen: Option<String>,
    /// Add's name, while it is typed.
    pub(super) naming: Option<String>,
    /// Add was just clicked: its field takes the focus once.
    focus_name: bool,
    /// The ticked presets still to export with, each with the photos it
    /// exports.
    pub(super) later: VecDeque<(String, ExportSettings, Scope)>,
}

/// Where the presets are kept: `Export Presets` in the data folder.
pub(super) fn folder() -> PathBuf {
    crate::environment::data_dir().join("Export Presets")
}

/// `name` trimmed, if a preset's file, and a batch's folder, can be called
/// it on every system: no path or Windows-forbidden characters, no leading
/// or trailing dot, no Windows device name.
pub(super) fn valid_name(name: &str) -> Result<&str, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        Err("Type a name for the preset")
    } else if name.starts_with('.')
        || name.ends_with('.')
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name.chars().any(char::is_control)
    {
        Err("A preset's name can't start or end with . or have / \\ : * ? \" < > |")
    } else if name.chars().count() > 120 || name.len() > 240 {
        Err("A preset's name can be 120 characters at most")
    } else if crate::export_settings::reserved(name.split('.').next().unwrap_or(name)) {
        Err("A preset can't be named as a Windows device (CON, NUL, COM1…)")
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
const BUTTON: f32 = size::FIELD;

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
        let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(&self.dir)
            .map(|d| {
                d.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                    .filter_map(|e| {
                        let path = e.path();
                        let stem = path.file_stem()?.to_str()?.to_string();
                        // Only files Add could have named, whatever the
                        // extension's case, so none escapes its folder.
                        (path.extension()?.eq_ignore_ascii_case("json")
                            && valid_name(&stem) == Ok(stem.as_str()))
                        .then_some((stem, path))
                    })
                    .collect()
            })
            .unwrap_or_default();
        found.sort_by(|a, b| {
            a.0.to_lowercase()
                .cmp(&b.0.to_lowercase())
                .then(a.1.cmp(&b.1))
        });
        // One preset a name, case aside: a folder on a case-sensitive disk
        // can hold `Web.json` and `web.JSON`.
        found.dedup_by(|b, a| a.0.to_lowercase() == b.0.to_lowercase());
        self.names = found.iter().map(|(n, _)| n.clone()).collect();
        self.paths = found.into_iter().collect();
        let names = &self.names;
        self.ticked.retain(|n| names.contains(n));
        self.chosen = self.chosen.take().filter(|n| names.contains(n));
    }
    /// Preset `name`'s file: the one listed, or a new `name.json`.
    fn path(&self, name: &str) -> PathBuf {
        self.paths
            .get(name)
            .cloned()
            .unwrap_or_else(|| self.dir.join(format!("{name}.json")))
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
    /// Deletes preset `name`'s file, and any other of its name in another
    /// case, which the list showed as the same preset.
    pub(super) fn remove(&mut self, name: &str) -> anyhow::Result<()> {
        let alike = |p: &std::path::Path| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                && p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.to_lowercase() == name.to_lowercase())
        };
        // Each such file there now, so a Remove stopped half way can be
        // tried again; the list follows what is left either way.
        let removed = std::fs::read_dir(&self.dir)
            .map_err(anyhow::Error::from)
            .and_then(|d| {
                for entry in d.flatten() {
                    if entry.file_type().is_ok_and(|t| t.is_file()) && alike(&entry.path()) {
                        std::fs::remove_file(entry.path())?;
                    }
                }
                Ok(())
            });
        self.reload();
        removed
    }
}

impl Editor {
    /// The dialog's left column: the presets, a box to tick each, Add and
    /// Remove below, and Update with Current Settings in a preset's menu.
    pub(super) fn presets_column(&mut self, ui: &mut egui::Ui) {
        let palette = theme::palette(ui.ctx());
        // Before the list draws: a preset's menu that Escape closes this
        // frame is still open here, so Escape is the menu's alone.
        let popup_open = egui::Popup::is_any_open(ui.ctx());
        let pane = ui.max_rect();
        // The buttons at the pane's foot, Add and Remove or Save and Cancel
        // in the same place; the name being typed just above them.
        let buttons = egui::Rect::from_min_max(
            egui::pos2(pane.left(), pane.bottom() - BUTTON),
            pane.right_bottom(),
        );
        let name_field = egui::Rect::from_min_max(
            egui::pos2(pane.left(), buttons.top() - space::S - BUTTON),
            egui::pos2(pane.right(), buttons.top() - space::S),
        );
        super::dialog::section(ui, "Presets");
        ui.add_space(space::S);
        let list_bottom = if self.exports.presets.naming.is_some() {
            name_field.top()
        } else {
            buttons.top()
        };
        let list_height = list_bottom - space::M - ui.cursor().top();
        vertical_scroll()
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
            if std::mem::take(&mut self.exports.presets.focus_name) {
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
                        Err(why) => self.core.messages.warn(why),
                        Ok(name)
                            if self
                                .exports
                                .presets
                                .names
                                .iter()
                                .any(|n| n.to_lowercase() == name.to_lowercase()) =>
                        {
                            self.core.messages.warn(format!(
                                "A preset is named “{name}”: right-click it to update it"
                            ))
                        }
                        // The disk's own answer too: one that folds case or
                        // Unicode forms finds a file the list names otherwise.
                        Ok(name)
                            if self
                                .exports
                                .presets
                                .dir
                                .join(format!("{name}.json"))
                                .exists() =>
                        {
                            self.core.messages.warn(format!(
                                "A preset is named “{name}”: right-click it to update it"
                            ))
                        }
                        Ok(name) => {
                            let name = name.to_string();
                            self.commit_send_to_drafts();
                            match self.exports.presets.save(&name, &self.exports.draft) {
                                Ok(()) => keep = false,
                                Err(e) => self
                                    .core
                                    .messages
                                    .fail(format!("Export preset not saved: {e:#}")),
                            }
                        }
                    }
                }
                // Escape is a menu's or a window's over the dialog while one is
                // open; else it is taken here, so the dialog doesn't close on it.
                let escape = !popup_open
                    && !egui::Popup::is_any_open(c[1].ctx())
                    && self.exports.watermark_editor.is_none()
                    && self.exports.name_editor.is_none()
                    && c[1].input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
                if half(&mut c[1], true, "Cancel", "Don't add a preset") || escape {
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
                self.exports.presets.focus_name = true;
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

    /// Send To's options still being typed, into the settings shown, so a
    /// preset saved from them has them.
    fn commit_send_to_drafts(&mut self) {
        if let Some(key) = self.exports.draft.send_to.clone() {
            self.take_send_to_drafts(&key, true);
        }
    }

    fn remove_preset(&mut self, name: &str) {
        if let Err(e) = self.exports.presets.remove(name) {
            self.core
                .messages
                .fail(format!("Export preset not removed: {e:#}"));
        }
    }

    /// A preset's row: its box to tick, and its name, which fills the
    /// dialog with it when clicked; lit while it is the one chosen.
    fn preset_row(&mut self, ui: &mut egui::Ui, name: &str) {
        let palette = theme::palette(ui.ctx());
        let (rect, row) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), size::MENU),
            egui::Sense::click(),
        );
        let chosen = self.exports.presets.chosen.as_deref() == Some(name);
        // The name's part lit, as a selected list row is, lighter under the
        // pointer; the box keeps the dialog behind it, so it shows either way.
        if chosen || row.hovered() {
            let name_part = egui::Rect::from_min_max(
                egui::pos2(rect.left() + space::XXL, rect.top()),
                rect.max,
            );
            ui.painter().rect_filled(
                name_part,
                radius::CONTROL,
                palette.tone(if chosen { Tone::RAISED } else { Tone::FIELD }),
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
            egui::pos2(rect.left() + space::XXL + space::XS, rect.top()),
            egui::pos2(rect.right() - 6., rect.bottom()),
        );
        // Cut short with "…", so a long name doesn't pass for a whole one.
        let galley = egui::WidgetText::from(name).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            text.width().max(1.),
            egui::FontId::proportional(text::LABEL),
        );
        ui.painter().galley(
            egui::pos2(text.left(), text.center().y - galley.size().y / 2.),
            galley,
            palette.tone(if chosen { Tone::STRONG } else { Tone::TEXT }),
        );
        let row = row.on_hover_text(name);
        row.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
        row.context_menu(|ui| {
            if ui.button("Update with Current Settings").clicked() {
                self.commit_send_to_drafts();
                match self.exports.presets.save(name, &self.exports.draft) {
                    Ok(()) => self
                        .core
                        .messages
                        .note(format!("Export preset “{name}” updated")),
                    Err(e) => self
                        .core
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
                    // Send To's text being typed was the settings shown before.
                    self.exports.option_form = Default::default();
                    self.exports.draft = settings;
                    self.exports.presets.chosen = Some(name.to_string());
                }
                None => self
                    .core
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
